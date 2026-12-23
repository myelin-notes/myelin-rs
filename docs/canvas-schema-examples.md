# Canvas storage examples

Worked byte layouts for the [canvas storage contract](canvas-schema.md), written by hand from its text and read back by the implementation. Whole documents with the values a reader must show are in `crates/core/tests/fixtures/canvas-v1`. UUIDs ending in `a000` and similar are readable placeholders; real ones are version 4.

## Layer or element marker (33 bytes)

```
   0  01                                               tag
   1  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  element UUID
  17  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 01  placement token
```

## Packed stroke record in `strokes`: UUID, then (0, 0) to (100, 0), radius 2, palette 1 (32 bytes)

```
   0  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 31  stroke UUID
  16  00 00 00 08                                      x 0 | radius 32/16 << 22
  20  00 00 40 00                                      y 0 | palette 1 << 22
  24  40 06 00 08                                      x 1600/16 | radius << 22
  28  00 00 40 40                                      y 0 | palette 1 << 22 | connected << 30
```

## Packed body that begins with the wide prefix (32 bytes)

```
   0  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 31  stroke UUID
  16  49 4b 57 01                                      same four bytes as the wide prefix: x 95412.5625, radius 0.3125
  20  00 00 40 00                                      y 0 | palette 1
  24  59 4b 57 01                                      x 95413.5625, radius 0.3125
  28  00 00 40 40                                      y 0 | palette 1 | connected
```

Core reads `[([95412.56, 0.0, 0.3125], 1, false), ([95413.56, 0.0, 0.3125], 1, true)]`. Only the length, 8n and not 4 + 16n, tells the two apart.

## Wide stroke record (52 bytes)

```
   0  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 31  stroke UUID
  16  49 4b 57 01                                      wide prefix
  20  00 24 74 49 00 00 a0 40 00 00 00 40              x 1000000, y 5, radius 2
  32  01 00 00 00                                      palette 1
  36  40 2a 74 49 00 00 a0 40 00 00 00 40              x 1000100, y 5, radius 2
  48  01 01 00 00                                      palette 1, connected
```

## Pen record with pressure and two samples (63 bytes)

```
   0  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 31  stroke UUID
  16  49 4b 53                                         IKS
  19  01                                               codec version
  20  01                                               pipeline version
  21  01                                               flags
  22  00                                               zero
  23  80                                               record mark
  24  00 00 a0 40                                      width 5
  28  00 00 80 40                                      streamline 4
  32  00 00 c0 3f                                      zoom 1.5
  36  10                                               centreline length
  37  00 00 00 08 00 00 40 00 40 06 00 08 00 00 40 40  packed centreline (0, 0) to (100, 0)
  53  02                                               sample count
  54  00 00 80 08                                      x 0, y 0, pressure 512: zigzag 0, 0, 1024
  58  80 64 00 ff 07                                   x +6400 (100 units), y 0, pressure -512: zigzag 12800, 0, 1023
```

## Pen record with a scale, no samples (58 bytes)

```
   0  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 31  stroke UUID
  16  49 4b 53                                         IKS
  19  01                                               codec version
  20  01                                               pipeline version
  21  04                                               flags
  22  00                                               zero
  23  80                                               record mark
  24  00 00 a0 40                                      width 5
  28  00 00 80 40                                      streamline 4
  32  00 00 c0 3f                                      zoom 1.5
  36  00 00 00 40                                      scale 2
  40  10                                               centreline length
  41  00 00 00 08 00 00 40 00 40 06 00 08 00 00 40 40  packed centreline (0, 0) to (100, 0)
  57  00                                               sample count
```

## Pen record with a map (mirrored in x, twice as tall), samples (79 bytes)

