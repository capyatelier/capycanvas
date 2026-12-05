use std::collections::HashMap;

use accesskit::{Node, NodeId};
use ctk::a11y::{SliderA11ySpec, keyed_node, value_input_node, slider_node};
use ctk::{
    Interaction, LocalHit, MountId, PaintCtx,
    PartTable, ScrollScope, ScrollSpec, ScrollView,
    Span, StableTransformPool, place,
};
use ctk_scene::{CursorIcon, Radii, Rect, ScrollId, TextAlign, TransformId};
use layer_core::{GradientDefinition, color::hdr::SdrRendition};
use layer_ui::{
    DockLayout, GroupPlacement, MessageId, NumericControl,
    NumericOperation, Panel, UiAction, UiSnapshot,
};
use layer_ui_kit::components::controls::{
    ControlIconButton, PanelSliderDraw, TextRole, paint_control_button, paint_control_icon_button,
    paint_gradient_bar, paint_separator, paint_text,
};
use layer_ui_kit::{CapyClass, CapySeparator, CapyTheme, components::layer_row::BubbleCardLayout, metrics::slider};

use crate::a11y::{slider_input_node_id, slider_node_id};
use crate::hit::{ComponentKey, PanelSlot};
use crate::host::{BuildFrameCtx, HostState};
use crate::inventory::{ElementKind, PanelInventory, WorkspaceInventory};
use crate::panels::{AppSliderGroup, PanelPart, PanelPartKey, PanelSharedData, navigator::NavigatorOverviewSpec};
use crate::retained::CapyPaintCtx;
use crate::targets::A11yBinding;
use crate::{SliderId, property_nodes::PropertyTarget};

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
    pub requested_toolbar_stamp: bool,
    pub(crate) toolbar_transient: Option<ctk_scene::NonmodalTransient>,
    pub requested_filter_previews: Vec<std::sync::Arc<str>>,
    pub waveform_request: Option<layer_ui::snapshot::WaveformRequest>,
    pub navigator_overviews: Vec<NavigatorOverviewSpec>,
    pub(crate) inventory: Option<PanelInventory>,
}
impl PanelRenderOutput {
    pub(crate) fn merge_from(&mut self, other: &Self, translation: [f32; 2], inventory: Option<&mut WorkspaceInventory>) {
        let [dx, dy] = translation;
        if let (Some(workspace), Some(panel)) = (inventory, other.inventory.as_ref()) {
            workspace.insert(panel.translated(dx, dy));
        }
        self.requested_thumbnails.extend_from_slice(&other.requested_thumbnails);
        self.requested_brush_swatches.extend_from_slice(&other.requested_brush_swatches);
        self.requested_toolbar_stamp |= other.requested_toolbar_stamp;
        if let Some(receipt) = other.toolbar_transient { self.toolbar_transient = Some(receipt.translated(dx, dy)); }
        for id in &other.requested_filter_previews {
            if !self.requested_filter_previews.contains(id) { self.requested_filter_previews.push(id.clone()); }
        }
        if let Some(request) = &other.waveform_request { self.waveform_request = Some(request.clone()); }
        self.navigator_overviews.extend(other.navigator_overviews.iter().map(|ov| NavigatorOverviewSpec {
            overview_rect: ov.overview_rect.translate(dx, dy), clip_rect: ov.clip_rect.translate(dx, dy), ..*ov
        }));
    }
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_mounted_panel<'a>(
    s: &HostState, f: &BuildFrameCtx<'a>, out: &mut CapyPaintCtx<'_>,
    slot: PanelSlot, panel: Panel, body: Rect, a11y_parent: NodeId,
    snapshot: &'a UiSnapshot, group: Option<(&'a DockLayout, &'a GroupPlacement)>,
    output: &mut PanelRenderOutput,
) {
    let panel_key = ComponentKey::Panel(slot, panel);
    let Some(panel_mount) = out.mount_id(&panel_key) else { return };
    let mut mounted = crate::targets::MountedParts::take_panel(&s.parts_builder, panel_mount);
    {
        let mut pctx = PanelContentContext {
            paint: out.reborrow(), parts: &mut mounted.hits, a11y_bindings: &mut mounted.a11y,
            panel_mount, slot,
            is_primary: s.panels.is_primary(panel_mount), panel, shared: &s.panels.shared,
            snapshot, group, theme: &f.theme,
            optimistic_sdr: f.optimistic_sdr, scroll_state: None,
            slider_overrides: None, allocator: &s.allocator, a11y_parent,
            output, panel_clip: body, viewport: f.viewport, show_scrollbars: f.show_scrollbars,
        };
        let card = match slot {
            PanelSlot::Bubble(id) => snapshot.bubbles.iter().find(|b| b.view.id == id).and_then(|b| b.view.card.as_ref()).map(|card| (id, card)),
            _ => None,
        };
        let card = card.map(|(id, card)| (id, card, BubbleCardLayout::compute(body, card.full, card.properties,
            card.full && !card.properties && !snapshot.document.layer_properties.disclosure.summary.is_empty(), &f.theme.metrics)));
        let content = card.as_ref().map_or(body, |(_, _, layout)| layout.content);
        if group.is_none() || (content.width >= layer_ui_kit::metrics::panel::MIN_BODY_EXTENT
            && content.height >= layer_ui_kit::metrics::panel::MIN_BODY_EXTENT)
        {
            pctx.panel_clip = content;
            s.panels.paint_panel(panel_mount, &mut pctx, content);
            if let Some((id, card, layout)) = card {
                pctx.panel_clip = body;
                paint_bubble_card_footer(&mut pctx, id, card, &layout);
            }
        }
    }
    if group.is_some() {
        out.stamp_hit_owners(|h| match mounted.hits.resolve_hit(*h) {
            Some(PanelPart::TileGrip { .. }) => ComponentKey::Workspace,
            _ => panel_key,
        });
    } else {
        out.stamp_owner(panel_key);
    }
    s.parts_builder.publish(panel_mount, crate::targets::MountedParts::Panel(panel, mounted));
}

