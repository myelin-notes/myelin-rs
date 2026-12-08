# Glossary

- **Session**: the editor's gpui-free per-user state (camera, tool, selection, pen, gestures). Every app capability is testable through it.
- **Selection** (`editor::session::selection`): the selection half of `Session`. One `Gesture` (drag, sweep, group move or vertex drag) is in flight at a time, beside the group, point-edit shape and stroke-handle epoch, and it owns the select-tool pointer handling and toolbar actions.
- **Page flow** (`editor::blocks::page::flow::Flow`): lays out each page frame and solves where its anchored elements hang. The only writer of origins and page heights into the document.
- **Anchored element**: ink or a block that hangs from a node of a page, so it moves when the text reflows.
- **Palette** (`editor::palette`): turns a stroke colour index into RGB. Index 0 is the theme ink, 1–8 are presets and 9+ are custom slots. A removed custom slot is hidden but keeps resolving, so existing strokes keep their colour.
- **Ink** (`editor::ink::Ink`): the CPU-side, level-of-detail copy of a layer's strokes, kept in step with the document by `Ink::sync`. The GPU upload is the adapter behind it.
- **Pen / stroke builder** (`editor::pen`): turns pointer samples into a packed stroke. Smoothing happens in screen pixels, so it lives in the editor and not in `core`.
- **Edit lifecycle** (`editor::blocks::edit::Edit`): the one open string edit, of a text or latex block. It holds the input state, writes typed text back through `Session::commit_text`, and ends the edit on blur. Page blocks keep their own lifecycle through `PageEdit`.
