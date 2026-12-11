//! The ECS side: the step system and world setup.

use crate::body::{BodyType, RigidBody};
use crate::collider::Collider;
use crate::world::{BodyState, CollisionEvent, PhysicsSettings, PhysicsWorld};
use strata_core::Transform2D;
use strata_ecs::{Entity, Events, Query, Res, ResMut, World};

/// Inserts the physics resources into `world`: `settings`, an empty [`PhysicsWorld`] and the
/// [`Events<CollisionEvent>`] buffer (registered with [`World::add_event`]).
pub fn init(world: &mut World, settings: PhysicsSettings) {
    world.insert_resource(settings);
    world.insert_resource(PhysicsWorld::new());
    world.add_event::<CollisionEvent>();
}

/// Advances every entity with a [`Transform2D`] and a [`RigidBody`] by one step. Register it
/// in `FixedUpdate`; systems registered before it see the previous positions, systems after it
/// see the new ones and this tick's collision events ([`Events::this_tick`]).
///
/// Requires the resources inserted by [`init`].
// Systems receive their parameters by value.
#[allow(clippy::needless_pass_by_value)]
pub fn physics_step(
    mut bodies: Query<(Entity, &mut Transform2D, &mut RigidBody)>,
    mut colliders: Query<&Collider>,
    settings: Res<PhysicsSettings>,
    mut physics: ResMut<PhysicsWorld>,
    mut events: ResMut<Events<CollisionEvent>>,
) {
    physics.bodies.clear();
    bodies.for_each(|(entity, transform, body)| {
        physics.bodies.push(BodyState {
            entity,
            position: transform.position,
            body: *body,
            collider: colliders.get(entity).copied(),
        });
    });

    physics.step(&settings, &mut events);

    for state in &physics.bodies {
        if let Some((_, transform, body)) = bodies.get(state.entity) {
            if state.body.body_type != BodyType::Static {
                transform.position = state.position;
            }
            body.velocity = state.body.velocity;
        }
    }
}
