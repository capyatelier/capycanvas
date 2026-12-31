# GPU UI toolkit

[Workspace and UI](README.md) · [Architecture](../architecture.md)

Every client draws its interface with `ctk`, a Rust toolkit that runs on the
same `wgpu` device as the canvas. A platform shell supplies the window, input and
system services and creates no widgets
([platform integration](../platforms/README.md)). This page follows a change from
state to pixels, then lists the crates and the checks that keep them apart.

## Retained components

<p align="center"><img src="../assets/engine/toolkit-build.svg" width="880" alt="A row of state values feeds five components, which produce ranges of one command list. One value has changed. Only the component that read it runs again and replaces its range."></p>

Dragging a slider changes state on every pointer event, and a 120 Hz display
leaves 8.3 ms to show the result.

A component is a function from state to a subtree: drawing commands, hit regions,
focus stops and accessibility nodes. It reads state through selectors, and `ctk`
stores each selector with the value it returned. When state changes, the
selectors run again:

```text
reuse if   selectᵢ(state) = valueᵢ   for every i
     and   viewport, scale, fonts and the component's own
           hover, press and focus are unchanged
```

Values are compared by equality and shared lists by pointer, so an unchanged
component costs its selectors. A component that asks for the whole state is
rebuilt every time. A rebuilt subtree is compared with the stored one, and only a
difference gives it a new revision number and counts as damage.

Subtrees are joined into one flat command list. Commands name their transform,
clip, opacity and scroll area by index, and each subtree numbers its own from
zero, so joining copies the commands and adds an offset to every index. The
finished list is immutable, and the compositor receives it by pointer.

Position, clipping, opacity and scroll offset are stored beside the list in four
property trees. Changing a node moves or fades everything under it without
touching a command.

Layout is rectangle arithmetic inside the component. A row places its fixed slots
from both ends and gives what remains to the filling slot; there is no constraint
solver. Long lists have a fixed row height, so the visible rows follow from the
scroll offset by division. Three more are built on each side, up to 41 in all.

## Motion without layout

<p align="center"><img src="../assets/engine/toolkit-motion.svg" width="880" alt="A scroll offset plotted against time. A fling passes the end of the list and springs back. The compositor samples the curve at every refresh, including those covered by one long layout."></p>

The interface thread hands motion to the compositor thread as data: a node in the
property trees, a target and a curve. For each frame the compositor evaluates the
curve and writes the value into a working copy of the trees. Every curve is a
closed-form function of elapsed time, so a missed frame leaves no error behind.

Controls and panels move on springs. With *d* the distance from the target, *v*
the velocity, and stiffness *k*, mass *m* and damping *c*:

```text
ω = √(k/m)      ζ = c / (2·√(k·m))      ω′ = ω·√(1 − ζ²)

ζ = 1    x(t) = target + (d + (v + ω·d)·t) · e^(−ω·t)
ζ < 1    x(t) = target + (d·cos ω′t + (v + ζ·ω·d)/ω′ · sin ω′t) · e^(−ζ·ω·t)
```

A movement ends once less than 0.25 px of it is left. If the target changes on the
way, the new curve starts from the sampled value; scaling and scrolling also keep
their velocity.

A flick follows the fling curve of Android's scroller. With release speed *v*, at
most 8,000 px/s, and deceleration *D* = 778 px/s²:

```text
r = ln 0.78 / ln 0.9 ≈ 2.358
T = (0.35·|v| / D)^(1/(r − 1))      duration in seconds
S = D·T^r                           distance in pixels
x(t) = x₀ ± S·spline(t/T)           spline: 101 points
```

If the fling would pass the end of the list, inverting the table gives the moment
it arrives there. A critically damped spring with ω = √1000 s⁻¹ takes over at that
moment with the speed the curve had. A finger pulling *x* past the end moves the
list by `0.55·x·L / (L + 0.55·x)`, where *L* is the length of the viewport.

Wheel and touchpad scrolling skips layout too. The input router computes the
offset against the scene on screen and sends it straight to the compositor. The
interface thread receives the same event, so the next scene includes it. Offsets
carry a scene number and an input number, and the compositor ignores one meant for
another scene or older than the last it applied. Two cases go to the interface
thread first and wait for a layout in progress: a touchpad pull past the end of
the list, and a finger drag, because a control under the finger may claim it.

A list rebuilds its rows once it is 44 px from the offset they were built for. If
layout falls more than the three spare rows behind, the list keeps moving and
shows empty space.

