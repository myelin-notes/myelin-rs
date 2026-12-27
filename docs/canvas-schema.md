# Canvas storage contract

This document defines canvas major version 1. [Worked byte layouts](canvas-schema-examples.md) and the golden documents in `crates/core/tests/fixtures/canvas-v1` accompany it.

## Compatibility boundary

Only the new format may enter normal document loading and synchronization. New-format peers must support incremental updates. Reject unmarked snapshots including empty CRDT updates. Create fresh documents explicitly. Legacy interpretation belongs exclusively to a future one-way Tauri converter.

## Snapshot boundary

A complete snapshot is the following byte sequence. The header is fixed at eight bytes.

| Offset | Bytes | Meaning |
|---|---|---|
| 0–5 | 4d 59 45 4c 49 4e | ASCII MYELIN |
| 6 | 01 | Canvas major version 1 |
| 7 | 01 | yrs update-v1 encoding |
| 8 onward | variable | One full state update from the empty state vector, including pending changes |

The empty document is exactly `4d 59 45 4c 49 4e 01 01 00 00`. Missing files, zero bytes and raw `00 00` are distinct from this snapshot. Unsupported header values, truncated updates and trailing bytes are rejected. Ordinary additive fields retain the same major version. Repository metadata versions, the CRDT encoding and element payload codecs have separate meanings.

A snapshot either constructs a document or merges into a replica of the same document. The repository uses snapshots for sync, history and journaled file writes. An absent remote file allows first publication. An existing empty file fails admission. The decoder verifies framing, yrs syntax and root item shapes. Values inside the roots are checked when they are projected, as described under Admission.

## Collaboration

Exchange the major version and encoding bytes during session setup. The transport must authenticate and route the peer to the correct document, check its advertised format and exclude incompatible clients. A format match alone cannot establish document identity. Do not infer the format from arbitrary update bytes.

Within that admitted context peers exchange state vectors and differences, including deletes. An incoming message is exactly one raw update-v1 with no header. Duplicate delivery is supported. Pending changes must survive a checkpoint before their missing dependencies arrive. An independently persisted delta journal would need its own format and document binding before replay.

## Layers and buckets

The layers root is a Y.Map keyed by UUID. Each layer is a Y.Map. The layerOrder root is a Y.Array of 33-byte placement markers in bottom-to-top order. Use the same tag and UUID layout as an element marker, with the layer UUID as target. Only a live layer whose placement token matches its marker participates at that position. Take the first matching marker, ignoring stale and duplicate references. Layers with absent or mismatched tokens follow marked layers in UUID order until a matching marker arrives. This fallback can limit moves involving malformed layers.

Create the layer and its marker in one transaction. To move, remove observed markers for the layer, insert a fresh marker at the destination and replace only its placement token. Competing moves follow the yrs map winner. Deleting a layer removes its observed markers and map entry. A late marker alone cannot restore it. A layer reorder undo must cover both roots. Layer creation and deletion also affect content buckets and can affect destinations. The projected numeric layer order is the zero-based ordinal and is never written to the layer.

The layers map holds metadata only. A layer is live when `layers` holds a map and `buckets` holds a map under its UUID. The writer of a layer creates `strokes`, `placements`, `strokeOffsets`, `strokeColors`, `strokeGeometry`, `strokeWidths`, `strokeCuts`, `inkPlacement` and `blocks` with it.

| Key | Type | When missing |
|---|---|---|
| placement | 16-byte UUID buffer | unresolved layer position |
| visible | boolean | true, also for a value of another type |
| locked | optional boolean | false |

The buckets root is a Y.Map of storage buckets keyed by the UUID of the creating layer. Each bucket holds the following entries.

| Key | Type | When missing |
|---|---|---|
| strokes | Y.Array of geometry and placement buffers | no strokes or markers |
| placements | Y.Map from element UUID to 16-byte winning marker UUID | no active placements |
| strokeOffsets | Y.Map of UUID to 8 bytes | [0, 0] |
| strokeColors | Y.Map of UUID to palette index | original color |
| strokeGeometry | Y.Map of geometry key to a record body | original geometry |
| strokeWidths | Y.Map of UUID to nib width | authored width |
| strokeCuts | Y.Map of operation UUID to atomic interval record | no cuts |
| inkPlacement | Y.Map of ink UUID to its placement buffer | ink stays where its backing is |
| blocks | Y.Map of block maps keyed by ID | no blocks |
| locked:\<stroke UUID\> | optional boolean on the owning bucket | false |

Within each layer, page frames and PDFs form a background band below all foreground blocks and free ink. A page on a higher layer can cover elements in a lower one. Derive the band from kind on every read and kind change. Block maps still have numeric insertion ranks (u32, missing or invalid reads as zero, UUID breaks ties), which provide a fallback for unplaced blocks. Attached ink is stacked as described under Mixed stacking. The `order` in a text page placement only decides how ink that reserves space at one boundary is arranged down the page.

### Local edit locks

Only boolean true sets a lock. Unlocking removes the key. Store a block's `locked` key in its block map. A stroke's sparse lock, free or attached, uses its canonical UUID and stays in its owning bucket when the stroke moves. Ordinary unlocked strokes add no lock fields or records. A lock on a projected fragment or any known alias protects the fragment. Setting or clearing its explicit lock removes observed alias keys.

A layer lock overrides the explicit locks of its projected elements. Page-local ink also inherits its page's lock. Enforce locks against the locally observed state when authoring canvas and text edits, including transforms, erasing, reordering and moves to or from a locked layer. Layer deletion requires clearing the layer lock and the locks protecting its contents. Locks do not change visibility or prevent inspection, copying, export, peer updates or snapshot projection. Concurrent edits by a peer that has not observed a lock still replicate. A locked audio block that has no source yet still accepts one, so that a recording that began before the lock is kept.

### Cross-layer membership

The fourth root, destinations, is a sparse Y.Map keyed by canonical block UUID text. Free-stroke routing uses each permanent bucket’s preinitialized sparse inkPlacement Y.Map keyed by stroke UUID. Omission means the element belongs to its original layer. A cross-layer route in either map is one atomic 48-byte buffer. Bytes 0–15 identify the owning bucket, 16–31 identify the previous visible layer, and 32–47 identify the destination. All three use network-order UUID bytes. Ignore malformed assignments. Only existing content can be placed. A winning assignment alone cannot recreate deleted data.

Blocks and free strokes can move between layers. A move removes observed superseded markers and writes both the assignment and the destination placement marker in the same transaction. Page nodes remain under their page. Attached ink changes layer with its frame, and its record stays in its owner bucket. Resolve the winning assignment by yrs map semantics and apply alias precedence to split pieces. When the winning assignment is a converted free placement, the same fallback rule applies. Its version 1 payload begins with `03 01 flags 00`, followed by the 48-byte route and two little-endian f32 conversion offsets, 60 bytes in total. Flag bit 1 appends a little-endian f32 uniform scale at byte 60, for 64 bytes in total. Every other flag bit and the reserved byte must be zero. Reject non-finite offsets, a length that disagrees with the scale flag, and a scale that is one, nonpositive or nonfinite. An identity scale is always omitted. A stored point g with radius r shows at `scale × g + conversion offset + strokeOffsets value`, with radius `scale × r`. A route of 48 bytes has offset 0 and scale 1. Ordinary routing keeps its 48-byte layout. Projection chooses the first live layer among destination, previous layer and original layer. If none survive, the object is absent. A move or transform that would put a free stroke beyond 2²³ world units is refused as a whole. Ink with a shown coordinate or radius beyond 2²³ is not drawn and stays in the document. On a text page it reserves no space. Indices in a visible layer can change after projection, so resolve references by UUID.

