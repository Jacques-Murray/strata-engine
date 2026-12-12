//! NFR-5.1: engine CPU time per frame for 10,000 sprites.
//!
//! The budget covers ECS scheduling, batch building and submission. Submission needs a GPU,
//! so this measures the two parts that run on the CPU without one: an `EcsApp` frame that
//! moves and queues 10,000 sprites, and the `SpriteBatcher` sorting them and building their
//! vertices. Results are recorded in `BENCHMARKS.md`.

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use strata_app::EngineConfig;
use strata_app::ecs::{EcsApp, FixedTime, SpriteQueue};
use strata_app::strata_ecs::{Query, Res, ResMut, Stage};
use strata_app::strata_render::{Sprite, SpriteBatcher, TextureId};
use strata_core::Transform2D;
use strata_core::math::Vec2;

const SPRITES: u32 = 10_000;

/// A sprite drawn at the entity's position.
struct Drawn(Sprite);

#[allow(clippy::needless_pass_by_value)]
fn wander(mut sprites: Query<(&mut Transform2D, &Drawn)>, time: Res<FixedTime>) {
    let dt = time.delta_secs();
    sprites.for_each(|(transform, _)| transform.position.x += dt);
}

#[allow(clippy::needless_pass_by_value)]
fn queue_sprites(mut queue: ResMut<SpriteQueue>, mut sprites: Query<(&Transform2D, &Drawn)>) {
    sprites.for_each(|(transform, drawn)| {
        queue.push(Sprite {
            position: transform.position,
            ..drawn.0
        });
    });
}

/// One atlas, one layer, varied depth: the NFR-5.2 case.
#[allow(clippy::cast_precision_loss)] // Small grid coordinates.
fn sprite(i: u32) -> Sprite {
    let mut sprite = Sprite::new(TextureId(0), Vec2::ZERO, Vec2::splat(8.0));
    sprite.z = (i % 16) as f32;
    sprite.rotation = (i % 7) as f32 * 0.1;
    sprite
}

#[allow(clippy::cast_precision_loss)] // Small grid coordinates.
fn app() -> EcsApp {
    let mut app = EcsApp::new(EngineConfig::default()).unwrap();
    app.add_system(Stage::FixedUpdate, wander)
        .unwrap()
        .add_system(Stage::Render, queue_sprites)
        .unwrap();
    for i in 0..SPRITES {
        let (x, y) = ((i % 100) as f32, (i / 100) as f32);
        app.world_mut()
            .spawn((Transform2D::from_xy(x * 8.0, y * 8.0), Drawn(sprite(i))));
    }
    app
}

fn frame(c: &mut Criterion) {
    // A 60 Hz frame: one fixed tick, then Update and Render.
    let mut ecs = app();
    c.bench_function("ecs_frame_10k_sprites", |b| {
        b.iter(|| ecs.update(black_box(Duration::from_micros(16_667))));
    });

    let sprites: Vec<Sprite> = (0..SPRITES).map(sprite).collect();
    let mut batcher = SpriteBatcher::new(SPRITES as usize);
    c.bench_function("batch_10k_sprites", |b| {
        b.iter(|| {
            batcher.begin();
            for sprite in &sprites {
                batcher.draw(*sprite);
            }
            let (vertices, runs) = batcher.prepare();
            black_box((vertices.len(), runs.len()))
        });
    });
}

criterion_group! {
    name = benches;
    config = Criterion::default().measurement_time(Duration::from_secs(5));
    targets = frame
}
criterion_main!(benches);
