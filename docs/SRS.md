# Software Requirements Specification (SRS)

**Project:** Strata Engine
**Document Version:** 1.12
**Date:** December 13, 2026
**Author:** Jacques Murray
**Status:** Baseline Architecture & Phased Specification

---

## Revision History

| Version | Date | Summary |
| :--- | :--- | :--- |
| 1.0 | 2026-12-09 | Initial baseline. |
| 1.1 | 2026-12-10 | Resolved contradictions (unsafe policy vs. ECS, determinism, depth/stencil, Z-sort vs. batching, allocation budget vs. egui); aligned FR-1.5 / NFR-5.4 with the current wgpu surface API; added gamepad, audio backend, reflection/type registry, crate dependency graph, and web-target scope; pinned edition. |
| 1.2 | 2026-12-11 | Verified against the pinned crates: MSRV raised to 1.87 (required by `wgpu` 31); FR-2.2 / FR-6.1 updated to the `glam` 0.34 `camera` projection API; FR-1.3 updated for the renderer-generic `GameLogic`; FR-2.4 / FR-2.5 clarified (static index buffer, deterministic sort with submission-order tie-break); §2.2.1 dependency graph aligned with the windowing/image needs of `strata_render` and `strata_app`; added §1.4.1 package version table (checked against Context7); document formatting repaired. |
| 1.3 | 2026-12-11 | Phase 3: locked `gilrs` at 0.11.2 in §1.4.1. |
| 1.4 | 2026-12-11 | Phase 4: locked `kira` at 0.12.6 in §1.4.1; `cpal` is now a transitive dependency of `kira`. |
| 1.5 | 2026-12-11 | Phase 5 (assets and scenes): FR-5.4 reworded: the registry stores value-conversion and component-access functions over a dynamic `Value`, and `serde` is used only at the file layer in `strata_assets`; `#[derive(Reflect)]` replaces the separate `Inspect` trait. §2.2.1 adds `strata_ecs_macros` and the external dependencies of `strata_assets`. Locked `serde`, `ron`, `notify`, `syn`, `quote` and `proc-macro2` in §1.4.1. Recorded the `egui` decision: 0.38 targets `wgpu` 30 and Rust 1.95, so the editor uses its own `egui` renderer on `wgpu` 31 and is the only part of the engine that needs Rust 1.95. |
| 1.6 | 2026-12-12 | Phase 5 (editor and GPU hot reload): locked `egui` and `egui-winit` at 0.38.0 in §1.4.1. FR-5.5 names the editor's own renderer in place of `egui-wgpu`. FR-5.2 adds a polling watcher for file systems that do not report changes. NFR-5.5 takes the line and column from the shader's compilation info. §4.1: releases of keys and buttons the game holds still reach it while the overlay has focus. |
| 1.7 | 2026-12-12 | Phase 6 (3D core): locked `bevy_mikktspace` 1.0.0 in §1.4.1 for FR-6.3 tangents (`mikktspace` 0.3 needs `glam` 0.15 or `nalgebra` 0.26); §2.2.1 adds it to `strata_render`. FR-6.1 notes the controllers take plain input deltas; FR-6.3 fixes the tangent handedness to glTF's; FR-6.5 adds instanced drawing of draws sorted by material and mesh. |
| 1.9 | 2026-12-12 | v1 hardening: NFR-5.1 and NFR-5.3 are now verified (`BENCHMARKS.md`, a frame benchmark and allocation-counting tests). Locked `criterion` and `allocation-counter` in §1.4.1. NFR-5.3's counting allocator comes from a crate, so engine code stays free of `unsafe`. |
| 1.10 | 2026-12-13 | v1 hardening: NFR-5.6 is enforced in CI per crate and now covers `strata_assets`, the fifth headless crate. |
| 1.11 | 2026-12-13 | v1 hardening: §2.2.1 lists every direct dependency of every workspace crate (adding `log`, `glam`, `bytemuck` and `egui-winit` where used, `kira` for the audio backend, and the examples), marks optional ones with `?`, and is checked in CI against `cargo metadata` (NFR-5.9). NFR-5.8: Miri runs on `strata_ecs` in CI. |
| 1.12 | 2026-12-13 | v1 hardening: FR-1.5 describes device-loss recovery (resources recreated from CPU copies under the same ids, `device_generation` for code with its own GPU resources). NFR-5.4 and NFR-5.5 name the GPU tests that verify them, which CI runs on lavapipe. |
| 1.8 | 2026-12-12 | Phase 6 (glTF and PBR): locked `gltf` 1.4.1 (FR-6.3) and the `naga` 31.0.1 dev-dependency (shader validation in tests) in §1.4.1; §2.2.1 adds `gltf` to `strata_render` and the `gltf` feature to `strata_app`. FR-6.3 states what the loader reads, computes missing normals flat (as glTF requires) and generates tangents only for normal-mapped primitives. FR-6.4 fixes the light limits, the ambient term, tone mapping and texture colour spaces. FR-6.5 keeps the front faces of mirroring transforms. |

---

## 1. Introduction

