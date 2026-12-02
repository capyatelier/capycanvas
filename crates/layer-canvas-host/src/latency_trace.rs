use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const LIMIT: usize = 65_536;

struct InputRecord {
    sequence: u64,
    sample_ns: u64,
    arrival_ns: u64,
    phase: u32,
}

struct ConsumedRecord {
    sequence: u64,
    frame: u64,
}

struct FrameRecord {
    number: u64,
    render_end_ns: u64,
}

struct TraceData {
    inputs: Vec<InputRecord>,
    consumed: Vec<ConsumedRecord>,
    frames: Vec<FrameRecord>,
    presentations: Vec<FrameRecord>,
    frame_number: u64,
    input_overflow: bool,
    consume_overflow: bool,
    frame_overflow: bool,
    presentation_overflow: bool,
}

pub struct LatencyTrace {
    data: Mutex<TraceData>,
}

impl LatencyTrace {
    pub fn new() -> Self {
        Self {
            data: Mutex::new(TraceData {
                inputs: Vec::with_capacity(LIMIT),
                consumed: Vec::with_capacity(LIMIT),
                frames: Vec::with_capacity(LIMIT),
                presentations: Vec::with_capacity(LIMIT),
                frame_number: 0,
                input_overflow: false,
                consume_overflow: false,
                frame_overflow: false,
                presentation_overflow: false,
            }),
        }
    }

    pub fn record_input(&self, sequence: u64, sample_ns: u64, arrival_ns: u64, phase: u32) {
        let mut guard = self.data.lock().unwrap_or_else(|e| e.into_inner());
        if guard.inputs.len() == LIMIT {
            guard.input_overflow = true;
            return;
        }
        guard.inputs.push(InputRecord {
            sequence,
            sample_ns,
            arrival_ns,
            phase,
        });
    }

    pub fn record_consumed(&self, sequences: &[u64]) {
        if sequences.is_empty() {
            return;
        }
        let mut guard = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let target_frame = guard.frame_number + 1;
        for &sequence in sequences {
            if guard.consumed.len() == LIMIT {
                guard.consume_overflow = true;
                return;
            }
            guard.consumed.push(ConsumedRecord {
                sequence,
                frame: target_frame,
            });
        }
    }

    pub fn record_present(&self, render_end_ns: u64) {
        let mut guard = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let next_pres = guard.presentations.len() as u64 + 1;
        if guard.presentations.len() == LIMIT {
            guard.presentation_overflow = true;
        } else {
            guard.presentations.push(FrameRecord {
                number: next_pres,
                render_end_ns,
            });
        }
        let Some(last_consumed) = guard.consumed.last() else {
            return;
        };
        let last_index = last_consumed.frame.saturating_sub(1) as usize;
        if last_index < guard.frames.len()
            && render_end_ns > guard.frames[last_index].render_end_ns.saturating_add(500_000_000)
        {
            return;
        }
        guard.frame_number += 1;
        let number = guard.frame_number;
        if guard.frames.len() == LIMIT {
            guard.frame_overflow = true;
            return;
        }
        guard.frames.push(FrameRecord {
            number,
            render_end_ns,
        });
    }

    pub fn dump(&self, dir: &Path, prefix: &str) -> Result<(), String> {
        let guard = self.data.lock().unwrap_or_else(|e| e.into_inner());
        write_input_csv(&dir.join(format!("{prefix}-input.csv")), &guard.inputs)?;
        write_consumed_csv(&dir.join(format!("{prefix}-consumed.csv")), &guard.consumed)?;
        write_frames_csv(
            &dir.join(format!("{prefix}-frames.csv")),
            "frame",
            &guard.frames,
        )?;
        write_frames_csv(
            &dir.join(format!("{prefix}-presentations.csv")),
            "presentation",
            &guard.presentations,
        )?;
        let overflow = guard.input_overflow
            || guard.consume_overflow
            || guard.frame_overflow
            || guard.presentation_overflow;
        let status_path = dir.join(format!("{prefix}-status.json"));
        let mut status = File::create(&status_path).map_err(|e| e.to_string())?;
        write!(
            status,
            "{{\"overflow\":{},\"predicted_points\":0}}",
            if overflow { "true" } else { "false" }
        )
        .map_err(|e| e.to_string())
    }
}

