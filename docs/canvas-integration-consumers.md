# Legacy document consumers in the Tauri app

Every place that reads, writes or transports a legacy canvas document, at myelin `fc20274a`. Made by reading the source; lines marked UNVERIFIED were not checked. The rows describe the code before this phase.

## What became of them

| Section | Now |
|---|---|
| Search, links, flags, previews | read through `myelin-core` (`crates/core/src/extract.rs`), with the old reader kept for notes that are not converted |
| Sync, versions, media | the native engine handles both formats and never mixes them. Media is loaded when shown |
| MCP | on `CanvasDocument`. Edits respect locks. Stroke pressure is worked out from the stored width |
| Import, export, templates | version 2 of the JSON formats. Old files and templates go through the converter |
| Thumbnails, PDF, image, Markdown | drawn from the same elements as before |
| Clipboard | core's own format |
| Canvas style, fonts, background writers | on core's writers, outside undo |
| Canvas editor, page editor | replaced by `packages/editor/src/canvas-core` |
| `fileType` | `myelin` is written, `mcanvas` still read |
| Tests and fixtures | ported or replaced |

A reviewer went through every section on 2026-12-26. What was missing is fixed and listed in [canvas-integration-testing.md](canvas-integration-testing.md).

Classes: **R** replaced by shared Rust, **A** adapted through a projection or binding, **L** kept as an isolated legacy reader for migration, **U** unrelated, **D** needs a decision, **O** can go once its replacement is verified.

`core:` is `crates/core/src/`. In the native table, `RE/` is `src-tauri/src/repository_engine/`, `T/` is `src-tauri/src/`, `TS/` is `src/`, `C/` is `crates/core/src/`.

## Files

### Search, indexing, links, flags, previews
| path:line | reads / writes / transports | class | core API |
|---|---|---|---|
| `src-tauri/src/note_text_index.rs:222-343` | decodes saved `.myelin` with yrs; `elements`: TEXT `text`, `pf-<uuid>` XML text (noteLink titles and mentions are NOT indexed, element has no text child), `pdfText`, `transcriptSegments` | R | `blocks()` doc.rs:1247, `nodes(page)` doc/nodes.rs:550, `pdf_extracted_text` doc/pdf.rs:55, `audio_transcript` doc/audio.rs:137. Aggregate: **missing** |
| `note_text_index.rs:345-386,405-444` | flags `(uuid,label,flagTypeId)` from closed files, cached by size+mtime | R | `flag_blocks` doc/flags.rs:18; `Repository::list_flags` repository/flags.rs:43 |
| `note_text_index.rs:465-515` | handwriting cache read/write per device, keyed by stroke `uuid:pointcount` | A | stroke ids `doc.rs:897`; keys change at migration (re-recognition, no loss) |
| `repository_engine/document.rs:9-84` | decode/apply/vector/diff/merge of Yjs v1 | R | `load/encode/apply_remote/state_vector/update_since` doc.rs:510-536, doc/save.rs:24-45 |
| `repository_engine/document.rs:86-211` | `links()`: noteLink `{title,noteId,pageFrameId}` + 180-char snippet of parent block; `link_label`, `frame_index` | R | **missing** (InlineObject node.rs:263-375) |
| `repository_engine/references.rs:16-148` | rename: rewrites `title` attr by `noteId` / `pageFrameId` in closed and open docs, journals delta, notifies | R | **missing**: no setter for an existing NoteLink (`set_object` nodes.rs:951 is LaTeX only) |
| `repository_engine/flags.rs:23-106` | remove/set-type/rename flags in yrs `elements` | R | `edit_flags` doc/flags.rs:29; `Repository::edit_flags` repository/flags.rs:60 (only `fileType=="myelin"`) |
| `src/lib/sync/repo/note-link-index.ts:26-100` | TS twin of link extraction (skips code textblocks; table cells are textblocks, included) | O (MCP `read_links` outgoing is the only production caller besides test repo) | same gap as above |
| `repo/document-processing.ts:18-51`, `document-worker.ts`, `document.worker.ts` | Yjs apply/merge/diff + links in a worker; only consumer is `src/test/test-repository.ts:64,78` | O | none needed |
| `repo/rename-note-references.ts`, `rename-page-frame-references.ts` | ask native to rewrite; page-frame variant skips owner doc (caller edits open PM) | A | native op |
| `repo/note-content-index.ts:442` | schedules `index_note_text`; `native.ts:373` filters `mcanvas` | A | none |
| `repo/note-search-engine.ts`, `note-search.worker.ts`, `child-index.ts`, `tag-hierarchy.ts` | strings only | U | |
| `repo/shared.ts:105-112` | `createDocFromBytes` (test repo only) | O | |
| `repo/shared.ts:404-464` | backlinks/graph from `manifest.linksBySource` | A | manifest; core lacks `links_by_source` |
| `repo/shared.ts:434,582` | `mcanvas` filter / file naming | A | the `fileType` rows below |
| `packages/editor/src/page-frame/preview-text.ts:29-70` | closed-doc bytes -> first 360 chars of frames (link hover preview) | R | `nodes()`; plain text: **missing** |
| `page-frame/note-link/resolution.ts:120-160,280-360` | closed-doc bytes -> frame `{uuid, displayName}`; resolves `#Frame` | A | `blocks()` Page kind (name field accessor UNVERIFIED) |
| `page-frame/note-link/preview.ts:47-55` | `loadDocument` -> preview text | A | as above |
| `page-frame/note-link/{label.ts,preview-card,preview-popover}`, `note/link-target.ts`, `link-syntax.ts` | title strings | U | |
| `page-frame/pm/autocomplete/note-link.ts:197-208`, `pm/markdown/note-id-resolver.ts`, `note-links.ts:244` | set `noteId/pageFrameId` on PM nodes; in-editor rename | A | covered by PM binding |
| `packages/editor/src/note/state-summary.ts:108-121` | counts `elements` for logs (used by session.ts) | O/A | `layers()` |
| `src/pages/canvas/search/collect.ts:50-110` | element `getCanvasSearchContent` (PM doc for frames, PDF text) | A | |
| `src/pages/canvas/search/handwriting.ts:147-262` | strokes -> recognizer; `elements.observeDeep` for background pass | A (observer: binding change events) | strokes and attached page ink (`ElementHandle::Ink`) must both be included |
| `src/pages/flags/index.tsx:99,191,263` | native listFlags/editFlags | A | above |
| `src/pages/graph/index.tsx:197` | manifest links | A | |
| `src/lib/sync/repo/native.ts:1000-1030,1034-1046` | handwriting + flag IPC | A | |

