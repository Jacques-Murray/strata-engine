#![forbid(unsafe_code)]
//! Phase 6 demo: a 3D scene with a perspective camera, depth buffering, back-face and frustum
//! culling, and instanced meshes, all driven by ECS components that the F12 editor can
//! inspect.
//!
//! Controls:
//!
//! - Orbit mode (the default): drag with the left mouse button to orbit, with the right or
//!   middle button to pan, and scroll to zoom.
//! - Tab switches to fly mode: hold the left mouse button and move the mouse to look, move
//!   with W/A/S/D, rise with E and sink with Q; hold Shift to go faster.
//! - F12 opens the editor; Esc quits.

use strata_app::EngineConfig;
use strata_app::ecs::{AppExit, ClearColor, EcsApp, FixedTime, FrameTime, engine_type_registry};
use strata_app::strata_ecs::{
    Query, Reflect, RegistrationError, Res, ResMut, Stage, TypeRegistry, World,
};
use strata_app::strata_input::{InputState, KeyCode, MouseButton};
use strata_app::strata_render::{
    Camera3D, DirectionalLight, FlyController, Material, MaterialId, MeshData, MeshId,
    MeshInstance, OrbitController, SamplerFilter,
};
use strata_core::Transform3D;
use strata_core::math::{Quat, Vec2, Vec3};

// ------------------------------------------------------------------- components

/// A label shown in the editor's hierarchy.
#[derive(Debug, Clone, PartialEq, Eq, Reflect)]
pub struct Name(pub String);

/// Turns the entity about its own Y axis.
#[derive(Debug, Clone, Copy, PartialEq, Reflect)]
pub struct Spinner {
    /// Radians per second.
    pub speed: f32,
}

/// Registers the demo's components next to the engine's, for the inspector.
///
/// # Errors
/// Returns an error if a name is already taken.
pub fn register_types(registry: &mut TypeRegistry) -> Result<(), RegistrationError> {
    registry.register::<Name>("Name")?;
    registry.register::<Spinner>("Spinner")?;
    Ok(())
}

fn type_registry() -> TypeRegistry {
    let mut registry = engine_type_registry();
    register_types(&mut registry).unwrap_or_else(|_| unreachable!("names are unique"));
    registry
}

// ------------------------------------------------------------------- scene

/// Side of the square field the props are spread over, in world units.
const FIELD: f32 = 160.0;
/// Props per side of the field.
const GRID: u32 = 24;

/// Meshes and materials created once the GPU exists.
struct Assets {
    cube: MeshId,
    sphere: MeshId,
    ground: MeshId,
    ground_material: MaterialId,
    palette: Vec<MaterialId>,
    crate_material: MaterialId,
}

/// A checkerboard of `cells × cells` squares, `size` pixels square.
fn checker(size: u32, cells: u32, light: [u8; 3], dark: [u8; 3]) -> Vec<u8> {
    let cell = (size / cells).max(1);
    (0..size * size)
        .flat_map(|i| {
            let (col, row) = (i % size, i / size);
            let [red, green, blue] = if (col / cell + row / cell).is_multiple_of(2) {
                light
            } else {
                dark
            };
            [red, green, blue, 255]
        })
        .collect()
}

/// A crate face: a light board with a dark border and a diagonal brace.
fn crate_face(size: u32) -> Vec<u8> {
    let edge = size / 8;
    (0..size * size)
        .flat_map(|i| {
            let (x, y) = (i % size, i / size);
            let border = x < edge || y < edge || x >= size - edge || y >= size - edge;
            let brace = x.abs_diff(y) < edge / 2 + 1;
            if border || brace {
                [92, 58, 30, 255]
            } else {
                [196, 150, 92, 255]
            }
        })
        .collect()
}

