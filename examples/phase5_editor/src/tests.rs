use super::*;
use std::time::Duration;
use strata_app::strata_assets::LoadState;

/// The level `assets/scenes/level.ron` holds. Run the tests with `STRATA_BLESS=1` to rewrite
/// the file after changing this.
fn build_level(world: &mut World) {
    let solid = |world: &mut World, name: &str, position: Vec2, size: Vec2| {
        world.spawn((
            Name(name.into()),
            Transform2D::from_position(position),
            Sprite::new(TextureId(0), Vec2::ZERO, size),
            RigidBody::fixed(),
            Collider::rectangle(size).with_friction(0.6),
        ));
    };
    let half = ARENA * 0.5;
    solid(
        world,
        "Ground",
        Vec2::new(0.0, -half.y + 30.0),
        Vec2::new(ARENA.x, 60.0),
    );
    solid(
        world,
        "Left wall",
        Vec2::new(-half.x + 20.0, 0.0),
        Vec2::new(40.0, ARENA.y),
    );
    solid(
        world,
        "Right wall",
        Vec2::new(half.x - 20.0, 0.0),
        Vec2::new(40.0, ARENA.y),
    );
    solid(
        world,
        "Platform",
        Vec2::new(220.0, -110.0),
        Vec2::new(320.0, 28.0),
    );

    world.spawn((
        Name("Player".into()),
        Player,
        Transform2D::from_xy(-420.0, -270.0),
        Sprite::new(TextureId(2), Vec2::ZERO, Vec2::splat(40.0)),
        RigidBody::dynamic(1.0),
        Collider::rectangle(Vec2::splat(40.0)).with_friction(0.0),
    ));
    for i in 0..4_u8 {
        world.spawn((
            Name(format!("Crate {}", i + 1)),
            Transform2D::from_xy(120.0 + f32::from(i % 2) * 6.0, -270.0 + f32::from(i) * 40.0),
            Sprite::new(CRATE_TEXTURE, Vec2::ZERO, Vec2::splat(CRATE_SIZE)),
            RigidBody::dynamic(0.5),
            Collider::rectangle(Vec2::splat(CRATE_SIZE)).with_friction(0.5),
        ));
    }
    world.spawn((
        Name("Orb".into()),
        Spinner { speed: 1.5 },
        Transform2D::from_xy(-160.0, 120.0),
        Sprite::new(TextureId(3), Vec2::ZERO, Vec2::splat(72.0)),
    ));
}

fn level_path() -> std::path::PathBuf {
    assets_root().join(LEVEL)
}

#[test]
fn shipped_level_matches_build_level() {
    let mut world = World::new();
    build_level(&mut world);
    let text = Scene::from_world(&world, &type_registry())
        .to_ron()
        .expect("finite values");
    if std::env::var_os("STRATA_BLESS").is_some() {
        std::fs::write(level_path(), &text).expect("write the level");
    }
    let shipped = std::fs::read_to_string(level_path()).expect("level.ron exists");
    assert_eq!(
        shipped.replace("\r\n", "\n"),
        text,
        "level.ron is out of date; run the tests with STRATA_BLESS=1"
    );
}

/// The acceptance check for Phase 5 (SRS §5): the scene round-trips through `.ron` with every
/// registered component intact.
#[test]
fn level_round_trips_through_ron() {
    let registry = type_registry();
    let text = std::fs::read_to_string(level_path()).expect("level.ron exists");
    let scene = Scene::from_ron(&text).expect("valid scene");

    let mut world = World::new();
    let spawned = scene.spawn_into(&mut world, &registry).expect("spawns");
    assert_eq!(spawned.len(), 10);

    let saved = Scene::from_world(&world, &registry);
    assert_eq!(saved, scene);
    let reparsed = Scene::from_ron(&saved.to_ron().expect("finite")).expect("parses");
    assert_eq!(reparsed, scene);

    let mut again = World::new();
    reparsed.spawn_into(&mut again, &registry).expect("spawns");
    let names = |world: &World| {
        let mut names: Vec<String> = world
            .iter_entities()
            .filter_map(|e| world.get::<Name>(e).map(|n| n.0.clone()))
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(&again), names(&world));
    let players = |world: &World| {
        world
            .iter_entities()
            .filter(|&e| world.has::<Player>(e))
            .count()
    };
    assert_eq!(players(&again), 1);
}

#[test]
fn app_spawns_the_level_and_simulates_it() {
    let mut app = build_app().expect("app builds");
    let handle = app
        .world()
        .resource::<Level>()
        .map(|l| l.handle.clone())
        .expect("level resource");
    assert_eq!(handle.wait(Duration::from_secs(10)), LoadState::Loaded);

    for _ in 0..30 {
        app.update(Duration::from_millis(16));
    }
    let world = app.world();
    let level = world.resource::<Level>().expect("level resource");
    assert_eq!(level.entities.len(), 10);
    assert_eq!(level.version, handle.version());

    // The crates have settled on the ground under gravity rather than staying put.
    let crate_heights: Vec<f32> = level
        .entities
        .iter()
        .filter(|&&e| {
            world
                .get::<Name>(e)
                .is_some_and(|n| n.0.starts_with("Crate"))
        })
        .filter_map(|&e| world.get::<Transform2D>(e).map(|t| t.position.y))
        .collect();
    assert_eq!(crate_heights.len(), 4);
    let ground_top = -ARENA.y * 0.5 + 60.0;
    assert!(
        crate_heights
            .iter()
            .all(|&y| y >= ground_top + CRATE_SIZE * 0.5 - 2.0),
        "crates fell through the ground: {crate_heights:?}"
    );
}

#[test]
fn replacing_the_level_clears_everything_a_scene_saves() {
    let mut app = build_app().expect("app builds");
    let handle = app
        .world()
        .resource::<Level>()
        .map(|l| l.handle.clone())
        .expect("level resource");
    assert_eq!(handle.wait(Duration::from_secs(10)), LoadState::Loaded);
    app.update(Duration::from_millis(16));

    // A crate dropped at runtime, plus an entity with no registered component.
    let world = app.world_mut();
    world.spawn((
        Name("Dropped crate".into()),
        Transform2D::from_xy(0.0, 200.0),
    ));
    let unregistered = world.spawn((7_u32,));
    let scene = handle.get().expect("loaded");
    replace_level(world, &scene, handle.version(), LEVEL);

    let named = world
        .iter_entities()
        .filter(|&e| world.has::<Name>(e))
        .count();
    assert_eq!(named, 10, "only the level's entities remain");
    assert!(world.is_alive(unregistered), "scenes never touch it");

    // A scene that cannot be spawned leaves the level alone.
    let broken =
        Scene::from_ron(r#"(entities: [(id: 0, components: {"Nope": ()})])"#).expect("parses");
    replace_level(world, &broken, 99, "broken.ron");
    let named = world
        .iter_entities()
        .filter(|&e| world.has::<Name>(e))
        .count();
    assert_eq!(named, 10);
}
