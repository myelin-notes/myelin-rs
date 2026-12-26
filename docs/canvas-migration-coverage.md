# Legacy field coverage

Tauri `6512dc59` against `crates/migrate`. Source paths are relative to the Tauri repository; `E/` stands for `packages/editor/src/`. Numbers in the fixtures column are the fixtures in `crates/migrate/tests/fixtures/tauri` that hold the field; all of them run through the converter and the validator in `lifecycle.rs`. "none" means no fixture and no test holds the field or form.

An independent reviewer made this table from both sources and checked its names with a script. A `Loss` note keeps a document from being written. Any other note is listed in the report and the document is written.

No field is dropped without a note, except the two that hold nothing a user made: `meta.nextIndex` and the stale fallback transform of an element on a PDF.

## Fields every element has

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `type` number 0 to 10 | `E/canvas-element-factory.ts:40` | block kind, or a stroke record | canvas.rs `elements` (`Kind::read`) | `kind`, `element` | fixtures all; 22 has every kind, 23 has 3.5 and 11; verify.rs a_repair_is_approved_only_with_its_note | Another number: `Undecided("unknown element")` |
| `uuid` string | `E/canvas-element-factory.ts:41` | block or stroke id | element.rs `id_of`, canvas.rs `elements` | `element missing`, `element added`, `repeated id` | fixtures all; not a UUID or repeated: 23; text.rs the_later_of_two_elements_with_one_id_is_kept; verify.rs a_uuid_that_is_not_canonical_has_one_derived_id | Not a UUID: hashed the same way each time. A repeated id keeps the later element, `Undecided("repeated id")` |
| `zOrder` number | `E/canvas-document-binding.ts:233` | placement order; the number is not kept | canvas.rs `elements` | `paint order` | fixtures all; set out of array order: 18; lifecycle.rs random documents | Absent or not finite uses the array index, as in Tauri. Pages and PDFs stay behind the rest |
| `offsetX`, `offsetY` | `E/elements/drawable-element.ts:430` | `rect` origin; strokes: sample positions and record offset | canvas.rs `element`, then each kind | `geometry`, `sample position`, `fallback position` | fixtures all; not finite: 23; ink.rs positions_survive_large_offsets | Narrowed to f32. Not finite: `Invisible("position")` |
| `scaleX`, `scaleY` | `E/elements/drawable-element.ts:436` | `transform.scale`; strokes: record linear map; text boxes: width and height | canvas.rs `element`, then each kind | `geometry`, `scale`, `drawn width` | fixtures not 1: 03 05 06 07 12 13 14 17 23 24; ink.rs the_pose_places_samples_and_scales_the_nib | Zero hides an element: `Invisible("scale")`. A flag's scale: `NotShown("flag scale")`. Pages and PDFs lose the sign, `Repaired("page transform")` for pages |
| `rotation` radians | `E/elements/drawable-element.ts:444` | `transform.radians`; strokes: record linear map | canvas.rs `element`, then each kind | `geometry` | fixtures 03 04 05 10 13 14 23; not the default: 03 05 13 14 23; text.rs a_scaled_box_wraps_wider_and_is_not_mirrored | Pages and PDFs cannot turn: noted `Repaired`. Text box, audio, card and widget rotation has no fixture |
| `locked` true | `E/elements/drawable-element.ts:447` | lock set of the layer | canvas.rs `element`, lib.rs `convert` (`import_locks`) | `locked` | fixtures 05 13 17 18 23; lifecycle.rs random documents; verify.rs unlock, lock ink | Only `true` locks |
| any key no class reads | `E/canvas-element-factory.ts:39` | none | canvas.rs `elements`, element.rs `keys` | note required | objects.rs a_field_tauri_no_longer_reads_is_reported | Dropped as in Tauri, `Undecided("unknown field")` |

