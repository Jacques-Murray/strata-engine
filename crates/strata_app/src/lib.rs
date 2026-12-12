#![forbid(unsafe_code)]
//! Application runners for Strata Engine.
//!
//! - [`EngineApp`] drives a single [`GameLogic`] implementation (Phases 1–2).
//! - [`ecs::EcsApp`] (Cargo feature `ecs`) drives an ECS [`World`](strata_ecs::World) and
//!   [`Schedule`](strata_ecs::Schedule), with keyboard, mouse and gamepad input (Phase 3).
//!   The `physics` and `audio` features add `strata_physics` and `strata_audio` (Phase 4);
//!   the `assets` feature adds `strata_assets`, and the `editor` feature the F12 editor
//!   overlay from `strata_editor` (Phase 5; it needs Rust 1.95).
//!
//! Both own the OS event loop, the window, the GPU context and the fixed timestep. Platform
//! input from `winit` and `gilrs` is translated into `strata_input` types here, so game code
//! never depends on the windowing layer.

#[cfg(feature = "ecs")]
pub mod ecs;
#[cfg(feature = "ecs")]
mod platform;
mod runtime;

use runtime::Runtime;
use strata_core::{GameLogic, TimestepError};
use strata_render::{Camera2D, RenderContext, SamplerFilter, Sprite, TextureId};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::WindowId,
};

#[cfg(feature = "assets")]
pub use strata_assets;
#[cfg(feature = "audio")]
pub use strata_audio;
/// Re-exports so games need not depend on these crates directly.
#[cfg(feature = "ecs")]
pub use strata_ecs;
#[cfg(feature = "editor")]
pub use strata_editor;
#[cfg(feature = "ecs")]
pub use strata_input;
#[cfg(feature = "physics")]
pub use strata_physics;
pub use strata_render;

/// Renderer frontend handed to game code: texture creation, camera control, and sprite
/// submission, without exposing raw `wgpu` objects.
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

    /// Loads a PNG or JPEG through `server` and returns its texture id at once; the image
    /// appears when decoded and is re-uploaded whenever the file is reloaded (FR-5.2). See
    /// [`RenderContext::load_texture`].
    ///
    /// # Errors
    /// Returns an error string if the path is outside the asset root.
    #[cfg(feature = "assets")]
    pub fn load_texture(
        &mut self,
        server: &strata_assets::AssetServer,
        path: impl AsRef<std::path::Path>,
        filter: SamplerFilter,
    ) -> Result<TextureId, String> {
        self.context.load_texture(server, path, filter)
    }

    /// Uses the WGSL file at `path` as the sprite shader, recompiled whenever it changes; a
    /// version with errors is logged and the previous one kept. See
    /// [`RenderContext::load_sprite_shader`].
    ///
    /// # Errors
    /// Returns an error string if the path is outside the asset root.
    #[cfg(feature = "assets")]
    pub fn load_sprite_shader(
        &mut self,
        server: &strata_assets::AssetServer,
        path: impl AsRef<std::path::Path>,
    ) -> Result<(), String> {
        self.context.load_sprite_shader(server, path)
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

/// Runs a single [`GameLogic`] implementation: OS event loop, fixed timestep and 2D renderer.
pub struct EngineApp<G: for<'a> GameLogic<Renderer2D<'a>>> {
    runtime: Runtime,
    game: G,
}

impl<G: for<'a> GameLogic<Renderer2D<'a>>> EngineApp<G> {
    /// Creates a new engine instance wrapping the provided [`GameLogic`] implementation.
    ///
    /// # Errors
    /// Returns [`TimestepError`] if `config.fixed_tick_hz` is invalid.
    pub fn new(config: EngineConfig, game: G) -> Result<Self, TimestepError> {
        Ok(Self {
            runtime: Runtime::new(config)?,
            game,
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
        let frame_dt = self.runtime.clock.tick();

        let game = &mut self.game;
        let alpha = self
            .runtime
            .timestep
            .accumulate_and_step(frame_dt, |fixed_dt| game.on_fixed_update(fixed_dt));

        self.game.on_update(frame_dt);

        // Retains capacity across frames (NFR-5.3).
        self.runtime.queued_sprites.clear();
        let Some(mut renderer) = self.runtime.renderer() else {
            return;
        };
        self.game.on_render(&mut renderer, alpha);
        self.runtime.render(self.game.clear_color(), None);
    }
}

impl<G: for<'a> GameLogic<Renderer2D<'a>>> ApplicationHandler for EngineApp<G> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        match self.runtime.ensure_window(event_loop) {
            Ok(true) => {
                if let Some(mut renderer) = self.runtime.renderer() {
                    self.game.on_init(&mut renderer);
                }
            }
            Ok(false) => {}
            Err(e) => {
                log::error!("{e}");
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                self.runtime.resize(new_size);
                self.game.on_resize(new_size.width, new_size.height);
            }
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        self.runtime.request_redraw();
    }
}
