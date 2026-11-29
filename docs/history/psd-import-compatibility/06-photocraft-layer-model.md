# PhotoCraft's layer model and PSD mapping

[PSD import compatibility](../psd-import-compatibility-research.md) · source report, 2026-11-29

How PhotoCraft, a clean-room Photoshop reimplementation in Rust (MIT OR Apache-2.0),
models a layered document and maps PSD records onto it. The comparison with Capy
is in the [summary record](../psd-import-compatibility-research.md) and the
[layer styles record](../psd-and-layer-styles-research.md); this report states
PhotoCraft's facts only.

**Baseline.** Paths are under `crates/` at PhotoCraft
[`4a67487a6`](https://github.com/storytold/photocraft/tree/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0).
The PSD parser is no longer in that repository: it is `craft-psd` in
[storytold/craft-libs](https://github.com/storytold/craft-libs/tree/main/crates/psd)
(MIT OR Apache-2.0), pinned at `c7c404fe` in PhotoCraft's `Cargo.toml`. The facts
below come from PhotoCraft's mapping code in `io/`, not from the parser.

**Sources.** Source reading only. Photoshop behaviour in this report is what
PhotoCraft's code does and what its comments say it measured on psd-tools and
Photoshop-authored files.

## Layer kinds

`Layer.content` has seven variants (`doc/src/lib.rs:657-666`).

| Variant | Payload | Notes |
|---|---|---|
| Raster | A sparse copy-on-write tiled surface in document coordinates, with no per-layer offset | Content past the canvas is kept |
| Group | Children, expanded state, optional artboard and frame stroke (`doc/src/lib.rs:330-340`) | Pass Through is a blend mode |
| Adjustment | A typed parameter enum (below) | `Unsupported{psd_key, raw}` keeps unreadable ones |
| Fill | Solid, Gradient (stops, angle, scale, style, reverse, opacity stops, midpoints, offset, dither, align) or Pattern (`doc/src/lib.rs:342-387`) | `fill_cache` holds Photoshop's pixels while the fill is unchanged (`doc/src/lib.rs:644-655`) |
| Text | Text, runs, paragraphs, Point/Box/Path/Area shape, orientation, anti-alias, warp, transform, a cached raster and the raw `TySh` (`doc/src/lib.rs:447-470`) | Unreadable type opens as Raster |
| Shape | Path, optional fill, optional stroke (width, paint, opacity, alignment, cap, join, miter, dashes), live-shape parameters, cached raster, raw `vsms`/`vmsk` (`doc/src/vector.rs:345-364`) | |
| Smart | See [smart objects](#smart-objects-and-smart-filters) (`doc/src/lib.rs:568-599`) | |

- **Not content kinds:**
  - video is a `Layer.video` field;
  - a Frame tool container is a `Layer.frame` field, written to PSD as groups plus a vector mask with private blocks (`doc/src/frame.rs:7-13`);
  - an artboard is a property of a top-level group, with a rect, background and preset (`doc/src/comps.rs:112-161`);
  - 3D is out of scope.
- **Records without a recognised content block** open as Raster from their stored pixels, and every block is kept (`io/src/psd_import.rs:643-645`).
- **Import order** decides a record's kind (`io/src/psd_import.rs:507-645`):
  1. an adjustment key;
  2. `TySh`;
  3. `SoLd`, `SoLE` or `PlLd`;
  4. a pattern-filled shape;
  5. a vector mask with a fill or `vstk`, or `vscg`;
  6. `SoCo`, `GdFl` or `PtFl`;
  7. an unknown adjustment-like key;
  8. otherwise Raster.

## Layer properties

All on `Layer` (`doc/src/lib.rs:690-745`).

| Property | Model | PSD |
|---|---|---|
| Opacity, Fill | Two `f32` values. Opacity applies to content and effects, Fill to content only | Fill is `iOpa` |
| Blend mode | Pass Through plus all 27 Photoshop modes, and six Paint.NET modes written to PSD as Normal with a warning (`color/src/blend.rs:11-46`, `124-153`) | Unknown keys open as Normal with a warning |
| Locks | Transparency, pixels, position, artboard, all (`doc/src/lib.rs:96-103`); a group's locks apply to its contents | `lspf` bits 0, 1, 2, 3 and 31 |
| Color label | 12 values (`doc/src/lib.rs:143-159`) | `lclr` |
| Clipping | `clipped` means clipped to the layer below; the base is the nearest unclipped layer. Moves and deletes follow rules measured in Photoshop (`engine-core/src/clip_group.rs:1-16`) | Record flag |
| Advanced blending | `AdvancedBlending` (`doc/src/advanced.rs:73-100`): knockout None/Shallow/Deep, Blend Interior Effects as Group (off), Blend Clipped Layers as Group (on), Transparency Shapes Layer (on), Layer Mask Hides Effects (off), Vector Mask Hides Effects (off) | `knko`, `infx`, `clbl`, `tsly`, `lmgm`, `vmgm`; a missing block is written only when its value differs from the default |
| Channel restrictions | A bitmask over the document mode's channels | `brst` |
| Blend If | Gray plus one entry per channel, each with This Layer and Underlying ranges whose halves are the split sliders. Ranges are 8-bit units at every depth (`doc/src/blend_if.rs`) | Layer record blending ranges |
| IDs | A runtime counter ID, plus `psd_id` keeping `lyid`, cleared on duplicate | `lyid` |
| Link group | `link_group` | Resource 1026 |
| XMP | Per-layer packet | `shmd` › `cust` › `layerXMP` |

## Masks

- **Raster mask:** `LayerMask{surface, enabled, linked, density, feather}` at document depth (`doc/src/lib.rs:248-294`).
  - Unpainted pixels read as the PSD default colour. Position lives in surface coordinates, so the mask can extend past the layer.
  - Density applies as `1 − d(1 − v)`.
- **User and real masks:** import picks the real user mask (channel −3) when present, otherwise −2. Only one raster mask is stored. A −2 mask that Photoshop rendered from vector data is dropped, so it is not applied twice (`io/src/psd_import.rs:141-145`, `651-656`).
- **Vector mask:** a separate `Layer.vector_mask` with path, enabled, linked, density and feather, applied together with the raster mask (`doc/src/vector.rs:188-198`). A shape layer keeps its outline in its own path instead.
- **Groups** take both kinds.
- **Smart filter mask:** one `filter_mask` per smart object, from the global `FEid`/`FXid` cache, white outside its bounds. An all-white mask counts as none (`io/src/psd_import.rs:404-421`).

## Adjustment layers

- **They are ordinary layers.** They carry masks, clipping, blend mode, Opacity, Fill, Blend If, advanced blending and effects.
- **PSD keys:** 16 (`io/src/adjust_map.rs:20-21`): `levl curv hue2 brit nvrt thrs post expA vibA blnc mixr grdm phfl selc blwh clrL`.
- **Parameters** are typed (`doc/src/adjust.rs:213-346`): Brightness/Contrast with Legacy, Levels per channel, Curves with pencil mode, Exposure, Vibrance, Hue/Saturation with six ranges, Color Balance, Black & White, Photo Filter, Channel Mixer (RGB and CMYK), Color Lookup with its source LUT bytes, Invert, Posterize, Threshold, Gradient Map, Selective Color.
- **Round trip:** the original block is written back while it still decodes to the current parameters; otherwise it is regenerated.
- **Unknown adjustments** (including Photoshop 2026's Light, which shares `brit`) open as `Unsupported`, render as nothing with a warning, and save back verbatim (`io/src/psd_import.rs:534-548`).

## Layer styles

- **Owned by the layer.** `Layer.effects` holds a master switch, an ordered list, the raw `lfx2`/`lfxs` bytes and the pattern reference point (`doc/src/lib.rs:297-309`). Styles are not layers.
- **Ten kinds** (`doc/src/effects.rs:281-317`):
  - Drop and Inner Shadow;
  - Outer and Inner Glow, painted with a color, gradient or pattern;
  - Stroke, Out, In or Center;
  - Color, Gradient and Pattern Overlay;
  - Satin;
  - Bevel & Emboss, with five styles, three techniques, gloss contour, highlight and shadow modes, optional contour and texture.
- **Per instance:** each instance has `FxCommon{enabled, blend, opacity}` (`doc/src/effects.rs:110-115`). Contours are Linear or a custom curve.
- **Instances:** the model allows any number of each kind. PSD has multi-instance lists only for drop shadow, inner shadow, color overlay, gradient overlay and stroke, so the other kinds keep only their first instance on save (`io/src/effects_map.rs:331-343`).
- **Global light** is a document field from resources 1037 and 1049 (`doc/src/lib.rs:966-967`).
- **Effect scale** is not stored; Scale Effects rescales the parameters.
- **Save** reuses the original `lfx2` while the effects still decode equal.

## Smart objects and smart filters

- **Model:** `SmartObject` (`doc/src/lib.rs:568-599`) holds:
  - a contents ID shared by instances;
  - an embedded or linked source (`doc/src/lib.rs:627-631`);
  - an affine transform, an optional perspective and a warp;
  - the filter list, a filter master switch and one filter mask;
  - a stack mode;
  - the rendered `cache` and the raw `SoLd`/`PlLd`/`SoLE`.
- **PSD sources** stay in the global `lnk2`/`lnk3`/`lnkD` blocks, found by UUID when needed.
- **Smart filters:** each `SmartFilter` is a command ID, JSON parameters, blend mode, opacity and visibility, stored bottom first (`doc/src/lib.rs:633-642`). Only smart objects have them.
- **Unknown filters** keep their descriptor. They can be hidden, moved and deleted but not edited, and they pass pixels through on re-render.
- **Fidelity:** re-rendering Photoshop's smart filters matches on 5 of 30 cases (`docs/target-app-parity.md`). PhotoCraft's `docs/file-format-parity.md` and `docs/smart-filters.md` disagree on which filters map to PSD.

## Groups

- **Pass Through** is the default group mode; any other mode is isolated (`doc/src/lib.rs:785-789`).
- **Isolated rendering:** the compositor renders a Pass Through group isolated when its Fill is below 100%, it has effects or Blend If, or it is a clip base holding an adjustment ([compositing report](07-photocraft-compositing.md#groups)).
- **Depth:** nesting is capped at 100.
- **Section dividers:** the group's blend mode comes from `lsct`; export writes a bounding divider, the children, then the group record.

## Document

- **Modes:** Bitmap, Grayscale, Indexed, RGB, CMYK, Lab, Multichannel, Duotone.
  - Layers open for Gray, RGB, CMYK and Lab above 1 bit.
  - Bitmap, Indexed, Duotone and 1-bit files open flattened as 8-bit with a warning (`io/src/psd_import.rs:119-125`).
- **Depth** is 8, 16 or 32 bits. The ICC profile is kept as bytes.
- **Background** is recognised by structure: the bottom unclipped pixel layer, with transparency and position locked.
- **Channels:** alpha and spot channels with ink color and solidity; Quick Mask is separate.
- **Layer comps** record visibility, position and appearance per layer (`doc/src/comps.rs:19-47`); comp appearance is not written to PSD.
- **Also kept:** patterns, paths and work path, clipping path, guides, slices, variables, timeline, notes and text styles.

## Unknown data and stored pixels

- **Per layer:** `psd_blocks` keeps every additional-layer block except the regenerated `luni lyid lsct lsdk iOpa lspf lclr lfx2 lfxs` (`io/src/psd_import.rs:44-46`). Blocks that define a kind are dropped when the layer's kind changes, for example on rasterizing.
- **Per kind:** raw copies sit beside the model for effects, text, smart objects, shapes, paths, duotone and unsupported adjustments. Each is re-emitted while it still decodes to the model, and regenerated otherwise.
- **Document:** unmodelled image resources and global blocks such as `lnk2`, `Patt`, `Txt2` and `FEid` are kept. The native `.pcraft` format keeps them too.
- **Stored pixels:** text, shape and smart layers render from Photoshop's pixels until edited; fill layers use `fill_cache`. Shapes with no stored pixels, as in 32-bit files, render from their path.
- **The merged image** is read only for flattened files, files without layers and extra channels. It is never a display fallback for a layered file.

## Known gaps

From `docs/gaps.md`, `docs/scorecard.md` and `docs/target-app-parity.md`:
- **Oracles:** Photoshop-authored 190 of 258, io corpus 148 of 170, psd-tools 249 of 309 (`docs/gaps.md:52`).
- **Advanced blending** is partial: rendered on the CPU only, and the knockout, advanced-blending and clipping oracles still differ.
- **Open:** bevel and satin shapes, Lab blending, noise-gradient generation, smart-filter Dissolve.
- **Saved as something else:** PSD area type is written as paragraph text; Color Lookup's tetrahedral interpolation is saved as trilinear.
