use std::ops::{Deref, DerefMut};

use accesskit::{Node, NodeId};
use ctk::a11y::{SliderA11ySpec, slider_input_node, slider_node};
pub use ctk::PaintTarget;
use ctk::{
    ScrollAreaKey, SliderController, StableTransformPool, SubtreePaint, SubtreePainter,
};
use ctk_scene::{ClipId, Radii, Rect, ScrollId, TransformId};
use layer_core::color::RgbSpace;
use layer_core::color::hdr::SdrRendition;
use layer_core::{ColorMixSpace, GradientDefinition};
use layer_ui::{
    Axis, ContentDrawer, DrawerAnchor, GroupPlacement, NumericControl, NumericOperation, Panel,
    TRANSPARENCY_CHECKER_CELL, ToolbarControl, ToolbarNumericBinding, UiAction, UiSnapshot,
};

use crate::SliderId;
use crate::a11y::{
    COLUMN_DRAWER_BASE, PANEL_GROUP_BASE, TOOL_DRAWER_NODE_ID, slider_input_node_id,
    slider_node_id,
};
use crate::color_shaders::{GradientBarStop, GradientInterpolation, gradient_bar_cmd};
use crate::drawers::resolve_drawer_placement;
use crate::hit::{ComponentKey, HitTarget};
use crate::inventory::{ElementKind, PanelInventory};
use crate::panels::navigator::NavigatorOverviewSpec;
use crate::property_nodes::PropertyTarget;
use crate::theme::{CapyTokens, bounds_to_rect};

pub mod scroll_keys {
    use ctk::ScrollAreaKey;
    use layer_ui::Panel;

    pub const LAYERS: ScrollAreaKey = ScrollAreaKey(1);
    pub const BRUSHES: ScrollAreaKey = ScrollAreaKey(2);
    pub const TOOL_SETTINGS: ScrollAreaKey = ScrollAreaKey(3);
    pub const PROPERTIES: ScrollAreaKey = ScrollAreaKey(4);
    pub const ADJUSTMENTS: ScrollAreaKey = ScrollAreaKey(5);
    pub const PALETTES: ScrollAreaKey = ScrollAreaKey(6);
    pub const SIZES: ScrollAreaKey = ScrollAreaKey(7);
    pub const PROOF: ScrollAreaKey = ScrollAreaKey(8);

