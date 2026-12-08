# PSD import and export

[Developer guide](README.md)

Plan for PSD and PSB import and export in the release that ships the drawing
gallery (Drawings). Delete it when the work lands, after moving its lasting rules
into [open and import](../ui/open-and-import.md), the
[package contract](../reference/capy-package.md) and the export guide. The research
behind it is in [PSD import compatibility](../history/psd-import-compatibility-research.md)
and [PSD import and layer styles](../history/psd-and-layer-styles-research.md).

## Scope

**This release:** PSD and PSB import into Drawings, PSD and PSB export, the import
report and layer notes, and importing many files at once. Clip Studio `.clip`
import only once PSD import and export meet the release bar below.

**Later releases:** Import Folder… with folders as stacks, skipping files already
imported, exporting several drawings at once, an automatic look check, layer
styles (composited effects), editable text, and the other model gaps.

**Release bar.** An illustrator can open a layered PSD, fix one layer, export a PSD
and have a colleague keep editing it. Layers, groups, visibility, order, masks,
clipping, opacity, blend modes, transparency, color and depth come across.
Every loss is named, in the import report or in the export dialog.

## Behaviour

**Where imports land**
- **Import… in Drawings** (several files allowed) and **files dropped on Drawings** write a new drawing at once, at the top level or in the open stack, under the next free name.
- **File ▸ Open…, a drop on the canvas or the tabs, and Open With or Share** open the PSD unsaved. It is written to Drawings on the first edit, Save, or going back to Drawings. Closing it untouched writes nothing.
- **The first Save** of such a drawing shows a notice saying where it went and that the PSD is unchanged, with **Export PSD…**, which suggests a new file name.
- **Import Image as Layer…** with a PSD places its saved image as an image layer. Without one it refuses: “Open Photoshop files as a drawing, or drop them on Drawings to import them.”
- **A PSD is never edited in place.**

**The import report** has two groups:
- **Not imported:** the picture changes. Layer styles by name, Blend If, knockout, Transparency Shapes Layer off, Fill in the eight special modes, Dissolve, Darker Color and Lighter Color (with the mode used instead), text without stored pixels, adjustments Capy can't evaluate, and unrecognized layer data with no pixels. A final muted line counts file data with no layer: layer comps, paths, slices, notes, samplers, timeline, spot channels, labels, pixel and position locks, linked layers.
- **Converted:** kept in another form. Text, smart objects, unsupported shapes, vector masks, mask density and feather, 3D, video and frames are saved as pixels. Clipped adjustments, fill layers used as clip bases and Pass Through groups Photoshop draws as Normal are grouped to match. Fill opacity in normal modes is combined into Opacity. Artboards become groups. Profiles, CMYK and Lab convert to the nearest working space (“colors may shift”). Curves, Hue/Saturation and legacy Brightness/Contrast are close matches.

**How it shows**
- **One file:** the drawing opens. If anything was listed, the report opens over it; otherwise a notice says “Imported “Name” with all layers.”
- **Rows:** each row opens to layer names, with fonts for text. Tapping a name selects the layer. Hidden layers are listed and marked hidden.
- **The Saved PSD image row** appears when the file has real saved pixels, not a placeholder. It offers **Compare**, which shows the saved image over the canvas at full resolution with a bar to go back, and **Use Flattened Image**, which replaces the layers with it as one undoable change. There is no automatic “looks the same” verdict.
- **Clear Notes** removes the layer marks. The report stays reachable from the drawing and from its menu in Drawings.
- **Several files** import one at a time in the background, with progress and Cancel, and end with one summary. Its rows are With changes, With all layers, Couldn't import (with reasons) and Not drawings or images, and they add up to the files given. System files are skipped silently. Each drawing keeps its own report, shown once the first time it opens, without Compare.

**Layer notes:** layers with Not imported items show the import mark on their
thumbnail. Properties shows one line, with Import Report… and Dismiss. Where
Properties is folded behind the Layers drawer footer, the footer's second line
shows it. The mark has the accessible label “Import notes”.

**Export:** Photoshop (PSD) is a format in Export image, for standard and HDR
drawings.
- **The dialog:** its Size, Color and Comparison pages hide for PSD. **Changes in PSD** lists what is merged, saved as pixels or blends differently, or says “Everything is kept as layers.”
- **Depth:** 16-bit float is written as 32-bit float.
- **PSB:** used above 30,000 pixels on a side or an estimated 2 GB. The choice is made before the save dialog opens, so the right extension is offered.
- **Layers are baked where needed:** filters Photoshop lacks, vector layers, image layers (including content off the canvas), Paper layers and wet paint each become a pixel layer in their own place. A baked filter over the layers below becomes a pixel layer of the result, and the layers it replaces are hidden in an editable group, so their colors don't count twice.
- **Export Again** compares the affected layers with the last export, shows new losses before writing, and never replaces the previous file with a failed one.

## Mapping

