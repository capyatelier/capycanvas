# Brush recipe, version 2

[Technical documentation](../README.md)

Each shipped version is final: its settings, defaults and rules never change. A new setting or join raises the version; a recipe writes the highest version among the settings and joins it uses.

Generated from `crates/layer-core/src/recipe/table.rs` by `CAPY_BLESS=1 cargo test -p layer-core --lib recipe::`. The [JSON Schema](brush-recipe.schema.json) comes from the same table.

- A recipe lists the settings that differ from the default. A default never changes.
- *Per stamp*: a rule can change the setting for each stamp. *Per print*: a rule of one tip image can change it too.
- *Needs* names what must be there for a setting to do anything.
- Brushes of type `ink`, `dry_media`, `retouch` draw one line instead of stamps.
- Brushes of type `stamp`, `procreate` can have a second brush, those of type `stamp` a second color on the tip.
- Brushes of type `stamp`, `ink`, `dry_media`, `blend`, `procreate` can have a texture.
- Brushes of type `filter` stay in the app and its backups. A shared pack leaves them out.

| Brush type | Tip shapes | Images on a tip |
|---|---|---|
| `stamp` | `round`, `images` | 16 |
| `ink` | `round`, `rectangle` |  |
| `dry_media` | `round` |  |
| `watercolor` | `round` |  |
| `blend` | `round`, `images` | 1 |
| `filter` | `round`, `images` | 1 |
| `liquify` | `round` |  |
| `retouch` | `round` |  |
| `procreate` | `round`, `images` | 16 |

`tool` is one of `pen`, `pencil`, `brush`, `eraser`, `airbrush`, `blend`, `liquify`, `clone`, `heal`, `spot_heal`. `clone`, `heal`, `spot_heal` are the tools of `retouch`.

## Size and shape

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `size` | 0.01 to 32768 px | 12 | per print | `stamp`, `ink`, `dry_media`, `watercolor`, `blend`, `filter`, `liquify`, `retouch`, `procreate` | How wide the brush is, in pixels of the drawing. |  |
| `screen_size` | `true` or `false` | `false` |  | `stamp`, `ink`, `dry_media`, `blend`, `filter`, `retouch`, `procreate` | Keeps the brush the size it has at 100% zoom while you zoom. `size` then counts pixels of the screen instead of the drawing. | version 2 |
| `aspect` | 0.02 to 50 width ÷ height; on `procreate` 0.05 to 20 width ÷ height | 1 | per print | `stamp`, `ink`, `dry_media`, `watercolor`, `blend`, `filter`, `liquify`, `retouch`, `procreate` | Squashes the tip into an oval. The slider shows how thick the oval is, compared with its length: 100% is round, 25% is 4 or 0.25 here. |  |
| `angle` | -360 to 360 ° | 0 | per print | `stamp`, `ink`, `dry_media`, `watercolor`, `blend`, `filter`, `liquify`, `retouch`, `procreate` | How far the tip is turned. | a tip of shape `images` or `rectangle` or `second_color` on the tip or `aspect` away from its default or `engine` `dry_media` or `watercolor` or `retouch` |
| `follow_direction` | -1 to 1 | 0 |  | `stamp`, `ink`, `dry_media`, `watercolor`, `blend`, `filter`, `liquify`, `retouch`, `procreate` | How closely the tip turns with the stroke. Below 0 it turns the other way. | a tip of shape `images` or `rectangle` or `second_color` on the tip or `aspect` away from its default or `engine` `dry_media` or `watercolor` or `retouch` |
| `follow_tilt` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `ink`, `dry_media`, `watercolor`, `blend`, `filter`, `liquify`, `retouch`, `procreate` | How closely the tip turns toward the side the pen leans to. | a tip of shape `images` or `rectangle` or `second_color` on the tip or `aspect` away from its default or `engine` `dry_media` or `watercolor` or `retouch` |
| `follow_twist` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `ink`, `dry_media`, `watercolor`, `blend`, `filter`, `liquify`, `retouch`, `procreate` | How closely the tip turns when you roll the pen in your fingers. | a tip of shape `images` or `rectangle` or `second_color` on the tip or `aspect` away from its default or `engine` `dry_media` or `watercolor` or `retouch` |
| `follow_stroke_start` | `true` or `false` | `false` |  | `stamp` | The tip keeps the direction the stroke started in. | `follow_direction` or `scatter_along` or `scatter_across` or `shift_along` or `shift_across` away from its default |
| `size_jitter` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `ink`, `watercolor`, `procreate` | Makes each print randomly larger or smaller. |  |
| `rotation_jitter` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `ink`, `watercolor`, `procreate` | Turns each print by a random angle. At 1 it can land any way up. | a tip of shape `images` or `rectangle` or `second_color` on the tip or `aspect` away from its default or `engine` `dry_media` or `watercolor` or `retouch` |
| `flip_x` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `procreate` | How often a print is mirrored left to right. | a tip of shape `images` or `second_color` on the tip |
| `flip_y` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `procreate` | How often a print is mirrored top to bottom. | a tip of shape `images` or `second_color` on the tip |

## Stroke

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `spacing` | 0.005 to 10 × pressed width | 0.12 | per stamp | `stamp`, `watercolor`, `blend`, `filter`, `liquify`, `procreate` | The gap between stamps, compared with the width of the brush. |  |
| `spacing_offset_px` | 0 to 16 px | 0 |  | `stamp` | Widens every gap by the same few pixels at any brush size. |  |
| `spacing_jitter` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `procreate` | Makes the gaps between stamps uneven. |  |
| `count` | 1 to 100 prints, whole; on `procreate` 1 to 16 prints, whole | 1 | per stamp | `stamp`, `procreate` | How many prints each stamp makes. |  |
| `count_jitter` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `procreate` | Randomly makes fewer prints at some stamps. | `count` away from its default |
| `scatter_along` | 0 to 16 × pressed width; on `procreate` 0 to 16 × half the tip's diagonal | 0 | per stamp | `stamp`, `procreate` | Spreads prints forward and back along the stroke. |  |
| `scatter_across` | 0 to 16 × pressed width; on `procreate` 0 to 16 × half the tip's diagonal | 0 | per stamp | `stamp`, `procreate` | Spreads prints to both sides of the stroke. |  |
| `scatter_radial` | `true` or `false` | `false` |  | `stamp`, `procreate` | Scatters prints over a round patch around the pen. | `scatter_along` or `scatter_across` away from its default |
| `scatter_bias` | -1 to 1 | 0 |  | `stamp`, `procreate` | Gathers scattered prints toward the middle or toward the edge. | `scatter_along` or `scatter_across` away from its default |
| `timed_emission` | 0 to 1000 per second | 0 |  | `stamp`, `liquify`, `procreate` | How many stamps a second fall while the pen rests, like an airbrush. 0 turns it off. | `engine` `stamp` or `liquify_mode` other than `push` |
| `smoothing_strength` | 0 to 1 | 0.1 |  | `stamp`, `ink`, `dry_media`, `watercolor`, `blend`, `filter`, `liquify`, `retouch`, `procreate` | Smooths shaky lines. Higher values lag further behind the pen. |  |
| `pressure_smoothing` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `ink`, `dry_media`, `watercolor`, `blend`, `filter`, `liquify`, `retouch`, `procreate` | Evens out sudden changes in how hard you press. |  |
| `taper` | `off`, `fixed`, `share`, `auto`, `auto_even` | `off` |  | `stamp`, `ink`, `dry_media` | Whether strokes start and end in points. `fixed` measures them in brush sizes, `share` as a part of the stroke. `auto` and `auto_even` add them only when you draw without pen pressure; with `auto` a fast lift gives a longer end. | a brush that doesn't mix paint; `blend_mode` `normal` or `blend_mode` `multiply` and `engine` `ink`; `engine` `stamp` or `dry_media` or `overlap` `glaze`; a rule on `size` by `pressure` |
| `taper_start_widths` | 0 to 200 × brush size | 5 |  | `stamp`, `ink`, `dry_media` | How long the point at the start of a stroke is, for the Fixed taper type. | `taper` `fixed` |
| `taper_start_share` | 0 to 0.5 of the stroke | 0.3 |  | `stamp`, `ink`, `dry_media` | How much of the stroke the point at the start takes up, for the Proportional taper type. | `taper` `share` |
| `taper_end_widths` | 0 to 200 × brush size | 5 |  | `stamp`, `ink`, `dry_media` | How long the point at the end of a stroke is, for the Fixed taper type. | `taper` `fixed` |
| `taper_end_share` | 0 to 0.5 of the stroke | 0.3 |  | `stamp`, `ink`, `dry_media` | How much of the stroke the point at the end takes up, for the Proportional taper type. | `taper` `share` |
| `taper_pointiness` | 0 to 1 = 0 to 100% | 0.5 |  | `stamp`, `ink`, `dry_media` | How sharp the points are. | `taper` `fixed` or `share` |
| `corner_sharpness` | 0 to 1 = 0 to 100% | 0 |  | `ink` | Adds a point where the line turns sharply. 0 keeps corners round. | version 2; a tip of shape `round`; `aspect` at its default; `paper_grip` at its default; `streak_strength` at its default |

