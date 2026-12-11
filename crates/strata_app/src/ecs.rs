//! ECS runner (Phase 3): drives a [`World`] and [`Schedule`] from the OS event loop.
//!
//! Each frame runs the stages in order:
//!
//! 1. [`Stage::First`]
//! 2. [`Stage::FixedUpdate`], zero or more times (one per fixed tick)
//! 3. [`Stage::Update`]
//! 4. [`Stage::Render`]: systems push sprites into [`SpriteQueue`] and may move the
//!    [`Camera2D`] resource. Gameplay systems never touch the GPU.
//! 5. [`Stage::Last`]
//!
//! [`Stage::Startup`] runs once, after the window and GPU exist and the [`EcsApp::on_init`]
//! hooks (which can create textures) have run.
//!
//! The app keeps these resources in the world: [`InputState`] (switched to
//! [`InputPhase::Fixed`] during fixed ticks, so `JustPressed` is seen exactly once per tick
//! sequence, FR-3.4), [`FrameTime`], [`FixedTime`], [`Camera2D`], [`SpriteQueue`],
//! [`ClearColor`] and [`AppExit`].

use crate::platform::{Gamepads, apply_window_event};
use crate::runtime::Runtime;
use crate::{EngineConfig, Renderer2D};
use std::time::Duration;
use strata_core::TimestepError;
use strata_ecs::{IntoSystem, Schedule, Stage, SystemError, World};
use strata_input::{InputPhase, InputState};
use strata_render::{Camera2D, Sprite};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

/// Per-frame (variable-rate) timing.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameTime {
    delta: Duration,
    elapsed: Duration,
    frames: u64,
}

impl FrameTime {
    /// Time since the previous frame (clamped to 250 ms, FR-1.1).
    #[must_use]
    pub const fn delta(&self) -> Duration {
        self.delta
    }

    /// [`FrameTime::delta`] in seconds.
    #[must_use]
    pub fn delta_secs(&self) -> f32 {
        self.delta.as_secs_f32()
    }

    /// Total of all frame deltas so far.
    #[must_use]
    pub const fn elapsed(&self) -> Duration {
        self.elapsed
    }

    /// Number of frames run so far.
    #[must_use]
    pub const fn frame_count(&self) -> u64 {
        self.frames
    }

    fn advance(&mut self, delta: Duration) {
        self.delta = delta;
        self.elapsed += delta;
        self.frames += 1;
    }
}

/// Fixed-timestep timing for [`Stage::FixedUpdate`] systems.
#[derive(Debug, Clone, Copy)]
pub struct FixedTime {
    step: Duration,
    elapsed: Duration,
    ticks: u64,
    alpha: f64,
}

impl FixedTime {
    /// The fixed step duration (e.g. 1/60 s).
    #[must_use]
    pub const fn delta(&self) -> Duration {
        self.step
    }

    /// [`FixedTime::delta`] in seconds.
    #[must_use]
    pub fn delta_secs(&self) -> f32 {
        self.step.as_secs_f32()
    }

    /// Simulated time: `ticks * delta`.
    #[must_use]
    pub const fn elapsed(&self) -> Duration {
        self.elapsed
    }

    /// Number of fixed ticks run so far (the current tick, inside `FixedUpdate`).
    #[must_use]
    pub const fn ticks(&self) -> u64 {
        self.ticks
    }

    /// Interpolation factor `[0, 1)` between the last two ticks, for smooth rendering.
    #[must_use]
    pub const fn alpha(&self) -> f64 {
        self.alpha
    }
}

/// Sprites to draw this frame. [`Stage::Render`] systems push into it; the app hands it to the
/// renderer and clears it every frame. Capacity is reused across frames.
#[derive(Debug, Default)]
pub struct SpriteQueue {
    sprites: Vec<Sprite>,
}

impl SpriteQueue {
    /// Queues a sprite.
    pub fn push(&mut self, sprite: Sprite) {
        self.sprites.push(sprite);
    }

    /// Number of queued sprites.
    #[must_use]
    pub fn len(&self) -> usize {
        self.sprites.len()
    }

