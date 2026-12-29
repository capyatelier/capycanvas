pub use crate::FileObservation;
use crate::DestinationFingerprint;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenConflictAction {
    UseOpenTab,
    ReloadRemoteDropUndo,
    KeepLocalDirty,
    DeferOffline,
}

pub fn resolve_open_conflict(
    local_dirty: bool,
    expected: Option<&DestinationFingerprint>,
    observed: &FileObservation,
) -> OpenConflictAction {
    match observed {
        FileObservation::Unreadable => OpenConflictAction::DeferOffline,
        FileObservation::Missing => OpenConflictAction::UseOpenTab,
        FileObservation::Present(actual) => {
            if expected == Some(actual) {
                OpenConflictAction::UseOpenTab
            } else if local_dirty {
                OpenConflictAction::KeepLocalDirty
            } else {
                OpenConflictAction::ReloadRemoteDropUndo
            }
        }
    }
}
