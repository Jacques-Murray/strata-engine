#![forbid(unsafe_code)]
// ECS systems take their parameters (`Res`, `Query`, ...) by value by design.
#![allow(clippy::needless_pass_by_value)]

//! Phase 3 demo: an ECS-driven arena with keyboard, mouse and gamepad input.
//!
//! - Keyboard player: WASD / arrow keys to move, Space to fire.
//! - Each connected gamepad gets its own player (spawned on connect, despawned on disconnect):
//!   left stick to move, South (A / Cross) or right trigger to fire.
//! - Left click: a burst of orbs at the cursor. Scroll: zoom. Escape: quit.
//!
//! Gameplay systems only read and write components and resources; the single `Render`
//! system turns entities into sprites, so nothing here touches the GPU directly.

use std::f32::consts::{FRAC_PI_2, TAU};
use strata_app::EngineConfig;
use strata_app::ecs::{AppExit, EcsApp, FixedTime, FrameTime, SpriteQueue};
use strata_app::strata_render::{Camera2D, SamplerFilter, Sprite, TextureId, UvRect};
use strata_core::math::Vec2;
use strata_ecs::{Commands, Entity, Query, Res, ResMut, Stage};
use strata_input::{
    ActionMap, AxisBinding, GamepadAxis, GamepadButton, GamepadId, InputState, KeyCode, MouseButton,
};

const ARENA_HALF: Vec2 = Vec2::new(620.0, 340.0);
const PLAYER_SPEED: f32 = 320.0;
const PLAYER_SIZE: f32 = 40.0;
const FIRE_COOLDOWN: f32 = 0.1;
const ORB_SPEED: f32 = 520.0;
const ORB_SIZE: f32 = 18.0;
const ORB_LIFETIME: f32 = 3.0;
const BURST_COUNT: u8 = 16;

const KEYBOARD_COLOR: [f32; 4] = [0.35, 0.9, 1.0, 1.0];
const GAMEPAD_COLORS: [[f32; 4]; 4] = [
    [1.0, 0.55, 0.3, 1.0],
    [0.6, 1.0, 0.45, 1.0],
    [1.0, 0.45, 0.8, 1.0],
    [0.95, 0.9, 0.4, 1.0],
];

// ------------------------------------------------------------------ components

#[derive(Debug, Clone, Copy)]
struct Transform2D {
    position: Vec2,
    rotation: f32,
}

