use std::collections::HashMap;

use accesskit::{Node, NodeId};
use ctk::a11y::{SliderA11ySpec, ak_rect, keyed_node, slider_input_node, slider_node};
use ctk::{
    AxisSlider, CompactSlider, Grid, Interaction, LabeledSlider, LocalHit, MenuButton, MountId,
    PaintCtx, PartTable, ScrollAreaKey, ScrollScope, ScrollSpec, Separator, SliderCatalog,
    SliderController, Span, StableTransformPool, place,
};
use ctk_scene::{CursorIcon, Radii, Rect, ScrollId, TextAlign, TransformId};
use layer_core::{GradientDefinition, color::hdr::SdrRendition};
use layer_ui::{
    Axis, ContentDrawer, DockLayout, DrawerAnchor, GroupPlacement, MessageId, NumericControl,
    NumericOperation, Panel, ToolbarControl, ToolbarNumericBinding, UiAction, UiSnapshot,
};
use layer_ui_kit::components::controls::{
    ControlIconButton, TextRole, paint_control_button, paint_control_icon_button,
    paint_gradient_bar, paint_text,
};
use layer_ui_kit::{CapyClass, CapyMenuButton, CapySeparator, CapySlider, CapyTheme, metrics::slider};

use crate::a11y::{
    COLUMN_DRAWER_BASE, PANEL_GROUP_BASE, TOOL_DRAWER_NODE_ID, slider_input_node_id, slider_node_id,
};
use crate::hit::{ComponentKey, PanelSlot};
use crate::host::{BuildFrameCtx, HostState};
use crate::inventory::{ElementKind, PanelInventory};
use crate::panels::{PanelPart, PanelPartKey, PanelSharedData, navigator::NavigatorOverviewSpec};
use crate::retained::CapyPaintCtx;
use crate::targets::A11yBinding;
use crate::{SliderId, property_nodes::PropertyTarget};

const POLICY_VERTICAL_ASPECT_THRESHOLD: f32 = 1.2;
const POLICY_SLIDER_SPAN_EPSILON: f64 = 1e-6;

