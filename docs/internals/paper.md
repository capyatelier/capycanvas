# Paper

[Editor internals](README.md)

A paper is a program that returns a height in micrometers for a position in
millimeters. One period of it is baked into a tile at the drawing's resolution.
Brushes read the heights, and the screen lights the slopes. The
[paper guide](../development/paper.md) covers the library and its controls.

## Surfaces from programs

<p align="center"><img src="../assets/engine/paper-engine-surfaces.svg" width="880" alt="Six papers at 300 pixels per inch, lit from the upper left: soft mounds of Cold press, staggered dimples of Pastel, laid lines of Ingres, the weave of Canvas, long fibers of Washi and the grit of Sanded."></p>

Paper has mounds, wires or threads around a millimeter apart, and fibers and grit
near the size of a pixel, 85 µm at 300 ppi. The 38 built-in papers are parameter
sets of 18 WGSL programs over one library of operators: gradient noise and its octave
sum (fbm), domain warping, cellular noise, lines, a weave and fibers.

Watercolor paper is cellular noise under a press. For a felt of size *f*:

```text
q = p + 0.6f · fbm(p / 3f)
m = 1 − F₁(q / f)²                  F₁: distance to the nearest site
h = A·( smin(m, a, k) + b·fbm(p / 0.3f) ) + B·cotton(p) − C·wool(q)
```

With one random site per cell, *m* is a field of paraboloids that meet in valleys.
The polynomial smooth minimum levels their tops at *a*. Pressing interpolates all six
constants, *a* from 1.2 to 0.4 and *A* from 120 to 10 µm. Cotton and wool are fibers 2
and 3 mm long, one raised and one pressed in. Cold press is 1 mm felt pressed 45%,
with 80 µm of relief. Hot press is 2 mm felt pressed 85%, with 37 µm.

Pastel paper puts two elliptical dimples in each cell of a 1 : 1.7 grid, at (¼, ¼)
and (¾, ¾), which staggers the rows.

Ingres adds the marks of a paper mold. The laid ridges *w* are 1 mm apart and the
chain lines *c* 25 mm. The exponential raises the sheet within a few millimeters of a
chain line, *y* mm away:

```text
h = 22·w·(1 − c) − 8·c + 5·exp(−(y/3)²) + 14·felt + 26·grain
```

A canvas thread is a half-round section whose height swings with a cosine along its
length, in antiphase between neighbors. Primer fills the gaps up to the local mean,
taken from 12 more samples of the weave on a Vogel disc of radius 0.7 pitch:

```text
z = √(1 − (x/r)²) · (0.55 + 0.45·lift)      one thread
W = max(warp threads, weft threads)
h = A·(13/n) · mix(W, max(W, mean W + 0.2), priming) + 8·priming·fbm
```

*n* is threads per centimeter, and priming lowers *A* from 500 to 120 µm.

Fibers are bowed capsules scattered over a lattice of 0.75 fiber lengths. The longest
is 1.5 lengths and reaches one cell from its center, so a search of 3 × 3 cells finds
the fibers over a point. A fiber thinner than a texel is drawn one texel wide and
lower by the same ratio. At its true width it would break into dots.

## Repeating without a seam

<p align="center"><img src="../assets/engine/paper-engine-period.svg" width="880" alt="Left, a cell past the right edge of a tile takes the random numbers of the cell at the left edge. Right, in a turned sheet a step along the period vector lands on the same place in the pattern, and a step as wide as the box around the period does not."></p>

Tiles are 64, 128 or 175 mm wide, and an A3 sheet repeats the smallest about 30
times. Every operator fits a whole number of cells into the period and wraps the cell
index before hashing it:

```text
n = max(1, round(period / size))      cell = period / n
r = hash(c mod n, seed)
```

A search that crosses the edge finds the sites of the opposite side, so any
combination of operators repeats. Sizes snap: a 1.1 mm honeycomb fits 58 times into
64 mm and becomes 1.103 mm. The weave counts pairs of threads, because over and
under would not meet after an odd number. The hash is pcg4d, integer arithmetic that
gives the same layout on every GPU.

The tile also has to fit the pixel grid. A 64 mm period is 755.9 px at 300 ppi and is
stretched to 756. The whole part of the sheet's offset is applied when reading and
the fraction is baked in, so a pixel center falls on a texel center and the bilinear
fetch returns the stored height unchanged.

