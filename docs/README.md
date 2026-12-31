# Technical documentation

[Project introduction](../README.md)

This is the index of every guide in this repository. Help for artists is in the
[website documentation](https://capycanvas.art/docs/).

## Start here

| Guide | What it covers |
| --- | --- |
| [Engineering whitepaper](engineering.md) | The main algorithms, what each one replaced and what it costs. |
| [Architecture](architecture.md) | A pen event followed from the tablet to the screen, and the crates it passes. |
| [layer-core](../crates/layer-core/README.md) · [layer-engine](../crates/layer-engine/README.md) · [layer-render](../crates/layer-render/README.md) · [layer-render-wgpu](../crates/layer-render-wgpu/README.md) · [layer-ui](../crates/layer-ui/README.md) · [layer-host](../crates/layer-host/README.md) | What each shared crate owns. |
| [Developer guide](development/README.md) | Building each client and finding the code to change. |
| [Performance targets](PERFORMANCE_TARGETS.md) | Required frame rates for each hardware tier, and the latest results. |

## Engines

One page owns the design of each engine.

### Memory and files

| Engine | What its page explains |
| --- | --- |
| [Tile storage and memory](internals/memory.md) | How tiles move between GPU, RAM and disk, and what happens when memory runs out. |
| [Stored pixels](internals/rendering.md#stored-pixels-and-the-viewport) | Layer pages, formats, layer extents and merges. |
| [Display composition](rendering/display-composition.md) | Contracts for the viewport window, previews, the Navigator and refinement. |
| [Documents and undo](internals/documents.md) | What a drawing records, and how edits and history share it. |
| [Saving and history](internals/saving.md) | Checkpoints that survive a crash halfway through a write, undo by swapping, and the `.capy` file. |
| [Session recovery](internals/session-recovery.md) | What a session keeps, who owns it, and how each platform restores it. |
| [Layered files](internals/layered-files.md) | Reading and writing PSD, TIFF, `.clip` and `.procreate` one layer at a time, and the math that differs: gradients, curves and the white matte. |
| [Layered file mapping](reference/psd-and-clip.md) | How each layer, effect and object maps in both directions. |
| [Gallery](internals/gallery.md) | Noticing outside changes, unfinished folder lists, thumbnails, and flying from a tile to the canvas. |
| [SVG](internals/svg.md) | Which parts stay editable, filter areas, retyping laid-out text, gradients and export. |

### Rendering

| Engine | What its page explains |
| --- | --- |
| [Layer composition](internals/composition.md) | Turning a stack into an expression, two images around the working layer, page names and blend equations. |
| [Filter engine](internals/filters.md) | Fusion, region planning, local tone, pattern filters and pacing. |
| [Filter mathematics](internals/filter-math.md) | The equation of each built-in filter: noise, displacement, edges, dots, tone and color. |
| [Filter definitions](reference/runtime-filters.md) | The format of a filter, its color spaces and its import contract. |
| [Transforms and resampling](internals/transforms.md) | Kernels, splitting large layers, perspective, mesh warp and image objects. |
| [Vector engine](internals/vectors.md) | Curve fitting, tiled coverage, crossings and faces, erasing and held shapes. |
| [Text](internals/text.md) | The text model, how fonts, lines and balloon shapes are worked out, and rules for extending it. |
| [Color](internals/color.md) | Encoded tiles, ICC grids, print proofs, HDR on any screen and the picker's gamut edge. |
| [Photo codecs](internals/portable-color.md) | Formats, the math of HDR gain maps, memory limits and ICC compatibility rules. |
| [Shader startup](internals/shader-startup.md) | What the app waits for, one compile queue, broader stand-in kernels and pipelines saved between runs. |

### Brushes and editing

| Engine | What its page explains |
| --- | --- |
| [Pen input](internals/stroke-input.md) | Committed and replaceable contacts, smoothing, prediction, spacing, tapers and when a frame starts. |
| [Input records](internals/input.md) | What each platform sends: pen history, coordinate transforms and corrected samples. |
| [Prediction controls](reference/instant-stroke-feedback.md) | Settings, platform mappings and acceptance criteria for the preview at the pen. |
| [Brush settings](internals/brushes.md) | Smoothing, tapers and pressure as the brush panel offers them. |
| [Touch gestures](internals/gestures.md) | Telling strokes from gestures, moving the view with two fingers, and ignoring a palm. |
| [Paper](internals/paper.md) | Surfaces from programs, tiles without a seam, the bake, what a brush reads and lighting the sheet. |
| [Dry media](internals/dry-media.md) | Pencil, charcoal and chalk: contact with the paper, an exact swept integral and passes over the same grain. |
| [Stamp brushes](internals/stamps.md) | Buildup order, tile binning, stroke buffers and the coarse grid. |
| [Blending and mixing](internals/blending.md) | Six contacts in one read, paint carried on the tip, exchange by distance and pigment mixing. |
| [Watercolor](internals/watercolor.md) | Two coupled solvers, pinned edges, pigment flux and exact brush totals. |
| [Pigment and wetness](reference/painterly-paint-state.md) | Paint load, brush settings and what a layer saves. |
| [Brush import](internals/brush-import.md) | Converting units, curves, textures and second tips, and reading untrusted files. |
| [Rulers and symmetry](internals/rulers.md) | Choosing a line, curved guides, copies that meet, and perspective grids. |
| [Healing and cloning](internals/healing.md) | The membrane, its fixed-pass solver, source search and stroke-start copies. |
| [Liquify](internals/liquify.md) | One composed map over the starting image, each mode as an equation, and dabs that never fold it. |
| [Fills and selections](internals/selections.md) | Region labeling, gap closing, Refine Edge, edge snapping and stored coverage. |
| [Object selection](internals/object-selection.md) | The network behind Paint selection layer by layer, choosing a view, the exact edge and the losses. Its [training guide](../tools/selection-model/README.md) has the scripts and scores. |

### Interface

| Engine | What its page explains |
| --- | --- |
| [ctk](ui/toolkit.md) | Retained components, motion without layout, frame pacing and damage. |
| [Glass and corners](ui/glass.md) | A wide blur from three small passes, reusing it during a pan, the contrast curve and superellipse corners. |
| [Docking and window controls](ui/shared-ui.md#docking) | Panel layout shared by every platform. |
| [Platform shells](platforms/README.md) | What each operating system must provide. |

## Data formats and contracts

| Reference | What it defines |
| --- | --- |
| [`.capy` package](reference/capy-package.md) | Records, resources and what an older app does with newer data. |
| [Text format](development/text-format-spec.md) | The bytes of saved text, field by field. |
| [Authored model](reference/authored-model.md) | The typed objects the editor and the file format share. |
| [Saving and captures](reference/project-format.md) | What each kind of save includes. |
| [Brush recipe](reference/brush-recipe.md) | Every brush setting, its range and its default. |
| [Paper layer and library](development/paper.md) | Its controls, drawing resolution, the paper library and saved data. |
| [Texture programs](development/texture-programs.md) | The operators and parameters that make each paper. |
| [Liquify contract](reference/liquify.md) | Session and history rules, input behavior and acceptance criteria. |
| [GPU brush stages](reference/gpu-brush-engine.md) | Read and write rules for brushes that depend on the canvas, and Dither's stored state. |
| [Shader readiness](internals/shared-shader-readiness.md) | What each feature must prepare before it draws, and what hosts must do. |
| [Contact brushes](internals/contact-brush-engine.md) | Preset values, pen-down, previews and shader variants of dry brushes and nibs. |
| [Dab layout and raster rules](brush-renderer.md) | The record a dab passes to the GPU. |
| [Photo adjustments](reference/photo-adjustments.md) | The equations behind each adjustment. |
| [Tonal selections](internals/tonal-performance.md) | How large luminance masks are stored. |
| [Binary payloads](internals/binary-payloads.md) | Which data may never be serialized as JSON. |
| [File locations](internals/storage.md) | Where each platform keeps drawings, settings and caches. |
| [Workspace ownership](internals/workspace-ownership.md) | Locks that keep two windows from writing one workspace. |

## Interface behavior

Start with the [UI rules](ui/README.md).

| Area | Guides |
| --- | --- |
| Workspace | [shared UI](ui/shared-ui.md), [default workspaces](ui/default-workspaces.md), [panel customization](ui/panel-customization.md), [title bar](ui/window-bar.md), [drawing tabs](ui/document-tabs.md), [stacked columns](ui/stacked-columns.md), [compact toolbar edges](ui/compact-toolbar-edges.md) |
| Controls | [toolbar components](ui/toolbar-components.md), [tool bubbles](ui/tool-bubbles.md), [drag and reorder](ui/drag-and-reorder.md), [numeric controls](ui/numeric-controls.md), [command search](ui/command-search.md) |
| Canvas | [canvas action bar](ui/canvas-action-bar.md), [selections](ui/selections.md), [selection tools](ui/selection-tools.md), [tonal range](ui/tonal-selection.md), [object layers](ui/image-objects.md), [vector layers](ui/vector-layers.md), [copy and paste](ui/clipboard.md) |
| Drawings | [new drawing](ui/new-drawing.md), [open and import](ui/open-and-import.md), [image commands](ui/image-commands.md) |
| Brush and pen | [brush settings](ui/brush-settings.md), [pen pressure](ui/pen-pressure.md), [pen tilt](ui/pen-tilt.md) |
| Color | [color picker](ui/color-picker.md), [color palettes](ui/color-palettes.md), [color management](ui/color-management.md) |
| App | [settings](ui/settings.md), [theme colors](ui/theme-colors.md), [panel transparency](ui/panel-transparency.md), [squircle corners](ui/squircle-corners.md), [localization](ui/localization.md), [icons](../assets/icons/README.md) |

## Performance

| Guide | What it covers |
| --- | --- |
| [Top](performance/top-tier.md) · [High](performance/high-tier.md) · [Mid](performance/mid-tier.md) · [Low](performance/low-tier.md) | Results for each hardware tier. |
| [Tier hardware](performance/hardware.md) | The devices that define the tiers. |
| [Brush classes](performance/brush-classes.md) | The size each brush is guaranteed to run at. |
| [Responsiveness](performance/responsiveness.md) | Latency limits for single actions. |
| [Measuring](performance/measuring.md) | What counts as a frame and how to record one. |
| [Known gaps](performance/known-gaps.md) | Where a target is missed or unmeasured. |
| [Log](performance/log.md) | Earlier measurements. |
| [GPU benchmark workloads](development/gpu-raster-benchmarks.md) | Offscreen workloads for comparing revisions. |

## Build, test and release

| Guide | What it covers |
| --- | --- |
| [Linux](development/linux.md) · [Web](development/web.md) · [Android](development/android.md) · [Apple](development/apple.md) · [Windows](development/windows.md) | Building and running each client. |
| [Environment](development/environment.md) | Worktrees, build profiles, ports and variables on a shared machine. |
| [Devices](development/devices.md) · [Windows VM](development/windows-vm.md) | Test hardware and how to reserve it. |
| [Testing](development/testing.md) | Which checks each kind of change needs. |
| [Screenshot comparison](../tools/visual/README.md) | Comparing the native clients at one viewport and scale. |
| [Stroke recording](development/stroke-recording.md) | Recording pen input and replaying it. |
| [Writing](development/writing.md) · [Commits](COMMIT_GUIDE.md) | Rules for docs, UI text and commit messages. |
| [Publication](development/publication.md) · [Releasing](development/releasing.md) | Licenses, versions, signing and store submissions. |
| [Branding](../BRANDING.md) · [Security](../SECURITY.md) · [Third-party notices](../THIRD_PARTY_NOTICES.md) | Project policies. |
| [Web packaging](development/web-packaging.md) · [Store screenshots](development/store-screenshots.md) | The installable web app and the capture helpers. |

## Work in progress

Plans describe work that may not exist yet.

| Plan | What it proposes |
| --- | --- |
| [GPU fallbacks](development/gpu-fallbacks.md) | A fallback for each optional GPU feature the app still requires. |
| [Memory architecture](development/memory-architecture.md) | RAM and VRAM in proportion to the view. |
| [File format and authored graph](development/capy-format.md) | One graph behind layers and nodes. |
| [Phone layout](development/phone-layout.md) · [iPhone](development/phone-layout-iphone.md) | The interface for windows under 480 px on the short side. |
| [Illustration filters](development/illustration-filters-proposal.md) | Missing filters, their controls and GPU approaches. |
| [Vector editing](development/vector-roadmap.md) | What remains of vector drawing and SVG editing. |
| [Brush import parity](development/brush-import-parity.md) | Making imported brushes paint as they did in their own app. |
| [PSD and Clip Studio parity](development/psd-clip-parity.md) | Making layered files open as they looked. |
| [Photo editing](development/photo-editing-roadmap.md) | Deferred photo features. |

## Design history

[History](history/README.md) keeps research and past design decisions. A history
page was true when it was written. The guides above describe the app as it is.
