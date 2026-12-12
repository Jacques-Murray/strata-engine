#![forbid(unsafe_code)]
//! Entity Component System for Strata Engine (SRS §3.3).
//!
//! - [`Entity`]: generational 64-bit handles that detect stale access (FR-3.1).
//! - [`World`]: one contiguous [`SparseSet`] column per component type, plus resources (FR-3.2).
//! - [`Query`], [`Res`], [`ResMut`], [`Commands`]: typed system parameters; aliasing access is
//!   rejected when a system is registered (FR-3.3).
//! - [`Schedule`]: runs systems per [`Stage`] in a deterministic order (FR-3.3, SRS §2.5).
//!
//! The crate contains no `unsafe` code: columns are borrowed through `RefCell`s, and access
//! conflicts are ruled out ahead of time so those borrows cannot fail for registered systems.
//!
//! ```
//! use strata_ecs::{Commands, Entity, Query, Res, Schedule, Stage, World};
//!
//! struct Position(f32);
//! struct Velocity(f32);
//! struct Gravity(f32);
//!
//! fn fall(mut q: Query<(&mut Position, &mut Velocity)>, gravity: Res<Gravity>) {
//!     q.for_each(|(pos, vel)| {
//!         vel.0 -= gravity.0;
//!         pos.0 += vel.0;
//!     });
//! }
//!
//! fn despawn_below_ground(q: Query<(Entity, &Position)>, mut commands: Commands) {
//!     for (entity, pos) in q.iter() {
//!         if pos.0 < 0.0 {
//!             commands.despawn(entity);
//!         }
//!     }
//! }
//!
//! let mut world = World::new();
//! world.insert_resource(Gravity(1.0));
//! world.spawn((Position(1.5), Velocity(0.0)));
//!
//! let mut schedule = Schedule::new();
//! schedule
//!     .add_system(Stage::FixedUpdate, fall)?
//!     .add_system(Stage::FixedUpdate, despawn_below_ground)?;
//!
//! schedule.run_stage(Stage::FixedUpdate, &mut world)?; // y: 1.5 -> 0.5
//! assert_eq!(world.entity_count(), 1);
//! schedule.run_stage(Stage::FixedUpdate, &mut world)?; // y: 0.5 -> -1.5, despawned
//! assert_eq!(world.entity_count(), 0);
//! # Ok::<(), strata_ecs::SystemError>(())
//! ```

// Lets `#[derive(Reflect)]`, which names `::strata_ecs`, work inside this crate too.
extern crate self as strata_ecs;

mod entity;
mod error;
mod events;
mod query;
mod reflect;
mod registry;
mod schedule;
mod storage;
mod system;
mod world;

pub use entity::Entity;
pub use error::{EcsError, SystemError};
pub use events::Events;
pub use query::{
    EntityFetch, FetchItem, Query, QueryData, QueryFetch, QueryItem, ReadFetch, ReadOnlyFetch,
    WriteFetch,
};
pub use reflect::{Reflect, ReflectError, Value, element, field};
pub use registry::{RegistrationError, TypeRegistration, TypeRegistry};
pub use schedule::{Schedule, Stage};
pub use storage::SparseSet;
/// Derives [`Reflect`]; see the trait for the value layout and `#[reflect(skip)]`.
pub use strata_ecs_macros::Reflect;
pub use system::{
    Access, Commands, IntoSystem, Res, ResMut, System, SystemParam, SystemParamFunction,
    SystemParamItem,
};
pub use world::{Bundle, CommandQueue, Component, Resource, World};
