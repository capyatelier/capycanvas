use layer_core::{BrushExecution, Document, RasterOperationKind, Point, Rect};
use layer_render::{Dab, DabBatch, DabBatchKind};
use std::borrow::Cow;

pub(super) const MATERIAL_PAGE_JOBS_PER_FRAME: u32 = 512;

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
    cursor: Option<[u32; 2]>,
}

impl FrameSteps {
    const SIDE: u32 = 1024;

    pub fn new(document: &Document, batches: &[DabBatch], dabs: &[Dab]) -> Option<Self> {
        let bake = dabs.is_empty() && batches.iter().any(|batch| Self::is_bake(document, batch) && (
            batch.damage.max.x - batch.damage.min.x > Self::SIDE as f32
                || batch.damage.max.y - batch.damage.min.y > Self::SIDE as f32
        ));
        (bake || material_page_jobs(batches) > 2 * MATERIAL_PAGE_JOBS_PER_FRAME).then(Self::default)
    }

    fn is_bake(document: &Document, batch: &DabBatch) -> bool {
        let DabBatchKind::RasterOperation(index) = batch.kind else { return false; };
        document.target_operations(batch.target)
            .and_then(|operations| operations.get(index as usize)).is_some_and(|operation| matches!(operation.kind,
                RasterOperationKind::Bake { .. } | RasterOperationKind::FrequencyDetail { .. }))
    }
    fn following(end: usize, batches: &[DabBatch]) -> Option<Self> {
        (end < batches.len()).then_some(Self { batch: end, cursor: None })
    }

    pub fn next<'a>(self, document: &Document, batches: &'a [DabBatch]) -> (Cow<'a, [DabBatch]>, Option<Self>) {
        let mut batch = batches[self.batch].clone();
        if !Self::is_bake(document, &batch) {
            let end = self.window_end(batches);
            return (Cow::Borrowed(&batches[self.batch..end]), Self::following(end, batches));
        }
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
        } else { Self::following(self.batch + 1, batches) };
        (Cow::Owned(vec![batch]), next)
    }

    fn window_end(self, batches: &[DabBatch]) -> usize {
        if matches!(batches[self.batch].kind, DabBatchKind::RasterOperation(_)) {
            return self.batch + 1;
        }
        let mut jobs = 0;
        let mut end = self.batch;
        while let Some(batch) = batches.get(end).filter(|batch| !matches!(batch.kind, DabBatchKind::RasterOperation(_))) {
            let more = material_page_jobs(std::slice::from_ref(batch));
            if end > self.batch && jobs + more > MATERIAL_PAGE_JOBS_PER_FRAME {
                break;
            }
            jobs += more;
            end += 1;
        }
        end
    }
}

pub(super) fn material_page_jobs(batches: &[DabBatch]) -> u32 {
    batches
        .iter()
        .filter(|batch| batch.kind == DabBatchKind::Persistent && !batch.style.execution.retouches())
        .map(|batch| {
            if batch.style.stamp_wet_mix() && !batch.target.is_coverage() {
                let microbatches = batch
                    .dab_count
                    .saturating_mul(batch.style.wet_substeps() as u32)
                    .div_ceil(batch.style.wet_microbatch_k() as u32);
                microbatches.saturating_mul(covered_tiles(batch.damage).max(32))
            } else if matches!(batch.style.execution, BrushExecution::Dry | BrushExecution::Watercolor) {
                0
            } else {
                covered_tiles(batch.damage).saturating_mul(
                    if batch.style.execution == BrushExecution::Smudge
                        && batch.style.blender.kind == layer_core::BlenderKind::Dither
                    {
                        batch.dab_count.div_ceil(super::MAX_SMUDGE_DABS_PER_BATCH as u32)
                    } else {
                        1
                    },
                )
            }
        })
        .sum()
}

pub(super) fn covered_tiles(rect: Rect) -> u32 {
    if rect.is_empty() {
        return 0;
    }
    let tile = layer_core::raster::TILE_SIZE as f32;
    let span = |min: f32, max: f32| ((max / tile).ceil() - (min.max(0.) / tile).floor()).max(0.) as u32;
    span(rect.min.x, rect.max.x) * span(rect.min.y, rect.max.y)
}
