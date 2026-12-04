use ctk::{ScrollView, Span, SubtreePaint, VirtualList, place};
use ctk_scene::{Rect, TextAlign};
use layer_ui::{Panel, PanelScrollMeasurement, ToolSetItem, ToolSetView};

use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{AppMsg, PanelDeps, PanelMeasureContext, PanelView, brushes::{declare_tool_set, measure_tool_set}};

pub struct ToolSetPanel {
    panel: Panel,
    scroll: ScrollView<AppMsg>,
}

impl ToolSetPanel {
    pub fn new(panel: Panel) -> Self {
        Self {
            panel,
            scroll: ScrollView::new(scroll_keys::for_panel(panel)),
        }
    }
}

impl PanelView for ToolSetPanel {
    fn panel(&self) -> Panel {
        self.panel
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
        let pad = ctx.theme.spacing.panel_inset;
        match self.panel {
            Panel::Tools => measure_tool_set(ctx, &ctx.snapshot.brush.tool_panels.tools.presentation(Panel::Tools, false)),
            Panel::BrushSets | Panel::SculptSets => {
                let view = if self.panel == Panel::BrushSets {
                    &ctx.snapshot.brush.tool_panels.brush_sets
                } else {
                    &ctx.snapshot.brush.tool_panels.sculpt_sets
                };
                let h = pad * 2.0
                    + view.groups.len() as f32 * (ctx.theme.tool_set_group_row_height + ctx.theme.spacing.xs);
                (
                    h,
                    Some(PanelScrollMeasurement {
                        fixed_height: 0.0,
                        unit_height: 0.0,
                    }),
                )
            }
            _ => (200.0, None),
        }
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_tool_set_panel(self.panel, ctx, body);
    }
}

pub fn paint_tool_set_panel(panel: Panel, ctx: &mut PanelContentContext<'_>, body: Rect) {
    let snapshot = ctx.snapshot;
    let view: &ToolSetView = match panel {
        Panel::BrushSets => &snapshot.brush.tool_panels.brush_sets,
        Panel::SculptSets => &snapshot.brush.tool_panels.sculpt_sets,
        Panel::Tools => &snapshot.brush.tool_panels.tools,
        _ => &snapshot.brush.tool_set,
    };
    let mut hits = Vec::new();
    if body.width >= 24.0 && body.height >= 24.0 {
        let pres = view.presentation(panel, false);
        let theme = *ctx.theme;
        let list_vp = place(body, Span::inset(theme.spacing.panel_inset, 16.0), Span::inset(theme.spacing.panel_inset, 16.0));
        let items: &[ToolSetItem] = if pres.groups_are_rows { pres.groups } else { pres.subtools };
        let row_h = if pres.groups_are_rows { theme.tool_set_group_row_height } else { theme.brush_row_height };
        let list = VirtualList::new(items.len(), row_h + theme.spacing.xs, row_h);
        let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
            ctx.begin_vertical_scroll(scroll_keys::for_panel(panel), list_vp, list.height());
        for idx in list.rows(-scroll_y, list_vp.height) {
            let item = &items[idx];
            let r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
            ctx.selectable_quad(r, theme.radius.control, item.selected, theme.border.emphasis, scroll_tx, scroll_clip);
            let ir = place(r, Span::start(theme.spacing.lg, theme.icon.lg), Span::Center { size: theme.icon.lg });
            let tint = if item.selected { ctx.colors.accent.0 } else { ctx.colors.text.0 };
            ctx.icon(ir, item.icon, tint, scroll_tx, scroll_clip);
            let tr = place(r, Span::Fill { before: 32.0, after: 8.0, min: 16.0 }, Span::Center { size: theme.typography.label.line_height });
            let weight = if item.selected { theme.typography.title.weight } else { theme.typography.body.weight };
            let max_lines = Some(if pres.groups_are_rows { 2 } else { 1 });
            ctx.text(item.label.as_ref(), tr, theme.typography.label.size, ctx.colors.text.0, weight, TextAlign::Start, max_lines, scroll_tx, scroll_clip);
            ctx.record(ElementKind::ListRow, r, None);
            ctx.record(ElementKind::Icon, ir, Some(item.icon));
            ctx.record(ElementKind::TextRun, tr, Some(item.label.as_ref()));
            if item.enabled {
                hits.extend(ctx.push_scrolled_action_hit(r, list_vp, scroll_id, scroll_y, item.action.clone()).map(|b| (&item.action, b)));
            }
        }
    }
    if panel == Panel::Tools {
        declare_tool_set(ctx, &view.groups, &view.subtools, &hits);
    }
}
