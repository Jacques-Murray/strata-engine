# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html). Before `1.0.0`, minor versions may contain breaking changes.

## [Unreleased]

### Added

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

### Fixed

- `Cargo.lock` resolved `ordered-float` 5.5.1 (requires Rust 1.90), which broke the documented 1.87 MSRV; it is now pinned at 5.4.0.
- Broken rustdoc intra-doc link to `RenderContext` in `strata_render::texture`.

[Unreleased]: https://github.com/Jacques-Murray/strata-engine/commits/main
