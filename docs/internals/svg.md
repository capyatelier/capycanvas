# SVG import and export

[Editor internals](README.md)

An SVG file is a tree of styles, references and nested coordinate systems. A
renderer only has to turn it into pixels. An import has to turn it into things a
person can edit: [paths](vectors.md) in canvas coordinates, [text](text.md) that
can be retyped, and image layers. Where the two models differ, the importer
decides element by element what survives as geometry and what becomes pixels.

## Pixels for one part, paths for the rest

<p align="center"><img src="../assets/engine/svg-parts.svg" width="880" alt="A group of five shapes, the third with a filter. The third is copied into a small document, rendered at canvas size and cropped to a picture. The shapes before and after it become two vector layers, each with its own copy of the group."></p>

A vector layer has no filters, soft masks or pattern fills. One blurred shape in
a drawing of 1,000 paths shouldn't cost the other 999, so the importer walks the
resolved tree in paint order and makes the decision for each element. When one
needs pixels, the vector layer built so far is closed, the element becomes an
image layer, and a new vector layer takes what follows. Groups that are open at
that point end in the first layer and begin again in the next.

An image layer can't sit inside a group of a vector layer. It takes the product
of the open groups' opacities, and their clips are multiplied into its alpha as
antialiased 8-bit masks. A translucent group that was split this way is no
longer composited as a unit: where the picture overlaps a path of the same
group, both show through.

