# Canvas integration hardening

The record for finishing Phase 4. Every finding stays here with its evidence. Decisions made on the way are P14 onwards in [canvas-integration-decisions.md](canvas-integration-decisions.md).

Statuses: Open, Investigating, Awaiting owner decision, Implemented, Verified, Externally blocked, Accepted by owner. Implemented is not verified.

## Where the work stands

Started 2026-12-27 from Tauri `d11e087f` (`rs-storage-migration`) and Rust `260d04d` (`tauri-canvas-integration`), both clean and both pushed. Free disk: 37 GB.

Baseline on the untouched trees, all passing: `yarn typecheck`, `yarn lint`, `yarn test` 1,339 and 2 skipped, Tauri workspace 182, Rust packages 1,192.

## Closing Phase 4

Started 2026-12-27 from Tauri `0589f1ef` and Rust `2b48657`, under a beta standard set by the owner: P0 (realistic loss, corruption, no build) and P1 (regressions in ordinary use, hangs) are fixed, P2 is fixed when small, P3 is closed as a beta limit with a reason. Exhaustive tests of hardware and rare combinations are not required.

Every point that was still open, with its final state. "App" means tried in the running app on a scratch profile on 2026-12-27.

| Point | From | Class | Disposition |
|---|---|---|---|
| Notes with handwriting attached to a page were refused as "would lose content": 26 of 40 made notes with 200 strokes on a page 3,000 units from the origin | H17 | P0 | Fixed and verified in `crates/migrate`: tests, 210,000 made notes. Pinned |
| A note with a resized flag, or an image whose file never decoded, was refused | H17 | P1 | Fixed and verified: test. Pinned |
| Leaving a note while it records lost the recording. Also in the released 0.4.7 | new | P0 | Fixed and verified: tests, app |
| Android media as JSON numbers: 5, 20, 50 and 100 MB took 196 MB, 771 MB, 1.9 GB and 4.9 GB on the native side | H12 | P0 on Android | Fixed: sent in pieces of 256 KiB. Tests only, no device |
| A failed save blocked the library until the app was quit, so freeing the disk did not save the waiting edits | new | P1 | Fixed and verified: test, app |
| Google Drive lets one upload replace another, and the lost edit was never sent again | H10 | P1 | Fixed and verified: test, for additions and deletions |
| Repaired media is not uploaded, the cached copy shares its bytes, and one file missing on the remote stopped all sync | H10 | P1 | Fixed and verified: `tests/media_repair.rs` |
| Updater waits without end for another window | H4 | P1 | Fixed and verified: tests. No real update was run |
| Refusal to quit through the main thread | H4 | P1 | Already resolved and confirmed: app, refused twice in a row, then quit |
| Unevenly stretched ink looks different after reopening | H14 | P1 | Fixed and verified: tests, app (the pictures before and after are the same file) |
| A copied code block with a `#` line was pasted as a heading. Older than the port | H11 | P1 | Fixed and verified: tests, app |
| Refused notes had no way to be tried again | H10 | P1 | Fixed and verified (P21): test, app |
| No place to type after another app removes the last paragraph | H14 | P2 | Fixed: a click below adds a line. Tests |
| A recording was lost when the library was switched | new | P2 | Fixed, from reading. No test |
| Live sessions of a page that was reloaded | H12 | P2 | Fixed: test with a local endpoint, not two devices |
| Damaged local note with edits, deleted remotely | H10 | P3 | Not a defect: tested, the note is named and the rest syncs |
| Ink on a figure | H14 | P2 | Already resolved and confirmed: app, it follows text added above and a reopen |
| Several outlines of one path in the PDF export | H14 | P2 | Already resolved and confirmed: `overlapping_outlines` |
| Shape on another layer than its page, erased | H13 | P3 | Acceptable beta limitation: Tauri cannot make such a note |
| Renames and flags with an unreadable note | H11 | product | Accepted by explicit owner decision (P23), implemented |
| Old synced library without a connection | H10 | product | Accepted by explicit owner decision (P22), implemented |
| What the backup holds | H10 | P3 | Acceptable beta limitation: the whole old note with its unsynced edits, on each device that had one. A device set up later has none |
| Cut, quit, reopen, paste does not link the output card | H11 | P3 | Acceptable beta limitation: run the code again |
| Input methods in text | H11 | P2 | Acceptable beta limitation: tests with a stand-in. Not tried by a person |
| Files kept until quit after a reload, an unregistered open note, the 30 days between two scans | H3 | P3 | Acceptable beta limitation: files stay longer, none go early |
| `check.yml` and the changed workflows have not run | H1, H2 | P2 | Acceptable beta limitation: every step passes in a clean clone on macOS. They run with the first pull request |
| Importing an old JSON export or template on Android sends numbers too | H12 | P2 | Acceptable beta limitation: only large old exports |
| Old page formats (before 0.4) with something attached and unusual Markdown, a transcript whose recording was undone, media missing together with a repair | H17 | P3 | Acceptable beta limitation: refused, the note stays as it was |
| Nesting in the legacy reader | H16 | P3 | Acceptable beta limitation: needs a file made to do it |
| Onboarding template in the old format, `mcanvas` in analytics | H15 | P3 | Acceptable beta limitation: it is converted on use |
| Windows, Linux, Android, iPad not run | H12 | | Not tested. For Phase 5 |

