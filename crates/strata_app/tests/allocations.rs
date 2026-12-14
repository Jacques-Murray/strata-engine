//! NFR-5.3: once warmed up, a frame of simulation and render queueing allocates nothing.
//!
//! `allocation-counter` replaces the global allocator in this test binary and counts the
//! allocations made on the current thread inside `measure`.
#![cfg(all(feature = "ecs", feature = "physics"))]

use std::time::Duration;
use strata_app::EngineConfig;
use strata_app::ecs::{EcsApp, Models, SpriteQueue};
use strata_app::strata_ecs::{Query, Res, ResMut, Stage};
use strata_app::strata_physics::{Collider, RigidBody};
use strata_app::strata_render::{
    BoundingSphere, DirectionalLight, MaterialId, MeshId, MeshInstance, Model, ModelInstance,
    ModelPart, PointLight, Sprite, TextureId,
};
use strata_core::math::{Mat4, Vec2, Vec3};
use strata_core::{Transform2D, Transform3D};

/// Sprites queued every frame, as in NFR-5.1 and NFR-5.2.
const SPRITES: u32 = 10_000;

/// Marks an entity drawn as a sprite.
struct Drawn(Sprite);

#[allow(clippy::needless_pass_by_value)]
fn queue_sprites(mut queue: ResMut<SpriteQueue>, mut sprites: Query<(&Transform2D, &Drawn)>) {
    sprites.for_each(|(transform, drawn)| {
        queue.push(Sprite {
            position: transform.position,
            ..drawn.0
        });
    });
}

#[allow(clippy::needless_pass_by_value)]
fn wander(mut sprites: Query<(&mut Transform2D, &Drawn)>, time: Res<strata_app::ecs::FixedTime>) {
    let dt = time.delta_secs();
    sprites.for_each(|(transform, _)| {
        transform.position.x += dt;
    });
}

#[allow(clippy::cast_precision_loss)] // Small grid coordinates.
fn build_app() -> EcsApp {
    let mut app = EcsApp::new(EngineConfig::default()).unwrap();
    app.add_physics().unwrap();
    app.add_3d().unwrap();
    app.add_system(Stage::FixedUpdate, wander)
        .unwrap()
        .add_system(Stage::Render, queue_sprites)
        .unwrap();

    let world = app.world_mut();
    for i in 0..SPRITES {
        let (x, y) = ((i % 100) as f32, (i / 100) as f32);
        world.spawn((
            Transform2D::from_xy(x * 8.0, y * 8.0),
            Drawn(Sprite::new(TextureId(0), Vec2::ZERO, Vec2::splat(8.0))),
        ));
    }

    // Bodies falling onto a floor and coming to rest on each other: contacts, events.
    world.spawn((
        Transform2D::from_xy(0.0, -10.0),
        RigidBody::fixed(),
        Collider::rectangle(Vec2::new(400.0, 20.0)),
    ));
    for i in 0..200 {
        let (x, y) = (
            (i % 20) as f32 * 12.0 - 120.0,
            (i / 20) as f32 * 12.0 + 10.0,
        );
        world.spawn((
            Transform2D::from_xy(x, y),
            RigidBody::dynamic(1.0),
            Collider::rectangle(Vec2::splat(10.0)),
        ));
    }

    // 3D: meshes, a model and lights, queued by add_3d's systems.
    for i in 0..500 {
        world.spawn((
            Transform3D::from_xyz(i as f32, 0.0, 0.0),
            MeshInstance {
                mesh: MeshId(i % 3),
                material: MaterialId(i % 5),
            },
        ));
    }
    let part = ModelPart {
        mesh: MeshId(0),
        material: MaterialId(0),
        transform: Mat4::IDENTITY,
        bounds: BoundingSphere {
            center: Vec3::ZERO,
            radius: 1.0,
        },
        node: None,
    };
    let model = world.resource_mut::<Models>().unwrap().add(Model {
        parts: vec![part; 4],
    });
    for i in 0..10 {
        world.spawn((
            Transform3D::from_xyz(0.0, i as f32, 0.0),
            ModelInstance { model },
        ));
        world.spawn((
            Transform3D::from_xyz(i as f32, 2.0, 0.0),
            PointLight::default(),
        ));
    }
    world.spawn((Transform3D::IDENTITY, DirectionalLight::default()));
    app
}

#[test]
fn steady_state_frames_do_not_allocate() {
    let mut app = build_app();
    // Uneven frame times, so frames run zero, one or two fixed ticks.
    let frames = [16, 17, 33, 8, 16, 25].map(Duration::from_millis);
    // Warm up: let buffers reach their working size and the bodies settle.
    for frame in frames.iter().cycle().take(600) {
        app.update(*frame);
    }
    let info = allocation_counter::measure(|| {
        for frame in frames.iter().cycle().take(120) {
            app.update(*frame);
        }
    });
    assert_eq!(
        info.count_total, 0,
        "{} allocations ({} bytes) in 120 steady frames",
        info.count_total, info.bytes_total
    );
}

#[test]
fn the_counter_sees_allocations() {
    // Guards the test above against counting nothing at all.
    let info = allocation_counter::measure(|| {
        std::hint::black_box(vec![1u8; 64]);
    });
    assert_eq!(info.count_total, 1);
}
