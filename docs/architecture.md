# Architecture

These are the core rules. DO NOT KEEP EDITING THIS FILE.

## Crates

| Crate | Owns | May depend on |
|---|---|---|
| `core` (package `myelin-core`) | Data and world-space logic: document, layers, strokes, blocks, hit-testing, the camera type, save/load. No input handling, no per-user state, no UI, no GPU. | none of ours |
| `ui` | Shared components and styling. | `core` |
| `editor` | The canvas editor view: `Session` (camera, tool, selection, gestures; gpui-free) turns input into `core` calls, and the view draws `core`'s state on the GPU. | `core`, `ui` |
| `client` | The app: window, platform entry points, every screen. Hosts `editor`. | all |

Platform crates (gpui, wgpu, `mobl-adapter`) sit outside these rules, but `core` uses none of them. `core` is packaged as `myelin-core` because a crate named `core` would shadow Rust's built-in one.

## Rules

- Every app capability can be tested by calling `core` and `editor`'s gpui-free `Session`. UI tests are never needed to prove behaviour.
- Tests live in each crate's `tests/` directory, not in source files. Test logic that can break, not constant values.
- Comment only what the code can't say. Full rule in `CLAUDE.md`.
