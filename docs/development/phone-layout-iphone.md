# iPhone phone layout

[Developer guide](README.md) · [Phone layout](phone-layout.md) · [Apple development](apple.md)

This guide sets the acceptance bar, reference captures and host integration
rules for presenting the shared [phone layout](phone-layout.md) on iPhone and
narrow iPad windows.

The design is defined in [phone layout](phone-layout.md). This guide does not
restate it, and it leaves the Swift and UIKit structure to the shell. What it
fixes is the bar for calling the port verified, the references you compare
against, and the process and pitfalls that keep the ports aligned.

## What already exists

- **Shared Rust decides everything.** `crates/layer-ui/src/phone.rs` covers the
  tile grid, edge slider bounds, floating sheet layout (`PhoneLayout::sheet_layout`),
  clear area, Android exclusion rectangles and ☰ menu routes/rows
  (`PhoneMenuNavigation`, `PhoneMenuView`). `dialog_presentation.rs` covers
  pages, alerts, canvas panels, headers and escape. Drawer sizing and color fit
  live in `drawers.rs` and `drawer_geometry.rs`; notices in
  `notice_placement.rs`; One-finger drag in `finger_input.rs`; screen-rotation
  compensation in `camera.rs` (`Camera::resize_rotated`).
- **The native transport is in `crates/layer-host`:**
  - **Snapshot fields:** `layout.phone`, `state.phone`, `phone_tools`,
    `phone_sliders`, `capy_caption`, `presented_layer_rows`.
  - **Stateless calls:** `layer_ui::dialog_ui`, for header, escape, alert
    layout, floating width, pane fit, menu presentation and `phone_window`.
  - **Host queries:** drawer frames and measurement, dialog presentation and
    bounds, command search placement (`command_search_placement_in`) and tool
    panel projection.
  - **Document window:** `TabRequest::PhoneMenu`.
  - **Device class:** `NativeHost::set_device_class`.
  - **Rounded corners and rotation:** `PhoneAction::Metrics` carries `corners`,
    `safe_area`, `gesture_insets`, `bars_visible` and `keyboard`; iOS sends
    zeros for `corners` when the OS publishes none and lets safe-area insets
    pad sheet content. `SurfaceConfigure` carries `DisplayRotation` alongside
    the new viewport size.
- **The capability gate** is `Platform::presents_phone_layout`
  (`crates/layer-ui/src/settings.rs`), which enables `Gtk`, `Android`, `Ios`
  and `Web`.

### Reference implementations

| Area | ctk app (behaviour and visual authority) |
| --- | --- |
| Grid, pager, edge sliders | `crates/layer-ui-app/src/phone.rs`, `crates/layer-ui/src/phone.rs`, `crates/layer-ui-kit/src/components/header/phone.rs` |
| Floating sheets and ☰ menu | `crates/layer-ui-kit/src/components/phone_sheet.rs`, `crates/layer-ui-kit/src/components/header/phone_menu.rs`, `crates/layer-ui-app/src/drawers.rs` |
| Editor edge Back | `crates/ctk/src/settle.rs` (`EdgeBackTrack`) |
| Dialog pages, alerts, canvas panels | `crates/layer-ui/src/dialog_presentation.rs` |
| Capture visitor | `crates/layer-ui/src/phone_tests.rs`, `crates/layer-ui-app/src/phone/tests.rs`, headless captures from `layer-ui-driver` |

## References and how to compare

- **The ctk app is the reference for behaviour, content and look.** It renders
  headlessly at any viewport through `layer-ui-driver`, so it can be captured at
  exactly the iPhone sizes you test, on the Mac you build on or on Linux.
- **The ctk Android client is the reference for native system integration:**
  insets, gesture strips, keyboard avoidance and modality.

Capture the references with the headless `layer-ui-driver` journeys at the
iPhone sizes, and pair the images with
`tools/visual/phone_audit.py --reference <manifest> --candidate <captures>`,
which wraps `tools/visual/compare.py`. Key the reference manifest by family,
state, size, theme, text size and fixture, never by file name alone.

### Comparison classes

Every sheet gets exactly one class, recorded after you open it:

