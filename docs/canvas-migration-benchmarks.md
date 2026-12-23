# Canvas migration benchmarks

Apple M4, 32 GB, macOS 25.6, release build, 2026-12-23. Every document is synthetic and made by `crates/migrate/examples/measure.rs`.

```
cargo run --release -p migrate --example measure -- make <workload> <n> <directory>
cargo run --release -p migrate --example measure -- stages <directory>
/usr/bin/time -l target/release/migrate convert <directory> --out <new directory>
```

## Whole tool

One document per repository. The time covers reading, conversion, validation and writing to disk. Sizes include media.

| Workload | Time | Peak memory | Source | Result |
|---|---|---|---|---|
| 1,000 strokes of 60 points | 0.13 s | 28 MB | 1.8 MB | 0.7 MB |
| 10,000 strokes | 0.31 s | 236 MB | 18 MB | 7 MB |
| 100,000 strokes | 2.7 s | 2.3 GB | 179 MB | 73 MB |
| 100 pages | 0.34 s | 150 MB | 2.6 MB | 4.1 MB |
| 1,000 pages | 3.1 s | 1.5 GB | 27 MB | 42 MB |
| One page of 10,000 sentences | 0.13 s | 120 MB | 1.0 MB | 1.3 MB |
| One page of 100,000 sentences | 0.90 s | 0.9 GB | 10 MB | 13 MB |
| One table of 500 rows | 0.12 s | 110 MB | 0.6 MB | 0.8 MB |
| One table of 5,000 rows | 0.90 s | 1.3 GB | 5.7 MB | 7.9 MB |
| 1,000 strokes attached to text | 0.12 s | 57 MB | 2.2 MB | 1.3 MB |
| 10,000 strokes attached to text | 0.48 s | 289 MB | 20 MB | 9 MB |
| 100 images of about 1 MB | 2.0 s | 11 MB | 94 MB | 94 MB |
| 10 PDFs of 10 MB | 0.70 s | 18 MB | 103 MB | 103 MB |
| 20 recordings of 5 MB | 0.82 s | 26 MB | 103 MB | 103 MB |
| 500 widgets | 0.14 s | 176 MB | 27 MB | 27 MB |

## Steps

Milliseconds. "Open" is `Document::load` on the result, which the Rust app does anyway.

| Workload | Decode | Convert | Validate | Open |
|---|---|---|---|---|
| 1,000 pages | 144 | 909 | 1,664 | 628 |
| 100,000 sentences | 42 | 227 | 453 | 185 |
| 5,000 table rows | 50 | 327 | 399 | 67 |
| 10,000 attached strokes | 40 | 161 | 181 | 34 |

## Reading the numbers

- Time and memory grow in line with the document for every workload.
- Memory is about 13 times the source for ink, 60 to 120 times for text and up to 230 times for tables. A note with 1 MB of text needs about 120 MB, which matters on phones. Media are streamed, so their size does not count.
- Text grows by about half, because version 1 stores a UUID and a marker for every paragraph. Ink shrinks to about 40%.
- A converted copy needs free space for the result and all its media. Media are copied, not linked. A file used by several elements or notes is written once.
- Converting documents one after another in one process keeps the peak at that of the largest one.

## Found and fixed

Writing a paragraph walked its text again for every change of formatting, so a paragraph of 10,000 formatted runs took 2.4 s and one of 100,000 did not finish in 20 s. They now take 31 ms and 310 ms. The fix is in `write_frag`, so pasting into the Rust app gains it too. `crates/core/tests/text_runs.rs` checks that the stored bytes did not change.

Strokes attached inside one table read the whole table again for each stroke, so 8,000 took 7.9 s to convert. The import now reads each table once: 2,000 take 41 ms and 8,000 take 158 ms.

## Not measured

Phones and tablets, Windows and Linux, slow disks, and real documents.