Small limits seen on the way, all P3: the width in the selection toolbar is stale after a stretch until the note is reopened; a click below a figure does nothing while the page is being edited; an edit over MCP is not held back while an input method composes; an edit queued in the moment of a library switch, and widget state in the last 300 ms before quitting, can be lost; a page that hangs needs a force quit; settings and records on Google Drive are last writer wins, as before.

## Findings

### H1 — The app builds only with a local file that git ignores

- Severity: critical. Status: Implemented. Verified on macOS in a clean clone, not on the build servers.
- Source: `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`, `src-tauri/.cargo/config.toml`.
- Reproduction: clone the branch and run `cargo metadata --locked` in `src-tauri`. Cargo refuses. `yarn build:canvas --check`, which the release workflow runs, exits with 1.
- Cause: the pin `e592265` predates `watch_updates` and other calls. The lockfile was written with the override in place, so four packages (`myelin-core`, `migrate`, `yrs` 0.28.2, `hayro`) have no source in it.
- Fix: pin a pushed commit and write the lockfile without the override. With `260d04d` the lockfile resolves with `--locked`, and the committed module matches.
- Evidence, 2026-12-27, in a clean clone with only the pin, the lockfile and the script of H2 changed: 182 native tests pass, typecheck and the production front end build pass, 1,338 of 1,339 frontend tests pass and one timed out (H6). A release build and the workflows were not run.
- The release build of that clone was run on macOS too, see [canvas-integration-testing.md](canvas-integration-testing.md).
- Evidence with the pushed pin `93ab0ea`, 2026-12-27, in a clone without the override: core is fetched without a key, the module builds and its check passes, 212 native and 1,379 frontend tests pass, 2 are skipped, typecheck and lint are clean. The Tauri commit is `0589f1ef`.
- Evidence with the final pin `59e4d9e` on `main`, 2026-12-27, in a clone without the override and with the closing changes: the module check passes and the module is unchanged, 226 native and 1,402 frontend tests pass, 2 are skipped, typecheck, lint and formatting are clean.
- Rejected: Cargo's `paths` override, which leaves the lockfile alone. It drops `yrs` 0.26, and Cargo announces that it will become an error.

### H2 — The check for a stale canvas module misses most changes

- Severity: high. Status: Implemented. The stamp in the repository is written from the pinned commit. The new workflow `check.yml` has not run.
- Source: `scripts/build-canvas-wasm.mjs`.
- Reproduction, each in an isolated copy with the old script. Not noticed: other features of a dependency in core's workspace manifest, another build profile, an edited `canvas_wasm.js`, a replaced `.wasm`, a new file under `src` that is not `.rs`. Noticed: source edits in core and in the vendored `yrs`.
- Cause: the fingerprint covered `.rs` files, manifests and versions only, and nothing about the result. It also resolved without `--locked`, so it repaired a broken lockfile instead of failing. The website had no check.
- Fix: the stamp also records features, the build profile, every file under `src`, core's commit and the hash of each generated file. `--check` uses `--locked`. `--check-committed` needs no Rust.
- Evidence, 2026-12-27, Rust 1.100.0 on macOS: the clean clone builds the module from the pinned commit, and a second directory gives the same bytes. The new script notices each of the cases above, a moved pin, edited `canvas-wasm` sources and a lockfile written with the override. The same sources through the override give the same fingerprint. Another operating system was not compared.

