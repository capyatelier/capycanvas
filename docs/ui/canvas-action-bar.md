# Canvas action bar

[Workspace and UI](README.md) · [Panel transparency](panel-transparency.md) · [Toolbar components](toolbar-components.md)

The canvas action bar shows the next steps for the object being edited, beside it. It is an accelerator: every item is an ordinary command, so the menus, Tool Options and command search stay complete, and each item keeps its shared validation and one-step history.

Every host presents the bar. Bar item menus open on GTK, Web, Android, Windows, macOS and iPadOS. Every host draws the bar as toolbar tiles with dividers and corner triangles. The mode and guide bars need no host code of their own. Transform Outline and the Refine dialog's label and live preview come from the shared model. The macOS and iPadOS Refine controls use its value label, such as "Feather radius" or "Grow by".

## Contexts

| Context | Shown when | Items | Placement |
| --- | --- | --- | --- |
| Placement | Images are placed or pasted, or whole layers and groups are being moved | For images: Flip Horizontal and Original Size, with Flip Vertical, the quarter turns and Interpolation ▸ (Nearest, Linear) in More; for layers, the transform bar · Cancel, Apply | Beside the images or layers |
| Transform | Transform is open on paint, a mask or selected pixels, or images are selected with Move | Mode (Scale, Distort, Warp), Keep proportions in Scale, Perspective while distorting, Grid ▾ and Select Points while warping │ Flip Horizontal, Snap │ Cancel, Apply. More adds Flip Vertical, the quarter turns and Interpolation ▸. For selected images: flips, quarter turns, Original Size, Nearest or Linear, with no Cancel or Apply because each change is already one undo step | Beside the transform box or images |
| Transform, labelled **Transform Outline** | Transform Outline is moving the selection outline | Keep proportions │ Flip Horizontal, Snap │ Cancel, Apply. More adds Flip Vertical and the quarter turns | Beside the outline's box |
| Polygon | A polygon selection or vector path is under construction | Remove Last Point │ Cancel, Finish, all icons | Bottom edge |
| Crop | The Crop tool is active | Ratio ▾ (Free, Original, 1:1, 4:5, 2:3, 5:7, 16:9), Swap Orientation, Fit Content, Straighten │ Cancel, Apply. More adds Overlay ▸ (Thirds, Grid, Diagonal, Golden Ratio), Delete Cropped Paint Pixels and Reset | Bottom edge |
| Guide | A guide is selected with the Ruler or Move tool and guides are shown | Delete, Snap, and Straighten for a straight guide. More adds Show guides | Beside the guide's handles |
| Clone source | The Clone Stamp's or Healing Brush's source disc was tapped | Aligned, Source ▾ (Reference layers, This layer), Flip Horizontal, Set Source. More adds Flip Vertical and Reset Offset | Beside the disc |
| Quick Mask | Quick Mask is on | "Quick Mask" · Invert, Fill, Clear, Refine ▾, Save as Selection Layer, all icons │ Exit | Bottom edge |
| Selection Layer | A Selection Layer is being edited | "Editing *name*" · Load, Invert │ Return to Artwork | Bottom edge |
| Layer mask | A layer's mask is being edited | "Editing *layer* mask" · Invert, Enable (an eye toggle), Apply Mask │ Edit Content | Bottom edge |
| Selection | A selection exists and a selection tool or Move is active, or a command such as Select All just made it | Transform, Copy ▾, Fill, Clear, Adjust ▾, Mask ▾ │ Invert, Refine ▾ │ Deselect. More adds Clear Outside Selection, Crop Canvas to Selection and, while Move is active, Leave Copy | Beside the selection |