## Attachment to page text (`pageAnchor` without `kind`)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `pageAnchor` null or absent | `E/elements/anchorable-element.ts:137` | no anchor | canvas.rs `element` | `anchor frame` | fixtures most; malformed: 23 | An object that cannot be read: `Repaired("pageAnchor")`, element stays on the canvas |
| `frameId` | `E/elements/anchorable-element.ts:8` | anchor `page` | canvas.rs `anchor`, lib.rs `place` | `anchor frame` | fixtures 10 19 22; gone: 23 | Frame gone or of the wrong kind: `AnchorTargetGone`, element stays on the canvas |
| `position` bytes | `E/elements/anchorable-element.ts:12` | anchor node and text spot | canvas.rs `bytes`, page.rs `Places::resolve`, `find`, `text` | `anchor node`, `anchor offset` | fixtures 10 19 22; malformed: 23; page.rs every_position_of_a_tauri_page_resolves, format_2_source_text_is_normalized_and_positions_follow | Nothing resolves: start of the page, `Repaired("anchor position")` |
| `blockPosition` bytes | `E/elements/anchorable-element.ts:14` | not kept | page.rs `Places::resolve` (fallback) | `anchor node` when `position` fails | fixtures 10 (one resolves only through it) 19 22; malformed: 23 | Only a fallback in Tauri too (G11) |
| `spaceBefore` | `E/elements/anchorable-element.ts:16` | anchor `space_before` | canvas.rs `anchor`, lib.rs `place` | `space before` | fixtures 10 19 22 23; not the default: 10 23 | Below 0 or not finite becomes 0 without a note |
| `x`, `y` | `E/elements/anchorable-element.ts:18` | anchor `offset`; strokes also world position | canvas.rs `anchor`, lib.rs `place` | `anchor distance`, `sample position` | fixtures 10 19 22; malformed: 23 | Not a number: `Repaired("pageAnchor")` |
| `sharedGap.id` | `E/elements/anchorable-element.ts:10` | shared gap id | canvas.rs `anchor`, lib.rs `place` | `shared gap` | fixtures 10 | Dropped when the element makes no space |
| `sharedGap.height` | `E/elements/anchorable-element.ts:10` | shared gap height, f32 | canvas.rs `anchor` | `shared gap height` | fixtures 10 |   |
| `makesSpace` boolean | `E/elements/anchorable-element.ts:140` | anchor `makes_space` | canvas.rs `element` | `makes space` | fixtures 03 04 05 06 09 10 12 13 14 15 16 17 18 19 20 21 22 23; page.rs a_gap_inside_a_paragraph_is_reported | Absent: true except for strokes. Always false for flags. Approved: `SpaceWithoutText` off a page (G13). `NotShown("gap inside a paragraph")` |

## Attachment to a PDF page (`pageAnchor.kind` is `pdf`)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `kind` | `E/elements/anchorable-element.ts:26` | anchor kind | canvas.rs `anchor` | `anchor frame` | fixtures 12 22; pdf.rs pages_and_anchors_show_where_tauri_had_them |   |
| `frameId` | `E/elements/anchorable-element.ts:27` | anchor `frame` | canvas.rs `anchor`, lib.rs `place` | `anchor frame` | fixtures 12 22 | As above when gone |
| `page` number (original page) | `E/elements/anchorable-element.ts:28` | page id | pdf.rs `Plan::arrange`, `Pages::find` | `anchor page` | fixtures 12 22 | A page no longer shown: `AnchorTargetGone` |
| `page` string (blank id) | `E/elements/anchorable-element.ts:23` | page id | pdf.rs `Plan::arrange` | `anchor page` | fixtures 12 | A repeated blank id names its last page |
| `x`, `y` page units | `E/elements/anchorable-element.ts:30` | element position through the page | lib.rs `place` | `geometry`, `sample position` | fixtures 12 22 |   |
| `scaleX`, `scaleY` | `E/elements/anchorable-element.ts:33` | element scale through the page | lib.rs `place` | `geometry`, `scale` | fixtures 12 22; not the default: none; pdf.rs (1.5, 2) | The element's own `offsetX`, `offsetY`, `scaleX`, `scaleY` are stale fallbacks here and are not kept |

## Stroke (0)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `points` flat [x, y, pressure] | `E/elements/stroke-element.ts:196` | record samples and drawn line | ink.rs `points`, `draw` | `sample position`, `sample count`, `drawn line` | fixtures 03 04 10 12 21 22 23 24 (23 damaged) | Line redrawn with the Rust pen (M2). Bad triples dropped, `Repaired("points")`. Coordinates past 2^23: `Lost` |
| `points` as a `Y.Array` | `E/elements/stroke-element.ts:196` | same | ink.rs `list` | same | ink.rs a_y_array_of_points_reads_like_a_plain_one | Older documents; no fixture |
| pressure in `points` | `E/elements/stroke-element.ts:196` | sample pressure, 10 bits | ink.rs `points` | `sample pressure` | fixtures all with strokes; ink.rs damaged_points_are_dropped_and_noted | Quantized (approved). Default for a bad first sample (0.25) has no test |
| more than 1,000,000 points | `E/elements/stroke-element.ts:196` | cut | ink.rs `stroke` | `sample count` | none | `Lost("stroke samples")`, not written. No test |
| `color` | `E/elements/stroke-element.ts:170` | palette index, bit 7 highlighter | ink.rs `color_of`, ink/color.rs | `colour` | fixtures 03 04 10 12 21 22 23 24; not the default: 03 22 23 24; ink.rs colours_are_read_as_canvas_reads_them, stroke_colour_defaults_to_literal_black_and_carries_the_highlight | Approved: `NearestColor` when 119 entries are used. Other alpha: `Undecided("color alpha")` |
| `size` | `E/elements/stroke-element.ts:174` | record `width` | ink.rs `stroke` | `width`, `drawn width` | fixtures 03 04 10 12 21 22 23 24 | Absent 12. Above 10,000 clamped, `Repaired("size")` |
| `stabilization` 0 to 1 | `E/elements/stroke-element.ts:180` | record `streamline_px`, times 6 | ink.rs `stroke` | `streamline` | fixtures 03 04 10 12 21 22; not the default: 04; ink.rs the_pose_places_samples_and_scales_the_nib | Absent 0.5 |
| `hasPressure` | `E/elements/stroke-element.ts:192` | record flag `pressure` | ink.rs `stroke` | `pressure flag` | fixtures 03 04 10 12 21 22 23 24; not the default: 03 04 10 12 21 22 23; ink.rs pressure_is_used_only_when_tauri_used_it |   |
| `simulatePressure` | `E/elements/stroke-element.ts:184` | record flag `pressure` | ink.rs `stroke` | `pressure flag` | fixtures 03 04 24; same test |   |
| `dashed` | `E/elements/stroke-element.ts:188` | record flag `dashed` | ink.rs `stroke` | `dashed` | fixtures 03 | Dash spacing waits for the owner |