    /// Whether no sprites are queued.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sprites.is_empty()
    }
}

/// Background colour as normalized RGBA.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClearColor(pub [f64; 4]);

impl Default for ClearColor {
    fn default() -> Self {
        Self([0.08, 0.10, 0.14, 1.0])
    }
}

/// Set from a system to close the window at the end of the frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct AppExit {
    requested: bool,
}

impl AppExit {
    /// Requests that the app exits after this frame.
    pub const fn request(&mut self) {
        self.requested = true;
    }

    /// Whether exit has been requested.
    #[must_use]
    pub const fn is_requested(&self) -> bool {
        self.requested
    }
}

type InitHook = Box<dyn FnOnce(&mut World, &mut Renderer2D<'_>)>;

/// Runs an ECS game: systems registered per [`Stage`], driven by the OS event loop.
///
/// ```no_run
/// use strata_app::EngineConfig;
/// use strata_app::ecs::{EcsApp, FixedTime};
/// use strata_ecs::{Query, Res, Stage};
///
/// struct Spin(f32);
///
/// fn spin(mut q: Query<&mut Spin>, time: Res<FixedTime>) {
///     q.for_each(|s| s.0 += time.delta_secs());
/// }
///
/// let mut app = EcsApp::new(EngineConfig::default())?;
/// app.world_mut().spawn((Spin(0.0),));
/// app.add_system(Stage::FixedUpdate, spin)?;
/// app.run()?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct EcsApp {
    runtime: Runtime,
    world: World,
    schedule: Schedule,
    init_hooks: Vec<InitHook>,
    gamepads: Option<Gamepads>,
    last_error: Option<SystemError>,
}

impl EcsApp {
    /// Creates the app and inserts the engine resources into its world.
    ///
    /// # Errors
    /// Returns [`TimestepError`] if `config.fixed_tick_hz` is invalid.
    pub fn new(config: EngineConfig) -> Result<Self, TimestepError> {
        let runtime = Runtime::new(config)?;
        let mut world = World::new();
        world.insert_resource(InputState::new());
        world.insert_resource(FrameTime::default());
        world.insert_resource(FixedTime {
            step: runtime.timestep.step_duration(),
            elapsed: Duration::ZERO,
            ticks: 0,
            alpha: 0.0,
        });
        world.insert_resource(runtime.camera.clone());
        world.insert_resource(SpriteQueue::default());
        world.insert_resource(ClearColor::default());
        world.insert_resource(AppExit::default());
        Ok(Self {
            runtime,
            world,
            schedule: Schedule::new(),
            init_hooks: Vec::new(),
            gamepads: None,
            last_error: None,
        })
    }

    /// The ECS world.
    #[must_use]
    pub const fn world(&self) -> &World {
        &self.world
    }

    /// The ECS world, mutably (e.g. to spawn entities or insert resources before running).
    pub const fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    /// Registers a system in `stage`.
    ///
    /// # Errors
    /// Returns a [`SystemError`] if the system's parameters alias (FR-3.3).
    pub fn add_system<M>(
        &mut self,
        stage: Stage,
        system: impl IntoSystem<M>,
    ) -> Result<&mut Self, SystemError> {
        self.schedule.add_system(stage, system)?;
        Ok(self)
    }

