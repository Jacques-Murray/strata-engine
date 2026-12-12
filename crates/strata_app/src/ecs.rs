//! ECS runner (Phase 3): drives a [`World`] and [`Schedule`] from the OS event loop.
//!
//! Each frame runs the stages in order:
//!
//! 1. [`Stage::First`]
//! 2. [`Stage::FixedUpdate`], zero or more times (one per fixed tick)
//! 3. [`Stage::Update`]
//! 4. [`Stage::Render`]: systems push sprites into [`SpriteQueue`] (and meshes into
//!    [`MeshQueue`]) and may move the [`Camera2D`] (and [`Camera3D`]) resource. Gameplay
//!    systems never touch the GPU.
//! 5. [`Stage::Last`]
//!
//! [`Stage::Startup`] runs once, after the window and GPU exist and the [`EcsApp::on_init`]
//! hooks (which can create textures) have run.
//!
//! The app keeps these resources in the world: [`InputState`] (switched to
//! [`InputPhase::Fixed`] during fixed ticks, so `JustPressed` is seen exactly once per tick
//! sequence, FR-3.4), [`FrameTime`], [`FixedTime`], [`Camera2D`], [`SpriteQueue`],
//! [`ClearColor`] and [`AppExit`].
//!
//! Event buffers registered with [`World::add_event`] are advanced by the runner: a new tick
//! window before each fixed tick, and cleared at the end of each frame (see
//! [`Events`](strata_ecs::Events)).
//!
//! [`EcsApp::add_3d`] turns on 3D drawing: [`Camera3D`], [`AmbientLight`] and [`Models`]
//! resources, a [`MeshQueue`] and a [`LightQueue`], and built-in [`Stage::Render`] systems
//! that queue every entity with a [`Transform3D`] and a [`MeshInstance`], [`ModelInstance`],
//! [`DirectionalLight`] or [`PointLight`]. The meshes are drawn first, then the sprites on
//! top.
//!
//! With the `physics` feature, [`EcsApp::add_physics`] adds the `strata_physics` step to
//! `FixedUpdate`. With the `audio` feature, [`EcsApp::add_audio`] adds an
//! [`AudioEngine`](strata_audio::AudioEngine) and runs positional audio in `Last`. With the
//! `assets` feature, [`EcsApp::add_assets`] adds an
//! [`AssetServer`](strata_assets::AssetServer) and a
//! [`TypeRegistry`](strata_ecs::TypeRegistry) for scenes. With the `editor` feature,
//! [`EcsApp::add_editor`] adds the `F12` editor overlay.

use crate::platform::{Gamepads, apply_window_event};
use crate::runtime::Runtime;
use crate::{EngineConfig, Renderer2D};
use std::time::Duration;
use strata_core::TimestepError;
use strata_core::Transform3D;
use strata_ecs::{IntoSystem, Schedule, Stage, SystemError, World};
use strata_ecs::{Query, Res, ResMut};
use strata_input::{InputPhase, InputState};
use strata_render::{
    AmbientLight, Camera2D, Camera3D, DirectionalLight, MeshDraw, MeshInstance, Model, ModelId,
    ModelInstance, PointLight, Sprite,
};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

/// Longest frame the simulation advances by, matching [`strata_core::Clock`]'s default.
const MAX_FRAME_DELTA: Duration = Duration::from_millis(250);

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

/// Meshes to draw this frame. [`Stage::Render`] systems push into it (the system added by
/// [`EcsApp::add_3d`] pushes every [`MeshInstance`]); the app hands it to the renderer and
/// clears it every frame. Capacity is reused across frames.
#[derive(Debug, Default)]
pub struct MeshQueue {
    draws: Vec<MeshDraw>,
}

impl MeshQueue {
    /// Queues a mesh.
    pub fn push(&mut self, draw: MeshDraw) {
        self.draws.push(draw);
    }

    /// Number of queued meshes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.draws.len()
    }

    /// Whether no meshes are queued.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.draws.is_empty()
    }

    /// The queued meshes.
    #[must_use]
    pub fn draws(&self) -> &[MeshDraw] {
        &self.draws
    }
}