fn paint_bubble_card_footer(ctx: &mut PanelContentContext<'_>, id: u32, card: &layer_ui::BubbleCard, layout: &BubbleCardLayout) {
    use crate::panels::{bind_panel_button, PanelButtonOptions};
    use layer_ui::{BubbleAction, LayerFooterButton};
    use layer_ui_kit::components::layer_row::{paint_layer_footer_button, paint_layer_icon, LayerIconTone};
    let (snapshot, theme) = (ctx.snapshot, ctx.theme);
    let m = &theme.metrics;
    ctx.separator(layout.divider, CapySeparator::Divider);
    if let Some((add, icon)) = layout.add {
        let action = snapshot.document.layer_tools.footer.iter().find(|slot| slot.button == LayerFooterButton::NewLayer && slot.item.enabled).and_then(|slot| slot.item.action.clone());
        let key = ctk::hash_key(("bubble-new-layer", id));
        let state = ctx.action_state(key, action.is_some());
        paint_layer_footer_button(&mut ctx.paint, ctx.theme, add, icon, "layer-add-layer-symbolic", state);
        let label = snapshot.settings.localization.text(MessageId::COMMAND_ADD_LAYER);
        bind_panel_button(ctx, add, key, action.clone(), &label, PanelButtonOptions { author_id: Some("bubble-new-layer"), enabled: action.is_some(), ..Default::default() });
    }
    let props = &snapshot.document.layer_properties;
    let enabled = props.drawer_toggle_enabled(card.properties);
    let label = if card.full { if card.properties { &props.disclosure.return_label } else { &props.disclosure.label } } else { &card.disclosure };
    let key = ctk::hash_key(("bubble-layer-properties", id));
    let state = ctx.action_state(key, enabled);
    paint_layer_footer_button(&mut ctx.paint, ctx.theme, layout.disclosure, layout.chevron, "layer-chevron-down-symbolic", state);
    if let Some(icon) = layout.icon {
        paint_layer_icon(&mut ctx.paint, ctx.theme, icon, "layer-properties-symbolic", m.icon.md, LayerIconTone::Active, Interaction::default());
    }
    ctx.text(layout.label, label, TextRole::Body, layout.align);
    if let Some(summary) = layout.summary { ctx.text(summary, &props.disclosure.summary, TextRole::CaptionSecondary, layout.align); }
    bind_panel_button(ctx, layout.disclosure, key, UiAction::Bubble { action: BubbleAction::Properties { id } }, label,
        PanelButtonOptions { author_id: Some("bubble-layer-properties"), enabled, ..Default::default() });
}

