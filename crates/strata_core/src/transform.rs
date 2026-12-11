//! World-space placement shared by physics, audio and gameplay.

use crate::math::Vec2;

/// Position, rotation and scale of an object in 2D world space (Y up, radians
/// counter-clockwise).
///
/// Physics reads and writes `position`; colliders are axis-aligned and ignore `rotation` and
/// `scale`. Audio reads `position` for listeners and emitters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform2D {
    /// World position.
    pub position: Vec2,
    /// Rotation in radians, counter-clockwise.
    pub rotation: f32,
    /// Non-uniform scale.
    pub scale: Vec2,
}

impl Default for Transform2D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform2D {
    /// At the origin, unrotated, unit scale.
    pub const IDENTITY: Self = Self {
        position: Vec2::ZERO,
        rotation: 0.0,
        scale: Vec2::ONE,
    };

    /// A transform at `position`.
    #[must_use]
    pub const fn from_position(position: Vec2) -> Self {
        Self {
            position,
            ..Self::IDENTITY
        }
    }

    /// A transform at `(x, y)`.
    #[must_use]
    pub const fn from_xy(x: f32, y: f32) -> Self {
        Self::from_position(Vec2::new(x, y))
    }

    /// Returns `self` with `rotation` replaced.
    #[must_use]
    pub const fn with_rotation(mut self, rotation: f32) -> Self {
        self.rotation = rotation;
        self
    }

    /// Returns `self` with `scale` replaced.
    #[must_use]
    pub const fn with_scale(mut self, scale: Vec2) -> Self {
        self.scale = scale;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builders() {
        let t = Transform2D::from_xy(1.0, 2.0)
            .with_rotation(0.5)
            .with_scale(Vec2::splat(3.0));
        assert_eq!(t.position, Vec2::new(1.0, 2.0));
        assert!((t.rotation - 0.5).abs() < f32::EPSILON);
        assert_eq!(t.scale, Vec2::splat(3.0));
        assert_eq!(Transform2D::default(), Transform2D::IDENTITY);
    }
}
