# Canvas migration integration

For Phase 4 (Tauri on version 1) and Phase 5 (moving beta users). What the converter does is in [canvas-migration.md](canvas-migration.md). It converts and checks documents. It does not decide when that happens, tell users, publish or replace anything.

## Calling it

`crates/migrate` is a Rust library, so Tauri's Rust side can call it without a webview or a second process.

```rust
let legacy = Legacy::open(Some(&stored), &pending_updates)?;
let converted = migrate::convert(&legacy, &media)?;
let validation = output::validate(&legacy, &converted, &media);
if output::publishable(validation, &converted.report) {
    // may replace the legacy document
}
```

| Input | |
|---|---|
| `stored` | The bytes of `files/<id>.myelin`. Pass `None` if there is no file, never empty bytes. |
| `pending_updates` | Every edit not yet folded in: `.native-updates/<id>/*.update` and the journal. `repository::Repository::load` collects them the way Tauri does. |
| `media` | An implementation of `Media`, which answers a SHA-256 name with bytes, "not there" or an I/O error. It is asked for one file at a time. |

| Output | |
|---|---|
| `converted.bytes` | The version 1 file. |
| `converted.media` | Files that were inside the document, as SHA-256 and bytes. Write them before the document. |
| `converted.report.media` | Every file the result refers to and whether it was found intact. |
| `converted.report.notes` | What did not carry over exactly, by element id. |
| `legacy.revision()` | The edits this result contains. Store it to recognise later legacy edits. |

`output::run` does all of this for a whole repository and writes a separate copy. It shows the order a real migration needs.

Catch panics around `convert` and `validate`, and run them on a thread with a large stack. The tool treats a panic as a failure of that one document.

## Telling the formats apart

A version 1 file starts with `MYELIN\x01\x01`. Nothing else is version 1. `Legacy::open` answers `AlreadyMigrated` for such a file, so running a migration again changes nothing.

The header is the only guard. Its payload without the header merges into a legacy document without an error, so no code may strip the header and hand the rest to Yjs.

The note's own record changes too: `fileType` goes from `mcanvas` to `myelin`. A stored version also needs a new `sourceRevision` and `byteLength`, because Rust checks both on restore. `output::run` writes these.

## Order of publishing

1. Take the repository lock that Tauri's native side uses, so the source cannot change.
2. Convert and validate. Keep the legacy file until the end.
3. Write new media, flushed to disk.
4. Write the version 1 file under a temporary name and flush it.
5. Check that the source has not changed (`Repository::unchanged`). Drop the result if it has.
6. Rename the file, then write the note's record.
7. Delete `.native-updates/<id>` last. Edits left beside a version 1 file are answered with `Mixed`, never merged.

A crash before step 6 leaves the legacy document as it was.

## Media cleanup

Tauri's cleanup does not see references in version 1 files. It would delete media that only a converted document uses. Rust's cleanup stops at the first file without a version 1 header. So cleanup in both apps has to stay off until every document and stored version of the repository is converted.

## One conversion per document

Two devices that convert the same note and then sync show every element twice (M3). One device converts the repository and publishes, and all others download the result.

- Before publishing, the device checks that the remote head is still the one it converted.
- A device with legacy edits nobody else has seen compares its revision with the stored one. If it holds more, those edits become a separate recovered note.

## What Phase 4 has to do

1. Read and write version 1 in Tauri through `myelin-core`, not through a second implementation in TypeScript.
2. Refuse a file with a version 1 header anywhere the old Yjs path still runs, version restore included.
3. Teach media cleanup, search, export and thumbnails to read version 1.
4. Read and insert figure paths by the version 1 rule (M8): `Folder/x.png` from the top of the library, `./x.png` from the note's folder. A leading `/` now means the disk, which Tauri cannot read.

Not in the library yet, because only a real integration shows the right form:

- a call that stages one document with its media (`output::run` handles a whole repository)
- a lock between two runs, progress and cancellation
- a build outside this workspace: `verify.rs` includes `crates/core/tests/contract_reader.rs`

## What Phase 5 has to decide

| Question | Why it matters |
|---|---|
| How old app versions are locked out | An old app can replace a version 1 file: restoring a version uploads without merging. |
| Late edits from old devices | They cannot merge into the converted document. |
| Repositories with a manifest older than version 4 | The current Tauri app opens them as empty and replaces the manifest. The converter refuses them. |
| Google Drive | It cannot publish many files at once, so a half-published repository is possible. |
| Files that are not canvases, and the outbox | The tool counts files and copies neither. A migration in place would leave them alone. |
| Documents that are refused or held back | They need a visible place and a way to try again. |
| Backups | The converter never deletes the source. How long to keep it is a product choice. |
