# Stroke storage experiment for D5

The original measurements use the working tree after D4. Running R now exercises the integrated D5–D11 implementation. No candidate is a reader or writer for application documents. The trial snapshots share the framing constant for size accounting only.

[All 90 summaries](results.csv) · [234 observations](measurements.jsonl) · [24 geometry experiments](churn.jsonl) · [Memory counters](memory.md)

## Reproduce on Apple Silicon macOS

Use a sibling myelin checkout with the editor dependencies installed. The recorded reference used Node 26.7.0 with explicit GC. From bench/canvas run

```sh
cargo build --release --offline --locked
target/release/canvas-matrix check
OUTPUT=/tmp/new-matrix.jsonl python3 run.py RABC 3
OUTPUT=/tmp/new-matrix.jsonl python3 run.py T
python3 churn.py >/tmp/new-churn.jsonl
python3 report.py
```

Use a fresh output path for a new run. The runner resumes completed cases. report.py checks the checked-in measurements.jsonl and generates results.csv using per-column medians. Rust has three trials per cell and Tauri has one due to build cost (one writer took over 18 minutes). Some runs overlapped on the host. Treat small timing differences as uncertain. No latency percentiles or user interface frame times are inferred.

## Work and accounting

- n is 1,000, 10,000 or 100,000 synthetic strokes. p is 12 or 96 samples with matching quarter-unit coordinates, constant width, and three corresponding colors. Rust uses radius 1 and palette indices. Tauri uses size 2 and constant pressure 0.5. Candidates and Tauri use reproducible UUID-shaped keys. R generates random UUIDs. This excludes arbitrary styles, realistic pressure distributions and identifier generation in the prototypes.
- f is the percentage of the tail moved by (8,4) then recolored before saving (0, 10 or 50). Bulk timings cover each operation locally. Tail selections favor contiguous arrays. Scattered deletion can shift the physical index repeatedly. Initial construction uses each implementation's own API and candidates hydrate once at the end. Use append for incremental insertion.
- bytes is the first complete uncompressed snapshot. save_ms measures encoding. A separate process decodes and projects it in load_ms. Both exclude disk I/O. T runs the real CanvasDocumentBinding, YDocManager and StrokeElement from packages/editor/src in Node with native canvas primitives, element lists and bounds. Lazy paths are timed separately after redo. R uses core Document and editor Ink. Candidates include UUID lookup, bounds, order, observer invalidation, four Ink levels and contiguous ordered draw ranges over physical slots. Upload staging is cleared. No GPU, WebView, spatial scene queries, networking or full frame scheduling are measured.
- rss and alloc include one live input snapshot and a loaded projection. Rust uses Darwin malloc live bytes. Node uses heapUsed plus arrayBuffers after GC. Native canvas allocations only appear in RSS for Node. These allocator scopes differ. base is process startup. peer, history, delete, undo, redo and cleared sample two projected replicas after the named stage. Differences include allocations by both replicas and GC effects. They do not isolate the undo manager.
- In order, append one stroke, move the last 100 original strokes by (4,2), recolor them, replace the last original geometry with y increased by two, erase its last quarter, delete those 100, undo and redo deletion, then clear history. Erasure measures trimmed geometry storage, excluding hit tests and splitting. R lacks equivalent free-ink undo. Blank CSV cells indicate absent measurements. front and after_order are candidate-only tests of moving the first stroke to the front then appending.
- Operation suffixes are local ms, remote_ms including application and projection, and bytes for an update-v1 state-vector difference, including prior delete sets. Encoding is outside both mutation timers. These sizes can differ from transaction-only observer deltas. Snapshot columns before_delete_bytes, deleted_bytes and cleared_bytes include the preceding operations. No repository compression or synchronization framing is included.

## What changes between models

T is the existing Yjs editor binding. R is the post-D4 Rust baseline. R rewrites stroke entries on move and recolor. That historical version duplicated UUIDs on concurrent edits. The current check command instead verifies convergence of the integrated editor storage path.