## Tip

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `hardness` | 0 to 1 = 0 to 100% | 0.82 | per stamp | `stamp`, `ink`, `blend`, `filter`, `liquify`, `retouch`, `procreate` | How crisp the edge of a round tip is. Lower values blur it. | a tip of shape `round` or `rectangle` |
| `tilt_gradation` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `procreate` | Fades one side of the tip as the pen leans. |  |
| `shift_along` | -16 to 16 × pressed width | 0 | per print | `stamp` | Moves the print forward along the stroke, or back when below 0. |  |
| `shift_across` | -16 to 16 × pressed width | 0 | per print | `stamp` | Moves the print to the right of the stroke, or to the left when below 0. |  |
| `alpha_threshold` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `blend`, `filter`, `liquify`, `procreate` | Cuts away the faint parts of the paint for a solid edge. With Overlap `glaze` or `maximum` the cut is this times Flow. |  |
| `anti_aliasing` | `true` or `false` | `true` |  | `stamp`, `ink`, `procreate` | Softens the jagged pixel steps along an edge. | on `ink` version 2 |
| `anti_aliasing_strength` | `weak`, `medium`, `strong` | `weak` |  | `stamp`, `ink` | How wide the softened edge is. | version 2; `anti_aliasing` at its default |

## Texture

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `grain_depth` | 0 to 1 = 0 to 100% | 1 | per print | `stamp`, `ink`, `dry_media`, `blend`, `procreate` | How strongly the paper or texture shows in the stroke. | a texture; `grain_mode` other than `contact`; `engine` `stamp` or `blend` or `paper_grip` away from its default; a rule on it: `grain_placement` other than `whole_stroke` |
| `grain_placement` | `whole_stroke`, `each_stamp`, `moving`, `follows_stroke`; on `procreate` `whole_stroke`, `each_stamp`, `moving` | `each_stamp` |  | `stamp`, `procreate` | What the texture sticks to: `whole_stroke` and `each_stamp` leave it still on the canvas, `moving` carries it with the brush, `follows_stroke` runs it along the stroke. | a texture; `whole_stroke`: `grain_mode` other than `contact` |
| `grain_mode` | `multiply`, `subtract`, `height`, `linear_height`, `outline`, `burn`, `dodge`, `overlay`, `darken`, `hard_mix`, `compare`, `contact`; on `procreate` `multiply`, `subtract`, `height`, `linear_height`, `outline`, `burn`, `dodge`, `overlay`, `darken`, `hard_mix`, `compare`, `linear_burn`, `divide` | `multiply` |  | `stamp`, `procreate` | How the texture breaks up the paint. | a texture |
| `grain_fill_gaps` | 0 to 4 × | 1 | per print | `stamp` | How much paint reaches the gaps in the texture. Low values look dry, high values look wet. | a texture; `grain_mode` `contact` |
| `grain_interior_streaks` | 0 to 1 = 0 to 100% | 0 | per print | `stamp` | How much of the texture stays visible inside the stroke. | a texture; `grain_mode` `contact`; `overlap` `build_up` or `glaze` |
| `grain_edge_softness` | 0.005 to 1 | 0.08 | per print | `stamp` | How softly each speck and streak of the texture fades at its edge. | a texture; `grain_mode` `contact` |
| `grain_texture_width` | 0.05 to 16 × pressed width | 1 | per print | `stamp` | How wide the texture lies across the stroke. Higher values make its streaks coarser. | a texture; `grain_placement` `follows_stroke` |
| `grain_repeat_length` | 0.25 to 64 × pressed width | 8 |  | `stamp` | How far the stroke runs before the texture repeats. | a texture; `grain_placement` `follows_stroke` |
| `grain_start_at_stroke_start` | `true` or `false` | `false` |  | `stamp` | Every stroke begins at the beginning of the texture. | a texture; `grain_placement` `follows_stroke` |
| `grain_repeat_across` | `true` or `false` | `false` |  | `stamp` | Repeats the texture across the width of the stroke. | a texture; `grain_placement` `follows_stroke` |
| `grain_gaps_stay_empty` | `true` or `false` | `false` |  | `stamp` | Keeps the deepest gaps free of paint however hard you press. | a texture; `grain_mode` `contact` |
| `grain_paper_tooth` | 0 to 1 = 0 to 100% | 0 |  | `stamp` | How much the drawing's own paper breaks up the stroke. | a texture; `grain_mode` `contact` |
| `grain_contact_gain` | 0 to 4 × | 1 |  | `stamp` | How quickly the texture fills as you press. Higher values fill it with a lighter touch. | a texture; `grain_mode` `contact` |
| `grain_contact_contrast` | 0 to 4 × | 1 |  | `stamp` | How clearly the high spots of the texture catch paint before the low ones. | a texture; `grain_mode` `contact` |
| `grain_contact_rim_relief` | 0 to 2 × | 0.25 |  | `stamp` | How much drier the rim of the brush paints than its middle. | a texture; `grain_mode` `contact` |
| `grain_contact_rim_fade` | 0.01 to 1 | 0.15 |  | `stamp` | How far that drier rim reaches into the stroke. | a texture; `grain_mode` `contact` |
| `grain_scale` | 0.05 to 16 ×; on `procreate` 0.000244140625 to 16 × | 1 |  | `stamp`, `procreate` | Makes the texture pattern larger or smaller. | a texture; `grain_placement` other than `follows_stroke` |
| `grain_rotation` | -360 to 360 ° | 0 |  | `stamp`, `procreate` | Turns the texture pattern. | a texture; `grain_placement` other than `follows_stroke` |
| `grain_brightness` | -1 to 1 | 0 |  | `stamp`, `procreate` | Lightens or darkens the texture before it touches the paint. | a texture |
| `grain_contrast` | -1 to 1 | 0 |  | `stamp`, `procreate` | Strengthens or flattens the lights and darks of the texture. | a texture |
| `grain_invert` | `true` or `false` | `false` |  | `stamp`, `procreate` | Swaps the lights and darks of the texture. | a texture |
| `grain_new_position` | `true` or `false` | `false` |  | `stamp`, `procreate` | Starts each stroke at another place in the texture. | a texture; `grain_placement` other than `follows_stroke` |
| `grain_grows` | 0 to 1 = 0 to 100% | 0 |  | `stamp` | How much the texture grows with a bigger brush. | a texture; `grain_placement` `moving` |
| `grain_turns` | -1 to 1 | 0 |  | `stamp`, `procreate` | How much the texture turns as the stroke changes direction. | a texture; `grain_placement` `moving` |
| `grain_keep_size` | `true` or `false` | `true` |  | `stamp` | Stops the texture stretching when the pen leans. | a texture; `grain_placement` `moving` |

