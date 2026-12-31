# Transforms and resampling

[Editor internals](README.md)

A half-pixel shift with a bilinear filter leaves 71% of the contrast in a
pattern that repeats every four pixels, and five such shifts leave 18%. While a
transform is open, every pose is therefore drawn from the layer as it was when
the transform began, and Apply resamples it once. This page covers the filters,
the maps, and how a layer with more pixels than one shader pass can read is
resampled without seams. Liquify keeps a displacement map instead of an equation
and has [its own page](liquify.md).

## Choosing a kernel

<p align="center"><img src="../assets/engine/transforms-kernels.svg" width="880" alt="Left, the weights of the bilinear, Catmull-Rom and Lanczos-3 kernels. Right, an enlarged edge: Lanczos-3 overshoots on both sides of each step, and the clamped result stays between the source values."></p>

For each output pixel, the shader maps the pixel's center back into the source
and filters the pixels around that position:

| Filter | Reads | Kernel |
| --- | --- | --- |
| Nearest | 1 pixel | none |
| Linear | 2 × 2 | bilinear |
| Bicubic | 4 × 4 | Catmull-Rom |
| Lanczos | 6 × 6 | Lanczos-3, normalized to a sum of 1 |

Scaling and rotating start with Linear, and Distort and Warp with Bicubic.

Catmull-Rom and Lanczos have negative weights, which overshoot beside an edge.
In premultiplied color, an overshoot can also produce coverage above 1, or a
color brighter than any in the source once it is divided by its alpha. The
result is limited by the four nearest source pixels *t*:

```text
v     = clamp(Σ w·t, min(t₁…t₄), max(t₁…t₄))         per channel
v.a   = clamp(v.a, 0, 1)
v.rgb = min(v.rgb, v.a · max(tᵢ.rgb / tᵢ.a))
```

The clamp also removes a real peak that falls between two pixels.

Every source pixel is multiplied by the selection's coverage before it is
filtered. The edge of a selection then goes through the same kernel as the paint
inside it.

### Averaging where the map shrinks

At a reduction to one eighth, an output pixel covers 8 × 8 source pixels, and
the widest kernel above reads 6 × 6. Where the map shrinks, the pixel is instead
the average of a grid of bilinear samples spread over its own area:

```text
n = clamp(⌊|∂s/∂x| + ½⌋, 1, 16)      samples along the output's x axis
m = clamp(⌊|∂s/∂y| + ½⌋, 1, 16)      samples along the output's y axis
```

Here *s* is the source position. The two counts are independent, so a layer
squeezed to a tenth of its width takes 10 × 1 samples and stays sharp
vertically. The chosen kernel runs only where both counts are 1. Nearest never
averages.