A sheet turned by Straighten has no period along the pixel grid. Repeating the
bounding box of the turned tile would leave a seam at every box. At 30°, a step of one
box width lands at (1.183, −0.683) periods. The tile is baked along the paper's own axes
instead, and every reader finds a document point *d* through the inverse of the two
period vectors:

```text
u = B⁻¹(d − t)        B = [ b₁  b₂ ]
```

The CPU takes whole periods off the offset in double precision. The angle isn't part
of the tile, so turning the sheet further reuses it. A fetch now falls between texels
and blends up to four, which softens a turned sheet slightly.

## The bake

<p align="center"><img src="../assets/engine/paper-engine-bake.svg" width="880" alt="A histogram of the heights of Cold press with its percentiles marked 0 and 1, 80 micrometers apart. The 36 pages of the tile, baked in steps of 1, 2, 4, 8, 16 and 5. The heights, 3.0 megabytes, and the slopes, 12.2 megabytes, with their smaller levels."></p>

One height costs about 160 hash evaluations for Cold press and 402 for Canvas, which
evaluates its weave 13 times. A brush reads the paper for every pixel of every dab.
The bake pays once per texel, and a read is one texture fetch.

A probe evaluates 256 × 256 random positions and reads them back without blocking. A
quickselect finds the 0.5th and 99.5th percentiles, which become 0 and 1, and the
distance between them is the relief *R*. Each texel of an R8 tile then takes one
sample, displaced from its center by a Gaussian of σ = ½ texel. A pattern as fine as
the texel grid keeps e^(−2π²σ²) = 0.7% of its contrast as moiré, and the rest becomes
noise. One step of the 8 bits is 0.3 µm of Cold press.

A 128 mm tile at 300 ppi has 36 pages of 256 × 256 texels. One submission is in
flight at a time. The first draws one page, and the count doubles when the GPU
finishes in under 12 ms and halves when it takes over 24 ms. A fixed four pages took
several frames on slow tablets and held fast GPUs back. Between submissions the most
urgent tile goes first.

The cache key hashes the program, its parameters, the mapping from pixels to
millimeters, the fraction of the offset and the tile's size in pixels. Color, light
and whole-pixel moves aren't in it. Each renderer keeps the six most recently used
tiles, and renderers share the ones that are alive.

| Tile | At 300 ppi | Heights, R8 | Slopes, RG16F |
| --- | --- | --- | --- |
| 64 mm | 756² | 0.8 MB | 3.0 MB |
| 128 mm | 1512² | 3.0 MB | 12.2 MB |
| 175 mm | 2067² | 5.7 MB | 22.8 MB |
| Largest | 4096² | 22.4 MB | 89.5 MB |

Both include their smaller levels. Slopes are made when a paper is first lit or
previewed. A 175 mm tile reaches the 4096 limit at 595 ppi, and above that a texel
covers more than one pixel.

## What a brush reads

<p align="center"><img src="../assets/engine/paper-engine-reads.svg" width="880" alt="Cross-sections of Hot press, Cold press and Rough. A tip at pressure 0.3 reaches 15 micrometers below the middle and touches 98, 89 and 82 percent of the texels."></p>

