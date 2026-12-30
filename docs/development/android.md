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
| Data | `filesDir` | `workspaces/` with palettes, `color-profiles/`, `papers/`, `fonts/` |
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

Debug APKs use the [`dev-perf` Rust profile](environment.md) with optimization
level 3, incremental compilation and line tables for source-level profiling.
Release APKs use `release`. Set `CAPY_RUST_PROFILE` or pass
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
clears. `DocumentsTest` saves into and deletes from its own document provider while that is offline, still loading
or breaks off a write. Run them on a reserved tablet through `tools/devices/devices.py run`:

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
gesture, and compare canvas submissions with the canvas layer's latches; the
canvas frame also carries the UI. Restarting the app hides the cause. Do not add device-idle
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
