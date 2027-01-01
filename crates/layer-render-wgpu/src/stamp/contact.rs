use super::pool::StorageMode;
use crate::{
    DabGpu, IdMap, PAGE_SIZE, PipelineDevice, PixelRect, SourceTarget, brush_tiles::BrushTile,
    dry_material, residency,
};
use layer_core::StrokeId;
use layer_render::{Dab, DabBatch, DabBatchKind, DabMode, DabStyle, FramePacket};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

pub(crate) const CONTACT_PAGE_RESERVE: u32 = 16;
pub(crate) const CONTACT_TIP_PAGE_BYTES: u64 = (PAGE_SIZE * PAGE_SIZE * 4) as u64;
pub(crate) const CONTACT_MIXED_TIP_PAGE_BYTES: u64 = (PAGE_SIZE * PAGE_SIZE * 5 * 4) as u64;
pub(crate) const MAX_CONTACT_TIP_SCRATCH_BYTES: u64 = 16 * 1024 * 1024;
pub(crate) const CONTACT_TIP_ALIGN: u64 = 16;
pub(crate) const CONTACT_MIXED_TIP_ALIGN: u64 = 80;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) struct ContactTipRequest {
    pub target: SourceTarget,
    pub page: [u32; 2],
    pub shift: u32,
    pub mixed: bool,
}

impl ContactTipRequest {
    pub(crate) fn scalar(target: SourceTarget, page: [u32; 2], shift: u32) -> Self {
        Self {
            target,
            page,
            shift: shift.min(8),
            mixed: false,
        }
    }

    pub(crate) fn mixed(target: SourceTarget, page: [u32; 2]) -> Self {
        Self {
            target,
            page,
            shift: 0,
            mixed: true,
        }
    }

    pub(crate) fn align(self) -> u64 {
        if self.mixed {
            CONTACT_MIXED_TIP_ALIGN
        } else {
            CONTACT_TIP_ALIGN
        }
    }

    pub(crate) fn unit_bytes(self) -> u64 {
        if self.mixed { 20 } else { 4 }
    }

    pub(crate) fn padded_bytes(self) -> u64 {
        if self.mixed {
            CONTACT_MIXED_TIP_PAGE_BYTES
        } else {
            let floats = u64::from(super::contact_tip_page_floats(self.shift));
            (floats * 4).next_multiple_of(CONTACT_TIP_ALIGN).max(CONTACT_TIP_ALIGN)
        }
    }

    pub(crate) fn next_offset(self, used_bytes: u64) -> (u64, u64) {
        let offset = used_bytes.next_multiple_of(self.align());
        (offset, offset.saturating_add(self.padded_bytes()))
    }
}

#[derive(Clone)]
pub(crate) struct StagedContactTipPage {
    pub request: ContactTipRequest,
    pub byte_offset: u64,
    pub base_view: Option<wgpu::TextureView>,
}

pub(crate) struct ContactTipBuffer {
    pub buffer: wgpu::Buffer,
    pub bytes: u64,
    _charge: residency::Charge,
}

#[derive(Default)]
pub(crate) struct ContactTipScratch {
    reusable: Option<Arc<ContactTipBuffer>>,
    reserved: bool,
}

impl ContactTipScratch {
    pub(crate) fn max_bytes(device: &PipelineDevice) -> u64 {
        let limits = device.limits();
        let limit = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        MAX_CONTACT_TIP_SCRATCH_BYTES.min(limit)
    }

    pub(crate) fn is_reserved(&self) -> bool {
        self.reserved
    }

    pub(crate) fn set_reserved(&mut self, reserved: bool) {
        self.reserved = reserved;
    }

    pub(crate) fn capacity_bytes(&self) -> u64 {
        self.reusable.as_ref().map_or(0, |buf| buf.bytes)
    }

    pub(crate) fn buffer(&self) -> Option<Arc<ContactTipBuffer>> {
        self.reusable.clone()
    }