### 1.1 Purpose

This Software Requirements Specification (SRS) defines the functional, architectural, technical, and non-functional requirements for **Strata Engine**, a cross-platform, modular, data-oriented 2D/3D game engine written in Rust. This document serves as the authoritative engineering blueprint across all standalone development phases, from initial GPU surface initialization to full 3D rendering and visual scene editing.

### 1.2 Scope

Strata Engine is engineered as a Cargo workspace of decoupled, independently testable crates. The engine provides:

- Fixed-timestep simulation (frame-rate independent; see §2.5 for the determinism guarantee) and variable-rate rendering.
- Hardware-accelerated 2D and 3D graphics powered by `wgpu` and WGSL shaders.
- A cache-friendly Entity Component System (ECS) separating data from behavior.
- Input abstraction (keyboard, mouse, gamepad), 2D rigid-body physics, 2D/3D positional audio, asset pipelines, and an immediate-mode in-engine editor.
- Each development phase delivers a standalone, runnable binary demonstrating and verifying the subsystem introduced in that phase.

**Out of scope for v1:** 3D physics, networking, scripting languages, mobile targets.

### 1.3 Definitions, Acronyms, and Abbreviations

| Term / Acronym | Definition |
| :--- | :--- |
| **AABB** | Axis-Aligned Bounding Box used for broad-phase and 2D collision detection. |
| **ECS** | Entity Component System; an architectural pattern favoring composition and contiguous memory layout over inheritance. |
| **FFI** | Foreign Function Interface. |
| **glTF** | GL Transmission Format (`.gltf` / `.glb`) for 3D scenes and models. |
| **MVP** | Model-View-Projection matrix transformation pipeline. |
| **MSRV** | Minimum Supported Rust Version. |
| **PBR** | Physically Based Rendering (metallic-roughness workflow). |
| **RON** | Rusty Object Notation; human-readable serialization format native to Rust data structures. |
| **Type Registry** | Runtime table mapping component type names to (de)serialization and inspection functions; used by scenes and the editor. |
| **WGSL** | WebGPU Shading Language used by `wgpu`. |

### 1.4 References & Technology Stack

- **Language:** Rust, Edition 2024, MSRV 1.87 (the highest `rust-version` among pinned dependencies; currently `wgpu` 31)
- **Windowing & OS Events:** `winit` (v0.30+)
- **Graphics Abstraction:** `wgpu` (current major at time of implementation) targeting Vulkan, Metal, DirectX 12, and WebGPU (WebGL2 is a best-effort fallback; see §2.4)
- **Linear Algebra:** `glam`
- **Buffer Serialization:** `bytemuck` (derive feature)
- **Image Decoding:** `image` (PNG and JPEG features only)
- **Gamepad:** `gilrs`
- **Audio:** `kira` (preferred, for built-in spatial tracks and tweening) or `rodio` over `cpal`
- **Serialization:** `serde` + `ron`
- **Editor UI:** `egui`, `egui-wgpu`, `egui-winit`
- **Logging:** `log` facade + `env_logger` (native)
- **Development Environment:** Docker DevContainer (`debian:bookworm` with Mesa/Vulkan drivers, `rust-analyzer`, `wgsl-analyzer`, PulseAudio/PipeWire socket passthrough or null sink for audio)

#### 1.4.1 Package Versions

