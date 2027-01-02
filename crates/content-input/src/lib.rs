use std::f32::consts::FRAC_PI_2;
use std::num::NonZeroU64;
use std::ops::Deref;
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
    pub const EXACT: Self = Self(1 << 9);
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ValidatedSample(Sample);

impl ValidatedSample {
    pub fn as_sample(&self) -> &Sample {
        &self.0
    }
}

impl Deref for ValidatedSample {
    type Target = Sample;

    fn deref(&self) -> &Self::Target {
        &self.0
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

impl PressButton {
    pub fn pen_side(previous: Self, lower: bool, upper: bool, third: bool) -> Self {
        let kept = match previous {
            Self::Middle => lower,
            Self::Secondary => upper,
            Self::Other => third,
            Self::Primary => false,
        };
        if kept { return previous; }
        if lower { Self::Middle } else if upper { Self::Secondary } else if third { Self::Other } else { Self::Primary }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PencilGesture {
    DoubleTap,
    Squeeze,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PencilPreferredAction {
    Ignore,
    SwitchEraser,
    SwitchPrevious,
    ShowColorPalette,
    ShowInkAttributes,
    ShowToolPalette,
    RunSystemShortcut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PencilSettings {
    pub double_tap: PencilPreferredAction,
    pub squeeze: PencilPreferredAction,
}

impl PencilSettings {
    pub fn action_for(self, gesture: PencilGesture) -> PencilPreferredAction {
        match gesture {
            PencilGesture::DoubleTap => self.double_tap,
            PencilGesture::Squeeze => self.squeeze,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SampleRun {
    samples: [ValidatedSample; Self::CAPACITY],
    len: u8,
}

impl SampleRun {
    pub const CAPACITY: usize = 8;

    fn new(first: ValidatedSample) -> Self {
        Self { samples: [first; Self::CAPACITY], len: 1 }
    }

    pub fn as_slice(&self) -> &[ValidatedSample] {
        &self.samples[..self.len as usize]
    }

    pub fn len(&self) -> usize {
        self.len as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn first(&self) -> &ValidatedSample {
        &self.samples[0]
    }

    pub fn last(&self) -> &ValidatedSample {
        &self.samples[self.len as usize - 1]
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceBounds {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl SurfaceBounds {
    pub fn from_size(width: f32, height: f32) -> Self {
        Self { min: [0.0, 0.0], max: [width.max(0.0), height.max(0.0)] }
    }

    pub fn with_margin(self, margin: f32) -> Self {
        let margin = if margin.is_finite() { margin.max(0.0) } else { 0.0 };
        Self {
            min: [self.min[0] - margin, self.min[1] - margin],
            max: [self.max[0] + margin, self.max[1] + margin],
        }
    }

    pub fn contains(self, position: [f32; 2]) -> bool {
        position[0].is_finite()
            && position[1].is_finite()
            && position[0] >= self.min[0]
            && position[0] <= self.max[0]
            && position[1] >= self.min[1]
            && position[1] <= self.max[1]
    }
}

#[derive(Clone, Debug)]
pub struct BatchMeta {
    pub device: Arc<InputDevice>,
    pub contact: u64,
    pub tool: ToolKind,
    pub button: PressButton,
    pub flags: SampleFlags,
    pub view_revision: u64,
    pub received_ns: u64,
}

impl BatchMeta {
    pub fn new(device: Arc<InputDevice>, contact: u64, tool: ToolKind, flags: SampleFlags, received_ns: u64) -> Self {
        Self { device, contact, tool, button: PressButton::Primary, flags, view_revision: 0, received_ns }
    }

    pub fn with_button(mut self, button: PressButton) -> Self {
        self.button = button;
        self
    }

    pub fn with_view_revision(mut self, view_revision: u64) -> Self {
        self.view_revision = view_revision;
        self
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
    NonFinite,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ContentBatch {
    device: Arc<InputDevice>,
    contact: u64,
    tool: ToolKind,
    button: PressButton,
    kind: BatchKind,
    flags: SampleFlags,
    view_revision: u64,
    received_ns: u64,
    samples: SampleRun,
}

impl ContentBatch {
    fn from_validated(meta: &BatchMeta, kind: BatchKind, samples: SampleRun) -> Self {
        Self {
            device: Arc::clone(&meta.device),
            contact: meta.contact,
            tool: meta.tool,
            button: meta.button,
            kind,
            flags: meta.flags,
            view_revision: meta.view_revision,
            received_ns: meta.received_ns,
            samples,
        }
    }

    pub fn device(&self) -> &Arc<InputDevice> {
        &self.device
    }

    pub fn contact(&self) -> u64 {
        self.contact
    }

    pub fn tool(&self) -> ToolKind {
        self.tool
    }

    pub fn button(&self) -> PressButton {
        self.button
    }

    pub fn kind(&self) -> BatchKind {
        self.kind
    }

    pub fn flags(&self) -> SampleFlags {
        self.flags
    }

    pub fn view_revision(&self) -> u64 {
        self.view_revision
    }

    pub fn received_ns(&self) -> u64 {
        self.received_ns
    }

    pub fn samples(&self) -> &[ValidatedSample] {
        self.samples.as_slice()
    }

    pub fn first(&self) -> &ValidatedSample {
        self.samples.first()
    }

    pub fn last(&self) -> &ValidatedSample {
        self.samples.last()
    }

    pub fn translated(mut self, offset: [f32; 2]) -> Option<Self> {
        if !offset[0].is_finite() || !offset[1].is_finite() {
            return None;
        }
        for sample in &mut self.samples.samples[..self.samples.len as usize] {
            let x = sample.0.position[0] + offset[0];
            let y = sample.0.position[1] + offset[1];
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            sample.0.position = [x, y];
        }
        Some(self)
    }

    pub fn validate(&self) -> Result<(), BatchError> {
        let samples = self.samples.as_slice();
        let last = samples.len().checked_sub(1).ok_or(BatchError::Empty)?;
        for (index, sample) in samples.iter().enumerate() {
            if !sample_is_finite(sample.as_sample()) {
                return Err(BatchError::NonFinite);
            }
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
            BatchKind::Predicted if samples.windows(2).any(|pair| pair[1].time_ns <= pair[0].time_ns) => return Err(BatchError::TimeReversed),
            BatchKind::Correction if samples.iter().any(|sample| sample.estimate.is_none()) => return Err(BatchError::CorrectionWithoutEstimate),
            BatchKind::Real if samples.windows(2).any(|pair| pair[1].time_ns < pair[0].time_ns) => return Err(BatchError::TimeReversed),
            _ => {}
        }
        Ok(())
    }

    pub fn sample_flags(&self, sample: &ValidatedSample) -> SampleFlags {
        SampleFlags(
            SampleFlags::PRIMARY.0
                | (self.flags.0 & SampleFlags::DEVICE.0)
                | if self.kind == BatchKind::Predicted { SampleFlags::PREDICTED.0 } else { 0 }
                | if self.kind == BatchKind::Correction { SampleFlags::CORRECTION.0 } else { 0 }
                | if sample.estimate.is_some_and(|estimate| estimate.more_expected) { SampleFlags::ESTIMATED.0 } else { 0 },
        )
    }
}

fn sample_is_finite(sample: &Sample) -> bool {
    [
        sample.position[0],
        sample.position[1],
        sample.pressure,
        sample.tilt[0],
        sample.tilt[1],
        sample.twist,
        sample.distance,
    ]
    .into_iter()
    .all(f32::is_finite)
}

#[derive(Clone, Copy, Debug)]
struct ActiveContact {
    device_id: u64,
    contact: u64,
    last_time_ns: u64,
    last_position: [f32; 2],
    last_tilt: [f32; 2],
    last_twist: f32,
    last_distance: f32,
}

#[derive(Clone, Debug, Default)]
pub struct ContactNormalizer {
    bounds: Option<SurfaceBounds>,
    active: Option<ActiveContact>,
    last_hover_ns: Option<u64>,
}

impl ContactNormalizer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_bounds(bounds: SurfaceBounds) -> Self {
        Self { bounds: Some(bounds), active: None, last_hover_ns: None }
    }

    pub fn set_bounds(&mut self, bounds: Option<SurfaceBounds>) {
        self.bounds = bounds;
    }

    pub fn bounds(&self) -> Option<SurfaceBounds> {
        self.bounds
    }

    pub fn active_contact(&self) -> Option<(u64, u64)> {
        self.active.map(|active| (active.device_id, active.contact))
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn reset(&mut self) {
        self.active = None;
        self.last_hover_ns = None;
    }

    fn sanitize(&self, mut sample: Sample) -> Option<Sample> {
        if !sample_is_finite(&sample) {
            return None;
        }
        if let Some(bounds) = self.bounds && !bounds.contains(sample.position) {
            return None;
        }
        sample.pressure = sample.gated_pressure().clamp(0.0, 1.0);
        sample.tilt = sample.tilt.map(|angle| angle.clamp(-FRAC_PI_2, FRAC_PI_2));
        sample.distance = sample.distance.max(0.0);
        Some(sample)
    }

    pub fn normalize_real_one(&mut self, meta: BatchMeta, sample: Sample) -> Option<ContentBatch> {
        let mut out = None;
        self.normalize_real_into(meta, std::slice::from_ref(&sample), |batch| out = Some(batch));
        out
    }

    pub fn normalize_real(&mut self, meta: BatchMeta, raw: &[Sample]) -> Vec<ContentBatch> {
        let mut out = Vec::new();
        self.normalize_real_into(meta, raw, |batch| out.push(batch));
        out
    }

    pub fn normalize_real_into(&mut self, meta: BatchMeta, raw: &[Sample], mut emit: impl FnMut(ContentBatch)) {
        if raw.is_empty() {
            return;
        }
        let mut run: Option<SampleRun> = None;
        let mut push_sample = |sample: ValidatedSample, emit: &mut dyn FnMut(ContentBatch)| {
            if let Some(current) = &mut run {
                if current.len as usize == SampleRun::CAPACITY {
                    let completed = run.replace(SampleRun::new(sample)).unwrap();
                    emit(ContentBatch::from_validated(&meta, BatchKind::Real, completed));
                } else {
                    current.samples[current.len as usize] = sample;
                    current.len += 1;
                }
            } else {
                run = Some(SampleRun::new(sample));
            }
        };

        let all_hover = raw.iter().all(|sample| sample.phase == PenPhase::Hover);
        if all_hover {
            if self.active.is_some() {
                return;
            }
            for &sample in raw {
                let Some(sample) = self.sanitize(sample) else { continue };
                if self.last_hover_ns.is_some_and(|last| sample.time_ns < last) {
                    continue;
                }
                self.last_hover_ns = Some(sample.time_ns);
                push_sample(ValidatedSample(sample), &mut emit);
            }
            if let Some(completed) = run {
                emit(ContentBatch::from_validated(&meta, BatchKind::Real, completed));
            }
            return;
        }

        let key = (meta.device.id, meta.contact);
        if let Some(active) = self.active && (active.device_id, active.contact) != key {
            return;
        }

        let mut terminated = false;
        for &raw_sample in raw {
            if terminated || raw_sample.phase == PenPhase::Hover {
                continue;
            }
            match raw_sample.phase {
                PenPhase::Down => {
                    if self.active.is_some() {
                        continue;
                    }
                    let Some(sample) = self.sanitize(raw_sample) else { continue };
                    self.active = Some(ActiveContact {
                        device_id: meta.device.id,
                        contact: meta.contact,
                        last_time_ns: sample.time_ns,
                        last_position: sample.position,
                        last_tilt: sample.tilt,
                        last_twist: sample.twist,
                        last_distance: sample.distance,
                    });
                    self.last_hover_ns = None;
                    push_sample(ValidatedSample(sample), &mut emit);
                }
                PenPhase::Move => {
                    let Some(sample) = self.sanitize(raw_sample) else { continue };
                    let Some(active) = &mut self.active else { continue };
                    if sample.time_ns < active.last_time_ns {
                        continue;
                    }
                    active.last_time_ns = sample.time_ns;
                    active.last_position = sample.position;
                    active.last_tilt = sample.tilt;
                    active.last_twist = sample.twist;
                    active.last_distance = sample.distance;
                    push_sample(ValidatedSample(sample), &mut emit);
                }
                PenPhase::Up | PenPhase::Cancel => {
                    let Some(active) = self.active.take() else { continue };
                    let terminal = match self.sanitize(raw_sample) {
                        Some(mut sample) => {
                            sample.time_ns = sample.time_ns.max(active.last_time_ns);
                            sample
                        }
                        None => Sample {
                            position: active.last_position,
                            pressure: 0.0,
                            tilt: active.last_tilt,
                            twist: active.last_twist,
                            distance: active.last_distance,
                            time_ns: raw_sample.time_ns.max(active.last_time_ns),
                            phase: PenPhase::Cancel,
                            estimate: None,
                        },
                    };
                    push_sample(ValidatedSample(terminal), &mut emit);
                    terminated = true;
                }
                PenPhase::Hover => {}
            }
        }

        if let Some(completed) = run {
            emit(ContentBatch::from_validated(&meta, BatchKind::Real, completed));
        }
    }

    pub fn normalize_predicted(&mut self, meta: BatchMeta, raw: &[Sample]) -> Vec<ContentBatch> {
        let mut out = Vec::new();
        self.normalize_predicted_into(meta, raw, |batch| out.push(batch));
        out
    }

    pub fn normalize_predicted_into(&mut self, meta: BatchMeta, raw: &[Sample], mut emit: impl FnMut(ContentBatch)) {
        let Some(active) = self.active else { return };
        if (active.device_id, active.contact) != (meta.device.id, meta.contact) || raw.is_empty() {
            return;
        }
        let mut prev_ns = active.last_time_ns;
        let mut run: Option<SampleRun> = None;
        for &raw_sample in raw {
            if raw_sample.phase != PenPhase::Move || raw_sample.estimate.is_some() {
                continue;
            }
            let Some(sample) = self.sanitize(raw_sample) else { continue };
            if sample.time_ns <= prev_ns {
                continue;
            }
            prev_ns = sample.time_ns;
            let validated = ValidatedSample(sample);
            if let Some(current) = &mut run {
                if current.len as usize == SampleRun::CAPACITY {
                    let completed = run.replace(SampleRun::new(validated)).unwrap();
                    emit(ContentBatch::from_validated(&meta, BatchKind::Predicted, completed));
                } else {
                    current.samples[current.len as usize] = validated;
                    current.len += 1;
                }
            } else {
                run = Some(SampleRun::new(validated));
            }
        }
        if let Some(completed) = run {
            emit(ContentBatch::from_validated(&meta, BatchKind::Predicted, completed));
        }
    }

    pub fn normalize_correction_one(&mut self, meta: BatchMeta, sample: Sample) -> Option<ContentBatch> {
        let mut out = None;
        self.normalize_correction_into(meta, std::slice::from_ref(&sample), |batch| out = Some(batch));
        out
    }

    pub fn normalize_correction(&mut self, meta: BatchMeta, raw: &[Sample]) -> Vec<ContentBatch> {
        let mut out = Vec::new();
        self.normalize_correction_into(meta, raw, |batch| out.push(batch));
        out
    }

    pub fn normalize_correction_into(&mut self, meta: BatchMeta, raw: &[Sample], mut emit: impl FnMut(ContentBatch)) {
        if raw.is_empty() {
            return;
        }
        let mut run: Option<SampleRun> = None;
        for &raw_sample in raw {
            if raw_sample.estimate.is_none() {
                continue;
            }
            let Some(sample) = self.sanitize(raw_sample) else { continue };
            let validated = ValidatedSample(sample);
            if let Some(current) = &mut run {
                if current.len as usize == SampleRun::CAPACITY {
                    let completed = run.replace(SampleRun::new(validated)).unwrap();
                    emit(ContentBatch::from_validated(&meta, BatchKind::Correction, completed));
                } else {
                    current.samples[current.len as usize] = validated;
                    current.len += 1;
                }
            } else {
                run = Some(SampleRun::new(validated));
            }
        }
        if let Some(completed) = run {
            emit(ContentBatch::from_validated(&meta, BatchKind::Correction, completed));
        }
    }

    pub fn cancel_active(&mut self, meta: BatchMeta) -> Option<ContentBatch> {
        let active = self.active?;
        if (active.device_id, active.contact) != (meta.device.id, meta.contact) {
            return None;
        }
        self.active = None;
        let cancel = Sample {
            position: active.last_position,
            pressure: 0.0,
            tilt: active.last_tilt,
            twist: active.last_twist,
            distance: active.last_distance,
            time_ns: meta.received_ns.max(active.last_time_ns),
            phase: PenPhase::Cancel,
            estimate: None,
        };
        Some(ContentBatch::from_validated(&meta, BatchKind::Real, SampleRun::new(ValidatedSample(cancel))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: u64) -> Arc<InputDevice> {
        Arc::new(InputDevice {
            id,
            class: DeviceClass::Pen,
            identity: DeviceIdentity::default(),
            axes: Axes::PRESSURE,
            features: DeviceFeatures(DeviceFeatures::HISTORY.0 | DeviceFeatures::PREDICTION.0),
            buttons: 1,
            tilt_frame: InputDevice::UPRIGHT_TILT,
        })
    }

    fn meta(device: &Arc<InputDevice>, contact: u64, received_ns: u64) -> BatchMeta {
        BatchMeta::new(Arc::clone(device), contact, ToolKind::Pen, SampleFlags::MEASURED_TILT, received_ns)
            .with_view_revision(3)
    }

    fn sample(phase: PenPhase, position: [f32; 2], time_ns: u64) -> Sample {
        Sample { position, pressure: 0.5, tilt: [0.; 2], twist: 0., distance: 0., time_ns, phase, estimate: None }
    }

    #[test]
    fn normalizer_enforces_phase_order_monotonic_time_and_splits_runs_of_eight() {
        let dev = device(1);
        let mut norm = ContactNormalizer::new();
        let batches = norm.normalize_real(
            meta(&dev, 7, 10),
            &[
                sample(PenPhase::Down, [1., 2.], 10),
                sample(PenPhase::Move, [2., 2.], 15),
                sample(PenPhase::Move, [99., 99.], 12),
                sample(PenPhase::Move, [3., 2.], 15),
                sample(PenPhase::Up, [4., 2.], 11),
            ],
        );
        assert_eq!(batches.len(), 1);
        let batch = &batches[0];
        assert_eq!(batch.validate(), Ok(()));
        let times: Vec<_> = batch.samples().iter().map(|s| (s.phase, s.position, s.time_ns, s.pressure)).collect();
        assert_eq!(
            times,
            vec![
                (PenPhase::Down, [1., 2.], 10, 0.5),
                (PenPhase::Move, [2., 2.], 15, 0.5),
                (PenPhase::Move, [3., 2.], 15, 0.5),
                (PenPhase::Up, [4., 2.], 15, 0.0),
            ]
        );
        assert!(!norm.is_active());

        let mut history = vec![sample(PenPhase::Down, [0., 0.], 100)];
        history.extend((1..11u64).map(|step| sample(PenPhase::Move, [step as f32, 0.], 100 + step)));
        let split = norm.normalize_real(meta(&dev, 7, 200), &history);
        assert_eq!((split.len(), split[0].samples().len(), split[1].samples().len()), (2, 8, 3));
        assert_eq!(split[1].last().time_ns, 110);
    }

    #[test]
    fn normalizer_isolates_a_single_active_contact_and_blocks_interleaved_pointers() {
        let dev = device(1);
        let mut norm = ContactNormalizer::new();
        assert!(norm.normalize_real(meta(&dev, 7, 10), &[sample(PenPhase::Move, [5., 5.], 10)]).is_empty());

        let down = norm.normalize_real(meta(&dev, 7, 10), &[sample(PenPhase::Down, [10., 10.], 10)]);
        assert_eq!(down.len(), 1);
        assert_eq!(norm.active_contact(), Some((1, 7)));

        assert!(norm.normalize_real(meta(&dev, 9, 12), &[sample(PenPhase::Down, [500., 500.], 12)]).is_empty());
        assert!(norm.normalize_real(meta(&dev, 9, 13), &[sample(PenPhase::Move, [510., 500.], 13)]).is_empty());
        assert!(norm.normalize_real(meta(&dev, 7, 14), &[sample(PenPhase::Hover, [20., 20.], 14)]).is_empty());
        assert!(norm.normalize_predicted(meta(&dev, 9, 14), &[sample(PenPhase::Move, [520., 500.], 20)]).is_empty());

        let moved = norm.normalize_real(meta(&dev, 7, 15), &[sample(PenPhase::Move, [20., 10.], 15)]);
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].first().position, [20., 10.]);

        let up = norm.normalize_real(meta(&dev, 7, 20), &[sample(PenPhase::Up, [25., 10.], 20)]);
        assert_eq!(up.len(), 1);
        assert!(!norm.is_active());
    }

    #[test]
    fn normalizer_enforces_finite_in_space_bounds_and_safe_cancel_on_corrupted_lift() {
        let dev = device(1);
        let mut norm = ContactNormalizer::with_bounds(SurfaceBounds::from_size(1000.0, 800.0).with_margin(50.0));
        assert!(norm.normalize_real(meta(&dev, 1, 10), &[sample(PenPhase::Down, [f32::NAN, 10.], 10)]).is_empty());
        assert!(norm.normalize_real(meta(&dev, 1, 10), &[sample(PenPhase::Down, [1500., 10.], 10)]).is_empty());

        let batches = norm.normalize_real(
            meta(&dev, 1, 20),
            &[
                sample(PenPhase::Down, [100., 100.], 10),
                sample(PenPhase::Move, [f32::INFINITY, 100.], 12),
                sample(PenPhase::Move, [-200., 100.], 14),
                sample(PenPhase::Move, [120., 110.], 16),
                sample(PenPhase::Up, [f32::NAN, 110.], 15),
            ],
        );
        assert_eq!(batches.len(), 1);
        let emitted = batches[0].samples();
        assert_eq!(emitted.len(), 3);
        assert_eq!(emitted[0].position, [100., 100.]);
        assert_eq!(emitted[1].position, [120., 110.]);
        assert_eq!((emitted[2].phase, emitted[2].position, emitted[2].time_ns), (PenPhase::Cancel, [120., 110.], 16));
        assert!(!norm.is_active());
    }

    #[test]
    fn normalizer_accepts_only_strictly_future_monotonic_predictions_for_active_contact() {
        let dev = device(1);
        let mut norm = ContactNormalizer::new();
        assert!(norm.normalize_predicted(meta(&dev, 1, 10), &[sample(PenPhase::Move, [20., 20.], 20)]).is_empty());

        norm.normalize_real(meta(&dev, 1, 10), &[sample(PenPhase::Down, [10., 10.], 100)]);
        let predicted = norm.normalize_predicted(
            meta(&dev, 1, 100),
            &[
                sample(PenPhase::Move, [11., 10.], 100),
                sample(PenPhase::Move, [12., 10.], 90),
                sample(PenPhase::Move, [13., 10.], 108),
                sample(PenPhase::Move, [14., 10.], 108),
                sample(PenPhase::Move, [15., 10.], 104),
                sample(PenPhase::Up, [16., 10.], 116),
                sample(PenPhase::Move, [17., 10.], 116),
            ],
        );
        assert_eq!(predicted.len(), 1);
        assert_eq!(predicted[0].validate(), Ok(()));
        let times: Vec<_> = predicted[0].samples().iter().map(|s| s.time_ns).collect();
        assert_eq!(times, vec![108, 116]);
        assert_eq!(
            predicted[0].sample_flags(predicted[0].last()),
            SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::MEASURED_TILT.0 | SampleFlags::PREDICTED.0)
        );
    }

    #[test]
    fn normalizer_validates_corrections_and_cancel_active() {
        let dev = device(1);
        let mut norm = ContactNormalizer::new();
        norm.normalize_real(meta(&dev, 1, 10), &[sample(PenPhase::Down, [10., 20.], 50)]);
        let canceled = norm.cancel_active(meta(&dev, 1, 40)).expect("active contact cancels");
        assert_eq!((canceled.first().phase, canceled.first().position, canceled.first().time_ns), (PenPhase::Cancel, [10., 20.], 50));
        assert!(!norm.is_active());

        let token = NonZeroU64::new(7).unwrap();
        let bad = sample(PenPhase::Move, [10., 20.], 50);
        let good = Sample { estimate: Some(Estimate { token, more_expected: false }), ..bad };
        let corrections = norm.normalize_correction(meta(&dev, 1, 60), &[bad, good]);
        assert_eq!(corrections.len(), 1);
        assert_eq!(corrections[0].samples().len(), 1);
        assert_eq!(corrections[0].validate(), Ok(()));
    }

    #[test]
    fn pen_side_keeps_reported_button_across_overlapped_presses_and_releases() {
        let mut held = PressButton::Primary;
        held = PressButton::pen_side(held, false, true, false);
        assert_eq!(held, PressButton::Secondary);
        held = PressButton::pen_side(held, true, true, false);
        assert_eq!(held, PressButton::Secondary);
        held = PressButton::pen_side(held, false, true, false);
        assert_eq!(held, PressButton::Secondary);
        held = PressButton::pen_side(held, false, false, false);
        assert_eq!(held, PressButton::Primary);

        held = PressButton::pen_side(held, true, false, false);
        assert_eq!(held, PressButton::Middle);
        held = PressButton::pen_side(held, true, true, false);
        assert_eq!(held, PressButton::Middle);
        held = PressButton::pen_side(held, true, false, false);
        assert_eq!(held, PressButton::Middle);
        held = PressButton::pen_side(held, false, false, false);
        assert_eq!(held, PressButton::Primary);

        held = PressButton::pen_side(held, false, true, false);
        assert_eq!(held, PressButton::Secondary);
        held = PressButton::pen_side(held, true, true, false);
        assert_eq!(held, PressButton::Secondary);
        held = PressButton::pen_side(held, true, false, false);
        assert_eq!(held, PressButton::Middle);
        held = PressButton::pen_side(held, false, false, false);
        assert_eq!(held, PressButton::Primary);

        held = PressButton::pen_side(held, true, false, false);
        assert_eq!(held, PressButton::Middle);
        held = PressButton::pen_side(held, true, true, false);
        assert_eq!(held, PressButton::Middle);
        held = PressButton::pen_side(held, false, true, false);
        assert_eq!(held, PressButton::Secondary);
        held = PressButton::pen_side(held, false, false, false);
        assert_eq!(held, PressButton::Primary);
    }
}
