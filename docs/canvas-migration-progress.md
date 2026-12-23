# Canvas migration progress

Phase 3: converting Tauri canvas documents to [canvas version 1](canvas-schema.md). Decisions are in [canvas-migration-decisions.md](canvas-migration-decisions.md).

## Baseline, 2026-12-22

| | |
|---|---|
| Target | myelin-rs `1d7b271`, branch `schema-stabilization`, clean |
| Source | myelin `6512dc59`, branch `main`, clean |
| `cargo test --offline --locked --no-fail-fast -p myelin-core -p editor` | 991 passed, 0 failed |
| `cargo test --offline --locked -p client` | 13 passed, 0 failed |

## Checklist

- [x] Read the storage contract, parity audit and both repositories' instructions
- [x] Baseline tests
- [x] 3.1 Architecture: M1, one crate `crates/migrate`
- [x] Move the pen pipeline from `editor` to `core` (M2): `crates/core/src/pen.rs`
- [x] Core writers that keep given UUIDs and write in bulk: `Document::import`, `import_colors`, `import_locks` in `crates/core/src/doc/import.rs`. 996 core and editor tests pass, 5 of them new
- [x] Skeleton of `crates/migrate`: decoding, element order, pose, anchors, canvas style, report
- [x] Merged and reviewed: ink and shapes (13 tests), repository reader, output writer and `migrate check` / `migrate convert` (12 tests), decoding (4 tests)
- [x] Merged and reviewed: page formats 1 and 2 (matches the real Tauri upgrade on 693 pages and 715 inline texts, except where Tauri loses text), images, PDFs, formulas, recordings, code output, flags and widgets (15 tests), 26 fixtures written by Tauri's own code (`crates/migrate/tests/fixtures/tauri`, scripts in `tests/author`)
- [x] Merged: page text, tables and anchors, all page formats (20 tests), text boxes (4 tests)
- [x] The independent validator (17 tests; every one of its single changes to a result is found). Nothing unexpected on the 26 fixtures or on 300 random documents
- [x] `tests/lifecycle.rs`: all 26 fixtures and 300 random documents convert, validate, open, reload, refuse a second run, edit, undo, redo and sync
- [x] `tests/repository.rs`: a repository of all fixtures goes through the real converter and validator, with the expected group for each, and a second run changes nothing
- [x] Text writing is no longer quadratic (`insert_runs` in the vendored yrs, `write_frag` in core)
- [x] Ink attached to a scaled page falls back to where it was when its page is gone
- [x] 3.2 Detection and decoding
- [x] 3.3 Identity and references
- [x] 3.4 Canvas structure
- [x] 3.5 Strokes and shapes. Measured, not compared as rendered pictures
- [x] 3.6 Rich text, pages, tables
- [x] 3.7 Anchors, also after edits, undo and sync
- [x] 3.8 Remaining element types
- [x] 3.9 Media
- [x] 3.10 Recovery primitives
- [x] 3.11 Dry-run tool
- [x] 3.12 Independent validation
- [x] 3.13 Fixtures
- [x] 3.14 [Benchmarks](canvas-migration-benchmarks.md) on one Mac
- [x] 3.15 Independent audit. Four reports with 36 findings. All are fixed or decided:
  - Ink, media, cards: 8 findings, all fixed with tests. The worst flattened small handwriting drawn at high zoom
  - Detection and recovery: 10 findings, all fixed. The worst converted a document with missing edits as complete
  - Text, tables, anchors: 8 findings. One was decided as M7, the rest are fixed. The worst dropped links from inline code without a word
  - Tests, speed, readiness: 10 findings, all fixed. The worst refused valid old pages, and the check on old pages missed lost marks
- [x] Documents: migration, benchmarks, [integration](canvas-migration-integration.md)
- [x] Document: [coverage](canvas-migration-coverage.md), field by field, made by a reviewer

## Test results, 2026-12-23

`cargo test --offline -p myelin-core -p editor -p migrate -p client`: 1,099 passed, 0 failed. After the audit fixes and M5 to M8: core 578 passed, editor and client 433, `migrate` 122, none failed. Of the 73 frozen fixture files one changed, with the owner's approval: a line of the reading in `10-page-nodes.txt` (M7), and its checksum in `golden.rs`.

## Outstanding decisions

- M1 to M8 are decided and logged in [canvas-migration-decisions.md](canvas-migration-decisions.md).
- Found while building the tool: files that are not canvases are counted but not copied, so its output is not a whole repository. The rollout has to copy them or convert in place.
- To build in the Rust app: finding figure paths in the library (M8).
- Defaults taken, none of which loses stored content: formulas keep the size they have in Tauri, a text box without a colour keeps `#1a1a1a`, web figures and unknown picture formats are kept though Rust cannot show them, and dashes use Rust's spacing.
- Held back and reported, because the current Tauri app does not write them: translucent colours other than the highlighter's, and documents from before element ids.
- For the rollout in Phase 5, recorded here and not decided: edits arriving from old devices after conversion, how old apps are locked out, repositories with a version 3 manifest.

## Known facts

