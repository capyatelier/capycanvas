use accesskit::{Node, NodeId, Role};
use ctk::a11y::{labeled_node, set_click_enabled};
use ctk::{
    Interaction, ScrollAreaKey, ScrollView, Span, Update, VirtualList, hash_key,
    in_scroll_hit_range, place,
};
use ctk_scene::Rect;
use layer_ui::{
    Localizer, MessageId, Panel, PanelScrollMeasurement, ToolSetItem, ToolSetPresentation,
    ToolSetView, UiAction, tool_set_columns,
};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::controls::{
    BrushPreviewRowSpec, paint_brush_group_chip, paint_brush_preview_row, paint_tool_set_row_styled,
};
use layer_ui_kit::metrics::brushes::*;

use crate::a11y::{BRUSH_ROW_BASE, BRUSHES_LIST_NODE_ID, TOOL_GROUP_BASE};
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};
use crate::targets::A11yBinding;

const POLICY_GROUP_CHAR_WIDTH: f32 = 8.0;

pub struct BrushesPanel { pub(crate) scroll: ScrollView<AppIntent> }

impl BrushesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self { Self { scroll: ScrollView::new(scroll_key) } }
}

fn estimate_group_widths(items: &[ToolSetItem], pad: f32) -> Vec<f32> {
    items
        .iter()
        .map(|g| (g.label.len() as f32 * POLICY_GROUP_CHAR_WIDTH + pad).max(GROUP_CHIP_TARGET_WIDTH))
        .collect()
}

fn measured_group_widths(ctx: &PanelContentContext<'_>, items: &[ToolSetItem]) -> Vec<f32> {
    let m = ctx.theme.metrics;
    let extra = m.icon.md + m.spacing.md * 2.0 + m.spacing.sm * 2.0;
    items
        .iter()
        .map(|g| {
            let tw = ctx.paint.measure_text(g.label.as_ref(), m.typography.body, None).width;
            (tw + extra).max(m.control_height)
        })
        .collect()
}

fn group_cell_rect(
    origin: Rect,
    col_widths: &[f32],
    row_h: f32,
    gap: f32,
    idx: usize,
) -> Rect {
    let cols = col_widths.len().max(1);
    let col = idx % cols;
    let row = idx / cols;
    let x = origin.x + col_widths[..col].iter().sum::<f32>() + col as f32 * gap;
    let y = origin.y + row as f32 * (row_h + gap);
    Rect::new(x, y, col_widths[col], row_h)
}

impl PanelModule for BrushesPanel {
    fn panel(&self) -> Panel { Panel::Brushes }
    fn deps(&self) -> PanelDeps { PanelDeps::BRUSH_TOOL_SET }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        measure_tool_set(ctx, &ctx.snapshot.brush.tool_set.presentation(Panel::Brushes, false))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let view = &ctx.snapshot.brush.tool_set;
        let pres = view.presentation(Panel::Brushes, false);
        paint_tool_set_presentation(ctx, body, Panel::Brushes, &pres, view);
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}