### H3 — Undo can bring back a file that was already removed

- Severity: medium, rare, permanent when it happens. Status: Implemented as P16 A, reviewed. Not tried in the app.
- Source: `src-tauri/src/repository_engine/media_cleanup.rs`, `referenced`, `clean` and `settle_removed`; `src/lib/sync/repository-media.ts`, `put`.
- Sequence, read from source: a note stays open, a picture is deleted, and more than 30 days pass with daily syncs. Cleanup removes the file. Undo shows the picture from memory, but nothing stores the file again, so it is broken when the note is opened next. The same happens when another device removes the file.
- Cause: cleanup counts stored documents, unsaved updates and originals, not what an open note can undo.
- Also found: `put_media` of a file that is already stored does not reset its 30 days, so a file in use again can still be removed before the next daily scan. The system clock jumping ahead by 30 days removes everything already marked. A file that arrives alone from a live peer is not shown until the note changes, because `retryMissing` waits for the note's own id.
- Not affected: the clipboard, which carries the bytes.
- Fix: the engine keeps every file an open note has pointed at since it was opened, through its own cleanup and through removals by other devices. Storing a file again restarts its 30 days. Any change to the library makes an open note look again for files it still lacks. No edit is sent before the engine knows the note is open.
- Tests: four in `tests/canvas_v1.rs`, one each in `native-session.test.ts` and `session.test.ts`. Each fails without its part of the fix.
- Open: a page reload keeps its files until the app quits. If the engine could not be told that a note is open, edits are saved without this protection. A file used again and dropped again between two daily scans keeps its old 30 days.

### H4 — Quitting can skip saving

- Severity: high. Status: Verified on macOS.
- Source: `src/lib/sync/shutdown-gate.tsx`, `src/lib/updater.ts`, `tao` 0.35.3 `app_delegate.rs`.
- Cause: Command-Q, Quit in the menu and in the Dock, and logging out send `terminate:`. `tao` answers only `applicationWillTerminate:`, so the web view is never asked to save. Installing an update skips it too. The gate also closes the window when saving failed.
- At risk: a recording in progress, edits waiting for their media, and a failed save. An edit the native side has acknowledged is on disk.
- No decision needed: quitting waits until open notes are saved, which is already on the list of choices.
- Fix: `src-tauri/src/quit_gate.rs` answers `applicationShouldTerminate:` by closing every window, which saves, and quits after the last one. A failed save keeps the window open with a choice. An update saves and closes every window before it installs. A note that could not be saved on close stays open in the background and is tried again.
- Tests: `session.test.ts` and `updater.test.ts`. Tried in a development build on a scratch profile: Quit from the menu and the Dock, a slow save, a failing save, two windows, a dead web page, a reload while quitting, and an update with a stand-in.
- Corrected in review, after those runs: the refusal reached AppKit from a worker thread. It now goes through the main thread. Tried in the app: the refusal shows, and shows again on the next Quit.
- Tried in a release build on macOS: Command-Q right after a stroke, sent by a tool, and Quit in the menu.
- Not tried: "Quit anyway" during a save that hangs, logging out, a recording in progress, a real update, Windows.
- The updater gives another window 60 seconds and then says so. Trying again uses the update it already has.
- Found while trying it: after a save failed and reading the library back failed too, every later save was refused until the app was started again. The only way out was to lose the waiting edits. Each operation now tries to read the library back first (`repository_engine/mod.rs`, `reopen`). Test: `failed_durability_blocks_more_writes_then_replays_the_delta_on_reopen`, which fails without it.
- Leaving a note no longer ends its recording. It is stored in its own note and library on return, on a library switch and on quitting (`audio-recording-lifecycle.ts`).
- Limit: a crash or reload of the page still loses the edits it had not handed over.

### H5 — Unsaved edits are dropped when a note is replaced

