# Canvas storage decisions

## D1 — Unmarked Rust snapshots

The old reader accepts unrelated Yjs updates. Even an empty update cannot establish origin. Both alternatives require strict normal loading and leave existing files untouched on rejection.

- A requires the new format and drops access to unmarked Rust snapshots in the new build. This removes the cost of maintaining a legacy reader.
- B adds a separate explicit offline Rust importer. This recovers identifiable old Rust work at the cost of decoding old payloads and remapping references into a fresh history.

Selected A. The owner confirmed existing Rust documents are disposable development data. Conversion of Tauri documents will be one-way, with legacy interpretation confined to the future converter. No compatibility reader, alternate writer or legacy delta ingestion. New-format peers must continue to synchronize incrementally. Implemented with D2.

## D2 — Schema identification

Full snapshots and incremental updates currently enter the same decoder. Deltas may lack any root keys.

- A uses a fixed header on each snapshot and update. It enables early rejection and independent delta validation at a small per-message cost. Raw yrs tools need the inner payload.
- B persists a marker in a shared root and binds raw deltas to an admitted session. It retains direct yrs tool support but requires guarding the marker and enforcing session checks across all entry points.

The owner proposed and authorized a split after checking for independent delta consumers. Selected the fixed header from A for snapshots and negotiated raw deltas from B for sessions. Implemented and tested. The fixed header costs eight bytes per snapshot and zero per delta.

Evidence from crates/core/src follows. repository/sync/mod.rs and sync/apply.rs combine complete file contents. repository/storage.rs journals file operations. repository/mod.rs saves and restores complete versions. doc.rs observes raw transactions in a peer test. The editor stress example sends complete snapshots. No standalone incremental receiver was found in the Rust client or mobile code. A misrouted delta or a caller passing its own format instead of the peer advertisement would bypass session assumptions. Per-delta version bytes would not prevent a same-format routing mistake. Document routing and client cutoff remain transport responsibilities.

## D3 — Stable object identity

- A uses 128-bit UUIDs across layers, blocks, nodes and strokes. Existing UUIDs remain usable as primary keys. Packed stroke IDs cost 16 bytes each.
- B uses client and counter IDs for native objects, with original external identifiers preserved where needed. Packed u64 and u32 cost 12 bytes together. Mapping externally targeted IDs adds lookup and duplication rules.

Selected A. The owner approved universal UUIDs. Preserving external references and removing allocator overflow justify four extra bytes per packed stroke compared with a 12-byte client/counter pair. Implemented for layers, blocks, nodes, newly created table columns, free strokes and anchored ink. Same-stroke concurrency requires D5.

## D4 — UUID generation

- A generates random UUIDv4 identifiers and stores stacking separately. This requires explicit order metadata today.
- B uses time-ordered UUIDv7, preserving the earlier local insertion fallback but revealing approximate creation times per object. Imported UUIDs and clock skew would still require separate ordering.

Selected A. The owner approved random UUIDv4. Identity carries no creation timestamp. Block and anchored ink insertion order now persists separately with UUID tie breaks. Cross-type ordering remains open.

## D5 — Concurrent stroke edits

A move and recolor of one stroke by two peers produced two live entries with the same UUID on each peer after merge. Removing and appending an array item creates a new CRDT item each time.

- A retains packed immutable base entries with sparse per-property maps keyed by UUID. This preserves sequential loading and minimizes the cost of untouched strokes. It requires maintaining an index, merging overrides in the projection and handling orphaned overrides across undo.
- B stores one shared map per stroke, keyed by UUID. It simplifies lookup and independent field updates at higher memory and decode cost.
- C uses a flat UUID-to-geometry map with sparse independent properties, inline insertion ranks and a deletion marker. It avoids permanent originals after replacement while requiring more memory than A for untouched handwriting.

[Release benchmark and limitations](../bench/canvas/README.md). B has the smallest undo update after deletion because the full deleted record stays resident. Its loaded allocation for 100k short untouched strokes was 155.7 MB versus 58.0 for A and 94.4 for C. The recommended finalists are A and C. A favors write-once handwriting. C favors repeated geometry replacement once undo-retained data is reclaimed. Changing the membership authority later would require rewriting every stroke and changing how peers resolve deletion.

Selected A by owner approval. Handwriting dominates, and the smaller working set and snapshot outweigh retaining originals on geometry replacement. Implemented for ordinary free-stroke editing and verified against concurrent property changes and deletion. Neither prototype settles mixed stacking, orphan retention or the final binary codec.

## D6 — Stacking after stroke edits

A preserves relative order for moves, recolors and resizes, matching Tauri and avoiding additional ordering writes. B raises the edited strokes, matching the Rust editor and keeping moved ink on top at the cost of extra ordering conflicts. Owner selected A to preserve stacking. Implemented for move, resize and palette changes in core, selection and rendering.

## D7 — Partial erasure

A retains the first UUID and inserts independent fragments beside it, as Tauri does in packages/editor/src/tools/eraser-tool.ts. B stores disconnected runs in a single geometry override. A preserves separate selection but needs more conflict handling. B keeps all pieces together and resolves competing edits atomically. Owner selected A for independent pieces. Implemented for sequential free-stroke cuts. Page-relative fragments remain open.

## D8 — Concurrent splits

A chooses one complete split, retaining only the winning revision’s pieces in the projection. A competing cut can disappear. B combines removed source intervals, retaining both cuts at the cost of boundary tracking, reconciliation of references and more complex undo. The same geometry must never produce duplicate overlapping sets. The owner selected B to preserve both erasures on the same source. Implemented for free strokes. Geometry changes start a separate interval space. See D9 for alias resolution.

## D9 — References to overlapping cuts

Two peers can allocate separate UUIDs for the same right-hand survivor. Both options select the boundary beginning the surviving run and break exact ties by UUID. A keeps the other UUIDs as aliases, allowing independent edits and references to survive at the cost of resolving cross-key assignments. B treats superseded pieces as removed, simplifying identity but potentially losing a reference or offline edit. Owner selected A to preserve offline edits. Implemented for free ink including cuts on replacement geometry.

## D10 — Conflicting alias properties

A prioritizes an explicit value on the canonical piece, then aliases by descending source boundary and UUID. B adds logical clocks to compare edits across UUIDs, increasing stored metadata and requiring clock management. Owner selected A for deterministic resolution without additional clocks. Implemented per field. A later write clears observed competitors for that field.

## D11 — Rendering after cuts

A regenerates affected chunks, appends replacement ranges and periodically compacts. B stores separate physical ranges per stroke and coalesces draws, costing about 32 extra bytes per stroke (3.2 MB at 100k). Owner selected A to retain dense storage. Implemented and benchmarked with simulated uploads. See bench/canvas/README.md.

## D12 — Stacking page frames and PDFs

A enforces a background band in each layer, preserving Tauri reorder constraints. B inserts at the back but permits unrestricted subsequent moves, simplifying reorder rules while allowing opaque pages to hide ink. Owner selected A to preserve the familiar protection against covering foreground content. Implemented for block admission, kind changes, hit testing, reload and remote projection. No additional wire field.

