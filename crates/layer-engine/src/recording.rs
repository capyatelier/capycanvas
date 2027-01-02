//! Bounded, opt-in capture of raw input and the production predictor's causal log.
//! Input callbacks only append binary records; compression happens on export.
use crate::{PenEvent, PressureCurve, ViewTransform};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use web_time::Instant;

mod schema;
pub use schema::{Contact, ContactTarget, Event, Policy, Sample};

pub const MAX_DURATION_SECS: u64 = 600;
pub const MAX_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_PICTURE_BYTES: usize = 1 << 30;
pub const PICTURE_CHUNK_BYTES: usize = 60 * 1024;
const MAX_RECORD_BYTES: usize = 64 * 1024;
pub const MAGIC: &[u8; 8] = b"CAPYPEN5";
const PEN_ONLY_MAGIC: &[u8; 8] = b"CAPYPEN4";

/// Parked drawings share their window's recorder. Disabled capture needs only
/// an atomic load, with no locking, allocation, clock reads or serialization.
#[derive(Clone)]
pub struct Recording {
    inner: Arc<Mutex<Recorder>>,
    active: Arc<AtomicBool>,
}
impl Default for Recording {
    fn default() -> Self {
        let recorder = Recorder::default();
        Self {
            active: recorder.active.clone(),
            inner: Arc::new(Mutex::new(recorder)),
        }
    }
}
impl Recording {
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }
    pub fn lock(&self) -> std::sync::LockResult<std::sync::MutexGuard<'_, Recorder>> {
        self.inner.lock()
    }
    fn record(&self, f: impl FnOnce(&mut Recorder)) {
        if self.is_active() {
            f(&mut self.inner.lock().unwrap());
        }
    }
    pub fn raw(&self, event: PenEvent, transform: ViewTransform, pressure: PressureCurve) {
        self.record(|r| r.raw(event, transform, pressure));
    }
    pub fn begin(&self, timestamp_ns: u64, policy: Policy, contact: impl FnOnce() -> String) {
        self.record(|r| r.begin(timestamp_ns, policy, contact));
    }
    pub fn event(&self, event: Event) {
        self.record(|r| r.event(event));
    }
    pub fn observe(&self, event: PenEvent) {
        self.record(|r| r.observe(event));
    }
    pub fn query(&self, policy: Policy, now: u32, requested: u32) {
        self.record(|r| r.query(policy, now, requested));
    }
    pub fn ink(&self, ordinal: u32, ink: layer_core::StrokeInk) {
        self.record(|r| r.ink(ordinal, ink));
    }
    pub fn timed_ink(&self, ordinal: u32, silence_micros: u32, entry: Option<layer_core::TimedInkChange>) { self.record(|r| r.timed_ink(ordinal, silence_micros, entry)); }
    pub fn end(&self, cancelled: bool) {
        self.record(|r| r.end(cancelled));
    }
}

/// Append-only schema. Variant order and field order are part of versions 4 and 5.
/// All clocks are monotonic, never wall time. Raw timestamps retain host units
/// converted to ns; delivery_ns is relative to the start of the recording.
#[derive(Debug, Serialize, Deserialize)]
pub enum Record {
    Metadata(String),
    Raw {
        delivery_ns: u64,
        event: PenEvent,
        transform: ViewTransform,
        pressure: layer_core::PressureResponse,
    },
    Begin {
        id: u64,
        timestamp_ns: u64,
        policy: Policy,
    },
    Predictor(Event),
    End {
        cancelled: bool,
        interrupted: bool,
    },
    Footer {
        records: u64,
        duration_ns: u64,
        reason: StopReason,
    },
    Contact(String),
    Picture(Vec<u8>),
    Ink {
        contact: u64,
        ordinal: u32,
        ink: layer_core::StrokeInk,
    },
    TimedInk { contact: u64, ordinal: u32, silence_micros: u32, entry: Option<layer_core::TimedInkChange> },
    InkTip { contact: u64, ordinal: u32, ink: layer_core::StrokeInk, tip: layer_core::StrokeInkTip },
    TimedInkTip { contact: u64, ordinal: u32, silence_micros: u32, entry: layer_core::TimedInkChange, tip: layer_core::StrokeInkTip },
    InkTips { contact: u64, ordinal: u32, ink: layer_core::StrokeInk, tip: layer_core::StrokeInkTip, linked: layer_core::StrokeInkTip },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Manual,
    Duration,
    Size,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RecordingPhase {
    #[default]
    Idle,
    Recording,
    Ready,
}

impl RecordingPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Start stroke recording",
            Self::Recording => "Stop stroke recording",
            Self::Ready => "Save stroke recording",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub header: &'static str,
    pub recording: bool,
    pub ready: bool,
    pub elapsed_seconds: u64,
    pub bytes: usize,
    pub raw_events: u64,
    pub reason: Option<StopReason>,
    pub label: &'static str,
}

