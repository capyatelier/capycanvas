# Architecture

[Technical documentation](README.md)

Capy Canvas separates what a drawing means from how it is displayed. Shared Rust
code owns the document, tools, editor state and the interface itself: one Rust
GPU UI toolkit, `ctk`, draws the controls on every client. A platform shell owns
the window, native input and operating-system services. One GPU renderer
implements painting and composition for every client.

This separation lets a new client reuse drawing behavior without recreating the
brush engine, layer rules or preference validation. It also lets the shared code
be tested without launching a window.

## From a pen event to a frame

```text
Platform input callback
    │ ordered pen records
    ▼
UiSession / CanvasEngine
    ├── interpret the current tool and camera
    ├── update the document
    └── resolve brush contacts
    │ FramePacket
    ▼
CanvasRenderer (implemented by WgpuRasterizer)
    ├── update affected paint textures
    ├── compose changed layer regions
    └── prepare the visible canvas
    │
    ▼
Platform surface and presentation
```

1. The platform collects the samples supplied by its input API, including any
   history delivered with an event. It normalizes timestamps and pen axes and
   preserves whether a sample is real, predicted or a correction.
2. The shared editor decides whether the gesture paints, pans or operates another
   tool. For a stroke, it converts input into document coordinates and places
   brush contacts along the path. A resolved contact is called a *dab*.
3. The engine builds a `FramePacket`, defined by `layer-render`. This packet
   borrows the prepared batch data and a `SceneView` over typed artwork records.
   It includes explicit source targets, document changes and affected regions. It is not a bitmap or a complete document replay
   on every frame.
4. `WgpuRasterizer`, in `layer-render-wgpu`, records GPU commands to draw new dabs
   into retained source textures and update their composition. The shared viewport
   presenter draws the canvas at the current zoom and rotation.
5. The platform presents the result using its surface and frame scheduling rules.
   Native integration must also handle resize, suspension and surface loss.

## CPU and GPU responsibilities

The CPU performs ordered, comparatively small operations: input interpretation,
brush dynamics, document edits, layout, dependency tracking and command encoding.
The GPU evaluates canvas pixels, including brush coverage, blending, masks,
filters, selection masks, fills, gradients, transforms and composition; the CPU
never processes canvas pixels. `ctk-render` draws the application's controls; the
canvas renderer does not.

`wgpu` provides access to Vulkan, Metal, D3D12 and browser WebGPU. The renderer
requires a hardware GPU and has no CPU painting fallback. Imported image and
brush source bytes may be retained in CPU memory for upload and project saving;
this is different from maintaining a CPU copy of the rendered canvas.

[Rendering and composition](internals/rendering.md) explains the GPU resources
and the explicit export, thumbnail and color-sampling readbacks.

## The shared editor

`Document`, in `layer-core`, owns one typed `Artwork` and transient
`WorkingState`. Artwork stores compositions, stacks, occurrences, paint and
coverage sources, effect applications and immutable programs, saved selections, guides
and outputs. Stacks own order; occurrences own integer offsets and presentation;
sources own editable pixels; image objects and paint bases share immutable
ID-bearing images. Object collections own their child order and retain no
writable raster cache. Compact typed handles identify runtime records, while stable
portable IDs identify records in files. `Editor` applies atomic reversible record
changes and retains immutable owners for undo/redo.

Working selection, image selection, the canvas view origin, saved-selection overlay
visibility/color/opacity and editing targets belong to `WorkingState`; they do not
enter the portable artwork manifest. A captured `ArtworkCapture` retains shared
immutable artwork roots, an output evaluation context and a checkpoint. Shared
resource enumeration works independently of ZIP construction, so history, parked
tabs and accepted jobs can retain the same resources.

`layer-core::package` resolves portable IDs and reads or writes the lossless
package through bounded backing. The codec returns a candidate for shared color
and renderer admission. Unsupported artwork remains a preserved package with
its original bytes and any independently verified preview. See the
[authored model](reference/authored-model.md) and
[package contract](reference/capy-package.md).

Interactive exact image preparation decodes parked samples on workers. Native
image, raster and coordinate preparation shares one bounded pool across windows
and renderers: at most three workers, which take the queued job of the most
urgent class nearest the view centre first. Each queue admits a decode while its
decoded-but-unconsumed bytes stay within the workers plus one idle frame's tiles
of native 8-bit samples, charged to the renderer's RAM, plus one request's room
for an ordered receipt. Fallback, Navigator and prefetch decodes stop at six
tiles per worker, since their units let go of their inputs between frames.
A stroke asks at prefetch priority for the stored tiles its display reads one
stroke step ahead; the frame that reads one asks at visible priority and takes
over the request in flight.
Frames take every ready result before the display walk, so the walk refills the
room it frees. Dropping a queue invalidates its queued jobs and discards any
result already in progress; workers finish at most the pool's active jobs.
Worker decoder caches include the destination color space.
Raster restoration prepares private color, coverage and wetness pages before
publishing them together. Source preparation includes transform and retouch
footprints, displaced Liquify inputs and brush neighborhoods before authored
frame work begins. Preparation admits projected outputs alongside retained
outputs and published pages under the renderer's composition and cache policy.
Native and browser document and color candidates finish their initial canvas
preparation before restoring editor history or adopting the drawing, using the
operation's existing cancellation and deadline.

