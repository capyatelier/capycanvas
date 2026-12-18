use crate::{Bounds, DockLayout, DrawerPlacement, Edge, ToolbarControl};
use serde::{Deserialize, Serialize};

pub fn phone_window(viewport: [f32; 2]) -> bool { viewport.iter().all(|v| v.is_finite() && *v > 0.) && viewport[0].min(viewport[1]) < 480. }

pub fn phone_ui(source: &str) -> Result<serde_json::Value, String> {
    #[derive(Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    enum Request {
        BarBegin { layout: PhoneLayout, tiles: Vec<crate::ToolbarTile>, point: [f32; 2] },
        BarValid { layout: PhoneLayout, tiles: Vec<crate::ToolbarTile>, contact: PhoneBarContact },
        BarStep { layout: PhoneLayout, tiles: Vec<crate::ToolbarTile>, contact: PhoneBarContact, input: PhoneBarInput },
        MenuInput { #[serde(default)] contact: PhoneMenuContact, route: PhoneMenuRoute, can_back: bool, input: PhoneMenuInput },
        MenuWidth { layout: PhoneLayout, minimum: f32, natural: f32, row_height: f32 },
        MenuGeometry { layout: PhoneLayout, placement: DrawerPlacement, row_height: f32 },
        MenuPlacement { layout: PhoneLayout, viewport: [f32; 2], width: f32, height: f32, row_height: f32 },
        SliderStretchDistance { layout: PhoneLayout },
    }
    use serde_json::json;
    Ok(match serde_json::from_str(source).map_err(|error| error.to_string())? {
        Request::BarBegin { layout, tiles, point } => json!(phone_bar_begin(&layout, &tiles, point)),
        Request::BarValid { layout, tiles, contact } => json!(phone_bar_valid(&layout, &tiles, &contact)),
        Request::BarStep { layout, tiles, mut contact, input } => {
            let reply = phone_bar_step(&layout, &tiles, &mut contact, input); json!({"contact":contact, "reply":reply})
        }
        Request::MenuInput { mut contact, route, can_back, input } => {
            let reply = contact.input(&route, can_back, input); json!({"contact":contact, "reply":reply})
        }
        Request::MenuWidth { layout, minimum, natural, row_height } => json!(layout.menu_width(minimum, natural, row_height)),
        Request::MenuGeometry { layout, placement, row_height } => json!(layout.menu_geometry(&placement, row_height)),
        Request::MenuPlacement { layout, viewport, width, height, row_height } => json!(layout.menu(viewport, width, height, row_height)),
        Request::SliderStretchDistance { layout } => json!(layout.slider_stretch_distance()),
    })
}

pub type CommandSearchPlacement = Bounds;
impl<R: layer_render::CanvasRenderer> crate::UiSession<R> {
    pub fn command_search_placement(&self, viewport: [f32; 2]) -> CommandSearchPlacement {
        self.command_search_placement_in(viewport, Bounds { x: 0., y: 0., width: viewport[0], height: viewport[1] })
    }
    pub fn command_search_placement_in(&self, viewport: [f32; 2], visible: Bounds) -> CommandSearchPlacement {
        let phone = self.phone_layout();
        let area = phone.as_ref().and_then(|phone| phone.work_area.intersection(visible)).unwrap_or(visible);
        if phone.is_some() { crate::COMMAND_SEARCH_STYLE.placement(viewport, area, true) }
        else {
            let mut placement = crate::COMMAND_SEARCH_STYLE.placement([visible.width,visible.height],visible,false);
            placement.x += visible.x;
            placement.y += visible.y;
            placement
        }
    }
}

