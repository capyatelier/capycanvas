use layer_core::{Document, Point, RasterOperationKind, Rect};
use layer_render::{Dab, DabBatch, DabBatchKind, DabStyle};
use std::borrow::Cow;

pub(super) const MIN_CELLS: u64 = 4 << 20;
pub(super) const MAX_CELLS: u64 = 128 << 20;
pub(super) const LIVE_PREVIEW_MIN_CELLS: u64 = 64 << 10;
pub(super) const LIVE_PREVIEW_INITIAL_CELLS: u64 = 256 << 10;

#[derive(Clone, Debug, Default)]
pub(super) struct WetPending {
    pub last_dab: Option<Dab>,
    pub pending: Vec<Dab>,
    pair_pending: Option<Dab>,
    pair_started: bool,
    exchanged: u32,
}

impl WetPending {
    pub fn tail_len(&self) -> usize {
        self.pending.len() + usize::from(self.pair_pending.is_some())
    }

    fn push_span(&mut self, style: &DabStyle, down: (f32, [[f32; 4]; 2]), span: &[Dab], extent: [u32; 2], flush: bool) {
        let expanded: Vec<Dab> = if span.is_empty() {
            Vec::new()
        } else {
            layer_render::stamp_expand_wet_dabs(style, span, &mut self.last_dab)
                .into_iter()
                .map(|dab| layer_render::stamp_hairline(dab, style, 0))
                .filter(|dab| style.placements(*dab).any(|copy| layer_render::stamp_wet_valid_dab(style, copy, extent).is_some()))
                .collect()
        };
        self.pending.extend(layer_render::stamp_pair_wet_dabs(
            style, down.0, down.1, &expanded, &mut self.pair_pending, &mut self.pair_started, flush,
        ));
    }

