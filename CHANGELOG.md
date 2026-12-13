# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html). Before `1.0.0`, minor versions may contain breaking changes.

## [Unreleased]

### Added

- **v1 hardening: performance and quality requirements verified**
  - `BENCHMARKS.md` and a `criterion` benchmark (`cargo bench -p strata_app --features ecs --bench frame`) for NFR-5.1. An ECS frame plus batching of 10,000 sprites takes about 0.88 ms on the reference machine, under the 2.0 ms budget.
  - A `coverage` CI job for NFR-5.6: `cargo llvm-cov` must report at least 80 % line coverage for each headless crate (`strata_core`, `strata_ecs`, `strata_input`, `strata_physics`, `strata_assets`). New `strata_core` tests cover `Clock`, `TimestepError`'s message and the default `GameLogic` hooks (63 % → 98 % of `lib.rs`).
  - A `dependency-graph` CI job for NFR-5.9: `scripts/check_dependency_graph.py` compares every direct dependency of every workspace crate with SRS §2.2.1, which now lists them all and marks optional ones with `?`.
  - GPU device-loss recovery (FR-1.5, NFR-5.4). When the device is lost, the next frame is skipped while `RenderContext` requests a new device and recreates every texture, mesh, material and shader under the same ids. It keeps a CPU copy of each texture's pixels and each mesh's data to do so. `RenderContext::device_generation` and the new `OverlayTarget::device_generation` count recreations; the editor overlay uses it to rebuild its pipeline and upload egui's textures again from its own copies.
  - GPU tests for NFR-5.4 and NFR-5.5 that render offscreen and read the pixels back: a lost device is recreated and draws the same frame; textures changed while it was lost and replaced shaders survive; broken shaders report their line and column through `log::error!` and leave the previous pipeline drawing. The FR-1.5 handling of each surface result is unit-tested.
  - CI installs Mesa's lavapipe on Linux, so the GPU tests run there instead of being skipped.
  - A `miri` CI job for NFR-5.8: `cargo miri test -p strata_ecs` on nightly.
  - Allocation-counting tests for NFR-5.3. A warmed-up headless `EcsApp` frame allocates nothing, with 10,000 sprites, physics, meshes, models and lights; nor does the CPU side of the sprite batcher and the 3D pass. `allocation-counter` provides the counting allocator, so no `unsafe` is needed.
- **Phase 6, part 2: glTF models, PBR materials and lights** (`strata_render` 3D)
  - Metallic-roughness PBR mesh shader (FR-6.4): GGX, height-correlated Smith visibility and Schlick Fresnel over Lambertian diffuse; a sky/ground ambient term with an analytic environment BRDF; Khronos PBR Neutral tone mapping. It replaces the temporary key-light shader.
  - `Material` gains `metallic`, `roughness`, `normal_scale`, `occlusion_strength` and `emissive`, with `metallic_roughness_texture`, `normal_texture`, `occlusion_texture` and `emissive_texture`, and `with_metallic_roughness`, `with_normal_map` and `with_emissive`. A material warns when a texture is in the wrong colour space.
  - Lights: `DirectionalLight`, `PointLight` (inverse-square falloff, windowed to a `range`), `AmbientLight` and `Lights`; up to `MAX_DIRECTIONAL_LIGHTS` (4) and `MAX_POINT_LIGHTS` (32, the nearest to the camera) per frame. `Scene3D` has a `lights` field.
  - Linear textures for normal and data maps: `ColorSpace`, `Texture2D::from_rgba8_in` and `RenderContext::create_linear_texture_rgba8`. `update_texture_rgba8` keeps a texture's colour space.
  - glTF 2.0 loading behind the `gltf` feature (FR-6.3): `GltfModel::load` and `from_slice` read `.gltf` (external or data-URI buffers and images) and `.glb` into images, materials, meshes and the node hierarchy, and `world_transforms` places the nodes. Strips and fans become lists; missing normals are computed flat; missing tangents are generated for normal-mapped primitives. `RenderContext::create_model` uploads one as a `Model` of `ModelPart`s, drawn with `Model::draws`.
  - `ModelId` and the `ModelInstance` component (`Reflect`, registered as `"ModelInstance"`); `DirectionalLight` and `PointLight` are reflected and registered too.
  - `strata_app`: the `gltf` feature and `Renderer2D::create_model`; `Renderer2D::create_linear_texture_rgba8` and `lights_mut` (a sun until changed). `EcsApp::add_3d` also inserts `AmbientLight`, `Models` and `LightQueue`, and queues every `ModelInstance` (`queue_model_instances`) and every light component placed by its `Transform3D` (`queue_lights`).
  - `phase6_3d_scene` draws a generated glTF model (`assets/models/beacon.glb`, rewritten with `--write-model`; a test checks it matches the generator), rows of metal and dielectric spheres from smooth to rough, a sun, lamp lights, and three coloured point lights circling the centre (<kbd>Space</kbd> pauses them).
  - Tests validate the mesh shader with `naga` and check its uniform layouts, and render offscreen on a GPU when one is available (lavapipe will do) to check lighting, mirrored culling and normal-map handedness.
