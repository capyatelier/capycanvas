# GPU UI toolkit

[Workspace and UI](README.md) · [Architecture](../architecture.md)

Every client draws its interface with one Rust toolkit, `ctk`, on the shared
`wgpu` device. A platform shell supplies a window, input, surfaces and
operating-system services and creates no widgets
([platform integration](../platforms/README.md)). The toolkit crates know
nothing about Capy Canvas; Capy's components and screens are separate crates on
top of them.

## Crates

| Layer | Crate | Responsibility |
| --- | --- | --- |
| Toolkit | `ctk` | Components, layout, hit testing, focus, the accessibility tree, animation, overlays, text editing, grid reorder (`grid_reorder::{Arrangement, GridDrag, GridHit, slide_rect}`), pointer and gesture dispatch. Forbids `unsafe`. |
| | `ctk-scene` | Windowless scene model: geometry (`Radii::capsule`, `Radii::inset`, `PopupOutline::radii`, re-exported `display_geometry::CornerCurve`), properties, damage and cursors. |
| | `ctk-render` | The `wgpu` renderer for scenes: compositor, layer cache, text, icons and path masks. |
| | `ctk-runtime` | The traits a shell implements, the input router, lifecycle, frame pacing, IME and platform services. |
| | `ctk-loop` | The frame loop, stepped clock and worker, and the Linux and Android kernel clock and loop waker. |
| | `ctk-headless` | A windowless platform for tests and the driver. |
| Shells | `ctk-wayland`, `ctk-win32`, `ctk-android`, `ctk-apple`, `ctk-web` | One per operating system. |
| Capy | `layer-ui-kit` | Capy's components, theme, icons and metrics. |
| | `layer-ui-app` | Capy's declarations: workspace, header, panels, dialogs, bubbles, phone layout and accessibility. |
| | `layer-ui-owner` | The owner loop that holds `UiSession` and the canvas renderer, and the Capy application that joins it to the toolkit. |
| | `layer-ui` | Shared policy: sessions, commands, state, settings and UI text. |
| | `layer-ui-driver` | Headless journeys, golden captures and UI benchmarks. |

`apps/layer-linux-gpu`, `layer-windows-gpu`, `layer-android` (with
`layer-android-gpu`), `layer-apple-gpu` and `layer-web-gpu` start the Capy
application on one shell each.

## Where a change goes

- **Behaviour, state, validation and text:** `layer-ui`, then a headless test.
- **A control that other screens could use, its states and motion:** `ctk`, with
  its theme tokens in `layer-ui-kit`. An app chooses one corner curve for the
  run by overriding `CtkApp::corner_curve()` (default `CornerCurve::SQUIRCLE`),
  which `ctk-runtime` passes through `PipelineHost::with_corner_curve()`,
  `PaintCtx::corner_curve()`, and `HitTestRegions`. To make an
  element shrink while it is pressed, wrap its painting in
  `PaintCtx::press_surface` with a stable key and `CapyTheme::press()`. Under
  reduced motion it shows the pressed tint instead.
