# Brush renderer

This document specifies how brushes other than stamps draw their contacts. Stamp
brushes have [an engine of their own](internals/stamps.md). The destination-aware
extension is specified in [gpu-brush-engine.md](reference/gpu-brush-engine.md).

## Input and placement

`layer-engine` drains ordered platform samples, applies pressure calibration and
sensor mappings, and places contacts by traveled distance. Each resolved `Dab`
is a fixed-size GPU record:

| Field | Meaning |
| --- | --- |
| `center: f32x2` | Document-space contact center |
| `radii: f32x2` | Ellipse axes after size and aspect dynamics |
| `rotation: f32x2` | Precomputed cosine and sine |
| `motion: f32x2` | Document-space movement since the previous contact, or the angle of the tip that carries paint |
| `color: f32x4` | Resolved linear per-contact color and alpha |
| `flow: f32` | Resolved pigment feed; analytic dry media use one and carry Strength-scaled pressure in contact |
| `hardness: f32` | Analytic edge hardness |
| `texture_sign: f32x2` | Pre-resolved horizontal and vertical tip flips |
| `material: f32x4` | Grain depth, pull, remaining paint charge, and deform strength |
| `previous: f32x4` | Radii and rotation of the previous contact, for swept footprints |
| `contact: f32x4` | Pressure, tilt, distance in diameters, and stroke seed |
| `previous_contact: f32x4` | The same values at the previous contact |
| `dilution: f32` | Share of water in the paint |

Tip identity, execution class, shared texture transforms, paint/erase mode,
layer, per-stroke Opacity ceiling, and conservative damage are stored once per contiguous batch. Brush
properties are frozen at pen-down, and the deterministic seed is mixed with the
stroke ID.

## GPU raster

`layer-render-wgpu` uploads the contiguous contacts once, sorts them into the tiles
they touch and paints them in [compute kernels](internals/stamps.md). A kernel either
evaluates analytic elliptical coverage or samples an `R8Unorm` tip. Brushes with grain
have their own kernel, so ordinary ink does no texture work.

Ordinary contact accumulation is:

```text
request = tip coverage × strength × color alpha
canvas = (1 − request) × canvas
       + request × ((1 − opacity) × stroke_start + opacity × source)
```

Paint uses premultiplied `source=(color,1)`; Erase substitutes zero. Partial
Opacity retains immutable starting paint for touched pages, allowing later
colors to replace earlier pigment within the same ceiling. Full-opacity
Flow brushes retain their deposition path without extra stroke state. Swept
dry media derive each request from their analytic optical-dose integral.

Raster is incremental. A normal display frame processes only contacts generated
from newly drained samples, applies the batch damage scissor, and keeps the
updated layer texture for later frames. Predicted contacts use replaceable
preview storage and never mutate persistent paint, stroke coverage, watercolor
wetness, carried paint, or undo history.

## Brush range

One contact primitive supports G‑Pen, pencil, eraser, paintbrush, airbrush,
chalk, marker, scatter/spray, dual texture, blend, smudge, wet mix, and liquify.
Sensor mappings control geometry, coverage, color, material transfer, and
deformation. Dry flow configuration remains the exact zero-state fast path.
Full-opacity Uniform contact profiles and Uniform retouching use
stroke-ID-keyed R32Float coverage. Partial-opacity pointwise paint retains one
immutable RGBA starting page per touched page; mixing stamps
carry a spatial GPU paint load; and smudge uses ordered backtrace advection. Watercolor
injects its accepted dabs into a wash that the GPU keeps simulating on the
layer's Paper after pen-up, and paces its changes into the layer's own pages.
The brush carries water and pigment in its own belly and tip. See
[Watercolor](internals/watercolor.md).
The optional after-stroke edge remains only for non-watercolor brushes that
request it.

## Correctness rules

- Place contacts by traveled distance, not event count.
- Interpolate angular sensors across the shortest wraparound path.
- Keep contact order unless an operation is proven order-independent.
- Clamp diameter, aspect, scatter, spacing, and mappings before loop bounds.
- Save real samples only; predicted samples remain visual-only.
- Never perform an implicit GPU readback for drawing or presentation.
- Capture drawing selection coverage per stroke. It limits stored pigment and
  water; a Watercolor wash keeps water and pigment out of the cells its stroke's
  selection excludes. Changing the selection does not rewrite old paint.
- The edges of saved watercolor wetness remain a live effect of the combined wet
  layer, not of each stroke's past selection. The outside band may extend beyond
  deposited paint. Use **Mask: reveal selection** for a strict final-appearance
  boundary; the layer mask clips pigment and its halo without baking or drying
  either field.

## Performance rules

The live path has one contiguous contact upload and one small style-table upload.
Shaders, pipelines, and samplers are prepared. Contact flags and accumulation
select the material variant for the captured stroke. Startup prepares the brush's
direct, destination and Liquify recipes before input is ready;
revisiting that style reuses its compiled recipes. Full-opacity Flow contact needs
no stroke-state page. Destination brushes build small neighborhood bind groups
for touched sparse pages. Smudge brushes dispatch
all page jobs of a batch in one compute pass, with color and color-with-coverage kernels; pointwise brushes
of every blend mode use dry kernels with color and color-with-coverage entries.
Both prevent an unused coverage feature from writing its state target. A single pass plan supplies the same attachment decision to page
allocation, committed rendering, and prediction.
[Liquify](internals/liquify.md) batches sparse coordinate-map updates and
reconstructs color from the session's starting pixels, with separate passes for
the map, first-touch mip reductions and color. Only damaged
pixels are rasterized and recomposited. Export readback and completed-work waits are explicit cold or benchmark
operations.

The current measured results and exact workload are in
[gpu-raster-benchmarks.md](development/gpu-raster-benchmarks.md).
