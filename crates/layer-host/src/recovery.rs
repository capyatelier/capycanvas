use crate::session_stores::{CloseEnd, KeepCapture, SaveHold, SaveProof, SessionStores, StoreResult};
use layer_core::{PortableId, ProjectLimits, package::{preview::Preview, session_store::{CopyOffer, HeadMark, Refusal, SessionStore, StoreHint, SweepClaim}}};
use layer_ui::{DestinationFingerprint, DocumentLocation, DocumentOrigin, DoubtTarget, Localizer, SessionDocumentState, gallery::{GALLERY_TRASH_RETENTION_MS, GalleryRef}, session_recovery::{MAX_SESSION_DRAWINGS, MAX_SESSION_DRAWING_ID, RecoveryStep, RestoreChoice, RestoreTicket, SessionCapture, SessionDrawing, SessionManifest, SessionRecovery, SessionRestore, SessionStamp}};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};

const REOPEN_BINDING: u64 = u64::MAX;
const KEEP_FREE_SLOTS: usize = 64;
const NO_COPIES: &str = "This window keeps no drawing copies";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionLayout { pub manifest: &'static str, pub lock: &'static str, pub per_window: bool }

impl SessionLayout {
    pub const GTK: Self = Self { manifest: ".json", lock: ".lock", per_window: false };
    pub const WINDOWS: Self = Self { manifest: "session.json", lock: "owner.lock", per_window: true };
    pub const APPLE: Self = Self { manifest: "window.json", lock: ".lock", per_window: true };
    pub const ANDROID: Self = Self { manifest: "session.json", lock: "owner.lock", per_window: true };
    pub const WEB: Self = Self { manifest: "", lock: "", per_window: true };

    pub fn released(platform: layer_ui::Platform) -> Option<Self> {
        match platform {
            layer_ui::Platform::Gtk => Some(Self::GTK),
            layer_ui::Platform::Windows => Some(Self::WINDOWS),
            layer_ui::Platform::Mac | layer_ui::Platform::Ios => Some(Self::APPLE),
            layer_ui::Platform::Android => Some(Self::ANDROID),
            layer_ui::Platform::Web | layer_ui::Platform::WebApple => Some(Self::WEB),
        }
    }

    pub fn manifest_path(self, packed: &Path, key: &str) -> PathBuf {
        if self.per_window { packed.join(key).join(self.manifest) } else { packed.join(format!("{key}{}", self.manifest)) }
    }
    pub fn lock_path(self, packed: &Path, key: &str) -> PathBuf {
        if self.per_window { packed.join(key).join(self.lock) } else { packed.join(format!("{key}{}", self.lock)) }
    }
    pub fn stores_path(self, packed: &Path, key: &str) -> PathBuf {
        if self.per_window { packed.join(key) } else { packed.to_path_buf() }
    }
}

#[derive(Debug)]
pub struct Notice { pub path: PathBuf, pub error: String }
#[derive(Debug, Default)]
pub struct Opening { pub set_aside: Vec<Notice>, pub unreadable: Vec<Notice>, pub refused: Option<String>, pub others: usize }
#[derive(Debug)]
pub struct OpenFailure { pub error: String, pub opening: Opening }
pub struct Restored { pub drawing: SessionDrawing, pub restore: Box<SessionRestore>, pub recovered: bool }
#[derive(Clone)]
pub struct Capture { pub drawing: SessionDrawing, pub capture: SessionCapture, pub stamp: SessionStamp }
#[derive(Clone, Debug)]
pub struct ReopenQuery { pub file: DestinationFingerprint, pub location: Option<DocumentLocation>, pub origin: Option<DocumentOrigin>, pub gallery_entries: BTreeSet<GalleryRef> }
pub struct Reopened { pub ticket: RestoreTicket, pub restore: Box<SessionRestore> }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discarded { window: Option<String>, pub key: String, mark: StoreHint, pub at_ms: u64, pub name: Option<String>, pub size: Option<[u32; 2]>, pub bytes: u64 }
pub type Pending<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + 'a>>;

#[cfg(not(target_arch = "wasm32"))]
pub trait SessionThread: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send> SessionThread for T {}
#[cfg(target_arch = "wasm32")]
pub trait SessionThread {}
#[cfg(target_arch = "wasm32")]
impl<T> SessionThread for T {}

pub trait RecoverySession: SessionThread {
    fn stores(&self) -> &SessionStores;
    fn active_key(&self) -> Option<String> { None }
    fn saved_keys(&self) -> Vec<String> { Vec::new() }
    fn next(&self, live: &[&str]) -> RecoveryStep;
    fn begin<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<RestoreTicket, String>>;
    fn restore<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<Option<Restored>, Refusal>>;
    fn copy<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<Box<SessionRestore>, String>>;
    fn end<'a>(&'a mut self, ticket: &'a RestoreTicket, result: Result<u64, Refusal>) -> Pending<'a, Result<(), String>>;
    fn end_unsaved<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<(), String>>;
    fn choose<'a>(&'a mut self, key: &'a str, choice: RestoreChoice) -> Pending<'a, Result<(), String>>;
    fn checkpoint<'a>(&'a mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<Capture>) -> Pending<'a, Result<(), String>>;
    fn protect(&mut self, _hold: SaveHold, _target: DoubtTarget, _file: DestinationFingerprint, _capture: Capture) -> Pending<'_, Result<Option<SaveProof>, String>> { Box::pin(std::future::ready(Err(NO_COPIES.into()))) }
    fn close<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<(), String>>;
    fn discard(&mut self, _drawing: SessionDrawing, _capture: Option<SessionCapture>, _at_ms: u64) -> Pending<'_, Result<(), String>> { Box::pin(std::future::ready(Err(NO_COPIES.into()))) }
    fn discarded(&mut self) -> Pending<'_, Result<Vec<Discarded>, String>> { Box::pin(std::future::ready(Err(NO_COPIES.into()))) }
    fn read_discarded_preview<'a>(&'a mut self, _entry: &'a Discarded) -> Pending<'a, Result<Option<Preview>, String>> { Box::pin(std::future::ready(Ok(None))) }
    fn write_discarded_preview<'a>(&'a mut self, _key: &'a str, _at_ms: u64, _preview: &'a Preview) -> Pending<'a, Result<bool, String>> { Box::pin(std::future::ready(Ok(false))) }
    fn restore_discarded<'a>(&'a mut self, _entry: &'a Discarded, _id: u64, _agreed: Option<CopyOffer>, _localizer: &'a Localizer) -> Pending<'a, Result<SessionDrawing, Refusal>> { Box::pin(std::future::ready(Err(NO_COPIES.into()))) }
    fn delete_discarded<'a>(&'a mut self, _entry: &'a Discarded) -> Pending<'a, Result<(), String>> { Box::pin(std::future::ready(Err(NO_COPIES.into()))) }
    fn settle<'a>(&'a mut self, report: Option<&'a str>) -> Pending<'a, Result<Option<String>, String>>;
    fn reopen<'a>(&'a mut self, query: ReopenQuery) -> Pending<'a, Option<Reopened>>;
    fn discard_set_aside<'a>(&'a self, list: &'a Path) -> Pending<'a, Result<(), String>>;
    fn set_put_away_cutoff(&mut self, cutoff: u64);
    fn set_sweep_yield(&mut self, counter: Arc<AtomicUsize>);
    fn take_warnings(&mut self) -> Vec<String>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublishKind { Keep, Attempt }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SweepOutcome { Kept, Deleted, Busy }
