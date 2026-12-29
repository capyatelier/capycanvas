use serde::{Deserialize, Serialize};

pub const GALLERY_IDLE_SAVE_MS: u64 = 120_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GallerySaveTrigger {
    IdlePause,
    SwitchTab,
    LeaveToGallery,
    CloseTab,
    ManualSave,
    Background,
    Quit,
}

impl GallerySaveTrigger {
    pub const fn priority(self) -> u8 {
        match self {
            Self::IdlePause => 1,
            Self::SwitchTab => 2,
            Self::LeaveToGallery => 3,
            Self::CloseTab => 4,
            Self::ManualSave => 5,
            Self::Background => 6,
            Self::Quit => 7,
        }
    }

    pub const fn waits_for_flush(self) -> bool {
        matches!(self, Self::Background | Self::Quit)
    }

    pub const fn stronger(self, other: Self) -> Self {
        if self.priority() >= other.priority() { self } else { other }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryWriteOutcome {
    Saved,
    Failed,
    Waits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryWriteDisposition {
    Skip,
    WriteNow,
    DeferUntilInFlightFinishes { wait_for_flush: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryLeaveAction {
    DiscardBlankTab,
    KeepTabAndSave,
    KeepTabWaitInFlight,
    KeepTabClean,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum UntouchedKind {
    #[default]
    None,
    StagedBlank,
    PendingImport,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GallerySaveSchedule {
    last_written_checkpoint: Option<u64>,
    last_edit_checkpoint: Option<u64>,
    last_edit_ms: Option<u64>,
    in_flight_checkpoint: Option<u64>,
    pending_trigger: Option<GallerySaveTrigger>,
    untouched: UntouchedKind,
    awaiting_explicit_retry: bool,
}

impl GallerySaveSchedule {
    fn init(last_written: Option<u64>, checkpoint: u64, last_edit_ms: Option<u64>, untouched: UntouchedKind) -> Self {
        Self {
            last_written_checkpoint: last_written,
            last_edit_checkpoint: Some(checkpoint),
            last_edit_ms,
            in_flight_checkpoint: None,
            pending_trigger: None,
            untouched,
            awaiting_explicit_retry: false,
        }
    }

    pub fn for_opened(checkpoint: u64) -> Self { Self::init(Some(checkpoint), checkpoint, None, UntouchedKind::None) }
    pub fn for_staged_blank(checkpoint: u64) -> Self { Self::init(None, checkpoint, None, UntouchedKind::StagedBlank) }
    pub fn for_pending_import(checkpoint: u64) -> Self { Self::init(None, checkpoint, None, UntouchedKind::PendingImport) }
    pub fn for_new_created(checkpoint: u64, now_ms: u64) -> Self { Self::init(None, checkpoint, Some(now_ms), UntouchedKind::None) }
    pub fn for_recovered_dirty(last_written_checkpoint: Option<u64>, current_checkpoint: u64, now_ms: u64) -> Self {
        Self::init(last_written_checkpoint.filter(|&saved| saved != current_checkpoint), current_checkpoint, Some(now_ms), UntouchedKind::None)
    }

    pub fn is_staged_untouched(&self) -> bool {
        self.untouched == UntouchedKind::StagedBlank
    }

    pub fn is_pending_import_untouched(&self) -> bool {
        self.untouched == UntouchedKind::PendingImport
    }

    pub fn is_in_flight(&self) -> bool {
        self.in_flight_checkpoint.is_some()
    }

    pub fn pending_trigger(&self) -> Option<GallerySaveTrigger> {
        self.pending_trigger
    }

    pub fn is_dirty(&self, current_checkpoint: u64) -> bool {
        if self.untouched != UntouchedKind::None {
            return false;
        }
        self.awaiting_explicit_retry || self.last_written_checkpoint != Some(current_checkpoint)
    }

    pub fn note_edit(&mut self, checkpoint: u64, now_ms: u64) {
        if self.last_edit_checkpoint != Some(checkpoint) {
            self.untouched = UntouchedKind::None;
            self.awaiting_explicit_retry = false;
            self.last_edit_checkpoint = Some(checkpoint);
            self.last_edit_ms = Some(now_ms);
        }
    }

    pub fn note_raster_edit(&mut self, checkpoint: u64, now_ms: u64) {
        self.untouched = UntouchedKind::None;
        self.awaiting_explicit_retry = false;
        self.last_edit_checkpoint = Some(checkpoint);
        if self.last_written_checkpoint == Some(checkpoint) {
            self.last_written_checkpoint = None;
        }
        self.last_edit_ms = Some(now_ms);
    }

    pub fn next_due_ms(&self, current_checkpoint: u64) -> Option<u64> {
        if !self.is_dirty(current_checkpoint) || self.in_flight_checkpoint.is_some() {
            return None;
        }
        self.last_edit_ms.map(|edited| edited.saturating_add(GALLERY_IDLE_SAVE_MS))
    }

    fn trigger_qualifies(&self, trigger: GallerySaveTrigger, current_checkpoint: u64, now_ms: u64) -> bool {
        match self.untouched {
            UntouchedKind::StagedBlank => return matches!(trigger, GallerySaveTrigger::ManualSave),
            UntouchedKind::PendingImport => {
                return matches!(
                    trigger,
                    GallerySaveTrigger::ManualSave | GallerySaveTrigger::LeaveToGallery
                );
            }
            UntouchedKind::None => {}
        }
        if self.awaiting_explicit_retry {
            return matches!(trigger, GallerySaveTrigger::ManualSave);
        }
        if self.last_written_checkpoint == Some(current_checkpoint) {
            return false;
        }
        match trigger {
            GallerySaveTrigger::IdlePause => {
                self.last_edit_ms.is_some_and(|edited| now_ms.saturating_sub(edited) >= GALLERY_IDLE_SAVE_MS)
            }
            GallerySaveTrigger::LeaveToGallery
            | GallerySaveTrigger::SwitchTab
            | GallerySaveTrigger::CloseTab
            | GallerySaveTrigger::Background
            | GallerySaveTrigger::Quit
            | GallerySaveTrigger::ManualSave => true,
        }
    }

    pub fn request_write(
        &mut self,
        trigger: GallerySaveTrigger,
        current_checkpoint: u64,
        now_ms: u64,
    ) -> GalleryWriteDisposition {
        if self.in_flight_checkpoint.is_some() {
            let record = match trigger {
                GallerySaveTrigger::IdlePause => {
                    self.last_edit_ms.is_some_and(|edited| now_ms.saturating_sub(edited) >= GALLERY_IDLE_SAVE_MS)
                }
                _ => true,
            };
            if record {
                self.pending_trigger = Some(
                    self.pending_trigger.map_or(trigger, |existing| existing.stronger(trigger)),
                );
            }
            return GalleryWriteDisposition::DeferUntilInFlightFinishes {
                wait_for_flush: trigger.waits_for_flush(),
            };
        }
        if self.trigger_qualifies(trigger, current_checkpoint, now_ms) {
            GalleryWriteDisposition::WriteNow
        } else {
            GalleryWriteDisposition::Skip
        }
    }

    pub fn leave_action(&mut self, current_checkpoint: u64, now_ms: u64) -> GalleryLeaveAction {
        if self.untouched == UntouchedKind::StagedBlank && self.in_flight_checkpoint.is_none() {
            return GalleryLeaveAction::DiscardBlankTab;
        }
        match self.request_write(GallerySaveTrigger::LeaveToGallery, current_checkpoint, now_ms) {
            GalleryWriteDisposition::WriteNow => GalleryLeaveAction::KeepTabAndSave,
            GalleryWriteDisposition::DeferUntilInFlightFinishes { .. } => {
                GalleryLeaveAction::KeepTabWaitInFlight
            }
            GalleryWriteDisposition::Skip => GalleryLeaveAction::KeepTabClean,
        }
    }

    pub fn begin_write(&mut self, checkpoint: u64) {
        self.untouched = UntouchedKind::None;
        self.awaiting_explicit_retry = false;
        self.in_flight_checkpoint = Some(checkpoint);
        self.pending_trigger = None;
    }

    pub fn finish_write(
        &mut self,
        checkpoint: u64,
        outcome: GalleryWriteOutcome,
        current_checkpoint: u64,
        now_ms: u64,
    ) -> Option<GallerySaveTrigger> {
        if self.in_flight_checkpoint == Some(checkpoint) {
            self.in_flight_checkpoint = None;
        }
        let pending = self.pending_trigger.take();
        if outcome == GalleryWriteOutcome::Waits {
            self.last_written_checkpoint = None;
        }
        match outcome {
            GalleryWriteOutcome::Saved => {
                self.awaiting_explicit_retry = false;
                self.last_written_checkpoint = Some(checkpoint);
                if current_checkpoint == checkpoint {
                    self.last_edit_ms = None;
                    return None;
                }
                if self.last_edit_checkpoint != Some(current_checkpoint) {
                    self.note_edit(current_checkpoint, now_ms);
                } else if self.last_edit_ms.is_none() {
                    self.last_edit_ms = Some(now_ms);
                }
                pending.filter(|trigger| self.trigger_qualifies(*trigger, current_checkpoint, now_ms))
            }
            GalleryWriteOutcome::Waits if current_checkpoint == checkpoint => {
                self.last_edit_checkpoint = Some(current_checkpoint);
                self.last_edit_ms = None;
                self.awaiting_explicit_retry = true;
                None
            }
            GalleryWriteOutcome::Failed | GalleryWriteOutcome::Waits => {
                self.last_edit_checkpoint = Some(current_checkpoint);
                self.last_edit_ms = Some(now_ms);
                if current_checkpoint != checkpoint {
                    pending.filter(|trigger| trigger.waits_for_flush())
                } else {
                    None
                }
            }
        }
    }
}
