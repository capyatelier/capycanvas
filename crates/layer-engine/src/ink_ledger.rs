use layer_core::{SourceTarget, StrokeId};
use layer_render::{DabBatch, DabBatchKind, InkMark};

#[derive(Clone, Copy, Debug)]
struct InkEnd {
    target: SourceTarget,
    dabs: u64,
    mark: InkMark,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct InkLedger {
    ends: Vec<InkEnd>,
    latest: Option<(StrokeId, u64)>,
}

impl InkLedger {
    pub fn paint_through(&mut self, target: SourceTarget, dabs: u64, mark: InkMark) {
        let latest = self
            .latest
            .filter(|(stroke, _)| *stroke == mark.stroke)
            .map(|(_, latest)| latest);
        let latest = match latest {
            Some(latest) if latest > dabs => {
                self.withdraw(mark.stroke);
                0
            }
            latest => latest.unwrap_or(0),
        };
        self.latest = Some((mark.stroke, dabs));
        let dabs = if dabs > latest { dabs } else { dabs + 1 };
        match self.ends.last_mut() {
            Some(end) if end.mark.stroke == mark.stroke && end.dabs == dabs => end.mark = mark,
            _ => self.ends.push(InkEnd { target, dabs, mark }),
        }
    }

    pub fn reached(&self, batches: &[DabBatch]) -> Option<(usize, InkMark)> {
        let reached = |end: &InkEnd| {
            batches
                .iter()
                .filter(|batch| {
                    batch.kind == DabBatchKind::Persistent
                        && batch.dab_count > 0
                        && batch.stroke_id == end.mark.stroke
                        && batch.target == end.target
                })
                .any(|batch| batch.first_stroke_dab + u64::from(batch.dab_count) >= end.dabs)
        };
        let last = self.ends.iter().rposition(reached)?;
        Some((last + 1, self.ends[last].mark))
    }

    pub fn seal(&mut self, stroke: StrokeId) -> Option<(u64, InkMark)> {
        let (_, drawn) = self.latest.filter(|(latest, _)| *latest == stroke)?;
        let (mut painted, mut unpainted) = (None, None);
        self.ends.retain(|end| {
            let kept = end.mark.stroke != stroke || end.dabs <= drawn;
            if end.mark.stroke == stroke {
                let extent = if kept { &mut painted } else { &mut unpainted };
                *extent = InkMark::advanced(*extent, Some(end.mark));
            }
            kept
        });
        let painted = painted.map_or(0, |painted| painted.through_ns);
        unpainted
            .filter(|tail| tail.through_ns > painted)
            .map(|tail| (painted, tail))
    }

    pub fn holds(&self, credited: usize, stroke: StrokeId) -> bool {
        self.ends[credited..]
            .iter()
            .any(|end| end.mark.stroke == stroke)
    }

    pub fn credit(&mut self, reached: usize) {
        self.ends.drain(..reached);
    }

    pub fn withdraw(&mut self, stroke: StrokeId) {
        self.ends.retain(|end| end.mark.stroke != stroke);
        self.latest.take_if(|(latest, _)| *latest == stroke);
    }
}

pub(crate) fn paints(batches: &[DabBatch], kind: DabBatchKind, stroke: StrokeId) -> bool {
    batches
        .iter()
        .any(|batch| batch.kind == kind && batch.dab_count > 0 && batch.stroke_id == stroke)
}
