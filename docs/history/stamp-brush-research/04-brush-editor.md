# Brush editor and brush management

[Stamp brushes: research and design](../stamp-brush-research.md)

The editor is the existing Tool panel at full depth, not a new kind of window. The
Tool panel stays the quick view: Size, Strength, Smoothing and the settings each
brush chooses to show. Brush Settings shows the same shared form with every
section and a drawing pad. Hosts already render the shared form, so new settings
appear on every host without host code.

## Principles

- **Familiar.** The tip comes first, as in Clip Studio, Photoshop and Krita. Clip
  Studio's eye column chooses the Tool panel's settings, and a Pen section in the
  style of Procreate attaches pressure and tilt. Search also finds settings by
  other apps' names: gap, grain, brush density, dual brush.
- **Simple first.** Each section shows its basic rows and every row the brush
  uses. A "More" line at the end of a section names the rest and opens them in
  place. There is no global switch, and nothing in use is hidden.
- **No new chrome.** No buttons are added to panel headers or footers. Editing
  opens by tapping the selected brush again, as with tool tiles. New and Import
  live in a + menu, where Palettes keeps them. Everything else is in the brush's
  context menu.

## Layout

- A pad strip on top. A new stroke replaces the last, so there is no Sample or
  Clear button, and changing a setting redraws your last stroke. It opens on a
  sample with a loop and a pressure swell, with "Draw here to try the brush" until
  the first stroke.
- Sections on the left with search; settings on the right. Section order: Tip,
  Stroke, Texture, Second tip, Color, Blending, Mixing, Smoothing & taper, Pen,
  About. Other brush types add Material, Bristles, Watercolor or Liquify.
- Header actions: Undo, Redo, Duplicate, Export, and Delete (Hide for built-in
  brushes) as icon buttons with tooltips beside Done. A ⋮ menu holds Save Changes
  as New Brush, Reset All Changes, Update Default (own brushes), Rename and Pin to
  Recent.
- A row's context menu: Pen Dynamics…, Reset to Default, Show in Tool Panel or
  Hide from Tool Panel.
- On phones, a full-height sheet: the pad strip on top, sections as a scrolling
  chip row, and the rows below.

## Opening the editor

Tap the selected brush again, choose Edit Brush… in the brush's menu or at the end
of the Tool panel form, or press F5.

## Pen dynamics

- **Which settings.** Every slider whose value can change from dab to dab, about
  20: size, strength, opacity, hardness, roundness, angle, spacing, scatter,
  count, texture depth, second-tip size and scatter, colour jitter and second
  colour, and the mixing amounts. Per-stroke settings (texture scale, blend mode,
  edges) and choices can't follow the pen. Dynamics are evaluated per dab on the
  CPU, so any per-dab value costs nothing extra.
- **Showing them.** A muted glyph per input after the setting's label: pressure is
  an arrow pressing onto a line, tilt a slanted stroke, twist a turning arrow,
  speed motion lines, direction an arrowhead, random a die, fade shrinking bars.
  Glyphs appear in that fixed order, up to three in Brush Settings and two in the
  Tool panel, then "+n", with every input named in the tooltip. A lighter band on
  the slider track shows the range the pen sweeps. Nothing is added to the margin.
- **Adding them.** In Brush Settings, a setting without dynamics shows a faint pen
  with a plus after its name; it opens the dynamics pop-up. The Tool panel shows
  dynamics but never the add icon, and has no preference to hide them.
- **Pen section.** A heading per input with its curve, then plain rows with an
  amount slider and a remove button, "Add a setting", and a "More inputs" line
  for unused inputs. One line says that the brush's curve reads pressure after
  the app's pressure curve and smoothing, and that taper shapes the ends last.

## Defaults and your changes

One rule covers every brush: each brush has its author's default, your changes
are kept and marked, and Reset returns to the default. The author is Capy for
built-in brushes, the file for imported ones, and you for your own.

- **Seeing changes.** A changed setting has a dot after its label. Its tooltip
  shows the default ("Default: 60%"), and clicking the dot resets that setting.
  Sections with changes have a dot in the section list, the brush has one in the
  Tool Set list and in the Tool panel, and the title says "3 changes".
- **Undoing changes.** One setting: click its dot or double-click its label. All:
  Reset All Changes in the ⋮ menu, or Reset at the end of the Tool panel form.
- **Keeping a version.** Save Changes as New Brush makes your own brush from the
  current settings and returns the original to its default. On your own brushes,
  Update Default makes the current settings the new default.
- **No Lock.** Clip Studio's Lock makes changes temporary, and its users confuse
  it with auto-saving. The dot and Reset give the same safety.
- **No changing a built-in or imported default.** That avoids a second "original
  default" level.

| Coming from | What they're used to | How it maps |
| --- | --- | --- |
| Clip Studio | Edits save to the tool; Reset to default; Save as default; Lock | The same auto-save and Reset. Save as default is Update Default on your own brushes, or Save Changes as New Brush elsewhere. No Lock. |
| Procreate | Edits save to the brush; Reset brush in About; Duplicate | The same, with per-setting dots |
| Photoshop | Presets never change; New Brush Preset from the current settings | Brushes keep changes, the dots show what changed, and Reset returns the preset. Save Changes as New Brush is New Brush Preset. |

## Brush management

- A + chip after the Tool Set chips holds New Brush, New Set and Import Brushes…,
  as the palette chooser does.
- A set chip's menu: rename, delete, reorder. Drag a brush onto a chip to move it;
  hold Alt to copy.
- Swipe a brush left for Duplicate, Export and Delete (Hide for built-ins), as in
  Layers.
- Recent and pins; Ctrl or Shift selection, or hold one and tap others on touch,
  with the menu acting on all selected brushes.
