//! Null-backend tests: everything except hearing the result.

use crate::*;
use std::time::Duration;
use strata_core::Transform2D;
use strata_core::math::{Vec2, Vec3};
use strata_ecs::{Schedule, Stage, World};

fn beep(engine: &mut AudioEngine) -> SoundId {
    engine.add_samples(8_000, &[0.25; 800]).unwrap()
}

/// A 16-bit mono PCM WAV file.
fn wav(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
    let data_len = u32::try_from(samples.len() * 2).unwrap();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    bytes
}

#[test]
fn loading_sounds() {
    let mut engine = AudioEngine::null();
    assert_eq!(engine.backend_kind(), BackendKind::Null);

    let decoded = engine.load_sound(wav(8_000, &[1000; 800])).unwrap();
    assert_eq!(engine.duration(decoded), Some(Duration::from_millis(100)));

    let generated = engine.add_samples(1_000, &[0.0; 250]).unwrap();
    assert_eq!(engine.duration(generated), Some(Duration::from_millis(250)));
    assert_ne!(decoded, generated);
    assert_eq!(engine.sound_count(), 2);

    assert!(matches!(
        engine.load_sound(b"not audio".to_vec()),
        Err(AudioError::Decode(_))
    ));
    assert!(matches!(
        engine.load_sound_file("/definitely/missing.wav"),
        Err(AudioError::Decode(_))
    ));
    assert!(matches!(
        engine.add_samples(0, &[0.0]),
        Err(AudioError::InvalidSamples)
    ));
    assert!(matches!(
        engine.add_samples(44_100, &[]),
        Err(AudioError::InvalidSamples)
    ));
}

#[test]
fn null_backend_counts_plays() {
    let mut engine = AudioEngine::null();
    let sound = beep(&mut engine);
    let a = engine.play_sfx(sound, PlaySettings::default()).unwrap();
    let b = engine
        .play_sfx(
            sound,
            PlaySettings::default().volume(0.5).pitch(2.0).panning(-1.0),
        )
        .unwrap();
    assert_ne!(a, b, "stale slots are reused with a new generation");
    assert!(
        !engine.is_playing(a),
        "one-shots finish at once on the null backend"
    );
    assert_eq!(engine.sounds_started(), 2);
    assert_eq!(engine.active_voices(), 0);

    // Stale ids are ignored.
    engine.set_volume(a, 0.2);
    engine.set_pitch(a, 0.5);
    engine.set_panning(a, 1.0);
    engine.stop(a, Duration::ZERO);

    assert!(
        engine
            .play_sfx(SoundId::default_for_tests(), PlaySettings::default())
            .is_none()
    );
}

#[test]
fn background_music_replaces_and_stops() {
    let mut engine = AudioEngine::null();
    let first = beep(&mut engine);
    let second = beep(&mut engine);
    let one = engine
        .play_bgm(first, PlaySettings::default(), Duration::from_millis(100))
        .unwrap();
    assert!(engine.is_playing(one), "loops stay active until stopped");
    assert_eq!(engine.bgm(), Some(one));

    let two = engine
        .play_bgm(second, PlaySettings::default(), Duration::ZERO)
        .unwrap();
    assert!(!engine.is_playing(one));
    assert!(engine.is_playing(two));
    assert_eq!(engine.active_voices(), 1);

    engine.stop_bgm(Duration::ZERO);
    assert_eq!(engine.bgm(), None);
    assert_eq!(engine.active_voices(), 0);
}

#[test]
fn master_volume_and_decibels() {
    let mut engine = AudioEngine::null();
    engine.set_master_volume(-2.0);
    assert!(engine.master_volume().abs() < f32::EPSILON);
    engine.set_master_volume(0.5);
    assert!((engine.master_volume() - 0.5).abs() < f32::EPSILON);

    assert!(amplitude_to_decibels(1.0).0.abs() < 1e-5);
    assert!((amplitude_to_decibels(0.5).0 + 6.0206).abs() < 1e-3);
    assert!((amplitude_to_decibels(0.0).0 - kira::Decibels::SILENCE.0).abs() < 1e-5);
    assert!((amplitude_to_decibels(f32::NAN).0 - kira::Decibels::SILENCE.0).abs() < 1e-5);
    assert!((amplitude_to_decibels(1e-4).0 - kira::Decibels::SILENCE.0).abs() < 1e-5);
}