    pub const fn for_panel(panel: Panel) -> ScrollAreaKey {
        match panel {
            Panel::Layers => LAYERS,
            Panel::Brushes => BRUSHES,
            Panel::ToolSettings => TOOL_SETTINGS,
            Panel::Properties => PROPERTIES,
            Panel::Adjustments => ADJUSTMENTS,
            Panel::Palettes => PALETTES,
            Panel::Sizes => SIZES,
            Panel::Proof => PROOF,
            Panel::Toolbar => ScrollAreaKey(101),
            Panel::Commands => ScrollAreaKey(102),
            Panel::BrushSets => ScrollAreaKey(103),
            Panel::FilterTypes => ScrollAreaKey(104),
            Panel::SculptSets => ScrollAreaKey(105),
            Panel::Tools => ScrollAreaKey(106),
            Panel::Color => ScrollAreaKey(107),
            Panel::Stats => ScrollAreaKey(108),
            Panel::Navigator => ScrollAreaKey(109),
            Panel::Histogram => ScrollAreaKey(110),
            Panel::Waveform => ScrollAreaKey(111),
            Panel::CustomToolbar(id) => ScrollAreaKey(1000 + id as u64),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PanelRenderOutput {
    pub requested_thumbnails: Vec<(u64, u64, bool)>,
    pub navigator_overviews: Vec<NavigatorOverviewSpec>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PanelRenderInput {
    pub optimistic_sdr: Option<SdrRendition>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelA11y {
    pub parent: NodeId,
    pub bounds: Rect,
}

impl PanelA11y {
    pub fn group(group: &GroupPlacement) -> Self {
        let b = group.bounds;
        Self {
            parent: NodeId(PANEL_GROUP_BASE + u64::from(group.id)),
            bounds: Rect::new(b.x, b.y, b.width, b.height),
        }
    }

    pub fn drawer(
        snapshot: &UiSnapshot,
        drawer: &ContentDrawer,
        viewport: [f32; 2],
        theme: &CapyTokens,
    ) -> Self {
        let tool_drawer = snapshot
            .customization
            .drawer
            .as_ref()
            .is_some_and(|d| std::ptr::eq(d, drawer));
        let parent = match drawer.anchor {
            DrawerAnchor::Column { group, .. } if !tool_drawer => {
                NodeId(COLUMN_DRAWER_BASE + u64::from(group))
            }
            _ => TOOL_DRAWER_NODE_ID,
        };
        let bounds = resolve_drawer_placement(drawer, &snapshot.layout.workspace.layout, viewport, theme)
            .map_or(Rect::ZERO, |p| bounds_to_rect(p.bounds));
        Self { parent, bounds }
    }
}

pub struct PanelContentContext<'a> {
    pub painter: SubtreePainter<'a, HitTarget, ComponentKey>,
    pub panel: Panel,
    pub snapshot: &'a UiSnapshot,
    pub theme: &'a CapyTokens,
    pub optimistic_sdr: Option<SdrRendition>,
    pub panel_scroll_offset: f32,
    pub slider_overrides: Vec<(SliderId, f32)>,
    pub allocator: &'a StableTransformPool<PropertyTarget>,
    pub a11y: PanelA11y,
    pub requested_thumbnails: &'a mut Vec<(u64, u64, bool)>,
    pub navigator_overviews: &'a mut Vec<NavigatorOverviewSpec>,
    pub inventory: Option<&'a mut PanelInventory>,
    pub visible_clip: Rect,
    pub active_scroll_y: f32,
}

impl<'a> Deref for PanelContentContext<'a> {
    type Target = SubtreePainter<'a, HitTarget, ComponentKey>;
    fn deref(&self) -> &Self::Target { &self.painter }
}

impl DerefMut for PanelContentContext<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.painter }
}

impl<'a> SubtreePaint<'a> for PanelContentContext<'a> {
    type Hit = HitTarget;
    type Owner = ComponentKey;
    fn painter(&self) -> &SubtreePainter<'a, HitTarget, ComponentKey> { &self.painter }
    fn painter_mut(&mut self) -> &mut SubtreePainter<'a, HitTarget, ComponentKey> { &mut self.painter }
}

impl PanelContentContext<'_> {
    pub fn record(&mut self, kind: ElementKind, rect: Rect, text: Option<&str>) {
        if let Some(inv) = self.inventory.as_deref_mut() {
            let shifted = rect.translate(0.0, -self.active_scroll_y);
            if shifted.width >= 1.0 && shifted.height >= 1.0
                && shifted.max_x() > self.visible_clip.x && shifted.x < self.visible_clip.max_x()
                && shifted.max_y() > self.visible_clip.y && shifted.y < self.visible_clip.max_y()
            {
                inv.record(kind, shifted, text);
            }
        }
    }

    pub fn scroll_offset(&self, _key: ScrollAreaKey) -> f32 { self.panel_scroll_offset.max(0.0) }

    pub fn load_sliders(&mut self, sliders: &SliderController<SliderId>) {
        self.slider_overrides.clear();
        if sliders.has_optimistic() {
            self.slider_overrides.extend(sliders.iter_optimistic().map(|(id, val)| (id.clone(), val)));
        }
    }

    pub fn slider_value(&self, id: &SliderId, base: f32) -> f32 {
        self.slider_overrides.iter().find_map(|(sid, val)| (sid == id).then_some(*val)).unwrap_or(base)
    }

    pub fn alloc_transform(&mut self, target: PropertyTarget, parent: Option<TransformId>, translation: [f32; 2], scale: [f32; 2]) -> TransformId {
        self.painter.alloc_transform(self.allocator, target, parent, translation, scale)
    }

