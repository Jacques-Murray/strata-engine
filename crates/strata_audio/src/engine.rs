//! [`AudioEngine`]: sound storage, playback and the kira or null backend (FR-4.5, FR-4.7).

use crate::spatial::{SpatialSettings, Spatialized, spatialize};
use kira::sound::PlaybackState;
use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle, StaticSoundSettings};
use kira::{AudioManager, AudioManagerSettings, Decibels, DefaultBackend, Frame, Tween};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use strata_core::math::Vec3;

/// A sound loaded into an [`AudioEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SoundId(u32);

#[cfg(test)]
impl SoundId {
    /// An id no engine in the tests has loaded.
    pub(crate) const fn default_for_tests() -> Self {
        Self(u32::MAX)
    }
}

/// One playing instance of a sound. Stale ids (of sounds that finished or were stopped) are
/// detected and ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlaybackId {
    index: u32,
    generation: u32,
}

/// Errors from loading sounds.
#[derive(Debug)]
pub enum AudioError {
    /// The data could not be read or decoded.
    Decode(String),
    /// Raw samples were empty or the sample rate was zero.
    InvalidSamples,
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(e) => write!(f, "failed to decode sound: {e}"),
            Self::InvalidSamples => f.write_str("sound samples are empty or the sample rate is 0"),
        }
    }
}

impl std::error::Error for AudioError {}

/// How to play a sound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaySettings {
    /// Linear amplitude: `1.0` plays the sound as recorded, `0.5` at half amplitude.
    pub volume: f32,
    /// Playback rate: `2.0` is twice as fast and an octave higher.
    pub pitch: f64,
    /// Stereo position: `-1` hard left, `0` centre, `1` hard right.
    pub panning: f32,
    /// Whether the sound loops until stopped.
    pub looping: bool,
    /// Fade-in time (zero starts at full volume).
    pub fade_in: Duration,
}

impl Default for PlaySettings {
    fn default() -> Self {
        Self {
            volume: 1.0,
            pitch: 1.0,
            panning: 0.0,
            looping: false,
            fade_in: Duration::ZERO,
        }
    }
}

impl PlaySettings {
    /// Returns `self` with `volume` set.
    #[must_use]
    pub const fn volume(mut self, volume: f32) -> Self {
        self.volume = volume;
        self
    }

    /// Returns `self` with `pitch` set.
    #[must_use]
    pub const fn pitch(mut self, pitch: f64) -> Self {
        self.pitch = pitch;
        self
    }

    /// Returns `self` with `panning` set.
    #[must_use]
    pub const fn panning(mut self, panning: f32) -> Self {
        self.panning = panning;
        self
    }

    /// Returns `self` set to loop.
    #[must_use]
    pub const fn looped(mut self) -> Self {
        self.looping = true;
        self
    }

    /// Returns `self` with a fade-in.
    #[must_use]
    pub const fn fade_in(mut self, fade_in: Duration) -> Self {
        self.fade_in = fade_in;
        self
    }
}

/// Converts a linear amplitude to decibels, treating anything at or below -60 dB as silence.
#[must_use]
pub fn amplitude_to_decibels(amplitude: f32) -> Decibels {
    if amplitude <= 0.001 || !amplitude.is_finite() {
        Decibels::SILENCE
    } else {
        Decibels((20.0 * amplitude.log10()).max(Decibels::SILENCE.0))
    }
}

/// Which backend an [`AudioEngine`] runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    /// Sound goes to the default output device through kira and cpal.
    Device,
    /// No output: playback calls succeed and are counted, but produce no sound (FR-4.7).
    Null,
}

enum Backend {
    Device(Box<AudioManager<DefaultBackend>>),
    Null,
}

/// Smoothing applied when an emitter's gain or pan changes, to avoid clicks.
const SMOOTHING: Duration = Duration::from_millis(30);

struct Voice {
    generation: u32,
    active: bool,
    handle: Option<StaticSoundHandle>,
    /// Whether an [`AudioEmitter`](crate::AudioEmitter) owns this voice.
    owned: bool,
    /// Whether its emitter was seen during the current spatial update.
    seen: bool,
}

/// Mixes and plays sound effects and background music (FR-4.5), and spatializes them for the
/// current listener (FR-4.6).
///
/// Store it as a resource. When no output device can be opened, [`AudioEngine::new`] falls
/// back to a null backend and logs a warning instead of failing (FR-4.7); the rest of the API
/// behaves the same, so games need no special case.
pub struct AudioEngine {
    backend: Backend,
    sounds: Vec<StaticSoundData>,
    voices: Vec<Voice>,
    free: Vec<u32>,
    bgm: Option<PlaybackId>,
    master_volume: f32,
    listener: Vec3,
    listener_right: Vec3,
    spatial: SpatialSettings,
    started: u64,
}

