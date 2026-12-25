# Brush import parity roadmap

[Developer guide](README.md) · [Brushes](../internals/brushes.md) · [Open and import](../ui/open-and-import.md)

Parity means a brush imported from Photoshop (`.abr`), Clip Studio Paint
(`.sut`, `.sutg`) or Procreate (`.brush`, `.brushset`) paints the way it did in
that app. Imports go through `crates/layer-host/src/brush_files/` and land
directly in Brushes, one new set per file, with an Undo toast. The readers
record each known loss once per file (`BrushImportNote`). **Silent** marks
losses no reader note records; a file can have both. Brush formats from other
apps, such as Krita's `.kpp` and `.bundle`, don't import.

## Brushes with two tips

Capy imports both parts of some Photoshop dual brushes. From the other apps, only
the main brush is kept. A brush can still cycle through several images for one tip.

| Source | Today | What import needs |
| --- | --- | --- |
| Photoshop Dual Brush | Multiply and Linear Height import as Mask and Wash, with the second tip's own image, size, spacing, angle, scatter and count. The other modes, and dual mixer brushes, keep the first tip only and are reported. Flip and a soft edge on a round second tip are lost | The other modes, and a check of each combination against a reference stroke |
| Procreate dual brushes | First brush only; reported when the brush contains `Sub01/Brush.archive` | Map the second brush's shape, size, spacing, scatter, rotation and combine mode |
| Clip Studio 2nd brush tip | **Silent.** Only the main brush imports | Read the second tip when `Variant.UseDualBrush` is on and map its settings and blend mode |

