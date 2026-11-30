# GPU design, cost model and colour mixing

[Stamp brushes: research and design](../stamp-brush-research.md)

## Today's stamp path

Stamped brushes run the material page kernel. In Perceptual documents and on
portable-blend devices `BrushPassPlan::for_device` turns the direct pipeline off,
so every stamp brush takes that kernel. Code inspection found four costs:

- Only dry-media contacts get a cropped dispatch. Stamp jobs run every thread of
  each touched 256² page and read and write the page in RGBA32Float
  ([`dry_material.rs`](../../../crates/layer-render-wgpu/src/dry_material.rs)).
- Grain is sampled per dab inside the coverage function
  ([`brush_footprint.wgsl`](../../../crates/layer-render-wgpu/src/brush_footprint.wgsl)),
  so a brush at 2% spacing fetches it about 39 times per pixel.
- Bitmap tips are uploaded with one mip level.
- Opacity below 100% adds a page copy at stroke start.

## Minimal control set

Each control is needed for a common class of imported brush to look right.
**Editor** controls appear in Brush Settings. **Import** parameters are set by
importers and kept in the brush, without a slider.

| Group | Control | Shown | What breaks without it |
| --- | --- | --- | --- |
| Placement | Spacing (% of size), spacing jitter, timed emission rate | Editor | Smooth versus beaded strokes; airbrush build-up |
| Placement | Spacing converters for each app's metric | Import | Imported brushes come out 2–5× too dense or too sparse |
| Placement | Count (above today's 16), jitter along and across, radial spray with bias, particle size | Editor | Spray and spatter brushes |
| Placement | Ribbon: the tip drawn along the path as a strip | Editor | Chain, lace, vine and hair brushes tear on bends |
| Tip | Round with hardness, or images kept at their own aspect (up to 4k, mipmapped); several images with an order; flip; tip colour (alpha, main and sub, RGBA) | Editor | Foliage and lace tips, two-colour tips, sticker tips |
| Tip | Size with minimum and maximum, roundness with squash direction, angle sources (line direction, tilt direction, barrel, initial direction, random) | Editor | Calligraphy, flats, tilt shading |
| Accumulation | Build up (over), Glaze (a cap per dab), Max | Editor | Flow build-up, opacity caps, overlap without darkening |
| Accumulation | Procreate gradual, Krita's easing ceiling, luminance blending | Import | Many Procreate and Krita presets |
| Accumulation | Layer blend modes plus Behind, Erase, Compare density, Erase compare | Editor | Markers, glow, flat fills |
| Accumulation | Alpha threshold, anti-aliasing on or off | Editor | Screentones, comics, pixel art |
| Texture | Image, 11 modes (Multiply, Subtract, Height, Linear Height, Outline, Burn, Dodge, Overlay, Darken, Hard Mix, Compare), depth, scale, rotation, brightness, contrast, invert | Editor | Pencils lose their solid cores and grainy rims |
| Texture | Per stroke, per dab fixed to the canvas, or moving with the dab; grows with size; turns with the stroke | Editor | Canvas grain and Procreate's moving grain |
| Texture | Soft or hard strength, neutral point and cutoff, depth polarity | Import | Tooth contrast; Photoshop's inverted depth |
| Second tip | A second stamp stream with its own image, size, spacing and scatter; a combine mode (Multiply, Darken, Burn, Dodge, Overlay, Hard Mix, Linear Height, union, colour) | Editor | Many inks, markers and oils; textured pencils |
| Colour | Hue, saturation and value jitter per dab and per stroke as ranges with curves; sub-colour mix; purity | Editor | Foliage, impressionist and glitter brushes |
| Edges | Wet edges (a curve on coverage), burnt edges, watercolor edge band (width, opacity, darkness, blur) | Editor | Markers, watercolours |
| Dynamics | Sensor-to-target curves with a maximum above 100%, plus initial direction, fade in steps, per-stroke random, and targets for count, bleed and gradation | Editor | Every app's dynamics |
| Dynamics | Procedural stand-ins for library images that brushes name but don't contain | Import | A third of Procreate brushes import blank or as hard circles |
| Extras | Bleed, tilt gradation, noise | Import | Procreate pencils, pastels and gouache |
| Taper | Capy's taper, plus fade in steps and speed-linked taper | Editor | Fades from Photoshop and Clip Studio |
| Mixing | Off, Blend colors, Running color, Smear, Wet paint; amount, density, stretch, pull, charge, dilution, attack, blur; a paint-like colour space | Editor | Thick paint, blenders, Mixer brushes, smudge |

`BrushSnapshot` already has count, scatter, 32 sensor mappings and taper, so these
extend it instead of adding a second saved brush type.

## Algorithm

```text
pen samples ─▶ smoothing ─▶ dab placement and dynamics (CPU)
                                │ 64-byte dab records, binned by tile
                                ▼
         ┌──────────── per frame, cheapest allowed path ────────────┐
         │ ordered micro-tiles │ super-dab │ stamp mixing │ ribbon   │
         └──────────────────────────┬───────────────────────────────┘
                                    ▼
                  stroke buffer (pooled, 16-bit unorm)
                                    │ live resolve in composition:
                                    │ opacity, blend mode, per-stroke
                                    │ grain, second tip, edges, threshold
                                    ▼
                      chunked merge into the layer at pen-up
```

- **Binning.** The CPU bins dab indices into 16, 32 or 64 px tiles by dab size
  (under 6k entries and about 25 KB per frame), so a pixel only walks the dabs that
  can reach its tile. Today every pixel of a 256² page walks every dab on that page.
- **Records.** A 64-byte stamp dab replaces the 160-byte contact record, which
  carries 96 bytes of dry-media fields that stamps don't use.
- **Ordered micro-tiles.** One compute dispatch walks each tile's dabs in order
  with the pixel's state in registers, so every accumulation rule is exact. Grain
  fixed to the canvas is fetched once per pixel; tips have mipmaps.
- **Stroke buffer.** 4 bytes per pixel for one colour plus a second-tip channel,
  8 with per-dab colour. At 0.5% flow over 200 dabs, 8-bit stalls by 44 codes,
  half-float drifts by 0.88 and 16-bit unorm by 0.006. A storage buffer of packed
  unorm16 works on every backend.
- **Super-dab.** For large magnified bitmap tips (dab at least 384 px, tip image at
  most half the dab size, six or more dabs a frame, order-free rule), the frame's
  dabs accumulate at the tip image's resolution and then stamp once at full
  resolution. On for the low and mid tiers.
- **Choosing a path.** The super-dab is allowed only when its error gate holds for
  the tip, spacing and flow, computed once at pen-down. All paths write the same
  buffer, so switching between them is not visible.
- **Merge.** At pen-up the stroke buffer merges into the RGBA32Float layer in
  bounded chunks. A 20 MP stroke is about 400 MB of traffic, roughly 40 ms on the
  low tier, so the merge must not block a frame. Undo, recovery and replay keep
  using saved samples.

| Brush feature | Path |
| --- | --- |
| Large magnified bitmap, order-free rule, six or more dabs a frame | Super-dab on the low and mid tiers |
| Per-dab opacity cap, Procreate gradual, per-dab Height or Subtract grain, several tips, scatter, moving grain, colour jitter | Ordered micro-tiles; order-free shortcuts err by 47–100/255 here |
| Opacity, blend mode, per-stroke grain, second tip combine, edges, threshold | Stroke buffer and live resolve, once per pixel per frame |
| Ribbon | A textured strip along the arc length into the stroke buffer |
| Everything else | Ordered micro-tiles |
| Canvas mixing | Stamp mixing path |

## Preview and smoothing

Pressure passes through the app-wide pressure curve
(`calibrated_stroke_point` in
[`input.rs`](../../../crates/layer-engine/src/input.rs)), then the brush's
smoothing, then the brush's dynamics curves (`sensor_value` in
[`brush.rs`](../../../crates/layer-engine/src/brush.rs)), and taper shapes the
stroke ends last. Stamp brushes keep that order.

