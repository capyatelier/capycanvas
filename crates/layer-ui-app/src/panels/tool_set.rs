use std::sync::Arc;

use accesskit::NodeId;
use ctk::a11y::keyed_node;
use ctk::{GridHit, PointerEvent, ScrollAreaKey, ScrollView, Update, drop_slot};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    BubbleGrab, LayerDropPosition, Panel, SetKey, ToolSetView, ToolVariant, UiAction, UiSnapshot,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::controls::{
    ToolSetChoice, ToolSetMounted, ToolSetPart, paint_tool_set_chip_drop_hint, paint_tool_set_plus_chip,
};
use layer_ui_kit::components::layer_row::paint_layer_drop_hint;
use layer_ui_kit::components::row_drag::{RowGrab, RowPull, RowStep};
use layer_ui_kit::metrics::brush_library::CHIP_GHOST;

use crate::a11y::{BRUSH_ROW_BASE, BRUSHES_LIST_NODE_ID, TOOL_GROUP_BASE};
use crate::brush_library::LibraryItem;
use crate::hit::{ComponentKey, PanelSlot};
use crate::library_drag::{DropHint, LibraryDrop, LibraryHit, LibraryRow, LibraryRowDrag, drop_hint, drop_tool_rect, show_under_hit, step_action};
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelEventCtx, PanelModule, PanelPart, PanelPartKey,
    bind_context_menu, dispatch_standard_panel_event,
};
use crate::popup::{AppPopupKey, MenuSource, PanelMenuKey};
use crate::targets::A11yBinding;