pub enum ListCheck { Names(BTreeSet<String>), Blocked, Busy }

pub trait SweepTarget: SessionThread {
    fn is_deletable(&self) -> Pending<'_, Result<bool, String>>;
    fn destroy(self) -> Pending<'static, Result<(), String>>;
    fn discarded_at(&self) -> Pending<'_, Result<Option<u64>, String>> { Box::pin(std::future::ready(Ok(None))) }
    fn write_preview<'a>(&'a self, _preview: &'a Preview) -> Pending<'a, Result<(), String>> { Box::pin(std::future::ready(Ok(()))) }
}

fn deletable(hint: &StoreHint) -> bool {
    match hint {
        StoreHint::Deletable | StoreHint::Unneeded => true,
        StoreHint::Discarded { at_ms, .. } => {
            let now = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
            now.saturating_sub(*at_ms) >= GALLERY_TRASH_RETENTION_MS
        }
        StoreHint::Saved { .. } | StoreHint::Keep => false,
    }
}

impl SweepTarget for SessionStore {
    fn is_deletable(&self) -> Pending<'_, Result<bool, String>> { Box::pin(async { Ok(deletable(&self.hint().await?)) }) }
    fn destroy(self) -> Pending<'static, Result<(), String>> { Box::pin(SessionStore::destroy(self)) }
    fn discarded_at(&self) -> Pending<'_, Result<Option<u64>, String>> {
        Box::pin(async { Ok(match self.hint().await? { StoreHint::Discarded { at_ms, .. } => Some(at_ms), _ => None }) })
    }
    fn write_preview<'a>(&'a self, preview: &'a Preview) -> Pending<'a, Result<(), String>> {
        Box::pin(async move { SessionStore::write_preview(self, preview, &AtomicBool::new(false)).await })
    }
}

pub trait CopyOps: SessionThread {
    type Capture;
    type Keep;
    type Restored;
    fn restored_place(restored: &Self::Restored) -> (Option<DocumentLocation>, Option<DocumentOrigin>);
    fn check_captures(&self, live: &[SessionDrawing], captures: &[Self::Capture]) -> Result<(), String>;
    fn write_captures<'a>(&'a self, live: &'a [SessionDrawing], captures: Vec<Self::Capture>, clean_exit: bool) -> Pending<'a, Result<(), String>>;
    fn restore_copy<'a>(&'a self, binding: u64, key: &'a str) -> Pending<'a, Result<Option<Self::Restored>, Refusal>>;
    fn duplicate_copy<'a>(&'a self, binding: u64, key: &'a str, agreed: CopyOffer) -> Pending<'a, Result<Self::Restored, Refusal>>;
    fn reopen_copy<'a>(&'a self, binding: u64, key: &'a str, expected_gen: PortableId, file: &'a DestinationFingerprint) -> Pending<'a, Result<Option<Self::Restored>, String>>;
    fn close_copy<'a>(&'a self, key: &'a str, end: CloseEnd<Self::Keep>) -> Pending<'a, Result<(), String>>;
    fn put_aways(&self, min_id: u64) -> Vec<(u64, String, Self::Keep)>;
    fn finish_put_away(&self, id: u64);
    fn finish_restore(&self, binding: u64, live: Option<u64>);
    fn has_key(&self, key: &str) -> bool;
    fn release_key(&self, key: &str);
    fn live_binding_keys(&self) -> BTreeSet<String>;
}

const UNEXPECTED_REPLY: &str = "Unexpected drawing storage reply";
fn restored(reply: StoreResult) -> Result<Option<Box<SessionRestore>>, Refusal> {
    match reply {
        StoreResult::Restored { session, .. } => Ok(session),
        StoreResult::Refused(refusal) => Err(refusal),
        _ => Err(UNEXPECTED_REPLY.into()),
    }
}

