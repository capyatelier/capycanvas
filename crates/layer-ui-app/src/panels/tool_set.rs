use std::cell::RefCell;
use std::sync::Arc;

use accesskit::NodeId;
use ctk::a11y::keyed_node;
use ctk::{
    PointerPhase, ScrollAreaKey, ScrollView, Update,
};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    BubbleGrab, BrushLibraryAction, LayerDropPosition, Panel, SetKey, ToolSetView, ToolVariant,
    UiAction, UiSnapshot,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::controls::{
    ToolSetChoice, ToolSetMounted, ToolSetPart, paint_tool_set_chip_drop_hint,
    paint_tool_set_drag_ghost, paint_tool_set_plus_chip,
};
use layer_ui_kit::components::layer_row::paint_layer_drop_hint;

use crate::a11y::{BRUSH_ROW_BASE, BRUSHES_LIST_NODE_ID, TOOL_GROUP_BASE};
use crate::hit::{ComponentKey, PanelSlot};
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelEventCtx, PanelModule, PanelPart, PanelPartKey,
    bind_context_menu, dispatch_standard_panel_event,
};
use crate::popup::{AppPopupKey, MenuSource, PanelMenuKey};
use crate::targets::A11yBinding;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChoiceDragKind {
    Brush(u32),
    Set { key: SetKey, index: usize },
    Other,
}

#[derive(Clone, Copy, Debug)]
enum ToolSetDrop {
    ReorderSet { slot: ctk::DropSlot },
    MoveBrush { set: SetKey, rect: Rect },
    ShowUnder { set: SetKey, tool: layer_ui::Tool, rect: Rect },
}

pub struct ToolSetPanel {
    panel: Panel,
    pub(crate) scroll: ScrollView,
    press: Option<Box<ChoicePress>>,
    last_selected: Option<UiAction>,
    reveal: crate::drawers::ListReveal<UiAction>,
    center_reveal: bool,
    chip_rects: RefCell<Vec<(usize, SetKey, Rect)>>,
}

impl ToolSetPanel {
    pub fn new(panel: Panel, scroll_key: ScrollAreaKey, center_reveal: bool) -> Self {
        Self {
            panel,
            scroll: ScrollView::new(scroll_key),
            press: None,
            last_selected: None,
            reveal: Default::default(),
            center_reveal,
            chip_rects: RefCell::new(Vec::new()),
        }
    }
    pub(crate) fn is_tearing(&self) -> bool { self.press.as_ref().is_some_and(|press| press.pulled) }
    pub(super) fn show_under_rect(&self) -> Option<Rect> {
        match self.press.as_ref()?.drop? { ToolSetDrop::ShowUnder { rect, .. } => Some(rect), _ => None }
    }
    pub(super) fn view(panel: Panel, snapshot: &UiSnapshot) -> &ToolSetView {
        snapshot.brush.tool_panels.view(panel, &snapshot.brush.tool_set)
    }
    pub(super) fn sync_pending_reveal(&mut self, motion: crate::drawers::SheetMotion) {
        self.reveal.commit(&mut self.scroll, motion);
    }
}

struct ChoicePress {
    grab: BubbleGrab,
    reorder: ctk::ReorderDrag<ChoiceDragKind>,
    choice_key: u64,
    source: ComponentKey,
    label: String,
    panel_bounds: Rect,
    pulled: bool,
    internal_drag: bool,
    drop: Option<ToolSetDrop>,
}

impl ChoicePress {
    fn same_choice(&self, part: &PanelPart) -> bool {
        matches!(part, PanelPart::ToolChoice { key, grab, source, .. } if *grab == self.grab && *source == self.source && *key == self.choice_key)
    }
}

