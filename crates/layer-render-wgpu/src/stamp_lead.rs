use super::*;

pub(crate) struct StampLead {
    stroke: layer_core::StrokeId,
    target: SourceTarget,
    stamps: [usize; 2],
}

fn stamps_by_tip(batch: &DabBatch, dabs: &[Dab]) -> [usize; 2] {
    let first = batch.primary_count(dabs);
    [first, batch.dab_count - first].map(|count| count as usize)
}

impl WgpuRasterizer {
    pub(crate) fn encode_stamp_preview(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        packet: FramePacket<'_>,
        batch: &DabBatch,
        last_lead: &[StampLead],
        allow_display_preview: bool,
    ) -> Result<PixelRect, GpuRasterError> {
        let (stroke, target) = (batch.stroke_id, batch.target);
        let mut stamps = stamps_by_tip(batch, packet.dabs);
        let damage = if batch.held_preview || batch.stroke_start || self.frame_pace.allow_stamp_preview() {
            self.encode_stamp_batch(encoder, batch, packet.dabs, true, packet.view, allow_display_preview)?
        } else {
            let mut still_ahead = last_lead.iter().find(|lead| (lead.stroke, lead.target) == (stroke, target)).map_or([0; 2], |lead| lead.stamps);
            for painted in packet.dab_batches.iter()
                .filter(|other| other.kind == DabBatchKind::Persistent && (other.stroke_id, other.target) == (stroke, target))
            {
                let painted = stamps_by_tip(painted, packet.dabs);
                still_ahead = std::array::from_fn(|tip| still_ahead[tip].saturating_sub(painted[tip]));
            }
            stamps = std::array::from_fn(|tip| stamps[tip].min(still_ahead[tip]));
            let mut room = stamps;
            let dabs: Vec<Dab> = packet.dabs[batch.first_dab as usize..][..batch.dab_count as usize].iter().filter(|dab| {
                let room = &mut room[usize::from(dab.is_second_tip())];
                let shown = *room > 0;
                *room = room.saturating_sub(1);
                shown
            }).copied().collect();
            if dabs.is_empty() { return Ok(PixelRect::EMPTY); }
            let batch = DabBatch { first_dab: 0, dab_count: dabs.len() as u32, ..batch.clone() };
            self.encode_stamp_batch(encoder, &batch, &dabs, true, packet.view, allow_display_preview)?
        };
        self.stamp_lead.push(StampLead { stroke, target, stamps });
        Ok(damage)
    }
}
