use super::*;
use layer_ui::ColorFeatureError;
use std::path::PathBuf;

pub(super) use layer_host::profiles::library::{Entry, import, list, read_entry, remove, set_visible, store};

pub(super) fn directory() -> Option<PathBuf> {
    layer_linux_common::storage::roots().map(layer_host::StorageRoots::color_profiles)
}

mod manager;
pub(crate) use manager::{manage, manage_for_window};