impl PanelModule for ToolSetPanel {
    fn has_extra_interaction(&self) -> bool { self.press.is_some() }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let panel = ctx.panel;
        let view = Self::view(panel, ctx.snapshot);
        let pres = view.presentation(panel, false);
        let m = ctx.theme.metrics;
        self.chip_rects.borrow_mut().clear();
        let mounted = ToolSetMounted::new(body, panel, pres, &m, |text, style| ctx.paint.measure_text(text, style, None).width);
        let list_node = tool_node(ctx, BRUSHES_LIST_NODE_ID);
        if mounted.exposes && ctx.declares_a11y() {
            let loc = &ctx.snapshot.settings.localization;
            ctx.declare(None, list_node, || mounted.list_node(loc));
        }
        let draw = |ctx: &mut PanelContentContext<'_>, offset| {
            mounted.visit(offset, ctx.declares_a11y(), &m, |part| match part {
                ToolSetPart::Divider(rect) => ctx.separator(rect, CapySeparator::Border),
                ToolSetPart::Choice(choice) => {
                    if choice.group() && choice.visible && let (Some(set_key), Some(rect)) = (choice.item.set_key(), choice.rect)
                        && let Some((world, _)) = ctx.paint.resolve_hit_rect(rect)
                    {
                        self.chip_rects.borrow_mut().push((choice.index, set_key, world));
                    }
                    paint_choice(ctx, choice, list_node);
                }
                ToolSetPart::Plus(rect) => paint_plus_chip(ctx, rect),
            });
            if let Some(press) = self.press.as_ref().filter(|p| p.internal_drag) {
                match press.drop {
                    Some(ToolSetDrop::MoveBrush { rect, .. }) => {
                        let local = rect.translate(0.0, offset);
                        paint_layer_drop_hint(&mut ctx.paint, ctx.theme, local, local, LayerDropPosition::Into);
                    }
                    Some(ToolSetDrop::ReorderSet { slot }) => {
                        let local = slot.rect.translate(0.0, offset);
                        paint_tool_set_chip_drop_hint(&mut ctx.paint, ctx.theme, local, slot.after);
                    }
                    Some(ToolSetDrop::ShowUnder { .. }) | None => {}
                }
            }
        };
        if let Some(viewport) = mounted.viewport {
            let content_height = mounted.content_height();
            let offset_override = self.reveal.place(self.scroll.offset_y(), viewport.height, content_height, |target| {
                let index = view.subtools.iter().position(|item| item.action == *target)?;
                mounted.subtool_rect(index).map(|rect| (rect.y - viewport.y, rect.height))
            });
            ctx.with_scroll_at(viewport, content_height, offset_override, |ctx, scope| draw(ctx, scope.offset_y));
        } else { draw(ctx, 0.); }
        if let Some(press) = self.press.as_ref().filter(|p| p.internal_drag) {
            paint_tool_set_drag_ghost(&mut ctx.paint, ctx.theme, press.reorder.point(), &press.label);
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        let scroll = &mut self.scroll;
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if event.phase == PointerPhase::Down {
                    if self.press.is_some() { return Update::consumed(); }
                    if let Some(PanelPart::ToolChoice { key, grab, source, .. }) = part &&
                        let Some((_, bounds)) = ctx.hits.hit_path(event.pos, ctx.scroll_offsets).find(|(r, _)| r.owner == *source) {
                        let (kind, label) = choice_drag_info(self.panel, ctx.snapshot, *grab);
                        ctx.bubbles.press_pull(*grab, event, bounds);
                        self.press = Some(Box::new(ChoicePress {
                            grab: *grab, reorder: ctk::ReorderDrag::pickup(kind, event, hit_rect), choice_key: *key,
                            source: *source, label, panel_bounds: bounds, pulled: false, internal_drag: false, drop: None,
                        }));
                        return Update::consumed().with_capture();
                    }
                }
                let Some(press) = self.press.as_mut() else {
                    return dispatch_standard_panel_event(Some(scroll), None, PanelEvent::Pointer { event, part, hit_rect, ctx });
                };
                if !press.reorder.drag.accepts(event.source) { return Update::consumed(); }
                let pulling = ctx.bubbles.is_pulling();
                if event.phase == PointerPhase::Move && !pulling {
                    let hit = ctx.parts.panel_hit(ctx.panel_mount, &PanelPartKey::Action(press.choice_key));
                    if !hit.and_then(|h| ctx.parts.with_panel(h, |_, part| press.same_choice(part))).unwrap_or(false) {
                        self.press = None;
                        ctx.bubbles.cancel_pull();
                        return scroll.cancel_drag().with_release();
                    }
                }
                let inside = press.panel_bounds.contains(event.pos);
                let kind = *press.reorder.source();
                if inside && !pulling && !matches!(kind, ChoiceDragKind::Other)
                    && (press.internal_drag
                        || matches!(event.gesture, Some(ctk::GestureIntent::Drag(_) | ctk::GestureIntent::Hold))
                        || event.moved_past(press.reorder.press()))
                {
                    let chips = self.chip_rects.borrow();
                    let next_drop = match kind {
                        ChoiceDragKind::Brush(_) => chips.iter().find(|(_, _, r)| r.contains(event.pos))
                            .map(|(_, set, r)| ToolSetDrop::MoveBrush { set: *set, rect: *r }),
                        ChoiceDragKind::Set { .. } => ctk::drop_slot(chips.iter().map(|&(idx, _, r)| (idx, r)), event.pos, true)
                            .map(|slot| ToolSetDrop::ReorderSet { slot }),
                        ChoiceDragKind::Other => None,
                    };
                    if next_drop.is_some() || press.internal_drag {
                        let chip_count = chips.len();
                        drop(chips);
                        press.internal_drag = true;
                        press.drop = next_drop;
                        let step = press.reorder.track(event, || 0).intents_iter().next().copied();
                        return match step {
                            Some(ctk::ReorderStep::Moved(_)) => Update::consumed().with_rebuild(),
                            Some(ctk::ReorderStep::Dropped(_)) => {
                                let finished = self.press.take().unwrap();
                                ctx.bubbles.cancel_pull();
                                let mut upd = Update::consumed().with_release().with_rebuild();
                                match (*finished.reorder.source(), finished.drop) {
                                    (ChoiceDragKind::Brush(id), Some(ToolSetDrop::MoveBrush { set, .. })) => {
                                        let act = if event.modifiers.alt {
                                            BrushLibraryAction::CopyBrushes { ids: [id].into(), destination: set, index: None }
                                        } else {
                                            BrushLibraryAction::MoveBrushes { ids: [id].into(), destination: set, index: None }
                                        };
                                        upd.push_intent(AppIntent::from(UiAction::BrushLibrary { action: act }));
                                    }
                                    (ChoiceDragKind::Set { key, index: from }, Some(ToolSetDrop::ReorderSet { slot })) => {
                                        let to_index = slot.reorder_index(from, chip_count);
                                        if to_index != from {
                                            upd.push_intent(AppIntent::from(UiAction::BrushLibrary {
                                                action: BrushLibraryAction::ReorderSet { set: key, to_index },
                                            }));
                                        }
                                    }
                                    _ => {}
                                }
                                upd
                            }
                            Some(ctk::ReorderStep::Cancelled) => {
                                self.press = None;
                                ctx.bubbles.cancel_pull();
                                Update::consumed().with_release().with_rebuild()
                            }
                            None => Update::consumed(),
                        };
                    }
                }
                press.internal_drag = false;
                press.drop = match (kind, ctx.snapshot) {
                    (ChoiceDragKind::Set { key: set, .. }, Some(snap)) if !inside => ctx.parts
                        .show_under_target(ctx.hits, |hit| ctx.hits.rect_of(ctx.scroll_offsets, &hit), snap, set, event.pos)
                        .map(|(tool, rect)| ToolSetDrop::ShowUnder { set, tool, rect }),
                    _ => None,
                };
                if let Some(ToolSetDrop::ShowUnder { set, tool, .. }) = press.drop
                    && let Some(ctk::ReorderStep::Dropped(_)) = press.reorder.track(event, || 0).intents_iter().next()
                {
                    self.press = None;
                    let mut update = Update::consumed().with_release().with_rebuild();
                    if let Some(cancel) = ctx.bubbles.cancel_pull_intent(event.pos, event.viewport) { update.push_intent(cancel); }
                    update.push_intent(AppIntent::from(UiAction::BrushLibrary { action: BrushLibraryAction::ShowSetUnder { set, tool: Some(tool) } }));
                    return update;
                }
                let (live, placements) = ctx.snapshot.map_or((&[][..], &[][..]), |s| (&s.bubbles[..], &s.bubble_placements[..]));
                let (step, mut update) = ctx.bubbles.track_pull(event, live, placements, || { *ctx.next_action_seq += 1; *ctx.next_action_seq - 1 });
                let click = (step == ctk::PullStep::Clicked).then(|| part.filter(|part| press.same_choice(part))).flatten();
                match step {
                    ctk::PullStep::Pulled => { press.pulled = true; let mut pulled = scroll.cancel_drag(); pulled.merge(update); return pulled; }
                    ctk::PullStep::Pending | ctk::PullStep::Following => return update,
                    ctk::PullStep::Cancelled => update.merge(scroll.cancel_drag()),
                    ctk::PullStep::Clicked | ctk::PullStep::Released => {}
                }
                self.press = None;
                if let Some(action) = click.and_then(PanelPart::button_action) { update.push_intent(AppIntent::from(action.clone())); }
                update
            }
            PanelEvent::SecondaryClick { event, part, hit_rect, ctx } => match choice_menu(choice_at(ctx, event.pos), ctx, Some(event.pos)) {
                Some(update) => update,
                None => dispatch_standard_panel_event(Some(scroll), None, PanelEvent::SecondaryClick { event, part, hit_rect, ctx }),
            },
            PanelEvent::LongPress { event, part, hit_rect, ctx } => match choice_menu(part.cloned().map(|p| (p, hit_rect)), ctx, Some(event.pos)) {
                Some(update) => {
                    self.press = None;
                    ctx.bubbles.cancel_pull();
                    update.with_release()
                }
                None => dispatch_standard_panel_event(Some(scroll), None, PanelEvent::LongPress { event, part, hit_rect, ctx }),
            },
            PanelEvent::ContextMenu { part, anchor, opener, ctx } => match choice_menu(Some((part.clone(), anchor)), ctx, None) {
                Some(update) => update,
                None => dispatch_standard_panel_event(Some(scroll), None, PanelEvent::ContextMenu { part, anchor, opener, ctx }),
            },
            PanelEvent::Reconcile { snapshot, .. } => {
                let view = Self::view(self.panel, snapshot);
                let next = view.subtools.iter().find(|item| item.selected).map(|item| item.action.clone());
                let changed = next != self.last_selected;
                self.last_selected = next.clone();
                if changed && let Some(next) = next {
                    let align = if self.center_reveal {
                        ctk::widget::RevealAlign::Center
                    } else {
                        ctk::widget::RevealAlign::Nearest
                    };
                    self.reveal.request(next, align);
                    return Update::consumed().with_rebuild();
                }
                Update::ignored()
            }
            other => dispatch_standard_panel_event(Some(scroll), None, other),
        }
    }
}

