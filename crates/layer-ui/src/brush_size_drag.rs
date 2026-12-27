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
        self.state.tool_settings.iter().find(|field| matches!(field.id, "size" | "selection_brush_size" | "unfilled_size" | refine_edge::EDGE_SIZE))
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

    pub(super) fn drag_brush_size(&mut self, contact: &NavigationContact, phase: ContactPhase, position: [f32; 2]) -> Result<UiChange, String> {
        let Some(drag) = contact.brush_size else { return Ok(UiChange::default()) };
        let value = match phase {
            ContactPhase::Cancel => drag.before,
            ContactPhase::Down | ContactPhase::Move | ContactPhase::Up => {
                let Some(field) = self.brush_size_setting().filter(|field| field.id == drag.setting) else { return Ok(UiChange::default()) };
                let [x, y] = [0, 1].map(|axis| f64::from(position[axis] - contact.origin[axis]));
                let rate = self.state.settings.keymap_preset()
                    .map_or(crate::keymaps::KEYMAP_PRESETS[0].brush_size_drag_rate, |p| p.preset.brush_size_drag_rate);
                let zoom = f64::from(self.state.camera.zoom);
                let (start, travel) = if contact.mode == NavigationMode::BrushSizeFromSmallest {
                    (0., x.hypot(y))
                } else {
                    (f64::from(drag.before), x)
                };
                if contact.mode == NavigationMode::BrushSize && travel == 0. {
                    drag.before
                } else {
                    field.numeric.on_slider(start + rate * travel / zoom) as f32
                }
            }
        };
        self.dispatch(UiAction::ToolSettingContact { id: drag.setting.into(), phase, value: Some(value), gesture_id: drag.gesture_id })
    }
}
