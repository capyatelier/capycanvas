# Importing brushes from other apps

[Editor internals](README.md)

A brush file stores slider values and pictures. The equations that turn them
into paint stay in the app that wrote it, and each app has its own. This page
covers how `.abr`, `.sut`, `.sutg`, `.brush` and `.brushset` files become [brush
recipes](../reference/brush-recipe.md). One import can hold 64 files and 20,000
brushes. What paints the result is on the [stamp engine](stamps.md) page.

There are two strategies. `.abr` and `.sut` brushes are translated into the
settings and rules of an ordinary stamp brush. `.brush` files become a brush
type of their own that keeps the file's values and evaluates them by the
source's rules, including its response curves, one-sided random amounts and
stamp count. That avoids most of the conversions below, at the price of a second
set of equations in the engine and its shaders.

## Units and references

<p align="center"><img src="../assets/engine/brush-import-units.svg" width="880" alt="A flat tip spaced by half of its long side leaves gaps, and by half of its short side it overlaps. Beside it, a spray of width W with particles from mp to p, and the equations for our mean size, jitter and reach."></p>

A spacing of 50% is half of the tip's long side in our engine and half of its
short side in an `.abr` file. A tip at 20% roundness needs its stamps five times
as close as the number says. Other settings also change their reference or
scale:

```text
.abr     spacing   = v · roundness                      main tip
         hardness  = h / (0.49 + 0.51h)                 round tip
         scatter   = v / 2 tip widths to each side
         rotation  = v / 2 turns to each side
.sut     spacing   = v · thin side · min(3, 3.5 − 2.5h)  automatic gap, round tip
         flow      = flow · min(1, 3 · gap / thin side)  density adjusted by gap
.brush   spacing   = 0.0083 + √2 · v
         diameter  = low + (high − low) · v
```

Hardness has no exact conversion, because the two edges fall off along different
curves. The rational function is a fit that keeps 0 and 1 in place, and export
applies its inverse, 0.49h/(1 − 0.51h).

Random amounts differ in where their range sits. A particle of a `.sut` spray
varies between *mp* and *p*, so the setting is its maximum. Ours varies by ±*j*
around a mean *s*, and spacing and scatter are measured in units of *s*. With
*q* the gap in units of *p* and *W* the width of the spray:

```text
s = p(1 + m)/2          spacing = 2q/(1 + m)
j = (1 − m)/(1 + m)     scatter = W/2s
```

Pen pressure on the size of such a brush moves to scatter, because *W* sets how
far the particles spread and not how large they are. The split needs a spray
sized in pixels without a taper. Elsewhere *p* becomes the size and its random
range is dropped.

## Response curves

<p align="center"><img src="../assets/engine/brush-import-curves.svg" width="880" alt="Four control points read three ways. A natural cubic spline overshoots between them and is clipped, a quadratic spline passes beside the inner points, and our monotone cubic passes through all of them without overshoot."></p>

A pressure graph is saved as a few control points, and the curve between them
depends on the app. With one middle point at (0.5, 0.2), a `.sut` brush responds
with 0.35 at half pressure, while a curve through the point gives 0.2.

Our own curves are monotone cubic Hermite splines. The tangent at an inner point
is the weighted harmonic mean of the slopes beside it, or zero where they change
sign, so the curve never leaves the range between two neighboring points.

A `.brush` graph is a natural cubic spline. Its second derivatives come from a
tridiagonal system. It overshoots beside steep parts, and the result is clipped
to 0–1. Such a brush can have 39 graphs. Each keeps its points in the recipe and
is evaluated from a table of 1,024 samples.

A `.sut` pressure graph with three or more points is a quadratic B-spline. The
points are the Bézier handles, and the pieces join halfway between them:

```text
Mᵢ   = (Pᵢ + Pᵢ₊₁)/2          the first and last piece end at P₀ and Pₙ
C(t) = (1 − t)² Mᵢ₋₁ + 2t(1 − t) Pᵢ + t² Mᵢ
```

