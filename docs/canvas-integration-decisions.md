# Canvas integration decisions

Phase 4: the Tauri app on [canvas version 1](canvas-schema.md). Earlier decisions: D1 to D118 in [canvas-schema-decisions.md](canvas-schema-decisions.md), M1 to M8 in [canvas-migration-decisions.md](canvas-migration-decisions.md).

## P1 — Where the document lives

The webview edits a Yjs document synchronously, and the native side keeps a second copy for saving, sync and live peers. Both must become `myelin-core`.

- A compiles core to WebAssembly for the webview, and links core natively for the repository. The same split as today, with core at both ends and only updates crossing.
- B keeps the only document in the native process. The webview holds a projection, applies edits optimistically and sends operations over IPC.

Evidence: [benchmarks](canvas-integration-benchmarks.md). Both are fast enough on a Mac. Core compiles to wasm unchanged. Page edits are addressed by node index and byte offset, and free strokes by array index, so queued operations go stale in B unless core gets operations addressed by id with an expected revision. ProseMirror, anchoring (`drawable-canvas.ts:397`) and gesture cancel (`select-tool.ts:641`) read or undo the document synchronously. The website's `/try` canvas has no native process.

Selected A by the owner on 2026-12-26, as recommended. Conditions from the owner:

- Edits stay synchronous. The two instances exchange incremental updates only.
- Before the bindings are built: compare memory with Yjs, measure webview and native memory together, measure what stays after closing and switching documents, test iOS limits as early as practical, and prove that a document survives a webview crash or reload.
- Both builds of core come from one source revision.
- Memory is a priority. P1 is opened again if a platform turns out to have a hard limit.
- A new minimum system version or a change to the content security policy is a separate decision, asked before it is built.

## P2 — How the public Tauri repository gets the private crates

`myelin` is public and `myelin-rs` is private. Tauri needs `myelin-core`, `migrate`, the patched `yrs` and `hayro`. `migrate` also compiles a test file of core by path.

- A is a cargo git dependency pinned to a commit. Works today without changes. CI needs a read-only key, and nobody else can build the app from source.
- B moves the four crates to a public repository that both apps depend on. Anyone can build, no key is needed, and the code becomes public for good.

Evidence: a scratch crate built core, migrate and yrs 0.26 together from a pinned commit, including the path to the test file.

Selected A by the owner on 2026-12-26, as recommended.

## P3 — Oldest supported systems

The app declares iOS 15.0 and macOS 10.15. Its interface already needs more: Tailwind 4.2 is built for Safari 16.4 and Chrome 111, and Vite 7 compiles for Safari 16 by default. WebAssembly under a content security policy needs `'wasm-unsafe-eval'`, which Safari has since 16 and Chrome since 97 (MDN compatibility data).

- A raises the declared minimum to iOS 16.4 and macOS 13.3, the releases that shipped Safari 16.4.
- B keeps iOS 15.0 and macOS 10.15, and allows WebAssembly there through `'unsafe-eval'`.

Not checked: how many testers are below A, and whether the macOS updater would offer the new version to a Mac that cannot run it.

Selected A by the owner on 2026-12-26, as recommended.

## P4 — Content security policy for WebAssembly

The policy has no `script-src`, so scripts fall under `default-src 'self'` and WebAssembly is blocked. Measured in a scratch Tauri app: it runs with `script-src 'self' 'wasm-unsafe-eval'`.

- A adds `script-src 'self' 'wasm-unsafe-eval'`. Allows compiling WebAssembly, and nothing else new.
- B adds `script-src 'self' 'unsafe-eval'`. Also allows `eval` of text, which turns an injection bug into running code. Works before Safari 16.

P3 B needs P4 B. P3 A works with either.

Selected A by the owner on 2026-12-26, as recommended.

## P5 — How ProseMirror edits reach core

Today `y-prosemirror` compares the whole page after each edit and writes the difference to Yjs. Core needs its own binding, addressed by paragraph and text offset. Both options run after each edit, write only what changed, and then compare the page with core and repair the editor if they differ.

- A follows paragraphs through ProseMirror's own position mapping, and takes the exact changed range from the edit. Splits, joins, moves and table columns are recognised as such.
- B compares the page before and after and works out what changed from the content alone, as `y-prosemirror` does.

A keeps the identity of paragraphs, so another person's edits, attached ink and gaps stay with the right one after a split, move or paste. It is more code. B is smaller and cannot miss an edit, but guesses between similar paragraphs and repeated letters, and a wrong guess rewrites content someone else is editing.

