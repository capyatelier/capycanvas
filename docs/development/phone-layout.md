# Phone layout

[Developer guide](README.md) · [Workspace and UI](../ui/README.md) · [Default workspaces](../ui/default-workspaces.md) · [Title bar](../ui/window-bar.md)

On windows with a short side below 480 logical pixels, Capy Canvas presents a
phone layout over the full-screen canvas: one floating glass tile grid with
workspace swiping, edge Size and Strength sliders, floating sheets with a
leading grip, the ☰ menu sheet, edge Back to the gallery, screen rotation lock
and one-finger drawing.

## Principles

- **A phone presentation, not a squeezed tablet.** Below the threshold, every
  workspace uses the same phone frame: a corner tile grid, edge sliders and
  floating sheets over an edge-to-edge canvas.
- **Nothing is derived from the tablet arrangement.** Each workspace owns an
  independent phone grid (`phone_grid`); desktop columns, toolbars and title
  bars are never folded into it.
- **Reuse what exists.** Every phone drawer, menu, panel, Search Commands view,
  canvas panel and alert goes through one floating sheet frame
  (`EdgeSheetFrame`), reusing existing panel bodies, menu routes, the shared
  settle engine (`DirectSwipe` / `DragSettle`) and 2D reorder (`ReorderDrag`).
- **One shared model decides.** Shared Rust (`PhoneLayout`, `PhoneState`)
  computes grid packing, slider bounds, sheet stops, clear area and Android
  gesture-exclusion rectangles from layout, viewport, insets and settings;
  hosts draw and forward input.

Panel reveal requests open a phone sheet using the session's logical viewport
without changing saved desktop panel visibility, tab selection or column
layout. Content and toolbar panels use the same phone sheet path.

## When it applies

- Linux (`Gtk`), Web (including `WebApple`), Android and iOS present the phone
  layout (`Platform::presents_phone_layout`). Saved phone grids remain
  available on every client.
- On enabled hosts, the phone layout replaces the desktop arrangement whenever
  the window's short side is under 480 logical pixels (`phone_window`, dp on
  Android, points on Apple). That covers phones, tablets in split screen,
  narrow iPad windows and narrow Linux and browser windows.
- Crossing the line saves nothing. The workspace's desktop arrangement and Zen
  setting stay intact and return when the window grows.
- Crossing the line or rotating cancels chrome drags (tile reorders, slider
  drags, workspace swipes, sheet drags) without saving and closes open sheets
  and menus. A stroke in progress continues to its end. The threshold uses the
  window's full size, never the space left by an on-screen keyboard
  (`keyboard_phone` latch); opening or closing the keyboard never switches
  layouts, and a resize while open applies when it closes.
- The supported minimum short side is 320 logical pixels (Android's smallest
  phone width, iPhone SE with Display Zoom at 320 × 568 pt and narrow iPad
  windows). Narrower windows scale to fit. Movable Linux windows and Android
  split-screen/freeform windows set a 280 × 280 minimum; macOS and Windows keep
  their desktop layout and minimum window size.
- Linux phone shells recognize the app through its AppStream minimum display
  length and Phosh and Plasma Mobile desktop `FormFactor` declarations.

## Tile grid and workspace pager

- **One glass unit.** Tiles sit in a single squircle glass backing with no
  inner padding: 48 × 48 logical-pixel tiles (`PhoneLayout::TILE_SIZE`) with
  2 px gaps (`TILE_GAP`, pitch 50). The selected tool fills its cell in blue;
  the tile whose sheet is open shows a short centered blue underline
  (`18 × 2.5` px); group tiles keep their bottom-right corner triangle.
- **Placement.** In portrait, the grid sits in the top-left corner, 12 px from
  the leading side (`SIDE_MARGIN`) and 8 px below the camera/cutout inset
  (`CAMERA_MARGIN`). In landscape, rows transpose into upright columns in the
  top-left corner (12 px from the top, 8 px from the camera side); Swap Sides
  moves it to the top-right corner.
- **Automatic rows.** `phone_grid_shape(n, max_cols)` chooses `(cols, rows)`
  from the tile count `n` and `max_cols = min(7, tiles fitting across)` using
  48 px tiles, 2 px gaps and 12 px side margins. It picks the widest complete
  rectangle with `cols <= max_cols` and `cols >= rows` (no empty cells). When
  no such rectangle exists, `rows = ceil(n / max_cols)` and
  `cols = ceil(n / rows)`, filling rows in order with empty cells at the end of
  the last row. The grid holds up to 21 tiles (`PhoneLayout::MAX_TILES`),
  independent of screen size, with no row cap and no dividers.

