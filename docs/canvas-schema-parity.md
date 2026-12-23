# Canvas schema parity

Rust at `835b155` with the work of D113 to D118 on top. Tauri at `6512dc59`. This compares what each side stores. Every named test was read and run, and passed. The rows were first written against Tauri `ceb5b5f5`; the only stored fields added since are those of widgets.

The owner approved the lossy conversions listed below as approved (D115). No other loss and no field removal has been approved.

Path prefixes: `C/` is `crates/core/src/`, `Ed/` is `crates/editor/src/`, `CT/` is `crates/core/tests/`, `ET/` is `crates/editor/tests/`, `E/` is Tauri `packages/editor/src/`.

## Blockers

None. Every Tauri field has a Rust home, apart from the values under Approved partial losses.

## Approved partial losses

The field has a home, but some values do not survive. The owner approved each of these (D115).

| ID | Case |
|---|---|
| N5 | `orderedListItem.order` is kept only on the head of a run. Irregular numbers on later items become consecutive (D69). |
| N3, B6 | Each textblock in a Tauri table cell has its own `lineSpacing`. Rust keeps one value per cell (D80), so blocks of one cell that differ become equal. |
| N11, O1 | A run code block of a table cell that is pasted onto the page, or turned into a mermaid block, loses its link to the output card (D107). Tauri keeps it. |
| T3, M8 | Run font sizes are whole numbers. Tauri's size field also gives only whole numbers, but its document accepts any number, and a fraction has no Rust form. The box size (T6) keeps fractions. |
| N17 | `figure.alt` null and `""` both become `""`. |
| G13 | `makesSpace` on an element that hangs in no page, or on a PDF. Tauri uses it when the element is next anchored to a page; Rust starts from the default (D118). |
| S6, H2, T3, T5, M9 | CSS colour strings become palette indices. Custom entries 9 to 127 serve ink, so there are at most 119. A full palette falls back to the nearest colour. |
| G5 | Signed scales on ink are kept in the record header map (D94), but a one direction stretch grows the nib evenly instead of deforming it. Bare records keep the look only. |
| G6 | Rotation is kept in the same map. Bare records keep the look only. |
| S1, S5 | Points and pressure are quantised. Stabilisation has a different filter, so replayed geometry differs. |

## Rotated and scaled blocks

`transformTranslation`, `transformScale` and `transformRotation` on the block map are drawn, hit-tested, copied and exported. The rotate knob turns ink, images and shapes, and corner handles scale a group. Remaining differences from Tauri:

- A group scale moves pages without scaling them (D95).
- Code and audio cards, and any block being edited, draw upright.
- PDF export draws the text of a transformed block upright.
- Ink has no affine fields. Its rotation and scale are mapped into the geometry, with the map in the record header (D94). It attaches to and detaches from transformed pages and PDFs without moving.

## Statuses

- **same**: same meaning.
- **form**: different form. The row says how to convert.
- **derived**: computed, not stored.
- **missing**: no Rust home for the field or for some of its values that matter.
- **unreachable**: stored, but the editor cannot author or change it where Tauri could, or at all.

Each row names a test that checks the value after a reload or on a replica. The tests in `CT/fields.rs` check both. `CT/contract.rs` also compares the stored values with an independent reader, from snapshots written by hand and from two replicas edited at random. "no test" means none was found.

## Common element fields