    pub fn push(&mut self, style: &DabStyle, down: (f32, [[f32; 4]; 2]), slice: &[Dab], extent: [u32; 2], flush_tail: bool) -> Vec<Dab> {
        let mut second_hits = Vec::new();
        let mut from = 0;
        for (i, &dab) in slice.iter().enumerate() {
            if dab.is_second_tip() {
                second_hits.push(dab);
            } else if dab.live.run_start
                && (from < i || self.last_dab.is_some() || self.pair_pending.is_some() || self.pair_started)
            {
                self.push_span(style, down, &slice[from..i], extent, true);
                (self.last_dab, self.pair_started) = (None, false);
                from = i;
            }
        }
        if from < slice.len() || flush_tail {
            self.push_span(style, down, &slice[from..], extent, flush_tail);
        }
        let take = if flush_tail {
            self.pending.len()
        } else {
            layer_render::stamp_wet_dispatch_len(self.pending.len(), style.wet_microbatch_k(), self.exchanged)
        };
        if take == 0 {
            return second_hits;
        }
        let mut out = self.pending.split_off(take);
        std::mem::swap(&mut out, &mut self.pending);
        self.exchanged = self.exchanged.saturating_add(take as u32);
        out.extend(second_hits);
        out
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PaintGrant {
    pub cells: u64,
    min_cells: u64,
    max_cells: u64,
    pub target_ms: f64,
    adapt_underfilled: bool,
}

impl Default for PaintGrant {
    fn default() -> Self {
        Self { cells: MIN_CELLS, min_cells: MIN_CELLS, max_cells: MAX_CELLS, target_ms: 100., adapt_underfilled: false }
    }
}

impl PaintGrant {
    pub const fn live_preview() -> Self {
        Self {
            cells: LIVE_PREVIEW_INITIAL_CELLS,
            min_cells: LIVE_PREVIEW_MIN_CELLS,
            max_cells: layer_render::LIVE_EDIT_PREVIEW_PAIRS,
            target_ms: 250. / 60.,
            adapt_underfilled: true,
        }
    }

    pub fn observe(&mut self, cells: u64, gpu_ms: f64) {
        let full = cells.saturating_mul(4) >= self.cells.saturating_mul(3);
        if !full && !self.adapt_underfilled {
            return;
        }
        if gpu_ms > self.target_ms && cells > 0 {
            let scaled = (cells as f64 * self.target_ms / gpu_ms) as u64;
            if full || scaled < self.cells {
                self.cells = scaled;
            }
        } else if full && gpu_ms < self.target_ms * 0.5 {
            self.cells = self.cells.saturating_mul(2).min(self.max_cells);
        }
        self.cells = self.cells.clamp(self.min_cells, self.max_cells);
    }
}

fn is_wet_stamp(batch: &DabBatch) -> bool {
    batch.style.stamp_wet_mix() && !batch.target.is_coverage()
}

fn is_split_stamp(batch: &DabBatch, pair_limit: Option<u64>) -> bool {
    match pair_limit {
        None => batch.kind == DabBatchKind::Persistent && is_wet_stamp(batch),
        Some(_) => batch.dab_count > 0
            && matches!(batch.kind, DabBatchKind::Persistent | DabBatchKind::Preview)
            && batch.style.is_stamp(),
    }
}

fn is_journal_end(batch: &DabBatch) -> bool {
    batch.kind == DabBatchKind::Persistent
        && batch.style.uses_stamp_storage()
        && batch.stroke_end
}

fn is_pooled_start(batch: &DabBatch) -> bool {
    !matches!(batch.kind, DabBatchKind::RasterOperation(_))
        && batch.style.pooled_contact
        && batch.stroke_start
}

pub(super) fn has_completed_material_edit(batches: &[DabBatch]) -> bool {
    batches.iter().any(|b| {
        matches!(b.kind, DabBatchKind::RasterOperation(_))
            || (b.kind == DabBatchKind::Persistent
                && !b.style.uses_stamp_storage()
                && b.stroke_end)
    })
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
            let diameter = (diameter * dab.live.size_scale).max(2. * dab.radii[0].max(dab.radii[1]));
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
    resume: Option<(u32, layer_render::StampCursor)>,
    pair_limit: Option<u64>,
    bake_cursor: Option<[u32; 2]>,
}

impl FrameSteps {
    const SIDE: u32 = 1024;

    pub fn new(
        document: &Document,
        batches: &[DabBatch],
        dabs: &[Dab],
        grant: u64,
        pair_limit: Option<u64>,
    ) -> (Option<Self>, u64) {
        let bake = dabs.is_empty() && batches.iter().any(|batch| Self::is_bake(document, batch) && (
            batch.damage.max.x - batch.damage.min.x > Self::SIDE as f32
                || batch.damage.max.y - batch.damage.min.y > Self::SIDE as f32
        ));
        let stamp_split = batches.iter().enumerate().any(|(i, b)| {
            (is_journal_end(b)
                && batches[i + 1..]
                    .iter()
                    .any(|next| next.kind != DabBatchKind::Preview || next.stroke_id != b.stroke_id))
                || (is_pooled_start(b) && has_completed_material_edit(&batches[..i]))
        });
        let live = pair_limit.is_some() && batches.iter().any(|b| is_split_stamp(b, pair_limit));
        let work = if live { 0 } else { paint_work(document, batches, dabs) };
        ((bake || live || stamp_split || work > grant.saturating_mul(2)).then_some(Self { pair_limit, ..Self::default() }), work)
    }

    fn is_bake(document: &Document, batch: &DabBatch) -> bool {
        let DabBatchKind::RasterOperation(index) = batch.kind else { return false; };
        document.target_operations(batch.target)
            .and_then(|operations| operations.get(index as usize)).is_some_and(|operation| matches!(operation.kind,
                RasterOperationKind::Bake { .. } | RasterOperationKind::FrequencyDetail { .. }))
    }

    fn following(end: usize, batches: &[DabBatch], pair_limit: Option<u64>) -> Option<Self> {
        (end < batches.len()).then_some(Self { batch: end, pair_limit, ..Self::default() })
    }

    pub(super) fn starts_pooled_contact(&self, batches: &[DabBatch]) -> bool {
        self.dab_offset == 0
            && self.resume.is_none()
            && batches.get(self.batch).is_some_and(is_pooled_start)
    }

    pub fn next<'a>(
        self,
        document: &Document,
        batches: &'a [DabBatch],
        dabs: &[Dab],
        grant: u64,
    ) -> (Cow<'a, [DabBatch]>, layer_render::StampStepPlan, Option<Self>) {
        let batch = &batches[self.batch];
        if Self::is_bake(document, batch) {
            let mut batch = batch.clone();
            let extent = document.target_extent(batch.target);
            let min = [batch.damage.min.x, batch.damage.min.y].map(|v| v.max(0.) as u32 / 256 * 256);
            let max = [batch.damage.max.x.ceil() as u32, batch.damage.max.y.ceil() as u32];
            let max = [max[0].div_ceil(256).saturating_mul(256).min(extent[0]), max[1].div_ceil(256).saturating_mul(256).min(extent[1])];
            let [x, y] = self.bake_cursor.unwrap_or(min);
            let end = [x.saturating_add(Self::SIDE).min(max[0]), y.saturating_add(Self::SIDE).min(max[1])];
            batch.damage = Rect { min: Point { x: x as f32, y: y as f32 }, max: Point { x: end[0] as f32, y: end[1] as f32 } };
            let next = if end[0] < max[0] {
                Some(Self { bake_cursor: Some([end[0], y]), ..self })
            } else if end[1] < max[1] {
                Some(Self { bake_cursor: Some([min[0], end[1]]), ..self })
            } else {
                Self::following(self.batch + 1, batches, self.pair_limit)
            };
            return (Cow::Owned(vec![batch]), Default::default(), next);
        }
        if matches!(batch.kind, DabBatchKind::RasterOperation(_)) {
            return (
                Cow::Borrowed(&batches[self.batch..self.batch + 1]),
                Default::default(),
                Self::following(self.batch + 1, batches, self.pair_limit),
            );
        }
        if is_split_stamp(batch, self.pair_limit) {
            let slice_start = batch.first_dab as usize + self.dab_offset as usize;
            let remaining = batch.dab_count.saturating_sub(self.dab_offset) as usize;
            let exchanged = batch.first_stroke_dab.saturating_add(u64::from(self.dab_offset)) as u32;
            let extent = document.target_extent(batch.target);
            let slice = &dabs[slice_start..slice_start + remaining];
            let plan = match self.pair_limit {
                Some(max_pairs) => layer_render::stamp_step_plan(batch, slice, extent, exchanged, self.resume, grant, max_pairs),
                None => {
                    let (taken, work) = layer_render::stamp_wet_work(&batch.style, slice, extent, exchanged, Some(grant));
                    layer_render::StampStepPlan { dabs: [0, taken], cost: layer_render::StampStepCost { pairs: 0, work }, ..Default::default() }
                }
            };
            let [first, last] = plan.dabs.map(|i| self.dab_offset.saturating_add(i as u32));
            let end_offset = if plan.next_cursor.is_some() { self.dab_offset } else { last };
            let sliced = DabBatch {
                stroke_start: batch.stroke_start && first == 0 && plan.sub_range.is_none_or(|r| r.is_first),
                stroke_end: batch.stroke_end && end_offset >= batch.dab_count && plan.next_cursor.is_none(),
                first_dab: batch.first_dab.saturating_add(first),
                dab_count: last - first,
                first_stroke_dab: batch.first_stroke_dab.saturating_add(u64::from(first)),
                damage: batch.style.damage(&slice[plan.dabs[0]..plan.dabs[1]]),
                ..batch.clone()
            };
            let mut out = vec![sliced];
            let next = if let Some(cursor) = plan.next_cursor {
                Some(Self { resume: plan.tile_size.map(|ts| (ts, cursor)), ..self })
            } else if end_offset < batch.dab_count {
                Some(Self { batch: self.batch, dab_offset: end_offset, pair_limit: self.pair_limit, ..Self::default() })
            } else {
                let rest = &batches[self.batch + 1..];
                if batch.kind == DabBatchKind::Persistent && !rest.is_empty() && rest.iter().all(|b| b.kind == DabBatchKind::Preview) {
                    out.extend_from_slice(rest);
                    None
                } else {
                    Self::following(self.batch + 1, batches, self.pair_limit)
                }
            };
            return (Cow::Owned(out), plan, next);
        }
        let mut cells = 0u64;
        let mut end = self.batch;
        while let Some(next_batch) = batches.get(end).filter(|b| {
            !matches!(b.kind, DabBatchKind::RasterOperation(_)) && !is_split_stamp(b, self.pair_limit)
        }) {
            if end > self.batch
                && is_pooled_start(next_batch)
                && has_completed_material_edit(&batches[self.batch..end])
            {
                break;
            }
            let more = paint_work(document, std::slice::from_ref(next_batch), dabs);
            if end > self.batch && cells.saturating_add(more) > grant {
                break;
            }
            cells = cells.saturating_add(more);
            end += 1;
            if is_journal_end(next_batch) {
                break;
            }
        }
        let plan = layer_render::StampStepPlan { cost: layer_render::StampStepCost { pairs: 0, work: cells }, ..Default::default() };
        (Cow::Borrowed(&batches[self.batch..end]), plan, Self::following(end, batches, self.pair_limit))
    }
}
