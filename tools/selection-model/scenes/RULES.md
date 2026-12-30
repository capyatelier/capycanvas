# Rules for the starter paintings

74 objects in the three starter paintings, seven strokes each at fixed places. The strokes
are numbered from 0: two small dabs, a medium dab, two small short strokes, a medium short
stroke, and one long natural stroke. The brush radius is 8 or 20 page pixels whatever the
size of the object, and smaller only where it would not fit.

A stroke passes when it selects at least 90 % of the object (75–80 % of busy ones, 60 % of
hair-thin ones) and at most 8 % of its size in places that must not be selected.

The goal:

1. Every object passes with the long stroke.
2. At least 85 % of all strokes pass, and no object passes fewer than four of seven.
3. Every stroke is right after at most two more strokes on what is wrong.
4. No object passes fewer strokes than the magic wand.

`known-misses.json` lists the strokes that miss today. The test in
`crates/layer-render-wgpu/tests/selection_scenes.rs` fails on every other miss. Remove a
stroke from the list once it passes. Adding one needs the project owner's approval.

The paintings are never trained on, and no training picture, network or rule is chosen by
these results.

## Outlines

The outlines follow the painted edge. Poles and the thinnest legs may be selected or not.
In Architectonic the black tip all but divides two of the cream grounds, so each side is an
object of its own, and the other side may come along or not.