A placement value with an unknown tag, version or flag, any other malformed value, and a route whose owning bucket is not the bucket that holds it all read as absent. The search then continues as if the key were missing: at the next alias, then at the nearest ancestor. Ink for which nothing is found is a free stroke at its array slot.

Deleting layer X removes its visible record, observed layer placements and elements observed in X. This includes imported elements. Drop the whole original bucket when no other visible layer needs it. Otherwise retain that bucket for exported elements, deleting the observed local contents. A move out of X unseen by the deleting peer loses to deletion. An unseen move into X from Y falls back to Y if it survives. For example, after moving a page from X to Y, a peer who has seen that move can delete X and both replicas can still edit the same page in Y. A concurrent move of that page from Y to Z loses if a peer who still sees it in Y deletes Y.

### Anchors and transforms

An anchored block retains its own layer, visibility, stacking and lock through cross-layer movement. A hidden frame still supplies layout to independently visible dependent blocks. Its attached ink follows the page. Locally authored ink attachment, reattachment and release commit in one transaction and preserve the UUID and representable world placement. An owner bucket allocates an inkPlacement map. A pen stroke drawn on a page or PDF appends its record to the strokes array of the frame's owner bucket and writes its placement under the ink UUID. A free stroke keeps its record when attached. Anchor and release write only the winning placement and any paint-order markers. Sparse geometry, palette, offset and lock edits stay in the owner bucket. The conversion offset and any independent sparse offset are applied in the current placement's coordinate space. Each authored page placement writes one atomic value in inkPlacement under the ink UUID. Reanchoring updates that value without replacing the geometry record. A placement alone cannot resurrect deleted geometry. Observed deletion removes the placed ink's membership, while deleting its original owner layer retains the bucket if that ink now belongs elsewhere.

An anchored block's displacement, target and last authored world position live in one atomic `anchorTarget` value, described under Typed block attachments. Its `x` and `y` must still be finite, but do not place it while that value is valid. What hangs in a page shows at the page origin, plus the place of its boundary in the laid out text, plus its displacement. That place depends on the text layout and is not stored, so two readers with different fonts can show it differently. A missing target uses the authored fallback and retains the anchor. Derived reflow never writes the fallback. When locks permit, an observed deletion unlinks surviving dependents at their current world position in the same transaction. Unlinking removes `anchorTarget` and writes the world rectangle. `anchorTarget` is the only stored block anchor, and a `strokes` record with its `inkPlacement` entry the only stored attached ink. A block's `frame`, `pos`, `space_before`, `makes_space`, `fallbackX` and `fallbackY` keys and a page block's `ink` map are unknown fields: ignored and preserved.

Block transforms are sparse and affine: signed independent scaling, then rotation in radians about local zero, then translation. An absent field is the identity. Layout extents stay local and are not transformed. Ink carries no transform register; rotated and scaled ink keeps its linear map in the styled record header, under Pen stroke records.

Block affine fields: `transformTranslation` and `transformScale` are eight-byte buffers of two little-endian finite f32 values, and `transformRotation` is a finite number in radians. A layout point `p` of a block with layout rect origin `o` shows at `o + translation + R(S(p − o))`, with signed scale. An identity value is removed, and a malformed value reads as absent. Shown bounds are computed, never stored. A flag uses only the translation. A block anchored to a transformed page or PDF takes its position from the frame's map, never its rotation. A PDF's scale also sets the block's width and height, as described under Typed block attachments. A page's does not. Rotating a block writes the translation and rotation and leaves `x`, `y`, `w` and `h` alone, so a concurrent move survives. Scaling a selection resizes layout rects, except that a code card or widget stores `transformScale`, and a page or flag only moves.

| Page placement bytes | Value |
|---|---|
| 0–3 | Tag 2, version 1, flags, reserved zero. Flag bit 0 reserves space, bit 1 denotes a previous page, bit 2 denotes a uniform scale after the position, bit 3 is a trailing boundary, bit 4 denotes a shared gap, only together with bit 0, and bit 5 denotes a text spot, only with a node and without bit 3. Other flags are zero. |
| 4–19 | Target page UUID in network byte order. |
| 20–35 | Previous location UUID in network byte order. Flag bit 1 is clear for a previous layer. |
| 36–43 | Two little-endian finite f32 values for local displacement. |
| 44–51 | Two little-endian finite f32 values for the authored world fallback. |
| 52–55 | Little-endian finite nonnegative f32 reserved distance before the ink. |
| 56–59 | Little-endian u32 insertion order. |
| 60–75 | Node UUID, or zero for no node. |
| 76–77 | Little-endian u16 length of the position. |
| 78 onward | Position, or empty. A position is `00`, the client ID and the clock of a marker in `nodeOrder` as unsigned LEB128, then the association: `00` (After) for a leading boundary, `41` (Before) for a trailing one. The client ID is below 2⁵³ and the clock below 2³². Both use the shortest encoding. A position whose association does not match the boundary, that has another first byte, or that comes with a zero node UUID makes the whole placement malformed. |
| After the position | Little-endian f32 uniform scale, present only with flag bit 2. Must be finite, positive and not one. |
| After the scale | Shared gap, present only with flag bit 4: a 16-byte non-nil reservation UUID and a little-endian finite nonnegative f32 height. |
| After the shared gap | Text spot to the end of the value, present only with flag bit 5 and described under Text spots. Any other trailing bytes are rejected. |

Version 1 allows no further fields or flags. Extensions require a new payload version with explicit reader and collaboration rules. The codec verifies the sticky encoding; projection must still verify that it resolves against the intended page nodes.

Ink attached to a PDF page uses a fixed 76-byte value in the same register.

| PDF placement bytes | Value |
|---|---|
| 0–3 | Tag 3, version 1, flags, reserved zero. Flag bit 0 denotes a previous page frame, otherwise the previous location is a layer. Other flags are zero. |
| 4–19 | PDF frame UUID in network byte order. |
| 20–35 | Original or blank page UUID. |
| 36–51 | Previous location UUID. |
| 52–59 | Two little-endian f32 page-point displacements. |
| 60–63 | Little-endian f32 reference scale, finite and positive. |
| 64–71 | Two little-endian f32 world fallback offsets. |
| 72–75 | Little-endian f32 fallback scale, finite and positive. |

A backing point g appears at page origin + page scale × displacement + (page scale ÷ reference scale) × g. Without its target it appears at fallback scale × g + fallback. The free, text and PDF variants compete for one register entry, so exactly one of them wins. The free conversion and PDF variants share their first two bytes and differ in length.

When a winning page target is unavailable, projection uses the authored fallback in the prior live location or owner layer. An unavailable assignment is kept and can be reassigned explicitly. A late target can restore projection without a CRDT write. The content never moves automatically into an unrelated layer.

### Mixed stacking and reordering

The shared strokes array carries implicit stroke positions and explicit references. Every block gets a marker on insertion. Ordinary handwriting adds no ordering bytes. A marker is exactly 33 bytes, tag 0x01 followed by the element UUID and a fresh placement UUID (16 bytes each). This length is disjoint from a packed stroke. The winning placement UUID resides in placements under the element UUID. Publish both in one transaction. Ignore stale, duplicated and dangling references. A missing target cannot be resurrected by a marker. Writers never give a stroke and a block one UUID. If a layer holds both, they share the entry in `placements`, which then places the block, and the stroke stays at its geometry slot. An unplaced stroke appears at its geometry slot. Unplaced blocks follow marked elements within their band.

Read the sequence in yrs order. Skip implicit positions for explicitly placed strokes. Emit each active marker once. Preserve relative order within each band. For example, geometry A, block marker X and geometry B draw A X B. Moving B down one step places a marker before X and leaves B’s geometry at its original slot. The visible order becomes A B X. Concurrent moves of B follow the shared map winner. Alias precedence, described under Free stroke cut records, applies. Raising or lowering crosses one unselected neighbour per selected run inside each band.

