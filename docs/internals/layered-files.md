# Reading and writing layered files

[Editor internals](README.md)

PSD, PSB, layered TIFF, `.clip` and `.procreate` files all hold a stack of layers.
Each reader builds the same in-memory PSD model, and one importer turns that model
into a drawing. Limits, reports and cancellation are written once. The tables of what
maps to what are in [PSD and Clip Studio
interchange](../reference/psd-and-clip.md). This page covers how the pixels move in
bounded memory, and the features that the two sides compute differently.

## One layer at a time

<p align="center"><img src="../assets/engine/layered-files-stream.svg" width="880" alt="Reading takes one layer's bytes from the file, decodes its four planes, cuts a band of 256 rows into tiles and keeps the tiles that hold paint. Writing turns tiles into a band of at most 16 MiB, encodes the channels, appends them to the file and patches the layer's record."></p>

Twenty layers of 16,384 × 16,384 pixels are 20 GiB of 8-bit samples. PSD stores them
as whole planes per layer, and a drawing stores them as compressed [256 × 256
tiles](memory.md).

Opening a file reads its structure into memory. Each channel, and the merged image at
the end of the file, stays a range of the source: an offset and a length. The
importer decodes the planes of one layer, converts their rows into a band of 256 rows
in the drawing's color space, cuts the band into tiles, skips the tiles without paint
and compresses the rest. Then it moves to the next layer.

`.clip` and `.procreate` files already store tiles. They are decoded one row of tiles
at a time and re-encoded as PackBits rows, which costs a second decode later and
keeps their layers compressed inside the shared model. In a browser the whole file is
read into memory first, within the same budget.

Sizes in a file are checked before they decide an allocation:

```text
section or block   length ≤ bytes left in its parent
layer records      34 · count ≤ bytes left in the section
PackBits           decoded size ≤ 64 · encoded bytes
Deflate            reserve min(decoded size, 1032 · encoded bytes)
                   stop at decoded size + 1 MiB
```

64 and 1,032 are the largest expansions the two codecs can reach. A short file cannot
reserve memory for an image it does not contain. The rectangles in the layer records
then give the cost of the whole import before any layer is decoded:

```text
need = metadata + merged image + Σ tiles(layer and mask)
     + max over layers (decoded planes + one band)
```

Tiles count at their uncompressed size. A PSD that needs more than the memory budget
is refused at this point.

A layer that can't be decoded is skipped and listed in the import report. If the
layer section itself can't be parsed, the merged image opens as a single layer.

Export runs in the other direction. The layer records are written first with empty
rectangles and lengths. Then each layer is rendered if it needs to be, trimmed to its
paint, encoded in bands of at most 256 rows or 16 MiB, and appended. Its record is
overwritten in place, and its pixels are released before the next layer starts.
Building the complete file first would hold every encoded layer at once.

The merged image comes last in the file and is encoded first. Its transparency
decides the channel count in the header and the sign of the layer count.
8-bit channels use PackBits, deeper ones Deflate with prediction. A PSD ends at 2 GiB
or 30,000 pixels per side. An estimate of the encoded size picks PSB before the save
dialog opens, and the written length is checked again afterwards.

## Layers inside a TIFF

<p align="center"><img src="../assets/engine/layered-files-tiff.svg" width="880" alt="The bytes of a signature, a key, a length, a rectangle coordinate and pixel samples in a little-endian TIFF and in a PSD. The first four are reversed and the samples are the same."></p>

TIFF has no layers. Photoshop puts them in a private tag, 37724, next to an ordinary
flattened image, and a reader that ignores the tag loses them silently. After a
36-byte header string the tag holds the same blocks as the layer section of a PSD.
Image resources are in a second tag, 34377.

The layout follows the byte order of the TIFF. In a little-endian file every integer and double is reversed, and so is
every four-letter signature and key: `8BIM` becomes `MIB8`. Pixel samples stay
big-endian, while the row lengths in front of PackBits data follow the TIFF.

