//! `EcsApp::add_3d`, run headless.
#![cfg(feature = "ecs")]

use std::time::Duration;
use strata_app::EngineConfig;
use strata_app::ecs::{EcsApp, LightQueue, MeshQueue, Models, engine_type_registry};
use strata_app::strata_ecs::{Res, ResMut, Stage};
use strata_app::strata_render::{
    AmbientLight, BoundingSphere, Camera3D, DirectionalLight, MaterialId, MeshId, MeshInstance,
    Model, ModelId, ModelInstance, ModelPart, PointLight,
};
use strata_core::Transform3D;
use strata_core::math::Mat4;
use strata_core::math::{Quat, Vec3};

#[derive(Default)]
struct Seen(Vec<Vec<(MeshId, Vec3)>>);

#[allow(clippy::needless_pass_by_value)]
fn record(queue: Res<MeshQueue>, mut seen: ResMut<Seen>) {
    seen.0.push(
        queue
            .draws()
            .iter()
            .map(|d| (d.mesh, d.transform.w_axis.truncate()))
            .collect(),
    );
}

#[test]
fn mesh_instances_are_queued_every_frame() {
    let mut app = EcsApp::new(EngineConfig::default()).unwrap();
    app.add_3d().unwrap();
    // A Render system added after `add_3d` sees what the built-in system queued.
    app.add_system(Stage::Render, record).unwrap();
    app.world_mut().insert_resource(Seen::default());
    let instance = |mesh| MeshInstance {
        mesh: MeshId(mesh),
        material: MaterialId(0),
    };
    app.world_mut()
        .spawn((Transform3D::from_xyz(1.0, 2.0, 3.0), instance(0)));
    app.world_mut()
        .spawn((Transform3D::from_xyz(-1.0, 0.0, 0.0), instance(1)));
    // No mesh: not drawn.
    app.world_mut().spawn((Transform3D::IDENTITY,));

    for _ in 0..3 {
        app.update(Duration::from_millis(16));
    }
    let seen = &app.world().resource::<Seen>().unwrap().0;
    assert_eq!(seen.len(), 3);
    for frame in seen {
        // Handed to the renderer and cleared each frame, not accumulated.
        assert_eq!(
            frame,
            &[
                (MeshId(0), Vec3::new(1.0, 2.0, 3.0)),
                (MeshId(1), Vec3::new(-1.0, 0.0, 0.0))
            ]
        );
    }
    assert!(app.world().resource::<MeshQueue>().unwrap().is_empty());
    assert!(app.world().resource::<Camera3D>().is_some());
}

#[test]
fn model_instances_queue_every_part_under_their_transform() {
    let mut app = EcsApp::new(EngineConfig::default()).unwrap();
    app.add_3d().unwrap();
    app.add_system(Stage::Render, record).unwrap();
    app.world_mut().insert_resource(Seen::default());
    let part = |mesh, x| ModelPart {
        mesh: MeshId(mesh),
        material: MaterialId(0),
        transform: Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
        bounds: BoundingSphere {
            center: Vec3::ZERO,
            radius: 1.0,
        },
        node: None,
    };
    let model = app
        .world_mut()
        .resource_mut::<Models>()
        .unwrap()
        .add(Model {
            parts: vec![part(4, 1.0), part(5, -1.0)],
        });
    assert_eq!(model, ModelId(0));
    app.world_mut().spawn((
        Transform3D::from_xyz(0.0, 10.0, 0.0),
        ModelInstance { model },
    ));
    // An unknown model draws nothing.
    app.world_mut()
        .spawn((Transform3D::IDENTITY, ModelInstance { model: ModelId(9) }));

    app.update(Duration::from_millis(16));
    let seen = &app.world().resource::<Seen>().unwrap().0;
    assert_eq!(
        seen[0],
        [
            (MeshId(4), Vec3::new(1.0, 10.0, 0.0)),
            (MeshId(5), Vec3::new(-1.0, 10.0, 0.0))
        ]
    );
}

#[derive(Default)]
struct SeenLights(Vec<(Vec<DirectionalLight>, Vec<PointLight>)>);

#[allow(clippy::needless_pass_by_value)]
fn record_lights(queue: Res<LightQueue>, mut seen: ResMut<SeenLights>) {
    seen.0
        .push((queue.directional().to_vec(), queue.point().to_vec()));
}

#[test]
fn light_components_are_queued_in_world_space() {
    let mut app = EcsApp::new(EngineConfig::default()).unwrap();
    app.add_3d().unwrap();
    app.add_system(Stage::Render, record_lights).unwrap();
    app.world_mut().insert_resource(SeenLights::default());
    assert_eq!(
        *app.world().resource::<AmbientLight>().unwrap(),
        AmbientLight::default()
    );

    // A sun pointing down −Z, turned a quarter about Y so it points down −X.
    app.world_mut().spawn((
        Transform3D::IDENTITY.with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)),
        DirectionalLight {
            direction: Vec3::NEG_Z,
            ..DirectionalLight::default()
        },
    ));
    // A lamp offset one unit up from an entity at x = 5, scaled by two.
    app.world_mut().spawn((
        Transform3D::from_xyz(5.0, 0.0, 0.0).with_scale(Vec3::splat(2.0)),
        PointLight {
            position: Vec3::Y,
            ..PointLight::default()
        },
    ));
    // A light without a transform is not placed, so not queued.
    app.world_mut().spawn((PointLight::default(),));

    for _ in 0..2 {
        app.update(Duration::from_millis(16));
    }
    let seen = &app.world().resource::<SeenLights>().unwrap().0;
    assert_eq!(seen.len(), 2);
    for (directional, point) in seen {
        assert_eq!(directional.len(), 1);
        assert!((directional[0].direction - Vec3::NEG_X).length() < 1e-6);
        assert_eq!(point.len(), 1);
        assert!((point[0].position - Vec3::new(5.0, 2.0, 0.0)).length() < 1e-6);
    }
    let queue = app.world().resource::<LightQueue>().unwrap();
    assert!(queue.directional().is_empty() && queue.point().is_empty());
}

#[test]
fn the_engine_registry_knows_the_3d_components() {
    let registry = engine_type_registry();
    for name in [
        "Transform3D",
        "MeshInstance",
        "ModelInstance",
        "DirectionalLight",
        "PointLight",
    ] {
        assert!(registry.get(name).is_some(), "{name}");
    }
}