```
   0  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 31  stroke UUID
  16  49 4b 53                                         IKS
  19  01                                               codec version
  20  01                                               pipeline version
  21  09                                               flags
  22  00                                               zero
  23  80                                               record mark
  24  00 00 a0 40                                      width 5
  28  00 00 80 40                                      streamline 4
  32  00 00 c0 3f                                      zoom 1.5
  36  00 00 80 bf 00 00 00 00                          map: image of the x axis (-1, 0)
  44  00 00 00 00 00 00 00 40                          map: image of the y axis (0, 2)
  52  10                                               centreline length
  53  00 00 00 08 00 00 40 00 40 06 00 08 00 00 40 40  packed centreline (0, 0) to (100, 0)
  69  02                                               sample count
  70  00 00 80 08                                      x 0, y 0, pressure 512: zigzag 0, 0, 1024
  74  80 64 00 ff 07                                   x +6400 (100 units), y 0, pressure -512: zigzag 12800, 0, 1023
```

Scale is sqrt(2), so core draws radius 0.375 from 2 × sqrt(2) × 5 / 40, rounded to 1/16.

## Pen record, dashed (54 bytes)

```
   0  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 31  stroke UUID
  16  49 4b 53                                         IKS
  19  01                                               codec version
  20  01                                               pipeline version
  21  02                                               flags
  22  00                                               zero
  23  80                                               record mark
  24  00 00 a0 40                                      width 5
  28  00 00 80 40                                      streamline 4
  32  00 00 c0 3f                                      zoom 1.5
  36  10                                               centreline length
  37  00 00 00 08 00 00 40 00 40 06 00 08 00 00 40 40  packed centreline (0, 0) to (100, 0)
  53  00                                               sample count
```

## Route, 48 bytes (48 bytes)

```
   0  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  owning bucket
  16  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  previous layer
  32  00 00 00 00 00 00 00 00 00 00 00 00 00 00 b0 00  destination
```

Core shows the stroke in the destination layer.

## Free conversion, 60 bytes (60 bytes)

```
   0  03 01 00 00                                      tag, version, flags, zero
   4  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  route
  20  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  
  36  00 00 00 00 00 00 00 00 00 00 00 00 00 00 b0 00  
  52  00 00 e0 40 00 00 00 41                          offset (7, 8)
```

Core shows: `layer b000: 112233445546778899aabbccddee31 [7.0, 8.0, 2.0] 1`

## Free conversion with a scale, 64 bytes (64 bytes)

```
   0  03 01 02 00                                      tag, version, flags, zero
   4  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  route
  20  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  
  36  00 00 00 00 00 00 00 00 00 00 00 00 00 00 b0 00  
  52  00 00 e0 40 00 00 00 41                          offset (7, 8)
  60  00 00 40 40                                      scale 3
```

Core shows: `layer b000: 112233445546778899aabbccddee31 [7.0, 8.0, 6.0] 1`

## Page placement at a node (78 bytes)

```
   0  02 01 00 00                                      tag, version, flags, zero
   4  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 01  page
  20  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  previous location
  36  00 00 a0 40 00 00 c0 40                          displacement (5, 6)
  44  00 00 d2 42 00 00 d4 42                          fallback (105, 106)
  52  00 00 00 00                                      reserved distance
  56  00 00 00 00                                      insertion order
  60  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 41  node, or zero
  76  00 00                                            position length
```

## Page placement with a scale (flag 4) (82 bytes)

```
   0  02 01 04 00                                      tag, version, flags, zero
   4  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 01  page
  20  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  previous location
  36  00 00 a0 40 00 00 c0 40                          displacement (5, 6)
  44  00 00 d2 42 00 00 d4 42                          fallback (105, 106)
  52  00 00 00 00                                      reserved distance
  56  00 00 00 00                                      insertion order
  60  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 41  node, or zero
  76  00 00                                            position length
  78  00 00 00 40                                      scale 2
```

Core: bounds [1.0, 2.0, 209.0, 10.0], twice the size.

## Page placement: reserves space, previous page, scale and shared gap (flags 1, 2, 4, 16) (102 bytes)

```
   0  02 01 17 00                                      tag, version, flags, zero
   4  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 01  page
  20  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 01  previous location
  36  00 00 a0 40 00 00 c0 40                          displacement (5, 6)
  44  00 00 d2 42 00 00 d4 42                          fallback (105, 106)
  52  00 00 80 40                                      reserved distance
  56  00 00 00 00                                      insertion order
  60  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 41  node, or zero
  76  00 00                                            position length
  78  00 00 00 40                                      scale 2
  82  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 51  gap UUID
  98  00 00 20 42                                      gap height 40
```