- **What a screen contains and how it reacts:** `layer-ui-app`.
- **Pointer, touch and pen routing and gesture claims:** `ctk` and
  `ctk-runtime`, never a per-screen branch on the device or phase. Inside a
  live overflowing scroll viewport, finger and pen drags scroll by default for
  any child that does not claim that drag axis or direct manipulation, and a
  winning scroll delivers no press, focus or edit to the child. A control
  that acts on its press, such as the color wheel, offers
  `GestureOffers::direct_surface()`:
  ctk delivers every press at once and keeps one-finger taps, drags and holds
  with it. A leaf declares double-tap participation beside `gesture_offers` via
  `LeafOffers::tap`, and `ctk` delivers `click_count` and the first origin on
  the real `PointerEvent`: touch and pen discrete double-taps pair on the
  second press (40–300 ms after the first lift, or the host's resolved window):
  controls that drag, scroll, yield to a drag or sit in a scrolling list or
  sheet commit on the second lift, while standalone controls fire on the second
  press and drain that contact through release; mouse keeps its OS rules.
  `TapBinding::along` measures a pair along one axis, for controls that slide
  sideways between taps, and `PointerEvent::second_tap` on a tap's release says
  where and how long a second one counts. A
  second finger cancels the press and makes the contacts a chord
  when it lands within the multi-tap window, or later when both fingers share
  a target that offers a pinch. What such a control does on press must be
  undone by Cancel; commits belong to the release. Declare a drag that sets a
  value with `GestureOffers::adjust` or `direct_slider`: ctk then turns an
  interruption into a release at the last position. A component that is shown
  but must not take input, such as the screen a switch is leaving, returns
  `Presence::Inert`: ctk paints its cached build and publishes no hits, focus,
  hover, tooltip or accessibility nodes for it.
- **Windows, surfaces, native input, clipboard, drag and drop, pickers,
  accessibility transport:** the shell.

Fix a defect in the layer that allows it, so the same mistake cannot be written
again: change the API instead of patching a caller.

## Guards

Window-free tests keep the layers apart. Run them with the crate you changed.

| Test | Checks |
| --- | --- |
| `cargo test --locked -p ctk --test pattern_guards` | Only the resolver writes cursors, interaction state is derived instead of stored, phase and device branches live in ctk claims, screens declare no thresholds, deadlines, tweens or double-click timing, only circles/pills/bubbles use circular corners (G18) and `layer-ui-app` declares no non-token corner radii or rounded-corner `ShapeKind` literals (G18b), drag and direct claims use named kit roles (G22), app rows drag, spring open and find their targets through ctk and the kit's `RowDrag` (G25), only `ctk::text_edit` reads the Ctrl and Command keys; shortcuts and text editing ask `KeyModifiers::primary`, `word` or `shortcut`, and every shell reports modifier changes as `KeyEvent::Modifiers`, from which `ctk::ModifierKeys` gives the app one press and release per held Shift, Ctrl, Alt or logo key. Each rule lists its allowed sites. |
| `cargo test --locked -p layer-ui-app --lib l0_workspace_crates_keep_ctk_shells_and_shared_policy_apart` | Shells never name the app, and timer, node-ID and reported-state sites stay within their allowance tables. |
| `cargo test --locked -p layer-ui-kit --lib ui_boundary` and `cargo test --locked -p layer-ui-app --lib layer_ui_app_boundary_scan_forbids_raw_style_and_draw_cmds` | Components take colours, radii and metrics from tokens, and screens draw through components. |

An allowance table only shrinks: delete an entry when its site is fixed, and
don't add one to pass a guard.

## Parity audits

These audits pin the ctk app to the GTK app it replaced, as regression tests.
Their rows and inventories hold the values GTK had when it was deleted; GTK
source names in them are plain-text citations of that removed code. Counts they
pin only shrink; lower the pin in the change that fixes a row.

| Audit | Run | Covers |
| --- | --- | --- |
| Style rows | `cargo test --locked -p layer-ui-kit --lib style_parity` | Every GTK stylesheet rule, style class and painted colour against the ctk theme, in light and dark. |
| Motion rows | `cargo test --locked -p layer-ui-kit --lib motion_parity` | Every GTK animation site and every app and libadwaita 1.9.4 stylesheet transition against ctk's springs, tweens, travel, pivot and reduced motion, sampled over time. |
| Action inventory | `cargo test --locked -p layer-ui-app --lib every_gtk_interaction_handler_has_the_same_effect_in_the_ctk_app` | Every GTK interaction handler, replayed in the ctk app through `action_inventory.rows`. |
| Structure | `cargo test --locked -p layer-ui-app --lib structure_audit` | Every GTK menu, dialog, preference, panel and toolbar item exists in ctk and acts the same. |
| Claim table | `cargo test --locked -p layer-ui-app --lib every_container_region_gives_each_device_and_gesture_the_claim_gtk_gives` | Which part claims a tap, drag, hold, double tap or secondary press from a mouse, pen or finger in each container region. |

The [testing guide](../development/testing.md#ui-and-input) covers journeys and
pixel comparisons.