The pixels come from [resvg](https://github.com/linebender/resvg), which never
sees the whole file. Each part gets a document of its own, assembled from the
source text:

```text
<svg>     the size of the canvas
  style   every CSS rule of the file
  defs    what the part refers to, and what that refers to
  g       transform = M, style = the inherited properties
    …     the bytes of the part
```

*M* is the product of all transforms above the part, through `viewBox` and
`use`. The references are collected with a worklist over `url()` and `href`, in
attributes and in the rules that match. Each target is wrapped in the style it
inherits at its own place in the file, because a mask can get its fill from a
group around it. The target of a `use` gets none, since it inherits from the
`use`.

The result is cropped to its ink and stored in 8-bit sRGB. Every part costs a
render of the full canvas, at most 4,096 px along the longer side, however small
the part is. If that render fails, the effect is dropped and the shapes stay
editable. The import report names every such loss.

A mask that holds only opaque white shapes without strokes is equal to a clip. It
is converted to one and needs no pixels.

### Two readers of one file

Paths come from our own reader, parts from resvg's, and both have to agree. Where
ours goes beyond resvg, it passes the result on as SVG text:

- resvg's CSS parser gives up on a rule that declares a `--name`, and it doesn't
  know `:root`. We split the rules ourselves and use that parser only for
  selectors. The rules copied into a part have no variables left, and `var()` is
  already replaced.
- `transform-box: fill-box` turns an element around a point of its own box. The
  box depends on its children, including composed text. Before the import, a pass
  over the file measures these boxes and writes each origin into the source as a
  point in pixels.
- resvg is built without its text support. The [text engine](text.md) shapes the
  letters of a part and replaces them with outlines first, so a blurred word has
  the same letters as an editable one.

## The area a filter needs

<p align="center"><img src="../assets/engine/svg-effect.svg" width="880" alt="The canvas, the smallest box around it in the turned coordinates of the group, that box grown by four standard deviations of the blur, and the much larger area the file asks for."></p>

A filter states the region *R* it is computed in, and drawing programs state it
generously. One writes a region ten times the size of the shape for every
shadow. resvg computes up to five canvas sizes in each direction, which for a
canvas of 1,200 × 1,050 is 31 million pixels in every buffer of every filter.

Only the pixels that can reach the canvas matter. The importer walks resvg's
parsed tree from the root and carries the visible rectangle *V* along in local
coordinates:

```text
V ← canvas ± 2 px
V ← bounds(T⁻¹ V)          entering a group with transform T
V ← V ± Σ rᵢ               if it has filters, over all their steps i
A = R ∩ V                  replaces R if it has less than half the area
```

The reach *r* of a step is how far it can move color:

| Step | Reach |
| --- | --- |
| Gaussian blur | 4σ on each axis |
| Drop shadow | 4σ plus its offset |
| Offset | \|dx\|, \|dy\| |
| Dilate, erode | Radius |
| Displacement | Half the scale |
| Color, blend, composite, light | 0 |

Convolution, tiling, images and stitched noise have no reach here, and a group
that uses one keeps the regions as stated, for itself and everything inside. So
do the contents of patterns and masks. Steps on parallel branches are added too,
which makes *A* larger than needed but never too small.

*A* is written back into the part's text and parsed again. A step that states
only some of its own sides takes the rest from the filter's region. It gets the
original sides written out, or shrinking the region would move its result.

## Text that can be retyped

<p align="center"><img src="../assets/engine/svg-text.svg" width="880" alt="Letters at the natural positions of the font above the positions stated in the file. The raw differences stay offset after a moved letter. With earlier kerns subtracted, only two letters differ, both by less than half an em."></p>

Many programs save laid-out text as one *x* per letter. Keeping those numbers
reproduces the picture, but the text falls apart at the first typed letter. The
importer looks for the settings that would produce the same positions.

It composes the words without the list, in the same font, and compares each
letter's natural position *nᵢ* with the stated *xᵢ*. A moved letter carries all
later ones with it, which is why the kerns *k* found so far are subtracted:

```text
δᵢ = xᵢ − nᵢ − Σ kⱼ                 j < i

|δᵢ| ≤ 0.05 px       drop the position
|δᵢ| ≤ ½ em          kᵢ = δᵢ, stored as a kern between two letters, in em
otherwise            keep the whole list
```

A manual kern replaces the font's own at that place and splits a ligature. The
places that differ in a first comparison therefore get a kern of zero, the line
is composed again, and δ is measured against that. This is tried for a single
line that runs left to right and has no other shifts.

Lines are recovered in a similar way. Starts that align within 0.5 px become line
breaks in one text, the smallest step between baselines becomes the leading, and
anything a step has beyond it becomes space between paragraphs.

Text wrapped by `inline-size` or `shape-inside` is wrapped again by our engine.
Such files also carry positions for viewers that can't wrap, and these serve as
a check. If the second of two runs on a line lands more than 0.75 px from its
place in the file, the new layout is rejected.

A text whose positions can't be explained keeps its words, but its letters
become fixed outlines at the stated places, and it [can't be
retyped](text.md#saved-today-not-finished). A paint or effect that letters can't
have, such as a pattern fill or a filter on one word, makes the text a part for
resvg.

Any of these compositions can find that a font isn't loaded. The import then
returns without a result, the host reads the files it asked for, and the import
runs again from the start.

## Matching gradients and strokes

<p align="center"><img src="../assets/engine/svg-gradient.svg" width="880" alt="The share of the second color along a gradient whose opacity falls to zero. SVG gives a parabola, two premultiplied stops give zero, and nine stops follow the parabola."></p>

SVG interpolates color and opacity separately and multiplies them afterward. Our
gradient kernel interpolates premultiplied colors. Between two stops that differ
in both, the first gives a parabola and the second a straight line:

```text
c(t)·α(t) = c₀α₀ + (c₀Δα + α₀Δc)·t + Δc·Δα·t²

gap to n straight pieces = |Δc·Δα| / 4n² ≤ 1/255
n = ⌈√(255 · |Δc·Δα| / 4)⌉
```

*Δc* is the largest change of a channel. Blue that fades into clear orange loses
the orange altogether without added stops. The largest possible change needs
eight pieces, and stops that change only color or only opacity need none. A
gradient gets at most 256 added stops. Beyond that all segments receive
proportionally fewer.

Stroke widths are the other approximation. Paths are stored in canvas
coordinates, with no transform left to apply, and a stroke has one width:

```text
width′ = width · √|det M|
```

This is exact for turning, mirroring and even scaling. Under a skew or an uneven
scale, SVG draws a line that is thicker in one direction. Ours is as thick
everywhere as a round pen of the same area. Dashes are cut before the transform,
by arc length, and become open subpaths with real ends.

The imported document blends encoded sRGB values, as browsers do.

## Export

<p align="center"><img src="../assets/engine/svg-export.svg" width="880" alt="Six layers. The fourth from the front reads what is below it, and becomes one picture together with everything under it. The three in front stay text, a picture and paths."></p>

An adjustment layer changes whatever is below it, and many of our blend modes
have no exact CSS counterpart. Neither can be written as an element of its own.
In each folder, the exporter finds the frontmost layer that reads its backdrop
and has no exact form in CSS. That layer and everything below it are rendered as
one PNG, and the layers in front of it are written one by one.

Writing the closest CSS mode instead gave visibly different files. CSS
`soft-light` uses another formula wherever the backdrop is darker than 25%, and
in a document that blends linear light every mode is off, because CSS blends
encoded values. *Darken* and *Lighten* are the two exceptions: they pick one of
two values, and encoding keeps their order.

The cut stays inside a folder, which is written with `isolation: isolate`. A
pass-through folder reads its backdrop if a layer in it does, and then the cut
moves out to the folder around it. *Normal* layers always count as exact, though
in a linear-light document their translucent pixels blend in encoded values once
a browser shows them.

A layer with a mask or effects becomes a PNG of its own, rendered at full opacity
in *Normal* mode, with its real opacity and mode as attributes. A line of
constant width keeps its stroke. One with a varying width is written as a filled
outline within ¼ px, and its center line is lost.

### Text and the way back

Text stays a `<text>` element unless it has something SVG can't state, such as a
bend or slanted letters. Then it becomes outlines, with the words kept as the
label of their group. In a live text, every line is placed where our layout put
it, and a letter more than ¼ px from where the previous one ends gets its own
position.

Three facts have no place in SVG and travel in attributes of ours:

| Attribute | What the import does with it |
| --- | --- |
| `data-capy-frame` | `shape-inside` points at a rectangle or a path. `box` restores a text box with a width and height. |
| `data-capy-bold` | Bold made from a regular font widens each letter by 0.0275 em, which is written as letter spacing. The import takes it off again. |
| `data-capy-upright`, `data-capy-emoji` | Upright digits in vertical text and color emoji are drawn beside the `<text>`. The value is their byte offset and letters, and puts them back into the words. |

An upright cell is only put back if it still holds the same letters and stands
near its column. If another program changed either, it opens as an ordinary text.
Nothing else of the document is hidden in the file, so an SVG opens again as
paths, text and pictures, without brushes or masks.

In the browser the exporter runs on the main thread. It checks the clock at least
every 256 path segments and yields after 4 ms.

## Hostile files

A few hundred bytes of nested entities or `use` elements can expand to
billions of nodes. Limits that count what was read don't help against that. These
count what it expands to:

| What | Limit |
| --- | --- |
| Entities | 64, each up to 4 KiB, none referring to another |
| Text after expansion | 2 × the largest file |
| Elements, with every `use` expanded | 100,000 |
| Copies made by `use` | 10,000, nested 32 deep |
| Elements resvg would create for one picture | 2,000,000 |
| Nesting | 128 |
| CSS | 4 MiB, 10,000 selectors |

Entities are checked in one linear scan before the XML parser runs. With no
references between them, the expanded size is a sum over the body. External and
parameter entities are refused. A compressed file is unpacked in 32 KiB chunks
under the same cap as a plain one, and that cap follows the
[memory](memory.md) that is free.

A file with too many copies still opens, as a single picture. That moves the
expansion into resvg, and it is counted first: a scan of the tree computes the
cost of each target once and reuses it at every reference, which takes linear
time for an exponential result. A file above the limit is refused. A `use` that
contains itself is removed.

No address in the file is followed. References resolve to an id in the file or to
embedded data, and embedded pictures go through the same bounded decoders as
opened photos, for our reader and for resvg.

## Where the code is

| File | What it holds |
| --- | --- |
| [`dom.rs`](../../crates/layer-svg/src/dom.rs), [`style.rs`](../../crates/layer-svg/src/style.rs), [`own_box.rs`](../../crates/layer-svg/src/own_box.rs) | Resolving the tree, the cascade, boxes for `transform-box` |
| [`shapes.rs`](../../crates/layer-svg/src/shapes.rs), [`geometry.rs`](../../crates/layer-svg/src/geometry.rs), [`paint.rs`](../../crates/layer-svg/src/paint.rs) | Layers, groups and clips, paths and dashes, gradients |
| [`part.rs`](../../crates/layer-svg/src/part.rs), [`raster.rs`](../../crates/layer-svg/src/raster.rs), [`effect_area.rs`](../../crates/layer-svg/src/effect_area.rs) | The document of a part, its render, the area of a filter |
| [`text/`](../../crates/layer-svg/src/text) | Positions, lines, frames, fonts, outlines |
| [`limits.rs`](../../crates/layer-svg/src/limits.rs) | Limits, entities, decompression, embedded data |
| [`svg_export.rs`](../../crates/layer-host/src/svg_export.rs), [`svg_text.rs`](../../crates/layer-host/src/svg_text.rs) | Export of layers, and of text and grouped paths |
| [`svg_text.rs`](../../crates/layer-ui/src/svg_text.rs) | Which texts stay text |
