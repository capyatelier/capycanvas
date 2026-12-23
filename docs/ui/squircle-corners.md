# Squircle corners

[Workspace and UI](README.md) · [Shared UI](shared-ui.md) ·
[Toolbar components](toolbar-components.md)

The drawing interface rounds corners with superellipses (|x|^n + |y|^n = 1
within each corner box) instead of circular arcs. Capy Canvas sets one app-wide
corner curve, `CAPY_CORNER_CURVE` (`n = 3`, defined in `layer-render` and
re-exported by `layer-ui`), while `ctk`'s default curve stays `n = 4`.
`CornerCurve` in `display-geometry` (re-exported by `ctk-scene`) owns both the
exact CPU curve math and the degree-5 polynomial WGSL helper snippet injected
into `ctk-render`'s UI shaders and `layer-render-wgpu`'s backdrop blur shader,
so drawing, glass, hit testing, popups, concave panel joins (baked at build time
by `layer-render/build.rs`), and the phone brush rail all follow the same
exponent from `CtkApp::corner_curve()`. A superellipse corner stays flat for
longer and turns more tightly than a circle of the same radius, keeping the
shared 18px/13px radius numbers softer without changing layout.

## Radii

Apple reads the shared surface and control radii through the stateless toolbar
metrics query. The same query supplies layer edge insets and divider geometry;
divider lines grow across their allocated slot with the shared end insets.

- **Tiles** use half their shorter side: square tiles become full squircles and
  labeled tiles become squircle capsules. Title-bar tools, readouts and
  document tabs follow the same rule with the header tile; menu labels, the
  workspace switcher, the clock and status bubbles use half their own height.
  Menu labels and the compact workspace pill inset their 26px inner controls by
  `(height - 26) / 2` (5/11/17px on 36/48/60px title bars) so their ends stay
  concentric with the outer pill.
- **Standalone toolbars** use their tile radius, so end tiles fill the toolbar
  ends exactly. `layer_ui::tile_corner_radius` is the one tile radius rule;
  `TileStyle::corner_radius` applies it to a panel's `tile_style`, and the
  kit's `TileButton` applies it to every toolbar, title-bar and phone grid
  tile. Toolbars inside a tabbed group inset tiles by 4px and
  use the tile radius + 4 (22/31/40px) on corners beside tiles while
  keeping `SURFACE_RADIUS` (18px) under the tab strip; column-drawer toolbars
  use the tile radius + 4 on all four corners. Multi-lane toolbars wider
  than their tile grid spread cross-axis slack into the gaps between lanes so
  end tiles meet the padding edge; single-lane toolbars stay centred. Horizontal
  tool options inset 26px controls from their ends by `(lane - 26) / 2`
  (5/14/23px) so capsules stay concentric inside Medium and Large toolbars. A
  slider's brush preview uses its toolbar's tile radius; its tile-sized bookmark
  button fills the top-end corner.
- **Surfaces** (panels, tab tops, collapsed columns, the title-bar editor and
  notices) use `SURFACE_RADIUS`, 18px or half a small tile. Every drawer opened
  from a toolbar or title-bar tile (`DrawerPlacement::tile_scale`) scales with
  `k = opener tile height / 36`: list rows match the opener tile's height and
  corner radius (`tile / 2`: 18/27/36px toolbar, 18/24/30px title bar; taller
  preview/card rows keep their height and take the same radius; Layers rows
  stay full width and square, at least 40px tall), padding is
  `(8 * k).round()` (8/12/16px; 8/11/13px title bar), and the drawer corner is
  `row_radius + padding` (26/39/52px; 26/35/43px title bar). Phone slide-up
  sheets share the 48px phone tile's 35px outer corner (or larger to follow
  hardware screen corners) and single 11px padding, while scaling rows,
  controls and headers at the Medium phone drawer scale for Brushes, the brush
  editor, Tool settings, Color, Palettes, Sizes, Layers, Properties,
  Filters/Adjustments, Select and Command search (`PhoneSheetScale`).
  Display panels and column-rail drawers stay unscaled. Floating dialogs (the
  brush editor, settings, pickers, alerts and canvas panels) take the Medium
  drawer corner, 39px (`DrawerScale::dialog()`); command search takes the Small
  drawer's 26px corner, rows and padding. The floating brush editor, Brushes, Pen
  pressure and Pen tilt are drawers on `DrawerScale::floating_panel`: Medium,
  or Small tiles (26px corners) when the window's shorter side is under 720px.
