# Canvas field parity

Unresolved entries are blockers. Paths refer to Tauri ceb5b5f5 and Rust abbee1b with working-tree updates through D17. No field has approval for removal.

## Document, identity and geometry

Tauri sources under packages/editor/src include ydoc-manager.ts, canvas-document-binding.ts, elements/{element-type,drawable-element,stroke-element}.ts and clipboard/drawable-canvas-adapter.ts. Rust sources under crates/core/src include doc.rs, block.rs, anchor.rs and stroke.rs.

| Tauri fields | Rust representation | Classification and risk |
|---|---|---|
| elements array, type 0 through 9 | layers with separate blocks and strokes | Different structure. Unresolved admission and unknown kinds. The snapshot header excludes unmarked snapshots. No legacy update ingestion. |
| uuid | UUIDv4 for new objects, binary UUID prefix for free strokes | Direct identity for valid source UUIDs. Duplication and external addressing remain open. An array index changes on deletion. |
| zOrder, array index, type | layerOrder, layer placement token and mixed element markers | D12 preserves the background band per layer. For conversion, follow canvas-document-binding.ts rebuildElementOrderFromYDoc and elements/element-type.ts isBackgroundElement. Sort PDFs and page frames first, then finite order with array index fallback and tie break. Preserve the evaluated sequence rather than assigning raw fractional ranks as integers. D13 encodes the final order with implicit stroke positions and explicit block references. No durable group ID found in editor writers. |
| offsetX, offsetY, scaleX, scaleY, rotation | block rectangle or sparse strokeOffsets plus local geometry | Unresolved. Scale local coordinates independently, rotate around local zero in radians, then translate. Bounding boxes alone lose flips and orientation. |
| locked | layer visible is a separate property | Unresolved. A hidden layer and a locked drawable have different behavior. |
| points, hasPressure, simulatePressure, stabilization | simplified points with radii | Unresolved. Tauri stores a flat atomic sequence of x, y and pressure triples. Neither pressure nor original samples can be recovered from committed radii. |
| color, size, dashed | palette index, highlight bit, radius and continuation | Unresolved. Preserve custom colors and authored style. Dash gaps alone cannot recover source geometry or dashed intent. |

The baseline packs x and y as signed 22-bit integers at 1/16 world unit, range −131072 through 131071.9375. Word one adds 10 radius bits, maximum 63.9375. Word two adds color in bits 22–29 and continuation in bit 30. Native casts leave byte order implicit. In crates/core/src/doc/strokes.rs, sparse palette edits and translations leave membership and stacking intact. Geometry replacement preserves UUID and placement.

Tauri tools/eraser-tool.ts retains the UUID of the first surviving piece and creates independently editable neighbors. Free ink in session/eraser.rs now follows this rule. Preserve existing separate UUIDs when converting previously split drawings. D8 merges simultaneous cuts using source intervals. D9–10 resolve superseded boundaries as aliases for free ink. Pending work includes shared reserved gaps for page-relative fragments, rotation and scale inheritance.

## Standalone text and page content

Paths here use Tauri `packages/editor/src` and Rust `crates/core/src`. Status describes the audited baseline. A mapping describes the content a future conversion must preserve.

### Text boxes

Sources include `elements/text/element.ts` (getYMapProps, bindToYMap, editable), `elements/text/rich-text.ts` and Rust `block.rs`.

| Tauri fields | Rust representation and status |
|---|---|
| text | Direct for plain text in BlockKind::Text.text. Derived from valid richText, fallback for absent or invalid JSON. Preserve malformed originals for recovery. |
| richText.doc with text and hardBreak | Unresolved. Tauri stores atomic ProseMirror JSON. Newlines recover breaks in plain text but lose mark boundaries. Rust stores an atomic string, so concurrent string replacements compete. |
| color, fontSize, fontFamily, bold, italic | Different for color and size (packed color and size). Unresolved family and base emphasis. |
| richText textStyle.color, fontSize, fontFamily, bold, italic | Unresolved. Null inherits the box style. Explicit false can disable inherited emphasis. Flattening to effective styles loses later inheritance. |
| boxWidth, boxHeight | Different via rectangle w,h subject to transform semantics. Preserve unscaled dimensions and verify zero or automatic sizing separately. |
| editable, editing, wrapped lines | Constant capability, transient focus and derived layout respectively. No persisted editable or wrapping switch in this writer. Width and scale affect wrapping. |