From reading both code bases, no prototype.

Selected A by the owner on 2026-12-26, as recommended.

## P6 — Which engine stores a Tauri repository

Tauri's engine and core's repository write the same `files/` folder but differ in the rest. Core's does not open a repository with a Tauri outbox that has entries, ignores Tauri's journal and `.native-updates`, never flushes to disk, and has no Google Drive.

- A keeps Tauri's engine and gives the document work inside it (merge, snapshot, links, text, media) to core. Most of the engine treats a note as bytes already.
- B replaces it with core's repository, after adding flushing, Google Drive and an import of Tauri's outbox and journal.

A is the smaller change and keeps tested crash recovery. Two engines remain, and both must follow the same file rules. B leaves one engine, but rebuilds what protects unsaved edits during the same phase as the format change.

Selected A by the owner on 2026-12-26, as recommended.

## P7 — How pen strokes look while drawing and after

Tauri outlines strokes with perfect-freehand each time it draws them. Version 1 stores the finished shape: a centre line with a radius per point.

- A uses core's pen in the web view from the first point, so the line under the pen is the line that is stored, and the same in the Rust app.
- B keeps perfect-freehand for the live line and converts it when the pen lifts.

A changes the feel of the pen slightly for Tauri users, by an amount not yet measured. B keeps the live feel, but the line can shift when the pen lifts, and two pen models stay in use.

Selected A by the owner on 2026-12-26, as recommended.

## P8 — Deleting a page with attached elements

Tauri deletes every element attached to a deleted page. The Rust app deletes the page's ink and leaves attached blocks on the canvas.

- A keeps Tauri's behaviour, as one undo step. If anything attached is locked, the page and everything on it stay, because core refuses to delete such a page (D18).
- B leaves attached blocks in place, as the Rust app does.

Selected A by the owner on 2026-12-26, as recommended. The question said that only the locked element would stay behind. That was wrong and was corrected afterwards.

The Rust app now follows A too.

## P9 — Notes with several layers

- A draws layers in order, hides hidden ones and refuses edits in locked ones. New elements go to the top visible, unlocked layer. No layer controls.
- B adds a layer panel to Tauri.

Selected A by the owner on 2026-12-26, as recommended.

## P10 — Type name of a version 1 note

- A writes `myelin`, as the converter and the Rust app do. Tauri accepts both names wherever it checks for a note. Older Tauri versions list these notes as unsupported.
- B keeps `mcanvas` and tells the format from the header alone. The Rust app and core's sync would have to learn the old name.

Selected A by the owner on 2026-12-26, as recommended.

## P11 — A note that cannot be synced

One unreadable note makes every sync in Tauri fail, without naming the note.

- A skips that note, leaves its local and remote copies unchanged, names it in the app, and syncs the rest. A skipped note must never count as synced or deleted.
- B stops all sync, but names the note.

Selected A by the owner on 2026-12-26, as recommended.

## P12 — A library that is not converted yet

- A shows its notes for reading only and offers to convert the library.
- B keeps the old Yjs editor until the library is converted.

The owner chose neither on 2026-12-26 and answered: "why would there be old notes? shouldn't they be converted completely?" Read as: a library is converted completely before it opens, so the app has one editor, for version 1. An unconverted library shows a step to convert it, started by the person, because this phase must not convert anything by itself. Notes the converter refuses are named and their originals kept. This reading was told to the owner, who has not confirmed it.

## P13 — Drawings saved by the website's try-it canvas

- A converts the saved drawing in the visitor's browser and keeps the old copy.
- B starts blank. The old drawing stays unread in the browser's storage.

Selected B by the owner on 2026-12-26, against the recommendation of A.

## P14 — How live edits stay out of an unrelated copy

Two devices can hold copies of one note with nothing in common, when each converted it on its own or one restored a version.

- A every edit names the history it belongs to. A device refuses edits from another history and asks for edits it missed.
- B each history gets a live session of its own, so such copies never meet.

Selected A on 2026-12-27, as recommended.

## P15 — What restoring a version does on other devices

- A the restored version replaces the note everywhere. A small marker under `layers._metadata` tells which copy is the newer one. Edits that were not synced become a "(Recovered edits)" note, and remote content that a restore overwrites is saved as a version first.
- B restoring is an ordinary edit that merges with what others do.

Selected A on 2026-12-27, as recommended. The marker is an addition that version 1 allows and older readers ignore.

## P16 — Files that undo can still bring back

- A a file that an open note has used is not removed before the note closes.
- B cleanup stays as it is, and undo stores the file again when it is missing.

