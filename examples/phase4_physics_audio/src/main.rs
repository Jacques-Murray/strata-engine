#![forbid(unsafe_code)]
// ECS systems take their parameters (`Res`, `Query`, ...) by value by design.
#![allow(clippy::needless_pass_by_value)]

//! Phase 4 demo: rigid bodies that collide, bounce and make positional sound.
//!
//! - A/D or arrow keys (or the left stick) run; Space/W/Up (or South) jumps. The jump checks
//!   for ground with a raycast.
//! - Left click drops a ball at the cursor, right click a crate. More balls rain in on their own.
//! - Every impact plays a sound, attenuated and panned relative to the player, who carries the
//!   `AudioListener`. The glowing orb hums: walk past it to hear it move from ear to ear.
//! - M toggles the music, Escape quits. `--null-audio` forces the silent backend.
//!
//! Gameplay is deterministic: the test at the bottom replays the same per-tick input at 30, 60
//! and 144 FPS and checks that the physics state after N ticks is bit-identical.

use std::time::Duration;
use strata_app::EngineConfig;
use strata_app::ecs::{AppExit, EcsApp, FixedTime, FrameTime, SpriteQueue};
use strata_app::strata_audio::{
    AudioEmitter, AudioEngine, AudioListener, BackendKind, PlaySettings, SoundId,
};
use strata_app::strata_ecs::{Commands, Entity, Events, Query, Res, ResMut, Stage, World};
use strata_app::strata_input::{
    ActionMap, AxisBinding, GamepadAxis, GamepadButton, InputState, KeyCode, MouseButton,
};
use strata_app::strata_physics::{
    BodyType, Collider, CollisionEvent, CollisionPhase, PhysicsWorld, RigidBody, Shape,
};
use strata_app::strata_render::{Camera2D, SamplerFilter, Sprite, TextureId, UvRect};
use strata_core::Transform2D;
use strata_core::math::Vec2;

/// Visible part of the world; the camera zooms to fit it.
const ARENA: Vec2 = Vec2::new(1280.0, 720.0);
const WALL: f32 = 40.0;

const WORLD: u32 = 1 << 0;
const PLAYER: u32 = 1 << 1;
const PROPS: u32 = 1 << 2;

const PLAYER_SIZE: Vec2 = Vec2::new(28.0, 40.0);
const RUN_SPEED: f32 = 300.0;
const JUMP_SPEED: f32 = 560.0;
const BALL_RADIUS: f32 = 12.0;
const CRATE_SIZE: f32 = 34.0;
/// Fixed ticks between automatic ball drops.
const RAIN_INTERVAL: u64 = 45;
const MAX_PROPS: usize = 160;
/// Most impact sounds started per frame, so a pile settling does not roar.
const MAX_IMPACTS_PER_FRAME: usize = 6;

const SAMPLE_RATE: u32 = 44_100;

// ------------------------------------------------------------------ components

#[derive(Debug, Clone, Copy)]
struct Player;

/// Something the player or the rain added; removed when it falls out of the world.
#[derive(Debug, Clone, Copy)]
struct Prop;

#[derive(Debug, Clone, Copy)]
struct Appearance {
    color: [f32; 4],
    round: bool,
}

// ------------------------------------------------------------------- resources

#[derive(Debug, Clone, Copy)]
struct Atlas(TextureId);

#[derive(Debug, Clone, Copy)]
struct Sounds {
    bonk: SoundId,
    thud: SoundId,
    jump: SoundId,
    music: SoundId,
}

/// Seeded xorshift RNG, owned by the simulation so runs are reproducible (SRS §2.5).
#[derive(Debug, Clone, Copy)]
struct Rng(u32);

impl Rng {
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// Uniform in `[0, 1)`.
    fn next_f32(&mut self) -> f32 {
        // The top 24 bits fit an f32 mantissa exactly.
        #[allow(clippy::cast_precision_loss)]
        let unit = (self.next_u32() >> 8) as f32 / (1u32 << 24) as f32;
        unit
    }
}

/// Sent when the player jumps; the jump sound plays from it.
#[derive(Debug, Clone, Copy)]
struct Jumped {
    position: Vec2,
}

#[derive(Debug, Default)]
struct StatsTimer {
    time: f32,
    frames: u64,
}

// ----------------------------------------------------------------------- setup