### Frames and ProseMirror

Sources include `ydoc-manager.ts`, `elements/page-frame-element.ts`, `elements/page-frame-constants.ts`, `page-frame/{content-format,line-spacing,pm/schema}.ts` and Rust `block.rs`, `node.rs`, `table.rs`.

| Tauri fields | Rust representation and status |
|---|---|
| displayName, pageWidth, pageHeight, pageMargin, showPageNumbers | Different via name, rect.w, page_h, margin, page_numbers. Default custom dimensions 680 × 880 CSS px with margin 48. Frame content height differs from paper height. |
| pagePreset, pageLayout | Different via preset (letter 816 × 1056, a4 794 × 1123, null custom) and layout. Tauri normalizes horizontal to vertical, continuous remains continuous. |
| lineSpacing, block lineSpacing | Unresolved. Frame default normal, other choices compact, relaxed and double. Null on paragraph, heading, list item or blockquote inherits the frame value. |
| contentFormat, pf-${uuid} XML fragment | Different representation. Format 3 identifies ProseMirror content. Older source formats require normalization before mapping to Page.nodes. The frame UUID connects separate roots. |
| doc, paragraph, heading.level, blockquote.calloutType | Different via ordered nodes Para, Heading, Quote with nullable callout. Preserve heading level and callout identifier. |
| bulletListItem.indent, orderedListItem.indent/order, checkListItem.indent/checked | Different via Bullet, Ordered, Task levels and checked. Both use flat items. Unresolved explicit order and any indent beyond Rust MAX_LEVEL 4. |
| text, bold, italic, underline, strikethrough, code, link.href | Different via shared text runs and Marks (strike, link). Preserve non-inclusive link boundaries and exclusive code semantics on editing. |
| link.title, fontFamily.family, fontSize.size, textColor.color | Unresolved. Scalar node styles cannot distinguish adjacent spans. |
| hardBreak, mention.id/label, noteLink.title/noteId/pageFrameId | Unresolved. Preserve authored escaped path independently of nullable resolved IDs, including external document targets. Labels alone lose identity. |
| codeBlock.language/blockId, text | Different via Code.lang, Node.id and shared text. Preserve raw fence aliases, null plain language and lazy ID mapping. Mermaid uses code language in this schema. Mapping to Kind::Mermaid needs to preserve authored metadata. |
| mathBlock, mathInline | Different via Math and inline formula objects. Inline source is a text child in XML and an embed in Rust. Concurrent edits within a formula remain unresolved. |
| horizontalRule, pageBreak | Different via Rule and Break. Keep explicit breaks separate from computed pagination. |
| figure.src, alt, width, aspect, inline caption | Partial via Figure.src, alt, caption. Unresolved nullable alt, width as column fraction, nullable aspect and rich caption. Preserve media targets. |
| table.colRatios, table_row, table_cell/table_header, colspan, rowspan, colwidth, textblock+ | Unresolved beyond simple rectangular plain cells. Rust rows use shared texts keyed by column ID, with a single header projection. Preserve header placement, widths, merged regions, multiple blocks, marks and inline objects. |

Rust Pos.at counts UTF-8 bytes. XML and ProseMirror positions count UTF-16 units plus structural tokens. Conversion needs a position mapping through structural edits including embeds. Test astral characters, combining sequences and adjacent formatted runs. Replacing a shared subtree can disconnect concurrent edits and sticky positions.

### Anchors

Sources include `elements/anchorable-element.ts`, Rust `anchor.rs` and `doc/anchors.rs`.

