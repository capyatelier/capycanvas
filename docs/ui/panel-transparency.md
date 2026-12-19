# Panel transparency

[Workspace and UI](README.md) · [Theme colors](theme-colors.md)

**Appearance → Panel transparency** offers Off, Low, Medium (the default) and
High. It is a shared setting (`Settings::transparency`) presented on every client. The
other levels show a blurred copy of the artwork behind panels, tab strips,
drawers, their connectors, title-bar controls, the floating windows
([brush editor](brush-settings.md), [pen pressure](pen-pressure.md) and
[pen tilt](pen-tilt.md)), the [command bar](command-search.md) and menus
(context menus, dropdowns, submenus, action-bar More, zoom, phone and mounted
settings-bar `...` menus). The [canvas action bar](canvas-action-bar.md)
is a glass surface in the panel layer on every client that presents it, and it
keeps its glass in Zen. Controls inside panels, such as inputs, lists and
sliders, stay opaque. Tooltips stay separate opaque surfaces.

Off keeps the opaque theme. Title-bar controls, the zoom readout and the Zen
button are opaque too.
At Off every `GlassPalette` color equals its opaque role, so every client applies the
glass colors in every mode and gate only the blur.

Each option is drawn as a circle. Off is a solid disc. The other levels are
glass discs over a faint checkerboard with a soft highlight. The tint uses the
level's real alpha, so more of the checkerboard shows at higher levels. The
preference row publishes each level's light and dark alpha
(`ChoicePresentation::Circles`).

## Why the presenter draws the blur

An operating-system material over the continuously presenting canvas surface
would re-blur in the compositor every canvas frame, with system tints instead of
the calibrated palette. Instead, clients draw translucent fills and publish each
fill's bounds and corner radii. The shared `ViewportPresenter` blurs its own
artwork beneath them:

- ctk: a surface drawn with `glass` records its body in the scene.
  `classify_glass_into` in `ctk-render` turns each body into a mask for the
  presenter, with squircle, circular, path or arc shapes, whether the surface
  is still, moving or elevated. A body drawn under opacity blurs only as
  strongly as it is drawn, so fading glass fades its blur too. Where a body
  covers interface drawn before it, the ctk compositor erases that interface
  beneath the body. When a floating or dragged panel, a drawer, a floating
  window, the command bar or a menu (`GlassMode::ElevatedBlur`) has earlier
  interface within blur reach, `ctk-render` splits the interface into a base
  chrome texture and up to three elevated chrome textures; the presenter blurs
  the ordered lower stack (artwork, lower glass, base chrome and any earlier
  elevated layers) at padded quarter resolution with mirrored edges and draws
  each elevated overlay over its own coverage. Menus draw in window coordinates
  and reserve the topmost of the three elevated layers through fade-out, even
  over open canvas or gallery chrome without artwork; on overflow a dragged
  panel shares the drawer layer.
- Drawer and column connectors add their rectangle and concave feet from the
  shared `DrawerConnection::glass` geometry.

The presenter renders the artwork again at quarter resolution, with a camera of
four times the pixel footprint, into a dual-Kawase pyramid down to 1/8 at every
level. The last upsample writes the finished quarter-resolution blur straight
into a cache, over the glass interiors only. Stopping at quarter resolution
rather than half removes the most expensive pass and a copy; a Kawase offset
of 3.4 keeps the blur's earlier width. It draws the glass in its own pass, above the
cursor and color picker and below Navigator overviews, which are neither blurred
nor used as blur input. Each region's fully covered interior (the cross of a
5×5 grid through its corners) takes one texture tap, and the viewport skips
those pixels. Corner blocks and the antialiased outline are drawn with the
region's superellipse or concave coverage. Title-bar glass is drawn whole by
that pass, which sets its body as described under Colors.
The HDR color bubble uses one shared mask combining its
circle and lower intensity arc at equal edge clearance. Its blur strength
applies once across the whole plate, including while the bubble fades during painting.

## Colors

`GlassPalette` (in `layer-ui`) solves every translucent fill so that, composited
over the base color, it reproduces today's opaque color. The glass therefore
looks unchanged over an empty canvas, and only artwork behind it shows through.

    fill = (target − (1 − α) · under) / α

- Panel bodies, drawers, connectors and open tiles that don't set their own
  body (below) use the level's surface alpha.