Elements without a winning marker follow the marked ones and the layer's own array records. Strokes from other layers come first, in UUID order, then blocks by `order` and UUID, then fallback ink by UUID. Moving a stroke among the unmarked ones writes markers for all of them at the end of the array. Attached ink is placed as described below.

Ink attached to a page or PDF is a record in its owner bucket's strokes array, as a free stroke is; its inkPlacement entry makes it attached. While the placement resolves, the ink shows in the layer that shows its frame and takes part in that layer's order. A winning marker in that layer naming it or one of its aliases (the canonical UUID first, then the aliases in order) places it at the marker. Otherwise, when that layer is the record's owner bucket, it sits at the record's array index, above every earlier array entry and below every later one, the pieces of one record in source order. Ink placed by a marker or slot belongs to the foreground band. Otherwise the ink sits directly above its frame inside the page and PDF band; several such inks of one frame are ordered by owner UUID, array index of the record, then piece order. An unresolved placement follows the fallback rule.

Attaching and releasing keep a stroke's marker and slot, so within one layer they do not change the visual order. Releasing ink that sits directly above its frame first writes markers at the start of the frame layer's strokes array for all such ink in that layer, in their order. Reordering does the same when it moves such ink or lowers anything. Writing a pen stroke on a frame shown in a layer other than the record's owner, attaching a stroke that showed in another layer, and reattaching ink to a frame shown in a different layer also write a marker at the end of that layer's array, so the ink lands on top.

Inserting inside a split source slot writes individual placements for the sibling pieces. Newly cut pieces use the position observed by the cutter. Implicit pieces expand in source order. On explicitly placed pieces the eraser writes independent child markers directly after the observed marker, for attached ink too. A concurrent reorder only moves the selected UUIDs. A cut and move can leave visible pieces on opposite sides of an image. The insertion, cut and property records replicate via normal yrs deltas.

## Identity

Generate UUIDv4 with a random source. Accept non-nil UUIDs in canonical lowercase hyphenated text form, for example `00112233-4455-4677-8899-aabbccddeeff`. The corresponding binary form is `00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee ff`. Client IDs remain internal to yrs. A UUID carries neither creator identity nor z-order. An audio block stores the creating device's id in the optional string `creatorPeerId`, and only that device may record into the empty block. A paste stores the pasting device's id. An absent or empty value belongs to no device.

Layers, blocks including frames, anchored ink and newly inserted table columns use UUID strings. Page nodes are keyed by UUID. In every map keyed by UUID, an entry whose key is nil or not canonical is ignored. Frame, code and node references use the same spelling. Content hashes remain separate from object identity. No legacy parsing occurs at load time.

Free stroke buffers start with 16 UUID bytes followed by a record body, described under "Pen stroke records". Attached ink is such a buffer too. The key of its `inkPlacement` entry is the same UUID. Geometry edits, translation, recoloring, anchoring and release preserve the UUID. Array indices are transient handles. Moving, recoloring and resizing free strokes leave the base array and stacking order unchanged. Separate properties converge independently. Competing assignments to one property use the yrs map winner. A losing geometry assignment cannot create an additional array entry.

Readers use array membership as the authority. New layers create property and cut maps together so concurrent first edits share a target. Palette and offset keys are canonical stroke UUIDs. The initial geometry key is also the UUID. A piece produced by erasure scopes a subsequent geometry replacement to its parent revision as described below. Read replacement geometry first, then apply the offset (two little-endian finite f32 world distances) and palette override (integer 0 through 127, preserving the highlighter bit). Invalid individual overrides fall back to the corresponding base property. An override alone cannot make a stroke visible. When membership arrives after an override the projection reads that override. When several records carry one UUID, as two peers undoing one erasure produce, the first valid record in array order is the stroke and the others are not shown. Edits, cuts and moves act on it, and removing the stroke removes every record with that UUID. A UUID names one stroke and one block in the whole document. When several buckets hold one UUID, only copies that show count: a stroke or piece whose placement leads to a live layer, or a block whose assignment does. Of these, the copy in the bucket with the smallest UUID is the element and the others are not shown. A bucket counts even when its own layer is gone. Each stroke uses only the registers of its own bucket. Strokes and blocks are compared separately. Removing a stroke removes observed overrides. An override that arrives after the removal stays in its map and is ignored. The UUID lookup labels are transient and never appear in the document.

### Free stroke mutations

Geometry overrides are in the original local coordinates. Placement and colour are applied for display. For example, an offset of (+4, −2) has bytes `00 00 80 40 00 00 00 c0`. A concurrent palette edit to 3 changes a highlighter’s packed color to 131. Neither change adjusts the geometry override.

A precise erasure uses circles in world space mapped into the stroke’s local coordinates. The membership array is unchanged. The first surviving run keeps the existing UUID and later runs get fresh UUIDs, recorded in `strokeCuts`. Each new stroke starts with the original offset and color. When no run remains the operation removes the stroke. Each free layer’s cuts commit in one transaction. Competing cuts on the same source revision erase the union of their intervals. Ink attached to a page or PDF uses the same cut intervals and fragment identities. An explicit placement wins for its own UUID. Otherwise a fragment follows the nearest ancestor with an authored placement. An erased ancestor may still provide placement for surviving descendants. When several cuts name different parents for one piece, the smallest UUID wins. The same entries can give one piece different defaults. The entry with the smallest operation UUID supplies all of `offset`, `color` and `width`. A parent that no cut record creates any more, because its cut was undone, is skipped and the search continues at the source stroke. This holds for layer routes and for page and PDF placements alike.

A writer that gives pieces a new placement (a layer move, a page or PDF attachment, a reattachment or a release) also writes, in the same transaction, the current placement of every other shown piece that would follow them and is not itself being placed by the same operation. An operation that places several pieces one at a time places each piece before the pieces it was cut from, so that none is written for another. A piece it refuses is written like any other that stays: the value of the nearest placed ancestor, or else a 48-byte route whose owner, previous layer and destination are all the owner layer. A locked piece is written too, since it does not move, and undo does not treat that write as a change to it. Pieces cut concurrently, unseen by the mover, still follow their parent. Ink that was never cut gets no such write.

### Free stroke cut records

The membership array retains the original stroke. Its visible pieces replace that one slot in drawing order. An edit creates an independent entry in `strokeCuts`. An entry is one atomic map, not a Y.Map. `source`, `gaps` and `starts` are required, and the entry is ignored if one is missing or malformed. `parent`, `offset`, `color` and `width` are optional. A malformed `parent` also voids the entry. A malformed `offset`, `color` or `width` reads as absent.

| Key | Encoding |
|---|---|
| source | Canonical source UUID, slash, lowercase SHA-256 hex of the packed local geometry without UUID or placement |
| gaps | Non-empty buffer of half-open sample ranges, each two little-endian u64 values for start and a greater exclusive end |
| starts | Buffer of new right-hand boundaries, each a little-endian u64 sample ordinal and 16 non-nil UUID bytes |
| parent | Optional 16-byte UUID of the fragment the cutter observed. Omission uses the revision’s source UUID. |
| offset | Optional buffer of two little-endian f32 values, the offset new pieces start with |
| color | Optional palette index 0 to 127 new pieces start with, otherwise the source's |
| width | Optional nib width above 0 new pieces start with, otherwise the source's |

The first point is ordinal zero. Each connected segment contributes the ceiling of its length divided by two local units, with at least one step. Compute the ceiling from integer distances on the sixteenth-unit grid. A disconnected point contributes one sample. Interpolate position and radius between packed endpoints: within a segment of n steps, step k (from 1) lies at k/n. For packed ink compute `t = k / n` and `a + (b − a) × t` in f32, multiply by 16 and round half away from zero. For wide ink compute both in f64 and convert the result to f32 without rounding to a grid. The last step is the end point itself. A sample takes the palette of its segment's end point. A run also ends at a disconnected point. Only boundaries and original vertices are needed to project surviving geometry. One-point runs duplicate their point. A gap beginning at 22 and ending at 29 removes samples 22 through 28 inclusive.

