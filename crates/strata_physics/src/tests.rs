//! Behaviour tests that run the solver through the ECS system.

use crate::*;
use strata_core::Transform2D;
use strata_core::math::Vec2;
use strata_ecs::{Entity, Events, Schedule, Stage, World};

const DT: f32 = 1.0 / 60.0;

fn setup(gravity: Vec2) -> (World, Schedule) {
    let mut world = World::new();
    init(&mut world, PhysicsSettings::new(DT).with_gravity(gravity));
    let mut schedule = Schedule::new();
    schedule
        .add_system(Stage::FixedUpdate, physics_step)
        .unwrap();
    (world, schedule)
}

/// Runs one step and returns its events.
fn step(world: &mut World, schedule: &mut Schedule) -> Vec<CollisionEvent> {
    world.begin_event_tick();
    schedule.run_stage(Stage::FixedUpdate, world).unwrap();
    let events: Vec<_> = world
        .resource::<Events<CollisionEvent>>()
        .unwrap()
        .this_tick()
        .copied()
        .collect();
    world.end_event_frame();
    events
}

fn position(world: &World, e: Entity) -> Vec2 {
    world.get::<Transform2D>(e).unwrap().position
}

fn velocity(world: &World, e: Entity) -> Vec2 {
    world.get::<RigidBody>(e).unwrap().velocity
}

fn floor(world: &mut World) -> Entity {
    world.spawn((
        Transform2D::from_xy(0.0, 0.0),
        RigidBody::fixed(),
        Collider::rectangle(Vec2::new(1000.0, 20.0)),
    ))
}

fn approx(a: Vec2, b: Vec2, eps: f32) -> bool {
    (a - b).length() <= eps
}

#[test]
fn free_fall_is_semi_implicit_euler() {
    let mut world = World::new();
    init(
        &mut world,
        PhysicsSettings::new(0.1).with_gravity(Vec2::new(0.0, -10.0)),
    );
    let mut schedule = Schedule::new();
    schedule
        .add_system(Stage::FixedUpdate, physics_step)
        .unwrap();
    let body = world.spawn((Transform2D::default(), RigidBody::dynamic(1.0)));

    // v += g*dt first, then x += v*dt.
    for expected_y in [-0.1, -0.3, -0.6] {
        step(&mut world, &mut schedule);
        assert!((position(&world, body).y - expected_y).abs() < 1e-5);
    }
    assert!((velocity(&world, body).y + 3.0).abs() < 1e-5);
}

#[test]
fn acceleration_gravity_scale_and_damping() {
    let (mut world, mut schedule) = setup(Vec2::new(0.0, -100.0));
    let floaty = world.spawn((
        Transform2D::default(),
        RigidBody::dynamic(1.0)
            .with_gravity_scale(0.0)
            .with_acceleration(Vec2::new(60.0, 0.0)),
    ));
    let damped = world.spawn((
        Transform2D::default(),
        RigidBody::dynamic(1.0)
            .with_gravity_scale(0.0)
            .with_velocity(Vec2::new(100.0, 0.0))
            .with_linear_damping(60.0),
    ));
    step(&mut world, &mut schedule);
    assert!(approx(velocity(&world, floaty), Vec2::new(1.0, 0.0), 1e-4));
    // 1 / (1 + dt * 60) = 1/2.
    assert!(approx(velocity(&world, damped), Vec2::new(50.0, 0.0), 1e-3));
}

