# Brushes

[Technical documentation](../README.md) · [Architecture](../architecture.md)

A brush has two jobs: decide where and how to place marks along a stroke, then
evaluate those marks against the canvas. Capy Canvas keeps placement in the shared
CPU engine and pixel work in the GPU renderer. Every platform uses both parts.

Solid dry media use analytic relief and stationary paper to decide where pigment
contacts the canvas. Ink and textured paint share swept placement with their own
material response. See [Contact brush engine](contact-brush-engine.md) for the
implementation and [design decisions](../history/brushes/dry-media-contact.md).

## Brush definitions and strokes

[`BrushSnapshot`](../../crates/layer-core/src/lib.rs) describes the brush settings
captured for a stroke. It includes the tip, spacing, sensor mappings, color and
rendering behavior. Built-in definitions live in
[`presets.rs`](../../crates/layer-core/src/presets.rs); shared tool controls expose
the editable settings.
Preset constructors share liquify settings, painter mappings and paper grain. Grain brushes read the drawing's [Paper](../development/paper.md); a preset sets only how strongly it catches the tooth. Deep Charcoal, Light Charcoal, Chalk, Charcoal Pencil, Pastel Pencil, Charcoal Palm Rub and the Grainy Blender are the exceptions: their grain is their look, so each names a built-in paper with `fixed_paper_grain`. The image-tip brushes in [`stamp_presets.rs`](../../crates/layer-core/src/stamp_presets.rs) that catch a tooth name one too, except Design Pencil, Paint Marker and Canvas Smear, which read the drawing's.