pub struct PanelContentContext<'a> {
    pub paint: PaintCtx<'a, LocalHit, ComponentKey>, pub parts: &'a mut PartTable<PanelPart, PanelPartKey>,
    pub(crate) a11y_bindings: &'a mut HashMap<NodeId, A11yBinding>,
    pub panel_mount: MountId, pub slot: PanelSlot, pub is_primary: bool,
    pub panel: Panel, pub shared: &'a PanelSharedData, pub snapshot: &'a UiSnapshot,
    pub group: Option<(&'a DockLayout, &'a GroupPlacement)>, pub theme: &'a CapyTheme,
    pub optimistic_sdr: Option<SdrRendition>, pub(crate) scroll_state: Option<&'a ScrollView>,
    pub(crate) slider_overrides: Option<&'a AppSliderGroup>, pub allocator: &'a StableTransformPool<PropertyTarget>,
    pub a11y_parent: NodeId, pub output: &'a mut PanelRenderOutput,
    pub(crate) panel_clip: Rect, pub viewport: [f32; 2], pub show_scrollbars: bool,
}

pub(crate) use ctk::paint::MountedFocus;
use ctk::paint::MountedControlSpec;

pub(crate) fn panel_button_base_node(panel: Panel, key: &PanelPartKey) -> Option<NodeId> {
    let (kind, key) = match *key {
        PanelPartKey::Action(key) => ("panel-action", key),
        PanelPartKey::CircleAction(key) => ("panel-circle-action", key),
        PanelPartKey::Menu(key) => ("panel-menu", key),
        PanelPartKey::Local(key) => ("panel-local", key),
        _ => return None,
    };
    Some(NodeId(ctk::hash_key((kind, panel, key))))
}

pub(crate) fn scoped_panel_node(primary: bool, mount: MountId, base: NodeId) -> NodeId {
    if primary { base } else { keyed_node(base.0, mount) }
}

enum NumericNode { Slider { track: Rect }, Readout, Standalone { enabled: bool } }

