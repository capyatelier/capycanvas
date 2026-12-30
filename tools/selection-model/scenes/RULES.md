# Rules for the starter paintings

74 objects in the three starter paintings, seven strokes each at fixed places. The strokes
are numbered from 0: two small dabs, a medium dab, two small short strokes, a medium short
stroke, and one long natural stroke. The brush radius is 8 or 20 page pixels whatever the
size of the object, and smaller only where it would not fit. When an outline is
corrected, `check.py` draws a stroke again, with the same seed, if less than half of it still
lies on the object.

A stroke finds the object when it selects at least 90 % of it (75–80 % of busy ones, 60 % of
hair-thin ones) and at most 8 % of its size in places that must not be selected.
Everything outside the outline is such a place. Only where an object runs on into its neighbors,
as a fir does into the row of firs or a cloud into the next cloud, `avoid` names the places.

It passes when nothing is left out either. At least half of every named part must be selected,
such as a traveler's sticks or a deer's legs. In objects that need 90 %, no spot as large as
1 % of the object may be missing.

The goal:

1. Every object passes with the long stroke.
2. At least 85 % of all strokes pass, and no object passes fewer than four of seven.
3. Every stroke is right after at most two more strokes on what is wrong.
4. No object passes fewer strokes than the magic wand.

`known-misses.json` lists the strokes that don't find the object today, and
`known-missing-parts.json` those that find it but leave something out. The test in
`crates/layer-render-wgpu/tests/selection_scenes.rs` fails on every other miss. Remove a
stroke from its list once it passes. Adding one needs the project owner's approval.

The paintings are never trained on, and no training picture, network or rule is chosen by
these results.

## Outlines

The outlines follow the painted edge. They were traced by hand, by color or with SAM 2.1, never
with this app's own network, and checked by eye. Where a cloud, a cliff or the sky has no edge
of its own, the outline covers only a piece that surely belongs.

In Architectonic the black tip all but divides two of the cream grounds, so each side is an
object of its own, and the other side may come along or not. The same goes for the black
background of the still life, which the strings and the cabbage divide.