## Shape (5)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `shapeType` | `E/elements/shape-element.ts:145` | `shape` name | ink.rs `shape`, `fit` | `shape kind` | fixtures 04 05 10 12 18 21 22 23; all four kinds: 05; unknown: 23 | Unknown: `Unreadable("shape type")`. A rect that is not upright becomes a quad |
| `geom` flat numbers | `E/elements/shape-element.ts:167` | `rect` and unit points | ink.rs `fit` | `geometry` | fixtures 04 05 10 12 18 21 22 23; ink.rs shapes_keep_their_vertices…, malformed_shapes… | Negative ellipse radius: `Repaired("shape geometry")` |
| `color` | `E/elements/shape-element.ts:150` | palette index | ink.rs `color_of` | `colour` | fixtures 04 05 10 12 18 21 22 23; not the default: 05 23 | Absent `#191c1e`. As for strokes |
| `size` | `E/elements/shape-element.ts:154` | `size` | ink.rs `shape` | `width` | fixtures 04 05 10 12 18 21 22 23; random documents (absent) | Absent 8 |
| `dashed` | `E/elements/shape-element.ts:159` | `dashed` | ink.rs `shape` | `dashed` | fixtures 05 |   |
| `filled` | `E/elements/shape-element.ts:163` | `filled` | ink.rs `shape` | `filled` | fixtures 05 | Ignored on a line |

## Text box (1)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `text` | `E/elements/text/element.ts:125` | `text`, only when there is no usable `richText` | text.rs `convert` | `text` | fixtures 06 09 10 12 19 22 23 24; without `richText`: 24; text.rs rich_text_wins_over_text… | `richText` wins in Tauri too |
| `richText` document | `E/elements/text/element.ts:147` | `text` and `runs` | text.rs `parse` | `text`, `text marks` | fixtures 06 09 10 12 19 22 23 | Rejected document: `Repaired("richText")` and `text` is used |
| `richText` hardBreak | `E/elements/text/rich-text.ts:13` | `\n` | text.rs `parse` | `text` | fixtures 06 09 |   |
| run `color` | `E/elements/text/rich-text.ts:24` | run palette index | text.rs `marks` | `text marks` | fixtures 06 | Past 119 colours it is noted `NearestColor`, but the validator rejects it: **wrong verdict** |
| run `fontSize` | `E/elements/text/rich-text.ts:25` | run size, whole | text.rs `marks` | `text marks` | fixtures 06; text.rs rich_text_wins_over_text… | Approved: `FontSize` when rounded |
| run `fontFamily` | `E/elements/text/rich-text.ts:26` | run family | text.rs `marks` | `text marks` | fixtures 06 |   |
| run `bold` | `E/elements/text/rich-text.ts:27` | run `bold` or `unbold` | text.rs `marks` | `text marks` | fixtures 06 (`true`; `false` only in a box that is not bold) | `false` in a bold box: dropping it fails no test, the validator would see it |
| run `italic` | `E/elements/text/rich-text.ts:28` | run `italic` or `unitalic` | text.rs `marks` | `text marks` | fixtures 06 (only `false` in a box that is not italic) | `false` in an italic box: as for bold |
| two `textStyle` marks on a run | `E/elements/text/rich-text.ts:22` | last one | text.rs `parse` | `text marks` | none | Not written by Tauri |
| box `color` | `E/elements/text/element.ts:132` | block `color` | text.rs `convert` | `colour` | fixtures 06 09 10 12 19 22 23 24; not the default: 06 24 | Absent `#1a1a1a`, kept literally (waits for the owner) |
| box `fontSize` | `E/elements/text/element.ts:135` | block `size` | text.rs `convert` | `text size` | fixtures 06 09 10 12 19 22 23 24; not the default: 06 10 24 | Absent 24, which no test holds |
| box `fontFamily` | `E/elements/text/element.ts:138` | `face.family` | text.rs `convert` | `font family` | fixtures 06 09 10 12 19 22 23 24; not the default: 06 24 | `sans-serif` is the default and left out; no test holds that |
| box `bold`, `italic` | `E/elements/text/element.ts:141` | `face.bold`, `face.italic` | text.rs `convert` | `bold`, `italic` | fixtures 06 09 10 12 19 22 23; not the default: 06 |   |
| `boxWidth` | `E/elements/text/element.ts:152` | `rect` width, times scale | text.rs `convert` | `geometry` | fixtures 06 09 10 12 19 22 23 24; not the default: 06 10 24 | Absent 200 |
| `boxHeight` | `E/elements/text/element.ts:155` | `rect` height, times scale | text.rs `convert` | `text height` | fixtures 06 09 10 12 19 22 23 24; not the default: 06 10 24; text.rs a_box_stored_without_a_height_fits_its_lines | 0 (OneNote) becomes the height of its lines |