Four bytes can be an integer, two shorts, a key or two samples, and only the
structure tells which. A transcoder walks layer records, masks, descriptors, patterns
and the other known blocks field by field and writes the big-endian form. The output
has the same size as the input, and the lengths in the file stay correct. A block it
does not know keeps its bytes and its reversed signature, which marks it as unread.

Size, depth and color mode come from the ordinary TIFF tags, and the result goes to
the importer as a PSD without a merged image. The tag is read whole, at up to four
times its size in memory. When it doesn't fit, holds no layers, or has a layer that
can't be decoded, the TIFF opens as its flattened image.

## Gradients, curves and lookup tables

<p align="center"><img src="../assets/engine/layered-files-gradient.svg" width="880" alt="A smooth ramp between two stops runs below and then above the straight line, and 32 stops follow it. Through three unevenly spaced stops, two slope rules give two different curves. An exported stop has guard stops 1 and 64 steps to each side, which keep its corner sharp."></p>

A quarter of the way from 0 to 255, a classic gradient in a PSD is at 52 and a
straight line is at 64. Its smoothness setting eases the color through the stops.
Taking the stops as they are puts some gradient maps off by as much as 58 levels.

At full smoothness each channel is a cubic Hermite curve. The slope at a stop is the
mean of the slopes on both sides, with 0 outside the first and last stop, and each
piece is clamped to the range of its two ends:

```text
mᵢ   = (sᵢ₋₁ + sᵢ)/2             sᵢ = (cᵢ₊₁ − cᵢ)/(pᵢ₊₁ − pᵢ)
c(t) = 0.5t + 1.5t² − t³         two stops, 0 to 1
```

Our gradients are straight between stops and have at most 32 of them. The curve is
sampled at the 4,096 steps in which a PSD measures positions. Starting from the
file's stops, the step with the largest error in any channel becomes a stop, until
every sample is within 1/20 of a level or 32 stops are used. Stops on the line
between their neighbors are then removed. A black-to-white ramp takes all 32 and
stays within 0.08 of a level.

With unevenly spaced stops it is uncertain whether the mean is weighted by distance.
We use the plain mean and compute the weighted curve beside it. If the two differ by
more than half a level, or the fit misses by that much, a gradient fill keeps the
pixels stored in the file and does not become live. A gradient map has no stored
pixels. It is imported anyway and reported as a close match.

A midpoint *m* bends one segment by an exponent that takes *m* to ½, with *m* kept
between 0.05 and 0.95. Fills with midpoints also keep their stored pixels.

```text
u′ = u^(ln ½ / ln m)
```

Export has the opposite problem, because full smoothness would ease our straight
segments. It adds guard stops 1 and 64 steps to each side of every stop, on our line.
A guard and its two neighbors are collinear, which makes its slope the slope of the
line and the Hermite piece between two guards straight. On import, a gradient that
this rule reproduces exactly gets its original stops back.

