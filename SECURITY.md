# Security Policy

## Supported versions

Strata Engine is in early development and has no stable release yet. Security fixes are applied only to the `main` branch.

| Version | Supported |
| :--- | :---: |
| `main` | ✅ |
| Anything else | ❌ |

## Reporting a vulnerability

**Do not report security vulnerabilities through public GitHub issues, discussions or pull requests.**

Report them privately with GitHub's [private vulnerability reporting](https://github.com/Jacques-Murray/strata-engine/security/advisories/new) ("Report a vulnerability" on the repository's **Security** tab).

Please include:

- A description of the issue and its potential impact.
- The affected crate(s) and commit hash.
- Steps to reproduce: a minimal example, a crafted asset file, or a test case.
- Any suggested fix or mitigation, if you have one.

## What to expect

- **Acknowledgement** within 7 days.
- An **initial assessment** (whether we accept the report and how severe it is) within 14 days.
- **Coordinated disclosure.** We'll agree on a disclosure date with you. Once a fix is available, we'll publish a GitHub Security Advisory crediting you, unless you prefer to stay anonymous.

This is a volunteer-maintained project, so timelines are best-effort.

## Scope

Examples of issues we're interested in:

- Memory-safety violations reachable from safe public APIs, including any future `unsafe` code in `strata_ecs`.
- Crashes, hangs or unbounded memory use when loading untrusted assets (images today; scenes, glTF and audio in later phases).
- Path traversal or arbitrary file access through the asset server or scene loader (later phases).

Vulnerabilities in third-party dependencies (`wgpu`, `winit`, `image` and so on) should be reported upstream. Let us know as well if Strata needs to bump a version or change how it uses the dependency.
