# Shader startup

[Editor internals](README.md)

The blenders alone are 420 compute pipelines in 210 shader modules, before any
other brush, filter or layer. Building them all at launch would take too long, and
building one when a stroke first needs it would stall the stroke. This page covers
which pipelines the app waits for, how the rest compile without getting in the way
of drawing, and what a restart has to repeat.

A pipeline is declared as a recipe: a closure that can build it and a slot for the
result. Clones of a recipe share the slot, and a declaration costs nothing until
something asks for the pipeline.

## Two gates

<p align="center"><img src="../assets/engine/shader-startup-gates.svg" width="880" alt="Pipelines compile in the order drawing, glass, brush, edits, saving, eraser, next tool. The launch cover lifts after glass. A pen contact that starts before the brush and edit pipelines are ready is held, and painted once they are."></p>

Showing a drawing and painting on it need different pipelines, so each has its own
gate:

- **Cover lifts.** The drawing's own pipelines are ready: its kinds of layer, its
  filter chains, the reduced levels for the screen and the paper lighting. So are
  the window's: the viewport, the cursor and the blur behind glass panels. A
  drawing without vector layers doesn't wait for vector pipelines.
- **Brush ready.** The selected brush's stroke and prediction kernels, its tip
  masks and its paper textures are ready, and so are the kernels that convert a
  finished stroke to the document's pixel format.

The cover used to wait for both. Now the canvas can be panned and zoomed while the
brush compiles. A pen contact that starts in that time is held whole, up to
131,072 samples, along with the drawing and camera it began with. A tool or brush
change made after it queues behind it. When the gate opens, the held samples go
through the normal stroke path in order.

What has to be ready is described by two keys, one for the document and one for
the brush. They hold only facts that select a pipeline. The document's has its
color space, whether it has a selection, a mask, or vector layers, and the filters
in each chain. The brush's has its blend mode, kind of contact and whether its tip
can reach 8 px. Painting, changing color and moving a slider within the same
variant leave both keys equal, and nothing is prepared again.

Every later frame has the same guard. It lists the pipelines its layers and dabs
will bind, and if one is missing the frame isn't encoded. Its input stays queued
and the previous picture stays up. The frame records which recipes it lacks and
sleeps until they finish. Trying again every frame made up to hundreds of attempts
in a row, on the thread that also presents the interface.

## One queue, seven classes

<p align="center"><img src="../assets/engine/shader-startup-queue.svg" width="880" alt="A timeline of compiles on a machine with eight threads. Three required compiles run side by side. Optional ones run one at a time after them, stop during a stroke, and resume 200 ms and one second after it. When another brush is chosen, its compiles start while an optional one is still running."></p>

All compiles go through one queue per GPU device. A request carries a class:

| Class | Work | Starts |
| --- | --- | --- |
| Required | The drawing and the window | At once |
| Startup brush | The selected brush | At once |
| Validation | Kernels that convert finished strokes | At once |
| Ordered | What a saved picture needs, watercolor's solver for small brushes | When nothing above is left |
| Visible | The pen's eraser end, the navigator's overview | After 200 ms without input |
| Anticipated | What the current tool or selection leads to next | After 1 s without input |
| Background | Other tip sizes, toolbar brushes, Transform, fills, vectors | After 1 s without input |

The next job is the minimum of (class, sequence number), which is first come, first
served within a class. A recipe has one entry however many callers want it, and a
more urgent request moves that entry up.

With *p* hardware threads, *w* = clamp(⌈3*p*/8⌉, 1, 6) of the first three classes
compile at once. On iOS *w* is at most 2, because the Metal compiler service on an
A10X iPad crashed during background compiles. The other four classes run one at a
time, and only when nothing from the first three is queued or running.

A call into a driver's compiler can't be interrupted. Native builds therefore have
*w* + 1 threads, and a required compile never waits for an optional one to return.
This is the overlap after 3 s in the figure.

Quiet time counts from the last input or the last required compile. A stroke, an
open gesture and queued edits all hold back the last three classes. Anticipated
and Background also wait until the canvas has no frame left to draw, so a playing
filter holds them back too.

Watercolor needs up to 76 simulation kernels before its first stroke. They are
queued with the longest compile first, which is the longest-processing-time rule
for parallel machines. A long one at the end of the list would run alone while the
other threads had nothing to do.

Choosing another brush advances a generation number. Queued compiles that belong
to the old one are dropped, and those already running finish and are kept.

Native builds retry a pipeline that fails with an internal or out-of-memory error
after 2, 4 and 8 s. A validation error is final. A failed pipeline disables only the
feature that needs it: a stroke with that brush is refused with a notice, and
everything else keeps compiling.

