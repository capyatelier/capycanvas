# Vector engine

[Editor internals](README.md)

A vector layer stores paths: cubic Bézier segments, a width along them, and
paints. A pen line arrives as hundreds of samples and has to become a few cubics
that stay within half a screen pixel of the pen, and the design target is a
layer of 10,000 such paths with 250,000 anchors. The CPU does the geometry, and
every pixel is computed on the GPU at the resolution of the view, up to that of
the canvas.

## Fitting a pen line

<p align="center"><img src="../assets/engine/vectors-fit.svg" width="880" alt="Pen samples along a line with one corner, covered by four cubic curves that stay inside a narrow band. Beside it, the width of the line along its length, described by a few knots."></p>

The samples are the centers and radii of the stamps that the [stamp
engine](stamps.md) would lay along the stroke, after smoothing, pressure and
taper.

One cubic is fitted to a run of samples by least squares, with a parameter *t*
for each sample that starts at its share of the chord length. This is
Schneider's method:

```text
B(t) = (1−t)³P₀ + 3(1−t)²t·C₁ + 3(1−t)t²·C₂ + t³P₃

minimize   Σ wᵢ |B(tᵢ) − pᵢ|²                       over C₁ and C₂
then       tᵢ ← tᵢ − (B−pᵢ)·B′ / (B′·B′ + (B−pᵢ)·B″)    two Newton steps
repeat     up to 6 times
```

Where a run continues smoothly from its neighbor, the tangent there is fixed and
only the length of the handle is unknown.

Least squares minimizes the mean error, but the tolerance applies to the
largest. When a fit misses by less than a factor of two, up to 12 rounds of
Lawson's algorithm move it toward the minimax solution by multiplying each
weight *wᵢ* by the error at its sample. The weighted RMS error is a lower bound
on the largest error a cubic can have at these parameters. Once it exceeds the
tolerance, the run is known to be too long and the rounds stop.

The error is measured between samples as well, because those of a fast stroke
can be 8 px apart. For each chord between two samples the cubic is rotated into
the chord's frame. The roots of a quadratic then give the point of the curve
farthest from it.

### Placing the anchors

Corners come first. At each sample the directions to the points one reach before
and after are compared, where the reach is eight tolerances or half the brush
diameter, whichever is larger. A local maximum above 55° becomes a corner, and
the line is fitted separately on each side.

Between corners, each cubic is extended as far as it stays within tolerance, by
doubling the step and then bisecting. Ending it at that farthest sample often
leaves a tangent that the next cubic can't follow for long. The fitter tries
ending 0, 1, 2, 4 or 8 samples earlier, with five tangents between the arriving
and the leaving direction, and keeps the one of the 25 combinations that lets
the next cubic reach farthest.

### Width

Width is stored as knots, linear in *t* between them. A knot can sit at any
sample, and two knots may be joined when the straight line between them passes
within the tolerance of every radius in between. While scanning forward from one
knot, the allowed slopes form a cone that only narrows, which makes each test
constant time. The fewest knots are the shortest path through these links. The
Douglas–Peucker pass this replaced kept about 40% more knots on a set of test
strokes.

### While the pen is down

The screen shows the samples themselves, with the predicted tip, drawn as a
polyline. The fit runs behind it and may visit 512 points per frame. A choice
that looked at the newest sample isn't final and waits for more, which makes the
result the same as fitting the whole line at pen up.

Some pens deliver corrected pressure late. Every finished cubic records the last
sample it looked at, and a correction discards only the cubics that saw a
changed one.

## Filling a path

<p align="center"><img src="../assets/engine/vectors-tiles.svg" width="880" alt="A closed path over a grid of 16 pixel tiles. Tiles crossed by the edge hold short pieces of it. Tiles inside hold only a winding number. In one tile, the area on one side of the edge gives each pixel its coverage."></p>