Strength is the primary application control: pigment transfer for drawing,
removal for erasing, mixing for smudging and deformation for Liquify. Painting
settings retain the internal `flow` ID; Liquify retains `strength`. Opacity caps
one stroke's contribution over its starting paint, rather than reducing pigment
already present. A new stroke can build further. Liquify does not expose Opacity.
Zero Strength emits no painting contacts while retaining the brush-size cursor.
Pressure mappings scale the selected Strength instead of replacing it.
Analytic dry media use that result to scale calibrated material pressure, with
unit pigment feed before optical transfer. Strength changes contact recruitment
and conditional loading, rather than independently fading the pigment dose.
Shared [family settings profiles](../ui/toolbar-components.md#contextual-options)
place frequently used controls first and group the remaining controls.

*Dynamics* map a changing input to a brush property. Pressure might change size or
opacity; tilt can change the shape or rotation of a mark. Input availability varies
by device, but the mapping rules are shared. A stroke stores the settings it used,
so editing a brush later does not change old strokes during replay.

## From samples to dabs

The shared [input contract](input.md#platform-records) admits numerical samples
before cursor, tool and recording consumers.

The engine caps a contact at 131,072 retained real points plus its closing Up
sample. Reaching that limit commits the drawn prefix when raster capture is
available, preserving the closing timestamp for replay.

[`DabGenerator`](../../crates/layer-engine/src/brush.rs) processes the ordered path
and places contacts by distance traveled. A *dab* is one resolved brush contact:
its location, shape, color and other parameters are ready for the renderer.

Distance-based placement avoids making the brush density depend directly on how
many events a platform sends. Spacing, stabilization, taper and deterministic
variation shape stamped brushes. Swept dry media use neither spacing nor size
or rotation variation. The random seed is tied to the brush and
stroke so replay can reproduce its variation.

Brushes with a continuous rate, such as Airbrush and the stationary Liquify modes,
spray only while the pen rests within 3 captured screen pixels of where the rest
began. Spraying starts 100 ms into a rest, at the brush's rate, at the pen's latest
pose, and leaves the path, smoothing and spacing unchanged. Only pen samples enter a
stroke. A silent hold is timed on the frame clock from the frame that received the
last sample, and the stroke records it so replay matches live drawing.

Dabs and shared style data are collected into batches. The renderer receives those
batches through the [render contract](../../crates/layer-render/src/lib.rs), rather
than receiving a separate platform callback for each mark.
Pointwise paint packs each tile's intersecting dabs in stroke order. Revisiting a
tile does not make it evaluate intervening contacts elsewhere on the canvas.

## Stroke smoothing

Smoothing is one control from 0 to 100, initially 10 for every brush
(`tools::defaults`), without a section heading.
Slider travel is logarithmic, with 12 at 43% of the track and 30 at 66%.
Zero bypasses position and pressure smoothing. Each brush keeps its own choices. Selection
and coverage-mask painting use unsmoothed positions.

The shared engine uses the Curve fit model described in the
[curve design record](../history/brushes/curve-fit-work-in-progress.md).
It integrates a positive polynomial kernel over every delivered position and
pressure, so width changes land where the pen made them; continuous evaluation
between samples keeps the path smooth at low input rates. A press at the start
of a stroke, before the pen moves, keeps the pen's peak pressure.
Input-interval calibration keeps strength comparable across sample rates.
The selected smoothing strength applies at every pen speed. The captured view
scale keeps curve evaluation tolerance in surface pixels.

Committed geometry depends on real samples, regardless of whether stroke preview
is enabled. Preview continues that same curve with the full prediction lead up to
strength 10 and less lead above it, and ends with a contact at the curve's endpoint, as it does
without smoothing, so widely spaced brushes such as Liquify and Smudge follow
the pen every frame. On pen-up, the curve completes through its held endpoint, pressure included.
The up event's own pressure is not used: the lift continues the last measured
fall for at most one input interval. An enabled preview lands over 32 ms before
publication. The landing shows only the final stroke, built once at pen-up and
drawn out to the lift point, and publication saves those same contacts. With preview off or
at strength zero, a pen-up waits only while its uncommitted samples still expect sensor
updates, at most 32 ms after the latest one. Live drawing and
replay use the same completion path, including Smudge.

The [input policy](input.md#prediction-and-corrections) keeps smoothing preview
available for mouse and screenless tablets without adding input prediction lead.

## Tapers

Taper narrows a line's ends. Auto, Off, Fixed and Proportional are one choice that
opens the Taper section, between Smoothing and Tip. Brushes that can taper start at
Auto, except the presets without a springy point in `UNTAPERED_PRESETS` (markers,
sprays, erasers, broad nibs), which start at Off; a saved choice wins.
- Auto is decided at pen-down from the event's tool
  (`BrushSnapshot::taper_for_input`): a pen or its eraser draws with Off, and a
  mouse, finger or unknown tool with ends of 5 widths at pointiness 0.5. The end
  follows the lift speed in contact widths per second: a flick keeps the whole
  end, a slow lift shortens it and a held stop ends round. The start keeps its
  length. Presets that set `BrushSnapshot::fixed_auto_taper` resolve to Fixed
  5/5 instead, whatever the painter's own options. The stroke keeps the resolved
  choice. Auto shows no sliders.
- Fixed measures each end in full line widths: the slider is logarithmic up
  to 50 and typed values reach 200 (`BrushTaper::MAX_FIXED_WIDTHS`).
- Proportional measures each end as a share of the line (0–50 %), at most 50
  full widths.
- A Fixed line shorter than its start and end together shrinks both in
  proportion, so they meet and the line tapers over its whole length; a single
  end shrinks to the line. A Fixed taper fades in over a line's first 2 widths,
  so a tap stays a full dot.
- The start grows towards the highest pressure drawn so far, and each point of
  the end towards the highest pressure between the end's start and that point, so
  a light touch-down or a fading lift does not shorten either, and a press near
  the lift widens only the end from the press on.
- Pointiness shapes the end: 0 is a stubby bullet, 0.5 a round end and 1 a sharp
  point with straight sides. The outline is `(1 − (1 − u)²)^e` of the end's
  reference, with `u` the distance from the tip in end lengths and `e` the
  pointiness from 0.5 up, or rising from 0.12 to 0.5 below it; the pen's own
  value blends back in over the outer half, never below the line's value where
  the end begins, so a fading lift leaves the end's shape unchanged
  (`brush::taper::shaped`).

Taper acts on the output of the brush's Pressure → size curve and on contact
pressure, so size ranges and floors still apply, and ink and dry media both
lighten as an end narrows. It never moves or drops a contact or changes its
random values. Inside an end, it adds contacts between neighbours whose widths
differ by more than 2 % of the wider one (at least 0.05 px), most densely at the
tip, so round ends are not drawn as cones. Dry media also add contacts where the
contact pressure changes by more than 2 %, and at each end's boundary, and their
start, corner and end caps come from the shaped contacts. Any brush that can taper
shows the controls: every Uniform contact brush without dry media, and
every dry-media brush, whose size follows one Pressure mapping that rises, or
stays flat and multiplies or replaces, and whose other size mappings multiply
(`layer_engine::can_taper`); other brushes ignore it. Taper shapes only the
Pressure mapping's part of the size, and the other mappings scale it.

While the pen is down, contacts that a later lift could still change are held:
the last end length of the line and, for Proportional, the whole line until its
start reaches 50 widths. A Fixed line is held until it reaches its start and end
together, and at least 2 widths; after that its start is final as it is drawn.

Held contacts are drawn in the preview, shaped as if the pen lifted at the visible
tip, together with the tip's own contacts. For contact brushes the preview draws
within half a screen pixel or 4 % of the width, and its work per frame follows
the contacts it draws, not the held length: the path's kept contacts are chosen
once as contacts arrive, fixed points along the end's outline are added each
frame, and only those are shaped. Contacts are kept per brush width along the
stroke, so the chain does not change as the held start moves. Stamp brushes
instead thin interchangeable single-copy marks to half their drawn ellipse
diameter along travel (re-exposing pairs that shrink under taper), keeping
scattered, multi-copy, materially distinct, modulated, non-analytic Flow, and
non-hard or high-dose translucent Flow marks at source density; thinned soft
analytic Flow stamps scale dab flow within their dab alpha ceiling to
approximate release density while held. Brushes whose
contacts vary in size or position at random keep every tapered contact, because
the contacts added before each one share its random values.

Each frame's accepted input is one slice. Slices are saved in order, in one batch
per pass, once no later input can change them. Held work has one allowance, the
constants at the top of `brush::taper`: 16,384 contacts, 4 MiB and 256 pages (or
the pages one contact of the largest mapped size covers, if more), with dab bounds
deciding the pages. Once the newest contacts no longer fit it, the
zones stop growing there: a line keeps the start and end lengths it had, its start
is final, a Fixed taper has faded in, and an end shrinks to the contacts that fit.
The point depends only on the contacts, so live drawing, the preview, rebuilds,
corrections and replays all reach it, and nothing is saved early or replayed at
lift. Replays
regenerate the stroke from its real samples and recorded release batch ends
(`Stroke::taper_cuts`), so every path produces the same pixels. Masks taper once,
at release. Vector lines fit the shaped widths.

When changing taper, keep:
- taper Off byte-identical (compare the dabs of a fixed stroke set before and
  after the change);
- live slices equal to the replay, batch for batch
  (`canvas::tests::live_taper_slices_match_the_replay_batch_for_batch`);
- the `layer-render-wgpu` GPU check `taper_tests` passing.

## Corner sharpness

Solid round ink pens (`layer_engine::can_sharpen`: dry execution, swept contact,
analytic round tip with aspect 1, no dry media, strands, paper grip or
transport) carry `BrushSnapshot::corner_sharpness` (0–1, default 0). At 0 the
generator keeps no corner state (`brush::corners::Corners`) and emits the exact
dabs of an unsharpened stroke.

Above 0, `Corners` tracks committed untapered contacts, detects concentrated
turns on the outer side of a bend, and emits three swept dabs from the vertex
contact forming a bullet that sharpens toward the visible outer edges'
intersection (middle of the soft rim; reach capped at 4 visible radii, tangent
to both edges even while width changes).
Unsettled corners are closed into the live preview from a clone of the committed
state, so points grow as the pen moves and lifting leaves them unchanged.
Tapered strokes stage finished points with their slice and scale each point
about its corner by the vertex's thinned-to-untapered width ratio at release,
present and `shape_final`; landing previews preserve corner dabs by `contact[2]`
without relinking them. Vector lines force `corner_sharpness` to 0 so path
fitting keeps round corners.

## GPU execution

Ordinary ink and erase contacts use coverage and GPU blending. Textured brushes
also sample tip and grain resources. These paths can avoid the extra state needed
by brushes that interact with existing paint.

A destination-aware brush reads what is already on the layer. Smudge, wet mixing,
watercolor and deformation therefore require ordered operations and additional
GPU resources. Depending on the brush, those resources track coverage, wetness or
paint carried by the brush. Reading and writing the same image requires controlled
staging; it cannot be treated as ordinary independent source-over blending.

How a dab lays over paint follows the document's Blending. In a Perceptual
document soft edges, opacity and flow build up on the document's encoded values,
as in Photoshop and Clip Studio Paint, so black at 50% over white paint is middle
gray; in a Linear light document they build up in linear light. Brush blend
modes use the layer formulas in the same space, and erasing is the same in both.
See [rendering](rendering.md#brushes-and-healing).

Brushes that mix paint (Smudge, the blenders except Dither, the wet oil brushes
and Opaque Gouache) show a **Color mixing** choice in Tool Options,
from shared Rust on every host:

- **Oklab mixing**, the default of the other built-in mixing brushes, blends
  evenly as the eye sees color.
- **Paint mixing**, Opaque Gouache's default, mixes as pigments do: blue and
  yellow make green.
- **Linear light mixing** blends as light does.
- **Classic mixing** blends the document's encoded values, as Clip Studio Paint
  does.

Each preset keeps its own choice with its other edited settings. The choice does
not follow the document's blending, and it changes no pipeline; see
[rendering](rendering.md#native-sdr-working-color).

The Blend tool holds the blenders. Each moves or mixes paint already on the
layer and lays no color of its own. They come in three sets:

- **Blend**, for dry media and everyday softening: Smudge, Soft Blender, Blur,
  the Blending Stump, which pushes pigment into the paper's tooth and deepens
  the tone without dragging it, the Tissue, which spreads it softly over the
  peaks and lifts some away, the Grainy Blender, which puts the paper tooth
  back, the Textured Blender, which drags paint with a rough cloth, Hessle,
  which drags it through a canvas weave, Slaidburn, which drags it with separate
  bristles, the Watercolor Blender, which pushes it out in puffs with crisp,
  cloudy edges, like wet paint spreading, and the Hue Blender, which blends hue and saturation but keeps every
  pixel's lightness.
- **Paint mixing**, which moves paint as a brush or knife does: the Natural
  Blender, the Wet Blender, which carries what each part of the tip picked up
  and runs dry, the Color Mixer, which carries one color averaged over the tip,
  as Clip Studio Paint's Blend mode does, the Blending Knife, which scrapes
  paint along in unmixed streaks, and the Bristle Blender.
- **Effects**: Painterly, Comb (along the strands already painted), Scatter,
  Sharpen, Marbling, Crystal and Dither.

Dither chooses whole color-and-opacity samples from the paint present when the
stroke starts. Soft edges, Strength and Opacity change the density of replaced
pixels. Spread sets a sampling radius from the captured brush size; pressure
changes contact and strength without changing that radius during the stroke.
Each source gains influence only while the same brush contact covers both it
and the destination. Pickup follows the actual tip, including its soft edges,
pressure and rotation. A later smaller contact keeps earlier valid influence;
a larger contact adds newly reached paint in proportion to its own exposure.
Transparency participates alongside paint, so blending a solid stroke into
empty space produces painted and empty pixels. Antialiased shades already in
the drawing remain valid samples with their local area weight; Dither cannot
distinguish them from deliberately painted intermediate colors. Alpha lock
keeps each destination pixel's opacity and chooses existing source hues.

Cell size chooses whole squares from 1 to 50 document pixels per side. Its
slider is logarithmic and starts at 4 px. Larger cells
share one source-color choice. A source cell that crosses a color boundary
contributes its native colors through stable sampling, without averaging them.
The grid stays fixed while painting, zooming and crossing rendering pages.
Only contacts covering a cell's selected pixels add influence, so larger cells
leave an untouched rim and need a tip wide enough to cover them. Spread below
roughly half a cell produces no transfer. Selection boundaries clip squares;
alpha lock keeps each native destination pixel's opacity. Unchanged cells keep
their original detail.

Dither shows Spread above Cell size in Tool Settings and on the left side of
its bubble, with Cell size on the right. Spread is logarithmic over its
percentage range.

Scatter uses square cells from 1 to 50 document pixels per side, starting at
3 px, with Spread starting at 20%. Each stroke offsets its rows independently:
squares tile the canvas without gaps or overlaps, while their columns do not
form a continuous grid.
The row offsets, random pickup and replacement thresholds stay fixed for that
stroke. Crossing a rendering page or splitting contacts between frames keeps
the same result.

Each cell picks one native pixel from the paint present at stroke start. Spread
sets its random pickup radius from the captured brush size; Pull adds the
accumulated motion under the cell's contacts. Grit at full strength replaces
whole hues without averaging. Lower Grit mixes the picked hue with the original
paint. Strength, Opacity and soft contacts change the density of chosen cells.
Transparent pickup leaves paint alone; destination opacity can increase but
cannot decrease. Alpha lock preserves each destination pixel's opacity.
Selections clip squares and exclude pickup outside the selection. Whole-cell
contact admission matches Dither, including its untouched rim for large cells.
Scatter shows Spread, Cell size and Grit below Strength in Tool Settings and
on its bubble. Spread and Cell size use the same logarithmic curves as Dither.

Each set lists its blenders from the most to the least broadly useful, and
Smudge is the Blend tool's default. Sets are tool groups of the Blend tool.
Sculpting presets show their tool's icon in Tools, on toolbar buttons and as
the cursor; only the sets carry their own icons.

### Blenders and the paper

Blenders that imitate a tool touching paper (Smudge, Natural Blender, Soft
Blender, Bristle Blender, Blending Knife, Grainy Blender, Blending Stump, Tissue
and Chamois) blend only the paper their tip reaches. A light touch keeps the tooth;
pressure pushes pigment into it. Texture strength sets how much they feel the
paper: 0% makes them ignore it, and 200% keeps the tooth under a normal press.
Soft Blender starts at 0%. Each tip meets the paper in its own way, with
constants in the preset rather than in Tool Options;
the [decision record](../history/brushes/paper-aware-blenders.md) gives them.
The effect blenders and the wet blenders ignore the paper.

### Blender controls

Every Blend preset places its primary controls immediately below Strength and
uses the same ordered controls for its default bubble. Smoothing follows these
controls, then the secondary Blender section, then Tip and other sections.
Color pickup controls the pulling of paint along the stroke.

| Preset | Primary controls | Secondary Blender controls |
| --- | --- | --- |
| Smudge, Soft Blender, Natural Blender, Blending Stump, Tissue | Color pickup, Spread | Streaks, Texture strength |
| Blur | Spread | — |
| Grainy Blender | Spread, Texture strength | Color pickup, Streaks |
| Bristle Blender | Color pickup, Streaks, Spread | Texture strength |
| Blending Knife | Color pickup, Streaks | Texture strength |
| Textured Blender, Slaidburn | Color pickup | — |
| Watercolor Blender | Color pickup, Spacing | Spread |
| Hessle | Color pickup, Texture strength | — |
| Hue Blender | Blend lightness, Spread | Color pickup |
| Wet Blender, Split Pickup | Persistence, Average pickup | — |
| Color Mixer | Average pickup, Persistence | — |
| Painterly Blender | Detail | Color pickup |
| Comb | Edge keeping, Spread | — |
| Scatter | Spread, Cell size, Grit | Color pickup |
| Sharpen | Sharpness, Spread | — |
| Marbling | Swirl, Swirl size | Color pickup |
| Crystal | Cell size, Stretch, Spread | — |
| Dither | Spread, Cell size | — |

These three replace the released Wet Paint engine: their saved Color pickup and
Dilution are read but ignored, and a saved Paint load makes them lay color.
Smudge-based blenders hide Paint load and Dilution, which their algorithms do not use. Blur, Sharpen,
Crystal, Comb and Dither also hide Color pickup. Hidden settings retain their
saved values and customized bubble selections. Dither hides Color mixing because
its whole-color sampling does not use that choice.

Painting brushes retain their own profiles. Mixing Brush in Paint › Oil keeps
Paint load and Color pickup as primary controls; it lays its color under firm
pressure and only blends under a light touch. Mixing stamps keep the
remaining pickup controls in Mixing.

Watercolor paints a simulated wash with its own state and passes, and keeps a
saved Color mixing choice without showing or reading it. Not every brush uses
the same state or passes. The
[painterly paint-state reference](../reference/painterly-paint-state.md) explains
those distinctions in detail.

## Second brush and two colors

A stamp brush can carry a full second brush (`BrushSecond`) and, independently
on wet stamps, a tip second color (`TipSecondColor`). `DabGenerator` drives the
second brush through the same rule evaluator, dynamics, grain, overlap, taper
and multi-image picker along the same stroke path, keeping its dabs apart from
the main brush's dabs. Each hit (`Dab::second_tip`) records its path distance
in nominal diameters. The landing reveal and refusal replay track first-tip and
second-tip counts separately (`Refusal::drawn`, `Refusal::hits`).

The renderer accumulates the second brush's hits into a separate scalar field
`S`, applies its own per-stroke grain, Procreate wet edge, cutoff and opacity,
and joins `S` with the main mark once at stroke resolve by `SecondBrushJoin`,
scaled by strength `k`. On Procreate-ordered brushes the main mark's own wet edge
comes before the join. Twelve active joins are supported: `Normal`, `Multiply`
(Mask), `Darken`, `Lighten`, `LinearBurn`, `ColorBurn`, `ColorDodge`, `Overlay`,
`HardMix`, `Difference`, `Divide`, and `Wash` (LinearHeight). `Normal` can
paint outside the main mark and expands damage, undo, live edit and symmetry
bounds accordingly. Both dry and wet-mixing stamps can carry a second brush.

**Two colors** (`TipSecondColor`) applies only to wet stamps that paint color
and do not erase. It needs no path hits: its first image, read at the tip-local
position at the paint load's scale, mixes fresh paint toward the brush's second
color so one load carries two colors that turn with the tip.

By default (`SecondColorSource::ColorPanel`), brushes that use a second color
— a Two colors stamp tip or secondary color dynamics (`stamp_secondary_jitter`, `stroke_secondary_jitter`,
`BrushTarget::SecondaryColor`) — take their primary from the color panel's
foreground swatch (or the temporary paint when active) and their second color
from the background swatch, regardless of which swatch is selected. Single-color
brushes keep the selected swatch. Setting `secondary_color_source` to
`SecondColorSource::Brush` ("This brush" in the Color section) keeps the brush's
own stored `secondary_color_rgba_linear` for both uses without swatch changes
overwriting it.

Without an active second brush, resolve stays on its solo pipeline variant so
brushes without a second brush compile and run unchanged. Only active images
are prepared (`stamp::second_tip_assets`). `BrushSnapshot::second_brush_for`
and `BrushSnapshot::second_color_for` decide what a stroke paints: an eraser
keeps its second brush and drops Two colors; a mask stroke paints neither. A
press waits for a second image only when its stroke paints it. Two colors needs
an image: while none is set, it borrows the main tip's first image or the rough
blob (`tool_settings::borrow_second_tip_image`).

## Wet edge

`BrushRendering::wet_edge` pools paint along the outline of a stamp stroke and
leaves its middle alone. While it is above 0, the stroke keeps a second scalar
field, the edge depth: the largest value over its stamps of how far a pixel lies
inside the tip. A round tip measures the distance to its rim; an image tip reads
its 8 × 8 mip, so paper grain and holes in the tip count as inside. A mixing
brush that runs out of paint counts as further inside, so its edge fades with
the paint it has left (`ACCUM_EDGE_DEPTH` in `accum_scalar.wgsl`). When the
stroke resolves, shallow pixels gain coverage and a deeper color of the same hue
(`edge_ring` in `resolve.wgsl`). The largest value doesn't depend on the order
or number of frames, so painting, undo and Edit last stroke give the same edge.
`layer_render::stamp_wet_edge` decides which strokes have one: contact brushes,
and mixing brushes that lay no paint, have none.

Brushes imported from Procreate use Procreate's own wet and burnt edge curves
instead (`pool_ordered` and `ordered_burn`) and store no depth.

## Feedback and replay

The engine can draw temporary predicted contacts to reduce the apparent gap
between the pen and the stroke. Prediction uses replaceable preview state, leaving
committed paint, material state and undo history unchanged. Real input replaces
that preview. Predictions are not saved into the document. When the view is
zoomed out so far that a 4×4 or 2×2 block of document pixels covers at most one
surface pixel, dry preview paint is evaluated once per block; committed paint is
always evaluated per pixel.
Partial-opacity analytic prediction averages both current paint and immutable
stroke-start paint over the same display footprint, then writes its full RGBA
result. It cannot use the full-opacity pigment-contribution shortcut. Paper
texture predictions also evaluate per block, against the block's averaged
paper, so the predicted head's grain looks coarser until real input commits it.

Replay uses the stored real samples and brush snapshot. Any brush change should
therefore be tested both while drawing and after undo/redo or reopening a project.

## Retouching sources

A retouching stroke copies pixels instead of laying down a color. The engine
fixes what it copies at pen-down, in the stroke's
[`Retouch`](../../crates/layer-core/src/retouch.rs): the reference layers below
the editing layer with the editing layer over them, or the editing layer alone.
With no reference below, the editing layer alone is the source. A stroke that
would copy nothing from an empty layer, that would paint a mask, or whose layer
is scaled or rotated, is refused with a notice.

The renderer keeps the source apart from the pages the stroke paints
([`retouch_sources.rs`](../../crates/layer-render-wgpu/src/retouch_sources.rs)):

- **Stroke-start pages.** Before a stroke first writes a page of its layer, the
  page is copied GPU to GPU into a pooled page, or recorded as empty. Reading the
  source therefore never sees the stroke's own dabs, and the next stroke starts
  over and sees the last. A replay starts over from the restored pages.
- **Reference composite.** Pages of the composite of the reference layers,
  captured by their own scene and cached, 96 at most, least recently used out
  first. They stay valid until a member's pixels, placement or appearance change;
  painting the editing layer keeps them. A lone untransformed layer is copied
  rather than composed.
- **Sampling.** Each pixel reads the editing layer at its opacity over the
  reference composite, with bilinear taps; a whole-pixel shift reads one texel
  of each, so it copies exactly. [`retouch_sample.wgsl`](../../crates/layer-render-wgpu/src/retouch_sample.wgsl)
  holds this sampling for every pass that reads a source.

While a retouching tool is selected, 16 stroke-start pages and the source
pipelines are ready before pen-down, and reference pages around the focus points
are captured a few per still frame. While the pen is down the sources never
upload or wait for the GPU: a reference page that would need filter images, a
decode or a wait stays empty, and the stroke is reported as a miss. The engine
replays it once contact ends, and the replay stays one undo step. Completed-stroke replay restores only its target raster on
renderers that track raster damage; untouched composition pages remain valid.
Object layers among the references are read through their canonical pixels,
whatever the view's zoom. When a replay finds such a page still being evaluated,
the renderer keeps the pages it needs, captures them on later frames, and reports
the stroke again once they are cached. The engine keeps the latest completed
retouching stroke, its starting raster and source mapping until the next
contact, an accepted edit or history step, parking or teardown, so that report
can still repair it.

## Clone Stamp

The Clone Stamp (`BrushExecution::Clone`) lays the source down with the brush's
tip, opacity and flow. Each document's engine keeps its
[`CloneSource`](../../crates/layer-core/src/retouch.rs): the source point, the
Aligned flag, the flips and, once an aligned stroke has started, its offset.

- **Tip.** The retouching presets use the solid nib of the
  [contact brush engine](contact-brush-engine.md) with a linear edge: the
  footprint sweeps between contacts, so a stroke is one continuous stamp whose
  coverage falls linearly from its hard core to its rim, as an analytic stamp's
  does, without the scallops of stamps a spacing apart. Contacts follow the
  swept generator, a few per update, so lifting without moving keeps the
  stroke's width to its end.
- **Mapping.** A stroke copies document point `p` from `flip · p + offset`. It
  takes the offset at pen-down: the kept offset when Aligned has one, otherwise
  the source point minus the stroke's first point. Aligned keeps that offset for
  later strokes and moves the source point to where the stroke left off; Reset
  Offset and setting the source start again at the source point. The stroke
  records the mapping in the editing layer's pixels, and a corrected first point
  maps it again, so replays match a direct stroke.
- **Pass.** Clone runs the dry page kernels, with the pixels a page needs from
  the source read in the same pass: each page binds the 2x2 blocks of target and
  reference pages its dirty rectangle maps to, in the eight neighborhood slots
  around it, and its dry record carries the mapping. The deposit is the dry loop
  with the source's straight color, its coverage scaling each dab. With
  stroke-uniform accumulation over Normal paint, the dabs compose to exactly the
  source's coverage times the stroke's, so the loop only raises the stroke
  coverage and the source is read once, for pixels whose coverage rose. Other
  blend modes read the source first and lay it down dab by dab. Selection
  clipping and alpha lock apply as for any dry brush, and tiles, dab ranges and
  damage stay per page. A page whose source needs a capture or a decode is
  encoded after the pages before it, so reading it cannot evict what they read.
  While the pen is down, a lone reference layer's pages are read where the
  renderer holds them rather than copied into the reference cache.
- **Source disc.** The session draws the disc from cursor segments and sets a new
  document's source in the middle of the view when the tool is first selected.
  Set Source (held Alt, a bound side button, or its button for one contact) makes
  the next drawing contact set the source, including a finger when Draw with
  Finger is On. Cancelling that contact restores the source and leaves Set
  Source armed. The disc drags at once with every device, and a tap shows the
  [clone source bar](../ui/canvas-action-bar.md#contexts).

Only translation is supported: the source is not rotated or scaled.

## Healing Brush and Spot Healing Brush

Both heal after the pen lifts
([`heal.rs`](../../crates/layer-render-wgpu/src/heal.rs),
[`heal.wgsl`](../../crates/layer-render-wgpu/src/heal.wgsl)). A live stroke advances
through bounded GPU batches: source search/gather, seeding, pyramid levels,
relaxation, application and native raster validation/conversion. The next batch
waits for the previous one's completion without blocking the input owner.
Camera changes postpone batch admission and present the existing composition.
Tools remain selectable; dependent painting waits in input order, retaining each
contact's settings and camera. Presentation changes reach the canvas independently
of the artwork mailbox.

The raster revision stays pending until all batches finish. Capture and the one
undo step therefore include the healed pixels. Replays use the same kernels and
ordering. Abandoning the job resolves its pending revisions as
failures so history and save cannot wait forever.

An ordinary stroke releases its close data and stroke sources at the first frame
or preparation poll after its own raster revision is backed. Other GPU work never
delays that; sensor corrections never reopen a completed stroke.

- **Healing Brush** (`BrushExecution::Heal`) paints the Clone Stamp's copy while
  the pen is down, with the same source, disc and options. At pen-up each page
  the stroke painted becomes `S + h` over the page as the stroke found it: `S` is
  the copy, and `h` is a membrane that matches `D = B − S` where the stroke
  leaves the image uncovered, `B` being the source composite at the destination.
  The copy keeps its texture and takes on the color and brightness around the
  stroke. `D` and `h` are in the document's Blending, so a Perceptual document
  matches tone on encoded values, as Photoshop does. Where `D` is zero, `h` is
  zero and the result is exactly the clone.
- **Spot Healing Brush** (`BrushExecution::SpotHeal`) needs no source point.
  While the pen is down it lays a translucent grey tint. At pen-up it scores 16
  candidate sources, 8 directions at 1.25 and 2 times the stroke's extent, by the
  squared difference of `B` against the shifted `B` over the uncovered part of a
  window around the stroke, plus a cost for a candidate window that overlaps the
  stroke or leaves the image. `B` is gathered once per page; each candidate's
  shifted `B` is read straight from its pages while it is scored, 32 by 32
  pixels to a workgroup. Candidates are judged in order on the GPU, and one that
  is strictly better than the best so far is laid down over each page's window
  through dispatch-indirect records, so the first best wins, nothing is read
  back, and the pages a candidate reads are still cached when its source is
  laid down. The healing blend follows. Only proximity matching is available;
  Content-Aware and Create Texture are not.
- **Membrane.** `h` is solved over the stroke's pages, within a window on each
  page around the dabs plus a margin: pull-push down a pyramid whose finest
  level keeps one tile per page, each cell weighted by `1 − coverage`, then 32
  red-black relaxation sweeps at the finest level, eight at a time within 16 by
  16 blocks that alternate like a checkerboard. Levels and sweeps are fixed and
  nothing uses atomics, so replays match. Up to 4 megapixels of pages heal at
  full resolution; larger strokes heal at half or quarter resolution and the
  membrane is upsampled. In integer documents a healed pixel's color stays
  within its alpha. Healing composites over the layer as the stroke found it,
  so a transparent source, like the Clone Stamp's, never erases.

The healing pipelines compile with the retouching pipelines, before pen-down.
Spot Healing's chosen-source pipeline declares and binds an explicit empty
group between its parameters and candidate source on every backend.

## Performance and mobile devices

The main reason to put pixel work on the GPU is the cost of brushes that interact
with existing paint. Simple stamps can be efficient on a CPU. Smearing, blending,
liquify and painterly models require more sampling and state updates per contact,
and larger tips multiply that work. More detailed fluid and paint simulations
would increase the cost further; the Watercolor wash simulates only the tiles it
reaches.

The engine keeps sequential input and placement on the CPU, batches the resolved
contacts and leaves layer pixels and paint state in GPU resources. The renderer
runs pixel work in parallel while retaining the ordering that each brush requires.
Sparse pages and changed-region bounds limit the affected area. Specialized paths
avoid allocating or updating material state that a brush does not use.

Smudge and wet brushes evaluate one page job per page their contact batch
touches, each writing its whole page. Consecutive batches
share one compute pass, so a large brush or a long frame adds no page copies or
passes per page or batch; only preparing decoded source tiles, a page's
starting paint, a pen-up edge or healing ends it. Dry, clone and healing
batches keep one pass each: sharing a pass across them added about 0.8 ms of
GPU time per update on the MovinkPad 11. A frame's commands and bindings stay allocated until the GPU finishes it.
Wet material, smudge and Liquify contacts have a per-frame allowance of 512
page jobs. Dither charges its larger batches as equivalent six-contact groups.
The engine queues the remaining input for a later frame. Watercolor has its
own schedule. Its paper clock advances at most two simulation steps per
frame. Accepted contacts can inject paint even on frames without a step.
Save and history use the pixels captured from that wash. See
[layer-wide watercolor](../reference/painterly-paint-state.md#layer-wide-watercolor).

When a taper repair or renderer rebuild replays material page jobs, the
engine captures the layer after the final window.

Liquify composes eight-dab chunks into retained displacement and footprint maps,
then reconstructs changed color from the original source. At Fit zoom, a cached
display-resolution preview shows unresolved map changes while full-resolution
color waits for pen-up. Crystals keeps native-resolution integer sampling.
Map jobs share a compute pass, as do color jobs and original mip reductions.
The [Liquify guide](liquify.md) describes session
ownership, source bounds, sampling and the portable Mali path.

These choices target both performance and energy use. On mobile hardware, memory
traffic and CPU/driver overhead contribute to power consumption alongside GPU
computation. Reducing those costs can improve efficiency even when frame rate is
unchanged, as explained in [Arm's GPU energy-efficiency guide](https://developer.arm.com/community/arm-community-blogs/b/mobile-graphics-and-gaming-blog/posts/energy-efficiency-in-gpu-applications-part-1).

This is the rationale for the design, rather than a measured advantage over other
painting apps. Compare equivalent brushes and image quality on the same hardware,
and measure sustained frame time and energy per stroke. The existing
[GPU workloads](../development/gpu-raster-benchmarks.md) measure our renderer's
cost; they do not establish a CPU comparison or battery-life improvement.

## Changing a brush

Start with the preset and shared settings when changing a brush's behavior. Change
CPU dynamics for placement or sensor rules, and the renderer for pixel interactions.
Avoid implementing a separate brush rule in a platform adapter.

The [raster reference](../brush-renderer.md) documents dab fields and
correctness rules. [GPU brush stages](../reference/gpu-brush-engine.md) explains
destination interactions. The [developer testing guide](../development/testing.md)
links to replay tests, benchmark workloads and preview generation.
