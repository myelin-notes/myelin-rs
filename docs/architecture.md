# Architecture

These are the core rules. DO NOT KEEP EDITING THIS FILE.

## Crates

| Crate | Owns | May depend on |
|---|---|---|
| `core` (package `myelin-core`) | Data and world-space logic: document, layers, strokes, blocks, hit-testing, the camera type, save/load, the local repository (node metadata, media, versions) over a `Storage` trait. No input handling, no per-user state, no UI, no GPU. | none of ours |
| `ui` | Shared components and styling. | `core` |
| `editor` | The canvas editor view: `Session` (camera, tool, selection, gestures; gpui-free) turns input into `core` calls, and the view draws `core`'s state on the GPU. | `core`, `ui` |
| `client` | The app: window, platform entry points, every screen. Hosts `editor`. | all |

Platform crates (gpui, wgpu, `platform-adapter`) sit outside these rules, but `core` uses none of them. `core` is packaged as `myelin-core` because a crate named `core` would shadow Rust's built-in one.

## Rules

- Every app capability can be tested by calling `core` and `editor`'s gpui-free `Session`. UI tests are never needed to prove behaviour.
- UI is tested headless, in code, through the accessibility tree: no MCP server, no screenshots read by the agent. `ui::testing::Harness` (feature `test-support`) opens a view in a headless window; a test finds controls by a11y id or label, clicks, hovers, sets slider values, then asserts on state, bounds or a golden. A missed lookup panics with just the similar nodes, so the agent never walks the tree.
- Every interactive control must carry an a11y role, a stable id and a label. `ui::named` does this for `ui` components, and icon-only ones take a label argument so it can't be left out. An unlabeled control can't be tested or read by a screen reader.
- UI test binaries set `harness = false` and call `ui::testing::run`, because macOS creates its platform on the main thread only. Goldens live in `tests/goldens/`, are compared over an explicit region (mask out live readouts), and are rewritten with `UPDATE_GOLDENS=1`; open one only when it fails.
- Tests live in each crate's `tests/` directory, not in source files. Test logic that can break, not constant values.
- Comment only what the code can't say. Full rule in `CLAUDE.md`.
