# Linux GPU UI migration plan

[Developer guide](README.md)

Replace GTK4 and libadwaita in `apps/layer-linux` with `layer-ui-scene`, `layer-ui-gpu` and `layer-ui-widgets` from [Shared GPU UI framework plan](ui-framework-plan.md) plus a thin Wayland shell, proving Linux beats GTK at 120 Hz before porting to other OSes. Unmarked claims come from code or baselines; predictions and gate outcomes are `conditional` or `unverified`.

## Goal and proof criteria

A sibling binary (`layer-linux-gpu`, sharing GTK-free code via `layer-linux-common` through L3 and replacing `layer-linux` at L4) runs ABBA benchmarks against GTK (NVIDIA RTX PRO 6000 Blackwell Max-Q, 120 Hz Mutter, 1600x1000, scales 1 and 2, light and dark, SDR/HDR), while an NDK binary checks mobile-GPU budgets on Huion Kamvas Pad 12 (`huion`) and Samsung Galaxy Note 10 (`sm_n970u1`). **Gate G1** (after L0 and L1) proves motion, UI input-to-present latency, popups, inline IBus text, AT-SPI, `filter.scrub`, corner-crop parity and mobile GPU share before breadth.

The shell keeps the **two-surface Wayland stack** (`xdg_toplevel` UI plus desync canvas `wl_subsurface`, `Mailbox`, one Vulkan device, `queue 0` submit, `queue 1` present-only, moving panel owns its blur, `set_sync` only on discrete handoffs and simultaneous pan plus motion), keeping zero UI draws on painting while deleting GTK's subsurface FFI, 9-slice backdrop, `254/255` opacity, `NativeParent` and RenderNode hacks.

## Audit of `apps/layer-linux`

Walking `src/{lib,main,bin/capy-photo-reader}.rs` yields **137 production `.rs` files (62,204 lines; ~57,867 non-test)**, `build.rs` (47) and `src/style.css` (686). Another **114 `src/` files (80,539 lines)** are `#[cfg(test)]`-only, including four without `test` in name: `timing.rs` (294), `store_capture.rs` (210), `page_dialog_tests/progress.rs` (147), `native_window_reference.rs` (74).

**Shared crate (`layer-linux-common`, extracted at L0; no copies):** Both binaries share **18 files (4,922 lines)** — 13 zero-GTK (`wayland/{color,device,feedback,hdr,pacing}.rs`, `render_thread/color.rs`, `files/reader.rs`, `photo_reader{,/sandbox}.rs`, `bin/capy-photo-reader.rs`, `system_status/power.rs`, `files/color/flatten.rs`, `files/profile/library.rs`: 1,549 lines) plus 5 minimal-port files (3,373 lines): `render_thread.rs` (2,902 lines, 25 GTK/GLib refs: `WakeHost`, channels, workers, `SurfaceLease`, `CLOCK_MONOTONIC`, split `ViewColor`), `retirement.rs` (119, 3), `heap.rs` (139, 2), `storage.rs` (62, 5 XDG refs), `files/profile.rs` (151, 1). The other **119 files (57,282 lines)** are replaced and deleted at L4.

### Production modules by group (all 137 `.rs` files)

