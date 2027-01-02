#[cfg(target_arch = "wasm32")]
pub mod legacy_import;

use crate::recovery::{ClaimedWindow, ListCheck, Notice, Opening, Pending, PublishKind, RecoveryWindow, SessionThread, SweepHost, WindowHost};
use crate::session_stores::SessionStores;
use layer_core::{PortableId, package::{session_store::{MetadataSnapshot, MetadataStore, SessionStore, StoreHint, SweepClaim, check_store_key, holds_checkpoint_io}, store_io::FileTransport}};
use layer_ui::session_recovery::{MAX_MANIFEST_BYTES, SessionDrawing, SessionManifest, away::AwayList, import::merge_window};
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

#[cfg(target_arch = "wasm32")]
use {crate::recovery::{OpenFailure, Opened, RecoverySession}, layer_core::package::session_store::CompactionActivity, layer_ui::session_recovery::away::AWAY_FOLDER, layer_web_store as transport, std::cell::Cell, wasm_bindgen_futures::{JsFuture, spawn_local}};

const WINDOW_BYTES: u64 = MAX_MANIFEST_BYTES as u64;
#[cfg(target_arch = "wasm32")]
const LISTS_WAIT_MS: u32 = 5000;

#[cfg(target_arch = "wasm32")]
thread_local! { static STORAGE_KEPT: Cell<Option<bool>> = const { Cell::new(None) } }
#[cfg(target_arch = "wasm32")]
pub(crate) fn storage_kept() -> Option<bool> { STORAGE_KEPT.get() }
#[cfg(target_arch = "wasm32")]
pub fn coordinator() -> SessionStores {
    SessionStores::with_opener("drawings".into(), Arc::new(transport::BrowserStoreOpener),
        Arc::new(|work| spawn_local(work.run_async())), Arc::new(transport::wake), || js_sys::Date::now() as u64, CompactionActivity::default())
}

pub struct DrawingGuard { pub io: Arc<dyn FileTransport>, pub lease: Arc<dyn Send + Sync> }

pub trait WebStoreHost: SessionThread + Clone + 'static {
    fn list_directories<'a>(&'a self, name: &'a str) -> Pending<'a, Result<Vec<String>, String>>;
    fn read_heads<'a>(&'a self, skip: &'a BTreeSet<String>) -> Pending<'a, Result<Vec<(String, StoreHint)>, String>>;
    fn claim_window<'a>(&'a self, key: &'a str, transient: Option<Arc<AtomicBool>>) -> Pending<'a, Result<Option<Arc<dyn FileTransport>>, String>>;
    fn read_window<'a>(&'a self, key: &'a str) -> Pending<'a, Result<MetadataSnapshot, String>>;
    fn claim_drawing<'a>(&'a self, key: &'a str) -> Pending<'a, Result<Option<DrawingGuard>, String>>;
    fn claim_lists_gate<'a>(&'a self) -> Pending<'a, Result<Option<Arc<dyn FileTransport>>, String>>;
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone)]
struct BrowserWebStore;
#[cfg(target_arch = "wasm32")]
impl WebStoreHost for BrowserWebStore {
    fn list_directories<'a>(&'a self, name: &'a str) -> Pending<'a, Result<Vec<String>, String>> { Box::pin(transport::directories(name)) }
    fn read_heads<'a>(&'a self, skip: &'a BTreeSet<String>) -> Pending<'a, Result<Vec<(String, StoreHint)>, String>> { Box::pin(transport::read_heads(skip)) }
    fn claim_window<'a>(&'a self, key: &'a str, transient: Option<Arc<AtomicBool>>) -> Pending<'a, Result<Option<Arc<dyn FileTransport>>, String>> {
        Box::pin(async move { transport::observed_transport(&format!("windows/{key}"), transient).await })
    }
    fn read_window<'a>(&'a self, key: &'a str) -> Pending<'a, Result<MetadataSnapshot, String>> {
        Box::pin(async move { transport::read_metadata(&format!("windows/{key}"), WINDOW_BYTES).await })
    }
    fn claim_drawing<'a>(&'a self, key: &'a str) -> Pending<'a, Result<Option<DrawingGuard>, String>> {
        Box::pin(async move { Ok(transport::transport_with_lease(&format!("drawings/{key}")).await?.map(|(io, lease)| DrawingGuard { io, lease })) })
    }
    fn claim_lists_gate<'a>(&'a self) -> Pending<'a, Result<Option<Arc<dyn FileTransport>>, String>> { Box::pin(transport::awaited_transport(AWAY_FOLDER, LISTS_WAIT_MS)) }
}