## Paint

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `flow` | 0 to 1 = 0 to 100% | 0.9 | per print | `stamp`, `ink`, `dry_media`, `watercolor`, `blend`, `filter`, `retouch`, `procreate` | How densely each stamp covers what is under it. With Texture mode `contact` the slider is how much paint the brush carries, and rules fade the stamp. |  |
| `opacity` | 0 to 1 = 0 to 100% | 1 |  | `stamp`, `ink`, `dry_media`, `watercolor`, `blend`, `filter`, `retouch`, `procreate` | How solid one stroke can get, however often it crosses itself. |  |
| `stamp_opacity` | 0 to 1 = 0 to 100% | 1 | per stamp | `stamp`, `ink`, `dry_media`, `watercolor`, `retouch` | How solid each stamp is. Pressure and the other pen inputs fade the stroke here. |  |
| `overlap` | `build_up`, `glaze`, `maximum`, `gradual`; on `procreate` `build_up`, `glaze`, `maximum`, `gradual`, `capped` | `build_up` |  | `stamp`, `ink`, `retouch`, `procreate` | What happens where stamps of one stroke overlap: `build_up` gets denser each time, `glaze` stays even, `maximum` keeps the strongest stamp, `gradual` gets denser more slowly. | `maximum`: `engine` `stamp`; `gradual`: `engine` `stamp` |
| `blend_mode` | `normal`, `multiply`, `screen`, `add`, `subtract`, `darken`, `lighten`, `overlay`, `behind`, `soft_light`, `color`, `color_burn`, `linear_burn`, `color_dodge`, `hard_light`, `vivid_light`, `linear_light`, `pin_light`, `hard_mix`, `difference`, `exclusion`, `divide`, `hue`, `saturation`, `luminosity`, `shade`, `darker_color`, `lighter_color` | `normal` |  | `stamp`, `ink`, `procreate` | How the stroke combines with the picture under it. | a `tool` other than `eraser`; a brush that doesn't mix paint or `blend_mode` `behind` or `wet_transparency` other than `smear` or `mix_as_one` away from its default |
| `charge` | 0 to 1 = 0 to 100% | 1 | per stamp | `stamp`, `procreate` | How much of the color on the brush is new paint. The rest is what it picked up. At 0 the brush only moves paint that is already there. | a `tool` other than `eraser` |
| `dilution` | 0 to 1 = 0 to 100% | 0 | per stamp | `stamp`, `procreate` | Thins the paint so it goes on more transparent. Over clear canvas thinned paint still covers more than less paint does. At 1 no new paint goes on, only what the brush picks up. | a `tool` other than `eraser`; `charge` above 0 or `mix_as_one` away from its default |
| `pull` | 0 to 1 = 0 to 100% | 0 | per stamp | `stamp`, `watercolor`, `blend`, `filter`, `procreate` | How much color the brush picks up from the canvas and drags along. | `engine` `watercolor` or `blend` or `filter` or a `tool` other than `eraser`; `engine` `stamp` or `watercolor` or `blend` or `filter_kind` `texture` or `hue` or `marbling` or `painterly` or `scatter` |
| `over_paint` | -1 to 1 | 0 |  | `stamp` | Changes the share of new paint where the canvas already has paint. At 0 the share is the one `charge` and `dilution` give. Below 0 it moves toward no new paint, which it reaches at -1. Above 0 it moves toward only new paint, which it reaches at 1. | a `tool` other than `eraser`; `charge` above 0; `mix_as_one` at its default |
| `average_pickup` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `procreate` | Mixes the picked-up paint across the tip into one color. | a `tool` other than `eraser`; a brush that mixes paint; `mix_as_one` at its default |
| `charge_depletion` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `ink`, `procreate` | How quickly the brush runs out of paint along the stroke. After a distance of `d` brush widths `exp(−Paint fade × d)` of it is left. | `engine` `ink` or a `tool` other than `eraser`; `engine` `ink` or `engine` `ink` or `blend` or `filter` or a brush that mixes paint; `engine` `ink` or `charge` above 0 |
| `wetness_jitter` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `procreate` | Changes new paint and dilution together from stamp to stamp, by one random number. | a `tool` other than `eraser`; a brush that mixes paint; `charge` above 0 |
| `blur` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `procreate` | Softens the color picked up from the canvas, measured on the tip. | a `tool` other than `eraser`; a brush that mixes paint; `mix_as_one` at its default |
| `color_mixing` | `light`, `perceptual`, `classic`, `paint` | `paint` |  | `stamp`, `blend`, `filter`, `procreate` | How two colors mix: `paint` like real paint, `light` like colored light, `perceptual` in even steps to the eye, `classic` as in older apps. | `engine` `watercolor` or `blend` or `filter` or a `tool` other than `eraser`; `engine` `ink` or `blend` or `filter` or a brush that mixes paint; `engine` `filter` or `blend_mode` `normal` or `behind` or `wet_transparency` `smear`; `engine` `stamp` or `blend` or `filter_kind` other than `dither` |
| `wet_transparency` | `fill`, `keep`, `smear` | `fill` |  | `stamp`, `procreate` | What happens to clear areas: `fill` paints them, `keep` leaves them clear, `smear` drags the clearness along like paint. | a `tool` other than `eraser`; a brush that mixes paint; `mix_as_one` at its default; `smear`: `blend_mode` other than `behind` |
| `mix_as_one` | `true` or `false` | `false` |  | `stamp` | Mixes one color across the whole tip on each stamp and thins or builds existing paint toward the stamp's opacity. With carried opacity `h`, target opacity is `T = (1 − dilution) + dilution × h` and new paint's share is `charge ÷ (charge + (1 − charge) × h)`. | version 2; a `tool` other than `eraser` |
| `wet_edge` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `procreate` | Gathers paint along the edge of the stroke while you draw, like a wash that dries. The middle keeps its color. | a brush that doesn't mix paint or `charge` above 0 or `mix_as_one` away from its default; a brush that doesn't mix paint or `wet_transparency` `fill` or `mix_as_one` away from its default |