Group operations by source revision and sort by interval start. Ignore intervals for a different geometry revision. Subtract their union from the source in traversal order. A piece retains its existing UUID until a new boundary begins another piece. If two runs would receive one UUID, or a run's UUID already names another record in the bucket's array or a piece of another record, whether that ink is free or attached, all cuts of that revision are ignored. When the cuts of two records name one piece UUID, the record earlier in the array keeps the piece and only the later record's cuts are ignored. Concurrent equal boundaries select the greatest UUID and the others become its aliases. Strictly overlapping gaps can allocate several IDs for a single survivor. Resolve superseded boundaries in that overlap cluster as aliases of the survivor. Touching gaps alone do not redirect references. For each property use the canonical explicit value first, then the first explicit alias in descending boundary and UUID order. A later edit clears observed alias entries for that property. Replacement geometry is looked up the same way. Cuts recorded under an alias apply to the survivor together with its own. A cut may supply inherited defaults for newly created pieces via optional offset (two little-endian f32 values, default zero) and color (palette number, default source). Explicit edits take precedence. Subsequent geometry replacement on a piece uses `piece UUID/source revision` so that the original geometry used by siblings remains intact. Further cuts on the replacement use the piece UUID and the replacement geometry digest. Each packed sample is two little-endian 32-bit words. Word 0 holds x in bits 0–21, signed, in 1/16 unit, and the radius in bits 22–31, in 1/16 unit. Word 1 holds y in bits 0–21, the palette index in bits 22–28, the highlighter flag in bit 29, the connection flag in bit 30 and zero in bit 31. A packed body has at least two samples and no upper limit. The first point is disconnected whatever its flag says, and bit 31 is ignored when it is set. Geometry revisions hash those bytes without the UUID. A body that begins with `49 4b 53` and holds `80` at byte 7 is a pen record, whatever its length. For any other body, and for the centreline inside a pen record, the length decides the form. A centreline that begins like a pen record is malformed. A body whose length is a multiple of 8 and at least 16 is packed, even when it begins with `49 4b 57 01`. A body of 4 + 16n bytes that begins with those four bytes is wide. Anything else is malformed. Outlier ink uses a separate payload beginning with bytes 49 4b 57 01 in hex. Each following 16-byte record contains little-endian f32 x, y and radius followed by a little-endian u32 with palette bits 0–7 and connection bit 8. The first point is disconnected. A set connection bit on it, or any set bit above bit 8, makes the body malformed. The reader accepts 2 to 1,000,000 records with finite coordinates of magnitude at most 2²³ and a nonnegative radius at most 2²³. Packed payloads keep their original form. Selection occurs before quantization. Wide cuts intersect the swept circle against authored segments and retain intervals using virtual samples spaced at most two local units apart, without materializing intermediate samples. A wide segment's length is the f64 square root of `dx*dx + dy*dy`, never `hypot`, which platforms may round differently.

## Admission and extension rules

The reserved roots are `layers`, `layerOrder`, `buckets` and `destinations`. Root-map items are keyed, layer-order items are unkeyed binary values, and destination items are keyed binary values. Reject foreign roots and incompatible root item shapes before applying the decoded update. When a parent is missing, retain pending changes and check their ancestry again when the parent arrives. Unknown nested additive values survive within recognized roots.

A rejected update changes nothing. If an update fails the root check only because of an item held from an earlier update, discard the held items and check the update again without them. If it passes, apply it. Discarded items were never integrated, so the state vector still requests them at the next exchange. If it still fails, put the held items back and reject the update.

Values inside the roots never cause rejection. A malformed value reads as absent or hides only its own object, its neighbours still draw, and its bytes stay in the document.

Version 1 readers reject any fifth root. Additions go under `layers._metadata` or under keys that are not canonical UUIDs, which version 1 ignores.

## Media and canvas metadata

A typed media reference is one atomic buffer made of the 13 bytes `MYELIN-MEDIA\x01` and 32 digest bytes. The repository exposes digests as canonical lowercase SHA-256 hex. Media dependency inspection visits binary values in decoded updates, including pending items and nested atomic values. Every media value is this buffer, and a string in its place is no reference. Ordinary digest text carries no dependency. Unreadable or invalid snapshots stop collection. Media writes verify existing bytes at the digest before reusing them.

The reserved `layers._metadata.style` branch stores sparse style overrides. A deterministic reserved CRDT origin initializes the same branch on replicas so concurrent first edits merge on separate keys. An absent tile inherits. An explicit null suppresses an inherited tile. An explicit `tile` is an atomic array [media, width, height] with world dimensions, each greater than 0 and at most 256. Renderer tiles repeat in both axes. Document style updates leave unrelated layer projection epochs unchanged. The other keys are strings: `pattern` (`grid`, `dots`, `lines`, `blank` or `image`), `backgroundMode` and `patternMode` (`theme` or `custom`), `background` and `patternColor`. A colour is written as `#rrggbb` in lowercase. A reader accepts six hexadecimal digits of either case, with or without `#`. Any other string is kept, and in `custom` mode draws the theme colour.

The branch is created by one fixed update that every peer applies before its first metadata write. Client 0 inserts, in this order, the map `_metadata` in `layers`, then the maps `style` and `colors` inside it. The order fixes the item clocks, so a later version may append a branch but never reorder these. Client 0 is reserved for this update, and no writer may use it as its own.

### Restored versions

`layers._metadata.restored` is written when a version takes the place of a note. It is a buffer of 20 bytes: a little-endian `u32` count of at least 1, then a random 16-byte UUID. Anything else, or none, reads as never restored. The writer sets the count to one more than the greater of the version's and the replaced copy's. The entry is an ordinary write outside undo, after the fixed update above.

Two copies of a note merge only when their `restored` values are equal and their state vectors share a client, not counting client 0 and clocks of 0. Otherwise one takes the place of the other: the greater count, then the greater UUID in byte order. Without a difference there the copies were made separately, and the remote one stays. Edits to a copy that gives way, and that nobody else has, become a note of their own. A reader that does not know this entry ignores it, and merging would then bring back what the restore removed.

### Custom colours

`layers._metadata.colors` maps a palette index, an integer from 9 to 127 in decimal without sign or leading zeros, to four bytes: red, green, blue and alpha. Any other key is ignored. Indices 0 to 8 are the theme ink and the presets and never have an entry. Strokes, shapes, formulas, text boxes and text marks store only the index.

A new colour first reuses the index of an equal entry. Otherwise it starts at `9 + (h mod 119)`, where h is the 32-bit FNV-1a hash of the four bytes, and takes the next index without a key, wrapping from 127 to 9. When every index is taken it uses the entry with the smallest squared distance over the four bytes, the lowest index on a tie. The entry is written in the transaction that first uses it. Two colours that contend for one index follow the yrs map winner. An entry of the wrong type or length draws as theme ink and its key is never overwritten. A paste looks each colour up again in the destination.

## Element fields

In these tables a number is any of the lib0 number forms (tags 122 to 125) that is finite as an f32, or as an f64 for an audio duration, a text is a Y.Text and media is the 45-byte reference above. An integer is a number without a fraction in any of these forms, and one that f64 cannot hold exactly is invalid. R marks a key without which, or with an invalid value of which, the object is hidden. The value in brackets is read when a key is missing or invalid. A block's `color` is truncated to an integer, a negative value reads as 0, and one above 4294967295 as 4294967295.