fn set_choice(view: &layer_ui::ToolSetView, grab: BubbleGrab) -> Option<(usize, &layer_ui::ToolSetItem)> {
    view.groups.iter().enumerate().find(|(_, group)| BubbleGrab::for_choice(&group.action) == Some(grab))
}

fn choice_drag_info(panel: Panel, snapshot: Option<&UiSnapshot>, grab: BubbleGrab) -> (ChoiceDragKind, String) {
    let Some(snap) = snapshot else { return (ChoiceDragKind::Other, String::new()) };
    let view = ToolSetPanel::view(panel, snap);
    if let BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id } } = grab {
        let label = view.subtools.iter().find(|i| i.preview == Some(id)).map_or_else(String::new, |i| i.label.to_string());
        return (ChoiceDragKind::Brush(id), label);
    }
    if let Some((index, group)) = set_choice(view, grab)
        && let Some(key) = group.set_key()
    {
        return (ChoiceDragKind::Set { key, index }, group.label.to_string());
    }
    (ChoiceDragKind::Other, String::new())
}

fn choice_at(ctx: &PanelEventCtx<'_>, pos: [f32; 2]) -> Option<(PanelPart, Rect)> {
    ctx.hits.hit_path(pos, ctx.scroll_offsets).find_map(|(routed, bounds)| {
        ctx.parts.panel_for_mount(ctx.panel_mount, routed.target).filter(|part| matches!(part, PanelPart::ToolChoice { .. })).map(|part| (part, bounds))
    })
}