A layer that isn't rotated can shrink to one sixteenth without skipping a source
pixel, since the samples are less than 1.5 pixels apart. Beyond that the grid
spreads out. At 1/32 its samples are two pixels apart, and a checkerboard of
single pixels can come out black or white instead of gray.
[Image objects](#image-objects) use a kernel with no such limit.

## Resampling a layer in pieces

<p align="center"><img src="../assets/engine/transforms-split.svg" width="880" alt="A 512 pixel output block divided into five jobs, each labeled with the number of pages it reads, at most 16. The highlighted job maps to a tilted square that touches 16 source pages."></p>

A 6000 × 4000 layer is stored in 384 pages of 256 × 256 pixels, and a shader can
bind 16 textures on every platform the editor supports. The output is therefore
divided into jobs that each need at most 16 pages, starting from blocks of
2 × 2 output pages:

```text
split(region):
    pages = output pages under region ∪ source pages under footprint(region)
    if |pages| ≤ 16:  emit the job
    else:             halve the longer side, on a page boundary if it crosses one
```

The output's own pages count because a job also writes the pixels that stay. The
cut and the placement are one operation, with *sel* the selection's coverage:

```text
out = moved + original · (1 − sel) · (1 − moved.a)
```

A page missing from the list would read as transparent and leave a notch in the
result. The footprint is the bounding box of the region's mapped corners, grown
by the kernel's reach and by a bound on the shader's rounding:

```text
s = a·x + c·y + t      |error| ≤ 4ε (|a·x| + |c·y| + |t|)      ε = 2⁻²³
```

The jobs leave no seams because nothing in the shader depends on the job. Each
pixel computes *s* from the same matrix and its own position in the layer, and
fetches source pixels by layer coordinate. Hardware filtering isn't used, since
the pixels under one kernel can lie in four different pages. In its place, the
shader looks for one page that holds the whole kernel and searches the list
pixel by pixel only when there is none.

One render pass per page would mean 384 passes for this layer. Jobs draw into an
atlas instead, 4 × 4 pages for `RGBA32Float`, which is then copied to the pages.
A page that is both source and output is copied before the first write. All
others are read in place.

## Perspective

<p align="center"><img src="../assets/engine/transforms-perspective.svg" width="880" alt="A checkerboard plane in perspective with three marked pixels. In the source, the nearest pixel covers about two pixels and takes 2 by 1 samples, the middle one takes 3 by 5, and the one near the horizon takes 5 by 10."></p>

Distort maps the layer's rectangle to four dragged corners. The 3 × 3 matrix has
a closed form, and the shader applies its inverse at each pixel:

```text
[X Y W] = M⁻¹ [x y 1]        s = (X, Y) / W

∂s/∂x = ((M⁻¹₀₀, M⁻¹₁₀) − s · M⁻¹₂₀) / W
```

The derivative is exact at each pixel, so the sample counts follow the
foreshortening. In the diagram, one pixel of the plane averages 2 × 1 samples and
another 5 × 10. Where *W* ≤ 0 the pixel lies beyond the horizon and is
transparent.

A dragged corner stops at two limits. One is the shape. The four corners must be
convex, and the largest *w* among them may be at most 1,024 times the smallest.
Past that ratio the shape is numerically a triangle.

The other is the page count. A corner close to the line through
its two neighbors squeezes the layer so hard that a single output pixel can read
more than 16 pages, and a pixel can't be split. When only the planner checked
this, it failed in the middle of a frame and the canvas stopped. Each pose is
checked before it is accepted. The steepest derivative over a 16 × 16 grid of
the source bounds the pages one pixel can reach, and the handle stays at the
last pose that needs fewer than 16.

## Mesh warp

<p align="center"><img src="../assets/engine/transforms-mesh.svg" width="880" alt="A bent 3 by 3 mesh with one node dragged over its neighbors, the triangles it is cut into, and the texture of source positions they are drawn into. Pixels where the mesh folds over itself are orange."></p>

Warp bends the layer with a grid of cubic Bézier patches, from 3 × 3 to 32 × 32.
The patches give the output position of a source point. Resampling needs the
opposite, which has no closed form, and where the mesh folds over itself an
output pixel has several source points.

Solving for the source point at each pixel would take a search for the patch and
then Newton's method, and would still have to choose between the solutions at a
fold. The renderer draws the mesh forward instead. The patches are cut into
triangles whose vertices sit at output positions and carry source positions, and
the GPU interpolates these into an `RG32Float` texture. The resampling pass is
the same as before, except that it reads *s* from this texture. The texture takes
one of the 16 bindings and covers 4 × 4 output pages at a time.

The number of triangles follows from a bound on the distance between a flat
triangle and the curved patch, for *n* × *m* steps per patch:

```text
error ≤ (6·Bᵤ/n² + 18·T/(n·m) + 6·Bᵥ/m²) / 8

n ≥ √(2.25·Bᵤ/e)      m ≥ √(2.25·Bᵥ/e)      n·m ≥ 6.75·T/e
```

*Bᵤ* and *Bᵥ* are the largest second differences of the control points along
each axis, and *T* is the largest twist. Each term gets a third of the tolerance
*e*, which is half an output pixel. The steps stop at 64 per patch and 1,024 per
axis, so an extreme warp can exceed the tolerance.

Neighboring patches share the control points on their border, and all triangles
come from one grid of vertices, so there are no cracks between patches. Dragging
a node moves its tangent handles too, and the four inner points of each patch
follow as in a Coons patch.

Triangles are drawn row by row without a depth test, and at a fold the last one
wins. Each window of 4 × 4 pages draws its triangles in that same order, so a
fold that crosses two windows matches. A job's source pages are collected
triangle by triangle. If two distant parts of the layer land on the same output
pixels, the pages between them aren't bound.

An extra ring of triangles continues at least two pixels past the edge of the
mesh. The kernel finds transparent pixels there and softens the edge, which
would otherwise end in a staircase.

Sample counts come from the difference between neighboring positions in the
texture. Along a fold that difference spans two sheets of the mesh, and the
pixels on the fold average what lies between them.

## Image objects

<p align="center"><img src="../assets/engine/transforms-objects.svg" width="880" alt="One output pixel outlined in orange over the source. Settled, a tilted tent weights 45 source pixels. Moving, four pixels of a half-size level are blended."></p>

An image object keeps the imported file and a map, so rotating it ten times
costs no quality. It is resampled again at every zoom level, and a 6000 px photo
shown 200 px wide covers 30 × 30 source pixels per output pixel. Its Linear
filter is a tent stretched to the pixel's footprint. *A* is the 2 × 2 part of the
inverse map, *q* the source position and *p* a source pixel's center:

```text
A = U · diag(s₁, s₂) · Vᵀ
S = U · diag(max(1, s₁), max(1, s₂)) · Uᵀ

r     = S⁻¹ (p − q)
w     = max(0, 1 − |r.x|) · max(0, 1 − |r.y|)
color = Σ w·t / Σ w
```

*S* only stretches, so an image that is rotated or enlarged gets plain bilinear
filtering. When it is reduced along one axis, the tent widens along that axis
and no other. The sums run over every source pixel under the tent, about
4·*s₁*·*s₂* of them. All weights are positive, so nothing rings. Positions
outside the image count in Σ *w* as transparent, which fades the edge.

Each output pixel keeps its two sums in 32 bytes. Source tiles can then be added
one at a time, in whatever order
[the decoder](memory.md#decode-order-and-prefetch) delivers them, and the
division comes last.

The map is composed and inverted in Float64. It is then re-centered on the block
being drawn, so that Float32 in the shader only holds small offsets. Nearest
needs more than that, because one rounding error picks the wrong pixel. Its
source coordinates are computed in Float64 on a worker thread and uploaded as
integers.

### While an object moves

Each pose of a drag would need the full sum again. A moving object, or one whose
exact result isn't ready, takes four samples from a mip level instead:

```text
level = clamp(round(log₂ s₂), 1, 8)      s₂ = the smaller stretch
```

Using the smaller stretch keeps the detail along the axis that is reduced less,
and the other axis aliases until the exact result replaces it. Tiles are always
decoded at full size and reduced into the levels that are waiting for them. If
the level isn't ready, the next finer one is used, then a coarser one, then a
copy of the whole image that is at most 256 px on a side. Exports and edits never
read these levels. Nearest never uses them either, and aliases when it is
reduced, which pixel art relies on.

## Preview and Apply

At 100% and closer, a transform preview is drawn into the layer's own pages with
the final kernel. During a drag, Bicubic and Lanczos fall back to Linear and the
sample counts stop at 4 per axis. When the handle is released, the pages are
drawn again in full. For transformed selections, Apply keeps those pages if the
map, selection, sample count and source are still the same, and otherwise
renders them from the original. A whole layer is rendered in the background into
new tiles, which replace the old ones together. If it only moved by whole
pixels, its offset changes and no pixel is touched.

Zoomed out, a drag frame costs one pass at screen resolution. It reads a copy of
the layer reduced to this level, which is made again only when the drag enlarges
the layer enough to need a finer one:

```text
level = clamp(⌊view level − log₂(largest magnification)⌋, 0, 4)
```

If the selection leaves pixels in place, the level is one finer, and the moved
and kept pixels are reduced into separate images. Each frame then multiplies the
reduction, the transform, the layer's placement and the view into a single
matrix, and samples the reduced copy's mip chain once per screen pixel, or 2 × 2
times at its edges. The mip level follows the larger stretch of the map, so a
strongly squeezed layer looks softer during the drag than after Apply.

### Layers too large to copy

For a layer enlarged by the transform, the level can be 0, and a full-size copy
of a 6000 × 4000 layer is 366 MiB. If the copy doesn't fit the display's memory
or the largest texture, the renderer keeps a half-size mip chain of the whole
layer and up to 48 full-size pages in an atlas, found through a hash table. Each
screen region is halved until the pages it needs fit in the atlas. Interval
arithmetic over the region gives the range of mip levels its pixels can ask for,
and a region that never goes below level 1 needs no full-size pages. The region
is drawn into a private texture and copied to the screen's page in one step, so
a frame never shows part of an old pose.

### Edits to the whole canvas

Image Size and Straighten resample each layer at most once:

| Layer | Result |
| --- | --- |
| Image object | The new map is multiplied into the stored one. |
| Photo with no paint on it | Resampled in its own color space and bit depth. |
| Photo with paint on it | Photo and paint are merged and resampled together. |

Flips and quarter turns of the canvas move pixels without filtering them. A
linked mask uses its layer's map, shifted by the offset between the two.

## Where the code is

| Part | Files |
| --- | --- |
| Maps and the page limit | [affine.rs](../../crates/layer-core/src/affine.rs), [projective.rs](../../crates/layer-core/src/projective.rs), [warp.rs](../../crates/layer-core/src/warp.rs) |
| Kernels and averaging | [pixel_transform.rs](../../crates/layer-render-wgpu/src/pixel_transform.rs), [pixel_transform/](../../crates/layer-render-wgpu/src/pixel_transform/) |
| Jobs, footprints, atlas | [paint_transform/snapshot.rs](../../crates/layer-render-wgpu/src/paint_transform/snapshot.rs), [paint_transform.rs](../../crates/layer-render-wgpu/src/paint_transform.rs) |
| Mesh triangles and source positions | [paint_transform/mesh.rs](../../crates/layer-render-wgpu/src/paint_transform/mesh.rs), [mesh_positions.wgsl](../../crates/layer-render-wgpu/src/mesh_positions.wgsl) |
| Image objects | [object_sampling.rs](../../crates/layer-render-wgpu/src/object_sampling.rs), [object_sampling.wgsl](../../crates/layer-render-wgpu/src/object_sampling.wgsl), [object_image_mips.rs](../../crates/layer-render-wgpu/src/object_image_mips.rs) |
| Drag preview | [paint_transform/sampling.rs](../../crates/layer-render-wgpu/src/paint_transform/sampling.rs), [mapped_sample.wgsl](../../crates/layer-render-wgpu/src/mapped_sample.wgsl), [scene/resample.rs](../../crates/layer-render-wgpu/src/scene/resample.rs) |
| Large layers | [paint_transform/fine.rs](../../crates/layer-render-wgpu/src/paint_transform/fine.rs), [fine_demand.rs](../../crates/layer-render-wgpu/src/paint_transform/fine_demand.rs), [region_batches.rs](../../crates/layer-render-wgpu/src/paint_transform/region_batches.rs) |
| Canvas edits | [canvas_geometry.rs](../../crates/layer-core/src/canvas_geometry.rs), [sample_remap.rs](../../crates/layer-core/src/sample_remap.rs), [snapshot/resample_image.rs](../../crates/layer-render-wgpu/src/snapshot/resample_image.rs) |