pub(crate) fn paint_tool_set_presentation(
    ctx: &mut PanelContentContext<'_>,
    body: Rect,
    panel: Panel,
    pres: &ToolSetPresentation<'_>,
    view: &ToolSetView,
) {
    let declares_a11y = matches!(panel, Panel::Brushes | Panel::Tools);
    if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE {
        if declares_a11y {
            declare_tool_set(ctx, &view.groups, &view.subtools, &[], None);
        }
        return;
    }
    let m = ctx.theme.metrics;
    let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
    let list_vp = place(body, inset, inset);
    let mut hits = Vec::new();

    let natural = measured_group_widths(ctx, pres.groups);
    let col_widths = tool_set_columns(list_vp.width, &natural, pres.groups_are_rows);
    let col_count = col_widths.len().max(1);
    let group_rows = pres.groups.len().div_ceil(col_count);
    let group_row_h = pres.group_height;
    let group_gap = pres.spacing;
    let groups_block_h = if pres.groups.is_empty() {
        0.0
    } else {
        group_rows as f32 * group_row_h + group_rows.saturating_sub(1) as f32 * group_gap
    };
    let has_divider = !pres.groups.is_empty() && !pres.subtools.is_empty();
    let groups_h = if has_divider {
        groups_block_h + pres.gap * 2.0 + m.spacing.separator
    } else {
        groups_block_h
    };

    let has_previews = pres.subtools.iter().any(|i| i.preview.is_some());
    let sub_row_h = if has_previews { m.brush_row_height } else { pres.plain_height };
    let list = VirtualList::new(pres.subtools.len(), sub_row_h + ROW_GAP, sub_row_h);

    ctx.with_scroll(list_vp, groups_h + list.height(), |ctx, scope| {
        let scroll_y = scope.offset_y;
        if !col_widths.is_empty() {
            for (idx, group) in pres.groups.iter().enumerate() {
                let r = group_cell_rect(list_vp, &col_widths, group_row_h, group_gap, idx);
                if !in_scroll_hit_range(r.y - scroll_y, r.height, list_vp) { continue; }
                let node = (declares_a11y && idx < 128)
                    .then(|| ctx.scoped_node(NodeId(TOOL_GROUP_BASE + idx as u64)));
                paint_group_item(ctx, r, group, hash_key((1u8, idx)), node, pres.groups_are_rows, &mut hits);
            }
        }
        if has_divider {
            let sep = place(
                list_vp,
                Span::Fill {
                    before: m.spacing.sm,
                    after: m.spacing.lg - m.spacing.sm,
                    min: SEPARATOR_MIN_WIDTH,
                },
                Span::start(groups_block_h + pres.gap, m.spacing.separator),
            );
            ctx.separator(sep, CapySeparator::Border);
        }
        for idx in list.rows(groups_h - scroll_y, list_vp.height) {
            let row_r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y + groups_h);
            let node = (declares_a11y && idx < 512)
                .then(|| ctx.scoped_node(NodeId(BRUSH_ROW_BASE + idx as u64)));
            paint_subtool_item(ctx, row_r, &pres.subtools[idx], hash_key((2u8, idx)), node, &mut hits);
        }
    });

    if declares_a11y {
        declare_tool_set(ctx, &view.groups, &view.subtools, &hits, Some(list_vp));
    }
}

fn paint_group_item<'a>(
    ctx: &mut PanelContentContext<'_>,
    r: Rect,
    item: &'a ToolSetItem,
    key: u64,
    node: Option<NodeId>,
    as_row: bool,
    hits: &mut Vec<(&'a UiAction, Rect)>,
) {
    let label = item.label.as_ref();
    let state = ctx.interaction_for_action(key, node)
        .with(Interaction::SELECTED, item.selected)
        .with(Interaction::DISABLED, !item.enabled);
    let unavailable = item.enabled && item.disabled_reason.is_some();
    let (kind, (ir, tr)) = if as_row {
        let rects = paint_tool_set_row_styled(
            &mut ctx.paint, ctx.theme, r, item.icon, label, state, 2, unavailable, item.changed,
        );
        (ElementKind::ListRow, rects)
    } else {
        let rects = paint_brush_group_chip(&mut ctx.paint, ctx.theme, r, item.icon, label, state);
        (ElementKind::Button, rects)
    };
    ctx.record(kind, r, Some(label));
    ctx.record(ElementKind::Icon, ir, Some(item.icon));
    ctx.record(ElementKind::TextRun, tr, Some(label));
    if item.enabled && let Some(b) = ctx.push_action_hit(r, key, item.tap_action().clone()) {
        hits.push((&item.action, b));
    }
}

