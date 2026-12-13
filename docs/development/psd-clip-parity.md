# PSD and Clip Studio parity roadmap

[Developer guide](README.md) · [PSD and Clip Studio interchange](../reference/psd-and-clip.md) · [Open and import](../ui/open-and-import.md)

Parity means a layered Photoshop or Clip Studio file opens looking the way it
did in the app that saved it and keeps what a painter edits as live layers, and
a Capy drawing exported to PSD opens in Photoshop looking the same. The
[interchange reference](../reference/psd-and-clip.md) describes what the code
does today; this page lists what remains.

The gaps come from qualifying the importers on a corpus of 3,047 files: 730
real drawings and paintings (571 PSD, 3 PSB and 156 Clip Studio files) saved by
Photoshop, Clip Studio, Krita, GIMP and PaintTool SAI, plus the test suites of
other PSD and Clip readers and generated edge cases. The corpus and its harness
are not in the repository because the files belong to their authors. Counts
come from the run on `d55225ada5` (December 2026) and leave out fixes landed
since.

Of the 730 real files, 128 still render differently from the image the file
saved. 61 of those are Capy gaps listed below, 61 are files whose own layers
can't reproduce their saved image or limits of the comparison, and 6 were
fixed after the run.

## Picture differences

Each of these changes how the imported drawing looks. **Silent** marks the
ones whose cause the import report doesn't name. Files counts real artwork,
then the whole corpus; a dash means only real artwork was traced.

| Gap | Capy today | Files | What parity needs |
| --- | --- | ---: | --- |
| Photoshop layer styles: drop shadow, color overlay, stroke, gradient overlay, bevel and emboss, pattern overlay, outer and inner glow, inner shadow, satin | Not drawn; reported by name | 6 / 284 | Live layer effects, or baked effect layers that stay in step with their source |
| Clip Studio Border (`EffectEdge`) | Not drawn; reported | 9 / 11 | The same outline effect as Photoshop's stroke |
| Fill below 100% on the eight special modes (Linear Dodge, Linear Burn, Color Dodge, Color Burn, Vivid Light, Linear Light, Hard Mix, Difference) | Folded into opacity; reported | 1 / 166 | A Fill value on layers, separate from Opacity, that scales the source toward the mode's neutral color |
| Opacity below 100% on Photoshop glow dodges (Transparency Shapes Layer off) | Applied inside the glow, where Photoshop fades after it; reported | 2 / 71 | The same separate Fill |
| Transparency Shapes Layer off outside Linear Dodge and Color Dodge; knockout; Blend If | Ignored; reported | 1 / 46, 0 / 26, 1 / 9 | Their blending rules |
| Lighter Color, Darker Color, Dissolve | Substituted; reported | 1 / 19 | The three modes; Lighter and Darker Color pick whole colors |
| Clipped layers with Blend Clipped Layers as Group off | Blended as a group; reported | 0 / 63 | Each clipped layer blended onto the backdrop on its own |
| A clipped group whose lowest child is itself clipped | **Silent.** That child becomes the base of the clipping run | 1 / – | Keep the children independent inside the outer clip |
| GIMP's Soft Light, saved under Photoshop's Soft Light key | **Silent.** Drawn with Photoshop's formula | 2 / – | Recognize GIMP as the writer, as SAI's glow already is |
| Photoshop text edges | **Silent.** Stored text pixels blend as ordinary paint, so antialiased edges come out darker | 1 / – | Blend text coverage the way Photoshop does, in a gamma near 1.45 |
| Stroked shapes whose path uses combine operation 0, with no stored pixels | **Silent.** The fill and mask draw; the stroke is lost | 2 / – | Accept operation 0 on native shapes |
| Adjustment models: Curves, Hue/Saturation, Brightness/Contrast, Posterize, Threshold, Exposure, Vibrance, Color Balance, tinted Black & White, Photo Filter, Selective Color, Gradient Map (luma weights and stop interpolation), Color Lookup | Capy's filter with converted settings; reported as close matches | 5 / 202 | Photoshop's transfer functions, one filter at a time |
| Unsupported adjustments: Channel Mixer, Gradient Map in Gray documents, some Levels, Curves and Color Lookup variants, and Clip Studio Color Balance, Gradient Map and Posterize | Dropped; reported | 10 / 31 | The missing filters and variants |
| Clip Studio Hue/Saturation and Tone Curve | Mapped to Capy's filters; reported | 4 / 8 | Clip's own responses |
| Vector shape edges | Curves flattened coarsely, so ellipse edges differ by a pixel | test files | Exact curve coverage in the vector kernel; flattening finer cost 2.5–3× the derive time |
| Shapes other than a solid fill with a centered stroke; gradient and pattern fills Capy can't draw live | Kept as stored pixels; reported | 14 / 109 | Wider vector and fill support |
| Gradient and pattern fills with no stored pixels | Dropped; reported | 0 / 14 | Drawing them from their settings |
| Clip Studio gradient fills with no stored render | Dropped and reported as damaged, though their stops and geometry read | 2 / – | Drawing them from their settings |
| Clip Studio screentones (`EffectTone`) | Tone pattern not drawn; reported | 7 / 8 | Screentones from document resolution, frequency, angle and coverage |
| Clip Studio vector layers with no stored render | Missing; reported | 22 / 27 | Strokes drawn from their saved geometry, widths and brush |
| Clip Studio transformed layers whose stored render is missing | Missing; reported | 12 / 12 | Placing the original raster with its saved transform and tiling |
| Clip Studio comic panels in some files | Frame renders and panel masks missing; reported | 2 / – | With the comics feature |
| Clip Studio 3D layers in newer files | Their object and camera records aren't recognized, so the missing render reports as damage | 2 / – | Report them as 3D; drawing them is not planned |
| Clip Studio animated position and rotation | **Silent.** Motion tracks aren't read, so the saved frame can show another pose | 1 / – | With the animation feature |
| Faint strokes under Clip Studio Color Dodge | **Silent.** Small rounding differences, which the dodge amplifies | 1 / – | Clip's opacity and coverage rounding |