fn level(mut commands: Commands) {
    let half = ARENA * 0.5;
    let wall_color = [0.25, 0.3, 0.4, 1.0];
    let mut solid = |position: Vec2, size: Vec2| {
        commands.spawn((
            Transform2D::from_position(position),
            RigidBody::fixed(),
            Collider::rectangle(size)
                .with_layers(WORLD, u32::MAX)
                .with_friction(0.6),
            Appearance {
                color: wall_color,
                round: false,
            },
        ));
    };
    solid(
        Vec2::new(0.0, -half.y + WALL * 0.5),
        Vec2::new(ARENA.x, WALL),
    );
    solid(
        Vec2::new(-half.x + WALL * 0.5, 0.0),
        Vec2::new(WALL, ARENA.y),
    );
    solid(
        Vec2::new(half.x - WALL * 0.5, 0.0),
        Vec2::new(WALL, ARENA.y),
    );
    solid(Vec2::new(-330.0, -150.0), Vec2::new(260.0, 20.0));
    solid(Vec2::new(330.0, -60.0), Vec2::new(260.0, 20.0));

    // Pegs scatter the rain.
    for row in 0..3u8 {
        for col in 0..7u8 {
            let x = (f32::from(col) - 3.0) * 140.0 + f32::from(row % 2) * 70.0;
            let y = 220.0 - f32::from(row) * 70.0;
            commands.spawn((
                Transform2D::from_xy(x, y),
                RigidBody::fixed(),
                Collider::circle(9.0)
                    .with_layers(WORLD, u32::MAX)
                    .with_restitution(0.5),
                Appearance {
                    color: [0.55, 0.6, 0.75, 1.0],
                    round: true,
                },
            ));
        }
    }

    commands.spawn((
        Transform2D::from_xy(0.0, -half.y + WALL + PLAYER_SIZE.y),
        RigidBody::dynamic(1.0),
        Collider::rectangle(PLAYER_SIZE)
            .with_layers(PLAYER, u32::MAX)
            .with_friction(0.0),
        Player,
        AudioListener,
        Appearance {
            color: [0.35, 0.9, 1.0, 1.0],
            round: false,
        },
    ));
}

/// The humming orb: a sensor with a looping positional sound.
fn spawn_hum_orb(world: &mut World, hum: SoundId) {
    world.spawn((
        Transform2D::from_xy(0.0, -200.0),
        RigidBody::fixed(),
        Collider::circle(26.0).with_layers(WORLD, PLAYER).sensor(),
        AudioEmitter::looping(hum).with_volume(0.6),
        Appearance {
            color: [1.0, 0.85, 0.35, 0.9],
            round: true,
        },
    ));
}

fn spawn_prop(commands: &mut Commands, position: Vec2, round: bool, tint: f32) {
    let (collider, color) = if round {
        (
            Collider::circle(BALL_RADIUS).with_restitution(0.65),
            [1.0, 0.45 + 0.4 * tint, 0.3, 1.0],
        )
    } else {
        (
            Collider::rectangle(Vec2::splat(CRATE_SIZE)).with_friction(0.5),
            [0.75, 0.55 + 0.2 * tint, 0.3, 1.0],
        )
    };
    commands.spawn((
        Transform2D::from_position(position),
        RigidBody::dynamic(if round { 1.0 } else { 3.0 }),
        collider.with_layers(PROPS, u32::MAX),
        Prop,
        Appearance { color, round },
    ));
}

// ------------------------------------------------------------- fixed update

/// Runs and jumps. Runs before the physics step, so the new velocity is integrated this tick.
fn control_player(
    input: Res<InputState>,
    actions: Res<ActionMap>,
    physics: Res<PhysicsWorld>,
    mut players: Query<(&Transform2D, &mut RigidBody, &Player)>,
    mut jumps: ResMut<Events<Jumped>>,
) {
    let run = actions.axis("Run", &input);
    let jump = actions.just_pressed("Jump", &input);
    players.for_each(|(transform, body, _)| {
        let target = run * RUN_SPEED;
        body.velocity.x += (target - body.velocity.x) * 0.25;

        // Ground check: a short ray down from the feet, ignoring the player's own layer.
        let feet = transform.position - Vec2::new(0.0, PLAYER_SIZE.y * 0.5 - 1.0);
        let grounded = physics
            .raycast(feet, Vec2::NEG_Y, 4.0, WORLD | PROPS)
            .is_some();
        if jump && grounded {
            body.velocity.y = JUMP_SPEED;
            jumps.send(Jumped {
                position: transform.position,
            });
        }
    });
}