- **Phase 6, part 1: 3D camera, depth, meshes and culling** (`strata_render` 3D)
  - `strata_core::Transform3D` (translation, rotation quaternion, scale) with `matrix`, `looking_at`, `from_matrix` and `mul_transform`. It implements `Reflect` and is registered by `TypeRegistry::with_core_types`; `Quat` implements `Reflect` as `[x, y, z, w]`.
  - `Camera3D`: right-handed perspective projection with `0..1` depth (FR-6.1), `look_at`, `screen_ray`, `world_to_screen` and `frustum`. `OrbitController` (rotate, zoom, pan that keeps the point under the cursor) and `FlyController` (look, move along the view) take plain input deltas.
  - `MeshData`: positions, normals, uvs, tangents and `u32` indices, with validation, bounding spheres, smooth normals, `MikkTSpace` tangents (glTF handedness) and `cuboid`, `uv_sphere` and `plane` primitives.
  - A 3D pass before the sprites: a `Depth32Float` buffer recreated on resize, `CompareFunction::Less` with depth writes (FR-6.2), back-face culling of counter-clockwise faces, bounding-sphere frustum culling on the CPU (FR-6.5), and draws sorted by material and mesh into instanced calls. Per-frame buffers keep their capacity.
  - `RenderContext::render_scene`, `create_mesh`, `update_mesh`, `create_material`, `update_material`, `reload_mesh_shader` and `last_stats` (draw calls, meshes drawn and culled); `Material` (base colour and texture, sampled with repeat addressing), `MeshDraw`, `Scene3D`, `MESH_SHADER`. A temporary lighting model (one key light and a sky/ground ambient) stands in until PBR and lights arrive.
  - `MeshInstance` component (`Reflect`, registered as `"MeshInstance"`), and `EcsApp::add_3d`, which inserts a `Camera3D` resource and a `MeshQueue` and queues every entity with a `Transform3D` and a `MeshInstance`. `Renderer2D` gains `set_camera3d`, `camera3d_mut`, `create_mesh`, `update_mesh`, `create_material`, `update_material`, `draw_mesh` and `last_stats`.
  - The editor's Diagnostics panel shows how many meshes were drawn and culled.
  - `phase6_3d_scene` example (Rust 1.95, for the editor): a textured ground, a spinning crate and a field of about 570 instanced props, with orbit and fly cameras.
- **Phase 5, part 2: editor overlay and GPU hot reload** (`strata_editor`)
  - `strata_editor` (Rust 1.95): an `F12` `egui` overlay drawn by its own `wgpu` 31 renderer in a render pass after the scene. Hierarchy (entities by `Name`, with spawn, duplicate and despawn), Inspector (every registered component edited live through its `Value`), and Diagnostics (FPS, frame time with a 240-frame graph, draw calls, entity count).
  - `strata_app` `editor` feature: `EcsApp::add_editor` and `EcsApp::set_editor_open`. While the overlay has keyboard or mouse focus, input does not reach `InputState`, except releases of held keys and buttons.
  - `strata_render`: `FrameOverlay` and `render_frame_with_overlay`; `reload_sprite_shader` (the previous pipeline stays on error) and `update_texture_rgba8`; `device`, `queue` and `surface_format` accessors; `SPRITE_SHADER`; `wgpu` re-export.
  - `strata_render` `assets` feature: `RenderContext::load_texture` and `load_sprite_shader` (also on `Renderer2D`) load through the asset server and re-upload on every reload.
  - `strata_render` `ecs` feature: `Sprite`, `UvRect` and `TextureId` implement `Reflect`; `register_types` adds `"Sprite"`. `engine_type_registry` now includes it and is available with the `ecs` feature.
  - `AssetServer::poll_for_changes` for file systems that do not report changes.
  - `phase5_editor` example: a level loaded from `assets/scenes/level.ron` and respawned when the file changes, hot-reloaded textures and sprite shader, F5/F9 to save and load a scene, and the editor. Its tests check the level file round-trips through `.ron` and that the app spawns and simulates it headlessly.
