# Glass and corners

[Workspace and UI](README.md)

Panels, bars and menus show a blurred copy of the artwork, drawn by the same
render pass as the canvas. The whitepaper has
[the outline](../engineering.md#contrast-glass). This page covers the filter, when
its result can be reused, the lightness curve that keeps text readable, how glass
and canvas are composited, and the corner shape.
[Panel transparency](panel-transparency.md) lists which surfaces are glass at each
setting, and [the toolkit](toolkit.md) covers damage and frame pacing.

## A wide blur from three small passes

<p align="center"><img src="../assets/engine/glass-blur.svg" width="880" alt="Artwork at quarter resolution is averaged with five taps into eighth resolution, then with eight taps back into quarter resolution. The resulting kernel is as wide as a Gaussian with a standard deviation of 16.5 pixels, with a dip in its center."></p>

The blur has a standard deviation of 16.5 px. A separable Gaussian that wide
needs about 100 taps per axis, and at 120 Hz it would share 8.3 ms with the
canvas.

The filter is a dual Kawase pyramid (Bjørge, 2015), which places bilinear taps
between texels on the way down and again on the way up:

```text
A₂ = artwork drawn at 1/4 size, each sample covering 4 × 4 px
A₃ = (4 A₂(x, y) + Σ A₂(x ± h, y ± h)) / 8
B₂ = (2 Σ A₃(x ± h, y ± h) + Σ A₃(x ± 2h, y) + Σ A₃(x, y ± 2h)) / 12

h  = 1.7 texels of the level being read
σ² ≈ 4 + h₁²/2 + 4h₂²/3      h₁ = 6.8 px, h₂ = 13.6 px
```

The screen pass reads `B₂` with one tap. That adds up to 1.6 texture reads per
screen pixel, plus the canvas shader once per 16 pixels.

Going back up to half resolution would add the most expensive pass of the pyramid.
Stopping at a quarter takes a larger `h` for the same width, and taps that far
apart leave a hole: the kernel is a third lower at its center than 12 px away. On a
hard edge this barely shows. The blurred profile stays within 6% of the Gaussian's.

`A₂` continues 40 px past the window with real artwork. Clamped taps would put
about 40% of the filter's weight on the outermost row of pixels, and a paper edge
sliding under a docked bar would change the glass by 24 to 46 codes out of 255 in
one pixel of pan. The paper's edge is also integrated over each 4 × 4 px sample,
because point sampling would move it in steps of 4 px.

The pyramid averages whatever the window surface stores: sRGB codes on a common
8-bit surface, linear light on scRGB and PQ codes on a PQ surface.

## Reusing the blur

<p align="center"><img src="../assets/engine/glass-reuse.svg" width="880" alt="Left: a stroke's damage grown by 58 pixels overlaps the edge of a panel, and only that strip is blurred again. Right: during a pan the cached area moves with the canvas under a fixed panel for three frames, then is blurred again."></p>

A stroke changes the canvas every frame, and a pan changes every pixel under
every panel.

The cache holds `B₂` in screen space, with rectangles marking where it is valid.
Any pixel can affect the result up to 58 px away, so damage maps to work like
this:

```text
reach    = 12 + 4(h + 1) + 8(2h + 1) = 58 px
affected = (damage ⊕ reach) ∩ glass       filtered again
source   = affected ⊕ reach               artwork drawn again at 1/4
```

New glass is blurred with another 96 px around it. Over a still canvas, a panel
can be dragged that far before its blur is recomputed.

During a pan, pinch or rotation the camera change moves into the lookup. With
`D₀` the document-to-screen transform the blur was made with and `Dₜ` the current
one, glass at pixel `p` reads

```text
B₂(M p)      M = D₀ Dₜ⁻¹
```

Three frames in a row can do this, and the fourth blurs again. A panel whose
corners `M` maps outside the valid area forces a blur sooner. Blurs made during a
gesture carry 48 px of slack instead of 96, and at a window edge the lookup may
run that far past the cache, repeating its outermost row. Artwork arriving under a
panel can be three frames late, and while zooming the blur's width scales with the
canvas until the next refresh. When movement stops, the next frame blurs again. If
no frame follows, a timer draws one after two refresh periods.

While a stroke or a canvas handle drag is active, damage only accumulates.
Refreshing the glass on every frame of a nearby stroke would delay the ink. Glass
beside the pen shows the canvas from before the stroke, and the first frame after
release updates every part the stroke reached.

## A curve instead of a tint

<p align="center"><img src="../assets/engine/glass-contrast.svg" width="880" alt="Lightness of the glass against lightness of the backdrop, for white text. Contrast glass equals the backdrop until 0.32 below the text and is flat from there. A tint that reaches the same gap over white is a shallow line that lifts black and darkens everything bright. Six swatches compare the two."></p>

At the Medium setting, a dark theme's text needs a backdrop at least 0.32 below
it in OKLab lightness. To guarantee that over a white canvas, a tint in the
theme's background color needs an opacity of 0.53. It then lifts black artwork
to `L` = 0.22 and takes half the contrast out of everything else.

Contrast glass computes each pixel from its blurred backdrop `L`, `C`. The text
has lightness `T`, and `s` is −1 for light text and +1 for dark text:

```text
d  = max(s (L − T), gap)               distance from the text
d′ = clamp(d + step, floor, limit)     d′ = d where there is no step
L′ = T + s d′

ρ  = L′/L
C′ = C · min(ρ, 1.5) · min((1 + ρ)/2, 1) · min(1 − |L′ − L|/0.6, 1 − cut)
```

Title-bar controls have no step and `cut = 0`. Their curve is the solid blue line:
the backdrop's own lightness up to the gap, and constant above it. Everything
brighter than that point gets the same lightness, and only hue and chroma still
tell it apart. The gap is a distance in OKLab and not a WCAG ratio. White text at
0.32 has a ratio of 2.9:1.

Docked panels should still look like panels. Their `step` is solved so that glass
over the empty area around the canvas gives the opaque theme's panel color.
`floor` and `limit` then keep `L′` within 0.06 of that color at Medium, which is
the dashed line, and `cut` removes 65% of the chroma in dark themes. Panels also
stop 0.04 short of black and white, because white can't carry a hue.

Chroma scales with `ρ` because the same OKLab chroma looks stronger on a darker
color. With chroma held constant, yellow artwork turns muddy brown under dark
panels and nearly gray under light ones. The result can still leave sRGB. Along
the line from gray to the edge of the gamut, `u` = 1 is the edge, and

```text
u′ = 0.8 + 0.15 e/(e + 0.15)      e = u − 0.8 > 0
```

compresses the last fifth, so saturated colors change slightly even where the
lightness doesn't.

A hovered control steps toward the text, or away from it where that would cross
the floor. The whole control has to agree, so the vertex shader reads a grid of up
to 16 × 8 blur samples and chooses once. The choice is blended over one step
width. A hard switch changes a control by about 51 codes when white paper moves
one pixel under it.

The curve costs three cube roots, a matrix and a gamut test per pixel. The three
unprobed rules covering the most area are therefore evaluated in the last blur
pass, at quarter resolution, into three more render targets where the device allows
them. Glass using them costs the same single tap as the plain blur.

## One pass with the canvas

<p align="center"><img src="../assets/engine/glass-pass.svg" width="880" alt="Left: a panel divided by a five by five grid. The cross in the middle is fully covered, and the corner blocks and outline need coverage. Right: a shallow gradient under a tint. Dithering before the tint leaves steps one code high, and dithering after it follows the line."></p>

Drawing the canvas and then covering it with panels would shade every pixel under
glass twice. Grid lines through the corners split each glass rectangle into 5 × 5
blocks. The cross in the middle is fully covered, so the artwork isn't drawn there,
and the glass is one tap per pixel. Only the corner blocks and a 3 px outline are
blended by coverage. Everything goes into a single render pass:

```text
artwork → cursor → glass → Navigator → interface → menus and lifted panels
```

The toolkit draws the interface into its own premultiplied sRGB image. On an 8-bit
surface, laying a translucent tint over a stored blur rounds twice, and shallow
gradients break into bands one code high. Dithering the blur doesn't help. A tint
of opacity 0.845 scales one code of noise to 0.155, and the second rounding
removes it, which is the gray line in the plot. Where interface covers the cross,
one shader reads both images, composites them in floating point and dithers once:

```text
u = 2 fract(52.98 fract(p · (0.0671, 0.00584))) − 1
n = sign(u) (1 − √(1 − |u|))
```

This is interleaved gradient noise reshaped to a triangular distribution. Exact 0
and 1 are left alone, so black and white stay clean.

On HDR screens the pass writes the surface's own encoding. SDR white is 1 on
extended sRGB surfaces, 2.54 in Windows scRGB and 203 cd/m² in PQ. Contrast glass
converts the blur to linear sRGB relative to that white and clamps it to 0–1
before the curve. A highlight behind a panel can't make it brighter than SDR
white.

### Glass over other interface

A panel can cover interface that is already in the toolkit's image. It has to be
removed there, or it would show through unblurred. If the panel is drawn with
strength `s` and a tint of opacity `τ`, the erase multiplies the image by `1 − a`:

```text
a = s(1 − τ) / (1 − sτ)      (1 − a)(1 − sτ) = 1 − s
```

After the tint, exactly `1 − s` of the old interface is left at every step of a
fade.

Menus, drawers and dragged panels blur the panels beneath them as well. The
artwork, the glass below and the interface are composited again at quarter size and
go through the same pyramid, for up to three stacked layers. This picture ends at
the window's edge and is mirrored there.

Shadows use the Gaussian's integral across a straight edge, evaluated on the
corner's distance function:

```text
shadow(d) = ½ erfc(d / (σ√2))
```

The `erfc` is a three-term approximation, and around a convex corner the result is
darker than a true blur. The shadow is multiplied by one minus the panel's coverage,
so it never shows through translucent glass. A border is the panel's coverage minus
the coverage of the same shape moved inward by the border's width, both taken from
one distance value.

## Superellipse corners

<p align="center"><img src="../assets/engine/glass-corners.svg" width="880" alt="Left: antialiased coverage of an 18 pixel corner. Middle: curvature along the corner for exponents 2, 3 and 4. The circle jumps from zero to its full curvature, while exponent 3 rises from zero. Right: nested corners share a center, with a gap of 8 pixels at the sides and 9 on the diagonal."></p>

Where a circular corner meets a straight side, curvature jumps from 0 to `1/r`. The
curve `|x|ⁿ + |y|ⁿ = rⁿ` with any `n > 2` starts at zero curvature. Capy Canvas uses
`n = 3`, whose curvature peaks at `1.78/r` on the diagonal, against `2.52/r` for
`n = 4`.

Glass, panels, borders, shadows and clips all evaluate this shape per pixel. The
norm is a polynomial, with no `pow`:

```text
‖v‖ = m g(t)        m = max(|x|, |y|)      t = min(|x|, |y|)/m
g(t) = (1 + tⁿ)^(1/n) ≈ 1 + t²(c₂ + c₃t + c₄t² + c₅t³)

coverage = clamp(½ − (‖v‖ − r), 0, 1)
```

The four coefficients come from four conditions. `g(1)` is exact, and `g′(1)` is
half of it, which makes the two mirrored halves meet on the diagonal without a
crease. The other two make `g` exact at `t` = 0.38 and 0.684. On a 300 px corner
the outline is off by at most 0.06 px. The exponent is fixed when the shaders are
compiled.

`‖v‖ − r` is not a true distance. Its gradient is 0.89 on the diagonal, so the
antialiased edge is 1.12 px wide there and 1 px at the sides. Slider thumbs are
full superellipses with unequal half-widths, and their norm `E` is 1 on the outline
whatever the size. They divide by its gradient, which gives Taubin's first-order
distance `(E − 1)/|∇E|`. The concave feet that join a tab to its panel use the same
norm with the sign reversed.

### Nested corners

A tile inside a toolbar and the toolbar around it must share a corner center.
Tiles have a radius of half their shorter side, and the container adds its padding:
in a drawer, rows with an 18 px radius and 8 px of padding give 26 px. Both outlines
are then level sets of one norm.

The gap between them is the padding at the sides and `2^(1/2 − 1/3)` = 1.12 times
that on the diagonal. A gap of constant width would need an outer curve that isn't
a superellipse.

## Refraction on the phone sliders

The size and strength sliders on phones are a lens over the canvas. The rail's
height falls off toward its edge as `(1 − t⁴)^¼`, where `t` is 0 on the center line
and 1 at the edge. The surface normal follows from its slope. A vertical view ray is
bent by Snell's law with an index of 1.65 and reads a sharp strip of the canvas
where it lands. Schlick's approximation mixes in the blurred canvas toward the rim.

The sliders are never reprojected. The strip and its blur are drawn again whenever
the camera moves.

## Where the code is

| Part | Code |
| --- | --- |
| Pyramid, cache, reprojection, glass bodies | [`backdrop_blur.rs`](../../crates/layer-render-wgpu/src/backdrop_blur.rs), [`backdrop_blur.wgsl`](../../crates/layer-render-wgpu/src/backdrop_blur.wgsl) |
| Lightness and chroma curve | [`glass-contrast.wgsl`](../../assets/shaders/glass-contrast.wgsl) |
| Gaps, steps and opacities per level | [`glass.rs`](../../crates/layer-ui/src/glass.rs), [`theme.rs`](../../crates/layer-ui-kit/src/theme.rs) |
| Frame order, HDR surfaces | [`present.rs`](../../crates/layer-render-wgpu/src/present.rs), [`view_color.rs`](../../crates/layer-render-wgpu/src/view_color.rs) |
| Dither | [`dither.wgsl`](../../crates/layer-render-wgpu/src/dither.wgsl) |
| Which surfaces are glass, erasing, shadows | [`composed.rs`](../../crates/ctk-render/src/composed.rs), [`shaders.rs`](../../crates/ctk-render/src/shaders.rs) |
| Corner curve | [`curve.rs`](../../crates/display-geometry/src/curve.rs) |
