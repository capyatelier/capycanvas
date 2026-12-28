# macOS and iPadOS development

[Developer guide](README.md) · [Platform integration](../platforms/README.md)

The Apple client is the ctk GPU UI app, `apps/layer-apple-gpu`, on the
`crates/ctk-apple` AppKit and UIKit shell; Metal draws the canvas and the
interface in `CAMetalLayer`s ([GPU UI toolkit](../ui/toolkit.md)).

## Prerequisites

Native builds need an Apple Silicon Mac with Xcode, the iOS simulator runtime,
Python 3 and Rust. [Test devices](devices.md#apple) lists the Mac and iPad. The
build targets arm64 macOS, arm64 iPad devices and the arm64 iOS simulator:

```bash
rustup target add aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim
```

The released iPad app requires iPadOS 17.5 or later, including the 12.9-inch
second-generation iPad Pro.

The scripts default to `/Applications/Xcode.app/Contents/Developer`; set
`DEVELOPER_DIR` if Xcode is elsewhere. A physical iPad also needs Developer Mode,
pairing, a development certificate and a profile covering the device. A first
Personal Team install may require trusting the developer account in the iPad's
Settings. Team IDs, keys and provisioning profiles are never committed.

## Build and run

`apps/layer-apple-gpu` runs the shared ctk app through the `crates/ctk-apple`
AppKit and UIKit shell, without Xcode. Cargo builds the executable and
`bundle.sh` wraps it with `macOS/Info.plist` or `iOS/Info.plist` and, using
Node and `cargo-about`, the packaged fonts and notices, under the private
identity `art.capycanvas.ctkbringup`:

```sh
cargo build --release -p layer-apple-gpu --bin layer-apple-gpu
sh apps/layer-apple-gpu/bundle.sh macos target/release/layer-apple-gpu CapyGPU.app
open -n CapyGPU.app
IPHONEOS_DEPLOYMENT_TARGET=17.0 cargo build --release --target aarch64-apple-ios-sim -p layer-apple-gpu --bin layer-apple-gpu
sh apps/layer-apple-gpu/bundle.sh ios target/aarch64-apple-ios-sim/release/layer-apple-gpu CapyGPU.app
xcrun simctl install SIMULATOR_ID CapyGPU.app && xcrun simctl launch SIMULATOR_ID art.capycanvas.ctkbringup
```

`release.sh ipad|mac|mac-store` builds the released app instead
([release workflow](releasing.md#release-workflow)). It bundles the
`release-identity` build as `art.capycanvas.CapyCanvas` with `iOS/AppIcon.png`,
`macOS/CapyCanvas.entitlements` and `PrivacyInfo.xcprivacy`. Never launch that
bundle on a Mac with a released install: it shares the installed app's container.

The `native_journey` example clicks chrome, draws and scrubs with synthetic
AppKit mouse events and trackpad touches, and saves captures of its own window to
`CAPY_JOURNEY_OUT`; bundle and `open` it the same way.

On macOS 26, touch-display drivers such as XP-Pen's XTouchDriver post a finger as
plain left-mouse events, so the AppKit shell sends ctk a touch for a left-button
press that has no tablet subtype and that another process posted (CGEvent source
pid neither 0 nor the app's); remote-desktop and other event-posting tools act as
a finger too.

**Isolated installs.** Installed apps can hold an artist's drawings; never
replace them or clear their data. Pass your own bundle ID as `bundle.sh`'s
fourth argument to install a build beside them. A free Personal Team profile
limits how many apps a device may hold; do not remove the artist's apps to make
room.

**Private storage.** `CAPY_STORAGE_DIR` puts every store of a launch in one
folder instead of the installation's folders. A relative name is a folder inside
the app's temporary folder, which the system clears; tests can name it without
knowing the sandboxed app's paths. Give every experiment and test its own name
so it never reads or changes the installation's settings, workspaces or
drawings.

### Identity, sandbox and privacy

Release builds use `art.capycanvas.CapyCanvas`, so the App Store sells the Mac
and iPad apps as one Universal Purchase; every other build uses
`art.capycanvas.ctkbringup` and never opens a release build's files. The apps
installed under the old `art.capycanvas.apple.ipad` and `art.capycanvas.apple.mac`
identifiers are separate apps that these builds never read or replace; leave
them and their data alone.

The released Mac app runs in the App Sandbox with the hardened runtime.
`macOS/CapyCanvas.entitlements` grants `com.apple.security.app-sandbox`,
user-selected read/write access and `com.apple.security.files.bookmarks.app-scope`
for retained file grants. Its storage folders live in
`~/Library/Containers/<bundle id>/Data`. The iPad app needs no entitlements.
`release_bundle.py` sets `ITSAppUsesNonExemptEncryption` to false: the app only
hashes data and makes no network connections.

`PrivacyInfo.xcprivacy` declares no tracking and no collected data, and lists
every required-reason API the Rust and vendored code uses:

| Category | Reasons | Uses |
| --- | --- | --- |
| File timestamp | `C617.1`, `3B52.1` | `stat`/`fstat` on the app's own stores, including ordering unrestored drawing sessions, and on files the painter opened or chose |
| System boot time | `35F9.1` | `mach_absolute_time` in wgpu's Metal presentation timer |
| Disk space | `E174.1` | `statvfs` before saving artwork |
| User defaults | `CA92.1` | The titlebar double-click setting |

Update the manifest in the same change when code starts using another
required-reason API.

## Tests

[Testing](testing.md) lists which checks a change needs.

GPU UI smoke: run `apps/layer-apple-gpu/simulator-smoke.sh [--skip-build] OUT_DIR [DEVICE_TYPE [RUNTIME]]` for a fresh iPad simulator and screenshot assertions; run `cargo run --locked --release -p layer-apple-gpu --example native_journey` with private `CAPY_STORAGE_DIR` and `CAPY_JOURNEY_OUT` directories for macOS. On a cold Simulator the first drag can fail with "Expected rendered frame: ink" when the Simulator log shows `System gesture gate timed out`: UIKit dropped that stroke's touches, so treat it as an input-delivery failure, not a rendering one.

The release-script tests run without Xcode; they use stubbed build tools and
never sign or publish:

```sh
python3 -m unittest discover -s apps/layer-apple-gpu/tests -p 'test_*.py'
```

Simulated input has one limit everywhere: XCTest, supplied touches, recognizer
events and tablet records do not establish physical Pencil, trackpad or tablet
sensor behavior, OS input dispatch or performance. Check those on hardware.

## Debugging and evidence

- Discover devices with `xcrun devicectl list devices`.
- Keep raw logs, screenshots and traces in ignored `artifacts/`. Record the
  tested revision and launched PID, and close only your own test processes.
- For pixel comparisons with Web, use the [visual tools](../../tools/visual/README.md)
  with matching state, viewport, scale and color space on native and local
  Chrome.
- Measure performance in Release builds by the
  [measurement rules](../performance/measuring.md). Keep builds and UI
  automation idle while timing.
