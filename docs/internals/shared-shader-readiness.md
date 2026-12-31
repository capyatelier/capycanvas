# Shared shader readiness

[Editor internals](README.md)

Every host uses the same demand-driven dependency tracking and input admission
policy in `layer-render-wgpu`.

Compiler failures retain the first reported cause, including a native worker's
panic payload. Dry-material labels identify the target, shader entry, operation
and contact flags, so a driver rejection can be traced to its actual recipe.
Recipes for one dry target share its two coverage-layout pipeline layouts.
Material paint and compute recipes capture full or partial stroke opacity.
Partial opacity values remain uniforms and share one prepared recipe. Gathering,
direct drawing and visibility masks retain their own keys.
Once startup is complete, a quiet poll with no Paper or other preparation to
service checks for a late compiler error and returns, so hosts keep observing
failures on pipelines requested by a later transform frame.

## Order

Every host declares startup dependencies in one batch and generation advance:
full presenter glass (base plus quarters for glass themes; base Required with
quarters warmed at Ordered for opaque or high-contrast themes), then the drawing display set (scene,
display effects, paper lighting and the current lit/unlit viewport pipeline),
then live transform and retouch, then the selected brush's stroke kernels,
helpers, masks and brush papers in a generation-scoped startup-brush class
behind Required, and finally native writeback at Validation. A later Required
demand (HDR or presenter replacement, open transform, paper lighting or document
switch) preempts queued brush work, and a brush switch drops unstarted demands
from the older generation. The physical eraser's own kernels compile at Visible priority and deferred
watercolor kernels at Ordered priority. What a saved picture needs is prepared at
Ordered priority too, after the brush and before optional tools; its effects at
Anticipated priority. The launch cover waits for the drawing
and glass, not the brush. Native document dependencies include the display
hierarchy's reduction kernels. Transform, warp, region tools and other brushes
prepare on first use. Unused filter programs retain recipes. Shared pipeline
recipes deduplicate work and prepared handles survive tool changes; a first
selection can wait for compilation, while later selections reuse those handles.
Startup cannot fail because of shaders needed only by an unused brush.
Each material operation compiles its own modules, specialized for brushes
without contact; other contacts share a module that reads each dab's flags.
Dry kernels for other blend modes specialize for the brush blend mode. Smudge has one per contact and blender kind.
Non-dry operations exclude dry relief. Deposit and coverage retain their
captured contact capabilities.
Material recipes use the captured contact flags, accumulation and blend mode, with
separate entries for destination targets and gathering.
Smudge brushes prepare their committed page and prediction kernels. Watercolor prepares its required wash simulation, brush exchange and layer writes
longest-first with its simulation and coarse modules interleaved, and schedules
ribbon kernels at Ordered priority right behind them. A selected stroke also needs its selection
clip. A stroke over saved wetness prepares the kernel that bakes those older
pages into the layer. Predicted Watercolor contacts draw no paint.
Liquify prepares the selected mode's map kernel, its shared original-image
reconstruction kernel and original mip reductions. Map recipes distinguish
analytic untextured tips without a selection from the general coverage path.
The same prepared kernels handle persistent and predicted tiles.
Readiness requests only the entries used by the selected pass plan, including
its compute and display-preview eligibility; custom contacts use the same recipe
cache as presets. Changing stroke opacity across full opacity refreshes preview
dependencies; edits within reduced opacity reuse the prepared recipes.
Direct drawing and dry visibility masks specialize their advanced fragment
entries with the same captured contact flags. Vertex bounds remain dynamic.
Native paint requires tile decoding before document readiness, including drawings
without imported images: restoration and Undo consume that same decoder.

A dry brush prepares only the kernels its next stroke can select. Each batch
chooses fine-tip filtering when a dab semi-axis is under 8 px and a single-pigment
kernel when all its dabs share one color. `dry_material::Reach` bounds the tip size
and color variation from the brush's size range, poses, mappings and jitter; the
document's selection and alpha lock rule out single-pigment batches. Changing
size, opacity, selection or alpha lock prepares again before the next contact,
never during one, and debug builds assert that once a brush is ready, every
kernel its strokes select was prepared. Kernels without fine-tip filtering omit
its shader code. Once the brush is ready and speculative work is admitted, every
host prepares the other tip size, visible toolbar brushes, Transform, selection
paint, fill draws, region kernels and the plain vector pipelines in that
Background order. With a vector layer in the drawing, the rich vector pipeline
comes last. Document readiness needs only the plain ones: gradients, groups and
images in a vector layer request the rich pipeline with their first job, and the
cover or earlier picture stays until it is ready. Context and startup
key changes replace queued warming; renderer replacement resends the context.
Warming does not hold startup completion. Context-warming errors surface when
the same recipe is required by a tool. A brush with another blend
mode prepares the commit and prediction kernels of its contact variants and
blend, with no single-pigment variants. Web's
`--tip-resize-readiness` checks that a Pencil resized from 4 to 300 px after an
idle pause needs no compilation.

