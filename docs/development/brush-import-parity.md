# Brush import parity roadmap

[Developer guide](README.md) · [Brushes](../internals/brushes.md) · [Open and import](../ui/open-and-import.md)

Parity means a brush imported from Photoshop (`.abr`), Clip Studio Paint
(`.sut`, `.sutg`) or Procreate (`.brush`, `.brushset`) paints the way it did in
that app. Imports go through `crates/layer-host/src/brush_files/` and land in
the brush library. The import sheet lists each known loss once per file
(`BrushImportNote`). **Silent** marks losses the sheet doesn't name; a file can
have both. Brush formats from other apps, such as Krita's `.kpp` and `.bundle`,
don't import.

## Brushes with two tips

Capy can't import the two parts of a dual brush together. When the main brush
imports, only that part is kept. A brush can still cycle through several images
for one tip.

| Source | Today | What import needs |
| --- | --- | --- |
| Photoshop Dual Brush | First tip only; reported when Dual Brush is on | Read the dual brush's own tip, size, spacing, scatter, count, flip and mode, and check each combination against a reference stroke. Try Mask for Multiply |
| Procreate dual brushes | First brush only; reported when the brush contains `Sub01/Brush.archive` | Map the second brush's shape, size, spacing, scatter, rotation and combine mode |
| Clip Studio 2nd brush tip | **Silent.** Not read | Find where the sub tool database stores it, then map it as above |