`CanvasEngine`, in `layer-engine`, connects that model to drawing input. It
interprets ordered pen samples, evaluates brush dynamics and produces work for a
renderer. Brush dynamics are the rules that map inputs such as pressure to
properties such as size or opacity.

`UiSession`, in `layer-ui`, coordinates the engine with application behavior. It
owns the active tools, camera, workspace, command availability, preferences and
file-operation state. The UI sends typed actions and renders the resulting
state. Component state, focus and the accessibility tree belong to the toolkit,
outside the session.
Settings restoration owns its full payload separately, keeping shared input
actions small as preferences grow.

History availability is independent of GPU completion. Brush settings update
without waiting for unrelated raster backing. Settings queued behind earlier
edits keep their order and validate their original edit target. `UiSession` keeps
edits that arrive during raster capture in one ordered queue with subsequent pen
samples. Frames drain that queue after earlier edits finish, validating each
action against the resulting document. Contacts wait for preparation and share
a bounded sample queue. Delayed
contacts keep their captured view and brush settings. A press or release that
the session handles itself, such as a gradient, shape, selection, fill, ruler,
Move or vector path contact, joins that queue while raster backing is pending,
so its edit commits once the earlier work lands. Fill, wand and selection brush
results stay with the renderer until then. Transform mode and grid
choices stay available during background rendering, preserving queued input and
edit order. Camera navigation stays available;
renderer replacement retires queued input. Hosts forward every canvas contact
during a drawing switch: a pen, mouse or finger-drawing contact that starts
after `prepare_document_switch` is held until the returned `DocumentSwitch` is
dropped, then drawn into the drawing active then, or dropped if that drawing
is still suspended. `hold_document_switch` opens the same hold before the
drawing can switch, so a selection that waits for document work keeps the
contacts that follow it. A host waiting to park calls `prepare_parking`,
which renews a stale Watercolor capture and returns a failed one once. After
`request_session_close`, hosts write the quit checkpoint only once
`capture_waiting` is false. Hosts forward
Undo and Redo without waiting for raster capture themselves.
An accepted ready raster replacement updates any queued history restore for its
target. Pending raster operations retain the earlier revision they need to replay.

Every client runs `UiSession` and the canvas renderer on the owner loop in
`layer-ui-owner`. The UI, built from `ctk` components in `layer-ui-kit` and
`layer-ui-app`, and the compositor exchange messages with that loop; a shell
(`ctk-wayland`, `ctk-win32`, `ctk-android`, `ctk-apple` or `ctk-web`) connects
them to the operating system ([GPU UI toolkit](ui/toolkit.md), [platform
integration](platforms/README.md)). `layer-canvas-host` runs the canvas render
thread; `layer-host`, `layer-linux-common`, `layer-windows-common` and
`layer-web-store` hold storage, photo decoding and the other platform services.
None of these is another document model, and none owns
widgets or native surfaces.
The shared native GPU factory keeps renderers on the heap during construction
and transfer to their owning sessions, leaving room on native thread stacks.
Retained scene caches stay on the heap through frame encoding and capture too.
Renderer installation starts brush and document preparation before presentation.
The first canvas frame follows normal full-document and raster admission.

## Scheduling and responsiveness

Each session has one ordered owner for engine and renderer mutations. Native
shells use queues and render threads to keep input collection and UI work
independent of GPU waits. The web client runs on the browser event loop, using
animation callbacks to schedule updates and worker lanes for byte jobs; shared
code does not require threads or shared memory.