    /// Registers a hook that runs once the GPU exists, before [`Stage::Startup`]. Use it to
    /// create textures and store their ids as resources.
    pub fn on_init(
        &mut self,
        hook: impl FnOnce(&mut World, &mut Renderer2D<'_>) + 'static,
    ) -> &mut Self {
        self.init_hooks.push(Box::new(hook));
        self
    }

    /// Starts the blocking OS event loop.
    ///
    /// # Errors
    /// Returns an error if the OS event loop fails to initialize or run.
    pub fn run(mut self) -> Result<(), Box<dyn std::error::Error>> {
        let event_loop = EventLoop::new()?;
        event_loop.set_control_flow(ControlFlow::Poll);
        event_loop.run_app(&mut self)?;
        Ok(())
    }

    fn report(&mut self, result: Result<(), SystemError>) {
        match result {
            // Log each distinct failure once rather than every frame.
            Err(e) if self.last_error.as_ref() != Some(&e) => {
                log::error!("{e}");
                self.last_error = Some(e);
            }
            _ => {}
        }
    }

    fn set_input_phase(&mut self, phase: InputPhase) {
        if let Some(input) = self.world.resource_mut::<InputState>() {
            input.set_phase(phase);
        }
    }

    fn start(&mut self) {
        if let Some(gamepads) = Gamepads::new() {
            if let Some(input) = self.world.resource_mut::<InputState>() {
                gamepads.register_connected(input);
            }
            self.gamepads = Some(gamepads);
        }

        let hooks = std::mem::take(&mut self.init_hooks);
        if let Some(mut renderer) = self.runtime.renderer() {
            for hook in hooks {
                hook(&mut self.world, &mut renderer);
            }
        }
        // Hooks may have moved the camera through the renderer; the resource is authoritative
        // from now on.
        self.world.insert_resource(self.runtime.camera.clone());

        let result = self.schedule.run_stage(Stage::Startup, &mut self.world);
        self.report(result);
    }

    fn frame(&mut self, event_loop: &ActiveEventLoop) {
        if let (Some(gamepads), Some(input)) = (
            self.gamepads.as_mut(),
            self.world.resource_mut::<InputState>(),
        ) {
            gamepads.poll(input);
        }

        let frame_dt = self.runtime.clock.tick();
        if let Some(time) = self.world.resource_mut::<FrameTime>() {
            time.advance(frame_dt);
        }

        let result = self.schedule.run_stage(Stage::First, &mut self.world);
        self.report(result);

        // Fixed ticks see the fixed-phase input transitions (FR-3.4).
        self.set_input_phase(InputPhase::Fixed);
        let world = &mut self.world;
        let schedule = &mut self.schedule;
        let mut fixed_result = Ok(());
        let alpha = self
            .runtime
            .timestep
            .accumulate_and_step(frame_dt, |fixed_dt| {
                if let Some(time) = world.resource_mut::<FixedTime>() {
                    time.ticks += 1;
                    time.elapsed += fixed_dt;
                }
                let result = schedule.run_stage(Stage::FixedUpdate, world);
                if fixed_result.is_ok() {
                    fixed_result = result;
                }
                if let Some(input) = world.resource_mut::<InputState>() {
                    input.end_fixed_tick();
                }
            });
        self.report(fixed_result);
        if let Some(time) = self.world.resource_mut::<FixedTime>() {
            time.alpha = alpha;
        }
        self.set_input_phase(InputPhase::Frame);

        for stage in [Stage::Update, Stage::Render] {
            let result = self.schedule.run_stage(stage, &mut self.world);
            self.report(result);
        }

        // Hand this frame's draw data to the renderer without allocating (NFR-5.3).
        if let Some(camera) = self.world.resource::<Camera2D>() {
            self.runtime.camera.clone_from(&camera);
        }
        if let Some(queue) = self.world.resource_mut::<SpriteQueue>() {
            std::mem::swap(&mut queue.sprites, &mut self.runtime.queued_sprites);
            queue.sprites.clear();
        }

        let result = self.schedule.run_stage(Stage::Last, &mut self.world);
        self.report(result);
        if let Some(input) = self.world.resource_mut::<InputState>() {
            input.end_frame();
        }

        let clear = self
            .world
            .resource::<ClearColor>()
            .map_or_else(ClearColor::default, |c| *c);
        self.runtime.render(clear.0);

        if self
            .world
            .resource::<AppExit>()
            .is_some_and(|e| e.is_requested())
        {
            event_loop.exit();
        }
    }
}

impl ApplicationHandler for EcsApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        match self.runtime.ensure_window(event_loop) {
            Ok(true) => self.start(),
            Ok(false) => {}
            Err(e) => {
                log::error!("{e}");
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let Some(input) = self.world.resource_mut::<InputState>() {
            apply_window_event(input, &event);
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                self.runtime.resize(size);
                if let Some(camera) = self.world.resource_mut::<Camera2D>() {
                    camera.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => self.frame(event_loop),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        self.runtime.request_redraw();
    }
}
