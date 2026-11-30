# Confidence, open questions and legal checks

[Stamp brushes: research and design](../stamp-brush-research.md)

## Where the design is confident

| Area | Basis |
| --- | --- |
| Feature coverage | Every feature found in 300+ real brush files is classed as add, approximate or reject, and the model includes the additions |
| Rendering approach | Two independent cost models agree on about 3.5–8× at 1024–2048 px; simulations check each fast path against exact stamping |
| Today's costs | Uncropped page dispatch, per-dab grain and single-level tips were confirmed in code |
| Editor model | It extends the shared tool form, which every host already renders |

## Open, highest risk first

1. **Device speed.** Nothing has been measured. Register pressure on the
   Mali-G52 across shader variants, storage-buffer versus texture locality for the
   tile pool, pen-up merge latency, the live resolve in composition, and
   display-resolution previews at Fit are all unproven. Only a prototype on the
   tier devices settles them.
2. **How often brushes qualify for the fast paths.** The speed-ups assume many
   brushes take the sweep or super-dab. Running the corpus through the path choice
   and cost model gives the real distribution.
3. **Behaviour only the apps can show.**
   - Clip Studio: the Outline texture maths and texture mode numbering, Auto gap
     values, thickness above 100% with the vertical flag, millimetre sizes at
     different dpi, perceptual mixing, Running color's blur, unknown blend mode 31.
   - Procreate: whether the opacity and flow pressure settings are stored swapped,
     wet edges, Grade and Blur.
   - Photoshop: wet edges, texture depth polarity per mode, hardness falloff, the
     Build-up rate, Mixer load depletion.
4. **Sub-designs not yet written.** Ribbon brushes, watercolor and burnt edge
   passes, Capy's own paint-like mixing model, how far display-resolution previews
   of textured or colour-jittered stamps differ from the committed stroke, and
   sprays with up to 100 particles per dab.
5. **Fitting into the engine.** The stroke buffer and pen-up merge must keep taper
   hold, prediction tails, late sensor corrections, undo, session recovery,
   selection clipping, alpha lock, Linear and Perceptual documents and HDR. This
   needs a written spec reviewed before code.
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
