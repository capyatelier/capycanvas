use super::*;
use crate::interaction::NavigationContact;

const SLIDER_TRAVEL: f64 = 800.;

#[derive(Clone, Copy)]
pub(crate) struct BrushSizeDrag {
    setting: &'static str,
    before: f32,
    gesture_id: u64,
}

impl<R: CanvasRenderer> UiSession<R> {
    fn brush_size_setting(&self) -> Option<&ToolSetting> {
        self.state.tool_settings.iter().find(|field| matches!(field.id, "size" | "selection_brush_size" | "unfilled_size"))
    }

    pub(super) fn can_drag_brush_size(&self) -> bool {
        let (tool, erasing) = match self.interaction.hold_base {
            Some(chosen) => (chosen.canvas, chosen.erasing),
            None => (self.layer_interaction.tool, self.is_erasing()),
        };
        let trims = tool == LayerCanvasTool::Paint && erasing && self.editing_vector_layer().is_some()
            && self.state.settings.vector_eraser == VectorEraser::ToIntersection;
        Self::draws_with_brush(tool) && !trims && !self.cropping() && !self.operation.active()
    }

    pub(super) fn begin_brush_size_drag(&mut self) -> Option<BrushSizeDrag> {
        if !self.can_drag_brush_size() { return None; }
        let (setting, before) = self.brush_size_setting().map(|field| (field.id, field.value))?;
        Some(BrushSizeDrag { setting, before, gesture_id: self.edit_last_stroke.alloc_gesture_id() })
    }

    pub(super) fn drag_brush_size(&mut self, contact: &NavigationContact, phase: ContactPhase, position: [f32; 2]) -> Result<UiChange, String> {
        let Some(drag) = contact.brush_size else { return Ok(UiChange::default()) };
        let value = match phase {
            ContactPhase::Cancel => drag.before,
            ContactPhase::Down | ContactPhase::Move | ContactPhase::Up => {
                let Some(field) = self.brush_size_setting().filter(|field| field.id == drag.setting) else { return Ok(UiChange::default()) };
                let [x, y] = [0, 1].map(|axis| f64::from((position[axis] - contact.origin[axis]) / self.surface_scale()));
                (if contact.mode == NavigationMode::BrushSizeFromSmallest { field.numeric.on_slider(x.hypot(y)) }
                    else { field.numeric.moved_along_slider(f64::from(drag.before), x / SLIDER_TRAVEL) }) as f32
            }
        };
        self.dispatch(UiAction::ToolSettingContact { id: drag.setting.into(), phase, value: Some(value), gesture_id: drag.gesture_id })
    }
}