| Tiles | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13–14 | 15 | 16 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Shape (`cols × rows`) | 6 × 1 | 7 × 1 | 4 × 2 | 3 × 3 | 5 × 2 | 6 × 2 (1 empty) | 6 × 2 | 7 × 2 | 5 × 3 | 4 × 4 |

- **Swipe to change workspace.** Swiping the grid switches to the previous or
  next workspace in the switcher's order. The next one is to the right in
  portrait and above in landscape. Driven by `DirectSwipe` / `DragSettle`
  (`CAROUSEL_SPRING`),
  the whole grid moves 1:1 with the finger off screen while the adjacent
  workspace's grid slides in with its own row shape. Crossing past half the
  page stride or flicking past 300 px/s (`workspace_pager_fling`) commits the
  switch and closes any open sheet; at the first or last workspace (or if a
  switch is refused), the grid rubber-bands and springs back. A tap still
  activates a tile and a hold starts editing. Paging is disabled while a sheet,
  dialog, stroke, tile edit, pending switch or Zen is active.
- **Workspace name bar.** While the grid moves, `WorkspaceNameBar` appears
  centered at the bottom using the same floating bar component as the tool
  settings bar (40 px tall, glass, corners, caption padding and typography). The
  centered workspace name slides with the swipe (sideways in portrait,
  vertically in landscape), with one dot per workspace centered right below it
  (`paint_bar_page_dots`). The tool settings bar fades out while it shows, and
  the name bar fades 0.7 s (`name_bar_hold_ns`) after the grid settles.
- **Narrow desktop windows.** On Linux windows presenting the phone layout
  (native Windows and macOS keep their desktop layout), caption buttons sit in
  a glass pill on each side that has buttons according to `window_control_order`
  (including split layouts such as `close:minimize,maximize`). Each pill shares
  the grid's glass surface, radius and outer margin, and uses `ctk` window
  chrome caption button widths, glyphs and spacing (`WindowControls`):
  - **Portrait:** pills sit on the grid's first row, vertically centered on
    row 1; the grid's column count leaves room for the pill(s) and their gaps,
    wrapping to more rows as needed.
  - **Landscape:** each pill sits in the top corner on its side; when the grid
    shares a side with a pill, the grid starts below the pill.
  - Dragging a pill's free area moves the window and double-clicking it
    maximizes, as on desktop; dragging the grid itself switches workspaces.
    Phones, tablets and browser windows without native window controls are
    unchanged.
- **Safe area and clear area.** Hosts report safe and cutout insets as
  `[left, top, right, bottom]` together with display corner radii (`corners`).
  On every Android device, the canvas surface fills the whole window under
  camera cutouts and system bars while forwarding the real system-bar, cutout
  and gesture insets as the safe area so chrome clears them and exclusion
  rectangles use window coordinates directly. The canvas renders edge to edge
  and Fit Canvas uses the full screen. `PhoneLayout::clear_area` (`work_area`)
  excludes the grid, the sliders' visible edge, safe insets and the keyboard.

## Edge sliders

- **Size and Strength.** Each slider is 40 px wide (`SLIDER_WIDTH`) and clamped
  to 64–256 px long (`SLIDER_MIN_LENGTH` to `SLIDER_MAX_LENGTH`, with no −/+
  fallback). Portrait stacks Size above Strength with a 12 px gap
  (`SLIDER_GAP`), centered vertically on the edge. Size keeps its wedge, Strength
  its fading bar, and both keep the gray thumb. Edge sliders have no glass
  surround in any state (docked, popped out or dragging) and draw a subtle
  two-tone channel for contrast on any artwork.
- **Portrait.** Sliders sit on the right edge (left edge with Swap Sides),
  clipped down the middle by the screen edge so 20 px shows (`SLIDER_PEEK`).
  Pressing the rail or thumb springs the slider 28 px inward (`SLIDER_SLIDE_IN`,
  8 px from the edge, `edge_slider_in` ~0.18 s with no bounce) and shows the
  value and brush preview card beside the thumb toward the middle of the screen
  on the shared floating glass surface. Drags are relative from the press, so
  press and slide-in do not change the value. On release the slider springs
  back to the edge (`edge_slider_out` ~0.28 s). A stationary tap on a parked
  slider's saved-value mark, within the mark snapping distance, switches to
  that value and leaves the slider parked with no preview card; a tap on the
  mark of the current value springs it out as usual. A finger swipe from the
  preview card toward its slider, in either orientation, closes the card and
  sends the slider back (`PreviewSwipe`).
