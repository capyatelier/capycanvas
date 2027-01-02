# Color picking

[Workspace and UI](README.md) · [Color palettes](color-palettes.md) ·
[Color-management journeys](color-management.md)

## Research

| Application | Useful behavior and options |
| --- | --- |
| [Photoshop](https://helpx.adobe.com/photoshop/desktop/adjust-color/choose-colors/set-foreground-and-background-colors.html) | Point or square averages from 3 to 101 pixels; current layer, all layers, current-and-below, and variants excluding adjustments. Foreground/background destinations and drag sampling. Its documented [sampling ring](https://helpx.adobe.com/archive/en/photoshop/cc/2015/photoshop_reference.pdf) compares new and current colors. |
| [GIMP](https://docs.gimp.org/3.0/en/gimp-tool-color-picker.html) | Selected/merged sampling, an adjustable average radius, foreground/background/palette destinations and an information window. Ctrl temporarily samples while painting. |
| [Procreate](https://help.procreate.com/procreate/handbook/5.3/colors/colors-interface) | Touch and hold, drag, then lift to accept. The loupe shows the candidate above the current color. Sidebar Modify can invoke the floating picker; gesture preferences configure access. |
| [Krita](https://docs.krita.org/en/reference_manual/tools/color_sampler.html) | Temporary Ctrl access, visible/active-layer sampling, average radius, foreground/palette destinations and channel information. Blend percentage mixes the sample with the current paint. |
| [Clip Studio Paint](https://help.clip-studio.com/en-us/manual_en/810_subtools/E.htm) | Current layer, top painted layer, or image sampling; layer exclusions and an adjustable average area. Optional magnifying circle follows hover, with sampled color above and current paint below. |

## Color panel

Without a remembered paint color, every platform starts with sRGB `#2E2E2E`
(30% lightness in the circle's readout).

The Color panel offers an Okhsv circle, an HSV square and an HLS triangle;
switching shapes keeps the sRGB paint. Only the circle's hue ring is rotated,
24° counterclockwise, so its blue sits where HSV's does. The readout shows the
shape's units or RGB, and tapping its label toggles them. Picker coordinates
are kept per paint, so neutral colors keep their hue. Hit testing, conversions,
component values and the selected swatch live in Rust
([`color.rs`](../../crates/layer-ui/src/color.rs)).

Tile- and header-opened color drawers scale with their presented opener tile
(`DrawerScale`: `k = presented tile height / 36`), targeting a `240 × k` wheel
(240 at Small, 320 in Sketch's 48 px header, 360 at Medium, 400 in a 60 px
header and 480 at Large) and scaling palette swatches, browser rows, padding,
gaps and corners while keeping text sizes unchanged; collapsed-column drawers
keep the 320-point base target (`ContentDrawer::COLOR_WHEEL`), docked panels,
Color bubbles and floating phone sheets keep base metrics, and phone Color
sheets span the sheet width (stacking in portrait and placing wheel and
Palettes side by side in landscape when wide enough). When the window is
too short, the wheel shrinks first, down to 128; then Palettes shrink to two
rows and scroll; then the wheel shrinks to the smallest size it can draw, and
Palettes take what is left.

While a pen, mouse or finger holds the wheel's field, the field marker grows
into one circle with the paint being chosen on top and the paint at the press
below. Under a pen or mouse it stays centered on the pick. Under a finger its
bottom edge stays one marker radius below the pick, so it grows upward and
shrinks back down without moving that edge. It springs open past full size and
closes under the marker's size; a contact that ends early turns it back from its
current size. Lift or cancel shrinks it back as one color. Holding the hue ring
or intensity arc leaves the field marker as it is and grows the held thumb by
40% with the same spring. The Color panel and the tool bubble's Color ring show it; Edit
Color already shows Current and New. `ColorHold` records what is held,
`ColorWheelGeometry::compare_circle` places the circle, and the kit owns the
spring and draws it.

Foreground and background swatches use the shared slot context menu for Edit
Color, Palettes and Swap. A secondary press, touch/pen hold or keyboard menu
activation targets that slot. The enclosing panel's customization menu keeps
its separate target.

### Color undo

Primary and secondary each keep their own undo history of up to 50 steps, which
lasts until the drawing closes and is not saved. Undo and redo act on the paint
in front, also while transparency is selected. A swap carries each history with
its color. Every change counts once: a wheel or intensity contact from press to
release, a swatch, palette or recent color, Edit Color's Use Color, a sample or
a shortcut. A cancelled contact restores the paints it started with and adds
nothing. Mask editing keeps a separate history that starts again with each mask
edit.

Two- and three-finger taps on the wheel, out to the hue ring's outer edge, or on
the intensity arc follow the canvas tap bindings: by default two fingers undo
and three redo. Hosts forward these touches through `UiInput::ColorTouch`;
shared Rust recognizes the tap with the canvas tap rules, and its second finger
cancels a pick the first finger started. Hosts bracket each press with
`UiAction::ColorContact`. Losing a wheel's pointer capture cancels its pick;
only a release commits it. Native child controls retain their own completion rules.
A secondary press or the keyboard menu key in the same
area opens **Undo color change** and **Redo color change**
(`ContextTarget::ColorWheel`); outside it, the panel keeps its customization
menu. Shared code lives in [`color/history.rs`](../../crates/layer-ui/src/color/history.rs)
and [`color_history_session.rs`](../../crates/layer-ui/src/color_history_session.rs).
Every client presents it.

The ctk app draws the wheel field, hue ring and HDR intensity ramp with custom
GPU pipelines (`layer-ui-kit/src/color_shaders.rs`), so resizing a panel and
previewing a hue rasterize nothing on the UI thread; markers, readout text and
buttons follow the current layout on every frame. Shared adaptive hue stops
retain display precision without evaluating the hue conversion at every pixel.

Every client places the selected paint circle above the other
circle, including its border and pointer target. Hover leaves that order
unchanged. Transparent paint keeps the remembered paint circle in front;
temporary black or white uses the primary circle. Rust publishes the front
swatch with the color panel view.
The visible circular rim belongs to the button's hit area, and the selection or
hover border covers the paint fill.

Live paint icons in the toolbar, window bar and Color panel tab use
the same front swatch as the panel. Each circle has an opaque transparency checker
beneath its paint, so the rear circle cannot show through it. Selecting a paint
updates retained icons even when neither paint color changes. HDR rendition
changes update their displayed colors too. Other panel icons remain static
symbols; Palettes shows a grid of gray swatches.

Compact color fields show and edit the remembered paint while transparency is
selected, including independent temporary black or white. Mask editing uses the
mask's own paints and depth, so HDR artwork rendition does not tone-map mask
controls or add HDR intensity to their editor. Shared `PaintPairView` supplies the
active definition, front swatch, display previews and linear-light checker
composites; hosts present these values and submit the shared color-definition
action. Picker hover previews stay in the Color panel until accepted.

The HDR intensity arc uses the shared round-cap geometry at both ends.

## Edit Color

Edit Color is one page under a centered title, in two columns: the panel's
circle, hue ring and, in HDR drawings, intensity arc on the left with an OKLCH /
HSB / HLS shape choice below; on the right, one row with Current and New, the
eyedropper and a large hex, then three rows of numbers. Current and New match
the eyedropper's height, and the eyedropper and hex center on them, not on
their captions. In narrow windows the page stacks: Current, New and hex, then
the wheel, then the rows; a short window scrolls the page.
When a number row no longer fits, its format and color space sit above the
values. Values and copy buttons wrap within the page. Resizing keeps an active
number edit open.

Shared [`ColorEditor`](../../crates/layer-ui/src/color/editor.rs) owns the
draft. It wraps a copy of the panel's `ColorState`, so the wheel, hue memory and
HDR base-and-intensity model are the panel's. Only **Use Color** publishes, and
an untouched draft keeps the exact stored definition. The ctk app calls it directly.

- Each row's name is a format menu: RGB, RGB 0–1 or Linear RGB; HSB or HSL;
  OKLCH or OKLab. Rows show the base color and name the drawing's RGB space; HDR
  drawings add an Intensity (EV) row. Row formats and the swatch search are
  remembered in `ColorState` and saved when the dialog closes
  (`ColorAction::EditorMemory`), for paint and mask colors alike.
- Tapping a number opens it for typing; Enter or leaving the field commits and
  Escape cancels. A refused value stays open with its message and blocks Use
  Color. Any field, and paste anywhere on the dialog, also accepts a whole
  color: hex, CSS names, `rgb()`, `hsl()`, `hsb()`, `oklch()`, `oklab()` and
  `color()` in the four RGB spaces. Colors have no alpha. Typed and pasted
  values share one range: RGB, OKLab and OKLCH values outside the usual scale
  are kept, a value the drawing cannot store is refused, and only hue,
  saturation, value and lightness, and negative OKLCH lightness or chroma,
  are brought into their model's range.
- Dragging a number up or down adjusts it from its value at the start of the
  drag (Shift for larger steps, Alt or Ctrl for finer); arrow keys step it.
  A drag stays within the usual scale but never pulls a value already outside
  it back in. Native cancellation restores the starting draft and retires the
  scrub before another contact can begin.
- Each row and the hex have a copy button. Copies use standard notations:
  `rgb()` and `hsl()` in sRGB drawings, `color()` with the drawing's space
  otherwise, and `oklch()`.
- Current shows the starting color; tapping it reverts. Hex outside sRGB is
  marked ≈ nearest sRGB; in HDR drawings it describes the base color.
- The bottom row shows recent colors and, in its last cell, a chevron that
  slides a sheet up over the page, and back down when closed, with every recent
  color and palette, searchable by palette name, color name or hex
  (`SwatchSheetView`), with + to add the new color to a palette. The sheet's list
  scrolls down to the divider above the buttons. While the sheet is open, the
  bottom row starts with Current and New at the buttons' height, in the
  proportions of the pair above the rows, then the hex.
- The eyedropper hides the dialog and starts the session's editor-mode picker
  (`ColorPickerAction::Editor`). The paint and color history do not change; a
  pick publishes `color_picker.picked` and the dialog returns with it. A strip
  in a corner of the canvas work area, between the panels, shows the hex and
  the current shape's values. It starts top-right and stays in its corner until
  `color_picker.sample_point`, `color_picker.loupe_point` or a hovering mouse or
  pen covers it; it then moves to the first free corner of top-right, top-left,
  bottom-right and bottom-left, so the bottom corners serve work areas too
  narrow for two strips side by side (`ColorStripPlacement`). A corner is free
  only when it covers none of these points, so the strip cannot oscillate.
  Escape, or tapping the strip, returns without a change.

On the OKLCH circle, dragging from the field out past the hue ring snaps to
white, full color or black within 18° of their directions. The panel and the
dialog share this geometry.

Edit Color reuses the toolkit's controls: the shape choice is the workspace
switcher's well of pills, recent and sheet swatches are palette tiles, and value
cells are number controls. Titles are bold, the hex medium and other text
regular. Format names and value cells reserve their widest text, so changing a
format or showing an error never resizes the page.

The ctk app draws the editor as a dialog page and closes it while picking so the
canvas receives input, then presents it again afterwards. An editor opened from
another dialog hides the eyedropper. Current and New snap their shared edge to
device pixels at fractional display scales. Apple keeps one editor session per
window and presents it as a sheet sized to its content; picking dismisses the
sheet, shows the strip over the canvas and presents the same draft again.
Properties, gradient stops and solid fill thumbnails open the same editor.

## Picker

One tool family has two presentations: **Color Picker** (default glass loupe)
and **Eyedropper** (small pipette cursor). Sample area and source are settings,
not additional tools. The useful common minimum is **Source** (Visible color /
Selected layer) and **Sample size** (1, 5, 15, 51 or 101 document pixels).
Multi-pixel samples use circular footprints. Layer sampling reads raw paint,
before opacity, masks and effects, and is available only for a paintable layer.
Transparent samples do not replace the current color.
While editing Quick Mask or a selection layer, the picker previews and updates
the mask's painting colors, preserving the artwork colors. Returning to artwork
cancels any pending sample.

The Sketch toolbar has a picker with a plain squircle icon between size and
opacity, followed by Undo and Redo below opacity. Its tile uses the standard
toolbar styling and joins the open drawer with square corners. Press it
or **I** to enter temporary picking; mouse/pen hover previews, mouse press
accepts, and pen contact previews until release accepts. Holding a pen button
bound to Sample Color shows the same picker and picks at the pen's canvas
position on release (or on tap while held, at most once per press); keyboard
holds never pick on release. The previous tool
returns. Press the button/I again, Escape, or tap with a finger to cancel.
Pressing another tool cancels picking and activates the requested tool. Sketch uses
a standalone Color Picker control that always starts the glass loupe; its
double-press drawer contains only Source and Sample size. Paint and Photo use
the Eyedropper category and pipette icon, with both Color Picker and Eyedropper
on the left of its settings drawer. Neither picker drawer dismisses on an
outside UI contact. Dropdown popups remain interactive, and no instructional
hint text occupies the settings panel.
Dropdown popups count as focus within the same window;
opening a dropdown must not trigger canvas blur. Leaving the application still
cancels temporary picking.

Touch and hold on the canvas starts the same picker with the loupe lifted above
the finger, so the finger does not hide it. The finger has to rest for three
quarters of the long-press time (300 ms by default) within twice touch slop of
where it landed; a shift past one slop starts the wait again. Opening the picker
undoes what the finger painted or moved. The sampled point and the magnified
view stay centered on the finger's contact, including when the loupe is clamped
at a viewport edge; the crosshair at the loupe's center marks that contact. Pen
and mouse sample at the pointer. Lifting accepts. A resting finger starts no
picker while a transform, placed image, crop, path or lasso is unfinished.
A second finger that lands before the held finger moves past touch slop closes
the picker without picking a color, and both fingers navigate the canvas. After
that move, a second finger toggles visible/selected-layer sampling when a
paintable layer is selected. A fine stacked-layer mark above and to the right of the crosshair indicates raw layer
sampling, whether changed by touch or the Source dropdown. Changing source keeps
the settings drawer open. Hold timing, movement slop and sequence
ownership belong to each client; sampling, preview, acceptance and cancellation belong
to shared Rust.
The lift is 10 mm from a reliable logical monitor height and its physical height,
plus 23 logical pixels, clamped to 59–87 logical pixels, or 67 when those facts
are unavailable. Edit Color's picker uses the same lift. Shells convert the
result using the actual canvas scale.

Entering the picker retires existing navigation contacts, including a resting
palm. Their later movement cannot resume navigation, and their pending hold
callbacks cannot take over the picker. Shared Rust accepts a native hold only
for the sole live, unclaimed navigation contact. Touch release/cancellation
always retires navigation state, including during tool or workspace transitions.
Consumed contacts are identified by pointer kind and ID together; a touch must
not capture a mouse or pen that has the same numeric ID.
Focus loss and surface teardown also cancel captured native contacts.

The loupe is `LOUPE_RADIUS`, 69 logical pixels, from its center to its edge. It
has a 2× interior, a tiny central cross, and a 21-logical-pixel split ring with the
candidate on top and the original selected color below. Fine edge reflections
give it a glass appearance, with no thick outer stroke or shadow.
It opens and closes with the color wheel's compare spring (`COMPARE_SPRING`). Under
a finger it grows up from its lower edge, which stays where it is; for a mouse or
pen it grows from its center. It is placed at its full size, so clamping at a
viewport edge does not depend on the spring. It closes in its last color, on lift,
on cancellation and when a second finger takes over, and is gone the first time it
reaches zero. Input never waits for it: painting and navigation work while it
closes, and a new hold carries on from its current size and speed. With reduced
motion it appears and disappears at once. The pipette cursor never animates.
`ColorLoupe` gives the shape at any size; the canvas owner runs the spring. The interior
circle uses analytic antialiasing, and the tiny crosshair has a thin white
keyline. Hover updates the color wheel as a reversible preview and does not
change brush state or color history. Cancellation, pointer exit and committed
colors invalidate pending preview results and refresh synchronously.
Apple stages motion-published previews into their own snapshot field, so only the
color panel re-evaluates, and rasterizes preview wheel fields on a serial worker with
the same one-running, one-pending policy. The Mac and iPad apps send `cursor_leave`
when hover ends (a pointer cancel would end picking). The loupe stays
on the canvas GPU path; preview work never mutates brush colors or history.
Sampling uses artwork coordinates independent of canvas zoom, rotation, flips,
selection boundaries and display/proof transforms. The zoomed interior is a
view of the visible artwork, including when sampling raw layer paint.

“Show footer” controls both canvas information and the HDR/color-space status
badge. Hiding it also keeps the badge hidden through subsequent color updates.

Area sampling averages alpha-weighted [Oklab](https://bottosson.github.io/posts/oklab/) coordinates,
the Cartesian counterpart of OKLCH. This avoids averaging hue angles across the wrap at 360°,
uses a perceptually uniform space, and gives transparent pixels no weight.
Samples are unassociated, converted from document primaries to linear sRGB,
transformed to Oklab, averaged, then converted back to document-linear RGB.
Point sampling bypasses this conversion and stays exact, including HDR values.
Unrelated colors can still lose saturation: a true average cannot promise to
preserve the saturation of arbitrary contrasting colors.

## White Balance

Properties offer an eyedropper button, **Pick neutral point**, for White Balance. The canvas bar
keeps Sample size and Cancel available; calibration starts at 5 pixels. A mouse
or pen release samples the input before that adjustment, including its actual
group and clipping scope. Touch samples under the finger, as in the picker. Its
glass shows the sampled input color, with a checker while the asynchronous
sample is pending.
This color swatch stays independent of the corrected canvas and paint color wheel.

Calibration averages alpha-weighted linear document RGB, using circular widths
1, 5, 15, 51 or 101. Empty, nonpositive or unrepresentable samples leave the picker
armed with a reason. A successful correction changes Temperature and Tint
together as one undo step, preserving the paint color and returning to the prior
tool. Exact Temperature/Tint values can extend beyond the sliders' usual
−100…100 range, up to ±1000 and ±800 respectively.

Released contacts wait for their own frozen sample. Source edits, another
property or tool, document replacement, Escape and focus loss retire pending
results. Advancing animation alone does not discard a released correction.
Save waits for pending sampling to finish or be cancelled. Native hold timing
stays in the host; source selection, validation and the correction live in Rust.

## Levels and Curves

Properties group black, neutral and white point calibration in one
eyedropper menu beside the channel selector. These actions
use the same sample sizes, contact ownership and exact pre-adjustment input as
White Balance. The RGB page corrects the three channels together while preserving
master settings; a channel page changes only that channel. Black and white target
linear zero and one. Neutral retains the processed sample's brightness, using
encoded luminance for Levels and linear luminance for Curves. Unreachable targets
leave the adjustment unchanged and keep the picker armed.

Curves also offers targeted adjustment. Press on the image and drag vertically
to adjust the sampled tone; up raises the curve. RGB targets the luminance after
the channel curves, while a channel page targets that channel's input. The sampled
input uses a five-pixel circle and remains fixed throughout the contact,
including changes in canvas zoom or rotation. Each 255 logical pixels moves
through the full output range. Release
commits one edit; Escape or cancelled input restores the starting curve. The mode
stays armed between contacts, with Done in the canvas bar. Sampling may finish
after release without losing the accepted drag distance.

## Scope

Navigator sampling is explicitly excluded because it would conflict with its
existing navigation. Reference-panel sampling is a future extension. Desktop
screen capture, persistent measurement pins, palette extraction and Krita-style
color mixing are separate workflows and are deferred rather than crowding this
drawer. The existing color panel already supplies numeric inspection and color
library access.
