# Canvas integration benchmarks

## Where can the document live? 2026-12-26

Apple silicon Mac, 32 GB, macOS (Darwin 25.6), release builds, one run in a visible WKWebView window of a scratch Tauri 2.11.1 app. The machine was not idle (load average 14), so small differences mean nothing. WKWebView rounds its clock to 1 ms; times are batch means unless a percentile is given.

Each document holds n handwriting strokes of 60 samples and a page of 500 paragraphs. "wasm" is `myelin-core` compiled unchanged to `wasm32-unknown-unknown`. "IPC" is the same code in the Tauri process, called with binary `invoke`. "Yjs" is a synthetic document in Tauri's current shape, edited with bare Yjs: no element classes, observers or rendering.

| Operation | n | Yjs | wasm | IPC round trip | of which Rust |
|---|---|---|---|---|---|
| Open | 1,000 | 21 ms | 10 ms | 6 ms | |
| Open | 10,000 | 149 ms | 4 ms | 5 ms | |
| Open | 50,000 | 847 ms | 13 ms | 23 ms | |
| Hand all stroke geometry to JS | 50,000 (40 MB) | 14 ms | 13 ms | 22 ms | |
| Commit a 60-sample stroke, get the update | 10,000 | 0.07 ms | 0.01 ms | 0.16 ms | 0.011 ms |
| Commit a 60-sample stroke, get the update | 50,000 | 0.35 ms | 0.01 ms | 0.16 ms | 0.011 ms |
| Commit a 600-sample stroke | 50,000 | | 0.07 ms | | |
| Type one character in the page | 50,000 | 0.01 ms | 0.01 ms | 0.15 ms | 0.007 ms |
| Move 100 strokes | 50,000 | 0.08 ms | 0.14 ms | 0.22 ms | 0.085 ms |
| Erase at one point | 50,000 | | 1.3 ms | | |
| Undo one step | 50,000 | 0.15 ms | 1.4 ms | | |
| Encode everything | 50,000 | 336 ms | 7 ms | | |
| File size | 50,000 | 56 MB | 37 MB | 37 MB | 37 MB |

IPC alone, no work:

| Case | Time |
|---|---|
| 0 to 1 KB | 0.16 ms |
| 1 MB down / up and down | 0.45 / 0.6 ms |
| 10 MB down / up and down | 3 / 5.2 ms |
| One call per animation frame, 240 frames | p50 1 ms, p95 2 ms, max 3 ms |

wasm start-up is 19 ms. The module is 2.4 MB, 629 KB gzipped, without `wasm-opt`. Its memory after the 50,000 stroke run was 214 MB, which includes the input file and a full encode.

What it shows:

- Neither host is too slow on this Mac. Speed does not decide between them.
- An IPC call is short but never synchronous. Its answer arrives one or more frames later when the page is busy.
- On Android, Tauri sends no binary request bodies (`tauri-2.11.1/scripts/ipc-protocol.js`); input goes as JSON text. Not measured.

Not measured: speed on phones and tablets, Windows, Linux, and the whole Tauri editor. Memory is measured below. The baseline for pen latency, frame time and memory in the real app is still to be taken, before its binding is replaced.

The scratch app was `proto/` in the session's scratch directory: `ops` (shared operations), `wasm`, `app`, `gen`, `page/main.js`.

## Memory, 2026-12-26

The same documents in both formats: `migrate`'s `measure make` writes a legacy repository and `migrate convert` converts it. Each case runs in a new WKWebView process on the Mac above. The figure is the physical footprint of that web process; an empty page is about 45 MB. Both sides also keep one JS copy of all stroke geometry, as the element classes do today, and an undo manager. No rendering, no ProseMirror. One run per case.

Web process, MB:

| Document | | Open | Peak while opening | 4 s after closing | Peak over 8 quick switches | 6 s after switching |
|---|---|---|---|---|---|---|
| 1,000 strokes | Yjs | 46 | 87 | 49 | 123 | 47 |
| | core | 37 | 50 | 40 | 52 | 38 |
| 10,000 strokes | Yjs | 133 | 355 | 136 | 693 | 110 |
| | core | 67 | 101 | 68 | 188 | 60 |
| 50,000 strokes | Yjs | 664 | 1,168 | 513 | 3,089 | 1,015 |
| | core | 236 | 294 | 158 | 712 | 158 |
| 100 pages | Yjs | 88 | 141 | 91 | 423 | 119 |
| | core | 78 | 117 | 79 | 117 | 78 |
| 1,000 tables | Yjs | 90 | 148 | 93 | 420 | 98 |
| | core | 54 | 85 | 52 | 85 | 62 |

Native process, MB added by one open document (`yrs` 0.26 is what Tauri uses today), and both processes together:

| Document | yrs 0.26 | core | Today: Yjs + yrs | v1: core + core |
|---|---|---|---|---|
| 1,000 strokes | 12 | 2 | 58 | 39 |
| 10,000 strokes | 114 | 17 | 247 | 84 |
| 50,000 strokes | 570 | 84 | 1,234 | 320 |
| 100 pages | 39 | 55 | 127 | 133 |
| 1,000 tables | 30 | 21 | 120 | 75 |

What it shows:

