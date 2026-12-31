# Healing and cloning

[Editor internals](README.md)

The Clone Stamp copies pixels through an offset. The Healing Brush also shifts the
copy's color to match its surroundings, and Spot Healing finds the source by
itself. The match depends on the edge of the whole stroke, so it is solved when the
pen lifts, over millions of pixels. Until then Healing shows the plain copy and
Spot Healing a translucent gray tint.

## Matching a copy to its surroundings

<p align="center"><img src="../assets/engine/healing-membrane.svg" width="880" alt="A slice across a stroke. The copy S is darker than the picture B around it. Their difference is known outside the stroke, and a smooth membrane h spans the gap. S plus h meets the picture at both edges."></p>

*S* is the copied source, *B* the picture where the stroke lands and *c* the
stroke's coverage. The result should have the texture of *S* and meet *B* at the
stroke's edge. Poisson image editing states this as keeping the gradient of *S*
under fixed boundary values. Writing the result as *S* + *h* leaves Laplace's
equation for *h*, the membrane, with *B* − *S* on the boundary.

A brush has a soft edge, so there is no boundary curve to fix. Every pixel gets
the weight *w* = 1 − *c*, and the solver looks for the fixed point of

```text
h = w·(B − S) + (1 − w)·avg(h)        avg over the 4 neighbors
```

Uncovered pixels hold *B* − *S*, fully covered ones satisfy Laplace's equation,
and the soft rim is a screened Poisson equation between the two. What *B* holds
under full coverage never enters, which is how the blemish in the figure
disappears. A blemish that reaches into the rim counts in proportion to *w* and
tints the result.

The window solved extends past the stroke by a quarter of its longer side, between
8 and 64 px. Neighbors outside the window or the image are left out of the
average, so where a stroke runs off the image nothing constrains *h*. An earlier
version cut the window to the pages the stroke had painted, and the same stroke
healed differently next to a page edge. Unpainted pages now take part as known
pixels and are never rewritten.

The healed copy is laid over *L*, the layer as the stroke found it:

```text
out = S·c + L·(1 − Sₐ·c)  +  c·(h − L·hₐ)        ₐ marks alpha
```

A Healing stroke has already painted the first two terms, so pen-up adds only the
last, and where *h* is zero the pixel stays exactly as cloned. The equation and
this sum use encoded values in a Perceptual document and linear light in a Linear
one.

## Solving it in fixed passes

<p align="center"><img src="../assets/engine/healing-solver.svg" width="880" alt="Left, pages of 256 squared cells shrink to one cell each and then merge. Middle, 16 by 16 blocks in two alternating colors, one with a border of neighbor cells. Right, 32 sweeps from zero leave a hole in the membrane, while the same sweeps after pull-push lie close to the exact solution."></p>

A sweep of neighbor averaging moves information a cell or two. The orange curve
shows 32 sweeps from zero across a 140 px stroke, with the middle still at zero.
Pull-push interpolation therefore supplies the broad shape first. Going down, each
coarse cell averages 4 × 4 finer ones by weight:

```text
k  = [1 3 3 1] ⊗ [1 3 3 1] / 64
v' = Σ k·w·v / Σ k·w          w' = min(1, 4·Σ k·w)
```

Coming back up, *v* = *w*·*v* + (1 − *w*)·*v'*, with *v'* interpolated bilinearly.
A coarse cell counts as fully known once a quarter of the weight under it is.

The finest level has one tile of 256 × 256 cells per page. Tiles halve down to a
single cell, and then the grid of pages halves until one cell is left. A long
diagonal stroke costs the pages it touches, not its bounding box. Each level has a
table from page position to tile, so a kernel can read across page edges.

After that come 32 red-black Gauss–Seidel sweeps at the finest level. Run
directly, they would pass over the membrane 64 times. Instead, a workgroup loads a
16 × 16 block with a one-cell border, runs eight sweeps in workgroup memory and
writes the block back. Blocks alternate like a checkerboard, so eight passes are
enough. In exchange, a block's border stays frozen for those eight sweeps.

The two stages fix different errors. In the figure, pull-push alone is within 6%
of the exact solution, relative to the membrane's range, and the sweeps only bring
that to 5%. They cut the equation's rms residual by a factor of 20, because they
smooth out the texture that *B* − *S* carries into the rim. The error that remains
is broad and gentle. Level and sweep counts are fixed and nothing tests for
convergence, so replaying a stroke gives the same pixels.

### Large strokes

The finest level holds at most 2²² cells, or 64 pages at one cell per pixel. Cells
double in size until the stroke fits: 2 px up to 256 pages, which is a whole
4096 × 4096 canvas, and 4 px up to 1024. Each cell averages *B* − *S* over its
pixels by weight, and *h* is interpolated back to full resolution. *S* stays at
full resolution, so the copied texture is as sharp as in a small stroke. A coarse
cell loses color variation along the edge that is finer than itself.

## Finding a source for Spot Healing

<p align="center"><img src="../assets/engine/healing-candidates.svg" width="880" alt="Sixteen numbered positions circle a stroke that lies across a tonal boundary. Bars show the cost of each. Position 11, directly below and on the same boundary, is cheapest."></p>

Spot Healing tries 16 offsets: eight directions, at 1.25 and 2 times the stroke's
width and height. It compares what surrounds the stroke with what surrounds each
candidate:

```text
cost(o) = Σ w·|B(x) − B(x + o)|² / Σ w  +  4·(outside + overlap) / area
```

The sums cover the solver's window, over RGBA. `outside` is the part of the
shifted window beyond the image and `overlap` the part on the stroke's own bounds.
Four is the most an SDR pixel can differ by. The stroke in the figure crosses a
tonal boundary, and only candidates straight above or below line up with it. Of
those, 3 and 7 overlap the stroke slightly, 15 leaves the image, and 11 wins.