Choosing a fill, selection-paint, Gradient or Figure tool declares its next-use
family at Anticipated. A selection anticipates Transform and fill draws;
selection tools also anticipate brush and eraser kernels for the result.
`preparation_context_follows_tool_and_selection` checks these facts on every platform.

One evaluator per variant serves every destination, so a brush compiles one
heavy kernel per variant. Where read-write storage exists, the evaluator reads
each texel's starting paint from its own output and stores only texels whose
bits changed, marking their cells when the reduced display tracks the page.
Commits update their page in place and display contributions start from zero;
any other prediction first stores its starting paint in its output, by copying
the page or, on the reduced display, by averaging it in a small shared pass that
also averages stroke coverage and stroke-start paint. Without read-write storage
the evaluator samples the starting paint and commits write the other half of a
ping-pong pair. Sampling a page inside the evaluator, even on a branch commits
never take, costs Adreno and Mali tablets up to a third of their painting rate.

The native compiler workers and browser task runner share the registry and
admission policy in `compile/`. Renderer scopes cancel their queued demand when dropped.
Only real dependency requests hold readiness and wake their owner on completion;
warming keeps its scheduling class without requesting another frame.
Every host runs at most three eighths of its processor threads, rounded up and
clamped to one through six, required jobs at once. Browsers report the threads as
`navigator.hardwareConcurrency`. Native hosts add one thread for an optional
pipeline compile. Only independent required recipes, pipelines and
built-in brush tips, compile concurrently
(`brush_tips_are_generated_while_an_unrelated_pipeline_is_still_compiling`).
Other generic recipes,
effect preparation, validation and optional work run alone; ordered jobs retain
queue order. Optional work waits for required jobs to finish, but required work
never waits for an in-flight optional pipeline compile: native hosts start it on
another thread, and browsers start its batch while the optional promise resolves.
Required canvas/brush dependencies and explicit package validation retain
priority and progress while input arrives. Visible optional previews wait for
200 ms without input; Anticipated and Background wait one second and also require
no continuous canvas work. Host reports, such as layout
measurements and system theme changes, are not input; a panel that remeasures
while it updates must not postpone optional preparation. Required compilation renews the
quiet interval on completion. Strokes, held gestures, queued input, pending
edits and settings keep optional work parked. Native workers sleep on their
existing condition variable; browsers use a host timer. An in-flight driver call
cannot be interrupted; admission happens between jobs.

Selected-pixel standby uses the same optional admission. It requests source
decoding, selection and reduction pipelines, and the transform and display
resample pipelines the Move drag draws with, before capturing pixels; a frame
skips standby until those handles are ready. Selecting pixels on a reduced view
does not compile pipelines on the render owner or block the current canvas.

The browser starts one optional pipeline at a time and one required pipeline
after each presented frame, up to that limit: with four of the largest brush
shaders at once, Chrome's graphics process crashed on a Mali-G52 tablet close to
the number of memory mappings a process may hold. While no frame waits to be
presented, one required pipeline runs at a time, and up to two once a second has passed
since the last presented frame and 200 ms since the last input: WebKit holds back
a frame until every pipeline in flight is ready. Requested brush masks publish when
their generation jobs finish. Brush readiness includes their upload. Startup
completion describes current dependencies and host catalog admission, not the entire
tool catalog.
Retouch shader handles survive tool changes; unused source pixels and healing
buffers are still released.

Clone requires gathering and copying source pixels. Healing also prepares its
membrane kernels; Spot Healing additionally prepares candidate scoring, judging
and selection. Shared retouch preparation carries the selected execution so a
tool change updates readiness even when its source and focus points stay fixed.
Dry documents omit watercolor composition until a wet backing or selected
watercolor brush requires it. Native publication omits gray color variants until
the document contains a gray paint source. Presentation prepares backdrop blur
only when backdrop regions are configured.
Surface creation declares the bound viewport variant, surround, cursor and
held-canvas recipes. Once startup has prepared the drawing, which applies its
paper lighting, the presenter requires the viewport entry it will show, the lit
one for lit paper, before the first canvas frame. A frame requires the pair's
stand-in entry only while the presented page has a stand-in; otherwise that
entry compiles at Visible priority once input pauses. Prediction and encoding share the display-source selector,
including retained display backups. The first ready canvas frame declares the
other viewport variants at Validation priority, which runs without idle admission
behind required work. A later source change promotes only its bound variant.
Shared native composition declares configured chrome before presentation. A visible
in-surface Navigator does not join that gate: its overview, like layer thumbnails,
compiles at Visible priority once input pauses, so it never delays the first
stroke. A standalone Navigator surface still waits for its own recipe. Hidden
overview and picker recipes remain optional.
Optional drawing skips cold recipes and repaints when they become ready.
A raster backing that is still being produced, such as a finished stroke or a
cleared selection, adds no watercolor preparation of its own: resident wet pages,
watercolor batches and published wet backings require it, and the drawing keeps
any watercolor preparation it already has.

