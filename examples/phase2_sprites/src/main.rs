#![forbid(unsafe_code)]

//! Phase 2 demo: 2,500 textured, rotating, alpha-blended sprites from one procedural atlas,
//! rendered in a single batched draw call under an orbiting, zooming orthographic camera.

use std::time::Duration;
use strata_app::strata_render::{SamplerFilter, Sprite, TextureId, UvRect};
use strata_app::{EngineApp, EngineConfig, Renderer2D};
use strata_core::GameLogic;
use strata_core::math::Vec2;

const ATLAS_SIZE: u16 = 64;
const TILE_SIZE: u16 = ATLAS_SIZE / 2;
const GRID: u16 = 50;
const SPACING: f32 = 24.0;

struct Phase2SpritesDemo {
    atlas_id: Option<TextureId>,
    time: f32,
    frame_counter: u32,
}

impl Phase2SpritesDemo {
    const fn new() -> Self {
        Self {
            atlas_id: None,
            time: 0.0,
            frame_counter: 0,
        }
    }

    /// Generates a 64x64 RGBA8 atlas of four 32x32 tiles: orb, ring, diamond, rounded tile.
    fn build_procedural_atlas() -> Vec<u8> {
        let size = usize::from(ATLAS_SIZE);
        let mut data = vec![0u8; size * size * 4];
        let half = f32::from(TILE_SIZE) * 0.5 - 0.5;

        for y in 0..ATLAS_SIZE {
            for x in 0..ATLAS_SIZE {
                let lx = f32::from(x % TILE_SIZE) - half;
                let ly = f32::from(y % TILE_SIZE) - half;
                let dist = lx.hypot(ly);

                let rgba: [u8; 4] = match (x / TILE_SIZE, y / TILE_SIZE) {
                    // Top-left: soft glowing orb (alpha falls off with distance).
                    (0, 0) => {
                        let falloff = (1.0 - dist / 15.0).clamp(0.0, 1.0);
                        [255, 220, 130, unit_to_u8(falloff)]
                    }
                    // Top-right: crisp ring.
                    (1, 0) if (dist - 11.0).abs() < 2.5 => [110, 230, 255, 255],
                    // Bottom-left: diamond.
                    (0, 1) if lx.abs() + ly.abs() < 14.0 => [255, 110, 160, 230],
                    // Bottom-right: rounded tile.
                    (1, 1) if lx.abs() < 13.0 && ly.abs() < 13.0 => [150, 255, 160, 210],
                    _ => [0, 0, 0, 0],
                };

                let idx = (usize::from(y) * size + usize::from(x)) * 4;
                data[idx..idx + 4].copy_from_slice(&rgba);
            }
        }

        data
    }
}

/// Maps `0.0..=1.0` to `0..=255`.
fn unit_to_u8(v: f32) -> u8 {
    // Input is clamped to [0, 1], so the rounded result always fits in a u8.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let byte = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    byte
}

impl GameLogic<Renderer2D<'_>> for Phase2SpritesDemo {
    fn on_init(&mut self, renderer: &mut Renderer2D<'_>) {
        let rgba = Self::build_procedural_atlas();
        let size = u32::from(ATLAS_SIZE);
        match renderer.create_texture_rgba8(
            size,
            size,
            &rgba,
            SamplerFilter::Linear,
            Some("Procedural Atlas"),
        ) {
            Ok(tex_id) => {
                self.atlas_id = Some(tex_id);
                log::info!("Phase 2 Sprites Demo initialized with {size}x{size} procedural atlas.");
            }
            Err(e) => log::error!("Failed to create procedural atlas: {e}"),
        }
    }

    fn on_fixed_update(&mut self, fixed_dt: Duration) {
        self.time += fixed_dt.as_secs_f32();
    }

    fn on_update(&mut self, _dt: Duration) {}

    fn on_render(&mut self, renderer: &mut Renderer2D<'_>, _alpha: f64) {
        self.frame_counter = self.frame_counter.wrapping_add(1);
        if self.frame_counter.is_multiple_of(120) {
            log::info!(
                "Rendering {} sprites | GPU draw calls last frame: {}",
                u32::from(GRID) * u32::from(GRID),
                renderer.last_draw_calls()
            );
        }

        // Smooth camera pan & zoom.
        let t = self.time;
        let cam = renderer.camera_mut();
        cam.position = Vec2::new((t * 0.4).sin() * 120.0, (t * 0.3).cos() * 80.0);
        cam.zoom = 0.35f32.mul_add((t * 0.5).sin(), 1.0);

        let Some(atlas) = self.atlas_id else {
            return;
        };

        let uv_quadrants = [
            UvRect {
                min: Vec2::new(0.0, 0.0),
                max: Vec2::new(0.5, 0.5),
            },
            UvRect {
                min: Vec2::new(0.5, 0.0),
                max: Vec2::new(1.0, 0.5),
            },
            UvRect {
                min: Vec2::new(0.0, 0.5),
                max: Vec2::new(0.5, 1.0),
            },
            UvRect {
                min: Vec2::new(0.5, 0.5),
                max: Vec2::new(1.0, 1.0),
            },
        ];

        let half_grid = f32::from(GRID / 2);
        let mut idx: u16 = 0;
        for row in 0..GRID {
            for col in 0..GRID {
                let (fr, fc, fi) = (f32::from(row), f32::from(col), f32::from(idx));
                let x = (fc - half_grid) * SPACING;
                let y = (fr - half_grid) * SPACING;

                let wave = (0.02f32.mul_add(x + y, t * 2.5)).sin();
                let mut sprite = Sprite::new(
                    atlas,
                    Vec2::new(x, wave.mul_add(6.0, y)),
                    Vec2::splat(wave.mul_add(4.0, 20.0)),
                );
                sprite.rotation = t.mul_add(1.5, fi * 0.05);
                sprite.uv = uv_quadrants[usize::from(idx % 4)];
                sprite.color = [
                    0.3f32.mul_add(fc.mul_add(0.1, t).sin(), 0.7),
                    0.3f32.mul_add(fr.mul_add(0.1, t).cos(), 0.7),
                    0.95,
                    0.85,
                ];
                sprite.z = fi * 0.001;

                renderer.draw_sprite(sprite);
                idx += 1;
            }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let config = EngineConfig {
        title: "Strata Engine - Phase 2 (2D Batched Sprites)".to_string(),
        fixed_tick_hz: 60.0,
    };

    let app = EngineApp::new(config, Phase2SpritesDemo::new())?;
    app.run()
}
