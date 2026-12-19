# Compact toolbar edges

[Workspace UI](README.md) · [Toolbar components](toolbar-components.md) ·
[Drag convention](drag-and-reorder.md)

Drag a toolbar's handle close to the start, center, or end of an edge to dock
it at its natural length. The visible toolbar reaching an edge activates a
compact target; the grip need not reach the screen edge. The target has a
minimum pointer reach of 24 logical pixels and a short section around each
anchor. Each target is 192 logical pixels long (clamped to one third of a short
edge so regions never overlap). Its preview remains a 24px strip. The top edge begins below the title
bar. Farther from the edge, the existing full-width/full-height targets remain
available farther inward from the visible toolbar. The short target is shaded
while dragging. Native footer insets do not block the bottom target. Existing
sidebar/tab insertion surfaces retain priority: while the pointer is over a
panel group other than a standalone toolbar, that group's tab and body targets
apply even when the visible toolbar reaches an edge. Content panels and tab
groups keep their existing docking rules.

Dropping at a compact toolbar's leading or trailing end adds an independent
toolbar to that region. Each toolbar keeps its own handle and identity. The
whole stack aligns together, with the standard workspace gap between bars.
Three regions on the same edge share one strip of workspace space. They keep
their preferred lengths until they would overlap; small windows compress and
wrap them through the ordinary toolbar allocator. Compact regions do not have
stretch/resize dividers.

Before wrapping a Medium or Large toolbar, a compact region presents it one or
two sizes smaller (Large, Medium, Small) until it fits one lane. The context
menu, saved layout, floating and full-edge placements keep the configured size.
While resolving an edge, Rust steps every wrapping toolbar down together and
repeats until each fits or is Small, so the result depends only on the layout
and viewport and never alternates between sizes. Small and labeled styles are
unchanged; a Small toolbar still wraps on a very short edge. `TileLayout`
publishes the presented `tile_style`, icon size, radius and label metrics with
the tile bounds. Hosts draw docked, expanded and drawer toolbars from that
geometry, so resizing, rotation and divider drags restyle tiles during
layout-only updates. An affected strip rebuilds once, inside the
allocation that crossed a threshold, so the first frame at the new size already
shows the new tiles.

Compact toolbars draw the workspace switcher's surface: its glass, its
high-contrast border and no drop shadow. Toolbars in full edges, columns or
floating freely keep the panel surface.

Sketch's default places size and opacity in the centered left region.
Dragging the handle to the centered right target moves the same toolbar there.
Saved layouts keep their toolbar placement until Restore Starting Layout.

`DockBand.alignment` is optional in saved layouts. A compact region contains
standalone toolbar nodes joined along the edge axis. They use the normal dock
identity, detach, validation, and workspace history paths. Rust owns target
selection, stacking order, alignment, sizing and layout publication. Every client
uses its existing handles and drag capture.
