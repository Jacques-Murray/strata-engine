//! Rigid bodies (FR-4.1).

use strata_core::math::Vec2;
use strata_ecs::{Reflect, ReflectError, Value, field};

/// How a body takes part in the simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Reflect)]
pub enum BodyType {
    /// Moved by gravity, acceleration and collisions.
    Dynamic,
    /// Moved only by its velocity. Pushes dynamic bodies but is never pushed back.
    Kinematic,
    /// Never moves. Walls, floors, scenery.
    Static,
}

/// A rigid body, integrated each fixed tick with semi-implicit Euler (FR-4.1).
///
/// Its position lives in the entity's [`Transform2D`](strata_core::Transform2D). Give it a
/// [`Collider`](crate::Collider) to make it collide. Static scenery that collides needs a
/// `RigidBody::fixed()` too.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RigidBody {
    /// Dynamic, kinematic or static.
    pub body_type: BodyType,
    /// Linear velocity in world units per second.
    pub velocity: Vec2,
    /// Constant acceleration applied every tick, on top of gravity (e.g. thrust). Dynamic
    /// bodies only.
    pub acceleration: Vec2,
    /// Multiplier on the world's gravity. Dynamic bodies only.
    pub gravity_scale: f32,
    /// Velocity decay per second: each tick multiplies the velocity by
    /// `1 / (1 + dt * linear_damping)`. Dynamic bodies only.
    pub linear_damping: f32,
    mass: f32,
    inv_mass: f32,
}

impl RigidBody {
    /// A dynamic body of the given mass. A mass that is not finite and positive becomes `1.0`.
    #[must_use]
    pub fn dynamic(mass: f32) -> Self {
        let mut body = Self {
            body_type: BodyType::Dynamic,
            velocity: Vec2::ZERO,
            acceleration: Vec2::ZERO,
            gravity_scale: 1.0,
            linear_damping: 0.0,
            mass: 1.0,
            inv_mass: 1.0,
        };
        body.set_mass(mass);
        body
    }

    /// A kinematic body: infinite mass, moved only by its velocity.
    #[must_use]
    pub const fn kinematic() -> Self {
        Self::immovable(BodyType::Kinematic)
    }

    /// A static body: infinite mass, never moves.
    #[must_use]
    pub const fn fixed() -> Self {
        Self::immovable(BodyType::Static)
    }

    const fn immovable(body_type: BodyType) -> Self {
        Self {
            body_type,
            velocity: Vec2::ZERO,
            acceleration: Vec2::ZERO,
            gravity_scale: 0.0,
            linear_damping: 0.0,
            mass: f32::INFINITY,
            inv_mass: 0.0,
        }
    }

    /// Returns `self` with `velocity` set.
    #[must_use]
    pub const fn with_velocity(mut self, velocity: Vec2) -> Self {
        self.velocity = velocity;
        self
    }

    /// Returns `self` with `acceleration` set.
    #[must_use]
    pub const fn with_acceleration(mut self, acceleration: Vec2) -> Self {
        self.acceleration = acceleration;
        self
    }

    /// Returns `self` with `gravity_scale` set.
    #[must_use]
    pub const fn with_gravity_scale(mut self, gravity_scale: f32) -> Self {
        self.gravity_scale = gravity_scale;
        self
    }

    /// Returns `self` with `linear_damping` set.
    #[must_use]
    pub const fn with_linear_damping(mut self, linear_damping: f32) -> Self {
        self.linear_damping = linear_damping;
        self
    }

    /// Mass (`f32::INFINITY` for kinematic and static bodies).
    #[must_use]
    pub const fn mass(&self) -> f32 {
        self.mass
    }

    /// Inverse mass (`0.0` for kinematic and static bodies).
    #[must_use]
    pub const fn inv_mass(&self) -> f32 {
        self.inv_mass
    }

    /// Sets the mass of a dynamic body. Ignored for kinematic and static bodies. A mass that
    /// is not finite and positive becomes `1.0`.
    pub fn set_mass(&mut self, mass: f32) {
        if self.body_type != BodyType::Dynamic {
            return;
        }
        let mass = if mass.is_finite() && mass > 0.0 {
            mass
        } else {
            1.0
        };
        self.mass = mass;
        self.inv_mass = 1.0 / mass;
    }