fn create_assets(renderer: &mut strata_app::Renderer2D<'_>) -> Result<Assets, String> {
    let ground_texture = renderer.create_texture_rgba8(
        256,
        256,
        &checker(256, 8, [176, 182, 190], [120, 128, 138]),
        SamplerFilter::Nearest,
        Some("ground"),
    )?;
    let crate_texture = renderer.create_texture_rgba8(
        64,
        64,
        &crate_face(64),
        SamplerFilter::Nearest,
        Some("crate"),
    )?;
    let palette = [
        [0.90, 0.35, 0.30, 1.0],
        [0.95, 0.75, 0.30, 1.0],
        [0.35, 0.75, 0.45, 1.0],
        [0.30, 0.55, 0.90, 1.0],
        [0.70, 0.45, 0.85, 1.0],
    ]
    .into_iter()
    .map(|color| renderer.create_material(Material::color(color)))
    .collect::<Result<Vec<_>, _>>()?;
    Ok(Assets {
        cube: renderer.create_mesh(&MeshData::cuboid(Vec3::ONE))?,
        sphere: renderer.create_mesh(&MeshData::uv_sphere(0.5, 32, 16))?,
        // The checker repeats 20 times across the field.
        ground: renderer.create_mesh(&MeshData::plane(FIELD + 40.0, 1, 20.0))?,
        ground_material: renderer.create_material(Material::textured(ground_texture))?,
        palette,
        crate_material: renderer.create_material(Material::textured(crate_texture))?,
    })
}

/// A cheap, deterministic hash of a grid cell, for varied but repeatable placement.
fn cell_hash(x: u32, z: u32) -> u32 {
    let mut h = x.wrapping_mul(0x9E37_79B1) ^ z.wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^ (h >> 12)
}

#[allow(clippy::cast_precision_loss)] // Grid coordinates are small.
fn spawn_scene(world: &mut World, assets: &Assets) {
    world.spawn((
        Name("Sun".into()),
        Transform3D::IDENTITY,
        DirectionalLight::default(),
    ));
    world.spawn((
        Name("Ground".into()),
        Transform3D::IDENTITY,
        MeshInstance {
            mesh: assets.ground,
            material: assets.ground_material,
        },
    ));

    // The centrepiece: a large crate and two spheres, spinning.
    world.spawn((
        Name("Crate".into()),
        Transform3D::from_xyz(0.0, 1.5, 0.0).with_scale(Vec3::splat(3.0)),
        MeshInstance {
            mesh: assets.cube,
            material: assets.crate_material,
        },
        Spinner { speed: 0.4 },
    ));
    for (i, x) in [-4.0_f32, 4.0].into_iter().enumerate() {
        world.spawn((
            Name(format!("Orb {}", i + 1)),
            Transform3D::from_xyz(x, 1.0, 0.0).with_scale(Vec3::splat(2.0)),
            MeshInstance {
                mesh: assets.sphere,
                material: assets.palette[i * 2 + 1],
            },
        ));
    }

    // A field of props: all share two meshes and a few materials, so they draw in a handful
    // of instanced calls, and most are outside the view from any one spot.
    let step = FIELD / GRID as f32;
    for gz in 0..GRID {
        for gx in 0..GRID {
            let x = (gx as f32 + 0.5) * step - FIELD * 0.5;
            let z = (gz as f32 + 0.5) * step - FIELD * 0.5;
            if x.abs() < 8.0 && z.abs() < 8.0 {
                continue;
            }
            let h = cell_hash(gx, gz);
            let size = 0.8 + (h & 0xff) as f32 / 255.0 * 1.6;
            let is_cube = h & 0x100 != 0;
            let material = assets.palette[(h >> 9) as usize % assets.palette.len()];
            let turn =
                Quat::from_rotation_y((h >> 16 & 0xff) as f32 / 255.0 * std::f32::consts::TAU);
            // Cubes and spheres are one unit across, so both rest on the ground at y = size / 2.
            let transform = Transform3D::from_xyz(x, size * 0.5, z)
                .with_rotation(turn)
                .with_scale(Vec3::splat(size));
            world.spawn((
                Name(format!("Prop {gx},{gz}")),
                transform,
                MeshInstance {
                    mesh: if is_cube { assets.cube } else { assets.sphere },
                    material,
                },
            ));
        }
    }
}

