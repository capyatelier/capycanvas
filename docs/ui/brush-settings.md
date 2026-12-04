# Brush Settings

[Workspace and UI](README.md) · [Toolbar components](toolbar-components.md) · [Tool bubbles](tool-bubbles.md)

Brush Settings holds every setting of the selected brush; the Tool panel shows
only its key settings.
Tapping the selected brush in Tool Set again, **Edit Brush…** at the end of the
Tool panel or in command search, or <kbd>F5</kbd> opens it, as tool tiles open
their drawer on a second press (`ToolSetView::tap`). Tool Set marks a changed
brush with a dot. Lists without Edit Brush,
such as the Tools panel, only choose. It is on GTK; other hosts keep the Tool
panel until they present it.

Shared Rust owns the content: `brush_settings.rs` builds `BrushSettingsView` from
the same setting definitions as the Tool panel, so every setting a brush uses
appears in both. `session_brush_settings.rs` handles `BrushSettingsAction`.
Hosts lay out the view and forward edits as the ordinary `SetToolSetting` and
`ResetToolSetting` actions.

- **Frame.** One header spans the dialog: a small "Brush Settings" eyebrow
  with the change count over the brush name, Type (`brush_type`), then Undo and Redo, icon buttons
  for Duplicate and, on own brushes, Delete (`BrushSettingsView::actions`), the
  ⋮ menu, and × (Done when the editor is a phone page). The pad spans the
  dialog under the header; the section list with search sits below it on the
  left and the page on the right.
- **Sections.** Tip, Stroke, Texture, Material, Bristles, Watercolor, Liquify,
  Blending, Blender, Mixing, and Smoothing and taper, in that order. Only
  sections the brush uses appear. Choosing one shows its page
  (`BrushSettingsView::shown` holds that section) under Size and Strength,
  which are pinned above every page (`pinned`) and belong to no section.
  Search shows matching setting and section names from every section under
  their headings.
- **Tip, Color and Pen.** Tip starts with Shape (Round, Image, Several
  images), the image well (`tip_well`) whose + imports an image, and the order
  for several images. Color rows include a colour button for the second colour.
  The Pen page (`pen`) has a heading per input in use with its curve, an amount
  and a remove button per setting it drives, Add a setting, and a More inputs
  line.
- **More.** Each page lists its basic rows and every row in use; a "More" line
  at its end names the rest (`BrushSettingsView::more`) and opens them in place
  on that page until the editor closes (`BrushSettingsAction::More`).
- **Form grid.** Each row starts with the eye column, then labels, tracks and
  dropdowns share one left edge, values and dropdowns end at the form's right
  edge, and switches follow a section's sliders.
- **Stamp brushes.** Brushes on the stamp engine add Texture (Apply texture to,
  Texture mode, scale, rotation, brightness, contrast, how it grows and turns,
  and three switches), Tip gradation and Angle from first direction, and
  Blending's blend mode, Overlap (Build up, Glaze, Maximum, Gradual), Threshold
  and Smooth edges. Choices and switches are stored as their option's number
  with the brush's other settings.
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
  each with up to two pen input glyphs, then "+n", and the pen's band,
  then a footer with Edit Brush… and, once the brush has changes, Reset
  (`tool_action_label`; command search keeps Reset Brush), which works with the
  editor closed (`ToolActionRow::Brush` hides its disabled
  commands). The eye on each other row shows that setting in the Tool panel
  too, per brush, saved as `ToolMemory::panel`; rows always in the Tool panel
  show a dimmed eye. Hosts without Brush Settings keep every setting in the
  Tool panel. The bubble's ring keeps its own list, edited from the bubble.
- **Pen dynamics.** After a setting's label, glyphs name the pen inputs that
  drive it (pressure, tilt, twist, speed, direction, random, fade), up to three
  and then "+n", and a lighter band on the slider's track shows the range the
  pen sweeps. The glyphs, or a faint pen where there are none, open a pop-up with
  an amount for Pressure, Tilt, Speed and Random. Each amount is stored like
  any other setting, as `<setting>@<input>`, so changes are marked, reset with
  their setting and saved with the brush. Loading drops setting names this
  build doesn't know, one at a time, instead of the whole tool memory.
- **Own brushes.** The header's ⋮ menu has Save Changes as New Brush and, for an
  own brush, Update Default (both once the brush has changes); Rename Brush… for
  an own brush; then Reset All Changes.
  `ToolMemory::brushes` saves each own brush as its built-in base, a name
  and its own baseline settings; its defaults are the base's with those settings
  applied, so a new copy shows no changes. Update Default moves the brush's
  changes into that baseline; Undo restores both. Tool Set lists own brushes after the
  built-in brushes of their base's set, with a preview drawn from the brush
  (`brush_swatch`). Toolbar tiles, tool slots and bubbles hold built-in
  brushes only; a tool slot shows an own brush as its base. Deleting returns
  the remembered tools and sets to the base brush, and the notice's Undo puts
  the brush back.
- **Undo.** Undo and Redo in the header step through this brush's changes
  made in the editor; a slider drag is one step and choosing another brush
  starts a new history. While the editor is open the Undo and Redo shortcuts
  do the same, even from a focused slider, and other shortcuts wait; the GTK
  dialog forwards its keys to the session because dialogs limit events to
  their own controllers.
- **Narrow windows.** When the two panes don't fit, or on a phone, the editor is
  one page: the pad, search, the sections as a sideways-scrolling chip row, then
  the rows.
- **Pad.** The card above the settings draws a sample S with a pressure swell
  until you draw your own, inks while the pen is down and redraws whenever a
  setting changes. It shows canvas pixels at true size, scaled down only for tips
  taller than 45% of the pad, from the size and scale the host reports with
  `PadSize`. The pad uses the brush preview renderer (`request_brush_stamp`) at
  up to `MAX_BRUSH_PAD_DABS` dabs, magnifying a longer stroke instead of cutting
  it, tinted with the brush color, or gray for brushes that only shape or move
  paint.

`native_brush_settings_editor` walks opening by tapping the selected brush, the
frame and form grid, the pinned rows, page switching, the More line, tip images
and their order, a Pen curve edit and More inputs, the second colour, Type with
its notice and Undo, the pad, pen dynamics, a change and its reset, the Tool Set
dot, the row menu, the Tool panel glyphs, eye and footer, Blending's choices,
search, the narrow chip row and closing, in light and dark themes;
`native_brush_settings_phone` opens Edit Brush from the phone Tool settings tile
and checks the chip row (`--native-storage`, `LAYER_MOTION_VIEWPORT=412x891`);
`native_own_brushes` duplicates a brush from the header, paints with the copy,
renames it from the ⋮ menu, deletes it and undoes the delete; `native_own_brushes_restart` (`--native-storage`) checks that an own
brush, its settings and its Tool panel rows survive quitting and reopening.
The editor journey opens the shipped Paint workspace first; the session's
starting layout gives the Tool panel less room. In `layer-ui`,
`update_default_makes_an_own_brush_keep_its_changes_and_undo_returns_them`
covers Update Default,
`reset_brush_ends_the_tool_panel_and_resets_with_brush_settings_closed` covers
Reset Brush with the editor closed,
`a_brush_settings_page_shows_size_and_strength_above_one_section_in_the_designed_order`
covers pages and section order, and
`brush_settings_header_and_menu_offer_what_built_in_and_own_brushes_allow` covers
the header and ⋮ menu, and
`a_page_lists_basic_and_used_rows_and_names_the_rest_on_its_more_line` covers
the More line.