Exiting during a compile needs care on NVIDIA. Its driver unloads its SPIR-V
compiler in a process exit handler, while a worker may still be running inside it.
Exit handlers run in reverse order of registration, so the queue registers its own
after the driver has loaded, and joins the workers there.

### In a browser

Pipelines are created with WebGPU's asynchronous calls. The synchronous ones block
Chrome's GPU process and the page's frame callbacks. Even so, a burst of
asynchronous compiles delays the picture, because WebKit holds a frame back until
every pipeline in flight is ready.

One compile starts per presented frame, and only after a frame that followed the
request. Tapping a brush shows it selected before its first compile can hold
anything back. When there is nothing to present, compiles run one at a time, and
two required ones at a time after 1 s without a new frame and 200 ms without input.
A hidden page isn't paced.

At most *w* are in flight, with *p* from `navigator.hardwareConcurrency`. With 16,
four of the largest brush kernels compiled side by side on a Mali tablet, and
Chrome's GPU process crashed close to the 65,530 memory mappings Linux allows it.
Each slot refills as soon as its compile finishes. Waiting for a batch would make
every batch as slow as its slowest member.

## Drawing with a broader kernel

<p align="center"><img src="../assets/engine/shader-startup-variants.svg" width="880" alt="Batches of dabs differ in tip size and in whether they contain a stroke end. One kernel with code for both draws all four cases. Two kernels split them by tip size. Four kernels give each case its own."></p>

A variant is assembled as WGSL source, and the features it doesn't use are left out
of the text. Branching on a constant isn't enough: Naga still passes every function
the branch calls to the driver's compiler.

Kernels for grained [dry media](dry-media.md) vary with the brush's settings and
with the batch of dabs. A batch needs finer edge filtering if the short radius of a
tip is under 8 px, and closing code if it contains an end of the stroke. That makes
four exact kernels, and a brush that waited for all four would wait for code its
first stroke may not run. It waits for one per tip size it can reach, with the
closing code always included. The largest radius comes from the brush's size range,
tilt, jitter and pen curves. A round pencil that stays below 8 px needs one kernel,
and a larger one needs two. Both counts double when color can vary between dabs,
because batches of a single color have a shorter kernel.

```text
exact   the features this batch needs
class   exact + ends, and fine only if a tip is under 8 px
all     exact + ends + fine
```

Each dispatch takes the first of the three that is ready. The missing exact kernels
compile in the Background class, and a stroke can switch to them partway, since the
code they leave out does nothing for the batch. Until then the batch pays for
instructions it doesn't use.

No dry kernel has every contact feature. One used to catch every mix of
settings that wasn't on a prepared list, and Metal's compiler on the A10X iPad
couldn't build it. Texture, blots, streaks, running out and square tips alone give
576 mixes. A kernel is now declared the first time a brush uses its mix, and later
brushes with the same mix share it.

