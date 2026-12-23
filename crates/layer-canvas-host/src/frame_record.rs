use layer_core::StrokeId;
use layer_render::InkFrame;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub const LATENCY_TRACE_LIMIT: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Pending,
    Presented,
    Failed,
    Discarded,
    Settled,
    #[cfg(any(test, feature = "bench"))]
    Unpainted {
        from_ns: u64,
    },
}

#[cfg(any(test, feature = "bench"))]
impl Status {
    fn submitted(self) -> bool {
        !matches!(self, Self::Settled | Self::Unpainted { .. })
    }
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    None,
    Inferred,
    Confirmed,
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ShownSource {
    #[default]
    GpuDone,
    Presented,
    Wayland,
    DxgiInferred,
}

#[cfg(any(test, feature = "bench"))]
impl ShownSource {
    pub fn from_code(code: u8) -> Self {
        [
            Self::GpuDone,
            Self::Presented,
            Self::Wayland,
            Self::DxgiInferred,
        ]
        .get(usize::from(code))
        .copied()
        .unwrap_or_default()
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::GpuDone => "gpu_done",
            Self::Presented => "presented",
            Self::Wayland => "wayland",
            Self::DxgiInferred => "dxgi_inferred",
        }
    }
    pub fn confirms_each_present(self) -> bool {
        matches!(self, Self::Presented | Self::Wayland)
    }

