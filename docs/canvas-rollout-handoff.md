# Canvas rollout handoff

For Phase 5. The Tauri app works on version 1, on branch `rs-storage-migration` of the Tauri repository and `tauri-canvas-integration` here. Both are pushed up to `d11e087f` and `260d04d`. The hardening of 2026-12-27 is not committed yet. No real library was converted.

## Before anything can be built elsewhere

1. Push `tauri-canvas-integration`, merge it, and take the commit.
2. Put that commit in both `myelin-core` and `migrate` in `src-tauri/Cargo.toml`. The pin there, `e592265`, is older than the code the app needs. It builds here only through the ignored file `src-tauri/.cargo/config.toml`, which points at the checkout next to it.
3. Remove that file and regenerate `Cargo.lock`. Run both test suites again.

This repository has been public since 2026-12-27, so the build servers fetch it without a key. If it becomes private again, they need a read-only deploy key. The workflows have not run since the change.

The website needs none of this. It uses the built module that is committed in the Tauri repository.

The release workflow checks that the committed module was built from the pinned commit, so the module and the native side cannot differ. The website does not check it.

## Product decisions still open

- When the app asks for the conversion, and what it says. Today it asks on opening an old library, and "Not now" leaves the library closed.
- How long `.before-version-1` stays, and whether people can get at it in the app. Nothing deletes it now.
- What to tell people with several devices. An app without version 1 stops syncing a converted library and shows its notes as unreadable. All devices should update first.

## Order for a beta

1. One tester with a copy of a library. Compare note count, search and pictures before and after.
2. One tester with two devices and GitHub, both updated, one with edits it has not synced.
3. The same with Google Drive, with the network cut during the conversion.
4. iPad, Android, Windows and Linux, each opening a converted library and a new one.

## If something goes wrong

- A note that cannot be converted keeps its old file and is named in the settings.
- The old files are in `.before-version-1` of the library's folder on every device that replaced one. There is no rollback (P20). If a conversion turns out wrong, fix the converter and convert the note again from that file.
- A released app cannot open a converted note.

## Known gaps

Macs below 13.3 can install the update and then cannot use it. The owner accepted this (P19).

Everything found and its state is in [canvas-integration-hardening.md](canvas-integration-hardening.md).

| Gap | Consequence |
|---|---|
| Drive has no way to publish many files at once | During a conversion other devices can meet a half-converted library. They wait or finish it |
| A crash or reload of the page | Edits it had not handed over yet are lost |
| A damaged note that also has unsaved edits on disk | It cannot be restored to a version, because that would delete the edits |

## Legacy code that stays, and until when

| Code | Needed for |
|---|---|
| `crates/migrate`, `yrs` in `src-tauri` | converting, and reading notes that cannot be converted |
| `yjs` in the Tauri repository, `import/legacy-note-json.ts` | JSON exports and templates made before version 1 |
| `pages/onboarding/default.myelin-template` | is in the old format and is converted for each new user. Export it again before the converter goes |
| `mcanvas` in file type checks | libraries that are not converted |

It can go when no supported release can meet an old library or export.