// ------------------------------------------------------------------- camera

/// Which controller drives the camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Orbit,
    Fly,
}

/// The camera controllers and the mouse position last frame.
struct CameraRig {
    mode: Mode,
    orbit: OrbitController,
    fly: FlyController,
    last_cursor: Option<Vec2>,
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            mode: Mode::Orbit,
            orbit: OrbitController {
                target: Vec3::new(0.0, 1.0, 0.0),
                distance: 18.0,
                yaw: 0.6,
                pitch: 0.45,
                max_distance: 120.0,
                ..OrbitController::default()
            },
            fly: FlyController {
                speed: 12.0,
                ..FlyController::default()
            },
            last_cursor: None,
        }
    }
}

fn key_axis(input: &InputState, negative: KeyCode, positive: KeyCode) -> f32 {
    f32::from(u8::from(input.key_pressed(positive)))
        - f32::from(u8::from(input.key_pressed(negative)))
}

#[allow(clippy::needless_pass_by_value)] // System parameters are taken by value.
fn control_camera(
    input: Res<InputState>,
    time: Res<FrameTime>,
    mut rig: ResMut<CameraRig>,
    mut camera: ResMut<Camera3D>,
) {
    let cursor = input.cursor_position();
    let drag = match (cursor, rig.last_cursor) {
        (Some(now), Some(before)) => now - before,
        _ => Vec2::ZERO,
    };
    rig.last_cursor = cursor;

    if input.key_just_pressed(KeyCode::Tab) {
        rig.mode = match rig.mode {
            Mode::Orbit => {
                rig.fly = FlyController {
                    speed: rig.fly.speed,
                    ..FlyController::from_camera(&camera)
                };
                Mode::Fly
            }
            Mode::Fly => {
                // Orbit around the point the camera is looking at, at the same distance.
                let distance = rig.orbit.distance;
                rig.orbit.target = camera.position + camera.forward() * distance;
                rig.orbit.yaw = rig.fly.yaw;
                rig.orbit.pitch = -rig.fly.pitch;
                Mode::Orbit
            }
        };
        log::info!("Camera: {:?} mode", rig.mode);
    }

    match rig.mode {
        Mode::Orbit => {
            if input.mouse_pressed(MouseButton::Left) {
                rig.orbit.rotate(drag);
            }
            if input.mouse_pressed(MouseButton::Right) || input.mouse_pressed(MouseButton::Middle) {
                let (fov, height) = (camera.fov_y, camera.viewport.y);
                rig.orbit.pan(drag, fov, height);
            }
            rig.orbit.zoom(input.scroll_delta().y);
            rig.orbit.apply(&mut camera);
        }
        Mode::Fly => {
            if input.mouse_pressed(MouseButton::Left) {
                rig.fly.look(drag);
            }
            let direction = Vec3::new(
                key_axis(&input, KeyCode::A, KeyCode::D),
                key_axis(&input, KeyCode::Q, KeyCode::E),
                key_axis(&input, KeyCode::S, KeyCode::W),
            );
            let boost = if input.key_pressed(KeyCode::ShiftLeft) {
                3.0
            } else {
                1.0
            };
            rig.fly
                .update(&mut camera, direction, time.delta_secs() * boost);
        }
    }
}

// ------------------------------------------------------------------- systems

#[allow(clippy::needless_pass_by_value)] // System parameters are taken by value.
fn spin(mut spinners: Query<(&mut Transform3D, &Spinner)>, time: Res<FixedTime>) {
    let dt = time.delta_secs();
    spinners.for_each(|(transform, spinner)| {
        transform.rotation =
            (Quat::from_rotation_y(spinner.speed * dt) * transform.rotation).normalize();
    });
}