After launch, application controls such as Settings remain usable while required shaders and
raster work prepare. Shared command classification keeps these controls outside
the ordered drawing-edit queue; file commands still wait for preceding edits.

`UiSession::launch_state` keeps the window's cover until workspace input, a
published drawing, its canvas/brush dependencies and chrome are ready. Its frame
ticket identifies the current document, renderer and layout. Hosts acknowledge
that ready frame through `launch_presented` using their surface-owned completion;
an earlier or invalidated frame cannot reveal the workspace. Errors and required
dialogs bypass the cover without completing launch. The workspace controller
reports its errors, prompts and recovery action to the session; hosts report only
their own modal surfaces through launch readiness. Notices raised under the cover
wait for its reveal. A finished window never restarts its launch cover for a
drawing switch or renderer recovery. The reveal releases input and fades the
cover over `BootstrapView.launch_reveal_ms` while `LaunchView.revealing` holds.
A canvas contact clears `revealing`, and hosts then remove the cover at once.

The cover shows the painter's chosen Zen capy and, below it, a thin bar drawn
like a slider trough. `BootstrapView.launch_mark` names the capy and its ink
placement; hosts draw no capy until it is known. The bar fills with
`LaunchView.progress`: the share of the startup shaders required before painting
that have compiled. The owner keeps it from going back, holds it below 1 until the
launch frame is ready, and `launch_state` reports 1 once the reveal starts. On the
web the bar starts with the page's own download and Wasm compile segments, and
`launch_bar_fraction` maps the shader share into what remains.

The first frame follows normal document and raster admission with the full scene.
An already prepared drawing supplies its first surface presentation without
another document submission.

Raster backing admits frames by pending captures and their byte budget. The
native worker creates its staging spares before processing queued captures;
spare preparation does not make an empty queue full or block a source-backed
drawing's first frame.

Readiness continues after initial startup. Shared `UiSession` wakes the host
when a UI-only brush change needs preparation. Native readiness snapshots use
the current dependencies, so a previous tool's ready flag cannot authorize the
new tool. Hosts pass every sample to `UiSession::pen`. A contact begun before
`CanvasRenderer::paint_ready` holds whole in the session's ordered edit queue,
with its drawing and camera, and is delivered once the current document and
brush are prepared. Only unfinished contacts expire after 5 s; completed contacts
wait for preparation. The queue remains bounded to 4096 samples, and a Cancel
discards its held contact. Tool and brush changes made after the contact began
queue behind it, so the stroke keeps the brush it began with. While samples are
held, document snapshots such as Save wait, and parking, suspension and renderer
replacement retire them with the queue, so they never reach another drawing.

A loaded Paper waits until earlier drawing work finishes. Its decoded pending
image keeps shared frame demand active until the choice is applied or rejected.
Waiting for disk I/O and suspended painting do not request polling. Once Paper
applies, its relief preview finishes before frame demand returns to idle.
Paper shading is part of the presenter's own pipeline. The slope pipelines
that turn a bake into its slope tile compile at Required for a drawing's lit paper
and at preview priority, with the relief's own bake, while the Scale preview is
shown. Paper bakes advance one at a time,
most urgent first, one step per completed GPU submission, and a newer request
drops unstarted bakes of the same paper at its priority. While Scale moves, bakes of a paper that already has one wait
until release. Renderers of one factory share finished bakes, so a save or an export takes the canvas's.

Frame readiness covers each batch's actual dependencies. For every distinct
batch style, `raster_dependencies_ready` requests the style's Paper bake and tip
mask, and its pipelines when the startup brush does not cover it; encoding
selects the same texture set. A retouching batch always requires its gathering,
copying and healing kernels, which its pen-up heal also runs. A frame whose
dependencies are missing waits with its input instead of failing. A texture set keeps the Paper relief it was built
with, so evicting a bake does not change the pixels of an existing set.
`ShaderDocument` memoizes the dependency-relevant document state: ordinary
raster/parameter edits do not invalidate readiness or trigger effect preparation.
Changing effect blend mode or crossing between identity and transformed reference
axes updates the shader dependencies; moving an identity reference does not.
Effect-chain inspection borrows layers and computes its variant key once per cache
search; only compiler jobs clone owned inputs.

Android and Linux no longer reload their already embedded filter package during
startup. Android also stops packaging that redundant asset copy. Prepared
pipeline recipes remain in process for reuse. On adapters with pipeline-cache support (not Metal), the
native process GPU loads and saves its pipeline cache in `shaders/`, one checked file per backend, GPU and driver, kept across app updates
and rewritten when nothing in the queue may compile at that moment, including
when no frame follows and while a playing filter holds back optional work.
Entries are reused for unchanged shaders and compilers;
unreadable or foreign data is discarded. Web relies on the browser's caches.
Native startup completes after required
dependencies and host catalog admission, without a disk-cache finalization job.