Frame work is incremental. New samples produce new contacts, unchanged layer
results can be reused, and camera movement can redraw the viewport without
rasterizing the artwork again. UI demand skips the engine check only when UI
animation already needs a frame, while the renderer stops its own scan at the
first eligible operation that needs one; wake, submission-slot and deadline
rules live in
[Rendering and composition](internals/rendering.md#image-object-layers). UI notifications separately identify affected sections of editor state, such as
the layer list or tool settings. These are not pixel rectangles: they tell hosts
which controls need refreshing.

Shader startup is staged. A launch cover stays above the mounted workspace until
workspace, canvas, selected brush and chrome are ready and the matching canvas
frame has been presented. Hosts must paint the ready controls and canvas under the
cover before starting its reveal from a native paint or presentation boundary.
The cover belongs to the window and does not restart
on document switches or renderer replacement. Errors and required dialogs take
precedence; optional warming does not delay reveal. Other tools
prepare on first use and reuse their compiled recipes. A prepared drawing uses its renderer's readiness for its first
presentation, including after recovery or a tab change; the startup background
must not replace its rendered artwork. Painting
waits for the required resources; showing the first frame is not the same as being
ready for a stroke. Native compilation workers and incremental web preparation
implement the same dependency ordering.
Requested thumbnail readback prepares after the document and current brush
dependencies; unused tools do not enter the startup queue.

WebGPU pipeline preparation is asynchronous and shared per recipe and device.
New and resumed canvases await only their presentation and constant-fill dependencies;
document and brush preparation follow through the existing compiler queue.
Snapshot workers prepare the kernels for a capture before encoding its tiles.
Encoding cannot replace a pending Web compilation with a blocking one. Native
compiler and snapshot workers retain their background execution. Unencoded
raster edits also hold later document edits in the ordered input queue.

Use the [testing and performance guide](development/testing.md) to measure frame
cost and input-to-display latency on the target device.

## Files and other host services

Shared document compression and photo codecs use Rust implementations, including
the explicitly selected Rust deflate backend. ICC transforms use Rust too.
External photos opened, placed, pasted or imported as paper are decoded outside
the app process on Linux and Windows. `layer_host::photo_reader` copies
the input to an anonymous file, hands the confined decoder that file plus output
and diagnostic files, and accepts only a package the existing foreign-package
reader validates; it extracts the photo samples and metadata and applies shared
photo policy again. Each host only starts and confines the decoder:

- Linux runs `capy-photo-reader` with no environment or other descriptors. It
  requests termination if its parent dies, then installs an architecture-checked
  seccomp allowlist that excludes every call that opens a path, connects to the
  network or creates processes. Missing confinement fails the import. The parent
  kills and reaps canceled children and stops waiting after 120 seconds.
- Windows runs `capy-photo-reader.exe` in the `CapyCanvas.PhotoReader`
  AppContainer with no capabilities, inheriting only the three files. The parent
  grants that AppContainer read and execute on the helper and its adjacent VC
  runtime; installed packages already allow every AppContainer to run them.

Android and Apple keep the local decoder inside the app sandbox. App-owned stores, generated
caches and bundled assets keep their local readers.
Native workspace storage builds its bundled SQLite; it does not require system
SQLite development packages. Apple builds link the SQLite that ships with macOS
and iPadOS instead, so its file-system checks stay inside Apple's library. GPU drivers and platform
APIs remain host requirements.

Shared code defines file requests, save checkpoints and close decisions. The host
opens pickers, reads or writes bytes and reports completion. Package decoding and
encoding belong off the input path. An incoming document is validated before it
replaces the live one; a failed or cancelled save must not mark a document clean.

The [document guide](internals/documents.md) explains this contract. Platform
storage APIs differ, so a shared request does not by itself establish that every
client implements the corresponding UI or provides the same storage guarantees.

## Package layout

Shared code lives in `crates/`, the apps for each platform in `apps/`.

| Package | Responsibility |
| --- | --- |
| [`layer-core`](../crates/layer-core/README.md) | Artwork, undoable edits and `.capy` files. |
| [`layer-engine`](../crates/layer-engine/README.md) | Pen input, brush dynamics and stroke generation. |
| [`layer-ui`](../crates/layer-ui/README.md) | Shared tools, commands, editor state and layout. |
| [`layer-workspace`](../crates/layer-workspace) | Saved workspace layouts. |
| [`layer-color`](../crates/layer-color) | Color profiles and photo codecs. |
| [`layer-text`](../crates/layer-text) | [Text](internals/text.md) shaping, font selection and layout. |
| [`layer-render`](../crates/layer-render/README.md) | Engine-to-renderer contract. |
| [`layer-render-wgpu`](../crates/layer-render-wgpu/README.md) | GPU painting, effects and composition. |
| [`layer-host`](../crates/layer-host/README.md) | Storage, photo decoding and other platform services. |
| [`ctk`](../crates/ctk) | The GPU UI toolkit: components, layout, input and accessibility, with `ctk-scene`, `ctk-render`, `ctk-runtime` and `ctk-loop` beneath it. |
| [`layer-ui-kit`](../crates/layer-ui-kit), [`layer-ui-app`](../crates/layer-ui-app), [`layer-ui-owner`](../crates/layer-ui-owner) | Capy's components, its screens, and the loop that runs the editor behind them. |
| `ctk-wayland`, `ctk-win32`, `ctk-android`, `ctk-apple`, `ctk-web` | One shell per platform: windows, native input and system services. |
| [`layer-bench`](../crates/layer-bench/README.md) | GPU benchmarks and brush previews. |
| [`apps/`](../apps) | `layer-linux-gpu`, `layer-windows-gpu`, `layer-android`, `layer-apple-gpu` and `layer-web-gpu` start the app on each shell. |

## Where to read next

- [Workspace and UI](ui/README.md) follows a command from a control to shared state; the [GPU UI toolkit](ui/toolkit.md) lists the crates.
- [Brushes](internals/brushes.md) follows pen samples through stroke generation.
- [Platform integration](platforms/README.md) describes the native boundaries.
