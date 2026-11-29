# Architecture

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

## Document and ink

- The document is a yrs (Yjs CRDT) doc. Saving writes its encoded state; live sync will exchange its updates and let the CRDT resolve conflicts.
- Schema: root map `layers`, layer id → `{ order: f64, visible: bool, strokes: [binary] }`. `order` is a fractional index, so moving a layer never moves its strokes.
- An element is a stroke or a block (text, LaTeX, PDF). They are stored differently (strokes as packed binary for speed, blocks as maps) but share one API on `Document`: `ElementHandle { Stroke { layer, index } | Block(BlockId) }`, `bounds`, `set_rect`, `remove`, `hit`. Rects are always `[x, y, w, h]` in world units.
- A stroke is one binary value: its full-detail points, packed 8 bytes each (position, radius, colour). Strokes never change after commit; editing one means deleting and re-inserting it.
- `Document::apply_update` patches the caches from a deep observer on the root map (remote-origin transactions only): stroke appends and deletes go to the layer's bounds and `removed` log, changed blocks and layer fields are reparsed alone, and a layer is rebuilt (new `Layer::epoch`) only when it is added, replaced, or gets a stroke inserted below existing ones. `Document::epoch` bumps whenever remote changes shift stroke indices, which invalidates stroke handles.
- Render data lives in `editor` and is derived from the document. For each layer, `editor` builds zoom levels (LOD) and culling chunks from newly appended strokes and uploads them to that layer's GPU buffers. It rebuilds a layer's data when that layer's `Layer::epoch` changes, or after a GPU loss.
- `Camera` is a `core` type, but `editor`'s `Session` owns the instance: input is mapped through it and app actions (jump to a page or search hit) move it. Rendering only reads it.
- Layers draw bottom to top and hidden ones are skipped. The stroke being drawn appears at the active layer's depth.
- Select taps (`Document::hit`) pick a single stroke (ink above blocks in the same layer); a drag or resize is transient in `Session` and commits as `Document::set_rect`, which for a stroke translates and uniformly scales its points (`stroke::remap`, radius scaled) then removes + re-adds it on the same layer, returning the new handle. `Layer` keeps per-entry stroke bounds and an append-only `removed` log (local and remote); `editor` applies removals by zeroing that stroke's records (no rebuild) and only rebuilds a layer when its epoch changes.

## Blocks

- Schema: each layer map also holds `blocks`: block id → `{ kind, x, y, w, h, ... }` in world units. `kind` is `text` (`text`, `size`, `color`), `latex` (`src`, `color`), `pdf` (`blob` id, `pages`: packed f32 [w,h] per page in PDF points) or `page` (`name`, `preset`: `letter`/`a4`/empty, `page_h`, `margin`, `layout`: `vertical`/`continuous`, `page_numbers`, and `text`, a nested yrs Text holding the markdown source). A page's `w` is its page width and `h` follows its page count; the Text is edited only by `Document::edit_page_text` (a utf8 byte range replace, so concurrent edits merge) and the deep observer reparses the block when it changes. `Document::set_kind` keeps a page's text. `color` 0 is the theme ink, 1..=8 the stroke palette. Ids are `{client_id:x}-{counter}`; ids sort by counter, which is the z-order within a layer. Blocks live inside their layer, so removing a layer removes them. Malformed remote entries are skipped on load.
- `Document` caches blocks per layer and bumps `blocks_rev` on any block change; render code compares that number instead of diffing content.
- Blobs (PDF bytes) live in `Document::blobs`, in memory only until save/load lands.
- `Session::pointer` routes mouse and Apple Pencil input by `Tool` (Pen, Select, Text, Latex, Page); touch stays pan/zoom. Select drags and resizes (strokes included; text and page frames resize width only, the rest keep aspect; a preset page in vertical layout has no resize handle, and resizing any other preset page drops its preset) keep one transient `Drag` rect, read through `Session::rect` / `block_rect` / `selected_rect`, and write the document once on release.
- Draw order: layers bottom to top; within a layer, blocks in id order (each text block's glyphs drawn with it), then ink. Hit-testing is top layer first, strokes, then later blocks above earlier. Hidden layers are skipped; blocks are culled by AABB each frame.

## Editor block modules

`editor/src/blocks/{text,latex,pdf,page}` each own one block kind and are owned by `Gpu`. `view.rs` and `render.rs` hold every call site, so a module only edits its own file (or a subdirectory).

- `new(&Init)`: build pipelines or fonts.
- `prepare(&mut PrepareCtx)`: called for each run of consecutive same-kind visible, culled blocks in a layer (drag override applied), so several times per layer per frame; per-frame state (budgets, eviction, TTLs) lives in `end_frame`, called once after the layer loop. Push `Quad`s in draw order (`QuadSrc::Glyph` quads sample the text atlas); request textures from `TextureCache`.
- `overlay(doc, session, window, cx)`: editing UI for `session.editing` when it is this kind, else `None`. Overlay coordinates are window coordinates, the same space as the camera.
- `PdfRenderer::import`: prompts for a file, adds a block; the Import PDF button calls it.
- Resizing the block to its measured size is `Document::set_rect`, only when the size changed.

`TextureCache` is shared: `request(key, bucket, job)` runs `job` on the background executor (2 jobs at a time, newest first, queued jobs none of whose textures are requested again next frame are dropped); `request_group(keys, job)` makes one job for all missing textures in `keys`, so a PDF page view (base + visible tiles) renders, and decodes its images, once; `best(key, bucket)` returns the exact bucket or the nearest one. Entries are evicted least recently used under a byte budget and never while used in the current frame.

## Page frames

`blocks/page/` renders a page block's markdown as paginated pages on the canvas.

- `markdown` parses the source with pulldown-cmark into `Para`s (stripped text, style runs, list marker, indent, margins) and keeps a rendered-offset to source-offset map. Tables render as plain ` | ` rows. Page break is the line `<!-- pagebreak -->`, as in the TS app.
- `layout` shapes each paragraph through the `Shaper` trait (gpui in the app, a fake in tests), runs `paginate`, and returns `Laid`: lines with frame-space positions, band (page, or a page-high slice of a continuous frame), source byte range and glyph runs with their own source ranges. The next phase's caret and selection hit-testing reads these.
- `paginate` is pure: block gaps and line heights in, page and y per line out. Lines break across pages; a block whose first line does not fit moves whole; headings stay with the next block's first line; a line taller than a page spans pages; a page break forces a new page unless already at the top; continuous layout never breaks.
- Glyph quads come from the text module's atlas (`text::Glyphs::quad`), so pages and text blocks share one atlas, raster budget and eviction. Layouts are cached per block by a signature of the text and geometry; quads are cached per band, relative to the frame, and only visible bands are built and drawn.
- Page height follows the layout (`Laid::height`), written back with `Document::set_rect` like text blocks.
- Editing is a raw-markdown `text_area` over the frame; its edits become minimal range replaces on the yrs Text (`edit::diff`), and remote changes re-emplace the box with the caret mapped through the same diff.