A path with thousands of edges can cover millions of pixels, and a pixel should
read only the edges near it. The CPU flattens the curves to within ¼ px and cuts
the edges at the borders of 16 px tiles, both in pixels of the display level
being drawn. The number of segments for one cubic comes from Wang's formula:

```text
n = ⌈√(¾ · m / ε)⌉     m = largest second difference of the four control points
                       ε = ¼ px
```

A tile that no edge crosses needs one number, its winding *w*. Each edge that
crosses the top of a tile row adds +1 or −1 to every tile right of the crossing,
and a prefix sum along the row gives *w*. A tile inside the path becomes a solid
command without edges. When its paint is opaque, everything below it in that
tile is dropped.

In the other tiles, each pixel adds the exact signed area between every edge
piece and the pixel's right side, the closed form Vello uses:

```text
A = w + Σ aᵢ

nonzero    coverage = min(|A|, 1)
even-odd   coverage = |A − 2·round(A/2)|
```

A piece that starts or ends on the tile's left side also changes *w* for the
rows below that point. The result is the exact covered area unless parts of a
path overlap inside one pixel, where *A* adds up their areas instead of taking
the union.

One workgroup handles one tile, and each of its 64 invocations owns four pixels
in a row. An invocation walks the tile's commands in paint order, blends in
registers and writes each pixel once. An earlier plan had edges add their area
into an accumulation buffer with atomics. That takes 512 KiB per window, more
than the L1 cache of a mobile GPU, and Arm advises against atomics on its GPUs.
Triangles were ruled out because building them took 67% of the path time in
Flutter's renderer on Android, and multisampling because WebGPU can't
multisample `rgba32float`.

### Edges that never touch a tile corner

An edge that ends exactly on a tile border could be counted by both tiles or by
neither, and one miscounted edge floods a row. Positions inside a tile are
16-bit integers in units of 1/2048 px, 8 bytes per edge piece, and every
endpoint is rounded to an odd number of units. Tile and pixel borders are even.
No endpoint can lie on one, and where an edge is cut, both tiles receive the
same integer point. The winding numbers then close exactly.

Rounding moves a point by up to 1/2048 px, and an edge on a pixel border then
leaves a trace of coverage in the next pixel. Such a trace is invisible, but
aligning a layer or fitting the view to its content would measure it as paint.
Coverage below 1/1024 is discarded.

## Strokes as capsules

<p align="center"><img src="../assets/engine/vectors-strokes.svg" width="880" alt="A tapered capsule joins two disks of different radius. The distance from a pixel to its side gives coverage. Three joined capsules cover a grid of pixels, and each pixel keeps the largest coverage."></p>

An outline needs at least two edges for every segment of a line, plus joins and
caps. Round strokes are drawn without one. The line is flattened into points of
12 bytes, position and radius, and the kernel evaluates the distance to the
tapered capsule between each pair:

```text
s = (r_a − r_b) / L     c = √(1 − s²)        x along the axis, y ≥ 0 across it

d = x·s + y·c − r_a                          beside the capsule
    distance to the end's center − its r     beyond the tangent points

coverage = clamp(½ − d, 0, 1) · min(r_a + r_b, 1)
```

The sides are the common tangents of the two disks, which *s* and *c* tilt
against the axis. A segment is also split until the width between its ends is
linear within ¼ px. Lines thinner than a pixel are drawn with a radius of ½ px,
and the last factor lowers their coverage instead.

Within one stroke a pixel keeps the largest coverage of all capsules. Joints,
and places where a transparent line crosses itself, don't add up.

Strokes with miter or bevel joins, with flat ends, or placed through a transform
are expanded into an outline on the CPU and filled with the area kernel.

## Repainting what changed

Tiles and edges are kept per path and display level, in one GPU buffer of up to
128 MiB. The level is the coarsest whose pixels are no wider than a screen
pixel. A repaint uploads 16-byte commands that point into the buffer.