## Page placement at a trailing boundary (flag 8) (78 bytes)

```
   0  02 01 08 00                                      tag, version, flags, zero
   4  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 01  page
  20  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  previous location
  36  00 00 a0 40 00 00 c0 40                          displacement (5, 6)
  44  00 00 d2 42 00 00 d4 42                          fallback (105, 106)
  52  00 00 00 00                                      reserved distance
  56  00 00 00 00                                      insertion order
  60  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 41  node, or zero
  76  00 00                                            position length
```

Positions below name item (client 7, clock 45) of this run; the clock depends on the document.

## Position before an item (association After) (4 bytes)

```
   0  00                                               relative item
   1  07                                               client 7
   2  2d                                               clock
   3  00                                               association
```

## Position after an item (association Before) (4 bytes)

```
   0  00                                               relative item
   1  07                                               client 7
   2  2c                                               clock
   3  41                                               association
```

## Page placement whose node is gone, held by its position (82 bytes)

```
   0  02 01 00 00                                      tag, version, flags, zero
   4  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 01  page
  20  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  previous location
  36  00 00 a0 40 00 00 c0 40                          displacement (5, 6)
  44  00 00 d2 42 00 00 d4 42                          fallback (105, 106)
  52  00 00 00 00                                      reserved distance
  56  00 00 00 00                                      insertion order
  60  00 00 00 00 00 00 00 00 00 00 00 00 00 00 de ad  node, or zero
  76  04 00                                            position length
  78  00 07 2d 00                                      position
```

Core puts it before node index [1] of three.

## PDF placement (76 bytes)

```
   0  03 01 00 00                                      tag, version, flags, zero
   4  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 11  PDF frame
  20  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 21  page
  36  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  previous location
  52  00 00 a0 40 00 00 c0 40                          displacement (5, 6) in points
  60  00 00 80 3f                                      reference scale
  64  00 00 d2 42 00 00 d4 42                          fallback (105, 106)
  72  00 00 80 3f                                      fallback scale 1
```

## PDF placement, scaled: reference scale 0.5 on a PDF shown at 1, previous location a page (flag 1) (76 bytes)

```
   0  03 01 01 00                                      tag, version, flags, zero
   4  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 11  PDF frame
  20  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 21  page
  36  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 01  previous location
  52  00 00 a0 40 00 00 c0 40                          displacement (5, 6) in points
  60  00 00 00 3f                                      reference scale
  64  00 00 d2 42 00 00 d4 42                          fallback (105, 106)
  72  00 00 80 3f                                      fallback scale 1
```

Core shows it at world bounds [101.0, 102.0, 309.0, 110.0]: twice the size, from 105 - 4.

## `anchorTarget` in text, reserving space (57 bytes)

```
   0  01 01 01                                         kind, version, flags
   3  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 01  page
  19  00 00 a0 40 00 00 c0 40                          displacement (5, 6)
  27  00 00 d2 42 00 00 d4 42                          fallback (105, 106)
  35  00 00 80 40                                      reserved gap 4
  39  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 41  node
  55  00 00                                            position length
```

## `anchorTarget` in text with a shared gap, trailing (flags 1, 2, 4) (77 bytes)

```
   0  01 01 07                                         kind, version, flags
   3  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 01  page
  19  00 00 a0 40 00 00 c0 40                          displacement (5, 6)
  27  00 00 d2 42 00 00 d4 42                          fallback (105, 106)
  35  00 00 80 40                                      reserved gap 4
  39  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 41  node
  55  00 00                                            position length
  57  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 51  gap UUID
  73  00 00 20 42                                      gap height 40
```

## `anchorTarget` on a PDF page (62 bytes)

```
   0  02 01                                            kind, version
   2  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 11  PDF frame
  18  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 21  page
  34  00 00 a0 40 00 00 c0 40                          point (5, 6)
  42  00 00 80 3f                                      reference scale 1
  46  00 00 d2 42 00 00 d4 42 00 00 a0 41 00 00 a0 41  world x, y, w, h
```

