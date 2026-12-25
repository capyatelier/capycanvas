pub mod legacy_import;

use crate::recovery::{Capture, Notice, OpenFailure, Opened, Opening, Pending, RecoverySession, Restored};
use crate::session_stores::{SessionStores, StoreResult};
use layer_core::{PortableId, ProjectLimits, package::session_store::{CompactionActivity, MetadataStore}};
use layer_ui::session_recovery::{MAX_SESSION_DRAWING_ID, RecoveryStep, RestoreChoice, RestoreTicket, SessionDrawing, SessionManifest, SessionRecovery, import::merge_window};
use layer_web_store as transport;
use std::{cell::Cell, collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicBool, Ordering}}};
use wasm_bindgen_futures::{JsFuture, spawn_local};

const WINDOW_BYTES: u64 = 1024 * 1024;

thread_local! { static STORAGE_KEPT: Cell<Option<bool>> = const { Cell::new(None) } }

pub(crate) fn storage_kept() -> Option<bool> { STORAGE_KEPT.get() }

pub fn coordinator() -> SessionStores {
    SessionStores::with_opener("drawings".into(), Arc::new(transport::BrowserStoreOpener),
        Arc::new(|work| spawn_local(work.run_async())), Arc::new(transport::wake), || js_sys::Date::now() as u64, CompactionActivity::default())
}

pub async fn collect_unreferenced(stores: &SessionStores) {
    let mut roots: BTreeSet<_> = stores.bindings().into_iter().map(|(_, binding)| binding.key().to_owned()).collect();
    let (Ok(windows), Ok(drawings)) = (transport::directories("windows").await, transport::directories("drawings").await) else { return };
    for key in windows {
        let Ok(Some(io)) = transport::transport(&format!("windows/{key}")).await else { return };
        let Ok(manifest) = SessionManifest::read_index(&MetadataStore::new(io, WINDOW_BYTES)).await else { return };
        roots.extend(manifest.into_iter().flat_map(|manifest| manifest.drawings).map(|drawing| drawing.key));
    }
    for key in drawings.into_iter().filter(|key| !roots.contains(key)) { transport::collect_unreferenced(&format!("drawings/{key}")).await; }
}

struct Window { store: MetadataStore }

impl Window {
    async fn open(key: &str, transient: Option<Arc<AtomicBool>>) -> Result<Option<Self>, String> {
        let Some(io) = transport::observed_transport(&format!("windows/{key}"), transient).await? else { return Ok(None) };
        Ok(Some(Self { store: MetadataStore::new(io, WINDOW_BYTES) }))
    }
    fn location(key: &str) -> PathBuf { Path::new("windows").join(key) }
}

pub struct BrowserRecovery {
    window: Window,
    stores: SessionStores,
    recovery: SessionRecovery,
    unclean: BTreeSet<String>,
    held: Vec<String>,
    warnings: Vec<String>,
}

pub async fn open() -> Opened {
    if !transport::configured() { return Err(OpenFailure { error: "Drawing storage unavailable".into(), opening: Opening::default() }) }
    spawn_local(keep_storage());
    let stores = coordinator();
    let mut opening = Opening::default();
    let mut warnings = legacy_import::import_all(&stores).await.unwrap_or_else(|error| vec![error]);
    let claimed = claim(&mut opening).await;
    let (window, saved, unclean) = claimed.map_err(|error| OpenFailure { error, opening: std::mem::take(&mut opening) })?;
    let recovery = SessionRecovery::claim(saved, BTreeMap::new(), None).map_err(|error| OpenFailure { error, opening: std::mem::take(&mut opening) })?;
    collect_unreferenced(&stores).await;
    warnings.retain(|warning| !warning.is_empty());
    let session = BrowserRecovery { window, stores, recovery, unclean, held: Vec::new(), warnings };
    Ok((Box::new(session) as Box<dyn RecoverySession>, opening))
}

async fn keep_storage() {
    let Some(storage) = web_sys::window().map(|window| window.navigator().storage()) else { return };
    let kept = async {
        if JsFuture::from(storage.persisted().ok()?).await.ok()?.as_bool()? { return Some(true) }
        JsFuture::from(storage.persist().ok()?).await.ok()?.as_bool()
    }.await;
    STORAGE_KEPT.set(Some(kept == Some(true)));
    let outcome = match kept { Some(true) => "kept", Some(false) => "not kept", None => "unavailable" };
    web_sys::console::info_1(&format!("Capy Canvas recovery storage: {outcome}").into());
}

