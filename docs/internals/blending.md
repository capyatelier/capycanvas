# Blending and mixing paint

[Editor internals](README.md)

Blenders and brushes that carry paint read the canvas they are writing. A WebGPU
dispatch can't sample a texture it also writes, and each contact depends on the
one before it, so a literal implementation needs a pass per contact. The
[whitepaper](../engineering.md#blenders-and-wet-paint) has the short version of
this page. [Stamps](stamps.md) covers tile binning, buildup rules and the stroke
buffer, which mixing stamps share.

## One read for six contacts

<p align="center"><img src="../assets/engine/blending-trace.svg" width="880" alt="Left: a pixel x in the center of nine pages follows six contact motions back to y, where 12 samples fill a disc. Right: an edge blended by 24 short passes and by one pass has the same width. One pass with a fixed radius leaves it much sharper."></p>

At the blenders' default 4% spacing, about 25 contacts cross each pixel in one
stroke. The engine groups up to six into a chunk and composes their motion into
one backward displacement. For contact *i*, *mᵢ* is its motion, *aᵢ* its tip
coverage at pixel *x* times flow, and *dᵢ* the tip's short diameter:

```text
E = Σ aᵢ·|mᵢ| / dᵢ                 exposure
y = x − pull·Σ aᵢ·mᵢ               trace, at most 128 px from x
A = 1 − exp(−r·E)                  share of the pixel replaced, r = rate
R = min(ρ·D·√(r·E/A), 112 px)      disc radius, ρ = reach, D = long diameter
```

The pixel then mixes with a field sampled around *y*. For Smudge and the soft
blenders that is the mean of 12 taps on a golden-angle spiral, rotated per chunk
by a hash of the first contact's position. The approximation is in *aᵢ*. Applied
one at a time, each contact would be evaluated where the later ones had already
moved the pixel. Here all six are evaluated at *x*.

Shares compose across chunks because exp(−*rE*) factors multiply. The radius
needs the square root. A pass that replaces share *A* with a disc mean of radius
*R* adds variance proportional to *A·R²*. Many short passes, each with *A* ≈
*rE*, add up to *rE*·(*ρD*)². One pass matches them when *R* = *ρD*√(*rE/A*).
The dotted curve in the figure is the same pass with *R* fixed at *ρD*.

A chunk ends at six contacts, at 0.24 *D* or 128 px of travel, or when its
bounding box exceeds 4*D*². These limits count from the start of the stroke, not
from the frame, so the same stroke cuts into the same chunks at any frame rate.
The unfinished chunk and the predicted contacts are drawn as a preview in as few
passes as the 128 px and area limits allow. A blender that is wide on screen has
no predicted contacts, and its preview pages hold one texel per shown block: each
pass reads the pages that an earlier pass of the frame wrote, and committed pages
elsewhere. Paper contact is still evaluated for every pixel of the block, and each
pixel keeps its own share of the starting paint.

Each 256 px page has two `rgba32float` surfaces. The kernel reads one and writes
every texel of the other, blended inside the damaged rectangle and copied
outside it, and then the two swap. Since 128 + 112 < 256, every sample falls
within the 3 × 3 pages around the one being written.

### Other fields

Each blender kind compiles to its own kernel and changes what is read around
*y*:

- **Painterly** is a generalized Kuwahara filter. Six overlapping sectors of an
  ellipse are averaged with weights (*ε*/(*σ*² + *ε*))⁴, so near an edge the
  color comes from the flatter sectors.
- **Comb** finds the local line direction from a structure tensor and averages
  up to six steps each way along it, stopping at a jump in color.
- **Knife** takes one Catmull–Rom sample at *y*, clamped to the range of the
  four nearest texels. It has no disc, so it moves paint without softening it.

On textured paper, exposure and displacement are scaled by the contact between
tip and paper. Multiplying the blend by paper height instead saturates, because
1 − exp(−*rE*) reaches 1 in every valley after enough passes. The contact is
exactly zero in valleys deeper than the pressed tip reaches, so only more
pressure [fills them](../history/brushes/paper-aware-blenders.md).

### Transparent paint

Taps are averaged with premultiplied alpha, so a clear pixel thins the mean
without adding black to it. With pixel color *c* and alpha *α*, and field *c_f*,
*α_f*:

```text
α' = α + A·max(α_f − α, 0)
t  = A·α_f / α'
c' = mix(c, c_f, t)                straight color, in the brush's mixing space
```

The simpler rule α' = max(*α*, *A·α_f*) doesn't compose. A pixel whose exposure
falls inside one chunk ends more opaque than one whose exposure is split between
two, and paint pulled into transparency shows stripes one chunk apart. In the
rule above, the distance left to *α_f* shrinks by 1 − *A* each time, however the
exposure is split.

### Dither

The Dither blender picks one whole color per pixel and never mixes. It chooses
between the pixel's own color and seven neighbors at fixed offsets, all read
from the paint as it was when the stroke began. Contacts then don't depend on
each other, and one batch holds up to 64.

Each neighbor's exposure is a count of 2⁻²⁰ units stored in an `f32`, capped at
16. That is 2²⁴ units, the limit up to which an `f32` holds every integer
exactly. The sums have no rounding error, so the grouping of contacts can't
change them. A 256 × 256 Bayer threshold picks from the cumulative weights (1 −
exp(−*Eᵢ*))/7, with the colors sorted by lightness.

## Carrying paint on the tip

<p align="center"><img src="../assets/engine/blending-load.svg" width="880" alt="A round tip drags blue and orange paint around a bend, and each color stays on its side. The load is a grid of cells that turns with the tip. Cells outside the round tip hold nothing. A cell has three 16-bit colors, one held bit and 15 bits of alpha."></p>

Oils, gouache and other mixing stamps pick paint up and lay it down further on.
The paint they carry, the load, is a 64 × 64 grid of 8-byte cells. Cell *u* ∈
[−1, 1]² sits on the canvas at

```text
center + Rot(θ)·(u·[rx, ry])
```

where *θ* is the tip's angle without its random turns. The cells travel with the
tip, so carrying paint never resamples it. Interpolation happens only at pickup
and at deposit, and the load doesn't blur with the number of stamps. A random
turn per stamp rotates only the tip's shape. If it rotated the load too, paint
picked up on one edge of a stroke would come out on the other. *rx* and *ry* are
enlarged to cover the range of the turn.

A cell is held once the tip has touched the canvas there. This is different from
holding clear paint. A smudge that crosses bare canvas really does pick up clear
paint, and it thins the load. The corners outside a round tip have picked up
nothing. Blur and interpolation skip cells that aren't held and renormalize the
rest. Pickup does the same with the four texels it reads, using only those that
the tip covers and the selection allows.

Average pickup moves each cell toward the mean of the tip, taken from 64
golden-angle taps, by 1 − (1 − *a*)^(*d*/0.15*D*) over travel *d*. As the cells
converge on one value, conversion to half floats rounds them all the same way,
and repeated strokes drift the color of flat paint. Interleaved gradient noise,
with a new phase for each stamp, spreads the rounding over the load.

### Order

A group of stamps is one dispatch for pickup, two more if the load is blurred or
averaged, and one for deposit. Each dispatch sees what the earlier ones wrote.
One stamp per group is strict order. Under 8% spacing a group holds three. One
invocation steps its cell through the three stamps in order, but all three read
the canvas from before the group. The second and third miss only the paint their
own group laid, which in simulation at 5% spacing stayed within 1.7 of 255
levels of strict order. The deposit runs the stamps in order at every pixel.
Seven loads take 224 KiB: one for each stamp of the group, one carried to the
next group, and three for the blur.

When a brush that pulls paint has 6 to 35% spacing, each stamp is split into two
to four steps, at most 5% apart where four are enough. At the default 12% that is
three steps of 4%, or one group per stamp. Under Flow, each of the *n* steps gets flow 1 − (1 −
*f*)^(1/*n*), so they build up to the original stamp.

## Exchange by distance

<p align="center"><img src="../assets/engine/blending-exchange.svg" width="880" alt="Bars show the shares of the load that are kept, taken from the canvas and fresh after 0.04, 0.12 and 0.4 diameters of travel. A chart of old color left in the load has the same curve for all three spacings. Exchange per stamp drops far faster."></p>

If every stamp exchanged a fixed share of the load, spacing would change the
color. At high pull, blue carried one diameter past a blue area would be 16% of
the paint at 30% spacing and 0.1% at 8%. The shares are therefore defined for
0.4 diameters of travel and rescaled to the distance a stamp covers. For a cell
in full contact, with load *r*, canvas *u* and brush color *g*, all
premultiplied:

```text
F = L·q·(1 − dilution)·(1 − 0.8·P)      fresh share per 0.4 D
K = (1 − F)·P                           kept share per 0.4 D
n = travel / 0.4 D
k = Kⁿ      f = F·(1 − Kⁿ)/(1 − K)
r ← k·r + (1 − k − f)·u + f·g
```

*P* is pull, *L* the paint left on the brush, and *q* its response to pressure. Over
a stroke of length *s*, *L* falls from the starting charge *L₀* to *L₀*·exp(−*δs*/*D*),
with *δ* the brush's depletion. *f* is the partial sum of the geometric series
*F*(1 + *K* + *K*² + …). For *n* = *n₁* + *n₂* this gives *k* = *k₁k₂* and *f* =
*k₂f₁* + *f₂*, so two short steps equal one long one. The first contact of a stroke
has no travel and counts as one full step.

Where contact *c* is partial, the canvas term becomes *c*(1 − *k* − *f*) and the
cell keeps the rest. Over existing paint of alpha *α_u*, the share *f·c·α_u*(1 −
*F*)*P* moves from the brush color to the canvas. Without it, the canvas could
enter a loaded brush only through (1 − *F*)(1 − *P*), which vanishes as pull
approaches 1, and the brush would cross wet paint without picking up its color.

## One color for the whole tip

<p align="center"><img src="../assets/engine/blending-walk.svg" width="880" alt="One sampled pixel in each cell of a grid under the tip. A loop takes their mean, updates the load and lays paint on the samples, 32 times, and outputs one color per stamp. The carried color from 800 samples follows the one from 51,476 pixels."></p>

Some imported brushes mix everything under the tip into one color, and space
their stamps at 0.5% of the diameter. That is 200 stamps per diameter, each
needing the mean of what the previous one left.

The deposit has to run at every pixel, but the feedback only needs the mean. The
engine solves the feedback for up to 32 stamps on at most 2,048 sampled pixels,
in a single workgroup:

```text
weigh      sample × stamp weights, in parallel, 256 KiB
walk       for each stamp in order:
             mean of the samples under the tip      256 → 16 → 1
             load ← mix(mean, load, kept)
             lay the stamp's color on the samples
deposit    all 32 stamps in order at every pixel, with the solved colors
```

Each of the 256 invocations keeps eight samples in registers, so the canvas is
read once per group. The mean is a tree reduction with two workgroup barriers. A
group costs the same few dispatches whether it holds one stamp or 32. Only the
color is approximate, because it comes from a sampled mean. The tip's shape and
buildup are computed at full resolution.

There is one sample in each *s* × *s* cell, with *s* a power of two chosen so
that the tip covers at most 1,536 cells. Its position in the cell comes from
XORs of the cell's coordinate bits, which keeps samples from lining up in rows.
The samples for 2*s* are a subset of those for *s*, so stamps of different sizes
share one set.

From 256 px up, two neighboring stamps that shift the tip by less than 1.25% of
its size are merged at their midpoint. The merged stamp's weight is *w*(2 − *w*)
and its kept share is squared, which is exact for two identical stamps.

## Pigment mixing

<p align="center"><img src="../assets/engine/blending-colors.svg" width="880" alt="Reflectance in five bands for a blue, a yellow and their mixture, which peaks in the second band. Next to it, the same blue and yellow mixed in four color spaces. Only the pigment row passes through green."></p>

Single-constant Kubelka–Munk theory mixes the ratio of absorption to scattering,
*K/S*, in each spectral band. For linear sRGB colors *c₁* and *c₂* and share
*t*:

```text
ρ  = Mᵀ·c                          reflectance in 5 bands, at least 10⁻⁴
κ  = (1 − ρ)² / 2ρ                 K/S
κ' = (w₁κ₁ + w₂κ₂) / (w₁ + w₂)     w₁ = Y₁(1 − t)²    w₂ = Y₂t²
ρ' = 1 / (1 + κ' + √(κ'(κ' + 2)))
c' = W·ρ'                          W·Mᵀ = I
```

*Y* is luminance. A dark blue has a far larger *K/S* than a yellow, and
weighting by luminance keeps it from swamping the mix.

*M* and *W* are 3 × 5 matrices fitted to
[Spectral.js](https://github.com/rvanwijnen/spectral.js) data. *W* inverts *M*
exactly, so a color mixed with itself comes back unchanged. That matters more
here than spectral accuracy, because a blender mixes each pixel with near copies
of itself at every chunk. Eight bands built from seven measured primaries missed
some colors by up to 0.013, and the miss compounded until brick red turned
orange.

Reflectance only makes sense in [0, 1]. The part of a color outside that range,
*c* − clamp(*c*), is mixed with the same weights and added back at the end. This
carries HDR and wide-gamut values through the bands.

A mean of many taps sums *κ* with weights (share × alpha)²·*Y*. Squared shares
have a cost when mixes repeat. Yellow added to blue in one 10% step shifts it
visibly. The same amount in a hundred small steps leaves it almost unchanged,
since each step weighs *t*² ≈ 10⁻⁶. A load receives a small share at every
stamp, so inside it the weights move from *t*² to *t* as fresh paint goes from 0
to 10% of what enters.

Brushes can also mix in Oklab, linear light or the document's encoded values. A
uniform selects among these three. Pigment is compiled as a separate kernel,
because it converts to bands and back around every tap, and the other brushes
carry none of that code.

## Where the code is

| Part | File |
| --- | --- |
| Chunk limits | [canvas.rs](../../crates/layer-engine/src/canvas.rs) |
| Page kernels and jobs | [destination_material.rs](../../crates/layer-render-wgpu/src/destination_material.rs), [material_tiles.rs](../../crates/layer-render-wgpu/src/material_tiles.rs) |
| Blender fields | [material_blend.wgsl](../../crates/layer-render-wgpu/src/material_blend.wgsl), [material_transport.wgsl](../../crates/layer-render-wgpu/src/material_transport.wgsl) |
| Dither | [material_dither.wgsl](../../crates/layer-render-wgpu/src/material_dither.wgsl) |
| Exchange shares | [stamp/binning.rs](../../crates/layer-render-wgpu/src/stamp/binning.rs) |
| Pickup, blur and average | [stamp/wet_pickup.wgsl](../../crates/layer-render-wgpu/src/stamp/wet_pickup.wgsl) |
| Deposit | [stamp/wet_deposit.wgsl](../../crates/layer-render-wgpu/src/stamp/wet_deposit.wgsl) |
| Whole-tip mixing | [stamp/wet_walk.wgsl](../../crates/layer-render-wgpu/src/stamp/wet_walk.wgsl), [stamp/wet_walk_weigh.wgsl](../../crates/layer-render-wgpu/src/stamp/wet_walk_weigh.wgsl) |
| Groups, steps and merged pairs | [layer-render/src/lib.rs](../../crates/layer-render/src/lib.rs) |
| Pigment mixing | [paint_mix.wgsl](../../crates/layer-render-wgpu/src/paint_mix.wgsl) |
| Band fit | [paint_mix_bands.py](../../tools/color/paint_mix_bands.py) |

Mixing settings are in the [brush recipe](../reference/brush-recipe.md), and the
blenders are listed in [brushes](brushes.md).
