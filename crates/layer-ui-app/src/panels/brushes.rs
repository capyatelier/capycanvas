use accesskit::NodeId;
use ctk::a11y::keyed_node;
use ctk::{
    DEFAULT_DRAG_SLOP, PointerPhase, PointerSource, ScrollView, Update,
};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    BubbleAction, BubbleGrab, ContactPhase, Panel, PanelScrollMeasurement, ToolSetPresentation, UiAction,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::controls::{ToolSetChoice, ToolSetLayout, ToolSetMounted, ToolSetPart};

use crate::a11y::{BRUSH_ROW_BASE, BRUSHES_LIST_NODE_ID, TOOL_GROUP_BASE};
use crate::hit::{ComponentKey, PanelSlot};
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelMeasureContext, PanelPart, PanelPartKey,
    dispatch_standard_panel_event, handle_scroll_view_pointer,
};
use crate::targets::A11yBinding;

#[derive(Default)]
pub(crate) struct ChoiceTear { press: Option<ChoicePress> }

struct ChoicePress {
    grab: BubbleGrab,
    choice_key: u64,
    source: ComponentKey,
    contact: PointerSource,
    bounds: Rect,
    origin: [f32; 2],
    last: [f32; 2],
    viewport: [f32; 2],
    moved: bool,
    scrolling: bool,
    tearing: bool,
}

impl ChoicePress {
    fn drag(&self, phase: ContactPhase) -> AppIntent {
        AppIntent::from(UiAction::Bubble { action: BubbleAction::Drag { grab: self.grab, phase, position: self.last, viewport: self.viewport } })
    }
    fn same_choice(&self, part: &PanelPart) -> bool {
        matches!(part, PanelPart::ToolChoice { key, grab, source, .. } if *grab == self.grab && *source == self.source && *key == self.choice_key)
    }
}

impl ChoiceTear {
    pub(crate) fn is_active(&self) -> bool { self.press.is_some() }
    pub(crate) fn is_tearing(&self) -> bool { self.press.as_ref().is_some_and(|press| press.tearing) }
    pub(crate) fn event(&mut self, scroll: &mut ScrollView, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if event.phase == PointerPhase::Down {
                    if self.press.is_some() { return Update::consumed(); }
                    if let Some(part @ PanelPart::ToolChoice { key, grab, source, .. }) = part {
                        let bounds = ctx.hits.iter_entries().filter(|(r, _, owner, _)| **owner == *source && r.contains(event.pos))
                            .map(|(r, _, _, _)| *r).max_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height)));
                        if let Some(bounds) = bounds {
                            self.press = Some(ChoicePress { grab: *grab, choice_key: *key, source: *source, contact: event.source,
                                bounds, origin: event.pos, last: event.pos, viewport: event.viewport, moved: false, scrolling: false, tearing: false });
                            let update = handle_scroll_view_pointer(scroll, event, Some(part), ctx);
                            return if scroll.has_active_drag() { update } else { update.with_capture() };
                        }
                    }
                }
                let Some(mut press) = self.press.take() else {
                    return dispatch_standard_panel_event(Some(scroll), None, PanelEvent::Pointer { event, part, hit_rect, ctx });
                };
                if press.contact != event.source { self.press = Some(press); return Update::consumed(); }
                press.last = event.pos;
                press.viewport = event.viewport;
                let [dx, dy] = [event.pos[0] - press.origin[0], event.pos[1] - press.origin[1]];
                press.moved |= dx.hypot(dy) >= DEFAULT_DRAG_SLOP;
                if press.tearing {
                    let phase = match event.phase {
                        PointerPhase::Move => ContactPhase::Move,
                        PointerPhase::Up => ContactPhase::Up,
                        _ => ContactPhase::Cancel,
                    };
                    let update = Update::intent(press.drag(phase));
                    if phase == ContactPhase::Move { self.press = Some(press); return update; }
                    return update.with_release();
                }
                match event.phase {
                    PointerPhase::Move => {
                        if scroll.has_active_drag() && dy.abs() >= DEFAULT_DRAG_SLOP && dy.abs() >= dx.abs() { press.scrolling = true; }
                        if press.scrolling {
                            self.press = Some(press);
                            return handle_scroll_view_pointer(scroll, event, None, ctx);
                        }
                        let hit = ctx.parts.panel_hit(ctx.panel_mount, &PanelPartKey::Action(press.choice_key));
                        if !hit.and_then(|h| ctx.parts.with_panel(h, |_, part| press.same_choice(part))).unwrap_or(false) {
                            return scroll.cancel_drag().with_release();
                        }
                        if press.moved && !press.bounds.contains(event.pos) {
                            let mut update = scroll.cancel_drag();
                            press.tearing = true;
                            update.merge(Update::intent(press.drag(ContactPhase::Down)).with_intent(press.drag(ContactPhase::Move)).with_capture());
                            self.press = Some(press);
                            return update;
                        }
                        self.press = Some(press);
                        Update::consumed()
                    }
                    PointerPhase::Up => {
                        let release = (!press.moved).then(|| part.filter(|part| press.same_choice(part))).flatten();
                        if scroll.has_active_drag() { return handle_scroll_view_pointer(scroll, event, release, ctx); }
                        let mut update = Update::consumed().with_release();
                        if let Some(action) = release.and_then(PanelPart::button_action) { update.push_intent(AppIntent::from(action.clone())); }
                        update
                    }
                    PointerPhase::Cancel | PointerPhase::Leave => scroll.cancel_drag().with_release(),
                    PointerPhase::Down => unreachable!(),
                }
            }
            other => dispatch_standard_panel_event(Some(scroll), None, other),
        }
    }
}