### Sync, persistence hooks, versions, media
| path:line | what | class | core |
|---|---|---|---|
| `src/lib/sync/session.ts:68-106,250,430-470` | owns `YDocManager`, update observer, `mergeUpdates`, state vectors | R | `session(peer_format)` doc.rs:536, `update_since` |
| `src/lib/sync/live/protocol.ts:3,66-101` | tag 0x01 = raw Yjs update, no format/version field | D: protocol must carry the 8-byte format | `Document::FORMAT` doc.rs:500 |
| `src/lib/sync/native-document-target.ts`, `repo/native.ts:623-690`, `native-operations.ts` | base64 update/state-vector IPC | A | |
| `src/lib/sync/{context.tsx,shutdown-gate.tsx,manual-refresh.ts}` | session lifecycle; `context.tsx:216` launches page-frame migration | A | |
| `src/lib/sync/page-frame-migration/{migrate,transform,schema-v2}.ts`, `gate.tsx` | legacy content format 1/2 -> 3 on live Y docs; writes documents | O for v1 (must never run on one); `transform`+`schema-v2` stay L because JSON import calls them (`import/workspace-json.ts`) | migrate crate |
| `src/lib/sync/media-migration-gate.tsx`, `repository_engine/mod.rs:491-540`, `store.rs:516-575` | rewrite Yjs bytes to extract inline media | O (keep L until all converted) | v1 media by hash, `repository/mod.rs:358-435` |
| `repository_engine/media.rs:24-376` | hand parser of Yjs v1 update; `\0myelin-media:<sha>` references | L | `refs()` repository/mod.rs:53 |
| `repository_engine/media_cleanup.rs:40-151` | scans `.myelin` and `.update` for refs | R (off until all converted) | `cleanup_media` mod.rs:437 |
| `repository_engine/store.rs:85,458-500,579-690,826` | in-memory `yrs::Doc` cache, journal deltas, `touch_document` links | R | `save_update` repository/save.rs:58 |
| `repository_engine/mod.rs:705-760,960-1045` | metadata patch with links; update-document; write-file merge (`decode/merge`) | R | |
| `repository_engine/remote.rs:418-450,525,596,694,751-890` | merges canvases on sync, rebuilds links; keyed on `is_canvas()` | R | `repository/sync` |
| `repository_engine/version_history.rs:38-203` | copies raw bytes; restore goes through `write_file(replace)` -> decode | R | `capture_version/restore_version` mod.rs:493-570 (refuses non-v1) |
| `src/components/version-history-dialog.tsx:122,211` | list/restore only, no preview decode | A (`mcanvas` literal) | |
| `repository_engine/transfer.rs` | chunked IPC upload for WriteFile/UpdateDocument | U (transport) | |
| `repository_bootstrap/download.rs:230-262` | copies files by manifest, maps `mcanvas`->`.myelin` | A | byte-agnostic |
| `src-tauri/src/{iroh_transport,iroh_chunks,github_push}.rs` | opaque bytes | U | |
| `src-tauri/src/repository_metadata.rs:40-75,100-160` | node record, `is_canvas`, links | A | core `Node` manifest.rs:36 |

