# Windows development

[Developer guide](README.md) · [Platform integration](../platforms/README.md)

The Windows client is the GPU UI app, [`layer-windows-gpu`](../../apps/layer-windows-gpu):
the shared Rust editor and interface on `ctk-win32`, rendering through wgpu on
D3D12. Releases ship it as `CapyCanvas.exe` with the release identity.

## Prerequisites

On Windows 11, install:

- [Visual Studio Build Tools](https://aka.ms/vs/18/stable/vs_buildtools.exe): select
  **Desktop development with C++**, the MSVC x64/x86 build tools (v143 or v145)
  and **Windows 11 SDK (10.0.26100.0)**. For ARM64 builds also select
  **MSVC C++ ARM64 build tools** (`Microsoft.VisualStudio.Component.VC.Tools.ARM64`).
  The full Visual Studio IDE is unnecessary.
- [Rust stable](https://www.rust-lang.org/tools/install) with an MSVC host
  toolchain. An existing x64 Rust host can cross-compile the native ARM64 app;
  add its target with `rustup target add aarch64-pc-windows-msvc`. Add
  `x86_64-pc-windows-msvc` when building x64 from an ARM64 Rust host.

Unless `nuget.exe` is already on `PATH`, download the official CLI to the location
the build script searches:

```powershell
New-Item -ItemType Directory -Force "$env:USERPROFILE/.local/tools/nuget" | Out-Null
Invoke-WebRequest https://dist.nuget.org/win-x86-commandline/latest/nuget.exe `
  -UseBasicParsing -OutFile "$env:USERPROFILE/.local/tools/nuget/nuget.exe"
```

In-place native paint writes require the adapter extension and read/write
storage support for both RGBA and coverage float textures. Windows uses the
shared renderer capability check when requesting device features.

The app prefers a supported GPU driving the window's display; Windows Graphics settings choose another GPU.
SDR displays use 8-bit sRGB swap chains; supported HDR displays use FP16 scRGB.
Painting and the interface need a hardware D3D12 GPU. On Linux, [Windows VMs](windows-vm.md)
build the client and run its tests; UI fixtures run on the
[hardware GPU pool](windows-vm.md#hardware-gpu-pool). [Devices](devices.md#windows)
lists the physical Windows hardware.

## Build and run

From the repository root, in a Visual Studio developer shell:

```powershell
cargo run --locked --profile dev-perf -p layer-windows-gpu
```

`tools/windows-vm/build.ps1 -OutputDirectory <dir>` builds the app with
`capy-photo-reader.exe` and the pinned DXC compiler beside it, as fixtures use it;
`-ReleaseIdentity` gives it the released folders.

### Where files live

[App storage](../internals/storage.md) describes each kind of file. The app
resolves every folder once at startup, in
[`storage.rs`](../../crates/layer-windows-common/src/storage.rs): a process with
package identity uses its package's `ApplicationData` folders, and every other
build uses Known Folders named for its build.

| Files | ZIP or installer | Development build | Microsoft Store |
| --- | --- | --- | --- |
| Preferences, export presets | `%APPDATA%\CapyAtelier\CapyCanvas` | `%APPDATA%\CapyAtelier\CapyCanvas-Dev` | `LocalState` |
| Workspaces and palettes, color profiles, editing sessions | `%LOCALAPPDATA%\CapyAtelier\CapyCanvas` | `%LOCALAPPDATA%\CapyAtelier\CapyCanvas-Dev` | `LocalState` |
| Cache | `%LOCALAPPDATA%\CapyAtelier\CapyCanvas\Cache` | `%LOCALAPPDATA%\CapyAtelier\CapyCanvas-Dev\Cache` | `LocalCache` |
| Parked drawing tabs, copies of opened `.capy` files, clipboard images | `%TEMP%\CapyCanvas` | `%TEMP%\CapyCanvas-Dev` | `TempState` |

The Store folders are under `%LOCALAPPDATA%\Packages\<package family name>`.
A beta build (`CAPY_BETA_VERSION` set) uses `CapyCanvas-Beta` in place of
`CapyCanvas`, so the beta installs beside the regular app with its own settings.
Only [`package.ps1`](#portable-zip) builds with the `release-identity` feature, so
a development build never opens an installed app's files or windows. The MSIX
holds that same build; with package identity it writes only to its package
folders, so MSIX file-system virtualization never redirects its files and cannot
split the workspace database from its `-wal` and `-shm` files. Uninstalling the
Store app deletes its folders; deleting the ZIP's folder or uninstalling the
installer build leaves them.
Nothing is written beside the executable; opt-in trace files go to the working
directory.

`CAPY_STORAGE_DIR` replaces all of these with `config`, `data`, `state`, `cache`
and `temp` in one absolute folder ([test storage](../internals/storage.md#test-storage)).
Unit tests that write app storage fail without it.

One process owns each installation's storage, as on the other platforms. Every
later launch, with or without files, hands itself to that process through a
message-only window named for its storage folders, then exits. Files open in the
frontmost window; a launch without files opens a new window. A launch waits up to
a minute for an instance that is still starting or closing. Builds with different
storage never hand launches to each other.

### Environment switches

| Variable | Effect |
| --- | --- |
| `CAPY_STORAGE_DIR` | Absolute folder replacing every [app folder](#where-files-live). Test and review runs use a fresh one under `artifacts/windows`. |
| `CAPY_LATENCY_TRACE=1` | Bounded input and presentation timing capture written to the working directory. |
| `CAPY_TRACE_SHADER_JOBS=1` | Logs pipeline compile durations to stderr. |

## Package

### Portable ZIP

Build a Windows 11 ZIP for the PC's native architecture from a committed
checkout, then check it on an unlocked desktop. `package.ps1` requires Node.js on
`PATH` to generate `packaged/` (`packaged-files.json`, `credits.json` and
`models/selection.bin`) through `tools/build/packaged-files.mjs`; normal
development builds do not need Node.js and omit packaged files (use
`package.ps1` when testing Credits or Snap to edges).

```powershell
./apps/layer-windows-gpu/packaging/package.ps1
./apps/layer-windows-gpu/packaging/test-launch.ps1 -Executable <extracted>\CapyCanvas\CapyCanvas.exe
```

Releases ship the GPU UI client, `layer-windows-gpu`, as `CapyCanvas.exe`.

Pass `-Architecture arm64` or `-Architecture x64` to `package.ps1` to choose
explicitly. ZIP, installer and MSIX names include `windows-arm64` or
`windows-x64`. The converters take their architecture from the portable manifest;
an ARM64 installer refuses to install on a different PC architecture.

The packager runs a cargo release build with the release identity, adds
`capy-photo-reader.exe`, the pinned DXC `dxcompiler.dll`, the app-local Visual C++
runtime and all notices,
and records every payload file's size and SHA-256 in `package-manifest.json`. The packager
selects the target's runtime and DXC binaries and dependency notices, and rejects
EXE/DLL files whose PE architecture does not match the manifest. MSIX conversion
preserves that architecture in `ProcessorArchitecture`.
CRT collection selects compatible binaries from the redistributable directory,
which can also contain ARM64EC companions that native ARM64 cannot load.
Portable packaging and both converters reject the development-only WARP runtime.
It assembles the archive twice and requires identical hashes. Output stays under
ignored `artifacts/windows/distribution`. `-SkipRestore` reuses restored packages;
uncommitted changes need `-AllowDirty`, which marks the package as a development
build. `-SignArguments` passes its values to `signtool sign` for `CapyCanvas.exe`
and `capy-photo-reader.exe` before the payload is inventoried, for example
`-SignArguments /sha1,<thumbprint>,/fd,SHA256,/tr,<timestamp URL>,/td,SHA256`
from a Visual Studio developer shell. The launch test uses an isolated profile
and waits for the window and the workspace store before closing the app.

Deployment follows Microsoft's [Visual C++ redistribution guidance](https://learn.microsoft.com/en-us/cpp/windows/redistributing-visual-cpp-files).

### Installer

Convert a portable build into a per-user setup program for direct downloads,
then install it, start the installed app with a `.capy` drawing, and uninstall it
on a private desktop:

```powershell
./apps/layer-windows-gpu/packaging/package-installer.ps1 -PortableResultFile <portable-result.json> -TestIdentity
./tools/windows-vm/test-desktop.ps1 -Script ./apps/layer-windows-gpu/packaging/test-installer.ps1 -Parameters @{ResultFile='<installer-result.json>'}
```

[`installer.nsi`](../../apps/layer-windows-gpu/packaging/installer.nsi) installs into
`%LOCALAPPDATA%\Programs\Capy Canvas` without administrator rights, adds a Start
menu shortcut and an Apps entry, and opens `.capy` drawings with the app. Setup
replaces an earlier version in place and asks the painter to close a running app
first; uninstalling removes the program, its shortcut and file type, and keeps
preferences, workspaces and editing sessions. The packager downloads the pinned
NSIS 3.11 release into `artifacts/windows/tools` and checks its SHA-256. The
installer uses NSIS's zlib/libpng-licensed stub and zlib compression, not the
LZMA module, which is under the Common Public License. It builds the setup
program twice and requires identical bytes, and versions it like the MSIX.
`-TestIdentity` gives the program, uninstall entry and file type a separate name
so a test never replaces an installed app, and a beta installs as
**Capy Canvas Beta**; both keep the default app for `.capy` files, and
`test-installer.ps1` refuses any installer that would replace the regular app.
The check verifies the installed files, Apps entry, shortcut and registered file
type command, starts the test app directly, checks that setup refuses to replace
a running app and reinstalls a closed one, then uninstalls it. This same-version
replacement does not verify updating from the preceding release.
Launching a closed app with a drawing needs a hardware GPU;
the `ctk-smoke` fixture covers it. After the repeat-build check,
`-SignArguments` builds the setup program once more with NSIS signing its
uninstaller, then signs the setup program, with the same `signtool` values as the
ZIP.

### MSIX

Convert a portable build into an unsigned MSIX, using the portable `result.json`,
from an STA PowerShell session (Windows PowerShell 5.1 or PowerShell 7):

```powershell
./apps/layer-windows-gpu/packaging/package-msix.ps1 -PortableResultFile <portable-result.json>
./apps/layer-windows-gpu/packaging/test-msix.ps1 -ResultFile <msix-result.json>
./apps/layer-windows-gpu/packaging/test-launch.ps1 -Executable '<unpacked>\CapyCanvas.exe'
```

`test-launch.ps1` starts an app with a private profile, waits for its window,
workspace store and canvas, then closes it and requires exit code 0. With
`-WithoutGpu` it instead requires the shared GPU notice (`common-gpu-unsupported`)
in a native message box and exit code 3 after it is dismissed. The release
workflow runs `-WithoutGpu` on the unpacked x64 MSIX and the extracted x64 ZIP,
because hosted runners have no hardware GPU; the `ctk-smoke` fixture covers the
hardware launch before a release. ARM64 packages are cross-built on the x64
runner and can't run there; the release smoke launches them on an ARM64 device.

The app runs as a `packagedClassicApp` at `mediumIL` with `runFullTrust` and
keeps its files in the package's [app data](#where-files-live); the converter
refuses a portable build without the release identity. The manifest declares the
languages in the shared shipping inventory (`SHIPPED_LANGUAGES`), and
`test-msix.ps1` checks that they and the indexed names match the shared catalogs.
Package and launcher display names use a
MakePRI index generated from `common-app-name` in the shared catalogs. The index follows
[Microsoft's manifest localization workflow](https://learn.microsoft.com/en-us/windows/uwp/app-resources/using-mrt-for-converted-desktop-apps-and-games).
Output
stays under ignored `artifacts/windows/msix`. The package version is the
workspace version with a fourth part of 0, and the Store requires a nonzero major
part; `-AllowDirty` works as for the ZIP.
MakeAppx writes wall-clock ZIP timestamps, so `normalize-msix.ps1` rewrites only
their date and time fields and refuses signed packages. Never normalize after
signing. The default identity is the one Partner Center assigned the Store app:
`CapyAtelier.CapyCanvas`, publisher `CN=25C3FE75-9C78-42B1-91A5-2D7CD498E9E7`.
The Store signs uploads; to sign elsewhere, pass `-Publisher` to match the
certificate's subject.
The package must be
[signed before distribution](https://learn.microsoft.com/en-us/windows/msix/package/signing-package-overview).

For a local install test, `-UnsignedTestIdentity` appends `.Test` to the identity
and uses Microsoft's unsigned-test publisher. Installing it
[needs Administrator PowerShell](https://learn.microsoft.com/en-us/windows/msix/package/unsigned-package):
`Add-AppxPackage -Path <test.msix> -AllowUnsigned`. Remove the test package
afterwards.

## Test

From Linux, `tools/windows-vm/windows-vm.py check` builds the app and runs
`cargo test -p ctk-win32 -p layer-windows-gpu -p layer-windows-common` on Windows,
and `windows-vm.py gpu-check` runs the renderer and GPU UI tests on a hardware
card. `windows-vm.py fixtures` runs the UI fixtures in
[`tools/windows-vm/fixtures`](../../tools/windows-vm/fixtures) on the shared GPU
sessions; `smoke` selects `ctk-smoke`:

- `ctk-smoke` launches the app with a private profile, waits for its window and
  workspace store, changes a preference in Preferences, draws a stroke with
  injected pen input, saves the drawing through the file dialog, relaunches with
  the drawing and checks that the drawing opens and the preference kept its value.
- `ctk-saved-data` starts from a damaged workspace store and from a 1.0.15
  version copy, and checks the shared notices, the kept damaged copy and the
  restored copy across restarts.

Fixtures need a hardware GPU; the software adapter can't run the GPU UI.