/// The [`Stage::Render`] system [`EcsApp::add_3d`] adds: queues every entity with a
/// [`Transform3D`] and a [`MeshInstance`].
#[allow(clippy::needless_pass_by_value)] // System parameters are taken by value.
pub fn queue_mesh_instances(
    mut queue: ResMut<MeshQueue>,
    mut meshes: Query<(&Transform3D, &MeshInstance)>,
) {
    meshes.for_each(|(transform, instance)| {
        queue.push(MeshDraw {
            mesh: instance.mesh,
            material: instance.material,
            transform: transform.matrix(),
        });
    });
}

/// The models [`ModelInstance`] components draw, by [`ModelId`]. Add models in an
/// [`EcsApp::on_init`] hook (for glTF, with `Renderer2D::create_model`).
#[derive(Debug, Default)]
pub struct Models {
    models: Vec<Model>,
}

impl Models {
    /// Stores `model` and returns its id.
    ///
    /// # Panics
    /// If more than `u32::MAX` models are added.
    pub fn add(&mut self, model: Model) -> ModelId {
        let id = ModelId(u32::try_from(self.models.len()).expect("too many models"));
        self.models.push(model);
        id
    }

    /// The model `id`, if it exists.
    #[must_use]
    pub fn get(&self, id: ModelId) -> Option<&Model> {
        self.models.get(id.0 as usize)
    }

    /// The model `id`, to change.
    pub fn get_mut(&mut self, id: ModelId) -> Option<&mut Model> {
        self.models.get_mut(id.0 as usize)
    }

    /// Number of models.
    #[must_use]
    pub fn len(&self) -> usize {
        self.models.len()
    }

    /// Whether there are no models.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }
}

/// The [`Stage::Render`] system [`EcsApp::add_3d`] adds: queues every part of every entity's
/// [`ModelInstance`], placed by its [`Transform3D`]. Unknown model ids draw nothing.
#[allow(clippy::needless_pass_by_value)] // System parameters are taken by value.
pub fn queue_model_instances(
    mut queue: ResMut<MeshQueue>,
    models: Res<Models>,
    mut instances: Query<(&Transform3D, &ModelInstance)>,
) {
    instances.for_each(|(transform, instance)| {
        if let Some(model) = models.get(instance.model) {
            queue.draws.extend(model.draws(transform.matrix()));
        }
    });
}

/// Lights for this frame, beside the [`AmbientLight`] resource. [`Stage::Render`] systems
/// push into it (the system added by [`EcsApp::add_3d`] pushes every light component); the
/// app hands it to the renderer and clears it every frame. Capacity is reused across frames.
#[derive(Debug, Default)]
pub struct LightQueue {
    directional: Vec<DirectionalLight>,
    point: Vec<PointLight>,
}

impl LightQueue {
    /// Queues a directional light (world space).
    pub fn push_directional(&mut self, light: DirectionalLight) {
        self.directional.push(light);
    }

    /// Queues a point light (world space).
    pub fn push_point(&mut self, light: PointLight) {
        self.point.push(light);
    }

    /// The queued directional lights.
    #[must_use]
    pub fn directional(&self) -> &[DirectionalLight] {
        &self.directional
    }

    /// The queued point lights.
    #[must_use]
    pub fn point(&self) -> &[PointLight] {
        &self.point
    }
}

/// The [`Stage::Render`] system [`EcsApp::add_3d`] adds: queues every light component, placed
/// by its entity's [`Transform3D`]. A [`PointLight`]'s `position` is an offset in the entity's
/// space (zero puts it at the entity); a [`DirectionalLight`]'s `direction` is turned by the
/// entity's rotation.
#[allow(clippy::needless_pass_by_value)] // System parameters are taken by value.
pub fn queue_lights(
    mut queue: ResMut<LightQueue>,
    mut directional: Query<(&Transform3D, &DirectionalLight)>,
    mut point: Query<(&Transform3D, &PointLight)>,
) {
    directional.for_each(|(transform, light)| {
        queue.push_directional(DirectionalLight {
            direction: transform.rotation * light.direction,
            ..*light
        });
    });
    point.for_each(|(transform, light)| {
        queue.push_point(PointLight {
            position: transform.matrix().transform_point3(light.position),
            ..*light
        });
    });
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
    started: bool,
    #[cfg(feature = "editor")]
    editor: EditorSlot,
}

/// The editor overlay: requested before the window exists, created with it.
#[cfg(feature = "editor")]
#[derive(Default)]
enum EditorSlot {
    #[default]
    Off,
    Requested {
        open: bool,
    },
    Ready(Box<strata_editor::Editor>),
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
            started: false,
            #[cfg(feature = "editor")]
            editor: EditorSlot::Off,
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

