# Stamp brushes: desired end state

[Stamp brushes: research and design](../stamp-brush-research.md)

This is what the work delivers when it is finished, and how we will know. The
other streams explain why each part is designed as it is.

## What a painter gets

1. **Their brushes, on every host.** Drop a Clip Studio, Procreate, Photoshop or
   Krita brush file, a pack, or a ZIP of them on Capy, or open one from the
   system's share sheet or Files app. Each pack becomes a Tool Set in its own
   order. Imported brushes look and feel like the originals: size, spacing, tip,
   texture, dynamics, colour, blending and mixing. What Capy approximates or can't
   import is listed in the brush's About section, and the import's message line
   says how many brushes it touched. Importing the same file twice makes no
   duplicates.
2. **Full speed at real sizes.** Every stamp brush, built-in or imported, holds
   its tier's frame rate up to the guaranteed sizes in
   [`PERFORMANCE_TARGETS.md`](../../PERFORMANCE_TARGETS.md), on the tier canvas, in
   Linear and Perceptual documents. At Fit, the stroke previews at display
   resolution and nothing visibly changes when the pen lifts.
3. **Editing without fear.** Tapping the selected brush again opens Brush
   Settings, with a drawing pad that redraws your stroke as you move a slider.
   Each changed setting is marked and resets on its own; the editor has undo; Save
   Changes as New Brush keeps a version. Pen dynamics show on every setting that
   uses them, in the Tool panel too.
4. **Brushes that last.** Your own and imported brushes, their sets, their changes
   and their quick settings survive upgrades and downgrades by the
   [saved-state rules](../../ui/settings.md#saving-and-loading). A brush you tuned
   never changes under you when Capy updates. Export a brush, a set or every
   brush as one Capy brush file, and import it on another device to restore the
   same sets. Author and licence details travel with the brush.
5. **One engine.** Spray, Marker, Dual Texture and Airbrush run on the stamp
   engine, and Color Mixer and Wet Blender on its mixing path. No second
   implementation of either remains.

## How we will know

| Promise | Check |
| --- | --- |
| Imports map every setting as designed | Importer tests over a clear-licence set (CC0, MIT, Capy exports) that covers every edge case in [brush files](02-brush-files.md) |
| Imported brushes look like the originals | For 20 reference brushes per app, captures from the source app beside Capy strokes with the same input, reviewed by eye, with a numeric bound set from the first captures |
| Frame rate | The tier tables, measured on the reference devices with the official brush benchmark, for built-in and imported stamp brushes at the guaranteed sizes |
| Imports are honest and tidy | Import tests: importing the same file again adds nothing, skipped brushes are named with a reason, and a pack lands as one set in its order |
| Preview matches commit | An engine test comparing the display-resolution preview with the committed stroke at Fit, within a stated bound |
| Saved data survives | Released fixture checks, plus reading a brush library written by a newer build without losing it |
| Every host | The editor, import, export and brush management journeys on GTK, Web, Android, Apple and Windows, in light and dark themes |

## Not in scope

- Exporting to other apps' brush formats.
- Physical media (wet paint, watercolour flow), which stay in the contact engine.
- Krita's non-stamp engines, Procreate's 3D materials and Photoshop's bristle
  simulation.
- A brush store, cloud sync or accounts.
