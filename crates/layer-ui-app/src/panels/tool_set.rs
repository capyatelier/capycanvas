use ctk::{ScrollAreaKey, ScrollView, Update};
use ctk_scene::Rect;
use layer_ui::{Panel, PanelScrollMeasurement, ToolSetView, UiSnapshot};
use layer_ui_kit::metrics::panel::DEFAULT_MEASURE_HEIGHT;

use crate::panel_ctx::PanelContentContext;
use crate::panels::brushes::{measure_tool_set, paint_tool_set_presentation};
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
        let view = self.view(ctx.snapshot);
        match self.panel {
            Panel::Tools | Panel::BrushSets | Panel::SculptSets => {
                measure_tool_set(ctx, &view.presentation(self.panel, false))
            }
            _ => (DEFAULT_MEASURE_HEIGHT, None),
        }
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let view = self.view(ctx.snapshot);
        let pres = view.presentation(self.panel, false);
        paint_tool_set_presentation(ctx, body, self.panel, &pres, view);
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_ui::{CommandId, ToolSetItem, UiAction};

    #[test]
    fn tools_panel_presentation_retains_both_groups_and_subtools() {
        let group = ToolSetItem {
            enabled: true, disabled_reason: None, label: "Inking".into(), icon: "brush",
            action: UiAction::Invoke { command: CommandId::EditBrush },
            tap_action: None, selected: true, preview: None, changed: false,
        };
        let subtool = ToolSetItem {
            enabled: true, disabled_reason: None, label: "Pen".into(), icon: "brush",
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
