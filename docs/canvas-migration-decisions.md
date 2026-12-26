# Canvas migration decisions

## M1 — Where the converter lives and what reads the legacy document

The converter must read Yjs documents with ProseMirror pages in three formats and write version 1 through `myelin-core`. The only normalizer for page formats 1 and 2 is TypeScript in the Tauri app.

- A is one Rust crate in myelin-rs, `crates/migrate`, that reads the legacy document with the vendored yrs and writes with `myelin-core`. Page formats 1 and 2 are normalized by a port of about 790 lines of TypeScript. The TypeScript code becomes the independent oracle in tests.
- B is a hybrid. TypeScript in the Tauri webview decodes and normalizes the document and emits a neutral form, and a Rust crate builds version 1 from it. No port is needed, but conversion depends on a webview, and native Rust cannot read legacy documents.

Evidence: 100,000 strokes of 60 points (172 MB) decode in 0.32 s in Rust with a peak of 985 MB. In JavaScript 50,000 strokes (86 MB) take 0.63 s to decode, and produce 67 MB of JSON to pass to Rust, with a peak of 842 MB before Rust starts.

The TypeScript normalizer has a defect: an emoji before a formula or note link shifts or drops characters. Option B would have to fix it, and option A must not copy it. In option A the oracle test therefore excludes those inputs and checks them against hand-written results.

Selected A by the owner on 2026-12-23. It serves stored versions and people who skip the bridge release, keeps the TypeScript code as an independent check, and is retired by deleting one crate. Implementation in progress.

## M2 — How a converted stroke gets its centreline

Version 1 draws a stored centreline with radii and may keep the input points beside it. Tauri stores only the points and draws them with perfect-freehand on every load. The approved losses cover differences from stabilization, not from Tauri's simulated pressure or its different width curve.

- A stores the centreline and radii that perfect-freehand computes, with the points as samples. It needs about 80 lines of perfect-freehand's maths in Rust.
- B runs the points through the Rust pen, as parity row S1 describes. The pen moves from `editor` to `core`.

Evidence, 480 synthetic strokes at zoom 1, no GPU render: the median difference in inked area is 3.9% for A and 15.9% for B, and for handwriting 7.8% and 56%. A slow stroke of 585 points takes 5.8 KB with A and 3.8 KB with B, against 15.8 KB in Tauri. A fast one of 60 points takes 0.8 KB with either. No current editor path draws a stroke again from its samples, so neither changes look on a later edit.

Selected B by the owner on 2026-12-23, against the recommendation of A. Converted strokes look like strokes drawn in the Rust app, and old handwriting changes visibly. The points are kept as samples. This is an approved change of appearance, so validation compares strokes by their samples, style and transform, and reports the drawn difference separately. Implementation in progress.

Found in the audit: the evidence above is for zoom 1 only. The pen smooths over a distance on screen, Tauri smooths per sample, and Tauri does not store the zoom. Converting at zoom 1 flattened small writing made at zoom 5 to about half its height. The converter now estimates a zoom for each stroke, never below 1, at which the pen smooths a typical step as strongly as Tauri did. Small writing then keeps 92 to 98% of its height at every zoom, against 93 to 98% in Tauri. The choice of pen is unchanged.

## M3 — Several devices with copies of one document

Two conversions of one document do not merge: after a sync every element is there twice. An old device can also hold edits that no other device has seen.

- A converts a repository once. The first device to publish wins, checked against the remote head, and the others drop their own result and download. Edits found later on an old device are converted into a separate recovered note.
- B lets every device convert, with output that is byte-identical for identical sources. Devices whose sources differ still end with a recovered note.

Evidence: the same input converted twice and merged gives two layers with every element repeated. With a fixed client id and no other change, two runs give different bytes, because map entries are written in hash order, and the replicas then differ permanently.

Selected A by the owner on 2026-12-23. The converter library does not coordinate devices. It gives the rollout what that needs: a source fingerprint, a history comparison and a converted-already answer. Publishing once per repository, and a safeguard for Google Drive, which cannot publish many files at once, belong to Phase 5.

## M4 — Missing or damaged media