Committed strokes stamp at document resolution. When zoomed out, the live preview
of the newest part of the stroke must evaluate at display resolution, as dry media
already do, or large stamp brushes at Fit miss their budget. With that tail, every
guaranteed brush size fits half of its tier's GPU budget; the low tier's 2048 px
goal needs the whole stroke previewed at display resolution.

## Cost model

The model below ranked the options before any device run. Device measurements
(next section) showed it overestimates real throughput, so its absolute numbers
are superseded.

```text
today      = dab pixels × (tip + grain taps) + page pixels × dabs per page × reject ops
             + touched pages × 64 Ki px × 56 B
micro-tile = dab pixels × tip taps × 1.08 + touched px × grain taps + touched px × 4–8 B × 2
sweep      = (travel × D + π/4 × D²) × 1.25 × 2 taps
super-dab  = dab pixels / down² + touched px × (1 + grain) taps,  down = min(4, D / tip size)
budget     = 50% of the tier's GPU frame: 6 / 4 / 3 ms
```

The low tier rates (1.9 G taps/s, 10 GB/s) come from a calibration run on the TCL
tablet. Mid and top tier rates come from the tier hardware table and are not
calibrated, and dispatch overhead is a guess. Both models rank the options; they
don't promise frame rates until a prototype is measured.