    /// Turns on 3D drawing: inserts a [`Camera3D`] resource (unless present; it is resized
    /// with the window), an [`AmbientLight`] and [`Models`] (unless present), a [`MeshQueue`]
    /// and a [`LightQueue`], and registers [`queue_mesh_instances`],
    /// [`queue_model_instances`] and [`queue_lights`] in [`Stage::Render`]. Create meshes,
    /// materials and models in an [`EcsApp::on_init`] hook and spawn entities with a
    /// [`Transform3D`] and a [`MeshInstance`] or [`ModelInstance`]; light the scene with
    /// entities carrying a [`DirectionalLight`] or [`PointLight`] (with no light entities,
    /// only the ambient light shows). Remove the `Camera3D` resource to stop drawing in 3D.
    ///
    /// # Errors
    /// Never fails in practice; returns the [`SystemError`] of registration for uniformity.
    pub fn add_3d(&mut self) -> Result<&mut Self, SystemError> {
        if !self.world.contains_resource::<Camera3D>() {
            self.world.insert_resource(Camera3D::default());
        }
        if !self.world.contains_resource::<MeshQueue>() {
            self.world.insert_resource(MeshQueue::default());
        }
        if !self.world.contains_resource::<AmbientLight>() {
            self.world.insert_resource(AmbientLight::default());
        }
        if !self.world.contains_resource::<LightQueue>() {
            self.world.insert_resource(LightQueue::default());
        }
        if !self.world.contains_resource::<Models>() {
            self.world.insert_resource(Models::default());
        }
        self.add_system(Stage::Render, queue_mesh_instances)?
            .add_system(Stage::Render, queue_model_instances)?
            .add_system(Stage::Render, queue_lights)
    }

    /// Adds 2D physics: inserts [`PhysicsSettings`](strata_physics::PhysicsSettings) (with
    /// the app's fixed step), [`PhysicsWorld`](strata_physics::PhysicsWorld) and
    /// [`Events<CollisionEvent>`](strata_physics::CollisionEvent), and registers
    /// [`physics_step`](strata_physics::physics_step) in [`Stage::FixedUpdate`].
    ///
    /// Systems run in registration order, so `FixedUpdate` systems added before this call see
    /// positions before the step (e.g. to set velocities from input), and those added after it
    /// see the step's results and collision events. Change the settings (gravity, solver
    /// iterations) through the resource.
    ///
    /// # Errors
    /// Never fails in practice; returns the [`SystemError`] of registration for uniformity.
    #[cfg(feature = "physics")]
    pub fn add_physics(&mut self) -> Result<&mut Self, SystemError> {
        let step = self.runtime.timestep.step_duration().as_secs_f32();
        strata_physics::init(&mut self.world, strata_physics::PhysicsSettings::new(step));
        self.add_system(Stage::FixedUpdate, strata_physics::physics_step)
    }

    /// Adds audio: inserts an [`AudioEngine`](strata_audio::AudioEngine) on the default output
    /// device (or the null backend, with a warning, if none is available, FR-4.7) unless one
    /// is already present, and registers [`update_audio`](strata_audio::update_audio) in
    /// [`Stage::Last`]. Insert `AudioEngine::null()` first to force silence.
    ///
    /// # Errors
    /// Never fails in practice; returns the [`SystemError`] of registration for uniformity.
    #[cfg(feature = "audio")]
    pub fn add_audio(&mut self) -> Result<&mut Self, SystemError> {
        if !self.world.contains_resource::<strata_audio::AudioEngine>() {
            self.world.insert_resource(strata_audio::AudioEngine::new());
        }
        self.add_system(Stage::Last, strata_audio::update_audio)
    }