    pub fn slider_thumb(&mut self, id: &SliderId, parent: TransformId, track: Rect, vertical: bool, fill: f32) -> TransformId {
        self.painter.slider_thumb(self.allocator, PropertyTarget::SliderThumb(self.panel, id.clone()), parent, track, vertical, fill)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bind_slider(
        &mut self, id: SliderId, transform_id: TransformId, track: Rect, vertical: bool,
        hit: Option<(Rect, Option<ScrollId>)>, numeric: &NumericControl, value: f32,
    ) {
        if let Some((rect, scroll_id)) = hit.filter(|_| self.painter.interactive) {
            self.declare_slider(&id, rect, track, numeric, value);
            let target = HitTarget::Slider {
                panel: self.panel, id, transform_id,
                track_offset: track.translate(-rect.x, -rect.y), vertical, numeric: numeric.clone(), value,
            };
            self.painter.out.hits.push(rect, true, scroll_id, target);
        }
    }

    pub fn push_action_hit(&mut self, rect: Rect, action: UiAction) -> Option<Rect> {
        self.painter.push_hit(rect, None, HitTarget::ActionButton { action })
    }

    pub fn push_scrolled_action_hit(
        &mut self, rect: Rect, viewport: Rect, scroll_id: ScrollId, scroll_y: f32, action: UiAction,
    ) -> Option<Rect> {
        self.painter.push_scrolled_hit(rect, viewport, scroll_id, scroll_y, HitTarget::ActionButton { action })
    }

    pub fn declares_a11y(&self) -> bool { self.painter.out.declares_a11y() }

    pub fn declare(&mut self, parent: Option<NodeId>, id: NodeId, node: impl FnOnce() -> Node) {
        self.painter.out.push_a11y_owned(Some(parent.unwrap_or(self.a11y.parent)), id, node, ComponentKey::Panel(self.panel));
    }

    fn declare_slider(&mut self, id: &SliderId, hit_rect: Rect, track: Rect, numeric: &NumericControl, value: f32) {
        if !self.declares_a11y() {
            return;
        }
        let (slider_author_id, input_author_id) = slider_author_ids(id);
        let label = slider_label(id, self.snapshot);
        if let Some(input_author_id) = input_author_id {
            let (_, formatted) = resolve_slider_fill_and_text(numeric, value);
            self.declare(None, slider_input_node_id(self.panel, id), || slider_input_node(input_author_id, &label, formatted, hit_rect));
        }
        self.declare(None, slider_node_id(self.panel, id), || slider_node(&SliderA11ySpec {
            author_id: &slider_author_id, label: &label, hit_rect, track,
            value: f64::from(value), min: numeric.min, max: numeric.max, step: numeric.step,
        }));
    }

    pub fn begin_vertical_scroll(&mut self, key: ScrollAreaKey, viewport_rect: Rect, content_height: f32) -> (ScrollId, TransformId, ClipId, f32) {
        let scroll_offset = self.scroll_offset(key);
        let (scroll_id, scroll_tx, scroll_clip, offset_y) = self.painter.begin_vertical_scroll(
            self.allocator, PropertyTarget::Scroll(key), viewport_rect, content_height, scroll_offset,
            |transform_id, max_scroll_y| HitTarget::ScrollArea { key, transform_id, max_scroll_y },
        );
        self.active_scroll_y = offset_y;
        self.visible_clip = viewport_rect;
        (scroll_id, scroll_tx, scroll_clip, offset_y)
    }
}

pub fn resolve_slider_fill_and_text(numeric: &NumericControl, value: f32) -> (f32, String) {
    match numeric.resolve(f64::from(value), NumericOperation::Format) {
        Ok(resolved) => (resolved.fill as f32, resolved.text),
        Err(_) => {
            let fill = ((f64::from(value) - numeric.soft_min) / (numeric.soft_max - numeric.soft_min).max(1e-6)).clamp(0.0, 1.0) as f32;
            (fill, format!("{:.*}", numeric.digits as usize, f64::from(value) * numeric.scale))
        }
    }
}

pub fn resolve_slider_position(numeric: &NumericControl, current: f32, position: f32) -> f32 {
    numeric
        .resolve(f64::from(current), NumericOperation::Position { position: f64::from(position.clamp(0.0, 1.0)) })
        .map_or(current, |r| r.value as f32)
}

pub fn paint_gradient_bar_def(
    ctx: &mut PanelContentContext<'_>, rect: Rect, radii: Radii, gradient: &GradientDefinition,
    selected_stop: Option<usize>, tx: TransformId, clip: ClipId,
) {
    let stops: Vec<GradientBarStop> = gradient.stops.iter().take(32).map(|s| GradientBarStop {
        position: s.position.clamp(0.0, 1.0),
        linear_rgba: s.color.linear_in(RgbSpace::Srgb).unwrap_or([0.0, 0.0, 0.0, s.color.rgba[3]]),
    }).collect();
    let interpolation = match gradient.interpolation {
        ColorMixSpace::Oklab => GradientInterpolation::Oklab,
        ColorMixSpace::LinearRgb => GradientInterpolation::LinearRgb,
        ColorMixSpace::Classic => GradientInterpolation::Classic,
    };
    let cmd = gradient_bar_cmd(rect, radii, &stops, interpolation, TRANSPARENCY_CHECKER_CELL, tx, Some(clip), ctx.effect);
    ctx.push_cmd(cmd);
    ctx.bordered_quad(rect, radii.0[0], [0.0; 4], ctx.colors.border.0, 1.0, tx, clip);
    if let Some(selected) = selected_stop {
        let inset = 6.0_f32;
        let span = (rect.width - inset * 2.0).max(1.0);
        for (i, stop) in stops.iter().enumerate() {
            let (cx, cy) = (rect.x + inset + stop.position * span, rect.max_y() + 6.0);
            let rad = if i == selected { 4.0 } else { 2.5 };
            let fill = if i == selected { ctx.colors.accent.0 } else { ctx.colors.text.0 };
            ctx.circle(Rect::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0), fill, [0.0; 4], 0.0, tx, clip);
        }
    }
}