- **Phase 5, part 1: assets, reflection and scenes** (`strata_assets`, `strata_ecs_macros`)
  - `strata_ecs`: `Reflect` trait and dynamic `Value` tree, with implementations for primitives, `String`, `Option`, `Vec`, arrays, `Entity`, `glam` vectors and `Transform2D`. Conversion errors name the failing field path.
  - `#[derive(Reflect)]` (new `strata_ecs_macros` crate) for structs, tuple structs, newtypes, unit structs and enums, with `#[reflect(skip)]`.
  - `TypeRegistry`: components by stable name, with type-erased get, insert, has and remove; `World::iter_entities` and `Entity::PLACEHOLDER`.
  - `strata_physics::register_types` registers `RigidBody` and `Collider`.
  - `strata_assets`: `AssetServer` with worker threads, type-directed loaders and `Handle<T>`s deduplicated by type and path and freed with their last handle. Built-in `Text`, `Bytes`, `Image` (RGBA8) and `Scene` assets. Manual `reload`, a `notify` file watcher in debug builds (`hot-reload` feature), and `AssetEvent`s. A failed reload keeps the last good value.
  - `Scene`: saves registered components as `.ron` and spawns them back with entity references remapped; spawning is all-or-nothing.
  - `strata_app` `assets` feature: `EcsApp::add_assets` inserts the `AssetServer` and a `TypeRegistry`, watches for changes and forwards `AssetEvent`s into the world each frame.
- **Phase 4: 2D physics and positional audio** (`strata_physics`, `strata_audio`)
  - `strata_physics`: `RigidBody` (dynamic, kinematic, static; mass, velocity, acceleration, gravity scale, linear damping) integrated with semi-implicit Euler, and `Collider` (boxes and circles; restitution, friction, layers and masks, sensors).
  - Sweep-and-prune broad phase with pairs sorted by `(Entity, Entity)`; narrow-phase contacts; sequential impulses with accumulated clamping, friction and a restitution pass; speculative contacts so fast bodies stop at surfaces.
  - `CollisionEvent`s (`Started`, `Persisting`, `Ended`) with normal, point, depth and impulse; `PhysicsWorld::raycast` returning the closest `RayHit`.
  - `strata_audio`: `AudioEngine` over `kira` with concurrent sound effects, looping background music with crossfades, and volume, pitch and panning control. It loads WAV and Ogg Vorbis, or raw samples.
  - `AudioListener` and `AudioEmitter` components with `spatialize` (distance attenuation and stereo panning for 2D and 3D positions), plus a null backend used automatically when no output device exists.
  - `strata_ecs::Events<T>`: event buffers with per-tick and per-frame windows, maintained by the runner (`World::add_event`).
  - `strata_core::Transform2D`, shared by physics, audio and games.
  - `strata_app` features `physics` (`EcsApp::add_physics`) and `audio` (`EcsApp::add_audio`), and `EcsApp::update` for running frames without a window.
  - `phase4_physics_audio` example: a platformer arena with raining props, impact sounds panned around the player, a humming positional emitter and music. Its test replays recorded input at 30, 60 and 144 FPS and checks the physics state is bit-identical after 900 ticks.
- **Phase 3: Entity Component System and input** (`strata_ecs`, `strata_input`)
  - `strata_ecs`: generational `Entity` handles, `SparseSet<T>` component columns keyed by `TypeId`, resources, and deferred `Commands`. It has no dependencies and no `unsafe`: columns sit behind `RefCell`.
  - Typed queries (`Query<(Entity, &A, &mut B)>`) with `for_each`, `get`, `count` and a read-only `iter`. The smallest column drives iteration.
  - Function systems taking up to 8 parameters (`Query`, `Res`, `ResMut`, `Commands`). Aliasing parameters are rejected with an error when the system is registered.
  - `Schedule` with deterministic stages (`Startup`, `First`, `FixedUpdate`, `Update`, `Render`, `Last`). Commands are applied after each system, and a failing system is reported without stopping the others.
  - `strata_input`: `InputState` for keyboard, mouse (cursor, scroll) and gamepads (buttons, axes with a radial dead zone). `JustPressed`/`JustReleased` are seen exactly once by fixed-tick code (FR-3.4).
  - `ActionMap`: named button actions and axes bound to keys, mouse buttons, gamepad buttons and sticks.
  - `strata_app` `ecs` feature: `EcsApp` runs the schedule, translates `winit` events and `gilrs` gamepad events (hot-plug included) into `InputState`, and provides the `FrameTime`, `FixedTime`, `SpriteQueue`, `ClearColor` and `AppExit` resources.
  - `Camera2D::viewport_size` and `Camera2D::screen_to_world`.
  - `phase3_ecs_input` example: keyboard and per-gamepad ships, mouse-click bursts, scroll zoom, all written as systems.
