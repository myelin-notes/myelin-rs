# Canvas migration

`crates/migrate` turns a Tauri canvas document into canvas version 1. It goes one way, runs offline and never changes its source. The choices behind it are in [canvas-migration-decisions.md](canvas-migration-decisions.md), and what happens to each stored field is in [canvas-migration-coverage.md](canvas-migration-coverage.md).

The crate is temporary. When no Tauri documents are left, delete it, `Document::import` and `crates/core/src/doc/import.rs`.

## Steps

1. **Decode.** `Legacy::open(base, updates)` applies the stored file and the edits not yet folded into it. It answers with a document or with the reason it refused.
2. **Read elements.** `canvas.rs` reads the canvas style and every element with the keys, defaults and paint order Tauri uses.
3. **Pages and PDFs.** `page.rs` reads the text the way Tauri's editor does, upgrades page formats 1 and 2, and writes the nodes. `pdf.rs` works out page sizes and order.
4. **Everything else.** Ink, shapes, text boxes and cards convert on their own. An element attached to a page or PDF is placed through the map from step 3.
5. **Write.** `Document::import` stores the results with their original ids, in two transactions: frames first, then what hangs on them.
6. **Report.** Whatever did not carry over exactly is a `Note` with the element's id and a fixed reason. Notes never hold document text.

`verify` then compares the source with the written bytes. Apart from two things it shares no conversion code, so a mistake in steps 2 to 5 is not repeated in the check. They are the upgrade of page formats 1 and 2, whose result is also compared with the stored text (every character but whitespace and Markdown delimiters, with its marks, block kinds and code block ids), and RaTeX, which measures formulas.

Positions may differ by the step version 1 stores them in, 1/128 of a unit for ink, plus the rounding of `f32` at that coordinate.

## What is refused

| Answer | Meaning |
|---|---|
| `AlreadyMigrated` | The file is a readable version 1 document. It is never converted again. |
| `Mixed` | A version 1 file with Tauri edits beside it. |
| `Missing` | There is no file. |
| `Damaged` | The bytes do not decode completely. |
| `Incomplete` | Edits are missing, whether or not the others need them. |
| `UnsupportedVersion` | A Myelin header of an unknown version. |
| `Unmarked` | Version 1 content without its header. |
| `UnknownContent` | Content that neither app writes, or a known name holding the wrong kind of data. |
| `WithoutIds` | Elements from before Tauri gave them ids. |

A document counts as empty only when it decodes completely and holds nothing. Finding no recognised elements is not enough.

## Identity

An element keeps its UUID. So do page nodes, code blocks and shared gaps that have one. A stored id that is not a UUID is hashed into one, the same way each time. Everything lands on one new layer, in Tauri's paint order.

Two conversions of one document do not merge. Convert a document once and share the result (M3).

## Attached elements

Tauri stores a Yjs relative position into the page's XML. While reading a page, the converter records every stored text and where each of its characters went. An attachment is resolved in the Tauri document first and then looked up in that map, so it follows the text through format upgrades. The stored offset is then rewritten so that the element shows where it did.

When the text it was attached to is gone, the element moves to the nearest place Tauri would use. When the page is gone, it stays on the canvas where it was. Both are noted.

## Media

Media stay in their own files, named by SHA-256. References are carried over, and content stored inside a document is returned beside it to be written as a file. Files are read one at a time. A file that is missing or does not match its name leaves the reference in place and marks the document as missing dependencies (M4).

Widget HTML and state are copied as text and never run.

## Running it on a copy

```
cargo run --release -p migrate -- check <repository> [--json] [--document <id>]
cargo run --release -p migrate -- convert <repository> --out <new directory> [--json] [--document <id>]
```

`check` converts and validates in memory and writes nothing. `convert` writes a separate repository that the Rust app opens. The output directory must be empty or come from an earlier run. The source is only ever read. Pending edits and an unfinished journal are applied in memory, as Tauri would apply them on opening.

The exit code is 0 when every document converted, 1 when at least one needs attention and 2 when nothing could run.

| Group | Written |
|---|---|
| Converted | yes |
| Already migrated | yes, unchanged |
| Approved normalization | yes |
| Missing dependencies | yes, never counted as fully successful |
| Invalid input, unsupported content | yes if everything in the document could be checked; no if an element was left out, other than a stroke with no points |
| Unexpected loss | no |
| Validation failure, refused, failed | no |
| Recoverable failure | no; run it again |

Output shows ids and fixed words only. It never shows titles, text, HTML, URLs or file names.

## Recovery

- Each file is written under a temporary name, flushed and renamed. Media come first, then the document, its metadata and last a record in `.migrate`.
- A document without a record is converted again on the next run. One whose source and output still match its record is skipped.
- A document that was edited in the output since the last run is left alone and reported. Its metadata, folders and settings are written again, so do not organise notes in the output before the last run.
- What the source no longer has is removed from the output, unless it was edited there.
- If the source changes while it is being read, the result is dropped and reported as recoverable.
- A record keeps the source's hashes and its edit history, so a later run can tell new edits from the same edits stored differently.

## Limits

- Running out of memory ends the whole run. Values nested more than 1,000 deep are refused as damaged.
- Two runs into one output directory at the same time are not guarded against.
- Files that are not canvases are counted, not copied. Records of deleted notes are copied.
- The Rust app does not show pictures named by a library path yet (M8). The path is kept.
- Results have not been compared as rendered pictures with the Tauri app.
