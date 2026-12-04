use accesskit::{Node, NodeId, Role};
use ctk::a11y::{labeled_node, set_click_enabled};
use ctk::{
    Grid, Interaction, ScrollAreaKey, ScrollView, Span, Update, VirtualList, hash_key,
    in_scroll_hit_range, place,
};
use ctk_scene::Rect;
use layer_ui::{
    Localizer, MessageId, Panel, PanelScrollMeasurement, ToolSetItem, ToolSetPresentation, UiAction,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::controls::{paint_brush_group_chip, paint_brush_subtool_row};
use layer_ui_kit::metrics::brushes::*;

use crate::a11y::{BRUSH_ROW_BASE, BRUSHES_LIST_NODE_ID, TOOL_GROUP_BASE};
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};
use crate::targets::A11yBinding;

pub struct BrushesPanel { pub(crate) scroll: ScrollView<AppIntent> }

impl BrushesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self { Self { scroll: ScrollView::new(scroll_key) } }
}

fn group_cols(width: f32, count: usize) -> usize {
    ((width / GROUP_CHIP_TARGET_WIDTH).floor() as usize).clamp(1, count.clamp(1, 3))
}

impl PanelModule for BrushesPanel {
    fn panel(&self) -> Panel { Panel::Brushes }
    fn deps(&self) -> PanelDeps { PanelDeps::BRUSH_TOOL_SET }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        measure_tool_set(ctx, &ctx.snapshot.brush.tool_set.presentation(Panel::Brushes, false))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let (groups, subtools) =
            (&ctx.snapshot.brush.tool_set.groups, &ctx.snapshot.brush.tool_set.subtools);
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE {
            declare_tool_set(ctx, groups, subtools, &[], None);
            return;
        }
        let m = ctx.theme.metrics;
        let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
        let list_vp = place(body, inset, inset);
        let grid = Grid::new(group_cols(list_vp.width, groups.len()), m.control_height)
            .gap(m.tile_gap, m.tile_gap);
        let groups_h = if groups.is_empty() { 0.0 } else { grid.height(groups.len()) + m.spacing.xl };
        let list = VirtualList::new(subtools.len(), m.brush_row_height + ROW_GAP, m.brush_row_height);
        let mut hits = Vec::new();
        ctx.with_scroll(list_vp, groups_h + list.height(), |ctx, scope| {
            let scroll_y = scope.offset_y;
            for (idx, group) in groups.iter().enumerate() {
                let r = grid.cell(list_vp.width, idx).translate(list_vp.x, list_vp.y);
                if !in_scroll_hit_range(r.y - scroll_y, r.height, list_vp) { continue; }
                let node = (idx < 128).then(|| ctx.scoped_node(NodeId(TOOL_GROUP_BASE + idx as u64)));
                paint_brush_item(ctx, r, group, hash_key((1u8, idx)), node, true, &mut hits);
            }
            if !groups.is_empty() && !subtools.is_empty() {
                let sep = place(
                    list_vp,
                    Span::Fill {
                        before: m.spacing.sm, after: m.spacing.lg - m.spacing.sm,
                        min: SEPARATOR_MIN_WIDTH,
                    },
                    Span::start(groups_h - m.spacing.pad_compact, m.spacing.separator),
                );
                ctx.separator(sep, CapySeparator::Border);
            }
            for idx in list.rows(groups_h - scroll_y, list_vp.height) {
                let row_r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y + groups_h);
                let node = (idx < 512).then(|| ctx.scoped_node(NodeId(BRUSH_ROW_BASE + idx as u64)));
                paint_brush_item(ctx, row_r, &subtools[idx], hash_key((2u8, idx)), node, false, &mut hits);
            }
        });
        declare_tool_set(ctx, groups, subtools, &hits, Some(list_vp));
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}

