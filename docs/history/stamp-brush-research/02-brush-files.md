# Brush files: what imports need

[Stamp brushes: research and design](../stamp-brush-research.md)

A review of real brush files from each app, read with our own inspection scripts,
checked the brush model and the planned importers against what files actually
contain. Counts below are from that corpus.

| App | Files | Brushes | Versions |
| --- | --- | --- | --- |
| Clip Studio Paint (`.sut`, `.sutg`) | 158 | 177, with 426 material images | Format versions 125–145 |
| Procreate (`.brush`, `.brushset`) | 10 | 21 | 2015 to 5.4 and later |
| Photoshop (`.abr`) | 13 | 128 presets | v6.1 to v10.2 |
| Krita (`.kpp`) | 106 | 106 | Presets from Krita's source tree |

The corpus licences vary and several packs have unclear terms, so the corpus is
not committed or redistributed. Import tests use files with clear licences (CC0,
MIT) and brushes exported from Capy itself.

## Add to the model

| Feature | How common | What the model gains |
| --- | --- | --- |
| Clip Studio's Outline texture mode | 19 of 46 textured Clip Studio brushes, its most common mode | A texture mode, once its maths is captured from the app |
| Non-square tips and large tip images | 115 of 116 Photoshop tips; Clip Studio images up to 4303 px | Tips keep their aspect; tip images above 2048 px are mipmapped and capped |
| Clip Studio thickness above 100% and its vertical flag | 4 of 177 above 100%; the vertical flag on 68 | Roundness gets a squash direction, or chisel markers import round |
| Tilt gain above 100% (up to 1000%) | 6 of 9 Clip Studio tilt brushes | Dynamics allow a maximum above 1, or tilted pencils import 5–10× too thin |
| One-sided colour jitter and jitter curves | 102 Clip Studio jitter minimums at −100; 8 of 21 Procreate brushes | Jitter becomes a range (down, up) with its own curve |
| Images from the app's own library | 7 of 21 Procreate shapes and 6 of 21 grains; 1 Clip Studio brush | Brushes name built-in images they don't contain. Capy ships its own procedural stand-ins, matched by name, never vendor art. |
| Folders in brush packs | Clip Studio groups, Procreate sets, Photoshop folders | Import keeps folder order as Tool Sets |

## Approximate

| Feature | How common | Approximation | Visible effect |
| --- | --- | --- | --- |
| Colour mixing in all four apps | Clip Studio 52 of 177; Procreate 4 of 21 active; Krita 27 of 106 | The stamp mixing path ([GPU design](03-gpu-design.md#colour-mixing)) | Close for averaged and smeared colour; perceptual mixing needs its own colour model |
| Clip Studio's Auto gap; Photoshop spacing off | 59 of 177 Clip Studio brushes | Wide, Normal and Narrow become fixed spacings adjusted by hardness; spacing off becomes dense spacing | Slight density drift until the values are measured |
| Procreate partial or reversed rotation | 2 of 21 | Angle follows the stroke times the stored fraction | None expected |
| Physical and relative sizes | 28 of 177 Clip Studio brushes link size to the view; all Procreate sizes are relative | Clip Studio millimetres at the document's dpi (350 when none); Procreate size relative to its maximum | Sizes can differ from the source app on unusual documents |
| End taper, percentage taper, Procreate fall-off | 10 of 21 Procreate brushes | Start taper and fade are exact; end taper uses Capy's taper hold at lift | A short lag at stroke ends |
| Photoshop bristle, erodible and airbrush tips | 6 of 128 presets | A static tip with the same size and dynamics, with a notice | No bristle splay or tip wear |
| Input smoothing settings | Procreate 14 of 21; Clip Studio 14 of 177 | Mapped to Capy smoothing; post-correction is dropped | Slightly different smoothing feel |
| Unknown blend modes and spray angle flags | 3 of 177 Clip Studio brushes | Normal blending, or follow or radial angle, with a notice | Rare |
| Clip Studio material images | All 426 | The material's thumbnail, until legal review clears reading the full image | Softer tips; paper textures may not tile cleanly |

## Reject, with a notice on import

| Feature | How common | Why |
| --- | --- | --- |
| Procreate 3D material settings and 5.4 roll wedges | Present in 4 and 2 of 21, active in none | Capy is a 2D editor |
| Procreate backup, signature, hover and clone data | Backups in 16 of 21 | Importing backups would duplicate brushes |
| Clip Studio non-brush tools, vector-only and anti-overflow settings, per-tool pressure graphs | Pressure graphs in 13 of 158 | Outside brush scope; Capy's pen settings apply |
| Krita's non-stamp engines | 34 of 106 | They are different engines; a notice names the engine instead of importing a misleading round brush |

## Edge cases an importer must handle

**Clip Studio**
- Brush settings are database rows whose columns change between versions:
  read columns by name, never by position.
- Settings stay stored after they are switched off (second tip, curves). Check
  the enable flags before reading them.
- About a third of brushes use 2–9 tip images with an order (repeat, reverse,
  random).
- Taper flags can be set with no active target; require both.

**Procreate**
- Three generations of the settings archive (2015, 5.x and 5.4 and later) with
  different sets of keys.
- A third of brushes have no shape image and many no grain image; they name a
  library image instead.
- Curves can list interior points unsorted, and a two-point curve need not be
  the identity.
- Detect a second tip only by its folder in the archive; stale combine modes
  appear without one.
- Skip backup folders, macOS metadata folders and archive names in legacy code
  pages.

**Photoshop**
- Several container generations; most files omit the final section padding, so
  slice every section by its declared length.
- Dual brushes keep their real spacing in the dual tip; the outer value can be a
  stale 100%.
- Photoshop 2026 writes some enum values as words instead of four-letter codes.
- 16-bit samples are big-endian.
- Patterns come in grey, RGB, indexed, CMYK and 16- and 32-bit, sometimes with
  transposed dimensions.

**Krita**
- Presets are PNG files with the settings embedded as XML. A third use non-stamp
  engines, and most link their textures externally instead of embedding them.

Exact field encodings and unit conversions belong in the importers and their
tests, not in this record.

## Gaps in existing importers

Every importer we read missed at least one case above: the Outline mode, extra
tip images, thickness above 100%, tilt headroom, word enums, 16-bit samples or
unpadded sections. Our own earlier Clip Studio converter also misread the
texture mode numbering. Importer tests should cover every
edge case in this record.
