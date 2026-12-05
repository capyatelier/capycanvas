# Painterly GPU paint state

[Technical documentation](../README.md)

Paths under `artifacts/` refer to ignored local outputs, not files shipped in
this repository. See [publication notes](../development/publication.md#publication-checks).

## Decision

Painterly brushes extend the existing incremental wgpu material pass. They are
not a second renderer and have no CPU pixel implementation. `layer-engine`
computes sequential input, dynamics, contact placement, stroke distance, and
explicit stroke start/end boundaries. `layer-render-wgpu` owns every canvas
sample, transfer, coverage update, reservoir exchange, watercolor wash step and
write, and edge operation.

The renderer implements these bounded kinds of state:

| State | Storage | Lifetime | Current use |
| --- | --- | --- | --- |
| Stroke coverage | two sparse R32Float 256×256 pages per touched color page | keyed to layer + stroke ID | uniform accumulation |
| Starting paint | one immutable sparse RGBA page per touched color page | keyed to layer + stroke ID | partial-opacity pointwise paint, erase and retouch |
| Watercolor wash | per-layer atlas of 64×64-cell slots: f32 water, pigment, flow, deposit, dry-tooth coverage and hold, packed contact coverage for the sixteen pixels in a cell, extent words, links, paper, coarse momentum grid and per-stroke GPU brush records | from its first dab until the capture that ends it is backed | simulated flow, written into the layer's pages |
| Watercolor wetness | one sparse R32Float surface per saved page; saved as U8/U16 tiles | persistent until merge | material identity and live edges of saved watercolor layers |
| Wet brush reservoir | two 64×64 RGBA32Float textures | active wet stroke; reused | spatial carried RGB + paint amount for oils/gouache |

Other wet brushes keep their state in the spatial wet reservoir; only saved watercolor
layers keep wetness on the canvas, while active watercolor strokes use their own
per-stroke scalar water/pigment belly and tip compartment records. A wetness value at
or above the 2/255 floor marks watercolor paint and the amount above it is
localized water, independent of pigment alpha. Every positive region remains wet until the user merges the
result and continues on a new layer. Untouched dry media on the same raster
layer is therefore not classified as watercolor.

## One incremental batch contract

`DabBatch` now includes `stroke_id`, `stroke_start`, and `stroke_end`. This is the
only lifecycle contract needed by the renderer:

- `stroke_start` initializes a wet reservoir when needed, releases starting-paint
  pages and lazily resets coverage pages;
- every persistent batch processes only newly emitted contacts; wet batches
  carry the reservoir forward, while smudge and liquify advance their own
  ordered canvas feedback;
- `stroke_end` optionally applies the legacy final edge pass for non-watercolor
  brushes that request it;
- preview batches fork committed coverage into recyclable sparse scratch and
  read any wet reservoir state, but cannot mutate persistent color or material
  state. A predicted wet batch that a later predicted batch of its stroke
  follows exchanges into a private 64×64 pair instead, named from its
  predecessor, its contacts and the pages it read, so the next predicted
  batch carries what it picked up.

The engine never merges batches across stroke identity or past a stroke-end
boundary. Undo and load restore committed raster tiles rather than replaying
strokes.

## Material transfer

Each material invocation of these brushes, a compute thread, owns one destination
pixel. It reads an immutable 3×3 neighborhood of source color pages and evaluates overlapping
contacts in submission order:

```text
coverage       = tip × grain
requested      = coverage × strength × color alpha × density × attack × remaining_charge
next coverage  = coverage_so_far + (1-coverage_so_far) × requested
source alpha   = opacity × (next coverage-coverage_so_far) / (1-opacity × coverage_so_far)
pickup         = source(position - motion × pull), optionally blurred
carried paint  = spatial reservoir sample (wet only)
paint color    = mix(pickup, carried paint) in the brush's Color mixing space
color output   = premultiplied source-over(destination, paint color, source alpha)
                 in the document's blend space
```

Transparent premultiplied source pixels do not contain a meaningful straight
RGB value. Wet pickup from an empty pixel preserves carried reservoir pigment,
and partially covered canvas cannot reduce reservoir amount. Deterministic
charge depletion is the only current material-loss control. Selected pigment
loads the wet reservoir once at stroke start and is not reintroduced by later
contacts.

A wet brush's Average pickup moves each part of the reservoir toward a
24-tap average of the paint under the footprint after every contact, from
spatial pickup at zero to Clip Studio Paint's single averaged Blend color at
one. Persistence keeps the carried color for a half-life in diameters
travelled, so spacing does not change it, and Pressure refill reloads the
selected color under firm pressure while a light touch only moves paint.

Smudge and the other blenders do not use that reservoir. Their page kernel
reverse-composes the ordered contact motion into one backtrace, samples a field
chosen by the blender kind from the immutable canvas, and mixes straight color
in the brush's Color mixing space without lowering existing alpha. This prevents
repeated source-edge scallops, transparent holes, and accidental selected-color
marks.

The CPU precomputes remaining charge as a deterministic exponential of traveled
stroke distance measured in brush diameters. This scalar is carried in the
existing fixed-size `Dab.material` field, so charge adds no texture lookup or
new upload. A spatial reservoir preserves brush-local variation for loaded oil
and palette-knife marks. Its bounded 64×64 ping-pong exchange runs in the same
compute pass as a wet microbatch of at most three contacts, after its page jobs. Smudge uses short deterministic
six-contact backtrace chunks with distance-normalized strength; liquify keeps
immediate one-contact destination ordering.

## Layer-wide watercolor

A Watercolor stroke paints a wash that the renderer simulates on its layer. Only
accepted dabs paint: each persistent dab injects water and pigment in the frame
that carries it, a replayed batch skips the dabs its stroke has already
injected, and predicted dabs neither inject nor draw. At stroke start the
renderer snapshots a GPU brush record from the brush's diameter, water load,
capacity, paint absorbance, pull, sharpness, bristle/blot character, ridge, hair
drag, tip shape and seeded hair tracks, plus a tip pigment compartment and
starting wetness sample. Each accepted contact advances bent teardrop/shaped-tip
kinematics (Pointed round, Flat, Mop, Rigger or Filbert) from position, pressure,
sample interval and tilt, exchanges water and pigment against the frame-opening
reservoir with bristle character, dry-paper tooth, free-film/halo lift and tip
exchange, applies rework ridge flux and six-track hair shear, and feeds coarse
momentum forcing. Each inject accounts for clean paint and picked-up pigment
separately in each colour channel. After a moving tip lays extra film, the next
input frame reads the remaining brush load even if the paper clock skips a
tick. An advancing wash or a lift can exchange pigment between the belly and tip, up to their
equilibrium concentrations. On pen-up, a dwell-gated lift bead
transfers capped excess water and pigment from the remaining belly load. The
wash keeps flowing, spreading and drying after pen-up. It keeps each 256×256
tile it reaches as a slot of 64×64 cells, 4×4 pixels each, in the layer's atlas:
water moves by a coarse momentum advector plus a five-direction two-rate lattice
Boltzmann flow whose links the layer's Paper blocks, an extent mask grows into
wet cells 15 times a second of paper time, and wet/dry coverage with dry-brush
tooth shapes the baked edge. Positive film transfer depends on both contact
time and distance travelled across the brush footprint. For fine marks, the
bake distributes pigment over the individual document pixels the tip touched.
The paper edge takes over when the brush spans the spread filter and the
contact is at least two paper cells across. A change to a partially covered
cell can show up to sixteen
times as strongly in one of those pixels. The refresh threshold accounts for
that. The selection closes the links of the cells it excludes. The wash steps on a fixed 60 Hz clock of paper time (at most two steps
a frame) paced by measured GPU tile cost; coarse momentum demotes cleanly to
lattice-only between strokes when full steps exceed frame budget. It freezes
once its wettest cell has stayed settled for half a second of paper time, or
once 20 seconds of paper time have passed since its last ink. A frozen wash
stops stepping and growing but keeps its atlas: the engine then ends it with a
capture, whose frame writes every tile that trails the wash, and the renderer
releases the atlas once that capture is backed.

The wash writes into its layer's own live pages. A write bakes the layer's
pixels from before the wash under the wash's paint, as an ordinary raster write
with its intent and receipt, so dry paint under a wash keeps its color. Tiles
that take fresh ink are written in their frame, and the rest of the wash's
changes are paced into the layer within a per-frame budget of tiles, which
halves after a frame that runs late and grows by one after each frame that fits.
A reader that spans frames, such as a region request, a fill edge, a retouch
reference, an effect input gather or a thumbnail, leases the layers it reads,
and the wash writes no paced tile on them until the lease ends.

The engine keeps a moving wash durable without adding Undo steps. At each
boundary that reads or keeps the drawing (Save, Export, a command or transform
that reads the layer, parking and quit) it captures the wash as the layer's root
with `refresh_raster`, once the input queued before the request has been drawn.
An action that writes a wet layer first hands it over with an ending capture,
and the wash ends at that root.

Tool Options and Brush Settings expose Brush shape under Tip (Pointed round,
Flat, Mop, Rigger and Filbert) and promote Water load as Watercolor's primary
control after Size and Strength, with Tip angle for Flat and Filbert tips.
Strength is the paint load: it stores `amount_of_paint` as Strength^1.5, so
100% is a full load; Clear Water and Lifting set full dilution and show no
Strength. Color pickup (under Mixing) and Character, Edge softness and Capacity
(under Watercolor) stay out of the Tool panel by default on hosts with Brush
Settings and show in Tool Options elsewhere. Water load and Capacity set the
brush reservoir's opening water volume, Color pickup scales wet pickup, Edge
softness is one minus hardness, and Character scales the preset's bristle and
blot texture, ridge and hair drag together, keeping their authored ratios.
Strength (`watercolor_strength`), Edge softness (`watercolor_edge_softness`) and Character
(`watercolor_character_scale`) replace the saved `paint`, `hardness` and
`watercolor_character` keys when edited. Watercolor hides Flow, Opacity,
Dilution, Paint load, Hardness, Spacing, Size variation, Rotation variation and
the old Character from its panels; their saved values still apply. The retired
wash keys (`wet_edge`, `edge_width`, `wet_flow`, `dry_flow` and `distance`) are
hidden from Tool Settings, Tool Options, Brush Settings and bubble rings, while
remaining readable for saved-data compatibility. Watercolor does not use the
spatial oil/gouache brush reservoir, and Tool Settings hides its Color mixing
choice, which the wash does not read.

Deterministic random rotation and small symmetric size jitter remain contact
settings for stamped brushes. Swept dry media bypass both variations. The
tip/texture contract remains general enough for a later contact compiler to
select masks or transforms from direction, direction change, speed, pressure,
tilt, or twist without changing the raster interface.

### Saved transport settings

`BrushTransport` saves a brush-owned, document-anchored conductance texture plus
scale, contrast, maximum distance, water load, wet-to-wet flow, wet-to-dry
flow, `capacity` and `pull_scale` (both defaulting to `1`). Four built-in
seamless fields cover long/short and broad/narrow fibers. The wash reads water
load, `capacity` and `pull_scale`; the layer's Paper shapes the flow, so the
conductance texture, scale, contrast, wet-to-wet flow, wet-to-dry flow and
maximum distance remain saved for compatibility.

### Saved wetness

A layer saved with watercolor wetness keeps it. Its pigment is flattened
premultiplied RGBA, and a sparse R32Float channel stores the persistent
`WATERCOLOR_FLOOR` of 2/255 plus water above that floor, in one surface per
saved page. The layer composes its live edge from them and transforms and saves
both. The floor keeps edges and material identity until the layer is merged
down, or until a Watercolor dab on it settles the wetness into the layer's
pixels. Strokes never write wetness.

## Uniform coverage and edges

Uniform accumulation stores raw contact coverage for the current stroke.
Ordinary drawing contacts combine requests as `c1=c0+(1-c0)*request`; Uniform
retouching and bristles retain their maximum-coverage response. A swept
contact shares its starting pose with the contact before it, which already laid
that pose's request `r0`, so it requests only `(request-r0)/(1-r0)`. One pass
therefore lays one even coat however the generator divides it, and paint builds
only where the pen leaves a pixel and passes over it again.
Uniform retouching multiplies raw coverage by
the sampled source alpha, so repeated contacts preserve source transparency.
For a pixel with old coverage `c0` and new target `c1`, the source-over alpha is:

```text
increment = (c1 - c0) / (1 - c0)
```

This reaches `c1` without applying already accumulated coverage twice. Stroke
Opacity limits the resulting contribution over the starting paint. Coverage
pages remember their owning stroke ID and restart from zero lazily when another
stroke first touches them; there is no canvas-wide reset. Kernels that write
whole pages, such as dry and Smudge kernels, read the shared zero page for that
first batch instead of clearing.

An after-stroke edge brush reuses those same pages. At pen-up, a full-screen
triangle is scissored independently to each touched page and reads a 3×3-page
coverage neighborhood. The edge strength is derived from the local coverage
gradient and applies the configured wet/burnt edge to the copied destination
color. Brushes that opt out never encode this pass.

Neither Watercolor nor saved wetness uses that pen-up operation. A layer with
saved wetness composes through a shader that samples pigment plus a sparse 3×3
wetness neighborhood and derives two bounded binary morphology bands from the
unioned mask. It displays a darker, denser immediate rim, a slightly lighter
inner band, and a faint outer bleed in every frame without mutating stored
paint. Outer boundaries and interior holes follow the same rule; overlapping wet
regions create no internal edge, and pigment alpha changes do not move the edge.

Each R32Float wetness surface costs 256 KiB per saved 256×256 page, or 64 MiB
for a fully covered 4096×4096 layer.

## Feature-specialized GPU work

The material shader has one semantic implementation and at most two prepared
page kernels per operation, selected once per batch:

| Enabled output | Storage written |
| --- | --- |
| Color only | color |
| Uniform coverage | color + coverage |

This is deliberately a small finite pipeline set. It keeps disabled-feature
bandwidth out of the fast path without generating a pipeline for every preset.
Color and coverage use source/destination ping-pong textures to obey portable
WebGPU read/write rules; each page kernel writes its whole inactive page.

## Painter presets and benchmark proof

Preset IDs 15–24 cover Textured Flat, Dry Scumble, Pastel Block, Transparent
Glaze, Opaque Gouache, Watercolor Wash, Wet Watercolor, Loaded Oil, Palette
Knife, and Natural Blender. Every sample uses four medium/large,
pressure-varying strokes in a shared coral/indigo/gold/teal palette over
localized swatches.

The release harness runs each brush on three fresh canvases, warms the exact
pipeline outside the timing window, and aggregates all frames rather than
choosing a favorable repetition. Coverage-only, wet-reservoir,
and smudge-advection brushes measure each primitive independently. Combined
brushes exercise attachment composition. The legacy optional after-stroke edge
kernel is reported in pen-up timing; the Watercolor wash's steps and layer
writes are included in ordinary move-frame work.

- `artifacts/benchmarks/painter-brushes-4k.md`
- `artifacts/benchmarks/gpu-4k-paint-state-regression.md`
- `artifacts/benchmarks/complex-brush-interactions-4k.md`
- `artifacts/brush-validation/destination/contact-sheet.png`
- `artifacts/brush-validation/watercolor-v4-capillary-relaxation/contact-sheet.png` (historical conductance transport)
- `artifacts/benchmarks/watercolor-relaxation-4k.md` (historical conductance transport)
- `artifacts/brush-validation/watercolor-transport-v3-relaxation/contact-sheet.png` (historical conductance transport)

These measurements demonstrate the required workload on the recorded GPU; they
do not prove a globally optimal implementation or replace input-to-present
traces on every target. The acceptance gate is move and pen-up completed-work
p99 below 8.33 ms, with every wall-clock maximum and over-budget count retained
for diagnosing host/GPU scheduling noise.

The functional galleries are separate from that timing composition. The
general two-phase gallery checks isolated continuity and destination
interaction. The watercolor gallery, which checks pressure, opacity, size,
glazing, same-layer two/three-pigment interaction, interior boundaries, dynamic
curves, and lower-layer isolation, and the transport matrix, which varies
long/short and broad/narrow conductance, rate, and 16–88 px distance, are
historical: they record the event-driven conductance transport that the
simulated wash replaced. See the `artifacts/brush-validation/README.md`.

## Future physical paint boundary

A later physical prototype may add pigment load, paper absorption, height, or
bristle state. It should preserve this ownership:

- add versioned sparse material channels behind `layer-render-wgpu`;
- sample them in feature-specific GPU passes, never on the CPU;
- give predicted tails private speculative material state before allowing them
  to evolve persistent physics;
- introduce damaged-region checkpoints once state changes with time and can no
  longer be reconstructed from immutable strokes alone;
- retain the current dry, uniform, bounded smudge, ordered liquify, and bounded wet
  reservoir paths for brushes that do not request the more expensive simulation.

The Watercolor wash already changes with time. It keeps predictions out of its
state and makes its pixels durable through raster captures rather than material
checkpoints; see [layer-wide watercolor](#layer-wide-watercolor).
