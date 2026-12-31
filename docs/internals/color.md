# Color engine

[Editor internals](README.md)

A document has one RGB space (sRGB, Display P3, Adobe RGB or ProPhoto RGB) and one
sample depth. This page follows a color from a file through the layers to a
screen, a print proof or an export.

## Encoded tiles, linear pages

<p align="center"><img src="../assets/engine/color-path.svg" width="880" alt="Integer tiles and the perceptual composite hold encoded values. Pages on the GPU and the view are linear. Float drawings stay linear until the screen. An opaque pixel can go from the composite to an 8-bit sRGB screen directly."></p>

Filtering, resizing and brush math need linear light, but 8 linear bits would
leave only 55 codes for everything darker than sRGB 128. Integer documents store
encoded values and compute on linear ones. *E* is the transfer curve of the
document's space, and *c* is linear RGB before it is multiplied by coverage *a*:

```text
stored tile   E(c), a    8 or 16-bit integers
              c, a       half or full float documents
GPU page      c·a        linear Float32
composite     E(c)·a     Perceptual blending
              c·a        Linear light blending, and every float document
```

Moving between spaces is one matrix on linear values: primaries to XYZ, Bradford
adaptation between the two whites, and XYZ to primaries. It is computed in double
precision and never clamps, so a P3 red becomes an sRGB color with negative
channels and can be converted back.

A commit rounds each page value to the nearest code on the encoded scale. The
shader's power function only proposes a code. A 512 KiB table settles it:

```text
table[k] = ( decode(k / 65535),  decode((k + ½) / 65535) )     k = 0 … 65535
             value of code k       boundary to code k + 1
```

If the value lies outside the proposed code's two boundaries, the shader steps up
to two codes and then falls back to a binary search. Boundaries are rounded up to
the next Float32 so that the comparison agrees with the exact one. An 8-bit
document reads every 257th entry of the same table. sRGB and Display P3 share a
curve and a table.

The blue arrow in the figure is a shortcut. An opaque pixel of a Perceptual sRGB
document already holds what an 8-bit sRGB screen wants, so it is dithered and
shown as it is. Decoding and encoding it again cost up to nine power functions per
pixel, and moved some values across a rounding threshold.

## ICC profiles as sampled grids

<p align="center"><img src="../assets/engine/color-profile.svg" width="880" alt="With 33 grid points spaced evenly in linear light, the darkest 49 codes share one cell and come out too dark. Spaced by the sRGB curve the points sit every 8 codes and follow the response. A lookup blends the four corners of one tetrahedron."></p>

An ICC profile describes a device either with three curves and a matrix or with
lookup tables of up to four dimensions. The two kinds take different paths.

**Curves and a matrix.** Each integer sample has at most 65,536 values, so the
decoder evaluates the three curves once for every code (768 KiB at 16 bits) and
applies the matrix in double precision. Nothing is interpolated.

**Tables.** The whole conversion, from source samples through the connection space
to the destination, is sampled once into a grid: 33³ points for RGB input and 17⁴
for CMYK. The spacing of the 33 points decides how dark colors come out. Working
pixels are linear, and the first of 32 even steps in linear light ends at sRGB
code 49. All darker grays would share one cell, and a straight line across it runs
up to 2.8 *L*\* below their true lightness. Linear input passes through the sRGB
curve first, which puts a point every 8 codes and brings the worst error down to
0.14 *L*\*.

Between points, a lookup sorts the three fractions, walks from the low corner to
the high one along the largest first, and blends the four corners it visits:

```text
p₀ + t₁(p₁ − p₀) + t₂(p₂ − p₁) + t₃(p₃ − p₂)      t₁ ≥ t₂ ≥ t₃
```

A gray has three equal fractions, so only p₀ and p₃ count and no colored corner
tints it. CMYK adds a linear blend between two such lookups along one ink.
Conversions that end in linear RGB, as imports do, use trilinear weights on the
same grids.