impl fmt::Debug for AudioEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioEngine")
            .field("backend", &self.backend_kind())
            .field("sounds", &self.sounds.len())
            .field("active_voices", &self.active_voices())
            .finish_non_exhaustive()
    }
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    /// Opens the default output device, or falls back to the null backend with a warning.
    #[must_use]
    pub fn new() -> Self {
        match AudioManager::<DefaultBackend>::new(AudioManagerSettings::default()) {
            Ok(manager) => Self::with_backend(Backend::Device(Box::new(manager))),
            Err(e) => {
                log::warn!("No audio output device ({e}); using the null audio backend");
                Self::null()
            }
        }
    }

    /// An engine on the null backend: nothing is heard. Use it for tests and servers.
    #[must_use]
    pub fn null() -> Self {
        Self::with_backend(Backend::Null)
    }

    fn with_backend(backend: Backend) -> Self {
        Self {
            backend,
            sounds: Vec::new(),
            voices: Vec::new(),
            free: Vec::new(),
            bgm: None,
            master_volume: 1.0,
            listener: Vec3::ZERO,
            listener_right: Vec3::X,
            spatial: SpatialSettings::default(),
            started: 0,
        }
    }

    /// The backend in use.
    #[must_use]
    pub const fn backend_kind(&self) -> BackendKind {
        match self.backend {
            Backend::Device(_) => BackendKind::Device,
            Backend::Null => BackendKind::Null,
        }
    }

    // ------------------------------------------------------------------ sounds

    /// Decodes a sound from WAV or Ogg Vorbis bytes.
    ///
    /// # Errors
    /// Returns [`AudioError::Decode`] if the data is not a supported format.
    pub fn load_sound(&mut self, bytes: Vec<u8>) -> Result<SoundId, AudioError> {
        let data = StaticSoundData::from_cursor(std::io::Cursor::new(bytes))
            .map_err(|e| AudioError::Decode(e.to_string()))?;
        Ok(self.push_sound(data))
    }

    /// Decodes a sound file (WAV or Ogg Vorbis).
    ///
    /// # Errors
    /// Returns [`AudioError::Decode`] if the file cannot be read or decoded.
    pub fn load_sound_file(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> Result<SoundId, AudioError> {
        let data =
            StaticSoundData::from_file(path).map_err(|e| AudioError::Decode(e.to_string()))?;
        Ok(self.push_sound(data))
    }

    /// Adds a sound from mono samples in `[-1, 1]`, e.g. generated procedurally.
    ///
    /// # Errors
    /// Returns [`AudioError::InvalidSamples`] if `samples` is empty or `sample_rate` is 0.
    pub fn add_samples(
        &mut self,
        sample_rate: u32,
        samples: &[f32],
    ) -> Result<SoundId, AudioError> {
        if samples.is_empty() || sample_rate == 0 {
            return Err(AudioError::InvalidSamples);
        }
        let frames: Arc<[Frame]> = samples.iter().map(|&s| Frame::from_mono(s)).collect();
        Ok(self.push_sound(StaticSoundData {
            sample_rate,
            frames,
            settings: StaticSoundSettings::default(),
            slice: None,
        }))
    }

    fn push_sound(&mut self, data: StaticSoundData) -> SoundId {
        let id = u32::try_from(self.sounds.len()).expect("more than u32::MAX sounds");
        self.sounds.push(data);
        SoundId(id)
    }

    /// Length of a sound, or `None` for an unknown id.
    #[must_use]
    pub fn duration(&self, sound: SoundId) -> Option<Duration> {
        self.sounds
            .get(sound.0 as usize)
            .map(StaticSoundData::duration)
    }

    /// Number of loaded sounds.
    #[must_use]
    pub fn sound_count(&self) -> usize {
        self.sounds.len()
    }

    // ---------------------------------------------------------------- playback

    /// Plays a sound effect (FR-4.5). Any number can play at once. Returns `None` for an
    /// unknown sound or when the mixer is full.
    pub fn play_sfx(&mut self, sound: SoundId, settings: PlaySettings) -> Option<PlaybackId> {
        self.start(sound, settings, false)
    }

    /// Plays a sound effect at a world position, attenuated and panned for the current
    /// listener (FR-4.6). `settings.panning` is replaced by the computed pan.
    pub fn play_sfx_at(
        &mut self,
        sound: SoundId,
        position: Vec3,
        settings: PlaySettings,
    ) -> Option<PlaybackId> {
        let s = self.spatialize(position);
        self.start(
            sound,
            PlaySettings {
                volume: settings.volume * s.gain,
                panning: s.pan,
                ..settings
            },
            false,
        )
    }

    /// Plays looping background music, fading out the previous track over `fade` and fading
    /// the new one in over the same time.
    pub fn play_bgm(
        &mut self,
        sound: SoundId,
        settings: PlaySettings,
        fade: Duration,
    ) -> Option<PlaybackId> {
        self.stop_bgm(fade);
        let id = self.start(
            sound,
            PlaySettings {
                looping: true,
                fade_in: fade,
                ..settings
            },
            false,
        )?;
        self.bgm = Some(id);
        Some(id)
    }

    /// Fades out and stops the background music.
    pub fn stop_bgm(&mut self, fade: Duration) {
        if let Some(id) = self.bgm.take() {
            self.stop(id, fade);
        }
    }

    /// The current background music, if any.
    #[must_use]
    pub const fn bgm(&self) -> Option<PlaybackId> {
        self.bgm
    }

    /// Stops a playing sound with a fade. Stale ids are ignored.
    pub fn stop(&mut self, id: PlaybackId, fade: Duration) {
        if let Some(voice) = self.voice_mut(id) {
            if let Some(handle) = &mut voice.handle {
                handle.stop(tween(fade));
            }
            voice.active = false;
        }
        self.release(id);
    }

    /// Changes the volume (linear amplitude) of a playing sound.
    pub fn set_volume(&mut self, id: PlaybackId, volume: f32) {
        if let Some(Some(handle)) = self.voice_mut(id).map(|v| &mut v.handle) {
            handle.set_volume(amplitude_to_decibels(volume), tween(SMOOTHING));
        }
    }

    /// Changes the pitch (playback rate) of a playing sound.
    pub fn set_pitch(&mut self, id: PlaybackId, pitch: f64) {
        if let Some(Some(handle)) = self.voice_mut(id).map(|v| &mut v.handle) {
            handle.set_playback_rate(pitch, tween(SMOOTHING));
        }
    }

    /// Changes the stereo position (`-1` to `1`) of a playing sound.
    pub fn set_panning(&mut self, id: PlaybackId, panning: f32) {
        if let Some(Some(handle)) = self.voice_mut(id).map(|v| &mut v.handle) {
            handle.set_panning(panning.clamp(-1.0, 1.0), tween(SMOOTHING));
        }
    }

    /// Whether the sound is still playing. On the null backend only looping sounds count as
    /// playing (until stopped); one-shots finish immediately.
    #[must_use]
    pub fn is_playing(&self, id: PlaybackId) -> bool {
        self.voice(id).is_some_and(|v| v.active)
    }

    /// Sets the overall output volume (linear amplitude).
    pub fn set_master_volume(&mut self, volume: f32) {
        self.master_volume = volume.max(0.0);
        if let Backend::Device(manager) = &mut self.backend {
            manager
                .main_track()
                .set_volume(amplitude_to_decibels(self.master_volume), tween(SMOOTHING));
        }
    }

    /// The overall output volume.
    #[must_use]
    pub const fn master_volume(&self) -> f32 {
        self.master_volume
    }

    /// Number of sounds currently playing.
    #[must_use]
    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.active).count()
    }

    /// Number of sounds started since the engine was created (on any backend).
    #[must_use]
    pub const fn sounds_started(&self) -> u64 {
        self.started
    }

    // ----------------------------------------------------------------- spatial

    /// Moves the listener. `right` is its right-hand unit vector (`Vec3::X` in 2D).
    pub fn set_listener(&mut self, position: Vec3, right: Vec3) {
        self.listener = position;
        self.listener_right = right.normalize_or(Vec3::X);
    }

    /// The listener position.
    #[must_use]
    pub const fn listener(&self) -> Vec3 {
        self.listener
    }

    /// Sets the distance model.
    pub const fn set_spatial_settings(&mut self, settings: SpatialSettings) {
        self.spatial = settings;
    }

    /// Gain and pan of a sound at `position` for the current listener.
    #[must_use]
    pub fn spatialize(&self, position: Vec3) -> Spatialized {
        spatialize(self.listener, self.listener_right, position, &self.spatial)
    }

    /// Re-spatializes a playing sound for a new emitter position.
    pub(crate) fn update_spatial(
        &mut self,
        id: PlaybackId,
        position: Vec3,
        volume: f32,
        pitch: f64,
    ) {
        let s = self.spatialize(position);
        if let Some(voice) = self.voice_mut(id) {
            voice.seen = true;
            if let Some(handle) = &mut voice.handle {
                handle.set_volume(amplitude_to_decibels(volume * s.gain), tween(SMOOTHING));
                handle.set_panning(s.pan, tween(SMOOTHING));
                handle.set_playback_rate(pitch, tween(SMOOTHING));
            }
        }
    }

    /// Starts a sound owned by an emitter.
    pub(crate) fn play_owned(
        &mut self,
        sound: SoundId,
        position: Vec3,
        settings: PlaySettings,
    ) -> Option<PlaybackId> {
        let s = self.spatialize(position);
        self.start(
            sound,
            PlaySettings {
                volume: settings.volume * s.gain,
                panning: s.pan,
                ..settings
            },
            true,
        )
    }

    /// Marks every emitter-owned voice as unseen, before the emitters are visited.
    pub(crate) fn begin_emitter_pass(&mut self) {
        self.refresh();
        for voice in &mut self.voices {
            voice.seen = false;
        }
    }

    /// Stops emitter-owned voices whose emitter was not visited (despawned, or lost its
    /// component), so their sound does not play forever.
    pub(crate) fn end_emitter_pass(&mut self) {
        for index in 0..self.voices.len() {
            let voice = &self.voices[index];
            if voice.owned && voice.active && !voice.seen {
                let id = PlaybackId {
                    index: u32::try_from(index).unwrap_or(u32::MAX),
                    generation: voice.generation,
                };
                self.stop(id, SMOOTHING);
            }
        }
    }

    // ---------------------------------------------------------------- internals

    fn start(&mut self, sound: SoundId, settings: PlaySettings, owned: bool) -> Option<PlaybackId> {
        let data = self.sounds.get(sound.0 as usize)?;
        let handle = match &mut self.backend {
            Backend::Device(manager) => {
                let mut data = data
                    .volume(amplitude_to_decibels(settings.volume))
                    .playback_rate(settings.pitch)
                    .panning(settings.panning.clamp(-1.0, 1.0));
                if settings.looping {
                    data = data.loop_region(..);
                }
                if !settings.fade_in.is_zero() {
                    data = data.fade_in_tween(tween(settings.fade_in));
                }
                match manager.play(data) {
                    Ok(handle) => Some(handle),
                    Err(e) => {
                        log::warn!("Could not play sound: {e}");
                        return None;
                    }
                }
            }
            Backend::Null => None,
        };
        self.started += 1;
        // On the null backend nothing plays, so only loops stay "active" until stopped.
        let active = handle.is_some() || settings.looping;
        let voice = Voice {
            generation: 0,
            active,
            handle,
            owned,
            seen: true,
        };
        let index = if let Some(index) = self.free.pop() {
            let slot = &mut self.voices[index as usize];
            let generation = slot.generation.wrapping_add(1);
            *slot = Voice {
                generation,
                ..voice
            };
            index
        } else {
            self.voices.push(voice);
            u32::try_from(self.voices.len() - 1).unwrap_or(u32::MAX)
        };
        let id = PlaybackId {
            index,
            generation: self.voices[index as usize].generation,
        };
        if !active {
            self.release(id);
        }
        Some(id)
    }

    /// Marks voices whose kira sound has ended as inactive and frees their slots.
    fn refresh(&mut self) {
        for index in 0..self.voices.len() {
            let voice = &mut self.voices[index];
            let finished = voice
                .handle
                .as_ref()
                .is_some_and(|h| h.state() == PlaybackState::Stopped);
            if voice.active && finished {
                voice.active = false;
                let id = PlaybackId {
                    index: u32::try_from(index).unwrap_or(u32::MAX),
                    generation: voice.generation,
                };
                self.release(id);
            }
        }
        if self.bgm.is_some_and(|id| !self.is_playing(id)) {
            self.bgm = None;
        }
    }

    fn release(&mut self, id: PlaybackId) {
        if let Some(voice) = self.voices.get_mut(id.index as usize) {
            if voice.generation == id.generation && !self.free.contains(&id.index) {
                voice.active = false;
                voice.handle = None;
                self.free.push(id.index);
            }
        }
    }

    fn voice(&self, id: PlaybackId) -> Option<&Voice> {
        self.voices
            .get(id.index as usize)
            .filter(|v| v.generation == id.generation && v.active)
    }

    fn voice_mut(&mut self, id: PlaybackId) -> Option<&mut Voice> {
        self.voices
            .get_mut(id.index as usize)
            .filter(|v| v.generation == id.generation && v.active)
    }
}

fn tween(duration: Duration) -> Tween {
    Tween {
        duration,
        ..Tween::default()
    }
}
