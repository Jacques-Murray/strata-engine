//! `EcsApp::add_3d`, run headless.
#![cfg(feature = "ecs")]

use std::time::Duration;
use strata_app::EngineConfig;
use strata_app::ecs::{EcsApp, MeshQueue, engine_type_registry};
use strata_app::strata_ecs::{Res, ResMut, Stage};
use strata_app::strata_render::{Camera3D, MaterialId, MeshId, MeshInstance};
use strata_core::Transform3D;
use strata_core::math::Vec3;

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
fn the_engine_registry_knows_the_3d_components() {
    let registry = engine_type_registry();
    assert!(registry.get("Transform3D").is_some());
    assert!(registry.get("MeshInstance").is_some());
}
