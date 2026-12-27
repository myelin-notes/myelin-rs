# Canvas rollout handoff

For Phase 5. The Tauri app works on version 1, on branch `rs-storage-migration` of the Tauri repository and `tauri-canvas-integration` here. Neither is pushed. No real library was converted.

## Before anything can be built elsewhere

1. Push `tauri-canvas-integration`, merge it, and take the commit.
2. Put that commit in both `myelin-core` and `migrate` in `src-tauri/Cargo.toml`. The pin there, `e592265`, is older than the code the app needs. It builds here only through the ignored file `src-tauri/.cargo/config.toml`, which points at the checkout next to it.
3. Remove that file and regenerate `Cargo.lock`. Run both test suites again.
4. Create a read-only deploy key on `myelin-rs` and store it as `MYELIN_RS_DEPLOY_KEY` in the Tauri repository. The workflows are prepared (`.github/actions/canvas-core`) and have never run.
5. Decide how the website is built. Its canvas needs the module, which needs Rust and the private repository. Cloudflare Pages probably builds the site today and has neither; its settings are not in the repository. Either a workflow builds and uploads the site, or the built module is published for it. Until then a website deploy fails, including its API functions.

Every tag builds from the pinned commit, so the module and the native side cannot differ.

## Product decisions still open

- When the app asks for the conversion, and what it says. Today it asks on opening an old library, and "Not now" leaves the library closed.
- How long `.before-version-1` stays, and whether people can get at it in the app. Nothing deletes it now.
- What to tell people with several devices. An app without version 1 stops syncing a converted library and shows its notes as unreadable. All devices should update first.
- Website text says the format is "Yjs" and open (`packages/website/src/content/site/*.ts`, two places in each language).
- Whether Macs below 13.3 are offered the update. The updater does not seem to check. The app would not start its editor there.

## Order for a beta

1. One tester with a copy of a library. Compare note count, search and pictures before and after.
2. One tester with two devices and GitHub, both updated, one with edits it has not synced.
3. The same with Google Drive, with the network cut during the conversion.
4. iPad, Android, Windows and Linux, each opening a converted library and a new one.

## If something goes wrong

- A note that cannot be converted keeps its old file and is named in the settings.
- The old files are in `.before-version-1` of the library's folder on every device that replaced one. To go back: close the app, copy a file to `files/`, and set `fileType` to `mcanvas` in the note's `.meta.json`. This was not automated or tried on a synced library, where the remote also holds the converted file.
- A released app cannot open a converted note. Going back to it means going back to the old files.

## Known gaps

| Gap | Consequence |
|---|---|
| Drive has no way to publish many files at once | During a conversion other devices can meet a half-converted library. They wait or finish it |
| Live updates from a peer whose document has another history are applied, only whole documents are checked | Needs two devices with separately made documents of one note, open at once, before they sync. Harmless extra data was the worst found |
| Media unused for 30 days is removed even if an open note could undo back to it | That picture is missing after the undo |
| Cutting and pasting a code block unlinks its output card | The card stays as it was, a new run makes a new one. Dragging the block keeps the link |
| Two people adding a mark to the same text as code | The page shows code with the other mark. Both see the same |
| Two people editing one formula at once | It can be doubled |
| A recording locked while it is being transcribed | The transcript is lost and can be made again after unlocking |
| Someone else edits the text box you are typing in | Your caret jumps to its end |
| One damaged note stops renaming a link target or flag type across notes | As before this phase |
| Restoring an old version on one device is merged away if another device still edits the note | As before this phase |
| Command-Q may skip the wait for open notes | Edits are saved as they are made, so at most a picture still being written is affected. Not verified |

## Legacy code that stays, and until when

| Code | Needed for |
|---|---|
| `crates/migrate`, `yrs` in `src-tauri` | converting, and reading notes that cannot be converted |
| `yjs` in the Tauri repository, `import/legacy-note-json.ts` | JSON exports and templates made before version 1 |
| `pages/onboarding/default.myelin-template` | is in the old format and is converted for each new user. Export it again before the converter goes |
| `mcanvas` in file type checks | libraries that are not converted |

It can go when no supported release can meet an old library or export.