- Import from + › Import Brushes…, File › Import, by dropping files on the
  window, or from the system's open and share flows. A pack becomes a set and a
  single brush goes to an Imported set; [end to end](06-end-to-end.md#getting-brushes-in)
  has the rules for duplicates and the import report.
- Export a brush, a set, several selected brushes or every set as one file in
  Capy's brush format. Export to other apps' formats is not planned.
- Command search finds brushes and sets by name, so large packs need no separate
  search field.

## Texture across sizes and poses

These are Texture rows plus the Tilt input in the Pen section; nothing needs a
separate mode. Rows that only apply to per-dab texture appear when Apply to is
"Each dab".

| Procreate | Brush Settings |
| --- | --- |
| Grain: Texturized or Moving | Texture › Apply to (Whole stroke, Each dab), and Moves with brush |
| Zoom: Cropped to Follow Size | Texture › Grows with brush size, 0–100%; 0% is Clip Studio and Photoshop's fixed scale |
| Rotation: Follow Stroke | Texture › Turns with stroke, −100% to 100% |
| Depth with pressure, minimum and jitter | Texture › Depth with pen dynamics; each input's amount sets the minimum |
| Offset jitter | Texture › New texture position each stroke |
| Tilt trigger angle, size and opacity | Pen › Tilt: the curve's start is the trigger angle |
| Tilt size compression | Texture › Keep texture size when tilted |
| Tilt gradation | Tip › Tilt gradation |
| Shape input style (azimuth, barrel roll) | Tip › Angle follows: pen tilt or pen twist |

Brushes with several tip images can also pick the next image by pressure, tilt or
direction, as Krita's image pipes do.

## Combining two brushes

A combined brush is one brush with a second tip: a full stamp stream with its own
image, size, spacing, scatter and dynamics, merged into the main tip by a Combine
mode. Colour, blending and mixing belong to the brush as a whole. This matches
Clip Studio's 2-brush shape, Photoshop's Dual Brush and Krita's masking brush.

- **Combining.** Combine With… in a brush's menu, then pick the other brush, or
  select two brushes and choose Combine Brushes, as in Procreate. The result is a
  new brush named "Main + Other". Combine starts at Multiply, so the second tip
  textures the first; Add both gives Procreate's union.
- **Editing.** A Main tip | Second tip switch sits above the sections. Tip, Stroke
  and Texture edit the chosen tip, and their headings say which. Every other
  section applies to the whole brush.
- **Second tip section.** On or off, Combine mode, Colors from (main or second
  tip), and Replace from Brush…, Swap Tips and Split into Two Brushes.
- **Limits.** Two tips at most. A brush that already has a second tip can't be
  combined again.

## Familiarity check

| Part | Clip Studio 5.1 | Procreate 5.4 | Photoshop 2026 | Capy |
| --- | --- | --- | --- | --- |
| Brush list | Groups with sample strokes | Sets with stroke previews, Recent first | Folders with previews, Recent | Set chips with Recent first, brushes with stroke previews |
| Quick settings | Settings chosen by eye toggles; Reset and Lock | Size and opacity sidebar | Options bar | Size, Strength, Smoothing, then the eye-toggled settings; Edit Brush… and Reset at the end |
| Opening the editor | Wrench button | Tap the selected brush again | F5 or a panel button | Tap the selected brush again; brush menu; F5 |
| Layout | Preview on top, categories left | Attributes, settings, pad | Sections left, preview below | Pad strip on top, sections left |
| Section order | Size, ink, colour jitter, anti-aliasing, tip, spray, stroke, texture, 2-brush, watercolor edge, correction, start and end | Stroke path, stabilization, taper, shape, grain, rendering, wet mix, colour, dynamics, pencil, properties | Tip shape, shape dynamics, scattering, texture, dual brush, colour dynamics, transfer, pose | Tip, Stroke, Texture, Second tip, Color, Blending, Mixing, Smoothing & taper, Pen, About |
| Dynamics | A button on every dynamic row | Tap the value; an Apple Pencil section | A control menu under each jitter | Glyphs on dynamic rows; Pen section by input |
| Saving edits | Saved at once; Lock makes them temporary | Saved at once | Never saved to the preset | Saved at once with a changed mark |
| Undo in the editor | None | None | None | Undo and Redo in the header |

## Sections by brush type

One editor covers every Capy brush. The brush type decides which sections show,
through the family rules that choose the Tool panel's promoted controls today;
those rules seed each brush's eye toggles. Changing type keeps the shared settings
and lists what was dropped.

## What it takes

| Part | Where | Notes |
| --- | --- | --- |
| New settings and sections | Shared Rust (`BrushSnapshot`, tool settings form) | Rows get a basic level, an in-use test, a stable group ID and search synonyms |
| Per-brush quick settings | Shared Rust | The eye toggles edit each brush's existing bubble ring list, which the Tool panel shows in full and a bubble shows up to six of ([end to end](06-end-to-end.md#keeping-brushes)) |
| Pen dynamics | Shared Rust over `BrushMapping` | Existing sensors, targets and curves, plus fade in steps, initial direction, per-stroke random, a maximum above 100%, and count and texture targets |
| Brush management | Shared Rust and the workspace store | Author default, per-setting changed state, Duplicate, Save Changes as New Brush, Update Default, sets, Recent, pins, hide and show built-ins, multi-select, editor undo history |
| Brush Settings frame, sections and search | GTK first, then Web, then the native hosts | A floating panel using the existing panel chrome |
| Image well, dynamics pop-up, pad strip | Hosts and renderer | The pad is a small private document drawn by the real engine |
| Import report | Shared Rust | Imported, approximated and unsupported settings listed in About |