## D13 — Mixed foreground placement

A puts block and move references into the stroke sequence and selects the active placement per moved UUID. Untouched strokes pay no extra bytes. Projection must ignore superseded markers. B assigns sortable keys with sparse overrides. It decouples placement from slots at the expense of key handling and at least 0.4 MB per 100k strokes with four-byte initial keys. Owner selected refined A to retain dense handwriting. Implemented a sparse marker index, independent fragment placements, cached paint runs, reverse hit traversal and ordered rendering.

D13 investigation before implementation. Conditional preference for A. The release probes exposed full invalidation for middle insertions in the current reader and no physical gap between siblings sharing a source. A needs a sparse marker index independent of geometry and a way to place individual projected siblings, for example emitting additional placements for the affected siblings when interleaved. B needs a key for each independently positioned piece and a sorted index. Both need ordered draw runs. GPU timing remains unverified. See bench/canvas/README.md.

## D14 — Offline reorder concurrent with a cut

A makes new pieces inherit family position until explicitly separated, requiring inheritance through later moves and deletion. B gives each new piece the placement observed by the eraser. A concurrent move of the source can put those pieces on different sides of an image. Owner selected B to preserve independent identities and avoid persistent family dependencies. Implemented for free ink and tested for both implicit and explicit placements.

## D15 — Layer reordering

A uses a root placement sequence and a winning token per layer. Adds a small per-layer cost and avoids unrelated writes. B retains numeric ranks and renumbers when midpoints cease to be distinct. It is simpler but can overwrite concurrent moves of unrelated layers. Owner selected A. Implemented the layerOrder root with placement tokens to avoid rank exhaustion and rewrites of unrelated layers. Verified two-root undo and remote synchronization.

## D16 — Cross-layer ownership

A separates visible layers and permanent source buckets, assigning destinations only for moved elements. This preserves the compact geometry layout but needs routing across buckets and careful deletion. B uses a global content store with an initial layer UUID per element, simplifying ownership and adding 1.6 MB per 100k strokes before indexing. Owner selected A to keep untouched handwriting compact and preserve shared content identities. Implemented for blocks and free strokes. Page-local ink stays with its page.

## D17 — Deleting a layer during offline moves

A preserves moves the deleting peer never saw, including a recovery layer if no fallback survives. It needs additional retention and recovery rules. B deletes the contents observed by the deleting peer, including elements imported from other buckets. A concurrent outgoing move can lose the moved content. An unseen incoming move falls back to the preceding live layer, then its original live layer.

The owner delegated this choice to the agent and requested the simpler solution. The agent selected B. It reuses actual content deletion and avoids a recovery layer. Implemented and verified for free strokes, split pieces and blocks including pages with concurrent text edits. This delegation applies only to D17.

## D18 — Layer and element locks

Tauri persists an optional drawable lock. Its selection tools permit direct selection and exclude locked elements from sweep and geometry edits. Standalone text and page frames can still enter content editing through the selected-click path. Rust also needs an effective lock for elements on a locked layer.

A enforces lock policy in core user mutations and adapts editor selection and gestures. This protects future callers and requires accounting for compound commands and dependent content. B enforces locks in editor tools and leaves core mutations unrestricted. This reduces core changes and suits trusted automation, but other writers must implement the same rules to avoid bypassing them.

The decision session approved A. Locked layers block canvas and text edits to their contents without changing explicit element locks. A locked element remains available for inspection, copying and explicit unlock. Sweep selection excludes locked elements, and mixed edits operate on unlocked elements. A layer must be unlocked and any locked content unlocked before deletion. Visibility, copying, export, loading, projection and replication remain available. Rust applies its lock to local page and standalone text edits. Tauri's content-editing exceptions were verified in source and were not adopted.

## D19 — Cross-layer projection cost

D16 kept geometry and page text in permanent buckets. Its projection reread and invalidated both large layers for a single relocation. In a document with two 100,000-stroke layers and 96 samples per stroke, simulated staging reached 302,032,296 bytes on each replica for one stroke move.

A reparses only the affected route-connected component. It reduces work for isolated routes and reuses the authoritative reader. A move still scales with the full geometry in that component. B adds entirely in-memory incremental projection for ordinary moves and tail appends and retains component-scoped rereads for updates that require the authoritative reader. It limits ordinary geometry staging at the cost of more cache invariants and runtime indexes.

