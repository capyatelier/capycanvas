# Platform integration

[Technical documentation](../README.md) · [Architecture](../architecture.md)

A platform shell connects the [GPU UI toolkit](../ui/toolkit.md) to an operating
system: a window, input, a GPU surface and system services. An app crate under
`apps/` starts the Capy application on one shell. Every client draws its
interface and canvas with the same Rust code, so a screen or behaviour written
once appears on every client. What differs is the operating-system integration
and how much of it each shell has been qualified on.

## Clients

| Client | Shell | App | Surfaces and services | Setup |
| --- | --- | --- | --- | --- |
| Linux | `ctk-wayland` | `apps/layer-linux-gpu` | Wayland and Vulkan; portals for pickers and settings. | [Linux](../development/linux.md) |
| Windows | `ctk-win32` | `apps/layer-windows-gpu` | Win32 windows with DirectComposition; D3D12 through wgpu. | [Windows](../development/windows.md) |
| Android | `ctk-android` | `apps/layer-android-gpu`, with the Kotlin activity in `apps/layer-android/gpu` | Vulkan in `SurfaceView`s. | [Android](../development/android.md) |
| Web | `ctk-web` | `apps/layer-web-gpu` | WebAssembly and WebGPU in a canvas. | [Web](../development/web.md) |
| macOS, iPadOS and iOS | `ctk-apple` | `apps/layer-apple-gpu` | AppKit and UIKit windows; Metal in a `CAMetalLayer`. | [Apple](../development/apple.md) |

## Shell and shared code

A shell owns what only the operating system can do:

- windows, surface creation, resize, scale, lifecycle and presentation timing;
- native input: it collects samples promptly, normalizes their units and
  timestamps, preserves chronological history and marks predictions and
  corrections ([input and stroke feedback](../internals/input.md));
- text input, clipboard, drag and drop, file pickers, system settings and the
  accessibility transport, through the `ctk-runtime` traits (`RuntimePlatform`,
  `CompositorPlatform`, `PlatformServices`, `AccessibilityPlatform`).

Layout, hit testing, focus, gesture claims, command availability, copy and
every other policy live in `ctk`, `layer-ui-kit`, `layer-ui-app` and `layer-ui`,
so no shell implements them. A shell never names the app; the app crate passes
its policy in. The layering test enforces this
([guards](../ui/toolkit.md#guards)).

A defect that one shell reveals is fixed where it lives, with a window-free test
on `ctk-headless` or `layer-ui-driver`. A shell change is limited to the native
facts: pen, touch, IME, lifecycle, surface loss and the operating system's own
dialogs, which need a check on the real host
([testing](../development/testing.md#ui-and-input)).

## Surfaces and timing

Each shell owns surface creation, resize, scale, lifecycle and presentation.
Shells report lifecycle changes as `RouterInput::Lifecycle`, so the router ends
every held contact when the app stops being active.
The shared renderer draws the canvas using the device selected for that surface.
GPU waits stay off the UI and input threads. On the web, work follows browser
animation callbacks and cannot assume blocking waits or a separate thread.

Linux requires Wayland, Vulkan mailbox presentation and premultiplied alpha.
Android must handle `SurfaceView` recreation and application suspension; see
[Android presentation](#android-presentation). Apple uses its native display
callbacks and Metal-layer lifecycle. Browser GPU availability and event delivery
depend on the browser and device.

The shared renderer has no software-painting fallback. Use the [performance guide](../development/testing.md#performance) to check frame
pacing on the target hardware.

Native canvas devices come from `layer_host::request_device`, which installs a
`DeviceWatch` before any renderer object exists, so a wgpu validation, memory or
device-loss error is recorded for the host's existing GPU failure path instead
of panicking on whichever thread raised it. The render thread registers its wake
with the watch of the device it installs through `DeviceWatch::wake_on_failure`.
The first failure wakes each owner once, so an idle canvas reports a stopped GPU
without waiting for a frame. Android wraps every JNI entry in
`ctk_android::jni_entry`, which turns a panic into the entry's fallback value
instead of unwinding into Java.

## Storage and feature coverage

The shared session defines preferences, workspace serialization, project requests
and save/close policy. Shells perform storage, native pickers and other services.
Local files, Android document-provider URIs and browser APIs have different access
and replacement guarantees. The browser client connects the shared `.capy`
workflow to browser file access and download handling.

## Android presentation

Android draws pen strokes into one retained Vulkan shared-demand image
(`VK_KHR_shared_presentable_image`), updating only the damaged regions. The
display can read while the app writes, so each region is finished off screen, UI
included, and then copied over: ink can tear, but no canvas shows through the UI
above it. The trade is lower pen latency. A new canvas worker, such as the one
opening another drawing starts, presents through FIFO, so its held-canvas frames
and dissolve are never front-buffered; the drawing switches to shared
presentation once the canvas screen has been still for 100 ms, so the first
stroke needs no switch. The gallery, the flights to and from it, and frames that
show the UI without the canvas present through FIFO; closing a drawing pays its
switch on the first frame of the close. UI redraws over the canvas, such as
hover, menus and drawers, also present through FIFO, so their motion doesn't
tear. Redraws within 100 ms of ink, or within a second while the brush is still
over the canvas, stay shared so quick strokes don't pay a switch each. Camera
changes switch to FIFO until the next paint contact. Buffered navigation permits
two GPU frames in flight. Driver presentation backpressure can still delay the
canvas owner; the tier tables record that response cost separately from
presented frame rate. Each switch resets damage history, so its first frame is a
full redraw. A driver without shared presentation or present fences presents ink
through FIFO with a frame latency of one, as soon as each frame is submitted;
camera changes switch it to the buffered navigation path as above. Ink then
reaches the display about one frame later than shared ink and cannot tear. The
swapchain is pre-rotated to the display's native orientation, and the changes to
wgpu's HAL are listed in [vendor/README.md](../../vendor/README.md).

`GpuActivity` hosts the surfaces and forwards lifecycle and input to
`ctk-android`; the Rust app runs on the `capy-gpu-app` thread. The system bars
stay hidden, so their animations never resize the Vulkan buffer, and
`surfaceDestroyed` returns only after the last present in flight has finished.

On Android 15 and later, `CtkShell` can route touches on live controls
through a transparent, nonfocusable panel. Both windows use split touch.
The main view keeps focus, drawing and accessibility. Touch exploration
stops new panel presses. The shell drains active input before removing
the panel. See [input ordering](../internals/input.md#platform-records).