| Key on every block | Type |
|---|---|
| `kind` | string R |
| `x`, `y`, `w`, `h` | number R, `w` and `h` at least 0 |
| `order` | integer 0 to 4294967295 (0) |
| `locked` | boolean (false) |
| `anchorTarget`, `transformTranslation`, `transformScale`, `transformRotation` | described under Typed block attachments and Anchors and transforms (absent) |

| Block `kind` | Keys |
|---|---|
| `text` | `text` text R; `size` number above 0 R; `color` number (0); `fontFamily` string; `bold`, `italic` boolean |
| `image` | `blob` media R; `sourceWidth`, `sourceHeight` integer 1 to 4294967295 R; `cropX`, `cropY`, `cropW`, `cropH` numbers inside the source, with width and height above 0, R; `sourceUrl` string or null (null), where "" stays an empty string |
| `flag` | `flagTypeId`, `label` string ("") |
| `latex` | `src` string R; `color` number (0) |
| `page` | `nodes` map R; `nodeOrder` array R; `page_h` number above 0 R; `name` string ("Page Frame", also when blank); `preset` `letter`, `a4` or "" (""); `margin` 0 to 192 (48); `layout` `vertical` or `continuous` (`vertical`); `page_numbers` boolean (false); `lineSpacing` `compact`, `normal`, `relaxed` or `double` (`normal`) |
| `pdf` | `pdfSource` atomic array [media, page records] R, with distinct non-nil page UUIDs and finite sizes above 0; `pdfFileName`, `pdfLayout` string; `pdfPageText` map from page UUID to string (no text); `pdfOrder` map (the source order) |
| `shape` | `shape` `line`, `rect`, `ellipse`, `triangle` or `quad` R; `pts` buffer of little-endian f32 pairs, fractions of the rectangle, of 16, 0, 0, 24 or 32 bytes respectively R, where a missing key is 0 bytes; `size` number above 0 R; `color` number (0); `dashed`, `filled` boolean (false) |
| `audio` | `audio_source` atomic array [media, non-empty codec, non-empty MIME type, file name, duration at least 0], otherwise read as absent; `audioCaptions` map from `digest/UUID` to a map of `start` at least 0, `end` at least `start` and `text` text (no captions); `creatorPeerId`, `transcribingPeerId` string |
| `code_output` | `saved` JSON string or ""; `page`, `code` UUID strings, both set or both "", where `code` names a node or a cell block's `id` in the `page` frame; a card whose `saved` is not JSON, or that has no `saved` and a half-set or malformed link, is hidden; with `saved` the link is ignored and the card is pinned; `detached` boolean (false); `auto_size` boolean (true); `provenance` 32 bytes, the source frame UUID then node UUID |
| `widget` | `html` string (""); `state` string or null (null); `auto_size` boolean (true) |

`saved` holds `{language, items, dropped, result}`. `language` is `python`, `javascript`, `typescript`, `ruby`, `bash`, `go`, `rust`, `c` or `cpp`. An item is `{kind: "line", stream: "stdout" | "stderr", text}` or `{kind: "display", data, metadata}`, two objects, `data` keyed by MIME type. `dropped` counts items removed from the front. `result` is null or `{exitCode, durationMs, error, cancelled}`, where `exitCode` and `error` may be null. Other valid JSON, including an unknown language, shows as an empty pinned card and is kept.

A widget is a page of HTML that a runtime may show in a sandbox, with one value the page has saved. `html` is kept to the byte. `state` is JSON text, or null when nothing was saved, so the text `null` is a saved value. A reader hands both over as stored, without parsing or running either, and shows any string, also "" or text that is not JSON. Writers accept at most 256 KiB of `html` and 64 KiB of `state`, counted in UTF-8, and only `state` that parses as JSON. A longer or malformed value from elsewhere is still read, copied and kept, and does not stop edits to other fields. `html`, `state`, `auto_size` and the rectangle are separate keys. An edit writes only those that change, edits to different keys merge, and one of two concurrent values of one key wins whole. New `html` keeps the `state`. `w` and `h` include the card's 16-high strip. While `auto_size` is true a runtime may show the card at the height of its content, which is not stored. Resizing by hand writes the rectangle and false. The size, theme and permissions a runtime gives the page are not in the document.

A block's kind can change in place. The change creates, where missing, what a new block of that kind holds: a page's `nodes` and `nodeOrder`, a PDF's `pdfOrder` and extracted-text map, and an audio block's `creatorPeerId` and `audioCaptions`. A page changed back shows its earlier nodes. A kind that cannot hold the block's anchor sets `anchorTarget` to null, which reads as absent, and keeps the rectangle it showed. Writers refuse what a reader hides, such as a page height, size or PDF dimension that is not above 0, a non-finite shape point or a malformed media reference. A blank page name is written as the default name and a page margin outside 0 to 192 as 48, which is what a reader shows for them.

Image blocks retain a typed original blob, pixel dimensions, a fractional source-pixel crop and optional source URL. A crop changes sampled texture coordinates. It leaves the source asset intact. Flags store a repository type ID and a label. The repository's first valid type supplies a fallback when no matching definition exists.

Standalone text stores shared text and exposes byte-range edits and independent marks. Page shared text retains its inline embed positions and preserves JSON-compatible future payloads. Hard breaks, mentions and note links have typed forms. Frame and node line-spacing fields resolve through inheritance. Code-output provenance stores the source frame and node UUIDs independently of the output state. Saved output may contain opaque valid JSON.

### Text marks

Marks are format attributes on shared text, the same in page nodes, figure captions, table cells and text boxes.

- `bold`, `italic`, `strike`, `underline` and `code` are booleans. `bold: false` and `italic: false` switch off the value a text box sets.
- `link` is a non-empty string, or a map `{href, title}` when there is a title.
- `color` is a palette index, an integer from 0 to 255. A custom index is declared in `colors` in the transaction that first uses it. An index without an entry draws as theme ink.
- `fontSize` is an integer from 1 to 65535, in points on a page and pixels in a text box.
- `fontFamily` is a non-empty string.

`code: true` may stand beside other marks, and a reader keeps them all. An editor that adds `code` clears the others, and it does not add others to code. A value of the wrong type is ignored without hiding the run or its neighbours.

A text block may hold `fontFamily`, `bold: true` and `italic: true` beside `size` and `color`. Absent means the default family, regular and upright. Changing a whole box sets the box field and removes that attribute from its runs.

### Figures

A figure record may hold `width`, a fraction of the column in [0.15, 1), where absent means full width. `aspect` is a positive ratio of width to height, written once when the picture first loads and outside undo, so layout can reserve its space. `caption` is shared text with marks and inline objects, absent when empty. An invalid `width` or `aspect` is ignored. Concurrent edits to an existing caption can combine. When two peers create the first caption concurrently, one caption wins.

A `src` that is neither a media reference nor a URL is a path. One that starts with `/` is a file on the disk of the device. One that starts with `./` or `../` names a library file from the folder that holds the note. Any other names a library file from the top of the library, such as `Pictures/x.png`.

### Page nodes

Every record has `placement` and `kind`. A text kind without its `text` is hidden, as is a node of an unknown kind. Levels are truncated to an integer and clamped.

| Node `kind` | Holds `text` | Other keys |
|---|---|---|
| `p` | yes | |
| `h` | yes | `level` 1 to 6 (1) |
| `quote` | yes | `callout` string |
| `bullet` | yes | `level` 0 to 4 (0) |
| `ordered` | yes | `level` 0 to 4 (0); `start` |
| `task` | yes | `level` 0 to 4 (0); `checked` boolean (false) |
| `code` | yes, plain | `lang` string |
| `math`, `mermaid` | yes, plain | |
| `figure` | no | `src` media or URL string; `alt` string; `width`; `aspect`; `caption` text |
| `rule`, `break` | no | |
| `table` | no | described under PDF, audio and table records |