- **Phase 2: 2D rendering pipeline** (`strata_render`)
  - `Vertex2D` (position, UV, colour) with `bytemuck` `Pod`/`Zeroable` derives.
  - `Camera2D`: right-handed, Y-up orthographic camera with position, zoom and rotation, uploaded through bind group 0.
  - `Texture2D`: RGBA8 textures from raw pixels or decoded PNG/JPEG, with `Nearest` and `Linear` samplers bound through group 1.
  - `SpriteBatcher`: a pre-allocated batcher for 10,000 quads with a static index buffer (`u16`/`u32` chosen automatically) and one `draw_indexed` per texture run. Sorting is deterministic by `(layer, z, texture)` with submission order as the tie-break.
  - WGSL compilation inside a `wgpu` validation error scope, so a bad shader is logged instead of causing a panic.
  - `Renderer2D` frontend in `strata_app`, so games can create textures, move the camera and queue sprites without touching `wgpu`.
  - `phase2_sprites` example: 2,500 animated, alpha-blended sprites from one procedural atlas in a single draw call.
- **Phase 1: core loop, windowing and GPU surface**
  - `strata_core`: `Clock` (250 ms delta clamp), `FixedTimestep` (validated frequency, interpolation `alpha`), and the `GameLogic<R>` lifecycle trait.
  - `strata_render`: `RenderContext`, which handles every `wgpu::CurrentSurfaceTexture` result and zero-sized windows without panicking.
  - `strata_app`: `EngineApp`, a `winit` `ApplicationHandler` that defers window and GPU creation until `resumed`.
  - `phase1_window` example: a pulsing clear colour driven by 60 Hz fixed ticks.
- Software Requirements Specification ([docs/SRS.md](docs/SRS.md)).
- Dev Container with Mesa/Vulkan and X11/Wayland support, with separate configurations for native Linux (`.devcontainer/linux`) and Windows + WSL2/WSLg (`.devcontainer/wslg`).
- GitHub Actions CI: format, Clippy, tests on Linux/Windows/macOS, rustdoc, an MSRV (1.87) build check, and a headless dependency check for `strata_core`.
- Open-source project documentation: README, contributing guide, code of conduct, security policy, issue and PR templates, and dual MIT/Apache-2.0 licensing.

### Changed

- Draws whose transform mirrors the mesh keep their front faces (a second pipeline with clockwise front faces) and their normal maps (the bitangent is flipped).
- The mesh shader's interface changed for PBR: `@group(0) @binding(1)` holds the lights, and the material group has the metallic-roughness, normal, occlusion and emissive textures at bindings 3–6. A shader passed to `reload_mesh_shader` must keep the new interface (see `MESH_SHADER`).
- CI's MSRV check includes `strata_app`'s `gltf` feature.
- `RenderContext::last_draw_calls` counts 3D draws too; `strata_editor::FrameStats` gains `meshes_drawn` and `meshes_culled`.
- CI checks `phase6_3d_scene` with the editor crates on Rust 1.95, and excludes it from the 1.87 MSRV check.
- Shader compilation errors give the line and column from the module's compilation info, not only "parsing error" (NFR-5.5).
- `f32` values are reflected as the `f64` with the same shortest decimal form, so scenes store `0.6` rather than `0.6000000238418579`; scene files keep each component field on one line.
- The asset watcher counts a new modification time as a content change.
- CI checks the MSRV without the editor, and the editor crates on Rust 1.95 in a separate job.
- `EngineApp` logs a window or renderer initialisation failure and exits cleanly instead of panicking.
- CI installs `libudev-dev` and `libasound2-dev`, and extends the headless dependency check to `strata_ecs`, `strata_ecs_macros`, `strata_input`, `strata_physics` and `strata_assets`.
- CI runs Clippy, tests, rustdoc and the MSRV check with `--all-features`, so optional `strata_app` features are covered.
- Removed the redundant `homepage` package field, which duplicated `repository`.

### Fixed

- Typo in a `Camera2D` doc comment.
- `Cargo.lock` resolved `ordered-float` 5.5.1 (requires Rust 1.90), which broke the documented 1.87 MSRV; it is now pinned at 5.4.0.
- Broken rustdoc intra-doc link to `RenderContext` in `strata_render::texture`.

[Unreleased]: https://github.com/Jacques-Murray/strata-engine/commits/main
