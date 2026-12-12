//! State shared by every runner: window, GPU context, frame clock, fixed timestep, cameras and
//! the per-frame sprite and mesh lists.

use crate::{EngineConfig, Renderer2D};
use std::sync::Arc;
use strata_core::{Clock, FixedTimestep, TimestepError};
use strata_render::{
    Camera2D, Camera3D, FrameOverlay, Lights, MeshDraw, RenderContext, Scene3D, Sprite,
    SpriteBatcher,
};
use winit::dpi::PhysicalSize;
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

/// Initial sprite queue capacity; matches the renderer's default batch size.
const INITIAL_SPRITE_CAPACITY: usize = 10_000;

pub struct Runtime {
    pub config: EngineConfig,
    pub clock: Clock,
    pub timestep: FixedTimestep,
    pub camera: Camera2D,
    /// Sprites to draw this frame. Capacity is retained across frames (NFR-5.3).
    pub queued_sprites: Vec<Sprite>,
    /// The 3D camera; while `None`, no 3D pass is drawn.
    pub camera3d: Option<Camera3D>,
    /// Meshes to draw this frame. Capacity is retained across frames.
    pub queued_meshes: Vec<MeshDraw>,
    /// The 3D lights. They persist between frames; `EcsApp` refills them every frame.
    pub lights: Lights,
    window: Option<Arc<Window>>,
    renderer: Option<RenderContext>,
}

impl Runtime {
    pub fn new(config: EngineConfig) -> Result<Self, TimestepError> {
        let timestep = FixedTimestep::from_hz(config.fixed_tick_hz)?;
        Ok(Self {
            config,
            clock: Clock::default(),
            timestep,
            // Real dimensions are applied once the window exists.
            camera: Camera2D::new(1, 1),
            queued_sprites: Vec::with_capacity(INITIAL_SPRITE_CAPACITY),
            camera3d: None,
            queued_meshes: Vec::new(),
            lights: Lights::sun(),
            window: None,
            renderer: None,
        })
    }

    /// Creates the window and GPU context on the first `resumed` event (FR-1.4).
    ///
    /// Returns `Ok(true)` if they were created by this call, `Ok(false)` if they already
    /// existed.
    pub fn ensure_window(&mut self, event_loop: &ActiveEventLoop) -> Result<bool, String> {
        if self.window.is_some() {
            return Ok(false);
        }

        let attrs = Window::default_attributes().with_title(&self.config.title);
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .map_err(|e| format!("Window creation failed: {e}"))?,
        );
        let renderer = pollster::block_on(RenderContext::new(Arc::clone(&window)))
            .map_err(|e| format!("Renderer initialization failed: {e}"))?;

        let size = renderer.surface_size();
        self.camera.resize(size.width, size.height);
        if let Some(camera) = self.camera3d.as_mut() {
            camera.resize(size.width, size.height);
        }
        self.window = Some(window);
        self.renderer = Some(renderer);
        // Don't count initialization time as the first frame's delta.
        self.clock = Clock::default();
        Ok(true)
    }

    /// The renderer frontend, once the GPU context exists.
    pub fn renderer(&mut self) -> Option<Renderer2D<'_>> {
        Some(Renderer2D {
            context: self.renderer.as_mut()?,
            camera: &mut self.camera,
            queued_sprites: &mut self.queued_sprites,
            camera3d: &mut self.camera3d,
            queued_meshes: &mut self.queued_meshes,
            lights: &mut self.lights,
        })
    }

    /// The window, once created.
    #[cfg_attr(not(feature = "editor"), allow(dead_code))]
    pub const fn window(&self) -> Option<&Arc<Window>> {
        self.window.as_ref()
    }

    /// The GPU context, once created.
    #[cfg_attr(not(feature = "editor"), allow(dead_code))]
    pub const fn context(&self) -> Option<&RenderContext> {
        self.renderer.as_ref()
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        self.camera.resize(size.width, size.height);
        if let Some(camera) = self.camera3d.as_mut() {
            camera.resize(size.width, size.height);
        }
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.resize(size);
        }
    }

    /// Draws `queued_meshes` seen from `camera3d` (if set) over `clear_color`, then
    /// `queued_sprites` with `camera`, then `overlay` on top.
    pub fn render(&mut self, [r, g, b, a]: [f64; 4], overlay: Option<&mut dyn FrameOverlay>) {
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        let sprites = &self.queued_sprites;
        let scene = self.camera3d.as_ref().map(|camera| Scene3D {
            camera,
            draws: &self.queued_meshes,
            lights: &self.lights,
        });
        let result = renderer.render_scene(
            wgpu::Color { r, g, b, a },
            scene,
            &self.camera,
            |batcher: &mut SpriteBatcher| {
                for sprite in sprites {
                    batcher.draw(*sprite);
                }
            },
            overlay,
        );
        if let Err(e) = result {
            log::error!("Render error: {e}");
        }
    }

    pub fn request_redraw(&self) {
        if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }
}
