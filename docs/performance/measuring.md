# Measuring performance

[Performance targets](../PERFORMANCE_TARGETS.md)

## Rules

**What counts as a frame.** Two rates are used, depending on who paces the
frames:

- Brush strokes use **completed canvas updates per second**. This
  counts GPU-completed, nonempty canvas updates inside the input window. Android
  draws ink into the front buffer where the driver allows it, so this rate can
  exceed the display's refresh rate; FIFO ink follows the display.
  Record `input_updates_per_s` and `input_completion_gap_p99_ms` alongside it.
  These count the first completed update consuming each new down or move input;
  prediction and refinement can produce further canvas updates between inputs.
  Each completion records the engine's last consumed paint timestamp. An input
  waiting in the queue cannot turn a refinement or cursor update into new ink.
  A high canvas update rate alone does not establish fresh input throughput.
- Navigation, drags, sliders, animations and other display-paced motion use
  **presented frames per second**: SurfaceFlinger actual-present times,
  `FrameMetrics`, or the host's presentation timestamps.
  - Renderer submissions per second are recorded where no presentation data
    exists. They are marked "renderer", because a submission is not a displayed
    frame.

**When a target is met:**

1. The rate is at least the target.
   - Display-paced motion on a panel whose refresh equals the target only needs
     95% of it: 57, 85.5 and 114 fps. This matches the workspace-motion floor
     `LAYER_MOTION_MIN_HZ`.
2. The 99th-percentile interval between frames or updates is at most two frame
   budgets: 33.3, 22.2 and 16.7 ms.

**How to measure "sustained".**

- Use at least three gestures of 5–10 s each, in a release or benchmark build.
- Warm up first: pipelines compiled, and one priming gesture undone.
- Run on the reference device at thermal status 0, using its default display
  settings and the default panel glass.
- Check display size and density overrides and font scale before warming up.
  Inherited overrides still make a run diagnostic. Record the prior values,
  measure with factory size and density and font scale 1, then restore them.

**Only motion counts.** A frame where nothing moves may take longer. This includes
the frame after a drag is released and a frame waiting on a click. The exception
is a still frame that delays the start of the next motion. Start and release
latencies have their own limits under [Responsiveness](responsiveness.md).

**Navigation regression gate.** Submission and presentation changes must preserve
overlapping viewport frames; do not wait for each viewport's GPU completion
before queuing its presentation. Fence unfinished artwork dependencies separately. Before
acceptance, compare baseline and candidate on affected reference tiers at factory
settings: default canvas and paper, plus the tier photo at Fit with Navigator
closed/open. Reject changes that turn a passing rate or p99 target into a miss,
even when CPU/GPU timings pass. Apply the existing 95% display-rate floor.

Report full-contact canvas presentation counts/duration, onset and longest gaps
alongside moving-only rates; first-to-last cadence can hide stalls. Browser
content-surface cadence without camera-to-presentation attribution and renderer
submissions remain diagnostics, not acceptance evidence.

**Live FPS.** Diagnostics counts canvas frames over the last second, including
cached pan and zoom. GTK and physical Apple drawables report **FPS** from actual
presentation feedback. Web, Android, Windows and Apple without drawable feedback
report **Submitted FPS** from successful main-canvas publications; this cannot
establish the display rate or account for dropped frames. Neither value measures
input latency or qualifies moving frames. Idle samples expire without waking the
canvas. Panels retain their existing 200 ms refresh, skip unchanged values and
charts, and use bounded atomic storage without per-frame UI work or owner locks.
Replacing a surface retires its observer so late callbacks cannot affect the new
canvas.

**The target document.**

- It is the tier's photo as the bottom layer plus one empty paint layer at Fit
  zoom, with the default workspace.
- Rows that name a layer count use that many visible layers instead.
- The photos are the Android brush benchmark's 9504 × 6336 Sony JPEG and exact 3:2
  downscales of it.
- The camera is sold as 61 MP; its image is 60.2 MP.

**Brush sizes.**

- Sizes are document-pixel diameters at pressure 1. The UI allows 0.5–2048 px.
- For dry media, Size is the long axis of the 40° writing pose at pressure 1.
  Report tilt and physical contact dimensions; other poses can exceed Size.
  Comparisons with the former maximum-pose convention must convert the number
  to preserve the physical footprint. They do not qualify the new nominal size.
