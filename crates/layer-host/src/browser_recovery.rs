pub mod legacy_import;

use crate::recovery::{Capture, Notice, OpenFailure, Opened, Opening, Pending, RecoverySession, Restored};
use crate::session_stores::{SessionStores, StoreResult};
use layer_core::{PortableId, ProjectLimits, package::{session_store::{CompactionActivity, MetadataStore, check_store_key}, store_io::FileTransport}};
use layer_ui::session_recovery::{MAX_SESSION_DRAWING_ID, RecoveryStep, RestoreChoice, RestoreTicket, SessionDrawing, SessionManifest, SessionRecovery, away::{AWAY_FOLDER, saved_names}, import::merge_window};
use layer_web_store as transport;
use std::{cell::Cell, collections::{BTreeMap, BTreeSet}, path::Path, sync::{Arc, atomic::{AtomicBool, Ordering}}};
use wasm_bindgen_futures::{JsFuture, spawn_local};

const WINDOW_BYTES: u64 = 1024 * 1024;
const LISTS_WAIT_MS: u32 = 5000;

thread_local! { static STORAGE_KEPT: Cell<Option<bool>> = const { Cell::new(None) } }

pub(crate) fn storage_kept() -> Option<bool> { STORAGE_KEPT.get() }

pub fn coordinator() -> SessionStores {
    SessionStores::with_opener("drawings".into(), Arc::new(transport::BrowserStoreOpener),
        Arc::new(|work| spawn_local(work.run_async())), Arc::new(transport::wake), || js_sys::Date::now() as u64, CompactionActivity::default())
}

pub async fn collect_unreferenced(stores: &SessionStores) {
    let Ok(drawings) = transport::directories("drawings").await else { return };
    let Ok((_away, mut roots)) = saved_names(|| transport::directories("windows"), transport::transport).await else { return };
    roots.extend(stores.bindings().into_iter().map(|(_, binding)| binding.key().to_owned()));
    for key in drawings.into_iter().filter(|key| !roots.contains(key)) { transport::collect_unreferenced(&format!("drawings/{key}")).await; }
}

struct Window { key: String, store: MetadataStore }

struct Claimed { window: Window, list: SessionManifest, unclean: BTreeSet<String> }

impl Window {
    async fn open(key: &str, transient: Option<Arc<AtomicBool>>) -> Result<Option<Self>, String> {
        let Some(io) = transport::observed_transport(&format!("windows/{key}"), transient).await? else { return Ok(None) };
        Ok(Some(Self { key: key.into(), store: MetadataStore::new(io, WINDOW_BYTES) }))
    }
}

impl Claimed {
    async fn fresh() -> Result<Self, String> {
        let window = Window::open(&PortableId::random().to_string(), None).await?.ok_or("Session storage is already open")?;
        Ok(Self { window, list: SessionManifest::default(), unclean: BTreeSet::new() })
    }
    async fn rescue(&mut self, drawings: Vec<String>, damaged: &[(Window, String)]) -> Result<(), String> {
        let (_away, mut named) = saved_names(async || Ok(Vec::new()), transport::transport).await?;
        named.extend(keys_of(&self.list).into_values());
        let mut lost = SessionManifest::default();
        for key in drawings.into_iter().filter(|key| check_store_key(key).is_ok() && !named.contains(key)) {
            let entries = transport::transport(&format!("drawings/{key}")).await?.ok_or(transport::DRAWING_IN_USE)?.list("").await?;
            let holds = |name: &str| entries.iter().any(|entry| entry.name == name);
            if holds(".retired") || !["head.0", "head.1", "head.json"].into_iter().any(holds) { continue; }
            let id = lost.drawings.len() as u64 + 1;
            lost.active = id;
            lost.blocked.push(id);
            lost.drawings.push(SessionDrawing { id, key });
        }
        if !lost.drawings.is_empty() {
            let mut list = merge_window(&self.list, &lost, &keys_of(&lost))?;
            if self.list.active != 0 { list.active = self.list.active; }
            self.list.replace_index(list, &self.window.store).await?;
            self.unclean.extend(keys_of(&lost).into_values());
        }
        for (window, _) in damaged { window.store.discard_set_aside().await?; }
        Ok(())
    }
}

pub struct BrowserRecovery {
    window: Window,
    stores: SessionStores,
    recovery: SessionRecovery,
    unclean: BTreeSet<String>,
    adopted: bool,
    imported: Result<BTreeMap<String, bool>, String>,
    warnings: Vec<String>,
}

pub async fn open() -> Opened {
    if !transport::configured() { return Err(OpenFailure { error: "Drawing storage unavailable".into(), opening: Opening::default() }) }
    spawn_local(keep_storage());
    let mut opening = Opening::default();
    match start(coordinator(), &mut opening).await {
        Ok(session) => Ok((Box::new(session) as Box<dyn RecoverySession>, opening)),
        Err(error) => Err(OpenFailure { error, opening }),
    }
}

async fn claim_lists() -> Result<Option<Arc<dyn FileTransport>>, String> { transport::awaited_transport(AWAY_FOLDER, LISTS_WAIT_MS).await }

