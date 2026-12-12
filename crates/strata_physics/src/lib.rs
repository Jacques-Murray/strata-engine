#![forbid(unsafe_code)]
//! Deterministic 2D rigid-body physics for Strata Engine (SRS §3.4).
//!
//! - [`RigidBody`]: dynamic, kinematic or static bodies with mass, velocity, acceleration,
//!   gravity scale and linear damping, integrated with semi-implicit Euler (FR-4.1).
//! - [`Collider`]: axis-aligned boxes and circles with restitution, friction, collision
//!   layers and sensors. A sweep-and-prune broad phase emits pairs sorted by
//!   `(Entity, Entity)` (FR-4.2).
//! - Contacts are resolved by sequential impulses with a fixed iteration count, and reported
//!   as [`CollisionEvent`]s (`Started`, `Persisting`, `Ended`) (FR-4.3).
//! - [`PhysicsWorld::raycast`] returns the closest [`RayHit`] (FR-4.4).
//!
//! Bodies are positioned by their entity's [`Transform2D`](strata_core::Transform2D).
//! [`physics_step`] runs one step; register it in `FixedUpdate`. Results depend only on the
//! initial state and the sequence of steps, never on the frame rate (SRS §2.5).
//!
//! ```
//! use strata_core::Transform2D;
//! use strata_core::math::Vec2;
//! use strata_ecs::{Events, Schedule, Stage, World};
//! use strata_physics::{Collider, CollisionEvent, PhysicsSettings, RigidBody, physics_step};
//!
//! let mut world = World::new();
//! strata_physics::init(&mut world, PhysicsSettings::new(1.0 / 60.0));
//! let ball = world.spawn((
//!     Transform2D::from_xy(0.0, 100.0),
//!     RigidBody::dynamic(1.0),
//!     Collider::circle(10.0).with_restitution(0.8),
//! ));
//! world.spawn((
//!     Transform2D::from_xy(0.0, 0.0),
//!     RigidBody::fixed(),
//!     Collider::rectangle(Vec2::new(400.0, 20.0)),
//! ));
//!
//! let mut schedule = Schedule::new();
//! schedule.add_system(Stage::FixedUpdate, physics_step)?;
//!
//! let mut bounced = false;
//! for _ in 0..120 {
//!     world.begin_event_tick();
//!     schedule.run_stage(Stage::FixedUpdate, &mut world)?;
//!     let events = world.resource::<Events<CollisionEvent>>().unwrap();
//!     bounced |= events.this_tick().any(|e| e.involves(ball));
//!     drop(events);
//!     world.end_event_frame();
//! }
//! assert!(bounced);
//! // The ball never falls through the floor.
//! assert!(world.get::<Transform2D>(ball).unwrap().position.y > 10.0);
//! # Ok::<(), strata_ecs::SystemError>(())
//! ```

mod body;
mod collider;
mod contact;
mod system;
mod world;

pub use body::{BodyType, RigidBody};
pub use collider::{Aabb, Collider, Shape};
pub use contact::{Contact, contact};
pub use system::{init, physics_step};
pub use world::{CollisionEvent, CollisionPhase, PhysicsSettings, PhysicsWorld, RayHit};

/// Registers the physics components with a type registry (FR-5.4), so scenes can save them
/// and the editor can inspect them: `RigidBody`, `Collider`.
///
/// # Errors
/// Returns an error if either name or type is already registered.
pub fn register_types(
    registry: &mut strata_ecs::TypeRegistry,
) -> Result<(), strata_ecs::RegistrationError> {
    registry
        .register::<RigidBody>("RigidBody")?
        .register::<Collider>("Collider")?;
    Ok(())
}

#[cfg(test)]
mod tests;
