//! Placement of an object in 3D world space.

use crate::math::{Mat4, Quat, Vec3};

/// Translation, rotation and scale of an object in 3D world space (right-handed, Y up,
/// −Z forward).
///
/// The rotation is a unit quaternion. [`Transform3D::matrix`] normalises it, so a rotation
/// edited by hand (in a scene file or the inspector) need not be exactly unit length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform3D {
    /// World position.
    pub translation: Vec3,
    /// Orientation.
    pub rotation: Quat,
    /// Non-uniform scale.
    pub scale: Vec3,
}

impl Default for Transform3D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform3D {
    /// At the origin, unrotated, unit scale.
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    /// A transform at `translation`.
    #[must_use]
    pub const fn from_translation(translation: Vec3) -> Self {
        Self {
            translation,
            ..Self::IDENTITY
        }
    }

    /// A transform at `(x, y, z)`.
    #[must_use]
    pub const fn from_xyz(x: f32, y: f32, z: f32) -> Self {
        Self::from_translation(Vec3::new(x, y, z))
    }

    /// Builds a transform from an affine matrix (such as a glTF node matrix). Shear, which
    /// a translation-rotation-scale transform cannot hold, is discarded.
    #[must_use]
    pub fn from_matrix(matrix: Mat4) -> Self {
        let (scale, rotation, translation) = matrix.to_scale_rotation_translation();
        Self {
            translation,
            rotation,
            scale,
        }
    }

    /// Returns `self` with `rotation` replaced.
    #[must_use]
    pub const fn with_rotation(mut self, rotation: Quat) -> Self {
        self.rotation = rotation;
        self
    }

    /// Returns `self` with `scale` replaced.
    #[must_use]
    pub const fn with_scale(mut self, scale: Vec3) -> Self {
        self.scale = scale;
        self
    }

    /// Returns `self` rotated so that its forward axis (−Z) points at `target`, with its up
    /// axis (+Y) as close to `up` as possible. Unchanged if `target` is at the translation
    /// or straight along `up`.
    #[must_use]
    pub fn looking_at(mut self, target: Vec3, up: Vec3) -> Self {
        let forward = (target - self.translation).normalize_or_zero();
        let right = forward.cross(up).normalize_or_zero();
        if forward == Vec3::ZERO || right == Vec3::ZERO {
            return self;
        }
        let up = right.cross(forward);
        self.rotation = Quat::from_mat3(&crate::math::Mat3::from_cols(right, up, -forward));
        self
    }

    /// The local-to-world matrix: scale, then rotate, then translate.
    #[must_use]
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            self.scale,
            self.rotation.normalize(),
            self.translation,
        )
    }

    /// The direction the transform faces (its local −Z axis) in world space.
    #[must_use]
    pub fn forward(&self) -> Vec3 {
        self.rotation.normalize() * Vec3::NEG_Z
    }

    /// The transform's local +X axis in world space.
    #[must_use]
    pub fn right(&self) -> Vec3 {
        self.rotation.normalize() * Vec3::X
    }

    /// The transform's local +Y axis in world space.
    #[must_use]
    pub fn up(&self) -> Vec3 {
        self.rotation.normalize() * Vec3::Y
    }

    /// `self` placed inside `parent`: the world transform of a child whose local transform
    /// is `self`. Exact for uniform parent scale; with non-uniform scale and rotation the
    /// shear is discarded (see [`Transform3D::from_matrix`]).
    #[must_use]
    pub fn mul_transform(&self, parent: &Self) -> Self {
        Self::from_matrix(parent.matrix() * self.matrix())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-5
    }

    #[test]
    fn builders_and_matrix() {
        let t = Transform3D::from_xyz(1.0, 2.0, 3.0)
            .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))
            .with_scale(Vec3::splat(2.0));
        assert_eq!(Transform3D::default(), Transform3D::IDENTITY);
        // +X scaled to 2, turned a quarter turn about +Y (to −Z), then moved.
        let p = t.matrix().transform_point3(Vec3::X);
        assert!(close(p, Vec3::new(1.0, 2.0, 1.0)), "{p}");
        assert!(close(t.forward(), Vec3::NEG_X));
        assert!(close(t.right(), Vec3::NEG_Z));
        assert!(close(t.up(), Vec3::Y));
    }

    #[test]
    fn unnormalised_rotations_still_rotate() {
        let t = Transform3D::IDENTITY.with_rotation(Quat::from_xyzw(0.0, 2.0, 0.0, 2.0));
        assert!(close(t.forward(), Vec3::NEG_X));
        let p = t.matrix().transform_point3(Vec3::X);
        assert!(close(p, Vec3::NEG_Z), "{p}");
    }

    #[test]
    fn looking_at_points_forward_at_the_target() {
        let t = Transform3D::from_xyz(0.0, 5.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y);
        assert!(close(t.forward(), Vec3::new(0.0, -1.0, -1.0).normalize()));
        assert!(close(t.right(), Vec3::X));
        // Degenerate cases leave the rotation alone.
        let same = Transform3D::from_xyz(1.0, 1.0, 1.0);
        assert_eq!(same.looking_at(Vec3::ONE, Vec3::Y), same);
        assert_eq!(
            Transform3D::IDENTITY.looking_at(Vec3::Y, Vec3::Y),
            Transform3D::IDENTITY
        );
    }

    #[test]
    fn matrices_round_trip_and_children_compose() {
        let parent = Transform3D::from_xyz(10.0, 0.0, 0.0)
            .with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2))
            .with_scale(Vec3::splat(2.0));
        let back = Transform3D::from_matrix(parent.matrix());
        assert!(close(back.translation, parent.translation));
        assert!(close(back.scale, parent.scale));
        // `angle_between` goes through `acos`, which is too coarse near 1 for a tight bound.
        assert!(back.rotation.dot(parent.rotation).abs() > 1.0 - 1e-6);

        let child = Transform3D::from_xyz(1.0, 0.0, 0.0);
        let world = child.mul_transform(&parent);
        // One unit along the parent's rotated, doubled +X, which now points along +Y.
        assert!(close(world.translation, Vec3::new(10.0, 2.0, 0.0)));
        assert!(close(world.scale, Vec3::splat(2.0)));
    }
}
