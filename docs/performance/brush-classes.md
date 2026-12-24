# Brush classes

[Performance targets](../PERFORMANCE_TARGETS.md)

The class decides a brush's guaranteed size.

- **Measurements decide the class** where they exist. The 1000 px Apple and
  Windows runs split the dry presets cleanly into a fast group and a slow group.
- **Otherwise the execution path decides it** (see [Brushes](../internals/brushes.md)).

| Class | Guaranteed size | What puts a brush here | Brushes (preset id) |
| --- | --- | --- | --- |
| Simple | Low: 1024 px (goal 2048 px); mid: 1536 px; top: 2048 px | Dry deposit from one tip, with at most paper grain, edge roughness or pooling. No canvas sampling. | G-Pen (1), Monoline (44), Rough G-Pen (28), Calligraphy Pen (29), Antique Pen (30), Realistic Pen (31), Wet Ink (32), Pencil (2), Pointy Pencil (25), Shading Pencil (26), Charcoal (27), Crayon (43), Chalk (6), Eraser (3), Block Eraser (141), Airbrush (5); the Selection Brush and mask painting with a simple preset |
| Complex | 1024 px | Heavier per-contact work: several textures, bristle fibres with depletion, scatter envelopes, the ordered Multiply path, or measured cost in the slow group | Marker (7), Blotty Pen (33), Realistic Brushed Ink (34), Pastel Block (17), Paintbrush (4), Textured Flat (15), Dry Scumble (16), Transparent Glaze (18), Multiply Glaze (14), Dual Texture (9), Spray (8), Kneaded Eraser (142), Scrape (144), Torn Paper (145), Paper Towel (146), Spot Healing Brush (42) |
| Very complex | 512 px | Samples the canvas or keeps paint state: wet reservoirs and mixing, watercolour transport, smudge and blender backtraces, Liquify maps and reconstruction. Cost grows with the sampled area, not just the footprint. | Opaque Gouache (19), Round Watercolor (20), Broad Wash (71), Detail Round (67), Wet Watercolor (21), Flat Watercolor (70), Glaze (68), Dry Brush (76), Rigger (73), Clear Water (69), Lifting Brush (75), Filbert (72), Charger (74), Loaded Oil (22), Palette Knife (23), Wet Round (11), Natural Blender (24), Smudge (10), Soft Blender (45), Blur (46), Sharpen (60), Blending Knife (56), Grainy Blender (48), Texture-Keeping Blender (61), Hue Blender (62), Wet Blender (57), Color Mixer (58), Mixing Brush (59), Bristle Blender (47), Painterly Blender (50), Crystal Blender (51), Marbling (52), Comb Blender (53), Scatter Blender (49), Dither Blender (55), Blending Stump (65), Tissue (66), Chamois (143), Liquify Push (12), Liquify Twirl Clockwise (36), Liquify Twirl Counterclockwise (13), Liquify Pinch (37), Liquify Expand (38), Liquify Crystals (39), Liquify Edge (63), Liquify Reconstruct (64), Clone Stamp (40), Healing Brush (41) |

**Notes on specific presets:**

- **Kneaded Eraser**, **Scrape**, **Torn Paper** and **Paper Towel** widen with
  tilt, so at the same Size they redraw more of the screen than an upright round tip.
- **Marker** is mechanically simple, but on every measured GPU it runs with the
  complex group.
- **Wet Ink** does not sample the canvas despite its name.
- **Blending Knife** and **Natural Blender** are elongated tips: Size sets the
  short side, so at 512 px the Knife's blade is 512 × 2048 px and the Natural
  Blender's 512 × 800 px, four and 1.6 times a round tip's area.
- **Healing Brush** paints the Clone Stamp's copy while the pen is down, and
  **Spot Healing Brush** only a tint with stroke-start page copies; both heal
  once, at pen-up, which the class does not cover.
- **Default sizes above the class guarantee:**
  - Liquify Twirl (620 px), Palette Knife (560 px), and Liquify Pinch and
    Expand (520 px).
  - Their defaults must also meet the target, or be reduced to 512 px.
- **Eraser mode** keeps the class of the preset it erases with.
- **Mask painting** evaluates only a preset's footprint, so it is never very
  complex.
