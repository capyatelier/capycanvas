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

The [index](../README.md#build-test-and-release) lists the guides for testing,
devices and releases, and the [plans in progress](../README.md#work-in-progress).
