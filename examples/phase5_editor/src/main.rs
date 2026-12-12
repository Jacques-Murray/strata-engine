#![forbid(unsafe_code)]
// ECS systems take their parameters (`Res`, `Query`, ...) by value by design.
#![allow(clippy::needless_pass_by_value)]

//! Phase 5 demo: assets, scenes, hot reload and the editor overlay.
//!
//! - The level is `assets/scenes/level.ron`, loaded through the asset server. Edit and save it
//!   while the demo runs (debug build) and the level respawns.
//! - F12 opens the editor: pick an entity in the Hierarchy and drag its `Transform2D` values in
//!   the Inspector; the sprite moves at once. Diagnostics shows FPS, frame time, draw calls
//!   and the entity count.
//! - F5 saves the world to `assets/scenes/saved.ron`; F9 replaces the level with that file.
//! - Textures in `assets/textures/` and the shader `assets/shaders/sprite.wgsl` reload when
//!   saved. A shader with an error is reported and the previous one keeps drawing.
//! - A/D or arrows run, Space jumps, left click drops a crate, Escape quits.
//! - `--editor` starts with the editor open. `--poll-assets` finds file changes by polling,
//!   for folders where the operating system does not report them (a Windows drive seen from
//!   WSL, a network share).

use std::path::Path;
use strata_app::EngineConfig;
use strata_app::ecs::{AppExit, EcsApp, FixedTime, SpriteQueue, engine_type_registry};
use strata_app::strata_assets::{AssetServer, Handle, Scene};
use strata_app::strata_ecs::{
    Commands, Entity, Query, Reflect, RegistrationError, Res, ResMut, Stage, TypeRegistry, World,
};
use strata_app::strata_input::{InputState, KeyCode, MouseButton};
use strata_app::strata_physics::{Collider, RigidBody};
use strata_app::strata_render::{Camera2D, SamplerFilter, Sprite, TextureId};
use strata_core::Transform2D;
use strata_core::math::Vec2;

/// Visible part of the world; the camera zooms to fit it.
const ARENA: Vec2 = Vec2::new(1280.0, 720.0);
const LEVEL: &str = "scenes/level.ron";
const SAVED: &str = "scenes/saved.ron";
const RUN_SPEED: f32 = 280.0;
const JUMP_SPEED: f32 = 540.0;
const CRATE_SIZE: f32 = 36.0;

/// Textures in creation order. Scenes store sprite textures by id, so this order is part of
/// the level format.
const TEXTURES: [&str; 4] = [
    "textures/ground.png",
    "textures/crate.png",
    "textures/player.png",
    "textures/orb.png",
];
const CRATE_TEXTURE: TextureId = TextureId(1);

// ------------------------------------------------------------------ components

/// A display name; the editor's Hierarchy shows it.
#[derive(Debug, Clone, PartialEq, Eq, Reflect)]
struct Name(String);

/// The entity the keyboard controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Reflect)]
struct Player;

/// Turns the entity at `speed` radians per second.
#[derive(Debug, Clone, Copy, PartialEq, Reflect)]
struct Spinner {
    speed: f32,
}

/// Registers the demo's components next to the engine's, so scenes save them and the editor
/// can edit them.
fn register_types(registry: &mut TypeRegistry) -> Result<(), RegistrationError> {
    registry.register::<Name>("Name")?;
    registry.register::<Player>("Player")?;
    registry.register::<Spinner>("Spinner")?;
    Ok(())
}

fn type_registry() -> TypeRegistry {
    let mut registry = engine_type_registry();
    register_types(&mut registry).unwrap_or_else(|e| unreachable!("{e}"));
    registry
}

// ------------------------------------------------------------------- resources

/// The scene file the level comes from and the entities it last spawned.
struct Level {
    handle: Handle<Scene>,
    /// The scene version on screen; 0 until the first spawn.
    version: u32,
    entities: Vec<Entity>,
}

// --------------------------------------------------------------------- systems

