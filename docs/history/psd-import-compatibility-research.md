# PSD import compatibility: importer survey and model gaps

[Technical documentation](../README.md) · [Design and validation history](README.md)

Research date: **2026-10-16**, revised **2026-11-29** at source baseline **`e8d8b67ce`**.
The revision re-audits Capy's model and adds PhotoCraft's layer model and
compositor (reports 6 and 7). It replaces the planned style design with
composited effects, and restates the format decisions now that the format has
shipped.

This record asks whether Capy's authored model and `.capy` format can grow to hold
what PSD and PSB files carry, so that artists can bring their work over from
other programs. "Other programs" means Photoshop and the many apps that write
PSD: Illustrator, Fresco, Procreate, Clip Studio Paint, Krita, Affinity, SAI and
others.

- **What it covers:**
  - what those files actually contain;
  - how about thirty other importers handle each feature;
  - where each feature would live in Capy;
  - the gaps.
- **What it builds on:** the [PSD and layer styles record](psd-and-layer-styles-research.md), which owns the style design: composited effects, their evaluation and their presentation.
- **Status:** research only. No importer exists, and no PSD was opened in Capy.

The research combines seven streams. Their write-ups, with every source URL, are in [`psd-import-compatibility/`](psd-import-compatibility):

| # | Stream | File |
|---|---|---|
| 1 | Everything a PSD/PSB can carry: structures, meanings, stored fallback pixels, features since the 2019 specification | [01-psd-capability-inventory.md](psd-import-compatibility/01-psd-capability-inventory.md) |
| 2 | What Illustrator, Fresco, Procreate, Clip Studio Paint, Krita, Affinity and 13 other programs write into PSD | [02-psd-writers.md](psd-import-compatibility/02-psd-writers.md) |
| 3 | Desktop importers: Photopea, Affinity, Pixelmator Pro, Krita, GIMP, Corel, Paint.NET, Clip Studio Paint, Painter, Rebelle, Elements, Illustrator | [03-desktop-importers.md](psd-import-compatibility/03-desktop-importers.md) |
| 4 | Mobile, web and design importers; PSD libraries and test corpora | [04-mobile-web-and-library-importers.md](psd-import-compatibility/04-mobile-web-and-library-importers.md) |
| 5 | Capy's model, format and plans for each capability (file:line at `e8d8b67ce`) | [05-capy-model-audit.md](psd-import-compatibility/05-capy-model-audit.md) |
| 6 | PhotoCraft's layer model and PSD mapping: layer kinds, advanced blending, masks, styles, smart objects, retained data | [06-photocraft-layer-model.md](psd-import-compatibility/06-photocraft-layer-model.md) |
| 7 | PhotoCraft's compositor: groups, clipping, adjustments, the style painting order, Fill, knockout, Blend If, smart filters | [07-photocraft-compositing.md](psd-import-compatibility/07-photocraft-compositing.md) |

**Caveats on the evidence**
- **Vendor pages.** Adobe help pages and several community sites refused direct fetches. Those claims come from archived copies or search extracts, which the reports mark.
- **Thin documentation.** Most mobile apps document their PSD behaviour in a sentence or two. Fresco's and Procreate's encodings of vector layers, masks, clipping and text, and everything ibisPaint and MediBang write, need real sample files to settle.
- **No tests run.** Nobody opened a file in any app for this record. Rows come from documentation, source code and user reports.
- **No parity measured.** No blend mode or adjustment has been checked numerically against Photoshop.
- **PhotoCraft is a proxy.** Reports 6 and 7 describe what PhotoCraft's code does and what its comments say it measured on psd-tools and Photoshop-authored files. Its own oracles match 190 of 258 Photoshop-authored files, so it is evidence of Photoshop's behaviour, not a specification.

---

## 1. Summary

**The model can grow to hold PSD, with one new relationship.** Most PSD capabilities fit as new vocabulary (a record type, field, value or choice), which the [package contract](../reference/capy-package.md) allows. Layer styles do not fit either existing effect relationship:
- an attached effect filters its owner in sequence;
- an unattached adjustment filters everything below it;
- a style draws a mark from the owner's shape and composites it behind or inside the owner, with its own blend mode and opacity, without changing the clip shape.