## Image (2)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `imageData` reference | `E/elements/image-element.ts:101` | `blob` digest | media.rs `blob` | `media`, `media bytes` | fixtures 20; objects.rs missing_media…; repository.rs missing_and_corrupt_media… | Missing or corrupt: reference kept (M4) |
| `imageData` inline bytes | `E/elements/image-element.ts:101` | `blob` digest and `Converted::media` | media.rs `inline` | `media`, `media bytes` | fixtures 13 20 22 24 | Format Rust cannot draw: `NotShown("image format")` |
| `naturalWidth`, `naturalHeight` | `E/elements/image-element.ts:74` | `source_size` | objects.rs `image` | `image size` | fixtures 13 20 22 24; objects.rs a_missing_size_is_read_from_the_file_as_it_shows | Bad: read from the file, `Repaired("natural size")`, then withheld as not validated |
| `cropX`, `cropY`, `cropW`, `cropH` | `E/elements/image-element.ts:80` | `crop` | objects.rs `image`, `inward` | `crop`, `geometry` | fixtures 13 20 22 24; objects.rs a_crop_past_the_source… | Cut to the source, `Repaired("crop")` |
| `sourceUrl` | `E/elements/image-element.ts:97` | `source_url` | objects.rs `image` | `source url` | fixtures 13 | Not http(s): dropped as in Tauri, `Repaired("sourceUrl")` |

## Formula (6), flag (9), widget (10)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `latex` | `E/elements/latex/element.ts:101` | `Latex.src`; `rect` from RaTeX | objects.rs `latex`, `formula_size` | `latex source`, `geometry` | fixtures 14 22; objects.rs a_formula_keeps_its_glyph_size… | Size waits for the owner. Cannot be laid out: `NotShown("formula")` |
| flag `label` | `E/elements/flag-element.ts:90` | `Flag.label` | objects.rs `flag` | `flag label` | fixtures 09 10 17 22 |   |
| flag `flagTypeId` | `E/elements/flag-element.ts:93` | `Flag.type_id` | objects.rs `flag` | `flag type` | fixtures 09 10 17 22 |   |
| widget `html` | `E/elements/widget/element.ts:75` | `Widget.html` | objects.rs `widget` | `widget html` | fixtures 17 22; objects.rs a_widget_over_the_writer_limits_is_copied_whole | Copied, never run |
| widget `state` | `E/elements/widget/element.ts:83` | `Widget.state` | objects.rs `widget` | `widget state` | fixtures 17; same test |   |
| widget, output `autoSize` | `E/elements/sized-card-element.ts:52` | `Sizing` | objects.rs `sizing` | `auto size` | fixtures 16 17 22; not the default: 17 | Absent is automatic |
| widget, output `width`, `height` | `E/elements/sized-card-element.ts:55` | `rect` size | objects.rs `card_size` | `geometry` | fixtures 16 17 22; not the default: 17 | Absent 640 by 416, 360 by 220 |

