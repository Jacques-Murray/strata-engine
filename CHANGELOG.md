# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html). Before `1.0.0`, minor versions may contain breaking changes.

## [Unreleased]

### Added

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

- `EngineApp` logs a window or renderer initialisation failure and exits cleanly instead of panicking.
- CI installs `libudev-dev` and `libasound2-dev`, and extends the headless dependency check to `strata_ecs`, `strata_input` and `strata_physics`.
- Removed the redundant `homepage` package field, which duplicated `repository`.

### Fixed

- Typo in a `Camera2D` doc comment.
- `Cargo.lock` resolved `ordered-float` 5.5.1 (requires Rust 1.90), which broke the documented 1.87 MSRV; it is now pinned at 5.4.0.
- Broken rustdoc intra-doc link to `RenderContext` in `strata_render::texture`.

[Unreleased]: https://github.com/Jacques-Murray/strata-engine/commits/main
