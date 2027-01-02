use super::document_files::SavedRasters;
use super::session_destination::{DestinationDoubt, DoubtReason, DoubtTarget, MAX_UNVERIFIED_FINGERPRINTS};
use super::session_recovery::{DestinationFingerprint, SessionDocumentState};
use crate::gallery::{DocumentOrigin, GalleryRef};
use crate::DocumentLocation;
use layer_core::{authored::Artwork, Document};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SaveStatus {
    #[default]
    CleanNew,
    CleanSaved,
    Unsaved,
    Saving,
    Doubt,
}

impl SaveStatus {
    pub fn unsaved(self) -> bool {
        matches!(self, Self::Unsaved | Self::Saving | Self::Doubt)
    }

    pub fn can_plain_save(self) -> bool {
        matches!(self, Self::CleanNew | Self::Unsaved | Self::Doubt)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Outside(DocumentLocation),
    Gallery { reference: GalleryRef, path: Option<DocumentLocation> },
}

impl Place {
    pub fn target(&self) -> DoubtTarget {
        match self {
            Self::Outside(location) => DoubtTarget::Location { location: location.clone() },
            Self::Gallery { reference, .. } => DoubtTarget::Gallery(reference.clone()),
        }
    }

    pub fn origin(&self) -> DocumentOrigin {
        match self {
            Self::Outside(_) => DocumentOrigin::External,
            Self::Gallery { reference, .. } => DocumentOrigin::Gallery {
                folder: reference.folder.clone(),
                entry: reference.entry.clone(),
            },
        }
    }

