use crate::*;
use std::path::Path;
use std::time::{Duration, Instant};
use strata_core::Transform2D;
use strata_core::math::Vec2;
use strata_ecs::{Entity, Reflect, TypeRegistry, Value, World};

const WAIT: Duration = Duration::from_secs(5);

fn write(dir: &Path, name: &str, contents: impl AsRef<[u8]>) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// Polls until `done` holds, failing the test after [`WAIT`].
fn wait_until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < WAIT, "timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn text(handle: &Handle<Text>) -> String {
    handle.get().unwrap().0.clone()
}

#[test]
fn loads_in_the_background_and_deduplicates() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "a/hello.txt", "hi");
    let server = AssetServer::with_workers(dir.path(), 2);

    let first = server.load::<Text>("a/hello.txt").unwrap();
    assert_eq!(first.wait(WAIT), LoadState::Loaded);
    assert_eq!(text(&first), "hi");
    assert_eq!(first.version(), 1);
    assert_eq!(first.path(), Path::new("a/hello.txt"));

    // Same path (spelled differently) and type: same asset.
    let second = server.load::<Text>("./a/hello.txt").unwrap();
    assert_eq!(first, second);
    assert_eq!(first.strong_count(), 2);
    // Same path, other type: a separate asset.
    let bytes = server.load::<Bytes>("a/hello.txt").unwrap();
    assert_eq!(bytes.wait(WAIT), LoadState::Loaded);
    assert_eq!(bytes.get().unwrap().0, b"hi");
    assert_ne!(bytes.id(), first.id());
    assert_eq!(server.asset_count(), 2);

    assert_eq!(
        server
            .poll_events()
            .iter()
            .map(|e| &e.kind)
            .collect::<Vec<_>>(),
        [&AssetEventKind::Loaded, &AssetEventKind::Loaded]
    );
    assert_eq!(server.poll_events(), []);

    // Dropping every handle frees the asset; loading again starts over.
    let id = first.id();
    drop((first, second, bytes));
    assert_eq!(server.asset_count(), 0);
    let again = server.load::<Text>("a/hello.txt").unwrap();
    assert_ne!(again.id(), id);
    assert_eq!(again.wait(WAIT), LoadState::Loaded);
}

#[test]
fn failures_are_reported_on_the_handle_and_as_events() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "bad.txt", [0xff, 0xfe]);
    let server = AssetServer::with_workers(dir.path(), 1);

    let missing = server.load::<Text>("missing.txt").unwrap();
    assert!(matches!(missing.wait(WAIT), LoadState::Failed(_)));
    assert!(missing.get().is_none());

    let bad = server.load::<Text>("bad.txt").unwrap();
    let LoadState::Failed(message) = bad.wait(WAIT) else {
        panic!("expected failure");
    };
    assert!(message.contains("UTF-8"), "{message}");

    let events = server.poll_events();
    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .all(|e| matches!(e.kind, AssetEventKind::Failed(_)))
    );

    assert!(matches!(
        server.load::<Text>("../escape.txt"),
        Err(AssetError::InvalidPath(_))
    ));
    assert!(matches!(
        server.load::<u32>("x"),
        Err(AssetError::NoLoader { .. })
    ));
}

#[test]
fn custom_loaders_and_panics() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "n.num", "42");
    write(dir.path(), "boom.num", "x");
    let server = AssetServer::with_workers(dir.path(), 1);
    server.register_loader(|bytes: &[u8], path: &Path| {
        let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
        assert!(text != "x", "loader bug in {}", path.display());
        text.trim().parse::<u32>().map_err(|e| e.to_string())
    });

    let n = server.load::<u32>("n.num").unwrap();
    assert_eq!(n.wait(WAIT), LoadState::Loaded);
    assert_eq!(*n.get().unwrap(), 42);

    // A panicking loader fails the asset but leaves the worker running.
    let boom = server.load::<u32>("boom.num").unwrap();
    assert_eq!(
        boom.wait(WAIT),
        LoadState::Failed("the asset loader panicked".to_owned())
    );
    write(dir.path(), "m.num", "7");
    let m = server.load::<u32>("m.num").unwrap();
    assert_eq!(m.wait(WAIT), LoadState::Loaded);
}

#[test]
fn manual_reload_updates_handles_and_keeps_the_old_value_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "shader.wgsl", "v1");
    let server = AssetServer::with_workers(dir.path(), 1);
    let handle = server.load::<Text>("shader.wgsl").unwrap();
    assert_eq!(handle.wait(WAIT), LoadState::Loaded);
    let _ = server.poll_events();

    write(dir.path(), "shader.wgsl", "v2");
    assert_eq!(server.reload("shader.wgsl").unwrap(), 1);
    wait_until(|| handle.version() == 2);
    assert_eq!(text(&handle), "v2");
    assert_eq!(handle.state(), LoadState::Loaded);
    let events = server.poll_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, AssetEventKind::Modified);
    assert_eq!(events[0].id, handle.id());

    // A broken edit: the state says so, but the last good value stays available.
    write(dir.path(), "shader.wgsl", [0xff]);
    assert_eq!(server.reload("shader.wgsl").unwrap(), 1);
    wait_until(|| matches!(handle.state(), LoadState::Failed(_)));
    assert_eq!(text(&handle), "v2");
    assert_eq!(handle.version(), 2);

    // Nothing loaded from this path: nothing to reload.
    assert_eq!(server.reload("other.txt").unwrap(), 0);
    drop(handle);
    assert_eq!(server.reload("shader.wgsl").unwrap(), 0);
}

