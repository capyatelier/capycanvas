# Workspace title bar

[Workspace and UI](README.md) · [Default workspaces](default-workspaces.md) · [Drag convention](drag-and-reorder.md)

The title bar is a workspace-owned arrangement of individual controls, not a
dock for toolbar containers. Its left, center and right regions hold tools,
menus and informational items; each workspace also sets the bar size and
whether the canvas readout shows. Sketch's arrangement is in
[default workspaces](default-workspaces.md#arrangements). The canvas extends
behind the transparent bar.

GTK windows with a short side below 480 logical pixels show the phone bars
instead. The title bar's arrangement returns when the window grows; title bar
editing is unavailable while the phone bars show. Capy's menu lists the current
drawing, the workspace switcher and the app menus beside an icon strip; see the
[phone layout](../development/phone-layout.md#capys-menu-and-the-main-menu). The
menu stays inside the Capy bar's span. Its native menu rows keep the same
padding, indicators and text as Main Menu. Submenus slide within the same bounds
with a back row; the switcher's ⋮ opens Window → Workspaces there.
Check marks occupy the leading gutter without moving row text. Sections and
columns use the native separator line and spacing.

Phone tools share one chip with internal divider lines. Size and Strength share
another, beside Capy's separate chip. Native window buttons keep their normal
circular style outside those chips, centered in square slots on the bar with
symmetric edge and neighbor padding. Empty space on either bar moves the window
without a hold. On larger layouts, Main Menu includes
the drawing row or switcher when the title bar
does not contain that item.

## Customize inline

Choose **Window → Customize Title Bar…** or use an item's
secondary-click/long-press menu. The editor is a full-width horizontal strip
below the bar, with no repeated heading or size label. Components sit on the
left; size, Show footer and Cancel/Done stay together at the trailing edge.
The strip uses one row when it fits and wraps at narrower widths, keeping
every component and confirmation control reachable. There is no separate
designer or opening shortcut.

- The palette offers **Add Tools…**, Capy, Main Menu, Menu Labels, Settings,
  Workspaces, Document Title, Clock, Battery and Space.
  Already-present singleton components are omitted. Removing one returns it
  to the palette; tools disappear and can be added again using Add Tools.
- Drag a component from anywhere on its chip into the bar; there is no
  click/tap-to-add action or persistent insertion cursor. The live drag preview
  determines its position. There are no Left/Center/Right insertion buttons.
  An empty center reserves up to one third of the usable width (capped at
  320 logical pixels) while editing, with visible gaps separating the regions.
  It is centered when the sides leave room and never covers side items or
  native window controls.
- **Add Tools…** is a palette component, not a separate top-row action.
  Dropping it in the bar opens the same searchable, multi-select
  picker used by toolbars. No Tools placeholder is saved. Filtering preserves
  selection; confirming inserts tools in selection order. Picker Cancel/Escape
  returns to the editor without adding anything.
- Whole items and bank chips drag immediately after native movement slop, with
  mouse, touch and pen. Grips are visual hints, not separate buttons or hit
  targets; this is the editor exception in the [drag convention](drag-and-reorder.md).
- While held in the bar, the item tracks horizontally and its neighbors slide
  to make room. Reorder thresholds use the same frozen-geometry algorithm as
  tab groups, so animated neighbors do not cause oscillation. Moving more than
  half a tile beyond the bar detaches the item. It then follows the pointer in
  both axes with the original grab offset; a red outline indicates removal.
  Returning inside reattaches it. Releasing detached outside removes an
  existing item, but discards a new component. Escape, focus loss, source
  replacement or window resizing cancels the active drag.
- Click/tap a bar item to select it. **Left/Right** moves it one position,
  crossing into the adjacent section at a boundary. **Delete/Backspace**
  removes it. Native Tab, button activation and Menu/Shift+F10 continue to work;
  there are no other custom editor shortcuts, arrangement buttons or Help.
  The overflow menu also lets you select a hidden item for keyboard editing.
- **Small / Medium / Large** resizes the bar and its icons together. Items
  have 6/8/10px gaps between separate items; **Space** adds exactly one tile, never flexible
  space. Native window controls remain toolkit-owned and outside customization.
- **Show footer** toggles the bottom-right canvas readout (zoom and rotation),
  which opens the zoom menu and field.
  Its position is not customizable. Menu labels are added or removed as a
  component, with no separate Show Menu Bar toggle.
- **Done** commits the preview; **Cancel** restores the arrangement and canvas
  visibility from when editing began. Closing without Done does not save the
  preview. There is no Reset Bar or editor undo/redo stack. A completed edit
  is one ordinary workspace-history change, separate from drawing history.
  Drag motion itself never mutates the session or saves intermediate layouts.

Adjacent icon controls (tools, Main Menu, Settings, Full Screen and a region's
More button) join one flush bar that is exactly one tile tall, so a Small bar
matches a Small toolbar tile (36px). Tiles inside a bar are square, fill the
bar's height with toolbar-style feedback and use the toolbar tile gap:
`HeaderSize::gap()` is 2px at Small and Medium and 4px at Large, like
`TileStyle::gap()`. Capy paints its own tile. Multiple drawing tabs
form one full-height strip with the same gap; each tab's 24px close button
keeps equal end and vertical insets so it stays concentric with the tab. Every
title-bar surface (bars, menu labels, the tab strip, the document title, clock,
battery, compact menus, the native close button and the Zen Capy) is a glass
chip filled with the canvas surround color, so it vanishes over the surround and
lets artwork show through at the [panel transparency](panel-transparency.md)
level; at Off it is opaque. Hover and press add overlays to that surface. The
selected workspace and tool use the header selection tint, and the selected
drawing tab the panel color; see [theme colors](theme-colors.md). Capy, menu labels, the switcher, the document title or
tabs, clock, battery and Space stay separate with 6/8/10px gaps at Small/Medium/Large, and customization
shows every item separately. Drawer origins
fill their whole tile with square bottom corners until their drawer has closed.
An open action drawer (for example Color or Layers) gives its tile neutral grey
feedback, not selection blue. Selected drawing tools retain their blue fill;
native keyboard-focus indication remains independent of both states. The same
distinction applies to toolbar tiles, including those inside another drawer.
Menu labels use the workspace selector's track: one continuous 36px bar with
a 5px inset and 26px capsule items, 2px apart. Text keeps its size, so these
tracks and the clock stay 36px tall and centered in Medium and Large bars.
Text items use 8px side padding, so the full menu still fits beside the title
in a 1200px-wide window.
Outer title-bar padding and the gap between separate items scale with the tile:
6px at Small (36px tiles), 8px at Medium (48px) and 10px at Large (60px).
The bar is 48/64/80px tall, including equal top and bottom padding. GTK's native
window-control targets grow equally in both axes and use shared edge geometry
for their measured bounds and recovery menu; the layout adds the inter-item gap
once. Windows and Apple retain their system controls and measure their boundaries.
Hosts use the published `item_gap` for native boundaries and recovery
controls. Joined tile gaps retain their even 2/2/4px sizing; menu labels and
workspace choices keep their own compact track spacing. The inline editor's
form spacing and the workspace's panel gaps remain independent of title-bar size.

Click a menu label to open its menu. While a labeled menu is open, pressing
another label opens that menu in the same press, mouse or pen hover over another
label switches to it, and Left and Right step through the labels. Pressing the
open label closes its menu unless hover or the keyboard just switched to it.
Hover alone leaves closed menus closed. Escape and other outside presses dismiss
the menu; touch opens labels by tapping.
Tall menus scroll below the labels so the neighboring headings stay reachable.
Hosts keep menu focus and popup placement native and use the shared Rust hover
decision for custom menu rows. macOS uses its system menu bar.

Items keep their full width while they fit. The middle region is centered when
the sides leave room and otherwise slides toward the emptier side. When the bar
is still too narrow, items shrink one at a time: the drawing title shortens, then
the workspace switcher becomes its menu, then Menu Labels becomes one menu
button. Only when everything has shrunk does a region move whole items into its
More menu, last first. Each region then gets an equal share of the bar, and space
one region does not need goes to the others. Tools
still open their normal drawers, anchored to the visible overflow control;
grouped tools keep their decorative markers and secondary-click menus. GTK
reserves scrollbar width in scrolling overflow lists and dismisses the overflow
popup before opening a tool menu. Overflow lists own input above docked panels
and their resize handles. Resizing does not change the stored arrangement.
Workspace choices compact to a menu when needed. Clock and battery items occupy space only in fullscreen,
even when included in the saved bar. Both have editable placeholders in the
builder while windowed; battery also has a placeholder on devices without one.
Fullscreen is a Web-only title-bar component. GTK keeps F11 and View → Full screen,
but excludes the tile from its bar, overflow menus and palette, including when
loading a saved arrangement containing it. Other default controls stay aligned
across hosts without replacing each workspace's distinct tools/panels.
Windows suppresses DWM window transitions while using the fullscreen presenter
and restores normal window animations after leaving fullscreen.

Removing all navigation items exposes a recovery menu; native close is always
outside customization. While editing, item bodies move the item and empty space
clears the keyboard selection without setting an insertion point.

Outside editing on GTK, Windows and macOS, shared `TitleBarRole` decides what a
primary drag on the bar does:

| Role | Items | Drag | Double- and middle-click |
| --- | --- | --- | --- |
| Title bar | Gaps, clock, battery, space, single-drawing title | Native caption move | Desktop title-bar action |
| Control | Capy, menus, workspace switcher, settings, non-tearable tools, overflow, drawing picker | Window move after native slop; the click is cancelled | The control's own |
| Tabs | Drawing tabs | Sideways start slides the tab; a steeper-than-diagonal start moves the window | The tab's own |
| Tear | Tools that take a bubble | Tear, as above | The tool's own |

Native window buttons keep their actions. Controls keep their clicks, holds and
context menus. GTK starts the move with `gdk::Toplevel::begin_move`, Windows moves
the restored `AppWindow` with a captured mouse contact, and macOS calls
`NSWindow.performDrag(with:)`. On Windows, touch and pen move the window only from
title-bar areas.
An outside contact on the bar or a toolbar dismisses a tool drawer without
consuming the target's normal click or drag. Another eligible tool can switch
the drawer in one click; clicking its current opener toggles it closed. Contacts
inside the drawer or its connector stay inside. Canvas dismissal consumes that
first contact so it cannot leave a mark.

## Ownership

The builder's model, validation, overflow policy, tool activation, drawer
origins, bar membership and history are shared Rust. Web implements the same bar
and inline editor in `header.js` with the shared `HeaderDrag`; its `#header`
uses `touch-action: manipulation` and tracks the pressed contact itself. Hosts own native widgets,
measurements and device timing, and paint the same bars,
surfaces and selection roles. Hosts send measured full widths; compact widths,
the editing grip and which items show their compact form come from the shared
geometry. macOS has no Main Menu or menu labels because the
system menu bar owns them. Zen hides the title bar like other chrome; see
[shared UI](shared-ui.md#window-chrome-and-zen-mode).
The Capy button keeps its header position and dimensions through Zen, including
customized regions and native-control clearance. A shared fallback rectangle
keeps it available when removed or overflowed. Hosts retain one interactive
control across both presentations; editable slots show a thumbnail and grip.

Windows styles the retained Capy when its model or accepted size changes.
Placement keeps visibility and command admission current without loading the
same glyph or replacing its feedback during each resize. Caption exclusions use
the last placed outer rectangles, including outgoing controls until their fade
collapses them. They retain the native visibility and positive-width gates;
editing still has no caption regions. The placement canvas has no offset or
normal-mode reposition transition, so these rectangles share the caption root's
coordinates.

## Checks

Trace each control's state writers, toolkit feedback transitions, contact ownership
and asynchronous query inputs before testing. The window-free Zen matrix covers
visibility pins, blocked input, focus loss and leave; native query tests cover
queued model changes. Check all paint behind the glyph: sibling surfaces, native
hover/press/focus identity, glass registration and publication. Sample the visible
control from chrome visibility; Zen can also keep the normal header temporarily
visible. Verify the same widget, parent, style, hover, focus and glass identity
through mouse-up, native activation and deferred retirement. Bounds and glyph
opacity alone do not establish paint continuity.

Run native input in a private compositor, never on the user's desktop:

```bash
bash tools/performance/workspace-motion.sh gtk --native-test=native_header_menu_hover_input
bash tools/performance/workspace-motion.sh gtk --native-test=native_header_picker_journey
bash tools/performance/workspace-motion.sh gtk --native-test=native_header_drag_only_bank_input
bash tools/performance/workspace-motion.sh gtk --native-test=native_header_catalog_preview_input
bash tools/performance/workspace-motion.sh gtk --native-test=native_header_managed_input --native-storage
bash tools/performance/workspace-motion.sh gtk --native-test=native_header_spacing_visual --native-storage
LAYER_MOTION_VIEWPORT=640x600 bash tools/performance/workspace-motion.sh gtk --native-test=native_header_overflow_input
LAYER_MOTION_VIEWPORT=640x600 bash tools/performance/workspace-motion.sh gtk --native-test=native_header_overflow_opens_while_a_photo_import_prepares
bash tools/performance/workspace-motion.sh web --tool-picker
```

Web runs `tools/performance/workspace-motion.sh web` with `--title-bar`,
`--title-bar-state`, `--title-bar-feedback`, `--title-bar-overflow`,
`--menu-labels`, `--compact-workspaces` and `--header-controls`.
The Zen geometry checks are GTK's `native_zen_behaviors`, Web's `--zen`,
Android's `AndroidTitleBarTest#zenCapyKeepsNativeButtonAndGlyphBoundsAcrossWorkspaces`
and Windows' `tools/windows-vm/windows-vm.py fixtures header:zen`. They compare
the button and icon rectangles through entry and exit in each starting workspace
and header size, in both themes. Customized regions, absent or overflowed Capy,
native-control clearance and right-to-left GTK/Web layouts have separate cases.
Windows' `tools/windows-vm/windows-vm.py fixtures window` drags the window with the
mouse from Settings and an inactive drawing tab, samples its position every
millisecond, and fails on any backward swing or overshoot. Touch and pen drags on
Settings must leave the window in place.

Other cases in `apps/layer-linux/src/workspace_header_tests.rs` cover editor
controls, keyboard editing, the 640×480 minimum window, spacing in both themes,
hold menus, caption cancellation, drawer dismissal, slide-to-remove (run at 1×
and 2×), overflow drags, the empty center target and window actions. Inspect
their screenshots as well as their assertions.

Shared header and menu projections use the session’s launch language. Hosts use
the retained header-item label and toolbar tile choice for presented captions;
component and zone identities stay independent of their translated labels.
Custom toolbar names remain literal.