| ID | Tauri field (source) | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| G1 | `type` 0..10 (`E/ydoc-manager.ts`) | Block map `kind` string. Strokes are entries in the bucket `strokes` array (`C/block.rs`). To Tauri: map kind back to the number. | form | `CT/blocks.rs` round_trip_all_kinds; `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order, page_frame_settings_persist, a_pdfs_source_name_text_layout_and_page_order_persist, an_audio_blocks_source_and_creator_persist, a_code_cards_link_sizing_and_saved_run_persist |
| G2 | `uuid` string (`E/ydoc-manager.ts`) | Canonical UUID text as the block or ink key. 16 bytes leading each stroke record. Non-UUID source ids need a new id and a consistent mapping. | same | `CT/blocks.rs` round_trip_all_kinds; `CT/identity.rs` page_and_node_ids_survive_reload_and_concurrent_edits; `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order, a_strokes_uuid_persists_free_and_on_a_page |
| G3 | `zOrder` number (`E/canvas-document-binding.ts`) | 33-byte placement markers in the `strokes` array, winner in `placements` (`C/doc/placement.rs`). Convert: sort by zOrder (non-finite uses array index), insert in that order. Back: number by paint order. `Document::reorder`, called by the selection bar's Move forward and Move backward, per layer and as one undo step. Locked elements stay (Tauri moves them). Attached ink takes part in the same order and can be raised and lowered. Pages and PDFs stay in a background band. | form | `CT/placement.rs` repeated_moves_match_tauri_for_every_selection_of_mixed_elements; `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order; `CT/ink_order.rs` ink_drawn_over_an_image_is_on_top_and_can_be_lowered |
| G4 | `offsetX`, `offsetY` (`E/canvas-document-binding.ts`) | Blocks: `x`, `y` numbers. Strokes: packed points, plus `strokeOffsets` (8 bytes). Convert: add the offset into position. Back: write offset 0. | form | `CT/blocks.rs` round_trip_all_kinds (blocks); `CT/fields.rs` a_moved_stroke_keeps_its_offset (strokes); `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order |
| G5 | `scaleX`, `scaleY` (`E/elements/drawable-element.ts`) | Blocks: `transformScale`. Strokes: the header scale, or the linear map behind flag bit 3, over mapped geometry. Convert by mapping points and samples and writing the map. | form | `CT/ink_transform.rs` a_mirror_and_a_stretch_keep_their_sign_and_samples; `ET/pen_source.rs` restyles_of_turned_and_stretched_ink_match_the_pipeline_under_the_same_map; `CT/fields.rs` pen_style_input_and_a_stretch_persist |
| G6 | `rotation` radians (`E/elements/drawable-element.ts`) | Blocks: `transformRotation` number. Strokes: the linear map in the record header. Convert as G5. | form | `CT/ink_transform.rs` a_rotation_reloads_replicates_and_undoes_exactly; `ET/transform.rs` the_knob_turns_a_stroke_and_its_box_turns_with_it |
| G7 | `locked` bool (`E/elements/drawable-element.ts`) | `locked: true` on the block map; `locked:<uuid>` on the owning bucket for strokes, free or attached. Absent is false. | same | `CT/canvas_locks.rs` routed_stroke_uses_projected_layer_lock_and_preserves_explicit_lock; `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order |
| G8 | `pageAnchor.frameId` (`E/elements/anchorable-element.ts`) | Frame UUID in block `anchorTarget` buffer (kind 1) or in the ink placement in `inkPlacement` (`C/anchor.rs`). | form | `CT/anchor.rs` anchors_round_trip_and_ink_goes_with_its_frame; `CT/fields.rs` page_and_pdf_anchors_keep_their_stored_values |
| G9 | `pageAnchor.x`, `.y` world units (same) | Two f32 displacement from a node boundary in page units, plus two f32 world fallback. Convert: divide `x`, `y` by the page's scale. Converting either way needs page layout to find the node's origin. | form | `CT/anchor.rs` anchors_round_trip_and_ink_goes_with_its_frame; `CT/fields.rs` page_and_pdf_anchors_keep_their_stored_values |
| G10 | `pageAnchor.position` relative-position bytes (same) | 16-byte node UUID, side bit, a yrs sticky position on `nodeOrder` and, inside a text, a text spot (D117). Convert: resolve the Tauri position to a node and an offset in its text or cell, store the spot with distance 0 and keep `x`, `y` as the displacement. At a top-level figure, formula or Mermaid block leave the spot out. In a table cell always store it. If a spot with distance 0 is lost, the element shows higher by the text above its line. A converter that lays out text can store the real distance instead. Back: create a relative position at the spot or node. | form | `CT/anchor.rs` anchors_round_trip_and_ink_goes_with_its_frame; `CT/fields.rs` page_and_pdf_anchors_keep_their_stored_values; `CT/text_spots.rs`; `ET/anchor.rs` ink_drawn_in_a_paragraph_or_cell_follows_its_line_as_text_above_it_grows; golden 24 |
| G11 | `pageAnchor.blockPosition` (same) | Not stored. The sticky position and world fallback cover its deletion fallback. | derived | `CT/fields.rs` what_hangs_at_a_removed_node_stays_at_its_place |
| G12 | `pageAnchor.spaceBefore` number (same) | f32 reserved gap in the block anchor or ink placement. | same | `CT/anchor.rs` anchors_round_trip_and_ink_goes_with_its_frame; `CT/fields.rs` page_and_pdf_anchors_keep_their_stored_values |
| G13 | `makesSpace` bool (same) | Space flag bit in the anchor buffer or placement. Tauri absent means true unless a stroke, and a flag is always false. Apply that default when converting. Only elements in a page have it, see approved partial losses. | form | `CT/anchor.rs` anchors_round_trip_and_ink_goes_with_its_frame; `CT/fields.rs` page_and_pdf_anchors_keep_their_stored_values |
| G14 | `pageAnchor.sharedGap {id, height}` (`E/tools/eraser-tool.ts`) | 20 bytes: reservation UUID and f32 height, on ink placements and text block anchors (`C/anchor.rs`, `C/doc/page_ink/shared_gap.rs`). | form | `CT/shared_gap.rs` cutting_space_ink_keeps_one_reservation_through_reload_peers_and_undo |

## Stroke

Styled record: magic `IKS`, codec 1, header, solid centreline, input samples (`C/stroke/record.rs`; writer `Ed/pen.rs` finish_record). A record can also be bare geometry, which has no style or samples.

