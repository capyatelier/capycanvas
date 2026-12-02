use layer_core::{SourceTarget, StrokeId, color::RgbColor, raster::RasterRevision};

#[derive(Clone, Debug)]
pub(crate) struct StampJournalEntry {
    pub stroke_id: StrokeId,
    pub target: SourceTarget,
    pub closing: bool,
    pub sealed: bool,
    pub expected_owner: u64,
    pub expected_revision: u64,
    pub predecessor: Option<RasterRevision>,
    pub publication: Option<RasterRevision>,
    pub paint_color: Option<RgbColor>,
    pub persistent_started: bool,
}

impl StampJournalEntry {
    pub(crate) fn is_closed(&self) -> bool {
        self.closing || self.sealed
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct StampJournal {
    head: Option<StampJournalEntry>,
}

impl StampJournal {
    pub(crate) fn new() -> Self {
        Self { head: None }
    }

    pub(crate) fn can_admit_next(&self) -> bool {
        self.head.is_none()
    }

    pub(crate) fn begin(
        &mut self,
        stroke_id: StrokeId,
        target: SourceTarget,
        predecessor: Option<RasterRevision>,
    ) -> bool {
        if !self.can_admit_next() {
            return false;
        }
        self.head = Some(StampJournalEntry {
            stroke_id,
            target,
            closing: false,
            sealed: false,
            expected_owner: 0,
            expected_revision: 0,
            predecessor,
            publication: None,
            paint_color: None,
            persistent_started: false,
        });
        true
    }

    pub(crate) fn mark_closing(
        &mut self,
        stroke_id: StrokeId,
        publication: Option<RasterRevision>,
        expected_owner: u64,
        expected_revision: u64,
        paint_color: Option<RgbColor>,
        persistent_started: bool,
    ) -> bool {
        let Some(entry) = self
            .head
            .as_mut()
            .filter(|e| e.stroke_id == stroke_id && !e.is_closed())
        else {
            return false;
        };
        entry.closing = true;
        entry.expected_owner = expected_owner;
        entry.expected_revision = expected_revision;
        entry.publication = publication;
        entry.paint_color = paint_color;
        entry.persistent_started = persistent_started;
        true
    }

    pub(crate) fn finalize_seal(&mut self, stroke_id: StrokeId) -> bool {
        let Some(entry) = self
            .head
            .as_mut()
            .filter(|e| e.stroke_id == stroke_id && e.closing && !e.sealed)
        else {
            return false;
        };
        entry.closing = false;
        entry.sealed = true;
        true
    }

    pub(crate) fn head(&self) -> Option<&StampJournalEntry> {
        self.head.as_ref()
    }

    pub(crate) fn has_closing(&self) -> bool {
        self.head.as_ref().is_some_and(|h| h.closing)
    }

    pub(crate) fn has_unpublished(&self) -> bool {
        self.head.as_ref().is_some_and(StampJournalEntry::is_closed)
    }

    pub(crate) fn has_ready_head(&self) -> bool {
        self.head.as_ref().is_some_and(|h| {
            h.sealed
                && h.publication
                    .as_ref()
                    .is_some_and(|pub_rev| pub_rev.host_backed() || pub_rev.failed())
        })
    }

    pub(crate) fn pending_stroke_id(&self) -> Option<StrokeId> {
        self.head
            .as_ref()
            .filter(|h| h.is_closed())
            .map(|h| h.stroke_id)
    }

    pub(crate) fn fail_unpublished(&mut self, cause: &str) {
        if let Some(pub_rev) = self.head.as_ref().and_then(|e| e.publication.as_ref())
            && pub_rev.try_data().is_none()
        {
            let _ = pub_rev.publish(Err(cause.to_owned()));
        }
    }

    pub(crate) fn take_head(&mut self) -> Option<StampJournalEntry> {
        self.head.take()
    }

    pub(crate) fn cancel(&mut self, stroke_id: StrokeId) -> Option<StampJournalEntry> {
        self.head.take_if(|h| h.stroke_id == stroke_id)
    }

    pub(crate) fn clear(&mut self) {
        self.head = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::authored::PaintHandle;

    #[test]
    fn enforces_single_pending_stroke_fifo() {
        let target = SourceTarget::Paint(PaintHandle::from_index(0));
        let mut journal = StampJournal::new();
        let before = RasterRevision::pending();
        let pub1 = RasterRevision::pending();

        assert!(journal.can_admit_next());
        assert!(journal.begin(StrokeId(1), target, Some(before)));
        assert!(!journal.can_admit_next());
        assert!(!journal.begin(StrokeId(2), target, None));

        assert!(journal.mark_closing(
            StrokeId(1),
            Some(pub1),
            1,
            10,
            None,
            true,
        ));
        assert!(journal.has_closing());
        assert!(!journal.can_admit_next());
        assert!(journal.finalize_seal(StrokeId(1)));
        assert!(!journal.has_closing());
        assert!(!journal.can_admit_next());
        assert_eq!(journal.pending_stroke_id(), Some(StrokeId(1)));

        let head = journal.take_head().unwrap();
        assert_eq!(head.stroke_id, StrokeId(1));
        assert!(journal.can_admit_next());
        assert_eq!(journal.pending_stroke_id(), None);
    }
}