- **Landscape.** The top edge stays clear for the system notification swipe.
  Sliders stand on the short edge across from the grid (right edge, or left
  edge after Swap Sides), 8 px from the edge (`SLIDER_EDGE_GAP`), fully on
  screen and stationary, with no glass surround in any state and the same
  floating glass brush preview card while dragging. Size and Strength stand
  side by side, Size on the left and Strength on the right, a 12 px gap apart,
  each as long as the height between the top and bottom margins allows up to
  the cap and centered vertically. A lone slider takes the column nearest the
  edge. The canvas area ends at the inner column.
- **Hit targets and drag.** Any press on the rail or thumb grabs at
  once and drags relative from the press (visible rail and 48 × 48 px touch
  target around the thumb for touch, or the drawn rail and thumb for pen and
  mouse). A tap on the knob opens or closes the slider, a tap elsewhere moves
  the knob there, and a second tap within 5 mm along the rail (at most 24 px
  for pen and mouse) resets the value and closes the slider whatever the first
  tap did. The rest of the edge stays canvas so strokes can start near the edge. The knob moves in 1:1 lockstep
  with the finger along the rail at any distance from the edge, and Size keeps
  its logarithmic numeric curve.
- **Coordination.** When a sheet opens, sliders slide off their edge in step
  with the sheet and return as it closes. Filter tries, Simplify, Transform and
  Crop also slide them away while active; Selection and other live paint bars
  keep them. Zen hides them. Keyboard focus reveals them and arrow keys step the
  value.

## Floating sheets

Every phone drawer, Window panel, ☰ menu, Brush Settings editor, Search
Commands view, canvas panel (Refine Selection, Frequency Separation, pen
calibration) and alert (without a grip) opens through one floating sheet
component (`EdgeSheetFrame`). Only one sheet is open at a time, and there is no
bridge joining a tile to its sheet.

- **Placement, gap and corners.** In portrait, sheets rise from the bottom
  edge; in landscape they slide from the side across from the grid (right, or
  left after Swap Sides). The frame floats 8 px (`SHEET_EDGE_GAP`) inside every
  physical screen edge it touches so a thin band of canvas remains visible.
  Outer corners adjacent to rounded display corners follow them inset by 8 px;
  inner corners use the standard surface squircle radius. Content inside is
  padded by side and notch insets. At the bottom, scrolled content runs under
  the home indicator and gesture area to 4 px above the sheet edge
  (`PhoneSheetLayout::bottom_scroll_margin`), passing under the corner curve;
  the end of the scroll keeps the last row clear of both. Pinned footers,
  alert buttons and other content that doesn't scroll stay above the inset.
- **Sizes and stops.**
  - Ordinary sheets open to `min(floor(H / 2), W)` in portrait and
    `min(floor(W / 2), H)` in landscape.
  - **Brush Settings** opens taller: `min(floor(0.55 × H), floor(1.15 × W))` in
    portrait and `min(floor(0.55 × W), floor(1.15 × H))` in landscape, opened
    from the selected brush's › in Brushes or ⋯ on the tool settings bar.
    Painting on the canvas leaves Brush Settings open for live testing.
  - A portrait drawer whose content declares an open extent
    (`SheetFit::open`) opens exactly to it, up to the expanded stop: the
    Color drawer opens to the bottom of its full-width wheel stage, colour
    swatches included, plus the sheet's end space.
  - Three stops: closed, open and expanded. Expanded leaves a 72 px
    (`SHEET_GRID_GAP`) strip of canvas clear of the grid, accounting for the
    8 px gap. If that leaves less than 160 px (`SHEET_MIN_EXPANDED`), the
    sheet opens as a full-screen page inside the safe area. Stops within 12 px
    (`SHEET_STOP_MERGE`) merge.
  - The keyboard never moves or reshapes a sheet: its surface keeps its stops
    and corners and rests behind the keyboard, so it is already in place
    whenever the keyboard leaves. Only its content (scroll area, results and
    focused field) ends above the keyboard top
    (`PhoneSheetLayout::keyboard_top`), from the build where the host reports
    the keyboard's final height. The one exception: when the keyboard would
    leave less than 160 px of the expanded sheet above it, the sheet becomes
    the full-screen page until a report shows enough room again.
  - Canvas panels (Refine Selection, Frequency Separation, pen calibration) use two stops, open and closed: swiping down cancels and
    Done/Apply commits while the canvas stays live.
  - Search Commands and any sheet with a focused text field open at the
    expanded stop while the keyboard shows. A sheet sized to its content grows
    by the part the keyboard covers, through the sheet spring. Return, Search or Done in a search field ends
    editing while the on-screen keyboard shows (`TextField` adds
    `UpdateOp::Blur`): the keyboard hides and the query, its results and the
    expanded stop stay. Closing a drawer search returns a bottom sheet to the
    stop it had when the search took the keyboard
    (`PhoneSheetHost::stop_before_search`).
