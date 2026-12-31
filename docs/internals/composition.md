# Layer composition

[Editor internals](README.md)

A 4K window over 32 layers at 120 frames a second is 32 billion pixel blends a
second, and one frame of a stroke changes a few thousand pixels of one layer. The
whitepaper introduces [the two images around the working
layer](../engineering.md#two-images-around-the-working-layer) and [composing at the
resolution on screen](../engineering.md#compose-at-the-resolution-on-screen). This
page covers how a stack becomes an expression, which results are kept, how the
renderer knows a kept result is still current, and where the picture below 100%
differs from the exact one.

## From a stack to an expression

<p align="center"><img src="../assets/engine/composition-order.svg" width="880" alt="Seven layers and the tree they become. The masked layer D takes the clipped layer C, the result joins three Normal layers in a balanced tree, Multiply blends onto all of them, and layer A goes over the result."></p>

A clipped layer depends on the layer under it, an adjustment on everything under
it, and a Pass Through group on a backdrop outside itself. One traversal settles
the order for all of them. It walks a group from bottom to top and carries two
images, the composite so far and the open clipping run:

```text
layer image    pixels × mask, then the layer's own filters
clipped        blend into the open run, which keeps its alpha
not clipped    blend the open run onto the composite with the mode and
               opacity of its base, then open a new run
adjustment     blend the open run, then filter the composite
isolated group composed on transparent, then treated as a layer image
Pass Through   its layers continue on the parent's composite
```

A base's mode and opacity act after its clipped layers have joined it, so a
Multiply base multiplies with everything clipped to it. An adjustment reaches down
through Pass Through groups to the bottom of the nearest isolated group, because a
Pass Through group has no composite of its own.

A Pass Through group with opacity *o* or a mask *m* needs its backdrop twice. Its
layers are composed on a copy of the backdrop *B*, which gives *G*, and the change
they made is scaled:

```text
R = B + o·m·(G − B)
```

*G* already contains *B*. Blending *G* over *B* with source-over would count a
translucent backdrop twice.

The same traversal runs with three kinds of image. Document tiles use textures.
The screen builds expression nodes. Damage uses a radius, where the reach of
filters adds up along a chain and the larger branch wins at a blend.

In the expression, layers blended with Normal stay a flat list until something
needs their value. A group that is Normal, opaque and unmasked puts its layers in
its parent's list. When a run of *n* operands is closed, the lower branch gets the
largest power of two below *n*, and the same split applies inside each branch.

## Two halves around the working layer

<p align="center"><img src="../assets/engine/composition-halves.svg" width="880" alt="Left, 32 layers collapse to one image above the working layer and one below it, which two blends join with the layer. Right, a stroke crosses cells of 256 texels. The cells it touched have both halves, and only the rectangle around the newest dabs is blended."></p>

With every branch of a 32-layer tree cached, a cell of the screen holds up to 30
extra textures. The renderer used to do that. Now it cuts the tree at the working
layer and keeps two:

```text
cell = above over (layer over below)
```

Editing the working layer then costs two blends per cell for any number of layers,
whether the edit is a stroke or a change of its opacity. Results of filters, image
objects and vector layers are kept as well.

The cut relies on associativity, which restricts what may lie above. `below` is
evaluated as a whole and can contain anything. `above` has to make sense without
its backdrop, so every visible layer in it must be Normal, must not be an
adjustment, and must not clip to the working layer or anything lower. The working
layer itself is Normal, unclipped and has no filters of its own, and the groups
around it are Normal, opaque, unmasked and unfiltered. Pass Through counts as a
blend mode in both tests. If one fails, each touched cell evaluates the whole
expression, and its cost grows with the number of layers.

A cell is 256 × 256 texels at the level on screen. Opening a drawing builds no
halves. Choosing another layer, or the first edit, starts building them at rest,
nearest the pointer first. A stroke that arrives earlier builds them for the cells
its dabs reach.

Both blends are cropped to the rectangle that changed since the cell was last
drawn. Watercolor layers and, below 100%, moved layers redraw the whole cell. So
does every stroke in a drawing that contains an image object or a vector layer,
and there a half is only kept once a cell has needed it.

Damage is a list of rectangles. Two of them merge only if their union is a
rectangle itself:

```text
area(bounds(a, b)) = area(a) + area(b) − area(a ∩ b)
```

A merge never adds a pixel that was in neither.

## Names instead of dirty flags

<p align="center"><img src="../assets/engine/composition-names.svg" width="880" alt="Left, one changed tile renames the 2 × 2, 4 × 4 and 8 × 8 blocks that contain it. Right, a blurred page covers one 2 × 2 block and reads a ring of tiles around it. The changed tile is in that ring."></p>

With dirty flags, every kind of edit has to find every page it affects. Here each
page records a name for what it was made from, and it is current if the drawing
now gives it the same name:

```text
tile     mix(number of the write)
branch   mix(level, names of its four children)
node     mix(operation, parameters, names of its inputs over the
             region it reads)
```

No pixel is hashed. A process-wide 64-bit counter numbers each stored tile, and
the names are 128-bit values. Each layer keeps its tile names in a quadtree of 16
levels, in which a branch is named by its children, as in a Merkle tree. The tree
is persistent: a changed tile replaces the path above it, and frames and undo
steps share the rest.

A cell at level *L* covers 2ᴸ × 2ᴸ tiles, normally one node of that quadtree. A
single name answers whether any of the 256 tiles under a level-4 cell changed.
Filters widen the region they ask about ([planning
regions](filters.md#planning-regions)), which is why the changed tile in the
figure renames a page whose own tiles are the same. A filter that reads the whole
picture asks for the root.

Names are cached per node and region, each linked to the names built from it. When
only pixels changed since the last frame, comparing the old and new quadtrees
finds the changed tiles and skips every subtree with equal names. Names that read
a changed tile are dropped with everything built from them, and the rest carry
over.

`above over (layer over below)` and a balanced tree are different expressions of
the same picture. To keep the grouping out of the name, a Normal run is named by
its ordered operands, and choosing another layer renames no page.

A commit names its tiles before the GPU has quantized them. If a comparison then
finds that no stored value changed, the new name resolves to the old one and the
pages drawn from it stay current.

A stroke gives the working layer new names every frame. While its blends can be
cropped, it holds the pages it reads and draws its cells unnamed instead. They are
named when the stroke ends.

## Blending at the level on screen

<p align="center"><img src="../assets/engine/composition-level.svg" width="880" alt="Left, texels per screen pixel rise from one to two within each level, and the last fifth of each octave is shaded. Right, blue covers the orange half of a 2 × 2 block. Blending first gives half blue and half gray. Reducing first gives half blue, a quarter orange and a quarter gray."></p>

For a view transform with the linear part `[a c; b d]`, the largest singular value
has a closed form:

```text
s = ½·(hypot(a + d, b − c) + hypot(a − d, b + c))
L = the largest level in 0…4 with s·2ᴸ ≤ 1
```

Down to a zoom of 1/32, a screen pixel then spans one to two texels, and one
bilinear read covers it. Trilinear filtering would mix two levels at every zoom.
Compared with a true area average, the finer level alone is closer until the pixel
spans almost two texels, so the presenter mixes in the next level only during the
last fifth of an octave, shaded in the figure.

Composing at full size and reducing the result would make every changed cell read
all of its layers' document pixels, 256 per texel at level 4. Each layer is
reduced instead, and its reduced page is kept. A texel at the right or bottom edge
may cover fewer document pixels and is weighted by the area it has.

This changes the answer. With ⟨·⟩ as the mean over the pixels of one texel, a
Normal layer *S* with coverage *α* over *D* gives:

```text
blend, then reduce   ⟨S⟩ + ⟨D⟩ − ⟨α·D⟩
reduce, then blend   ⟨S⟩ + ⟨D⟩ − ⟨α⟩·⟨D⟩
difference           cov(α, D)
```

Even Normal is inexact where an edge of the layer and an edge of its backdrop fall
in the same texel. In the figure, orange that is completely hidden contributes a
quarter of the texel, which is the largest covariance two values between 0 and 1
can have. The error is zero wherever either one is constant across the texel.
Masks are off by cov(*m*, *S*), an opaque Multiply layer by cov(*S*, *D*). Opacity
scales a layer and adds no error.

Layer offsets are whole document pixels, so a moved layer's tiles rarely line up
with the cells. Its levels are built on a grid shifted by the offset modulo 256.
Each texel then averages the same document pixels as the composite's texel, and
one tile of that grid reads up to four of the layer's own. While the layer is
being dragged, that shift would change in every frame. The levels stay on their
last grid, one level finer than the view, and are resampled.

Below 100% the reduced result is final. At rest, only filters that need document
pixels are [evaluated again from them](filters.md#exact-pages-at-rest). At 100%
nothing is reduced, but pages drawn during a stroke may be in 16-bit float. Once
the pen is up, they are composed again from stored tiles in 32-bit float. Drawings
with image objects or vector layers skip that step.

## Blend equations

<p align="center"><img src="../assets/engine/composition-blend.svg" width="880" alt="Left, a pixel split by the coverage of source and backdrop into S alone, D alone, the blend B of both, and nothing. Center, the same for a clipped layer, without S alone. Right, white over black against its opacity: a straight line in Perceptual and a curve above it in Linear."></p>

Layers hold premultiplied color, but a blend function *B* is defined on straight
color. The Porter–Duff model treats the two alphas as independent coverage, which
splits the pixel into the areas in the figure. With *S* and *D* premultiplied:

```text
layer    C = (1 − αd)·S + (1 − αs)·D + αs·αd·B(S/αs, D/αd)
         α = αs + αd − αs·αd

clipped  C = (1 − αs)·D + αs·αd·B(S/αs, D/αd)
         α = αd
```

For Normal, *B* returns its first argument, and the divisions cancel to `S + (1 −
αs)·D`, or `αd·S + (1 − αs)·D` when clipped. An operand with zero alpha is skipped
before any arithmetic, so a backdrop under an empty area keeps its exact bits.

Two modes for light leave this form. Add (Glow) sums premultiplied values and
alphas up to full coverage. Glow Dodge gives Color Dodge the premultiplied source,
so lowering its opacity weakens the dodge itself instead of fading its result.

At document resolution, layers hold linear light in every document. A Perceptual
document blends on its transfer curve, and its composite holds the encoded values
premultiplied:

```text
composite = enc(c/α)·α
```

Each layer is encoded once as it enters the composite, and the presenter decodes
once at the end. Blends, masks, fades and opacity all act on encoded values, and
50% white over black encodes to 0.5 instead of 0.74 on the sRGB curve. When a
layer is reduced for the screen, its pixels are encoded before they are averaged,
as they are when an exact composite is reduced. Floating-point documents always
blend in linear light.

## Splitting up a frame

At level 4 a cell covers 16 × 16 document tiles. Under 32 full layers those are
8,192 tiles, or 8 GiB as `RGBA32Float`.

A cell is therefore admitted as a unit. Its output, one reduced page per layer,
its scratch and the decoded tiles of one coordinate are reserved before anything
is drawn. The renderer then walks the document's tile coordinates row by row. At
each it decodes that tile of every layer, reduces them into the layers' pages and
reuses the decoded slots. Under 32 full layers that is 32 MiB. Under fewer, the
next coordinates are decoded in advance until 16 MiB is held. The walk can stop
after any coordinate and continue in a later frame, and the cell is blended when
its pages are complete.

At 100% there is one tile per layer, and the cost is in the blends. Each separate
pass would read and write a 1 MiB composite. A run of Normal layers is folded in
one compute pass for every 16 input textures instead:

```text
acc ← backdrop
for each layer, bottom to top:  acc ← src + acc·(1 − src.α)
write acc
```

A layer takes one to three inputs: its pixels, the live stroke and its mask. The
running composite stays in a register. Tiles of 8-bit layers are read in their
stored form and decoded in the shader, which is 256 KiB each instead of 1 MiB.

Other nodes need scratch textures. Of a blend's two inputs, the one that needs
more scratch is evaluated first, because the other then runs while only one
finished image is held. This is Sethi–Ullman ordering, known from register
allocation.

How much of this fits in one frame is a matter of [pacing](filters.md#pacing), and
a refused cell [waits for room](memory.md#waiting-for-room).

## Where the code is

| Part | Files |
| --- | --- |
| Evaluation order | [scene/stack.rs](../../crates/layer-render-wgpu/src/scene/stack.rs) |
| Expression, balanced runs, halves | [scene/scale/graph.rs](../../crates/layer-render-wgpu/src/scene/scale/graph.rs), [scene/vectors.rs](../../crates/layer-render-wgpu/src/scene/vectors.rs) |
| Tile names and their quadtree | [raster/contents.rs](../../crates/layer-core/src/raster/contents.rs) |
| Page names, page store | [scene/scale/signatures.rs](../../crates/layer-render-wgpu/src/scene/scale/signatures.rs), [pages.rs](../../crates/layer-render-wgpu/src/scene/scale/pages.rs) |
| Cells, levels, damage | [scene/scale.rs](../../crates/layer-render-wgpu/src/scene/scale.rs), [display_mips.rs](../../crates/layer-render-wgpu/src/display_mips.rs), [scene/scale.wgsl](../../crates/layer-render-wgpu/src/scene/scale.wgsl) |
| Strokes and work at rest | [scene/scale/contact.rs](../../crates/layer-render-wgpu/src/scene/scale/contact.rs), [refinement.rs](../../crates/layer-render-wgpu/src/scene/scale/refinement.rs) |
| Reducing layers tile by tile | [scene/scale/cell_plan.rs](../../crates/layer-render-wgpu/src/scene/scale/cell_plan.rs), [sources.rs](../../crates/layer-render-wgpu/src/scene/scale/sources.rs) |
| Folding Normal layers | [scene/fold.rs](../../crates/layer-render-wgpu/src/scene/fold.rs), [scene_fold.wgsl](../../crates/layer-render-wgpu/src/scene_fold.wgsl) |
| Blend modes | [blend_modes.wgsl](../../crates/layer-render-wgpu/src/blend_modes.wgsl) |
| Showing the result | [present.wgsl](../../crates/layer-render-wgpu/src/present.wgsl) |