pub mod scroll_keys {
    use {ctk::ScrollAreaKey, layer_ui::Panel};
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
            Panel::Layers => LAYERS, Panel::Brushes => BRUSHES,
            Panel::ToolSettings => TOOL_SETTINGS, Panel::Properties => PROPERTIES,
            Panel::Adjustments => ADJUSTMENTS, Panel::Palettes => PALETTES,
            Panel::Sizes => SIZES, Panel::Proof => PROOF,
            Panel::Toolbar => ScrollAreaKey(101), Panel::Commands => ScrollAreaKey(102),
            Panel::BrushSets => ScrollAreaKey(103), Panel::FilterTypes => ScrollAreaKey(104),
            Panel::SculptSets => ScrollAreaKey(105), Panel::Tools => ScrollAreaKey(106),
            Panel::Color => ScrollAreaKey(107), Panel::Stats => ScrollAreaKey(108),
            Panel::Navigator => ScrollAreaKey(109), Panel::Histogram => ScrollAreaKey(110),
            Panel::Waveform => ScrollAreaKey(111),
            Panel::CustomToolbar(id) => ScrollAreaKey(1000 + id as u64),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PanelRenderOutput {
    pub requested_thumbnails: Vec<(u64, u64, bool)>,
    pub requested_brush_swatches: Vec<u32>,
    pub waveform_request: Option<layer_ui::snapshot::WaveformRequest>,
    pub requested_toolbar_stamp: bool,
    pub toolbar_transient: Option<ctk_scene::NonmodalTransient>,
    pub requested_filter_previews: Vec<std::sync::Arc<str>>,
    pub navigator_overviews: Vec<NavigatorOverviewSpec>,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct PanelRenderInput { pub optimistic_sdr: Option<SdrRendition> }
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelA11y { pub parent: NodeId, pub bounds: Rect }

impl PanelA11y {
    pub fn group(group: &GroupPlacement) -> Self {
        let b = group.bounds;
        let parent = NodeId(PANEL_GROUP_BASE + u64::from(group.id));
        Self { parent, bounds: Rect::new(b.x, b.y, b.width, b.height) }
    }
    pub fn drawer(snapshot: &UiSnapshot, drawer: &ContentDrawer, bounds: Rect) -> Self {
        let tool = snapshot.customization.drawer.as_ref().is_some_and(|d| std::ptr::eq(d, drawer));
        let parent = match drawer.anchor {
            DrawerAnchor::Column { group, .. } if !tool => NodeId(COLUMN_DRAWER_BASE + u64::from(group)),
            _ => TOOL_DRAWER_NODE_ID,
        };
        Self { parent, bounds }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_mounted_panel<'a>(
    s: &HostState, f: &BuildFrameCtx<'a>, out: &mut CapyPaintCtx<'_>,
    slot: PanelSlot, panel: Panel, body: Rect, a11y: PanelA11y,
    snapshot: &'a UiSnapshot, group: Option<(&'a DockLayout, &'a GroupPlacement)>,
    output: &mut PanelRenderOutput, inventory: Option<&mut PanelInventory>,
) {
    let panel_key = ComponentKey::Panel(slot, panel);
    let Some(panel_mount) = out.mount_id(&panel_key) else { return };
    let (mut p_table, mut a11y_bindings) = (s.parts.take_panel(panel_mount), s.a11y_bindings.take(panel_mount));
    {
        let mut pctx = PanelContentContext {
            paint: out.reborrow(), parts: &mut p_table, a11y_bindings: &mut a11y_bindings,
            panel_mount, slot, scroll_key: s.panels.scroll_key_for(panel_mount, panel),
            is_primary: s.panels.is_primary(panel_mount), panel, shared: &s.panels.shared,
            snapshot, layout: None, group: None, theme: &f.theme,
            optimistic_sdr: f.panel_input.optimistic_sdr, panel_scroll_offset: 0.0,
            slider_overrides: Vec::new(), allocator: &s.allocator, a11y,
            requested_thumbnails: &mut output.requested_thumbnails,
            requested_brush_swatches: &mut output.requested_brush_swatches,
            waveform_request: &mut output.waveform_request,
            requested_toolbar_stamp: &mut output.requested_toolbar_stamp, toolbar_transient: &mut output.toolbar_transient, requested_filter_previews: &mut output.requested_filter_previews,
            navigator_overviews: &mut output.navigator_overviews,
            inventory, visible_clip: body, viewport: f.viewport, show_scrollbars: f.show_scrollbars,
        };
        match group {
            Some((layout, g)) => {
                if body.width >= layer_ui_kit::metrics::panel::MIN_BODY_EXTENT
                    && body.height >= layer_ui_kit::metrics::panel::MIN_BODY_EXTENT
                {
                    s.panels.paint_group_body(panel_mount, layout, g, body, &mut pctx);
                }
            }
            None => s.panels.paint_panel(panel_mount, &mut pctx, body),
        }
    }
    if group.is_some() {
        out.stamp_hit_owners(|h| match p_table.resolve_hit(*h) {
            Some(PanelPart::TileGrip { .. }) => ComponentKey::Workspace,
            _ => panel_key,
        });
    } else {
        out.stamp_owner(panel_key);
    }
    s.parts.put_panel(panel_mount, panel, p_table);
    s.a11y_bindings.put(panel_mount, a11y_bindings);
}

pub struct PanelContentContext<'a> {
    pub paint: PaintCtx<'a, LocalHit, ComponentKey>, pub parts: &'a mut PartTable<PanelPart, PanelPartKey>,
    pub(crate) a11y_bindings: &'a mut HashMap<NodeId, A11yBinding>,
    pub panel_mount: MountId, pub slot: PanelSlot, pub scroll_key: ScrollAreaKey, pub is_primary: bool,
    pub panel: Panel, pub shared: &'a PanelSharedData, pub snapshot: &'a UiSnapshot,
    pub layout: Option<&'a DockLayout>, pub group: Option<&'a GroupPlacement>, pub theme: &'a CapyTheme,
    pub optimistic_sdr: Option<SdrRendition>, pub panel_scroll_offset: f32,
    pub slider_overrides: Vec<(SliderId, f32)>, pub allocator: &'a StableTransformPool<PropertyTarget>,
    pub a11y: PanelA11y, pub requested_thumbnails: &'a mut Vec<(u64, u64, bool)>,
    pub requested_brush_swatches: &'a mut Vec<u32>,
    pub waveform_request: &'a mut Option<layer_ui::snapshot::WaveformRequest>,
    pub requested_toolbar_stamp: &'a mut bool,
    pub toolbar_transient: &'a mut Option<ctk_scene::NonmodalTransient>,
    pub requested_filter_previews: &'a mut Vec<std::sync::Arc<str>>,
    pub navigator_overviews: &'a mut Vec<NavigatorOverviewSpec>,
    pub inventory: Option<&'a mut PanelInventory>, pub visible_clip: Rect, pub viewport: [f32; 2], pub show_scrollbars: bool,
}

impl PanelContentContext<'_> {
    pub fn component_key(&self) -> ComponentKey { ComponentKey::Panel(self.slot, self.panel) }
    pub fn interactive(&self) -> bool { self.paint.interactive }
    pub fn scroll_offset(&self, _key: ScrollAreaKey) -> f32 { self.panel_scroll_offset.max(0.0) }
    pub fn declares_a11y(&self) -> bool { self.paint.declares_a11y() }
    pub fn scoped_node(&self, base: NodeId) -> NodeId {
        if self.is_primary { base } else { keyed_node(base.0, self.panel_mount) }
    }
    pub(crate) fn button_node(&self, key: &PanelPartKey) -> Option<NodeId> {
        let (kind, key) = match *key {
            PanelPartKey::Action(key) => ("panel-action", key),
            PanelPartKey::CircleAction(key) => ("panel-circle-action", key),
            PanelPartKey::Menu(key) => ("panel-menu", key),
            PanelPartKey::Local(key) => ("panel-local", key),
            _ => return None,
        };
        Some(self.scoped_node(keyed_node(crate::a11y::PANEL_GROUP_BASE, (self.panel, kind, key))))
    }
    pub(crate) fn bind_a11y(&mut self, node: NodeId, binding: A11yBinding) {
        if self.declares_a11y() {
            self.a11y_bindings.insert(node, binding);
        }
    }
    pub fn interaction_for_part(&mut self, key: &PanelPartKey, a11y_node: Option<NodeId>) -> Interaction {
        let probe = self.parts.lookup_keyed(self.panel_mount, key)
            .unwrap_or_else(|| LocalHit::probe(self.panel_mount, key.token()));
        self.paint.interaction_for_owned(&self.component_key(), &probe, a11y_node)
    }
    pub fn interaction_for(&mut self, part: &PanelPart, a11y_node: Option<NodeId>) -> Interaction {
        self.interaction_for_part(&part.key(), a11y_node)
    }
    pub fn interaction_for_action(&mut self, key: u64, a11y_node: Option<NodeId>) -> Interaction {
        self.interaction_for_part(&PanelPartKey::Action(key), a11y_node)
    }
    pub fn interaction_for_circle_action(&mut self, key: u64, a11y_node: Option<NodeId>) -> Interaction {
        self.interaction_for_part(&PanelPartKey::CircleAction(key), a11y_node)
    }
    pub fn action_state(&mut self, key: u64, enabled: bool) -> Interaction {
        if enabled { self.interaction_for_action(key, None) } else { Interaction::DISABLED }
    }
    fn slider_eval(
        &mut self, id: &SliderId, numeric: &NumericControl, base: f32,
    ) -> (f32, f32, String, Interaction) {
        let value = self.slider_value(id, base);
        let (fill, readout) = resolve_slider_fill_and_text(numeric, value);
        let node = self.scoped_node(slider_node_id(self.panel, id));
        let state = self.interaction_for_part(&PanelPartKey::Slider(id.clone()), Some(node));
        (value, fill, readout, state)
    }
    pub fn register_part(&mut self, part: PanelPart) -> LocalHit {
        self.parts.register_keyed(self.panel_mount, part.key(), part)
    }
    pub fn record(&mut self, kind: ElementKind, rect: Rect, text: Option<&str>) {
        let Some(inv) = self.inventory.as_deref_mut() else { return };
        let (s, c) = (rect.translate(0.0, -self.paint.scroll_y()), self.visible_clip);
        if s.width >= 1.0 && s.height >= 1.0
            && s.max_x() > c.x && s.x < c.max_x() && s.max_y() > c.y && s.y < c.max_y()
        { inv.record(kind, s, text); }
    }
    pub fn load_sliders(&mut self, sliders: &SliderController<SliderId>) {
        self.slider_overrides.clear();
        self.slider_overrides.extend(sliders.iter_optimistic().map(|(id, v)| (id.clone(), v)));
    }
    pub fn slider_value(&self, id: &SliderId, base: f32) -> f32 {
        self.slider_overrides.iter().find_map(|(sid, v)| (sid == id).then_some(*v)).unwrap_or(base)
    }
    pub fn alloc_transform(
        &mut self, target: PropertyTarget, parent: Option<TransformId>, tr: [f32; 2], sc: [f32; 2],
    ) -> TransformId {
        self.paint.alloc_transform_with_parent(self.allocator, target, parent, tr, sc)
    }
    pub fn slider_thumb(&mut self, id: &SliderId, track: Rect, vertical: bool, fill: f32) -> TransformId {
        self.paint.slider_thumb(self.allocator, PropertyTarget::SliderThumb(self.panel_mount, id.clone()), track, vertical, fill)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn bind_slider(
        &mut self, id: SliderId, tx: TransformId, track: Rect, vertical: bool,
        hit_rect: Option<Rect>, readout_rect: Option<Rect>, numeric: &NumericControl, value: f32,
    ) {
        let Some(rect) = hit_rect.filter(|_| self.paint.interactive) else { return };
        let (sy, scroll_id) = (self.paint.scroll_y(), self.paint.active_scroll().map(|s| s.scroll_id));
        let (sr, st) = (rect.translate(0.0, -sy), track.translate(0.0, -sy));
        let s_readout = readout_rect.map(|r| r.translate(0.0, -sy));
        self.declare_slider(&id, sr, st, s_readout, numeric, value);
        let node = self.scoped_node(slider_node_id(self.panel, &id));
        let part = PanelPart::Slider {
            id, tx, track_offset: st.translate(-sr.x, -sr.y), vertical, numeric: numeric.clone(), value,
        };
        if matches!(self.panel, Panel::ToolSettings | Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_)) {
            self.paint.register_focus_owned(ctk::FocusEntry { node, mount: self.panel_mount, part_key: part.part_key(), scope: ctk::FocusScopeId::ROOT, takes_text: false, takes_space: false }, self.component_key());
        }
        let cursor = if vertical { CursorIcon::NsResize } else { CursorIcon::EwResize };
        self.push_part_raw_cursor(sr, cursor, scroll_id, part);
    }
    pub fn bind_numeric_readout(&mut self, node: NodeId, part: PanelPart, rect: Rect, editing: bool) {
        self.paint.register_focus_owned(ctk::FocusEntry { node, mount: self.panel_mount, part_key: part.part_key(), scope: ctk::FocusScopeId::ROOT, takes_text: editing, takes_space: false }, self.component_key());
        self.push_part_cursor(rect, if editing { CursorIcon::Text } else { CursorIcon::NsResize }, part);
    }
    pub fn bind_range_handles(
        &mut self, part: &PanelPart, ids: &[SliderId; 2], numerics: &[NumericControl; 2],
        values: [f32; 2], layout: ctk::RangeSliderLayout,
    ) {
        for (i, handle) in [layout.low_handle, layout.high_handle].into_iter().enumerate() {
            let id = &ids[i];
            let node = self.scoped_node(slider_input_node_id(self.panel, id));
            self.paint.register_focus_owned(ctk::FocusEntry { node, mount: self.panel_mount, part_key: part.part_key(), scope: ctk::FocusScopeId::ROOT, takes_text: false, takes_space: false }, self.component_key());
            if self.declares_a11y() {
                let numeric = &numerics[i];
                let value = values[i];
                let label = slider_label(id, self.snapshot);
                let aid = slider_author_ids(id).0;
                let dy = -self.paint.scroll_y();
                self.bind_a11y(node, A11yBinding::Slider { id: id.clone(), numeric: numeric.clone(), value });
                self.declare(None, node, || slider_node(&SliderA11ySpec {
                    author_id: &aid, label: &label, hit_rect: handle.translate(0.0, dy),
                    track: Rect::ZERO,
                    value: f64::from(value), min: numeric.min, max: numeric.max, step: numeric.step,
                }));
            }
        }
    }
    pub fn push_action_hit(&mut self, rect: Rect, key: u64, action: UiAction) -> Option<Rect> {
        self.push_part_cursor(rect, CursorIcon::Pointer, PanelPart::Action { key, action })
    }
    pub fn push_circle_action_hit(&mut self, rect: Rect, key: u64, action: UiAction) -> Option<Rect> {
        let hit = self.register_part(PanelPart::CircleAction { key, action });
        self.paint.circle_hit_cursor(rect, CursorIcon::Pointer, hit)
    }
    pub fn push_part_cursor(&mut self, rect: Rect, cursor: CursorIcon, part: PanelPart) -> Option<Rect> {
        let hit = self.register_part(part);
        self.paint.hit_cursor(rect, cursor, hit)
    }
    pub fn push_part_raw_cursor(
        &mut self, rect: Rect, cursor: CursorIcon, scroll_id: Option<ScrollId>, part: PanelPart,
    ) {
        let hit = self.register_part(part);
        self.paint.hit_raw_cursor(rect, scroll_id, cursor, hit);
    }
    pub fn declare(&mut self, parent: Option<NodeId>, id: NodeId, node: impl FnOnce() -> Node) {
        self.paint.a11y_owned(Some(parent.unwrap_or(self.a11y.parent)), id, self.component_key(), node);
    }
    fn declare_slider(
        &mut self, id: &SliderId, hit_rect: Rect, track: Rect, readout_rect: Option<Rect>,
        numeric: &NumericControl, value: f32,
    ) {
        if !self.declares_a11y() { return; }
        let (slider_aid, input_aid) = slider_author_ids(id);
        let slider_id = self.scoped_node(slider_node_id(self.panel, id));
        self.bind_a11y(slider_id, A11yBinding::Slider { id: id.clone(), numeric: numeric.clone(), value });
        if input_aid.is_some() {
            let input_id = self.scoped_node(slider_input_node_id(self.panel, id));
            self.bind_a11y(input_id, A11yBinding::SliderInput { id: id.clone(), numeric: numeric.clone(), value });
        }
        let label = slider_label(id, self.snapshot);
        if let Some(aid) = input_aid {
            let formatted = resolve_slider_fill_and_text(numeric, value).1;
            let input_id = self.scoped_node(slider_input_node_id(self.panel, id));
            self.declare(None, input_id, || {
                let mut node = slider_input_node(aid, &label, formatted, readout_rect.unwrap_or(hit_rect));
                if let Some(r) = readout_rect {
                    node.set_bounds(ak_rect(r));
                }
                node
            });
        }
        self.declare(None, slider_id, || slider_node(&SliderA11ySpec {
            author_id: &slider_aid, label: &label, hit_rect, track,
            value: f64::from(value), min: numeric.min, max: numeric.max, step: numeric.step,
        }));
    }
    pub fn with_scroll<R>(
        &mut self, viewport: Rect, content_height: f32, f: impl FnOnce(&mut Self, ScrollScope) -> R,
    ) -> R {
        let (key, offset_y, mount, parts) =
            (self.scroll_key, self.panel_scroll_offset.max(0.0), self.panel_mount, &mut *self.parts);
        let spec = ScrollSpec { key: PropertyTarget::Scroll(key), viewport, content_height, offset_y };
        let guard = self.paint.begin_scroll(self.allocator, spec, |tx, max_scroll_y| {
            let part = PanelPart::ScrollArea { key, tx, max_scroll_y };
            parts.register_keyed(mount, part.key(), part)
        });
        let scope = guard.scope;
        let prev_clip = std::mem::replace(&mut self.visible_clip, viewport);
        let res = f(self, scope);
        self.visible_clip = prev_clip;
        if self.show_scrollbars && scope.max_scroll_y > 0.5 {
            self.paint.show_scrollbars = true;
            let bar = PanelPart::Scrollbar {
                key, track: viewport, content_height, max_scroll_y: scope.max_scroll_y, tx: scope.transform,
            };
            let state = self.interaction_for(&bar, None);
            if let Some(t) = self.paint.end_scroll_with_bar(
                guard, viewport, content_height, CapyClass, state, self.theme,
            ) {
                let band = Rect::new(t.x, viewport.y, (viewport.max_x() - t.x).max(t.width), viewport.height);
                self.push_part_cursor(band, CursorIcon::Pointer, bar);
            }
        } else {
            self.paint.end_scroll(guard);
        }
        res
    }
    pub fn text(&mut self, rect: Rect, text: &str, role: TextRole, align: TextAlign) {
        paint_text(&mut self.paint, self.theme, rect, text, role, align);
        self.record(ElementKind::TextRun, rect, Some(text));
    }
    pub fn label_value_row(
        &mut self, row: Rect, label: &str, label_role: TextRole, value: &str, value_role: TextRole,
    ) {
        let grid = Grid::new(2, row.height);
        let [lr, vr] = [0, 1].map(|i| grid.cell(row.width, i).translate(row.x, row.y));
        self.text(lr, label, label_role, TextAlign::Start);
        self.text(vr, value, value_role, TextAlign::End);
    }
    pub fn separator(&mut self, rect: Rect, class: CapySeparator) {
        Separator { class, rect }.paint(&mut self.paint, self.theme);
    }
    pub fn control_button(&mut self, rect: Rect, label: &str, caption_size: bool, state: Interaction) {
        let text_rect = paint_control_button(&mut self.paint, self.theme, rect, label, caption_size, state);
        self.record(ElementKind::Button, rect, None);
        self.record(ElementKind::TextRun, text_rect, Some(label));
    }
    #[allow(clippy::too_many_arguments)]
    pub fn icon_button(
        &mut self, kind: ElementKind, rect: Rect, radius: f32, icon: &'static str,
        icon_size: f32, state: Interaction, secondary_icon: bool,
    ) {
        let icon_rect = place(rect, Span::Center { size: icon_size }, Span::Center { size: icon_size });
        paint_control_icon_button(&mut self.paint, self.theme, ControlIconButton {
            rect, radius, icon, icon_rect, state, secondary_icon,
        });
        self.record(kind, rect, None);
        self.record(ElementKind::Icon, icon_rect, Some(icon));
    }
    pub fn gradient_bar(
        &mut self, rect: Rect, radii: Radii, gradient: &GradientDefinition, selected_stop: Option<usize>,
    ) {
        paint_gradient_bar(&mut self.paint, self.theme, rect, radii, gradient, selected_stop);
    }
    pub fn menu_button(
        &mut self, rect: Rect, icon: Option<&'static str>, label: &str, action: Option<(u64, UiAction)>,
    ) {
        let state = action.as_ref().map_or(Interaction::NONE, |(k, _)| self.interaction_for_action(*k, None));
        let layout = MenuButton { class: CapyMenuButton::Standard, rect, icon, label, state }
            .paint(&mut self.paint, self.theme);
        if let Some((key, action)) = action { self.push_action_hit(rect, key, action); }
        if let (Some(n), Some(ir)) = (icon, layout.icon_rect) { self.record(ElementKind::Icon, ir, Some(n)); }
        self.record(ElementKind::MenuButton, rect, None);
        self.record(ElementKind::TextRun, layout.text_rect, Some(label));
        self.record(ElementKind::Icon, layout.chevron_rect, Some(self.theme.metrics.icons.dropdown_arrow));
    }
    pub fn numeric_slider(
        &mut self, id: SliderId, label: &str, numeric: &NumericControl, base_value: f32, rect: Rect,
    ) {
        if rect.width < slider::LABELED_MIN_WIDTH || rect.height < slider::LABELED_MIN_HEIGHT { return; }
        let (value, fill, readout, state) = self.slider_eval(&id, numeric, base_value);
        let layout = LabeledSlider::<CapySlider>::layout(
            rect, &self.theme.slider_style(CapySlider::Labeled, self.paint.tone, state),
        );
        let thumb_tx = self.slider_thumb(&id, layout.track_rect, false, fill);
        LabeledSlider {
            class: CapySlider::Labeled, label, readout: readout.as_str(),
            fill, rect, thumb_transform: thumb_tx, state,
        }.paint(&mut self.paint, self.theme);
        self.record(ElementKind::Slider, rect, Some(label));
        self.record(ElementKind::TextRun, layout.label_rect, Some(label));
        self.record(ElementKind::TextRun, layout.readout_rect, Some(readout.as_str()));
        self.bind_slider(id, thumb_tx, layout.track_rect, false, Some(rect), Some(layout.readout_rect), numeric, value);
    }
    pub fn compact_opacity_slider(
        &mut self, id: SliderId, numeric: &NumericControl, base_value: f32, rect: Rect, enabled: bool,
    ) {
        if rect.width < slider::COMPACT_MIN_WIDTH || rect.height < slider::COMPACT_MIN_HEIGHT { return; }
        let (value, fill, readout, live) = self.slider_eval(&id, numeric, base_value);
        let readout_text = format!("{readout}%");
        let thumb_tx = self.slider_thumb(&id, rect, false, fill);
        let text_r = CompactSlider {
            class: CapySlider::Compact, readout: readout_text.as_str(), fill, rect,
            thumb_transform: thumb_tx, state: live.with(Interaction::DISABLED, !enabled),
        }.paint(&mut self.paint, self.theme);
        self.record(ElementKind::Slider, rect, Some(readout_text.as_str()));
        self.record(ElementKind::TextRun, text_r, Some(readout_text.as_str()));
        self.bind_slider(id, thumb_tx, rect, false, enabled.then_some(rect), None, numeric, value);
    }
    pub fn toolbar_slider(
        &mut self, tile_id: u32, control: ToolbarControl, axis: Axis, rect: Rect, radius: f32,
    ) -> bool {
        let Some(binding) = control.slider() else { return false };
        let (numeric, brush) = (binding.numeric(), &self.snapshot.brush);
        let find = |ids: &[&str], fb: f32| {
            brush.tool_settings.iter().find(|s| ids.contains(&s.id)).map_or(fb, |s| s.value)
        };
        let (slider_id, base) = match binding {
            ToolbarNumericBinding::BrushSize => (SliderId::ToolbarSize(tile_id), find(&["size"], brush.brush.diameter)),
            ToolbarNumericBinding::BrushStrength => {
                (SliderId::ToolbarStrength(tile_id), find(&["flow", "strength"], brush.brush.opacity))
            }
        };
        let (value, fill, _, state) = self.slider_eval(&slider_id, &numeric, base);
        let compact = numeric.compact_text(f64::from(value));
        let vertical = axis == Axis::Vertical && rect.height > rect.width * POLICY_VERTICAL_ASPECT_THRESHOLD;
        let class = if vertical { CapySlider::AxisVertical } else { CapySlider::AxisHorizontal };
        let track_rect = AxisSlider::<CapySlider>::layout_track(
            rect, vertical, &self.theme.slider_style(class, self.paint.tone, state),
        );
        let thumb_tx = self.slider_thumb(&slider_id, track_rect, vertical, fill);
        self.record(ElementKind::Slider, rect, Some(compact.as_str()));
        AxisSlider {
            class, readout: compact.as_str(), fill, vertical, rect, radius, thumb_transform: thumb_tx, state,
        }.paint(&mut self.paint, self.theme);
        self.bind_slider(slider_id, thumb_tx, track_rect, vertical, Some(rect), None, &numeric, value);
        true
    }
}

pub fn resolve_slider_fill_and_text(numeric: &NumericControl, value: f32) -> (f32, String) {
    match numeric.resolve(f64::from(value), NumericOperation::Format) {
        Ok(resolved) => (resolved.fill as f32, resolved.text),
        Err(_) => {
            let span = (numeric.soft_max - numeric.soft_min).max(POLICY_SLIDER_SPAN_EPSILON);
            let fill = ((f64::from(value) - numeric.soft_min) / span).clamp(0.0, 1.0) as f32;
            let text = format!("{:.*}", numeric.digits as usize, f64::from(value) * numeric.scale);
            (fill, text)
        }
    }
}

pub fn resolve_slider_position(numeric: &NumericControl, current: f32, position: f32) -> f32 {
    let op = NumericOperation::Position { position: f64::from(position.clamp(0.0, 1.0)) };
    numeric.resolve(f64::from(current), op).map_or(current, |r| r.value as f32)
}

fn slider_author_ids(id: &SliderId) -> (String, Option<String>) {
    match id {
        SliderId::ToolSetting(n) => (format!("tool-setting-{n}-slider"), Some(format!("tool-setting-{n}"))),
        SliderId::LayerOpacity(_) => ("layer-opacity-slider".to_owned(), Some("layer-opacity".to_owned())),
        SliderId::ToolbarSize(t) => (format!("toolbar-size-{t}-slider"), None),
        SliderId::ToolbarStrength(t) => (format!("toolbar-strength-{t}-slider"), None),
        SliderId::LayerProperty { key, .. } => (format!("layer-property-{key}-slider"), None),
        SliderId::ProofNumber(k) => (format!("proof-{k}-slider"), None),
    }
}

fn slider_label(id: &SliderId, snap: &UiSnapshot) -> String {
    let loc = &snap.settings.localization;
    match id {
        SliderId::ToolbarSize(_) => loc.text(MessageId::WORKSPACE_CONTROL_BRUSH_SIZE).to_string(),
        SliderId::ToolbarStrength(_) => loc.text(MessageId::WORKSPACE_CONTROL_BRUSH_OPACITY).to_string(),
        SliderId::ToolSetting(name) => snap.brush.tool_settings.iter().find(|ts| ts.id == *name)
            .map_or_else(|| (*name).to_owned(), |ts| ts.label.to_string()),
        SliderId::LayerOpacity(_) => loc.text(MessageId::RESOURCES_OPACITY).to_string(),
        SliderId::LayerProperty { key, .. } => snap.document.layer_properties.controls.iter()
            .find(|c| c.key == *key).map_or_else(|| key.clone(), |c| c.label.clone()),
        SliderId::ProofNumber(key) => (*key).to_owned(),
    }
}