    pub fn location(&self) -> Option<&DocumentLocation> {
        match self {
            Self::Outside(location) => Some(location),
            Self::Gallery { path, .. } => path.as_ref(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Doubt {
    Gone(DoubtTarget),
    Unverified { target: DoubtTarget, written: Vec<DestinationFingerprint> },
    Unnamed,
}

impl Doubt {
    fn from_saved(saved: DestinationDoubt) -> Self {
        match saved.reason {
            DoubtReason::Gone => Self::Gone(saved.target),
            DoubtReason::Unverified { written } => Self::Unverified { target: saved.target, written },
        }
    }

    pub fn to_saved(&self) -> Option<DestinationDoubt> {
        match self {
            Self::Gone(target) => Some(DestinationDoubt { target: target.clone(), reason: DoubtReason::Gone }),
            Self::Unverified { target, written } => Some(DestinationDoubt {
                target: target.clone(),
                reason: DoubtReason::Unverified { written: written.clone() },
            }),
            Self::Unnamed => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveKey {
    pub editor: u64,
    pub epoch: u64,
    pub token: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavePurpose {
    Plain,
    SaveAs,
    Copy,
}

#[derive(Clone, Debug)]
pub enum BeginSource {
    Clean,
    Unowned,
    Bound { place: Place, fingerprint: DestinationFingerprint },
    BoundDoubt { place: Place },
    Restored(Box<SessionDocumentState>),
}

#[derive(Clone, Debug)]
pub enum FileOutcome {
    Verified(DestinationFingerprint),
    Untouched,
    Unverified(Vec<DestinationFingerprint>),
    Gone,
    MovedTo(Place),
    UnnamedDoubt,
    Removed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnswerEffect {
    pub accepted: bool,
    pub verified: bool,
    pub detached_gallery: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorStamp {
    pub editor: u64,
    pub checkpoint: u64,
    pub paint: Option<u64>,
    pub undo: Vec<u64>,
    pub redo: Vec<u64>,
}

impl EditorStamp {
    pub fn has_steps(&self) -> bool { !self.undo.is_empty() || !self.redo.is_empty() }

    pub fn same_steps(&self, other: &Self) -> bool { (self.editor, self.checkpoint, &self.undo, &self.redo) == (other.editor, other.checkpoint, &other.undo, &other.redo) }

    fn matches_work(&self, work: &Work<'_>) -> bool {
        self.editor == work.document.owner
            && self.checkpoint == work.checkpoint
            && self.paint.is_some()
            && self.paint == SavedRasters::content_of(&work.document.artwork)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaveProof {
    NothingOwed,
    SavedOnly,
    Kept(EditorStamp),
    Discarded(EditorStamp),
}

pub(crate) struct Work<'a> {
    pub checkpoint: u64,
    pub document: &'a Document,
    pub unsettled: bool,
}

#[derive(Clone)]
pub(crate) struct Point {
    checkpoint: u64,
    rasters: SavedRasters,
}

impl Point {
    pub(crate) fn of(checkpoint: u64, artwork: &Artwork) -> Self {
        Self { checkpoint, rasters: SavedRasters::of(artwork) }
    }

    fn restored(checkpoint: u64, persisted: Option<u64>, document: &Document, current: u64) -> Self {
        Self { checkpoint, rasters: SavedRasters::restored(persisted, document, checkpoint, current) }
    }

    fn matches(&mut self, work: &Work<'_>) -> bool {
        !work.unsettled && work.checkpoint == self.checkpoint && !self.rasters.changed(work.document)
    }
}

#[derive(Clone)]
struct Home {
    place: Place,
    fingerprint: Option<DestinationFingerprint>,
    point: Point,
}

#[derive(Clone)]
pub(super) struct ActiveSave {
    key: SaveKey,
    request: Option<u32>,
    purpose: SavePurpose,
    target: Option<Place>,
    frozen: Option<Point>,
    pub(super) capture: Option<layer_core::CaptureCheckpoint>,
}

pub(crate) enum SaveStep {
    Reserve { purpose: SavePurpose, target: Option<Place> },
    Freeze(Point),
}

#[derive(Clone, Default)]
pub(crate) struct Saving {
    start: Option<Point>,
    file: Option<Home>,
    pub(super) save: Option<ActiveSave>,
    doubt: Option<Doubt>,
    gallery_pending: bool,
    next_token: u64,
}

fn matches_fileless(gallery_pending: bool, target: &DoubtTarget) -> bool {
    matches!((gallery_pending, target), (true, DoubtTarget::Gallery(_)) | (false, DoubtTarget::Location { .. }))
}

fn merge_unverified(existing: Option<Doubt>, target: DoubtTarget, written: Vec<DestinationFingerprint>) -> Doubt {
    let mut list = match existing {
        Some(Doubt::Unverified { target: prev, written: prev_list }) if prev == target => prev_list,
        _ => Vec::new(),
    };
    for fp in written {
        list.retain(|earlier| earlier != &fp);
        list.push(fp);
    }
    list.drain(..list.len().saturating_sub(MAX_UNVERIFIED_FINGERPRINTS));
    Doubt::Unverified { target, written: list }
}

impl Saving {
    pub(crate) fn begin(work: &Work<'_>, source: BeginSource, gallery: bool) -> Self {
        let mut s = Self::default();
        match source {
            BeginSource::Clean => {
                s.start = Some(Point::of(work.checkpoint, &work.document.artwork));
                s.gallery_pending = gallery;
            }
            BeginSource::Unowned => {
                s.gallery_pending = gallery;
            }
            BeginSource::Bound { place, fingerprint } => {
                s.file = Some(Home {
                    place,
                    fingerprint: Some(fingerprint),
                    point: Point::of(work.checkpoint, &work.document.artwork),
                });
            }
            BeginSource::BoundDoubt { place } => {
                s.file = Some(Home {
                    place,
                    fingerprint: None,
                    point: Point::of(work.checkpoint, &work.document.artwork),
                });
                s.set_unnamed_doubt();
            }
            BeginSource::Restored(state) => {
                let SessionDocumentState { location, saved_checkpoint, unpublished, destination, doubt, saved_rasters, gallery: saved_gallery, .. } = *state;
                let bound = match (saved_gallery, location) {
                    (Some(DocumentOrigin::Gallery { folder, entry }), path) => {
                        Some(Place::Gallery { reference: GalleryRef { folder, entry }, path })
                    }
                    (_, Some(loc)) => Some(Place::Outside(loc)),
                    (g, None) => {
                        s.gallery_pending = gallery || matches!(g, Some(DocumentOrigin::GalleryPending));
                        None
                    }
                };
                if let Some(place) = bound {
                    let point = Point::restored(saved_checkpoint, saved_rasters, work.document, work.checkpoint);
                    let target = place.target();
                    let has_fp = destination.is_some();
                    s.file = Some(Home { place, fingerprint: destination, point });
                    match doubt {
                        Some(d) if d.target == target && (has_fp || !matches!(d.reason, DoubtReason::Gone)) => {
                            s.doubt = Some(Doubt::from_saved(d));
                        }
                        Some(_) => s.set_unnamed_doubt(),
                        None if unpublished || !has_fp => s.set_unnamed_doubt(),
                        None => {}
                    }
                } else {
                    s.doubt = match doubt {
                        Some(d) if !matches!(d.reason, DoubtReason::Gone) && matches_fileless(s.gallery_pending, &d.target) => {
                            Some(Doubt::from_saved(d))
                        }
                        Some(_) => Some(Doubt::Unnamed),
                        None => None,
                    };
                    if s.doubt.is_none() && !unpublished {
                        s.start = Some(Point::restored(saved_checkpoint, saved_rasters, work.document, work.checkpoint));
                    }
                }
            }
        }
        s
    }

    pub(crate) fn alloc_key(&mut self, editor: u64, epoch: u64) -> SaveKey {
        self.next_token = self.next_token.wrapping_add(1);
        SaveKey { editor, epoch, token: self.next_token }
    }

    pub(crate) fn status(&mut self, work: &Work<'_>) -> SaveStatus {
        if self.save.is_some() {
            return SaveStatus::Saving;
        }
        if self.doubt.is_some() {
            return SaveStatus::Doubt;
        }
        if work.unsettled {
            return SaveStatus::Unsaved;
        }
        if let Some(home) = self.file.as_mut() {
            if home.point.matches(work) { SaveStatus::CleanSaved } else { SaveStatus::Unsaved }
        } else if let Some(start) = self.start.as_mut() {
            if start.matches(work) { SaveStatus::CleanNew } else { SaveStatus::Unsaved }
        } else {
            SaveStatus::Unsaved
        }
    }

    pub(crate) fn save(&mut self, key: SaveKey, step: SaveStep) -> Result<(), String> {
        match step {
            SaveStep::Reserve { purpose, target } => {
                if self.save.is_some() {
                    return Err("Another file operation is already running".into());
                }
                self.save = Some(ActiveSave { key, request: None, purpose, target, frozen: None, capture: None });
            }
            SaveStep::Freeze(point) => {
                let active = self.save.as_mut().filter(|s| s.key == key && s.frozen.is_none()).ok_or("Invalid save request")?;
                active.frozen = Some(point);
            }
        }
        Ok(())
    }

    pub(crate) fn answer(&mut self, key: Option<SaveKey>, file: Option<Place>, outcome: FileOutcome, last: bool) -> Result<AnswerEffect, String> {
        if let Some(save_key) = key {
            if self.save.as_ref().is_none_or(|a| a.key != save_key) {
                return Ok(AnswerEffect::default());
            }
            let purpose = self.save.as_ref().unwrap().purpose;
            let resolved = file.or_else(|| self.save.as_ref().unwrap().target.clone());
            let mut effect = AnswerEffect { accepted: true, verified: false, detached_gallery: false };
            match outcome {
                FileOutcome::Verified(fp) => {
                    let place = resolved.ok_or("Missing save destination")?;
                    let own = self.bound_target() == Some(place.target());
                    if purpose != SavePurpose::Copy || own {
                        if !last {
                            return Err("Verified save must be final".into());
                        }
                        let point = self.save.as_mut().unwrap().frozen.take().ok_or("No saved snapshot")?;
                        self.file = Some(Home { place, fingerprint: Some(fp), point });
                        self.start = None;
                        self.doubt = None;
                        self.gallery_pending = false;
                        effect.verified = true;
                    }
                }
                FileOutcome::Gone => {
                    if let Some(place) = resolved && self.bound_target() == Some(place.target()) {
                        self.set_gone(place.target());
                    }
                }
                FileOutcome::Unverified(written) => {
                    if let Some(place) = resolved {
                        let target = place.target();
                        let own = self.bound_target().as_ref() == Some(&target);
                        let first = self.file.is_none() && purpose != SavePurpose::Copy;
                        if own || first {
                            self.doubt = Some(merge_unverified(self.doubt.take(), target, written));
                        }
                    }
                }
                FileOutcome::UnnamedDoubt => {
                    if self.file.is_some() || purpose != SavePurpose::Copy {
                        self.set_unnamed_doubt();
                    }
                }
                FileOutcome::Untouched => {}
                FileOutcome::MovedTo(_) | FileOutcome::Removed => return Err("Invalid save outcome".into()),
            }
            if last {
                self.save = None;
            }
            return Ok(effect);
        }

        let Some(bound) = self.bound_target() else {
            return Ok(AnswerEffect::default());
        };
        if file.as_ref().is_some_and(|f| f.target() != bound) {
            return Ok(AnswerEffect::default());
        }
        let mut effect = AnswerEffect { accepted: true, ..Default::default() };
        match outcome {
            FileOutcome::MovedTo(new_place) => {
                let new_target = new_place.target();
                self.file.as_mut().unwrap().place = new_place;
                match self.doubt.as_mut() {
                    Some(Doubt::Gone(t)) | Some(Doubt::Unverified { target: t, .. }) if *t == bound => *t = new_target,
                    _ => {}
                }
            }
            FileOutcome::UnnamedDoubt => self.set_unnamed_doubt(),
            FileOutcome::Removed => {
                let was_gallery = matches!(self.file.as_ref().unwrap().place, Place::Gallery { .. });
                self.file = None;
                self.start = None;
                self.doubt = None;
                self.gallery_pending = was_gallery;
                effect.detached_gallery = was_gallery;
            }
            FileOutcome::Gone => self.set_gone(bound),
            FileOutcome::Untouched => {}
            FileOutcome::Verified(_) | FileOutcome::Unverified(_) => return Err("Save reply requires a save key".into()),
        }
        Ok(effect)
    }

    fn set_gone(&mut self, target: DoubtTarget) {
        if self.fingerprint().is_some() { self.doubt = Some(Doubt::Gone(target)); } else { self.set_unnamed_doubt(); }
    }

    fn set_unnamed_doubt(&mut self) {
        self.doubt = Some(Doubt::Unnamed);
        if let Some(home) = self.file.as_mut() { home.fingerprint = None; }
    }

    pub(crate) fn can_put_away(&mut self, work: &Work<'_>, now: &EditorStamp) -> Option<&DestinationFingerprint> {
        (self.status(work) == SaveStatus::CleanSaved && now.has_steps() && now.matches_work(work))
            .then(|| self.fingerprint())
            .flatten()
    }

    pub(crate) fn leave(&mut self, work: &Work<'_>, now: &EditorStamp, proof: LeaveProof) -> Result<(), String> {
        if work.unsettled { return Err("Wait for unsettled work before leaving".into()); }
        if self.save.is_some() { return Err("Wait for the running Save before leaving".into()); }
        if !now.matches_work(work) { return Err("Editor work changed before leaving".into()); }
        let status = self.status(work);
        match proof {
            LeaveProof::NothingOwed if !status.unsaved() && !now.has_steps() => Ok(()),
            LeaveProof::SavedOnly if !status.unsaved() => Ok(()),
            LeaveProof::Kept(stamp) if status == SaveStatus::CleanSaved && stamp == *now => Ok(()),
            LeaveProof::Discarded(stamp) if stamp == *now => Ok(()),
            LeaveProof::NothingOwed | LeaveProof::SavedOnly => Err("Drawing still owes work or undo steps".into()),
            LeaveProof::Kept(_) => Err("Put-away proof does not match saved drawing".into()),
            LeaveProof::Discarded(_) => Err("Editor work changed since it was discarded".into()),
        }
    }

    pub(crate) fn reserve_request(&mut self, key: SaveKey, request: u32, purpose: SavePurpose, target: Option<Place>) -> Result<(), String> {
        self.save(key, SaveStep::Reserve { purpose, target })?;
        self.save.as_mut().unwrap().request = Some(request);
        Ok(())
    }

    pub(crate) fn freeze_capture(&mut self, request: u32, point: Point, capture: layer_core::CaptureCheckpoint) -> Result<(), String> {
        let key = self.active_save_for(request).filter(|(_, c)| c.is_none()).map(|(k, _)| k).ok_or("Invalid save request")?;
        self.save(key, SaveStep::Freeze(point))?;
        self.save.as_mut().unwrap().capture = Some(capture);
        Ok(())
    }

    pub(crate) fn active_save_for(&self, request: u32) -> Option<(SaveKey, Option<layer_core::CaptureCheckpoint>)> {
        self.save.as_ref().filter(|s| s.request == Some(request)).map(|s| (s.key, s.capture))
    }

    pub(crate) fn is_saving(&self) -> bool { self.save.is_some() }
    pub(crate) fn active_save_key(&self) -> Option<SaveKey> { self.save.as_ref().map(|s| s.key) }
    pub(crate) fn active_save_purpose(&self) -> Option<SavePurpose> { self.save.as_ref().map(|s| s.purpose) }
    pub(crate) fn has_frozen(&self) -> bool { self.save.as_ref().is_some_and(|s| s.frozen.is_some()) }
    pub(crate) fn has_file(&self) -> bool { self.file.is_some() }
    pub(crate) fn location(&self) -> Option<DocumentLocation> { self.file.as_ref().and_then(|h| h.place.location().cloned()) }
    pub(crate) fn origin(&self) -> DocumentOrigin {
        match &self.file {
            Some(home) => home.place.origin(),
            None if self.gallery_pending => DocumentOrigin::GalleryPending,
            None => DocumentOrigin::External,
        }
    }
    pub(crate) fn gallery_for_save(&self) -> Option<DocumentOrigin> {
        let origin = self.origin();
        origin.is_gallery().then_some(origin)
    }
    pub(crate) fn bound_target(&self) -> Option<DoubtTarget> { self.file.as_ref().map(|h| h.place.target()) }
    pub(crate) fn fingerprint(&self) -> Option<&DestinationFingerprint> { self.file.as_ref().and_then(|h| h.fingerprint.as_ref()) }
    pub(crate) fn saved_doubt(&self) -> Option<DestinationDoubt> { self.doubt.as_ref().and_then(Doubt::to_saved) }
    pub(crate) fn known_fingerprints(&self) -> Vec<DestinationFingerprint> {
        let bound = self.bound_target();
        let unverified = match &self.doubt {
            Some(Doubt::Unverified { target, written }) if bound.as_ref() == Some(target) => written.as_slice(),
            _ => &[],
        };
        self.fingerprint().into_iter().chain(unverified).cloned().collect()
    }
    fn point(&self) -> Option<&Point> { self.file.as_ref().map(|h| &h.point).or(self.start.as_ref()) }
    pub(crate) fn saved_checkpoint(&self) -> u64 { self.point().map_or(0, |p| p.checkpoint) }
    pub(crate) fn saved_rasters_persisted(&self) -> Option<u64> { self.point().map_or(Some(0), |p| p.rasters.persisted()) }
    pub(crate) fn unpublished(&self) -> bool { self.point().is_none() || self.doubt.is_some() }
}

#[cfg(test)]
#[path = "saving_tests.rs"]
mod tests;
