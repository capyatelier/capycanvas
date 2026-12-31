# Fills and selections

[Editor internals](README.md)

One tap with Fill may have to find a region across a 61-megapixel canvas, close
the gaps in its outline and leave no fringe along a soft line. This page covers
the algorithms that do it, and the ones that refine, snap and store a selection.
What each tool offers is in [Selection tools](../ui/selection-tools.md).

## Labeling connected regions

<p align="center"><img src="../assets/engine/selections-labels.svg" width="880" alt="An image cut into windows. One window holds a label for every pixel, the others only for their borders, and labels are joined across the seams. At 61 megapixels this takes 17.5 MiB instead of 230 MiB."></p>

A pixel matches the tapped one when display-encoded RGB times alpha, and alpha
itself, all differ by no more than the tolerance. The test writes one bit per
pixel. With several reference layers, each is compared with its own color at the
tap and the bits are combined with AND.

The region is the four-connected component of matching pixels that holds the
tap. We find components with union-find in a compute shader. A union writes the
lower root over the higher one with `atomicMin`, and carries on from whatever
value was there if another invocation got in first:

```text
a, b ← root(a), root(b)                        lookups halve the path
p ← atomicMin(parent[max(a, b)], min(a, b))
if p ≠ max(a, b): repeat with min(a, b) and p
```

An earlier version united pixels one at a time within each workgroup, which
needed saved parents and extra passes. Now one invocation handles 32 mask bits.
Each horizontal run gets its label directly, and each overlap with a run in the
row above costs one union.

A 32-bit label for every pixel of a 9504 × 6336 canvas is 230 MiB, and the
portable limit for one storage binding is 128 MiB. We label one 512 × 512 window
at a time in the same memory. Pixels in a window are numbered border first. The
lowest index always wins, which leaves every component that touches the border
with a border pixel as its root, and every other component complete. Only border
labels need to outlive the window. A second union-find joins them across the
seams.

By then the interior labels have been overwritten, so each window is labeled
again to write the result. In return the buffer is 17.5 MiB, including border
slots for the five gap settings described below.

Each component also carries two flags. One says it reaches the canvas edge,
which is how Enclose and Fill rejects the outside. The other says it contains an
open 3 × 3 block. A component without one counts as part of the lines unless it
was tapped.

Work is cut into chunks of about 20 ms on the slowest supported tablet, with at
most two submissions in flight. The number of chunks per submission doubles
while the GPU finishes within 8 ms and halves above 16 ms.

## Closing gaps in line art

<p align="center"><img src="../assets/engine/selections-gaps.svg" width="880" alt="A line end looks for another line inside a cone at 16, 32 and 48 pixels. A shape with gaps leaks at 16 pixels, closes at 32 and is cut in two at 48."></p>

We first closed gaps with a square opening of the unpainted area. That shuts
every passage narrower than the square, wherever it is. Seals are now drawn only
from the ends of lines, which first have to be found.

Jump flooding gives each ink pixel its distance to the nearest open pixel.
Thinning then peels the ink in order of that distance, in four interleaved sets
so that no two neighbors change in the same pass, and leaves a skeleton one
pixel wide. Two pruning rounds drop spurs shorter than twice the line width. A
skeleton pixel with a single branch is a line end. Its direction is the
least-squares axis of the last 32 px, or of the outer piece alone when a hooked
tip fits better as two.

From each end the shader looks 40° to either side of that direction. It prefers
another end that faces back, joined straight or where the two axes cross.
Failing that, it takes the middle of the first line hit by one of 41 rays 2°
apart. The lowest score wins, and the high bit puts any end ahead of any line:

```text
end to end     2048·(length² + 4096·(tan θ₁ + tan θ₂))
end to line    2³¹ + 256·length·(100 + 3·|ray|)           ray = −20 … 20
```

*θ* is the angle between each line's direction and a straight seal, and counts
as zero for a bent one.

A target that can be reached through ink within three times the gap setting it
needs is rejected, because it lies on the same stroke. That check is a
best-first walk with a 256-node heap. A photograph can produce tens of thousands
of line ends, and one submission that searched them all could outlast a driver's
hang timeout. Searches keep their state in a buffer and resume in rounds of 64
to 4,096 steps.