| Group (files/lines) | MS | Modules under `apps/layer-linux/src/` | Shared Rust | Main GTK replaced |
|---|---|---|---|---|
| **1. Boot, render, Wayland** (19/7,352) | **L0** | `{main,lib,window,launch,canvas,retirement,display_color,heap,storage,unsupported_session}.rs`, `render_thread{,/color}.rs`, `wayland{,/backdrop,/color,/device,/feedback,/hdr,/pacing}.rs` | UiSession, WgpuRasterizer, ViewportPresenter | AdwApp/Window, glib, CicpParams, gdk_wayland_*, backdrop, `style.css`. |
| **2. Input, icons, glass** (8/3,684) | **L0** | `{input,tablet_input,text_language,squircle,glass,icons,previews,battery_font}.rs` | UiInput, PenEvent, GlassColor | Controllers, emission hooks, GSK rewrite/scrape, Cairo blur, Svg. |
| **3. Dock, drawers, bubbles** (11/11,578) | **L1** | `workspace{,_columns,_drawer,_edge_grab,_update,_header,_header_drag,_tab_drag,_bubbles}.rs`, `{panel_tabs,tiles}.rs` | UiState, DockLayout, Panel | 9 GObjects, TimedAnimation, ticks, CSS, RenderNode drags. |
| **4. Controls, layers, color** (18/8,506) | **L1** | `{number_control,range_control,toolbar_components,proof_dial,swipe_row,hdr_color_scale,navigator}.rs`, `layers{,/connections,/touch}.rs`, `color_{wheel_field,preview_raster,readout,pair,picker,touch}.rs`, `gradient_{editor,preview}.rs` | NumericControl, LayerState, ColorState | 11 GObjects, GtkListView, Scale/DnD, Cairo dials, CPU f16 wheel/grad. |
| **5. Overlays, menus, status** (13/4,543) | **L2** | `{command_bar,canvas_bar,notice,zoom_readout,fill_gesture,tooltips,menu_presentation,documents,screen_view}.rs`, `system_status{,/power}.rs`, `workspace_{switcher,manager}.rs` | DocumentTabs, CanvasBarLayout, MenuTarget | PopoverMenu, Entry IME, PenTooltips, DBusProxy. *(1 menu+tip L1d.)* |
| **6. Panels, editors, palettes** (17/9,020) | **L2** | `{tool_panels,panel_controls,effects,curve_editor,histogram,meter,color_library,color_editor,proof_view,local_tone_view,hdr,pressure_calibration}.rs`, `tool_{extra,catalog}.rs`, `palette_{grid,drag}.rs`, `files/proof.rs` | EffectAction, FilterPreviewCache, CurveEditorView | 6 GObjects, FlowBox, Cairo plots, pollers. *(Wheel L1c, `curves` L1d.)* |
| **7. File transport, clip** (11/1,918) | **L2** | `files{,/chooser,/clipboard,/drop,/launch,/open,/place,/reader}.rs`, `photo_reader{,/sandbox}.rs`, `bin/capy-photo-reader.rs` | Document, RetainedClipboard | FileDialog, UriLauncher, Clipboard/DropTarget, gio::File. |
| **8. Export, color, profiles** (15/3,804) | **L3** | `files/{paper,preview,properties,rasterize,source}.rs`, `files/color{,/flatten}.rs`, `files/export{,/dialog,/navigation,/presets}.rs`, `files/profile{,/picker,/library,/library/manager}.rs` | DocumentColor, ExportPresets, ColorProfile | AdwNavigationView/Dialog/ComboRow, pollers, CPU f16 preview. |
| **9. Dialogs, prefs, recovery** (22/10,667) | **L3** | `{dialog_content,slide_sheet,alert,preview_dialog,new_drawing,preferences,swatch_selector,image_selector,transparency_choice,shortcut_page,canvas_size,image_size,paper_picker,recovery}.rs`, `page_dialog{,_metadata}.rs`, `workspace_{customization,header_editor,switcher_dialog}.rs`, `workspace_manager_{dialog,row,storage}.rs` | NewDrawingDialogView, PreferenceId (33), SessionStore | CapyDialogContent, SplitView/Prefs/AlertDialog, `page_dialog`, Cairo grain. |
| **10. Phone layout, swipe** (3/1,132) | **L3** | `workspace_phone{,_menu}.rs`, `phone_menu_swipe.rs` | PhoneLayout, PhoneMenuView | 4 CSS-spoofing GObjects, `loan()`, GtkStack swipe. |

### Implicit OS and desktop services GTK provides today

All crates below are MIT, Apache-2.0 or BSD (`deny.toml`, `tools/build/about.toml`). `Cargo.lock` pins `wayland-client 0.31.15`, `wayland-protocols 0.32.13` (add `"unstable"`), `raw-window-handle 0.6.2`, `rustix 1.1.4`, `libc 0.2.189`, `seccompiler 0.5.0`:

