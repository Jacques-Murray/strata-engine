## Summary

<!-- What does this PR change and why? Link related issues (e.g. "Fixes #12"). -->

## Related requirements

<!-- SRS phase / requirement IDs this implements or affects, e.g. "Phase 3, FR-3.2". Write "n/a" if none. -->

## How was this tested?

<!-- New/updated unit tests, examples you ran, platforms/GPUs you checked on. -->

## Checklist

- [ ] `cargo fmt --all --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test --workspace` passes
- [ ] New public items have rustdoc comments (with `# Errors` / `# Panics` where applicable)
- [ ] No new `unsafe` (or it is in `strata_ecs` with `// SAFETY:` comments and Miri coverage)
- [ ] No new dependency edges outside [SRS §2.2.1](https://github.com/Jacques-Murray/strata-engine/blob/main/docs/SRS.md#221-dependency-graph-normative)
- [ ] `CHANGELOG.md` updated under `[Unreleased]` (if user-visible)
- [ ] `docs/SRS.md` updated (if a requirement changed)