pub(crate) async fn publish_window_list(store: &MetadataStore, manifest: &SessionManifest) -> Result<(), String> { manifest.publish_index(store).await }
fn manifest_fits(manifest: &SessionManifest) -> bool { manifest.validate().is_ok() && serde_json::to_vec(manifest).is_ok_and(|b| b.len() <= MAX_MANIFEST_BYTES) }
fn keys_of(list: &SessionManifest) -> BTreeMap<u64, String> { list.drawings.iter().map(|d| (d.id, d.key.clone())).collect() }

pub(crate) struct Window { pub(crate) key: String, pub(crate) store: MetadataStore }
pub(crate) struct Claimed { pub(crate) window: Window, pub(crate) list: SessionManifest, pub(crate) confirmed: bool, pub(crate) guards: BTreeMap<String, DrawingGuard>, pub(crate) unclean: BTreeSet<String> }

impl Window {
    async fn open<W: WebStoreHost>(web: &W, key: &str, transient: Option<Arc<AtomicBool>>) -> Result<Option<Self>, String> {
        Ok(web.claim_window(key, transient).await?.map(|io| Self { key: key.into(), store: MetadataStore::new(io, WINDOW_BYTES) }))
    }
}

impl Claimed {
    async fn fresh<W: WebStoreHost>(web: &W) -> Result<Self, String> {
        let window = Window::open(web, &PortableId::random().to_string(), None).await?.ok_or("Session storage is already open")?;
        Ok(Self { window, list: SessionManifest::default(), confirmed: true, guards: BTreeMap::new(), unclean: BTreeSet::new() })
    }

    pub(crate) async fn publish(&mut self, list: SessionManifest, kind: PublishKind) -> Result<(), String> {
        let written = publish_window_list(&self.window.store, &list).await;
        self.confirmed = written.is_ok();
        match (&written, kind) {
            (Ok(()), _) | (Err(_), PublishKind::Keep) => self.list = list,
            (Err(_), PublishKind::Attempt) => self.list.generation = list.generation.max(self.list.generation),
        }
        written
    }

    async fn rescue<W: WebStoreHost>(&mut self, web: &W, away: &MetadataStore, drawings: Vec<String>, damaged: &[(Window, String)], untouched: &BTreeSet<String>) -> Result<(), String> {
        away.confirm().await?;
        let mut named = AwayList::read(away).await?.names(None)?;
        named.extend(keys_of(&self.list).into_values().chain(untouched.iter().cloned()));
        let (mut candidate, mut rescued, mut all_fit, mut first_error) = (self.list.clone(), BTreeMap::new(), true, None);
        for key in drawings.into_iter().filter(|key| check_store_key(key).is_ok() && !named.contains(key)) {
            let guard = match web.claim_drawing(&key).await {
                Ok(Some(guard)) => guard,
                Ok(None) => { first_error.get_or_insert_with(|| "Recovery drawing is already open".into()); continue; }
                Err(error) => { first_error.get_or_insert(error); continue; }
            };
            let holds = match holds_checkpoint_io(&*guard.io).await {
                Ok(holds) => holds,
                Err(error) => { first_error.get_or_insert(error); continue; }
            };
            if !holds { continue; }
            let single = SessionManifest { active: 1, blocked: vec![1], drawings: vec![SessionDrawing { id: 1, key: key.clone() }], ..SessionManifest::default() };
            match merge_window(&candidate, &single, &BTreeMap::from([(1, key.clone())])).ok().filter(manifest_fits) {
                Some(mut next) => {
                    if self.list.active != 0 { next.active = self.list.active; }
                    candidate = next;
                    rescued.insert(key, guard);
                }
                None => all_fit = false,
            }
        }
        if !rescued.is_empty() {
            self.unclean.extend(rescued.keys().cloned());
            self.guards.extend(rescued);
            self.publish(candidate, PublishKind::Keep).await?;
        }
        if let Some(error) = first_error { return Err(error); }
        if all_fit { for (window, _) in damaged { window.store.discard_set_aside().await?; } }
        Ok(())
    }
}

async fn claim_guards_for<W: WebStoreHost>(web: &W, existing: &BTreeMap<String, DrawingGuard>, list: &SessionManifest) -> Result<Option<BTreeMap<String, DrawingGuard>>, String> {
    let mut acquired = BTreeMap::new();
    for drawing in &list.drawings {
        if existing.contains_key(&drawing.key) || acquired.contains_key(&drawing.key) { continue; }
        let Some(guard) = web.claim_drawing(&drawing.key).await? else { return Ok(None) };
        acquired.insert(drawing.key.clone(), guard);
    }
    Ok(Some(acquired))
}