A uses a shared array of packed base strokes with binary UUIDs, retaining original geometry. Overrides for geometry, translation, color, anchor and draw rank are separate UUID-keyed maps. Membership comes from the array. B uses a shared map per UUID with independent fields. Deletion sets a dead flag since removing a parent can lose a concurrent geometry edit on undo. B keeps the entire deleted record. C uses a single UUID-keyed map of packed geometry and sparse property maps. Deletion removes known fields and writes a separate deletion marker so a concurrent geometry assignment cannot resurrect a stroke.

All prototypes charge four bytes for insertion rank. B and C carry it in the geometry value, preserve it on replacement and break ties by UUID. A follows sequence order until explicit ranks require sorting. A rank sort can change the relative order of concurrent equal-rank births. This is a prototype limitation to resolve before adoption. Map keys use canonical UUID strings. Anchoring tests field independence only. The fixtures exercise a bounded ordinal space and tail inserts, without specifying permanent rank allocation or mixed element stacking.

The check command exchanges concurrent movement and color, competing replacements, delete versus replacement or translation, competing ranks, anchor versus translation, concurrent inserts and replacement versus color. It checks duplicate delivery, projected order, bounds, geometry, draw ranges and reload. A whole geometry replacement has one deterministic winner. Disjoint edits survive. Deletion hides an element even if a peer wrote a property. Undo can expose the peer edit again. A and C can retain unreachable overrides after these races. Garbage collection requires a separate decision about undo and disconnected peers. These tests cover specified races, without proving all interleavings.

## Results

100,000 untouched short strokes, decimal MB and milliseconds. Move is 100 strokes. Delete is the update size in bytes.

| Model | Snapshot | RSS | Alloc | Load | Save | Append | Move local / remote | Delete |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| T |55.88|1701.1|1064.9|2464.71|606.48|19.774|348.155 / 397.614|22|
| R |11.40|74.5|32.2|28.43|2.17|0.015|1.091 / 0.096|27|
| A |11.80|95.9|58.0|60.19|2.15|0.281|0.180 / 0.164|27|
| B |16.99|195.2|155.7|216.66|7.22|0.195|0.270 / 0.272|2038|
| C |14.90|141.8|94.4|162.10|4.72|0.178|0.216 / 0.209|4638|

100,000 long strokes with 50% moved and recolored. Bulk columns cover 50,000 strokes. Undo restores 100 deleted strokes.

| Model | MB | Bulk move / color ms | Replace / erase ms | Undo / redo ms | Undo bytes |
|---|---:|---:|---:|---:|---:|
| T |184.53|55976 / 55754|0.243 / 0.129|360.62 / 251.85|580182|
| R |78.70|79 / 101|0.011 / 0.005| | |
| A |84.50|160 / 156|0.010 / 0.008|0.373 / 0.089|83535|
| B |87.09|224 / 215|0.016 / 0.011|1.163 / 0.131|38|
| C |87.60|178 / 178|0.018 / 0.011|0.692 / 0.207|82427|

All three beat T for loaded RSS, complete initial snapshots and shared timed mutation cases across the 18 cells. Some deltas grew. First movement of 100 untouched short strokes at 100k costs A/C 5,712 bytes against T's 2,816. At 1k short with 10% edited, C deletion costs 4,638 bytes against T's 21. A's 26 is closer. A pays for its index and projection relative to R. First explicit reorder at 100k costs about 15–17 ms across candidates before drawing. Optimize and remeasure before release.

### Geometry replacement and undo retention

churn.py runs a separate single-replica stress test on each candidate at 100k with 10% or 50% geometry replacement, once per cell with and without undo tracking. With tracking, undo then redo the batch and clear history. Reopen and re-encode to measure residual storage. For 50k long replacements, decimal MB follow.

| Model | Replacement without history | With history | After undo, redo and clear | Re-encoded after reopen | Live alloc after replacement without / with tracking |
|---|---:|---:|---:|---:|---:|
| A |120.00|120.00|159.20|120.65|185.43 / 185.44|
| B |85.14|123.89|202.69|86.44|216.30 / 264.86|
| C |82.85|121.60|200.40|84.15|165.14 / 211.54|

