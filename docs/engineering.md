# Building the Capy Canvas engine

[Technical documentation](README.md) · [Project introduction](../README.md)

We wanted a painting engine that could keep up with large brushes, wet paint and
layered drawings on a tablet. The ambition is 120 frames per second and beyond.
It also has to run on Linux, Windows, Apple devices, Android and in a browser.
That combination shaped the design: shared Rust for the editor, and shaders built
on `wgpu` for the brushes, layers, effects and interface.

This whitepaper explains the four parts shown in the README. The linked guides
have the details, and the [performance results](PERFORMANCE_TARGETS.md#where-we-stand)
show what's fast and what still isn't.

## Tiled memory model

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/engine/memory-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/engine/memory-light.svg">
    <img src="assets/engine/memory-light.svg" width="880" alt="Tiles on screen are in VRAM, nearby tiles are in RAM, and the rest of the image and its undo history are on disk.">
  </picture>
</p>

A drawing can have hundreds of layers, many holding just a few marks. Reserving a
full-canvas image for every layer would spend most of the memory on empty space.
Paint lives in 256 × 256 pixel tiles instead, and a layer only gets tiles where
something is painted.

Open a gigapixel image and only the tiles in view go to the GPU. Worker threads
decode them, starting nearest the center of the view. The rest stay in RAM or on
disk until you pan to them. Zoomed out, the renderer can compose the drawing at
the size it's shown instead of at full size.

When the GPU runs short of room, something has to go. A tile that can be copied
straight back is cheap to lose. A tile that took a whole stack of layers to
compute isn't. The renderer weighs the work of rebuilding each tile against the
memory it frees, and keeps the expensive ones longest.

Undo works on the same tiles. A stroke saves the tiles it changed and shares the
rest with the current drawing. Older history moves to disk. Because edited tiles
are saved outside the GPU, the drawing and its undo history survive a driver
reset.

On a tablet the CPU and GPU share one pool of memory, so the app keeps one budget
for both. A desktop graphics card has its own memory and gets a budget of its
own. Budgets follow how much memory is free. Shared memory doesn't make copies
free, though: a redundant one still costs space and bandwidth.

More: [stored pixels and the viewport](internals/rendering.md#stored-pixels-and-the-viewport),
[GPU resources](internals/rendering.md#gpu-resources-and-unified-memory) and
[storage](internals/storage.md).

## Fused shader pipeline

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/engine/pipeline-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/engine/pipeline-light.svg">
    <img src="assets/engine/pipeline-light.svg" width="880" alt="Pen samples become dabs on the CPU. The GPU paints the touched tiles, blends them between the layers above and below, and draws the screen.">
  </picture>
</p>

Every edit says which tiles it changed, and only those tiles are composed again.
While you paint on a layer, the layers below it are kept as one combined image
and the layers above it as another. When the blend modes allow it, a stroke only
has to blend three images, however many layers there are.

Filters save work differently. Levels, Curves and Color Balance each need only
the pixel they are changing, so a chain of them can run in one shader. Each one
hands its result to the next, along with its mask and opacity, and the image is
written once at the end. Moving a slider changes a number the shader reads.
Nothing is recompiled.

A blur breaks the chain. It needs neighboring pixels, so the image before it has
to be written out first, and the renderer works backward to find how much extra
input to prepare. Filters that need the whole image cost more again.

The canvas stays on the GPU from the brush to the screen. Changed tiles are copied
back for undo and saving, and exports, thumbnails and color samples have their
own requests. Compression runs on workers. Panning and zooming don't copy the
canvas to the CPU.

More: [incremental composition](internals/rendering.md#incremental-composition),
[filters](internals/rendering.md#filters) and
[shader fusion](internals/rendering.md#shader-fusion-and-intermediate-images).

## Brush engine

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/engine/brush-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/engine/brush-light.svg">
    <img src="assets/engine/brush-light.svg" width="880" alt="The equations for dry contact in three steps, and the two linked grids of the watercolor simulation.">
  </picture>
</p>

A small brush can stamp pixels on the CPU without much trouble. A brush thousands
of pixels wide changes the cost. Add color pickup or wet paint and each mark
depends on the image left by the previous one. Moving that image between the CPU
and GPU during the stroke would spend time transferring pixels we already have.
So the CPU reads the pen and places the brush, and shaders do everything that
touches a pixel.

**Pencils and chalk** press into paper that stays still. Pressure decides how far
the tip reaches into the grain, and tilt changes the shape that touches it. The
shader adds up the contact along the whole path under the tip, so there are no
stamps to see. Going over the same area again deepens the same grain.

**Stamp brushes** repeat a textured tip along the stroke. The GPU sorts the stamps
into small screen tiles so each pixel only tests the ones near it, and runs a
shader built for just the features that brush uses. Zoomed out, stamps are drawn
at a lower resolution when the error is too small to see.

**Oils, acrylics and gouache** carry paint. The tip holds a small image of its
load, so one side can pick up blue while the other stays yellow. The Pigment
setting mixes colors by how they absorb and scatter light, so blue and yellow
make green.

**Watercolor** runs on two grids. A coarse one solves how the water moves when the
brush pushes it. A fine one is the paper: water spreads from cell to cell, and
pigment settles, lifts and gathers at the drying edge. Only wet tiles run, and
measured GPU time sets how much runs in each frame. The wash keeps moving after
you lift the pen. Starting another stroke records the wash as it looks at that
moment, so Undo has an exact place to return to.

While you draw, temporary marks run ahead of the last real pen sample. Real input
replaces them, and they never become part of the drawing.

More: [brushes](internals/brushes.md),
[dry contact](internals/contact-brush-engine.md#dry-media) and
[wet paint](reference/painterly-paint-state.md).

## ctk

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/engine/ctk-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/engine/ctk-light.svg">
    <img src="assets/engine/ctk-light.svg" width="880" alt="Input goes to the interface or the canvas. The artwork, its blur, the glass and the controls meet in one render pass.">
  </picture>
</p>

We wanted the same app everywhere without building it five times. The tools,
document rules, undo history and interface are shared Rust. `ctk`, our own
toolkit, draws every control with shaders. Each platform adds a thin shell for
windows, input and system services:

| Platform | Shell | Graphics |
| --- | --- | --- |
| Linux | `ctk-wayland` | Vulkan on Wayland |
| Windows | `ctk-win32` | Direct3D 12 |
| Android | `ctk-android` | Vulkan |
| macOS, iPadOS and iOS | `ctk-apple` | Metal |
| Web | `ctk-web` | WebGPU |

Drawing our own controls lets the canvas and the interface share one final render
pass. A panel and the artwork behind it always belong to the same frame.

It also makes see-through panels readable. White text over a bright sky
disappears, and blurring the sky doesn't bring it back. Contrast glass checks how
bright the artwork is behind each pixel. Dark areas stay as they are. Bright ones
are toned down until the text reads. While you pan, the blurred copy moves with
the canvas instead of being computed again.

In the native apps, scrolling and panel animation run on their own thread, and
file work stays off the input path. The web app has to share the browser's event
loop. Pen history, prediction and timing also differ by platform, so we measure
latency on each device.

More: [the toolkit](ui/toolkit.md), [panel transparency](ui/panel-transparency.md),
[platform integration](platforms/README.md) and
[how a pen event becomes a frame](architecture.md#from-a-pen-event-to-a-frame).

## Color and files

SDR drawings blend in Perceptual or Linear light, and HDR drawings use Linear
light. Mixing brushes choose separately between Oklab, Pigment, Linear light and
Gamma-encoded RGB. HDR drawings also save an SDR version that controls how they
look on ordinary screens. See [blend space](internals/rendering.md#blend-space).

A `.capy` file holds the layers, masks, effect settings, source images and color
profiles. It leaves out undo history, workspace settings and anything the GPU can
compute again. See the [package contract](reference/capy-package.md).

## What we measure

Fast shaders alone don't tell us what drawing feels like. Input can wait in a
queue, a UI update can block, or finished canvas updates can arrive unevenly. We
measure moving frames, the gaps between them and input response on real tablets,
alongside GPU cost. Several workloads still miss their targets, and the
[performance results](PERFORMANCE_TARGETS.md#where-we-stand) list them.

To change something, start with the
[developer guide](development/README.md#find-the-right-place-to-change).