| Source | Drawing |
| --- | --- |
| Pixel layers, groups, Pass Through, opacity, 24 blend modes, masks, clipping onto layers and groups | The same. Content outside the canvas is kept |
| 8- and 16-bit RGB or Gray | Perceptual documents of the same depth. 16-bit samples are stored 0–65535 |
| 32-bit | Float, Linear light |
| Adobe RGB, sRGB, Display P3, ProPhoto, no profile | The same working space; RGB with no profile is sRGB |
| Other RGB profiles, CMYK and Lab with a profile | Converted. CMYK without a profile is not imported, as Capy's [color policy](../ui/color-management.md) requires |
| Adjustment layers | The Capy filter of the same kind, with converted settings |
| An adjustment clipped to a run | Isolated groups: the base and the members below it, then the adjustment, with later members clipped to the outer group |
| Pass Through with Fill below 100%, styles, Blend If, or as a clip base holding an adjustment | An isolated group |
| Fill layer as a clip base | Wrapped in an isolated group |
| Text, smart objects, 3D, video | The stored pixels. A smart object's filter mask is mixed in from the file's `FEid` data |
| Shapes with solid fill and centered stroke | Vector layers; other shapes become pixels |
| Vector mask, density, feather | Painted into the layer mask |
| Bitmap, Indexed, Duotone, Multichannel | One layer from the saved image |
| Guides, alpha channels, resolution, transparency and full locks, XMP, EXIF | Guides, saved selections, the same values |

## Code

| Path | Content |
| --- | --- |
| `crates/psd-format` | A copy of the PSD and PSB parts of [`craft-psd`](https://github.com/storytold/craft-libs/tree/045a899254c1b3e1dea563784073f74c5bf6e9e4/crates/psd) at `045a8992`, MIT OR Apache-2.0. Leave out the brush, action, swatch, gradient, pattern-library and animation readers. Keep the copied files as close to upstream as the build allows, so later upstream fixes can be diffed in. Give the manifest explicit dependencies, bring the tests and the `craft-testkit` parts they use, and meet Capy's lints. Record the revision in [third-party notices](../../THIRD_PARTY_NOTICES.md). |
| `crates/layer-psd` | Import: file to `Document` plus `ImportReport`. Export: a captured drawing plus its baked layers to file, plus `ExportReport`. Adapted from PhotoCraft's `crates/io` at `4a67487a6` (`psd_import.rs`, `blocks.rs`, `adjust_map.rs`, `effects_map.rs`, `smart_map.rs`, `text_import.rs`, `comps_map.rs`, `psd_export*`), with the same notice. It is pure shared Rust with no GPU or UI. It runs on worker lanes, checks sizes and the memory budget before decoding, and honours cancellation. |
| Export baking | Before `layer-psd` writes, the renderer's snapshot path bakes every layer that becomes pixels, plus the flattened image, on a worker. That includes content beyond the canvas, where capture must cover the layer's bounds rather than the canvas extent. `layer-psd` then serializes the capture and the baked layers. |
| `layer-core` | Two ancillary, copy-safe record types, the first registered ones. **`capy.import-report/1`** names the composition and holds the source file name and the full report with stable kind IDs. **`capy.import-note/1`** names one affected occurrence and holds that layer's Not imported items, and is removed when dismissed. A reader that doesn't know them keeps each while what it names exists, so deleting one layer drops only that layer's note. |
| `layer-ui`, `layer-ui-app` | The report and summary view models, notes, actions (Compare, Use Flattened Image, Clear Notes, Import Report…, Dismiss), Fluent text in every catalog, and `ExportFormat::Psd` with its dialog changes. Hosts only render. |
| Gallery (after `issue38-gallery` lands) | `import_psd_as_capy` beside `import_image_as_capy` in `layer-ui-owner/src/owner/gallery.rs`, with a per-file result in `GalleryDone::Imported`. PSD and PSB in the import chooser and the `ImportIntent` drop rules. A `GallerySaveSchedule::for_pending_import` constructor: while untouched, only Save and LeaveToGallery write, and Close discards; the first edit turns it into an ordinary gallery drawing; Quit and Background rely on session recovery. The gallery worker receives the snapshot GPU so it can render each import's preview, with a placeholder when none is available. |

## Milestones

Each milestone lands with its tests and is reviewed before it's pushed.

1. **Reader and mapping.** `psd-format`, and the import half of `layer-psd` with `ImportReport`. Windowless tests build PSDs with the format crate's builder: one per mapping row and per report kind. An exhaustive match makes a new block or category fail to compile until it is mapped or reported.
2. **Export.** Export baking, the export half of `layer-psd`, `ExportFormat::Psd`, the Export image changes and Export Again. Tests read every export back and compare documents and composites. Exported pages are also checked in Photoshop or Photopea before the push.
3. **Report and notes.** The two records and their package rules, the report and Compare, Use Flattened Image, the layer marks and the footer line. File ▸ Open and canvas drops open a PSD as a new unsaved drawing.
4. **Gallery.** After the gallery push: Import… with many files, drops on Drawings, the summary, `for_pending_import` for opened files, the first-Save notice with Export PSD…, and gallery previews.
5. **Clip Studio**, if the bar is met: a `.clip` reader adapted from [`clip_to_psd`](https://github.com/dobrokot/clip_to_psd) (MIT) that produces the same in-memory PSD records, with a small read-only SQLite table reader built on the `craft-sqlite` helpers.

**Checks for every milestone**
- The [checks for the change](testing.md) and its windowless tests.
- Fixed-file fixtures from Photoshop, Procreate, Clip Studio, Krita and Fresco writers, made by us.
- The photocraft-corpus, psd-tools and ag-psd sets, fetched on demand.
- Headless `layer-ui-driver` journeys in light and dark for the report, notes, export and Drawings, then each affected host's journeys.
- Windows `smoke` plus the affected families.