impl Default for LatencyTrace {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Default)]
pub struct LatencyTraceSlot {
    active: AtomicBool,
    trace: Mutex<Option<Arc<LatencyTrace>>>,
}

impl LatencyTraceSlot {
    pub fn set(&self, trace: Option<Arc<LatencyTrace>>) {
        let is_some = trace.is_some();
        *self.trace.lock().unwrap_or_else(|e| e.into_inner()) = trace;
        self.active.store(is_some, Ordering::Release);
    }

    pub fn record_present(&self, render_end_ns: u64) {
        if !self.active.load(Ordering::Acquire) {
            return;
        }
        if let Some(trace) = self.trace.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            trace.record_present(render_end_ns);
        }
    }
}

fn write_input_csv(path: &Path, rows: &[InputRecord]) -> Result<(), String> {
    let mut out = BufWriter::new(File::create(path).map_err(|e| e.to_string())?);
    writeln!(out, "sequence,sample_ns,arrival_ns,phase").map_err(|e| e.to_string())?;
    for row in rows {
        writeln!(
            out,
            "{},{},{},{}",
            row.sequence, row.sample_ns, row.arrival_ns, row.phase
        )
        .map_err(|e| e.to_string())?;
    }
    out.flush().map_err(|e| e.to_string())
}

fn write_consumed_csv(path: &Path, rows: &[ConsumedRecord]) -> Result<(), String> {
    let mut out = BufWriter::new(File::create(path).map_err(|e| e.to_string())?);
    writeln!(out, "sequence,frame").map_err(|e| e.to_string())?;
    for row in rows {
        writeln!(out, "{},{}", row.sequence, row.frame).map_err(|e| e.to_string())?;
    }
    out.flush().map_err(|e| e.to_string())
}

fn write_frames_csv(path: &Path, index: &str, rows: &[FrameRecord]) -> Result<(), String> {
    let mut out = BufWriter::new(File::create(path).map_err(|e| e.to_string())?);
    writeln!(
        out,
        "{index},acquire_start_ns,acquired_ns,render_start_ns,render_end_ns,last_present,displayed_present,present_refresh,sync_refresh,sync_qpc,stats_error,drained_ns,pacing_ns,acquisition_ns,prepared_ns,composed_ns,submitted_ns,presented_ns"
    )
    .map_err(|e| e.to_string())?;
    for row in rows {
        writeln!(
            out,
            "{},0,0,0,{},{},0,0,0,0,0,0,0,0,0,0,0,0",
            row.number, row.render_end_ns, row.number
        )
        .map_err(|e| e.to_string())?;
    }
    out.flush().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latency_trace_dumps_windows_bench_csv_schema() {
        let dir = std::env::temp_dir().join(format!("capy-latency-trace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let trace = LatencyTrace::new();
        trace.record_input(10, 1_000_000, 1_050_000, 1);
        trace.record_input(11, 2_000_000, 2_050_000, 2);
        trace.record_consumed(&[10, 11]);
        trace.record_present(3_000_000);
        trace.dump(&dir, "latency-42-99").unwrap();

        let input = std::fs::read_to_string(dir.join("latency-42-99-input.csv")).unwrap();
        let consumed = std::fs::read_to_string(dir.join("latency-42-99-consumed.csv")).unwrap();
        let frames = std::fs::read_to_string(dir.join("latency-42-99-frames.csv")).unwrap();
        let presentations =
            std::fs::read_to_string(dir.join("latency-42-99-presentations.csv")).unwrap();
        let status = std::fs::read_to_string(dir.join("latency-42-99-status.json")).unwrap();

        assert!(input.contains("10,1000000,1050000,1"));
        assert!(input.contains("11,2000000,2050000,2"));
        assert!(consumed.contains("10,1"));
        assert!(consumed.contains("11,1"));
        assert!(frames.contains("1,0,0,0,3000000,1,"));
        assert!(presentations.contains("1,0,0,0,3000000,1,"));
        assert_eq!(status, r#"{"overflow":false,"predicted_points":0}"#);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