| ID | Tauri field (`E/elements/stroke-element.ts`) | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| S1 | `points` flat [x, y, pressure] | Centreline: packed words (x, y at 1/16, radius) or wide f32 records. Samples: x, y at 1/64. Convert: Tauri points become samples; build the centreline with the pen pipeline. Back: decode samples. | form | `CT/stroke_style.rs` a_paste_keeps_pen_style_and_the_samples_of_uncut_strokes; `CT/fields.rs` pen_style_input_and_a_stretch_persist |
| S2 | pressure in `points` | Sample pressure, 10 bits, stored even when the pen ignored it. Cut pieces and resized records have no samples; only radius remains. | form | `ET/pen_source.rs` restyles_after_reload_match_the_full_precision_pipeline; `CT/fields.rs` pen_style_input_and_a_stretch_persist |
| S3 | `hasPressure` | Header flag bit 0 `pressure` (pen used pressure). Convert: `hasPressure` true with `simulatePressure` not false gives true. | form | `ET/pen_source.rs` restyles_after_reload_match_the_full_precision_pipeline; `CT/fields.rs` pen_style_input_and_a_stretch_persist |
| S4 | `simulatePressure` | `false` is header flag `pressure=false`. Absent is `pressure=true`. Tauri then simulates pressure when `hasPressure` is false, which holds when no sample differs from 0 and 0.5 (`addPoint`). The retained samples give the same answer. Cut pieces keep only the radii. Rust draws such strokes at constant pressure and has no velocity simulation. The OneNote importer writes `false` for highlighters. | form | `CT/fields.rs` pen_style_input_and_a_stretch_persist |
| S5 | `stabilization` 0..1, default 0.5 | f32 `streamline_px` in screen px. The UI slider is 0..10 and px = slider × 0.6. Convert: px = stabilization × 6. Back: px / 6. The filters differ. | form | `CT/stroke_style.rs` a_paste_keeps_pen_style_and_the_samples_of_uncut_strokes; `CT/fields.rs` pen_style_input_and_a_stretch_persist |
| S6 | `color` CSS string, default black | Palette index in each centreline point, bit 7 highlighter. `strokeColors` overrides. Custom RGBA in `layers._metadata.colors` (`C/doc/palette.rs`). Back: look up the RGBA. | form | `CT/palette.rs` an_entry_is_stored_with_first_use_and_reused; `CT/fields.rs` pen_style_input_and_a_stretch_persist |
| S7 | `size`, default 12 | f32 header `width`; `strokeWidths` overrides. Editable from the selection toolbar. | same | `CT/stroke_style.rs` thickness_is_a_register_over_the_stored_centreline; `CT/fields.rs` pen_style_input_and_a_stretch_persist |
| S8 | `dashed`, only if true | Header flag bit 1. Dashes are cut at projection. Set at creation, as in Tauri. | same | `CT/stroke_style.rs` a_paste_keeps_pen_style_and_the_samples_of_uncut_strokes; `CT/fields.rs` pen_style_input_and_a_stretch_persist |

## Text box

| ID | Tauri field (`E/elements/text/element.ts`) | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| T1 | `text` string | Block `text` Y.Text (`C/doc/text.rs`). Back: take the string. | form | `CT/blocks.rs` round_trip_all_kinds; `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order |
| T2 | `richText` JSON doc | The same Y.Text with format attributes; hardBreak is `\n`. Convert: flatten runs. Back: build the JSON from runs. | form | `CT/rich_marks.rs` box_runs_and_face_are_sparse_attributes_that_merge |
| T3 | run `color`, `fontSize`, `fontFamily` | Attributes `color` (palette int), `fontSize` (int, px), `fontFamily` (string). Absent inherits. | form | `CT/rich_marks.rs` box_runs_and_face_are_sparse_attributes_that_merge |
| T4 | run `bold`, `italic`; false disables | Attributes `bold`, `italic` bool; false stored. | same | `CT/rich_marks.rs` box_runs_and_face_are_sparse_attributes_that_merge |
| T5 | box `color`, default `#1a1a1a` | Block `color` number, palette index. | form | `CT/blocks.rs` round_trip_all_kinds; `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order |
| T6 | box `fontSize`, default 24 | Block `size` f32. | same | `CT/blocks.rs` round_trip_all_kinds; `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order |
| T7 | box `fontFamily`, default `sans-serif` | Block `fontFamily` string. Absent is the default family: omit `sans-serif`. | form | `CT/fields.rs` a_text_boxs_face_persists |
| T8 | box `bold`, `italic` | Block `bold: true`, `italic: true`; absent is false. | same | `CT/rich_marks.rs` box_runs_and_face_are_sparse_attributes_that_merge (bold); `CT/fields.rs` a_text_boxs_face_persists (italic) |
| T9 | `boxWidth`, `boxHeight` | Block `w`, `h`. | form | `CT/clipboard.rs` every_kind_and_unread_field_survives_a_paste_into_another_document; `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order |

## Page frame settings