## Color

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `stamp_hue_jitter` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `ink`, `dry_media`, `watercolor`, `procreate` | Shifts the hue of each print by a random amount. | a `tool` other than `eraser` |
| `stamp_saturation_jitter` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `ink`, `dry_media`, `watercolor`, `procreate` | Makes each print randomly more or less vivid. | a `tool` other than `eraser` |
| `stamp_lightness_jitter` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `ink`, `dry_media`, `watercolor`, `procreate` | Randomly lightens or darkens each print. | a `tool` other than `eraser` |
| `stamp_secondary_jitter` | 0 to 1 = 0 to 100% | 0 |  | `stamp`, `ink`, `dry_media`, `watercolor`, `procreate` | Mixes a random amount of the second color into each print. | a `tool` other than `eraser` |
| `hue_shift` | -1 to 1 around the color wheel | 0 | per print | `stamp`, `ink`, `dry_media`, `watercolor` | Moves the color around the color wheel. 1 is all the way round. | a `tool` other than `eraser` |
| `saturation_shift` | -1 to 1 | 0 | per print | `stamp`, `ink`, `dry_media`, `watercolor` | Makes the color more vivid, or grayer when below 0. | a `tool` other than `eraser` |
| `lightness_shift` | -1 to 1 | 0 | per print | `stamp`, `ink`, `dry_media`, `watercolor` | Makes the color lighter, or darker when below 0. | a `tool` other than `eraser` |
| `second_color_mix` | 0 to 1 = 0 to 100% | 0 | per print | `stamp`, `ink`, `dry_media`, `watercolor` | How much of the second color is mixed into the paint. | a `tool` other than `eraser` |
| `classic_second_color_mix` | `true` or `false` | `false` |  | `stamp` | Mixes the main and second colors by their RGB numbers in the drawing's color space, as older apps do, instead of like colored light. | version 2; a `tool` other than `eraser` |
| `secondary_color_source` | `color_panel`, `brush` | `color_panel` |  | `stamp`, `ink`, `dry_media`, `watercolor`, `procreate` | Takes the second color from the Color panel or from the brush itself. | `brush`: a second color in `colors`; `brush`: `second_color_mix` or `stamp_secondary_jitter` away from its default or `second_color` on the tip or a tip or `follows_stroke` texture image with `color` `second_color` on a brush that doesn't mix paint |

## Paper contact

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `paper_grip` | 0 to 1 = 0 to 100% | 0 |  | `ink`, `dry_media` | How much the paper breaks up the line. | a texture |
| `paper_pressure` | 0 to 1 = 0 to 100% | 0.65 |  | `ink`, `dry_media` | How easily pressing pushes the brush into the hollows of the paper. | `engine` `dry_media` or `paper_grip` away from its default |

## Ink

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `edge_roughness` | 0 to 1 = 0 to 100% | 0 |  | `ink`, `watercolor` | How much the ink blots along the edges. |  |
| `edge_size` | 0 to 1 = 0 to 100% | 0 |  | `ink` | How big the blots are, compared with the brush. At 0 the size in pixels counts instead. | `edge_roughness` away from its default |
| `edge_scale_px` | 0.25 to 256 px | 2 |  | `ink`, `watercolor` | How big the blots are at any brush size. | `edge_roughness` away from its default; `engine` `watercolor` or `edge_size` at its default |
| `streak_count` | 1 to 128 hairs | 24 |  | `ink`, `watercolor` | How many hairs leave their own streak. | `engine` `watercolor` or `streak_strength` away from its default |
| `streak_strength` | 0 to 1 = 0 to 100% | 0 |  | `ink` | How clearly the streaks of the hairs show. |  |
| `straight_edge` | `true` or `false` | `false` |  | `ink`, `retouch` | Fades a soft edge evenly from solid to clear. | a tip of shape `round` |

## Dry media

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `point_upright` | width 0.02 to 8, height 0.02 to 8, middle height 0 to 4, rim slope 0 to 4, rim bend 0 to 4 | [0.5, 0.5, 0.0, 0.5, 0.0] |  | `dry_media` | The worn shape of the pencil point with the pencil held upright. |  |
| `point_writing` | width 0.02 to 8, height 0.02 to 8, middle height 0 to 4, rim slope 0 to 4, rim bend 0 to 4 | [0.5, 0.5, 0.0, 0.5, 0.0] |  | `dry_media` | The worn shape of the pencil point with the pencil held as for writing (40° lean). |  |
| `point_side` | width 0.02 to 8, height 0.02 to 8, middle height 0 to 4, rim slope 0 to 4, rim bend 0 to 4 | [0.5, 0.5, 0.0, 0.5, 0.0] |  | `dry_media` | The worn shape of the pencil point with the pencil on its side (60° lean). |  |
| `point_softness` | 0.005 to 0.8 | 0.1 |  | `dry_media` | How softly the mark fades where the point lifts off the paper. |  |
| `material_hardness` | 0 to 1 = 0 to 100% | 0.5 |  | `dry_media` | Harder leads and chalks need more pressure to go dark. |  |
| `point_corner` | 0 to 1 = 0 to 100% | 0 |  | `dry_media` | Cuts the round point into a flat one with corners, like a chalk stick. |  |
| `point_shift` | -1 to 1 × half the brush size | 0 |  | `dry_media` | Moves the darkest part of the mark off the middle of the stroke. | `point_corner` at its default |

## Watercolor

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `watercolor_tip` | `round`, `flat`, `mop`, `rigger`, `filbert` | `round` |  | `watercolor` | The shape of the brush hairs on the paper. |  |
| `watercolor_strength` | 0 to 1 = 0 to 100% | 1 |  | `watercolor` | How strong the color is. 0 paints with clean water. |  |
| `watercolor_edge_softness` | 0 to 1 = 0 to 100% | 0 |  | `watercolor` | How soft the edges of the wash are. |  |
| `water_load` | 0 to 1 = 0 to 100% | 0.86 |  | `watercolor` | How much water each stroke leaves on the paper. |  |
| `watercolor_capacity` | 0.01 to 16 × | 1 |  | `watercolor` | How much paint the hairs carry before the stroke runs dry. |  |
| `watercolor_pull_scale` | 0 to 4 × | 1 |  | `watercolor` | How strongly the brush drags wet color along. |  |
| `watercolor_character` | 0 to 1 = 0 to 100% | 0.25 |  | `watercolor` | How clearly bristle marks show in the stroke. |  |
| `watercolor_ridge` | 0 to 4 × | 1 |  | `watercolor` | How clearly the hairs leave darker lines in the wash. |  |
| `watercolor_hair_drag` | 0 to 4 × | 1 |  | `watercolor` | How much each hair pulls the water into streaks. |  |