## Code output (8)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `frameUuid` | `E/elements/code-output/element.tsx:133` | `Live.frame` | objects.rs `output` | `code link` | fixtures 16 22; objects.rs saved_output_is_shown_or_kept_as_it_was | Not a UUID: `Lost("output link")`, not written |
| `blockId` | `E/elements/code-output/element.tsx:138` | `Live.node` | objects.rs `output` | `code link` | fixtures 16 22 | Same |
| link beside `savedOutput` | `E/elements/code-output/element.tsx:146` | not kept | objects.rs `output` | not checked | objects.rs (note) | `Lost("output link")`, not written. Tauri cuts the link when it saves an output, so it never writes both |
| `detached` | `E/elements/code-output/element.tsx:143` | `OutputPlacement` | objects.rs `output` | `detached` | fixtures 16 22; not the default: 16 | With `savedOutput`: dropped without a note, not checked (a snapshot has no placement) |
| `savedOutput` | `E/elements/code-output/element.tsx:146` | `Snapshot`, or raw text in `saved` | objects.rs `output`, `json`, `keeps` | `saved output` | fixtures 16; objects.rs same test | Unknown fields: `Lost("saved output fields")`; no test holds that note |

## Audio (7)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `audioData` | `E/elements/audio/element.tsx:148` | audio source `blob` | objects.rs `audio`, `Recording::write` | `media` | fixtures 15 22 | Absent: empty slot |
| `mimeType` | `E/elements/audio/element.tsx:132` | `mime_type` | objects.rs `audio`, `audio_mime` | `mime type` | fixtures 15 22 | Empty: guessed from the bytes, `Repaired("mimeType")`. The guess is not checked by the validator or any test |
| `duration` | `E/elements/audio/element.tsx:128` | `duration` | objects.rs `audio` | `duration` | fixtures 15 22 | Not finite or below 0 becomes 0, noted |
| `fileName` | `E/elements/audio/element.tsx:125` | `file_name` | objects.rs `audio` | `file name` | fixtures 15 22 |   |
| `transcriptSegments[]` start, end, text | `E/elements/audio/element.tsx:136` | transcript segments | objects.rs `segments` | `transcript` | fixtures 15; objects.rs a_recording_keeps_its_transcript_and_creator | Equal starts are moved by one f32 step |
| `creatorPeerId` | `E/elements/audio/element.tsx:140` | `creator` | objects.rs `audio` | `creator` | fixtures 15 22 | Only compared when set or the slot is empty |
| `transcribingPeerId` | `E/elements/audio/element.tsx:144` | `transcriber` | objects.rs `audio` | `transcription claim` | fixtures 15 22 | Left out once there are segments |
| `transcript` string (release 0.2.5) | tag 0.2.5: `E/elements/audio/element.tsx:112` | none | canvas.rs `elements` | note required | objects.rs a_field_tauri_no_longer_reads_is_reported | Dropped with `Undecided("old transcript")`. Current Tauri does not show it either |

## Page (3)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `displayName` | `E/elements/page-frame-element.ts:258` | `Page.name` | page.rs `settings` | `page name` | fixtures 07 08 09 10 16 18 19 21 22 23; not the default: 07 09 18 19 | Blank becomes `Page Frame` |
| `pageWidth` | `E/elements/page-frame-element.ts:261` | `rect` width | page.rs `settings` | `geometry` | fixtures 07 08 09 10 16 18 19 21 22 23; not the default: 07 | Absent 680 |
| `pageHeight` | `E/elements/page-frame-element.ts:264` | `Page.page_h` | page.rs `settings` | `page height` | fixtures 07 08 09 10 16 18 19 21 22 23; not the default: 07 | Absent 880 |
| `pageLayout` | `E/elements/page-frame-element.ts:267` | `Page.layout` | page.rs `settings` | `page layout` | fixtures 07 08 09 10 16 18 19 21 22 23; not the default: 07 |   |
| `pageMargin` | `E/elements/page-frame-element.ts:270` | `Page.margin` | page.rs `settings` | `page margin` | fixtures 07 08 09 10 16 18 19 21 22 23; not the default: 07; page.rs settings_out_of_range_are_replaced | Clamped to 0 to 192, noted |
| `pagePreset` | `E/elements/page-frame-element.ts:273` | `Page.preset` | page.rs `settings` | `page preset` | fixtures 07 |   |
| `showPageNumbers` | `E/elements/page-frame-element.ts:276` | `Page.page_numbers` | page.rs `settings` | `page numbers` | fixtures 07 08 09 10 16 18 19 21 22 23; not the default: 07 |   |
| `lineSpacing` | `E/elements/page-frame-element.ts:279` | `Page.line_spacing` | page.rs `settings` | `page spacing` | fixtures 07 08 09 10 16 18 19 21 22 23; not the default: 07; page.rs settings_out_of_range_are_replaced | Unknown becomes normal without a note |
| `contentFormat` 1, 2, 3 | `E/elements/page-frame-element.ts:236` | not kept | page.rs `convert`, page/normalize.rs | selects the comparison | fixtures 07 08 09 10 16 18 19 21 22 23; not the default: 19; format 1 is the page without the key in 19; normalize/tests.rs | For 1 and 2 the validator runs the converter's own upgrade, then compares letters and digits with the source |
| fragment `pf-<uuid>` | `E/ydoc-manager.ts:168` | page nodes | page/read.rs `Reader::blocks` | `node count` and below | fixtures every fixture with a page | A fragment with no page element is dropped, as Tauri deletes it, `Invisible("text without a page")` |