Selected A on 2026-12-27, as recommended.

## P17 — Two people editing one inline formula at once

Every change to an inline formula replaced it, so two changes at once left two formulas.

- A the formula stays and its latest value is stored on it, as D108 does for the kind of a block. One of the two changes wins. This adds a reading rule to version 1, which has not shipped.
- B duplicates are found and removed after merging. The format stays, but a formula that someone meant to add can be deleted.

Selected A on 2026-12-27, as recommended.

## P18 — A recording that is locked before it ends

- A the recording and its transcript are stored despite the lock. Only an empty recording slot can be filled this way, once. This is an exception to D18.
- B locks stay absolute. The recording goes into a new element beside the locked one, and the transcript waits until it is unlocked.

Selected A on 2026-12-27, as recommended.

## P19 — Macs older than macOS 13.3

The updater does not check the system version, so these Macs can install a version they cannot use. The owner accepted this on 2026-12-27. No bridge release, and the update file keeps its Mac entries.

## P20 — No way back from version 1

The converter refuses a note it would lose content from, and the originals stay in `.before-version-1`. The app offers no rollback. If a conversion turns out wrong, the converter is fixed and the note is converted again from its original. The owner approved this on 2026-12-27.

## P21 — Notes the converter refuses

- A they can be tried again, and nothing else. The old file stays where it is, so a later converter can take it.
- B also a button that saves the old file for the person.

Selected A by the owner on 2026-12-27, against the recommendation of B. The owner added a rule: 99.99% of notes must convert, only really strange ones may be refused, and nothing more is built for those.

"Try again" now converts again for every refused note, in the settings and on the note itself. Before, it did so only for a note that had ended the app.

## P22 — An old synced library without a connection

- A converting needs a connection, and the app says so plainly.
- B old notes are shown for reading only until there is one.

Selected A by the owner on 2026-12-27, as recommended.

## P23 — Renames and flag edits while a note cannot be read

- A the unreadable note is left out and named, the others change.
- B nothing changes, and the app names the notes that stop it.

Selected B by the owner on 2026-12-27, against the recommendation of A. The links are now changed before the note's own name, so a stopped rename leaves the name as it was too, also over MCP. "No" in the question about links still renames only the note. A page's title is already saved when its links are looked at, so there the title stays and no link changes.

From here on the owner left product decisions to the implementer (2026-12-27).

## Choices made without a question

Each follows from an approved decision, or has one reasonable answer. Listed so that they can be challenged.

| Choice | Reason |
|---|---|
| Version 1 updates between live peers have message types of their own (4 update, 7 whole document) | Released apps drop types they do not know, so an update can never reach a legacy document |
| Two version 1 documents without common history are never merged, on disk, in sync or between peers | Converting one note twice gives two histories. Merging them would double the content |
| Late edits from a device that missed the conversion become a separate note, "… (Recovered edits)" | M3 |
| The files from before a conversion stay in `.before-version-1` | Nothing is deleted in this phase |
| The convert dialog offers "Not now". The library then stays closed to editing | P12, and nothing converts by itself |
| The sweep that raised pages to content format 3 is gone | The converter reads formats 1 to 3 itself |
| The rewrite that moved inline media into files is gone | Conversion does it |
| The JSON export and the template format are version 2. Version 1 files still import, through the converter | The export lists version 1 fields |
| The clipboard accepts only the new format. A copy made in an older app is refused | Copies are short-lived |
| OneNote pages are built as a legacy document in memory and then converted | One path builds canvases from foreign ink |
| A new note has one layer | P9: Tauri has no layer controls |
| Tauri accepts note records without `links` and derives the links itself | The Rust app does not write them |
| Undoing a recognised shape brings back the stroke as it was drawn | Tauri's behaviour before. The Rust app removes the shape |
| A note that fails to import from an old export leaves nothing behind | A blank note under its name would look like the import had worked |
| Quitting waits until open notes are saved | An edit is saved only after the media it refers to, which can take a while for a large file |
| A new transcription is not offered for a locked recording. One that this device had begun finishes | P18 |
| A note that ended the app while it was converted is left alone until the person asks again | Trying it at every start would keep the app from opening |
| An export leaves out notes it cannot open and names them | One damaged note stopped the whole export |
| Every device keeps the old file it replaces in `.before-version-1`, not only the one that converts | An interrupted conversion is finished without that device knowing it was the one |
| The built module is committed to the Tauri repository | Asked for by the owner on 2026-12-26, so that the website builds without Rust and a key. The app still needs this repository for its native side (P2) |