A layer's paths live in shared chunks of up to 64, and an edit copies only the
chunks it touches. Comparing chunk pointers between two versions finds the
changed paths without reading the others. The affected pages are copied, and the
tiles that a changed path covers, before or after the edit, are redrawn with
every path that reaches them. When more than half of a page's tiles change, the
page is drawn from scratch.

Drawing a new line on top of the stored page would be cheaper. An earlier
version did, and the result differed from a fresh render because the stored page
is in half floats. A tile redrawn from all its paths matches exactly.

Zooming to a new level needs new geometry for every visible path. The renderer
spends up to 6 ms per frame on it, and the previous level is shown in place of
pages that aren't ready.

Paths being dragged are drawn once into their own texture. The presenter samples
it through the inverse of the drag's transform and inserts it into the finished
picture between the paths below and those above. All colors are premultiplied:

```text
result = above + moving·(1 − α_above) + (picture − above)·(1 − α_moving)
```

The difference `picture − above` is the content below, already dimmed by what
covers it.

## Crossings and the areas between lines

<p align="center"><img src="../assets/engine/vectors-faces.svg" width="880" alt="Lines cross and one gap is closed by a short seal. Loose ends are dropped. Following the edges around the tapped point gives the outline of the area to fill, with a hole for the ring inside it."></p>