## PDF (4)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `pdfData` | `E/elements/pdf/index.ts:271` | `Pdf.blob` | pdf.rs `convert` | `media`, `media bytes` | fixtures 11 12 18 22 | Unreadable file with stored sizes: `NotShown("unreadable pdf")` |
| `fileName` | `E/elements/pdf/index.ts:283` | pdf file name | pdf.rs `Plan::arrange` | `pdf name` | fixtures 11 12 18 22 |   |
| `pageSizes[]` w, h | `E/elements/pdf/index.ts:253` | original page sizes | pdf.rs `stored_sizes`, `parse` | `pdf pages` | fixtures 11 12 18 22; pdf.rs page_sizes_come_from_the_file… | Wrong count: sizes from the file, `Repaired("pageSizes")` |
| `pageOrder[]` pdf entries | `E/elements/pdf/index.ts:259` | page order | pdf.rs `page_order`, `Plan::arrange` | `pdf pages` | fixtures 11 12 18 22; pdf.rs a_broken_order_is_reset_as_tauri_resets_it |   |
| `pageOrder[]` blank `id`, `size` | `E/elements/pdf/document-model.ts:265` | blank page; its id is not kept | pdf.rs `page_order`, `Plan::arrange` | `pdf pages` | fixtures 12 | New page id; anchors are mapped to it |
| `pageOrderCustom` | `E/elements/pdf/index.ts:256` | not kept | pdf.rs `page_order` | `pdf pages` | fixtures 12; same test |   |
| `pageLayout` | `E/elements/pdf/index.ts:265` | horizontal flag | pdf.rs `Plan::arrange` | `pdf layout` | fixtures 11 12 18 22; not the default: 12 |   |
| `pdfText[]` | `E/elements/pdf/index.ts:287` | extracted text by page | pdf.rs `convert`, `Plan::arrange` | `pdf text` | fixtures 11; pdf.rs | More entries than pages: `Lost("text of pages the pdf does not have")` |

## Canvas style (root map `canvasStyle`)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `pattern` | `E/canvas-style.ts:17` | `pattern` | canvas.rs `style` | `canvas style` | fixtures 02 22; repository.rs (dots) | Unknown: `Repaired("pattern")`, withheld as not validated |
| `backgroundColorMode` | `E/canvas-style.ts:18` | `backgroundMode` | canvas.rs `style` | `canvas style` | fixtures 02 | Unknown: noted, but the validator reports a difference |
| `backgroundColor` | `E/canvas-style.ts:19` | `background` | canvas.rs `style` | `canvas style` | fixtures 02 | Text kept as it is |
| `patternColorMode` | `E/canvas-style.ts:20` | `patternMode` | canvas.rs `style` | `canvas style` | fixtures 02 |   |
| `patternColor` | `E/canvas-style.ts:21` | `patternColor` | canvas.rs `style` | `canvas style` | fixtures 02 |   |
| `image.src` | `E/canvas-style.ts:10` | tile `blob` | canvas.rs `tile` | `tile image` | fixtures 02 | Null or invalid: an empty tile that hides the device's own, `Repaired("image")` when not null |
| `image.width`, `image.height` | `E/canvas-style.ts:12` | tile `world_size` | canvas.rs `tile` | `tile size` | fixtures 02 | Above 0 up to 256; the limit has no test |

