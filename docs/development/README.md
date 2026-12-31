# Developer guide

[Technical documentation](../README.md)

Start by building one client. Shared Rust changes can usually be developed with
that client and focused crate tests; you do not need every platform SDK. Read the
[architecture guide](../architecture.md) before choosing where to make a change,
and follow the rules in [`AGENTS.md`](../../AGENTS.md) and the
[commit guide](../COMMIT_GUIDE.md).

## Build a client

Run commands from the repository root unless a guide says otherwise. Use Rust
1.101.0 or newer; the workspace uses Rust 2024. Pass `--locked` and keep
`Cargo.lock` intact.

| Platform | Guide |
| --- | --- |
| Linux | [The ctk app on Wayland and Vulkan](linux.md). The primary UI development client. |
| Web | [WebAssembly and WebGPU](web.md), with [static/PWA packaging](web-packaging.md). |
| Android | [Android SDK/NDK, a Kotlin activity and Rust](android.md). |
| macOS, iPadOS and iOS | [Xcode and the ctk app](apple.md). |
| Windows | `cargo run --locked --profile dev-perf -p layer-windows-gpu` builds and runs the client. See [Windows setup](windows.md), or [a VM from Linux](windows-vm.md). |

Painting requires a hardware GPU. Building code or running model tests does not
show that a machine can run the canvas, and a workspace-wide build is not a
substitute for the platform build scripts.

## Find the right place to change

| Change | Start here |
| --- | --- |
| Layer semantics, edit history or saved drawing data | [Documents and edits](../internals/documents.md), [session recovery](../internals/session-recovery.md), then `layer-core`. |
| Stroke placement, pressure or brush dynamics | [Brushes](../internals/brushes.md), then `layer-engine`. |
| Pixel operations, blend behaviour or GPU performance | [Rendering](../internals/rendering.md), then `layer-render-wgpu`. |
| Tools, commands, docking or customization | [Workspace and UI](../ui/README.md), then `layer-ui`, `layer-ui-app` and `layer-ui-kit`. |
| UI languages or message catalogs | [Localization](../ui/localization.md), then `layer-ui`. |
| Preferences or shortcut rules | [Settings](../ui/settings.md), then the shared definitions. |
| A control, its states or its motion | The [GPU UI toolkit](../ui/toolkit.md), then `ctk` and `layer-ui-kit`. |
| Input collection, surfaces, file pickers or other operating-system services | [Platform integration](../platforms/README.md), then the `ctk-*` shell. |
| A built-in filter | The [JSON/WGSL contract](../reference/runtime-filters.md). |

New UI is written once, in the ctk crates, and appears on every client. The
[parity audits](../ui/toolkit.md#parity-audits) pin it to the GTK app it
replaced.

## Working here

| Guide | Covers |
| --- | --- |
| [Environment](environment.md) | Worktrees, build directories, build profiles, test state, ports and environment variables on a shared machine. |
| [Devices](devices.md) | The test tablets and how to reserve them, the Windows VMs and PC, Apple hardware. |
| [Testing](testing.md) | Which checks to run for each kind of change, and known failures on `main`. |
| [Writing](writing.md) | Where docs belong, their style, UI text and handoffs. |
| [Publication](publication.md) | Licensing, dependencies and distribution checks. |
| [Releasing](releasing.md) | Versions, signing, store submissions, website deployment and handling private publishing information. |
| [GPU benchmark workloads](gpu-raster-benchmarks.md) | Offscreen GPU workloads for comparing revisions. |
| [Stroke recording](stroke-recording.md) | Recording tablet input, replaying it for predictor comparisons, and filming strokes or the whole app. |

## Work in progress

- [GPU capability fallbacks](gpu-fallbacks.md) gives every optional GPU feature
  that is currently a hard requirement a fallback, and records which devices
  lack each one.
- [Illustration filters proposal](illustration-filters-proposal.md) defines the
  filter gaps, artist controls, researched GPU approaches, package extensions and
  coordination with the object-layer design.
- [Paper](paper.md) defines the Paper layer, the drawing resolution model, how
  brushes read paper, the paper library and saved data.
- [Texture programs](texture-programs.md) defines the WGSL language for paper
  surfaces, its bake and the programs behind the built-in papers.
- [Saved-state rules](../ui/settings.md#saving-and-loading),
  [version copies](../internals/storage.md#workspace-version-copies) and
  [release fixtures](testing.md#saved-data-compatibility) cover saved data across upgrades.
- [Phone layout](phone-layout.md) defines the phone presentation for windows
  under 480 px on their short side: the floating tile grid with workspace
  swiping, edge sliders, floating sheets, the ☰ menu sheet, edge Back, screen
  rotation lock and drawing with a finger.
- [iPhone phone layout](phone-layout-iphone.md) sets the acceptance bar and
  host integration rules for presenting the phone layout on iPhone and narrow
  iPad windows.
- [Memory architecture](memory-architecture.md) keeps RAM and VRAM proportional
  to the view instead of the document: one process-wide memory budget with a
  Memory limit setting, a disk-backed session store, edit-ready residency, a
  per-frame work arbiter and composition pivoted on the edit target.
- [Vector editing roadmap](vector-roadmap.md) lists what remains of vector
  drawing for painters and the production SVG editing milestone.
- [Text format](text-format-spec.md) defines how drawings save text. Read the
  [text guide](../internals/text.md) first: it introduces the data model and has the
  reviewed designs for extending it.
- [PSD and Clip Studio parity roadmap](psd-clip-parity.md) lists what still
  looks or edits differently after importing Photoshop and Clip Studio files,
  and after exporting to PSD.
- [Brush import parity roadmap](brush-import-parity.md) lists what paints
  differently after importing Photoshop, Clip Studio and Procreate brushes.
- [Photo editing roadmap](photo-editing-roadmap.md) collects deferred inspection,
  presets, export, masking, retouching and host qualification work. Current
  measurements and remaining targets belong in the
  [performance tier tables](../PERFORMANCE_TARGETS.md).