Clearing undo does not immediately shrink the encoded snapshot. C's advantage appears after reopening or without tracking. A's original geometry remains live permanently. The main matrix includes single replacement and trim for all five models. The large replacement stress test covers only the three prototypes.


## Integrated free ink after D11

[54 optimized observations](integrated.jsonl) · [18 medians](integrated.csv). Reproduce with a fresh OUTPUT path and `python3 run.py R 3`. The two datasets keep the historical and integrated R series separate. Current R uses unchanged array order, three shared property maps, a UUID index, bounded recent edits, CPU level-of-detail generation and simulated upload of edited ranges. No explicit order override or prototype birth field is needed for edits that preserve array membership.

At 100,000 untouched strokes, measured medians are as follows. Size and memory use decimal MB and timings are ms.

| Samples | Snapshot | RSS | Alloc | Load | Save | Append | Move 100 | Recolor 100 | Trim one |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 12 |11.40|82.54|37.88|28.28|1.70|0.017|0.157|0.121|0.004|
| 96 |78.70|330.20|181.99|118.90|5.83|0.021|0.287|0.217|0.006|

The initial implementation rebuilt all ink on any length change. One 100k long-stroke trim took 118 ms. Reusing shorter slots fixed that case. The erase columns time a trim of the last quarter via the override API. The separate split columns time eraser hit testing, interval creation and projection. Growth beyond an existing slot still rebuilds the layer. Full GPU and interactive frame timing remain open. Live allocation for 100k untouched short strokes increased by about 5.7 MB against historical R. In the original matrix workloads, shared operation medians beat the single T observations in all 18 cells after parallelizing bulk level generation. This comparison excludes the additional split trial below. State-vector delta sizes still exceed T in some cases. Undo timings are unavailable for the integrated free ink path.

### Real splits after D11

Run `python3 splits.py` with a fresh [splits.jsonl](splits.jsonl) path to collect the six Tauri observations. The script resumes existing results. For each initially untouched document the Tauri binding runs EraserTool.update with a two-unit precise eraser centered on the middle sample of the stroke one quarter of the way through the original list. Rust calls Document::cut_strokes at the same point. Both run after the preceding matrix mutations, verify survivor order and deliver a state-vector delta to the second replica. Timings in ms include CPU projection. The model-specific erasers can produce different endpoint samples. Rust columns use three-trial medians from [integrated.csv](integrated.csv).

| Original strokes | Samples | Rust local | Tauri local | Rust remote | Tauri remote | Rust / Tauri update bytes |
|---:|---:|---:|---:|---:|---:|---:|
|1,000|12|0.036|1.967|0.018|1.203|254 / 691|
|1,000|96|0.062|3.221|0.046|1.337|254 / 1,956|
|10,000|12|0.073|11.823|0.038|9.558|254 / 698|
|10,000|96|0.112|22.630|0.065|9.358|254 / 1,960|
|100,000|12|0.419|96.662|0.223|110.475|255 / 698|
|100,000|96|0.482|186.109|0.297|115.762|255 / 1,960|


D8 remote splits took 12.922 ms and 121.484 ms for 10k and 100k long strokes. D11 reprojects changed sources and rebuilds affected rendering chunks. All six matched medians are below the single Tauri observations. With 50% modified at 100k long, Rust took 0.506 ms local and 0.280 ms remote. This measures one cut per trial. Repeated cuts can trigger compaction, and a stale view can rebuild the layer. Neither worst-case frame latency nor GPU submission is measured here.

## D13 foreground ordering investigation

Run in bench/canvas with the D12 reader and optimized builds.

```sh
cargo run --offline --locked --release -- ordering > ordering.csv
cargo run --offline --locked --release -- insertion > insertion.csv
```