impl CopyOps for SessionStores {
    type Capture = Capture;
    type Keep = KeepCapture;
    type Restored = Box<SessionRestore>;
    fn restored_place(restored: &Box<SessionRestore>) -> (Option<DocumentLocation>, Option<DocumentOrigin>) {
        (restored.state.location.clone(), restored.state.gallery.clone())
    }
    fn check_captures(&self, live: &[SessionDrawing], captures: &[Capture]) -> Result<(), String> {
        let mut seen = BTreeSet::new();
        if captures.iter().any(|c| !live.contains(&c.drawing) || !seen.insert(c.drawing.key.as_str())) {
            return Err("Each capture must be of a different live drawing".into());
        }
        let bound = self.bindings();
        if live.iter().any(|d| !bound.iter().any(|(_, store)| store.key() == d.key)) {
            return Err("A drawing is saved only into the store this window gave it".into());
        }
        Ok(())
    }
    fn write_captures<'a>(&'a self, live: &'a [SessionDrawing], captures: Vec<Capture>, clean_exit: bool) -> Pending<'a, Result<(), String>> {
        Box::pin(async move {
            let bound = self.bindings();
            let (mut saved, mut first_error) = (BTreeSet::new(), None);
            for Capture { drawing, capture, stamp } in captures {
                let wrote = match bound.iter().find(|(_, store)| store.key() == drawing.key) {
                    None => Err("A drawing is saved only into the store this window gave it".into()),
                    Some(_) if self.is_key_current(&drawing.key, &stamp) => Ok(true),
                    Some((_, binding)) => match self.checkpoint_bound(binding, capture, stamp, true) {
                        Ok(reply) => reply.await.map(|result| matches!(result, StoreResult::Checkpoint(_))),
                        Err(error) => Err(error),
                    },
                };
                match wrote {
                    Ok(true) => { saved.insert(drawing.key); }
                    Ok(false) => {}
                    Err(error) => { first_error.get_or_insert(error); }
                }
            }
            if let Some(error) = first_error { return Err(error); }
            if clean_exit && live.iter().any(|d| !saved.contains(&d.key)) {
                return Err("The latest drawing changes were not saved before closing".into());
            }
            Ok(())
        })
    }
    fn restore_copy<'a>(&'a self, binding: u64, key: &'a str) -> Pending<'a, Result<Option<Box<SessionRestore>>, Refusal>> {
        Box::pin(async move {
            self.adopt_listed(binding, key)?;
            restored(self.restore(binding, ProjectLimits::for_import())?.await?)
        })
    }
    fn duplicate_copy<'a>(&'a self, binding: u64, key: &'a str, agreed: CopyOffer) -> Pending<'a, Result<Box<SessionRestore>, Refusal>> {
        Box::pin(async move {
            self.adopt_listed(binding, key)?;
            restored(self.copy(binding, ProjectLimits::for_import(), agreed)?.await?)?.ok_or_else(|| UNEXPECTED_REPLY.into())
        })
    }
    fn reopen_copy<'a>(&'a self, binding: u64, key: &'a str, expected_gen: PortableId, file: &'a DestinationFingerprint) -> Pending<'a, Result<Option<Box<SessionRestore>>, String>> {
        Box::pin(async move {
            self.adopt_listed(binding, key)?;
            let StoreResult::Restored { session: Some(restore), generation, mark } = self.reopen(binding, ProjectLimits::for_import())?.await? else { return Ok(None); };
            let ok = generation == Some(expected_gen)
                && matches!(mark, Some(HeadMark::Saved { bytes, sha256, .. }) if bytes == file.bytes && sha256 == file.sha256)
                && (restore.editor.can_undo() || restore.editor.can_redo());
            Ok(ok.then_some(restore))
        })
    }
    fn close_copy<'a>(&'a self, key: &'a str, end: CloseEnd<KeepCapture>) -> Pending<'a, Result<(), String>> {
        Box::pin(async move {
            match self.close_copy(key, end)?.await? {
                StoreResult::MarkedUnneeded => Ok(()),
                _ => Err("The drawing's copy is still being written; close it again".into()),
            }
        })
    }
    fn put_aways(&self, min_id: u64) -> Vec<(u64, String, KeepCapture)> { SessionStores::put_aways(self, min_id) }
    fn finish_put_away(&self, id: u64) { SessionStores::finish_put_away(self, id); }
    fn finish_restore(&self, binding: u64, live: Option<u64>) {
        if live.is_none_or(|live| self.transfer_binding(binding, live).is_err()) { self.release_binding(binding); }
    }
    fn has_key(&self, key: &str) -> bool { SessionStores::has_key(self, key) }
    fn release_key(&self, key: &str) { SessionStores::release_key(self, key); }
    fn live_binding_keys(&self) -> BTreeSet<String> { self.bindings().into_iter().map(|(_, store)| store.key().to_owned()).collect() }
}

pub type UnclaimedHeads = Vec<(String, String, StoreHint)>;

pub trait SweepHost {
    type SweepClaim: SweepTarget;
    type ListGate: SessionThread;
    fn claim_for_sweep<'a>(&'a self, key: &'a str) -> Pending<'a, Result<SweepClaim<Self::SweepClaim>, String>>;
    fn acquire_list_gate<'a>(&'a self) -> Pending<'a, Result<Option<Self::ListGate>, String>>;
    fn confirmed_list_names<'a>(&'a self, gate: &'a Self::ListGate, strict: bool) -> Pending<'a, Result<ListCheck, String>>;
}

pub trait WindowHost: SweepHost + SessionThread + Sized {
    type Guard: SessionThread;
    type Copies: CopyOps;
    fn copies(&self) -> &Self::Copies;
    fn acquire_guard<'a>(&'a self, key: &'a str) -> Pending<'a, Result<Option<Self::Guard>, String>>;
    fn write_list<'a>(&'a self, manifest: &'a SessionManifest) -> Pending<'a, Result<(), String>>;
    fn unlisted_heads<'a>(&'a self, skip: &'a BTreeSet<String>) -> Pending<'a, Result<Vec<(String, StoreHint)>, String>>;
    fn unclaimed_heads(&self) -> Pending<'_, Result<UnclaimedHeads, String>> { Box::pin(std::future::ready(Ok(Vec::new()))) }
    fn sweep_unclaimed<'a>(&'a self, _window: &'a str, _key: &'a str) -> Pending<'a, Result<SweepOutcome, String>> { Box::pin(std::future::ready(Ok(SweepOutcome::Kept))) }
    fn claim_unclaimed<'a>(&'a self, _window: &'a str, _key: &'a str, _mark: &'a StoreHint) -> Pending<'a, Result<Option<Self::SweepClaim>, String>> { Box::pin(std::future::ready(Ok(None))) }
    fn place_still_holds(&self, location: Option<&DocumentLocation>, origin: Option<&DocumentOrigin>, query: &ReopenQuery) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(path) = location.and_then(DocumentLocation::local_path) {
            return DestinationFingerprint::observe_path_with_cloud(&path, Some(query.file.bytes.saturating_add(1)), layer_ui::gallery::CloudState::Local) == layer_ui::FileObservation::Present(query.file.clone());
        }
        #[cfg(target_arch = "wasm32")]
        let _ = location;
        matches!(origin, Some(DocumentOrigin::Gallery { folder, entry }) if query.gallery_entries.contains(&GalleryRef { folder: folder.clone(), entry: entry.clone() }))
    }
    fn before_restore<'a>(&'a self, _key: &'a str) -> Pending<'a, Result<(), String>> { Box::pin(std::future::ready(Ok(()))) }
    fn missing_restore(&self, _key: &str) -> Result<(), String> { Ok(()) }
    fn set_restore_cause(&self, _key: &str, _cause: Option<&str>) -> Result<(), String> { Ok(()) }
    fn discard_set_aside<'a>(&'a self, _list: &'a Path) -> Pending<'a, Result<(), String>> { Box::pin(std::future::ready(Ok(()))) }
}