pub struct MenuButtonRowProps<'a> {
    pub rect: Rect,
    pub icon: Option<&'static str>,
    pub label: &'a str,
    pub target: PaintTarget,
    pub viewport: Rect,
    pub action: Option<UiAction>,
}

pub fn paint_menu_button_row(ctx: &mut PanelContentContext<'_>, props: MenuButtonRowProps<'_>) {
    let hit = props.action.map(|action| HitTarget::ActionButton { action });
    let layout = ctx.painter.menu_button(props.rect, props.icon, props.label, props.target, props.viewport, hit);
    if let (Some(icon_name), Some(ir)) = (props.icon, layout.icon_rect) {
        ctx.record(ElementKind::Icon, ir, Some(icon_name));
    }
    ctx.record(ElementKind::MenuButton, props.rect, None);
    ctx.record(ElementKind::TextRun, layout.text_rect, Some(props.label));
    ctx.record(ElementKind::Icon, layout.chevron_rect, Some(ctx.tokens.icons.dropdown_arrow));
}

pub struct NumericSliderProps<'a> {
    pub id: SliderId,
    pub label: &'a str,
    pub numeric: &'a NumericControl,
    pub base_value: f32,
    pub rect: Rect,
    pub target: PaintTarget,
}

pub fn paint_numeric_slider(ctx: &mut PanelContentContext<'_>, props: NumericSliderProps<'_>) {
    let rect = props.rect;
    if rect.width < 24.0 || rect.height < 18.0 { return; }
    let value = ctx.slider_value(&props.id, props.base_value);
    let (fill, readout) = resolve_slider_fill_and_text(props.numeric, value);
    let key = PropertyTarget::SliderThumb(ctx.panel, props.id.clone());
    let (layout, thumb_tx) = ctx.painter.labeled_slider(ctx.allocator, key, props.label, readout.as_str(), fill, rect, props.target);
    ctx.record(ElementKind::Slider, rect, Some(props.label));
    ctx.record(ElementKind::TextRun, layout.label_rect, Some(props.label));
    ctx.record(ElementKind::TextRun, layout.readout_rect, Some(readout.as_str()));
    let track = layout.track_rect.translate(0.0, -props.target.scroll_y);
    let hit = rect.translate(0.0, -props.target.scroll_y);
    ctx.bind_slider(props.id, thumb_tx, track, false, Some((hit, props.target.scroll_id)), props.numeric, value);
}