- myelin-core with the vendored yrs 0.28.2 links beside registry yrs 0.26.0 in one binary, and checks for iOS, Android and Windows.
- The vendored yrs decodes a yjs-written document of 100,000 strokes (172 MB) in 0.32 s with a peak of 985 MB.
- Tauri converts page formats 1 and 2 to 3 for live notes at launch. Stored versions are not converted by that pass.
- Old Tauri versions and yjs reject a framed version 1 file. The same payload without its header merges into a legacy document without an error, so the header is the only guard.
- Restoring a version in Tauri uploads it with `replaceFile`, which skips the merge (`remote.rs:518`). An old device can therefore overwrite a converted file with legacy bytes.
- Tauri refuses a repository whose marker is above version 4 (`repository_metadata.rs:342`). Rust accepts only the exact version 4 marker on GitHub, so using this as a lock-out needs a Rust change.
- Two independent conversions of one document do not merge into one. They produce two sets of layers.
- A state vector does not identify a source revision, because deletions leave it unchanged. File hashes differ between yjs and yrs for one document. A revision needs the state vector with the delete set, the hashes of the input files and no pending updates.
- A missing `.myelin` file reads as empty bytes, and a document that is only pending updates shows no elements and no error. Neither may convert to an empty canvas.
- Rust checks a stored version against its `sourceRevision` on restore (`repository/mod.rs:563`), so converting a version must rewrite that and `byteLength`.
- Real Tauri element classes can write fixtures under vitest in Node with small stand-ins for `DOMRect` and `Path2D`.
- From reading, not run: the current Tauri app no longer migrates manifests of versions 1 to 3 (removed in `ea5f3844`). It opens such a repository as empty and the next write replaces `manifest.json` with the version 4 marker.

From the document and media investigations. "Read" means found in code but not run.

- Tauri notes have the file type `mcanvas`. Rust sync accepts only `myelin` or none as a document and treats the rest as opaque files (`repository/sync/mod.rs:69`), so node records need converting too. Read.
- No public core writer accepts a given UUID, and `add_block` refuses values Tauri still shows: widget HTML above 256 KiB, malformed widget state, an empty audio MIME type. The converter needs core writers that keep ids and never drop an element silently.
- The current document is the stored file, then `.native-updates/<id>/*.update`, then the journal, with `\0myelin-media:` references resolved last. Read.
- yjs and yrs ignore trailing bytes: 16 zero bytes load as an empty document. Detection must require that the whole input is consumed.
- An anchored element's own `offsetX` and `offsetY` are stale. Its place comes from the anchor.
- Tauri draws at `offset + rotation × scale × local`, about local zero.
- Order is the background band first, then `zOrder` (array index if not finite), then array index.
- The vendored yrs matches yjs on XML, deletions, pending updates and values, but reads relative positions as byte offsets unless the document uses UTF-16 offsets.
- Rounding a fractional image crop to f32 can push it past the source edge, and Rust then hides the image. Round inwards.
- A KaTeX formula in Tauri is 1.21 times the size of the same formula in Rust, inside a taller box. Copying the box stretches it, so parity row L1 is not "same".
- A figure in Tauri may name a library file by path, such as `/Folder/x.png`. Rust reads that as a path on disk. Read. See M8.
- A blank PDF page without a size is 680 × 880 in Tauri, not 612 × 792 as parity row F7 says. A repeated original page makes Tauri drop the custom order and all blanks. Read.
- Tauri's `.media` files have the same name and hash as Rust blobs and can be reused. Tauri's cleanup does not see version 1 references, so an old app could delete media a converted document needs. Read.

From the text and anchor investigation.

- Tauri's upgrade from page format 2 to 3 damages text that has an emoji before a formula or note link, because `transform.ts` counts code points where the ranges count UTF-16 units. Run: `😀 $x+1$ end` becomes `😀 $`, the formula, `end`, and `😀😀😀 see [[Note]] tail` becomes `😀😀😀 see [[N`, the link, `il`. It is in releases 0.4.0 to 0.4.7. The converter must not copy it. Format 3 pages may already hold the damage, which cannot be told from typed text.
- Opening a page that is still in format 1 or 2 makes y-prosemirror delete what the current schema cannot parse, note link text included.
- Text boxes: Tauri's scale only widens the box in which text wraps. It must go into `w`, not `transformScale` as parity row G5 says. Read.
- Tauri's `fixTables` pads and reshapes invalid tables on screen, so the converter must do the same before mapping cells.
- An element that reserves space in the middle of a paragraph splits it in Tauri. Version 1 stores the place, but the Rust editor opens the gap before the paragraph. This is a display difference, already described in the contract under Text spots, and not a loss in the file. Read.
- The stored `offsetX` and `offsetY` of an anchored element can be used only as the world fallback.

From the ink investigation, on 480 synthetic strokes at zoom 1, without a GPU render.

- Drawing Tauri's points with the Rust pen, as parity row S1 says, changes the look: the median difference in inked area is 15.9%, and 56% for the handwriting strokes. Storing the centreline and radii that perfect-freehand computes, with the points as samples, gives 3.9%. A slow stroke of 585 points then takes 5.8 KB instead of 3.8 KB.
- Parity rows S3 and S4 disagree on the pressure flag. `hasPressure` true and `simulatePressure` not false gives the right widths.
- Size 0, NaN pressure and coordinates beyond 2²³ give no record and no error, so the converter must report them itself.
- `black`, the default colour, is literal black. Only `#191c1e` follows the theme.
- A colour of `rgba(…, 0.3)` is stored as an opaque palette entry with the highlighter bit, because Rust applies 0.3 itself.
