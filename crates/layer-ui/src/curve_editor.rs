use crate::{ContactPhase, CurveAxis, CurveControls, EffectAction, Modifiers, NumericOperation};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CurveEditorView {
    pub controls: CurveControls,
    pub points: Vec<[f32; 2]>,
    pub plot: Vec<[f32; 2]>,
    pub marker: Option<[f32; 2]>,
    pub modified: bool,
}
impl CurveEditorView {
    pub const MINIMUM: [f32; 2] = [64., 200.];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CurveEditorTarget {
    Effect { layer: u64, key: String },
    Pressure { id: u32 },
    Tilt { id: u32 },
    BrushInput { key: crate::BrushCurveKey },
}

pub(crate) fn dragged_outside(point: [f32; 2], extent: [f32; 2]) -> bool {
    point.iter().zip(extent).any(|(position, length)| *position < -24. || *position > length + 24.)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CurveEditorAction {
    Contact {
        epoch: u64,
        phase: ContactPhase,
        point: [f32; 2],
        extent: [f32; 2],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pick_radius: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        contact: Option<crate::ContactId>,
    },
    RemoveAt {
        epoch: u64,
        point: [f32; 2],
        extent: [f32; 2],
        point_count: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_point: Option<[f32; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pick_radius: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        contact: Option<crate::ContactId>,
    },
    Key { epoch: u64, key_event: String, pressed: bool, repeat: bool, modifiers: Modifiers },
    Number { epoch: u64, axis: CurveAxis, operation: NumericOperation },
    Reset,
    Gesture { phase: ContactPhase, action: Box<CurveEditorAction> },
}

impl CurveEditorAction {
    pub(crate) fn effect(self, layer: u64, key: &str) -> EffectAction {
        let key = key.to_string();
        match self {
            Self::Contact { epoch, phase, point, extent, pick_radius, .. } =>
                EffectAction::CurveContact { layer, key, epoch, phase, point, extent, pick_radius },
            Self::RemoveAt { epoch, point, extent, point_count, first_point, pick_radius, .. } =>
                EffectAction::CurveRemoveAt { layer, key, epoch, point, extent, point_count, first_point, pick_radius },
            Self::Key { epoch, key_event, pressed, repeat, modifiers } => EffectAction::CurveKey { layer, key, epoch, key_event, pressed, repeat, modifiers },
            Self::Number { epoch, axis, operation } => EffectAction::CurveNumber { layer, key, epoch, axis, operation },
            Self::Reset => EffectAction::Reset { layer, key },
            Self::Gesture { phase, action } => EffectAction::Gesture { phase, action: Box::new(action.effect(layer, &key)) },
        }
    }
}

impl crate::PropertyControl {
    pub fn curve_editor(&self) -> Option<CurveEditorView> {
        let layer_core::EffectValue::Curve(points) = &self.value else { return None; };
        Some(CurveEditorView { controls: self.curve.clone()?, points: points.clone(), plot: self.plot.clone(),
            marker: None, modified: self.modified })
    }
}