- Inactive tab strips and toolbars with an open drawer use a lower alpha, so they
  are fainter than the active panel over artwork. They stay darker over the base.
- The selected tab and its feet use the panel body's glass, so the active tab
  and its content read as one surface over any backdrop. An open
  tile on a toolbar uses `α = 1 − (1 − α_panel) / (1 − α_strip)` over the
  strip. That matches the panel only while the required fill stays within the
  color range, which light Medium and High exceed.
- Selected tools, layers and workspaces are translucent fills over their parent
  surface.
- Dark themes use about two thirds of the light theme's transparency at each
  level.
- Title-bar pills, round window controls, the Zen button, the workspace
  switcher, the floating tool settings and canvas action bars, tool bubbles
  other than layers, the selected drawing tab, docked panel groups and toolbars
  (bodies, tab strips, hovered and selected tabs) and collapsed columns set
  their own body from the blurred artwork behind them (`GlassContrast`), so
  their text stays readable over any artwork:
  - Each pixel keeps the backdrop's hue. Its OKLab lightness moves just far
    enough from the text's to keep the level's gap: light .21, .32 and .44
    for High, Medium and Low, dark .26, .32 and .40.
  - Each pixel keeps the backdrop's chroma for its lightness, fading it by
    half as much again as the glass darkens it, raising it at most one and
    a half times as the glass lightens it, and fading to grey once the
    lightness moves 0.6. Colors ease off from four fifths of the way to the
    edge of sRGB and stop at .95 of it, so the strongest never flatten
    against it.
  - Hover steps a title-bar control's whole body toward the text by a fixed
    amount that gives the hover color over the base. The switcher well rests
    at the panel color over the base in dark themes and lighter than the base by
    the tab bar's amount in light themes; over paper it drops that step and the
    panel's chroma cut. One direction holds for the whole control: it
    takes the other when its own would pass the .32 floor or the color range at
    any of up to 16 × 8 probes of the blurred artwork under it. Each pixel then
    clamps its own step to that floor and range, so a dip between probes keeps
    the floor without reversing the step.
  - Panel bodies, selected tabs and their feet, tab strips and hovered panel
    tabs step by the fixed amount that lands on their color over the base,
    always in that direction, so they take no probes and repaint only the
    damaged part.
  - Panel bodies and selected tabs stay within .10, .06 and .02 of their
    color's lightness for High, Medium and Low. Dark glass keeps at most .50,
    .35 and .16 of that chroma; light glass keeps one and a half times as
    much, up to all of it. Tab strips and hovered tabs show more: .20, .14
    and .08 on the side away from the panel, and .80, .65 and .40 of the
    chroma on dark glass. Panels stop .04 short of white and black, so
    bright color behind them stays tinted.
  - Hovered and selected panel tabs each stay at least as far from their tab
    strip as over the base at every lightness behind them, through a floor
    and a cap on each.
  - The final blur pass also writes the bodies of the three unprobed rules
    covering the most glass, and glass samples them like the blur. Other
    rules compute theirs per pixel.
  - The strip stops inside a selected tab that is flush with its end, and the
    tab and its feet reach one unit into the body and each other, so their
    soft edges never meet. A selected tab scrolled narrower than the strip's
    corner shows the strip there.
  - Without a canvas behind them they show the base color, tab strips show the
    tab bar color, panel bodies show the panel color, and the switcher, the
    floating bars, toolbars docked at an edge's start, center or end and tool
    bubbles other than layers show the panel color in dark themes and the tab
    bar color in light themes.
  - When a drawing opens, its panels fade in as glass over one picture of the
    drawing at its final place, so they look the same once the canvas replaces
    it. The fade waits until the glass shaders are ready.
- Drawers and floating panels, which also blur the panels beneath them, drawer
  bridges, panels while dragged, the layers bubble, the command bar, notices and
  menus (including the phone menu) keep plain glass. Menus apply plain
  `PanelElevated` tint and shadow once and check 4.5:1 enabled text contrast
  over black and white across themes, levels and highlights, strengthening
  shortcuts and labels and raising opacity or using solid contrasting colors if
  HDR or custom palettes exceed that bound.
