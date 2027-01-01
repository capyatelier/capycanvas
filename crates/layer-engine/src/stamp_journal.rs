use layer_core::{DocumentError, SourceTarget, StrokeId, color::RgbColor, raster::RasterRevision};

#[derive(Clone, Debug)]
pub(crate) struct StampJournalEntry {
    pub stroke_id: StrokeId,
    pub target: SourceTarget,
    pub closing: bool,
    pub sealed: bool,
    pub expected_owner: u64,
    pub predecessor: Option<RasterRevision>,
    pub publication: Option<RasterRevision>,
    pub paint_color: Option<RgbColor>,
    pub down_paint_color: Option<RgbColor>,
    pub persistent_started: bool,
}

impl StampJournalEntry {
    pub(crate) fn is_closed(&self) -> bool {
        self.closing || self.sealed
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct StampJournal {
    closed: Option<StampJournalEntry>,
    active: Option<StampJournalEntry>,
}

impl StampJournal {
    pub(crate) fn new() -> Self {
        Self {
            closed: None,
            active: None,
        }
    }

    pub(crate) fn can_begin(&self) -> bool {
        self.active.is_none()
            && match &self.closed {
                None => true,
                Some(entry) => {
                    entry.sealed
                        && entry
                            .publication
                            .as_ref()
                            .is_some_and(|pub_rev| matches!(pub_rev.try_data(), Some(Ok(_))))
                }
            }
    }

    pub(crate) fn can_admit_next(&self) -> bool {
        self.can_begin()
            && self
                .closed
                .as_ref()
                .and_then(|entry| entry.publication.as_ref())
                .is_none_or(|pub_rev| !pub_rev.failed())
    }

    pub(crate) fn begin(
        &mut self,
        stroke_id: StrokeId,
        target: SourceTarget,
        predecessor: Option<RasterRevision>,
    ) -> Result<(), DocumentError> {
        if !self.can_begin() {
            return Err(DocumentError::InvalidLayerOperation(
                "Stamp journal cannot begin a new stroke",
            ));
        }
        self.active = Some(StampJournalEntry {
            stroke_id,
            target,
            closing: false,
            sealed: false,
            expected_owner: 0,
            predecessor,
            publication: None,
            paint_color: None,
            down_paint_color: None,
            persistent_started: false,
        });
        Ok(())
    }

    pub(crate) fn mark_closing(
        &mut self,
        stroke_id: StrokeId,
        publication: Option<RasterRevision>,
        expected_owner: u64,
        paint_color: Option<RgbColor>,
        down_paint_color: Option<RgbColor>,
        persistent_started: bool,
    ) -> Result<(), DocumentError> {
        if self.closed.is_some() {
            return Err(DocumentError::InvalidLayerOperation(
                "Stamp journal closed slot is already occupied",
            ));
        }
        let Some(mut entry) = self
            .active
            .take_if(|e| e.stroke_id == stroke_id && !e.is_closed())
        else {
            return Err(DocumentError::InvalidLayerOperation(
                "Stamp journal has no matching active stroke to close",
            ));
        };
        entry.closing = true;
        entry.expected_owner = expected_owner;
        entry.publication = publication;
        entry.paint_color = paint_color;
        entry.down_paint_color = down_paint_color;
        entry.persistent_started = persistent_started;
        self.closed = Some(entry);
        Ok(())
    }

    pub(crate) fn update_closed_paint_color(
        &mut self,
        stroke_id: StrokeId,
        paint_color: Option<RgbColor>,
    ) -> bool {
        let Some(entry) = self.closed.as_mut().filter(|e| e.stroke_id == stroke_id) else {
            return false;
        };
        entry.paint_color = paint_color;
        true
    }

    pub(crate) fn finalize_seal(&mut self, stroke_id: StrokeId) -> bool {
        let Some(entry) = self
            .closed
            .as_mut()
            .filter(|e| e.stroke_id == stroke_id && e.closing && !e.sealed)
        else {
            return false;
        };
        entry.closing = false;
        entry.sealed = true;
        true
    }

    pub(crate) fn closed(&self) -> Option<&StampJournalEntry> {
        self.closed.as_ref()
    }

    pub(crate) fn closed_publication(&self, target: SourceTarget) -> Option<RasterRevision> {
        self.closed
            .as_ref()
            .filter(|e| e.target == target && e.sealed)
            .and_then(|e| e.publication.as_ref())
            .filter(|pub_rev| matches!(pub_rev.try_data(), Some(Ok(_))))
            .cloned()
    }

    pub(crate) fn active_stroke_id(&self) -> Option<StrokeId> {
        self.active.as_ref().map(|e| e.stroke_id)
    }

    pub(crate) fn update_active_predecessor(&mut self, target: SourceTarget, predecessor: RasterRevision) {
        if let Some(entry) = self.active.as_mut().filter(|e| e.target == target) {
            entry.predecessor = Some(predecessor);
        }
    }

    pub(crate) fn head(&self) -> Option<&StampJournalEntry> {
        self.closed.as_ref().or(self.active.as_ref())
    }

    pub(crate) fn has_closing(&self) -> bool {
        self.closed.as_ref().is_some_and(|h| h.closing)
    }

    pub(crate) fn has_unpublished(&self) -> bool {
        self.closed.is_some()
    }

    pub(crate) fn has_ready_head(&self) -> bool {
        self.closed.as_ref().is_some_and(|h| {
            h.sealed
                && h.publication
                    .as_ref()
                    .is_some_and(|pub_rev| pub_rev.host_backed() || pub_rev.failed())
        })
    }

    pub(crate) fn pending_stroke_id(&self) -> Option<StrokeId> {
        self.closed.as_ref().map(|h| h.stroke_id)
    }

    pub(crate) fn fail_unpublished(&mut self, cause: &str) {
        if let Some(pub_rev) = self.closed.as_ref().and_then(|e| e.publication.as_ref())
            && pub_rev.try_data().is_none()
        {
            let _ = pub_rev.publish(Err(cause.to_owned()));
        }
    }

    pub(crate) fn take_closed(&mut self) -> Option<StampJournalEntry> {
        self.closed.take()
    }

    pub(crate) fn cancel(&mut self, stroke_id: StrokeId) -> Option<StampJournalEntry> {
        self.active
            .take_if(|h| h.stroke_id == stroke_id)
            .or_else(|| self.closed.take_if(|h| h.stroke_id == stroke_id))
    }

    pub(crate) fn clear(&mut self) {
        self.closed = None;
        self.active = None;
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
        assert!(journal.begin(StrokeId(1), target, Some(before)).is_ok());
        assert!(!journal.can_admit_next());
        assert!(journal.begin(StrokeId(2), target, None).is_err());

        assert!(journal
            .mark_closing(StrokeId(1), Some(pub1), 1, None, None, true)
            .is_ok());
        assert!(journal.has_closing());
        assert!(!journal.can_admit_next());
        assert!(journal.finalize_seal(StrokeId(1)));
        assert!(!journal.has_closing());
        assert!(!journal.can_admit_next());
        assert_eq!(journal.pending_stroke_id(), Some(StrokeId(1)));

        let head = journal.take_closed().unwrap();
        assert_eq!(head.stroke_id, StrokeId(1));
        assert!(journal.can_admit_next());
        assert_eq!(journal.pending_stroke_id(), None);
    }

    #[test]
    fn admits_active_stroke_while_closed_awaits_host_backing() {
        let target = SourceTarget::Paint(PaintHandle::from_index(0));
        let mut journal = StampJournal::new();
        let before = RasterRevision::pending();
        let pub1 = RasterRevision::pending();
        let tile = layer_core::raster::RasterTile::pending(
            layer_core::raster::RasterPlane::Color.descriptor(layer_core::color::DocumentColor::default()),
        );
        let mut tiles = std::collections::BTreeMap::new();
        tiles.insert(
            layer_core::raster::TileKey {
                plane: layer_core::raster::RasterPlane::Color,
                coordinate: [0, 0],
            },
            tile.clone(),
        );

        assert!(journal.begin(StrokeId(1), target, Some(before)).is_ok());
        assert!(journal
            .mark_closing(StrokeId(1), Some(pub1.clone()), 1, None, None, true)
            .is_ok());
        assert!(journal.finalize_seal(StrokeId(1)));
        assert!(!journal.can_admit_next());

        pub1.publish(Ok(layer_core::raster::RasterData {
            tiles: tiles.into(),
            watercolor: None,
        }))
        .unwrap();
        assert!(!pub1.host_backed());
        assert!(journal.can_admit_next());
        assert_eq!(
            journal.closed_publication(target).map(|r| r.identity()),
            Some(pub1.identity())
        );

        tile.publish(Err("tile failed".into())).unwrap();
        assert!(!journal.can_admit_next());
        assert!(journal.can_begin());
        assert!(journal.begin(StrokeId(2), target, Some(pub1.clone())).is_ok());
        assert_eq!(journal.active_stroke_id(), Some(StrokeId(2)));
        assert!(!journal.can_admit_next());
        assert!(journal.mark_closing(StrokeId(2), None, 1, None, None, true).is_err());
        assert_eq!(journal.pending_stroke_id(), Some(StrokeId(1)));

        let closed = journal.take_closed().unwrap();
        assert_eq!(closed.stroke_id, StrokeId(1));
        assert!(!journal.has_unpublished());
        assert!(journal.mark_closing(StrokeId(2), None, 1, None, None, true).is_ok());
        assert_eq!(journal.pending_stroke_id(), Some(StrokeId(2)));
    }
}