| ID | Tauri field (`E/elements/page-frame-element.ts`) | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| P1 | `displayName` | `name` string. | same | `CT/fields.rs` page_frame_settings_persist |
| P2 | `pageWidth` | Block `w`. | form | `CT/clipboard.rs` every_kind_and_unread_field_survives_a_paste_into_another_document |
| P3 | `pageHeight`, default 880 | `page_h` number. | same | `CT/fields.rs` page_frame_settings_persist |
| P4 | `pageMargin`, 0..192 | `margin` number. | same | `CT/page.rs` page_settings_round_trip_and_set_kind_keeps_nodes; `CT/fields.rs` page_frame_settings_persist |
| P5 | `pagePreset` letter, a4 or null | `preset` string; `""` is custom. | form | `CT/fields.rs` page_frame_settings_persist |
| P6 | `pageLayout` vertical, continuous | `layout` string. | same | `CT/fields.rs` page_frame_settings_persist |
| P7 | `showPageNumbers` | `page_numbers` bool. | same | `CT/fields.rs` page_frame_settings_persist |
| P8 | `lineSpacing` compact, normal, relaxed, double | `lineSpacing` string (`C/block.rs`). | same | `CT/fields.rs` page_frame_settings_persist; `ET/anchor.rs` page_spacing_inherits_frame_preset_and_reflows_for_node_override |
| P9 | `contentFormat`=3 and XML fragment `pf-<uuid>` | `nodes` map and `nodeOrder` array on the block. The snapshot header versions the format. Convert: parse the fragment into nodes. Back: build the fragment and set 3. | derived | `CT/page.rs` nodes_insert_move_remove_convert_and_round_trip; `CT/fields.rs` page_node_kinds_and_their_attributes_persist |

## Page nodes

Record fields are in `nodes[<uuid>]` (`C/node.rs`, `C/doc/nodes.rs`). The Tauri source is `E/page-frame/pm/schema.ts`.

| ID | Tauri node or attr | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| N1 | paragraph | kind `p` with shared `text`. | same | `CT/page.rs` nodes_insert_move_remove_convert_and_round_trip; `CT/fields.rs` every_mark_and_a_stored_picture_persist |
| N2 | heading.level 1..3 | kind `h`, level 1..6. | same | `CT/fields.rs` page_node_kinds_and_their_attributes_persist |
| N3 | block `lineSpacing` | `style.lineSpacing`; absent inherits. In a table cell `<col>:ls`, see partial losses. | same | `ET/anchor.rs` page_spacing_inherits_frame_preset_and_reflows_for_node_override; `CT/fields.rs` every_mark_and_a_stored_picture_persist |
| N4 | bulletListItem.indent | kind `bullet`, level up to 4. | same | `CT/fields.rs` page_node_kinds_and_their_attributes_persist |
| N5 | orderedListItem.order | `start` integer on the run head; 1 omitted. Back: head start plus position. | form | `CT/fields.rs` page_node_kinds_and_their_attributes_persist |
| N6 | orderedListItem.indent | kind `ordered`, level. | same | `CT/fields.rs` page_node_kinds_and_their_attributes_persist |
| N7 | checkListItem.checked, indent | kind `task`, level, `checked` bool. | same | `CT/fields.rs` page_node_kinds_and_their_attributes_persist |
| N8 | blockquote.calloutType | kind `quote`, optional callout string. Lines after a callout are plain quotes. | same | `CT/fields.rs` page_node_kinds_and_their_attributes_persist |
| N9 | hardBreak | Embed `{type:"hardBreak"}`. | same | `CT/page.rs` inline_atoms_survive_concurrent_unicode_text_and_node_copy; `CT/fields.rs` hard_breaks_mentions_and_note_links_persist |
| N10 | codeBlock.language | kind `code`, `lang` string. | same | `CT/fields.rs` page_node_kinds_and_their_attributes_persist |
| N11 | codeBlock.blockId | Page code: the node UUID. Convert: reuse a UUID blockId as node id. Table cell code: `id` in the block's kind map. Convert: copy a UUID blockId there. | form | `CT/identity.rs` page_and_node_ids_survive_reload_and_concurrent_edits; `CT/cell_code.rs` an_id_is_minted_once_and_reaches_a_reload_and_a_replica |
| N12 | mathBlock | kind `math`, text. | same | `CT/fields.rs` page_node_kinds_and_their_attributes_persist |
| N13 | mathInline | Embed `{latex}`. | same | `CT/fields.rs` figure_source_alt_formula_and_decoration_marks_persist |
| N14 | horizontalRule | kind `rule`. | same | `CT/fields.rs` page_node_kinds_and_their_attributes_persist |
| N15 | pageBreak | kind `break`. | same | `CT/fields.rs` page_node_kinds_and_their_attributes_persist |
| N16 | figure.src | `src` string; a `blob:` source becomes a media reference. | form | `CT/fields.rs` figure_source_alt_formula_and_decoration_marks_persist (https source); `CT/fields.rs` every_mark_and_a_stored_picture_persist |
| N17 | figure.alt, null default | `alt` string; null is `""`. | form | `CT/fields.rs` figure_source_alt_formula_and_decoration_marks_persist |
| N18 | figure.width fraction, default 1 | `width` in [0.15, 1); absent is 1. | form | `CT/rich_marks.rs` figure_size_and_caption_are_stored_merged_and_undone; `CT/fields.rs` every_mark_and_a_stored_picture_persist |
| N19 | figure.aspect | `aspect` positive number. | same | `CT/rich_marks.rs` figure_size_and_caption_are_stored_merged_and_undone; `CT/fields.rs` every_mark_and_a_stored_picture_persist |
| N20 | figure caption inline content | `caption` Y.Text with marks and embeds; absent when empty. | same | `CT/rich_marks.rs` figure_size_and_caption_are_stored_merged_and_undone; `CT/fields.rs` every_mark_and_a_stored_picture_persist |
| N21 | mention {id, label} | Embed with `type`, `id`, `label`. Drawn as `@label`. No editor command creates one; Tauri creates one only from parsed HTML. | unreachable | `CT/page.rs` inline_atoms_survive_concurrent_unicode_text_and_node_copy; `CT/fields.rs` hard_breaks_mentions_and_note_links_persist |
| N22 | noteLink {title, noteId, pageFrameId} | Embed with `type`, `title`, `noteId`, `pageFrameId` (nullable). Created from `[[..]]` Markdown with both ids null. Tauri's autocomplete sets `noteId` (`E/page-frame/pm/autocomplete/note-link.ts`); Rust has none. | unreachable | `CT/page.rs` inline_atoms_survive_concurrent_unicode_text_and_node_copy; `CT/fields.rs` hard_breaks_mentions_and_note_links_persist |