- Severity: high. Status: Implemented, reviewed. Not tried in the app.
- Source: `src/lib/sync/session.ts`, `invalidateNativeDocument`, which emptied the queue of edits that were not saved yet.
- Fix: the edits become a note named "(Recovered edits)" next to the original. If that cannot be stored, the session stays open and tries again every 10 seconds, and before quitting.
- Found in review: a note replaced while it was closing still lost its edits. Fixed.
- Found in review, in the Rust app: typing while the recovered note was being written made a second one with the same content. The later edits now go into the first.
- Tests: three in `native-session.test.ts`, one of them for edits that were saved just before the replacement, which make no second note, and one in `crates/client/tests/workspace.rs`.

### H6 — A frontend test times out on a busy machine

- Severity: low. Status: Verified.
- Source: `packages/editor/src/canvas-renderer.test.ts`, "fades lines in and out without popping as the zoom changes".
- Reproduction: `yarn test` in the clean clone while Rust compiled. 1,338 passed and this one ran over its 5 s.
- Cause: it called `expect` for every grid line at every zoom step, which took 3.5 s with nothing else in the test run. It now checks the largest jump of each step once. A stricter limit still makes it fail.

### H7 — Separately converted notes count as the same document

- Severity: critical. Status: Verified by tests in both apps. Not tried in the running apps.
- Source: `src-tauri/src/repository_engine/document.rs`, `same_history`; `crates/core/src/doc/style.rs`, `metadata_seed`.
- Reproduction: the four tests of unrelated documents in `repository_engine/tests/canvas_v1.rs`, once their notes have a background colour. Sync and a live peer then merge the two: `["ours", "theirs"]` instead of `["ours"]`.
- Cause: two documents counted as related when they shared any CRDT client. Core writes style and colour metadata as client 0 in every document, and the converter does so for each note with a background or a custom colour. A stray update also left its sender in the state vector at clock 0.
- Fix: `Document::shares_history` in core ignores client 0 and clock 0, and Tauri uses it. The test notes now always have a background.
- Tests: `a_shared_style_does_not_relate_two_documents` in `crates/core/tests/save.rs`, and three of the four engine tests. The fourth is H8.
- The Rust app's own sync checked no history at all. It now follows an unrelated remote note, and edits that were not sent become a note of their own, "(Recovered edits)", as in Tauri. An open note is read again instead of being merged, and its unsaved edits are kept the same way, at quit too. A new note starts with a layer, so that two devices' first edits to it are related. Tests: three in `crates/core/tests/sync_github.rs`, four in `crates/client/tests/workspace.rs`.
- Known: an empty note the Rust app made before this has no layer, so first edits on two devices at once give a recovered copy. Editing while a replacement downloads can give two copies, the second with everything of the first. Nothing is lost in either case.

### H8 — Live edits are accepted from an unrelated document

- Severity: high. Status: Implemented as P14 A, reviewed. Not tried between two running apps.
- Source: `src-tauri/src/repository_engine/live.rs`, `receive`.
- Reproduction: `an_edit_from_an_unrelated_document_changes_nothing`, which failed until this was built. The edit was stored as waiting data that nobody sees, and uploaded.
- Also: updates from peers carry no generation, so a late one reaches the document that replaced the old one. Missing updates were not asked for until the peers connected again.
- Fix: message 4 carries the sender's lineage (restore marker and state vector) before the edit. An edit from another copy is refused. If that copy was restored since, the receiver syncs at once. If something is missing, message 8 asks for it, at most every 2 seconds per note while nothing arrives. The check and the edit are tied to one generation of the document. Edits that syncing brings and that are passed on to live peers carry it too.
- Tests: `a_missed_live_edit_is_asked_for_and_sent`, `live_edits_do_not_cross_a_restore_and_syncing_settles_it`, `a_missed_edit_is_asked_for_when_a_peer_passes_on_what_it_synced`. Each was seen to fail with its part of the fix removed, except the first.
- Limit: an empty note made by an earlier build of the Rust app has no writer yet. Edited on two devices, the second one's edits become a "(Recovered edits)" note. New notes get a layer, which prevents it.
- Limit: a state vector does not count deletions. A lost message that only deletes is noticed with the next exchange or sync, not at once.

### H9 — A restored version does not stay restored