[Range planning](ordering.csv) measures the production Ink LOD 0 chunk culler on the matrix handwriting geometry, followed by a prototype splitting the returned ranges at visible block boundaries. Blocks are small rectangles starting at every kth stroke origin. The probe precomputes visible boundaries, uses an unedited buffer with ascending physical addresses and checks the total instance count. It times 21 groups of ten iterations and reports median microseconds per iteration. Ink draw counts follow Highlights::split and exclude the grid and block draws. No highlighter or drag is active. No block visibility test, pipeline switch, command encoding, GPU submission or frame presentation is timed. No wgpu device could be acquired in the test environment.

At 100k × 96 with everything visible, baseline culling took 12.204 µs. With 99 visible blocks the probe took 12.517 µs for 100 ink draws. At 999 blocks it took 14.867 µs for 1,000 ink draws. With alternating blocks it took 207.062 µs for 100,000 ink draws. In a 1920 × 1080 window with 999 blocks distributed across the document, 13 qualified and the 28 original ink ranges remained 28. Boundaries coincided with existing breaks in this synthetic layout. Viewport results depend on placement. Physical addresses after a cut can be nonmonotonic. A production planner must traverse logical runs, clipping each to visible chunks before coalescing adjacent compatible ranges.

[Insertion probe](insertion.csv) applies a raw yrs delta inserting one 17-byte opaque buffer at the tail and then in the middle, repeated three times per document. The D12 reader treats the buffer as an invalid slot. This isolates structural invalidation with no new geometry. Timings include remote application and Ink::sync. Bytes are staged across four levels, before GPU transfer. This is a diagnostic of the existing fallback, not a benchmark of a finished marker implementation.

| Strokes | Samples | Median middle ms | Median tail ms | Middle staged MB |
|---:|---:|---:|---:|---:|
| 1,000 | 12 | 0.377 | 0.004 | 0.218 |
| 1,000 | 96 | 0.914 | 0.003 | 1.510 |
| 10,000 | 12 | 2.216 | 0.005 | 2.178 |
| 10,000 | 96 | 9.060 | 0.013 | 15.102 |
| 100,000 | 12 | 21.484 | 0.016 | 21.785 |
| 100,000 | 96 | 89.615 | 0.014 | 151.015 |

Tail inserts staged zero bytes. Require the same for marker-only moves including undo, redo and remote delivery. The sparse planner needs to keep placement separate from geometry slots, including multiple survivors per original source and out-of-order GPU chunks. Compare against a fresh traversal for every LOD, selection drag and highlighter clipping.

## Integrated D13 sparse placements

Run `cargo run --offline --locked --release -- placement > placement.csv`. [252 observations](placement.csv) cover a text block initially in the middle of a handwritten layer. Each pair of loaded replicas survives 21 steps forward and 21 steps backward. The harness checks actual paint order, unchanged layer epoch, zero clears, zero patches and zero staged bytes on both replicas after every move. Local times include planning the move and syncing Ink. Remote times include applying a raw delta and syncing Ink. Encoding, networking, GPU execution and fetching the paint runs for the next frame are excluded. The separate projection column averages 100 calls, predominantly cached. These are repeated actions in one process, not independent cold starts.

| Strokes | Samples | Local median µs | Remote median µs | Median delta bytes | Staged bytes |
|---:|---:|---:|---:|---:|---:|
| 1,000 | 12 | 4.90 | 3.98 | 115 | 0 |
| 1,000 | 96 | 4.58 | 3.54 | 115 | 0 |
| 10,000 | 12 | 5.38 | 4.33 | 115 | 0 |
| 10,000 | 96 | 4.54 | 3.96 | 110 | 0 |
| 100,000 | 12 | 15.69 | 14.92 | 121 | 0 |
| 100,000 | 96 | 16.33 | 15.58 | 121 | 0 |

This verifies the earlier middle-insertion fallback is avoided for actual placements. High marker density, sustained reorder history, frame presentation and mixed-content GPU cost remain separate performance questions.

### Placement density stress test

[Density results](density.csv) are single observations from fresh release processes. Run `target/release/canvas-matrix density 100000 STRIDE` for strides 10000, 1000, 100, 10 and 2. Each document has 12 samples per stroke. Move every kth stroke up one step in one transaction, measure the first projection, then move stroke zero back down and measure the next projection separately. Check the total slot count and LOD 0 staging. The RSS and malloc columns show whole-process changes since immediately before allocating the selection. Temporary buffers can be freed in the interval, explaining negative values at low counts. These deltas are noisy and cannot be interpreted as bytes per marker.