pub(crate) async fn claim<W: WebStoreHost>(web: &W, away: &MetadataStore, opening: &mut Opening) -> Result<Claimed, Notice> {
    let at = |key: &str| { let path = Path::new("windows").join(key); move |error| Notice { path, error } };
    let drawings = web.list_directories("drawings").await.map_err(at(""))?;
    let (mut batch, mut damaged, mut busy) = (Vec::new(), Vec::new(), false);
    for key in web.list_directories("windows").await.map_err(at(""))? {
        let transient = Arc::new(AtomicBool::new(false));
        let Some(window) = Window::open(web, &key, Some(transient.clone())).await.map_err(at(&key))? else { busy = true; continue };
        match SessionManifest::read_index(&window.store).await {
            Ok(saved) => batch.push((window, saved.unwrap_or_default())),
            Err(error) if window.store.is_set_aside().await.map_err(at(&key))? => damaged.push((window, error)),
            Err(error) if transient.load(Ordering::Relaxed) => return Err(at(&key)(error)),
            Err(error) => { window.store.set_aside().await.map_err(at(&key))?; damaged.push((window, error)); }
        }
    }
    batch.sort_by_key(|(_, saved)| saved.drawings.is_empty());
    let (mut own, mut merged_donors, mut untouched) = (None::<Claimed>, Vec::new(), BTreeSet::new());
    for (window, source) in batch {
        let source_keys = || source.drawings.iter().map(|d| d.key.clone());
        let added = match &mut own {
            Some(target) if source.drawings.is_empty() => continue,
            Some(target) => match merge_window(&target.list, &source, &keys_of(&source)).ok().filter(manifest_fits) {
                Some(candidate) => claim_guards_for(web, &target.guards, &source).await.map_err(at(&window.key))?.map(|guards| {
                    target.guards.extend(guards);
                    target.list = candidate;
                    if !source.clean_exit { target.unclean.extend(source_keys()); }
                    merged_donors.push((window, source.clone()));
                }),
                None => None,
            },
            None => claim_guards_for(web, &BTreeMap::new(), &source).await.map_err(at(&window.key))?.map(|guards| {
                let unclean = if source.clean_exit { BTreeSet::new() } else { source_keys().collect() };
                own = Some(Claimed { window, list: source.clone(), confirmed: true, guards, unclean });
            }),
        };
        if added.is_none() {
            untouched.extend(source_keys());
            opening.others += usize::from(!source.drawings.is_empty());
        }
    }
    let mut own = match own { Some(own) => own, None => Claimed::fresh(web).await.map_err(at(""))? };
    if !merged_donors.is_empty() {
        let list = own.list.clone();
        own.publish(list, PublishKind::Keep).await.map_err(at(&own.window.key))?;
    } else {
        own.window.store.confirm().await.map_err(at(&own.window.key))?;
    }
    for (origin, source) in merged_donors {
        let emptied = source.drawings.iter().try_fold(source.clone(), |rest, d| rest.remove(d.id)).map_err(at(&origin.key))?;
        publish_window_list(&origin.store, &emptied).await.map_err(at(&origin.key))?;
    }
    if !damaged.is_empty() {
        let rescued = if busy { Err("Another tab is open".into()) } else { own.rescue(web, away, drawings, &damaged, &untouched).await };
        let notices = damaged.into_iter().map(|(window, error)| at(&window.key)(error));
        match rescued { Ok(()) => opening.set_aside.extend(notices), Err(error) => opening.unreadable.extend(notices.chain([at("")(error)])) }
    }
    Ok(own)
}

async fn confirmed_lists<W: WebStoreHost>(web: &W, away_io: &Arc<dyn FileTransport>, own_window: &str, strict: bool) -> Result<ListCheck, String> {
    let away = AwayList::storage(away_io.clone());
    away.confirm().await?;
    let mut names = AwayList::read(&away).await?.names(None)?;
    for other in web.list_directories("windows").await? {
        if other == own_window { continue; }
        let Some(win_io) = web.claim_window(&other, None).await? else {
            if strict {
                let window = web.read_window(&other).await?;
                let lists = window.contents().and_then(|lists| lists.into_iter().map(|list| SessionManifest::parse(list).ok()).collect::<Option<Vec<_>>>());
                let Some(lists) = lists else { return Ok(ListCheck::Busy) };
                names.extend(lists.into_iter().flat_map(|list| list.drawings).map(|drawing| drawing.key));
            }
            continue;
        };
        let store = MetadataStore::new(win_io, WINDOW_BYTES);
        if store.is_set_aside().await? { if strict { return Ok(ListCheck::Blocked); } else { continue; } }
        store.confirm().await?;
        if let Some(m) = SessionManifest::read_index(&store).await? { names.extend(m.drawings.into_iter().map(|d| d.key)); }
    }
    Ok(ListCheck::Names(names))
}