    /// Adds asset loading: inserts an [`AssetServer`](strata_assets::AssetServer) reading
    /// from `root` (unless one is present), a [`TypeRegistry`](strata_ecs::TypeRegistry) with
    /// the engine's components (unless one is present) and
    /// [`Events<AssetEvent>`](strata_assets::AssetEvent), filled from the server in
    /// [`Stage::First`] each frame. In debug builds the asset folder is watched and changed
    /// files are reloaded (FR-5.2); a watcher that cannot start is logged and skipped.
    ///
    /// # Errors
    /// Never fails in practice; returns the [`SystemError`] of registration for uniformity.
    #[cfg(feature = "assets")]
    pub fn add_assets(
        &mut self,
        root: impl Into<std::path::PathBuf>,
    ) -> Result<&mut Self, SystemError> {
        use strata_assets::{AssetEvent, AssetServer};
        if !self.world.contains_resource::<AssetServer>() {
            self.world.insert_resource(AssetServer::new(root));
        }
        if let Some(server) = self.world.resource::<AssetServer>() {
            match server.watch_for_changes() {
                Ok(true) => {}
                Ok(false) => log::debug!("asset hot reload is off in this build"),
                Err(error) => log::warn!("asset hot reload unavailable: {error}"),
            }
        }
        if !self.world.contains_resource::<strata_ecs::TypeRegistry>() {
            self.world.insert_resource(engine_type_registry());
        }
        self.world.add_event::<AssetEvent>();
        self.add_system(Stage::First, forward_asset_events)
    }

    /// Adds the editor overlay (FR-5.5), opened and closed with `F12`: a scene hierarchy, an
    /// inspector that edits registered components live, and frame diagnostics. Inserts the
    /// [`engine_type_registry`] unless a [`TypeRegistry`](strata_ecs::TypeRegistry) is
    /// present; register your own components in that resource to inspect them.
    ///
    /// While the overlay has keyboard or mouse focus (a text field is active or the pointer
    /// is over a panel) input does not reach [`InputState`], except releases of keys and
    /// buttons the game holds.
    #[cfg(feature = "editor")]
    pub fn add_editor(&mut self) -> &mut Self {
        if !self.world.contains_resource::<strata_ecs::TypeRegistry>() {
            self.world.insert_resource(engine_type_registry());
        }
        if matches!(self.editor, EditorSlot::Off) {
            self.editor = EditorSlot::Requested { open: false };
        }
        self
    }

    /// Opens or closes the editor overlay, as `F12` does. Before the window exists this sets
    /// whether it starts open. Does nothing without [`EcsApp::add_editor`].
    #[cfg(feature = "editor")]
    pub fn set_editor_open(&mut self, open: bool) -> &mut Self {
        match &mut self.editor {
            EditorSlot::Off => {}
            EditorSlot::Requested { open: start_open } => *start_open = open,
            EditorSlot::Ready(editor) => editor.set_open(open),
        }
        self
    }