/// Spawns the level once its file is loaded, and again whenever the file changes.
fn sync_level(level: Res<Level>, mut commands: Commands) {
    let version = level.handle.version();
    if version == level.version {
        return;
    }
    let Some(scene) = level.handle.get() else {
        return;
    };
    let path = level.handle.path().display().to_string();
    commands.add(move |world: &mut World| replace_level(world, &scene, version, &path));
}

/// Replaces everything a scene would save (every entity with a registered component, the
/// crates dropped with the mouse included) with `scene`'s entities. If `scene` cannot be
/// spawned, the current level stays.
fn replace_level(world: &mut World, scene: &Scene, version: u32, path: &str) {
    let Some(registry) = world.resource::<TypeRegistry>().map(|r| r.clone()) else {
        return;
    };
    if let Some(level) = world.resource_mut::<Level>() {
        level.version = version;
    }
    let old: Vec<Entity> = world
        .iter_entities()
        .filter(|&e| !registry.components_of(world, e).is_empty())
        .collect();
    match scene.spawn_into(world, &registry) {
        Ok(entities) => {
            for entity in old {
                world.despawn(entity);
            }
            log::info!("Spawned {} entities from {path}", entities.len());
            if let Some(level) = world.resource_mut::<Level>() {
                level.entities = entities;
            }
        }
        Err(e) => log::error!("Could not spawn {path}, keeping the current level: {e}"),
    }
}

/// F5 saves the world to `scenes/saved.ron`; F9 loads that file in place of the level.
fn save_and_load(
    input: Res<InputState>,
    server: Res<AssetServer>,
    mut level: ResMut<Level>,
    mut commands: Commands,
) {
    if input.key_just_pressed(KeyCode::F5) {
        let path = server.root().join(SAVED);
        commands.add(move |world: &mut World| save_scene(world, &path));
    }
    if input.key_just_pressed(KeyCode::F9) {
        match server.load::<Scene>(SAVED) {
            Ok(handle) => {
                // Read the file again in case it was saved since it was last loaded.
                if let Err(e) = server.reload(SAVED) {
                    log::warn!("Could not reload {SAVED}: {e}");
                }
                level.handle = handle;
                level.version = 0;
            }
            Err(e) => log::error!("Could not load {SAVED}: {e}"),
        }
    }
}

fn save_scene(world: &mut World, path: &Path) {
    let Some(registry) = world.resource::<TypeRegistry>().map(|r| r.clone()) else {
        return;
    };
    let result = Scene::from_world(world, &registry)
        .to_ron()
        .map_err(|e| e.to_string())
        .and_then(|text| std::fs::write(path, text).map_err(|e| e.to_string()));
    match result {
        Ok(()) => log::info!("Saved the scene to {}", path.display()),
        Err(e) => log::error!("Could not save {}: {e}", path.display()),
    }
}

fn control_player(input: Res<InputState>, mut players: Query<(&Player, &mut RigidBody)>) {
    let left = input.key_pressed(KeyCode::A) || input.key_pressed(KeyCode::ArrowLeft);
    let right = input.key_pressed(KeyCode::D) || input.key_pressed(KeyCode::ArrowRight);
    let jump = input.key_just_pressed(KeyCode::Space)
        || input.key_just_pressed(KeyCode::W)
        || input.key_just_pressed(KeyCode::ArrowUp);
    players.for_each(|(_, body)| {
        body.velocity.x = RUN_SPEED * (f32::from(u8::from(right)) - f32::from(u8::from(left)));
        // Standing still vertically is a good enough "on the ground" for a demo.
        if jump && body.velocity.y.abs() < 1.0 {
            body.velocity.y = JUMP_SPEED;
        }
    });
}

fn spin(time: Res<FixedTime>, mut spinners: Query<(&Spinner, &mut Transform2D)>) {
    let dt = time.delta_secs();
    spinners.for_each(|(spinner, transform)| transform.rotation += spinner.speed * dt);
}