- **Grip and motion.** A thin pill grip (32 × 3 px, inset 4 px, 24 px hit band)
  sits inside the sheet's leading margin and adds no height. The grip, the
  measured header and the leading edge's reach (`phone::sheet_edge_claim`,
  `LayoutTree::sheet_edge`) drag the sheet; drag controls keep their contacts
  and lists scroll once a drag turns away from the edge. A tap on
  the grip or header leaves the stop unchanged. A release moving toward the
  edge at 700 px/s or faster (`edge_sheet_close_fling`) closes the sheet from
  any stop. Otherwise, below 800 px/s (`edge_sheet_fling`), a release settles
  to the nearest stop, and faster flicks step one stop in the flick direction.
  A drag that began by scrolling a list never flicks the sheet closed; it
  closes only when released nearest to closed.
  A drag that only scrolled a list hands its speed to the list. One spring (`edge_sheet_spring`, damping
  0.9, stiffness 700, ~0.24 s, no visible bounce) carries release velocity, and
  pulling past expanded rubber-bands. When the keyboard or the sheet's layout
  changes, the sheet's leading edge stays where it is shown
  (`EdgeSheetSample::travel_for_leading_edge`) and the same spring carries it
  to its new stop.
- **Live canvas and closing.** The grid stays live while a sheet is open:
  tapping another tile swaps content in place, and tapping the active tile
  closes the sheet. Edge sliders slide away and floating bars fade in step with
  sheet progress. The drawing is never dimmed. A canvas stroke closes ordinary
  drawer sheets; Brush Settings stays open.

### Sheet bodies and bottom bars

- **Two-column library.** Whenever the phone layout is active, Brushes, Eraser,
  Blend, Fill and Filters show sets on the left (36% of sheet width clamped to
  104–144 px) and brushes or choices with stroke previews on the right. Tapping
  a set swaps the list in place; tapping the selected brush again or its ›
  opens Brush Settings. Select stays single-column.
- **Tool settings and floating bars.** Paint and Photo show the tool settings
  bar centered at the bottom; ⋯ on the bar opens the full Tool Settings panel
  in a sheet. Sketch hides the tool settings bar by default (controlled by
  `PhoneGridLayout.tool_settings_bar`); Tool Settings and Layers stay in
  ☰ › Window. Filter tries (filter, scope, Cancel, Apply) and Simplify
  (slider, point counts, Cancel, Apply) show their bar centered at the bottom,
  stepping aside the tool settings bar and sliding away the sliders; whenever a
  sheet covers an active try bar, Cancel and Apply move into that sheet's footer.
  Transform, Crop and Placement bars center at the bottom and hide the sliders;
  Selection, Quick Mask, Layer Mask, Guide, Polygon and vector bars stack above
  the tool settings bar and keep the sliders. Notices appear bottom-center above the bottom bar in `clear_area`.
- **Color.** Keeps the wheel (or chosen shape), swatches, readout, Palettes
  (recent colors, saved swatches, palette chooser, color name) and HDR
  intensity ramp. Wheel and Palettes sit side by side in landscape when wide
  enough and stack in portrait; the wheel floors at 128 px before the sheet
  scrolls, and Palettes fits without horizontal scrolling. No extra Color
  Picker button is added: touch-and-hold picks a color, and a pen picks via a
  pen-button binding or an added Color Picker tile.
- **Layers.** Keeps its tree, blend mode, opacity, locks, row swipes, action
  bar and Layer properties footer that switches in place to Properties with
  Back. Spans the sheet width in both orientations.

## Grid defaults and customization

- **Saved data.** `DockLayout.phone_grid: Option<PhoneGridLayout>` stores the
  workspace's ordered tiles (`tiles: Vec<PhoneGridTile>`) and whether the tool
  settings bar shows (`tool_settings_bar: bool`); rows are derived from the
  tile count and never saved. `None` resolves to the workspace preset at
  runtime (built-in workspaces use their preset; custom workspaces use Sketch).
  Reading never writes; the first grid edit saves `phone_grid`. The older
  `DockLayout.phone: Option<serde_json::Value>` field stays on disk untouched
  as dormant raw JSON that no code reads or converts.