The importer samples it at 16 even pressures, finding *t* for each by 40
bisection steps on *x*, and our monotone cubic runs through the samples.

The files also give each response a floor *m* that is left at zero pressure. A
multiply rule scales a setting by 1 − *a* + *a*·curve, which makes the rule's
amount *a* = 1 − *m*.

A flattening response can't be translated point by point. The files scale the
tip's short side by *y*, and our rule multiplies the ratio of long to short
side, which has to become 1/max(*y*, 0.02). The importer evaluates that
reciprocal at 41 points and stores straight segments between them.

## Textures

<p align="center"><img src="../assets/engine/brush-import-texture.svg" width="880" alt="Left, lines that map the picture's gray g to our grain G for r = 3 and r = 9. Middle, at r = 3 both formulas give the same paint. Right, at r = 9 the file's paint rises more steeply than ours."></p>

Texture modes share names across apps, but not equations. Height in an `.abr`
file presses the tip *a* into the dark parts of the picture *g* with a gain of
12 times the depth. Ours puts paint on the light parts and has a gain of at most
5. A wash saved at 7% depth came out almost solid when the mode and depth were
copied by name. Setting the two formulas equal gives the settings that match:

```text
file    clamp(r·a − g)                       r = 12 · depth
ours    clamp((1 + 4d)·a − 4d·(1 − G))       d ≤ 1
equal   d = (r − 1)/4     G = 1 − g/(r − 1)   for 2 ≤ r ≤ 5
```

*G* is a straight line in *g*. Our brightness, contrast and invert settings
already express such a line, and brushes that need different lines share one
stored texture.

Above a gain of 5 ours stays at the steepest slope. A fully covered pixel is
solid in both, and thin parts of the tip come out lighter. Below 2 the line
clips in the lightest parts of the picture, and below 1.6 the importer uses
Subtract at full depth with *G* = *r* − *g* instead. That's exact where the tip
is solid and approximate at its soft edge.

The file's own brightness, contrast and invert come before the mode, and other
modes need further scales and offsets. The importer composes them as one line,
kept as a slope and the input that maps to one half:

```text
y = slope·(x − mid) + ½

c·y + e:   slope′ = c · slope
           mid′   = mid + (½(1 − c) − e) / slope′
```

Only the final line becomes settings, and it's clamped once. The file also
clamps in between. Where that would show in a `.sut` texture, the importer keeps
the midpoint and lowers the slope until the line ends at the limit.

Pressure needs a different mode. In a `.sut` texture it scales the tip before
the subtraction, so pressing harder fills more of the paper. Applied as flow
afterward, it would only darken the same grains. These brushes import as Contact
grain, whose load follows the pen. Its smoothstep can follow the source's line
only over a limited range of loads, and outside it pressure drives the grain
depth.

## Second tips

<p align="center"><img src="../assets/engine/brush-import-pairs.svg" width="880" alt="The second diameter against the main one is a line that doesn't pass through zero. A ratio alone agrees with it at one size. At a small, middle and large size the second tip goes from larger than the main tip to smaller."></p>

