use serde::{Deserialize, Serialize};

pub const GALLERY_IDLE_SAVE_MS: u64 = 120_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GallerySaveTrigger {
    IdlePause,
    LeaveToGallery,
    SwitchTab,
    CloseTab,
    Background,
    Quit,
    ManualSave,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GallerySaveSchedule {
    last_written_checkpoint: Option<u64>,
    last_edit_checkpoint: Option<u64>,
    last_edit_ms: Option<u64>,
    in_flight_checkpoint: Option<u64>,
    staged_untouched: bool,
}

impl GallerySaveSchedule {
    pub fn for_opened(checkpoint: u64) -> Self {
        Self {
            last_written_checkpoint: Some(checkpoint),
            last_edit_checkpoint: Some(checkpoint),
            last_edit_ms: None,
            in_flight_checkpoint: None,
            staged_untouched: false,
        }
    }

    pub fn for_staged_blank(checkpoint: u64) -> Self {
        Self {
            last_written_checkpoint: None,
            last_edit_checkpoint: Some(checkpoint),
            last_edit_ms: None,
            in_flight_checkpoint: None,
            staged_untouched: true,
        }
    }

    pub fn for_new_created(checkpoint: u64, now_ms: u64) -> Self {
        Self {
            last_written_checkpoint: None,
            last_edit_checkpoint: Some(checkpoint),
            last_edit_ms: Some(now_ms),
            in_flight_checkpoint: None,
            staged_untouched: false,
        }
    }

    pub fn is_staged_untouched(&self) -> bool {
        self.staged_untouched
    }

    pub fn is_dirty(&self, current_checkpoint: u64) -> bool {
        if self.staged_untouched {
            return false;
        }
        self.last_written_checkpoint != Some(current_checkpoint)
    }

    pub fn note_edit(&mut self, checkpoint: u64, now_ms: u64) {
        if self.last_edit_checkpoint != Some(checkpoint) {
            self.staged_untouched = false;
            self.last_edit_checkpoint = Some(checkpoint);
            self.last_edit_ms = Some(now_ms);
        } else if !self.staged_untouched {
            self.last_edit_ms = Some(now_ms);
        }
    }

    pub fn next_due_ms(&self, current_checkpoint: u64) -> Option<u64> {
        if !self.is_dirty(current_checkpoint) || self.in_flight_checkpoint.is_some() {
            return None;
        }
        self.last_edit_ms.map(|edited| edited.saturating_add(GALLERY_IDLE_SAVE_MS))
    }

    pub fn should_write(&self, trigger: GallerySaveTrigger, current_checkpoint: u64, now_ms: u64) -> bool {
        if self.in_flight_checkpoint.is_some() {
            return false;
        }
        if self.staged_untouched {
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

    pub fn begin_write(&mut self, checkpoint: u64) {
        self.staged_untouched = false;
        self.in_flight_checkpoint = Some(checkpoint);
    }

    pub fn finish_write(&mut self, checkpoint: u64, succeeded: bool, current_checkpoint: u64, now_ms: u64) {
        if self.in_flight_checkpoint == Some(checkpoint) {
            self.in_flight_checkpoint = None;
        }
        if succeeded {
            self.last_written_checkpoint = Some(checkpoint);
            if current_checkpoint == checkpoint {
                self.last_edit_ms = None;
            } else if self.last_edit_ms.is_none() {
                self.last_edit_ms = Some(now_ms);
            }
        } else if self.last_edit_ms.is_none() {
            self.last_edit_ms = Some(now_ms);
        }
    }
}
