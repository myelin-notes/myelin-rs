# Glossary

- **Session**: the editor's gpui-free per-user state (camera, tool, selection, pen, gestures). Every app capability is testable through it.
- **Selection** (`editor::session::selection`): the selection half of `Session`. One `Gesture` (drag, sweep, group move or vertex drag) is in flight at a time, beside the group, point-edit shape and stroke-handle epoch, and it owns the select-tool pointer handling and toolbar actions.
- **Page flow** (`editor::blocks::page::flow::Flow`): lays out each page frame and solves where its anchored elements hang. The only writer of origins and page heights into the document.
- **Anchored element**: ink or a block that hangs from a node of a page, so it moves when the text reflows.
- **Palette** (`editor::palette`): turns a stroke colour byte into RGB and alpha. The top bit is the highlighter flag (owned by `core::stroke`) and only changes alpha; the low 7 bits are the index: 0 is the theme ink, 1–8 are presets and 9–127 are custom slots. A removed custom slot is hidden but keeps resolving, so existing strokes keep their colour.
- **Ink profile** (`editor::session::InkProfile`): what sets an ink tool apart: size range and step, the flag added at stroke start, which swatches and options apply, and its defaults. Each ink tool keeps its own `PenSettings`, read through `Session::ink(tool)`.
- **Ink** (`editor::ink::Ink`): the CPU-side, level-of-detail copy of a layer's strokes, kept in step with the document by `Ink::sync`. The GPU upload is the adapter behind it.
- **Highlight batch** (`editor::ink::Highlights`): a run of consecutive highlighter strokes drawn with the cover and box passes so it never blends over itself. A stroke joins the last batch only when its bounds miss the batch's; a highlighter stroke that can't cover a pixel twice gets no batch and draws like pen ink.
- **Pen / stroke builder** (`editor::pen`): turns pointer samples into a packed stroke. Smoothing happens in screen pixels, so it lives in the editor and not in `core`.
- **Edit lifecycle** (`editor::blocks::edit::Edit`): the one open string edit, of a text or latex block. It holds the input state, writes typed text back through `Session::commit_text`, and ends the edit on blur. Page blocks keep their own lifecycle through `PageEdit`.
