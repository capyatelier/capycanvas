# Filter mathematics

[Editor internals](README.md)

This page gives the equations of the built-in filters that no other page covers.
[Filter engine](filters.md) has Gaussian Blur, Shadows/Highlights, Clarity, Dehaze,
Crystallize, Painterly and Screentone's dots,
[Photo adjustments](../reference/photo-adjustments.md) has Levels, Curves,
Selective Color and the ranges of Hue/Saturation, and
[Runtime filters](../reference/runtime-filters.md) has Color Balance, Threshold and
Brightness to Opacity.

## Notation

```text
p              pixel center, in document pixels        W, H   canvas size
c, a           input color, premultiplied, and alpha   C      c/a, straight color
S(p)           the input at p, bilinear                Y(C)   luminance
t              playback time in seconds × Speed        f      footprint
ss(l, h, x)    smoothstep from l to h                  mix(x, y, k) = x + k(y − x)
u(θ)           (cos θ, sin θ)                          rot(v, θ)  v turned by θ
lum(X, y)      X + y − Y(X), X shifted to luminance y
```

Controls in percent are fractions here. *c*′ or *C*′ is the result, and alpha is
unchanged unless the equation sets it. *Y* uses the luminance weights of the
document's primaries. Filters marked *encoded* compute in the document's encoded
values, *linear* ones in linear light, and *blending* ones in whichever the
document [blends in](../reference/runtime-filters.md#filter-spaces).

Lengths are in document pixels. *S* converts positions to texels, and no filter
rescales its own sizes except through the
[Gaussian table](filters.md#gaussian-kernels-of-any-size). Patterns about as fine as
a pixel lose contrast with the [footprint](filters.md#two-resolutions) *f*, which is
1 at document resolution. A length used as a divisor is at least 1/256. After the
image is resized or rotated, *p*, *W* and *H* keep the filter's original coordinates.

*S* interpolates in the shader from `textureLoad`: one load at a pixel center, two off
center on one axis, otherwise four. Costs below leave out the pixel itself. *u*(θ)
comes from polynomials on ±45° after quarter turns are removed, making multiples of
90° exact.

In integer documents Black & White and Unsharp Mask clamp their result to [0, 1],
VHS to [0, *a*′], and Bloom, Vignette and Rainy Glass to at most alpha. Float
documents keep the overshoot.

## Procedural noise

<p align="center"><img src="../assets/engine/filter-math-noise.svg" width="880" alt="A cell with a hash value at each corner. A coarse lattice under a finer, rotated one. Two noise curves and their weighted sum."></p>

Noise has to agree between tiles, exports and GPUs. It comes from an integer hash of
a cell's coordinates and a seed *s*:

```text
n(q, s) = 1664525·⌊q.x⌋ + 1013904223·⌊q.y⌋ + 747796405·s    mod 2³²
h = (n ⊕ (n ≫ 15))·2246822519                               mod 2³²
r(q, s) = (h ⊕ (h ≫ 13)) / (2³² − 1)                        in [0, 1]
```

*Value noise* interpolates *r* between the cell's corners with smoothstep weights:

```text
N(q, s) = 2·bilinear(r at the corners, w) − 1      w = ss(0, 1, fract(q))
```

*n* is linear in the coordinates. With *a* and *b* the first two multipliers, the
other corners are *n* + *a*, *n* + *b* and *n* + *a* + *b*, and a noise value takes
one cell number and four hashes. *N*₂ returns two values from the same four hashes
by splitting each into 16-bit halves.

Domain Warp sums two octaves of *N*₂ (*fractional Brownian motion*):

```text
F(q, s) = (2·N₂(q, s) + N₂(q′, s + 1)) / 3      q′ = 2.07·rot(q, atan ¾) + 7.3
```

Value noise has zero slope across its lattice lines. The turn keeps the lines of the
two octaves from running along each other.

**Film Grain** (encoded, no reads) adds one hash per square of *size* pixels,
redrawn 24 times a second:

```text
C′ = C + (r(p/size, ⌊24t⌋) − ½)·0.4·amount·(0.15 + 1.7·√(Y(1 − Y)))·min(1, max(size, 1)/f)
```

Grain is strongest at middle gray, up to ±0.2, and falls to 15% of that in black and
white. With Color on, green and blue use the seeds ⌊24*t*⌋ + 13 and + 37.

**Iridescence** (encoded, no reads) turns brightness and noise into a phase:

```text
φ    = 2Y + 0.35·N(p/scale, 7) + t
film = ½ + ½·cos(φ·(5.1, 6.4, 7.2) + (0, 1, 2))
C′   = mix(C, lum(film, Y), strength)
```

**Dither Spread** and **Scatter** (blending) copy whole pixels without interpolation
and never create a color. Their random values come from the PCG hash (RXS-M-XS). A
cell is left alone with probability 1 − density. Dither Spread takes four loads:

```text
center = (⌊p/size⌋ + ½)·size
donors = center + spread/√2·(±1, ±1), each moved to a random point of its cell
c′     = the donor of luminance rank B[⌊p/size⌋ mod 2]        B = 0 2
                                                                  3 1
```

This is ordered dithering with a 2 × 2 Bayer matrix whose levels are nearby colors.
Scatter takes one load. *r₁* and *r₂* are random pairs, and each row of cells is
shifted randomly to keep columns from lining up:

```text
c′ = pixel at (corner of the cell + size·r₁ + spread·(2r₂ − 1))
```

## Displacement

<p align="center"><img src="../assets/engine/filter-math-displacement.svg" width="880" alt="A square grid drawn through Glass, Heat Haze, Domain Warp, Rainy Glass, Ripple, Swirl, Kaleidoscope and CRT."></p>

These filters move the picture by reading it somewhere else, *c*′ = *S*(*p* + *d*).
They sample premultiplied linear color, and alpha moves with it. Everything up to
Pixel Mosaic takes one sample at any distance. *m* is the center point, δ = *p* − *m*
and ρ = |δ|.

**Glass** mixes two scales of noise by *roughness*:

```text
q = p/scale
d = distance·mix( (N(q, 3), N(q, 17)), (N(4q, 7), N(4q, 29)), roughness )
```

**Heat Haze** drifts through the noise and grows from nothing at the top of the
canvas to full strength at the bottom:

```text
q = p/scale − (0, t)                 (w₁, w₂) = N₂(q, 13)
d = distance·ss(0, H, y)·( mix(w₁, N(3.7q, 47), detail/2), 0.35·w₂ )
```

**Domain Warp** looks noise up through noise:

```text
q = p/scale + t·(0.17, −0.23)
d = distance·F(q + 1.4·F(q, 3), 71)
```

Three octaves and a separate field for each axis took 48 hashes per pixel. Two
octaves of *N*₂ take 16.

**Rainy Glass** has one falling drop per cell of *scale* × 1.5·*scale* pixels. *r₁*
and *r₂* are the cell's hashes with seeds 17 and 31:

```text
g = p/(scale, 1.5·scale)       φ = fract(0.35t + r₁)       on = r₁ < amount
e = fract(g) − (¼ + r₂/2, φ)
drop  = on·sin(πφ)·(1 − ss(0.12, 0.27, |(e.x, 1.3·e.y)|))
trail = on·0.35·(1 − ss(0.015, 0.07, |e.x|))·ss(0, 0.4, −e.y)
d  = distance·sin(2πe)·max(drop, trail)
c′ = S(p + d) + 0.08·drop·(1 − drop)·a′
```

sin(π*φ*) fades a drop in at the top of its cell and out at the bottom. The last term
lights its rim.

**Ripple**

```text
φ = fract(ρ/wavelength) − fract(t)
d = distance·sin(2π(φ − round(φ)))·δ/max(ρ, 1)
```

Taking fractions before subtracting keeps the rings precise after long playback. The
sine's argument stays within ±π, where WGSL specifies its accuracy.

**Swirl**

```text
θ  = turn·max(0, 1 − ρ/R)²           R = radius·min(W, H)/2
c′ = S(m + rot(δ, θ))
```

The square gives θ a slope of zero at *R*, where straight lines would otherwise kink.

**Kaleidoscope** folds the plane into one half of a sector:

```text
σ  = 360°/segments       k = round((atan2(δ) − angle)/σ)
v  = rot(δ, −angle − kσ)
c′ = S(m + rot((v.x, |v.y|), angle))
```

The wedge it reads, σ/2 wide, appears 2 × *segments* times.

**Pixel Mosaic** shows the middle of each square, not its average:

```text
c′ = S((⌊p/size⌋ + ½)·size)
```

### Channels that come apart

**Chromatic Aberration** takes two samples and the pixel itself:

```text
c′ = ( S(p + d).r, c.g, S(p − d).b )      d = distance·u(angle)
a′ = the largest of the three alphas
```

**CRT** and **VHS** take three samples around a displaced point *q*. CRT bulges the
picture:

```text
split(q, e) = ( S(q + e).r, S(q).g, S(q − e).b )     a′ as above

z = 2p/(W, H) − 1
q = (z·(1 + curvature·|z|²) + 1)·(W, H)/2       transparent where q leaves the canvas
e = (separation, 0)                             fade = min(f − 1, 1)

phosphor = 1 in channel ⌊x⌋ mod 3, 1 − mask in the others     → 1 − ⅔·mask as fade → 1
rows     = 1 − lines·(½ + ½·cos(πy)·(1 − fade))
c′       = split(q, e)·phosphor·rows·(0.98 + 0.02·sin(2πy/H − 1.4t))
```

VHS shifts bands of seven rows, with new offsets 24 times a second:

```text
k  = ⌊24t⌋
q  = p + (distance·(2·r((⌊y/7⌋, 0), k) − 1), 0)       e = (0.3·distance, 0)
c′ = split(q, e)·(1 − lines·(½ + ½·sin(πy)·max(0, 2 − f)))
     + a′·(r(p, k + 91) − ½)·noise/(3f)
```

sin(π*y*) is ±1 at pixel centers, which darkens every other row. From *f* = 2 the rows
merge into their average.

## Blurs and edges

<p align="center"><img src="../assets/engine/filter-math-edges.svg" width="880" alt="Profiles across an edge. Unsharp Mask overshoots at the step and leaves faint texture alone. Edge-Preserving Smooth flattens noise and keeps the step. Pencil dips on the dark side only."></p>

These filters compare a pixel with its surroundings. The figure shows the input in
gray, its average in blue and the result in orange.

The first five start from a Gaussian blur with σ = *radius*, and *B* is its straight
color. Bloom and Pencil blur linear light, the others the blending space. With *R* =
⌈3σ⌉, each of the two passes takes 2*R* + 1 loads while σ is at most 85 texels. The
second also reads the original pixel.

**Unsharp Mask** (blending)

```text
D  = C − B
C′ = C + amount·D·ss(τ, τ + 0.02, |D|)          τ = threshold
```

|*D*| is the length of the RGB difference, √3 times the channel difference for a
gray. The threshold is a gate: just above it the whole difference is added.

**High Pass** (encoded)

```text
C′ = ½ + amount·(C − B)
```

**Soft Focus** (blending) mixes in the lighter of the picture and its blur:

```text
c′ = mix(c, max(c, a·B), amount)
```

**Bloom** (linear) blurs only the light above the threshold τ. The first pass applies
this cut to each of its samples:

```text
bright(c) = c·max(0, Y − τ)/Y
(c′, a′)  = (c, a) + amount·blur(bright)         a′ ≤ 1
```

Subtracting τ keeps the glow from switching on abruptly. Alpha grows with the glow,
which lets light spread past the edge of a layer.

**Pencil** (encoded) divides the picture by its blur:

```text
i  = 1 − min(1, (Y(C) + 0.01)/(Y(B) + 0.01))^(1 + 12·contrast)
C′ = mix(paper, ink, i)
```

Pixels at least as bright as their surroundings stay paper, which leaves one line
per edge, on its dark side.

**Edge-Preserving Smooth** (blending, 25 loads) is a *bilateral filter* over 5 × 5
pixels:

```text
C′ = Σ w·Cᵢ / Σ w          w = aᵢ·2^(−|Cᵢ − C|²/ρ²)/(1 + x² + y²)
                           ρ = 0.01 + 0.35·strength
```

*x* and *y* are offsets from the center. Strength leaves the window alone and sets
the color difference ρ at which a neighbor counts half as much. The spatial weight is a
reciprocal instead of the usual Gaussian. Because of the color term the filter can't
be split into two passes.

**Edge Detect** is a Sobel operator on nine samples *radius* apart:

```text
G  = Σ Y(S(p + radius·(x, y)))·( x(2 − |y|), y(2 − |x|) )      x, y ∈ {−1, 0, 1}
C′ = min(1, strength·|G|/4)
```

The ¼ returns a straight step of height *h* as *h*. *Y* is linear here and *C*′ is an
encoded gray, which makes lines between dark tones faint. Invert gives 1 − *C*′.

**Emboss** (encoded) takes two samples:

```text
C′ = ½ + strength·( Y(S(p + d)) − Y(S(p − d)) )        d = radius·u(angle)
```

The difference isn't divided by the distance. A larger radius also raises the relief.

**Motion Blur** (linear) averages *k* samples along a centered line, at most one pixel
apart:

```text
c′ = 1/k·Σ S(p + distance·(i/(k − 1) − ½)·u(angle))    k = max(2, ⌈distance⌉ + 1), i < k
```

## Dots and lines

<p align="center"><img src="../assets/engine/filter-math-dots.svg" width="880" alt="Halftone dots grow along a gray ramp and merge. A chart of ink against tone shows Halftone above the straight line of Screentone. Crosshatch adds line directions as the ramp darkens."></p>

These replace color with ink on paper, by encoded luminance. Halftone and Crosshatch
keep the layer's alpha.

**Halftone** (one sample) sets a dot's radius from the picture at its center:

```text
q  = rot(p, angle)/size           m = rot((⌊q⌋ + ½)·size, −angle)
D  = clamp((½ − Y(S(m)))·(1 + contrast) + ½, 0, 1)
R  = √(D/2)                       h = 1/(2·size)
C′ = mix(paper, ink, 1 − ss(R − h, R + h, |fract(q) − ½|))
```

Every pixel of a cell reads the same point *m*, which keeps a dot round across an
edge in the picture. *R* reaches the corner of the cell at *D* = 1. Until dots touch
at *D* = ½, a dot covers π/2·*D* of its cell, 57% more than *D* asks for.
[Screentone](filters.md#screentone) corrects for this. *D* below 10⁻⁴ or above
0.9999 gives plain paper or ink, without the soft rim.

**Crosshatch** (no reads) adds a direction each time the picture gets darker:

```text
for i = 0 … 3
  dist = spacing·|fract(p·u(angle + 45°·i)/spacing) − ½|
  line = 1 − ss(max(0, (width − 1)/2), (width + 1)/2, dist)
  dark = 1 − ss(0.7 − 0.18i, 0.9 − 0.18i, Y)
C′ = mix(paper, ink, max of line·dark)
```

The maximum keeps crossings from being darker than the lines.

**Screentone** compares coverage with a threshold *T*. Its other patterns are

```text
Lines   T = |2·fract((p·u(angle + 90°) + ¼)/size) − 1|
Noise   T = hash of the nearest jittered point, on a grid of max(size/4, 1) px
```

## Tone and color

<p align="center"><img src="../assets/engine/filter-math-tone.svg" width="880" alt="New against old saturation for Vibrance at +1 and −1, and at +1 for skin. White Balance reaches gray in two perpendicular moves. Black and White weights joined by straight lines around the hues."></p>

These read only their own pixel, and all but Color Lookup can be fused. Except where
noted they act on encoded straight color.

**Exposure** (linear)

```text
v  = C·2^EV + offset
C′ = sign(v)·|v|^(1/gamma)
```

Whole stops change only the float's exponent, which lets +*N* and −*N* stops cancel
exactly.

**White Balance** (linear) works in stops, with *t* = temperature/100 and *q* =
tint/100:

```text
C′ = C·2^(0.8t + 0.25q, −0.5q, −0.8t + 0.25q)
C′ ← C′·Y(C)/Y(C′)                               with Preserve luminosity
```

The three stops always sum to zero, and the two controls move at right angles in the
plane that leaves. Exactly one pair of values turns a positive color gray. Sampling a
gray sets them to

```text
t = 0.625·log₂(B/R)        q = log₂(G²/(R·B))/1.5
```

**Vibrance** works in HSL. A color with components outside [0, 1] is first shifted
and scaled into that range, and mapped back afterwards:

```text
(H, S, L) = HSL((C − l)/w)        l = min(0, R, G, B)     w = max(1, R, G, B) − l
v ← v·mix(0.35, 1, ss(0.025, 0.14, |H − 0.08|))           if v > 0, protecting skin
S′ = clamp(S·(1 + v(1 − S))·(1 + saturation), 0, 1)
```

*H* runs from 0 to 1 and wraps. Protection centers on an orange at 29°. Within 9° of
it Vibrance has 35% of its strength, the blue curve in the figure, and beyond 50° all
of it.

**Black & White** interpolates six weights, red to magenta, around the hue circle:

```text
h = 6H                            w = mix(weight[⌊h⌋], weight[⌊h⌋ + 1], fract(h))
V = min(C) + (max(C) − min(C))·w
```

The weight scales only the spread between channels, and grays keep their value. With
Tint on, *V* becomes the lightness of an HSL color with the tint's hue and
saturation.

**Vignette** (linear)

```text
e  = |2(p/(W, H) − m)|            s = max(0.01, softness)
c′ = c·2^(−2·strength·ss(R(1 − s), R, e))
```

The shape is an ellipse with the proportions of the canvas. With *m* in the middle,
*e* is 1 halfway along each side and √2 at the corners. Full strength is two stops.

In the rest, *G* is a gradient, *G*ₐ its alpha, and *b* is 0.4 × balance.
Hue/Saturation uses the HSL of Vibrance, with *h*, *s* and *l* summed over its ranges.

```text
Brightness/Contrast   C′ = (C − ½)·2^(2·contrast) + ½ + brightness
Hue/Saturation        H′ = H + h      S′ = min(1, S·(1 + s))
                      L′ = L·(1 + l) if l < 0, mix(L, 1, l) otherwise
Photo Filter          C′ = mix(C, color, density·color alpha), then lum(C′, Y(C))
Split Tone            T  = mix(shadows, highlights, ss(0.15 + b, 0.85 + b, Y))
                      C′ = mix(C, lum(T, Y), strength)
Gradient Map          C′ = mix(C, G(Y), amount·Gₐ(Y))
Channel Mixer         C′ = M·C + constants
Posterize             C′ = round(C·(levels − 1))/(levels − 1)
Solarize              C′ = mix(C, 1 − C where C > threshold, strength)
Desaturate            C′ = (max(C) + min(C))/2
Invert                C′ = 1 − C
Color Lookup          C′ = C + intensity·(table(C) − clamp(C))
```

Color Lookup encodes *C* in the table's own space. clamp(*C*) is limited to the
table's domain, and what lies outside is carried over unchanged. Each lookup blends
four table entries.

**Gradient Fill** ignores its input and evaluates *G* at *x*, with *u* = *u*(−angle)
and δ measured from its center:

```text
Linear      x = δ·u/L + ½       L = scale·(|u.x|·W + |u.y|·H)
Reflected   x = |δ·u|/L         L as above
Radial      x = |δ|/L           L = scale·√(W² + H²)/2
```

## Where the code is

| File | Role |
| --- | --- |
| [`filter_library.wgsl`](../../assets/filters/filter_library.wgsl) | Noise and most filters |
| [`effects.wgsl`](../../assets/filters/effects.wgsl) | Tone and color |
| [`color.wgsl`](../../assets/filters/color.wgsl) | Encoding, *Y* and `lum` |
| [`artistic_cells.wgsl`](../../assets/filters/artistic_cells.wgsl) | Dither Spread, Scatter |
| [`manifest.json`](../../assets/filters/manifest.json) | Controls, ranges, spaces, reach |
| [`effects.rs`](../../crates/layer-render-wgpu/src/effects.rs) | *S*, positions, footprint |
| [`gradient.wgsl`](../../crates/layer-render-wgpu/src/gradient.wgsl) | Gradients |
| [`artwork_query.rs`](../../crates/layer-core/src/artwork_query.rs) | Sampling a gray |
