use ctk::{ScrollAreaKey, ScrollView, Update};
use ctk_scene::Rect;
use layer_ui::{Panel, ToolSetView, UiSnapshot};

use crate::panel_ctx::PanelContentContext;
use crate::panels::brushes::{ChoiceTear, paint_tool_set_presentation};
use crate::panels::{
    AppIntent, PanelEvent, PanelModule,
};

pub struct ToolSetPanel {
    panel: Panel,
    pub(crate) scroll: ScrollView,
    tear: ChoiceTear,
}

impl ToolSetPanel {
    pub fn new(panel: Panel, scroll_key: ScrollAreaKey) -> Self {
        Self { panel, scroll: ScrollView::new(scroll_key), tear: ChoiceTear::default() }
    }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.tear.is_active() }
    pub(crate) fn is_tearing(&self) -> bool { self.tear.is_tearing() }

    pub(super) fn view(panel: Panel, snap: &UiSnapshot) -> &ToolSetView {
        match panel {
            Panel::BrushSets => &snap.brush.tool_panels.brush_sets,
            Panel::SculptSets => &snap.brush.tool_panels.sculpt_sets,
            Panel::Tools => &snap.brush.tool_panels.tools,
            _ => &snap.brush.tool_set,
        }
    }
}

impl PanelModule for ToolSetPanel {


    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let view = Self::view(self.panel, ctx.snapshot);
        let pres = view.presentation(self.panel, false);
        paint_tool_set_presentation(ctx, body, self.panel, &pres);
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        self.tear.event(&mut self.scroll, event)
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