#[test]
fn static_and_kinematic_bodies() {
    let (mut world, mut schedule) = setup(Vec2::new(0.0, -980.0));
    let wall = world.spawn((
        Transform2D::from_xy(5.0, 5.0),
        RigidBody::fixed(),
        Collider::circle(1.0),
    ));
    let mover = world.spawn((
        Transform2D::default(),
        RigidBody::kinematic().with_velocity(Vec2::new(60.0, 0.0)),
        Collider::rectangle(Vec2::splat(20.0)),
    ));
    let ball = world.spawn((
        Transform2D::from_xy(21.0, 0.0),
        RigidBody::dynamic(1.0).with_gravity_scale(0.0),
        Collider::circle(2.0),
    ));
    for _ in 0..30 {
        step(&mut world, &mut schedule);
    }
    assert_eq!(position(&world, wall), Vec2::new(5.0, 5.0));
    // The kinematic body keeps its velocity, ignores gravity and pushes the ball.
    assert_eq!(velocity(&world, mover), Vec2::new(60.0, 0.0));
    assert!((position(&world, mover).x - 30.0).abs() < 1e-3);
    assert!(
        position(&world, ball).x >= 41.9,
        "the ball stays ahead of the box"
    );
    assert!(position(&world, ball).x > 21.0);
    assert!(velocity(&world, ball).x > 0.0);
}

#[test]
fn elastic_collision_swaps_velocities() {
    let (mut world, mut schedule) = setup(Vec2::ZERO);
    let collider = Collider::circle(1.0)
        .with_restitution(1.0)
        .with_friction(0.0);
    let a = world.spawn((
        Transform2D::from_xy(-0.95, 0.0),
        RigidBody::dynamic(1.0).with_velocity(Vec2::new(200.0, 0.0)),
        collider,
    ));
    let b = world.spawn((
        Transform2D::from_xy(0.95, 0.0),
        RigidBody::dynamic(1.0).with_velocity(Vec2::new(-200.0, 0.0)),
        collider,
    ));
    let events = step(&mut world, &mut schedule);
    assert!(approx(velocity(&world, a), Vec2::new(-200.0, 0.0), 1e-3));
    assert!(approx(velocity(&world, b), Vec2::new(200.0, 0.0), 1e-3));
    // Each body's momentum changed by 400 (mass 1).
    assert_eq!(events.len(), 1);
    assert!((events[0].impulse - 400.0).abs() < 1e-2);
}

#[test]
fn inelastic_collision_conserves_momentum() {
    let (mut world, mut schedule) = setup(Vec2::ZERO);
    let collider = Collider::circle(1.0).with_friction(0.0);
    let heavy = world.spawn((
        Transform2D::from_xy(-0.95, 0.0),
        RigidBody::dynamic(3.0).with_velocity(Vec2::new(40.0, 0.0)),
        collider,
    ));
    let light = world.spawn((
        Transform2D::from_xy(0.95, 0.0),
        RigidBody::dynamic(1.0),
        collider,
    ));
    step(&mut world, &mut schedule);
    let (va, vb) = (velocity(&world, heavy), velocity(&world, light));
    assert!(approx(va, vb, 1e-3), "restitution 0: they move together");
    assert!((3.0 * va.x + vb.x - 120.0).abs() < 1e-2);
}

#[test]
fn ball_bounces_and_never_falls_through() {
    let (mut world, mut schedule) = setup(Vec2::new(0.0, -980.0));
    floor(&mut world);
    let ball = world.spawn((
        Transform2D::from_xy(0.0, 200.0),
        RigidBody::dynamic(1.0),
        Collider::circle(10.0).with_restitution(0.8),
    ));
    let mut bounced = false;
    let mut lowest = f32::MAX;
    for _ in 0..240 {
        step(&mut world, &mut schedule);
        lowest = lowest.min(position(&world, ball).y);
        bounced |= velocity(&world, ball).y > 100.0;
    }
    assert!(bounced);
    // Floor top is y = 10, so the centre touches at 20. Speculative contacts stop the ball
    // at the surface instead of letting it sink by a step's travel (~10 px here).
    assert!(lowest > 19.0, "lowest = {lowest}");
}

#[test]
fn box_settles_on_the_floor() {
    let (mut world, mut schedule) = setup(Vec2::new(0.0, -980.0));
    floor(&mut world);
    let crate_ = world.spawn((
        Transform2D::from_xy(0.0, 60.0),
        RigidBody::dynamic(2.0),
        Collider::rectangle(Vec2::splat(40.0)),
    ));
    for _ in 0..300 {
        step(&mut world, &mut schedule);
    }
    let y = position(&world, crate_).y;
    assert!((y - 30.0).abs() < 1.5, "y = {y}");
    assert!(velocity(&world, crate_).length() < 20.0);
}