## Marks

Same attributes in page text, captions, cells and boxes (`C/node.rs`).

| ID | Tauri mark | Rust attribute | Status | Test |
|---|---|---|---|---|
| M1 | bold, italic | `bold`, `italic` bool | same | `CT/page.rs` inserted_marks_do_not_leak_from_neighbours; `CT/fields.rs` every_mark_and_a_stored_picture_persist |
| M2 | underline | `underline` bool | same | `CT/fields.rs` figure_source_alt_formula_and_decoration_marks_persist |
| M3 | strikethrough | `strike` bool | same | `CT/fields.rs` figure_source_alt_formula_and_decoration_marks_persist |
| M4 | code, also beside other marks from Markdown | `code` bool; other marks may stand beside it (migration M7) | same | `CT/rich_marks.rs` code_excludes_the_other_marks |
| M5 | link.href | `link` string | same | `CT/rich_marks.rs` a_custom_colour_and_link_title_survive_copy_between_documents; `CT/fields.rs` every_mark_and_a_stored_picture_persist |
| M6 | link.title | `link` map `{href, title}` | form | same as M5 |
| M7 | fontFamily | `fontFamily` string | same | same as M5 |
| M8 | fontSize, pt | `fontSize` int, pt on a page | same | same as M5 |
| M9 | textColor, with adaptive ink sentinel | `color` palette int; theme ink when no entry. Convert the sentinel to theme ink (absent attribute). | form | same as M5 |

## Tables

Keys: `columns`, `rowOrder`, `rowRecords`, `colRatios`, `align.<col>`, row `:head`, cell `<col>` Y.Text with `<col>:h`, `:ls`, `:k`, `:w`, `:cols`, `:rows` (`C/table.rs`, `C/doc/tables.rs`).

| ID | Tauri (`E/page-frame/pm/schema.ts`) | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| B1 | rows, columns, cell text | Column and row UUIDs; one Y.Text per cell. | form | `CT/table_cells.rs` every_cell_field_persists_reloads_and_reaches_a_peer |
| B2 | `table_header` cells anywhere | Row `head` flag and per-cell `<col>:h` override. | form | same |
| B3 | `colRatios` array | `colRatios` map column UUID to number. Applies only with every column present. Back: list in column order. | form | same |
| B4 | `colwidth` array or null | `<col>:w` px integer for each covered column that has a width. Back: list the widths of the covered columns with 0 for none, or null when all are absent. Sizes the columns when `colRatios` does not apply, as in Tauri, but shrinks to fit the page where Tauri overflows it. | form | `CT/table_cells.rs` cell_widths_follow_their_columns_through_merges_peers_undo_and_reload; `ET/page_table_cells.rs` stored_cell_widths_size_the_table_until_its_boundary_is_dragged |
| B5 | `colspan`, `rowspan` | `<col>:cols`, `<col>:rows` list covered UUIDs. Back: count them. Pasting creates and splits merged cells (D112). | same | `CT/table_cells.rs` merged_cells_reach_a_peer_by_updates_alone_and_reload, removing_the_first_column_or_row_of_a_merged_cell_keeps_its_content; `ET/page_paste.rs` html_cells_pasted_in_a_table_grow_it_and_split_the_merged_cells_they_cross, own_merged_cells_keep_their_spans_and_fill_or_are_cut_to_a_selection |
| B6 | several textblocks per cell | Embeds `{block: kind}` split the cell text; `<col>:k` is the first block's kind. | form | `CT/table_cells.rs` every_cell_field_persists_reloads_and_reaches_a_peer |
| B7 | marks and inline atoms in cells | Attributes and embeds on the cell text. | same | `CT/table_cells.rs` every_cell_field_persists_reloads_and_reaches_a_peer |

