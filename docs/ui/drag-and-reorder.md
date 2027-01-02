# Drag and reorder convention

[Workspace and UI](README.md)

This is the required interaction convention for all Capy Canvas frontends.
It applies to existing and new reorderable controls, including their docked,
floating, collapsed-column, and drawer presentations. Older implementation
descriptions do not override it.

## Pickup rules

| Surface under the contact | Mouse | Touch | Pen |
| --- | --- | --- | --- |
| Reorderable button or tile body | Hold, then drag | Hold, then drag | Hold, then drag |
| Saved palette color tiles | Drag without a hold | Drag without a hold | Drag without a hold |
| Customize Title Bar: entire editable item or component-bank chip | Drag without a hold | Drag without a hold | Drag without a hold |
| Phone Add Tools grid preview: the tools being added (other tiles only pick where they go) | Drag without a hold | Drag without a hold | Drag without a hold |
| Grab handle, including a handle inside a tile or list row | Drag without a hold | Drag without a hold | Drag without a hold |
| Title bar, panel/tab strip, individual workspace tab, unused draggable header space | Drag without a hold | Drag without a hold | Drag without a hold |
| Other reorderable list-row bodies | Drag without a hold | Hold, then drag | Hold, then drag |
| Layer-row body | Drag without a hold | Scroll or swipe; use the grab handle to reorder | Scroll or swipe; use the grab handle to reorder |
| Tool bubble face, slider center, color-plate rim or Layers card edge | Drag without a hold | Drag without a hold | Drag without a hold |

“Without a hold” means no time delay is required: movement slop distinguishes a
click from a drag on immediate drag controls. On ordinary buttons, rows and tiles,
a press stays eligible for a tap or hold while the contact remains inside the
control expanded by the slop margin; the first exit ends the tap and hold for
that contact even if it returns, and overflowing scroll areas still win on their
scroll axis. “Hold, then drag” requires a hold inside the control's expanded
bounds to arm reordering before subsequent movement from the arm point starts the
drag. Waiting alone does not move anything or create an undo entry. Use native
long-press timing and slop where available; a larger distance threshold is not a
substitute for a hold.

Shared Rust resolves one logical touch slop, long-press time and double-tap
time per host (Android `ViewConfiguration` when present, Linux portal drag
threshold when present, otherwise 8 pt, 400 ms and 300 ms) and drives tap,
double-tap, hold and drag admission across desktop, web and mobile shells.
Touch and pen double-taps pair on the second press: on a control that drags,
scrolls, yields to a drag or sits in a scrolling list or sheet, the double-tap
commits on the second lift (so a second press that drags or scrolls keeps
moving instead of firing); a standalone control fires on the second press and
drains that contact. Mouse double-clicks keep their OS timing.
Tab selection remains available until input admits a drag.

Saved palette color tiles are an explicit exception: they reorder immediately
after native movement slop with every device. A short tap selects the color;
a stationary touch/pen hold opens its context menu. Scroll long palettes from
the gaps, scrollbar, wheel or trackpad; dragging near an edge scrolls during
reordering. The lifted color follows the grab point, and neighboring colors slide
around its proposed slot. Hovering previews order without editing the palette;
a valid release commits one move. Resolve the final slot from release coordinates,
independently of earlier asynchronous preview replies. A preview reply belongs to
one request in one contact, including across scrolling. Other interactive tiles
keep the hold rule.

An explicit handle takes precedence over its enclosing row or tile. Other child
controls retain ordinary click/edit behavior until a recognized reorder gesture
claims the contact. Title/tab bars use the immediate rule even when a tab looks
like an icon button. A collapsed-column icon outside a tab bar uses the tile rule
if it supports dragging. Classify by the visible hit surface, not only by the
Rust drag payload: `DockItem::Panel` can originate at a tab, grip, or icon tile.

