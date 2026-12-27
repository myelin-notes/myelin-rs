# Canvas integration progress

Phase 4: the Tauri app on [canvas version 1](canvas-schema.md). Decisions: [canvas-integration-decisions.md](canvas-integration-decisions.md). Inventory: [canvas-integration-consumers.md](canvas-integration-consumers.md). Numbers: [canvas-integration-benchmarks.md](canvas-integration-benchmarks.md).

## Baseline, 2026-12-26

| | |
|---|---|
| Rust | myelin-rs `e592265`, branch `main`, clean. Four merged pull requests after the verified `e0ceae6`; fixtures unchanged |
| Tauri | myelin `fc20274a`, branch `rs-storage-migration`, clean |
| `cargo test --offline --locked --no-fail-fast -p myelin-core -p editor -p migrate -p client` | 1,184 `cargo test` cases passed. `client --test sidebar` failed once under load and passed three times alone |
| `yarn typecheck`, `yarn lint` | pass |
| `yarn test` | 1,427 passed, 2 timed out under load and passed alone, 2 skipped |
| `cargo test --offline --locked` in `src-tauri` | 139 passed |
| Golden fixtures | reproduced and read by both readers |

## State, 2026-12-26

The app has one editor, which works on version 1 only. All of it is on `rs-storage-migration` (Tauri, 40 commits after `fc20274a`) and `tauri-canvas-integration` (here), not pushed.

| Part | State |
|---|---|
| 4.1 Architecture | done: P1 to P7 |
| 4.2 Inventory | done, with what became of each row in [canvas-integration-consumers.md](canvas-integration-consumers.md) |
| 4.3 Lifecycle and bindings | done |
| 4.4 Rendering and interaction | done |
| 4.5 Strokes and shapes | done, core's pen |
| 4.6 Rich text | done. Yjs and y-prosemirror are gone from the editor |
| 4.7 Anchoring and layout | done |
| 4.8 All element types | done |
| 4.9 Undo | done, one history for each note |
| 4.10 Persistence and recovery | done, killed app and killed web view tried |
| 4.11 Media | done |
| 4.12 Sync and live peers | done against local servers, not real accounts |
| 4.13 Conversion | done, not run on a real library |
| 4.14 Version history | done |
| 4.15 Search, links, MCP, clipboard, import, export, templates, website | done. The website cannot be deployed yet, see the handoff |
| 4.16 Platforms | macOS run. iOS compiles. Core compiles for Windows and Android. **Windows, Linux, Android and the finished iPad app were not run** |
| 4.17 Performance | measured on macOS: opening and zooming faster, memory about half, pen and typing level |
| 4.18 End to end | done both ways |
| 4.19 Independent review | done, findings fixed |

What was tested and what was not: [canvas-integration-testing.md](canvas-integration-testing.md). What has to happen before a release: [canvas-rollout-handoff.md](canvas-rollout-handoff.md).

Page heights need no decision. Tauri does not store the laid out height, and the Rust app writes it from its own layout.

## Known facts

- Live sessions need no decision. Released apps drop message types they do not know (`live/protocol.ts`, `decodeMessage`), so version 1 updates get a type of their own and cannot reach a legacy document.
- Core's edits return nothing when refused (locked, bad offset, missing node). A binding that ignores this shows content the document does not have.
- Every edit call of core is its own transaction. One paste or table command is several.
- Two people editing one formula at once duplicate it, because core replaces the whole object. Tauri merges today. Not covered by an approved decision. From reading, not run.
- Core labelled several local writes as remote: widget state, flags, the first canvas style or colour, audio claims and transcripts, the first text in a table cell, and anchors after an undo. `watch_local` skipped them, so the native app did not see them as changes to save. Fixed in core with a separate label.
- `declare_color` holds one pending colour. A write with several new colours keeps only the last.
- `migrate` catches panics, so it has to run natively.
- A version 1 file with a `.native-updates/<id>` folder beside it, even an empty one, stops released Tauri apps from opening the repository (`store.rs:394`). The published order in [canvas-migration-integration.md](canvas-migration-integration.md) can leave that after a crash.
- That document also says Tauri's media cleanup would delete files used only by version 1. Released apps stop the whole cleanup at the first version 1 file instead (`media_cleanup.rs:59` at `fc20274a`). Older releases were not checked. The app of this phase reads the references of both formats.
- Before this phase, restoring a legacy version over a version 1 file replaced it. The engine now refuses.
- Until this phase, a web view killed by macOS or iOS was never reloaded, because the app's crash handler replaced Tauri's own reload. Tested on macOS in a debug build with its own data, by killing the web process right after a stroke: without the fix the window stays dead; with it the app returns to the library and both strokes are in the note. iOS, Windows and Linux were not tested, and Windows and Linux have no reload.
- After any reload the native side keeps the old page's open notes and their documents until the app quits, because only the page itself unsubscribes (`repository_engine/mod.rs:641`).
- An edit goes to the native side as soon as it is made (`session.ts`, `drainNative`), so a crash of the web view can lose only updates still in that queue.
- `migrate`'s test `values_nested_too_deeply_are_damage_not_a_crash` overflows its stack when built with `CARGO_INCREMENTAL=0`, and passes with incremental builds. Values 1,000 levels deep need more than a 2 MB stack in that debug build. A release build of core in wasm loads 990 levels and refuses 1,100 with an error, so the web view is not at risk. A build server that turns incremental builds off would fail this test.
- `search_text` includes deleted PDF pages, as Tauri's index does today.
- One version 1 note can stop all sync in the current engine: `cycle` fails every time, other notes' edits stay queued, and the message does not name the note. Seen with a legacy edit queued over a note that another device converted. Nothing was lost in two cycles. To be settled with the decision on the repository engine.
- The app can be run with separate data: `MYELIN_TAURI_DEV_PORT=1535 yarn tauri dev --config '{"identifier":"dev.scratch.myelintest"}'`. The identifier sets the data folder, the port separates the web view's storage.
- Undo needs no new decision. D35 approved one history per document, so Cmd-Z in a page can undo a stroke made after the last page edit. Tauri keeps separate histories today, so testers will see this change.
- Core is pinned to `e592265`, which lacks this phase's changes to core. Until they are pushed and the pin is moved, `src-tauri/.cargo/config.toml` (ignored by git) points at the checkout next to the repository. `src-tauri/Cargo.lock` was written with that override and must be regenerated without it before a commit.
- `yarn dev` and `yarn build` now build the wasm module first. Build servers need the `wasm32-unknown-unknown` target and a read-only key for `myelin-rs`; none of the workflows were changed yet. The website will need the same once its canvas uses core.
- For the rollout: Tauri's updater does not appear to check the system version, so a Mac older than 13.3 could install a version it cannot start. To be checked before a release.

## Core defects found and fixed here

- Applying a remote update could crash. One device deletes a layer that holds a page with ink on it and undoes that; the other gets both in one update, and core read the freed stroke list of the old layer. Reproduced in `crates/core/tests/attachment_races.rs`, fixed in `doc/page_ink.rs`. The native app has the same bug until it includes this fix.
