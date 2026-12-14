<div align="center">

# Strata Engine

**A modular, data-oriented 2D/3D game engine written in Rust, built on `wgpu`.**

[![CI](https://github.com/Jacques-Murray/strata-engine/actions/workflows/ci.yml/badge.svg)](https://github.com/Jacques-Murray/strata-engine/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Rust 1.87+](https://img.shields.io/badge/rust-1.87%2B-orange.svg)](https://www.rust-lang.org)
[![Edition 2024](https://img.shields.io/badge/edition-2024-orange.svg)](https://doc.rust-lang.org/edition-guide/rust-2024/)
[![Status: early development](https://img.shields.io/badge/status-early%20development-yellow.svg)](#roadmap)

</div>

---

Strata is a Cargo workspace of small, decoupled crates. Each subsystem (core loop, rendering, input, ECS, physics, audio, assets, editor) lives in its own crate with an explicit dependency graph defined in the specification. The engine is built in **phases**, and each phase ships a runnable example binary that demonstrates and verifies what it added.

> [!WARNING]
> Strata is in **early development** (all six phases of v1 done). APIs change without notice and nothing is published to crates.io yet. Use it to learn or experiment, or contribute to it. It is not ready for production games.

## Table of contents

- [Highlights](#highlights)
- [Roadmap](#roadmap)
- [Getting started](#getting-started)
- [Running the examples](#running-the-examples)
- [Writing a game](#writing-a-game)
- [Architecture](#architecture)
- [Design principles](#design-principles)
- [Development workflow](#development-workflow)
- [Documentation](#documentation)
- [Contributing](#contributing)
- [License](#license)

## Highlights

**Available today**

- **Fixed-timestep simulation, variable-rate rendering.** The `FixedTimestep` accumulator runs `on_fixed_update` at a fixed rate (60 Hz by default) and returns an interpolation factor `alpha ∈ [0, 1)` for smooth rendering. Frame deltas are clamped to 250 ms, which prevents a "spiral of death" after a breakpoint or a window drag.
- **Robust GPU surface handling.** The renderer handles every `wgpu::CurrentSurfaceTexture` outcome (`Suboptimal`, `Outdated`, `Lost`, `Timeout`, `Occluded`, `Validation`) and minimised windows without panicking.
- **Batched 2D sprite renderer.** A pre-allocated `SpriteBatcher` packs up to 10,000 quads into one dynamic vertex buffer over a static index buffer. It issues one `draw_indexed` per run of sprites that share a texture. Sorting is deterministic: by `(layer, z, texture)`, with submission order as the tie-break.
- **Orthographic 2D camera** with position, zoom and rotation. It adjusts its aspect ratio when the window is resized.
- **Textures** come from raw RGBA8 pixels or from decoded PNG/JPEG data, with `Nearest` (pixel art) or `Linear` sampling.
- **Clear shader diagnostics.** WGSL compilation runs inside a `wgpu` validation error scope, so a broken shader logs an error and does not crash.
- **Sparse-set ECS.** `strata_ecs` stores components in sparse sets with generational entity ids. Systems are plain functions whose parameters (`Query`, `Res`, `ResMut`, `Commands`) are checked for aliasing when the system is registered. They run in a fixed stage order (`Startup`, `First`, `FixedUpdate`, `Update`, `Render`, `Last`), and iteration follows storage order, so a simulation replays identically.
- **Keyboard, mouse and gamepad input.** `strata_input` tracks pressed, just-pressed and just-released state for each device. `JustPressed` fires exactly once in fixed-tick code even when a frame runs several ticks or none. Gamepads come through `gilrs`, with a configurable radial dead zone. `ActionMap` binds named actions and axes to any mix of keys, mouse buttons, gamepad buttons and sticks.
- **No `unsafe`.** Every crate is `#![forbid(unsafe_code)]`, the ECS included: its storage uses `RefCell` and `Any` downcasts rather than raw pointers.
- **Deterministic 2D physics.** `strata_physics` simulates dynamic, kinematic and static bodies with box and circle colliders: a sweep-and-prune broad phase, sequential impulses with friction and restitution, and speculative contacts so fast bodies stop at surfaces instead of sinking in. Collisions arrive as `Started`/`Persisting`/`Ended` events, and `raycast` finds the closest hit. A replay test runs the same input at 30, 60 and 144 FPS and checks that the state after 900 ticks is bit-identical.
- **Sound effects, music and positional audio.** `strata_audio` plays any number of sound effects plus looping background music through [`kira`](https://crates.io/crates/kira), with volume, pitch and panning. `AudioListener` and `AudioEmitter` components attenuate and pan sounds by world position. Without an output device it falls back to a silent backend and keeps running.
- **Assets and hot reload.** `strata_assets` loads files on background threads and hands out reference-counted `Handle<T>`s; a path loads once while any handle is alive. Text, raw bytes, PNG/JPEG images and scenes are built in, and games can register their own loaders. In debug builds a file watcher reloads changed assets; a broken edit keeps the last good value. The renderer re-uploads reloaded textures under the same id and recompiles a reloaded sprite shader; a shader with errors is reported with its line and column and the previous one keeps drawing.
- **Reflection and `.ron` scenes.** `#[derive(Reflect)]` turns a component into a dynamic `Value` and back. Registered in a `TypeRegistry` under a stable name, components can be saved to and loaded from human-readable `.ron` scenes, with entity references remapped on load.
- **In-engine editor.** <kbd>F12</kbd> opens an `egui` overlay over the running game: a hierarchy of entities with spawn, duplicate and despawn; an inspector that edits any registered component live; and diagnostics with FPS, a frame-time graph, draw calls and the entity count. While the overlay has focus, input does not reach the game.
- **3D meshes with a perspective camera.** `Camera3D` is a right-handed perspective camera with `0..1` depth, driven by an `OrbitController` (drag to orbit, pan, scroll to zoom) or a first-person `FlyController`; both take plain mouse and key deltas, so any input source can drive them. Meshes are drawn into a `Depth32Float` depth buffer with hardware back-face culling, and each frame frustum-culls them by bounding sphere on the CPU, then sorts them by material and mesh so equal pairs draw in one instanced call. `MeshData` builds boxes, spheres and planes, computes normals, and generates `MikkTSpace` tangents. Transforms that mirror a mesh keep their front faces. In an `EcsApp`, `add_3d` draws every entity with a `Transform3D` and a `MeshInstance` or `ModelInstance`; sprites draw on top as a HUD, and the editor shows the 3D components and how many meshes were culled.
- **PBR materials and lights.** Meshes are shaded with glTF's metallic-roughness model (GGX specular, Smith visibility, Schlick Fresnel): base colour, metallic-roughness, normal, occlusion and emissive maps with their factors. Up to 4 directional lights and 32 point lights (the nearest to the camera) light each frame, over a sky/ground ambient term, and Khronos PBR Neutral tone mapping keeps bright scenes from clipping. In an `EcsApp`, `DirectionalLight` and `PointLight` are components, placed by the entity's `Transform3D` and editable in the inspector.
- **glTF 2.0 models.** With the `gltf` feature, `GltfModel::load` reads `.gltf` (with external or embedded buffers and images) and `.glb` files: meshes, materials, textures and the node hierarchy. `create_model` uploads one, putting each texture in the right colour space and sharing meshes and materials between nodes, and returns a `Model` to draw at any transform.
- **Headless core.** `strata_core`, `strata_ecs`, `strata_input`, `strata_physics` and `strata_assets` have no dependency on `winit` or `wgpu`, so their tests run without a GPU or a display server.

**Not yet** (beyond v1): shadows, image-based lighting, transparency, skinned and animated glTF models, and mipmaps.

## Roadmap

The full specification, including every functional and non-functional requirement, is in [docs/SRS.md](docs/SRS.md).

| Phase | Focus | Crates | Example | Status |
| :---: | :--- | :--- | :--- | :---: |
| 1 | Core loop, windowing, GPU surface | `strata_core`, `strata_render`, `strata_app` | `phase1_window` | ✅ Done |
| 2 | 2D rendering pipeline (textures, camera, batching) | `strata_render` | `phase2_sprites` | ✅ Done |
| 3 | Entity Component System and input | `strata_ecs`, `strata_input` | `phase3_ecs_input` | ✅ Done |
| 4 | 2D physics and positional audio | `strata_physics`, `strata_audio` | `phase4_physics_audio` | ✅ Done |
| 5 | Assets, scene serialisation, editor UI | `strata_assets`, `strata_editor` | `phase5_editor` | ✅ Done |
| 6 | 3D rendering (perspective, depth, glTF, PBR) | `strata_render` (3D) | `phase6_3d_scene` | ✅ Done |

A phase is complete only when its acceptance criteria ([SRS §6](docs/SRS.md#6-verification--acceptance-criteria)) pass.

**Out of scope for v1:** 3D physics, networking, scripting languages and mobile targets.

## Getting started

### Prerequisites

- **Rust 1.87 or newer** (the MSRV, set by `wgpu` 31), installed via [rustup](https://rustup.rs). The editor overlay (`strata_editor`, `strata_app`'s `editor` feature, and the `phase5_editor` and `phase6_3d_scene` examples) needs **Rust 1.95**, because `egui` 0.38 does.
- **A GPU and driver** that support Vulkan 1.1+, DirectX 12 or Metal. Software rasterisers (Mesa `lavapipe`/`llvmpipe`) work too, slowly.

Platform-specific system packages:

<details>
<summary><b>Linux (Debian/Ubuntu)</b></summary>

```sh
sudo apt-get install -y \
  libvulkan1 mesa-vulkan-drivers vulkan-tools \
  libx11-dev libxcursor-dev libxrandr-dev libxi-dev \
  libwayland-dev libxkbcommon-dev libxkbcommon-x11-0 \
  libasound2-dev libudev-dev pkg-config cmake
```

`libudev-dev` is needed for gamepad support (`gilrs`) and `libasound2-dev` for audio output (`kira` through `cpal`).

</details>

<details>
<summary><b>Windows</b></summary>

Install the [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the "Desktop development with C++" workload. DirectX 12 ships with Windows 10/11.

</details>

<details>
<summary><b>macOS</b></summary>

Install the Xcode Command Line Tools (`xcode-select --install`). Metal is built in.

</details>

### Option A: Dev Container (recommended on Linux / WSL2)

The repository ships a [Dev Container](.devcontainer/) based on `debian:bookworm`. It includes the Mesa Vulkan drivers and the X11/Wayland libraries, so the container can build and run the examples.

1. Install Docker and the VS Code [Dev Containers](https://marketplace.visualstudio.com/items?itemName=ms-vscode-remote.remote-containers) extension.
2. Clone the repository and open it in VS Code.
3. Run **Dev Containers: Reopen in Container** and pick the configuration for your host:

| Configuration | Host | Display and audio |
| :--- | :--- | :--- |
| **Strata Engine Dev (Linux)**: [`.devcontainer/linux`](.devcontainer/linux/devcontainer.json) | Native Linux, X11 or Wayland session | Mounts `/tmp/.X11-unix` and your `$XDG_RUNTIME_DIR` (Wayland, PulseAudio/PipeWire) |
| **Strata Engine Dev (WSL2 / WSLg)**: [`.devcontainer/wslg`](.devcontainer/wslg/devcontainer.json) | Windows 10/11 + WSL2 | Mounts WSLg's sockets from `/mnt/wslg` |

On macOS, use a native toolchain (Option B), because a container cannot reach the Metal GPU.

> [!NOTE]
> **Native Linux, X11 sessions:** if the window fails to open with an X11 authorization error, allow local connections from your own user on the host with `xhost +SI:localuser:$(id -un)`. Wayland sessions don't need this.
>
> **GPU acceleration:** by default the container renders with Mesa's `lavapipe` (CPU) Vulkan driver. To use an AMD/Intel GPU on native Linux, uncomment the `runArgs` line in [`.devcontainer/linux/devcontainer.json`](.devcontainer/linux/devcontainer.json) and set the `render` group ID as its comment describes.

### Option B: Native toolchain

```sh
git clone https://github.com/Jacques-Murray/strata-engine.git
cd strata-engine
cargo build --workspace
cargo test --workspace
```

## Running the examples

```sh
# Phase 1: window and fixed-timestep loop. The clear colour pulses, driven by 60 Hz ticks.
cargo run -p phase1_window

# Phase 2: 2,500 rotating, alpha-blended sprites from one procedural atlas,
# drawn in a single batched draw call under a panning, zooming camera.
cargo run -p phase2_sprites --release

# Phase 3: an ECS-driven scene. Steer a ship, fire orbs, plug in a gamepad for a second ship.
cargo run -p phase3_ecs_input --release

# Phase 4: bouncing balls and crates with impact sounds panned around the player.
cargo run -p phase4_physics_audio --release
cargo run -p phase4_physics_audio --release -- --null-audio   # force silence

# Phase 5: a level loaded from a .ron scene, hot-reloaded textures, shader and level,
# and the F12 editor overlay. Debug build, so the asset watcher runs.
cargo run -p phase5_editor
cargo run -p phase5_editor -- --editor        # start with the editor open
cargo run -p phase5_editor -- --poll-assets   # poll for file changes (see Troubleshooting)

# Phase 6: a glTF model, PBR materials and moving lights over a field of instanced,
# frustum-culled meshes, with orbit and fly cameras.
cargo run -p phase6_3d_scene --release
cargo run -p phase6_3d_scene --release -- --editor   # start with the editor open
cargo run -p phase6_3d_scene -- --write-model        # regenerate assets/models/beacon.glb
```

Phase 3 controls:

| Input | Action |
| :--- | :--- |
| <kbd>W</kbd><kbd>A</kbd><kbd>S</kbd><kbd>D</kbd> or arrow keys | Move the keyboard ship |
| <kbd>Space</kbd> or <kbd>Enter</kbd> | Fire orbs |
| Left click | Burst of orbs at the cursor |
| Mouse wheel | Zoom the camera |
| Gamepad left stick | Move that gamepad's ship (one ship per connected pad) |
| Gamepad South button or right trigger | Fire |
| <kbd>Esc</kbd> | Quit |

Phase 4 controls:

| Input | Action |
| :--- | :--- |
| <kbd>A</kbd>/<kbd>D</kbd> or left/right arrows | Run |
| <kbd>Space</kbd>, <kbd>W</kbd> or up arrow | Jump (when a downward raycast finds ground) |
| Left / right click | Drop a ball / a crate at the cursor |
| <kbd>M</kbd> | Toggle the music |
| Gamepad left stick or D-pad, South button | Run, jump |
| <kbd>Esc</kbd> | Quit |

Impacts are louder the harder they hit, and they are panned and attenuated relative to the player, who carries the `AudioListener`. The glowing orb hums through a looping `AudioEmitter`: walk past it to hear it move from one ear to the other.

Phase 5 controls:

| Input | Action |
| :--- | :--- |
| <kbd>F12</kbd> | Open or close the editor overlay |
| <kbd>F5</kbd> | Save the world to `assets/scenes/saved.ron` |
| <kbd>F9</kbd> | Replace the level with `assets/scenes/saved.ron` |
| <kbd>A</kbd>/<kbd>D</kbd> or left/right arrows, <kbd>Space</kbd> | Run, jump |
| Left click | Drop a crate at the cursor |
| <kbd>Esc</kbd> | Quit |

Phase 6 controls:

| Input | Action |
| :--- | :--- |
| Left drag | Orbit around the target (orbit mode); look around (fly mode) |
| Right or middle drag | Pan the orbit target |
| Mouse wheel | Zoom |
| <kbd>Tab</kbd> | Switch between orbit and fly mode |
| <kbd>W</kbd><kbd>A</kbd><kbd>S</kbd><kbd>D</kbd>, <kbd>Q</kbd>/<kbd>E</kbd>, <kbd>Shift</kbd> | Fly forward, back and sideways, down and up, faster |
| <kbd>Space</kbd> | Pause or resume the orbiting lights |
| <kbd>F12</kbd> | Open or close the editor overlay |
| <kbd>Esc</kbd> | Quit |

The centrepiece is [`assets/models/beacon.glb`](examples/phase6_3d_scene/assets/models), which the example generates itself (so the repository carries no third-party art): normal-mapped stone with packed occlusion/roughness/metallic, brushed bronze, a glowing lamp, and a mirrored fin. In front of it, two rows of spheres show roughness from 0.05 to 1, dielectric and metal; three coloured point lights circle them. In the editor, select a light or a sphere and change its colour, intensity or transform. The Diagnostics panel counts the meshes drawn and culled: most of the field is outside the view from any one spot, and its 570-odd props draw in about a dozen instanced calls.

In the Phase 5 editor, select the player (or any entity) in the Hierarchy and drag a `Transform2D` value in the Inspector: the sprite moves in the same frame. While the demo runs, edit and save files under [`examples/phase5_editor/assets`](examples/phase5_editor/assets): a texture in `textures/`, the sprite shader `shaders/sprite.wgsl` (try a mistake: it is reported and the old shader keeps drawing), or the level `scenes/level.ron`, which respawns.

Logging uses [`env_logger`](https://docs.rs/env_logger) with `info` as the default level. Adjust it with `RUST_LOG`:

```sh
RUST_LOG=debug cargo run -p phase2_sprites
RUST_LOG=info,wgpu_core=warn,wgpu_hal=warn cargo run -p phase2_sprites   # quieter wgpu
```

### Troubleshooting

| Symptom | Fix |
| :--- | :--- |
| Under WSLg, the window intermittently fails to appear | Wayland under WSLg can be unreliable. Force X11 with `WAYLAND_DISPLAY= cargo run -p phase1_window`. |
| Hot reload does nothing when files change | Some file systems never report changes: a Windows drive seen from WSL (`/mnt/c`, or a Dev Container bind mount of one), network shares. Poll instead with `AssetServer::poll_for_changes` (`--poll-assets` in `phase5_editor`). |
| `No suitable GPU adapter found` | Check that a Vulkan driver is installed (`vulkaninfo --summary`). In containers, `mesa-vulkan-drivers` provides the `lavapipe` software fallback. |
| Very low frame rate in the container | You are probably on `lavapipe` (CPU rendering). Pass the host GPU through (`/dev/dri`) or run natively. |

## Writing a game

A game implements the `GameLogic` trait. `strata_app` owns the window, the event loop and the GPU. It calls your hooks with a `Renderer2D` frontend, which lets you create textures, move the camera and queue sprites without ever touching `wgpu` or `winit`.

```rust
use std::time::Duration;
use strata_app::strata_render::{SamplerFilter, Sprite, TextureId};
use strata_app::{EngineApp, EngineConfig, Renderer2D};
use strata_core::GameLogic;
use strata_core::math::Vec2;

#[derive(Default)]
struct MyGame {
    texture: Option<TextureId>,
    angle: f32,
}

impl GameLogic<Renderer2D<'_>> for MyGame {
    /// Called once, after the window and GPU are ready.
    fn on_init(&mut self, renderer: &mut Renderer2D<'_>) {
        let white_pixel = [255u8; 4];
        self.texture = renderer
            .create_texture_rgba8(1, 1, &white_pixel, SamplerFilter::Nearest, Some("white"))
            .ok();
    }

    /// Deterministic simulation: runs at exactly `fixed_tick_hz`, whatever the frame rate.
    fn on_fixed_update(&mut self, fixed_dt: Duration) {
        self.angle += fixed_dt.as_secs_f32();
    }

    /// Per-frame, variable-rate work (input, UI, camera smoothing).
    fn on_update(&mut self, _dt: Duration) {}

    /// Queue draw commands. `alpha` is the interpolation factor between fixed ticks.
    fn on_render(&mut self, renderer: &mut Renderer2D<'_>, _alpha: f64) {
        if let Some(texture) = self.texture {
            let mut sprite = Sprite::new(texture, Vec2::ZERO, Vec2::splat(128.0));
            sprite.rotation = self.angle;
            sprite.color = [0.4, 0.8, 1.0, 1.0];
            renderer.draw_sprite(sprite);
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::init();
    let config = EngineConfig {
        title: "My Strata Game".into(),
        fixed_tick_hz: 60.0,
    };
    EngineApp::new(config, MyGame::default())?.run()
}
```

Strata is not on crates.io yet. To try it from another project, use a git dependency:

```toml
[dependencies]
strata_app  = { git = "https://github.com/Jacques-Murray/strata-engine" }
strata_core = { git = "https://github.com/Jacques-Murray/strata-engine" }
env_logger  = "0.11"
```

### Using the ECS

With the `ecs` feature, `strata_app` provides `EcsApp`, which runs systems instead of `GameLogic` hooks. The engine inserts `InputState`, `FrameTime`, `FixedTime`, `Camera2D`, `SpriteQueue`, `ClearColor` and `AppExit` as resources.

```rust
use strata_app::ecs::{EcsApp, FixedTime, SpriteQueue};
use strata_app::strata_ecs::{Query, Res, ResMut, Stage};
use strata_app::strata_input::{InputState, KeyCode};
use strata_app::strata_render::{SamplerFilter, Sprite, TextureId};
use strata_app::EngineConfig;
use strata_core::math::Vec2;

/// A component.
struct Position(Vec2);
/// A resource, created once the GPU exists.
struct ShipTexture(TextureId);

/// FixedUpdate: deterministic movement.
fn movement(mut q: Query<&mut Position>, input: Res<InputState>, time: Res<FixedTime>) {
    let dx = match (input.key_pressed(KeyCode::A), input.key_pressed(KeyCode::D)) {
        (true, false) => -1.0,
        (false, true) => 1.0,
        _ => 0.0,
    };
    q.for_each(|p| p.0.x += dx * 200.0 * time.delta_secs());
}

/// Render: turn components into sprites.
fn draw(q: Query<&Position>, ship: Res<ShipTexture>, mut sprites: ResMut<SpriteQueue>) {
    for p in q.iter() {
        sprites.push(Sprite::new(ship.0, p.0, Vec2::splat(32.0)));
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = EcsApp::new(EngineConfig::default())?;
    app.world_mut().spawn((Position(Vec2::ZERO),));
    app.on_init(|world, renderer| {
        if let Ok(id) = renderer.create_texture_rgba8(1, 1, &[255; 4], SamplerFilter::Nearest, None) {
            world.insert_resource(ShipTexture(id));
        }
    });
    app.add_system(Stage::FixedUpdate, movement)?
        .add_system(Stage::Render, draw)?;
    app.run()
}
```

```toml
strata_app = { git = "https://github.com/Jacques-Murray/strata-engine", features = ["ecs"] }
```

A system whose parameters would alias (for example two `Query<&mut Position>`) is rejected by `add_system` with an error, never at run time. [`examples/phase3_ecs_input`](examples/phase3_ecs_input/src/main.rs) is a complete game written this way.

### Physics and audio

Enable the `physics` and `audio` features, then add the subsystems to an `EcsApp`:

```rust
use strata_app::ecs::EcsApp;
use strata_app::strata_audio::{AudioEngine, AudioListener, PlaySettings, SoundId};
use strata_app::strata_ecs::{Events, Res, ResMut, Stage, SystemError};
use strata_app::strata_physics::{Collider, CollisionEvent, CollisionPhase, RigidBody};
use strata_core::Transform2D;

struct Bonk(SoundId);

/// Update: a sound for every new contact, panned from where it happened.
fn bonk(hits: Res<Events<CollisionEvent>>, sound: Res<Bonk>, mut audio: ResMut<AudioEngine>) {
    for hit in hits.this_frame().filter(|h| h.phase == CollisionPhase::Started) {
        let volume = (hit.impulse / 500.0).min(1.0);
        audio.play_sfx_at(sound.0, hit.point.extend(0.0), PlaySettings::default().volume(volume));
    }
}

fn setup(app: &mut EcsApp, bonk_sound: SoundId) -> Result<(), SystemError> {
    app.add_physics()?; // physics_step in FixedUpdate, gravity, CollisionEvent buffer
    app.add_audio()?; // AudioEngine (or the null backend) + positional update in Last
    app.add_system(Stage::Update, bonk)?;
    app.world_mut().insert_resource(Bonk(bonk_sound));
    app.world_mut().spawn((
        Transform2D::from_xy(0.0, 200.0),
        RigidBody::dynamic(1.0),
        Collider::circle(12.0).with_restitution(0.7),
        AudioListener,
    ));
    Ok(())
}
```

Systems registered in `FixedUpdate` before `add_physics` run before each step (set velocities there), and those registered after it see the step's results. `Events::this_tick` gives fixed-tick systems only the current tick's events, so they stay deterministic. `Events::this_frame` gives frame systems everything sent during the frame, so a frame that ran several ticks misses nothing. `EcsApp::update(frame_delta)` runs a frame without a window, for tests and replays.

### Assets, scenes and the editor

Enable the `assets` and `editor` features (the editor needs Rust 1.95), and add `strata_ecs` as a direct dependency for `#[derive(Reflect)]`:

```rust
use strata_app::ecs::{EcsApp, engine_type_registry};
use strata_app::strata_assets::{AssetServer, Scene};
use strata_app::strata_render::SamplerFilter;
use strata_ecs::{Reflect, TypeRegistry};

#[derive(Debug, Clone, Reflect)]
struct Health {
    current: u32,
    max: u32,
}

fn setup(app: &mut EcsApp) -> Result<(), Box<dyn std::error::Error>> {
    // Registered components are saved in scenes and editable in the inspector.
    let mut registry: TypeRegistry = engine_type_registry(); // Transform2D, Sprite, physics
    registry.register::<Health>("Health")?;
    app.world_mut().insert_resource(registry);

    app.add_assets("assets")?; // AssetServer, hot reload in debug builds, AssetEvents
    app.add_editor(); // F12 overlay

    let server = app.world().resource::<AssetServer>().map(|s| s.clone()).ok_or("no server")?;
    let level = server.load::<Scene>("scenes/level.ron")?;
    app.world_mut().insert_resource(level); // a system spawns it once loaded
    app.on_init(move |_world, renderer| {
        // Ids are returned at once; the pixels arrive when decoded and on every reload.
        let _player = renderer.load_texture(&server, "textures/player.png", SamplerFilter::Nearest);
        let _ = renderer.load_sprite_shader(&server, "shaders/sprite.wgsl");
    });
    Ok(())
}
```

Once the handle is loaded, `level.get()` gives the `Scene`; `scene.spawn_into(world, &registry)` spawns it with entity references remapped, and `Scene::from_world(world, &registry).to_ron()` saves the current world. [`phase5_editor`](examples/phase5_editor/src/main.rs) does both, and respawns the level whenever its file changes.

### 3D scenes

`EcsApp::add_3d` turns on 3D drawing. Create meshes, materials and models once the GPU exists, then spawn entities with a `Transform3D` and a `MeshInstance` or `ModelInstance`, and light them with `DirectionalLight` and `PointLight` entities; the `Camera3D` resource is the viewpoint and the `AmbientLight` resource the light from everywhere else.

```rust
use strata_app::ecs::{EcsApp, Models};
use strata_app::strata_ecs::{ResMut, Stage};
use strata_app::strata_render::{
    Camera3D, DirectionalLight, GltfModel, Material, MeshData, MeshInstance, ModelInstance,
    OrbitController, PointLight,
};
use strata_core::Transform3D;
use strata_core::math::Vec3;

fn orbit(mut camera: ResMut<Camera3D>, mut rig: ResMut<OrbitController>) {
    rig.yaw += 0.002; // or feed it mouse drags: rig.rotate(delta), rig.zoom(lines)
    rig.apply(&mut camera);
}

fn setup(app: &mut EcsApp) -> Result<(), Box<dyn std::error::Error>> {
    app.add_3d()?; // Camera3D, AmbientLight, Models, and the systems that queue meshes and lights
    app.world_mut().insert_resource(OrbitController::default());
    app.add_system(Stage::Update, orbit)?;
    app.on_init(|world, renderer| {
        let cube = renderer.create_mesh(&MeshData::cuboid(Vec3::ONE)).unwrap();
        let gold = Material::color([1.0, 0.78, 0.34, 1.0]).with_metallic_roughness(1.0, 0.3);
        let gold = renderer.create_material(gold).unwrap();
        world.spawn((
            Transform3D::from_xyz(0.0, 0.5, 0.0),
            MeshInstance { mesh: cube, material: gold },
        ));

        // A glTF model (strata_app's `gltf` feature), drawn wherever an entity puts it.
        let gltf = GltfModel::load("assets/model.glb").unwrap();
        let model = renderer.create_model(&gltf).unwrap();
        let model = world.resource_mut::<Models>().unwrap().add(model);
        world.spawn((Transform3D::from_xyz(3.0, 0.0, 0.0), ModelInstance { model }));

        world.spawn((Transform3D::IDENTITY, DirectionalLight::default())); // the sun
        world.spawn((Transform3D::from_xyz(0.0, 3.0, 2.0), PointLight::default()));
    });
    Ok(())
}
```

Outside the ECS, `Renderer2D` offers the same: `set_camera3d`, `create_mesh`, `create_material`, `create_model`, `draw_mesh` (`model.draws(transform)` gives a model's meshes) and `lights_mut`. Meshes are drawn first, depth-tested and culled, and sprites on top.

Material textures must be in the right colour space: base colour and emissive maps are sRGB (`create_texture_rgba8`), normal, metallic-roughness and occlusion maps linear (`create_linear_texture_rgba8`). glTF models get this right by themselves.

### Frame lifecycle

```text
resumed ──► create window + RenderContext ──► GameLogic::on_init
   │
   └─► every frame (RedrawRequested):
         Clock::tick()                       clamped delta (≤ 250 ms)
         FixedTimestep::accumulate_and_step  0..N × on_fixed_update(fixed_dt)  → alpha
         on_update(frame_dt)
         on_render(renderer, alpha)          queue sprites, move camera
         SpriteBatcher::prepare()            sort, build vertices, merge texture runs
         RenderContext::render_scene()       acquire surface; 3D pass (cull, sort,
                                             1 instanced draw per material + mesh);
                                             2D pass, 1 draw per run; overlay; present
```

## Architecture

### Workspace layout

```text
strata-engine/
├── .devcontainer/          Reproducible Linux/Vulkan build-and-run container
├── Cargo.toml              Workspace dependencies, lints and shared package metadata
├── docs/SRS.md             Software Requirements Specification (authoritative design)
├── crates/
│   ├── strata_core/        Clock, FixedTimestep, GameLogic trait, transforms, math re-exports (no GPU)
│   ├── strata_ecs/         Entities, sparse-set storage, queries, systems, schedule, reflection (no GPU)
│   ├── strata_ecs_macros/  #[derive(Reflect)]
│   ├── strata_input/       Keyboard, mouse and gamepad state, action maps (no GPU)
│   ├── strata_physics/     Rigid bodies, colliders, contacts, raycasts (no GPU)
│   ├── strata_audio/       kira-backed sound effects, music, positional audio, null backend
│   ├── strata_assets/      Asset server, handles, hot reload, .ron scenes (no GPU)
│   ├── strata_render/      wgpu context, swapchain, WGSL shaders, 2D and 3D cameras, textures, sprite batching,
│   │                       meshes, depth buffer, culling, PBR materials and lights, glTF, GPU hot reload
│   ├── strata_editor/      egui overlay: hierarchy, inspector, diagnostics (Rust 1.95)
│   └── strata_app/         winit runner, Renderer2D, EcsApp + gilrs (features `ecs`, `physics`, `audio`, `assets`, `gltf`, `editor`)
└── examples/
    ├── phase1_window/
    ├── phase2_sprites/
    ├── phase3_ecs_input/
    ├── phase4_physics_audio/
    ├── phase5_editor/
    └── phase6_3d_scene/
```

### Crate responsibilities

| Crate | Responsibility | Key types |
| :--- | :--- | :--- |
| [`strata_core`](crates/strata_core) | Platform-agnostic timing, the game lifecycle contract, and 2D and 3D transforms. Depends only on `glam`. | `Clock`, `FixedTimestep`, `GameLogic<R>`, `Transform2D`, `Transform3D`, `math::*` |
| [`strata_ecs`](crates/strata_ecs) | Entity allocation, component and resource storage, queries, systems and the stage schedule; reflection and the type registry. | `World`, `Entity`, `Query`, `Res`, `ResMut`, `Commands`, `Schedule`, `Stage`, `Reflect`, `TypeRegistry` |
| [`strata_ecs_macros`](crates/strata_ecs_macros) | `#[derive(Reflect)]`, re-exported by `strata_ecs`. | `Reflect` (derive) |
| [`strata_input`](crates/strata_input) | Device-agnostic input state with per-phase transitions, and action maps. | `InputState`, `ActionMap`, `KeyCode`, `MouseButton`, `GamepadButton` |
| [`strata_physics`](crates/strata_physics) | Deterministic 2D rigid-body simulation run as an ECS system. | `RigidBody`, `Collider`, `PhysicsWorld`, `CollisionEvent`, `RayHit` |
| [`strata_audio`](crates/strata_audio) | Sound playback and spatialization over `kira`, with a null backend. | `AudioEngine`, `AudioEmitter`, `AudioListener`, `PlaySettings` |
| [`strata_assets`](crates/strata_assets) | Background asset loading with reference-counted handles, hot reload, and `.ron` scenes. | `AssetServer`, `Handle`, `AssetEvent`, `Scene`, `Image`, `Text` |
| [`strata_render`](crates/strata_render) | GPU device and surface lifetime, the sprite and mesh pipelines and WGSL shaders: the 3D camera and its controllers, meshes and tangents, the depth buffer, frustum culling and instancing, PBR materials and lights. With the `gltf` feature, `.gltf` and `.glb` models; with the `assets` feature, textures and the sprite shader load through `strata_assets` and reload on the GPU; `FrameOverlay` lets the editor draw over the scene. | `RenderContext`, `Camera2D`, `Camera3D`, `OrbitController`, `FlyController`, `SpriteBatcher`, `Sprite`, `MeshData`, `Material`, `MeshInstance`, `Lights`, `DirectionalLight`, `PointLight`, `GltfModel`, `Model`, `ModelInstance`, `FrameOverlay` |
| [`strata_editor`](crates/strata_editor) | The F12 editor overlay, with its own `egui` renderer on the engine's `wgpu`. | `Editor`, `FrameStats` |
| [`strata_app`](crates/strata_app) | OS event loop, wiring of the fixed timestep, and the renderer frontend handed to games. With the `ecs` feature, translates OS and `gilrs` events into `InputState` and drives the ECS schedule (`add_3d` for meshes, models and lights); `physics` and `audio` plug in Phase 4, `assets` and `editor` in Phase 5, `gltf` in Phase 6. | `EngineApp`, `EngineConfig`, `Renderer2D`, `EcsApp`, `MeshQueue`, `LightQueue`, `Models` |

### Dependency graph

Crates may depend only along the edges listed in [SRS §2.2.1](docs/SRS.md#221-dependency-graph-normative). Any other edge is a defect, and CI rejects it.

```text
strata_core    → glam, log                         (no winit, no wgpu)
strata_ecs     → strata_core, strata_ecs_macros    (no winit, no wgpu)
strata_input   → strata_core                       (no winit, no wgpu)
strata_physics → strata_core, strata_ecs           (no winit, no wgpu)
strata_audio   → strata_core, strata_ecs (+ kira)
strata_assets  → strata_core, strata_ecs (+ serde, ron, image, notify)   (no winit, no wgpu)
strata_render  → strata_core (+ wgpu, winit, image, bytemuck, pollster, bevy_mikktspace)
                 + strata_ecs                       (feature `ecs`)
                 + strata_assets                    (feature `assets`)
strata_editor  → strata_render, strata_ecs (+ egui, egui-winit)
strata_app     → strata_core, strata_render (+ winit, wgpu, pollster)
                 + strata_ecs, strata_input, gilrs  (feature `ecs`)
                 + strata_physics                   (feature `physics`)
                 + strata_audio                     (feature `audio`)
                 + strata_assets                    (feature `assets`)
                 + strata_editor                    (feature `editor`)
```

`GameLogic<R>` is generic over the renderer frontend `R`, which keeps `strata_core` free of graphics types: `strata_app` supplies `Renderer2D` as `R`.

## Design principles

- **Separation of concerns.** The headless crates (`strata_core`, `strata_ecs`, `strata_input`, `strata_physics` and `strata_assets`) never depend on `winit` or `wgpu`, so `cargo test` runs on a machine with no GPU.
- **Memory safety.** `unsafe` is forbidden workspace-wide, `strata_ecs` included. The SRS allows an exception there for type-erased storage, which would require `// SAFETY:` comments, tests and a passing `cargo miri test`; the current ECS does not need it.
- **Determinism.** Gameplay runs in fixed ticks with a deterministic system order, storage-order iteration (never `HashMap` order) and a seeded RNG. The guarantee covers the same binary on the same machine; cross-platform bit-exactness is not a goal.
- **No allocations in steady state.** Render loops reuse pre-allocated buffers (`Vec::clear`) and sort in place.
- **Graceful GPU recovery.** Every surface error is handled without a panic, and a lost GPU device is replaced: the renderer keeps CPU copies of texture pixels and mesh data and recreates every resource under the same id. Code that makes its own GPU resources from `RenderContext::device` should recreate them when `device_generation` changes, as the editor overlay does.
- **Each phase is runnable.** Every phase ends with an example binary that exercises what it introduced.

## Development workflow

Before you open a pull request, run the checks that [CI](.github/workflows/ci.yml) enforces ([SRS NFR-5.7](docs/SRS.md#53-maintainability--quality-assurance)):

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
```

Clippy runs with `all` and `pedantic` enabled at the workspace level. CI also runs the tests on Linux, Windows and macOS, builds the rustdoc with warnings as errors, checks the build on the MSRV (1.87, without the editor and the examples that use it) and those on Rust 1.95, and verifies that the headless crates never depend on `winit` or `wgpu`, checks every dependency edge against [SRS §2.2.1](docs/SRS.md#221-dependency-graph-normative) (`python3 scripts/check_dependency_graph.py`), runs `strata_ecs`'s tests under Miri, and checks that each headless crate keeps at least 80 % line coverage (`cargo llvm-cov`).

### Pinned dependency versions

| Crate | Version | Notes |
| :--- | :--- | :--- |
| `wgpu` | 31 | Sets the MSRV (1.87) |
| `winit` | 0.30 | `ApplicationHandler` API |
| `glam` | 0.34 | Projections from `glam::camera::rh::proj::directx` |
| `bytemuck` | 1.25 | `derive` feature |
| `image` | 0.25 | `png` + `jpeg` features only |
| `gilrs` | 0.11 | Gamepads; optional, behind `strata_app`'s `ecs` feature |
| `kira` | 0.12 | Audio; `cpal` backend, WAV (PCM) and Ogg Vorbis decoding only |
| `serde` / `ron` | 1.0 / 0.12 | `.ron` scene files |
| `notify` | 8.2 | Asset hot reload; optional (`strata_assets`' default `hot-reload` feature) |
| `syn` | 2.0 | `#[derive(Reflect)]` |
| `egui` / `egui-winit` | 0.38 | Editor overlay; needs Rust 1.95. Drawn by the editor's own renderer, since `egui-wgpu` targets `wgpu` 30 |
| `bevy_mikktspace` | 1.0 | `MikkTSpace` tangents for meshes; no dependencies, no `unsafe` |

The full table, including dependencies planned for later phases, is in [SRS §1.4.1](docs/SRS.md#141-package-versions). `Cargo.lock` is committed.

## Documentation

| Document | Contents |
| :--- | :--- |
| [docs/SRS.md](docs/SRS.md) | Software Requirements Specification: architecture, requirements per phase, NFRs, acceptance criteria |
| [CONTRIBUTING.md](CONTRIBUTING.md) | How to set up, make changes and submit pull requests |
| [CHANGELOG.md](CHANGELOG.md) | Notable changes per release |
| [SECURITY.md](SECURITY.md) | How to report a vulnerability privately |
| [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) | Community standards |

Generate the API docs locally with `cargo doc --workspace --no-deps --open`.

## Contributing

Contributions are welcome: bug reports, documentation fixes, tests, and work on upcoming phases. Read [CONTRIBUTING.md](CONTRIBUTING.md) first. For anything larger than a small fix, open an issue to discuss it before you start, so the work lines up with the [SRS](docs/SRS.md) and the current phase.

All participants are expected to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## License

Strata Engine is dual-licensed under either of

- **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- **MIT License** ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion in the work, as defined in the Apache-2.0 license, shall be dual-licensed as above, without any additional terms or conditions.

## Acknowledgements

Strata stands on the shoulders of the Rust graphics and gamedev ecosystem, in particular [`wgpu`](https://github.com/gfx-rs/wgpu), [`winit`](https://github.com/rust-windowing/winit), [`glam`](https://github.com/bitshifter/glam-rs), [`bytemuck`](https://github.com/Lokathor/bytemuck) and [`image`](https://github.com/image-rs/image).
