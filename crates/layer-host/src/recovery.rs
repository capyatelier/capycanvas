use crate::session_stores::{CapturePreparation, SessionStores, StoreResult};
use layer_core::{ProjectLimits, package::session_store::{SessionStore, SweepClaim}};
use layer_ui::session_recovery::{MAX_SESSION_DRAWING_ID, RecoveryStep, RestoreChoice, RestoreTicket, SessionCapture, SessionDrawing, SessionManifest, SessionRecovery, SessionRestore, SessionStamp};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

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
pub struct Capture { pub drawing: SessionDrawing, pub capture: SessionCapture, pub stamp: SessionStamp, pub prepare: Option<CapturePreparation> }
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
    fn restore<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<Option<Restored>, String>>;
    fn end<'a>(&'a mut self, ticket: &'a RestoreTicket, result: Result<u64, String>) -> Pending<'a, Result<(), String>>;
    fn end_unsaved<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<(), String>>;
    fn choose<'a>(&'a mut self, key: &'a str, choice: RestoreChoice) -> Pending<'a, Result<(), String>>;
    fn checkpoint<'a>(&'a mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<Capture>) -> Pending<'a, Result<(), String>>;
    fn close<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<(), String>>;
    fn discard_set_aside<'a>(&'a self, list: &'a Path) -> Pending<'a, Result<(), String>>;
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
}

impl SweepTarget for SessionStore {
    fn is_deletable(&self) -> Pending<'_, Result<bool, String>> { Box::pin(SessionStore::is_deletable(self)) }
    fn destroy(self) -> Pending<'static, Result<(), String>> { Box::pin(SessionStore::destroy(self)) }
}

pub type RestoredCopy<R> = Option<(R, bool)>;

pub trait CopyOps: SessionThread {
    type Capture;
    type Restored;
    fn check_captures(&self, live: &[SessionDrawing], captures: &[Self::Capture]) -> Result<(), String>;
    fn write_captures<'a>(&'a self, live: &'a [SessionDrawing], captures: Vec<Self::Capture>, clean_exit: bool) -> Pending<'a, Result<(), String>>;
    fn restore_copy<'a>(&'a self, binding: u64, key: &'a str) -> Pending<'a, Result<RestoredCopy<Self::Restored>, String>>;
    fn close_copy<'a>(&'a self, key: &'a str, mark: bool) -> Pending<'a, Result<(), String>>;
    fn finish_restore(&self, binding: u64, live: Option<u64>);
    fn release_key(&self, key: &str);
    fn live_binding_keys(&self) -> BTreeSet<String>;
}

impl CopyOps for SessionStores {
    type Capture = Capture;
    type Restored = Box<SessionRestore>;
    fn check_captures(&self, live: &[SessionDrawing], captures: &[Capture]) -> Result<(), String> {
        let mut seen = BTreeSet::new();
        if captures.iter().any(|c| !live.contains(&c.drawing) || !seen.insert(c.drawing.key.as_str())) {
            return Err("Each capture must be of a different live drawing".into());
        }
        let bound = self.bindings();
        if live.iter().any(|d| !bound.iter().any(|(id, store)| *id == d.id && store.key() == d.key)) {
            return Err("A drawing is saved only into the store this window gave it".into());
        }
        Ok(())
    }
    fn write_captures<'a>(&'a self, live: &'a [SessionDrawing], captures: Vec<Capture>, clean_exit: bool) -> Pending<'a, Result<(), String>> {
        Box::pin(async move {
            let bound = self.bindings();
            let mut saved = BTreeSet::new();
            for Capture { drawing, capture, stamp, prepare } in captures {
                let binding = bound.iter().find(|(id, store)| *id == drawing.id && store.key() == drawing.key)
                    .map(|(_, store)| store).ok_or("A drawing is saved only into the store this window gave it")?;
                if self.is_current(drawing.id, &stamp)
                    || matches!(self.checkpoint_bound(binding, capture, stamp, true, prepare)?.await?, StoreResult::Checkpoint(_)) {
                    saved.insert(drawing.key);
                }
            }
            if clean_exit && live.iter().any(|d| !saved.contains(&d.key)) {
                return Err("The latest drawing changes were not saved before closing".into());
            }
            Ok(())
        })
    }
    fn restore_copy<'a>(&'a self, binding: u64, key: &'a str) -> Pending<'a, Result<RestoredCopy<Box<SessionRestore>>, String>> {
        Box::pin(async move {
            self.adopt_listed(binding, key)?;
            match self.restore(binding, ProjectLimits::for_import())?.await? {
                StoreResult::Restored { session: Some(restore), recovered_previous } => Ok(Some((restore, recovered_previous))),
                StoreResult::Restored { session: None, .. } => Ok(None),
                _ => Err("Unexpected drawing storage reply".into()),
            }
        })
    }
    fn close_copy<'a>(&'a self, key: &'a str, mark: bool) -> Pending<'a, Result<(), String>> {
        Box::pin(async move {
            match self.close_copy(key, mark)?.await? {
                StoreResult::MarkedUnneeded => Ok(()),
                _ => Err("The drawing's copy is still being written; close it again".into()),
            }
        })
    }
    fn finish_restore(&self, binding: u64, live: Option<u64>) {
        match live { Some(live) => self.transfer_binding(binding, live), None => self.release_binding(binding) }
    }
    fn release_key(&self, key: &str) { SessionStores::release_key(self, key); }
    fn live_binding_keys(&self) -> BTreeSet<String> { self.bindings().into_iter().map(|(_, store)| store.key().to_owned()).collect() }
}