Versions below were checked on 2026-12-11 against the [Context7](https://context7.com) library index ("Context7 latest" = highest version Context7 has indexed documentation for). For crates already in use, the workspace `Cargo.lock` is authoritative; where it is ahead of Context7, the docs on [docs.rs](https://docs.rs) for the locked version are the API reference.

| Crate | Used from | Locked (`Cargo.lock`) | Context7 latest | Notes |
| :--- | :--- | :--- | :--- | :--- |
| `wgpu` | Phase 1 | 31.0.1 | 30.0.1 | Context7 lags; v31 API (e.g. `CurrentSurfaceTexture`, `Queue::present`, `Option`-wrapped layouts) per docs.rs. Sets MSRV 1.87. |
| `winit` | Phase 1 | 0.30.13 | 0.30.13 | |
| `glam` | Phase 1 | 0.34.3 | 0.34.3 | Projections live in `glam::camera::{rh,lh}::proj`. |
| `bytemuck` | Phase 2 | 1.25.2 | 1.25.2 | `derive` feature. |
| `image` | Phase 2 | 0.25.9 | 0.25.10 | `png` + `jpeg` features only. |
| `pollster` | Phase 1 | 1.0.3 | not versioned | |
| `log` | Phase 1 | 0.4.35 | 0.4.35 | |
| `env_logger` | Phase 1 | 0.11.13 | 0.11.12 | Context7 lags. |
| `gilrs` | Phase 3 | 0.11.2 | not versioned | Independent of `winit`; MSRV 1.84. Optional dependency of `strata_app` behind the `ecs` feature. Linux needs `libudev`. |
| `kira` | Phase 4 | 0.12.6 | 0.12.6 | Audio backend. No declared MSRV; builds on 1.87. Default features off: `cpal`, `wav`, `pcm`, `ogg`, `vorbis`. Linux needs ALSA (`libasound2`). |
| `rodio` | Phase 4 | — | 0.23.0 | Alternative audio backend (not used: `kira` was chosen). |
| `cpal` | Phase 4 | transitive | 0.18.2 | Pulled in by `kira`'s `cpal` feature. |
| `serde` | Phase 5 | 1.0.230 | 1.0.229 | `derive` feature. Used by `strata_assets` for the `.ron` scene format only. |
| `ron` | Phase 5 | 0.12.3 | 0.12.3 | Scene files (FR-5.3). |
| `notify` | Phase 5 | 8.2.1 | not versioned | Hot reload (FR-5.2), optional behind `strata_assets`' default `hot-reload` feature. 8.2.2 needs Rust 1.88, so the MSRV-aware resolver keeps 8.2.1. |
| `syn` / `quote` / `proc-macro2` | Phase 5 | 2.0.119 / 1.0.47 / 1.0.107 | not versioned | `strata_ecs_macros` (`#[derive(Reflect)]`). |
| `tempfile` | Phase 5 | 3.27.0 | not versioned | Dev-dependency of `strata_assets`. |
| `egui` / `egui-winit` | Phase 5 | 0.38.0 / 0.38.0 | 0.37.0 | 0.38 needs Rust 1.95, and `egui-wgpu` 0.36–0.38 targets `wgpu` 30. The editor therefore uses `egui` + `egui-winit` 0.38 with its own renderer on `wgpu` 31, and only `strata_editor` (and `strata_app`'s `editor` feature) require Rust 1.95; the rest of the engine keeps MSRV 1.87. `egui` features: `default_fonts`, `bytemuck`; `egui-winit` features: `clipboard`, `wayland`, `x11`. |
| `bevy_mikktspace` | Phase 6 | 1.0.0 | — (checked on crates.io) | `MikkTSpace` tangent generation (FR-6.3). Pure Rust, `#![forbid(unsafe_code)]`, no dependencies; MSRV 1.85; Zlib AND (MIT OR Apache-2.0). Chosen over `mikktspace` 0.3, which needs `glam` 0.15 or `nalgebra` 0.26. |
| `gltf` | Phase 6 | 1.4.1 | — (checked on crates.io) | glTF 2.0 parsing (FR-6.3), optional behind `strata_render`'s `gltf` feature. Features: `import` (buffers and images; decodes with the same `image` 0.25, PNG and JPEG), `utils` (accessor readers), `names`. Brings `gltf-json`, `serde_json`, `base64` 0.13 and `urlencoding`; MSRV 1.61; MIT OR Apache-2.0. |
| `naga` | Phase 6 | 31.0.1 | — (checked on crates.io) | Dev-dependency of `strata_render` (`wgsl-in`): validates the WGSL shaders in tests without a GPU. Same version as `wgpu`'s own, so no second copy is built. |
| `criterion` | NFR-5.1 | 0.8.2 | not versioned | Dev-dependency of `strata_app` for the frame benchmark. Default features off (no plots or `rayon`), `cargo_bench_support` on; MSRV 1.86. |
| `allocation-counter` | NFR-5.3 | 0.8.1 | — (checked on crates.io) | Dev-dependency of `strata_app` and `strata_render`. It provides the global allocator in test binaries and counts allocations per thread, so the NFR-5.3 tests need no `unsafe` in engine code. No dependencies; MIT OR Apache-2.0. |

Versions are pinned in the workspace `Cargo.toml` (`[workspace.dependencies]`) and locked in `Cargo.lock`. Update this table whenever a dependency is added or bumped. The workspace `rust-version` shall be raised whenever a dependency upgrade raises the effective MSRV.

---

## 2. Overall Description

### 2.1 Product Perspective

Strata Engine is a standalone, self-contained game engine framework with zero dependency on proprietary third-party engine runtimes. Games built on Strata link against engine crates as standard Rust library dependencies and implement core lifecycle traits or register ECS systems.

### 2.2 Architectural Design & Crate Topology

```text
strata-engine/
├── .devcontainer/              # Reproducible Linux/Vulkan build & runtime container
├── Cargo.toml                  # Workspace dependency & lint governance
├── docs/                       # SRS and design documents
├── crates/
│   ├── strata_core/            # Zero-GPU core: Clock, FixedTimestep, GameLogic, math re-exports
│   ├── strata_render/          # wgpu context, swapchain, shaders, cameras, batching, meshes
│   ├── strata_input/           # Keyboard, mouse, gamepad state & action mapping
│   ├── strata_ecs/             # Generational Entity IDs, SparseSet storage, Scheduler, Type Registry
│   ├── strata_physics/         # Broad/narrow-phase collision, rigid bodies, raycasting
│   ├── strata_audio/           # Audio device management, 2D/3D positional sound mixing
│   ├── strata_assets/          # Async asset server, handle ref-counting, hot-reload watcher
│   ├── strata_editor/          # egui integration, scene hierarchy, gizmos, profiler
│   └── strata_app/             # winit ApplicationHandler runner; subsystems behind Cargo features
└── examples/
    ├── phase1_window/
    ├── phase2_sprites/
    ├── phase3_ecs_input/
    ├── phase4_physics_audio/
    ├── phase5_editor/
    └── phase6_3d_scene/
```

#### 2.2.1 Dependency Graph (normative)

Arrows mean "may depend on". The list names every direct dependency (normal and build) of every workspace crate, engine crates first; dev-dependencies are not edges, since they never reach a game. A `?` marks a dependency that may only be optional, behind a Cargo feature. `phase*` covers the example binaries. Any edge not listed is prohibited, and CI enforces this: `scripts/check_dependency_graph.py` reads this block and compares it with `cargo metadata` (NFR-5.9).

```text
strata_core       → glam                                                     # no winit, no wgpu
strata_ecs        → strata_core, strata_ecs_macros                           # no winit, no wgpu
strata_ecs_macros → proc-macro2, quote, syn                                  # proc-macro crate
strata_input      → strata_core                                              # own KeyCode/MouseButton/GamepadButton enums; no winit
strata_physics    → strata_core, strata_ecs
strata_audio      → strata_core, strata_ecs, kira, log
strata_assets     → strata_core, strata_ecs, image, log, notify?, ron, serde   # no winit, no wgpu
strata_render     → strata_core, strata_ecs?, strata_assets?, wgpu, winit, bevy_mikktspace, bytemuck, glam, gltf?, image, log, pollster
strata_editor     → strata_render, strata_ecs, strata_input, bytemuck, egui, egui-winit, log
strata_app        → strata_core, strata_render, strata_input?, strata_ecs?, strata_physics?, strata_audio?, strata_assets?, strata_editor?, gilrs?, log, pollster, wgpu, winit
phase*            → strata_app, strata_core, strata_ecs, strata_input, env_logger, image, log
```

`strata_app`'s optional dependencies sit behind its features: `ecs` (`strata_ecs`, `strata_input`, `gilrs`), `physics`, `audio`, `assets`, `gltf` and `editor`. `strata_render` depends on `winit` only to obtain a surface target (`Arc<Window>`) and its physical size; it does not process OS events. `strata_app` translates `winit` and `gilrs` events into `strata_input` types. Each `phaseN_*` example enables only the `strata_app` features its phase needs, so `phase1_window` does not compile `egui`, physics, or audio.

### 2.3 User Classes and Characteristics

1. **Engine Developer:** Modifies core subsystems, writes WGSL shaders, profiles GPU/CPU frame times, and maintains unit/integration test suites.
2. **Gameplay Programmer:** Builds games using Strata's public APIs, defines custom ECS components/systems, configures input action maps, and authors scenes without touching raw `wgpu` or OS event internals.

### 2.4 Operating Environment

- **Primary Development Host:** Linux / WSL2 DevContainer with Vulkan (`mesa-vulkan-drivers` / hardware DRI `/dev/dri`), X11, and Wayland support.
- **Tier 1 targets:** Windows 10/11 (DX12, Vulkan), Linux (Vulkan; X11/Wayland), macOS (Metal).
- **Tier 2 target:** WebAssembly + WebGPU. WebGL2 is a best-effort fallback limited to features available under `wgpu::Limits::downlevel_webgl2_defaults()`.
- **Native-only features:** hot-reloading (FR-5.2), threaded async asset loading, filesystem scene save. On wasm, assets load via `fetch` on the main thread's async executor.

### 2.5 Design and Implementation Constraints

- **SOLID & Separation of Concerns:** `strata_core`, `strata_ecs`, `strata_input`, and `strata_physics` MUST NOT depend on `winit` or `wgpu`, so `cargo test` for these crates runs headless in CI without a display server or GPU.
- **Memory Safety:** `#![forbid(unsafe_code)]` is the default for every crate. Exceptions:
  - `strata_ecs` MAY use `unsafe` for type-erased column storage and disjoint mutable query access. Every `unsafe` block must carry a `// SAFETY:` comment, be covered by tests, and pass `cargo miri test -p strata_ecs` in CI.
  - FFI boundaries, if ever introduced, follow the same rule.
  - `bytemuck` Pod casting uses `#[derive(Pod, Zeroable)]` and needs no `unsafe` in engine code.
- **Simulation Determinism:** Physics and gameplay rules execute inside fixed-timestep ticks (`on_fixed_update`) independent of monitor refresh rate. The guarantee is same-binary, same-platform reproducibility: given the same initial state and the same per-tick input sequence, the same build on the same machine produces identical state after N ticks, regardless of render frame rate. To uphold it:
  - Systems in `FixedUpdate` execute in a deterministic order (no parallel execution of systems that write overlapping data).
  - Entity and component iteration order is defined by storage order, never by `HashMap` iteration.
  - Random number generation uses a seeded, engine-owned RNG.
  - Cross-platform bit-exact determinism is explicitly not guaranteed.

---

## 3. System Features & Phased Functional Requirements

### 3.1 Phase 1: Core Loop, Windowing & GPU Surface (`strata_core`, `strata_render`, `strata_app`)

#### 3.1.1 Description

Establishes the foundational application lifecycle, OS window creation, GPU adapter/device acquisition, swapchain management, and fixed-timestep game loop.

#### 3.1.2 Functional Requirements

- **FR-1.1 (High-Precision Clock):** `Clock` shall measure monotonic elapsed wall-clock time between frames and clamp maximum frame delta (default `250ms`) to prevent simulation spiral-of-death during window drags or breakpoints.
- **FR-1.2 (Fixed-Timestep Accumulator):** `FixedTimestep` shall accept a configurable frequency in Hertz (finite, $Hz > 0$; `NaN`, infinite, zero and negative values are rejected with an error), accumulate frame deltas, execute `on_fixed_update(fixed_dt)` zero or more times per frame, and return a normalized interpolation factor $\alpha \in [0.0, 1.0)$.
- **FR-1.3 (Decoupled Game Trait):** `GameLogic<R>` shall expose `on_init`, `on_resize`, `on_fixed_update`, `on_update`, `on_render`, and `clear_color` hooks. It is generic over a renderer frontend type `R` (default `()`), which `strata_app` supplies, so `strata_core` itself never names windowing or graphics types.
- **FR-1.4 (Window Lifecycle):** `EngineApp` shall implement `winit::application::ApplicationHandler`, deferring window and GPU surface creation until the `resumed` event for cross-platform compatibility.
- **FR-1.5 (Swapchain Resilience):** `RenderContext` shall handle every `wgpu::CurrentSurfaceTexture` result without panicking:

  | Result | Required handling |
  | :--- | :--- |
  | `Success` | Render and present. |
  | `Suboptimal` | Render and present this frame, then reconfigure the surface. |
  | `Timeout` | Skip the frame. |
  | `Occluded` | Skip the frame; resume when no longer occluded. |
  | `Outdated` | Reconfigure the surface and skip the frame. |
  | `Lost` | Recreate the surface (`Instance::create_surface`), reconfigure, skip the frame. If the device is lost (device-lost callback), recreate the device and all GPU resources. |
  | `Validation` | Log via `log::error!` and skip the frame. |

  Device loss is detected at the start of each frame (the device-lost callback runs while the device is polled). That frame is skipped while a new adapter and device are requested and every GPU resource is recreated from CPU copies (texture pixels, mesh data, the current sprite and mesh shader sources) under the same ids. A replaced shader that does not compile on the new device falls back to the built-in one. If recreation fails, the old device stays in place and the next frame tries again. `RenderContext::device_generation` and `OverlayTarget::device_generation` count recreations, so code holding its own GPU resources (the editor overlay) rebuilds them.

  Zero-sized windows (minimization) shall skip configuration and rendering until a non-zero size is reported.

### 3.2 Phase 2: 2D Rendering Pipeline (`strata_render`)

#### 3.2.1 Description

Introduces programmable WGSL shaders, vertex/index buffers, GPU textures, an orthographic camera, and a high-throughput batched 2D sprite renderer.

#### 3.2.2 Functional Requirements

- **FR-2.1 (Vertex Specification):** Define `Vertex2D` (`#[repr(C)]`, `#[derive(bytemuck::Pod, bytemuck::Zeroable)]`) containing `position: [f32; 3]`, `uv: [f32; 2]`, and `color: [f32; 4]`.
- **FR-2.2 (Orthographic Camera):** `Camera2D` shall compute a right-handed, Y-up orthographic View-Projection matrix with `0..1` clip-space depth, as `wgpu` expects (with `glam` 0.34: `glam::camera::rh::proj::directx::orthographic`), supporting 2D world position, zoom level, rotation, and automatic aspect-ratio adjustment on window resize. Camera uniforms shall upload to the GPU via a dedicated `wgpu::BindGroup` (Group 0).
- **FR-2.3 (Texture & Sampler Management):** `Texture2D` shall load RGBA8 image data (raw pixels, or PNG/JPEG decoded via `image`) into GPU `wgpu::Texture` objects, generate `TextureView`s, and bind configurable samplers (`Nearest` for pixel art, `Linear` for smooth sprites) via Group 1.
- **FR-2.4 (Batched Quad Renderer):** `SpriteBatcher` shall pack up to $N$ sprites (default 10,000 quads per batch) into a single pre-allocated dynamic vertex buffer, indexed by a static quad index buffer built once at startup, and issue one `draw_indexed` per contiguous run of sprites sharing the same texture. Indices use `u32` when $4N > 65{,}535$, otherwise `u16`. Sprites submitted beyond capacity are dropped and reported with a warning.
- **FR-2.5 (Alpha Blending & Ordering):** Support standard alpha blending (`SrcAlpha`, `OneMinusSrcAlpha`). Sprites are sorted deterministically by the key `(layer ascending, z back-to-front, texture id)`, with ties broken by submission order (the result is identical to a stable sort). Within a layer, the texture id is a tie-breaker only, so draw-order correctness takes precedence over batch count. Draw-call targets (NFR-5.2) assume a shared texture atlas.

### 3.3 Phase 3: Entity Component System & Input (`strata_ecs`, `strata_input`)

#### 3.3.1 Description

Replaces monolithic game structs with a data-oriented Entity Component System and provides frame-accurate input polling and action mapping for keyboard, mouse, and gamepad.

#### 3.3.2 Functional Requirements

- **FR-3.1 (Generational Entity Identifiers):** Entities shall be represented by a 64-bit `Entity` handle (`u32` index + `u32` generation) to detect and prevent stale handle access after entity despawning.
- **FR-3.2 (Component Storage):** `World` shall store each component type in its own contiguous `SparseSet<T>` column, held behind a type-erased trait object and indexed by `TypeId`. Archetype tables are a permitted later optimization under the §2.5 unsafe exception.
- **FR-3.3 (Query & System Execution):** Provide query iterators (`Query<(&Transform2D, &mut Velocity)>`) with borrow conflicts (two `&mut` to the same component type, or `&` + `&mut`) rejected at system registration time. A `Schedule` runner executes systems in deterministic stages (`Startup`, `First`, `FixedUpdate`, `Update`, `Render`, `Last`). `strata_ecs` defines `Render` as a stage label only; `strata_render` supplies the systems.
- **FR-3.4 (Input State Tracking):** `InputState` shall track per-frame transitions (`JustPressed`, `Pressed`, `JustReleased`, `Released`) for keyboard keys, mouse buttons, and gamepad buttons, plus cursor coordinates, scroll wheel deltas, and gamepad analog axes (with configurable dead zone). Fixed-update systems observe `JustPressed`/`JustReleased` exactly once even when several fixed ticks run in one frame.
- **FR-3.5 (Action Mapping):** `ActionMap` shall allow binding logical game actions (e.g. `"Jump"`, `"MoveHorizontal"`) to multiple physical keys, mouse buttons, gamepad buttons, or gamepad axes.
- **FR-3.6 (Gamepad Connection):** Gamepads connected or disconnected at runtime are detected (via `gilrs` in `strata_app`) and exposed as stable `GamepadId`s.

### 3.4 Phase 4: 2D Physics & Positional Audio (`strata_physics`, `strata_audio`)

#### 3.4.1 Description

Adds rigid-body kinematics, collision detection/resolution, and non-blocking audio playback with positional sound.

#### 3.4.2 Functional Requirements

- **FR-4.1 (Rigid Body Dynamics):** Support `Dynamic`, `Kinematic`, and `Static` body types with mass, inverse mass, linear velocity, acceleration, gravity scale, and linear damping, integrated inside `FixedUpdate` (semi-implicit Euler).
- **FR-4.2 (Collision Primitives & Broad-Phase):** Support `BoxCollider2D` (AABB) and `CircleCollider2D` primitives, accelerated by a spatial hash grid or Sweep-and-Prune broad-phase. Broad-phase pair output is sorted by `(Entity, Entity)` before narrow-phase to preserve determinism.
- **FR-4.3 (Narrow-Phase & Impulse Resolution):** Compute contact manifolds (penetration depth, contact normal) and resolve elastic/inelastic collisions via sequential impulse resolution with a fixed iteration count, emitting `CollisionEvent`s (`Started`, `Persisting`, `Ended`) to the ECS event bus.
- **FR-4.4 (Raycasting):** Provide `PhysicsWorld::raycast(origin, direction, max_distance, layer_mask)` returning the closest `RayHit` (entity, point, normal, distance).
- **FR-4.5 (Audio Subsystem):** `AudioEngine` shall mix and play concurrent sound effects (`play_sfx`) and looping background music streams (`play_bgm`) with volume, pitch, and stereo panning controls.
- **FR-4.6 (Positional Audio):** An `AudioListener` component and `AudioEmitter` components shall drive distance attenuation and stereo panning from world positions (2D and 3D). HRTF is out of scope.
- **FR-4.7 (Headless Audio):** When no output device is available, `AudioEngine` shall fall back to a null backend and log a warning instead of failing.

### 3.5 Phase 5: Asset Pipeline, Serialization & Editor UI (`strata_assets`, `strata_editor`)

#### 3.5.1 Description

Provides asynchronous asset loading, scene persistence, a component type registry, and an in-engine visual inspector overlay.

#### 3.5.2 Functional Requirements

- **FR-5.1 (Typed Asset Handles):** `AssetServer` shall return lightweight, cloneable `Handle<T>` IDs backed by reference-counted storage, preventing duplicate disk reads of identical textures, audio clips, or shaders.
- **FR-5.2 (Hot-Reloading, native debug builds only):** Monitor the `assets/` directory and automatically reload modified WGSL shaders and textures without restarting the engine. A shader that fails to compile on reload keeps the previous pipeline active (see NFR-5.5). Change notifications come from the operating system; for file systems that do not deliver them (a Windows drive seen from WSL, network shares), a polling watcher compares modification times instead.
- **FR-5.3 (Scene Serialization):** Serialize and deserialize ECS `World` entities and their registered components to/from human-readable `.ron` scene files. Entity references inside components are remapped on load.
- **FR-5.4 (Type Registry & Reflection):** `TypeRegistry` (in `strata_ecs`) shall let a component type register a stable name together with functions that read the component from an entity as a dynamic `Value` tree and build it from one (insert, has, remove). Types implement the `Reflect` trait, derived with `#[derive(Reflect)]` from the `strata_ecs_macros` proc-macro crate or written by hand for types with invariants. The same `Value` serves scene files (FR-5.3) and field inspection (FR-5.5); `serde` is used only where values become text, in `strata_assets`, so `strata_ecs` stays free of serialization dependencies. Only registered components are saved by FR-5.3 or editable in FR-5.5.
- **FR-5.5 (In-Engine Editor Overlay):** Integrate `egui` (`egui-winit` for input, drawn by the editor's own `wgpu` renderer; see §1.4.1) to render docked/floating panels for:
  - **Scene Hierarchy:** Tree view of active entities with spawn/despawn controls.
  - **Component Inspector:** Live editing of `Transform`, `Sprite`, `RigidBody`, and any registered component's fields.
  - **Diagnostics:** Real-time frame time graph (ms), FPS counter, draw call count, and active entity count.

### 3.6 Phase 6: 3D Rendering Expansion (`strata_render` 3D Module)

#### 3.6.1 Description

Extends the rendering pipeline from 2D orthographic quads to full 3D perspective scenes, depth testing, mesh loading, and lighting.

#### 3.6.2 Functional Requirements

- **FR-6.1 (Perspective Camera):** `Camera3D` shall generate a right-handed perspective projection matrix with `0..1` depth (with `glam` 0.34: `glam::camera::rh::proj::directx::perspective`) with configurable vertical FOV, near/far clip planes, and first-person/orbit camera controllers. The controllers take plain input deltas (mouse movement, scroll lines, a movement direction), so `strata_render` stays independent of `strata_input`.
- **FR-6.2 (Depth Buffer):** Allocate a screen-sized `TextureFormat::Depth32Float` attachment recreated on window resize, configured with `CompareFunction::Less` and depth write enabled. Stencil is not required in v1; if later needed, switch to `Depth24PlusStencil8`.
- **FR-6.3 (3D Mesh & glTF Loader):** Parse `.gltf` (external or data-URI buffers and images) and `.glb` assets into GPU vertex/index buffers (`position`, `normal`, `tangent`, `uv`) and hierarchical scene nodes. Triangle strips and fans are converted to lists; points and lines are skipped. Missing normals are computed flat, as glTF requires. Missing tangents are generated (MikkTSpace) for primitives whose material has a normal map, with glTF's handedness: `w · cross(normal, tangent)` points up the image (along −v). Metallic-roughness materials are read with every factor and texture (FR-6.4). The loaded scene is uploaded with each image converted once per colour space it is used in, and meshes and materials shared between nodes, and is drawn at any transform. Skins, morph targets, animations, uv sets other than the first, alpha blending and double-sided materials are out of scope for v1 and reported with a warning.
- **FR-6.4 (Lighting & Materials):** Implement a metallic-roughness PBR WGSL shader (Blinn-Phong acceptable as an interim milestone) supporting directional lights, point lights, albedo maps, normal maps, and metallic/roughness parameters. As implemented: Cook-Torrance with a GGX distribution, height-correlated Smith visibility and Schlick Fresnel over Lambertian diffuse; base colour, metallic-roughness (glTF channel layout), normal, occlusion and emissive textures and factors; up to 4 directional and 32 point lights per frame (the point lights nearest the camera when there are more), point lights fading with the inverse square of distance, windowed to their range as in `KHR_lights_punctual`; a sky/ground hemisphere ambient term with an analytic environment BRDF; Khronos PBR Neutral tone mapping. Colour textures (base colour, emissive) are sampled as sRGB, data textures (normal, metallic-roughness, occlusion) as linear. Light intensities are relative: intensity 1 lights a white matte surface facing the light to full white.
- **FR-6.5 (Back-Face Culling & Frustum Culling):** Enable hardware back-face culling (`CullMode::Back`, `FrontFace::Ccw`) and CPU bounding-sphere frustum culling prior to draw call submission. Visible draws are sorted by material and mesh, and each run of equal pairs is one instanced draw call. Draws whose transform mirrors the mesh (negative determinant) use a pipeline with clockwise front faces, so they are culled correctly too.

---

## 4. External Interface Requirements

### 4.1 User Interfaces

- **Runtime Viewport:** Native OS window displaying hardware-accelerated 2D/3D output at native DPI scaling.
- **Editor Overlay (Phase 5+):** Toggleable (`F12` key) `egui` overlay rendered in a dedicated render pass atop the scene framebuffer. While the overlay has keyboard/mouse focus, input is not forwarded to game `InputState`, except releases of keys and buttons the game holds, so none is left stuck down.

### 4.2 Hardware Interfaces

- **GPU:** Any Vulkan 1.1+, DirectX 12, or Metal capable GPU; WebGPU-capable browser; or Mesa `llvmpipe`/`lavapipe` software rasterizer inside headless/virtualized containers. OpenGL ES 3.0 / WebGL2 is best-effort (§2.4).
- **Input Peripherals:** Standard HID keyboard and mouse; XInput/evdev game controllers via `gilrs`.

### 4.3 Software Interfaces

- **Operating System Display Servers:** X11 (`libx11`), Wayland (`libwayland`), Win32, and Cocoa via `winit`.
- **Audio Backends:** ALSA/PulseAudio/PipeWire on Linux, WASAPI on Windows, CoreAudio on macOS, Web Audio on wasm; null backend when no device is present.

---

## 5. Non-Functional Requirements

### 5.1 Performance Requirements

- **NFR-5.1 (Frame Budget):** Engine CPU overhead (ECS scheduling + batch building + submission) shall consume less than `2.0ms` per frame for 10,000 active 2D sprites on the reference machine (to be recorded in the repository's `BENCHMARKS.md`), sustaining $\ge 60\text{ FPS}$ (`16.67ms` frame budget). Measured with release builds via a `criterion` benchmark plus in-engine diagnostics.
- **NFR-5.2 (Draw Call Batching):** 10,000 sprites sharing a single texture atlas on a single layer shall be rendered in $\le 2$ GPU draw calls.
- **NFR-5.3 (Steady-State Allocations):** With the editor overlay disabled, steady-state simulation and sprite render loops shall perform zero heap allocations per frame, reusing pre-allocated buffers (`Vec::clear`) and allocation-free in-place sorting. Verified by a counting global allocator in a test binary (provided by the `allocation-counter` crate, so the tests need no `unsafe`). The `egui` overlay is exempt.

### 5.2 Reliability & Fault Tolerance

- **NFR-5.4 (Graceful Surface Recovery):** Every surface acquisition result is handled per the FR-1.5 table. Outdated or suboptimal surfaces are reconfigured; lost surfaces are recreated; device loss triggers device and resource recreation. None of these terminate the process. Verified by tests that render offscreen on a GPU (lavapipe in CI): a device lost on purpose (`Device::destroy`) is recreated and the next frame matches the one before, pixel for pixel, including textures changed while the device was lost and replaced shaders.
- **NFR-5.5 (Shader Compilation Diagnostics):** Invalid WGSL shader code shall report clear line/column error diagnostics via `log::error!` (failures are captured through a `wgpu` error scope around module and pipeline creation; the messages and their locations come from the module's compilation info) instead of panicking. During hot-reload, the last valid pipeline remains in use. Verified by GPU tests for both the sprite and the mesh shader: a broken shader's error names its line and column and is logged once with `log::error!`, a shader that does not match the pipeline is an error rather than a panic, and the previous pipeline still draws.

### 5.3 Maintainability & Quality Assurance

- **NFR-5.6 (Test Coverage):** Each headless crate (`strata_core`, `strata_ecs`, `strata_physics`, `strata_input`, `strata_assets`) must maintain $\ge 80\%$ line coverage on its own tests, measured with `cargo llvm-cov` and executable via `cargo test`. CI fails if any crate falls below it.
- **NFR-5.7 (Lint & Format Compliance):** All code must pass `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`.
- **NFR-5.8 (Unsafe Audit):** `cargo miri test -p strata_ecs` passes in CI (on nightly, which Miri needs); no crate other than those listed in §2.5 contains `unsafe`.
- **NFR-5.9 (Dependency Graph):** CI fails if a crate gains a dependency edge not permitted by §2.2.1.

---

## 6. Verification & Acceptance Criteria

Each phase is complete only when its acceptance criteria pass in the DevContainer:

| Phase | Deliverable Binary | Acceptance Criteria |
| :--- | :--- | :--- |
| **Phase 1** | `phase1_window` | Window opens, resizes and minimizes/restores without panics, pulses clear color driven by 60 Hz fixed ticks, and `cargo test -p strata_core` passes 100%. |
| **Phase 2** | `phase2_sprites` | Renders 1,000+ textured, rotated, alpha-blended 2D sprites from one atlas with smooth orthographic camera pan/zoom in a single batched draw call. |
| **Phase 3** | `phase3_ecs_input` | Spawns/despawns entities dynamically; keyboard, mouse, and gamepad inputs control player entities via ECS systems without direct renderer coupling. |
| **Phase 4** | `phase4_physics_audio` | Rigid bodies collide, bounce, and trigger positional sound effects. A recorded input replay produces identical physics state after N ticks at 30, 60, and 144 FPS render rates (same machine). Runs with the null audio backend if no device is present. |
| **Phase 5** | `phase5_editor` | Pressing `F12` opens the live entity inspector; modifying transform values updates the viewport immediately; the scene round-trips through `.ron` with all registered components intact. |
| **Phase 6** | `phase6_3d_scene` | Loads a textured 3D `.glb` model with depth buffering, orbit camera controls, and dynamic directional/point lighting. |