Every end keeps its best seal for 16, 32, 48 and 64 px. Auto labels the image
with the first three and takes the smallest that keeps the tapped region off the
canvas edge. If all three leak it uses 16 px. Seals go into the mask as
one-pixel lines and never into the artwork.

A tap analyzes only the 128 px blocks its unsealed region touches and three
blocks around them. The end table holds one entry per 256 px of canvas, at least
16,384. Dense texture can overflow it, and the fill then runs as if gap closing
were off.

## Filling under antialiased lines

<p align="center"><img src="../assets/engine/selections-under-lines.svg" width="880" alt="Left: pixels under a line join the side of their nearest open pixel. Right: edge pixels keep their mixing share t when the tapped color S is replaced by the fill color F."></p>

A fill that stops where the line begins leaves a fringe in the antialiased
pixels. By default the region continues under the line: a pixel up to 24 px deep
joins it if its nearest open pixel, found with the same jump flood, is in the
region. Fills from both sides meet on the line's medial axis.

On a transparent layer, ink wider than 24 px gets only a 1.5 px rim. Without
that limit, filling a shape painted up to 24 px of color into the empty area
around it. A tap on empty canvas is exempt, which lets the fill run under a wide
translucent wash.

On transparent line art the fill is composited behind the ink. A flattened
picture has already mixed the two: an edge pixel *P* is part tapped color *S*
and part *N*, the color beyond the edge. We solve for the share *t* and put the
fill color *F* in place of *S*. *N* comes from walking outward from the region,
up to 24 px, until two samples in a row are equal.

Storage has rounded each of these colors, and the four channels rarely agree on
one *t*. Each channel gives an interval instead. For *S* > *N*:

```text
(P⁻ − N⁺)/(S⁺ − N⁺)  ≤  t  ≤  (P⁺ − N⁻)/(S⁻ − N⁻)
```

The superscripts add or subtract half a code value for integer images and half a
unit in the last place for floats. We intersect the four intervals and take the
midpoint. Bounds are compared as integer ratios with 64-bit products, so nothing
here has a tuned threshold.

An empty intersection means *P* is not a mix of those two colors. Then *t* is
the projection of *P* onto the line from *N* to *S*, limited to as much *S* as
the pixel can hold, and the pixel moves by *t*(*F* − *S*). That keeps texture
and noise that belong to neither color.

## Refining a soft edge

<p align="center"><img src="../assets/engine/selections-matting.svg" width="880" alt="A picture with fine strands, the open band around its edge, and the coverage solved at a quarter, half and full working size."></p>

Refine Edge finds the coverage *α* of every pixel in a band the artist leaves
open. The model is *I* = *αF* + (1 − *α*)*B*, with seven unknowns for three
known values. Closed-form matting (Levin, Lischinski and Weiss) removes *F* and
*B* by assuming that inside a small window *w*, *α* is an affine function of
color. What remains is a linear system:

```text
a_k = (Σ_k + ε/|w|·Id)⁻¹ · mean_k((I − μ_k)·p)     b_k = mean_k(p) − a_k·μ_k
(L·p)_i = |w|·p_i − Σ_{k∋i} (a_k·I_i + b_k)        ε = 10⁻⁶
(L + W + C)·α = C·g
```

*W* links each open pixel to others of nearly the same color 2, 5, 11 and 23 px
away in eight directions, with weight falling as exp(−|ΔI|²/(2·0.025²)). *g* is
a guess and *C* its confidence. For the guess, 16 rays of up to 140 px collect
known inside and outside colors, and every pair is scored by how closely it
mixes to *I* and how far away it was found. Confidence is at most 0.20 for a
mixture and 0.90 for a color that clearly belongs to one side.

A 5 × 5 window couples each pixel to 80 others. We never store that matrix. One
pass computes *a* and *b* per window and the next sums them per pixel, which
takes 80 bytes per open pixel. The covariance inverse comes from Givens
rotations on the window's colors rather than from sums of their products.

The solver is conjugate gradient with a Jacobi preconditioner:

