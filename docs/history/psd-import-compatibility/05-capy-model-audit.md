# Photoshop PSD capabilities in Capy's model, format and plans

[PSD import compatibility](../psd-import-compatibility-research.md) · source report, 2026-11-29

Code and design audit at `e8d8b67ce` for the [PSD import compatibility record](../psd-import-compatibility-research.md). It replaces the 2026-10-16 audit at `af7a22a6a`. File:line references apply to `e8d8b67ce`.

Read-only audit of the repository at `e8d8b67ce`; it edited, built and ran nothing.

**Abbreviations.** Code paths are under `crates/layer-core/src/` unless shown otherwise.
- **AM**: `docs/reference/authored-model.md`
- **PKG**: `docs/reference/capy-package.md`
- **PSDR**: `docs/history/psd-and-layer-styles-research.md`
- **EXT**: `docs/history/object-content-extensions-research.md`
- **PAINT**: `docs/history/object-content-extensions/08-painting-app-content.md`
- **VEC**: `docs/history/vector-layers-research.md`
- **GA**: `docs/history/object-layer-ga-design.md`
- **ROAD**: `docs/development/photo-editing-roadmap.md`
- **FMT**: `docs/development/capy-format.md`
- **PC**: [PhotoCraft at `4a67487a`](https://github.com/storytold/photocraft/tree/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0), cited for how its renderer reproduces Photoshop

**Terms in the last column.**
- **Additive**: a new record type, field, value or choice. The contract allows this (PKG:66-69, 163-173). Older readers open such a file as Preserved, which makes the whole document read-only. The exception is new vector item data in a layer that carries a fallback image (PKG:558-560, 575-582).
- **Combination**: existing values used together in a way that is read as Unsupported today. A later version may define it (PKG:167-172).
- **Redesign**: changes the meaning of an existing field or the envelope.

**No capability needs a redesign.** Two things still need decisions:
- non-RGB document modes need a new compositor, even though the format change is additive;
- the reader rules frozen at 1.0.15 open most later layer features as a whole-document Preserved file; only vector content has a layer-local fallback (see [reader policies](#reader-policies-and-open-model-decisions)).

## Document

| Capability | Today (evidence) | Planned slot | Later addition needs |
|---|---|---|---|
| Color modes | RGB only. Composition `color.space` is srgb, display_p3, adobe_rgb or pro_photo (`color/rgb.rs:6-12`, PKG:324). AM:101 defines it as "Working RGB primaries". Each paint layer has a `color_mode`: full_color, grayscale or two_tone, stored as gray+alpha (`color.rs:22`, PKG:124-129). Images keep their own Gray/RGB/CMYK data and ICC profile (`color/source.rs:56-62`), but CMYK has no alpha (`color/source.rs:72-74`). Palettes are forbidden (PKG:466). The renderer is RGB-only (rendering.md:684). | CMYK, Lab, spot colors and overprint: "typed color contracts and an output-profile record" (EXT:370, GA:1721). FMT:33-34 excludes a universal channel model. Grayscale maps to an RGB document with grayscale layers, Bitmap to two-tone layers. Duotone, Indexed and Multichannel have no slot. | Additive: a new composition field or type, never a new `space` value. It also needs a new compositing evaluator, which is substantial work. |
| Bit depth | U8, U16, F16, F32 (`color/profile.rs:14-22`). Float requires Linear blending (`package/artwork_records.rs:377`). Photoshop's 16-bit range (0–32768) needs mapping on import. No 1-bit depth. | None | 1-bit would be a new depth value (additive). Two-tone layers are the current approximation. |
| Canvas size vs PSB | `MAX_EXTENT` is 131,072 (`lib.rs:120`, `project.rs:76`). Wire sizes are u32, and an oversize composition is Unsupported, not Invalid (`package/artwork_records.rs:374`). There is no fixed tile count or default byte cap (`project.rs:74-75`, PKG:182-187). Readers that admitted 32,768 px and 16,384 tiles, 1.0.15 among them, open larger documents as Preserved (PKG:186-187). PSD's 30,000 px fits; PSB's 300,000 px does not. | None | Admission and renderer work only; no format change. |
| ICC | The working space must be a built-in RGB space. Other profiles live only on images (`source_profile` policy) and on output proofs (PKG:448, AM:107, AM:180-187). Untouched originals convert relative colorimetric without black-point compensation (PKG:402). | None | A custom working profile would be a new composition field (additive). |
| Resolution / DPI | Exact rational per axis, in inch, cm or m (`package/values.rs:167-175`, AM:103). PSD's 16.16 fixed-point values fit exactly. | — | Supported. |

## Structure

| Capability | Today | Planned slot | Later addition needs |
|---|---|---|---|
| Groups | Isolated or `pass_through`; pass-through is allowed only on stacks (`package/artwork_records.rs:457`). The pass-through formula is at AM:366. | — | Supported. |
| Clipping runs | The base is the first unclipped paint, image or vector layer, or isolated group, below (`authored/scene.rs:41-68`, :47).<br>- Groups can clip and can be bases.<br>- Generators (fill layers) can be clipped but cannot be bases.<br>- Pass-through groups can do neither (:47, :56).<br>- An adjustment cannot clip (:56), and an unattached adjustment cannot split a run (:57, :64). It can only attach as `effect` to one owner (:49-54), which may be a clipped member (:61).<br>So Photoshop's clipped adjustment, which acts on the run below it, has no direct form. | No slot; PSDR maps it to `clip` on an adjustment ([composited effects](../psd-and-layer-styles-research.md#composited-effects)). FMT:186-189 keeps a clipped adjustment unsupported so a later version can give it Photoshop's meaning. | Combination: these relationships are read as Unsupported (`package/artwork_records.rs:532`), so a later version can define `clip` on adjustments and generator bases. Until then, restructuring into isolated groups is an untested workaround. |
| Artboards | The editable subset allows exactly one composition and one output (`authored/topology.rs:168-172`, AM:338, 351-354), so a second output opens Preserved. `capy.output/2` has no region or background; export owns delivery size (PKG:109). Outputs cannot act as artboards today. | "Additional outputs" (EXT:361, GA:1720). PAINT:381 routes artboard clipping to `frame`. | Additive: an output region, or one composition per artboard. |
| Frames (Frame tool) | None. Vector objects exist, but the occurrence has no `frame` field (`package/registry.rs:33`). | Occurrence field `frame` naming a vector object (EXT:349, PAINT:349,381). The PSD encoding of frames is unverified (PAINT:103,424). | Additive |
| Locks | `locked` is a lock-all: it blocks paint, move and delete and is inherited from ancestors (`layers.rs:709-722`). `alpha_locked` is the transparency lock, for paint only (`package/artwork_records.rs:464`). Vector paths carry their own ignorable `locked` flag (PKG:588-589). No position-only, pixels-only or artboard lock. | None | Additive field, but see F2. |
| Color labels | None; the occurrence field set is closed (`package/registry.rs:33`). | None | Additive field or ancillary record |
| Linked layers | None. AM:48 "linked duplicate" means a shared source, which is unrelated. | None | Additive |
| Layer IDs | Random 128-bit portable IDs (PKG:28-33). Photoshop's `lyid` is not retained. | — | Keep it in an ancillary record if needed. |
| Hidden layers | `visible` (`authored/artwork.rs:61`); hidden content is kept (AM:74). | — | Supported |
| Layer count | 4,096 occurrences, counting groups, effects and selections (`project.rs:77`, :137). Also 65,536 records and depth 128 (`authored/topology.rs:58`, PKG:177-178), which allows about 62 nested groups (01-capy-format-audit §3). Photoshop's 8,000-layer limit is from memory, not verified. | — | Admission only |

## Blending

| Capability | Today | Planned slot | Later addition needs |
|---|---|---|---|
| Blend modes | 24 modes plus `pass_through` (`layers.rs:163-192`, `package/values.rs:135-140`). Linear Dodge is `add`. Of Photoshop's 27, three are missing: Dissolve, Darker Color and Lighter Color.<br>Soft Light follows the blend space (AM:102): W3C in Linear; in Perceptual `2ab + a²(1−2b)` below a 0.5 source and `2a(1−b) + √a(2b−1)` above (`crates/layer-render-wgpu/src/blend_modes.wgsl:48-52`), which rendering.md:776-778 calls Photoshop's. PhotoCraft's Photoshop Soft Light, measured on psd-tools' `rgb-blend-modes.psd`, uses the W3C D(cb) curve in the upper half: the cubic `((16b−12)b+4)b` below backdrop 0.25, √ above. With √ throughout, dark backdrops came out up to 20 levels too light ([PC `blend.rs:460-473`][pc-soft]).<br>Float documents leave modes defined only on [0, 1] out of their menus (rendering.md:760-773). | Darker and Lighter Color: EXT:354. Dissolve: no slot. | New blend names (additive). Dissolve needs a fixed noise definition. A different Perceptual Soft Light changes what a saved name means (PKG:390). |
| Fill opacity | None; there is one `opacity` (`authored/artwork.rs:62`). | Occurrence `fill_opacity`, "once layer styles exist" (EXT:351, PAINT:396). | Additive. Even without styles, Fill differs from Opacity for eight modes, so exact import needs it. |
| The eight special Fill modes | All eight modes exist as blend names; their Fill behavior is not modelled. | No slot | Must be fixed in the fill-opacity contract when it ships; it cannot change afterwards. |
| Blend If | None | ROAD:112 (LYR-3, M7), with no format design. Tonal-ramp math exists (photo-editing-research/08-audit-layers.md:152-170). | Additive field. Its domain (encoded gray or linear) must be fixed when it ships. |
| Knockout | None | Only as a vector Group property (EXT:232). PAINT:418 rules layer knockout out of scope. | Additive |
| Blend Clipped Layers as Group | Always on: the base's opacity and blend apply to the finished run (GA:797-804). | Out of scope (PAINT:418) | Additive flag, defaulting to the current behavior |
| Blend Interior Effects as Group | Not applicable without styles. | Out of scope (PAINT:418). PSDR applies Fill after the inside styles for it ([composited effects](../psd-and-layer-styles-research.md#composited-effects)). | Additive, with styles |
| Transparency Shapes Layer | Effectively on: effects follow alpha. | No slot | Additive |
| Layer/Vector Mask Hides Effects | Not applicable without styles. In Photoshop the option concerns styles: they derive from the masked shape unless it is on ([PC `composite.rs:520-531`][pc-hide]). Attached effects are a separate question (see Smart filters). | No slot | Additive, with styles |

## Masks

| Capability | Today | Planned slot | Later addition needs |
|---|---|---|---|
| Raster masks | One `mask` slot: a coverage source with `default_coverage`, used with enabled, linked, inverted and offset (`authored/artwork.rs:87-100`, `package/artwork_records.rs:459`). Depth is u8 or u16 (PKG:469-471). | — | Supported |
| Density, feather | None | ROAD:113 (LYR-4, M7) | Additive mask-use fields |
| Linked / disabled | Yes | — | Supported |
| Vector masks | None; out of GA scope (GA:122). `mask.source` names only a coverage source (`authored/artwork.rs:95`), not a vector object. | "A new mask field, or a known type in `mask.source`" (EXT:350). PAINT:346 notes Photoshop needs a raster and a vector mask on one layer. | Additive. The slot choice is still open; `mask.source` alone cannot hold both. |
| Masks on groups and adjustments | Yes, on any occurrence except saved selections (PKG:347-349) and Paper (AM:89-90). | — | Supported |
| Several masks per layer | One slot | Only the `frame` and vector-mask fields | Additive |
| Filter masks | Each attached effect can have its own mask; there is no shared Smart Filter mask. | A wrapper-group hypothesis, untested ([PSDR](../psd-and-layer-styles-research.md#a-possible-shared-smart-filter-mask-mapping)) | Restructuring today; additive later |

## Adjustment and fill layers

Adjustment layers become effect occurrences with their own opacity, blend and mask. The catalog has 57 filters, 54 adjustments and 3 generators. Line numbers are in `assets/filters/manifest.json`.

| Photoshop | Capy built-in (line) | Gaps |
|---|---|---|
| Brightness/Contrast | `brightness_contrast` (126) | No Legacy choice |
| Levels | `levels` (87), per channel | — |
| Curves | `curves` (27): RGB plus three channel curves, at most 32 points (PKG:192-193) | Monotone Hermite interpolation (PKG:393), not Photoshop's spline |
| Exposure | `exposure` (472): exposure, offset, gamma | — |
| Vibrance | `vibrance` (507) | Adds a `protect_skin` toggle |
| Hue/Saturation | `hue_saturation` (154): master, six ranges, colorize | Ranges use center/width/feather instead of Photoshop's four sliders |
| Color Balance | `color_balance` (386) | — |
| Black & White | `black_white` (540), with tint | — |
| Photo Filter | `photo_filter` (264) | — |
| Channel Mixer | `channel_mixer` (337), with monochrome | — |
| Color Lookup | `color_lookup` (368): a 3D LUT of at most 65³ (PKG:192-193), read from `.cube` (`lut3d.rs:176`) | No ICC device-link or abstract profiles; 3DL/CSP need conversion |
| Invert | `invert` (213) | — |
| Posterize | `posterize` (634) | — |
| Threshold | `threshold` (228) | — |
| Gradient Map | `gradient_map` (604) | No midpoints, dither, reverse or noise |
| Selective Color | `selective_color` (282), relative/absolute | — |
| Solid fill | `solid_color` (2085), a generator | — |
| Gradient fill | `gradient_fill` (2154): linear, radial and reflected (2171), with angle, scale and center | Missing Angle and Diamond styles and noise gradients. No midpoints (`gradient.rs:4-14`). Stops interpolate premultiplied (PKG:399), unlike Photoshop's separate opacity stops. |
| Pattern fill | None. The paper `texture` is gray height data (PKG:370-375). | Planned: a "pattern fill generator ID" (PAINT:393), using the planned image inputs for effects (PKG:287-290). |

- **Additions:** new choices such as `angle` or `diamond` are additive (PKG:982-984). Midpoints and noise change the gradient value, so they need a parameter-data version with a converter (PKG:244-267); that is allowed.
- **Data versions:** of the built-ins above, Gradient Map, Gradient Fill, Posterize and Threshold use data version 2 and the rest version 1 (`package/effect_records.rs:79`).
- **Not verified:** numeric parity with Photoshop for any of these.

## Layer styles

- **Today:** no style record and no shadow, glow, stroke, satin or bevel built-in (none among the 57 filters; Emboss is an image filter, not Bevel).
  - Attached effects run one after another on the masked owner, before its clipping run is merged, and their alpha becomes the clip shape (layer-clipping-and-effects.md:18-23, AM:372-373).
  - Photoshop, as PhotoCraft renders it, merges a clip base's clipping run into the base before its styles, so the base's interior styles (overlays, inner stroke) paint over its clipped layers ([PC `composite.rs:579-593`][pc-run]). The clip shape is the base's masked alpha, which styles never change ([PC `composite.rs:743-746`][pc-shape]).
  - So attached effects are wrong for styles: a shadow's alpha would widen the clip shape, interior styles would sit under the clipped layers, and there is no shared untouched source ([PSDR](../psd-and-layer-styles-research.md#what-capys-existing-chain-actually-does)).
- **Planned:**
  - PSDR proposes composited effects: a new attachment value whose program reads the owner's shape and paints behind, inside or over it, shown collapsed as a badge ([recommended direction](../psd-and-layer-styles-research.md#recommended-direction)). It keeps the earlier owner-held style list as the alternative.
  - EXT:352 and PAINT:395 say only "Effect IDs"; ROAD:124 places styles in M8 (LYR-8).
  - No wire design exists.
- **Later:** additive (a new field or attachment value plus new built-ins). Where style output sits relative to the mask, the clipping run, fill opacity and knockout is still a model decision.

## Vector

A vector layer is an Object layer whose occurrence names a `capy.vector-object/1`, with its items in `capy.vector-items/1` record chunks (`package/registry.rs:37,45`, `authored/vector.rs:765`, AM:214-237, PKG:536-617). A reader that cannot decode a layer's items opens that layer from its `fallback` image, locked (PKG:575-582).

| Capability | V0 today | Later addition needs |
|---|---|---|
| Shape layers | A path holds cubic subpaths, a nonzero or even-odd fill rule and an ordered list of fills and strokes. The only paint is a portable color. Strokes have width, butt/round/square caps, miter/round/bevel joins, a miter limit and an optional width profile (PKG:584-597, `authored/vector.rs:280-296`). Vector layers can be clipping bases and own effects (`authored/scene.rs:47`). | Supported for solid-color shapes |
| Subpath combine modes | No per-subpath combine, subtract, intersect or exclude; one fill rule covers the path (PKG:586-587). PSD stores no result, so import needs a Bézier boolean engine or a boolean recipe (EXT:544, PAINT:383). | Additive: a recipe kind, with a fallback for older readers |
| Live shapes | Rectangle with four corner radii, ellipse, polygon and star, as an ignorable recipe with a fingerprint (`authored/vector.rs:362-376`, PKG:603, 608-617). Photoshop's `vogk` covers more kinds, such as lines (PAINT:384). | Additive kinds |
| Stroke alignment | Centered (VEC:567). A width profile can weight the two sides unequally (PKG:602). Inside and outside are later stroke properties (VEC:569), defined as twice the width clipped to the fill (EXT:274). | Additive; the definition is fixed when it ships |
| Dashes | None (VEC:569). Planned as arrays in absolute units or stroke widths (EXT:271-273). | Additive |
| Gradient and pattern fills and strokes | Color is the only paint kind (PKG:591-592). Gradients and patterns are later paint kinds (VEC:563, EXT:254-267, :280). | Additive paint kinds |
| Saved paths (image resources 2000–2998, clipping path) | **No slot.** Saved selections hold polygon contours only (PKG:334), and vector items always render. | Needs a model decision |

## Text

- **Today:** none; the vector vocabulary has no text kind (`package/vector_numbers.tsv`).
- **Planned (EXT §4.10, :377-413):** Text is a required leaf item in a vector object.
  - Point, area, on-path and threaded text (EXT:483); text on a path uses geometry the item owns.
  - Style runs with a style table, spans, and per-paragraph settings.
  - Writing mode on the item, which covers vertical text.
  - Font descriptor, an optional `capy.font/1` resource or a name-only form (PAINT:403), and a stored glyph result.
  - Warped text is an envelope recipe (EXT:315, PAINT:400); named styles come later (EXT:366).
- **Later:** additive. A vector layer that uses a later vocabulary number needs a fallback image (PKG:558-560), so readers since 1.0.15 show such a layer locked from that image instead of opening the whole document as Preserved, which EXT:377-379 assumed. The text rules freeze with the first text release (EXT:380-382).

## Smart objects

| Capability | Today | Planned slot | Later addition needs |
|---|---|---|---|
| Embedded raster | Image object: an immutable image, an F64 affine and nearest or linear sampling (AM:197-212). Several objects can share one image. Only decoded samples are kept, not the original file bytes (AM:180-181). | — | Supported for pixels |
| Embedded layered document (PSB/AI) | None | "Placed document" with a cached raster (EXT:228); many-use definition plus Instance (PAINT:405, GA:1716) | Additive |
| Linked files | None | Excluded by policy; imports embed (EXT:222, :603; PAINT:415) | None |
| Warp / perspective | Affine only. Perspective and mesh exist only as destructive paint operations (GA:133-135). | "Required image property" (PAINT:404, GA:1713) | Additive |
| Smart filters | Attached adjustments on the image layer, bottom to top, each with its own opacity, blend and mask (AM:372-382), matching Photoshop's filter order and per-filter blending. The owner mask applies before the chain (AM:372-373), so a spatial filter softens the mask edge. Photoshop masks after its smart filters: PhotoCraft renders them into the smart object's cached pixels ([PC `rendering.rs:610-619`][pc-smart]), and its compositor applies masks afterward ([PC `composite.rs:363-382`][pc-mask]). | A mask after the chain and the shared filter mask have only a wrapper-group hypothesis ([PSDR](../psd-and-layer-styles-research.md#a-possible-shared-smart-filter-mask-mapping)). | Additive |

## Other

| Capability | Today | Planned slot | Later addition needs |
|---|---|---|---|
| Channels / saved selections | Saved-selection layers hold contours or u4/u8 pixel coverage (PKG:334, :447). Overlay color and opacity are working state and are not saved (AM:81-82). No 16-bit and no spot channels. | Channel selections: ROAD:111 (SEL-8). Spot colors: EXT:370. | Additive: a u16 depth value; new spot types |
| Guides | `capy.guides/1` holds straight, parallel and radial drawing rulers (`rulers.rs:9-22`). The Inkscape mapping turns guides into straight rulers (EXT:459). | VIEW-4 (ROAD:128) | New ruler kinds are new values |
| Slices | None | Records (EXT:368) | Additive |
| Layer comps | None | Document record (EXT:367, PAINT:406) | Additive; an ancillary record fits |
| Annotations | No defined type. An ancillary copy-safe note is the reference test fixture (PKG:942). | None | Additive ancillary type |
| Timeline / animation | Effect phases only, "not a seekable timeline" (AM:543). | Typed tracks (GA:1723); held cels (FMT:568); out of scope (PAINT:416) | Additive |
| Metadata / XMP | Exif, XMP and IPTC kept byte-exact (PKG:26, :449). A new kind would be a new `metadata` binding, which older readers open as Preserved (`package/manifest.rs:274`). | — | Supported. New kinds should be records, not bindings. |
| Unknown imported data | Ancillary records with opaque resources. Copy-safe records survive while their references resolve, but may depend only on identity. Non-copy-safe records are dropped on any edited save (`authored/extensions.rs:142-157`, PKG:75-86). | PSDR says this needs an authored-data contract ([import](../psd-and-layer-styles-research.md#import-into-the-capy-format)). PAINT:409 notes a per-layer raster fallback risks stale caches. | Additive types. Outside vector layers, no class keeps data while its layer is unchanged. |

## Reader policies and open model decisions

The format froze at 1.0.15, so its readers apply these rules to every later file.

- **F1. Whole-document Preserved (VEC:977, open question 11).** Resolved for vector content only: a vector object may carry a `fallback` image, and a reader that cannot decode its items opens that layer as a locked image object and saves the record back unchanged (PKG:575-582). Fill opacity, styles, vector masks, Blend If, knockout and extra locks would land as occurrence fields or new types, and any unknown one still makes the whole document Preserved (PKG:163-165). No doc defines a layer-local outcome for those; open.
- **F2. Ignorable fields.** JSON records still have none (PKG:163-165). Vector item records do: kinds and tags carry ignorable and copy-safe flags (PKG:550-551), which path `name`, `locked` and `live_shape` use (PKG:588-590). Cosmetic layer properties (color labels, link groups, position or pixel locks, notes, comps) can avoid Preserved only as copy-safe ancillary records (PKG:75-86), which are not cloned onto duplicates (PKG:86). Neither PKG nor FMT states that policy; open.
- **F3. Retention classes.** Vector item data has the "keep while the subject is unchanged" class: an unknown property that is not copy-safe is dropped only when its record's required properties change (PKG:632-636), and a knowing reader checks a live-shape fingerprint (PKG:603, 608-617; VEC:674-679). Ancillary JSON records still have two classes, kept by identity or dropped on any edit (PKG:80-86). Layer-level result-plus-recipe outside vector layers (baked styles, smart-object sources) and preserved PSD blocks have no such class; open.
- **F4. Clipped adjustments.** Resolved: FMT:186-189 keeps a clipped adjustment unsupported, matching `authored/scene.rs:56` and `package/artwork_records.rs:532`, so `clip` on an adjustment stays free for a later Photoshop-compatible definition.

**Decide when the feature ships:**
- styles: where they sit and which slot holds them;
- fill opacity and the eight special modes;
- which field holds vector masks, and the shared filter mask;
- artboards: an output region, or one composition per artboard;
- saved paths;
- Dissolve;
- the Blend If domain;
- non-RGB document modes, 16-bit and spot channels;
- position lock, color labels, linked layers, Photoshop layer IDs.

These are listed as out of scope today: knockout, Blend Clipped/Interior as Group and channel restrictions (PAINT:418), linked files, and the timeline.

## Docs that disagree with the code

- PKG:359-360 and AM:370-371 name paint layers, image layers and isolated groups as clipping bases and effect owners; `authored/scene.rs:47` also admits vector layers.
- PKG:210-211 lists the data-version-2 built-ins without Threshold; `package/effect_records.rs:79` and PKG:991-994 give Threshold version 2.
- PKG:959-960 counts 62 built-in contracts (54 filters, 8 paper textures) and 314 parameter keys; `package/codec/fixtures/builtin-contracts.json` holds 75 (57 filters, 18 textures) and 360 keys.
- `photo-editing-research/08-audit-layers.md` (other gaps, item 4) says groups cannot be clipping bases. That was true at its baseline; isolated groups now can.

## Not confirmed

- Numeric parity of any blend mode or adjustment with Photoshop, and whether Capy's accepted ranges cover Photoshop's (manifest min/max may be slider bounds only).
- The PC citations describe PhotoCraft's renderer and its own measurements, not Photoshop measured for this audit: Soft Light, the style and clipping order, Mask Hides Effects and the smart-filter mask order.
- Photoshop's 8,000-layer limit; clipping onto pass-through groups in Photoshop; the PSD encoding of frames.

[pc-soft]: https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/color/src/blend.rs#L460-L473
[pc-hide]: https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/compose/src/composite.rs#L520-L531
[pc-run]: https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/compose/src/composite.rs#L579-L593
[pc-shape]: https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/compose/src/composite.rs#L743-L746
[pc-smart]: https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/engine-core/src/cmd/smart_cmds/rendering.rs#L610-L619
[pc-mask]: https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/compose/src/composite.rs#L363-L382
