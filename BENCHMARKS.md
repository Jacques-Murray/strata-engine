# Benchmarks

Measurements for the performance requirements in [docs/SRS.md §5.1](docs/SRS.md#51-performance-requirements). Re-run them after changes to the ECS, the sprite batcher or the frame loop, and update this file.

```sh
cargo bench -p strata_app --features ecs --bench frame
```

## NFR-5.1: frame budget for 10,000 sprites

The budget is under **2.0 ms** of engine CPU time per frame (ECS scheduling, batch building and submission) for 10,000 active sprites. The benchmark ([`crates/strata_app/benches/frame.rs`](crates/strata_app/benches/frame.rs)) measures the two parts that run without a GPU:

- `ecs_frame_10k_sprites`: one `EcsApp::update` of a 60 Hz frame (one fixed tick, then `Update` and `Render`). A `FixedUpdate` system moves 10,000 entities, and a `Render` system queues them as sprites.
- `batch_10k_sprites`: `SpriteBatcher` takes the 10,000 sprites (one atlas, one layer, varied depth and rotation), sorts them (FR-2.5) and builds their vertices and draw runs.

Submission (writing the vertex buffer and recording one `draw_indexed` per run) needs a GPU and isn't measured. It's a single buffer write and, for one atlas, one draw call (NFR-5.2).

| Date | Commit | Machine | `ecs_frame_10k_sprites` | `batch_10k_sprites` | Total | Budget |
| :--- | :--- | :--- | ---: | ---: | ---: | :---: |
| 2026-12-12 | `v1-hardening` | AMD Ryzen 7 6800H (16 threads), 23 GB, WSL2 (Linux 6.18) dev container, Rust 1.100, release | 131 µs | 753 µs | **0.88 ms** | ✅ < 2.0 ms |

Times are criterion's median estimates. The reference machine is the dev container on the machine above; numbers on other machines are for comparison only.

## NFR-5.3: no allocations in steady-state frames

Checked by tests rather than measured. [`allocation-counter`](https://crates.io/crates/allocation-counter) is the global allocator in their test binaries:

- [`crates/strata_app/tests/allocations.rs`](crates/strata_app/tests/allocations.rs) runs a headless `EcsApp` for 120 frames after a 600-frame warm-up and expects zero allocations. The app has 10,000 queued sprites, 200 physics bodies settling on a floor, 500 meshes, a model drawn 10 times and 11 lights, with uneven frame times (0 to 2 fixed ticks a frame).
- `steady_cpu_frame_work_does_not_allocate` in [`crates/strata_render/src/renderer3d.rs`](crates/strata_render/src/renderer3d.rs) covers the sprite batcher and the 3D pass's CPU work (frustum culling, sorting, point-light selection).

GPU-side work (buffer writes, command encoding inside `wgpu`) and the editor overlay (exempt by NFR-5.3) aren't covered.