pub trait WindowHost: SessionThread + Sized {
    type Guard: SessionThread;
    type Copies: CopyOps;
    type SweepClaim: SweepTarget;
    type ListGate: SessionThread;
    fn copies(&self) -> &Self::Copies;
    fn acquire_guard<'a>(&'a self, key: &'a str) -> Pending<'a, Result<Option<Self::Guard>, String>>;
    fn write_list<'a>(&'a self, manifest: &'a SessionManifest) -> Pending<'a, Result<(), String>>;
    fn sweep_candidates<'a>(&'a self) -> Pending<'a, Result<Vec<String>, String>>;
    fn claim_for_sweep<'a>(&'a self, key: &'a str) -> Pending<'a, Result<SweepClaim<Self::SweepClaim>, String>>;
    fn acquire_list_gate<'a>(&'a self) -> Pending<'a, Result<Option<Self::ListGate>, String>>;
    fn confirmed_list_names<'a>(&'a self, gate: &'a Self::ListGate, strict: bool) -> Pending<'a, Result<ListCheck, String>>;
    fn before_restore<'a>(&'a self, _key: &'a str) -> Pending<'a, Result<(), String>> { Box::pin(std::future::ready(Ok(()))) }
    fn missing_restore(&self, _key: &str) -> Result<(), String> { Ok(()) }
    fn set_restore_cause(&self, _key: &str, _cause: Option<&str>) -> Result<(), String> { Ok(()) }
    fn discard_set_aside<'a>(&'a self, _list: &'a Path) -> Pending<'a, Result<(), String>> { Box::pin(std::future::ready(Ok(()))) }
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
    pending_release: BTreeSet<String>,
    sweep_retry: BTreeSet<String>,
    warnings: Vec<String>,
}

impl<H: WindowHost> RecoveryWindow<H> {
    pub async fn start(claimed: ClaimedWindow<H>, placeholder: Option<u64>) -> Result<Self, String> {
        let recovery = SessionRecovery::claim(claimed.manifest, claimed.causes, placeholder)?;
        let mut window = Self {
            host: claimed.host, key: claimed.key, recovery, guards: claimed.guards, unclean: claimed.unclean,
            durable: claimed.confirmed, pending_release: BTreeSet::new(), sweep_retry: BTreeSet::new(), warnings: claimed.warnings,
        };
        window.sweep(true).await;
        Ok(window)
    }