## PDF anchor

| ID | Tauri (`E/elements/anchorable-element.ts`) | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| A1 | `kind: 'pdf'` | Blocks: `anchorTarget` kind 2, 62 or 66 bytes. Ink: tag 3 placement, 76 bytes (`C/anchor/pdf_ink.rs`). | form | `CT/pdf_order.rs` pdf_attachment_resolves_its_stable_page_and_preserves_fallback; `CT/pdf_ink_projection.rs` scaled_ink_round_trips_between_a_blank_pdf_page_free_ink_and_text; `CT/fields.rs` page_and_pdf_anchors_keep_their_stored_values |
| A2 | `frameId`, `page` number or blank id | Frame UUID and page UUID. Convert: map the page number to that page's UUID. Back: map to source index or blank id. | form | `CT/pdf_order.rs` pdf_attachment_resolves_its_stable_page_and_preserves_fallback; `CT/fields.rs` page_and_pdf_anchors_keep_their_stored_values |
| A3 | `x`, `y` page points | Two f32 page points (ink: displacement). | same | `CT/pdf_order.rs` pdf_attachment_resolves_its_stable_page_and_preserves_fallback; `CT/fields.rs` page_and_pdf_anchors_keep_their_stored_values |
| A4 | `scaleX`, `scaleY` | Blocks: a reference scale per axis and the authored rectangle (D116). With natural size n and PDF scale F, write F as the reference. Images, shapes, formulas, text boxes and audio get the size n × S × F and a sign of S on their own `transformScale`. Widgets and output cards are laid out at n, so they keep the size n and get the `transformScale` S × F. Ink: the scale is mapped into its geometry. Tauri limits F to at least 0.001. | form | `CT/pdf_anchor_scale.rs`; `CT/pdf_ink_projection.rs` ink_on_a_stretched_pdf_keeps_both_of_tauris_anchor_scales; golden 23 |

## PDF

| ID | Tauri (`E/elements/pdf/`) | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| F1 | `pdfData` bytes | `pdfSource[0]` media reference. Convert: store the bytes as a blob. | form | `CT/blocks.rs` pdf_original_identities_survive_metadata_edits_and_reload; `CT/fields.rs` a_pdfs_source_name_text_layout_and_page_order_persist |
| F2 | `pageSizes [{w,h}]` | `pdfSource[1]`: 24 bytes per page (UUID, f32 w, f32 h). | form | same |
| F3 | `fileName` | `pdfFileName` string. | same | `ET/pdf_ui.rs` import_names_the_file_and_stores_each_pages_text; `CT/fields.rs` a_pdfs_source_name_text_layout_and_page_order_persist |
| F4 | `pageLayout` horizontal or vertical | `pdfLayout = "horizontal"`; absent is vertical. | form | `ET/pdf_ui.rs` the_frame_menu_switches_between_pages_and_columns; `CT/fields.rs` a_pdfs_source_name_text_layout_and_page_order_persist |
| F5 | `pageOrderCustom` | Implied by `pdfOrder` entries. | derived | `CT/pdf_order.rs` pdf_page_order_retains_original_identity_and_ignores_old_source_edits; `CT/fields.rs` a_pdfs_source_name_text_layout_and_page_order_persist |
| F6 | `pageOrder` pdf entries | `pdfOrder` markers, active and removed sets keyed by page UUID. Back: emit source indices in marker order. `Document::move_pdf_page` has no editor caller, and Tauri has no command that moves a page. | form | same |
| F7 | `pageOrder` blank entries | `pdfOrder.blanks`: UUID with home page and two f32. Size fallback is 612 × 792. | form | same |
| F8 | `pdfText` string array | `pdfPageText` map by page UUID. Back: array by source index. | form | `CT/blocks.rs` original_pdf_extraction_validates_page_identity_and_survives_reload; `CT/fields.rs` a_pdfs_source_name_text_layout_and_page_order_persist |

## Image

