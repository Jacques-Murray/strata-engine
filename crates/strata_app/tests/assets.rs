//! `EcsApp::add_assets`, run headless.
#![cfg(feature = "assets")]

use std::time::{Duration, Instant};
use strata_app::EngineConfig;
use strata_app::ecs::EcsApp;
use strata_app::strata_assets::{AssetEvent, AssetEventKind, AssetServer, LoadState, Text};
use strata_app::strata_ecs::{Events, Res, ResMut, Stage, TypeRegistry};

struct Seen(Vec<AssetEvent>);

#[allow(clippy::needless_pass_by_value)]
fn record(events: Res<Events<AssetEvent>>, mut seen: ResMut<Seen>) {
    seen.0.extend(events.this_frame().cloned());
}

#[test]
fn asset_events_reach_the_world() {
    let dir = std::env::temp_dir().join(format!("strata_app_assets_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "hello").unwrap();

    let mut app = EcsApp::new(EngineConfig::default()).unwrap();
    app.add_assets(&dir).unwrap();
    app.world_mut().insert_resource(Seen(Vec::new()));
    app.add_system(Stage::Update, record).unwrap();
    let registry = app.world().resource::<TypeRegistry>().unwrap();
    assert!(registry.get("Transform2D").is_some());
    #[cfg(feature = "physics")]
    assert!(registry.get("RigidBody").is_some());
    drop(registry);

    let handle = {
        let server = app.world().resource::<AssetServer>().unwrap();
        server.load::<Text>("a.txt").unwrap()
    };
    assert_eq!(handle.wait(Duration::from_secs(5)), LoadState::Loaded);

    // Systems see the event in the first frame after the load finished, and only then.
    let start = Instant::now();
    while app.world().resource::<Seen>().unwrap().0.is_empty() {
        assert!(start.elapsed() < Duration::from_secs(5), "no asset event");
        app.update(Duration::from_millis(16));
    }
    for _ in 0..3 {
        app.update(Duration::from_millis(16));
    }
    let seen = app.world().resource::<Seen>().unwrap().0.clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].kind, AssetEventKind::Loaded);
    assert_eq!(seen[0].id, handle.id());

    let _ = std::fs::remove_dir_all(&dir);
}