At 1,000 explicit moves the bulk edit took 2.17 ms and the following single move and projection took 0.19 ms together. At 50,000 alternating moves the bulk edit took 1.48 s and the next single edit and projection took 8.90 ms together. The initial version took 23.77 ms for that second operation. The optimized projection sorts compact indices, consumes each sequence delta once and batches adjacent insertions. The alternating case still needs 50,000 isolated insertion sites and produces 100,000 drawing ranges. It added 6.93 MB to the snapshot, with observed increases of 35.65 MB RSS and 51.39 MB allocated memory. This is an open performance issue. No GPU or equivalent Tauri frame measurement was made for this case.

## Cross-layer projection after D17

The release probe timed core mutation or raw update application separately from CPU ink staging. It tracked rebuilt layer epochs, staged geometry bytes and the update size on each replica. Cases included pristine and routed tail appends, moves of a free stroke and a block, repeated move history and sixteen already-routed layers. The staging counters are simulated and exclude GPU execution and presentation. Timing varies with host load.

| Scenario | D17 local/remote rebuilt layers | D17 local/remote staged bytes | Component fallback local/remote rebuilt layers | Component fallback local/remote staged bytes |
|---|---:|---:|---:|---:|
| Move one stroke between two 100,000-stroke layers, 96 samples per stroke | 2 / 2 | 302,032,296 / 302,032,296 | 2 / 2 | 302,032,296 / 302,032,296 |
| Tail append after the preceding move | 0 / 2 | 1,512 / 302,033,808 | 0 / 2 | 1,512 / 302,033,808 |
| Move one stroke with sixteen already-routed layers | 16 / 16 | 3,485,568 / 3,485,568 | 2 / 2 | 435,696 / 435,696 |

The fallback-only run isolates the gain from avoiding unrelated route components. Run the incremental probe from this directory with `cargo run --offline --locked --release -- cross-layer > /tmp/cross-layer.csv`. It checks draw order by UUID on two peers and after reopen, and tracks an unrelated layer's epoch and staging.

| Scenario | Rebuilt layers per replica after D23 | Staged bytes per replica after D23 |
|---|---:|---:|
| Move one stroke between two 100,000-stroke layers at 96 samples per stroke | 0 | 1,512 |
| Move one block between the same two layers | 0 | 0 |
| Append after a move | 0 | 1,512 |
| Move one stroke with sixteen already-routed layers | 0 | 224 |

For the 100,000-stroke move, core took 0.083 ms locally and 0.070 ms remotely, followed by 0.009 ms CPU staging on each peer in one D23 observation. The D17 baseline took about 17 ms for core and 172–185 ms for CPU staging. In two 10,000-stroke layers, 242 moves and three appends grew the snapshot by 10,181 bytes after D23, compared with 19,608 bytes before the cleanup. Live markers are reclaimed independently of yrs history.

A separate allocator probe used two 100,000-stroke layers at 12 samples per stroke, with 200 distinct moves and 120 alternating moves of the owner's first stroke. Three fresh-process medians with two projected documents and no Ink buffers measured 92,079,184 bytes of Darwin live malloc before moves on both versions. After moves D18/D19 measured 95,307,760 / 95,290,544 bytes and after reopen 96,238,384 / 96,282,160. These include entire projected documents and allocator state. Actual GPU time remains unmeasured.

### Draft page placement layouts

The D30 scratch comparison used synthetic snapshots with 500 shared text-node slots and 10,000 or 100,000 placements. Both candidates stored the same two binary UUIDs, sticky position, gap settings, displacement and ordering, with either named atomic fields or a binary payload. Counts represent placement records without stroke geometry. Three-run medians on Apple Silicon follow. Load covers yrs decode and apply. Parse visits every placement and reads fields and the sticky position. These are prototype costs and exclude full semantic validation, page projection, layout and rendering.

