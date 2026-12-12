//! Collision shapes (FR-4.2).

use strata_core::math::Vec2;
use strata_ecs::Reflect;

/// An axis-aligned bounding box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    /// Lower-left corner.
    pub min: Vec2,
    /// Upper-right corner.
    pub max: Vec2,
}

impl Aabb {
    /// The box centred on `center` with the given half extents.
    #[must_use]
    pub fn from_center(center: Vec2, half_extents: Vec2) -> Self {
        Self {
            min: center - half_extents,
            max: center + half_extents,
        }
    }

    /// Whether the boxes overlap or touch.
    #[must_use]
    pub fn overlaps(&self, other: &Self) -> bool {
        self.min.x <= other.max.x
            && other.min.x <= self.max.x
            && self.min.y <= other.max.y
            && other.min.y <= self.max.y
    }

    /// Whether `point` is inside or on the boundary.
    #[must_use]
    pub fn contains(&self, point: Vec2) -> bool {
        point.cmpge(self.min).all() && point.cmple(self.max).all()
    }
}

/// The geometry of a [`Collider`], centred on the entity's position.
#[derive(Debug, Clone, Copy, PartialEq, Reflect)]
pub enum Shape {
    /// An axis-aligned box (`BoxCollider2D` in the SRS). Ignores the transform's rotation.
    Box {
        /// Half the width and half the height.
        half_extents: Vec2,
    },
    /// A circle (`CircleCollider2D` in the SRS).
    Circle {
        /// Radius.
        radius: f32,
    },
}

impl Shape {
    /// The bounding box of this shape at `position`.
    #[must_use]
    pub fn aabb(&self, position: Vec2) -> Aabb {
        match *self {
            Self::Box { half_extents } => Aabb::from_center(position, half_extents),
            Self::Circle { radius } => Aabb::from_center(position, Vec2::splat(radius)),
        }
    }
}

/// Makes an entity with a [`RigidBody`](crate::RigidBody) collide.
///
/// Two colliders interact when each one's `layers` intersect the other's `mask`.
#[derive(Debug, Clone, Copy, PartialEq, Reflect)]
pub struct Collider {
    /// The geometry.
    pub shape: Shape,
    /// Bounciness in `[0, 1]`: 0 absorbs, 1 bounces back at full speed. A contact uses the
    /// larger value of its two colliders.
    pub restitution: f32,
    /// Coulomb friction coefficient. A contact uses the geometric mean of its two colliders.
    pub friction: f32,
    /// Bit set of the layers this collider belongs to.
    pub layers: u32,
    /// Bit set of the layers this collider interacts with.
    pub mask: u32,
    /// A sensor reports [`CollisionEvent`](crate::CollisionEvent)s but is never pushed and
    /// never pushes.
    pub sensor: bool,
}

impl Collider {
    /// A box of the given full `size`, centred on the entity.
    #[must_use]
    pub fn rectangle(size: Vec2) -> Self {
        Self::new(Shape::Box {
            half_extents: size.abs() * 0.5,
        })
    }

    /// A circle of the given `radius`, centred on the entity.
    #[must_use]
    pub fn circle(radius: f32) -> Self {
        Self::new(Shape::Circle {
            radius: radius.abs(),
        })
    }

    /// A collider with the given shape, no bounce, friction `0.2`, on layer 1, interacting
    /// with every layer.
    #[must_use]
    pub const fn new(shape: Shape) -> Self {
        Self {
            shape,
            restitution: 0.0,
            friction: 0.2,
            layers: 1,
            mask: u32::MAX,
            sensor: false,
        }
    }

    /// Returns `self` with `restitution` set (clamped to `[0, 1]`).
    #[must_use]
    pub const fn with_restitution(mut self, restitution: f32) -> Self {
        self.restitution = restitution.clamp(0.0, 1.0);
        self
    }

    /// Returns `self` with `friction` set (at least `0`).
    #[must_use]
    pub const fn with_friction(mut self, friction: f32) -> Self {
        self.friction = friction.max(0.0);
        self
    }

    /// Returns `self` with its layer membership and interaction mask set.
    #[must_use]
    pub const fn with_layers(mut self, layers: u32, mask: u32) -> Self {
        self.layers = layers;
        self.mask = mask;
        self
    }

    /// Returns `self` as a sensor.
    #[must_use]
    pub const fn sensor(mut self) -> Self {
        self.sensor = true;
        self
    }

    /// Whether the two colliders' layers and masks let them interact.
    #[must_use]
    pub const fn interacts_with(&self, other: &Self) -> bool {
        self.layers & other.mask != 0 && other.layers & self.mask != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aabb_overlap_and_contains() {
        let a = Aabb::from_center(Vec2::ZERO, Vec2::ONE);
        let b = Aabb::from_center(Vec2::new(2.0, 0.0), Vec2::ONE);
        let c = Aabb::from_center(Vec2::new(2.1, 0.0), Vec2::ONE);
        assert!(a.overlaps(&b), "touching counts as overlapping");
        assert!(!a.overlaps(&c));
        assert!(a.contains(Vec2::new(1.0, -1.0)));
        assert!(!a.contains(Vec2::new(1.1, 0.0)));
    }

    #[test]
    fn shapes_and_builders() {
        let rect = Collider::rectangle(Vec2::new(-4.0, 2.0));
        assert_eq!(
            rect.shape,
            Shape::Box {
                half_extents: Vec2::new(2.0, 1.0)
            }
        );
        assert_eq!(
            Collider::circle(3.0).shape.aabb(Vec2::ONE),
            Aabb::from_center(Vec2::ONE, Vec2::splat(3.0))
        );
        let c = Collider::circle(1.0)
            .with_restitution(2.0)
            .with_friction(-1.0)
            .sensor();
        assert!((c.restitution - 1.0).abs() < f32::EPSILON);
        assert!(c.friction.abs() < f32::EPSILON);
        assert!(c.sensor);
    }

    #[test]
    fn layer_filtering() {
        let player = Collider::circle(1.0).with_layers(0b01, 0b10);
        let enemy = Collider::circle(1.0).with_layers(0b10, 0b01);
        let ghost = Collider::circle(1.0).with_layers(0b100, 0b100);
        assert!(player.interacts_with(&enemy));
        assert!(!player.interacts_with(&ghost));
        // Both sides must agree.
        let one_way = Collider::circle(1.0).with_layers(0b10, 0b100);
        assert!(!player.interacts_with(&one_way));
    }
}