The whole stroke gets one offset, even when it crosses several textures. Scores
use linear light in both blend spaces, where differences between dark tones count
for less than they look.

No score is read back, so the CPU never learns which candidate won. An earlier
version scored all 16 and then issued an indirect draw for each, 15 of them empty.
Every candidate's pages had to be fetched a second time for those draws, which
thrashed the page cache. Now a compute pass judges each candidate right after its
score, while its pages are usually still cached. It writes dispatch-indirect
arguments that lay the candidate's pixels down only if it is strictly better than
the best so far. In the figure that happens for 1, 3 and 11, so two of the writes
are wasted. The first of equal costs wins.

## Where the copied pixels come from

<p align="center"><img src="../assets/engine/healing-source.svg" width="880" alt="A stroke copies from five cells to its left. Reading the live layer repeats the first five cells along the stroke. Reading the layer as it was at the stroke's start copies each cell once. One output page reads a two by two block of the layer copy over the same block of the layers below."></p>

A stroke longer than its offset reaches pixels it has painted itself, and reading
the live layer would repeat its first stretch, as in the top row. Before a stroke
first writes a page, the GPU therefore copies the page as it was, and later reads
go to that copy. Sixteen pages for these copies are allocated when the tool is
selected, and a stroke over more pages adds to them.

A stroke copies point *p* from *p* + *o*, or from −*p* + *o* on a flipped axis. The
offset *o* is fixed at pen-down from the source point and the stroke's first point.
Aligned strokes keep the first stroke's offset, and others start at the source
point again. The offset isn't rounded. A fractional one is sampled bilinearly,
which softens the copy slightly, and a whole one reads single texels.

An output page maps to at most 2 × 2 source pages, which the brush kernel samples
as it paints. An earlier version drew the source into a separate 1 MiB field for
each page first, and strokes were GPU-bound on tablets.

Coverage is the highest any contact has reached, so going over a spot twice
doesn't build it up. Raising it from *c₀* to *c₁* in Normal blending lays *S* with

```text
α = Sₐ·(c₁ − c₀) / (1 − Sₐ·c₀)
```

and a series of such steps equals one step from the first to the last. The loop
over contacts only raises *c*, and the source is read once per pixel at the end.

### Retouching on a separate layer

A photo can be retouched on an empty layer above it. *S* and *B* are read from the
painted layer, at its opacity, over a composite of the reference layers below it.
*B* has to include that composite, because the empty layer has no tone to match.
The stroke changes nothing in the composite, so only the painted layer needs
copies, and the composite stays valid from one stroke to the next.

### Composite pages that aren't ready

Composite pages are made on demand and kept in an LRU cache of 96, at 1 MiB each.
Making one may mean decoding a tile, running filters or waiting for the GPU. While
the view is still, two pages per frame are prepared around the source point and
around the place the hovering brush would copy from.

During contact, a composite page that would have to wait reads as transparent and
the stroke is marked. When the pen lifts, the layer is restored and the stroke
painted again within the same undo step, with waiting allowed. Until then the
stroke can have a hole. A single plain paint layer needs no composite and is read
from the renderer's own pages.

A cached page that a queued draw refers to can't be reused until that draw is
encoded. When the next page's sources wouldn't fit beside those, the queue is
encoded first. Without this rule, a stroke that needed more than 96 pages painted
one page with another's pixels.

## Finishing without blocking the pen

The solver keeps 16 bytes per cell for values and 4 for weights at every level,
and 16 for the membrane:

```text
(16 + 4)·4/3 + 16 = 42.7 B per cell        171 MiB at 2²² cells
```

Spot Healing adds 2 MiB per page for *B* and *S*, since its painted pages hold only
the tint. Solver buffers over 64 MiB in total are released after the stroke.

Healing used to run inside the pen-up frame, and a large stroke held up the canvas
until it was done. The work is now a queue with one bounded step per submission.
Each waits for the GPU to finish the one before, and none starts while the view is
moving:

| Step | At most |
| --- | --- |
| Gather *B* for Spot Healing | 8 pages |
| Score or lay down a candidate | 32 pages |
| Seed *B* − *S* and *w* | 4 pages |
| Pull or push | 131,072 cells |
| Relax | 512 blocks |
| Write the healed pages | 8 pages |

A stroke that fills 64 pages takes 349 steps, 256 of them relaxation, and Spot
Healing adds 88. The extra submissions make the heal take longer overall. In
return the canvas can be panned and zoomed meanwhile. A new stroke waits its turn,
because it may depend on the healed pixels.

## Where the code is

| Part | File |
| --- | --- |
| Window, pyramid, candidates, step queue | [heal.rs](../../crates/layer-render-wgpu/src/heal.rs) |
| Solver, scoring, final write | [heal.wgsl](../../crates/layer-render-wgpu/src/heal.wgsl) |
| Stroke-start copies, composite cache | [retouch_sources.rs](../../crates/layer-render-wgpu/src/retouch_sources.rs) |
| Sampling a source | [retouch_sample.wgsl](../../crates/layer-render-wgpu/src/retouch_sample.wgsl) |
| Laying the copy down | [material_pointwise.wgsl](../../crates/layer-render-wgpu/src/material_pointwise.wgsl) |
| Offsets, alignment, source layers | [retouch.rs](../../crates/layer-core/src/retouch.rs) |
| Replaying a stroke that missed a page | [canvas.rs](../../crates/layer-engine/src/canvas.rs) |

The tools' options and controls are in [Brushes](brushes.md#clone-stamp).