- Severity: high. Status: Implemented as P15 A in both apps, reviewed. Not tried in the running apps.
- Source: `src-tauri/src/repository_engine/version_history.rs`, `remote.rs` (`pull_canvas`).
- Read from source, not run through two engines yet: a device that already has the newer note keeps it, says nothing, and brings it back everywhere with its next edit. If both have the note open, this can happen at once. This is wider than the handoff says.
- Also: a restore uploads over edits that the restoring device had not downloaded. For a version from before the conversion, those edits can be lost on every device.
- Fix: a restore writes a marker, described in canvas-schema.md under "Restored versions". The copy with the higher marker takes the place of the other on every device. Unsent edits to the other copy become a "(Recovered edits)" note. Remote content that the restoring device had not seen is saved as a version first.
- Found while building it, in both apps: a restore during a running sync marked the downloaded edits as seen, and the next upload replaced them without saving them. Fixed.
- Found in review, all in Tauri, reproduced and fixed. The Rust app does not have them:
  - A restore during a sync that brought a later restore was recorded as if this device had seen the other copy. The two devices then stayed apart.
  - Restoring over a note that sync had skipped as damaged replaced the good remote copy without saving it. The damaged file, kept as a version, could never sync.
  - On Google Drive the replaced copy was uploaded, but the record that lists it came after the note. A restore cut off in between lost it. Versions and their records now go before the notes.
- Not changed: a damaged note that also has unsaved edits on disk refuses a restore, because writing over it would delete those edits.
- Tests: seven in `crates/core/tests` (`save.rs`, `sync_github.rs`) and eight in `tests/canvas_v1.rs`, one of which cuts a restore off at every write to Drive. Ignoring the marker, not saving the unseen content and recording it as seen each make at least one fail.

### H10 — Conversion and sync recovery

- Severity: high. Status: Implemented, reviewed. Each reproduced by a failing test in `repository_engine/tests/conversion_recovery.rs`.
- One damaged old file stopped all sync on that device. It is now skipped and named, and its bytes are never replaced, also when an earlier backup exists.
- A retry turned an edit into a second "(Recovered edits)" note. The queued edit now records what it was converted into before the upload, and a remote note that descends from that already holds the edit.
- A retry rewrote a recovered note that somebody had edited meanwhile. It is now left alone.
- Notes that cannot be converted no longer make the dialog ask again. Refused versions and missing or damaged media are named with their note.
- Adding the same file again now repairs damaged media.
- Interruption is tested at the backup, staged file and record of each local file, between upload and local publish on GitHub and Drive, at five Drive requests, and at GitHub's first request.
- The report (M4) also stays in the repository settings, for local libraries too, and the dialog shows it when a run failed and a sync then finished the work. A media entry goes when the media is back, added here or synced: `a_conversion_that_leaves_media_missing_or_damaged_says_so`. Not tried in the running app: the dialog and the settings list.
- Media is checked against its name when it is loaded or uploaded. The copy that matches wins on both sides, and the cache is bypassed for it, because a hard link can be damaged with the library file. Media the remote has lost no longer stops sync. Tests: `tests/media_repair.rs`, 7 of 8 fail without the change. Nothing scans the library for damage, and a library that does not sync is repaired by adding the file again.
- An edit that another upload to Google Drive replaced is sent again: `an_edit_google_drive_lost_to_a_concurrent_upload_is_sent_again`.
- Deleting a note remotely while its local file is damaged and has pending edits does not fail the sync: `a_damaged_note_with_unsent_edits_that_was_deleted_elsewhere_holds_up_nothing`.
- The way back from version 1: the owner decided on 2026-12-27 that there is none (P20). The instructions for doing it by hand failed on a synced library and are removed.
- Decided by the owner on 2026-12-27: P21, P22 and P23. No further product question is left here.

### H11 — Editor

| | Finding | Status |
|---|---|---|
| a | Cut and paste unlinks the output card. Copying a code block into a table cell also copied its id | Implemented, reviewed |
| b | Code with another mark on the same text | Not a defect: approved in M7. To be taken off the known gaps |
| c | One inline formula edited by two people is doubled. The original merged it, so this is a regression | Implemented as P17 A, reviewed |
| d | Locking an element while it records can lose the recording itself, not only the transcript | Implemented as P18 A, reviewed |
| e | The caret jumps to the end when someone else edits the text box | Implemented, reviewed |
| f | One damaged note stops renames and flag edits across notes | Implemented, reviewed |

