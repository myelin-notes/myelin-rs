# How the Tauri app uses canvas version 1

The Tauri app stores, edits and syncs [canvas version 1](canvas-schema.md), the format of the Rust app. Neither app converts a file made by the other. Why it is built this way: [canvas-integration-decisions.md](canvas-integration-decisions.md). State: [canvas-integration-progress.md](canvas-integration-progress.md). Tests: [canvas-integration-testing.md](canvas-integration-testing.md). Before a release: [canvas-rollout-handoff.md](canvas-rollout-handoff.md).

## Parts

```text
web view                                         native process (Tauri)
┌────────────────────────────────────┐           ┌──────────────────────────────────┐
│ tools, elements, ProseMirror       │           │ repository engine: files, journal│
│   │                                │           │   sync, versions, search, links  │
│ CanvasDocument (TypeScript)        │  updates  │   │                              │
│   │                                │ ◄───────► │   │                              │
│ canvas-wasm → myelin-core          │           │ myelin-core, migrate             │
└────────────────────────────────────┘           └──────────────────────────────────┘
```

Both sides hold the document and exchange only incremental updates. An edit is synchronous in the web view. No TypeScript code reads or writes the storage format: it sees elements with fields.

| Part | Where | Job |
|---|---|---|
| `canvas-wasm` | `myelin/src-tauri/canvas-wasm` | Core for the web view: edits by id, `takeChange` for what changed, page text, pen, clipboard |
| Canvas document | `myelin/packages/editor/src/canvas-core/document.ts` | One open canvas. Records per element, undo, local updates |
| Field translation | `canvas-core/block-fields.ts` | Turns a core block into the fields the element classes use, and back |
| Page binding | `canvas-core/page` | Keeps a ProseMirror document and its page the same (P5) |
| Anchoring | `canvas-core/anchoring.ts` | Attaches elements to text and PDF pages through core |
| Session | `myelin/src/lib/sync/session.ts` | Sends local updates to the native side, applies remote ones |
| Media | `src/lib/sync/repository-media.ts` | Files by SHA-256. Stored before the update that refers to them |
| Repository engine | `myelin/src-tauri/src/repository_engine` | Files, crash journal, GitHub and Google Drive sync, version history, conversion |

## Rules

- Every whole document that crosses a boundary starts with the 8-byte header. The web view never handles the header itself.
- Element ids are UUIDs. Strokes and page text are addressed by position inside core, so TypeScript keeps no positions between edits.
- Core refuses some edits, for example of locked elements, and says so. The caller must check. A record that was refused goes back to what is stored.
- One undo history per document. Remote edits and background results are not part of it. A step ends with `endStep`, or after 500 ms.
- Two documents without common history are never merged.
- Media is on disk before a document refers to it.
- Conversion runs natively only, because it recovers from a crash of the converter by catching panics and needs a large stack.

## Life of an open note

1. The native side loads the file and its journal, and answers with bytes and a generation.
2. The web view opens them in core. Elements that need media ask for it and show a placeholder until it arrives.
3. Each edit produces one update. It is written to the journal, merged into the native copy and sent to live peers.
4. Remote updates arrive from sync or from peers and are applied without an undo step. Ink being dragged keeps its place until the drag ends.
5. Closing saves what is left and frees the document. WebAssembly memory does not shrink, but the next note reuses it.
6. When a note is replaced as a whole, for example by restoring a version, its generation changes and the editor opens it again.

If the web view dies, the app reloads it. Everything the native side received is in the journal.

## Conversion of an old library

The app shows a dialog when a library holds old notes, and the person starts the conversion. Progress is shown and it can be cancelled.

A library on one device only is converted note by note, so an interrupted run leaves every note whole:

1. Read the note and its unsaved edits, convert them, and let the converter compare the result with the original.
2. Check that the note did not change meanwhile. If it did, it stays old and the next run finds it.
3. Copy the original to `.before-version-1`, then write the note, its media and its new record in one commit.

A synced library is converted as one sync, so that every device ends up with the same documents. All notes are converted from the state of the remote head and published together. If the head moved, nothing is published and the run starts again from the new head, three times at most. So the first device to publish wins, and another device downloads its result. Edits that device made to old notes become notes of their own, marked "(Recovered edits)".

GitHub publishes everything in one commit. Google Drive cannot: files are written one by one, each after a check that it did not change. Media and its records go before the notes that use them, so a run that is cut off at any point can be finished by any device. Two devices converting at the same second could therefore both write a note. The later file wins and the other device takes it over, because documents without common history are never merged.

Cancelling keeps what is done in a local library, and publishes nothing for a synced one. Notes that the converter refuses stay as they are and are named with the reason.

## Building

Both builds of core come from one pinned commit in `src-tauri/Cargo.toml`. The module is built into `packages/editor/src/canvas-core/generated` and committed, so the website builds without Rust and without this repository. `source.sha256` beside it covers the source it was built from. `yarn dev` and `yarn build` of the app compare it and build the module again when core changed, which needs the `wasm32-unknown-unknown` target. Commit the result. The release workflow fails if that was forgotten.

To work on core and Tauri together, point Cargo at a local checkout in `src-tauri/.cargo/config.toml`, which git ignores.