/// Mouse clicks drop props at the cursor.
fn drop_props(
    input: Res<InputState>,
    camera: Res<Camera2D>,
    mut rng: ResMut<Rng>,
    props: Query<&Prop>,
    mut commands: Commands,
) {
    let Some(cursor) = input.cursor_position() else {
        return;
    };
    if props.count() >= MAX_PROPS {
        return;
    }
    let at = camera.screen_to_world(cursor);
    if input.mouse_just_pressed(MouseButton::Left) {
        spawn_prop(&mut commands, at, true, rng.next_f32());
    }
    if input.mouse_just_pressed(MouseButton::Right) {
        spawn_prop(&mut commands, at, false, rng.next_f32());
    }
}

/// A ball from the sky every `RAIN_INTERVAL` ticks.
fn rain(time: Res<FixedTime>, mut rng: ResMut<Rng>, props: Query<&Prop>, mut commands: Commands) {
    if !time.ticks().is_multiple_of(RAIN_INTERVAL) || props.count() >= MAX_PROPS {
        return;
    }
    let x = (rng.next_f32() - 0.5) * (ARENA.x - 4.0 * WALL);
    let round = !rng.next_u32().is_multiple_of(4);
    spawn_prop(
        &mut commands,
        Vec2::new(x, ARENA.y * 0.5 + 40.0),
        round,
        rng.next_f32(),
    );
}

/// Removes props that left the arena and puts a fallen player back.
fn cleanup(
    mut bodies: Query<(Entity, &mut Transform2D, &mut RigidBody)>,
    props: Query<&Prop>,
    mut commands: Commands,
) {
    bodies.for_each(|(entity, transform, body)| {
        if transform.position.y > -ARENA.y {
            return;
        }
        if props.contains(entity) {
            commands.despawn(entity);
        } else if body.body_type == BodyType::Dynamic {
            transform.position = Vec2::new(0.0, 0.0);
            body.velocity = Vec2::ZERO;
        }
    });
}

// ------------------------------------------------------------------- update

/// Plays an impact sound at each new contact, louder for harder hits.
fn impact_sounds(
    collisions: Res<Events<CollisionEvent>>,
    jumps: Res<Events<Jumped>>,
    sounds: Res<Sounds>,
    mut colliders: Query<&Collider>,
    mut audio: ResMut<AudioEngine>,
) {
    let mut is_round = |e| {
        colliders
            .get(e)
            .is_some_and(|c| matches!(c.shape, Shape::Circle { .. }))
    };
    let mut played = 0;
    for event in collisions.this_frame() {
        if played == MAX_IMPACTS_PER_FRAME {
            break;
        }
        if event.phase != CollisionPhase::Started || event.sensor || event.impulse < 40.0 {
            continue;
        }
        let (sound, base_pitch) = if is_round(event.a) || is_round(event.b) {
            (sounds.bonk, 1.0)
        } else {
            (sounds.thud, 0.8)
        };
        // Vary pitch a little per pair, deterministically.
        let variation = f64::from(event.b.index() % 7) * 0.04;
        let volume = (event.impulse / 900.0).clamp(0.08, 1.0);
        audio.play_sfx_at(
            sound,
            event.point.extend(0.0),
            PlaySettings::default()
                .volume(volume)
                .pitch(base_pitch + variation),
        );
        played += 1;
    }
    for jump in jumps.this_frame() {
        audio.play_sfx_at(
            sounds.jump,
            jump.position.extend(0.0),
            PlaySettings::default().volume(0.5),
        );
    }
}

