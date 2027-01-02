use crate::{GpuRasterError, IdMap, PipelineDevice, residency, submission};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(crate) const SLOT_SIDE: u32 = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub(crate) struct SlotRef {
    pub block: u32,
    pub slot: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[repr(usize)]
pub(crate) enum StorageMode {
    Scalar = 0,
    ColorSdr = 1,
    ColorHdr16 = 2,
    ColorF32 = 3,
    ReducedSingle = 4,
    ReducedAnchor4 = 5,
    ContactF32 = 6,
    ContactMixed = 7,
}

impl StorageMode {
    pub const COUNT: usize = 8;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Scalar,
        Self::ColorSdr,
        Self::ColorHdr16,
        Self::ColorF32,
        Self::ReducedSingle,
        Self::ReducedAnchor4,
        Self::ContactF32,
        Self::ContactMixed,
    ];
    pub const STAMP_MODES: [Self; 6] = [
        Self::Scalar,
        Self::ColorSdr,
        Self::ColorHdr16,
        Self::ColorF32,
        Self::ReducedSingle,
        Self::ReducedAnchor4,
    ];
    pub const BY_RANK_DESC: [Self; Self::COUNT] = [
        Self::ContactMixed,
        Self::ContactF32,
        Self::ColorF32,
        Self::ColorHdr16,
        Self::ColorSdr,
        Self::Scalar,
        Self::ReducedAnchor4,
        Self::ReducedSingle,
    ];

    pub const fn slot_bytes(self) -> u64 {
        match self {
            Self::ReducedSingle => (32 * 32 * 2) as u64,
            Self::ReducedAnchor4 => (32 * 32 * 8) as u64,
            Self::Scalar => (SLOT_SIDE * SLOT_SIDE * 2) as u64,
            Self::ContactF32 => (SLOT_SIDE * SLOT_SIDE * 4) as u64,
            Self::ColorSdr | Self::ColorHdr16 => (SLOT_SIDE * SLOT_SIDE * 8) as u64,
            Self::ColorF32 => (SLOT_SIDE * SLOT_SIDE * 16) as u64,
            Self::ContactMixed => (SLOT_SIDE * SLOT_SIDE * 5 * 4) as u64,
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn is_reduced(self) -> bool {
        matches!(self, Self::ReducedSingle | Self::ReducedAnchor4)
    }

    pub const fn is_contact(self) -> bool {
        matches!(self, Self::ContactF32 | Self::ContactMixed)
    }

    pub const fn is_contact_mixed(self) -> bool {
        matches!(self, Self::ContactMixed)
    }

    pub const fn rank(self) -> u8 {
        match self {
            Self::ReducedSingle => 0,
            Self::ReducedAnchor4 => 1,
            Self::Scalar => 2,
            Self::ColorSdr => 3,
            Self::ColorHdr16 => 4,
            Self::ColorF32 => 5,
            Self::ContactF32 => 6,
            Self::ContactMixed => 7,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PoolBlockState {
    pub reserved: u32,
    pub next_fresh: u32,
    pub free_len: u32,
    pub capacity: u32,
}

impl PoolBlockState {
    pub(crate) fn in_use(self) -> u32 {
        self.next_fresh.saturating_sub(self.free_len)
    }

    pub(crate) fn alloc_slots(&mut self, count: u32) {
        let from_free = count.min(self.free_len);
        self.free_len -= from_free;
        self.next_fresh = self.next_fresh.saturating_add(count - from_free);
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PoolState {
    pub mode: StorageMode,
    pub max_slots: u32,
    pub blocks: Vec<Option<PoolBlockState>>,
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
    pub(super) reserved: u32,
    pub(super) retired: Vec<(submission::Submission, Vec<u32>, u32)>,
    pending_allocs: Vec<PendingAlloc>,
    pending_reserves: Vec<(submission::Submission, u32)>,
    pending_retire: Vec<(submission::Submission, Vec<u32>, u32)>,
    speculative_retire: Vec<(submission::Submission, Vec<u32>)>,
}

impl SlotPool {
    pub(super) const INITIAL_SLOTS: u32 = 64;
    const MAX_BLOCK_SLOTS: u32 = 65_520;

    pub fn max_slots_for(device: &PipelineDevice, mode: StorageMode) -> u32 {
        let limits = device.limits();
        let max_bytes = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        let max_wg_slots = ((limits.max_compute_workgroups_per_dimension / 16) * 16)
            .clamp(1, Self::MAX_BLOCK_SLOTS);
        let slots = (max_bytes / mode.slot_bytes()).min(u64::from(max_wg_slots)) as u32;
        ((slots / 16) * 16).max(1)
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
            reserved: 0,
            retired: Vec::new(),
            pending_allocs: Vec::new(),
            pending_reserves: Vec::new(),
            pending_retire: Vec::new(),
            speculative_retire: Vec::new(),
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

    pub fn in_use_slots(&self) -> u32 {
        self.next_fresh.saturating_sub(self.free.len() as u32)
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
        while i < self.speculative_retire.len() {
            if self.speculative_retire[i].0.discarded() {
                let (_, slots) = self.speculative_retire.swap_remove(i);
                let mut remove: IdMap<u32, usize> = IdMap::default();
                for s in slots {
                    *remove.entry(s).or_insert(0) += 1;
                }
                self.free.retain(|s| match remove.get_mut(s) {
                    Some(n) if *n > 0 => {
                        *n -= 1;
                        false
                    }
                    _ => true,
                });
                for (_, retired_slots, _) in &mut self.retired {
                    retired_slots.retain(|s| match remove.get_mut(s) {
                        Some(n) if *n > 0 => {
                            *n -= 1;
                            false
                        }
                        _ => true,
                    });
                }
            } else if self.speculative_retire[i].0.submitted() {
                self.speculative_retire.swap_remove(i);
            } else {
                i += 1;
            }
        }
        let mut i = 0;
        while i < self.pending_reserves.len() {
            if self.pending_reserves[i].0.discarded() {
                let (_, slots) = self.pending_reserves.swap_remove(i);
                self.reserved = self.reserved.saturating_sub(slots);
            } else if self.pending_reserves[i].0.submitted() {
                self.pending_reserves.swap_remove(i);
            } else {
                i += 1;
            }
        }
        let mut i = 0;
        while i < self.pending_retire.len() {
            if self.pending_retire[i].0.discarded() {
                self.pending_retire.swap_remove(i);
            } else if self.pending_retire[i].0.submitted() {
                let (sub, slots, res) = self.pending_retire.swap_remove(i);
                self.retire_reserved(Some(sub), slots, res);
            } else {
                i += 1;
            }
        }
    }

    pub fn reclaim_completed(&mut self) {
        self.reconcile();
        self.retired.retain_mut(|(submission, slots, reserved)| {
            let finished = submission.complete() || submission.discarded();
            if finished || submission.submitted() {
                self.free.append(slots);
                self.reserved = self.reserved.saturating_sub(std::mem::take(reserved));
            }
            !finished
        });
    }

    pub fn force_reclaim_all(&mut self) {
        self.pending_allocs.clear();
        self.pending_reserves.clear();
        self.speculative_retire.clear();
        for (_, slots, res) in self.pending_retire.drain(..).chain(self.retired.drain(..)) {
            self.free.extend(slots);
            self.reserved = self.reserved.saturating_sub(res);
        }
    }

    pub fn is_idle(&mut self) -> bool {
        self.reclaim_completed();
        self.pending_allocs.is_empty()
            && self.pending_reserves.is_empty()
            && self.pending_retire.is_empty()
            && self.speculative_retire.is_empty()
            && self.retired.is_empty()
            && self.free.len() as u32 == self.next_fresh
            && self.reserved == 0
    }

    fn next_capacity(&self, count: usize) -> Option<u32> { let e = self.next_fresh.saturating_add(count.saturating_sub(self.free.len()) as u32); (e > self.capacity).then(|| e.next_power_of_two().min(self.max_slots)) }
    pub fn growth_bytes(&mut self, count: usize) -> u64 {
        self.reclaim_completed();
        self.next_capacity(count).map_or(0, |cap| u64::from(cap) * self.mode.slot_bytes())
    }

    pub fn can_allocate(&mut self, count: usize) -> bool {
        self.reclaim_completed();
        u64::from(self.max_slots.saturating_sub(self.in_use_slots())) >= count as u64
    }

    pub fn can_allocate_within(&mut self, count: usize, plan: usize, tier: &residency::Tier) -> bool {
        if !self.can_allocate(count) {
            return false;
        }
        let growth = self.growth_bytes(count.max(plan));
        growth == 0 || tier.headroom(residency::Class::Visible) >= growth
    }

    pub fn reserve_room(&mut self, slots: u32, submission: submission::Submission) -> bool {
        if slots == 0 {
            return true;
        }
        self.reclaim_completed();
        if self.reserved.saturating_add(slots) > self.max_slots {
            return false;
        }
        self.reserved += slots;
        self.pending_reserves.push((submission, slots));
        true
    }

    pub fn retire(&mut self, submission: Option<submission::Submission>, slots: Vec<u32>) {
        self.retire_reserved(submission, slots, 0);
    }

    pub fn retire_reserved(&mut self, submission: Option<submission::Submission>, slots: Vec<u32>, res: u32) {
        if slots.is_empty() && res == 0 {
            return;
        }
        match submission {
            Some(sub) if !sub.complete() && !sub.discarded() => self.retired.push((sub, slots, res)),
            _ => {
                self.free.extend(slots);
                self.reserved = self.reserved.saturating_sub(res);
            }
        }
    }

    pub fn retire_on_submit(&mut self, submission: submission::Submission, slots: Vec<u32>) {
        self.retire_on_submit_reserved(submission, slots, 0);
    }

    pub fn retire_reusable(
        &mut self,
        frame: submission::Submission,
        prev_sub: Option<submission::Submission>,
        slots: Vec<u32>,
    ) {
        if slots.is_empty() || frame.discarded() {
            return;
        }
        if frame.submitted() {
            self.retire(prev_sub, slots);
            return;
        }
        self.speculative_retire.push((frame, slots.clone()));
        self.retire(prev_sub, slots);
    }

    pub fn retire_on_submit_reserved(&mut self, submission: submission::Submission, slots: Vec<u32>, res: u32) {
        if (slots.is_empty() && res == 0) || submission.discarded() {
            return;
        }
        if submission.submitted() {
            self.retire_reserved(Some(submission), slots, res);
        } else {
            self.pending_retire.push((submission, slots, res));
        }
    }

    pub fn alloc_many(&mut self, device: &PipelineDevice, encoder: &mut submission::CommandEncoder, count: usize) -> Result<Vec<u32>, GpuRasterError> { self.alloc_many_planned(device, encoder, count, count) }
    pub fn alloc_many_planned(&mut self, device: &PipelineDevice, encoder: &mut submission::CommandEncoder, count: usize, plan: usize) -> Result<Vec<u32>, GpuRasterError> {
        if count == 0 {
            return Ok(Vec::new());
        }
        if !self.can_allocate(count) {
            return Err(GpuRasterError::StrokeMemory);
        }
        let previous_next_fresh = self.next_fresh;
        let from_free = count.min(self.free.len());
        let fresh_needed = (count - from_free) as u32;
        let previous_buffer = if let Some(new_capacity) = self.next_capacity(count.max(plan)) {
            let old_capacity = self.capacity;
            let old_bytes = u64::from(old_capacity) * self.mode.slot_bytes();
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

    pub(crate) fn ensure_capacity(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut submission::CommandEncoder,
        target_capacity: u32,
    ) -> Result<u64, GpuRasterError> {
        self.reclaim_completed();
        let target = target_capacity.min(self.max_slots);
        if target <= self.capacity {
            return Ok(0);
        }
        let old_capacity = self.capacity;
        let old_bytes = u64::from(old_capacity) * self.mode.slot_bytes();
        let new_bytes = u64::from(target) * self.mode.slot_bytes();
        let new_buffer = Arc::new(ChargedBuffer {
            buffer: Self::create_buffer(device, new_bytes),
            _charge: self.tier.charge(new_bytes),
        });
        encoder.copy_buffer_to_buffer(&self.buffer.buffer, 0, &new_buffer.buffer, 0, old_bytes);
        let old = std::mem::replace(&mut self.buffer, new_buffer);
        #[cfg(not(target_arch = "wasm32"))]
        encoder.retire(Arc::clone(&old));
        self.capacity = target;
        self.pending_allocs.push(PendingAlloc {
            submission: encoder.submission(),
            previous_next_fresh: self.next_fresh,
            popped_free: Vec::new(),
            previous_buffer: Some((old, old_capacity)),
        });
        Ok(new_bytes)
    }
}

pub(crate) struct BlockPool {
    mode: StorageMode,
    tier: Arc<residency::Tier>,
    pub(super) block_max_slots: u32,
    blocks: Vec<Option<SlotPool>>,
    pending_blocks: Vec<(submission::Submission, u32)>,
}

impl BlockPool {
    pub fn new(device: &PipelineDevice, tier: &Arc<residency::Tier>, mode: StorageMode) -> Self {
        Self {
            mode,
            tier: tier.clone(),
            block_max_slots: SlotPool::max_slots_for(device, mode).max(1),
            blocks: Vec::new(),
            pending_blocks: Vec::new(),
        }
    }

    pub fn slot_bytes(&self) -> u64 { self.mode.slot_bytes() }
    pub fn block_max_slots(&self) -> u32 { self.block_max_slots }
    pub fn block_count(&self) -> usize { self.blocks.iter().flatten().count() }
    pub fn reserved_slots(&self) -> u32 { self.blocks.iter().flatten().map(|b| b.reserved).sum() }
    pub fn buffer(&self, block: u32) -> &wgpu::Buffer { self.blocks[block as usize].as_ref().expect("stamp block exists").buffer() }
    pub fn try_buffer(&self, block: u32) -> Option<&wgpu::Buffer> { self.blocks.get(block as usize).and_then(Option::as_ref).map(SlotPool::buffer) }
    pub fn any_buffer(&self) -> Option<&wgpu::Buffer> { self.blocks.iter().flatten().next().map(SlotPool::buffer) }

    fn trim_trailing_none(&mut self) {
        while self.blocks.last().is_some_and(Option::is_none) { self.blocks.pop(); }
    }

    pub fn reconcile(&mut self) -> bool {
        for b in self.blocks.iter_mut().flatten() { b.reconcile(); }
        let mut released = false;
        let mut i = 0;
        while i < self.pending_blocks.len() {
            if self.pending_blocks[i].0.discarded() {
                let (_, block) = self.pending_blocks.swap_remove(i);
                if let Some(slot) = self.blocks.get_mut(block as usize)
                    && slot.take().is_some()
                {
                    released = true;
                }
            } else if self.pending_blocks[i].0.submitted() {
                self.pending_blocks.swap_remove(i);
            } else {
                i += 1;
            }
        }
        self.trim_trailing_none();
        released
    }

    pub fn reclaim_completed(&mut self) -> bool {
        let mut released = self.reconcile();
        for b in self.blocks.iter_mut().flatten() { b.reclaim_completed(); }
        released |= self.release_idle_extra_blocks();
        released
    }

    fn release_idle_from(&mut self, start: usize) -> bool {
        let mut released = false;
        for (idx, slot) in self.blocks.iter_mut().enumerate().skip(start) {
            if !self.pending_blocks.iter().any(|(_, b)| *b as usize == idx)
                && slot.as_mut().is_some_and(SlotPool::is_idle)
            {
                *slot = None;
                released = true;
            }
        }
        self.trim_trailing_none();
        released
    }

    pub fn release_idle_extra_blocks(&mut self) -> bool { self.release_idle_from(1) }
    pub fn release_all_idle_blocks(&mut self) -> bool { self.release_idle_from(0) }

    pub fn force_reclaim_all(&mut self) -> bool {
        self.pending_blocks.clear();
        for b in self.blocks.iter_mut().flatten() { b.force_reclaim_all(); }
        self.release_idle_extra_blocks()
    }

    fn group_retired(slots: &[SlotRef], reserved_by_block: &[(u32, u32)]) -> BTreeMap<u32, (Vec<u32>, u32)> {
        let mut grouped: BTreeMap<u32, (Vec<u32>, u32)> = BTreeMap::new();
        for &r in slots { grouped.entry(r.block).or_default().0.push(r.slot); }
        for &(block, res) in reserved_by_block { grouped.entry(block).or_default().1 += res; }
        grouped
    }

    pub fn retire(&mut self, submission: Option<submission::Submission>, slots: &[SlotRef], reserved: &[(u32, u32)]) -> bool {
        for (idx, (block_slots, res)) in Self::group_retired(slots, reserved) {
            if let Some(b) = self.blocks.get_mut(idx as usize).and_then(Option::as_mut) {
                b.retire_reserved(submission.clone(), block_slots, res);
            }
        }
        self.release_idle_extra_blocks()
    }

    pub fn retire_on_submit(&mut self, submission: submission::Submission, slots: &[SlotRef], reserved: &[(u32, u32)]) {
        for (idx, (block_slots, res)) in Self::group_retired(slots, reserved) {
            if let Some(b) = self.blocks.get_mut(idx as usize).and_then(Option::as_mut) {
                b.retire_on_submit_reserved(submission.clone(), block_slots, res);
            }
        }
    }

    pub fn first_reserved(&self) -> u32 { self.blocks.first().and_then(Option::as_ref).map_or(0, |b| b.reserved) }

    pub(crate) fn snapshot_state(&mut self) -> PoolState {
        self.reclaim_completed();
        PoolState {
            mode: self.mode,
            max_slots: self.block_max_slots,
            blocks: self
                .blocks
                .iter()
                .map(|slot| {
                    slot.as_ref().map(|b| PoolBlockState {
                        reserved: b.reserved,
                        next_fresh: b.next_fresh,
                        free_len: b.free.len() as u32,
                        capacity: b.capacity,
                    })
                })
                .collect(),
        }
    }

    pub(crate) fn prepare_planned_blocks(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut submission::CommandEncoder,
        planned_blocks: &[(u32, u32)],
        mut release_preview: impl FnMut(),
    ) -> Result<u64, GpuRasterError> {
        if planned_blocks.is_empty() {
            return Ok(0);
        }
        self.reclaim_completed();
        let sub = encoder.submission();
        let mut allocated_bytes = 0u64;
        for &(block_idx, target_cap) in planned_blocks {
            let idx = block_idx as usize;
            if idx >= self.blocks.len() {
                self.blocks.resize_with(idx + 1, || None);
            }
            if let Some(pool) = self.blocks[idx].as_mut() {
                if target_cap > pool.capacity {
                    release_preview();
                    allocated_bytes = allocated_bytes
                        .saturating_add(pool.ensure_capacity(device, encoder, target_cap)?);
                }
            } else {
                release_preview();
                let cap = target_cap.max(1).min(self.block_max_slots);
                self.blocks[idx] = Some(SlotPool::with_initial_capacity(
                    device,
                    &self.tier,
                    self.mode,
                    cap,
                    self.block_max_slots,
                ));
                self.pending_blocks.push((sub.clone(), block_idx));
                allocated_bytes =
                    allocated_bytes.saturating_add(u64::from(cap) * self.mode.slot_bytes());
            }
        }
        Ok(allocated_bytes)
    }

    pub(crate) fn alloc_planned(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut submission::CommandEncoder,
        coords: &[[u32; 2]],
        page_reserve: u32,
        page_blocks: &mut IdMap<[u32; 2], (u32, u32)>,
        planned_page_blocks: impl Fn([u32; 2]) -> Option<u32>,
    ) -> Result<Vec<SlotRef>, GpuRasterError> {
        if coords.is_empty() {
            return Ok(Vec::new());
        }
        self.reclaim_completed();
        let mut by_page: BTreeMap<[u32; 2], usize> = BTreeMap::new();
        for &c in coords {
            *by_page.entry([c[0] / 4, c[1] / 4]).or_insert(0) += 1;
        }
        let mut block_counts: BTreeMap<u32, usize> = BTreeMap::new();
        let mut new_pages: Vec<([u32; 2], u32)> = Vec::new();
        for (&page, &count) in &by_page {
            let b = if let Some(&(existing, _)) = page_blocks.get(&page) {
                existing
            } else {
                let planned = planned_page_blocks(page).ok_or(GpuRasterError::Invariant(
                    "pooled contact page missing from allocation plan",
                ))?;
                new_pages.push((page, planned));
                planned
            };
            *block_counts.entry(b).or_insert(0) += count;
        }
        let sub = encoder.submission();
        let mut reserves: BTreeMap<u32, u32> = BTreeMap::new();
        for &(page, b) in &new_pages {
            *reserves.entry(b).or_insert(0) += page_reserve;
            page_blocks.insert(page, (b, page_reserve));
        }
        for (b, res) in reserves {
            let block = self
                .blocks
                .get_mut(b as usize)
                .and_then(Option::as_mut)
                .ok_or(GpuRasterError::Invariant("planned pooled contact block missing"))?;
            if !block.reserve_room(res, sub.clone()) {
                return Err(GpuRasterError::StrokeMemory);
            }
        }
        let mut allocated = BTreeMap::new();
        for (b, count) in block_counts {
            let block = self
                .blocks
                .get_mut(b as usize)
                .and_then(Option::as_mut)
                .ok_or(GpuRasterError::Invariant("planned pooled contact block missing"))?;
            debug_assert_eq!(block.growth_bytes(count), 0);
            allocated.insert(b, block.alloc_many(device, encoder, count)?);
        }
        let mut cursors: BTreeMap<u32, usize> = BTreeMap::new();
        Ok(coords
            .iter()
            .map(|&c| {
                let b = page_blocks[&[c[0] / 4, c[1] / 4]].0;
                let cur = cursors.entry(b).or_insert(0);
                let slot = allocated[&b][*cur];
                *cur += 1;
                SlotRef { block: b, slot }
            })
            .collect())
    }

    pub fn extra_rooms(&mut self) -> Vec<u32> {
        self.reclaim_completed();
        let mut rooms = Vec::with_capacity(self.blocks.len().max(1));
        if self.blocks.first().is_none_or(Option::is_none) { rooms.push(self.block_max_slots); }
        for b in self.blocks.iter().flatten() { rooms.push(self.block_max_slots.saturating_sub(b.reserved)); }
        rooms
    }

    pub fn alloc(
        &mut self, device: &PipelineDevice, encoder: &mut submission::CommandEncoder,
        coords: &[[u32; 2]], page_reserve: u32, page_blocks: &mut IdMap<[u32; 2], (u32, u32)>,
        mut release_preview: impl FnMut(),
    ) -> Result<Vec<SlotRef>, GpuRasterError> {
        if coords.is_empty() { return Ok(Vec::new()); }
        self.reclaim_completed();
        let mut by_page = BTreeMap::new();
        for &c in coords { *by_page.entry([c[0] / 4, c[1] / 4]).or_insert(0) += 1; }
        let max = self.block_max_slots;
        let (mut block_counts, mut new_pages, mut new_blocks) = (BTreeMap::new(), Vec::new(), Vec::new());
        let mut block_reserved: Vec<Option<u32>> = self.blocks.iter().map(|b| b.as_ref().map(|p| p.reserved)).collect();
        for (&page, &count) in &by_page {
            if let Some(&(b, _)) = page_blocks.get(&page) { *block_counts.entry(b).or_insert(0) += count; continue; }
            if page_reserve > max || count as u32 > max { return Err(GpuRasterError::StrokeMemory); }
            let b = block_reserved.iter().enumerate().find_map(|(i, res)| {
                let (r, b) = ((*res)?, i as u32);
                let total = block_counts.get(&b).copied().unwrap_or(0) + count;
                let fits = self.blocks.get(i).and_then(Option::as_ref)
                    .map_or(total as u32 <= max, |p| u64::from(max.saturating_sub(p.in_use_slots())) >= total as u64);
                (r.saturating_add(page_reserve) <= max && fits).then_some(b)
            }).unwrap_or_else(|| {
                let idx = block_reserved.iter().position(Option::is_none).unwrap_or_else(|| { block_reserved.push(None); block_reserved.len() - 1 });
                block_reserved[idx] = Some(0);
                new_blocks.push(idx as u32);
                idx as u32
            });
            *block_reserved[b as usize].as_mut().unwrap() += page_reserve;
            *block_counts.entry(b).or_insert(0) += count;
            new_pages.push((page, b));
        }
        let sub = encoder.submission();
        for b in new_blocks {
            release_preview();
            let cap = if b == 0 { (block_counts[&b] as u32).max(SlotPool::INITIAL_SLOTS).next_power_of_two().min(max) } else { max };
            let idx = b as usize;
            if idx >= self.blocks.len() { self.blocks.resize_with(idx + 1, || None); }
            self.blocks[idx] = Some(SlotPool::with_initial_capacity(device, &self.tier, self.mode, cap, max));
            self.pending_blocks.push((sub.clone(), b));
        }
        let mut reserves: BTreeMap<u32, u32> = BTreeMap::new();
        for &(page, b) in &new_pages { *reserves.entry(b).or_insert(0) += page_reserve; page_blocks.insert(page, (b, page_reserve)); }
        for (b, res) in reserves {
            if !self.blocks[b as usize].as_mut().unwrap().reserve_room(res, sub.clone()) { return Err(GpuRasterError::StrokeMemory); }
        }
        let mut allocated = BTreeMap::new();
        for (b, count) in block_counts {
            let block = self.blocks.get_mut(b as usize).and_then(Option::as_mut).ok_or(GpuRasterError::StrokeMemory)?;
            if block.growth_bytes(count) > 0 { release_preview(); }
            allocated.insert(b, block.alloc_many(device, encoder, count)?);
        }
        let mut cursors: BTreeMap<u32, usize> = BTreeMap::new();
        Ok(coords.iter().map(|&c| {
            let b = page_blocks[&[c[0] / 4, c[1] / 4]].0;
            let cur = cursors.entry(b).or_insert(0);
            let slot = allocated[&b][*cur];
            *cur += 1;
            SlotRef { block: b, slot }
        }).collect())
    }
}

#[cfg(test)]
impl SlotPool {
    pub fn with_max_slots(
        device: &PipelineDevice,
        tier: &Arc<residency::Tier>,
        mode: StorageMode,
        max_slots: u32,
    ) -> Self {
        Self::with_initial_capacity(device, tier, mode, Self::INITIAL_SLOTS, max_slots)
    }

    pub fn has_duplicate_free_slots(&self) -> bool {
        let mut seen = std::collections::HashSet::with_capacity(self.free.len());
        self.free.iter().any(|&slot| !seen.insert(slot))
    }

    pub fn pending_growth_count(&self) -> usize {
        self.pending_allocs.iter().filter(|a| a.previous_buffer.is_some()).count()
    }
}

#[cfg(test)]
impl BlockPool {
    pub fn with_max_slots(
        _device: &PipelineDevice,
        tier: &Arc<residency::Tier>,
        mode: StorageMode,
        max_slots: u32,
    ) -> Self {
        Self {
            mode,
            tier: tier.clone(),
            block_max_slots: max_slots.max(1),
            blocks: Vec::new(),
            pending_blocks: Vec::new(),
        }
    }

    pub fn set_block_max_slots(&mut self, max_slots: u32) {
        self.block_max_slots = max_slots.max(1);
        for b in self.blocks.iter_mut().flatten() {
            b.max_slots = self.block_max_slots;
        }
    }

    pub fn active_slots(&self) -> u32 {
        self.blocks
            .iter()
            .flatten()
            .map(|b| {
                let retired: u32 = b.retired.iter().map(|(_, s, _)| s.len() as u32).sum();
                b.next_fresh.saturating_sub(b.free.len() as u32 + retired)
            })
            .sum()
    }

    pub fn storage_bytes(&self) -> u64 {
        self.blocks.iter().flatten().map(|b| b.buffer._charge.bytes()).sum()
    }

    pub fn first_capacity(&self) -> u32 {
        self.blocks.first().and_then(Option::as_ref).map_or(0, |b| b.capacity)
    }

    pub fn is_idle(&mut self) -> bool {
        self.reclaim_completed();
        self.pending_blocks.is_empty() && self.blocks.iter_mut().flatten().all(SlotPool::is_idle)
    }

    pub fn has_duplicate_free_slots(&self) -> bool {
        self.blocks.iter().flatten().any(SlotPool::has_duplicate_free_slots)
    }
}