## Late latching

<p align="center"><img src="../assets/engine/toolkit-latch.svg" width="880" alt="A scene waits until a lead time before the refresh and is then drawn. A chart shows the lead over 88 frames: it jumps after a slow frame and decays while frames are fast."></p>

A frame drawn right after a refresh waits for the next one while newer input
arrives. A frame drawn too late misses its refresh. The compositor starts drawing
a lead time *L* before the refresh and learns *L* from its own frames. With refresh
period *P*:

```text
draw ← max(last draw time,     draw − draw/16)
wake ← max(last wake-up delay, wake − wake/16)
L    = clamp(max(base, draw + wake + 1 ms), 1.5 ms, ¾·P)
```

`base` starts at 2 ms. Two missed refreshes in eight frames raise it by
`2·max(P/32, 0.2 ms)`, and 48 frames on time in a row lower it by half that. Draw
time is measured on the CPU, up to submission; a slow GPU shows only as missed
refreshes and widens the lead through `base`.

Refresh times come from presentation feedback on Wayland, a vertical-blank thread
on Windows and the system's frame targets on Android and Apple. When a canvas
frame is also due, the interface lets it go first, for at most one refresh.

The native threads are the shell (window and input), `ctk-ui` (layout), `ctk-comp`
(interface compositing), `ctk-owner` (document) and `canvas-gpu` (canvas and
presentation). On Apple devices the shell is the main thread. In a browser all of
them are stages on one thread: waiting messages are handled first, in the order
document, canvas, layout, shell, compositor, and then one stage draws. A browser
reports no presentation times, so frames start at `requestAnimationFrame`, without
a lead.

## Damage

<p align="center"><img src="../assets/engine/toolkit-damage.svg" width="880" alt="Three views of one panel. The changed component marks its whole area. Comparing commands leaves one row, rounded to a 16-pixel grid. An image two frames old also needs the row that changed in the frame before."></p>

At 3840 × 2160 the interface image has 8.3 million pixels, and a moving slider
changes a few thousand. Damage is narrowed in three steps:

1. **Component.** Take the area of every subtree with a new revision, and the old
   and new areas of everything that moved.
2. **Commands.** Compare the new command list with the last one. Trim equal
   commands from both ends. If the two remainders have the same length, compare
   them pair by pair; otherwise all of them count. Intersect the areas that differ
   with step 1 and round outward to a 16 px grid.
3. **Image age.** An image last drawn *a* frames ago needs the damage of every
   frame since, `Dₙ ∪ … ∪ Dₙ₋ₐ₊₁`. Above 70% of the window, redraw all of it.

Step 2 is for large components. Without it, dragging one card in a dialog
repaints the whole dialog and the canvas and glass behind it. The comparison is
linear in the number of commands. When a command is added in one place and another
changes elsewhere, everything between them is repainted.

Commands are batched by pipeline and texture. A command joins an earlier batch if
nothing drawn in between overlaps it, so paint order is kept wherever it is
visible.

The canvas thread composites the interface image while `ctk-comp` draws the next
one. There are two images. The compositor draws into the one that is neither the
newest nor in use by the canvas, and waits if there is none. With one image, the
canvas could read which areas the interface covers and then sample a newer frame
through them. The second image costs 33.2 MB at 3840 × 2160.

The content of a moving panel is rendered once into a texture, from its second
frame of movement, and copied until it stops. These textures share 64 MiB. At
rest the panel is drawn directly, so its text stays sharp. Glass that floats over
other panels has textures of its own
([panel transparency](panel-transparency.md)).

## Text and icons on the pixel grid

<p align="center"><img src="../assets/engine/toolkit-text.svg" width="880" alt="The same ring rasterized at four horizontal positions a quarter pixel apart. Each pixel is as dark as the area of the ring it contains."></p>

At a scale of 1.25 few letters start on a whole pixel. Rounding each one makes the
spacing uneven, and sampling a stored glyph between pixels blurs it. `ctk`
rasterizes a glyph at the quarter pixel it is needed at:

```text
x′ = ⌊4x + ½⌋ / 4      phase = 4·(x′ − ⌊x′⌋)      y′ = ⌊y + ½⌋
```

Each phase has its own atlas entry, copied texel to pixel. A letter is at most ⅛ px
from its place, the baseline is on a whole pixel, and a letter needs up to four
rasters per size. Rotated text uses quarter pixels on both axes and steps of 1/16
degree. While a control's scale is animating, one raster is stretched.