| Class | Meaning |
| --- | --- |
| SAME | No visible difference beyond rasterization noise. |
| N | An intentional native difference with a stated reason. |
| R | Rendering only: font rasterization or text metrics, with geometry and content right. |
| STATE | The fixture or state differs. Fix the visitor, not the product. |
| DEFECT | Anything else. It is fixed or explicitly deferred with a reason. |
| INHERITED | A shared limit that every host has, such as alerts at least 300 wide. |
| MISSING | No reference exists. Open and review the iPhone image anyway. |

Geometry, content, order, state, reachability and behaviour must match the
reference. Native control rendering may differ, and is N:
- UIKit controls, SF fonts and the system accent colour;
- native menus and pickers where the iPad app already uses them;
- the uniform shift of the grid, sliders and sheet safe-area padding by the
  reported safe area, which the headless references do not carry.

Never restyle the existing iPad UI to match. "Paired" means opened and
classified, never just captured.

## Definition of done

### Surfaces and journeys

Every surface below is reachable on iPhone, captured, paired where a
reference exists, and classified. These families mirror the ctk
visitors:
- **Frame, grid and edge sliders:**
  - rest in Sketch (6 × 1, no tool settings bar), Paint (5 × 2 with tool
    settings bar) and Photo (6 × 2 with Paint's tiles plus Filters and Fill,
    and tool settings bar);
  - swapped sides (portrait moves sliders to the left edge with grid top-left;
    landscape moves grid top-right, sliders left edge and sheets from the left);
  - Zen mode keeping Capy in the grid's top corner, and ☰ taking that corner
    when Capy has been removed;
  - workspace grid swipe (sideways in portrait, vertically in landscape) with
    the bottom-center workspace name bar and `paint_bar_page_dots`, rubber-band
    at first/last workspace, and switching between one-row and two-row presets;
  - Size and Strength edge sliders: subtle two-tone channel with no glass
    surround in any state (docked, popped out or dragging), half-hidden in
    portrait, spring-in with the floating glass preview card beside the thumb
    on rail or thumb press, relative 1:1 drag from the press,
    stationary rail tap peek, release retract; stationary on the opposite short
    edge in landscape;
  - ☰-only grid, automatic multi-row grids (such as 11 tiles with one empty
    cell and 16 tiles at 4 × 4) and the 21-tile grid;
  - the startup cover, GPU failure and Restart.
- **☰ menu sheet:**
  - floating sheet (`EdgeSheetFrame`, 8 px gap, thin leading grip,
    closed/open/expanded stops);
  - every route `PhoneMenuNavigation` enumerates, both swapped and not;
  - the Drawings page with several drawings, the current check, unsaved dots,
    close buttons and New drawing;
  - the bottom-pinned icon strip in both orientations: Gallery, Preferences,
    Search, One-finger drag (its page), Zen and Swap Sides;
  - sideways subpage push and back swipe cancelled, halfway and completed, with
    the bottom strip staying stationary;
  - a scroll that cancels a row press and a release that activates at most one
    row.
- **Floating sheets:**
  - three stops (closed, open and expanded leaving 72 px of canvas clear of the
    grid) in both portrait and landscape, grip drag (a tap keeps the stop), flick
    release (800 px/s; 700 px/s toward the edge closes), rubber-band past expanded and full-page fallback below
    160 px;
  - every tool set in Sketch, Paint and Photo using the two-column library
    (sets 36% clamped to 104–144 px on the left; items with stroke previews on
    the right; Select single-column), plus Sculpt via Insert Tools;
  - Brush Settings taller sheet (`min(0.55H, 1.15W)` in portrait, transposed in
    landscape), remaining open while painting test strokes on the canvas;
  - Tool Settings opened from ⋯ on the tool settings bar (Paint/Photo) or
    ☰ › Window › Tool Settings (Sketch);
  - Color sheet with wheel floor at 128 px and Palettes visible;
  - Layers sheet spanning sheet width with row swipes, live updates and
    Properties footer switching in place with Back;
  - every Window › panel sheet;
  - live grid tile underline, switching sheets in place from another tile,
    closing from the active tile, sliders and floating bars following sheet
    progress, and an active filter try bar moving into the sheet footer;
  - dismissal by an outside contact and by the next canvas stroke (except Brush
    Settings).
- **Customization:**
  - editable tile hold menu (Remove Tool, Insert Tools…); ☰ and empty-cell hold
    menu (Insert Tools… only);
  - Insert Tools as a full-screen page with grid row preview up to 21 tiles
    (no dividers);
  - 2D hold-drag tile reorder across rows (including moving ☰ and Capy) and
    off-grid cancel;
  - Restore Starting Layout, its alert, then the restored phone grid (leaving
    the desktop arrangement untouched);
  - one layout undo step per edit.