fn same_place(query: &ReopenQuery, location: Option<&DocumentLocation>, origin: Option<&DocumentOrigin>) -> bool {
    matches!(&query.origin, Some(target @ DocumentOrigin::Gallery { .. }) if origin == Some(target))
        || (query.location.is_some() && query.location.as_ref() == location)
}

pub struct ClaimedWindow<H: WindowHost> {
    pub host: H,
    pub key: String,
    pub manifest: SessionManifest,
    pub confirmed: bool,
    pub guards: BTreeMap<String, H::Guard>,
    pub unclean: BTreeSet<String>,
    pub causes: BTreeMap<String, String>,
    pub warnings: Vec<String>,
}

pub struct RecoveryWindow<H: WindowHost> {
    host: H,
    key: String,
    recovery: SessionRecovery,
    guards: BTreeMap<String, H::Guard>,
    unclean: BTreeSet<String>,
    durable: bool,
    first_sweep_due: bool,
    pending_release: BTreeSet<String>,
    sweep_retry: BTreeSet<String>,
    unclaimed: Vec<(String, String)>,
    warnings: Vec<String>,
    put_away_cutoff: u64,
    yield_sweep: Arc<AtomicUsize>,
}

impl<H: WindowHost> RecoveryWindow<H> {
    pub async fn start(claimed: ClaimedWindow<H>, placeholder: Option<u64>) -> Result<Self, String> {
        let recovery = SessionRecovery::claim(claimed.manifest, claimed.causes, placeholder)?;
        Ok(Self {
            host: claimed.host, key: claimed.key, recovery, guards: claimed.guards, unclean: claimed.unclean,
            durable: claimed.confirmed, first_sweep_due: true, pending_release: BTreeSet::new(), sweep_retry: BTreeSet::new(), unclaimed: Vec::new(), warnings: claimed.warnings, put_away_cutoff: 0, yield_sweep: Arc::new(AtomicUsize::new(0)),
        })
    }

    pub fn key(&self) -> &str { &self.key }
    pub fn host(&self) -> &H { &self.host }
    pub fn manifest(&self) -> &SessionManifest { self.recovery.manifest() }
    pub fn next(&self, live: &[&str]) -> RecoveryStep { self.recovery.next(live) }
    pub fn set_put_away_cutoff(&mut self, cutoff: u64) { self.put_away_cutoff = cutoff; }
    pub fn set_sweep_yield(&mut self, counter: Arc<AtomicUsize>) { self.yield_sweep = counter; }
    fn sweep_yielding(&self) -> bool { self.yield_sweep.load(Ordering::Acquire) > 0 }
    pub fn take_warnings(&mut self) -> Vec<String> { std::mem::take(&mut self.warnings) }

    fn binding(ticket: &RestoreTicket) -> u64 { MAX_SESSION_DRAWING_ID + ticket.generation() }
    fn member(&self, key: &str) -> bool { self.recovery.manifest().drawings.iter().any(|d| d.key == key) }

    async fn publish(&mut self, candidate: SessionRecovery, kind: PublishKind) -> Result<(), String> {
        let mut acquired = Vec::new();
        for drawing in &candidate.manifest().drawings {
            if self.guards.contains_key(&drawing.key) { continue; }
            match self.host.acquire_guard(&drawing.key).await {
                Ok(Some(guard)) => { self.guards.insert(drawing.key.clone(), guard); acquired.push(drawing.key.clone()); }
                result => {
                    for key in acquired { self.guards.remove(&key); }
                    return Err(result.err().unwrap_or_else(|| "Recovery drawing is already open".into()));
                }
            }
        }
        match self.host.write_list(candidate.manifest()).await {
            Ok(()) => {
                self.recovery = candidate;
                self.durable = true;
                let live: BTreeSet<String> = self.recovery.manifest().drawings.iter().map(|d| d.key.clone()).collect();
                let dropped: Vec<String> = self.pending_release.iter().filter(|key| !live.contains(*key)).cloned().collect();
                for key in &dropped { self.pending_release.remove(key); self.host.copies().release_key(key); }
                self.guards.retain(|key, _| live.contains(key));
                self.sweep_retry.extend(dropped);
                Ok(())
            }
            Err(error) => {
                self.durable = false;
                match kind {
                    PublishKind::Keep => self.recovery = candidate,
                    PublishKind::Attempt => { let _ = self.recovery.advance_generation(candidate.manifest().generation); }
                }
                Err(error)
            }
        }
    }

    pub async fn begin(&mut self, key: &str) -> Result<RestoreTicket, String> {
        let mut candidate = self.recovery.clone();
        let (ticket, _) = candidate.begin(key)?;
        if let Err(error) = self.publish(candidate, PublishKind::Attempt).await {
            self.recovery.fail(key, error.clone().into())?;
            return Err(error);
        }
        Ok(ticket)
    }

    pub async fn restore(&mut self, ticket: &RestoreTicket) -> Result<Option<(SessionDrawing, <H::Copies as CopyOps>::Restored, bool)>, Refusal> {
        let drawing = self.recovery.arm(ticket)?;
        self.host.before_restore(&drawing.key).await?;
        let Some(restored) = self.host.copies().restore_copy(Self::binding(ticket), &drawing.key).await? else {
            self.host.missing_restore(&drawing.key)?;
            return Ok(None);
        };
        let unclean = self.unclean.contains(&drawing.key);
        Ok(Some((drawing, restored, unclean)))
    }