pub(crate) fn paint_tool_set_presentation(ctx: &mut PanelContentContext<'_>, body: Rect, panel: Panel, pres: &ToolSetPresentation<'_>) {
    let m = ctx.theme.metrics;
    let mounted = ToolSetMounted::new(body, panel, *pres, &m, |text, style| ctx.paint.measure_text(text, style, None).width);
    let list_node = tool_node(ctx, BRUSHES_LIST_NODE_ID);
    if mounted.exposes && ctx.declares_a11y() {
        let loc = &ctx.snapshot.settings.localization;
        ctx.declare(None, list_node, || mounted.list_node(loc));
    }
    let draw = |ctx: &mut PanelContentContext<'_>, offset| {
        mounted.visit(offset, ctx.declares_a11y(), &m, |part| match part {
            ToolSetPart::Divider(rect) => ctx.separator(rect, CapySeparator::Border),
            ToolSetPart::Choice(choice) => paint_choice(ctx, choice, list_node),
        });
    };
    if let Some(viewport) = mounted.viewport {
        ctx.with_scroll(viewport, mounted.content_height(), |ctx, scope| draw(ctx, scope.offset_y));
    } else { draw(ctx, 0.); }
}

fn tool_node(ctx: &PanelContentContext<'_>, base: NodeId) -> NodeId {
    if ctx.panel == Panel::Brushes { ctx.scoped_node(base) }
    else { keyed_node(base.0, (ctx.panel, ctx.panel_mount)) }
}

fn paint_choice(ctx: &mut PanelContentContext<'_>, choice: ToolSetChoice<'_>, list_node: NodeId) {
    let item = choice.item;
    let key = choice.key();
    let node = choice.has_node.then(|| tool_node(ctx, NodeId((if choice.group() { TOOL_GROUP_BASE } else { BRUSH_ROW_BASE }) + choice.index as u64)));
    let grab = BubbleGrab::for_choice(&item.action);
    let mut mounted = false;
    if choice.visible && let Some(rect) = choice.rect {
        let state = ctx.interaction_for_action(key, node);
        let swatch = choice.preview().and_then(|id| {
            if ctx.shared.brush_swatch_needs_request(id, ctx.snapshot.brush.toolbar_context_generation)
                && !ctx.output.requested_brush_swatches.contains(&id) { ctx.output.requested_brush_swatches.push(id); }
            ctx.shared.brush_swatch(id)
        });
        let (sy, clip) = (ctx.paint.scroll_y(), ctx.visible_clip());
        let record = crate::inventory::PanelInventory::recorder(ctx.output.inventory.as_mut(), sy, clip);
        choice.paint(&mut ctx.paint, ctx.theme, state, swatch, record);
        if item.enabled {
            let source = match ctx.slot { PanelSlot::Group(id) => Some(ComponentKey::Group(id)), PanelSlot::Drawer(id) => Some(ComponentKey::Drawer(id)), _ => None };
            let action = item.tap_action().clone();
            if let (Some(grab), Some(source)) = (grab, source) {
                let part = PanelPart::ToolChoice { key, action, grab, source };
                if let Some(node) = node {
                    if let Some((hit, _)) = ctx.mount_control(rect, part, crate::panel_ctx::MountedFocus::Button.control(node, CursorIcon::Pointer), None) {
                        ctx.bind_a11y(node, A11yBinding::PanelButton(hit)); mounted = true;
                    }
                } else { ctx.push_part_cursor(rect, CursorIcon::Pointer, part); }
            } else { ctx.push_action_hit(rect, key, action); }
        }
    }
    if choice.declares {
        let id = node.unwrap();
        if item.enabled && !mounted { ctx.bind_a11y(id, A11yBinding::Action(item.tap_action().clone())); }
        let parent = (!choice.group()).then_some(list_node);
        let loc = &ctx.snapshot.settings.localization;
        if let Some(rect) = choice.rect { ctx.declare_scrolled(parent, id, rect, || choice.node(loc, None)); }
        else { ctx.declare(parent, id, || choice.node(loc, None)); }
    }
}

