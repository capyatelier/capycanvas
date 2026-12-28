//! Content drawers: tool semantics and placement are shared; hosts only measure
//! panel bodies and animate the returned rectangles. No dock widgets are moved.
use crate::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileAnchor {
    pub panel: Panel,
    pub tile: u32,
}

/// Visible, clipped tile bounds measured by a host inside a column drawer.
/// Transient geometry only; the core validates ownership and chooses placement.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DrawerTileMeasurement {
    pub column: u32,
    pub anchor: TileAnchor,
    pub bounds: Bounds,
}

/// Presented column drawer bounds, including its header and clipped body.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnDrawerMeasurement {
    pub group: u32,
    pub bounds: Bounds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum PhoneDrawerAnchor {
    Sheet,
    Tool(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DrawerAnchor {
    Phone { anchor: PhoneDrawerAnchor },
    Header {
        id: u32,
    },
    Tile {
        panel: Panel,
        tile: u32,
    },
    Column {
        column: u32,
        group: u32,
        origin: Panel,
    },
    Button {
        bounds: [i32; 4],
    },
    QuickMenu {
        menu: u32,
    },
}
impl DrawerAnchor {
    pub fn button(bounds: Bounds) -> Self {
        Self::Button { bounds: [bounds.x, bounds.y, bounds.width, bounds.height].map(|side| side.round() as i32) }
    }
    pub fn tile(self) -> Option<TileAnchor> {
        match self {
            Self::Tile { panel, tile } => Some(TileAnchor { panel, tile }),
            _ => None,
        }
    }
}
impl From<TileAnchor> for DrawerAnchor {
    fn from(a: TileAnchor) -> Self {
        Self::Tile {
            panel: a.panel,
            tile: a.tile,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DrawerTabs {
    pub group: u32,
    pub panels: Vec<Panel>,
    pub active: Panel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DrawerDismissal {
    OutsideContact,
    Explicit,
}

pub const SELECT_DRAWER_WIDTH: f32 = 224.0;
const BUTTON_DRAWER_HEIGHT: f32 = 560.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhoneSheetScale { Plain, List, Controls }

impl PhoneSheetScale {
    pub fn drawer_scale(self) -> Option<DrawerScale> {
        (self != Self::Plain).then(PhoneLayout::drawer_scale)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DrawerPicker {
    Brush { family: crate::BrushSetFamily },
    FillAndShape,
    Select,
    Filters,
    Fonts,
}

impl DrawerPicker {
    pub const fn is_single_column(self) -> bool {
        matches!(self, Self::Select)
    }

    pub const fn is_tool_picker(self) -> bool {
        matches!(self, Self::FillAndShape | Self::Select | Self::Filters | Self::Fonts)
    }
    pub const fn adds(self) -> bool {
        matches!(self, Self::Brush { .. } | Self::Fonts)
    }

    pub const fn has_search(self) -> bool {
        !self.is_single_column()
    }

    pub const fn search_hint(self) -> MessageId {
        match self {
            Self::Brush { .. } => MessageId::BRUSH_LIBRARY_SEARCH,
            Self::Fonts => MessageId::FONTS_SEARCH,
            Self::FillAndShape | Self::Select | Self::Filters => MessageId::WORKSPACE_PICKER_SEARCH_HINT,
        }
    }

    pub const fn settings_bar_clearance(self, fixed_settings: bool, phone: bool) -> f32 {
        match self {
            Self::Filters => {
                crate::CANVAS_BAR_MARGIN
                    + crate::max_two_row_settings_bar_height(phone)
                    - crate::TWO_ROW_OUTER_PADDING
                    + WORKSPACE_SPACING
            }
            Self::FillAndShape | Self::Select if fixed_settings => {
                crate::CANVAS_BAR_MARGIN + TILE_SIZE + WORKSPACE_SPACING
            }
            _ => 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ContentDrawer {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picker: Option<DrawerPicker>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer_properties: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_set: Option<ToolSetView>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sets_column: bool,
    pub anchor: DrawerAnchor,
    /// Each column contains vertically stacked, undecorated panel bodies.
    pub columns: Vec<Vec<Panel>>,
    pub dismissal: DrawerDismissal,
    pub tabs: Option<DrawerTabs>,
    /// Small tool families use their measured height beside the opening tile.
    pub compact: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quick_menu: Option<QuickMenuDrawer>,
}

pub const FLOATING_PANEL_MEDIUM_MIN_SIDE: f32 = 720.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawerScale(f32);

impl DrawerScale {
    pub const ONE: Self = Self(1.0);

    pub fn from_factor(k: f32) -> Self {
        Self(if k.is_finite() { k.max(1.0) } else { 1.0 })
    }

    pub fn from_tile_height(tile_height: f32) -> Self {
        Self::from_factor(tile_height / TILE_SIZE)
    }

    pub fn dialog() -> Self {
        Self::from_tile_height(TileStyle::Medium.size()[1])
    }

    pub fn floating_panel(viewport: [f32; 2]) -> Self {
        let tile = if viewport[0].min(viewport[1]) < FLOATING_PANEL_MEDIUM_MIN_SIDE { TileStyle::Small } else { TileStyle::Medium };
        Self::from_tile_height(tile.size()[1])
    }

    pub const fn factor(self) -> f32 {
        self.0
    }

    pub fn tile_height(self) -> f32 {
        (TILE_SIZE * self.0).round()
    }

    pub fn corner_radius(self) -> f32 {
        self.row_radius() + self.padding()
    }

    pub fn padding(self) -> f32 {
        (8.0 * self.0).round()
    }

    pub fn row_radius(self) -> f32 {
        (self.tile_height() * 0.5).round()
    }

    pub fn row_height(self) -> f32 {
        self.tile_height()
    }

    pub fn brush_preview_height(self) -> f32 {
        (54.0 * self.0).round()
    }

    pub fn icon_size(self) -> f32 {
        (16.0 * self.0).round()
    }

    pub fn header_height(self) -> f32 {
        self.tile_height() + 12.0
    }

    pub fn header_button_visual(self) -> f32 {
        (self.icon_size() + 16.0).min(self.tile_height()).max(32.0)
    }

    pub fn header_button_hit(self) -> f32 {
        self.header_button_visual().max(44.0)
    }

    pub fn brush_sidebar_width(self) -> f32 {
        crate::BRUSH_SETTINGS_SIDEBAR_WIDTH + (self.icon_size() - 16.0) + 5.0 * (self.padding() - 8.0)
    }

    pub fn brush_dialog_height(self) -> f32 {
        (crate::BRUSH_SETTINGS_HEIGHT * self.0).round()
    }

    pub fn brush_drawer_width(self) -> f32 {
        crate::BRUSH_SETTINGS_WIDTH
            + (self.brush_sidebar_width() - crate::BRUSH_SETTINGS_SIDEBAR_WIDTH)
            + 2.0 * (self.padding() - 8.0)
    }

    pub fn select_drawer_width(self) -> f32 {
        SELECT_DRAWER_WIDTH + (self.icon_size() - 16.0) + 3.0 * (self.padding() - 8.0)
    }

    pub fn layer_row_height(self) -> f32 {
        let base = crate::PANEL_CONTROL_METRICS.layer_unit_height + 2.0 * crate::PANEL_CONTROL_METRICS.compound_spacing;
        self.row_height().max(base)
    }

    pub fn layer_thumb_size(self) -> f32 {
        (30.0 * self.0).round()
    }

    pub fn layer_edge_inset(self) -> f32 {
        (crate::LAYER_EDGE_INSET * self.0).round()
    }

    pub fn layer_action_button(self) -> f32 {
        (crate::PANEL_CONTROL_METRICS.control_height * self.0).round()
    }

    pub fn layer_gap_xs(self) -> f32 {
        (crate::PANEL_CONTROL_METRICS.compound_spacing * self.0).round()
    }

    pub fn layer_gap_md(self) -> f32 {
        (crate::PANEL_CONTROL_METRICS.group_spacing * self.0).round()
    }

    pub fn layer_lock_icon(self) -> f32 {
        (12.0 * self.0).round()
    }

    pub fn layer_depth_step(self) -> f32 {
        (8.0 * self.0).round()
    }

    pub fn layer_depth_max(self) -> f32 {
        (24.0 * self.0).round()
    }

    pub fn layer_mask_link_width(self) -> f32 {
        (10.0 * self.0).round()
    }

    pub fn layer_disclosure_footer_height(self) -> f32 {
        (crate::PropertyDisclosure::HEIGHT * self.0).round() + 1.0
    }

    pub fn layers_drawer_width(self) -> f32 {
        let base = crate::PANEL_MIN_WIDTH + crate::TILE_SIZE + crate::TILE_GAP;
        let m = crate::PANEL_CONTROL_METRICS;
        let thumb_delta = self.layer_thumb_size() - 30.0;
        let xs_delta = self.layer_gap_xs() - m.compound_spacing;
        base
            + 2.0 * (self.layer_edge_inset() - crate::LAYER_EDGE_INSET)
            + 2.0 * (self.layer_action_button() - m.control_height)
            + 3.0 * thumb_delta
            + (self.layer_depth_max() - 24.0)
            + (self.layer_mask_link_width() - 10.0)
            + (self.layer_lock_icon() - 12.0)
            + (self.icon_size() - 16.0)
            + 9.0 * xs_delta
            + (self.layer_gap_md() - m.group_spacing)
    }

    pub fn fit_layers_width(self, available_width: f32) -> Self {
        if available_width >= self.layers_drawer_width() || self.0 <= 1.0 {
            return self;
        }
        let base = Self::from_factor(1.0);
        if available_width <= base.layers_drawer_width() {
            return base;
        }
        let (mut lo, mut hi) = (1.0_f32, self.0);
        for _ in 0..12 {
            let mid = (lo + hi) * 0.5;
            if Self::from_factor(mid).layers_drawer_width() <= available_width {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Self::from_factor(lo)
    }

    pub fn color_wheel_target(self) -> f32 {
        240.0 * self.0
    }

    pub fn color_drawer_width(self) -> f32 {
        crate::ColorPanelLayout::stage_for_wheel(self.color_wheel_target())
            .map_or(crate::PANEL_MIN_WIDTH, |stage| stage.ceil() + 2.0 * self.padding())
    }

    pub fn palettes_drawer_width(self) -> f32 {
        let base = ContentDrawer::color_width();
        let cols = crate::PaletteGridLayout::new((base - 2.0 * crate::PANEL_CONTENT_INSET).round() as i32).columns as f32;
        let tile_delta = (self.palette_tile_size() - crate::PaletteGridLayout::TILE) as f32;
        let gap_delta = (self.palette_gap() - crate::PaletteGridLayout::GAP) as f32;
        base + cols * tile_delta + (cols - 1.0) * gap_delta + 2.0 * (self.padding() - crate::PANEL_CONTENT_INSET)
    }

    pub fn palette_tile_size(self) -> i32 {
        (crate::PaletteGridLayout::TILE as f32 * self.0).round() as i32
    }

    pub fn palette_gap(self) -> i32 {
        (crate::PaletteGridLayout::GAP as f32 * self.0).round().max(1.0) as i32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DrawerColorLayout {
    pub wheel_width: f32,
    pub body_height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawerColorMetrics {
    pub panel_inset: f32,
    pub spacing_sm: f32,
    pub spacing_md: f32,
    pub separator: f32,
    pub control_height: f32,
    pub body_line_height: f32,
    pub caption_height: f32,
    pub palette_tile_inset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawerColorBudget {
    pub hdr: bool,
    pub palette_cells: usize,
    pub palette_history_expanded: bool,
    pub extra_fixed_height: f32,
    pub metrics: DrawerColorMetrics,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DrawerPlacement {
    pub bounds: Bounds,
    pub anchor: Bounds,
    pub direction: Edge,
    /// Column bounds are local to the drawer; scroll overflow within each one.
    pub columns: Vec<Bounds>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub tab_presentations: Vec<TabPresentation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tile_scale: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corner_radius: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<DrawerColorLayout>,
}

#[derive(Deserialize)]
pub struct DrawerFrameQuery {
    pub viewport: Option<[f32; 2]>,
    pub column: Option<u32>,
    pub heights: Vec<f32>,
    pub progress: f32,
    pub from: Option<DrawerPlacement>,
    #[serde(default)]
    pub closing: bool,
    pub color: Option<DrawerColorMeasure>,
    pub menu: Option<DrawerMenuMeasurement>,
}
#[derive(Clone, Copy, Deserialize)]
pub struct DrawerColorMeasure { pub fixed_height: f32, pub hdr: bool }
#[derive(Deserialize)]
pub struct DrawerMenuMeasurement { pub width: f32, pub height: f32, pub row_height: f32 }
#[derive(Serialize)]
pub struct DrawerFrame { pub connection: Option<DrawerConnection>, pub placement: DrawerPlacement, pub glass: Option<Bounds>, pub color_fit: Option<crate::ColorPanelFit> }
impl DrawerFrame {
    fn new(placement: DrawerPlacement, progress: f32, closing: bool, color_fit: Option<crate::ColorPanelFit>) -> Self {
        Self { connection: placement.connection(), glass: (progress >= 1. && !closing).then_some(placement.bounds), placement, color_fit }
    }
}

impl<R: layer_render::CanvasRenderer> crate::UiSession<R> {
    fn drawer_for_column(&self, column: Option<u32>) -> Option<&ContentDrawer> {
        match column {
            None => self.state().customization.drawer.as_ref(),
            Some(id) => self.state().customization.column_drawers.iter().find(|drawer|
                matches!(drawer.anchor, DrawerAnchor::Column { column, .. } if column == id)),
        }
    }
    pub fn drawer_frame_for(&self, query: DrawerFrameQuery) -> Option<DrawerFrame> {
        let viewport = query.viewport?;
        let drawer = self.drawer_for_column(query.column);
        let mut heights = query.heights;
        let color_fit = drawer.and_then(|drawer| {
            let color = query.color.as_ref()?;
            let column = drawer.columns.iter().position(|panels| panels.contains(&Panel::Color))?;
            self.state().customization.drawer_measure(drawer, &self.layout_resolve_input(), viewport)?
                .fit_color(&mut heights, column, color.fixed_height, color.hdr)
        });
        let end = if query.closing { query.from.as_ref().map(DrawerPlacement::closed) }
        else if query.column.is_none() && self.state().phone.menu {
            self.phone_layout().map(|phone| {
                let sheet = phone.sheet_layout(false);
                DrawerPlacement {
                    bounds: sheet.open,
                    anchor: Bounds::default(),
                    direction: sheet.edge,
                    columns: vec![Bounds { x: 0., y: 0., width: sheet.open.width, height: sheet.open.height }],
                    tab_presentations: Vec::new(),
                    tile_scale: None,
                    corner_radius: None,
                    color: None,
                }
            })
        } else {
            drawer.and_then(|drawer| self.state().customization.drawer_placement(drawer, &self.layout_resolve_input(), viewport, &heights))
        }?;
        let from = query.from.unwrap_or_else(|| end.closed());
        let placement = end.interpolate_from(&from, query.progress);
        Some(DrawerFrame::new(placement, query.progress, query.closing, color_fit))
    }
    pub fn drawer_measurement(&self, viewport: [f32; 2], column: Option<u32>, tiles: Vec<DrawerTileMeasurement>) -> Result<serde_json::Value, String> {
        use serde_json::json;
        let state = self.state();
        let drawer = self.drawer_for_column(column);
        let mut value = match drawer {
            Some(drawer) => self.layout_resolve_input().drawer_geometry(viewport, &json!({
                "model":drawer,"column_drawers":state.customization.column_drawers,"tiles":tiles,"toolbars":true,
            }).to_string())?,
            None => json!({"measure":null,"toolbars":[],"minimums":[]}),
        };
        value["scrolls_together"] = json!(drawer.is_some_and(ContentDrawer::scrolls_together));
        value["minimums"] = drawer.map(|drawer| json!(drawer.columns.iter().map(|panels| panels.iter()
            .map(|panel| drawer.body_minimum_height(*panel)).collect::<Vec<_>>()).collect::<Vec<_>>())).unwrap_or_else(|| json!([]));
        value["content_sized"] = drawer.map(|drawer| json!(drawer.columns.iter().map(|panels| panels.iter()
            .map(|panel| drawer.body_fits_content(*panel)).collect::<Vec<_>>()).collect::<Vec<_>>())).unwrap_or_else(|| json!([]));
        Ok(value)
    }
    pub fn layer_drawer_sizing(&self, viewport: [f32; 2], column: Option<u32>, measurement: crate::PanelScrollMeasurement, properties_height: f32) -> Result<serde_json::Value, String> {
        let state = self.state();
        state.customization.layer_drawer_sizing(self.drawer_for_column(column), &self.layout_resolve_input(), viewport,
            measurement, state.layer_tools.presented_rows(&state.layers), properties_height)
    }
}

#[derive(Serialize)]
pub struct DrawerToolbar {
    #[serde(flatten)]
    pub layout:TileLayout,
    pub content_height:f32,
}
impl DockLayout {
    pub fn drawer_toolbar(&self,panel:Panel,width:f32)->Result<DrawerToolbar,String> {
        if !width.is_finite()||width<=0. {return Err("Invalid drawer toolbar size".into());}
        let config=self.panel(panel)?;
        let layout=toolbar_tile_layout(width,toolbar_content_height(width,config.tiles(),config.tile_style),
            Axis::Vertical,config.tiles(),false,config.tile_style);
        let content_height=layout.tiles.iter().map(|bounds|bounds.y+bounds.height+TOOLBAR_PADDING).fold(0.,f32::max);
        Ok(DrawerToolbar {layout,content_height})
    }
    pub fn quick_menu_toolbar_height(&self, panel: Panel, width: f32) -> f32 {
        self.drawer_toolbar(panel, width)
            .map_or(72.0, |tb| if tb.layout.tiles.is_empty() { 72.0 } else { tb.content_height })
    }
}

pub fn drawer_frame(source: &str) -> Result<serde_json::Value, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        from: Option<DrawerPlacement>,
        to: Option<DrawerPlacement>,
        measure: Option<DrawerMeasure>,
        #[serde(default)]
        heights: Vec<f32>,
        layer: Option<Layer>,
        progress: f32,
        #[serde(default)]
        closing: bool,
        #[serde(default)]
        clip_contents: bool,
        pixel_scale: Option<f32>,
        color: Option<Color>,
    }
    #[derive(Deserialize)]
    struct Color { column: usize, fixed_height: f32, hdr: bool }
    #[derive(Deserialize)]
    struct Layer {measurement:crate::PanelScrollMeasurement,rows:usize,viewport_height:f32,properties_height:f32}
    let mut request: Request = serde_json::from_str(source).map_err(|error| error.to_string())?;
    if let Some(layer)=request.layer {
        return Ok(serde_json::json!({"sizes":crate::drawer_geometry::layer_sizes(request.measure.as_ref(),
            layer.measurement,layer.rows,layer.viewport_height,layer.properties_height)?}));
    }
    let color_fit = request.measure.as_ref().and_then(|measure| request.color.as_ref()
        .and_then(|color| measure.fit_color(&mut request.heights, color.column, color.fixed_height, color.hdr)));
    let to=request.to.or_else(||request.measure.as_ref().and_then(|measure|measure.placement(&request.heights)))
        .ok_or("Missing drawer geometry")?;
    let from = request.from.unwrap_or_else(|| to.closed());
    let end = if request.closing { to.closed() } else { to };
    let mut placement = end.interpolate_from(&from, request.progress);
    if !request.clip_contents {
        for (column, start) in placement.columns.iter_mut().zip(&from.columns) {
            *column = column.interpolate_from(*start, request.progress);
        }
    }
    if let Some(scale)=request.pixel_scale {
        if !scale.is_finite() || scale<=0. {return Err("Invalid drawer pixel scale".into());}
        placement=placement.snapped(scale);
    }
    Ok(serde_json::json!(DrawerFrame::new(placement, request.progress, request.closing, color_fit)))
}

/// A tab-like bridge between the tile and drawer. The affine transform maps
/// normalized (along-tile, toward-drawer) coordinates into connection-local
/// coordinates; hosts can draw the same rectangle and two concave quarter arcs.
/// Flush attachments place the shoulders inside the source strip, leaving no
/// canvas gap between the tab and body.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DrawerConnection {
    pub bounds: Bounds,
    pub transform: [f32; 6],
    pub length: f32,
    pub depth: f32,
    pub radii: [f32; 2],
    /// NW, NE, SE, SW: the body corner is joined, not exposed.
    pub square_corners: [bool; 4],
}
impl DrawerConnection {
    pub fn glass(&self) -> Vec<([f32; 4], [f32; 4])> {
        let [xx, yx, xy, yy, x, y] = self.transform;
        let map = |u: f32, v: f32| [xx * u + xy * v + x + self.bounds.x, yx * u + yy * v + y + self.bounds.y];
        let square = |u0: f32, v0: f32, u1: f32, v1: f32| {
            let points = [map(u0, v0), map(u1, v0), map(u1, v1), map(u0, v1)];
            let min = [0, 1].map(|i| points.iter().map(|p| p[i]).fold(f32::INFINITY, f32::min));
            let max = [0, 1].map(|i| points.iter().map(|p| p[i]).fold(f32::NEG_INFINITY, f32::max));
            [min[0], min[1], max[0] - min[0], max[1] - min[1]]
        };
        let corner = |center: [f32; 2], bounds: [f32; 4]| match (
            (center[0] - bounds[0]).abs() < 0.5,
            (center[1] - bounds[1]).abs() < 0.5,
        ) {
            (true, true) => 0, (false, true) => 1, (false, false) => 2, (true, false) => 3,
        };
        let [length, depth] = [self.length, self.depth];
        if length > 0. && depth > 0. && self.radii.into_iter().all(|r| r <= 0. || r == depth) {
            let bounds = square(-self.radii[0], 0., length + self.radii[1], depth);
            let mut radii = [0.; 4];
            for (edge, r, direction) in [(0., self.radii[0], -1.), (length, self.radii[1], 1.)] {
                if r > 0. { radii[corner(map(edge + direction * r, depth - r), bounds)] = -r; }
            }
            return vec![(bounds, radii)];
        }
        let mut shapes = Vec::new();
        if length > 0. && depth > 0. { shapes.push((square(0., 0., length, depth), [0.; 4])); }
        for (edge, r, direction) in [(0., self.radii[0], -1.), (length, self.radii[1], 1.)] {
            if r <= 0. {
                continue;
            }
            let far = edge + direction * r;
            let bounds = square(edge.min(far), depth - r, edge.max(far), depth);
            let center = map(far, depth - r);
            let mut radii = [0.; 4];
            radii[corner(center, bounds)] = -r;
            shapes.push((bounds, radii));
        }
        shapes
    }
}
fn opening_edge(docked: Option<Edge>, axis: Axis, anchor: Bounds, available: Bounds, viewport: [f32; 2]) -> Edge {
    match docked {
        Some(Edge::Top) => Edge::Bottom,
        Some(Edge::Bottom) => Edge::Top,
        Some(Edge::Left) => Edge::Right,
        Some(Edge::Right) => Edge::Left,
        None if axis == Axis::Horizontal => {
            if anchor.y + anchor.height * 0.5 < available.y + available.height * 0.5 { Edge::Bottom } else { Edge::Top }
        }
        None => if anchor.x + anchor.width * 0.5 < viewport[0] * 0.5 { Edge::Right } else { Edge::Left },
    }
}

impl DockLayout {
    pub fn toolbar_menu_anchor(&self, target: crate::ContextTarget, at: Bounds, resolved: &crate::ResolvedLayout) -> Option<(Bounds, Edge)> {
        use crate::ContextTarget as C;
        let group = match target {
            C::Ribbon { panel } | C::Tile { panel, .. } => self.panel_group(panel)?,
            C::ToolVariants { anchor } => self.panel_group(anchor.tile()?.panel)?,
            C::Group { group } => group,
            _ => return None,
        };
        let toolbar = resolved.groups.iter().find(|g| g.id == group && g.tiles.is_some() && !g.tabs_visible)?;
        let bar = toolbar.bounds;
        let edge = opening_edge(self.group_edge(group), toolbar.axis, bar, resolved.work_area, resolved.viewport);
        Some((match edge {
            Edge::Top | Edge::Bottom => Bounds { y: bar.y, height: bar.height, ..at },
            Edge::Left | Edge::Right => Bounds { x: bar.x, width: bar.width, ..at },
        }, edge))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawerSource {
    pub anchor: Bounds,
    pub direction: Edge,
}

impl DrawerSource {
    /// Ancestor clipping must not round off a tile's connected corners.
    /// Only flatten container corners whose rounding reaches the originating tile.
    pub fn corners(&self, container: Bounds) -> [bool; 4] {
        let a = self.anchor;
        let b = container;
        let reach = (a.width.min(a.height) * 0.5).max(SURFACE_RADIUS);
        let [reach_x, reach_y] = match self.direction {
            Edge::Top | Edge::Bottom => [reach, TOOLBAR_PADDING + 0.5],
            Edge::Left | Edge::Right => [TOOLBAR_PADDING + 0.5, reach],
        };
        let facing = match self.direction {
            Edge::Top => [true, true, false, false],
            Edge::Right => [false, true, true, false],
            Edge::Bottom => [false, false, true, true],
            Edge::Left => [true, false, false, true],
        };
        let corners = [
            [b.x, b.y],
            [b.x + b.width, b.y],
            [b.x + b.width, b.y + b.height],
            [b.x, b.y + b.height],
        ];
        std::array::from_fn(|i| {
            facing[i]
                && corners[i][0] >= a.x - reach_x
                && corners[i][0] <= a.x + a.width + reach_x
                && corners[i][1] >= a.y - reach_y
                && corners[i][1] <= a.y + a.height + reach_y
        })
    }
}

impl DrawerPlacement {
    pub fn scale(&self) -> Option<DrawerScale> {
        self.tile_scale.map(DrawerScale::from_factor)
    }
    pub fn corner_radius(&self) -> f32 {
        self.corner_radius
            .or_else(|| self.scale().map(DrawerScale::corner_radius))
            .unwrap_or(SURFACE_RADIUS)
    }
    pub fn snapped(mut self, scale: f32) -> Self {
        let snap = |b: Bounds| b.snapped(scale);
        let origin=self.bounds;self.bounds=snap(origin);self.anchor=snap(self.anchor);
        for column in &mut self.columns {
            let b=snap(Bounds {x:origin.x+column.x,y:origin.y+column.y,..*column});
            *column=Bounds {x:b.x-self.bounds.x,y:b.y-self.bounds.y,..b};
        }
        self
    }
    pub fn source_corners(&self, container: Bounds) -> [bool; 4] {
        DrawerSource { anchor: self.anchor, direction: self.direction }.corners(container)
    }
    pub fn connection(&self) -> Option<DrawerConnection> {
        if self.bounds.width <= 0. || self.bounds.height <= 0. { return None; }
        let a = self.anchor;
        let b = self.bounds;
        let vertical = matches!(self.direction, Edge::Top | Edge::Bottom);
        let (start, end, body_start, body_end) = if vertical {
            (
                a.x.max(b.x),
                (a.x + a.width).min(b.x + b.width),
                b.x,
                b.x + b.width,
            )
        } else {
            (
                a.y.max(b.y),
                (a.y + a.height).min(b.y + b.height),
                b.y,
                b.y + b.height,
            )
        };
        let (mut near, far, corners) = match self.direction {
            Edge::Bottom => (a.y + a.height, b.y, [0, 1]),
            Edge::Top => (b.y + b.height, a.y, [3, 2]),
            Edge::Right => (a.x + a.width, b.x, [0, 3]),
            Edge::Left => (b.x + b.width, a.x, [1, 2]),
        };
        let mut depth = far - near;
        let attached = depth.abs() < 0.01;
        if attached {
            depth = WORKSPACE_SPACING.min(if vertical { a.height } else { a.width });
            if matches!(self.direction, Edge::Bottom | Edge::Right) {
                near -= depth;
            }
        }
        let length = end - start;
        if depth <= 0.0 || length <= 0.0 {
            return None;
        }
        let corner_radius = self.corner_radius().min(b.width.min(b.height) * 0.5);
        let distances = [start - body_start, body_end - end];
        let radii = distances.map(|d| {
            (d - if attached { 0.0 } else { corner_radius }).clamp(0.0, WORKSPACE_SPACING.min(depth))
        });
        let mut square_corners = [false; 4];
        for (corner, distance) in corners.into_iter().zip(distances) {
            square_corners[corner] = attached || distance < corner_radius;
        }
        Some(DrawerConnection {
            bounds: if vertical {
                Bounds {
                    x: start - radii[0],
                    y: near,
                    width: length + radii[0] + radii[1],
                    height: depth,
                }
            } else {
                Bounds {
                    x: near,
                    y: start - radii[0],
                    width: depth,
                    height: length + radii[0] + radii[1],
                }
            },
            transform: match self.direction {
                Edge::Bottom => [1.0, 0.0, 0.0, 1.0, radii[0], 0.0],
                Edge::Top => [1.0, 0.0, 0.0, -1.0, radii[0], depth],
                Edge::Right => [0.0, 1.0, 1.0, 0.0, 0.0, radii[0]],
                Edge::Left => [0.0, 1.0, -1.0, 0.0, depth, radii[0]],
            },
            length,
            depth,
            radii,
            square_corners,
        })
    }
    pub fn interpolate_from(&self, from: &Self, progress: f32) -> Self {
        Self {
            bounds: self.bounds.interpolate_from(from.bounds, progress),
            ..self.clone()
        }
    }
    pub fn closed_bounds(&self) -> Bounds {
        let a = self.anchor;
        match self.direction {
            Edge::Bottom => Bounds {
                y: a.y + a.height + WORKSPACE_SPACING,
                height: 0.0,
                ..a
            },
            Edge::Top => Bounds {
                y: a.y - WORKSPACE_SPACING,
                height: 0.0,
                ..a
            },
            Edge::Right => Bounds {
                x: a.x + a.width + WORKSPACE_SPACING,
                width: 0.0,
                ..a
            },
            Edge::Left => Bounds {
                x: a.x - WORKSPACE_SPACING,
                width: 0.0,
                ..a
            },
        }
    }
    pub fn closed(&self) -> Self {
        Self { bounds: self.closed_bounds(), ..self.clone() }
    }
}

impl ResolvedLayout {
    pub(crate) fn tile_at(&self, layout: &DockLayout, point: [f32; 2]) -> Option<TileAnchor> {
        let group = self
            .groups
            .iter()
            .rev()
            .find(|g| g.bounds.contains(point[0], point[1]))?;
        let local = [
            point[0] - group.bounds.x,
            point[1]
                - group.bounds.y
                - if group.tabs_visible {
                    TAB_BAR_HEIGHT
                } else {
                    0.0
                },
        ];
        let config = layout.panel(group.active).ok()?;
        group
            .tiles
            .as_ref()?
            .tiles
            .iter()
            .zip(config.tiles())
            .find_map(|(bounds, tile)| {
                bounds.contains(local[0], local[1]).then_some(TileAnchor {
                    panel: group.active,
                    tile: tile.id,
                })
            })
    }
}

impl ToolbarControl {
    pub(crate) fn sketch_brush_family(self) -> Option<crate::BrushSetFamily> {
        match self {
            Self::Command { command: CommandId::DrawingBrush }
            | Self::ToolSlot { slot: ToolSlotId::Drawing | ToolSlotId::Paint } => Some(crate::BrushSetFamily::Drawing),
            Self::Command { command: CommandId::Sculpt }
            | Self::ToolSlot { slot: ToolSlotId::Blend | ToolSlotId::PhotoRetouch | ToolSlotId::Retouch | ToolSlotId::Healing } => Some(crate::BrushSetFamily::Sculpt),
            Self::Command { command: CommandId::Eraser } => Some(crate::BrushSetFamily::Eraser),
            Self::Command { command } => command.paint_tool().and_then(crate::BrushSetFamily::of_tool),
            _ => None,
        }
    }
    pub(crate) fn drawer_picker_in(self, fixed_settings: bool) -> Option<DrawerPicker> {
        match self {
            Self::Command { command: CommandId::DrawingBrush } => Some(DrawerPicker::Brush { family: crate::BrushSetFamily::Drawing }),
            Self::Command { command: CommandId::Sculpt } => Some(DrawerPicker::Brush { family: crate::BrushSetFamily::Sculpt }),
            Self::Panel { panel: Panel::Adjustments } => Some(DrawerPicker::Filters),
            _ if fixed_settings => self.sketch_picker(),
            _ => None,
        }
    }
    pub(crate) fn drawer_brush_family_in(self, fixed_settings: bool) -> Option<crate::BrushSetFamily> {
        match self.drawer_picker_in(fixed_settings) { Some(DrawerPicker::Brush { family }) => Some(family), _ => None }
    }
    pub(crate) fn has_drawer_in(self, fixed_settings: bool) -> bool {
        self.drawer_picker_in(fixed_settings).is_some() || self.drawer_columns_in(fixed_settings).is_some()
    }
    pub(crate) fn switches_drawer_in(self, fixed_settings: bool) -> bool {
        !self.is_component() && self.has_drawer_in(fixed_settings)
    }
    #[cfg(test)]
    pub(crate) fn has_drawer(self) -> bool {
        self.has_drawer_in(false)
    }
    pub(crate) fn drawer_columns_in(self, fixed_settings: bool) -> Option<Vec<Vec<Panel>>> {
        if fixed_settings && matches!(self, Self::Command { command: CommandId::ScaleRotate }) {
            return None;
        }
        self.drawer_columns()
    }
    pub(crate) fn drawer_columns(self) -> Option<Vec<Vec<Panel>>> {
        match self {
            Self::ToolSlot { slot: ToolSlotId::Fill | ToolSlotId::Bucket }
            | Self::Command { command: CommandId::Fill | CommandId::LassoFill | CommandId::EncloseFill | CommandId::PaintUnfilled } => Some(vec![vec![Panel::Tools], vec![Panel::ToolSettings]]),
            Self::ToolSlot {..} => Some(vec![vec![Panel::Brushes],vec![Panel::ToolSettings]]),
            Self::ColorPicker => Some(vec![vec![Panel::ToolSettings]]),
            Self::Command { command: CommandId::Select | CommandId::SelectionBrush | CommandId::TonalSelect | CommandId::Lasso | CommandId::AutoSelect | CommandId::RectangleSelect | CommandId::EllipseSelect | CommandId::PolygonSelect | CommandId::ColorSelect } => Some(vec![vec![Panel::Tools], vec![Panel::ToolSettings]]),
            Self::Command { command: CommandId::Crop } => Some(vec![vec![Panel::ToolSettings]]),
            Self::Command { command: CommandId::Eraser } => Some(vec![vec![Panel::Tools], vec![Panel::ToolSettings]]),
            Self::Command { command }
                if command.paint_tool().is_some()
                    || matches!(
                        command,
                        CommandId::ScaleRotate
                            | CommandId::Move
                            | CommandId::EditPoints
                            | CommandId::CorrectLine
                            | CommandId::Text
                            | CommandId::Balloon
                            | CommandId::Hand
                            | CommandId::Eyedropper
                            | CommandId::Gradient
                            | CommandId::Figure
                            | CommandId::Ruler
                    ) =>
            {
                Some(vec![vec![Panel::Brushes], vec![Panel::ToolSettings]])
            }
            Self::Brush { .. } | Self::BrushSet { .. } => Some(vec![vec![Panel::Brushes], vec![Panel::ToolSettings]]),
            Self::Color | Self::Panel {panel:Panel::Color} => Some(vec![vec![Panel::Color, Panel::Palettes]]),
            Self::BrushSizeSlider | Self::BrushStrengthSlider => Some(vec![vec![Panel::ToolSettings]]),
            Self::ToolOptions { .. } => Some(vec![vec![Panel::Brushes], vec![Panel::ToolSettings]]),
            Self::Panel { panel } => Some(vec![vec![panel]]),
            _ => None,
        }
    }
    pub(crate) fn selectable(self) -> bool {
        matches!(self, Self::ToolSlot { .. } | Self::Brush { .. } | Self::BrushSet { .. } | Self::Command { .. } | Self::ColorPicker)
    }
    pub(crate) fn picks_color(self) -> bool {
        matches!(self, Self::ColorPicker | Self::Command { command: CommandId::Eyedropper })
    }
}

impl ContentDrawer {
    pub const COLOR_WHEEL: f32 = 320.;
    fn color_width() -> f32 {
        crate::ColorPanelLayout::stage_for_wheel(Self::COLOR_WHEEL)
            .map_or(crate::PANEL_MIN_WIDTH, |stage| stage.ceil() + 2. * crate::PANEL_CONTENT_INSET)
    }
    pub(crate) fn column_width(panel: Panel, viewport_width: f32) -> f32 {
        match panel {
            Panel::Layers => crate::PANEL_MIN_WIDTH + crate::TILE_SIZE + crate::TILE_GAP,
            Panel::Color | Panel::Palettes => Self::color_width(),
            _ => panel.default_width(viewport_width),
        }
    }
    pub fn panels(&self) -> impl Iterator<Item = Panel> + '_ {
        self.columns.iter().flatten().copied().chain(self.layer_properties.map(|_| Panel::Properties))
    }
    pub fn page_panel(&self, panel: Panel) -> Panel {
        if panel == Panel::Layers && self.layer_properties == Some(true) { Panel::Properties } else { panel }
    }
    pub fn footer_height(&self) -> f32 {
        if self.layer_properties.is_some() { crate::LayerDrawerSizing::FOOTER_HEIGHT } else { 0. }
    }
    pub fn footer_height_for(&self, scale: Option<DrawerScale>) -> f32 {
        if self.layer_properties.is_some() {
            scale.map_or(crate::LayerDrawerSizing::FOOTER_HEIGHT, DrawerScale::layer_disclosure_footer_height)
        } else {
            0.0
        }
    }
    pub(crate) fn presented_columns_in(mut columns: Vec<Vec<Panel>>, fixed_settings: bool) -> Vec<Vec<Panel>> {
        if fixed_settings
            && columns.iter().flatten().any(|panel| *panel != Panel::ToolSettings)
        {
            for column in &mut columns {
                column.retain(|panel| *panel != Panel::ToolSettings);
            }
            columns.retain(|column| !column.is_empty());
        }
        columns
    }
    pub fn brush_family(&self) -> Option<crate::BrushSetFamily> {
        match self.picker { Some(DrawerPicker::Brush { family }) => Some(family), _ => None }
    }
    pub fn is_brush(&self) -> bool { self.brush_family().is_some() }
    pub fn is_picker(&self) -> bool { self.picker.is_some() }
    pub fn is_layers(&self) -> bool {
        self.columns.iter().flatten().any(|&panel| panel == Panel::Layers)
    }
    pub fn paired_color_column(&self) -> Option<usize> {
        self.columns.iter().position(|panels| panels.contains(&Panel::Color) && panels.contains(&Panel::Palettes))
    }
    pub fn is_color(&self) -> bool {
        self.columns.iter().flatten().any(|&panel| matches!(panel, Panel::Color | Panel::Palettes))
    }
    pub fn closes_on_selection(&self) -> bool {
        matches!(self.anchor, DrawerAnchor::Phone { .. })
            && (self.picker == Some(DrawerPicker::Filters)
                || self.columns.iter().flatten().any(|&panel| panel == Panel::Adjustments))
    }
    pub fn phone_scale(&self) -> PhoneSheetScale {
        let panels = || self.columns.iter().flatten();
        if panels().any(|&panel| matches!(panel, Panel::ToolSettings | Panel::Color | Panel::Palettes | Panel::Sizes | Panel::Properties | Panel::Layers)) {
            PhoneSheetScale::Controls
        } else if self.is_picker() || panels().any(|&panel| matches!(panel, Panel::Adjustments | Panel::FilterTypes)) {
            PhoneSheetScale::List
        } else {
            PhoneSheetScale::Plain
        }
    }
    pub fn tile_scale_in(&self, layout: &DockLayout, resolved: &ResolvedLayout) -> Option<DrawerScale> {
        match self.anchor {
            DrawerAnchor::Header { .. } => Some(DrawerScale::from_tile_height(layout.header.size.tile())),
            DrawerAnchor::Tile { panel, .. } => {
                let style = resolved
                    .groups
                    .iter()
                    .find(|g| g.active == panel)
                    .and_then(|g| g.tiles.as_ref())
                    .map(|t| t.tile_style)
                    .or_else(|| layout.panel(panel).ok().map(|p| p.tile_style))
                    .unwrap_or(TileStyle::Small);
                Some(DrawerScale::from_tile_height(style.size()[1]))
            }
            DrawerAnchor::Column { .. } | DrawerAnchor::Button { .. } | DrawerAnchor::QuickMenu { .. } => None,
            DrawerAnchor::Phone { .. } => self.phone_scale().drawer_scale(),
        }
    }
    pub fn tile_scale(&self, layout: &DockLayout, viewport: [f32; 2]) -> Option<DrawerScale> {
        self.tile_scale_in(layout, &layout.resolved(viewport))
    }
    #[cfg(test)]
    pub(crate) fn for_control(control: ToolbarControl, anchor: DrawerAnchor) -> Result<Self, String> {
        Self::for_control_in(control, anchor, false)
    }
    pub(crate) fn for_picker(picker: DrawerPicker, anchor: DrawerAnchor) -> Self {
        Self {
            picker: Some(picker),
            layer_properties: None,
            anchor,
            columns: Vec::new(),
            dismissal: DrawerDismissal::OutsideContact,
            tabs: None,
            compact: false,
            tool_set: None,
            sets_column: false,
            quick_menu: None,
        }
    }
    pub(crate) fn for_quick_menu(
        menu: &QuickMenu,
        active: Panel,
        origin: [f32; 2],
        top_left: Option<[f32; 2]>,
        tab_size: Option<[f32; 2]>,
        opened_by_keyboard: bool,
    ) -> Self {
        let panels: Vec<Panel> = menu.tabs.iter().map(QuickMenuTab::panel).collect();
        Self {
            picker: None,
            layer_properties: None,
            tool_set: None,
            sets_column: false,
            anchor: DrawerAnchor::QuickMenu { menu: menu.id },
            columns: vec![vec![active]],
            dismissal: DrawerDismissal::OutsideContact,
            tabs: (panels.len() > 1).then_some(DrawerTabs {
                group: crate::quick_menu_tab_group(menu.id),
                panels,
                active,
            }),
            compact: false,
            quick_menu: Some(QuickMenuDrawer { menu: menu.id, origin, top_left, tab_size, opened_by_keyboard }),
        }
    }
    pub(crate) fn for_control_in(control: ToolbarControl, anchor: DrawerAnchor, fixed_settings: bool) -> Result<Self, String> {
        if let Some(picker) = control.drawer_picker_in(fixed_settings) {
            return Ok(Self::for_picker(picker, anchor));
        }
        let columns = if matches!(anchor, DrawerAnchor::Phone { .. }) && matches!(control, ToolbarControl::Color | ToolbarControl::Panel { panel: Panel::Color }) {
            vec![vec![Panel::Color], vec![Panel::Palettes]]
        } else { control.drawer_columns_in(fixed_settings).ok_or("This item has no tool drawer")? };
        Ok(Self {
            picker: None,
            layer_properties: matches!(control, ToolbarControl::Panel {panel:Panel::Layers}).then_some(false),
            anchor,
            columns: Self::presented_columns_in(columns, fixed_settings && !control.picks_color()),
            dismissal: DrawerDismissal::OutsideContact,
            tabs: None, compact: false, tool_set: None, sets_column: false, quick_menu: None,
        })
    }
    pub(crate) fn for_header(layout: &DockLayout, id: u32) -> Result<Self, String> {
        let HeaderItem::Tool { control } = layout.header.entry(id)?.item else {
            return Err("This item has no tool drawer".into());
        };
        Self::for_control_in(control, DrawerAnchor::Header { id }, layout.fixed_settings())
    }
    pub(crate) fn for_tile(layout: &DockLayout, anchor: TileAnchor) -> Result<Self, String> {
        let control = layout
            .panel(anchor.panel)?
            .tiles()
            .iter()
            .find(|t| t.id == anchor.tile)
            .ok_or("The tool no longer exists")?
            .control;
        Self::for_control_in(control, anchor.into(), layout.fixed_settings())
    }

    pub(crate) fn for_column(
        layout: &DockLayout,
        group: u32,
        origin: Panel,
    ) -> Result<Self, String> {
        let column = layout
            .collapsed_column_for_group(group)
            .ok_or("The column is not collapsed")?;
        let panels = layout.group_panels(group)?;
        if !panels.contains(&origin) {
            return Err("The drawer's opening tab no longer exists".into());
        }
        let active = layout.active_panel(origin).unwrap();
        Ok(Self {
            picker: None,
            layer_properties: None,
            anchor: DrawerAnchor::Column {
                column,
                group,
                origin,
            },
            columns: vec![vec![active]],
            tabs: Some(DrawerTabs { group, panels: panels.to_vec(), active }),
            compact: false,
            tool_set: None,
            sets_column: false,
            quick_menu: None,
            dismissal: if layout.column_stack(column).auto_hide {
                DrawerDismissal::OutsideContact
            } else {
                DrawerDismissal::Explicit
            },
        })
    }
    pub(crate) fn configure_picker(&mut self, layout: &DockLayout) {
        let control = match self.anchor {
            DrawerAnchor::Header { id } => layout.header.entry(id).ok().and_then(|e| match e.item {
                HeaderItem::Tool { control } => Some(control), _ => None,
            }),
            DrawerAnchor::Tile { panel, tile } => layout.panel(panel).ok()
                .and_then(|p| p.tiles().iter().find(|t| t.id == tile)).map(|t| t.control),
            _ => None,
        };
        self.compact = control.is_some_and(ToolbarControl::picks_color);
        if self.compact {
            self.dismissal = DrawerDismissal::Explicit;
        }
    }
    pub fn scrolls_together(&self) -> bool {
        matches!(self.anchor, DrawerAnchor::Phone { .. }) && self.panels().any(|panel| panel == Panel::Color)
    }
    pub fn body_fits_content(&self, panel: Panel) -> bool {
        matches!(self.anchor, DrawerAnchor::Phone { .. }) && panel == Panel::Proof
    }
    pub fn body_minimum_height(&self, panel: Panel) -> f32 {
        self.body_minimum_height_for(panel, None)
    }
    pub fn body_minimum_height_for(&self, panel: Panel, scale: Option<DrawerScale>) -> f32 {
        match panel {
            Panel::Layers if self.layer_properties.is_none() => {
                let base = crate::PANEL_CONTROL_METRICS.drawer_layers_min_height + 2. * crate::PANEL_COMPOUND_SPACING;
                scale.map_or(base, |s| (base * s.factor()).round())
            }
            Panel::FilterTypes | Panel::Adjustments => {
                let base = crate::PANEL_CONTROL_METRICS.drawer_filters_min_height;
                scale.map_or(base, |s| (base * s.factor()).round())
            }
            _ => 0.,
        }
    }
    fn column_widths_scaled(&self, viewport_width: f32, scale: Option<DrawerScale>) -> Vec<f32> {
        if let Some(picker) = self.picker {
            let width = if picker.is_single_column() {
                scale.map_or(SELECT_DRAWER_WIDTH, DrawerScale::select_drawer_width)
            } else {
                scale.map_or(crate::BRUSH_SETTINGS_WIDTH, DrawerScale::brush_drawer_width)
            };
            return vec![width];
        }
        if self.compact {
            let k = scale.map_or(1.0, DrawerScale::factor);
            return self.columns.iter().map(|panels| {
                let base = if panels.contains(&Panel::ToolSettings) { 240. } else { 184. };
                (base * k).round()
            }).collect();
        }
        let has_color = self.columns.iter().flatten().any(|&p| p == Panel::Color);
        let width = |panel: &Panel| match (*panel, scale) {
            (Panel::Layers, Some(scale)) => scale.layers_drawer_width(),
            (Panel::Color, Some(scale)) => scale.color_drawer_width(),
            (Panel::Palettes, Some(scale)) => {
                if has_color {
                    scale.color_drawer_width()
                } else {
                    scale.palettes_drawer_width()
                }
            }
            (_, Some(scale)) => (Self::column_width(*panel, viewport_width) * scale.factor()).round(),
            (_, None) => Self::column_width(*panel, viewport_width),
        };
        if let Some(tabs) = &self.tabs {
            return vec![
                tabs.panels
                    .iter()
                    .map(width)
                    .fold(0., f32::max),
            ];
        }
        self.columns
            .iter()
            .map(|panels| panels.iter().map(width).fold(0.0, f32::max))
            .collect()
    }

    pub fn placement(
        &self,
        layout: &DockLayout,
        viewport: [f32; 2],
        heights: &[f32],
    ) -> Option<DrawerPlacement> {
        self.place(layout, viewport, heights, None)
    }

    pub fn phone_sets_split_widths(&self, available: f32) -> Option<[f32; 2]> {
        let is_sets = self.columns.len() == 2
            && self.columns[0]
                .iter()
                .any(|p| matches!(p, Panel::BrushSets | Panel::SculptSets | Panel::FilterTypes));
        if !is_sets {
            return None;
        }
        let sets_w = (available * 0.36)
            .round()
            .clamp(104.0, 144.0)
            .min((available - 1.0).max(1.0));
        let tools_w = (available - sets_w - 1.0).max(1.0);
        Some([sets_w, tools_w])
    }

    pub fn measure_in(&self, input: &crate::LayoutResolveInput<'_>, viewport: [f32; 2]) -> Option<DrawerMeasure> {
        let phone_state = input.phone_state();
        let safe_area = std::array::from_fn::<f32, 4, _>(|side| phone_state.insets[side].max(phone_state.safe_area[side]));
        self.measure_with_safe_area(input, viewport, None, input.phone_presentation(viewport), safe_area)
    }

    pub fn placed_column_widths(&self, input: &crate::LayoutResolveInput<'_>, viewport: [f32; 2]) -> Option<Vec<f32>> {
        Some(self.measure_in(input, viewport)?.column_widths())
    }

    pub fn placement_in(&self, input: &crate::LayoutResolveInput<'_>, viewport: [f32; 2], heights: &[f32], color: Option<&DrawerColorMeasure>) -> Option<DrawerPlacement> {
        let measure = self.measure_in(input, viewport)?;
        let mut heights = heights.to_vec();
        if let (Some(color), Some(column)) = (color, self.columns.iter().position(|panels| panels.contains(&Panel::Color))) {
            measure.fit_color(&mut heights, column, color.fixed_height, color.hdr);
        }
        measure.placement(&heights)
    }

    fn place(&self, layout: &DockLayout, viewport: [f32; 2], heights: &[f32], measured_tile: Option<Bounds>) -> Option<DrawerPlacement> {
        self.measure_with_safe_area(layout, viewport, measured_tile, None, [0.0; 4])?.placement(heights)
    }

    fn measure_with_safe_area(&self, layout: &DockLayout, viewport: [f32; 2], measured_tile: Option<Bounds>, phone: Option<crate::PhoneLayout>, safe_area: [f32; 4]) -> Option<DrawerMeasure> {
        if (self.columns.is_empty() && !self.is_picker()) || !viewport.into_iter().all(f32::is_finite)
            || viewport[0] <= 2.0 * WORKSPACE_SPACING || viewport[1] <= HEADER_HEIGHT + WORKSPACE_SPACING {
            return None;
        }
        if let DrawerAnchor::Phone { .. } = self.anchor {
            let phone = phone?;
            let sheet = phone.sheet_layout(false);
            let bounds = sheet.open;
            let available = bounds.width;
            if let Some(picker) = self.picker {
                let single = picker.is_single_column();
                let clearance = if picker == DrawerPicker::Filters {
                    picker.settings_bar_clearance(layout.fixed_settings(), true)
                } else {
                    0.0
                };
                let bounds = if clearance > 0.0 {
                    let max_bottom = (viewport[1] - clearance).max(bounds.y + 1.0);
                    let top_floor = if sheet.edge == Edge::Bottom {
                        (phone.grid.y + phone.grid.height + WORKSPACE_SPACING).min(max_bottom - 1.0)
                    } else {
                        bounds.y
                    };
                    let height = bounds.height.min((max_bottom - top_floor).max(1.0));
                    let y = if sheet.edge == Edge::Bottom { max_bottom - height } else { bounds.y };
                    Bounds { y, height, ..bounds }
                } else {
                    bounds
                };
                let widths = vec![available];
                let scale = PhoneLayout::drawer_scale();
                let placement = DrawerPlacement {
                    bounds,
                    anchor: Bounds::default(),
                    direction: sheet.edge,
                    columns: vec![Bounds { x: 0., y: 0., width: available, height: bounds.height }],
                    tab_presentations: Vec::new(),
                    tile_scale: Some(scale.factor()),
                    corner_radius: Some(scale.corner_radius()),
                    color: None,
                };
                return Some(DrawerMeasure {
                    placement,
                    available: phone.clear_area,
                    viewport_height: viewport[1],
                    options: false,
                    fits_content: single,
                    full_height: true,
                    layer_properties: false,
                    color: None,
                    clearance,
                    phone: Some((phone, viewport, widths)),
                    quick_menu: None,
                });
            }
            let color = self.columns.iter().position(|panels| panels.contains(&Panel::Color));
            let (widths, columns) = if let Some([sets_w, tools_w]) = self.phone_sets_split_widths(available) {
                (
                    vec![sets_w, tools_w],
                    vec![
                        Bounds { x: 0., y: 0., width: sets_w, height: bounds.height },
                        Bounds { x: sets_w + 1.0, y: 0., width: tools_w, height: bounds.height },
                    ],
                )
            } else {
                let widths = vec![available; self.columns.len()];
                let columns = widths
                    .iter()
                    .map(|&width| Bounds { x: 0., y: 0., width, height: bounds.height })
                    .collect();
                (widths, columns)
            };
            let scale = PhoneLayout::drawer_scale();
            let placement = DrawerPlacement {
                bounds,
                anchor: Bounds::default(),
                direction: sheet.edge,
                columns,
                tab_presentations: Vec::new(),
                tile_scale: self.phone_scale().drawer_scale().map(DrawerScale::factor),
                corner_radius: Some(scale.corner_radius()),
                color: None,
            };
            return Some(DrawerMeasure {
                placement,
                available: phone.clear_area,
                viewport_height: viewport[1],
                options: false,
                fits_content: true,
                full_height: false,
                layer_properties: self.layer_properties.is_some(),
                color,
                clearance: 0.0,
                phone: Some((phone, viewport, widths)),
                quick_menu: None,
            });
        }
        if let (DrawerAnchor::QuickMenu { .. }, Some(qm)) = (self.anchor, &self.quick_menu) {
            let active = self.columns.first().and_then(|c| c.first()).copied()?;
            let available = quick_menu_available_area(phone.as_ref(), safe_area, viewport);
            let natural_w = if let Some([w, _]) = qm.tab_size {
                w
            } else if active.kind() == PanelKind::Tiles {
                layout
                    .panel(active)
                    .map_or(174.0, |p| QuickMenu::toolbar_grid_width(p.tiles(), p.tile_style))
            } else {
                Self::column_width(active, viewport[0])
            };
            let icon_only_w = PANEL_CONTROL_METRICS.tab_bar_height;
            let tab_floor = self.tabs.as_ref().map_or(0.0, |t| t.panels.len() as f32 * icon_only_w);
            let width = natural_w.max(tab_floor).min(available.width).max(1.0);
            let tab_presentations = self.tabs.as_ref().map_or_else(Vec::new, |tabs| {
                vec![TabPresentation { show_icon: true, show_name: false, hover_bottom: [0; 2] }; tabs.panels.len()]
            });
            let corner_radius = (active.kind() == PanelKind::Tiles)
                .then(|| layout.panel(active).ok().map(|p| p.tile_style.corner_radius() + TOOLBAR_PADDING))
                .flatten();
            let bounds = Bounds { x: 0.0, y: 0.0, width, height: available.height };
            let anchor = Bounds { x: qm.origin[0], y: qm.origin[1], width: 0.0, height: 0.0 };
            return Some(DrawerMeasure {
                placement: DrawerPlacement {
                    bounds,
                    anchor,
                    direction: Edge::Bottom,
                    columns: vec![Bounds { x: 0.0, y: 0.0, width, height: available.height }],
                    tab_presentations,
                    tile_scale: None,
                    corner_radius,
                    color: None,
                },
                available,
                viewport_height: viewport[1],
                options: false,
                fits_content: true,
                full_height: false,
                layer_properties: false,
                color: (active == Panel::Color).then_some(0),
                clearance: 0.0,
                phone: None,
                quick_menu: Some(QuickMenuMeasure {
                    origin: qm.origin,
                    top_left: qm.top_left,
                    tab_size: qm.tab_size,
                    active,
                    has_tabs: self.tabs.is_some(),
                }),
            });
        }
        let quick_menu_child = self.anchor.tile().is_some_and(|a| matches!(a.panel, Panel::QuickMenuToolbar(_)));
        if phone.is_some() && !quick_menu_child {
            return None;
        }
        let resolved = layout.resolved(viewport);
        let (mut anchor, edge, axis) = if let DrawerAnchor::Header { id } = self.anchor {
            layout.header.entry(id).ok()?;
            let anchor = layout
                .header_presentation
                .items
                .iter()
                .find(|m| m.id == id)?
                .bounds;
            (anchor, Some(Edge::Top), Axis::Horizontal)
        } else if let DrawerAnchor::Button { bounds } = self.anchor {
            let [x, y, width, height] = bounds.map(|side| side as f32);
            let anchor = Bounds { x, y, width, height }.intersection(Bounds { x: 0.0, y: 0.0, width: viewport[0], height: viewport[1] })?;
            let free = layout.free_area(viewport);
            let (left, right) = (anchor.x - free.x, free.x + free.width - anchor.x - anchor.width);
            let (above, below) = (anchor.y - free.y, free.y + free.height - anchor.y - anchor.height);
            let wide = self.column_widths_scaled(viewport[0], None).iter().sum::<f32>() + WORKSPACE_SPACING;
            if above.max(below) < BUTTON_DRAWER_HEIGHT && left.max(right) >= wide {
                let room = (left.max(right) - wide).min(anchor.width * 0.5);
                let x = if right >= left { anchor.x } else { anchor.x - room };
                (Bounds { x, width: anchor.width + room, height: 0., ..anchor }, Some(if right >= left { Edge::Left } else { Edge::Right }), Axis::Vertical)
            } else {
                (Bounds { width: 0., ..anchor }, Some(if below >= above { Edge::Top } else { Edge::Bottom }), Axis::Horizontal)
            }
        } else if let DrawerAnchor::Column {
            column,
            group,
            origin,
        } = self.anchor
        {
            let column = resolved.collapsed.iter().find(|c| c.id == column)?;
            let group = column.groups.iter().find(|g| g.group == group)?;
            let anchor = group
                .icons
                .iter()
                .find(|i| i.panel == origin)?
                .bounds
                .intersection(column.content)?;
            (anchor, layout.group_edge(group.group), Axis::Vertical)
        } else if let Some(anchor) = measured_tile {
            let tile = self.anchor.tile()?;
            let edge = if matches!(tile.panel, Panel::QuickMenuToolbar(_)) {
                None
            } else {
                let group = layout.panel_group(tile.panel)?;
                layout.group_edge(group)
            };
            (anchor, edge, Axis::Vertical)
        } else {
            let tile_anchor = self.anchor.tile()?;
            let group = resolved
                .groups
                .iter()
                .find(|g| g.active == tile_anchor.panel)?;
            let index = layout
                .panel(tile_anchor.panel)
                .ok()?
                .tiles()
                .iter()
                .position(|t| t.id == tile_anchor.tile)?;
            let tile = *group.tiles.as_ref()?.tiles.get(index)?;
            let normal_anchor = Bounds {
                x: group.bounds.x + tile.x,
                y: group.bounds.y
                    + tile.y
                    + if group.tabs_visible {
                        TAB_BAR_HEIGHT
                    } else {
                        0.0
                    },
                ..tile
            }
            .intersection(group.bounds);
            (normal_anchor?, layout.group_edge(group.id), group.axis)
        };
        let options = self.anchor.tile().and_then(|a| {
            let panel = layout.panel(a.panel).ok()?;
            panel.tiles().iter().find(|t| t.id == a.tile)?.control.options_style()?;
            let presented = resolved
                .groups
                .iter()
                .find(|g| g.active == a.panel)
                .and_then(|g| g.tiles.as_ref())
                .map_or(panel.tile_style, |t| t.tile_style);
            Some(presented.size())
        });
        if let Some([w, h]) = options {
            if axis == Axis::Horizontal {
                let width = w.min(anchor.width);
                anchor.x += anchor.width - width;
                anchor.width = width;
            } else {
                let height = h.min(anchor.height);
                anchor.y += anchor.height - height;
                anchor.height = height;
            }
        }
        let mut available = if quick_menu_child && phone.is_some() {
            quick_menu_available_area(phone.as_ref(), safe_area, viewport)
        } else {
            layout.free_area(viewport)
        };
        if (self.is_picker() || self.paired_color_column().is_some()) && safe_area.iter().any(|&v| v > 0.0) {
            let [left, top, right, bottom] = safe_area;
            let safe = Bounds {
                x: left,
                y: top,
                width: (viewport[0] - left - right).max(0.0),
                height: (viewport[1] - top - bottom).max(0.0),
            };
            if let Some(clamped) = available.intersection(safe) {
                available = clamped;
            }
        }
        let clearance = self.picker.map_or(0.0, |p| p.settings_bar_clearance(layout.fixed_settings(), false));
        if clearance > 0.0 {
            let bar_area = crate::settings_bar_area(&resolved);
            let max_bottom = bar_area.y + bar_area.height - clearance;
            available.height = available.height.min((max_bottom - available.y).max(1.0));
        }
        let direction = opening_edge(edge, axis, anchor, available, viewport);
        let tile_scale = self.tile_scale_in(layout, &resolved);
        let natural_widths = self.column_widths_scaled(viewport[0], tile_scale);
        let gaps = (natural_widths.len() - 1) as f32;
        let total = natural_widths.iter().sum::<f32>();
        let mut width = (total + gaps).min(available.width);
        // Preserve the originating tile where possible, rather than overlaying it.
        let room = match direction {
            Edge::Right => {
                available.x + available.width - anchor.x - anchor.width - WORKSPACE_SPACING
            }
            Edge::Left => anchor.x - WORKSPACE_SPACING - available.x,
            _ => available.width,
        };
        width = width.min(room.max(1.0));
        let bounds = Bounds {x:0., y:0., width, height:available.height};
        let columns = if natural_widths.len() == 1 {
            vec![Bounds { x: 0.0, y: 0.0, width, height: available.height }]
        } else {
            let scale = (width - gaps).max(0.0) / total;
            let mut x = 0.0;
            natural_widths
                .into_iter()
                .map(|width| {
                    let bounds = Bounds {
                        x,
                        y: 0.0,
                        width: width * scale,
                        height: available.height,
                    };
                    x += bounds.width + 1.0;
                    bounds
                })
                .collect()
        };
        let single_picker = self.picker.is_some_and(DrawerPicker::is_single_column);
        let corner_radius = matches!(self.anchor, DrawerAnchor::Column { .. })
            .then(|| {
                let active = self.tabs.as_ref().map(|t| t.active)
                    .or_else(|| self.columns.first().and_then(|c| c.first()).copied())?;
                (active.kind() == PanelKind::Tiles)
                    .then(|| layout.panel(active).ok().map(|p| p.tile_style.corner_radius() + TOOLBAR_PADDING))
                    .flatten()
            })
            .flatten();
        Some(DrawerMeasure {
            placement:DrawerPlacement {
                bounds, anchor, direction, columns,
                tab_presentations:self.tabs.as_ref().map_or_else(Vec::new,|tabs|layout.tab_presentations(tabs.group,bounds.width)),
                tile_scale: tile_scale.map(DrawerScale::factor),
                corner_radius,
                color: None,
            },
            color: self.columns.iter().position(|panels| panels.contains(&Panel::Color)),
            clearance,
            phone: None, available, viewport_height:viewport[1], options:options.is_some(),
            fits_content:self.compact || self.layer_properties.is_some() || single_picker,
            full_height: self.is_picker(),
            layer_properties:self.layer_properties.is_some(),
            quick_menu: None,
        })
    }

}

pub(crate) fn quick_menu_available_area(
    phone: Option<&crate::PhoneLayout>,
    safe_area: [f32; 4],
    viewport: [f32; 2],
) -> Bounds {
    let [left, top, right, bottom] = safe_area;
    let margin_l = left.max(WORKSPACE_SPACING);
    let margin_t = top.max(WORKSPACE_SPACING);
    let margin_r = right.max(WORKSPACE_SPACING);
    let margin_b = bottom.max(WORKSPACE_SPACING);
    let mut available = Bounds {
        x: margin_l,
        y: margin_t,
        width: (viewport[0] - margin_l - margin_r).max(1.0),
        height: (viewport[1] - margin_t - margin_b).max(1.0),
    };
    if let Some(phone) = phone
        && let Some(clamped) = available.intersection(phone.clear_area)
    {
        available = clamped;
    }
    available
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct QuickMenuMeasure {
    origin: [f32; 2],
    #[serde(default)]
    top_left: Option<[f32; 2]>,
    #[serde(default)]
    tab_size: Option<[f32; 2]>,
    active: Panel,
    has_tabs: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DrawerMeasure {
    pub placement:DrawerPlacement,
    available:Bounds,
    viewport_height:f32,
    options:bool,
    fits_content:bool,
    #[serde(default)]
    full_height: bool,
    layer_properties:bool,
    #[serde(default)]
    color: Option<usize>,
    #[serde(default)]
    clearance: f32,
    #[serde(default)]
    phone: Option<(crate::PhoneLayout, [f32; 2], Vec<f32>)>,
    #[serde(default)]
    quick_menu: Option<QuickMenuMeasure>,
}
impl DrawerMeasure {
    pub fn fit_color(&self, heights: &mut [f32], column: usize, fixed_height: f32, hdr: bool) -> Option<crate::ColorPanelFit> {
        if self.color != Some(column) { return None; }
        let fit = self.color_fit(heights, fixed_height, hdr)?;
        heights[column] = fit.height.ceil() + fixed_height;
        Some(fit)
    }
    pub fn fit_color_drawer(&mut self, heights: &mut [f32], column: usize, budget: &DrawerColorBudget) -> Option<crate::ColorPanelFit> {
        struct Candidate {
            scale: Option<DrawerScale>,
            stage: f32,
            col_width: f32,
            color_h: f32,
            chrome: f32,
            palettes_min: f32,
            palettes_min_1_row: f32,
            palettes_pref: f32,
            layout: crate::ColorPanelLayout,
        }
        impl Candidate {
            fn total(&self, palettes: f32) -> f32 { self.chrome + self.color_h + palettes }
        }
        if self.color != Some(column) || self.phone.is_some() || heights.len() != self.placement.columns.len() {
            return None;
        }
        let preferred_w = self.placement.columns[column].width;
        let others = self.placement.columns.iter().enumerate().filter(|&(i, _)| i != column).map(|(_, c)| c.width + 1.0).sum::<f32>();
        let max_w = (self.available.width - others).max(preferred_w);
        let avail_h = self.bounds(f32::MAX).height;
        if !(preferred_w >= 1.0 && avail_h >= 1.0 && max_w.is_finite() && avail_h.is_finite()) {
            return None;
        }
        let base_scale = self.placement.scale();
        let unit_scale = base_scale.map(|_| DrawerScale::ONE);
        let m = &budget.metrics;
        let min_stage = crate::ColorPanelLayout::stage_for_wheel(128.0)?.ceil() as u32;
        let eval = |stage: u32, scale: Option<DrawerScale>| -> Option<Candidate> {
            let k = scale.map_or(1.0, DrawerScale::factor);
            let pad = scale.map_or(m.panel_inset, DrawerScale::padding);
            let stage_f = stage as f32;
            let col_width = stage_f + 2.0 * pad;
            if col_width > max_w + 0.01 {
                return None;
            }
            let layout = if budget.hdr {
                crate::ColorPanelLayout::with_hdr_scaled(stage_f, scale)?
            } else {
                crate::ColorPanelLayout::new_scaled(stage_f, scale)?
            };
            let spacing_md = scale.map_or(m.spacing_md, DrawerScale::layer_gap_md);
            let control_h = scale.map_or(m.control_height, DrawerScale::layer_action_button);
            let tile = scale.map_or(crate::PaletteGridLayout::TILE, DrawerScale::palette_tile_size);
            let gap = scale.map_or(crate::PaletteGridLayout::GAP, DrawerScale::palette_gap);
            let footer_h = control_h + m.caption_height;
            let choice_row_h = scale.map_or_else(
                || (m.body_line_height.max(18.0) + 2.0 * (m.spacing_sm * k).round()).max(control_h),
                DrawerScale::row_height,
            );
            let grid_w = (layout.wheel[2] + 2.0 * (m.palette_tile_inset * k).round()).round() as i32;
            let grid = crate::PaletteGridLayout::paired(grid_w, tile, gap);
            let hist_rows = if budget.palette_history_expanded { 4 } else { 1 };
            let pref_rows = grid
                .rows_for_cells(budget.palette_cells.max(1))
                .clamp(crate::PaletteGridLayout::VIEWPORT_MIN_ROWS, crate::PaletteGridLayout::VIEWPORT_MAX_ROWS);
            let saved_base = pad * 2.0 + grid.height_for_rows(hist_rows) as f32 + 4.0 * spacing_md + 2.0 * m.separator + footer_h;
            let browser_base = pad * 2.0 + control_h + 3.0 * spacing_md + m.separator + footer_h;
            let saved_one_row = saved_base + grid.height_for_rows(1) as f32;
            let palettes_min = saved_one_row.max(browser_base + 2.0 * choice_row_h);
            Some(Candidate {
                scale,
                stage: stage_f,
                col_width,
                color_h: layout.height().max(stage_f).ceil() + 2.0 * pad,
                chrome: budget.extra_fixed_height + (m.spacing_sm * k).round(),
                palettes_min,
                palettes_min_1_row: saved_one_row.max(browser_base + choice_row_h),
                palettes_pref: (saved_base + grid.height_for_rows(pref_rows) as f32).max(palettes_min),
                layout,
            })
        };
        let max_stage = |scale: Option<DrawerScale>| -> u32 {
            let pad = scale.map_or(m.panel_inset, DrawerScale::padding);
            let natural_w = scale.map_or(ContentDrawer::color_width(), DrawerScale::color_drawer_width);
            (preferred_w.min(natural_w) - 2.0 * pad).floor().max(0.0) as u32
        };
        let tile_steps = base_scale.filter(|s| s.factor() > 1.0).into_iter().flat_map(|s| (TILE_SIZE as u32..=s.tile_height().round() as u32).rev());
        let shrinking_scales = tile_steps.filter_map(|th| {
            let base = base_scale?;
            let s = DrawerScale::from_tile_height(th as f32);
            let s = if s.factor() > base.factor() { base } else { s };
            Some((max_stage(Some(s)), Some(s)))
        });
        let unit_max = max_stage(unit_scale);
        let candidates = std::iter::once((max_stage(base_scale), base_scale))
            .chain(shrinking_scales)
            .filter(|&(stage, _)| stage >= min_stage)
            .chain((min_stage..=unit_max.max(min_stage)).rev().map(|stage| (stage, unit_scale)))
            .chain((128..min_stage).rev().map(|stage| (stage, unit_scale)));
        let mut last_key = None;
        let mut natural_height = None;
        let (mut chosen, mut min_fit, mut one_row_fit, mut smallest) = (None, None, None, None);
        for key in candidates {
            if last_key == Some(key) {
                continue;
            }
            last_key = Some(key);
            if key.0 < min_stage && (min_fit.is_some() || one_row_fit.is_some()) {
                break;
            }
            let Some(c) = eval(key.0, key.1) else { continue };
            natural_height.get_or_insert(c.layout.height().max(c.stage));
            if key.0 >= min_stage && c.total(c.palettes_pref) <= avail_h + 0.01 {
                let h = c.total(c.palettes_pref);
                chosen = Some((c, h));
                break;
            }
            if key.0 >= min_stage && c.total(c.palettes_min) <= avail_h + 0.01 {
                if min_fit.is_none() {
                    let h = c.total((avail_h - c.chrome - c.color_h).clamp(c.palettes_min, c.palettes_pref));
                    min_fit = Some((c, h));
                }
            } else if key.0 <= min_stage && key.1 == unit_scale && c.total(c.palettes_min_1_row) <= avail_h + 0.01 {
                if one_row_fit.is_none() {
                    let h = avail_h.min(c.total(c.palettes_min));
                    one_row_fit = Some((c, h));
                }
            } else {
                smallest = Some(c);
            }
        }
        let (chosen, total_h) = chosen.or(min_fit).or(one_row_fit).or_else(|| smallest.map(|c| {
            let h = c.total(c.palettes_min);
            (c, h)
        }))?;
        self.placement.columns[column].width = chosen.col_width;
        let mut x = 0.0;
        for col in &mut self.placement.columns {
            col.x = x;
            x += col.width + 1.0;
        }
        self.placement.bounds.width = (x - 1.0).max(0.0);
        self.placement.tile_scale = chosen.scale.map(DrawerScale::factor);
        self.placement.color = Some(DrawerColorLayout { wheel_width: chosen.layout.wheel[2], body_height: chosen.color_h });
        heights[column] = total_h;
        Some(crate::ColorPanelFit {
            size: chosen.stage,
            height: chosen.layout.height().max(chosen.stage),
            natural_height: natural_height.unwrap_or(chosen.stage),
            layout: chosen.layout,
        })
    }
    pub(crate) fn phone_layout(&self) -> Option<&crate::PhoneLayout> { self.phone.as_ref().map(|(phone, _, _)| phone) }
    pub fn color_fit(&self, heights: &[f32], fixed_height: f32, hdr: bool) -> Option<crate::ColorPanelFit> {
        let color = self.color?;
        if heights.len() != self.placement.columns.len() { return None; }
        let stacked = self.placement.columns.windows(2).any(|pair| pair[1].y > pair[0].y);
        let other = if stacked { heights.iter().enumerate().filter(|(i, _)| *i != color).map(|(_, h)| *h + 8.).sum() } else { 0. };
        let height = match &self.phone {
            Some((phone, _, _)) => phone.sheet_layout(false).open.height,
            None => self.bounds(f32::MAX).height,
        };
        let scale = self.placement.scale();
        let inset = scale.map_or(crate::PANEL_CONTENT_INSET, DrawerScale::padding);
        crate::ColorPanelLayout::fit_wheel_scaled(
            (self.placement.columns[color].width - 2. * inset).max(0.),
            height, fixed_height + other, hdr, 128., scale,
        )
    }
    pub fn column_widths(&self) -> Vec<f32> {
        self.placement.columns.iter().map(|c| c.width).collect()
    }
    pub fn placement(&self, heights:&[f32])->Option<DrawerPlacement> {
        if self.full_height && (!self.fits_content || heights.is_empty()) {
            if self.phone.is_some() {
                return Some(self.placement.clone());
            }
            let bounds = self.bounds(self.available.height);
            let mut placement = self.placement.clone();
            placement.bounds = bounds;
            for column in &mut placement.columns { column.height = bounds.height; }
            return Some(placement);
        }
        if let Some((phone, _, widths)) = &self.phone {
            if heights.len() != widths.len() || heights.len() > 19 {
                return None;
            }
            let sheet = phone.sheet_layout(false);
            let mut placement = self.placement.clone();
            placement.bounds = sheet.open;
            placement.anchor = Bounds::default();
            placement.direction = sheet.edge;
            if self.color.is_some() {
                let mut y = 0.;
                for (column, &height) in placement.columns.iter_mut().zip(heights) {
                    column.x = 0.;
                    column.y = y;
                    column.width = sheet.open.width;
                    column.height = height.max(1.);
                    y += column.height + 8.;
                }
            } else {
                for column in &mut placement.columns {
                    column.height = sheet.open.height;
                }
            }
            return Some(placement);
        }
        if heights.len()!=self.placement.columns.len() || !heights.iter().copied().all(f32::is_finite) {return None;}
        let min_height = self.placement.scale().map_or(TILE_SIZE, |s| s.corner_radius() * 2.0);
        let bounds = self.bounds(heights.iter().copied().fold(min_height, f32::max));
        let mut placement=self.placement.clone();
        placement.bounds=bounds;
        for column in &mut placement.columns {column.height=bounds.height;}
        Some(placement)
    }
    fn bounds(&self, height: f32) -> Bounds {
        if let Some(qm) = self.quick_menu {
            let width = self.placement.bounds.width;
            let available = self.available;
            let h = match qm.tab_size {
                Some([_, h]) => {
                    let h = if qm.active.kind() == PanelKind::Tiles { h.max(height) } else { h };
                    h.min(available.height)
                }
                None => {
                    let cap = if qm.active.kind() == PanelKind::Tiles || qm.active == Panel::Color {
                        available.height
                    } else {
                        available.height.min((self.viewport_height * 0.65).max(320.0))
                    };
                    height.min(cap)
                }
            }
            .max(1.0);
            let (x, y) = match qm.top_left {
                Some([x, y]) => (x, y),
                None => {
                    let shift = if qm.active == Panel::Brushes {
                        (if qm.has_tabs { TAB_BAR_HEIGHT } else { 0.0 } + 40.0) * 0.5
                    } else {
                        0.0
                    };
                    (qm.origin[0] - width * 0.5, qm.origin[1] - h * 0.5 - shift)
                }
            };
            let max_x = (available.x + available.width - width).max(available.x);
            let max_y = (available.y + available.height - h).max(available.y);
            return Bounds {
                x: x.clamp(available.x, max_x),
                y: y.clamp(available.y, max_y),
                width,
                height: h,
            };
        }
        let DrawerPlacement {anchor,direction,bounds,..}=&self.placement;
        let anchor=*anchor; let direction=*direction; let width=bounds.width; let available=self.available;
        let height = if self.layer_properties { height.min(self.viewport_height * crate::LayerDrawerSizing::MAX_HEIGHT_FRACTION) } else { height };
        let horizontal_x = if self.options { anchor.x + anchor.width - width } else { anchor.x };
        let (x, y, height) = match direction {
            Edge::Bottom => {
                let y = (anchor.y + anchor.height + WORKSPACE_SPACING)
                    .max(available.y)
                    .min(available.y + available.height - 1.0);
                (horizontal_x, y, height.min(available.y + available.height - y))
            }
            Edge::Top => {
                let bottom = (anchor.y - WORKSPACE_SPACING).max(available.y + 1.0);
                let height = (if self.fits_content { height } else { 800. }).min(available.height).min(bottom - available.y);
                (horizontal_x, bottom - height, height)
            }
            Edge::Left | Edge::Right => {
                let y = (if self.fits_content { anchor.y + anchor.height - height } else { anchor.y - 500.0 }).max(available.y);
                let height = height
                    .max(anchor.y + anchor.height - y)
                    .min(available.y + available.height - y);
                (
                    if direction == Edge::Right {
                        anchor.x + anchor.width + WORKSPACE_SPACING
                    } else {
                        anchor.x - WORKSPACE_SPACING - width
                    },
                    y,
                    height,
                )
            }
        };
        Bounds {
            x: x.clamp(available.x, available.x + available.width - width),
            y,
            width,
            height,
        }
    }
}

impl CustomizationState {
    pub(crate) fn measure_column_drawers(
        &mut self,
        measurements: Vec<ColumnDrawerMeasurement>,
    ) -> Result<(), String> {
        if measurements.iter().any(|m| {
            ![m.bounds.x, m.bounds.y, m.bounds.width, m.bounds.height]
                .into_iter()
                .all(f32::is_finite)
                || m.bounds.width <= 0.
                || m.bounds.height <= 0.
        }) {
            return Err("Invalid column drawer bounds".into());
        }
        self.column_drawer_bounds = measurements;
        Ok(())
    }

    pub(crate) fn column_drawer_groups(&self, layout: &DockLayout, phone: &crate::PhoneState, viewport: [f32; 2]) -> Vec<GroupPlacement> {
        if phone.resolve(layout, viewport).is_some() {
            return Vec::new();
        }
        self.column_drawers
            .iter()
            .filter_map(|d| {
                let DrawerAnchor::Column {
                    column,
                    group,
                    origin,
                } = d.anchor
                else {
                    return None;
                };
                if layout.collapsed_column_for_group(group) != Some(column) {
                    return None;
                }
                let panels = layout.group_panels(group).ok()?;
                if !panels.contains(&origin) {
                    return None;
                }
                let bounds = self
                    .column_drawer_bounds
                    .iter()
                    .find(|m| m.group == group)?
                    .bounds;
                let active = layout.active_panel(origin)?;
                let tiles = if active.kind() == PanelKind::Tiles {
                    Some(layout.drawer_toolbar(active,bounds.width).ok()?.layout)
                }else{None};
                let clamp = |r: f32| r.min(bounds.width * 0.5).min(bounds.height * 0.5).max(0.);
                let corner_radii = match tiles.as_ref() {
                    Some(tiles) => [clamp(tiles.tile_style.corner_radius() + TOOLBAR_PADDING); 4],
                    None => [clamp(SURFACE_RADIUS); 4],
                };
                Some(GroupPlacement {
                    id: group,
                    bounds,
                    corner_radii,
                    panels: panels.to_vec(),
                    tab_presentations:layout.tab_presentations(group,bounds.width),
                    active,
                    axis: Axis::Vertical,
                    tabs_visible: true,
                    min_body_height: layout.group_min_body_height(panels),
                    footer_grip: None,
                    scrolls: layout.panel_scrolls(active, bounds.height - TAB_BAR_HEIGHT),
                    floating: false,
                    zen_kept: layout.shows_in_zen(group),
                    tiles,
                })
            })
            .collect()
    }

    fn accepts_drawer_tile(&self, m: &DrawerTileMeasurement) -> bool {
        self.column_drawers.iter().any(|d| {
            matches!(d.anchor, DrawerAnchor::Column { column, .. } if column == m.column)
                && d.columns.iter().flatten().any(|p| *p == m.anchor.panel)
        })
    }

    pub(crate) fn measure_drawer_tiles(
        &mut self,
        layout: &DockLayout,
        measurements: Vec<DrawerTileMeasurement>,
    ) -> Result<(), String> {
        let mut accepted = Vec::with_capacity(measurements.len());
        for m in measurements {
            if ![m.bounds.x, m.bounds.y, m.bounds.width, m.bounds.height]
                .into_iter()
                .all(f32::is_finite)
                || m.bounds.width <= 0.
                || m.bounds.height <= 0.
            {
                return Err("Invalid drawer tile bounds".into());
            }
            if self.accepts_drawer_tile(&m)
                && layout
                    .panel(m.anchor.panel)
                    .is_ok_and(|p| p.tiles().iter().any(|t| t.id == m.anchor.tile))
                && !accepted
                    .iter()
                    .any(|a: &DrawerTileMeasurement| a.anchor == m.anchor)
            {
                accepted.push(m);
            }
        }
        self.drawer_tiles = accepted;
        Ok(())
    }

    pub(crate) fn drawer_tile_at(&self, point: [f32; 2]) -> Option<TileAnchor> {
        self.drawer_tiles.iter().rev().find_map(|m| {
            (self.accepts_drawer_tile(m) && m.bounds.contains(point[0], point[1]))
                .then_some(m.anchor)
        })
    }

    /// All hosts use this for current drawer geometry, including live projected
    /// toolbar origins. Normal dock origins need no measurements.
    pub fn drawer_placement(
        &self,
        drawer: &ContentDrawer,
        input: &crate::LayoutResolveInput<'_>,
        viewport: [f32; 2],
        heights: &[f32],
    ) -> Option<DrawerPlacement> {
        self.drawer_measure(drawer,input,viewport)?.placement(heights)
    }
    pub fn drawer_measure(&self,drawer:&ContentDrawer,input:&crate::LayoutResolveInput<'_>,viewport:[f32;2])->Option<DrawerMeasure> {
        let layout: &DockLayout = input;
        let phone_state = input.phone_state();
        let safe_area = std::array::from_fn::<f32, 4, _>(|side| phone_state.insets[side].max(phone_state.safe_area[side]));
        let measured = drawer.anchor.tile().and_then(|anchor| {
            if matches!(anchor.panel, Panel::QuickMenuToolbar(_)) {
                let qm = self.quick_menu.as_ref()?;
                if !qm.columns.iter().flatten().any(|&p| p == anchor.panel) {
                    return None;
                }
                let qm_measure = qm.measure_with_safe_area(layout, viewport, None, input.phone_presentation(viewport), safe_area)?;
                let tb = layout.drawer_toolbar(anchor.panel, qm_measure.placement.bounds.width).ok()?;
                let tab_h = if qm.tabs.is_some() { TAB_BAR_HEIGHT } else { 0.0 };
                let body_h = layout.quick_menu_toolbar_height(anchor.panel, qm_measure.placement.bounds.width);
                let qm_placement = qm_measure.placement(&[body_h + tab_h])?;
                let index = layout.panel(anchor.panel).ok()?.tiles().iter().position(|t| t.id == anchor.tile)?;
                let tile = *tb.layout.tiles.get(index)?;
                return Some(Bounds {
                    x: qm_placement.bounds.x + tile.x,
                    y: qm_placement.bounds.y + tab_h + tile.y,
                    ..tile
                });
            }
            self.drawer_tiles
                .iter()
                .find(|m| m.anchor == anchor && self.accepts_drawer_tile(m))
                .map(|m| m.bounds)
        });
        drawer.measure_with_safe_area(layout,viewport,measured,input.phone_presentation(viewport),safe_area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const VIEWPORT: [f32; 2] = [1200.0, 900.0];
    fn drawer(layout: &DockLayout) -> ContentDrawer {
        let tile = layout.panel(Panel::Toolbar).unwrap().tiles()[0].id;
        ContentDrawer::for_tile(
            layout,
            TileAnchor {
                panel: Panel::Toolbar,
                tile,
            },
        )
        .unwrap()
    }
    fn contained(p: &DrawerPlacement, viewport: [f32; 2]) {
        assert!(
            p.bounds.x >= WORKSPACE_SPACING && p.bounds.y >= HEADER_HEIGHT,
            "{p:?}"
        );
        assert!(
            p.bounds.x + p.bounds.width <= viewport[0] - WORKSPACE_SPACING + 0.001,
            "{p:?}"
        );
        assert!(
            p.bounds.y + p.bounds.height <= viewport[1] - WORKSPACE_SPACING + 0.001,
            "{p:?}"
        );
    }
    #[test]
    fn header_drawers_clear_the_native_header_height() {
        let mut layout = DockLayout::default();
        let control = ToolbarControl::Panel { panel: Panel::Brushes };
        layout.header.add(HeaderZone::Left, None, &[HeaderItem::Tool { control }]).unwrap();
        let id = layout.header.entries().find(|entry| entry.item == HeaderItem::Tool { control }).unwrap().id;
        for height in [64., 100.] {
            layout.header_presentation = HeaderPresentation {
                height, items: vec![HeaderItemBounds { id, bounds: Bounds { x: 58., y: 10., width: 40., height: 46. } }], menu: None,
            };
            let p = ContentDrawer::for_header(&layout, id).unwrap().placement(&layout, VIEWPORT, &[195.]).unwrap();
            assert_eq!(p.direction, Edge::Bottom);
            assert_eq!(p.bounds.y, height);
            contained(&p, VIEWPORT);
        }
    }

    #[test]
    fn a_color_drawer_scales_its_wheel_target_with_its_opener_and_shrinks_to_fit() {
        for (size, expected_wheel, short_h) in [
            (HeaderSize::Small, 240.0, 480.0),
            (HeaderSize::Medium, 320.0, 600.0),
            (HeaderSize::Large, 400.0, 700.0),
        ] {
            let mut layout = DockLayout::default();
            layout.header.size = size;
            layout.header.add(HeaderZone::Left, None, &[HeaderItem::Tool { control: ToolbarControl::Color }]).unwrap();
            let id = layout.header.entries().find(|entry| entry.item == HeaderItem::Tool { control: ToolbarControl::Color }).unwrap().id;
            let tile = size.tile();
            layout.header_presentation = HeaderPresentation {
                height: tile + 12.0,
                items: vec![HeaderItemBounds { id, bounds: Bounds { x: 600., y: 6., width: tile, height: tile } }], menu: None,
            };
            let drawer = ContentDrawer::for_header(&layout, id).unwrap();
            let scale = drawer.tile_scale(&layout, [1366., 1024.]).unwrap();
            assert_eq!(scale.color_wheel_target(), expected_wheel);
            let input = crate::LayoutResolveInput::new(&layout, None);
            let stage = crate::ColorPanelLayout::stage_for_wheel(expected_wheel).unwrap().ceil();
            let pad = scale.padding();
            let fixed = (200.0 * scale.factor()).round() + 6.0 + 2.0 * pad;
            for hdr in [false, true] {
                for (viewport, full) in [([1366., 1024.], true), ([1024., 1366.], true), ([1280., short_h], false)] {
                    let measure = CustomizationState::default().drawer_measure(&drawer, &input, viewport).unwrap();
                    let mut heights = vec![expected_wheel + fixed];
                    let fit = measure.fit_color(&mut heights, 0, fixed, hdr).unwrap();
                    let p = measure.placement(&heights).unwrap();
                    assert_eq!(p.tile_scale, Some(scale.factor()));
                    assert_eq!(p.columns[0].width, stage + 2.0 * pad, "{size:?}/{viewport:?}");
                    assert_eq!(fit.size == stage, full, "{size:?}/{viewport:?}/{hdr}: {}", fit.size);
                    assert!(fit.layout.wheel[2] >= if full { expected_wheel } else { 128.0 }, "{size:?}/{viewport:?}/{hdr}");
                    assert!(p.bounds.height + 0.001 >= fit.height + fixed, "{size:?}/{viewport:?}/{hdr}: {p:?}");
                    contained(&p, viewport);
                }
            }
        }
        let mut layout = DockLayout::default();
        let tb = layout.add_toolbar(None, "Colors", &[ToolbarControl::Color]).unwrap();
        layout.set_tile_style(tb, TileStyle::Large, [1600., 1200.]).unwrap();
        let tile = layout.panel(tb).unwrap().tiles()[0].id;
        let drawer = ContentDrawer::for_tile(&layout, TileAnchor { panel: tb, tile }).unwrap();
        let scale = drawer.tile_scale(&layout, [1600., 1200.]).unwrap();
        assert_eq!(scale.color_wheel_target(), 480.0);
        assert_eq!(scale.color_drawer_width(), 540.0);
        let input = crate::LayoutResolveInput::new(&layout, None);
        let fixed = 360.0 + 2.0 * scale.padding();
        let measure = CustomizationState::default().drawer_measure(&drawer, &input, [1600., 1200.]).unwrap();
        let mut heights = vec![480.0 + fixed];
        let fit = measure.fit_color(&mut heights, 0, fixed, false).unwrap();
        assert!(fit.layout.wheel[2] >= 480.0);
        let shrunk_measure = CustomizationState::default().drawer_measure(&drawer, &input, [1280., 560.]).unwrap();
        let mut shrunk_heights = vec![480.0 + fixed];
        let shrunk_fit = shrunk_measure.fit_color(&mut shrunk_heights, 0, fixed, false).unwrap();
        assert!(shrunk_fit.layout.wheel[2] < 480.0 && shrunk_fit.layout.wheel[2] >= 128.0);

        for (style, expected_width) in [
            (TileStyle::Small, 364.0_f32),
            (TileStyle::Medium, DrawerScale::from_tile_height(54.0).palettes_drawer_width()),
            (TileStyle::Large, DrawerScale::from_tile_height(72.0).palettes_drawer_width()),
        ] {
            let mut pal_layout = DockLayout::default();
            let pal_tb = pal_layout.add_toolbar(None, "Palettes", &[ToolbarControl::Panel { panel: Panel::Palettes }]).unwrap();
            pal_layout.set_tile_style(pal_tb, style, [1600., 1200.]).unwrap();
            let pal_tile = pal_layout.panel(pal_tb).unwrap().tiles()[0].id;
            let pal_drawer = ContentDrawer::for_tile(&pal_layout, TileAnchor { panel: pal_tb, tile: pal_tile }).unwrap();
            let pal_scale = pal_drawer.tile_scale(&pal_layout, [1600., 1200.]).unwrap();
            assert_eq!(
                pal_drawer.placed_column_widths(&crate::LayoutResolveInput::new(&pal_layout, None), [1600., 1200.]).unwrap(),
                vec![expected_width],
                "{style:?}"
            );
            let inner = (expected_width - 2.0 * pal_scale.padding()).round() as i32;
            let grid = crate::PaletteGridLayout::new_scaled(inner, pal_scale.palette_tile_size(), pal_scale.palette_gap());
            assert_eq!(grid.columns, 9, "standalone {style:?} Palettes drawer keeps 9 columns");
        }
    }

    #[test]
    fn workspace_bottom_clearance_contains_drawers_without_changing_canvas_size() {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let mut layout = DockLayout::default();
            layout
                .move_panel(
                    VIEWPORT,
                    Panel::Toolbar,
                    DockTarget::Edge { edge, outer: false },
                )
                .unwrap();
            layout.bottom_inset = TILE_SIZE;
            let d = drawer(&layout);
            let p = d.placement(&layout, VIEWPORT, &[3000., 3000.]).unwrap();
            assert!(
                p.bounds.y + p.bounds.height <= VIEWPORT[1] - TILE_SIZE - WORKSPACE_SPACING + 0.001
            );
        }
    }

    #[test]
    fn layer_drawers_fit_their_pages_from_every_toolbar_edge() {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let mut layout = DockLayout::default();
            let panel = layout.add_toolbar(None, "Layers", &[ToolbarControl::Panel {panel:Panel::Layers}]).unwrap();
            layout.move_panel(VIEWPORT, panel, DockTarget::Edge {edge, outer:false}).unwrap();
            let tile = layout.panel(panel).unwrap().tiles()[0].id;
            let drawer = ContentDrawer::for_tile(&layout, TileAnchor {panel, tile}).unwrap();
            let normal = drawer.placement(&layout, VIEWPORT, &[300.]).unwrap();
            assert_eq!(normal.bounds.height, 300., "{edge:?}");
            assert!(normal.connection().is_some());
            contained(&normal, VIEWPORT);
            let grown = drawer.placement(&layout, VIEWPORT, &[10000.]).unwrap();
            assert!(grown.bounds.height <= VIEWPORT[1] * crate::LayerDrawerSizing::MAX_HEIGHT_FRACTION);
            contained(&grown, VIEWPORT);
            let restored = drawer.placement(&layout, VIEWPORT, &[300.]).unwrap();
            assert_eq!(restored.bounds, normal.bounds);
        }
    }

    #[test]
    fn tile_drawers_fit_all_edges_and_content_changes() {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let mut layout = DockLayout::default();
            layout
                .move_panel(
                    VIEWPORT,
                    Panel::Toolbar,
                    DockTarget::Edge { edge, outer: false },
                )
                .unwrap();
            let d = drawer(&layout);
            assert_eq!(
                d.placed_column_widths(&crate::LayoutResolveInput::new(&layout, None), VIEWPORT).unwrap(),
                [242., 242.]
            );
            for viewport in [VIEWPORT, [640.0, 480.0], [320.0, 240.0]] {
                for heights in [[80.0, 120.0], [700.0, 3000.0]] {
                    let Some(p) = d.placement(&layout, viewport, &heights) else {
                        let resolved = layout.resolved(viewport);
                        let source = resolved
                            .groups
                            .iter()
                            .find(|g| g.active == Panel::Toolbar)
                            .unwrap();
                        assert!(source.bounds.width == 0.0 || source.bounds.height == 0.0);
                        continue; // A completely clipped origin cannot open a drawer.
                    };
                    contained(&p, viewport);
                    assert_eq!(p.columns.len(), 2);
                    assert!((p.columns[1].x - p.columns[0].width - 1.0).abs() < 0.001);
                    if viewport == VIEWPORT {
                        match edge {
                            Edge::Top => assert_eq!(p.direction, Edge::Bottom),
                            Edge::Bottom => assert_eq!(p.direction, Edge::Top),
                            Edge::Left | Edge::Right => {
                                assert_eq!(p.bounds.y, (p.anchor.y - 500.0).max(HEADER_HEIGHT));
                                assert!(
                                    p.bounds.y + p.bounds.height >= p.anchor.y + p.anchor.height
                                );
                            }
                        }
                    }
                    assert_eq!(
                        p.interpolate_from(&p.closed(), 0.0).bounds,
                        p.closed().bounds
                    );
                    assert_eq!(p.interpolate_from(&p.closed(), 1.0).bounds, p.bounds);
                    assert!(p.closed().connection().is_none());
                    if viewport == VIEWPORT {
                        for progress in [0.1, 0.5, 1.0] {
                            let connection = p
                                .interpolate_from(&p.closed(), progress)
                                .connection()
                                .unwrap();
                            assert!((connection.depth - WORKSPACE_SPACING).abs() < 0.001);
                        }
                    }
                }
            }
            assert!(d.placement(&layout, VIEWPORT, &[f32::NAN, 10.0]).is_none());
            assert!(d.placement(&layout, VIEWPORT, &[]).is_none());
        }
    }
    #[test]
    fn drawer_joins_rotate_and_avoid_body_corners() {
        for direction in [Edge::Bottom, Edge::Top, Edge::Right, Edge::Left] {
            for inset in [0.0_f32, 4.0, 18.0, 21.0, 24.0, 32.0] {
                let vertical = matches!(direction, Edge::Bottom | Edge::Top);
                let anchor = Bounds {
                    x: 100.0,
                    y: 100.0,
                    width: 36.0,
                    height: 36.0,
                };
                let body_start = 100.0 - inset;
                let bounds = match direction {
                    Edge::Bottom => Bounds {
                        x: body_start,
                        y: 142.0,
                        width: 200.0,
                        height: 150.0,
                    },
                    Edge::Top => Bounds {
                        x: body_start,
                        y: 4.0,
                        width: 200.0,
                        height: 90.0,
                    },
                    Edge::Right => Bounds {
                        x: 142.0,
                        y: body_start,
                        width: 150.0,
                        height: 200.0,
                    },
                    Edge::Left => Bounds {
                        x: 4.0,
                        y: body_start,
                        width: 90.0,
                        height: 200.0,
                    },
                };
                let p = DrawerPlacement {tab_presentations:Vec::new(),
                    bounds,
                    anchor,
                    direction,
                    columns: vec![],
                    tile_scale: None,
                    corner_radius: None,
                    color: None,
                };
                let facing = match direction {
                    Edge::Top => [true, true, false, false],
                    Edge::Right => [false, true, true, false],
                    Edge::Bottom => [false, false, true, true],
                    Edge::Left => [true, false, false, true],
                };
                assert_eq!(p.source_corners(anchor), facing);
                assert_eq!(
                    p.source_corners(Bounds {
                        x: 50.0,
                        y: 50.0,
                        width: 150.0,
                        height: 150.0
                    }),
                    [false; 4]
                );
                for (offset, reached) in [(6.0, true), (SURFACE_RADIUS + 1.0, false)] {
                    let padded = if vertical {
                        Bounds {
                            x: anchor.x - offset,
                            width: 200.0,
                            ..anchor
                        }
                    } else {
                        Bounds {
                            y: anchor.y - offset,
                            height: 200.0,
                            ..anchor
                        }
                    };
                    let leading = match direction {
                        Edge::Top | Edge::Left => 0,
                        Edge::Right => 1,
                        Edge::Bottom => 3,
                    };
                    let corners = p.source_corners(padded);
                    assert_eq!(
                        corners[leading], reached,
                        "{direction:?} corner {offset}px before the tile"
                    );
                    assert_eq!(corners.iter().filter(|c| **c).count(), usize::from(reached));
                }
                let c = p.connection().unwrap();
                assert_eq!(c.depth, 6.0);
                assert_eq!(c.length, 36.0);
                assert_eq!(c.radii, [(inset - SURFACE_RADIUS).clamp(0.0, 6.0), 6.0]);
                assert_eq!(
                    c.square_corners.iter().filter(|v| **v).count(),
                    usize::from(inset < SURFACE_RADIUS)
                );
                let [xx, yx, xy, yy, tx, ty] = c.transform;
                let world = |u, v| {
                    [
                        c.bounds.x + xx * u + xy * v + tx,
                        c.bounds.y + yx * u + yy * v + ty,
                    ]
                };
                let near = world(18.0, 0.0);
                let far = world(18.0, c.depth);
                let axis = usize::from(vertical);
                let (expected_near, expected_far) = match direction {
                    Edge::Bottom | Edge::Right => (136.0, 142.0),
                    Edge::Top | Edge::Left => (100.0, 94.0),
                };
                assert_eq!(near[axis], expected_near);
                assert_eq!(far[axis], expected_far);
                assert_eq!(near[1 - axis], 118.0);
                assert_eq!(far[1 - axis], 118.0);
                // Mirror the cross-axis alignment: the other join must disappear.
                let mut mirrored = p.clone();
                if vertical {
                    mirrored.bounds.x = 136.0 + inset - bounds.width;
                } else {
                    mirrored.bounds.y = 136.0 + inset - bounds.height;
                }
                let opposite = mirrored.connection().unwrap();
                assert_eq!(opposite.radii, [6.0, c.radii[0]]);
                // An attached panel has no gap. Its concave shoulders occupy
                // the source strip, and both body corners at the seam are square.
                let mut attached = p.clone();
                let shift = if matches!(direction, Edge::Bottom | Edge::Right) {
                    -WORKSPACE_SPACING
                } else {
                    WORKSPACE_SPACING
                };
                if vertical {
                    attached.bounds.y += shift;
                } else {
                    attached.bounds.x += shift;
                }
                let join = attached.connection().unwrap();
                assert_eq!(join.radii, [inset.min(6.0), 6.0]);
                assert_eq!(join.square_corners.iter().filter(|v| **v).count(), 2);
                assert!(join.bounds.intersection(attached.bounds).is_none());
                if inset != 4.0 {
                    let corners = match direction {
                        Edge::Bottom => [0, 1], Edge::Top => [3, 2],
                        Edge::Right => [0, 3], Edge::Left => [1, 2],
                    };
                    let mut radii = [0.; 4];
                    for i in 0..2 { radii[corners[i]] = -join.radii[i]; }
                    assert_eq!(join.glass(), vec![([
                        join.bounds.x, join.bounds.y, join.bounds.width, join.bounds.height,
                    ], radii)], "{direction:?}/{inset}: an attached connector has no internal alpha seams");
                } else { assert_eq!(join.glass().len(), 3, "partial shoulders keep their exact geometry"); }
                let [xx, yx, xy, yy, tx, ty] = join.transform;
                let far = [
                    join.bounds.x + xx * 18.0 + xy * join.depth + tx,
                    join.bounds.y + yx * 18.0 + yy * join.depth + ty,
                ];
                assert_eq!(far[axis], expected_near);
                assert_eq!(far[1 - axis], 118.0);
            }
        }
    }
    #[test]
    fn floating_drawers_choose_available_side_and_stacked_columns_share_widths() {
        for position in [[20.0, 100.0], [960.0, 720.0]] {
            let mut layout = DockLayout::default();
            layout
                .move_panel(VIEWPORT, Panel::Toolbar, DockTarget::Float { position })
                .unwrap();
            let mut d = drawer(&layout);
            d.columns = vec![vec![Panel::Sizes, Panel::Layers], vec![Panel::Color]];
            assert_eq!(
                d.placed_column_widths(&crate::LayoutResolveInput::new(&layout, None), VIEWPORT).unwrap(),
                [280., 284.]
            );
            let p = d.placement(&layout, VIEWPORT, &[500.0, 200.0]).unwrap();
            contained(&p, VIEWPORT);
            if matches!(p.direction, Edge::Left | Edge::Top) {
                assert_eq!(position[0], 960.0);
            } else {
                assert_eq!(position[0], 20.0);
            }
        }
    }

    #[test]
    fn layers_drawer_scales_from_header_toolbar_and_phone_openers_and_keeps_column_unscaled() {
        let mut layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        let header_layers = layout
            .header
            .zones
            .iter()
            .flat_map(|z| z.iter())
            .find(|item| matches!(item.item, HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Layers } }))
            .expect("Sketch header Layers item")
            .id;
        let header_drawer = ContentDrawer::for_control(
            ToolbarControl::Panel { panel: Panel::Layers },
            DrawerAnchor::Header { id: header_layers },
        )
        .unwrap();
        for (size, expected_w, expected_row, expected_r, expected_thumb, expected_footer) in [
            (HeaderSize::Small, 280.0, 40.0, 26.0, 30.0, 49.0),
            (HeaderSize::Medium, 363.0, 48.0, 35.0, 40.0, 65.0),
            (HeaderSize::Large, 437.0, 60.0, 43.0, 50.0, 81.0),
        ] {
            layout.header.size = size;
            let tile = size.tile();
            layout.header_presentation = HeaderPresentation {
                height: tile + 12.0,
                items: vec![HeaderItemBounds { id: header_layers, bounds: Bounds { x: 600., y: 6., width: tile, height: tile } }], menu: None,
            };
            let scale = header_drawer.tile_scale(&layout, VIEWPORT).expect("header Layers scale");
            assert_eq!(scale.layer_row_height(), expected_row);
            assert_eq!(scale.corner_radius(), expected_r);
            assert_eq!(scale.layer_thumb_size(), expected_thumb);
            assert_eq!(scale.layers_drawer_width(), expected_w);
            assert_eq!(
                header_drawer.placed_column_widths(&crate::LayoutResolveInput::new(&layout, None), VIEWPORT).unwrap(),
                vec![expected_w]
            );
            assert_eq!(header_drawer.footer_height_for(Some(scale)), expected_footer);
        }

        let bar_id = layout
            .add_toolbar(None, "Layers", &[ToolbarControl::Panel { panel: Panel::Layers }])
            .unwrap();
        let tile_id = layout.panel(bar_id).unwrap().tiles()[0].id;
        let tile_drawer = ContentDrawer::for_control(
            ToolbarControl::Panel { panel: Panel::Layers },
            DrawerAnchor::Tile { panel: bar_id, tile: tile_id },
        )
        .unwrap();
        for (style, expected_w, expected_row, expected_r, expected_thumb, expected_icon) in [
            (TileStyle::Small, 280.0, 40.0, 26.0, 30.0, 16.0),
            (TileStyle::Medium, 400.0, 54.0, 39.0, 45.0, 24.0),
            (TileStyle::Large, 520.0, 72.0, 52.0, 60.0, 32.0),
        ] {
            layout.set_tile_style(bar_id, style, VIEWPORT).unwrap();
            let scale = tile_drawer.tile_scale(&layout, VIEWPORT).expect("toolbar Layers scale");
            assert_eq!(scale.layer_row_height(), expected_row);
            assert_eq!(scale.corner_radius(), expected_r);
            assert_eq!(scale.layer_thumb_size(), expected_thumb);
            assert_eq!(scale.icon_size(), expected_icon);
            assert_eq!(scale.layers_drawer_width(), expected_w);
            assert_eq!(
                tile_drawer.placed_column_widths(&crate::LayoutResolveInput::new(&layout, None), VIEWPORT).unwrap(),
                vec![expected_w]
            );
        }

        let mut compact_layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        let tools = [
            ToolbarControl::Panel { panel: Panel::Layers },
            ToolbarControl::Command { command: CommandId::DrawingBrush },
            ToolbarControl::Command { command: CommandId::Sculpt },
            ToolbarControl::Command { command: CommandId::Eraser },
            ToolbarControl::Command { command: CommandId::Select },
            ToolbarControl::Command { command: CommandId::Fill },
            ToolbarControl::Command { command: CommandId::Move },
            ToolbarControl::Command { command: CommandId::Undo },
            ToolbarControl::Command { command: CommandId::Redo },
            ToolbarControl::Color,
        ];
        let compact_bar = compact_layout.add_toolbar(None, "Compact", &tools).unwrap();
        compact_layout.move_panel(VIEWPORT, compact_bar, DockTarget::CompactEdge { edge: Edge::Top, alignment: EdgeAlignment::Center }).unwrap();
        compact_layout.set_tile_style(compact_bar, TileStyle::Large, VIEWPORT).unwrap();
        let compact_tiles = compact_layout.panel(compact_bar).unwrap().tiles();
        let compact_layers = ContentDrawer::for_tile(&compact_layout, TileAnchor { panel: compact_bar, tile: compact_tiles[0].id }).unwrap();
        let compact_brush = ContentDrawer::for_tile(&compact_layout, TileAnchor { panel: compact_bar, tile: compact_tiles[1].id }).unwrap();
        let compact_color = ContentDrawer::for_tile(&compact_layout, TileAnchor { panel: compact_bar, tile: compact_tiles[9].id }).unwrap();
        let compact_vp = [500.0, 700.0];
        assert_eq!(compact_layers.tile_scale(&compact_layout, compact_vp), Some(DrawerScale::from_tile_height(36.0)));
        assert_eq!(compact_brush.tile_scale(&compact_layout, compact_vp), Some(DrawerScale::from_tile_height(36.0)));
        assert_eq!(compact_color.tile_scale(&compact_layout, compact_vp), Some(DrawerScale::from_tile_height(36.0)));
        let compact_input = crate::LayoutResolveInput::new(&compact_layout, None);
        assert_eq!(compact_color.placed_column_widths(&compact_input, compact_vp).unwrap(), vec![DrawerScale::ONE.color_drawer_width()]);
        assert_eq!(compact_layers.placed_column_widths(&compact_input, compact_vp).unwrap(), vec![280.0]);

        let mut paint = WorkspacePreset::Illustrator.layout(Platform::Gtk);
        let group = paint.panel_group(Panel::Layers).unwrap();
        paint.set_column_collapsed(group, true, VIEWPORT).unwrap();
        let col_drawer = ContentDrawer::for_column(&paint, group, Panel::Layers).unwrap();
        assert!(col_drawer.tile_scale(&paint, VIEWPORT).is_none());
        assert_eq!(col_drawer.placed_column_widths(&crate::LayoutResolveInput::new(&paint, None), VIEWPORT).unwrap(), vec![280.0]);

        let phone_layers_tile = paint
            .effective_phone_grid(WorkspacePreset::Illustrator)
            .tiles
            .iter()
            .find(|t| t.kind == PhoneTileKind::Control(ToolbarControl::Panel { panel: Panel::Layers }))
            .expect("phone Layers tile")
            .id;
        let phone_drawer = ContentDrawer::for_control(
            ToolbarControl::Panel { panel: Panel::Layers },
            DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(phone_layers_tile) },
        )
        .unwrap();
        assert_eq!(phone_drawer.tile_scale(&paint, VIEWPORT), Some(PhoneLayout::drawer_scale()));
        let phone_brushes = ContentDrawer::for_picker(
            DrawerPicker::Brush { family: crate::BrushSetFamily::Drawing },
            DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(phone_layers_tile) },
        );
        assert_eq!(phone_brushes.tile_scale(&paint, VIEWPORT), Some(PhoneLayout::drawer_scale()));
    }

    #[test]
    fn every_tile_and_header_opened_drawer_scales_concentrically_and_keeps_joins() {
        let panels = [
            Panel::FilterTypes,
            Panel::ToolSettings,
            Panel::Brushes,
            Panel::Tools,
            Panel::Sizes,
            Panel::Navigator,
            Panel::Proof,
            Panel::Histogram,
            Panel::Stats,
            Panel::Layers,
        ];
        for (style, tile_h, expected_row_r, expected_pad, expected_outer) in [
            (TileStyle::Small, 36.0_f32, 18.0_f32, 8.0_f32, 26.0_f32),
            (TileStyle::Medium, 54.0, 27.0, 12.0, 39.0),
            (TileStyle::Large, 72.0, 36.0, 16.0, 52.0),
        ] {
            let mut layout = DockLayout::default();
            let controls: Vec<_> = panels.iter().map(|&panel| ToolbarControl::Panel { panel }).collect();
            let bar = layout.add_toolbar(None, "Panels", &controls).unwrap();
            layout.set_tile_style(bar, style, [1800.0, 1200.0]).unwrap();
            let input = crate::LayoutResolveInput::new(&layout, None);
            for (idx, &panel) in panels.iter().enumerate() {
                let tile = layout.panel(bar).unwrap().tiles()[idx].id;
                let drawer = ContentDrawer::for_tile(&layout, TileAnchor { panel: bar, tile }).unwrap();
                let scale = drawer.tile_scale(&layout, [1800.0, 1200.0]).expect("toolbar tile scale");
                assert_eq!(scale.row_height(), tile_h, "{style:?}/{panel:?}");
                assert_eq!(scale.row_radius(), expected_row_r, "{style:?}/{panel:?}");
                assert_eq!(scale.padding(), expected_pad, "{style:?}/{panel:?}");
                assert_eq!(scale.corner_radius(), expected_outer, "{style:?}/{panel:?}");
                assert_eq!(scale.corner_radius(), scale.row_radius() + scale.padding());
                let placement = drawer.placement_in(&input, [1800.0, 1200.0], &[300.0], None).unwrap();
                assert_eq!(placement.corner_radius(), expected_outer, "{style:?}/{panel:?}");
                let conn = placement.connection().expect("drawer join");
                assert!(conn.square_corners.iter().any(|&v| v), "{style:?}/{panel:?}");
                assert_eq!(placement.source_corners(Bounds {
                    x: placement.anchor.x - 4.0,
                    y: placement.anchor.y - 4.0,
                    width: placement.anchor.width + 8.0,
                    height: placement.anchor.height + 8.0,
                }), match placement.direction {
                    Edge::Top => [true, true, false, false],
                    Edge::Right => [false, true, true, false],
                    Edge::Bottom => [false, false, true, true],
                    Edge::Left => [true, false, false, true],
                });
            }
        }
        for (size, tile_h, expected_row_r, expected_pad, expected_outer) in [
            (HeaderSize::Small, 36.0_f32, 18.0_f32, 8.0_f32, 26.0_f32),
            (HeaderSize::Medium, 48.0, 24.0, 11.0, 35.0),
            (HeaderSize::Large, 60.0, 30.0, 13.0, 43.0),
        ] {
            let mut layout = DockLayout::default();
            layout.header.size = size;
            layout.header.add(HeaderZone::Left, None, &[
                HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::FilterTypes } },
                HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::ToolSettings } },
            ]).unwrap();
            for panel in [Panel::FilterTypes, Panel::ToolSettings] {
                let id = layout.header.entries().find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Panel { panel } }).unwrap().id;
                layout.header_presentation = HeaderPresentation {
                    height: tile_h + 12.0,
                    items: vec![HeaderItemBounds { id, bounds: Bounds { x: 400.0, y: 6.0, width: tile_h, height: tile_h } }],
                    menu: None,
                };
                let drawer = ContentDrawer::for_header(&layout, id).unwrap();
                let scale = drawer.tile_scale(&layout, [1800.0, 1200.0]).expect("header tile scale");
                assert_eq!(scale.row_height(), tile_h, "{size:?}/{panel:?}");
                assert_eq!(scale.row_radius(), expected_row_r, "{size:?}/{panel:?}");
                assert_eq!(scale.padding(), expected_pad, "{size:?}/{panel:?}");
                assert_eq!(scale.corner_radius(), expected_outer, "{size:?}/{panel:?}");
                let placement = drawer.placement(&layout, [1800.0, 1200.0], &[300.0]).unwrap();
                assert_eq!(placement.corner_radius(), expected_outer, "{size:?}/{panel:?}");
                let conn = placement.connection().expect("header drawer join");
                assert_eq!(conn.square_corners, [true, false, false, false]);
                let shifted = DrawerPlacement {
                    bounds: Bounds { x: placement.anchor.x - (expected_outer + 3.0), ..placement.bounds },
                    ..placement
                };
                let shifted_conn = shifted.connection().unwrap();
                assert_eq!(shifted_conn.square_corners, [false; 4]);
                assert_eq!(shifted_conn.radii, [3.0, 6.0]);
            }
        }
    }

    #[test]
    fn tabbed_and_column_drawer_toolbars_match_tile_radius_plus_inset() {
        let viewport = [1440.0, 900.0];
        for style in [TileStyle::Small, TileStyle::Medium, TileStyle::Large] {
            let mut standalone_layout = DockLayout::default();
            standalone_layout.set_tile_style(Panel::Toolbar, style, viewport).unwrap();
            let resolved = standalone_layout.resolved(viewport).with_panel_bridges();
            let group = resolved.groups.iter().find(|g| g.active == Panel::Toolbar).unwrap();
            assert!(!group.tabs_visible);
            let tile = group.tiles.as_ref().unwrap().tiles[0];
            let tile_r = tile.width.min(tile.height) * 0.5;
            assert_eq!(tile.x, 0.0, "{style:?} standalone inset");
            assert_eq!(group.corner_radii, [tile_r; 4], "{style:?} standalone corners");

            let mut tabbed = DockLayout::default();
            tabbed.set_tile_style(Panel::Toolbar, style, viewport).unwrap();
            let target_group = tabbed.panel_group(Panel::Layers).unwrap();
            tabbed.move_panel(viewport, Panel::Toolbar, DockTarget::Tab { group: target_group, index: None }).unwrap();
            let resolved = tabbed.resolved(viewport).with_panel_bridges();
            let group = resolved.groups.iter().find(|g| g.id == target_group).unwrap();
            assert!(group.tabs_visible);
            assert_eq!(group.active, Panel::Toolbar);
            let tile = group.tiles.as_ref().unwrap().tiles[0];
            let inset = tile.x;
            let tile_r = tile.width.min(tile.height) * 0.5;
            assert_eq!(inset, TOOLBAR_PADDING, "{style:?} tabbed inset");
            assert_eq!(
                group.corner_radii,
                [SURFACE_RADIUS, SURFACE_RADIUS, tile_r + inset, tile_r + inset],
                "{style:?} tabbed corners",
            );

            tabbed.set_column_collapsed(target_group, true, viewport).unwrap();
            let column = tabbed.collapsed_column_for_group(target_group).unwrap();
            tabbed.column_stack_mut(column).drawers = true;
            let drawer = ContentDrawer::for_column(&tabbed, target_group, Panel::Toolbar).unwrap();
            let mut customization = CustomizationState { column_drawers: vec![drawer.clone()], ..Default::default() };
            let phone = crate::PhoneState::default();
            let input = LayoutResolveInput::new(&tabbed, None);
            let placement = drawer.placement_in(&input, viewport, &[400.0], None).unwrap();
            customization.measure_column_drawers(vec![ColumnDrawerMeasurement {
                group: target_group,
                bounds: placement.bounds,
            }]).unwrap();
            let groups = customization.column_drawer_groups(&tabbed, &phone, viewport);
            assert_eq!(groups.len(), 1);
            let tile = groups[0].tiles.as_ref().unwrap().tiles[0];
            let inset = tile.x;
            let tile_r = tile.width.min(tile.height) * 0.5;
            assert_eq!(inset, TOOLBAR_PADDING, "{style:?} column drawer inset");
            assert_eq!(placement.corner_radius(), tile_r + inset, "{style:?} column drawer placement");
            assert_eq!(groups[0].corner_radii, [tile_r + inset; 4], "{style:?} column drawer group");

            tabbed.select_tab(target_group, Panel::Layers).unwrap();
            let layers_drawer = ContentDrawer::for_column(&tabbed, target_group, Panel::Layers).unwrap();
            customization.column_drawers = vec![layers_drawer.clone()];
            let layers_placement = layers_drawer.placement_in(&LayoutResolveInput::new(&tabbed, None), viewport, &[400.0], None).unwrap();
            let layers_groups = customization.column_drawer_groups(&tabbed, &phone, viewport);
            assert_eq!(layers_placement.corner_radius(), SURFACE_RADIUS, "{style:?} non-toolbar column drawer");
            assert_eq!(layers_groups[0].corner_radii, [SURFACE_RADIUS; 4], "{style:?} non-toolbar column group");
        }
    }

    #[test]
    fn phone_drawer_scale_follows_panel_content() {
        let layout = WorkspacePreset::Illustrator.layout(Platform::Android);
        let anchor = DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Sheet };
        let scale = |drawer: &ContentDrawer| (drawer.phone_scale(), drawer.tile_scale(&layout, VIEWPORT));

        for (panel, expected) in [
            (Panel::ToolSettings, PhoneSheetScale::Controls),
            (Panel::Color, PhoneSheetScale::Controls),
            (Panel::Palettes, PhoneSheetScale::Controls),
            (Panel::Sizes, PhoneSheetScale::Controls),
            (Panel::Properties, PhoneSheetScale::Controls),
            (Panel::Layers, PhoneSheetScale::Controls),
            (Panel::Adjustments, PhoneSheetScale::List),
            (Panel::FilterTypes, PhoneSheetScale::List),
            (Panel::Navigator, PhoneSheetScale::Plain),
            (Panel::Proof, PhoneSheetScale::Plain),
            (Panel::Histogram, PhoneSheetScale::Plain),
            (Panel::Waveform, PhoneSheetScale::Plain),
            (Panel::Stats, PhoneSheetScale::Plain),
        ] {
            let drawer = ContentDrawer::for_control(ToolbarControl::Panel { panel }, anchor).unwrap();
            assert_eq!(scale(&drawer), (expected, expected.drawer_scale()), "{panel:?}");
        }

        for picker in [
            DrawerPicker::Brush { family: crate::BrushSetFamily::Drawing },
            DrawerPicker::Filters,
            DrawerPicker::Select,
        ] {
            let drawer = ContentDrawer::for_picker(picker, anchor);
            assert_eq!(scale(&drawer), (PhoneSheetScale::List, Some(PhoneLayout::drawer_scale())), "{picker:?}");
        }
    }
}