## Editability differences

These import looking right but lose the ability to edit something.

| Gap | Capy today | Files | What parity needs |
| --- | --- | ---: | --- |
| Text layers (PSD and Clip) | Stored pixels, or missing and reported when none were saved | 49 / 211 | Live text, after the [text format](text-format-spec.md) ships; text without pixels then draws |
| Vector masks | Painted into the layer mask | 150 / 187 | Live vector masks |
| Smart objects and smart filters | Stored pixels; filter masks mixed in | 4 / 86 | Embedded or linked sources with live filters |
| Clip Studio vector layers | Stored pixels | – | Editable Capy vector layers |
| Clip Studio comic frames | Frame lines as a pixel layer above the panel | 6 / 8 | Editable panels and frame lines, with the comics feature |
| Clip Studio animation | The saved frame's cel shows and the others are hidden | 48 / 63 | Cels and timing, with the animation feature |
| 3D, video and frame layers | Stored pixels | 0 / 6 | None planned |
| Artboards | Groups | 0 / 45 | Artboards, if Capy gains multiple canvases |
| Bitmap, Indexed, Duotone and Multichannel documents | One layer from the saved image | 2 / 38 | Layers in those modes, if painters need them |
| CMYK and Lab documents | Converted to RGB | 2 / 157 | Unchanged; Capy paints in RGB |

## Document data not kept

Import counts these on the report's extras line and drops them: slices,
labels, layer comps, saved paths, notes, color samplers, timelines, spot
channels, pixel and position locks, and linked layers. Of these, painters would
miss saved paths, layer comps, linked layers and locks; slices and samplers
matter only for web and print work.

Unrecognized layer data keeps its layer's pixels and reports the key. The most
common are `vowv` (53 layers) and `priv`; identify them before deciding whether
they matter.

## The saved image

**Compare** and **Use Flattened Image** read the image the file saved. Two
decoding gaps change what they show:

- The decoder removes a white matte from every merged image, including the
  straight-alpha merges Krita and some sprite tools write, so translucent edges
  come out wrong (8 real files).
- A fourth channel holding unmarked transparency is read as a saved selection,
  so the flattened image is opaque (1 real file). A fourth channel alone can't
  prove transparency; the decoder needs a reliable sign before trusting it.

## Export

| Gap | Capy today | What parity needs |
| --- | --- | --- |
| Filters Photoshop lacks, vector layers, image layers, Paper layers and wet paint | Baked to pixel layers, listed under Changes in PSD | Live equivalents where Photoshop has one |
| Gradients whose opacity changes between stops | Guard stops keep each segment's ends exact; between them Photoshop draws a straight line where Capy's curve bends | More sample stops on segments where opacity changes |
| Clip Studio export | None | Writing `.clip` if painters ask; PSD already opens in Clip Studio |
| Memory for very large exports | Unmeasured for multi-gigabyte drawings | An export that streams layers within the memory budget |

## Files that disagree with themselves

Some files carry a saved image their own layers can't reproduce. These are not
Capy gaps, but painters see the difference; **Use Flattened Image** offers the
saved picture.

- **Krita exports** (44 real files, most of the remaining differences). Krita
  writes inherited alpha into the saved image but not into the layers, writes
  modes PSD lacks (Add, Grain Merge, Colorful Light) as Normal, and saves
  panel shapes with white fills its saved image doesn't show.
- **Contradictory fixtures.** Some reader test files have saved images that
  contradict their layers.

## Measuring parity

- **Qualification harness.** The corpus harness compares each import against
  the file's saved image, round-trips the export and checks the result in other
  PSD readers. Land a version that runs on a directory of local files, so the
  epic can track progress without the corpus in the repository.
- **Color spaces.** Compare the render and the saved image in one color space;
  some saved images are in the document's profile and the render in sRGB.
- **Clip previews.** Clip Studio saves a reduced preview for large canvases.
  Scaling a full-size render down to it is inexact for non-linear blends;
  compare against a full-size render from Clip Studio where one exists.
- **Real files first.** Rank work by real artwork; reader test suites
  over-represent layer styles and special-mode Fill.