| Tauri fields | Rust representation and status |
|---|---|
| pageAnchor.frameId, x, y | Different via BlockAnchor.frame and d (world displacement) or page-owned Ink. Preserve fallback canvas coordinates when unresolved. |
| position, blockPosition | Unresolved. Tauri has a text-relative position and deletion fallback. Document::page_anchor produces a single StickyIndex on the nodes array. Resolve both against source XML before creating positions on a new tree. |
| spaceBefore, makesSpace | Different via space_before in CSS px and makes_space. Tauri absent makesSpace means true except strokes, Rust missing means false. Materialize effective behavior. |
| sharedGap.id/height | Unresolved. Erased fragments share one reservation until reanchored. Independent gaps inflate layout. |
| pageAnchor.kind=pdf, frameId, page, x, y, scaleX, scaleY | Typed block target stores the PDF frame and stable page UUID, page-point origin, reference scale and world fallback. The conversion maps original indices or blank-page IDs to stable page IDs. PDF ink placement remains open. |

### Code output

Sources include `elements/code-output/element.tsx`, `page-frame/pm/code-block/run-store.ts`, `code-runner/contract.ts` and Rust `block.rs`, `code.rs`.

| Tauri fields | Rust representation and status |
|---|---|
| frameUuid, blockId, detached | Different via page, code, detached and OutputSource::Live. Remap both IDs. Detaching position alone retains the link. Preserve dangling pairs. Empty strings mean absent. |
| autoSize, width, height | Different via auto_size and rect.w,h. Retain manual dimensions and automatic mode independently. |
| savedOutput.language, items, dropped, result | Different via saved JSON and Snapshot. Tauri saves a detached snapshot with both IDs cleared. Legacy simultaneous snapshot and link lose provenance on Rust reconstruction. Unresolved for mixed data. |
| items[].kind=line, stream, text or kind=display, data, metadata | Different via RunItem with stdout/stderr or arbitrary MIME dictionaries. Unknown item kinds and unknown languages unresolved. A JSON parse failure currently hides the card through block parsing. |
| result.exitCode, durationMs, error, cancelled | Different via nullable RunResult, including nullable exit code and error. Preserve null result. |
| running, startedAt, stop, live session items | Transient per run-store. Only the saved copy is durable. |

## Media, visual elements and canvas overrides

Baseline mapping before schema decisions. Tauri paths start at `packages/editor/src`, Rust at `crates/core/src`. Rust variants below refer to `block.rs`. All unresolved fields require a decision or implementation before cutover. Common drawable transforms and anchors apply in addition to the fields listed here.