### MCP
| path:line | what | class |
|---|---|---|
| `src/lib/mcp/tools.ts:263-894` defs, `896-` handlers | 33 tools, listed under MCP tools | A |
| `mcp/read-model.ts:58-420,430-690` | loads bytes into `YDocManager`; all element fields, PM doc per frame, computes bounds itself | R (projection) / D on JSON shape |
| `mcp/element-writes.ts:52-528` | builds Y.Maps directly; zOrder; `richText` PM JSON; widget html/state; moves `pageAnchor` | R |
| `mcp/anchor-writes.ts:3-184` | Yjs relative positions; PDF page keys; `pageOrder` | R: `anchor` doc/anchors.rs:757, `anchor_block_to_pdf` :892, `page_anchor` :408 |
| `mcp/strokes.ts:118-256` | reads `points [x,y,p]` flat arrays | A: `stroke`/`display_stroke` doc.rs:1106-1117 (quantized; samples accessor UNVERIFIED) |
| `mcp/handwriting.ts:14-41` | rebuilds StrokeElements from Y.Maps | A |
| `mcp/screenshot.ts:34-90` | headless `DrawableCanvas` on a detached `<canvas>` (needs DOM) | A |
| `mcp/widget-probe.ts:46-90` | reads html/state from Y.Map; runs widget in sandboxed iframe | A |
| `mcp/{widget-tools,types,schema,args,bounds,runtime,widget-guide,code-runner-guide}` | no document access (runtime.tsx hosts the service in the webview) | U |
| `src-tauri/src/mcp_server.rs:27-33,355-448` | HTTP JSON-RPC -> `mcp-tool-call` event -> webview; no yrs; 30 s timeout | U (D if tools move to Rust) |

### Import / export / templates / generation
| path:line | produces / consumes | class | v1 equivalent |
|---|---|---|---|
| `src/pages/library/export/workspace-json.ts:52-135` | element Y.Map fields + PM `content` JSON + `canvasStyle`; bytes base64 | D (keep NoteJson shape via a reverse projection, **missing**, or bump version) | |
| `export/workspace-json-format.ts` | format constants (`NOTE_JSON_VERSION=1`) | D | |
| `export/obsidian-vault.ts:58-90` | frames -> Markdown (TS serializer); ignores other elements | A | `markdown::write` markdown.rs:839 (output parity UNVERIFIED) |
| `export/workspace-plan.ts:93`, `write-vault.ts`, `src-tauri/src/workspace_export/mod.rs` | paths / text / file copy | A (`mcanvas` literal) / U / U | |
| `import/workspace-json.ts:120-250,390-430` | JSON -> Y.Doc, note-link id remap, legacy formats migrated, `writeFileBytes` | R builder + L (old formats) | `Document::import`, `import_colors`, `import_locks` doc/import.rs:117-210 |
| `import/canvas-file.ts:12-48` | shared builder: `YDocManager` -> `createFile` bytes (Markdown, Jupyter, PDF, template) | R | `Document::new` + `encode` |
| `import/markdown.ts:39`, `jupyter.ts:67` | Markdown -> page frame | A | `markdown::parse`, `paste_nodes` |
| `import/pdf.ts:38-66`, `goodnotes.ts` (via pdf.ts) | PDF element (`pdfData,pageSizes,pageOrder,fileName`); page sizes from pdf.js | A | `add_block(Pdf)` doc.rs:1277, `set_pdf_file_name` doc/pdf.rs:20 |
| `import/template.ts:25-72` | `.myelin-template` JSON -> doc in templates folder | R/L | as workspace JSON |
| `import/obsidian-vault.ts:400-520` | Markdown+frontmatter+PDF+media -> Y bytes, resolves wiki links | A | parse + post-process `NodeData.inline` to set noteId; no helper in core |
| `import/{files.ts,import-tree.ts,onenote.ts,providers/*,use-imports.ts,dialog,picker}` | routing, media copy, IPC | U | |
| `src-tauri/src/repository_engine/onenote.rs:29-160,180-270` | Rust builds yrs `elements` (text, strokes, images) and writes files directly; `fileType mcanvas` | R | `Document::import` / `add_text_block` / `add_stroke_geometry` |
| `src-tauri/src/onenote_import/**` | parser to neutral structs | U | |
| `src/lib/note/create.ts:10-30` | blank note with one frame | R | `add_block(Page)` |
| `lib/note/templates.ts:14-32,150-160` | create-from / save-as copy raw bytes + tags | A | byte copy works on v1; a legacy template yields legacy notes (convert templates too) |
| `lib/note/templates.ts:36-145` | fills `{date}` etc. in every Y.Map string `text/label`, nested `richText`, and frame XmlText; persists Yjs diff | R | **missing** (no document-wide text substitution; `set_node_text` nodes.rs:1054 drops marks, UNVERIFIED) |
| `lib/note/templates.ts:159-169` | export template = `noteJson` | D | |
| `lib/note/navigation.ts:56-90` | creates target note for dangling link | A | |
| `src/pages/onboarding/starter-canvas.ts:98-151` | generated TEXT/LATEX/frame | R | builders above |
| `pages/onboarding/index.tsx:21`, `default.myelin-template` | shipped JSON template with data-URL background | A | tile must become a media blob (`CanvasTile`, doc/style.rs:69-115, max 256 world units) |
| `pages/library/{explorer/*,mobile-library.tsx,create-new-options.ts}`, `components/layout/sidebar/{sidebar-tree,tree-rows}.tsx`, `pages/canvas/index.tsx:470,868` | `mcanvas` literals | A | the `fileType` rows below |
| `pages/image-viewer`, `csv-viewer` | non-canvas files | U | |