| Service | Today (GTK/GLib) | Thin Wayland shell replacement | MS |
|---|---|---|---|
| **Event loop** | `MainContext`, timers | `calloop` (MIT, `executor`), `calloop-wayland-source` (MIT), `Generic<OwnedFd>` (`timerfd`, `canvas.rs:375`), workers, `clock_gettime`. | **L0** |
| **Wayland, CSD, scale, HDR** | `xdg_toplevel`, CSD, scale, `color-mgmt` | `smithay-client-toolkit` (MIT, matched to `wayland-protocols 0.32.13`/`rustix 1.1.4`): `xdg_toplevel` (min 280x280, CSD), `wl_output` v4, `zxdg_output_v1`, `wl_shm`. `wp_fractional_scale_v1`, `wp_viewporter`, `wp_color_management_v1` on UI (+ popups) and canvas; share `wayland/*`. | **L0** |
| **Seat, xkb, tablet** | `gdk::Event`, `latin_key`, `tablet_v2` | `sctk` `wl_seat`, `xkbcommon`/`xkbcommon-dl` (MIT: repeat, compose, `key_get_syms_by_level`); `zwp_tablet_v2`/`pad_v2` (uncoalesced `frame`, drops patch, keeps `"gtk:[...]"` key, `tablet_input.rs:22`); `zwp_pointer_gestures_v1`; bg `/sys/class/input`. | **L0** |
| **Cursors** | 13 named + `"none"` + patch | `wp_cursor_shape_v1` (pointer, `get_tablet_tool_v2`), `set_cursor(None)` over GPU SDFs, `wayland-cursor` + `xcursor` (MIT); defer on `proximity_in` until `motion`. | **L0** |
| **Popups, IME** | `PopoverMenu`, `GtkIMContext` | `sctk` `xdg_popup` + `xdg_positioner` (`Flip\|Slide\|Resize`, `anchor>=1 px`, `grab`, LIFO; pool unmapped `wl_surface` + Vulkan surface if slow); `zwp_text_input_v3` to `PlainEditor::ime_cursor_area`. | **L1d/L2** |
| **AT-SPI2** | 7 roles, states, `GTK_A11Y=test` | `accesskit 0.25`, `accesskit_unix 0.24`, `atspi` (MIT/Apache-2.0) + `Expanded` patch; windowless `accesskit_unix::Adapter` over private `dbus-run-session` queried by `atspi`. | **L1d/L2** |
| **Clip, DnD** | PNG, clip, UTF-8, URIs | `sctk` `wl_data_device`, `zwp_primary_selection_v1`: lazy `send`, async 512 MiB `offer`, `portal.FileTransfer`. | **L2** |
| **Portals, settings, app** | `FileDialog` (12), `UriLauncher`, `Settings`, `adw::App` | Thin `zbus` (MIT, matched to `accesskit_unix`, no `ashpd`/`tokio`): `portal.{FileChooser,OpenURI,Settings,FileTransfer}` (theme/font/contrast, `zxdg_exporter_v2`, `xdg-open`), `fontique`/`fontconfig`, `org.freedesktop.Application`, `xdg_activation_v1`, `setlocale`, `LANGUAGE`/XDG, bg EDID. | **L2** |
| **X11, fallback, assets** | `unsupported_session.rs`, Vulkan-loss, GResource, `gtk-runtime/` | Pure-Rust `x11rb` (MIT/Apache-2.0, `put_image`, ~150 lines) sharing the ~200-line Parley/`skrifa`/`zeno` ARGB8888 page used by `wl_shm` GPU-loss — smaller than `wgpu` X11 (`libxcb` FFI, `vendor/wgpu-hal/src/vulkan/instance.rs:904`, fails without Vulkan); `include_bytes!` (343+18 SVGs); battery TTF; Flatpak `org.freedesktop.Platform`; delete `gtk-runtime/`. | **L0/L4** |

### Test suite audit and milestone migration (737 Rust + 33 non-Rust)

`apps/layer-linux/{src,tests}/` has **737 `#[test]`** in 149 files (**585 `#[ignore]`**: 579 `native_*` + 6; **152 unit**: 148 + 4 `native_*`), `tests/photo_reader.rs` (`harness = false`, 6 checks) and **33 non-Rust** (`bench/test_*.py` 7, `window-capture.test.mjs` 16, `package.test.mjs` 10). Exposing `RemoteInput` coords, UI timestamps and a widget-query hook migrates each family **with its milestone** (light and dark): **79.9% headless (564/706)**, **20.1% Wayland (142)**:

| Family | Total (ign/u) | Win-less | Shell | GPU | Wayland | Del | Gate |
|---|---:|---:|---:|---:|---:|---:|---|
| 1. Render, Wayland, pacing | 103 (11/92) | 0 | 88 | 5 | 10 | 0 | **G0** (103) |
| 2. Benchmarks, motion, resize | 22 (21/1) | 0 | 1 | 3 | 18 | 0 | **G0** (4), **G1** (14), **G3** (4) |
| 3. Shell, input, pen, IME, clip | 41 (25/16) | 0 | 16 | 0 | 25 | 0 | **G0** (21), **G1** (4), **G2** (16) |
| 4. Docking, columns, header, switcher | 107 (99/8) | 78 | 0 | 14 | 15 | 0 | **G1** (90), **G2** (17) |
| 5. Toolbars, bubbles, controls, layers | 85 (81/4) | 58 | 0 | 18 | 9 | 0 | **G1** (78), **G2** (7) |
| 6. Phone, dialogs, prefs, tabs | 90 (81/9) | 43 | 8 | 26 | 13 | 0 | **G2** (26), **G3** (64) |
| 7. Color, HDR, proofing | 48 (41/7) | 13 | 0 | 30 | 5 | 0 | **G1** (39), **G2** (9) |
| 8. Canvas bar, selections, vectors | 63 (63/0) | 0 | 0 | 50 | 13 | 0 | **G2** (63) |
| 9. Painting, brushes, retouch, nav | 44 (44/0) | 1 | 0 | 32 | 11 | 0 | **G0** (24), **G2** (20) |
| 10. Filters, tonal, histograms | 33 (33/0) | 5 | 0 | 27 | 1 | 0 | **G1** (4), **G2** (29) |
| 11. Core monolith (`src/tests.rs`) | 70 (70/0) | 34 | 0 | 14 | 22 | 0 | **G1** (20), **G2** (20), **G3** (15), **G4** (15) |
| 12. GTK/GSK/CSS deleted | 31 (16/15) | 0 | 0 | 0 | 0 | 31 | **G4** (delete 31) |
| **Total** | **737 (585/152)** | **232** | **113** | **219** | **142** | **31** | **G0:152 G1:249 G2:207 G3:83 G4:15+31d** |

## Ranked list of hard pieces