The viewport has two versions as well. The full one draws selection outlines, the
crop shade, soft proof, clipping stripes and the moving split. A frame that shows
none of them asks for the plain version at Anticipated and uses it when it is
ready. The full one draws until then. [Stamp brushes](stamps.md#kernels-per-brush)
and [filter chains](filters.md#what-compiles-and-what-doesnt) choose their variants
by their own rules.

## What a restart repeats

<p align="center"><img src="../assets/engine/shader-startup-saved.svg" width="880" alt="Stages from WGSL to GPU code on Vulkan, Direct3D 12, Metal and WebGPU. The app's file holds GPU code on Vulkan and DXIL on Direct3D 12. Metal and browsers keep their own caches. Below, the file layout for Direct3D 12."></p>

No compiled shader ships with the app, only WGSL. In the figure, orange steps run
again after a restart and dashed ones become lookups. Solid blue is in the app's own
file. Light blue is in a cache that the operating system or the browser keeps.

Vulkan can export its pipeline cache, which holds GPU code. Direct3D 12 support in
wgpu has no such cache, so the vendored copy adds one that stores the bytecode from
the HLSL compiler. The driver still has to translate it. A record's key is a
128-bit hash of the generated HLSL, the entry point, the stage and the shader
model.

```text
name     pipelines-{backend}-{vendor}-{device}-{CRC-32 of driver and version}.bin
header   "CAPYPLC1", u64 length, u32 CRC-32, u32 0
wgpu     backend, vendor, device, 16-byte validation key
Vulkan   the driver's cache
D3D12    records of 16-byte key, u32 length, bytecode, in key order
```

A driver update changes the name, and the file for the old driver is deleted at the
next start. Files for other GPUs stay. The app's version isn't in the name: after an
update, unchanged shaders still hit, and only changed ones compile.

wgpu's validation key is the driver version on Vulkan. On Direct3D 12 it is a hash
of the HLSL compiler's version, commit and arguments and the highest shader model.
If it doesn't match, the cache starts empty. A wrong length or checksum deletes the
file, and one malformed bytecode record discards all of them.

The file is read on its own thread while the device is being created. It is written
whenever no queued compile is allowed to start at that moment. Waiting for an empty
queue would never save anything in a drawing with a playing filter, because the
Background class never gets its turn. The new file is synced and renamed over the
old one. Above 64 MiB it is deleted instead, and the next launch starts a new one.

## Shaders a driver can't build

<p align="center"><img src="../assets/engine/shader-startup-drivers.svg" width="880" alt="With a &amp;&amp; b &amp;&amp; c in front of a return, each condition branches to its own copy of the rest of the shader. With a &amp; b &amp; c there is one test and one copy."></p>

Valid WGSL can crash a driver's compiler or keep it busy forever. The viewport
shader returns early for simple pixels, behind long rows of conditions. `&&` stops
at the first false operand, so each operand is a branch, and Metal's compiler on the
A10X copied the rest of the shader into every one. A row of *n* conditions gives *n*
copies, each with the later early returns still inside it, and the compiler ran out
of memory. With `&` there is one branch. All operands are evaluated, which costs
little here because they compare a few numbers from the frame's settings.

Rules for other compilers:

| Compiler | What it can't handle | What the shaders do |
| --- | --- | --- |
| Adreno 640 and 650, Vulkan | Indexing a lane of a `vec4` in a buffer: lanes 1 to 3 return lane 0 | Load the vector, then select the lane |
| Adreno 640 | One resolve shader with several ways to finish a stroke | One program per way |
| Adreno X1, Direct3D 12 | `select` between two `select`s of the same constants | One `select` on the combined condition |
| Mali, r51 | A struct with a `bool` returned inside a loop | Pack flags in a `u32` |
| Mali-G715, r54p3 | `textureLoad` on a texture passed as an argument | Copy the function for each texture it is called with |
| Intel UHD 620, Direct3D 12 | Three nested loops when laying wet paint | At most two |
| WebKit | A value for an `override` the entry point never reads | Pass only constants the entry point uses |

The Mali-G715 rule is applied by the vendored wgpu to every shader, on Arm's driver
only. The others shape the shaders themselves, on every GPU. A helper in another
file can break one, so most are checked on Naga's parsed form of the assembled
modules.

Direct3D 12 on Intel had a cost that isn't in any shader. wgpu creates three
command signatures for indirect calls with every pipeline layout, and Intel's
driver compiles a shader for each. The vendored copy creates a signature at the
first indirect call that needs it.

A driver that hangs reports no error. Once the drawing is on screen, a shader's name
goes to the run log before the driver sees it. A wait for the GPU that passes 1 s
also logs the shaders in the unfinished submissions, up to the last 16.

## Where the code is

| Part | Files |
| --- | --- |
| Recipes | [deferred.rs](../../crates/layer-render-wgpu/src/deferred.rs) |
| Gates, keys, compile order | [startup.rs](../../crates/layer-render-wgpu/src/startup.rs), [render_thread.rs](../../crates/layer-canvas-host/src/render_thread.rs) |
| Held contacts | [deferred_edits.rs](../../crates/layer-ui/src/deferred_edits.rs) |
| Queue, native threads, browser pacing | [compile/](../../crates/layer-render-wgpu/src/compile/) |
| Dry kernels and their fallback | [dry_material.rs](../../crates/layer-render-wgpu/src/dry_material.rs) |
| Blender kernels | [destination_material.rs](../../crates/layer-render-wgpu/src/destination_material.rs) |
| Viewport variants | [present.rs](../../crates/layer-render-wgpu/src/present.rs), [present.wgsl](../../crates/layer-render-wgpu/src/present.wgsl) |
| Saved pipelines | [saved_pipelines.rs](../../crates/layer-render-wgpu/src/saved_pipelines.rs), [wgpu patches](../../vendor/README.md#wgpu-platform-fixes) |
| Compiler limits | [shader_limits.rs](../../crates/layer-render-wgpu/src/shader_limits.rs), [handle_arguments.rs](../../vendor/wgpu-hal/src/vulkan/handle_arguments.rs) |
| Run log names | [shader_trail.rs](../../crates/layer-render-wgpu/src/shader_trail.rs) |