- Core uses less memory than Yjs in the web view for every document tested. Natively it uses more for the page document (55 against 39 MB), so both processes together are about level there (133 against 127 MB).
- "core" is one wasm instance shared by all documents. One instance per document gave the same numbers when open, and higher peaks when switching pages (211 against 117 MB) and tables (103 against 85 MB).
- wasm memory never shrinks. After the 50,000 stroke document closed, about 115 MB stayed until the page is reloaded. Later documents reuse it.
- Yjs gives memory back only when the garbage collector runs, which is what the switching peak shows.

### iPad, 2026-12-26

iPad (7th generation), 3 GB of memory, iPadOS 18.7.12, a scratch app with the same page and documents, one run per case. iOS reports no footprint for the web process, so the test is whether iOS kills it.

| Test | Yjs | core, one shared instance | core, one instance per document |
|---|---|---|---|
| Open, edit, close and switch 8 times, 10,000 and 50,000 strokes | survived | survived | not run |
| 10,000-stroke documents held open at once before the kill | 18 | 60, the end of the test, not killed (wasm memory 550 MB) | 53 |
| 100-page documents held open at once before the kill | 39 | 57 (wasm memory 1.9 GB) | not run |

No rendering, page images or ProseMirror, which take their own share in the real app. No other device was tested.

## Pen, 2026-12-26

One stroke of handwriting-like loops, width 8, medium smoothing, varying pressure, in Node on the Mac above. "Today" is perfect-freehand with Tauri's settings, without the extra angle smoothing in `stroke-element.ts`, so the app does somewhat more work than shown. "Core" is `LiveStroke.outline` in wasm, copied to JS.

| Samples so far | Today, outline | Core, outline | Core, add one sample |
|---|---|---|---|
| 100 | 0.04 ms | 0.02 ms | under 0.01 ms |
| 600 | 0.10 ms | 0.04 ms | under 0.01 ms |
| 2,000 | 0.27 ms | 0.12 ms | under 0.01 ms |

Drawn over each other the two lines nearly coincide. While drawing, core's tip trails the last sample slightly more than today's; it catches up when the pen lifts. Core's outline has about 1.6 times as many points as perfect-freehand's before Tauri simplifies it, so the cost of filling it is still to be measured in the app. Real pen input on a device was not tested.

## Reading a note into the editor, 2026-12-26

Node on the Mac above, one run. "Load" builds the document in wasm. "First change" describes the whole canvas as JSON; the editor then parses it. "New stroke" is the median of 15 strokes of 60 points: storing it, then working out the change for the editor. No drawing is included.

| Note | Load | First change | Parse | 1,000 outlines | New stroke: store | New stroke: change |
|---|---|---|---|---|---|---|
| 1,000 strokes | 13 ms | 3 ms | under 1 ms | 9 ms | 0.02 ms | 0.02 ms |
| 10,000 strokes | 4 ms | 6 ms | 3 ms | 6 ms | 0.01 ms | 0.13 ms |
| 50,000 strokes | 17 ms | 28 ms | 16 ms | 6 ms | 0.01 ms | 0.68 ms |
| 100 pages | 78 ms | 2 ms | under 1 ms | none | 0.01 ms | 0.17 ms |
| 1,000 tables | 15 ms | under 1 ms | under 1 ms | none | 0.01 ms | 0.01 ms |

The first row includes warm-up. The description is 6.6 MB for 50,000 strokes.

## The whole app against the original, 2026-12-26

Both apps built the same way: production front end, optimised Rust, the same WebKit on an Apple silicon Mac, window 720 × 898 at 60 Hz. The original is `fc20274a`. Both opened the same library, which the new app converted first: 12,000 strokes and a page of 1,000 paragraphs in 0.6 s. Strokes have 60 samples and the shape of small handwriting. Two runs each, in turns, and the ranges are over both. Main-thread time is the work in the frame callback, without the GPU process.

| | Original | New |
|---|---|---|
| Open 2,000 strokes, click to ink on screen | 207–211 ms | 100–102 ms |
| Open 10,000 strokes | 552–566 ms | 192–200 ms |
| Longest block while opening 10,000 | 225–227 ms | 96–97 ms |
| Open a page of 1,000 paragraphs | 136–138 ms | 114–119 ms |
| Pen, per frame, empty note | 1.0 ms | 1.1–1.2 ms |
| Pen, per frame, among 10,000 strokes | 3.3 ms | 3.1–3.4 ms |
| Pan, per frame, 10,000 strokes | 3.3 ms | 2.8–3.0 ms |
| Zoom, per frame, 2,000 strokes | 5.8 ms | 5.0 ms |
| Zoom, per frame, 10,000 strokes | 7.8 ms | 6.2–6.4 ms |
| Typing in the page of 1,000 paragraphs, per key | 2.0 ms | 1.9 ms (earlier runs of the same code) |
| Memory with 10,000 strokes open, web and native | 1,114–1,188 MB | 462–616 MB |

No run dropped frames. The size of the 10,000-stroke file fell from 16.9 to 6.4 MB in the first data set.

Memory after closing the note varies with garbage collection: 229–269 MB in the original, and 197 to 517 MB over ten rounds in the new app, without growing from round to round (277 MB after the first, 236 MB after the last).

The first measurement showed zooming at nearly twice the original's cost. WebKit's cost follows the number of outline segments, about 35 ns each per frame, and not the number of polygons. The outline started a new polygon with two round caps wherever a stroke bends tighter than its width, which gave 232 segments per stroke against 155 in the original. It now keeps going round such bends and has 90. The coverage test got stricter with it, from 0.6 to 0.3 units.

Not measured: other platforms, a real pen, a 120 Hz screen, and the GPU process.
