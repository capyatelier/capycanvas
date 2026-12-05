use std::collections::HashMap;

use accesskit::{Node, NodeId};
use ctk::a11y::{SliderA11ySpec, ak_rect, keyed_node, slider_input_node, slider_node};
use ctk::{
    CompactSlider, Interaction, LabeledSlider, LocalHit, MountId, PaintCtx,
    PartTable, ScrollScope, ScrollSpec, ScrollView, Separator, SliderCatalog,
    Span, StableTransformPool, place,
};
use ctk_scene::{CursorIcon, Radii, Rect, ScrollId, TextAlign, TransformId};
use layer_core::{GradientDefinition, color::hdr::SdrRendition};
use layer_ui::{
    DockLayout, GroupPlacement, MessageId, NumericControl,
    NumericOperation, Panel, UiAction, UiSnapshot,
};
use layer_ui_kit::components::controls::{
    ControlIconButton, TextRole, paint_control_button, paint_control_icon_button,
    paint_gradient_bar, paint_text,
};
use layer_ui_kit::{CapyClass, CapySeparator, CapySlider, CapyTheme, metrics::slider};

use crate::a11y::{slider_input_node_id, slider_node_id};
use crate::hit::{ComponentKey, PanelSlot};
use crate::host::{BuildFrameCtx, HostState};
use crate::inventory::{ElementKind, PanelInventory};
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
    pub toolbar_transient: Option<ctk_scene::NonmodalTransient>,
    pub requested_filter_previews: Vec<std::sync::Arc<str>>,
    pub waveform_request: Option<layer_ui::snapshot::WaveformRequest>,
    pub navigator_overviews: Vec<NavigatorOverviewSpec>,
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_mounted_panel<'a>(
    s: &HostState, f: &BuildFrameCtx<'a>, out: &mut CapyPaintCtx<'_>,
    slot: PanelSlot, panel: Panel, body: Rect, a11y_parent: NodeId,
    snapshot: &'a UiSnapshot, group: Option<(&'a DockLayout, &'a GroupPlacement)>,
    output: &mut PanelRenderOutput, inventory: Option<&mut PanelInventory>,
) {
    let panel_key = ComponentKey::Panel(slot, panel);
    let Some(panel_mount) = out.mount_id(&panel_key) else { return };
    let mut mounted = s.parts_builder.take_panel(panel_mount);
    {
        let mut pctx = PanelContentContext {
            paint: out.reborrow(), parts: &mut mounted.hits, a11y_bindings: &mut mounted.a11y,
            panel_mount, slot,
            is_primary: s.panels.is_primary(panel_mount), panel, shared: &s.panels.shared,
            snapshot, group, theme: &f.theme,
            optimistic_sdr: f.optimistic_sdr, scroll_state: None,
            slider_overrides: None, allocator: &s.allocator, a11y_parent,
            output, inventory, panel_clip: body, viewport: f.viewport, show_scrollbars: f.show_scrollbars,
        };
        let card = match slot {
            PanelSlot::Bubble(id) => snapshot.bubbles.iter().find(|b| b.view.id == id).and_then(|b| b.view.card.as_ref()).map(|card| (id, card)),
            _ => None,
        };
        let content = if card.is_some() { Rect::new(body.x, body.y, body.width, (body.height - layer_ui::LayerDrawerSizing::FOOTER_HEIGHT).max(0.)) } else { body };
        if group.is_none() || (content.width >= layer_ui_kit::metrics::panel::MIN_BODY_EXTENT
            && content.height >= layer_ui_kit::metrics::panel::MIN_BODY_EXTENT)
        {
            pctx.panel_clip = content;
            s.panels.paint_panel(panel_mount, &mut pctx, content);
            if let Some((id, card)) = card {
                pctx.panel_clip = body;
                paint_bubble_card_footer(&mut pctx, id, card, Rect::new(body.x, content.max_y(), body.width, body.height - content.height));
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
    s.parts_builder.put_panel(panel_mount, panel, mounted);
}

fn paint_bubble_card_footer(ctx: &mut PanelContentContext<'_>, id: u32, card: &layer_ui::BubbleCard, footer: Rect) {
    use crate::panels::{bind_panel_button, PanelButtonOptions};
    use layer_ui::{BubbleAction, LayerFooterButton};
    use layer_ui_kit::components::layer_row::paint_layer_footer_button;
    let (snapshot, theme) = (ctx.snapshot, ctx.theme);
    let m = &theme.metrics;
    ctx.separator(Rect::new(footer.x, footer.y, footer.width, 1.), CapySeparator::Divider);
    let footer = Rect::new(footer.x, footer.y + 1., footer.width, (footer.height - 1.).max(0.));
    let mut disclosure_rect = footer;
    if !card.full && !card.properties {
        let add = Rect::new(footer.x, footer.y, footer.height, footer.height);
        let icon = place(add, Span::Center { size: m.icon.md }, Span::Center { size: m.icon.md });
        let action = snapshot.document.layer_tools.footer.iter().find(|slot| slot.button == LayerFooterButton::NewLayer && slot.item.enabled).and_then(|slot| slot.item.action.clone());
        let key = ctk::hash_key(("bubble-new-layer", id));
        let state = ctx.action_state(key, action.is_some());
        paint_layer_footer_button(&mut ctx.paint, ctx.theme, add, icon, "layer-add-layer-symbolic", state);
        let label = snapshot.settings.localization.text(MessageId::COMMAND_ADD_LAYER);
        bind_panel_button(ctx, add, key, action.clone(), &label, PanelButtonOptions { author_id: Some("bubble-new-layer"), enabled: action.is_some(), ..Default::default() });
        disclosure_rect.x += add.width;
        disclosure_rect.width -= add.width;
    }
    let props = &snapshot.document.layer_properties;
    let enabled = props.drawer_toggle_enabled(card.properties);
    let label = if card.full { if card.properties { &props.disclosure.return_label } else { &props.disclosure.label } } else { &card.disclosure };
    let summary = (card.full && !card.properties && !props.disclosure.summary.is_empty()).then_some(props.disclosure.summary.as_str());
    let key = ctk::hash_key(("bubble-layer-properties", id));
    let state = ctx.action_state(key, enabled);
    let chevron = Rect::new(disclosure_rect.max_x() - m.spacing.panel_inset - m.icon.sm, disclosure_rect.y + (disclosure_rect.height - m.icon.sm) * 0.5, m.icon.sm, m.icon.sm);
    paint_layer_footer_button(&mut ctx.paint, ctx.theme, disclosure_rect, chevron, "layer-chevron-down-symbolic", state);
    let mut label_left = disclosure_rect.x + m.spacing.panel_inset;
    if card.full {
        let icon = Rect::new(label_left, disclosure_rect.y + (disclosure_rect.height - m.icon.md) * 0.5, m.icon.md, m.icon.md);
        ctx.paint.declare(icon).icon("layer-properties-symbolic", ctx.theme.palette.text, Some(m.icon.md)).finish();
        label_left += icon.width + m.spacing.sm;
    }
    let width = (chevron.x - m.spacing.sm - label_left).max(0.);
    let align = if card.full { TextAlign::Start } else { TextAlign::End };
    let label_height = m.typography.body.line_height;
    let summary_height = summary.map_or(0., |_| m.typography.caption.line_height);
    let y = disclosure_rect.y + (disclosure_rect.height - label_height - summary_height) * 0.5;
    ctx.text(Rect::new(label_left, y, width, label_height), label, TextRole::Body, align);
    if let Some(summary) = summary { ctx.text(Rect::new(label_left, y + label_height, width, summary_height), summary, TextRole::CaptionSecondary, align); }
    bind_panel_button(ctx, disclosure_rect, key, UiAction::Bubble { action: BubbleAction::Properties { id } }, label,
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
    pub inventory: Option<&'a mut PanelInventory>, pub(crate) panel_clip: Rect, pub viewport: [f32; 2], pub show_scrollbars: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum MountedFocus { Button, Numeric, NumericText, Text }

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
    pub(crate) fn register_focus(&mut self, node: NodeId, part_key: u64, focus: MountedFocus) {
        self.paint.register_focus_owned(ctk::FocusEntry {
            node, mount: self.panel_mount, part_key, scope: ctk::FocusScopeId::ROOT,
            takes_text: matches!(focus, MountedFocus::Text | MountedFocus::NumericText),
            takes_space: matches!(focus, MountedFocus::Text | MountedFocus::Button),
        }, self.component_key());
    }
    pub(crate) fn mount_control(&mut self, rect: Rect, part: PanelPart, node: NodeId,
        cursor: CursorIcon, focus: MountedFocus, mask: Option<ctk_scene::HitMask>,
    ) -> Option<(LocalHit, Rect)> {
        self.paint.resolve_hit_rect(rect)?;
        let circle = matches!(part, PanelPart::CircleAction { .. });
        let hit = self.register_part(part);
        let world = if let Some(mask) = mask { self.paint.masked_hit(rect, mask, cursor, hit) }
            else if circle { self.paint.circle_hit_cursor(rect, cursor, hit) }
            else { self.paint.hit_cursor(rect, cursor, hit) }?;
        if world.intersect(self.visible_clip()).is_empty() { return None; }
        self.register_focus(node, hit.part_key, focus);
        Some((hit, world))
    }
    pub(crate) fn bind_control(&mut self, rect: Rect, part: PanelPart, node: NodeId,
        cursor: CursorIcon, focus: MountedFocus, mask: Option<ctk_scene::HitMask>,
        semantics: impl FnOnce(LocalHit, Rect) -> (A11yBinding, Node),
    ) -> Option<Rect> {
        let (hit, world) = self.mount_control(rect, part, node, cursor, focus, mask)?;
        if self.declares_a11y() {
            let (binding, declaration) = semantics(hit, world.intersect(self.visible_clip()));
            self.bind_a11y(node, binding);
            self.declare(None, node, || declaration);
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
        let Some(inv) = self.inventory.as_deref_mut() else { return };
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
        let (sr, st) = (rect.translate(0.0, -sy), track.translate(0.0, -sy));
        let s_readout = readout_rect.map(|r| r.translate(0.0, -sy));
        let a11y_track = match id {
            SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) => sr,
            _ => st,
        };
        self.declare_slider(&id, sr, a11y_track, s_readout, numeric, value);
        let node = self.scoped_node(slider_node_id(self.panel, &id));
        let cursor = match id {
            SliderId::ToolSetting(_) | SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) => CursorIcon::Default,
            _ if vertical => CursorIcon::NsResize,
            _ => CursorIcon::EwResize,
        };
        let part = PanelPart::Slider {
            id, tx, track_offset: st.translate(-sr.x, -sr.y), vertical, numeric: numeric.clone(), value,
        };
        if matches!(self.panel, Panel::ToolSettings | Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_)) {
            self.register_focus(node, part.part_key(), MountedFocus::Numeric);
        }
        self.push_part_raw_cursor(sr, cursor, scroll_id, part);
    }
    pub fn bind_numeric_readout(&mut self, node: NodeId, part: PanelPart, rect: Rect, editing: bool) {
        self.register_focus(node, part.part_key(), if editing { MountedFocus::NumericText } else { MountedFocus::Numeric });
        self.push_part_cursor(rect, if editing { CursorIcon::Text } else { CursorIcon::NsResize }, part);
    }
    pub(crate) fn bind_standalone_numeric(&mut self, id: SliderId, rect: Rect, numeric: &NumericControl, value: f32, enabled: bool, editing: bool) {
        let node = self.scoped_node(slider_input_node_id(self.panel, &id));
        let Some((world, _)) = self.paint.resolve_hit_rect(rect) else { return };
        let world = world.intersect(self.visible_clip());
        if world.is_empty() { return; }
        if enabled {
            self.bind_numeric_readout(node, PanelPart::NumericReadout { id: id.clone(), numeric: numeric.clone(), value }, rect, editing);
            self.bind_a11y(node, A11yBinding::SliderInput { id: id.clone(), numeric: numeric.clone(), value });
        }
        if self.declares_a11y() {
            let (_, aid) = slider_author_ids(&id);
            let label = slider_label(&id, self.snapshot);
            let formatted = resolve_slider_fill_and_text(numeric, value).1;
            self.declare(None, node, || {
                let mut n = ctk::a11y::labeled_node(accesskit::Role::TextInput, aid.unwrap_or_default(), &label, Some(world));
                n.set_value(formatted);
                if enabled { n.add_action(accesskit::Action::SetValue); n.add_action(accesskit::Action::Focus); } else { n.set_disabled(); }
                n
            });
        }
    }
    pub fn bind_range_handles(
        &mut self, part: &PanelPart, ids: &[SliderId; 2], numerics: &[NumericControl; 2],
        values: [f32; 2], layout: ctk::RangeSliderLayout,
    ) {
        for (i, handle) in [layout.low_handle, layout.high_handle].into_iter().enumerate() {
            let id = &ids[i];
            let node = self.scoped_node(slider_input_node_id(self.panel, id));
            self.register_focus(node, part.part_key(), MountedFocus::Numeric);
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
        let (value, fill, readout, state) = self.slider_eval(&id, numeric, base_value);
        let state = state.with(Interaction::DISABLED, !enabled);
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
        self.bind_slider(id, thumb_tx, layout.track_rect, false, enabled.then_some(rect), Some(layout.readout_rect), numeric, value);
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
        SliderId::GradientPosition { target, .. } => {
            let base = match target { layer_ui::GradientDestination::Tool { .. } => "gradient".to_owned(), layer_ui::GradientDestination::Effect { key, .. } => format!("gradient-{key}") };
            (format!("{base}-position-slider"), Some(format!("{base}-position")))
        }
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
        SliderId::GradientPosition { .. } => loc.text(MessageId::TOOL_CONTROL_GROUP_POSITION).to_string(),
        SliderId::ProofNumber(key) => (*key).to_owned(),
    }
}