async fn claim(opening: &mut Opening) -> Result<(Window, SessionManifest, BTreeSet<String>), String> {
    let (mut adopted, mut spare) = (Vec::new(), None);
    for key in transport::directories("windows").await? {
        let transient = Arc::new(AtomicBool::new(false));
        let window = match Window::open(&key, Some(transient.clone())).await {
            Ok(Some(window)) => window,
            Ok(None) => continue,
            Err(error) => { opening.unreadable.push(Notice { path: Window::location(&key), error }); continue; }
        };
        match SessionManifest::read_index(&window.store).await {
            Ok(Some(saved)) if !saved.drawings.is_empty() => adopted.push((key, window, saved)),
            Ok(saved) => { spare.get_or_insert((key, window, saved.unwrap_or_default())); }
            Err(error) => {
                if !transient.load(Ordering::Relaxed) && let Err(failure) = window.store.set_aside().await {
                    opening.unreadable.push(Notice { path: Window::location(&key), error: failure });
                }
                opening.unreadable.push(Notice { path: Window::location(&key), error });
            }
        }
    }
    let unclean = adopted.iter().filter(|(_, _, saved)| !saved.clean_exit).flat_map(|(_, _, saved)| saved.drawings.iter().map(|drawing| drawing.key.clone())).collect();
    let mut windows = adopted.into_iter();
    let Some((_, window, mut saved)) = windows.next().or(spare) else {
        let window = Window::open(&PortableId::random().to_string(), None).await?.ok_or("Session storage is already open")?;
        return Ok((window, SessionManifest::default(), unclean));
    };
    let others = windows.collect::<Vec<_>>();
    if others.is_empty() { return Ok((window, saved, unclean)); }
    for (_, _, source) in &others {
        saved = merge_window(&saved, source, &source.drawings.iter().map(|drawing| (drawing.id, drawing.key.clone())).collect())?;
    }
    saved.publish_index(&window.store).await?;
    for (key, origin, source) in others {
        let emptied = source.drawings.iter().try_fold(source.clone(), |manifest, drawing| manifest.remove(drawing.id));
        if let Err(error) = async { emptied?.publish_index(&origin.store).await }.await {
            opening.unreadable.push(Notice { path: Window::location(&key), error });
        }
    }
    Ok((window, saved, unclean))
}

impl BrowserRecovery {
    fn binding(ticket: &RestoreTicket) -> u64 { MAX_SESSION_DRAWING_ID + ticket.generation() }

    fn member(&self, key: &str) -> bool { self.recovery.manifest().drawings.iter().any(|drawing| drawing.key == key) }

    async fn commit(&mut self, candidate: SessionRecovery) -> Result<(), String> {
        candidate.manifest().publish_index(&self.window.store).await?;
        self.recovery = candidate;
        for key in std::mem::take(&mut self.held) { self.retire(&key).await; }
        Ok(())
    }

    async fn retire(&mut self, key: &str) {
        let retired = match self.stores.retire_copy(key) { Ok(reply) => reply.await.map(drop), Err(error) => Err(error) };
        if let Err(error) = retired { self.warnings.push(error); }
    }

    async fn collect(&self) { collect_unreferenced(&self.stores).await; }

    async fn begin_drawing(&mut self, key: &str) -> Result<RestoreTicket, String> {
        let mut candidate = self.recovery.clone();
        let (ticket, _) = candidate.begin(key)?;
        if let Err(error) = self.commit(candidate).await {
            self.recovery.fail(key, error.clone())?;
            return Err(error);
        }
        Ok(ticket)
    }

    async fn restore_drawing(&mut self, ticket: &RestoreTicket) -> Result<Option<Restored>, String> {
        let drawing = self.recovery.arm(ticket)?;
        legacy_import::ensure_copy(&self.stores, &drawing.key).await?.ok_or(transport::DRAWING_IN_USE)?;
        let binding = Self::binding(ticket);
        self.stores.adopt_listed(binding, &drawing.key)?;
        match self.stores.restore(binding, ProjectLimits::for_import())?.await? {
            StoreResult::Restored { session: Some(restore), recovered_previous } => Ok(Some(Restored { recovered: self.unclean.contains(&drawing.key) || recovered_previous, drawing, restore })),
            StoreResult::Restored { session: None, .. } => Ok(None),
            _ => Err("Unexpected drawing storage reply".into()),
        }
    }

    async fn end_drawing(&mut self, ticket: &RestoreTicket, result: Result<u64, String>) -> Result<(), String> {
        let mut candidate = self.recovery.clone();
        candidate.end(ticket, result.clone())?;
        self.commit(candidate).await?;
        let binding = Self::binding(ticket);
        match result {
            Ok(live) => self.stores.transfer_binding(binding, live),
            Err(_) => self.stores.release_binding(binding),
        }
        Ok(())
    }