## Blend

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `blend_kind` | `soft`, `bristle`, `knife` | `soft` |  | `blend` | What the brush does to the paint. |  |
| `spread` | 0 to 1 = 0 to 100% | 0.15 |  | `blend` | How far around the tip it gathers color. | `blend_kind` other than `knife` |
| `blend_rate` | 0 to 1000 × | 3 |  | `blend`, `filter` | How quickly colors blend as you rub. |  |
| `streaks` | 0 to 1 = 0 to 100% | 0 |  | `blend` | How streaky the blended paint looks. |  |
| `streak_fineness` | 0 to 1 = 0 to 100% | 0 |  | `blend` | How fine the streaks across the brush are. | `streaks` away from its default or `blend_kind` `knife` and a texture |
| `blend_pressure` | 0 to 16 × | 1.4 |  | `blend` | How easily pressing pushes the blender into the paper. | a texture; `grain_depth` above 0 |
| `blend_contact_softness` | 0.001 to 1 | 0.1 |  | `blend` | How softly the blending fades where the tip lifts off the paper. | a texture; `grain_depth` above 0 |
| `blend_rim` | 0 to 1 = 0 to 100% | 0.4 |  | `blend` | How much less the rim of the tip blends than its middle. | a texture; `grain_depth` above 0 |
| `blend_lift` | 0 to 16 × | 0 |  | `blend` | How much paint it wipes off the canvas. | `blend_kind` `soft` |

## Filter

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `filter_kind` | `blur`, `sharpen`, `texture`, `hue`, `comb`, `marbling`, `dither`, `painterly`, `crystal`, `scatter` | `blur` |  | `filter` | How the brush changes the picture under it. |  |
| `radius` | 0 to 1 = 0 to 100% | 0.15 |  | `filter` | How far around each point it looks, compared with the brush. | `filter_kind` other than `marbling` |
| `cell_size` | 1 to 50 px, whole | 1 |  | `filter` | The size of the dots or grains. | `filter_kind` `dither` or `scatter` |
| `sharpness` | 0 to 4 × | 0 |  | `filter` | How strongly edges are sharpened. | `filter_kind` `sharpen` |
| `texture_kept` | 0 to 1 = 0 to 100% | 0 |  | `filter` | How much fine texture survives blending. | `filter_kind` `texture` |
| `detail_size` | 0 to 1 = 0 to 100% | 0 |  | `filter` | The size of the texture that blending keeps, compared with the brush. | `filter_kind` `texture` |
| `blend_lightness` | 0 to 1 = 0 to 100% | 0 |  | `filter` | How much lightness blends along with hue. | `filter_kind` `hue` |
| `swirl` | 0 to 4 × | 0 |  | `filter` | How strongly the paint swirls. | `filter_kind` `marbling` |
| `swirl_size` | 0 to 1 = 0 to 100% | 0 |  | `filter` | How big each swirl is, compared with the brush. | `filter_kind` `marbling` |
| `edge_keeping` | 0 to 1 = 0 to 100% | 0 |  | `filter` | Keeps edges sharp while blending. | `filter_kind` `comb` |
| `crystal_size` | 0 to 1 = 0 to 100% | 0 |  | `filter` | How big each crystal is, compared with the brush. | `filter_kind` `crystal` |
| `stretch` | 0 to 4 × | 0 |  | `filter` | How long the dabs or crystals are along the stroke. | `filter_kind` `painterly` or `crystal` |
| `grit` | 0 to 1 = 0 to 100% | 0 |  | `filter` | How hard each moved grain stands out. At 0 the grains blend with the color under them. | `filter_kind` `scatter` |

## Liquify

| ID | Values | Default | Rules | Brush types | What it does | Needs |
|---|---|---|---|---|---|---|
| `liquify_mode` | `push`, `twirl_counterclockwise`, `twirl_clockwise`, `pinch`, `expand`, `crystals`, `edge`, `reconstruct` | `push` |  | `liquify` | What the brush does to the picture: pushes, twirls, pinches or expands it, breaks it into crystals, warps along edges, or restores it. | `crystals`: `distortion` above 0 |
| `strength` | 0 to 1 = 0 to 100% | 0.5 | per stamp | `liquify` | How strongly each stamp warps the picture. |  |
| `momentum` | 0 to 1 = 0 to 100% | 0 |  | `liquify` | Keeps the warp moving a little after you lift the pen. | `liquify_mode` other than `reconstruct` |
| `distortion` | 0 to 1 = 0 to 100% | 0 |  | `liquify` | Makes the warp rough and uneven. | `liquify_mode` other than `reconstruct` |

`filter_kind` `scatter` doesn't mix pigments: with `color_mixing` `paint` it mixes as `light`.

## Second color on the tip

`tip.second_color` has an `image` and `strength`.

| ID | Values | Default | What it does |
|---|---|---|---|
| `strength` | 0 to 1 = 0 to 100% | 1 | How much of the second color lies where the image is white. |

## Second brush

`parts[1]` has `combine`, `strength` and settings of its own. `size_ratio` and `size_offset_px` take the place of `size`: `size = size_offset_px + size_ratio × size of the main brush`.

| ID | Values | Default | What it does |
|---|---|---|---|
| `strength` | 0 to 1 = 0 to 100% | 1 | How much the join shows. At 0 the main brush paints alone. |
| `size_ratio` | 0 to 100 × the main brush's Brush size | 1 | How much of the main brush's Brush size the second brush takes on. At 0 it keeps its size when that slider moves. |
| `size_offset_px` | -32768 to 32768 px | 0 | Pixels that are added to it at every Brush size, or taken away below 0. |

These settings are the main brush's only.

| Settings | Why |
|---|---|
| `stamp_hue_jitter`, `stamp_saturation_jitter`, `stamp_lightness_jitter`, `stamp_secondary_jitter`, `hue_shift`, `saturation_shift`, `lightness_shift`, `second_color_mix`, `classic_second_color_mix`, `secondary_color_source`, `hue_by_pressure`, `hue_by_tilt`, `saturation_by_pressure`, `saturation_by_tilt`, `lightness_by_pressure`, `lightness_by_tilt`, `second_color_by_pressure`, `second_color_by_tilt`, `stamp_hue_jitter_with_tilt`, `stamp_saturation_jitter_with_tilt`, `stamp_lightness_jitter_with_tilt`, `stamp_darkness_jitter_with_tilt`, `stamp_secondary_jitter_with_tilt`, `stamp_hue_jitter_tilt_start`, `stamp_saturation_jitter_tilt_start`, `stamp_lightness_jitter_tilt_start`, `stamp_darkness_jitter_tilt_start`, `stamp_secondary_jitter_tilt_start`, `hue_tilt_start`, `saturation_tilt_start`, `lightness_tilt_start`, `second_color_tilt_start`, `stamp_darkness_jitter`, `stroke_hue_jitter`, `stroke_saturation_jitter`, `stroke_lightness_jitter`, `stroke_darkness_jitter`, `stroke_secondary_jitter`, `hue`, `saturation`, `lightness`, `second_color`, `stamp_hue_jitter`, `stamp_saturation_jitter`, `stamp_lightness_jitter`, `stamp_darkness_jitter`, `stamp_secondary_jitter` | the stroke has one color, the main brush's |
| `wet_edge` | Wet edge needs to know how deep inside the tip a pixel lies, and only the main brush keeps that |
| `burnt_edge`, `burnt_edge_blend` | Burnt edge darkens the color, and only the main brush has one |
| `charge`, `dilution`, `pull`, `over_paint`, `average_pickup`, `charge_depletion`, `wetness_jitter`, `blur`, `color_mixing`, `wet_transparency`, `mix_as_one`, `attack`, `pull` | only the main brush mixes paint |
| `smoothing_strength`, `pressure_smoothing`, `finger_pressure`, `finger_pressure_erasing`, `motion_filter`, `motion_filter_expression`, `stabilization` | both brushes follow one smoothed stroke, the main brush's |
| `blend_mode`, `light_blending` | only the joined stroke meets the picture under it |
| `preview_size`, `preview_pressure_min`, `preview_pressure`, `preview_tilt`, `preview_tilt_direction`, `preview_wet_mix`, `preview_single_stamp` | the picture in the brush list is drawn with the main brush's sample stroke |
| `size`, `screen_size` | its size follows the main brush's, by `size_ratio` and `size_offset_px` |