Tiles are normalized, so by height alone Hot press and Rough would print with the same
contrast. The relief travels beside the tile as one number and scales a brush's grain
depth, *g* = depth · *R* / 100 µm. At a depth of 1, the
[contact rule](dry-media.md#where-the-tip-touches-the-paper) of a dry brush whose tip
has no recess becomes

```text
(½ − h)·R < 50 µm · p
```

Pressure *p* is then a distance below the middle of the sheet, the same on every
paper.

| Reader | Use of the height |
| --- | --- |
| Pencils, charcoal and fills | A contact threshold on ½ + *g*·(*h* − ½) |
| Stamped brushes | Coverage · mix(1, *h*, min(*g*, 1)), or another grain mode |
| Watercolor | ½ + 0.71·(*h* − ½), whatever the relief |

A brush can name its own paper: Chalk comes with Cold press and Deep Charcoal with
Washi. That paper is baked with the drawing's mapping, so its grain follows the
sheet's scale and turn.

Paper fixed to the canvas is read at level 0, where the height histogram is intact.
The averaged levels serve grain that a brush shrinks and strokes previewed below full
size, at level log₂(texels per pixel).

## Lighting the sheet

<p align="center"><img src="../assets/engine/paper-engine-light.svg" width="880" alt="Left, a cross-section of Cold press and the shade of each texel, above 1 where the slope faces the light and below 1 where it faces away. Right, the paper at 100, 50, 25 and 12 percent zoom, flatter at each step."></p>

Texture visibility *V* lights the finished picture in linear light. A Sobel kernel
that wraps at the tile's edges turns heights into slopes, rise over run:

```text
s = Sobel(h)/8 · R/Δ              Δ: texel width in µm
S = max(0, 1 − V·(s · l))         l: unit vector toward the light
```

This is Lambert shading relative to a flat sheet, without the normal's length
√(1 + |s|²). *V* is the cotangent of the light's elevation: 100% is a light at 45°,
and the maximum of 300% one at 18°. The Sobel sum over a period is zero, so *S*
averages 1 and the sheet keeps its color.

A highlight stops where its brightest channel reaches 1. All three channels get the
same factor, so the hue holds. A pure white sheet has no room for highlights, and
Cold press at 100% averages 97% of white on it.

*S* is linear in *s*, so averaging slopes in the mip chain averages the shading
itself. The slopes of Cold press fall from 0.11 rms at 100% zoom to 0.05 at 25% and
0.02 at 12%, and the paper fades to its flat color without shimmering.

A level with an odd side, such as 2067, can't be halved with 2 × 2 averages. They drop
the last column, the remaining slopes no longer sum to zero, and the sheet changes
tone when zoomed out. Such a level weights every source texel by the area it shares
with the target.

The slopes of a turned sheet are stored along the paper's axes. With *M* the mapping
from millimeters to pixels, the shader turns them by √|det *M*| · *M*⁻ᵀ, which rotates
without scaling.

## Paint over the lit sheet

<p align="center"><img src="../assets/engine/paper-engine-cover.svg" width="880" alt="Three strips of lit canvas under paint whose coverage grows from left to right. Under full paint the texture stays with Shows through paint at 100 percent, is half as strong at 50 percent and is gone at 0."></p>

Shows through paint *T* sets how much of the texture survives under paint of coverage
*α*:

```text
out = color · (1 − (1 − S)·w)        w = 1 − α(1 − T)
```

Below 100% the shader needs *α*, and a composite that ends in an opaque sheet has
none. The composite then leaves the paper out, and the presenter adds its flat color
back as paint + paper·(1 − *α*), in the space the drawing blends in, before it lights
the result. That holds while every layer above is Normal or Pass Through. If one uses
another blend mode, is an adjustment or clips to the paper, the paper stays in the
composite and *w* is 1.

Visibility, light angle and *T* reach the presenter in a 96-byte uniform. The damage
test compares the paper's old and new settings without these three, so dragging one
composites nothing and only redraws the view. The exception is a change that takes the
paper out of the composite or puts it back: *T* crossing 100%, or *V* crossing 0 while
*T* is below 100%. The shading is a compile-time branch, and an unlit drawing runs a
shader without it.

An export lights every pixel from level 0 with the same functions. Its picture already
contains the paper, so for *T* below 100% it composites the paint a second time
without the sheet to get *α*.

## Where the code is

| Part | File |
| --- | --- |
| Operators | [texture_library.wgsl](../../assets/filters/texture_library.wgsl) |
| Papers and their parameters | [textures.json](../../assets/filters/textures.json), with one `texture_*.wgsl` per program beside it |
| Tiles, scheduling, cache | [paper.rs](../../crates/layer-render-wgpu/src/paper.rs) |
| Probe and bake | [paper_bake.wgsl](../../crates/layer-render-wgpu/src/paper_bake.wgsl) |
| Reading a height | [paper_sample.wgsl](../../crates/layer-render-wgpu/src/paper_sample.wgsl) |
| Slopes and their levels | [paper_slope.wgsl](../../crates/layer-render-wgpu/src/paper_slope.wgsl) |
| Shade and highlight limit | [paper_shade.wgsl](../../crates/layer-render-wgpu/src/paper_shade.wgsl) |
| Lighting the view | [present.wgsl](../../crates/layer-render-wgpu/src/present.wgsl) |
| Lighting an export | [paper_export.wgsl](../../crates/layer-render-wgpu/src/paper_export.wgsl) |
| Paper layer, separation, damage | [paper.rs](../../crates/layer-core/src/paper.rs) |

[Texture programs](../development/texture-programs.md) documents the operators and how
to write a program.