## Page nodes (`packages/editor/src/page-frame/pm/schema.ts`)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `paragraph` | `E/page-frame/pm/schema.ts:32` | `Kind::Para` | page/emit.rs `textblock` | `node kind` | fixtures 07 08 09 10 18 19 21 22 23 |   |
| `lineSpacing` on a text block | `E/page-frame/pm/schema.ts:17` | node `LineSpacing` | page/emit.rs `spacing` | `node spacing` | fixtures 07; page.rs odd_values… | Unknown: `Repaired("lineSpacing")` |
| `heading.level` | `E/page-frame/pm/schema.ts:50` | `Heading(level)` | page/emit.rs `textblock` | `node level` | fixtures 07 08 09 10 19 22 |   |
| `bulletListItem.indent` | `E/page-frame/pm/schema.ts:68` | `Bullet.level` | page/emit.rs `level` | `node level` | fixtures 07 08 10 19 | Not 0 to 4: 0, noted, withheld as not validated |
| `orderedListItem.order` | `E/page-frame/pm/schema.ts:106` | start of the run | page/emit.rs `number` | `list number` | fixtures 07 08; page.rs odd_values… | Approved: `ListNumbers` |
| `orderedListItem.indent` | `E/page-frame/pm/schema.ts:106` | `Ordered.level` | page/emit.rs `level` | `node level` | fixtures 07 08 |   |
| `checkListItem.checked` | `E/page-frame/pm/schema.ts:153` | `Task.checked` | page/emit.rs `textblock` | `node checked` | fixtures 07 08 22 |   |
| `checkListItem.indent` | `E/page-frame/pm/schema.ts:154` | `Task.level` | page/emit.rs `level` | `node level` | fixtures 07 08 22 (only 0) | No value above 0 in any test |
| `blockquote.calloutType` | `E/page-frame/pm/schema.ts:214` | `Quote.callout` | page/emit.rs `textblock` | `node callout` | fixtures 07 08; from source text: 19 |   |
| `codeBlock.language` | `E/page-frame/pm/schema.ts:263` | `Code.lang`, or `Mermaid` | page/emit.rs `textblock` | `node language`, `node kind` | fixtures 07 08 10 16 22 |   |
| `codeBlock.blockId` | `E/page-frame/pm/schema.ts:265` | node id; kind id in a cell | page/emit.rs `textblock`, `block` | `code block id` | fixtures 07 16 22; page.rs a_repeated_code_block_id_is_replaced | Repeated: new id, `Repaired("blockId")`. Not a UUID: hashed like element ids. In a cell: `CellCodeLink` (approved) |
| `mathBlock` text | `E/page-frame/pm/schema.ts:292` | `Kind::Math` | page/emit.rs `textblock` | `node text` | fixtures 07 08 10 19 |   |
| `horizontalRule`, `pageBreak` | `E/page-frame/pm/schema.ts:316` | `Rule`, `Break` | page/emit.rs `block` | `node kind` | fixtures 07 |   |
| `figure.src` data URL | `E/page-frame/pm/schema.ts:330` | `blob:<digest>` and media | page/emit.rs `figure_source` | `figure source`, `media bytes` | fixtures 07 10; 19 (from Markdown source) | Another image type: `Undecided("image format")` |
| `figure.src` http, library path, other | `E/page-frame/pm/schema.ts:330` | text; `/x` becomes `x` (M8) | page/emit.rs `figure_source` | `figure source` | fixtures 07 (both); page.rs a_library_picture_is_named_from_the_top_of_the_library, approved_changes_in_a_cell_are_counted | `NotShown("web figure")`, `NotShown("library figure")`; other text `Undecided("figure source")`, kept |
| `figure.alt` | `E/page-frame/pm/schema.ts:331` | `alt` | page/emit.rs `figure` | `figure alt` | fixtures 07 | Approved: null and empty are equal |
| `figure.width` | `E/page-frame/pm/schema.ts:333` | `width` | page/emit.rs `figure` | `figure size` | fixtures 07 10 | Kept from 0.15 up to 1 |
| `figure.aspect` | `E/page-frame/pm/schema.ts:335` | `aspect` | page/emit.rs `figure` | `figure size` | fixtures 07 |   |
| figure caption | `E/page-frame/pm/schema.ts:325` | `caption` | page/emit.rs `figure`, `content` | `caption text`, `caption marks` | fixtures 07 10; page.rs the_tauri_page_keeps_its_content |   |
| `text` | `E/page-frame/pm/schema.ts:615` | node text | page/emit.rs `run` | `node text` | fixtures every fixture with a page | U+0001 becomes a space, without a note. CR becomes a space |
| `hardBreak` | `E/page-frame/pm/schema.ts:244` | `HardBreak` | page/emit.rs `content`, `run` | `node text` | fixtures 07 08 10 |   |
| `mathInline` text | `E/page-frame/pm/schema.ts:304` | formula object | page/emit.rs `content` | `node text` | fixtures 07 08 09 10 22 |   |
| `mention.id`, `label` | `E/page-frame/pm/schema.ts:418` | `Mention` | page/emit.rs `content` | `node text` | fixtures 07 |   |
| `noteLink.title` | `E/page-frame/pm/schema.ts:379` | `NoteLink.title` | page/emit.rs `content` | `node text` | fixtures 07 09 10 |   |
| `noteLink.noteId`, `pageFrameId` | `E/page-frame/pm/schema.ts:380` | `NoteLink` | page/emit.rs `content` | `node text` | fixtures 07 | Kept as text; a frame id that is not a UUID is not mapped to its new id |