`m` is the paint of the main brush at a pixel, `s` that of the second one, both from 0 to 1. `result = m × (1 − strength) + join × strength`. A join with * gives less where `m` is faint: with `j` from the table, `join = min(m, j) + min(1, m ÷ (4/255)) × max(j − m, 0)`.

| `combine` | `join` | What it does | Needs |
|---|---|---|---|
| `normal` | `m + s × (1 − m)` | The main brush lies over the second one, and both show. |  |
| `multiply` | `m × s` | The main brush shows only where the second one also paints. |  |
| `darken` | `min(m, s)` | The fainter of the two counts. |  |
| `lighten` | `max(m, s)` * | The denser of the two counts. |  |
| `linear_burn` | `max(0, m + s − 1)` | The second brush eats faint parts of the main one away. |  |
| `color_burn` | `1 if m ≥ 1, else 0 if s = 0, else 1 − min(1, (1 − m) ÷ s)` | The same, and dense parts stay whole. |  |
| `color_dodge` | `min(1, m ÷ max(1 − s, 1/16384))` * | The second brush makes the main one denser. |  |
| `overlay` | `2 × m × s if m ≤ 0.5, else 1 − 2 × (1 − m) × (1 − s)` | Faint parts get fainter and dense parts denser. |  |
| `hard_mix` | `1 if m + s ≥ 1, else 0` * | Paint is there in full or not at all. |  |
| `difference` | `abs(m − s)` * | Where both paint, they cancel each other. |  |
| `divide` | `min(1, m ÷ max(s, 1/16384))` * | Where the second brush is faint, the main one gets denser. |  |
| `wash` | `min(m, s, clamp(3 × m + s − 1, 0, 1))` | Paint stays only where both brushes paint, and faint paint goes first. |  |
| `linear_height` | `min(1, m × (2 − s))` | Where the second brush is faint, the main one gets denser, up to twice as dense. | version 2 |
| `linear_light` | `clamp(m + 2 × s − 1, 0, 1)` * | Where the second brush is faint, the main one gets fainter; where dense, it gets denser. | version 2 |

## Rules

`value = slider × every multiply rule + every add rule`. A `replace` rule takes the slider's place. A brush has at most 64 rules and an image 8. A curve has 2 to 64 points. `value` and `out` lie from -32768 to 32768.

Rules of one kind count in the byte order of their IDs. The product stays within ±32768 after every factor, the sum after every addition, and `slider × product + sum` again. The setting's own range comes last, after an image's own rules.

| Input | Unit | Smallest `in` | What it is |
|---|---|---|---|
| `pressure` | 0 to 1 | 0.000001 | How hard the pen presses. |
| `tilt` | ° | 0.001 | How far the pen leans: 0 is upright, 90 is flat. |
| `twist` | °, clockwise | 0.001 | How far the pen is rolled between the fingers. |
| `direction` | °, 0 is right, 90 is down | 0.001 | Where the stroke is going. |
| `speed_px` | drawing pixels per second | 0.000001 | How fast the pen moves over the drawing. |
| `distance` | brush widths | 0.000001 | How far the stroke has run, compared with Brush size. |
| `distance_px` | drawing pixels | 0.000001 | How far the stroke has run on the drawing. |
| `stamp` | a number, the first stamp is 1 | 1 | Which stamp of the stroke this is. |
| `random` | 0 to 1 | 0.000001 | A new random number for each stamp, in an image's own rule for each print. |
| `stroke_random` | 0 to 1 | 0.000001 | One random number for the whole stroke. |

`when` and `scale` take every input except `random`, `stroke_random`. Brushes that draw a line have no `stamp`.

## Pictures and limits

- An image of a tip has a `weight` from 0.01 to 100. `order` is one of `repeat`, `back_and_forth`, `random`, `once`.
- On the main part of a `stamp` brush (version 2), a tip image or a file `texture` image may set `color` to `second_color`, `picture`, `main`: omitted is an 8-bit grey mask, `second_color` is 8-bit grey + alpha (alpha prints, grey mixes the main and second colors), `picture` is 8-bit RGBA (alpha prints, RGB supplies its own color), and `main` is 8-bit grey + alpha or RGBA painted in the main color. `color` cannot stand on a named paper, on `parts[1]`, or on both a tip image and a texture together. A colored texture uses its colors only with `grain_placement` `follows_stroke`, and a brush that mixes paint ignores `color`.
- `source.images` keeps at most 32 pictures of the imported file under the IDs that they have there. `source.missing` names those that the file lacks or that are not kept whole.
- A recipe has at most 1 MiB, an imported Procreate brush 16 MiB.
- A texture is an `image` or one of these papers: `document`, `hot_press`, `cold_press`, `rough`, `torchon`, `drawing_paper`, `bristol`, `newsprint`, `ingres`, `pastel_paper`, `sanded_pastel`, `coarse_sanded`, `washi`, `unryu`, `handmade_paper`, `canvas`, `linen`, `canvas_paper`, `rough_linen`, `burlap`, `gesso_panel`, `gesso_across`, `gesso_down`, `brushed_gesso`, `rough_gesso_across`, `rough_gesso_down`, `drafting_film`, `chalkboard`, `concrete`, `sand`, `asphalt`, `weathered_wood`, `cracked_earth`, `crumpled_paper`, `papyrus`, `reeds_across`, `reeds_down`, `leaf`, `toilet`.

## Imported Procreate brushes

These stand in `procreate`.

### Size and opacity range

| ID | Values | Default | What it does |
|---|---|---|---|
| `min_size` | 0 to 32768 px | 0 | How thin the brush can get. With Size by pressure at 1, the lightest touch is this wide. A smaller Brush size lowers it. |
| `max_size` | 0.01 to 32768 px | 256 | How wide the brush can get. A larger Brush size raises it. |
| `min_opacity` | 0 to 1 = 0 to 100% | 0 | How solid the paint stays at the lightest touch. |
| `max_opacity` | 0 to 1 = 0 to 100% | 1 | How solid the paint gets when you press hard, with Flow at 100%. |

### Pressure, speed and tilt

