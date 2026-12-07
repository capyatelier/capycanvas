# Android development

[Developer guide](README.md) · [Platform integration](../platforms/README.md)

The Android app is the ctk GPU UI: `crates/ctk-android` hosts it in a native
activity shell, `apps/layer-android-gpu` launches the shared app, and the shared
Vulkan renderer presents into `SurfaceView`s
([Android presentation](../platforms/README.md#android-presentation)). Rust
output reaches logcat under the `CapyGpu` tag.

The app uses no Google Play services. Distribution APKs must also omit Play's
injected installer and licence checks; the [release workflow](releasing.md#android-apk)
verifies this while retaining the signing identity for updates.

The Gradle build tracks shared Rust, assets and Fluent catalogs as inputs.

## Storage

`GpuActivity` passes the platform folders to shared Rust, and
`layer_host::StorageRoots` names each store within them:

| Kind | Folder | Contents |
| --- | --- | --- |
| Config | `filesDir` | `settings.json`, `export-presets` |
| Data | `filesDir` | `workspaces/` with palettes, `color-profiles/`, `papers/` |
| State | `noBackupFilesDir` | `sessions/` |
| Cache | `cacheDir` | `shaders/`, `clipboard/` |
| Temp | `cacheDir/temp` | package spools, parked tile spills, staged saves and imports |

The released Jetpack app kept its settings in `SharedPreferences` `capy-canvas`.
Until the app saves its own `settings.json`, it reads them from there; reading
never writes either copy. The first resolution in a process empties `temp`;
Android runs one process per app.

Auto Backup and device transfer copy `filesDir` and the shared preferences.
Android never backs up `noBackupFilesDir` or `cacheDir`, so sessions, caches and
temporary files stay on the device. `hasFragileUserData` lets the user keep the
data when uninstalling.

## Prerequisites

Install Java 17 or newer, Node.js, Rust, Android Studio or the Android command-line tools,
and these SDK packages:

- Android SDK platform 37 and Build Tools 37.0.0.
- NDK 29.0.14206865 and Platform Tools.
- The Android Emulator and a tablet system image if testing without a device.

The exact versions are set in
[`gpu/build.gradle.kts`](../../apps/layer-android/gpu/build.gradle.kts). Install
these through Android Studio's SDK Manager. Set `ANDROID_HOME` if the SDK is not
at `$HOME/Android/Sdk`; the launcher and the Rust build use that path by default.
For command-line installation, the API 37 platform package ID is
`platforms;android-37.0`.

Prepare the Rust targets and JNI build tool:

```bash
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk --locked
cargo install cargo-about --version 0.9.2 --locked
rustup component add rust-docs
```

Every APK includes the selected Rust targets' original dependency and toolchain
notices in `assets/licenses`. `LAYER_CARGO_ABOUT` can select the notice generator
executable. Photo codecs compile into the shared Rust library; no codec bundle
or helper executable is required.

For emulator use, create a tablet AVD named `medium_tablet` in Device Manager,
or select another existing name with `CAPY_ANDROID_AVD`. Enable hardware graphics.
The app's minimum Android API is 31; the compile SDK and emulator OS need not have
the same version.

## Build and run

```bash
bash apps/layer-android/run.sh
```

The launcher starts the configured emulator if no device is connected, builds
the debug APK for the device's ABI under your own application ID
(`$CAPY_APPLICATION_ID`, otherwise `tools/devices/devices.py appid`), installs it
with `adb install -r` and opens it. It targets `CAPY_ANDROID_SERIAL`, default
`emulator-5554`. `run.sh headless` starts the emulator without a window, and
`run.sh test` runs the device tests.

The recorded phone launcher `tools/devices/android-emulators.py configure` selects and verifies navigation with `--navigation gestural` (default) or `--navigation threebutton`.

The Gradle wrapper supplies Gradle and builds the Rust library through
`cargo-ndk`. Direct Gradle builds default to both ABIs; use
`-PcapyAbi=arm64-v8a` or `-PcapyAbi=x86_64` for one device:

```bash
(cd apps/layer-android && ./gradlew :gpu:assembleDebug -PcapyAbi=arm64-v8a \
  "-PcapyApplicationId=$(python3 ../../tools/devices/devices.py appid)")
```

Debug APKs use the `dev-perf` Rust profile: release optimization level 3,
incremental compilation, 16 codegen units and line tables for source-level
profiling. Release APKs use `release`. Set `CAPY_RUST_PROFILE` or pass
`-PcapyRustProfile=release` to Gradle to override the selection; the Gradle
property takes precedence.

### Release identity

`-PcapyReleaseIdentity` builds the app under the released identity: the release
build type gets the Play ID `art.capycanvas.editor`, the localized app name, the
four launcher aliases the Jetpack app shipped, notices and upload signing from
`CAPY_UPLOAD_KEYSTORE`. Its `versionCode` follows the release scheme, and
`preReleaseBuild` refuses one that does not exceed the last Jetpack release's.
The release job builds this module.

### Isolated installs

Without `-PcapyReleaseIdentity`, builds use `art.capycanvas.gpu`, so a
development build never replaces the release app or reads its data.
`-PcapyApplicationId=<id>` sets the ID of every build type, and
`-PcapyAppLabel=<label>` gives it its own launcher name. On a shared tablet use
your own ID: `tools/devices/devices.py appid` prints it, and
[`devices.py run`](devices.md) exports it as `$CAPY_APPLICATION_ID`.

## Device tests

`:gpu-test` holds `SavedStateTest`, which installs released stores the way the
Jetpack app left them and cold-starts the `:gpu` app under your ID, which it
clears. Run it on a reserved tablet through `tools/devices/devices.py run`:

```bash
(cd apps/layer-android && ./gradlew :gpu-test:connectedDebugAndroidTest \
  -PcapyAbi=arm64-v8a "-PcapyApplicationId=$CAPY_APPLICATION_ID")
```

Read `OK` or `FAILURES!!!`, not the exit status.

### Rust GPU tests on a device

To isolate a driver shader-compiler failure, build the renderer's
`shader_compile` example with `cargo ndk -t arm64-v8a --platform 31 build
--locked --release -p layer-render-wgpu --example shader_compile`. Copy the executable
and the complete WGSL module to the reserved device through the device wrapper.
Run `shader_compile FILE ENTRY...` to compile named compute entry points without
starting the renderer or its background shader catalog. Each entry logs its
start and successful completion separately.

The shared renderer's Rust GPU tests can also be cross-built with `cargo ndk
-t arm64-v8a --platform 31 test --locked --release -p layer-render-wgpu --lib --no-run`
and run on the reserved device. Headless renderers compile deferred pipelines
as their workload needs them. Timing harnesses must prime each workload over
the full measured motion range before measuring steady motion, including the
most magnified transform pose.

## Benchmarks

These benchmarks instrument the Jetpack app, which `main` no longer builds: it
has no `:app` module, benchmark build type or instrumentation. Run them from a
`release/1.1` checkout, or through `tools/performance/bench_builds.py` for
released tags.

The `benchmark` build type inherits `release`, is not debuggable, uses the
development application ID and is signed with the debug key. `-PcapyBenchmark`
makes it the build type of the test APK. Make performance decisions with it,
never with a debug build. Reinstall the debug APK afterwards for ordinary
development.

```bash
(cd apps/layer-android && ./gradlew :app:assembleBenchmark :app:assembleBenchmarkAndroidTest "-PcapyAbi=$CAPY_TEST_ABI" -PcapyBenchmark)
adb -s "$CAPY_ANDROID_SERIAL" install -r apps/layer-android/app/build/outputs/apk/benchmark/app-benchmark.apk
adb -s "$CAPY_ANDROID_SERIAL" install -r apps/layer-android/app/build/outputs/apk/androidTest/benchmark/app-benchmark-androidTest.apk
```

`-PcapyOptimize` also enables R8 minification. Use it only for the
self-instrumenting runners in `app/src/benchmark` (`BrushBenchmarkInstrumentation`
and `UiStartupInstrumentation`). R8 can remove methods that only a separate test
APK calls, so test-APK benchmarks use the unminified build.

### Minified class verification

R8 can emit DEX that ART rejects even when the source compiles, and the app then
crashes before `MainActivity` starts. After changing Kotlin or the R8 version,
install an `-PcapyOptimize` benchmark or release build under an isolated ID on a
tablet or emulator, and verify every class:

```bash
adb shell am force-stop "$CAPY_APPLICATION_ID"
adb shell cmd package uninstall -k "$CAPY_APPLICATION_ID"
adb logcat -b all -c
adb install --no-incremental "$APK"
adb shell cmd package compile -m verify -f "$CAPY_APPLICATION_ID"
adb logcat -b all -d | grep -E 'Verification error|failed to verify|Rejecting class'
```

No output means every class verified. Reinstalling makes ART verify every class
again on every Android version, and `-k` keeps the app's data. Then confirm a
launch with `adb shell am start -W -n "$CAPY_APPLICATION_ID/art.capycanvas.MainActivity"`.

Each benchmark skips unless its opt-in argument is set. Use the tier photo and
follow the [measurement rules](../performance/measuring.md) for gesture counts
and recording results. Renderer submissions, GPU completions, draw
callbacks and `FrameMetrics` attribute work; only the app window's actual
SurfaceFlinger presents measure display cadence. Record diagnostic options that
add work, such as renderer profiling, tracing or memory sampling, separately
from rate runs.

On MovinkPad 11, enable the private test app's 90 Hz Adaptive policy after
fixture setup. Both collectors accept
`--adaptive-script HELPER.py --adaptive-label UNIQUE_LABEL --adaptive-apk OWN.apk --adaptive-aapt /path/to/aapt`.
Build with your own `-PcapyApplicationId` and `-PcapyAppLabel=UNIQUE_LABEL`.
Use `--target-hz 90` for bubbles or `--extra expectedRefreshHz=90` for workspace,
layer and UI workloads. The helper restores the initial policy after capture.
Viewport navigation, profiling and attribution do not support this barrier.

- **Tool bubbles.** Run `tools/performance/android-bubbles.py OUTPUT --package "$CAPY_APPLICATION_ID" --photo DEVICE_PHOTO --width WIDTH --height HEIGHT`
  through `devices.py run`, using the installed benchmark/test APK pair and your
  application ID. Use `--workload` and `--theme light|dark`; see `--help` for
  workloads and refresh/report options.
- **Workspace and UI motion.** Run
  `tools/performance/android-viewport-presents.py OUTPUT --serial "$CAPY_ANDROID_SERIAL" --package OWN_ID --processor TRACE_PROCESSOR --label RUN_LABEL --photo DEVICE_PHOTO --width WIDTH --height HEIGHT --workspace-workload WORKLOAD`
  through `devices.py run` with the tier photo and private benchmark/test APKs.
  Use `--workspace-workload ui-batch --labels LABEL1,LABEL2 --repeats 3` for selected
  native UI rows. The collector's `--help` lists workloads and UI labels.
  Use `--workspace-workload resize|drag|wheel|edit-wheel|color-overlap` for panel
  motion, `--workspace-workload gap --workspace-runner self` for the optimized
  self runner, or `--workspace-workload column` for whole-column docking.
  `--extra benchmarkMode=navigator` selects Navigator resize;
  `--extra workspaceTransparency=0`–`3` selects panel transparency.
  Build the numeric resolver with `cargo build --locked -p layer-ui --example numeric_replay`
  using an SSD `CARGO_TARGET_DIR`, and pass the executable as `--numeric-resolver`.
  Run `--attribution` separately from rate captures. Short transitions report
  diagnostic windows rather than sustained FPS; see the
  [measurement rules](../performance/measuring.md).
- **Scrolling.** `AndroidWorkspacePerformanceTest#workspaceSwitcherScrollFrameTiming`
  with `-e switcherBenchmark true` scrolls the workspace choices and visibility
  checklist. When the factory display presents a compact header, it opens the
  native workspace menu and scrolls its choices and Visibility submenu vertically;
  reports retain the actual presentation. `#groupedDrawerScrollFrameTiming` with `-e groupedToolBenchmark true`
  scrolls the Photo workspace's grouped Drawing drawer. Both take
  `-e photo <readable-tier-photo.jpg>` and write draw samples and raw
  `FrameMetrics` to the `workspace-switcher-benchmark` and
  `grouped-drawer-benchmark` external-files directories. Keep frames whose
  vsync matches a draw where the scroll offset changed, counting each vsync once.
- **Layers.** `AndroidTitleBarTest#layerSwipeFrameTiming` takes
  `-e photo <readable-tier-photo.jpg>`, `-e width`/`-e height` matching it, and
  `-e layerBenchmarkTheme light|dark` (dark by default), plus one workload:
  - `-e layerSwipeBenchmark true` swipes a row; add `-e layerSwipeDirection left`
    for the left action strip.
  - `-e layerReorderBenchmark true` drags a row preview with the mouse. Add
    `-e layerRelationshipBenchmark true` to drag an attached filter through
    clipping connectors.
  - `-e layerSelectionBenchmark true` switches between the empty layer's content
    and mask every 150 ms; `-e layerSelectionIntervalMs 400` lets each transition
    finish first.
  - `-e layerPropertiesBenchmark true` repeats the Layers/Properties footer
    transition.

  Each run writes `layer-swipe`, `layer-reorder`, `layer-selection` or
  `layer-properties` `-<run>.json` to external files with moving-window
  `FrameMetrics`. Check dropped reports before comparing rates, and exclude gaps
  between animation windows.
- **Canvas navigation and drawing.** `AndroidViewportBenchmarkTest` runs with
  `-e viewportBenchmark true`; [navigation](../performance/measuring.md) has the
  SurfaceFlinger runner.
  - `-e width 4248 -e height 2832` selects the low-tier canvas; `-e canvasSize`
    supplies both dimensions when they are omitted. `-e photo
    /data/local/tmp/FILE.jpg` places that photo; `-e openQueryPhoto true` opens it
    at its original dimensions when it is larger than New drawing accepts.
    `-e passThrough true` adds a Pass Through group with a Black & White
    adjustment above a Solid Color fill.
  - `-e motion pan|pinch|rotate` measures touch navigation;
    `-e motion smooth_zoom -e zoomDirection horizontal|vertical` measures the
    Zoom tool with stylus input; `-e motion hover -e cursor tool` moves the tool
    cursor and brush outline without ink, and `-e brushOutline never` leaves only
    the tool. The default `stroke` draws,
    with `osInput`, `canvasSize`, `brushSize`, `intervalMs`, `durationMs`,
    `repeats`, `blending` and `label`. Set `radiusX`, `radiusY` in surface pixels
    for a contained tier workload.
  - `contactMs` with `pauseMs` runs repeated short contacts as a
    checkpoint/history diagnostic; it does not qualify a continuous stroke.
    `-e languageSwitches ja,zh-Hans,zh-Hant` requests a language halfway through
    each stroke. `-e navigator false` is a separate diagnostic; tier
    measurements keep the default workspace.
  - Pull `files/viewport-benchmark/` from the app's external storage and
    summarize it with `python3 tools/performance/android-viewport-report.py DIRECTORY`.
- **Artwork query workers.** `AndroidArtworkQueryBenchmarkTest#exactSamples`
  runs with `-e artworkQueryBenchmark true`; `#artworkStatistics` uses
  `-e artworkStatisticsBenchmark true -e statisticsMode preview|exact|auto`.
  `-e photo /data/local/tmp/FILE.jpg` opens the original photo at its native
  dimensions. Results and cancellation latency appear in
  `files/artwork-query-benchmark/` or `files/artwork-statistics-benchmark/`. For
  navigation interference, use `AndroidViewportBenchmarkTest` with
  `-e openQueryPhoto true`, `-e artworkQueries true -e queryCount N`, and
  `-e statisticsPreview true`, `-e statisticsExact true` or
  `-e levelsStatistics true`; choose enough requests to cover the input window.
  Use FrameTimeline without graphics tracing for rates; graphics tracing
  consumes renderer timing samples. `-e clippingPreview true` enables both
  shared clipping flags without query workers and checks a clipped frame after
  motion; `-e repeats 0` runs that check alone.
- **UI startup.** With an `-PcapyOptimize` build under an isolated ID, run
  `adb shell am instrument -w -e uiStartupAudit true -e auditLabel LABEL <id>/art.capycanvas.UiStartupInstrumentation`.
  It records first draw, Settings responses, UI frame intervals and publication
  costs in external `files/ui-startup-audit/`.
- **Pen workflow traces.** `tools/performance/AndroidPenMotion.java` injects a
  200 Hz stylus ellipse from the shell and prints `CLOCK_BOOTTIME` action
  markers. Compile it with `javac` against `platforms/android-37.0/android.jar`
  and `d8 --min-api 29`, push the dex, and run
  `CLASSPATH=<dex> app_process / AndroidPenMotion CX CY RX RY workflow [turns/s] [seconds]`
  while Perfetto records. `tools/performance/android-pen-report.py TRACE MARKERS --processor TRACE_PROCESSOR`
  reports CPU scopes, GPU observations and canvas latches per action.

### Canvas action bar benchmark

`AndroidCanvasBarBenchmarkTest` runs with `-e canvasBarBenchmark true`
([canvas bar rules](../performance/measuring.md)). Each scenario logs a
`CapyBarPerf` line and writes `canvas-bar-benchmark/<label>.json` in external
files; the directory is cleared at the start of each invocation. `ui_hz` and
`ui_interval_ms` count distinct UI vsyncs until the gestures end;
`gpu_completed_hz` counts completions inside the gesture, including
thumbnail-only refreshes, not distinct poses.

| Argument | Effect |
| --- | --- |
| `-e scenarios ui,paint,photo,composed_transform,scaled,move,selection,menus,canvas_size,refine,crop,merge,dodge_burn,frequency_separation,effects,curves,spatial-effects` | Chooses scenarios |
| `-e labels <comma-separated labels>` | Limits the measured operations, keeping setup and priming |
| `durationMs`, `width`, `height`, `blending` (`perceptual` or `linear`), `transparency` (`off` to `high`) | Resize the run |
| `-e photo <readable-file>` | Uses a JPEG matching `width` and `height`; otherwise the fixture generates an image |
| `-e tierPhoto true` | Puts the reference photo beneath one empty paint layer at Fit for the `photo` journeys |
| `-e zoomOut false` | Keeps Fit zoom |
| `-e project <readable-current-format.capy>` | Opens a prepared project through the ordinary loader |
| `-e memory true`, `-e rendererProfile true` | Record renderer allocation, or open Stats for GPU phase timestamps |
| `-e composeTrace true` | Adds a trace section per composable, beside the `capy-drag`, `capy.publish.native` and `capy.publish.parse` sections |
| `-e panel navigator` | Opens the Navigator; record it separately from runs with the panel closed |

| Scenario | Measures | Options |
| --- | --- | --- |
| `photo` | Body translation, corner resizing, distortion and a warp node drag | `-e acceptedPhoto true -e labels photo-translate-drag` for retained-photo translation, with `-e materialWatercolor true` to paint a wet stroke first; `-e labels photo-retained-distort-drag` or `photo-retained-warp-drag`; `-e translationRepeats 4` keeps the first contact and three more separately; `-e transformSnapping true`; `-e finalBake true` commits a rotation and checks native backing after save/reopen; `-e saveRetainedDiagnostic true` saves `retained-diagnostic.capy` but changes the motion path |
| `composed_transform` | Resizing and distorting a translucent photo over another photo | |
| `effects`, `spatial-effects` | Exposure alone and after Levels/Vibrance; Gaussian Blur at small and large radii | `-e labels paper-scale-drag` scrubs Paper Scale; `-e effectZoom 0.5` sets the filter camera after Fit; `-e captureFilters true` captures the result in both themes after timing |
| `curves` | Dragging the Curves graph | `-e labels effect-curves-drag` |
| `refine` | Refine's Feather slider, dragged with the stylus | `-e refine grow`, `shrink` or `border`; `-e refineSpan` sets the fraction of the track; `-e refineBar off` hides the bar |
| `crop` | A crop handle over a placed photo | |
| `move` | A placed photo's selected pixels: all of it, the middle half, and the middle half with Leave Copy | |
| `merge`, `dodge_burn`, `frequency_separation` | Merge Visible and Flatten Image, New Dodge & Burn Layer, Frequency Separation; latency is `drained_ns - motion.begin_ns` | Measure latency without `rendererProfile` or memory sampling |
| `pen-response` | Pressure and tilt utility drags and live sensor previews | `-e responseRepeats 3` |

### Brush workload benchmark

`BrushBenchmarkInstrumentation` draws with OS-injected stylus input on a photo in
release code. Build `:app:assembleBenchmark -PcapyAbi=arm64-v8a
-PcapyOptimize -PcapyApplicationId=art.capycanvas.brushbench`, install it, and push
the 9504×6336 photo to `/data/local/tmp/capy-brush-photo.jpg`. `--photo` selects
another JPEG under `/data/local/tmp`, such as a
[performance tier](../PERFORMANCE_TARGETS.md) canvas; the canvas takes the photo's
size. Then
`python3 tools/performance/android-brush-benchmark.py OUT --serial "$CAPY_ANDROID_SERIAL" --presets 1 --size 1000`
passes `-e preset`, `-e brushSize` and `-e mode` (`constant`, `pressure`, `tilt`,
`straight`, `zigzag`, `stationary`, `lifts`, `pauses`, `settle`, `visual` or `pinch`); `--trace` and `--profile` add
Perfetto and simpleperf captures.
`python3 tools/performance/android-brush-report.py OUT` summarizes completed
canvas updates per second, the rate the performance targets use for brushes.
[Measuring performance](../performance/measuring.md) has the tier commands and
the rules for the workloads, `pauses`, `settle` and memory runs.

Strokes must present in the display status's `ink_present_mode`:
`SharedDemandRefresh`, or `Fifo` on drivers without shared presentation. Use the
same instrumentation source in comparison APKs, because older runners can
ignore arguments they do not recognize, and give each build and configuration
its own output directory. Comparisons across blend-space defaults must select
the same space with `--blending linear` or `--blending perceptual`.

- **Presets.** The default preset list is the dry brushes. `--presets` accepts
  every built-in preset, including wet, smudge, Liquify, and Clone Stamp,
  Healing Brush and Spot Healing Brush, which read the photo as a reference
  layer.
- **Stats.** The default workspace keeps Stats closed. `--stats` opens Stats and
  enables GPU timing; use `--trace --stats` for GPU phase diagnostics.
- **Paths.** `straight` traverses the horizontal diameter once per contact.
  `zigzag` moves back and forth horizontally at one cycle per second while
  progressing vertically. `--radius-x` and `--radius-y` set the ellipse radii in
  surface pixels.
- **Layers.** `--photo-layers` creates 1–32 photos with translucent duplicates.
  Paint is at the top by default; `--paint-layer-index` moves it to the given
  zero-based position from the top, above the opaque base photo. Compare top,
  middle and lower edits when changing composition reuse.
- **Effects.** `--workload clipped` clips the empty paint layer to the photo;
  `--workload blurred-base --effect-radius 8` also attaches Gaussian Blur (sigma
  in document pixels) to the photo.
  `--live-filter threshold --live-filter-values '{"colors":{"kind":"choice","value":1},"transparency":{"kind":"choice","value":1},"alpha_threshold":{"kind":"number","value":50}}'`
  attaches an effect to the changing paint layer using the typed effect values;
  `--live-filter-disabled` keeps the same graph with the effect hidden for the
  matched baseline.
- **Shader preparation.** `--warmup-idle-ms 0` starts photo setup once the
  selected brush is ready and measures brush preparation without waiting for the
  remaining shader catalogue. `--probe-presets 1,9,11,10,12,41` records
  representative preparation times in `-info.json`; repeat with
  `--warmup-idle-ms 30000` for idle preparation. `--size-idle-ms` waits after the
  selection before changing the size. `--wait-for-warmup` gives a matched, fully
  warm control. Clearing the benchmark app's data does not clear the driver's
  own shader caches.
- **Navigation.** `--navigation-between-strokes` and `--navigation-settle-ms`
  measure the handoff from navigation back to ink.
- **Direct arguments.** Run directly, the instrumentation also accepts
  `-e visualBackground true -e theme light|dark`, which shows Paper, hides the
  photo and cursor, and selects the theme for matching brush captures; keep the
  photo visible for performance comparisons. `-e colorBeforeStrokes true`
  changes the quick paint color before each stroke.
- **Fixtures.** `--photo` also accepts an authored `.capy` fixture under
  `/data/local/tmp`; supply `--canvas-width` and `--canvas-height` to verify its
  canvas. To ink on a crowded vector layer, generate one with
  `cargo run --release -p layer-core --example crowded_vector_fixture -- OUT.capy 4248 2832 10000`
  (add `--paint` for the raster control), push it, and pass it with
  `--canvas-width 4248 --canvas-height 2832`, `--paint-layer-name Ink` and
  `--fixture-layers 4` (5 for the control).
- **Image objects.** `cargo run --locked --release -p layer-color --example object_fixture -- PHOTO.jpg OUTPUT.capy 4 shared`
  creates a photo with four image objects above it; use `unshared` for separate
  decoded sources. Run it with `--workload objects --photo-layers 2 --image-count 4
  --image-sources shared|unshared`; paint index zero is above the object layer and
  index one below it. `objects-effects` attaches Gaussian Blur to the object
  layer. `--mode object-affine` applies committed affine edits on the render
  owner; it measures atomic-edit cost, not a host transform gesture. Object
  runs also write `-cold-setup.json` and `-prime.json`, separate from the warmed
  rate runs.

## Debugging

```bash
mkdir -p artifacts/android
adb -s "$CAPY_ANDROID_SERIAL" logcat -d -v threadtime > artifacts/android/logcat.txt
adb -s "$CAPY_ANDROID_SERIAL" exec-out screencap -p > artifacts/android/screen.png
```

Workspaces are stored by `crates/layer-workspace`. Android takes the workspace
liveness lock with Bionic `flock`, because `std::fs::File::try_lock` is
unsupported on this target.

If the canvas stops updating while menus still respond, keep the app running.
Record a Perfetto trace with the SurfaceFlinger frame timeline during the
gesture, and compare canvas submissions with the canvas `SurfaceView`'s latches
and the UI layer's. Restarting the app hides the cause. Do not add device-idle
waits or reconfiguration loops before the missing completion or consumption
signal is found.

## Distribution APK verification

The GitHub APK must open without Google Play or Google services. Play App Signing
preserves the signing identity used by existing installations; Automatic
protection adds an installer and licence check that prevents this use.

[`android_apk.py`](../../tools/build/android_apk.py) downloads the
[unprotected standalone APKs](https://developers.google.com/android-publisher/api-ref/rest/v3/generatedapks/list)
provided by Play. When protection is disabled, it can use the universal APK.
It checks the actual manifest and DEX for Play licensing and Google service code,
rejects split APKs, checks the package, version, Android 12 minimum and both
64-bit renderers (ARM64 and x86-64), and verifies the signature before
publishing the download. The public signing certificate in the script matches
existing Android installations; an upload-key signature is not a substitute.
A signing-key change needs explicit upgrade testing before changing this check.

APK verification uses Java 25 and Android Build Tools 37.0.0. Play's APK
Signature Scheme v3.2 signatures use ML-DSA; Java 17 cannot verify them. The
download step selects the runner's Java 25 through `JAVA_HOME_25_X64`. For local
verification, point `JAVA_HOME` at Java 25 and prepend `$JAVA_HOME/bin` to `PATH`.

If Play supplies only unprotected splits, turn off Automatic protection for the
release in Play Console before uploading its bundle. A per-release opt-out does
not disable protection for later releases. The workflow fails rather than
publishing a protected or incomplete APK. See Google's
[unprotected APK instructions](https://support.google.com/googleplay/android-developer/answer/10183279?hl=en).

Run the packaging regression checks without credentials or a device:

```bash
python3 -m unittest discover -s tools/build -p 'test_android_*.py'
```

For local verification, set `CAPY_APK_VERSION` to the APK's version and
`CAPY_APK_PATH` to its path, then run:

```bash
python3 tools/build/android_apk.py verify "$CAPY_APK_VERSION" "$CAPY_APK_PATH"
```

Before release, test the exact download on private Android installs with and
without Google services: first launch offline, painting, import, save/reopen,
export, restart and updating an existing installation without losing drawings.
Google service independence does not
relax the [Android GPU requirements](#prerequisites).
