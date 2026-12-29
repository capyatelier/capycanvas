use crate::{OwnerMsg, OwnerSender};
use ctk_runtime::platform::{JobLane, MaybeSend, Outcome};
use ctk_runtime::services::{FileChoice, FileChooserRequest, FileHandle, PlatformServices};
use std::{io::Write, sync::Arc};

#[derive(Debug, PartialEq, Eq)]
pub enum FileDelivery { Saved, Cancelled }

pub(crate) fn choose_and_save(platform: &Arc<dyn PlatformServices>, files: &JobLane, owner: &OwnerSender, chooser: FileChooserRequest,
    bytes: impl FnOnce() -> Result<Vec<u8>, String> + MaybeSend + 'static, delivered: fn(Result<FileDelivery, String>) -> OwnerMsg) {
    let (files, owner) = (files.clone(), owner.clone());
    let _ = platform.choose_files(chooser, Box::new(move |result| {
        let destination = result.map(FileChoice::first).map_err(String::from);
        files.request_async(|| false, move || deliver(destination, bytes), move |outcome| {
            owner.send(delivered(match outcome {
                Outcome::Done(delivered) => delivered,
                Outcome::Cancelled => Ok(FileDelivery::Cancelled),
                Outcome::Failed(error) => Err(error),
            }));
        });
    }));
}

async fn deliver(destination: Result<Option<FileHandle>, String>, bytes: impl FnOnce() -> Result<Vec<u8>, String>) -> Result<FileDelivery, String> {
    let Some(file) = destination? else { return Ok(FileDelivery::Cancelled); };
    let bytes = bytes()?;
    match file.local_path() {
        Some(path) => layer_core::package::session_store::atomic_publish(path,
            |file| file.write_all(&bytes).map_err(|error| error.to_string()), || Ok(()))?,
        None => file.commit_bytes(bytes).await.map_err(String::from)?,
    }
    Ok(FileDelivery::Saved)
}
