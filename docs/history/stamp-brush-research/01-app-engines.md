# How the four apps' stamp engines work

[Stamp brushes: research and design](../stamp-brush-research.md)

All four apps run the same stages: smooth the input, place dabs by distance,
evaluate each dab's size, angle, flow and colour, rasterize its tip with optional
texture, accumulate into a per-stroke buffer, apply stroke-level effects, and
composite onto the layer. They differ in a bounded set of places, listed under
[conflicts](#conflicts).

Clip Studio Paint, Photoshop and Krita render dabs on the CPU with tiled memory.
Procreate renders brushes and smudge on the GPU (Metal). None of them documents
how.

## Accumulation within a stroke

| App | Model |
| --- | --- |
| Clip Studio | "Brush density" builds coverage by over within the stroke; "Opacity" caps the stroke. "Blend tips with Darken" switches to max. |
| Procreate | Six rendering modes stored as three flags. The four glazes use a stroke buffer: Light keeps the strongest dab, Uniform caps each dab at its own opacity, Intense builds by over, Heavy builds gradually. The two blending modes paint each dab straight onto the layer, so the sidebar opacity acts per dab. |
| Photoshop | Each dab raises coverage toward its own opacity by its flow. With constant opacity this is opacity × (1 − Π(1 − flow × mask)). Pressure on opacity therefore caps each dab, not the finished stroke. |
| Krita | Wash paints into a temporary layer with a ceiling that eases toward the dab's opacity; Clamp raises coverage toward each dab; Build-up paints straight into the layer and ignores flow. |

With one colour and a constant cap, over, max and the constant cap are
order-free: any dab order gives the same pixels. Per-dab opacity caps, Procreate's
gradual and room-left rules, Krita's easing ceiling and per-dab colour need dab
order.

## Texture

| App | Anchoring | Applied | Modes |
| --- | --- | --- | --- |
| Clip Studio | Canvas | Per dab ("Apply by each plot") or per stroke | 10, including Compare, Outline and its own Height |
| Procreate | Texturized: canvas. Moving: dab, rolling by Movement 0–100% | Moving per dab, Texturized per stroke | 13, including Height and Linear Height |
| Photoshop | Canvas | Per tip or per stroke | 10; depth against pressure is inverted for most modes |
| Krita | Canvas | Per dab only | 16, with hard and soft strength variants |

Procreate's Moving grain can also grow with the brush (Zoom), turn with the stroke
(Rotation) and keep its size when the pen tilts (Size compression).

## Second tip

- **Clip Studio:** a 2-brush shape with its own gap, spray and texture, 13 combine
  modes, and optional colour.
- **Procreate:** two complete brushes into two buffers. Normal combine is a union.
- **Photoshop:** a dual brush combined per stroke; only the overlap paints.
- **Krita:** a masking brush: a second preset into a mask, per stroke, in Wash only.

## Canvas mixing

| App | Mode | Behaviour |
| --- | --- | --- |
| Clip Studio | Blend | One colour averaged over the footprint, carried along the stroke and refilled per dab by Amount of paint; Density of paint mixes alpha; Color stretch carries the start colour |
| Clip Studio | Running color | A per-pixel blur of about 30% of the size, tinted and slightly offset |
| Clip Studio | Smear | Mixing that keeps the layer's alpha and allows blend modes |
| Procreate | Wet Mix | A tip-sized pickup image; dilution, charge, attack, pull, grade and blur; glazes read the layer as it was before the stroke |
| Photoshop | Mixer Brush, Smudge | A pickup image and a reservoir kept between strokes; Smudge carries pixels; Finger Painting starts with the brush colour |
| Krita | Color Smudge | Smearing copies from the previous dab's place at whole-pixel offsets; Dulling mixes a mean colour; both can erase alpha |

Each dab reads what the previous dab left, so mixing is a serial chain in every
app.

## Edges

- **Clip Studio:** the watercolor edge adds a band outside the stroke, live or
  after pen-up, with blur.
- **Procreate:** wet edges act as a curve on coverage. Burnt edges re-blend thin
  areas with the layer below.
- **Photoshop:** a Wet Edges checkbox; most likely a curve on accumulated coverage.
- **Krita:** none in the Pixel engine.

## Feature matrix

| Feature | Clip Studio | Procreate | Photoshop | Krita |
| --- | --- | --- | --- | --- |
| Spacing | % of tip size; Auto Narrow, Normal, Wide by hardness | Non-linear slider on the dab's short side; pixel floor; two versions | 1–1000% of diameter; off means one dab per event | Ellipse in the dab frame; auto from the square root of size |
| Timed dabs | Continuous spray | Blending modes keep building while held | Build-up | Airbrush rate |
| Count and scatter | Spray particles with bias and direction | Count up to 16, lateral and linear jitter | Count 1–16, scatter on both axes | Scatter X and Y |
| Tips | Circle or images (grey, two-colour, colour); several tips with six orders; ribbon | Shape image or round | Computed or sampled; separate bristle, erodible and airbrush tips | Generated masks, images, text, image pipes |
| Angle sources | Pen direction (barrel), line direction, random | Follow stroke, azimuth, barrel roll, random | Direction, initial direction, pen tilt, rotation | Drawing angle, rotation, tilt direction, fuzzy |
| Dynamics | Pressure, tilt, velocity, random per setting, with minimum | Pressure, tilt and speed per property; per-brush pressure curve | A control per setting, fade in steps, jitter, minimum | Several sensor curves per option, combined by multiply, add, max, min or difference |
| Blend modes | Layer modes plus tool-only modes (Compare density, Erase compare, Background, Replace alpha) | Layer modes plus Behind | Layer modes plus Behind and Clear | All composite operations |

## Conflicts

Most differences are units or names and convert at import. Five are behavioural
and need their own code: accumulation rules, texture mode formulas, dual-tip
combining, edge effects and colour mixing. Only edges and mixing need separate
algorithms; the rest are switches inside one kernel.

| Conflict | Resolution |
| --- | --- |
| Opacity is a stroke cap (Photoshop, Clip Studio, Procreate glazes, Krita Wash) or per dab (Procreate blending, Krita Build-up) | An accumulation rule per brush, set from the source mode |
| Per-dab caps differ (Photoshop hard cap, Krita easing ceiling, Procreate Uniform Glaze) | Rule variants in the ordered kernel |
| Flow curves differ (Krita Build-up ignores flow; Procreate's slider is non-linear) | Canonical linear flow; the curve is kept as import data |
| Spacing metrics differ (diameter, short side, ellipse, Auto) | Converters per app; Clip Studio's Auto needs measured values |
| Angle names differ (Clip Studio's "Pen tilt" is barrel rotation) | Canonical angle sources, renamed at import |
| Same texture mode name, different maths (Clip Studio Height is not Photoshop Height) | Mode IDs namespaced per app family, implemented from the observed behaviour |
| Photoshop inverts depth against pressure for most modes | The importer flips the curve per mode |
| Dual combining (Procreate union, Photoshop overlap, Clip Studio colour) | A combine enum covering all three |
| Wet edges (coverage curve, outside band, burnt re-blend) | Three resolve effects |
| Units (Clip Studio sizes in mm) | Converted at the document's dpi, 350 when the document has none |