- **Tile kinds and validation.** Tiles are
  `PhoneTileKind::{Menu, Capy, Control(ToolbarControl)}`. Validation requires
  exactly one ☰ (`Menu`), at most one Capy, at most 21 tiles and no dividers or
  Size/Strength/Tool Options components.
- **Defaults.** Phones start in Sketch.

| Workspace | Tool settings bar | Default phone grid |
| --- | --- | --- |
| Sketch | Off | Row 1 (6 × 1): Capy, Gallery, ☰, Brush (`DrawingBrush`), Eraser, Color |
| Paint | On | Row 1: Capy, Gallery, ☰, Select, Transform (`ScaleRotate`) · Row 2 (5 × 2): Brush (`DrawingBrush`), Blend (`ToolSlotId::Blend`), Eraser, Layers, Color |
| Photo | On | Row 1: Capy, Gallery, ☰, Filters (`Adjustments`), Select, Transform (`ScaleRotate`) · Row 2 (6 × 2): Brush (`DrawingBrush`), Blend (`ToolSlotId::Blend`), Eraser, Fill (`ToolSlotId::Fill`), Layers, Color |

- **Editing.** Hold any editable tile for **Remove Tool** and
  **Insert Tools…**, or hold and drag to reorder it in two dimensions across
  rows (`ReorderDrag`). ☰ can be moved but not removed; holding ☰ or an empty
  cell/empty glass offers only **Insert Tools…**. Every other tile, including
  Capy and Gallery, can be moved or removed. **Insert Tools…** opens a
  full-screen searchable picker with a preview of the grid's automatic rows and
  remaining capacity up to 21 tiles (Sculpt and other tools remain available
  there). A newly opened picker starts at the top of its catalog and retains
  its form and scroll position on resize. Each edit is one layout undo step.
- **Title bar editing.** Unavailable in the phone layout: Window hides
  Customize Title Bar…, and command search, bindings and tiles that invoke it
  are disabled with a reason.
- **Restore and copy scope.** Restore Starting Layout restores only
  `phone_grid` while the phone layout is active, and restores only the desktop
  arrangement in larger windows, preserving the other arrangement in both
  scopes as one layout undo step. New Workspace copies its source's
  `phone_grid`. The tablet arrangement and phone grid never mirror each other.

## ☰ menu and Main Menu

☰ opens the phone menu inside a floating sheet (`EdgeSheetFrame`). Its icon
strip is pinned at the bottom of the sheet in both orientations, nearest the
thumb, running: Gallery (omitted on hosts without a gallery), Preferences,
Search Commands, Finger tool, Zen mode and Swap Sides. Swap Sides shows the
selected highlight and checked state and keeps the menu open; Finger tool
shows the finger icon and opens its page of eight choices (choosing one
returns to the root); Gallery, Preferences and Search close the menu and open
their screen or sheet; Zen closes the menu and hides the controls.

The scrolling list starts with the workspace switcher row (pills in the switcher
well with ⋮ opening **Window → Workspaces** in place; switching keeps the menu
open), followed by the current drawing's name and open count (opening
**Drawings** in place) and **Save**, which is **File → Save** for that drawing.
When Sketch's fixed-settings mode omits Select or Filters from the grid, those
pickers appear above the separator that precedes File through Window. Choosing a
panel in Window opens that panel as a sheet.

