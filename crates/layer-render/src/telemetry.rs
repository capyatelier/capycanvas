//! Bounded, nonblocking renderer observations. Times are not display latency.
use std::sync::atomic::{AtomicU64, Ordering};

pub struct PresentationRate {
    timestamps: [AtomicU64; 1024],
    next: AtomicU64,
    latest: AtomicU64,
}
impl Default for PresentationRate {
    fn default() -> Self {
        Self {
            timestamps: std::array::from_fn(|_| AtomicU64::new(0)),
            next: AtomicU64::new(0),
            latest: AtomicU64::new(0),
        }
    }
}
impl PresentationRate {
    pub fn observe(&self, timestamp_ns: u64) {
        if timestamp_ns == 0 { return; }
        self.latest.fetch_max(timestamp_ns, Ordering::Relaxed);
        let index = self.next.fetch_add(1, Ordering::Relaxed) as usize % self.timestamps.len();
        self.timestamps[index].store(timestamp_ns, Ordering::Relaxed);
    }
    pub fn fps(&self, now_ns: u64) -> Option<f32> {
        if self.latest.load(Ordering::Relaxed) == 0 { return None; }
        let mut timestamps = [0; 1024];
        let mut count = 0;
        for sample in &self.timestamps {
            let timestamp = sample.load(Ordering::Relaxed);
            if timestamp > 0 && timestamp <= now_ns && now_ns - timestamp < 1_000_000_000 {
                timestamps[count] = timestamp;
                count += 1;
            }
        }
        timestamps[..count].sort_unstable();
        Some(if count == 0 { 0. } else {
            1. + timestamps[..count].windows(2).filter(|pair| pair[0] != pair[1]).count() as f32
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct GlassLatency {
    recent: [u64; Self::SAMPLES],
    next: usize,
    full: bool,
}
impl GlassLatency {
    pub const SAMPLES: usize = 15;
    const LATEST_NS: u64 = 64_000_000;
    pub fn presented(&mut self, presented_ns: u64, target_ns: u64) {
        if presented_ns == 0 || target_ns == 0 { return; }
        self.recent[self.next] = presented_ns.saturating_sub(target_ns).min(Self::LATEST_NS);
        self.next = (self.next + 1) % Self::SAMPLES;
        self.full |= self.next == 0;
    }
    pub fn presentation(&self, target_ns: u64) -> u64 {
        if !self.full { return target_ns; }
        let mut recent = self.recent;
        recent.sort_unstable();
        target_ns.saturating_add(recent[Self::SAMPLES / 2])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FrameRateSource { Presented, Submitted }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameRate {
    pub fps: f32,
    pub source: FrameRateSource,
}
impl FrameRate {
    pub fn measure(presented: &PresentationRate, submitted: &PresentationRate, now_ns: u64) -> Option<Self> {
        presented.fps(now_ns).map(|fps| Self { fps, source: FrameRateSource::Presented })
            .or_else(|| submitted.fps(now_ns).map(|fps| Self { fps, source: FrameRateSource::Submitted }))
    }
}

#[derive(Clone, Debug)]
pub struct TimingSamples {
    pub values: [f32; Self::CAPACITY],
    pub count: u64,
}
impl Default for TimingSamples {
    fn default() -> Self {
        Self {
            values: [0.; Self::CAPACITY],
            count: 0,
        }
    }
}
impl TimingSamples {
    pub const CAPACITY: usize = 120;
    pub fn push(&mut self, ms: f32) {
        if ms.is_finite() && ms >= 0. {
            self.values[self.count as usize % Self::CAPACITY] = ms;
            self.count += 1;
        }
    }
    pub fn ordered(&self) -> Vec<f32> {
        let n = (self.count as usize).min(Self::CAPACITY);
        let start = if self.count >= Self::CAPACITY as u64 {
            self.count as usize % Self::CAPACITY
        } else {
            0
        };
        (0..n).map(|i| self.values[(start + i) % Self::CAPACITY]).collect()
    }
}
#[derive(Clone, Debug, Default)]
pub struct RendererTelemetry {
    pub frame_rate: Option<FrameRate>,
    pub cpu: TimingSamples,
    pub gpu: TimingSamples,
    pub submissions: u64,
    pub dabs: u64,
    pub dirty_pixels: u64,
    pub resident_bytes: u64,
    pub effect_passes: u64,
    pub gpu_timestamps: bool,
    pub memory: Option<MemorySnapshot>,
    pub memory_budget: Option<std::sync::Arc<MemoryBudgetSummary>>,
    pub adapter: Option<std::sync::Arc<GpuAdapter>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryPool {
    pub total_bytes: Option<u64>,
    pub limit_bytes: u64,
    pub physical_bytes: u64,
    pub pinned_bytes: u64,
}
impl MemoryPool {
    pub fn limit(&self) -> Option<u64> { Some(self.limit_bytes).filter(|limit| (1..u64::MAX).contains(limit)) }
    pub fn in_use_bytes(&self) -> u64 { self.pinned_bytes.min(self.physical_bytes) }
    pub fn over_bytes(&self) -> u64 { self.limit().map_or(0, |limit| self.physical_bytes.saturating_sub(limit)) }
}

#[derive(Clone, Copy, Debug)]
pub struct MemoryBudgetSummary {
    pub sampled_at: web_time::Instant,
    pub ram: MemoryPool,
    pub gpu: Option<MemoryPool>,
    pub gpu_shares_ram: bool,
    pub pressure: bool,
    pub refusals: u64,
}
impl MemoryBudgetSummary {
    pub fn new(snapshot: &layer_core::MemoryBudgetSnapshot, device: layer_core::MemoryDevice) -> Self {
        let own = snapshot.devices.iter().find(|entry| entry.device == device);
        Self {
            sampled_at: web_time::Instant::now(),
            ram: MemoryPool { total_bytes: snapshot.ram_total_bytes, limit_bytes: snapshot.ram_limit_bytes, physical_bytes: snapshot.ram_physical_bytes, pinned_bytes: snapshot.ram_pinned_bytes },
            gpu: own.map(|entry| MemoryPool { total_bytes: entry.heap_bytes, limit_bytes: entry.limit_bytes, physical_bytes: entry.physical_bytes, pinned_bytes: entry.pinned_bytes }),
            gpu_shares_ram: own.is_some_and(|entry| entry.unified),
            pressure: snapshot.pressure,
            refusals: snapshot.refusals,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GpuAdapter {
    pub name: String,
    pub api: &'static str,
    pub driver: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessMemoryKind { Resident, PrivateCommit, PhysicalFootprint }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryPeak { Lifetime(u64), Sampled(u64) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessMemory {
    pub kind: ProcessMemoryKind,
    pub bytes: u64,
    pub peak: MemoryPeak,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuMemoryKind { VulkanHeap, DxgiLocal, MetalAllocated }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuMemory {
    pub kind: GpuMemoryKind,
    pub bytes: u64,
    pub budget: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
pub struct MemorySnapshot {
    pub sampled_at: web_time::Instant,
    pub process: Option<ProcessMemory>,
    pub gpu: Option<GpuMemory>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_rate_counts_a_full_second_and_expires_at_idle() {
        let rate = PresentationRate::default();
        assert_eq!(rate.fps(1_000_000_000), None);
        for frame in 1..=120 { rate.observe(1_000_000_000 + frame * 8_333_333); }
        assert_eq!(rate.fps(2_000_000_000), Some(120.));
        assert_eq!(rate.fps(2_500_000_000), Some(60.));
        assert_eq!(rate.fps(3_000_000_000), Some(0.));
        rate.observe(3_500_000_000);
        assert_eq!(rate.fps(3_500_000_000), Some(1.));
    }

    #[test]
    fn presentation_rate_keeps_stalls_and_reordered_feedback_without_duplicates() {
        let rate = PresentationRate::default();
        rate.observe(0);
        rate.observe(1_000_000_000);
        rate.observe(1_000_000_000);
        rate.observe(999_999_999);
        rate.observe(1_800_000_000);
        assert_eq!(rate.fps(1_900_000_000), Some(3.));
        assert_eq!(rate.fps(2_000_000_000), Some(1.));
        assert_eq!(rate.fps(2_800_000_000), Some(0.));
    }

    #[test]
    fn presentation_rate_reuses_storage_during_sustained_motion() {
        let rate = PresentationRate::default();
        for frame in 1..=2000 { rate.observe(frame * 4_000_000); }
        assert_eq!(rate.fps(8_000_000_000), Some(250.));
        assert_eq!(rate.fps(7_996_000_000), Some(250.));
    }

    #[test]
    fn concurrent_presentation_callbacks_keep_distinct_frames() {
        let rate = std::sync::Arc::new(PresentationRate::default());
        let workers: Vec<_> = (0..2).map(|parity| {
            let rate = rate.clone();
            std::thread::spawn(move || {
                for frame in (parity..240).step_by(2) { rate.observe(1_000_000_000 + frame * 4_000_000); }
            })
        }).collect();
        for worker in workers { worker.join().unwrap(); }
        assert_eq!(rate.fps(1_960_000_000), Some(240.));
    }
}