#[test]
fn friction_slows_sliding() {
    let (mut world, mut schedule) = setup(Vec2::new(0.0, -980.0));
    floor(&mut world);
    let slider = |friction: f32| {
        (
            Transform2D::from_xy(0.0, 29.5),
            RigidBody::dynamic(1.0).with_velocity(Vec2::new(200.0, 0.0)),
            Collider::rectangle(Vec2::splat(40.0)).with_friction(friction),
        )
    };
    let rough = world.spawn(slider(1.0));
    let mut smooth_world = World::new();
    init(&mut smooth_world, PhysicsSettings::new(DT));
    floor(&mut smooth_world);
    let smooth = smooth_world.spawn(slider(0.0));
    for _ in 0..30 {
        step(&mut world, &mut schedule);
        step(&mut smooth_world, &mut schedule);
    }
    assert!(velocity(&world, rough).x < 100.0);
    assert!((velocity(&smooth_world, smooth).x - 200.0).abs() < 1.0);
}

#[test]
fn collision_phases() {
    let (mut world, mut schedule) = setup(Vec2::new(0.0, -980.0));
    let ground = floor(&mut world);
    let ball = world.spawn((
        Transform2D::from_xy(0.0, 25.0),
        RigidBody::dynamic(1.0),
        Collider::circle(10.0),
    ));

    let mut phases = Vec::new();
    for _ in 0..20 {
        phases.extend(step(&mut world, &mut schedule).iter().map(|e| e.phase));
    }
    assert_eq!(phases[0], CollisionPhase::Started);
    assert!(phases[1..].iter().all(|&p| p == CollisionPhase::Persisting));

    let first = step(&mut world, &mut schedule)[0];
    assert_eq!((first.a, first.b), (ground, ball));
    assert_eq!(first.other(ball), Some(ground));
    assert_eq!(first.other(Entity::from_bits(u64::MAX)), None);
    assert!(
        first.normal.y > 0.99,
        "normal points from the floor to the ball"
    );

    // Teleporting away ends the contact.
    world.get_mut::<Transform2D>(ball).unwrap().position.y = 500.0;
    let events = step(&mut world, &mut schedule);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].phase, CollisionPhase::Ended);

    // So does despawning one side.
    world.get_mut::<Transform2D>(ball).unwrap().position.y = 19.0;
    assert_eq!(
        step(&mut world, &mut schedule)[0].phase,
        CollisionPhase::Started
    );
    world.despawn(ground);
    let events = step(&mut world, &mut schedule);
    assert_eq!(events[0].phase, CollisionPhase::Ended);
    assert!(events[0].involves(ground));
}

#[test]
fn layers_sensors_and_static_pairs() {
    let (mut world, mut schedule) = setup(Vec2::new(0.0, -980.0));
    world.spawn((
        Transform2D::from_xy(0.0, 0.0),
        RigidBody::fixed(),
        Collider::rectangle(Vec2::new(1000.0, 20.0)).with_layers(0b01, u32::MAX),
    ));
    // Overlapping statics never pair.
    world.spawn((
        Transform2D::from_xy(5.0, 0.0),
        RigidBody::fixed(),
        Collider::circle(5.0),
    ));
    let ghost = world.spawn((
        Transform2D::from_xy(100.0, 15.0),
        RigidBody::dynamic(1.0),
        Collider::circle(10.0).with_layers(0b10, 0b10),
    ));
    let trigger = world.spawn((
        Transform2D::from_xy(-100.0, 100.0),
        RigidBody::fixed(),
        Collider::rectangle(Vec2::splat(30.0)).sensor(),
    ));
    let probe = world.spawn((
        Transform2D::from_xy(-100.0, 100.0),
        RigidBody::dynamic(1.0).with_gravity_scale(0.0),
        Collider::circle(1.0),
    ));

    let events = step(&mut world, &mut schedule);
    assert!(!events.iter().any(|e| e.involves(ghost)));
    let sensed: Vec<_> = events.iter().filter(|e| e.involves(trigger)).collect();
    assert_eq!(sensed.len(), 1);
    assert!(sensed[0].sensor && sensed[0].involves(probe));
    assert_eq!(velocity(&world, probe), Vec2::ZERO, "sensors never push");
    assert_eq!(events.len(), 1);

    for _ in 0..10 {
        step(&mut world, &mut schedule);
    }
    assert!(
        position(&world, ghost).y < 0.0,
        "the ghost falls through the floor"
    );
}