    /// Changes the body type, updating the mass: a body made dynamic gets mass `1.0`.
    pub fn set_body_type(&mut self, body_type: BodyType) {
        if body_type == self.body_type {
            return;
        }
        let velocity = self.velocity;
        *self = match body_type {
            BodyType::Dynamic => Self::dynamic(1.0),
            BodyType::Kinematic => Self::kinematic(),
            BodyType::Static => Self::fixed(),
        };
        if body_type != BodyType::Static {
            self.velocity = velocity;
        }
    }

    /// Changes the velocity of a dynamic body by `impulse / mass`. No effect on other bodies.
    pub fn apply_impulse(&mut self, impulse: Vec2) {
        self.velocity += impulse * self.inv_mass;
    }
}

/// Reflected by hand: the mass is stored only for dynamic bodies (as `mass: Some(m)`), and
/// rebuilding goes through the constructors so `inv_mass` stays consistent.
impl Reflect for RigidBody {
    fn to_value(&self) -> Value {
        let mass = (self.body_type == BodyType::Dynamic).then_some(self.mass);
        Value::Map(vec![
            ("body_type".into(), self.body_type.to_value()),
            ("velocity".into(), self.velocity.to_value()),
            ("acceleration".into(), self.acceleration.to_value()),
            ("gravity_scale".into(), self.gravity_scale.to_value()),
            ("linear_damping".into(), self.linear_damping.to_value()),
            ("mass".into(), mass.to_value()),
        ])
    }

    fn from_value(value: &Value) -> Result<Self, ReflectError> {
        let body_type: BodyType = field(value, "body_type")?;
        let mass: Option<f32> = field(value, "mass")?;
        let mut body = match body_type {
            BodyType::Dynamic => Self::dynamic(mass.unwrap_or(1.0)),
            BodyType::Kinematic => Self::kinematic(),
            BodyType::Static => Self::fixed(),
        };
        body.velocity = field(value, "velocity")?;
        body.acceleration = field(value, "acceleration")?;
        body.gravity_scale = field(value, "gravity_scale")?;
        body.linear_damping = field(value, "linear_damping")?;
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mass_and_inverse_mass() {
        let body = RigidBody::dynamic(4.0);
        assert!((body.inv_mass() - 0.25).abs() < f32::EPSILON);
        assert!((RigidBody::dynamic(-1.0).mass() - 1.0).abs() < f32::EPSILON);
        assert!((RigidBody::dynamic(f32::NAN).mass() - 1.0).abs() < f32::EPSILON);
        assert!(RigidBody::fixed().inv_mass().abs() < f32::EPSILON);
        assert!(RigidBody::kinematic().mass().is_infinite());

        let mut fixed = RigidBody::fixed();
        fixed.set_mass(3.0);
        assert!(fixed.inv_mass().abs() < f32::EPSILON);
    }

    #[test]
    fn impulses_respect_mass() {
        let mut body = RigidBody::dynamic(2.0);
        body.apply_impulse(Vec2::new(4.0, 0.0));
        assert_eq!(body.velocity, Vec2::new(2.0, 0.0));

        let mut kinematic = RigidBody::kinematic().with_velocity(Vec2::X);
        kinematic.apply_impulse(Vec2::new(100.0, 0.0));
        assert_eq!(kinematic.velocity, Vec2::X);
    }

    #[test]
    fn changing_body_type() {
        let mut body = RigidBody::kinematic().with_velocity(Vec2::X);
        body.set_body_type(BodyType::Dynamic);
        assert_eq!(body.body_type, BodyType::Dynamic);
        assert!((body.mass() - 1.0).abs() < f32::EPSILON);
        assert_eq!(body.velocity, Vec2::X);
        body.set_body_type(BodyType::Static);
        assert_eq!(body.velocity, Vec2::ZERO);
        assert!(body.inv_mass().abs() < f32::EPSILON);
    }
}