## Device measurements

A standalone prototype (an ignored GPU test, not production code) times each path
on the same 60-frame stroke at 9000 px/s and checks it against exact f64
stamping. Its `today` path emulates the production page kernel's shape: a
whole-page dispatch, 160-byte dab records, RGBA32Float state, grain per dab and
single-level tips. It leaves out the Perceptual encode, the opacity copy and the
selection and alpha-lock work, so the production kernel is slower than it.

GPU time per frame in ms, median, 1024 px chalk tip with Multiply grain, measured
2026-11-29 on prototype build 2a37a7f8d:

| GPU (device) | Spacing | today | micro-tiles | super-dab | Model for micro-tiles |
| --- | --- | --- | --- | --- | --- |
| Mali-G52 MC2 (TCL TAB 11 Gen 2) | 2% | 17.4 | 11.8 | 3.6 | 4.1 |
| Mali-G52 MC2 (TCL TAB 11 Gen 2) | 10% | 5.2 | 4.4 | 2.7 | 1.5 |
| Mali-G57 MC2 (XP-Pen Magic Note Pad) | 2% | 16.3 | 18.2 | 3.0 | 2.6 |
| Adreno 735 (Wacom MovinkPad Pro 14) | 2% | 11.2 | 8.3 | 1.2 | 0.3 |

At 2048 px and 2% spacing on the Mali-G52, today takes 41.7 ms, micro-tiles 28.5 ms
and the super-dab 10.0 ms. At 30 px, micro-tiles are 2.3–4.1× faster than today.
Every micro-tile and super-dab case stayed within 1.1/255 of exact stamping.

- **Micro-tiles gain only 0.8–1.5× at 1024–2048 px**, not the 3.5–8× the models
  predicted, and run about 3× slower than the model on Mali-G52 and 27× slower on
  Adreno 735. The Mali offline compiler shows the kernel is load/store-bound
  (11 load/store cycles against 4–6 arithmetic) at 50% occupancy with 40–46 work
  registers: every pixel reloads each dab's record from a storage buffer.
- **The super-dab delivers**: 2–5× over today on Mali and 5–9× on Adreno at
  1024–2048 px, at 100% occupancy, within its error gate.
- **The sweep was both slower and less accurate**: it failed its gate on
  direction-following, curved and 10%-spacing chalk strokes and on small tight
  turns, and on Mali-G52 it was slower than today. It is dropped.

Making micro-tiles load-efficient (more pixels per thread, a compact contiguous
dab record, a workgroup-shared dab list) and recalibrating the model to these
rows is the next step; the low tier's 1024 px guarantee for crisp tips depends on
it, because the super-dab only applies to magnified tips.