#[derive(Debug, Clone, Copy)]
struct Velocity(Vec2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Controller {
    Keyboard,
    Gamepad(GamepadId),
}

#[derive(Debug, Clone, Copy)]
struct Player {
    controller: Controller,
    facing: Vec2,
    cooldown: f32,
}

#[derive(Debug, Clone, Copy)]
struct Orb {
    time_left: f32,
}

#[derive(Debug, Clone, Copy)]
struct Appearance {
    size: f32,
    color: [f32; 4],
    uv: UvRect,
}

// ------------------------------------------------------------------- resources

/// The procedural atlas: an orb (left half) and a ship (right half).
struct Atlas(TextureId);

/// When the last stats line was logged, and the frame count at that time.
#[derive(Default)]
struct StatsTimer {
    time: f32,
    frames: u64,
}

const ORB_UV: UvRect = UvRect {
    min: Vec2::new(0.0, 0.0),
    max: Vec2::new(0.5, 1.0),
};
const SHIP_UV: UvRect = UvRect {
    min: Vec2::new(0.5, 0.0),
    max: Vec2::new(1.0, 1.0),
};

fn player_bundle(
    controller: Controller,
    color: [f32; 4],
) -> (Transform2D, Velocity, Player, Appearance) {
    (
        Transform2D {
            position: Vec2::ZERO,
            rotation: 0.0,
        },
        Velocity(Vec2::ZERO),
        Player {
            controller,
            facing: Vec2::Y,
            cooldown: 0.0,
        },
        Appearance {
            size: PLAYER_SIZE,
            color,
            uv: SHIP_UV,
        },
    )
}

fn orb_bundle(
    position: Vec2,
    velocity: Vec2,
    color: [f32; 4],
) -> (Transform2D, Velocity, Orb, Appearance) {
    (
        Transform2D {
            position,
            rotation: 0.0,
        },
        Velocity(velocity),
        Orb {
            time_left: ORB_LIFETIME,
        },
        Appearance {
            size: ORB_SIZE,
            color,
            uv: ORB_UV,
        },
    )
}

fn gamepad_color(id: GamepadId) -> [f32; 4] {
    GAMEPAD_COLORS[(id.0 % 4) as usize]
}

// --------------------------------------------------------------------- systems

/// Startup: the keyboard player always exists.
fn spawn_keyboard_player(mut commands: Commands) {
    commands.spawn(player_bundle(Controller::Keyboard, KEYBOARD_COLOR));
}

/// First: one player per connected gamepad (FR-3.6). Dynamic spawn and despawn.
fn sync_gamepad_players(
    input: Res<InputState>,
    players: Query<(Entity, &Player)>,
    mut commands: Commands,
) {
    for id in input.gamepads() {
        let has_player = players
            .iter()
            .any(|(_, p)| p.controller == Controller::Gamepad(id));
        if !has_player {
            log::info!("Spawning a player for {id}");
            commands.spawn(player_bundle(Controller::Gamepad(id), gamepad_color(id)));
        }
    }
    for (entity, player) in players.iter() {
        if let Controller::Gamepad(id) = player.controller {
            if !input.is_gamepad_connected(id) {
                log::info!("Despawning the player for {id}");
                commands.despawn(entity);
            }
        }
    }
}

/// `FixedUpdate`: movement intent from the action map (keyboard) or the player's own pad.
fn steer_players(
    input: Res<InputState>,
    controls: Res<ActionMap>,
    mut players: Query<(&mut Player, &mut Velocity, &mut Transform2D)>,
) {
    players.for_each(|(player, velocity, transform)| {
        let direction = match player.controller {
            Controller::Keyboard => Vec2::new(
                controls.axis("MoveX", &input),
                controls.axis("MoveY", &input),
            ),
            Controller::Gamepad(id) => Vec2::new(
                input.gamepad_axis(id, GamepadAxis::LeftStickX),
                input.gamepad_axis(id, GamepadAxis::LeftStickY),
            ),
        };
        // Sticks can exceed length 1 on the diagonals; keys always would.
        let direction = direction.clamp_length_max(1.0);
        velocity.0 = direction * PLAYER_SPEED;
        if direction.length_squared() > 0.01 {
            player.facing = direction.normalize();
            transform.rotation = player.facing.y.atan2(player.facing.x) - FRAC_PI_2;
        }
    });
}

/// `FixedUpdate`: firing, plus a burst at the cursor on click. A click is seen by exactly one
/// fixed tick, however many ticks run in the frame (FR-3.4).
fn fire(
    input: Res<InputState>,
    controls: Res<ActionMap>,
    camera: Res<Camera2D>,
    time: Res<FixedTime>,
    mut players: Query<(&mut Player, &Transform2D, &Appearance)>,
    mut commands: Commands,
) {
    let dt = time.delta_secs();
    players.for_each(|(player, transform, appearance)| {
        player.cooldown = (player.cooldown - dt).max(0.0);
        let trigger = match player.controller {
            Controller::Keyboard => controls.pressed("Fire", &input),
            Controller::Gamepad(id) => {
                input.gamepad_pressed(id, GamepadButton::South)
                    || input.gamepad_axis(id, GamepadAxis::RightZ) > 0.5
            }
        };
        if trigger && player.cooldown <= 0.0 {
            player.cooldown = FIRE_COOLDOWN;
            let muzzle = transform.position + player.facing * PLAYER_SIZE * 0.5;
            commands.spawn(orb_bundle(
                muzzle,
                player.facing * ORB_SPEED,
                appearance.color,
            ));
        }
    });

    if input.mouse_just_pressed(MouseButton::Left) {
        if let Some(cursor) = input.cursor_position() {
            let center = camera.screen_to_world(cursor);
            for i in 0..BURST_COUNT {
                let angle = f32::from(i) * TAU / f32::from(BURST_COUNT);
                let direction = Vec2::from_angle(angle);
                commands.spawn(orb_bundle(
                    center,
                    direction * ORB_SPEED * 0.6,
                    [1.0, 1.0, 1.0, 1.0],
                ));
            }
        }
    }
}

/// `FixedUpdate`: semi-implicit position integration.
fn integrate(time: Res<FixedTime>, mut bodies: Query<(&mut Transform2D, &Velocity)>) {
    let dt = time.delta_secs();
    bodies.for_each(|(transform, velocity)| transform.position += velocity.0 * dt);
}

/// `FixedUpdate`: players stay inside the arena.
fn confine_players(mut players: Query<(&mut Transform2D, &Player)>) {
    players.for_each(|(transform, _)| {
        transform.position = transform.position.clamp(-ARENA_HALF, ARENA_HALF);
    });
}

/// `FixedUpdate`: orbs bounce off the arena walls.
fn bounce_orbs(mut orbs: Query<(&mut Transform2D, &mut Velocity, &Orb)>) {
    orbs.for_each(|(transform, velocity, _)| {
        for axis in 0..2 {
            if transform.position[axis].abs() > ARENA_HALF[axis] {
                transform.position[axis] =
                    transform.position[axis].clamp(-ARENA_HALF[axis], ARENA_HALF[axis]);
                velocity.0[axis] = -velocity.0[axis];
            }
        }
    });
}

/// `FixedUpdate`: orbs expire.
fn expire_orbs(time: Res<FixedTime>, mut orbs: Query<(Entity, &mut Orb)>, mut commands: Commands) {
    let dt = time.delta_secs();
    orbs.for_each(|(entity, orb)| {
        orb.time_left -= dt;
        if orb.time_left <= 0.0 {
            commands.despawn(entity);
        }
    });
}

/// Update: scroll to zoom.
fn zoom_camera(input: Res<InputState>, mut camera: ResMut<Camera2D>) {
    let scroll = input.scroll_delta().y;
    if scroll != 0.0 {
        camera.zoom = (camera.zoom * 1.1f32.powf(scroll)).clamp(0.25, 4.0);
    }
}

/// Update: Escape quits.
fn quit_on_escape(input: Res<InputState>, mut exit: ResMut<AppExit>) {
    if input.key_just_pressed(KeyCode::Escape) {
        exit.request();
    }
}

/// Update: periodic stats.
fn log_stats(
    time: Res<FrameTime>,
    mut timer: ResMut<StatsTimer>,
    players: Query<&Player>,
    orbs: Query<&Orb>,
) {
    let now = time.elapsed().as_secs_f32();
    let elapsed = now - timer.time;
    if elapsed >= 2.0 {
        // Frame counts over a 2 s window are small enough to be exact in f64.
        #[allow(clippy::cast_precision_loss)]
        let fps = (time.frame_count() - timer.frames) as f64 / f64::from(elapsed);
        log::info!(
            "{} players, {} orbs, {fps:.0} FPS",
            players.count(),
            orbs.count()
        );
        timer.time = now;
        timer.frames = time.frame_count();
    }
}

/// Render: entities to sprites. The only system that knows about drawing.
fn draw(
    atlas: Res<Atlas>,
    entities: Query<(&Transform2D, &Appearance)>,
    mut queue: ResMut<SpriteQueue>,
) {
    for (transform, appearance) in entities.iter() {
        let mut sprite = Sprite::new(atlas.0, transform.position, Vec2::splat(appearance.size));
        sprite.rotation = transform.rotation;
        sprite.color = appearance.color;
        sprite.uv = appearance.uv;
        queue.push(sprite);
    }
}

// ----------------------------------------------------------------------- setup

/// 64x32 RGBA8 atlas: a soft orb (left) and an upward-pointing ship (right).
fn build_atlas() -> Vec<u8> {
    const W: u16 = 64;
    const H: u16 = 32;
    let mut pixels = Vec::with_capacity(usize::from(W) * usize::from(H) * 4);
    for y in 0..H {
        for x in 0..W {
            let lx = f32::from(x % 32) - 15.5;
            let ly = f32::from(y) - 15.5; // Image rows grow downwards.
            let alpha = if x < 32 {
                let d = lx.hypot(ly) / 15.5;
                (1.0 - d * d).clamp(0.0, 1.0)
            } else {
                // Apex at the top row, base near the bottom.
                let t = (ly + 14.0) / 27.0;
                let inside = (0.0..=1.0).contains(&t) && lx.abs() <= t * 12.0;
                if inside { 1.0 } else { 0.0 }
            };
            pixels.extend_from_slice(&[255, 255, 255, unit_to_u8(alpha)]);
        }
    }
    pixels
}

fn unit_to_u8(v: f32) -> u8 {
    // Clamped to [0, 1], so the rounded result fits in a u8.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let byte = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    byte
}

fn controls() -> ActionMap {
    let mut actions = ActionMap::new();
    actions
        .bind_axis(
            "MoveX",
            AxisBinding::Keys {
                negative: KeyCode::A,
                positive: KeyCode::D,
            },
        )
        .bind_axis(
            "MoveX",
            AxisBinding::Keys {
                negative: KeyCode::ArrowLeft,
                positive: KeyCode::ArrowRight,
            },
        )
        .bind_axis(
            "MoveY",
            AxisBinding::Keys {
                negative: KeyCode::S,
                positive: KeyCode::W,
            },
        )
        .bind_axis(
            "MoveY",
            AxisBinding::Keys {
                negative: KeyCode::ArrowDown,
                positive: KeyCode::ArrowUp,
            },
        )
        .bind("Fire", KeyCode::Space)
        .bind("Fire", KeyCode::Enter);
    actions
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let mut app = EcsApp::new(EngineConfig {
        title: "Strata Engine - Phase 3 (ECS + Input)".to_string(),
        fixed_tick_hz: 60.0,
    })?;

    app.world_mut().insert_resource(controls());
    app.world_mut().insert_resource(StatsTimer::default());
    app.on_init(|world, renderer| {
        match renderer.create_texture_rgba8(
            64,
            32,
            &build_atlas(),
            SamplerFilter::Linear,
            Some("Phase 3 Atlas"),
        ) {
            Ok(id) => {
                world.insert_resource(Atlas(id));
            }
            Err(e) => log::error!("Failed to create the atlas: {e}"),
        }
    });

    app.add_system(Stage::Startup, spawn_keyboard_player)?
        .add_system(Stage::First, sync_gamepad_players)?
        .add_system(Stage::FixedUpdate, steer_players)?
        .add_system(Stage::FixedUpdate, fire)?
        .add_system(Stage::FixedUpdate, integrate)?
        .add_system(Stage::FixedUpdate, confine_players)?
        .add_system(Stage::FixedUpdate, bounce_orbs)?
        .add_system(Stage::FixedUpdate, expire_orbs)?
        .add_system(Stage::Update, zoom_camera)?
        .add_system(Stage::Update, quit_on_escape)?
        .add_system(Stage::Update, log_stats)?
        .add_system(Stage::Render, draw)?;

    log::info!(
        "Controls: WASD/arrows move, Space fires, click for a burst, scroll to zoom, Esc quits. \
         Gamepads: left stick moves, South/right trigger fires."
    );
    app.run()
}