`callout`, `lang`, `src` and `alt` read as "" when missing or invalid, and an empty `callout` is a plain quote. Any node may hold `style.lineSpacing` (`compact`, `normal`, `relaxed` or `double`). Otherwise the page's `lineSpacing` applies.

Rich text holds these embeds, each with exactly these keys, and any other embed is kept as one opaque character: `{latex: string}`, `{latex: string, n}`, `{type: "hardBreak"}`, `{type: "mention", id, label}` and `{type: "noteLink", title, noteId, pageFrameId}`, whose last two are strings or null.

A formula is never rewritten. Its `n` is a whole number from 1 through 4,294,967,295 that the writer picks at random, and a later source formats that one character with the attribute `latex:<n>`, `<n>` being its own number in decimal and the value the whole source string. The formula's source is that value when it is a string, and otherwise the embed's `latex`. Any other `latex:` attribute, on this embed, another embed or text, is ignored and is not a mark. Writers always store `n`. A formula without one is replaced on its first change by a new embed that has one. A write that rebuilds the text, such as a copy, paste, merge or slice, writes a new embed with the current source and no such attribute. The same holds in the cells of a table.

A page block holds `nodes`, a map from node UUID to a record, and `nodeOrder`, an array of 33-byte placement markers. Both are created with the block, and a block lacking either is not a page. A record holds a 16-byte `placement` token, `kind` and its fields, shared `text` for text kinds, optional style properties with one `style.<name>` entry each, and the table containers for tables. The key is the identity. Order is the first marker per node whose token equals the record's, followed by records with no effective marker in UUID order. A move removes observed markers, inserts a fresh one and replaces the token. Deletion removes the record and its observed markers, and a late marker cannot restore it. A kind change edits the record in place and never removes its shared `text`. Kinds without text ignore it, so typing that happens concurrently survives and shows again if the node returns to a text kind, and a copy leaves it out. Code, math and mermaid keep the same text item: the change only clears marks and replaces each inline object with its plain form, `$latex$` for a formula. Rich text reads a stored `\n` or `\r` as a space. Text of nodes and cells, plain text included, reads a stored U+0001 as a space.

An `ordered` record may hold `start`, an integer from 0 to 4294967295. Absent or invalid means 1, and writers omit 1. It counts only on the first item of a run. When a local edit makes an existing item with an unchanged level the first of its run, the same transaction stores the number it showed. A move leaves the start with the position.

### Page anchors

An anchor is a node UUID, a side and a position in `nodeOrder`. A leading boundary is immediately before the node, or the end of the page when there is no node. A trailing boundary is immediately after it, or the start of the page. With no node the position is empty. The position associates After for a leading boundary and Before for a trailing one.

If the node is shown, its index decides. Otherwise the position decides. If the position is empty or its item has not arrived, a node that is stored but hidden gives the start of the page, and a node that is not stored leaves the anchor unresolved: ink uses its fallback, and blocks use the start of the page. Otherwise, when the item lies in the current `nodeOrder`, the boundary is the number of shown nodes whose effective marker lies before the position. An After position lies just before its item and a Before position just after it. Links to redone items are ignored. Any other position gives the start of the page.

### Text spots

A leading anchor can also hold a spot in the text of its node, so that an element inside a long paragraph, code block or table moves with its line. The spot is an f32 distance, then a position in the text: `00` and the client ID and clock of a character or embed, or `02` and those of the Y.Text itself for the end of that text, then `00` (After). The encoding rules are those of the node position. A distance that is not finite and a position of any other form make the whole anchor malformed.

The texts of a node are its `text`, or for a table those of the cells it shows. A figure, rule or break has none. The spot is just before its item, where a deleted item was, or at the end of the text. Clocks inside a text count UTF-16 code units, as in yrs, and an embed counts one. The spot holds while the node is shown and has that text and the text has that item. Otherwise the element hangs from its node as if it had no spot. Links to redone items are ignored, so all replicas agree. Undo restores deleted text as new items, so the replica that undoes or redoes a step then rewrites the anchors whose item has a restored copy, outside its undo history.

The distance is how far the top of the spot's line was below the top of the node when the element was hung. The displacement of an element that reserves no space counts from the node's top. While its spot holds, add how far the line is below the node's top now, minus the stored distance. Without a spot, or when the node itself is a formula or a diagram, add nothing. In a table cell a formula or diagram has a line like any other text. A writer that does not lay out text can store the distance 0 and a displacement from the line. If such a spot is lost, the element shows higher by the height of the text above that line. Typing, reflow and moves of rows or nodes write no anchor.

An element that reserves space can hold a spot too. Its displacement counts from the top of its gap and the spot adds nothing to it. The gap may open before that line, or before the node in a reader that does not split a node's lines. This editor opens it before the node.

### Shared gap

Elements on one page with the same reservation UUID reserve one gap of the stored height instead of their own heights. It sits at the boundary of the last of them in slot order (ink by insertion order and UUID, then blocks), and all of them hang from its top. The gap stays while any of them remains.

A precise erasure that splits space-reserving text ink into two or more pieces writes one placement per new piece in the cut's transaction, and rewrites the parent's when it had no shared gap. Each copies the parent's observed placement, keeps the shown world position as its fallback and carries the parent's gap. Without one the height is the observed piece's height including radius, times its scale, plus its distance below the gap's top, and the UUID is the first 16 bytes of SHA-256 over the 16 bytes of the parent's UUID followed by its observed placement bytes, so concurrent cuts agree. A trim that leaves one piece writes no placement. Reanchoring an element writes a placement without the gap. Against a concurrent cut the parent's register has one winner, and the other pieces keep their own placements.

A precise erasure of an attached shape removes the block and writes the pieces of its outline as attached ink with the shape's placement, at the shape's place in the layer's order. If the shape reserves space, every piece carries its shared gap. Without one the height is the shape's shown height plus `space_before`, and the UUID is derived as above from the shape's UUID and its observed `anchorTarget` bytes. A shape on a layer other than its frame's becomes free strokes, since attached ink shows in the frame's layer.

## Canvas clipboard

Ink copied with its page or PDF is pasted attached to the new frame with a fresh UUID. It keeps its geometry, scale, space reservation, lock and paint order. Its record is appended to the pasted frame's owner array at its place in the copied order, so ink between two copied elements stays between them. A text page keeps its node UUIDs, so the placement keeps its node and side and takes a new position in the pasted `nodeOrder`, and a text spot takes one at the same offset of the pasted text. A spot that no longer holds is dropped. A deleted node is replaced by the boundary the ink shows at. A PDF placement moves to the fresh UUID of its page. Ink whose placement does not resolve, or copied without its frame, is pasted as a free stroke where it showed. Blocks lose their anchors. External plain text becomes a 200-wide, size 24 text block in palette colour 0, centred on the view as if 80 high, with `\r\n` read as `\n`.

## Page ink fallback

Unresolved winning placements draw from their retained geometry at the authored world offset. Use the previous live layer or the current live layer of the previous page, then the surviving owner layer. Ink whose PDF or PDF page is missing follows the same rule. So does ink with a text placement on a block that is not a page, or a PDF placement on a block that is not a PDF. Follow ordinary layer visibility and stacking. Within that layer, append a derived foreground run in UUID order and test hits in reverse. There are no durable fallback markers or geometry copies. When no eligible layer exists, retain the UUID for explicit reassignment. Remove fallback geometry when the sticky target resolves.

## PDF, audio and table records

