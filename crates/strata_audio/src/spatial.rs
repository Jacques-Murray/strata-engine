//! Distance attenuation and stereo panning from world positions (FR-4.6).

use strata_core::math::Vec3;

/// How sound fades with distance and pans with direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialSettings {
    /// Within this distance a sound plays at full volume and pans only partly.
    pub reference_distance: f32,
    /// Beyond this distance a sound is silent.
    pub max_distance: f32,
    /// How quickly volume falls between the two: `1.0` is the inverse-distance law.
    pub rolloff: f32,
}

impl Default for SpatialSettings {
    /// Tuned for worlds measured in pixels: full volume within 100, silent beyond 1500.
    fn default() -> Self {
        Self {
            reference_distance: 100.0,
            max_distance: 1500.0,
            rolloff: 1.0,
        }
    }
}

/// Gain and pan for one emitter, as heard by the listener.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spatialized {
    /// Linear amplitude multiplier in `[0, 1]`.
    pub gain: f32,
    /// Stereo position: `-1` hard left, `0` centre, `1` hard right.
    pub pan: f32,
}

/// Computes how an emitter at `emitter` sounds to a listener at `listener` whose right-hand
/// direction is `right` (a unit vector; `Vec3::X` in 2D).
///
/// Gain follows a clamped inverse-distance law, faded linearly to zero at `max_distance` so
/// sounds do not cut off abruptly. Pan is the sideways part of the direction to the emitter;
/// inside `reference_distance` it shrinks towards the centre, so a sound on top of the
/// listener plays in both ears. HRTF is out of scope (FR-4.6).
#[must_use]
pub fn spatialize(
    listener: Vec3,
    right: Vec3,
    emitter: Vec3,
    settings: &SpatialSettings,
) -> Spatialized {
    let offset = emitter - listener;
    let distance = offset.length();
    let reference = settings.reference_distance.max(f32::EPSILON);
    let max = settings.max_distance.max(reference);

    let gain = if distance <= reference {
        1.0
    } else if distance >= max {
        0.0
    } else {
        let excess = distance - reference;
        let inverse = reference / (reference + settings.rolloff.max(0.0) * excess);
        let fade = 1.0 - excess / (max - reference);
        inverse * fade
    };

    let pan = (offset.dot(right) / distance.max(reference)).clamp(-1.0, 1.0);
    Spatialized { gain, pan }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-5;

    fn at(x: f32, y: f32, z: f32) -> Spatialized {
        spatialize(
            Vec3::ZERO,
            Vec3::X,
            Vec3::new(x, y, z),
            &SpatialSettings::default(),
        )
    }

    #[test]
    fn gain_falls_with_distance() {
        assert!((at(0.0, 0.0, 0.0).gain - 1.0).abs() < EPS);
        assert!((at(0.0, 100.0, 0.0).gain - 1.0).abs() < EPS);
        let near = at(0.0, 200.0, 0.0).gain;
        let far = at(0.0, 800.0, 0.0).gain;
        assert!(near < 1.0 && far < near && far > 0.0);
        assert!(at(0.0, 1500.0, 0.0).gain.abs() < EPS);
        assert!(at(0.0, 9000.0, 0.0).gain.abs() < EPS);
    }

    #[test]
    fn pans_with_direction() {
        assert!((at(500.0, 0.0, 0.0).pan - 1.0).abs() < EPS);
        assert!((at(-500.0, 0.0, 0.0).pan + 1.0).abs() < EPS);
        assert!(
            at(0.0, 500.0, 0.0).pan.abs() < EPS,
            "straight ahead is centred"
        );
        assert!(at(0.0, 0.0, 500.0).pan.abs() < EPS, "3D: above is centred");
        let diagonal = at(300.0, 300.0, 0.0).pan;
        assert!((diagonal - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4);
        // Close by, panning is partial.
        assert!((at(50.0, 0.0, 0.0).pan - 0.5).abs() < EPS);
        assert!(at(0.0, 0.0, 0.0).pan.abs() < EPS);
    }

    #[test]
    fn listener_orientation_matters() {
        // A listener facing the other way hears a sound at +X on the left.
        let s = spatialize(
            Vec3::ZERO,
            Vec3::NEG_X,
            Vec3::new(500.0, 0.0, 0.0),
            &SpatialSettings::default(),
        );
        assert!((s.pan + 1.0).abs() < EPS);
    }
}
