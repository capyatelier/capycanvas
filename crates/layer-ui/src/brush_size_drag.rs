use super::*;
use crate::interaction::NavigationContact;

#[derive(Clone, Copy)]
pub(crate) struct BrushSizeDrag {
    setting: &'static str,
    before: f32,
    gesture_id: u64,
}

impl<R: CanvasRenderer> UiSession<R> {
    fn brush_size_setting(&self) -> Option<&ToolSetting> {
        ToolbarNumericBinding::BrushSize.bound_setting(&self.state.tool_settings)
    }

    pub(super) fn can_drag_brush_size(&self) -> bool {
        let (tool, erasing) = match self.interaction.hold_base {
            Some(chosen) => (chosen.canvas, chosen.erasing),
            None => (self.layer_interaction.tool, self.is_erasing()),
        };
        let trims = tool == LayerCanvasTool::Paint && erasing && self.editing_vector_layer().is_some()
            && self.state.settings.vector_eraser == VectorEraser::ToIntersection;
        Self::draws_with_brush(tool) && !trims && !self.cropping() && (!self.operation.active() || self.refining_edge())
    }

    pub(super) fn begin_brush_size_drag(&mut self) -> Option<BrushSizeDrag> {
        if !self.can_drag_brush_size() { return None; }
        let (setting, before) = self.brush_size_setting().map(|field| (field.id, field.value))?;
        Some(BrushSizeDrag { setting, before, gesture_id: self.edit_last_stroke.alloc_gesture_id() })
    }

    pub(super) fn brush_size_circle_center(&self) -> Option<[f32; 2]> {
        let pointer = self.interaction.pointer?;
        let contact = pointer.navigation?;
        Some(if contact.mode == NavigationMode::BrushDiameterFromSmallest {
            [0, 1].map(|axis| (contact.origin[axis] + pointer.position[axis]) * 0.5)
        } else {
            contact.origin
        })
    }

    pub(super) fn drag_brush_size(&mut self, contact: &NavigationContact, phase: ContactPhase, position: [f32; 2]) -> Result<UiChange, String> {
        let Some(drag) = contact.brush_size else { return Ok(UiChange::default()) };
        let value = match phase {
            ContactPhase::Cancel => drag.before,
            ContactPhase::Down | ContactPhase::Move | ContactPhase::Up => {
                let Some(field) = self.brush_size_setting().filter(|field| field.id == drag.setting) else { return Ok(UiChange::default()) };
                let [x, y] = [0, 1].map(|axis| f64::from(position[axis] - contact.origin[axis]));
                let from_smallest = contact.mode.starts_from_smallest();
                let rate = if contact.mode.drags_diameter() { 1. } else { 2. };
                let zoom = f64::from(self.state.camera.zoom);
                let zoom = if contact.mode == NavigationMode::BrushDiameter { zoom.max(1.) } else { zoom };
                let zoom = if field.numeric.on_screen { 1. } else { zoom };
                let (start, travel) = if from_smallest { (0., x.hypot(y)) } else { (f64::from(drag.before), x) };
                if !from_smallest && travel == 0. {
                    drag.before
                } else {
                    field.numeric.on_slider(start + rate * travel / zoom) as f32
                }
            }
        };
        self.dispatch(UiAction::ToolSettingContact { id: drag.setting.into(), phase, value: Some(value), gesture_id: drag.gesture_id })
    }
}