#[test]
fn images_decode_to_rgba8() {
    let dir = tempfile::tempdir().unwrap();
    let mut png = image::RgbaImage::new(2, 1);
    png.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
    png.put_pixel(1, 0, image::Rgba([0, 0, 255, 128]));
    png.save(dir.path().join("pixels.png")).unwrap();
    write(dir.path(), "not.png", "nope");

    let server = AssetServer::with_workers(dir.path(), 1);
    let image = server.load::<Image>("pixels.png").unwrap();
    assert_eq!(image.wait(WAIT), LoadState::Loaded);
    let image = image.get().unwrap();
    assert_eq!((image.width, image.height), (2, 1));
    assert_eq!(image.pixels, [255, 0, 0, 255, 0, 0, 255, 128]);

    let broken = server.load::<Image>("not.png").unwrap();
    assert!(matches!(broken.wait(WAIT), LoadState::Failed(_)));
}

#[cfg(all(feature = "hot-reload", debug_assertions, target_os = "linux"))]
#[test]
fn watcher_reloads_changed_files() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "live/config.txt", "one");
    let server = AssetServer::with_workers(dir.path(), 1);
    let handle = server.load::<Text>("live/config.txt").unwrap();
    assert_eq!(handle.wait(WAIT), LoadState::Loaded);
    assert!(server.watch_for_changes().unwrap());
    assert!(server.watch_for_changes().unwrap(), "idempotent");

    write(dir.path(), "live/config.txt", "two");
    wait_until(|| handle.get().is_some_and(|t| t.0 == "two"));
    assert!(
        server
            .poll_events()
            .iter()
            .any(|e| e.kind == AssetEventKind::Modified)
    );
}

#[cfg(all(feature = "hot-reload", debug_assertions))]
#[test]
fn polling_watcher_reloads_changed_files() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "live/shader.wgsl", "one");
    let server = AssetServer::with_workers(dir.path(), 1);
    let handle = server.load::<Text>("live/shader.wgsl").unwrap();
    assert_eq!(handle.wait(WAIT), LoadState::Loaded);
    assert!(server.poll_for_changes(Duration::from_millis(20)).unwrap());
    // Let the first scan record the current modification time.
    std::thread::sleep(Duration::from_millis(100));

    write(dir.path(), "live/shader.wgsl", "two");
    // Modification times are compared in whole seconds; a later second marks the edit.
    std::fs::File::options()
        .write(true)
        .open(dir.path().join("live/shader.wgsl"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(2))
        .unwrap();
    wait_until(|| handle.get().is_some_and(|t| t.0 == "two"));
    assert_eq!(handle.version(), 2);
}

// ------------------------------------------------------------------ scenes

#[derive(Debug, Clone, PartialEq, Reflect)]
struct Name(String);

#[derive(Debug, Clone, PartialEq, Reflect)]
struct Follow {
    target: Entity,
    backup: Option<Entity>,
    distance: f32,
}

#[derive(Debug, Clone, PartialEq, Reflect)]
enum Team {
    Red,
    Blue { captain: bool },
}

/// Not registered: not saved.
struct Scratch;

fn registry() -> TypeRegistry {
    let mut registry = TypeRegistry::with_core_types();
    registry
        .register::<Name>("Name")
        .unwrap()
        .register::<Follow>("Follow")
        .unwrap()
        .register::<Team>("Team")
        .unwrap();
    registry
}

fn sample_world() -> (World, [Entity; 3]) {
    let mut world = World::new();
    let leader = world.spawn((
        Name("leader".into()),
        Transform2D::from_xy(10.0, 20.0).with_rotation(0.5),
        Team::Blue { captain: true },
    ));
    let gone = world.spawn((Name("gone".into()),));
    let _scratch_only = world.spawn((Scratch,));
    let follower = world.spawn((
        Name("follower".into()),
        Transform2D::from_position(Vec2::new(-3.0, 0.25)).with_scale(Vec2::splat(2.0)),
        Team::Red,
        Follow {
            target: leader,
            backup: Some(gone),
            distance: 1.5,
        },
    ));
    (world, [leader, gone, follower])
}