| Tauri source and persisted fields | Rust baseline and classification | Conversion requirements and risks |
|---|---|---|
| `elements/image-element.ts` — `imageData`, `naturalWidth`, `naturalHeight` | Unresolved. No image block | Preserve the encoded bytes, intrinsic pixels and source metadata independently of display size. A decoded bitmap is derived. |
| Same — `cropX`, `cropY`, `cropW`, `cropH`, `sourceUrl` | Unresolved | Crop uses source pixels, initially the full natural extent. Keep fractional crop and display transform separate. Only HTTP(S) URLs are accepted by the current external-link binding. Inspect the live map as setters add bytes and URL outside getYMapProps. |
| `elements/pdf/document-model.ts`, `pdf-renderer.ts` — `pdfData`, `pageSizes[{w,h}]` | Different representation. Pdf.blob and Pdf.pages | Retain original bytes and page sizes in original index order. Rust uses positive finite f32 pairs in PDF points, currently cast from native bytes. Verify units, rounding, byte order and missing metadata. |
| Same — `fileName`, `pageLayout`, `pageOrderCustom`, `pageOrder` | Unresolved | Layout defaults to vertical and may be horizontal. Entries are pdf with zero-based originalIndex or blank with size and optional id. Preserve blank IDs, even after a move. Legacy blanks acquire an ID at first anchor. Custom order allows omitted originals. An empty order or duplicate original resets to default in Tauri. Never use display position as annotation identity. |
| `elements/pdf/index.ts` — `pdfText` | Unresolved | String array indexed by original page. An async result used for library search even without pdf.js. Verify extraction parity and availability of originals before classifying as rebuildable. Layout offsets and rendered thumbnails are derived. |
| `elements/audio/element.tsx` — `audioData`, `mimeType`, `duration`, `fileName` | Unresolved except absent bytes represented by Audio.blob = None | Preserve original encoding including MIME parameters, duration and name. Existing Rust playback expects raw little-endian 16 kHz mono i16. Encoded recordings cannot safely use that path. Waveform is derived. |
| Same and `elements/audio/segments.ts` — `transcriptSegments[{startSeconds,endSeconds,text}]` | Different representation. Audio.transcript with Segment.start, end and text | Preserve playback order, seconds and text. Tauri trims for presentation and drops invalid entries. Rust projects an atomic array to f32 times and skips malformed entries. Assess precision and avoid conflating a partial decode with a complete transcript. |
| Same and `elements/audio/{player-view.tsx,transcription-claims.ts}` — `creatorPeerId`, `transcribingPeerId` | Unresolved | Creator gates starting recording and waiting for remote audio. Clipboard resets creator in `clipboard/drawable-canvas-adapter.ts`. Decide empty-recording ownership separately from the transcription claim, a live peer coordination field written to Yjs. Recording owner, player position and in-progress microphone state are transient outside this map. |
| `elements/shape-element.ts` — `shapeType`, `geom` | Different representation. `shape.rs` Shape in unit block coordinates | Convert local vertices for line and triangle. Expand four-value rect [x,y,w,h] as normalizeGeom does. Edited eight-value rect may require Quad to retain concavity. Ellipse uses [x,y,w,h]. Handle zero-width lines, flips and rotation before normalization. |
| Same — `color`, `size`, `dashed`, `filled` | Different representation. Shape color u32 and size f32, directly supported booleans | Absent flags mean false. Verify color string conversion and stroke width under independent scales. Geometry is a single atomic value in Tauri. |
| `elements/latex/element.ts` — `latex` | Directly supported by Latex.src | Preserve source literally. No separate color in the element-specific map. Rust requires color. Resolve theme default and natural formula size with drawable transforms. Raster is derived. |
| `elements/flag-element.ts` — `label`, `flagTypeId` | Unresolved. No flag block | Preserve both strings including empty and dangling IDs. Renderer falls back to DEFAULT_FLAG_COLOR and makesSpace is false. `sync/repo/types.ts` defines repository id, name and color. Rust `repository/manifest.rs` holds flag_types as generic JSON. Tauri `src-tauri/src/repository_engine/flags.rs` matches numeric type 9 and uuid for bulk removal, type change or rename. Future conversion must retain addressability. |
| `canvas-style.ts` — root canvasStyle keys `pattern`, `backgroundColorMode`, `backgroundColor`, `patternColorMode`, `patternColor` | Unresolved | Preserve partial overrides including explicit theme versus custom modes, stored inactive colors and grid, dots, lines, blank or image pattern. Missing values inherit user preferences. This map is outside Tauri element undo. |
| Same — `image` null or {src,width,height} | Unresolved | Distinguish missing from explicit null. Keep the tile even when pattern changes. PNG data URL, positive tile dimensions up to 256 world units each. Authoring limits the longest bitmap edge to 512 px. Do not fetch arbitrary URLs. |

### Binary reference dependencies

Tauri `src-tauri/src/repository_engine/media.rs` externalizes binary values of at least 65,536 bytes in production as a NUL byte, ASCII `myelin-media:` and a SHA-256 hex digest. Handle both inline bytes and unresolved markers. Hashing an unresolved marker as new content would corrupt the reference. A canvas tile string is outside this binary rule.

Rust `block.rs` and `repository/mod.rs` already separate content IDs from bytes. save_document stages available blobs before content, read_media checks digests and load skips missing or corrupt media. stage_media skips existing paths without rechecking their bytes. The refs function takes every 64-byte window of lowercase hex runs, including unrelated user text. Reference enumeration, opaque fields, validation, retention of versions and pending writes, and retry semantics remain open. Test deduplication, missing blobs, corrupted existing paths, unrelated edits and history before relying on cleanup.

## Identity update after D3 and D4