- "Guaranteed" means every diameter up to that size meets the tier rate, with the
  preset's default spacing and settings.
- Above the guaranteed size a brush may run slower. It must still draw correctly,
  keep every input sample, and never lose the GPU device.

**Soft targets.** Full-screen filters and adjustments are soft targets. A filter
may run below its target only when two things are both true:

- A calculation shows that its FLOPs or memory traffic at the tier's canvas size
  exceed what the reference hardware can deliver in one frame budget.
- No valid approximation exists.

Record that arithmetic next to the row.

Previewing at display resolution while a control moves, then committing at full
resolution, is a valid approximation. Band-limited or tiled evaluation of the
visible region is one too. A filter cannot claim the waiver while an
approximation like these would reach the target.

For scale, take a single full-resolution pass that reads and writes 8-byte
(RGBA16F) pixels. It moves 16 bytes per pixel:

| Tier | Canvas | Bytes per pass | Peak bandwidth | Passes/s at peak |
| --- | --- | --- | --- | --- |
| Low | 12 MP | 0.19 GB | 14.4 GB/s | 74 |
| Mid | 24 MP | 0.38 GB | 17.1 GB/s | 45 |
| Top | 60.2 MP | 0.96 GB | 67.2 GB/s | 70 |

- Real sustained bandwidth is lower than peak, and the renderer's RGBA32Float
  pages double the traffic.
- So per-frame full-resolution filtering cannot meet the mid or top tier target
  even for a pointwise adjustment. On the low tier, a pointwise adjustment fits
  only as a single pass.
- Full-frame previews must therefore reduce work during motion. Display-resolution
  evaluation is one option; native-resolution dirty regions can be cheaper for
  local edits. Choose from the actual dependency footprint, not canvas size alone.

## Live filter performance gates

