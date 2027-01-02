use super::{GalleryBackendError, GalleryFuture, GalleryThread, StagedStoreWrite};
use layer_ui::gallery::FileObservation;
use layer_ui::{DestinationFingerprint, observe_limit};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(not(target_arch = "wasm32"))]
pub(super) type WriteTurn = futures_util::lock::MutexGuard<'static, ()>;
#[cfg(target_arch = "wasm32")]
pub(super) type WriteTurn = layer_web_store::WriteTurn;

#[cfg(not(target_arch = "wasm32"))]
pub(super) async fn take_turn() -> Result<WriteTurn, GalleryBackendError> {
    static TURN: futures_util::lock::Mutex<()> = futures_util::lock::Mutex::new(());
    Ok(TURN.lock().await)
}

#[cfg(target_arch = "wasm32")]
pub(super) async fn take_turn() -> Result<WriteTurn, GalleryBackendError> {
    WriteTurn::take().await.map_err(|error| GalleryBackendError::Io(error.message))
}

fn stopped<T>() -> Result<T, GalleryBackendError> { Err(GalleryBackendError::Io("The save was cancelled".into())) }

pub(super) fn go_on(cancelled: &AtomicBool) -> Result<(), GalleryBackendError> {
    if cancelled.load(Ordering::Acquire) { stopped() } else { Ok(()) }
}

pub(super) async fn wait_for_turn(cancelled: &AtomicBool) -> Result<WriteTurn, GalleryBackendError> {
    layer_core::unless_cancelled(cancelled, take_turn()).await.unwrap_or_else(stopped)
}

#[derive(Debug)]
pub struct WritePermit(Option<DestinationFingerprint>);

impl WritePermit {
    pub(crate) fn for_file(file: DestinationFingerprint) -> Self { Self(Some(file)) }
    pub fn without_storage() -> Self { Self(None) }
    pub fn not_a_save() -> Self { Self(None) }
    pub fn matches(&self, staged: &DestinationFingerprint) -> bool {
        self.0.as_ref().is_none_or(|file| file == staged)
    }
}

pub trait SaveGuard: GalleryThread {
    fn protect<'a>(&'a self, staged: &'a DestinationFingerprint) -> GalleryFuture<'a, Result<WritePermit, String>>;
    fn target_in_recently_deleted(&self) -> GalleryFuture<'_, bool> { Box::pin(std::future::ready(false)) }
}

pub struct ReadyGuard(Mutex<Option<Result<WritePermit, String>>>);

impl ReadyGuard {
    pub fn new(result: Result<WritePermit, String>) -> Self {
        Self(Mutex::new(Some(result)))
    }
}

impl SaveGuard for ReadyGuard {
    fn protect<'a>(&'a self, _: &'a DestinationFingerprint) -> GalleryFuture<'a, Result<WritePermit, String>> {
        let reply = self.0.lock().unwrap().take().unwrap_or_else(|| Err("Write permit already used".into()));
        Box::pin(std::future::ready(reply))
    }
}

pub enum WriteTo<'a> {
    New,
    Over { known: &'a [DestinationFingerprint], guard: &'a dyn SaveGuard },
}

pub struct Replacing {
    _turn: WriteTurn,
    permit: Result<WritePermit, GalleryBackendError>,
}

impl Replacing {
    pub fn permit(&self) -> Result<&WritePermit, &GalleryBackendError> {
        self.permit.as_ref()
    }
}

pub async fn begin_replacing(
    staged: Result<&StagedStoreWrite, &GalleryBackendError>,
    guard: &dyn SaveGuard,
    cancelled: &AtomicBool,
) -> Result<Replacing, GalleryBackendError> {
    go_on(cancelled)?;
    let permit = match staged {
        Ok(staged) => match guard.protect(staged.fingerprint()).await {
            Ok(permit) if !permit.matches(staged.fingerprint()) => {
                return Err(GalleryBackendError::Io("Write permit does not match the staged file".into()));
            }
            Ok(permit) => Ok(permit),
            Err(reason) => Err(GalleryBackendError::Io(reason)),
        },
        Err(error) => Err(error.clone()),
    };
    go_on(cancelled)?;
    let turn = wait_for_turn(cancelled).await?;
    if guard.target_in_recently_deleted().await {
        return Err(GalleryBackendError::NotFound("The file is in Recently deleted".into()));
    }
    Ok(Replacing { _turn: turn, permit })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnFile {
    Before,
    Ours,
    Other,
}

pub async fn look_at_own_file<F: Future<Output = FileObservation>>(
    verified: Option<&DestinationFingerprint>, ours: Option<&DestinationFingerprint>, observe_afresh: impl FnOnce(Option<u64>) -> F,
) -> OwnFile {
    let candidates: Vec<_> = verified.into_iter().chain(ours).cloned().collect();
    match observe_afresh(Some(observe_limit(&candidates))).await {
        FileObservation::Present(now) if verified == Some(&now) => OwnFile::Before,
        FileObservation::Present(now) if ours == Some(&now) => OwnFile::Ours,
        _ => OwnFile::Other,
    }
}
