use accesskit::NodeId;
use ctk::{Interaction, ScrollAreaKey, ScrollView, Span, Update, VirtualList, hash_key, place};
use ctk_scene::Rect;
use layer_ui::{Panel, PanelScrollMeasurement, ToolSetView, UiSnapshot};
use layer_ui_kit::components::controls::paint_tool_set_row;
use layer_ui_kit::metrics::panel::DEFAULT_MEASURE_HEIGHT;
use layer_ui_kit::metrics::tool_set::*;

use crate::a11y::{BRUSH_ROW_BASE, TOOL_GROUP_BASE};
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::brushes::{declare_tool_set, measure_tool_set};
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

pub struct ToolSetPanel {
    panel: Panel,
    pub(crate) scroll: ScrollView<AppIntent>,
}

impl ToolSetPanel {
    pub fn new(panel: Panel, scroll_key: ScrollAreaKey) -> Self {
        Self { panel, scroll: ScrollView::new(scroll_key) }
    }

    fn view<'a>(&self, snap: &'a UiSnapshot) -> &'a ToolSetView {
        match self.panel {
            Panel::BrushSets => &snap.brush.tool_panels.brush_sets,
            Panel::SculptSets => &snap.brush.tool_panels.sculpt_sets,
            Panel::Tools => &snap.brush.tool_panels.tools,
            _ => &snap.brush.tool_set,
        }
    }
}

impl PanelModule for ToolSetPanel {
    fn panel(&self) -> Panel { self.panel }
    fn deps(&self) -> PanelDeps { PanelDeps::BRUSH_TOOL_SET }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let m = ctx.metrics;
        let view = self.view(ctx.snapshot);
        match self.panel {
            Panel::Tools => measure_tool_set(ctx, &view.presentation(Panel::Tools, false)),
            Panel::BrushSets | Panel::SculptSets => {
                let h = m.spacing.panel_inset * 2.0
                    + view.groups.len() as f32 * (GROUP_ROW_HEIGHT + m.spacing.xs);
                (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
            }
            _ => (DEFAULT_MEASURE_HEIGHT, None),
        }
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let panel = self.panel;
        let view = self.view(ctx.snapshot);
        let mut hits = Vec::new();
        let mut list_bounds = None;
        if body.width >= MIN_BODY_SIZE && body.height >= MIN_BODY_SIZE {
            let pres = view.presentation(panel, false);
            let m = ctx.theme.metrics;
            let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
            let list_vp = place(body, inset, inset);
            list_bounds = Some(list_vp);
            let items = if pres.groups_are_rows { pres.groups } else { pres.subtools };
            let row_h = if pres.groups_are_rows { GROUP_ROW_HEIGHT } else { m.brush_row_height };
            let max_lines = if pres.groups_are_rows { 2 } else { 1 };
            let list = VirtualList::new(items.len(), row_h + m.spacing.xs, row_h);
            ctx.with_scroll(list_vp, list.height(), |ctx, scope| {
                for idx in list.rows(-scope.offset_y, list_vp.height) {
                    let item = &items[idx];
                    let r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
                    let a11y_node = if panel != Panel::Tools { None }
                        else if pres.groups_are_rows {
                            (idx < 128).then(|| ctx.scoped_node(NodeId(TOOL_GROUP_BASE + idx as u64)))
                        } else {
                            (idx < 512).then(|| ctx.scoped_node(NodeId(BRUSH_ROW_BASE + idx as u64)))
                        };
                    let key = hash_key((1u8, pres.groups_are_rows, idx));
                    let state = ctx.interaction_for_action(key, a11y_node)
                        .with(Interaction::SELECTED, item.selected)
                        .with(Interaction::DISABLED, !item.enabled);
                    let label = item.label.as_ref();
                    let (ir, tr) = paint_tool_set_row(
                        &mut ctx.paint, ctx.theme, r, item.icon, label, state, max_lines,
                    );
                    ctx.record(ElementKind::ListRow, r, None);
                    ctx.record(ElementKind::Icon, ir, Some(item.icon));
                    ctx.record(ElementKind::TextRun, tr, Some(label));
                    if item.enabled && let Some(b) = ctx.push_action_hit(r, key, item.action.clone()) {
                        hits.push((&item.action, b));
                    }
                }
            });
        }
        if panel == Panel::Tools { declare_tool_set(ctx, &view.groups, &view.subtools, &hits, list_bounds); }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}
