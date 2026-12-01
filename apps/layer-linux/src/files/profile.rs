use super::*;
use layer_core::color::{ColorProfile, ProfileChannels, RgbSpace};
use std::cell::{Cell, RefCell};

mod library;
pub(crate) use library::manage;

pub(super) use layer_linux_common::files::profile::{ProfilePurpose, describe, read};

mod picker;
pub(super) use picker::{ProfileChooser, ProfilePicker};

pub(super) async fn preserve_replaced_proof(
    previous: Option<&layer_core::color::ProofRecipe>,
    next: &layer_core::color::ProofRecipe,
) -> Result<(), layer_ui::ColorFeatureError> {
    let Some(previous) = previous.filter(|p| p.profile != next.profile).cloned() else {
        return Ok(());
    };
    let next = next.clone();
    gio::spawn_blocking(move || {
        layer_linux_common::files::profile::preserve_replaced_proof_blocking(Some(&previous), &next)
    })
    .await
    .map_err(|_| layer_ui::ColorFeatureError::Diagnostic("Profile library worker failed".into()))?
}