- **Pages and alerts.** Every editor dialog is a page and every short
  confirmation an alert (using the floating sheet gap and corners without a
  grip):
  - Preferences: every page and subpage, choice rows, shortcuts with their
    category, the modifier and pen editors, keymap details and import;
  - New Drawing, with its preset, paper and paper-colour subpages and Save
    preset;
  - Edit Color, with All Swatches and the eyedropper hiding the page while
    picking;
  - Export, with its Size, Color and Presets subpages, the preset name and the
    progress alert;
  - Canvas Size and Image Size;
  - Document Properties;
  - Assign Profile, Convert Color and Change Bit Depth;
  - the source repair, rasterize and interpret dialogs;
  - the profile library;
  - the paper picker and paper rename;
  - palette name and delete;
  - the workspace manager with its prompts and not-saved alert;
  - the toolbar manager and prompt;
  - the unsaved changes, cannot-open, recovery, preserved-package and progress
    alerts;
  - Command Search as an expanded sheet resting on the keyboard;
  - Refine Selection, Frequency Separation, Simplify Paths and pressure/tilt
    calibration as two-stop floating sheets over the live canvas (swipe down
    cancels, Done applies), including with the keyboard open;
  - the workspace save status beside a timed notice.
- **Canvas:** the bottom-center tool settings bar, filter try bar,
  Transform/Crop/Placement bars (hiding sliders), Selection/mask/guide/vector
  bars (stacking above the settings bar and keeping sliders), notices in the
  clear area, the finger-hold loupe and canvas overlays.

### Sizes, themes and text

Capture the families above in both themes at:
- one current iPhone size in portrait and landscape, for example 393×852 pt;
- iPhone SE at 375×667;
- iPhone SE with Display Zoom at 320×568;
- one large Dynamic Type size, the iOS counterpart of the 320×320 16 pt case.
  Pick the content size category whose measured workspace text is closest to
  16 pt, and record the measurement.

Then run journeys, with assertions rather than full sheet pairing:
- 479↔480 in both axes on an iPad window, including transitions mid-stroke,
  mid-slider, mid-reorder and with a sheet open;
- right-to-left with and without Swap Sides;
- a resized open page;
- rotation during a stroke;
- iPad Slide Over and Split View widths, which get the phone layout with the
  device class still Tablet.

### Behaviour that images cannot show

Assert these in Rust or XCTest:
- **One-finger drag:**
  - provisional finger strokes withdrawn by a second finger and by a hold,
    leaving no undo step;
  - Auto paints with a finger until a pen draws, survives a restart, and
    unknown or hover-only pointers never set `pen_seen`;
  - pen wins, and fingers it rejected stay ignored until they lift.
- **Edge Back to gallery:**
  - `EdgeBackTrack` runs in the editor on both side edges (touch only),
    ignoring touches that start over the edge sliders' visible rails/thumbs or
    the tile grid;
  - drives `handle_back_gesture` (`Started`, `Progress`, `Committed`,
    `Cancelled`) to scrub back to the gallery tile;
  - stays disabled while a sheet, menu, dialog, text input or stroke owns
    input, and ignores pen touches.
- **Screen rotation lock:**
  - turning the device reports `DisplayRotation` alongside the new size in one
    `SurfaceConfigure`, with the system rotation animation suppressed;
  - `Camera::resize_rotated` keeps zoom, screen-center document point and
    `flipped` locked to the glass through 90°, 180° and 270° turns even when
    Capy's canvas rotation lock is on, and returns identically on turning back.
- **Undo and layout:** one layout undo step per grid edit; phone grid
  customization (`phone_grid`) and panel reveal leave the desktop arrangement
  unchanged, and older `phone` data stays untouched on disk.
- **Pages and sheets:**
  - a page is modal: shortcuts and canvas contacts don't reach the canvas, and
    focus stays inside;
  - closing returns focus to the opener;
  - Escape and back go through `dialog_escape`, then shared Escape;
  - no page keeps a stale route or contact after it is rebuilt;
  - workspace paging stays off while a sheet, dialog, stroke, tile edit,
    pending switch or Zen is active.
- **Keyboard:** the visible area excludes the keyboard exactly once, sheet
  content ends above it (the sheet becomes a full page when less than
  `SHEET_MIN_EXPANDED` of it would show above the keyboard), and
  a focused field scrolls into view without reserving the keyboard twice.