- **Precedence:** a crop, transform or placement, then a polygon under construction, then a tapped source disc, then a selected guide, then a mode, then the selection.
- **Clone source bar:** a tap on the Clone Stamp's or Healing Brush's source disc shows it, and another tap or a change of tool closes it. Like every bar beside an object it hides during any canvas contact, including painting, and returns afterwards. Its items are those tools' Tool Options, with Flip Vertical and Reset Offset in More; Source ▾ chooses what retouching copies, independently of Wand and Fill. The Spot Healing Brush has no disc and no bar: its Tool Options hold only the source choices.
- **Modes** (Quick Mask, Selection Layer and layer-mask editing) have no object to sit beside, so they use the bottom edge with a label, their actions and an accented exit. Their actions use the selection bar's icons; Load and Apply Mask keep their words, and the exits read as words because they are not plain Cancel or Apply. They show under every tool, including the painting tools these modes choose. Their exits keep every edit; there is no Apply.
  - Quick Mask's Invert, Fill and Clear act on the working mask and stay in the mode. Refine ▾ is the selection bar's menu.
  - A Selection Layer's Invert (`InvertSelectionLayer`) inverts its stored coverage and stays in the mode; Load (`LoadSelectionLayer`) makes it the selection and returns to the artwork.
  - Enable (`LayerMaskEnabled`) is an eye toggle, on while the mask applies. Apply Mask (`ApplyLayerMask`) is unavailable, with a reason, on groups, effect layers and disabled masks. Edit Content (`EditLayerContent`) returns to the layer's pixels.
  - More adds the mode's Layer menu: the Quick Mask menu, the Selection Layer's menu or the mask's menu.
- **Guide bar:** it anchors to the bounds of the guide's handles and keeps clear of them. A Move click that misses every guide deselects it, and the selected guide is highlighted under Move as under Ruler. On a straight guide, Straighten (Straighten Image to Guide) opens the Crop tool turned level with the guide.

- **Selection bar visibility:**
  - Hidden under painting tools and while editing a mask, Quick Mask or a Selection Layer.
  - Undo and Redo that restore a selection do not bring it back.
  - A tool change ends the visibility that a selection command started.