Keep native controls and their ancestors in place while a contact can still
become a click. Raising, reparenting or replacing a pressed container can cancel
pen and touch capture. Transfer capture after a hold or drag wins, then change
the presentation; a press alone must not change stacking order.
Pointer cleanup must also preserve a menu opened by the native click. Dismiss
menus explicitly when cancellation, a new contact or a drag takes ownership.
Native flyout tracking must retain window cancellation after the contact ends.
Abandoning an unclaimed drag candidate must leave native child clicks available;
native scrolling or an admitted gesture can cancel them. Held menus must keep
the original contact available for dragging. Pending menu replies belong to the
same source and must retire with dismissal, cancellation or a later native press,
including presses on controls outside registered drag sources. Register that
ownership before requesting the menu and retain it through native opening.
Custom hold recognition owns the loaded visual tree, including template and
content children, and refreshes ownership when a contact begins. Native text
editing keeps its own gestures.
Native list-item clicks own row activation; drag completion must not synthesize
a click from distance or elapsed time. Retire an unclaimed candidate when it
leaves the observed surface; captured gestures retain their terminal events.
Native editors and submenus handle Escape before ancestor gesture cancellation.
Windows shortcut owners use `ShortcutKeys`: other keys preview, while unhandled
Escape bubbles through `KeyDown`.

In **Customize Title Bar**, the whole item is a placement surface, not an active
tool button. Its body and decorative grip both drag immediately after slop.
The component bank has no click, tap or keyboard activation: a component must
be dropped into the bar, and Add Tools opens its picker only on a valid drop.
Selecting an existing bar item still supports keyboard move/remove and context
menus. Outside this editor, ordinary tile holds and native window movement keep
their existing rules.

Pen includes stylus contacts such as Apple Pencil. Do not infer mouse behavior
from “not touch,” the absence of a touch sequence, or synthesized mouse events
when the native API provides the original device type.
Layer snapshots publish `drag_from_handle` and `drag_from_body` from Rust.
Every client reads those instead of the row's lock or drop flags, latches
pickup eligibility at the start of a contact, and retires an active drag preview
when its row stops being eligible; closing a swipe cannot turn that same contact
into a reorder. Shared pickup validation rejects locked rows, including inherited
locks: their handle is disabled and their body device list is empty. Destination
drop eligibility stays separate.

Mouse/pen feedback on hold-to-reorder tiles (including toolbar/drawer
tiles and collapsed-column panel icons) is the regular pointer before pickup,
`grab` after the hold arms pickup, and `grabbing` during dragging. Release, cancellation,
focus loss, or source invalidation restores the cursor. This feedback does not
change the immediate pickup rule for handles and title/tab bars. Panel tabs and
unused tab-header space use the regular pointer before dragging. Primary contact
selects a tab immediately; retain its native button and ancestors through that
selection so the same contact can become a drag. Capture preview geometry at
pickup from that retained source. Keep its selected appearance current when
selection publication arrives after pickup.

While a tab slides within its pane, the moving tabs indicate the destination;
show no insertion line. Once the tab undocks, show its destination drop hint.

Dragging a title-bar button, a brush or medium row, or a toolbar tool (other
than slider and Tool Options tiles) out of its bar, panel or drawer takes a
[tool bubble](tool-bubbles.md) without a hold. A brush or medium row and a
tearable toolbar tile wait until the contact leaves the row or tile's expanded
bounds before claiming an unheld drag, so short drift inside the control still
taps and list scrolling still wins along its scroll axis. Holding a brush or
medium row without a menu arms dragging silently without consuming a still tap;
moving after the hold drags immediately. A held toolbar tile still reorders;
when it is released on the canvas past the 80-pixel line it takes a bubble too.
Dropping an own brush set, from the Brushes drawer or Tool Set, on a Pen,
Pencil, Paint Brush or Airbrush button shows the set under that tool and leaves no bubble
(`ScenePartTables::show_under_target`).

