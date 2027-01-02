# Brush import parity roadmap

[Developer guide](README.md) · [Brushes](../internals/brushes.md) · [Open and import](../ui/open-and-import.md)

Parity means a brush imported from Photoshop (`.abr`), Clip Studio Paint
(`.sut`, `.sutg`) or Procreate (`.brush`, `.brushset`) paints the way it did in
that app. Imports go through `crates/layer-host/src/brush_files/` and land
directly in Brushes, in new sets, with an Undo toast. The readers
record each known loss once per file (`BrushImportNote`). **Silent** marks
losses no reader note records; a file can have both. Brush formats from other
apps, such as Krita's `.kpp` and `.bundle`, don't import.

## Dual brushes

Each importer returns a [recipe](../reference/brush-recipe.md) for every brush
(`ReadBrushes`), with the second brush of a dual brush as its second part and the
file's own values in `source`. The canvas paints both brushes, joined as the file
says.

| Source | Today | What import needs |
| --- | --- | --- |
| Photoshop Dual Brush | Both brushes, joined in one of the eight modes. The second has its own image or round tip, size, spacing, angle, scatter and count, and its stamps build up. **Silent:** Flip mirrors half of the stamps, which is a guess. An unknown mode or a missing second tip keeps the main brush; reported | A check of Flip against Photoshop |
| Procreate dual brushes | Both brushes, joined in one of the thirteen modes, each with its own images, pressure curves and dynamics. The older Normal becomes Normal. The second brush's color, mixing, smoothing, blend mode and burnt edges are left off. An unknown mode or a damaged second brush keeps the main brush. All reported | A check of each mode against a reference stroke |
| Clip Studio 2nd brush tip | Main brush only; reported. The second tip's values stay in `source` | Files with the second tip on, to map its settings and blend mode |

Exporting to `.abr` drops the second tip.

## Photoshop brushes

Size and angle jitter import with Photoshop's range: size only shrinks, down to
the minimum in the file, and the tip turns up to half a turn either way.

| Gap | Capy today | What parity needs |
| --- | --- | --- |
| Pen controls without a Capy sensor | The stylus wheel and initial rotation are left off, and so is a stroke or pen direction on anything but the angle. The sheet gives a general warning for the controls the reader checks | A sensor for each control |
| Tilt and projection | **Silent.** No true projection or separate tilt scale | Photoshop's tilt projection and scale |
| Several fade lengths | **Silent.** Each fade keeps its own length, up to 10,000 steps, but one shorter than a fifteenth of the brush's longest fade comes out that long | A fade length per control |
| Scatter and count | **Silent.** Scatter reaches half a tip width per 100%, up to five at 1000%; Both Axes uses equal ranges and a control can vary it by up to two widths. Count stops at 16 | A check of the scatter range against Photoshop itself, and counts up to Capy's limit |
| Wet and Mix jitter in the mixer brush | **Silent.** The larger jitter controls wetness; separate controls and fades are lost | Separate jitters |
| Texture Each Tip | **Silent.** On applies the texture to each dab; off applies it once to the stroke. Height, Linear Height and Subtract paint like Photoshop, with small differences where the tip is thin. Of the other modes, some share a result and unknown modes use Multiply | Color Burn, Color Dodge, Overlay, Darken and Hard Mix with their own maths |
| Texture jitter | **Silent.** With Texture Each Tip on, depth jitter and depth controls import; off drops both. Height and Linear Height stay at the middle of the depth's range, so light pressure can paint too much. Without the switch they're still read for a texture applied once to the stroke | Depth that follows the pen in Height and Linear Height. Match the depth controls when the switch is missing |
| Colour jitter | **Silent.** Colour can vary per dab or per stroke; only per-dab variation keeps the control for mixing in the background colour | Keep colour controls on each stroke |
| Color purity | Left off; reported when colour dynamics are on and purity changes by more than 1% | Purity in colour dynamics |
| Build-up | **Silent.** Left off, so holding the pen still adds no paint; a moving stroke paints the same with and without it | Map the rate and check the mark at rest |
| Spacing switched off | **Silent.** The spacing value is read even when spacing is off | Photoshop's spacing when it's off |
| Wet edges | A 20% wet edge at 60% of the brush's opacity, so the middle is thinner than the rim; reported | Photoshop's wider rim on image tips |
| Tip noise | Left off; reported | Tip noise |
| Bristle and erodible tips | Round tips when there is no sampled image; reported for the two recognised tip types | Bristle shape, length, thickness, stiffness and wear |
| Brush blend modes without a Capy mode | Set to Normal; reported | The missing modes |
| Missing images | A missing tip skips the brush and a missing pattern leaves off the texture; reported. A pattern that fails conversion is dropped silently | — |

