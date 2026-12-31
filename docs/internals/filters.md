# Filter engine

[Editor internals](README.md)

A filter layer never bakes its result. It runs again whenever something below it
changes, so a stroke under five filters runs all five in every frame. One full-size
intermediate image of a 24-megapixel photo takes 384 MB in 32-bit float, which
rules out a texture per filter. The [whitepaper](../engineering.md#fusing-filters)
shows what fusing filters into one shader saves, and [Filter
mathematics](filter-math.md) has the equation of each filter.

## Fusing a chain

<p align="center"><img src="../assets/engine/filters-fusion.svg" width="880" alt="Three color filters share one pass, a blur takes two, and two more filters share one. Inside a fused pass one color goes through each filter and a mix that reads the filter's opacity and mask."></p>

A filter can join a fused pass when each output pixel depends only on the pixel
under it. A chain ends at a filter that has image passes, reads the clock or
carries a table of its own, such as a 3D LUT, and at every custom filter. Within a
chain all filters belong to the same layer or stack, expect the same color
encoding, and have masks that line up with the canvas.

WebGPU guarantees 16 sampled textures per shader stage. The pass reads two images,
which leaves 14 masks. Chains have no length limit of their own, but from the
fifteenth filter on, one with a mask starts a new pass.

The generator pastes each WGSL module once and emits a block per filter:

```text
c  running color, premultiplied     o  opacity
f  the filter's entry point         m  mask value, or 1

Normal        c ← mix(c, f(c), o·m)
other modes   c ← blend(c, f(c), mode, o·m)
```

In a Perceptual document *c* holds encoded values, because opacity, masks and blend
modes act on them. A filter that models light needs linear ones, so its block
becomes `encode(f(decode(c)))`. That happens around every such filter, since the
mix between two filters is itself an encoded operation.

When the pass before a chain only draws one layer over the tile, that blend moves
into the chain's first lines and its texture disappears too.

### What compiles and what doesn't

Everything a control can change sits in one storage buffer of 16-byte records:

```text
4   coordinate mapping
1   opacity, blend mode, mask default, time
1   table directory, zoom level
n   one per control, 65 per curve or gradient
```

The first three filters in the figure take 25 records, or 400 bytes. A curve's 65
records are a header and up to 32 cubic segments. The shader finds the segment in
at most five binary-search steps and evaluates the cubic, so no curve is baked to a
table.

The pipeline is keyed by the kind of pass, the filters in order, the blend space,
and two facts about the values: whether every filter blends Normal, and whether the
coordinate mapping is the identity. Both select shorter code. Changing one filter
from Normal to Multiply compiles a second variant, and changing it from Multiply to
Screen doesn't. Every chain starts from the same shared library, so before
compiling, Naga validates the module and removes the functions its entry point
can't reach.

### Filters that change coverage

Zoomed out, a texel of the screen's grid covers several document pixels. Color
filters run once on their average. Threshold can't, because the threshold of an
average is not the average of thresholds. For Threshold and Brightness to Opacity
one invocation runs the whole chain on every document pixel under its texel and
averages the results. If the filters ignore position, a pixel with the same bits as
the one before it reuses that result.

## Planning regions

<p align="center"><img src="../assets/engine/filters-regions.svg" width="880" alt="A requested tile widens through Crystallize and Blur on its way down to the layer and stops at the layer's edge. A dab widens through the same filters on its way up. For a two-pass blur, the scratch image is taller than the output and the input is wider still."></p>

A blur with σ = 20 px reads 60 px beyond its output on every side, and the filter
under it has to supply those pixels too. Each image pass declares its reach as a
formula over its controls. Crystallize declares 2.125 × cell + 3, for example. The
planner walks from the screen down:

```text
region[last] = output
region[i]    = grow(region[i + 1], reach[i]) ∩ support[i]
```

A Gaussian is two passes of 3σ, and each grows one axis. Only the input needs both
margins. After the image is resized or rotated, a filter keeps its original
coordinates through an affine mapping, and its reach goes through the same mapping.
Where branches meet, the region is the union of what each consumer asked for.

Support is the area where a layer has content, found by an earlier walk from the
bottom up. No request reaches beyond it. For filters that produce their own
transparency it extends one clear cell past the content. Sampling clamps at the
support's edge, and without that cell the border pixels of a small placed picture
smear across the canvas. The canvas edge gets no clear cell, so a blurred photo
doesn't fade there.

Damage uses the same reaches in the other direction. A dab's rectangle grows by
each filter above it, and only that area is filtered again from a cached input.
Kaleidoscope, Swirl and CRT may read anywhere, so any edit reruns them in full.

An image filter holds its input and output as textures. Images between its passes
go to scratch textures shared by all filters and sized for the largest request, one
for a blur and two in alternation for a custom filter with three or more passes. If
the plan exceeds the memory grant or the GPU's texture limit, the output is cut
into squares of 2,048 px, then 1,024, 512 and 256, each with its full margin, and
the first size that fits is used. A filter that reads the whole drawing can't be
cut. When it doesn't fit, the frame is composed without it and the app shows a
notice.

### Gaussian kernels of any size

A compute pass normalizes the kernel once per change of σ, truncated at 3σ. It
folds neighboring weights *a* and *b* into one sample placed *b*/(*a*+*b*) of the
way between them, at most 128 pairs. The table counts texels of the grid being
filtered, so at 25% zoom a 100 px blur uses the kernel for σ = 25.

The table ends at σ = 85 texels, where 3σ reaches 255. Past that the shader
computes weights as it goes and visits only samples inside the image. Everything
beyond the two ends is the clamped edge color, whose total weight has a closed
form:

```text
tail(x) = (erf(R/√2σ) − erf(x/√2σ)) / (2·erf(R/√2σ))      R = 3σ + ½
          x  distance to the outer edge of the last sample inside
```

The number of samples is then bounded by the image, not by σ.

### Two resolutions

Zoomed out, most tone and color controls, Gaussian Blur, Screentone and every
animated filter run on the screen's grid. Filters that depend on single pixels,
such as Unsharp Mask, Painterly and Crystallize, run there only while you paint or
drag a layer. Otherwise they run at document resolution and the result is reduced.
Exports always use document pixels.

A pattern finer than the grid would alias. A shader can ask for its *footprint*,
the width of its texel in document pixels. Film Grain multiplies its contrast by
grain size over footprint, which is about what averaging the grain would do.

## Local tone and haze

<p align="center"><img src="../assets/engine/filters-laplacian.svg" width="880" alt="A dark textured area meets a bright one. The illumination curve skips the texture but keeps the step, and lifting the shadows moves the dark side up with its texture unchanged. The remap curve is linear near zero and levels off at 1.5 stops."></p>

Shadows/Highlights and Clarity need the brightness of a pixel's surroundings, *b*.
It must ignore texture and still turn sharply at edges, or bright outlines appear
around dark shapes. We compute it with a *local Laplacian filter* (Paris et al.
2011). The original builds a new image pyramid for every coefficient of the result.
The fast version (Aubry et al. 2014) builds one for each of a few anchor
brightnesses *g* and interpolates between them.

It works on log₂ luminance *l*, averaged by area and coverage into a guide of at
most 768 px on the long side:

```text
r(l, g)    = 1.5·d / (1 + |d|)                     d = (l − g) / 1.5
detail[k]  = Σ_g w_g · (R_g[k] − up(R_g[k + 1]))   R_g = pyramid of r(l, g)
detail[top] = 0
b          = l − collapse(detail)
```

*w* interpolates linearly between the two anchors nearest the local mean *G*[*k*].
Anchors are at most half a stop apart over the picture's own range, so ten stops
take 21 pyramids. Only one is in memory at a time.

Small differences pass through *r* nearly unchanged and end up in detail. Large
ones level off at 1.5 stops, so most of an edge stays in *b*: the five-stop step in
the figure leaves 3.9 stops there.

The guide is far smaller than the photo, and stretching it would blur edges again.
Each pixel instead weighs its four nearest guide samples by bilinear distance,
coverage and similarity to its own brightness, 1/(1 + ((*l*ₛ − *l*)/1.5)⁴). A dark
pixel beside a window reads mostly from its dark neighbors. Then, with *m* = log₂
0.18:

```text
Shadows S, Highlights H   Δ = 2S·(1 − smoothstep(m − 4, m, b)) − 2H·smoothstep(m, m + 4, b)
Clarity A                 Δ = clamp(A·(l − b), −2, 2)
result                    rgb · 2^Δ
```

The sliders appear only in these last lines, so moving one reuses the guide.

### Dehaze

Haze adds airlight *A* over a scene *J* that survives with transmission *t*: *I* =
*J*·*t* + *A*(1 − *t*). Dehaze estimates both with the *dark channel prior*: in a
clear picture, almost every patch has a pixel where one channel is near zero. The
minimum of *I*/*A* over the channels and a 15 × 15 patch of the 768 px guide is
therefore a measure *d* of haze.

*A* is the brightest color among the 0.1% of pixels with the highest dark channel.
Finding exactly that share takes no sort. A histogram of one byte of the float's
bits picks the bucket that contains the cut, and four passes from the high byte
down give the exact threshold. Three more passes over the pixel index break ties,
so the same picture always gets the same airlight.

The patch minimum is blocky. A *guided filter* of radius 8 fits *d* as a linear
function of luminance *Y* in each window, so its edges follow the picture's:

```text
a  = cov(Y, d) / (var(Y) + 0.001)      b = mean(d) − a·mean(Y)
d′ = mean(a)·Y + mean(b)
t  = max(0.1, 1 − 0.95·amount·d′)      J = (I − A)/t + A
```

Bright neutral colors have no dark channel either and would be mistaken for haze,
so the correction fades out there. Negative amounts add haze with the same *A* and
*t*.

## Pattern filters

<p align="center"><img src="../assets/engine/filters-patterns.svg" width="880" alt="Crystallize: a circle around a pixel holds its nearest site and stays clear of the outer ring of cells. Painterly: of four overlapping sample blocks, the one that doesn't cross the edge wins. Screentone: dots are cut pixel by pixel where the tone changes."></p>

### Crystallize

Each pixel takes the color of the nearest site in a jittered grid, a Voronoi
diagram. If a site could lie anywhere in its cell, a pixel would have to test 5 × 5
cells. We keep sites in the middle half of each cell. The site of a pixel's own
cell is then at most √2 × 0.75 ≈ 1.06 cells away, and any site outside the
surrounding 3 × 3 is at least 1.25 away. Nine tests always find the nearest.
Stretch scales one axis before the search, so the bound holds for long crystals
too. The color is one document pixel at the site, never an average.

### Painterly

This is a Kuwahara filter. It looks at four square blocks that share the pixel as a
corner and takes the mean of the one with the least variance, which flattens
texture and keeps edges. When two blocks nearly tie, though, a tiny change in the
paint flips the choice and the pixel jumps. We blend all four with steep weights:

```text
weight = (variance + 10⁻⁶)^−4
```

Each block takes 3 × 3 samples at half-radius spacing, so any radius costs 36
reads.

### Screentone

Printed screentone is pure ink or bare paper at every pixel. Halftone reads the
picture at the center of each dot, so its dots stay round, and it needs an image of
the layer with a margin of 2 × size + 1. Screentone decides each pixel from that
pixel alone. It fuses like a color control, and a tone edge cuts through the dots.

```text
ink where  T(p) < coverage · density · (1 − luminance)
```

*T* is a round-dot height field passed through its own cumulative distribution,
which makes it uniform over a dot's cell. A 30% tone then inks 30% of the pixels at
any dot size. The distribution has a closed form, the area of a circle less the
four segments that stick out of the cell. Size and angle are rounded to a
whole-pixel vector (*m*, *n*), so the pattern repeats exactly and the *m*² + *n*²
pixels of a cell sample it evenly.

Zoomed out, the hard step widens with the footprint. Between 3 and 1.5 texels per
dot it fades into the plain gray, which keeps the pattern from shimmering.

## Pacing

<p align="center"><img src="../assets/engine/filters-pacing.svg" width="880" alt="Work allowed per frame halves after each late frame and climbs back in equal steps to its limit. At rest, exact pages are numbered outward from the center of the view."></p>

At 120 Hz a frame has 8.3 ms, and GPU work can't be taken back once submitted. The
renderer has to decide beforehand how much a frame may hold. It counts work in
texels. A frame gets 2²⁰ while the pen or view moves and 2²³ at rest, and every GPU
pass costs 2¹⁶ on top of the texels it writes.

The moving allowance adapts by *additive increase, multiplicative decrease*, the
rule of TCP congestion control. A frame is late when its CPU or GPU time exceeds
the display interval plus a floor. The floor is what a frame costs with almost no
optional work. The first late frame cuts the next to a single pass to measure it.
From then on a late frame halves the allowance and one on time adds 2¹⁷. Frames
already in flight under the old allowance can't halve it again. If they hold more
than one interval of GPU work, the next frame is limited to one pass.

The screen's grid is drawn in pages of 256 × 256 texels. Pages under the pen are
drawn whatever the allowance. The others wait for room and show their last pixels.

### Exact pages at rest

After a stroke over a zoomed-out drawing, filters that need document pixels are
evaluated again from them, starting at the center of the view. A page's cost
is estimated as its area times the images it reads, plus its filtered window times
the number of passes. One page always proceeds, and the rest wait once the estimate
exceeds the allowance.

A new stroke stops this work, and nothing has to be cleaned up. Each page records
the expression it came from, meaning the layers, filters and control values, and
the revisions of the pixels it read. An edit changes one or the other, so an old
page is never taken for a current one.

Filters that read neighbors are drawn in windows of 512 × 512 texels, one render
pass each. Between two passes the GPU can serve the rest of the interface.

### Guides in the background

A guide needs the whole picture. It is built on a worker thread from an immutable
snapshot, one at a time, at least 100 ms after the last one started and only when
no edit is pending. The picture is read in 512 px regions, halved down to 16 px
when memory is short. Until the new guide is ready the filter keeps using the old
one, so a stroke under Clarity shows at once and its tone settles afterwards. The
job checks for cancellation between steps and stops when a layer below it changes.
Over an animated filter, guides refresh every half second.

### Animated filters

Film Grain, Ripple and the other animated filters stay on the screen's grid even at
rest. While one plays, each cached image keeps the largest size it has needed, so
the windows of every frame reuse the same textures instead of allocating new ones.

## Where the code is

| File | Role |
| --- | --- |
| [`effects.rs`](../../crates/layer-render-wgpu/src/effects.rs) | Shader generation, pipeline keys, parameter records and pass reach. |
| [`scene_images.rs`](../../crates/layer-render-wgpu/src/scene_images.rs) | Region planning, cached stages and scratch textures. |
| [`scene/windows.rs`](../../crates/layer-render-wgpu/src/scene/windows.rs) | Cutting a filter that is too large for memory. |
| [`cell_plan.rs`](../../crates/layer-render-wgpu/src/scene/scale/cell_plan.rs) | Screen or document resolution for each chain. |
| [`local_tone.wgsl`](../../crates/layer-render-wgpu/src/local_tone.wgsl), [`dehaze.wgsl`](../../crates/layer-render-wgpu/src/dehaze.wgsl) | The two guides. |
| [`filter_library.wgsl`](../../assets/filters/filter_library.wgsl), [`artistic_cells.wgsl`](../../assets/filters/artistic_cells.wgsl) | The filters themselves. |
| [`frame_pace.rs`](../../crates/layer-render-wgpu/src/frame_pace.rs), [`refinement.rs`](../../crates/layer-render-wgpu/src/scene/scale/refinement.rs) | Frame allowance and exact pages. |
| [`effect_analysis.rs`](../../crates/layer-ui/src/effect_analysis.rs) | When a guide is rebuilt or cancelled. |

[Runtime filters](../reference/runtime-filters.md) defines the format of a filter,
and [photo adjustments](../reference/photo-adjustments.md) lists the exact
equations.