- **Panel controls** (buttons, entries, dropdowns, segmented choices and list
  highlights) use the shared 13px control radius. Compact panel content has one
  8px inset; the control radius is independent of that inset. Controls 26px tall
  or shorter become capsules.
- **Concave joins** (tab feet, drawer bridges and expanded-panel joins) keep
  their sizes and use inverted squircle curves.
- Layer and mask thumbnails use full squircles on every host. Their editing target
  has a 3px border in the resolved accent color, replacing the faint idle edge.
  It sits 2px inside and 1px outside the 30px tile, giving 32px outer bounds
  and covering 1px of the preview. The hit area stays fixed. Type badges sit
  inside the preview corners. Selection changes fade and shrink the outline
  over 200ms with cubic-bezier(.25, .46, .45, .94), the timing of the
  GTK stylesheet the ctk app replaced. The outline interpolates color, width and offset from a
  transparent, 0px outline 4px outside the tile; the 1px base edge remains
  visible. The system's reduced-motion setting skips the transition. Timing
  belongs to the ctk motion tokens.
- Checkboxes, slider thumbs and other small details
  keep their former visual rounding with squircle corners.

A drawer's source tile squares only the corners facing its drawer and keeps
its selected blue; an unselected source turns panel grey. Its container
flattens facing corners within `SURFACE_RADIUS` of the tile
(`DrawerPlacement::source_corners`), so a padded container's larger rounding
never clips the square join. A closing drawer keeps these joins while its body
and connector shrink; they round again only once the drawer is removed.
Open collapsed columns publish corner geometry for their sidebar and ordinary
panel groups. The ctk app uses the per-corner radii and receiving-panel geometry
described in [stacked columns](stacked-columns.md), including partial curves and
continuous connections with inverted curves at panel gaps. A connected tab bar
keeps its own upper outline, with panel-colored fill behind its rounded corners.

Panel-tab hover keeps the existing 18-unit upper corners. Shared
`TabPresentation.hover_bottom` publishes the left and right lower radii:

| Neighbour on that side | Lower hover corner |
| --- | --- |
| Active tab | Convex 6-unit corner, following the active tab's concave foot. |
| Inactive tab | Concave 6-unit foot extending into the neighbouring slot. |
| End of the tab strip | Straight edge. |

Negative radii denote concave feet, positive radii denote convex corners, and
zero denotes a straight edge. Selected tabs publish zero hover radii and keep
their active silhouette. Strip viewports clip hover feet at scrolled edges.
These rules apply to docked, floating and drawer tabs and update with selection,
reordering and membership. Hover remains below the active silhouette and uses
one 8% text-color fill, including its feet.

## Scope

Squircles cover the workspace: the title bar, toolbars, panels, tabs, drawers,
collapsed columns, status notices, the brush-size preview and the controls
inside them. ctk draws settings, dialogs, menus, tooltips and popovers too, as
`ShapeKind::Squircle` surfaces from the same radius tokens.

The Capy button icon choices in settings are tiles: full squircles like the
Capy button itself.

True circles stay round: color swatches and wheel buttons, wheel markers,
dials, radio indicators, gradient stops, circular range knobs, native
window controls and the window outline, which follows the desktop's circular
window corner. They use `ShapeKind::Circle`.

## Corner fit

A circle with `CornerCurve::circle_fit()` of a superellipse's radius contains
that corner; the two meet at 45° (`(1 - 2^(-1/n)) / (1 - 2^(-1/2))`).
`layer_ui::LEGACY_CSS_CORNER_FIT` (`0.54`, the `n = 4` factor) stays as the
conversion constant for legacy CSS-derived radii so every control keeps its
radius number. The ctk renderer's squircle shader keeps every painted pixel
inside the fitted circle for its curve, which renderer tests check at each
display scale in both themes.

Open drawers publish their source bounds and direction, and panel groups,
collapsed columns and drawer bodies square the same corners as
`DrawerPlacement::source_corners`.

## Checks

- ctk: `cargo test --locked -p display-geometry --lib` checks the generated
  polynomial against exact `CornerCurve` math across `n = 2..=4`.
  `cargo test --locked -p ctk-render --lib squircle_corners_match_superellipse_and_corner_fit`
  and `polynomial_corner_curve_renders_n4_and_n275_and_keeps_circles_unchanged`
  check the corner formula, shaders, and fit at each scale in both themes.
  `cargo test --locked -p layer-ui --lib tab_hover_bottom_corners_follow_selection_and_membership`
  covers the tab hover feet, and
  `cargo test --locked -p layer-ui-kit --lib thumbnail_editing_outline_is_3px_accent_inset_neg2_and_independent_of_row_selection`
  the layer thumbnail outline.
