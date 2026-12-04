use accesskit::{Node, NodeId, Role};
use ctk::a11y::{ak_rect, set_click_enabled};
use ctk::{Grid, ScrollView, Span, SubtreePaint, VirtualList, in_scroll_hit_range, place};
use ctk_scene::{Color, Rect, TextAlign};
use layer_ui::{
    Localizer, MessageId, Panel, PanelScrollMeasurement, ToolSetItem, ToolSetPresentation, UiAction,
};

use crate::a11y::{BRUSH_ROW_BASE, BRUSHES_LIST_NODE_ID, TOOL_GROUP_BASE};
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{AppMsg, PanelDeps, PanelMeasureContext, PanelView};

pub struct BrushesPanel {
    scroll: ScrollView<AppMsg>,
}

impl BrushesPanel {
    pub fn new() -> Self {
        Self {
            scroll: ScrollView::new(scroll_keys::BRUSHES),
        }
    }
}

impl PanelView for BrushesPanel {
    fn panel(&self) -> Panel {
        Panel::Brushes
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::BRUSH_TOOL_SET
    }

    fn scroll_view(&self) -> Option<&ScrollView<AppMsg>> {
        Some(&self.scroll)
    }

    fn scroll_view_mut(&mut self) -> Option<&mut ScrollView<AppMsg>> {
        Some(&mut self.scroll)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        measure_tool_set(ctx, &ctx.snapshot.brush.tool_set.presentation(Panel::Brushes, false))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_brushes_panel(ctx, body);
    }
}