## Clip Studio brushes

| Gap | Capy today | What parity needs |
| --- | --- | --- |
| Colour tips and main and sub colour channels | Color-layer tips and ribbons keep their own colours and Gray-layer ones mix main and second inks on dry brushes (capped at 512 px for tips and 4,096 px / 4,194,304 texels for strips); brushes with colour mixing on store them with main ink. Mixed RGB and recolorable ribbons, and oversized coloured strips, fall back to one ink and are reported | Mixed RGB and recolorable ribbons, and coloured paint pickup when mixing |
| Tilt range | **Silent.** Tilt follows the curve over 0° to 90° with its stored maximum on size, spacing and count; thickness, flow, opacity, paint charge and texture density stop at 100% of their own range | Flow above its slider, and a check of tilt rotation |
| Thickness and roundness that vary | **Silent.** Photoshop roundness and Clip Studio thickness flatten the tip inside its size, down to 2%, with every pen input they follow. Several inputs together multiply, and can't go below 2% in total | How several inputs combine in each app |
| Auto spacing | The three automatic gaps are 12%, 8% and 4% of the tip's thin side, up to three times wider for soft round tips, as in Clip Studio. A fixed gap keeps its pressure, tilt, speed and random variation outside spray strokes | — |
| Density adjusted by gap | Every stamp's flow is multiplied by three gaps over the thin side of the tip or spray particle, at most 1, as in Clip Studio. Ribbons keep their flow, and so do tips blended by Darken that don't mix colors | A gap that varies during the stroke |
| Speed | **Silent.** Faster strokes lower a setting toward its minimum, but Capy decides how fast counts as fast | Clip Studio's speed scale |
| Random angle | **Silent.** Outside spray, 50% random rotation turns the tip up to a quarter turn either way. A spray that turns at random with the stroke and has no fixed tip or particle angle keeps that range, though each particle turns on its own. Other spray rotation still differs | Separate tip and particle angles |
| Ribbon strokes | **Silent.** The tips, at their fixed angle, become one strip that bends with the stroke and repeats, as wide as the brush size. Tips in random order keep the file's order. Random rotation, thickness and a paper texture are lost | Tips in random order, and paper on a ribbon |
| Spray | **Silent.** On sprays sized in pixels with no taper or linked size, fixed or random-only particle size, fixed or automatic gap, width driven by any combination of pressure, tilt and random (within 2 widths when random alone) and spread within 16 particle widths, particles keep their own size range while the brush width and its dynamics drive how far they spread. Otherwise particle size becomes the tip size and brush size controls act on the particles. Spread, count and bias import. In the two particle angle modes Capy recognises, a fixed or random particle angle imports as the tip angle and its range; other particle directions are lost. Continuous spraying stamps at 100 per second after 100 ms at rest unless taper is on; particles don't turn toward the centre | Independent spray and particle controls and particle direction |
| Texture modes and levels | **Silent.** Brightness, contrast, inversion, modes 0–9 and whole-stroke texture on mixing brushes map onto Capy's grain modes and levels, dropping textures that leave no visible mark while keeping original pictures in `source`. Mode 0 on each stamp raises Flow as far as the texture strengthens paint, up to 1.5 times, 1.25 with Emphasize density and 1.75 when inverted too; a stamp at full density after the gap has no room for it. Per-stamp Height (mode 9) and per-stamp Subtract (mode 2), mode 4 and mode 8 without Emphasize density map through Contact when pressure drives density (mode 9) or Flow (modes 2, 4 and 8) from below half the texture strength up to three times it, on dry and mixing brushes, moving that control's pen rules to `grain_fill_gaps`; modes 2, 4 and 8 stay off Contact when density also varies. Whole-stroke mode 8 on mixing brushes does the same. Other Height brushes up to 50% density and modes 1–8 match neutral dry strokes; Normal, higher-density Height and steep level curves approximate Clip Studio within Capy's grain range, and Flow still runs after the texture on the remaining per-stamp modes | Steeper grain levels, Normal soft-tip brightening, Height above 50% density, varying density alongside Flow on modes 2, 4 and 8, and Flow before texture on the remaining per-stamp modes |
| Texture emphasis | **Silent.** Modes 0–4 map Emphasize density onto Multiply with stretched levels, inverted after the stretch as in Clip Studio (capped by Capy's grain slope and shift limits, without mode 4's low-tip cutoff); mixing whole-stroke mode 4 drops the texture | Clip Studio's emphasis ramp and mode 4 cutoff |
| Watercolor edge | Left off; reported | Its blur, brightness and texture modes |
| Ink amount, density, running colour and colour stretch | **Silent.** Normal Blend brushes in Classic colour mixing use `mix_as_one`, mapping amount to `charge = q²`, density to `dilution = 1 − D` and stretch to `pull = 20s ÷ (1 + 20s)`, with authored spacing floored at 1 px. Amount and density keep their pen pressure. Brushes with a dual tip, a texture on every stamp, several particles at once, or mixing that follows tilt, speed or chance keep the older mapping, where separate density, blur radius and brightness correction are lost | Texture on every stamp, several particles that pick up one color together, random mixing, running, smear and pigment |
| Stroke correction | **Silent.** Stabilization and post correction join into one smoothing strength that works while you draw. When the file gives neither, a brush that draws without a tail gets 0 and any other inherits smoothing. Speed and zoom adjustment and sharp corners are lost. The correction taper, which lets a line run on after the pen lifts, is not read | The matching correction |
| Short marks | **Silent.** A tap or very short stroke can leave a mark where Clip Studio draws nothing until the pen moves | When the first mark appears |
| Light pressure | **Silent.** With the same pen pressure, strokes can widen sooner or stay thin and faint longer, depending on the pen and brush curves | Match brush response while keeping the painter's pen settings |
| Mixing markers | **Silent.** Strokes can look pale, narrow or striped, with gaps or less visible paper texture | Match paint coverage, edge softness and paper texture |
| Spray particle count | **Silent.** A random particle count can leave fewer separate marks | Clip Studio's particle counts and overlap |
| Blend tips with Darken | **Silent.** Plain stamped tips with this switch stop building up within a stroke. Spray, ribbon, watercolor, mixing, colour-changing and erasing brushes still build up | The switch on every brush |
| Random size | **Silent.** Size varies from the random minimum up to the chosen size on plain, tapered and spray brushes; split-size sprays keep each particle within its own minimum and full size. Particle-size randomness outside split-size sprays is left out | Per-particle random size on every spray |
| Start and end | **Silent.** Only size taper imports, and only eligible brushes use it. Taper stays off when both ends are off, or when an end is on but changes nothing | Taper on opacity, flow and other targets |
| Blend modes | **Silent.** Multiply imports when colour mixing is off; other blend modes become Normal | The remaining modes |
| Colour jitter | **Silent.** On one-colour brushes, stroke hue, saturation and brightness and evenly random tip hue, saturation and brightness import. Older brushes can vary toward the secondary colour on each tip, and newer ones once per stroke, mixed by RGB numbers as Clip Studio does. Other combinations are lost | Each colour control |
| Anti-aliasing | Weak, Medium and Strong import. None imports on round tips; picture tips use Weak instead, reported | Whole-pixel picture tips, and Clip Studio's way of shrinking pictures |
| Other settings | **Silent.** The sub tool's own pressure graph is lost | Each setting |
| Missing materials | A material's exact path is read first, then a partial match. Missing images are skipped: without a tip image the brush is round, and without paper the stroke is plain. Failed lookups are reported; missing references can pass silently | — |
| Preview images | The original tip or paper is read first; if it can't be, a preview can stand in. Only some previews are recognised, and the report names tips even when only the paper uses one | — |
| Millimetre sizes | The drawing's resolution when available, otherwise 350 PPI; the fallback is reported | — |

