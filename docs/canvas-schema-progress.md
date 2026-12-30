# Canvas storage stabilization

Status — Phase 2 is complete again. It was reopened from `835b155` against Tauri `6512dc59` for widgets, PDF anchor scales per axis and anchors inside text (2.11 to 2.15). Format version 1 stays; changes are additive. Every closed gate below names its evidence. What is still open is app work and speed that need no format change, and the release checks on real devices at the end. All implementation lives in myelin-rs. Tauri remains the read-only reference.

## Phase 1

- [x] Read project guidance and compare Rust abbee1b with Tauri ceb5b5f5. Reproduce foreign snapshot admission with an independent fixture.
- [x] Establish pre-change tests and handwriting measurements below.
- [x] D1 approved. Only new-format documents and peers are in scope.
- [x] D2 implemented. Snapshot header and raw session updates verified.
- [x] 1.1 Complete extension rules and history checks. Validate snapshots, mixed roots, malformed values and incoming updates. Evidence: `admission`, `canvas_schema`, and the damage runs in `contract`.
- [x] D3 and D4 implemented. UUIDv4 generation, canonical reference keys, binary stroke UUIDs, session-local audio eligibility and explicit insertion ranks. Removed client/counter allocation.
- [x] 1.2 Resolve remaining fragment conflicts, duplication, copy and external links before finalizing reference rules. Evidence: `fragment_aliases`, `cut_intervals`, `contract_findings`, `clipboard`, `review_findings` (D111 with deleted layers, one piece named by two records).
- [x] 1.3 Complete layer moves, locks and grouping audit. Verify concurrent reorder, undo and renderer invalidation. Evidence: `layer_moves`, `layer_order`, `placement`, `ink_order`, `canvas_locks`, and `review_findings` copies_change_hands_as_layers_are_deleted_and_undone.
- [x] 1.4 Define coordinate spaces, transforms and sparse common properties alongside ordering. Evidence: `transform`, `ink_transform`, `ink_conversion_scale`.
- [x] 1.5 Compare stroke codecs against baseline. Cover source pressure, style, large coordinates, erase and portability. Evidence: `stroke_style`, `wide_ink`, editor `pen_source`, golden 03, 04 and 06. The independent reader rounds split points and scaled radii as the contract says, and radii are compared without a rounding allowance.
- [x] 1.6 Resolve shared inline content, nested nodes and tables. Test Unicode and concurrent formatting. Evidence: `rich_content`, `rich_marks`, `table_cells`, `cell_code`, `page_nodes`, `html`, editor `page_paste`.
- [x] 1.7 Define text, page and PDF targets, fallback and shared reserved space after identity and text. Evidence: `anchor`, `pdf_order`, `shared_gap`, `attachment_races`, `page_ink_placement`, `review_findings` a_hidden_node_is_not_counted_in_a_position, golden 08, 09 and 16.
- [x] 1.8 Specify blob enumeration, integrity, metadata, codecs and retention. Evidence: `retention`, `media_retention`, `repository`.
- [x] 1.9 Verify concurrent edits, deletes, incremental updates and undo across selected representations. Evidence: `attachment_races`, `batch`, `layer_moves`, the random runs in `contract`, and undo memory in the [final measurements](../bench/canvas/README.md#final-measurements).
- [x] Review finalized contract independently, publish examples and freeze golden fixtures. Evidence: two independent reviews, all findings resolved; [worked examples](canvas-schema-examples.md); 21 golden documents with updates and readings in `crates/core/tests/fixtures/canvas-v1`, each file pinned by SHA-256.

## Phase 2

- [x] 2.1 Images — media, transforms, crop and source. Evidence: `fields`, `blocks`, `media_retention`.
- [x] 2.2 Standalone text — inline model, typography and sizing. Evidence: `fields`, `rich_marks`, `rich_content`.
- [x] 2.3 Page frames — layout, rich content and anchored space. Evidence: `fields`, `anchor`, `shared_gap`, `page_nodes`, `review_findings`.
- [x] 2.4 PDF — ordered source and inserted pages, annotations and extraction. Evidence: `pdf_order`, `pdf_ink_projection`, `fields`, golden 09 and 13.
- [x] 2.5 Shapes and LaTeX — geometry, style and transforms. Evidence: `shape`, `fields`, `transform`.
- [x] 2.6 Audio — media, transcript timing and recording ownership. Evidence: `fields`, `blocks`, `audio_owner`, editor `audio_state`, `audio_stream`.
- [x] 2.7 Outputs — provenance, detach, sizing and saved content. Evidence: `code`, `cell_code`, `fields`, golden 15.
- [x] 2.8 Flags — repository type references, missing definitions and labels. Evidence: `repository` flag_types_survive_reopening, `sync_github` flag_types_reach_another_device, editor `flag_types`.
- [x] 2.9 Canvas style — inherited settings and explicit overrides. Evidence: `fields`, `palette`, editor `canvas_style`, golden 17.
- [x] 2.10 Re-audit all fields against writers and fixtures. Resolve differences, verify mutation and persistence, rerun checks. Evidence: The [parity table](canvas-schema-parity.md) covers every Tauri field. No field is dropped; ten kinds of value lose some precision or form and are listed there.
- [x] 2.11 Widgets — source, saved state and sizing (D113, D114). Evidence: `widget`, `clipboard`, random edits in `contract`, editor `transform`, golden 22 with two updates. The 55 earlier fixture files are unchanged. A sandboxed runtime, a way to insert widgets and fitting to content are app work.
- [x] 2.12 PDF anchor scale per axis (D116). Evidence: `pdf_anchor_scale`, `pdf_ink_projection`, golden 23 with an update.
- [x] 2.13 Anchors inside a paragraph or table cell (D117, parity G10), found by the audit against `6512dc59`. Evidence: `text_spots`, editor `anchor`, random edits in `contract`, golden 24 with an update. Opening a reserved gap in the middle of a paragraph is app work.
- [x] 2.14 `makesSpace` without a page anchor (parity G13). The owner approved the loss (D118).
- [x] 2.15 Independent review of 2.11 to 2.14 by three reviewers: widgets and parity, geometry and undo, contract and fixtures. None found a blocking problem, and all findings are resolved. Fixed in code, each with a test: undo left ink at the end of restored text; what hangs on a stretched PDF did not move with the page holding that PDF; edits without their PDF page went the wrong way on mirrored or turned PDFs; and a card on a collapsed PDF showed a resize it did not keep. The last three were older than this work. The random edits in `contract` now also stretch and resize PDFs. Corrected in the documents: how converters treat cards on PDFs, formulas in cells and pages with a scale, and the spot rule for elements that reserve space.

Baseline for this work at `835b155`: 963 core and editor tests pass. The 976 named in the final contract review below also counts 13 client tests. With 2.11 to 2.14, 991 core and editor tests (571 and 420) and 13 client tests pass. The 55 earlier fixture files are unchanged and 13 are new. A block still takes 256 bytes in memory.

## Baseline

Locked offline cargo test with --no-fail-fast passed 152 core tests. Editor failed seven targets before edits. Assertion failures occurred in anchor (touch sweep), page (paragraph runs) and select (page drag). code_ui, hud and isolation panicked in NSPasteboard. transcribe exited with SIGSEGV. Core and editor cargo check and cargo fmt --check passed.

The Tauri yjs-document.json baseUpdate opened with zero Rust layers. After adding a Rust layer and saving, an independent yrs read found both original elements and roots elements, pf-page-1, content and layers. The 65,862-byte input is preserved in crates/core/tests/fixtures/tauri-yjs-v1.bin.

### Handwriting

Build with `cargo build --offline --locked --release -p myelin-core --example canvas_bench`. Run target/release/examples/canvas_bench with the count, then repeat with a second argument of resident for isolated peak process RSS. Darwin arm64, three-run medians. Timings exclude disk. RSS includes process overhead. Client IDs can change sizes slightly.

| Metric | 10,000 strokes | 100,000 strokes |
|---|---:|---:|
| Snapshot bytes | 5,404,355 | 54,427,074 |
| Peak RSS bytes | 10,272,768 | 72,007,680 |
| Generate, simplify and insert ms | 47.99 | 630.60 |
| Encode ms | 0.797 | 17.70 |
| Load ms | 1.28 | 28.82 |
| Mean append µs | 0.82 | 0.942 |
| Mean middle delete µs | 4.63 | 78.04 |
| Sample payload bytes | 216 | 560 |
| Append delta bytes | 243 | 588 |
| Delete delta bytes | 14 | 15 |

The benchmark's second argument `samples` compares geometry buffers only. For 100,000 strokes, unsimplified f32 x/y/radius triples occupied 114,035,208 bytes versus 54,127,144 packed and simplified. Fast DEFLATE across the entire stream yielded 95,046,211 and 32,208,029 bytes respectively. These are synthetic radii, not original pressure. Whole-stream compression omits CRDT framing and does not measure independently editable stroke compression.

### Initial regression coverage

The new canvas_schema test injects an unknown Unicode property and opaque binary block through an independent yrs replica, edits visibility concurrently, delivers the delta twice and verifies raw state after reload and another edit. Core now passes 153 tests. This does not establish safe copy, move or removal of opaque content. Final format fixtures await approval.

### D1 and decoder validation

D1 selects a one-way cutover. D2 blocks enforcement at snapshot and update entry points. The pre-header writer produced tests/fixtures/unmarked-rust.bin from a fresh Document with one layer. Keep this and the Tauri fixture as negative inputs only.

Confirmed that a valid update followed by extra bytes used to load successfully. The decoder now rejects trailing bytes before applying changes. A regression test verifies the unchanged local snapshot and subsequent valid delivery. Locked offline tests passed for 154 core tests and 94 editor tests across page_keys, page_edit, ink, session and audio_state. Core and editor compilation and formatting passed. The seven previously failing editor targets were outside this targeted rerun.

### D2 verification

Implemented snapshot framing and session-only raw updates. Reviewed repository first upload, equal files, merge, replacement, recovery, first download, version capture and restore. Independent review caught malformed framed input bypassing shortcut validation. Added strict payload decoding and regression tests. Semantic validation, including root shape and malformed IDs, remains open.

160 core tests passed. Core and editor tests and examples compiled. Formatting passed. Full editor run reproduced the same seven baseline failures. No end-to-end live network transport was available in Rust. Core tests exercise two peers, mismatched handshakes, duplicate delivery, raw deletes, concurrent state vectors, out-of-order persistence, malformed input and a fixed empty snapshot.

Three release runs with 100,000 strokes gave median 54,427,082 snapshot bytes, 5.45 ms encode and 10.77 ms load. Raw append and deletion deltas remained 588 and 15 bytes. Timing varied across runs and host load, so no speedup is attributed to framing.

### UUID verification and D5 measurements

Tested reference persistence across reload, index shifts, transformation, anchoring, concurrent insertion, live audio ownership and invalid key spellings. Full editor run still failed only the seven baseline targets. A temporary two-peer probe moved and recolored the same stroke and found two occurrences of its UUID on each replica. Same-stroke convergence is a release blocker.

Production UUIDv4, three release runs at 100,000 strokes. Median 56,027,218 snapshot bytes, 492.39 ms generation through insertion, 5.30 ms encode, 10.92 ms load, 1.765 µs mean append and 33.96 µs mean middle deletion. Raw deltas measured 604 and 15 bytes. Growth versus D2 was 1,600,136 bytes including the layer key.

A separate temporary yrs microbenchmark used fixed client ID, sequential UUIDs, one transaction per stroke and identical synth geometry. Three-run release medians on Darwin arm64. RSS came from isolated fill-only processes. These exclude caches, indexes, ordering metadata, property overrides and disk I/O. They estimate the cost of base records only.

| Base layout | Snapshot bytes | Peak RSS bytes | Fill ms | Encode ms | Decode and apply ms |
|---|---:|---:|---:|---:|---:|
| Packed array | 56,027,073 | 70,189,056 | 378.53 | 5.35 | 6.57 |
| UUID map of atomic buffers | 58,826,949 | 99,336,192 | 373.13 | 8.07 | 36.35 |
| UUID map of shared maps | 60,518,693 | 158,007,296 | 394.78 | 10.91 | 52.93 |

Final D4 checks passed 166 core tests including table copy vs move and anchored ink order. Core, editor and client compilation checks passed, including tests and examples. Formatting and git diff whitespace checks passed. Three isolated production UUIDv4 resident runs at 100,000 strokes measured median peak process RSS of 73,842,688 bytes.

Independent review identified two further issues. Incremental application now groups changed block IDs by layer and updates each affected list in one pass before sorting when necessary. A 256-block mixed update matches a fresh projection. add_block refuses a cloned page containing ink tied to the old node array. Previously it displayed duplicate ink that disappeared on reload. A real page duplication operation must rebuild references before insertion. The final core rerun passed 168 tests. All-target checks passed for core, editor and client.

### D5 candidate comparison

- [x] [Measure five storage implementations](../bench/canvas/README.md) with production Rust Ink, Tauri editor binding, independent fresh reader processes, local and remote edits, projected indexes and memory sampling. [90 workload summaries](../bench/canvas/results.csv) cover 234 runs. Additional 24 candidate runs isolate geometry churn with and without undo.
- [x] Release build, benchmark formatting, matrix completeness and ten repeated concurrency checks passed. R reproduces duplicate identity. A/B/C converge in the exercised two-peer cases. No production schema changes in this experiment.
- [x] Owner selected A. B retains deleted records and costs the most loaded memory. A leads on handwriting. C saves 36.5 MB after 50k long replacements, undo, redo, clear and reopen.
- [x] Live membership, stable ordering, mixed stacking and undo were settled by D8 to D17, D23 and canvas history (`cut_intervals`, `placement`, `layer_order`, `batch`, `canvas_locks`). Orphaned fragment properties are listed under the retention audit.
- [x] The selected representation is in production. Permanent fixtures are the golden fixture gate of Phase 1.

### D5–D8 implementation

- [x] Share immutable base buffers with the in-memory UUID index. Resolve shifted positions using ordered local labels. Create independent property maps with the layer. Read sparse values from snapshots and deltas. Clean up observed fields on deletion. Test out-of-order edits, malformed property values and disjoint removal runs.
- [x] At 100k synthetic strokes, an experimental eager index repair measured 985 µs per middle removal. Local labels reduced it to 49.37 µs versus 33.96 µs before D5. The latest single release run measured 56,027,296 snapshot bytes, 4.97 ms save, 13.38 ms load and 1.74 µs append. These numbers cover the index and reader only.
- [x] D5 and D6 integrated. Stable slots survive moves, palette edits, geometry replacement and resizing. The two concurrent move/color and edit/delete regressions now pass. Selection retains original indices. The renderer patches same-size and shortened ranges and rebuilds when capacity is insufficient.
- [x] Repeat [54 release measurements](../bench/canvas/integrated.csv) after integration. Check bounded editor catch-up, highlighter batches, trimming and regrowth, identity after reload and incremental updates.
- [x] D7 implemented for sequential precise cuts on free ink. Retain the original UUID on the first piece and insert independently editable neighbors. Verify repeated cuts, placement, styling, deletion, remote edits and reload.
- [x] 185 core tests passed after D8. The full editor suite reported the seven original failing targets (anchor, code_ui, hud, isolation, page, select, transcribe). New selection, eraser and ink regressions passed. Core, editor and client all-target compilation, both formatting checks and whitespace checks passed.
- [x] D8 merges intervals for concurrent free-stroke cuts. In a two-peer experiment cutting a 200-unit line at 50 and 150 both peers converged on overlapping tails with x bounds 57–201 and 157–201. The regression tests now cover exact, overlapping, disjoint and whole-stroke erasures, reversed delivery, duplicate messages, concurrent geometry changes and reload.
- [x] D9 resolves superseded free-ink identities.
- [x] Page pieces have their own identity and share one gap (`anchor` page_born_cut_pieces_share_geometry_through_release_and_reanchor, `shared_gap`).
- [x] Anchor round trips, concurrent overrides, large coordinates and the permanent codec are covered by `anchor`, `fragment_aliases`, `stroke_convergence`, `wide_ink` and `stroke_style`.
- [x] A UUID in two buckets is held by the smallest bucket UUID on every load and live (`review_findings`, D111). Load time of 100,000 strokes did not change measurably; a remote stroke costs about 5 to 12 microseconds more at 200 layers.

### D8 performance and verification

- [x] Seven interval tests and nine stroke convergence tests passed in ten repeated runs. New coverage includes different geometry revisions, editing a surviving fragment, nested cuts and remote append after a split. Review caught divergence on concurrent replacement and unnecessary rebuilds on tail append. Both have regression tests.
- [x] Re-ran the integrated 54-case release series with actual split operations and [six matching Tauri eraser cases](../bench/canvas/README.md#real-splits-after-d11). The Tauri checkout remains unchanged.
- [x] Reduce CPU projection and GPU invalidation on split (D11). Before this change at 100k long strokes the update was 255 bytes but remote processing took 121.48 ms against 115.76 ms in Tauri. At 10k long strokes the comparison was 12.92 ms against 9.36 ms. The performance gate remains open.

### D9–D11 verification

- [x] D10 property precedence, clearing alias edits and nested replacement cuts. All 191 core tests passed.
- [x] D11 chunk ordering, remote mutations, drag exclusion, compaction and missed revisions. Independent review reproduced lost neighbors across malformed slots. Ambiguous chunk boundaries now trigger a full rebuild. All 23 ink tests passed. The full editor run retained the seven baseline failing targets. Core, editor and client all-target check passed.
- [x] Repeated 54 optimized Rust trials. Remote split medians fell to 0.066 ms and 0.297 ms at 10k and 100k long strokes. See the benchmark report for matching Tauri observations and limits.
- [x] D12 background band per layer for pages and PDFs. Updated the earlier PDF-over-text expectation. Covered local insertion, peer merges, hit testing, layer precedence, kind changes and snapshot reload.
- [x] Memory at high marker densities is measured: 56 MB for 50,000 strokes moved on their own out of 100,000. See [final measurements](../bench/canvas/README.md#final-measurements).
- [x] After D12 all 192 core tests passed including duplicate incremental delivery after a band change. The editor run reported the same seven failing targets. Core, editor and client all-target checks, formatting and whitespace checks passed.

### D13 investigation

- [x] Traced Tauri ordering, tile fallback and selection moves. Traced Rust geometry projection, culling, drag and draw submission. Added [release probes](../bench/canvas/README.md#d13-foreground-ordering-investigation).
- [x] D13 refined A approved. Marker-only edits bypass the geometry reader. Explicit placements can separate siblings sharing a source slot.

### D13 and D14 implementation

- [x] Implemented sparse markers, one-step multi-selection in both bands, reverse hit testing, ordered sweep and drag, mixed renderer submission and culling across nonmonotonic chunks.
- [x] Independent review caught the moved-sibling regression, stale placement maps, alias precedence and repeated projection. Added D14 observed placement, map invalidation, alias cleanup and cached paint runs. Ordinary deletion drops observed references. Concurrent orphan retention remains open.
- [x] 203 core tests passed including fixed marker bytes, late delivery, competing moves, repeated selection masks, deletion, cut versus reorder, real yrs undo/redo with a test observer and reload. All 25 ink tests passed.
- [x] [252 release moves](../bench/canvas/README.md#integrated-d13-sparse-placements) staged no geometry on either peer. At 100k long strokes the median was 16.33 µs local and 15.58 µs remote.
- [x] D15 layer order. See D16–D17 for relocation. Page-local ink order still needs the anchor audit.
- [x] D13 density benchmark now covers 10 through 50,000 independently moved strokes per 100,000. Replaced the ordered winner map with sorted compact indices. Later single edit plus projection at 50% fell from 23.77 ms to 8.90 ms.
- [x] The 50,000-site alternating bulk move still takes 1.48 s and is accepted. No command produces that pattern in practice, 10,000 take 72 ms and later edits stay fast.

### D15 verification

- [x] Root layerOrder sequence, independent winning token, removal and incremental updates. Verified 256 moves into the same gap, concurrent same-layer and distinct-layer moves, delete versus move, raw marker bytes and undo/redo scoped to both shared roots.
- [x] Independent review found local append differed from reload when an earlier layer had a valid token without its marker. Reproduced and fixed. Late marker delivery now restores sequence order.
- [x] 208 core tests passed. The editor run retained the seven baseline failing targets. Core, editor and client all-target checks, both formatting checks and whitespace checks passed.
- [x] Rechecked Tauri packages/editor/src and src/lib/mcp for grouping identities and group or ungroup mutations. Found selection-level ordering and no durable grouping field. No grouping schema added.
- [x] D16 and D17 resolve cross-layer storage and deletion. See D18 for layer and element locks and their independence from visibility.

### D16 and D17 stopping point

- [x] Separated layer metadata and content buckets. Sparse destination assignments preserve page text parents and packed stroke identities. Updated independent raw yrs fixtures for the new roots.
- [x] D17 B selected under the owner's simplicity instruction. Nine tests in layer_moves cover ownership, deletion, fallback, competing moves, split ink, shared text, duplicate deltas and reload. Added a regression for a moved alias superseded by a concurrent cut.
- [x] 218 core tests passed. The full editor run reproduced the seven baseline failing targets. Core, editor and client all-target checks, both formatting checks and git diff --check passed. Repeated the optimized placement harness (252 moves) and candidate checks. Tauri checkout clean.

### D18 lock policy

- [x] Document and editor enforce persisted layer and element locks for locally authored edits. Locks leave visibility and peer updates independent. Sparse stroke locks use the owning bucket and the currently projected layer determines the effective layer lock.
- [x] Audited Tauri drawable lock and selected-click text and page editing. Rust follows the stronger local edit policy in D18. Tauri's text and page editing exceptions are recorded in the parity audit.
- [x] Added core regression cases for routed stroke lock inheritance, locally blocked page edits versus accepted peer text and lock protection of page-local ink during deletion and kind conversion.

### D19 cross-layer projection

- [x] Measured the D17 baseline for pristine and routed tail append, stroke and block moves, repeated move history and sixteen routed layers.
- [x] Added component-scoped fallback. The sixteen-layer probe went from sixteen rebuilt layers and 3,485,568 staged bytes per replica to two rebuilds and 435,696 bytes. In the two connected 100,000-stroke layers the fallback still staged 302,032,296 bytes per replica for a stroke move.
- [x] Incremental ordinary stroke and block moves and clean routed tail appends preserve layer epochs. Concurrent and ambiguous structural updates use the component fallback. Peers agree on UUID order after incremental application and reopen.
- [x] Repeated release measurements. One 100,000-stroke cross-layer move staged 1,512 bytes per replica and the block move staged zero. The routed remote tail append staged 1,512. The memory probe found a 43,776-byte live allocator increase after reopen across two documents after 320 moves. See the [measurement notes](../bench/canvas/README.md#cross-layer-projection-after-d17).

### Retention and concurrency audit after D17

- [x] Six scratch probes passed against the D17 core. They exercised split-piece deletion versus replacement geometry (ordinary deletion and routed layer deletion), two missing destinations falling back to the owner, direct removal of moved and remaining unsplit strokes, competing moves of aliases and their canonical piece, marker retention after repeated moves and external yrs undo/redo across all four roots. The concurrency probes checked duplicate delivery and reload where relevant.
- [x] The retention probe performed 101 moves of one unsplit stroke. After deleting its original layer and the moved stroke, the original bucket still held 50 live markers and the other bucket held 51. The destination assignment was removed. The source audit also found that imported block deletion can leave a destination assignment and target markers and that interval-deleted fragments can retain sparse properties.
- [x] Observed markers and records of dead content are removed (D23), owner buckets are kept, and media is retained through versions, open undo, pending updates and journaled saves (`retention`, `media_retention`).
- [x] Sparse properties of interval-deleted fragments are never reclaimed. Measured and accepted, because undo and concurrent edits can bring the pieces back. About 113 bytes for each piece that was styled on its own.
- [x] Canvas undo covers all four roots, leaves peer edits alone and respects locks (`layer_moves` canvas_history_orders_text_routing_and_layer_order_without_undoing_peer_edits, `canvas_locks`).

### D20–D25 anchor, transform and retention progress

- [x] Local page-ink attach, reanchor and unlink are atomic. Invalid reanchor leaves the original page untouched. The editor only reflows hidden pages when a visible independently layered dependent needs layout.
- [x] D22 stores the authored world fallback. Tested unseen target deletion on both peers and reopen, including a locked dependent. Observed target-layer deletion detaches the surviving block at its resolved position.
- [x] D23 removes observed superseded move markers and definitively deleted block/base-stroke route records. The two-object 41-move regression checks live markers, route records, peer convergence and reopen. The 242-move release workload grew 10,181 bytes after cleanup versus 19,608 before it. CRDT history still grows.
- [x] D24 ownership arbitration: concurrent reanchors keep one copy (`anchor` concurrent_reanchor_uses_one_owner_record_and_preserves_concurrent_style, `attachment_races`).
- [x] D21 and D25 display transforms are drawn, hit-tested and edited (core and editor `transform`, `ink_transform`).

### Additional verification

- [x] A raw yrs UndoManager scoped to all four roots restored the previous cross-layer placement after cleanup. Redo, duplicate delivery and reopen retained the expected UUID order. Production undo still scopes history to page nodes.
- [x] The locked selection regression verifies direct inspection, rejection of drag and exclusion from a sweep. The hidden target layout regression passes.
- [x] D21 core math covers signed scaling, rotation, forward bounds and inverse points, including zero-scale bounds. Current anchor translation uses the same coordinate convention. Shared transform persistence and the full geometry and GPU paths remain open.
- [x] The D26 scratch uncut model keeps one geometry member after concurrent reanchor, merges independent geometry and palette changes, and checks deletion against a delayed unlink, undo/redo and late membership. This isolates yrs semantics and leaves production sticky placement, indexing and owner-bucket lifetime to D26–D28.
- [x] D26 to D28 are in production. Concurrent page reanchor no longer duplicates ink (`attachment_races` every_pair_of_concurrent_placements_converges_on_one_representation).
- [x] The anchor, hud, page and select failures recorded here are fixed.

### D29 and D30

- [x] Free-stroke cross-layer routes now use the owning bucket’s sparse inkPlacement map. The destinations root is block-only. Independent yrs fixtures check both locations and the existing 48-byte encoding. All 231 core tests passed.
- [x] Post-change release probe retained zero epoch changes, 1,512 staged bytes for a stroke move and routed remote append, and zero for a block move between two 100,000-stroke layers.
- [x] D30 isolated codec comparison found binary materially smaller and faster to load and parse than an atomic field map. See the [measurement notes](../bench/canvas/README.md#draft-page-placement-layouts).
- [x] Page placements and permanent page-born geometry are integrated, including a layer move racing an anchor (`anchor` page_born_ink_route_and_reanchor_converge_on_one_permanent_record).

- [x] D29 readers distinguish the block-only and free-ink placement maps. The raw yrs regression checks misplaced assignments cannot relocate content.
- [x] D30 page payload codec validates versions, flags, UUIDs, finite values and canonical sticky-position bytes. A hand-authored byte record checks round trips and rejects malformed input. A finalized golden fixture remains gated by production integration and validation.
- [x] D31 and D32 fallback, reassignment and arbitration are complete (`anchor` unseen_target_deletion_retains_ink_for_explicit_reassignment, `attachment_races`).

### Page reanchoring integration

- [x] New page ink uses per-page homes in the permanent owner bucket. Page reanchor writes the binary codec to the sparse owner register while leaving packed geometry and concurrent sparse style edits in place. A two-peer test checks the winning UUID and raw geometry bytes on both replicas and after reload, and removes the original owner layer.
- [x] Observed page deletion removes membership even when an offline peer reanchors the same UUID. A three-peer test covers a placement delivered before its sticky target. Out-of-range reanchor refuses the placement before writing.
- [x] Core inspection and explicit page reassignment retain unavailable ink by UUID. A raw yrs undo/redo regression restores earlier page placements on a receiving document and after reload.
- [x] The 100,000-stroke free-layer probe preserved zero affected epochs, 1,512 staged bytes for ordinary moves or routed appends, and zero staged bytes for a block move.
- [x] D33 uses one backing record across free and page placements. D31 projects fallback in a surviving prior or owner layer. See permanent backing verification for current invalidation and performance coverage.

- [x] Incremental page edits resolve touched UUIDs using their cached membership or the observed home-page key. Reload sorts bulk projections once. The page-heavy probe reanchored one stroke among 100,000 in 1.17 ms locally and 0.66 ms remotely. See [integrated measurements](../bench/canvas/README.md#integrated-binary-page-placement).
- [x] 240 core tests pass. All-target compilation, formatting and whitespace checks pass. The full editor suite retains the previously reported anchor, HUD, page and select failures.

### D34–D49 implementation and remaining gates

- [x] Snapshot admission rejects foreign and mixed top-level roots before applying changes. Decoded pending updates are included in the root check. Additive properties within recognized roots survive.
- [x] Added typed binary media references and exact dependency enumeration for stored canvas updates. Verified that plain digest text cannot pin a blob, corrupt documents stop collection, and a verified write repairs a damaged blob. Review version, open undo and transport retention together before closing 1.8.
- [x] Standalone text uses shared text with byte-range and mark operations. Page text accepts typed inline embeds and retains compatible unknown embed payloads. The existing standalone editor still needs rich rendering and typography controls. Stable table row placement is implemented. Rich cell content, styles and spans remain open.
- [x] Code outputs retain independently stored source IDs and valid opaque saved payloads after detaching and reloading. Images retain original media, dimensions, pixel crops and source URL. Flags retain type IDs and editable labels.
- [x] Canvas overrides merge per field, including concurrent first edits, and preserve unrelated layer epochs. Tile references distinguish inheritance, suppression and replacement. Frame-level spacing and per-node overrides reflow pages.
- [x] Affine rendering and hit testing, PDF ordering and anchors, and the stroke fidelity comparison are done (`transform`, `pdf_order`, `pen_source`). Audio decoders on other systems are listed under media.

### D50–D53 and current verification

- [x] Table row moves update a placement token in the original shared row record. Verified concurrent cell edits, competing row moves, undo and reload. Audit column moves, copy, widths, header options and spans.
- [x] PDF source records include the original digest and ordered UUIDv4 page membership with dimensions. Verify inserted pages, extraction and anchors after those APIs land.
- [x] Recording metadata retains the original audio bytes. Digest-bound caption segments preserve concurrent Unicode edits. Delayed captions for a replaced recording stay out of its projection. Encoded formats other than the native PCM capture format require playback and transcription decoders.
- [x] Initial chronological canvas undo spans all four roots. Derived page and standalone text height, and peer changes, are excluded from capture. A peer layer lock blocks a compound operation without consuming it. Reversal of a local lock, retry after unlock, and remote replication pass.
- [x] Lock admission covers nested, hidden, routed and fallback targets, replacement and deletion, before and after reload (`canvas_locks`, `attachment_races`, `page_nodes` history_locks_cover_node_edits_on_a_reopened_document).
- [x] Undo history memory is measured. About 450 to 610 bytes a step, and 1.5 MB for deleting 10,000 strokes at once.
- [x] Stroke sample encoding and cut digests explicitly use little-endian words. The little-endian fast path preserves the packed buffer. Validate the port on a big-endian target and test large-coordinate fidelity before freezing.
- [x] Every editor target passes.

- [x] D54 sparse block affines merge independently under concurrent translation and rotation/scale edits and preserve authored layout extents. Core bounds and inverse mapping survive reload. Integrate editor rendering and hit tests alongside D25.
- [x] D55 keeps conversion displacement in the winning ink placement. Verified repeated conversions, concurrent routing and reanchoring, offsets, style and undo.

### D56 and Phase 2 follow-through

- [x] Unresolved page ink now draws at its authored world fallback in the prior live or owner layer. The derived foreground run is ordered by UUID and participates in reverse hit testing. Checked hidden and locked fallback layers, cross-layer precedence, both peers, reload and removal when a sticky target arrives. D32 still retains ink without drawing when no eligible layer survives.
- [x] Rich cell marks merge with concurrent text edits and survive copy with newly allocated table identities. Table formatting UI, spans and column-width parity remain open.
- [x] PDF import preserves the original file name. Per-page shared text accepts extraction results by original page UUID, merges writes to distinct pages and rejects stale source identities. Automatic extraction and editor display remain open.

- [x] Canvas style drives background and pattern colors, grid, dots, horizontal rules, blank mode and a repeat-sampled typed image tile. Shader source validated with Naga. Device preference and authoring controls remain open.
- [x] The D49 synthetic probe captured two deterministic erasure misses at packed limits. D57 approved full precision for outliers. No tracked Tauri samples with hardware pressure were found in the inspected fixtures. Real pressure and restyling evidence is still needed.

### Latest verification

- [x] 258 core tests pass, including concurrent page reanchors converging to one UUID. The editor marquee test verifies visible, locked and hidden fallback ink. Core, editor and client all targets compile. Both format checks and git whitespace checks pass.
- [x] The release canvas matrix passes. On both replicas the 100,000-stroke cross-layer probe stages 1,512 bytes for a stroke move and routed append, and zero bytes for a block move, with no geometry rebuilds in those cases.
- [x] The four baseline targets pass. Offscreen GPU tests ran on an Apple M4 for highlights and a rotated layer, and now print a message when they are skipped for want of an adapter.

### Permanent backing and fragment inheritance

- [x] Free-born and page-born ink preserve one durable source through anchor, release and cross-layer routing. Independent raw yrs readers verify original geometry bytes and one displayed UUID on both peers and after reload.
- [x] A placement arriving before its source is retried when membership arrives. Verified a routed cut fragment can still anchor after removal of its visible owner layer.
- [x] D58–D60 use shared cut intervals and preserve observed parentage. Concurrent full erase leaves no visible ink. Partial and nested cuts retain only surviving fragments. Explicit child placement, page-ink erasing and deletion of an ancestor with live descendants have regression coverage.
- [x] Standalone glyph shaping uses stored bold, italic and code-font runs and invalidates its cache on mark-only edits. Box typography, the editor’s formatting controls and other marks in the renderer remain open.
- [x] Deep overlapping cuts have final timings. A cut on a stroke with 256 nested cuts takes 0.5 ms among 100,000 strokes.

- [x] 266 core tests pass. All targets in core, editor and client compile. The editor suite retains the same four baseline failing targets. The anchored eraser regression passes with shared cut intervals.
- [x] Three release probes at 100,000 96-point strokes showed no layer geometry rebuilds for the uncut cross-layer conversion. The free ink cache staged zero bytes on anchor and 1,512 on release, per replica. See the benchmark notes for timing and the limits of these measurements.

### Full-precision ink and PDF page attachments

- [x] D57 and D61 select full precision before packing outliers and carry it through ink storage, screen staging, hit testing, precise erase, whole-stroke erase and page export. The core regression preserves an oversized radius across cuts in a 300,000-unit segment. The editor event regression covers both eraser modes.
- [x] D62 projects ordered original and blank PDF pages. Concurrent ordering, removals, reload, lock guards and source replacement have focused coverage.
- [x] D47 and D63 store atomic typed block attachments. PDF tests cover reorder, scale, page removal, undo and redo, blank-page resizing, detaching, peer replay and reload.

- [x] D64 approved the permanent-owner PDF ink placement variant. The 76-byte draft payload has independent fixtures and affine projection tests.
- [x] Wired D64 into owner-bucket placement, free and text-page release, PDF display, erasing, selection and history, and D65 into the free and text placements.
- [x] Three-way routing, missing targets, resize and reload keep one UUID (`attachment_races`).

D66 preserves page-relative edits made against a missing-page fallback. The PDF integration tests cover competing attachments, redo blocked by a peer lock, and remote restoration at a different scale after fallback edits and local undo/redo. The editor action uses display order when text and PDF pages overlap, and selection bounds follow inserted sheets. The latest core suite passed 279 tests. All-target compilation and formatter checks passed. The full editor suite still had the four baseline failing targets: anchor, hud, page and select. The focused PDF suite passed all 10 tests after the final selection test was added.

### Integration review of D64 and D65

- [x] Two core regressions in the inherited tree were found and fixed. Reanchoring page ink no longer validated the displaced geometry, so an unrepresentable position was accepted. Explicit reassignment required a live fallback layer, which contradicts D32. Reassignment now reads the ink's own lock directly, because ink without a layer is invisible to the ordinary lock check, and a regression covers it.
- [x] The four editor targets carried as baseline failures now pass. A marquee selected a page or PDF on any overlap. The pinned select tool requires more than half of its area, so swept ink was being swallowed by its page. The other causes were in tests: a bold assertion for the light level-1 heading, a hover beneath a closing dialog, a thin sweep that relied on the marquee defect, and a golden image from before the eraser button.
- [x] 287 core tests and all 32 editor targets pass. All-target compilation, both format checks and whitespace checks pass.
- [x] Undo and redo admission now follows cut fragments to the layer that displays them. On a reopened document the vendored history visitor stopped at nested types that carry their root's name, so layer locks did not block undo. Both have regressions, including one that reloads first.
- [x] `attachment_races` covers all six concurrent pairings of free, text and PDF placements for free-born and page-born ink, late backing and targets, source replacement, frame and layer deletion, and lock changes between edit and undo. Sixty-four conversion cycles showed no measured drift. Uncovered are page-born aliases against PDF winners, undo of translate and geometry edits under locks, and epochs during undo and source replacement.
- [x] Added the `deep-cuts`, `page-heavy` and `pdf-scale` workloads. PDF resize and page reorder write 54–57 and 152–155 bytes regardless of ink count. Timings are preliminary until rerun on a quiet host.
- [x] Undoing a page deletion restores attachments on peers and after reload (D74, D84, `page_nodes` page_undo_restores_attachments_for_peers_and_reload).
- [x] PDF pages can be laid out in a row, blank pages inserted and pages removed from the canvas, text is extracted in the background and the file name is shown. The pin has no control for moving a page. The canvas and library search that read extracted text in Tauri have no Rust counterpart yet.
- [x] Concurrent removal of every PDF page leaves the first original page usable (D71, `pdf_order` concurrent_removal_of_every_page_leaves_the_first_original_usable).
- [x] Slow pen strokes no longer collapse on commit. Each new sample was compared with the moving tip, so a run of steps under a sixteenth of a unit never accumulated. A 160 px circle at 1000 Hz and zoom 4 committed as three points. Three rate and zoom combinations now stay within a pixel of the curve.
- [x] Admission, reference, retention and rich content suites cover mistyped and mixed roots, pending items, malformed values for every block kind, Unicode against a UTF-16 peer, typed media in versions, open undo, pending updates and journaled saves, and deletion against concurrent edits for all block kinds.
- [x] Fixed from those suites: a damaged update that hung every reader, three panics on malformed input, unknown fields dropped by a node move, a duplicated column that could not be removed, a failed journal replay that the next write could overwrite, and blocks authored with a size the reader rejects.
- [x] D73 to D77 are implemented and no test is ignored.
- [x] Canvas style is edited from the canvas and, for device defaults, from Settings. Each field resolves from the canvas, then the device, then Tauri's default. As in Tauri, "Use default" returns the whole canvas to inherited; there is no control for one field. Device values use Tauri's preference keys. Style edits stay outside undo (D79).
- [x] Line spacing is authored for a page frame and for selected blocks. Table cells wait for D70 and D80.
- [x] An imported tile survives a repository save, cleanup and reopen (`media_retention`).
- [x] Converted ink loading, PDF projection, PDF and page deletion, and cut replay no longer grow quadratically. Preliminary medians on a shared machine: loading 10 pages of 1,000 converted strokes fell from 2.1 s to 0.12 s, and projecting 1,000 inks on a 100 page PDF from 68 ms to 1 ms.
- [x] Undo of a page deletion and eraser sweeps no longer scan or splice once per stroke (`batch`).
- [x] D71 is implemented. Core also refuses to remove the last visible page, as Tauri does.
- [x] Images are added from a file, the clipboard or a drop, keep their original bytes, and can be cropped with undo. Missing media draws a placeholder.
- [x] Flags are placed, labelled, anchored, listed and retyped. Definitions come from the repository, and changing one redraws the canvas without writing to it.
- [x] An image on the clipboard is pasted while a page is edited, also when text came with it (`page_paste`). Android does not read clipboard images yet.
- [x] D67 is implemented. Custom colours persist for ink, shapes, text boxes and formulas, and the entry is written with the first object that uses it. A coloured stroke stores nothing extra. The first custom colour adds about 60 bytes to a document and each further one about 20. Palette changes do not touch layer epochs or geometry.
- [x] Toolbar swatches are saved per tool in the repository in Tauri's format. Selected shapes can change thickness.
- [x] Swatches added before the repository opens are kept, web saves swatches in its preferences, and the client's repository binding is tested (client `swatches`). The web build compiles.
- [x] D75 is implemented. A held invalid item no longer blocks the valid update it waits for.
- [x] D76 is implemented. Canvas elements copy, cut and paste within and between documents with every stored field, including fields this version does not read. A paste is one undo step. Custom colours are matched to the destination's palette. Undo now checks the lock of every stroke in a joined run, where it had checked only the first.
- [ ] Copying between two real windows is untested.
- [x] D69, D73 and D74 are implemented. Concurrent moves and edits of one node both survive, and page deletion followed by undo resolves attached ink and blocks the same way on peers and after reload.
- [x] Pasting paragraphs and deleting strokes in bulk grow linearly. In a debug build 16,000 paragraphs paste in about 0.2 s, down from about 3 s, and 4,000 strokes delete in about 15 ms, down from about 80 ms.
- [x] D81 is implemented. Flag types can be added, renamed, recoloured and deleted, and deleting one that is in use asks first and then removes its flags from every saved canvas and the open one.
- [x] Imported MP3, M4A and WebM audio plays, seeks and transcribes through the operating system's decoder with its original bytes kept. Recording rights use the stored `creatorPeerId`, as in Tauri. The macOS decoder is tested on real files.
- [x] Images, tiles, PDFs and audio, including pasted ones, survive a repository save, cleanup and reopen, and unreferenced media is removed. Saved code output redraws from reopened bytes.
- [ ] Media still open: the iOS, Android and Windows decoders have not run. Bulk flag edits must reach open canvases once the app loads them from the repository, which must also set the device id.
- [x] The editor compiles for the web with the nightly toolchain, including the browser audio decoder. It has not been run in a browser.
- [x] D68 is implemented. Pieces of erased ink share one gap through reload, peers, undo and concurrent cuts, so erasing does not lengthen a page.
- [x] D82 is implemented. Ink copied with a page or PDF stays attached to the copy, and unresolved ink pastes as a free stroke where it showed. Plain text pastes as a text box.
- [x] `page_slots` takes 11.5 µs for a page with 1,000 inks in a release build. The whole-stroke eraser deletes attached ink in one batch.
- [ ] Releasing or precisely erasing one attached stroke takes 22 to 31 ms when 10,000 are attached in its layer, and 2 ms at 1,000. All attached ink of the layer is read again. Fixing it needs no format change.
- [x] The final benchmarks showed that moving one element in the stacking order of 100,000 strokes had slowed from 16 µs to 1.85 ms. It is 17 µs again.
- [x] Dashed ink stays dashed when zoomed out. Below 100% zoom the renderer joined the dashes of each stroke into a solid line.
- [x] D70 and D80 are implemented. Merged cells, header cells, several blocks in a cell, inline formulas, cell line spacing and column widths are stored, shown, edited and kept through peers, copies, undo and reload. The pin has no command that merges, splits or toggles headers, so none was added.
- [x] First edits of different style properties of one node or column by two peers both survive.
- [x] Table cells have Markdown shortcuts, a link popover, checkboxes, drawn math and diagram blocks, and export and range selection tests. First typing in a cell made by a concurrent row and column keeps both texts (D97). The caret and an open popover follow their cell when a peer adds, moves or removes rows and columns.
- [x] D99 cell widths (`colwidth`) are stored, sized from, copied and kept through peers, merges, undo and reload.
- [x] HTML from the clipboard becomes page nodes and tables with merged cells and widths (`html`, `page_paste`, D112). Real clipboards of browsers and office apps are a release check, and Linux does not offer HTML.
- [ ] Copying writes no HTML, so formatting is lost when pasting into other apps. Tauri writes it.
- [x] An inline formula in a cell opens for editing, and copied merged cells stay merged. Table paste agreed with prosemirror-tables on 4,383 random cases, with two bugs of that library left out.
- [x] D49, D77 and D78 are implemented. Pen strokes keep their style and compressed input samples through save, reload, cuts, resize and copies. The thickness of drawn ink can be changed with undo, together with shapes. Samples are not decoded when a document opens, draws or erases.
- [x] Restyling from samples after a reload was compared with the full-precision pipeline for fine, default and bold nibs on deterministic streams. The 99th percentile error is at most 0.66 px. One end cap on a slow 1000 Hz stroke differs by 8 px.
- [x] Undo, erasing, loading attached ink and bulk deletion no longer grow quadratically. Preliminary optimized timings from single runs on a shared machine: undoing the deletion of 4,800 cut pieces fell from 33.8 s to 42 ms, precise erasing of 1,600 attached inks from 2.5 s to 36 ms, and loading 100,000 strokes with 4,000 attached from 402 to 51 ms. The wire format is unchanged.
- [x] The eraser treats dash gaps on page and PDF ink like those on free ink. Selecting attached ink still tests the visible dashes.
- [x] Audio plays, seeks, is measured and is transcribed from its compressed bytes through one streamed decoder (`audio_stream`, `audio_decode`). For 60 stereo minutes on macOS, peak memory fell from about 770 to 890 MB to 69 to 86 MB, and the first block is ready in 6 to 19 ms instead of 0.9 to 5.6 s. The web still decodes the whole file once to draw its waveform, as Tauri does.
- [x] Text boxes, page text, captions and table cells store colour, size, family and link titles, with bold and italic that can be switched off inside a bold or italic box. Custom colours are remapped when copied between documents. An independent yrs reader checks the stored attributes.
- [x] Figures store width, shape and a rich caption, and can be resized. Mentions and note links draw their label. Hard breaks and task checkboxes can be authored.
- [x] A deletion range past the last clock in a damaged snapshot or update is rejected. It used to panic in debug builds and wrap in optimized ones.
- [ ] Mentions and note links cannot be inserted from the editor, and note links do not open. Tauri has no mention picker.
- [x] Styled runs keep their look while a text box is edited, with the caret on the drawn glyphs (`text_box_ui`). Not checked on screen.
- [x] Emoji draw in colour in pages, cells, captions, text boxes and audio labels, and in PDF export (`render` emoji_draw_their_own_colours_from_an_atlas_made_only_for_them, on this Mac's GPU). The first emoji adds a 16 MB texture; documents without any pay nothing.
- [ ] Emoji on iOS and web. The iOS rasterizer probably cannot read Apple's emoji font, and the web build ships no emoji font. Windows, Linux and Android are read from code only.

### Transforms and contract sync

- [x] Rotated and scaled blocks are drawn, hit-tested, edited, copied and exported, with 791 tests passing across 104 targets. Pen ink on a turned PDF was stored in the wrong space and is fixed with a regression test. A GPU test covers a rotated ink layer. The look of rotated text and shapes on screen is unchecked.
- [x] The contract covers custom colours, the metadata seed, held updates, undo exceptions and a PDF with every page removed.
- [x] D94 ink rotation and scale, from the knob to reload, replicas, undo, cuts, restyling, paste, and attaching across turned frames.
- [x] Strokes stretch in one direction with side handles or Shift, as in Tauri, with one undo step (`stretch`). The nib grows evenly where Tauri deforms it (D94).
- [x] D96 is implemented. The old anchor keys and the in-page `ink` map are no longer read, and stay in the bytes like any unknown field (`admission` superseded_anchor_and_ink_keys_are_ignored_and_kept). Before removal, panics placed on every old path were never reached by the core and editor suites.
- [x] D93 transcription claims, and reload and replica tests for fields that had none (`crates/core/tests/fields.rs`). A generated transcript is no longer an undo step, as in Tauri.
- [x] D101 and D106, from the independent contract review: a node keeps its text through concurrent kind changes, two peers converting one paragraph keep one copy, a block turned into a page survives a reload, and writers refuse what a reader hides (`contract_findings`, `page_nodes`, `admission`). Readers for the older PDF, audio, tile, media string and text string forms are gone. Setting an audio block back to an earlier recording shows that recording's captions at once, as a reload does (`blocks` shared_captions_merge_and_stay_with_their_recording). 846 tests pass.
- [x] D100 and D102 to D105: a moved piece leaves its siblings, repeated records of one UUID read the same live and after a reload, a piece whose parent cut was undone follows the source stroke, equal boundaries become aliases, and wide lengths no longer use `hypot` (`contract_findings`, random runs in `contract`). 860 tests pass.
- [x] Pieces that move together are not written for each other. In a release build with every piece placed, attaching 2,000 cut pieces takes 2.29 s against 2.44 s before D100, with the same bytes, and one move in a 4,000-piece layer 2.9 ms against 2.4 ms. Dragging free strokes together with page ink no longer moves the wrong stroke (`contract_findings`, `anchor`). 892 tests pass.
- [x] Attaching and releasing many strokes is no longer quadratic. In core, 2,000 cut pieces on a page take 13 ms each way, from 1.8 s and 13.2 s, and on a PDF 19 and 48 ms (`ink_order`). Through the selection bar's action, 2,000 strokes attach in 16 ms to a page that holds 10,000, from 455 ms.
- [x] Raise and lower in the selection bar, and images from a web address with their `sourceUrl` (`reorder`, `authoring_ui`, `fetch_image`). 870 tests pass. Not checked in the running app or over real HTTPS.
- [x] D109: ink drawn over an image on a page or PDF is above it, and attached ink can be raised and lowered (`ink_order`, editor `reorder`, random ink runs in `contract`). `pageInk` is removed. 905 tests pass. Not checked on screen.
- [x] Page export draws ink in the on-screen order (`page_export`). Replacing a PDF's source updates its attached ink at once, as a reload does (`ink_order`).
- [x] Adding a stroke no longer walks the whole array: 0.01 ms attached and 0.001 ms free at 100,000 strokes (yrs `the_tail_hint_changes_no_update`). The next draw still rebuilds the paint order, 3.2 to 3.8 ms at 100,000 attached strokes.
- [ ] Moving a frame to another layer puts its ink directly above it, under images there. The app has no control for such a move yet.
- [x] D107 and D108: code blocks run inside table cells with linked output cards, and two peers changing one later cell block add no duplicate (`cell_code`, `code_ui`, random runs in `contract`). Not checked on screen.
- [x] The contract gives the key, type, range and default of every block, node, table and anchor field. The tables were written from the code. An independent check of each cell is part of 2.10.
- [ ] The app must call `CanvasView::set_live_peers` once it has a live session. Until then another device's claim never shows as active. Resuming after a restart is tested below the UI only.

- [x] Second contract review: all findings are resolved. D110, D111 and the reading defects are fixed with a test each in `review_findings`, and weaker parity rows have stronger tests. The extended damage run found one more defect, a piece that did not follow its parent live when the route turned unreadable, which is fixed too. It then passed five runs of 1,000.
- [x] Final contract review at `8a0a9a3`: one blocking finding and nine smaller ones, all resolved with tests in `review_findings` and `contract`. When a UUID is in several buckets, only copies that show count, also when a layer is deleted or comes back. A document with such a repeat is read whole again on every change; normal documents pay nothing (100,000 strokes load in 7.1 ms before and after). One random run had shown a PDF ink radius of 80 in core and 76.8 in the independent reader. The reader lacked the contract's rounding of scaled radii; core was right. 1,000 random documents per test and all 976 tests pass.

### Release checks on hardware

These need real devices or a person at the screen and do not block the storage format.

- [ ] Pen pressure, event rates, pixels and latency with a real pen.
- [ ] GPU frame time for mixed layers, wide ink, repeated edits with compaction, and large layers.
- [ ] The look of rotated text and shapes, mixed text sizes, images, flags and tiles on screen.
- [ ] Toolbar placement, link opening, native dialogs, drag and drop, and screen readers.
- [ ] Audio decoding on iOS, Android and Windows, and the web build in a browser.