    pub async fn copy(&mut self, key: &str) -> Result<<H::Copies as CopyOps>::Restored, String> {
        let asked = self.recovery.refusal(key).cloned().ok_or("The drawing was not refused")?;
        let agreed = asked.copy.ok_or("The drawing has no copy to open")?;
        let ticket = self.begin(key).await?;
        let copied = self.host.copies().duplicate_copy(Self::binding(&ticket), key, agreed).await;
        self.end(&ticket, Err(copied.as_ref().err().cloned().unwrap_or(asked))).await?;
        copied.map_err(String::from)
    }

    async fn finish_attempt(&mut self, candidate: SessionRecovery, ticket: &RestoreTicket, live: Option<u64>) {
        if let Err(error) = self.publish(candidate, PublishKind::Keep).await { self.warnings.push(error); }
        self.host.copies().finish_restore(Self::binding(ticket), live);
        self.sweep(false).await;
    }

    pub async fn end(&mut self, ticket: &RestoreTicket, result: Result<u64, Refusal>) -> Result<(), String> {
        let mut candidate = self.recovery.clone();
        candidate.end(ticket, result.clone())?;
        if let Err(Refusal { cause, .. }) = &result && let Err(error) = self.host.set_restore_cause(ticket.key(), Some(cause)) {
            self.warnings.push(format!("{cause}\n{error}"));
        }
        self.finish_attempt(candidate, ticket, result.as_ref().ok().copied()).await;
        if result.is_ok() && let Err(error) = self.host.set_restore_cause(ticket.key(), None) { self.warnings.push(error); }
        Ok(())
    }

    pub async fn end_unsaved(&mut self, ticket: &RestoreTicket) -> Result<(), String> {
        let mut candidate = self.recovery.clone();
        candidate.end_unsaved(ticket)?;
        self.finish_attempt(candidate, ticket, None).await;
        Ok(())
    }

    pub async fn choose(&mut self, key: &str, choice: RestoreChoice) -> Result<(), String> {
        let mut candidate = self.recovery.clone();
        if candidate.choose(key, choice)?.is_none() { self.recovery = candidate; return Ok(()); }
        self.remove(candidate, key, None).await.map(|_| ())
    }

    pub async fn close(&mut self, key: &str) -> Result<(), String> {
        if !self.member(key) {
            if !self.pending_release.contains(key) && !self.guards.contains_key(key) && self.host.copies().has_key(key) {
                self.host.copies().close_copy(key, CloseEnd::Release).await?;
                self.host.copies().release_key(key);
            }
            return Ok(());
        }
        let mut candidate = self.recovery.clone();
        candidate.close(key)?;
        self.remove(candidate, key, None).await.map(|_| ())
    }

    pub async fn settle(&mut self, report_key: Option<&str>) -> Result<Option<String>, String> {
        let mut report = Ok(None);
        for (id, key, keep) in self.host.copies().put_aways(self.put_away_cutoff) {
            let first = report_key == Some(key.as_str());
            match self.try_put_away(id, &key, keep).await {
                Ok(warning) => {
                    self.host.copies().finish_put_away(id);
                    if first { report = Ok(warning); } else if let Some(w) = warning { eprintln!("capy-recovery put-away {key}: {w}"); }
                }
                Err(error) => if first { report = Err(error); } else { eprintln!("capy-recovery put-away {key}: {error}"); },
            }
        }
        report
    }

    async fn try_put_away(&mut self, id: u64, key: &str, keep: <H::Copies as CopyOps>::Keep) -> Result<Option<String>, String> {
        if !self.member(key) && self.recovery.manifest().drawings.len() + KEEP_FREE_SLOTS > MAX_SESSION_DRAWINGS {
            return Err("Saved session list is reserved for unsaved drawings".into());
        }
        self.confirm_member(SessionDrawing { id, key: key.to_owned() }).await?;
        let mut candidate = self.recovery.clone();
        candidate.close(key)?;
        self.remove(candidate, key, Some(keep)).await
    }

    async fn confirm_member(&mut self, drawing: SessionDrawing) -> Result<(), String> {
        let member = self.member(&drawing.key);
        if member && self.durable { return Ok(()); }
        let mut staged = self.recovery.clone();
        if !member { staged.stage(vec![drawing], 0)?; }
        self.publish(staged, PublishKind::Keep).await
    }

    pub async fn write_discarded_preview(&self, key: &str, at_ms: u64, preview: &Preview) -> Result<bool, String> {
        if self.own_live().contains(key) { return Ok(false); }
        let SweepClaim::Claimed(store) = self.host.claim_for_sweep(key).await? else { return Ok(false) };
        if store.discarded_at().await? != Some(at_ms) { return Ok(false); }
        let Some(gate) = self.host.acquire_list_gate().await? else { return Ok(false) };
        let ListCheck::Names(names) = self.host.confirmed_list_names(&gate, true).await? else { return Ok(false) };
        if names.contains(key) { return Ok(false); }
        store.write_preview(preview).await?;
        Ok(true)
    }

    async fn other_confirmed_list_names(&self, key: &str) -> bool {
        let Ok(Some(gate)) = self.host.acquire_list_gate().await else { return false };
        matches!(self.host.confirmed_list_names(&gate, false).await, Ok(ListCheck::Names(names)) if names.contains(key))
    }

    async fn remove(&mut self, candidate: SessionRecovery, key: &str, keep: Option<<H::Copies as CopyOps>::Keep>) -> Result<Option<String>, String> {
        let is_keep = keep.is_some();
        let end = match keep {
            Some(keep) => CloseEnd::Keep(Box::new(keep)),
            None if self.other_confirmed_list_names(key).await => CloseEnd::Release,
            None => CloseEnd::Unneeded,
        };
        self.host.copies().close_copy(key, end).await?;
        self.pending_release.insert(key.to_owned());
        match (is_keep, self.publish(candidate, PublishKind::Keep).await) {
            (_, Ok(())) => { self.sweep(self.first_sweep_due).await; Ok(None) }
            (true, Err(warning)) => Ok(Some(warning)),
            (false, Err(error)) => Err(error),
        }
    }

