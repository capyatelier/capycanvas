# Capy Canvas agent guide

Capy Canvas is a painting and photo editor with a shared Rust core (`crates/`),
one Rust GPU UI toolkit (`ctk`) and apps (`apps/`) for Linux, Windows, Android,
Apple and Web, each on a thin platform shell. Read
[architecture](docs/architecture.md) before your first change. The rules below
apply to every task; the [map](#where-to-find-the-rest) points to the guides for
specific tasks.

## Hard rules

### Architecture

- Business rules, state, validation, undo history and UI text live in shared
  Rust. The ctk UI presents that state and platform shells forward native
  input; native timing and input capture stay in the shell. Never implement a
  policy once per platform.
- Fix a bug that one platform reveals in shared Rust, with a test that runs
  without a window, not with a shell workaround.
- Never wait on the GPU, block on I/O, decode images or copy pixels on a UI or
  input thread. Painting requires a hardware GPU; there is no CPU fallback.

### Code

These rules cover tests, benchmark harnesses and tools as much as production code.

- Replace, don't layer: delete superseded code in the same change, reuse existing
  helpers and harnesses, and keep refactors from adding lines.
- Fix the cause, not the symptom or the instance: no replays, retries, waits or
  special cases that hide an ordering or state bug. Remove earlier fixes that did
  not work. Add a regression test that fails without your fix and runs in its
  suite's normal command, not behind a benchmark flag.
- Delete diagnostic probes, counters, flags and report fields when the
  investigation that needed them ends; park them as patches in `artifacts/`.
- Write self-documenting code. No explanatory, narrative or temporal comments.
  No test-only switches in production types.
- Artwork stores authored data, not built-in shaders, UI metadata or GPU layouts.
  Keep stable filter/parameter/choice IDs and all values, including defaults.
  Do not add shader generations or a generic migration framework. Follow the
  [package contract](docs/reference/capy-package.md).
- Data saved by 1.0.15 or later must survive upgrades: workspaces, toolbars,
  palettes, brush settings, preferences, export presets, drawings and recovery
  copies. Never rename, reuse or remove a saved key, enum name or ID, or re-save
  a released fixture. App-state readers never ask the painter: they ignore
  unknown fields, give a field they can't read its default, drop list elements
  and map entries they can't read, and open an item whose content still can't
  be read with its fixed fallback. Reading never writes. Version copies are
  taken, best effort, before another version writes the workspace store; a
  store that can't be opened is set aside for its newest readable copy.
  Follow the [saved-state rules](docs/ui/settings.md#saving-and-loading),
  [storage preservation](docs/internals/storage.md#workspace-version-copies) and
  [released fixture checks](docs/development/testing.md#saved-data-compatibility).
  Drawings keep the package contract's closed field sets.
- Add dependencies or vendored code only when necessary, and never copy GPL code
  or another app's artwork ([publication](docs/development/publication.md)).
- Never run `cargo fmt` across the workspace; it rewrites hundreds of files that
  are not rustfmt-formatted.

### Performance

- Every motion must hold its tier's frame rate on the tier's canvas; only frames
  where something moves count. See [performance targets](docs/PERFORMANCE_TARGETS.md).
- Check every change that can affect how frames are produced against the targets,
  measure the affected rows by [its rules](docs/performance/measuring.md), and
  record before → after in the tier table; trials and per-run detail stay in
  `artifacts/`. Frame-rate work starts from a target row and runs on that tier's
  reference device; VMs and emulators can't measure it.
- Don't chase a target that `origin/main` already misses. Fix any regression
  against a matched `origin/main` control, record the shared miss, and finish
  the task; closing that gap is separate work
  ([pre-existing misses](docs/PERFORMANCE_TARGETS.md#qualification)).

### Finishing work

- Do what was asked. Offer anything else as a suggestion instead of doing it.
  Decide how you will know the task is done, and stop when that check passes.
- Done means you walked the real user journeys on every affected host, in light
  and dark themes for UI, ran the [checks for your change](docs/development/testing.md),
  and reviewed your whole diff against the [commit guide](docs/COMMIT_GUIDE.md#review-the-diff).
  Report each failure with its repro and list what you couldn't run. Reproduce a
  suspected bug or drop it; fix harness faults that block you instead of listing them.
- Until GTK is removed, a UI change is done only when the ctk app matches the GTK
  app: the parity audits in [guards and audits](docs/ui/toolkit.md#guards) pass at
  their pins and nothing new fails. GTK is removed once they reach zero.
- Plans, handoffs and history docs are not evidence that something works. Check
  the code. When you steer or review another agent, review its diffs, not only
  its results.
- Choose Windows fixtures by affected consumers: shared UI, layout and shell
  changes run `ctk-smoke`. Startup, storage, saved-data, exit and close changes
  also run `ctk-saved-data`. Fixture helper and runner changes require every
  fixture before pushing; follow the [Windows validation scope](docs/development/testing.md#windows-validation-scope).
  Fix or report failures already on `main` with their reproduction and evidence;
  never silently push past them.

### Working alongside other sessions

- Run Windows fixtures with `windows-vm.py fixtures`, which shares GPU VM sessions fairly between agents.
- Run GPU tests and benches through `tools/gpu-pick`, which takes a per-GPU lock
  and keeps them off the display GPU ([environment](docs/development/environment.md#test-state-and-processes)).
- Other people and agents commit, build and use devices on this machine and push
  to `origin/main` while you work. Use the worktree named by the user or task.
  Create another only when none is assigned or the user asks, under `/home`,
  never `/tmp` ([environment](docs/development/environment.md)).
- `/tmp` may be RAM-backed: keep builds, captures, recordings and downloads out
  of it, and prefer `/mnt/localssd`, which is scratch space safe to clean.
- Reuse build directories. Delete your scratch builds, worktrees and temporary
  files as soon as you no longer need them. Keep test evidence, not build outputs.
- Delegate routine, context-heavy verification such as test suites, scripted
  journeys and performance runs to Sonnet or Sol subagents when supported. Give
  them the worktree and commands, and ask for concise results with verbatim
  failure excerpts. A subagent does its task itself instead of delegating again.
- Never force-push `main`, `git reset --hard` or bare `git stash` in a shared
  checkout, or delete another session's worktree, branch, build, install or files.
- When your task says to push: a fix to a bug already on `main` ships alone, with
  its regression test, as soon as that test and the affected checks pass. Feature
  work is bundled into milestone commits, each with its tests. Make one commit per
  root cause, and group test-only fixes by fixture family. Several commits for one
  cause, or a commit per selector, assertion, probe, fixup or WIP step, is commit
  spam: squash locally before pushing. Install the hooks with
  `sh tools/git/install-hooks.sh`; never bypass them or add agent `Co-Authored-By`
  trailers. The [commit guide](docs/COMMIT_GUIDE.md#sharing-main) covers commit
  size, push timing, rebasing and rechecks.

### Devices and user data

- Reserve a tablet before using it and run every device command through
  `tools/devices/devices.py run` ([devices](docs/development/devices.md)). Use
  only a device you were assigned or reserved.
- Install test builds under your own application ID. Never uninstall or clear
  `art.capycanvas` or `art.capycanvas.editor`, or touch another session's
  installs, ports or browser tabs.
- Never run tests against real user settings, documents or profiles, and inject
  input only into the private test display; browser tests run in the private
  headless Mutter that `tools/private-display.sh` starts. Close only processes
  you started.

### Docs and text

- Edit a guide only when your change makes it wrong or changes how someone builds,
  tests or extends the code; name a new test or flag in one line. Fixes belong in
  commit messages and tests; logs, measurements and handoffs stay in `artifacts/`
  or `*.local.md` ([writing](docs/development/writing.md)).
- UI text uses plain words a painter knows. Don't add settings, menu items or
  explanatory text where better behaviour would do.
- All user-facing text (UI text, README, release notes, store listings, the
  website and the manual) must follow the
  [user-facing copy rules](docs/development/writing.md#user-facing-copy). Check
  every draft against them before you show it or commit it.
- Update every registered Fluent catalog when adding UI text; run the
  [localization checks](docs/ui/localization.md#adding-ui-text).

## Where to find the rest

| When you | Read |
| --- | --- |
| Start a task | [Developer guide](docs/development/README.md), [environment](docs/development/environment.md) |
| Build, run or test a client | [Linux](docs/development/linux.md), [Web](docs/development/web.md), [Android](docs/development/android.md), [Apple](docs/development/apple.md), [Windows](docs/development/windows.md), [Windows VM](docs/development/windows-vm.md) |
| Reserve or test a Windows VM or GPU | [Windows VM skill](skills/windows-vm/SKILL.md) |
| Choose the checks for a change | [Testing](docs/development/testing.md), [guards and audits](docs/ui/toolkit.md#guards) |
| Use a tablet, VM, Mac or iPad | [Devices](docs/development/devices.md) |
| Review a diff, commit or push | [Commit guide](docs/COMMIT_GUIDE.md) |
| Touch brushes, shaders or anything that moves on screen | [Performance targets](docs/PERFORMANCE_TARGETS.md), [measuring](docs/performance/measuring.md) |
| Change UI | [Workspace and UI](docs/ui/README.md), [GPU UI toolkit](docs/ui/toolkit.md); draggable UI must follow the [drag convention](docs/ui/drag-and-reorder.md) |
| Change a platform shell | [Platform integration](docs/platforms/README.md) |
| Write docs, UI text or a handoff | [Writing](docs/development/writing.md) |
| Understand a subsystem | [Technical documentation](docs/README.md) |
| Change the version or release packages | [Releasing](docs/development/releasing.md) |
| Add a dependency, vendor code or publish | [Publication](docs/development/publication.md), [vendored crates](vendor/README.md) |
