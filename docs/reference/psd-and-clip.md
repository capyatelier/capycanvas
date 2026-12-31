# PSD and Clip Studio interchange

[Implementation references](README.md) · [Open, import and drop](../ui/open-and-import.md) · [Capy package contract](capy-package.md) · [Parity roadmap](../development/psd-clip-parity.md)

Capy Canvas imports layered Photoshop (`.psd`, `.psb`), Clip Studio Paint
(`.clip`) and Procreate (`.procreate`) files into Drawings and exports layered `.psd` and `.psb` files from
**Export image**. User-facing open, drop, batch-import, report and layer-note
rules live in [open and import](../ui/open-and-import.md); persisted report and
note records (`capy.import-report/1`, `capy.import-note/1`) are specified in the
[package contract](capy-package.md#object-records-and-defaults). How the readers and the
writer work, with the conversion equations and layered TIFF, is in
[Layered files](../internals/layered-files.md).

## PSD and PSB import mapping

| Source | Drawing |
| --- | --- |
| Pixel layers, groups, Pass Through, opacity, 26 blend modes, masks, clipping onto layers and groups | The same. Content outside the canvas is kept. Clipped layers at the bottom of a clipped group stay unclipped inside it. |
| Linear Dodge (Add) in a file PaintTool SAI saved last (EXIF Software, no Photoshop version record) | Add (Glow). |
| Linear Dodge (Add) or Color Dodge with Transparency Shapes Layer off | Add (Glow) or Glow Dodge with Fill as opacity; Opacity below 100% is folded in and reported. |
| 8- and 16-bit RGB or Gray | Perceptual documents of the same depth. 16-bit samples are stored 0–65535. |
| 32-bit | Float, Linear light. |
| Adobe RGB, sRGB, Display P3, ProPhoto, no profile | The same working space; RGB with no profile is sRGB. |
| Other RGB profiles, CMYK and Lab | Converted with relative colorimetric intent and black point compensation, as Photoshop does by default ("colors may shift"), into the first of sRGB, Display P3, Adobe RGB and ProPhoto that holds the profile's gamut: no color sampled on the surface of its RGB or CMYK cube moves more than ΔE2000 2 when clipped into it. Lab goes to ProPhoto. An 8-bit file converted into ProPhoto becomes a 16-bit drawing so neighboring colors stay distinct. CMYK without a profile (or with an empty profile) assumes the bundled input-only **US Web Coated CMYK** profile (`assets/profiles/CGATS001Compat-v2-micro.icc`) and records the assumption in the import report; corrupt or non-CMYK profiles and 1- or 32-bit CMYK stay refused per the [color policy](../ui/color-management.md). |
| Adjustment layers | The Capy filter of the same kind, with converted settings. Curves, Hue/Saturation, Brightness/Contrast, Posterize, Threshold, Color Lookup, Exposure, Vibrance, Color Balance, tinted Black & White, Photo Filter, Selective Color, Invert in CMYK and Lab documents, and Gradient Map outside Gray documents are reported as close matches. A Color Lookup with no table chosen imports and exports without one. Brightness/Contrast reads `CgEd` when it holds a Brightness/Contrast descriptor and the legacy `brit` block otherwise. |
| An adjustment clipped to a run | Isolated groups: the base and members below it, then the adjustment, with later members clipped to the outer group. |
| Pass Through with Fill below 100%, styles, Blend If, or as a clip base holding an adjustment | An isolated group. |
| Fill layer as a clip base | Wrapped in an isolated group. |
| Text (`TySh`, `Txt2`) | Live text in its own vector layer: words, styles with the fill and outline of the letters, paragraphs, kerning, point, box and path shapes, vertical columns, placement and the 15 preset bends. It shows the saved picture until the words are edited. Text inside a drawn shape keeps the shape, but its lines can break in other places once the words are edited: Photoshop lets the tops and tails of letters cross the outline, Capy keeps whole lines inside. A font Capy lacks keeps its name. Settings with no place in Capy text are reported; text whose data can't be read stays the stored pixels, as does text in `.clip` and `.procreate` files. |
| Smart objects, 3D, video, frames | The stored pixels. A smart object's filter mask is mixed in from the file's `FEid` data. |
| Drop shadow, color overlay and solid stroke on a pixel, text or shape layer (`lfx2`, `lmfx`) | Pixel layers drawn from the layer's transparency and raster mask, named after the layer and effect, with its visibility and the effect's color, opacity and blend mode. Sizes are used as saved, not multiplied by the style's scale. With Layer Mask Hides Effects (`lmgm`) the mask also hides them. Shadows and outside strokes sit below the layer at the effect's opacity times the layer's, and a shadow leaves out the layer's own shape unless Layer Knocks Out Drop Shadow is off; overlays and inside strokes sit above it, clipped to it (or, on a clipped layer, joining its clipping run); a center stroke splits into both halves. Groups' styles, other styles and gradient or pattern strokes are reported. |
| Gradient overlay (`lfx2`, `lmfx`) | A live gradient fill clipped above the layer, with the overlay's opacity and blend mode, laid out on the layer's bounds with Align with Layer and on the canvas without it. An overlay with stop midpoints, smoothness below 100% or a shape a gradient fill can't draw is reported. |
| Shapes with solid fill and centered stroke | Vector layers, including a lone path set to Exclude Overlapping Shapes when it is a rectangle or has no fill; other shapes become pixels. |
| Vector mask, density, feather | Painted into the layer mask. A disabled vector mask stays disabled, or reports as unrecognized data beside a pixel mask. |
| Bitmap, Indexed, Duotone, Multichannel | One layer from the saved image. |
| Saved image with transparency | Read without Photoshop's white matte. An 8-bit RGB image keeps its colors as stored when a partly transparent pixel is darker than the matte allows, or when the file has no version record (resource 1057) and at least 16 partly transparent pixels next to opaque ones match those neighbors better, taken together, as stored. A lone fourth channel in an 8-bit RGB file without channel names or other channel records is its transparency, not a saved selection, when every clear pixel holds the same color. |
| Guides, alpha channels, resolution, transparency and full locks, XMP, EXIF | Guides, saved selections and the same metadata values. |

## Clip Studio `.clip` import mapping

Clip Studio files (`CSFCHUNK` header followed by `CHNK` chunks: `Head`, `Exta`,
`SQLi`, `Foot`) decode into an in-memory `psd_format::PsdFile` and run through
the same `layer-psd` importer, limits and cancellation path as PSD/PSB. See
[open and import](../ui/open-and-import.md#layered-import-behaviour) for
Compare, flattened-preview, report and layer-note behaviour.

- **Shared SQLite reader.** `crates/layer-psd/src/sqlite.rs` is the workspace's
  single pure-Rust read-only SQLite B-tree reader (also reused for `.sut` brush
  imports in `layer-host`). It supports overflow pages, cancellation and strict
  row/payload/value budgets, compiles on `wasm32`, and links no C SQLite.
- **Layer tree and raster tiles.** Layers are linked by `MainId` from
  `Canvas.CanvasRootFolder` through `LayerFirstChildIndex` and
  `LayerNextIndex`. Raster and mask mipmaps resolve `Mipmap.MainId` →
  `MipmapInfo.MainId` → `Offscreen.MainId` → `Exta` `BlockData` chunks of
  zlib-compressed 256×256 tiles, decoded band-by-band into PackBits RLE channels
  with empty-block cropping. When a layer's render tiles are missing, a stored
  `TimeLineOriginalMipmap` of the same size and offset stands in, and a stored
  `ResizableOriginalMipmap` is placed by its 120-byte `ResizableImageInfo`:
  four-corner affine transform (offset, scale, rotation, flip and skew) and
  periodic tiling across the canvas, with scale-aware premultiplied filtering
  and antialiased edges. A moved or resized timeline original, a 112-byte
  resizable header, or a non-parallelogram/meshed transform reports as a
  transformed layer without stored pixels.
- **Layer properties and blend modes.** All 28 Clip Studio blend modes map to
  Capy blend modes; Glow Dodge `10` and Add (Glow) `12` are written as Color
  Dodge and Linear Dodge with Transparency Shapes Layer off and their opacity
  as Fill, which import as Glow Dodge and Add (Glow); unknown modes substitute with a report item. Opacity (`0..=256` scaled to `0..=255`),
  clipping, visibility, full and alpha locks (`LayerLock`), linked/disabled masks
  and palette color (`lclr`) carry over. Draft layers (`OutputAttribute != 0`)
  keep their visibility and report under Converted.
- **Animation.** Each animation folder shows the cel its cel curve exposes at
  `TimeLine.CurrentFrame` and hides the rest; the curve comes from
  `TrackActionMixer2` (`cmt 0110binc`) or the older `TrackActionMixer`
  (`cmt 0100binc`). A folder whose track can't be read keeps every cel's
  visibility. The timeline itself counts in the report's extras line.
- **Correction, fill and effect layers.** `FilterLayerInfo` maps Brightness/Contrast
  (`1`), Levels (`2`), Tone Curve (`3`, quadratic Bezier LUT), Hue/Saturation
  (`4`), Color Balance (`5`, levels at face value), Invert (`6`), Posterize
  (`7`), Threshold (`8`) and Gradient Map (`9`) to live filters; unsupported correction kinds and payloads of the wrong size
  report under Not imported. Paper (`DrawColorEnable` with
  `MonochromeFillInfo`) and flat `GradationFillInfo` become solid color fills.
  A layer color (`DrawColorEnable` without `MonochromeFillInfo`) recolors the
  layer's pixels, black to the main color and white to the sub color. Gradient
  fills and Gradient Maps share one stop reader: a 16- or 24-byte header, 28-byte
  stops, then each stop's curve points. Linear and radial `GradationFillInfo`
  become live gradient fills, drawn from their settings when the file saved no
  render, while unsupported shapes, repeats or stop curves fall back to rendered
  pixels. A Gradient Map keeps its stops with straight blends between them and
  reports as a close match. Border (`EffectEdge`: on flag, width as a double,
  then red, green and blue in each value's top byte) draws as an outline of
  every pixel the layer shows at all, a pixel layer below the layer that the
  layer mask also hides; a border on a folder, or one Capy can't read or draw,
  reports under Not imported. Tone (`EffectTone`) with round dots (`1`), lines
  (`4`) or noise (`7`) attaches a live **Screentone** filter to the layer or
  folder (wrapping solid and gradient fills in an isolated group), leaving the
  underlying gray paint intact: `Size` is `dpi ÷ lpi`, `Angle` is wrapped into
  `−180..180°`, the dot origin goes into the filter's `spatial` placement,
  layer or folder opacity moves to `Density` with the layer at 100%,
  Layer Color sets `Ink` and `Paper`, a `Through` folder becomes
  `Normal`, density from brightness (`1`) turns `Clear paper` on, and a set
  density on a solid fill (`2`) sets the fill's gray with `Clear paper` on.
  Other dot shapes, posterized tones (`EffectTonePosterize`), and set densities
  outside fills report under Not imported.
- **Text, vector, frame and 3D layers.** Text, vector and 3D layers keep their
  `RenderMipmap` pixels and report under Converted. Text and 3D layers report
  under Not imported when the file saved none. A layer is 3D when it has
  `Layer3D*` data or a positive `Manager3DOd` with a `FirstLayerObject`. A
  vector layer without saved pixels becomes an editable vector layer drawn from
  `VectorObjectList.VectorData`:
  each line object with an 88- or 92-byte header becomes a round stroke through
  its points (straight, spline, quadratic or cubic, from the object's flags),
  offset by `LayerOffsetX/Y`, in its main color and opacity. Its width is twice
  the brush radius times each point's width factor, and narrows with pen
  pressure and speed when its `BrushStyle` `SizeEffector` follows them, through
  the `BrushEffectorGraphData` curve. Strokes whose brush uses a tip image,
  texture, spray or watercolor draw the same way and report under Converted.
  Vector data Capy can't read reports under Not imported. A comic panel's
  border (`ComicFrameLineMipmap` on its folder) becomes a pixel layer directly
  above the folder, outside the panel mask, and reports the same way.
- **Preview image.** `CanvasPreview.ImageData` PNG decodes and scales to canvas
  dimensions as the file's saved composite; when absent, `VersionInfo` marks
  `has_real_merged_data = false`.

## Procreate `.procreate` import mapping

A Procreate file is a ZIP holding `Document.archive` (an NSKeyedArchiver binary
plist), one folder of tiles per layer and `QuickLook/Thumbnail.png`. Like Clip
Studio files it decodes into an in-memory `psd_format::PsdFile` and runs
through the `layer-psd` importer, limits and cancellation path.

- **Tiles.** `col~row.chunk` (LZO1X) and `col~row.lz4` (Apple LZ4 `bv41`
  blocks) tiles of `tileSize` pixels hold premultiplied RGBA, rows counted from
  the bottom; masks hold one grey byte. Edge tiles are cropped and missing tiles
  are clear, or white in a mask. Each layer is decoded band by band into
  PackBits RLE channels. A tile that won't decode skips its layer, or drops its
  mask, with a report item.
- **Canvas.** `orientation` 1–4 turns the canvas upright and
  `flippedHorizontally` and `flippedVertically` mirror it before the turn. The
  background colour becomes a solid fill at the bottom, hidden when
  `backgroundHidden` is set. A Display P3 or embedded ICC `colorProfile` is
  kept; no profile is sRGB.
- **Layers.** Layers and groups keep name, visibility, opacity, blend mode,
  `clipped`, `preserve` (alpha lock), `locked` and `mask`. `extendedBlend2`,
  else `extendedBlend` or `blend`, picks the mode; modes Capy lacks substitute
  with a report item. Add becomes Add (Glow),
  which adds the layer's paint at its opacity as Procreate does. Groups are
  Pass Through, because Procreate blends a group's layers with the layers
  below it. Text layers keep their pixels and report under Converted, named
  after their text when unnamed.
- **Extras.** Animation, drawing guides, a reference layer and the reference
  window's `ReferenceImage/ReferenceImage.png` count in the report's extras
  line. Frames stay layers: with Animation Assist on, the frame holding
  `primaryItem` shows, with the first frame when it is the background and the
  last when it is the foreground, and the other frames are hidden. A clipped
  layer belongs to the frame it clips to. The timelapse video is ignored.
- **Preview image.** The root `composite` tiles, turned and mirrored like the
  layers, are the file's saved composite in the canvas colour profile. When
  they are absent or a tile won't decode, `QuickLook/Thumbnail.png` scales to
  the canvas instead. Gallery tiles always use the thumbnail.

## Import report categories

- **Not imported (picture changes):** layer styles by name, Blend If, knockout,
  Transparency Shapes Layer off outside Linear Dodge and Color Dodge, Fill in
  the eight special modes, Dissolve and unknown modes (naming the substituted
  mode), text without a saved picture, adjustments Capy cannot evaluate, and unrecognized layer data
  (with or without pixels). A muted footer line counts document-level extras
  with no layer: layer comps, paths, slices, notes, samplers, timeline, spot
  channels, labels, pixel and position locks, and linked layers.
- **Converted (kept in another form):** text that can't be read, text settings lost
  when the words are edited, smart objects, unsupported shapes,
  gradient fills, vector masks, mask density and feather, 3D, video and frames
  saved as pixels; clipped adjustments, fill clip bases and isolated Pass
  Through groups; Fill opacity folded into Opacity in normal modes; artboards as
  groups; Clip Studio draft layers as normal layers; textured Clip Studio vector
  brushes drawn as plain strokes; layer styles and Clip Studio borders drawn as
  separate layers; color space conversions;
  and close-match adjustments (Curves,
  Hue/Saturation, legacy Brightness/Contrast, Posterize, Threshold).

## PSD and PSB export

**Export image** includes Photoshop (PSD) for standard and HDR drawings.

- **Dialog:** the Size, Color and Comparison pages hide for PSD. **Changes in
  PSD** lists what is merged, saved as pixels or blends differently, or reports
  "Everything is kept as layers." Add (Glow) and Glow Dodge save as Linear Dodge
  (Add) and Color Dodge with Transparency Shapes Layer off, Opacity 100% and the
  layer's opacity as Fill, which Photoshop blends the same way.
- **Depth and PSB:** 16-bit float writes as 32-bit float. Drawings exceeding
  30,000 pixels on a side or an estimated 2 GB choose `.psb` before the save
  dialog opens so the suggested extension matches.
- **Text:** each text writes as a Photoshop type layer beside Capy's own pixels,
  and one plain outline as the layer's stroke. A layer that also holds shapes
  becomes a group with its parts in order. **Changes in PSD** names what the text
  loses once its words are edited in Photoshop. A bend shared by words and shapes
  saves both as pixels.
- **Layer baking:** filters Photoshop lacks, vector shapes, image layers
  (including content beyond the canvas), Paper layers and wet paint bake to
  pixel layers in place. A baked filter affecting layers below becomes a pixel
  layer of the composited result while the replaced layers stay hidden inside an
  editable group so their colors do not double-apply.
- **Export Again:** compares affected layers against the previous export,
  surfaces new losses before writing, and replaces the target file atomically so
  a failed export never overwrites the last good file.
- **Memory:** the saved image is rendered, encoded and released first, then
  each layer is baked if it needs to be, encoded, written and released before
  the next, so an export holds the encoded saved image and one layer at a time,
  counted against the memory budget; an export that doesn't fit stops with a
  memory error.

## Code layout

| Path | Responsibility |
| --- | --- |
| `crates/psd-format` | PSD/PSB binary reader and writer adapted from `craft-psd` (see [`THIRD_PARTY_NOTICES.md`](../../THIRD_PARTY_NOTICES.md)). |
| `crates/layer-psd` | Pure shared Rust (no GPU or UI): `sqlite.rs` shared SQLite reader, `clip/` `.clip`-to-`PsdFile` and `procreate/` `.procreate`-to-`PsdFile` decoders, PSD/PSB import with `ImportReport`, and PSD/PSB export with `ExportReport`. Checks dimensions, layer count and memory budget before decoding and honours `&AtomicBool` cancellation. |
| `crates/layer-render-wgpu` | Snapshot baking for PSD export (including off-canvas layer bounds) and gallery previews on worker lanes. |
| `crates/layer-host` | `export_worker`: the browser reads export pixels on the UI thread's GPU and encodes PNG, JPEG, PSD and other raster formats on a worker; `gpu_worker_exports_write_the_bytes_of_native_exports` checks the bytes match native export. |
| `crates/layer-core` | Registered ancillary, copy-safe `capy.import-report/1` and `capy.import-note/1` package records. |
| `crates/layer-ui`, `crates/layer-ui-app` | Contents-first import routing (`ImportPolicy`, `classify_import_file_kind`), report and batch summary view models, layer notes, Compare / Use Flattened Image / Clear Notes / Dismiss actions, `ExportFormat::Psd`, and Fluent catalogs. |
| `crates/layer-ui-owner` | `import_psd_as_capy`, `GallerySaveSchedule::for_pending_import`, worker-lane decoding (native and Web chunked sources) and Drawings batch import. |
| `apps/*` | Platform Open With / Share registrations for `.psd`, `.psb`, `.clip` and `.procreate` (Linux MIME + desktop entries, Apple UTIs + `Info.plist`, Windows NSIS/MSIX, Web manifest, Android manifest). |