    /// Runs one frame of the simulation without a window or GPU: every stage but drawing.
    /// The first call runs [`Stage::Startup`] ([`EcsApp::on_init`] hooks are skipped, since
    /// they need the GPU). Input comes only from what systems or the caller put in
    /// [`InputState`].
    ///
    /// Use it for tests, replays and servers. `frame_delta` is clamped like a real frame
    /// (250 ms).
    pub fn update(&mut self, frame_delta: Duration) {
        if !self.started {
            self.started = true;
            self.world.insert_resource(self.runtime.camera.clone());
            let result = self.schedule.run_stage(Stage::Startup, &mut self.world);
            self.report(result);
        }
        self.simulate(frame_delta.min(MAX_FRAME_DELTA));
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
        self.started = true;
        if let Some(gamepads) = Gamepads::new() {
            if let Some(input) = self.world.resource_mut::<InputState>() {
                gamepads.register_connected(input);
            }
            self.gamepads = Some(gamepads);
        }

        #[cfg(feature = "editor")]
        if let EditorSlot::Requested { open } = self.editor {
            if let (Some(window), Some(context)) = (self.runtime.window(), self.runtime.context()) {
                let mut editor =
                    strata_editor::Editor::new(window, context.device(), context.surface_format());
                editor.set_open(open);
                self.editor = EditorSlot::Ready(Box::new(editor));
            }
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
        let viewport = self.runtime.camera.viewport_size();
        if let Some(camera) = self.world.resource_mut::<Camera3D>() {
            camera.viewport = viewport;
        }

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
        // Editor edits land before the systems run, so this frame already shows them.
        #[cfg(feature = "editor")]
        self.update_editor(frame_dt);
        self.simulate(frame_dt);

        let clear = self
            .world
            .resource::<ClearColor>()
            .map_or_else(ClearColor::default, |c| *c);
        #[cfg(feature = "editor")]
        let overlay = match &mut self.editor {
            EditorSlot::Ready(editor) => {
                Some(editor.as_mut() as &mut dyn strata_render::FrameOverlay)
            }
            _ => None,
        };
        #[cfg(not(feature = "editor"))]
        let overlay = None;
        self.runtime.render(clear.0, overlay);

        if self
            .world
            .resource::<AppExit>()
            .is_some_and(|e| e.is_requested())
        {
            event_loop.exit();
        }
    }

    #[cfg(feature = "editor")]
    fn update_editor(&mut self, frame_time: Duration) {
        let (EditorSlot::Ready(editor), Some(window), Some(context)) = (
            &mut self.editor,
            self.runtime.window(),
            self.runtime.context(),
        ) else {
            return;
        };
        let render = context.last_stats();
        let stats = strata_editor::FrameStats {
            frame_time,
            draw_calls: render.draw_calls,
            meshes_drawn: render.meshes_drawn,
            meshes_culled: render.meshes_culled,
        };
        editor.update(window, &mut self.world, stats);
    }

    /// Runs every stage for one frame and hands the draw data to the runtime.
    fn simulate(&mut self, frame_dt: Duration) {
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
                world.begin_event_tick();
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
        match (
            self.world.resource::<Camera3D>(),
            self.runtime.camera3d.as_mut(),
        ) {
            (Some(camera), Some(current)) => current.clone_from(&camera),
            (Some(camera), None) => self.runtime.camera3d = Some(camera.clone()),
            (None, _) => self.runtime.camera3d = None,
        }
        if let Some(queue) = self.world.resource_mut::<MeshQueue>() {
            std::mem::swap(&mut queue.draws, &mut self.runtime.queued_meshes);
            queue.draws.clear();
        } else {
            self.runtime.queued_meshes.clear();
        }
        if let Some(queue) = self.world.resource_mut::<LightQueue>() {
            let lights = &mut self.runtime.lights;
            std::mem::swap(&mut queue.directional, &mut lights.directional);
            std::mem::swap(&mut queue.point, &mut lights.point);
            queue.directional.clear();
            queue.point.clear();
            lights.ambient = self
                .world
                .resource::<AmbientLight>()
                .map_or(AmbientLight::NONE, |ambient| *ambient);
        }

        let result = self.schedule.run_stage(Stage::Last, &mut self.world);
        self.report(result);
        if let Some(input) = self.world.resource_mut::<InputState>() {
            input.end_frame();
        }
        self.world.end_event_frame();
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
        #[cfg(feature = "editor")]
        let consumed = match (&mut self.editor, self.runtime.window()) {
            (EditorSlot::Ready(editor), Some(window)) => editor.on_window_event(window, &event),
            _ => false,
        };
        #[cfg(not(feature = "editor"))]
        let consumed = false;
        if let Some(input) = self.world.resource_mut::<InputState>() {
            if consumed {
                #[cfg(feature = "editor")]
                crate::platform::apply_held_release(input, &event);
            } else {
                apply_window_event(input, &event);
            }
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                self.runtime.resize(size);
                if let Some(camera) = self.world.resource_mut::<Camera2D>() {
                    camera.resize(size.width, size.height);
                }
                if let Some(camera) = self.world.resource_mut::<Camera3D>() {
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

/// The registry [`EcsApp::add_assets`] and [`EcsApp::add_editor`] insert: the engine's
/// reflectable components (`Transform2D`, `Transform3D`, `Sprite`, `MeshInstance`,
/// `ModelInstance`, `DirectionalLight`, `PointLight`, and with the `physics` feature
/// `RigidBody` and `Collider`).
#[must_use]
pub fn engine_type_registry() -> strata_ecs::TypeRegistry {
    let mut registry = strata_ecs::TypeRegistry::with_core_types();
    strata_render::register_types(&mut registry).unwrap_or_else(|_| unreachable!("fresh registry"));
    #[cfg(feature = "physics")]
    strata_physics::register_types(&mut registry)
        .unwrap_or_else(|_| unreachable!("fresh registry"));
    registry
}

#[cfg(feature = "assets")]
#[allow(clippy::needless_pass_by_value)] // System parameters are taken by value.
fn forward_asset_events(
    server: strata_ecs::Res<strata_assets::AssetServer>,
    mut events: strata_ecs::ResMut<strata_ecs::Events<strata_assets::AssetEvent>>,
) {
    for event in server.poll_events() {
        events.send(event);
    }
}