pub fn paint_compact_opacity_slider(
    ctx: &mut PanelContentContext<'_>, id: SliderId, numeric: &NumericControl, base_value: f32, rect: Rect, enabled: bool,
) {
    if rect.width < 24.0 || rect.height < 14.0 { return; }
    let value = ctx.slider_value(&id, base_value);
    let (fill, readout) = resolve_slider_fill_and_text(numeric, value);
    let readout_text = format!("{readout}%");
    let key = PropertyTarget::SliderThumb(ctx.panel, id.clone());
    let (text_r, thumb_tx) = ctx.painter.compact_slider(ctx.allocator, key, readout_text.as_str(), fill, enabled, rect);
    ctx.record(ElementKind::Slider, rect, Some(readout_text.as_str()));
    ctx.record(ElementKind::TextRun, text_r, Some(readout_text.as_str()));
    ctx.bind_slider(id, thumb_tx, rect, false, enabled.then_some((rect, None)), numeric, value);
}

pub fn paint_toolbar_slider(
    ctx: &mut PanelContentContext<'_>, tile_id: u32, control: ToolbarControl, axis: Axis, rect: Rect, radius: f32,
) -> bool {
    let Some(binding) = control.slider() else { return false; };
    let numeric = binding.numeric();
    let (slider_id, base_value) = match binding {
        ToolbarNumericBinding::BrushSize => (
            SliderId::ToolbarSize(tile_id),
            ctx.snapshot.brush.tool_settings.iter().find(|s| s.id == "size").map_or(ctx.snapshot.brush.brush.diameter, |s| s.value),
        ),
        ToolbarNumericBinding::BrushStrength => (
            SliderId::ToolbarStrength(tile_id),
            ctx.snapshot.brush.tool_settings.iter().find(|s| s.id == "flow" || s.id == "strength").map_or(ctx.snapshot.brush.brush.opacity, |s| s.value),
        ),
    };
    let value = ctx.slider_value(&slider_id, base_value);
    let (fill, _) = resolve_slider_fill_and_text(&numeric, value);
    let compact = numeric.compact_text(f64::from(value));
    let vertical = axis == Axis::Vertical && rect.height > rect.width * 1.2;
    ctx.record(ElementKind::Slider, rect, Some(compact.as_str()));
    let key = PropertyTarget::SliderThumb(ctx.panel, slider_id.clone());
    let (track_rect, thumb_tx) = ctx.painter.axis_slider(ctx.allocator, key, compact.as_str(), fill, vertical, rect, radius);
    ctx.bind_slider(slider_id, thumb_tx, track_rect, vertical, Some((rect, None)), &numeric, value);
    true
}

fn slider_author_ids(id: &SliderId) -> (String, Option<String>) {
    match id {
        SliderId::ToolSetting(name) => (format!("tool-setting-{name}-slider"), Some(format!("tool-setting-{name}"))),
        SliderId::LayerOpacity(_) => ("layer-opacity-slider".to_owned(), Some("layer-opacity".to_owned())),
        SliderId::ToolbarSize(tile) => (format!("toolbar-size-{tile}-slider"), None),
        SliderId::ToolbarStrength(tile) => (format!("toolbar-strength-{tile}-slider"), None),
        SliderId::LayerProperty { key, .. } => (format!("layer-property-{key}-slider"), None),
        SliderId::ProofNumber(key) => (format!("proof-{key}-slider"), None),
    }
}

fn slider_label(id: &SliderId, snap: &UiSnapshot) -> String {
    match id {
        SliderId::ToolbarSize(_) => "Brush Size".to_owned(),
        SliderId::ToolbarStrength(_) => "Brush Opacity".to_owned(),
        SliderId::ToolSetting(name) => snap.brush.tool_settings.iter().find(|ts| ts.id == *name).map(|ts| ts.label.to_string()).unwrap_or_else(|| format!("Tool {name}")),
        SliderId::LayerOpacity(_) => "Opacity".to_owned(),
        SliderId::LayerProperty { key, .. } => format!("Layer {key}"),
        SliderId::ProofNumber(key) => format!("Proof {key}"),
    }
}
