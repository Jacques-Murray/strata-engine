//! SRS §6, Phase 4: "A recorded input replay produces identical physics state after N ticks
//! at 30, 60, and 144 FPS render rates."

use super::*;

/// Ticks to simulate: 15 s at 60 Hz.
const N: u64 = 900;

/// The recorded input, keyed by fixed tick.
fn script(tick: u64, input: &mut InputState) {
    match tick {
        20 => input.press_key(KeyCode::D),
        80 | 200 | 420 => input.press_key(KeyCode::Space),
        82 | 201 | 425 => input.release_key(KeyCode::Space),
        140 => {
            input.release_key(KeyCode::D);
            input.press_key(KeyCode::A);
        }
        260 => input.release_key(KeyCode::A),
        300 | 500 => {
            input.set_cursor_position(Some(Vec2::new(0.0, 0.0)));
            input.press_mouse_button(MouseButton::Left);
        }
        301 | 501 => input.release_mouse_button(MouseButton::Left),
        400 => input.press_mouse_button(MouseButton::Right),
        401 => input.release_mouse_button(MouseButton::Right),
        _ => {}
    }
}

/// Plays the script. Registered first, so it acts like input arriving before the tick.
fn replay(time: Res<FixedTime>, mut input: ResMut<InputState>) {
    script(time.ticks(), &mut input);
}

/// Every body's id, position and velocity at tick `N`, as raw bits.
#[derive(Debug, Default)]
struct Snapshot(Option<Vec<(u64, [u32; 4])>>);

fn snapshot(
    time: Res<FixedTime>,
    bodies: Query<(Entity, &Transform2D, &RigidBody)>,
    mut out: ResMut<Snapshot>,
) {
    if time.ticks() != N {
        return;
    }
    let mut state: Vec<_> = bodies
        .iter()
        .map(|(e, t, b)| {
            let (p, v) = (t.position, b.velocity);
            (
                e.to_bits(),
                [p.x.to_bits(), p.y.to_bits(), v.x.to_bits(), v.y.to_bits()],
            )
        })
        .collect();
    state.sort_unstable_by_key(|(e, _)| *e);
    out.0 = Some(state);
}

struct Run {
    state: Vec<(u64, [u32; 4])>,
    frames: u32,
    sounds: u64,
    player_x_moved: bool,
}

fn run_at(fps: u32) -> Run {
    let mut app = EcsApp::new(EngineConfig::default()).unwrap();
    app.add_system(Stage::FixedUpdate, replay).unwrap();
    build_gameplay(&mut app, AudioEngine::null()).unwrap();
    app.add_system(Stage::FixedUpdate, snapshot).unwrap();
    app.world_mut().insert_resource(Snapshot::default());

    let frame = Duration::from_secs_f64(1.0 / f64::from(fps));
    let mut frames = 0;
    while app.world().resource::<Snapshot>().unwrap().0.is_none() {
        app.update(frame);
        frames += 1;
        assert!(frames < 10 * 144 * 20, "tick {N} never reached");
    }

    let world = app.world_mut();
    let state = world.resource_mut::<Snapshot>().unwrap().0.take().unwrap();
    let sounds = world.resource::<AudioEngine>().unwrap().sounds_started();
    let player = world
        .query::<(&Transform2D, &Player)>()
        .unwrap()
        .iter()
        .next()
        .map(|(t, _)| t.position.x)
        .unwrap();
    Run {
        state,
        frames,
        sounds,
        player_x_moved: player.abs() > 1.0,
    }
}

#[test]
fn replay_is_identical_at_30_60_and_144_fps() {
    let at_60 = run_at(60);
    assert!(at_60.state.len() > 30, "level, player and props exist");
    assert!(at_60.player_x_moved, "the replayed input moved the player");
    assert!(
        at_60.sounds > 0,
        "collisions triggered sounds (null backend)"
    );

    for fps in [30, 144] {
        let other = run_at(fps);
        assert_ne!(
            other.frames, at_60.frames,
            "{fps} FPS grouped ticks differently"
        );
        assert!(
            other.state == at_60.state,
            "physics state after {N} ticks differs at {fps} FPS"
        );
    }
}