Fixes, each reproduced by a failing test first. `yarn test` afterwards: 1,364 passed, 2 skipped.

- a: `relinkOutput` in `canvas-wasm/src/pages.rs`, called from `canvas-core/page/binding.ts`. The card follows only when no other block holds the old id, in the same undo step. Pasted blocks keep fresh ids (D107). 8 tests in `binding.test.ts`. On a page of 1,000 paragraphs its two parts take 0.02 and 0.23 ms of the 0.8 ms each key costs in a test. Not separated: how much of the second is refreshing the page's text, which happens anyway.
- a: copying and pasting a block was tried in the app with the editor's own clipboard events. A block with a `#` line became a heading, because the plain text was read as Markdown first. HTML from the editor itself is now left to the editor. The app forgets which ids were cut when it quits, so cut, quit and paste does not link.
- e: `elements/text/remote-change.ts` maps the selection, and changes wait while an input method composes. 9 tests in `elements/text/element.test.ts` with a stand-in view. Open: a real input method in WebKit and on iOS.
- f: changed by P23. A rename or flag edit that would touch an unreadable note changes nothing and names the note. Tests in `repository_engine/tests/bulk_edits.rs`, `flag-type-options.test.tsx` and `mcp/tools.test.ts`.
- c: the embed stays and later sources are an attribute on it (D119), on pages and in cells. Tests: two in `crates/core/tests/rich_content.rs`, one in `binding.test.ts`, and the independent reader in `contract_reader.rs`. The golden files are unchanged. The review ran about 4,000 random edits per variant on three devices without a difference. It found that undoing your change to a formula that somebody else has changed since does nothing to the formula and undoes the step before it instead. `yrs` skips steps without an effect, for every value that another person has overwritten, and redo brings the step back.
- d: an empty recording slot that is locked takes one recording and its transcript (D120), in both apps. A transcription this device had begun finishes, and none starts anew. Found in review: undo refused every step after such a recording. Fixed, `a_recording_kept_in_a_locked_block_does_not_stop_undo`. Tests in `fields.rs`, `audio_state.rs` and `document.test.ts`. Tried in the app with audio written by a script, not with a real recording.
- f, open: flags are listed from saved files, so a note whose unsaved edits cannot be read is not reported. Other rename errors are only logged.

### H12 — Platforms and memory

- Macs on 10.15 to 13.2 would install an update they cannot use: the released updater compares versions only, and the manifest names no system version. Status: Accepted by owner on 2026-12-27 (P19).
- A conversion that ended the app was tried again at every start. The note being converted is now named in `.converting`, and one that ended the app is left alone, named, and tried again when the person asks. Quitting and cancelling blame no note. Status: Implemented, and tried in the app with a mark placed by hand. Running out of memory while uploading or applying leaves no such mark.
- A synced conversion held the whole library. It now writes each converted note to disk and uploads one file at a time. With 200 notes and 209 MB of media, planning went from 421 to 4 MB, and 0 instead of 418 MB stay held until the upload. New media is then moved into place from disk; the 285 MB that step took is not measured again. Status: Implemented.
- Android turned media into JSON number arrays when it was stored, about 39 to 49 times its size on the native side. Measured with the same JSON on a Mac, not on a device. The original sent pieces, so this was a regression. Media over 256 KiB is now sent in pieces again on Android. Status: Implemented.
- After a page reload the native side kept the old page's notes open. It now releases them, and a running conversion goes on. Status: Implemented, `tests/page_reload.rs`. Not tried in the app. The old page's live sessions now end too, `a_reload_leaves_what_the_old_page_joined_and_nothing_else`.
- Not run anywhere yet: Windows, Linux, Android, the finished iPad app, macOS 13.3.

### H13 — Precise erasing detaches a shape from its page

