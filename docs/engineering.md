# Building the Capy Canvas engine

[Technical documentation](README.md) · [Project introduction](../README.md)

At 120 Hz the engine has 8.3 ms to turn new pen samples into pixels. On a tablet
it does that with one pool of memory shared by the CPU, the GPU and every other
app. The drawing may hold hundreds of layers, a gigapixel photo, or paint that is
still wet.

This paper covers the algorithms we settled on, what each one replaced and what
it costs. The [performance results](PERFORMANCE_TARGETS.md#where-we-stand) show
where it still misses its targets.

## Tiled memory model

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/engine/memory-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/engine/memory-light.svg">
    <img src="assets/engine/memory-light.svg" width="880" alt="Tiles on screen are in VRAM, nearby tiles are in RAM, and the rest of the image and its undo history are on disk.">
  </picture>
</p>

### Immutable tiles

Two hundred full-canvas 4096 × 4096 RGBA8 layers take 12.5 GiB before masks or
undo. We store paint as sparse 256 × 256 tiles. Tiles are live as `RGBA32Float`
on the GPU and compressed losslessly at the document's bit depth everywhere else.

A compressed tile never changes. An edit writes new tiles and a new tile map, and
the undo step keeps the old map. Undo history, save snapshots and parked tabs all
point at the same bytes. A tile's bytes can sit in RAM, in the app's session store
on disk, or inside the opened `.capy` file. After a background checkpoint writes a
tile and its checksum matches, the tile is rebound to its disk location and the
RAM copy is dropped. Crash recovery reads that same store.

Moving content around is mostly bookkeeping. A crop changes offsets and copies no
pixels. Growing the canvas to the left shifts tile keys by whole tiles.

### Compose at the resolution on screen

The largest singular value of the view transform picks a power-of-two level whose
texels are no larger than a screen pixel, down to 1/16 scale. Each layer is
reduced to that level first, and blending happens there. Once the reduced layers
are cached, redrawing a zoomed-out view costs work in proportion to the window, not
the document.

Reducing before blending gives a slightly different answer from blending before
reducing whenever a blend mode is nonlinear. We accept that below 100% zoom.
Views at 100% and above, exports, color samples and fills use exact
document-resolution pixels.

A small image of the whole drawing stays pinned in memory. A tile that hasn't
arrived shows as a blurrier picture instead of a hole. Up to three workers decode
missing tiles, most urgent class first and nearest the view center within a class.

### Eviction by rebuild cost

LRU is a poor fit here, because cached pages of the same size differ enormously in
what they cost to recreate. One may be a copy, another the result of blending
eighty layers. The renderer uses GreedyDual-Size:

```text
priority = L + rebuild_work / bytes
evict the lowest priority, then set L to that priority
```

A page's priority is recomputed from the current `L` each time it is used. `L` only
rises, so an expensive page that nobody asks for is eventually overtaken by cheap
recent ones. Pages that the current or previous frame needed for more important
work are exempt.

Every allocation goes through one ledger that can say no. Refused work waits for a
specific release of memory instead of retrying each frame. An active stroke may
borrow the display's idle reservations. If nothing can be freed, the stroke is
withdrawn, the drawing keeps its last good pixels and the painter is told.

### One budget for two kinds of hardware

The process limit starts from 45% of RAM on tablets and 60% elsewhere, and drops
further when the operating system reports less free memory. It is divided in
priority order, with max-min fair shares inside each class: small requests are met
in full and large ones split what remains. On unified memory a GPU allocation is
charged once, against RAM. A discrete card gets a second pool with the same rules.

More: [stored pixels](internals/rendering.md#stored-pixels-and-the-viewport),
[memory budget](internals/rendering.md#gpu-resources-and-unified-memory),
[display composition](rendering/display-composition.md) and
[session recovery](internals/session-recovery.md).

## Fused shader pipeline

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/engine/pipeline-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/engine/pipeline-light.svg">
    <img src="assets/engine/pipeline-light.svg" width="880" alt="Pen samples become dabs on the CPU. The GPU paints the touched tiles, blends them between the layers above and below, and draws the screen.">
  </picture>
</p>

### Layers as a balanced tree

A layer stack looks like a loop from bottom to top, where any edit repaints
everything above it. Premultiplied source-over is associative, though:

```text
(A over B) over (C over D)  =  A over (B over (C over D))
```

We regroup each run of Normal layers into a balanced binary tree and cache its
branches per tile. When those branches fit in memory, changing one layer in a run
of *n* recomputes about log₂ *n* blends. While you paint, everything below the
active layer is held as one image and everything above it as another. A stroke does
the same work over 8 Normal layers as over 32.

Blend modes, clipping, masks and group opacity can't be regrouped this way. They
end a run and become nodes of their own, so a stack full of Multiply layers gains
less.
Damage is tracked as separate rectangles per brush contact. Two distant touches in
one frame don't invalidate the tiles between them.

### Fusing filters

A tile of `RGBA32Float` is 1 MiB. Four adjustments run as four passes read and
write 8 MiB per tile, mostly for intermediate images that are thrown away. Most
adjustments only need the pixel they are changing. For a chain of those we generate
one WGSL shader that calls each filter in turn, applies its mask and opacity, and
writes once: 2 MiB.

The shader is keyed by the list of filters and the blend space. Slider values live
in a buffer, so dragging one never compiles anything. Adding or reordering a
filter does.

A blur ends the fused chain, because its neighbors must exist in a texture before
it runs. The renderer then walks the dependency graph backward and grows the
requested region by each filter's reach. Reaches add along a chain, and parallel
branches take the largest.

Layer pixels are stored in linear light, but artists expect 50% black over white
to look middle gray. Documents set to Perceptual blend encoded values. The
conversion happens at the edges of a fused chain, and each shader is compiled once
per blend space rather than branching on every pixel.

### From pen to glass

A stroke is an append-only committed part plus a replaceable tail. Each frame
clones the brush state at the end of the committed part, runs it through the
latest samples and the predicted ones, and draws the result with the same shaders
into scratch tiles. Predicted ink can't leak into the drawing, and the finished
stroke is identical at 60 and 120 fps. Prediction shortens as the pen slows and
stops at a sharp corner, where a wrong guess is easiest to see.

On Android devices that support `VK_KHR_shared_presentable_image`, ink is drawn
into the buffer the display is already scanning out. This saves about one frame of
latency, and a fast stroke can tear. Each damaged region is finished off screen,
panels included, before it is copied over. Panning and zooming use the ordinary
swapchain, because a tear across the whole picture is easy to see.

More: [incremental composition](internals/rendering.md#incremental-composition),
[shader fusion](internals/rendering.md#shader-fusion-and-intermediate-images),
[blend space](internals/rendering.md#blend-space),
[stroke feedback](reference/instant-stroke-feedback.md) and
[Android presentation](platforms/README.md#android-presentation).

## Brush engine

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/engine/brush-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/engine/brush-light.svg">
    <img src="assets/engine/brush-light.svg" width="880" alt="The equations for dry contact in three steps, and the two linked grids of the watercolor simulation.">
  </picture>
</p>

The CPU handles what must happen in order: smoothing, pressure curves and brush
placement. Shaders compute every painted pixel. There is no CPU fallback.
Different media run different algorithms.

### Pencil, charcoal and chalk: an exact integral

A pencil line made of overlapping stamps gets darker or lighter with the spacing
between them. We model a tip of known shape pressing into paper that stays put, and
integrate the contact along the path.

```text
T = R + (1 + R/4)·d           threshold from tip recess R and paper depth d
C = smoothstep((p/2 − T) / W)  contact at pressure p, with W = 0.05
L = 1 − H + H·p²              pigment released, for hardness H
E = ∫ C·L ds / chord          exposure along the path under the tip
A = 1 − exp(−D)               opacity from accumulated dose D
```

The tip shape was chosen to make that integral cheap. An elliptical tip's recess
is a quartic polynomial along a straight sweep, and the smoothstep raises it to
degree 12. Seven-point Gauss–Legendre quadrature is exact through degree 13. The
shader clips the sweep to where contact changes and evaluates seven points there.
A bitmap tip would allow any shape, but has no general closed form, so dry brushes
don't offer one.

Cutting a steady sweep into more pieces gives the same dose, so the pen's sample
rate doesn't change how dark the line is. When tilt or pressure changes, each short
segment uses one fixed pose, which is an approximation.

Dose follows a grip rule. The first pass over a spot deposits in full. Beyond that
only a fraction sticks, from 12% at a light touch to 100% at full pressure. Light
hatching therefore darkens slowly as it is layered.

### Stamp brushes: binning with an error bound

The CPU sorts stamps into 16, 32 or 64 px screen tiles, picking the size that
minimizes the estimated work for that batch. A stamp is a 32-byte record. Each
pixel walks its tile's list in stroke order, keeps the running result in registers
and writes once. Order matters because buildup rules with a per-stamp cap aren't
commutative.

Ordinary colors accumulate in 16-bit integers. At 0.5% flow over 200 stamps, an
8-bit buffer ends 44 of its 255 levels short, because each step rounds away.

When a tip image is magnified at least twice, neighboring pixels are nearly equal,
and the stamps can run on a grid 2 or 4 pixels apart. Before using it, the CPU adds
up each stamp's worst-case gradient and sampling error for every 64 px block. The
coarse grid is allowed only while the sum stays under 2/255. If a later stamp
breaks the bound, the stroke is promoted to full resolution.

### Blenders and wet paint

Each smudge stamp reads what the previous one wrote, so stamps done literally need
a pass each. The blenders combine up to six contacts into one backward displacement
and make one filtered read of the canvas for all of them. This approximates the
feedback between those six. Strength is a function of distance traveled, not stamp
count, and the averaging radius grows with its square root. Many short passes
therefore blend about as widely as one long one.

Oils and gouache carry a 64 × 64 half-float image of the paint on the tip. It
turns with the brush, so one side can hold blue while the other stays yellow.

Pigment mixing uses single-constant Kubelka–Munk on five spectral bands fitted to
[Spectral.js](https://github.com/rvanwijnen/spectral.js) data. Mixing RGB values
directly can't turn blue and yellow into green. Five bands can't represent every
color, so the remainder travels alongside and is added back. Unmixed paint returns exactly the
color that went in, including HDR and out-of-gamut values.

### Watercolor: two coupled solvers

One grid can't do both jobs. Water pushed by a brush moves many pixels per step,
while capillary flow happens between neighboring paper fibers. We run a momentum
solver on 20 px cells and a lattice Boltzmann solver on 4 px cells, or 8 px on
slower GPUs.

The coarse grid advects velocity, applies the brush's push and slows it with
friction whose time constant *τ* grows with water depth *h*. Gravity is an implicit
shallow-water step:

```text
(4 + Δx²/ℓ²)·q = Σ q(neighbors) − div u       ℓ² = g·h·Δt²·τ/(τ + Δt)
u ← u − ∇q
```

An incompressible solve would make a push at one end of a wash felt at the other.
Here the pressure *q* fades over a distance set by depth. Deep puddles slosh and
thin films barely move. The short range also means 12 Jacobi iterations are
enough, run two per dispatch.

The fine grid is a five-direction (D2Q5) lattice with two relaxation rates. Paper
height sets how much water each cell absorbs. Only the excess flows, and part of it
bounces back at every cell face. Pigment moves as a flux both neighbors agree on,
so what leaves one cell enters the next. Water evaporates faster at a wet boundary,
which draws pigment outward and leaves the dark rim.

Four-pixel cells alone would give blocky edges. Each cell also stores which of its
16 pixels the brush touched, and the final pass uses that mask.

Only wet tiles are simulated, in fixed 1/60 s steps with at most two per frame.
When the GPU falls behind, paper time slows down and the brush keeps responding.
A wash freezes half a second after it settles, or after 20 seconds without new
paint. Its output is ordinary layer pixels: saving records what you see, and Undo
never replays the simulation.

More: [dry contact](internals/contact-brush-engine.md#dry-media) and
[why it was chosen](history/brushes/dry-media-contact.md),
[blenders and stamps](reference/gpu-brush-engine.md),
[pigment and watercolor](reference/painterly-paint-state.md).

## ctk

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/engine/ctk-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/engine/ctk-light.svg">
    <img src="assets/engine/ctk-light.svg" width="880" alt="Input goes to the interface or the canvas. The artwork, its blur, the glass and the controls meet in one render pass.">
  </picture>
</p>

### One surface for canvas and controls

The usual design puts a GPU canvas in its own surface and lets the system place
native controls over it. An earlier `ctk` worked that way. The canvas and the
controls could come from different frames, and matching them took a pairing protocol
in every platform shell. Now `ctk` draws the controls into a texture, and the canvas
presenter combines artwork, blur, glass and controls into one image per frame.

Writing our own toolkit means owning text editing, accessibility and input methods.
In return, one implementation runs on all five platforms:

| Platform | Shell | Graphics |
| --- | --- | --- |
| Linux | `ctk-wayland` | Vulkan |
| Windows | `ctk-win32` | Direct3D 12 |
| Android | `ctk-android` | Vulkan |
| macOS, iPadOS and iOS | `ctk-apple` | Metal |
| Web | `ctk-web` | WebGPU |

In the native apps, input, layout, interface compositing and the canvas have
separate threads. Layout publishes an immutable scene. The compositor thread owns
scroll offsets and running animations, so a list keeps scrolling while layout is
busy. The web app runs the same stages on the browser's event loop and has no such
protection.

### Contrast glass

Operating systems offer blurred materials, but over a canvas that changes every
frame they blur again every frame, with a tint we can't control. The presenter
already has the artwork, so it blurs that: a dual-Kawase pyramid at quarter
resolution, computed only under glass. While you pan, the cached blur is moved
with the canvas and recomputed every fourth frame. During a stroke it is left
alone.

Blur doesn't fix readability. White text over blurred snow is still white on
white, and a tint strong enough for snow turns every panel opaque. Contrast glass
works per pixel in OKLab. It moves the backdrop's lightness only as far as needed
to stay a set distance from the text, 0.26 to 0.40 in dark themes depending on the
transparency setting. Hue is kept and saturation fades with the distance moved.
Backdrops that already contrast pass through unchanged.

More: [the toolkit](ui/toolkit.md), [panel transparency](ui/panel-transparency.md)
and [platform integration](platforms/README.md).

## What this doesn't solve

- **Large wet and blending brushes** fall behind the pen at 512 px. Their cost
  grows with the area they read, and binning doesn't help.
- **Gigapixel navigation** runs at 116–120 fps on our fastest tablet and 6–20 fps
  on the two Windows laptops we tested.
- **Stacks of non-Normal blend modes** gain little from the layer tree.
- **Shader time isn't latency.** Input can wait in a queue while the GPU is idle.
  We measure presented frames, the gaps between them and
  [response to the pen](performance/responsiveness.md) on real tablets.

[Known gaps](performance/known-gaps.md) has the measurements. To change something,
start with the [developer guide](development/README.md#find-the-right-place-to-change).

## Component designs

One page owns the design of each engine. It holds the details this paper leaves out.

### Memory and files

| Engine | What its page explains |
| --- | --- |
| [Tile storage and GPU memory](internals/rendering.md#stored-pixels-and-the-viewport) | Where pixels live, which formats they use and who may allocate. |
| [Zoomed-out composition](rendering/display-composition.md) | Blending at screen resolution, and where it differs from exact pixels. |
| [Documents and undo](internals/documents.md) | What a drawing records, and how edits and history share it. |
| [Session recovery](internals/session-recovery.md) | Checkpoints that survive a crash halfway through a write. |
| [The `.capy` format](reference/capy-package.md) | Records, resources and what an older app does with newer data. |
| [PSD and Clip Studio files](reference/psd-and-clip.md) | How each layer, effect and object maps in both directions. |

### Rendering

| Engine | What its page explains |
| --- | --- |
| [Layer composition](internals/rendering.md#incremental-composition) | Damage, cached branches and blend boundaries. |
| [Filters](reference/runtime-filters.md) | Filter definitions, their color spaces and the photo adjustments. |
| [Resampling](internals/rendering.md#resampling) | Which kernel each transform uses and how large ones are split. |
| [Vector layers](internals/rendering.md#vector-layers) | Drawing paths as resolution-independent coverage. |
| [Text](internals/text.md) | The text model, from typed words to saved outlines. |
| [Color](internals/portable-color.md) | ICC transforms, photo codecs and memory limits. |
| [Shader startup](internals/shared-shader-readiness.md) | Which pipelines must be ready before a tool accepts input. |

### Brushes and editing

| Engine | What its page explains |
| --- | --- |
| [From samples to dabs](internals/brushes.md) | Smoothing, tapers, pressure and dab placement. |
| [Prediction](reference/instant-stroke-feedback.md) | The replaceable tail of a stroke and its error limits. |
| [Dry contact](internals/contact-brush-engine.md) | Pencil, charcoal, chalk and crayon. |
| [Stamps and blenders](reference/gpu-brush-engine.md) | Read and write rules for brushes that depend on the canvas. |
| [Pigment and watercolor](reference/painterly-paint-state.md) | Paint load, wetness and what a wash saves. |
| [Healing and cloning](internals/brushes.md#healing-brush-and-spot-healing-brush) | Matching a copied patch to its surroundings. |
| [Liquify](internals/liquify.md) | One composed coordinate map over the original pixels. |
| [Selections](ui/selection-tools.md) | Selection tools, edge snapping and saved masks. |

### Interface

| Engine | What its page explains |
| --- | --- |
| [ctk](ui/toolkit.md) | The toolkit crates and what each layer may know. |
| [Glass](ui/panel-transparency.md) | Backdrop blur, contrast and cost. |
| [Docking and window controls](ui/shared-ui.md#docking) | Panel layout shared by every platform. |
| [Platform shells](platforms/README.md) | What each operating system must provide. |