pub(crate) fn measure_tool_set(ctx: &PanelMeasureContext<'_>, pres: &ToolSetPresentation<'_>) -> (f32, Option<PanelScrollMeasurement>) {
    let cols = ((ctx.inner_width / ctx.theme.brush_group_chip_target_width).floor() as usize)
        .clamp(1, pres.groups.len().clamp(1, 3));
    let groups_h = if pres.groups.is_empty() {
        0.0
    } else {
        pres.groups.len().div_ceil(cols) as f32 * (ctx.theme.control_height + ctx.theme.tile_gap) + ctx.theme.spacing.xl
    };
    let sub_h = pres.subtools.len() as f32 * ctx.theme.brush_row_stride();
    (ctx.theme.spacing.panel_inset * 2.0 + groups_h + sub_h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
}

pub fn paint_brushes_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    let snapshot = ctx.snapshot;
    let (groups, subtools) = (&snapshot.brush.tool_set.groups, &snapshot.brush.tool_set.subtools);
    if body.width < 24.0 || body.height < 24.0 {
        declare_tool_set(ctx, groups, subtools, &[]);
        return;
    }
    let theme = *ctx.theme;
    let list_vp = place(body, Span::inset(theme.spacing.panel_inset, 16.0), Span::inset(theme.spacing.panel_inset, 16.0));
    let cols = if groups.is_empty() {
        1
    } else {
        ((list_vp.width / theme.brush_group_chip_target_width).floor() as usize).clamp(1, groups.len().min(3))
    };
    let grid = Grid::new(cols, theme.control_height).gap(theme.tile_gap, theme.tile_gap);
    let groups_h = if groups.is_empty() { 0.0 } else { grid.height(groups.len()) + theme.spacing.xl };
    let list = VirtualList::new(subtools.len(), theme.brush_row_stride(), theme.brush_row_height);
    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::BRUSHES, list_vp, groups_h + list.height());
    let mut hits = Vec::new();

    for (idx, group) in groups.iter().enumerate() {
        let r = grid.cell(list_vp.width, idx).translate(list_vp.x, list_vp.y);
        if !in_scroll_hit_range(r.y - scroll_y, r.height, list_vp) {
            continue;
        }
        ctx.selectable_quad(r, theme.radius.control, group.selected, theme.border.selected, scroll_tx, scroll_clip);
        let icon_r = place(r, Span::start(theme.spacing.md, theme.icon.sm), Span::Center { size: theme.icon.sm });
        let label_r = place(r, Span::Fill { before: 24.0, after: 4.0, min: 8.0 }, Span::Center { size: theme.typography.body.line_height });
        let icon_tint = if group.selected { ctx.colors.accent.0 } else { ctx.colors.secondary_text.0 };
        let text_col = if group.selected { ctx.colors.accent.0 } else { ctx.colors.text.0 };
        ctx.icon(icon_r, group.icon, icon_tint, scroll_tx, scroll_clip);
        ctx.label(group.label.as_ref(), label_r, theme.typography.caption.size, text_col, scroll_tx, scroll_clip);
        ctx.record(ElementKind::Button, r, Some(group.label.as_ref()));
        ctx.record(ElementKind::Icon, icon_r, Some(group.icon));
        ctx.record(ElementKind::TextRun, label_r, Some(group.label.as_ref()));
        if group.enabled {
            hits.extend(ctx.push_scrolled_action_hit(r, list_vp, scroll_id, scroll_y, group.action.clone()).map(|b| (&group.action, b)));
        }
    }
    if !groups.is_empty() && !subtools.is_empty() {
        let sep = place(
            list_vp,
            Span::Fill { before: theme.spacing.sm, after: theme.spacing.lg - theme.spacing.sm, min: 4.0 },
            Span::start(groups_h - theme.spacing.pad_compact, theme.spacing.separator),
        );
        ctx.quad(sep, 0.0, ctx.colors.border.0, scroll_tx, scroll_clip);
    }

    for idx in list.rows(groups_h - scroll_y, list_vp.height) {
        let item = &subtools[idx];
        let row_r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y + groups_h);
        ctx.selectable_quad(row_r, theme.radius.control, item.selected, theme.border.emphasis, scroll_tx, scroll_clip);
        let icon_r = place(row_r, Span::start(theme.spacing.lg, theme.icon.lg), Span::Center { size: theme.icon.lg });
        let icon_tint = if item.selected { ctx.colors.accent.0 } else { ctx.colors.text.0 };
        ctx.icon(icon_r, item.icon, icon_tint, scroll_tx, scroll_clip);
        let name_r = place(row_r, Span::Fill { before: 32.0, after: 8.0, min: 16.0 }, Span::start(theme.spacing.md, theme.typography.label.line_height));
        let name_col = if item.enabled { ctx.colors.text.0 } else { ctx.colors.secondary_text.0 };
        let weight = if item.selected { theme.typography.title.weight } else { theme.typography.body.weight };
        ctx.text(item.label.as_ref(), name_r, theme.typography.label.size, name_col, weight, TextAlign::Start, Some(1), scroll_tx, scroll_clip);
        let stroke_bar = place(row_r, Span::Fill { before: 32.0, after: 12.0, min: 16.0 }, Span::start(26.0, theme.brush_stroke_bar_height));
        let bar_base = if item.selected { ctx.colors.accent.0 } else { ctx.colors.secondary_text.0 };
        ctx.quad(stroke_bar, theme.radius.sm, Color(bar_base).with_alpha(0.32).to_array(), scroll_tx, scroll_clip);
        ctx.record(ElementKind::ListRow, row_r, Some(item.label.as_ref()));
        ctx.record(ElementKind::Icon, icon_r, Some(item.icon));
        ctx.record(ElementKind::TextRun, name_r, Some(item.label.as_ref()));
        if item.enabled {
            hits.extend(ctx.push_scrolled_action_hit(row_r, list_vp, scroll_id, scroll_y, item.action.clone()).map(|b| (&item.action, b)));
        }
    }

    declare_tool_set(ctx, groups, subtools, &hits);
}

pub(crate) fn tool_set_list(loc: &Localizer, bounds: Option<Rect>) -> Node {
    let mut list = Node::new(Role::List);
    list.set_label(loc.text(MessageId::WORKSPACE_PANEL_BRUSHES).as_ref());
    if let Some(r) = bounds {
        list.set_bounds(ak_rect(r));
    }
    list
}

pub(crate) fn declare_tool_set(
    ctx: &mut PanelContentContext<'_>,
    groups: &[ToolSetItem],
    subtools: &[ToolSetItem],
    hits: &[(&UiAction, Rect)],
) {
    if !ctx.declares_a11y() {
        return;
    }
    let selected = ctx.snapshot.settings.localization.text(MessageId::NATIVE_SEARCH_SELECTED);
    let bounds_of = |item: &ToolSetItem| hits.iter().find(|(action, _)| **action == item.action).map(|&(_, r)| r);
    let button = |item: &ToolSetItem, author_id: String, bounds: Option<Rect>| {
        let mut btn = Node::new(Role::Button);
        btn.set_author_id(author_id);
        btn.set_label(item.label.as_ref());
        if item.selected {
            btn.set_state_description(selected.as_ref());
        }
        if let Some(r) = bounds {
            btn.set_bounds(ak_rect(r));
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
