# Confidence, open questions and legal checks

[Stamp brushes: research and design](../stamp-brush-research.md)

## Where the design is confident

| Area | Basis |
| --- | --- |
| Feature coverage | Every feature found in 300+ real brush files is classed as add, approximate or reject, and the model includes the additions |
| Accuracy | On three tablet GPUs, micro-tiles stayed within 0.3/255 and the super-dab within 1.1/255 of exact stamping |
| Super-dab speed | Measured 2–9× faster than today's kernel shape at 1024–2048 px |
| Sub-designs | Edges, ribbons, paint-like mixing, preview consistency and dense sprays each have a simulated algorithm |
| Today's costs | Uncropped page dispatch, per-dab grain and single-level tips were confirmed in code |
| Editor model | It extends the shared tool form, which every host already renders |

## Open, highest risk first

1. **Micro-tile speed.** Most real brushes need ordered micro-tiles, and on
   devices they gained only 0.8–1.5× at 1024–2048 px. The kernel is load/store
   bound at 50% occupancy. Load-efficient variants and a recalibrated model come
   next; until they pass on devices, the low tier's 1024 px guarantee for crisp
   tips is unproven. Merge latency, the live resolve in composition and
   display-resolution previews at Fit are still unmeasured.
2. **Fast-path reach.** Only about 3% of real brushes qualify for the super-dab,
   so the engine's speed rests on micro-tiles (see
   [which path real brushes take](03-gpu-design.md#which-path-real-brushes-take)).
3. **Behaviour only the apps can show.**
   - Clip Studio: the Outline texture maths and texture mode numbering, Auto gap
     values, thickness above 100% with the vertical flag, millimetre sizes at
     different dpi, perceptual mixing, Running color's blur, unknown blend mode 31.
   - Procreate: whether the opacity and flow pressure settings are stored swapped,
     wet edges, Grade and Blur.
   - Photoshop: wet edges, texture depth polarity per mode, hardness falloff, the
     Build-up rate, Mixer load depletion.
4. **Sub-designs on devices.** The edge, ribbon, mixing, preview and spray designs
   are simulated, and their costs are uncalibrated model numbers.
5. **Fitting into the engine.** The invariants the stroke buffer and merge must
   keep are listed in [the GPU design](03-gpu-design.md#sub-designs); they need a
   written spec reviewed before code.
6. **Saved data.** Extending `BrushSnapshot` under the
   [saved-state rules](../../ui/settings.md#saving-and-loading), and a Capy brush
   file for export.

## Captures needed from the apps

One export or capture per question, each changing a single setting from a plain
brush, so the importer's conversions come from observed behaviour:

- Clip Studio: one brush per texture mode; thickness 50, 100, 140 and 200 with and
  without the vertical flag; millimetre sizes at 72 and 350 dpi; each Auto gap
  setting; taper minimums; perceptual mixing ramps (blue and yellow, cyan and red,
  white and black).
- Procreate: single-change exports of opacity and flow pressure with curves; wet
  edges and Grade.
- Photoshop: a 16-bit tip, nested folders, a Mixer preset and older-format exports
  from Photoshop 2026; texture depth against pressure per mode.

## Legal checks before shipping

- **Clip Studio materials.** Material images are partly encrypted. Capy imports
  the unencrypted thumbnail until legal review decides whether reading the full
  image is permitted. No decryption is planned.
- **Patents.** The stamp kernel needs a freedom-to-operate review by counsel
  before it ships. Patent findings stay with counsel, not in this repository.
- **Copyleft sources.** Krita and other GPL projects were read for behaviour only.
  Implementations come from documented behaviour and our own measurements, never
  from their code.
- **Colour mixing models.** Mixbox is licensed CC BY-NC and can't ship; Capy needs
  its own paint-like model.
- **Vendor content.** Library images that brushes reference are replaced by Capy's
  own procedural stand-ins. Vendor brushes, images and screenshots are not
  committed or shipped.
- **Brush corpus.** Research files with unclear licences stay outside the
  repository; tests use CC0, MIT or Capy-exported brushes.