| ID | Values | Default | What it does |
|---|---|---|---|
| `size_by_pressure` | -1 to 1 | 0 | How much thinner a light touch paints. Below 0, pressing makes the brush thinner. |
| `size_by_speed` | -1 to 1 | 0 | How much thinner fast strokes get. Below 0, slow strokes get thinner. |
| `size_by_tilt` | 0 to 1 = 0 to 100% | 0 | How much wider the brush gets as the pen leans. |
| `tilt_compression` | 0 to 1 = 0 to 100% | 1 | How much of that extra width is lost when you draw across the way the pen leans. |
| `opacity_by_pressure` | -1 to 1 | 0 | How much fainter a light touch paints. Below 0, pressing makes the paint fainter. |
| `opacity_by_speed` | -1 to 1 | 0 | How much fainter fast strokes get. Below 0, slow strokes get fainter. |
| `opacity_by_tilt` | 0 to 1 = 0 to 100% | 0 | How much the paint fades as the pen leans. |
| `flow_by_pressure` | 0 to 1 = 0 to 100% | 0 | How much less paint a light touch puts down. |
| `bleed_by_pressure` | 0 to 1 = 0 to 100% | 0 | A light touch paints only the densest parts of the tip, pressing fills in the rest. |
| `bleed_by_tilt` | 0 to 1 = 0 to 100% | 0 | As the pen leans, dense parts of the tip turn solid and faint parts drop out. |
| `roundness_by_pressure` | -1 to 1 | 0 | How much a light touch flattens the tip. Below 0 it makes the tip taller. |
| `roundness_by_tilt` | -1 to 1 | 0 | How much the tip flattens as the pen leans. Below 0 the tip gets taller. |
| `roundness_upright` | 0 to 1 = 0 to 100% | 1 | How round the tip is while the pen is upright. |
| `hue_by_pressure` | -1 to 1 | 0 | Moves the color around the color wheel as you press. |
| `hue_by_tilt` | -1 to 1 | 0 | Moves the color around the color wheel as the pen leans. |
| `saturation_by_pressure` | -1 to 1 | 0 | Makes the color more vivid, or grayer when below 0, as you press. |
| `saturation_by_tilt` | -1 to 1 | 0 | Makes the color more vivid, or grayer when below 0, as the pen leans. |
| `lightness_by_pressure` | -1 to 1 | 0 | Makes the color lighter, or darker when below 0, as you press. |
| `lightness_by_tilt` | -1 to 1 | 0 | Makes the color lighter, or darker when below 0, as the pen leans. |
| `second_color_by_pressure` | -1 to 1 | 0 | Mixes in the second color as you press. |
| `second_color_by_tilt` | -1 to 1 | 0 | Mixes in the second color as the pen leans. |
| `size_pressure_lag` | 0 to 1 = 0 to 100% | 0 | How slowly size follows a change in pressure during fast strokes. |
| `opacity_pressure_lag` | 0 to 1 = 0 to 100% | 0 | How slowly opacity follows a change in pressure during fast strokes. |
| `bleed_pressure_lag` | 0 to 1 = 0 to 100% | 0 | How slowly bleed follows a change in pressure during fast strokes. |
| `roundness_pressure_lag` | 0 to 1 = 0 to 100% | 0 | How slowly roundness follows a change in pressure during fast strokes. |
| `pressure_lag` | 0 to 1 = 0 to 100% | 0 | The same for everything else that pressure changes. |
| `finger_pressure` | 0 to 1 = 0 to 100% | 1 | How hard a finger presses when fingers are set to press. |
| `finger_pressure_erasing` | 0 to 1 = 0 to 100% | 1 | The same while the brush erases. |

### Where tilt starts