pub struct BrowserHost<W: WebStoreHost> {
    web: W,
    window: Window,
    stores: SessionStores,
    adopted: bool,
    imported: Result<BTreeMap<String, bool>, String>,
}

impl<W: WebStoreHost> WindowHost for BrowserHost<W> {
    type Guard = DrawingGuard;
    type Copies = SessionStores;
    fn copies(&self) -> &SessionStores { &self.stores }
    fn acquire_guard<'a>(&'a self, key: &'a str) -> Pending<'a, Result<Option<DrawingGuard>, String>> { self.web.claim_drawing(key) }
    fn write_list<'a>(&'a self, manifest: &'a SessionManifest) -> Pending<'a, Result<(), String>> { Box::pin(publish_window_list(&self.window.store, manifest)) }
    #[cfg(target_arch = "wasm32")]
    fn before_restore<'a>(&'a self, key: &'a str) -> Pending<'a, Result<(), String>> {
        Box::pin(async move {
            if self.imported.as_ref().is_ok_and(|imported| imported.get(key) == Some(&true)) { legacy_import::ensure_copy(&self.stores, key).await?; }
            Ok(())
        })
    }
    fn missing_restore(&self, key: &str) -> Result<(), String> {
        if self.imported.as_ref().map_err(Clone::clone)?.contains_key(key) { Err("The imported copy of this drawing is missing".into()) } else { Ok(()) }
    }
    fn unlisted_heads<'a>(&'a self, skip: &'a BTreeSet<String>) -> Pending<'a, Result<Vec<(String, StoreHint)>, String>> {
        self.web.read_heads(skip)
    }
}

impl<W: WebStoreHost> SweepHost for BrowserHost<W> {
    type SweepClaim = SessionStore;
    type ListGate = Arc<dyn FileTransport>;
    fn claim_for_sweep<'a>(&'a self, key: &'a str) -> Pending<'a, Result<SweepClaim, String>> {
        Box::pin(async move {
            if !self.adopted { return Ok(SweepClaim::Missing); }
            let Some(DrawingGuard { io, lease }) = self.web.claim_drawing(key).await? else { return Ok(SweepClaim::Busy) };
            SessionStore::claim_sweep_transport(PathBuf::from(format!("drawings/{key}")), io, lease).await
        })
    }
    fn acquire_list_gate<'a>(&'a self) -> Pending<'a, Result<Option<Arc<dyn FileTransport>>, String>> { self.web.claim_lists_gate() }
    fn confirmed_list_names<'a>(&'a self, gate: &'a Arc<dyn FileTransport>, strict: bool) -> Pending<'a, Result<ListCheck, String>> {
        Box::pin(confirmed_lists(&self.web, gate, &self.window.key, strict))
    }
}

pub(crate) async fn start_with<W: WebStoreHost>(web: W, stores: SessionStores, opening: &mut Opening) -> Result<RecoveryWindow<BrowserHost<W>>, String> {
    let mut own = None;
    if let Some(away_io) = web.claim_lists_gate().await? {
        match claim(&web, &AwayList::storage(away_io), opening).await {
            Ok(claimed) => own = Some(claimed),
            Err(Notice { path, error }) => opening.refused = Some(format!("{}: {error}", path.display())),
        }
    }
    let adopted = own.is_some();
    #[cfg_attr(not(target_arch = "wasm32"), allow(unused_mut))]
    let (mut warnings, mut imported) = (Vec::new(), Ok(BTreeMap::new()));
    #[cfg(target_arch = "wasm32")]
    if let Some(own) = &mut own {
        imported = legacy_import::import_all(&web, &stores, own, &mut warnings).await;
        warnings.extend(imported.as_ref().err().cloned());
    }
    let Claimed { window, list, confirmed, guards, unclean } = match own { Some(own) => own, None => Claimed::fresh(&web).await? };
    let key = window.key.clone();
    RecoveryWindow::start(ClaimedWindow { host: BrowserHost { web, window, stores, adopted, imported }, key, manifest: list, confirmed, guards, unclean, causes: BTreeMap::new(), warnings }, None).await
}

#[cfg(target_arch = "wasm32")]
pub async fn open() -> Opened {
    if !transport::configured() { return Err(OpenFailure { error: "Drawing storage unavailable".into(), opening: Opening::default() }) }
    spawn_local(keep_storage());
    let mut opening = Opening::default();
    match start_with(BrowserWebStore, coordinator(), &mut opening).await {
        Ok(session) => Ok((Box::new(session) as Box<dyn RecoverySession>, opening)),
        Err(error) => Err(OpenFailure { error, opening }),
    }
}

#[cfg(target_arch = "wasm32")]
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

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "browser_recovery_tests.rs"]
mod tests;
