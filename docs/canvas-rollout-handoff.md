# Canvas rollout handoff

For Phase 5. The Tauri app works on version 1, on branch `rs-storage-migration` of the Tauri repository and `tauri-canvas-integration` here. Both are pushed, the Tauri app at `0589f1ef` with core pinned to `93ab0ea`. No real library was converted.

## Before anything can be built elsewhere

The converter fix of H17 has to be pushed and pinned first, because `93ab0ea` refuses ordinary notes with handwriting on a page. After every change to core:

1. Push it and put the commit in both `myelin-core` and `migrate` in `src-tauri/Cargo.toml`. If the branch is squashed or rebased when it is merged, pin the merged commit, because the old one can disappear.
2. Move the ignored file `src-tauri/.cargo/config.toml` away, regenerate `Cargo.lock` and the canvas module, and run both test suites.

This repository has been public since 2026-12-27, so the build servers fetch it without a key. If it becomes private again, they need a read-only deploy key. The workflows have not run since the change.

The website needs none of this. It uses the built module that is committed in the Tauri repository.

The release workflow checks that the committed module was built from the pinned commit, so the module and the native side cannot differ. The website does not check it.

Core and the converter are fetched from `93ab0ea`, which exists only on the branch `tauri-canvas-integration`. Merge it with a merge commit or tag it, because deleting the branch after a squash would break every build.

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