fn paint_subtool_item<'a>(
    ctx: &mut PanelContentContext<'_>,
    r: Rect,
    item: &'a ToolSetItem,
    key: u64,
    node: Option<NodeId>,
    hits: &mut Vec<(&'a UiAction, Rect)>,
) {
    let label = item.label.as_ref();
    let state = ctx.interaction_for_action(key, node)
        .with(Interaction::SELECTED, item.selected)
        .with(Interaction::DISABLED, !item.enabled);
    let unavailable = item.enabled && item.disabled_reason.is_some();
    let (ir, tr) = if let Some(swatch_id) = item.preview {
        let swatch = ctx.shared.brush_swatches.get(&swatch_id).copied();
        let stale = ctx.shared.brush_swatch_gen.get(&swatch_id).copied()
            != Some(ctx.snapshot.brush.toolbar_context_generation);
        if (swatch.is_none() || stale) && !ctx.requested_brush_swatches.contains(&swatch_id) {
            ctx.requested_brush_swatches.push(swatch_id);
        }
        let layout = paint_brush_preview_row(
            &mut ctx.paint,
            ctx.theme,
            BrushPreviewRowSpec {
                rect: r,
                icon: item.icon,
                label,
                swatch,
                changed: item.changed,
                unavailable,
                state,
            },
        );
        (layout.icon_rect, layout.label_rect)
    } else {
        paint_tool_set_row_styled(
            &mut ctx.paint, ctx.theme, r, item.icon, label, state, 1, unavailable, item.changed,
        )
    };
    ctx.record(ElementKind::ListRow, r, Some(label));
    ctx.record(ElementKind::Icon, ir, Some(item.icon));
    ctx.record(ElementKind::TextRun, tr, Some(label));
    if item.enabled && let Some(b) = ctx.push_action_hit(r, key, item.tap_action().clone()) {
        hits.push((&item.action, b));
    }
}

pub(crate) fn measure_tool_set(
    ctx: &PanelMeasureContext<'_>, pres: &ToolSetPresentation<'_>,
) -> (f32, Option<PanelScrollMeasurement>) {
    let m = ctx.metrics;
    let pad = m.icon.md + m.spacing.md * 2.0;
    let natural = estimate_group_widths(pres.groups, pad);
    let cols = tool_set_columns(ctx.inner_width, &natural, pres.groups_are_rows).len().max(1);
    let group_rows = pres.groups.len().div_ceil(cols);
    let groups_block_h = if pres.groups.is_empty() {
        0.0
    } else {
        group_rows as f32 * pres.group_height + group_rows.saturating_sub(1) as f32 * pres.spacing
    };
    let groups_h = if !pres.groups.is_empty() && !pres.subtools.is_empty() {
        groups_block_h + pres.gap * 2.0 + m.spacing.separator
    } else {
        groups_block_h
    };
    let has_previews = pres.subtools.iter().any(|i| i.preview.is_some());
    let sub_row_h = if has_previews { m.brush_row_height } else { pres.plain_height };
    let sub_h = pres.subtools.len() as f32 * (sub_row_h + ROW_GAP);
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
            ctx.bind_a11y(id, A11yBinding::Action(group.tap_action().clone()));
        }
    }
    for (idx, item) in subtools.iter().take(512).enumerate() {
        if item.enabled {
            let id = scoped(ctx, NodeId(BRUSH_ROW_BASE + idx as u64));
            ctx.bind_a11y(id, A11yBinding::Action(item.tap_action().clone()));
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

#[cfg(test)]
mod tests {
    use super::*;
    use layer_ui::{CommandId, Panel, ToolSetItem, ToolSetView};

    #[test]
    fn brushes_measure_uses_54px_row_on_56px_stride_and_tool_set_columns() {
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
            groups: vec![make_group("Inking"), make_group("Painting"), make_group("Sketching")],
            subtools: vec![make_brush(1), make_brush(2), make_brush(3)],
            edit: None,
        };
        assert_eq!(view.subtools[0].tap_action(), &UiAction::Invoke { command: CommandId::EditBrush });
        assert_eq!(layer_ui_kit::CAPY_METRICS.brush_row_height, 54.0);
        assert_eq!(layer_ui_kit::CAPY_METRICS.brush_row_height + ROW_GAP, 56.0);
        let pres = view.presentation(Panel::Brushes, false);
        let cols = tool_set_columns(226.0, &estimate_group_widths(pres.groups, 28.0), pres.groups_are_rows);
        assert!(!cols.is_empty());
        assert!((cols.iter().sum::<f32>() + (cols.len() - 1) as f32 * 2.0 - 226.0).abs() <= 1.0);
    }
}