pub(crate) fn measure_tool_set(
    ctx: &PanelMeasureContext<'_>, pres: &ToolSetPresentation<'_>,
) -> (f32, Option<PanelScrollMeasurement>) {
    let layout = ToolSetLayout::measure_shared(pres, ctx.inner_width, ctx.metrics);
    let h = ctx.metrics.spacing.panel_inset * 2.0 + layout.content_height();
    (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_ui::{CommandId, Panel, ToolSetItem, ToolSetView, UiAction};
    use layer_ui_kit::metrics::brushes::ROW_GAP;

    #[test]
    fn brushes_measure_uses_54px_row_on_56px_stride_and_shaped_tool_set_columns() {
        let make_group = |lbl: &str| ToolSetItem {
            enabled: true, disabled_reason: None, label: lbl.into(), icon: "brush",
            action: UiAction::Invoke { command: CommandId::EditBrush },
            tap_action: None, selected: false, preview: None, changed: false,
        };
        let make_brush = |id: u32| ToolSetItem {
            enabled: true, disabled_reason: None, label: format!("Brush {id}").into(), icon: "brush",
            action: UiAction::SelectBrush { id },
            tap_action: Some(UiAction::Invoke { command: CommandId::EditBrush }),
            selected: id == 1, preview: Some(id), changed: id == 1,
        };
        let view = ToolSetView {
            groups: vec![make_group("Inking"), make_group("Painting"), make_group("日本語")],
            subtools: vec![make_brush(1), make_brush(2), make_brush(3)],
            edit: None,
        };
        assert_eq!(view.subtools[0].tap_action(), &UiAction::Invoke { command: CommandId::EditBrush });
        assert_eq!(layer_ui_kit::CAPY_METRICS.brush_row_height, 54.0);
        assert_eq!(layer_ui_kit::CAPY_METRICS.brush_row_height + ROW_GAP, 56.0);
        let pres = view.presentation(Panel::Brushes, false);
        let layout = ToolSetLayout::measure_shared(&pres, 226.0, &layer_ui_kit::CAPY_METRICS);
        assert!(!layout.col_widths.is_empty());
        assert!((layout.col_widths.iter().sum::<f32>() + (layout.col_widths.len() - 1) as f32 * 2.0 - 226.0).abs() <= 1.0);
        let mut view = view;
        view.subtools = (1..=80).map(make_brush).collect();
        let mounted = ToolSetMounted::new(Rect::new(10., 20., 242., 180.), Panel::Brushes,
            view.presentation(Panel::Brushes, false), &layer_ui_kit::CAPY_METRICS, |_, _| 80.);
        let mut rows = Vec::new();
        mounted.visit(400., true, &layer_ui_kit::CAPY_METRICS, |part| {
            if let ToolSetPart::Choice(choice) = part && !choice.group() {
                assert!(choice.declares && choice.has_node);
                rows.push((choice.index, choice.rect.unwrap(), choice.visible));
            }
        });
        assert_eq!(rows.len(), 80);
        assert!(rows.windows(2).all(|r| r[1].0 == r[0].0 + 1 && (r[1].1.y - r[0].1.y - 56.).abs() < 0.01));
        assert!(!rows[0].2 && !rows[79].2);
        let visible: Vec<_> = rows.iter().filter(|r| r.2).map(|r| r.0).collect();
        assert!((1..=12).contains(&visible.len()));
        let mut paint_only = Vec::new();
        mounted.visit(400., false, &layer_ui_kit::CAPY_METRICS, |part| {
            if let ToolSetPart::Choice(choice) = part && !choice.group() { paint_only.push(choice.index); }
        });
        assert_eq!(paint_only, visible);

    }
}