Mapping needs real exports from each app, with the second tip on and off, a
known mode and a reference stroke. The [second tip](../internals/brushes.md#second-tip)
also limits what an import can reproduce:

- **Marks outside the first tip.** Dry second tips can mask or shade the first
  tip's mark, and wet stamps can mix two colours in the fresh paint. Neither can
  leave a mark outside the first tip, which Normal, Screen, Add and Lighten
  combinations do.
- **Wet brushes.** A wet brush whose second tip breaks up its pickup and deposit
  needs wet Mask.
- **Second-tip settings.** The second tip has no grain, colour dynamics or
  pressure dynamics of its own.
- **Export.** Exporting to `.abr` drops the second tip.

## Photoshop brushes

| Gap | Capy today | What parity needs |
| --- | --- | --- |
| Pen controls without a Capy sensor | Left off. The sheet gives a general warning for the controls the reader checks | A sensor for each control |
| Tilt and projection | **Silent.** No true projection or separate tilt scale | Photoshop's tilt projection and scale |
| Several fade lengths | **Silent.** All controls share the longest fade, up to 10,000 steps. Size, flow and opacity can rise where they should fade | A fade length and direction per control |
| Scatter and count | **Silent.** Both Axes sets equal ranges along and across the stroke. Scatter stops at five tip widths and count at 16 | Photoshop's scatter range, and counts up to Capy's limit |
| Wet and Mix jitter in the mixer brush | **Silent.** The larger jitter controls wetness; separate controls and fades are lost | Separate jitters |
| Texture Each Tip | **Silent.** Depth can vary by dab; other textures apply once to the stroke. Some modes share a result and unknown modes use Multiply | Each texture mode with its own maths |
| Texture jitter | **Silent.** Jitter imports per dab or per stroke; only per-dab jitter keeps the pen control | Both, with the pen control |
| Color purity | Left off; reported | Purity in colour dynamics |
| Build-up | **Silent.** Becomes flow with timed painting left off, so holding the pen still adds no paint | Map the rate and check the mark at rest |
| Spacing switched off | **Silent.** The spacing value is read even when spacing is off | Photoshop's spacing when it's off |
| Wet edges, tip noise | Both left off; reported | Wet edges on imported stamps, and tip noise |
| Bristle and erodible tips | Round tips when there is no sampled image; reported for the two recognised tip types | Bristle shape, length, thickness, stiffness and wear |
| Brush blend modes without a Capy mode | Set to Normal; reported | The missing modes |
| Missing images | A missing tip skips the brush and a missing pattern leaves off the texture; reported. A pattern that fails conversion is dropped silently | — |

## Clip Studio brushes

| Gap | Capy today | What parity needs |
| --- | --- | --- |
| Colour tips and main and sub colour channels | **Silent.** Collapsed to darkness times alpha, or alpha | Coloured tips and both colour channels |
| Pressure and tilt curves | **Silent.** Size, opacity and flow share the first non-linear curve found for each input; other settings can't have their own | A curve per setting |
| Tilt range | **Silent.** Tilt can't raise a setting above its full value | Tilt gain above full value |
| Auto spacing | **Silent.** The three automatic gaps become 25%, 10% or 5% of tip size | Clip Studio's spacing law |
| Ribbon strokes | **Silent.** Rotated, spaced stamps | Ribbon rendering |
| Spray | **Silent.** Particle size becomes the tip size; spread, count and bias import. Particles don't turn toward the centre and don't spray at rest | Both behaviours |
| Texture emphasis | **Silent.** Doubles texture depth, up to 100% | Clip Studio's emphasis |
| Watercolor edge | **Silent.** Skipped | Its blur, brightness and texture modes |
| Ink amount, density, running colour and colour stretch | **Silent.** Paint amount sets charge and dilution, stretch sets Pull, running colour can add blur and some mixing settings select Paint. Separate density, blur radius and brightness correction are lost | Clip Studio's mixing model |
| Stroke correction | **Silent.** Correction, sharp corners and correction by speed or scale don't import | The matching correction |
| View-linked size | **Silent.** The size stays fixed in drawing pixels as you zoom | Size linked to the view |
| Start and end | **Silent.** Only size taper is read, and only eligible brushes use it | Taper on opacity, flow and other targets |
| Other settings | **Silent.** Brush blend mode, anti-aliasing level, colour jitter and the sub tool's own pressure graph don't import | Each setting |
| Missing materials | Missing images are skipped: without a tip image the brush is round, and without a texture the stroke is plain. Failed lookups are reported | — |
| Preview images | A preview can stand in for a tip or texture; reported | — |
| Millimetre sizes | The document's resolution when available, otherwise 350 PPI; reported | — |

## Procreate brushes

| Gap | Capy today | What parity needs |
| --- | --- | --- |
| StreamLine, stabilisation and motion filtering | **Silent.** The strongest one is used | Each smoothing kept separately |
| Spacing jitter | **Silent.** Imports at a fixed strength; pressure can't vary it | Pressure on spacing jitter |
| Fall-off | **Silent.** A positive fall-off makes opacity rise over its dabs instead of falling | Fall-off that fades |
| Speed effects | **Silent.** Negative values, which thin or lighten fast strokes, are skipped | Keep speed effects that reduce size or opacity |
| Separate touch and Apple Pencil settings | **Silent.** One set, preferring the Pencil's taper | Separate settings by input |
| Shape | **Silent.** Random start sets the initial stroke direction. Partial or reversed rotation becomes full rotation or none. Roll and azimuth can turn the tip; lateral and lengthwise jitter import | Each shape setting |
| Grain | **Silent.** Moving and fixed grain, scale, zoom, rotation and a new start position import. Filtering, finer movement settings and depth jitter are lost | Each grain setting |
| Bleed and curves | **Silent.** Bleed is left off and pressure settings share one curve. Some pressure, tilt and roll effects on size, opacity and colour import | Each bleed and curve |
| Rendering modes | **Silent.** Six modes become four ways of overlapping dabs | Procreate's rendering modes |
| Wet mix | Grade becomes charge depletion; reported. Blur jitter is dropped, **silent** | Procreate's wet mix |
| Lighter and darker jitter | **Silent.** The larger amount is used, once per dab and once per stroke | Each jitter |
| Blend modes | **Silent.** Unrecognised brush modes keep Normal; unrecognised grain modes use Multiply | The missing modes |
| Brush size | **Silent.** Estimated in pixels from the relative size and maximum, with its own scale for round tips | Procreate's size law |
| Wet and burnt edges | Left out; reported when either is above 1% | Both edges |
| Metallic and roughness | Left out; reported | Materials for 3D painting |
| Procreate's built-in tips and textures | Similar Capy images; reported. A named blank grain gets no stand-in | — |

## Losses shared by all three

| Gap | Capy today | What parity needs |
| --- | --- | --- |
| Large tip images | Images over 512 px on the long side are reduced; reported. Non-square tips keep their proportions | Larger tip images |
| Settings the file doesn't set | **Silent.** They take Paintbrush values. A brush with smoothing off can still inherit smoothing, and a texture can inherit brightness and contrast | A neutral base for imports |
| Partial files | Damaged sections, non-brush tools, unreadable entries and images, and sets past 256 brushes or the memory limit are skipped; reported | — |

## Engine gaps for planned brushes

These are possible stand-ins for brushes planned for Capy's own set.

| Look | Gap | Stand-in |
| --- | --- | --- |
| Wet oil brush whose second tip breaks up the load | Wet stamps take only Two colors | A gapped wet head, or a dry Mask |
| Offset shadow line | The second tip can't paint outside the first tip's mark | Not in the set |
| Line that thins with speed and tapers at both ends, dry or wet | Taper needs a single size control driven by pressure; a second one, such as speed, turns it off. Auto taper also turns off with a pressure pen | Speed thinning with pressure ends |
| Blender that keeps the paper's grain on a transparent layer | Texture Keeping restores some colour detail but can raise opacity in transparent areas | A wet stamp with Keep and grain |
| Several lines that wander apart and rejoin | Each copy's offset is chosen again for every dab | Lines that move together |

## Measuring parity

The [brush file research](../history/stamp-brush-research/02-brush-files.md)
sample had 158 Clip Studio files with 177 brushes, 10 Procreate files with 21
brushes and 13 Photoshop files with 128 presets. The files stay outside the
repository because the brushes belong to their authors. Tests in
`crates/layer-host/src/brush_files/tests.rs` build their own sample files and
round-trip Capy exports.
