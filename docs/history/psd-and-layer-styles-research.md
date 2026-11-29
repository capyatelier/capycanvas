# PSD import and layer styles

[Design history](README.md)

Research date: **2026-10-07**, revised **2026-11-29**. Capy source baseline:
`e8d8b67ce`. PhotoCraft source baseline:
[`4a67487a6`](https://github.com/storytold/photocraft/tree/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0).
This is research and a design recommendation, not an implemented feature or a
claim of Photoshop pixel compatibility. Evidence is source inspection and
product documentation; no PSD import prototype, rendering comparison, performance
measurement or proposed UI journey has been run.

The revision replaces the October recommendation of an owner-held style list
with composited effects. It adds PhotoCraft's actual style compositing order,
and records the conflict with the illustration filter plan. PhotoCraft's model
and compositor are written up in two source reports:
[layer model](psd-import-compatibility/06-photocraft-layer-model.md) and
[compositor](psd-import-compatibility/07-photocraft-compositing.md).

## Recommended direction

- **Import, don't round-trip.** Import PSD/PSB into Capy's authored model and save subsequent edits as `.capy`. PSD export is a separate project; opening a PSD must not imply lossless editable round trips through Capy.
- **Reader.** Evaluate [`craft-psd`](https://github.com/storytold/craft-libs/tree/main/crates/psd) as the file reader. PhotoCraft's document mapping and compositor are references, not a ready-made Capy integration.
- **Sequential filters stay attached effects.** They already match Photoshop's Smart Filters, apart from where the mask applies and the shared filter mask ([below](#a-possible-shared-smart-filter-mask-mapping)).
- **Styles become composited effects.** A composited effect is a third effect relationship, beside attached and unattached effects:
  - it reads its owner's shape;
  - it runs a filter program on that shape;
  - it composites the output behind, inside or over the owner, with its own blend mode, opacity and mask;
  - it never changes the shape that clipped layers use.
  Shadow, glow, stroke, bevel, satin and overlay become filter programs used this way.
- **Shown collapsed.** Composited effects show collapsed under their owner as one **Styles · 3** badge, and each instance is edited in Properties.
- **Before the illustration filters ship.** Decide this before Drop Shadow, Outer Glow, Inner Shadow, Inner Glow, Bevel/Relief and Satin ship as ordinary filters ([saved data](#saved-data)).

## What PhotoCraft provides

The PSD parser has moved out of PhotoCraft into
[`craft-psd`](https://github.com/storytold/craft-libs/tree/main/crates/psd) in
`storytold/craft-libs`, which PhotoCraft pins at `c7c404fe`. It is MIT OR
Apache-2.0.
- **Coverage:** it reads and writes PSD v1 and PSB v2 at 1, 8, 16 and 32 bits, keeps channel data in its original encoding, keeps unknown blocks and resources raw, and writes an unmodified file back byte for byte.
- **Dependencies:** at run time it needs only `thiserror`, `flate2`, `encoding_rs`, optional `serde` and `rayon`. It names no other craft-libs crate except a test kit.
- **Before depending on it:** it still needs Capy's normal license and source review. Studying Krita or GIMP behavior does not authorize copying GPL code.

Useful integration references at the PhotoCraft baseline:

| PhotoCraft component | What it contributes |
| --- | --- |
| [PSD import mapping](https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/io/src/psd_import.rs) | Converts format records into PhotoCraft's document, with warnings and retained blocks. Capy needs its own mapping. |
| [Style mapping](https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/io/src/effects_map.rs) | Parses legacy and descriptor-based layer effects into typed style parameters. |
| [Adjustment mapping](https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/io/src/adjust_map.rs) | PSD adjustment descriptors and unsupported-data preservation. |
| [Smart Filter mapping](https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/io/src/smart_map.rs) | Maps supported filters and retains unknown descriptors. Unknown filters render as pass-through, so preservation alone does not establish editable fidelity. |
| [Style compositor](https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/compose/src/effects/composite.rs) | The order in which styles paint around a layer, Fill and Opacity, strokes and bevels. A CPU reference, not a replacement for Capy's GPU renderer. |
| [Smart Object rendering](https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/engine-core/src/cmd/smart_cmds/rendering.rs) | Source placement, sequential filters, per-filter blending and the shared filter mask. |

### Fidelity claims have different meanings

- **Round trips:** PhotoCraft's README reports that re-saving keeps the render of 307 of 309 psd-tools files. That is not 307 files matching Photoshop.
- **Oracles:** its Photoshop-oracle floors are 190 of 258 Photoshop-authored files, 148 of 170 io corpus files and 249 of 309 psd-tools files ([gaps](https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/docs/gaps.md)). These are upstream checked-in thresholds, not runs performed for this research.
- **Byte identity:** only `craft-psd` alone, without the document model, writes files back byte for byte.
- **After edits:** once an application converts records to its own model, edits them and regenerates the composite, byte identity and visual fidelity are separate concerns. Cached PSD pixels or retained unknown records can preserve an initial appearance without giving a correct result after the source changes.

## Import into the Capy format

The proposed path is:

```text
PSD/PSB bytes
  -> bounded format parsing and channel decoding
  -> shared PSD-to-Artwork conversion and capability assessment
  -> color/resource/renderer admission
  -> editable Capy document
  -> first Save as .capy
```

Parsing, decoding and conversion belong off the UI/input path. The result must
pass admission before replacing the live document. The original PSD remains the
source file. Capy's [architecture](../architecture.md) and
[package contract](../reference/capy-package.md) govern the resulting document.

The importer needs a declared fidelity policy for each unsupported feature:
editable conversion, an explicitly rasterized appearance, preservation for later
use, or rejection. A cached merged image is useful for preview or an explicit
flattened import; it does not make a partially mapped layer tree faithful.
Preserving arbitrary PSD records inside `.capy` would need an authored-data
contract and resource policy; the parser retaining them does not supply that
contract. PSD re-export and its loss reporting remain separate scope.

The capability-by-capability mapping, with code evidence, is in the
[PSD import compatibility record](psd-import-compatibility-research.md#4-capability-map)
and its [model audit](psd-import-compatibility/05-capy-model-audit.md).

## Styles and filters have different evaluation rules

**Sequential filters** transform a working image. Conceptually, two filters
produce `F2(F1(source))`, with each filter's opacity/blending applied at its own
stage. Photoshop applies its Smart Filter list bottom to top and has one mask
for the complete list, rather than a separate mask per filter.
[Adobe Smart Filters](https://helpx.adobe.com/photoshop/using/applying-smart-filters.html)
documents those behaviors. The layer's own mask applies after the list, so a blur
filter does not soften the mask's edge; PhotoCraft renders the filters into the
smart object's pixels and applies masks afterward, in the compositor.

**Layer styles** derive marks from the owner's shape and paint them around the
owner. PhotoCraft's compositor, which encodes the behaviour it measured on
psd-tools and Photoshop-authored files, does this for a layer with styles
([report 7](psd-import-compatibility/07-photocraft-compositing.md#layers-with-styles)):

1. **Content.** The layer's content with its masks. For a clip base, the clipping run is merged in first, so the base's inside styles paint over its clipped layers.
2. **Shape.** The shape is that content's alpha. Every style map is built from it alone, never from color or backdrop.
3. **Behind.** Drop shadows and outer glows paint onto a copy of the backdrop, each with its own blend mode and opacity.
4. **Body.** The content at Fill opacity, then the inside styles on top of it within the shape: overlays, satin, inner glow, inner shadow, inside strokes and inner bevel.
5. **Outside parts.** Outside strokes and the outer bevel paint onto the backdrop copy, beneath the body.
6. **Blend.** The body blends over the copy in the layer's blend mode.
7. **Opacity.** The original backdrop is mixed toward the result by layer opacity: `B + opacity × (result − B)`.

The last step is the formula Capy already uses for Pass Through groups. A styled
layer is a backdrop-dependent unit, not an isolated image blended once.

Four consequences matter for Capy:
- **The clip shape is the masked content's alpha.** Styles never widen it.
- **Behind marks blend with the layers below,** in their own modes, independently of the layer's blend mode.
- **Fill scales the body only.** Opacity scales the whole unit. With Fill at 0, the styles remain.
- **A clip base's inside styles cover its clipped layers.**

### What Capy's existing chain actually does

The [GPU stack evaluator](../../crates/layer-render-wgpu/src/scene/stack.rs)
builds the owner's content and evaluates attached effects sequentially. Owner
masking happens in the [scene evaluation graph](../../crates/layer-render-wgpu/src/scene/scale/graph.rs)
before that chain; clipped layers are combined afterward and outer owner
opacity/blending is applied later. A standalone adjustment operates on the lower
composite instead. The
[relationship presentation](../../crates/layer-ui/src/layer_relationships.rs)
draws connections through the attached chain.

Applied to styles, that order goes wrong in four ways:
- the attached effect's alpha becomes the clip shape;
- a shadow takes the owner's blend mode and opacity, because it leaves the chain as one image with the owner;
- a later effect processes an earlier one's output, so a glow after a shadow glows around the shadow;
- the base's effects run before its clipping run is merged, so they sit under the clipped layers.

The [multipass effect contract](../../crates/layer-core/src/effects.rs) allows
passes to read the original input to that one effect. It does not provide the
untouched owner before every earlier effect. Attached effects also cannot target
a pass-through group directly.

For Smart Filters the attached chain is close. Its alpha rule matches, because a
blur filter on a smart object does widen what its clipped layers see in
Photoshop. Two things differ: the owner mask applies before the chain rather than
after it, and each effect has its own mask instead of one for the list.

### A possible shared Smart Filter mask mapping

There is a candidate composition using existing primitives, rather than applying
Photoshop's shared filter mask separately to each attached filter. Top to bottom:

```text
Isolated owner wrapper: owner opacity/blend and the owner's layer mask
  Pass-through subgroup: shared filter mask, opacity 100%
    Filter 2: standalone adjustment
    Filter 1: standalone adjustment
  Original image: Normal, opacity 100%
```

The subgroup receives the original image as its backdrop and evaluates the
filters. Its mask then mixes the resulting composite against that original
backdrop: `result = original + mask * (filtered - original)` in the compositing
representation. The outer wrapper's mask applies after the filters, as
Photoshop's layer mask does. This differs from masking each filter separately,
which generally gives a different image.

This is a source-derived feasibility hypothesis, not a tested PSD conversion.
Per-filter blending, alpha, bounds, clipping, source transforms and group blending
must be checked on the GPU before adopting it. It also introduces structural
wrappers whose presentation and editing behavior need a deliberate design. The
alternative is an explicit mask-after-chain option and a shared filter mask on
the owner.

## Composited effects

The October record split every effect into three questions: which image it
reads, whether it returns a mark or a processed image, and where its output
blends. A composited effect answers each with a field and reuses everything
else an effect occurrence already has.

| Property | Values | For PSD |
| --- | --- | --- |
| Attachment | A new value beside `none`, `clip` and `effect` | Required |
| Source | **Shape:** the owner's coverage after its mask and attached effects, before composited effects. With Transparency Shapes Layer off, the masks alone. **Content:** the owner's color, a Capy extension, for example a glow made of blurred color. | Shape only |
| Placement | **Behind:** onto the backdrop copy before the body. **Inside:** onto the body within the shape, before the owner's blend. **Over:** onto the blended result. A program declares which placements it writes; Stroke writes Behind for its outer half and Inside for its inner half. | Behind and Inside; Over for Emboss and Pillow Emboss |
| Program | A filter program that reads the source: new Shadow, Glow, Stroke, Bevel, Satin and Overlay programs, plus existing ones such as Halftone or Paper Texture | Ten style kinds |
| Blend, opacity, mask, visibility | Existing occurrence fields | Blend and opacity; a mask on one style is a Capy extension |
| Order | Stack order within each placement | The importer writes Photoshop's order |

An owner then evaluates like this:

```text
B = the composite below the owner
P = owner pixels -> owner mask -> attached effects     today's chain, unchanged
S = alpha(P)                                           the clip shape, as today
P = P with its clipped layers composited inside S
W = B
    each Behind effect:  W = W (+) program(S)          its own mode, opacity and mask
L = P x Fill
    each Inside effect:  L = L (+) program(S) within S
W = W (+) L                                            the owner's blend mode
    each Over effect:    W = W (+) program(S)
result = B + Opacity x (W - B)                         Pass Through's formula
```

Composited effects never feed `S`. Clipped layers, and other composited effects,
see the owner's shape and never the marks. Photoshop's advanced options each
move one step:
- **Blend Interior Effects as Group** applies Fill after the inside styles;
- **Layer or Vector Mask Hides Effects** moves that mask from `P` to the final mix;
- **Transparency Shapes Layer off** makes `S` the masks alone.

Isolated groups take composited effects with the group's composite alpha as `S`,
as PhotoCraft does. Pass Through groups stay unable to own effects; Photoshop
renders a styled Pass Through group isolated, so the importer isolates it.

| Photoshop | Capy |
| --- | --- |
| Drop Shadow, Outer Glow, outer bevel | Composited effect, Behind |
| Inner Shadow, Inner Glow, Satin, Color/Gradient/Pattern Overlay, inner bevel | Composited effect, Inside |
| Stroke (outside, inside, center) | Composited effect, Behind and Inside halves |
| Emboss, Pillow Emboss | Composited effect, Over |
| Smart Filters | Attached effects, with the shared-mask and mask-order differences above |
| Adjustment layer | Unattached adjustment |
| Clipped adjustment | `clip` on an adjustment, acting on the base plus earlier clipped layers. This needs a new rule; today it is unsupported |
| Fill layer | Generator, which must also become an eligible clip base |

### The Content source is optional

Standard Photoshop styles never read the owner's color, and PSD stores no
wiring between styles. Adobe's
[file specification](https://www.adobe.com/devnet-apps/photoshop/fileformatashtml/)
and the [ag-psd descriptor reader](https://github.com/Agamnentzar/ag-psd/blob/master/src/descriptor.ts)
show style descriptors and repeated instances only. A glow field called `source`
means edge or center, not owner or previous; see
[ag-psd's types](https://github.com/Agamnentzar/ag-psd/blob/master/src/psd.ts).

A Content source, or reading the previous result within the owner, is therefore a
Capy extension. It gives looks such as a glow made of blurred color or a shadow
of an outlined shape. A source-based mark is still a contribution: it never
replaces the accumulated result, because that would discard earlier work.

### Effect rows or an owner property list

The evaluation is the same either way. The choice is how styles are saved and
edited.

| | Composited effect rows (recommended) | Owner-held style list (October recommendation) |
| --- | --- | --- |
| Record | Effect occurrences with a new attachment value. Reuses effect applications, masks, visibility, blend and drag-to-attach | A new list on the occurrence with its own style records |
| Programs | Any runtime filter; new styles are catalog entries | A fixed set of style kinds |
| Order | Free within a placement | Photoshop's category order; reorder within a kind |
| Layers panel | Rows in the owner's chain, collapsed by default so a lettering layer with three styles stays one row | One badge; editing in Properties |
| Later PSD export | Must map a free order to Photoshop's fixed order, or warn | Direct |
| Older readers | Unknown attachment value: read-only document | Unknown field: read-only document |

Composited effect rows reuse attachment, masks and the filter runtime. They also
give effects that Photoshop has no style for, such as Halftone inside a shape.
The cost is a collapsed presentation and an order rule for later PSD export.

## Saved data

- **Closed records.** `capy.occurrence/3` has a closed field set, and an unknown field or value in a required record makes the whole artwork unsupported ([package contract](../reference/capy-package.md#object-records-and-defaults)).
- **Whole documents open read-only in older versions.** That happens for a composited-effect attachment, placement, Fill opacity, Blend If, the advanced flags and a vector-mask slot. A document using any one opens read-only in 1.0.15 through the release before that feature.
- **Vector layers already have a layer-local answer.** A `capy.vector-object/1` record can carry a `fallback` image, so an older reader opens that one layer locked and keeps the rest editable ([vector records](../reference/capy-package.md#vector-records)). Occurrences have no equivalent.
- **Earlier helps more.** A layer-local fallback for occurrence units helps every version after the one that adds it, so it is worth shipping before the first PSD-driven occurrence field.
- **IDs are permanent.** The [illustration filter plan](../development/illustration-filters-proposal.md) proposes Drop Shadow, Outer Glow, Inner Shadow, Inner Glow, Long Shadow, Bevel/Relief and Satin as ordinary filters on today's attached chain. Built-in IDs and parameter keys are permanent once released, so shipping them that way and later as composited effects gives two of each. The plan's behavior descriptions (alpha-based marks, Spread, Choke, Size, Light Angle) carry over unchanged to composited programs.

## Proposed Capy presentation

Show an owner's composited effects collapsed by default, as one clickable
**Styles · 3** badge in the layer row, with individual instances in the existing
Properties panel. The name separates styles from Capy's existing
**Add Filter / fx+** entry points. Expanding the chain shows the rows, using the
existing attachment rail and links.

```text
Layers
  [thumbnail] Logo                         [Styles · 3]
              Multiply · 80%

Properties — Logo
  Styles                                     [+ Add]
    Behind
      [on] Drop Shadow
             Color       [swatch]
             Distance    [control]
             Size        [control]
    Inside
      [on] Color Overlay
    Outline
      [on] Stroke
```

The badge opens the Styles section while keeping the owner selected. Clicking
an instance opens its parameters; a separate enable control toggles that
instance. The badge can remain present with a disabled appearance when all
stored styles are off. A count should describe instances consistently, including
duplicates; exact wording and narrow-panel layout need UI validation.

The ordinary group disclosure continues to reveal contained layers. A group
with its own styles uses the same badge as a paint or image layer. Hover can
summarize names, but click/tap and keyboard access must expose them without
requiring hover.

| Alternative | Tradeoff |
| --- | --- |
| Subtitle text such as `Stroke · Shadow · Glow` | Good for scanning, but truncates and is a weak editing affordance. Duplicate/disabled instances are difficult to express. |
| One chip per style on every layer | Direct access, but consumes width and creates many small targets. Wrapping changes row heights. |
| One badge and a Properties list | Stable layer-list density and clear ownership; individual styles require selecting the layer or opening its badge. Preferred starting point. |
| Always-expanded style rows | Shows placement and order, but three styles per lettering layer triple the rows of a comic page. |

Capy's [row descriptions](../../crates/layer-ui/src/session.rs) already use the
subtitle for blend mode, opacity, reduced color mode and image counts. The
[GTK row](../../apps/layer-linux/src/layers.rs) also contains thumbnails, masks
and relationship controls. The recommendation avoids treating spare subtitle
space as an unlimited style inventory.

### Reordering belongs to the placement

Order matters within a placement: a thin white outside stroke above a thick
black one shows both, and reversing them lets black cover white. Repeated
shadows and overlays also depend on order. Support reordering within a placement
from the start, with handles and Move Up/Move Down commands, following Capy's
[drag convention](../ui/drag-and-reorder.md). A placement with one instance needs
no active reorder affordance. Moving an effect between placements is a change of
placement, not a reorder.

## How other editors present these operations

Similar-looking nested FX controls do not establish similar evaluation graphs.

| Editor/system | Documented behavior and relevance |
| --- | --- |
| [Photoshop styles](https://jkost.com/blog/2020/10/working-with-layer-effects-and-layer-styles-in-photoshop.html) | Effects belong to an owner, can appear beneath it, and have dedicated style controls. Category placement and repeated-instance ordering differ from an arbitrary filter chain. |
| [Affinity Layer FX](https://affinity.help/photo2/en-US.lproj/pages/LayerFX/create_layerFX.html) | Owner FX indicator plus Quick FX/Layer Effects controls. Repeated instances of supported types can be reordered. Its UI documentation does not establish that every effect evaluates independently from identical source pixels. |
| [Affinity live filters](https://affinity.help/photo2/en-US.lproj/pages/Layers/livefilters.html) | Filters are layers whose stack placement and nesting control their scope. This is distinct from Layer FX. |
| [Krita styles](https://docs.krita.org/en/reference_manual/layers_and_masks/layer_styles.html) | Owner FX indicator and a Layer Style editor. Its [compositor](https://github.com/KDE/krita/blob/master/libs/image/layerstyles/kis_layer_style_projection_plane.cpp) builds style projections from a shared source layer and composites them in several stages. |
| [Krita clone layers](https://docs.krita.org/en/reference_manual/layers_and_masks/clone_layers.html) | Live source references provide another way to construct derived appearances. That does not require making the ordinary style UI a node editor. |
| [GIMP 3 layer effects](https://docs.gimp.org/3.0/en/gimp-using-layer-effects.html) | Attached effects evaluate bottom to top, with each using the output below it. Nesting an FX list under a layer does not imply shared-source generation. |
| [Pixelmator Pro styles](https://support.apple.com/guide/pixelmator-pro/apply-styles-to-layers-pix1a597f9fb/4.4/mac/26) | Fills, strokes and shadows are edited in the owner's Style pane. This is UI evidence, not proof of its internal dependency graph. |
| [Clip Studio Paint layer properties](https://tips.clip-studio.com/en-us/articles/9943) | Border and other appearance effects live in Layer Property and can apply to a layer folder. This provides a properties-based presentation precedent. |
| [PhotoCraft](https://github.com/storytold/photocraft/blob/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0/crates/doc/src/lib.rs) | Styles are a list on the layer, painted in a fixed order around it; smart filters exist only on smart objects. |

## Work required before claiming support

1. **Decide the relationship and the record.** Composited effect rows or an owner list, the attachment value, placement and source fields, and a layer-local fallback for occurrences. Do this before the illustration plan's shadow, glow, bevel and satin filters ship.
2. **Define the import contract.** Choose supported modes/depths, feature admission, warnings, fallback behavior and retained foreign data. Keep Save as `.capy` distinct from future PSD export.
3. **Build a bounded adapter.** Integrate the reader in shared Rust, map basic raster/group/mask records, preserve source/color intent and reject unsupported allocations before publication. Parsing PSB and admitting a large PSB are different acceptance cases.
4. **Validate ordinary composition.** Check blends, clipping, group isolation, adjustments, masks and numeric conversion against Photoshop-authored fixtures. Soft Light is the first check: PhotoCraft's Photoshop curve differs from Capy's Perceptual formula ([audit](psd-import-compatibility/05-capy-model-audit.md#blending)).
5. **Render composited effects on the GPU.** Build the coverage pass once per owner state and keep it across color, opacity and blend edits. Grow bounds by reach and blend behind marks against the backdrop. Apply Fill and Opacity at their separate stages, and keep large reaches inside the memory budget instead of dropping them. Capy has no CPU fallback, so each placement needs its GPU path from the start.
6. **Add the style UI.** Shared Rust owns actions, selection, enable state, reorder rules, undo and text. Hosts present the badge and Properties controls. Group, narrow-panel, touch/pen, keyboard and light/dark journeys need checking.
7. **Expand fidelity deliberately.** Smart Object contents, editable text, vectors and broader color modes require their own capabilities; cached layer pixels do not substitute for them.

**Fixtures should cover:**
- multiple styles and several instances of one kind;
- translucent edges;
- Fill 0 versus Opacity 0;
- masks applied before or after styles;
- non-Normal backdrops;
- inner, outer and center strokes, and bevel interactions;
- clip bases with inside styles over clipped layers;
- clipped groups;
- Smart Filter ordering, the shared mask and the layer mask after filters.

**Test after edits, not only on open.** Include edits after import and `.capy`
save/reopen, not only the first displayed composite. Use fixed-file conversion
regressions and compare rendered layers to trustworthy Photoshop references.
Distinguish a merged-image oracle from a thumbnail or a self-round-trip.

**Other checks.** An implementation also needs malformed-input and
resource-limit tests and affected GPU/performance measurements under the
existing [testing](../development/testing.md) and
[performance](../PERFORMANCE_TARGETS.md) rules. No estimate or conformance claim
can be inferred from the parser's feature list alone.
