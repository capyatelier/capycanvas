# Pencil, charcoal, chalk and crayon

[Editor internals](README.md)

Dry media mark paper where the tip touches it, and each pixel needs the pigment
the tip released while passing over that point. A 14 px pencil lying on its side
covers about 890 texels of paper and touches only some of them. Each texel stays
under it for up to 67 px of travel. The
[whitepaper](../engineering.md#pencil-charcoal-and-chalk-an-exact-integral) states
the equations. This page covers the contact they come from, how the integral along
the path is evaluated, and how passes add up.

## Where the tip touches the paper

<p align="center"><img src="../assets/engine/dry-media-contact.svg" width="880" alt="Cross-section of a charcoal tip over a row of paper texels at two pressures. Texels that rise into the tip receive pigment. At a light touch they are the crests under the middle, and at a firm one they reach the edge."></p>

Multiplying opacity by paper grain gives pale pigment where the tip presses hard,
and it fills in under overlap: with grain *g* and strength *f*, *N* deposits reach
1 − (1 − *fg*)ᴺ, which tends to 1 wherever *g* isn't zero. Dry media use a
threshold. A texel the tip can't reach stays empty however often the tip passes.

The paper is a height map *h* with one 8-bit texel per document pixel. The tip is
a recess *R*, a surface that curves away from the paper toward its rim:

```text
q = u² + v²                    tip coordinates, q = 1 at the outline
R = r₀ + c₂q + c₄q²
d = ½ − clamp(½ + S(h − ½))    paper depth, negative on crests
contact where  ½p − d > (1 + d/4)·R
```

*p* is pen pressure times the brush's Strength. Lowering Strength acts like a
lighter hand and takes texels out of the contact. A multiplier on opacity would
fade all of them instead.

No opacity falloff is applied toward the rim. The recess grows there, fewer crests
reach it, and the edge of the line breaks up into grain. Contact rises from 0 to 1
over a width *W* in ½*p* − *d*, set per brush from 0.05 for Charcoal to 0.30 for
Crayon. The *d*/4 is a calibration that makes the rim more selective about height
than the middle.

This contact *C* is multiplied by a loading *L*, the pigment a touching grain
takes at that pressure. The brush's Hardness sets how far a light touch lowers it:

```text
L = 1 − H + H·p²        H = 1 − (1 − hardness)²
```

For one texel at one pressure, everything but *q* is fixed, and contact is a bound
on *q*:

```text
y  = (½p − d)/(1 + d/4) − r₀
q* = 2y / (c₂ + √(c₂² + 4c₄y))
```

The part of the tip that touches this texel is a smaller copy of the outline,
scaled by √*q\**. The integral in the next section depends on this.

### Tilt

A brush stores three poses, at 0°, 40° and 60° from upright. Each has two radii
and its own *r₀*, *c₂* and *c₄*, and a smoothstep between neighboring poses gives
the values at the pen's tilt. Pencil goes from a 9 px dot to 14 × 9 px and then to
67 × 17 px. Pointy Pencil also shifts the middle of its recess by up to 0.65 of
the radius toward the point of the pen while the outline stays, which darkens one
side of the line. Input without tilt uses the upright pose, scaled until its long
axis is the brush size.

### Paper height

The height map is baked from a texture program or an imported image. A probe of
65,536 positions finds the 0.5th and 99.5th percentiles, which become 0 and 1, and
the distance between them is kept as the paper's relief. *S* is the brush's own
value times Texture strength times relief / 100 µm. An image has no physical
height and counts as 100 µm.

A texel of a built-in paper takes one sample, displaced from its center by a
Gaussian of σ = ½ texel. Averaging several would remove the noise and also
compress the heights. A threshold acts on their histogram, so pencil tone would
then change with the drawing's resolution. The Sobel slope of the same map
[lights the paper](../development/paper.md#lighting) on screen. Brushes read only
the height.

## Sweeping the tip along the path

<p align="center"><img src="../assets/engine/dry-media-sweep.svg" width="880" alt="Left, a pixel crosses the unit disc of the tip on a straight chord, through a ring of partial contact and an inner disc of full contact. Right, contact along the chord: a ramp with seven nodes, a flat part and a second ramp with seven nodes."></p>

A pixel crosses the tip in as many segments as the path happens to be cut into
there, and the result must not depend on that number. In tip coordinates the tip
stands still and the pixel moves through the unit disc on a straight line. Along
it *q* is quadratic, *R* is quartic, and the smoothstep of *R* has degree 12.

Two concentric discs split the line. Contact begins at √*q\**. The same root with
½*p* lowered by *W* gives the inner disc, where *C* = 1:

```text
s = s₀ ± √((q* − q₀) / |v|²)      v = the segment, q₀ = q at the closest point s₀
∫ C ds = length in the inner disc + two ramps
E = L · ∫ C ds / ℓ                ℓ = chord of the outline
```

On a ramp nothing is clamped, and seven-point Gauss–Legendre quadrature is exact
for its degree-12 polynomial. The nodes come in pairs ±*t* around the ramp's
middle. If *e* and *t·o* are the even and odd parts of the smoothstep's argument,

```text
½(C(t) + C(−t)) = e²(3 − 2e) + 3t²o²(1 − 2e)
```

A ramp costs four such evaluations, and the cube is never expanded. Brushes with
*c₄* = 0 have a ramp of degree 6, whose integral is written out directly.

Segments cover separate parts of one chord and share its *ℓ*, so their exposures
*E* add up to that of the uncut path. Dividing by a segment's own length would add
pigment with every cut. Dividing by the touching part of the chord would put back
what the grain had taken away.

### What is approximate

The integral is exact for a fixed pose. When pressure or tilt changes within a
segment, the radii and the rotation are those halfway between its ends, and
pressure and recess are interpolated to the closest approach. How the path is cut
is described under [spacing](stroke-input.md#spacing-and-tapers).

Finding the discs takes four square roots. Where a pixel moves less than a quarter
of an elliptical tip's radius in a segment, five-point quadrature runs over the
clamped curve instead, kinks included. At *W* = 0.05 this changes a finished pass
by at most 3 of 255 levels. Below 0.05 the distance limit shrinks with *W*.

### Sticks

Pastel Block has a flat face with a beveled rim. There *q* = (*eₓ* + *e_y*)²,
where *eₓ* and *e_y* measure how far a point is past the face, in bevel widths.
The outline is an octagon. Intersecting four slabs gives the chord, and the four
lines where the bevels begin cut it into at most five pieces, each with a
quadratic *q*. Rounded corners would need the roots of a circle at each corner and
would change only the small corners.

## Passes over the same grain

<p align="center"><img src="../assets/engine/dry-media-layers.svg" width="880" alt="Left, a row of paper texels after 1, 4 and 16 light passes and one firm pass. Light passes darken the crests and leave the valleys empty, and the firm pass reaches most valleys. Right, opacity against passes at two pressures, with a dashed line for plain addition."></p>

The segments of one pass must add up in full and a second pass must not, but
nothing in the layer records where a pass ends. Each segment therefore has two
integrals: its own exposure *E*, and *F*, the exposure of the whole chord. With
*a* the color's alpha,

```text
ΔD = 6a·E        B = 6a·F        φ = 0.12 + 0.88p³
D ← D + m + φ(ΔD − m)            m = min(ΔD, max(B − D, 0))
D = B(1 + (n − 1)φ)              after n equal passes
```

*B* is the dose of one complete pass. Until a texel holds that much, everything
sticks. Beyond it only the share *φ* does, which is all of it at full pressure.
There is no upper limit. A valley out of reach has *E* = 0 and stays white after
any number of passes. It takes more pressure or another tilt to mark it.

*D* isn't stored. Opacity is 1 − e⁻ᴰ, and the shader gets the dose back from the
alpha of the layer's float page as −ln(1 − *α*). At full Opacity a dry stroke
needs no stroke buffer and no merge at pen-up. The rule can't tell what made that
alpha. A stroke that crosses itself builds up like two strokes. Opaque paint on
the same layer counts as grain that is already full, and a light pencil line over
it leaves about 12% of its dose.

*F* is computed only where it matters. On a blank texel one segment never exceeds
*B*, and a texel that already holds 6*aL*, the most a pass can lay, has no room
left. Between the two, the ramps of *F* use three nodes instead of seven.

With Opacity *O* below 100%, touched pages keep the paint from the start of the
stroke, *P₀* with alpha *α₀*. The dose comes from the stroke's own alpha, and each
deposit moves the pixel toward a fixed color:

```text
stroke alpha = (α − (1 − O)α₀) / O        target = (1 − O)P₀ + O·color
```

Scaling every deposit by *O* would set no limit, because repeated passes would
climb past it.

## Ends and corners

<p align="center"><img src="../assets/engine/dry-media-ends.svg" width="880" alt="Left, exposure near the end of a line. The segments alone fall to half at the end point, and the completion restores the full level up to the edge of the contact. Right, pixels of a right-angle turn, with the outer corner faded and then filled."></p>

A pixel under the end point of a line has seen half of its chord, and pixels
beyond it less. Left alone, every line would fade out over one tip length. The
outside of a corner has the same gap. A completion contact placed on the vertex
adds what is missing:

```text
ΔE = w · C₀ · max(0, max(F₁, F₂) − E₁ − E₂)
```

*F₁* and *F₂* are full chords along the lines into and out of the vertex, and *E₁*
and *E₂* the halves already painted. *C₀* is the contact of a tip standing on the
vertex, which gives the end the tip's own shape and grain. At the ends of a stroke
there is one line and *w* = 1. On a straight path *E₁* + *E₂* = *F* and nothing is
added.

At a turn, *w* rises from 0 at 10° to 1 at 30°, measured between the chords one
minor radius before and after the vertex. It is multiplied by a second ramp, on
the length of those chords relative to the pen's travel, from 0.3 to 0.6. Without
the second ramp a scribble smaller than the tip would be completed at every
reversal. Turns are found with Douglas–Peucker splitting at 2.5% of the minor
radius. One with *w* = 1 is painted when the pen is a quarter radius past it,
others after a full radius.

A tap has no chord. Its exposure is *C·L* at each texel, and it counts as one full
pass.

## Tips a few pixels wide

<p align="center"><img src="../assets/engine/dry-media-pixels.svg" width="880" alt="Left, a pixel partly covered by a stroke, and its area projected on the stroke normal as a trapezoid clipped to the touched part with two nodes. Right, opacity against covered share: a straight line when opacity is averaged, and 0.95 at half cover when exposure is averaged first."></p>

Mechanical Pencil is 6 × 5 px, and with one sample per pixel the density of its
line wavers as it crosses pixel rows. Along the stroke the integral is already
exact. What is left is the average across it. A square pixel projected on the
stroke's normal *n* has a trapezoidal density. The shader clips it to the band the
tip touches at this texel's height, and places two Gauss–Legendre nodes there.
Their weights follow the density and sum to the exact area of the clipped part.

The nodes average opacity, which is then turned back into exposure:

```text
ᾱ = Σ ωᵢ(1 − exp(−6a·Fᵢ))        ωᵢ = weight of node i
F̄ = −ln(1 − ᾱ) / 6a              Ē = F̄ · Σ ωᵢEᵢ / Σ ωᵢFᵢ
```

Averaging exposure and converting once would give a half-covered pixel an opacity
of 0.95 at full dose, where 0.50 is right. The ratio in *Ē* keeps segments
additive: their *E*ᵢ sum to *F*ᵢ, and the filtered ones to *F̄*.

Taps and completions use four nodes in the overlap of the pixel and the tip's
bounding box. A dot smaller than a pixel is then painted with the area of its box,
4/π of its own. All nodes share the height of the pixel's own texel. The filter is
fully on below a minor radius of 4 px and gone at 8 px. Sticks go without it.

## Tiles and shader variants

Each 256 px page of the layer gets a list of the contacts that reach it, in stroke
order, and one compute dispatch over its changed rectangle. In tip coordinates a
swept ellipse is a capsule and the page a parallelogram, and the exact distance
between the two decides whether the contact is listed. The bounding box of a long,
thin, tilted tip is mostly empty, and its corners would otherwise be painted and
composited too.

A pixel reads its alpha once, keeps *D* in a register through the whole list, and
ends with one exponential and one blend. That takes a batch of one color in Normal
blending with no selection or alpha lock. Other strokes blend after every contact.

What doesn't vary by pixel is computed on the CPU and sent in a 160-byte record.
For an ellipse, the tip coordinates are turned until the motion lies on the first
axis. A unit disc is unchanged by that, and the closest approach becomes one
multiplication. For a stick the record holds the reciprocals of the four slab
speeds, with 0 for a slab parallel to the motion. The shader tests for that 0.
When it recomputed the speed and tested that, rounding differed from the CPU's by
1 to 2 units in the last place, and strokes at 45° to a stick's edge lost whole
sections.

Shaders are compiled per tip shape, degree of recess, small tips, completions and
one-color batches. Each page uses the smallest variant that covers the contacts on
its list. If that one is [still compiling](shader-startup.md#drawing-with-a-broader-kernel), a ready variant with more features takes
its place.

## Nibs without grain

A pen or marker with Uniform buildup sweeps a solid nib and needs no integral. A
pixel's coverage is the nib's edge profile at the nearest pose. When the nib grows
from *r₀* to *r₁* along a segment, that pose isn't at the perpendicular foot. For
a pixel at offset *o* from the start and a motion *v*, both in nib coordinates,
minimizing |*o* − *tv*| / *r*(*t*) gives

```text
t = (r₀(o·v) + δ|o|²) / (r₀|v|² + δ(o·v))      δ = r₁ − r₀
```

Neighboring segments both cover the pose they share. Adding their coverage paints
the joint twice, which shows as bands along a translucent marker. Each contact
also evaluates the coverage *k₀* of its starting pose, which the previous contact
has laid, and asks only for (*k* − *k₀*)/(1 − *k₀*). Coming back over the line
later still builds it up.

## Where the code is

| Part | File |
| --- | --- |
| Poses and limits | [contact.rs](../../crates/layer-core/src/contact.rs) |
| Brush values | [contact_presets.rs](../../crates/layer-core/src/contact_presets.rs) |
| Path vertices, pressure and Strength | [brush.rs](../../crates/layer-engine/src/brush.rs) |
| Ends and turns | [completion.rs](../../crates/layer-engine/src/brush/completion.rs) |
| Baking paper | [paper.rs](../../crates/layer-render-wgpu/src/paper.rs), [paper_bake.wgsl](../../crates/layer-render-wgpu/src/paper_bake.wgsl) |
| Contact and swept integral | [relief.wgsl](../../crates/layer-render-wgpu/src/relief.wgsl) |
| Small tips | [relief_fine.wgsl](../../crates/layer-render-wgpu/src/relief_fine.wgsl) |
| Completion | [relief_completion.wgsl](../../crates/layer-render-wgpu/src/relief_completion.wgsl), [relief_completion_fine.wgsl](../../crates/layer-render-wgpu/src/relief_completion_fine.wgsl) |
| Dose | [brush_alpha.wgsl](../../crates/layer-render-wgpu/src/brush_alpha.wgsl) |
| Pixel loop and blending | [material_pointwise.wgsl](../../crates/layer-render-wgpu/src/material_pointwise.wgsl) |
| Page lists | [brush_tiles.rs](../../crates/layer-render-wgpu/src/brush_tiles.rs) |
| Records, variants, dispatch | [dry_material.rs](../../crates/layer-render-wgpu/src/dry_material.rs) |
| Solid nibs | [contact.wgsl](../../crates/layer-render-wgpu/src/contact.wgsl) |

The reasons behind each term of the contact model are in the
[decision record](../history/brushes/dry-media-contact.md). Rules for previews,
pen-down and shader preparation are in the
[contact brush contract](contact-brush-engine.md).