#[allow(clippy::needless_pass_by_value)] // System parameters are taken by value.
fn quit_on_escape(input: Res<InputState>, mut exit: ResMut<AppExit>) {
    if input.key_just_pressed(KeyCode::Escape) {
        exit.request();
    }
}

// ------------------------------------------------------------------- app

fn build_app() -> Result<EcsApp, Box<dyn std::error::Error>> {
    let mut app = EcsApp::new(EngineConfig {
        title: "Strata Engine - Phase 6 (3D)".to_string(),
        fixed_tick_hz: 60.0,
    })?;
    app.world_mut().insert_resource(type_registry());
    app.world_mut()
        .insert_resource(ClearColor([0.55, 0.68, 0.82, 1.0]));
    app.world_mut().insert_resource(CameraRig::default());
    app.world_mut().insert_resource(Camera3D {
        far: 500.0,
        ..Camera3D::default()
    });
    app.add_3d()?;
    app.add_editor();
    app.add_system(Stage::Update, control_camera)?
        .add_system(Stage::Update, quit_on_escape)?
        .add_system(Stage::FixedUpdate, spin)?;

    app.on_init(|world, renderer| match create_assets(renderer) {
        Ok(assets) => spawn_scene(world, &assets),
        Err(e) => log::error!("Could not create the scene: {e}"),
    });
    Ok(app)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut app = build_app()?;
    if std::env::args().any(|a| a == "--editor") {
        app.set_editor_open(true);
    }
    log::info!(
        "Drag to orbit (left) or pan (right), scroll to zoom. Tab toggles fly mode (hold left \
         mouse to look, WASD to move, Q/E down/up, Shift faster). F12 opens the editor, Esc \
         quits."
    );
    app.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checker_and_crate_textures_have_the_right_size() {
        assert_eq!(checker(16, 4, [255; 3], [0; 3]).len(), 16 * 16 * 4);
        let face = crate_face(32);
        assert_eq!(face.len(), 32 * 32 * 4);
        // Corners are border, the centre of a quadrant is board.
        assert_eq!(&face[..4], &[92, 58, 30, 255]);
        let i = (8 * 32 + 24) * 4;
        assert_eq!(&face[i..i + 4], &[196, 150, 92, 255]);
    }

    #[test]
    fn the_rig_switches_modes_without_jumping() {
        let mut camera = Camera3D::default();
        camera.resize(800, 600);
        let rig = CameraRig::default();
        rig.orbit.apply(&mut camera);
        let fly = FlyController::from_camera(&camera);
        let mut flown = camera.clone();
        fly.update(&mut flown, Vec3::ZERO, 0.0);
        // The fly controller takes over the orbit camera's exact view.
        assert!((flown.forward() - camera.forward()).length() < 1e-4);
        assert!((flown.position - camera.position).length() < 1e-6);
    }

    #[test]
    fn the_demo_components_are_registered() {
        let registry = type_registry();
        for name in ["Name", "Spinner", "Transform3D", "MeshInstance"] {
            assert!(registry.get(name).is_some(), "{name}");
        }
    }

    #[test]
    fn spinners_turn_in_fixed_ticks() {
        let mut app = build_app().unwrap();
        let entity = app
            .world_mut()
            .spawn((Transform3D::IDENTITY, Spinner { speed: 1.0 }));
        // One second of fixed ticks at 60 Hz.
        for _ in 0..60 {
            app.update(std::time::Duration::from_secs_f64(1.0 / 60.0));
        }
        let rotation = app.world().get::<Transform3D>(entity).unwrap().rotation;
        let (axis, angle) = rotation.to_axis_angle();
        assert!((angle - 1.0).abs() < 0.05, "{angle}");
        assert!(axis.dot(Vec3::Y) > 0.99);
    }
}