| ID | Values | Default | What it does |
|---|---|---|---|
| `tilt_start` | 0 to 1 | 0.1 | How early a leaning pen counts as tilted: 0 at 56° of lean, 1 as soon as it leans. |
| `scatter_across_with_tilt` | `true` or `false` | `false` | Leaves out Scatter across while the pen is upright and brings it in as the pen leans. |
| `scatter_along_with_tilt` | `true` or `false` | `false` | Leaves out Scatter along while the pen is upright and brings it in as the pen leans. |
| `count_with_tilt` | `true` or `false` | `false` | Paints one print while the pen is upright and more as it leans. |
| `grain_depth_with_tilt` | `true` or `false` | `false` | Weakens the texture as the pen leans. |
| `stamp_hue_jitter_with_tilt` | `true` or `false` | `false` | Leaves out Hue variation while the pen is upright and brings it in as the pen leans. |
| `stamp_saturation_jitter_with_tilt` | `true` or `false` | `false` | Leaves out Saturation variation while the pen is upright and brings it in as the pen leans. |
| `stamp_lightness_jitter_with_tilt` | `true` or `false` | `false` | Leaves out Lightness variation while the pen is upright and brings it in as the pen leans. |
| `stamp_darkness_jitter_with_tilt` | `true` or `false` | `false` | Leaves out Darkness variation while the pen is upright and brings it in as the pen leans. |
| `stamp_secondary_jitter_with_tilt` | `true` or `false` | `false` | Leaves out Second color variation while the pen is upright and brings it in as the pen leans. |
| `scatter_across_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Scatter across. |
| `scatter_along_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Scatter along. |
| `count_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Copies. |
| `grain_depth_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Texture strength. |
| `stamp_hue_jitter_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Hue variation. |
| `stamp_saturation_jitter_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Saturation variation. |
| `stamp_lightness_jitter_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Lightness variation. |
| `stamp_darkness_jitter_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Darkness variation. |
| `stamp_secondary_jitter_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Second color variation. |
| `size_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Size. |
| `opacity_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Opacity. |
| `tilt_gradation_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Fade one side with tilt. |
| `bleed_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Bleed. |
| `roundness_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Roundness. |
| `hue_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Hue. |
| `saturation_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Saturation. |
| `lightness_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Lightness. |
| `second_color_tilt_start` | 0 to 1 | `tilt_start` | Its own Tilt starts for Second color. |

### Stroke

| ID | Values | Default | What it does |
|---|---|---|---|
| `motion_filter` | 0 to 1 = 0 to 100% | 0 | Takes quick shakes of the hand out of the line. |
| `motion_filter_expression` | 0 to 1 = 0 to 100% | 0 | Gives back some of the liveliness that the motion filter takes out. |
| `stabilization` | 0 to 1 = 0 to 100% | 0 | Evens the line out by averaging the path of the pen. |
| `tight_spacing` | `true` or `false` | `false` | Places stamps 0.71 times as far apart, as older Procreate brushes do. |
| `spacing_by_speed` | 0 to 1 = 0 to 100% | 0 | How much wider the gaps between stamps get in fast strokes. At 1, up to eleven times. |
| `run_out` | 0 to 1 = 0 to 100% | 0 | How quickly the stroke fades out as you draw on. |
| `random_start_angle` | 0 to 1 = 0 to 100% | 0 | Turns the tip by a random angle for each stroke. At 1 it can start any way up. |
| `twist_from_start` | `true` or `false` | `false` | Counts the roll of the pen from where the stroke started. |

### Tip

| ID | Values | Default | What it does |
|---|---|---|---|
| `height_jitter` | 0 to 1 = 0 to 100% | 0 | Makes each print randomly flatter. |
| `width_jitter` | 0 to 1 = 0 to 100% | 0 | Makes each print randomly narrower. |
| `hard_threshold` | `true` or `false` | `false` | Turns paint above Threshold fully solid and drops the rest. |
| `older_tip_filter` | `true` or `false` | `false` | Draws a small tip a little crisper, as older Procreate brushes do. |

### Texture

| ID | Values | Default | What it does |
|---|---|---|---|
| `grain_movement` | 0 to 1 = 0 to 100% | 0 | 0 drags the same patch of texture along and leaves streaks, 1 rolls the brush over a still texture. |
| `grain_zoom` | 0 to 1 = 0 to 100% | 0 | 0 makes the texture grow with the brush, 1 keeps it the same size. |
| `grain_depth_min` | 0 to 1 = 0 to 100% | 0 | How much texture shows even at the weakest. |
| `grain_depth_jitter` | 0 to 1 = 0 to 100% | 0 | Makes the texture randomly weaker in some prints. |
| `grain_with_screen` | `true` or `false` | `false` | Moves the texture with the screen instead of the canvas when you turn the view. |
| `sharp_grain` | `true` or `false` | `false` | Shows the pixels of the texture without smoothing them. |

### Paint

| ID | Values | Default | What it does |
|---|---|---|---|
| `opacity_jitter` | 0 to 1 = 0 to 100% | 0 | Makes each print randomly fainter. |
| `recursive_mixing` | `true` or `false` | `false` | Each stamp mixes with the paint already there, also from the same stroke. |
| `attack` | 0 to 1 = 0 to 100% | 1 | How much paint sticks to the canvas as you press. |
| `burnt_edge` | 0 to 1 = 0 to 100% | 0 | Darkens the color along the edge of the stroke. |
| `burnt_edge_blend` | `normal`, `multiply`, `screen`, `add`, `subtract`, `darken`, `lighten`, `overlay`, `behind`, `soft_light`, `color`, `color_burn`, `linear_burn`, `color_dodge`, `hard_light`, `vivid_light`, `linear_light`, `pin_light`, `hard_mix`, `difference`, `exclusion`, `divide`, `hue`, `saturation`, `luminosity`, `shade`, `darker_color`, `lighter_color` | `multiply` | How the burnt edge combines with the picture under it. |
| `light_blending` | `true` or `false` | `false` | Blends the stroke with the picture the way light mixes, so mixed colors stay bright. |

### Color

| ID | Values | Default | What it does |
|---|---|---|---|
| `stamp_darkness_jitter` | 0 to 1 = 0 to 100% | 0 | Randomly darkens each print. |
| `stroke_hue_jitter` | 0 to 1 = 0 to 100% | 0 | Gives each stroke a slightly different hue. |
| `stroke_saturation_jitter` | 0 to 1 = 0 to 100% | 0 | Makes each stroke randomly more or less vivid. |
| `stroke_lightness_jitter` | 0 to 1 = 0 to 100% | 0 | Randomly lightens each stroke. |
| `stroke_darkness_jitter` | 0 to 1 = 0 to 100% | 0 | Randomly darkens each stroke. |
| `stroke_secondary_jitter` | 0 to 1 = 0 to 100% | 0 | Mixes a random amount of the second color into each stroke. |

### Taper

| ID | Values | Default | What it does |
|---|---|---|---|
| `pen_taper_start` | 0 to 1 = 0 to 83 ms of drawing, or 0 to 512 px of the stroke with Taper by length | 0 | How long the point at the start of a stroke is. |
| `pen_taper_end` | 0 to 1 = 0 to 83 ms of drawing, or 0 to 512 px of the stroke with Taper by length | 0 | How long the point at the end of a stroke is. |
| `pen_taper_size` | 0 to 1 = 0 to 100% | 0 | How thin the points get. 1 tapers to nothing. |
| `pen_taper_opacity` | 0 to 1 = 0 to 100% | 0 | How much the points fade. 1 fades to nothing. |
| `pen_taper_shape` | 0 to 1 = 0 to 100% | 0 | 0 makes a sharp point, 1 a blunt one. |
| `touch_taper_start` | 0 to 1 = 0 to 83 ms of drawing, or 0 to 512 px of the stroke with Taper by length | 0 | How long the point at the start of a stroke is. |
| `touch_taper_end` | 0 to 1 = 0 to 83 ms of drawing, or 0 to 512 px of the stroke with Taper by length | 0 | How long the point at the end of a stroke is. |
| `touch_taper_size` | 0 to 1 = 0 to 100% | 0 | How thin the points get. 1 tapers to nothing. |
| `touch_taper_opacity` | 0 to 1 = 0 to 100% | 0 | How much the points fade. 1 fades to nothing. |
| `touch_taper_shape` | 0 to 1 = 0 to 100% | 0 | 0 makes a sharp point, 1 a blunt one. |
| `taper_pressure` | 0 to 1 = 0 to 100% | 0 | How much the points also lighten the pressure of the pen. |
| `taper_by_length` | `true` or `false` | `false` | Measures the points along the stroke, up to 512 px, instead of by drawing time. |
| `taper_while_drawing` | `true` or `false` | `true` | Shows the point at the end while you are still drawing. |

### Picture in the brush list

| ID | Values | Default | What it does |
|---|---|---|---|
| `preview_size` | -1 to 1 | 0.3 | The size of the brush in the picture. |
| `preview_pressure_min` | -1 to 1 | 0 | The pressure at the ends of the sample stroke. |
| `preview_pressure` | -1 to 1 | 0.5 | How much harder the middle of the sample stroke presses. |
| `preview_tilt` | `true` or `false` | `false` | Lets the lean of the pen change the tip's roundness in the picture. |
| `preview_tilt_direction` | -1 to 1 | 0 | Which way the pen leans in the picture. 1 is a quarter turn. |
| `preview_wet_mix` | `true` or `false` | `false` | Shows wet paint in the picture. |
| `preview_single_stamp` | `true` or `false` | `false` | Shows one print of the tip instead of a stroke. |

### Pressure curves

These stand in `procreate.curves`, with 2 to 4096 points `[pressure, result]` each.

| ID | What it shapes |
|---|---|
| `pressure` | Pressure itself, before every other curve. |
| `size` | Size by pressure. |
| `opacity` | Opacity by pressure. |
| `flow` | Flow by pressure. |
| `bleed` | Bleed by pressure. |
| `roundness` | Roundness by pressure. |
| `spacing_jitter` | Spacing variation. |
| `scatter_across` | Scatter across. |
| `scatter_along` | Scatter along. |
| `count` | Copies. |
| `count_jitter` | Copies variation. |
| `size_jitter` | Size variation. |
| `opacity_jitter` | Opacity variation. |
| `rotation_jitter` | Rotation variation. |
| `height_jitter` | Height variation. |
| `width_jitter` | Width variation. |
| `grain_movement` | Texture movement. |
| `grain_scale` | Texture scale. |
| `grain_zoom` | Texture zoom. |
| `grain_depth` | Texture strength. |
| `grain_depth_jitter` | Texture strength variation. |
| `hue` | Hue by pressure. |
| `saturation` | Saturation by pressure. |
| `lightness` | Lightness by pressure. |
| `second_color` | Second color by pressure. |
| `stamp_hue_jitter` | Hue variation. |
| `stamp_saturation_jitter` | Saturation variation. |
| `stamp_lightness_jitter` | Lightness variation. |
| `stamp_darkness_jitter` | Darkness variation. |
| `stamp_secondary_jitter` | Second color variation. |
| `pull` | Color pickup, when a rule changes it by pressure. |

## Rules for later changes

- All words of version 1 ship in one beta. After that beta a new word raises the recipe version, because an app that knows only version 1 would drop it on Update Default.
- The defaults of version 1 are frozen. A file leaves out every value that equals its default, so tuning a new brush never changes them.
- A backup lists changes to built-in brushes in `library`. An addition there that older apps would drop raises the pack version.
- A changed built-in brush keeps only its changes and takes the rest from the built-in brush of the app that opens it. Built-in brushes that have shipped and the named papers stay available.
- A shipped picture keeps its asset name, its bytes and so its checksum, which saved brushes name. A changed picture gets a new asset name, and the old file stays.