On desktop, a drag from any title-bar control moves the window after native
slop; drawing tabs slide sideways and move the window from a steeper start
([title bar](window-bar.md#customize-inline)).

In the phone layout, swiping the tile grid sideways in portrait (up or down in
landscape) before a hold switches workspaces on the shared `DirectSwipe` settle
track, sliding the grid with the finger and settling past half the page stride
or above 300 px/s; a tap activates the tile and a stationary hold starts
editing. On narrow Linux windows, the free area of a window-controls glass pill moves
the window (and double-click maximizes), while native caption buttons keep
their actions. Capy is an ordinary grid tile and no longer drags
to swap sides; Swap Sides lives in the ☰ menu sheet's icon strip.

On phone grid tiles, a stationary hold lifts the tile; a touch or pen hold also
opens Remove Tool and Insert Tools… before release (or Insert Tools… alone on
☰ or an empty cell). Moving after the hold closes the menu and reorders in two
dimensions across rows (`ReorderDrag`), including ☰ and Capy; release without
dragging keeps the menu open. Mouse holds only arm pickup. Releasing off the
grid cancels. Escape, resize, rotation and threshold crossing cancel without a
layout change; phone drags never create tool bubbles.

Floating phone sheets drag from their thin leading-edge grip, their measured
header and the [edge reach](panel-customization.md#edge-reach) of their
canvas-facing edge: 36 logical pixels inside, 24 over a list that scrolls along
the drag, and 36 over the canvas for one finger that doesn't draw. Sliders,
wheels and other controls that drag keep their contacts; buttons keep taps and
holds. Sheets drag along the sheet axis across closed, open and expanded stops
(open and closed for canvas panels). A release toward the edge at 700 px/s or
faster closes the sheet from any stop. Other releases settle to the nearest
stop below 800 px/s or step one stop on a faster flick. Sheets rubber-band past
expanded. A tap on the grip or header leaves the stop unchanged. Lists inside the
sheet keep their own scrolling and row swipes.

## Scrolling, menus, and cancellation

- Pen drags scroll lists like touch; mouse drags never pan lists.
- A reorder drag resting at a list's scrolling edge keeps scrolling: its owner
  returns `Update::with_pointer_tick` with `ReorderDrag::edge_scroll_due`, and
  ctk redelivers the captured pointer at that time. The gallery grid, saved
  palettes and Quick Menu tab cards share `ctk::GridDrag` for grid reordering
  (tab cards drag immediately with mouse or from their corner grip, and after a
  hold on touch or pen).
- A dragged row opens the target it rests on when its owner returns
  `ctk::GridHit::Opens`; the drag reports `GridStep::Open` after
  `SPRING_LOAD_NS` and needs no app timer. Brush and set rows of the Brushes
  drawer and the Tool Set drag through the kit's `RowDrag`.
- Panel scrollbars appear for mouse interaction. Pen and touch hide them and
  leave the panel edge available to grab handles. Switching devices preserves
  the scroll position and viewport size.
  Hosts classify native input before scrollbar pickup; promoted mouse events
  retain their pen or touch identity. ctk draws its own scrollbars; AppKit and
  UIKit retain their native scrollers.
- A touch or pen swipe left across a layer row reveals **Lock** (or **Unlock**),
  **Duplicate** and **Delete**. A reverse swipe or an outside click closes it.
  Shared Rust supplies their order, labels and availability. They act on the swiped row and
  retain shared Undo. A locked parent disables changes to its children; Quick
  Mask offers only Delete. The action strip fits the row width and keeps its full
  width throughout the swipe; the moving row reveals clipped buttons without
  resizing them. Full labels remain available through accessibility and tooltips. Swiping right
  on a closed paint-layer row toggles alpha lock. Locked layers cannot toggle alpha
  lock. Release commits one undo step; a short or cancelled swipe changes nothing.
  Swiping right to close Delete does not also toggle alpha lock.
  A displaced layer row cannot start a reorder until it has returned to its
  resting position, including the closing animation. Each host fades the grab handle
  with swipe distance, reaching zero opacity at full reveal and returning to full
  opacity at rest. Keep the handle in the layout and animate opacity with the row's
  existing swipe transform, using native animation or compositor transitions.
  Release and close settle over 150 ms; disabled animations go directly to the
  target without leaving a displaced input surface.
- Group rows use the same right swipe to toggle Pass Through, whether the
  folder is expanded or collapsed. Returning to isolation makes the group Normal.
  Locked groups and groups needed by clipping or attached effects
  cannot enter Pass Through. The shared optional row action controls availability;
  closing Delete, a short swipe and cancellation never change group mode.
- Before a touch/pen list-row hold wins, motion remains available to normal list
  scrolling and cancels the pending reorder hold. Lifting, cancellation, capture
  loss, focus loss, or invalidating the source also retires pending holds.
  Layer-row bodies keep scrolling and swipe gestures; holding opens their context
  menu without arming reordering. Their grab handles reorder immediately.
- A plain drag on a tile must not reorder it before the hold, except on saved
  palette color tiles and the explicit title-bar customization surface. Preserve
  scrolling when its container scrolls; this convention does not add scrolling to toolbars
  whose existing layout deliberately clips overflow.
- Only touch and pen holds open context menus. Mouse holds never open menus,
  including on tiles, list rows, tabs, and handles; mouse tile holds only arm
  reordering. Preserve secondary-click and existing keyboard menu actions.
  Where a reorderable surface has a context menu, a touch/pen hold can show it
  and arm dragging with the same contact.
  Close the menu when dragging starts; retain it when released without dragging.
  Cancelled holds/drags must not leave a stuck menu, pressed tile, or grab.
- Suppress the ordinary click after a recognized hold or drag, so release cannot
  activate a tool, toggle a layer control, or reopen a dismissed drawer. A short
  click/tap continues to perform its existing action. Name editing and native
  text selection keep their existing ownership.
- Handles and title/tab bars can still have context menus, but opening a menu
  must not become a prerequisite for their drag. Mouse list rows drag immediately.
- Workspace-manager grips open Move Up / Move Down on an ordinary click, tap,
  Enter or Space. Movement still starts a drag immediately after native slop;
  a completed or cancelled drag suppresses that menu activation. Row context
  menus use the same reorder commands. Shared Rust supplies Rename and Delete
  for custom workspaces in the row context menu, with inline name editing and
  a swipe Delete action. Pins and grips sit at the right edge.
- Once dragging starts, retain the original contact and grab offset across
  reparenting, scrolling, and view updates. Preserve validated drop indicators,
  cancellation rollback, and one undo/redo transaction per completed reorder.

## Shared behavior and scope

Platform shells forward native pointer input and optional platform timing and
slop settings; shared Rust (`contact-gestures` and `ctk`) recognizes holds,
movement slop and capture, and remains responsible for allowed moves,
docking/tab decisions, drop queries, workspace publication, cancellation, and
history. Do not add host-specific drop rules or full model refreshes to
implement the pickup delay. The optimized `workspace_update()` contract remains
the workspace motion path.

Collapsed-column dividers create a new group using a shared drop area with total
height one third of a tile (12 logical pixels for a 36px tile), centered on the
visible divider. The thin blue preview stays on that divider; adjacent tile bodies
still join an existing group. Clip targets to the scrolling content and exclude
the fixed member grips. The first tile starts at the column top. The workspace
gap immediately above the column prepends a group, with a blue preview on the
column's top edge, while its first group remains unscrolled. This target takes
priority over title-bar stacking for panels and groups; whole columns retain
their stack targets. Only dividers between groups are painted.
Web regression: `--column-drops`.

Toolbar dividers use the same one-third-tile target along the toolbar's flow
axis, scaling with its tile size. Dropping a tool there makes it a separate group,
reusing the existing divider and adding another only when needed. Keep the blue
line centered on the divider, normal insertion outside the target, stable tool
IDs, and one undo/redo step. Moving a divider itself keeps ordinary insertion.
Adjacent toolbar dividers collapse to the first divider when inserting, removing,
or moving tools. Perform this cleanup after the complete move, in its undo step;
never remove a destination divider during temporary source removal. Existing
empty groups are also cleaned up when a workspace is opened.

This convention governs pickup for reordering and moving UI containers. It does
not add holds to drawing, selection/transform handles, canvas/navigation drags,
color wheels, curve/gradient handles, sliders, scrollbars, or resize handles.
Dock and floating edges also reach past their handles; see
[edge reach](panel-customization.md#edge-reach). Sideways edge reach never takes
a contact from a surface in the table above that drags without a hold. Beside an
edge that resizes vertically, a vertical swipe from the top 6 pixels of a tab or
from a row that tears off bubbles resizes instead, and a tab pressed there
selects on release rather than on press. Tool tiles that tear off bubbles keep
every swipe. A hold-to-drag tile yields to edge reach only before its hold arms.
It also does not make every button, picker result, or library row reorderable;
the control must already offer or deliberately gain that capability.

## Floating preview and release size

Every client keeps a dragged panel's visible width and height frozen.
Its grab point follows the contact past workspace edges, and the host clips the
preview at the application surface. A collapsed icon has no visible body to
preserve, so its preview uses the measured/default floating size. Toolbars keep
their compact grid layout.

On a floating release, Rust uses native content measurements at the final width.
A tab group sizes for all of its tabs, so its height does not depend on the
active tab and switching tabs never clips a page:

- Compact content (such as the Color square) and short lists fit their content.
- Long scrollable content uses a budget of 400 logical pixels or half the usable
  workspace height, whichever is smaller. Retain a sidebar's height when it fits
  between the useful minimum and that budget; expand a squashed sidebar.
- Near an edge, scrolling panels shrink down to fixed controls plus four rows
  (or all content when shorter). Continuous scrollers use four 36-pixel units.
  The budget never goes below that useful minimum, within the usable workspace.
  Then move the panel inward as needed. Compact content stays whole.
- Established floating panels retain their size unless edge fitting requires a
  smaller scrolling viewport. Header drags anchor the top; footer drags anchor
  the bottom. Docked releases use the destination's allocator.

The result is stored once in the drag's undo step. Later content changes do not
resize an established float. Hosts report natural content height, fixed control
height, and a native row height; they do not implement their own sizing policy.

## Contact matrix

`ctk` and `ctk-runtime` track three independent contact lanes: **Mouse**,
**Pen**, and **Touch**. Recognition, capture, pressed target, slop origin, and
long-press timers belong to their lane, so a resting touch in the Touch lane
can never capture, drop, or cancel a Pen or Mouse contact.

Cross-modality arbitration lives in one framework policy (`PalmPolicy` /
`ContactArbiter`) rather than in components or apps, so future automatic palm
rejection (for example by contact geometry or timing) plugs into that single
policy without changing app code. Pen proximity is tracked only by the
`ctk-runtime` input router, which sees every pen event; `ctk` components learn
only the contacts routed to them, never pen hover.

Default policy rules:

- **Independent lanes**: Pen, Touch, and Mouse keep separate capture, gesture,
  pressed-target, and slop state. Lifting a resting touch never releases a
  Pen or Mouse capture.
- **Pen over resting touch**: When Pen first hovers, resting Touch contacts
  inside the palm zone are cancelled; once Pen lands (on UI, a popup, or the
  canvas), any resting Touch contact on UI or canvas is cancelled and
  suppressed until it lifts; its later motion and lift cannot activate, hold,
  dismiss a popup, or hold a canvas operation open. Canvas navigation is
  undone when every contact that made it ended in a rollback cancel; contacts
  outside the zone cancelled by the pen landing keep their movement.
- **Pen and fingers on settings**: The two rules around this one spare a finger
  on a live adjustment, even before the finger moves. Outside the palm zone,
  and unless fingers are ignored on controls, it works beside a pen that draws
  or holds another setting, in either landing order. A pen that takes a setting
  still ends a finger resting on the same setting and a finger scrolling a list.
  A new finger on an enabled adjustment while the pen draws must pass touch
  slop to change the value. Several fingers can adjust different settings.
  A pen can draw on the canvas while a finger holds a slider in the settings
  bar's **…** drawer. The drawer stays open.
- **Document dials** finish on a real pen Down before drawing, including a
  Shift line. This applies to Proof and installed effects such as Paper Light.
  The dial change has its own Undo step. The finger must press again to
  resume. View controls keep their gestures.
- **Dropped values**: When the pen or the system interrupts a Touch or Pen drag
  on a slider, dial, readout, curve point or color, the value stays where it
  is, as if the contact had lifted. A contact that has not moved along the
  control still cancels, and so do drags that carry a tile, row or panel.
- **Palm during pen**: Touch contacts that arrive while Pen is down, or inside
  the palm zone while it hovers, are suppressed until they lift; they cannot
  capture UI, clear Pen hover, close tooltips, dismiss open popups or drawers,
  or start a canvas gesture or stroke.
- **Touch when no pen is active**: Single-finger UI taps/scrolls/drags and
  multi-finger canvas gestures (pan/pinch/rotate, two-finger Undo, three-finger
  Redo/Scrub) continue to work normally when no Pen is down or hovering, both
  before and after `pen_seen`. Once `pen_seen` is set under
  `FingerDrawing::Auto`, a single touch on canvas never draws.
- **Mouse independence**: Mouse never blocks on, and is never cancelled by,
  resting or arriving Touch contacts.
- **Stroke lifecycle gate**: A canvas stroke has one lifecycle: `Idle`,
  `ContactHeld` (contact physically down), and `Committing` (contact lifted,
  waiting for frame commit or Apple Pencil estimate settlement). Workspace
  switching is refused only during `ContactHeld`; during `Committing` it defers
  behind the commit and executes automatically once `Idle`.

| # | Contacts & arrival/departure order | Target(s) | App state | Hand rest | Motion / hold | Activates | Cancelled / suppressed | Capture owner | Canvas op active |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | Pen hover -> Down -> Up | Button/tab | Idle | None | Stays inside control + slop, < hold | Button/tab on Up | None (hover resumes on Up) | Pen until Up | No |
| 2 | Pen Down -> Move -> Up | Button/tab | Idle | None | Leaves control + slop (even if it returns) | Nothing | Tap and press feedback suppressed | Pen until Up | No |
| 3 | Pen Down -> hold -> Up | Button/tab (`holds_for_context`) | Idle | None | Stays inside control + slop, >= hold | Context menu; Up click suppressed | Press capture on hold | Pen hold until Up | No |
| 4 | Pen Down -> Move -> Up | Slider / immediate drag source | Idle | None | > slop | Slider drag / immediate drag | Tap suppressed | Pen until Up | No |
| 5 | Pen Down -> Move -> Up | Scroll area (child button) | Idle | None | Stays inside control + slop & < scroll-axis slop vs >= scroll-axis slop | Inside activates button; >= scroll-axis slop scrolls the list | Tap on scroll or exit | Pen until Up | No |
| 6 | Touch × 1 Down -> Up | Button/tab | Idle | None | Stays inside control + slop vs leaves / scrolls vs >= hold | Inside activates; scroll/exit cancels; >= hold opens menu/tooltip | Competing tap on drag/hold/exit | Touch until Up | No |
| 7 | Touch × 2 / × 3 on canvas (no pen) | Canvas | Idle | None | Pan/pinch/rotate, 2-tap, 3-tap, 3-scrub | Canvas navigation / Undo / Redo / Clear (even after `pen_seen`) | Provisional finger stroke if any | Touch chord on canvas | No |
| 8 | Touch × 1 on canvas (no pen) | Canvas | Idle | None | Drag / hold | Draws only if `finger_drawing()`; else no stroke (hold picker if no pen arrives) | None | Canvas touch | Only while drawing (`ContactHeld`) |
| 9 | Touch Down -> Pen Down -> Pen Up -> Touch Up | Touch: button/tab/tile/tooltip; Pen: button/tab | Idle | Before pen | Pen <= slop | Pen button/tab on Pen Up | Resting touch gesture/hold/tooltip cancelled on Pen Down | Pen (Pen lane); Touch suppressed | No |
| 10 | Touch Down -> Pen Down -> Pen Up -> Touch Up | Touch: slider or drag source; Pen: button/tab or the same slider | Idle | Before pen | Pen tap or drag | Pen target activates/drags | Resting touch capture cancelled on Pen Down; a moving slider keeps its value | Pen (Pen lane); Touch suppressed | No |
| 11 | Touch Down -> Pen Down -> Pen Up -> Touch Up | Touch: scroll area; Pen: button/tab | Idle | Before pen | Pen <= slop | Pen button/tab on Pen Up | Resting touch scroll/tap cancelled on Pen Down | Pen (Pen lane); Touch suppressed | No |
| 12 | Touch Down -> Pen Down -> Pen Up -> Touch Up | Touch: canvas or nothing; Pen: button/tab (`Paint`) | Idle | Before pen | Pen <= slop | Pen button/tab activates; workspace switches | Resting canvas touch withdrawn & suppressed on Pen Down | Pen (UI); Touch suppressed | No (withdrawn on Pen Down) |
| 13 | Touch Down on canvas -> Pen stroke -> Pen Up -> Pen tap `Paint` | Touch: canvas; Pen: canvas then `Paint` | Idle -> Stroke -> Committing | Before & across pen | Pen stroke, then <= slop tap | Stroke commits, then `Paint` activates and switches | Resting canvas touch stays suppressed until lift | Pen (canvas, then UI) | Held during stroke; Committing -> Idle after Up |
| 14 | Pen Down -> Touch Down/Move -> Pen Up | Pen: button/tab; Touch: any UI/canvas/nothing | Idle | During pen tap | Pen <= slop | Pen button/tab on Pen Up | Arriving touch suppressed (no capture, hover clear, or dismissal) | Pen keeps capture | No |
| 15 | Pen Down -> Touch Down/Move -> Pen Move -> Pen Up | Pen: slider or drag source; Touch: anything but another setting | Drag in progress | During pen drag | Pen > slop | Pen drag completes cleanly | Arriving touch suppressed | Pen keeps capture | No |
| 16 | Pen Hover -> Touch Down -> Pen Down -> Pen Up | Pen: popup item or button; Touch: outside popup, in the palm zone | Popup open | During pen hover | Pen <= slop | Popup item activates on Pen Up (drags scroll tall menus) | Touch in the palm zone suppressed while Pen hovers (popup stays open) | Pen owns hover then popup | No |
| 17 | Pen stroke on canvas -> Touch Down/Move -> Pen Up -> Touch Up | Pen: canvas; Touch: canvas or UI | Stroke in progress | During pen stroke | Pen stroke | Stroke completes and commits; enabled live adjustments work outside the palm zone | Other arriving touches and stationary taps suppressed | Pen owns canvas stroke | Yes (`ContactHeld`) -> `Committing` -> `Idle` |
| 18 | Touch Down -> Pen Down -> Touch Up -> Pen Up | Touch: UI or canvas; Pen: button/tab or slider | Idle | Lifted mid-tap | Pen <= slop (or drag) | Pen button/tab activates (or slider finishes) on Pen Up | Only Touch lane ends; Pen capture, pressed target, slop, and hit layout preserved | Pen retains capture across Touch Up | No |
| 19 | Touch × 2 Down -> Pen Down -> Touch Up × 2 -> Pen Up | Touch: canvas/UI; Pen: button/tab | Idle | Before pen, lifted mid-tap | Pen <= slop | Pen button/tab activates on Pen Up | Touch chord cancelled on Pen Down; lifts ignored | Pen retains capture | No |
| 20 | Touch Down -> Mouse Down -> Mouse Up -> Touch Up | Touch: UI or canvas; Mouse: button/tab | Idle | Touch resting | Mouse <= slop | Mouse button/tab activates on Mouse Up | Touch does not block or cancel Mouse; canvas touch withdrawn if Mouse acts | Mouse (Mouse lane) | No |
| 21 | Mouse Down -> Touch Down/Move/Up -> Mouse Up | Mouse: button/tab or slider; Touch: UI/canvas | Idle or drag | Touch during mouse | Mouse click or drag | Mouse click/drag completes on Mouse Up | Touch does not cancel Mouse capture, hover, or open menu | Mouse keeps capture | No |
| 22 | Active canvas stroke held -> Workspace switch dispatched | Canvas (contact held) | Stroke in progress | None or palm | Contact still down | Refused (`Finish the canvas interaction first`) | Switch refused; stroke undisturbed | Active canvas contact | Yes (`ContactHeld`) |
| 23 | Stroke lifted (settling/committing) -> Pen/Mouse/Touch taps `Paint` | Header `Paint` tab | Stroke committing | None or palm | <= slop tap | Tap registers; switch defers behind commit and runs on `Idle` | None (commit finishes, then switch proceeds) | Tapping lane, then none | `Committing` -> `Idle` (never refuses) |
| 24 | Pen/Mouse/Touch (no pen active) Down outside open popup | Outside popup (not trigger) | Popup open | None | Any | Popup dismissed; press consumed (`PopupDismissal`) | Press does not leak to canvas or underlying button | `PopupDismissal` until Up | No |
| 25 | Active scroll glide/fling -> Pen tap on unrelated header button vs on scrolling list | Header button vs scroll area | Glide in progress | None or palm | <= slop tap | Header button activates; tap on scrolling list stops glide without activating row | Scroll glide stops on list contact | Pen lane | No |
| 26 | Touch resting on backdrop or control -> Pen taps modal dialog button | Modal dialog | Modal dialog open | Before/during/mid-tap | Pen <= slop | Modal dialog button activates on Pen Up | Resting touch suppressed; backdrop blocks canvas/chrome behind modal | Pen (modal dialog) | No |
| 27 | Pen stroke on canvas -> Pen Up with no hover reported -> Touch Down -> Up | Pen: canvas; Touch: button/tab or canvas | Committing or Idle | None | Touch <= slop | Touch button/tab activates; a canvas touch follows finger drawing | None | Touch until Up | No |
| 28 | Pen hover -> Pen leaves range -> Touch Down -> Up | Touch: button/tab, canvas or outside popup | Idle or popup open | After pen leaves | Touch <= slop | Touch target activates; outside an open popup, the popup is dismissed | None (touches during the hover were suppressed) | Touch until Up | No |

## Required validation when implementing

Check each changed source with mouse, touch, and pen; mouse/touch success is not
evidence of pen behavior. Cover docked/floating toolbars, wrapped and vertical
tiles, collapsed columns, nested drawers, title/tab bars, and list-row bodies
versus their handles where those presentations exist.

Verify short click, motion before the hold, hold then drag with the same contact,
hold then release, ordinary list scrolling, secondary context menus, source
removal/reparenting, cancellation/capture loss/blur, and one-step undo/redo. The
negative tests matter: a tile must not reorder early, a pen row must not steal
scrolling early, mouse holds must not open menus, and a handle/tab must not wait
for the hold timeout. Measure
steady motion separately from the intentional pickup delay and preserve retained
controls and display-paced rendering.

## Known gaps

- Physical pen and Apple Pencil acceptance is outstanding on most hosts;
  automated suites inject pen events, which do not qualify physical digitizers.
- iPadOS: held collapsed-column icons and the expanded toolbar cases
  (disabled commands, dividers, drawers) lack UIKit coverage.
- macOS: Manage Workspaces rows keep custom vertical row menus, because the
  native menu presenter does not preserve the held contact for dragging.
- Android: check that the layer-row trailing grip's 20 dp hit region matches
  its visible handle.