The [layer styles record](psd-and-layer-styles-research.md#composited-effects) adds a third relationship for this, the composited effect. PhotoCraft's compositor shows why it is a separate relationship (report 7):
1. a styled layer paints its behind-styles onto a copy of the backdrop;
2. it lays its body at Fill opacity with inside-styles on top;
3. it blends the body in the layer's mode;
4. it mixes the backdrop toward the result by layer opacity.

That last step is Capy's Pass Through formula.

- **Combinations:** the few that Capy reads as unsupported today, such as a clipped adjustment, stay open for a later version to define.
- **Defaults:** Photoshop's advanced blending options all default to Capy's fixed behaviour today: Blend Clipped Layers as Group on, Transparency Shapes Layer on, Layer Mask Hides Effects off. Files that keep the defaults need no new fields.

**Decisions due before more PSD work ships** (section 5):
1. **Composited effects and the illustration filters.** The [illustration filter plan](../development/illustration-filters-proposal.md) would ship Drop Shadow, the glows, Bevel/Relief and Satin as ordinary sequential filters. Their IDs are permanent once released, so the relationship should be settled first.
2. **Whole-document read-only.** Every PSD feature that adds occurrence data (composited effects, Fill opacity, Blend If, vector masks, the advanced flags) makes older versions open the *whole* document read-only. Vector layers already have a layer-local fallback; occurrences do not.
3. **Presentation-only properties.** Color labels, position locks, linked layers and comps should go in copy-safe ancillary records, so they never make files read-only. The package contract does not state this policy yet.
4. **Clipped adjustments.** Resolved: the code reads them as unsupported, and the [format plan](../development/capy-format.md) says a later version can give them Photoshop's meaning.

**Biggest gaps for real files**, most common first (section 6):
1. **Layer styles.** Stroke, drop shadow and color overlay are common in design and comic lettering. Photoshop's stored layer pixels never include effects, so without a style renderer Capy cannot even bake them.
2. **Clipped adjustment layers,** which act on the whole clipping run below them. Clipping is common in comic files (report 1). Capy attaches an adjustment to one owner only.
3. **Fill opacity,** separate from opacity, including its different results in eight blend modes.
4. **Text,** planned as a vector-object item. PSD text needs CJK composition rules for manga, anti-alias modes and warp.
5. **Shape layer paint and vector masks.** Vector layers now hold paths with a color fill, a centered stroke and live shapes. PSD shapes also need gradient and pattern paint, stroke alignment, dashes and per-subpath combine modes. Vector masks need their own slot.
6. **Transparency Shapes Layer off.** Clip Studio's Glow Dodge and Add (Glow) are written as Color Dodge and Linear Dodge with this option off, according to a reverse-engineered converter that matches Clip Studio's output. SAI's normal modes also behave like Photoshop's with it off. Capy cannot express that.
7. **Blend and adjustment parity.**
   - Soft Light in Perceptual documents uses `√a` throughout its upper half. PhotoCraft's Photoshop curve uses a cubic for dark backdrops, and its comments say `√a` was up to 20 levels too light on a Photoshop file.
   - Curves interpolation, Hue/Saturation ranges and gradient interpolation methods differ from Photoshop.
8. **CMYK print files.** Capy documents are RGB, so an importer would convert them, losing the separate ink values (inferred).

**Illustrator and Fresco** (section 7):
- **Illustrator.** Its PSD export rasterizes most vector art, so PSD is the wrong route. Its PDF-compatible `.ai`, or a PDF export, should keep paths, gradients, transparency and clipping. That needs a PDF or AI importer, which the vector design defers to "later" without a milestone. The [extension research](object-content-extensions-research.md) maps PDF's model onto Capy's slots.
- **Fresco.** Its PSDs carry pixel layers, blend modes and three adjustments that Capy already has. Groups, masks and clipping are probably Photoshop's own encodings but unverified. How its vector layers are encoded is unverified too, and live paint state is probably lost at the source.

**How importers degrade** (section 3). The good ones keep layers they cannot edit, showing Photoshop's stored pixels, and tell the user once, per category, what changed. GIMP's compatibility notice and Fresco's read-only Photoshop objects are the models. Capy can do the same with existing record types.

---

## 2. What real PSDs contain

### 2.1 Fallback pixels

Every PSD layer stores pixels, but not all of them can stand in for the layer:

| Layer | Stored pixels | Usable as fallback |
|---|---|---|
| Pixel layer | Exact | Yes. Effects, mask, opacity and blend are never baked in |
| Text, shape layer | Photoshop's rendering | Usually. Some writers (GIMP, ag-psd) store none for text; a feathered vector mask leaves a shape's fill unrendered beyond the path |
| Fill layer without a vector mask | Often an empty rectangle | Rarely: the fill must be computed |
| Smart object | Transformed and filtered, **without** the filter mask | Yes, with care. The unfiltered source and the filter mask are in the global `FEid` block |
| Adjustment layer | None ("undefined, probably all white") | No: the adjustment must be computed |
| Layer styles | Not stored anywhere as pixels | No: they must be rendered |
| Merged composite | The whole document, only when Maximize Compatibility was on (resource 1057) | Only for a flat import. At least one third-party writer saved a wrong one |

So an importer can keep the content of most layers from stored pixels. Adjustments, styles, fill layers and text from some writers need a renderer, or the whole file falls back to its flat composite.

### 2.2 By writer

| Writer | What its PSDs carry | What is lost at the source |
|---|---|---|
| Photoshop | Everything in the inventory (report 1) | — |
| Photopea | Its own documents are PSDs, so probably the richest files after Photoshop's (inferred) | Knockout; CMYK is only a preview; styles are approximations |
| Illustrator (Export As PSD) | With Maximum Editability, top-level layers as groups and live opacity and blend modes; horizontal and vertical point type as type; compound shapes as shape layers only in a top-level layer with matching appearance | Gradients, effects, appearance stacks, clipping paths and live-shape parameters become pixels. Anything nested deeper than 5 levels is merged |
| Fresco | Pixel layers and blend modes; Brightness/Contrast, Hue/Saturation and Color Balance as adjustment layers. Groups, masks and clipping probably in Photoshop's encoding (unverified) | Probably live oil and watercolor state and reference layers (inferred). Vector layers arrive as smart objects or pixels (reports conflict) |
| Procreate | Layers, names, opacity, visibility, blend modes; probably clipping | Text probably rasterized; reference layers. Its global layer-mask block is malformed |
| Clip Studio Paint | Groups including "Through", masks with density and feather, clipping including on folders, Levels as an adjustment. Text as pixels, editable type, or both | Vector layers, fill layers, tones, frame borders, 3D and paper as pixels. Glow Dodge and Add (Glow) as `div `/`lddg` with Transparency Shapes Layer off |
| Krita | Groups, pass-through, shape layers (live data for rectangles and ellipses), basic text, fill layers, one transparency mask per layer | Clipping (always written as off), filter, clone and file layers, Krita-only blend modes |
| Affinity | Per-feature choice: rasterize or keep editable. Simple solid shapes as shape layers | Text is rasterized; live filters. With "Rasterize: Nothing", unsupported content is left out |
| SAI 2 | Layers, folders, opacity, modes, clipping | Text, shapes and linework as pixels. Its normal modes need Transparency Shapes Layer off |
| Sketchbook, Infinite Painter, Painter, Rebelle, ArtRage, Concepts | Layers and most blend modes; Painter drops groups; Concepts writes pixels only | App-only blend modes become Normal; paint simulation state |

**Quirks every importer meets**
- **The composite.** Rebuild it from the layers rather than trusting the stored one.
- **Pass-through** is stored in the group's `lsct` divider, not in its layer record.
- **Pass-through that renders isolated.** Photoshop renders a Pass Through group isolated when its Fill is below 100%, it has styles or Blend If, or it is a clip base holding an adjustment (PhotoCraft, from psd-tools files; report 7).
- **Clipped folders.** Clip Studio clips folders, which Photoshop does not render.
- **Names.** Some names are in Shift-JIS; prefer `luni`.
- **Malformed blocks.** Procreate, Clip Studio and others write blocks that must be parsed defensively.
- **Transparency Shapes Layer off** (`tsly` = 0) changes how layer transparency enters the blend.

---

## 3. How other importers handle PSD

| Feature | Best handling found | Typical handling |
|---|---|---|
| Groups, pass-through | Affinity, Krita, GIMP: exact. Photopea keeps groups; its pass-through is unverified | Paint.NET flattens the tree; Painter drops groups |
| Clipping | Photoshop on iPad; Rebelle | GIMP emulates it with groups; Krita drops it (bug 350114, still open). Photopea is undocumented |
| Layer masks | Photopea keeps density and feather | Corel bakes density and feather; Paint.NET multiplies masks into alpha |
| Vector masks | Photopea, Krita 5.3 | GIMP rasterizes them |
| Fill opacity | Not documented by any importer; Affinity has a native fill control | Unverified, or dropped (Paint.NET) |
| Blend If, knockout | Photopea: Blend If only | Dropped everywhere; Photopea's developer declined knockout as undocumented |
| Adjustment layers | Photopea; Affinity and Pixelmator for some types | Krita drops them; GIMP shows empty layers; Clip Studio misreads values |
| Layer styles | Photopea, Affinity, Pixelmator, Krita: approximate | GIMP 3.2 keeps drop shadow, inner shadow and outer glow as filters; Clip Studio, Painter and Paint.NET drop them |
| Shape layers | Photopea with live-shape parameters; Pixelmator; Krita 5.3 | Rasterized |
| Text | Photopea (keeps the original font name when substituting), Pixelmator, PHOTO-PAINT; Krita and Affinity offer editable or pixels | Rasterized (Clip Studio, Procreate, Sketchbook, GIMP 3.2) |
| Smart objects | Photopea: embedded editable, smart filters partly; Affinity: optional embedded document | Rasterized; Fresco and Photoshop on iPad keep them read-only |
| CMYK, Lab | Krita and Corel keep them native | Converted to RGB (Clip Studio, Photopea, Painter, Elements) |
| Layer comps | Photopea; Illustrator picks one at import | Dropped |

**Patterns worth copying**
1. **Keep, don't drop.**
   - Fresco groups unsupported layers into a read-only "Photoshop preview object" with their pixels; Photoshop on iPad keeps smart objects it cannot edit.
   - GIMP stopped dropping unsupported layers in 2024, because dropping them broke clipping groups.
2. **One notice, by category, with the outcome.** GIMP's Compatibility Notice says, for example: "Adjustment layers are partially supported. Unsupported adjustment layers will show up as empty layers." It also marks each blend mode as exact or approximate.
3. **The fallback ladder.** From best to worst:
   1. exact mapping;
   2. approximate mapping with a warning;
   3. a fixed, non-editable conversion;
   4. stored pixels;
   5. a named placeholder that keeps the stack;
   6. silently dropping the feature;
   7. the composite only.
4. **Round-trip data.** GIMP keeps unknown document resources and duotone data for re-export. PhotoCraft keeps every unknown layer block and global block and writes each back while it still matches its layer (report 6). Libraries do too: craft-psd keeps unknown blocks byte-exact, and ImageMagick keeps extra blocks as raw data.
5. **Limits first.** Check dimensions, layer count and decoded bytes before decoding anything. Mobile apps cap layers by RAM, for example Procreate's 11 layers at 8192² on an 8 GB iPad.

---

## 4. Capability map

Columns:
- **Today:** what the code does now.
- **Slot:** where the feature would live, or "none".
- **Class:**
  - **Have:** supported now.
  - **Planned:** a documented slot.
  - **New:** additive vocabulary without a design yet.
  - **Decide:** see section 5.
  - **Out:** not promised; rasterize or drop with notice.

Evidence for every row is in report 5.

### 4.1 Document

| Capability | Today | Slot | Class |
|---|---|---|---|
| RGB 8/16/32-bit | Working RGB spaces; U8, U16, F16, F32 storage; float requires Linear blending | — | Have. Map Photoshop's 0–32768 16-bit range |
| Grayscale, Bitmap | Grayscale and two-tone paint layers in an RGB document | — | Have, as layer modes |
| CMYK, Lab | RGB documents only; image sources can be CMYK. An importer would convert to RGB | Typed color contracts and an output-profile record ([extensions §4.9](object-content-extensions-research.md#49-document-level-additions)) | Planned. Native editing needs a new compositor |
| Duotone, Indexed, Multichannel | — | None | Out: convert, and keep duotone curves only if export ever needs them |
| ICC | Built-in working spaces; image source profiles | A custom working profile would be a new composition field | New |
| Size | 131,072 px per side with no fixed tile count; 4,096 layers. Releases that admitted 32,768 px open larger documents read-only | — | Have for PSD (30,000 px). PSB up to 300,000 px: refuse or downscale at admission |
| Resolution | Exact rational per axis | — | Have |

### 4.2 Structure

| Capability | Today | Slot | Class |
|---|---|---|---|
| Groups, pass-through | Isolated and pass-through stacks | — | Have |
| Clipping onto layers and groups | Bases: paint, image and isolated groups. Groups can clip, so Clip Studio's clipped folders also fit | — | Have |
| Clipped adjustment acting on the run | Unsupported: an adjustment cannot clip and ends a run | A later definition of `clip` on adjustments | New: the format plan leaves `clip` on adjustments open for this meaning (5.3). PhotoCraft runs a clipped adjustment on the base plus the clipped layers below it |
| Fill layer as a clipping base | Generators cannot be bases | Same combination rule | New |
| Artboards | One composition and one output are editable; more open read-only | Additional outputs with a region, or one composition per artboard | Planned |
| Frames (Frame tool) | — | Occurrence `frame` naming a vector object | Planned |
| Locks: transparency, all | `alpha_locked`, `locked` | — | Have |
| Locks: pixels, position, artboard | — | Copy-safe ancillary record | Decide (5.2) |
| Color labels, linked layers | — | Copy-safe ancillary record | Decide (5.2) |
| Names, visibility, layer IDs | Names and visibility kept; IDs are Capy's own | Photoshop IDs only if export needs them | Have |

### 4.3 Blending

| Capability | Today | Slot | Class |
|---|---|---|---|
| 24 of Photoshop's 27 modes | Same names; Linear Dodge is `add` | — | Have; numeric parity unchecked |
| Soft Light in Perceptual documents | Perceptual documents, which are 8- or 16-bit, use `2ab + a²(1 − 2b)` and, above a 0.5 source, `√a` throughout. PhotoCraft's Photoshop curve uses the W3C cubic for backdrops below 0.25 (report 7) | The existing name | Parity: check against a Photoshop fixture |
| Darker Color, Lighter Color | — | Blend names ([extensions §4.8](object-content-extensions-research.md#48-layer-and-occurrence-additions)) | Planned |
| Dissolve | — | A new blend name with a fixed noise definition; PhotoCraft hashes the document position | New |
| Photoshop's 32-bit Soft Light | Float documents use W3C Soft Light | A new blend name | New |
| Fill opacity | One `opacity` | Occurrence `fill_opacity` | Planned. Its rule for the eight special modes is fixed when it ships; PhotoCraft pulls the source toward each mode's neutral color |
| Blend If | — | An occurrence field; its tonal domain is fixed when it ships. PhotoCraft uses 8-bit ranges at every depth and gray = (30R + 59G + 11B)/100 | New |
| Knockout, Blend Clipped Layers as Group off, Blend Interior Effects, Mask Hides Effects | Fixed to Photoshop's defaults | Flags whose absence means today's behaviour | New |
| Transparency Shapes Layer off | Fixed on | Same kind of flag, or Clip Studio's glow modes as blend names | New; needed for comic files (6) |
| Channel restrictions | — | — | Out |

### 4.4 Masks

| Capability | Today | Slot | Class |
|---|---|---|---|
| Raster mask: enabled, linked, inverted, offset, default outside | One `mask` slot, 8 or 16 bit | — | Have |
| Density, feather | — | Mask-use fields (photo roadmap LYR-4) | Planned |
| Vector mask | — | A separate field naming a vector object. The `mask` slot cannot hold both kinds, and Photoshop allows both on one layer | Planned; choose the field (6) |
| Shared smart-filter mask | Each attached effect has its own mask | Wrapper hypothesis in the [earlier record](psd-and-layer-styles-research.md#a-possible-shared-smart-filter-mask-mapping) | New |

### 4.5 Adjustments and fill layers

All of Photoshop's 16 adjustment types have a Capy filter of the same purpose, and adjustment layers become effect occurrences with opacity, blend and mask. Report 5 has the full table.

| Gap | Class |
|---|---|
| Curves: Capy interpolates with monotone Hermite, Photoshop with its own spline | New choice; until then, approximate |
| Hue/Saturation ranges: center, width and feather instead of Photoshop's four sliders | Conversion, approximate at the edges |
| Brightness/Contrast Legacy | New choice |
| Gradient Map and Gradient Fill: midpoints, noise gradients, dither, reverse and separate opacity stops (Capy interpolates premultiplied stops). Photoshop's Perceptual, Linear, Classic and Smooth methods (report 1) need checking against Capy's interpolation | New data version with a converter (allowed); new choices |
| Gradient Fill styles Angle and Diamond | New choices |
| Color Lookup: 3DL and CSP formats, device-link and abstract profiles | Convert to Capy's 3D LUT; profiles are New |
| Clarity, Dehaze and Grain (Photoshop 27.3) | Unknown encoding; Out until documented |
| Pattern fill | Planned pattern generator using image inputs for effects |

### 4.6 Layer styles

| Capability | Today | Slot | Class |
|---|---|---|---|
| Drop and inner shadow, outer and inner glow, bevel and emboss, satin, color, gradient and pattern overlays, stroke; up to 10 instances of five kinds; global light; style scale | None. Attached effects run in sequence, their alpha feeds clipping, and a base's effects run before its clipped layers merge, all of which is wrong for styles | Composited effects ([styles record](psd-and-layer-styles-research.md#composited-effects)): a new attachment value with a source, a placement and new built-in programs | Decide (5.4). The evaluation order relative to mask, clipping, Fill and Opacity is set out in the styles record from PhotoCraft's compositor |

### 4.7 Vector content

| Capability | Today | Slot | Class |
|---|---|---|---|
| Shape layers: path, solid, gradient or pattern fill, stroke | Vector layers: paths with a color fill and a color stroke ([vector records](../reference/capy-package.md#vector-records)) | Gradient and pattern are new paint kinds | Have for solid color; Planned for the rest |
| Per-subpath combine, subtract, intersect, exclude | — | A boolean recipe with its result computed at import, which needs a Bézier boolean engine | Planned |
| Live shapes: rectangle with four radii, ellipse, line, polygon and star | Rectangle with four radii, ellipse, polygon and star recipes | Line is plain geometry; the encoding of Photoshop's polygon and star is undocumented | Have, except Photoshop's own polygon and star encoding |
| Stroke alignment, dashes, caps, joins, miter limit | Centered strokes with caps, joins, miter limit and width profiles | Stroke alignment and dashes are later stroke properties | Have for caps and joins; Planned for the rest |
| Gradient and pattern strokes | — | Paint kinds | Planned |
| Saved paths, work path, clipping path | — | None. Hidden vector layers, or a paths record | New; choose when import ships |

### 4.8 Text

| Capability | Today | Slot | Class |
|---|---|---|---|
| Point and box text, style runs, paragraph settings, vertical text, text on a path | — | A required Text item in a vector object ([extensions §4.10](object-content-extensions-research.md#410-text)) | Planned |
| Warp text (15 styles) | — | Envelope recipe with stored result | Planned |
| Named character and paragraph styles | — | Document styles | Planned |
| Kinsoku and MojiKumi sets, tsume, hanging punctuation, composer choice | — | Paragraph properties | New; matters for manga lettering |
| Anti-alias modes (sharp, crisp, strong, smooth) | — | A text property, or approximate | New |
| Faux bold and italic, OpenType flags, tracking, kerning, baseline shift | — | Style-run properties | Planned |
| Fonts | — | Font descriptor; Photoshop names fonts only. Keep the original name when substituting, as Photopea does | Planned |

### 4.9 Smart objects

| Capability | Today | Slot | Class |
|---|---|---|---|
| Embedded raster | Image object with an F64 affine | — | Have |
| Perspective (four-corner transform) and warp mesh | Affine only for objects; mesh warp exists for paint | A required image property, reusing the paint warp's Bézier mesh | Planned |
| Embedded PSD, PSB, AI or PDF | — | Placed document with a cached raster | Planned |
| Linked files | — | Embed at import | Out by policy |
| Smart filters with per-filter blend and opacity | Attached adjustments in order, each with blend, opacity and mask | — | Have, except the shared mask (4.4) and the mask order: Photoshop applies the layer mask after the filters, Capy before them |
| Smart filters Capy lacks (Liquify, Camera Raw, Puppet Warp…) | — | Bake from stored pixels | Out |

### 4.10 Other data

| Capability | Today | Slot | Class |
|---|---|---|---|
| Alpha channels | Saved selections, contour or 4/8-bit coverage | 16-bit coverage is a new depth value | Have; New for 16-bit |
| Spot channels | — | Spot colors (4.1) | Planned |
| Guides | Straight rulers | — | Have |
| Layer comps | — | A document record; an ancillary record fits | Planned |
| Slices, notes, color samplers | — | Slices are planned records; notes fit an ancillary type | Planned / New |
| Frame animation, video timeline, 3D | Effect phases only | — | Out: import the current frame |
| XMP, EXIF, IPTC | Kept byte-exact | — | Have |
| Content Credentials, generative-layer metadata | — | Records, if provenance is ever kept | New |
| Unknown PSD blocks | No contract | Not needed (5.2) | Out |

---

## 5. Format decisions

The format shipped in 1.0.15, and readers from then on treat data they do not know by the [package contract](../reference/capy-package.md#object-records-and-defaults). Released readers can't change, so each answer below helps only the versions after the one that adopts it.

### 5.1 Whole-document read-only

- **The problem.**
  - Any unknown required field, type or value makes a reader open the whole document read-only (Preserved). `capy.occurrence/3` has a closed field set.
  - Nearly every PSD feature in section 4 marked Planned or New arrives as required data: composited effects, Fill opacity, vector masks, text, Blend If, the advanced flags, knockout, warped images and placed documents.
  - So every such file opens read-only in every version released before the feature. A whole comic page becomes read-only because one layer has a drop shadow.
- **What exists.** Vector layers have a layer-local answer: a `capy.vector-object/1` record may carry a `fallback` image. A reader that can't decode its items opens that one layer as a locked image object, keeps its data byte for byte and leaves the rest editable ([vector records](../reference/capy-package.md#vector-records)).
- **What is open.** Occurrences have no equivalent, so styles, Fill opacity and the other occurrence fields still make the whole document read-only.
- **Options:**
  1. **Keep whole-document Preserved for occurrences.** Simple, and correct about what an older version can show. It relies on people updating, and the tablets and desktops a person uses may run different versions.
  2. **A fallback for an owner unit,** like the vector one. The owner, its composited effects and its clipped layers would be shown locked from a stored image, and the rest of the document stays editable.
     - Writers store the fallback only for units that use features later than the reader's.
     - An edit elsewhere keeps the locked unit byte-exact.
     - It must state when the fallback goes stale, as the vector fallback does.
- **Recommendation:** add option 2 before the first PSD-driven occurrence field ships. It is the only way to give imports with styles a graceful path in older versions.

### 5.2 Presentation-only properties

- **The problem:** unknown fields in a required record make the document read-only. A color label or position lock added later must not do that to every older reader.
- **Policy:** presentation and editing aids go in copy-safe ancillary records that name their occurrence. That covers color labels, pixel, position and artboard locks, linked-layer groups, layer comps, notes and Photoshop layer IDs.
  - Older readers keep these records while the occurrence exists, and ignore them for rendering.
  - They lose them on Duplicate, which is acceptable.
- **No format change.** The existing ancillary rules support this. None of these properties has shipped, and neither the package contract nor the format plan states the policy yet. It needs stating there, so that nobody adds such properties as occurrence fields.
- **Recipes over a layer's content.** Some later records would describe a layer's content, such as a baked style kept beside its pixels or a smart object's source. The package contract says copy-safe records may depend only on the identity of what they reference. Such records can still be kept if they carry a fingerprint of the content they describe, as vector live-shape recipes do. A reader that knows the type then drops a stale one. The contract needs that convention written down when the first such record ships.

### 5.3 Clipped adjustments

- **Resolved.** The scene index rejects an adjustment with clip attachment as unsupported (`crates/layer-core/src/authored/scene.rs:56`). The [format plan](../development/capy-format.md) now says the same and leaves the meaning to a later version.
- **Photoshop's meaning:** a clipped adjustment acts on the composite of its clipping run (base plus earlier clipped layers), inside the base's alpha. PhotoCraft runs it on the base's buffer, which holds exactly that (report 7).
- **Capy's nearest form** is an adjustment attached to one owner, which acts before the clipped members are combined. That is a different meaning.

### 5.4 Composited effects and the illustration filters

- **The conflict.** The [illustration filter plan](../development/illustration-filters-proposal.md) adds Drop Shadow, Outer Glow, Inner Shadow, Inner Glow, Long Shadow, Bevel/Relief and Satin as ordinary filters on the attached chain. On that chain a shadow on a clip base widens the clip shape and takes the owner's blend mode. A later effect processes it too, and it sits under the base's clipped layers. Photoshop's styles do none of these.
- **Why it can't wait.** Built-in IDs and parameter keys are permanent once released. Shipping these filters first and composited effects later leaves two of each.
- **Recommendation:** settle the composited-effect relationship and its record ([styles record](psd-and-layer-styles-research.md#composited-effects)) before those filters ship. Their behaviour and controls from the illustration plan carry over to composited programs unchanged.

---

## 6. Gaps by impact on real files

| # | Gap | Who hits it | Simplest addition |
|---|---|---|---|
| 1 | Layer styles | Designers and comic letterers: stroke, drop shadow and color overlay are common (report 1) | Composited effects ([styles record](psd-and-layer-styles-research.md#composited-effects)); until then, import the layer without them and say so |
| 2 | Clipped adjustments on clipping runs | Anyone clipping a Curves or Hue/Saturation adjustment to a character or object, a common use of clipping (inferred) | Define `clip` on adjustments as acting on the run composite within the base's coverage |
| 3 | Fill opacity | Anyone using styles; glow and dodge layers | `fill_opacity` on occurrences, with the eight-mode rule |
| 4 | Text | Letterers, designers, manga | The planned Text item, plus CJK composition and anti-alias properties; stored pixels until then |
| 5 | Shape layer paint, vector masks | Designers, logo work | Gradient and pattern paint, stroke alignment and dashes on the existing vector layers; a vector-mask field; a Bézier boolean engine for subpath operations |
| 6 | Transparency Shapes Layer off | Clip Studio comic artists using Glow Dodge and Add (Glow); SAI files | A flag for the off case, or Clip Studio's glow modes as blend names that the importer selects |
| 7 | Blend and adjustment parity | Everyone using Soft Light; photographers, colorists | Check Soft Light against a Photoshop fixture; new choices for Photoshop's Curves spline, Legacy contrast and gradient interpolation; a gradient data version with midpoints and opacity stops |
| 8 | Smart objects with perspective or warp, or a masked spatial filter | Mockups, design | The planned non-affine image property; a shared filter mask applied with the layer mask after the filters; stored pixels until then |
| 9 | CMYK documents | Print and comic print | Convert to RGB on import with a notice. Native CMYK is a separate compositor project |
| 10 | Mask density and feather | Retouchers | Mask-use fields |
| 11 | Blend If | Retouchers, photographers | An occurrence field with a defined tonal domain |
| 12 | Artboards | UI and product designers | Output regions; until then, one group per artboard on one canvas |
| 13 | Pattern fills, overlays and strokes | Designers | Pattern generator and pattern paint |
| 14 | Dissolve, Darker and Lighter Color | Occasional | Blend names |
| 15 | Saved paths, layer comps, labels, locks, slices | Occasional | Section 5.2 records; a paths record |

Out of scope by design:
- knockout and channel restrictions (rare; flags are possible later);
- linked files;
- duotone, indexed and multichannel editing;
- timeline, video and 3D;
- Photoshop-only smart filters.

The importer rasterizes or drops these with a notice.

---

## 7. Illustrator and Fresco

**Illustrator**
- **PSD is a lossy route.** Export As PSD rasterizes gradients, effects, appearance stacks, clipping paths and live shapes, and keeps only point type and some compound shapes editable.
- **PDF should keep the vector art.** An `.ai` saved with "Create PDF Compatible File" contains a full PDF copy, and PDF export can keep top-level layers. Reading that copy should give paths, gradients, transparency groups, soft masks and clipping, with effects and symbols already expanded (inferred from the PDF model, not tested).
- **Mapping.** The [extension research](object-content-extensions-research.md) maps PDF's model, including knockout groups, soft masks, shadings, patterns, spot colors and overprint, onto Capy's planned slots.
- **What's missing is the importer.** The [vector phasing](vector-layers-research.md#8-phasing) has SVG import in V2, and §7.8 there says only that PDF and AI import "come later" (hayro). Scheduling a PDF-content importer after V2 is the way to bring Illustrator artwork across.

**Fresco**
- **What carries over.** Its PSD export carries pixel layers and Photoshop's blend modes. Fresco has groups, layer masks and clipping masks, probably written in Photoshop's own encoding (unverified). Its three adjustment types (Brightness/Contrast, Hue/Saturation, Color Balance) round-trip to filters Capy has.
- **What probably doesn't** (inferred): live oil and watercolor become plain pixels, and reference layers have no PSD equivalent.
- **Vector layers.** User reports conflict on whether they arrive as smart objects or pixels, and recent reports describe wrong scale and position. PDF export keeps them as editable shapes, so the PDF route applies to Fresco vectors too.
- **Fresco's own format** is a cloud document with no public specification.
- **To settle:** test files from current Fresco versions.

---

## 8. Import design

**Placement.** The import pipeline in the [earlier record](psd-and-layer-styles-research.md#import-into-the-capy-format) stands: bounded parsing off the input path, shared conversion, then admission before the document replaces anything. The rules below add fallback and notice behaviour.

**Fallback rules**
1. **Never drop a layer.** A layer Capy cannot edit becomes an image layer of its stored pixels, under its own name, in its own place in the stack. Clipping runs and masks stay intact around it.
2. **Adjustments.** One Capy cannot map becomes a hidden placeholder that keeps its place, its name and its mask.
3. **Styles.** Until composited effects exist, a layer's styles are left out and the notice names the layer.
4. **Pass Through.** A Pass Through group that Photoshop renders isolated (section 2.2) becomes an isolated group, so Capy's rule that Pass Through groups own no relationships holds. Layers clipped to a Pass Through group make it isolated, and the notice marks the result approximate.
5. **The composite** is used only when a file has no usable layers, never to repair a partial import. PhotoCraft follows the same rule (report 6).
6. **Text and smart objects.** Import editable when Capy can do it faithfully; otherwise use stored pixels.
   - For text, that means its fonts are present and its features are supported.
   - Decide automatically rather than asking, as AGENTS.md prefers better behaviour to settings. Keep the original font names, so a later re-import can do better.
7. **Blend modes.** One without an exact Capy equivalent maps to the nearest mode, and the notice marks it approximate, as GIMP does.

**One notice.** After import, one message lists each category that was approximated, rasterized or left out, with the affected layer count, in plain words. Shared Rust owns its text, in the Fluent catalogs.

**Parsing rules**
- **Limits:** check dimensions, layer counts and decoded sizes before decoding.
- **Structure:**
  - read Unicode names;
  - take pass-through from the section divider;
  - honour Clip Studio's clipped folders.
- **Defensive reads:** tolerate known malformed blocks.
- **Composite:** rebuild it from the layers.

**Libraries and test files**
- **The reader:** [`craft-psd`](https://github.com/storytold/craft-libs/tree/main/crates/psd) (MIT or Apache-2.0, Rust) is the only permissive crate found that covers PSB, 16- and 32-bit, CMYK and raw-block retention. It was PhotoCraft's `photocraft-psd`. It now lives in `storytold/craft-libs` at version 0.1.0, with no dependency on other craft-libs crates at run time.
- **Semantic references:** psd-tools and ag-psd (both MIT). Krita and GIMP are GPL, for behavioural study only.
- **Test files:**
  - photocraft-corpus: 258 Photoshop-rendered files, MIT or Apache-2.0;
  - the psd-tools and ag-psd test sets.
- **Still needed:** sample files written by Fresco, Procreate, Clip Studio Paint, SAI, ibisPaint and MediBang. They must be made by the team or licensed for testing.

---

## 9. Docs that disagreed with the code

Found during the October audit, all since corrected:
- **Clipped adjustments and clipped pass-through groups.** The [format plan](../development/capy-format.md) said clipped adjustments operate on the clipping stack and clipped pass-through groups stay isolated Normal groups. `crates/layer-core/src/authored/scene.rs:56` rejects both as unsupported, as the [authored model](../reference/authored-model.md) states. The plan now matches (section 5.3).
- **Generators as clipping bases.** [The extension format audit](object-content-extensions/01-capy-format-audit.md) §4 listed generators as clipping bases, which `authored/scene.rs` did not allow at that audit's baseline either. The report is corrected.
- **Groups as clipping bases.** [The layers audit](photo-editing-research/08-audit-layers.md) says groups cannot be clipping bases. That was true at its baseline `dac76c20`; isolated groups can now. As a history record it stays unchanged.

---

## 10. Not verified

- **Encodings unknown:**
  - how Fresco and Procreate encode vector layers, masks, clipping and text;
  - ibisPaint, MediBang and Affinity 3 output.
- **Undocumented PSD storage:** generative variations, Dynamic Text, the 27.3 adjustments, variable-font axes, Photoshop's polygon and star live shapes, and `frgb` frame types.
- **Parity:** no blend mode or adjustment has been compared numerically with Photoshop, and Capy's accepted parameter ranges have not been checked against Photoshop's. The Soft Light difference comes from PhotoCraft's comment, not a Capy measurement.
- **Photoshop behaviour:** its layer limit. The style painting order, clip-base styles over clipped layers, and the mask after smart filters come from PhotoCraft's compositor, not from Photoshop directly.
- **Capy's integer rounding.** PhotoCraft rounds the composite to 8- or 16-bit levels after every adjustment layer to match Photoshop. Whether Capy's intermediate composites do the same was not checked.
- **Rows from search extracts:** many Pixelmator, Clip Studio, Corel, Rebelle and Elements rows rest on search extracts or old help pages (marked in reports 3 and 4).
