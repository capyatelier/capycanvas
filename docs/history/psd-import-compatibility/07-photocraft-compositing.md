# PhotoCraft's compositor

[PSD import compatibility](../psd-import-compatibility-research.md) · source report, 2026-11-29

How PhotoCraft composites a layered document: tree walk, groups, clipping,
adjustments, layer styles, Fill, knockout, Blend If, masks and smart filters.
The comparison with Capy is in the [layer styles record](../psd-and-layer-styles-research.md)
and the [summary record](../psd-import-compatibility-research.md).

**Baseline.** Paths are under `crates/` at PhotoCraft
[`4a67487a6`](https://github.com/storytold/photocraft/tree/4a67487a6500f5cdf0c1b50b2ebbbf555277d9b0).
`compose/` is the CPU compositor and the reference. `gpu/` is a wgpu compositor
that must match it within 1/255 and hands documents it cannot plan back to the
CPU (`compose/src/lib.rs:1-15`, `gpu/src/lib.rs:31-36`).

**Sources.** Source reading only. Photoshop behaviour here is what PhotoCraft
implements and what its comments say it measured on psd-tools and
Photoshop-authored files. It is not a measurement of Photoshop.

## Tree walk

- **Tiles:** 256-pixel tiles are composited in parallel. Each starts from a transparent backdrop and walks the whole tree (`compose/src/render.rs:50-153`).
- **Buffers** are straight-alpha RGBA `f32` at every depth.
- **Stacks** go bottom to top. Each unclipped base collects the clipped layers above it as its clipping group (`compose/src/composite.rs:16-44`).
- **After every adjustment layer** the backdrop is rounded to the document's levels: 255 at 8 bits, 32,768 at 16 bits, none at 32 bits. Blends stay in float; its comments say rounding them too made other files worse (`compose/src/composite.rs:37-58`).

## Groups

- **Isolated:** children composite into a transparent buffer. The group's masks multiply its alpha, and the result blends with the group's mode, Opacity and Fill.
- **Pass Through:** children composite straight into the parent's backdrop. With Opacity below 1 or a mask, the backdrop before the group is kept and the result is mixed back toward it (`compose/src/composite.rs:428-450`).
- **When Pass Through renders isolated:** Fill below 100%, layer styles, Blend If, a frame, or a clip base that holds a visible adjustment. Each case cites a psd-tools file (`compose/src/composite.rs:410-427`).
- **Layers clipped to a Pass Through group** are approximated. The group is composited isolated with and without them, and the difference is added to the pass-through result. This is exact when the children are Normal (`compose/src/composite.rs:455-477`).

## Adjustment layers

- **Input:** an adjustment copies the accumulated backdrop of its stack. In a Pass Through group that reaches below the group.
- **Output:** it blends back per pixel by `opacity × mask` and keeps the backdrop's alpha. It has no alpha of its own (`compose/src/composite.rs:481-518`).
- **Clipped adjustments** run on the clip base's buffer: the base plus the clipped layers below the adjustment, not the backdrop under the base (`compose/src/composite.rs:655-680`).

## Clipping

- **Blend Clipped Layers as Group on** (the default):
  1. The base's masked content goes into an isolated buffer.
  2. Each clipped layer composites onto that buffer as if the base were opaque, and the base's alpha is kept (`compose/src/composite.rs:738-746`).
  3. The buffer blends into the backdrop with the base's mode, Opacity and Fill.
- **The clip shape** is therefore the base's masked alpha. Styles never change it.
- **Blend Clipped Layers as Group off:** the base composites alone. Each clipped layer then composites onto the backdrop in its own mode, mixed back by the base's alpha times its Opacity. This path is not yet compared with Photoshop (`compose/src/advanced.rs:25-28`, `229-270`).

## Layers with styles

`composite_with_effects_prepared_with` (`compose/src/effects/composite.rs:252-314`):

1. **Content.** The layer's content with its masks. For a clip base, the clipping run is merged into it first (`compose/src/composite.rs:579-593`), so the base's inside styles cover its clipped layers.
2. **Shape.** The effect shape is the content's alpha after masks. It is the masks alone with Transparency Shapes Layer off. It is the unmasked alpha when Layer or Vector Mask Hides Effects is on.
3. **Backdrop copy.** `work` starts as a copy of the backdrop, grown by the effects' reach.
4. **Behind.** Drop shadows, then outer glows, paint onto `work`, each with its own mode and opacity. Several instances paint in reverse list order.
5. **Body.** The content at Fill opacity becomes `lay`. With Blend Interior Effects off and a non-Normal mode, or a Normal layer with a non-Normal interior effect, the layer is first merged into the backdrop.
6. **Inside.** Onto `lay`: pattern, gradient and color overlay, satin, inner glow, then inner shadow. With Blend Interior Effects on and Fill below 1, Fill applies before inner shadow. Then come a shape's vector stroke, the inside halves of Stroke effects and the inner bevel. Finally `lay`'s alpha is multiplied by the shape.
7. **Outside parts.** The outside halves of strokes paint onto `work` beneath the body; a later stroke covers an earlier one. The outer bevel follows.
8. **Blend.** `lay` composites onto `work` in the layer's mode, or Normal when it was merged in step 5.
9. **Emboss.** Emboss and Pillow Emboss shade the composited result.
10. **Opacity.** The backdrop is mixed toward `work` by layer opacity, premultiplied (`compose/src/effects/composite.rs:752-771`). This is the Pass Through formula `B + opacity × (result − B)`.

Further facts:
- **Coverage only.** Every style map is built from the effect shape. None depends on color or backdrop (`compose/src/effects.rs:180-182`).
- **Masks.** With Mask Hides Effects, effects are built from a copy without that mask, and the mask then mixes the finished result back toward the backdrop (`compose/src/advanced.rs:272-318`).
- **Groups with styles** render isolated, and the shape is the group's composite alpha.
- **Clipped layers with styles** render over an opaque copy of the base, then take the base's alpha.
- **Knocking out shadows.** Drop shadows are knocked out under see-through fill, and wholly in non-Normal modes. Outer glows are knocked out by fill transparency.
- **Reach** is the largest of distance plus size, satin distance plus size, and bevel size plus soften, capped at 512 px (`compose/src/effects.rs:87-109`).
- **Over budget.** A layer whose maps would exceed 4 GiB of working memory loses its effects (`compose/src/fx_cache.rs:211-232`).
- **Map algorithms:** distance fields are a 5×5 chamfer or an exact Euclidean transform; soft falloff is two box blurs.
- **Cache.** Maps are cached globally, up to 768 MiB, oldest first. The key covers tile identity, masks, effects, Fill, children, region and global light, but not opacity or visibility (`compose/src/fx_cache.rs:14-89`). On the GPU, maps are fragment passes cached per layer state, and a stroke rebuilds only damaged tiles grown by the reach.

## Blending

- **Modes:** all 27 Photoshop modes, Pass Through and six Paint.NET modes.
  - Separable formulas are in `color/src/blend.rs:328-402`.
  - The component modes use W3C SetLum, SetSat and ClipColor with weights 0.3, 0.59 and 0.11.
  - Vivid Light, Hard Mix, Color Burn and Color Dodge snap within `1e-4` of 0 and 1 (`compose/src/psblend.rs:7-72`).
- **Soft Light:** below a 0.5 source it is `2ab + a²(1 − 2b)`. Above it, the backdrop moves toward the W3C `D(a)`: the cubic `((16a − 12)a + 4)a` below 0.25, and `√a` above. A comment records that `√a` throughout made dark backdrops up to 20 levels too light on a Photoshop-authored psd-tools file (`color/src/blend.rs:460-473`).
- **Compositing** is the W3C general formula on straight alpha (`compose/src/psblend.rs:197-228`).
- **Color space:** blending works on stored values: gamma-encoded at 8 and 16 bits, linear at 32 bits. Lab documents mix Normal in CIELAB. Type layers mix coverage at a text gamma of 1.45 (`compose/src/psblend.rs:311-383`).
- **32 bits:** Linear Dodge and Divide are not clipped at 1, and the component modes clip only at the float maximum.
- **Dissolve:** a coordinate hash makes a pixel opaque when the noise is below alpha times opacity (`compose/src/composite.rs:103-111`). On a styled layer it dissolves the finished stack.
- **Fill:** coverage is Opacity × Fill. In the special eight modes (Color Burn, Linear Burn, Color Dodge, Linear Dodge, Vivid Light, Linear Light, Hard Mix, Difference), Fill instead pulls the source toward the mode's neutral color, and Hard Mix has its own formula (`compose/src/psblend.rs:124-192`). With Transparency Shapes Layer off, those modes treat content alpha as Fill.

## Knockout

- **Targets:** Shallow knocks out to the stack's starting backdrop, a copy kept for the purpose. Deep, and Shallow at the root, knock out to the document backdrop plus the Background layer. Inside an isolated group the target is transparent (`compose/src/advanced.rs:103-221`).
- **Mechanics:** the backdrop is mixed toward the target by the layer's shape, the layer draws at Fill, and Opacity mixes the result back.
- **Known deviation:** Photoshop knocks out more at anti-aliased edges, and 0.45% of pixels differ.

## Blend If

- **Weight:** the finished result is mixed back toward a copy of the backdrop by a per-pixel weight. The weight is the product, over Gray, R, G and B, of the This Layer and Underlying ramps (`compose/src/composite.rs:144-263`).
- **This Layer** is the layer's own content with masks. For a group, the children are composited again, up to two levels deep.
- **Values:** gray is (30R + 59G + 11B) / 100 on 8-bit levels, and values snap to Photoshop's 16-bit steps.
- **Modes:** Blend If applies in RGB, Grayscale and Duotone only.

## Masks

- **Combined mask:** raster mask × vector mask, each after its density.
- **Feathered masks** use a cached canvas-wide Gaussian. Above 512 MiB of working memory a feathered mask falls back to a constant (`compose/src/masks.rs:234-241`).
- **Application:** masks multiply content alpha before the layer's blend. For Pass Through groups they mix before and after. For adjustments they scale the blend-back weight.

## Smart filters

- **Outside the compositor.** The compositor reads the smart object's `cache` like a raster layer. Rendering is a command (`engine-core/src/cmd/smart_cmds/rendering.rs:132-182`):
  1. place the source at document resolution, with warp, transform and perspective in one pass;
  2. apply each visible filter bottom to top, mixing it with its own mode and opacity;
  3. mix the one shared filter mask between the placed and the filtered pixels (`compose/src/filter_mask.rs:1-17`).
- **Mask order:** the layer's raster and vector masks apply afterwards, in the compositor. A blur filter therefore does not soften the layer mask's edge.
- **Cache:** a stage cache keyed by everything below each stage lets a re-render start from the deepest unchanged stage.
- **PSD:** Photoshop stores filtered pixels without the filter mask. Import mixes the mask in and export takes it out.

## Fill, text and shape layers

- **Fill layers** are rasterised per tile. Solid is a constant. Gradients are dithered and quantised to the document's depth, with Photoshop's endpoint layout. Patterns are bilinear. Photoshop's stored pixels are used while the fill is unchanged.
- **Text and shapes** are rasterised at edit time into document-resolution caches. A stroked shape with clipped layers or styles is split into fill and stroke, so the stroke stays above the clipped layers and inside styles.

## Performance

- **CPU:** every tile recomposites the full stack; there are no cached backdrops. Style maps, combined masks, shape splits, tone tables and content bounds are cached.
- **GPU:**
  - Pages re-upload only changed tiles, and chunks use `rgba32float` accumulators.
  - A prefix cache keeps checkpoints after complete root-level units, a base plus its clipped layers (`docs/gpu-composite-reuse.md`).
  - Damage comes from tile-pointer differences, grown by effect reach and feather. Adjustments damage everything below them in their scope.
- **Routing:** damage of 4 MP or more, or an over-budget working set, goes to the banded CPU compositor in the background.
- **CPU fallback:** advanced blending, Multichannel, noisy effects, Stroke Emboss and blurs wider than the GPU's limit (`gpu/src/plan/planner.rs:353-358`, `gpu/src/lib.rs:31-36`).

## Color modes

- **CMYK:** layers are read through the document profile and composited in RGB. Plain stacks and flattening also have paths on the inks.
- **Lab:** plain stacks composite on stored L, a, b.
- **Multichannel:** a CPU-only overprint preview.
- **Display:** the document-to-monitor transform is a separate last stage.

## Recorded deviations

- **Approximated:** Pass Through clipping, and knockout edges.
- **Not compared with Photoshop:** Blend Clipped Layers off, Transparency Shapes Layer off and Mask Hides Effects.
- **Not applied:** Blend If and channel restrictions in CMYK, Lab and Multichannel.
- **Dropped or flattened over budget:** effects whose maps exceed the budget, and very large feathered masks.
- **Called approximations by the code:** the adjustment formulas (`compose/src/adjust.rs:1-4`).
