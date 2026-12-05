use accesskit::{NodeId, Role};
use ctk::a11y::{keyed_node, labeled_node, set_click_enabled};
use ctk::{
    DEFAULT_DRAG_SLOP, Interaction, LocalHit, PointerPhase, PointerSource, ScrollAreaKey, ScrollView, Span, Update, VirtualList, hash_key,
    in_scroll_hit_range, place,
};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    BubbleAction, BubbleGrab, ContactPhase, MessageId, Panel, PanelScrollMeasurement, ToolSetItem, ToolSetPresentation, ToolSetView, UiAction,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::controls::{
    BrushPreviewRowSpec, ToolSetLayout, paint_brush_group_chip, paint_brush_preview_row,
    paint_tool_set_row_styled,
};
use layer_ui_kit::metrics::brushes::{MIN_BODY_SIZE, MIN_VIEWPORT_SIZE};

use crate::a11y::{BRUSH_ROW_BASE, BRUSHES_LIST_NODE_ID, TOOL_GROUP_BASE};
use crate::inventory::ElementKind;
use crate::hit::{ComponentKey, PanelSlot};
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    dispatch_standard_panel_event, handle_scroll_view_pointer,
};
use crate::targets::A11yBinding;

pub struct BrushesPanel { pub(crate) scroll: ScrollView, tear: ChoiceTear }

impl BrushesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self { Self { scroll: ScrollView::new(scroll_key), tear: ChoiceTear::default() } }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.tear.is_active() }
    pub(crate) fn is_tearing(&self) -> bool { self.tear.is_tearing() }
}

impl PanelModule for BrushesPanel {

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        measure_tool_set(ctx, &ctx.snapshot.brush.tool_set.presentation(Panel::Brushes, false))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let view = &ctx.snapshot.brush.tool_set;
        let pres = view.presentation(Panel::Brushes, false);
        paint_tool_set_presentation(ctx, body, Panel::Brushes, &pres, view);
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        self.tear.event(&mut self.scroll, event)
    }
}

#[derive(Default)]
pub(crate) struct ChoiceTear { press: Option<ChoicePress> }

struct ChoicePress {
    grab: BubbleGrab,
    part_key: u64,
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
        matches!(part, PanelPart::ToolChoice { grab, source, .. } if *grab == self.grab && *source == self.source && part.part_key() == self.part_key)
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
                    if let Some(part @ PanelPart::ToolChoice { grab, source, .. }) = part {
                        let bounds = ctx.hits.iter_entries().filter(|(r, _, owner, _)| **owner == *source && r.contains(event.pos))
                            .map(|(r, _, _, _)| *r).max_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height)));
                        if let Some(bounds) = bounds {
                            self.press = Some(ChoicePress { grab: *grab, part_key: part.part_key(), source: *source, contact: event.source,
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
                        let probe = LocalHit::probe(ctx.panel_mount, press.part_key);
                        if !ctx.parts.panel_for_mount(ctx.panel_mount, probe).is_some_and(|part| press.same_choice(&part)) {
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
            PanelEvent::Cancel => {
                let mut update = scroll.cancel_drag();
                if let Some(press) = self.press.take() {
                    if press.tearing { update.push_intent(press.drag(ContactPhase::Cancel)); }
                    update = update.with_release();
                }
                update
            }
            other => dispatch_standard_panel_event(Some(scroll), None, other),
        }
    }
}

pub(crate) fn paint_tool_set_presentation(
    ctx: &mut PanelContentContext<'_>,
    body: Rect,
    panel: Panel,
    pres: &ToolSetPresentation<'_>,
    view: &ToolSetView,
) {
    let m = ctx.theme.metrics;
    let list_vp = (body.width >= MIN_BODY_SIZE && body.height >= MIN_BODY_SIZE).then(|| {
        let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
        place(body, inset, inset)
    });
    let list_node = tool_node(ctx, BRUSHES_LIST_NODE_ID);
    if matches!(panel, Panel::Brushes | Panel::Tools) && ctx.declares_a11y() {
        let label = ctx.snapshot.settings.localization.text(MessageId::WORKSPACE_PANEL_BRUSHES);
        ctx.declare(None, list_node, || labeled_node(Role::List, "", label.as_ref(), list_vp));
    }
    let Some(list_vp) = list_vp else {
        visit_tool_items(ctx, &view.groups, 0..0, Some(pres.groups_are_rows), list_node, |_| None);
        visit_tool_items(ctx, &view.subtools, 0..0, None, list_node, |_| None);
        return;
    };
    let layout = ToolSetLayout::compute(pres, list_vp.width, &m, |text, style| {
        ctx.paint.measure_text(text, style, None).width
    });
    let list = VirtualList::new(layout.sub_count, layout.sub_stride, layout.sub_row_h);
    ctx.with_scroll(list_vp, layout.groups_h + list.height(), |ctx, scope| {
        let scroll_y = scope.offset_y;
        let group_count = if layout.col_widths.is_empty() { 0 } else { pres.groups.len() };
        visit_tool_items(ctx, &view.groups, 0..group_count, Some(pres.groups_are_rows), list_node, |idx| {
            let r = layout.group_cell_rect(list_vp, idx);
            in_scroll_hit_range(r.y - scroll_y, r.height, list_vp).then_some(r)
        });
        if layout.has_divider {
            ctx.separator(layout.divider_rect(list_vp, &m), CapySeparator::Border);
        }
        let rows = list.rows(layout.groups_h - scroll_y, list_vp.height);
        visit_tool_items(ctx, &view.subtools, rows, None, list_node, |idx| {
            Some(list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y + layout.groups_h))
        });
    });
}

