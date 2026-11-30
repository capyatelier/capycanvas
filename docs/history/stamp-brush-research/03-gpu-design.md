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
                                │ 32-byte dab records, written per tile
                                ▼
       ┌─────────────── one path per stroke, chosen at pen-down ───────────────┐
       │ ordered tiles at  │ ordered tiles at   │ stamp mixing │ ribbon        │
       │ tip resolution    │ full resolution    │              │               │
       └────────────────────────────────┬──────────────────────────────────────┘
                                        │ zoomed out: live stroke at display
                                        │ resolution, full resolution catches
                                        │ up from the dab journal
                                        ▼
                      stroke buffer (pooled, 16-bit unorm)
                                        │ live resolve in composition:
                                        │ opacity, blend mode, per-stroke
                                        │ grain, second tip, edges, threshold
                                        ▼
                          chunked merge into the layer at pen-up
```

- **Binning.** The CPU bins dabs into 16, 32 or 64 px tiles by dab size and
  writes each tile's dab records one after another, so a pixel walks only the
  dabs that can reach its tile, with no index to follow. Today every pixel of a
  256² page walks every dab on that page.
- **Records.** A 32-byte stamp dab (inverse axes, centre, flow, cap and mip level,
  half precision where the error gates allow) replaces the 160-byte contact
  record, which carries 96 bytes of dry-media fields that stamps don't use.
- **Ordered tiles at full resolution.** One compute dispatch walks each tile's
  dabs in order with the pixels' state in registers, so every accumulation rule
  is exact. Each thread handles four pixels along a row, so one record load
  serves four pixels; the stroke buffer is read only where the tile already has
  coverage, and grain fixed to the canvas is fetched once per pixel from a packed
  texture. Tips have mipmaps. On the Mali-G57 this raised occupancy from 50% to
  100% and cut load/store work from 5.5 to 2.0 cycles per pixel.
- **Ordered tiles at tip resolution.** When the dab is at least twice the size of
  its tip image (most tip images are 512 px or smaller), the same ordered loop
  runs on a grid at the tip's resolution, `down = min(4, dab size / tip size)`.
  One record load then serves up to 32 full-resolution pixels and the loop does
  a sixteenth of the tip reads. Grain fixed to the canvas stays at full
  resolution: each grid cell follows the ordered accumulation at four grain
  values, and a second pass interpolates between them by each pixel's grain
  while it upsamples into the stroke buffer. Applying grain once after
  upsampling is not enough, because a Glaze cap per dab doesn't commute with
  grain. The grid is RGBA16Float, about 6 MB for a 12 MP canvas at `down` 4.
  It serves Build-up, Glaze, Procreate gradual and smooth grain fixed to the
  canvas (Multiply, Height, Linear Burn, Color Burn, Subtract, Overlay). Tips
  that aren't magnified, hard analytic tips, grain that moves with the dab,
  threshold grain (Hard Mix, Threshold), fine colour jitter and sprays of
  particles much smaller than the tip stay at full resolution.
- **Stroke buffer.** 4 bytes per pixel for one colour plus a second-tip channel,
  8 with per-dab colour. At 0.5% flow over 200 dabs, 8-bit stalls by 44 codes,
  half-float drifts by 0.88 and 16-bit unorm by 0.006. A storage buffer of packed
  unorm16 works on every backend.
- **Choosing a path.** The path is chosen once per stroke at pen-down from the
  brush's settings and its largest size, so a stroke never changes path partway.
- **Merge.** At pen-up the stroke buffer merges into the RGBA32Float layer in
  bounded chunks. Measured merges cost 4.8–5.1 ms per megapixel on the Mali-G57
  and 1.9–2.9 ms on the Adreno 640, so a 12 MP stroke takes about 60 ms on the
  Mali and must merge about 1 MP a frame. Undo, recovery and replay keep using
  saved samples.

| Brush feature | Path |
| --- | --- |
| Bitmap tip magnified at least 2×, with no grain or smooth grain fixed to the canvas, any accumulation rule, size and angle jitter, scatter, several tips | Ordered tiles at tip resolution |
| Tip not magnified, hard analytic tip, grain moving with the dab, threshold grain, fine colour jitter, small-particle sprays | Ordered tiles at full resolution |
| Opacity, blend mode, per-stroke grain, second tip combine, edges, threshold | Stroke buffer and live resolve, once per pixel per frame |
| Ribbon | A textured strip along the arc length into the stroke buffer |
| Canvas mixing | Stamp mixing path |

Order-free shortcuts err by 47–100/255 on per-dab opacity caps and Procreate's
gradual rule, so every path stays ordered.

## Preview and smoothing

Pressure passes through the app-wide pressure curve
(`calibrated_stroke_point` in
[`input.rs`](../../../crates/layer-engine/src/input.rs)), then the brush's
smoothing, then the brush's dynamics curves (`sensor_value` in
[`brush.rs`](../../../crates/layer-engine/src/brush.rs)), and taper shapes the
stroke ends last. Stamp brushes keep that order.

Committed strokes stamp at document resolution. When zoomed out, the live stroke
can evaluate at display resolution while full-resolution stamping catches up in
the GPU time each frame leaves over, finishing after pen-up. Modelled for the TCL
at Fit (0.42 scale) on the official ellipse stroke at 7800 px/s:

| Size, 2% spacing | Live stroke | Tip-resolution catch-up | Full-resolution catch-up |
| --- | --- | --- | --- |
| 1024 px | 1.4 ms a frame | Keeps up; nothing left at pen-up | Done 1.6 s after pen-up |
| 2048 px | 2.0–2.9 ms a frame | Done 1.4–3.5 s after pen-up | Done 7–9 s after pen-up |

The targets aim for 100–250 ms of stroke refinement on the low tier, so the
display-resolution stroke covers brushes that can't take the tip-resolution
path and sizes above 1024 px; it does not replace a fast kernel. With seeded
randomness and mipmapped grain (see [sub-designs](#sub-designs)), the preview
stays within 3.1/255 RMSE of the committed stroke.

The display-resolution buffer is only a view. The record of truth is a **dab
journal**: the stroke's seed, its finished dabs and how many of them have reached
full resolution.

- **Undo** of a stroke that is still catching up cancels its queue and restores
  the layer at once, without waiting for the backlog.
- **A second stroke** on the same layer queues behind the first, at most two
  deep, and strokes commit to the layer in order.
- **Recovery** saves the samples and the seed at pen-up, and capture finishes or
  replays the catch-up before it reads the layer.
- **Zooming in mid-stroke** keeps showing the upscaled preview while catch-up does
  visible tiles first; new dabs stamp at full resolution from 0.75 scale.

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

Per-GPU rates were later refitted to the device rows: on the Adreno 735 the fit
was within 15% in sample and 23% leaving one size out. Even so, the model fitted
to one Mali-G57 tablet predicted 1.4 ms for tip-resolution tiles where another
Mali-G57 tablet measured 3.6 ms. Model figures rank paths; device runs set the
budgets.

## Device measurements

A standalone prototype (an ignored GPU test, not production code) times each path
on the same 60-frame stroke at 9000 px/s and checks it against exact f64
stamping. Its `today` path emulates the production page kernel's shape: a
whole-page dispatch, 160-byte dab records, RGBA32Float state, grain per dab and
single-level tips. It leaves out the Perceptual encode, the opacity copy and the
selection and alpha-lock work, so the production kernel is slower than it.

### First run on the tier tablets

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

### Load-efficient tiles and the tip-resolution path

The next two rounds ran on the Huion Kamvas Pad 12 (Mali-G57 MC2) and the Galaxy
Note 10 (Adreno 640), which is also the low tier's phone reference, so the tier
tablets stayed free for other work. Mali clocks roughly doubled between short
bursts and sustained work, so each case now replays its stroke for at least 3 s
before it is timed. Medians of three runs on builds 338db4652 and 04f3177ff,
measured 2026-11-30, chalk tip with Multiply grain at 2% spacing, Build-up:

| GPU | Size | today | first micro-tiles | full-resolution tiles | tip-resolution tiles | super-dab |
| --- | --- | --- | --- | --- | --- | --- |
| Mali-G57 | 1024 px | 11.3* | 20.7 | 10.4 | 3.6 | 5.4 |
| Mali-G57 | 2048 px | 25.3 | 30.7* | 25.9 | 11.4 | 15.1 |
| Adreno 640 | 1024 px | 18.4 | 13.4 | 5.2 | 1.9 | 7.2 |
| Adreno 640 | 2048 px | 32.3 | 24.1 | 11.9 | 6.0 | 25.1 |

\* Not timing-consistent in all three runs.

The ordered workload gives every dab a random size (0.75–1.25×), a random angle
and its own Glaze cap (0.35–0.90), over the same grain:

| GPU | Size, spacing | full-resolution tiles | tip-resolution tiles |
| --- | --- | --- | --- |
| Mali-G57 | 1024 px, 2% | 11.1 | 4.3 |
| Mali-G57 | 1024 px, 10% | 3.7 | 2.9 |
| Mali-G57 | 2048 px, 2% | 26.6 | 13.2 |
| Adreno 640 | 1024 px, 2% | 5.9 | 2.3 |
| Adreno 640 | 1024 px, 10% | 1.7 | 1.5 |
| Adreno 640 | 2048 px, 2% | 13.0 | 7.2* |

- **Full-resolution tiles.** Four pixels per thread with the compact record made
  them 2.0× faster than the first micro-tiles on the Mali-G57 and 3.0× on the
  Adreno 640 (geometric mean over 32 cases), the fastest variant in 31 and 28 of
  them. A workgroup-shared dab list was slower. At 1024 px they still take
  10.4 ms on the Mali at 2% spacing, and 3.3 ms at 10%.
- **Tip-resolution tiles** beat full-resolution tiles in every case on both GPUs,
  by 1.2–3.5× for Build-up and 1.1–2.6× for the ordered workload, and the
  super-dab by 1.3–1.7× on Mali and 3.8–5.5× on Adreno, while keeping every rule
  ordered. They replace the super-dab.
- **Budget.** Within the low tier's 6 ms half budget at 2% spacing,
  tip-resolution tiles reach 1024 px on both GPUs for both workloads; full-
  resolution tiles reach 256 px on the Mali and 1024 px on the Adreno.
- **Accuracy.** Every case passed its gates. Tip-resolution tiles stayed within
  0.88/255 of exact stamping (p99 at most 0.43), full-resolution tiles within
  0.06/255.
- **Desktop GPUs** finish every case in under 0.03 ms, so the path choice only
  matters on tablets.
- **The low-tier tablet** (TCL, Mali-G52) hasn't run these builds. In the first
  run it was 1.3–1.5× faster on micro-tiles than the two Mali-G57 tablets, which
  suggests it is no slower than the Huion, but the tablet guarantee needs its own
  sustained run.

## Which path real brushes take

Random angle, size or flip jitter (158 of the corpus's 400 stamp brushes),
per-dab opacity caps (93), several tip images (50) and scatter (36) are what most
often require ordered evaluation, which is why every path is ordered. Running the
corpus through the path rules at 1024 px:

| Path | Brushes | Share |
| --- | --- | --- |
| Ordered tiles at tip resolution | 171 | 43% |
| Ordered tiles at full resolution: tip not magnified at this size, mostly Photoshop sampled tips | 60 | 15% |
| Ordered tiles at full resolution: analytic round tip | 40 | 10% |
| Ordered tiles at full resolution: moving grain, per-dab threshold grain, small-particle sprays | 26 | 7% |
| Stamp mixing | 83 | 21% |
| Ribbon | 20 | 5% |

The tip-resolution share is 35% at 512 px and 56% at 2048 px. Where a file
doesn't state its tip size, 256 px is assumed for Clip Studio and Krita and
512 px for Procreate, so the shares are estimates. Soft analytic tips could be
drawn from a tip image to reach the tip-resolution path; hard ones can't.

## Simulation evidence

Approximations were compared with exact sequential stamping in 8-bit codes,
excluding one diameter at each end of the stroke.

| Experiment | p99 error | Verdict |
| --- | --- | --- |
| Swept soft round tip, 2% spacing, flow 0.15–0.95 | 0.14–1.17 | Pass |
| Swept hard round tip (hardness 0.95, flow 0.95), 2% / 10% spacing | 10.9 / 111 | Visible scallops; stay on stamps |
| Swept bristle tip, constant flow | 0.30–1.02 | Pass |
| Swept bristle tip, flow ramp over 4 segments | 20.9 | Split segments or use stamps |
| Super-dab, magnified chalk and watercolour tips | 0.81–0.96 | Pass, later replaced |
| Super-dab, crisp tip at 1:1 or per-dab Height grain | 16.9–113 | Reject; use stamps |
| Tip-resolution tiles, random size and angle, Glaze cap per dab, Multiply grain, 1024–2048 px | 0.15–0.38 | Pass |
| Tip-resolution tiles with grain applied once after upsampling, Glaze cap per dab | 11.1–11.4 | Reject; follow four grain values |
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
  crisp tips scallop, and where it works tip-resolution tiles are faster. Rejected.
- **Super-dab.** Accumulating a frame's dabs at the tip's resolution with an
  order-free rule and stamping the result once. It passed its gate and was 2–9×
  faster than today, but it allowed only order-free rules, about 3% of real
  brushes, and ordered tip-resolution tiles turned out faster on both research
  GPUs. Replaced.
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
estimates for the low tier and still need device runs.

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
