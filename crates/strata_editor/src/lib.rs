#![forbid(unsafe_code)]
//! In-engine editor overlay for Strata Engine (FR-5.5), drawn with `egui`.
//!
//! [`Editor`] adds three floating panels over the running game, toggled with `F12`:
//!
//! - **Hierarchy:** every entity, labelled by its `Name` component when it has one, with
//!   spawn, duplicate and despawn buttons.
//! - **Inspector:** the selected entity's registered components (see
//!   [`TypeRegistry`]), edited live: each change rebuilds the
//!   component from the edited value, so the game sees it in the same frame.
//! - **Diagnostics:** FPS, frame time with a graph of the last 240 frames, draw calls and the
//!   entity count.
//!
//! The overlay is drawn in its own render pass after the scene (a
//! [`FrameOverlay`]). While it has keyboard or mouse focus,
//! [`Editor::on_window_event`] reports events as consumed so the runner keeps them from the
//! game.
//!
//! `strata_app`'s `editor` feature wires this up (`EcsApp::add_editor`); use the type directly
//! only with a custom runner. This crate needs Rust 1.95 (egui 0.38); the rest of the engine
//! does not.

mod renderer;
mod ui;

use egui_winit::winit;
use renderer::EguiRenderer;
use std::time::Duration;
use strata_ecs::{TypeRegistry, World};
use strata_render::{FrameOverlay, OverlayTarget, wgpu};
use ui::EditorUi;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::Window;

pub use egui;

/// The key that opens and closes the overlay.
pub const TOGGLE_KEY: KeyCode = KeyCode::F12;

/// Per-frame numbers shown in the Diagnostics panel.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FrameStats {
    /// Time since the previous frame.
    pub frame_time: Duration,
    /// GPU draw calls issued for the previous frame (meshes and sprites).
    pub draw_calls: u32,
    /// Meshes drawn in the previous frame.
    pub meshes_drawn: u32,
    /// Meshes the previous frame skipped because they were outside the view (FR-6.5).
    pub meshes_culled: u32,
}

/// The editor overlay: input handling, panels and drawing.
pub struct Editor {
    ctx: egui::Context,
    state: egui_winit::State,
    renderer: EguiRenderer,
    ui: EditorUi,
    /// Used when the world has no [`TypeRegistry`] resource.
    fallback_registry: TypeRegistry,
    open: bool,
}

impl Editor {
    /// Creates a closed editor for `window`, drawing with `device` into surfaces of `format`.
    #[must_use]
    pub fn new(window: &Window, device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let ctx = egui::Context::default();
        #[allow(clippy::cast_possible_truncation)] // Scale factors are small.
        let scale = window.scale_factor() as f32;
        let max_texture_side = usize::try_from(device.limits().max_texture_dimension_2d).ok();
        let state = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            window,
            Some(scale),
            window.theme(),
            max_texture_side,
        );
        let mut fallback_registry = TypeRegistry::with_core_types();
        // A fresh registry cannot hold "Sprite" yet.
        let _ = strata_render::register_types(&mut fallback_registry);
        Self {
            ctx,
            state,
            renderer: EguiRenderer::new(device, format),
            ui: EditorUi::default(),
            fallback_registry,
            open: false,
        }
    }

    /// Whether the overlay is showing.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// Opens or closes the overlay.
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        if !open {
            self.renderer.clear_frame();
        }
    }

    /// The entity selected in the Hierarchy, if any.
    #[must_use]
    pub const fn selected(&self) -> Option<strata_ecs::Entity> {
        self.ui.selected()
    }

    /// Selects an entity for the Inspector (`None` clears the selection).
    pub fn select(&mut self, entity: Option<strata_ecs::Entity>) {
        self.ui.select(entity);
    }

    /// Handles a window event. [`TOGGLE_KEY`] opens or closes the overlay. Returns `true` if
    /// the event belongs to the overlay (a toggle, or input while the overlay has keyboard or
    /// mouse focus) and must not reach the game.
    pub fn on_window_event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        if let WindowEvent::KeyboardInput {
            event:
                KeyEvent {
                    physical_key: PhysicalKey::Code(TOGGLE_KEY),
                    state,
                    repeat,
                    ..
                },
            ..
        } = event
        {
            if *state == ElementState::Pressed && !repeat {
                self.set_open(!self.open);
            }
            return true;
        }
        if !self.open {
            return false;
        }
        let response = self.state.on_window_event(window, event);
        if response.repaint {
            window.request_redraw();
        }
        response.consumed
    }

    /// Records this frame's diagnostics and, while open, lays out the panels for `world`.
    /// Call once per frame after the game's systems have run and before rendering with this
    /// editor as the overlay. Edits made in the panels are applied to `world` immediately.
    pub fn update(&mut self, window: &Window, world: &mut World, stats: FrameStats) {
        self.ui.record(stats);
        if !self.open {
            return;
        }
        let input = self.state.take_egui_input(window);
        // Take the registry out so panels can borrow it while editing the world.
        let registry = world.remove_resource::<TypeRegistry>();
        let output = {
            let registry = registry.as_ref().unwrap_or(&self.fallback_registry);
            let panels = &mut self.ui;
            self.ctx
                .run_ui(input, |ui| panels.show(ui, world, registry))
        };
        if let Some(registry) = registry {
            world.insert_resource(registry);
        }
        self.state
            .handle_platform_output(window, output.platform_output);
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        self.renderer
            .set_frame(primitives, output.textures_delta, output.pixels_per_point);
    }
}

impl FrameOverlay for Editor {
    fn draw(&mut self, target: OverlayTarget<'_>) {
        if self.renderer.has_work() {
            self.renderer.draw(target);
        }
    }
}