## Procreate brushes

These import with their own pressure curves and tilt angles, and paint without a
known loss: StreamLine, stabilisation, motion filtering and pressure smoothing;
spacing with its jitter; tapers, one for the finger and one for the pen; the
shape's rotation, scatter, count, flips, roundness, roll and azimuth; colour
jitter for each stamp and each stroke, with lighter and darker apart; the six
rendering modes; bleed, falloff and alpha threshold.

| Gap | Capy today | What parity needs |
| --- | --- | --- |
| Speed effects | **Silent.** Size and opacity follow speed in both directions, from 1500 to 7500 points a second on the screen, and speed spacing widens the gap. A negative speed spacing is lost | Negative speed spacing, and a check of the speed scale |
| Tilt | **Silent.** Each effect starts past its own tilt angle and is full at a lean of 64° | A check of the tilt scale |
| Size and opacity of the smudge and erase sliders | **Silent.** The brush takes the paint slider's size and opacity for every tool. The others stay in `source` | Values for each tool |
| Grain movement | **Silent.** Movement, scale, zoom, rotation, a new start position and grain that stays with the screen import. Filtering is only off or on | Procreate's two kinds of filtering |
| Grain depth | **Silent.** On moving grain, depth imports with its minimum, jitter, pressure curve and tilt. Texturized grain has one depth for the whole stroke, so those four don't count | Depth that changes along a texturized stroke |
| Wet mix | Dilution, Pull, blur and wetness jitter import, with Dilution up to 80%, and less the higher Attack is. When Charge and Attack are both 0 and Dilution is full, the brush only moves paint; other brushes start full and never run dry, reported when Charge is below 100%. Grade and blur jitter are left out; reported. Other losses are silent | Procreate's wet mix |
| Blend modes | **Silent.** Brush and grain modes that aren't recognised become Normal. The grain modes Hue, Saturation, Color and Luminosity leave the stroke as it is. With a blend mode other than Normal or Behind, a mixing brush mixes only its own paint and doesn't pull colors already on the layer | The missing modes |
| Brush size | **Silent.** Estimated in pixels from where the paint slider sits between the smallest and largest size, with its own scale for round tips | A check of the size scale |
| Wet and burnt edges | Both import, with the burnt edge's blend mode. They are approximate on brushes that mix paint; reported. A brush that only moves paint has none | Both edges on brushes that mix paint |
| Metallic and roughness | Left out; reported for material images, bundled paths or metallic above 1%. A roughness amount alone isn't reported | Materials for 3D painting |
| Procreate's built-in tips and textures | Similar Capy images; reported. `procreate_pictures.tsv` picks them by file name, and other names go by their words. A named blank grain gets a plain white grain if its brightness and contrast weaken the paint, and none otherwise | — |
| Brush previews | **Silent.** The preview's size, pressure, tilt, single stamp and wet mix switch import, and Brushes draws Procreate's sample stroke with them. The extra size Procreate gives fast brushes in its preview is left out | That extra size |

