use crate::{GpuRasterError, PipelineDevice, residency, submission};
use std::sync::Arc;

pub(crate) const SLOT_SIDE: u32 = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[repr(usize)]
pub(crate) enum StorageMode {
    Scalar = 0,
    ColorSdr = 1,
    ColorHdr16 = 2,
    ColorF32 = 3,
    ReducedSingle = 4,
    ReducedAnchor4 = 5,
}

impl StorageMode {
    pub const COUNT: usize = 6;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Scalar,
        Self::ColorSdr,
        Self::ColorHdr16,
        Self::ColorF32,
        Self::ReducedSingle,
        Self::ReducedAnchor4,
    ];

    pub const fn slot_bytes(self) -> u64 {
        match self {
            Self::ReducedSingle => (32 * 32 * 2) as u64,
            Self::ReducedAnchor4 => (32 * 32 * 8) as u64,
            Self::Scalar => (SLOT_SIDE * SLOT_SIDE * 2) as u64,
            Self::ColorSdr | Self::ColorHdr16 => (SLOT_SIDE * SLOT_SIDE * 8) as u64,
            Self::ColorF32 => (SLOT_SIDE * SLOT_SIDE * 16) as u64,
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn is_reduced(self) -> bool {
        matches!(self, Self::ReducedSingle | Self::ReducedAnchor4)
    }

    pub const fn rank(self) -> u8 {
        match self {
            Self::ReducedSingle => 0,
            Self::ReducedAnchor4 => 1,
            Self::Scalar => 2,
            Self::ColorSdr => 3,
            Self::ColorHdr16 => 4,
            Self::ColorF32 => 5,
        }
    }
}

pub(super) struct ChargedBuffer {
    pub(super) buffer: wgpu::Buffer,
    pub(super) _charge: residency::Charge,
}

struct PendingAlloc {
    submission: submission::Submission,
    previous_next_fresh: u32,
    popped_free: Vec<u32>,
    previous_buffer: Option<(Arc<ChargedBuffer>, u32)>,
}

pub(crate) struct SlotPool {
    mode: StorageMode,
    tier: Arc<residency::Tier>,
    pub(super) buffer: Arc<ChargedBuffer>,
    pub(super) capacity: u32,
    pub(super) max_slots: u32,
    pub(super) next_fresh: u32,
    pub(super) free: Vec<u32>,
    pub(super) retired: Vec<(submission::Submission, Vec<u32>)>,
    pending_allocs: Vec<PendingAlloc>,
    pending_retire: Vec<(submission::Submission, Vec<u32>)>,
}

impl SlotPool {
    pub(super) const INITIAL_SLOTS: u32 = 64;

    pub fn max_slots_for(device: &PipelineDevice, mode: StorageMode) -> u32 {
        let limits = device.limits();
        let max_bytes = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        ((max_bytes / mode.slot_bytes()).min(u64::from(u32::MAX)) as u32).max(1)
    }

    pub fn new(device: &PipelineDevice, tier: &Arc<residency::Tier>, mode: StorageMode) -> Self {
        Self::with_max_slots(device, tier, mode, Self::max_slots_for(device, mode))
    }

    pub fn with_max_slots(
        device: &PipelineDevice,
        tier: &Arc<residency::Tier>,
        mode: StorageMode,
        max_slots: u32,
    ) -> Self {
        Self::with_initial_capacity(device, tier, mode, Self::INITIAL_SLOTS, max_slots)
    }

    pub fn with_initial_capacity(
        device: &PipelineDevice,
        tier: &Arc<residency::Tier>,
        mode: StorageMode,
        initial_slots: u32,
        max_slots: u32,
    ) -> Self {
        let max_slots = max_slots.max(1);
        let capacity = initial_slots.max(1).min(max_slots);
        let bytes = u64::from(capacity) * mode.slot_bytes();
        let buffer = Arc::new(ChargedBuffer {
            buffer: Self::create_buffer(device, bytes),
            _charge: tier.charge(bytes),
        });
        Self {
            mode,
            tier: tier.clone(),
            buffer,
            capacity,
            max_slots,
            next_fresh: 0,
            free: Vec::new(),
            retired: Vec::new(),
            pending_allocs: Vec::new(),
            pending_retire: Vec::new(),
        }
    }

    fn create_buffer(device: &PipelineDevice, size: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stamp stroke slot pool"),
            size,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer.buffer
    }

    pub fn slot_bytes(&self) -> u64 {
        self.mode.slot_bytes()
    }

    pub fn reconcile(&mut self) {
        let mut rolled_back = false;
        while let Some(entry) = self.pending_allocs.last() {
            if !entry.submission.discarded() {
                break;
            }
            let entry = self.pending_allocs.pop().unwrap();
            self.next_fresh = entry.previous_next_fresh;
            self.free.extend(entry.popped_free);
            if let Some((prev_buf, prev_cap)) = entry.previous_buffer {
                self.buffer = prev_buf;
                self.capacity = prev_cap;
            }
            rolled_back = true;
        }
        if rolled_back || !self.pending_allocs.is_empty() {
            self.pending_allocs
                .retain(|entry| !entry.submission.submitted());
        }
        let mut i = 0;
        while i < self.pending_retire.len() {
            if self.pending_retire[i].0.discarded() {
                self.pending_retire.swap_remove(i);
            } else if self.pending_retire[i].0.submitted() {
                let (sub, slots) = self.pending_retire.swap_remove(i);
                self.retire(Some(sub), slots);
            } else {
                i += 1;
            }
        }
    }

    pub fn reclaim_completed(&mut self) {
        self.reconcile();
        let mut i = 0;
        while i < self.retired.len() {
            if self.retired[i].0.complete() || self.retired[i].0.discarded() {
                let (_, slots) = self.retired.swap_remove(i);
                self.free.extend(slots);
            } else {
                i += 1;
            }
        }
    }

    pub fn force_reclaim_all(&mut self) {
        self.pending_allocs.clear();
        for (_, slots) in self.pending_retire.drain(..) {
            self.free.extend(slots);
        }
        for (_, slots) in self.retired.drain(..) {
            self.free.extend(slots);
        }
    }

    pub fn is_idle(&mut self) -> bool {
        self.reclaim_completed();
        self.pending_allocs.is_empty()
            && self.pending_retire.is_empty()
            && self.retired.is_empty()
            && self.free.len() as u32 == self.next_fresh
    }

    pub fn growth_bytes(&mut self, count: usize) -> u64 {
        self.reclaim_completed();
        let from_free = count.min(self.free.len());
        let fresh_needed = (count - from_free) as u32;
        let next_end = self.next_fresh + fresh_needed;
        if next_end > self.capacity {
            let new_capacity = next_end.next_power_of_two().min(self.max_slots);
            u64::from(new_capacity) * self.mode.slot_bytes()
        } else {
            0
        }
    }

    pub fn can_allocate(&mut self, count: usize) -> bool {
        self.reclaim_completed();
        let in_use = self.next_fresh.saturating_sub(self.free.len() as u32);
        u64::from(self.max_slots.saturating_sub(in_use)) >= count as u64
    }

    pub fn can_allocate_within(&mut self, count: usize, tier: &residency::Tier) -> bool {
        if !self.can_allocate(count) {
            return false;
        }
        let growth = self.growth_bytes(count);
        growth == 0 || tier.headroom(residency::Class::Refinement) >= growth
    }

    pub fn retire(&mut self, submission: Option<submission::Submission>, slots: Vec<u32>) {
        if slots.is_empty() {
            return;
        }
        match submission {
            Some(sub) if !sub.complete() && !sub.discarded() => self.retired.push((sub, slots)),
            _ => self.free.extend(slots),
        }
    }

    pub fn retire_on_submit(&mut self, submission: submission::Submission, slots: Vec<u32>) {
        if slots.is_empty() {
            return;
        }
        if submission.discarded() {
            return;
        }
        if submission.submitted() {
            self.retire(Some(submission), slots);
        } else {
            self.pending_retire.push((submission, slots));
        }
    }

    pub fn alloc_many(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut submission::CommandEncoder,
        count: usize,
    ) -> Result<Vec<u32>, GpuRasterError> {
        if count == 0 {
            return Ok(Vec::new());
        }
        if !self.can_allocate(count) {
            return Err(GpuRasterError::StrokeMemory);
        }
        let previous_next_fresh = self.next_fresh;
        let from_free = count.min(self.free.len());
        let fresh_needed = (count - from_free) as u32;
        let next_end = self.next_fresh + fresh_needed;
        let previous_buffer = if next_end > self.capacity {
            let old_capacity = self.capacity;
            let old_bytes = u64::from(old_capacity) * self.mode.slot_bytes();
            let new_capacity = next_end.next_power_of_two().min(self.max_slots);
            let new_bytes = u64::from(new_capacity) * self.mode.slot_bytes();
            let new_buffer = Arc::new(ChargedBuffer {
                buffer: Self::create_buffer(device, new_bytes),
                _charge: self.tier.charge(new_bytes),
            });
            encoder.copy_buffer_to_buffer(
                &self.buffer.buffer,
                0,
                &new_buffer.buffer,
                0,
                old_bytes,
            );
            let old = std::mem::replace(&mut self.buffer, new_buffer);
            #[cfg(not(target_arch = "wasm32"))]
            encoder.retire(Arc::clone(&old));
            self.capacity = new_capacity;
            Some((old, old_capacity))
        } else {
            None
        };
        let mut slots = Vec::with_capacity(count);
        let mut popped_free = Vec::with_capacity(from_free);
        for _ in 0..from_free {
            let s = self.free.pop().unwrap();
            popped_free.push(s);
            slots.push(s);
        }
        for _ in 0..fresh_needed {
            slots.push(self.next_fresh);
            self.next_fresh += 1;
        }
        self.pending_allocs.push(PendingAlloc {
            submission: encoder.submission(),
            previous_next_fresh,
            popped_free,
            previous_buffer,
        });
        Ok(slots)
    }
}