- Severity: medium, a regression. Status: Implemented, reviewed.
- Source: `crates/core/src/eraser.rs`, `erase`. The outline becomes free strokes, so the pieces lose the page and the space held for them. The original kept both.
- No decision needed: D68 gives the rule for ink, and the original applied it to shapes too.
- Fix: the pieces become ink attached where the shape was, share its space, and one undo brings the shape back. The stored format is unchanged; `canvas-schema.md` describes what the writer does. Four tests in `crates/core/tests/shared_gap.rs`.
- Beta limit: a shape on another layer than its page still becomes free strokes, because attached ink always shows in the layer of its page. Tauri has no layer controls (P9), so this needs a note with layers made in the Rust app.
- Changed: precise erasing leaves a shape alone when its page is locked, as it does with ink.

### H14 — Test coverage lost in the port

- Status: Implemented, reviewed, apart from the open points. 1,427 tests became 1,339. Every removed case was read and sorted: most were replaced, moved to Rust or belong to behaviour that is gone. `yarn test` now has 1,373.
- The two skipped tests are benchmarks that run only when asked for, and were skipped before the port too.
- Defects found and fixed, each with a test: no place to type after removing the last paragraph below something attached (`page-frame/pm/anchoring.ts`); one element that failed to close kept the others from closing (`canvas-core/store.ts`); a PDF page restored on another device could not be searched (`elements/pdf/index.ts`).
- Tests added, no defect found: exported ink after moving, resizing and turning; PDF pages after a deleted page and a reopen; undo of a deleted page; background results outside undo; a live stroke in view; a pasted image that loads slowly; a background that is not a PNG.
- Not a defect: the blank band above a dropped element. The original and the current code give the same distances for the same drops. The removed test only dropped on line boundaries. No question for the owner is left here.
- Closed on 2026-12-27: ink on a figure follows it in the app. A click below a figure that ends a page adds a line. `overlapping_outlines` covers several outlines of one path. Ink stretched in one direction did look different after reopening (12 against 9.75 units); it now takes its final shape on release, while the preview during the drag still shows a stretched nib.

### H15 — Text that calls the format Yjs

- Severity: low. Status: Implemented on the website in all five languages. The app's error messages no longer say it. Some comments do.
- Also open: the onboarding template is still in the old format, and the analytics of a version restore call the file `mcanvas`.

### H16 — Deeply nested damaged data can overflow the stack in some builds

- Severity: low. Status: Verified for release builds of the version 1 reader and the converter.
- Source: `crates/migrate/tests/source.rs`, `values_nested_too_deeply_are_damage_not_a_crash`.
- Reproduction: the test aborts with a stack overflow when built with `CARGO_INCREMENTAL=0` in debug mode, twice out of twice, and passes in the default build. Conversion in Tauri runs on a large stack of its own.
- Measured in release mode: the deepest value the reader accepts needs between 256 and 512 KB of stack. Threads have 2 MB and the web module 1 MB.
- Open: the legacy reader in Tauri (`yrs` 0.26 from crates.io) has no limit on nesting, as before this project. Not measured.

### H17 — The converter refused ordinary notes

- Severity: critical. Status: Verified, and pinned in the Tauri app with `59e4d9e`.
- Found by an audit of every reason to refuse, after the owner set the rule that 99.99% of notes must convert.
- Cause: the check after conversion compares every pen sample with the old note. A sample attached to a page is rounded to `f32` twice, where the old app left it and where it is placed now, and the check allowed for one. The excess was at most 0.0005 units, which nobody can see, and the more samples a note has the likelier it was refused. The fixtures were too small to show it.
- Fix: allow for both roundings (`verify/geometry.rs`). A page shown smaller than its content is compared by what is on screen, as PDFs already were. A point moved by 0.05 units is still found.
- A flag kept the scale of a resized selection, although the app draws flags at one size. An image is added before its file is decoded, and an empty one stays when that fails. Neither refuses a note any more.
- Tests: `handwriting_attached_to_a_page_converts_wherever_the_page_lies` and `what_the_app_never_showed_does_not_refuse_a_note`. Both fail without the change.
- Measured with made notes: 44 kinds of handwriting on pages and PDFs, 40 notes each, none refused. Random notes with every element: 2 of 150,000 refused, and 0 of 60,000 far from the origin. The two are ink stretched unevenly on a shrunk page.
- Limit: random mixtures of Markdown in the page formats from before 0.4 are refused in 0.8 to 2.6%. Nine ordinary texts, among them pictures, callouts, code and formulas, convert with something attached at every position. A page keeps its old format only if no 0.4 app has opened it.