#[test]
fn raycasts() {
    let (mut world, mut schedule) = setup(Vec2::ZERO);
    let circle = world.spawn((
        Transform2D::from_xy(10.0, 0.0),
        RigidBody::fixed(),
        Collider::circle(1.0).with_layers(0b01, u32::MAX),
    ));
    let rect = world.spawn((
        Transform2D::from_xy(20.0, 0.0),
        RigidBody::fixed(),
        Collider::rectangle(Vec2::splat(2.0)).with_layers(0b10, u32::MAX),
    ));
    world.spawn((
        Transform2D::from_xy(5.0, 0.0),
        RigidBody::fixed(),
        Collider::circle(1.0).sensor(),
    ));
    step(&mut world, &mut schedule);
    let physics = world.resource::<PhysicsWorld>().unwrap();
    assert_eq!(physics.collider_count(), 3);

    let hit = physics
        .raycast(Vec2::ZERO, Vec2::new(3.0, 0.0), 100.0, u32::MAX)
        .unwrap();
    assert_eq!(hit.entity, circle, "sensors are skipped; closest wins");
    assert!((hit.distance - 9.0).abs() < 1e-5);
    assert!(approx(hit.point, Vec2::new(9.0, 0.0), 1e-5));
    assert!(approx(hit.normal, Vec2::NEG_X, 1e-5));

    let masked = physics.raycast(Vec2::ZERO, Vec2::X, 100.0, 0b10).unwrap();
    assert_eq!(masked.entity, rect);
    assert!((masked.distance - 19.0).abs() < 1e-5);
    assert_eq!(masked.normal, Vec2::NEG_X);

    let from_below = physics
        .raycast(Vec2::new(20.0, -10.0), Vec2::Y, 100.0, u32::MAX)
        .unwrap();
    assert_eq!(from_below.normal, Vec2::NEG_Y);
    assert!((from_below.distance - 9.0).abs() < 1e-5);

    let inside = physics
        .raycast(Vec2::new(10.0, 0.5), Vec2::X, 100.0, u32::MAX)
        .unwrap();
    assert_eq!((inside.entity, inside.distance), (circle, 0.0));

    assert!(
        physics
            .raycast(Vec2::ZERO, Vec2::X, 5.0, u32::MAX)
            .is_none()
    );
    assert!(
        physics
            .raycast(Vec2::ZERO, Vec2::NEG_X, 100.0, u32::MAX)
            .is_none()
    );
    assert!(
        physics
            .raycast(Vec2::ZERO, Vec2::ZERO, 100.0, u32::MAX)
            .is_none()
    );
    assert!(
        physics
            .raycast(Vec2::ZERO, Vec2::Y, 100.0, u32::MAX)
            .is_none()
    );
}

