# Brush Settings

[Workspace and UI](README.md) · [Toolbar components](toolbar-components.md) · [Tool bubbles](tool-bubbles.md)

Brush Settings holds every setting of the selected brush; the Tool panel shows
only its key settings.
Tapping the selected brush in Tool Set again, **Edit Brush…** at the end of the
Tool panel, in the brush's menu or in command search, or <kbd>F5</kbd> (on
desktop hosts; <kbd>F5</kbd> stays browser-reserved on Web) opens it,
as tool tiles open their drawer on a second press (`ToolSetView::tap`). Tool Set
marks a changed brush with a dot. Lists without Edit Brush,
such as the Tools panel, only choose. Every client has it.

Shared Rust owns the content: `brush_settings.rs` builds `BrushSettingsView` from
the same setting definitions as the Tool panel, so every setting a brush uses
appears in both. `session_brush_settings.rs` handles `BrushSettingsAction`.
Hosts lay out the view and forward slider drags through `ToolSettingContact`
(Down, Move, Up and Cancel, committing on release and restoring on cancel) and
discrete edits through `SetToolSetting` and `ResetToolSetting`.

With **Update last stroke** on, Size and Strength stay where the painter
left them. Continuing a drag after pen lift changes the next stroke.
A new drag can [redraw the last stroke](../internals/brushes.md#changes-during-a-stroke).

- **Frame.** Shared between the anchored Brush/Sculpt `ContentDrawer` (560 px
  wide at Small tiles, widening by scaled icon and padding deltas for larger
  opener tiles and clamped to the window, full usable height, anchored with its
  connector to the opener) and the non-modal floating window
  (`DialogIntent::canvas_panel(false)`, drawn at the Medium tile drawer's scale:
  596 px wide and up to 930 px tall within the window, with 39 px corners, a
  204 px sidebar of 54 px rows and no footer; `DrawerScale::floating_panel`
  drops it to the Small tile scale when the window's shorter side is under
  720 px, as on an 11-inch tablet). Edits apply live. The floating Brushes
  window opens through the **Brushes…** command. Both pages and both hosts share
  one [glass](panel-transparency.md) surface with no sidebar fill, no vertical
  divider and no line under the header, and their pages slide side by side on it; only the selected row is highlighted, and scrolled rows fade out under
  the top edge (`with_scroll_top_fade`). Tile-anchored Brush/Sculpt
  drawers scale with their opener tile (`DrawerScale`: `k = tile height / 36`),
  matching the opener's corner radius (`tile / 2`) with inner row corners at
  `drawer radius - padding`, header height `tile + 12` (header button hit area
  at least 44 px), sidebar rows at tile height, brush rows as tall as their
  full-width stroke preview at its 5:1 shape (`brush_library_row_height`) with
  the name in the stroke's bottom-right corner, the selected row's chevron
  centred at its right edge, and unchanged row text sizes while the Library
  header title scales with `k` (`DrawerMetrics::title`, `15 × k` rounded,
  unscaled at 15 px). One header spans the panel: on the Library page, the
  drawer title (**Brushes** for Brush and the floating window, **Blenders** for
  Sculpt's drawer) sits on the left lined up with the sidebar icons (or the
  first chip's text on narrow layouts) and shortens with an ellipsis before the
  right-hand tools; the search magnifier sits immediately left of `+` (New
  Brush, New Set, Import Brushes…, Back Up Brushes…), followed by `×` only when
  floating (tile drawers close from their opener or Escape, and phone sheets
  close by the grip, a swipe, an outside tap or Back).
  Tapping search opens the search field from the left over the title with `×`
  inside the right end of the field while `+` stays on the right, and closing
  search restores the title and focuses the search button; dragging the header,
  including over the title, still moves the floating window. On the
  Settings page, Back (`‹`), the eyebrow with change count over the brush name,
  Undo and Redo, the search magnifier, ⋮, and `×` only when floating sit in the
  header; tapping search expands the search field between Back
  and the right-side buttons. Keyboard type-to-search opens and feeds the same
  field on both pages. On the Brushes page, tapping the already-selected set opens its menu (Rename,
  Duplicate, Export… and Delete Set for own sets), matching long press and
  right-click, with inline rename in place on the set row; rows reorder without
  handles (plain drag with a mouse, hold-then-drag on touch and pen, stationary
  hold opens the row menu). A preview strip (`DrawerScale::brush_preview_height`,
  81 px in the floating window, 64 px unscaled) spans the panel under the
  header on the Settings page, with the quiet **Draw on the canvas to try** hint,
  whose arrow points at the canvas beside the panel, at the top left and the compact **Update last stroke** checkbox (or its status)
  at the bottom right of the strip (absent on the Brushes page);
  the section list sits below it on the left with the brush **Engine** (`brush_type`)
  label and quiet edit button pinned at the bottom of the sidebar, and the page
  sits on the right. Hovering (or touch-holding when unchanged) the Engine label
  shows a titled tooltip describing the current engine (`BrushType::about`), and
  its menu shows each engine's titled tooltip beside the menu on hover or
  touch-hold without choosing it. **Stamp, Procreate style** is a stamp that
  sets five stored keys together (`BrushSettingsAction::SetStampStyle`); a brush
  that sets only some of them shows as Stamp and keeps them. Choosing it leaves
  the brush its saved file would hold (`brush_recipes::in_style`), and the notice
  of an engine change names what goes.
- **Placement, dismissal and painting.** In an anchored drawer, the Library page
  uses `DrawerDismissal::OutsideContact` (the first canvas touch dismisses the
  drawer without painting) and the Settings page uses `DrawerDismissal::Explicit`
  (painting on the canvas works while the drawer stays open and clears panel
  undo focus so Undo targets the stroke; Escape still closes the drawer even
  after painting cleared focus, and so does a one-finger canvas tap while one
  finger doesn't draw). Set order is stored once in
  `ToolMemory::set_order` (seeded on load from legacy `family_layouts` and
  `layouts` without writing), and sets appear automatically wherever their
  brushes belong: mixed sets appear under each matching family and Paint places
  each own set under its dominant drawing tool. Choosing a brush in a mixed set
  activates its own tool. When detached as a floating
  window, the first time it opens in a workspace, with no remembered position,
  the panel centres on the visible canvas area and clamps inside the window's
  work area (falling back to below the header in small windows). It drags by its
  title bar inside the window and remembers its position per workspace
  (`DockLayout::brush_settings_position`). Painting on the canvas works while it
  is open, while strokes starting on the panel never paint the canvas. It follows
  the selected brush; when a non-brush tool is active it shrinks to its title bar
  with "Choose a brush to edit".
- **Name.** Clicking an own brush's name turns it into a field with the text
  selected (`BrushSettingsView::naming`): Enter saves, Esc cancels, clicking
  away saves, and the name rules (`UiSession::check_brush_name`) show under the
  field. Built-in names stay fixed; their tooltip says to duplicate the brush.
- **Sections.** Main, Stroke, Tip, Texture, Second tip, Material,
  Watercolor, Liquify, Blender, Color, Blending, Mixing, Smoothing and taper,
  and Dynamics (`BrushSettingsSection::Pen`, pressure icon), in that order.
  Each sidebar row, and each section pill in the narrow layout, shows a section
  icon (`BrushSettingsSection::icon`) before its label. Only sections the brush
  can use appear, and the chosen pill scrolls fully into view with a part of the
  next one. Every setting names its page where it is defined (`SettingHome`, which
  has no Main): Size, Size on screen and, below Hardness, Anti-aliasing are on
  Tip, and Strength leads Stroke. **Main** is the
  opening section and repeats rows of those pages (`main_page`): Size and
  Strength (which do not count as brush changes), Size on screen and
  Anti-aliasing where the brush can use them, and every eye-marked
  (`ToolMemory::panel`, seeded from `panel_defaults`) setting
  and choice (including Taper), with no More fold. It also has the tool's
  commands, a Reset
  action, and quiet source metadata (`OwnBrush::meta`) when present. Choosing a
  section shows its page (`BrushSettingsView::shown`). Change
  counts and search read the pages and leave out Main's copies, so each setting
  is counted and listed once. Search also finds rows by other apps' words
  (jitter, dual brush, wet edges, build-up, fall off, streamline, dry brush and
  more; `aliases` in `brush_settings.rs`), and lists the rows of a page above its
  pictures, whose names it leaves out.
- **Picture libraries.** Tip starts with Shape (Round, Image, Several images),
  the tip library and the order for several images; Round has no library. Second
  tip has the same library with None, which turns it off. Texture, on every stamp and ink brush and
  wherever another brush reads one, starts with the texture library: None
  (stamps and ink pens only, saved as `SavedBrushTexture::Off`), Paper in this drawing, the
  built-in papers, imported images and the textures of the built-in brushes. A
  brush's texture brings its Placement and Texture mode along
  (`ToolMemory::choose_texture`). A closed library (`brush_pictures.rs`) shows
  two rows, one on phones, led by the chosen pictures, the brush's own, Paper in
  this drawing, the recent ones and the most used; the order stays while pictures
  are chosen. **All tips** or **All textures** opens the library in place of the
  page, sorted by group and with a group filter, and + imports an image. At most `MAX_BRUSH_TIP_IMAGES` images
  make a tip. With several images in random order, a row under More for each
  image sets how often it is picked. The frequencies are saved with the images
  (`weights` in `SavedBrushTip::Images`). A list that is missing or can't be read
  means the brush's own frequencies, 100 % for most brushes.
- **Mode pictures.** The Mode menus of Texture and Second tip and the Pickup bar
  of Mixing show what each choice paints (`BrushModePicture`), drawn once on the
  owner's worker with the formulas the renderer's tests hold the shaders to
  (`GrainBlendMode::apply`, `SecondBrushJoin::combine`). Contact, Two colors and
  Pickup are approximations.
- **Color and Dynamics.** Color rows include a colour button for the second
  colour.
  The Dynamics page (`pen`) lists each input in use as a collapsible heading
  (`BrushSettingsAction::TogglePenInput`): inputs in use start folded with a
  muted summary of what they drive (such as "Brush size 99 %"), which ends after
  a whole value and counts the others ("+2"), and a chevron at the far right.
  Opening an input reveals its Curve menu (shared curve or one setting's own
  curve, `curve_menu`), its 200 × 200 curve over the range the brush reads (such
  as 250 to 1800 px/s, `curve_range`), Use shared curve under a setting's own
  curve, an amount from −100 to 100 % per setting it drives with its remove
  button centred at the right edge on the slider line, and Add a setting. An
  amount below zero drives the setting down; at zero its row stays until the
  brush changes. A setting with several rules for one input has a row and a
  curve for each, named by the range it covers, or by its dabs when it acts on
  some dabs only. Their ids count the rules in the brush's order (`size@speed`,
  `size@speed#2`, up to `RULE_PLACES`), and a saved edit of a place the brush no
  longer has does nothing. A rule that no input drives is Fixed change in the pen
  pop-up (`angle@fixed`, with Only when the pen leans as `angle@leaning`): Tip
  angle adds it, every other setting is multiplied by it, and any other kind is
  read only. Tip angle always shows it, Strength on a Contact texture, and other
  settings only where the brush has such a rule.
  An open input with no bindings or curve edits shows
  "Not used" in its heading, and folding it returns it to More inputs. Active
  search unfolds matching inputs without altering the user's fold state, which
  returns when search clears. A setting with its own curve reads "(own curve)"
  after its name, and resetting its amount resets its curve.
- **Dimmed rows.** A row that can't work with the brush's other settings is
  dimmed and inert, keeps its value and moves to the end of its page's fold
  (`BrushSettingRow::enabled`). Its tooltip names the cause and the way out,
  such as "Works when Texture mode is Contact" (`tool_settings::blocked`), for a
  mouse, a hovering pen and a held finger. Dropdowns stay above the fold, and so
  does a row that a pen input sets. It dims the same way in the Tool panel and
  on the settings bar (`ToolSettingDetails::disabled`).
- **Angle follows.** The menu sets one of Stroke direction, Pen tilt and Pen twist
  to 100 % and the others to 0 %. Their amounts stand under More unless they say
  more than the menu, and a brush that
  uses several reads "Direction, Tilt". The menu's older key `angle_follow` is
  still read, and the first new amount replaces it with the four it stood for
  (`spread_angle_follow`).
- **Rows that come and go.** Fade length shows once a setting follows Fade. Grows
  with brush size and Keep texture size when tilted show only on a brush that
  sets them (`tool_settings::Offers`); the saved value works either way. The
  settings only Procreate has (`tool_settings/words.rs`) show on Procreate style
  brushes and on a brush that sets them, and those brushes leave out the
  settings that do nothing for them. Each is a word of the
  [recipe](../reference/brush-recipe.md): its range, default and stored key come
  from the recipe table.
- **Variations.** Strength variation, Opacity variation and Texture strength
  variation edit the Random pen mapping of their setting (`flow@random`,
  `opacity@random`, `grain_depth@random`) in place, so other mappings, their
  order and curves stay. The pen pop-up drops Random for those settings, and
  for Size, Tip angle and Spacing keeps it only while it is in use. It ends with
  a link to the curve behind its amounts, or to the Dynamics page.
- **More.** Each page lists its basic rows and every row in use, in the order
  of `tool_settings::LAYOUT`; a quiet "More settings (n)" row with a chevron at
  its end, starting at the label column, opens the rest in place on that page
  until the editor closes, and then reads "Fewer settings"
  (`BrushSettingsView::more`, toggled by `BrushSettingsAction::More`). Texture
  has two, More on paint and edges and More on picture and position. Second tip
  has its Texture, with the same two inside, More on Blending, More on Taper and
  a More that names its tip. A closed one says how many of its settings are in
  use, and its tooltip names them.
  A row changes place only when its page opens again.
- **Form grid.** Each row starts with the eye column aligned with the label
  line (vertically centred on Taper's segmented control), then labels and
  dropdowns share one left edge, slider tracks start 36 px in from the label
  (sharing `GTK_TRACK_LEFT_INSET` with the Tool panel), values and
  dropdowns end at the form's right edge, and rows stand in the order of
  `tool_settings::LAYOUT`. Sliders, dropdowns, switches, colours and the More
  row share one height and sit 12 px apart, so a page has one row pitch;
  headings have 24 px above and 12 px below.
- **Descriptions.** Every setting, choice and colour carries a one-line
  description, or the reason why it is dimmed
  (`ToolSettingDetails::description`, `BrushSettingsChoice::description`,
  `tool_settings::about`), shown as its row tooltip in Brush Settings and the Tool panel; sections, shape buttons, pen
  inputs and the Pen page's actions carry their own tooltips.
- **Stamp brushes.** Brushes on the stamp engine add Texture (Apply texture to,
  Texture mode, the Contact settings, scale, rotation, brightness, contrast and
  the switches), Tip gradation, Stroke start in Angle follows, and
  Blending's blend mode, Overlap (Build up, Glaze, Maximum, Gradual) and
  Threshold. Choices and switches are stored as their option's number
  with the brush's other settings.
- **Second tip.** Every stamp brush has a Second tip page: the mode menu, the
  second tip's image well, then its rows. The menu lists every mode and turns
  off, with a reason, the ones the brush can't use: every stamp uses Off and the
  twelve ways to join a second brush. Two colors is for wet stamps that paint
  color and don't have a second brush as well. On a layer or selection mask the
  brush paints with its first tip alone and only Off is usable. Off dims the
  well and rows and keeps every value. The second tip has the same settings
  as the first, except those the recipe table marks `main_only`. Each is read from
  and written to the second tip through the first tip's definition
  (`tool_settings::SECOND_TIP_SETTINGS` is derived from the table and pairs the
  `second_` id with the setting's own). A second tip works in the style of its
  brush. Its responses keep their own curves and never follow the shared one; on
  a Procreate brush its own pressure curve is Second tip in Pressure's Curve
  menu. Two colors uses only the image and
  Mode strength. A stored mode the brush can't use shows
  as Off, with the stored value unchanged.
- **Edges and pressure.** Every stamp brush has Wet edge (Blending); it is a main
  control of Tea and Coffee Gouache Wash, and it dims while the brush mixes
  without laying paint. Its stored key is `wet_edge_strength`; brushes imported
  from Procreate keep `wet_edge` and `burnt_edge`, which follow Procreate's
  curves, and show both.
  Pressure smoothing is a basic row on brushes using the ordered input filter
  and sits under More on every other brush.
- **Pickup.** Mixing starts with the choice whether each part of the tip picks up
  its own color or the whole tip one mixed color (saved as `mix_as_one`). One
  color dims Transparency, Blur, Covering power and Average pickup; the brush
  and its recipe keep their values, and `BrushWetMix::in_effect` leaves them out
  of the stroke.
- **Color mixing.** Mixing offers a four-button icon radio bar — Pigment
  (Kubelka–Munk), Oklab, Linear light and Gamma-encoded RGB — with each button's
  full name in its tooltip, a reset dot when changed from the brush's default,
  and a one-line help note under the bar (`BrushSettingsChoice::note`) describing
  the selected mode. The same four-button bar and reset dot appear in the Tool
  panel (`ToolPanelRow::Segmented`) for Smudge brushes other than
  Dither and stamps with wet mixing active; Brush Settings also keeps it on
  painting stamps. Watercolor uses its own wash mixing and hides this control.
  Mixing stamps, Smudge, Hessle, Slaidburn, Blending Stump, Tissue, Chamois, Blending
  Knife and the Textured, Watercolor, Soft, Grainy, Natural, Bristle, Painterly
  and Comb Blenders default to Pigment; the other blenders default to Oklab.
- **Changes.** A setting that differs from the brush's default has a dot after
  its label; its tooltip gives the default and clicking it, or double-clicking
  the label, resets the setting. Sections with changes carry the dot in the
  list, and the title gives the count. Reset All Changes returns the brush to
  its default.
- **Row menu.** Right-click or long-press a row for Reset to Default (when
  changed), Show in or Hide from Tool Panel (where the eye applies) and Pen
  Dynamics… (where the pen drives it); each row's items come from
  `BrushSettingRow::menu`.
- **Tool panel.** Where Brush Settings exists, the Tool panel shows Size,
  Strength and the brush's primary settings (`UiState::tool_panel_settings`),
  each with up to two pen input glyphs, then "+n", and the pen's band. As in
  Clip Studio Paint, a row that can follow the pen but has no dynamics shows the
  faint pen instead; the glyphs or the pen open the same pop-up as in Brush
  Settings (`ToolSettingDetails::dynamics`). A footer follows with Edit Brush… at the right, marked with a dot while the brush
  has changes (`UiState::brush_changed`), and, once it has changes, Reset before it
  (`tool_action_label`; command search keeps Reset Brush), which works with the
  editor closed (`ToolActionRow::Brush` hides its disabled
  commands). The eye on each other row and on Taper shows that control in Main
  and the Tool panel too, per brush, saved as `ToolMemory::panel`; one eye covers
  the Taper type and its lengths (`tool_settings::panel_item`); rows
  always in the Tool panel show a dimmed eye. The bubble's ring keeps its own
  `ring_defaults` list, edited from the bubble. Both start from the brush's entry
  in `tool_settings/profiles.rs`, which every new preset needs, and
  `every_brush_follows_the_rules_for_the_settings_bar_and_the_tool_panel` checks.
- **Two tips.** On the settings bar and in the Tool panel a slider moves both tips
  and keeps the difference between them; in Brush Settings it moves the first tip
  only (`UiSession::setting_edits`). Second tip settings without a place in
  `LAYOUT`, such as Opacity and Anti-aliasing, stay as they are. Second tip settings start with ② in rows and
  are spelled out in tooltips and commands.
- **Size on screen.** While it is on, the brush keeps the size it has at 100%
  zoom, so Size counts screen pixels. The engine sizes the brush once, at
  pen-down (`BrushSnapshot::resized`), and a screen icon replaces `px` beside the
  number (`NumericControl::on_screen`). The option has no effect on vector layers.
- **Anti-aliasing.** None, Weak, Medium or Strong (`DabStyle::edge_softening`):
  None draws whole pixels, and each level after Weak widens the soft edge inside
  the size or reads a picture tip from a softer copy. The numbers are fitted to
  Clip Studio Paint's levels. Ink that builds up and imported Procreate brushes
  can use only None and Weak, so the others are dimmed. A soft second tip keeps
  its own edge at None.
- **Pen dynamics.** After a setting's label, glyphs name the pen inputs that
  drive it (pressure, tilt, twist, speed, direction, random, fade), up to three
  and then "+n", and a lighter band on the slider's track shows the range the
  pen sweeps. Sliders whose range crosses zero, here and in the pop-up, fill from
  zero. In the editor the button has a 24 px tall hover box with wider
  side padding (`EDITOR_PEN_HEIGHT`, `EDITOR_PEN_PAD_X`) while keeping the
  14 px glyphs, row height and slider touch area unchanged. The glyphs, or a
  faint pen where there are none, open a pop-up with
  an amount for Pressure, Tilt, Speed and Random. Each amount is stored like
  any other setting, as `<setting>@<input>`, so changes are marked, reset with
  their setting and saved with the brush. Loading drops setting names this
  build doesn't know, one at a time, instead of the whole tool memory. In the
  editor, what else a setting does with an input stands below its amounts under
  More settings, one group per input (`BrushSettingRow::pen`, from `PenWords`): its
  own curve, a delay, where tilt starts, a switch. The setting's reset covers
  them. A tilt start without a value of its own shows the one on the Dynamics
  page, and its × returns to that one (`BrushSettingsView::use_shared`). A
  pencil's Point shape… opens the same pop-up from a button
  (`BrushSettingRow::only_opens`): a Tilt menu picks which of the three tilts its
  five sliders set, and is not saved.
- **Every word has a control.** `every_word_of_a_brush_file_can_be_set_in_the_editor`
  rebuilds a brush from a plain one for each engine and word of the recipe table,
  on the first and the second tip, using only the editor's settings. A word without a control fails unless the
  table says why (`no_control`), and so does a reason that no longer holds.
- **Own brushes.** The header's ⋮ menu holds Duplicate and Save Changes as New
  Brush; Rename Brush…, Update Default (once changed) and Delete for own
  brushes; then Reset All Changes.
  Right-click or long-press a brush in Tool Set for its menu
  (`UiSession::brush_menu`, `BrushSettingsAction::Menu`): Edit Brush…,
  Duplicate, Save Changes as New Brush and Reset once it has changes, and
  Rename… and Delete for own brushes. Reset and Delete act on that brush and
  keep the chosen one; the others choose it and open the editor. Duplicate and
  Save Changes as New Brush place the copy right after its original
  (`OwnBrush::original`), choose it, open its name field and scroll Tool Set to
  it; the editor's Undo removes the copy again.
  `ToolMemory::brushes` saves each own brush as a name, its built-in base and a
  [recipe](../reference/brush-recipe.md) that says how it paints
  (`OwnBrush::recipe`), so a new copy shows no changes. A brush saved by an older
  build has settings on top of its base instead; `OwnBrush::converted` reads them
  as a recipe, and the brush's next change writes it. Update Default puts the
  brush's changes into the recipe and leaves its other rules and images alone;
  Undo restores both. Tool Set lists own brushes after the
  built-in brushes of their base's set, with a preview drawn from the brush
  (`brush_swatch`). Every brush preview, built-in or own, draws one sample
  stroke (`BrushPreview`): Procreate's wave and pressure swell across a
  1600 × 320 canvas at the brush's preview size, which brushes
  imported from Procreate keep in their recipe and others take from their default size,
  kept within 16–100 px. `swatch_stroke` takes the canvas, so parity renders
  draw the same stroke on Procreate's 1060 × 324 canvas
  (`PROCREATE_PREVIEW_CANVAS`). Toolbar tiles, tool slots and bubbles hold built-in
  brushes only; a tool slot shows an own brush as its base. Deleting returns
  the remembered tools and sets to the base brush, and the notice's Undo puts
  the brush back.
- **Own sets.** A set sits under the tool most of its drawing brushes use, or the
  one chosen with Tool in its menu (`OwnSet::show_under`). Its brushes
  paint the same either way.
- **Libraries.** Every set is in one library. The first, Capy Library, always
  exists and holds every set without an entry in `ToolMemory::set_libraries`;
  with no other library, nothing about libraries is shown. `ResolvedLibrary`
  answers which sets and brushes exist and where, and every change is a
  `BrushLibraryOp` that returns its undo step. Undo and Redo walk these steps
  and the drawing's in the order they were made.
- **Undo and focus.** Undo and Redo in the header step through this brush's
  changes made in the editor; a slider drag is one step and choosing another
  brush starts a new history. Undo, Redo and Esc shortcuts follow focus
  (`BrushSettingsAction::Focus`): after interacting with the panel, Ctrl+Z
  undoes brush edits and Esc closes the panel; after painting on the canvas,
  Ctrl+Z takes back what was done last, a stroke or a change to the library,
  and canvas shortcuts work normally.
- **Narrow windows and phones.** Below 560 px of free width, the sidebar becomes
  a sideways-scrolling chip row inside the panel and Engine moves to the end of
  Main on Settings, while search expands in the header on both pages.
  Phones present a narrow sheet at the Medium phone drawer scale (about 45%
  height in portrait, narrow side sheet in landscape) so the canvas stays
  drawable beside or above it, and switching between Library and Settings keeps
  the same drawer open.
- **Preview strip.** The strip under the title bar has a soft tint of the
  panel and no border. It renders the brush rows' sample stroke
  (`swatch_stroke`) in the rows' ink, or in its own colors for a brush that
  previews in color, at the brush's preview size through the brush preview
  renderer (`brush_pad_stamp` / `request_brush_stamp`), on a canvas as
  tall as the rows' and shaped like the strip area reported with `PadSize`, so
  the stroke spans that area, redrawing whenever a
  setting changes, and hosts the **Draw on the canvas to try** hint at top left
  and the compact **Update last stroke** checkbox (or its status beside the box)
  at bottom right (falling back to a compact checkbox row only when the strip is
  hidden on short sheets or on phones while updating the last stroke).
  `PadSize` also reports where that text sits, and the stroke keeps 2 px clear
  of it: moved up or down at full size when that clears it, otherwise flattened
  into the band between the two texts, still full width. Wet paint renders in
  colour over the theme's switch-track shade on the left half (the button ink at
  switch-track opacity, so it sits on the glass like a switch track), where the
  hint takes the theme's text colour (`brush_pad_ground`); other brushes tint
  with the brush colour, or neutral ink for brushes that only shape or move
  paint.

In `layer-ui`,
`update_default_makes_an_own_brush_keep_its_changes_and_undo_returns_them`,
`reset_brush_ends_the_tool_panel_and_resets_with_brush_settings_closed`,
`a_brush_settings_page_leads_main_with_size_and_strength_in_the_designed_order`,
`brush_settings_menu_offers_what_built_in_and_own_brushes_allow`,
`floating_brush_settings_places_drags_persists_per_workspace_and_adapts_to_narrow_phone_and_non_brush_tools`,
`undo_escape_f5_and_canvas_shortcuts_follow_focus_with_floating_brush_settings`,
`a_page_lists_basic_and_used_rows_and_names_the_rest_on_its_more_line`,
`settings_that_cannot_work_wait_under_a_fold_with_their_reason`,
`a_setting_nobody_needs_shows_only_on_a_brush_that_sets_it`,
`every_setting_on_main_or_in_the_tool_panel_lives_on_one_other_page`,
`the_engine_list_turns_the_procreate_style_on_and_off_and_a_mix_stays_a_stamp`,
`undo_and_the_reset_arrow_bring_a_brush_back_from_the_procreate_style`,
`a_setting_resets_with_everything_its_pen_pop_up_holds`,
`the_tool_set_brush_menu_offers_what_each_brush_allows_and_acts_on_that_brush`,
`duplicating_names_the_copy_in_place_beside_its_original_and_undo_removes_it`,
`renaming_in_place_belongs_to_own_brushes_and_ends_with_the_brush`,
`every_row_choice_and_colour_in_brush_settings_carries_its_description`, and
`every_shown_brush_settings_row_changes_engine_output_across_all_presets` cover
the shared rules.