| Size | Window | Iterations | Starts from |
| --- | --- | ---: | --- |
| ¼ | 3 × 3 | 45 | the opening selection |
| ½ | 5 × 5 | 40 | ¼ answer, enlarged |
| Working | 5 × 5 | 45 | ½ answer, enlarged |
| Working, with colors | 5 × 5 | 30 | the previous answer |

Coarse levels only supply a starting point. Residuals never go back down as they
would in multigrid. Iteration counts are fixed because the commands are recorded
in advance, and a solve that has converged takes steps of length zero.

Before the last row, *F* and *B* are estimated for every pixel by red-black
Gauss–Seidel on a pyramid, solving a 2 × 2 system per pixel. Projecting *I* onto
the line between them gives a second guess that joins the first.

The working size is the document halved until its longer side is at most 1,024
px. Larger documents then repeat the last solve at each finer level, only in
16 × 16 tiles that hold open pixels. The rays aren't cast again there. The guess
comes from the *F* and *B* of the working size, with confidence up to 0.60. The
quarter-size answer is shown while the rest runs.

## Snapping a line to an edge

<p align="center"><img src="../assets/engine/selections-snapping.svg" width="880" alt="Samples taken across a drawn line are straightened into a strip. The cheapest path through the strip follows the edge."></p>

The lassos can pull a drawn line onto the nearest edge. The GPU samples the
picture in rows perpendicular to the line and returns only that strip: at most
2,000 rows, with up to 16 columns on each side to search and 14 more for the
filters. Each sample is CIELAB plus opacity times 100.

Edge strength *s* is the color difference between the averages on either side of
a column, over boxes of 1, 2, 4 and 8 samples weighted 1, 1, 0.8 and 0.6. For a
column at distance *d* of a reach *r*, and a path that moves *t* columns per
row:

```text
c(d)  = 1 − min(s/s̄, 1) + k·(d/r)² + 1.5·f·|d|/r + 0.02
total = Σ c(d)·√(1 + t²) + 0.12·|t| + 0.05·t²              |t| ≤ 3
```

*s̄* averages the strongest edge of nearby rows, with a floor of 6. A faint but
steady edge therefore attracts as much as a hard one. *f* rises to 1 in rows
with no edge worth following, and the path drifts back to the drawn line. *k* is
0.35 for polygon sides and 0.5 for freehand. The canvas border counts as an
edge.

The path takes exactly one step per row, which makes dynamic programming exact:
one sweep, seven predecessors per column. It also means the path can't turn back
on itself, and an edge that folds over within the strip is cut across.

A long freehand line can't be solved again from the start for each pen sample.
Once the unsettled part passes 320 rows, all but the last 160 become permanent.
When the reach is over 16 px or a side over 2,000 px long, the columns are wider
than a pixel, and a second pass at 1 px searches 1.5 of those columns either
side of the first answer.