### iPad must not change

Run `apps/layer-apple-gpu/simulator-smoke.sh` on a control build of the commit
before your change. Diff the failure sets. Any new iPad failure is yours until a
control run proves otherwise.

### Gates

- The normal Rust suites: `cargo test --locked -p layer-ui -p layer-host`.
- The Apple build and tests in [Apple development](apple.md).
- `cargo check -p layer-linux-gpu --tests` whenever shared Rust changes.
- The Windows `smoke` family for shared host or UI changes, following
  [testing](testing.md#windows-validation-scope). Attribute failures against
  main runs.

### Physical devices

The Simulator stands in for neither a pen nor edge gestures nor rotation nor
frame rates. On a physical iPhone:
- no grid tile or sheet content sits under the Dynamic Island, notch or home
  indicator;
- edge Back from either side edge scrubs to the gallery except over the edge
  sliders or the tile grid, or after a vertical start or a long press;
- edge slider drags and grid swipes never trigger unintended edge Back, home
  or Control Center gestures on the first swipe;
- turning the phone keeps the artwork locked to the glass with no spin or flash
  and returns identically when turned back;
- finger painting works in Auto.

On an iPad with Apple Pencil, in a narrow Split View window:
- pen takeover;
- palm rejection until lift;
- pen tilt stays aligned after screen rotation;
- Auto across two windows and a restart.

### Performance

The targets in [PERFORMANCE_TARGETS](../PERFORMANCE_TARGETS.md) apply to every
motion. iPhone is not a tier device. Measure the rows the phone layout touches
on the Apple reference iPad (13-inch iPad Pro, M4) in a narrow window that
presents the phone layout: painting with the grid and sliders visible, sheet
open/drag/close, edge slider reveal and scrub, workspace grid swipe, 2D tile
reorder and ☰ menu swipe-back. Compare against a matched control of main
([measuring](../performance/measuring.md)), and show no regression. If a
physical iPhone is available, record the same rows there.

## Process that worked

- **Plan, then build, in clean stages.** For example:
  1. capture harness, grid, edge sliders, input and the capability gate;
  2. ☰ menu sheet;
  3. floating sheets and two-column libraries;
  4. customization, the dialog shell and its entry dialogs;
  5. the remaining dialogs;
  6. the audit, one fix round, and devices.

  Write each stage's design against the current code with file:line references,
  and stop and report when the code contradicts the plan.
- **Shared first.** If a host needs logic that exists only in another host's
  bridge, move it into `UiSession` or a shared free function and call it from
  both. Don't copy it.
- **Separate capture from implementation.** A second agent builds the
  committed source cleanly, captures every family in every case, opens and
  classifies every sheet, and lists DEFECTs with file:line. The implementer
  fixes only the rows marked FIX. This found crashes and regressions that
  passing journeys missed.
- **Review every checkpoint diff yourself** before the next one builds on it.
  Look for:
  - host policy;
  - duplicated shared logic;
  - test-only switches;
  - explanatory comments;
  - stale contacts;
  - iPad behaviour changes.
- **Verify each code path once.** Drop a check when another passing check
  already covers the same code path, or when it needs new fixture machinery.
  Give each check two attempts, then record it and move on.
- **Run the control first.** On a product failure, run the same check on a
  clean main build before designing a fix. Several suspected regressions were
  main behaviour.
- **Bugs already on main ship alone,** each with its regression test, before
  the change that found them.
- **Clean builds for controls.** Incremental builds have produced broken
  binaries.

## Pitfalls seen on the ctk ports

- **Text squeezed to zero at 280–320 pt.** Titles, search fields and values
  squeezed to zero width. Give titles and fields a usable minimum, and wrap or
  stack instead of shrinking to nothing.
- **Shared rules the host forgot to call.** Check two-column library sizing
  on phones (36% clamped to 104–144 pt), preview row heights (`tool_preview`),
  presented layer rows and the context menu anchor (`menu_presentation`).
  Search the ctk app for every shared call it makes, and make the same ones.
- **Nested dialogs in a scrolling container.** These measure an infinite
  height. Host page-owned sheets and alerts above the page, never inside its
  scroller.
- **A keyboard-aware floating card on a large screen.** It moves when the
  keyboard opens and breaks drags. Only phone pages and alerts follow the
  keyboard-reduced area.
- **Two cancel paths for system Back or edge-swipe dismissal.** Route it
  through the shared Escape order, and keep a single handler.
- **Click suppression after a grid tile hold.** It must end with that gesture,
  or VoiceOver activation stays dead.
- **Safe areas and system gesture areas.** These are native facts for the
  shared insets, not host margins ([safe areas](#shared-rules-to-consume)).
- **Default workspaces differ by platform.** Mobile platforms start in Sketch,
  desktops in Paint. Restore the reference fixture's workspace for every state.
- **Captures taken before the frame settles.** A capture taken before the
  brush is ready, or before a page transition settles, shows a stale state.
  Wait for the published state and an idle UI.
- **Large Dynamic Type sizes.** Follow the narrow and large-text rules in
  [phone layout](phone-layout.md) (merged stops and full-page fallback below
  `SHEET_MIN_EXPANDED`). Report clipping; don't invent host rules.

## Shared rules to consume

The ctk app consumes these shared decisions; the iPhone client takes them from
Rust instead of restating them in Swift.

- **Keyboard height.** `PhoneAction::Metrics` carries `keyboard`, and
  `PhoneLayout::sheet_layout` leaves sheets where they rest and ends their
  content (including Command Search and any sheet with a focused text field)
  above the keyboard. The ctk Android shell sends the keyboard inset minus the
  visible system-bar inset, at its final value when the keyboard animation
  starts
  (`apps/layer-android/gpu/src/main/java/art/capycanvas/ctk/CtkShell.kt`). iOS
  sends `keyboard` from the keyboard layout guide's final frame
  (`keyboardWillChangeFrame` end frame), once per show, hide or frame change,
  not per animation frame. The web page asks Chrome to resize its content
  for the keyboard (`interactive-widget=resizes-content`), so the visual
  viewport ends at the top of the keyboard or of anything Chrome shows above
  it. While its text field has focus after a touch or pen press, the web
  shell pins the canvas to its height without the keyboard and sends how far
  the visual viewport ends above the canvas bottom (`ctk-web`
  `keyboard_inset`). Verify
  Palette search with a complete result row and Tool Settings' Size entry above
  the real keyboard in portrait and both landscapes, in light and dark.
- **Safe areas, corners and edge Back.** `PhoneState::resolve` places the grid
  clear of safe and cutout insets (12 pt side margin, 8 pt below camera), and
  `PhoneLayout::sheet_layout` floats sheets 8 pt inside the physical screen
  edges, padding sheet content by `safe_area` and matching outer corners to
  reported screen corner radii inset by 8 pt (using the standard surface radius
  when corners are zero). Android reports `gesture_insets` and `bars_visible`
  and applies `PhoneLayout::android_exclusion_rects` (slider rails and grid
  leading-edge band only; empty while sheets, menus, dialogs or the gallery are
  open). iOS reports safe areas, runs two-edge `EdgeBackTrack` in the editor
  excluding touches over the edge sliders and tile grid, suppresses the system
  rotation animation while sending `DisplayRotation` in `SurfaceConfigure`, and
  auto-hides the home indicator. Verify unchanged grid bounds when opening
  sheets, pages and the keyboard, and visible page actions in portrait and both
  landscapes.
- **Phone grid holds and 2D reorder.** Holding an editable tile opens Remove
  Tool and Insert Tools… and arms 2D `ReorderDrag` across rows on movement;
  holding ☰ or an empty cell opens Insert Tools… only (☰ can still be moved
  after holding, never removed). Verify menu visibility before Up, retained
  menu after Up, same-contact cross-row reorder, cancellation and mouse pickup.
- **Brush size tiles grow around their labels.** `brush_size_tile` returns the
  tile for a measured label. iOS measures complete labels and consumes the
  query. Verify labels at every text size.
- **Alerts decide their own layout.** `alert_dialog_layout` returns the width,
  whether the window is short and whether responses stack, within the viewport
  width. Phone alerts use the floating sheet gap and rounded corners without a
  grip and keep responses outside the message scroller. Verify Unsaved Changes
  at 320×320 with 16 pt text and at 280×280, in both themes.
- **Pressure and tilt graphs keep a minimum square.** The views expose
  `graph_minimum`, which iOS consumes while keeping a positive plot and visible
  axis gutters. Verify 891×412 and 320 pt with 16 pt text, in both themes.