fn choice_menu_spec(panel: Panel, snapshot: &UiSnapshot, part: &PanelPart) -> Option<(u64, layer_ui::ContextMenu)> {
    let PanelPart::ToolChoice { grab, .. } = part else { return None };
    let view = ToolSetPanel::view(panel, snapshot);
    if let BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id } } = *grab {
        view.edit.as_ref()?;
        let menu = view.subtools.iter().find(|item| item.preview == Some(id))?.brush_menu(&snapshot.settings.localization)?;
        return Some((ctk::hash_key(("brush-row", id)), menu));
    }
    let set = set_choice(view, *grab)?.1.set_key()?;
    let menu = snapshot.brush_set_menu(set)?;
    Some((ctk::hash_key(("brush-set", set)), menu))
}

pub(crate) fn holds_choice_menu(panel: Panel, snapshot: &UiSnapshot, part: &PanelPart) -> bool {
    choice_menu_spec(panel, snapshot, part).is_some()
}

fn choice_menu(row: Option<(PanelPart, Rect)>, ctx: &PanelEventCtx<'_>, point: Option<[f32; 2]>) -> Option<Update<AppIntent>> {
    let (part, bounds) = row?;
    let snapshot = ctx.snapshot?;
    let panel = ctx.parts.mounted_panel(ctx.panel_mount)?;
    let (id, menu) = choice_menu_spec(panel, snapshot, &part)?;
    let anchor = point.map_or(bounds, ctk::overlay::pointer_anchor);
    let key = PanelMenuKey::new(id, panel, snapshot);
    let source = MenuSource::Frozen(AppPopupKey::PanelContext(key), Arc::new(menu));
    Some(Update::intent(source.open(anchor, Some((ctx.panel_mount, None)))))
}