The decision session approved B. Preserve current wire records, unaffected layer epochs and their GPU buffers. Check local and remote projection against reopen, including concurrent moves, deletion, duplicate delivery and undo. Compare memory overhead, mutation latency, CPU staging and uploaded bytes with the [baseline](../bench/canvas/README.md#cross-layer-projection-after-d17). Component fallback and the initial clean remote tail path are in the working tree. The ordinary move and tail performance gates remain open.

## D20 — Independently layered anchors

A keeps anchored blocks in their own layer and retains their anchor and displacement when moved. A hidden target page supplies layout if visible dependent blocks need it. B binds anchored blocks to the page layer and requires unlinking before independent movement, or a compound move of the page and its dependents. The delegated decision session approved A. Page-local ink follows its page. Direct edits respect locks, while derived relocation remains permitted. Ink attachment, reattachment and release are locally atomic. See D24 for concurrent moves.

## D21 — Drawable transforms

A defines one sparse local-to-world transform across drawable kinds. B stores kind-specific transform semantics alongside layout geometry. Approved A. Scale independently with signed axes, rotate in radians around local zero, then translate. Retain local geometry and layout extents independently. Keep identity implicit and preserve valid authored values even when a kind has no editor transform handles. World bounds and hit tests share the transform. Implementation and performance verification are open. See D25 for ink rendering.

## D22 — Missing target fallback

A persists the last explicitly authored world origin independently of anchor displacement. B uses existing displacement as the deterministic provisional world origin without adding fields. Approved A. Preserve the anchor while the target is unavailable. Capture the authored origin on attach, reattach and explicit reposition, without writes on derived reflow. An observed deletion detaches surviving dependents in place in the same transaction when allowed by locks. Implemented for anchored blocks.

## D23 — Observed retention

A removes observed superseded markers on move and deletes observed records for provably dead content. B coordinates reclamation with a peer checkpoint and undo horizon. Approved A. Retain owner buckets and unseen records that may still be referenced. Blob lifetime is independent. Implemented move-marker cleanup and cleanup after definitive block and routed base-stroke deletion. Fragment-revision orphans, tombstones, unseen candidates and general bucket reclamation still need retention analysis.

## D24 — Concurrent ink ownership

A uses sparse durable ownership arbitration for ink that crosses parents. B projects a deterministic winner from existing candidates without a shared winner record, allowing losing candidates to resurface in some delete histories. Approved A after reproduction of two simultaneously visible copies of one UUID. Explicitly deleting the winning placement must suppress older candidates. Preserve concurrent independent properties where possible. Storage, implementation and measurements remain open.

## D25 — Transformed ink rendering

A tessellates transformed ink to world vertices on the CPU. B keeps packed local geometry and applies the affine on the GPU, using inverse-local hit tests and forward world bounds. Approved B with a hardware performance gate. Transform the footprint including radius, caps and joins. Keep zero scales with finite inspection bounds and omit collapsed fill. Preserve ordinary ink batching, group compatible adjacent transforms and avoid geometry uploads during transform edits and previews. Shader, hit testing, culling and hardware measurements remain open.

## D26 — Permanent ink geometry identity

A uses geometry candidates and a sparse winning placement. B retains one geometry identity and moves only placement. Approved B. Free-born ink retains its packed owner record. Keep geometry and style independently editable. Geometry membership governs deletion, including delete versus concurrent relocation. The uncut case comes first, followed by cuts, sticky anchors and compound operations.

## D27 — Home for page-born ink

A stores page-born geometry in per-page maps inside permanent buckets. B uses a dedicated global ink-home root. Approved A. Retain page-born ink exported before the origin page or layer was observed deleted, and delete observed ink that still belongs to that page. Use indexed ownership during removal and retain buckets whose safety is unresolved.

## D28 — Ink placement register location

A puts sparse registers in their permanent owner buckets. B reserves a namespace in destinations. Approved A. Initialize a shared placement map with each bucket, preserve the four roots and keep untouched free stroke records unchanged. Use a transient index for owner lookup without a document scan. Geometry membership governs deletion and one winning placement governs visibility. The decisions are recorded here ahead of production wiring and validation.

## D29 — One placement authority for ink

A keeps independent route and anchor assignments with defined precedence. B combines all authored ink placements in the ink register and reserves destinations for blocks. Approved B. The first increment moves free-stroke cross-layer assignments under the owning bucket. Page-placement authoring, projection and arbitration remain open. Keep D19 incremental projection and D23 cleanup.

## D30 — Page placement encoding

A uses an atomic field map. B uses an atomic versioned binary payload with explicit tags and little-endian representation. Approved B for potentially high-volume page placements. Preserve the fixed 48-byte free-route payload. Validate UUIDs, flags, finite numeric fields and exact sticky-position encoding. Define extension rules before freezing any golden fixture. The isolated comparison measures binary and map layouts before production wiring.

## D31 — Unresolved page ink targets

A retains the winning page assignment and authored world fallback, resolving automatically when the target returns. B treats an unavailable target as a terminal fallback. Approved A. Use a prior live location or the live owner layer without writing CRDT updates. Delete shared membership when the deleting peer observed the ink in the deleted page. The initial placement payload comparison predates the additional authored fallback position. See D32 for the case with no eligible layer.

## D32 — Ink with no live fallback layer

A retains unresolved ink outside visible layers and exposes core inspection and explicit reassignment. B temporarily projects it into a deterministic unrelated live layer. Approved A. Keep the UUID, geometry, style, placement and authored fallback. Restore its projection automatically when an original target returns. Protect unresolved content from premature cleanup. The editor requires a visible recovery affordance. Building the full recovery UI is outside this storage work.

## D33 — Permanent backing for free-born page ink

A records a sparse sticky reference to an original packed array item. B caches the backing slot and packed reference in memory when a page placement requires it. Approved B. The free, anchored and released projections use the same owner register. Packed backing uses a transient yrs position that is reconstructed on load. Page-born geometry stays in its original page home, including after unlinking.

## D34 — Root admission

A validates the four reserved roots before integration and preserves additive fields within them. B admits foreign roots and projects only recognized data. Approved A. Validation traverses decoded root ancestry, including pending items, without cloning the canvas for each update. Independently versioned payloads still need their own validation.

## D35 — Undo scope

A uses one chronological, session-local manager scoped to all four roots. B keeps isolated undo scopes per feature. Approved A. Preserve text and gesture grouping, exclude peer changes and derived maintenance, and measure retention. Canvas editing uses one four-root manager. Page undo delegates to the same chronological history. D53 governs admission against locks. Gesture coverage and undo retention measurements remain open.

## D36 — Media dependencies

A stores typed atomic digest references and enumerates them from raw updates. B keeps a parallel explicit reference index. Approved A. Include opaque additive fields, pending changes and retained versions. Collection fails closed when inspection fails. Verify content before trusting it at a digest.

## D37 — Standalone rich text

A uses shared text with independent marks and sparse box typography. B replaces a serialized rich-text value as a unit. Approved A. Preserve separate inherited and explicit emphasis. The first implementation covers shared text and byte-range marks.

## D38 — Page inline objects

A uses typed embeds inside shared text. B stores inline objects in a separate sequence with text anchors. Approved A. Preserve valid future payloads, maintain positions across edits and copy, and constrain formatting to compatible ranges.

## D39 — Rich table cells

A uses nested rich text at stable row and column identities. B stores each table or cell as an atomic rich value. Approved A. Keep headers, column widths and spans independent.

## D40 — Output provenance

A retains source IDs independently from the current rendered or saved representation. B stores provenance only on live output. Approved A. Preserve unknown valid saved payloads, and keep execution state session-local.

## D41 — PDF page identities

A assigns stable original and inserted page identities and keeps a sparse order. B uses source indices and an atomic projected page list. Approved A. Retain metadata and extraction, and bind annotations and anchors to stable identities.

## D42 — Audio media

A retains original bytes and records codec, MIME, name, duration and shared transcript segments. B normalizes all stored audio to PCM and replaces transcript arrays wholesale. Approved A. Decode to PCM only for consumers that require it.

## D43 — Image crop

A represents a fractional source-pixel crop separately from canvas transforms. B persists a newly cropped blob on each edit. Approved A. Preserve original media, dimensions and source URL. The stored source URL is inert.

## D44 — Canvas style

A stores sparse per-field canvas overrides. B stores a complete style snapshot. Approved A. Inherited values, explicit values and explicit suppression remain distinct. Tile references are typed media references.

## D45 — Flag definitions

A stores a repository type ID and a label. B duplicates type presentation on each flag. Approved A. Resolve the live definition and fall back deterministically when it is missing.

## D46 — Canvas metadata root

A reserves a non-UUID metadata key in layers. B adds a fifth root. Approved A. Concurrent first edits must share one branch and updates must preserve unrelated projection epochs.

## D47 — Typed anchor targets

A uses a tagged atomic target with distinct units for text and PDF locations and a world fallback. B adds optional target fields to the text anchor record. Approved A. Keep target alternatives atomic under concurrent edits.

## D48 — Page line spacing

A uses frame presets with sparse node overrides. B persists resolved line heights on individual nodes. Approved A. Resolve authored values into layout and preserve inheritance.

## D49 — Permanent stroke codec

A uses compact packed render geometry and permits optional source pressure and style. B stores portable full-precision source samples for every stroke. A is provisional pending fidelity, range, erase, size and speed measurements. Test endian behavior and outliers before freezing the representation.

In turn 01a2997a-d410-71c0-b684-0738cca2061d the owner accepted deterministic pen event streams as fidelity evidence, provided the tests restyle strokes from retained source samples after serialization and reload and compare several nib styles with the original full-precision pipeline. Pressure behavior, pixels and latency on real devices are separate pre-release checks. What source is retained, where it lives and how it follows splits are not decided yet.

## D50 — Stable table row placement

A uses durable row maps and winning placement tokens. B uses durable row maps and the first occurrence of a row ID in the order sequence. Approved A. Reuse the D15 marker shape and compare its token against the row’s current token. Remove observed markers on moves and deletion. Audit equivalent column races and merged-cell behavior separately.

## D51 — Transcripts bound to recorded sources

A stores digest-bound, stable-ID segments with shared text and time-and-ID ordering. B stores whole candidate transcripts with explicit winner selection. Approved A. Reject publication for stale sources, retain manually edited segments, and keep transcription jobs transient. Concurrent first publication, retention and large transcript measurements remain open.

## D52 — Original PDF page UUIDs

A allocates UUIDv4 when authoring original pages and records immutable source indices. B derives original page identities from the block UUID, digest and source index. Approved A. A duplicated PDF allocates new IDs. A replacement source needs explicit remapping of dependent references. The initial source record stores original order implicitly and leaves inserted page ordering and anchor integration open.

## D53 — Locks during undo and redo

A preflights the next history step against current locks and preserves a blocked step for retry. B replays previously authorized writes regardless of subsequent locks. Approved A. Reversal of an authored lock remains possible without clearing a peer’s newer lock. The core exposes a blocked result containing the affected UUID. Verify history admission across nested content, compound gestures and retention. Admission checks both the previous and the future destination of a placement, including PDF frames, and reads locally authored buffers in either yrs content form.

## D54 — Sparse block affine fields

A keeps authored layout extents and independently edits sparse translation, signed scale and rotation fields. B stores an atomic transform and a separate local rect alongside a materialized world AABB. Approved A. Resolve the layout or anchor origin before applying local scale, rotation and translation. Initial storage and forward/inverse mapping are implemented. Editor drawing, selection and hit-test integration remain open.

## D55 — Free ink after anchor conversion

A uses a versioned atomic free-placement variant when a conversion needs displacement. B stores displacement separately and joins it to the winning placement token. Approved A. Ordinary free moves keep the 48-byte route. Conversion displacement is distinct from a display affine. Production release and routing use the extended value when needed. Uncut cross-layer release from packed backing can reuse the cached buffer. Same-layer, split and page-home releases still use bucket projection.

## D56 — Temporary fallback stacking

A appends a derived fallback run above the surviving layer’s authored foreground, in ink UUID order. B restores ink at the previous page or free placement marker where possible. Approved A. Layer precedence, visibility and locking still apply. The same reverse order is used for hit testing. The run disappears automatically when the winning placement resolves and writes no ordering state.

## D57 — Geometry outside packed limits

A keeps existing packed samples in range and uses a versioned full-precision geometry variant for outliers. B translates each stroke to a local origin and stores an independent full-precision radius extension where needed. Approved A. Select before quantization and validate finite values, lengths and arithmetic bounds. Rendering and editing use one authoritative geometry for each stroke. The variant, its GPU path and its partial-erase and undo coverage remain open. Source pressure and restyling remain a separate D49 gate.

## D58 — Permanent backing for split pieces

A keeps each piece’s source interval and gives its UUID an independent placement in the permanent owner register. B materializes a new backing record when anchoring a piece. Approved A. Preserve the existing cut-revision rule, canonical aliases and independent sparse edits. Existing registered page ink also uses source-interval cuts.

## D59 — Fragment placement inheritance

A inherits the nearest authored ancestor placement while a child has no explicit assignment. B copies each observed placement into the cut or child records. Approved A. An explicit child placement takes precedence. Retire the erased interval when a placed piece is deleted and preserve ancestor placement for surviving descendants.

## D60 — Observed parent of nested cuts

A stores the observed parent UUID on a cut only when it differs from the geometry revision’s source. B derives parentage from the current intervals alone. Approved A. Absent parent uses the geometry source, and ancestry is derived with bounded traversal and canonical alias precedence. Benchmark repeated deep fragmentation and review history retention before freezing the format.

## D61 — Rendering full-precision ink

A specializes the shared ink and highlighter shaders for a separate full-precision stream and keeps packed uploads on their existing path. B converts all visible ink to a common full-precision stream. Approved A. It preserves the packed GPU footprint and draw order at the cost of additional batches when the representations alternate.

## D62 — Sparse PDF page order

A leaves untouched originals implicit and writes stable page UUIDs, sparse winning placement tokens and observed removals. B materializes a separate sequence entry for every source page. Approved A. Blank-page records store dimensions, and a replacement source excludes the previous order generation. Missing marker targets fall back through the marker sequence and surviving source order.

## D63 — PDF attachment scale

A stores a stable page UUID, page-point origin and reference scale, with authored world position and dimensions for fallback. B keeps dimensions in world units regardless of PDF scale. Approved A. Position and dimensions follow the PDF scale and original or blank page identity. Projection changes write no attachment records. Explicit attachment edits invert the resolved page transform.

## D64 — Ink attached to PDF pages

A adds a third atomic placement variant in the permanent owner register. B stores a PDF annotation block referencing the ink and coordinates its membership with free routing. Approved A. Preserve the original ink UUID, geometry, cuts and style. The stable PDF frame and page determine the resolved transform. The authored world fallback has its own translation and uniform scale. Resizing or reordering the PDF writes no ink records. The owner register, projection, authoring, release, erasing, locking and editor paths are wired.

Deleting a PDF frame or its layer raised a follow-up choice. A deletes the resolved ink the deleting peer observed, in the same transaction. B keeps that ink and shows it at its authored fallback. Approved A in owner turn 01a29977-1954-77e2-88e7-d7f32f3a37ec. Lock preflight covers the affected ink, and undo restores the frame and its ink together. Unresolved placements and placements the deleting peer never saw are preserved. Removing a single page or replacing the source keeps annotations at their fallback.

## D65 — Preserve ink scale on release

A carries a positive uniform coefficient in the authored conversion record when it differs from one. B stores a new geometry override when ink is released or reanchored. Approved A. Keep immutable backing, geometry revision and cut intervals. Use an identity coefficient when absent. Existing unscaled placements retain their wire representation. Apply or invert the coefficient for the complete displayed footprint, including radius. This is distinct from block display transforms and the current PDF page scale.

The owner approved the wire form in turn 01a29974-ce9a-7210-a87f-eb61fd6d7709. Within version 1, free placement flag bit 1 appends a little-endian f32 after byte 60, and text placement flag bit 2 appends one after the exact length-delimited sticky index. Identity omits the field and keeps its earlier bytes. Readers reject a flag and length mismatch, unknown bits, and an explicit coefficient that is one, nonpositive or nonfinite. Derived nonidentity geometry keeps full-precision samples so that projected radii survive. Both scaled variants need independent golden examples before the freeze.

## D66 — Editing a PDF attachment during fallback

A retains the attachment and applies explicit fallback movement to page-point coordinates at the stored reference scale. B detaches on an explicit fallback edit. Approved A. Write the updated page point and authored world rectangle atomically. When the target returns, resolve both position and size at its current PDF scale. An explicit unlink releases the attachment.

## D67 — Custom colors

A stores a palette in the document that maps an index to a color. B stores an optional RGBA value on each object. The owner approved A.

Strokes, shapes and text keep their existing index, so geometry, memory and the 256-entry GPU table do not change, and a custom color costs one entry per document rather than one per object. The slot comes from a hash of the color, probing forward past occupied slots. Peers that add the same color offline pick the same slot. Two different colors rarely contend for one, and when they do the yrs map winner decides both, which can recolor ink. The palette lives beside the canvas style in the metadata branch. Swatches a user keeps in the toolbar are a repository preference and are separate from the document palette.

Entries are never undone, because removing one could uncolour a peer's ink in the same slot. That is a small patch to the vendored undo manager. Writing the entry again after an undo would need a second transaction and let peers briefly see uncoloured ink. When every slot is taken, a new colour uses the nearest stored one. A malformed entry reads as theme ink and its slot is never overwritten.

## D68 — Shared gap for erased fragments

A stores a reservation UUID and height in the page placement. B derives the group from the common cut source during layout. The owner approved A. Add it as an optional field of the version 1 text placement, since no fixture is frozen. Only fragments of space-reserving ink carry the 20 bytes. Fragments inherit it from the observed parent, and reanchoring a fragment drops it.

## D69 — Ordered list numbers

A stores an optional start number on the first item of a run and derives the rest. B stores a number on every item. The owner approved A. A list that starts at one stores nothing. Irregular numbering in converted documents becomes consecutive.

## D70 — Table headers, spans and multi-block cells

A adds sparse per-cell records to the stable row and column grid. B makes each cell a list of nodes. The owner approved A. Simple tables store nothing new. Removing a row or column inside a span needs a deterministic repair during projection.

## Delegation after D70

The owner delegated further decisions to the orchestrator. Each one compares memory, disk, speed and architectural complexity.

## D71 — PDF with every page removed

Concurrent removals can leave a PDF with no visible page. A shows all originals again. B shows the first original. Selected B. Both store nothing and cost one check during projection. A would make the remaining pages vanish on the next edit because their removal records persist. With B, an edit made in this state also clears the removal record of the page it shows, in the same transaction.

## D72 — Undo under an owner layer lock

Ink displayed in one layer can keep its backing in another. A lets a lock on the owning layer block an undo that restores deleted backing there. B checks only the layer where the ink reappears. Selected A. A needs no code, and the step stays available for retry. B must correlate every item in a history step, which adds time and memory to large undos and risks admitting a locked write.

## D73 — Stable page nodes

Moving a page node deleted it and inserted a copy. A concurrent edit to the node was lost, and two peers moving the same node left two copies with one id. A stores nodes as records keyed by UUID with a separate order array and a winning placement token, as D50 does for table rows. B keeps the array and has the reader hide duplicate ids. Selected A.

A adds roughly 100 bytes per node on disk and in memory, and projection gains one map lookup per node. A page holds tens to hundreds of nodes, so this stays far below its ink and text. Moves shrink from a copy of the whole node to one marker and one token. B is free on disk but still loses edits. The row implementation already supplies the marker format and cleanup rules, so A adds little new architecture. Measure page load and typing before and after.

## D74 — Anchors to page nodes

Undoing a page deletion recreates its node array. Only the undoing replica can follow the old sticky positions, so peers and reloads showed attached ink at its fallback and moved anchored blocks to the first node. A rewrites every affected placement during undo. B turns page deletion into a tombstone. D73 allows a third form that replaces both. An anchor names the node UUID and the side, and keeps a sticky position in the order array for a node that no longer exists.

Selected the third form. It adds 16 bytes per anchored element. Undo writes nothing extra, where A wrote about 220 bytes for each attached stroke, and no deleted content is retained as in B. Resolution becomes a hash lookup in place of a walk through the CRDT sequence. Anchors also follow a node that moves.

## D75 — Invalid pending updates

An invalid item can wait on an honest update that has not arrived. The combined check then rejected the honest update permanently, and the pending state survived in snapshots. A discards the held state when the incoming update is valid without it. B refuses and asks the session to resynchronize from a clean copy. Selected A. The normal path costs nothing because the second check runs only after a rejection. Discarded items were never integrated, so the state vector still requests them at the next exchange. B needs a recovery path that offline peers cannot use.

## D76 — Copying linked elements

A follows Tauri. Each copy receives a new UUID, page anchors are cleared, audio ownership resets, and links keep pointing at the original. B remaps links whose targets are in the selection. Selected A for parity. It needs no reference map and copies raw fields directly, including fields this version does not read. Page nodes keep their ids inside the new frame, as in Tauri.

## D77 — Restyling ink that has been cut

A stores sparse style registers per stroke UUID, applied during projection over immutable backing. B writes restyled geometry as an override. Selected A. A restyle costs one small map entry where B stores a second copy of the samples, and a cut made concurrently against the old geometry survives. B would let erased ink return. Radius scaling happens while GPU records are staged, so base buffers remain shared with the document. What pen source is retained is still D49.

## D78 — Pen source retained for D49

Tauri keeps every raw position and pressure sample. Rust kept only processed geometry. A stores a style record and the processed centreline, about 16 bytes per stroke, and discards the samples. B also stores the samples as deltas at 1/64 unit with 10-bit pressure. C stores them as full floats. Selected B.

A is the smallest, but it removes a stored field, which has no approval, and D49 requires restyling from retained samples. B costs about 3 bytes per sample, an estimated 18 to 36 MB per 100,000 handwriting strokes at 240 Hz against a 54 MB snapshot today. C costs four times as much. In the synthetic probe, B restyled to within 0.35 screen pixels at the 99th percentile and 0.96 at worst for a width change. Decimating the samples first was rejected because the error reached 40 pixels.

The samples live inside the immutable backing record, with a pipeline version, for as long as the geometry does. Normal drawing, loading and thickness changes do not replay them. The backing centreline is solid, with its radius stored at a reference width. Thickness, pressure off and dashes are applied from the D77 registers. Simplify at the authored width before storing the reference radius, and measure it: simplifying at the reference width kept 1.7 times as many points across the probe.

Still to prove: actual snapshot and memory growth, load time, and restyling after reload combined with cuts. Real pen rates and pressure remain hardware checks.

## D79 — Canvas style and undo

A writes canvas style outside undo, as Tauri does. B keeps it in the four-root history. Selected A for parity, so D35 has one stated exception. A retains no undo items for style changes, and undo after drawing never steps back through them. A mistaken reset has to be corrected by hand. Memory, disk and speed are otherwise equal.

## D80 — Line spacing in table cells

A stores spacing in the sparse per-cell records of D70. B stores it as formatting on the cell text. Selected A. Only cells with an override cost anything, empty cells can hold one, and concurrent text edits cannot lose it. D70 already adds the records, so this needs no further container.

## D81 — Repository flag edits and locks

Tauri's repository-wide flag edits remove, retype and rename flags without checking element locks. A adds one core operation limited to those three edits on flag blocks. B uses the normal calls and reports locked flags as skipped. Selected A for parity. Under B a deleted type would leave locked flags pointing at nothing. Both must open each affected canvas, so memory and speed are equal, and neither stores anything new. A costs one narrow write path that skips element locks. Edits made on the canvas still respect them.

## D82 — Ink copied with its page

A pastes ink from a copied page or PDF as free strokes. B attaches it to the copied page. Selected B, which amends D76 for ink that travels with its page. The placement adds about the same bytes the original has, and one map write per stroke. Without it, moving the pasted page leaves its ink behind. Elements copied without their page still lose their anchor. The current code does A. B follows once D74 settles the placement format.

## D83 — Reach of the canvas clipboard

A keeps copied elements in memory and shares them between windows of one process. B also serializes them with their media onto the system clipboard. Selected A. A shares media bytes and costs only the copied geometry. B needs a wire format and encodes tens of megabytes for a PDF on every copy. Reconsider B when a web build needs pasting between tabs. There is no duplicate command, because Tauri has none.

## D84 — Anchors to a node deleted before a page undo

Undoing a page deletion recreates the order array, so positions held for nodes that no longer exist go stale. A lets those anchors collapse to the start of the page on every replica. B rewrites affected anchors whenever a node is deleted. Selected A. It costs nothing, while B scans anchors on each deletion and writes one value per affected anchor to cover a rare sequence.

Measured cost of D73 and D74: 71 bytes on disk and about 390 bytes in memory per node, above the 100 bytes first estimated. Loading 10,000 nodes rose from 13.1 to 17.1 ms. Typing there fell from 126 to 4.9 microseconds and a move from 157 to 0.7 ms. These are preliminary timings from a shared machine.

## D85 — Placements of split ink that reserves space

A writes a placement on every new piece of space-reserving text ink. A concurrent reanchor then moves only the parent, and the other pieces keep one shared gap, as in Tauri. B writes only the parent, so pieces follow a concurrent reanchor, lose the gap and each reserve their own height, which grows the page. Selected A. It costs about 100 bytes and one register entry per new piece, only for ink that reserves space. Speed and complexity are close to equal. The reservation UUID is derived from the parent and its observed placement, so peers cutting the same ink agree on one gap.

Ink pasted with its page (D82) adds about 218 bytes per stroke, against 35 as a free stroke, because each copy carries its own placement.

## D86 — Where the extra blocks of a table cell live

A marks block breaks inside the cell's own shared text. B adds a block list to the cell record. Selected A. Plain cells cost nothing on disk or in memory under both, but B adds a container and a text for each extra block, needs a second ordering and repair scheme, and can lose one of two concurrent first splits. A reads one text per cell, and concurrent splits and typing merge.

## D87 — Header rows

A stores the header as an ordinary row flagged `:head`. B keeps a separate header map. Selected A. Tauri lets the header row be removed, which B would need its own code and repair for. A costs one extra row record per table, and measured table size, memory and load are unchanged within noise.

## D88 — Flat keys instead of nested style maps

A keeps nested maps created on first use, where two peers setting different first properties lose one. B writes each property as its own flat key. Selected B. A first property costs 26 bytes instead of 39, a second 26 instead of 21, and column alignment 62 instead of 57. Plain nodes cost nothing either way.

## D89 — When a column resize is written

A writes widths on every pointer move. B previews locally and writes once on release, as Tauri does. Selected B. A drag of 200 moves grew a saved 2.8 KB document to 30.8 KB until it was reopened, and sent 175 bytes per move to peers. B adds one preview value to page flow.

## D90 — Detail kept for thin pressure ink

A simplifies the stored centreline at the authored width. B simplifies at a width of at least 12. Selected A. Raising a 1-wide pressure nib to 40 by changing only the width moves the outline by up to 14.5 px, and to 12 by up to 4.3 px. B lowers that error but stores about 20% more points for every thin stroke, in the file, in memory and at load. The retained samples rebuild the stroke with any nib, with a 99th percentile error of at most 0.66 px, so the exact result stays available without paying for it in every document.

Measured on 100,000 strokes at 120 Hz: 338.6 bytes per stroke before, 361.6 with the style header and 564.0 with samples. At 240 Hz: 425.1, 448.1 and 786.9. Loading with samples rose from 12.9 to 16.8 ms and from 13.9 to 18.1 ms, and heap from 51 to 77 MB and from 61 to 101 MB. Commit and erase times stayed close to their old values. These are preliminary timings from a shared machine.

## D91 — Titled links

A stores the link as a `{href, title}` map when it has a title and as a plain string otherwise. B adds a separate `linkTitle` attribute. Selected A. Plain links gain no bytes, and a concurrent relink cannot leave the old title on the new address. Readers accept both shapes. Memory and speed are about equal.

## D92 — Figure shape

A writes `aspect` only when a figure is resized. B writes it when the picture first loads, as Tauri does. Selected B. It costs about 10 bytes and one write per figure, outside undo and only while the field is missing, so peers do not keep rewriting it. With A, every open lays the page out with a guessed shape and shifts the text once the picture loads. Unlike Tauri, a stored shape is not rewritten when a later load differs.

## D93 — Transcription claim

D51 keeps transcription jobs transient. Tauri also stores the claiming device in `transcribingPeerId`. The device that holds the claim resumes after a restart, and other devices show that it is transcribing. A drops the claim and loses both. B stores it as an optional string on the audio block while a transcription is unfinished. Selected B. It costs about 60 bytes and two small writes per transcription, and nothing for other audio. The job itself stays transient. The claim is outside undo, a paste clears it, and it means nothing once a transcript exists.

## D94 — Rotated and scaled ink

Tauri stores a signed scale per axis and a rotation on every stroke. A stores a sparse transform register per ink and applies it on projection. B maps the geometry and keeps the accumulated linear map in the styled record header behind a flag. Selected B. Drawing, erasing, hit testing and cuts read final geometry, as a resize already does, so there is no cost at load or per frame, and untransformed ink gains no bytes. A transformed stroke gains 16 bytes in the override it already writes. A would add a map to every one of those paths. With B, two people transforming the same stroke at once keep one result, as with resizing today.

## D95 — Pages in a group scale

Scaling a selection that holds a page moves the page and leaves its size alone. Tauri stores a scale on the page. Storing one here would cost 16 bytes per scaled page and nothing at run time, but every attached ink and block would then need mapping through the page for attach, detach, reflow and export, and a page scaled by hand no longer matches its paper size. A stored page scale is still read and drawn, so converted Tauri pages keep theirs. This is an authoring choice and can change without touching the format.

## D96 — Superseded anchor and page ink layouts

The reader still accepts two layouts from before the owner register: separate `frame`, `pos`, `space_before`, `makes_space`, `fallbackX` and `fallbackY` keys on a block, and an `ink` map inside a page block. No normal edit creates either. A keeps reading them. B deletes both. Selected B before fixtures freeze. Every value they held has a home in `anchorTarget`, `pageInk` or `inkPlacement`, so no field is lost, and existing Rust development data is disposable. A would freeze two forms of the same record, and each path that touches attached ink keeps a second branch.

## D97 — First typing in a cell without text

When two peers add a row and a column at the same time, the cell where they cross has no text. Each peer then created its own on first typing and one was lost. A creates the text as an identical CRDT item on every peer, with a client id hashed from the row record and column. B gives every cell its text when the row and column meet, written by whichever peer sees it first. Selected A. It costs about 10 bytes in the document and in each state vector, only for such cells, and one check per keystroke that ends at once when the cell already shows text. B has the same race between two peers that repair the cell together. Creation is outside undo, so undoing one peer's typing keeps the other's.

## D98 — Fallback of ink on a turned page or PDF

A placement's fallback holds a position and a uniform scale. Ink attached to a rotated page can therefore show unrotated when its target cannot be found. A adds a linear map to the placement. B leaves the format alone and rewrites the fallback and geometry when a page is removed locally. Selected B. A needs a new placement version and 16 bytes per ink on a turned frame, and helps only when a text anchor cannot be found, when one peer removes the page while another turns its ink, or when a removed page returns other than by undo. The ink stays present and editable in all of them.

## D99 — Table cell `colwidth`

The owner keeps the field. Tauri stores one px width per column a cell covers and, when `colRatios` is unset, sizes the table from the first row. A stores that array on the cell. B stores one number per covered column under the column's key in the row record. Selected B. Both cost nothing for cells without widths. B needs about 40 more bytes for each extra column of a merged cell, but stays aligned when peers add, move or remove columns, and two peers' edits to different columns merge. In memory a table holds a list with one entry per stored width. Tauri lets a table wider than the page run off it. Rust shrinks it to fit, so no text leaves the page or the export.

## D100 — Moving one piece of an erased stroke

Pieces without a placement of their own follow their parent piece, so moving or attaching one half took the other along. A pins every observed, unselected piece that would inherit, by writing its current placement when the parent moves. B writes a placement for each piece at every cut and drops inheritance. Selected A. It costs about 48 bytes and a key per pinned piece, only when a piece moves. B pays that on every cut, keeps one entry per piece in memory, and leaves pieces behind when a move races a cut.

## D101 — Text of a node whose kind changes

A keeps the shared text through every kind change, and kinds without text ignore it. B removes it and shows a text kind without text as empty. Selected A. When two peers changed a kind concurrently, removal hid the node with its words. A keeps those bytes on disk and in memory; speed is the same. Converting to code, math or a diagram also keeps the text item when the plain text does not change, so two peers converting together do not write it twice.

## D102 — Two records with one stroke UUID

Two peers undoing one erase each reinsert the stroke. A shows the first valid record and removes all of them on deletion. B restores through a keyed register. Selected A. It costs one lookup per stroke on load and nothing on disk. B adds register entries and much more code.

## D103 — A cut whose parent piece is gone

Undoing a cut can remove the piece a peer's later cut names as parent. A continues the search for a placement at the source stroke. B drops the inherited layer. Selected A. Both cost the same, and B made ink jump layers.

## D104 — Equal cut boundaries

When two peers start a piece at one boundary the greater UUID wins. A makes the others aliases of it, as for other superseded pieces. B loses edits made to them. Selected A, for a few bytes of memory per tie.

## D105 — Segment length in wide cuts

Sample counts along wide ink used `hypot`, whose rounding may differ between platforms. A defines the length as the f64 square root of `dx*dx + dy*dy`, which IEEE 754 rounds exactly. B requires a correctly rounded `hypot` of our own, which is slower. Selected A.

## D106 — Readers for older development forms

The PDF `pages` and `blob` keys, audio `blob` and `transcript`, media references as plain strings, a canvas tile as a map and a `color` in a page ink record are read as fallbacks beside the current form of the same value. Selected removal of each one that no edit needs, as in D96, once its writers are traced. Unknown keys stay in the bytes.

## D107 — Code blocks run inside a table cell

Tauri can run a code block inside a cell and gives it a `blockId` that an output card links to. Rust cell blocks have no id. A lets the link go and pins the saved output. B adds an optional `id` to the block's kind map. Selected B, because A loses part of a stored field. Only a block that has been run holds one, about 73 bytes on disk for a first block and 162 for a later one. Other cells cost nothing on disk or in memory, and drawing does not read it. The extra work is keeping the id while the block stays code and carrying it through copies. A cell block pasted onto the page gets a fresh UUID and loses its card link, because reusing the id as the node key let two peers pasting one block lose the text of one copy.

## D108 — Changing a later block of a table cell

A later block starts at an embed that holds its kind, and an embed cannot change. A kind change therefore deleted it and inserted another, so two peers ticking one checkbox left an extra empty block. A keeps this and documents it. B keeps only the run id outside the embed, as a text attribute, and leaves the other changes as they are. C leaves the embed in place and stores any later kind as an attribute on it. Selected C. One mechanism covers kind, level, checkbox, language and id, the yrs winner applies, and no block is added. Cells whose blocks never change kind store the same bytes as before. Plain attributes were not enough: a neighbouring block could inherit one and adjacent changes could cancel each other. Each embed therefore carries a random number that names its own attribute, 15 bytes per later block. A first tick costs about 125 bytes against 40 for delete and insert, and 100 toggles with a reopen before each 6.1 KB against 4.1 KB. Reading plain cells is unchanged.

## D109 — Stacking of ink attached to a page or PDF

Tauri keeps attached ink in the one element order. Rust draws it directly after its frame, below every foreground element, so a note drawn over an image on a PDF ends up under the image, and attached ink cannot be raised or lowered. The `zOrder` of such ink has no home. A writes a placement marker for each attached stroke, about 100 bytes each. B orders only the ink of one frame among itself. C stores new page ink as an ordinary record in the strokes array of the frame's owner bucket, with its page or PDF placement beside it, so its slot is its position. Selected C. Attached ink then follows the same rule as free ink: a winning marker first, otherwise its slot, and directly above its frame when it has neither in that layer, as after the frame moves to another layer. It should also store fewer bytes than the nested `pageInk` entry. If measurements of size, load time, memory and frame cost agree, `pageInk` is removed as a second form of the same thing before the format is frozen, as in D96. Anchored ink that began as a free stroke is already stored this way.

Measured in a release build on one PDF, `pageInk` against the array. 10,000 strokes: 2.95 against 2.53 MB on disk, 24.0 against 20.2 MB in memory, 14.1 against 15.8 ms to load. 100,000 strokes: 29.5 against 25.4 MB, 226 against 190 MB, 255 against 286 ms. Preparing a frame costs about the same. Adding one stroke rose from 0.02 to 0.10 ms at 10,000 and from 0.15 to 3.7 ms at 100,000, because yrs walks the whole array to reach its end. Free strokes already pay most of that (2.4 to 2.7 ms), so the walk itself was removed: yrs now remembers an item near the end of the last long array it added to, 16 bytes per document. Adding a stroke at 100,000 takes 0.01 ms attached and 0.001 ms free, with the same encoded updates. `pageInk` is gone. Its `points` are the array record, its `locked` the bucket's `locked:<uuid>` key, and its page and ink UUIDs are in the placement and the record.

## D110 — Unreadable placements

On a page or PDF, an unreadable placement of a cut piece ended the search and the piece showed as a free stroke. Between layers it was skipped and the piece followed its parent. A treats an unreadable placement, and a route that names another bucket, as absent everywhere. B lets any buffer end the search. Selected A: one rule for every register, a piece stays with its siblings, and nothing is stored or drawn differently for valid files. A placement written by a later version shows at the parent's place.

## D111 — One UUID in two buckets

No known writer produces this, but an importer could, and attached ink then differed between two loads of one file. A lets the bucket with the smallest UUID hold the element, separately for strokes and blocks. B makes bucket and UUID together the identity. Selected A, because locks, anchors, selection and undo address elements by UUID alone. Only copies that show count, so deleting the layer of one copy lets the other appear, the same live and after reopening. It stores nothing. The check must not add noticeably to load time.

## D112 — Pasting into pages and tables

HTML from the clipboard is read by a small parser of our own under fixed limits, since no HTML parser is compiled for our targets. As in Tauri, an image wins over text, then text that is Markdown, then HTML, then plain lines. Nothing new is stored. Three differences from Tauri are kept:

- Content copied in this editor is pasted as copied before the Markdown rule applies. Tauri turns a copied code block that holds `# x` into a heading.
- Text pasted into a code, math or Mermaid block stays text. Tauri replaces the block when the text looks like Markdown.
- A Markdown table pasted into a cell fills cells. Tauri splits the outer table around it.

## D113 — Widgets

The owner requires widgets to survive in storage. Tauri at `6512dc59` stores `html`, `state`, `autoSize`, `width` and `height` on the element. A adds a block kind with those values as separate keys. B stores HTML and state together as one atomic value or a blob reference. Selected A. A state save writes about 20 bytes beside its value, where B would send up to 256 KiB of HTML again, and an HTML edit merges with a concurrent state save. HTML stays inline because a blob would need its own sync and retention for text that is usually a few KiB. The kind is additive, so the format version stays 1. A reader without it hides the block and keeps its bytes. Block size in memory is unchanged at 256 bytes, and strokes are untouched.

Reading is lenient and writing strict, as in Tauri: its limits and JSON check sit in its writers, and imports and peers can exceed them. Nothing in core or the editor parses or runs the HTML. The editor draws a blank card. A sandboxed runtime is app work.

## D114 — State a widget saves by itself

A makes these saves undoable edits under the locks. B keeps them outside undo and lets a locked widget save. Selected B, which is what Tauri does. Undo would otherwise step through ticks of a timer, and a locked checklist could not be ticked. Undoing the deletion of a widget still brings back its last state. An HTML or state edit by a user or tool is an ordinary undoable edit and respects locks. Tauri's tool writer ignores them.

## D115 — Approved lossy conversions

The owner explicitly approved these losses when converting from Tauri, and no others:

- irregular ordered-list numbers become consecutive (D69)
- several paragraph line spacings in one table cell become one (D80)
- some code blocks moved from a cell to the page lose their output link (D107)
- fractional run font sizes become whole
- a null and an empty figure `alt` become the same
- custom colours are limited by the palette, with the nearest colour as fallback; D67 stays, including its offline index collisions
- ink transforms and nib geometry differ, and bare stroke records keep the look of a rotation only (D94)
- points and pressure are quantised, and replayed stabilisation differs (D78)
- `makesSpace` is forgotten on an element that hangs in no page (D118)

The loss of separate `scaleX` and `scaleY` on PDF anchors was not approved (D116).

## D116 — PDF anchor scale per axis

D63 stores one reference scale, equal to the PDF's page scale. It cannot hold Tauri's `scaleX` and `scaleY` when the PDF is stretched, and it ignored the PDF's own `transformScale`, so a block kept its size when that changed. Both options keep 62 bytes for equal scales and append the scale of y otherwise, as one atomic value. A keeps the old meaning of 62 bytes and lets only the longer form follow each axis. B has one rule: every anchor follows the PDF's page scale times its transform on each axis. The owner approved B. It corrects D63 and one sentence of the contract. Files change only if a PDF has a stored `transformScale`, which no editor command writes. Ink needed no change: its geometry goes through the PDF's whole map. The rule also covers widgets and output cards. Tauri zooms such a card with the PDF, while Rust changes its box, so its content wraps anew. The stored size and reference keep what a zoom would need.

## D117 — Anchors inside text

Tauri anchors ink that makes no space at a character, and the ink moves with that line. D74 kept only the node. The audit against `6512dc59` found the difference. A adds an optional position in the text. B accepts the loss. The owner approved A.

The anchor keeps its node, side and displacement from the node's top. A flag adds the line's distance below that top and a position in the node's or cell's text, usually 15 to 19 bytes, and nothing for other anchors. When the text is gone, the element hangs from the node as before. Undo restores text as new items and only the undoing replica knows which replaced which, so it rewrites the affected anchors after each step. The rewrite is not a step of its own and stands for the old value in the undo history, so older steps still apply. Enter moves the rest of a paragraph to a new node as new text, and spots in it stay behind at the end of the first part, as in Tauri. A converted anchor has the distance 0, so if its text is lost it shows higher by the text above its line. An atomic value keeps node and spot together under concurrent anchoring. The flag stays within payload version 1, as no released reader exists: one that does not know the flag would treat a new version the same way, as malformed.

In a release build, a page with 10,000 such strokes in 550-letter paragraphs takes 2.9 ms more to resolve per keystroke, and 1,000 strokes 0.3 ms. Attached ink takes 8 more bytes in memory, and free strokes none. A space-reserving element keeps its spot in storage, but the editor still opens the gap before the whole node.

## D118 — `makesSpace` without a page anchor

Tauri remembers the choice on an element that hangs in no page or on a PDF, and uses it when it is next anchored to a page. A stores it when it differs from the default. B lets it return to the default, on for blocks and off for ink. The owner approved B. A would need another register for ink that cuts, copies and deletions maintain. Nothing looks different until the element is anchored again.

## D119 — Changing an inline formula

A formula is an embed, and an embed cannot change, so a change deleted it and inserted another. Two peers changing one formula left two. A keeps the embed and stores later sources as an attribute on it, as D108 does for the blocks of a cell, and the yrs winner applies. B finds and removes duplicates after merging, which can delete a formula that someone meant to add. The owner approved A on 2026-12-27.

As in D108, each formula carries a random number that names its own attribute. The embed's item ID could name it without storing anything, but undoing a deletion makes a new item with another ID, and the formula would fall back to its first source.

## D120 — Recordings and locks

D18 refused the source and the transcript of a recording whose block was locked before it ended, and both were lost. A lets a locked block that is still empty take one source, and lets locks stop neither the transcription claim nor the transcript. B keeps locks absolute and puts the recording into a new block. The owner approved A on 2026-12-27. The editors start no new transcription of a locked recording. A source written into a locked block is no undo step, because undo refuses steps on locked blocks and would then reach nothing older.
