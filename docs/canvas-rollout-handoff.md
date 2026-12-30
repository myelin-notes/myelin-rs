# Canvas rollout handoff

For Phase 5. The Tauri app works on version 1, on branch `rs-storage-migration` of the Tauri repository, with core pinned to `59e4d9e` on `main` here. No real library was converted.

## Before anything can be built elsewhere

Nothing is missing: a clean clone builds on macOS. Do not build from the older pin `93ab0ea`: it refuses ordinary notes with handwriting on a page (H17). After a further change to core:

1. Push it and put the commit in both `myelin-core` and `migrate` in `src-tauri/Cargo.toml`. If the branch is squashed or rebased when it is merged, pin the merged commit, because the old one can disappear.
2. Move the ignored file `src-tauri/.cargo/config.toml` away, regenerate `Cargo.lock` and the canvas module, and run both test suites.

This repository has been public since 2026-12-27, so the build servers fetch it without a key. If it becomes private again, they need a read-only deploy key. The workflows have not run since the change.

The website needs none of this. It uses the built module that is committed in the Tauri repository.

The release workflow checks that the committed module was built from the pinned commit, so the module and the native side cannot differ. The website does not check it.

## To settle during the rollout

The app has working defaults for these, so none of them blocks a beta.

- How long `.before-version-1` stays. Nothing deletes it now.
- What to tell people with several devices. An app without version 1 stops syncing a converted library and shows its notes as unreadable. All devices should update first.

## Order for a beta

1. One tester with a copy of a library. Compare note count, search and pictures before and after.
2. One tester with two devices and GitHub, both updated, one with edits it has not synced.
3. The same with Google Drive, with the network cut during the conversion.
4. iPad, Android, Windows and Linux, each opening a converted library and a new one.

## If something goes wrong

- A note that cannot be converted keeps its old file and is named in the settings. "Try again" converts it once its file or the converter is fixed (P21).
- The old files are in `.before-version-1` of the library's folder on every device that replaced one. There is no rollback (P20). If a conversion turns out wrong, fix the converter and convert the note again from that file.
- A released app cannot open a converted note.

## Replacing the Tauri app with the native app

Both apps use the same folders below their data folder (`repositories/local`, `repositories/github/<key>`) and the same `manifest.json`, `repository.json` and `files`. Journals, unsaved edits, sync state and upload queues differ. `repository::handoff::adopt` settles that once, before the repository is opened, and records it in `.handoff.json`.

State is the Tauri app's when one of its own files is there (`.native-sync.json`, `.native-journal.json`, `.native-updates`, `.native-media-unused.json`, `.converting`, `outbox.json.sync-status.json`) or every entry of `outbox.json` is of a kind only that app writes. A file that cannot be read is never a reason to discard it.

| Found | What happens |
|---|---|
| Local, Tauri state | The journal is replayed and unsaved edits are written into their notes. Then the state files move to `repositories/.tauri-handoff/local` |
| GitHub, Tauri state | The whole folder moves to `repositories/.tauri-handoff/github/<key>`, and the library is downloaded again |
| Native state, or a new folder | Opened as usual |
| Both apps' state, an unknown queue, or synced notes without any state | Refused, unchanged |
| Local work that cannot be read, a recovery error, or notes in the old format | Refused, unchanged. The Tauri app has to repair or convert it first |
| Notes still in the data folder itself, or an unfinished move | Refused, unchanged. Opening the Tauri app once, newer than 0.4.7, moves them |
| Google Drive | Refused, unchanged. There is no client for it. Choosing the local repository in the settings still works |

### What is lost

Only for a synced repository, and only at this one moment: every edit, new note, deletion, settings change and picture the Tauri app had not uploaded. The native app does not show them and never sends them. A note whose deletion was not uploaded comes back. The files stay in `.tauri-handoff`, which nothing reads or deletes. A local repository loses nothing.

Upload everything in the Tauri app before replacing it, and nothing is lost.

### The first sync

The old copy is not reused, because nothing in it says which notes the remote has: opened without its queue, it would upload the notes whose upload was given up. Until the download succeeds the library is shown as unavailable, not as empty, and cannot be edited. Without a connection it waits, also across restarts. The first sync writes `repository.json` again with the same settings. It changes no note, record or media on the remote.

Unused media is not collected while `.before-version-1` or `.native-updates` holds anything, because this app cannot read every reference in them. Nothing removes `.before-version-1`, so in a library that has it, unused media stays for good.

### Before the release

- The two apps have different identifiers, so different data folders. The release must either take over the Tauri app's identifier or copy its data folder first. Nothing here looks in the other app's folder. On iOS and Android only the same identifier and signature gives access to it.
- The Tauri app keeps the choice of repository in the web view's storage and the GitHub sign-in in Stronghold. The native app reads neither: people choose the repository and sign in again. Until then the native app shows the local repository, also to people whose library is on Google Drive, because it does not know their choice. Carrying that choice over is part of the release.
- Google Drive needs a client before its users can be moved.

The folders in `crates/core/tests/fixtures/tauri-handoff` were written by the Tauri app's engine. To write them again, run this in its `src-tauri`, with a folder that does not exist yet:

```
MYELIN_HANDOFF_EXPORT=<folder> cargo test --lib export_for_the_native_app -- --ignored
```

## Known gaps

Macs below 13.3 can install the update and then cannot use it. The owner accepted this (P19).

Everything found and its state is in [canvas-integration-hardening.md](canvas-integration-hardening.md).

| Gap | Consequence |
|---|---|
| Drive has no way to publish many files at once | During a conversion other devices can meet a half-converted library. They wait or finish it |
| A crash or reload of the page | Edits it had not handed over yet are lost |
| A damaged note that also has unsaved edits on disk | It cannot be restored to a version, because that would delete the edits |
| The workflows have never run on this branch | Open a pull request first: `check.yml` runs there |
| Windows, Linux, Android and the finished iPad app were never run | Step 4 above. On Android, try a video or PDF over 20 MB |

## Legacy code that stays, and until when

| Code | Needed for |
|---|---|
| `crates/migrate`, `yrs` in `src-tauri` | converting, and reading notes that cannot be converted |
| `yjs` in the Tauri repository, `import/legacy-note-json.ts` | JSON exports and templates made before version 1 |
| `pages/onboarding/default.myelin-template` | is in the old format and is converted for each new user. Export it again before the converter goes |
| `mcanvas` in file type checks | libraries that are not converted |

It can go when no supported release can meet an old library or export.