| ID | Tauri (`E/elements/image-element.ts`) | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| I1 | `imageData` bytes | `blob` media reference. | form | `CT/blocks.rs` image_crop_and_flag_references_survive_peer_projection_and_reload; `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order |
| I2 | `naturalWidth`, `naturalHeight` | `sourceWidth`, `sourceHeight`. | same | same |
| I3 | `cropX`, `cropY`, `cropW`, `cropH` | Same names, source px. | same | same |
| I4 | `sourceUrl`, http(s) only | `sourceUrl` string or null. Any string is stored; only http(s) is opened (`Ed/session/crop.rs`). Set by Insert, Image or PDF, from an http(s) address (`Ed/view/hud/embed.rs`; images only, no credentials, at most 32 MiB and 100 megapixels). | same | same |

## Shape

| ID | Tauri (`E/elements/shape-element.ts`) | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| H1 | `shapeType`, `geom` flat | `shape` name (line, rect, ellipse, triangle, quad), `pts` f32 buffer in the unit box; rect is `w`, `h`. Convert: normalise geom to the box. | form | `CT/shape.rs` round_trip_every_shape; `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order |
| H2 | `color` CSS | `color` palette index. | form | same |
| H3 | `size` | `size` number. Editable. | same | same |
| H4 | `dashed` | `dashed` bool. | same | same |
| H5 | `filled` | `filled` bool. | same | same |

## LaTeX