| Placements | Layout | Snapshot bytes | Live malloc increase at load | Load ms | Parse ms |
|---|---|---:|---:|---:|---:|
| 10,000 | Binary | 1,147,212 | 4,849,440 | 3.419 | 0.429 |
| 10,000 | Atomic map | 1,988,956 | 16,209,440 | 8.420 | 3.034 |
| 100,000 | Binary | 11,384,173 | 46,469,152 | 32.657 | 13.858 |
| 100,000 | Atomic map | 19,875,917 | 160,069,152 | 83.535 | 58.310 |

An isolated UUID-to-owner hash index over 100,000 input UUIDs added 81,920 live malloc bytes for 1,000 entries and 4,341,760 for 100,000 entries in three fresh-process trials. Median mixed lookup cost was 6.148 ns at 1,000 entries and 8.141 ns at 100,000 entries. The index probe excludes yrs, incremental projection and the existing free-stroke index.

### Integrated binary page placement

A release probe inserted two-point strokes using `Document::add_anchored_stroke`, reopened a second replica, moved the middle stroke to another page and delivered the raw update. The expected UUID appeared once on the receiving page. Three process medians follow. Load includes yrs and document projection. Mutation timers exclude snapshot and delta encoding. The workload uses one text node per page and does not measure layout, GPU or mixed free/page moves.

| Strokes on the source page | Fill ms | Snapshot bytes | Load ms | Local reanchor ms | Remote reanchor ms | Delta bytes |
|---|---:|---:|---:|---:|---:|---:|
| 10,000 | 39.299 | 2,116,655 | 17.732 | 0.103 | 0.079 | 113 |
| 100,000 | 419.864 | 21,196,655 | 271.571 | 1.171 | 0.661 | 115 |

The same 100,000-stroke workload took about 4.34 seconds to reopen before the bulk projection stopped inserting unsorted page ink one stroke at a time. Ordinary cross-layer free-stroke probes still stage 1,512 bytes per replica for a large stroke move and routed tail append, and zero for a block move. Page-heavy cross-layer performance across the free/page boundary still requires D33.

### Phase 1 and Phase 2 regression run

With root admission and typed dependency enumeration in place, the release cross-layer probe at 100,000 long strokes staged 1,512 bytes for a stroke move and routed append, and zero bytes for a block move. The probe reported no layer rebuilds for those cases on either replica. The candidate matrix check passed. An independent 100,000-stroke release encoder run measured 56,027,501 snapshot bytes, 6.95 ms encode and 16.33 ms load, including root admission. Its ordinary append and delete deltas were 603 and 15 bytes. These host measurements cover CPU and staging only. Full frame and codec fidelity checks remain open.

### D49 and D57 sample fidelity

The synthetic release comparison used the same sample counts for both layouts. Packed geometry used 8 bytes per point. Full little-endian f32 position and pressure used 12. At 960,000 samples the payloads were 7,680,000 and 11,520,000 bytes. Maximum in-range position or radius error was 0.03125 world units. Median write and traversal timings were 1.645 and 0.418 ms for packed, and 1.070 and 0.287 ms for full floats. The timings omit source radius derivation, simplification, CRDT records, compression and rendering.

The packed coordinate at 150,000.5 saturated at 131,071.9375, and radius 100.25 saturated at 63.9375. A far-coordinate erasure and a large-radius erasure each missed against the packed result while hitting the full-precision footprint. D57 requires selecting the outlier representation before quantization. Decoded Tauri fixtures contained a two-point synthetic stroke and no recorded pressure traces. These trials cannot establish restyling fidelity or real-world sample distributions.

### Permanent ink conversion

Run `cargo run --release --offline --locked -- ink-conversion` from this directory. Three trials anchor the middle stroke of a 100,000-stroke, 96-points-per-stroke layer in a page on another layer, then unlink it. Both replicas preserve an unrelated layer's geometry epoch. Reload verifies the released UUID and paint order.

