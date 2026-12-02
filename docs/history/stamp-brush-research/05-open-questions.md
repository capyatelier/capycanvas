# Confidence, open questions and legal checks

[Stamp brushes: research and design](../stamp-brush-research.md)

## Where the design is confident

| Area | Basis |
| --- | --- |
| Feature coverage | Every feature found in 300+ real brush files is classed as add, approximate or reject, and the model includes the additions |
| Accuracy | On every GPU each path ran on, five in all, the ordered paths stayed within 0.9/255 of exact stamping, including with a random size, angle and Glaze cap on every dab |
| Tip-resolution speed | At 1024 px and 2% spacing, 2.5–3.5× faster than full-resolution tiles and 1.5–4.1× faster than the super-dab, within 6 ms on the Mali-G57 and Adreno 640 |
| Sub-designs | Edges, ribbons, paint-like mixing, preview consistency and dense sprays each have a simulated algorithm |
| Today's costs | Uncropped page dispatch, per-dab grain and single-level tips were confirmed in code |
| Editor model | It extends the shared tool form, which every host already renders |

## Open, highest risk first

1. **Full-resolution tiles at large sizes.** About a third of real brushes can't
   take the tip-resolution path (see
   [which path real brushes take](03-gpu-design.md#which-path-real-brushes-take)).
   At 1024 px and 2% spacing they take 10.4 ms on the Mali-G57, so on Mali the
   1024 px guarantee for these brushes holds only at wider spacing or at Fit,
   where catch-up is modelled to finish 1.6 s after pen-up, beyond the targets'
   refinement aim. Drawing soft analytic tips from tip images moves up to 10%
   of brushes to the faster path; the rest need a faster full-resolution kernel.
2. **The low-tier tablet.** These builds ran on the Huion (Mali-G57) and the
   Note 10 (Adreno 640, the low tier's phone reference). The TCL (Mali-G52), the
   low tier's tablet reference, needs one sustained run of the same build before
   the 1024 px guarantee is claimed for tablets.
3. **Display-resolution live stroke and dab journal.** Prototyped and dropped.
   On the Huion at 12 MP Fit, deferring accepted ink to a full-resolution
   catch-up cost a 1024 px Marker 3.0 s of GPU time per stroke against 1.9 s on
   the per-frame path, and pen-up settle grew from 0.3 s to 3.1 s; no pacing rule
   bounds the work left when the pen lifts. Accepted ink stays on the per-frame
   path; display resolution is used only for the disposable live preview.
4. **Behaviour only the apps can show.**
   - Clip Studio: the Outline texture maths and texture mode numbering, Auto gap
     values, thickness above 100% with the vertical flag, millimetre sizes at
     different dpi, perceptual mixing, Running color's blur, unknown blend mode 31.
   - Procreate: whether the opacity and flow pressure settings are stored swapped,
     wet edges, Grade and Blur.
   - Photoshop: wet edges, texture depth polarity per mode, hardness falloff, the
     Build-up rate, Mixer load depletion.
5. **Sub-designs on devices.** The edge, ribbon, mixing, preview and spray designs
   are simulated, and their costs are uncalibrated model numbers. Stamp mixing
   carries 21% of real brushes and reads the canvas at full resolution, so it is
   the first to measure.
6. **Fitting into the engine.** The invariants the stroke buffer and merge must
   keep are listed in [the GPU design](03-gpu-design.md#sub-designs); they need a
   written spec reviewed before code.
7. **Saved data.** Extending `BrushSnapshot` under the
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