pub struct ToolSetPanel {
    panel: Panel,
    pub(crate) scroll: ScrollView,
    press: Option<Box<ChoicePress>>,
    last_selected: Option<UiAction>,
    reveal: crate::drawers::ListReveal<UiAction>,
    center_reveal: bool,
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
        }
    }
    pub(crate) fn is_tearing(&self) -> bool { self.press.as_ref().is_some_and(|press| press.drag.is_pulled()) }
    pub(super) fn show_under_rect(&self) -> Option<Rect> {
        drop_tool_rect(self.press.as_ref().map(|press| &press.drag))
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
    choice_key: u64,
    source: ComponentKey,
    drag: LibraryRowDrag,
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
        let mounted = ToolSetMounted::new(body, panel, pres, &m, |text, style| ctx.paint.measure_text(text, style, None).width);
        let list_node = tool_node(ctx, BRUSHES_LIST_NODE_ID);
        if mounted.exposes && ctx.declares_a11y() {
            let loc = &ctx.snapshot.settings.localization;
            ctx.declare(None, list_node, || mounted.list_node(loc));
        }
        let hint = drop_hint(self.press.as_ref().map(|press| &press.drag));
        let draw = |ctx: &mut PanelContentContext<'_>, offset| {
            let mut over = None;
            mounted.visit(offset, ctx.declares_a11y(), &m, |part| match part {
                ToolSetPart::Divider(rect) => ctx.separator(rect, CapySeparator::Border),
                ToolSetPart::Choice(choice) => {
                    let set = choice.item.set_key().filter(|_| choice.group() && choice.visible);
                    if hint.is_some_and(|hint| match hint {
                        DropHint::Into(target) => set == Some(target),
                        DropHint::Beside { row, .. } => set.map(LibraryItem::Set) == Some(row),
                        DropHint::Tool(_) => false,
                    }) { over = choice.rect; }
                    paint_choice(ctx, choice, list_node);
                }
                ToolSetPart::Plus(rect) => paint_plus_chip(ctx, rect),
            });
            match (hint, over) {
                (Some(DropHint::Beside { after, .. }), Some(rect)) => paint_tool_set_chip_drop_hint(&mut ctx.paint, ctx.theme, rect, after),
                (Some(_), Some(rect)) => paint_layer_drop_hint(&mut ctx.paint, ctx.theme, rect, rect, LayerDropPosition::Into),
                _ => {}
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
        if let Some(press) = &self.press { press.drag.paint_ghost(&mut ctx.paint, ctx.theme, CHIP_GHOST); }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        let scroll = &mut self.scroll;
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                let Some(press) = self.press.as_mut().filter(|press| press.drag.holds(event)) else {
                    if !event.yields_to(self.press.as_ref().map(|press| press.drag.contact()))
                        && let Some(PanelPart::ToolChoice { key, grab, source, .. }) = part
                        && let Some((_, list)) = ctx.hits.hit_path(event.pos, ctx.scroll_offsets).find(|(r, _)| r.owner == *source)
                        && let (row, label) = choice_row(self.panel, ctx.snapshot, *grab).unzip()
                        && let Some(drag) = LibraryRowDrag::press(RowGrab { row, label: label.unwrap_or_default(), rect: hit_rect, list, bubble: Some(*grab) }, event, ctx.bubbles)
                    {
                        self.press = Some(Box::new(ChoicePress { grab: *grab, choice_key: *key, source: *source, drag }));
                        return Update::consumed().with_capture();
                    }
                    return dispatch_standard_panel_event(Some(scroll), None, PanelEvent::Pointer { event, part, hit_rect, ctx });
                };
                if !press.drag.is_pulled() {
                    let hit = ctx.parts.panel_hit(ctx.panel_mount, &PanelPartKey::Action(press.choice_key));
                    if !hit.and_then(|h| ctx.parts.with_panel(h, |_, part| press.same_choice(part))).unwrap_or(false) {
                        self.press = None;
                        ctx.bubbles.cancel_pull();
                        return scroll.cancel_drag().with_release();
                    }
                }
                let hit = drop_at(self.panel, ctx, &press.drag, event);
                let (live, placements) = ctx.snapshot.map_or((&[][..], &[][..]), |s| (&s.bubbles[..], &s.bubble_placements[..]));
                let live_layout = ctx.live_layout;
                let scroll_offsets = ctx.scroll_offsets;
                let drop_at = |pos, lifted| {
                    crate::bubbles::drop_surface_for_bubble(live_layout, scroll_offsets, Some(event.source), pos, lifted)
                };
                let next_action_seq = || { *ctx.next_action_seq += 1; *ctx.next_action_seq - 1 };
                let (step, mut update) = press.drag.step(
                    event,
                    hit,
                    false,
                    RowPull { bubbles: ctx.bubbles, live, placements, drop_at, next_action_seq },
                );
                if matches!(step, RowStep::Pulled | RowStep::Ended) { update.merge(scroll.cancel_drag()); }
                if step.is_over() {
                    let press = self.press.take().unwrap();
                    let click = matches!(step, RowStep::Clicked).then(|| part.filter(|part| press.same_choice(part))?.button_action()).flatten();
                    if let Some(action) = click.cloned().or_else(|| step_action(&press.drag, step)) { update.push_intent(AppIntent::from(action)); }
                }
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

pub(crate) fn choice_set(panel: Panel, snapshot: &UiSnapshot, part: &PanelPart) -> Option<(usize, SetKey)> {
    let PanelPart::ToolChoice { grab, .. } = part else { return None };
    let (index, group) = set_choice(ToolSetPanel::view(panel, snapshot), *grab)?;
    Some((index, group.set_key()?))
}

fn choice_row(panel: Panel, snapshot: Option<&UiSnapshot>, grab: BubbleGrab) -> Option<(LibraryRow, String)> {
    let view = ToolSetPanel::view(panel, snapshot?);
    if let BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id } } = grab {
        let label = view.subtools.iter().find(|item| item.preview == Some(id)).map_or_else(String::new, |item| item.label.to_string());
        return Some((LibraryRow::Brush { id, from: None }, label));
    }
    let (_, group) = set_choice(view, grab)?;
    Some((LibraryRow::Set(group.set_key()?), group.label.to_string()))
}

fn drop_at(panel: Panel, ctx: &PanelEventCtx<'_>, drag: &LibraryRowDrag, event: &PointerEvent) -> LibraryHit {
    let (Some(row), Some(snapshot)) = (drag.row(), ctx.snapshot) else { return GridHit::Outside };
    if !drag.is_inside(event) {
        let LibraryRow::Set(set) = row else { return GridHit::Outside };
        return show_under_hit(ctx.parts, ctx.hits, |hit| ctx.hits.rect_of(ctx.scroll_offsets, &hit), snapshot, set, event);
    }
    let Some((part, rect)) = choice_at(ctx, event.pos) else { return GridHit::Outside };
    let Some((index, over)) = choice_set(panel, snapshot, &part) else { return GridHit::Outside };
    let set = match row {
        LibraryRow::Brush { id, .. } => return GridHit::Target(LibraryDrop::brush_into(id, over, event.modifiers.alt)),
        LibraryRow::Set(set) => set,
    };
    let groups = &ToolSetPanel::view(panel, snapshot).groups;
    let Some((slot, from)) = drop_slot([(index, rect)], event.pos, true).zip(groups.iter().position(|group| group.set_key() == Some(set))) else { return GridHit::Outside };
    GridHit::Target(LibraryDrop::set_step(set, over, slot, [from, groups.len()]))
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