    pub(crate) fn shown(self) -> Shown {
        match self {
            Self::GpuDone => Shown::None,
            Self::Presented | Self::Wayland => Shown::Confirmed,
            Self::DxgiInferred => Shown::Inferred,
        }
    }
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum GpuTime {
    #[default]
    Unmeasured,
    Pending,
    Measured(f64),
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameCpu {
    frame: u64,
    owner_ms: f64,
    engine_ms: f64,
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhaseSample {
    pub submission: u64,
    pub phase: usize,
    pub elapsed_ns: u64,
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BenchFlags {
    pub detail: bool,
    pub profile: bool,
}

#[derive(Clone, Copy, Debug)]
struct Present {
    #[cfg(any(test, feature = "bench"))]
    frame: u64,
    status: Status,
    ink: InkFrame,
    #[cfg(any(test, feature = "bench"))]
    submit_ns: u64,
    handoff_ns: u64,
    #[cfg(any(test, feature = "bench"))]
    gpu_done_ns: u64,
    #[cfg(any(test, feature = "bench"))]
    shown_ns: u64,
    #[cfg(any(test, feature = "bench"))]
    shown: Shown,
    #[cfg(any(test, feature = "bench"))]
    work: Option<layer_render_wgpu::WorkCounters>,
    #[cfg(any(test, feature = "bench"))]
    render_ms: Option<f64>,
    #[cfg(any(test, feature = "bench"))]
    gpu: GpuTime,
    #[cfg(any(test, feature = "bench"))]
    submission: Option<u64>,
}

struct Input {
    sequence: u64,
    sample_ns: u64,
    arrival_ns: u64,
    phase: u32,
}

struct Records {
    next_id: u64,
    first_id: u64,
    presents: Vec<Present>,
    present_limit: usize,
    inputs: Vec<Input>,
    input_limit: usize,
    overflow: bool,
    #[cfg(any(test, feature = "bench"))]
    run: u32,
    #[cfg(any(test, feature = "bench"))]
    repeat: u32,
    #[cfg(any(test, feature = "bench"))]
    flags: BenchFlags,
    #[cfg(any(test, feature = "bench"))]
    frames: Vec<FrameCpu>,
    #[cfg(any(test, feature = "bench"))]
    phases: Vec<(u64, usize, u64)>,
    #[cfg(any(test, feature = "bench"))]
    work_baseline: Option<layer_render_wgpu::WorkCounters>,
}

impl Records {
    fn present(&mut self, id: u64) -> Option<&mut Present> {
        let index = usize::try_from(id.checked_sub(self.first_id)?).ok()?;
        self.presents.get_mut(index)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresentTicket {
    pub id: u64,
    pub detail: bool,
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BenchDrain {
    pub frames_csv: String,
    pub complete: bool,
    pub overflow: bool,
}

pub struct FrameRecorder {
    records: Mutex<Records>,
}

impl FrameRecorder {
    fn with_limits(present_limit: usize, input_limit: usize) -> Self {
        Self {
            records: Mutex::new(Records {
                next_id: 1,
                first_id: 1,
                presents: Vec::with_capacity(present_limit),
                present_limit,
                inputs: Vec::with_capacity(input_limit),
                input_limit,
                overflow: false,
                #[cfg(any(test, feature = "bench"))]
                run: 0,
                #[cfg(any(test, feature = "bench"))]
                repeat: 0,
                #[cfg(any(test, feature = "bench"))]
                flags: BenchFlags::default(),
                #[cfg(any(test, feature = "bench"))]
                frames: Vec::new(),
                #[cfg(any(test, feature = "bench"))]
                phases: Vec::new(),
                #[cfg(any(test, feature = "bench"))]
                work_baseline: None,
            }),
        }
    }

    pub fn latency_trace() -> Self {
        Self::with_limits(LATENCY_TRACE_LIMIT, LATENCY_TRACE_LIMIT)
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn idle() -> Self {
        Self::with_limits(0, 0)
    }

    pub fn observing(&self) -> bool {
        self.records().present_limit != 0
    }

    fn records(&self) -> std::sync::MutexGuard<'_, Records> {
        self.records.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn record_input(&self, sequence: u64, sample_ns: u64, arrival_ns: u64, phase: u32) {
        let mut records = self.records();
        if records.inputs.len() == records.input_limit {
            records.overflow |= records.input_limit != 0;
            return;
        }
        records.inputs.push(Input {
            sequence,
            sample_ns,
            arrival_ns,
            phase,
        });
    }

    pub fn begin(&self, at: (u64, u64), ink: InkFrame) -> Option<PresentTicket> {
        self.push(at, ink, Status::Pending)
    }

    pub fn settled(&self, stroke: StrokeId, at: (u64, u64)) {
        let ink = InkFrame {
            final_stroke: Some(stroke),
            ..InkFrame::default()
        };
        self.push(at, ink, Status::Settled);
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn unpainted(&self, from_ns: u64, tail: layer_render::InkMark, at: (u64, u64)) {
        let ink = InkFrame {
            mark: Some(tail),
            ..InkFrame::default()
        };
        self.push(at, ink, Status::Unpainted { from_ns });
    }

    fn push(
        &self,
        #[cfg_attr(not(any(test, feature = "bench")), allow(unused))] (frame, submit_ns): (
            u64,
            u64,
        ),
        ink: InkFrame,
        status: Status,
    ) -> Option<PresentTicket> {
        let mut records = self.records();
        if records.presents.len() == records.present_limit {
            records.overflow |= records.present_limit != 0;
            return None;
        }
        let id = records.next_id;
        records.next_id += 1;
        records.presents.push(Present {
            #[cfg(any(test, feature = "bench"))]
            frame,
            status,
            ink,
            #[cfg(any(test, feature = "bench"))]
            submit_ns,
            handoff_ns: 0,
            #[cfg(any(test, feature = "bench"))]
            gpu_done_ns: 0,
            #[cfg(any(test, feature = "bench"))]
            shown_ns: 0,
            #[cfg(any(test, feature = "bench"))]
            shown: Shown::None,
            #[cfg(any(test, feature = "bench"))]
            work: None,
            #[cfg(any(test, feature = "bench"))]
            render_ms: None,
            #[cfg(any(test, feature = "bench"))]
            gpu: GpuTime::Unmeasured,
            #[cfg(any(test, feature = "bench"))]
            submission: None,
        });
        #[cfg(any(test, feature = "bench"))]
        let detail = records.flags.detail;
        #[cfg(not(any(test, feature = "bench")))]
        let detail = false;
        Some(PresentTicket { id, detail })
    }

    pub fn handed(&self, id: u64, presented: bool, handoff_ns: u64) {
        if let Some(present) = self.records().present(id) {
            present.handoff_ns = handoff_ns;
            present.status = match present.status {
                Status::Pending if presented => Status::Presented,
                Status::Pending => Status::Failed,
                status => status,
            };
        }
    }

    pub fn discarded(&self, id: u64) {
        if let Some(present) = self.records().present(id) {
            present.status = Status::Discarded;
        }
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn done(&self, id: u64, done_ns: u64) {
        if let Some(present) = self
            .records()
            .present(id)
            .filter(|present| present.gpu_done_ns == 0)
        {
            present.gpu_done_ns = done_ns;
        }
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn shown(&self, id: u64, shown_ns: u64, shown: Shown) {
        if let Some(present) = self.records().present(id) {
            (present.shown_ns, present.shown) = (shown_ns, shown);
        }
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn work(&self, id: u64, counters: layer_render_wgpu::WorkCounters, submission: u64) {
        if let Some(present) = self.records().present(id) {
            (present.work, present.submission) = (Some(counters), Some(submission));
        }
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn work_before(&self, counters: impl FnOnce() -> layer_render_wgpu::WorkCounters) {
        let mut records = self.records();
        if records.flags.detail
            && records.present_limit != 0
            && records.presents.is_empty()
            && records.work_baseline.is_none()
        {
            records.work_baseline = Some(counters());
        }
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn render_cpu(&self, id: u64, render_ms: Option<f64>, gpu_pending: bool) {
        if let Some(present) = self.records().present(id) {
            present.render_ms = render_ms;
            if gpu_pending {
                present.gpu = GpuTime::Pending;
            }
        }
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn gpu(&self, id: u64, gpu_ms: Option<f64>) {
        if let Some(present) = self.records().present(id) {
            present.gpu = gpu_ms.map_or(GpuTime::Unmeasured, GpuTime::Measured);
        }
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn frame_cpu(&self, frame: u64, owner_ms: f64, engine_ms: f64) {
        let mut records = self.records();
        if records
            .frames
            .last()
            .is_some_and(|last| last.frame >= frame)
        {
            return;
        }
        if records.frames.len() == records.present_limit {
            records.overflow |= records.present_limit != 0;
        } else {
            records.frames.push(FrameCpu {
                frame,
                owner_ms,
                engine_ms,
            });
        }
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn phases(&self, samples: &[PhaseSample]) {
        let mut records = self.records();
        if records.flags.profile {
            let room = records
                .present_limit
                .saturating_mul(PHASE_SLOTS)
                .saturating_sub(records.phases.len());
            records.overflow |= samples.len() > room;
            let samples = samples
                .iter()
                .take(room)
                .map(|sample| (sample.submission, sample.phase, sample.elapsed_ns));
            records.phases.extend(samples);
        }
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn flags(&self) -> BenchFlags {
        let records = self.records();
        if records.present_limit == 0 {
            BenchFlags::default()
        } else {
            records.flags
        }
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn arm(&self, run: u32, repeat: u32, capacity: usize, flags: BenchFlags) {
        let mut records = self.records();
        let records = &mut *records;
        records.first_id = records.next_id;
        records.presents = Vec::with_capacity(capacity);
        records.frames = Vec::with_capacity(capacity);
        records.phases = Vec::new();
        records.work_baseline = None;
        records.present_limit = capacity;
        records.overflow = false;
        (records.run, records.repeat, records.flags) = (run, repeat, flags);
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn complete(&self, shown: ShownSource) -> bool {
        self.records()
            .presents
            .iter()
            .all(|present| present.resolved(shown))
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn drain(&self, shown: ShownSource) -> BenchDrain {
        let (first_id, run, repeat, overflow, mut presents, frames, mut phases, baseline) = {
            let mut records = self.records();
            let records = &mut *records;
            let first_id = std::mem::replace(&mut records.first_id, records.next_id);
            records.present_limit = 0;
            (
                first_id,
                records.run,
                records.repeat,
                std::mem::take(&mut records.overflow),
                std::mem::take(&mut records.presents),
                std::mem::take(&mut records.frames),
                std::mem::take(&mut records.phases),
                records.work_baseline.take(),
            )
        };
        phases.sort_by_key(|&(submission, _, _)| submission);
        publish_once(&mut presents);
        let mut frames_csv = String::new();
        let (mut previous_work, mut phase_cursor, mut frame_cursor) = (baseline, 0, 0);
        for (index, present) in presents.iter().enumerate() {
            let charged = if !present.status.submitted() {
                &[][..]
            } else {
                let waiting = &frames[frame_cursor..];
                &waiting[..waiting.partition_point(|cpu| cpu.frame <= present.frame)]
            };
            frame_cursor += charged.len();
            let cpu = charged.iter().copied().reduce(|sum, cpu| FrameCpu {
                frame: cpu.frame,
                owner_ms: sum.owner_ms + cpu.owner_ms,
                engine_ms: sum.engine_ms + cpu.engine_ms,
            });
            let covered = present.submission.map_or(phase_cursor, |submission| {
                phase_cursor
                    + phases[phase_cursor..].partition_point(|&(of, _, _)| of <= submission)
            });
            let cell = phase_cell(
                phases[phase_cursor..covered]
                    .iter()
                    .map(|&(_, phase, ns)| (phase, ns)),
            );
            phase_cursor = covered;
            write_bench_row(
                &mut frames_csv,
                (run, repeat, first_id + index as u64),
                present,
                (cpu, cell, previous_work),
                present.status == Status::Presented
                    && present.shown == Shown::None
                    && shown.confirms_each_present(),
            );
            previous_work = present.work.or(previous_work);
        }
        BenchDrain {
            complete: presents.iter().all(|present| present.resolved(shown)),
            frames_csv,
            overflow,
        }
    }

    pub fn dump(&self, dir: &Path, prefix: &str) -> Result<(), String> {
        let records = self.records();
        let presented: Vec<&Present> = records
            .presents
            .iter()
            .filter(|present| present.status == Status::Presented)
            .collect();
        write_csv(
            &dir.join(format!("{prefix}-input.csv")),
            "sequence,sample_ns,arrival_ns,phase",
            records.inputs.iter().map(|input| {
                format!(
                    "{},{},{},{}",
                    input.sequence, input.sample_ns, input.arrival_ns, input.phase
                )
            }),
        )?;
        write_csv(
            &dir.join(format!("{prefix}-consumed.csv")),
            "sequence,frame",
            consumed(&records.inputs, &presented)
                .into_iter()
                .map(|(sequence, frame)| format!("{sequence},{frame}")),
        )?;
        for (name, index) in [("frames", "frame"), ("presentations", "presentation")] {
            write_csv(
                &dir.join(format!("{prefix}-{name}.csv")),
                &format!("{index},{WINDOWS_FRAME_COLUMNS}"),
                presented.iter().enumerate().map(|(index, present)| {
                    format!(
                        "{},0,0,0,{},{},0,0,0,0,0,0,0,0,0,0,0,0",
                        index + 1,
                        present.handoff_ns,
                        index + 1
                    )
                }),
            )?;
        }
        let mut status =
            File::create(dir.join(format!("{prefix}-status.json"))).map_err(|e| e.to_string())?;
        write!(
            status,
            "{{\"overflow\":{},\"predicted_points\":0}}",
            records.overflow
        )
        .map_err(|e| e.to_string())
    }
}

const WINDOWS_FRAME_COLUMNS: &str = "acquire_start_ns,acquired_ns,render_start_ns,render_end_ns,last_present,displayed_present,present_refresh,sync_refresh,sync_qpc,stats_error,drained_ns,pacing_ns,acquisition_ns,prepared_ns,composed_ns,submitted_ns,presented_ns";

fn consumed(inputs: &[Input], presented: &[&Present]) -> Vec<(u64, usize)> {
    let samples: Vec<&Input> = inputs
        .iter()
        .filter(|input| matches!(input.phase, 1 | 2))
        .collect();
    let mut contacts = samples.chunk_by(|_, later| later.phase != 1).peekable();
    let (mut first_shown, mut consumed) = (0, Vec::new());
    while let Some(contact) = contacts.next() {
        let next_down_ns = contacts.peek().map_or(u64::MAX, |next| next[0].sample_ns);
        for input in contact {
            while presented.get(first_shown).is_some_and(|present| {
                present
                    .ink
                    .mark
                    .is_none_or(|ink| ink.through_ns < input.sample_ns)
            }) {
                first_shown += 1;
            }
            if presented.get(first_shown).is_some_and(|present| {
                present
                    .ink
                    .mark
                    .is_some_and(|ink| ink.through_ns < next_down_ns)
            }) {
                consumed.push((input.sequence, first_shown + 1));
            }
        }
    }
    consumed
}

fn write_csv(path: &Path, header: &str, rows: impl Iterator<Item = String>) -> Result<(), String> {
    let mut out = BufWriter::new(File::create(path).map_err(|e| e.to_string())?);
    writeln!(out, "{header}").map_err(|e| e.to_string())?;
    for row in rows {
        writeln!(out, "{row}").map_err(|e| e.to_string())?;
    }
    out.flush().map_err(|e| e.to_string())
}

#[cfg(any(test, feature = "bench"))]
fn publish_once(presents: &mut [Present]) {
    let (mut carried, mut settled) = (InkFrame::default(), None);
    for (index, present) in presents.iter_mut().enumerate() {
        if present.status == Status::Presented {
            present.ink = carried.composed(present.ink);
            (carried, settled) = (InkFrame::default(), None);
        } else if !matches!(present.status, Status::Unpainted { .. }) {
            let pending = present.ink.take_presented();
            if present.status == Status::Settled {
                settled = Some((index, pending.final_stroke));
            }
            carried = carried.composed(pending);
        }
    }
    if let Some((index, stroke)) = settled {
        presents[index].ink.final_stroke = stroke;
    }
}

#[cfg(any(test, feature = "bench"))]
impl Present {
    fn resolved(&self, shown: ShownSource) -> bool {
        !self.status.submitted()
            || self.status != Status::Pending
                && self.gpu_done_ns != 0
                && self.gpu != GpuTime::Pending
                && (self.status != Status::Presented
                    || self.shown != Shown::None
                    || !shown.confirms_each_present())
    }
}

#[cfg(any(test, feature = "bench"))]
const PHASE_SLOTS: usize = 64;

#[cfg(any(test, feature = "bench"))]
fn phase_cell(samples: impl Iterator<Item = (usize, u64)>) -> String {
    use std::fmt::Write as _;
    let mut totals = [0u64; layer_render_wgpu::GPU_PHASES];
    for (phase, ns) in samples {
        if let Some(total) = totals.get_mut(phase) {
            *total += ns;
        }
    }
    let mut cell = String::new();
    for (phase, ns) in totals.iter().enumerate().filter(|(_, ns)| **ns != 0) {
        let separator = if cell.is_empty() { "" } else { ";" };
        let _ = write!(
            cell,
            "{separator}{}={:.3}",
            layer_render_wgpu::gpu_phase_name(phase),
            *ns as f64 / 1e6
        );
    }
    cell
}

#[cfg(any(test, feature = "bench"))]
pub const BENCH_FRAMES_HEADER: &str = "run,repeat,present_id,frame,status,stroke,ink_through_ns,submit_ns,handoff_ns,gpu_done_ns,shown_ns,shown_status,owner_ms,engine_ms,render_cpu_ms,gpu_ms,phases,dabs,paint_pages,preview_pages,composited_px,passes,tile_misses,resident_pages,canvas_update,final_stroke,ink_from_ns\n";

#[cfg(any(test, feature = "bench"))]
fn write_bench_row(
    out: &mut String,
    (run, repeat, present_id): (u32, u32, u64),
    present: &Present,
    (cpu, phases, previous): (
        Option<FrameCpu>,
        String,
        Option<layer_render_wgpu::WorkCounters>,
    ),
    shown_missing: bool,
) {
    use std::fmt::Write as _;
    let status = match present.status {
        Status::Presented => "presented",
        Status::Discarded => "discarded",
        Status::Settled => "settled",
        Status::Unpainted { .. } => "unpainted",
        Status::Pending | Status::Failed => "failed",
    };
    let shown = match present.shown {
        Shown::Confirmed => "confirmed",
        Shown::Inferred => "inferred",
        Shown::None if shown_missing => "missing",
        Shown::None => "none",
    };
    let known = |ns: u64| {
        if ns == 0 {
            String::new()
        } else {
            ns.to_string()
        }
    };
    let ms = |ms: Option<f64>| ms.map_or(String::new(), |ms| format!("{ms:.3}"));
    let ink = present.ink.mark.unwrap_or_default();
    let owner = cpu.map(|cpu| cpu.owner_ms);
    let engine = cpu.map(|cpu| cpu.engine_ms);
    let gpu = match present.gpu {
        GpuTime::Measured(ms) => Some(ms),
        GpuTime::Unmeasured | GpuTime::Pending => None,
    };
    let _ = write!(
        out,
        "{run},{repeat},{present_id},{},{status},{},{},{},{},{},{},{shown},{},{},{},{},{phases},",
        present.frame,
        ink.stroke.0,
        ink.through_ns,
        present.submit_ns,
        known(present.handoff_ns),
        known(present.gpu_done_ns),
        known(present.shown_ns),
        ms(owner),
        ms(engine),
        ms(present.render_ms),
        ms(gpu),
    );
    let flags = (
        u8::from(present.ink.canvas_update),
        present
            .ink
            .final_stroke
            .map_or(String::new(), |stroke| stroke.0.to_string()),
        match present.status {
            Status::Unpainted { from_ns } => from_ns.to_string(),
            _ => String::new(),
        },
    );
    let Some(now) = present.work else {
        let _ = writeln!(out, ",,,,,,,{},{},{}", flags.0, flags.1, flags.2);
        return;
    };
    let delta = |cumulative: fn(&layer_render_wgpu::WorkCounters) -> u64| {
        previous.map_or(String::new(), |before| {
            cumulative(&now)
                .saturating_sub(cumulative(&before))
                .to_string()
        })
    };
    let _ = writeln!(
        out,
        "{},{},{},{},{},{},{},{},{},{}",
        delta(|c| c.dabs),
        now.paint_pages,
        now.preview_pages,
        delta(|c| c.composited_pixels),
        delta(|c| c.passes),
        delta(|c| c.tile_misses),
        now.resident_pages,
        flags.0,
        flags.1,
        flags.2
    );
}

#[derive(Default)]
pub struct RecorderSlot {
    active: AtomicBool,
    recorder: Mutex<Option<Arc<FrameRecorder>>>,
}

impl RecorderSlot {
    pub fn set(&self, recorder: Option<Arc<FrameRecorder>>) {
        let active = recorder.is_some();
        *self.recorder.lock().unwrap_or_else(|e| e.into_inner()) = recorder;
        self.active.store(active, Ordering::Release);
    }

    pub fn with<T>(&self, record: impl FnOnce(&FrameRecorder) -> T) -> Option<T> {
        if !self.active.load(Ordering::Acquire) {
            return None;
        }
        self.recorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_deref()
            .map(record)
    }
}

#[cfg(test)]
mod tests;