| Operation | Local median ms | Remote median ms | Delta bytes | Free-ink staged bytes per replica | Rebuilt layers |
|---|---:|---:|---:|---:|---:|
| Anchor | 0.153 | 0.079 | 140 | 0 | 0 |
| Release | 0.036 | 0.011 | 205 | 1,512 | 0 |

Times cover document projection. The separate cache timers and staged-byte counters cover the ordinary free ink buffer. The probe does not measure the transient page ink buffer, GPU time, same-layer release or cut-piece and page-home conversion costs.

D57 adds a sparse 16-byte-per-sample full-precision record on the outlier path; in-range data keeps its previous 8-byte records. The correctness regression cuts a 300,000-unit segment with a radius above the packed limit without expanding every virtual sample. Naga validated packed and full-precision ink and highlighter shader specializations and emitted Metal source. Measure device pixels, frame time and upload costs on a host with a GPU adapter before treating this as a rendering benchmark.

## Deep cuts, page-heavy and PDF-scale workloads

Results are under [Final measurements](#final-measurements). From this directory:

```sh
cargo build --release --offline --locked
target/release/canvas-matrix deep-cuts [trials] [depths] [layer-strokes] > /tmp/deep-cuts.csv
target/release/canvas-matrix page-heavy [trials] [PAGESxINKS_PER_PAGE,...] > /tmp/page-heavy.csv
target/release/canvas-matrix pdf-scale [trials] [PDFSxPAGESxINKS,...] > /tmp/pdf-scale.csv
```

Defaults are 3 trials, depths 1,8,64,256 in layers of 10,000 and 100,000 strokes, page sizes 10x100, 100x100 and 10x1000, and PDF sizes 4x10x40, 4x10x1000, 4x100x1000, 4x10x4000 and 4x100x4000. CSV rows are per-step medians. Each trial loads two fresh replicas from one snapshot, so later trials do not inherit history.

`local_ms` times the core mutation, `remote_ms` applying the raw update. The `ink_ms`, `rebuilt`, `staged` and `patched` columns cover the free-ink `Ink::sync` of every layer on each replica. `rebuilt` counts changed layer epochs. Page and PDF ink is outside that buffer; `local_attached_ms` times one `pdf_ink` plus `fallback_ink` call, which the view makes while preparing a frame. `load_ms` and `load_alloc_bytes` load the snapshot taken after the step. There is no GPU, layout or network work.

- deep-cuts: `nested` splits the rightmost piece of one stroke to the given depth, widening every other gap with an overlapping circle. `spread` cuts that many strokes one at a time. `sweep` cuts them all in one gesture. The last cut is measured, then undone, redone, and its rightmost fragment restyled, moved and deleted.
- page-heavy: `authored` ink is drawn onto pages, `converted` ink starts as free strokes and is anchored. Reanchor, release, precise erase, page deletion and its undo.
- pdf-scale: resize, page reorder, attach, release, precise erase, page removal, frame deletion and undo. The run fails if the resize or reorder update size depends on the ink count.

The first trial compares UUID locations, geometry and free-layer paint order between both peers and a reload, and rejects a second visible instance of a UUID. The `probe_undo_delete_page` step is the exception: it requires the peer to match the reload and prints on stderr how many UUIDs the undoing replica still draws differently. A nonzero count is a defect, not an accepted result.

## Final measurements

Taken on 22 December 2026 on an M4 Mac with nothing else running, release build of `6b96253`. The placement and density rows include the reorder fix described below. Medians of three runs unless noted. Times are CPU work in core; there is no GPU, layout, disk or network work. The earlier datasets in this folder are unchanged.

`run.py R 3`, against the R rows recorded for D5. R runs the core in use. Its D5 rows are the core after D4, which rewrote a stroke to move or recolour it and had no undo for free ink.

| 100,000 strokes | 12 samples, D5 | 12 samples, final | 96 samples, D5 | 96 samples, final |
|---|---:|---:|---:|---:|
| Snapshot bytes | 11,400,164 | 11,400,452 | 78,700,164 | 78,700,452 |
| Live memory MB | 32.2 | 37.9 | 176.3 | 182.0 |
| Load ms | 28.4 | 30.2 | 145.2 | 121.4 |
| Save ms | 2.17 | 1.69 | 6.60 | 5.69 |
| Append ms, local / remote | 0.016 / 0.012 | 0.015 / 0.022 | 0.023 / 0.017 | 0.021 / 0.028 |
| Move 100 strokes ms, local / remote | 1.09 / 0.10 | 0.21 / 0.19 | 3.96 / 0.23 | 0.37 / 0.37 |
| Recolour 100 strokes ms | 1.06 | 0.12 | 4.00 | 0.24 |

With half of the 100,000 long strokes moved and recoloured, the snapshot is 84.4 MB (78.7 before), live memory 231 MB (176) and load 240 ms (146). The original geometry now stays and the edits are stored beside it.

### Undo memory

`target/release/canvas-matrix history CASE COUNT` prints the case, the count, the bytes of memory the undo steps hold, the growth of the snapshot and the milliseconds to undo one step. The canvas holds 100,000 strokes.

| Case | Memory per step | Undo ms per step |
|---|---:|---:|
| draw, move, recolour, reorder | 450 bytes | 0.003 to 0.07 |
| cut | 450 bytes | 0.50 |
| delete | 610 bytes | 5.9 |
| draw, 10,000 steps | 489 bytes | 0.67 |
| move 10,000 strokes in one step | 640 bytes | 8.5 |
| delete 10,000 strokes in one step | 1.5 MB | 6.2 |

A deleted stroke is held until its step leaves the history. Undoing a deletion takes 6 ms for one stroke and for 10,000, because the layer is read again.

### Leftovers of erased pieces

`target/release/canvas-matrix leftovers PIECES` cuts a 10,000 stroke canvas, styles every piece on its own and then erases some. With 500 cuts the snapshot goes from 1,140,451 bytes to 2,435,463 after moving and recolouring all 10,500 pieces, about 113 bytes each, and to 2,628,463 after 1,000 of them are erased. Properties of erased pieces stay so that undo and a concurrent edit can bring them back. Accepted: the cost is bounded by the pieces that were styled.

### Markers

Moving one element in the stacking order of 100,000 strokes takes 17 µs locally and 16 µs remotely. The first final run measured 1.85 ms: planning a move had begun to collect every stroke of the layer, which only layers with imported strokes need. It now skips that.

| Strokes moved on their own, of 100,000 | Snapshot growth | Bulk edit ms | Next edit and projection ms |
|---:|---:|---:|---:|
| 1,000 | 0.14 MB | 4.1 | 2.1 |
| 10,000 | 1.39 MB | 72 | 2.5 |
| 50,000 | 6.93 MB | 1,479 | 13.7 |

The last row moves every second stroke by one step at once and holds about 56 MB. No command selects such a pattern in practice, and later edits stay fast. Accepted.

### Cuts, pages and PDFs

| Step | Local ms | Remote ms |
|---|---:|---:|
| Cut a stroke that already has 256 nested cuts, 100,000 strokes | 0.51 | 0.43 |
| Undo it / redo it | 0.50 / 0.48 | 0.38 / 0.36 |
| Cut 256 strokes in one gesture, 100,000 strokes | 4.1 | 2.6 |
| Move attached ink to another page, 10,000 attached | 0.30 | 0.23 |
| Release or precisely erase one attached stroke, 1,000 attached | 1.6 / 2.4 | 1.6 / 2.4 |
| The same, 10,000 attached to pages | 22 / 31 | 22 / 30 |
| Release or precisely erase one PDF annotation, 4,000 attached | 4.7 / 7.9 | 5.0 / 8.0 |
| Resize a PDF or reorder its pages, 4,000 attached | 0.01 / 0.02 | 1.2 / 1.2 |

Resizing a PDF writes 52 to 57 bytes and reordering its pages 150 to 155, whatever the ink count. Loading 10,000 strokes attached to pages takes 25 ms.

Open: releasing or cutting attached ink reads all attached ink of its layer again, about 3 µs each. At 10,000 that is two dropped frames. Reading only the changed strokes again would fix it and needs no change to the format.
