# Testing

[Developer guide](README.md)

Shared tests check document, editor and toolkit rules without a window. Shell
and host tests check native input and operating-system services. GPU tests check pixels and rendering cost on a
hardware GPU. Device tests check real pen, touch and display behaviour. None
substitutes for another: injected input does not exercise the OS pen driver, a
software adapter or small desktop fixture does not qualify hardware rendering or
a tier's performance, and window-free tests do not establish host coverage.

Ordinary CI runs only when dispatched (`gh workflow run ci.yml --ref <branch>`).
It runs the window-free shared suites, the Wasm check and the license check.
The release workflow adds platform builds, packaging, script suites and software-adapter tests
([release validation](releasing.md#release-validation)). Neither replaces the
hardware checks and journeys for your change.

## Checks by change type

Run every row that matches your change and the area checks under
[Shared Rust](#shared-rust) and [UI and input](#ui-and-input), then walk the
affected user journeys on each affected host in light and dark themes. Scope
Cargo commands with `-p`; `cargo test --workspace` pulls in GPU and platform
crates that a given machine may not be able to run.

| Change | Checks |
| --- | --- |
| Shared Rust (`layer-core`, `-engine`, `-ui`, `-workspace`, `-color`, `-render`) | `cargo test --locked -p <crate>` for each changed crate, then `cargo check --locked -p layer-linux-gpu --tests` and `cargo check --locked -p layer-web-gpu --target wasm32-unknown-unknown` for the consumers. |
| Any crate under `crates/` | The host suites, which check the state and frames shared code hands each host and run on any OS with a GPU: `tools/gpu-pick run test -- cargo test --locked -p layer-host --lib`. They gate every shared change, even when no journey on that host does. When your change makes one of their tests out of date, update it in the same commit. |
| Renderer, shaders or runtime filters | `cargo test --locked -p layer-render-wgpu <filter>` and `-p layer-host` on a hardware GPU. Frame-path changes need [measurements](#performance). |
| Pen prediction or stroke placement | `cargo test --locked -p layer-engine --features prediction-bench`, then `cargo build --locked -p layer-engine --release --features prediction-bench --examples` and `python3 tools/prediction/replay-bank.py --output artifacts/strokes/bank --analyze --check`. |
| Linux | `cargo test --locked -p layer-linux-gpu` and `-p layer-linux-common` (includes the confined `photo_reader` integration test), then each affected journey on the private display: `bash tools/performance/workspace-motion.sh gpu-wayland --native-test=<name>`, adding `--tablet` for pen journeys ([Linux](linux.md#tests)). |
| ctk, `layer-ui-kit`, `layer-ui-app` or `layer-ui-owner` | `cargo test --locked -p <crate>` for each changed crate: `ctk` runs `pattern_guards`, `layer-ui-kit` the style rows and boundary guard, `layer-ui-app` the action inventory, structure audit, claim table and layering guard ([guards and audits](../ui/toolkit.md#guards)). Pinned audit counts only shrink. Also run `cargo test --locked -p layer-ui --test change_guards`, which reads the sources of `layer-ui`, `layer-ui-app`, `layer-ui-owner`, `layer-workspace` and `layer-host`. |
| GPU UI journeys | `cargo test --locked --release -p layer-ui-driver --test headless_journeys`, `--test capy_film` for the [film tool](stroke-recording.md#filming-the-whole-app), and `--test device_loss` for GPU device loss, a separate binary because it destroys the shared device. A run that hangs or crashes at exit has failed. |
| Web | The [unit tests](web.md#tests), the ctk smokes in [Web](web.md#build-and-run) affected by the change (headed, hardware WebGPU), and `python3 tools/compat/run.py web` for workspace storage. Packaging changes: `node --test apps/layer-web-gpu/package.test.mjs` and `node apps/layer-web-gpu/smoke/package-smoke.mjs` ([packaging](web-packaging.md#preview-and-test)). |
| Android | Without a device: `./gradlew :gpu:assembleDebug :gpu-test:assembleDebug -PcapyAbi=arm64-v8a` in `apps/layer-android` and `cargo ndk -t arm64-v8a clippy --locked -p ctk-android -p layer-android-gpu`. On a reserved tablet, through `tools/devices/devices.py run`: `./gradlew :gpu-test:connectedDebugAndroidTest "-PcapyApplicationId=$CAPY_APPLICATION_ID"`. Read `OK` or `FAILURES!!!`, not the exit status ([Android](android.md#device-tests)). |
| Android distribution | `python3 -m unittest discover -s tools/build -p 'test_android_*.py'`, then the [APK release checks](releasing.md#android-apk) on devices with and without Google services. A local build does not verify the APK that Play processes. |
| Apple | Anywhere: `python3 -m unittest discover -s apps/layer-apple-gpu/tests -p 'test_*.py'` for the release scripts. On a Mac: `apps/layer-apple-gpu/simulator-smoke.sh` and the `native_journey` example ([Apple guide](apple.md#tests)). The iOS simulator renders the canvas through the Float32 texel fallback; hardware filtering, Pencil and timing need a physical iPad. |
| Windows | From any OS: `cargo test --locked -p layer-host -p layer-ui -p layer-workspace -p layer-windows-gpu --lib`. From Linux, `tools/windows-vm/windows-vm.py check` and `fixtures <name>`, which runs in [shared GPU sessions](windows-vm.md#shared-gpu-sessions); a configured [VM GPU pool](windows-vm.md#hardware-gpu-pool) also supports `gpu-check` and `fixtures --hardware-gpu <name>`. HDR output, physical input and performance targets require the corresponding reference hardware ([Windows](windows.md#test)). |
| Image codecs or color references | The affected Rust suites, the reference generators in `tools/validation/` as the Arch job in `.github/workflows/release-checks.yml` builds and runs them, and the [fuzz targets](#fuzzing-untrusted-input). The remaining ignored color tests need the pinned libavif 1.3.0 qualification SDK or external HEIF references. |
| Dependencies or `Cargo.lock` | `cargo deny --locked check advisories bans licenses sources` ([publication](publication.md)). |
| Scripts under `tools/` | `python3 -m pytest tools/<dir>`, or `node --test` on the script's `.test.mjs`. |
| Docs only | Check every link, path, command and test name you wrote or whose target you changed. |

## Windows validation scope

Direct Windows library tests on Linux require a fresh absolute `CAPY_STORAGE_DIR` and `-- --test-threads=1`; `test-without-gpu.ps1` supplies these for Windows runs.

The GPU UI fixtures live in `tools/windows-vm/fixtures` and need a hardware GPU,
so they run in shared GPU sessions or with `--hardware-gpu`, never on WARP.

| Change | Windows fixtures before pushing |
| --- | --- |
| Shared UI state, layout, Windows shell or host Rust, input and presentation | `smoke` (`ctk-smoke`). |
| Startup, storage, saved data, process exit or close | `ctk-smoke` and `ctk-saved-data`. |
| Fixture scripts, `CtkFixture.ps1` or the runner | Every fixture, `tools/windows-vm/test-fixture-routing.ps1` on PowerShell 7 and Windows PowerShell 5.1, and the Python suite in `tools/windows-vm`. |

Record first-attempt failures with the selector, exact error and evidence path;
a retry is diagnostic evidence, not a passing result. Fix or report failures
already on `main` before pushing. Do not remove a known failure until its
original assertion passes with the fix. Follow the
[Windows fixture notes](windows.md#test).

## Shared Rust

The table names the tests for areas whose coverage is not obvious from the
module layout. Run them with the row for the crate above; GPU tests need a
hardware GPU, and Web, Android, Linux and Windows names are journeys run as their
host guide describes.

| Area | Checks |
| --- | --- |
| Session persistence | Core `package::session`, `package::session_transfer`, `package::session_store` and `persistence_tests`; UI `session_recovery` and `recovery`; affected native restore/close fixtures; `node apps/layer-web-gpu/restart-store.test.mjs`, `node apps/layer-web-gpu/smoke/recovery-smoke.mjs` and `leave-smoke.mjs`. Keep the [regression checks](../internals/session-recovery.md#regression-checks). |
| Memory diagnostics | UI `stats::tests`, `readout::tests` and `localization_catalog_tests`; renderer `memory_sample::tests` and `display_memory::tests`. |
| Workspace layout history | `layer-workspace` `history_tests` (SQLite and browser stores) and UI `workspace::tests`. |
| Workspace version copies | Native `sqlite::snapshots::tests` and shared `snapshots::tests` cover version changes, failed copies, legacy preservation, retention and transaction aborts. |
| Workspace startup | `workspace_controls_become_ready_with_the_restored_layout_on_every_platform`, UI `renderer_lifecycle::tests::launch_` and `notices_raised_under_the_launch_cover_wait_for_its_reveal`. |
| Artwork, filters and file format | Core `package::effect_records`, `package::codec` and `package::session` with the fixed [`builtin-contracts.json`](../../crates/layer-core/src/package/codec/fixtures/builtin-contracts.json) and [`authored-filters.capy`](../../crates/layer-core/src/package/codec/fixtures/authored-filters.capy); on hardware, `saved_artwork_render_contracts` and `saved_angular_filter_render_contracts` with `-- --nocapture`. |
| Vector layers | `vector::tests`; on hardware, `saved_vector_render_contract`. |
| Vector face Fill | Core `authored::vector`, UI `vector_line_tests`. Release `vector_face_busy_page` measures the 2,002-path Off, Auto and search-miss gates, and `vector_fill_busy_page_timings` measures press/lift dispatch and each fixed-reach slot; renderer `vector_reference_line_middle_tracks_pressure_stroke_centrelines` checks raster fill against pressure-stroke centre lines. |
| Vector mask tracing and enclosure | Core `authored::vector::trace` and `selection_coverage_samples`; engine `vector_stroke`; UI `vector_line_tests` and `enclose_fill_checks`. Release `trace_and_fit_large_region_budgeted` measures the TCL 8 ms per-call trace/fitting budget. |
| Pointwise color adjustments | Core `color_adjustment_schema_tests`; UI Colorize and Threshold Properties tests; renderer `native_effects::color`, `scale::tests::color_effects` and `filter_weights_preserve_exact_original_and_signed_output_endpoints`. |
| Spatial filters | `scene::scale::tests::effects::gaussian`. |
| Shadows/Highlights, Clarity, Dehaze | UI `effect_analysis_tests`; renderer `snapshot::tests::local_adjustments`, `effect_analysis_lease_tests` and `local_tone`. |
| Color Lookup | `lut3d_tests` in `layer-core`, `layer-ui` and `layer-render-wgpu`. |
| Levels, Curves and scopes | `artwork_statistics_tests`, `levels_statistics_tests` and `curves_calibration_tests`. |
| Fill line geometry | Renderer `enclose_fill_geometry*`; lower a grainy brush's limit in `enclose_fill_geometry_dry_presets_at_each_pressure` when fills improve. |
| Fill anti-aliased edges | Renderer `enclose_fill::edges`. |
| Fill cache | Renderer `region_cache_`, `background_cache_prepares_query_recipes_before_becoming_idle`, `end_storage_scales_with_canvas_area_and_fits_61mp`, `native_stroke_publication_keeps_prepared_reference_pages_and_matches_fresh_masks` and `command_mask_reuse_preserves_fractional_coverage_and_placement`; layer-host `fill_drag_stop_at_colors_keeps_the_press_region_under_its_own_preview`. |
| Fill areas and Paint unfilled | Renderer `enclose_fill::fill_areas`, shared UI `enclose_fill_checks`. |
| Flat All Areas | Renderer `flat_areas_tests` (24/61 MP rows use `--ignored`); UI `flat_all_areas`. |
| Fill texture | `native_fill_texture_matches_contact_and_flat_pixels_through_history`. |
| Gradients | Core `gradient`; UI `shared_gradient`. |
| Layer color modes and Add Filter | Core `saved_reduced_color_layers_keep_modes_channel_counts_and_samples`; color `fixed_reduced_color_layers_preserve_modes_and_alpha_through_document_depth_changes`; renderer `layer_color_modes` and `reduced_color`; UI `filter_drawer_tests`. |
| Dither Spread, Scatter, Crystallize | UI `artistic_cell_contract`. |
| Export Again | UI `export_again_tests`. |
| Paper | UI `a_late_library_read_cannot_replace_a_newer_paper_choice` and `scaling_paper_preserves_the_pending_library_choice`; host `changing_paper_texture_holds_early_strokes_until_the_new_binding_is_ready`. |
| Liquify | Renderer Liquify tests. |
| Transforms and capture | Renderer `pixel_transform::program_tests`, `scene::capture_readiness_tests`, `captures_release_the_source_pages_of_finished_regions_under_a_tight_shared_ledger`, `staged_off_canvas_captures_prepare_constant_paper_and_keep_its_frame_extent`, `scene::scale::tests::source_progress` and `correction_gather_`; `transforms_the_shared_page_check_admits_always_plan`. |
| Merge across raster pages | `merging_trimmed_crossings_preserves_ink_across_raster_pages` on hardware and the Windows software adapter. |
| Pipeline and shader preparation | Renderer `startup::platform::tests` (compiler scheduling), `dry_material::tests`, `shader_limits::tests` and `reduction_samplers_live_with_records_not_page_views`; host `dry_brushes_never_compile_while_painting_any_pose` in a debug build. |
| GPU limits and native writeback | `upload_capacity_tests` and `levels_statistics_tests`. |
| Saved watercolor and direct paint | `erase_tests`, `placement_material_tests` and `page_zero_copies_reclear_both_formats_and_reduced_extents`; `direct_contact_paint_and_erase_match_destination_deposition` with `--ignored` on hardware float32 blending. |
| Display caches, previews and contacts | Renderer `scene::scale::tests::display_oracle`: seeded host packet streams whose presented frames must match a level-0 reference render, or sit in a pending cell repaired within eight frames after any injected fault clears that never shows an older accepted state than it already showed, and whose renderer never waits with nothing outstanding while it differs; a case's `Fault` holds a compile, evicts sources, refuses cells, drops an encoder or moves the view at a seeded frame. Add a brush as one `Brush` constant and one case. |
| Presentation and submission | The vendored wgpu-core surface tests with `RUSTFLAGS='--cfg wgpu_validate_locks'`, with and without the `trace` feature ([vendored crates](../../vendor/README.md)); renderer `submission::tests`. Measure navigation and brush rows separately. |
| Pen tilt | Engine `projected_tilt` and `dry_pose_keys_use_physical_inclination_independent_of_azimuth`. |
| Panels, bridges and squircles | Shared `panel_bridges::tests` and `divider_geometry_`; renderer `panel_geometry::tests`. |
| Paint selection on starter paintings | Hardware GPU `cargo test --locked -p layer-render-wgpu --test selection_scenes -- --nocapture` (`SELECTION_SCENES=all` runs all 7 gestures per object). |

Tab sizing: `cargo test --locked -p layer-ui tab_measurement_tests`.

### Saved data compatibility

**Extensive compatibility run.** Use `python3 tools/compat/run.py rust`, `upgrade`,
`downgrade`, `web`, `app-data` or `windows` (`all` runs them all) without a GPU.
`--releases` takes comma-separated
tags and defaults to every stable tag from v1.0.15 onward. `--work` holds private
storage and builds; reports and check logs remain there, while `--keep` also
retains generated inputs and build scratch. Upgrade and downgrade run only the
four CPU Cargo generators; committed app-rendered preview fixtures are covered
by `rust`. Releases without
generators or external-input tests print their skip reasons. The normal
`external_compat_inputs_load` tests accept `CAPY_COMPAT_IN` without comparing
expectations. `web` serves a minimal Wasm/IndexedDB page in headless Chrome with
`--disable-gpu`; it never loads the editor. `app-data` checks released data folders
through native startup; repeat `--app-data DIR` to report on copies of other
folders. User-folder outcomes are reported without failing the run. Run the
shared checker directly on a copy with
`cargo run --locked -p layer-workspace --features native --example check-saved-data -- DIR`.
`windows` runs the registered `saved-data` fixtures on one CPU-pool runner;
without a configured Linux/KVM pool it prints `SKIP`. The manual Compatibility
workflow accepts comma-separated `releases` and `modes` (both default to `all`),
keeps each mode's report and logs, and calls Windows readiness on hosted WARP.
Android remains a local `:gpu-test` `SavedStateTest` journey on a
reserved tablet; there is no Android compatibility job in GitHub Actions.

`release_fixtures_load_without_loss` in `layer-workspace` (with `--features native`),
`layer-core`, `layer-ui` and `layer-host` opens released inputs through the real
store, import and recovery readers and compares reviewed authored values and
resource/preview digests, including save/reopen and session history.
CI enables the native workspace cases and runs the paper compatibility tests
separately without a GPU. The pre-push hook runs the released-input guard over
every pushed range, and CI runs it over the commits since `origin/main`, both
with full history so intermediate input edits cannot hide behind a later restore.

`generated_compat_fixtures_load_without_expectations` runs the workspace and core
fixture generators in private temporary storage and reads every generated input
through the release loaders without expectation files; output excludes markers
and locks. A generator writes inputs in a form an earlier release may not know
under `newer/`: a `.capy` there may open view-only when it copies byte for byte,
and the workspace loader skips the folder. For layer-core inputs,
`generated_inputs_every_release_opens_use_only_released_fields_and_filters` names
every saved field and built-in filter outside `newer/` that the 1.1.0 inputs lack.
Without `CAPY_RELEASE_VERSION`, as in `downgrade`, the workspace generator's
toolbar keeps only brushes the 1.0.15 inputs use, and the workspace test checks
that.

`generated_saved_documents_set_every_field` (UI) checks non-default saved fields,
including serde omissions; `generated_fixtures_cover_every_saved_value` (core)
checks portable saved values and private-only session fields.
`released_saved_names_still_read` (UI) reads each enum name and ID in every
release's `saved-names.json` on its own, without the lenient readers;
`generated_fixtures_cover_every_saved_name` requires the generated
`workspace-layout.json` to use every name the current ledger lists.

`saved_documents_tolerate_missing_and_unknown_fields` in the affected suites
removes defaultable app-state options and adds unknown struct fields; required
identities and structure still fail validation. Closed artwork records keep
their strict package acceptance tests.
`an_unreadable_saved_value_reads_as_if_it_were_absent` (workspace) replaces
each released list element and field in turn with a value no build wrote and
requires the same result as removing it.

`the_beta_library_opens_whole`, `the_beta_library_paints_as_it_did` (UI),
`a_beta_store_opens_and_finishes_its_waiting_brush_changes` (workspace) and
`every_beta_brush_file_brings_its_brushes_back_as_they_were` (host) read the
brush library, web store and brush files of the 1.2 beta in
`crates/layer-host/tests/compat/1.2.0-beta/`. The host test,
`the_first_library_with_recipes_opens_and_paints_as_it_did` (UI) and
`the_first_store_with_recipes_opens_and_finishes_its_waiting_brush_changes`
(workspace) read `1.2.0-beta-recipes/`, saved by the first beta with brush
recipes: never regenerate it.

Inputs live in each crate's `tests/compat/<release>/`, written by that release's
code and never edited or resaved. Expectations live separately under
`tests/compat/expected/<release>/`; `CAPY_BLESS=1` rewrites only expectations.
Review the first expectation against the source input field by field, including
references and resource bytes, before accepting it. Later expectation diffs get
the same review as code. Commit reviewed expectations with the
[compatibility explanation](../COMMIT_GUIDE.md#commit-messages).
The [push guard](../COMMIT_GUIDE.md#hooks-and-attribution)
enforces immutable inputs; the [release procedure](releasing.md#saved-data-fixtures)
adds new ones. Never freeze old Rust types or change an input to hide a regression.

### Writing shared tests

- **Test threads.** Renderer tests create and destroy their own GPU device, so
  [`.cargo/config.toml`](../../.cargo/config.toml) runs four test threads unless
  `RUST_TEST_THREADS` or `--test-threads` says otherwise. Some Linux drivers
  limit live Vulkan devices per process or deadlock when many threads create and
  destroy devices; use `--test-threads=1` for device-heavy filters. Headless
  renderers keep one wgpu instance for the process lifetime, because reloading
  the driver eventually exhausts static TLS.
- **Software adapter.** `layer-render-wgpu` unit tests and `software-adapter-tests`
  builds accept a CPU adapter when `LAYER_TEST_SOFTWARE_GPU=1` is set. Those runs
  check numbers only; production hosts always require a hardware GPU. Run
  `raster_capture_waits_share_the_selected_gpu_budget` with and without
  `--features software-adapter-tests` after changing feature forwarding. The
  Windows runner is described in the [Windows guide](windows.md#test).
- **Long audits.** Keep each test under about 25 s on its own. Split a long
  `layer-ui-app` audit into `shards!` tests over its rows (`src/tests.rs`) or
  one test per preset, platform or case, and check whole-audit pins in their
  own test.
- **Fixed fixtures.** File-format changes read the checked-in
  `crates/layer-core/src/package/codec/fixtures` files, then edit, save and
  reopen them. Never regenerate fixture inputs from the current writer. When a
  representation that never shipped is replaced, move its value and resource
  assertions to a current-design fixed fixture without a conversion reader
  ([package contract](../reference/capy-package.md#fixtures-and-acceptance-cases)).
- **Render baselines.** The saved artwork, angular filter and vector contracts
  compare against fixed linear RGBA F32 images in
  `crates/layer-render-wgpu/src/fixtures`, captured with Vulkan on an NVIDIA RTX
  PRO 6000 Blackwell; each index row holds its case's tolerances. Other hardware
  backends qualify against the same inputs and tolerances, and a CPU adapter is
  rejected. There is no baseline-update mode: a change beyond tolerance needs a
  regression fix or a new authored data version with a converter and an
  unchanged-file regression. A reviewed appearance change to an evolving
  procedural filter under the [package policy](../reference/capy-package.md#adding-controls-after-ga)
  replaces only that filter's rows.
- **Shared helpers.** Use `session::test_support` for `layer-ui` Recorder
  fixtures, action dispatch, pointer records, selections and document-space pen
  input; platform overrides belong there, not in production sessions. Photo
  writer tests use `photo::test_support::assert_provider_failure`; presentation
  tests create surfaces with the renderer's `create_target`.
- **Settle before reading.** Completed-stroke fixtures wait for
  `has_pending_document_edits` to clear before reading pixels or starting
  another edit: draining input does not publish delayed pen-up work, and a
  smoothed pen-up, or one still awaiting sensor updates, settles for 32 ms.
  Observe a frame before asserting that no ink was deposited. Undo availability
  reports history entries, not raster backing readiness. Native GPU fixtures fit
  the current viewport and project authored points through that camera.
- **Previews.** Check a moving preview in the display cache: document export
  readback rebuilds a full-resolution result instead.
- **Cold devices.** Readiness and cold-capture tests use a fresh device; a warm
  native device can hide missing preparation.
- **Storage.** Storage-folder tests pass the override and platform folders
  explicitly and must hold under a private `CAPY_STORAGE_DIR`. SQLite fixtures
  canonicalize paths before `rusqlite::Connection::open`, as the store does; on
  Windows run them in a private directory whose database paths exceed 260
  characters.
- **Shaders.** Pass only the pipeline constants an entry point uses, because
  Safari rejects unused overrides, and declare no struct member after a `bool`,
  because Mali's compiler crashes on it. `dry_material::tests` checks both
  without a GPU. Native Metal, Chrome and Safari use different shader compilers,
  so check browser compiler failures in that browser. Generator fixtures load
  exact pixel bits at run time; compilers may flush subnormal shader literals.
- **Expected panics.** Timed worker-recovery fixtures inject expected unwinds
  with `resume_unwind` so panic-hook backtraces do not consume their deadline.

## Localization

Run `cargo test --locked -p layer-ui localization_catalog_tests` for catalog
changes, then the shared Rust and consumer checks above when Rust changes. These
window-free tests format every message directly, so errors surface before the
runtime English fallback can hide them.

Live language changes run `cargo test --locked -p layer-ui language_` and the
full changed-crate suites, then the affected host journeys in both themes. Run
the affected dialog and composition suites too. Synthetic composition and InputConnection coverage do
not establish genuine CJK IME behavior.

For an advertised language, walk every affected host in both themes, including
search, rename with IME, Unicode save/reopen, export, unsaved close, validation
errors, workspace history and accessibility. Check narrow windows and increased
system text size. Follow the [localization guide](../ui/localization.md) for
catalog and release rules.

## Fuzzing untrusted input

`fuzz/` holds `cargo fuzz` targets for the shared readers of outside files:
`import` (photos and `.capy` through the shared import policy), `workspace`
(workspace and toolbar packages), `icc`, `lut` and `palette`. It is its own
Cargo workspace with the same vendored patches. Run a target with a nightly
toolchain and AddressSanitizer, keeping corpora and artifacts outside the repository:

```sh
cd fuzz && cargo +nightly fuzz run -O import /mnt/localssd/fuzz/import -- \
  -fork=8 -ignore_crashes=1 -ignore_ooms=1 -ignore_timeouts=1 -max_total_time=1800
```

Treat an AddressSanitizer report as a memory-safety defect. A panic, timeout or
memory exhaustion is a refused input, not a vulnerability. Run the targets after
changing a decoder, a vendored codec patch or a reader of outside files.

## UI and input

- **Both themes.** Check changed UI in light and dark themes, panels and dialogs
  at narrow and wide widths, and brush changes in both live drawing and replay.
- **Each input device.** Test mouse, touch and pen separately. Input changes also
  need a real stylus on the affected host: pressure, tilt, hover, cancellation
  and fast curves, plus touch navigation and resuming from the background.
- **Drags.** Reorder gestures follow the [drag convention](../ui/drag-and-reorder.md)
  and its [validation matrix](../ui/drag-and-reorder.md#required-validation-when-implementing).
  Assert that movement before a hold does not reorder where a hold is required.
- **Popups on Linux.** Run popup and menu checks without `--tablet`: the tablet
  proxy's synthetic serials cannot take compositor popup grabs.
- **Composed pixels.** For scaled-display edge checks, render in physical pixels and round the cropped
  viewport outward to that grid, since a fractional crop origin adds edge
  coverage absent from the displayed frame. Compare suspected flashes or seams
  with a real compositor recording.
- **Parity.** The [parity audits](../ui/toolkit.md#parity-audits) hold the
  values of the GTK app that the ctk app replaced. Never rescale or crop a
  capture to hide a difference.
- **GPUs and displays.** Run GPU tests and benches through `tools/gpu-pick`: it
  takes a per-GPU lock and keeps them off the display GPU
  ([environment](environment.md#test-state-and-processes)). Browser tests and
  smokes run Chrome only on a private headless Mutter that `tools/cdp.mjs` starts
  through `tools/private-display.sh`, with a scratch home; they refuse the
  session's own display.

| Area | Checks |
| --- | --- |
| Waiting canvas and tab transitions | Renderer `waiting_drawing_shows_surround_until_full_composition_and_keeps_transparency_after_edits`, `persistent_presenter_holds_the_previous_artwork_then_fades_below_chrome` and `navigator_transition_holds_fades_and_clips_in_surface_and_standalone`. |
| GPU finger delivery (run before handing a Linux GPU build to the owner) | `bash tools/performance/workspace-motion.sh gpu-wayland --native-test=native_touch_delivery` taps and drags with Mutter's virtual touchscreen and the mouse on a private display and requires a canvas stroke, View menu rows, the header's workspace choices, workspace options and menu titles (open, close on the owner, close outside, switch), a panel button, a bubble menu row and two-finger bubble drags to land with no further input. Its build replaces `target/release/layer-linux-gpu` with a test build, so build the owner's binary after it. |
| Canvas trackpad glide | `bash tools/performance/workspace-motion.sh gpu-wayland --native-test=native_trackpad_glide` swipes with Mutter's virtual trackpad and requires the canvas to glide on after the fingers lift, and to stay put when they rest first. |
| Delivered binary (required before handing a Linux GPU build to the owner) | `bash tools/performance/delivered-binary-smoke.sh target/release/layer-linux-gpu` runs the exact binary you hand over on a private display with throwaway home folders and requires its workspaces store, sessions folder and shader cache to appear within 40 s. |
| Taps and drag slop | `cargo test -p layer-ui-app --lib every_activatable_part_takes_a_tap` taps every release-activated part by mouse, pen and finger at 1×, 2× and 3×, checking drift inside each control's expanded bounds, cancellation outside those bounds, and immediate drag pickup on drag-first controls. |
| Header popups and segmented controls | `cargo test -p layer-ui-app --lib every_header_popup_trigger` opens, switches, selects and closes every header menu, the workspace switcher and the drawing menu by mouse and finger. |
| GPU collapsed-column drawer | `bash tools/performance/workspace-motion.sh gpu-wayland --native-test=native_collapsed_rail_drawer --native-storage` checks the context-menu selection, first rail click and Escape on a private Wayland display. Set `CAPY_NATIVE_TEST_THEME=dark` for Dark. |
| Blender controls | Shared `blender_profiles_` and `blender_hidden_pickup_`. |
| Tool bubbles | Shared `serialized_bubble_hit_geometry_preserves_native_contact_regions` and `restoring_workspace_cancels_bubble_contacts_before_reusing_their_ids`; host `outside_bubble_contact_publishes_retained_model_without_painting`. Include painting through gaps and waiting for the fade return before editing an arc. |
| Icons | `python3 apps/layer-apple-gpu/tests/test_icon_assets.py`. |
| Brush slider previews | Shared `slider_stamp` and `taper_arc`; renderer `brush_stamp`; host `a_brush_stamp_`. |
| Pen response calibration | Pressure and tilt calibration, held-contact admission, engine and localization catalog tests. The [tilt guide](../ui/pen-tilt.md) covers device profiles and rotation. |

## Performance

[Performance targets](../PERFORMANCE_TARGETS.md) defines the tiers and targets,
and [measuring](../performance/measuring.md) the rules and commands. Keep CPU
submission, GPU completion and presentation latency separate: a short submission
time does not establish a frame rate. Offscreen GPU numbers from
`cargo run --locked --release -p layer-bench -- --scenario <name>`
([benchmark workloads](gpu-raster-benchmarks.md)) compare revisions on one
machine but never replace a measurement on the tier's device.

Regenerate bundled brush previews with
`cargo run --locked --release -p layer-bench -- --brush-previews [dir]` and
bundled filter previews with
`cargo test --locked -p layer-render-wgpu --features bake write_bundled_filter_previews -- --ignored`.
Both write lossy WebP through `layer_render_wgpu::bundled_preview_webp`; every
host packages or serves the same files.
`every_built_in_filter_has_a_bundled_preview` checks catalog coverage. Regenerate
the affected swatches when a preset's rendered behavior changes.
`cargo run --locked --release -p layer-bench -- --blend-study <dir>` paints every
blender over fixed colour scenes for visual review.
`cargo run --locked --release -p layer-bench -- --replay <scene.json> <dir>` plays
timed pen strokes with any brush preset, or a [stroke recording](stroke-recording.md#replaying-a-recording-as-video)
from its starting picture, and writes the frames as the app shows them; the
website's tour videos are made with it. Check changes to it with
`tools/gpu-pick run test -- cargo test --locked --release -p layer-bench`, which
also records strokes in the headless app and replays them.

## Known failures on main

These fail on `main` independently of your change. Don't chase them unless they
are your task, keep their assertions, deadlines and bounds, and remove an entry
when you fix it. A commit names an unmodified build that reproduces the failure.
A machine's full list for a suite comes from `python3 tools/landing/check.py baseline`.

- NVIDIA RTX PRO 6000 Blackwell Max-Q (`4369bc4dee`):
  `a_navigator_following_a_contact_matches_one_that_reduces_the_whole_window_at_every_refresh`
  fails at quarter zoom. A cell blocked on contact frame 11 still owes a draw
  on the next frame and has neither a source nor a remembered copy.
- NVIDIA RTX PRO 6000 Blackwell Max-Q (`0e049b338`):
  `accepted_photo_keeps_raw_lod_for_sparse_watercolor_and_transform_reopen`
  exceeds its limit of 16 source-page updates when reopening Transform. Main
  first stops at the accepted-texture identity check. Recording the preceding
  checks lets the original count run and shows 95–99 updates. The unchanged
  test at `df6507015` reaches the cap directly and reports 42 updates.
- Metal, M2 Pro Mac mini (`17a4da321`): `dehaze_constant_area_means_keep_exact_airlight_coordinate_ties` reads `0.24999997` against `0.25`.
- Metal, M2 Pro Mac mini (`17a4da321`): `painterly_blends_high_contrast_hdr_without_a_variance_ceiling` reports an HDR scale mismatch at pixel `8272`.
- Intel Iris Xe D3D12 (`8f7a9c77`): `saved_artwork_render_contracts` drifts beyond 0.0002 on `domain_warp/F32`.
- Intel Iris Xe D3D12 (`8f7a9c77`): `native_publication_pipelines_follow_canvas_and_gate_brush` and `idle_filter_preview_requests_refresh_completed_startup_work` exceed their 30-second catalogue deadlines.
- Intel Iris Xe D3D12 (`8f7a9c77`): `layer-host` `a_contact_begun_as_a_transform_opens_is_replayed_whole_once_it_is_prepared`, `a_stroke_once_painting_is_reported_ready_paints_before_catalog_admission`, `canvas_bar_queries_answer_for_the_current_bar`, `thumbnail_work_left_for_canvas_frames_wakes_the_host` and `warp_opens_over_a_large_filled_selection` exceed the 60-second startup wait.
