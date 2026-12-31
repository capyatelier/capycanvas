# Liquify

[Editor internals](README.md)

Push lays about 12 dabs while it crosses its own width. If each dab resampled
the pixels the last one left, as in an earlier Liquify, half-pixel steps would
spread a point over a standard deviation of 1.7 px in that distance. Instead,
all modes edit one displacement map, and color is always sampled from the layer
as it was when the session began.

## Composing dabs with the map

<p align="center"><img src="../assets/engine/liquify-trace.svg" width="880" alt="An output pixel is traced back through eight dabs, newest first, and the stored map gives the rest of the way. A pattern moved by twelve dabs blurs when pixels are resampled and stays sharp when the map is composed."></p>

For each output pixel center *x*, the map *F* gives the position in the starting
image that the pixel shows. It is stored as a displacement *u*. A dab is a map
*g* of the same kind, from *x* to where that content was just before the dab,
and the new map follows one and then the other:

```text
F(x)  = x + u(x)
F′(x) = F(g(x))
u′(x) = g(x) − x + u(g(x))
```

The stored displacement is read at *g*(*x*), where the content comes from.
Adding the two displacements at *x* would be right only where *u* is constant.

*g*(*x*) falls between pixel centers, and the read interpolates *u* bilinearly.
That smooths the deformation slightly and leaves the picture's detail alone, but
it would add up over hundreds of dabs. To read the map less often, the shader
traces each pixel through a chunk of eight dabs by formula, newest first:

```text
G     = g₁ ∘ g₂ ∘ … ∘ g₈
u′(x) = G(x) − x + u(G(x))
```

Pixels that no dab in the chunk moves keep their stored bits.

### Fixed update points

Every read smooths the map a little, and reads that followed the display's
frames would make the result depend on the frame rate. Instead, the map is
updated after every eighth dab of a stroke and at pen-up. Dabs of an unfinished
chunk are drawn as a preview: the same shader traces them over the stored map,
and the next frame replaces the result. The same dabs give the same map at 60
and 120 fps. Because lifting the pen is an update too, one stroke and the same
dabs split over two strokes differ slightly.

Liquify has no predicted dabs, unlike other brushes. Predicting widened the area
that every frame had to redraw, and the slower frames added more lag than the
prediction removed.

Color depends only on the map and the starting image and can be computed late.
While a stroke moves in a zoomed-out view, the map is updated at full resolution
and color is reconstructed at the display's, down to one sample per 4 × 4
pixels. Full-size color is computed once, at pen-up, with the same result as if
it had been computed after every chunk. Crystals moves single pixels and always
previews at full size.

## The displacement of each mode

<p align="center"><img src="../assets/engine/liquify-modes.svg" width="880" alt="The influence of a dab against the distance from its center, and a grid deformed by Push, Twirl, Pinch, Expand, Crystals, Edge and Reconstruct. Lines that moved are orange."></p>

All modes scale with one influence *s*, made of the strength *k* after pressure,
the round tip's profile and the selection:

```text
e = max(1 − hardness, 1/r)
s = k · clamp((1 − |x − c|/r) / e, 0, 1) · selection(x)
```

| Mode | g(x) |
| --- | --- |
| Push | *x* − *s*·*v* |
| Twirl | *c* + R(±0.75·*s*)·(*x* − *c*) |
| Pinch | *x* + 0.35·*s*·(*x* − *c*) |
| Expand | *x* − 0.35·*s*·(*x* − *c*) |
| Edge | *x* + 0.35·*s*·*n*·(*n* · (*x* − *c*)) |
| Crystals | *x* + ⌊24·*D*·*s*·(*h* − ½) + ½⌋ |
| Reconstruct | *x*, and *u* ← (1 − *s*)·*u* |

