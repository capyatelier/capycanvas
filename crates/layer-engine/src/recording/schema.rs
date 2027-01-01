use crate::{InstantFeedbackConfig, PressureCurve, SampleFlags, TiltCurve, ToolKind};
use layer_core::{Artwork, BrushSnapshot, CloneSource, Point, PortableId, RetouchSource, SourceTarget, StrokePoint, StrokeTool, WorkingState, color::RgbColor};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Contact {
    pub stroke: u64,
    pub tool: StrokeTool,
    pub brush: BrushSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_flow: Option<(f32, Option<f32>)>,
    pub preset: Option<u32>,
    pub pressure: PressureCurve,
    pub tilt: TiltCurve,
    pub feedback: InstantFeedbackConfig,
    pub ruler_snapping: Option<f32>,
    pub retouch: Option<RetouchSource>,
    pub clone_source: CloneSource,
    pub paint_color: Option<RgbColor>,
    pub layer: Option<PortableId>,
    pub target: Option<ContactTarget>,
    pub selected_layers: Vec<PortableId>,
    pub selection: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactTarget {
    Paint(PortableId),
    Coverage(PortableId),
    Selection(PortableId),
}

impl ContactTarget {
    pub fn of(artwork: &Artwork, target: SourceTarget) -> Option<Self> {
        match target {
            SourceTarget::Paint(handle) => artwork.paint.id(handle).map(Self::Paint),
            SourceTarget::Coverage(handle) => artwork.coverage.id(handle).map(Self::Coverage),
            SourceTarget::Selection(handle) => artwork.selections.id(handle).map(Self::Selection),
        }
    }

    pub fn id(self) -> PortableId {
        match self { Self::Paint(id) | Self::Coverage(id) | Self::Selection(id) => id }
    }

    pub fn resolve(self, artwork: &Artwork) -> Option<SourceTarget> {
        match self {
            Self::Paint(id) => artwork.paint.resolve(id).map(SourceTarget::Paint),
            Self::Coverage(id) => artwork.coverage.resolve(id).map(SourceTarget::Coverage),
            Self::Selection(id) => artwork.selections.resolve(id).map(SourceTarget::Selection),
        }
    }
}

impl Contact {
    pub fn working(&self, artwork: &Artwork, mut working: WorkingState) -> Result<WorkingState, PortableId> {
        let layer = |id: PortableId| artwork.occurrences.resolve(id).ok_or(id);
        working.occurrence = self.layer.map(layer).transpose()?;
        working.target = self.target.map(|target| target.resolve(artwork).ok_or(target.id())).transpose()?;
        working.layer_selection = self.selected_layers.iter().copied().map(layer).collect::<Result<_, _>>()?;
        Ok(working)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    #[serde(with = "config_wire")]
    pub config: InstantFeedbackConfig,
    /// Document coordinates to physical surface pixels, including translation.
    pub transform: [f32; 6],
}

/// `[elapsed_us, x, y, pressure, tilt_x, tilt_y, twist]`; angles are radians.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Sample(
    pub u32,
    pub f32,
    pub f32,
    pub f32,
    pub f32,
    pub f32,
    pub f32,
);
impl From<Sample> for StrokePoint {
    fn from(p: Sample) -> Self {
        Self {
            elapsed_micros: p.0,
            position: Point { x: p.1, y: p.2 },
            pressure: p.3,
            tilt: [p.4, p.5],
            twist: p.6,
        }
    }
}

/// Replay order is delivery order, not timestamp order. Actuals are never
/// supplied before their event, even when used later as the scoring reference.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Sample(Sample),
    Predicted(Sample),
    Stationary(Sample),
    Replace(usize, Sample),
    /// `[contact_relative_ns, raw_pressure, tool, flags]`; raw pressure precedes
    /// the brush pressure curve. Only these fields affect pressure observation.
    Observe(u64, f32, ToolKind, SampleFlags),
    Reset,
    Policy(Policy),
    /// `[query_id, frame_elapsed_us, requested_elapsed_us]`.
    Query(u64, u32, u32),
}

impl From<StrokePoint> for Sample {
    fn from(p: StrokePoint) -> Self {
        Self(
            p.elapsed_micros,
            p.position.x,
            p.position.y,
            p.pressure,
            p.tilt[0],
            p.tilt[1],
            p.twist,
        )
    }
}

mod config_wire {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        value: &InstantFeedbackConfig,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            return value.serialize(serializer);
        }
        (
            value.enabled,
            value.use_platform_prediction,
            value.timestamp_resolution_micros,
            value.prediction_horizon_micros,
        )
            .serialize(serializer)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<InstantFeedbackConfig, D::Error> {
        let (
            enabled,
            use_platform_prediction,
            timestamp_resolution_micros,
            prediction_horizon_micros,
        ) = Deserialize::deserialize(deserializer)?;
        Ok(InstantFeedbackConfig {
            enabled,
            use_platform_prediction,
            timestamp_resolution_micros,
            prediction_horizon_micros,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_round_trips_through_the_binary_wire() {
        let policy = Policy {
            config: InstantFeedbackConfig {
                prediction_horizon_micros: 23_000,
                use_platform_prediction: false,
                ..Default::default()
            },
            transform: [2., 0., 0., 2., 5., 7.],
        };
        let bytes = bincode::serde::encode_to_vec(policy, bincode::config::standard()).unwrap();
        let (decoded, used) =
            bincode::serde::decode_from_slice::<Policy, _>(&bytes, bincode::config::standard())
                .unwrap();
        assert_eq!(used, bytes.len());
        assert_eq!(decoded.config, policy.config);
        assert_eq!(decoded.transform, policy.transform);
    }
}