Verified: **38 GObjects**, **16 `DrawingArea`s** (13 `set_draw_func`, 1 `append_cairo`, 2 dummies), **7 `TimedAnimation`s** (0 `SpringAnimation`), **11 ticks**, **4 `GdkFrameClock`**, **2 emission hooks**, **3 C/FFI**, **4 `CssProvider`s**, **21+ pollers**, **2 sysfs**:

| # | Piece and anchor files | Root GTK risk | Track |
|---:|---|---|---|
| **1** | **Dock, glass, squircles** (`workspace.rs`, `squircle.rs`, `glass.rs`) | GSK rewrite (Cairo+blur), glass scrape, CSS in `size_allocate`, `TimedAnimation` relayout (2x 39-61 Hz). | **L0c**, **L1a** |
| **2** | **Wayland 2-surf, HDR** (`render_thread.rs`, `wayland*.rs`, `display_color.rs`) | `gdk_wayland_*`, 9 `wl_shm` subsurfaces, `ChromeHandoff`, `timerfd`, `color-mgmt`+1x1 f16, C `css_changed`, `254/255`. | **L0a**, **L0b** |
| **3** | **Color wheel, EV, grad, Nav** (`color_wheel_field.rs`, `hdr_color_scale.rs`, `gradient_preview.rs`, `navigator.rs`) | Worker f16 wheel, UI-thread 4096x256 f16 grad, ~20 Pango/frame, Navigator hole (2x HDR 63 Hz, EV 68 Hz). | **L1c** |
| **4** | **1k-layer list, swipe** (`layers*.rs`, `swipe_row.rs`) | `GtkListView` 205 rows + root `queue_resize` (89-110 Hz, p99 25-75 ms); 120 ms thumbs; `SwipeRow` relayout. | **L1b** |
| **5** | **Bubbles, drawers, Zen+Ink** (`workspace_bubbles.rs`, `workspace_drawer.rs`) | 4 ticks calling `queue_allocate` + stamp poll; drawer relayout + CSS in `allocate()` (2x 73-101 Hz; Zen+Ink 110 Hz). | **L1a** |
| **6** | **Numeric, Range, Proof** (`number_control.rs`, `toolbar_components.rs`, `proof_dial.rs`) | Pango `fit_readout` in `size_allocate`, Cairo dials/troughs/arcs, `GtkRange` hacks, 512x512 CPU proof. | **L1b** |
| **7** | **Popups, IME, AT-SPI, input** (`input.rs`, `tablet_input.rs`, `tooltips.rs`) | Global hooks, `/sys/class/input`, popup swapchain cost, 5 `autohide(false)` dances, 0 shared caret. | **L0b**, **L1d**, **L2a** |
| **8** | **Drag-reorder, phone, dialogs** (`workspace_*_drag.rs`, `palette_drag.rs`, `page_dialog.rs`, `workspace_phone*.rs`) | `RenderNode` capture+hide, `GtkButton` surgery, 4 CSS GObjects, `loan()`, `page_dialog` hijacking. | **L1a**, **L2b**, **L3** |
| **9** | **Filter scrub, plots, CSS** (`effects.rs`, `curve_editor.rs`, `screen_view.rs`, `files/preview.rs`) | `filter.scrub` shares frames with canvas; global `CssProvider`; UI-thread EDID; pollers; CPU-roundtrip previews. | **L1d**, **L2**, **L3** |

## Benchmarks, visual parity, latency and Low-end proxy

### Traced GTK desktop baselines (`docs/performance/top-tier.md`)

Context only; gates rerun GTK as fresh ABBA controls (`>= 114.0 fps`, p99 `<= 16.67 ms`). Figures trace to [Top tier](../performance/top-tier.md):

| Motion | GTK FPS | p99 (ms) | Anchor in `top-tier.md` |
|---|---:|---:|---|
| **Win/col 1x** | Win 63.94-78.41 (tab-surf 110.45-118.35); Col 115.67-118.04 (left 54.49) | 16.65-47.24 | `#gtk-footer-and-utility-placement`, `#probe-free-presentations`, `#gtk-exact-panel-tab-surfaces`, `#gtk-toolbar-divider-resize` |
| **Win/div 2x** | Win 39.00-46.18; Div 60.47-60.55 | 29.19-51.59 | `#gtk-fractional-chrome-seams` |
| **1k scroll** | Touch 1x: light 101.91-109.93, dark 97.24-109.99; Wheel 1x/2x: 89.49-116.48 | 16.81-25.02 (74.88) | `#gtk-layer-input-diagnostic`, `#gtk-sketch-layers-diagnostic` |
| **Drawer** | 1x: 113.98-119.86; 2x: 73.10-100.59 | 16.73 / 16.80-20.20 | `#gtk-sketch-layers-diagnostic` |
| **Color / EV** | 2x: 75.00 SDR / 62.96 HDR (paint p95 23.87); EV mouse 67.98-69.95, touch 108.53-112.95 | 16.83-16.90 (EV) | `#gtk-color-panel-resize`, `#gtk-hdr-color-bubble` |
| **Sliders/drag/Zen** | Opacity/Flow 113.98-115.72; Drag 1x 113.07-115.55, 2x 112.06-116.53; Zen+Ink 110.23-110.93 | 16.70-16.82; 20.83; 31.89-39.18 | `#gtk-panel-slider-diagnostic`, `#gtk-chrome-ordering`, `#gtk-fractional-chrome-seams`, `#gtk-immediate-canvas-admission` |
| **Passes** | G-Pen 120.01; Pan 120.01; Zoom 119.02-119.61; Swipe 119.60-120.03; Tab 119.57-120.01 | 8.57-9.43 | `#gtk-chrome-ordering`, `#gtk-immediate-canvas-admission`, `#gtk-waiting-canvas-presentation`, `#gtk-discrete-chrome-handoff`, `#gtk-layer-input-diagnostic`, `#gtk-tab-drops` |