    pub fn key(&self) -> &str { &self.key }
    pub fn host(&self) -> &H { &self.host }
    pub fn manifest(&self) -> &SessionManifest { self.recovery.manifest() }
    pub fn next(&self, live: &[&str]) -> RecoveryStep { self.recovery.next(live) }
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
            self.recovery.fail(key, error.clone())?;
            return Err(error);
        }
        Ok(ticket)
    }

    pub async fn restore(&mut self, ticket: &RestoreTicket) -> Result<Option<(SessionDrawing, <H::Copies as CopyOps>::Restored, bool)>, String> {
        let drawing = self.recovery.arm(ticket)?;
        self.host.before_restore(&drawing.key).await?;
        let Some((restored, recovered_previous)) = self.host.copies().restore_copy(Self::binding(ticket), &drawing.key).await? else {
            self.host.missing_restore(&drawing.key)?;
            return Ok(None);
        };
        Ok(Some((drawing.clone(), restored, self.unclean.contains(&drawing.key) || recovered_previous)))
    }

    async fn finish_attempt(&mut self, candidate: SessionRecovery, ticket: &RestoreTicket, live: Option<u64>) {
        if let Err(error) = self.publish(candidate, PublishKind::Keep).await { self.warnings.push(error); }
        self.host.copies().finish_restore(Self::binding(ticket), live);
        self.sweep(false).await;
    }

    pub async fn end(&mut self, ticket: &RestoreTicket, result: Result<u64, String>) -> Result<(), String> {
        let mut candidate = self.recovery.clone();
        candidate.end(ticket, result.clone())?;
        if let Err(cause) = &result && let Err(error) = self.host.set_restore_cause(ticket.key(), Some(cause)) {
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
        self.remove(candidate, key).await
    }

    pub async fn close(&mut self, key: &str) -> Result<(), String> {
        if !self.member(key) {
            if !self.pending_release.contains(key) && !self.guards.contains_key(key) { self.host.copies().release_key(key); }
            return Ok(());
        }
        let mut candidate = self.recovery.clone();
        candidate.close(key)?;
        self.remove(candidate, key).await
    }

    async fn other_confirmed_list_names(&self, key: &str) -> bool {
        let Ok(Some(gate)) = self.host.acquire_list_gate().await else { return false };
        matches!(self.host.confirmed_list_names(&gate, false).await, Ok(ListCheck::Names(names)) if names.contains(key))
    }

    async fn remove(&mut self, candidate: SessionRecovery, key: &str) -> Result<(), String> {
        let mark = !self.other_confirmed_list_names(key).await;
        self.host.copies().close_copy(key, mark).await?;
        self.pending_release.insert(key.to_owned());
        self.publish(candidate, PublishKind::Keep).await?;
        self.sweep(false).await;
        Ok(())
    }

    pub async fn checkpoint(&mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<<H::Copies as CopyOps>::Capture>) -> Result<(), String> {
        self.host.copies().check_captures(&live, &captures)?;
        if !self.durable || live.iter().any(|d| !self.member(&d.key)) {
            let mut staged = self.recovery.clone();
            staged.stage(live.clone(), active)?;
            self.publish(staged, PublishKind::Keep).await?;
        }
        self.host.copies().write_captures(&live, captures, clean_exit).await?;
        let mut checkpoint = self.recovery.clone();
        checkpoint.checkpoint(live, active, clean_exit)?;
        if checkpoint.manifest() != self.recovery.manifest() {
            self.publish(checkpoint, PublishKind::Keep).await?;
        }
        self.sweep(false).await;
        Ok(())
    }

    pub async fn sweep(&mut self, all: bool) {
        if !self.durable { return; }
        let mut pending = std::mem::take(&mut self.sweep_retry);
        if all {
            match self.host.sweep_candidates().await {
                Ok(candidates) => pending.extend(candidates),
                Err(warning) => { self.warnings.push(warning); return; }
            }
        }
        if pending.is_empty() { return; }
        let mut own_live: BTreeSet<String> = self.recovery.manifest().drawings.iter().map(|d| d.key.clone()).collect();
        own_live.extend(self.guards.keys().cloned());
        own_live.extend(self.pending_release.iter().cloned());
        own_live.extend(self.host.copies().live_binding_keys());
        for key in pending {
            match sweep_copy(&self.host, &key, &own_live).await {
                Ok(SweepOutcome::Deleted | SweepOutcome::Kept) => {}
                Ok(SweepOutcome::Busy) => { self.sweep_retry.insert(key); }
                Err(warning) => self.warnings.push(warning),
            }
        }
    }

    pub async fn discard_set_aside(&self, list: &Path) -> Result<(), String> { self.host.discard_set_aside(list).await }
}

pub async fn sweep_copy<H: WindowHost>(host: &H, key: &str, own_live: &BTreeSet<String>) -> Result<SweepOutcome, String> {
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

impl<H: WindowHost<Copies = SessionStores>> RecoverySession for RecoveryWindow<H> {
    fn stores(&self) -> &SessionStores { self.host.copies() }
    fn active_key(&self) -> Option<String> { self.recovery.active_key().map(str::to_owned) }
    fn saved_keys(&self) -> Vec<String> { self.recovery.manifest().drawings.iter().map(|d| d.key.clone()).collect() }
    fn next(&self, live: &[&str]) -> RecoveryStep { RecoveryWindow::next(self, live) }
    fn begin<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<RestoreTicket, String>> { Box::pin(RecoveryWindow::begin(self, key)) }
    fn restore<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<Option<Restored>, String>> {
        Box::pin(async move { Ok(RecoveryWindow::restore(self, ticket).await?.map(|(drawing, restore, recovered)| Restored { drawing, restore, recovered })) })
    }
    fn end<'a>(&'a mut self, ticket: &'a RestoreTicket, result: Result<u64, String>) -> Pending<'a, Result<(), String>> { Box::pin(RecoveryWindow::end(self, ticket, result)) }
    fn end_unsaved<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<(), String>> { Box::pin(RecoveryWindow::end_unsaved(self, ticket)) }
    fn choose<'a>(&'a mut self, key: &'a str, choice: RestoreChoice) -> Pending<'a, Result<(), String>> { Box::pin(RecoveryWindow::choose(self, key, choice)) }
    fn checkpoint<'a>(&'a mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<Capture>) -> Pending<'a, Result<(), String>> {
        Box::pin(RecoveryWindow::checkpoint(self, live, active, clean_exit, captures))
    }
    fn close<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<(), String>> { Box::pin(RecoveryWindow::close(self, key)) }
    fn discard_set_aside<'a>(&'a self, list: &'a Path) -> Pending<'a, Result<(), String>> { Box::pin(RecoveryWindow::discard_set_aside(self, list)) }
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