impl PanelContentContext<'_> {
    pub fn component_key(&self) -> ComponentKey { ComponentKey::Panel(self.slot, self.panel) }
    pub(crate) fn bubble_card(&self) -> Option<(u32, &layer_ui::BubbleCard)> {
        let PanelSlot::Bubble(id) = self.slot else { return None; };
        self.snapshot.bubbles.iter().find(|bubble| bubble.view.id == id).and_then(|bubble| bubble.view.card.as_ref()).map(|card| (id, card))
    }
    pub fn interactive(&self) -> bool { self.paint.interactive }
    pub fn declares_a11y(&self) -> bool { self.paint.declares_a11y() }
    pub fn scoped_node(&self, base: NodeId) -> NodeId {
        scoped_panel_node(self.is_primary, self.panel_mount, base)
    }
    pub(crate) fn bind_a11y(&mut self, node: NodeId, binding: A11yBinding) {
        if self.declares_a11y() {
            self.a11y_bindings.insert(node, binding);
        }
    }
    pub(crate) fn button_node(&self, key: &PanelPartKey) -> Option<NodeId> {
        panel_button_base_node(self.panel, key).map(|node| self.scoped_node(node))
    }
    fn register_focus(&mut self, node: NodeId, hit: LocalHit, focus: MountedFocus) {
        let owner = self.component_key();
        focus.register(&mut self.paint, owner, hit, node);
    }
    pub(crate) fn mount_control(&mut self, rect: Rect, part: PanelPart, spec: MountedControlSpec,
        mask: Option<ctk_scene::HitMask>,
    ) -> Option<(LocalHit, Rect)> {
        self.paint.resolve_hit_rect(rect)?;
        use ctk::paint::MountedHitShape;
        let shape = mask.map(MountedHitShape::Mask).unwrap_or_else(|| if matches!(part, PanelPart::CircleAction { .. }) { MountedHitShape::Circle } else { MountedHitShape::Rect });
        let hit = self.register_part(part);
        let (owner, clip) = (self.component_key(), self.visible_clip());
        ctk::paint::MountedControl { hit, spec, shape }
            .bind(&mut self.paint, owner, rect, clip).map(|world| (hit, world))
    }
    pub(crate) fn bind_control(&mut self, rect: Rect, part: PanelPart, spec: MountedControlSpec,
        mask: Option<ctk_scene::HitMask>,
        semantics: impl FnOnce(LocalHit, Rect) -> (A11yBinding, Node),
    ) -> Option<Rect> {
        let node = spec.node;
        let (hit, world) = self.mount_control(rect, part, spec, mask)?;
        if self.declares_a11y() {
            let (binding, declaration) = semantics(hit, world.intersect(self.visible_clip()));
            self.bind_a11y(node, binding);
            self.declare_scrolled(None, node, rect, || declaration);
        }
        Some(world)
    }
    pub fn interaction_for_part(&mut self, key: &PanelPartKey, a11y_node: Option<NodeId>) -> Interaction {
        let probe = self.parts.lookup_keyed(self.panel_mount, key)
            .unwrap_or_else(|| LocalHit::probe(self.panel_mount, key.token()));
        let node = a11y_node.or_else(|| self.button_node(key));
        self.paint.interaction_for_owned(&self.component_key(), &probe, node)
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
    pub(crate) fn slider_eval(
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
        let clip = self.visible_clip();
        let Some(inv) = self.output.inventory.as_mut() else { return };
        inv.record_visible(kind, rect, text, self.paint.scroll_y(), clip);
    }
    pub fn slider_override(&self, id: &SliderId) -> Option<f32> {
        self.slider_overrides.and_then(|sliders| sliders.optimistic_value(id))
    }
    pub fn slider_value(&self, id: &SliderId, base: f32) -> f32 {
        self.slider_override(id).unwrap_or(base)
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
        let a11y_track = match id {
            SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) => rect,
            _ => track,
        };
        let node = self.scoped_node(slider_node_id(self.panel, &id));
        let cursor = match id {
            SliderId::ToolSetting(_) | SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) => CursorIcon::Default,
            _ if vertical => CursorIcon::NsResize,
            _ => CursorIcon::EwResize,
        };
        let part = PanelPart::Slider {
            id: id.clone(), tx, track_offset: track.translate(-rect.x, -rect.y), vertical, numeric: numeric.clone(), value,
        };
        let hit = self.register_part(part);
        if let Some(bounds) = readout_rect && self.declares_a11y() {
            let input = self.scoped_node(slider_input_node_id(self.panel, &id));
            self.declare_numeric(input, &id, numeric, value, bounds, NumericNode::Readout, Some((hit, 0)));
        }
        self.declare_numeric(node, &id, numeric, value, rect, NumericNode::Slider { track: a11y_track }, Some((hit, 0)));
        if matches!(self.panel, Panel::ToolSettings | Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_)) {
            self.register_focus(node, hit, MountedFocus::Numeric);
        }
        self.paint.hit_raw_cursor(rect.translate(0.0, -sy), scroll_id, cursor, hit);
    }
    pub fn bind_numeric_readout(&mut self, node: NodeId, part: PanelPart, rect: Rect, editing: bool) -> LocalHit {
        let hit = self.register_part(part);
        self.register_focus(node, hit, if editing { MountedFocus::NumericText } else { MountedFocus::Numeric });
        self.paint.hit_cursor(rect, if editing { CursorIcon::Text } else { CursorIcon::NsResize }, hit);
        hit
    }
    pub(crate) fn bind_standalone_numeric(&mut self, id: SliderId, rect: Rect, numeric: &NumericControl, value: f32, enabled: bool, editing: bool) {
        let node = self.scoped_node(slider_input_node_id(self.panel, &id));
        let Some((world, _)) = self.paint.resolve_hit_rect(rect) else { return };
        if world.intersect(self.visible_clip()).is_empty() { return; }
        let binding = enabled.then(|| (self.bind_numeric_readout(node, PanelPart::NumericReadout { id: id.clone(), numeric: numeric.clone(), value }, rect, editing), 0));
        self.declare_numeric(node, &id, numeric, value, rect, NumericNode::Standalone { enabled }, binding);
    }
    pub fn bind_range_handles(&mut self, part: PanelPart, layout: layer_ui_kit::components::number_row::RangeSliderRowLayout) {
        let PanelPart::NumericRange { ids, numerics, values, vertical } = &part else { return };
        let hit = self.register_part(part.clone());
        for (i, handle) in [layout.slider.low_handle, layout.slider.high_handle].into_iter().enumerate() {
            let id = &ids[i];
            let node = self.scoped_node(slider_input_node_id(self.panel, id));
            self.register_focus(node, hit, MountedFocus::Numeric);
            self.declare_numeric(node, id, &numerics[i], values[i], handle, NumericNode::Slider { track: Rect::ZERO }, Some((hit, i as u8)));
        }
        let cursor = if *vertical { CursorIcon::NsResize } else { CursorIcon::EwResize };
        self.paint.hit_cursor(layout.slider_rect, cursor, hit);
    }
    pub fn push_action_hit(&mut self, rect: Rect, key: u64, action: UiAction) -> Option<Rect> {
        self.push_part_cursor(rect, CursorIcon::Pointer, PanelPart::Action { key, action })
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
        self.paint.a11y_owned(Some(parent.unwrap_or(self.a11y_parent)), id, self.component_key(), node);
    }
    pub fn declare_scrolled(&mut self, parent: Option<NodeId>, id: NodeId, rect: Rect, node: impl FnOnce() -> Node) {
        let (owner, clip) = (self.component_key(), self.visible_clip());
        self.paint.a11y_owned_scrolled(Some(parent.unwrap_or(self.a11y_parent)), id, owner, rect, clip, node);
    }
    fn declare_numeric(&mut self, node: NodeId, id: &SliderId, numeric: &NumericControl, value: f32, bounds: Rect, kind: NumericNode, target: Option<(LocalHit, u8)>) {
        if !self.declares_a11y() { return; }
        let (author, label, editable) = slider_presentation(id, self.snapshot);
        let enabled = !matches!(kind, NumericNode::Standalone { enabled: false });
        let input = !matches!(kind, NumericNode::Slider { .. });
        let declaration = match kind {
            NumericNode::Slider { track } => slider_node(&SliderA11ySpec { author_id: &format!("{author}-slider"), label: &label, hit_rect: bounds, track,
                value: f64::from(value), min: numeric.min, max: numeric.max, step: numeric.step }),
            NumericNode::Readout | NumericNode::Standalone { .. } => {
                if matches!(kind, NumericNode::Readout) && !editable { return; }
                let label = if matches!(kind, NumericNode::Readout) {
                    layer_ui::NumericLabels::new(&label, &self.snapshot.settings.localization).edit
                } else { label };
                value_input_node(if editable { author } else { String::new() }, label, resolve_slider_fill_and_text(numeric, value).1, bounds, enabled)
            }
        };
        if let Some((hit, index)) = target { self.bind_a11y(node, A11yBinding::Numeric { hit, index, input }); }
        let bounds = declaration.bounds().map(|b| Rect::new(b.x0 as f32, b.y0 as f32, b.width() as f32, b.height() as f32));
        if let Some(bounds) = bounds { self.declare_scrolled(None, node, bounds, || declaration); }
        else { self.declare(None, node, || declaration); }
    }
    pub fn visible_clip(&self) -> Rect {
        self.paint.active_scroll().map_or(self.panel_clip, |scroll| scroll.viewport)
    }
    pub fn with_scroll<R>(
        &mut self, viewport: Rect, content_height: f32, f: impl FnOnce(&mut Self, ScrollScope) -> R,
    ) -> R {
        let scroll = self.scroll_state.expect("scrolling panels own a ScrollView");
        let (key, offset_y, mount, parts) = (scroll.key(), scroll.offset_y(), self.panel_mount, &mut *self.parts);
        let spec = ScrollSpec { key: PropertyTarget::Scroll(key), viewport, content_height, offset_y };
        let guard = self.paint.begin_scroll(self.allocator, spec, |tx, max_scroll_y| {
            let part = PanelPart::ScrollArea { key, tx, max_scroll_y };
            parts.register_keyed(mount, part.key(), part)
        });
        let scope = guard.scope;
        let res = f(self, scope);
        if self.show_scrollbars && scope.max_scroll_y > 0.5 {
            self.paint.show_scrollbars = true;
            let bar = PanelPart::Scrollbar {
                key, track: viewport, content_height,
            };
            let state = self.interaction_for(&bar, None);
            if let Some(band) = self.paint.end_scroll_with_bar(guard, viewport, content_height, CapyClass, state, self.theme) {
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
    pub fn separator(&mut self, rect: Rect, class: CapySeparator) {
        paint_separator(&mut self.paint, self.theme, rect, class);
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
        &mut self, rect: Rect, radii: Radii, gradient: &GradientDefinition, selected_stop: Option<usize>, interaction: Interaction,
    ) {
        paint_gradient_bar(&mut self.paint, self.theme, rect, radii, gradient, selected_stop, interaction);
    }
    pub fn numeric_slider(
        &mut self, id: SliderId, label: &str, numeric: &NumericControl, base_value: f32, rect: Rect,
    ) {
        self.numeric_slider_enabled(id, label, numeric, base_value, rect, true);
    }
    pub fn numeric_slider_enabled(
        &mut self, id: SliderId, label: &str, numeric: &NumericControl, base_value: f32, rect: Rect, enabled: bool,
    ) {
        if rect.width < slider::LABELED_MIN_WIDTH || rect.height < slider::LABELED_MIN_HEIGHT { return; }
        self.paint_numeric_slider(id, Some(label), numeric, base_value, rect, enabled);
    }
    pub fn compact_opacity_slider(
        &mut self, id: SliderId, numeric: &NumericControl, base_value: f32, rect: Rect, enabled: bool,
    ) {
        if rect.width < slider::COMPACT_MIN_WIDTH || rect.height < slider::COMPACT_MIN_HEIGHT { return; }
        self.paint_numeric_slider(id, None, numeric, base_value, rect, enabled);
    }
    fn paint_numeric_slider(&mut self, id: SliderId, label: Option<&str>, numeric: &NumericControl, base_value: f32, rect: Rect, enabled: bool) {
        let (value, fill, mut readout, state) = self.slider_eval(&id, numeric, base_value);
        if label.is_none() { readout.push('%'); }
        let (sy, clip) = (self.paint.scroll_y(), self.visible_clip());
        let record = PanelInventory::recorder(self.output.inventory.as_mut(), sy, clip);
        let layout = PanelSliderDraw { label, readout: &readout, fill, rect, state: state.with(Interaction::DISABLED, !enabled) }
            .paint(&mut self.paint, self.theme, self.allocator, PropertyTarget::SliderThumb(self.panel_mount, id.clone()), record);
        self.bind_slider(id, layout.thumb, layout.track, false, enabled.then_some(rect), Some(layout.readout), numeric, value);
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

fn slider_presentation(id: &SliderId, snap: &UiSnapshot) -> (String, String, bool) {
    let text = |key| snap.settings.localization.text(key).to_string();
    match id {
        SliderId::ToolSetting(name) => (format!("tool-setting-{name}"), snap.brush.tool_settings.iter().find(|setting| setting.id == *name)
            .map_or_else(|| (*name).to_owned(), |setting| setting.label.to_string()), true),
        SliderId::LayerOpacity(_) => ("layer-opacity".into(), text(MessageId::RESOURCES_OPACITY), true),
        SliderId::ToolbarSize(tool) => (format!("toolbar-size-{tool}"), text(MessageId::WORKSPACE_CONTROL_BRUSH_SIZE), false),
        SliderId::ToolbarStrength(tool) => (format!("toolbar-strength-{tool}"), text(MessageId::WORKSPACE_CONTROL_BRUSH_OPACITY), false),
        SliderId::LayerProperty { key, .. } => (format!("layer-property-{key}"), snap.document.layer_properties.controls.iter()
            .find(|control| control.key == *key).map_or_else(|| key.clone(), |control| control.label.clone()), false),
        SliderId::GradientPosition { target, .. } => {
            let prefix = match target { layer_ui::GradientDestination::Tool { .. } => "gradient".into(), layer_ui::GradientDestination::Effect { key, .. } => format!("gradient-{key}") };
            (format!("{prefix}-position"), text(MessageId::TOOL_CONTROL_GROUP_POSITION), true)
        }
        SliderId::ProofNumber(key) => (format!("proof-{key}"), layer_ui::proof_panel::number_label(key).map_or_else(|| (*key).to_owned(), text), false),
    }
}
