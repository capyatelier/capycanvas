use super::naming::conflict_copy_name;
use crate::DestinationFingerprint;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileObservation {
    Missing,
    Present(DestinationFingerprint),
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenConflictAction {
    UseOpenTab,
    ReloadRemoteDropUndo,
    KeepLocalDirty,
    DeferOffline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveConflictAction {
    WriteInPlace,
    WriteConflictCopy { copy_name: String },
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

pub fn resolve_save_conflict(
    name: &str,
    device_label: &str,
    existing_names: &[&str],
    expected: Option<&DestinationFingerprint>,
    observed: &FileObservation,
) -> SaveConflictAction {
    match observed {
        FileObservation::Unreadable => SaveConflictAction::DeferOffline,
        FileObservation::Missing => SaveConflictAction::WriteInPlace,
        FileObservation::Present(actual) => {
            if expected.is_none() || expected == Some(actual) {
                SaveConflictAction::WriteInPlace
            } else {
                SaveConflictAction::WriteConflictCopy {
                    copy_name: conflict_copy_name(name, device_label, existing_names),
                }
            }
        }
    }
}