### Rendering outputs: thumbnails, PDF, image, Markdown
| path:line | what | class |
|---|---|---|
| `packages/editor/src/canvas-thumbnail.ts:25-80`, `thumbnails/service.ts`, `src/pages/canvas/hooks/use-thumbnail-producer.ts` | draws live elements; only open canvases produce thumbnails; cache not in documents | U (rides on the element binding) |
| `canvas-pdf-export.ts`, `pdf-element-export.ts`, `pdf-export/*`, `page-frame/page-frame-harvest.ts`, `src/platform/tauri/pdf-export.ts` | TS harvests elements + rendered DOM into a display list; PDF element bytes passed through | A |
| `src-tauri/src/pdf_export/*` | krilla executes display list, no layout, no document | U |
| `elements/page-frame-element.ts:640-660` | one frame -> Markdown file from the PM view | U |
| image export | none found (only MCP screenshot and thumbnails) | |

### Clipboard
| path:line | what | class |
|---|---|---|
| `packages/editor/src/clipboard/snapshot.ts:35-145,188` | clones Y.Maps + XML fragments into a temp Y.Doc; base64 in JSON | R (needs core wire format) |
| `clipboard/drawable-canvas-adapter.ts:84-240` | copy selection; paste: new uuid per element, `pageAnchor=null`, translate, reset audio `creatorPeerId/transcribingPeerId`, copy fragment | R: `copy_elements/paste_elements` doc/copy.rs:135,355 |
| `clipboard/types.ts` | `yMap`, `XmlFragment` in the port interface | A |
| `clipboard/{controller,system-clipboard,formats,placement}.ts` | payload string transport | U |
| `clipboard/page-frame-image-paste.ts` | media into PM | U/A |
| `src-tauri/src/clipboard.rs` | system image read | U |

Differences vs `doc/copy.rs`: core copies attached page/PDF ink with its page, custom palette colors and media blobs; TS drops anchors (and so does not carry ink with a frame except as independent strokes). Core paste returns handles, skips locked layers. Core has no audio-ownership parameter in `paste_elements` signature (handling UNVERIFIED; `creator/transcriber` exist on `ImportBlock`, import.rs:46-60).

### Canvas style, fonts, background writers, misc
| path:line | what | class | core |
|---|---|---|---|
| `packages/editor/src/canvas-style.ts:43-170`, `src/lib/use-canvas-style.ts`, `pages/canvas/components/canvas-style-button.tsx` | `doc.getMap('canvasStyle')`; data-URL tile; snapshot-all on first edit | A | `canvas_style/edit_canvas_style` doc/style.rs:141,165 (field names differ) |
| `google-fonts.ts:48-60` | loads fonts named by element `fontFamily` | U | |
| `page-frame/media-path/resolution.ts:70-100` | resolves figure path to library media | A | rule M8 |
| `elements/pdf/index.ts:860-910` | background writer: pdf.js text -> `pdfText` | A | `set_pdf_extracted_text` doc/pdf.rs:34 |
| `elements/audio/{element.tsx:110-175,segments.ts}` (+ `src-tauri/src/transcription*.rs`: audio only) | transcript writer/claim | A | `claim_audio_transcription/publish_audio_transcript` doc/audio.rs:100,153 |
| `elements/code-output/element.tsx`, `src-tauri/src/code_runner/*` | run output saved into element | A | `snapshot_output` doc.rs:1677 |
| `packages/website/src/{canvas/CanvasEditor.tsx:136-320, lib/try-canvas-storage.ts}` | the website row | D |
| `functions/api/*`, `scripts/*`, `src-tauri/plugins/*`, `src-tauri/gen/*`, i18n files, `lib/license.ts`, `oauth/redirect.ts`, workflows | grep hits are package id `...myelin` | U | |
| `packages/{shared,ui,worker}` | no document access found | U | |
| "scratch canvas" (`packages/editor/src/scratch-canvas.ts`) | offscreen 2D context pool, not a document | U | |
| "note summaries" | only `note/state-summary.ts` (logs) and MCP read model; no stored summary found | - | |