Imported samples go to linear document RGB in one step, because an sRGB
intermediate would clip a wide-gamut photo. The document's space is the smallest
that holds the profile. The engine converts the surface of the profile's device
cube (17³ samples, or 9⁴ for CMYK) and takes the first of the four spaces in which
clipping moves no sample by more than 2 ΔE2000. Comparing the profile's primaries
with the known spaces looks simpler, but a table profile has none to compare, and
sRGB files with such a profile opened in ProPhoto.

## A print proof in one lookup

<p align="center"><img src="../assets/engine/color-proof.svg" width="880" alt="A color outside the ink gamut moves far on its first trip through the profile and little on the second. The finest table spaces its points by the square of the index. Between two points, interpolating the stored distances finds the edge of the warning, and interpolating the score puts it elsewhere."></p>

A soft proof sends every color through the printer's inks and back, through two
tables of the profile. On the canvas it has to keep up with panning, so it is
sampled into one grid that the viewport shader reads. Coverage and overlays never
enter it.

Each grid point holds five floats: the linear RGB of the printed color, and two
distances for the gamut warning. They come from two round trips with the relative
colorimetric tables:

```text
once  = back(print(c))        d₁ = ΔE(c, once)
twice = back(print(once))     d₂ = ΔE(once, twice)

score = d₁         if d₂ < 5
        d₁ / d₂    otherwise            out of gamut when score > 5
```

An unprintable color moves far on the first trip and little on the second. A
profile's two tables are only approximate inverses, though, and where they
disagree a printable color moves on both trips. The ratio discounts that. The
score jumps where *d*₂ reaches 5, so interpolating it between grid points would
draw the warning's edge in the wrong place. The table keeps the two distances,
which are continuous, and the shader takes the score after interpolating.

Grid points are computed from the profile's original curves and tables, not from
the 33-point grids above. The worker first builds 65³ points (5.2 MiB) and tests
them against direct evaluation at 4,096 other colors, of which 256 are grays and
1,792 lean toward the shadows. The table is used if 99% of the probes land within
0.5 ΔE and the worst within 2, every gray is within one 8-bit step per channel,
and the warning agrees away from its threshold. A profile that fails gets 129³
points (41 MiB), and then 129³ points spaced by the square of the index, which
crowds them into the shadows. A profile that fails all three is refused.

**Black point compensation** scales XYZ linearly about white so that the
document's black lands on the printer's. The black point tag in a profile isn't
trusted. ICC v4 fixes the black of its perceptual tables. For other tables the
engine sends a 256-step gray ramp through print and back, makes the result
monotone, and fits a parabola to its shadow section. The parabola's zero is the
printer's black, which skips the flat part of the ramp where the ink gets no
darker.

## Fitting HDR to a screen

<p align="center"><img src="../assets/engine/color-tone.svg" width="880" alt="On an HDR screen brightness is unchanged up to three quarters of the headroom and then bends toward it. For an SDR screen the local base follows a large step in brightness, and the texture on both sides of the step keeps its contrast."></p>

In a float document RGB 1 means 203 cd/m², and a highlight can be many times
brighter. The screen's headroom *h* is its peak divided by its white. With *p* the
largest channel magnitude of a pixel:

```text
p′ = p                            p ≤ ¾h
p′ = h − (h/4)² / (p − h/2)       p > ¾h          RGB′ = RGB · p′/p
```

Value and slope are continuous at the join. All three channels scale together, and
negative ones are kept, because clipping one would shift the hue of a wide-gamut
color. Linux, Windows and Apple devices use this curve. Android and browsers
receive the values uncompressed and map them in the system.

The last step writes what the surface expects for RGB 1:

| Surface | RGB 1 becomes |
| --- | --- |
| 8-bit sRGB or Display P3 | code 255 |
| Extended sRGB, linear or encoded | 1 |
| Windows scRGB, where 1 is 80 cd/m² | 2.5375 |
| BT.2100 PQ | 0.58 |