The baseline comparison above describes abbee1b. In the working tree UUIDv4 replaces the client/counter identifiers. A future converter can retain canonical source UUIDs directly. Inventory noncanonical strings before deciding normalization and keep external note IDs separate from element IDs. Tauri src/lib/sync/repo/note-link-index.ts and rename-page-frame-references.ts use pageFrameId across files. The future converter must check these references and embedded note targets together. The block target of a live code card requires both the correct frame UUID and node UUID.

Tauri packages/editor/src/clipboard/drawable-canvas-adapter.ts clones each element map, replaces uuid, clears pageAnchor, shifts offsetX and offsetY and copies frame XML under the new frame ID. A pasted audio slot resets creatorPeerId to the local peer and clears transcribingPeerId. The adapter does not establish a general source-to-copy mapping for inter-element references. The desired behavior when copying linked elements together remains open.

Rust crates/core/src/doc/nodes.rs assigns fresh UUIDs to inserted nodes and table columns on paste. Moving a node retains its UUID and column IDs. The current array move removes and recreates the node, so concurrent changes to its previous shared text can still be lost. This is unresolved for collaborative page structure. Whole-canvas selection duplication and external links remain separate work.

### Foreground order and selection

Tauri packages/editor/src/element-ordering.ts moves a selected run by one unselected neighbor in its band. Higher scans backward and lower scans forward. Preserve the selection's internal order and the relative order of unselected elements, including independent fragments. canvas-document-binding.ts rewrites zOrder for every element in one undo group and rebuilds sorted order on remote structure or rank changes. These rewrites are implementation costs, not conversion requirements. canvas-renderer.ts draws in order, with DOM card and front-canvas exceptions. ink-tile-cache.ts caches only the longest contiguous finished stroke run, subject to a 1,000-stroke threshold.

Before D13, Rust doc.rs hit_where prioritized free ink, then anchored ink, then blocks. D13 uses Layer::paint_order for reverse hit testing, sweep selection and drawing. Page-local ink currently follows its frame. Anchor parity still requires review. A placement between two fragments of the same source is an explicit parity case. Keep transient dragging distinct from persisted moves.

### Layers

Tauri element-ordering.ts derives two bands by kind and has no per-element user-layer rank in that stack. Preserve the evaluated two-band order within a Rust layer. D15 uses the layerOrder sequence and a matching layer placement token. Do not copy element zOrder to the Rust layer. Concrete conversion remains outside this phase.

Tauri packages/editor/src/elements/drawable-element.ts reads locked as true only for the boolean true, defaults to false and clears the cached lock when the shared key is removed. setLocked writes to the element map. Preserve lock state independently of layer visibility. Rechecking packages/editor/src and src/lib/mcp found no persisted groupId, groupUuid or group_id and no group/ungroup mutation. Selection movement in element-ordering.ts uses the selected UUID set for that operation.

### Storage ownership after D16–D17

A Tauri drawable initially needs no destination record. A future converter can create a layer and its same-ID bucket, insert each original UUID once and preserve the evaluated order. The layers root stores metadata. The buckets root owns geometry, blocks and text. A user moving a block or free stroke later adds a sparse destinations record and destination marker. Enumerate visible content through projected layers. Do not count an original bucket and a projected copy as two independent objects. A removed layer can still own content visible elsewhere. Future blob enumeration and history retention must account for this distinction.

### Lock policy after D18

Tauri packages/editor/src/tools/select-tool.ts allows direct selection of locked drawables, excludes them from sweep selection and filters them from geometry edits. Its selected-click path checks editable and entersEditOnSelectedClick. In elements/text/element.ts and elements/page-frame-element.ts, editable is true and enterEditMode enables an editable view regardless of the drawable lock. Rust D18 preserves sparse drawable lock state and direct inspection while blocking locally authored text edits on an effectively locked page or standalone text block.

Rust persists layers' visibility and locks as independent values. A layer lock protects the objects currently projected there, including imported ones, without rewriting their stored locks. Free ink uses a key on its owning bucket. Blocks and page-local ink store the lock with their map. Page-local ink also inherits its page's lock. These states need field-level coverage when the broader parity audit is repeated.