### Harness, UI input-to-present latency and visual parity

- **Harness:** `bench_gtk.py`, `bench-chain.json` (38 steps), `bench_chain_tests.rs`, `workspace-motion.sh`, `bench/{native-input.js,tablet-proxy.py,window-capture.js}` run ABBA via `--host=gtk,gpu-wayland` (`VmRSS`, `nvidia-smi`, `bench_analyze.py`). **L0** wires `--host=gpu-wayland`, canvas/UI timestamps (`bench_gtk.py:189`), latency tagging, `ui_bench`; **L1** adds `--stress-active-brush`, `--stress-owner-stall-ms=20`, `--stress-layers=1000`, `--stress-ui-scale=10x`, `--stress-glass-capture`, 2x SDR/HDR; **L2-L3** run 38 steps and `LAYER_PHONE_MOTION_REPORT`.
- **UI input-to-present latency:** Extend `window_frames` (`bench_chain_tests.rs`, `bench_gtk.py:157-190`) with `(presented_ns, newest_input_ns)` on GTK (`GdkFrameClock` plus newest consumed event) and `layer-linux-gpu`, matching `canvas_frames`. Gate G1 checks p50/p99 from injected event to first consuming UI frame on **panel drag, slider scrub, list scroll, drawer pull** (no worse than GTK).
- **Visual parity:** Compare `window-capture` pairs vs GTK at the same commit for every panel, dialog and phone route (light and dark, 1x and 2x). Judge chrome **by eye** on zoomed corner crops (no seams, gaps or stair-steps; flat interiors unchanged), keeping strict pixel checks on the canvas. Start corner crops at **G0** matching [Squircle corners](../ui/squircle-corners.md) (`CORNER_FIT` `0.54`).

### Low-end GPU budget model and NDK proxy