While the current drawing is unsaved, the ☰ tile and the **Save** icon carry a
dot in their upper right corner ([unsaved
mark](../ui/document-tabs.md#unsaved-mark)).

**Drawings** lists documents in tab order with the current check in the gutter,
unsaved dots, middle-ellipsized titles and a close button per row (keeping the
normal save prompt), followed by a separator and **New drawing…**. Selecting a
drawing closes the menu.

Subpages push sideways inside the sheet while the bottom icon strip stays
stationary. One finger drags the list with kinetic scrolling (pen uses the
shared pen scroller), cancelling any row press. Tapping ‹ or swiping right
across a subpage on the shared `DirectSwipe` settle track reveals the parent
page beneath it; releasing past 30% width or faster than 0.5 widths/s completes
Back, while shorter slower drags settle back.

`PhoneMenuNavigation` owns the route stack in `PhoneState`, and `PhoneMenuView`
publishes typed page identities, rows, check gutters, close actions and
ellipsis intent (`PhoneAction::Menu`, `MenuSelect`, `MenuBack`, `MenuOpen`,
`MenuActivate`). Closing clears the stack; menu changes return to a surviving
ancestor; `MenuActivate` rejects retired pages.

On larger layouts, the Main Menu starts with the same two rows, name and
**Save**, above File (`UiSnapshot::main_menu`). Main Menu inside the title bar's
⋯ is the same menu.

## Finger tool

Shared Rust implements the modes below on every touch host (the command
`OneFingerDrag` and its page keep their saved IDs). Holding still picks a color
and Hand, Zoom and Rotate still work in every mode. Two fingers navigate
(ignoring late extra fingers and panning until the last lifts), and two to four
fingers tap.

| Mode | One finger |
| --- | --- |
| **Auto** (default) | On phones and tablets, draws until a pen first draws on this installation; after that, and on desktops, behaves as Object. |
| **Draw** | Does what a pen does, with every tool. |
| **Object** | With Move, Edit points, Ruler, Transform, Crop or Text active, works on objects, handles and open text without drawing. With any other tool active, taps any visible unlocked text, balloon, shape, path, image or ruler line to select and drag it (double-tapping text or balloons to edit words) while the pen keeps its own tool, sliders, Tool Set, hovering cursor and layer. |
| **Hand** | Always pans the canvas like the Hand tool, including over objects and handles and with Zoom or Rotate selected. Holding still picks a color. |
| **Eraser** | Borrows the Eraser tool with its own brush and settings while the pen, mouse, toolbar and sliders keep the current tool. While an open text, transform, crop, warp, filter trial, perspective match, or Hand/Zoom/Rotate is active, behaves as Object. |
| **Lasso** | Borrows the Lasso tool, leaving its selection when lifted and restoring the current tool at once, without flashing the toolbar or settings. While waiting for an answer or in Hand/Zoom/Rotate, behaves as Object. |
| **Blend** | Borrows the Blend tool with its own brush and settings while keeping the current tool on the toolbar, sliders, pen and mouse. On unsupported layers shows Blend's own notice; while waiting for an answer or in Hand/Zoom/Rotate, behaves as Object. |
| **Off** | Prevents stray touches: one finger never changes the drawing, selection, objects, handles or open text. Multi-finger gestures, color-picker holds, panel edges and navigation tools still work. |

Every platform starts in Auto. The finger icon in the ☰ menu sheet opens a page
of the eight choices and More Touch Settings…; the Finger tool tile opens
the same choices as a menu. Settings → Touch offers them too. Linux counts as
Desktop at every window size, so Auto does not draw; choose Draw to test finger
painting.

### When a finger paints

- **A finger does what the pen does** with every tool: strokes, erasing,
  selections, figures, gradients, vector paths and the clone source. Fingers
  paint at full pressure on every host.
- **A finger stroke starts at once but stays provisional** during the chord
  window: a second finger withdraws it without an undo step so the fingers
  navigate, tap or scrub (three or more never navigate). If
  the finger comes to rest within twice touch slop, the stroke is
  withdrawn and the touch-and-hold color picker starts (`deferred_edits.rs`,
  `InputReply.cancel_paint`). The gesture recognizer admits the provisional
  contact with its original time and position, so taps, scrubs and navigation
  start as if it had never painted. While withdrawn, raw Finger samples are
  ignored while Pointer events finish the picker; a refused picker hold leaves
  the multi-finger gesture active.
- **A pen wins.** A pen landing withdraws any finger stroke, and rejected
  fingers stay ignored until each lifts; only contacts that start after the pen
  lifts behave normally.
- With the Eyedropper active, a finger tap picks.
- Finger strokes get no prediction.

### Pen detection and device class

- Settings stores `finger_drawing` (`Auto`, `On`, `Object`, `MoveCanvas`, `Eraser`, `Lasso`, `Blend`, `Off`),
  internal `pen_seen`, and `phone_swap_sides`. All default so older preferences
  read unchanged.
- A pen counts only when its drawing is admitted in shared input routing: not
  when a locked or unsupported layer refuses it, and not when cancelled while
  held before painting is ready. Hover, `UiAction::PenInput` calibration
  reports, Android's unknown tool type and Windows' unclassified pointers never
  set `pen_seen`.
- `pen_seen` persists like other settings and reaches every open window.
- Device class is independent of window geometry: Linux, macOS and Windows are
  Desktop; Apple uses the device family; Android uses the display's smallest
  width at 600 dp; Web uses coarse pointer and screen size. An iPad in a narrow
  window gets the phone layout while keeping the Tablet device class.

## Edge Back and canvas hit targets

On every phone, an edge swipe from either side edge goes back to the gallery,
except when starting over a control that takes the swipe: the edge sliders'
visible rails/thumbs or the tile grid. An edge touch that first moves mostly
vertically or outward, or rests for the long-press time before moving inward,
stays with what is under it.

- **Android.** System Back already scrubs the drawing into its gallery tile
  (`handle_back_gesture`). `PhoneLayout::android_exclusion_rects` claims only
  the slider rails and the grid's leading-edge band, never the whole edge. When
  the 200 dp per-side budget applies (system bars or keyboard visible), it
  claims the 48 dp thumb bands first, then the rest of the slider rails, then
  the grid band. Nothing is claimed while a sheet, menu, dialog or the gallery
  is open. Rectangles recompute after rotation, keyboard, inset changes and
  Swap Sides.
- **iPhone (phone layout on iOS).** `EdgeBackTrack` runs in the editor on both
  side edges (touch only), ignoring touches over the sliders or the grid, and
  drives `handle_back_gesture` (`Started`, `Progress`, `Committed`,
  `Cancelled`). Disabled while a sheet, menu, dialog, text input or stroke owns
  input.
- **Web.** `ctk-web` keeps one History API entry pushed while Back is navigable
  (`back_navigable()` or an open sheet/menu), maps `popstate` to shared Back
  as a commit without progress, and re-pushes if Back remains navigable. It
  never pushes in the gallery root so Back leaves the site as usual. When the
  browser plays its own slide (iOS Safari), the transition uses the short or
  reduced form. This applies to every web layout, phone and desktop.
- **Narrow desktop windows.** No edge-Back override.

| Target | Reach | With finger drawing |
| --- | --- | --- |
| Docked band and split dividers | 6 px strip on the canvas side (`layout.rs`) | Resizes or expands the column |
| Floating panel resize | 6 px outside each edge and corner; Android adds 6 dp | Resizes the panel |
| Open desktop drawers and phone sheets | First contact outside closes them; a mouse click stops there | A finger on the canvas closes ordinary drawers/sheets and paints; Brush Settings stays open |
| Expanded panels, Zen reveal | First contact outside closes them and is consumed | First finger only closes them |
| Zen edge peek | Within 24 px of an edge, moving 40 px inward (`zen_peek.rs`) | Peeks docked toolbars on desktop/tablet; phone Zen uses the corner Capy or ☰ tile instead |
| A held bubble | Second finger within 90 px (`bubbles.rs`) | Joins the bubble gesture; bubbles stay hidden in the phone layout |
| Bubble take and put back | 80 px (`WORKSPACE_PROXIMITY`) | Unchanged |
| Phone tile grid | Its glass bounds (tile cells and 2 px gaps) | Tap activates, hold edits/reorders, swipe changes workspace |
| Phone edge sliders | Visible rail and thumb (48 × 48 px touch target around thumb) | Any press on the rail or thumb grabs and drags relative from the press; a stationary tap on the rail may peek; rest of edge stays canvas |
| Compact toolbar edges, canvas action bars, grips, tab strips | Their own bounds | Unaffected |

## Screen rotation

Screen rotation compensation applies on every device that reports display
orientation: Android, iOS, Windows tablets and browsers via
`screen.orientation.angle`.

- **Artwork stays locked to the glass** on phones in every workspace; larger
  layouts follow the workspace's `keep_canvas_upright`. Shells send `DisplayRotation` together
  with the new viewport size in one `SurfaceConfigure`. Shared Rust
  (`Camera::resize_rotated`) turns the camera by −Δ quarter-turns about the
  screen center while keeping zoom, the document point under screen center and
  `flipped` unchanged. Controls re-layout for the new orientation while the
  artwork stays still on the glass. Turning the device back returns to the
  exact view; resetting rotation or a two-finger turn puts it upright, and the
  rotation readout shows the new angle.
- **Only real turns.** Plain window resizes, split-view changes and the
  keyboard report no turn and keep `Camera::resize`. With OS rotation lock on,
  no turn is reported so nothing changes. Capy's canvas rotation lock does not
  block screen-rotation compensation.
- **No spin.** Android requests seamless rotation (falling back to a jump-cut),
  iOS suppresses the system rotation animation, and browsers apply the result
  after the browser's orientation animation.

## Dialogs

The ctk app presents editor dialogs as full-window pages inside the safe area
whenever the shared phone layout is active, using their existing bodies and
actions. Navigation and page actions stay in the header; compact confirmations
stay modal alerts with the floating sheet gap and rounded corners (without a
grip). Settings, New Drawing, Edit Color and the workspace manager adapt their
panes during allocation with no idle tick callback. Manage Workspaces and
Layout History defer layout adoption until confirmation.

- **Page header and actions.** Full-window pages use the dialog's opaque
  surface and one title, with Close on the left and any declared primary action
  as a filled button on the right. Pages without a primary action (such as
  Preferences and Document Properties) show a filled Done at the end and no
  leading ×. Neither a short landscape window nor the on-screen keyboard hides
  header actions; the body scrolls and keeps a focused field above the
  keyboard. Close runs the current subpage's cancel or back action so drafts
  survive. Secondary actions stay in the body.
- **Header ownership.** Preferences and Export keep their own navigation
  headers without an outer page header. Preferences shows Done at the end on
  every level, search at the start of its root and Back at the start of
  subpages; a plain request opens its page list while a named destination opens
  that page directly. Export keeps root close and subpage Back. The workspace
  manager keeps one header above its tabs, with Back on subpages and Done at
  the end when no primary action applies (`WorkspaceView` projects `OpenDetails`
  and `PageList`).
- **Modality and focus.** A page is modal: it owns focus, keyboard shortcuts
  and canvas contacts while open (except during Edit Color's eyedropper, which
  hides the page while picking) and returns focus to its opener on close.
  Opening preserves dialog focus without focusing close or selecting label text.
  `dialog_escape` clears a focused nonempty search first, leaves a subpage next
  and otherwise cancels.
- **Adaptive panes.** Side-by-side panes sit side by side when measured minimum
  widths fit and stack otherwise (preview first); navigation sidebars become
  list/page navigation. Manage Workspaces and Layout History skip live canvas
  preview in the phone layout. Settings' pane-fit rule uses the phone layout
  threshold so landscape phones also get the full-screen page.
- **Canvas panels and Search.** Refine Selection, Frequency Separation
  and pen response/tilt calibration open as two-stop floating
  sheets over the live canvas (swiping down cancels; Done applies). Command
  Search opens as a sheet at the expanded stop, its results ending above the
  keyboard.
- **Shared rules.** Shared Rust (`DialogPresentation`, `DialogIntent`) decides
  each dialog's role, modality, frame and pane fit; `DialogIntent::alert_editor`
  keeps editor routing on phones. Only canvas panels pass a content-measurement
  callback to `DialogPresentation::bounds`; full-screen pages use shared bounds
  directly.

## Zen mode

- Capy toggles Zen, alongside Tab, four-finger tap (the default binding on
  every touch host except Windows), View → Zen Mode and Zen in ☰'s icon strip.
- Everything hides except Capy, which moves to the grid's top corner
  (`zen_corner`: top-left, or top-right in landscape with Swap Sides) wherever
  Capy sits in the grid and regardless of desktop's Show Capy preference.
- Capy can be removed from the grid like any tile. Without it, ☰ takes that
  corner in Zen, and Zen in ☰'s icon strip (or Tab, four-finger tap or Escape)
  brings the controls back.
- Phone Zen drives the Zen check in ☰, never writes the workspace's saved Zen
  setting and is never saved or recovered across restarts.

## Swap Sides

- Toggled from **Swap Sides** in ☰'s icon strip and saved per installation
  (`phone_swap_sides`), independent of text direction.
- **Portrait:** moves only the edge sliders to the left edge; the grid stays
  top-left.
- **Landscape:** moves the grid to the top-right corner, the sliders to the
  left edge and sheets from the left; the tool settings bar stays centered.
- Capy is a normal grid tile and no longer drags to swap sides.

## Bubbles

Bubbles stay hidden in the phone layout, and dragging off a phone grid tile
never takes one. The workspace retains its bubbles and places for larger
windows.

## Device checks

Emulators do not stand in for physical pens, edge gestures, screen rotation or
tier frame rates. Verify these on real devices:

- **Cutouts, corners and safe areas:** no grid tile or sheet content sits under
  a cutout, Dynamic Island or home indicator.
- **Edge Back and Android exclusions:** slider drags, grid swipes, vertical
  strokes and presses held at the edge never trigger Back; Back from either
  edge outside those controls scrubs to the gallery with system bars both
  hidden and shown.
- **Edge sliders over artwork:** the two-tone channel without glass stays
  legible both docked and popped out over light, dark and mid-grey artwork in
  light, dark and high-contrast themes.
- **Screen rotation:** artwork holds still on the glass with no spin or flash
  on Android, iOS and Windows tablets, returns identically when turned back,
  and keeps pen tilt aligned.
- **Finger drawing and pen takeover:** test Auto, pen takeover and palm
  rejection on a phone with a pen and a phone without.
- **Low-tier performance:** measure sheet drags, slider scrubs, workspace
  paging and Zen on the Galaxy Note 10 against `origin/main`
  ([performance targets](../PERFORMANCE_TARGETS.md)).