    pub async fn reopen(&mut self, query: ReopenQuery) -> Option<(RestoreTicket, <H::Copies as CopyOps>::Restored)> {
        if let Err(error) = query.file.validate() { self.warnings.push(error); return None; }
        let _ = self.settle(None).await;
        if !self.durable && self.publish(self.recovery.clone(), PublishKind::Keep).await.is_err() { return None; }
        let own_live = self.own_live();
        let hints = match self.host.unlisted_heads(&own_live).await { Ok(h) => h, Err(w) => { self.warnings.push(w); return None; } };
        let mut candidates: Vec<_> = hints.into_iter().filter_map(|(key, hint)| match hint {
            StoreHint::Saved { generation, at_ms, bytes, sha256 } if !own_live.contains(&key) && bytes == query.file.bytes && sha256 == query.file.sha256 => {
                Some((std::cmp::Reverse(at_ms), key, generation))
            }
            _ => None,
        }).collect();
        candidates.sort();
        let mut fallbacks = Vec::new();
        for pass_same in [true, false] {
            for (at, key, generation) in if pass_same { std::mem::take(&mut candidates) } else { std::mem::take(&mut fallbacks) } {
                let mut fallback = false;
                let attempt = self.try_reopen_one(&key, generation, &query, pass_same, &mut fallback).await;
                if !matches!(attempt, Ok(Some(_))) { self.host.copies().finish_restore(REOPEN_BINDING, None); }
                match attempt {
                    Ok(Some(taken)) => return Some(taken),
                    Ok(None) => if fallback { fallbacks.push((at, key, generation)); },
                    Err(error) => { self.warnings.push(error); return None; }
                }
            }
        }
        None
    }

    async fn try_reopen_one(&mut self, key: &str, generation: PortableId, query: &ReopenQuery, pass_same: bool, fallback: &mut bool) -> Result<Option<(RestoreTicket, <H::Copies as CopyOps>::Restored)>, String> {
        let Ok(Some(guard)) = self.host.acquire_guard(key).await else { return Ok(None); };
        let Ok(Some(restore)) = self.host.copies().reopen_copy(REOPEN_BINDING, key, generation, &query.file).await else { return Ok(None); };
        let (loc, origin) = <H::Copies as CopyOps>::restored_place(&restore);
        let same = same_place(query, loc.as_ref(), origin.as_ref());
        let eligible = same || !self.host.place_still_holds(loc.as_ref(), origin.as_ref(), query);
        if (pass_same && !same) || !eligible { *fallback = pass_same && eligible; return Ok(None); }
        let free = match self.host.acquire_list_gate().await {
            Ok(Some(gate)) => matches!(self.host.confirmed_list_names(&gate, true).await, Ok(ListCheck::Names(names)) if !names.contains(key)),
            _ => false,
        };
        let mut candidate = self.recovery.clone();
        let Some((ticket, _)) = free.then(|| candidate.begin_reopen(key).ok()).flatten() else { return Ok(None); };
        self.guards.insert(key.to_owned(), guard);
        self.publish(candidate, PublishKind::Attempt).await?;
        self.host.copies().finish_restore(REOPEN_BINDING, Some(Self::binding(&ticket)));
        Ok(Some((ticket, restore)))
    }

    pub async fn checkpoint(&mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<<H::Copies as CopyOps>::Capture>) -> Result<(), String> {
        self.host.copies().check_captures(&live, &captures)?;
        if !self.durable || live.iter().any(|d| !self.member(&d.key)) {
            let mut staged = self.recovery.clone();
            staged.stage(live.clone(), active)?;
            self.publish(staged, PublishKind::Keep).await?;
        }
        self.host.copies().write_captures(&live, captures, clean_exit).await?;
        let _ = self.settle(None).await;
        let mut checkpoint = self.recovery.clone();
        checkpoint.checkpoint(live, active, clean_exit)?;
        if checkpoint.manifest() != self.recovery.manifest() { self.publish(checkpoint, PublishKind::Keep).await?; }
        self.sweep(self.first_sweep_due).await;
        Ok(())
    }

    fn own_live(&self) -> BTreeSet<String> {
        let mut own_live: BTreeSet<String> = self.recovery.manifest().drawings.iter().map(|d| d.key.clone()).collect();
        own_live.extend(self.guards.keys().cloned());
        own_live.extend(self.pending_release.iter().cloned());
        own_live.extend(self.host.copies().live_binding_keys());
        own_live
    }

    pub async fn sweep(&mut self, all: bool) {
        if !self.durable || self.sweep_yielding() { return; }
        let mut pending = std::mem::take(&mut self.sweep_retry);
        let own_live = self.own_live();
        if all {
            match self.host.unlisted_heads(&own_live).await {
                Ok(hints) => {
                    pending.extend(hints.into_iter().filter_map(|(key, hint)| deletable(&hint).then_some(key)));
                    self.first_sweep_due = false;
                }
                Err(warning) => self.warnings.push(warning),
            }
            match self.host.unclaimed_heads().await {
                Ok(hints) => self.unclaimed = hints.into_iter().filter(|(_, _, hint)| deletable(hint)).map(|(window, key, _)| (window, key)).collect(),
                Err(warning) => self.warnings.push(warning),
            }
        }
        let mut iter = pending.into_iter();
        while let Some(key) = iter.next() {
            if self.sweep_yielding() {
                self.sweep_retry.insert(key);
                self.sweep_retry.extend(iter);
                return;
            }
            match sweep_copy(&self.host, &key, &own_live).await {
                Ok(SweepOutcome::Deleted | SweepOutcome::Kept) => {}
                Ok(SweepOutcome::Busy) => { self.sweep_retry.insert(key); }
                Err(warning) => self.warnings.push(warning),
            }
        }
        while !self.sweep_yielding() && let Some((window, key)) = self.unclaimed.pop() {
            if let Err(warning) = self.host.sweep_unclaimed(&window, &key).await { self.warnings.push(warning); }
        }
    }

    pub async fn discard_set_aside(&self, list: &Path) -> Result<(), String> { self.host.discard_set_aside(list).await }
}