- The zoom readout and window control discs off the title-bar glass are filled
  with the base color, so they stay invisible over the canvas surround in
  every level. Their per-level alpha is tuned separately from the panels':
  - Dark alphas match the panel's perceived visibility. That is the mean
    OKLab-lightness deviation from what lies behind, over one third white paper
    and two thirds grey artwork tones.
  - Light alphas are the best compromise between two targets: look like the
    active panel over white paper, and like an inactive tab strip over dark
    grey. The compromise minimizes the summed squared OKLab difference. Low
    and Medium weight the white-paper target twice as much, so those chips stay
    as close to the panels on white as High's.
  - Tests re-derive both calibrations from the table.
- The selected drawing tab uses the panel body's glass. Other selected states
  (header and workspace selection, selected tools and layers) keep at least
  60% of their opaque OKLab color difference from
  their parent over white paper and over dark grey. Their alpha rises where
  needed. Some cases cannot reach 60% at any alpha, so they use the best
  achievable.
- Drop shadows are cut away beneath drawer and column connectors, so a
  translucent bridge matches the surfaces it joins.

The per-level alphas are in `Transparency::alphas` in
[`glass.rs`](../../crates/layer-ui/src/glass.rs).

Selection fills follow the accent, so a system accent can change their alpha.

Channels outside 0–255 are clamped. Light themes with a darker base therefore
look slightly darker at High than the opaque theme.

## Cost

The blur is cached. Its input is the composite repaint plus selection paint;
cursor, picker and overviews do not affect it. When that damage lies within the
blur reach of cached glass, only the glass within reach of the damage is
recomputed, from its own reach of artwork. New regions and regions that move
beyond a 96-pixel slack recompute whole regions. While only the camera moves,
the glass samples its cached blur through the camera change, so it moves and
zooms with the canvas, and recomputes it every fourth frame or as soon as a
panel would sample beyond it; blur recomputed mid-gesture keeps a 48-pixel slack
for that. The first still frame recomputes the exact blur. A new document,
proofing, HDR or a camera change that rebinds the display cache recomputes at
once. While a brush stroke or canvas handle drag is in progress
(`UiSession::hold_canvas_backdrop`), artwork damage leaves the cached blur in
place; the first frame after release refreshes the glass it reached. A stroke that
begins just after a gesture keeps the moved blur until it ends. Idle views
present nothing.

A floating panel or drawer over other panels allocates its elevated chrome
textures and presenter `BackdropBlur` lazily and evicts both after 8 idle frames
or 150 ms at rest with no split. At rest it re-blurs only when artwork, lower
glass, or lower chrome within its blur reach changes; dragging an elevated panel
over stationary base chrome produces no base damage and reuses the cached
lower-stack blur. Menu hover and scroll damage only the menu's reserved
elevated layer, reusing lower chrome snapshots and cached blur while the lower
stack within blur reach is unchanged. While a split
is active, edits to docked chrome still redraw the base layer incrementally by
buffer-age damage.

Cached and moved glass cost no more than the plain viewport, because their
interiors replace viewport pixels. Stopping the blur at quarter resolution and
moving the cached blur between refreshes keep pan and pinch on tile-based
tablet GPUs at the frame rate of Off. Current measurements are in the tier
tables, such as [low tier](../performance/low-tier.md).

## Known limitations

- Tooltips stay separate opaque surfaces. Menus draw in the window, so desktop
  menus clamp within window bounds instead of overflowing outside it.
- Glass over artwork being painted or transformed refreshes when the contact
  ends.
- During a pan or pinch the blur is recomputed every fourth frame and moved
  with the canvas in between, so artwork sliding beneath a panel, and the blur
  size while zooming, trail by up to three frames. At the window edges the
  moved blur repeats its outermost pixels for up to 48 pixels.
- The blur reach is in device pixels, so on a 2× display it covers half the
  distance it does at 1×. Scaling it to logical pixels would roughly double the
  refreshed area and add pen latency on tablets.
- Apple drawer shadows are cut beneath connectors and their opening tiles so
  the title-bar bridge stays continuous; beneath other
  translucent source surfaces shadows can darken them by about one level.
- The Transparency setting alone decides panel glass. Capy doesn't follow
  Reduce Transparency on macOS and iPadOS or Windows Transparency effects;
  Off is the opaque mode.

## Validation

```bash
cargo test --locked -p layer-ui glass
cargo test --locked --release -p layer-render-wgpu backdrop_blur -- --test-threads=1
cargo test --locked --release -p layer-render-wgpu backdrop_blur_cost -- --ignored --nocapture
```
