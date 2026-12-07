# Linux development

[Developer guide](README.md) · [Platform integration](../platforms/README.md)

Linux with Wayland is the primary development target. The client is the ctk GPU
UI app, `apps/layer-linux-gpu`, on the `ctk-wayland` shell and the shared wgpu
renderer through Vulkan ([GPU UI toolkit](../ui/toolkit.md)). The GTK4 client in
`apps/layer-linux` stays in the tree only as the parity reference for the
[audits](../ui/toolkit.md#parity-audits) and is deleted once they pass; see
[GTK parity reference](#gtk-parity-reference).

For the Flatpak runtime, signed downloads and update repository, see
[Linux Flatpak](releasing.md#linux-flatpak).

## Prerequisites

Install Rust 1.99.0 or newer, a C/C++ toolchain, `pkg-config`, and the Wayland
and xkbcommon development packages. On Arch Linux or Omarchy,
`bash tools/build/arch-setup.sh` updates the system and installs the complete
dependency set plus the private-display test tools; pacman shows the transaction
before installing. Keep the system on one coherent repository snapshot: partial
upgrades and extracted SDK overlays are unsupported.

Photo codecs and ICC color management are Rust crates; no libjpeg-turbo,
LittleCMS or HEIF system packages are needed.

The canvas needs a Wayland session and a hardware Vulkan driver with mailbox
presentation and premultiplied-alpha surfaces. There is no X11, GLES or CPU
canvas fallback.

The canvas renders on the GPU the compositor uses. When the launch environment
sets `DRI_PRIME`, `MESA_VK_DEVICE_SELECT`, `__NV_PRIME_RENDER_OFFLOAD` or
`VK_LOADER_DEVICE_SELECT`, as the desktop's "Launch using Discrete Graphics
Card" does, it uses the first GPU Vulkan lists instead.

## Build and run

```bash
cargo run --locked --profile dev-perf -p layer-linux-gpu
```

`--window-size=412x891` opens a phone-sized window. Sizes are logical pixels;
both dimensions must be at least 280. The option sets the initial size and is
not saved. Set the Cargo profile as [build profiles](environment.md#build-profiles)
describes.

A second launch hands its files to the running window. To open files from the
file manager, put `layer-linux-gpu` on your `PATH` and install
`apps/layer-linux-gpu/art.capycanvas.CapyCanvas.Devel.desktop` with
`desktop-file-install --dir ~/.local/share/applications`.

External photo import decodes in `capy-photo-reader`, a confined helper that
requires seccomp and `/proc`; without confinement the import is refused.
`node apps/layer-linux-gpu/package.mjs` ships the helper beside the application.

Where to look: [`apps/layer-linux-gpu/src`](../../apps/layer-linux-gpu/src) is the
launcher; [`crates/ctk-wayland`](../../crates/ctk-wayland) is the shell
(surfaces, seat, tablet, text input, portals, accessibility);
[`crates/layer-linux-common`](../../crates/layer-linux-common) holds the Wayland
colour services, storage folders and the photo reader; and
[`crates/layer-canvas-host`](../../crates/layer-canvas-host) is the canvas render
thread.

## Session restart

Quitting keeps every open drawing without a save prompt, and the next launch
restores them, as [session recovery](../internals/session-recovery.md) describes.
Saved sessions live in `$XDG_STATE_HOME/capycanvas/sessions` for a packaged build
and `capycanvas-devel` for any other build; the [storage guide](../internals/storage.md)
lists every folder.

## Tests

Window-free tests need no display. `cargo test --locked -p layer-ui-driver --test headless_journeys`
([testing](testing.md#checks-by-change-type)) drives the whole app headless, and
the [guards and audits](../ui/toolkit.md#guards) run with their crates.
`cargo test --locked -p layer-linux-gpu` runs the accessibility tests, including
the windowless AT-SPI bus ones.

Native journeys are `#[ignore]`d tests in `apps/layer-linux-gpu/src`
(`resize_tests.rs`). They need a real Wayland display, a Vulkan GPU and injected
input, so run them through the private-compositor runner:

```bash
bash tools/performance/workspace-motion.sh gpu-wayland --native-test=native_maximize_without_input_reaches_quiet
```

[`workspace-motion.sh`](../../tools/performance/workspace-motion.sh) builds the
release tests, starts a private D-Bus session, headless Mutter and PipeWire, and
prints the run directory that holds its logs, input records and fresh storage.
It pins the private compositor to the GPU named by `--gpu` or `CAPY_BENCH_GPU`
([GPU selection](environment.md#test-state-and-processes)). It needs Mutter with
headless support, GJS and PipeWire besides the build prerequisites. Journeys check
the app's behaviour with injected input: the tablet proxy never stands in for a
physical pen, and synthetic preedit never stands in for an input method engine.
It uses isolated memory-backed compositor preferences and disables Mutter's
Alt+Space window menu so navigation keys reach the app; on a desktop that
reserves Alt+Space, Ctrl+Alt+Space remains the Zoom out chord.
Run pen journeys with `--tablet`. Useful settings:

| Setting | Effect |
| --- | --- |
| `--native-test=<name>` | Runs the one test with that exact name. |
| `--tablet` | Adds tablet-v2 pen input through a Wayland proxy. |
| `--native-storage` | Gives the test the run's SQLite workspace directory instead of in-memory workspaces. |
| `--native-recovery` | Gives the test the run's session directory, so drawings are checkpointed and restored. |
| `LAYER_NATIVE_TEST_EXECUTABLE` | Absolute path of an already built test executable; skips the rebuild. |
| `LAYER_NATIVE_EVENT_MS` | Interval between injected events: 4 for workspace motion tests, 60 otherwise. Scoped motion tests need `4`. |
| `LAYER_NATIVE_TEST_TIMEOUT_MS` | Watchdog for one test, 180000 by default. |
| `LAYER_MOTION_MIN_HZ` | Presentation floor for scoped motion tests; use `114` on the 120 Hz monitor. |
| `CAPY_NATIVE_TEST_THEME` | Sets fixture windows to `light` or `dark`; run affected journeys once with each. |
| `LAYER_MOTION_VIEWPORT`, `LAYER_MOTION_SCALE` | Private monitor size (default `1600x1000`) and scale, for example `3200x2000` and `2`. |
| `LAYER_TEST_ARTIFACTS` | Absolute directory for captures and reports, where a test writes them. |

[`tools/performance/delivered-binary-smoke.sh`](../../tools/performance/delivered-binary-smoke.sh)
runs a built binary on a private display with throwaway home folders. The
[testing guide](testing.md#ui-and-input) lists the journeys to run before
handing over a build.

## Stage a native bundle

Arch's setup command includes Node.js, `strip`, `desktop-file-validate` and
`cargo-about`. On other distributions, install these packaging tools too;
`cargo install cargo-about --version 0.9.2 --features cli --locked` installs
the license tool when the distribution does not package it.

```bash
node apps/layer-linux-gpu/package.mjs
dist/capycanvas-linux/bin/capycanvas
```

Its packager builds `layer-linux-gpu` and the `capy-photo-reader` helper with
the `release-identity` feature, which gives them the application ID
`art.capycanvas.CapyCanvas` and the `capycanvas` folders; every other build runs
as `art.capycanvas.CapyCanvas.Devel` with `capycanvas-devel` folders, so it never
shares a running instance or files with an installed package
([storage](../internals/storage.md)). Check a staged binary with
`tools/performance/delivered-binary-smoke.sh dist/capycanvas-linux/bin/capycanvas`.

The output holds the executables, desktop entry, AppStream metainfo, `.capy` MIME
definition, icon, runtime filters and notices. Staging replaces only
a directory carrying the generated `.capy-package` marker and installs nothing;
the [publication guide](publication.md) covers distribution. The Linux and Web
packagers share `tools/build/about.toml`, need original license texts including
vendored dependencies, and accept `LAYER_CARGO_ABOUT` for the notice generator.

### Flatpak runtime and portals

The [AppStream metainfo](../../apps/layer-linux-gpu/art.capycanvas.CapyCanvas.metainfo.xml)
declares desktop and tablet support with a minimum shortest display edge of 600
logical pixels; phone layouts are unsupported. Validate changes with
`appstreamcli validate --no-net apps/layer-linux-gpu/art.capycanvas.CapyCanvas.metainfo.xml`
and `appstreamcli check-syscompat --details apps/layer-linux-gpu/art.capycanvas.CapyCanvas.metainfo.xml`.
GNOME Software can label the app Adaptive or warn about display compatibility on
a desktop without checking the declared limits; the AppStream check is the
reference.

The listing's translated text comes from the shared
[Fluent catalogs](../ui/localization.md#application-names);
`tools/build/app_names.py catalog` adds every shipped language to the compressed
catalog. Check the generator with
`python3 -m unittest discover -s tools/build -p 'test_app_names.py'`. Catalog
generation uses temporary `.Devel` build metadata so the SDK's Glycin icon
loader runs without a desktop portal; the exported application keeps
`art.capycanvas.CapyCanvas` as its identity.

With Flatpak and its host SVG image loader installed (`librsvg2-common` on
Debian or Ubuntu), build and export a local unsigned bundle:

```bash
bash packaging/flatpak/build.sh
bash packaging/flatpak/export.sh
```

The local output is `dist/flatpak/capycanvas-<version>-linux-x86_64.flatpak`.
Unsigned builds do not produce the reference or repository archive and do not
configure the published update source. Native distribution builds can also use
the [Arch recipe](../../packaging/arch/README.md).

Users need Flatpak, a Wayland session and hardware Vulkan; the runtime
supplies toolkit dependencies, not the [canvas requirements](#prerequisites).
The sandbox grants the Wayland socket for windows, clipboard and input, the X11
socket only when no Wayland session is running, and GPU devices for rendering.
The battery indicator reads the kernel's
`/sys/class/power_supply` files, which Flatpak exposes read-only. To test it in
the sandbox, mount private power-supply fixtures read-only over the kernel paths
in an isolated namespace; do not add Flatpak permissions or change the real
system's files.

The app uses the default portals for file dialogs, selected-file access and opening
links; the clock observes GNOME's time format through the Settings portal.
Settings, workspace libraries, recovery files and caches use Flatpak's private
application directories. The exported desktop entry forwards files through the
document portal when launched from a file manager.

If opening a selected file fails with `Transport endpoint is not connected`,
check the document portal's FUSE mount with
`findmnt -T "$XDG_RUNTIME_DIR/doc"`; its filesystem type should be `fuse.portal`.
A running `xdg-document-portal` service can still have a disconnected or missing
mount. Repair the shared service only when other sessions' Flatpak applications
are closed and the shared-machine rules allow it:
`systemctl --user restart xdg-document-portal.service`. Reopen applications so
their sandboxes receive the restored mount.

## GTK parity reference

`apps/layer-linux` is the GTK4 and libadwaita client. It is not a supported host:
it exists so the [parity audits](../ui/toolkit.md#parity-audits) can compare the
ctk app with it, and it is deleted once they pass. Don't add features to it. The
Arch recipe in [`packaging/arch`](../../packaging/arch/README.md) still builds it.

Building it needs the GTK 4.22+, libadwaita 1.9 and Wayland development
packages. The launcher builds its own
[GTK 4.24.1, GLib 2.90.1 and Pango 1.58.2 runtime](../../tools/build/gtk-runtime/README.md)
(Meson 1.8+, Ninja, `patchelf`, `glslc`, `xz`, Wayland's scanner and protocol
files, the X11 client libraries and DRM headers).
`python3 tools/build/gtk-runtime/check-env.py` checks the prerequisites without
building. On Fedora:

```bash
sudo dnf install gcc gcc-c++ pkgconf-pkg-config python3 curl patch tar \
  gtk4-devel libadwaita-devel wayland-devel libpng-devel zlib-devel \
  libffi-devel libmount-devel pcre2-devel cairo-devel fontconfig-devel freetype-devel \
  harfbuzz-devel fribidi-devel libthai-devel \
  meson ninja-build patchelf glslc xz wayland-protocols-devel libdrm-devel vulkan-headers \
  libX11-devel libXext-devel libXi-devel libXrandr-devel libXrender-devel libXcursor-devel \
  libXdamage-devel libXfixes-devel libXinerama-devel
```

Build, run and test it:

```bash
./apps/layer-linux/run.sh
cargo test --locked -p layer-linux
bash tools/performance/workspace-motion.sh gtk --native-test=native_canvas_bar_modes
```

`run.sh` runs the `dev-perf` profile (`CAPY_RUST_PROFILE=release` for release
comparisons) and accepts `--window-size=412x891`. Add `--tablet` for pen
journeys. Its native journeys are in
[`apps/layer-linux/src`](../../apps/layer-linux/src), its tablet proxy tests run
with `python3 -m unittest discover -s apps/layer-linux/bench -p 'test_*.py'`, and
`node apps/layer-linux/package.mjs` stages it for the Arch recipe with the
[patched GTK runtime](../../tools/build/gtk-runtime/README.md).
`GTK_A11Y=test` starts its accessibility test backend for journeys that assert
accessible names. Journeys that need other settings are named in their
`#[ignore]` reasons.