#[test]
fn positional_one_shots_use_the_listener() {
    let mut engine = AudioEngine::null();
    engine.set_listener(Vec3::new(100.0, 0.0, 0.0), Vec3::X);
    assert_eq!(engine.listener(), Vec3::new(100.0, 0.0, 0.0));
    let right = engine.spatialize(Vec3::new(1000.0, 0.0, 0.0));
    assert!(right.pan > 0.99 && right.gain < 1.0);
    engine.set_spatial_settings(SpatialSettings {
        reference_distance: 10.0,
        max_distance: 20.0,
        rolloff: 1.0,
    });
    assert!(engine.spatialize(Vec3::new(1000.0, 0.0, 0.0)).gain.abs() < f32::EPSILON);
    let sound = beep(&mut engine);
    assert!(
        engine
            .play_sfx_at(sound, Vec3::new(0.0, 50.0, 0.0), PlaySettings::default())
            .is_some()
    );
    assert_eq!(engine.sounds_started(), 1);
}

fn audio_world() -> (World, Schedule, SoundId) {
    let mut world = World::new();
    let mut engine = AudioEngine::null();
    let sound = beep(&mut engine);
    world.insert_resource(engine);
    world.spawn((Transform2D::from_xy(0.0, 0.0), AudioListener));
    let mut schedule = Schedule::new();
    schedule.add_system(Stage::Last, update_audio).unwrap();
    (world, schedule, sound)
}

fn engine(world: &World) -> std::cell::Ref<'_, AudioEngine> {
    world.resource::<AudioEngine>().unwrap()
}

#[test]
fn looping_emitters_follow_their_entity() {
    let (mut world, mut schedule, sound) = audio_world();
    let emitter = world.spawn((
        Transform2D::from_position(Vec2::new(300.0, 0.0)),
        AudioEmitter::looping(sound)
            .with_volume(0.8)
            .with_pitch(1.2),
    ));

    schedule.run_stage(Stage::Last, &mut world).unwrap();
    assert_eq!(engine(&world).sounds_started(), 1);
    assert_eq!(engine(&world).active_voices(), 1);
    let playback = world.get::<AudioEmitter>(emitter).unwrap().playback();
    assert!(playback.is_some());

    // Moving it keeps the same playback.
    world.get_mut::<Transform2D>(emitter).unwrap().position.x = -300.0;
    schedule.run_stage(Stage::Last, &mut world).unwrap();
    assert_eq!(engine(&world).sounds_started(), 1);
    assert_eq!(
        world.get::<AudioEmitter>(emitter).unwrap().playback(),
        playback
    );

    // Stopping and restarting.
    world.get_mut::<AudioEmitter>(emitter).unwrap().playing = false;
    schedule.run_stage(Stage::Last, &mut world).unwrap();
    assert_eq!(engine(&world).active_voices(), 0);
    world.get_mut::<AudioEmitter>(emitter).unwrap().restart();
    schedule.run_stage(Stage::Last, &mut world).unwrap();
    assert_eq!(engine(&world).sounds_started(), 2);
    assert_eq!(engine(&world).active_voices(), 1);

    // Despawning stops the sound.
    world.despawn(emitter);
    schedule.run_stage(Stage::Last, &mut world).unwrap();
    assert_eq!(engine(&world).active_voices(), 0);
}

#[test]
fn one_shot_emitters_finish() {
    let (mut world, mut schedule, sound) = audio_world();
    let emitter = world.spawn((Transform2D::default(), AudioEmitter::new(sound)));
    schedule.run_stage(Stage::Last, &mut world).unwrap();
    assert_eq!(engine(&world).sounds_started(), 1);
    schedule.run_stage(Stage::Last, &mut world).unwrap();
    let state = *world.get::<AudioEmitter>(emitter).unwrap();
    assert!(!state.playing);
    assert_eq!(state.playback(), None);
    assert_eq!(engine(&world).sounds_started(), 1, "not replayed");
}

#[test]
fn listener_tracks_its_entity() {
    let (mut world, mut schedule, _) = audio_world();
    world.spawn((Transform2D::from_xy(5.0, 6.0), AudioListener));
    schedule.run_stage(Stage::Last, &mut world).unwrap();
    // The first listener in storage order wins.
    assert_eq!(engine(&world).listener(), Vec3::ZERO);
}