Boxes have their edges rounded to whole pixels. Lines 1 to 4 px thick have
position and thickness rounded separately, so equal dividers stay equally thick. A
moving panel is shifted as a whole to the nearest pixel. At a fractional offset, a
tab and the panel below it show a hairline seam between them.

Labels are measured at scale 1 and drawn at the device scale, where their advances
can add up slightly wider. A label that would wrap for this reason is laid out
again with half a pixel more room.

The glyph atlas is 1024 × 1024. When it is full, all glyphs last used in the
oldest frame leave together. Removing them one at a time left gaps too scattered
for a large letter to fit.

Icons are rasterized from SVG at their exact pixel size. A one-color icon is
stored in white and tinted as it is drawn, so its states share one raster.

## Input against the frame on screen

When a press arrives, the interface thread may already have built a newer layout
than the one on screen. With each presented frame the compositor publishes the
scene number, the hit regions and the scroll offsets and transforms it drew with.
A press is moved back through those offsets and tested in reverse paint order.
Rounded corners are tested on the same [superellipse](squircle-corners.md) they
are drawn with. The press keeps that layout until it is released, separately for
mouse, touch and pen.

Accessibility follows the same frame. The tree describes the presented layout with
its bounds moved by the presented offsets, and only changed nodes are sent, while
an assistive tool is connected. AccessKit carries the tree on native platforms; in
a browser it is mirrored into ARIA elements.

An input method edits its own copy of the text, and the app's confirmation of each
edit comes back later. Applied late, a confirmation can undo letters typed since;
in Korean it split syllables. `ImeComposer` queues up to 64 states it expects
back. A confirmation that matches one of them clears it and those before it. Any
other state is an edit made by the app and replaces the input method's copy.

## Crates

The toolkit crates know nothing about Capy Canvas.

| Layer | Crate | Responsibility |
| --- | --- | --- |
| Toolkit | `ctk` | Components, layout, focus, accessibility tree, animation, overlays, text editing and gestures. Forbids `unsafe`. |
| | `ctk-scene` | The scene: commands, property trees, hit regions and damage. No window. |
| | `ctk-render` | The `wgpu` renderer: compositor, layer cache, text and icons. |
| | `ctk-runtime` | The traits a shell implements, input router, frame pacing and input methods. |
| | `ctk-loop` | The frame loop, workers, and the Linux and Android clock and waker. |
| | `ctk-headless` | A platform without windows, for tests and the driver. |
| Shells | `ctk-wayland`, `ctk-win32`, `ctk-android`, `ctk-apple`, `ctk-web` | One per operating system. |
| Capy | `layer-ui-kit` | Capy's components, theme, icons and metrics. |
| | `layer-ui-app` | What each screen contains: workspace, panels, dialogs and phone layout. |
| | `layer-ui-owner` | The loop that owns `UiSession` and the canvas renderer. |
| | `layer-ui` | Shared policy: sessions, commands, state, settings and UI text. |
| | `layer-ui-driver` | Headless journeys, golden captures and UI benchmarks. |

`apps/layer-linux-gpu`, `layer-windows-gpu`, `layer-android` (with
`layer-android-gpu`), `layer-apple-gpu` and `layer-web-gpu` each start Capy on one
shell.

## Where a change goes

| Change | Place |
| --- | --- |
| Behavior, state, validation, text | `layer-ui`, then a headless test |
| A reusable control, its states and motion | `ctk`, with theme tokens in `layer-ui-kit` |
| What a screen contains and how it reacts | `layer-ui-app` |
| Pointer, touch and pen routing, gesture claims | `ctk` and `ctk-runtime` |
| Windows, native input, clipboard, drag and drop, pickers, accessibility transport | The shell |

Fix a defect in the layer that allows it: change the API instead of patching a
caller.

Screens never branch on the device or pointer phase. They declare what a control
accepts, and `ctk` arbitrates:

- In an overflowing scroll area, finger and pen drags scroll unless the child
  claims that axis. A winning scroll delivers no press, focus or edit to the
  child.
- A control that acts on its press, such as the color wheel, offers
  `GestureOffers::direct_surface()`. Whatever the press does must be undone by
  Cancel; commits belong to the release.
- A drag that sets a value uses `GestureOffers::adjust` or `direct_slider`, which
  turn an interruption into a release at the last position.