The tone curve of a `.clip` file is a quadratic B-spline, built like the [pressure
graphs](brush-import.md#response-curves) of its brushes. A filter needs *y* for a
given *x*. Each piece, with handles P₀, P₁ and P₂, is inverted in closed form:

```text
a = x₀ − 2x₁ + x₂     b = x₁ − x₀
t = (x − x₀)/(b + √(b² + a(x − x₀)))
```

The usual form of the root divides by *a*, which is 0 for evenly spaced handles. This
one stays finite. The result is an 8-bit table of 256 entries, and our curve goes
through 32 of them.

A `.3dl` lookup table lists its entries with blue changing fastest, ours with red. It
has no field for its scale, and the largest entry decides between 1, 1,023, 4,095 and
65,535. A dark 12-bit table that never passes 1,023 is read as 10-bit. If its first
line spaces the grid unevenly, the table is resampled with trilinear interpolation
onto an even grid of 33 to 65 points per side. A `.look` file holds 32-bit floats as
hexadecimal text, already in our order.

## The white matte

<p align="center"><img src="../assets/engine/layered-files-matte.svg" width="880" alt="Left, the recovered color against the stored value for opacities of 1, one half and one tenth, with steeper lines at lower opacity. Right, stored values of one color against opacity. With a matte they stay above the line s = 1 − α, and without one they cross below it."></p>

Layers store their colors unmixed. The merged image of a PSD is mixed with white
where it is transparent. With *s* the stored value and α the opacity, both on the
encoded scale:

```text
s = αc + 1 − α
c = (s − 1 + α)/α
```

One stored level becomes 1/α levels, 10 of them at 10% opacity. A soft edge recovered
this way is coarser than the same edge in a layer.

Other programs write merged images without the matte, and no field in the file says
which kind it is. Removing a matte that isn't there darkens every soft edge: a value
of 80 can become 32. For 8-bit RGB the pixels decide, and other depths and color
modes are taken as matted. White showing through makes *s* at least 1 − α. One partly
transparent pixel below that, with a margin of two levels, proves that there is no
matte.

A light image can pass this test without a matte. If the file also lacks the version
record that Photoshop writes, partly transparent pixels next to opaque ones are
compared with those neighbors, both as stored and with the matte removed, and the
smaller total error wins. With fewer than 16 such pixels the matte is assumed.

A `.procreate` tile stores premultiplied color *p* = α*c*. Its layers are divided by
α, and its merged image needs only *s* = *p* + 1 − α to match a PSD.

## Features without an equivalent

<p align="center"><img src="../assets/engine/layered-files-runs.svg" width="880" alt="In the file, paint, an adjustment and more paint are clipped to a Multiply base at 60%. In the drawing, an isolated group with Multiply at 60% holds the adjustment, the lower paint and the base at Normal and 100%, and the upper paint is clipped to the group."></p>

A PSD can clip an adjustment layer to the layer below. An adjustment in our stack
changes everything under it in its [group](composition.md) and can't be clipped.

The base and the members below the adjustment move into an isolated group with the
adjustment on top. The group starts from transparent, and the adjustment sees only
the run. The base's blend mode, opacity and visibility move to the group and the base
becomes Normal at 100%, because the run has to be complete before it blends with the
layers below it. Members above the adjustment clip to the group. A second adjustment
in the run wraps the group again.

A layer the engine can't build leaves a gap that matters when others are clipped to
it. Left alone, they would clip to the next layer down and paint in the wrong shape.
A skipped base stays in the list as an empty entry, and its clipped layers are
imported hidden.

Other features are tried in order: a live version, then the pixels stored in the
file, then nothing. Text becomes live text if its data can be read. Smart objects,
3D layers and video use their stored pixels. Whatever changes or is left out gets a
line in the report.

On export, a filter that PSD lacks and that affects the layers below it can't be
saved as the pixels of one layer. Its result becomes a pixel layer. The layers it
replaced stay in a hidden group, where they can still be edited and don't draw twice.

## Where the code is

| Part | File |
| --- | --- |
| Importer, clipping runs, fallbacks | [import.rs](../../crates/layer-psd/src/import.rs) |
| Limits and the memory estimate | [limits.rs](../../crates/layer-psd/src/limits.rs) |
| Planes to tiles, white matte | [pixels.rs](../../crates/layer-psd/src/pixels.rs) |
| Gradients, curves, lookup tables | [adjustments.rs](../../crates/layer-psd/src/adjustments.rs) |
| Layered TIFF | [tiff_layered.rs](../../crates/layer-psd/src/tiff_layered.rs), [transcode.rs](../../crates/psd-format/src/tiff/transcode.rs) |
| `.clip` and `.procreate` readers | [clip/map.rs](../../crates/layer-psd/src/clip/map.rs), [procreate/map.rs](../../crates/layer-psd/src/procreate/map.rs) |
| Byte ranges, codecs, streamed writing | [lazy.rs](../../crates/psd-format/src/lazy.rs), [compression.rs](../../crates/psd-format/src/compression.rs), [file.rs](../../crates/psd-format/src/file.rs) |
| Export | [export.rs](../../crates/layer-psd/src/export.rs), [export_report.rs](../../crates/layer-psd/src/export_report.rs) |
