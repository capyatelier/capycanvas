use std::num::NonZeroU64;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum PenPhase {
    Hover,
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ToolKind {
    Pen,
    Eraser,
    Brush,
    Pencil,
    Airbrush,
    Finger,
    Mouse,
    Unknown,
}

impl ToolKind {
    pub const fn is_pen(self) -> bool {
        matches!(self, Self::Pen | Self::Eraser | Self::Brush | Self::Pencil | Self::Airbrush)
    }

    pub const fn pointer_class(self) -> u8 {
        match self {
            Self::Finger => 0,
            Self::Mouse => 1,
            _ => 2,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct SampleFlags(pub u16);

impl SampleFlags {
    pub const NONE: Self = Self(0);
    pub const PREDICTED: Self = Self(1 << 0);
    pub const PRIMARY: Self = Self(1 << 1);
    pub const UNCLASSIFIED: Self = Self(1 << 2);
    pub const INVERTED: Self = Self(1 << 3);
    pub const ESTIMATED: Self = Self(1 << 4);
    pub const CORRECTION: Self = Self(1 << 5);
    pub const INDIRECT_POINTER: Self = Self(1 << 6);
    pub const BARREL_TWIST: Self = Self(1 << 7);
    pub const MEASURED_TILT: Self = Self(1 << 8);
    pub const DEVICE: Self = Self(Self::UNCLASSIFIED.0 | Self::INVERTED.0 | Self::INDIRECT_POINTER.0 | Self::BARREL_TWIST.0 | Self::MEASURED_TILT.0);

    pub const fn contains(self, flag: Self) -> bool {
        self.0 & flag.0 != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Estimate {
    pub token: NonZeroU64,
    pub more_expected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub position: [f32; 2],
    pub pressure: f32,
    pub tilt: [f32; 2],
    pub twist: f32,
    pub distance: f32,
    pub time_ns: u64,
    pub phase: PenPhase,
    pub estimate: Option<Estimate>,
}

impl Sample {
    pub fn gated_pressure(&self) -> f32 {
        if matches!(self.phase, PenPhase::Down | PenPhase::Move) { self.pressure } else { 0.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchKind {
    Real,
    Predicted,
    Correction,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PressButton {
    #[default]
    Primary,
    Secondary,
    Middle,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SampleRun {
    samples: [Sample; Self::CAPACITY],
    len: u8,
}

impl SampleRun {
    pub const CAPACITY: usize = 8;

    pub fn new(first: Sample) -> Self {
        Self { samples: [first; Self::CAPACITY], len: 1 }
    }

    pub fn push(&mut self, sample: Sample) -> Result<(), Sample> {
        let Some(slot) = self.samples.get_mut(self.len as usize) else { return Err(sample) };
        *slot = sample;
        self.len += 1;
        Ok(())
    }

    pub fn as_slice(&self) -> &[Sample] {
        &self.samples[..self.len as usize]
    }

    pub fn runs(samples: &[Sample]) -> impl Iterator<Item = Self> + '_ {
        samples.chunks(Self::CAPACITY).map(|chunk| {
            let mut run = Self::new(chunk[0]);
            run.samples[..chunk.len()].copy_from_slice(chunk);
            run.len = chunk.len() as u8;
            run
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceClass {
    Pen,
    Touch,
    Mouse,
    Touchpad,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Axes(pub u8);

impl Axes {
    pub const PRESSURE: Self = Self(1 << 0);
    pub const TILT: Self = Self(1 << 1);
    pub const TWIST: Self = Self(1 << 2);
    pub const DISTANCE: Self = Self(1 << 3);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceFeatures(pub u16);

impl DeviceFeatures {
    pub const HISTORY: Self = Self(1 << 0);
    pub const PREDICTION: Self = Self(1 << 1);
    pub const ESTIMATES: Self = Self(1 << 2);
    pub const HOVER: Self = Self(1 << 3);
    pub const ERASER: Self = Self(1 << 4);
    pub const DOUBLE_TAP: Self = Self(1 << 5);
    pub const SQUEEZE: Self = Self(1 << 6);
    pub const HAPTICS: Self = Self(1 << 7);

    pub const fn contains(self, feature: Self) -> bool {
        self.0 & feature.0 == feature.0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub vendor: Option<u16>,
    pub product: Option<u16>,
    pub name: Arc<str>,
    pub serial: u64,
    pub hardware_id: u64,
    pub os_key: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InputDevice {
    pub id: u64,
    pub class: DeviceClass,
    pub identity: DeviceIdentity,
    pub axes: Axes,
    pub features: DeviceFeatures,
    pub buttons: u8,
    pub tilt_frame: [[f32; 2]; 2],
}

impl InputDevice {
    pub const UPRIGHT_TILT: [[f32; 2]; 2] = [[1., 0.], [0., 1.]];

    pub fn pen(id: u64, axes: Axes, features: DeviceFeatures, buttons: u8) -> Self {
        Self { id, class: DeviceClass::Pen, identity: DeviceIdentity::default(), axes, features, buttons, tilt_frame: Self::UPRIGHT_TILT }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchError {
    Empty,
    PhaseOrder,
    MixedHover,
    PredictedPhase,
    PredictedEstimate,
    CorrectionWithoutEstimate,
    TimeReversed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ContentBatch {
    pub device: Arc<InputDevice>,
    pub contact: u64,
    pub tool: ToolKind,
    pub button: PressButton,
    pub kind: BatchKind,
    pub flags: SampleFlags,
    pub view_revision: u64,
    pub received_ns: u64,
    pub samples: SampleRun,
}

impl ContentBatch {
    pub fn new(device: Arc<InputDevice>, contact: u64, tool: ToolKind, kind: BatchKind, flags: SampleFlags, received_ns: u64, samples: SampleRun) -> Self {
        Self { device, contact, tool, button: PressButton::Primary, kind, flags, view_revision: 0, received_ns, samples }
    }

    pub fn last(&self) -> &Sample {
        let samples = self.samples.as_slice();
        &samples[samples.len() - 1]
    }

    pub fn first(&self) -> &Sample {
        &self.samples.as_slice()[0]
    }

    pub fn validate(&self) -> Result<(), BatchError> {
        let samples = self.samples.as_slice();
        let last = samples.len().checked_sub(1).ok_or(BatchError::Empty)?;
        for (index, sample) in samples.iter().enumerate() {
            let misplaced = match sample.phase {
                PenPhase::Down => index != 0,
                PenPhase::Up | PenPhase::Cancel => index != last,
                PenPhase::Hover | PenPhase::Move => false,
            };
            if misplaced {
                return Err(BatchError::PhaseOrder);
            }
        }
        if samples.iter().any(|sample| sample.phase == PenPhase::Hover) && samples.iter().any(|sample| sample.phase != PenPhase::Hover) {
            return Err(BatchError::MixedHover);
        }
        match self.kind {
            BatchKind::Predicted if samples.iter().any(|sample| sample.phase != PenPhase::Move) => return Err(BatchError::PredictedPhase),
            BatchKind::Predicted if samples.iter().any(|sample| sample.estimate.is_some()) => return Err(BatchError::PredictedEstimate),
            BatchKind::Correction if samples.iter().any(|sample| sample.estimate.is_none()) => return Err(BatchError::CorrectionWithoutEstimate),
            BatchKind::Real if samples.windows(2).any(|pair| pair[1].time_ns < pair[0].time_ns) => return Err(BatchError::TimeReversed),
            _ => {}
        }
        Ok(())
    }

    pub fn sample_flags(&self, sample: &Sample) -> SampleFlags {
        SampleFlags(
            SampleFlags::PRIMARY.0
                | (self.flags.0 & SampleFlags::DEVICE.0)
                | if self.kind == BatchKind::Predicted { SampleFlags::PREDICTED.0 } else { 0 }
                | if self.kind == BatchKind::Correction { SampleFlags::CORRECTION.0 } else { 0 }
                | if sample.estimate.is_some_and(|estimate| estimate.more_expected) { SampleFlags::ESTIMATED.0 } else { 0 },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(phase: PenPhase, time_ns: u64) -> Sample {
        Sample { position: [1., 2.], pressure: 0.5, tilt: [0.; 2], twist: 0., distance: 0., time_ns, phase, estimate: None }
    }

    fn batch(kind: BatchKind, samples: &[Sample]) -> ContentBatch {
        let mut run = SampleRun::new(samples[0]);
        for &sample in &samples[1..] {
            run.push(sample).unwrap();
        }
        let device = Arc::new(InputDevice {
            id: 1,
            class: DeviceClass::Pen,
            identity: DeviceIdentity::default(),
            axes: Axes::PRESSURE,
            features: DeviceFeatures::HISTORY,
            buttons: 1,
            tilt_frame: InputDevice::UPRIGHT_TILT,
        });
        ContentBatch { device, contact: 7, tool: ToolKind::Pen, button: PressButton::Primary, kind, flags: SampleFlags::MEASURED_TILT,
            view_revision: 3, received_ns: 10, samples: run }
    }

    #[test]
    fn a_batch_keeps_contact_phases_in_order_and_derives_engine_flags_from_its_kind() {
        let real = batch(BatchKind::Real, &[sample(PenPhase::Down, 1), sample(PenPhase::Move, 2), sample(PenPhase::Up, 3)]);
        assert_eq!(real.validate(), Ok(()));
        assert_eq!(real.last().phase, PenPhase::Up);
        assert_eq!(batch(BatchKind::Real, &[sample(PenPhase::Move, 1), sample(PenPhase::Down, 2)]).validate(), Err(BatchError::PhaseOrder));
        assert_eq!(batch(BatchKind::Real, &[sample(PenPhase::Move, 2), sample(PenPhase::Move, 1)]).validate(), Err(BatchError::TimeReversed));
        assert_eq!(batch(BatchKind::Real, &[sample(PenPhase::Hover, 1), sample(PenPhase::Move, 2)]).validate(), Err(BatchError::MixedHover));
        assert_eq!(batch(BatchKind::Predicted, &[sample(PenPhase::Up, 1)]).validate(), Err(BatchError::PredictedPhase));
        assert_eq!(batch(BatchKind::Correction, &[sample(PenPhase::Move, 1)]).validate(), Err(BatchError::CorrectionWithoutEstimate));
        let predicted = batch(BatchKind::Predicted, &[sample(PenPhase::Move, 4)]);
        assert_eq!(predicted.sample_flags(predicted.last()), SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::MEASURED_TILT.0 | SampleFlags::PREDICTED.0));
        let mut run = SampleRun::new(sample(PenPhase::Move, 0));
        for time in 1..SampleRun::CAPACITY as u64 {
            run.push(sample(PenPhase::Move, time)).unwrap();
        }
        assert!(run.push(sample(PenPhase::Move, 9)).is_err());
        let history: Vec<_> = (0..11).map(|time| sample(PenPhase::Move, time)).collect();
        let runs: Vec<_> = SampleRun::runs(&history).collect();
        assert_eq!((runs.len(), runs[0].as_slice().len(), runs[1].as_slice()[2].time_ns), (2, 8, 10));
    }
}
