use accesskit::NodeId;
use ctk::{Interaction, ScrollView, Span, Update, VirtualList, place};
use ctk_scene::Rect;
use layer_ui::{Panel, PanelScrollMeasurement, ToolSetItem, ToolSetView};
use layer_ui_kit::components::controls::paint_tool_set_row;

use crate::a11y::{BRUSH_ROW_BASE, TOOL_GROUP_BASE};
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::brushes::{declare_tool_set, measure_tool_set};
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

use layer_ui_kit::metrics::panel::DEFAULT_MEASURE_HEIGHT;
use layer_ui_kit::metrics::tool_set::*;

pub struct ToolSetPanel {
    panel: Panel,
    pub(crate) scroll: ScrollView<AppIntent>,
}

impl ToolSetPanel {
    pub fn new(panel: Panel) -> Self {
        Self { panel, scroll: ScrollView::new(scroll_keys::for_panel(panel)) }
    }
}

impl PanelModule for ToolSetPanel {
    fn panel(&self) -> Panel { self.panel }
    fn deps(&self) -> PanelDeps { PanelDeps::BRUSH_TOOL_SET }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let m = ctx.metrics;
        match self.panel {
            Panel::Tools => {
                let pres = ctx.snapshot.brush.tool_panels.tools.presentation(Panel::Tools, false);
                measure_tool_set(ctx, &pres)
            }
            Panel::BrushSets | Panel::SculptSets => {
                let view = if self.panel == Panel::BrushSets {
                    &ctx.snapshot.brush.tool_panels.brush_sets
                } else {
                    &ctx.snapshot.brush.tool_panels.sculpt_sets
                };
                let stride = GROUP_ROW_HEIGHT + m.spacing.xs;
                let h = m.spacing.panel_inset * 2.0 + view.groups.len() as f32 * stride;
                (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
            }
            _ => (DEFAULT_MEASURE_HEIGHT, None),
        }
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let panel = self.panel;
        let snapshot = ctx.snapshot;
        let view: &ToolSetView = match panel {
            Panel::BrushSets => &snapshot.brush.tool_panels.brush_sets,
            Panel::SculptSets => &snapshot.brush.tool_panels.sculpt_sets,
            Panel::Tools => &snapshot.brush.tool_panels.tools,
            _ => &snapshot.brush.tool_set,
        };
        let mut hits = Vec::new();
        if body.width >= MIN_BODY_SIZE && body.height >= MIN_BODY_SIZE {
            let pres = view.presentation(panel, false);
            let m = ctx.theme.metrics;
            let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
            let list_vp = place(body, inset, inset);
            let items: &[ToolSetItem] = if pres.groups_are_rows { pres.groups } else { pres.subtools };
            let row_h = if pres.groups_are_rows { GROUP_ROW_HEIGHT } else { m.brush_row_height };
            let max_lines = if pres.groups_are_rows { 2 } else { 1 };
            let list = VirtualList::new(items.len(), row_h + m.spacing.xs, row_h);
            ctx.with_scroll(scroll_keys::for_panel(panel), list_vp, list.height(), |ctx, scope| {
                for idx in list.rows(-scope.offset_y, list_vp.height) {
                    let item = &items[idx];
                    let r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
                    let a11y_node = if panel != Panel::Tools {
                        None
                    } else if pres.groups_are_rows {
                        (idx < 128).then_some(NodeId(TOOL_GROUP_BASE + idx as u64))
                    } else {
                        (idx < 512).then_some(NodeId(BRUSH_ROW_BASE + idx as u64))
                    };
                    let state = ctx
                        .interaction_for_action(&item.action, a11y_node)
                        .with(Interaction::SELECTED, item.selected)
                        .with(Interaction::DISABLED, !item.enabled);
                    let (ir, tr) = paint_tool_set_row(
                        &mut ctx.paint,
                        ctx.theme,
                        r,
                        item.icon,
                        item.label.as_ref(),
                        state,
                        max_lines,
                    );
                    ctx.record(ElementKind::ListRow, r, None);
                    ctx.record(ElementKind::Icon, ir, Some(item.icon));
                    ctx.record(ElementKind::TextRun, tr, Some(item.label.as_ref()));
                    if item.enabled {
                        hits.extend(
                            ctx.push_action_hit(r, item.action.clone()).map(|b| (&item.action, b)),
                        );
                    }
                }
            });
        }
        if panel == Panel::Tools {
            declare_tool_set(ctx, &view.groups, &view.subtools, &hits);
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}