A PDF block is stored in `pdfSource` alone. The source is an atomic pair of the original typed media reference and packed original page records. Each 24-byte page record has the 16-byte UUID followed by little-endian f32 width and height in PDF points. Its zero-based position is the source index. The block's stored width divided by the widest source page gives the scale, so removing, adding or rearranging pages never rescales the rest. When the scale is 0 or not finite the PDF shows no pages, and what is attached to it uses its fallback. The optional `pdfLayout` string `horizontal` arranges pages in a row. An absent or unknown value stacks them vertically. Pages sit 40 points apart and are centred across the stacking axis. Editing dimensions keeps IDs. Creating a new block or replacing the media source allocates fresh IDs. The optional import file name is retained. Shared extracted text is keyed by original page UUID, and a replacement source rejects results addressed to old page IDs. Display order uses the sparse `pdfOrder` record. Its four entries are `markers`, an array of placement markers, `active`, a map from page UUID to its 16-byte winning token, `removed`, a map from page UUID to true, and `blanks`, a map from page UUID to its home. Without all four the record is ignored. Original source indices still identify the original raster after reordering. Blanks use stable UUIDs and finite positive dimensions. A blank home stores the first original UUID of its source generation and two little-endian f32 dimensions. A placement marker extends the 33-byte mixed marker by a 16-byte original-page UUID, with zero indicating the tail. Its page shows before the named original, and a marker that names an unknown original is ignored. Observed removals hide a page without reassigning any original index. When removals leave no page, the first original page is shown although its removal record exists. Inserting a page in that state also clears that record in the same transaction. Source replacement changes the first original UUID and excludes earlier order records.

An audio block's recording is `audio_source` alone, and its transcript the records of `audioCaptions`. Audio's atomic original source stores the typed reference, codec name, MIME type, file name and duration in seconds. Imported audio keeps its original bytes under the codec name `encoded`, and each platform decodes them for playback. A duration of zero means the importing device could not decode it. The recording digest prefixes shared caption record keys and each record has a UUID, start and end times and shared text. Project captions only for the current source, sorting by start time and then UUID. Transcription jobs remain session-local.

While a transcription is unfinished, the audio block may hold the optional string `transcribingPeerId`, the id of the device doing it. That device writes it when a recording with transcription or an on-demand run starts, and removes it when the run ends without a transcript. Publishing a transcript removes it in the same transaction. An absent, empty or non-string value is no claim, and a claim on a block with a transcript for its current source means nothing. Another device's claim is active only while that device is in the live session, and an inactive claim stops nobody from transcribing. The claiming device resumes an unfinished transcription it has no running job for. Locks do not stop a claim, its removal or the transcript, since a recording may have begun before the lock was set, and a paste drops the key.

A table node holds `columns`, an array of column UUIDs, `rowOrder`, an array in the layer marker layout, and `rowRecords`, a map from row UUID to a record. Every row is stored this way, including the first. A row's `placement` token selects its effective marker. Moving a row replaces its observed markers and leaves its cells in place. Rows without an effective marker follow the placed rows in UUID order. A repeated column UUID counts once. If one peer removes a column while another moves it, the column survives. Concurrent removals may leave none. A table with no live rows shows one blank header row. Without a `columns` array the table shows one blank header row and no columns. Readers accept any string as a column key. Writers use a UUID.

Table settings are flat keys on the node: `align.<column>` (`left`, `center` or `right`), `col.<column>.<property>`, `style.<name>` and `colRatios`, one atomic map from column UUID to relative width. The values of `col.` and `style.` keys are a finite number, a string or a boolean. Any other value is ignored and kept. Version 1 draws only `style.lineSpacing`. `colRatios` applies only with exactly one finite positive entry per column. Otherwise columns take the stored widths of the first row, where it has any: a column with a width is that many page units wide, columns without one share the rest of the text width, and a table whose columns all have one is as wide as their sum. Widths that do not fit the text width shrink in proportion, leaving each column without one up to 6% of it. With neither, columns are even.

In a row record, `<column>` is the cell's shared text, created on first use when missing. A writer creates it outside undo, as one update holding a single text item at clock 0 with no neighbours, whose client ID comes from the SHA-256 digest over `myelin-cell`, the record map's item ID (client as u64 and clock as u32, little-endian) and the column key: its first 8 bytes read as a little-endian u64 and shifted right by 11, or 1 when that is zero. Peers creating it concurrently therefore create the same item. If that item already exists and was deleted, the writer inserts an ordinary text. A plain `\n` is a line break inside a code, math or mermaid block. A later block starts at an embed `{block: kind, n}`, which reads as `\n`. `block` is the block's kind map when the embed was written, and `n` is a whole number from 1 through 4,294,967,295 that the writer picks at random. A missing or invalid `n` reads as 0. The embed is never rewritten. A later change of kind, level, checkbox, language or `id` formats that one character with the attribute `block:<n>`, `<n>` being its own number in decimal, whose value is the whole new kind map, `{kind: "p"}` included. The block's kind is that value when it is a map with a string `kind`, and otherwise the embed's `block`. A kind that is not a map, or whose `kind` is unknown, reads as a paragraph. Any other `block:` attribute, on this embed, another embed or text, is ignored and is not a mark. A write that rebuilds the text from its blocks, such as a copy, paste, merge or slice, writes new embeds with the current kind and no such attribute. Inline objects are embeds as in node text. Cell fields are flat entries written only when they differ from a plain cell: `<column>:h` (boolean header override), `<column>:ls` (line spacing string), `<column>:k` (kind of the first block, an atomic map of `kind` and that kind's keys, absent for a paragraph), `<column>:w` (width in px, an integer from 1 through 4,294,967,295), and `<column>:cols` and `<column>:rows` (atomic arrays of the UUID strings of the other columns and rows a merged cell covers). A merged cell has one width per column it covers, each under that column's key in the record that holds its content; widths under its other rows are ignored. `:head` with the value true marks a header row. A malformed field is ignored without affecting its neighbours.

A cell block of kind `code` may also hold `id`, a canonical UUID string, in its kind map: in `<column>:k` for the first block, and in the current kind map of a later one. It is written when the block first runs and not otherwise. It stays while the block remains `code`, through a language change, and goes when the block takes another kind. Any other value, and `id` on another kind, reads as absent and affects nothing else. A page's code node has no `id`; its key is its identity. A pasted or copied cell block keeps its `id`, so one may repeat in a frame. The first in document order wins, counting nodes in order and, within a table, cells by row then column and blocks from the start. A block pasted from a cell onto the page becomes a node with a fresh UUID.

A merged cell is projected and never repaired by a write. It covers the hull of its own row and column and its listed members that survive. It never covers a position that holds other text or that an earlier merged cell claimed. Merged cells are taken in order of position, row UUID and column UUID. Removing its first row or column leaves the content where it was stored and shows it in the surviving area. A removed row that stores such content keeps its record, marked `:gone`, where any value counts, and without a marker. Rows and columns inserted strictly inside a merged cell become part of it. A row or column inside a merged span cannot be moved. Only pasting creates or splits merged cells.

## Canvas undo

The editing session tracks local authored edits through one yrs manager across all four roots. Undo and redo reproject changes through the existing root observers. Nothing about undo is stored in the document.

These writes stay outside undo:

- peer updates and derived layout heights
- canvas style
- generated transcripts and transcription claims
- the state a running widget saves, which also ignores element and layer locks; a user or tool that edits `html` or `state` makes an ordinary edit
- custom colour entries, which also survive the undo of the edit that wrote them, because a peer may use the same index
- the shape a figure takes from its picture on first load
- bulk flag edits made from the repository, which also ignore element locks

Before a step is replayed, the current locks of everything it touches are checked, including a lock on the layer that owns the backing of ink shown elsewhere. A blocked step stays available for retry. A lock that the step itself created does not block it.

## Typed block attachments

`anchorTarget` is one atomic buffer. Integers and floats are little-endian and floats are finite. A page cannot be anchored, and a PDF cannot be anchored to a PDF.