- **Bottom-edge placement:** inverted, tonal and painted selections use the bottom edge.
- **Tiles:** the bar is a strip of Small toolbar tiles, whatever tile size the toolbars use, like a standalone toolbar without its grip: 36 logical pixels tall with no padding, 2-pixel gaps, the toolbar's divider (a short centred line in an 8-pixel slot, as between column groups), the tile radius, 16-pixel icons and the toolbar's selected background. Icon buttons and icon menus are full-height tiles. Anything with words, such as a radio like the transform modes, a value dropdown, Load or a worded exit, is the 26-pixel panel control height with the control radius and 5 pixels clear on every side, like the workspace switcher pills; a radio keeps its joined segments with 8-pixel text padding. The command bar follows the same rule. The caption of a mode bar starts 12 pixels in.
- **Compact items:** an item with `icon_only` is one square tile showing its icon alone; a menu item carries the toolbar's tool-group corner triangle instead of an arrow. Names are in tooltips, accessibility labels and More. Transform modes keep their icons and words, and dropdowns that show a value (the modes on a narrow work area, Warp's grid and the crop choices) keep their caption and arrow. An item with `separated` follows a divider: the selection bar separates what uses the selection from what changes it, the transform bar separates its modes from the rest, and icon exits (✕, ✓, Deselect) follow a divider; worded exits such as Exit, Edit Content or Return to Artwork do not.
- **Accent:** Apply and Finish are drawn in the accent color.
- **Dropdowns:** a choice that is not segmented, such as the crop ratio, opens its items from the bar. Where the work area is narrower than 600 logical pixels the transform modes become a dropdown too.
- **Menu items:** an item can carry a menu. It opens from the bar as a dropdown, and in More it is a submenu.
  - **Copy ▾:** Copy Selection to New Layer (the primary command) and Cut Selection to New Layer, then Copy, Copy Merged and Cut; see [copy and paste](clipboard.md).
  - **Refine ▾:** Grow…, Shrink…, Feather… (the primary command), Border…, Smooth…, then Transform Outline. The first five open the [Refine dialog](#refine-dialog).
  - **Adjust ▾:** the Filter menu's categories, including Fill. An adjustment attaches to the editing layer, so it changes only that layer; fills and textures become layers of their own. Either way the new filter takes the selection as its mask and consumes it, in one undo step. A locked or ineligible editing layer gets a standalone filter instead.
  - **Mask ▾:** Mask: reveal selection (the primary command) and Mask: hide selection on the editing layer, Quick Mask, then Save as Selection Layer, Load Selection ▸ and Replace Selection Layer from Current Selection ▸ when Selection Layers exist.
  - **Grid ▾** (Warp): the 3 × 3, 4 × 4 and 5 × 5 presets, the three splits and Reset Grid. The button shows the current cells.
- **More:** lists the items that did not fit, then the context's further commands, then the context's own menu (the Select menu for selections, the Layer menu for modes), then the bar toggle. Each command appears once: the context menu leaves out every action on the bar or in its item menus, and any submenu or section that leaves empty. Escape closes an open menu before cancelling the canvas edit.
- **Copy Selection to New Layer** captures the placed layer and its mask into an
  unlocked layer, including selected pixels outside the canvas. The copy keeps
  opacity and blending, leaves clipping, and consumes the selection; Reselect
  restores it. Copying a locked source or an object layer is allowed. Cutting
  requires an unlocked paint target because it also erases the source.
- **Crop:** Crop Canvas to Selection, in More, crops the canvas to the bounds of the selection's coverage, as metadata: pixels outside stay on their layers and reappear when the canvas grows. It is disabled, with a reason, for an inverted selection.
- **Moving selected pixels:** a Move drag over a selection keeps the Selection context; the bar hides during the contact and returns beside the moved selection. Leave Copy, in More and Move's Tool Options, is the Move toggle described in [Selections](selections.md#moving-selected-pixels).
- **Not on the bar:** Canvas Size…, Image Size…, the Rotate and Flip Image commands, Trim and Reveal All (Image; see [image commands](image-commands.md)), Layer › New › New Dodge & Burn Layer, Filter › Frequency Separation…, Discard Paint Edits, the merges (Merge Down, Merge Group, Merge Visible, Stamp Visible and Flatten Image) and Image › Blending's Perceptual and Linear Light Blending have no bar item; menus and command search reach them.

## Placement

- **Measure and place:** Android, Apple, GTK, Web and Windows report intrinsic control widths through `MeasureCanvasBar` and apply `WorkspaceUpdate.canvas_bar`. Rust resolves viewport, work area, obstacles and protected handle geometry. The native reveal timer sends `RevealCanvasBar` with its captured context and hold; hidden camera motion does no bar placement work.
- **Near object:**
  - The bar goes below the object, clear of every handle, including the rotate handle after a vertical flip. Failing that, above it.
  - It is clamped to the free work area, clear of the HUD and floating panels.
- **Bottom edge:** used when the object is off-screen, covers more than 60% of the work area, or the work area is narrower than 600 logical pixels.
- **Stable in Zen:** placement uses the non-Zen layout, so the bar does not jump when chrome reveals.

## Behavior

- **Panel layer:** the bar is a glass surface in the panel layer: above floating panels, below drawers, the header and menus. It follows the transparency setting and stays visible in Zen. Menus opened from it stay opaque.
- **Hiding:**
  - A bar beside an object hides while a canvas contact is in progress and while the camera moves. Bottom-edge bars stay put.
  - Every bar hides while a floating panel group is dragged.
  - It returns 180 ms after input settles, at its new place.
  - The session decides: `canvas_bar_hold()` changes whenever the bar must hide and is odd while it must stay hidden. Hosts read it after input and changes, so no state is published at pen-down, and keep only the reappear timer.
- **Input:** taps on the bar are chrome contacts and never paint. Labels, gaps and divider slots own their non-action area and do not activate adjacent controls.
- **Focus:** its controls do not take keyboard focus, and it never opens a window of its own. Losing window focus leaves an open transform intact.
- **Availability:** item availability holds its previous value while the canvas is busy, as Tool Options does. Polygon construction commands follow the path live. While queued edits such as a fill wait to land, an unavailable Transform reads "Wait for the current edit".
- **Toggle:** **View → Show canvas action bar** is a workspace layout preference. While it is off, crops, transforms, placements and polygons keep their completion items at the bottom edge; mode, guide and selection bars hide.
- **Escape** does one thing per press: it cancels a gesture, else closes a popup, else closes drawers, else dismisses what the bar edits (deselects an object or guide, hides the Clone source bar, or leaves Quick Mask, Selection Layer or layer-mask editing) or runs an enabled Escape binding such as Cancel, and only then closes open columns. Title-bar editing, customization and Settings keep Escape from the bar.

## Transform modes

- **Scale:** scale, rotate and move with the box handles. Ctrl-dragging an edge skews about the opposite edge.
- **Keep proportions** (`TransformUniform`): a lock beside Scale, shown only in Scale, that keeps proportions on every handle drag and typed size. It stays on or off across modes and transforms; whole-layer and image placements turn it on.
- **Distort:** each corner moves independently and each edge moves both of its corners. **Perspective**, or Shift, mirrors a corner drag onto its neighbour so opposite sides stay symmetric.
- **Warp:** a mesh of curved patches over the content.
  - Drag a point to bend the mesh around it. Pressing a point shows its tangent handles, which shape the curves leaving it. Shift-click, or **Select Points** and tap, selects points to move together. Dragging elsewhere inside moves the whole mesh.
  - **Grid ▾** offers 3 × 3 (the default), 4 × 4 and 5 × 5 cells. A bent grid can only change to a preset that contains every existing line. **Reset Grid** replaces its bends with a straight grid; it keeps the outer transform.
  - **Split Vertically**, **Split Horizontally** and **Split Crosswise** preview lines under the pointer and insert them on release without changing the shape. A grid supports up to 32 cells per direction. Escape cancels a pending split.
- **Switching modes keeps the geometry:**
  - Returning to Scale from a perspective quad keeps it under a bounding-box frame.
  - A parallelogram folds back into position, scale, rotation and skew exactly.
  - Warp keeps the current outer transform around its mesh. Leaving Warp keeps every control point exactly; Scale or Distort then act on its hull.
- **Position anchor:** the compact nine-dot chooser beside X and Y selects the point whose absolute document coordinates they show. Choosing a point changes only the readout; typing X or Y moves that point exactly. The position controls share one labeled group. Transform modes use the same joined radio buttons as other mode bars, with rounded outer corners and square interior joins.
- **Pivot:** drag the crosshair to set the centre for numeric scale, rotation, flips and quarter turns without moving the artwork. Handle drags keep their opposite anchor; Alt uses the pivot.
- **Snap:** off by default. Move and transform handles can align to the canvas edges and centre, visible layer or group bounds, and rulers. Moved layers and groups containing them are excluded. Clipped layers are not separate targets; an eligible containing group includes their clipping. Guides appear during the drag; numeric entry stays exact.
- **Arrow keys** move by one document pixel, or ten with Shift, regardless of view zoom or rotation. Focused text fields keep their arrows. Holding an arrow in Move is one undo step, ending at key-up or loss of focus; Escape cancels it. Within Transform, nudges stay part of the open transform.
- **Transform Again**, in Edit, repeats the last applied layer transform on the current eligible targets as one undo step, resampling a paint layer's current pixels once more. Selected images repeat the last image transform of the same drawing; Undo makes it unavailable. Warp bends and pixel-selection edits leave the previous repeat unchanged. It has no default shortcut and clears when the drawing is replaced.
- **Reset** returns to Scale and the geometry the transform started with. It is a command only, not on the bar or in Tool Options, because Cancel already discards the transform.
- **Whole layers:** Apply on one paint layer resamples its current pixels once, in the background with Cancel; exact flips and quarter turns keep the samples. Several layers and groups move by whole pixels only, including hidden paint, in one undo step. Locked descendants, generators and Selection Layers refuse the whole operation; Warp requires one paint layer. Object layers transform their images instead ([object layers](image-objects.md)).
- **Changing tools:** accepts the transform once, then activates the requested tool after Apply succeeds. Another tool choice during Apply replaces that request. Temporary panning keeps the transform open. Cancel and Esc discard the preview, pending Apply and requested tool together; a late result cannot change the drawing. Apply stays unavailable while pending; changing the transform cancels the old job and keeps the new preview open.
- **Masks:** a linked mask moves and resamples with its owner once; an unlinked mask stays in place, including within selected groups. Copy Mask keeps the mask's document position and linkage when pasted, and linking or unlinking never moves the mask.
- **Applying a distorted pixel selection:** a soft or painted selection cannot follow a perspective map as metadata, so Apply first resamples its coverage on the GPU.
  - The transform stays open, and Apply reads "Applying the transform" until the coverage returns; the result is one undo step.
  - Cancel discards the pending coverage, and any further edit to the transform supersedes it.
- **Interpolation:** Nearest neighbor, Bilinear, Bicubic or Lanczos, in More and Tool Options.
  - Until one is chosen, Scale resamples bilinearly and Distort bicubically.
  - A chosen filter stays for later pixel transforms in the session. Whole-layer transforms reopen with their saved filter.
  - Previews draw a moving Bicubic or Lanczos transform bilinearly; the still preview and Apply use the chosen filter.
- **Touch:** a finger inside the box or on a handle manipulates the transform; elsewhere it navigates.

## Transform Outline

**Transform Outline** (`TransformSelectionOutline`, in Refine ▾ and the Select menu) moves the selection instead of the pixels.
- The box is the selection's exact bounds, or the canvas for an inverted selection, whose selected area is everything outside its shape.
- It previews through the selection display, so the marching ants move while the pixels stay. Apply commits one `SetSelection` with the new placement; soft coverage is shared, not resampled.
- A selection's placement is affine metadata, so only Scale is offered, with Keep proportions and no mode choice. Distort, Warp and Interpolation are left out of the bar, More and Tool Options, and are disabled with a reason in menus and search.
- It is unavailable while editing Quick Mask, a Selection Layer or a mask.
- Dragging it does no pixel work, and moving a pixel selection's outline reuses its uploaded coverage. `LAYER_PACING_TRANSFORM_MODE=outline LAYER_PACING_BRUSH=Transform` with GTK `native_frame_pacing` measures the drag.

## Refine dialog

Grow…, Shrink…, Feather…, Border… and Smooth… open one dialog, over the current selection, Quick Mask or the Selection Layer being edited. Its title, value label and range come from `layer_tools.selection_resize` (`kind`, `title`, `label`, `radius`, `numeric`); hosts send `resize_radius`, `apply_resize` and `cancel_resize`.
- **Live preview:** while the value moves, the canvas shows a preview computed around the selection, at display resolution when the exact result would not fit a frame; the document, history, bar and thumbnails stay unchanged. Once the value rests, or on Apply, the exact result becomes one undo step and later exact results amend it, so Apply leaves one undo step and Cancel withdraws it. Apply waits for the exact result of the last value. The [selection tools](selection-tools.md) guide describes the jobs.
- **Operations:** Grow and Shrink up to 128 px; Feather up to 100 px; Border (grow r, minus shrink r) up to 128 px; Smooth (grow r, shrink 2r, grow r: a close, then an open) up to 64 px. Smooth's shrink treats pixels beyond the canvas as selected, so a selection keeps the canvas edges it touches.
- **Hosts** present it with the same one-value dialog as [Frequency Separation](../internals/documents.md#retouching-layers), whose `layer_tools.frequency_separation` view has the same fields without `kind` and whose actions are `radius`, `apply` and `cancel` in `frequency_separation` actions.
- **GTK:** `PreviewDialog` (`apps/layer-linux/src/preview_dialog.rs`), an `adw::AlertDialog` presented as a bottom sheet, whose value field is rebuilt from the published control. The window is not dimmed while it is open, so the preview above it stays visible. Phone panels stay between the bars, at least 360 logical pixels wide when the work area permits, with a visible unfilled slider track.
- **Apple:** `CanvasPreviewPanel` in `SelectionControls.swift`, which presents Refine and Frequency Separation, a panel-colored squircle in the workspace, never a sheet. `CanvasFloorLayer` in `CanvasNotice.swift` stacks it at the bottom centre of the work area, 360 pt at most, above the status strip or a bar along the bottom edge, and keeps its place while that bar hides during a canvas contact; the notice sits above it. Its buttons never take focus, and its `NumberControl` is keyed on `kind`.
- **Timing:** GTK `native_frame_pacing` with `LAYER_PACING_BRUSH=Refine` (and `LAYER_PACING_WORKSPACE=photo24` for the 24 MP canvas) feathers a rectangle selection over half the document, sweeps the value between 2 and 58 px once per display frame for six seconds, and adds the values sent and previews drawn to its report.

## Crop

The Crop tool (C; Shift+C in the GIMP keys) is in the Tools toolbar of the Photo workspace and in Image. It is a canvas operation like a transform: until it is applied or cancelled, commands that edit the document are unavailable with the reason "Apply or cancel the crop first", and Tool Options shows every crop command, including those in More, with the frame's width, height and Straighten angle.

- **Frame:** it starts as the whole canvas. Its eight handles drag immediately with every device; a finger on a handle drags it, and a finger elsewhere navigates. The mouse or pen inside the frame moves it. Shift keeps the frame's proportions and Alt resizes about its centre.
- **Ratio ▾:** a ratio fits the largest frame of that shape in the canvas, in the frame's current orientation. Original is the canvas's own ratio. Swap Orientation turns landscape into portrait and back.
- **Fit Content:** sets the frame, upright and with a free ratio, to the bounds of the visible pixels, including pixels hidden beyond the canvas, so Apply trims transparent edges or grows the canvas to show them. On a large drawing the frame moves once the bounds are found.
- **Beyond the canvas:** a frame dragged past the canvas adds canvas, which is transparent.
- **Shield:** outside the frame the canvas is dimmed; where the frame reaches past the canvas the transparency checkerboard shows. Pixels hidden beyond the canvas are not shown. The guides and handles are drawn over it.
- **Overlay ▾:** Thirds (the default), Grid, Diagonal or Golden Ratio guides. O cycles them while the Crop tool is active; elsewhere O keeps its own binding.
- **Straighten:** it arms one line. Draw along something that should be level or upright (Shift snaps to 15°); the frame turns to match and shrinks to the largest frame of its shape inside the turned image. The angle can also be typed in Tool Options, up to 45° either way.
- **Apply** (Enter) is one undo step, on locked layers too. The view keeps the image still.
  - Without a turn, only metadata changes: pixels outside the frame stay on their layers, hidden, and reappear when the canvas grows.
  - With a turn, paint layers and their masks are resampled bicubically into a frame that holds the whole turned layer, so hidden corners are kept. A photo layer with nothing painted on it keeps the photo's own color and depth, gaining transparency at the turned edges; one with paint on it, or a CMYK photo, is resampled with its paint into ordinary paint. Object layers turn their images, and the selection, Selection Layers and guides turn with the image.
  - **Delete Cropped Paint Pixels** (off by default) drops the tiles outside the frame and erases the rest of the edge tiles, so nothing hidden remains on paint layers. A photo layer keeps only the photo samples inside the frame. Masks keep their coverage in the edge tiles, and object layers keep their whole images; rasterize one to trim it.
  - A crop that would exceed the drawing's tile or memory limits is refused before anything changes; the reason suggests Delete Cropped Pixels.
- **Cancel** (Escape), Undo and switching tools close the crop and leave the drawing as it was. Losing window focus rolls back only a handle drag in progress.

## Implementation

- **Shared model:** `crates/layer-ui/src/canvas_bar.rs` holds the context derivation, items, `CanvasBarEdit` validation, fitting, placement and the More menu. Transform geometry and modes live in `crates/layer-ui/src/operation.rs`, and the crop frame, its constraints and Straighten in `crates/layer-ui/src/crop.rs`. Applying a crop builds one `CanvasGeometryPlan` in `crates/layer-core/src/canvas_geometry.rs`. The crop bar takes its items from Tool Options, less Cancel and Apply; the transform bar takes the modes, the mode's own controls, Flip Horizontal and Snap from them.
- **Mode items:** a plan item can show a command as a plain button with its own label (Exit, Return to Artwork, Edit Content, Disable/Enable), so the same command reads differently on different bars. The bar's context changes with the edited layer, the selected guide and the tool.
- **Menu items:** `CanvasBarItem.menu` names a `CanvasBarMenu` (`copy`, `adjust`, `mask`, `refine`, `warp_grid`).
  - The item's `option` stays its primary command, so a host that ignores `menu` still has a working button. Adjust and Grid have no primary command; their `option` is an empty, non-segmented choice whose id is the menu id, which opens the same menu.
  - `canvas_bar_choice_menu(context, id)` serves the menu with every action wrapped in `CanvasBarEdit`, and `CanvasBarMenu::icon` names its icon.
  - A bar edit is accepted when its action is on the current bar or anywhere in one of its item menus.
- **Disabled items** carry the command's `disabled_reason`, steady during a contact like `enabled`. GTK shows it as the item's tooltip; Web and Windows show it as the item's hover tooltip and reveal the same tooltip when a disabled item is tapped with any device.
- **GTK host:** `apps/layer-linux/src/canvas_bar.rs` is a `DockSurface` slot. A menu item is a `gtk::MenuButton` built like a dropdown choice, showing its menu's icon and label, whose popover `populate_canvas_bar_choice` fills; it never takes focus, and a disabled primary command disables it with its reason as the tooltip.
- **Apple host:** `apps/layer-apple/Shared/Editor/CanvasBar.swift` is a glass SwiftUI row inside the `WorkspacePanels` stack, above floating groups and collapsed columns and below drawers. It sizes itself from the Small tile `style` and `panel_metrics` (`BarMetrics`), reuses the Tool Options `ToolOptionField` and `toolOptionSize` builders with captions, draws `separated` items after a `ToolbarDivider`, applies the published placement, and opens More as the shared editor menu from `canvas_bar_menu`. An `icon_only` menu item is a tile with its icon and the `ToolGroupMarker` corner triangle; a menu showing a value has its icon, label and an arrow. Both open `canvas_bar_choice_menu` in the same editor menu. The serial owner reads `capy_apple_canvas_bar_hold` after each canvas pointer batch and frame; `CanvasBarPresence` keeps controls mounted while hidden, removes their glass registration and sends the captured context and even hold through `RevealCanvasBar` after `canvas_bar_reappear_ms`. Published placement makes the bar visible again. A disabled item shows its published `disabled_reason` on hover and when tapped or clicked. Labels, gaps and divider slots use nonfocusable, accessibility-hidden `ControlInput` views at their exact allocations. Adjacent gap and divider allocations can share one native view; they never cover child controls or change the measured bar width. Empty contacts dispatch no command, and the controls keep their native input and geometry.
- **Narrow windows:** when docks leave the work area too narrow for the bar with its first item, the bar uses the bottom edge across the window width, so it never shows More alone while the window has room.
- **Tests:**
  - shared: `crates/layer-ui/src/canvas_bar_tests.rs`, `selection_refine_tests.rs` and `crop_tests.rs`, with GPU oracles for Border and Smooth in `crates/layer-render-wgpu/src/selection_option_tests.rs`, the crop's geometry plans in `crates/layer-core/src/canvas_geometry_tests.rs`, its pixels in `crates/layer-render-wgpu/tests/canvas_geometry.rs` (a straightened crop against a CPU rotation, Delete Cropped Pixels, a straightened photo) and the shield in `crates/layer-render-wgpu/src/crop_overlay_tests.rs`;
  - GTK native, in `apps/layer-linux/src/crop_tests.rs`: `native_crop_ratio_handle_and_apply_with_the_mouse`, `…_with_a_finger` and `…_with_the_pen` (run with `--tablet`), `native_crop_straighten_by_drawing_a_line` and `native_crop_deleting_cropped_pixels_leaves_nothing_to_reveal`;
  - GTK native, in `apps/layer-linux/src/canvas_bar_tests.rs`: `native_canvas_bar_input`, `native_canvas_bar_polygon_input`, `native_canvas_bar_distorts_a_pixel_selection`, `native_canvas_bar_finger_moves_a_transform`, `native_canvas_bar_warps_a_selection` and `native_canvas_bar_selection_menus` (Copy ▾ › Copy Selection to New Layer, More › Clear Outside Selection and Adjust ▾ › Curves with mouse, finger and pen; run both with `--tablet`), `native_canvas_bar_refine` (Refine ▾ › Feather… with a slider drag, Apply and Undo, and Refine ▾ › Transform Outline with a handle drag and Apply, with mouse, finger and pen; run with `--tablet`), `native_phone_refine_panel` (phone panel bounds, header, trough contrast and Cancel; run with `--native-storage` at 412 × 891 and 891 × 412 in both themes), `native_delete_clears_pixels_unless_a_guide_is_selected`, `native_move_drags_selected_pixels` (Move over a selection with mouse, finger and pen, with and without Leave Copy and with Alt, checking the pixels and one-step Undo; run with `--tablet`), `native_canvas_bar_modes` (Quick Mask → Invert → Exit, Selection Layer → Invert → Return to Artwork and layer mask → Disable → Edit Content with mouse and finger, and a notice above the bottom-edge bar) and `native_canvas_bar_guide` (select a guide with the Ruler tool, then Delete, with mouse, finger and pen; run with `--tablet`); Copy ▾ with mouse and finger is in `native_clipboard_copy_paste_round_trips`; the Clone source bar is in `apps/layer-linux/src/clone_tests.rs` (`native_clone_alt_click_stroke_disc_and_bar_with_the_mouse`, `native_clone_disc_drags_and_taps_with_a_finger` and `native_clone_side_button_disc_and_strokes_with_the_pen`, run with `--tablet`), with the Healing Brush and Spot Healing Brush in `native_heal_stroke_with_the_mouse`, `native_heal_stroke_with_the_pen`, `native_spot_heal_with_the_mouse` and `native_spot_heal_with_the_pen` (the pen journeys with `--tablet`);
  - Apple: `EditorLaunchTests/testCanvasActionBar` on macOS and a physical iPad covers the 36-point strip, overflow into More, the Copy, Adjust, Mask and Refine menus, Refine ▾ › Feather… with a step and Apply, Refine ▾ › Transform Outline with Apply, the 26-point mode radio, Keep proportions in Scale only, Interpolation in More, bending a Warp edge node with Grid ▾ and Reset from command search, Cancel/Apply history, the toggle, Zen and placement beside a selection; the ABI test `native/src/canvas_bar_tests.rs` covers stale edits, published disabled reasons, the selection menus and the contact hold.