/// Final positions and velocities of a crowded scene, as raw bits.
fn crowded_run() -> Vec<(u32, u32, u32, u32)> {
    let (mut world, mut schedule) = setup(Vec2::new(0.0, -980.0));
    floor(&mut world);
    let mut balls = Vec::new();
    for i in 0..60u8 {
        let x = f32::from(i % 10) * 15.0 - 70.0;
        let y = 40.0 + f32::from(i / 10) * 18.0;
        let collider = if i % 3 == 0 {
            Collider::rectangle(Vec2::splat(14.0))
        } else {
            Collider::circle(7.0).with_restitution(0.5)
        };
        balls.push(world.spawn((
            Transform2D::from_xy(x, y),
            RigidBody::dynamic(1.0 + f32::from(i % 4)),
            collider,
        )));
    }
    let mut previous_order = Vec::new();
    for _ in 0..300 {
        let events = step(&mut world, &mut schedule);
        // Events are sorted by pair within each step (FR-4.2).
        let order: Vec<_> = events
            .iter()
            .filter(|e| e.phase != CollisionPhase::Ended)
            .map(|e| (e.a, e.b))
            .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]));
        assert!(events.iter().all(|e| e.a < e.b));
        previous_order = order;
    }
    assert_ne!(previous_order.len(), 0, "the pile is still touching");
    balls
        .iter()
        .map(|&b| {
            let (p, v) = (position(&world, b), velocity(&world, b));
            (p.x.to_bits(), p.y.to_bits(), v.x.to_bits(), v.y.to_bits())
        })
        .collect()
}

#[test]
fn simulation_is_deterministic() {
    assert_eq!(crowded_run(), crowded_run());
}

#[test]
fn bouncy_ball_comes_to_rest() {
    // Regression: restitution measured after gravity fed a small endless hop.
    let (mut world, mut schedule) = setup(Vec2::new(0.0, -980.0));
    floor(&mut world);
    let ball = world.spawn((
        Transform2D::from_xy(0.0, 300.0),
        RigidBody::dynamic(1.0),
        Collider::circle(12.0).with_restitution(0.65),
    ));
    for _ in 0..600 {
        step(&mut world, &mut schedule);
    }
    for _ in 0..60 {
        let events = step(&mut world, &mut schedule);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].phase, CollisionPhase::Persisting);
        assert!(velocity(&world, ball).length() < 1e-3);
    }
    assert!((position(&world, ball).y - 22.0).abs() < 0.6);
}

#[test]
fn physics_components_reflect() {
    use strata_ecs::{Reflect, TypeRegistry, Value};

    let mut registry = TypeRegistry::with_core_types();
    register_types(&mut registry).unwrap();
    assert!(register_types(&mut registry).is_err());

    let bodies = [
        RigidBody::dynamic(2.5)
            .with_velocity(Vec2::new(3.0, -1.0))
            .with_gravity_scale(0.5)
            .with_linear_damping(0.25),
        RigidBody::kinematic().with_velocity(Vec2::X),
        RigidBody::fixed(),
    ];
    for body in bodies {
        let value = body.to_value();
        assert_eq!(RigidBody::from_value(&value).unwrap(), body);
    }
    assert_eq!(
        RigidBody::fixed().to_value().get("mass"),
        Some(&Value::Option(None))
    );

    for collider in [
        Collider::rectangle(Vec2::new(4.0, 2.0))
            .with_layers(2, 5)
            .sensor(),
        Collider::circle(3.0)
            .with_restitution(0.8)
            .with_friction(0.1),
    ] {
        assert_eq!(
            Collider::from_value(&collider.to_value()).unwrap(),
            collider
        );
    }
    assert_eq!(
        Collider::circle(1.0).to_value().get("shape"),
        Some(&Value::Map(vec![(
            "Circle".into(),
            Value::Map(vec![("radius".into(), Value::Float(1.0))])
        )]))
    );

    // Through the registry, as scenes and the editor use it.
    let mut world = World::new();
    let e = world.spawn((RigidBody::dynamic(4.0), Collider::circle(2.0)));
    let names: Vec<_> = registry
        .components_of(&world, e)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, ["RigidBody", "Collider"]);
    let mut body_value = registry.get("RigidBody").unwrap().get(&world, e).unwrap();
    *body_value.get_mut("mass").unwrap() = Some(8.0f32).to_value();
    registry
        .get("RigidBody")
        .unwrap()
        .insert(&mut world, e, &body_value)
        .unwrap();
    let body = world.get::<RigidBody>(e).unwrap();
    assert!((body.mass() - 8.0).abs() < f32::EPSILON);
    assert!((body.inv_mass() - 0.125).abs() < f32::EPSILON);
}