| Text target bytes | Value |
|---|---|
| 0–2 | Kind 1, version 1, flags. Bit 0 reserves space, bit 1 marks a trailing boundary, bit 2, only with bit 0, denotes a shared gap, and bit 3, only with a node and without bit 1, denotes a text spot. Other bits are zero. |
| 3–18 | Frame UUID |
| 19–34 | Four f32: displacement x and y from the text, world fallback x and y |
| 35–38 | f32 reserved gap, at least 0 |
| 39–54 | Node UUID, or zero |
| 55–56 | u16 length of the position |
| 57 onward | Position, encoded and checked as in the ink placement, then the 20-byte shared gap of the ink placement with flag bit 2, then the text spot with flag bit 3 |

| PDF target bytes, 62 or 66 | Value |
|---|---|
| 0–1 | Kind 2, version 1. There is no flags byte. |
| 2–17 | Frame UUID |
| 18–33 | Original or blank page UUID |
| 34–41 | Two f32 page-point coordinates |
| 42–45 | f32 reference scale, above 0, of both axes, or of x in the longer form |
| 46–61 | Four f32: authored world x, y, width and height, the last two at least 0 |
| 62–65 | f32 reference scale of y, above 0 and different from that of x. Absent when they are equal. |

A PDF's shown scale on an axis is its page scale times the absolute value of its `transformScale` on that axis. The reference scale is the shown scale when the rectangle was authored. The page-point coordinates, at the page scale, give a point that the PDF's transform carries to the block's `x` and `y`. Its width is the authored width times the shown scale of x over the reference scale of x, and its height likewise with y. These sizes belong to the block's own box: its own `transformScale`, sign and rotation stay apart and apply afterwards. When a shown scale is zero or not finite, the authored world rectangle applies. A PDF target whose frame is missing or not a PDF, or whose page is missing, uses the authored world rectangle. A text target whose frame is missing or not a page uses the world fallback for x and y. Resolve blocks in this order: pages, then blocks that hang in pages, PDFs included, then blocks that hang on PDFs.

When a PDF page is missing, an explicit edit turns the world movement delta back by the PDF's rotation, reverses it on each axis the PDF mirrors, divides it by the stored reference scale of that axis, adds it to the page-point origin and updates the authored fallback rectangle in one record. Restoring the page uses the updated origin and dimensions at the current PDF scale.

## Pen stroke records

A record body follows the 16 UUID bytes in the strokes array, and is also what a strokeGeometry override holds. It is either bare geometry (packed or wide, radii literal, no width) or a styled pen record. All integers and floats are little-endian.

| offset | bytes | field |
|---|---|---|
| 0 | 3 | `49 4B 53` ("IKS") |
| 3 | 1 | codec version, 1 |
| 4 | 1 | pipeline version, 1 |
| 5 | 1 | flags: bit 0 pressure, bit 1 dashed, bit 2 scale present, bit 3 map present. Bits 2 and 3 are never both set. Other bits are zero |
| 6 | 1 | zero |
| 7 | 1 | `80`. No packed geometry has this bit, which keeps the two forms apart |
| 8 | 4 | f32 authored width, greater than 0 and at most 10,000 |
| 12 | 4 | f32 streamline length in screen px, at least 0 |
| 16 | 4 | f32 zoom at the first sample, greater than 0 |
| 20 | 4 | f32 scale, only with flag bit 2, greater than 0 and at most 10,000. Absent means 1 |
| 20 | 16 | four finite f32, only with flag bit 3: the column-major 2x2 linear map from authored to current geometry, the first two being the image of the x axis |
| next | varint | centreline byte length |
| next | length | solid centreline as packed or wide geometry, radii at a reference width of 40 |
| next | varint | sample count, at most 1,000,000 |
| next | 3 varints each | zigzag deltas of x, y and pressure from the previous sample, the first from zero |

Varints are unsigned LEB128 of at most five bytes. Unlike in a position, an encoding longer than needed is accepted. Zigzag maps a signed delta d to `(d << 1) ^ (d >> 63)`. Positions are in 1/64 local unit with magnitude at most 2²⁹ steps. Pressure is 0 through 1023 for 0 to 1, and is the pressure received even when the pen ignored it. Samples are the accepted input events after ruler projection and before streamline, in the centreline's coordinate space. Predicted events are not stored.

With a map, `scale` is not stored: it is sqrt(|det|) of the map, computed in f64 and clamped to 2⁻¹²⁶ (the smallest normal f32) through 10,000, and drives radii, dashes and thickness as a stored scale would. A one direction stretch therefore grows the nib evenly instead of deforming it. A writer whose map is a positive uniform scale without rotation or shear (within 1e-5) writes the scale form, or nothing at 1, so untransformed and uniformly resized ink keeps those bytes. Samples are in current space; replaying them means unmapping by the inverse, running the pipeline at `zoom × scale`, and mapping the centreline. A singular map draws but cannot be replayed.

Rotating, stretching or mirroring ink maps the centreline and writes a strokeGeometry override without samples, as a resize does; readers recover the samples from the backing with the relative map of the two headers. Each such write rounds positions to 1/16, and an override more than 1 unit from the mapped backing is taken to be different geometry. Bare records keep no map: only their points and radii change. Attaching ink to a transformed page or PDF maps it into the frame's layout space the same way, and detaching maps it out. Removing a page of a transformed PDF also rewrites each of its inks' fallback, and their override, so that they stay where they show.

The effective radius of a centreline point is `stored radius × scale × width / 40`, where width is the strokeWidths register or the authored width. Packed radii are rounded to 1/16 before any conversion or page scale applies: with r in sixteenths, `floor(r × factor + 0.5)` in f32. A result above 1023/16 turns the drawn geometry wide. Dashes are cut at projection from the effective solid centreline with the on and off lengths of the effective width times scale, restarting at every disconnected point. A dash has the palette of the first point of its run. With effective width w, on is w + 8 and off is 3.5w + 6. When 2 × length ÷ (on + off) plus the point count exceeds 1,000,000, the stroke draws solid. Erasing and hit testing use the solid centreline with effective radii. Geometry revisions for cuts hash the centreline bytes alone, so neither the header, the samples nor a register changes which cuts apply.

A record with an unknown codec version, unknown flags, a nonzero byte 6, an out of range header value or an invalid centreline is hidden on its own; neighbours are unaffected. An unknown pipeline version still draws. Replay must check the version before trusting that it reproduces the centreline. Samples are not read when a document is opened, drawn or erased. A damaged sample list (truncated, trailing bytes, a count larger than a third of the remaining bytes, values out of range) leaves the stroke drawn and makes the samples unavailable. The sample count itself is required, and is 0 when there are no samples. A record that ends before it is hidden.

strokeWidths holds a number greater than 0 and at most 10,000 in the record's local units; other values are ignored. It is inherited by cut pieces like the palette override, through the optional `width` entry of a strokeCuts value. The rendered thickness is `width × scale × conversion scale`, and a thickness edit writes `thickness / (scale × conversion scale)`. A uniform resize writes a strokeGeometry override with the positions mapped, the stored radii unchanged, the header scale (or map) multiplied and no samples. Records derived in memory for cut pieces and page sources carry the header without samples.

The header holds no colour. Palette indices, custom ones included, stay in the centreline points and resolve against the document palette.

A paste writes a new record in the destination's world coordinates with the registers folded in: the effective width becomes the header width, any placement scale multiplies the header scale (or map) and divides the zoom, and offsets move the centreline and samples together. An uncut stroke keeps its samples. After a resize or transform, the copy takes them from the immutable backing and applies the same map; a geometry override that is not an affine image of its backing pastes without samples. A cut piece pastes with its centreline and header but no samples.

See [decisions](canvas-schema-decisions.md), [parity](canvas-schema-parity.md) and [verification](canvas-schema-progress.md).