fn tool_node(ctx: &PanelContentContext<'_>, base: NodeId) -> NodeId {
    if ctx.panel == Panel::Brushes { ctx.scoped_node(base) }
    else { keyed_node(base.0, (ctx.panel, ctx.panel_mount)) }
}

fn visit_tool_items(
    ctx: &mut PanelContentContext<'_>, items: &[ToolSetItem], visible: std::ops::Range<usize>,
    group_as_row: Option<bool>, list_node: NodeId, rect_at: impl Fn(usize) -> Option<Rect>,
) {
    let (base, limit, prefix, parent, key_kind) = if group_as_row.is_some() {
        (TOOL_GROUP_BASE, 128, "tool-group", None, 1u8)
    } else { (BRUSH_ROW_BASE, 512, "tool-subtool", Some(list_node), 2u8) };
    let exposes = matches!(ctx.panel, Panel::Brushes | Panel::Tools);
    let count = if exposes && ctx.declares_a11y() { items.len().min(limit) } else { 0 };
    for idx in (0..count).chain(visible.start.max(count)..visible.end) {
        let item = &items[idx];
        let node = (exposes && idx < limit).then(|| tool_node(ctx, NodeId(base + idx as u64)));
        let bounds = visible.contains(&idx).then(|| rect_at(idx)).flatten().and_then(|r| {
            paint_item(ctx, r, item, hash_key((key_kind, idx)), node, group_as_row)
        });
        if idx < count {
            let id = node.unwrap();
            if item.enabled && (bounds.is_none() || BubbleGrab::for_choice(&item.action).is_none()) { ctx.bind_a11y(id, A11yBinding::Action(item.tap_action().clone())); }
            let loc = &*ctx.snapshot.settings.localization;
            ctx.declare(parent, id, || {
                let mut btn = labeled_node(Role::Button, format!("{prefix}-{idx}"), item.label.as_ref(), bounds);
                if item.selected { btn.set_state_description(loc.text(MessageId::NATIVE_SEARCH_SELECTED).as_ref()); }
                set_click_enabled(&mut btn, item.enabled);
                btn
            });
        }
    }
}

fn paint_item(
    ctx: &mut PanelContentContext<'_>,
    r: Rect,
    item: &ToolSetItem,
    key: u64,
    node: Option<NodeId>,
    group_as_row: Option<bool>,
) -> Option<Rect> {
    let label = item.label.as_ref();
    let state = ctx.interaction_for_action(key, node)
        .with(Interaction::SELECTED, item.selected)
        .with(Interaction::DISABLED, !item.enabled);
    let unavailable = item.enabled && item.disabled_reason.is_some();
    let (kind, (ir, tr)) = match group_as_row {
        Some(true) => (
            ElementKind::ListRow,
            paint_tool_set_row_styled(&mut ctx.paint, ctx.theme, r, item.icon, label, state, 2, unavailable, item.changed),
        ),
        Some(false) => (
            ElementKind::Button,
            paint_brush_group_chip(&mut ctx.paint, ctx.theme, r, item.icon, label, state),
        ),
        None => {
            let rects = if let Some(swatch_id) = item.preview {
                let swatch = ctx.shared.brush_swatches.get(&swatch_id).copied();
                let stale = ctx.shared.brush_swatch_gen.get(&swatch_id).copied()
                    != Some(ctx.snapshot.brush.toolbar_context_generation);
                if (swatch.is_none() || stale) && !ctx.output.requested_brush_swatches.contains(&swatch_id) {
                    ctx.output.requested_brush_swatches.push(swatch_id);
                }
                let l = paint_brush_preview_row(
                    &mut ctx.paint, ctx.theme,
                    BrushPreviewRowSpec { rect: r, icon: item.icon, label, swatch, changed: item.changed, unavailable, state },
                );
                (l.icon_rect, l.label_rect)
            } else {
                paint_tool_set_row_styled(&mut ctx.paint, ctx.theme, r, item.icon, label, state, 1, unavailable, item.changed)
            };
            (ElementKind::ListRow, rects)
        }
    };
    ctx.record(kind, r, Some(label));
    ctx.record(ElementKind::Icon, ir, Some(item.icon));
    ctx.record(ElementKind::TextRun, tr, Some(label));
    if item.enabled {
        let source = match ctx.slot { PanelSlot::Group(id) => Some(ComponentKey::Group(id)), PanelSlot::Drawer(id) => Some(ComponentKey::Drawer(id)), _ => None };
        if let (Some(grab), Some(source)) = (BubbleGrab::for_choice(&item.action), source) {
            let part = PanelPart::ToolChoice { key, action: item.tap_action().clone(), grab, source };
            if let Some(node) = node {
                let (hit, bounds) = ctx.mount_control(r, part, node, CursorIcon::Pointer, crate::panel_ctx::MountedFocus::Button, None)?;
                ctx.bind_a11y(node, A11yBinding::PanelButton(hit));
                return Some(bounds.intersect(ctx.visible_clip()));
            }
            return ctx.push_part_cursor(r, CursorIcon::Pointer, part);
        }
        ctx.push_action_hit(r, key, item.tap_action().clone())
    }
    else { ctx.paint.resolve_hit_rect(r).map(|(rect, _)| rect) }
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
    }
}
