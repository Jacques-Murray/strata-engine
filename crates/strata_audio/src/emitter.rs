//! ECS components and the system that drives positional audio (FR-4.6).

use crate::engine::{AudioEngine, PlaySettings, PlaybackId, SoundId};
use strata_core::Transform2D;
use strata_core::math::Vec3;
use strata_ecs::{Query, ResMut};

/// Marks the entity that hears positional sound, usually the camera or the player. Its
/// [`Transform2D`] position is the listening point; if several exist, the first in storage
/// order is used.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioListener;

/// A sound attached to an entity: it plays from the entity's [`Transform2D`] position, and
/// its volume and pan follow the entity and the listener every frame.
///
/// Set [`AudioEmitter::playing`] to start or stop it. A one-shot emitter sets `playing` back
/// to `false` when its sound ends; a looping one plays until stopped. Despawning the entity
/// stops its sound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioEmitter {
    /// The sound to play.
    pub sound: SoundId,
    /// Linear amplitude before distance attenuation.
    pub volume: f32,
    /// Playback rate.
    pub pitch: f64,
    /// Whether the sound loops.
    pub looping: bool,
    /// Whether the sound should be playing.
    pub playing: bool,
    playback: Option<PlaybackId>,
}

impl AudioEmitter {
    /// An emitter that starts playing `sound` once, at full volume.
    #[must_use]
    pub const fn new(sound: SoundId) -> Self {
        Self {
            sound,
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            playing: true,
            playback: None,
        }
    }

    /// An emitter that loops `sound` until stopped.
    #[must_use]
    pub const fn looping(sound: SoundId) -> Self {
        let mut emitter = Self::new(sound);
        emitter.looping = true;
        emitter
    }

    /// Returns `self` with `volume` set.
    #[must_use]
    pub const fn with_volume(mut self, volume: f32) -> Self {
        self.volume = volume;
        self
    }

    /// Returns `self` with `pitch` set.
    #[must_use]
    pub const fn with_pitch(mut self, pitch: f64) -> Self {
        self.pitch = pitch;
        self
    }

    /// Restarts the sound from the beginning on the next audio update.
    pub const fn restart(&mut self) {
        self.playing = true;
        self.playback = None;
    }

    /// The current playback, if the sound has started.
    #[must_use]
    pub const fn playback(&self) -> Option<PlaybackId> {
        self.playback
    }
}

/// Moves the listener to the [`AudioListener`]'s position, then starts, stops and
/// re-spatializes every [`AudioEmitter`]. Register it once per frame (e.g. in `Last`).
// Systems receive their parameters by value.
#[allow(clippy::needless_pass_by_value)]
pub fn update_audio(
    listeners: Query<(&Transform2D, &AudioListener)>,
    mut emitters: Query<(&Transform2D, &mut AudioEmitter)>,
    mut engine: ResMut<AudioEngine>,
) {
    if let Some((transform, _)) = listeners.iter().next() {
        engine.set_listener(transform.position.extend(0.0), Vec3::X);
    }

    engine.begin_emitter_pass();
    emitters.for_each(|(transform, emitter)| {
        let position = transform.position.extend(0.0);
        match (emitter.playing, emitter.playback) {
            (true, Some(id)) if engine.is_playing(id) => {
                engine.update_spatial(id, position, emitter.volume, emitter.pitch);
            }
            // Finished on its own.
            (true, Some(_)) if !emitter.looping => {
                emitter.playing = false;
                emitter.playback = None;
            }
            (true, _) => {
                let settings = PlaySettings {
                    volume: emitter.volume,
                    pitch: emitter.pitch,
                    looping: emitter.looping,
                    ..PlaySettings::default()
                };
                emitter.playback = engine.play_owned(emitter.sound, position, settings);
            }
            (false, Some(id)) => {
                engine.stop(id, std::time::Duration::from_millis(30));
                emitter.playback = None;
            }
            (false, None) => {}
        }
    });
    engine.end_emitter_pass();
}