pub(crate) fn tool_allowed(control: ToolbarControl) -> bool {
    !control.is_component() && control != PhoneLayout::SETTINGS
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhoneState {
    pub(crate) platform: Option<crate::Platform>,
    pub insets: [f32; 4],
    pub corners: [f32; 4],
    pub safe_area: [f32; 4],
    pub keyboard: f32,
    #[serde(skip)]
    pub(crate) keyboard_phone: Option<bool>,
    pub native: [f32; 2],
    pub native_counts: [u32; 2],
    pub movable: bool,
    pub hidden: bool,
    pub menu: bool,
    #[serde(flatten, skip_deserializing)]
    pub menu_navigation: PhoneMenuNavigation,
    pub capy_drag: bool,
    pub swapped: bool,
    pub slider: Option<(ToolbarControl, f32, crate::ToolbarContext)>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PhoneAction {
    Capy,
    MenuSelect { route: PhoneMenuRoute },
    MenuBack { route: PhoneMenuRoute },
    MenuOpen { page: crate::MenuPageId },
    MenuActivate { route: PhoneMenuRoute, action: Box<crate::UiAction> },
    CapyHold,
    CapyDrop { position: [f32; 2] },
    Tool { tile: u32 },
    RemoveTool { tile: u32 },
    InsertTools { before: Option<u32> },
    MoveTool { tile: u32, before: Option<u32> },
    ToolSettings,
    Panel { panel: crate::Panel },
    Picker { picker: crate::DrawerPicker },
    Drawing { id: u64, close: bool },
    SwapSides,
    Slider { control: ToolbarControl, phase: crate::ContactPhase, #[serde(default)] gesture_id: u64 },
    Metrics { native: [f32; 2], native_counts: [u32; 2], insets: [f32; 4], #[serde(default)] corners: [f32; 4], #[serde(default)] safe_area: [f32; 4], #[serde(default)] movable: bool, #[serde(default)] keyboard: f32 },
}
#[derive(Clone, Debug, Serialize)]
pub struct PhoneBarView {
    pub tools: Vec<crate::TileView>,
    pub settings: crate::TileView,
    pub capy: std::sync::Arc<str>,
}
impl crate::UiState {
    pub fn phone_bar(&self) -> Option<PhoneBarView> {
        self.phone.platform.filter(|platform| platform.presents_phone_layout())?;
        self.workspace.layout.phone.as_ref()?;
        Some(PhoneBarView { tools: self.phone_tools(), settings: self.phone_settings(), capy: self.phone.capy_caption(true, &self.localization) })
    }
    pub fn phone_settings(&self) -> crate::TileView {
        let choice = crate::customization::tool_choice_localized(PhoneLayout::SETTINGS, &self.localization);
        let label = choice.label.clone();
        crate::customization::control_view(self, PhoneLayout::SETTINGS, None, None, Default::default(), choice, &label)
    }
    pub fn phone_tools(&self) -> Vec<crate::TileView> {
        self.workspace.layout.phone.iter().flatten().map(|tile| {
            let choice = crate::customization::tool_choice_localized(tile.control, &self.localization);
            let label = choice.label.clone();
            crate::customization::tile_view(self, crate::DrawerAnchor::Phone { anchor: crate::PhoneDrawerAnchor::Tool(tile.id) }, tile, choice, &label)
        }).collect()
    }
}
impl PhoneState {
    pub fn capy_caption(&self, presented: bool, localization: &crate::Localizer) -> std::sync::Arc<str> {
        localization.text(if presented && !self.hidden { crate::MessageId::MENU_MAIN_MENU } else { crate::MessageId::WORKSPACE_HEADER_CAPY })
    }
    pub fn resolve(&self, layout: &DockLayout, viewport: [f32; 2]) -> Option<PhoneLayout> {
        if !self.platform.is_some_and(crate::Platform::presents_phone_layout) { return None; }
        layout.phone.as_ref()?;
        if !self.keyboard_phone.unwrap_or_else(|| phone_window(viewport)) { return None; }
        let scale = (viewport[0].min(viewport[1]) / 320.).min(1.);
        let [left, top, right, bottom] = self.insets.map(|inset| inset.max(8. * scale));
        let end = |r: f32, e: f32| if e >= r { 0. } else { r - (r * r - (r - e).powi(2)).sqrt() };
        let [nw, ne, se, sw] = self.corners;
        let insets = if viewport[0] <= viewport[1] {
            [left.max(end(nw, top)).max(end(sw, bottom)), top,
                right.max(end(ne, top)).max(end(se, bottom)), bottom]
        } else {
            [left, top.max(end(nw, left)).max(end(ne, right)), right,
                bottom.max(end(sw, left)).max(end(se, right))]
        };
        let mut phone = PhoneLayout::place(layout, viewport, insets, self.native, self.native_counts, self.swapped, self.movable)?;
        phone.keyboard = self.keyboard;
        if self.hidden {
            phone.capy_hit = Bounds::default();
            phone.size = Bounds::default();
            phone.strength = Bounds::default();
            phone.settings = Bounds::default();
            phone.settings_hit = Bounds::default();
            phone.tools = [Bounds::default(); PhoneLayout::MAX_TILES];
            phone.tool_hits = [Bounds::default(); PhoneLayout::MAX_TILES];
            phone.chips = [Bounds::default(), phone.capy];
            phone.controls = [Bounds::default(); 2];
            phone.bars = [Bounds::default(); 2];
        }
        Some(phone)
    }
}
impl crate::UiState {
    pub fn phone_presentation(&self, viewport: [f32; 2]) -> Option<PhoneLayout> {
        self.phone.resolve(&self.workspace.layout, viewport)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PhoneLayout {
    #[serde(default)]
    pub keyboard: f32,
    pub tile: f32,
    pub icon: f32,
    pub capy_icon: f32,
    pub edge: Edge,
    pub capy: Bounds,
    pub capy_hit: Bounds,
    pub capy_target: Bounds,
    pub size: Bounds,
    pub strength: Bounds,
    pub settings: Bounds,
    pub settings_hit: Bounds,
    pub tools: [Bounds; PhoneLayout::MAX_TILES],
    pub tool_hits: [Bounds; PhoneLayout::MAX_TILES],
    pub chips: [Bounds; 2],
    pub controls: [Bounds; 2],
    pub bars: [Bounds; 2],
    pub work_area: Bounds,
    pub title: Bounds,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum PhoneBarOutcome { Pending, Held, Dragging, WindowMove, Cancel, Tap(u32), Menu(Option<u32>), Move { tile: u32, before: Option<u32> } }
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PhoneBarInput { Arm, Motion { position: [f32; 2], past_slop: bool }, Finish { position: [f32; 2] } }
#[derive(Serialize)]
pub struct PhoneBarReply { pub outcome: PhoneBarOutcome, pub geometry: Vec<Bounds>, pub lifted: Option<usize> }
pub fn phone_bar_begin(layout: &PhoneLayout, tiles: &[crate::ToolbarTile], point: [f32; 2]) -> Option<PhoneBarContact> {
    let mut contact = PhoneBarContact::begin(layout, point, false)?;
    contact.set_tools(tiles);
    Some(contact)
}
pub fn phone_bar_valid(layout: &PhoneLayout, tiles: &[crate::ToolbarTile], contact: &PhoneBarContact) -> bool { contact.valid(layout, tiles) }
pub fn phone_bar_step(layout: &PhoneLayout, tiles: &[crate::ToolbarTile], contact: &mut PhoneBarContact, input: PhoneBarInput) -> PhoneBarReply {
    if !phone_bar_valid(layout, tiles, contact) { return PhoneBarReply { outcome: contact.cancel(), geometry: Vec::new(), lifted: None }; }
    let outcome = match input {
        PhoneBarInput::Arm => contact.arm(),
        PhoneBarInput::Motion { position, past_slop } => contact.motion(layout, tiles, position, past_slop),
        PhoneBarInput::Finish { position } => contact.finish(layout, tiles, position),
    };
    let geometry = contact.geometry(layout);
    PhoneBarReply { outcome, geometry: geometry[..tiles.len().min(geometry.len())].to_vec(), lifted: contact.lifted() }
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct PhoneBarContact {
    held: bool, dragged: bool, editable: bool, index: Option<usize>,
    origin: [f32; 2], point: [f32; 2], key: Option<(Edge, Bounds, Bounds, Bounds)>, ids: [u32; PhoneLayout::MAX_TILES], dividers: [bool; PhoneLayout::MAX_TILES], count: usize,
}
impl PhoneBarContact {
    pub fn begin(layout: &PhoneLayout, point: [f32; 2], native_button: bool) -> Option<Self> {
        let contains = |b: &Bounds| b.width > 0. && b.height > 0. && b.contains(point[0], point[1]);
        let title = contains(&layout.title);
        (layout.bars.iter().chain(&layout.tool_hits).chain([&layout.capy_hit, &layout.settings_hit, &layout.title]).any(contains)
            && !native_button && ![layout.size, layout.strength].iter().any(contains)).then(|| Self {
                editable: !title && ![layout.capy_hit, layout.settings_hit].iter().any(contains),
                index: if title { None } else { layout.tool_hits.iter().position(contains).or_else(|| layout.tools.iter().position(contains)) }, origin: point, point,
                key: Some((layout.edge, layout.bars[0], layout.work_area, layout.title)), ..Default::default()
            })
    }
    pub fn set_tools(&mut self, tiles: &[crate::ToolbarTile]) {
        self.count = tiles.len().min(PhoneLayout::MAX_TILES);
        for (i, tile) in tiles.iter().take(PhoneLayout::MAX_TILES).enumerate() { self.ids[i] = tile.id; self.dividers[i] = tile.control == ToolbarControl::Divider; }
    }
    pub fn valid<'a>(&self, layout: &PhoneLayout, tiles: impl IntoIterator<Item = &'a crate::ToolbarTile>) -> bool {
        if self.key != Some((layout.edge, layout.bars[0], layout.work_area, layout.title)) { return false; }
        let mut ids = tiles.into_iter().map(|tile| tile.id);
        (0..self.count).all(|i| ids.next() == Some(self.ids[i])) && ids.next().is_none()
    }
    pub fn hold(&mut self) { self.held = true; }
    pub fn arm(&mut self) -> PhoneBarOutcome { self.hold(); if self.editable { PhoneBarOutcome::Menu(self.index.map(|i| self.ids[i])) } else { PhoneBarOutcome::Pending } }
    pub fn cancel(&mut self) -> PhoneBarOutcome { self.key = None; PhoneBarOutcome::Cancel }
    pub fn move_window(&self, past_slop: bool) -> bool { past_slop && !self.held }
    pub fn motion(&mut self, layout: &PhoneLayout, tiles: &[crate::ToolbarTile], point: [f32; 2], past_slop: bool) -> PhoneBarOutcome {
        if !self.valid(layout, tiles) { return PhoneBarOutcome::Cancel; }
        self.point = point;
        if self.move_window(past_slop) { return PhoneBarOutcome::WindowMove; }
        if self.held && self.index.is_some() {
            self.dragged |= past_slop;
            if self.dragged { PhoneBarOutcome::Dragging } else { PhoneBarOutcome::Held }
        } else { PhoneBarOutcome::Pending }
    }
    pub fn lifted(&self) -> Option<usize> { self.index.filter(|_| self.held) }
    fn destination(&self, layout: &PhoneLayout) -> Option<u32> {
        let axis = usize::from(layout.edge != Edge::Top);
        (0..self.count).filter(|i| Some(*i) != self.index).find(|i| {
            let b = layout.tools[*i]; self.point[axis] < if axis == 0 { b.x + b.width / 2. } else { b.y + b.height / 2. }
        }).map(|i| self.ids[i])
    }
    pub fn finish(&mut self, layout: &PhoneLayout, tiles: &[crate::ToolbarTile], point: [f32; 2]) -> PhoneBarOutcome {
        if !self.valid(layout, tiles) { return PhoneBarOutcome::Cancel; }
        self.point = point;
        if self.dragged {
            let b = layout.bars[0]; let t = layout.tile;
            if !(Bounds { x: b.x-t, y: b.y-t, width: b.width+2.*t, height: b.height+2.*t }).contains(point[0],point[1]) { return PhoneBarOutcome::Cancel; }
            return PhoneBarOutcome::Move { tile: self.ids[self.index.unwrap()], before: self.destination(layout) };
        }
        if !self.held { self.index.map_or(PhoneBarOutcome::Pending, |i| PhoneBarOutcome::Tap(self.ids[i])) }
        else { PhoneBarOutcome::Pending }
    }
    pub fn geometry(&self, layout: &PhoneLayout) -> [Bounds; PhoneLayout::MAX_TILES] {
        let mut bounds = layout.tools;
        let Some(source) = self.index.filter(|_| self.held) else { return bounds; };
        let axis = usize::from(layout.edge != Edge::Top);
        let scale = ((if axis == 0 { layout.work_area.width } else { layout.work_area.height }) / 320.).min(1.);
        if self.dragged {
            let mut order: [usize; PhoneLayout::MAX_TILES] = std::array::from_fn(|i| i);
            let target = self.destination(layout).and_then(|id| self.ids[..self.count].iter().position(|v| *v == id)).unwrap_or(self.count);
            if target > source { order[source..target].rotate_left(1); } else { order[target..=source].rotate_right(1); }
            let first = layout.tools[0];
            let mut along = if axis == 0 { first.x } else { first.y } - PhoneLayout::tool_metrics(self.dividers[0], layout.tile, scale).0;
            for &i in &order[..self.count] {
                let (offset, _, advance) = PhoneLayout::tool_metrics(self.dividers[i], layout.tile, scale);
                if axis == 0 { bounds[i].x = along + offset; } else { bounds[i].y = along + offset; }
                along += advance;
            }
            if axis == 0 { bounds[source].x = layout.tools[source].x + self.point[0] - self.origin[0]; }
            else { bounds[source].y = layout.tools[source].y + self.point[1] - self.origin[1]; }
        }
        bounds[source].x -= 2.; bounds[source].y -= 2.; bounds[source].width += 4.; bounds[source].height += 4.;
        bounds
    }
}

impl PhoneLayout {
    pub const MAX_TOOLS: usize = 10;
    pub(crate) const MAX_TILES: usize = Self::MAX_TOOLS * 2 + 1;
    const TOOL_GAP: f32 = 2.;
    const DIVIDER_WIDTH: f32 = 8.;
    fn tool_metrics(divider: bool, tile: f32, scale: f32) -> (f32, f32, f32) {
        let gap = Self::TOOL_GAP * scale;
        if divider { let width = Self::DIVIDER_WIDTH * scale; (-gap, width, width - gap) }
        else { (0., tile, tile + gap) }
    }
    pub const MENU_GAP: f32 = 1.;
    pub const MENU_MIN_WIDTH: f32 = 320.;
    pub const MENU_MAX_WIDTH: f32 = Self::MENU_MIN_WIDTH * 1.5;
    pub const MENU_MARGIN: f32 = 8.;
    pub const MENU_TILE_GAP: f32 = 2.;
    pub const SETTINGS: ToolbarControl = ToolbarControl::Panel { panel: crate::Panel::ToolSettings };
    pub const SLIDERS: [ToolbarControl; 2] = [ToolbarControl::BrushSizeSlider, ToolbarControl::BrushStrengthSlider];
    pub fn slider_stretch_distance(&self) -> f32 { 2. * self.tile }
    fn menu_strip_extent(row_height: f32) -> f32 { row_height.max(1.) + 2. * Self::MENU_MARGIN }
    pub fn menu_width(&self, minimum: f32, natural: f32, row_height: f32) -> f32 {
        if self.edge == Edge::Top { self.bars[0].width }
        else { natural.max(minimum).clamp(Self::MENU_MIN_WIDTH, Self::MENU_MAX_WIDTH).min((self.work_area.width - Self::menu_strip_extent(row_height) - Self::MENU_GAP).max(1.)) }
    }
    pub fn menu(&self, viewport: [f32; 2], width: f32, height: f32, row_height: f32) -> Option<DrawerPlacement> {
        let vertical = self.edge != Edge::Top;
        let strip = Self::menu_strip_extent(row_height) + Self::MENU_GAP;
        self.drawer(self.capy, viewport,
            &[if vertical { width + strip } else { width }],
            &[if vertical { height } else { height + strip }], Self::MENU_GAP)
    }
    pub fn menu_geometry(&self, placement: &DrawerPlacement, row_height: f32) -> PhoneMenuGeometry {
        let Bounds { width, height, .. } = placement.bounds;
        let vertical = self.edge != Edge::Top;
        let tile = row_height.max(1.);
        let extent = Self::menu_strip_extent(row_height);
        let strip = if vertical {
            Bounds { x: if placement.direction == Edge::Left { width - extent } else { 0. }, y: 0., width: extent, height }
        } else { Bounds { x: 0., y: height - extent, width, height: extent } };
        let separator = if vertical {
            Bounds { x: if strip.x == 0. { extent } else { strip.x - Self::MENU_GAP }, y: 0., width: Self::MENU_GAP, height }
        } else { Bounds { x: 0., y: strip.y - Self::MENU_GAP, width, height: Self::MENU_GAP } };
        let list = if vertical {
            Bounds { x: if strip.x == 0. { separator.x + separator.width } else { 0. }, y: 0., width: width - extent - Self::MENU_GAP, height }
        } else { Bounds { x: 0., y: 0., width, height: separator.y } };
        let reversed = !vertical && self.capy.x > self.size.x;
        let buttons = std::array::from_fn(|index| {
            let along = Self::MENU_MARGIN + index as f32 * (tile + Self::MENU_TILE_GAP);
            if vertical { Bounds { x: strip.x + Self::MENU_MARGIN, y: along, width: tile, height: tile } }
            else { Bounds { x: if reversed { width - along - tile } else { along }, y: strip.y + Self::MENU_MARGIN, width: tile, height: tile } }
        });
        PhoneMenuGeometry { list, strip, separator, buttons,
            icon: tile * crate::HeaderSize::Medium.icon() as f32 / crate::HeaderSize::Medium.tile() }
    }
    pub fn anchor(&self, layout: &DockLayout, anchor: crate::PhoneDrawerAnchor) -> Option<Bounds> {
        match anchor {
            crate::PhoneDrawerAnchor::Capy => Some(self.capy),
            crate::PhoneDrawerAnchor::ToolSettings => (!layout.fixed_settings()).then_some(self.settings),
            crate::PhoneDrawerAnchor::Tool(id) => layout.phone.as_ref()?.iter().position(|t| t.id == id).map(|i| self.tools[i]),
        }
    }
    pub fn anchor_hit(&self, layout: &DockLayout, anchor: crate::PhoneDrawerAnchor) -> Option<Bounds> {
        match anchor {
            crate::PhoneDrawerAnchor::Capy => Some(self.capy_target),
            crate::PhoneDrawerAnchor::ToolSettings => Some(self.settings_hit),
            crate::PhoneDrawerAnchor::Tool(id) => layout.phone.as_ref()?.iter().position(|t| t.id == id).map(|i| self.tool_hits[i]),
        }
    }
    pub fn anchor_at(&self, layout: &DockLayout, point: [f32; 2]) -> Option<crate::PhoneDrawerAnchor> {
        if self.settings_hit.contains(point[0], point[1]) { return Some(crate::PhoneDrawerAnchor::ToolSettings); }
        let index = self.tool_hits.iter().position(|hit| hit.contains(point[0], point[1]))?;
        layout.phone.as_ref()?.get(index).map(|tile| crate::PhoneDrawerAnchor::Tool(tile.id))
    }
    pub fn drawer_area(&self, viewport: [f32; 2]) -> Bounds {
        self.drawer_area_for(viewport, 0.0)
    }
    pub fn drawer_area_for(&self, viewport: [f32; 2], clearance: f32) -> Bounds {
        let mut area = if self.edge != Edge::Top {
            Bounds { y: self.bars[0].y, height: self.bars[0].height, ..self.work_area }
        } else {
            Bounds { x: self.bars[0].x, width: self.bars[0].width, ..self.work_area }
        };
        if clearance > 0. {
            let max_bottom = self.work_area.y + self.work_area.height - clearance;
            area.height = area.height.min((max_bottom - area.y).max(1.));
        }
        if self.keyboard > 0. { area.height = area.height.min((viewport[1] - self.keyboard - 8. - area.y).max(1.)); }
        area
    }
    pub fn drawer(&self, anchor: Bounds, viewport: [f32; 2], widths: &[f32], heights: &[f32], gap: f32) -> Option<DrawerPlacement> {
        self.drawer_for(anchor, viewport, widths, heights, gap, 0.0)
    }
    pub fn drawer_for(&self, anchor: Bounds, viewport: [f32; 2], widths: &[f32], heights: &[f32], gap: f32, clearance: f32) -> Option<DrawerPlacement> {
        if !gap.is_finite() || gap < 0. || widths.is_empty() || heights.len() != widths.len()
            || widths.iter().chain(heights).any(|v| !v.is_finite() || *v < 0.) { return None; }
        let vertical = self.edge != Edge::Top;
        let available = self.drawer_area_for(viewport, clearance);
        let mut x = 0.;
        let mut y = 0.;
        let mut row = 0.;
        let mut width: f32 = 0.;
        let mut columns = Vec::with_capacity(widths.len());
        for (&w, &h) in widths.iter().zip(heights) {
            let w = w.min(available.width);
            if x > 0. && x + w > available.width {
                y += row + gap;
                x = 0.;
                row = 0.;
            }
            columns.push(Bounds { x, y, width: w, height: h.max(1.) });
            width = width.max(x + w);
            x += w + gap;
            row = row.max(h.max(1.));
        }
        if !vertical {
            for i in 0..columns.len() {
                if columns.get(i + 1).is_none_or(|next| next.y != columns[i].y) {
                    columns[i].width = available.width - columns[i].x;
                }
            }
            width = available.width;
        }
        let natural_height = y + row;
        let direction = if vertical { if anchor.x < viewport[0] / 2. { Edge::Right } else { Edge::Left } }
            else if anchor.y < viewport[1] / 2. { Edge::Bottom } else { Edge::Top };
        let top = if direction == Edge::Bottom { anchor.y + anchor.height + 8. } else { available.y };
        let bottom = if direction == Edge::Top { (anchor.y - 8.).min(available.y + available.height) } else { available.y + available.height };
        let height = if vertical { available.height } else { natural_height.min((bottom - top).max(1.)) };
        if y > 0. {
            let scale = (height / natural_height).min(1.);
            for column in &mut columns {
                column.y *= scale;
                column.height *= scale;
            }
        } else {
            for column in &mut columns { column.height = height; }
        }
        let x = match direction { Edge::Right => anchor.x + anchor.width + 8., Edge::Left => anchor.x - width - 8., _ => anchor.x.clamp(available.x, available.x + (available.width - width).max(0.)) };
        let y = match direction { Edge::Top => bottom - height, _ => top };
        Some(DrawerPlacement { bounds: Bounds { x, y, width, height }, anchor, direction, columns, tab_presentations: Vec::new(), tile_scale: None })
    }
    pub fn native_control(&self, side: usize, index: u32) -> Option<Bounds> {
        let mut bounds = *self.controls.get(side)?;
        if bounds.width <= 0. || bounds.height <= 0. {
            return None;
        }
        if self.edge == Edge::Top {
            return (index == 0).then_some(bounds);
        }
        bounds.y += index as f32 * self.tile;
        (bounds.y + self.tile <= self.controls[side].y + self.controls[side].height + 0.01)
            .then_some(Bounds { height: self.tile, ..bounds })
    }
    pub fn resolve(layout: &DockLayout, viewport: [f32; 2], insets: [f32; 4], native: [f32; 2],
        native_counts: [u32; 2], swapped: bool, movable: bool) -> Option<Self> {
        if !phone_window(viewport) {
            return None;
        }
        Self::place(layout, viewport, insets, native, native_counts, swapped, movable)
    }
    fn place(layout: &DockLayout, viewport: [f32; 2], insets: [f32; 4], native: [f32; 2],
        native_counts: [u32; 2], swapped: bool, movable: bool) -> Option<Self> {
        let scale = (viewport[0].min(viewport[1]) / 320.).min(1.);
        if scale < 1. {
            let mut p = Self::place(layout, viewport.map(|v| (v / scale).max(320.)), insets.map(|v| v / scale), native, native_counts, swapped, movable)?;
            let scaled = |b: &mut Bounds| { b.x *= scale; b.y *= scale; b.width *= scale; b.height *= scale; };
            for b in [&mut p.capy, &mut p.capy_hit, &mut p.capy_target, &mut p.size, &mut p.strength, &mut p.settings, &mut p.settings_hit, &mut p.work_area, &mut p.title]
                .into_iter().chain(&mut p.tools).chain(&mut p.tool_hits).chain(&mut p.chips).chain(&mut p.controls).chain(&mut p.bars) { scaled(b); }
            p.tile *= scale;
            p.icon *= scale;
            p.capy_icon *= scale;
            return Some(p);
        }
        let vertical = viewport[0] > viewport[1];
        let edge = if vertical { if swapped { Edge::Left } else { Edge::Right } } else { Edge::Top };
        let [left, top, right, bottom] = insets.map(|v| v.max(8.));
        let available = Bounds { x: left, y: top,
            width: (viewport[0] - left - right).max(1.), height: (viewport[1] - top - bottom).max(1.) };
        let tiles = layout.phone.as_deref().unwrap_or(&[]);
        let count = tiles.iter().filter(|t| t.control != ToolbarControl::Divider).count();
        let dividers = tiles.len() - count;
        let native_counts: [u32; 2] = std::array::from_fn(|side| if native[side] > 0. { native_counts[side] } else { 0 });
        let length = if vertical { available.height } else { available.width };
        let side = usize::from(edge == Edge::Right);
        let count_on_bar = if vertical { native_counts[side] } else { native_counts.iter().sum() };
        let reservation = if vertical {
            if count_on_bar > 0 { 8. } else { 0. }
        } else {
            native_counts.iter().filter(|count| **count > 0).count() as f32 * 8.
        };
        let gaps = dividers as f32 * Self::DIVIDER_WIDTH + count.saturating_sub(dividers + 1) as f32 * Self::TOOL_GAP;
        let tile = ((length - reservation - gaps) / (count as u32 + count_on_bar).max(1) as f32)
            .clamp(1., 48.);
        let point = |edge: Edge, along: f32, extent: f32| match edge {
            Edge::Left => Bounds { x: available.x, y: available.y + along, width: tile, height: extent },
            Edge::Right => Bounds { x: available.x + available.width - tile, y: available.y + along, width: tile, height: extent },
            Edge::Top => Bounds { x: available.x + along, y: available.y, width: extent, height: tile },
            Edge::Bottom => Bounds { x: available.x + along, y: available.y + available.height - tile, width: extent, height: tile },
        };
        let other = match edge { Edge::Left => Edge::Right, Edge::Right => Edge::Left, _ => Edge::Bottom };
        let mut controls = [Bounds::default(); 2];
        for (side, &count) in native_counts.iter().enumerate() {
            let width = count as f32 * tile;
            if count > 0 {
                controls[side] = if vertical {
                    point(if side == 0 { Edge::Left } else { Edge::Right }, 0., native_counts[side] as f32 * tile)
                } else {
                    point(edge, if side == 0 { 0. } else { length - width }, width)
                };
            }
        }
        let start = if vertical { native_counts[side] as f32 * tile } else { native_counts[0] as f32 * tile };
        let mut along = if start > 0. { start + 8. } else { 0. };
        let mut tools = [Bounds::default(); PhoneLayout::MAX_TILES];
        let tool_start = along;
        for (i, t) in tiles.iter().enumerate().take(tools.len()) {
            let (offset, extent, advance) = Self::tool_metrics(t.control == ToolbarControl::Divider, tile, 1.);
            tools[i] = point(edge, along + offset, extent);
            along += advance;
        }
        let capy_start = if vertical {
            let n = native_counts[usize::from(other == Edge::Right)] as f32 * tile;
            if n > 0. { n + 8. } else { 0. }
        } else {
            0.
        };
        let mut capy = point(other, capy_start, tile);
        let has_settings = !layout.fixed_settings();
        let reserved = tile * if has_settings { 2. } else { 1. } + if has_settings { 6. } else { 4. };
        let slider = (length - capy_start - reserved).max(2.) / 2.;
        let mut size = point(other, capy_start + tile + 2., slider);
        let mut strength = point(other, capy_start + tile + 4. + slider, slider);
        let mut settings = if has_settings { point(other, length - tile, tile) } else { Bounds::default() };
        let mut chips = [if count > 0 { point(edge, tool_start, along - tool_start - Self::TOOL_GAP) } else { Bounds::default() },
            point(other, capy_start, length - capy_start)];
        if !vertical && swapped {
            for b in [&mut capy, &mut size, &mut strength, &mut settings, &mut chips[1]] {
                if b.width > 0. {
                    b.x = available.x + available.width - (b.x - available.x) - b.width;
                }
            }
        }
        let bars = [point(edge, 0., length), point(other, 0., length)];
        let work_area = if vertical {
            Bounds { x: left + tile + 8., y: 0., width: (viewport[0] - left - right - 2. * tile - 16.).max(1.), height: viewport[1] }
        } else {
            Bounds { x: 0., y: top + tile + 8., width: viewport[0], height: (viewport[1] - top - bottom - 2. * tile - 16.).max(1.) }
        };
        let hit = |b: Bounds, edge: Edge| {
            if b.width <= 0. { return Bounds::default(); }
            let x = (b.x - 1.).max(0.);
            let y = (b.y - 1.).max(0.);
            match edge {
                Edge::Top => Bounds { x, y: 0., width: (b.x + b.width + 1.).min(viewport[0]) - x, height: b.y + b.height },
                Edge::Bottom => Bounds { x, y: b.y, width: (b.x + b.width + 1.).min(viewport[0]) - x, height: viewport[1] - b.y },
                Edge::Left => Bounds { x: 0., y, width: b.x + b.width, height: (b.y + b.height + 1.).min(viewport[1]) - y },
                Edge::Right => Bounds { x: b.x, y, width: viewport[0] - b.x, height: (b.y + b.height + 1.).min(viewport[1]) - y },
            }
        };
        Some(Self { keyboard: 0., tile, icon: tile * crate::HeaderSize::Medium.icon() as f32 / 48., capy_icon: tile * 440. / 512.,
            edge, capy, capy_hit: hit(capy, other), capy_target: hit(capy, other), size, strength, settings, settings_hit: hit(settings, other), tools,
            tool_hits: std::array::from_fn(|i| if tiles.get(i).is_some_and(|t| t.control != ToolbarControl::Divider) { hit(tools[i], edge) } else { Bounds::default() }),
            chips, controls, bars, title: if movable && vertical { Bounds { x: work_area.x, y: 0., width: work_area.width, height: 24. } } else { Bounds::default() }, work_area })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phone_bar_contacts_keep_sliders_buttons_and_holds_out_of_window_movement() {
        let layout = crate::WorkspacePreset::Illustrator.layout(crate::Platform::Gtk);
        let sketch = crate::WorkspacePreset::Painter.layout(crate::Platform::Gtk);
        for viewport in [[320., 568.], [412., 891.], [891., 412.]] {
            for swapped in [false, true] {
                let p = PhoneLayout::resolve(&layout, viewport, [0.; 4], [0., 48.], [0, 1], swapped, false).unwrap();
                let center = |b: Bounds| [b.x + b.width * 0.5, b.y + b.height * 0.5];
                for b in p.tools.into_iter().filter(|b| b.width > 0.).chain([p.capy, p.settings]) {
                    let mut contact = PhoneBarContact::begin(&p, center(b), false).unwrap();
                    assert!(!contact.move_window(false));
                    assert!(contact.move_window(true));
                    contact.hold();
                    assert!(!contact.move_window(true));
                }
                for b in [p.size, p.strength, p.work_area] { assert!(PhoneBarContact::begin(&p, center(b), false).is_none()); }
                for b in p.controls.into_iter().filter(|b| b.width > 0.) {
                    assert!(PhoneBarContact::begin(&p, center(b), true).is_none());
                    assert!(PhoneBarContact::begin(&p, center(b), false).is_some(), "native gaps belong to the bar");
                }
                assert_eq!(p.anchor(&layout, crate::PhoneDrawerAnchor::ToolSettings), Some(p.settings));
                assert!(p.settings.intersection(p.size).is_none() && p.settings.intersection(p.strength).is_none());
                assert!(p.chips[1].contains(p.capy.x, p.capy.y));
                let length = if p.edge == Edge::Top { p.size.width } else { p.size.height };
                assert!(length >= 90., "the fixed settings tile preserves a usable slider at {viewport:?}");
                let s = PhoneLayout::resolve(&sketch, viewport, [0.; 4], [0., 48.], [0, 1], swapped, false).unwrap();
                assert_eq!(s.settings, Bounds::default());
                assert_eq!(s.settings_hit, Bounds::default());
                assert_eq!(s.anchor(&sketch, crate::PhoneDrawerAnchor::ToolSettings), None);
                let sketch_length = if s.edge == Edge::Top { s.size.width } else { s.size.height };
                assert!(sketch_length > length);
            }
        }
    }
    #[test]
    fn hidden_phone_keeps_capy_and_reallocates_its_existing_chip() {
        let layout = crate::WorkspacePreset::Painter.layout(crate::Platform::Gtk);
        for viewport in [[412., 891.], [891., 412.], [280., 280.], [280., 560.], [560., 280.]] {
            for swapped in [false, true] {
                let state = PhoneState { platform: Some(crate::Platform::Gtk), swapped, movable: true, ..Default::default() };
                let visible = state.resolve(&layout, viewport).unwrap();
                let hidden = PhoneState { hidden: true, ..state }.resolve(&layout, viewport).unwrap();
                assert_eq!(hidden.title, visible.title);
                assert_eq!(hidden.capy, visible.capy);
                assert_eq!(hidden.capy_target, visible.capy_target);
                assert_eq!(hidden.capy_hit, Bounds::default());
                for bounds in visible.tool_hits.iter().chain(&visible.bars).chain([&visible.capy_hit, &visible.settings_hit]) {
                    let point = [bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.];
                    assert!(PhoneBarContact::begin(&hidden, point, false).is_none());
                }
                assert_eq!(hidden.chips[1], visible.capy);
                assert!(hidden.tools.iter().chain(&hidden.tool_hits).chain(&hidden.controls).chain(&hidden.bars)
                    .chain([&hidden.chips[0], &hidden.size, &hidden.strength, &hidden.settings, &hidden.settings_hit])
                    .all(|b| *b == Bounds::default()));
            }
        }
    }
    #[test]
    fn movable_phone_titles_cover_only_landscape_canvas_and_scale_below_320() {
        let layout = crate::WorkspacePreset::Painter.layout(crate::Platform::Gtk);
        for swapped in [false, true] {
            let state = PhoneState { platform: Some(crate::Platform::Gtk), swapped, movable: true, ..Default::default() };
            for (viewport, title) in [
                ([891., 412.], Bounds { x: 16. + 380. / 9., y: 0., width: 891. - 2. * (16. + 380. / 9.), height: 24. }),
                ([560., 280.], Bounds { x: 42., y: 0., width: 476., height: 21. }),
            ] {
                let phone = state.resolve(&layout, viewport).unwrap();
                assert_eq!(phone.title, title, "{viewport:?}/{swapped}");
                assert_eq!(phone.title.x, phone.work_area.x);
                assert_eq!(phone.title.width, phone.work_area.width);
                assert_eq!(PhoneState { movable: false, ..state.clone() }.resolve(&layout, viewport).unwrap().title, Bounds::default());
            }
            for viewport in [[412., 891.], [280., 560.], [280., 280.]] {
                assert_eq!(state.resolve(&layout, viewport).unwrap().title, Bounds::default());
            }
        }
    }
    #[test]
    fn phone_geometry_matrix() {
        let layout = crate::WorkspacePreset::Painter.layout(crate::Platform::Gtk);
        for preset in crate::WorkspacePreset::ALL { assert!(!preset.phone_controls().contains(&ToolbarControl::Divider)); }
        let paint = crate::WorkspacePreset::Illustrator.phone_controls();
        let position = |control| paint.iter().position(|value| *value == control).unwrap();
        let fill = position(ToolbarControl::ToolSlot { slot: crate::ToolSlotId::Bucket });
        assert_eq!(fill, position(ToolbarControl::Command { command: crate::CommandId::Eraser }) + 1);
        assert_eq!(position(ToolbarControl::Panel { panel: crate::Panel::Layers }), fill + 1);
        for (short, long, expected) in [
            (412., 891., 380. / 9.),
            (375., 667., 343. / 9.),
            (360., 780., 328. / 9.),
            (320., 568., 32.),
            (320., 320., 32.),
            (280., 280., 28.),
            (280., 560., 28.),
        ] {
            for viewport in [[short, long], [long, short]] {
                for insets in [[0.; 4], [30., 0., 0., 0.], [59., 0., 59., 0.], [0., 59., 0., 34.]] {
                    for (native, native_counts) in [
                        ([0.; 2], [0; 2]),
                        ([48., 0.], [1, 0]),
                        ([0., 48.], [0, 1]),
                        ([144., 0.], [3, 0]),
                        ([0., 144.], [0, 3]),
                        ([96., 48.], [2, 1]),
                        ([48., 96.], [1, 2]),
                    ] {
                        for swapped in [false, true] {
                            let p = PhoneLayout::resolve(
                                &layout,
                                viewport,
                                insets,
                                native,
                                native_counts,
                                swapped,
                                false,
                            )
                            .unwrap();
                            if insets == [0.; 4] && native == [0.; 2] {
                                assert!((p.tile - expected).abs() < 0.01);
                            }
                            assert!(p.work_area.width > 0. && p.work_area.height > 0.);
                            let sliders = [p.size, p.strength, p.settings];
                            for (chip, contents) in [
                                (p.chips[0], p.tools.as_slice()),
                                (p.chips[1], sliders.as_slice()),
                            ] {
                                for b in contents.iter().filter(|b| b.width > 0.) {
                                    assert!(b.x >= chip.x - 0.001 && b.y >= chip.y - 0.001);
                                    assert!(b.x + b.width <= chip.x + chip.width + 0.001);
                                    assert!(b.y + b.height <= chip.y + chip.height + 0.001);
                                }
                                for controls in p.controls { assert!(chip.intersection(controls).is_none()); }
                            }
                            let gap = if viewport[0] > viewport[1] {
                                p.size.y - p.capy.y - p.capy.height
                            } else if swapped {
                                p.capy.x - p.size.x - p.size.width
                            } else {
                                p.size.x - p.capy.x - p.capy.width
                            };
                            assert!((gap - 2. * (short / 320.).min(1.)).abs() < 0.01, "Size follows Capy: {viewport:?} {gap}");
                            let gap = if viewport[0] > viewport[1] {
                                p.strength.y - p.size.y - p.size.height
                            } else if swapped {
                                p.size.x - p.strength.x - p.strength.width
                            } else {
                                p.strength.x - p.size.x - p.size.width
                            };
                            assert!((gap - 2. * (short / 320.).min(1.)).abs() < 0.01);
                            if viewport[0] > viewport[1] {
                                for (side, &count) in native_counts.iter().enumerate() {
                                    for index in 0..count {
                                        let slot = p.native_control(side, index).unwrap();
                                        assert_eq!((slot.width, slot.height), (p.tile, p.tile));
                                        assert!(slot.intersection(p.capy).is_none());
                                        assert!(slot.intersection(p.size).is_none());
                                        assert!(slot.intersection(p.strength).is_none());
                                    }
                                    assert!(p.native_control(side, count).is_none());
                                }
                            } else {
                                for side in 0..2 {
                                    let slot = p.native_control(side, 0);
                                    if native[side] == 0. {
                                        assert!(slot.is_none());
                                    } else {
                                        let slot = slot.unwrap();
                                        assert!((slot.width - native_counts[side] as f32 * p.tile).abs() < 0.0001);
                                        assert!((slot.height - p.tile).abs() < 0.0001);
                                    }
                                    assert!(p.native_control(side, 1).is_none());
                                }
                            }
                            for b in p.tools.iter().filter(|b| b.width > 0.) {
                                assert!(b.x >= insets[0] && b.y >= insets[1]);
                                assert!(
                                    b.x + b.width <= viewport[0] - insets[2] + 0.01
                                        && b.y + b.height <= viewport[1] - insets[3] + 0.01
                                );
                                for c in p.controls {
                                    assert!(
                                        b.intersection(c).is_none(),
                                        "{viewport:?} {insets:?} {native:?} {swapped}: {b:?} {c:?}"
                                    );
                                }
                            }
                            assert!(p.icon > 0. && p.icon <= p.tile);
                            assert!(p.capy_icon > 0. && p.capy_icon <= p.tile);
                            let capy_edge = match p.edge {
                                Edge::Left => Edge::Right,
                                Edge::Right => Edge::Left,
                                _ => Edge::Bottom,
                            };
                            for (visual, hit, edge) in p.tools.iter().zip(&p.tool_hits)
                                .filter(|(_, hit)| hit.width > 0.)
                                .map(|(visual, hit)| (*visual, *hit, p.edge))
                                .chain(std::iter::once((p.capy, p.capy_hit, capy_edge)))
                                .filter(|(visual, _, _)| visual.width > 0.) {
                                assert!(hit.contains(visual.x + visual.width / 2., visual.y + visual.height / 2.));
                                assert!(hit.x >= 0. && hit.y >= 0.);
                                assert!(hit.x + hit.width <= viewport[0] + 0.01);
                                assert!(hit.y + hit.height <= viewport[1] + 0.01);
                                assert!(match edge {
                                    Edge::Left => hit.x + hit.width <= visual.x + visual.width + 0.01,
                                    Edge::Right => hit.x >= visual.x - 0.01,
                                    Edge::Top => hit.y + hit.height <= visual.y + visual.height + 0.01,
                                    Edge::Bottom => hit.y >= visual.y - 0.01,
                                });
                            }
                        }
                    }
                }
            }
        }
        assert!(
            PhoneLayout::resolve(&layout, [480., 900.], [0.; 4], [0.; 2], [0; 2], false, false).is_none()
        );
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhoneMenuNavigation { stack: Vec<PhoneMenuRoute> }
impl serde::Serialize for PhoneMenuNavigation {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("PhoneMenuNavigation", 2)?;
        state.serialize_field("menu_route", &self.current())?;
        state.serialize_field("menu_parent", &self.parent())?;
        state.end()
    }
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhoneMenuContact {
    swipe_axis: Option<crate::Axis>,
    swipe_progress: f32,
    can_back: bool,
    swipe_route: Option<PhoneMenuRoute>,
    contact: Option<(PhoneMenuRoute, PhoneMenuHit)>,
    velocity: Option<(f32, u32, f32)>,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "position", rename_all = "snake_case")]
pub enum PhoneMenuHit { Back, Row([u32; 2]), Close([u32; 2]), Strip(u32), Switcher, SwitcherChoice(u32), SwitcherOptions }
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct PhoneMenuSettle { pub action: Option<PhoneAction>, pub duration_ms: u32 }
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PhoneMenuInput {
    Press { hit: PhoneMenuHit }, CancelPress, Release { hit: PhoneMenuHit, inside: bool },
    BeginSwipe { time_ms: u32 },
    Swipe { delta: [f32; 2], width: f32, past_slop: bool, rtl: bool, time_ms: u32 },
    EndSwipe { width: f32, rtl: bool, time_ms: u32 },
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenuReply {
    pub accepted: bool,
    pub swipe: Option<PhoneMenuSwipe>,
    pub settle: Option<PhoneMenuSettle>,
}
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct PhoneMenuGeometry {
    pub list: Bounds,
    pub strip: Bounds,
    pub separator: Bounds,
    pub buttons: [Bounds; 6],
    pub icon: f32,
}
#[derive(Clone, Debug, PartialEq)]
struct PhoneMenuPage {
    pub route: PhoneMenuRoute,
    pub parent: Option<PhoneMenuRoute>,
    pub menu: crate::ContextMenu,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PhoneMenuRoute {
    pub page: Option<crate::MenuPageId>,
    pub path: Vec<[u32; 2]>,
}
impl PhoneMenuRoute {
    pub fn name(&self) -> String {
        let root = match self.page {
            None => "main".into(),
            Some(crate::MenuPageId::Drawings) => "drawings".into(),
            Some(crate::MenuPageId::Workspaces) => "workspaces".into(),
            Some(crate::MenuPageId::OneFingerDrag) => "one-finger-drag".into(),
            Some(crate::MenuPageId::Application(menu)) => format!("application-{menu:?}").to_ascii_lowercase(),
        };
        self.path.iter().flatten().fold(root, |name, index| format!("{name}-{index}"))
    }
    fn child(&self, position: [usize; 2], item: &crate::ContextMenuItem) -> Self {
        if let Some(page) = item.page { return Self { page: Some(page), path: Vec::new() }; }
        let mut next = self.clone(); next.path.push(position.map(|index| index as u32)); next
    }
}
impl PhoneMenuNavigation {
    pub fn current(&self) -> PhoneMenuRoute { self.stack.last().cloned().unwrap_or_default() }
    pub fn parent(&self) -> Option<PhoneMenuRoute> { (!self.stack.is_empty()).then(|| self.stack.iter().rev().nth(1).cloned().unwrap_or_default()) }
    pub(crate) fn clear(&mut self) { self.stack.clear(); }
    pub fn is_root(&self) -> bool { self.stack.is_empty() }
    pub fn depth(&self) -> usize { self.stack.len() }
    fn pages(menu: &crate::ContextMenu) -> Vec<PhoneMenuPage> {
        fn visit(menu: crate::ContextMenu, route: PhoneMenuRoute, parent: Option<PhoneMenuRoute>, out: &mut Vec<PhoneMenuPage>) {
            out.push(PhoneMenuPage { route: route.clone(), parent, menu: menu.clone() });
            for (s, section) in menu.sections.into_iter().enumerate() {
                for (i, item) in section.into_iter().enumerate() {
                    if item.action.is_none() && item.enabled && !item.sections.is_empty() {
                        let next = route.child([s, i], &item);
                        visit(crate::ContextMenu { title: item.label, sections: item.sections }, next, Some(route.clone()), out);
                    }
                }
            }
        }
        let mut pages = Vec::new();
        visit(menu.clone(), PhoneMenuRoute::default(), None, &mut pages);
        pages
    }
    fn select_routes<'a>(&mut self, pages: impl Iterator<Item = (&'a PhoneMenuRoute, Option<&'a PhoneMenuRoute>)>, route: &PhoneMenuRoute) -> bool {
        let pages = pages.collect::<Vec<_>>();
        if !pages.iter().any(|(id, _)| *id == route) { return false; }
        let mut current = route;
        let mut stack = Vec::new();
        while *current != PhoneMenuRoute::default() {
            let Some(parent) = pages.iter().find(|(id, _)| *id == current).and_then(|(_, parent)| *parent) else { return false; };
            stack.push(current.clone()); current = parent;
            if stack.len() > pages.len() { return false; }
        }
        self.stack = stack.into_iter().rev().collect();
        true
    }
    pub(crate) fn back(&mut self) -> bool { self.stack.pop().is_some() }
    pub(crate) fn select_menu(&mut self, menu: &PhoneMenu, route: &PhoneMenuRoute) -> bool {
        let mut pages = Self::pages(&menu.list).into_iter().map(|page| (page.route, page.parent)).collect::<Vec<_>>();
        for page in [crate::MenuPageId::Drawings, crate::MenuPageId::OneFingerDrag] {
            pages.push((PhoneMenuRoute { page: Some(page), path: Vec::new() }, Some(PhoneMenuRoute::default())));
        }
        self.select_routes(pages.iter().map(|(route, parent)| (route, parent.as_ref())), route)
    }
    pub(crate) fn retain(&mut self, menu: Option<&PhoneMenu>) -> bool {
        let before = self.stack.clone();
        if let Some(menu) = menu {
            while !self.select_menu(menu, &self.current()) { if !self.back() { break; } }
        } else { self.clear(); }
        self.stack != before
    }
}
impl PhoneMenuContact {
    pub fn input(&mut self, route: &PhoneMenuRoute, can_back: bool, input: PhoneMenuInput) -> PhoneMenuReply {
        let mut reply = PhoneMenuReply { accepted: false, swipe: None, settle: None };
        match input {
            PhoneMenuInput::Press { hit } => self.press(route, hit),
            PhoneMenuInput::CancelPress => self.cancel_press(),
            PhoneMenuInput::Release { hit, inside } => reply.accepted = self.release(route, &hit, inside),
            PhoneMenuInput::BeginSwipe { time_ms } => self.begin_swipe_at(route, time_ms, can_back),
            PhoneMenuInput::Swipe { delta, width, past_slop, rtl, time_ms } => reply.swipe = Some(self.sample_swipe(delta, width, past_slop, rtl, time_ms)),
            PhoneMenuInput::EndSwipe { width, rtl, time_ms } => reply.settle = Some(self.release_swipe(route, time_ms, width, rtl)),
        }
        reply
    }
    pub fn press(&mut self, route: &PhoneMenuRoute, hit: PhoneMenuHit) { self.contact = Some((route.clone(), hit)); }
    pub fn cancel_press(&mut self) { self.contact = None; }
    pub fn release(&mut self, route: &PhoneMenuRoute, hit: &PhoneMenuHit, inside: bool) -> bool {
        self.contact.take().is_some_and(|(page, pressed)| inside && page == *route && pressed == *hit)
    }
    pub fn begin_swipe(&mut self) { self.can_back = false; self.swipe_axis = None; self.swipe_progress = 0.; self.velocity = None; self.swipe_route = None; }
    pub fn begin_swipe_at(&mut self, route: &PhoneMenuRoute, time_ms: u32, can_back: bool) { self.begin_swipe(); self.can_back = can_back; self.swipe_route = Some(route.clone()); self.velocity = Some((0., time_ms, 0.)); }
    pub fn sample_swipe(&mut self, delta: [f32; 2], width: f32, past_slop: bool, rtl: bool, time_ms: u32) -> PhoneMenuSwipe {
        let result = self.swipe(delta, width, past_slop, rtl);
        if matches!(result, PhoneMenuSwipe::Back(_)) {
            let (last, previous, speed) = self.velocity.unwrap_or((delta[0], time_ms, 0.));
            let elapsed = time_ms.wrapping_sub(previous);
            self.velocity = Some((delta[0], time_ms, if elapsed > 0 { (delta[0] - last) * 1000. / elapsed as f32 } else { speed }));
        }
        result
    }
    pub fn release_swipe(&mut self, route: &PhoneMenuRoute, time_ms: u32, width: f32, rtl: bool) -> PhoneMenuSettle {
        let velocity = self.velocity.filter(|(_, time, _)| time_ms.wrapping_sub(*time) <= 150)
            .map_or(0., |(_, _, speed)| speed * if rtl { -1. } else { 1. } / width.max(1.));
        let current = self.swipe_route.as_ref() == Some(route);
        let complete = self.end_swipe(velocity) && current;
        PhoneMenuSettle { action: complete.then(|| PhoneAction::MenuBack { route: route.clone() }), duration_ms: 150 }
    }
    pub fn swipe(&mut self, delta: [f32; 2], width: f32, past_slop: bool, rtl: bool) -> PhoneMenuSwipe {
        if past_slop { self.cancel_press(); }
        if !self.can_back { return if past_slop { PhoneMenuSwipe::Scroll } else { PhoneMenuSwipe::Pending }; }
        let along = delta[0] * if rtl { -1. } else { 1. };
        if self.swipe_axis.is_none() && past_slop {
            self.swipe_axis = Some(if along > delta[1].abs() { crate::Axis::Horizontal } else { crate::Axis::Vertical });
        }
        match self.swipe_axis {
            None => PhoneMenuSwipe::Pending,
            Some(crate::Axis::Vertical) => PhoneMenuSwipe::Scroll,
            Some(crate::Axis::Horizontal) => {
                self.swipe_progress = (along / width.max(1.)).clamp(0., 1.);
                PhoneMenuSwipe::Back(self.swipe_progress)
            }
        }
    }
    pub fn end_swipe(&mut self, velocity: f32) -> bool {
        let complete = self.swipe_axis == Some(crate::Axis::Horizontal)
            && (self.swipe_progress >= 0.3 || velocity > 0.5);
        self.begin_swipe();
        complete
    }
}
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
#[serde(tag = "kind", content = "progress", rename_all = "snake_case")]
pub enum PhoneMenuSwipe { Pending, Scroll, Back(f32) }
#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenu {
    pub strip: Vec<crate::ContextMenuItem>,
    pub list: crate::ContextMenu,
    pub finger: crate::ContextMenu,
    pub switcher: Option<PhoneMenuSwitcher>,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenuSwitcher {
    pub label: String,
    pub action: crate::UiAction,
    pub choices: Vec<crate::ContextMenuItem>,
    pub options: crate::ContextMenuItem,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenuRow {
    pub label: String,
    pub icon: Option<std::sync::Arc<str>>,
    pub selected: Option<bool>,
    pub action: Option<crate::UiAction>,
    pub enabled: bool,
    pub hint: String,
    pub bindings: Vec<crate::NativeKeyBinding>,
    pub is_heading: bool,
    pub target: Option<PhoneMenuRoute>,
    pub close: Option<PhoneMenuClose>,
    pub count: String,
    pub ellipsis: PhoneMenuEllipsis,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneMenuEllipsis { End, Middle }
#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenuClose { pub action: crate::UiAction, pub label: String }
#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenuPageView {
    pub id: PhoneMenuRoute,
    pub parent: Option<PhoneMenuRoute>,
    pub title: String,
    pub checks: bool,
    pub sections: Vec<Vec<PhoneMenuRow>>,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenuView {
    pub strip: Vec<crate::ContextMenuItem>,
    pub switcher: Option<PhoneMenuSwitcher>,
    pub pages: Vec<PhoneMenuPageView>,
    pub close_width: f32,
}
impl PhoneMenu {
    pub fn view(&self, drawings: &crate::DrawingSelector, platform: crate::Platform, localization: &crate::Localizer) -> PhoneMenuView {
        let mut menu = self.list.clone();
        menu.sections.insert(0, vec![drawings.page.clone()]);
        let mut pages = PhoneMenuNavigation::pages(&menu);
        pages.push(PhoneMenuPage { route: PhoneMenuRoute { page: Some(crate::MenuPageId::OneFingerDrag), path: Vec::new() },
            parent: Some(PhoneMenuRoute::default()), menu: self.finger.clone() });
        let pages = pages.into_iter().map(|page| {
            let sections = page.menu.sections.into_iter().enumerate().map(|(s, section)| section.into_iter().enumerate().map(|(i, mut item)| {
                let target = (item.action.is_none() && item.enabled && !item.sections.is_empty()).then(|| page.route.child([s, i], &item));
                let close = match item.action {
                    Some(crate::UiAction::Phone { action: PhoneAction::Drawing { id, close: false } }) => Some(PhoneMenuClose { action: crate::UiAction::Phone { action: PhoneAction::Drawing { id, close: true } }, label: item.hint.clone() }),
                    _ => None,
                };
                let count = if item.page == Some(crate::MenuPageId::Drawings) {
                    item.label = drawings.label.clone(); drawings.count.clone()
                } else { String::new() };
                item.bindings.retain(|binding| binding.chord.available(platform));
                item.bindings.truncate(1);
                let hint = item.bindings.first().map(|binding| binding.localized_label(platform, localization)).unwrap_or_default();
                let is_heading = item.is_heading();
                let action = item.action.map(|action| if page.route.page == Some(crate::MenuPageId::Drawings) { action }
                    else { crate::UiAction::Phone { action: PhoneAction::MenuActivate { route: page.route.clone(), action: Box::new(action) } } });
                PhoneMenuRow { is_heading, label: item.label,
                    icon: item.icon, selected: item.selected, action, enabled: item.enabled,
                    hint: if close.is_some() { String::new() } else { hint }, bindings: item.bindings, target,
                    ellipsis: if close.is_some() { PhoneMenuEllipsis::Middle } else { PhoneMenuEllipsis::End }, close, count }
            }).collect::<Vec<_>>()).collect::<Vec<_>>();
            PhoneMenuPageView { id: page.route, parent: page.parent, title: page.menu.title,
                checks: sections.iter().flatten().any(|row| row.selected.is_some()), sections }
        }).collect();
        let switcher = self.switcher.clone().map(|mut switcher| {
            for choice in &mut switcher.choices {
                choice.action = choice.action.take().map(|action| crate::UiAction::Phone {
                    action: PhoneAction::MenuActivate { route: PhoneMenuRoute::default(), action: Box::new(action) } });
            }
            switcher
        });
        PhoneMenuView { strip: self.strip.clone(), switcher, pages, close_width: 34. }
    }
}

impl<R: layer_render::CanvasRenderer> crate::UiSession<R> {
    pub fn phone_menu(&self) -> Option<PhoneMenu> {
        self.phone_layout()?;
        let mut primary = self.application_menu(crate::ApplicationMenu::Primary);
        let mut sections = primary.sections.split_off(2);
        if self.state().workspace.layout.fixed_settings() {
            let tiles = self.state().workspace.layout.phone.as_deref().unwrap_or(&[]);
            let has_picker = |picker| tiles.iter().any(|t| t.control.drawer_picker_in(true) == Some(picker));
            let mut pickers = Vec::new();
            if !has_picker(crate::DrawerPicker::Select) {
                let cmd = self.command(crate::CommandId::Select);
                let mut item = crate::ContextMenuItem::command(
                    cmd.label.to_string(),
                    crate::UiAction::Phone { action: PhoneAction::Picker { picker: crate::DrawerPicker::Select } },
                );
                item.icon = Some("layer-select-symbolic".into());
                item.enabled = cmd.enabled;
                pickers.push(item);
            }
            if !has_picker(crate::DrawerPicker::Filters) {
                let mut item = crate::ContextMenuItem::command(
                    crate::Panel::Adjustments.localized_label(self.localization()).to_string(),
                    crate::UiAction::Phone { action: PhoneAction::Picker { picker: crate::DrawerPicker::Filters } },
                );
                item.icon = Some("layer-adjustments-symbolic".into());
                pickers.push(item);
            }
            if !pickers.is_empty() {
                sections.insert(0, pickers);
            }
        }
        let list = crate::ContextMenu { title: primary.title.clone(), sections };
        let commands = [crate::CommandId::Gallery, crate::CommandId::Settings].into_iter().filter(|id| self.state().command_available(*id)).map(|id| {
            let command = self.command(id);
            crate::ContextMenuItem { enabled: command.enabled, ..crate::ContextMenuItem::command(command.label.to_string(), crate::UiAction::Invoke { command: id }) }
        });
        let strip = commands.chain(primary.sections.into_iter().flatten()).map(|item| self.phone_strip_item(item)).collect();
        Some(PhoneMenu { strip, list, finger: self.one_finger_drag_menu(), switcher: self.phone_menu_switcher() })
    }
    fn phone_strip_item(&self, item: crate::ContextMenuItem) -> crate::ContextMenuItem {
        let (icon, selected) = match &item.action {
            Some(crate::UiAction::Phone { action: PhoneAction::SwapSides }) => (Some("swap-sides"), item.selected),
            Some(crate::UiAction::Phone { action: PhoneAction::MenuOpen { page: crate::MenuPageId::OneFingerDrag } }) => (Some("finger-draw"), None),
            Some(crate::UiAction::Invoke { command }) => (self.command(*command).icon, None),
            _ => (None, None),
        };
        crate::ContextMenuItem { icon: icon.map(|icon| format!("layer-{icon}-symbolic").into()), selected, ..item }
    }
    fn phone_menu_switcher(&self) -> Option<PhoneMenuSwitcher> {
        let workspace = self.managed_workspace.as_ref().filter(|workspace| !workspace.switcher.is_empty())?;
        let localization = self.localization();
        let choices = workspace.switcher.iter().map(|choice| {
            crate::ContextMenuItem::command(&choice.name,
                crate::UiAction::WorkspaceManager { command: crate::WorkspaceCommand::Switch { id: choice.id.clone() } }).radio(choice.id == workspace.id)
        }).collect();
        let action = crate::UiAction::Phone { action: PhoneAction::MenuOpen { page: crate::MenuPageId::Workspaces } };
        let mut options = crate::ContextMenuItem::command(localization.text(crate::MessageId::WORKSPACE_SWITCHER_OPTIONS).to_string(), action.clone());
        options.icon = Some("layer-more-small-symbolic".into());
        Some(PhoneMenuSwitcher { label: localization.text(crate::MessageId::WORKSPACE_WORKSPACES).to_string(), action, choices, options })
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;
    use crate::{ApplicationMenu, ContextMenu, ContextMenuItem, Localizer, UiLanguage};

    fn menu() -> ContextMenu {
        let mut menu = ContextMenu { title: "Main Menu".into(), sections: vec![vec![
            ContextMenuItem::submenu("File", vec![vec![ContextMenuItem::submenu("Nested", vec![vec![
                ContextMenuItem::command("Save", crate::UiAction::Invoke { command: crate::CommandId::SaveDocument }),
            ]])]]),
            ContextMenuItem::submenu("Window", vec![vec![ContextMenuItem::submenu("Workspaces", vec![vec![
                ContextMenuItem::command("Manage Workspaces…", crate::UiAction::Invoke { command: crate::CommandId::Settings }),
            ]])]]),
        ]] };
        for (item, id) in menu.sections[0].iter_mut().zip([ApplicationMenu::File, ApplicationMenu::Window]) { item.page = Some(crate::MenuPageId::Application(id)); }
        menu.sections[0][1].sections[0][0].page = Some(crate::MenuPageId::Workspaces);
        menu
    }
    #[test]
    fn menu_navigation_preserves_ancestors_and_rejects_missing_pages() {
        let menu = PhoneMenu { strip: Vec::new(), list: menu(), finger: ContextMenu::default(), switcher: None };
        let pages = PhoneMenuNavigation::pages(&menu.list);
        assert_eq!(pages.iter().map(|page| page.route.name()).collect::<Vec<_>>(),
            ["main", "application-file", "application-file-0-0", "application-window", "workspaces"]);
        let mut navigation = PhoneMenuNavigation::default();
        assert!(navigation.select_menu(&menu, &pages[2].route));
        assert_eq!(navigation.parent(), Some(pages[1].route.clone()));
        let invalid = PhoneMenuRoute { page: None, path: vec![[99, 99]] };
        assert!(!navigation.select_menu(&menu, &invalid)); assert_eq!(navigation.current(), pages[2].route);
        assert!(navigation.back()); assert_eq!(navigation.current(), pages[1].route);
        assert!(navigation.back()); assert!(!navigation.back()); assert!(navigation.is_root());
        let mut disabled = menu.clone(); disabled.list.sections[0][0].enabled = false;
        assert!(!navigation.select_menu(&disabled, &pages[2].route)); assert!(navigation.is_root());
    }
    #[test]
    fn workspace_route_keeps_window_as_back_destination_in_each_language() {
        for language in UiLanguage::ALL {
            let localization = Localizer::shared(language);
            let mut menu = PhoneMenu { strip: Vec::new(), list: menu(), finger: ContextMenu::default(), switcher: None };
            menu.list.sections[0][1].label = ApplicationMenu::Window.localized_label(&localization).to_string();
            menu.list.sections[0][1].sections[0][0].label = localization.text(crate::MessageId::WORKSPACE_WORKSPACES).to_string();
            let mut navigation = PhoneMenuNavigation::default();
            assert!(navigation.select_menu(&menu, &PhoneMenuRoute { page: Some(crate::MenuPageId::Workspaces), path: Vec::new() }));
            assert_eq!(navigation.current().page, Some(crate::MenuPageId::Workspaces));
            assert!(navigation.back()); assert_eq!(navigation.current().page, Some(crate::MenuPageId::Application(ApplicationMenu::Window)));
        }
    }
    #[test]
    fn menu_strip_tiles_match_rows_and_pack_from_capy_with_shared_margins() {
        let layout = crate::WorkspacePreset::Painter.layout(crate::Platform::Gtk);
        for viewport in [[412., 891.], [891., 412.], [320., 568.], [280., 560.], [560., 280.]] {
            for swapped in [false, true] {
                let phone = PhoneLayout::resolve(&layout, viewport, [0.; 4], [0.; 2], [0; 2], swapped, false).unwrap();
                for row in [28., 32., 44.].into_iter().filter(|row| *row < 44. || viewport[0].min(viewport[1]) >= 320.) {
                    if viewport == [891., 412.] {
                        assert_eq!(phone.menu_width(200., 240., row), PhoneLayout::MENU_MIN_WIDTH, "landscape keeps a roomy menu");
                        assert_eq!(phone.menu_width(200., 1400., row), PhoneLayout::MENU_MAX_WIDTH, "overflowing pills widen it by half at most, then scroll");
                    }
                    let width = phone.menu_width(242., 340., row);
                    let placement = phone.menu(viewport, width, 400., row).unwrap();
                    let geometry = phone.menu_geometry(&placement, row);
                    assert!(geometry.list.intersection(geometry.strip).is_none());
                    assert_eq!(geometry.icon, row * crate::HeaderSize::Medium.icon() as f32 / crate::HeaderSize::Medium.tile());
                    for (index, button) in geometry.buttons.into_iter().enumerate() {
                        assert_eq!([button.width, button.height], [row; 2]);
                        assert!(button.x >= geometry.strip.x && button.y >= geometry.strip.y);
                        assert!(button.x + row <= geometry.strip.x + geometry.strip.width + 0.001);
                        assert!(button.y + row <= geometry.strip.y + geometry.strip.height + 0.001);
                        let along = PhoneLayout::MENU_MARGIN + index as f32 * (row + PhoneLayout::MENU_TILE_GAP);
                        if phone.edge == Edge::Top {
                            assert_eq!(button.x, if swapped { placement.bounds.width - along - row } else { along });
                            assert_eq!(button.y - geometry.strip.y, PhoneLayout::MENU_MARGIN);
                            assert_eq!(geometry.strip.y + geometry.strip.height - button.y - row, PhoneLayout::MENU_MARGIN);
                            assert_eq!(button.y - geometry.separator.y - geometry.separator.height, PhoneLayout::MENU_MARGIN);
                        } else {
                            assert_eq!(button.y, along);
                            assert_eq!(button.x - geometry.strip.x, PhoneLayout::MENU_MARGIN);
                            assert_eq!(geometry.strip.x + geometry.strip.width - button.x - row, PhoneLayout::MENU_MARGIN);
                            let gap = if swapped { button.x - geometry.separator.x - geometry.separator.width }
                                else { geometry.separator.x - button.x - row };
                            assert_eq!(gap, PhoneLayout::MENU_MARGIN);
                        }
                    }
                    assert_eq!(geometry.separator.width.min(geometry.separator.height), PhoneLayout::MENU_GAP);
                }
            }
        }
    }
    #[test]
    fn menu_input_starts_a_default_contact_without_host_private_fields() {
        use serde_json::json;
        let route = PhoneMenuRoute::default();
        let hit = PhoneMenuHit::Strip(0);
        let mut contact = PhoneMenuContact::default();
        let reply = contact.input(&route, false, PhoneMenuInput::Press { hit: hit.clone() });
        let expected = json!({"contact":contact,"reply":reply});
        for initial in [None, Some(json!({}))] {
            let mut request = json!({"kind":"menu_input","route":route,"can_back":false,"input":{"kind":"press","hit":hit}});
            if let Some(initial) = initial { request["contact"] = initial; }
            let pressed = phone_ui(&request.to_string()).unwrap();
            assert_eq!(pressed, expected);
            let released = phone_ui(&json!({"kind":"menu_input","contact":pressed["contact"],"route":route,
                "can_back":false,"input":{"kind":"release","hit":hit,"inside":true}}).to_string()).unwrap();
            assert_eq!(released["reply"]["accepted"],true);
        }
    }
    #[test]
    fn switcher_hits_read_host_names_and_accept_only_their_own_release() {
        let route = PhoneMenuRoute::default();
        let hits: Vec<PhoneMenuHit> = serde_json::from_value(serde_json::json!([
            {"kind":"switcher"}, {"kind":"switcher_choice","position":1}, {"kind":"switcher_options"}])).unwrap();
        assert_eq!(hits, [PhoneMenuHit::Switcher, PhoneMenuHit::SwitcherChoice(1), PhoneMenuHit::SwitcherOptions]);
        let mut contact = PhoneMenuContact::default();
        contact.press(&route, PhoneMenuHit::SwitcherChoice(1));
        assert!(!contact.release(&route, &PhoneMenuHit::Switcher, true));
        contact.press(&route, PhoneMenuHit::SwitcherChoice(1));
        assert!(contact.release(&route, &PhoneMenuHit::SwitcherChoice(1), true));
    }
    #[test]
    fn root_page_contacts_stay_pending_until_slop_so_a_still_press_activates() {
        let route = PhoneMenuRoute::default(); let hit = PhoneMenuHit::Row([0, 0]);
        let mut contact = PhoneMenuContact::default();
        contact.press(&route, hit.clone()); contact.begin_swipe_at(&route, 1, false);
        assert_eq!(contact.sample_swipe([0., 0.], 100., false, false, 2), PhoneMenuSwipe::Pending);
        assert!(contact.release(&route, &hit, true));
        contact.press(&route, hit.clone()); contact.begin_swipe_at(&route, 1, false);
        assert_eq!(contact.sample_swipe([0., 20.], 100., true, false, 2), PhoneMenuSwipe::Scroll);
        assert!(!contact.release(&route, &hit, true));
    }
    #[test]
    fn menu_release_rejects_scroll_swipe_cancel_and_page_changes() {
        let hit = PhoneMenuHit::Row([0, 0]); let route = PhoneMenuRoute::default();
        let mut contact = PhoneMenuContact::default();
        contact.press(&route, hit.clone()); assert!(contact.release(&route, &hit, true));
        assert!(!contact.release(&route, &hit, true));
        for delta in [[0., 20.], [20., 0.]] {
            contact.press(&route, hit.clone()); contact.begin_swipe_at(&route, 1, true);
            contact.sample_swipe(delta, 100., true, false, 20);
            assert!(!contact.release(&route, &hit, true));
        }
        contact.press(&route, hit.clone()); contact.cancel_press(); assert!(!contact.release(&route, &hit, true));
        contact.press(&route, hit.clone()); assert!(!contact.release(&route, &hit, false));
        contact.press(&route, hit.clone());
        assert!(!contact.release(&PhoneMenuRoute { page: Some(crate::MenuPageId::Drawings), path: Vec::new() }, &hit, true));
    }
    #[test]
    fn menu_swipe_velocity_expires_and_settle_timing_is_shared() {
        let route = PhoneMenuRoute { page: Some(crate::MenuPageId::Drawings), path: Vec::new() };
        for rtl in [false, true] {
            for (age, complete) in [(150, true), (151, false)] {
                let mut contact = PhoneMenuContact::default(); contact.begin_swipe_at(&route, u32::MAX - 20, true);
                let sign = if rtl { -1. } else { 1. };
                assert_eq!(contact.sample_swipe([sign * 10., 0.], 100., true, rtl, 0), PhoneMenuSwipe::Back(0.1));
                assert_eq!(contact.release_swipe(&route, age, 100., rtl), PhoneMenuSettle {
                    action: complete.then(|| PhoneAction::MenuBack { route: route.clone() }), duration_ms: 150 });
            }
        }
        let mut contact = PhoneMenuContact::default(); contact.begin_swipe_at(&route, 0, true);
        contact.sample_swipe([100., 0.], 100., true, false, 10);
        assert!(contact.release_swipe(&PhoneMenuRoute::default(), 11, 100., false).action.is_none());
    }
    #[test]
    fn back_swipes_lock_axes_and_use_distance_or_release_velocity() {
        let route = PhoneMenuRoute::default();
        for rtl in [false, true] {
            let sign = if rtl { -1. } else { 1. };
            for (distance, velocity, back) in [(29., 0., false), (30., 0., true), (10., 0.5, false), (10., 0.501, true)] {
                let mut contact = PhoneMenuContact::default(); contact.begin_swipe_at(&route, 0, true);
                assert_eq!(contact.swipe([sign * distance, 0.], 100., false, rtl), PhoneMenuSwipe::Pending);
                assert_eq!(contact.swipe([sign * distance, 0.], 100., true, rtl), PhoneMenuSwipe::Back(distance / 100.));
                assert!(matches!(contact.swipe([sign * distance, 200.], 100., true, rtl), PhoneMenuSwipe::Back(_)));
                assert_eq!(contact.end_swipe(velocity), back);
            }
            let mut contact = PhoneMenuContact::default(); contact.begin_swipe_at(&route, 0, true);
            assert_eq!(contact.swipe([0., 20.], 100., true, rtl), PhoneMenuSwipe::Scroll);
            assert_eq!(contact.swipe([sign * 80., 20.], 100., true, rtl), PhoneMenuSwipe::Scroll);
            assert!(!contact.end_swipe(2.));
            contact.begin_swipe_at(&route, 0, false);
            assert_eq!(contact.swipe([100., 0.], 100., true, rtl), PhoneMenuSwipe::Scroll);
        }
    }

}

#[cfg(test)]
#[path = "phone_contact_tests.rs"]
mod contact_tests;
