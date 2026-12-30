# Stamp brush engine

[Editor internals](README.md)

A stamp brush lays copies of a tip image along the path, close enough to read as
one mark. At the default 12% spacing a point on the path lies under about eight
stamps, and a spray can drop 100 prints at each step. The
[whitepaper](../engineering.md#stamp-brushes-binning-with-an-error-bound) has the
short version of this page.

## Buildup rules and stamp order

<p align="center"><img src="../assets/engine/stamps-order.svg" width="880" alt="Two capped stamps overlap at 0.75 coverage in one order and 0.5 in the other. A chart shows coverage after repeated stamps under the four rules."></p>

Each pixel of a stroke holds a coverage *s*. A stamp arrives there with a weight
*w* = flow × tip × grain, and the brush's rule combines the two:

```text
Flow      s ← s + w(1 − s)           opacity is folded into w
Uniform   s ← s + w(c − s)  if s<c   c is the stamp's opacity
Max       s ← max(s, w)
Gradual   s ← s + w(1 − s)²
```

Flow and Max give the same coverage in any order. Uniform does too while every
stamp has the same *c*. When pressure drives opacity, each stamp has its own. In
the figure stamp A has *w* = 1, *c* = 0.5 and stamp B has *w* = 0.5, *c* = 1. B
still adds paint over A, but A finds the pixel already at its cap and adds nothing
over B. Gradual depends on order wherever two weights differ. Once stamps differ
in color, Flow does too.

Order-free approximations of a cap per stamp were simulated and missed by 47 to
190 of 255 levels, so every path below replays stamps in order. That rules out
instanced quads with hardware blending. Blend state can't express the cap or the
squared term, and a quad would fetch paper grain once per stamp where a kernel can
fetch it once per pixel. It also rules out merging a frame's stamps into one
larger stamp. Drawing fewer, heavier stamps leaves scallops along a crisp edge.

Under the symmetry ruler, the mirrored copies of one contact must not build up on
each other where they meet. Each copy steps from the coverage before the contact,
and the strongest result stays. The lowest mantissa bit of one axis component in
the stamp's record marks the copies that join an earlier one.

## Binning into tiles

<p align="center"><img src="../assets/engine/stamps-tiles.svg" width="880" alt="Three rotated stamps over a grid of 64 pixel tiles. Tiles inside a bounding box that the ink misses are dropped. Each remaining tile has a run of records in stroke order, which the kernel folds into one write."></p>

A 1024 px stamp covers a million pixels, and a pixel should test only the stamps
that can reach it. The CPU sorts each batch into square tiles of document pixels.
Large tiles make pixels test stamps that miss them, and small tiles need more
copies of each record. The batch takes the side *S* with the lowest

```text
cost(S) = Σ tiles(S) · (S² + 512)      S ∈ {16, 32, 64}
          over the stamps' bounding boxes
```

where 512 charges every stamp in a tile a fixed cost, in pixels. Averaged over
alignment, a stamp's box switches from 16 to 32 px tiles near 24 px across and from
32 to 64 px near 176 px.

Binning is a counting sort. One pass counts stamps per tile, a prefix sum assigns
each tile a range, and a second pass fills the ranges in stroke order. A stamp's
record is copied into every tile it reaches, so the kernel reads one contiguous
run and follows no index:

```text
stamp   32 B   center, two inverse axes, flow and cap, mip level and edge
extra   80 B   color, grain transform and mip level, fades
job     32 B   tile origin, slot, first record, count
```

Flow and cap pack into one word as two 16-bit integers, mip level and edge into
another as two half floats. When stamps carry their own color or grain, that last
word becomes an index into the 80-byte records, which are stored once per stamp.

Each tip image's rectangle of nonzero texels is measured when it loads. A tile
inside a stamp's bounding box is still dropped when it misses that rectangle in
the stamp's own rotated frame. The two tests together are the separating-axis test
for rectangles. The rectangle is padded by two texels at both mip levels that
filtering may read.

### One write per pixel

One compute dispatch runs over the tiles. For a single-color stroke each
invocation owns four pixels in a row, whose four 16-bit coverages fill one 64-bit
element. One record load then serves four pixels, and no two invocations write the
same word. The color kernel owns two pixels. Coverage stays in `f32` registers
through the whole run and is rounded once, at the final store. Grain fixed to the
canvas is sampled once before the loop.

For coverage, Uniform and Gradual load the stored value first. Flow and Max
accumulate the batch from zero and combine it with the stored value at the end, so
a pixel the batch misses never reads the stroke buffer.

## The stroke buffer

<p align="center"><img src="../assets/engine/stamps-buffer.svg" width="880" alt="During the stroke the layer page is unchanged and slots of stroke paint are resolved over it. At pen up new pages replace the old. Bars compare the size of one slot in each format, from 2 to 64 KiB."></p>

Opacity, blend mode, a second tip and edge effects apply to the stroke as a whole,
so its paint stays apart from the layer until the pen lifts. A full-canvas stroke
on 4096 × 4096 would take 256 MiB if every pixel held float color. The buffer
allocates 64 × 64 slots only where stamps land, 16 to a 256 px layer page, and
starts in the smallest format that is exact enough:

| Slot | Contents | Used when |
| --- | --- | --- |
| Coarse | 32 × 32 coverages | the error bound below holds |
| Coarse × 4 | 32 × 32 × 4 coverages | the same, with paper grain |
| Coverage | 16-bit integer | the stroke has one color, or erases |
| Color | 4 × 16-bit integer, premultiplied | color varies |
| HDR | half-float RGB, 16-bit integer alpha | a color leaves [0, 1] |
| Float | 4 × `f32` | a component exceeds 65,000, or flow or opacity is under 1/32,768 |

A stroke only moves down this table. When a stamp needs more than the current
format holds, a compute pass converts every slot, turning coverage into color by
multiplying in the stroke's color so far.

Integers suit coverage because their steps are even. Near *s* = 1 a half float
steps by 1/2048, 32 times coarser than 16-bit unorm, and that is where a light
stroke's increments are smallest. When each store holds one new stamp, rounding to
one of *M* steps swallows any increment under half a step, and Flow stalls at

```text
s = 1 − 1/(2·M·w)      w = 0.5%:   0.61 at M = 255,   0.998 at M = 65,535
```

Slots live in a storage buffer that starts at 64 slots and doubles. It holds at
most 65,520, the largest multiple of a page's 16 under the 65,535 workgroups one
dispatch dimension allows. When it is full, a second one is added. A page's 16
slots always share a buffer.

### Resolve and merge

While you paint, composition resolves each touched page from the original layer
pixels and the slots. Per-stroke grain, the second tip, edges, opacity and blend
mode are each applied once per pixel here, however many stamps overlap. A page's
resolve sees 6 × 6 slots, its own 16 and a one-slot border, because interpolation
reaches across page boundaries. An 8-bit page that has to be loaded for this is
read as it is stored, a quarter of the size of float color, and the shader
decodes it.

At pen-up the finished stroke stays on screen through that resolve. Meanwhile the
same shader writes the touched pages into a small window of spare surfaces, hands
them to the saver and uses the window again. Its first pages are reserved at
pen-down, and it may grow to half of the free room. Each step holds as many pages
as take half a display frame on this card. A card that hasn't been timed yet
starts with one page and doubles from there, and at most two steps are on the GPU
at once. A stroke that fits into the pen-up frame finishes there. The layer
switches to the new pages in one step after the last one, so it never shows a
half-merged stroke.

Mixing stamps, which pick up paint from the canvas, use the same slots, tips and
resolve. In Normal blending their slots begin as a copy of the layer, and a
separate 16-bit field tracks how much the stroke has covered. A pickup should see
earlier deposits, so most of these brushes run one stamp per pass, or three when
spacing is under 8% of the diameter.

## Accumulating on a coarse grid

<p align="center"><img src="../assets/engine/stamps-coarse.svg" width="880" alt="A pixel interpolates four points of a grid four pixels apart. Coverage against paper grain is a curve through four stored values, above a straight line. An error bound rises with each stamp until it crosses 2/255."></p>

A 256 px tip drawn at 2048 px changes by at most one texel step every eight
pixels. Running the ordered loop on a grid 4 px apart needs 1/16 of the tip reads,
and bilinear interpolation fills in the rest at resolve.

Paper grain breaks this, because it varies at every pixel and doesn't factor out
of the buildup. For Flow with grain depth *d* and grain value *g*, *n* stamps give

```text
s(g) = 1 − ∏ᵢ (1 − bᵢ(1 − d + d·g))      bᵢ = flow × tip
```

Multiplying the finished coverage by the grain instead gives the dashed line in
the figure. For 16 stamps of 5% flow it is up to 14 of 255 levels too light. But
*s* is a smooth polynomial in *g*, so each grid point runs the loop at *g* = 0, ⅓,
⅔ and 1. One tip read updates all four values. At resolve every pixel interpolates
the four between grid points, then evaluates the cubic through them at its own
full-resolution grain. The cubic is exact for up to three stamps. Max commutes
with the multiplication and needs one value.

### The error bound

The CPU keeps running sums per 64 px block and adds each stamp to every block it
reaches. For Flow:

```text
space   = (h/√2) · Σ bᵢ·L/mᵢ
sample  = Σ bᵢ·(L·√2/16 + 1/510)
grain   = min( max dᵏ·Eₖ , (d·Σbᵢ)⁴/1944 )      k ≥ 4
bound   = γ·( space + grain + (Λ + 1)·sample + rounding )  ≤  2/255
```

- *h* is the grid spacing, *L* the largest step between neighboring tip texels and
  *mᵢ* the magnification. `space` is the worst bilinear error for a function that
  can't change faster than *L/mᵢ* per pixel.
- `sample` allows a sixteenth of a texel of filtering error on each axis and half
  a level of the 8-bit tip.
- In `grain`, 1/1944 is the remainder coefficient of a cubic through four evenly
  spaced points. *Eₖ* is a table of the worst error of the same interpolation on
  *gᵏ*, which caps the term however many stamps land.
- *Λ* = 1.632 is the Lebesgue constant of the four points, the most a cubic
  through them can amplify errors in its values. It is 1 without grain.
- *γ* is the steepest slope from encoded to linear light, 2.4/1.055 for a
  Perceptual sRGB document. It is 1 for Linear documents, masks and erasers.

Uniform scales the terms by the largest cap, and Max replaces the sums with
maxima. A stroke tries 4 px, then 2 px. It needs one color, a tip with an empty
border magnified at least that much, and either no grain per stamp or grain that
multiplies and is fixed to the canvas. If a later stamp breaks the bound, the same
interpolation runs once for every pixel into full-resolution slots, and the stroke
continues there. No stamps are replayed.

The bound is pessimistic, because it adds linearly while real coverage saturates.
Even with a flat tip and no grain, the half level of tip error limits Σ*bᵢ* in a
block to 1.85 in a Linear document and 0.73 in a Perceptual sRGB one. The coarse
grid serves large, soft, light strokes, and dense ones run at full resolution.

## Previews when zoomed out

<p align="center"><img src="../assets/engine/stamps-preview.svg" width="880" alt="The painted part of a stroke covers hundreds of 64 pixel slots at full resolution. The predicted end covers 18 slots at quarter resolution."></p>

The end of a live stroke is provisional. Predicted samples and unsettled tapers
are redrawn every frame. Normally the preview copies the painted slots it touches
and stamps on the copies, which is right for every rule. A 1024 px stamp touches
about 290 slots, though, and at 25% zoom the screen has one pixel for every 16
painted.

At 50% zoom or less, stamps of 256 px and up are therefore binned at 1/2 or 1/4
scale, in slots of their own that start empty. One slot at 1/4 scale covers a
whole 256 px page. Composition joins the two parts, with *c* painted and *p*
predicted:

```text
Flow   s = p + c(1 − p)
Max    s = max(c, p)
```

Uniform and Gradual can't be split into two groups and joined later, so they keep
full-resolution previews. So do strokes in HDR color and strokes with a selection,
a second tip, edge effects or per-stroke grain. Composition reads the nearest
preview texel. A preview that needs more than 1024 coverage slots or 256 color
slots moves to coarser levels, up to one beyond the screen's.

Accepted paint always lands at full resolution in the same frame. Painting it at
display resolution and catching up from a log of stamps was built and dropped. It
used more GPU time per stroke, and nothing limited the work left at pen-up.

When the GPU falls behind, no new predicted stamps are added. The preview draws as
many as were already showing beyond the painted end, so the tip of the line holds
its place. Real input held back for a taper is always drawn.

## Second tips

A second tip has its own image, size, spacing, scatter, grain and rule. Its stamps
are binned separately, with their own tile size, and accumulate through the same
kernel into a second coverage field *q*. The two meet once per pixel at resolve:

```text
Normal      s' = s + k·q·(1 − s)
all others  s' = mix(s, join(s, q), k),  0 where s = 0
```

Only Normal can paint outside the main tip. Color dodge, Difference and four other
joins that raise coverage scale the increase by min(*s*/(4/255), 1), which keeps
them continuous where the main tip fades to zero.

If the second tip has opacity, a cutoff or per-stroke grain of its own, those go
into another field. The raw one stays untouched, because the next batch has to
continue from it.

## Sampling tips and grain

The mip level of a tip comes from its size on the CPU and travels in the record. A
squashed tip has two texel rates, and trilinear filtering takes one level.
Choosing it for the thin axis blurs the bristles along the wide one. The level is

```text
lod = max( log₂(long-axis rate), log₂(thin-axis rate / 2.3) )
```

which lets the thin axis undersample by up to 2.3 texels per pixel in exchange for
detail along the other, in one read.

A tip image drawn with a radius of one pixel or less can't show its shape. It
becomes a soft disc carrying the image's average coverage. A round tip with a
smaller radius is widened to one pixel and its opacity reduced to match. Without
this, a 1 px line along a pixel boundary would miss every pixel center.

Grain that moves with the stamp also gets its mip level on the CPU. Deriving it in
the kernel from the grain transform hung one mobile driver, while the same value
read from the record ran normally.

## Kernels per brush

One kernel that handled every tip, grain and blending route would make each brush
pay for the registers of paths it never takes. The accumulation kernel is compiled
separately for each slot format, with and without paper texture. Four WGSL
`override` constants specialize it further: imported-brush math, unfiltered grain,
feedback from the canvas and symmetry copies. A format that ignores a constant
shares the pipeline, and plain color has a shorter kernel of its own. The buildup
rule and grain mode stay in a uniform, so changing them compiles nothing.

The resolve shader is split by route the same way. One general resolve would carry
every blend, edge and mixing path, and a brush's first stroke would wait seconds
for it to compile on some tablets. Selecting a brush prepares the kernels its
strokes will dispatch, using the same rule that picks the slot format while
drawing.

## Where the code is

| Part | File |
| --- | --- |
| Stamp geometry, mip levels, tile cost | [layer-render/src/lib.rs](../../crates/layer-render/src/lib.rs) |
| Nonzero tip rectangles | [tip_bounds.rs](../../crates/layer-render/src/tip_bounds.rs) |
| Records, formats, counting sort | [stamp/binning.rs](../../crates/layer-render-wgpu/src/stamp/binning.rs) |
| Slots and buffers | [stamp/pool.rs](../../crates/layer-render-wgpu/src/stamp/pool.rs) |
| Error bound | [stamp/qualify.rs](../../crates/layer-render-wgpu/src/stamp/qualify.rs) |
| Buildup rules and tips | [stamp/tip.wgsl](../../crates/layer-render-wgpu/src/stamp/tip.wgsl) |
| Accumulation kernels | [accum_scalar.wgsl](../../crates/layer-render-wgpu/src/stamp/accum_scalar.wgsl), [accum_color.wgsl](../../crates/layer-render-wgpu/src/stamp/accum_color.wgsl), [accum_reduced_anchor4.wgsl](../../crates/layer-render-wgpu/src/stamp/accum_reduced_anchor4.wgsl) |
| Resolve | [stamp/resolve.wgsl](../../crates/layer-render-wgpu/src/stamp/resolve.wgsl) |
| Second-tip joins | [stamp/second_tip.wgsl](../../crates/layer-render-wgpu/src/stamp/second_tip.wgsl) |
| Kernel variants | [stamp/pipelines.rs](../../crates/layer-render-wgpu/src/stamp/pipelines.rs) |
| Dispatch, preview, merge | [stamp/mod.rs](../../crates/layer-render-wgpu/src/stamp/mod.rs), [stamp_lead.rs](../../crates/layer-render-wgpu/src/stamp_lead.rs) |
| Waiting strokes | [stamp_journal.rs](../../crates/layer-engine/src/stamp_journal.rs) |

Brush settings are in the [brush recipe](../reference/brush-recipe.md), and the
experiments behind this design are in the [stamp
research](../history/stamp-brush-research.md).