An image, PDF or recording names its file by SHA-256. The file can be missing or fail its hash.

- A converts the document and keeps the reference. The element keeps its place, shows a placeholder, and works again if the file arrives. If its size is stored nowhere else, the element cannot be written and is reported.
- B refuses the document until every file is there.

Selected A by the owner on 2026-12-23. The document is reported as having missing dependencies, never as fully successful. Implementation in progress.

## M5 — Stored versions of a note

Tauri keeps up to 32 versions of a note, each a full document in its own file. They can be in any page format.

- A converts every version with its note. The version's `sourceRevision` and `byteLength` are rewritten to match, because Rust checks them on restore.
- B leaves versions in the Tauri format and converts one when it is restored.

Evidence, by reading: Rust's media cleanup stops with an error at the first file that has no version 1 header, so with B it would never run. With B the converter also has to stay in the app for good.

The owner approved A, as recommended. The tool writes versions on every run.

## M6 — Page content that Tauri's editor would delete

Some stored page content does not fit Tauri's current page schema, for example a link mark from an older format or a block where none is allowed. Opening such a page in Tauri deletes that content, sometimes a whole paragraph for one bad mark. A page that was never opened since still holds it.

- A follows Tauri and drops it, with a count in the report.
- B keeps its text as plain paragraphs, with a note in the report.

Evidence, run against Tauri's editor library: one unknown mark deletes the whole text run it is on, and an invalid block deletes its subtree.

The owner approved A, against the recommendation of B. The app then behaves the same before and after migration. Such content is counted as `EditorDeletes`, an approved normalization, and is not written. The converter never changes the Tauri file, so the content stays there for as long as that file is kept.

## M7 — Inline code that is also a link, bold or struck through

Tauri keeps other marks on inline code. Imported and pasted Markdown makes them often, for example ``[`open()`](https://example.org)``. Version 1 reads a code run as code alone ([contract](canvas-schema.md), page nodes), and parity row M4 wrongly calls the two the same. The converter first reported such documents as fully converted while the link was gone.

- A keeps the contract. The text stays code, and its link, bold, italic and strikethrough are lost and counted in the report.
- B lets a code run carry other marks. One reading rule in the contract and in `read_marks` changes, and the editor has to draw them together. Stored files keep their form, because the keys can already stand side by side.

Evidence, run through Tauri's own Markdown parser: link, bold and strikethrough on code are all stored and survive a reload.

The owner approved B, as recommended. The contract, the core reader and writer, Markdown paste and the converter keep the other marks. Editing works as in Tauri: turning code on clears the others, and they are not added to code. They can be removed from it.

Correction: the owner was told that no frozen fixture holds such a run. `10-page-nodes` does: its code run also stores `bold: true`, and the reviewed reading in `10-page-nodes.txt` shows code alone. The owner was asked again and approved changing that one line to `{bold: true, code: true}`. The `.myelin` bytes are unchanged.

## M8 — Pictures on a page that name a library file

A figure in Tauri can hold a path such as `/Folder/x.png`. Tauri looks the file up by folder and name each time it shows the page, and shows pictures and videos. The Rust editor reads the same text as a path on the disk. The converter keeps the text, but holds the whole document back.

- A looks the file up while converting and stores a copy of the picture as media. The picture shows at once in Rust. It no longer follows the file when that is replaced, videos have no place in version 1, and a path that finds nothing stays text.
- B keeps the path as it is, and both apps look it up in the library. Nothing changes in the file and the picture follows it. The Tauri port keeps its lookup. Rust needs one of its own, and until then shows no picture there.

Evidence, by reading `media-path/resolution.ts` and `blocks/page/widget.rs`. How many real notes hold such a path is unknown.

The owner chose B with a rule of their own. A path that starts with `/` is a file on the disk. One that starts with `./` counts from the note's folder in the library. Any other counts from the top of the library. Tauri's paths all count from the top, so the converter removes the leading `/`: `/Folder/x.png` becomes `Folder/x.png`. The Rust editor already reads `/` from the disk and draws a placeholder for the rest, so its library lookup is still to be built. The Tauri port must read and insert paths by the same rule.
