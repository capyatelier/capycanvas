# Vector editing roadmap

[Developer guide](README.md) · [Vector layers](../ui/vector-layers.md) · [Vector layers research](../history/vector-layers-research.md)

Vector work has two milestones. Phase 1 lets a painter coming from Fresco or
Clip Studio ink, trim, select, recolor and reshape vector lines without
hunting for the tools. Phase 2 lets someone coming from Illustrator, Inkscape
or Affinity open an SVG, edit its paths precisely and deliver a production
file. Phase 1 is delivered; this page lists what remains. The research records
are design history, not a current inventory: resume items against current
code.

## Delivered

[Vector layers](../ui/vector-layers.md) describes the current behavior:
- pressure ink with G-Pen and Monoline, snap to shape, and Figure and Path
  shapes that stay editable;
- the three eraser modes, with Erase up to intersection following the pen tip;
- Fill and gap closing on vector layers;
- path selection from Transform and the Operation tile, the canvas bars for
  selected paths and points, and Edit points;
- recoloring and resizing the selection from the color panel and Size slider;
- path commands, Simplify, sharp rendering past 100% zoom and SVG export.

## Remaining from Phase 1

| Item | What it adds |
| --- | --- |
| Snap to shape on paint layers | Snapping a held stroke on a paint layer, re-stroked with the current brush. |
| Textured vector brushes | Pencils, markers and calligraphy pens on vector layers: a brush-path item kind rendered by the stamp engine ([design](../history/vector-layers-research.md#79-foundation-for-later-work)). |
| Line cleanup | Thicken and thin by brushing over lines, pinch, and redrawing part of a line, as Clip Studio's Correct line tool does. |
| Vector workspace | A fourth built-in workspace with Pen, Eraser, Fill, Select paths and Shapes up front. Sketch and Paint already reach every vector tool, so add it only if painters ask. |
| Tier qualification | Sharp zoom and the crowded-path rows on the reference tablets, recorded in the [tier tables](../PERFORMANCE_TARGETS.md). |

The default vector eraser mode is still open. Erase touched part is the
default; Erase up to intersection is the feature painters praise most in Clip
Studio and Fresco.

## Phase 2: production SVG editing

The test for each item: someone coming from Illustrator, Inkscape or Affinity
can open a logo or icon, fix its paths precisely and export a file that a
browser, a print shop or a cutter accepts. Each item builds on Phase 1's tools,
so a painter can learn it one step at a time.

| Stage | Scope | Where it lives |
| --- | --- | --- |
| Organize | Groups, Group and Ungroup, entering a group, Select behind, picking paths on any visible vector layer | Layers rows expand into a vector layer's items, with the same rows, drag handles and menus as layers. Double-click enters a group; a breadcrumb on the canvas bar and Escape leave it |
| Open | SVG open and paste into paths, groups and solid paints, keeping IDs, names, titles and descriptions | File › Open and paste. Content Capy can't edit stays a locked item that renders and exports unchanged, with a notice naming it |
| Construct | Unite, Subtract, Intersect, Exclude, Divide, Shape Builder, Outline stroke, Offset path; Symmetric points, Line or Curve segments, numeric point positions, Average and Join ends | A Combine menu on the paths canvas bar and Edit › Path; Shape Builder as a Select paths variant; point options in Edit points' Tool Options and canvas bar |
| Place | Transform panel with reference point, X, Y, W, H, angle and units; Align and Distribute; snapping to nodes, bounds, guides and grid; an Illustrator keymap | Properties › Transform, Edit › Arrange, the Snap control |
| Paint | Dashes, arrowheads, the Width tool, linear and radial gradients with on-canvas handles, item and group opacity and blend, clips and masks, images inside vector layers | Properties for paint and stroke; Make and Release clip or mask on the canvas bar; File › Place |
| Deliver | Export presets (Web, Icon, Print and cut) with size, viewBox, text, image, precision and ID options; page units and viewBox; Trace image | The export dialog; Document properties; Trace image in the layer and image menus |

Text is its own epic, saved as the [text format](text-format-spec.md) sets out. It joins Phase 2 at point text, text on a path and Type
to outlines, which production SVG needs.

**Kept but not editable in Phase 2.** Symbols and `use`, markers beyond the
fixed arrowheads, patterns, non-scaling strokes, nested `svg`, `paint-order`,
filters, mesh gradients, animation, scripts, foreign elements and other
editors' private data open, render where Capy can render them, and export
unchanged.

**Later.** Symbol editing, pattern creation, several artboards, paragraph and
vertical text, photo and centerline tracing, curvature and spline pens, a full
Appearance panel with several fills and strokes, PDF, and saving edits back
into the opened SVG's own markup.

**Out of scope.** Live path effects, filter authoring, mesh authoring,
generative tools, animation and scripting, print separations and machine
toolpaths.

## Format rules

New item kinds, properties and paints follow the
[vector records](../reference/capy-package.md#vector-records) contract: kind
and tag numbers are appended, older readers get a layer fallback image, and
released fixtures stay frozen. Settle the group rules in the
[extension research](../history/object-content-extensions-research.md#42-group-properties)
before groups ship, because changing them later changes how saved drawings
look. Phase 2 export rewrites the SVG from the drawing, as Illustrator and
Affinity do.