- Double taps are declared with `LeafOffers::tap`. Touch and pen pairs land 40 to
  300 ms after the first lift, or within the host's own window; the mouse keeps its
  system rules.
- `PaintCtx::press_surface`, with a stable key and `CapyTheme::press()`, shrinks an
  element while it is pressed. Under reduced motion it shows a tint.
- A component that is shown but takes no input returns `Presence::Inert`.

## Guards

Window-free tests keep the layers apart. Run them with the crate you changed.

| Test | Checks |
| --- | --- |
| `cargo test --locked -p ctk --test pattern_guards` | Device and phase branches, gesture thresholds, timers, cursors, modifier keys and corner shapes stay in the layer that owns them. Each rule lists its allowed sites. |
| `cargo test --locked -p layer-ui-app --lib l0_workspace_crates_keep_ctk_shells_and_shared_policy_apart` | Shells never name the app. Timer, node-ID and reported-state sites stay in their allowance tables. |
| `cargo test --locked -p layer-ui-kit --lib ui_boundary` and `cargo test --locked -p layer-ui-app --lib layer_ui_app_boundary_scan_forbids_raw_style_and_draw_cmds` | Components take colors, radii and metrics from tokens, and screens draw through components. |

An allowance table only shrinks: delete an entry when its site is fixed, and don't
add one to pass a guard.

## Parity audits

These regression tests pin the ctk app to the GTK app it replaced, using the values
GTK had when it was deleted. Pinned counts only shrink; lower the pin in the change
that fixes a row.

| Audit | Run | Covers |
| --- | --- | --- |
| Style rows | `cargo test --locked -p layer-ui-kit --lib style_parity` | GTK stylesheet rules and painted colors, light and dark |
| Motion rows | `cargo test --locked -p layer-ui-kit --lib motion_parity` | GTK and libadwaita animations, sampled over time |
| Action inventory | `cargo test --locked -p layer-ui-app --lib every_gtk_interaction_handler_has_the_same_effect_in_the_ctk_app` | GTK interaction handlers, replayed through `action_inventory.rows` |
| Structure | `cargo test --locked -p layer-ui-app --lib structure_audit` | GTK menu, dialog, preference, panel and toolbar items |
| Claim table | `cargo test --locked -p layer-ui-app --lib every_container_region_gives_each_device_and_gesture_the_claim_gtk_gives` | Which part claims each gesture from a mouse, pen or finger |

The [testing guide](../development/testing.md#ui-and-input) covers journeys and
pixel comparisons.

## Where the code is

| Part | Code |
| --- | --- |
| Reads, reuse and joining | [`component.rs`](../../crates/ctk/src/component.rs), [`retained.rs`](../../crates/ctk/src/retained.rs) |
| Layout | [`ctk/src/layout`](../../crates/ctk/src/layout) |
| Springs, flings and running motion | [`anim.rs`](../../crates/ctk/src/anim.rs), [`settle.rs`](../../crates/ctk/src/settle.rs), [`motion.rs`](../../crates/ctk/src/motion.rs) |
| Scene, property trees, hit testing | [`display.rs`](../../crates/ctk-scene/src/display.rs), [`property.rs`](../../crates/ctk-scene/src/property.rs) |
| Compositor thread and pacing | [`compositor.rs`](../../crates/ctk-runtime/src/compositor.rs), [`pacing.rs`](../../crates/ctk-runtime/src/pacing.rs) |
| Damage | [`invalidation.rs`](../../crates/ctk/src/tree/invalidation.rs), [`damage.rs`](../../crates/ctk-scene/src/damage.rs), [`ctk-render/src/compositor.rs`](../../crates/ctk-render/src/compositor.rs) |
| Two images, moving panels | [`composed.rs`](../../crates/ctk-render/src/composed.rs), [`retained_layers.rs`](../../crates/ctk-render/src/compositor/retained_layers.rs) |
| Text and icons | [`text.rs`](../../crates/ctk-render/src/text.rs), [`icons.rs`](../../crates/ctk-render/src/icons.rs) |
| Input routing and input methods | [`router.rs`](../../crates/ctk-runtime/src/router.rs), [`ime.rs`](../../crates/ctk-runtime/src/ime.rs) |
| Browser scheduling | [`frame.rs`](../../crates/ctk-loop/src/frame.rs), [`ctk-web/src/host.rs`](../../crates/ctk-web/src/host.rs) |