## Which path real brushes take

Running all 400 stamp brushes in the corpus through the path rules (at 512 and
1024 px) puts 52% on ordered micro-tiles, about 19% on micro-tiles where a fast
path was also allowed, 21% on stamp mixing, 5% on ribbons, about 3% on the
super-dab and 1 brush on the sweep. Random angle, size or flip jitter (158
brushes), per-dab opacity caps (93), several tip images (50) and scatter (36) are
what most often require ordered evaluation. The micro-tile kernel therefore
carries the engine.

## Simulation evidence

Approximations were compared with exact sequential stamping in 8-bit codes,
excluding one diameter at each end of the stroke.

| Experiment | p99 error | Verdict |
| --- | --- | --- |
| Swept soft round tip, 2% spacing, flow 0.15–0.95 | 0.14–1.17 | Pass |
| Swept hard round tip (hardness 0.95, flow 0.95), 2% / 10% spacing | 10.9 / 111 | Visible scallops; stay on stamps |
| Swept bristle tip, constant flow | 0.30–1.02 | Pass |
| Swept bristle tip, flow ramp over 4 segments | 20.9 | Split segments or use stamps |
| Super-dab, magnified chalk and watercolour tips | 0.81–0.96 | Pass |
| Super-dab, crisp tip at 1:1 or per-dab Height grain | 16.9–113 | Reject; use stamps |
| Order-free shortcut for a per-dab opacity cap | 47–190 | Reject; ordered compute |
| Dab thinning ×4, crisp star tip | 31–49 | Rejected |

Per-dab and per-stroke grain differ by 17–19/255 on average, so both stay.

The sweep rows come from CPU simulation of straight strokes. On devices, curved
and 10%-spacing bitmap strokes failed the sweep's gate, which is why it was
dropped.

## Alternatives

- **Patch today's kernel.** Crop stamp dispatches, hoist grain out of the dab loop
  and mipmap tips. About 1.4× at 1024 px and most of the small-brush gain, but
  56 bytes of state traffic per pixel per batch stays and caps large brushes near
  800 px on the low tier. Worth shipping first.
- **Instanced quads with hardware blending.** About 2× at 1024 px, but per-dab
  opacity caps and Procreate's gradual rule err by 41–100/255, grain is fetched per
  dab, spray dots waste quads, and many mobile GPUs can't blend RGBA32Float. Not
  chosen.
- **Dab thinning.** Keeping every m-th dab with m× weight works for soft tips, but
  crisp tips scallop, and where it works the super-dab is faster. Rejected.
- **Sweep (swept integral).** Prefix-summed rotated tip tables integrate all dabs
  on a segment in two taps per pixel. On devices it was slower than micro-tiles
  and failed its accuracy gate on most bitmap strokes, and only 1 of 400 real
  brushes qualified. Rejected after measurement.

## Colour mixing

Each app's mixing was reconstructed from manuals and measurements, counted over
the brush corpus, and simulated against Capy's blenders. The existing blenders
are 88–255/255 off for imported mixing brushes: Color Mixer never refills, the
wet path refills only at high pressure and caps pickup blur at 4 px, Smudge never
lowers alpha, and none of them support several tips, grain or a second tip.

Stamp brushes therefore get one mixing path inside the stamp engine. The Blend
tool's blenders and the wet presets stay as they are.

| App mode | In real brushes | Stamp mixing variant |
| --- | --- | --- |
| Clip Studio Blend | 44 of 52 mixing brushes | One colour picked up, carried and refilled per dab |
| Clip Studio Running color | 3 of 52 | Pickup image with a separable blur |
| Clip Studio Smear | 5 of 52 | One colour, keeping the layer's alpha |
| Procreate Wet Mix | 4 of 21 active | Pickup image; glazes read the layer as it was before the stroke |
| Photoshop Mixer and Smudge | Rare in files | Pickup image kept between strokes until cleaned |
| Krita smear and dulling | 15 shipped presets | Pickup image snapped to whole pixels, or one colour |