### Editor internals
| directory | class |
|---|---|
| `packages/editor/src/{ydoc-manager,y-fields}.ts` | R (`sweepOrphanPageFrameFragments` O) |
| `canvas-document-binding.ts`, `element-store.ts`, `canvas-element-factory.ts`, `drawable-canvas.ts`, `canvas-renderer.ts`, `tools/*` | A/R |
| `elements/*` (`bindToYMap`/`getYMapProps`) | A |
| `page-frame/pm/*` (ySyncPlugin, relative-position anchoring, node views) | A |
| `page-frame/markdown/{import,serializer,parser}.ts` | A or R: D (two Markdown implementations exist once core is linked) |

## MCP tools

| tool | reads/writes | core counterpart |
|---|---|---|
| list_notes, list_directory, list_tags | manifest | `Library`/`Repository::nodes` |
| create_folder, move_node, delete_node, edit_tags | manifest | `repository/edit.rs` (delete_many, move_many, set_tags, create_folder) |
| rename_node | manifest + link rewrite in other docs | rename: yes (`edit.rs:191`); link rewrite **no** |
| read_code_runner_guide, read_widget_guide | static | n/a |
| search_notes | TS text index + frame listing | **no** content search |
| read_note, read_note_full | element inventory, bounds (TS math), snippets, recognized ink, PM->Markdown | `blocks`, `nodes`, `layout_bounds` doc.rs:1158, `markdown::write`; inventory projection **missing** |
| read_links | outgoing: TS extraction; incoming: manifest | **no** |
| read_element | per-kind fields incl. widget html/state, pdfText | field accessors exist; projection **missing** |
| read_strokes | points, style, pressure | `stroke/display_stroke`, `text`; page-attached ink needs separate enumeration |
| screenshot_canvas | DOM canvas render | **no** in core (Rust GPU renderer lives in `crates/editor`) |
| create_note | blank or Markdown | yes (`create_document` edit.rs:250 + parse) |
| create_page_frame | Markdown frame, auto placement | `add_block(Page)` + `paste_markdown`; note-link id resolution **missing** |
| replace_page_frame_markdown, edit_page_frame | find/replace on TS-serialized Markdown, block-preserving rewrite | **no** (Tauri rewrites only changed blocks so anchored ink stays; core has no such call); Markdown dialect differences would change `oldText` contract |
| delete_page_frame, delete_elements | remove | `remove` doc.rs:1118, `remove_blocks` :1867 (core also removes attached ink: UNVERIFIED parity) |
| create_canvas_text | TEXT + richText | `add_text_block` doc.rs:1287 |
| create_latex, create_image, create_pdf, create_widget, create_strokes | insert with zOrder | `add_block` (Latex/Image/Pdf/Widget) doc.rs:1277, `add_stroke_geometry` :918; media via `doc.blobs.insert` (crate visibility for hosts UNVERIFIED) |
| update_element | move/resize/text/latex/widget html | `set_rect` :1187, `edit_text_block`/`style_text_block` doc/text.rs:31,116, `set_widget_state` :1654, `set_kind` :1750 (widget html). Stroke move: `translate_strokes` strokes.rs:679 |
| anchor_elements | relative position by block text, or PDF page | `anchor`, `anchor_block_to_pdf`; find-block-by-text is host code |
| import_file | library file copy | `repository` import (UNVERIFIED); returned path must follow M8 |

## Native paths given a version 1 file today

"Canvas" below = `fileType == "mcanvas"`. If the record says `myelin`, every `is_canvas()` branch is skipped (opaque).