A dual brush paints two strokes, each with its own pictures, spacing and
dynamics, and joins their coverage at every pixel. An `.abr` file has eight
joins and a `.brush` file thirteen. Each maps to the recipe's [join of the same
name](../reference/brush-recipe.md#second-brush), and a file with an unknown
code keeps only its main brush.

The recipe has one size slider for both tips. In a `.brush` file each tip has
its own range over that slider. Eliminating the slider position gives a line:

```text
d₁ = low₁ + (high₁ − low₁)·v
d₂ = low₂ + (high₂ − low₂)·v

d₂ = o + k·d₁      k = (high₂ − low₂)/(high₁ − low₁)
                   o = high₂ − k·high₁
```

When *k* falls outside 0 to 100, the second tip keeps a fixed size. An `.abr`
tip has a single size, so *o* = 0 and *k* is the ratio of the two diameters. Its
second tip also counts spacing from the long side, unlike the main one.

Color, paint mixing, smoothing and blend mode belong to the joined stroke. They
are taken from the main brush and removed from the second.

## Reading untrusted files

<p align="center"><img src="../assets/engine/brush-import-containers.svg" width="880" alt="The containers around one picture. An abr file holds sections, a tip and run-length encoded rows. A sut file holds a database, a blob, a tar archive, layer chunks, a second database and tiles. A brushset holds a ZIP, a Deflate member, a PNG and its rows. All of them draw on one budget."></p>

Brush packs come from strangers, and none of the lengths in them can be trusted.
A 1 MB Deflate stream can expand to 1 GB. A picture in a `.sut` file sits inside
a tar archive inside a database, and inside that is a chunked layer file with
another database of tiles.

All files of an import draw on one budget of half the app's RAM limit, held
between 64 and 512 MiB, or 256 MiB on 32-bit builds. A declared size is checked
against a cap for its kind and against the budget before anything is allocated
for it. Inflating stops once the output passes the declared length.

The databases are read by a small B-tree walker with no SQL engine behind it. A
bitmap of visited pages ends cycles. The walk stops at 100,000 rows, or when the
payload read exceeds the size of the file or 64 MiB. The settings of a `.brush`
file are a property list whose objects can be shared, which lets a few dozen of
them unfold into billions. The reader counts every visit to an object and stops
at 65,536.

A damaged brush or section is skipped and the rest imports. When the budget runs
out, an `.abr` file is refused as a whole, and the other formats keep the
brushes that already fit.

### Pictures

Each file's idea of ink becomes one 8-bit coverage value. `.abr` tips store it
directly, `.sut` ink is darkness times alpha, and `.brush` ink is luminance
times alpha. A `.sut` picture whose summed darkness is below 2% of its summed
alpha is a white shape, and its alpha is used instead.

Tips from `.abr` and `.sut` files are reduced with a box filter to 1,024 px and
centered in a square. A `.sut` brush with more than four pictures gets 512 px
each, so 16 pictures take the same 4,194,304 texels as four large ones. Textures
keep up to 4,096 px. When one is reduced, the grain scale is multiplied by the
old side over the new one, which leaves the repeat on the canvas unchanged.

A `.brush` grain keeps 2,048 px only if it moves with the tip or is scaled past
√2, where the detail shows, and 1,024 px otherwise. If the distinct grains of a
set add up to more than 64 MiB, all of them get 1,024 px. The ZIP directory's
checksums and lengths settle that before any picture is decoded.

A converted picture is identified by the SHA-256 of its size and decoded pixels,
so one tip saved by two PNG encoders is stored once.

### Keeping the original

A recipe also stores the file's own values and up to 32 original pictures for
each tip, which lets a brush be converted again without its file. The originals
are charged to the budget after all brushes. If space is short they are left out
first, and the recipe lists what is missing.

## Where the code is

| Part | File |
| --- | --- |
| Budget, texture lines, pictures, originals, and the `.brush` reader | [brush_files](../../crates/layer-host/src/brush_files) |
| `.abr` conversion | [brush_files/abr.rs](../../crates/layer-host/src/brush_files/abr.rs) |
| `.sut` conversion | [brush_files/sut](../../crates/layer-host/src/brush_files/sut) |
| `.abr` container | [psd-format/src/abr.rs](../../crates/psd-format/src/abr.rs) |
| Database and property list readers | [sqlite.rs](../../crates/layer-psd/src/sqlite.rs), [plist.rs](../../crates/layer-psd/src/plist.rs) |
| ZIP members | [package/archive.rs](../../crates/layer-core/src/package/archive.rs) |
| `.sut` curve | [clip/strokes.rs](../../crates/layer-psd/src/clip/strokes.rs) |
| Natural splines and `.brush` units | [brush_options.rs](../../crates/layer-core/src/brush_options.rs) |
| Monotone curve | [effects.rs](../../crates/layer-core/src/effects.rs) |
| Second tip sizes | [recipe/pair.rs](../../crates/layer-core/src/recipe/pair.rs) |
