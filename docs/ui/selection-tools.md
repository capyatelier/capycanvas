# Selection tools

[Workspace and UI](README.md)

Every client provides Rectangle Select, Ellipse Select, Polygonal Lasso, and Select by Color.
Photo places these alongside Lasso and Auto select in its Tools toolbar. Sketch
uses a Select title-bar command and a two-panel Tools → Tool drawer.
The Select command remembers the last chosen selection tool
in the workspace.
Every client also provides [Tonal range](tonal-selection.md) for HDR-aware luminance masks.

Preview-less tool rows match brush categories: at least 44 px on desktop and
Web, and 48 dp on Android. The Select command list uses compact 32 px rows
so it does not make the adjacent Tool settings panel taller
([Tonal range](tonal-selection.md)).
Select, Brush, and Sculpt opener icons follow their category's remembered tool,
including while another category is active. Rust publishes the icon from shared
workspace memory; hosts update their retained header and toolbar images.
Selection modes use one connected group of icon toggles, with names and explanations
in accessible labels and tooltips instead of permanent text. The overlapping
rectangle symbols follow the familiar New/Add/Subtract/Intersect order.
Select by Color uses the wand motif with RGB sparkles.

Selection gestures, settings, completion/cancellation, document coordinates,
and one-edit history are in `crates/layer-ui/src/selection_tools.rs`. All six
selection tools share New/Add/Subtract/Intersect modes, anti-aliasing, and a
feather radius in image pixels. Rectangle and ellipse also support fixed
ratio/size and center origin. Polygonal Lasso supports 45° edge constraints
through its Tool option or Shift. Polygon vertices remain
transient until closed and are discarded on Escape, focus loss, tool changes,
or pointer cancellation. Existing selections remain intact until completion.
Geometry is independent of zoom; ellipses retain image-space edge precision.

Hold Shift before starting a selection to Add, Alt to Subtract, or Shift+Alt to
Intersect. Ctrl/Cmd temporarily chooses New. The operation is latched for the
whole gesture (including a polygon); releasing keys does not change a pending
result or the remembered tool mode. Shift/Alt pressed after the initial contact
constrain shape geometry instead. Paint selection keeps its two-mode behavior:
Alt swaps Add/Subtract and Shift chooses Add. All modes have visible controls.

Select by Color shares region classification, tolerance, visible/editing/reference
sampling, stale-result validation, Edges and anti-aliasing with Auto select.
`RegionRequest::contiguous` controls whether the GPU keeps only the seed's
component or all matching pixels. It never downloads image pixels for CPU
classification. Gap closing applies only to contiguous regions. Disabling
anti-aliasing produces hard edges before any requested feathering.

Selection combination and feathering run once on the GPU at gesture completion,
using the existing asynchronous region queue and stale-result checks, in the
same bounded chunks as Refine. Undo and Redo wait for a completed contact to
publish its edit, so an unfinished GPU result cannot make Undo remove the
previous selection. Unfeathered
modes skip the floating-point image intermediate. Refined masks retain 8-bit
coverage; legacy four-sample masks remain readable. Painting, fills, layer masks,
and affine transforms consume the same cached mask. Pooled coverage uses alpha
to preserve its precision through color-managed rendering. No selection
classification or feathering runs per brush dab.

The defaults apply to every client. Shared migration recognizes only untouched
included layouts and preserves working settings; customized history is retained.
The new icons use the existing SVG bank, and native tool/header/toolbar buttons
retain the application drag and reorder convention.

Fill offers Connected for the tapped area and Everywhere for every matching
colour in the source. Fill and Enclose and Fill share Smooth edges; Auto select
uses its existing Anti-aliasing switch alone. Fill is available in pen-button
and finger-tap bindings; four-finger tap remains unbound by default.
Fill, Lasso fill, Enclose and Fill, Fill Selection and Gradient share Texture
strength, from 0–200%, starting at 100%. They use the nearest Paper at or below
the target when the fill starts; 0%, No paper or Texture None gives a flat fill.

On paint layers, pen and mouse presses preview Fill as soon as its mask is ready.
A short radial reveal follows the press; reduced motion skips it. Moving immediately fills
every crossed region in one undo step. Holding still opens a panel slider for
Close gaps on line-bounded regions, or Tolerance on colour-bounded regions.
Close gaps swaps five exact masks from the press request: Off, 16, 32, 48 and
64 px. Tolerance keeps the latest request while preserving the last preview.
Release commits once and remembers the value; cancellation restores the option.
Finger presses compute speculatively and commit only on lift within the native
slop. A second contact cancels; touch-and-hold remains colour picking.