pub async fn sweep_copy<H: SweepHost>(host: &H, key: &str, own_live: &BTreeSet<String>) -> Result<SweepOutcome, String> {
    if own_live.contains(key) { return Ok(SweepOutcome::Kept); }
    let claim = match host.claim_for_sweep(key).await? {
        SweepClaim::Claimed(claim) => claim,
        SweepClaim::Missing => return Ok(SweepOutcome::Kept),
        SweepClaim::Busy => return Ok(SweepOutcome::Busy),
    };
    if !claim.is_deletable().await? { return Ok(SweepOutcome::Kept); }
    let Some(gate) = host.acquire_list_gate().await? else { return Ok(SweepOutcome::Busy); };
    match host.confirmed_list_names(&gate, true).await? {
        ListCheck::Busy => Ok(SweepOutcome::Busy),
        ListCheck::Blocked => Ok(SweepOutcome::Kept),
        ListCheck::Names(names) if names.contains(key) => Ok(SweepOutcome::Kept),
        ListCheck::Names(_) => { claim.destroy().await?; Ok(SweepOutcome::Deleted) }
    }
}

const LISTS_BUSY: &str = "Another window's drawings can't be checked now";
const NOT_DISCARDED: &str = "This drawing is no longer among the deleted ones";

pub async fn claim_marked<H: SweepHost<SweepClaim = SessionStore>>(host: &H, key: &str, mark: &StoreHint) -> Result<Option<SessionStore>, String> {
    let SweepClaim::Claimed(store) = host.claim_for_sweep(key).await? else { return Ok(None) };
    if store.hint().await? != *mark { return Ok(None); }
    let gate = host.acquire_list_gate().await?.ok_or(LISTS_BUSY)?;
    let ListCheck::Names(names) = host.confirmed_list_names(&gate, true).await? else { return Err(LISTS_BUSY.into()) };
    Ok((!names.contains(key)).then_some(store))
}

impl<H: WindowHost<Copies = SessionStores, SweepClaim = SessionStore>> RecoveryWindow<H> {
    async fn claim_discarded(&self, window: Option<&str>, key: &str, mark: &StoreHint) -> Result<Option<SessionStore>, String> {
        match window {
            Some(window) => self.host.claim_unclaimed(window, key, mark).await,
            None if self.own_live().contains(key) => Ok(None),
            None => claim_marked(&self.host, key, mark).await,
        }
    }

    async fn release_discarded(&mut self, entry: &Discarded, mut source: SessionStore) -> Result<(), String> {
        source.mark_unneeded().await?;
        drop(source);
        match &entry.window {
            Some(window) => self.unclaimed.push((window.clone(), entry.key.clone())),
            None => { self.sweep_retry.insert(entry.key.clone()); }
        }
        self.sweep(false).await;
        Ok(())
    }

    async fn discard(&mut self, drawing: SessionDrawing, capture: Option<SessionCapture>, at_ms: u64) -> Result<(), String> {
        let key = drawing.key.clone();
        self.confirm_member(drawing).await?;
        let mut candidate = self.recovery.clone();
        candidate.close(&key)?;
        CopyOps::close_copy(self.host.copies(), &key, CloseEnd::Discard { capture: capture.map(Box::new), at_ms }).await?;
        self.pending_release.insert(key.clone());
        if let Err(error) = self.publish(candidate, PublishKind::Attempt).await {
            self.pending_release.remove(&key);
            self.host.copies().keep_open(&key);
            return Err(error);
        }
        self.sweep(self.first_sweep_due).await;
        Ok(())
    }

    async fn discarded(&self) -> Result<Vec<Discarded>, String> {
        let own = self.host.unlisted_heads(&self.own_live()).await?.into_iter().map(|(key, mark)| (None, key, mark));
        let elsewhere = self.host.unclaimed_heads().await?.into_iter().map(|(window, key, mark)| (Some(window), key, mark));
        let mut found = Vec::new();
        for (window, key, mark) in own.chain(elsewhere) {
            let StoreHint::Discarded { at_ms, .. } = mark else { continue };
            let Ok(Some(mut store)) = self.claim_discarded(window.as_deref(), &key, &mark).await else { continue };
            let Ok(bytes) = store.stored_bytes().await else { continue };
            let (metadata, size) = store.describe().await.unwrap_or_default();
            let name = serde_json::from_value::<SessionDocumentState>(metadata).ok().and_then(|state| state.name().map(str::to_owned));
            found.push(Discarded { window, key, mark, at_ms, name, size, bytes });
        }
        Ok(found)
    }

    async fn read_discarded_preview(&self, entry: &Discarded) -> Result<Option<Preview>, String> {
        let Some(store) = self.claim_discarded(entry.window.as_deref(), &entry.key, &entry.mark).await? else { return Ok(None) };
        store.read_preview().await
    }

    async fn restore_discarded(&mut self, entry: &Discarded, id: u64, agreed: Option<CopyOffer>, localizer: &Localizer) -> Result<SessionDrawing, Refusal> {
        let mut source = self.claim_discarded(entry.window.as_deref(), &entry.key, &entry.mark).await?.ok_or(NOT_DISCARDED)?;
        let (limits, cancelled, budget, check) = (ProjectLimits::for_import(), AtomicBool::new(false), layer_core::MemoryBudget::process(), SessionRestore::validate_core);
        let open = match &agreed {
            Some(agreed) => source.copy(agreed, limits, &cancelled, budget, check).await?,
            None => source.load_checked(limits, &cancelled, budget, check).await?.ok_or(NOT_DISCARDED)?,
        };
        let mut copy = SessionRestore::from_core(open)?.into_copy(localizer);
        copy.state.gallery = Some(DocumentOrigin::External);
        let drawing = SessionDrawing { id, key: PortableId::random().to_string() };
        if let Err(error) = self.write_restored(&drawing, copy).await {
            let _ = self.close(&drawing.key).await;
            return Err(error.into());
        }
        let _ = self.release_discarded(entry, source).await;
        Ok(drawing)
    }

    async fn write_restored(&mut self, drawing: &SessionDrawing, copy: SessionRestore) -> Result<(), String> {
        let metadata = serde_json::to_value(&copy.state).map_err(|error| error.to_string())?;
        let artwork = copy.editor.capture(0, Default::default()).map_err(|error| error.to_string())?;
        let capture = copy.editor.capture_session(artwork).map_err(|error| error.to_string())?;
        self.confirm_member(drawing.clone()).await?;
        self.host.copies().write_new(&drawing.key, &capture, metadata.into()).await
    }

