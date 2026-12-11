#![forbid(unsafe_code)]
//! Audio for Strata Engine (SRS §3.4): sound effects, music and positional sound.
//!
//! - [`AudioEngine`] mixes any number of concurrent sound effects ([`AudioEngine::play_sfx`])
//!   and looping background music ([`AudioEngine::play_bgm`]), each with volume, pitch and
//!   stereo panning (FR-4.5). It plays through [`kira`] on the default output device.
//! - [`AudioListener`] and [`AudioEmitter`] components, driven by [`update_audio`], attenuate
//!   and pan sounds by world position. [`spatialize`] works on 3D positions; 2D games use
//!   `z = 0` (FR-4.6).
//! - Without an output device, [`AudioEngine::new`] falls back to a null backend and logs a
//!   warning instead of failing (FR-4.7).
//!
//! ```
//! use strata_audio::{AudioEngine, BackendKind, PlaySettings};
//! use strata_core::math::Vec3;
//!
//! let mut audio = AudioEngine::null(); // `AudioEngine::new()` opens a device.
//! let beep: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.06).sin() * 0.3).collect();
//! let sound = audio.add_samples(44_100, &beep)?;
//!
//! audio.play_sfx(sound, PlaySettings::default().volume(0.8).pitch(1.5));
//! audio.set_listener(Vec3::ZERO, Vec3::X);
//! audio.play_sfx_at(sound, Vec3::new(400.0, 0.0, 0.0), PlaySettings::default());
//! assert_eq!(audio.backend_kind(), BackendKind::Null);
//! assert_eq!(audio.sounds_started(), 2);
//! # Ok::<(), strata_audio::AudioError>(())
//! ```

mod emitter;
mod engine;
mod spatial;

pub use emitter::{AudioEmitter, AudioListener, update_audio};
pub use engine::{
    AudioEngine, AudioError, BackendKind, PlaySettings, PlaybackId, SoundId, amplitude_to_decibels,
};
pub use spatial::{SpatialSettings, Spatialized, spatialize};

#[cfg(test)]
mod tests;
