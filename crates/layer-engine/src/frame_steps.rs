use layer_core::{Document, Point, RasterOperationKind, Rect};
use layer_render::{Dab, DabBatch, DabBatchKind, DabStyle};
use std::borrow::Cow;

pub(super) const MIN_CELLS: u64 = 4 << 20;
pub(super) const MAX_CELLS: u64 = 128 << 20;

#[derive(Clone, Debug, Default)]
pub(super) struct WetPending {
    pub last_dab: Option<Dab>,
    pub pending: Vec<Dab>,
    exchanged: u32,
}

impl WetPending {
    pub fn push(&mut self, style: &DabStyle, slice: &[Dab], extent: [u32; 2], flush_tail: bool) -> Vec<Dab> {
        if !slice.is_empty() {
            self.pending.extend(
                layer_render::stamp_expand_wet_dabs(style, slice, &mut self.last_dab)
                    .into_iter()
                    .filter_map(|dab| layer_render::stamp_wet_valid_dab(style, dab, extent)),
            );
        }
        let take = if flush_tail {
            self.pending.len()
        } else {
            layer_render::stamp_wet_dispatch_len(self.pending.len(), style.wet_microbatch_k(), self.exchanged)
        };
        if take == 0 {
            return Vec::new();
        }
        let mut out = self.pending.split_off(take);
        std::mem::swap(&mut out, &mut self.pending);
        self.exchanged = self.exchanged.saturating_add(take as u32);
        out
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PaintGrant {
    pub cells: u64,
}

impl Default for PaintGrant {
    fn default() -> Self {
        Self { cells: MIN_CELLS }
    }
}

impl PaintGrant {
    pub fn observe(&mut self, cells: u64, gpu_ms: f64) {
        if cells.saturating_mul(4) < self.cells.saturating_mul(3) {
            return;
        }
        if gpu_ms > 100. {
            self.cells = (cells as f64 * 100. / gpu_ms) as u64;
        } else if gpu_ms < 50. {
            self.cells = self.cells.saturating_mul(2).min(MAX_CELLS);
        }
        self.cells = self.cells.max(MIN_CELLS);
    }
}

fn is_wet_persistent(batch: &DabBatch) -> bool {
    batch.kind == DabBatchKind::Persistent && batch.style.stamp_wet_mix() && !batch.target.is_coverage()
}

pub(super) fn paint_work(document: &Document, batches: &[DabBatch], dabs: &[Dab]) -> u64 {
    layer_render::paint_work(batches, dabs, |target| document.target_extent(target))
}

#[derive(Default)]
pub(super) struct WashInterval {
    visits: u64,
    time: f32,
    travel: f32,
    count: usize,
}

impl WashInterval {
    pub fn accept(&mut self, diameter: f32, dabs: &[Dab]) -> bool {
        for dab in dabs {
            let diameter = diameter.max(2. * dab.radii[0].max(dab.radii[1]));
            let groups = |motion: f32| (((diameter + motion.abs()) / 32.).ceil() as u32).saturating_add(1);
            self.visits = self.visits.saturating_add(u64::from(groups(dab.motion[0])) * u64::from(groups(dab.motion[1])));
            self.time += dab.previous_contact[0].max(0.);
            self.travel += dab.motion[0].hypot(dab.motion[1]);
        }
        self.count += dabs.len();
        self.count >= layer_render::MAX_WATERCOLOR_INTERVAL_DABS
            || self.visits >= 16_384 && (self.time >= 1. / 60. || self.travel >= 256.)
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct FrameSteps {
    batch: usize,
    dab_offset: u32,
    cursor: Option<[u32; 2]>,
}

impl FrameSteps {
    const SIDE: u32 = 1024;

    pub fn new(document: &Document, batches: &[DabBatch], dabs: &[Dab], grant: u64) -> Option<Self> {
        let bake = dabs.is_empty() && batches.iter().any(|batch| Self::is_bake(document, batch) && (
            batch.damage.max.x - batch.damage.min.x > Self::SIDE as f32
                || batch.damage.max.y - batch.damage.min.y > Self::SIDE as f32
        ));
        (bake || paint_work(document, batches, dabs) > grant.saturating_mul(2)).then(Self::default)
    }

    fn is_bake(document: &Document, batch: &DabBatch) -> bool {
        let DabBatchKind::RasterOperation(index) = batch.kind else { return false; };
        document.target_operations(batch.target)
            .and_then(|operations| operations.get(index as usize)).is_some_and(|operation| matches!(operation.kind,
                RasterOperationKind::Bake { .. } | RasterOperationKind::FrequencyDetail { .. }))
    }

    fn following(end: usize, batches: &[DabBatch]) -> Option<Self> {
        (end < batches.len()).then_some(Self { batch: end, dab_offset: 0, cursor: None })
    }

    pub fn next<'a>(
        self,
        document: &Document,
        batches: &'a [DabBatch],
        dabs: &[Dab],
        grant: u64,
    ) -> (Cow<'a, [DabBatch]>, Option<Self>) {
        let batch = &batches[self.batch];
        if Self::is_bake(document, batch) {
            let mut batch = batch.clone();
            let extent = document.target_extent(batch.target);
            let min = [batch.damage.min.x, batch.damage.min.y].map(|v| v.max(0.) as u32 / 256 * 256);
            let max = [batch.damage.max.x.ceil() as u32, batch.damage.max.y.ceil() as u32];
            let max = [max[0].div_ceil(256).saturating_mul(256).min(extent[0]), max[1].div_ceil(256).saturating_mul(256).min(extent[1])];
            let [x, y] = self.cursor.unwrap_or(min);
            let end = [x.saturating_add(Self::SIDE).min(max[0]), y.saturating_add(Self::SIDE).min(max[1])];
            batch.damage = Rect { min: Point { x: x as f32, y: y as f32 }, max: Point { x: end[0] as f32, y: end[1] as f32 } };
            let next = if end[0] < max[0] {
                Some(Self { cursor: Some([end[0], y]), ..self })
            } else if end[1] < max[1] {
                Some(Self { cursor: Some([min[0], end[1]]), ..self })
            } else {
                Self::following(self.batch + 1, batches)
            };
            return (Cow::Owned(vec![batch]), next);
        }
        if matches!(batch.kind, DabBatchKind::RasterOperation(_)) {
            return (
                Cow::Borrowed(&batches[self.batch..self.batch + 1]),
                Self::following(self.batch + 1, batches),
            );
        }
        if is_wet_persistent(batch) {
            let slice_start = batch.first_dab as usize + self.dab_offset as usize;
            let remaining = batch.dab_count.saturating_sub(self.dab_offset) as usize;
            let exchanged = batch.first_stroke_dab.saturating_add(u64::from(self.dab_offset)) as u32;
            let (taken, _) = layer_render::stamp_wet_work(
                &batch.style,
                &dabs[slice_start..slice_start + remaining],
                document.target_extent(batch.target),
                exchanged,
                Some(grant),
            );
            let end_offset = self.dab_offset.saturating_add(taken as u32);
            let sliced = DabBatch {
                stroke_start: batch.stroke_start && self.dab_offset == 0,
                stroke_end: batch.stroke_end && end_offset >= batch.dab_count,
                first_dab: batch.first_dab.saturating_add(self.dab_offset),
                dab_count: taken as u32,
                first_stroke_dab: batch.first_stroke_dab.saturating_add(u64::from(self.dab_offset)),
                damage: super::damage_for_dabs(&dabs[slice_start..slice_start + taken]),
                ..batch.clone()
            };
            let mut out = vec![sliced];
            let next = if end_offset < batch.dab_count {
                Some(Self { batch: self.batch, dab_offset: end_offset, cursor: None })
            } else {
                let rest = &batches[self.batch + 1..];
                if !rest.is_empty() && rest.iter().all(|b| b.kind == DabBatchKind::Preview) {
                    out.extend_from_slice(rest);
                    None
                } else {
                    Self::following(self.batch + 1, batches)
                }
            };
            return (Cow::Owned(out), next);
        }
        let mut cells = 0u64;
        let mut end = self.batch;
        while let Some(next_batch) = batches.get(end).filter(|b| {
            !matches!(b.kind, DabBatchKind::RasterOperation(_)) && !is_wet_persistent(b)
        }) {
            let more = paint_work(document, std::slice::from_ref(next_batch), dabs);
            if end > self.batch && cells.saturating_add(more) > grant {
                break;
            }
            cells = cells.saturating_add(more);
            end += 1;
        }
        (Cow::Borrowed(&batches[self.batch..end]), Self::following(end, batches))
    }
}