fn paint_brush_item<'a>(
    ctx: &mut PanelContentContext<'_>, r: Rect, item: &'a ToolSetItem, key: u64,
    node: Option<NodeId>, is_group: bool, hits: &mut Vec<(&'a UiAction, Rect)>,
) {
    let label = item.label.as_ref();
    let state = ctx.interaction_for_action(key, node)
        .with(Interaction::SELECTED, item.selected)
        .with(Interaction::DISABLED, !item.enabled);
    let (kind, (ir, tr)) = if is_group {
        let rects = paint_brush_group_chip(&mut ctx.paint, ctx.theme, r, item.icon, label, state);
        (ElementKind::Button, rects)
    } else {
        let rects = paint_brush_subtool_row(&mut ctx.paint, ctx.theme, r, item.icon, label, state);
        (ElementKind::ListRow, rects)
    };
    ctx.record(kind, r, Some(label));
    ctx.record(ElementKind::Icon, ir, Some(item.icon));
    ctx.record(ElementKind::TextRun, tr, Some(label));
    if item.enabled && let Some(b) = ctx.push_action_hit(r, key, item.action.clone()) {
        hits.push((&item.action, b));
    }
}

pub(crate) fn measure_tool_set(
    ctx: &PanelMeasureContext<'_>, pres: &ToolSetPresentation<'_>,
) -> (f32, Option<PanelScrollMeasurement>) {
    let m = ctx.metrics;
    let cols = group_cols(ctx.inner_width, pres.groups.len());
    let groups_h = if pres.groups.is_empty() { 0.0 } else {
        pres.groups.len().div_ceil(cols) as f32 * (m.control_height + m.tile_gap) + m.spacing.xl
    };
    let sub_h = pres.subtools.len() as f32 * (m.brush_row_height + ROW_GAP);
    let h = m.spacing.panel_inset * 2.0 + groups_h + sub_h;
    (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
}

pub(crate) fn tool_set_list(loc: &Localizer, bounds: Option<Rect>) -> Node {
    labeled_node(Role::List, "", loc.text(MessageId::WORKSPACE_PANEL_BRUSHES).as_ref(), bounds)
}

pub(crate) fn declare_tool_set(
    ctx: &mut PanelContentContext<'_>, groups: &[ToolSetItem],
    subtools: &[ToolSetItem], hits: &[(&UiAction, Rect)], list_bounds: Option<Rect>,
) {
    let scoped = |ctx: &PanelContentContext<'_>, base: NodeId| {
        if ctx.panel == Panel::Brushes {
            ctx.scoped_node(base)
        } else {
            ctk::a11y::keyed_node(base.0, (ctx.panel, ctx.panel_mount))
        }
    };
    let list_node = scoped(ctx, BRUSHES_LIST_NODE_ID);
    for (idx, group) in groups.iter().take(128).enumerate() {
        if group.enabled {
            let id = scoped(ctx, NodeId(TOOL_GROUP_BASE + idx as u64));
            ctx.bind_a11y(id, A11yBinding::Action(group.action.clone()));
        }
    }
    for (idx, item) in subtools.iter().take(512).enumerate() {
        if item.enabled {
            let id = scoped(ctx, NodeId(BRUSH_ROW_BASE + idx as u64));
            ctx.bind_a11y(id, A11yBinding::Action(item.action.clone()));
        }
    }
    if !ctx.declares_a11y() { return; }
    let loc = &*ctx.snapshot.settings.localization;
    ctx.declare(None, list_node, || tool_set_list(loc, list_bounds));
    let selected = loc.text(MessageId::NATIVE_SEARCH_SELECTED);
    let bounds_of = |item: &ToolSetItem| hits.iter().find(|(a, _)| **a == item.action).map(|&(_, r)| r);
    let button = |item: &ToolSetItem, author_id: String, bounds: Option<Rect>| {
        let mut btn = labeled_node(Role::Button, author_id, item.label.as_ref(), bounds);
        if item.selected { btn.set_state_description(selected.as_ref()); }
        set_click_enabled(&mut btn, item.enabled);
        btn
    };
    let fallback = (!ctx.a11y.bounds.is_empty()).then_some(ctx.a11y.bounds);
    for (idx, group) in groups.iter().take(128).enumerate() {
        let btn = button(group, format!("tool-group-{idx}"), bounds_of(group).or(fallback));
        let id = scoped(ctx, NodeId(TOOL_GROUP_BASE + idx as u64));
        ctx.declare(None, id, || btn);
    }
    for (idx, item) in subtools.iter().take(512).enumerate() {
        let btn = button(item, format!("tool-subtool-{idx}"), bounds_of(item));
        let id = scoped(ctx, NodeId(BRUSH_ROW_BASE + idx as u64));
        ctx.declare(Some(list_node), id, || btn);
    }
}