| ID | Tauri (`E/elements/latex/element.ts`) | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| L1 | `latex` | `src` string. Rust also stores `color`. Size is the rect width over natural width. | same | `CT/blocks.rs` round_trip_all_kinds; `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order |

## Audio

| ID | Tauri (`E/elements/audio/element.tsx`) | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| U1 | `audioData` bytes | `audio_source[0]` media reference. Codec is `encoded` for imported bytes. | form | `CT/blocks.rs` audio_source_keeps_original_media_through_caption_updates_and_reload; `CT/fields.rs` an_audio_blocks_source_and_creator_persist |
| U2 | `mimeType` | `audio_source[2]` string, never empty. Convert: Tauri can store `""`; write a default type, or the recording is hidden. | same | same |
| U3 | `duration` | `audio_source[4]` f64 seconds. | same | same |
| U4 | `fileName` | `audio_source[3]` string. | same | same |
| U5 | `transcriptSegments` | `audioCaptions["<digest>/<uuid>"]` = start, end, `text` Y.Text. Convert: key by the new blob digest. Back: sort by start. Neither side has a command that edits a segment. | form | `CT/fields.rs` a_transcription_claim_persists_until_a_transcript_and_stays_outside_undo; `CT/blocks.rs` shared_captions_merge_and_stay_with_their_recording; `ET/audio_state.rs` an_imported_clip_streams_to_play_seek_and_transcribe_and_edits_survive_reload, a_recording_is_claimed_until_its_transcription_ends |
| U6 | `creatorPeerId` | `creatorPeerId` string on the block. | same | `CT/audio_owner.rs` an_empty_recording_slot_stays_with_its_creating_device_and_a_copy_goes_to_the_paster; `CT/fields.rs` an_audio_blocks_source_and_creator_persist |
| U7 | `transcribingPeerId` | Optional `transcribingPeerId` string on the audio block while a transcription is unfinished (D93). Convert: drop `""`. | same | `CT/fields.rs` a_transcription_claim_persists_until_a_transcript_and_stays_outside_undo; `ET/audio_state.rs` an_interrupted_transcription_resumes_on_its_device_and_shows_on_live_peers |

## Code output

| ID | Tauri (`E/elements/code-output/element.tsx`) | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| O1 | `frameUuid`, `blockId` | `page`, `code` UUID strings; `code` names a node or a cell block of that frame; `provenance` 32 bytes on a snapshot. | form | `CT/code.rs` code_output_round_trips_with_saved_output; `CT/fields.rs` a_code_cards_link_sizing_and_saved_run_persist; `CT/cell_code.rs` a_repeated_id_names_the_first_block_in_document_order |
| O2 | `detached` | `detached` bool. | same | `CT/code.rs` moving_a_card_pins_it_and_resizing_stops_auto_fit; `CT/fields.rs` a_code_cards_link_sizing_and_saved_run_persist |
| O3 | `autoSize`, absent true | `auto_size` bool. | same | same |
| O4 | `width`, `height` | `w`, `h`. | form | `CT/clipboard.rs` every_kind_and_unread_field_survives_a_paste_into_another_document; `CT/fields.rs` a_code_cards_link_sizing_and_saved_run_persist |
| O5 | `savedOutput` object | `saved` JSON string. | form | `CT/code.rs` code_output_round_trips_with_saved_output; `CT/fields.rs` a_code_cards_link_sizing_and_saved_run_persist |

## Widgets

Tauri `E/elements/widget/element.ts` and `E/elements/sized-card-element.ts`, added in `6512dc59`.

| ID | Tauri | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| W1 | `html` string, otherwise read as `""` | `html` string. Convert values above 256 KiB as they are; readers accept them. | same | `CT/widget.rs` source_and_state_are_kept_to_the_byte_and_null_empty_and_missing_state_stay_apart, unreadable_fields_leave_a_usable_widget_and_survive_edits_to_others; golden 22 |
| W2 | `state` JSON string or null | `state` string or null. Convert malformed text as it is. | same | same; `CT/widget.rs` undo_covers_edits_and_never_takes_back_what_the_widget_saved |
| W3 | `autoSize`, absent true | `auto_size` bool. | same | `ET/transform.rs` dragging_a_widgets_edge_fixes_its_size_and_keeps_its_source_and_state |
| W4 | `width`, `height`, absent 640 and 416 | `w`, `h`. Convert: write the defaults when absent. | form | same |
| — | Height fitted to the content, theme, frame permissions | Not stored on either side. | transient | |

The common element fields, page anchors included, apply to widgets.

## Flags

| ID | Tauri | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| K1 | `label` (`E/elements/flag-element.ts`) | `label` string. | same | `ET/insert.rs` flags_are_edited_by_id_after_reload_and_stepped_in_reading_order; `CT/fields.rs` every_simple_block_keeps_its_values_rect_lock_and_order |
| K2 | `flagTypeId` | `flagTypeId` string. | same | same |
| K3 | `FlagType {id, name, color}` (`E/sync/repo/types.ts`) | Repository `Settings.flag_types` JSON (`C/repository/manifest.rs`). | same | `CT/repository.rs` flag_types_survive_reopening; `CT/sync_github.rs` flag_types_reach_another_device; `ET/flag_types.rs` types_are_added_renamed_recoloured_and_deleted_with_their_flags_everywhere |

## Canvas style

`layers._metadata.style` (`C/doc/style.rs`). Rust writes only the edited field. Tauri's first edit copies the whole style into `canvasStyle` (`E/canvas-style.ts`). Convert: copy the stored values. Edits are outside undo (D79).

| ID | Tauri | Rust record, key, type | Status | Test |
|---|---|---|---|---|
| V1 | `pattern` | `pattern` | form | `ET/canvas_style.rs` each_field_is_authored_alone_survives_reload_and_returns_to_inherited; `CT/fields.rs` canvas_style_and_custom_colours_persist |
| V2 | `backgroundColorMode`, `backgroundColor` | `backgroundMode`, `background` | form | same |
| V3 | `patternColorMode`, `patternColor` | `patternMode`, `patternColor` | form | same |
| V4 | `image` {data URL, width, height} | `tile` [media reference, width, height], or null to suppress. Convert: decode the data URL into a blob. | form | `ET/canvas_style.rs` the_image_is_scaled_stored_as_a_blob_suppressed_or_inherited; `CT/fields.rs` canvas_style_and_custom_colours_persist |
| V5 | device preferences `canvas-background*` | Same keys (`crates/client/src/prefs.rs`). | same | `crates/client/tests/settings.rs` canvas_style_defaults_are_device_prefs_that_the_canvas_inherits |

## Completeness of the field list

The Tauri writers persist three roots: the `elements` array (`E/ydoc-manager.ts`), the `canvasStyle` map and the `pf-<uuid>` fragments. The element writers, `getYMapProps` methods, clipboard adapter, MCP writers, page-frame migration, editor schema, and the OneNote importer and flag edits in `src-tauri/src/repository_engine/` were read. No persisted field was found outside the rows above. Some rows group related keys, such as `offsetX` and `offsetY`.

Going the other way, these Rust keys have no Tauri field:

| Rust key | Author in the editor |
|---|---|
| Block `color` on `latex` | insert and recolour |
| `align.<col>` | table toolbar and Markdown |
| `col.<col>.<property>`, and node `style.<name>` other than `lineSpacing` | none; `Document::set_col_style` and `set_node_style` have no other caller |
| Layer `visible`, `locked` and placement | layers panel |
| `destinations` and cross-layer routes | none; `Document::move_to_layer` has no editor caller |
| `provenance` on `code_output` | written when a card is saved |

## Where the docs contradict the code

`docs/canvas-schema-decisions.md` is a log of its time. Entries such as D3, D7, D24, D28, D29, D49, D57 and D82 still call work open, or describe the code before it, that is now done (`C/doc/placement.rs`, `C/doc/page_ink.rs`, `C/doc/page_ink/copy.rs`, `C/stroke/record.rs`, `C/stroke/wide.rs`).

## Historical

These describe earlier code. They matter only for reading old development data and old claims.

- Baseline packing (still the packed geometry form): x and y are signed 22-bit values at 1/16, range -131072 to 131071.9375. Radius is 10 bits at 1/16, at most 63.9375. Colour is bits 22 to 29. Bit 30 marks a continued segment. Ink outside these limits now uses the wide form (D57).
- The baseline packed words used native byte order. Current records are little-endian.
- The baseline stored no pressure, style or samples, and had no image or flag blocks, transforms, or canvas style.
- The baseline found media by scanning for 64-character hex text. Typed media references replaced this (D36).
- Tauri can externalise large values as `myelin-media:` markers in its repository (`src-tauri/src/repository_engine/media.rs`). A converter must resolve them before reading `pdfData`, `imageData` or `audioData`.
- Links in text can hold `myelin-pdf:<pdf>/<page>/<from>-<to>` (`E/elements/pdf/quote.ts`). A converter that gives a PDF a new id must rewrite them.
- No converter exists. Rows that say "convert" describe what one must do.