## Marks (`packages/editor/src/page-frame/pm/schema.ts`)

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `bold` | `E/page-frame/pm/schema.ts:441` | `bold` | page/emit.rs `marks` | `node marks` | fixtures 07 08 09 19 22 | Checked as `node marks`, `cell marks` and `caption marks`. Same for the rows below |
| `italic` | `E/page-frame/pm/schema.ts:456` | `italic` | page/emit.rs `marks` | `node marks` | fixtures 07 09 |   |
| `underline` | `E/page-frame/pm/schema.ts:463` | `underline` | page/emit.rs `marks` | `node marks` | fixtures 07 |   |
| `strikethrough` | `E/page-frame/pm/schema.ts:470` | `strike` | page/emit.rs `marks` | `node marks` | fixtures 07 |   |
| `code` | `E/page-frame/pm/schema.ts:481` | `code` | page/emit.rs `marks` | `node marks` | fixtures 07; page.rs marks_are_converted | Keeps the marks beside it (M7) |
| `fontFamily.family` | `E/page-frame/pm/schema.ts:490` | `family` | page/emit.rs `marks` | `node marks` | fixtures 07 |   |
| `fontSize.size` | `E/page-frame/pm/schema.ts:508` | `size`, whole | page/emit.rs `marks` | `node marks` | fixtures 07; page.rs marks_are_converted | Approved: `FontSize` |
| `textColor.color` | `E/page-frame/pm/schema.ts:532` | palette index | page/emit.rs `marks` | `node marks` | fixtures 07; page.rs marks_are_converted | `#191c1e` is the theme ink. Past 119 colours it is noted `NearestColor`, but the validator rejects it: **wrong verdict** |
| `link.href` | `E/page-frame/pm/schema.ts:554` | `link` | page/emit.rs `marks` | `node marks` | fixtures 07 | `myelin-pdf:` links kept as they are; nothing in Rust opens them |
| `link.title` | `E/page-frame/pm/schema.ts:554` | `title` | page/emit.rs `marks` | `node marks` | fixtures 07 |   |
| `noteLink` mark (formats 1 and 2) | `src/lib/sync/page-frame-migration/schema-v2.ts:422` | `NoteLink` ids | page/normalize.rs `inline_node` | not checked on its own | fixtures 19; normalize/tests.rs | Compared only with the converter's own upgrade |
| any other mark | `E/page-frame/pm/schema.ts:617` | none | page/read.rs | `page content` | page.rs what_the_editor_would_delete_is_deleted_and_reported | Approved: `EditorDeletes` (M6) |

## Tables

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| rows and cells | `E/page-frame/pm/schema.ts:582` | `Table` rows and columns | page/emit.rs `table`, page/tables.rs `fix`, `place` | `table size`, `cell text` | fixtures 08 09 10 22; page.rs tables_are_repaired_like_the_editor_repairs_them | Uneven tables repaired like prosemirror-tables, `Repaired("table shape")`. Over 200,000 places: `Lost("table too large")` |
| `table_header`, `table_cell` | `E/page-frame/pm/schema.ts:582` | `head` rows, per cell `header` | page/emit.rs `table` | `cell header` | fixtures 08 22 |   |
| `colRatios` | `E/page-frame/pm/schema.ts:592` | `ratios` | page/emit.rs `ratios` | `table ratios` | fixtures 08 | Wrong count or value: dropped, `Repaired("colRatios")` |
| cell `colspan`, `rowspan` | `E/page-frame/pm/schema.ts:582` | cell `span` | page/tables.rs `clean_spans`, `fix`, `place` | `cell span`, `covered cell` | fixtures above 1: 08 10; page.rs hostile_spans_are_bounded |   |
| cell `colwidth` | `E/page-frame/pm/schema.ts:582` | `widths`, whole px | page/tables.rs `colwidth`, page/emit.rs `table` | `table widths` | fixtures 08 (whole numbers); page.rs colliding_spans… | A fraction is rounded without a note; no test has one |
| cell text blocks | `E/page-frame/pm/schema.ts:584` | cell text, `breaks`, `kind` | page/emit.rs `cell` | `cell blocks`, `cell block kind` | fixtures 08 (every kind) 09 10 22 |   |
| marks and inline nodes in a cell | `E/page-frame/pm/schema.ts:584` | cell `runs`, `inline`, `objects` | page/emit.rs `content` | `cell text`, `cell marks` | fixtures 08 (bold, formula, line break) |   |
| `lineSpacing` of a block in a cell | `E/page-frame/pm/schema.ts:17` | cell `spacing` | page/emit.rs `cell` | `cell spacing` | none | Approved: `CellSpacing` when blocks differ; page.rs approved_changes_in_a_cell_are_counted |

## Other roots

| Legacy field and form | Source | Version 1 home | Converted in | Checked by | Fixtures and tests | Notes and approved normalization |
|---|---|---|---|---|---|---|
| `meta.nextIndex` (before 2026-05-07) | `E/ydoc-manager.ts:1` | none | source.rs accepts the root | not checked | none | Dropped without a note: a counter the app has not read since commit 91a296d3 |