An SDR screen or an SDR export needs a stronger fit, and one curve for the whole
picture would flatten the texture inside each region along with the range. The
engine splits log luminance into a base *B*, which follows the large differences,
and the detail left over, and compresses only the base:

```text
g = log₂ 0.18
v = shoulder(2^(g + 0.4(B − g) + log₂Y − B))        the pixel
w = shoulder(2^(g + 0.4(B − g)))                    its base
u = p + 1.17(o(w) − p) + 1.44(o(v) − o(w)) + exposure
Y′ = 2^u / (1 + 2^u)          o(y) = log₂(y / (1 − y)),  p = −2.19
```

The shoulder is the BT.2390 curve when the document's white endpoint is more than
3.7 stops above RGB 1, and a clip at 1 below that. Contrast is applied to log odds
because every value of *u* maps back between 0 and 1 in the same order, so no
setting of the contrast sliders can clip or reverse tones. The sliders change the
gains 1.17 and 1.44. Luminance uses BT.2020 weights in every document space, which
makes the result independent of the space.

*B* comes from a fast local Laplacian filter (Paris et al. 2011, Aubry et al.
2014). The document is reduced to at most 768 px on its long side. For each of a
series of anchor brightnesses, at most half a stop apart, differences *d* from the
anchor are bounded to σ·*d*/(σ + |*d*|) with σ = 1.5 stops, and a Laplacian
pyramid of the result is built and discarded before the next. Each output
coefficient interpolates between the two anchors around its pixel's brightness.
The reconstruction is the detail, and *B* is what remains. The guide is fixed to
the document, so zoom and export size don't change the picture. Reading it back
weights the four nearest samples by 1 / (1 + (Δ/σ)⁴) of their brightness
difference, which keeps a dark sample from bleeding into a bright pixel across an
edge finer than the guide.

Tone mapping can still leave a channel outside the screen's gamut. Such a color
moves toward the gray of the same luminance. The distance from gray, *e*, is 1 at
the edge of the gamut:

```text
e′ = 0.98 + 0.02 (e − 0.98) / (e − 0.96)      e > 0.98
```

This keeps brightness and loses color in the highlights. By default the result is
blended 30% toward a darker color that keeps the channel ratios.

## The color picker's gamut edge

<p align="center"><img src="../assets/engine/color-gamut.svg" width="880" alt="At hue 264.1 degrees the red channel falls below zero and returns before green ends the gamut, so the outermost root is the edge. The same search draws the outlines of sRGB, Display P3 and Adobe RGB. Saturation and value then fill the slice at one hue."></p>

The color circle uses Okhsv, where full saturation is the edge of the RGB gamut at
each hue. The published method finds that edge with polynomials fitted to sRGB,
which are wrong for the other three spaces. The engine derives it from the space's
matrix.

