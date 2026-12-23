# Development environment

[Developer guide](README.md)

Several people and coding agents work on this repository at the same time, often
on one machine. This guide covers the shared resources they must not collide on:
worktrees, build directories, ports and test state. Tablets, VMs and Apple
hardware are in [devices](devices.md).

## Worktrees and build directories

- Use the git worktree named by the user or provided as the task's working
  directory. It is already isolated; do not create a nested or replacement
  worktree for a routine task.
  Create one only when none is assigned or the user requests one. Another session
  may be building, testing or committing in any other checkout, including the
  main one.
- Put worktrees and build directories under `/home`, for example
  `~/.cache/capy/<name>`. `/tmp` is a tmpfs whose per-user quota every session
  shares; a few Cargo `target/` directories fill it, and then every session's
  builds and tool output fail. If a worktree must live in `/tmp`, set
  `CARGO_TARGET_DIR` and the Gradle build directory under `/home`. When
  `/mnt/localssd` exists, prefer it for build directories and other heavy
  scratch files; anything there is temporary and safe to clean up.
- Keep the user's assigned worktree and follow the
  [cleanup rule](../../AGENTS.md#working-alongside-other-sessions). Never delete,
  reset or clean another session's worktree, branch, build or files.
- Set `CARGO_TERM_COLOR=never` when output goes to a log or an agent.

## Build profiles

Each entry point picks a Cargo profile. Profiles keep separate artifacts in the
target directory: the first build of a profile compiles its dependencies, and
returning to a cached profile reuses them. Prefer the entry point's profile for
repeated edit/run builds.

| Command | Profile |
| --- | --- |
| `apps/layer-linux-gpu/run.sh`, `cargo run --profile dev-perf -p layer-windows-gpu`, `apps/layer-web-gpu/run.sh` and `build.sh`, Android debug APKs | `dev-perf`: release optimization, incremental, line tables |
| `cargo test` for shared crates | `test` (unoptimized) |
| Native journeys through `tools/performance/workspace-motion.sh` | `release` |
| Apple and Windows Debug builds | `dev` |
| Windows `run.cmd`, `build.ps1` and `test-without-gpu.ps1` defaults, Apple and Windows Release builds, Android release APKs, the Linux package | `release` |
| Web package (`apps/layer-web-gpu/package.mjs`) | `web-release`: ThinLTO, one codegen unit |

`CAPY_RUST_PROFILE` overrides the Linux and Web scripts; Android also accepts
`-PcapyRustProfile`. Windows `run.cmd` and `build.ps1` accept `-RustProfile dev-perf`,
and VM fixtures accept `--profile dev-perf`, without changing their Release defaults.
Compare performance only between builds of the same profile.
`dev-perf` keeps release optimization and caches incremental workspace builds.
It uses 128 codegen units for `layer-ui` and 16 elsewhere. The small
`layer-build-info` crate supplies the revision shown in About and diagnostics.
A shared crate edit still recompiles its
consumers. `cargo check --locked -p layer-linux-gpu` avoids code generation and linking
when checking Rust changes. `CAPY_RUST_PROFILE=dev` selects an unoptimized app for
UI development; use the required optimized profile for frame measurements.
Keep profile overrides, compiler flags and the target directory stable to reuse
the same cache.

## Compilation and linking targets

`layer-web-gpu` and `layer-android-gpu` are `cdylib` libraries that the platform
build scripts turn into the Wasm module and the JNI library; the other apps are
binaries. Keep crate tests and `cargo check` on the app and shell packages.

`tools/build/profile-rust-incremental.py` times cached rebuilds after a temporary
edit to `layer-core`'s sRGB decode threshold, then restores the source. Run it on
an otherwise idle machine in your own worktree. To measure the Web build profile:

```bash
python3 tools/build/profile-rust-incremental.py \
  --platforms web --profile dev-perf --modes configured
```

The report separates cache warm-up, unchanged builds and real edits. Increasing
codegen units or reducing optimization can shorten compilation, but changes the
generated code; qualify frame performance before changing the launcher default.

## Test state and processes

- Never run tests against a user's real settings, workspaces, documents or browser
  profile. Native tests and fixtures take a fresh `CAPY_STORAGE_DIR`
  ([test storage](../internals/storage.md#test-storage)), development builds use
  their own app identity, and Web checks use their own Chrome profile and origin.
- Inject native input only into the private display that
  `tools/performance/workspace-motion.sh` starts, never into
  the desktop session. Browser tests and smokes run Chrome only on the private
  headless Mutter that `tools/private-display.sh` and `tools/cdp.mjs` start,
  with a scratch home; they refuse the session's own display.
- Close only processes you started. Match them by something unique to your run,
  such as your worktree path, never by a bare program name that also matches
  other sessions' apps.
- Pin GPU work to one GPU under its own lock with `tools/gpu-pick run bench|test -- COMMAND`
  (`gpu-pick list` shows the GPUs), or `--gpu` on `workspace-motion.sh` and
  `bench_gtk.py` and `LAYER_GPU_INDEX` for headless tests. A bench holds a GPU's
  lock exclusively and never lands on the display GPU unless you name it; a test
  holds the lock shared and uses the display GPU only with
  `CAPY_GPU_ALLOW_DISPLAY=1` when no other GPU can take it. Unpinned work keeps
  the global lock.
- `RUST_TEST_THREADS` defaults to 4 in [`.cargo/config.toml`](../../.cargo/config.toml)
  because renderer tests create a GPU device each; see [testing](testing.md#shared-rust).

## Ports and environment variables

| Variable | Used by | Default |
| --- | --- | --- |
| `LAYER_WEB_GPU_PORT` | `apps/layer-web-gpu/run.sh` dev server | 4174 |
| `CHROME` | `tools/cdp.mjs` browser tests and smokes | `google-chrome` |
| `CAPY_CHROME` | `tools/visual/` captures | macOS Chrome path |
| `CAPY_ANDROID_SERIAL` | Android scripts and docs | `emulator-5554` in `run.sh` |
| `CAPY_RUST_PROFILE` | Linux and Web scripts | `dev-perf` |
| `CAPY_STORAGE_DIR` | Native clients: one private folder for all stored files; a relative name is inside the app's temporary folder | Platform folders |
| `CAPY_CAPTURE_LANGUAGE_KEY` | Native clients: `1` makes Ctrl+Alt+Shift+L (Cmd+Option+Shift+L on Apple) show the next shipped language live, for store screenshots. Debug Android builds take it as the `capy_capture_language_key` launch extra | Off |

The package preview uses port 4173.
When another session may be serving on the same machine, pick a port nobody
else uses. `tools/devices/devices.py run` exports a per-worktree `CAPY_WEB_PORT`
and `CAPY_CDP_PORT` for this; use them for dev servers and forwarded tablet
Chrome sessions.
