# Brush Settings

[Workspace and UI](README.md) · [Toolbar components](toolbar-components.md) · [Tool bubbles](tool-bubbles.md)

Brush Settings holds every setting of the selected brush; the Tool panel shows
only its key settings.
Double-tapping a brush in Tool Set, **Edit Brush…** at the end of the Tool panel
or in command search, or <kbd>F5</kbd> opens it. A single tap only chooses the
brush, so lists that reuse Tool Set rows, such as drawers and toolbar
variations, never open it by surprise. It is on GTK; other hosts keep the Tool panel until
they present it.

Shared Rust owns the content: `brush_settings.rs` builds `BrushSettingsView` from
the same setting definitions as the Tool panel, so every setting a brush uses
appears in both. `session_brush_settings.rs` handles `BrushSettingsAction`.
Hosts lay out the view and forward edits as the ordinary `SetToolSetting` and
`ResetToolSetting` actions.

- **Sections.** Tip, Stroke, Texture, Material, Bristles, Blender, Mixing,
  Watercolor, Liquify, Blending, and Smoothing and taper, in that order. Only
  sections the brush uses appear. Search matches setting and section names across
  every section.
- **Stamp brushes.** Brushes on the stamp engine add Texture (Apply texture to,
  Texture mode, scale, rotation, brightness, contrast, how it grows and turns,
  and three switches), Tip gradation and Angle from first direction, and
  Blending's blend mode, Overlap (Build up, Glaze, Maximum, Gradual), Threshold
  and Smooth edges. Choices and switches are stored as their option's number
  with the brush's other settings.
- **Changes.** A setting that differs from the brush's default has a dot after
  its label; its tooltip gives the default and clicking it resets the setting.
  Sections with changes carry the dot in the list, and the title gives the count.
  Reset All Changes returns the brush to its default.
- **Tool panel.** Where Brush Settings exists, the Tool panel shows Size,
  Strength and the brush's primary settings (`UiState::tool_panel_settings`).
  The eye on each other row shows that setting in the Tool panel too, per brush,
  saved as `ToolMemory::panel`. Hosts without Brush Settings keep every setting
  in the Tool panel. The bubble's ring keeps its own list, edited from the bubble.
- **Pen dynamics.** After a setting's label, glyphs name the pen inputs that
  drive it (pressure, tilt, twist, speed, direction, random, fade), up to three
  and then "+n", and a lighter band on the slider shows the range the pen
  sweeps. The glyphs, or a faint pen where there are none, open a pop-up with
  an amount for Pressure, Tilt, Speed and Random. Each amount is stored like
  any other setting, as `<setting>@<input>`, so changes are marked, reset with
  their setting and saved with the brush. Loading drops setting names this
  build doesn't know, one at a time, instead of the whole tool memory.
- **Own brushes.** The header's ⋮ menu has Duplicate Brush, Save as New Brush
  (once the brush has changes) and, for an own brush, Rename Brush… and Delete
  Brush. `ToolMemory::brushes` saves each own brush as its built-in base, a name
  and its own baseline settings; its defaults are the base's with those settings
  applied, so a new copy shows no changes. Tool Set lists own brushes after the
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
- **Narrow windows.** When the two panes don't fit, or on a phone, the editor
  shows the section list first and a section's settings with Back.
- **Pad.** The strip above the settings draws a sample stroke with a loop and a
  pressure swell until you draw your own; it redraws whenever a setting changes.
  The pad uses the brush preview renderer (`request_brush_stamp`) at up to
  `MAX_BRUSH_PAD_DABS` dabs, tinted with the brush color, or gray for brushes
  that only shape or move paint.

`native_brush_settings_editor` walks opening, the pad, pen dynamics, Undo, a
change and its reset, the Tool panel eye, Blending's choices, search and closing, in
light and dark themes; `native_brush_settings_phone` opens Edit Brush from
the phone Tool settings tile and checks the single-pane page (`--native-storage`,
`LAYER_MOTION_VIEWPORT=412x891`); `native_own_brushes` duplicates a
brush from the ⋮ menu, paints with the copy, renames it, deletes it and undoes
the delete; `native_own_brushes_restart` (`--native-storage`) checks that an own
brush, its settings and its Tool panel rows survive quitting and reopening.