Mixing stamps paint into a working copy of the touched 64 px tiles (RGBA16F,
seeded from the layer on first touch, so undo, reads of the layer before the
stroke and opacity caps still work). Each batch of up to three dabs runs a pickup
pass and then the normal stamp deposit, with a barrier between them, so no dab
reads a pixel another thread is writing. Three dabs per batch at 5% spacing or less
stays within 1.7/255 of strict order.

| Low tier brush pass (ms) | Wet today | Smudge today | One colour | Pickup image |
| --- | --- | --- | --- | --- |
| 512 px, 10% spacing | 2.73 | 5.21 | 1.73 | 1.75 |
| 512 px, 2% spacing | 13.81 | 13.94 | 4.17 | 5.46 |
| 1024 px, 10% spacing | 5.51 | 17.24 | 3.61 | 3.62 |
| 1024 px, 2% spacing | 18.87 | 22.65 | 7.35 | 9.71 |

Two thirds of Clip Studio mixing brushes from 2.0 on use perceptual mixing, in
which blue and yellow make green. Oklab gives a grey blue instead, so stamp mixing
needs a paint-like colour model of our own, calibrated against captures.

Once the one-colour pickup matches Color Mixer and the wet blender, those presets
should move onto it, so there is one averaged-pickup implementation.

## Sub-designs

Each was simulated against an exact reference where one exists; costs are model
estimates for the low tier and still need the recalibration above.

- **Edges.** Wet edges are a curve on coverage and burnt edges a darkening of low
  coverage against the layer below; both run in the live resolve and the merge
  with no extra storage. Clip Studio's watercolor edge band uses a two-pass
  separable parabolic erosion of the stroke coverage followed by a separable blur.
  The erosion matches its 2D reference exactly; today's 8-tap ring in
  `stroke_edge.wgsl` is 25–39/255 off at radii of 6–12 px.
- **Ribbon.** The path is split adaptively into short oriented segments binned
  like dabs. Each pixel takes the closest segment within one pass of the stroke,
  so bends don't fold over, and genuine self-crossings accumulate as separate
  passes. Error against a finely sampled reference is 4.7/255 RMSE, against
  62/255 for naive per-segment stamping.
- **Paint-like mixing.** Two-constant Kubelka–Munk mixing over six spectral bands,
  from public theory with our own band basis: blue and yellow make green, cyan and
  red make a dark olive, and colours round-trip exactly. About 114 operations per
  mix, with no lookup tables, inside the stamp mixing path's working tiles.
- **Preview matches commit.** Every random draw (scatter, jitter, tip choice)
  hashes the stroke's seed with the dab and particle index, and grain and tips
  sample mipmaps at the preview's scale. At a 4× Fit downscale the preview stays
  within 3.1/255 RMSE (15/255 max) of the downsampled committed stroke, against
  26/255 RMSE with unseeded randomness and unfiltered grain.
- **Dense sprays.** Particles bin by their own size, not the brush's, into 16 px
  tiles with a compact 32-byte record. Up to 100 particles per dab need no separate
  path; the stamp count limit (`MAX_BRUSH_STAMP_COUNT`, 16 today) rises to 100.
- **Engine invariants.** Predicted and held taper dabs never touch the stroke
  buffer; they go to a transient preview buffer. Released taper dabs stamp before
  `finish_persistent_stroke` starts the merge. A mid-stroke correction rebuild
  clears the stroke buffer and re-stamps; `replay_completed` cancels a draining
  merge first. Undo, `flush_pending_edits` and `capture_session` drain or cancel a
  pending merge before reading the layer. Selection clipping and alpha lock apply
  identically in the live resolve and the merge. Perceptual encoding happens once
  in the resolve and once in the merge, not per dab. Mono coverage stays 16-bit
  unorm in HDR documents, while colour and mixing buffers use RGBA16Float.