#[derive(Default)]
pub struct Recorder {
    active: Arc<AtomicBool>,
    data: Vec<u8>,
    started: Option<Instant>,
    reason: Option<StopReason>,
    duration_ns: u64,
    records: u64,
    raw_events: u64,
    picture: Option<Vec<u8>>,
    estimated_pressure: std::collections::BTreeMap<(u64,u64),PressureCurve>,
    contacts: u64,
    contact_start: Option<u64>,
    query: u64,
}

fn invalid(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

/// Length framing bounds each decode and permits sequential dataset tooling.
pub fn write_record(out: &mut Vec<u8>, record: &Record) {
    let offset = out.len();
    out.extend_from_slice(&[0; 4]);
    bincode::serde::encode_into_std_write(record, out, bincode::config::standard())
        .expect("Vec writes cannot fail");
    let length = (out.len() - offset - 4) as u32;
    out[offset..offset + 4].copy_from_slice(&length.to_le_bytes());
}

/// Read and validate framing, size, footer, and gzip CRC, including empty captures.
pub fn read(mut input: impl Read) -> io::Result<Vec<Record>> {
    let mut magic = [0; 8];
    input.read_exact(&mut magic)?;
    let limit = match &magic {
        PEN_ONLY_MAGIC => MAX_BYTES + 4096,
        MAGIC => MAX_BYTES + 4096 + MAX_PICTURE_BYTES + MAX_PICTURE_BYTES.div_ceil(PICTURE_CHUNK_BYTES) * 16,
        _ => return Err(invalid("unsupported stroke recording version")),
    };
    let mut decoded = Vec::new();
    flate2::read::GzDecoder::new(input)
        .take(limit as u64 + 1)
        .read_to_end(&mut decoded)?;
    if decoded.len() > limit {
        return Err(invalid("stroke recording exceeds size limit"));
    }
    let mut remaining = decoded.as_slice();
    let mut records = Vec::new();
    while !remaining.is_empty() {
        if remaining.len() < 4 {
            return Err(invalid("truncated record length"));
        }
        let len = u32::from_le_bytes(remaining[..4].try_into().unwrap()) as usize;
        remaining = &remaining[4..];
        if len > remaining.len() || len > MAX_RECORD_BYTES {
            return Err(invalid("invalid record length"));
        }
        let (record, used): (Record, usize) = bincode::serde::decode_from_slice(
            &remaining[..len],
            bincode::config::standard().with_limit::<65536>(),
        )
        .map_err(invalid)?;
        if used != len {
            return Err(invalid("trailing record bytes"));
        }
        records.push(record);
        remaining = &remaining[len..];
    }
    match (records.first(), records.last()) {
        (Some(Record::Metadata(_)), Some(Record::Footer { records: count, .. }))
            if *count == records.len() as u64 - 1 =>
        {}
        _ => return Err(invalid("missing metadata/footer or incomplete recording")),
    }
    if records[1..records.len() - 1]
        .iter()
        .any(|r| matches!(r, Record::Metadata(_) | Record::Footer { .. }))
    {
        return Err(invalid("duplicate metadata/footer"));
    }
    Ok(records)
}

pub fn compress(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = MAGIC.to_vec();
    let mut gzip = flate2::write::GzEncoder::new(&mut out, flate2::Compression::fast());
    gzip.write_all(data)?;
    gzip.finish()?;
    Ok(out)
}

impl Recorder {
    pub fn start(&mut self, platform: &str) -> Result<(), &'static str> {
        if self.started.is_some() || self.reason.is_some() {
            return Err("Save the existing stroke recording first");
        }
        let active = self.active.clone();
        *self = Self::default();
        self.active = active;
        self.data = Vec::with_capacity(MAX_BYTES);
        self.started = Some(Instant::now());
        self.active.store(true, Ordering::Relaxed);
        self.append(Record::Metadata(serde_json::json!({"format":"capy-pen-recording", "version":5, "platform":platform, "raw_input":true, "max_duration_seconds":MAX_DURATION_SECS}).to_string()));
        Ok(())
    }
    fn append(&mut self, record: Record) {
        write_record(&mut self.data, &record);
        self.records += 1;
    }
    fn live(&mut self) -> bool {
        if let Some(start) = self.started {
            if start.elapsed().as_secs() >= MAX_DURATION_SECS {
                self.stop(StopReason::Duration);
            } else if self.data.len() >= MAX_BYTES - 4096 {
                self.stop(StopReason::Size);
            }
        }
        self.started.is_some()
    }
    pub fn raw(&mut self, event: PenEvent, transform: ViewTransform, pressure: PressureCurve) {
        if !self.live() {
            return;
        }
        let key = (event.device_id,event.sequence);
        let pressure = if event.flags.contains(crate::SampleFlags::CORRECTION) {
            let original = self.estimated_pressure.get(&key).cloned().unwrap_or(pressure);
            if !event.flags.contains(crate::SampleFlags::ESTIMATED) { self.estimated_pressure.remove(&key); }
            original
        } else {
            if event.flags.contains(crate::SampleFlags::ESTIMATED) {
                if self.estimated_pressure.len() >= 8192 { self.estimated_pressure.pop_first(); }
                self.estimated_pressure.entry(key).or_insert_with(||pressure.clone());
            }
            pressure
        };
        self.append(Record::Raw {
            delivery_ns: self.started.unwrap().elapsed().as_nanos() as u64,
            event,
            transform,
            pressure: pressure.into(),
        });
        self.raw_events += 1;
    }
    pub fn begin(&mut self, timestamp_ns: u64, policy: Policy, contact: impl FnOnce() -> String) {
        if !self.live() {
            return;
        }
        self.end(true);
        self.contacts += 1;
        self.contact_start = Some(timestamp_ns);
        self.query = 0;
        self.append(Record::Begin {
            id: self.contacts,
            timestamp_ns,
            policy,
        });
        self.append(Record::Contact(contact()));
    }
    pub fn picture(&mut self, package: Vec<u8>) {
        if package.len() <= MAX_PICTURE_BYTES && (self.started.is_some() || self.reason.is_some()) {
            self.picture = Some(package);
        }
    }
    pub fn event(&mut self, event: Event) {
        if self.live() && self.contact_start.is_some() {
            self.append(Record::Predictor(event));
        }
    }
    pub fn ink(&mut self, ordinal: u32, ink: layer_core::StrokeInk) {
        if self.live() && self.contact_start.is_some() {
            self.append(if !ink.linked.is_empty() {
                Record::InkTips { contact: self.contacts, ordinal, ink, tip: ink.tip, linked: ink.linked }
            } else if ink.tip.is_empty() {
                Record::Ink { contact: self.contacts, ordinal, ink }
            } else {
                Record::InkTip { contact: self.contacts, ordinal, ink, tip: ink.tip }
            });
        }
    }
    pub fn timed_ink(&mut self, ordinal: u32, silence_micros: u32, entry: Option<layer_core::TimedInkChange>) {
        if self.live() && self.contact_start.is_some() {
            self.append(match entry {
                Some(entry) if !entry.ink.tip.is_empty() => Record::TimedInkTip {
                    contact: self.contacts, ordinal, silence_micros, entry, tip: entry.ink.tip,
                },
                entry => Record::TimedInk { contact: self.contacts, ordinal, silence_micros, entry },
            });
        }
    }
    pub fn observe(&mut self, event: PenEvent) {
        if let Some(start) = self.contact_start {
            self.event(Event::Observe(
                event.timestamp_ns.saturating_sub(start),
                event.pressure,
                event.tool,
                event.flags,
            ));
        }
    }
    pub fn query(&mut self, policy: Policy, now: u32, requested: u32) {
        self.event(Event::Policy(policy));
        self.event(Event::Query(self.query, now, requested));
        self.query += 1;
    }
    pub fn end(&mut self, cancelled: bool) {
        if self.contact_start.take().is_some() {
            self.append(Record::End {
                cancelled,
                interrupted: false,
            });
        }
    }
    pub fn stop(&mut self, reason: StopReason) {
        let Some(start) = self.started.take() else {
            return;
        };
        self.active.store(false, Ordering::Relaxed);
        self.duration_ns = start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        let reason = if self.duration_ns >= MAX_DURATION_SECS * 1_000_000_000 {
            self.duration_ns = MAX_DURATION_SECS * 1_000_000_000;
            StopReason::Duration
        } else {
            reason
        };
        if self.contact_start.take().is_some() {
            self.append(Record::End {
                cancelled: false,
                interrupted: true,
            });
        }
        self.reason = Some(reason);
    }
    pub fn time_remaining(&mut self) -> Option<std::time::Duration> {
        self.live();
        self.started.map(|start| std::time::Duration::from_secs(MAX_DURATION_SECS).saturating_sub(start.elapsed()))
    }

    pub fn phase(&mut self) -> RecordingPhase {
        if self.live() { RecordingPhase::Recording }
        else if self.reason.is_some() { RecordingPhase::Ready }
        else { RecordingPhase::Idle }
    }

    pub fn status(&mut self) -> Status {
        let phase = self.phase();
        Status {
            header: std::str::from_utf8(MAGIC).unwrap(),
            recording: self.started.is_some(),
            ready: self.reason.is_some(),
            elapsed_seconds: self
                .started
                .map_or(self.duration_ns / 1_000_000_000, |s| s.elapsed().as_secs()),
            bytes: self.data.len(),
            raw_events: self.raw_events,
            reason: self.reason,
            label: phase.label(),
        }
    }
    /// Retained until successful delivery; cancelling a chooser never loses data.
    pub fn snapshot(&self) -> io::Result<Vec<u8>> {
        let Some(reason) = self.reason else {
            return Err(invalid("stop recording before export"));
        };
        let metadata = 4 + u32::from_le_bytes(self.data[..4].try_into().unwrap()) as usize;
        let picture = self.picture.as_deref().unwrap_or_default();
        let mut stream = Vec::with_capacity(self.data.len() + picture.len() + picture.len().div_ceil(PICTURE_CHUNK_BYTES) * 16 + 64);
        stream.extend_from_slice(&self.data[..metadata]);
        let mut records = self.records;
        for chunk in picture.chunks(PICTURE_CHUNK_BYTES) {
            write_record(&mut stream, &Record::Picture(chunk.to_vec()));
            records += 1;
        }
        stream.extend_from_slice(&self.data[metadata..]);
        write_record(&mut stream, &Record::Footer { records, duration_ns: self.duration_ns, reason });
        Ok(stream)
    }
    pub fn bytes(&self) -> io::Result<Vec<u8>> {
        compress(&self.snapshot()?)
    }
    pub fn saved(&mut self) {
        if self.reason.is_some() {
            let active = self.active.clone();
            *self = Self::default();
            self.active = active;
        }
    }
}

#[cfg(test)]
mod tests;
