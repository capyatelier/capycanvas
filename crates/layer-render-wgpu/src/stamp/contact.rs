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

pub(crate) struct PooledContactPlan {
    pub batch_count: usize,
    pub prepared: Vec<PreparedPooledBatch>,
    pub persistent_runs: Vec<PooledStrokeRun>,
    pub persistent_batches: Vec<usize>,
    pub preview_batches: Vec<PooledPreviewBatch>,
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
        let mut persistent_batches = Vec::new();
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
                    let mut batch_has_fed = false;
                    if !tiles.is_empty() && !batch_dabs.is_empty() {
                        let run = current.get_or_insert_with(|| PooledStrokeRun {
                            target: batch.target,
                            stroke_id: batch.stroke_id,
                            opacity: batch.style.opacity,
                            pages: BTreeMap::new(),
                            ends: false,
                        });
                        let active_for_stroke = active_pages
                            .as_ref()
                            .filter(|a| a.target == batch.target && a.stroke_id == batch.stroke_id);
                        for tile in tiles {
                            let slot_mask = tile_slot_mask(tile.local);
                            if slot_mask == 0 {
                                continue;
                            }
                            let already_mixed = run
                                .pages
                                .get(&tile.coordinate)
                                .is_some_and(|p| p.mixed)
                                || active_for_stroke
                                    .is_some_and(|a| a.mixed_blocks.contains_key(&tile.coordinate));
                            let existing_pigment = run
                                .pages
                                .get(&tile.coordinate)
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
                            batch_has_fed = true;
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
                        }
                    }
                    if batch_has_fed {
                        persistent_batches.push(batch_index);
                    }
                    if batch.stroke_end
                        && let Some(mut finished) = current.take()
                    {
                        finished.ends = true;
                        if !finished.pages.is_empty() {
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
            persistent_batches,
            preview_batches,
        })
    }

    pub(crate) fn has_persistent_work(&self) -> bool {
        !self.persistent_runs.is_empty()
    }

    pub(crate) fn batch_has_persistent_work(&self, batch_index: usize) -> bool {
        self.persistent_batches.binary_search(&batch_index).is_ok()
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
