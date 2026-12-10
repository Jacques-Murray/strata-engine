#![forbid(unsafe_code)]

use std::sync::Arc;
use strata_core::{Clock, FixedTimestep, GameLogic, TimestepError};
use strata_render::RenderContext;
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

/// Configuration options for launching the engine.
pub struct EngineConfig {
    pub title: String,
    pub fixed_tick_hz: f64,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            title: "Strata Engine".to_string(),
            fixed_tick_hz: 60.0,
        }
    }
}

/// Core engine runner managing the OS event loop, fixed timestep, and render context.
pub struct EngineApp<G: GameLogic> {
    config: EngineConfig,
    game: G,
    clock: Clock,
    timestep: FixedTimestep,
    window: Option<Arc<Window>>,
    renderer: Option<RenderContext>,
}

impl<G: GameLogic> EngineApp<G> {
    /// Creates a new engine instance wrapping the provided [`GameLogic`] implementation.
    ///
    /// # Errors
    /// Returns [`TimestepError`] if `config.fixed_tick_hz` is invalid.
    pub fn new(config: EngineConfig, game: G) -> Result<Self, TimestepError> {
        let timestep = FixedTimestep::from_hz(config.fixed_tick_hz)?;
        Ok(Self {
            config,
            game,
            clock: Clock::default(),
            timestep,
            window: None,
            renderer: None,
        })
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
}

impl<G: GameLogic> ApplicationHandler for EngineApp<G> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            let attrs = Window::default_attributes().with_title(&self.config.title);
            let window = Arc::new(
                event_loop
                    .create_window(attrs)
                    .expect("Window creation filed"),
            );
            let renderer = pollster::block_on(RenderContext::new(Arc::clone(&window)))
                .expect("Renderer initialization failed");

            self.window = Some(window);
            self.renderer = Some(renderer);
            self.clock = Clock::default();
            self.game.on_init();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(new_size);
                }
            }
            WindowEvent::RedrawRequested => {
                let frame_dt = self.clock.tick();

                let game = &mut self.game;
                let _alpha = self.timestep.accumulate_and_step(frame_dt, |fixed_dt| {
                    game.on_fixed_update(fixed_dt);
                });

                self.game.on_update(frame_dt);

                if let Some(renderer) = self.renderer.as_mut() {
                    let [r, g, b, a] = self.game.clear_color();
                    let clear_color = wgpu::Color { r, g, b, a };
                    if let Err(e) = renderer.render_clear(clear_color) {
                        log::error!("Render error: {e}");
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }
}