Paint selection also has Snap, but traces no line: a small
[neural network](object-selection.md) decides which pixels
belong to the object under the stroke. The same network also marks outlines,
and those marks [change the edge strengths](object-selection.md#the-outline-map-for-the-lassos)
above.

## Storing coverage

A byte per pixel at 61 megapixels is 57 MiB, and undo would keep another copy
for each stroke on a mask. The format follows from how the mask was made:

| Coverage from | Stored as |
| --- | --- |
| Outlines and fills | 4 bits per pixel, counting 0 to 4 samples |
| Growing, feathering, Refine Edge | 1 byte per pixel |
| Painted selections and masks | 1 byte per pixel in 256 × 256 pages |

Painted pages lie over a base that is empty, full or an earlier flat mask. A
stroke writes new pages where it changed something, and undo steps share the
rest. On the GPU the buffer is a table with one word per page, then the pages
themselves. A page that is entirely empty, or entirely selected over a full
base, is entry 0 and takes no space. GPU copies of older masks are dropped above
128 MiB and uploaded again from RAM.

Moving or inverting a selection changes an offset or a flag. Rotating or scaling
resamples the mask once for its new place, not once per brush dab.

Outlines are even-odd polygons with four samples per pixel. Each edge flips four
bits per row, one for each sample, at the point where it crosses. A prefix XOR
along the row turns those bits into filled spans, and a population count turns
four samples into 0 to 4 in the same nibble. The work grows with the height of
the edges. Edge endpoints are sorted before the crossing is computed, which
gives two shapes that share an edge identical rounding along it.

## Growing, shrinking and feathering

Growing by *r* is a maximum over a disk, about 51,000 pixels at the largest
radius of 128. Shrinking is a minimum. We treat the disk as 2*r* + 1 horizontal
spans and precompute, for each row, the maximum over runs of 2, 4, 8 and so on
up to 256 pixels. Any span is then two overlapping lookups:

```text
max[x₀, x₁] = max(T_j[x₀], T_j[x₁ − 2ʲ + 1])        j = ⌊log₂(x₁ − x₀ + 1)⌋
```

The largest disk takes 514 lookups. The tables hold bytes without losing
accuracy, because rounding and taking a maximum can be done in either order.
Border subtracts the shrunk mask from the grown one. Smooth grows by *r*,
shrinks by 2*r* and grows by *r* again.

Feather is a separable Gaussian with *σ* at half the radius, cut at 3*σ*. Its
horizontal pass produces floats, and a full plane of them at 61 megapixels would
exceed the binding limit. Both operations keep intermediate rows in a ring
buffer just tall enough for the next band of output.

While the slider moves, the same steps run on a pyramid of averaged coverage
sized to fit 1 ms of GPU time. Its cells are at most 16 px wide, and no wider
than half the radius or a screen pixel, whichever is larger. The exact result
replaces the preview once the value has rested for 200 ms.

## Tonal ranges

Tonal range selects by luminance in stops, log₂*Y* of linear light, which treats
HDR values like any others. A band's coverage is the product of a smoothstep
shoulder on each side. Bands combine by maximum, and the result is multiplied by
alpha.

Dragging a rectangle over the picture sets a band from the 5th to the 95th
percentile inside it, read from a histogram with 16 bins per stop. A flat area
would send every pixel to the same atomic counter. We spread the counts over 64
copies by pixel position and add them up afterward. Luminance is cached in up to
512 MiB, and moving a shoulder doesn't decode the picture again.

## Where the code is

| Part | Files |
| --- | --- |
| Matching, labeling, scheduling | [region_sources.wgsl](../../crates/layer-render-wgpu/src/region_sources.wgsl), [flood.wgsl](../../crates/layer-render-wgpu/src/flood.wgsl), [flood.rs](../../crates/layer-render-wgpu/src/flood.rs), [region_requests.rs](../../crates/layer-render-wgpu/src/region_requests.rs) |
| Line analysis and seals | [region_lines.wgsl](../../crates/layer-render-wgpu/src/region_lines.wgsl), [flood_lines.rs](../../crates/layer-render-wgpu/src/flood_lines.rs) |
| Edge pixels of a fill | [fill_unmix.wgsl](../../crates/layer-render-wgpu/src/fill_unmix.wgsl), [fill_edges.wgsl](../../crates/layer-render-wgpu/src/fill_edges.wgsl) |
| Refine Edge | [refine_edge/](../../crates/layer-render-wgpu/src/refine_edge/) |
| Edge snapping | [edge_snap.rs](../../crates/layer-engine/src/edge_snap.rs), [region_strips.wgsl](../../crates/layer-render-wgpu/src/region_strips.wgsl) |
| Coverage | [selection.rs](../../crates/layer-core/src/selection.rs), [selection_clip_init.wgsl](../../crates/layer-render-wgpu/src/selection_clip_init.wgsl), [selection_clip.rs](../../crates/layer-render-wgpu/src/selection_clip.rs) |
| Grow, shrink, feather | [selection_refine.wgsl](../../crates/layer-render-wgpu/src/selection_refine.wgsl), [selection_refine.rs](../../crates/layer-render-wgpu/src/selection_refine.rs) |
| Tonal range | [tonal.wgsl](../../crates/layer-render-wgpu/src/tonal.wgsl), [tonal.rs](../../crates/layer-render-wgpu/src/tonal.rs) |