async fn start(stores: SessionStores, opening: &mut Opening) -> Result<BrowserRecovery, String> {
    let lists = claim_lists().await?;
    let mut own = None;
    if lists.is_some() {
        match claim(opening).await { Ok(claimed) => own = Some(claimed), Err(Notice { path, error }) => opening.refused = Some(format!("{}: {error}", path.display())) }
    }
    let (adopted, mut imported, mut warnings) = (own.is_some(), Ok(BTreeMap::new()), Vec::new());
    if let Some(own) = &mut own {
        imported = legacy_import::import_all(&stores, own, &mut warnings).await;
        warnings.extend(imported.as_ref().err().cloned());
    }
    let Claimed { window, list, unclean } = match own { Some(own) => own, None => Claimed::fresh().await? };
    let recovery = SessionRecovery::claim(list, BTreeMap::new(), None)?;
    let session = BrowserRecovery { window, stores, recovery, unclean, adopted, imported, warnings };
    session.collect().await;
    Ok(session)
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

async fn claim(opening: &mut Opening) -> Result<Claimed, Notice> {
    let at = |key: &str| { let path = Path::new("windows").join(key); move |error| Notice { path, error } };
    let drawings = transport::directories("drawings").await.map_err(at(""))?;
    let (mut batch, mut damaged, mut busy) = (Vec::new(), Vec::new(), false);
    for key in transport::directories("windows").await.map_err(at(""))? {
        let transient = Arc::new(AtomicBool::new(false));
        let Some(window) = Window::open(&key, Some(transient.clone())).await.map_err(at(&key))? else { busy = true; continue };
        match SessionManifest::read_index(&window.store).await {
            Ok(saved) => batch.push((window, saved.unwrap_or_default())),
            Err(error) if window.store.is_set_aside().await.map_err(at(&key))? => damaged.push((window, error)),
            Err(error) if transient.load(Ordering::Relaxed) => return Err(at(&key)(error)),
            Err(error) => {
                window.store.set_aside().await.map_err(at(&key))?;
                damaged.push((window, error));
            }
        }
    }
    batch.sort_by_key(|(_, saved)| saved.drawings.is_empty());
    let unclean = batch.iter().filter(|(_, saved)| !saved.clean_exit).flat_map(|(_, saved)| saved.drawings.iter().map(|drawing| drawing.key.clone())).collect();
    let mut batch = batch.into_iter();
    let mut own = match batch.next() { Some((window, list)) => Claimed { window, list, unclean }, None => Claimed::fresh().await.map_err(at(""))? };
    let others = batch.collect::<Vec<_>>();
    for (_, source) in others.iter().filter(|(_, source)| !source.drawings.is_empty()) {
        own.list = merge_window(&own.list, source, &keys_of(source)).map_err(at(&own.window.key))?;
    }
    own.list.publish_index(&own.window.store).await.map_err(at(&own.window.key))?;
    for (origin, source) in others {
        let emptied = source.drawings.iter().try_fold(source.clone(), |rest, drawing| rest.remove(drawing.id)).map_err(at(&origin.key))?;
        emptied.publish_index(&origin.store).await.map_err(at(&origin.key))?;
    }
    if !damaged.is_empty() {
        let rescued = if busy { Err("Another tab is open".into()) } else { own.rescue(drawings, &damaged).await };
        let notices = damaged.into_iter().map(|(window, error)| at(&window.key)(error));
        match rescued { Ok(()) => opening.set_aside.extend(notices), Err(error) => opening.unreadable.extend(notices.chain([at("")(error)])) }
    }
    Ok(own)
}

fn keys_of(list: &SessionManifest) -> BTreeMap<u64, String> { list.drawings.iter().map(|drawing| (drawing.id, drawing.key.clone())).collect() }

impl BrowserRecovery {
    fn binding(ticket: &RestoreTicket) -> u64 { MAX_SESSION_DRAWING_ID + ticket.generation() }

    fn member(&self, key: &str) -> bool { self.recovery.manifest().drawings.iter().any(|drawing| drawing.key == key) }

    async fn commit(&mut self, candidate: SessionRecovery) -> Result<(), String> {
        self.recovery.commit_index(candidate, &self.window.store).await
    }

    async fn collect(&self) { if self.adopted { collect_unreferenced(&self.stores).await; } }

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
        let imported = self.imported.as_ref().map(|imported| imported.get(&drawing.key).copied());
        if imported == Ok(Some(true)) { legacy_import::ensure_copy(&self.stores, &drawing.key).await?; }
        let binding = Self::binding(ticket);
        self.stores.adopt_listed(binding, &drawing.key)?;
        match self.stores.restore(binding, ProjectLimits::for_import())?.await? {
            StoreResult::Restored { session: Some(restore), recovered_previous } => {
                self.stores.withdraw_retirement(&drawing.key)?.await?;
                Ok(Some(Restored { recovered: self.unclean.contains(&drawing.key) || recovered_previous, drawing, restore }))
            }
            StoreResult::Restored { session: None, .. } => match imported.map_err(Clone::clone)? {
                Some(_) => Err("The imported copy of this drawing is missing".into()),
                None => Ok(None),
            },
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
        if !matches!(self.stores.prepare_retirement(key)?.await?, StoreResult::RetirementPrepared) {
            return Err("The drawing's copy is still being written; close it again".into());
        }
        self.commit(candidate).await?;
        for (id, store) in self.stores.bindings() { if store.key() == key { self.stores.release_binding(id); } }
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