Core shows the block at `[105.0, 106.0, 20.0, 20.0]`. The one scale stands for both axes. If the PDF later gets `transformScale` (2, 0.5), the block is 40 wide and 10 high.

## `anchorTarget` on a PDF page shown at (2, 0.5) (66 bytes)

```
   0  02 01                                            kind, version
   2  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 11  PDF frame
  18  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 21  page
  34  00 00 a0 40 00 00 c0 40                          point (5, 6)
  42  00 00 00 40                                      reference scale of x 2
  46  00 00 d2 42 00 00 d4 42 00 00 a0 41 00 00 a0 41  world x, y, w, h
  62  00 00 00 3f                                      reference scale of y 0.5
```

On a PDF at (0, 0) with `transformScale` (2, 0.5) the block shows at `[10, 3, 20, 20]`, and after a change to (0.5, 3) at `[2.5, 18, 5, 120]`, as in golden document 23.

## Text spot, after the position or shared gap of an anchor (9 bytes)

```
   0  00 00 d0 41                                      the line was 26 below the node's top
   4  00                                               a character or embed
   5  ac 02                                            client 300
   7  05                                               clock 5
   8  00                                               After
```

For the end of a text, byte 4 is `02` and the ID is that of the Y.Text. If the character's line is now 78 below the node's top, the element shows 78 − 26 = 52 lower than its displacement from that top. Golden document 24 has both forms.

## `transformTranslation` or `transformScale` (3, -2) (8 bytes)

```
   0  00 00 40 40 00 00 00 c0                          two f32
```

## Media reference (45 bytes)

```
   0  4d 59 45 4c 49 4e 2d 4d 45 44 49 41              MYELIN-MEDIA
  12  01                                               version
  13  07 07 07 07 07 07 07 07 07 07 07 07 07 07 07 07  SHA-256 digest
  29  07 07 07 07 07 07 07 07 07 07 07 07 07 07 07 07  
```

## Page record inside `pdfSource` (24 bytes)

```
   0  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 21  page UUID
  16  00 00 c8 42 00 00 c8 42                          width 100, height 100 in points
```

## Blank page home in `pdfOrder.blanks` (24 bytes)

```
   0  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 21  first original page UUID of this source
  16  00 00 48 42 00 00 70 42                          width 50, height 60 in points
```

## PDF page marker in `pdfOrder.markers` (49 bytes)

```
   0  01                                               tag
   1  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 22  page UUID
  17  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 23  placement token
  33  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 21  shows before this original page, zero for the tail
```


## Cut entry in `strokeCuts`, an atomic map under a fresh operation UUID

`source`: `00112233-4455-4677-8899-aabbccddee31/ee8857651b3c2d44a11d5066d1f25865837c846452e25e973c2837028fa9da18`, the SHA-256 of the 16 packed bytes above. A 100-unit line has 51 samples, 0 to 50.

## `gaps`: samples 10 to 19 (16 bytes)

```
   0  0a 00 00 00 00 00 00 00                          start
   8  14 00 00 00 00 00 00 00                          exclusive end
```

## `starts`: a new piece from sample 20 (24 bytes)

```
   0  14 00 00 00 00 00 00 00                          sample
   8  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 61  piece UUID
```

## `parent` (16 bytes)

```
   0  00 11 22 33 44 55 46 77 88 99 aa bb cc dd ee 31  UUID of the piece that was cut
```

## `offset`, also a `strokeOffsets` value (8 bytes)

```
   0  00 00 80 40 00 00 00 c0                          (4, -2)
```

Core shows the pieces (x from, x to, y, palette) `(0.0, 18.0, 0.0, 1)` and `(44.0, 104.0, -2.0, 6)`.

A `strokeGeometry` key for the second piece is `00112233-4455-4677-8899-aabbccddee61/00112233-4455-4677-8899-aabbccddee31/ee8857651b3c2d44a11d5066d1f25865837c846452e25e973c2837028fa9da18`.

## Hashed for a cell's text (client and clock of this run) (59 bytes)