fn paint_plus_chip(ctx: &mut PanelContentContext<'_>, rect: Rect) {
    let key = ctk::hash_key(("tool-set-plus", ctx.panel));
    let loc = &ctx.snapshot.settings.localization;
    let label = loc.text(layer_ui::MessageId::BRUSH_LIBRARY_NEW_OR_MANAGE);
    let state = ctx.interaction_for_part(&PanelPartKey::Menu(key), None);
    paint_tool_set_plus_chip(&mut ctx.paint, ctx.theme, rect, state);
    let model = layer_ui::tool_set_plus_menu(ctx.snapshot.brush.shown_tool, loc);
    bind_context_menu(ctx, rect, key, &label, Default::default(), model);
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
    let resolved_action = item.enabled.then(|| ctx.snapshot.controls.wrap_tool_choice(item.tap_action().clone())).flatten();
    if choice.visible && let Some(rect) = choice.rect {
        let state = ctx.interaction_for_action(key, node);
        let swatch = choice.preview().and_then(|id| {
            if ctx.shared.brush_swatch_needs_request(id, |untinted| ctx.snapshot.brush_swatch_generation(untinted))
                && !ctx.output.requested_brush_swatches.contains(&id) { ctx.output.requested_brush_swatches.push(id); }
            ctx.shared.brush_swatch(id)
        });
        ctx.with_inventory(|paint, theme, record| choice.paint(paint, theme, state, swatch, record));
        if let Some(action) = resolved_action.clone() {
            let source = match ctx.slot { PanelSlot::Group(id) => Some(ComponentKey::Group(id)), PanelSlot::Drawer(id) => Some(ComponentKey::Drawer(id)), _ => None };
            if let (Some(grab), Some(source)) = (grab, source) {
                let part = PanelPart::ToolChoice { key, action, grab, source };
                if let Some(node) = node {
                    if let Some((hit, _)) = ctx.mount_control(rect, part, crate::panel_ctx::MountedFocus::Button.control(node, CursorIcon::Default), None) {
                        ctx.bind_a11y(node, A11yBinding::PanelButton(hit)); mounted = true;
                    }
                } else { ctx.push_part_cursor(rect, CursorIcon::Default, part); }
            } else { ctx.push_action_hit(rect, key, action); }
        }
        if let Some(tip) = item.disabled_reason.as_deref().or(item.tooltip.as_deref()) {
            let tip_key = if resolved_action.is_some() {
                PanelPartKey::Action(key)
            } else {
                ctx.push_part_cursor(rect, CursorIcon::Default, PanelPart::Local { key });
                PanelPartKey::Local(key)
            };
            ctx.parts.declare_tip(&tip_key, tip);
        }
    }
    if choice.declares {
        let id = node.unwrap();
        if let Some(action) = resolved_action && !mounted { ctx.bind_a11y(id, A11yBinding::Action(action)); }
        let parent = (!choice.group()).then_some(list_node);
        let loc = &ctx.snapshot.settings.localization;
        if let Some(rect) = choice.rect { ctx.declare_scrolled(parent, id, rect, || choice.node(loc, None)); }
        else { ctx.declare(parent, id, || choice.node(loc, None)); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_ui::{CommandId, Panel, ToolSetItem, ToolSetView, UiAction};

    #[test]
    fn brushes_measure_uses_54px_row_on_56px_stride_and_shaped_tool_set_columns() {
        let make_group = |lbl: &str| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: lbl.into(), icon: "brush",
            action: UiAction::Invoke { command: CommandId::EditBrush },
            tap_action: None, selected: false, preview: None, changed: false,
        };
        let make_brush = |id: u32| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: format!("Brush {id}").into(), icon: "brush",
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
        let pres = view.presentation(Panel::Brushes, false);
        let layout = layer_ui_kit::components::controls::ToolSetLayout::measure_shared(&pres, 226.0, &layer_ui_kit::CAPY_METRICS);
        assert!(!layout.col_widths.is_empty());
        assert!((layout.col_widths.iter().sum::<f32>() + (layout.col_widths.len() - 1) as f32 * 2.0 - 226.0).abs() <= 1.0);
        let mut view = view;
        view.subtools = (1..=80).map(make_brush).collect();
        let mounted = ToolSetMounted::new(Rect::new(10., 20., 242., 180.), Panel::Brushes,
            view.presentation(Panel::Brushes, false), &layer_ui_kit::CAPY_METRICS, |_, _| 80.);
        assert_eq!(mounted.viewport, Some(Rect::new(10., 20., 242., 180.)), "the list scrolls under the whole body like GTK's scrolled window");
        let mut top = Vec::new();
        mounted.visit(0., false, &layer_ui_kit::CAPY_METRICS, |part| {
            if let ToolSetPart::Choice(choice) = part && !choice.group() && choice.visible { top.push(choice.rect.unwrap()); }
        });
        assert_eq!([top[0].x, top[0].width], [18., 226.]);
        assert!(top.iter().any(|r| r.max_y() > 192. && r.y < 200.), "a row peeks into the bottom padding");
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

    #[test]
    fn tools_panel_presentation_retains_both_groups_and_subtools() {
        let group = ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: "Inking".into(), icon: "brush",
            action: UiAction::Invoke { command: CommandId::EditBrush },
            tap_action: None, selected: true, preview: None, changed: false,
        };
        let subtool = ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: "Pen".into(), icon: "brush",
            action: UiAction::SelectBrush { id: 1 },
            tap_action: None, selected: true, preview: Some(1), changed: false,
        };
        let view = ToolSetView { groups: vec![group], subtools: vec![subtool], edit: None };
        let pres = view.presentation(Panel::Tools, false);
        assert_eq!(pres.groups.len(), 1);
        assert_eq!(pres.subtools.len(), 1);
        assert!(!pres.groups_are_rows);
    }
}