In line art, the area an artist taps to fill is usually bounded by parts of many
separate lines, none of them closed. The engine finds it in the geometry, as a
face of the arrangement the lines form, and adds it as a new closed path below
them. [Fills on paint layers](selections.md#labeling-connected-regions) work on
pixels instead.

Every line is flattened to within 0.05 px, which also bounds the error of the
new path. The edges go into a bounding volume hierarchy that yields the pairs
that can cross. A crossing of two edges
is then a starting point for Newton's method on the two original cubics, which
runs until they agree to 1/8192 px.

Lines that look joined rarely share a point. An open end joins another line when
their ink touches, within ½ px. For larger gaps, each free end looks along its
own direction for a line, and inside a 45° cone for another end, and adds a
hidden seal to the nearer one. With automatic gap closing a seal may be 16 px
long at first. If that gives no face, 48 px decides whether there is one at all,
and the face at 32 px is preferred when there is one.

The lines are cut at crossings and seals into links between shared points. Links
with an end that leads nowhere are removed until none remain. At each point the
links are sorted by angle. Leaving every point by the neighbor of the link it
was reached by traces closed cycles, each the border of one face. The smallest
cycle around the tap becomes the outline, and separate groups of lines inside it
become holes.

At 16 px, the search starts with the lines within 128 px of the tap and doubles
that distance until the face lies strictly inside, which ties the work to the
size of the face. The longer reaches look at the whole drawing.

## Erasing

The eraser's path between two events is a capsule, and a part of a line is
removed where its ink touches it. Testing the line at fixed steps would miss
short contacts. Each cubic, cut at its width knots, is subdivided instead, with
*D* the distance to the segment between the two eraser positions:

```text
D(Pᵢ) ≤ r_eraser + r_ink(i/3)  for i = 0…3    →  remove the piece
D(chord) > r_eraser + r_ink + bend            →  keep the piece
otherwise                                     →  split in half
```

The first test covers the whole piece. *D* is convex, the ink radius is linear
in *t*, and a point of the cubic is a weighted mean of its control points.
*Bend* is their largest distance from the chord. Splitting ends at 1/1024 px.
What remains is cut out of the original with de Casteljau's algorithm, so the
kept parts have the same shape as before, and their width knots are mapped onto
the new parameters.

Erasing up to an intersection extends each cut to the nearest crossing on either
side, found as in the previous section. A round end placed on the crossing would
stick out past it. Bisection moves the end back until the cap stops there.

## Correcting part of a line

Brushing along a line can thicken, thin or smooth part of it. The strength *w*
is recorded by arc length along the line and keeps the maximum of a pass, which
gives a slow stroke or a pause the same effect as a fast one.

Thickening multiplies the width by `1.25^w`, and thinning divides by it.
Smoothing fits a quadratic to the line within the brush radius, with weights
that fall off as 1 − *u*² toward its edge, and moves the point by *w* toward the
fit. Unlike a moving average, the quadratic doesn't pull round curves inward.
Corners and loose ends stay in place.

Only the smoothed span is fitted again, to ½ screen pixel. The rest of the line
keeps its original cubics and knots.

## Removing points

Refitting a path at each position of a slider could bring points back as the
amount goes up. Simplify works out an order of removal once. For each anchor it
fits one cubic across both neighboring segments and notes the largest error. A
priority queue removes the cheapest, and the anchors around it are planned
again. Each removal records the largest error so far, up to 5% of the path's
diagonal, and a slider position is a binary search in that list.

## Recognizing a held shape

<p align="center"><img src="../assets/engine/vectors-shapes.svg" width="880" alt="One hand drawn closed stroke with an ellipse, a rectangle, a triangle and a polygon fitted to it. The rectangle has the lowest score."></p>

Holding the pen still for half a second at the end of a stroke replaces it with
the shape it resembles. A stroke counts as closed when its ends are within 22%
of its length and 45% of its bounding box's diagonal, and it encloses some area.
Then 72 points along it are compared with each candidate. The error *e* is their
RMS distance divided by that diagonal, and the lowest score wins.

| Candidate | How it is fitted | Score |
| --- | --- | --- |
| Ellipse | axes from the covariance of the points | *e* |
| Rectangle | bounding box at every edge direction of the convex hull | 0.96 *e* |
| Triangle | regular triangle stretched to the bounding box, 24 angles, then 8 halvings | 0.96 *e* |
| Regular polygon, 5 to 8 sides | the same, with the corner count of the free polygon | *e* + 0.004 |
| Free polygon, 3 to 8 corners | Ramer–Douglas–Peucker at 5.5% of the diagonal | *e* + 0.018 |

Above 0.13 the stroke stays as drawn. A winning ellipse or rectangle whose sides
differ by at most 12% becomes a circle or a square if that fits almost as well,
and shapes within 5° of level are leveled under a similar condition.

Open strokes choose between a line, an arc and a polyline. The arc passes
through both ends, which leaves one unknown, half its opening angle *φ*. The
radius is half the chord divided by |sin *φ*|. The best of 49 angles is refined
by 16 halvings.

## Where the code is

| Part | File |
| --- | --- |
| Fitting, width knots, late corrections | [vector_stroke.rs](../../crates/layer-engine/src/vector_stroke.rs) |
| Correcting, simplifying | [correct_line.rs](../../crates/layer-engine/src/vector_stroke/correct_line.rs), [path_simplify.rs](../../crates/layer-engine/src/vector_stroke/path_simplify.rs) |
| Held shapes | [shape_snap.rs](../../crates/layer-engine/src/shape_snap.rs) |
| Paths, chunks, flattening | [authored/vector.rs](../../crates/layer-core/src/authored/vector.rs) |
| Crossings, erasing | [vector/erase.rs](../../crates/layer-core/src/authored/vector/erase.rs) |
| Areas between lines | [vector/faces.rs](../../crates/layer-core/src/authored/vector/faces.rs) |
| Stroke outlines | [vector/outline.rs](../../crates/layer-core/src/authored/vector/outline.rs) |
| Tiles, winding, capsules | [vector/tiles.rs](../../crates/layer-render-wgpu/src/vector/tiles.rs) |
| Coverage kernel | [vector/coverage.wgsl](../../crates/layer-render-wgpu/src/vector/coverage.wgsl) |
| Cache, damage, dragging | [scene/vectors.rs](../../crates/layer-render-wgpu/src/scene/vectors.rs), [scene/scale.rs](../../crates/layer-render-wgpu/src/scene/scale.rs) |

The tools are described in [Vector layers](../ui/vector-layers.md), and the
experiments behind the renderer are in the [performance
research](../history/vector-performance-research.md).