On vector layers with vector line sources, presses show a half-opacity face
preview without a reveal. The same hold slider and drag-through gesture apply.
Taps on an existing fill, inside a plain closed outline, or with raster lines
apply on lift.

Dashed seals remain visible after Fill. Pressing a seal within 6 logical pixels
removes it and refills in the same undo step. Presses outside that radius fill
normally, with their own undo step.

## Enclose and Fill

The Fill group lists **Fill**, **Lasso fill** and **Enclose and Fill** as siblings
and remembers its last tool. F cycles the three tools. Draw a loose loop around
closed transparent regions in
line art, then release
it to paint those regions in the active paint layer. Lasso Fill continues to
paint the loop's entire interior. Enclose and Fill paints all eligible regions
in one undo step; an empty result makes no edit. Escape, focus loss, a tool
change or pointer cancellation discards the unfinished loop.

Lines from selects Reference layers, All visible layers or This layer (when a
group is active, This layer samples the group's layers). Fill,
Enclose and Fill and Auto select default to references when any layer is marked,
otherwise to all visible layers; each tool remembers an explicit source choice.
The reference checklist includes paint, vector, text and group layers. Checking
an item saves its reference mark in one undo step. With nothing marked, the tool
offers the nearest visible paint, vector or text layer above the active layer,
or the nearest below when none is above.

Each visible reference leaf is sampled separately at full strength, keeping its
mask and ancestor group masks, clipping and position. Hidden layers and hidden groups, Paper and filters
are excluded. Tolerance compares each reference with its own colour at the tap;
a mismatch on any reference stops the region. With Reference layers, Stop at
colours on this layer is on by default and adds the destination to that comparison.
Enclose and Fill compares each source with transparency instead of a tap colour;
All visible layers leaves out Paper for Enclose and Fill and Flat all areas.

Close gaps offers Auto and Off. Auto seals compatible line ends at 16 px,
then tries 32 and 48 px while the tapped region still reaches the canvas edge.
Off skips seals. Paper grain holes are healed in either mode. A tap on a line
chooses its nearest side.

Edges offers To line middle (default), Exact and Grow or shrink. To line middle
carries coverage under the stroke to its centre; Exact keeps the discovered
boundary. Grow or shrink exposes an offset in image pixels directly below the
Edges radio bar. Smooth edges is a
separate switch. Enclose and Fill keeps whole regions inside its loop; the active
selection clips the final coverage without creating new closed regions. Discovery
does not change source pixels.

`RegionRequest::enclosure` uses the existing GPU classification and connected
component pipeline. Classification covers the source before the enclosure is
applied; an extra pass marks exterior components. The shared asynchronous region
queue owns source snapshots, cancellation, stale-result rejection and publication.
Region polling drains completed raster decodes before retrying classification,
so a cold backed paint source progresses without another frame or a prior readback.
No canvas pixels are read back to classify regions. A scene source, such as the
paths of Fill outside the paths, is captured up to 4 pages per chunk into
separate tiles that one dispatch classifies, and a single page of vector paths draws
straight into its tile, so classification records about one pass per page
(`filling_outside_paths_classifies_captured_pages_in_batches`). Component labeling ([`flood.rs`](../../crates/layer-render-wgpu/src/flood.rs))
uses windows of 512 × 512 pixels.
Labels and exterior flags join across window borders before coverage is packed.

Reference classification, paper-grain healing, line bits, distances and bounded
end/seal lists are cached. Reuse validates source revisions and sampled colours,
Tolerance and paper. Choosing a region tool or changing its references prepares
this work page by page in the background; a tap completes needed work when that
preparation is unfinished. A tap's work is submitted in chunks of about 20 ms of
GPU time on the slowest supported tablet: classification takes 4 pages, line
building and floods take steps priced at their measured cost per invocation on
that tablet, and each seal search runs in rounds of at most 4,096 steps per line
end that resume where they stopped. A submission carries one chunk, or more while
this GPU finishes submissions within 8 ms; at most two submissions are in flight,
and the next is submitted when one completes. Stop at colours on this layer, seed snapping, seals,
labeling and Edges run for the current request. Decoded tiles are released between
reference batches. Full-canvas packed planes and coverage, window scratch and
bounded seal storage must fit the device's buffer and texture limits; a request
that does not fit is refused before allocation (`CanvasRenderer::region_fits`).

## Verification

- M5 gestures: shared `fill_` tests and Web `--enclose-fill` cover press, both sliders, drag-through and undo.
- Enclosure tests: shared `enclose_fill_checks` covers source defaults, geometry,
  selection clipping, cancellation and history. GPU `layer_tests::enclose_fill`
  compares complete masks with independent geometry oracles, including partial
  enclosures, canvas edges, alpha thresholds, Close gaps and Edges. With a
  cold backed paint source, the request must finish by polling alone. On a
  device with 4 MiB storage bindings it checks seed, enclosed and global regions
  labeled across windows, and that a region too large for the device is refused
  while the renderer keeps working.
- Shared UI tests cover geometry, transforms, fixed size/ratio, modifier keys,
  empty gestures, polygon editing, cancel/focus loss, undo/redo, workspace memory,
  stale color results, sources, and platform gating.
- Workspace tests cover conservative Sketch/Photo upgrades and saved settings.
- GPU tests compare disconnected color islands, Boolean selection modes,
  anti-aliasing, and Gaussian feathering against independent pixel oracles,
  including transformed masks and brush/fill coverage.

Run `cargo test --locked -p layer-core -p layer-ui --lib` for shared behavior.
Hardware checks live in `layer_tests::selection_options`,
`layer_tests::selection_painting` and the existing selection and region tests.
Keep machine-specific logs and screenshots in ignored `artifacts/`, not Git.

## Snap to edges

With Snap on, a Paint selection stroke selects the thing it was painted over, or
takes it off. A small neural network on the device decides which pixels belong to
it. It only selects: it never makes or changes pixels, and nothing leaves the
device. [`tools/selection-model`](../../tools/selection-model/README.md) holds the
network's weights, the scripts that train it and its scores.

- `region_tools.rs` asks for `assets/models/selection.bin` when Snap is in hand
  (`HostRequestKind::LoadSelectionModel`); hosts read it as a
  [packaged file](../development/linux.md) off the UI thread.
- `painted_looks.rs` shows the network the whole page first, at 640 px network input,
  then squares half as wide around the stroke, down to 160 pixels, at 384 px. It
  keeps the best rated answer that changes something and doesn't run out of its
  square, moves a square after a better answer that does, and stops at one that is
  sure. While the pen is down the shown outline stays still until it moves by
  three cells. After the lift it looks once more from up close, at up to 768 px,
  unless another stroke or waiting command, tool change or save skips it. `tools/selection-model/selecting.py` is the reference
  for these rules.
- When Snap is on and the canvas rests, `sync_look_retention` has the whole page
  read ahead, so the first stroke doesn't wait for it.
- `object_network/reading.rs` and `answer.rs` answer `LookRequest` queries in
  WGSL in small steps during the stroke, keeping up to eight readings for the
  current source so moves and corrections reuse them.
- `selection_paint.rs` paints Snap strokes through the same `SelectionPainter`
  path as plain strokes (`SelectionPaint.area`), showing the smooth live outline
  while painting and running `EdgeSolve` (`object_network/snap.rs`) inside the
  square on lift before committing one undo step. The loading notice appears
  only while weights or shaders load.
- Add, Subtract, the pen's eraser, Alt and queued strokes behave as in plain
  Paint selection. Pressing Escape during a stroke cancels it; while any Snap
  stroke is pending, Escape also withdraws the newest lifted stroke (a lone
  lifted plain stroke cannot be withdrawn). Quick Mask and Selection Layers
  paint without Snap. OpenGL devices have no Snap; the switch is dimmed and says
  so.

`object_network/tests.rs`, `snap_tests.rs` and `painted_looks_tests.rs` check
the network, edge step and decision rules against reference fixtures.

## Paintable coverage and saved masks

`selection_stroke.rs` shares the ordinary dab generator; Paint selection indexes
real centerline crossings, while grayscale mask editing uses the configured dry
brush. `painted_selections.rs` serializes completed contacts and GPU captures.
A submitted chunk stays immutable until acknowledged, including when final end
taper replaces the provisional footprint. Mode/target changes wait behind
completed contacts; unfinished contacts cancel. Retained real input and queued
contacts are bounded. Native estimated corrections/predictions do not modify
these masks; committed real samples determine coverage.

`selection_masks.rs` owns Quick Mask lifecycle, independent painting colors,
explicit saved-mask actions, reselect, and display settings. A temporary Layers
row uses the ordinary row/thumbnail projection with the reserved UI ID 0; that
ID never enters the document tree. Its preview revision tracks coverage, not
unrelated UI refreshes. Saved coverage uses independent
Selection Layers, shared history and project persistence. Loading copies coverage;
editing and replacing a stored layer are explicit operations. Returning to a
parked document and adopting a project reset temporary editing state. Filters
and destructive artwork actions are blocked during mask editing.

The GPU material and mask paths share `brush_footprint.wgsl`, contact geometry,
tip/grain textures and accumulation semantics. Mask gradients and fills
write scalar coverage; connected fills classify artwork. Raw-alpha and stored
layer-mask loading share the region/refinement pipeline and preserve soft values.
Saved previews composite each visible layer’s color/opacity into a cached packed
RGBA integer texture, keeping the
presenter within the portable four-storage-buffer limit. Their grayscale 32px
thumbnails and tint are excluded from artwork sampling/export.

Quick Mask and Selection Layers share normal layer rows, coverage thumbnails,
a paintbrush target indicator, and a thumbnail-sized Load icon immediately to
the thumbnail’s right. Double-click/tap a renamable layer’s name to edit it.
The shared Layers toolbar stays stationary, disabling unsupported controls,
so selecting a mask does not move its name between double-clicks/taps.
Quick Mask has no separate editing strip or popup. Its temporary row remains
outside groups and cannot be renamed/reordered; exiting removes it.

`selection_properties.rs` publishes three controls for both mask kinds: Mode,
Overlay color, and Overlay opacity. Paint selection (default) paints selected
coverage with color, removes it with transparency/erasers, and overlays selected
areas. Grayscale mask uses black to protect, white to select, gray for partial
coverage, and transparency/erasers to select; its overlay shows protected areas.
Both blend with ordinary paint opacity. Overlay polarity derives from the mode,
with the mode stored in application settings and shared by all masks. Old layer
`painting` and `protected` fields are ignored. Colors remain unrestricted;
grayscale coverage is computed from display-encoded sRGB luminance while painting. The color
bucket copies the displayed mask painting color, independent of artwork colors.

Entry without a selection provides an empty working mask; leaving it untouched
preserves no selection and creates no history. Saved layers persist their
properties with ordinary single-step history. Saving exits Quick Mask, copies
its coverage/properties, and activates the saved layer. Activating a saved layer
shows it; leaving for another target automatically hides it without adding an
undo step or discarding redo.

Swept mask brushes flush every real input endpoint, rather than waiting for the
ordinary brush's distance simplifier. Masks have no disposable artwork tail
preview. Completed end-taper replay uses the same endpoint sampling so live and
finished geometry agree. Stamp-brush spacing is unchanged.

Select exposes Grow, Shrink, Feather, Border and Smooth directly; Quick Mask
and Selection Layer menus keep them under Modify. The saved-selection menus stay
disabled without saved layers, with no empty submenu to open. All five open one
Refine dialog (`crates/layer-ui/src/selection_refine.rs`) whose value previews
live. Each value runs one `RegionSource::Modify` job that chains the operation's
steps on the GPU. While the value changes, the job is a preview: the renderer
computes it only around the selection (its bounds plus every step's reach) and,
when the exact result would not fit a small per-frame budget, on coarser cells,
never wider than half of a step's radius or than one display pixel at the
current zoom. The canvas draws the preview bilinearly through the result's
placement, with an outline repainted only where the old or new selection
reaches; the document, history, canvas bar, thumbnails and published state do
not change. Values that change while a preview runs wait for it to show; then
only the latest value runs. Once a value has rested for 200 ms, or on Apply, an
exact job replaces the preview: the first exact result becomes one undo step,
later ones amend it (`Editor::refine_selection`) and Cancel withdraws it
(`Editor::withdraw_selection`). A new value stops a running exact job, and Apply
waits for the exact result of the last value, so a coarse preview is never
committed. Exact jobs advance in chunks of bounded GPU work, one submission per
frame, so a refinement of any size never holds the GPU queue for a whole frame;
outside the selection's reach they only clear coverage, and their results equal
the step-by-step refinements pixel for pixel. A dragged value publishes nothing:
hosts show their own control's value until the exact result publishes it with
the selection. While only a preview runs, commands stay available, so their
states hold still during a drag; another edit simply ends the draft.
Hosts publish `title`, the value's `label` and its `numeric` range from the
`kind`, and rebuild the field when the kind changes. The dialog never dims the
canvas: it shows a non-modal panel at the bottom of the work area that never
takes window focus.
Grow and Shrink are circular maximum/minimum over 1–128 image pixels; Feather is
a Gaussian of 0.1–100 pixels; Border subtracts the shrunk selection from the
grown one; Smooth grows r, shrinks 2r and grows r again (at most 64 pixels), with
its shrink treating pixels beyond the canvas as selected. Soft coverage is
preserved and, for Grow, Shrink and Border, values beyond the canvas are zero.
Packed horizontal range extrema reduce circular refinement to O(radius) per
pixel, including soft masks; a job keeps only the rows its next chunk reads. Pipelines compile only when their operation needs
them. The draft captures its target and revision; another edit closes it with a
notice, and locked destinations are refused. Transform Selection Outline moves
only the selection's placement (see the [canvas action bar](canvas-action-bar.md#transform-outline)).

Layer menus group creation, organization, settings, and selection operations.
Overlay settings live in Properties. Loading is also available through menus
and Ctrl-thumbnail (Shift add, Alt subtract, Shift+Alt intersect). Web preflights
mask thumbnail pipelines asynchronously; an idle Layers drawer wakes compilation
and retries pending previews without blocking canvas input. Mask painting colors use bounded SDR values in HDR documents.

Additional reproducible checks:

- `cargo test --locked -p layer-ui painted_selection_checks` covers ordered
  captures, final replay/backpressure, independent colors, saved masks, locks,
  adoption, and artwork restrictions.
- `cargo test --locked -p layer-render-wgpu selection_paint -- --test-threads=1`
  covers scalar blending, coherent brush sweeps, gradients, source coverage,
  previews, thumbnails and export isolation (requires a GPU).
- Web `--selection-tools` also exercises Paint selection Add/Subtract controls,
  Quick Mask rows/properties, independent colors, compact Load icons, mouse/touch inline rename,
  Grow, Shrink and Smooth in the Refine panel (its label and rebuilt field), saved-mask edit/load and reselect. It also checks G-Pen
  coverage during sub-spacing moves, the color bucket, Quick Mask save/activation,
  and automatic hiding.
  Its light/dark screenshot assertions inspect the painted canvas area. Tested
  on Huion Kamvas Pad 12 / Chrome 143 / ARM Valhall with CDP mouse/touch/pen
  input. Injected input verifies the device rendering and host paths, not the
  physical pen sensor. Keep the tablet awake before starting the harness; it
  holds a screen wake lock during this suite and preserves recovery prompts
  using Keep for Later.
- `cargo test --locked -p layer-render-wgpu selection_resize_latency --lib --
  --ignored --nocapture --test-threads=1` measures a 2048² soft mask with no
  binary early-outs. On the workstation above, GPU completion plus capture took
  80 ms on first use and 28–30 ms for 32/128-pixel Grow/Shrink. These measure a
  completed operation, not brush latency; tablet timings depend on its GPU.

Layers and Color drawers close on an outside contact like other tool drawers;
a canvas contact that dismisses them does not paint.
Photo's secondary panel strip opens individual panels by default. Default
upgrades preserve customized workspace layouts.

The color wheel mirrors the background circle with a transparency circle of the
same size, at the same distance from the wheel on the opposite diagonal. The
Black and White commands replace the selected foreground/background paint; from
transparency they select an independent paint, preserving both remembered
colors. Wheel edits continue on that independent paint until a remembered slot
is selected. The extra paint and its SDR/HDR picker coordinates survive
workspace saves.

Regression checks for these controls cover the shared model. Color-panel
fixtures retain recoverable drawings and use isolated workspaces. Compact
clients fit the full footer, with the HDR readout in its own row below the
swatches.

Every host paints the wheel swatches as a panel-colored disc with the paint inset
1px (3px for the primary color) and a 25% text-colored outline.