/// Left click drops a crate at the cursor.
fn drop_crates(input: Res<InputState>, camera: Res<Camera2D>, mut commands: Commands) {
    if !input.mouse_just_pressed(MouseButton::Left) {
        return;
    }
    let Some(cursor) = input.cursor_position() else {
        return;
    };
    let position = camera.screen_to_world(cursor);
    commands.spawn((
        Name("Dropped crate".into()),
        Transform2D::from_position(position),
        Sprite::new(CRATE_TEXTURE, Vec2::ZERO, Vec2::splat(CRATE_SIZE)),
        RigidBody::dynamic(0.5),
        Collider::rectangle(Vec2::splat(CRATE_SIZE)).with_friction(0.5),
    ));
}

/// Draws every sprite at its entity's transform: position and rotation come from the
/// transform, and the sprite's size is multiplied by its scale.
fn draw(mut queue: ResMut<SpriteQueue>, mut sprites: Query<(&Transform2D, &Sprite)>) {
    sprites.for_each(|(transform, sprite)| {
        let mut sprite = *sprite;
        sprite.position = transform.position;
        sprite.rotation = transform.rotation;
        sprite.size *= transform.scale;
        queue.push(sprite);
    });
}

fn fit_camera(mut camera: ResMut<Camera2D>) {
    let viewport = camera.viewport_size();
    camera.zoom = (viewport.x / ARENA.x).min(viewport.y / ARENA.y).max(0.01);
    camera.position = Vec2::ZERO;
}

fn quit_on_escape(input: Res<InputState>, mut exit: ResMut<AppExit>) {
    if input.key_just_pressed(KeyCode::Escape) {
        exit.request();
    }
}

// ------------------------------------------------------------------------- app

fn assets_root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/assets"))
}

fn build_app() -> Result<EcsApp, Box<dyn std::error::Error>> {
    let mut app = EcsApp::new(EngineConfig {
        title: "Strata Engine - Phase 5 (Assets + Editor)".to_string(),
        fixed_tick_hz: 60.0,
    })?;
    // The demo's registry first: add_assets and add_editor keep an existing one.
    app.world_mut().insert_resource(type_registry());
    app.add_assets(assets_root())?;
    app.add_editor();

    let server = app
        .world()
        .resource::<AssetServer>()
        .map(|s| s.clone())
        .ok_or("add_assets inserts the asset server")?;
    let handle = server.load::<Scene>(LEVEL)?;
    app.world_mut().insert_resource(Level {
        handle,
        version: 0,
        entities: Vec::new(),
    });

    app.add_system(Stage::First, sync_level)?
        .add_system(Stage::Update, save_and_load)?
        .add_system(Stage::Update, drop_crates)?
        .add_system(Stage::Update, quit_on_escape)?
        // Player input sets velocities before the physics step reads them.
        .add_system(Stage::FixedUpdate, control_player)?
        .add_system(Stage::FixedUpdate, spin)?;
    app.add_physics()?;
    app.add_system(Stage::Render, fit_camera)?
        .add_system(Stage::Render, draw)?;

    app.on_init(move |_world, renderer| {
        for path in TEXTURES {
            if let Err(e) = renderer.load_texture(&server, path, SamplerFilter::Nearest) {
                log::error!("Could not load {path}: {e}");
            }
        }
        if let Err(e) = renderer.load_sprite_shader(&server, "shaders/sprite.wgsl") {
            log::error!("Could not load the sprite shader: {e}");
        }
    });
    Ok(app)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut app = build_app()?;
    if std::env::args().any(|a| a == "--editor") {
        app.set_editor_open(true);
    }
    if std::env::args().any(|a| a == "--poll-assets")
        && let Some(server) = app.world().resource::<AssetServer>()
    {
        server.poll_for_changes(std::time::Duration::from_millis(250))?;
    }
    log::info!(
        "F12 toggles the editor. F5 saves the scene, F9 loads the save. A/D or arrows run, \
         Space jumps, left click drops a crate, Esc quits. Edit files under {} to hot-reload \
         them.",
        assets_root().display()
    );
    app.run()
}

#[cfg(test)]
mod tests;