Mapping needs real exports from each app, with the second tip on and off, a
known mode and a reference stroke. The [second tip](../internals/brushes.md#second-tip)
also limits what an import can reproduce:

- **Marks outside the first tip.** Dry second tips can only cut into the first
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
| Pen controls without a Capy sensor | The stylus wheel and initial rotation are left off, and so is a stroke or pen direction on anything but the angle. The sheet gives a general warning for the controls the reader checks | A sensor for each control |
| Tilt and projection | **Silent.** No true projection or separate tilt scale | Photoshop's tilt projection and scale |
| Several fade lengths | **Silent.** Each fade keeps its own length, up to 10,000 steps, but one shorter than a fifteenth of the brush's longest fade comes out that long | A fade length per control |
| Scatter and count | **Silent.** Scatter reaches half a tip width per 100%, up to five at 1000%; Both Axes uses equal ranges and a control can vary it by up to two widths. Count stops at 16 | A check of the scatter range against Photoshop itself, and counts up to Capy's limit |
| Wet and Mix jitter in the mixer brush | **Silent.** The larger jitter controls wetness; separate controls and fades are lost | Separate jitters |
| Texture Each Tip | **Silent.** On applies the texture to each dab; off applies it once to the stroke. Some modes share a result and unknown modes use Multiply | Each texture mode with its own maths |
| Texture jitter | **Silent.** With Texture Each Tip on, depth jitter and depth controls import; off drops both. Without the switch they're still read for a texture applied once to the stroke | Match the depth controls when the switch is missing |
| Colour jitter | **Silent.** Colour can vary per dab or per stroke; only per-dab variation keeps the control for mixing in the background colour | Keep colour controls on each stroke |
| Color purity | Left off; reported when colour dynamics are on and purity changes by more than 1% | Purity in colour dynamics |
| Build-up | **Silent.** Becomes flow with timed painting left off, so holding the pen still adds no paint | Map the rate and check the mark at rest |
| Spacing switched off | **Silent.** The spacing value is read even when spacing is off | Photoshop's spacing when it's off |
| Wet edges | A 20% wet edge that darkens the rim and leaves the middle alone, so an opaque brush shows none; reported | Photoshop's thinner middle |
| Tip noise | Left off; reported | Tip noise |
| Bristle and erodible tips | Round tips when there is no sampled image; reported for the two recognised tip types | Bristle shape, length, thickness, stiffness and wear |
| Brush blend modes without a Capy mode | Set to Normal; reported | The missing modes |
| Missing images | A missing tip skips the brush and a missing pattern leaves off the texture; reported. A pattern that fails conversion is dropped silently | — |

## Clip Studio brushes

| Gap | Capy today | What parity needs |
| --- | --- | --- |
| Colour tips and main and sub colour channels | **Silent.** Collapsed to darkness times alpha, or alpha | Coloured tips and both colour channels |
| Tilt range | **Silent.** Tilt can't raise a setting above its full value | Tilt gain above full value |
| Random thickness | **Silent.** On full vertical thickness outside ribbons, a random minimum from 2% to 99% with no other effect varies the tip's height from full down to that minimum. Other random thickness settings don't follow Clip Studio's range | Random thickness on every brush |
| Auto spacing | **Silent.** The three automatic gaps become 25%, 10% or 5% of tip size. A fixed gap keeps its pressure, tilt, speed and random variation outside spray strokes | Clip Studio's spacing law |
| Speed | **Silent.** Faster strokes lower a setting toward its minimum, but Capy decides how fast counts as fast | Clip Studio's speed scale |
| Random angle | **Silent.** Outside spray, 50% random rotation turns the tip up to a quarter turn either way. A spray that turns at random with the stroke and has no fixed tip or particle angle keeps that range, though each particle turns on its own. Other spray rotation still differs | Separate tip and particle angles |
| Ribbon strokes | **Silent.** The tips, at their fixed angle, become one strip that bends with the stroke and repeats, as wide as the brush size. Tips in random order keep the file's order. Random rotation, thickness and a paper texture are lost | Tips in random order, and paper on a ribbon |
| Spray | **Silent.** On sprays sized in pixels with no taper, linked size or automatic gap, whose particle size varies at random, whose width varies at most at random and whose spread fits within 16 particle widths and varies by at most 2, particles keep their own size range and the width sets how far they spread. Otherwise particle size becomes the tip size and brush size controls act on the particles. Spread, count and bias import. In the two particle angle modes Capy recognises, a fixed or random particle angle imports as the tip angle and its range; other particle directions are lost. Particles don't turn toward the centre and don't spray at rest | Independent spray and particle controls, direction and spraying at rest |
| Texture emphasis | **Silent.** Doubles texture depth, up to 100% | Clip Studio's emphasis |
| Watercolor edge | Left off; reported | Its blur, brightness and texture modes |
| Ink amount, density, running colour and colour stretch | **Silent.** Paint amount sets charge, stretch sets Pull, running colour can add blur and some mixing settings select Paint. Separate density, blur radius and brightness correction are lost | Clip Studio's mixing model |
| Stroke correction | **Silent.** With speed adjustment and sharp corners off, stabilization imports its strength, and smoothing is off when post correction is off too. Otherwise the brush can inherit smoothing. Post correction, speed adjustment and sharp corners are lost | The matching correction |
| View-linked size | **Silent.** The size stays fixed in drawing pixels as you zoom | Size linked to the view |
| Short marks | **Silent.** A tap or very short stroke can leave a mark where Clip Studio draws nothing until the pen moves | When the first mark appears |
| Light pressure | **Silent.** With the same pen pressure, strokes can widen sooner or stay thin and faint longer, depending on the pen and brush curves | Match brush response while keeping the painter's pen settings |
| Mixing markers | **Silent.** Strokes can look pale, narrow or striped, with gaps or less visible paper texture | Match paint coverage, edge softness and paper texture |
| Spray particle count | **Silent.** A random particle count can leave fewer separate marks | Clip Studio's particle counts and overlap |
| Blend tips with Darken | **Silent.** Plain stamped tips with this switch stop building up within a stroke. Spray, ribbon, watercolor, mixing, colour-changing and erasing brushes still build up | The switch on every brush |
| Random size | **Silent.** With spray and taper off, size varies from the random minimum up to the chosen size. Other random size settings can make tips larger as well as smaller | Random size up to the chosen size on every brush |
| Start and end | **Silent.** Only size taper imports, and only eligible brushes use it. Taper stays off when both ends are off, or when an end is on but changes nothing | Taper on opacity, flow and other targets |
| Blend modes | **Silent.** Multiply imports when colour mixing is off; other blend modes become Normal | The remaining modes |
| Colour jitter | **Silent.** On one-colour brushes, stroke hue and evenly random tip hue import. Older brushes can vary toward the secondary colour on each tip, and newer ones once per stroke. Saturation, brightness and other combinations are lost | Each colour control |
| Other settings | **Silent.** The anti-aliasing level and the sub tool's own pressure graph are lost | Each setting |
| Missing materials | A material's exact path is read first, then a partial match. Missing images are skipped: without a tip image the brush is round, and without paper the stroke is plain. Failed lookups are reported; missing references can pass silently | — |
| Preview images | The original tip or paper is read first; if it can't be, a preview can stand in. Only some previews are recognised, and the report names tips even when only the paper uses one | — |
| Millimetre sizes | The drawing's resolution when available, otherwise 350 PPI; the fallback is reported | — |

## Procreate brushes

| Gap | Capy today | What parity needs |
| --- | --- | --- |
| StreamLine, stabilisation and motion filtering | **Silent.** The strongest one is used | Each smoothing kept separately |
| Spacing jitter | **Silent.** Jitter only widens the gap, up to its full range. Older brushes, and brushes that also change spacing with speed or pressure, use a narrower range that can also close the gap | Each spacing jitter setting |
| Speed effects | **Silent.** Positive size and opacity speed values make strokes faster than 1500 pixels a second thinner and fainter, and speed spacing widens their gap. Capy measures speed in drawing pixels, so zooming out makes the same hand speed count as faster. Effects stop growing at 2000 pixels a second. Negative values, and speed spacing on brushes with spacing jitter, are lost | Signed speed controls, spacing with jitter and Procreate's speed scale |
| Separate touch and Apple Pencil settings | **Silent.** Both use one size taper, preferring the Pencil's. When both are complete and each has no size effect or no length, taper stays off. Opacity taper is lost | Separate settings by input |
| Shape | **Silent.** Randomized turns the tip a random amount for each stroke. Partial or reversed rotation becomes full forward rotation or none. Roll takes precedence over azimuth; lateral and lengthwise jitter import | Each shape setting |
| Grain movement | **Silent.** Moving and texturized grain keep their scale and orientation; only moving grain turns with or against the stroke and reads zoom and a new start position. Movement strength and filtering are lost | Movement and filtering |
| Grain depth | **Silent.** Depth jitter imports only on moving grain at full depth with no minimum, tilt or depth pressure curve. Depth minimum and pressure response are lost | Depth controls and minimum |
| Bleed and pen effects | **Silent.** Bleed is left off. Some pressure, tilt and roll effects import. Tilt acts only past each control's tilt angle, up to the 57° lean Capy measures; tilt size grows the brush from its upright size, so Brush size shows the leaning size. Size and opacity keep their own shaped pressure curves, and so does flow when Overall is a straight line; other pressure responses use Overall or a straight line, and two curves are never combined | Bleed and each effect |
| Rendering modes | **Silent.** Six modes become four ways of overlapping dabs | Procreate's rendering modes |
| Wet mix | Dilution, Charge and Attack become how much paint each 0.4 diameters lays, using the charge left after a short stroke, so a brush never runs dry; a brush with full dilution, no charge and no attack becomes water. Grade and blur jitter are dropped; either gives the same wet mix report. Other losses can be silent | Procreate's wet mix |
| Lighter and darker jitter | **Silent.** With no darker jitter, lighter jitter only lightens: per stroke, and per dab with one copy and no lightness jitter pressure curve. Otherwise the larger amount lightens and darkens | Each jitter |
| Blend modes | **Silent.** Unrecognised brush modes keep Normal; unrecognised grain modes use Multiply | The missing modes |
| Brush size | **Silent.** Estimated in pixels from where the size sits between its minimum and maximum, with its own scale for round tips. The minimum and maximum also set how far pressure thins the brush; the size control goes past both | Procreate's size law |
| Wet and burnt edges | Left out; any amount of either is reported once per file | Both edges |
| Metallic and roughness | Left out; reported for material images, bundled paths or metallic above 1%. Roughness alone isn't reported | Materials for 3D painting |
| Procreate's built-in tips and textures | Similar Capy images; reported. A named blank grain gets no stand-in | — |
| Brush previews | **Silent.** Preview size, pressure and tilt import, and the brush list draws Procreate's sample stroke with them. The extra size Procreate gives fast brushes in its preview and the wet mix preview switch are left out | Both |

## Losses shared by all three

| Gap | Capy today | What parity needs |
| --- | --- | --- |
| Large tip images | Images over 512 px on the long side are reduced; reported. Non-square tips keep their proportions | Larger tip images |
| Large textures | **Silent.** Textures over 4096 px on the long side lose detail; their scale keeps the repeat as closely as rounding and the 0.05–16 scale range allow | Larger textures |
| Settings the file doesn't set | **Silent.** Missing opacity can take Paintbrush's in Photoshop and Clip Studio; Procreate places paint opacity between a valid minimum and maximum, or caps it by a valid maximum, falling back to the maximum or 100%. Missing smoothing can take Paintbrush's in all three | A neutral base for imports |
| Partial files | Clip Studio stops at 256 brushes. Procreate checks up to 256 brush folders and can keep earlier brushes when memory runs out; both report it. Photoshop has no 256-brush limit. Some damaged entries and non-brush tools are skipped and reported, and a whole file can fail | — |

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