#[test]
fn scenes_round_trip_through_ron_with_remapped_references() {
    let registry = registry();
    let (mut world, [_, gone, _]) = sample_world();
    // `gone` is despawned: the follower's backup reference now dangles.
    world.despawn(gone);
    let scene = Scene::from_world(&world, &registry);
    assert_eq!(
        scene.entities.len(),
        2,
        "unregistered-only entities are skipped"
    );
    assert_eq!(
        scene.entities[1].components["Follow"].get("backup"),
        Some(&Value::Option(Some(Box::new(Value::Entity(
            Entity::PLACEHOLDER
        )))))
    );

    let text = scene.to_ron().unwrap();
    assert!(text.contains("\"$entity\": 0"), "{text}");
    assert!(text.contains("\"$entity\": -1"), "{text}");
    assert!(
        !text.contains('\r'),
        "scene files use \\n line endings on every platform"
    );
    let parsed = Scene::from_ron(&text).unwrap();
    assert_eq!(parsed, scene);
    assert_eq!(parsed.to_ron().unwrap(), text, "saving is deterministic");

    // Load into a world whose entity slots are already partly used.
    let mut target = World::new();
    for _ in 0..5 {
        target.spawn(());
    }
    let spawned = scene.spawn_into(&mut target, &registry).unwrap();
    assert_eq!(spawned.len(), 2);
    let [leader, follower] = [spawned[0], spawned[1]];
    assert_eq!(*target.get::<Name>(leader).unwrap(), Name("leader".into()));
    assert_eq!(
        *target.get::<Transform2D>(leader).unwrap(),
        Transform2D::from_xy(10.0, 20.0).with_rotation(0.5)
    );
    assert_eq!(
        *target.get::<Team>(leader).unwrap(),
        Team::Blue { captain: true }
    );
    let follow = target.get::<Follow>(follower).unwrap().clone();
    assert_eq!(follow.target, leader);
    assert_eq!(follow.backup, Some(Entity::PLACEHOLDER));
    assert!((follow.distance - 1.5).abs() < f32::EPSILON);

    // Saving the loaded world gives the same scene back.
    assert_eq!(Scene::from_world(&target, &registry), scene);
}

#[test]
fn hand_written_scenes_parse() {
    let text = r#"(
        entities: [
            (id: 7, components: {
                "Name": "a",
                "Transform2D": {"position": [1, 2], "rotation": 0, "scale": [1.0, 1.0]},
                "Team": "Red",
            }),
            (id: 3, components: {
                "Follow": {"target": {"$entity": 7}, "backup": None, "distance": 2},
                "Team": {"Blue": {"captain": false}},
            }),
            (id: 4),
        ],
    )"#;
    let scene = Scene::from_ron(text).unwrap();
    let mut world = World::new();
    let spawned = scene.spawn_into(&mut world, &registry()).unwrap();
    assert_eq!(spawned.len(), 3);
    assert_eq!(world.get::<Follow>(spawned[1]).unwrap().target, spawned[0]);
    assert_eq!(
        world.get::<Transform2D>(spawned[0]).unwrap().position,
        Vec2::new(1.0, 2.0)
    );
    assert!(world.is_alive(spawned[2]));
}

#[test]
fn scene_errors_leave_the_world_untouched() {
    let registry = registry();
    let mut world = World::new();
    world.spawn(());
    let check = |text: &str, world: &mut World| -> SceneError {
        let err = Scene::from_ron(text)
            .and_then(|scene| scene.spawn_into(world, &registry))
            .unwrap_err();
        assert_eq!(world.entity_count(), 1);
        err
    };

    let err = check(
        r#"(entities: [(id: 0, components: {"Name": "ok"}), (id: 1, components: {"Team": "Green"})])"#,
        &mut world,
    );
    assert_eq!(err.to_string(), "entity 1: Team: unknown variant `Green`");

    let err = check(
        r#"(entities: [(id: 0, components: {"Health": 3})])"#,
        &mut world,
    );
    assert_eq!(
        err,
        SceneError::UnknownComponent {
            id: 0,
            name: "Health".into()
        }
    );

    let err = check("(entities: [(id: 0), (id: 0)])", &mut world);
    assert_eq!(err, SceneError::DuplicateId(0));

    let err = check("(entities: [(id: 0, extra: 1)])", &mut world);
    assert!(matches!(err, SceneError::Format(_)));
    let err = check(
        r#"(entities: [(id: 0, components: {"Follow": {"target": {"$entity": "x"}}})])"#,
        &mut world,
    );
    assert!(matches!(err, SceneError::Format(_)), "{err}");

    let mut scene = Scene::default();
    scene.entities.push(SceneEntity {
        id: 0,
        components: [("Name".to_owned(), Value::Float(f64::NAN))].into(),
    });
    assert!(matches!(scene.to_ron(), Err(SceneError::Format(_))));
}

#[test]
fn scenes_load_through_the_asset_server() {
    let registry = registry();
    let (world, _) = sample_world();
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "levels/one.scene.ron",
        Scene::from_world(&world, &registry).to_ron().unwrap(),
    );
    let server = AssetServer::with_workers(dir.path(), 1);
    let handle = server.load::<Scene>("levels/one.scene.ron").unwrap();
    assert_eq!(handle.wait(WAIT), LoadState::Loaded);
    let mut loaded = World::new();
    let spawned = handle
        .get()
        .unwrap()
        .spawn_into(&mut loaded, &registry)
        .unwrap();
    assert_eq!(spawned.len(), 3);
}