    async fn delete_discarded(&mut self, entry: &Discarded) -> Result<(), String> {
        let source = self.claim_discarded(entry.window.as_deref(), &entry.key, &entry.mark).await?.ok_or(NOT_DISCARDED)?;
        self.release_discarded(entry, source).await
    }
}

impl<H: WindowHost<Copies = SessionStores, SweepClaim = SessionStore>> RecoverySession for RecoveryWindow<H> {
    fn stores(&self) -> &SessionStores { self.host.copies() }
    fn active_key(&self) -> Option<String> { self.recovery.active_key().map(str::to_owned) }
    fn saved_keys(&self) -> Vec<String> { self.recovery.manifest().drawings.iter().map(|d| d.key.clone()).collect() }
    fn next(&self, live: &[&str]) -> RecoveryStep { RecoveryWindow::next(self, live) }
    fn begin<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<RestoreTicket, String>> { Box::pin(RecoveryWindow::begin(self, key)) }
    fn copy<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<Box<SessionRestore>, String>> { Box::pin(RecoveryWindow::copy(self, key)) }
    fn restore<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<Option<Restored>, Refusal>> {
        Box::pin(async move { Ok(RecoveryWindow::restore(self, ticket).await?.map(|(drawing, restore, recovered)| Restored { drawing, restore, recovered })) })
    }
    fn end<'a>(&'a mut self, ticket: &'a RestoreTicket, result: Result<u64, Refusal>) -> Pending<'a, Result<(), String>> { Box::pin(RecoveryWindow::end(self, ticket, result)) }
    fn end_unsaved<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<(), String>> { Box::pin(RecoveryWindow::end_unsaved(self, ticket)) }
    fn choose<'a>(&'a mut self, key: &'a str, choice: RestoreChoice) -> Pending<'a, Result<(), String>> { Box::pin(RecoveryWindow::choose(self, key, choice)) }
    fn checkpoint<'a>(&'a mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<Capture>) -> Pending<'a, Result<(), String>> {
        Box::pin(RecoveryWindow::checkpoint(self, live, active, clean_exit, captures))
    }
    fn protect(&mut self, hold: SaveHold, target: DoubtTarget, file: DestinationFingerprint, capture: Capture) -> Pending<'_, Result<Option<SaveProof>, String>> {
        Box::pin(async move {
            self.host.copies().check_captures(std::slice::from_ref(&capture.drawing), std::slice::from_ref(&capture))?;
            self.confirm_member(capture.drawing.clone()).await?;
            hold.protect(target, file, capture).await
        })
    }
    fn close<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<(), String>> { Box::pin(RecoveryWindow::close(self, key)) }
    fn discard(&mut self, drawing: SessionDrawing, capture: Option<SessionCapture>, at_ms: u64) -> Pending<'_, Result<(), String>> { Box::pin(RecoveryWindow::discard(self, drawing, capture, at_ms)) }
    fn discarded(&mut self) -> Pending<'_, Result<Vec<Discarded>, String>> { Box::pin(RecoveryWindow::discarded(self)) }
    fn read_discarded_preview<'a>(&'a mut self, entry: &'a Discarded) -> Pending<'a, Result<Option<Preview>, String>> { Box::pin(RecoveryWindow::read_discarded_preview(self, entry)) }
    fn write_discarded_preview<'a>(&'a mut self, key: &'a str, at_ms: u64, preview: &'a Preview) -> Pending<'a, Result<bool, String>> { Box::pin(RecoveryWindow::write_discarded_preview(self, key, at_ms, preview)) }
    fn restore_discarded<'a>(&'a mut self, entry: &'a Discarded, id: u64, agreed: Option<CopyOffer>, localizer: &'a Localizer) -> Pending<'a, Result<SessionDrawing, Refusal>> { Box::pin(RecoveryWindow::restore_discarded(self, entry, id, agreed, localizer)) }
    fn delete_discarded<'a>(&'a mut self, entry: &'a Discarded) -> Pending<'a, Result<(), String>> { Box::pin(RecoveryWindow::delete_discarded(self, entry)) }
    fn settle<'a>(&'a mut self, report: Option<&'a str>) -> Pending<'a, Result<Option<String>, String>> { Box::pin(RecoveryWindow::settle(self, report)) }
    fn reopen<'a>(&'a mut self, query: ReopenQuery) -> Pending<'a, Option<Reopened>> {
        Box::pin(async move { RecoveryWindow::reopen(self, query).await.map(|(ticket, restore)| Reopened { ticket, restore }) })
    }
    fn discard_set_aside<'a>(&'a self, list: &'a Path) -> Pending<'a, Result<(), String>> { Box::pin(RecoveryWindow::discard_set_aside(self, list)) }
    fn set_put_away_cutoff(&mut self, cutoff: u64) { RecoveryWindow::set_put_away_cutoff(self, cutoff); }
    fn set_sweep_yield(&mut self, counter: Arc<AtomicUsize>) { RecoveryWindow::set_sweep_yield(self, counter); }
    fn take_warnings(&mut self) -> Vec<String> { RecoveryWindow::take_warnings(self) }
}

pub type Opened = Result<(Box<dyn RecoverySession>, Opening), OpenFailure>;

#[cfg(not(target_arch = "wasm32"))]
pub fn open(sessions: &Path, layout: SessionLayout) -> Pending<'_, Option<Opened>> {
    Box::pin(async move { Some(crate::session_recovery::open_native(sessions, layout).await) })
}
#[cfg(target_arch = "wasm32")]
pub fn open(_sessions: &Path, _layout: SessionLayout) -> Pending<'_, Option<Opened>> {
    Box::pin(async { Some(crate::browser_recovery::open().await) })
}
#[cfg(not(target_arch = "wasm32"))]
pub fn sessions(roots: Option<&crate::StorageRoots>) -> Option<PathBuf> { roots.map(crate::StorageRoots::sessions) }
#[cfg(target_arch = "wasm32")]
pub fn sessions(_roots: Option<&crate::StorageRoots>) -> Option<PathBuf> { Some(PathBuf::new()) }

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "recovery_model_tests.rs"]
mod model_tests;