Every new or substantially changed filter needs a performance note before its
algorithm is accepted, and measured results before release. Record the expected
class, ordinary and demanding parameter sets, dependency/invalidation model,
per-stage cost estimate, memory bound and proposed fallback. Update the note when
the algorithm changes. It is implementation evidence, not an authored parameter,
saved shader version or quality selector. The
[illustration proposal](../development/illustration-filters-proposal.md#first-pass-filter-performance-classes)
assigns initial classes by expected use; no class is a measured result.

### Targets and conditional slower results

All classes aim for the normal 60/90/120 tier rate. Fast means artists should
expect immediate drawing through an ordinary setting; Medium covers meaningful
neighborhood or multi-stage work; Slow covers substantial stylization or broad
sampling. Do not relabel a cheap effect Slow to excuse its implementation.

The following are initial release limits for the illustration work, not hardware
predictions or permanent file-format promises. Tune them only with measured
journeys and a reviewed product decision, not to make an individual failure pass.

| Expected class | Normal goal, low / mid / top | Lowest conditional fresh filtered updates/s, low / mid / top | p95 age of latest filtered ink during drawing | p95 settle after an ordinary local stroke |
| --- | --- | --- | --- | --- |
| Fast | 60 / 90 / 120 | No slower allowance for ordinary settings | At most two normal tier frame periods | 250 ms |
| Medium | 60 / 90 / 120 | 30 / 45 / 60 | 100 ms | 500 ms |
| Slow | 60 / 90 / 120 | 15 / 22.5 / 30 | 150 ms | 1 s |

At the qualified rate, require p99 gaps between fresh filtered completions of at
most two periods of that rate, in addition to the age limit. A high average with
bursts of stale frames fails. Measure age continuously during active input: the
latest available input timestamp minus the newest input timestamp incorporated
in the displayed filtered result; also report input-to-GPU-completion latency.
Use presentation timestamps when available and label completion-only proxies.
Count only revisions containing new authored input, never cursor motion,
prediction-only redraws or repeatedly presenting the same filtered image.
Completion must cover the visible affected output for that input revision; one
fresh tile cannot stand in for stale required neighbors. Unchanged regions need
not be reevaluated. During startup with no filtered result for the contact yet,
measure elapsed time from pen down rather than age from an earlier stroke.

Use the normal pen-down submission, filter-control response, navigation and
interrupted-refinement limits from [Responsiveness](responsiveness.md) and
[engineering budgets](../PERFORMANCE_TARGETS.md#engineering-budgets). First
filtered ink must appear within the class's age limit; submitting unfiltered
paint is not proof of filtered feedback. Input samples must all reach the
committed paint. Derived
renders may coalesce obsolete revisions, but the visible result must keep
advancing and converge to the latest source. Never silently bypass the filter.

The settle limits above apply to the recorded ordinary local-stroke fixture,
not a full-canvas replacement. Record broad damage, initial application, cold
preparation, Match/Update and exact export separately with their own predicted
completion budgets and measured elapsed times. These jobs may take longer but
must remain cancellable and must not delay resumed motion. A live filter that
cannot bound ordinary settling cannot qualify by calling every stroke setup.

A Medium/Slow allowance requires **all** of the following for that filter,
parameter set, stack and tier:

- The optimized dependency footprint and calibrated hardware model explain the
  missed normal target. A busy GPU or the cost of a deliberately naïve algorithm
  does not establish a hardware limit.
- Dirty-region evaluation, reuse, a cheaper algorithm, and a faithful moving
  approximation have been evaluated. If a suitable alternative meets the normal
  target, use it. Do not reject a useful preview merely because it is not exact.
- The lower rate, age/settle bounds, visual quality, memory admission and resumed
  input limits all pass. Reduced-rate filtered results are permitted; reduced-rate
  input processing, navigation or UI are not.
- The tier table records **qualified slower filter**, its exact workload and
  evidence, separately from **tier target met**. An unmeasured or unexplained
  miss stays open; one tier's exception does not qualify another.

### Painting workload and incremental correctness

The primary workload paints into the filter's actual input: on its owner, inside
a filtered group, or on paint below an adjustment that consumes that paint.
Pair each run with the same graph with the filter disabled. A filtered static
photo behind an unaffected front paint layer does not qualify this path.
The existing Android runner's `blurred-base` workload is that latter case; extend
the harness and revision/completion attribution before claiming filter coverage.
Do not invent a command-line option for a workload that is not implemented.

Use the normal reference canvas, workspace, warmup and repeated gestures. Cover
a 64 px detail brush and the tier's guaranteed large G-Pen size, Fit and 100%
zoom, interior strokes, tile crossings, separated dirty islands and source edges.
Use visible non-default parameters, an erase/undo case and partial alpha; a
zero-strength or empty-input early exit is a control, not a qualification run.
Also measure expensive controls through the ordinary slider range, admitted
extremes, a representative stack, and source/map/seed/parameter changes. Use at
least 20 repeated pen-up/resume contacts for settling and interruption percentiles;
report long-stroke settling separately from short-contact settling. Do not infer
a p95 claim from three run medians.

Record brush/source completion, fresh **filtered** completion, presentation,
result age, p99 gaps, pen-up settling and interrupted settling separately.
Measure end-to-end latency as well as shader time. If the disabled baseline
already misses, report that shared gap and the incremental filter cost; do not
claim either an absolute pass or a filter-specific hardware exception from it.

### Acceptance when the disabled baseline misses

A filter can be accepted while shared baseline performance improvements are
deferred if its matched disabled control already misses the applicable targets.
Require current reference-device measurements of throughput, age, gaps,
settle/resume and memory, with an added cost small enough to be explained by the
simplest adequate algorithm and its actual dependency footprint. Check simpler
alternatives and eliminate unnecessary regeneration, passes, copies and retained
work. A favorable rate ratio or lightweight shader alone is insufficient.

Preserve native color/alpha, every authored input and the existing final-result
correctness and error contract. Report material incremental latency and memory
costs, including interrupted resume. Correctness failures or unnecessary filter
work still block acceptance; unresolved latency must remain explicit rather than
being attributed to the baseline. Record the verdict as **incremental efficiency
accepted; baseline target gap deferred**.
Keep absolute misses visible: this is neither a tier-target pass nor a
filter-specific hardware exception. Workloads whose disabled baseline meets the
targets retain the normal filter gate.

### Dependency correctness

Each stage must declare both directions of dependency: which input an output
region samples, and which output an input edit invalidates. These differ for
displacement, radial paths and directional shadows. Compose them across passes,
masks and stacks, including halo growth, changed cell aggregates and off-frame
content. A tile edge is never an image edge. A single maximum-radius field is
not a substitute for a correct dependency model.

Require incremental and full evaluation to agree within the same operation's
tolerance after painting, erasing, undo, parameter changes and resource changes.
Compare at identical quality, coordinates and seed; separately qualify preview
approximation error. Updating one small region on a larger canvas must not
silently trigger work proportional to the full canvas for a local algorithm.
Trace dirty input/output pixels, processed pixels per stage/mip, reused work,
dispatches, allocations and bytes. Include distant islands to catch wasteful
bounding rectangles. A global algorithm must declare and budget its global
dependency, use valid incremental summaries, or retain explicit Update results;
downsampling a whole-layer analysis does not make it local.

### Hardware cost and algorithm efficiency

Model the smallest adequate algorithm before optimizing its shader. For each
pass record processed pixels including repeated halos, texture formats and
reads/writes, logical sample count, FLOPs, integer/special operations, atomics,
intermediate storage, dispatches and cache lifetime. Distinguish logical texture
taps from external-memory bytes; filtering and cache hits make them unequal.
Use actual renderer formats, not an assumed RGBA8 buffer. Shared intermediates
must have complete invalidation keys and bounded residency.

For a pass with external traffic `B` and FP32 work `F`, a first optimistic bound
is `max(B / peak_bandwidth, F / peak_FP32_throughput)`. Use consistent units and
count a fused multiply-add as two FLOPs. For sequential stages, account for each
stage on the critical path. This bound cannot predict texture throughput,
integer-heavy connectivity, division/exp, divergent paths, register pressure,
allocation or submission overhead. The
[instruction Roofline research](https://amcr.lbl.gov/wp-content/uploads/2025/11/InstructionRooflineModel-PMBS19-.pdf)
explains why floating-point throughput alone misses integer-heavy GPU bottlenecks;
the [Arm counter reference](https://developer.arm.com/community/arm-community-blogs/b/mobile-graphics-and-gaming-blog/posts/mali-bifrost-family-performance-counters)
distinguishes shader operations, texture traffic, cache misses and external bytes.
These guide profiling; their device-specific throughput figures do not qualify
another GPU or API.

Calibrate with representative kernels, formats, tap counts and dirty sizes on
each reference device, including short-dispatch overhead. Use the
[tier sheet](hardware.md) as an initial ceiling, not measured sustained capacity.
Compare observed stage timings/traffic and total filtered-stroke latency with the
calibrated prediction. Costs more than 1.5× that estimate require investigation
under the engineering-budget rule; an unexplained gap blocks qualification.
Correct a deficient model from independent counters or matched microbenchmarks,
not by fitting an arbitrary efficiency factor to the slow filter itself.
Use bounded asynchronous diagnostics where counters are unavailable; never add
a GPU wait on the input path to obtain them.

The 12/8/6 ms GPU budgets cover painting, all filters, composition and presentation
together. Each filter does not receive a separate full-frame budget. Measure
stacks, memory pressure and sustained thermal behavior. Whole-document traffic
is not the right lower bound for a small dirty edit; a fast isolated kernel is
not evidence for a fast integrated stroke.

Reject a candidate as wasteful, even if it barely meets FPS, when a tested
alternative offers equivalent required quality with materially less work or
memory and no compensating advantage. Specifically reject:

- Full-layer recapture, upload, readback, histogram/tensor rebuilding or allocation
  on every dab when only bounded regions or already saved results changed.
- Recomputing unchanged upstream stages after only ink color, opacity or final
  grain strength changes, or regenerating static noise/texture fills on painting.
- Large brute-force two-dimensional Gaussian kernels instead of the appropriate
  separable method, per-pixel re-summing of the same mosaic/Voronoi cell, or
  radius/length-squared work where a validated cheaper method preserves intent.
  Small direct kernels may win on dispatch cost; compare actual break-even points.
- Treating exact disk morphology or nonlinear smoothing as separable without
  proving the result, omitting halos to save time, or reducing preview detail
  until ink, tone, thin lines or transparency no longer match the intended look.
- Letting obsolete refinement queue without bound, monopolize the GPU, or publish
  over newer artwork. A native-resolution export job is not a per-stroke strategy.

Freeze a measured operating envelope and any justified exception before release.
Failure of correctness, locality, efficiency or responsiveness remains a failure
even if the average FPS passes. Improve or replace the algorithm; if the complete
gate still fails, apply the proposal's explicit release cut rule.

## How to measure

Record every result with its device, build (commit and profile), canvas, brush,
size and date. Keep raw data in ignored `artifacts/` directories, and put the
headline number with its source in the table.

### Bench chain

`bench_apple.py`, `bench_gtk.py` and `bench_web.py` compare versions on whole
painting sessions. One pass runs every step of
[`bench-chain.json`](../../tools/performance/bench-chain.json) once: strokes,
navigation, selections, filters, panels, documents and saving. Passes run in
mirrored order (A B B A), the first of each version cold. Each pass starts with
fresh app data, and warm passes reuse cached shaders. `--quick` runs one warm
pass each and `--steps` picks steps. Runs land in `~/capy-bench/runs/`.
`bench.py analyze RUN_DIR` prints the comparison and `bench.py publish RUN_DIR`
appends its rows to the per-device CSVs in `docs/performance/results/`. The Mac
and iPad run the chain with `bench_apple.py`, the Linux app with `bench_gtk.py`,
and browsers with `bench_web.py`; all write the same run layout for `analyze`.

**Web host.** `bench_web.py run` runs the chain in a browser against each
version's Web build (`build.sh`, `web-release` profile), served on a port
derived from the device and label so that each version keeps one origin.

- Linux, under the shared GPU lock: `run --versions v1.0.15,origin/main --photo
  PHOTO --fixtures DIR` drives Chrome, or Edge with `--browser edge`, in the
  private 1600 × 1000, 120 Hz Mutter display of `workspace-motion.sh command`.
- Android: reserve the tablet and add `--device NAME`. Each pass opens a fresh
  incognito context in the tablet's Chrome over adb-forwarded DevTools, with
  the build reached through `adb reverse`; the pass stops rather than use
  Chrome's own profile if the context is refused. The tablet must be awake and
  unlocked. Chrome keeps its own GPU caches, so every pass is warm. The Galaxy
  Tab S7's Chrome 111 has no WebGPU.
- Windows and macOS: on Linux, `bundle --versions … --out DIR`; copy DIR, the
  photo, the fixtures and a checkout of this tool to the machine, then run
  `run --bundles DIR --device NAME --browser chrome|edge --photo … --fixtures …`
  there with Python 3.11 and Node 22 (psutil optional) in a normal window.
- Safari is unsupported: WebDriver exposes no presented-frame timing.

Linux and desktop passes use a fresh browser profile, and warm passes copy the
GPU caches of that version's last cold pass. Strokes are CDP pen events with
pressure, and gestures and UI drags are CDP touch. Canvas frames are the first
presented display frame (`Display::FrameDisplayed`) after each WebGPU canvas
submission; completions pair each submission's GPU completion with the newest
pen event it consumed. Memory is the page renderer plus the GPU process: RSS on
desktops, and PSS from `dumpsys meminfo` every 5 s on Android. GPU memory comes
from `nvidia-smi`, the Windows GPU process counters or the Android GPU process
Graphics row; macOS reports none. `--trace-steps STEPS` saves each pass's
Chrome trace of those steps as `trace-STEP.json`, with any `--trace-categories`
added; the extra categories slow those steps.

**Linux host.** `python3 tools/performance/bench_gtk.py --versions v1.0.15,origin/main`
(`--host=gtk,gpu-wayland` selects the GTK parity reference and the ctk app) builds each version's release test executable in a detached tree under
`/mnt/localssd/capy-bench/gtk`, with the current
[`bench_chain_tests.rs`](../../apps/layer-linux/src/bench_chain_tests.rs) journey
and any `bench-patches/<label>-gtk.patch`. Each pass runs `native_bench_chain`
through `workspace-motion.sh` on a private 120 Hz headless Mutter display: the
production application setup, driven by tablet-proxy pen with pressure, touch
and keys. Passes get fresh app storage; warm passes reuse the version's shader
caches. Frames are Wayland presentation feedback for the canvas and GTK frame
clock presentations for the window; memory is `/proc` RSS and `nvidia-smi`
per-process GPU memory each second. Passes hold the GPU validation lock
exclusively, or with `--gpu` the pinned GPU's own lock; `--shared-lock` is for smoke runs that do not qualify timing.
`--tier` picks the photo and fixtures (default top); `--viewport` and `--scale`
set the private monitor. Launch latency starts at application setup, not exec.

#### Gigapixel chain

[`bench-gigapixel.json`](../../tools/performance/bench-gigapixel.json) checks
1 GP documents on main alone: pass it with `--chain` to `bench_apple.py`,
`bench_gtk.py` or `bench_web.py` and name one version. It runs one cold
pass of about 20 minutes (`passes` and `pass_minutes` in the chain; `--passes 2`
adds a warm one), and a single version is judged only on the tier targets: fps,
update rate, gaps and pen-down meet or miss, while latency, settle, memory,
`saved_bytes` and `disk_use_bytes` are reported. The pass opens three photos
and drawings in turn: `giga-square.jpg` (32,768², exactly the 16,384-tile
limit), `giga-panorama.png` (131,072 × 8,192; JPEG stops at 65,535 px) and
`giga-layers.capy` (32,768² with four kinds of layer). `bench_fixtures.py
gigapixel` writes them to `/mnt/localssd/capy-bench/fixtures/gigapixel/` from
its own v1.0.15 tree with `bench-patches/v1.0.15-gigapixel-fixtures.patch`,
because the layers file exceeds the tile limit, and encodes the square with
Pillow. Hosts stage each fixture once by hash and refuse a device with less
free disk than the documents plus `free_disk_gib`.

Runners for any host read these chain fields:

- `zoom` (`fit` or a scale) and `anchor` `[x, y]` on `stroke`, `gesture` and
  `tap`: Fit, set the zoom, then centre the view on that fraction of the
  drawing with a Navigator press, before the motion starts.
- `scale` on a `pinch` gesture: the peak finger spread (default 2.5).
- `layer` on a `layer_opacity` scrub: the layer to select first.
- `reopen: true` on `open`: capture the composite at Fit, close the document
  saved earlier in the pass, open that saved file, and capture again. Saving
  an imported photo picks a scratch file in app storage. A
  capture is `{"w", "h", "rgb"}`, a 32-pixel-wide downscale of the work area
  as RGB hex, in `extra.composite_before` and `extra.composite_after`; the
  analyzer reports `composite_diff` and meets it at 8 levels or less.
- Saves record `extra.saved_bytes`; opens and saves record
  `extra.disk_free_bytes` `[before, after]`.
- Opens and saves wait 180 s and region taps 120 s. A wait that runs out is
  status `timeout` (a miss in the CSV), and the next step first waits up to
  300 s for the app to settle. A document the app declines, with an error, a
  notice or a package dialog, is `refused` with the app's message; steps that
  need it are skipped and the chain carries on with the next document. A
  region tap the app answers with a notice is `refused` with its text.

**Web on a tablet.** In your own tablet Chrome tab ([devices](../development/devices.md)),
`tools/performance/web-pen.mjs` draws timed strokes over DevTools
(`LAYER_DEVICE_CDP`, `LAYER_WEB_URL`) and reports submissions per second, frame
CPU time and event-to-submission latency. `--os-input` replays a 200 Hz stylus
through Android's input dispatcher instead, using a helper built from
`tools/performance/AndroidPenMotion.java`; never pool the two kinds of run.
`tools/performance/web-refresh.mjs` reloads the tab and records startup
milestones. Both scripts list their options in their headers.
The pen runner waits for the paint revision to advance and for input, active
strokes, backing publication and deferred edits to settle before checking
Undo/Redo. A fixed delay is not a completion check. Set both
`LAYER_PEN_PHOTO_WIDTH` and `LAYER_PEN_PHOTO_HEIGHT` when qualifying a particular
photo size. Browser frame callbacks alone do not establish GPU-completed
throughput.

Close the exact browser targets a benchmark created when its capture finishes;
stopping its HTTP server leaves pages and Wasm workers resident. Preserve other
targets and their storage. Before a Native/Web comparison, record browser,
renderer and GPU process PSS together with available RAM and swap; browser-process
PSS alone omits the workers' memory. Keep this background load consistent across
the matched cases.

**Workspace motion (desktop and Web).** Use
`tools/performance/workspace-motion.sh` with `LAYER_MOTION_MIN_HZ` at 95% of the
tier rate.

**Brushes (Windows).** Build `cargo build --locked --release -p layer-render-wgpu
--example brush_frames`, list adapters with `brush_frames.exe --adapters`, then
run `brush_frames.exe OUT.csv dx12 240 3 [preset-ids]`. It draws a 1000 px brush
on a 9504 × 6336 canvas and reports completed generations, not displayed frames.
Build the native Release app first and prepend its folder to `$env:PATH` before
running the example:
`$env:PATH=(Resolve-Path artifacts/windows/Release).Path+';'+$env:PATH`.
This uses the app's pinned DXC compiler instead of falling back to system FXC.
The example drains pen-up and host-backed raster publication before reading a
completed stroke or changing history, outside the per-frame timing intervals.

Panel surface coverage and shadows are cached until their geometry, scale,
surface extent or rotation changes. Live backdrop, tint and HDR composition
still run for each submitted frame. Include visible panels in before/after
captures when changing this path, and run the panel-surface and backdrop pixel
tests, including discarded submissions and rotated surfaces.

For an in-process warmed brush series, add `-BrushPreset Pencil -Seconds 6
-SkipPresentMon` (or explicitly select `G-Pen`). Command search selects the shared
preset, then the native selected state, committed size and ready canvas must agree.
One one-second priming contact and three measured contacts run in the same process,
with Undo restoring the clean drawing between contacts. UI tracing stays disabled.
Brush series maximize the window before opening the drawing so high-DPI panels
leave room for the pen path; record the actual viewport and review the composed
canvas before accepting a measurement.
Before each brush contact, the harness checks every distinct producer coordinate
against the current owned canvas and native controls that overlap it. These
checks and their evidence writes finish before input timing begins.
The report retains all raw inputs and measured Down/Move/Up tails, excludes priming
from measured latency, and never joins frame intervals across contacts. Omitting
`-BrushPreset` keeps the original single-contact G-Pen workload.

For a fresh-process paper-preparation comparison, add
`-ColdPaperPreflight <json> -Seconds 6 -SkipPresentMon` and omit `-BrushPreset`.
The preflight must identify a saved drawing with relief, an empty editable paint
layer, the settled G-Pen size, the exact build and source inputs, and separate
stroke and off-stroke reference samples. The runner checks the owned canvas,
viewport, DPI and loaded compiler before one asynchronous native pen contact.
It records paper-job begin/end observations, input consumption and off-stroke
lighting against the same QPC clock. Accept a pair only when real pending paper
work overlaps consumed contact input and the expected lighting appears. A warm
job, missing observation or absent overlap is unmeasured. Use comparable Release
builds differing only in the paper admission change, keep other compilers and
GPU work idle, and retain raw observations and cleanup results. This comparison
does not establish presented FPS or a reference-tier target.

The opt-in native latency trace also writes `-presentations.csv`, including idle
canvas presentations. It buffers at most 65,536 records and writes only after
input and rendering stop. Keep idle diagnostic intervals separate from moving
frames in `-frames.csv`; submission counts alone do not establish displayed FPS.
The status file reports overflow for either series.

**Canvas navigation (Windows).** Use the same capture and report with
`-NavigationMode hand`, `zoom` or `rotate_view` and `-SkipPresentMon`, in a fresh
private result directory for each mode. Navigation uses a maximized owned window;
the actual viewport is recorded separately from the ordinary pen comparison.
The selected tool runs a one-second
priming contact, then three six-second pen circles, with Reset view before each
contact. The existing driver records actual injection counts and QPC times; it
does not catch up after a delayed sample. Keep `CAPY_TRACE_UI` absent. Only the
bounded in-memory latency trace runs during motion; UI Automation observations
and raw captures run before and after each contact. The same canvas-ownership
check described for Object motion below excludes overlaid native controls.

The capture requires the native selected tool, clean document title and disabled
Undo/Redo to remain unchanged, and preserves the source file hash. This is
accessible-state evidence, not an exact camera translation, work-area or history
checkpoint comparison. Review the raw captures. The report rejects missing input,
consumption, frames, timestamp correspondence or trace overflow. It retains
navigation inputs without a new present by phase, including contact setup, and
excludes priming, duplicate endpoints and net-zero input frames from its inferred
motion set. Zoom uses horizontal displacement; Hand and Rotate use endpoint
displacement. Exact camera motion and Rotate angle are unavailable without UI
tracing.

Reported rates and p99 intervals count distinct submitted present IDs in those
frames, retaining intervening gaps within each contact and never joining separate
contacts. They are renderer/submission measurements, not actual presented FPS;
true presented FPS and target qualification remain unset. In Immediate mode,
DXGI observation bounds retain the same limits as the ordinary pen report. A local
project or injected input does not qualify reference-tier hardware, a physical
pen, a trackpad or the required photographic reference workload.

**Object motion (Windows).** The same pen capture accepts
`-ObjectMotionMode move`, `scale`, `rotate` or `placement`, with
`-ObjectPreflight <json>` and `-SkipPresentMon`. First run the existing
`exercise-image-rows.ps1 -MotionPreflight -Device pen -Theme dark` on the exact
measured executable. It uses Canvas Size to prepare the 9504 × 6336 extent,
beyond the New Drawing limit, and writes a current-format drawing containing
a compressible, opaque 4096 × 3072 blue source and a smaller red source, together
with native bounds, DPI, projected geometry, source hashes and sampled pixels.
This generated workload is nonphotographic; it does not qualify the tier photo.
Use its `image-before-authoring.capy` for Move/Scale/Rotate and
`placement-base.capy` for placement. Keep the unchanged plain pen/navigation
project for those separate workloads.

The measured app has UI tracing disabled throughout. It verifies the executable,
project, image and handle-geometry sources, native bounds/DPI and camera readout,
then validates the actual selected image against the preflight pixels. Every
path point must lie inside the arranged canvas, outside visible sibling-control
bounds, and within its actual owned native window subtree. The guard records
those bounds and checks the drawing HWND with `WindowFromPoint` and `IsChild`;
UI Automation fragment parents need not expose the native hosting bridge.
The existing injector executes one priming
contact followed by three six-second contacts, with a bounded arc whose endpoint
differs from its start. Its ordinary full-circle path, pacing and input counts
are unchanged. Only native pen delivery is covered; no mouse/touch throughput or
physical digitizer claim follows.

Outside each timed contact, inspect changed opaque artwork, save through the
native picker, parse the package and verify the affine/source/layer invariants.
One Undo/Redo must restore each accepted graph and composed image exactly, then
Undo returns to the starting state. Placement is an actual Import Image preview,
followed by Apply and the same history checks. Priming is restored before the
three measured contacts. Preserve raw captures, packages and all input/frame
traces; reject trace overflow or missing samples. Reserve space from the actual
preflight package size before capture instead of assuming a photographic package
will compress like the generated fixture.

The shared report counts distinct submitted present IDs for net-distinct input
frames, preserves gaps within each contact, and excludes priming and idle
endpoints. Report each contact and pooled p50/p95/p99 intervals, renderer rate,
input delivery, owner queue and frame-return timing. Object transforms and
presented pixels are not traced per frame: these are **renderer submissions
during inferred Object motion**, not true presented FPS or tier qualification.
Keep the Immediate-mode DXGI observation-bound and physical-input limitations
from the navigation report. Raw visual review remains required.

**Desktop GPUs.**

- `layer-bench` and the renderer examples give completed-work timings, described
  in [GPU raster benchmarks](../development/gpu-raster-benchmarks.md).
- The Apple hosts record presentation, described in
  [Apple performance](../../apps/layer-apple/PERFORMANCE.md).
- Offscreen numbers exclude input delivery and presentation. They do not replace
  device measurements.
