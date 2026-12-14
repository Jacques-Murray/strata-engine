# Contributing to Strata Engine

Thank you for your interest in improving Strata. This guide explains how to set up the project, what a good contribution looks like, and how changes are reviewed.

By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Ways to contribute

- **Report bugs** with the [bug report template](https://github.com/Jacques-Murray/strata-engine/issues/new?template=bug_report.yml). Include your OS, GPU, backend and logs.
- **Suggest features** with the [feature request template](https://github.com/Jacques-Murray/strata-engine/issues/new?template=feature_request.yml). Say which SRS phase or requirement the feature relates to, if any.
- **Improve documentation:** rustdoc comments, the README, or clarifications to the [SRS](docs/SRS.md).
- **Add tests**, especially for the headless crates (`strata_core`, `strata_ecs`, `strata_input`, `strata_physics` and `strata_assets`), which target ≥ 80 % line coverage.
- **Implement features** from the current or next phase of the [roadmap](README.md#roadmap).

For anything bigger than a small fix, **open an issue first** so we can agree on the approach. Strata follows a written specification, and a quick discussion avoids work that conflicts with it.

## Development setup

Follow [Getting started](README.md#getting-started) in the README. In short:

```sh
git clone https://github.com/Jacques-Murray/strata-engine.git
cd strata-engine
cargo build --workspace
cargo test --workspace
cargo run -p phase2_sprites --release   # smoke-test that rendering works
```

The [Dev Container](.devcontainer/) gives you a reproducible Linux + Vulkan environment.

## Making a change

1. **Fork** the repository and create a branch from `main` with a descriptive name, such as `fix/surface-lost-loop` or `phase3/sparse-set-storage`.
2. **Keep the change focused.** One logical change per pull request is easier to review and to revert.
3. **Write or update tests.** Bug fixes should include a test that fails without the fix.
4. **Document public items.** Every `pub` type and function gets a rustdoc comment. Fallible functions need an `# Errors` section (Clippy `pedantic` enforces this).
5. **Run the checks locally** (below).
6. **Update [CHANGELOG.md](CHANGELOG.md)** under `[Unreleased]` if users will notice the change.
7. **Open a pull request** and fill in the template.

### Required checks

[CI](.github/workflows/ci.yml) runs the following on every pull request, and a PR cannot merge unless they pass. Run them locally before you push:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
```

CI also builds the docs with warnings denied (`RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`), checks the build on the MSRV without the editor (`cargo +1.87 check --workspace --exclude strata_editor --exclude phase5_editor --exclude phase6_3d_scene --all-targets --features strata_app/physics,strata_app/audio,strata_app/assets`) and the editor on Rust 1.95 (`cargo +1.95 check -p strata_editor -p strata_app -p phase5_editor -p phase6_3d_scene --all-targets --all-features`), runs the tests on Windows and macOS, runs `cargo +nightly miri test -p strata_ecs` (install it with `rustup toolchain install nightly --component miri`), checks the dependency graph (`python3 scripts/check_dependency_graph.py`), and checks that each headless crate keeps at least 80 % line coverage (`cargo llvm-cov -p <crate> --fail-under-lines 80`; install it with `cargo install cargo-llvm-cov` and `rustup component add llvm-tools-preview`). Only the editor and the examples that use it may use Rust newer than 1.87 (for example let chains).

## Engineering rules

These rules come from the [SRS](docs/SRS.md). Reviewers will check them.

### Architecture and dependencies

- **Respect the dependency graph** ([SRS §2.2.1](docs/SRS.md#221-dependency-graph-normative)). In particular, `strata_core`, `strata_ecs`, `strata_input`, `strata_physics` and `strata_assets` **must not** depend on `winit` or `wgpu`. If a change seems to need a new edge between crates, raise it in an issue first. Any new dependency, external ones included, must be added to the §2.2.1 block; `python3 scripts/check_dependency_graph.py` (run in CI) fails otherwise.
- **Add dependencies through `[workspace.dependencies]`** in the root `Cargo.toml`, and reference them with `{ workspace = true }`. When you add or bump a dependency, update the version table in [SRS §1.4.1](docs/SRS.md#141-package-versions). If it raises the MSRV, update `rust-version` too.
- **Prefer existing crates in the stack** to new ones. Every new dependency adds compile time and maintenance.

### Safety

- `unsafe` is **forbidden** in every crate (`#![forbid(unsafe_code)]` plus the workspace lint).
- The SRS allows one exception, in `strata_ecs` (type-erased storage and disjoint queries), but the current ECS is fully safe. If `unsafe` is ever added there, every `unsafe` block needs a `// SAFETY:` comment and test coverage, and it must pass `cargo miri test -p strata_ecs`.

### Determinism

Code that runs inside `on_fixed_update` (and, later, the ECS `FixedUpdate` stage) must be deterministic for the same binary on the same machine ([SRS §2.5](docs/SRS.md#25-design-and-implementation-constraints)):

- Never iterate a `HashMap`/`HashSet` where order affects results.
- Use the engine's seeded RNG, never thread-local or OS randomness.
- Don't read wall-clock time in simulation code. Use the `fixed_dt` you are given.

### Performance

- Render and simulation hot paths must not allocate in steady state ([NFR-5.3](docs/SRS.md#51-performance-requirements)). Reuse buffers with `Vec::clear()` and prefer in-place, allocation-free sorts.
- Changes to the sprite batcher or frame loop should not regress the 10,000-sprite target ([NFR-5.1](docs/SRS.md#51-performance-requirements)).

### Error handling

- Library code does not `panic!` on recoverable conditions. Return a `Result`, or log with `log::warn!`/`log::error!` and degrade gracefully (for example, skip the frame).
- GPU surface outcomes follow the table in [FR-1.5](docs/SRS.md#312-functional-requirements).

### Style

- `rustfmt` defaults; don't hand-format around it.
- Clippy `all` + `pedantic` are on. If you need to silence a lint, scope `#[allow(...)]` as narrowly as possible and add a comment explaining why. See the existing `cast_possible_truncation` allowances for examples.
- Comments explain *why*. When code implements a requirement, cite it (`// FR-2.5: ...`).

## Commit messages

- Write in the imperative mood: "Add sparse-set storage", not "Added".
- Keep the summary line to about 72 characters, then leave a blank line before the body.
- Use the body to explain *what* changed and *why*, and reference issues (`Fixes #12`) where relevant.

## Pull request review

- A maintainer reviews every PR. Expect questions: they are about the code, not about you.
- PRs are usually squash-merged, so the PR title becomes the commit message.
- If a PR stalls for more than a couple of weeks without activity, it may be closed. You're welcome to reopen it.

## Changes to the specification

[docs/SRS.md](docs/SRS.md) is the authoritative design. If your change alters a requirement, update the SRS in the same PR: bump its document version and add a row to its revision history.

## Licensing of contributions

Strata Engine is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion in the work, as defined in the Apache-2.0 license, shall be dual-licensed as above, without any additional terms or conditions.