[Performance targets](../PERFORMANCE_TARGETS.md#engineering-budgets) set moving-frame totals of **Mid: 3 ms CPU / 8 ms GPU** (Mali-G57 MC2, 17.1 GB/s, 1440x2200, 90 Hz) and **Low: 4 ms CPU / 12 ms GPU** (Mali-G52 MC2, 14.4 GB/s, 1200x1920, 60 Hz). Combined motion leaves ~1.5-2 ms GPU on Mid for UI (`conditional`):

| Proxy (never hold `tcl`/`movinkpad11`/`movinkpad14`/`xppen`) | Incr. GPU (~25%, ~12 MB) | Full GPU (100%, ~26 MB) | Big-core CPU (UI+comp / comp) |
|---|---:|---:|---:|
| **Huion Kamvas Pad 12 (`huion`)** — MT8391, Mali-G57 MC2, 90 Hz | **<= 1.5 ms** (~1.8 Low) | **<= 3.0 ms** (~3.6 Low) | **<= 2.5 / <= 1.0 ms** (Mid 3) |
| **Samsung Galaxy Note 10 (`sm_n970u1`)** — Adreno 640, 1080x2280, 60 Hz | **<= 2.0 ms** | **<= 4.0 ms** | **<= 3.0 / <= 1.0 ms** (Low 4) |

Build `crates/layer-ui-gpu/examples/ui_bench.rs` (like `shader_compile.rs`) via `cargo ndk -t arm64-v8a --platform 29 build --locked --release -p layer-ui-gpu --example ui_bench`, push to `/data/local/tmp/ui_bench` via `tools/devices/devices.py`, gating CPU/RSS on `any(target_os = "linux", target_os = "android")` (`crates/layer-render-wgpu/examples/raster_workloads.rs:36,49,350`). `ui_bench` renders at **native resolution** with glass sampling a **tier-sized canvas texture** (24 MP `huion`, 12 MP `sm_n970u1`).

## Milestones and benchmark gates

**Commands:** `BENCH="python3 tools/performance/bench_gtk.py --host=gtk,gpu-wayland"`, `MOTION="bash tools/performance/workspace-motion.sh gpu-wayland --native-test="`, `PROXY="tools/devices/devices.py run <huion|sm_n970u1> -- adb shell /data/local/tmp/ui_bench"`.

### L0: Foundation, shared crate, two-surface shell and `ui_bench`

- **Builds on:** `layer-render-wgpu`, `layer-ui`, `layer-host`, `vendor/wgpu*`.
- **Builds:** (`L0a`) `layer-linux-common` (18 files, 4,922 lines), 4 `wgpu` patches (damage, age, `PRESENT_SRC_KHR`, lock-free `present()` on `queue 0`/`1`), `UiSnapshot` `Arc` (`< 1 us`), owner `UiSession` (two drains); (`L0b`) `layer-linux-gpu` two-surface shell (Audit L0, `x11rb`/`wl_shm` error/X11 page); (`L0c`) `wasm32`-clean `layer-ui-{scene,gpu}` (6 pipelines, `depth_stencil: None`, 128 px buckets, Parley/`skrifa`/`zeno`/`COLRv1`, 343+18 SVGs, battery TTF), `--host=gpu-wayland` latency tagging, `ui_bench`.
- **Covers:** Groups 1-2 (27 files, 11,036 lines, `build.rs`, `style.css`), **152 G0 tests** (light and dark).
- **Size (`conditional`):** ~9-12k new lines; **9-12 d** (`L0a` 3-4, `L0b` 3-4, `L0c` 3-4).
- **Gate G0:** Strokes, pen-up, 61 MP pan (1x/2x) `>= 114.0 fps`/p99 `<= 16.67 ms`, ink `<= 6.5 ms`, zero UI presents; 1x/2x light and dark squircle-plus-4-glass resize `>= 114.0 fps`/p99 `<= 16.67 ms`, zero `vkAllocateMemory`; corner crops (`squircle-corners.md`, `CORNER_FIT`); `UiSnapshot < 1 us`; 15 languages, `COLRv1`; `ui_bench` compile `<= 150/20 ms`, mobile budgets, UI `<= 47 MiB`; 152 G0 tests pass.
- **Command:** `$BENCH --steps=launch,open.photo,draw.gpen,draw.paintbrush,nav.pan,nav.pinch --scale=1` (and `2`); `${MOTION}native_window_resize_presentations`; `$PROXY`.
- **Stop signal:** Two surfaces add `> 1` refresh to ink, `LoadOp::Load` corrupts frames (pivot: persistent texture), crops diverge, or `huion` `> 2.5/4.5 ms` GPU.

### L1: Hard interactions POC (Go/No-Go Gate G1)

- **Builds on:** L0.
- **Builds:** Live `UiSession` interactions (no stubbing layout, glass, blur, shaders, text or lists): (`L1a`) dock WM, bridges, tabs, header, drags/tear-off, moving-panel-owns-its-blur glass plus `set_sync`, drawers, Zen plus ink, 240 Hz bubbles plus GPU stamp; (`L1b`) pooled ~41-row 1,000-layer list (GPU thumbs, swipe, connectors, touch, reorder), sliders, proof dial; (`L1c`) GPU HDR Color Wheel, EV ramp, gradient, Navigator; (`L1d`) one `xdg_popup` menu and tooltip (pool unmapped `wl_surface` plus Vulkan surface if slow), inline layer rename (`PlainEditor`, `text_input_v3`, IBus CJK), AccessKit tree for L1 widgets checked over AT-SPI by a windowless D-Bus test, live `filter.scrub` (`curves`), L1 stress flags.
- **Covers:** Groups 3-4 (29 files, 20,084 lines, wheel, L1d slices), **249 G1 tests** (light and dark, plus L1d).
- **Size (`conditional`):** ~15-19k new lines; **16-21 d** (`L1a` 5-6, `L1b` 4-5, `L1c` 3-4, `L1d` 4-6).
- **Gate G1 (Go/No-Go):** ABBA vs GTK (1x/2x, light and dark, SDR/HDR): `>= 114.0 fps`/p99 `<= 16.67 ms` on every miss, zero regressions; UI input-to-present p50/p99 no worse than GTK (panel drag, slider scrub, list scroll, drawer pull); menu press to first popup frame (p50/p99) no worse than GTK; zero glass mismatch; compositor `>= 114.0 fps`/p99 `<= 16.67 ms` during a 20 ms owner stall; action-to-snapshot (accepted action to published snapshot) `<= 2 ms` still (`<= 16 ms` p95 active brush), `<= 1` refresh Optimistic Contact State; `filter.scrub` no worse than GTK; 10x UI CPU `<= 1.25x`; `ui_bench --scene=l1` holds budgets; IBus rename, windowless AT-SPI and corner crops pass, plus one journey per L1 interaction in light and dark. The verdict needs only these; the rest of the 249 G1 tests are ported after a go verdict, before L2 starts.
- **Command:** `$BENCH --steps=launch,open.photo,layers.opacity,filter.scrub,ui.open,ui.slider,ui.scroll,ui.panel-drag,ui.panel-resize,switch.workspace --scale=1` (and `2` with stress); `${MOTION}native_hdr_picker_intensity_shape_and_input` (plus Zen, tab, IBus); `cargo test --locked -p layer-ui-widgets`; `$PROXY --scene=l1`.
- **Stop signal:** Miss `< 114.0 fps`/p99 `> 16.67 ms`, latency/popup regression, glass `> 0`, stall `< 114.0 fps`, 10x linear, IBus/`xdg_popup`/AT-SPI fail, or `huion` over budget: redesign before L2 or other OSes.

### L2: Platform and panel breadth (Gate G2)

- **Builds on:** L1.
- **Builds:** (`L2a`) Remaining menus, tooltips, entries; `zbus` portals, `org.freedesktop.Application`, `wl_data_device` clip/DnD, Group 5 overlays/tabs/status/EDID, Group 7 open/place/launch; (`L2b`) Group 6 panels (brushes, GPU filters, curves, histogram, palettes/drag, color editor, proof, calibration).
- **Covers:** Groups 5-7 (41 files, 15,481 lines), **207 G2 tests** (light and dark).
- **Size (`conditional`):** ~10-13k new lines; **10-13 d** (`L2a` 5-6, `L2b` 5-7).
- **Gate G2:** 38-step `bench-chain.json` ABBA vs GTK (1x/2x, light and dark): never worse, beating GTK on `ui.*`, `filter.scrub`, `layers.opacity`, `switch.*`, RSS/GPU `<=` GTK; portals, clip, DnD pass; `ui_bench --scene=l2` holds budgets; 20-panel parity; 207 G2 tests pass.
- **Command:** `$BENCH --passes=2 --scale=1` (and `2`); `${MOTION}native_genuine_language_composition`; `$PROXY --scene=l2`.
- **Stop signal:** Portal/clipboard failure or memory above GTK on 38-step chain.

### L3: Dialogs, preferences, export and phone (Gate G3)

- **Builds on:** L2.
- **Builds:** (`L3a`) Taffy `0.16` (`disable_rounding()`) dialog presenter, 35 dialogs (Groups 8-9: New Drawing GPU grain, Prefs, Shortcuts, Customization, Workspace Manager, Export, Color, Profile, Recovery); (`L3b`) Group 10 phone `< 480 px` layout, transform swipe.
- **Covers:** Groups 8-10 (40 files, 15,603 lines), **83 G3 tests** (light and dark).
- **Size (`conditional`):** ~9-12k new lines; **10-13 d** (`L3a` 7-9, `L3b` 3-4).
- **Gate G3:** 38-step holds G2; `native_phone_motion` (`412x891`, `891x412`, `320x568`, `280x560`, light and dark) `>= 114.0 fps`/p99 `<= 16.67 ms`; parity across 20 panels, 35 dialogs, phone, 15 languages; `native_released_workspaces_open_without_asking`, `native_session_restart`, `native_document_files`, `native_x11_session_refusal`, 83 G3 tests pass.
- **Command:** `${MOTION}native_phone_motion --native-storage`; `${MOTION}native_session_restart --native-recovery`; `LAYER_TEST_X11=1 gtk-raster.sh ... native_x11_session_refusal`; `tools/validation/gtk_package_photo.py`.
- **Stop signal:** Saved-data break, `280x280` clip or export/dialog regression.

### L4: Cutover, packaging and GTK deletion (Gate G4)

- **Builds on:** L3 (691/706 surviving tests passing).
- **Builds:** Final 15 `src/tests.rs` journeys, 33 non-Rust tests, delete 31 GTK tests; promote `layer-linux-gpu` to `layer-linux`; delete 119 GTK files (57,282 lines), GTK/Adw/Pango/GLib/Cairo, `build.rs`, `style.css`, `gtk-runtime.mjs`, `tools/build/gtk-runtime/`; Flatpak `org.freedesktop.Platform`; update `run.sh`, `package.mjs`, `PKGBUILD`, docs, `top-tier.md`.
- **Covers:** Deletion (~57.3k GTK, `gtk-runtime`, 31 tests), **15 G4 tests**, 33 non-Rust.
- **Size (`conditional`):** ~2-3k new lines (net ~-55k); **5-7 d** (`L4` 5-7).
- **Gate G4:** Zero GTK/Adw/GLib/Pango/Cairo in `cargo tree -p layer-linux` and `ldd`; 564 headless, 142 Wayland (light and dark), `photo_reader`, 33 non-Rust pass; ABBA `bench_gtk.py` vs last GTK `origin/main` beats every miss, zero regressions; `appstreamcli`, `cargo-about`, photo-open pass.
- **Command:** `cargo test --locked -p layer-ui-scene -p layer-ui-gpu -p layer-ui-widgets -p layer-linux`; `bench_gtk.py --versions <last-gtk>,HEAD --passes=2 --scale=1` (and `2`); `node apps/layer-linux/package.mjs && appstreamcli validate --no-net apps/layer-linux/art.capycanvas.CapyCanvas.metainfo.xml`.
- **Stop signal:** Residual GTK link, portal fail or broken journey.

## Per-track estimates, dependency graph and parallelism

**Basis (`conditional`):** 1 agent-day = 1 build/test/bench cycle (~600-1,000 tested lines/day); sequential **50-66 d** (~45-59k new lines: ~37-47k shared, ~3-4k shell/common, ~5-8k tests); 5 d/wk calendar:

| Tracks | Days | 2 agents | Peak 4 in L1 |
|---|---:|---:|---:|
| `L0a` 3-4, `L0b` 3-4, `L0c` 3-4 (`L0c` after `L0a`) | 9-12 | 6-8 (`L0a`+`L0c`) | 6-8 |
| `L1a` 5-6, `L1b` 4-5, `L1c` 3-4, `L1d` 4-6 (after G0) | 16-21 | 8-11 (`L1b`+`L1d`) | 5-6 (`L1a`/`L1d`) |
| **To Gate G1 (Go/No-Go)** | **25-33** | **14-19 (~3-4 wk)** | **11-14 (~2.5-3 wk)** |
| `L2a` 5-6, `L2b` 5-7 (after G1) | 10-13 | 5-7 (`L2b`) | 5-7 |
| `L3a` 7-9, `L3b` 3-4 (after G2) | 10-13 | 7-9 (`L3a`) | 7-9 |
| `L4` 5-7 (after G3) | 5-7 | 5-7 | 5-7 |
| **Total (L0-L4)** | **50-66** | **31-42 (~6.5-8.5 wk)** | **28-37 (~5.5-7.5 wk)** |

```mermaid
flowchart LR
  L0A["L0a: wgpu+common"] --> L0C["L0c: GPU+ui_bench"]
  L0B["L0b: Wayland"] --> G0["G0"]
  L0C --> G0
  G0 --> L1A["L1a: Dock/glass"]
  G0 --> L1B["L1b: Layers/sliders"]
  G0 --> L1C["L1c: Wheel/Nav"]
  G0 --> L1D["L1d: Popups/IME/AT-SPI/scrub"]
  L1A --> G1["G1"]
  L1B --> G1
  L1C --> G1
  L1D --> G1
  G1 --> L2A["L2a: Portals"]
  G1 --> L2B["L2b: Panels"]
  L2A --> G2["G2"]
  L2B --> G2
  G2 --> L3A["L3a: Dialogs"]
  G2 --> L3B["L3b: Phone"]
  L3A --> G3["G3"]
  L3B --> G3
  G3 --> L4["L4+G4"]
  G1 -.-> OS["Other OS M1b"]
```

## Open decisions

- **Low-end UI budgets:** Confirm `<= 1.5/3.0 ms` GPU on `huion`, `<= 2.0/4.0 ms` on `sm_n970u1`, big-core CPU `<= 2.5 ms` on `huion` (compositor `<= 1.0 ms`).
- **Cross-OS branch:** Windows and Android after G1 (recommended: G1 proves popups, IBus, AT-SPI, `filter.scrub`) vs after G2 (portals, clipboard, 38-step).

## Self-audit

- **Enumerated:** 137 prod `.rs` (62,204 lines: 18/4,922 shared, 119/57,282 replaced), `build.rs` (47), `style.css` (686), 114 test-only `src/` (80,539, four without `test`), 2 `tests/`, 737 `#[test]` (585/152) across G0-G4, 33 non-Rust, 38 GObjects, 16 `DrawingArea`s, 7 `TimedAnimation`s, 11 ticks, 12 `FileDialog`s, 13+4 cursors, 38 `bench-chain.json` steps, 4 `gtk-runtime` patches, every traced `top-tier.md` anchor.
- **Proved from code:** `render_thread.rs` has 25 GTK/GLib refs; `vendor/wgpu-hal/src/vulkan/instance.rs:903-906` needs `libxcb` `xcb_connection_t*` and Vulkan for X11, so pure-Rust `x11rb` (`put_image`) sharing `wl_shm`'s software page is smaller and works without Vulkan; `bench_gtk.py:157-190`/`bench_chain_tests.rs:1068` tag `canvas_frames` not `window_frames`; `layers.rs:138,628,774-833` owns rename; `filter.scrub` runs `curves`; `squircle-corners.md` sets `CORNER_FIT` (`0.54`); `PERFORMANCE_TARGETS.md` sets Mid 3/8 and Low 4/12 ms; GTK misses, sysfs, `"unstable"`, `"gtk:[...]"`, missing UI HDR, NDK `target_os = "android"`.
- **Needs measurement (`conditional`):** Totals, G0-G4 120 Hz rates, UI latency/popup open vs GTK, 10x CPU, zero-mismatch glass, `huion`/`sm_n970u1` vs model.
- **Rejected designs checked:** `windows-ui-poc` clears/`surface.configure` (`ab5121306`); `Depth32Float` early-Z; continuous `set_sync` (`dcfd015cd`, 119.81 to 99.79 Hz); `SLACK = 96` (`backdrop_blur.rs:137`); per-group tint (`118dc2af4`); `swash` `COLRv1`; GPL/MPL (`BUI`, `Slint`, `hunspell`); `wgpu` X11 surface; single-surface Linux (fallback only).