### Anchors and transforms after D20–D25

Rust retains independent layer membership for an anchored block and resolves a hidden target page when a visible dependent needs its layout. Page-local ink remains owned by the page. Rust now stores an authored world origin for missing text anchor targets, preserving the resolved target relationship for late arrivals. PDF block attachments now have page-relative scale and authored world fallback. PDF ink attachments remain open.

Both formats aim to preserve signed scale and rotation about local zero. D21 and D25 settle the target transform convention. The Rust renderer and wire fields still need implementation. A two-peer probe found duplicate ownership after a concurrent reanchor of a single UUID to different pages. D24 approves sparse ownership arbitration. No durable group identity was found in the audited Tauri writers.

### Source comparison after D34–D49

| Area | Rust implementation | Remaining evidence or complete path |
|---|---|---|
| Standalone text and page content | Shared standalone text with range marks. Shared page inline objects and inherited frame line spacing. | Standalone box typography and rendering, full inline behavior and rich nested tables. |
| Code output | Source UUID pair remains when a live output becomes saved. Unknown valid saved JSON is retained. | Check MIME richness, rendering and sizing across save, detach and copy. |
| Images | Original blob dependency, dimensions, pixel crop and source URL persist. Rendering applies the crop in texture coordinates. | Shared affine geometry and end-to-end crop authoring. |
| Flags and canvas style | Flag type ID and label, definition lookup and fallback, sparse inherited canvas style. | Connect definition presentation and all override fields to the editor. |
| Media retention | Exact typed references are enumerated from snapshot updates, including pending data. | Verify retained undo, journal and version cases together. |
| PDF and audio | PDF source identities and dimensions are stable. Audio preserves original bytes, source metadata and digest-bound shared caption segments. | Automatic PDF extraction and direct PDF ink attachments. Audio extraction for supported encodings, transcript management and retention. |

Table move tests confirm that a stable shared row preserves concurrent cell text edits. Widths, spans, rich cells and equivalent column-move conflicts remain part of the field audit. Original and inserted blank PDF pages have stable IDs. Existing Tauri playback reads original encoded media while Rust playback accepts native PCM capture. Shared audio storage now retains original encodings for future decoders.

Core block transforms persist sparse signed scale, rotation and translation independently from layout extents. Editor transform rendering, handles and full hit-test parity remain open.

Rust now stores the original PDF file name and accepts extracted text by stable page ID. The import path extracts dimensions. Automatic text extraction and its presentation are still needed. Table cell range marks survive shared edits and copy. The editor cell toolbar and merged-cell layout remain open.

Canvas style now feeds the renderer, including repeating typed tiles. Wiring device preferences and authoring controls remains part of the override audit. The stroke codec comparison found in-range fidelity within one half of a packed step per sample component, with separate far-coordinate and oversized-radius erase failures. D57 keeps the current format in range and requires a full-precision variant for outliers.

Page-to-free transitions now preserve the original packed or page-home geometry record. Rust applies the same cut revisions before rendering and shares the placement register across routing and anchoring. The latest regressions cover concurrent route and anchor winners, delayed membership, retained owner buckets and nested ancestry. GPU performance and all interactions of geometry revisions, aliases and late updates remain part of the final audit.

Standalone text uses saved bold, italic and code-font runs when shaping its glyphs. Box typography, remaining mark rendering and controls remain open.

D57 implements the full-precision outlier variant through authoring, display and erasing. Packed in-range strokes retain their wire layout. Shader specialization validation and core/editor CPU regressions cover the sparse path. GPU output, real pressure data and the permanent D49 codec freeze remain open.

At pinned Tauri ceb5b5f5, the PDF model stores custom page order separately from original source order. Rust now projects that distinction using stable page IDs and sparse markers. Original source indices still select raster content, and blank pages occupy their document positions. D47 and D63 implement PDF-targeted block attachments with page-point origins, PDF-relative dimensions and a world fallback. The stable-ID path covers originals and blanks. Direct PDF ink attachment, imported annotations and automatic extraction remain open.
