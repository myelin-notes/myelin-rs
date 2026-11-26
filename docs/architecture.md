# Architecture

## Crates

| Crate | Owns | May depend on |
|---|---|---|
| `core` (package `myelin-core`) | All application logic and data: document, layers, strokes, camera, input handling, save/load. No UI, no GPU. | none of ours |
| `ui` | Shared components and styling. | `core` |
| `editor` | The canvas editor view: turns input into `core` calls and draws `core`'s state on the GPU. | `core`, `ui` |
| `client` | The app: window, platform entry points, every screen. Hosts `editor`. | all |

Platform crates (gpui, wgpu, `mobl-adapter`) sit outside these rules, but `core` uses none of them. `core` is packaged as `myelin-core` because a crate named `core` would shadow Rust's built-in one.

## Rules

- Every app capability can be tested by calling `core` alone. UI tests are never needed to prove behaviour.
- Tests live in each crate's `tests/` directory, not in source files. Test logic that can break, not constant values.
- Comment only what the code can't say. Full rule in `CLAUDE.md`.

## Document and ink

- The document is a yrs (Yjs CRDT) doc. Saving writes its encoded state; live sync will exchange its updates and let the CRDT resolve conflicts.
- Schema: root map `layers`, layer id → `{ order: f64, visible: bool, strokes: [binary] }`. `order` is a fractional index, so moving a layer never moves its strokes.
- A stroke is one binary value: its full-detail points, packed 8 bytes each (position, radius, colour). Strokes never change after commit; editing one means deleting and re-inserting it.
- Render data lives in `editor` and is derived from the document. For each layer, `editor` builds zoom levels (LOD) and culling chunks from newly appended strokes and uploads them to that layer's GPU buffers. It rebuilds them from the document after any change other than an append, or after a GPU loss.
- The camera lives in `core`, because input is mapped through it and app actions (jump to a page or search hit) move it. Rendering only reads it.
- Layers draw bottom to top and hidden ones are skipped. The stroke being drawn appears at the active layer's depth.
