# Canvas integration testing

What was run for the Tauri app on canvas version 1, and what was not. Results of 2026-12-26 on an Apple silicon Mac. Numbers for speed and memory are in [canvas-integration-benchmarks.md](canvas-integration-benchmarks.md).

## Automated

Run from the Tauri repository. The module has to be built first.

| Command | Result |
|---|---|
| `yarn build:canvas` | builds the module |
| `yarn test` | 1,402 passed, 2 skipped (2026-12-27) |
| `yarn typecheck`, `yarn lint` | pass |
| `cargo test --workspace` in `src-tauri` | 226 passed (2026-12-27). `recovers_actual_native_crashes_and_webview_reports_after_restart`, which this work did not touch, failed once while both suites ran together and passes otherwise |
| `cargo test -p myelin-core -p editor -p migrate -p client` in this repository | 1,213 passed (2026-12-27) |
| `cargo clippy --workspace --all-targets` | no errors, 22 warnings about style |

The closing changes were checked in a clean clone too, without the local override: the module check, typecheck, lint and both suites pass with the published core `93ab0ea`.

The main checks, and where they are:

| What | Where |
|---|---|
| The page in the editor always equals the stored page, after random edits on two devices, with undo | `packages/editor/src/canvas-core/page/binding.test.ts` |
| Changes handed to the editor add up to the whole canvas | `packages/editor/src/canvas-core/canvas-core.test.ts` |
| Undo, locks, layers, media, attached elements | `document.test.ts`, `store.test.ts`, `anchoring.test.ts`, `pdf.test.ts` beside it |
| Stroke outlines cover the pen's line without holes | `src-tauri/canvas-wasm/src/outline.rs` |
| Conversion, skipped notes, two devices, late edits, live peers | `src-tauri/src/repository_engine/tests/canvas_v1.rs` |
| A Google Drive conversion cut off at every upload in turn and finished by either device | the same file |
| A Tauri device and the Rust app's repository share one converted library, both editing | `tests/native_sync.rs` beside it |

## In the running app

A development build on a scratch profile (`dev.scratch.*`), never a real library. The library held the 26 converter fixtures, converted by the app.

| Checked | Result |
|---|---|
| Every fixture opens and shows its elements | yes. The two damaged ones are refused by name |
| Pen, eraser, shapes held to snap, select, move, resize, copy, paste, undo, redo | as before |
| Page: insert, type, ink that follows its line, undo, reload | as before |
| Text box, flag, picture pasted, formula, code run with linked output cards, PDF page inserted | as before |
| Version history lists and restores | yes |
| 24 of 26 exports made by the original app import with equal content | the other two are the damaged ones and leave nothing behind |
| App killed (`kill -9`) 0.3 s after typing | the text is on disk |
| Web view process killed | the window reloads and the note is complete |
| The Rust core reads every note the app wrote, with its media | yes |
| Website canvas in Chrome: ink, page text, reload, two tabs live, undo per tab | yes |

A second round on 2026-12-27, on two new scratch profiles, with input events sent by a script:

| Checked | Result |
|---|---|
| Pen, text box, page text, list, inline formula, code run with its output card | work and are saved |
| The formula edited in place, undone and redone | one formula each time |
| An audio element locked while empty, then given its audio and a transcript | both kept and playable after a reload. The bytes were written by the script, not recorded |
| The page reloaded and the note opened again | the same content |
| A version restored, then drawn on, then `kill -9` | the restored note, the new stroke, and the replaced state as a version |
| An old library with a mark that the app had ended while converting one note | the other notes convert, that one is named with the reason, and "Try again" converts it |

The release build of the clean clone, wrapped as an app with its own identifier, on macOS on 2026-12-27:

| Checked | Result |
|---|---|
| A converted library, a LaTeX note and a PDF note | open and render |
| Command-Q right after a stroke, sent by a tool | the app quits, the stroke is there on the next start, nothing is left pending |
| Quit from the menu with a dialog open | quits |
| The PDF note exported | three pages with both strokes |

The bundle was not signed or notarized, and the updater was not run.

A third round on 2026-12-27, a development build on two new scratch profiles, with input events sent by a script and Quit sent by macOS:

| Checked | Result |
|---|---|
| A stroke stretched to four times its height, the note closed and reopened | the two pictures are the same file |
| A recording left running while the graph is open, then stopped | 14 seconds, stored and still there after reopening. The sound came from a generator, not a microphone |
| Page text, a pasted picture, a figure, ink on both, lines added above | the ink moves with each, also after undo, redo and reopening |
| The figure made smaller | the ink keeps its distance from the figure's top and does not shrink |
| A code block with a `#` line copied and pasted, then run | two code blocks, one output card |
| A PDF pasted, drawn on, made larger | the strokes scale with it |
| Eraser | removes the stroke |
| An old version restored, then the newer state again | both complete, the replaced state is kept as a version |
| The folder made read-only, a stroke drawn, Quit twice | refused with the message both times |
| The folder made writable again, Quit | quits, and the stroke is there after the next start. Before the fix of H4 this needed a restart that lost the stroke |
| An old library of 27 notes, 3 of them damaged on purpose | 24 converted, 3 named and left as they were. The 24 originals hold the same documents |
| A converted note drawn on, typed in, closed, reopened | both edits are there |
| A damaged note put right on disk, then "Try again" | converted and opened |

The text box, flag, code and picture checks ran with the screen locked, so they show behaviour and not looks.

## Independent review

Three reviewers read the finished work without its history: data safety, the editor binding, and lost features. They found these, which are fixed and tested:

- A device with edits it had not synced could not convert a note that another device had converted, once a background sync had run. The edits stayed out of reach.
- A Google Drive conversion cut off between a note and its media record lost the media for good. No other device could finish one cut off inside a media upload.
- The original of a note was kept only by the run that converted it, not after a retry or on another device.
- New and imported pages had no margin.
- A note made from a template that was not converted could not be opened.
- One unreadable note stopped a whole export. Exports now leave it out and name it.
- Markdown exports had dead links in place of pictures.
- The transcript of a locked recording was shown and then lost. A transcription begun before the lock is now stored, and no new one is offered while locked (P18).

Random edits by the reviewer (130 runs, and more with two devices) found no difference between page and document.

Two more read the closing changes of 2026-12-27, one for storage and sync, one for the editor and lifecycle. Neither found a P0 or P1. Fixed from it: an erased stroke that a concurrent upload to Google Drive brought back is erased there again. Left as beta limits: a recording whose note is replaced while another tab is open goes on until the tab is opened or closed, and then lands in the recovered note; the message after renaming a page says that no links were changed, although those in the open note were; a rename that fails for another reason goes back without a message.

## Not tested

- Windows and Linux: core and the converter compile for Windows. The app itself was not built or run.
- Android and iOS: the app's library compiles for both at `0589f1ef`. The app was not built or run on Android.
- A recording from a real microphone.
- iOS: the app compiles, and memory limits were measured on an iPad earlier with a test page. The finished editor has not run there.
- A real pen, touch, IME composition by a person, a 120 Hz screen.
- Real GitHub and Google Drive accounts. The tests use local servers that behave like them.
- The changed build workflows, which need a push.
- The settings list of skipped notes and the message that conversion needs a connection, with a synced library, by hand.
- The new workflow `check.yml`. It runs on a pull request.
- Two running apps editing one note live. The tests connect two engines without the network.
