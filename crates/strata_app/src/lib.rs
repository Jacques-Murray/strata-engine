#![forbid(unsafe_code)]

use std::sync::Arc;
use strata_core::{Clock, FixedTimestep, GameLogic, TimestepError};
use strata_render::{Camera2D, RenderContext, SamplerFilter, Sprite, SpriteBatcher, TextureId};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

/// Re-export of the render crate so games need not depend on it directly.
pub use strata_render;

/// Initial sprite queue capacity; matches the renderer's default batch size.
const INITIAL_SPRITE_CAPACITY: usize = 10_000;

/// Renderer frontend handed to [`GameLogic`] hooks: texture creation, camera control,
/// and sprite submission, without exposing raw `wgpu` objects.
pub struct Renderer2D<'a> {
    context: &'a mut RenderContext,
    camera: &'a mut Camera2D,
    queued_sprites: &'a mut Vec<Sprite>,
}

impl Renderer2D<'_> {
    /// Uploads raw RGBA8 pixels (`width * height * 4` bytes) and returns the texture's id.
    ///
    /// # Errors
    /// Returns an error string if the dimensions or pixel buffer length are invalid.
    pub fn create_texture_rgba8(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        filter: SamplerFilter,
        label: Option<&str>,
    ) -> Result<TextureId, String> {
        self.context
            .create_texture_rgba8(width, height, rgba, filter, label)
    }

    /// Decodes PNG/JPEG bytes, uploads them, and returns the texture's id.
    ///
    /// # Errors
    /// Returns an error string if image decoding fails.
    pub fn create_texture_from_bytes(
        &mut self,
        bytes: &[u8],
        filter: SamplerFilter,
        label: Option<&str>,
    ) -> Result<TextureId, String> {
        self.context.create_texture_from_bytes(bytes, filter, label)
    }

    /// Mutable access to the active 2D orthographic camera.
    pub const fn camera_mut(&mut self) -> &mut Camera2D {
        self.camera
    }

    /// Queues a sprite for batched rendering this frame.
    pub fn draw_sprite(&mut self, sprite: Sprite) {
        self.queued_sprites.push(sprite);
    }

    /// Returns the number of GPU draw calls issued on the previous frame.
    #[must_use]
    pub const fn last_draw_calls(&self) -> u32 {
        self.context.last_draw_calls()
    }
}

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

/// Core engine runner managing the OS event loop, fixed timestep, and 2D render context.
pub struct EngineApp<G: for<'a> GameLogic<Renderer2D<'a>>> {
    config: EngineConfig,
    game: G,
    clock: Clock,
    timestep: FixedTimestep,
    window: Option<Arc<Window>>,
    renderer: Option<RenderContext>,
    camera: Camera2D,
    queued_sprites: Vec<Sprite>,
}

impl<G: for<'a> GameLogic<Renderer2D<'a>>> EngineApp<G> {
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
            // Real dimensions are applied in `resumed` once the window exists.
            camera: Camera2D::new(1, 1),
            queued_sprites: Vec::with_capacity(INITIAL_SPRITE_CAPACITY),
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

    fn redraw(&mut self) {
        let frame_dt = self.clock.tick();

        let game = &mut self.game;
        let alpha = self.timestep.accumulate_and_step(frame_dt, |fixed_dt| {
            game.on_fixed_update(fixed_dt);
        });

        self.game.on_update(frame_dt);

        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };

        // Retains capacity across frames (NFR-5.3).
        self.queued_sprites.clear();
        self.game.on_render(
            &mut Renderer2D {
                context: renderer,
                camera: &mut self.camera,
                queued_sprites: &mut self.queued_sprites,
            },
            alpha,
        );

        let [r, g, b, a] = self.game.clear_color();
        let sprites = &self.queued_sprites;
        let result = renderer.render_frame(
            wgpu::Color { r, g, b, a },
            &self.camera,
            |batcher: &mut SpriteBatcher| {
                for sprite in sprites {
                    batcher.draw(*sprite);
                }
            },
        );
        if let Err(e) = result {
            log::error!("Render error: {e}");
        }
    }
}

impl<G: for<'a> GameLogic<Renderer2D<'a>>> ApplicationHandler for EngineApp<G> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attrs = Window::default_attributes().with_title(&self.config.title);
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("Window creation failed"),
        );
        let mut renderer = pollster::block_on(RenderContext::new(Arc::clone(&window)))
            .expect("Renderer initialization failed");

        let size = renderer.surface_size();
        self.camera.resize(size.width, size.height);

        self.game.on_init(&mut Renderer2D {
            context: &mut renderer,
            camera: &mut self.camera,
            queued_sprites: &mut self.queued_sprites,
        });

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.clock = Clock::default();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                self.camera.resize(new_size.width, new_size.height);
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(new_size);
                }
                self.game.on_resize(new_size.width, new_size.height);
            }
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }
}