fn toggle_music(input: Res<InputState>, sounds: Res<Sounds>, mut audio: ResMut<AudioEngine>) {
    if !input.key_just_pressed(KeyCode::M) {
        return;
    }
    if audio.bgm().is_some() {
        audio.stop_bgm(Duration::from_millis(600));
    } else {
        audio.play_bgm(
            sounds.music,
            PlaySettings::default().volume(0.35),
            Duration::from_millis(600),
        );
    }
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

fn log_stats(
    time: Res<FrameTime>,
    mut timer: ResMut<StatsTimer>,
    physics: Res<PhysicsWorld>,
    audio: Res<AudioEngine>,
) {
    let now = time.elapsed().as_secs_f32();
    let elapsed = now - timer.time;
    if elapsed >= 2.0 {
        // Frame counts over a 2 s window are small enough to be exact in f64.
        #[allow(clippy::cast_precision_loss)]
        let fps = (time.frame_count() - timer.frames) as f64 / f64::from(elapsed);
        log::info!(
            "{} colliders, {} contacts, {} sounds playing ({} started, {:?} backend), {fps:.0} FPS",
            physics.collider_count(),
            physics.contact_count(),
            audio.active_voices(),
            audio.sounds_started(),
            audio.backend_kind(),
        );
        timer.time = now;
        timer.frames = time.frame_count();
    }
}

// ------------------------------------------------------------------- render

/// Inset by half a texel so linear filtering never samples the square next to the disc.
const ROUND_UV: UvRect = UvRect {
    min: Vec2::new(0.5 / 64.0, 0.5 / 32.0),
    max: Vec2::new(31.5 / 64.0, 31.5 / 32.0),
};
const SQUARE_UV: UvRect = UvRect {
    min: Vec2::new(34.0 / 64.0, 2.0 / 32.0),
    max: Vec2::new(62.0 / 64.0, 30.0 / 32.0),
};

fn draw(
    atlas: Res<Atlas>,
    entities: Query<(&Transform2D, &Collider, &Appearance)>,
    mut queue: ResMut<SpriteQueue>,
) {
    for (transform, collider, appearance) in entities.iter() {
        let size = match collider.shape {
            Shape::Box { half_extents } => half_extents * 2.0,
            Shape::Circle { radius } => Vec2::splat(radius * 2.0),
        };
        let mut sprite = Sprite::new(atlas.0, transform.position, size);
        sprite.color = appearance.color;
        sprite.uv = if appearance.round {
            ROUND_UV
        } else {
            SQUARE_UV
        };
        queue.push(sprite);
    }
}

/// 64x32 RGBA8: a soft disc with a transparent border (left) and a solid square (right).
fn build_atlas() -> Vec<u8> {
    let mut pixels = Vec::with_capacity(64 * 32 * 4);
    for y in 0..32u16 {
        for x in 0..64u16 {
            let alpha = if x < 32 {
                let d = (f32::from(x) - 15.5).hypot(f32::from(y) - 15.5);
                (15.0 - d).clamp(0.0, 1.0)
            } else {
                1.0
            };
            // In [0, 1], so the rounded value fits in a u8.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let a = (alpha * 255.0).round() as u8;
            pixels.extend_from_slice(&[255, 255, 255, a]);
        }
    }
    pixels
}

// -------------------------------------------------------------------- audio

/// Renders `seconds` of mono audio from `f(t)`.
fn synth(seconds: f32, f: impl Fn(f32) -> f32) -> Vec<f32> {
    // Sample counts here are at most a few hundred thousand: exact in f32.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let count = (seconds * SAMPLE_RATE as f32) as u32;
    #[allow(clippy::cast_precision_loss)]
    (0..count)
        .map(|i| f(i as f32 / SAMPLE_RATE as f32).clamp(-1.0, 1.0))
        .collect()
}

fn sine(freq: f32, t: f32) -> f32 {
    (std::f32::consts::TAU * freq * t).sin()
}

fn load_sounds(audio: &mut AudioEngine) -> Result<(Sounds, SoundId), Box<dyn std::error::Error>> {
    let mut noise = Rng(0x9E37_79B9);
    let noise: Vec<f32> = (0..SAMPLE_RATE / 5)
        .map(|_| noise.next_f32() * 2.0 - 1.0)
        .collect();

    let bonk = synth(0.18, |t| {
        sine(620.0 - 900.0 * t, t) * (-t * 28.0).exp() * 0.6
    });
    let thud = synth(0.2, |t| {
        // `t * rate` is below the noise buffer length.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = noise[(t * 44_100.0) as usize % noise.len()];
        (sine(95.0, t) * 0.7 + n * 0.3) * (-t * 22.0).exp() * 0.8
    });
    let jump = synth(0.16, |t| {
        sine(300.0 + 2600.0 * t, t) * (1.0 - t / 0.16) * 0.35
    });
    // 1 s loop: whole numbers of cycles, so it repeats without a click.
    let hum = synth(1.0, |t| {
        (sine(110.0, t) + sine(165.0, t) * 0.6) * (0.75 + 0.25 * sine(2.0, t)) * 0.3
    });
    // 4 s pentatonic arpeggio, each note fading to silence before the next.
    let notes = [220.0, 261.63, 293.66, 329.63, 392.0, 329.63, 293.66, 261.63];
    let music = synth(4.0, |t| {
        let step = t * 2.0;
        // `step` is in [0, 8).
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let note = notes[(step as usize).min(notes.len() - 1)];
        let local = step.fract() * 0.5;
        let envelope = (local * 40.0).min(1.0) * (-local * 5.0).exp();
        (sine(note, t) + sine(note * 2.0, t) * 0.25) * envelope * 0.4
    });

    let sounds = Sounds {
        bonk: audio.add_samples(SAMPLE_RATE, &bonk)?,
        thud: audio.add_samples(SAMPLE_RATE, &thud)?,
        jump: audio.add_samples(SAMPLE_RATE, &jump)?,
        music: audio.add_samples(SAMPLE_RATE, &music)?,
    };
    let hum = audio.add_samples(SAMPLE_RATE, &hum)?;
    Ok((sounds, hum))
}

fn controls() -> ActionMap {
    let mut actions = ActionMap::new();
    actions
        .bind_axis(
            "Run",
            AxisBinding::Keys {
                negative: KeyCode::A,
                positive: KeyCode::D,
            },
        )
        .bind_axis(
            "Run",
            AxisBinding::Keys {
                negative: KeyCode::ArrowLeft,
                positive: KeyCode::ArrowRight,
            },
        )
        .bind_axis("Run", GamepadAxis::LeftStickX)
        .bind_axis(
            "Run",
            AxisBinding::GamepadButtons {
                negative: GamepadButton::DPadLeft,
                positive: GamepadButton::DPadRight,
            },
        )
        .bind("Jump", KeyCode::Space)
        .bind("Jump", KeyCode::W)
        .bind("Jump", KeyCode::ArrowUp)
        .bind("Jump", GamepadButton::South);
    actions
}

// --------------------------------------------------------------------- app

/// Everything except drawing: shared by the game and the replay test.
fn build_gameplay(app: &mut EcsApp, audio: AudioEngine) -> Result<(), Box<dyn std::error::Error>> {
    let mut audio = audio;
    let (sounds, hum) = load_sounds(&mut audio)?;
    let world = app.world_mut();
    world.insert_resource(audio);
    world.insert_resource(sounds);
    world.insert_resource(controls());
    world.insert_resource(Rng(0x2545_F491));
    world.insert_resource(StatsTimer::default());
    world.add_event::<Jumped>();
    spawn_hum_orb(world, hum);

    app.add_system(Stage::Startup, level)?
        // Input and spawning before the physics step, cleanup after it.
        .add_system(Stage::FixedUpdate, control_player)?
        .add_system(Stage::FixedUpdate, drop_props)?
        .add_system(Stage::FixedUpdate, rain)?;
    app.add_physics()?;
    app.add_system(Stage::FixedUpdate, cleanup)?
        .add_system(Stage::Update, impact_sounds)?
        .add_system(Stage::Update, toggle_music)?
        .add_system(Stage::Update, fit_camera)?
        .add_system(Stage::Update, quit_on_escape)?
        .add_system(Stage::Update, log_stats)?;
    app.add_audio()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let audio = if std::env::args().any(|a| a == "--null-audio") {
        AudioEngine::null()
    } else {
        AudioEngine::new()
    };
    if audio.backend_kind() == BackendKind::Null {
        log::info!("Audio: null backend (no sound)");
    }

    let mut app = EcsApp::new(EngineConfig {
        title: "Strata Engine - Phase 4 (Physics + Audio)".to_string(),
        fixed_tick_hz: 60.0,
    })?;
    build_gameplay(&mut app, audio)?;
    app.on_init(|world, renderer| {
        match renderer.create_texture_rgba8(
            64,
            32,
            &build_atlas(),
            SamplerFilter::Linear,
            Some("Phase 4 Atlas"),
        ) {
            Ok(id) => {
                world.insert_resource(Atlas(id));
            }
            Err(e) => log::error!("Failed to create the atlas: {e}"),
        }
    });
    app.add_system(Stage::Render, draw)?;

    log::info!(
        "Controls: A/D or arrows run, Space jumps, left/right click drops a ball/crate, \
         M toggles music, Esc quits. Gamepad: left stick runs, South jumps."
    );
    app.run()
}

#[cfg(test)]
mod tests;