## Losses shared by all three

| Gap | Capy today | What parity needs |
| --- | --- | --- |
| Large tip images | Images over 1024 px on the long side are reduced, or over 512 px on a brush with more than four tips; reported. Non-square tips keep their proportions, except in Procreate files, where they are stretched to a square | Larger tip images |
| Large textures | **Silent.** Textures over 4096 px on the long side lose detail; their scale keeps the repeat as closely as rounding and the 0.05–16 scale range allow. Procreate grains keep up to 2048 px if they move with the brush or have a scale above 1.4, and 1024 px otherwise. If a file's different grains are over 64 MiB together, all are saved at 1024 px; reported | Larger textures |
| Settings the file doesn't set | **Silent.** Procreate places paint opacity between a valid minimum and maximum, or caps it by a valid maximum, falling back to the maximum or 100%. Missing smoothing can take Paintbrush's in all three | A neutral base for imports |
| Partial files | One import takes up to 20,000 brushes. When memory runs out, Procreate and Clip Studio files keep the brushes that fit; reported. Some damaged entries and non-brush tools are skipped and reported, and a whole file can fail | — |

## Engine gaps for planned brushes

These are possible stand-ins for brushes planned for Capy's own set.

| Look | Gap | Stand-in |
| --- | --- | --- |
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
