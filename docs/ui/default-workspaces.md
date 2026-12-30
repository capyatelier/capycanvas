# Default workspaces

[Workspace and UI](README.md) · [Title bar](window-bar.md) · [Stacked columns](stacked-columns.md)

The included workspaces are **Sketch**, **Paint** and **Photo**. Their stable
IDs keep the older names: `builtin:workspace:painter` (Sketch),
`builtin:workspace:illustrator` (Paint) and `builtin:workspace:photographer`
(Photo). Workspaces are the only saved product item: there is no Save Layout or
Load Layout, and workspace changes save automatically.

New users start in Sketch on Android, iPadOS and mobile browsers, and Paint on
desktop. Restarts restore the selected workspace, including its saved layout and
Zen presentation. Hosts keep workspace controls hidden until the shared workspace
controller adopts that arrangement; GPU preparation does not select a workspace
or delay its restoration.
Drawing recovery carries that workspace's readiness and current editing state
into the restored editor before its controls appear.

Each workspace also saves its own phone grid (`phone_grid`: ordered tiles and
whether the tool settings bar shows; rows are derived from the tile count).
Sketch starts with 6 tiles in one row (Capy, Gallery, ☰, Brush, Eraser, Color)
and no tool settings bar; Paint starts with 10 tiles in two rows (Capy,
Gallery, ☰, Select, Transform; Brush, Blend, Eraser, Layers, Color) with the
tool settings bar; Photo starts with Paint's tiles plus Filters and Fill, 12
tiles in two rows (Capy, Gallery, ☰, Filters, Select, Transform; Brush, Blend,
Eraser, Fill, Layers, Color) with the tool settings bar; see
[phone defaults](../development/phone-layout.md#grid-defaults-and-customization).
New Workspace copies its source's `phone_grid`. When `phone_grid` is absent
(`None`), built-in workspaces resolve to their preset and custom workspaces
resolve to Sketch at runtime without writing; the first grid edit saves
`phone_grid`. The older `phone` field stays on disk untouched as dormant raw
data and is neither read nor converted. The tablet arrangement stays
independent.

## Design criteria

- **Familiar layouts.** Arrangements follow what artists know from established
  applications. [Procreate](https://help.procreate.com/procreate/handbook/interface-gestures/interface)
  and [Clip Studio Paint's Simple Mode](https://help.clip-studio.com/en-us/manual_en/090_tablet/Tablet_interface.htm)
  keep drawing tools, color, layers, size, opacity and undo close at hand, which
  Sketch follows. [Affinity Photo](https://affinity.help/photo2/English.lproj/pages/Workspace/interface.html)
  separates editing tools from settings panels, and
  [Photoshop](https://helpx.adobe.com/photoshop/desktop/get-started/learn-the-basics/collapse-expand-icons.html)
  keeps frequent panels expanded and secondary ones as icons, which Photo follows.
- **No inert controls.** Every button and menu item performs a real operation.
  Do not add placeholders for missing features (text, comic frames, line
  correction). A delivered command that is unavailable in the
  current state is disabled and publishes its reason.
- **Menus.** The application menus are **File, Edit, Image, Layer, Select, Filter,
  View, Window**, in that order, and fit beside the title in a
  1200px-wide window. File owns documents, windows, open, save and export; Edit
  owns document undo and editing; Layer projects the layer context menu's
  actions; Select owns selection commands; Filter has one submenu per filter
  category, including runtime-loaded filters; View owns canvas, navigation and
  Zen display; Window owns workspace, panel and toolbar management. Settings
  contains keyboard shortcuts and About, including website and source links.
  Rust owns all menu copy, sections, availability and shortcut hints.
- **Tool keys** follow [Clip Studio Paint's families](https://help.clip-studio.com/en-us/manual_en/780_shortcuts/Tool_Shortcuts.htm):
  P Pen/Pencil, B Brush/Airbrush, E Eraser, J Blend/Liquify, S
  Clone Stamp/Healing Brush/Spot Healing Brush, M selection, W Auto select, F Fill/Lasso fill/Enclose and Fill, G Gradient, O Move, U Figure, T Text, Shift+U Ruler,
  H Hand and I Eyedropper. Repeating a family key cycles its tools in toolbar
  order. Space pans temporarily, Tab toggles Zen, and Primary+0 fits the canvas.
- **Tool Set and Tool** show only the active tool's groups and settings. Group
  buttons appear when there are multiple categories, with exactly one selected.
  The list below shows the group's subtools with stroke previews, and each tool remembers its
  last subtool. Both panels fit three standard tiles at their minimum width;
  Layers keeps a six-tile minimum.
- **Dividers** are real toolbar items with stable identities, compact geometry,
  drag support and context menus, not disabled commands or blank tiles. A
  divider that would start or end a wrapped row is hidden.
- **Approval.** A new design is implemented and validated in the ctk app on Linux and approved by
  the user before Apple ports it.

Sketch places Fill between Eraser and Layers in the title bar. The group restores
its last tool and opens Fill tools and Tool settings on a second tap. F cycles
Fill, Lasso fill and Enclose and Fill.

## Arrangements

[`layout_presets.rs`](../../crates/layer-ui/src/layout_presets.rs) defines every
arrangement, shared by all hosts. Workspace records contain the arrangement,
layout history and Zen presentation. Editing state is shared across Sketch, Paint,
Photo and custom workspaces: active tools and remembered variants, per-preset
brush settings, artwork and mask paints, picker choices, palettes and recent
colors, selection options, fill/auto-select options, gradients and figures.
Switching layouts keeps that state and the document, camera and undo history.
`EditingState` is saved separately in the same transactional store.

Content columns and drawers default to 280 logical pixels (seven tiles) at window
widths of at least 1600 logical pixels, and 242 (six tiles) below that; manual sizes stay as set.
Palettes, Tool Settings, Histogram and Waveform have a 242-pixel minimum. Heights
fit content measured at the allocated width, including inactive tabs.

| Workspace | Arrangement |
| --- | --- |
| Sketch | Title bar with Capy, Main Menu, Filters, Select and Scale/rotate on the left, the workspace switcher in the center, and Brush, Sculpt, Eraser, Layers and Color on the right (Web adds Full Screen). A compact toolbar centered on the left edge holds the brush size and Strength sliders, the color picker, Undo and Redo. No docked panels; Medium tiles; no zoom readout. With no drawing name on screen, Main Menu carries the [unsaved mark](document-tabs.md#unsaved-mark). |
| Paint | Tools toolbar on the left edge and Commands toolbar on top; Every platform but macOS starts the Commands toolbar with One-finger drag and a divider. An expanded left column holds Tool Set/Diagnostics, Tool/Brush size and Color/Palettes. The right column is a collapsed stack of Navigator/Proof, Properties and Layers/Filters, opened on load. |
| Photo | Commands toolbar outermost at the top, with Tool Options appended and without Clear, Fill Selection and Flip. Tools toolbar with Small tiles and grouped selection and retouching tools. A permanently expanded far-right column of Histogram/Waveform, Properties and Layers/Filters, and a collapsed strip beside it with Tool Set/Diagnostics, Tool/Brush size and Navigator/Proof, closed on load. |

Paint's left tool grid has two Small columns on every host. It keeps the height
needed for its tool rows; a separate Brush controls toolbar beneath it gives Size
and Strength the remaining height, side by side, with Show value and Expand to
fit enabled. Restoring a built-in workspace uses the current host's arrangement;
saved custom layouts retain their authored arrangement.

Paint keeps 19 tool positions in CSP order: Pen, Pencil, Brush, Eraser,
Airbrush, Blend, Liquify, Retouch; Selection, Auto select, Fill, Gradient;
Operation, Figure, Text, Ruler, Hand, Zoom and Eyedropper. The color
selector follows the tools. Selection contains Lasso, Rectangle, Ellipse, Polygon and Paint
Selection; Auto select includes Select by Color and Tonal range. Fill offers
Fill, Lasso Fill and Enclose and Fill as siblings. Blend exposes Blend,
Paint mixing and Effects; Retouch offers Clone Stamp, Healing Brush and
Spot Healing Brush directly. Operation contains Move, Scale/rotate,
Edit points and Crop, and shows Object on a vector layer. Figure, Ruler and Gradient expose their variations in the
same positions. Pen and Pencil remain separate. Pen includes Marker in its
preset list; Pencil exposes Pencil and Pastel; Brush exposes Paint,
Watercolor, Oil and Texture, with Dual Texture in Paint. Airbrush lists Airbrush and
Spray directly. Marker, Spray and Dual Texture retain their own preset icons in
tool rows, remembered toolbar buttons and canvas cursors. The other brush categories expose their presets. Hand groups
Rotate View; Zoom is a separate button beside it.
Every group has a softly rounded bottom-right
triangle and remembers the selected subgroup's icon, including when inactive.
Selection menus, drawers and the docked Tool Set use the same separate manual
and automatic memberships. Its Commands
toolbar holds New, Open, Save; Undo, Redo; Clear, Fill selection, Scale/rotate;
and Flip horizontal.

Photo has 17 tool positions on these hosts: Operation, Crop; Marquee, Lasso,
Auto select, Paint Selection; Drawing, Eraser, Clone, Healing, Blend, Liquify,
Gradient/Fill, Text; Hand, Zoom and Eyedropper, followed by the color selector. Marquee holds
Rectangle and Ellipse, Lasso holds Lasso and Polygon, and Drawing holds Brush,
Pen, Pencil and Airbrush. Healing starts with Spot Heal and includes
Heal. Gradient/Fill includes all existing gradient variations, Fill, Lasso fill
and Enclose and Fill. Auto select includes Tonal range. Figure and Ruler remain available in
Add Tools, and Quick Mask stays in Select.

These arrangements use shared tool groups described in
[toolbar customization](panel-customization.md#tool-variations).

In Paint, the Color and Navigator groups take their content height: Color
follows its SDR or HDR wheel and footer, and Navigator follows the document
shape, from a 4:1 strip up to a square. Tool Set and Tool share the rest of the
left column evenly, and Properties and Layers/Filters keep their 30:45 split.
Photo uses the same starting proportions as Paint's right column:
25% Histogram/Waveform, 30% Properties and 45% Layers/Filters. Controls and
visible layer rows retain their minimum space in short windows. Switching
between Layers and Filters keeps Properties visible and leaves the group heights
unchanged.

Sketch's Brush button opens the **Brushes** drawer anchored to its title-bar
opener, hosting the shared Brushes and Brush Settings pages scaled to the
opener tile (`DrawerScale`: `k = tile height / 36`, widening from 560 px by
scaled icon and padding deltas, clamped to the window, full usable height). The
Brushes page lists every drawing set (Pen, Pencil, Pastel, Paint, Watercolor,
Oil, Airbrush, Texture and custom sets) on the left and the chosen set's brushes with
full-width stroke previews above their names on the right; tapping the chosen
brush again opens its Settings page inside the same drawer, starting on
**Main** (Size, Strength and eye-marked controls). **Sculpt** opens the same
drawer scoped to the Sculpt sets (Blend, Paint mixing, Effects, Liquify and
Retouch, where Retouch holds Clone Stamp, Healing Brush and Spot Healing
Brush). Sets with mixed brushes appear under both drawers, and choosing any
brush activates its own tool. On the Brushes page, touching the canvas
dismisses the drawer without painting; on the Settings page, painting on the
canvas keeps the drawer open, and the floating Brushes window remains available
from the **Brushes…** command. Brush restores the
most recently selected drawing tool, and Sculpt restores the most recently
selected sculpt tool; clicking either button while selected opens or closes its
drawer, and Eraser opens Tool settings directly on paint layers (vector layers
also show its erase modes). Brush and Sculpt each remember their own selection
across workspace switches and restarts. Brush, Sculpt and Select use the same
corner triangle and subgroup icons as Paint and Photo, with the same
[tool selection and menu interactions](panel-customization.md#tool-variations).
On phones, Brushes, Eraser, Blend, Fill and Filters open in a floating sheet
with two columns (sets on the left at 36% width clamped to 104–144 px, brushes
or choices with stroke previews on the right), and tapping the selected brush
again or its › opens the taller Brush Settings sheet, which stays open while
painting on the canvas; Select stays single-column.
**Select** remembers the last selection tool and opens a two-panel drawer of the
selection tools, which on a vector layer starts with Object and Edit
points; see [selection tools](selection-tools.md) and
[vector layers](vector-layers.md#moving-paths).
**Filters** opens the Filters picker in every workspace. Choosing a filter
tries it on the drawing with the bottom settings bar without adding a layer;
Apply (✓) commits it as one undoable step, and Cancel (✕) or Escape discards
the try.

Crop uses the existing [crop bar](canvas-action-bar.md#crop), while Clone and
Healing retain their [retouching controls](../internals/brushes.md#clone-stamp).
The retouching tools also remain available in Sketch's Sculpt drawer.

The Layers toolbar item opens a combined Layers/Properties drawer on every host,
from the title bar or any toolbar in any workspace. It uses the same shared
content-drawer composition as Brush Color's Color/Palettes pair. Both Layers
and Color/Palettes drawers scale with their presented opener tile
(`DrawerScale`: `k = presented tile height / 36`) when opened from a header or
toolbar tile: Layers keeps rows at `max(40, tile)` and widens from 280 px only
by its scaled indent, thumbnail, icon and padding deltas while keeping text size
and worst-case name width unchanged; Color targets a `240 × k` wheel (320 pt in
Sketch) shrinking to fit the window with scaled swatches, browser rows, padding
and corners. Docked panels, column drawers, tool bubbles and phone sheets keep
their base metrics.
The Layers drawer has a fixed footer below a divider. Paint layers
label it **Layer properties**, and groups use **Group properties**; filters and
other targets use their localized type.
An optional second line shows up to two useful filter values, using the same
labels and units as Properties. Layer names, blending, opacity, locks and reduced
color modes remain in Layers and are not repeated in the summary.
The footer opens Properties upward inside the same drawer. It covers the layer
controls, list and action bar while retaining their widgets and scroll position.
While Properties is open, the footer says **All layers** and hides the summary.
Tapping it or pressing Escape returns to Layers. The interior slide and container
resize use the same native animation progress, including reversals and disabled
animations. An outside canvas contact dismisses the drawer without painting.
Adding a filter from this drawer opens its settings in the same body.
The drawer reserves six layer rows and grows to fit additional listed rows,
up to 85% of the window height and the available space below its opener.
Collapsed group children do not count. Controls, the action bar and the
Properties footer stay outside the scrolling layer list. Adding, deleting,
undoing and expanding or collapsing groups resize the drawer immediately.
Selecting a different layer or drawing scrolls its editing row into view.
Properties uses the default six-row Layers height, growing when its contents
need more space, within the same window limits. Returning restores the current
Layers height and the first visible row's
offset after native layout and paint, confirming it on the next frame. New
selection or scroll input takes precedence;
window changes clamp the restored position to the list's current limits.
Window and text-size changes recompute both pages. Shared Rust sets the height
limits from native control and row measurements. Bottom and side toolbar
openers use the same content heights. Clients retain the scrolling
list and asynchronous thumbnails. The footer uses 26-pixel icon slots with
16-pixel glyphs and a six-pixel text gap; its icons align with the Layers action
bar. The bridge joins the drawer to its opener, and the footer's
top hover corners meet its divider squarely. Properties offers Add filter on raster
and object layers; filter layers already have their settings. Paint and Photo
retain their ordinary docked Properties panels.

## Workspace behavior

- Fresh installations open Sketch. Startup resumes the saved workspace when
  available. If another window owns it, reuse an available built-in (Paint,
  Sketch, then Photo), then an existing user workspace; only when every
  workspace is in use does the window create a copy named after its source.
  Deleting the active workspace also reuses an available built-in.
- Built-in workspaces save layout edits normally but cannot be renamed
  or deleted. `metadata.builtin` enforces this in SQLite and the browser store.
- Selecting a workspace restores its latest arrangement and Zen presentation, with
  the additions below; it never reapplies the shipped preset to a healthy
  workspace. If another window owns it, focus that window through the ownership
  path instead of taking it over.
- A workspace that cannot decode or validate is listed as unavailable and never
  replaced. Switching to it reports the error; startup falls back to the next
  available workspace.
- Seeding is idempotent. Upgrades keep existing workspaces and resume the active
  one. On a name collision the user's workspace keeps its name and the seeded
  one gets a numeric suffix.
- A saved arrangement gains what its starting layout gained since it was saved,
  and keeps everything else as the painter left it. `UPGRADES` in
  `layout_upgrades.rs` lists these additions in order and each layout saves how
  many it was offered, so a removed button stays removed. An addition that no
  longer fits is skipped. They apply in memory whenever a layout is read; the
  next layout change saves them.
- To change a shipped layout for existing painters too, append a step to
  `UPGRADES`; never edit, reorder or remove a released one. A step returns `Ok`
  without changes when the arrangement already has the addition, or when the
  painter hid or moved what it touches. `predates` tells an addition the painter
  removed from one that is new since an included workspace began; custom
  workspaces can't tell, so they skip those steps. `upgrade_tests.rs` in
  `layer-workspace` opens every released workspace through the steps and
  compares it with the current preset.
- Restore Starting Layout loads the latest shipped layout for built-ins and the
  saved starting arrangement, with the same additions, for custom workspaces and
  copies. Its dialog previews exactly what it applies. It keeps working tool
  settings and document edits and adds one undoable layout change.
- Reset All Brushes resets every brush preset's shared settings, including
  inactive presets, through `UiSession::reset_brushes`. It keeps colors, selected
  tool, arrangement and document edits, and adds no layout history.
- Ordinary opening and closing of a collapsed strip is transient and adds no
  layout history.
- Built-in names resolve from `builtin:workspace:*` identities in the launch
  language. Metadata and custom names remain literal, including names that match
  an English built-in name. Display search normalizes a copy of each label;
  stored name uniqueness keeps its existing rules.
- Layout revisions store bounded `LayoutChange` values with panel identities and
  captured custom titles. History descriptions resolve when presenting the view,
  so renaming or deleting a toolbar does not rewrite earlier names. Automatic
  changes resolve before storage, and locale presentation never advances history.
- A toolbar without a custom title stores `None`; an entered title stores `Some`
  even when it matches the default. Library capture preserves the displayed title
  as editable literal data.


## Workspace manager

The phone grid holds up to 21 tiles arranged automatically into rows, with no
dividers. ☰ can be moved but not removed; Capy and every other tile can be
moved or removed. Hold an editable tile for Remove Tool and Insert Tools…, or
hold and drag to reorder across rows; hold ☰ or an empty cell for Insert
Tools…. Each confirmed edit is one Undo Layout Change step.

Restore Starting Layout restores the phone grid (`phone_grid`) and
`keep_canvas_upright` (View → Keep canvas upright when device turns) while the
phone layout is active. On desktop it restores the desktop arrangement
(including `keep_canvas_upright`) and keeps `phone_grid`. Both scopes preserve
the other arrangement and support Undo and Redo. Sketch defaults
`keep_canvas_upright` off (the drawing stays fixed to the screen on device
turns); Paint and Photo default it on. In the phone layout the drawing always
stays fixed to the screen, whatever the workspace says, and the command is left
out of the menus and search.

| Term | Meaning |
| --- | --- |
| Workspace | A named layout and its latest tool settings, saved automatically |
| Layout History | Earlier arrangements of the current workspace; excludes tool settings and document edits |
| Starting layout | The arrangement the workspace began with |

The ctk manager is the reference for layout and controls across clients.
Apple's native dialog shells, menus and input retain platform conventions.
The ctk manager wraps its toolbar-library tabs and fits each detail page within
the available width, including phone windows down to 280 logical pixels. Short
pages scroll below the navigation header so Close and Back stay available.

The Window menu starts with Customize Title Bar…, then Undo Layout Change and
Redo Layout Change, then the **Workspaces** and **Quick Access Toolbars**
submenus, **Quick Menus…**, **Brushes…**, and the panel rows. Workspaces lists the current workspace and up to
five others, then New Workspace… and Manage Workspaces…; Layout History… and
Restore Starting Layout…; and Reset All Brushes…. Captions come from
[`workspace_manager_ui.rs`](../../crates/layer-ui/src/workspace_manager_ui.rs).

- **Manage Workspaces** is a compact selectable list with Cancel / Switch to
  Workspace below. **+** and trash sit below the list, like Layers, with
  tooltips and accessible names. These use 34px dialog targets aligned with the
  list; Cancel and Switch use the app's right-aligned dialog footer. The dialog
  fits up to seven measured rows and scrolls longer lists without a search bar.
  Apple retains each row's last measured height by workspace ID while lazy rows
  are offscreen, using 56px until a row is measured. Its list
  and controls use the shared squircle rendering, with one outer list clip.
  Double-click a custom workspace's name or press
  F2 to rename it inline; Enter commits and Escape cancels. Touch and pen can
  swipe left to reveal Delete. There is no introductory description. Each row's
  grip opens Move Up / Move Down when clicked, tapped or activated with the
  keyboard, and drags immediately after movement slop. Custom rows also have a
  context menu for Rename and Delete. A separate pin
  shows or hides the workspace in the top bar.
  The current workspace starts selected with Switch disabled; a workspace owned
  by another window offers Switch to Window.
  Escape closes the normal list view;
  an open menu or inline name editor handles Escape first.
  Inline names use the app's compact input fill, padding and control corners.
  The name slot reserves the editor's height before editing, keeping
  the text and subtitle in place at normal and enlarged text sizes.
  A 6px gap separates the list from the + and trash hover targets, matching the
  tool tile-to-divider spacing.
  Android keeps the edited row and both action rows above the onscreen keyboard;
  the list scrolls within the remaining space.
- Selecting a row or pressing Enter in the manager or Layout History previews
  the arrangement in the editor behind the dialog. Double-clicking also previews,
  except on custom workspace names, where it starts renaming. The
  confirming button commits; the preview stays presented until the adopted
  workspace replaces it, and a failed load restores the original. Cancel,
  Escape, back navigation and native dismissal restore the original
  arrangement. Dialogs are opaque, over a light enough backdrop to see the
  preview. Previewing the arrangement already shown changes nothing.
- **Layout History — name** lists versions with the affected panels, action and
  date. The current version starts selected with Restore disabled.
- **New Workspace** asks only for a name, copies the current
  arrangement into an independent workspace, and pins it to the top bar.
  Creating or deleting a workspace from Manage Workspaces keeps the manager open.
  Creation and active-workspace deletion select the resulting current workspace;
  dismissing the manager during publication does not reopen it when the work finishes.
- Failed saves offer Retry and Save as New Workspace. In narrow windows, the
  actions wrap below the message and align at the right. A failed close keeps
  the option to leave the window open.

Hosts keep workspace decisions in shared Rust:

- Capture accepted edits through `capture_workspace`, `workspace_working_state`
  and `editing_state`,
  and let `WorkspaceManager` handle saving, naming, loading, ownership and
  publication. Do not serialize widget state or keep a second workspace model.
- Switch only at a document and workspace idle boundary, through
  `PreparedWorkspace` and `adopt_workspace`. Keep the outgoing state if the
  incoming workspace fails to load.
- During a preview, hold the workspace transition, block editor edits and saves
  of the temporary arrangement, and renew ownership. Late load replies must not
  resurrect a cancelled preview.
- Native hosts use `layer-workspace` with its `native` feature and one
  `StoreWorker::shared` per installation directory, off the UI thread; Web uses
  its IndexedDB store. Liveness uses the kernel locks described in
  [workspace ownership](../internals/workspace-ownership.md), and wrapper
  transports forward `retire_owner` on final teardown.
- No database I/O or widget rebuilding on pointer-motion paths.

The shared pieces are `workspace_session.rs` (captures, previews), the
[`layer-workspace`](../../crates/layer-workspace/src/lib.rs) crate
(`WorkspaceManager`, `presentation.rs` lists and actions, `protocol.rs`,
`sqlite.rs`, `worker.rs`) and its `WorkspaceController` in `controller.rs` for
pages, forms, previews, autosave, ownership and close.

Hosts apply a prepared language context with
`WorkspaceController::set_localization`. The controller refreshes workspace and
history labels, manager details, form chrome and retained refusals from their
semantic sources. Names, descriptions, form values, searches and selections stay
intact. The existing manager and its store, claims, save checkpoints and pending
futures remain owned by the same objects. Relabeling does not read storage;
preview and interrupted-change replies retain the data needed to project their
copy in the current language. A visible storage startup notice keeps its identity
and timeout while its text changes; an expired or replaced notice stays gone.
Hosts report shared failures with `set_error` so a
later language change can present the same refusal again.

## Configurable switcher

The title-bar switcher is a rounded 36px track with 26px choices, vertically
centered at every title-bar size. It has no border and a recessed background
like a slider track, with a subtle accent for the active choice, and scrolls
horizontally when its choices overflow. By default it sits to the right of the
document title; Sketch centers it, and the title-bar editor can move it.

On every host, a vertical **⋮** at the end of the switcher
well opens **Workspace options**. The button stays fixed while the choices scroll.
The options button is 20px wide, matches the 26px workspace pill height, and uses
the same 2px gap as the pills. Its menu starts directly with the checklist,
which includes every workspace in the saved order; checking a row changes its
saved visibility without switching or previewing a workspace.
**Manage Workspaces…** is the last entry and opens the full editor. Reordering
stays in that editor. The compact workspace menu includes the same checklist
under Show in top bar and ends with Manage Workspaces….

The checklist keeps confirmed checkmarks while preferences are being saved or
refreshed and updates when the operation completes. A failed save keeps the
previous visibility and shows a notice when the full editor is closed.
The menu stays open while checking or unchecking workspaces, including in
the compact menu's submenu. Escape, an outside press or a navigation command
closes it normally.

Right-clicking a workspace choice, the dots, or unused switcher space opens the
same visibility menu. Touch/pen hold and the keyboard context-menu action do
the same, including in Customize Title Bar. macOS and iPadOS have no keyboard
context-menu action, and their options open outside Customize Title Bar. Releasing a recognized hold does
not switch workspaces. Ordinary clicks keep their switching behavior.

Manage Workspaces keeps a single ordered list. Every row has a narrow, dimmed
grip and a pin with no button background or border. The pin is filled when
the workspace is shown in the top bar and outlined otherwise; its tooltip offers
**Hide from top bar** or **Show in top bar**. Clicking, tapping or activating the
focused pin changes only its saved visibility, without selecting a preview or
starting a row drag. The pin responds immediately and accepts repeated clicks
while saving. Failed saves restore the saved state and report the error. The pin
keeps its place and focus in both states. The current workspace keeps its
checkmark. The top bar follows the list order and
skips unpinned rows. If the current workspace is unpinned, it is shown first
until the user switches away, without changing the saved pins or order; dialog
previews do not change this entry.

Rows reorder by the list-row and grip rules of the
[drag convention](drag-and-reorder.md), with an insertion line; Escape cancels.
Moving a row never changes its pin. Clicking or tapping the grip opens only
Move Up / Move Down. Enter or Space on the focused grip opens the same menu;
Escape closes it and restores focus. Dragging the grip does not open a menu
or select a preview. Row context menus offer the same reorder commands.
Shared Rust supplies Rename and Delete only for available custom workspaces.
These appear in the row's hold, right-click and keyboard context menu,
without dots. Its trash button acts on the selected row and stays disabled when
Delete is unavailable; a touch/pen swipe left reveals the same Delete action.
The pin and grip sit together at
the right edge without an empty options column. Inline renaming preserves the
selected preview, including pending loads, cancellation and successful saves.
Rows update in place so saving a name preserves a pressed pin and its ancestors
through release. An accepted Switch or row-selection action waits for the name
to save; visibility edits remain independent of the rename. Swipe Delete uses the Layers action styling, stays clipped to
the list and closes on an outside press without consuming that press.
New, Delete, Switch and row selection finish an inline edit first. Invalid names
keep the draft open; a failed save keeps its error and cancels queued actions.
Clicking still previews; menus, scrolling and dragging keep the selected row and
its preview. Pinning and ordering save immediately as app preferences shared by
all workspaces and windows; Cancel does not undo them.

The shared manager exposes `workspace_ids` (complete order), `switcher_ids`
(saved pins), `switcher_display_ids()` (what the bar shows), `refresh_switcher`
and `edit_switcher(SwitcherEdit::{Show, Toggle, Move})`
([`manager_switcher.rs`](../../crates/layer-workspace/src/manager_switcher.rs)).
Hosts read preferences at startup, on focus and when refreshing the manager;
hosts with several windows notify the others after `switcher_revision` changes.
`WorkspaceController` queues accepted pin and order edits while preferences are
refreshing. Edits run in order, can complete during background autosave, and
drain before closing releases the workspace. Hosts wait for the published
switcher revision or error to acknowledge an edit. Manager rows send a stable
`Toggle` action; the controller resolves each activation against all requested
changes and presents that state while serializing the saves. Header menus
continue to present confirmed saved state.
`StoreRequest::Switcher` returns optional visible IDs: `None` means the three
defaults and `Some([])` saves no pins. The active workspace still appears in
the switcher. Without a saved order, pins seed it and
new workspaces follow alphabetically. `UpdateSwitcher` and `UpdateWorkspaceOrder`
compare the previously read list before replacing it, need no workspace claim,
and change no workspace generation, settings, layout or history.

## Unreadable storage

Included workspaces are not repaired one at a time. If startup cannot read the
stored workspaces, it replaces the whole store, seeds fresh included workspaces
and shows a notice; see
[workspace startup](../internals/workspace-ownership.md#startup-always-adopts-a-workspace).