Along one hue at Oklab lightness 1, with *S* = *C*/*L*, each cone response is a
cubed linear function of *S*. Each RGB channel is a weighted sum of the three:

```text
channel(S) = Σⱼ mⱼ (1 + kⱼ S)³        kⱼ from the hue,  mⱼ from the RGB matrix
```

The edge is a root of one of these cubics. Near blue it is not the first. At
264.1° in sRGB, red drops below zero at 0.596, returns at 0.684, and green ends
the gamut at 0.693. Stopping at the first root would remove the purest blues. The
solver splits the range at the roots of the derivative, so each piece holds at
most one root, and bisects it. The edge is the largest root at which no channel is
negative.

That gives the cusp, the most saturated color of the hue. Two numbers, the slopes
from black and from white to the cusp, set how saturation and value fill the slice
in the right card:

```text
S = C/L        T = C/(1 − L)        at the cusp,  L = max(channels(S))^(−1/3)
```

The wheel's shader gets the hue direction, *S* and *T*, and computes every pixel
of the field from them. Okhsv takes a cube root per color to normalize brightness,
and converting Oklab to RGB cubes it again. The conversion scales with the cube of
its input, so the two cancel and a pixel needs one matrix product and no root. The
square of saturation and value is bent into the disc with an [elliptical grid
mapping](https://arxiv.org/abs/1509.06344), which has a closed-form inverse for
finding the color under the pen.

## Rounding to 8 bits

A smooth gradient on 8 bits shows bands. The canvas and an export hide them in
different ways, both computed from the pixel's position alone, so a redraw or a
second export gives the same pixels.

```text
canvas   code = round(v + n)                 n: triangular noise, ±1 code
export   code = ⌊v⌋ + (t < v − ⌊v⌋)          t: uniform in [0, 1)
```

*n* is the sum of two hashes of the pixel's coordinates, and *t* runs them through
the finalizer of SplitMix64. Over many pixels the average is *v*. Each pixel uses
one number for all three channels, which keeps grays neutral, and 0 and 1 stay
exact. Export dithering is an option for 8-bit files. Files are encoded row by row
in the order resize, tone, gamut, background, profile, rounding, and the preview
decodes the rounded rows, so it shows the dithering and the profile of the file.

## Large photos

A 9504 × 6336 photo is 172 MiB as raw 8-bit RGB. An imported photo keeps its own
samples, depth and profile as compressed 256 px tiles, and is converted only when
a tile is needed. The decoder fills a band of 256 rows, cuts it into tiles,
compresses them and clears the band, which for this photo is 7 MiB. Common
baseline JPEGs decode a row at a time with 64 bytes of state per column.

A progressive JPEG can't, because every scan refines the whole picture. The
decoder holds 2 bytes per coefficient until the last scan. With its pixel buffers
that is about 12 bytes per pixel, or 0.7 GiB here. The JPEG's headers tell the two
cases apart, so the editor reserves the memory before it decodes.

## Where the code is

| Part | File |
| --- | --- |
| Spaces, curves, matrices | [color/rgb.rs](../../crates/layer-core/src/color/rgb.rs) |
| Commit rounding | [native_tiles/transfer.rs](../../crates/layer-render-wgpu/src/native_tiles/transfer.rs), [quantize_sdr.wgsl](../../crates/layer-render-wgpu/src/native_tiles/quantize_sdr.wgsl) |
| ICC conversion | [icc.rs](../../crates/layer-color/src/icc.rs), [icc/working.rs](../../crates/layer-color/src/icc/working.rs) |
| Choosing a document space | [icc/description.rs](../../crates/layer-color/src/icc/description.rs) |
| Proof transform and its grid | [icc/proof.rs](../../crates/layer-color/src/icc/proof.rs), [view_lut.rs](../../crates/layer-color/src/icc/proof/view_lut.rs) |
| Black point | [icc/proof/black.rs](../../crates/layer-color/src/icc/proof/black.rs) |
| View shaders | [present.wgsl](../../crates/layer-render-wgpu/src/present.wgsl), [proof_view.wgsl](../../crates/layer-render-wgpu/src/proof_view.wgsl), [hdr_view.wgsl](../../crates/layer-render-wgpu/src/hdr_view.wgsl) |
| SDR rendition and its guide | [hdr/sdr.rs](../../crates/layer-core/src/color/hdr/sdr.rs), [hdr/local.rs](../../crates/layer-core/src/color/hdr/local.rs) |
| Gamut edge and Okhsv | [gamut.rs](../../crates/layer-color/src/gamut.rs), [okhsv.rs](../../crates/layer-color/src/okhsv.rs) |
| Export rows and dithering | [output_rows.rs](../../crates/layer-color/src/output_rows.rs), [icc/output/quantize.rs](../../crates/layer-color/src/icc/output/quantize.rs) |
| Photo decoding | [color/source.rs](../../crates/layer-core/src/color/source.rs), [photo/jpeg_codec.rs](../../crates/layer-color/src/photo/jpeg_codec.rs) |

Codec support and import memory limits are in [portable color](portable-color.md),
and blending is in [rendering](rendering.md#blend-space).