    pub(crate) fn replace(
        &mut self,
        device: &PipelineDevice,
        tier: &Arc<residency::Tier>,
        bytes: u64,
    ) {
        let size = bytes.next_multiple_of(CONTACT_TIP_ALIGN).max(CONTACT_TIP_ALIGN);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("contact tip scratch"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.reusable = Some(Arc::new(ContactTipBuffer {
            buffer,
            bytes: size,
            _charge: tier.charge(size),
        }));
    }

    pub(crate) fn clear(&mut self) -> bool {
        self.reserved = false;
        self.reusable.take().is_some()
    }
}

pub(crate) fn contact_max_slots(device: &PipelineDevice, mode: StorageMode) -> u32 {
    super::pool::SlotPool::max_slots_for(device, mode)
}

pub(crate) fn tile_slot_bounds(local: PixelRect) -> Option<(u32, u32, u32, u32)> {
    if local.is_empty() {
        return None;
    }
    let sx0 = (local.min_x() / super::pool::SLOT_SIDE).min(3);
    let sy0 = (local.min_y() / super::pool::SLOT_SIDE).min(3);
    let sx1 = local.max_x().div_ceil(super::pool::SLOT_SIDE).min(4);
    let sy1 = local.max_y().div_ceil(super::pool::SLOT_SIDE).min(4);
    (sx0 < sx1 && sy0 < sy1).then_some((sx0, sy0, sx1, sy1))
}

pub(crate) fn tile_slot_mask(local: PixelRect) -> u16 {
    let Some((sx0, sy0, sx1, sy1)) = tile_slot_bounds(local) else {
        return 0;
    };
    let mut mask = 0u16;
    for sy in sy0..sy1 {
        for sx in sx0..sx1 {
            mask |= 1u16 << (sy * 4 + sx);
        }
    }
    mask
}

pub(crate) fn prepare_dry_dabs(
    style: &DabStyle,
    space: layer_core::color::RgbSpace,
    src: &[Dab],
    dst: &mut [DabGpu],
) {
    for (out, &dab) in dst.iter_mut().zip(src) {
        *out = DabGpu::from(dab);
    }
    dry_material::prepare_geometry(style, dst);
    dry_material::prepare_colors(style, space, dst);
    dry_material::mark_copies(style, dst);
}

pub(crate) struct PreparedPooledBatch {
    pub batch_index: usize,
    pub first_dab: u32,
    pub dab_count: u32,
    pub dabs: Vec<DabGpu>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PooledPagePlan {
    pub slot_mask: u16,
    pub pigment: Option<[f32; 3]>,
    pub mixed: bool,
}

pub(crate) struct ActiveContactPages<'a> {
    pub target: SourceTarget,
    pub stroke_id: StrokeId,
    pub pigments: &'a IdMap<[u32; 2], [f32; 3]>,
    pub mixed_blocks: &'a IdMap<[u32; 2], (u32, u32)>,
}

pub(crate) struct PooledStrokeRun {
    pub target: SourceTarget,
    pub stroke_id: StrokeId,
    pub opacity: f32,
    pub pages: BTreeMap<[u32; 2], PooledPagePlan>,
    pub ends: bool,
}

pub(crate) fn dab_is_fed(flow: f32, alpha: f32) -> bool {
    flow != 0.0 && alpha > 0.0
}

pub(crate) fn batch_has_fed_dabs(batch: &DabBatch, dabs: &[Dab]) -> bool {
    let start = batch.first_dab as usize;
    let end = start.saturating_add(batch.dab_count as usize);
    dabs.get(start..end)
        .is_some_and(|slice| slice.iter().any(|d| dab_is_fed(d.flow, d.color_rgba_linear[3])))
}

pub(crate) struct PooledPreviewTile {
    pub tile_index: usize,
    pub coordinate: [u32; 2],
    pub local: PixelRect,
    pub slot_mask: u16,
    pub pigment: Option<[f32; 3]>,
    pub mixed: bool,
}

pub(crate) struct PooledPreviewBatch {
    pub batch_index: usize,
    pub target: SourceTarget,
    pub stroke_id: StrokeId,
    pub paint: bool,
    pub tiles: Vec<PooledPreviewTile>,
}

pub(crate) struct PooledBatchOp {
    pub batch_index: usize,
    pub run_index: usize,
    pub target: SourceTarget,
    pub stroke_id: StrokeId,
    pub pages: BTreeMap<[u32; 2], u16>,
    pub ends_stroke: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ContactModeAllocPlan {
    pub mode_used: bool,
    pub block_targets: Vec<(u32, u32)>,
    pub extra_bytes: u64,
    pub b0_grows_or_created: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ContactPacketAllocPlan {
    pub modes: [ContactModeAllocPlan; 2],
    pub page_blocks: IdMap<(usize, [u32; 2], StorageMode), u32>,
    pub overflow: bool,
}

impl ContactPacketAllocPlan {
    pub(crate) fn extra_bytes(&self) -> u64 {
        if self.overflow {
            return u64::MAX;
        }
        self.modes[0]
            .extra_bytes
            .saturating_add(self.modes[1].extra_bytes)
    }
}

pub(crate) fn plan_contact_allocations(
    pools: [super::pool::PoolState; 2],
    runs: &[PooledStrokeRun],
    ops: &[PooledBatchOp],
    active_identity: Option<(SourceTarget, StrokeId)>,
    existing_page: impl Fn([u32; 2]) -> Option<(StorageMode, u32, u16)>,
) -> ContactPacketAllocPlan {
    const CONTACT_MODES: [StorageMode; 2] = [StorageMode::ContactF32, StorageMode::ContactMixed];
    let mut plan = ContactPacketAllocPlan::default();
    if ops.is_empty() {
        return plan;
    }
    let initial_caps: [Vec<Option<u32>>; 2] =
        std::array::from_fn(|mi| pools[mi].blocks.iter().map(|b| b.map(|s| s.capacity)).collect());
    let mut sim = pools;
    let mut active_consumed = false;
    let mut run_pages: IdMap<(usize, [u32; 2]), (StorageMode, u32, u16)> = IdMap::default();

    for op in ops {
        if active_identity.is_some_and(|id| id != (op.target, op.stroke_id)) {
            active_consumed = true;
        }
        let matches_active = !active_consumed && active_identity == Some((op.target, op.stroke_id));
        let run = &runs[op.run_index];

        for (&page, &batch_mask) in &op.pages {
            if batch_mask == 0 {
                continue;
            }
            let page_plan = &run.pages[&page];
            let mi = usize::from(page_plan.mixed);
            let target_mode = CONTACT_MODES[mi];
            plan.modes[mi].mode_used = true;
            let max_slots = sim[mi].max_slots;
            if CONTACT_PAGE_RESERVE > max_slots {
                plan.overflow = true;
                return plan;
            }
            let current = run_pages
                .get(&(op.run_index, page))
                .copied()
                .or_else(|| matches_active.then(|| existing_page(page)).flatten());

            if let Some((mode, block_idx, claimed)) = current
                && mode == target_mode
            {
                let added = (batch_mask & !claimed).count_ones();
                if added > 0 {
                    let Some(block) = sim[mi]
                        .blocks
                        .get_mut(block_idx as usize)
                        .and_then(Option::as_mut)
                    else {
                        plan.overflow = true;
                        return plan;
                    };
                    if u64::from(block.in_use()).saturating_add(u64::from(added))
                        > u64::from(max_slots)
                    {
                        plan.overflow = true;
                        return plan;
                    }
                    block.alloc_slots(added);
                    run_pages.insert(
                        (op.run_index, page),
                        (target_mode, block_idx, claimed | batch_mask),
                    );
                }
                continue;
            }

            let (batch_new_slots, run_total_new_slots, new_claimed) = match current {
                Some((StorageMode::ContactF32, _, old_claimed)) if page_plan.mixed => (
                    (old_claimed | batch_mask).count_ones(),
                    (old_claimed | page_plan.slot_mask).count_ones(),
                    old_claimed | batch_mask,
                ),
                _ => (
                    batch_mask.count_ones(),
                    page_plan.slot_mask.count_ones(),
                    batch_mask,
                ),
            };
            if batch_new_slots == 0 {
                continue;
            }
            if run_total_new_slots > max_slots {
                plan.overflow = true;
                return plan;
            }
            let chosen = sim[mi].blocks.iter().enumerate().find_map(|(i, slot)| {
                let b = (*slot)?;
                let fits_reserve = b.reserved.saturating_add(CONTACT_PAGE_RESERVE) <= max_slots;
                let fits_slots = b.in_use().saturating_add(run_total_new_slots) <= max_slots;
                (fits_reserve && fits_slots).then_some(i as u32)
            });
            let block_idx = match chosen {
                Some(idx) => idx,
                None => {
                    let idx = sim[mi]
                        .blocks
                        .iter()
                        .position(Option::is_none)
                        .unwrap_or_else(|| {
                            sim[mi].blocks.push(None);
                            sim[mi].blocks.len() - 1
                        });
                    sim[mi].blocks[idx] = Some(super::pool::PoolBlockState {
                        reserved: 0,
                        next_fresh: 0,
                        free_len: 0,
                        capacity: 0,
                    });
                    idx as u32
                }
            };
            let block = sim[mi].blocks[block_idx as usize].as_mut().unwrap();
            block.reserved = block.reserved.saturating_add(CONTACT_PAGE_RESERVE);
            block.alloc_slots(batch_new_slots);
            plan.page_blocks
                .insert((op.run_index, page, target_mode), block_idx);
            run_pages.insert((op.run_index, page), (target_mode, block_idx, new_claimed));
        }

        if matches_active && op.ends_stroke {
            active_consumed = true;
        }
    }

    for (mi, mode) in CONTACT_MODES.into_iter().enumerate() {
        let max_slots = sim[mi].max_slots;
        for (i, slot) in sim[mi].blocks.iter().enumerate() {
            let Some(fin) = *slot else {
                continue;
            };
            let init_cap = initial_caps[mi].get(i).copied().flatten();
            let final_cap = match init_cap {
                None => {
                    let cap = if i == 0 {
                        fin.next_fresh
                            .max(super::pool::SlotPool::INITIAL_SLOTS)
                            .next_power_of_two()
                            .min(max_slots)
                    } else {
                        max_slots
                    };
                    Some(cap)
                }
                Some(old_cap) if fin.next_fresh > old_cap => {
                    Some(fin.next_fresh.next_power_of_two().min(max_slots))
                }
                Some(_) => None,
            };
            if let Some(cap) = final_cap {
                plan.modes[mi].block_targets.push((i as u32, cap));
                plan.modes[mi].extra_bytes = plan.modes[mi]
                    .extra_bytes
                    .saturating_add(u64::from(cap).saturating_mul(mode.slot_bytes()));
                if i == 0 {
                    plan.modes[mi].b0_grows_or_created = true;
                }
            }
        }
    }
    plan
}

pub(crate) struct PooledContactPlan {
    pub batch_count: usize,
    pub prepared: Vec<PreparedPooledBatch>,
    pub persistent_runs: Vec<PooledStrokeRun>,
    pub persistent_ops: Vec<PooledBatchOp>,
    pub preview_batches: Vec<PooledPreviewBatch>,
    pub alloc_plan: Option<ContactPacketAllocPlan>,
}

fn classify_tile(
    batch: &DabBatch,
    prepared: &[DabGpu],
    tile: &BrushTile,
    mut pigment: Option<[f32; 3]>,
) -> (bool, Option<[f32; 3]>, bool) {
    let mut has_fed = false;
    let mut mixed = false;
    let mut visit = |global_idx: u32| {
        let Some(local_idx) = global_idx.checked_sub(batch.first_dab) else {
            return;
        };
        let Some(dab) = prepared.get(local_idx as usize) else {
            return;
        };
        if !dab_is_fed(dab.dab.flow, dab.dab.color_rgba_linear[3]) {
            return;
        }
        has_fed = true;
        if batch.style.mode == DabMode::Paint {
            let rgb = [
                dab.dab.color_rgba_linear[0],
                dab.dab.color_rgba_linear[1],
                dab.dab.color_rgba_linear[2],
            ];
            match pigment {
                None => pigment = Some(rgb),
                Some(pinned) if pinned != rgb => mixed = true,
                Some(_) => {}
            }
        }
    };
    if !tile.indices.is_empty() {
        for &idx in &tile.indices {
            visit(idx);
        }
    } else {
        for idx in tile.dabs.clone() {
            visit(idx);
        }
    }
    (has_fed, pigment, mixed)
}

impl PooledContactPlan {
    pub(crate) fn build(
        packet: FramePacket<'_>,
        plans: &[Vec<BrushTile>],
        space: layer_core::color::RgbSpace,
        active_pages: Option<ActiveContactPages<'_>>,
    ) -> Option<Self> {
        if !packet.dab_batches.iter().any(crate::is_pooled_contact_batch) {
            return None;
        }
        let mut prepared = Vec::new();
        let mut persistent_runs = Vec::new();
        let mut persistent_ops: Vec<PooledBatchOp> = Vec::new();
        let mut preview_batches = Vec::new();
        let mut preview_pigments: IdMap<(SourceTarget, StrokeId, [u32; 2]), [f32; 3]> =
            IdMap::default();
        let mut preview_mixed: crate::IdSet<(SourceTarget, StrokeId, [u32; 2])> =
            crate::IdSet::default();
        let mut current: Option<PooledStrokeRun> = None;

        for (batch_index, (batch, tiles)) in packet.dab_batches.iter().zip(plans).enumerate() {
            if !crate::is_pooled_contact_batch(batch) {
                continue;
            }
            let prep_idx = if batch.dab_count > 0 {
                let start = batch.first_dab as usize;
                let end = start.checked_add(batch.dab_count as usize);
                if let Some(slice) = end.and_then(|end| packet.dabs.get(start..end)) {
                    let mut dabs = vec![DabGpu::ZERO; slice.len()];
                    prepare_dry_dabs(&batch.style, space, slice, &mut dabs);
                    let idx = prepared.len();
                    prepared.push(PreparedPooledBatch {
                        batch_index,
                        first_dab: batch.first_dab,
                        dab_count: batch.dab_count,
                        dabs,
                    });
                    Some(idx)
                } else {
                    None
                }
            } else {
                None
            };
            let batch_dabs = prep_idx.map_or(&[][..], |idx| &prepared[idx].dabs);

            match batch.kind {
                DabBatchKind::Persistent => {
                    let continues = current.as_ref().is_some_and(|run| {
                        run.target == batch.target && run.stroke_id == batch.stroke_id && !run.ends
                    });
                    if !continues
                        && let Some(finished) = current.take()
                        && !finished.pages.is_empty()
                    {
                        persistent_runs.push(finished);
                    }
                    let mut op_pages: BTreeMap<[u32; 2], u16> = BTreeMap::new();
                    if !tiles.is_empty() && !batch_dabs.is_empty() {
                        let active_for_stroke = active_pages
                            .as_ref()
                            .filter(|a| a.target == batch.target && a.stroke_id == batch.stroke_id);
                        for tile in tiles {
                            let slot_mask = tile_slot_mask(tile.local);
                            if slot_mask == 0 {
                                continue;
                            }
                            let already_mixed = current
                                .as_ref()
                                .and_then(|run| run.pages.get(&tile.coordinate))
                                .is_some_and(|p| p.mixed)
                                || active_for_stroke
                                    .is_some_and(|a| a.mixed_blocks.contains_key(&tile.coordinate));
                            let existing_pigment = current
                                .as_ref()
                                .and_then(|run| run.pages.get(&tile.coordinate))
                                .and_then(|p| p.pigment)
                                .or_else(|| {
                                    active_for_stroke
                                        .and_then(|a| a.pigments.get(&tile.coordinate).copied())
                                });
                            let (has_fed, pigment, tile_mixed) =
                                classify_tile(batch, batch_dabs, tile, existing_pigment);
                            if !has_fed {
                                continue;
                            }
                            let mixed = already_mixed || tile_mixed;
                            let run = current.get_or_insert_with(|| PooledStrokeRun {
                                target: batch.target,
                                stroke_id: batch.stroke_id,
                                opacity: batch.style.opacity,
                                pages: BTreeMap::new(),
                                ends: false,
                            });
                            let entry = run.pages.entry(tile.coordinate).or_insert(PooledPagePlan {
                                slot_mask: 0,
                                pigment,
                                mixed: false,
                            });
                            entry.slot_mask |= slot_mask;
                            if entry.pigment.is_none() {
                                entry.pigment = pigment;
                            }
                            entry.mixed |= mixed;
                            *op_pages.entry(tile.coordinate).or_insert(0) |= slot_mask;
                        }
                    }
                    let run_index = persistent_runs.len();
                    if !op_pages.is_empty() {
                        persistent_ops.push(PooledBatchOp {
                            batch_index,
                            run_index,
                            target: batch.target,
                            stroke_id: batch.stroke_id,
                            pages: op_pages,
                            ends_stroke: batch.stroke_end,
                        });
                    }
                    if batch.stroke_end
                        && let Some(mut finished) = current.take()
                    {
                        finished.ends = true;
                        if !finished.pages.is_empty() {
                            if let Some(last) = persistent_ops.last_mut()
                                && last.run_index == run_index
                            {
                                last.ends_stroke = true;
                            }
                            persistent_runs.push(finished);
                        }
                    }
                }
                DabBatchKind::Preview => {
                    let stroke_ends = packet.dab_batches.iter().any(|other| {
                        other.kind == DabBatchKind::Persistent
                            && other.stroke_end
                            && other.target == batch.target
                            && other.stroke_id == batch.stroke_id
                    });
                    if stroke_ends || tiles.is_empty() || batch_dabs.is_empty() {
                        continue;
                    }
                    let mut preview_tiles = Vec::new();
                    for (tile_index, tile) in tiles.iter().enumerate() {
                        let slot_mask = tile_slot_mask(tile.local);
                        if slot_mask == 0 {
                            continue;
                        }
                        let key = (batch.target, batch.stroke_id, tile.coordinate);
                        let existing_pigment = preview_pigments.get(&key).copied();
                        let (has_fed, pigment, tile_mixed) =
                            classify_tile(batch, batch_dabs, tile, existing_pigment);
                        if !has_fed {
                            continue;
                        }
                        let mixed = tile_mixed || preview_mixed.contains(&key);
                        if mixed {
                            preview_mixed.insert(key);
                        }
                        if let Some(rgb) = pigment {
                            preview_pigments.entry(key).or_insert(rgb);
                        }
                        preview_tiles.push(PooledPreviewTile {
                            tile_index,
                            coordinate: tile.coordinate,
                            local: tile.local,
                            slot_mask,
                            pigment,
                            mixed,
                        });
                    }
                    if !preview_tiles.is_empty() {
                        preview_batches.push(PooledPreviewBatch {
                            batch_index,
                            target: batch.target,
                            stroke_id: batch.stroke_id,
                            paint: batch.style.mode == DabMode::Paint,
                            tiles: preview_tiles,
                        });
                    }
                }
                DabBatchKind::RasterOperation(_) => {}
            }
        }
        if let Some(finished) = current.take()
            && !finished.pages.is_empty()
        {
            persistent_runs.push(finished);
        }

        Some(Self {
            batch_count: packet.dab_batches.len(),
            prepared,
            persistent_runs,
            persistent_ops,
            preview_batches,
            alloc_plan: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn from_runs(runs: Vec<PooledStrokeRun>) -> Self {
        let persistent_ops = runs
            .iter()
            .enumerate()
            .map(|(i, run)| PooledBatchOp {
                batch_index: i,
                run_index: i,
                target: run.target,
                stroke_id: run.stroke_id,
                pages: run.pages.iter().map(|(&p, pp)| (p, pp.slot_mask)).collect(),
                ends_stroke: run.ends,
            })
            .collect();
        Self {
            batch_count: runs.len(),
            prepared: Vec::new(),
            persistent_runs: runs,
            persistent_ops,
            preview_batches: Vec::new(),
            alloc_plan: None,
        }
    }

    pub(crate) fn has_persistent_work(&self) -> bool {
        !self.persistent_ops.is_empty()
    }

    pub(crate) fn batch_op(&self, batch_index: usize) -> Option<&PooledBatchOp> {
        let pos = self
            .persistent_ops
            .binary_search_by_key(&batch_index, |op| op.batch_index)
            .ok()?;
        Some(&self.persistent_ops[pos])
    }

    pub(crate) fn batch_has_persistent_work(&self, batch_index: usize) -> bool {
        self.batch_op(batch_index).is_some()
    }

    pub(crate) fn preview_scratch_demand(
        &self,
        page_is_mixed: impl Fn(SourceTarget, StrokeId, [u32; 2], Option<[f32; 3]>) -> bool,
    ) -> (u64, u64) {
        let Some(last) = self.preview_batches.last() else {
            return (0, 0);
        };
        let mut page_states: BTreeMap<[u32; 2], _> = BTreeMap::new();
        for batch in &self.preview_batches {
            if batch.target != last.target || batch.stroke_id != last.stroke_id {
                continue;
            }
            for tile in &batch.tiles {
                let entry = page_states
                    .entry(tile.coordinate)
                    .or_insert((tile.pigment, false, batch.paint));
                if entry.0.is_none() {
                    entry.0 = tile.pigment;
                }
                entry.1 |= tile.mixed;
                entry.2 |= batch.paint;
            }
        }
        let mut scalar_pages = 0u64;
        let mut mixed_pages = 0u64;
        for (page, (pigment, tail_mixed, paint)) in page_states {
            let mixed = paint
                && (tail_mixed || page_is_mixed(last.target, last.stroke_id, page, pigment));
            if mixed {
                mixed_pages += 1;
            } else {
                scalar_pages += 1;
            }
        }
        let align_pad = if scalar_pages > 0 && mixed_pages > 0 {
            mixed_pages
                .min(scalar_pages)
                .saturating_mul(CONTACT_MIXED_TIP_ALIGN - CONTACT_TIP_ALIGN)
        } else {
            0
        };
        let wanted = scalar_pages
            .saturating_mul(CONTACT_TIP_PAGE_BYTES)
            .saturating_add(mixed_pages.saturating_mul(CONTACT_MIXED_TIP_PAGE_BYTES))
            .saturating_add(align_pad);
        let min_page = if mixed_pages > 0 {
            CONTACT_MIXED_TIP_PAGE_BYTES
        } else if scalar_pages > 0 {
            CONTACT_TIP_PAGE_BYTES
        } else {
            0
        };
        (wanted, min_page)
    }

    pub(crate) fn prepared_dabs_for(&self, batch_index: usize, batch: &DabBatch) -> Option<&[DabGpu]> {
        let pos = self
            .prepared
            .binary_search_by_key(&batch_index, |entry| entry.batch_index)
            .ok()?;
        let entry = &self.prepared[pos];
        (entry.first_dab == batch.first_dab && entry.dab_count == batch.dab_count)
            .then_some(entry.dabs.as_slice())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PooledTailPage {
    pub local: PixelRect,
    pub slot_mask: u16,
    pub dabs: Range<u32>,
    pub pigment: Option<[f32; 3]>,
}

#[derive(Clone)]
pub(crate) struct PooledTailBatch {
    pub style: DabStyle,
    pub stroke_start: bool,
    pub base_dab_count: u32,
    pub preview_end: Option<u32>,
    pub level_cap: u32,
    pub dabs: Arc<[DabGpu]>,
    pub pages: BTreeMap<[u32; 2], PooledTailPage>,
    pub texture_group: Option<wgpu::BindGroup>,
    pub dabs_buffer: Option<wgpu::Buffer>,
    pub style_group: Option<wgpu::BindGroup>,
}

impl PooledTailBatch {
    fn same_content(&self, other: &Self) -> bool {
        self.stroke_start == other.stroke_start
            && self.base_dab_count == other.base_dab_count
            && self.preview_end == other.preview_end
            && self.level_cap == other.level_cap
            && self.style == other.style
            && self.pages == other.pages
            && crate::dab_bytes(&self.dabs) == crate::dab_bytes(&other.dabs)
    }
}

#[derive(Clone)]
pub(crate) struct PooledContactTail {
    pub id: u64,
    pub batches: Vec<PooledTailBatch>,
    pub level_cap: u32,
    pub pages: BTreeSet<[u32; 2]>,
    pub page_mixed: BTreeSet<[u32; 2]>,
    pub page_rects: IdMap<[u32; 2], PixelRect>,
    pub page_slots: IdMap<[u32; 2], u16>,
    pub page_pigments: IdMap<[u32; 2], [f32; 3]>,
    pub damage: PixelRect,
    pub selection_bind_group: Option<wgpu::BindGroup>,
}

impl PooledContactTail {
    pub(crate) fn build(
        id: u64,
        packet: FramePacket<'_>,
        plan: &PooledContactPlan,
        batch_tiles: &[Vec<BrushTile>],
        dab_upload: &[DabGpu],
    ) -> Option<(SourceTarget, StrokeId, Self)> {
        let last = plan.preview_batches.last()?;
        let (target, stroke_id) = (last.target, last.stroke_id);
        let mut batches = Vec::new();
        let mut level_cap = 8u32;
        let mut pages = BTreeSet::new();
        let mut page_mixed = BTreeSet::new();
        let mut page_rects: IdMap<[u32; 2], PixelRect> = IdMap::default();
        let mut page_slots: IdMap<[u32; 2], u16> = IdMap::default();
        let mut page_pigments: IdMap<[u32; 2], [f32; 3]> = IdMap::default();
        let mut damage = PixelRect::EMPTY;

        for preview_batch in &plan.preview_batches {
            if preview_batch.target != target || preview_batch.stroke_id != stroke_id {
                continue;
            }
            let Some(batch) = packet.dab_batches.get(preview_batch.batch_index) else {
                continue;
            };
            let tiles = batch_tiles
                .get(preview_batch.batch_index)
                .map_or(&[][..], Vec::as_slice);
            let base_start = batch.first_dab as usize;
            let base_end = base_start.saturating_add(batch.dab_count as usize);
            let Some(base_slice) = dab_upload.get(base_start..base_end) else {
                continue;
            };
            let mut tail_dabs = base_slice.to_vec();
            let mut batch_pages = BTreeMap::new();
            for ptile in &preview_batch.tiles {
                let Some(tile) = tiles.get(ptile.tile_index) else {
                    continue;
                };
                if tile.dabs.is_empty() {
                    continue;
                }
                let local_range = if tile.dabs.start >= batch.first_dab
                    && tile.dabs.end <= batch.first_dab + batch.dab_count
                {
                    (tile.dabs.start - batch.first_dab)..(tile.dabs.end - batch.first_dab)
                } else {
                    let Some(repacked) =
                        dab_upload.get(tile.dabs.start as usize..tile.dabs.end as usize)
                    else {
                        continue;
                    };
                    let start = tail_dabs.len() as u32;
                    tail_dabs.extend_from_slice(repacked);
                    start..tail_dabs.len() as u32
                };
                if let Some(rgb) = ptile.pigment {
                    page_pigments.entry(ptile.coordinate).or_insert(rgb);
                }
                if ptile.mixed {
                    page_mixed.insert(ptile.coordinate);
                }
                pages.insert(ptile.coordinate);
                let target_rect = PixelRect::new(
                    ptile.coordinate[0] * PAGE_SIZE + ptile.local.min_x(),
                    ptile.coordinate[1] * PAGE_SIZE + ptile.local.min_y(),
                    ptile.coordinate[0] * PAGE_SIZE + ptile.local.max_x(),
                    ptile.coordinate[1] * PAGE_SIZE + ptile.local.max_y(),
                );
                let rect_entry = page_rects.entry(ptile.coordinate).or_insert(PixelRect::EMPTY);
                *rect_entry = rect_entry.union(target_rect);
                *page_slots.entry(ptile.coordinate).or_insert(0) |= ptile.slot_mask;
                damage = damage.union(target_rect);
                batch_pages.insert(
                    ptile.coordinate,
                    PooledTailPage {
                        local: ptile.local,
                        slot_mask: ptile.slot_mask,
                        dabs: local_range,
                        pigment: ptile.pigment,
                    },
                );
            }
            if batch_pages.is_empty() {
                continue;
            }
            let batch_cap = super::contact_tail_level_cap(std::slice::from_ref(batch), packet.dabs).min(8);
            level_cap = level_cap.min(batch_cap);
            batches.push(PooledTailBatch {
                style: batch.style.clone(),
                stroke_start: batch.stroke_start,
                base_dab_count: batch.dab_count,
                preview_end: batch.preview_end,
                level_cap: batch_cap,
                dabs: Arc::from(tail_dabs),
                pages: batch_pages,
                texture_group: None,
                dabs_buffer: None,
                style_group: None,
            });
        }
        if pages.is_empty() {
            return None;
        }
        Some((
            target,
            stroke_id,
            Self {
                id,
                batches,
                level_cap,
                pages,
                page_mixed,
                page_rects,
                page_slots,
                page_pigments,
                damage,
                selection_bind_group: None,
            },
        ))
    }

    pub(crate) fn same_content(&self, other: &Self) -> bool {
        self.level_cap == other.level_cap
            && self.page_mixed == other.page_mixed
            && self.batches.len() == other.batches.len()
            && self
                .batches
                .iter()
                .zip(&other.batches)
                .all(|(a, b)| a.same_content(b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stamp::pool::{PoolBlockState, PoolState, SlotPool, SlotRef};
    use std::collections::HashSet;

    struct Rng(u64);

    impl Rng {
        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn gen_range(&mut self, upper: u32) -> u32 {
            (self.next_u64() % u64::from(upper)) as u32
        }

        fn gen_bool(&mut self, num: u32, den: u32) -> bool {
            self.gen_range(den) < num
        }
    }

    struct SimBlock {
        capacity: u32,
        max_slots: u32,
        next_fresh: u32,
        free: Vec<u32>,
        reserved: u32,
    }

    impl SimBlock {
        fn new(capacity: u32, max_slots: u32) -> Self {
            Self {
                capacity: capacity.max(1).min(max_slots),
                max_slots,
                next_fresh: 0,
                free: Vec::new(),
                reserved: 0,
            }
        }

        fn state(&self) -> PoolBlockState {
            PoolBlockState {
                reserved: self.reserved,
                next_fresh: self.next_fresh,
                free_len: self.free.len() as u32,
                capacity: self.capacity,
            }
        }

        fn in_use(&self) -> u32 {
            self.next_fresh.saturating_sub(self.free.len() as u32)
        }

        fn alloc_many(&mut self, count: usize) -> Vec<u32> {
            assert!(
                u64::from(self.in_use()) + count as u64 <= u64::from(self.max_slots),
                "simulated block exceeded max_slots"
            );
            let from_free = count.min(self.free.len());
            let fresh_needed = (count - from_free) as u32;
            assert!(
                self.next_fresh + fresh_needed <= self.capacity,
                "unplanned mid-packet growth: next_fresh {} + {} > cap {}",
                self.next_fresh,
                fresh_needed,
                self.capacity
            );
            let mut out = Vec::with_capacity(count);
            for _ in 0..from_free {
                out.push(self.free.pop().unwrap());
            }
            for _ in 0..fresh_needed {
                out.push(self.next_fresh);
                self.next_fresh += 1;
            }
            out
        }

        fn retire(&mut self, slots: &[u32], reserve: u32) {
            self.free.extend_from_slice(slots);
            self.reserved = self.reserved.saturating_sub(reserve);
        }

        fn is_idle(&self) -> bool {
            self.reserved == 0 && self.free.len() as u32 == self.next_fresh
        }

        fn assert_valid(&self) {
            assert!(self.capacity <= self.max_slots);
            assert!(self.next_fresh <= self.capacity);
            assert!(self.reserved <= self.max_slots);
            assert!(self.in_use() <= self.max_slots);
            let unique: HashSet<u32> = self.free.iter().copied().collect();
            assert_eq!(unique.len(), self.free.len(), "duplicate free slots");
        }
    }

    struct SimPool {
        mode: StorageMode,
        max_slots: u32,
        blocks: Vec<Option<SimBlock>>,
    }

    impl SimPool {
        fn new(mode: StorageMode, max_slots: u32) -> Self {
            Self {
                mode,
                max_slots,
                blocks: Vec::new(),
            }
        }

        fn snapshot(&self) -> PoolState {
            PoolState {
                mode: self.mode,
                max_slots: self.max_slots,
                blocks: self
                    .blocks
                    .iter()
                    .map(|b| b.as_ref().map(SimBlock::state))
                    .collect(),
            }
        }

        fn prepare_planned(&mut self, targets: &[(u32, u32)]) -> (u64, Vec<u32>) {
            let mut bytes = 0u64;
            let mut touched = Vec::new();
            for &(block_idx, target_cap) in targets {
                assert!(
                    !touched.contains(&block_idx),
                    "block {block_idx} resized more than once in one packet"
                );
                touched.push(block_idx);
                let idx = block_idx as usize;
                if idx >= self.blocks.len() {
                    self.blocks.resize_with(idx + 1, || None);
                }
                if let Some(block) = self.blocks[idx].as_mut() {
                    assert!(target_cap > block.capacity);
                    block.capacity = target_cap.min(self.max_slots);
                    bytes += u64::from(block.capacity) * self.mode.slot_bytes();
                } else {
                    let cap = target_cap.max(1).min(self.max_slots);
                    self.blocks[idx] = Some(SimBlock::new(cap, self.max_slots));
                    bytes += u64::from(cap) * self.mode.slot_bytes();
                }
            }
            (bytes, touched)
        }

        fn alloc_planned(
            &mut self,
            coords: &[[u32; 2]],
            page_blocks: &mut IdMap<[u32; 2], (u32, u32)>,
            planned: &IdMap<(usize, [u32; 2], StorageMode), u32>,
            run_index: usize,
        ) -> Vec<SlotRef> {
            if coords.is_empty() {
                return Vec::new();
            }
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
                    let chosen = planned[&(run_index, page, self.mode)];
                    new_pages.push((page, chosen));
                    chosen
                };
                *block_counts.entry(b).or_insert(0) += count;
            }
            for &(page, b) in &new_pages {
                let block = self.blocks[b as usize].as_mut().unwrap();
                block.reserved += CONTACT_PAGE_RESERVE;
                assert!(block.reserved <= block.max_slots);
                page_blocks.insert(page, (b, CONTACT_PAGE_RESERVE));
            }
            let mut allocated = BTreeMap::new();
            for (b, count) in block_counts {
                let block = self.blocks[b as usize].as_mut().unwrap();
                allocated.insert(b, block.alloc_many(count));
            }
            let mut cursors: BTreeMap<u32, usize> = BTreeMap::new();
            coords
                .iter()
                .map(|&c| {
                    let b = page_blocks[&[c[0] / 4, c[1] / 4]].0;
                    let cur = cursors.entry(b).or_insert(0);
                    let slot = allocated[&b][*cur];
                    *cur += 1;
                    SlotRef { block: b, slot }
                })
                .collect()
        }

        fn retire_entries(&mut self, slots: &[SlotRef], reserves: &[(u32, u32)]) {
            for &s in slots {
                if let Some(b) = self.blocks.get_mut(s.block as usize).and_then(Option::as_mut) {
                    b.retire(&[s.slot], 0);
                }
            }
            for &(block, res) in reserves {
                if let Some(b) = self.blocks.get_mut(block as usize).and_then(Option::as_mut) {
                    b.retire(&[], res);
                }
            }
        }

        fn release_idle_blocks(&mut self, include_b0: bool) {
            let start = usize::from(!include_b0);
            for slot in self.blocks.iter_mut().skip(start) {
                if slot.as_ref().is_some_and(SimBlock::is_idle) {
                    *slot = None;
                }
            }
            while self.blocks.last().is_some_and(Option::is_none) {
                self.blocks.pop();
            }
        }

        fn assert_valid(&self) {
            for block in self.blocks.iter().flatten() {
                block.assert_valid();
            }
        }
    }

    struct SimStroke {
        target: SourceTarget,
        stroke_id: StrokeId,
        page_blocks: [IdMap<[u32; 2], (u32, u32)>; 2],
        committed_slots: IdMap<[u32; 2], SlotRef>,
        page_pigments: IdMap<[u32; 2], [f32; 3]>,
    }

    impl SimStroke {
        fn new(target: SourceTarget, stroke_id: StrokeId) -> Self {
            Self {
                target,
                stroke_id,
                page_blocks: [IdMap::default(), IdMap::default()],
                committed_slots: IdMap::default(),
                page_pigments: IdMap::default(),
            }
        }

        fn page_mode(&self, page: [u32; 2]) -> Option<StorageMode> {
            if self.page_blocks[1].contains_key(&page) {
                Some(StorageMode::ContactMixed)
            } else if self.page_blocks[0].contains_key(&page) {
                Some(StorageMode::ContactF32)
            } else {
                None
            }
        }

        fn page_mask(&self, page: [u32; 2]) -> u16 {
            let mut mask = 0u16;
            for sy in 0..4u32 {
                for sx in 0..4u32 {
                    if self
                        .committed_slots
                        .contains_key(&[page[0] * 4 + sx, page[1] * 4 + sy])
                    {
                        mask |= 1u16 << (sy * 4 + sx);
                    }
                }
            }
            mask
        }

        fn retire_into(self, pools: &mut [SimPool; 2]) {
            let mut mode_slots: [Vec<SlotRef>; 2] = [Vec::new(), Vec::new()];
            for (&coord, &slot_ref) in &self.committed_slots {
                let page = [coord[0] / 4, coord[1] / 4];
                let mi = usize::from(self.page_blocks[1].contains_key(&page));
                mode_slots[mi].push(slot_ref);
            }
            for mi in 0..2 {
                let reserves: Vec<(u32, u32)> = self.page_blocks[mi].values().copied().collect();
                pools[mi].retire_entries(&mode_slots[mi], &reserves);
            }
        }
    }

    fn slot_coords_from_mask(page: [u32; 2], mask: u16) -> Vec<[u32; 2]> {
        let mut out = Vec::new();
        for bit in 0..16u32 {
            if (mask & (1u16 << bit)) != 0 {
                out.push([page[0] * 4 + (bit & 3), page[1] * 4 + (bit >> 2)]);
            }
        }
        out
    }

    #[test]
    fn plan_contact_allocations_matches_writer_bytes_and_resident_first_randomized() {
        let mut rng = Rng(0x5eed_cafe_beef_1234);
        let target = SourceTarget::Paint(layer_core::authored::PaintHandle::INVALID);
        let palette: [[f32; 3]; 3] = [[0.9, 0.1, 0.1], [0.1, 0.2, 0.9], [0.1, 0.8, 0.2]];
        let caps = [16u32, 32, 48, 64, 96, 128, 256];

        let overflow_plan = plan_contact_allocations(
            [
                PoolState {
                    mode: StorageMode::ContactF32,
                    max_slots: 8,
                    blocks: Vec::new(),
                },
                PoolState {
                    mode: StorageMode::ContactMixed,
                    max_slots: 8,
                    blocks: Vec::new(),
                },
            ],
            &[PooledStrokeRun {
                target,
                stroke_id: StrokeId(1),
                opacity: 1.0,
                pages: BTreeMap::from([(
                    [0, 0],
                    PooledPagePlan {
                        slot_mask: 1,
                        pigment: Some(palette[0]),
                        mixed: false,
                    },
                )]),
                ends: false,
            }],
            &[PooledBatchOp {
                batch_index: 0,
                run_index: 0,
                target,
                stroke_id: StrokeId(1),
                pages: BTreeMap::from([([0, 0], 1)]),
                ends_stroke: false,
            }],
            None,
            |_| None,
        );
        assert!(overflow_plan.overflow);
        assert_eq!(overflow_plan.extra_bytes(), u64::MAX);

        let mut two_hole_case_hit = false;
        let mut resident_zero_case_hit = false;
        let mut b0_single_growth_two_batch_hit = false;
        let mut promotion_case_hit = false;

        for trial in 0..320u32 {
            let max_scalar = caps[rng.gen_range(caps.len() as u32) as usize];
            let max_mixed = caps[rng.gen_range(caps.len() as u32) as usize];
            let mut pools = [
                SimPool::new(StorageMode::ContactF32, max_scalar),
                SimPool::new(StorageMode::ContactMixed, max_mixed),
            ];
            let mut active: Option<SimStroke> = None;
            let mut background: Vec<SimStroke> = Vec::new();
            let mut next_stroke_id = 1u64;

            for _step in 0..14u32 {
                if !background.is_empty() && rng.gen_bool(1, 2) {
                    let drop_idx = rng.gen_range(background.len() as u32) as usize;
                    let old = background.swap_remove(drop_idx);
                    old.retire_into(&mut pools);
                    let release_b0 = rng.gen_bool(2, 3);
                    pools[0].release_idle_blocks(release_b0);
                    pools[1].release_idle_blocks(release_b0);
                }

                let batch_count = 1 + rng.gen_range(3) as usize;
                let mut runs: Vec<PooledStrokeRun> = Vec::new();
                let mut ops: Vec<PooledBatchOp> = Vec::new();
                let mut cur_run: Option<PooledStrokeRun> = None;
                let mut cur_stroke_id = active
                    .as_ref()
                    .filter(|_| rng.gen_bool(3, 4))
                    .map(|a| a.stroke_id)
                    .unwrap_or_else(|| {
                        let id = StrokeId(next_stroke_id);
                        next_stroke_id += 1;
                        id
                    });

                for batch_index in 0..batch_count {
                    if batch_index > 0 && rng.gen_bool(1, 3) {
                        if let Some(mut finished) = cur_run.take() {
                            finished.ends = true;
                            if let Some(last) = ops.last_mut()
                                && last.run_index == runs.len()
                            {
                                last.ends_stroke = true;
                            }
                            runs.push(finished);
                        }
                        cur_stroke_id = StrokeId(next_stroke_id);
                        next_stroke_id += 1;
                    }

                    let page_count = 1 + rng.gen_range(8) as usize;
                    let mut op_pages: BTreeMap<[u32; 2], u16> = BTreeMap::new();
                    let active_matches = active
                        .as_ref()
                        .filter(|a| a.stroke_id == cur_stroke_id && runs.is_empty());

                    for _ in 0..page_count {
                        let page = [rng.gen_range(12), rng.gen_range(4)];
                        let mask = (rng.next_u64() as u16).max(1);
                        let color = palette[rng.gen_range(palette.len() as u32) as usize];
                        let force_mixed = rng.gen_bool(1, 5);
                        let run = cur_run.get_or_insert_with(|| PooledStrokeRun {
                            target,
                            stroke_id: cur_stroke_id,
                            opacity: 0.85,
                            pages: BTreeMap::new(),
                            ends: false,
                        });
                        let already_mixed = run.pages.get(&page).is_some_and(|p| p.mixed)
                            || active_matches.is_some_and(|a| a.page_blocks[1].contains_key(&page));
                        let prev_rgb = run
                            .pages
                            .get(&page)
                            .and_then(|p| p.pigment)
                            .or_else(|| {
                                active_matches.and_then(|a| a.page_pigments.get(&page).copied())
                            });
                        let mixed =
                            already_mixed || force_mixed || prev_rgb.is_some_and(|p| p != color);
                        let entry = run.pages.entry(page).or_insert(PooledPagePlan {
                            slot_mask: 0,
                            pigment: Some(color),
                            mixed: false,
                        });
                        entry.slot_mask |= mask;
                        entry.mixed |= mixed;
                        *op_pages.entry(page).or_insert(0) |= mask;
                    }

                    let ends = batch_index + 1 == batch_count && rng.gen_bool(1, 3);
                    let run_index = runs.len();
                    ops.push(PooledBatchOp {
                        batch_index,
                        run_index,
                        target,
                        stroke_id: cur_stroke_id,
                        pages: op_pages,
                        ends_stroke: ends,
                    });
                    if ends && let Some(mut finished) = cur_run.take() {
                        finished.ends = true;
                        runs.push(finished);
                    }
                }
                if let Some(finished) = cur_run.take() {
                    runs.push(finished);
                }

                let snapshots = [pools[0].snapshot(), pools[1].snapshot()];
                for s in &snapshots {
                    let holes = s.blocks.iter().filter(|b| b.is_none()).count();
                    let residents = s.blocks.iter().filter(|b| b.is_some()).count();
                    if holes >= 2 && residents >= 2 {
                        two_hole_case_hit = true;
                    }
                }

                let active_identity = active.as_ref().map(|a| (a.target, a.stroke_id));
                let alloc_plan = plan_contact_allocations(
                    snapshots.clone(),
                    &runs,
                    &ops,
                    active_identity,
                    |page| {
                        let a = active.as_ref()?;
                        let mode = a.page_mode(page)?;
                        let mi = usize::from(mode.is_contact_mixed());
                        let block_idx = a.page_blocks[mi].get(&page)?.0;
                        Some((mode, block_idx, a.page_mask(page)))
                    },
                );
                assert!(!alloc_plan.overflow, "trial {trial}: unexpected overflow");

                for mi in 0..2 {
                    let mut sim_res: Vec<PoolBlockState> =
                        snapshots[mi].blocks.iter().flatten().copied().collect();
                    let mut all_fit_resident_without_growth = !sim_res.is_empty();
                    let mut seen_pages: HashSet<(usize, [u32; 2])> = HashSet::new();
                    let mut active_still_live = true;
                    for op in &ops {
                        if active_identity.is_some_and(|id| id != (op.target, op.stroke_id)) {
                            active_still_live = false;
                        }
                        let run = &runs[op.run_index];
                        for &page in op.pages.keys() {
                            let pp = &run.pages[&page];
                            if usize::from(pp.mixed) != mi {
                                continue;
                            }
                            let existing_same = active_still_live
                                && active_identity == Some((op.target, op.stroke_id))
                                && active
                                    .as_ref()
                                    .is_some_and(|a| a.page_blocks[mi].contains_key(&page));
                            if existing_same || !seen_pages.insert((op.run_index, page)) {
                                continue;
                            }
                            let total_new = if mi == 1
                                && active_still_live
                                && active_identity == Some((op.target, op.stroke_id))
                                && active
                                    .as_ref()
                                    .is_some_and(|a| a.page_blocks[0].contains_key(&page))
                            {
                                (active.as_ref().unwrap().page_mask(page) | pp.slot_mask)
                                    .count_ones()
                            } else {
                                pp.slot_mask.count_ones()
                            };
                            if let Some(b) = sim_res.iter_mut().find(|b| {
                                b.reserved + CONTACT_PAGE_RESERVE <= snapshots[mi].max_slots
                                    && b.in_use() + total_new <= snapshots[mi].max_slots
                            }) {
                                b.reserved += CONTACT_PAGE_RESERVE;
                                b.alloc_slots(total_new);
                                if b.next_fresh > b.capacity {
                                    all_fit_resident_without_growth = false;
                                }
                            } else {
                                all_fit_resident_without_growth = false;
                            }
                        }
                        if op.ends_stroke {
                            active_still_live = false;
                        }
                    }
                    let has_existing_additions = snapshots[mi].blocks.iter().flatten().any(|b| {
                        b.next_fresh == b.capacity && b.free_len == 0
                    });
                    if all_fit_resident_without_growth
                        && !has_existing_additions
                        && snapshots[mi].blocks.iter().any(Option::is_none)
                        && alloc_plan.modes[mi].mode_used
                    {
                        assert_eq!(
                            alloc_plan.modes[mi].extra_bytes, 0,
                            "trial {trial}: pages fitting resident blocks must ask for 0 bytes even with released holes"
                        );
                        resident_zero_case_hit = true;
                    }
                }

                let mut writer_bytes = 0u64;
                let prev_b0_cap = [
                    pools[0].blocks.first().and_then(Option::as_ref).map(|b| b.capacity),
                    pools[1].blocks.first().and_then(Option::as_ref).map(|b| b.capacity),
                ];
                for mi in 0..2 {
                    let (bytes, _) = pools[mi].prepare_planned(&alloc_plan.modes[mi].block_targets);
                    writer_bytes += bytes;
                }
                if ops.len() >= 2
                    && (0..2).any(|mi| {
                        prev_b0_cap[mi].is_some_and(|old| {
                            pools[mi]
                                .blocks
                                .first()
                                .and_then(Option::as_ref)
                                .is_some_and(|b| b.capacity > old)
                        })
                    })
                {
                    b0_single_growth_two_batch_hit = true;
                }

                struct PendingRetire {
                    slots: Vec<SlotRef>,
                    reserves: Vec<(u32, u32)>,
                }
                struct PromoOldEntries {
                    entries: Vec<([u32; 2], SlotRef)>,
                    reserve: (u32, u32),
                }
                let mut pending_retires: Vec<PendingRetire> = Vec::new();
                for op in &ops {
                    let run = &runs[op.run_index];
                    let need_new = active
                        .as_ref()
                        .is_none_or(|a| a.target != op.target || a.stroke_id != op.stroke_id);
                    if need_new {
                        if let Some(old) = active.take() {
                            background.push(old);
                        }
                        active = Some(SimStroke::new(op.target, op.stroke_id));
                    }
                    let stroke = active.as_mut().unwrap();
                    let mut missing_scalar = Vec::new();
                    let mut promoting_pages = Vec::new();
                    let mut missing_mixed = Vec::new();
                    for (&page, &mask) in &op.pages {
                        let pp = &run.pages[&page];
                        let coords = slot_coords_from_mask(page, mask);
                        if pp.mixed {
                            if stroke.page_blocks[0].contains_key(&page) {
                                promoting_pages.push(page);
                            }
                            for c in coords {
                                if !stroke.committed_slots.contains_key(&c) {
                                    missing_mixed.push(c);
                                }
                            }
                        } else {
                            for c in coords {
                                if !stroke.committed_slots.contains_key(&c) {
                                    missing_scalar.push(c);
                                }
                            }
                        }
                        if let Some(rgb) = pp.pigment {
                            stroke.page_pigments.entry(page).or_insert(rgb);
                        }
                    }
                    let mut mixed_alloc_coords = Vec::new();
                    let mut promo_old_entries: Vec<PromoOldEntries> = Vec::new();
                    for page in promoting_pages {
                        promotion_case_hit = true;
                        let mut old_entries = Vec::new();
                        for sy in 0..4u32 {
                            for sx in 0..4u32 {
                                let coord = [page[0] * 4 + sx, page[1] * 4 + sy];
                                if let Some(&old_ref) = stroke.committed_slots.get(&coord) {
                                    old_entries.push((coord, old_ref));
                                    mixed_alloc_coords.push(coord);
                                }
                            }
                        }
                        let old_reserve = stroke.page_blocks[0].remove(&page).unwrap();
                        promo_old_entries.push(PromoOldEntries {
                            entries: old_entries,
                            reserve: old_reserve,
                        });
                    }
                    let promote_count = mixed_alloc_coords.len();
                    mixed_alloc_coords.extend(missing_mixed.iter().copied());

                    let alloc_scalar = pools[0].alloc_planned(
                        &missing_scalar,
                        &mut stroke.page_blocks[0],
                        &alloc_plan.page_blocks,
                        op.run_index,
                    );
                    let alloc_mixed = pools[1].alloc_planned(
                        &mixed_alloc_coords,
                        &mut stroke.page_blocks[1],
                        &alloc_plan.page_blocks,
                        op.run_index,
                    );
                    let (promoted_slots, fresh_mixed_slots) = alloc_mixed.split_at(promote_count);
                    let mut cursor = 0usize;
                    let mut ret_slots = Vec::new();
                    let mut ret_reserves = Vec::new();
                    for promo in promo_old_entries {
                        let count = promo.entries.len();
                        for (&(coord, old_ref), &new_ref) in
                            promo.entries.iter().zip(&promoted_slots[cursor..cursor + count])
                        {
                            ret_slots.push(old_ref);
                            stroke.committed_slots.insert(coord, new_ref);
                        }
                        cursor += count;
                        ret_reserves.push(promo.reserve);
                    }
                    if !ret_slots.is_empty() || !ret_reserves.is_empty() {
                        pending_retires.push(PendingRetire {
                            slots: ret_slots,
                            reserves: ret_reserves,
                        });
                    }
                    for (coord, slot_ref) in missing_scalar.into_iter().zip(alloc_scalar) {
                        stroke.committed_slots.insert(coord, slot_ref);
                    }
                    for (coord, &slot_ref) in missing_mixed.into_iter().zip(fresh_mixed_slots) {
                        stroke.committed_slots.insert(coord, slot_ref);
                    }
                    if op.ends_stroke {
                        let finished = active.take().unwrap();
                        background.push(finished);
                    }
                }

                assert_eq!(
                    writer_bytes,
                    alloc_plan.extra_bytes(),
                    "trial {trial}: writer bytes must equal planned bytes"
                );
                for retire in pending_retires {
                    pools[0].retire_entries(&retire.slots, &retire.reserves);
                }
                pools[0].assert_valid();
                pools[1].assert_valid();
            }

            if let Some(a) = active.take() {
                a.retire_into(&mut pools);
            }
            for old in background.drain(..) {
                old.retire_into(&mut pools);
            }
            pools[0].release_idle_blocks(true);
            pools[1].release_idle_blocks(true);
            assert!(pools[0].blocks.is_empty());
            assert!(pools[1].blocks.is_empty());
        }

        assert!(two_hole_case_hit, "randomized test must cover two released block groups");
        assert!(resident_zero_case_hit, "randomized test must cover resident-first 0-byte reuse over holes");
        assert!(b0_single_growth_two_batch_hit, "randomized test must cover multi-batch block 0 pre-sizing");
        assert!(promotion_case_hit, "randomized test must cover ContactF32 -> ContactMixed promotion");

        let hole_pools = [
            PoolState {
                mode: StorageMode::ContactF32,
                max_slots: 64,
                blocks: vec![
                    None,
                    Some(PoolBlockState {
                        reserved: 16,
                        next_fresh: 16,
                        free_len: 0,
                        capacity: 64,
                    }),
                    None,
                    Some(PoolBlockState {
                        reserved: 32,
                        next_fresh: 32,
                        free_len: 0,
                        capacity: 64,
                    }),
                ],
            },
            PoolState {
                mode: StorageMode::ContactMixed,
                max_slots: 64,
                blocks: Vec::new(),
            },
        ];
        let hole_run = PooledStrokeRun {
            target,
            stroke_id: StrokeId(99),
            opacity: 1.0,
            pages: BTreeMap::from([
                ([0, 0], PooledPagePlan { slot_mask: 0b0011, pigment: Some(palette[0]), mixed: false }),
                ([1, 0], PooledPagePlan { slot_mask: 0b0011, pigment: Some(palette[0]), mixed: false }),
                ([2, 0], PooledPagePlan { slot_mask: 0b0011, pigment: Some(palette[0]), mixed: false }),
                ([3, 0], PooledPagePlan { slot_mask: 0b0011, pigment: Some(palette[0]), mixed: false }),
                ([4, 0], PooledPagePlan { slot_mask: 0b0011, pigment: Some(palette[0]), mixed: false }),
            ]),
            ends: false,
        };
        let hole_op = PooledBatchOp {
            batch_index: 0,
            run_index: 0,
            target,
            stroke_id: StrokeId(99),
            pages: hole_run.pages.iter().map(|(&p, pp)| (p, pp.slot_mask)).collect(),
            ends_stroke: false,
        };
        let hole_plan = plan_contact_allocations(hole_pools, &[hole_run], &[hole_op], None, |_| None);
        assert_eq!(hole_plan.extra_bytes(), 0);
        assert!(hole_plan.modes[0].block_targets.is_empty());
        assert_eq!(hole_plan.page_blocks[&(0, [0, 0], StorageMode::ContactF32)], 1);
        assert_eq!(hole_plan.page_blocks[&(0, [1, 0], StorageMode::ContactF32)], 1);
        assert_eq!(hole_plan.page_blocks[&(0, [2, 0], StorageMode::ContactF32)], 1);
        assert_eq!(hole_plan.page_blocks[&(0, [3, 0], StorageMode::ContactF32)], 3);
        assert_eq!(hole_plan.page_blocks[&(0, [4, 0], StorageMode::ContactF32)], 3);

        let b0_growth_pools = [
            PoolState {
                mode: StorageMode::ContactF32,
                max_slots: 512,
                blocks: vec![Some(PoolBlockState {
                    reserved: 64,
                    next_fresh: 60,
                    free_len: 0,
                    capacity: 64,
                })],
            },
            PoolState {
                mode: StorageMode::ContactMixed,
                max_slots: 512,
                blocks: Vec::new(),
            },
        ];
        let mut two_batch_pages = BTreeMap::new();
        let mut b0_pages = BTreeMap::new();
        let mut b1_pages = BTreeMap::new();
        for x in 0..2u32 {
            two_batch_pages.insert(
                [x, 0],
                PooledPagePlan { slot_mask: 0xffff, pigment: Some(palette[0]), mixed: false },
            );
            b0_pages.insert([x, 0], 0xffff);
        }
        for x in 2..7u32 {
            two_batch_pages.insert(
                [x, 0],
                PooledPagePlan { slot_mask: 0xffff, pigment: Some(palette[0]), mixed: false },
            );
            b1_pages.insert([x, 0], 0xffff);
        }
        let two_batch_run = PooledStrokeRun {
            target,
            stroke_id: StrokeId(100),
            opacity: 1.0,
            pages: two_batch_pages,
            ends: false,
        };
        let two_batch_ops = [
            PooledBatchOp {
                batch_index: 0,
                run_index: 0,
                target,
                stroke_id: StrokeId(100),
                pages: b0_pages,
                ends_stroke: false,
            },
            PooledBatchOp {
                batch_index: 1,
                run_index: 0,
                target,
                stroke_id: StrokeId(100),
                pages: b1_pages,
                ends_stroke: false,
            },
        ];
        let b0_plan =
            plan_contact_allocations(b0_growth_pools, &[two_batch_run], &two_batch_ops, None, |_| None);
        assert_eq!(b0_plan.modes[0].block_targets, vec![(0, 256)]);
        assert_eq!(b0_plan.extra_bytes(), 256 * StorageMode::ContactF32.slot_bytes());
        assert_eq!(SlotPool::INITIAL_SLOTS, 64);
    }
}
