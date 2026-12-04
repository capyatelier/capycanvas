use accesskit::{Node, NodeId, Role};
use ctk::a11y::{labeled_node, set_click_enabled};
use ctk::{
    Grid, Interaction, ScrollView, Span, Update, VirtualList, in_scroll_hit_range, place,
};
use ctk_scene::Rect;
use layer_ui::{
    Localizer, MessageId, Panel, PanelScrollMeasurement, ToolSetItem, ToolSetPresentation, UiAction,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::controls::{paint_brush_group_chip, paint_brush_subtool_row};

use crate::a11y::{BRUSH_ROW_BASE, BRUSHES_LIST_NODE_ID, TOOL_GROUP_BASE};
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

use layer_ui_kit::metrics::brushes::*;

pub struct BrushesPanel {
    pub(crate) scroll: ScrollView<AppIntent>,
}

impl BrushesPanel {
    pub fn new() -> Self { Self { scroll: ScrollView::new(scroll_keys::BRUSHES) } }
}

impl PanelModule for BrushesPanel {
    fn panel(&self) -> Panel { Panel::Brushes }
    fn deps(&self) -> PanelDeps { PanelDeps::BRUSH_TOOL_SET }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        measure_tool_set(ctx, &ctx.snapshot.brush.tool_set.presentation(Panel::Brushes, false))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let snapshot = ctx.snapshot;
        let (groups, subtools) =
            (&snapshot.brush.tool_set.groups, &snapshot.brush.tool_set.subtools);
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE {
            declare_tool_set(ctx, groups, subtools, &[]);
            return;
        }
        let m = ctx.theme.metrics;
        let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
        let list_vp = place(body, inset, inset);
        let cols = if groups.is_empty() {
            1
        } else {
            ((list_vp.width / GROUP_CHIP_TARGET_WIDTH).floor() as usize)
                .clamp(1, groups.len().min(3))
        };
        let grid = Grid::new(cols, m.control_height).gap(m.tile_gap, m.tile_gap);
        let groups_h = if groups.is_empty() { 0.0 } else { grid.height(groups.len()) + m.spacing.xl };
        let list = VirtualList::new(subtools.len(), m.brush_row_height + ROW_GAP, m.brush_row_height);
        let mut hits = Vec::new();
        ctx.with_scroll(scroll_keys::BRUSHES, list_vp, groups_h + list.height(), |ctx, scope| {
            let scroll_y = scope.offset_y;
            for (idx, group) in groups.iter().enumerate() {
                let r = grid.cell(list_vp.width, idx).translate(list_vp.x, list_vp.y);
                if !in_scroll_hit_range(r.y - scroll_y, r.height, list_vp) {
                    continue;
                }
                let label = group.label.as_ref();
                let a11y_node = (idx < 128).then_some(NodeId(TOOL_GROUP_BASE + idx as u64));
                let state = ctx
                    .interaction_for_action(&group.action, a11y_node)
                    .with(Interaction::SELECTED, group.selected)
                    .with(Interaction::DISABLED, !group.enabled);
                let (icon_r, label_r) =
                    paint_brush_group_chip(&mut ctx.paint, ctx.theme, r, group.icon, label, state);
                ctx.record(ElementKind::Button, r, Some(label));
                ctx.record(ElementKind::Icon, icon_r, Some(group.icon));
                ctx.record(ElementKind::TextRun, label_r, Some(label));
                if group.enabled && let Some(b) = ctx.push_action_hit(r, group.action.clone()) {
                    hits.push((&group.action, b));
                }
            }
            if !groups.is_empty() && !subtools.is_empty() {
                let sep = place(
                    list_vp,
                    Span::Fill {
                        before: m.spacing.sm,
                        after: m.spacing.lg - m.spacing.sm,
                        min: SEPARATOR_MIN_WIDTH,
                    },
                    Span::start(groups_h - m.spacing.pad_compact, m.spacing.separator),
                );
                ctx.separator(sep, CapySeparator::Border);
            }

            for idx in list.rows(groups_h - scroll_y, list_vp.height) {
                let item = &subtools[idx];
                let row_r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y + groups_h);
                let label = item.label.as_ref();
                let a11y_node = (idx < 512).then_some(NodeId(BRUSH_ROW_BASE + idx as u64));
                let state = ctx
                    .interaction_for_action(&item.action, a11y_node)
                    .with(Interaction::SELECTED, item.selected)
                    .with(Interaction::DISABLED, !item.enabled);
                let (icon_r, name_r) =
                    paint_brush_subtool_row(&mut ctx.paint, ctx.theme, row_r, item.icon, label, state);
                ctx.record(ElementKind::ListRow, row_r, Some(label));
                ctx.record(ElementKind::Icon, icon_r, Some(item.icon));
                ctx.record(ElementKind::TextRun, name_r, Some(label));
                if item.enabled && let Some(b) = ctx.push_action_hit(row_r, item.action.clone()) {
                    hits.push((&item.action, b));
                }
            }
        });

        declare_tool_set(ctx, groups, subtools, &hits);
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}

pub(crate) fn measure_tool_set(
    ctx: &PanelMeasureContext<'_>, pres: &ToolSetPresentation<'_>,
) -> (f32, Option<PanelScrollMeasurement>) {
    let m = ctx.metrics;
    let cols = ((ctx.inner_width / GROUP_CHIP_TARGET_WIDTH).floor() as usize)
        .clamp(1, pres.groups.len().clamp(1, 3));
    let groups_h = if pres.groups.is_empty() {
        0.0
    } else {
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
    subtools: &[ToolSetItem], hits: &[(&UiAction, Rect)],
) {
    if !ctx.declares_a11y() {
        return;
    }
    let selected = ctx.snapshot.settings.localization.text(MessageId::NATIVE_SEARCH_SELECTED);
    let bounds_of = |item: &ToolSetItem| {
        hits.iter().find(|(action, _)| **action == item.action).map(|&(_, r)| r)
    };
    let button = |item: &ToolSetItem, author_id: String, bounds: Option<Rect>| {
        let mut btn = labeled_node(Role::Button, author_id, item.label.as_ref(), bounds);
        if item.selected {
            btn.set_state_description(selected.as_ref());
        }
        set_click_enabled(&mut btn, item.enabled);
        btn
    };
    let fallback = (!ctx.a11y.bounds.is_empty()).then_some(ctx.a11y.bounds);
    for (idx, group) in groups.iter().take(128).enumerate() {
        let btn = button(group, format!("tool-group-{idx}"), bounds_of(group).or(fallback));
        ctx.declare(None, NodeId(TOOL_GROUP_BASE + idx as u64), || btn);
    }
    for (idx, item) in subtools.iter().take(512).enumerate() {
        let btn = button(item, format!("tool-subtool-{idx}"), bounds_of(item));
        ctx.declare(Some(BRUSHES_LIST_NODE_ID), NodeId(BRUSH_ROW_BASE + idx as u64), || btn);
    }
}