| Path | Where | v1 bytes + record `mcanvas` today | v1 bytes + record `myelin` today |
|---|---|---|---|
| `Store::read_file`, no updates dir | `RE/store.rs:460-505` | Bytes returned unchanged (`media::inline` fails, falls back) | Raw bytes |
| `Store::read_file`, updates dir present | same :489-503 | Error "Invalid Yjs document update" | Raw bytes; **deltas silently ignored** |
| `Store::open` (folds `.native-updates`) | `RE/store.rs:394-413` | **Repository fails to open** if dir exists | Dir ignored forever |
| `Store::doc` (Document, UpdateDocument, Checkpoint, peer_update, initial_peer_state) | `RE/store.rs:579-589` | Error; note cannot open, edit or be shared | "Cannot open this file as a canvas document" unless a legacy Doc is already cached (then **served and written**) |
| `document::decode/apply/diff/merge` | `RE/document.rs:13-86` | Error | n/a (callers skip) |
| `Store::commit` -> `extract_media` (keys on `.myelin` suffix) | `RE/store.rs:510-537` | Parse fails, written unchanged (opaque) | same |
| `commit`/`apply_journal` side effect | `RE/store.rs:646-652,208-216` | Writing `<id>.myelin` **deletes `.native-updates/<id>`** and resets delta count | same |
| `write_file` (`replace: true`: TS writes, ImportFile, restore) | `RE/mod.rs:998-1055` | Incoming v1: rejected. **Incoming legacy over an existing v1: accepted, silent downgrade** | Opaque write; v1 or legacy accepted unchecked |
| `SaveMetadata` new file | `RE/mod.rs:717-736` | Writes empty file if none; `links(doc)` errors and fails the op if v1 bytes already there | Accepted |
| `touch_document` / `document::links` | `RE/store.rs:628-643` | Not reachable (decode fails first) | n/a |
| `rebuild_links` (on index version bump) | `RE/store.rs:422-445` | Silent skip | Not visited |
| `flags::edit` | `RE/flags.rs:62-106` | Error, whole batch aborts | Silent skip |
| `references::rename` | `RE/references.rs:93-148` | Error, whole rename aborts (other notes' links not renamed) | Silent skip: links keep old title |
| `onenote::import` | `RE/onenote.rs:57-70,196-271` | **Writes legacy Yjs** as `mcanvas`; must emit v1 | n/a |
| `media::has_inline_media` / media upgrade pass | `RE/media.rs:88-92`, `RE/store.rs:540-570` | false: skipped | Not visited |
| `media_cleanup::referenced` | `RE/media_cleanup.rs:32-63` | Scan errors, **cleanup off for whole repo** | same (scans files, not metadata) |
| `media_cleanup::settle_removed` | `:69-93` | Cannot scan: keeps and re-publishes all removed media | same |
| `version_history::create/capture` | `RE/version_history.rs:35-90` | Works (hashes opaque bytes) | Works, not decoded |
| `version_history::restore` | `:170-203` | v1 version: fails at `write_file` decode. **Legacy version over v1 current: succeeds, downgrade**, queued `replaceFile` | Opaque copy, no check at all; mismatched fileTypes: "missing or has a different type" |
| sync `capture` | `RE/remote.rs:352-379` | read_file as above | raw |
| sync `plan` merge | `:521-530` | `merge(old, local)` errors: **entire sync fails, every pending write stuck** (also for a new v1 version snapshot, `old` empty) | Non-canvas branch `:543-590`: byte compare, conflict copy or overwrite |
| sync `plan` with `replaceFile` | `:520-523,595-602` | Bytes taken as-is, then `links(decode)` errors: sync fails (versions skip links and upload) | Uploaded unchecked |
| sync `publish` recovery copy of deleted note | `:662-716` | `document::merge` errors: sync fails | Raw copy |
| sync `publish` apply remote | `:831-857` | legacy local + v1 remote: error, **sync stuck** | **v1 remote written over local file**; cached legacy Doc not replaced (`:874-881`) |
| sync initial import (fresh device) | `:776-800` | `decode(..)?` fails: **device can never complete first sync** | Installed as opaque |
| Recovery quarantine of remote metadata | `:1186-1215` -> publish | as publish | as publish |
| `note_text_index::extract_text` (search) | `T/note_text_index.rs:92-134,231-300` | Err from command; note drops out of content search. Reads stored file only (no deltas) | Not indexed (TS filters on `mcanvas`) |
| `note_text_index::flags_at` | `:155-186,304-,361-389` | Silent skip: flags vanish from list | Not listed |
| bootstrap download naming | `T/repository_bootstrap/download.rs:236-260` | `mcanvas`->`.myelin`; content not decoded | `myelin`->`.myelin` |
| GitHub push, Drive upload, clipboard, pdf_export, workspace_export | grep | No canvas decoding found | same |
| Workspace/Obsidian export | `TS/pages/library/export/workspace-json.ts:182-199`, `obsidian-vault.ts:98-112` | TS renders via session (fails to open) | **Falls to raw `copyFrom` of the v1 file** (holds refs, no media) |

Caveat for implementers: "fixing" these by stripping the header gives silent empties, not errors: `links()`, `extract_text`, `flags`, `rename` all read the `elements` root, absent in v1. `links` would then **erase** `links_by_source` (`RE/remote.rs:596-601`).

## `fileType`

Tauri Rust branches: `T/repository_metadata.rs:63` (`is_canvas`, used at `RE/mod.rs:719,1012`; `store.rs:400,425,461,473,543,559,581`; `remote.rs:521,595,693,767,777,822,829,863`; `flags.rs:68`; `references.rs:108`); `RE/store.rs:127` and `download.rs:252` (file extension, `myelin` maps to `.myelin` too); `RE/onenote.rs:149` (creates `mcanvas`).

TS branches on `'mcanvas'` (all treat `myelin` as not-a-note): `packages/editor/src/sync/repo/file-types.ts:16` (viewer registry: unknown -> unsupported); `page-frame/note-link/resolution.ts:367`; `lib/sync/repo/native.ts:373,518,1109,1283` (search index, create guard, flags/paths); `lib/sync/repo/shared.ts:434,582` (graph, stored name); `lib/mcp/{tools.ts:897,990,1482,1566,read-model.ts:295}`; `lib/note/{create.ts:29,templates.ts:24,99,157,navigation.ts:86}`; `pages/library/**` (create, rename-with-references, templates, import, export: create-new-options.ts:50, explorer-model.ts:245, explorer-tree.tsx:234-240, file-item.tsx:69, grid/file-item.tsx:87, use-file-item-context-menu.tsx:55, use-template-actions.ts:14, mobile-library.tsx:448, import/*, export/*); `layout/sidebar/{sidebar-tree.tsx:616,tree-rows.tsx:181}`; `pages/{canvas/index.tsx:470,868,graph/index.tsx:197,flags/index.tsx:263,onboarding/starter-canvas.ts:151}`; `version-history-dialog.tsx:211`; i18n key `fileTypes.mcanvas`; test double `test/test-repository.ts`.

myelin-rs: `TYPE_DOC="myelin"` (`C/repository/mod.rs:42`, `sync/mod.rs:24`); `sync::kind` makes `mcanvas` **Opaque** with key `files/<id>.mcanvas`, a file that does not exist (`sync/mod.rs:68-84`), so core cannot sync/delete/merge unconverted notes correctly; `flags.rs:28-31`; client `sidebar/mod.rs:74`. Migrate accepts both and renames (`M/repository.rs:356`, `M/output.rs` `rust_record`).

## Canvas editor

`T/` is `packages/editor/src/` in this section and the next.

| File (T/) | Does | Needs from new interface |
|---|---|---|
| `ydoc-manager.ts` | owns doc, txns, cascade delete, undo, encode/apply | the whole interface: load/save/apply/undo |
| `canvas-document-binding.ts` | hydrate, observe, z-order, add/remove | snapshot list, typed change events, ordered insert, reorder |
| `element-store.ts` | keys elements by `Y.Map` | key by ID |
| `canvas-element-factory.ts` | build from map, bind | build from record |
| `drawable-canvas.ts` | `doc.on('update')`, undo/redo, stopCapturing | change signal, history API |
| `canvas-renderer.ts`, `canvas-style.ts` | style map read/write/subscribe | `canvasStyle()/editCanvasStyle` (core has both, `C/doc/style.rs:108-200`; tile is a blob, not a data URL) |
| `y-fields.ts` | field diff and write | typed patch |
| `clipboard/{types,snapshot,drawable-canvas-adapter}.ts` | standalone `YDocManager`, base64 update as `{version:1,payload}` (`snapshot.ts:153-195`) | serialisable clip (core `Clip` is not, `C/doc/copy.rs`) |
| `note/state-summary.ts` | counts types/IDs | element listing |
| `page-frame/preview-text.ts`, `page-frame/note-link/resolution.ts` | load from bytes, read frames/fragments | read-only load + page listing/text |
| `page-frame/anchoring.ts`, `page-frame/pm/anchoring.ts` | Yjs relative positions | `page_anchor/page_resolve/anchor/set_origins` (`C/doc/anchors.rs`) |
| `media/{images,markdown}.ts` | add element, await data, remove on failure | add-with-blob; page import |

## Page editor

`PF` is `T/page-frame`.

| File | Uses | Needs instead |
|---|---|---|
| pm/plugins.ts | ySyncPlugin, yUndoPlugin, Y.XmlFragment | v1 binding plugin (page id + host handle), core undo commands |
| pm/editor-state.ts | holds XmlFragment; relies on ySync initial render | initial doc built from `nodes(page)`; subscribe to page rev changes |
| pm/anchoring.ts | Y.RelativePosition, ySync mapping | PM pos <-> (node index, cell, byte offset); gaps from `page_slots` |
| anchoring.ts (indirect) | encode/resolve, trailing paragraph | `anchor()`, `page_slots`, `set_origins`; remove layout writes |
| pm/keymap.ts | y-prosemirror undo/redo | core undo/redo via host |
| pm/math/node-view.ts | undo/redo | same |
| pm/mermaid/node-view.ts | undo/redo | same |
| pm/figure/plugin.ts | ySyncPluginKey isChangeOrigin | own remote-origin meta |
| pm/code-block/run-view.ts (indirect) | mints blockId attr | node id / `identify_table_cell_code` |
| pm/markdown/note-id-resolver.ts, note-links.ts (indirect) | addToHistory:false writes | untracked core edit (missing, F6) |
| markdown/import.ts | prosemirrorToYXmlFragment, XmlFragment read, block-preserving rewrite, `insertElementMap` | PM/markdown -> `NodeData`; block diff to `remove_node/insert_node/move_node` keeping ids; create page via core import API |
| preview-text.ts | decodes whole update in JS (`YDocManager.fromUpdate`) | native/wasm text extraction; JS must not decode v1. Today an undecodable file would throw |
| note-link/preview.ts (indirect) | loadDocument + extractCanvasPreviewText | same |
| content-format.ts | Y.Map key `contentFormat` | delete (header versions the format) |
| elements/page-frame-element.ts (adjacent) | fragment binding, `getCurrentDoc` fallback for search/thumbnail/export, Y.Map settings | v1 nodes -> PM doc builder (one TS function, render-only, not a codec); page settings setters |
| elements/text/element.ts (adjacent) | Y.Map fields | `edit_text_block`, `format_text_block`, `style_text_block`, `text_block_runs` |

## Tests and fixtures

| path | legacy assumption | verdict |
|---|---|---|
| `packages/editor/src/ydoc-manager.test.ts` | Y.Doc layout, sweep, undo | delete |
| `packages/editor/src/canvas-document-binding.test.ts`, `canvas-element-factory.test.ts` | Y.Array observation | port |
| `packages/editor/src/canvas-style.test.ts` | `canvasStyle` Y.Map | port |
| `packages/editor/src/note/state-summary.test.ts` | Y.Doc | delete with module |
| `packages/editor/src/tools/{pen,highlighter,select,flag}-tool.test.ts` | Y.Map elements | port |
| `elements/{stroke,ink-style,shape,drawable,image,anchorable,page-frame,pdf/index,latex,code-output,audio}*.test.ts` | Y.Map props / origins | port |
| `page-frame/{anchoring,pm/anchoring,page-frame-content,preview-text}.test.ts`, `markdown/{import,document-structure}.test.ts` | XmlFragment, relative positions | port |
| `page-frame/note-link/{preview,resolution}.test.ts`, `media-path/resolution.test.ts` | Y bytes / `mcanvas` / leading-slash paths | port |
| `clipboard/{snapshot,controller,page-frame-image-paste}.test.ts` | Yjs payload | port (snapshot mostly moves to core `tests/clipboard.rs`) |
| `src/lib/mcp/{tools,element-tools,read-model,handwriting}.test.ts`, `token-benchmark/*` | TestRepository Yjs | port |
| `src/lib/sync/{session,native-session,context}.test.ts(x)` | Yjs updates | port |
| `src/lib/sync/repo/native.test.ts` | Yjs bytes, `mcanvas` | port |
| `repo/document-processing.test.ts` | TS merge | delete |
| `repo/{note-search-engine,note-content-index,child-index,search-index-cache,readiness}.test.ts`, `flags/flag-tree`, `explorer-model`, `sidebar/result-tree`, `use-session-controller.test.ts` | `mcanvas` literals | keep, update literal |
| `page-frame-migration/transform.test.ts` | legacy PM schema | keep (L) |
| `src/lib/note/{create,templates,navigation}.test.ts` | Y.Doc | port |
| `pages/library/import/{workspace-json,pdf,obsidian-vault}.test.ts`, `providers/files.test.ts` | Y.Doc output | port; keep old-JSON inputs as compatibility fixtures |
| `pages/onboarding/starter-canvas.test.ts` | Y.Doc | port |
| `packages/website/src/lib/try-canvas-storage.test.ts` | Yjs persistence | depends on the website decision |
| `src/test/{test-repository.ts,repository-test-utils.ts}` | in-memory Yjs document host used by most of the above | port first (blocker) |
| `src-tauri/src/repository_engine/fixtures/yjs-{document,links,renames,media}.json` | legacy bytes | keep as migration inputs; add v1 twins |
| `repository_engine/tests.rs` (56), `metadata_tests.rs` (6) | yjs fixtures, merge semantics | port |
| `repository_engine/media.rs` tests (7) | Yjs parser | keep while L |
| `note_text_index.rs:517-647` tests (6) | yrs builders | port |