*c* is the dab's center, *v* its motion since the previous dab and *n* the unit
normal of *v*. [Pen input](stroke-input.md#spacing-and-tapers) places the dabs.
Because *g* looks backward, its signs are the reverse of what the painter sees:
Pinch pulls content inward by sampling farther out.

The selection scales the displacement. Blending the warped picture with the
original by the selection would show both in a soft edge, as a double image.

In Crystals, *D* is the distortion setting and *h* a random vector in [0, 1)²,
one per 4 × 4 px cell. It comes from an integer hash of the cell, the stroke's
seed and the dab's number. The displacement jumps at cell borders, and an
interpolated map read would smear every jump. With whole-pixel offsets, a chunk
of Crystals dabs reads the map only at pixel centers, where interpolation
returns the stored value. Over content that hasn't been moved by a fraction of a
pixel, the result is an exact copy of source pixels.

Reconstruct also reads only pixel centers, because it moves nothing. The Adjust
slider multiplies *u* by one factor for the whole session. Neither retraces the
path a pixel took: its source position returns in a straight line. Halfway back
from a half turn, *u* = −(*x* − *c*), and the whole area shows the pixel at its
center. Reset puts the starting image itself back.

## Keeping the map from folding

<p align="center"><img src="../assets/engine/liquify-folds.svg" width="880" alt="Source position against output position along a Push. In one step the curve turns back and an orange band of the source appears three times in the output. In five sub-steps the curve always rises and the band appears once."></p>

At full strength, a Push that moves farther than its tip's soft edge is wide
carries content past its neighbors. In the diagram, *g* turns back, and one band
of the source appears three times, once mirrored. The map folds wherever the
determinant of its Jacobian is zero or less. For a round tip without a
selection, with *a* = 0.35:

```text
Push           det ≥ 1 − k|v|/(e·r)
Pinch, Edge    det ≥ 1 − a·k/e
Twirl          det = 1
Expand         det ≥ (1 − a·s)²
```

Paint tips fade along a bell curve. Liquify keeps a linear falloff, whose slope
is *k*/(*e*·*r*) everywhere on the edge, and the bound follows from the dab's
settings alone. The CPU splits each dab into *n* equal sub-steps with a
determinant of at least ½ each:

```text
Push           n = ⌈2·k|v|/(e·r)⌉
Pinch, Edge    n = ⌈2·a·k/e⌉
```

Every sub-step evaluates *s* where the previous one left the pixel. Determinants
multiply under composition, and the exact map stays free of folds after any
number of dabs. Content behind a strong Push is stretched where it would have
folded, by up to 26 times in the diagram.

Hardness stops at 0.75 and the radius at 1 px, which keeps *e* at ¼ or more. At
full strength and maximum hardness, Push takes two sub-steps at its default
spacing of 8% and eight at 50%. Pinch and Edge never need more than three.

Two kinds of fold remain. The bound leaves out the selection, whose edge can
take *s* from 0 to *k* within one pixel. Covering that would take 2*k*|*v*|
sub-steps, one for every half pixel of motion at full strength. A Push away from
a hard selection edge instead repeats a strip of the content outside, up to
*k*|*v*| wide. And the stored map only samples the exact one. Where Twirl is
held until it winds content tighter than the pixel grid, the interpolation
between pixel centers can fold. Color is reconstructed at the centers, where
only later dabs can bring that out.

## Sampling the starting image

<p align="center"><img src="../assets/engine/liquify-footprint.svg" width="880" alt="The 16 bytes of a map pixel. A tilted footprint over source pixels filled with 2 by 8 samples. A strong Pinch whose square footprint reaches past its map tile and is shortened to fit, around the smaller, round outline of what the pixel really covers."></p>

Where the map squeezes the picture, one output pixel covers many source pixels,
and the filter has to know which. That is the Jacobian *J* of *F*. It can't be
taken from the difference between neighboring map pixels, because Crystals makes
neighbors jump. Displacements of −4, −2 and 0 px in a row look like a threefold
squeeze and would blur content that only moved by whole pixels. The map stores
*J* beside *u*, and the trace carries it along by the chain rule. Crystals
leaves it as it is.

```text
map pixel, 16 B    u: 2 × f32    J: 4 × bfloat16

J′(x) = J(G(x)) · J_G(x)
```

A half float would hold displacements beyond 2,048 px only in steps of 2 px, and
`f32` stays below 1/1000 px up to 16,384. *J* needs range more than precision.
Under a Pinch held in place at full strength it grows by a factor of 1.35 per
dab. At 20 dabs per second, a half float overflows in under two seconds.
bfloat16 is the upper half of an `f32` and has the same exponent range. Values
beyond it are clamped.

The columns of *J* span the parallelogram that a pixel covers in the source, and
its color is the mean of a grid of *m* × *n* bilinear samples there. The budget
*N* is 16 samples in total, or 4 in a preview. Larger footprints read a mip
level:

```text
Lx, Ly = |∂F/∂x|, |∂F/∂y|
level  = ⌈log₂ max(Lx/N, Ly/N, √(Lx·Ly/N))⌉       from 0 to 8
m, n   = ⌊Lx/2^level + ½⌋, ⌊Ly/2^level + ½⌋        at least 1
```

The square root limits the area and the other two terms the length of a thin
footprint. If rounding still gives more than *N* samples, the level goes up by
one. [Transforms](transforms.md#averaging-where-the-map-shrinks) read full-size
pixels, up to 16 per axis, but dabs can squeeze the same spot without limit.
Sharpness steps slightly where the level changes. Where the picture is
stretched, the filter is plain bilinear and softer than a transform's.

### When the derivative is wrong

*J* describes the map at a point. After 18 dabs of Pinch with a radius of 64 px,
*J* at the center claims a footprint 222 px wide (dashed in the diagram). The
brush is only 128 px across, and the pixel really covers the round outline. Each
map tile carries a rectangle that contains every source position its pixels can
reach. Both columns are shortened by the same factor until the parallelogram
fits inside, which gives the orange square.

The CPU computes the rectangle without reading the map back. It takes the tile's
own rectangle backward through the dabs, newest first, extends it by the
farthest each dab can move it, and joins the rectangles of the stored map tiles
it ends on. The result, with a margin for the mip level, is also the list of
source tiles the frame must load. The rectangles only grow. Late in a long
session, a tile can load source it no longer reads.

### Source tiles in sixteen bindings

A shader can count on 16 sampled textures. The source is kept in texture arrays
of 16 tiles with nine mip levels, 21.3 MiB each, and a tile is copied in when a
frame first reads it. A layer of up to 208 tiles fits in 13 arrays. The other
three bindings are the map, the layer's current color and the map that color was
made from. A preview keeps the color of every pixel whose map value is the same
in both.

A larger layer is divided into blocks of 16 × 11 tiles, 11 arrays each. A tile
whose samples fall into several blocks is computed in one dispatch per block.
Two more bindings hold the sum so far and the tile's own source, which alpha
lock needs. The blocks are fixed places in the layer. When tiles were placed in
the order they were first touched, the grouping of the sum depended on earlier
strokes, and the same stroke could differ in the last bit.

## Sessions and undo

<p align="center"><img src="../assets/engine/liquify-session.svg" width="880" alt="Undo steps for Push, Twirl, Paint and Pinch. Push and Twirl share a starting image and map tiles. Paint has no map. Pinch starts a new map over the pixels after Paint. Undo from Paint returns to the Twirl map."></p>

Every revision of a layer's pixels that a Liquify stroke produces holds
references to its map tiles and to the starting image. The next Liquify stroke
looks at the layer's current revision. If it has a map, the stroke continues
from it. If not, the current pixels become the starting image of a new session.

Paint, fill or transform the layer, and its new revision has no map. The session
is over, and no tool needs code to end it. Each stroke has already written its
result into the layer, and nothing is left to apply. Choosing another tool or
painting on another layer doesn't change the revision, and the session goes on.
In the diagram, undoing Paint brings back the revision after Twirl, and a new
dab continues from its map.

Some changes leave the revision in place. Rasterizing a photo layer, for one,
replaces only the photo under the paint. The session also records that photo,
the layer's size, its recorded fills and transforms and its alpha lock, and all
of them must match. A locked layer takes its color from *F*(*x*) and its alpha
from the starting image at *x*. If an old session went on after the lock was
set, paint that earlier strokes had moved into transparent areas would
disappear.

A map tile covers 256 × 256 pixels and takes 1 MiB. Tiles are immutable, and an
undo step adds only the ones its stroke changed. They exist only on the GPU and
are never compressed, read back or saved. When
[undo history](memory.md#undo-history) goes over its budget, the maps of all
steps but the current one are dropped before any step is. Undo still restores
the exact pixels of those steps, and a dab there starts a new session. So does
the first dab after a restart or a lost GPU device. Each new session resamples
the pixels it moves once more.

## Where the code is

| Part | File |
| --- | --- |
| Mode formulas, trace, composition, packing | [liquify_map.wgsl](../../crates/layer-render-wgpu/src/liquify_map.wgsl) |
| Map reads and updates | [liquify_update.wgsl](../../crates/layer-render-wgpu/src/liquify_update.wgsl) |
| Footprint, mip level, color | [liquify_reconstruct.wgsl](../../crates/layer-render-wgpu/src/liquify_reconstruct.wgsl) |
| Map tiles, texture arrays, dispatch | [liquify.rs](../../crates/layer-render-wgpu/src/liquify.rs) |
| Source rectangles | [material_sources.rs](../../crates/layer-render-wgpu/src/material_sources.rs) |
| Decoding source tiles ahead of a stroke | [liquify_sources.rs](../../crates/layer-render-wgpu/src/liquify_sources.rs) |
| Sub-steps, session matching | [liquify.rs](../../crates/layer-core/src/liquify.rs) |
| Dabs, chunks, preview | [brush.rs](../../crates/layer-engine/src/brush.rs), [canvas.rs](../../crates/layer-engine/src/canvas.rs) |
| Dropping maps from history | [layer-core/src/lib.rs](../../crates/layer-core/src/lib.rs) |
