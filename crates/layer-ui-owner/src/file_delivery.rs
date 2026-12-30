use crate::{OwnerMsg, OwnerSender, owner::deliver_verified};
use ctk_runtime::platform::{JobLane, MaybeSend, Outcome};
use ctk_runtime::services::{FileChoice, FileChooserRequest, PlatformServices};
use layer_host::gallery::{LocalFiles, StagedStoreWrite};
use std::{path::Path, sync::Arc};

#[derive(Debug, PartialEq, Eq)]
pub enum FileDelivery { Saved, Cancelled }

pub(crate) fn choose_staged(platform: &Arc<dyn PlatformServices>, files: &JobLane, owner: &OwnerSender, mut chooser: FileChooserRequest,
    staged: StagedStoreWrite, delivered: fn(Result<FileDelivery, String>) -> OwnerMsg) {
    chooser.staged = staged.path().map(Path::to_path_buf);
    let (lane, owner) = (files.clone(), owner.clone());
    let _ = platform.choose_files(chooser, Box::new(move |result| {
        let destination = result.map(FileChoice::first).map_err(String::from);
        lane.request_async(|| false, move || async move {
            let Some(file) = destination? else { return Ok(FileDelivery::Cancelled); };
            deliver_verified(&file, staged, &LocalFiles::default(), None).await?;
            Ok(FileDelivery::Saved)
        }, move |outcome| owner.send(delivered(match outcome {
            Outcome::Done(delivered) => delivered,
            Outcome::Cancelled => Ok(FileDelivery::Cancelled),
            Outcome::Failed(error) => Err(error),
        })));
    }));
}

pub(crate) fn choose_and_save(platform: &Arc<dyn PlatformServices>, files: &JobLane, owner: &OwnerSender, chooser: FileChooserRequest,
    stage: impl FnOnce() -> Result<StagedStoreWrite, String> + MaybeSend + 'static, delivered: fn(Result<FileDelivery, String>) -> OwnerMsg) {
    let (platform, lane, owner) = (Arc::clone(platform), files.clone(), owner.clone());
    files.request(|| false, stage, move |outcome| match outcome {
        Outcome::Done(Ok(staged)) => choose_staged(&platform, &lane, &owner, chooser, staged, delivered),
        Outcome::Done(Err(error)) | Outcome::Failed(error) => owner.send(delivered(Err(error))),
        Outcome::Cancelled => owner.send(delivered(Ok(FileDelivery::Cancelled))),
    });
}