```
   0  6d 79 65 6c 69 6e 2d 63 65 6c 6c                 `myelin-cell`
  11  07 00 00 00 00 00 00 00                          client of the row record's item
  19  16 00 00 00                                      its clock
  23  30 30 30 30 30 30 30 30 2d 30 30 30 30 2d 30 30  column key
  39  30 30 2d 30 30 30 30 2d 30 30 30 30 30 30 30 30  
  55  30 30 63 31                                      
```

The text item's client is the first 8 digest bytes as a little-endian u64, shifted right by 11: `1249415143106872`. Core wrote its cell text under that client.

## Shared gap UUID (16 bytes)

```
   0  07 62 58 43 05 3a c1 a0 36 90 bb cf 32 b7 20 7c  first 16 bytes of SHA-256 over the 16 UUID bytes and the 78 bytes of the parent's placement (flag 1, otherwise as the first page placement above, reserved distance 4)
```

## Delta: client 300 routes a block to another layer (107 bytes)

```
   0  01                                               one client
   1  01                                               one item
   2  ac 02                                            client 300
   4  00                                               clock 0
   5  23                                               binary item (3) with a map key (0x20), no neighbours
   6  01                                               parent is a root
   7  0c 64 65 73 74 69 6e 61 74 69 6f 6e 73           root name
  20  24 30 30 31 31 32 32 33 33 2d 34 34 35 35 2d 34  key
  36  36 37 37 2d 38 38 39 39 2d 61 61 62 62 63 63 64  
  52  64 65 65 39 39                                   
  57  30                                               48 bytes follow
  58  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  route
  74  00 00 00 00 00 00 00 00 00 00 00 00 00 00 a0 00  
  90  00 00 00 00 00 00 00 00 00 00 00 00 00 00 b0 00  
 106  00                                               no deletions
```

## Delta: the same item is deleted (7 bytes)

```
   0  00                                               no items
   1  01                                               one client with deletions
   2  ac 02                                            client 300
   4  01                                               one range
   5  00                                               from clock 0
   6  01                                               one item
```

## Widget block, an entry in a bucket's `blocks`

| Key | Value |
|---|---|
| `kind` | `"widget"` |
| `x`, `y`, `w`, `h` | 0, 0, 640, 416 |
| `html` | `"<title>Zähler 数 🧮</title>\r\n<script>myelin.setState(1)</script>\n"` |
| `state` | `"{\"pages\":10,\"é\":[null]}"`, a string holding JSON |
| `auto_size` | true |

Golden document 22 holds this widget as `…0041`, beside widgets without the optional keys, with a null, empty, `null` and malformed `state`, and with keys of the wrong type.

## Delta: that widget saves the state `[1]` (19 bytes)

```
   0  01                                               one client
   1  01                                               one item
   2  ac 02                                            client 300
   4  00                                               clock 0
   5  a8                                               value item (8) with a map key (0x20) after a left neighbour (0x80)
   6  07 14                                            the neighbour, client 7 clock 20: the old `state`, which gives map and key
   8  01                                               one value
   9  77 03 5b 31 5d                                   string `[1]`
  14  01                                               one client with deletions
  15  07 01 14 01                                      client 7, one range, from clock 20, one item
```

The HTML is not sent again.

## Empty document (10 bytes)

```
   0  4d 59 45 4c 49 4e                                MYELIN
   6  01                                               major version
   7  01                                               update-v1
   8  00 00                                            no items, no deletions
```

## Metadata branch, written by client 0 (48 bytes)

```
   0  01 03 00 00                                      one client, three items, client 0, clock 0
   4  27                                               type item (7) with a map key (0x20)
   5  01                                               parent is a root
   6  06 6c 61 79 65 72 73                             root name
  13  09 5f 6d 65 74 61 64 61 74 61                    key
  23  01                                               Y.Map
  24  27 00                                            item 1: the same, parent is an item
  26  00 00                                            parent (client 0, clock 0)
  28  05 73 74 79 6c 65                                key
  34  01                                               Y.Map
  35  27 00                                            item 2
  37  00 00                                            parent (client 0, clock 0)
  39  06 63 6f 6c 6f 72 73                             key
  46  01                                               Y.Map
  47  00                                               no deletions
```