    async fn end_unsaved_drawing(&mut self, ticket: &RestoreTicket) -> Result<(), String> {
        let mut candidate = self.recovery.clone();
        candidate.end_unsaved(ticket)?;
        self.commit(candidate).await?;
        self.stores.release_binding(Self::binding(ticket));
        Ok(())
    }

    async fn choose_drawing(&mut self, key: &str, choice: RestoreChoice) -> Result<(), String> {
        let mut candidate = self.recovery.clone();
        if candidate.choose(key, choice)?.is_none() {
            self.recovery = candidate;
            return Ok(());
        }
        self.remove(candidate, key).await
    }

    async fn checkpoint_drawings(&mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<Capture>) -> Result<(), String> {
        let mut captured = BTreeSet::new();
        if captures.iter().any(|capture| !live.contains(&capture.drawing) || !captured.insert(capture.drawing.key.as_str())) {
            return Err("Each capture must be of a different live drawing".into());
        }
        let bound = self.stores.bindings();
        let store_of = |drawing: &SessionDrawing| bound.iter().find(|(id, store)| *id == drawing.id && store.key() == drawing.key).map(|(_, store)| store);
        if live.iter().any(|drawing| store_of(drawing).is_none()) {
            return Err("A drawing is saved only into the store this window gave it".into());
        }
        if live.iter().any(|drawing| !self.member(&drawing.key)) {
            let mut staged = self.recovery.clone();
            staged.stage(live.clone(), active)?;
            self.commit(staged).await?;
        }
        let mut saved = BTreeSet::new();
        for Capture { drawing, capture, stamp, prepare } in captures {
            if !self.member(&drawing.key) { return Err("A drawing is captured only after its window lists it".into()); }
            let binding = store_of(&drawing).ok_or("A drawing is saved only into the store this window gave it")?;
            let current = self.stores.is_current(drawing.id, &stamp)
                || matches!(self.stores.checkpoint_bound(binding, capture, stamp, true, prepare)?.await?, StoreResult::Checkpoint(_));
            if current { saved.insert(drawing.key); }
        }
        if clean_exit && live.iter().any(|drawing| !saved.contains(&drawing.key)) {
            return Err("The latest drawing changes were not saved before closing".into());
        }
        let mut checkpoint = self.recovery.clone();
        checkpoint.checkpoint(live, active, clean_exit)?;
        self.commit(checkpoint).await?;
        self.collect().await;
        Ok(())
    }

    async fn close_drawing(&mut self, key: &str) -> Result<(), String> {
        if !self.member(key) { return Ok(()); }
        let mut candidate = self.recovery.clone();
        candidate.close(key)?;
        self.remove(candidate, key).await
    }

    async fn remove(&mut self, candidate: SessionRecovery, key: &str) -> Result<(), String> {
        if !matches!(self.stores.withdraw_retirement(key)?.await?, StoreResult::RetirementWithdrawn) {
            return Err("The drawing's copy is still being written; close it again".into());
        }
        self.held.push(key.to_owned());
        self.commit(candidate).await?;
        self.collect().await;
        Ok(())
    }
}

impl RecoverySession for BrowserRecovery {
    fn stores(&self) -> &SessionStores { &self.stores }
    fn active_key(&self) -> Option<String> { self.recovery.active_key().map(str::to_owned) }
    fn saved_keys(&self) -> Vec<String> { self.recovery.manifest().drawings.iter().map(|drawing| drawing.key.clone()).collect() }
    fn next(&self, live: &[&str]) -> RecoveryStep { self.recovery.next(live) }
    fn begin<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<RestoreTicket, String>> { Box::pin(self.begin_drawing(key)) }
    fn restore<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<Option<Restored>, String>> { Box::pin(self.restore_drawing(ticket)) }
    fn end<'a>(&'a mut self, ticket: &'a RestoreTicket, result: Result<u64, String>) -> Pending<'a, Result<(), String>> { Box::pin(self.end_drawing(ticket, result)) }
    fn end_unsaved<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<(), String>> { Box::pin(self.end_unsaved_drawing(ticket)) }
    fn choose<'a>(&'a mut self, key: &'a str, choice: RestoreChoice) -> Pending<'a, Result<(), String>> { Box::pin(self.choose_drawing(key, choice)) }
    fn checkpoint<'a>(&'a mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<Capture>) -> Pending<'a, Result<(), String>> {
        Box::pin(self.checkpoint_drawings(live, active, clean_exit, captures))
    }
    fn close<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<(), String>> { Box::pin(self.close_drawing(key)) }
    fn discard_set_aside<'a>(&'a self, _list: &'a Path) -> Pending<'a, Result<(), String>> { Box::pin(std::future::ready(Ok(()))) }
    fn take_warnings(&mut self) -> Vec<String> { std::mem::take(&mut self.warnings) }
}
