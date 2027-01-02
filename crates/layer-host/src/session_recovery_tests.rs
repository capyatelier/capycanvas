use super::*;
use crate::recovery::{Capture, ReopenQuery, Restored, SweepOutcome};
use crate::session_stores::{CloseEnd, KeepCapture, StoreResult, StoreWork};
use layer_core::{MemoryBudget, MemoryClass, MemoryFacts, MemoryOwnerKind, MemoryReport, ProjectLimits, tile_io::ReadCache};
use layer_core::package::{session_store::{CompactionActivity, CopyOffer, MetadataStore, NativeStoreOpener, Refusal, SessionImportError, SessionStore, Steps, StoreHint, SweepClaim, claim_sweep_path, import_session_directories}, storage_budget::StorageFacts,
    store_io::{DirectoryEntry, FileAccess, FileFuture, FileTransport, NativeTransport, Removal, StoreFile}};
use layer_ui::{DestinationFingerprint, DocumentLocation, DocumentOrigin, Platform, UiSession, gallery::GalleryRef, session_recovery::{MAX_SESSION_DRAWINGS, MAX_SESSION_DRAWING_ID, RecoveryStep, RestoreCause, RestoreChoice, RestoreTicket, SessionCapture, SessionRestore, SessionStamp, away::{AWAY_FOLDER, saved_names}}};
use std::{cell::RefCell, collections::VecDeque, sync::{Mutex, atomic::{AtomicBool, Ordering}, mpsc}, time::Duration};

struct RecoveryWindow<S: SessionStorage + Send>(crate::recovery::RecoveryWindow<NativeHost<S>>) where S::Lease: Send, S::ListGate: Send;

impl<S: SessionStorage + Send> RecoveryWindow<S> where S::Lease: Send, S::ListGate: Send {
    fn open(storage: S, placeholder: Option<u64>) -> Result<(Self, Opening), OpenFailure> {
        pollster::block_on(open_with(storage, placeholder)).map(|(window, opening)| (Self(window), opening))
    }
    fn key(&self) -> &str { self.0.key() }
    fn manifest(&self) -> &SessionManifest { self.0.manifest() }
    fn stores(&self) -> &SessionStores { self.0.host().copies() }
    fn next(&self, live: &[&str]) -> RecoveryStep { self.0.next(live) }
    fn begin(&mut self, key: &str) -> Result<RestoreTicket, String> { pollster::block_on(self.0.begin(key)) }
    fn restore(&mut self, ticket: &RestoreTicket) -> Result<Option<Restored>, Refusal> {
        Ok(pollster::block_on(self.0.restore(ticket))?.map(|(drawing, restore, recovered)| Restored { drawing, restore, recovered }))
    }
    fn copy(&mut self, key: &str) -> Result<Box<SessionRestore>, String> { pollster::block_on(self.0.copy(key)) }
    fn end(&mut self, ticket: &RestoreTicket, result: Result<u64, Refusal>) -> Result<(), String> { pollster::block_on(self.0.end(ticket, result)) }
    fn end_unsaved(&mut self, ticket: &RestoreTicket) -> Result<(), String> { pollster::block_on(self.0.end_unsaved(ticket)) }
    fn choose(&mut self, key: &str, choice: RestoreChoice) -> Result<(), String> { pollster::block_on(self.0.choose(key, choice)) }
    fn checkpoint(&mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<Capture>) -> Result<(), String> {
        pollster::block_on(self.0.checkpoint(live, active, clean_exit, captures))
    }
    fn close(&mut self, key: &str) -> Result<(), String> { pollster::block_on(self.0.close(key)) }
    fn close_keep(&mut self, key: &str, id: u64, keep: KeepCapture) -> Result<Option<String>, String> {
        let held_id = MAX_SESSION_DRAWING_ID - id;
        self.stores().put_away(id, held_id, keep)?;
        pollster::block_on(self.0.settle(Some(key)))
    }
    fn reopen(&mut self, query: ReopenQuery) -> Option<(RestoreTicket, Box<SessionRestore>)> { pollster::block_on(self.0.reopen(query)) }
    fn discard_set_aside(&self, list: &Path) -> Result<(), String> { pollster::block_on(self.0.discard_set_aside(list)) }
    fn take_warnings(&mut self) -> Vec<String> { self.0.take_warnings() }
}

trait TestCollect: SessionStorage + Sized where Self::ListGate: Send {
    fn sweep_one(&self, lease: &Self::Lease, key: &str, own_live: &BTreeSet<String>) -> Result<SweepOutcome, String> {
        pollster::block_on(crate::recovery::sweep_copy(&LeasedWindow(self, lease), key, own_live))
    }
    fn collect(&self, lease: &Self::Lease, live: &BTreeSet<String>, cancel: &AtomicBool) -> Result<usize, String> {
        let mut deleted = 0;
        for (key, _) in self.unlisted_heads(lease, live)? {
            if cancel.load(Ordering::Acquire) { break; }
            if self.sweep_one(lease, &key, live)? == SweepOutcome::Deleted { deleted += 1; }
        }
        Ok(deleted)
    }
}
impl<S: SessionStorage> TestCollect for S where S::ListGate: Send {}

fn sweep_dir_for_test(dir: &Path, named: &BTreeSet<String>) -> usize {
    let mut deleted = 0;
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().to_str().is_some_and(|key| !named.contains(key))
            && let Ok(SweepClaim::Claimed(store)) = claim_sweep_path(&entry.path())
            && pollster::block_on(store.is_deletable()).unwrap_or(false)
            && pollster::block_on(store.destroy()).is_ok()
        {
            deleted += 1;
        }
    }
    deleted
}

fn released_collect(dir: &Path, reachable: &BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if !entry.file_name().to_str().is_some_and(|key| !reachable.contains(key)) || !path.is_dir() { continue; }
        if !path.join(".lock").is_file() { continue; }
        let has_head_file = ["head.0", "head.1", "head.json"].iter().any(|name| path.join(name).exists());
        if has_head_file && !path.join(".retired").exists() && !path.join(".retiring").exists() { continue; }
        if let Ok(SweepClaim::Claimed(store)) = claim_sweep_path(&path) && pollster::block_on(store.is_deletable()).unwrap_or(false) {
            let _ = pollster::block_on(store.destroy());
        }
    }
}

const LAYOUTS: [SessionLayout; 4] = [SessionLayout::GTK, SessionLayout::WINDOWS, SessionLayout::APPLE, SessionLayout::ANDROID];

fn compat(path: &str) -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../layer-ui/tests/compat").join(path) }

fn scratch(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("capy-session-recovery-{tag}-{}", PortableId::random()));
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn copy_tree(source: &Path, target: &Path) {
    std::fs::create_dir_all(target).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let destination = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() { copy_tree(&entry.path(), &destination) } else { std::fs::copy(entry.path(), destination).unwrap(); }
    }
}

fn place(sessions: &Path, layout: SessionLayout, key: &str, manifest: &[u8], drawings: &[(&str, &Path)]) {
    let packed = sessions.join("packed");
    std::fs::create_dir_all(layout.stores_path(&packed, key)).unwrap();
    std::fs::write(layout.manifest_path(&packed, key), manifest).unwrap();
    for (drawing, source) in drawings { copy_tree(source, &layout.stores_path(&packed, key).join(drawing)); }
}

fn released() -> Vec<u8> { std::fs::read(compat("1.1.0").join("session.json")).unwrap() }

fn opened(store: &Path) {
    std::fs::write(store.join(".lock"), b"").unwrap();
    std::fs::create_dir_all(store.join("resources")).unwrap();
}

fn has_head(store: &Path) -> bool { ["head.0", "head.1", "head.json"].iter().any(|name| store.join(name).exists()) }

fn saved_list(sessions: &Path, layout: SessionLayout, window: &str) -> SessionManifest {
    SessionManifest::read(&layout.manifest_path(&sessions.join("packed"), window)).unwrap().unwrap()
}

fn listed<S: SessionStorage + Send>(window: &RecoveryWindow<S>) -> Vec<String> where S::Lease: Send, S::ListGate: Send { window.manifest().drawings.iter().map(|drawing| drawing.key.clone()).collect() }

fn attempt<S: SessionStorage + Send>(window: &mut RecoveryWindow<S>, live: &[&str]) -> (RestoreTicket, Result<Restored, Refusal>) where S::Lease: Send, S::ListGate: Send {
    let RecoveryStep::Attempt(drawing) = window.next(live) else { panic!("a saved drawing is attempted") };
    let ticket = window.begin(&drawing.key).unwrap();
    let restored = window.restore(&ticket).map(|restored| restored.expect("a saved drawing has a checkpoint"));
    (ticket, restored)
}

fn blank_capture() -> (SessionCapture, SessionStamp) {
    let document = layer_core::Document::new(PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let session = UiSession::new(crate::Renderer::default(), document, [256; 2], Platform::Gtk).unwrap();
    (session.capture_session().unwrap(), session.session_stamp())
}

fn allocated<S: SessionStorage + Send>(window: &RecoveryWindow<S>, id: u64) -> SessionDrawing where S::Lease: Send, S::ListGate: Send {
    SessionDrawing { id, key: window.stores().bind(id, None).unwrap().key().to_owned() }
}

fn capture(drawing: &SessionDrawing) -> Capture {
    let (capture, stamp) = blank_capture();
    Capture { drawing: drawing.clone(), capture, stamp }
}

#[derive(Clone, Copy)]
enum Fault { Pass, Refused, Unsynced, RenameThenRetire(&'static str) }

struct Scripted { inner: NativeSessionStorage, faults: RefCell<VecDeque<Fault>>, sweep_error: Option<String>, parked: Arc<Mutex<Option<Vec<StoreWork>>>> }

impl Scripted {
    fn open(sessions: &Path, layout: SessionLayout, faults: impl IntoIterator<Item = Fault>) -> Self {
        Self { inner: NativeSessionStorage::open(sessions, layout).unwrap(), faults: RefCell::new(faults.into_iter().collect()), sweep_error: None, parked: Arc::default() }
    }
}

impl SessionStorage for Scripted {
    type Lease = NativeLease<OwnerLock>;
    type Scan = NativeScan;
    type ListGate = Option<OwnerLock>;
    fn scan(&self) -> Result<NativeScan, String> { self.inner.scan() }
    fn windows(&self, scan: &NativeScan) -> Result<Vec<String>, String> { self.inner.windows(scan) }
    fn claim(&self, scan: &NativeScan, key: &str) -> Result<Option<Self::Lease>, String> { self.inner.claim(scan, key) }
    fn create(&self, key: &str) -> Result<Self::Lease, String> { self.inner.create(key) }
    fn key<'a>(&self, lease: &'a Self::Lease) -> &'a str { self.inner.key(lease) }
    fn location(&self, key: &str) -> PathBuf { self.inner.location(key) }
    fn skipped_at_import(&self) -> Vec<Notice> { self.inner.skipped_at_import() }
    fn set_aside_lists(&self) -> Vec<Notice> { self.inner.set_aside_lists() }
    fn discard_set_aside(&self, list: &Path) -> Result<(), String> { self.inner.discard_set_aside(list) }
    fn read_claimed(&self, lease: &Self::Lease) -> Result<ClaimedManifest, String> { self.inner.read_claimed(lease) }
    fn publish(&self, lease: &Self::Lease, manifest: &SessionManifest) -> Result<(), AtomicReplaceError> {
        let unflushed = || AtomicReplaceError { published: true, error: "The saved list was replaced but not flushed".into() };
        match self.faults.borrow_mut().pop_front().unwrap_or(Fault::Pass) {
            Fault::Pass => self.inner.publish(lease, manifest),
            Fault::Refused => self.inner.publish_with(lease, manifest, |_, _| Err(AtomicReplaceError { published: false, error: "The saved list could not be replaced".into() })),
            Fault::Unsynced => self.inner.publish_with(lease, manifest, |manifest, path| { manifest.publish_checked(path)?; Err(unflushed()) }),
            Fault::RenameThenRetire(drawing) => self.inner.publish_with(lease, manifest, |manifest, path| {
                manifest.publish_checked(path)?;
                let _ = self.inner.sweep_one(lease, drawing, &BTreeSet::from([drawing.to_owned()]));
                Err(unflushed())
            }),
        }
    }
    fn stores(&self, lease: &Self::Lease) -> Result<SessionStores, String> {
        let parked = self.parked.clone();
        let execute = Arc::new(move |work: StoreWork| {
            let work = match parked.lock().unwrap().as_mut() { Some(parked) => { parked.push(work); None } None => Some(work) };
            if let Some(work) = work { work.run(); }
        });
        SessionStores::with_opener(lease.0.stores.clone(), Arc::new(NativeStoreOpener), execute, Arc::new(|| {}), || 0, CompactionActivity::default())
            .holding(lease.0.clone())
    }
    fn unlisted_heads(&self, lease: &Self::Lease, skip: &BTreeSet<String>) -> Result<Vec<(String, StoreHint)>, String> { self.inner.unlisted_heads(lease, skip) }
    fn claim_for_sweep(&self, lease: &Self::Lease, key: &str) -> Result<SweepClaim, String> { self.inner.claim_for_sweep(lease, key) }
    fn acquire_list_gate(&self, lease: &Self::Lease) -> Result<Option<Self::ListGate>, String> { self.inner.acquire_list_gate(lease) }
    fn confirmed_list_names(&self, lease: &Self::Lease, gate: &Self::ListGate, strict: bool) -> Result<ListCheck, String> {
        if strict && let Some(error) = &self.sweep_error { return Err(error.clone()); }
        self.inner.confirmed_list_names(lease, gate, strict)
    }
    fn restore_cause(&self, lease: &Self::Lease, drawing: &str) -> Result<Option<String>, String> { self.inner.restore_cause(lease, drawing) }
    fn record_restore_cause(&self, lease: &Self::Lease, drawing: &str, cause: Option<&str>) -> Result<(), String> {
        self.inner.record_restore_cause(lease, drawing, cause)
    }
}

fn released_gtk_restart(sessions: &Path) {
    let dir = import_session_directories(sessions, ".json", ".lock").unwrap();
    let lists = |dir: &Path| {
        let mut paths = std::fs::read_dir(dir).unwrap().flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|e| e == "json")).collect::<Vec<_>>();
        paths.sort();
        paths
    };
    let _gate = OwnerLock::claim(&dir.join(".gc.lock")).unwrap().unwrap();
    for path in lists(&dir) {
        let Ok(Some(_lease)) = OwnerLock::claim(&path.with_extension("lock")) else { continue };
        if let Ok(ClaimedManifest::Ready(manifest)) = SessionManifest::read_claimed(&path) && manifest.drawings.is_empty() { std::fs::remove_file(&path).unwrap(); }
    }
    let mut reachable = BTreeSet::new();
    for path in lists(&dir) {
        let Ok(Some(manifest)) = SessionManifest::read(&path) else { return };
        reachable.extend(manifest.drawings.into_iter().map(|drawing| drawing.key));
    }
    released_collect(&dir, &reachable);
}

fn released_window_restart(sessions: &Path, layout: SessionLayout) {
    let packed = import_session_directories(sessions, layout.manifest, layout.lock).unwrap();
    for entry in std::fs::read_dir(&packed).unwrap().flatten() {
        let window = entry.path();
        if !window.is_dir() { continue; }
        let Ok(Some(_lease)) = OwnerLock::claim(&window.join(layout.lock)) else { continue };
        let reachable = match SessionManifest::read_claimed(&window.join(layout.manifest)) {
            Ok(ClaimedManifest::Ready(manifest)) => manifest.drawings.into_iter().map(|drawing| drawing.key).collect(),
            Ok(ClaimedManifest::Missing) => BTreeSet::new(),
            _ => continue,
        };
        released_collect(&window, &reachable);
    }
}

fn released_restart(sessions: &Path, layout: SessionLayout) {
    if layout.per_window { released_window_restart(sessions, layout) } else { released_gtk_restart(sessions) }
}

fn retiring(store: &Path) {
    opened(store);
    std::fs::write(store.join(".retiring"), b"retiring\n").unwrap();
}

type ReleasedPaths = fn(&Path, &str) -> (PathBuf, PathBuf, PathBuf);

#[test]
fn released_windows_restore_into_a_session_through_every_host_layout() {
    let hosts: [(SessionLayout, ReleasedPaths); 4] = [
        (SessionLayout::GTK, |dir, window| (dir.join(format!("{window}.json")), dir.join(format!("{window}.lock")), dir.to_path_buf())),
        (SessionLayout::WINDOWS, |dir, window| (dir.join(window).join("session.json"), dir.join(window).join("owner.lock"), dir.join(window))),
        (SessionLayout::APPLE, |dir, window| (dir.join(window).join("window.json"), dir.join(window).join(".lock"), dir.join(window))),
        (SessionLayout::ANDROID, |dir, window| (dir.join(window).join("session.json"), dir.join(window).join("owner.lock"), dir.join(window))),
    ];
    for (release, folder) in [("1.0.15", ""), ("1.1.0", "packed")] {
        let expected: serde_json::Value = serde_json::from_slice(&std::fs::read(compat("expected").join(release).join("session.json")).unwrap()).unwrap();
        let mut saved: serde_json::Value = serde_json::from_slice(&std::fs::read(compat(release).join("session.json")).unwrap()).unwrap();
        for (layout, paths) in hosts {
            for clean_exit in [false, true] {
                let case = format!("{release} {layout:?} clean exit {clean_exit}");
                saved["clean_exit"] = clean_exit.into();
                let sessions = scratch("released");
                let (manifest, lock, stores) = paths(&sessions.join(folder), "window");
                std::fs::create_dir_all(&stores).unwrap();
                std::fs::write(manifest, serde_json::to_vec(&saved).unwrap()).unwrap();
                std::fs::write(lock, b"").unwrap();
                copy_tree(&compat(release).join("drawing-a"), &stores.join("drawing-a"));
                let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
                assert_eq!((window.key(), opening.others, opening.set_aside.len()), ("window", 0, 0), "{case}");
                let (ticket, restored) = attempt(&mut window, &[]);
                let restored = restored.unwrap();
                assert_eq!(restored.recovered, !clean_exit, "{case} carries the claimed window's exit");
                let mut session = UiSession::from_project(crate::Renderer::default(), restored.restore.document().clone(), layer_ui::BeginSource::Clean, [500, 400], Platform::Gtk).unwrap();
                session.restore_session(*restored.restore, restored.recovered, false).unwrap();
                window.end(&ticket, Ok(1)).unwrap();
                let stamp = session.session_stamp();
                assert_eq!(serde_json::to_value(&stamp.state.camera).unwrap(), expected["camera"], "{case}");
                assert_eq!((stamp.checkpoint, stamp.state.saved_checkpoint), (expected["checkpoint"].as_u64().unwrap(), expected["saved"].as_u64().unwrap()), "{case}");
                assert!(session.engine().can_undo(), "{case}");
                let changed = expected["metadata"]["unpublished"] == true || expected["checkpoint"] != expected["saved"];
                assert_eq!(session.state().document_file.modified, changed, "{case}");
                assert_eq!(session.state().document_file.recovered, changed && (!clean_exit || expected["metadata"]["recovered"] == true), "{case}");
                assert_eq!(window.next(&["drawing-a"]), RecoveryStep::Done, "{case}");
                let (published, _, _) = paths(&sessions.join("packed"), "window");
                let published = SessionManifest::read(&published).unwrap().unwrap();
                assert_eq!((published.drawings, published.restoring), (vec![SessionDrawing { id: 1, key: "drawing-a".into() }], vec![]), "{case}");
                drop((session, window));
                std::fs::remove_dir_all(sessions).unwrap();
            }
        }
    }
}

#[test]
fn shared_store_collection_keeps_every_listed_drawing_and_stops_at_an_unreadable_window() {
    let release = compat("1.1.0");
    let manifest = released();
    let key = SessionManifest::parse(&manifest).unwrap().drawings[0].key.clone();
    let sessions = scratch("collect");
    place(&sessions, SessionLayout::GTK, "other", &manifest, &[(&key, &release.join(&key)), ("orphan", &release.join(&key))]);
    let storage = NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap();
    let own = storage.create("own").unwrap();
    assert!(storage.claim(&storage.scan().unwrap(), "own").unwrap().is_none());
    let packed = storage.packed().to_path_buf();
    let orphan = packed.join("orphan");
    std::fs::remove_dir_all(&orphan).unwrap();
    torn(&orphan);
    std::fs::write(SessionLayout::GTK.manifest_path(&packed, "broken"), b"{not json").unwrap();
    assert!(storage.collect(&own, &BTreeSet::new(), &AtomicBool::new(false)).is_err(), "an unreadable window stops collection");
    assert!(!packed.join("orphan").join(".retired").exists() && packed.join(&key).join("head.1").exists());
    std::fs::remove_file(SessionLayout::GTK.manifest_path(&packed, "broken")).unwrap();
    assert_eq!(storage.collect(&own, &BTreeSet::new(), &AtomicBool::new(false)).unwrap(), 1, "only the torn unlisted store is retired");
    assert!(packed.join("orphan").join(".retired").exists());
    assert!(packed.join(&key).join("head.1").exists(), "another window's listed drawing survives");
    drop(own);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_listed_drawing_is_never_collected_or_retired() {
    for layout in LAYOUTS {
        let sessions = scratch("roots");
        place(&sessions, layout, "window", &released(), &[("drawing-a", &compat("1.1.0").join("drawing-a"))]);
        let storage = NativeSessionStorage::open(&sessions, layout).unwrap();
        let lease = storage.claim(&storage.scan().unwrap(), "window").unwrap().unwrap();
        let store = layout.stores_path(storage.packed(), "window").join("drawing-a");
        retiring(&store);
        let own_live = BTreeSet::from(["drawing-a".to_owned()]);
        assert_eq!(storage.collect(&lease, &own_live, &AtomicBool::new(false)).unwrap(), 0, "{layout:?}");
        let stores = storage.stores(&lease).unwrap();
        assert_eq!(storage.sweep_one(&lease, "drawing-a", &own_live).unwrap(), SweepOutcome::Kept, "{layout:?} sweep keeps own listed drawing");
        let binding = stores.adopt_listed(1, "drawing-a").unwrap();
        let foreign = layer_core::package::session_store::DrawingStore::new(&layout.stores_path(storage.packed(), "window"), Some("foreign")).unwrap();
        assert!(stores.adopt_binding(2, foreign).is_err(), "{layout:?} a binding opened outside the window is refused");
        drop((binding, stores));
        assert!(has_head(&store), "{layout:?} keeps a drawing its durable list names");
        drop(lease);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_set_aside_window_is_reported_and_its_drawings_outlive_restarts() {
    let release = compat("1.1.0");
    for layout in LAYOUTS {
        let sessions = scratch("set-aside");
        let packed = sessions.join("packed");
        place(&sessions, layout, "broken", b"{not json", &[("kept", &release.join("drawing-a"))]);
        retiring(&layout.stores_path(&packed, "broken").join("kept"));
        std::fs::File::options().write(true).open(layout.manifest_path(&packed, "broken")).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(1)).unwrap();
        place(&sessions, layout, "newer", &released(), &[("drawing-a", &release.join("drawing-a"))]);
        let mut kept = PathBuf::new();
        for restart in 0..2 {
            let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
            if restart == 0 {
                assert_eq!(window.key(), "newer", "{layout:?}");
                let [set_aside] = &opening.set_aside[..] else { panic!("{layout:?} reports the set-aside list") };
                assert!(set_aside.path.strip_prefix(&sessions).is_ok_and(|inside| inside.to_string_lossy().contains("preserved-")), "{layout:?}");
                assert_eq!(std::fs::read(&set_aside.path).unwrap(), b"{not json", "{layout:?}");
                kept = if layout.per_window {
                    std::fs::read_dir(&packed).unwrap().flatten().map(|e| e.path().join("kept")).find(|p| has_head(p)).unwrap()
                } else {
                    packed.join("kept")
                };
            }
            assert!(has_head(&kept), "{layout:?} restart {restart} keeps drawings the set-aside list may name");
        }
        released_restart(&sessions, layout);
        assert!(has_head(&kept), "{layout:?} the released host keeps them too");
        let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        let [set_aside] = &opening.set_aside[..] else { panic!("{layout:?} still reports the set-aside list on a later start") };
        window.discard_set_aside(&set_aside.path).unwrap();
        drop(window);
        let (_window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert!(opening.set_aside.is_empty(), "{layout:?} a discarded list is gone");
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_new_window_publishes_under_its_lease_without_touching_other_windows() {
    let manifest = released();
    for layout in LAYOUTS {
        let sessions = scratch("publish");
        place(&sessions, layout, "other", &manifest, &[]);
        let storage = NativeSessionStorage::open(&sessions, layout).unwrap();
        let other = storage.claim(&storage.scan().unwrap(), "other").unwrap().unwrap();
        let own = storage.create("own").unwrap();
        let published = SessionManifest::default();
        storage.publish(&own, &published).unwrap();
        let ClaimedManifest::Ready(read) = storage.read_claimed(&own).unwrap() else { panic!("{layout:?}") };
        assert_eq!(read, published);
        assert_eq!(std::fs::read(layout.manifest_path(storage.packed(), "other")).unwrap(), manifest, "{layout:?} leaves the other window's list alone");
        let mut windows = storage.windows(&storage.scan().unwrap()).unwrap();
        windows.sort();
        assert_eq!(windows, ["other", "own"]);
        drop((other, own));
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_lease_works_only_with_its_storage_and_its_stores_keep_the_window_claimed() {
    for layout in LAYOUTS {
        let (first, second) = (scratch("lease"), scratch("lease"));
        let storage = NativeSessionStorage::open(&first, layout).unwrap();
        let lease = storage.create("window").unwrap();
        let elsewhere = NativeSessionStorage::open(&second, layout).unwrap();
        assert!(elsewhere.publish(&lease, &SessionManifest::default()).is_err(), "{layout:?}");
        assert!(elsewhere.stores(&lease).is_err() && elsewhere.collect(&lease, &BTreeSet::new(), &AtomicBool::new(false)).is_err(), "{layout:?}");
        assert!(elsewhere.windows(&elsewhere.scan().unwrap()).unwrap().is_empty(), "{layout:?}");
        assert!(elsewhere.windows(&storage.scan().unwrap()).is_err() && elsewhere.claim(&storage.scan().unwrap(), "window").is_err(), "{layout:?}");
        let stores = storage.stores(&lease).unwrap();
        let binding = stores.bind(5, None).unwrap();
        drop((lease, stores));
        assert!(storage.claim(&storage.scan().unwrap(), "window").unwrap().is_none(), "{layout:?} a drawing binding keeps its window claimed");
        drop(binding);
        assert!(storage.claim(&storage.scan().unwrap(), "window").unwrap().is_some(), "{layout:?}");
        for sessions in [first, second] { std::fs::remove_dir_all(sessions).unwrap(); }
    }
}

#[test]
fn gtk_startup_waits_for_a_window_the_importer_is_still_moving() {
    let sessions = scratch("import");
    let (probe, claims) = mpsc::channel::<PathBuf>();
    let probe = Mutex::new(probe);
    let storage = NativeSessionStorage::with_claim(&sessions, SessionLayout::GTK, Arc::new(move |path: &Path| {
        let owner = OwnerLock::claim(path);
        let _ = probe.lock().unwrap().send(path.to_owned());
        owner
    })).unwrap();
    let packed = storage.packed().to_path_buf();
    let legacy = sessions.join("window.lock");
    let importer = [sessions.join(".gc.lock"), packed.join(".gc.lock"), legacy.clone()].map(|path| OwnerLock::claim(&path).unwrap().unwrap());
    std::fs::write(packed.join("window.json"), released()).unwrap();
    let opening = std::thread::spawn(move || RecoveryWindow::open(storage, None).map(|(window, _)| window));
    let early = claims.recv_timeout(Duration::from_millis(300));
    std::fs::rename(&legacy, packed.join("window.lock")).unwrap();
    drop(importer);
    let window = opening.join().unwrap().unwrap();
    assert_eq!(window.key(), "window");
    let rival = NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap();
    assert!(rival.claim(&rival.scan().unwrap(), "window").unwrap().is_none(), "one window is never claimed twice");
    assert!(early.is_err(), "no window is claimed while the importer moves it");
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn startup_restores_a_released_drawing_offers_a_broken_one_and_discards_it() {
    let release = compat("1.1.0");
    let expected: serde_json::Value = serde_json::from_slice(&std::fs::read(compat("expected").join("1.1.0").join("session.json")).unwrap()).unwrap();
    let saved = SessionManifest::parse(&released()).unwrap();
    let good = saved.drawings[0].clone();
    let broken = SessionDrawing { id: good.id + 1, key: "broken".into() };
    let manifest = saved.reconcile(vec![good.clone(), broken.clone()], good.id, false).unwrap();
    for layout in LAYOUTS {
        let sessions = scratch("startup");
        place(&sessions, layout, "window", &serde_json::to_vec(&manifest).unwrap(), &[(&good.key, &release.join(&good.key))]);
        let broken_store = layout.stores_path(&sessions.join("packed"), "window").join(&broken.key);
        std::fs::create_dir_all(broken_store.join("generations")).unwrap();
        std::fs::write(broken_store.join("head.1"), b"not a head").unwrap();
        let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert_eq!((window.key(), opening.others, opening.set_aside.len()), ("window", 0, 0), "{layout:?}");
        let (mut live, mut offered) = (Vec::<String>::new(), Vec::new());
        loop {
            match window.next(&live.iter().map(String::as_str).collect::<Vec<_>>()) {
                RecoveryStep::Attempt(drawing) => {
                    let ticket = window.begin(&drawing.key).unwrap();
                    match window.restore(&ticket) {
                        Ok(Some(restored)) => {
                            assert_eq!(serde_json::to_value(&restored.restore.state).unwrap(), expected["metadata"], "{layout:?}");
                            window.end(&ticket, Ok(restored.drawing.id)).unwrap();
                            live.push(restored.drawing.key);
                        }
                        Ok(None) => unreachable!("every saved drawing has a checkpoint"),
                        Err(cause) => {
                            assert_eq!(drawing.key, broken.key);
                            window.end(&ticket, Err(cause)).unwrap();
                        }
                    }
                }
                RecoveryStep::Choose(choices) => for (drawing, _) in choices {
                    offered.push(drawing.key.clone());
                    window.choose(&drawing.key, RestoreChoice::Discard).unwrap();
                },
                RecoveryStep::Done => break,
            }
        }
        assert_eq!((live, offered), (vec![good.key.clone()], vec![broken.key.clone()]), "{layout:?}");
        assert_eq!(listed(&window), std::slice::from_ref(&good.key), "{layout:?} keeps the restored drawing listed");
        assert_eq!(&saved_list(&sessions, layout, "window"), window.manifest(), "{layout:?} publishes what it holds");
        window.close(&good.key).unwrap();
        assert!(listed(&window).is_empty(), "{layout:?} closing a drawing removes it from the list");
        drop(window);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn startup_skips_a_window_another_instance_holds() {
    let manifest = released();
    for layout in LAYOUTS {
        let sessions = scratch("held");
        place(&sessions, layout, "held", &manifest, &[]);
        let other = NativeSessionStorage::open(&sessions, layout).unwrap();
        let held = other.claim(&other.scan().unwrap(), "held").unwrap().unwrap();
        let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert_ne!(window.key(), "held", "{layout:?}");
        assert_eq!(opening.others, 0);
        assert!(window.manifest().drawings.is_empty());
        assert_eq!(std::fs::read(layout.manifest_path(&sessions.join("packed"), "held")).unwrap(), manifest, "{layout:?} leaves the held window alone");
        drop((window, held));
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_stale_restore_ticket_writes_nothing() {
    let release = compat("1.1.0");
    let (first, second) = (scratch("ticket"), scratch("ticket"));
    for sessions in [&first, &second] { place(sessions, SessionLayout::WINDOWS, "window", &released(), &[("drawing-a", &release.join("drawing-a"))]); }
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&first, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let (mut stranger, _) = RecoveryWindow::open(NativeSessionStorage::open(&second, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let (ticket, restored) = attempt(&mut window, &[]);
    restored.unwrap();
    window.end(&ticket, Ok(1)).unwrap();
    let (foreign, _) = attempt(&mut stranger, &[]);
    assert!(window.end(&ticket, Err("Ended twice".into())).is_err());
    assert!(window.end(&foreign, Err("Another window's attempt".into())).is_err());
    let store = SessionLayout::WINDOWS.stores_path(&first.join("packed"), "window").join("drawing-a");
    assert!(!store.join("restore-error.txt").exists(), "a rejected ticket records no restore failure");
    drop((window, stranger));
    for sessions in [first, second] { std::fs::remove_dir_all(sessions).unwrap(); }
}

#[test]
fn a_restore_never_rebinds_an_open_drawing_that_has_the_saved_id() {
    let release = compat("1.1.0");
    let saved = SessionManifest::parse(&released()).unwrap();
    let manifest = saved.reconcile(vec![saved.drawings[0].clone(), SessionDrawing { id: 8, key: "broken".into() }], saved.drawings[0].id, false).unwrap();
    let sessions = scratch("binding");
    place(&sessions, SessionLayout::WINDOWS, "window", &serde_json::to_vec(&manifest).unwrap(), &[("drawing-a", &release.join("drawing-a"))]);
    let broken = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), "window").join("broken");
    std::fs::create_dir_all(broken.join("generations")).unwrap();
    std::fs::write(broken.join("head.1"), b"not a head").unwrap();
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let open = [7, 8].map(|id| window.stores().bind(id, None).unwrap().key().to_owned());
    let bound = |window: &RecoveryWindow<NativeSessionStorage>| window.stores().bindings().into_iter().map(|(id, store)| (id, store.key().to_owned())).collect::<BTreeMap<_, _>>();
    let (ticket, restored) = attempt(&mut window, &[&open[0], &open[1]]);
    assert_eq!(restored.unwrap().drawing.key, "drawing-a");
    assert_eq!((&bound(&window)[&7], &bound(&window)[&8]), (&open[0], &open[1]), "a restore reads through its own binding");
    window.end(&ticket, Ok(9)).unwrap();
    let admitted = BTreeMap::from([(7, open[0].clone()), (8, open[1].clone()), (9, "drawing-a".to_owned())]);
    assert_eq!(bound(&window), admitted, "the admitted drawing takes over the restore binding");
    let (ticket, restored) = attempt(&mut window, &[&open[0], &open[1], "drawing-a"]);
    let cause = restored.err().expect("the broken drawing fails to restore");
    window.end(&ticket, Err(cause)).unwrap();
    assert_eq!(bound(&window), admitted, "a failed restore releases only its own binding");
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

const OLDER: CopyOffer = CopyOffer { older: true, undo: Steps { kept: 1, total: 1 }, redo: Steps { kept: 0, total: 0 }, blank: 0, locked: false, damaged: true };

fn store_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for path in std::fs::read_dir(root).unwrap().map(|entry| entry.unwrap().path()) {
        if path.is_dir() { found.extend(store_files(&path)); } else if ![".lock", "restore-error.txt"].iter().any(|name| path.ends_with(name)) { found.insert(path.clone(), std::fs::read(&path).unwrap()); }
    }
    found
}

fn layered(layers: usize, session: Option<SessionRestore>) -> UiSession<crate::Renderer> {
    let document = session.as_ref().map_or_else(|| layer_core::Document::new(PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() }), |restore| restore.document().clone());
    let mut drawing = UiSession::from_project(crate::Renderer::default(), document, layer_ui::BeginSource::Clean, [256; 2], Platform::Gtk).unwrap();
    if let Some(restore) = session { drawing.restore_session(restore, false, false).unwrap(); }
    for _ in 0..layers { drawing.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap(); }
    drawing
}

fn layers(document: &layer_core::Document) -> usize { document.artwork.paint.iter().count() }

fn damaged_newest(store: &Path) -> (PathBuf, PathBuf) {
    let mut writer = pollster::block_on(SessionStore::open(store)).unwrap();
    let mut drawing = layered(1, None);
    let mut save = |drawing: &UiSession<crate::Renderer>| {
        let generation = pollster::block_on(drawing.capture_session().unwrap().checkpoint(&mut writer, &AtomicBool::new(false))).unwrap();
        store.join("generations").join(format!("{generation}.json"))
    };
    let older = save(&drawing);
    drawing.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
    let newest = save(&drawing);
    std::fs::write(&newest, b"damaged").unwrap();
    (older, newest)
}

#[test]
fn a_copy_opens_beside_the_original_which_keeps_every_file_and_is_asked_about_again() {
    let sessions = scratch("copy");
    place(&sessions, SessionLayout::WINDOWS, "window", &released(), &[]);
    let stores = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), "window");
    let original = stores.join("drawing-a");
    let (older, _) = damaged_newest(&original);
    let kept = store_files(&original);
    let open = || RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap().0;
    let asked = |window: &mut RecoveryWindow<NativeSessionStorage>, live: &[&str]| {
        let RecoveryStep::Choose(choices) = window.next(live) else { panic!("the refused drawing is asked about") };
        let [(drawing, RestoreCause::Failed(refusal))] = choices.as_slice() else { panic!("{choices:?}") };
        assert_eq!(drawing.key, "drawing-a");
        refusal.copy
    };
    let mut window = open();
    let (ticket, refused) = attempt(&mut window, &[]);
    let refusal = refused.err().unwrap();
    assert_eq!(refusal.copy, Some(OLDER));
    window.end(&ticket, Err(refusal)).unwrap();
    assert_eq!(asked(&mut window, &[]), Some(OLDER));
    let restore = window.copy("drawing-a").unwrap();
    assert_eq!(layers(restore.document()), 2);
    assert!(saved_list(&sessions, SessionLayout::WINDOWS, "window").restoring.is_empty());
    assert_eq!(asked(&mut window, &[]), Some(OLDER), "until the copy is taken the question stands");
    let mut copy = layered(0, Some(restore.into_copy(&layer_ui::Localizer::shared(layer_ui::UiLanguage::English))));
    let store = window.stores().install_storage(9, &copy).unwrap();
    assert_ne!(store.key(), "drawing-a", "the copy has its own storage");
    window.choose("drawing-a", RestoreChoice::Copy).unwrap();
    assert_eq!(window.next(&[store.key()]), RecoveryStep::Done);
    for _ in 0..3 {
        copy.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
        let drawing = SessionDrawing { id: 9, key: store.key().to_owned() };
        let capture = Capture { drawing: drawing.clone(), capture: copy.capture_session().unwrap(), stamp: copy.session_stamp() };
        window.checkpoint(vec![drawing], 9, false, vec![capture]).unwrap();
    }
    assert_eq!(store_files(&original), kept, "the copy's checkpoints and the sweeps after them left the original alone");
    let key = store.key().to_owned();
    drop((copy, store, window));
    let mut window = open();
    let (mut found, mut live) = (Vec::new(), Vec::new());
    while let RecoveryStep::Attempt(drawing) = window.next(&live) {
        let ticket = window.begin(&drawing.key).unwrap();
        let restored = window.restore(&ticket);
        if restored.is_ok() { live.push(key.as_str()); }
        found.push((drawing.key, restored.as_ref().ok().map(|restored| layers(restored.as_ref().unwrap().restore.document()))));
        window.end(&ticket, restored.map(|_| 1)).unwrap();
    }
    found.sort_by_key(|(_, layers)| layers.is_some());
    assert_eq!(found, [("drawing-a".to_owned(), None), (key.clone(), Some(5))]);
    assert_eq!(asked(&mut window, &[&key]), Some(OLDER));
    std::fs::write(&older, b"damaged too").unwrap();
    assert!(window.copy("drawing-a").is_err(), "the drawing no longer holds what was agreed");
    assert_eq!(asked(&mut window, &[&key]), None, "the question says what is true now");
    assert!(window.copy("drawing-a").is_err());
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

fn rewritten(store: &Path, change: impl FnOnce(&mut serde_json::Value)) {
    let head = store.join("head.json");
    let mut value: serde_json::Value = serde_json::from_slice(&std::fs::read(&head).unwrap()).unwrap();
    let generation = store.join("generations").join(format!("{}.json", value["current"]["id"].as_str().unwrap()));
    let mut session = serde_json::from_slice(&std::fs::read(&generation).unwrap()).unwrap();
    change(&mut session);
    let bytes = serde_json::to_vec(&session).unwrap();
    value["current"]["sha256"] = DestinationFingerprint::read(&bytes[..]).unwrap().sha256.into();
    std::fs::write(generation, bytes).unwrap();
    std::fs::write(head, serde_json::to_vec(&value).unwrap()).unwrap();
}

fn painted(store: &Path, zoom: f64, damage: bool) {
    use layer_core::raster::*;
    let mut document = layer_core::Document::new(PortableId::random(), TILE_SIZE, TILE_SIZE, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let target = document.working.target.unwrap();
    let key = TileKey { plane: RasterPlane::Color, coordinate: [0, 0] };
    let descriptor = key.plane.descriptor(document.composition().color);
    let [step, newest] = [40, 90].map(|value| {
        let tile = TileBlob::encode(descriptor, &vec![value; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap();
        (tile.resource_id().to_string(), RasterRevision::backed(RasterData { tiles: [(key, RasterTile::backed(tile))].into(), ..Default::default() }))
    });
    *document.target_raster_mut(target).unwrap() = step.1;
    let mut editor = layer_core::Editor::new(document);
    editor.perform(layer_core::Edit::SetRaster { target, revision: newest.1 }).unwrap();
    let mut metadata = blank_capture().0.metadata().unwrap();
    metadata.value["camera"]["zoom"] = serde_json::json!(zoom);
    let capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
    let mut writer = pollster::block_on(SessionStore::open(store)).unwrap();
    let generation = pollster::block_on(writer.checkpoint(&capture, metadata, &AtomicBool::new(false))).unwrap();
    if !damage { return; }
    let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(store.join("generations").join(format!("{generation}.json"))).unwrap()).unwrap();
    let place = &stored["session"]["resources"].as_array().unwrap().iter().find(|resource| resource["id"] == step.0).unwrap()["location"];
    let pack = store.join(place["pack"].as_str().unwrap());
    let mut bytes = std::fs::read(&pack).unwrap();
    bytes[place["offset"].as_str().unwrap().parse::<usize>().unwrap()] ^= 0xff;
    std::fs::write(pack, bytes).unwrap();
}

#[test]
fn a_drawing_the_window_cannot_take_is_neither_changed_nor_offered_as_a_copy() {
    for name in ["whole", "damaged step", "released"] {
        let sessions = scratch("broken-camera");
        place(&sessions, SessionLayout::WINDOWS, "window", &released(), &[]);
        let store = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), "window").join("drawing-a");
        if name == "released" {
            copy_tree(&compat("1.0.15").join("drawing-icc"), &store);
            rewritten(&store, |session| session["metadata"]["camera"]["zoom"] = serde_json::json!(0.0));
        } else {
            painted(&store, 0.0, name == "damaged step");
        }
        std::fs::create_dir_all(store.join("packs")).unwrap();
        std::fs::write(store.join("packs").join(format!("{}.bin", PortableId::random())), b"left behind by a crash").unwrap();
        let kept = store_files(&store);
        let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
        let (ticket, refused) = attempt(&mut window, &[]);
        let refusal = refused.err().unwrap();
        assert_eq!(refusal.copy, None, "{name}: a copy that can't be opened was offered");
        window.end(&ticket, Err(refusal)).unwrap();
        assert!(store_files(&store) == kept, "{name}: reading changed the drawing's files");
        drop(window);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn every_answer_works_while_a_picture_of_the_original_is_held() {
    let sessions = scratch("held-original");
    place(&sessions, SessionLayout::WINDOWS, "window", &released(), &[]);
    let original = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), "window").join("drawing-a");
    painted(&original, 1.0, true);
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let asked = |window: &RecoveryWindow<NativeSessionStorage>| {
        let RecoveryStep::Choose(choices) = window.next(&[]) else { panic!("the question stays open") };
        let [(_, RestoreCause::Failed(refusal))] = &choices[..] else { panic!("{choices:?}") };
        refusal.clone()
    };
    let tried = |window: &mut RecoveryWindow<NativeSessionStorage>| {
        let (ticket, refused) = attempt(window, &[]);
        window.end(&ticket, Err(refused.err().unwrap())).unwrap();
        asked(window)
    };
    let picture = |document: &layer_core::Document| {
        let paint = document.artwork.paint.iter().next().unwrap().2;
        paint.raster.wait_data().unwrap().tiles.values().next().unwrap().wait_backing().unwrap().decode_on_worker().unwrap()
    };
    let refusal = tried(&mut window);
    assert!(refusal.copy.is_some());
    let held = window.copy("drawing-a").expect("the refused restore gave its writer back").document().clone();
    let other = pollster::block_on(SessionStore::open(&original)).expect("the copy gave its writer back");
    assert_eq!(window.copy("drawing-a").err().unwrap(), "Recovery drawing is already open");
    assert_eq!(asked(&window), "Recovery drawing is already open".into());
    window.choose("drawing-a", RestoreChoice::Retry).unwrap();
    assert_eq!(tried(&mut window), "Recovery drawing is already open".into());
    drop(other);
    window.choose("drawing-a", RestoreChoice::Retry).unwrap();
    assert_eq!(tried(&mut window), refusal, "Retry reads again once the other window let go");
    let copy = window.copy("drawing-a").unwrap();
    window.choose("drawing-a", RestoreChoice::Discard).unwrap();
    assert!(original.join(".retired").exists() && !listed(&window).contains(&"drawing-a".to_owned()));
    let copy = layered(0, Some(copy.into_copy(&layer_ui::Localizer::shared(layer_ui::UiLanguage::English))));
    let drawing = SessionDrawing { id: 9, key: window.stores().install_storage(9, &copy).unwrap().key().to_owned() };
    window.checkpoint(vec![drawing.clone()], 9, false, vec![Capture { drawing, capture: copy.capture_session().unwrap(), stamp: copy.session_stamp() }]).unwrap();
    assert_eq!(picture(copy.engine().document()), picture(&held));
    assert!(!has_head(&original));
    drop((copy, held, window));
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_crash_while_a_copy_is_read_holds_the_drawing_back_at_the_next_start() {
    let sessions = scratch("copy-crash");
    place(&sessions, SessionLayout::WINDOWS, "window", &released(), &[]);
    let original = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), "window").join("drawing-a");
    damaged_newest(&original);
    let kept = store_files(&original);
    let storage = Scripted::open(&sessions, SessionLayout::WINDOWS, []);
    let parked = storage.parked.clone();
    let (mut window, _) = RecoveryWindow::open(storage, None).unwrap();
    let (ticket, refused) = attempt(&mut window, &[]);
    window.end(&ticket, Err(refused.err().unwrap())).unwrap();
    *parked.lock().unwrap() = Some(Vec::new());
    let mut copying = Box::pin(window.0.copy("drawing-a"));
    assert!(copying.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())).is_pending());
    assert_eq!(saved_list(&sessions, SessionLayout::WINDOWS, "window").restoring.len(), 1, "the read is marked before it starts");
    drop(copying);
    drop(parked.lock().unwrap().take());
    drop(window);
    let (window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    assert!(matches!(window.next(&[]), RecoveryStep::Choose(choices) if matches!(choices.as_slice(), [(_, RestoreCause::Interrupted { .. })])));
    assert_eq!(store_files(&original), kept);
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_refused_restore_publication_offers_the_drawing_instead_of_waiting() {
    let sessions = scratch("begin");
    place(&sessions, SessionLayout::WINDOWS, "window", &released(), &[("drawing-a", &compat("1.1.0").join("drawing-a"))]);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(&sessions, SessionLayout::WINDOWS, [Fault::Refused]), None).unwrap();
    let RecoveryStep::Attempt(drawing) = window.next(&[]) else { panic!("the saved drawing is attempted") };
    assert!(window.begin(&drawing.key).is_err());
    assert!(matches!(window.next(&[]), RecoveryStep::Choose(choices) if choices.len() == 1), "a refused attempt is offered, not left running");
    assert!(saved_list(&sessions, SessionLayout::WINDOWS, "window").restoring.is_empty());
    window.choose(&drawing.key, RestoreChoice::Retry).unwrap();
    let (ticket, restored) = attempt(&mut window, &[]);
    restored.unwrap();
    window.end(&ticket, Ok(1)).unwrap();
    assert_eq!(window.next(&["drawing-a"]), RecoveryStep::Done);
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_new_drawing_is_captured_only_after_its_listing_is_durable() {
    let sessions = scratch("stage");
    let (mut window, _) = RecoveryWindow::open(Scripted::open(&sessions, SessionLayout::WINDOWS, [Fault::Refused, Fault::Unsynced]), None).unwrap();
    let fresh = allocated(&window, 1);
    let key = window.key().to_owned();
    let store = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), &key).join(&fresh.key);
    for fault in ["refused", "unflushed"] {
        assert!(window.checkpoint(vec![fresh.clone()], 1, false, vec![capture(&fresh)]).is_err(), "{fault}");
        assert!(!has_head(&store), "a {fault} listing keeps the drawing uncaptured");
    }
    window.checkpoint(vec![fresh.clone()], 1, false, vec![capture(&fresh)]).unwrap();
    assert!(has_head(&store));
    assert_eq!(saved_list(&sessions, SessionLayout::WINDOWS, &key).drawings, [fresh]);
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_drawing_listed_before_its_first_checkpoint_restarts_without_a_notice() {
    for layout in [SessionLayout::WINDOWS, SessionLayout::GTK] {
        let sessions = scratch("unsaved");
        let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        let key = window.key().to_owned();
        let fresh = allocated(&window, 1);
        window.checkpoint(vec![fresh.clone()], 1, false, Vec::new()).unwrap();
        let store = layout.stores_path(&sessions.join("packed"), &key).join(&fresh.key);
        std::fs::create_dir_all(&store).unwrap();
        opened(&store);
        drop(window);
        let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert_eq!(listed(&window), std::slice::from_ref(&fresh.key), "{layout:?}");
        let RecoveryStep::Attempt(drawing) = window.next(&[]) else { panic!("{layout:?} the listed drawing is attempted") };
        let ticket = window.begin(&drawing.key).unwrap();
        assert!(matches!(window.restore(&ticket), Ok(None)), "{layout:?} nothing was saved");
        window.end_unsaved(&ticket).unwrap();
        assert_eq!(window.next(&[]), RecoveryStep::Done, "{layout:?} an unsaved drawing is not offered");
        assert!(listed(&window).is_empty() && saved_list(&sessions, layout, &key).drawings.is_empty(), "{layout:?}");
        assert!(store.join(".lock").exists() && !has_head(&store), "{layout:?} the drawing's folder stays");
        drop(window);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_clean_exit_needs_every_live_drawing_saved() {
    let sessions = scratch("superseded");
    let storage = Scripted::open(&sessions, SessionLayout::WINDOWS, []);
    let parked = storage.parked.clone();
    let (mut window, _) = RecoveryWindow::open(storage, None).unwrap();
    let fresh = allocated(&window, 1);
    assert!(window.checkpoint(vec![fresh.clone()], 1, true, vec![]).is_err());
    assert!(!saved_list(&sessions, SessionLayout::WINDOWS, window.key()).clean_exit, "an uncaptured drawing is never a clean exit");
    let current = capture(&fresh);
    window.checkpoint(vec![fresh.clone()], 1, false, vec![Capture { drawing: fresh.clone(), capture: current.capture.clone(), stamp: current.stamp.clone() }]).unwrap();
    assert!(window.checkpoint(vec![fresh.clone()], 1, true, vec![current, capture(&fresh)]).is_err(), "two captures of one drawing are refused");
    assert!(!saved_list(&sessions, SessionLayout::WINDOWS, window.key()).clean_exit);
    let other = allocated(&window, 2);
    window.checkpoint(vec![fresh.clone(), other.clone()], 1, false, Vec::new()).unwrap();
    assert!(window.checkpoint(vec![fresh.clone()], 1, false, vec![capture(&other)]).is_err(), "a listed drawing that is not live is not captured");
    assert!(!has_head(&SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), window.key()).join(&other.key)));
    window.checkpoint(vec![fresh.clone()], 1, false, vec![capture(&fresh)]).unwrap();
    *parked.lock().unwrap() = Some(Vec::new());
    window.stores().close_copy(&fresh.key, CloseEnd::Unneeded).unwrap();
    assert!(window.checkpoint(vec![fresh.clone()], 1, true, vec![capture(&fresh)]).is_err());
    assert!(!saved_list(&sessions, SessionLayout::WINDOWS, window.key()).clean_exit, "an unsaved capture is never a clean exit");
    drop(parked.lock().unwrap().take());
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_published_close_is_accepted_when_cleanup_fails() {
    let store = compat("1.1.0").join("drawing-a");
    let drawing = |id: u64, key: &str| SessionDrawing { id, key: key.into() };
    let manifest = SessionManifest::default().reconcile(vec![drawing(1, "first"), drawing(2, "second")], 1, false).unwrap();
    let sessions = scratch("close");
    place(&sessions, SessionLayout::WINDOWS, "window", &serde_json::to_vec(&manifest).unwrap(), &[("first", &store), ("second", &store)]);
    let stores = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), "window");
    for key in ["first", "second"] { opened(&stores.join(key)); }
    let mut storage = Scripted::open(&sessions, SessionLayout::WINDOWS, [Fault::Pass, Fault::Unsynced]);
    storage.sweep_error = Some("The drawing copy could not be removed".into());
    let (mut window, _) = RecoveryWindow::open(storage, None).unwrap();
    window.close("first").unwrap();
    assert!(window.close("second").is_err(), "unconfirmed list replace reports error to caller");
    assert!(listed(&window).is_empty() && saved_list(&sessions, SessionLayout::WINDOWS, "window").drawings.is_empty());
    assert_eq!(window.take_warnings().len(), 1, "sweep failure on confirmed close is reported");
    assert!(has_head(&stores.join("second")), "an unflushed close keeps the copy for collection");
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_refused_restore_end_still_hands_over_the_binding() {
    let sessions = scratch("end");
    place(&sessions, SessionLayout::WINDOWS, "window", &released(), &[("drawing-a", &compat("1.1.0").join("drawing-a"))]);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(&sessions, SessionLayout::WINDOWS, [Fault::Pass, Fault::Refused]), None).unwrap();
    let bound = |window: &RecoveryWindow<Scripted>| window.stores().bindings().into_iter().filter(|(id, _)| *id <= MAX_SESSION_DRAWING_ID)
        .map(|(id, store)| (id, store.key().to_owned())).collect::<BTreeMap<_, _>>();
    let (ticket, restored) = attempt(&mut window, &[]);
    restored.unwrap();
    window.end(&ticket, Ok(9)).unwrap();
    assert!(!window.take_warnings().is_empty(), "a refused end records a warning");
    assert_eq!(bound(&window), BTreeMap::from([(9, "drawing-a".to_owned())]), "an adopted editor keeps its binding");
    assert!(window.end(&ticket, Ok(10)).is_err(), "its ticket is used up");
    window.checkpoint(vec![SessionDrawing { id: 9, key: "drawing-a".into() }], 9, false, Vec::new()).unwrap();
    assert!(saved_list(&sessions, SessionLayout::WINDOWS, "window").restoring.is_empty());
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn an_unflushed_close_keeps_the_drawing_from_every_collector_until_flushed() {
    let manifest = SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: "first".into() }], 1, false).unwrap();
    let sessions = scratch("unflushed");
    place(&sessions, SessionLayout::GTK, "window", &serde_json::to_vec(&manifest).unwrap(), &[("first", &compat("1.1.0").join("drawing-a"))]);
    let first = sessions.join("packed").join("first");
    opened(&first);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(&sessions, SessionLayout::GTK, [Fault::Unsynced]), None).unwrap();
    assert!(window.close("first").is_err(), "unconfirmed list replace reports error to caller");
    released_gtk_restart(&sessions);
    let rival = NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap();
    let lease = rival.create("rival").unwrap();
    rival.collect(&lease, &BTreeSet::new(), &AtomicBool::new(false)).unwrap();
    assert!(has_head(&first), "an unflushed close keeps the drawing from every collector");
    window.checkpoint(Vec::new(), 0, false, Vec::new()).unwrap();
    assert!(!has_head(&first), "the drawing is retired once its removal is flushed");
    drop((window, lease));
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn windows_are_found_by_the_names_released_hosts_accept() {
    let release = compat("1.1.0");
    let sessions = scratch("names");
    let saved = SessionManifest::default().reconcile(vec![SessionDrawing { id: 3, key: "kept".into() }], 3, false).unwrap();
    place(&sessions, SessionLayout::GTK, ".saved", &serde_json::to_vec(&saved).unwrap(), &[("kept", &release.join("drawing-a"))]);
    retiring(&sessions.join("packed").join("kept"));
    let storage = NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap();
    assert_eq!(storage.windows(&storage.scan().unwrap()).unwrap(), [".saved"]);
    let own = storage.create("own").unwrap();
    storage.collect(&own, &BTreeSet::new(), &AtomicBool::new(false)).unwrap();
    assert!(has_head(&sessions.join("packed").join("kept")), "a drawing a dot-named GTK list names is kept");
    drop(own);
    std::fs::remove_dir_all(sessions).unwrap();
    let sessions = scratch("scene");
    place(&sessions, SessionLayout::APPLE, "scene.1", &released(), &[("drawing-a", &release.join("drawing-a"))]);
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::APPLE).unwrap(), None).unwrap();
    assert_eq!(window.key(), "scene.1");
    let (ticket, restored) = attempt(&mut window, &[]);
    restored.unwrap();
    window.end(&ticket, Ok(1)).unwrap();
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn gtk_storage_waits_for_a_running_cleanup_instead_of_failing() {
    let sessions = scratch("busy");
    let packed = sessions.join("packed");
    std::fs::create_dir_all(&packed).unwrap();
    let cleanup = [sessions.join(".gc.lock"), packed.join(".gc.lock")].map(|path| OwnerLock::claim(&path).unwrap().unwrap());
    assert_eq!(import_session_directories(&sessions, ".json", ".lock"), Err(SessionImportError::Busy));
    let (done, finished) = mpsc::channel();
    let target = sessions.clone();
    let opening = std::thread::spawn(move || { let storage = NativeSessionStorage::open(&target, SessionLayout::GTK).map(drop); let _ = done.send(()); storage });
    assert!(finished.recv_timeout(Duration::from_millis(300)).is_err(), "storage waits while cleanup runs");
    drop(cleanup);
    opening.join().unwrap().unwrap();
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn an_unreadable_window_is_reported_and_skipped() {
    let release = compat("1.1.0");
    let kept = SessionManifest::default().reconcile(vec![SessionDrawing { id: 3, key: "kept".into() }], 3, false).unwrap();
    for layout in LAYOUTS {
        let sessions = scratch("unreadable");
        let packed = sessions.join("packed");
        place(&sessions, layout, "bad", &serde_json::to_vec(&kept).unwrap(), &[("kept", &release.join("drawing-a"))]);
        retiring(&layout.stores_path(&packed, "bad").join("kept"));
        std::fs::create_dir_all(layout.lock_path(&packed, "bad")).unwrap();
        let mut unreadable = vec![layout.manifest_path(&packed, "bad")];
        if layout == SessionLayout::GTK {
            std::fs::create_dir_all(packed.join("broken.json")).unwrap();
            unreadable.push(packed.join("broken.json"));
        }
        place(&sessions, layout, "good", &released(), &[("drawing-a", &release.join("drawing-a"))]);
        let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert_eq!(window.key(), "good", "{layout:?}");
        let mut reported = opening.unreadable.iter().map(|notice| notice.path.clone()).collect::<Vec<_>>();
        reported.sort();
        unreadable.sort();
        assert_eq!(reported, unreadable, "{layout:?}");
        assert!(has_head(&layout.stores_path(&packed, "bad").join("kept")), "{layout:?} keeps drawings an unread list may name");
        drop(window);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_tile_of_a_closed_released_drawing_is_read_again_after_the_list_was_set_aside() {
    let sessions = scratch("aside-tile");
    let layout = SessionLayout::WINDOWS;
    place(&sessions, layout, "window", &released(), &[("drawing-a", &Path::new(env!("CARGO_MANIFEST_DIR")).join("../layer-core/tests/compat/1.0.15/session"))]);
    let original = layout.stores_path(&sessions.join("packed"), "window").join("drawing-a");
    let budget = MemoryBudget::with_facts(MemoryFacts { override_bytes: Some(1 << 30), ..Default::default() });
    let full = budget.register_owner(MemoryOwnerKind::Scene, MemoryClass::Visible, None);
    full.report(MemoryReport { demand_ram_bytes: u64::MAX, ..Default::default() });
    let reads = ReadCache::new(budget);
    assert_eq!(reads.limit_bytes(), 0);
    let mut store = pollster::block_on(SessionStore::open_with_cache(&original, reads.clone())).unwrap();
    let reader = pollster::block_on(store.load(ProjectLimits::default(), &AtomicBool::new(false))).unwrap().unwrap().editor.document().clone();
    drop(store);
    let evicted_picture = || {
        reads.drive();
        reader.artwork.paint.iter().flat_map(|(_, _, paint)| paint.raster.wait_data().unwrap().tiles.values().map(|tile| tile.wait_backing().unwrap().decode_on_worker()).collect::<Vec<_>>()).collect::<Result<Vec<_>, _>>()
    };
    let shown = evicted_picture().unwrap();
    assert!(!shown.is_empty());
    let open = || RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap().0;
    let mut window = open();
    window.close("drawing-a").unwrap();
    assert!(original.join(".retired").exists() && original.join("resources").exists(), "the sweep left the files that are still read");
    std::fs::write(layout.manifest_path(&sessions.join("packed"), window.key()), b"{not json").unwrap();
    let drawing = allocated(&window, 1);
    assert!(window.checkpoint(vec![drawing.clone()], 1, false, vec![capture(&drawing)]).unwrap_err().contains("set aside"));
    assert_eq!(evicted_picture(), Ok(shown));
    window.checkpoint(vec![drawing.clone()], 1, false, vec![capture(&drawing)]).unwrap();
    drop((reader, window));
    let mut window = open();
    let (ticket, restored) = attempt(&mut window, &[]);
    window.end(&ticket, restored.map(|_| 1)).unwrap();
    window.checkpoint(Vec::new(), 0, false, Vec::new()).unwrap();
    assert!(!original.join("resources").exists(), "the next start's sweep deletes what nobody reads");
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[cfg(unix)]
#[test]
fn a_closed_mark_that_cannot_be_read_leaves_every_file_in_place() {
    use std::os::unix::fs::PermissionsExt;
    let sessions = scratch("aside-mark");
    let layout = SessionLayout::WINDOWS;
    place(&sessions, layout, "window", b"{not json", &[("drawing-a", &compat("1.1.0").join("drawing-a"))]);
    let storage = NativeSessionStorage::open(&sessions, layout).unwrap();
    let drawing = layout.stores_path(storage.packed(), "window").join("drawing-a");
    std::fs::write(drawing.join(".retired"), b"").unwrap();
    let lease = storage.claim(&storage.scan().unwrap(), "window").unwrap().unwrap();
    let allow = |mode| std::fs::set_permissions(&drawing, std::fs::Permissions::from_mode(mode));
    allow(0o600).unwrap();
    let refused = storage.publish(&lease, &SessionManifest::default()).unwrap_err();
    allow(0o700).unwrap();
    assert!(!refused.published && refused.error.contains(".retired"), "{}", refused.error);
    assert!(drawing.join("generations").exists() && layout.manifest_path(storage.packed(), "window").exists());
    drop(lease);
    drop(storage);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_list_corrupted_while_open_is_set_aside_where_released_hosts_keep_its_drawings() {
    let release = compat("1.1.0");
    for layout in [SessionLayout::GTK, SessionLayout::WINDOWS] {
        let sessions = scratch("publish-corrupt");
        let listed = SessionManifest::default().reconcile(vec![SessionDrawing { id: 3, key: "kept".into() }], 3, false).unwrap();
        place(&sessions, layout, "window", &serde_json::to_vec(&listed).unwrap(), &[("kept", &release.join("drawing-a"))]);
        let storage = NativeSessionStorage::open(&sessions, layout).unwrap();
        let lease = storage.claim(&storage.scan().unwrap(), "window").unwrap().unwrap();
        let kept = layout.stores_path(storage.packed(), "window").join("kept");
        retiring(&kept);
        std::fs::write(layout.manifest_path(storage.packed(), "window"), b"{not json").unwrap();
        let refused = storage.publish(&lease, &SessionManifest::default()).unwrap_err();
        assert!(!refused.published && refused.error.contains("set aside"), "{layout:?} reports the set-aside list: {}", refused.error);
        storage.publish(&lease, &SessionManifest::default()).unwrap();
        let kept = if layout.per_window {
            std::fs::read_dir(sessions.join("packed")).unwrap().flatten().map(|entry| entry.path())
                .find(|path| path.file_name().and_then(OsStr::to_str) != Some("window") && path.join("kept").exists()).unwrap().join("kept")
        } else { kept };
        drop(lease);
        released_restart(&sessions, layout);
        assert!(has_head(&kept), "{layout:?} the released host keeps the drawings the set-aside list may name");
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_stray_released_lock_does_not_pause_collection() {
    let sessions = scratch("stray-lock");
    let storage = NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap();
    std::fs::write(storage.packed().join("preserved-0123.lock"), b"").unwrap();
    let own = storage.create("own").unwrap();
    assert!(storage.collect(&own, &BTreeSet::new(), &AtomicBool::new(false)).is_ok());
    drop(own);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_failed_open_still_reports_the_lists_it_set_aside() {
    let sessions = scratch("open-failure");
    let packed = sessions.join("packed");
    place(&sessions, SessionLayout::WINDOWS, "broken", b"{not json", &[]);
    std::fs::File::options().write(true).open(SessionLayout::WINDOWS.manifest_path(&packed, "broken")).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(1)).unwrap();
    let mut exhausted: serde_json::Value = serde_json::from_slice(&released()).unwrap();
    exhausted["generation"] = MAX_SESSION_DRAWING_ID.into();
    place(&sessions, SessionLayout::WINDOWS, "exhausted", &serde_json::to_vec(&exhausted).unwrap(), &[]);
    let failure = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).err().expect("an exhausted window does not open");
    assert_eq!(failure.opening.set_aside.len(), 1, "{}", failure.error);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_legacy_window_whose_lock_cannot_be_read_is_reported_and_left_in_place() {
    let sessions = scratch("legacy-lock");
    std::fs::write(sessions.join("legacy.json"), released()).unwrap();
    std::fs::create_dir_all(sessions.join("legacy.lock")).unwrap();
    place(&sessions, SessionLayout::GTK, "good", &released(), &[("drawing-a", &compat("1.1.0").join("drawing-a"))]);
    let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap(), None).unwrap();
    assert_eq!(window.key(), "good");
    assert_eq!(opening.unreadable.iter().map(|notice| notice.path.clone()).collect::<Vec<_>>(), [sessions.join("legacy.json")]);
    assert_eq!(std::fs::read(sessions.join("legacy.json")).unwrap(), released(), "the legacy window stays where it was");
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[cfg(unix)]
#[test]
fn a_dangling_window_list_is_reported_and_never_reused() {
    let sessions = scratch("dangling");
    let window = sessions.join("packed").join("dangling");
    std::fs::create_dir_all(&window).unwrap();
    std::os::unix::fs::symlink(sessions.join("missing.json"), window.join("session.json")).unwrap();
    copy_tree(&compat("1.1.0").join("drawing-a"), &window.join("kept"));
    retiring(&window.join("kept"));
    let (opened, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    assert_ne!(opened.key(), "dangling");
    assert_eq!(opening.unreadable.iter().map(|notice| notice.path.clone()).collect::<Vec<_>>(), [window.join("session.json")]);
    assert!(has_head(&window.join("kept")));
    drop(opened);
    std::fs::remove_dir_all(sessions).unwrap();
}

fn listed_store(sessions: &Path, layout: SessionLayout, window: &str, drawings: &[(u64, &str)]) -> Vec<PathBuf> {
    let manifest = SessionManifest::default().reconcile(drawings.iter().map(|&(id, key)| SessionDrawing { id, key: key.into() }).collect(), drawings[0].0, false).unwrap();
    let stores = drawings.iter().map(|&(_, key)| (key, compat("1.1.0").join("drawing-a"))).collect::<Vec<_>>();
    place(sessions, layout, window, &serde_json::to_vec(&manifest).unwrap(), &stores.iter().map(|(key, path)| (*key, path.as_path())).collect::<Vec<_>>());
    drawings.iter().map(|&(_, key)| {
        let store = layout.stores_path(&sessions.join("packed"), window).join(key);
        retiring(&store);
        store
    }).collect()
}

fn foreign_close_and_discard(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::GTK, "other", &[(7, "foreign"), (8, "shared")]);
    let own = SessionManifest::default().reconcile(vec![SessionDrawing { id: 8, key: "shared".into() }], 8, false).unwrap();
    place(sessions, SessionLayout::GTK, "own", &serde_json::to_vec(&own).unwrap(), &[]);
    let rival = NativeSessionStorage::open(sessions, SessionLayout::GTK).unwrap();
    let _held = rival.claim(&rival.scan().unwrap(), "other").unwrap().unwrap();
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(sessions, SessionLayout::GTK).unwrap(), None).unwrap();
    window.close("foreign").unwrap();
    assert!(window.choose("foreign", RestoreChoice::Discard).is_err());
    window.close("shared").unwrap();
    protected
}

fn handles_retire_mark_or_replace_the_guard(sessions: &Path) -> Vec<PathBuf> {
    let mut protected = Vec::new();
    for (index, layout) in LAYOUTS.into_iter().enumerate() {
        let window = format!("window{index}");
        protected.extend(listed_store(sessions, layout, &window, &[(1, &format!("listed{index}"))]));
    }
    for (index, layout) in LAYOUTS.into_iter().enumerate() {
        let storage = NativeSessionStorage::open(sessions, layout).unwrap();
        let Some(lease) = storage.claim(&storage.scan().unwrap(), &format!("window{index}")).unwrap() else { continue };
        let key = format!("listed{index}");
        let own_live = BTreeSet::from([key.clone()]);
        assert_eq!(storage.sweep_one(&lease, &key, &own_live).unwrap(), SweepOutcome::Kept);
        assert!(storage.collect(&lease, &own_live, &AtomicBool::new(false)).is_ok());
    }
    protected
}

fn set_aside_lists_then_released_restarts(sessions: &Path) -> Vec<PathBuf> {
    let mut protected = Vec::new();
    for layout in [SessionLayout::GTK, SessionLayout::WINDOWS] {
        let root = sessions.join(format!("{}", layout.manifest.len()));
        listed_store(&root, layout, "broken", &[(1, "kept")]);
        std::fs::write(layout.manifest_path(&root.join("packed"), "broken"), b"{not json").unwrap();
        let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&root, layout).unwrap(), None).unwrap();
        assert_eq!(opening.set_aside.len(), 1, "{layout:?} sets the list aside");
        assert_eq!(offered(&window), ["kept"], "{layout:?} offers the readable noted drawing");
        protected.push(layout.stores_path(&root.join("packed"), window.key()).join("kept"));
        drop(window);
        released_restart(&root, layout);
    }
    protected
}

fn lists_corrupted_while_publishing_then_released_restarts(sessions: &Path) -> Vec<PathBuf> {
    let mut protected = Vec::new();
    for layout in [SessionLayout::GTK, SessionLayout::WINDOWS] {
        let root = sessions.join(format!("{}", layout.manifest.len()));
        protected.extend(listed_store(&root, layout, "window", &[(1, "kept"), (2, "named")]));
        let storage = NativeSessionStorage::open(&root, layout).unwrap();
        let lease = storage.claim(&storage.scan().unwrap(), "window").unwrap().unwrap();
        std::fs::write(layout.manifest_path(storage.packed(), "window"), b"{not json").unwrap();
        let proposed = SessionManifest::default().reconcile(vec![SessionDrawing { id: 2, key: "named".into() }], 2, false).unwrap();
        assert!(storage.publish(&lease, &proposed).is_err(), "{layout:?} refuses and reports the set-aside list");
        let _ = storage.collect(&lease, &BTreeSet::new(), &AtomicBool::new(false));
        storage.publish(&lease, &SessionManifest::default()).unwrap();
        drop(lease);
        released_restart(&root, layout);
        if layout.per_window {
            let offered = std::fs::read_dir(root.join("packed")).unwrap().flatten().map(|entry| entry.path())
                .find(|path| path.file_name().and_then(OsStr::to_str) != Some("window") && path.join("kept").exists()).unwrap();
            protected = protected.into_iter().map(|store| if store.ends_with("kept") && store.starts_with(&root) { offered.join("kept") } else { store }).collect();
        }
    }
    protected
}

fn unflushed_closes_then_every_collector(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::GTK, "window", &[(1, "first")]);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(sessions, SessionLayout::GTK, [Fault::Unsynced, Fault::Refused]), None).unwrap();
    assert!(window.close("first").is_err(), "unconfirmed list replace reports error to caller");
    assert!(window.stores().adopt_listed(1, "first").is_err(), "the issuing window keeps its drawing frozen");
    let sibling = NativeSessionStorage::open(sessions, SessionLayout::GTK).unwrap();
    let lease = sibling.create("sibling").unwrap();
    assert_eq!(sibling.sweep_one(&lease, "first", &BTreeSet::new()).unwrap(), SweepOutcome::Kept, "a sibling waits for the list");
    released_gtk_restart(sessions);
    drop(window);
    released_gtk_restart(sessions);
    sibling.collect(&lease, &BTreeSet::new(), &AtomicBool::new(false)).unwrap();
    protected
}

fn refused_close_keeps_its_drawing_unmarked(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::WINDOWS, "window", &[(1, "first")]);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(sessions, SessionLayout::WINDOWS, [Fault::Refused]), None).unwrap();
    assert!(window.close("first").is_err(), "a refused close reports an error");
    assert!(!protected[0].join(".retiring").exists(), "the close removed the inherited retiring note");
    assert_eq!(saved_list(sessions, SessionLayout::WINDOWS, "window").drawings.len(), 1, "the durable list still names the drawing");
    drop(window);
    released_restart(sessions, SessionLayout::WINDOWS);
    protected
}

fn dangling_and_dot_named_lists(sessions: &Path) -> Vec<PathBuf> {
    let dot = listed_store(sessions, SessionLayout::GTK, ".saved", &[(1, "dotted")]);
    let storage = NativeSessionStorage::open(sessions, SessionLayout::GTK).unwrap();
    let own = storage.create("own").unwrap();
    storage.collect(&own, &BTreeSet::new(), &AtomicBool::new(false)).unwrap();
    drop((own, storage));
    let per_window = sessions.join("per-window");
    let dangling = per_window.join("packed").join("dangling");
    std::fs::create_dir_all(&dangling).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(per_window.join("missing.json"), dangling.join("session.json")).unwrap();
    copy_tree(&compat("1.1.0").join("drawing-a"), &dangling.join("kept"));
    retiring(&dangling.join("kept"));
    let (window, _) = RecoveryWindow::open(NativeSessionStorage::open(&per_window, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    drop(window);
    dot.into_iter().chain([dangling.join("kept")]).collect()
}

fn a_skipped_legacy_list_keeps_a_shared_store(sessions: &Path) -> Vec<PathBuf> {
    let manifest = SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: "shared".into() }], 1, false).unwrap();
    for window in ["skipped", "healthy"] { std::fs::write(sessions.join(format!("{window}.json")), serde_json::to_vec(&manifest).unwrap()).unwrap(); }
    std::fs::create_dir_all(sessions.join("skipped.lock")).unwrap();
    copy_tree(&compat("1.1.0").join("drawing-a"), &sessions.join("shared"));
    let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(sessions, SessionLayout::GTK).unwrap(), None).unwrap();
    assert_eq!(opening.unreadable.len(), 1);
    let shared = sessions.join("packed").join("shared");
    retiring(&shared);
    window.close("shared").unwrap();
    assert_eq!(pollster::block_on(crate::recovery::sweep_copy(window.0.host(), "shared", &BTreeSet::new())).unwrap(), SweepOutcome::Kept);
    vec![shared]
}

type Sequence = fn(&Path) -> Vec<PathBuf>;

#[test]
fn no_recorded_sequence_deletes_a_drawing_a_saved_list_may_name() {
    let sequences: [(&str, Sequence); 18] = [
        ("another window's and a shared drawing are closed or discarded", foreign_close_and_discard),
        ("handles retire, mark or replace the guard on listed drawings", handles_retire_mark_or_replace_the_guard),
        ("lists set aside at startup meet released collectors", set_aside_lists_then_released_restarts),
        ("lists corrupted while publishing meet an empty retry and released collectors", lists_corrupted_while_publishing_then_released_restarts),
        ("an unflushed close meets its own window, a sibling, a refused drop flush and released collectors", unflushed_closes_then_every_collector),
        ("a refused close", refused_close_keeps_its_drawing_unmarked),
        ("dangling and dot-named lists", dangling_and_dot_named_lists),
        ("a legacy list skipped at import names a moved store", a_skipped_legacy_list_keeps_a_shared_store),
        ("a withdrawal superseded by an in-flight retire", a_withdrawal_superseded_by_a_retire_fails_the_close),
        ("a retire between the list's rename and its failed flush", a_retire_between_the_rename_and_the_flush),
        ("a capture of a listed drawing that was never restored", a_capture_of_a_listed_drawing_not_yet_restored),
        ("a sibling opened through another path to the same folder", a_sibling_opened_through_another_path_to_the_same_folder),
        ("a capture under a foreign key behind a rival lease", a_capture_under_a_foreign_key_behind_a_rival_lease),
        ("a capture under an orphan key in its own window", a_capture_under_an_orphan_key_in_its_own_window),
        ("a host key handed to a leased window's stores", a_host_key_binds_no_store_in_a_leased_window),
        ("complete drawings behind an unreadable list, then Discard", complete_stores_behind_a_corrupt_list_then_discard),
        ("a list released Apple set aside inside the window it kept", rec_1_a_list_released_apple_set_aside_inside_the_window_it_kept),
        ("lists released windows set aside without writing a new one", rec_4_lists_released_windows_set_aside_without_a_new_list),
    ];
    for (name, sequence) in sequences {
        let sessions = scratch("invariant");
        for store in sequence(&sessions) {
            assert!(has_head(&store), "{name}: {} lost its drawing", store.display());
        }
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn captures_must_match_bound_keys_and_follow_moved_ids() {
    let sessions = scratch("swap");
    let (mut window, _) = RecoveryWindow::open(Scripted::open(&sessions, SessionLayout::WINDOWS, []), None).unwrap();
    let (a, b) = (allocated(&window, 1), allocated(&window, 2));
    window.checkpoint(vec![a.clone(), b.clone()], 1, false, vec![capture(&a), capture(&b)]).unwrap();
    let unbound = [a.clone(), SessionDrawing { id: 3, key: "unbound".into() }];
    assert!(window.checkpoint(unbound.to_vec(), 1, true, unbound.iter().map(capture).collect()).is_err(), "unbound keys are refused");
    assert_eq!(saved_list(&sessions, SessionLayout::WINDOWS, window.key()).drawings, [a.clone(), b.clone()], "nothing is staged under unbound keys");
    assert!(!saved_list(&sessions, SessionLayout::WINDOWS, window.key()).clean_exit);

    window.stores().transfer_binding(1, 99).unwrap();
    let _blank = allocated(&window, 1);
    window.checkpoint(vec![a.clone(), b.clone()], 1, false, vec![capture(&a), capture(&b)]).expect("queued checkpoint finds moved binding by key even after tab id reuse");
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_window_dropped_before_its_list_is_flushed_keeps_only_its_drawings_from_siblings() {
    let sessions = scratch("dropped-unflushed");
    let first = listed_store(&sessions, SessionLayout::GTK, "window", &[(1, "first")]).remove(0);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(&sessions, SessionLayout::GTK, [Fault::Unsynced, Fault::Refused]), None).unwrap();
    assert!(window.close("first").is_err());
    drop(window);
    let orphan = sessions.join("packed").join("orphan");
    torn(&orphan);
    let sibling = NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap();
    let lease = sibling.create("sibling").unwrap();
    assert_eq!(sibling.collect(&lease, &BTreeSet::new(), &AtomicBool::new(false)).unwrap(), 1, "siblings keep cleaning up");
    assert!(orphan.join(".retired").exists() && has_head(&first), "only the drawings the unconfirmed lists name are kept");
    assert_eq!(sibling.sweep_one(&lease, "first", &BTreeSet::new()).unwrap(), SweepOutcome::Kept);
    drop(lease);
    std::fs::remove_dir_all(sessions).unwrap();
}

fn a_withdrawal_superseded_by_a_retire_fails_the_close(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::GTK, "window", &[(1, "first")]);
    let storage = Scripted::open(sessions, SessionLayout::GTK, []);
    let parked = storage.parked.clone();
    let (mut window, _) = RecoveryWindow::open(storage, None).unwrap();
    *parked.lock().unwrap() = Some(Vec::new());
    window.stores().close_copy("first", CloseEnd::Unneeded).unwrap();
    assert!(window.close("first").is_err(), "a close while another mark is parked fails");
    drop(parked.lock().unwrap().take());
    drop(window);
    released_gtk_restart(sessions);
    protected
}

fn a_retire_between_the_rename_and_the_flush(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::WINDOWS, "window", &[(1, "gone")]);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(sessions, SessionLayout::WINDOWS, [Fault::RenameThenRetire("gone"), Fault::Refused]), None).unwrap();
    assert!(window.close("gone").is_err());
    drop(window);
    released_restart(sessions, SessionLayout::WINDOWS);
    protected
}

fn a_capture_of_a_listed_drawing_not_yet_restored(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::WINDOWS, "window", &[(7, "saved")]);
    let heads = |store: &Path| ["head.0", "head.1", "head.json"].map(|name| std::fs::read(store.join(name)).ok());
    let original = heads(&protected[0]);
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let RecoveryStep::Attempt(drawing) = window.next(&[]) else { panic!("the saved drawing is attempted") };
    let _ticket = window.begin(&drawing.key).unwrap();
    let taken = SessionDrawing { id: 1, key: "saved".into() };
    assert!(window.checkpoint(vec![taken.clone()], 1, true, vec![capture(&taken)]).is_err(), "a listed drawing is captured only once restored");
    assert_eq!(heads(&protected[0]), original, "the saved drawing keeps its own checkpoint");
    protected
}

fn a_sibling_opened_through_another_path_to_the_same_folder(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::GTK, "window", &[(1, "first")]);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(sessions, SessionLayout::GTK, [Fault::Unsynced, Fault::Refused]), None).unwrap();
    assert!(window.close("first").is_err(), "unconfirmed list replace reports error to caller");
    let alias = sessions.with_extension("alias");
    #[cfg(unix)]
    std::os::unix::fs::symlink(sessions, &alias).unwrap();
    let sibling = NativeSessionStorage::open(&alias, SessionLayout::GTK).unwrap();
    let lease = sibling.create("sibling").unwrap();
    assert_eq!(sibling.sweep_one(&lease, "first", &BTreeSet::new()).unwrap(), SweepOutcome::Kept, "the same folder under another path shares the unconfirmed list");
    drop((lease, sibling, window));
    std::fs::remove_file(alias).unwrap();
    protected
}

fn heads_of(store: &Path) -> [Option<Vec<u8>>; 3] { ["head.0", "head.1", "head.json"].map(|name| std::fs::read(store.join(name)).ok()) }

fn a_capture_under_a_foreign_key_behind_a_rival_lease(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::GTK, "other", &[(7, "foreign")]);
    let original = heads_of(&protected[0]);
    let rival = NativeSessionStorage::open(sessions, SessionLayout::GTK).unwrap();
    let held = rival.claim(&rival.scan().unwrap(), "other").unwrap().unwrap();
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(sessions, SessionLayout::GTK).unwrap(), None).unwrap();
    let foreign = SessionDrawing { id: 7, key: "foreign".into() };
    assert!(window.checkpoint(vec![foreign.clone()], 7, true, vec![capture(&foreign)]).is_err(), "a host key never names a store");
    assert_eq!(heads_of(&protected[0]), original, "the other window's drawing keeps its checkpoint");
    drop((window, held));
    protected
}

fn a_host_key_binds_no_store_in_a_leased_window(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::GTK, "other", &[(7, "foreign")]);
    let (window, _) = RecoveryWindow::open(NativeSessionStorage::open(sessions, SessionLayout::GTK).unwrap(), None).unwrap();
    assert!(window.stores().bind(7, Some("foreign")).is_err(), "bind never takes a host key");
    assert!(window.stores().adopt(7, "foreign").is_err(), "adopt never takes a host key");
    assert!(window.stores().bindings().is_empty());
    protected
}

fn rec_1_a_list_released_apple_set_aside_inside_the_window_it_kept(sessions: &Path) -> Vec<PathBuf> {
    let drawing = compat("1.1.0").join("drawing-a");
    let list = SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: "kept".into() }], 1, false).unwrap();
    place(sessions, SessionLayout::APPLE, "scene", &serde_json::to_vec(&list).unwrap(), &[("kept", &drawing), ("lost", &drawing)]);
    let folder = SessionLayout::APPLE.stores_path(&sessions.join("packed"), "scene");
    std::fs::write(folder.join("preserved-old"), b"{not json").unwrap();
    opened(&folder.join("kept"));
    torn(&folder.join("torn"));
    let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(sessions, SessionLayout::APPLE).unwrap(), None).unwrap();
    assert_eq!(window.key(), "scene");
    let [set_aside] = &opening.set_aside[..] else { panic!("the released list is reported, not {:?}", opening.set_aside) };
    assert_eq!(std::fs::read(&set_aside.path).unwrap(), b"{not json");
    window.close("kept").unwrap();
    assert!(folder.join("kept").join(".retired").exists(), "the window's own cleanup resumes");
    drop(window);
    let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(sessions, SessionLayout::APPLE).unwrap(), None).unwrap();
    assert_eq!(offered(&window), ["lost"], "the drawing the old list named is offered");
    let [set_aside] = &opening.set_aside[..] else { panic!("the released list is still reported") };
    window.discard_set_aside(&set_aside.path).unwrap();
    assert!(!set_aside.path.parent().unwrap().exists(), "Discard removes the list and the torn drawing");
    let lost = SessionLayout::APPLE.stores_path(&sessions.join("packed"), window.key()).join("lost");
    drop(window);
    released_restart(sessions, SessionLayout::APPLE);
    vec![lost]
}

fn rec_4_lists_released_windows_set_aside_without_a_new_list(sessions: &Path) -> Vec<PathBuf> {
    let drawing = compat("1.1.0").join("drawing-a");
    let mut protected = Vec::new();
    for (index, (layout, whole)) in [(SessionLayout::WINDOWS, false), (SessionLayout::ANDROID, false), (SessionLayout::APPLE, true)].into_iter().enumerate() {
        let root = sessions.join(index.to_string());
        let packed = root.join("packed");
        let folder = packed.join(if whole { "preserved-scene" } else { "window" });
        copy_tree(&drawing, &folder.join("lost"));
        torn(&folder.join("torn"));
        if whole { std::fs::write(folder.join(layout.manifest), serde_json::to_vec(&SessionManifest::default()).unwrap()).unwrap(); }
        else { std::fs::write(folder.join("preserved-old"), b"{not json").unwrap(); }
        let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&root, layout).unwrap(), None).unwrap();
        assert_eq!(offered(&window), ["lost"], "{layout:?} the drawing is offered");
        if whole {
            assert!(opening.set_aside.is_empty(), "{layout:?}");
        } else {
            let [set_aside] = &opening.set_aside[..] else { panic!("{layout:?} the released list is reported, not {:?}", opening.set_aside) };
            assert_eq!(std::fs::read(&set_aside.path).unwrap(), b"{not json");
            window.discard_set_aside(&set_aside.path).unwrap();
            assert!(!set_aside.path.parent().unwrap().exists(), "{layout:?} Discard removes the list and the torn drawing");
        }
        protected.push(layout.stores_path(&packed, window.key()).join("lost"));
        drop(window);
        released_restart(&root, layout);
    }
    protected
}

#[test]
fn rec_4_released_windows_set_aside_without_a_new_list_offer_their_drawings() {
    let sessions = scratch("rec-4");
    for store in rec_4_lists_released_windows_set_aside_without_a_new_list(&sessions) {
        assert!(has_head(&store), "{} lost its drawing", store.display());
    }
    std::fs::remove_dir_all(sessions).unwrap();
}

fn a_capture_under_an_orphan_key_in_its_own_window(sessions: &Path) -> Vec<PathBuf> {
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let orphan = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), window.key()).join("orphan");
    copy_tree(&compat("1.1.0").join("drawing-a"), &orphan);
    opened(&orphan);
    let original = heads_of(&orphan);
    let taken = SessionDrawing { id: 1, key: "orphan".into() };
    assert!(window.checkpoint(vec![taken.clone()], 1, true, vec![capture(&taken)]).is_err(), "a host key never names a store");
    assert_eq!(heads_of(&orphan), original, "the unlisted drawing keeps its checkpoint");
    drop(window);
    vec![orphan]
}

fn torn(store: &Path) {
    copy_tree(&compat("1.1.0").join("drawing-a"), store);
    opened(store);
    std::fs::remove_file(store.join("head.1")).unwrap();
    std::fs::remove_dir_all(store.join("generations")).unwrap();
    std::fs::create_dir(store.join("generations")).unwrap();
}

fn offered<S: SessionStorage + Send>(window: &RecoveryWindow<S>) -> Vec<String> where S::Lease: Send, S::ListGate: Send {
    match window.next(&[]) {
        RecoveryStep::Choose(choices) => choices.into_iter().map(|(drawing, _)| drawing.key).collect(),
        other => panic!("the drawings are offered, not {other:?}"),
    }
}

fn complete_stores_behind_a_corrupt_list_then_discard(sessions: &Path) -> Vec<PathBuf> {
    let drawing = compat("1.1.0").join("drawing-a");
    let mut protected = Vec::new();
    for (index, layout) in LAYOUTS.into_iter().enumerate() {
        let root = sessions.join(index.to_string());
        place(&root, layout, "broken", b"{not json", &[("one", &drawing), ("two", &drawing)]);
        let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&root, layout).unwrap(), None).unwrap();
        let [set_aside] = &opening.set_aside[..] else { panic!("{layout:?} reports the unreadable list") };
        window.discard_set_aside(&set_aside.path).unwrap();
        assert_eq!(offered(&window), ["one", "two"], "{layout:?}");
        let stores = layout.stores_path(&root.join("packed"), window.key());
        protected.extend([stores.join("one"), stores.join("two")]);
        drop(window);
        released_restart(&root, layout);
    }
    protected
}

#[test]
fn an_unreadable_list_offers_its_drawings_and_discard_removes_only_the_list_and_torn_stores() {
    let drawing = compat("1.1.0").join("drawing-a");
    for layout in LAYOUTS {
        let sessions = scratch("rebuild");
        let packed = sessions.join("packed");
        place(&sessions, layout, "broken", b"{not json", &[("one", &drawing), ("two", &drawing)]);
        let window_stores = layout.stores_path(&packed, "broken");
        torn(&window_stores.join("torn"));
        copy_tree(&drawing, &window_stores.join("leaving"));
        retiring(&window_stores.join("leaving"));
        copy_tree(&drawing, &window_stores.join("corrupt"));
        std::fs::write(window_stores.join("corrupt").join("head.1"), b"not a head").unwrap();
        retiring(&window_stores.join("corrupt"));
        copy_tree(&drawing, &window_stores.join("not.a.key"));
        let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert_eq!(offered(&window), ["leaving", "one", "two"], "{layout:?} every readable drawing is offered, noted or not");
        let [set_aside] = &opening.set_aside[..] else { panic!("{layout:?} reports the unreadable list") };
        let aside = set_aside.path.parent().unwrap().to_path_buf();
        window.discard_set_aside(&set_aside.path).unwrap();
        assert!(!set_aside.path.exists(), "{layout:?}");
        if layout.per_window {
            assert!(!aside.join("torn").exists() && !aside.join("corrupt").exists(), "{layout:?} Discard removes torn and corrupt noted drawings");
            assert!(has_head(&aside.join("not.a.key")), "{layout:?} Discard keeps a complete drawing it could not offer");
        }
        for key in ["leaving", "one", "two"] { window.choose(key, RestoreChoice::Later).unwrap(); }
        let stores = layout.stores_path(&packed, window.key());
        drop(window);
        let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert!(opening.set_aside.is_empty(), "{layout:?}");
        assert_eq!(offered(&window), ["leaving", "one", "two"], "{layout:?} drawings left for later are offered again");
        assert!(has_head(&stores.join("one")) && has_head(&stores.join("two")) && has_head(&stores.join("leaving")), "{layout:?}");
        if !layout.per_window {
            window.checkpoint(Vec::new(), 0, false, Vec::new()).unwrap();
            assert!(["torn", "corrupt"].iter().all(|store| window_stores.join(store).join(".retired").exists()), "collection resumes on first checkpoint once the list is discarded");
        }
        drop(window);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_list_set_aside_by_released_gtk_offers_only_unlisted_drawings_until_discarded() {
    let sessions = scratch("released-aside");
    let packed = sessions.join("packed");
    listed_store(&sessions, SessionLayout::GTK, "other", &[(7, "foreign")]);
    std::fs::remove_file(packed.join("foreign").join(".retiring")).unwrap();
    std::fs::write(packed.join("preserved-released"), b"{not json").unwrap();
    for store in ["lost", "away"] { copy_tree(&compat("1.1.0").join("drawing-a"), &packed.join(store)); }
    put_away(&sessions, serde_json::json!([put_away_entry(SessionLayout::GTK, "other", "away")]));
    torn(&packed.join("torn"));
    let rival = NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap();
    let held = rival.claim(&rival.scan().unwrap(), "other").unwrap().unwrap();
    let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap(), None).unwrap();
    assert_eq!(offered(&window), ["lost"], "a drawing another list names is never offered here");
    let [set_aside] = &opening.set_aside[..] else { panic!("the released set-aside list is reported") };
    assert_eq!(set_aside.path, packed.join("preserved-released"));
    assert!(!packed.join("torn").join(".retired").exists(), "collection waits while the list is set aside");
    window.discard_set_aside(&set_aside.path).unwrap();
    drop((window, held));
    retiring(&packed.join("away"));
    let (mut _window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap(), None).unwrap();
    assert!(opening.set_aside.is_empty());
    _window.checkpoint(Vec::new(), 0, false, Vec::new()).unwrap();
    assert!(packed.join("torn").join(".retired").exists(), "collection resumes on first checkpoint");
    assert!(["lost", "foreign", "away"].iter().all(|store| has_head(&packed.join(store))));
    drop(_window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_list_found_unreadable_while_publishing_offers_the_drawings_it_no_longer_names() {
    let drawing = compat("1.1.0").join("drawing-a");
    for layout in [SessionLayout::GTK, SessionLayout::WINDOWS] {
        let sessions = scratch("publish-aside");
        let both = SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: "kept".into() }, SessionDrawing { id: 2, key: "named".into() }], 1, false).unwrap();
        place(&sessions, layout, "window", &serde_json::to_vec(&both).unwrap(), &[("kept", &drawing), ("named", &drawing)]);
        let storage = NativeSessionStorage::open(&sessions, layout).unwrap();
        let lease = storage.claim(&storage.scan().unwrap(), "window").unwrap().unwrap();
        std::fs::write(layout.manifest_path(storage.packed(), "window"), b"{not json").unwrap();
        let named = SessionManifest::default().reconcile(vec![SessionDrawing { id: 2, key: "named".into() }], 2, false).unwrap();
        assert!(storage.publish(&lease, &named).is_err(), "{layout:?}");
        storage.publish(&lease, &named).unwrap();
        let scan = storage.scan().unwrap();
        let offers = storage.windows(&scan).unwrap().into_iter().filter(|key| key != "window")
            .map(|key| SessionManifest::read(&layout.manifest_path(storage.packed(), &key)).unwrap().unwrap()).collect::<Vec<_>>();
        let [offer] = &offers[..] else { panic!("{layout:?} one offer list, not {offers:?}") };
        assert_eq!(offer.drawings, [SessionDrawing { id: 1, key: "kept".into() }], "{layout:?}");
        assert_eq!(offer.blocked, [1], "{layout:?} the drawing waits for the person's choice");
        drop((scan, lease, storage));
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn rec_1_released_apple_offers_the_drawings_behind_a_list_it_set_aside_in_its_window() {
    let sessions = scratch("rec-1");
    for store in rec_1_a_list_released_apple_set_aside_inside_the_window_it_kept(&sessions) {
        assert!(has_head(&store), "{} lost its drawing", store.display());
    }
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn rec_2_a_restore_cause_is_kept_for_the_next_start_and_cleared_only_by_an_accepted_restore() {
    let sessions = scratch("causes");
    place(&sessions, SessionLayout::WINDOWS, "window", &released(), &[("drawing-a", &compat("1.1.0").join("drawing-a"))]);
    let store = sessions.join("packed").join("window").join("drawing-a");
    let cause = || layer_core::package::session_store::restore_error(&store).unwrap();
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let (ticket, _) = attempt(&mut window, &[]);
    window.end(&ticket, Err("The drawing could not be decoded".into())).unwrap();
    assert_eq!(cause().as_deref(), Some("The drawing could not be decoded"));
    drop(window);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(&sessions, SessionLayout::WINDOWS, [Fault::Pass, Fault::Refused]), None).unwrap();
    let (ticket, restored) = attempt(&mut window, &[]);
    restored.unwrap();
    window.end(&ticket, Ok(5)).unwrap();
    assert!(!window.take_warnings().is_empty(), "a refused end records a warning");
    assert_eq!(cause(), None, "an accepted restore clears the saved cause even when W is refused");
    assert_eq!(listed(&window), ["drawing-a"]);
    assert!(window.end(&ticket, Ok(5)).is_err(), "its ticket is used up");
    window.checkpoint(vec![SessionDrawing { id: 5, key: "drawing-a".into() }], 5, false, Vec::new()).unwrap();
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn rec_2_a_window_without_drawings_is_reused_instead_of_creating_another() {
    for layout in LAYOUTS {
        let sessions = scratch("reuse");
        place(&sessions, layout, "empty", &serde_json::to_vec(&SessionManifest::default()).unwrap(), &[]);
        let (window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert_eq!(window.key(), "empty", "{layout:?}");
        let storage = NativeSessionStorage::open(&sessions, layout).unwrap();
        assert_eq!(storage.windows(&storage.scan().unwrap()).unwrap(), ["empty"], "{layout:?} no other window is left behind");
        drop((window, storage));
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn rec_5_the_recovery_seam_restores_a_released_drawing_through_its_async_contract() {
    let sessions = scratch("rec-5");
    place(&sessions, SessionLayout::WINDOWS, "window", &released(), &[("drawing-a", &compat("1.1.0").join("drawing-a"))]);
    let (mut session, opening) = pollster::block_on(crate::recovery::open(&sessions, SessionLayout::WINDOWS)).unwrap().unwrap();
    assert!(opening.set_aside.is_empty() && opening.unreadable.is_empty());
    let RecoveryStep::Attempt(drawing) = session.next(&[]) else { panic!("the released drawing is attempted") };
    let ticket = pollster::block_on(session.begin(&drawing.key)).unwrap();
    let restored = pollster::block_on(session.restore(&ticket)).unwrap().unwrap();
    assert_eq!(restored.drawing.key, "drawing-a");
    pollster::block_on(session.end(&ticket, Ok(1))).unwrap();
    assert_eq!(session.next(&["drawing-a"]), RecoveryStep::Done);
    drop(session);
    std::fs::remove_dir_all(sessions).unwrap();
}

fn put_away(sessions: &Path, entries: serde_json::Value) {
    let list = MetadataStore::new(Arc::new(NativeTransport::new(sessions.join(AWAY_FOLDER))), 1 << 20);
    pollster::block_on(list.publish(&serde_json::to_vec(&serde_json::json!({ "entries": entries })).unwrap())).unwrap();
}

fn put_away_entry(layout: SessionLayout, home: &str, key: &str) -> serde_json::Value {
    serde_json::json!({ "id": PortableId::random(), "store": { "window": layout.per_window.then_some(home), "key": key }, "state": "unsaved" })
}

#[test]
fn a_put_away_drawing_in_a_home_nobody_claimed_is_never_moved_offered_or_retired() {
    let drawing = compat("1.1.0").join("drawing-a");
    for layout in LAYOUTS {
        for listed in [false, true] {
            let sessions = scratch("put-away");
            let packed = sessions.join("packed");
            let home = layout.stores_path(&packed, "home");
            place(&sessions, layout, "home", b"{not json", &[("away", &drawing), ("lost", &drawing)]);
            if !listed { std::fs::rename(layout.manifest_path(&packed, "home"), home.join("preserved-old")).unwrap(); }
            put_away(&sessions, serde_json::json!([put_away_entry(layout, "home", "away")]));
            std::fs::write(sessions.join(AWAY_FOLDER).join("head.1"), b"").unwrap();
            let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
            assert_eq!(offered(&window), ["lost"], "{layout:?} listed {listed}: only the other drawing is offered");
            assert!(has_head(&home.join("away")), "{layout:?} listed {listed}: the drawing stays in its home");
            window.discard_set_aside(&opening.set_aside[0].path).unwrap();
            drop(window);
            retiring(&home.join("away"));
            let storage = NativeSessionStorage::open(&sessions, layout).unwrap();
            let lease = storage.create("home").unwrap();
            storage.collect(&lease, &BTreeSet::new(), &AtomicBool::new(false)).unwrap();
            assert_eq!(storage.sweep_one(&lease, "away", &BTreeSet::new()).unwrap(), SweepOutcome::Kept, "{layout:?} listed {listed}: sweep asks the list");
            assert!(has_head(&home.join("away")), "{layout:?} listed {listed}: collection keeps the drawing");
            drop(lease);
            std::fs::remove_dir_all(sessions).unwrap();
        }
    }
}

#[test]
fn a_put_away_drawing_stays_when_a_list_released_hosts_set_aside_leaves_its_window() {
    let drawing = compat("1.1.0").join("drawing-a");
    for layout in [SessionLayout::WINDOWS, SessionLayout::APPLE, SessionLayout::ANDROID] {
        let sessions = scratch("put-away-aside");
        let home = layout.stores_path(&sessions.join("packed"), "home");
        place(&sessions, layout, "home", &released(), &[("drawing-a", &drawing), ("away", &drawing), ("lost", &drawing)]);
        std::fs::write(home.join("preserved-old"), b"{not json").unwrap();
        put_away(&sessions, serde_json::json!([put_away_entry(layout, "home", "away")]));
        let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert_eq!((window.key(), opening.set_aside.len()), ("home", 1), "{layout:?}");
        assert!(has_head(&home.join("drawing-a")) && has_head(&home.join("away")) && !home.join("lost").exists(), "{layout:?}");
        drop(window);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_put_away_drawing_protects_only_its_own_home_from_an_equal_key() {
    let drawing = compat("1.1.0").join("drawing-a");
    for layout in [SessionLayout::WINDOWS, SessionLayout::APPLE, SessionLayout::ANDROID] {
        let sessions = scratch("put-away-equal");
        let packed = sessions.join("packed");
        place(&sessions, layout, "first", &serde_json::to_vec(&SessionManifest::default()).unwrap(), &[("same", &drawing)]);
        let second = listed_store(&sessions, layout, "second", &[(1, "same")]).remove(0);
        let first = layout.stores_path(&packed, "first").join("same");
        retiring(&first);
        put_away(&sessions, serde_json::json!([put_away_entry(layout, "first", "same")]));
        let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert_eq!(window.key(), "second", "{layout:?}");
        window.close("same").unwrap();
        assert!(second.join(".retired").exists(), "{layout:?} the window's own drawing is retired as before");
        drop(window);
        let storage = NativeSessionStorage::open(&sessions, layout).unwrap();
        let lease = storage.claim(&storage.scan().unwrap(), "first").unwrap().unwrap();
        assert_eq!(storage.collect(&lease, &BTreeSet::new(), &AtomicBool::new(false)).unwrap(), 0, "{layout:?}");
        assert_eq!(storage.sweep_one(&lease, "same", &BTreeSet::new()).unwrap(), SweepOutcome::Kept, "{layout:?}");
        assert!(has_head(&first), "{layout:?} an empty window keeps the drawing put away in it");
        drop(lease);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

fn contents(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
        if entry.is_dir() { files.extend(contents(&entry)); } else { let bytes = std::fs::read(&entry).unwrap(); files.insert(entry, bytes); }
    }
    files
}

#[test]
fn an_unreadable_put_away_list_stops_every_cleanup_and_is_never_reset() {
    let drawing = compat("1.1.0").join("drawing-a");
    type Damage = (&'static str, fn(&Path));
    let damages: [Damage; 3] = [
        ("two damaged heads", |away| for head in ["head.0", "head.1"] { std::fs::write(away.join(head), vec![0; 2048]).unwrap() }),
        ("a damaged index", |away| for index in contents(&away.join("generations")).into_keys() { std::fs::write(index, b"{}").unwrap() }),
        ("an entry without an address", |away| { std::fs::remove_dir_all(away).unwrap(); put_away(away.parent().unwrap(), serde_json::json!([{ "state": "unsaved" }])) }),
    ];
    for layout in LAYOUTS {
        for (name, damage) in damages {
            let case = format!("{layout:?} {name}");
            let sessions = scratch("put-away-damaged");
            let away = sessions.join(AWAY_FOLDER);
            let home = layout.stores_path(&sessions.join("packed"), "home");
            place(&sessions, layout, "home", b"{not json", &[("away", &drawing), ("lost", &drawing)]);
            for entries in [serde_json::json!([]), serde_json::json!([put_away_entry(layout, "home", "away")])] { put_away(&sessions, entries); }
            damage(&away);
            let damaged = contents(&away);
            let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
            assert_eq!(window.next(&[]), RecoveryStep::Done, "{case}: nothing is offered");
            assert_eq!(opening.unreadable.len(), usize::from(layout.per_window), "{case}: the window whose drawings can't be sorted out is reported and left alone");
            let stores = layout.stores_path(&sessions.join("packed"), window.key());
            let fresh = allocated(&window, 1);
            window.checkpoint(vec![fresh.clone()], 1, true, vec![capture(&fresh)]).unwrap();
            assert!(has_head(&stores.join(&fresh.key)), "{case}: painting is still saved");
            window.close(&fresh.key).unwrap();
            assert!(has_head(&stores.join(&fresh.key)), "{case}: a closed drawing is not retired either");
            drop(window);
            retiring(&home.join("away"));
            let storage = NativeSessionStorage::open(&sessions, layout).unwrap();
            let lease = storage.create("home").unwrap();
            assert!(storage.collect(&lease, &BTreeSet::new(), &AtomicBool::new(false)).is_err(), "{case}");
            assert!(storage.sweep_one(&lease, "away", &BTreeSet::new()).is_err(), "{case}");
            assert!(has_head(&home.join("away")) && has_head(&home.join("lost")), "{case}: both drawings stay");
            assert_eq!(contents(&away), damaged, "{case}");
            drop(lease);
            std::fs::remove_dir_all(sessions).unwrap();
        }
    }
}

#[test]
fn a_session_without_put_away_drawings_never_creates_their_list() {
    for layout in LAYOUTS {
        let sessions = scratch("put-away-absent");
        let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        let drawing = allocated(&window, 1);
        window.checkpoint(vec![drawing.clone()], 1, false, vec![capture(&drawing)]).unwrap();
        window.close(&drawing.key).unwrap();
        assert!(window.take_warnings().is_empty() && !sessions.join(AWAY_FOLDER).exists(), "{layout:?}");
        drop(window);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

struct TabFolder { folder: NativeTransport, _lock: OwnerLock }

impl FileTransport for TabFolder {
    fn storage_facts(&self) -> FileFuture<'_, StorageFacts> { self.folder.storage_facts() }
    fn open<'a>(&'a self, name: &'a str, access: FileAccess) -> FileFuture<'a, Arc<dyn StoreFile>> { self.folder.open(name, access) }
    fn list<'a>(&'a self, directory: &'a str) -> FileFuture<'a, Vec<DirectoryEntry>> { self.folder.list(directory) }
    fn remove<'a>(&'a self, name: &'a str) -> FileFuture<'a, Removal> { self.folder.remove(name) }
}

#[test]
fn web_collection_keeps_put_away_drawings_and_waits_for_every_other_tab() {
    let root = scratch("put-away-web");
    let drawings = root.join("drawings");
    let locks = scratch("put-away-web-locks");
    for store in ["away", "open", "closed"] {
        copy_tree(&compat("1.1.0").join("drawing-a"), &drawings.join(store));
        retiring(&drawings.join(store));
    }
    for entries in [serde_json::json!([]), serde_json::json!([put_away_entry(SessionLayout::GTK, "one", "away")])] { put_away(&root, entries); }
    let claim = async |name: &str| Ok(OwnerLock::claim(&locks.join(name.replace('/', "-")))?
        .map(|lock| Arc::new(TabFolder { folder: NativeTransport::new(root.join(name)), _lock: lock }) as Arc<dyn FileTransport>));
    let names = |windows: &[&str]| pollster::block_on(saved_names(async || Ok(windows.iter().map(|key| (*key).to_owned()).collect()), claim));
    let list = SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: "open".into() }], 1, false).unwrap();
    let one = pollster::block_on(claim("windows/one")).unwrap().unwrap();
    pollster::block_on(list.publish_index(&MetadataStore::new(one.clone(), 1 << 20))).unwrap();
    assert!(names(&["one", "two"]).is_err(), "the other tab's window can't be read while it is open");
    drop(one);
    let elsewhere = pollster::block_on(claim(AWAY_FOLDER)).unwrap().unwrap();
    assert!(names(&["one", "two"]).is_err(), "the other tab is changing the list");
    drop(elsewhere);
    let (held, named) = names(&["one", "two"]).unwrap();
    assert!(pollster::block_on(claim(AWAY_FOLDER)).unwrap().is_none(), "no tab changes the list until the collection ends");
    assert_eq!(sweep_dir_for_test(&drawings, &named), 1);
    drop(held);
    assert!(has_head(&drawings.join("away")) && has_head(&drawings.join("open")) && !has_head(&drawings.join("closed")));
    for head in ["head.0", "head.1"] { std::fs::write(root.join(AWAY_FOLDER).join(head), vec![0; 2048]).unwrap(); }
    assert!(names(&["one", "two"]).is_err());
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(locks).unwrap();
}

#[test]
fn a_released_window_naming_a_drawing_like_the_folder_leaves_the_put_away_list_in_place() {
    let sessions = scratch("put-away-import");
    let named = AWAY_FOLDER.trim_start_matches('.');
    let list = SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: named.into() }], 1, false).unwrap();
    std::fs::write(sessions.join("released.json"), serde_json::to_vec(&list).unwrap()).unwrap();
    put_away(&sessions, serde_json::json!([put_away_entry(SessionLayout::GTK, "other", "kept")]));
    let before = contents(&sessions.join(AWAY_FOLDER));
    NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap();
    assert!(sessions.join("packed").join("released.json").exists());
    assert!(sessions.join(AWAY_FOLDER).exists() && contents(&sessions.join(AWAY_FOLDER)) == before);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_window_with_its_own_folder_scans_and_saves_while_another_process_holds_the_cleanup_lock() {
    for layout in [SessionLayout::WINDOWS, SessionLayout::APPLE, SessionLayout::ANDROID] {
        let sessions = scratch("put-away-gate");
        let storage = NativeSessionStorage::open(&sessions, layout).unwrap();
        let lease = storage.create("own").unwrap();
        let held = OwnerLock::claim(&storage.packed().join(".gc.lock")).unwrap().unwrap();
        let finished = std::thread::scope(|scope| {
            let (done, finished) = mpsc::channel();
            let (storage, lease) = (&storage, &lease);
            scope.spawn(move || {
                storage.scan().unwrap();
                storage.publish(lease, &SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: "drawing".into() }], 1, false).unwrap()).unwrap();
                let _ = done.send(());
            });
            let finished = finished.recv_timeout(Duration::from_secs(10)).is_ok();
            drop(held);
            finished
        });
        assert!(finished, "{layout:?}");
        drop((lease, storage));
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_drawing_its_window_still_lists_survives_a_failed_close_and_the_sweep_of_the_next_one() {
    let root = scratch("put-away-web-close");
    let drawings = root.join("drawings");
    for store in ["failed", "closed"] { copy_tree(&compat("1.1.0").join("drawing-a"), &drawings.join(store)); }
    let claim = async |name: &str| Ok(Some(Arc::new(NativeTransport::new(root.join(name))) as Arc<dyn FileTransport>));
    let window = MetadataStore::new(pollster::block_on(claim("windows/one")).unwrap().unwrap(), 1 << 20);
    let both = SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: "failed".into() }, SessionDrawing { id: 2, key: "closed".into() }], 1, false).unwrap();
    pollster::block_on(both.publish_index(&window)).unwrap();
    let sweep = || {
        let (_held, named) = pollster::block_on(saved_names(async || Ok(vec!["one".to_owned()]), claim)).unwrap();
        sweep_dir_for_test(&drawings, &named)
    };
    retiring(&drawings.join("failed"));
    assert_eq!(sweep(), 0, "its window could not be saved without it");
    retiring(&drawings.join("closed"));
    pollster::block_on(both.remove(2).unwrap().publish_index(&window)).unwrap();
    assert_eq!(sweep(), 1);
    assert!(has_head(&drawings.join("failed")) && !has_head(&drawings.join("closed")));
    let mut store = pollster::block_on(SessionStore::open(&drawings.join("failed"))).unwrap();
    assert!(pollster::block_on(store.load(ProjectLimits::default(), &AtomicBool::new(false))).unwrap().is_some(), "a marked drawing still opens");
    let saved = store.generation();
    let drawing = SessionDrawing { id: 1, key: "failed".into() };
    pollster::block_on(capture(&drawing).capture.checkpoint(&mut store, &AtomicBool::new(false))).unwrap();
    assert_ne!(store.generation(), saved, "and still saves");
    pollster::block_on(store.withdraw_retirement()).unwrap();
    assert!(!drawings.join("failed/.retiring").exists(), "a drawing that was opened again is no longer meant to go");
    drop(store);
    assert_eq!(sweep(), 0);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_set_aside_web_window_list_stops_the_sweep_that_would_delete_its_drawings() {
    let root = scratch("set-aside-web");
    let drawings = root.join("drawings");
    copy_tree(&compat("1.1.0").join("drawing-a"), &drawings.join("named"));
    retiring(&drawings.join("named"));
    let claim = async |name: &str| Ok(Some(Arc::new(NativeTransport::new(root.join(name))) as Arc<dyn FileTransport>));
    let window = MetadataStore::new(pollster::block_on(claim("windows/one")).unwrap().unwrap(), 1 << 20);
    let list = SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: "named".into() }], 1, false).unwrap();
    pollster::block_on(list.publish_index(&window)).unwrap();
    for generation in std::fs::read_dir(root.join("windows/one/generations")).unwrap() { std::fs::write(generation.unwrap().path(), b"damaged").unwrap(); }
    let sweep = || {
        let (_held, named) = pollster::block_on(saved_names(async || Ok(vec!["one".to_owned()]), claim))?;
        Ok::<_, String>(sweep_dir_for_test(&drawings, &named))
    };
    assert!(sweep().is_err());
    pollster::block_on(window.set_aside()).unwrap();
    assert!(sweep().is_err(), "nobody knows any more which drawings the list named");
    assert!(has_head(&drawings.join("named")));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn closing_and_discarding_work_below_storage_headroom() {
    use layer_core::package::{session_store::{CompactionActivity, StoreOpener}, storage_budget::StorageBudget, store_io::NativeTransport};
    use std::sync::atomic::AtomicU64;

    struct LowSpaceDisk { inner: NativeTransport, available: Arc<AtomicU64>, scope: String }
    impl FileTransport for LowSpaceDisk {
        fn storage_facts(&self) -> FileFuture<'_, StorageFacts> {
            Box::pin(async {
                Ok(StorageFacts { scope: self.scope.clone(), available_bytes: Some(self.available.load(Ordering::SeqCst)), epoch: StorageBudget::process().sample_epoch() })
            })
        }
        fn open<'a>(&'a self, name: &'a str, access: FileAccess) -> FileFuture<'a, Arc<dyn StoreFile>> { self.inner.open(name, access) }
        fn list<'a>(&'a self, name: &'a str) -> FileFuture<'a, Vec<DirectoryEntry>> { self.inner.list(name) }
        fn remove<'a>(&'a self, name: &'a str) -> FileFuture<'a, Removal> { self.inner.remove(name) }
    }
    struct LowSpaceOpener(Arc<AtomicU64>);
    impl StoreOpener for LowSpaceOpener {
        fn storage_facts<'a>(&'a self, path: &'a Path) -> FileFuture<'a, StorageFacts> {
            Box::pin(async move {
                Ok(StorageFacts { scope: path.parent().unwrap().display().to_string(), available_bytes: Some(self.0.load(Ordering::SeqCst)), epoch: StorageBudget::process().sample_epoch() })
            })
        }
        fn open<'a>(&'a self, path: &'a Path, _retirement: bool) -> FileFuture<'a, Option<SessionStore>> {
            Box::pin(async move {
                create_directory(path)?;
                let path = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
                for sub in ["resources", "generations", "packs"] { create_directory(&path.join(sub))?; }
                let Some(lock) = OwnerLock::claim(&path.join(".lock"))? else { return Ok(None); };
                let disk = LowSpaceDisk { inner: NativeTransport::new(path.clone()), available: self.0.clone(), scope: path.parent().unwrap().display().to_string() };
                SessionStore::open_transport(path, Arc::new(disk), Arc::new(lock), layer_core::tile_io::ReadCache::process()).await.map(Some)
            })
        }
    }
    struct LowSpaceStorage { inner: NativeSessionStorage<OwnerLock>, available: Arc<AtomicU64> }
    impl SessionStorage for LowSpaceStorage {
        type Lease = NativeLease<OwnerLock>;
        type Scan = NativeScan;
        type ListGate = Option<OwnerLock>;
        fn scan(&self) -> Result<Self::Scan, String> { self.inner.scan() }
        fn windows(&self, scan: &Self::Scan) -> Result<Vec<String>, String> { self.inner.windows(scan) }
        fn claim(&self, scan: &Self::Scan, key: &str) -> Result<Option<Self::Lease>, String> { self.inner.claim(scan, key) }
        fn create(&self, key: &str) -> Result<Self::Lease, String> { self.inner.create(key) }
        fn key<'a>(&self, lease: &'a Self::Lease) -> &'a str { self.inner.key(lease) }
        fn location(&self, key: &str) -> PathBuf { self.inner.location(key) }
        fn skipped_at_import(&self) -> Vec<Notice> { self.inner.skipped_at_import() }
        fn set_aside_lists(&self) -> Vec<Notice> { self.inner.set_aside_lists() }
        fn discard_set_aside(&self, list: &Path) -> Result<(), String> { self.inner.discard_set_aside(list) }
        fn read_claimed(&self, lease: &Self::Lease) -> Result<ClaimedManifest, String> { self.inner.read_claimed(lease) }
        fn publish(&self, lease: &Self::Lease, manifest: &SessionManifest) -> Result<(), AtomicReplaceError> { self.inner.publish(lease, manifest) }
        fn stores(&self, lease: &Self::Lease) -> Result<SessionStores, String> {
            let stores = SessionStores::with_opener(
                lease.0.stores.clone(),
                Arc::new(LowSpaceOpener(self.available.clone())),
                Arc::new(|work| { std::thread::spawn(move || work.run()); }),
                Arc::new(|| {}),
                || 0,
                CompactionActivity::default(),
            );
            stores.holding(lease.0.clone())
        }
        fn unlisted_heads(&self, lease: &Self::Lease, skip: &BTreeSet<String>) -> Result<Vec<(String, StoreHint)>, String> { self.inner.unlisted_heads(lease, skip) }
        fn claim_for_sweep(&self, lease: &Self::Lease, key: &str) -> Result<SweepClaim, String> { self.inner.claim_for_sweep(lease, key) }
        fn acquire_list_gate(&self, lease: &Self::Lease) -> Result<Option<Self::ListGate>, String> { self.inner.acquire_list_gate(lease) }
        fn confirmed_list_names(&self, lease: &Self::Lease, gate: &Self::ListGate, strict: bool) -> Result<ListCheck, String> {
            self.inner.confirmed_list_names(lease, gate, strict)
        }
        fn restore_cause(&self, lease: &Self::Lease, drawing: &str) -> Result<Option<String>, String> { self.inner.restore_cause(lease, drawing) }
        fn record_restore_cause(&self, lease: &Self::Lease, drawing: &str, cause: Option<&str>) -> Result<(), String> { self.inner.record_restore_cause(lease, drawing, cause) }
    }

    let sessions = scratch("low-space-close");
    let available = Arc::new(AtomicU64::new(1 << 30));
    let storage = LowSpaceStorage { inner: NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap(), available: available.clone() };
    let (mut window, _) = RecoveryWindow::open(storage, None).unwrap();
    let d1 = allocated(&window, 1);
    let d2 = allocated(&window, 2);
    window.checkpoint(vec![d1.clone(), d2.clone()], d1.id, false, vec![capture(&d1), capture(&d2)]).unwrap();
    let packed = sessions.join("packed");
    let d2_dir = packed.join(&d2.key);
    for entry in std::fs::read_dir(d2_dir.join("generations")).unwrap() {
        std::fs::write(entry.unwrap().path(), b"damaged generation").unwrap();
    }
    let key = window.key().to_owned();
    drop(window);

    available.store(4096, Ordering::SeqCst);
    let storage = LowSpaceStorage { inner: NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap(), available: available.clone() };
    let (mut window, _) = RecoveryWindow::open(storage, None).unwrap();
    assert_eq!(window.key(), key);
    let (t1, r1) = attempt(&mut window, &[]);
    r1.unwrap();
    window.end(&t1, Ok(1)).unwrap();
    let (t2, r2) = attempt(&mut window, &[&d1.key]);
    let err = r2.err().expect("damaged generation fails restore");
    window.end(&t2, Err(err)).unwrap();

    window.close(&d1.key).expect("close must succeed below storage headroom");
    assert!(!listed(&window).contains(&d1.key), "W drops closed drawing");
    assert!(packed.join(&d1.key).join(".retired").exists(), "sweep deletes closed copy");

    window.choose(&d2.key, RestoreChoice::Discard).expect("Discard must succeed below storage headroom");
    assert!(listed(&window).is_empty(), "W drops discarded drawing");
    assert!(d2_dir.join(".retired").exists(), "sweep deletes discarded copy");
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn closed_marked_copy_is_not_offered_behind_a_set_aside_list_and_sweeps_after_discard() {
    let sessions = scratch("marked-behind-aside");
    let packed = sessions.join("packed");
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap(), None).unwrap();
    let d1 = allocated(&window, 1);
    window.checkpoint(vec![d1.clone()], d1.id, false, vec![capture(&d1)]).unwrap();
    std::fs::write(packed.join("broken.json"), b"{not json").unwrap();
    window.close(&d1.key).unwrap();
    assert!(has_head(&packed.join(&d1.key)), "set-aside/damaged list blocks sweep");
    drop(window);

    for attempt_no in 1..=2 {
        let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap(), None).unwrap();
        assert_eq!(opening.set_aside.len(), 1, "start {attempt_no} reports damaged list");
        assert_eq!(window.next(&[]), RecoveryStep::Done, "start {attempt_no} must not offer copy marked Unneeded");
        assert!(has_head(&packed.join(&d1.key)), "start {attempt_no} keeps marked copy while set-aside exists");
        if attempt_no == 2 {
            window.discard_set_aside(&opening.set_aside[0].path).unwrap();
        }
        drop(window);
    }

    let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap(), None).unwrap();
    assert!(opening.set_aside.is_empty());
    assert_eq!(window.next(&[]), RecoveryStep::Done);
    window.checkpoint(Vec::new(), 0, false, Vec::new()).unwrap();
    assert!(packed.join(&d1.key).join(".retired").exists(), "marked copy is swept on first checkpoint once set-aside list is discarded");
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn discard_set_aside_keeps_copies_while_another_set_aside_list_remains_in_folder() {
    let sessions = scratch("two-set-aside-lists");
    let drawing = compat("1.1.0").join("drawing-a");
    place(&sessions, SessionLayout::WINDOWS, "broken", b"{not json", &[("one", &drawing)]);
    let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let [first] = &opening.set_aside[..] else { panic!("expected one set-aside list") };
    let aside = first.path.parent().unwrap().to_path_buf();
    torn(&aside.join("torn"));
    let second = aside.join("preserved-second.json");
    std::fs::write(&second, b"{also broken").unwrap();
    window.discard_set_aside(&first.path).unwrap();
    assert!(!first.path.exists());
    assert!(second.exists());
    assert!(aside.join("torn").exists(), "copies stay until the last set-aside list in the folder is removed");
    window.discard_set_aside(&second).unwrap();
    assert!(!second.exists() && !aside.exists(), "folder and torn copy are removed once the last list is discarded");
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn oversized_legacy_head_beside_good_copies_offers_neighbors_and_discard_works() {
    let drawing = compat("1.1.0").join("drawing-a");
    for layout in LAYOUTS {
        let sessions = scratch("oversized-head");
        let packed = sessions.join("packed");
        place(&sessions, layout, "broken", b"{not json", &[("one", &drawing), ("two", &drawing)]);
        let stores = layout.stores_path(&packed, "broken");
        let oversized = stores.join("oversized");
        std::fs::create_dir_all(oversized.join("generations")).unwrap();
        std::fs::create_dir_all(oversized.join("resources")).unwrap();
        std::fs::write(oversized.join(".lock"), b"").unwrap();
        std::fs::write(oversized.join("head.json"), vec![b'x'; 1025]).unwrap();

        let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        let shown = offered(&window);
        assert!(shown.contains(&"one".to_owned()) && shown.contains(&"two".to_owned()), "{layout:?}: both good copies offered, got {shown:?}");
        assert!(shown.contains(&"oversized".to_owned()), "{layout:?}: oversized corrupt copy offered, got {shown:?}");
        let [set_aside] = &opening.set_aside[..] else { panic!("{layout:?}: expected set-aside list") };
        window.choose("one", RestoreChoice::Later).unwrap();
        window.choose("two", RestoreChoice::Later).unwrap();
        window.choose("oversized", RestoreChoice::Discard).expect("Discard of listed drawing with oversized head.json must succeed");
        window.discard_set_aside(&set_aside.path).unwrap();
        let win_stores = layout.stores_path(&packed, window.key());
        drop(window);

        let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert!(opening.set_aside.is_empty(), "{layout:?}");
        assert_eq!(offered(&window), ["one", "two"], "{layout:?}: neither good copy lost after Discard and restart");
        assert!(has_head(&win_stores.join("one")) && has_head(&win_stores.join("two")), "{layout:?}");
        let fresh = allocated(&window, 9);
        window.checkpoint(vec![fresh.clone()], 9, false, vec![capture(&fresh)]).unwrap();
        window.close(&fresh.key).unwrap();
        assert!(win_stores.join("oversized").join(".retired").exists(), "{layout:?}: discarded oversized copy retired");
        drop(window);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn unreadable_copy_beside_good_copies_offers_neighbors_refuses_discard_until_readable() {
    use std::os::unix::fs::PermissionsExt;
    let drawing = compat("1.1.0").join("drawing-a");
    for layout in LAYOUTS {
        let sessions = scratch("unreadable-neighbor");
        let packed = sessions.join("packed");
        place(&sessions, layout, "broken", b"{not json", &[("one", &drawing), ("two", &drawing), ("blocked", &drawing)]);
        let blocked_head = layout.stores_path(&packed, "broken").join("blocked").join("head.1");
        std::fs::set_permissions(&blocked_head, std::fs::Permissions::from_mode(0o000)).unwrap();

        let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        if layout.per_window {
            assert!(!opening.unreadable.is_empty(), "{layout:?}: I/O error during quarantine leaves window in place and reports unreadable");
            assert!(opening.set_aside.is_empty(), "{layout:?}: damaged list stays in place while copy head cannot be read");
            assert!(layout.manifest_path(&packed, "broken").exists());
            assert!(layout.stores_path(&packed, "broken").join("blocked").exists());
            drop(window);

            std::fs::set_permissions(&blocked_head, std::fs::Permissions::from_mode(0o600)).unwrap();
            let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
            let [set_aside] = &opening.set_aside[..] else { panic!("{layout:?}: expected set-aside list on retry") };
            assert_eq!(offered(&window), ["blocked", "one", "two"], "{layout:?}: all three offered once readable");
            window.discard_set_aside(&set_aside.path).unwrap();
            assert!(!set_aside.path.exists(), "{layout:?}");
            drop(window);
        } else {
            assert_eq!(offered(&window), ["one", "two"], "{layout:?}: both good copies offered despite unreadable neighbor");
            let [set_aside] = &opening.set_aside[..] else { panic!("{layout:?}: expected set-aside list") };
            let set_aside_path = set_aside.path.clone();
            assert!(window.discard_set_aside(&set_aside_path).is_err(), "{layout:?}: Discard refused while neighbor cannot be read");
            assert!(set_aside_path.exists(), "{layout:?}: set-aside list stays when Discard is refused");

            std::fs::set_permissions(&blocked_head, std::fs::Permissions::from_mode(0o600)).unwrap();
            window.discard_set_aside(&set_aside_path).expect("Discard succeeds once unreadable neighbor can be read again");
            assert!(!set_aside_path.exists(), "{layout:?}");
            for key in ["one", "two"] { window.choose(key, RestoreChoice::Later).unwrap(); }
            drop(window);

            let mut all_offered = BTreeSet::new();
            let mut held = Vec::new();
            loop {
                let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
                all_offered.extend(offered(&window));
                held.push(window);
                if opening.others == 0 { break; }
            }
            for key in ["one", "two", "blocked"] {
                assert!(all_offered.contains(key), "{layout:?}: missing {key} in {all_offered:?}");
            }
            drop(held);
        }
        let _ = std::fs::set_permissions(&blocked_head, std::fs::Permissions::from_mode(0o600));
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn failed_move_in_offer_refuses_discard_and_keeps_retiring_copy_for_next_start() {
    use std::os::unix::fs::PermissionsExt;
    let drawing = compat("1.1.0").join("drawing-a");
    let sessions = scratch("offer-move-fail");
    let layout = SessionLayout::WINDOWS;
    let aside_a = sessions.join("preserved-broken-a").join("preserved-session.json");
    let aside_b = sessions.join("preserved-broken-b").join("preserved-session.json");
    for (aside, one, blocked, ok) in [(&aside_a, "one", "blocked-a", "ok-a"), (&aside_b, "two", "blocked-b", "ok-b")] {
        let dir = aside.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(aside, b"{not json").unwrap();
        for name in [one, blocked, ok] { copy_tree(&drawing, &dir.join(name)); }
        retiring(&dir.join(blocked));
        std::fs::set_permissions(dir.join(blocked).join("head.1"), std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::set_permissions(dir.join(ok).join("head.1"), std::fs::Permissions::from_mode(0o000)).unwrap();
    }

    let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
    assert_eq!(opening.set_aside.len(), 2, "expected both set-aside lists");
    let (dir_a, dir_b) = (aside_a.parent().unwrap(), aside_b.parent().unwrap());
    for (dir, blocked, ok) in [(dir_a, "blocked-a", "ok-a"), (dir_b, "blocked-b", "ok-b")] {
        std::fs::set_permissions(dir.join(blocked).join("head.1"), std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(dir.join(ok).join("head.1"), std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(dir.join(blocked), std::fs::Permissions::from_mode(0o500)).unwrap();
    }

    assert!(window.discard_set_aside(&aside_a).is_err(), "Discard must be refused when moving a copy fails");
    assert!(aside_a.exists() && aside_b.exists(), "set-aside lists must stay when moves fail");
    assert!(has_head(&dir_a.join("blocked-a")) && has_head(&dir_b.join("blocked-b")), "noted copies must survive failed moves");
    assert!(!dir_a.join("ok-a").exists() && !dir_b.join("ok-b").exists(), "both damaged folders must still offer their movable copies");

    for (dir, blocked) in [(dir_a, "blocked-a"), (dir_b, "blocked-b")] {
        std::fs::set_permissions(dir.join(blocked), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    for key in offered(&window) { window.choose(&key, RestoreChoice::Later).unwrap(); }
    drop(window);

    let mut all_offered = BTreeSet::new();
    let mut held = Vec::new();
    loop {
        let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        all_offered.extend(offered(&window));
        held.push(window);
        if opening.others == 0 { break; }
    }
    for key in ["one", "two", "ok-a", "ok-b", "blocked-a", "blocked-b"] {
        assert!(all_offered.contains(key), "missing {key} in {all_offered:?}");
    }
    drop(held);
    std::fs::remove_dir_all(sessions).unwrap();
}

fn capture_with_step(location: Option<DocumentLocation>, origin: Option<DocumentOrigin>, file: &DestinationFingerprint) -> (SessionCapture, SessionStamp) {
    let document = layer_core::Document::new(PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let mut session = UiSession::new(crate::Renderer::default(), document, [256; 2], Platform::Gtk).unwrap();
    session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
    let mut cap = session.capture_session().unwrap();
    cap.state.location = location;
    cap.state.gallery = origin;
    cap.state.destination = Some(file.clone());
    cap.state.unpublished = false;
    let mut stamp = session.session_stamp();
    stamp.state = cap.state.clone();
    (cap, stamp)
}

#[cfg(unix)]
#[test]
fn quarantine_io_error_leaves_saved_copy_and_damaged_list_until_next_start_then_reopens_with_steps() {
    use std::os::unix::fs::PermissionsExt;
    let sessions = scratch("quarantine-saved-io");
    let layout = SessionLayout::WINDOWS;
    let fp = DestinationFingerprint::read(&b"drawing-a-bytes"[..]).unwrap();
    let loc = DocumentLocation { uri: "file:///tmp/a.capy".into(), name: "A.capy".into() };
    let (cap, _) = capture_with_step(Some(loc.clone()), None, &fp);

    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
    let win_key = window.key().to_owned();
    let a = allocated(&window, 1);
    let keep = KeepCapture { capture: Arc::new(cap), file: fp.clone(), at_ms: 1000 };
    assert!(window.close_keep(&a.key, a.id, keep).unwrap().is_none());
    drop(window);

    let packed = sessions.join("packed");
    let win_dir = layout.stores_path(&packed, &win_key);
    let a_head = win_dir.join(&a.key).join("head.1");
    std::fs::write(layout.manifest_path(&packed, &win_key), b"{not json").unwrap();
    std::fs::set_permissions(&a_head, std::fs::Permissions::from_mode(0o000)).unwrap();

    let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
    assert!(!opening.unreadable.is_empty());
    assert!(opening.set_aside.is_empty());
    assert!(layout.manifest_path(&packed, &win_key).exists());
    assert!(win_dir.join(&a.key).exists());
    drop(window);

    std::fs::set_permissions(&a_head, std::fs::Permissions::from_mode(0o600)).unwrap();
    let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
    assert_eq!(window.key(), win_key);
    let [set_aside] = &opening.set_aside[..] else { panic!("expected set-aside list on second start") };
    assert!(win_dir.join(&a.key).exists(), "saved copy stays in window folder during quarantine");
    window.discard_set_aside(&set_aside.path).unwrap();
    assert!(!set_aside.path.exists());

    let query = ReopenQuery { file: fp, location: Some(loc), origin: None, gallery_entries: BTreeSet::new() };
    let (ticket, restored) = window.reopen(query).expect("A reopens with its steps after Discard");
    assert!(restored.editor.can_undo());
    window.end(&ticket, Ok(1)).unwrap();
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn reopen_ranks_same_place_newest_first_and_respects_gallery_entries() {
    let sessions = scratch("reopen-ranking");
    let fp = DestinationFingerprint::read(&b"gallery-art"[..]).unwrap();
    let gallery_origin = DocumentOrigin::Gallery { folder: layer_ui::FolderId("default".into()), entry: layer_ui::gallery::GalleryEntryId("Art.capy".into()) };
    let gallery_ref = GalleryRef { folder: layer_ui::FolderId("default".into()), entry: layer_ui::gallery::GalleryEntryId("Art.capy".into()) };
    let outside_loc = DocumentLocation { uri: "file:///tmp/copy-art.capy".into(), name: "Copy.capy".into() };

    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let (mut old_cap, _) = capture_with_step(None, Some(gallery_origin.clone()), &fp);
    old_cap.state.unsaved_name = Some("old".into());
    let (mut new_cap, _) = capture_with_step(None, Some(gallery_origin.clone()), &fp);
    new_cap.state.unsaved_name = Some("new".into());
    let d1 = allocated(&window, 1);
    let d2 = allocated(&window, 2);
    window.close_keep(&d1.key, d1.id, KeepCapture { capture: Arc::new(old_cap), file: fp.clone(), at_ms: 100 }).unwrap();
    window.close_keep(&d2.key, d2.id, KeepCapture { capture: Arc::new(new_cap), file: fp.clone(), at_ms: 200 }).unwrap();

    let copy_query = ReopenQuery {
        file: fp.clone(),
        location: Some(outside_loc.clone()),
        origin: None,
        gallery_entries: BTreeSet::from([gallery_ref.clone()]),
    };
    assert!(window.reopen(copy_query).is_none(), "copy opens without steps while Gallery entry still exists");

    let same_query = ReopenQuery {
        file: fp.clone(),
        location: None,
        origin: Some(gallery_origin),
        gallery_entries: BTreeSet::from([gallery_ref]),
    };
    let (ticket, restored) = window.reopen(same_query).expect("same Gallery place reopens newest copy");
    assert_eq!(restored.state.unsaved_name.as_deref(), Some("new"));
    window.end(&ticket, Ok(10)).unwrap();

    let renamed_query = ReopenQuery {
        file: fp,
        location: None,
        origin: Some(DocumentOrigin::Gallery { folder: layer_ui::FolderId("default".into()), entry: layer_ui::gallery::GalleryEntryId("Renamed.capy".into()) }),
        gallery_entries: BTreeSet::from([GalleryRef { folder: layer_ui::FolderId("default".into()), entry: layer_ui::gallery::GalleryEntryId("Renamed.capy".into()) }]),
    };
    let (ticket2, restored2) = window.reopen(renamed_query).expect("renamed Gallery entry takes remaining copy");
    assert_eq!(restored2.state.unsaved_name.as_deref(), Some("old"));
    window.end(&ticket2, Ok(11)).unwrap();
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn unlisted_keep_reserves_sixty_four_slots_and_settle_retries_without_blocking_clean_exit() {
    let sessions = scratch("keep-slots");
    let full_minus_63: Vec<SessionDrawing> = (1..=(MAX_SESSION_DRAWINGS - 63) as u64)
        .map(|id| SessionDrawing { id, key: format!("d{id}") })
        .collect();
    let manifest = SessionManifest::default().reconcile(full_minus_63.clone(), 1, false).unwrap();
    place(&sessions, SessionLayout::WINDOWS, "window", &serde_json::to_vec(&manifest).unwrap(), &[]);

    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let fp = DestinationFingerprint::read(&b"reserve-test"[..]).unwrap();
    let (cap, _) = capture_with_step(None, None, &fp);
    let keep_dr = allocated(&window, 2000);
    assert!(
        window.close_keep(&keep_dr.key, keep_dr.id, KeepCapture { capture: Arc::new(cap), file: fp.clone(), at_ms: 10 }).is_err(),
        "unlisted Keep refused with only 63 free slots"
    );
    assert_eq!(window.stores().put_aways(0).len(), 1);

    let unsaved = allocated(&window, 2003);
    window.checkpoint(vec![unsaved.clone()], unsaved.id, true, vec![capture(&unsaved)]).unwrap();
    assert!(!listed(&window).contains(&keep_dr.key), "refused unlisted put-away never crowds out unsaved drawing");
    assert!(listed(&window).contains(&unsaved.key));
    assert!(window.manifest().clean_exit);

    window.close("d1").unwrap();
    window.close("d2").unwrap();
    let query = ReopenQuery { file: fp, location: None, origin: None, gallery_entries: BTreeSet::new() };
    let (ticket, restored) = window.reopen(query).expect("reopen settles pending put-away once 64 slots are free");
    assert!(restored.editor.can_undo());
    assert!(window.stores().put_aways(0).is_empty());
    window.end(&ticket, Ok(2004)).unwrap();
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn trimmed_keep_retains_hold() {
    let sessions = scratch("trimmed-keep");
    let fp = DestinationFingerprint::read(&b"many-steps"[..]).unwrap();
    let (mut cap, _) = capture_with_step(None, None, &fp);
    cap.state.pending_import_source = Some("x".repeat(63 * 1024 * 1024));
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let drawing = allocated(&window, 1);
    let keep = KeepCapture { capture: Arc::new(cap), file: fp.clone(), at_ms: 10 };
    assert!(window.close_keep(&drawing.key, drawing.id, keep).is_err(), "a copy without all steps is not marked saved");
    assert_eq!(window.stores().put_aways(0).len(), 1, "the steps stay held until a whole copy exists");
    assert!(window.reopen(ReopenQuery { file: fp, location: None, origin: None, gallery_entries: BTreeSet::new() }).is_none());
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn keep_marked_with_refused_list_warns_and_immediate_reopen_confirms_list_first() {
    let sessions = scratch("keep-w-refused");
    let fp = DestinationFingerprint::read(&b"w-refused-bytes"[..]).unwrap();
    let loc = DocumentLocation { uri: "file:///tmp/refused.capy".into(), name: "Refused.capy".into() };
    let (cap, _) = capture_with_step(Some(loc.clone()), None, &fp);

    let (mut window, _) = RecoveryWindow::open(
        Scripted::open(&sessions, SessionLayout::WINDOWS, [Fault::Pass, Fault::Refused, Fault::Refused]),
        None,
    )
    .unwrap();
    let d1 = allocated(&window, 1);
    let warning = window
        .close_keep(&d1.key, d1.id, KeepCapture { capture: Arc::new(cap), file: fp.clone(), at_ms: 100 })
        .expect("K marked + W refused returns Ok with warning");
    assert!(warning.is_some());

    let query = ReopenQuery { file: fp, location: Some(loc), origin: None, gallery_entries: BTreeSet::new() };
    assert!(window.reopen(query.clone()).is_none(), "while W confirmation still fails, reopen returns None");
    let (ticket, restored) = window.reopen(query).expect("once W confirms, immediate reopen succeeds with steps");
    assert!(restored.editor.can_undo());
    window.end(&ticket, Ok(2)).unwrap();
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn first_sweep_runs_on_first_checkpoint_or_remove_not_start_or_finish_attempt() {
    let sessions = scratch("deferred-sweep");
    let drawing = compat("1.1.0").join("drawing-a");
    let manifest = SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: "listed".into() }], 1, false).unwrap();
    place(&sessions, SessionLayout::WINDOWS, "window", &serde_json::to_vec(&manifest).unwrap(), &[("listed", &drawing), ("unneeded", &drawing), ("saved", &drawing)]);
    let stores = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), "window");
    {
        let mut s = pollster::block_on(SessionStore::open(&stores.join("unneeded"))).unwrap();
        pollster::block_on(s.mark_unneeded()).unwrap();
    }
    {
        let fp = DestinationFingerprint::read(&b"kept-saved"[..]).unwrap();
        let (cap, _) = capture_with_step(None, None, &fp);
        let mut s = pollster::block_on(SessionStore::open(&stores.join("saved"))).unwrap();
        pollster::block_on(cap.checkpoint_marked(&mut s, layer_core::package::session_store::HeadMark::Saved { at_ms: 1, bytes: fp.bytes, sha256: fp.sha256 }, &AtomicBool::new(false))).unwrap();
    }

    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    assert!(has_head(&stores.join("unneeded")), "start does not sweep");
    assert!(has_head(&stores.join("saved")));
    let (ticket, restored) = attempt(&mut window, &[]);
    restored.unwrap();
    window.end(&ticket, Ok(1)).unwrap();
    assert!(has_head(&stores.join("unneeded")), "finish_attempt does not trigger first sweep");
    window.checkpoint(vec![SessionDrawing { id: 1, key: "listed".into() }], 1, false, Vec::new()).unwrap();
    assert!(stores.join("unneeded").join(".retired").exists(), "first checkpoint sweeps Unneeded copy");
    assert!(has_head(&stores.join("saved")), "sweep never deletes Saved copy");
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn reopen_checks_local_path_bytes_before_gallery_entry_name() {
    let sessions = scratch("reopen-local-before-gallery");
    let gallery_path = sessions.join("Art.capy");
    let v1 = b"gallery-v1-bytes";
    let v2 = b"gallery-v2-different-bytes";
    std::fs::write(&gallery_path, v1).unwrap();
    let fp1 = DestinationFingerprint::read(&v1[..]).unwrap();
    let gallery_loc = DocumentLocation { uri: gallery_path.display().to_string(), name: "Art.capy".into() };
    let gallery_origin = DocumentOrigin::Gallery {
        folder: layer_ui::FolderId("default".into()),
        entry: layer_ui::gallery::GalleryEntryId("Art.capy".into()),
    };
    let gallery_ref = GalleryRef {
        folder: layer_ui::FolderId("default".into()),
        entry: layer_ui::gallery::GalleryEntryId("Art.capy".into()),
    };
    let outside_loc = DocumentLocation { uri: "file:///tmp/backup-v1.capy".into(), name: "backup-v1.capy".into() };

    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let (cap, _) = capture_with_step(Some(gallery_loc), Some(gallery_origin), &fp1);
    let d1 = allocated(&window, 1);
    window.close_keep(&d1.key, d1.id, KeepCapture { capture: Arc::new(cap), file: fp1.clone(), at_ms: 100 }).unwrap();

    let copy_query = ReopenQuery {
        file: fp1,
        location: Some(outside_loc),
        origin: None,
        gallery_entries: BTreeSet::from([gallery_ref]),
    };
    assert!(window.reopen(copy_query.clone()).is_none(), "original local path still holds v1 bytes");

    std::fs::write(&gallery_path, v2).unwrap();
    let (ticket, restored) = window
        .reopen(copy_query)
        .expect("when local path bytes changed, copy reopens even while Gallery entry name still exists");
    assert!(restored.editor.can_undo());
    window.end(&ticket, Ok(2)).unwrap();
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn stored_copy_with_broken_camera_on_disk_reopens_none_without_ticket_or_binding() {
    let sessions = scratch("reopen-broken-camera");
    let fp = DestinationFingerprint::read(&b"broken-camera-bytes"[..]).unwrap();
    let loc = DocumentLocation { uri: "file:///tmp/broken-camera.capy".into(), name: "broken-camera.capy".into() };
    let (cap, _) = capture_with_step(Some(loc.clone()), None, &fp);
    let mut meta = cap.metadata().unwrap();
    meta.value["camera"]["zoom"] = serde_json::json!(0.0);

    let stores = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), "window");
    place(&sessions, SessionLayout::WINDOWS, "window", &serde_json::to_vec(&SessionManifest::default()).unwrap(), &[]);
    {
        let mut store = pollster::block_on(SessionStore::open(&stores.join("broken-cam"))).unwrap();
        let mark = layer_core::package::session_store::HeadMark::Saved { at_ms: 100, bytes: fp.bytes, sha256: fp.sha256.clone() };
        pollster::block_on(store.checkpoint_marked(&cap.editor, meta, mark, &AtomicBool::new(false))).unwrap();
    }

    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let hints = pollster::block_on(window.0.host().unlisted_heads(&BTreeSet::new())).unwrap();
    assert!(
        hints.iter().any(|(key, hint)| key == "broken-cam" && matches!(hint, StoreHint::Saved { .. })),
        "broken-camera copy must be discovered as a Saved candidate"
    );
    let query = ReopenQuery { file: fp, location: Some(loc), origin: None, gallery_entries: BTreeSet::new() };
    assert!(window.reopen(query).is_none(), "stored copy with broken camera on disk must be refused in reopen");
    assert!(window.manifest().drawings.is_empty(), "refused reopen must not add drawing to W");
    assert!(window.manifest().restoring.is_empty(), "refused reopen must leave no open ticket");
    assert!(window.stores().bindings().is_empty(), "refused reopen must leave no store binding behind");
    assert_eq!(window.next(&[]), RecoveryStep::Done);
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn rev12_sweep_yields_to_opening_before_discovery_and_after_current_folder() {
    use std::sync::atomic::AtomicUsize;

    struct YieldSweepStorage {
        inner: NativeSessionStorage,
        unlisted_calls: Arc<AtomicUsize>,
        sweep_calls: Arc<AtomicUsize>,
        unclaimed_calls: Arc<AtomicUsize>,
        yield_counter: Arc<AtomicUsize>,
        trigger_on_first_sweep: Arc<AtomicBool>,
    }
    impl SessionStorage for YieldSweepStorage {
        type Lease = <NativeSessionStorage as SessionStorage>::Lease;
        type Scan = <NativeSessionStorage as SessionStorage>::Scan;
        type ListGate = <NativeSessionStorage as SessionStorage>::ListGate;
        fn scan(&self) -> Result<Self::Scan, String> { self.inner.scan() }
        fn windows(&self, scan: &Self::Scan) -> Result<Vec<String>, String> { self.inner.windows(scan) }
        fn claim(&self, scan: &Self::Scan, key: &str) -> Result<Option<Self::Lease>, String> { self.inner.claim(scan, key) }
        fn create(&self, key: &str) -> Result<Self::Lease, String> { self.inner.create(key) }
        fn key<'a>(&self, lease: &'a Self::Lease) -> &'a str { self.inner.key(lease) }
        fn location(&self, key: &str) -> PathBuf { self.inner.location(key) }
        fn skipped_at_import(&self) -> Vec<Notice> { self.inner.skipped_at_import() }
        fn set_aside_lists(&self) -> Vec<Notice> { self.inner.set_aside_lists() }
        fn discard_set_aside(&self, list: &Path) -> Result<(), String> { self.inner.discard_set_aside(list) }
        fn read_claimed(&self, lease: &Self::Lease) -> Result<ClaimedManifest, String> { self.inner.read_claimed(lease) }
        fn publish(&self, lease: &Self::Lease, manifest: &SessionManifest) -> Result<(), AtomicReplaceError> { self.inner.publish(lease, manifest) }
        fn stores(&self, lease: &Self::Lease) -> Result<SessionStores, String> { self.inner.stores(lease) }
        fn unlisted_heads(&self, lease: &Self::Lease, skip: &BTreeSet<String>) -> Result<Vec<(String, StoreHint)>, String> {
            self.unlisted_calls.fetch_add(1, Ordering::AcqRel);
            self.inner.unlisted_heads(lease, skip)
        }
        fn claim_for_sweep(&self, lease: &Self::Lease, key: &str) -> Result<SweepClaim, String> {
            let n = self.sweep_calls.fetch_add(1, Ordering::AcqRel);
            if n == 0 && self.trigger_on_first_sweep.swap(false, Ordering::AcqRel) {
                self.yield_counter.fetch_add(1, Ordering::AcqRel);
            }
            self.inner.claim_for_sweep(lease, key)
        }
        fn acquire_list_gate(&self, lease: &Self::Lease) -> Result<Option<Self::ListGate>, String> { self.inner.acquire_list_gate(lease) }
        fn confirmed_list_names(&self, lease: &Self::Lease, gate: &Self::ListGate, strict: bool) -> Result<ListCheck, String> { self.inner.confirmed_list_names(lease, gate, strict) }
        fn unclaimed_heads(&self, own: &Self::Lease) -> Result<Vec<(String, String, StoreHint)>, String> { self.inner.unclaimed_heads(own) }
        fn claim_unclaimed(&self, window: &str) -> Result<Option<Self::Lease>, String> {
            if self.unclaimed_calls.fetch_add(1, Ordering::AcqRel) == 0 { self.yield_counter.fetch_add(1, Ordering::AcqRel); }
            self.inner.claim_unclaimed(window)
        }
        fn restore_cause(&self, lease: &Self::Lease, drawing: &str) -> Result<Option<String>, String> { self.inner.restore_cause(lease, drawing) }
        fn record_restore_cause(&self, lease: &Self::Lease, drawing: &str, cause: Option<&str>) -> Result<(), String> { self.inner.record_restore_cause(lease, drawing, cause) }
    }

    let sessions = scratch("rev12-sweep-yield");
    let drawing = compat("1.1.0").join("drawing-a");
    let keys: Vec<String> = (0..50).map(|i| format!("leftover-{i:03}")).collect();
    let pairs: Vec<(&str, &Path)> = keys.iter().map(|k| (k.as_str(), drawing.as_path())).collect();
    place(&sessions, SessionLayout::WINDOWS, "window", &serde_json::to_vec(&SessionManifest::default()).unwrap(), &pairs);
    let stores_dir = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), "window");
    for k in &keys {
        let mut s = pollster::block_on(SessionStore::open(&stores_dir.join(k))).unwrap();
        pollster::block_on(s.mark_unneeded()).unwrap();
    }
    let remaining = || keys.iter().filter(|k| has_head(&stores_dir.join(k))).count();
    assert_eq!(remaining(), 50);
    let unlisted = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), "unlisted");
    for k in &keys[..3] { unneeded_copy(&unlisted.join(k)); }
    let unclaimed = || keys[..3].iter().filter(|k| has_head(&unlisted.join(k))).count();

    let unlisted_calls = Arc::new(AtomicUsize::new(0));
    let sweep_calls = Arc::new(AtomicUsize::new(0));
    let yield_counter = Arc::new(AtomicUsize::new(1));
    let trigger = Arc::new(AtomicBool::new(false));
    let storage = YieldSweepStorage {
        inner: NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(),
        unlisted_calls: Arc::clone(&unlisted_calls),
        sweep_calls: Arc::clone(&sweep_calls),
        unclaimed_calls: Arc::default(),
        yield_counter: Arc::clone(&yield_counter),
        trigger_on_first_sweep: Arc::clone(&trigger),
    };
    let (mut window, _) = RecoveryWindow::open(storage, None).unwrap();
    window.0.set_sweep_yield(Arc::clone(&yield_counter));

    window.checkpoint(Vec::new(), 0, false, Vec::new()).unwrap();
    assert_eq!(unlisted_calls.load(Ordering::Acquire), 0, "yield before discovery skips unlisted_heads and keeps first_sweep_due");
    assert_eq!(remaining(), 50);

    yield_counter.store(0, Ordering::Release);
    trigger.store(true, Ordering::Release);
    window.checkpoint(Vec::new(), 0, false, Vec::new()).unwrap();
    assert_eq!(unlisted_calls.load(Ordering::Acquire), 1, "discovery runs once yield clears");
    assert_eq!(sweep_calls.load(Ordering::Acquire), 1, "yield after first folder stops before second");
    assert_eq!(remaining(), 49);

    yield_counter.store(0, Ordering::Release);
    window.checkpoint(Vec::new(), 0, false, Vec::new()).unwrap();
    assert_eq!(unlisted_calls.load(Ordering::Acquire), 1, "resumed sweep uses sweep_retry without redoing discovery");
    assert_eq!(sweep_calls.load(Ordering::Acquire), 51);
    assert_eq!((remaining(), unclaimed()), (0, 2), "the walk through the other folders yields after one copy");

    yield_counter.store(0, Ordering::Release);
    window.checkpoint(Vec::new(), 0, false, Vec::new()).unwrap();
    assert_eq!((unlisted_calls.load(Ordering::Acquire), unclaimed()), (1, 0), "the next sweep finishes the other folders");
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn writer_ends_on_put_away_so_reopen_succeeds_twice_while_document_clone_is_held() {
    let sessions = scratch("writer-ends-put-away");
    let fp = DestinationFingerprint::read(&b"held-picture-file"[..]).unwrap();
    let origin = DocumentOrigin::Gallery {
        folder: layer_ui::FolderId("default".into()),
        entry: layer_ui::gallery::GalleryEntryId("Held.capy".into()),
    };
    let gallery_ref = GalleryRef {
        folder: layer_ui::FolderId("default".into()),
        entry: layer_ui::gallery::GalleryEntryId("Held.capy".into()),
    };
    let query = ReopenQuery {
        file: fp.clone(),
        location: None,
        origin: Some(origin.clone()),
        gallery_entries: BTreeSet::from([gallery_ref]),
    };

    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let document = layer_core::Document::new(PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let mut session = UiSession::new(crate::Renderer::default(), document, [256; 2], Platform::Gtk).unwrap();
    session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
    let binding1 = window.stores().install_storage(1, &session).unwrap();
    let key = binding1.key().to_owned();
    let mut cap1 = session.capture_session().unwrap();
    cap1.state.gallery = Some(origin.clone());
    cap1.state.destination = Some(fp.clone());
    cap1.state.unpublished = false;
    let mut stamp1 = session.session_stamp();
    stamp1.state = cap1.state.clone();
    let d1 = SessionDrawing { id: 1, key: key.clone() };
    window.checkpoint(vec![d1.clone()], 1, false, vec![Capture { drawing: d1, capture: cap1.clone(), stamp: stamp1 }]).unwrap();
    let held_clone_1 = session.engine().document().clone();
    assert!(held_clone_1.memory().storage().is_some());

    window.close_keep(&key, 1, KeepCapture { capture: Arc::new(cap1), file: fp.clone(), at_ms: 100 }).unwrap();
    let saved_gen_1 = match pollster::block_on(window.0.host().unlisted_heads(&BTreeSet::new())).unwrap().into_iter().find(|(k, _)| k == &key) {
        Some((_, StoreHint::Saved { generation, .. })) => generation,
        other => panic!("expected Saved hint after first put-away, got {other:?}"),
    };

    let (ticket1, restored1) = window.reopen(query.clone()).expect("first reopen must succeed while first document clone is held");
    assert_eq!(ticket1.key(), key);
    assert!(restored1.editor.can_undo());
    let mut session2 = UiSession::from_project(crate::Renderer::default(), restored1.document().clone(), layer_ui::BeginSource::Clean, [256; 2], Platform::Gtk).unwrap();
    session2.restore_session(*restored1, false, false).unwrap();
    window.end(&ticket1, Ok(2)).unwrap();
    window.stores().install_storage(2, &session2).unwrap();
    assert_eq!(
        pollster::block_on(window.stores().bind(2, None).unwrap().with_store(async |store| Ok(store.loaded_generation()))).unwrap(),
        Some(saved_gen_1)
    );
    let held_clone_2 = session2.engine().document().clone();
    let mut cap2 = session2.capture_session().unwrap();
    cap2.state.gallery = Some(origin);
    cap2.state.destination = Some(fp.clone());
    cap2.state.unpublished = false;

    window.close_keep(&key, 2, KeepCapture { capture: Arc::new(cap2), file: fp, at_ms: 200 }).unwrap();
    let saved_gen_2 = match pollster::block_on(window.0.host().unlisted_heads(&BTreeSet::new())).unwrap().into_iter().find(|(k, _)| k == &key) {
        Some((_, StoreHint::Saved { generation, .. })) => generation,
        other => panic!("expected Saved hint after second put-away, got {other:?}"),
    };

    let (ticket2, mut restored2) = window.reopen(query).expect("second reopen must succeed while both document clones are held");
    assert_eq!(ticket2.key(), key);
    assert!(restored2.editor.can_undo());
    assert!(restored2.editor.undo().unwrap());
    assert!(!restored2.editor.can_undo());
    window.end(&ticket2, Ok(3)).unwrap();
    assert_eq!(
        pollster::block_on(window.stores().bind(3, None).unwrap().with_store(async |store| Ok(store.loaded_generation()))).unwrap(),
        Some(saved_gen_2)
    );
    drop((held_clone_1, held_clone_2, session, session2, window));
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn writer_ends_on_abandoned_restore_and_cancelled_reopen_while_result_is_held() {
    let sessions = scratch("writer-ends-abandoned");
    let fp = DestinationFingerprint::read(&b"abandoned-restore-file"[..]).unwrap();
    let loc = DocumentLocation { uri: "file:///tmp/abandoned.capy".into(), name: "Abandoned.capy".into() };
    let query = ReopenQuery { file: fp.clone(), location: Some(loc.clone()), origin: None, gallery_entries: BTreeSet::new() };

    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let (cap, stamp) = capture_with_step(Some(loc), None, &fp);
    let d1 = allocated(&window, 1);
    window.close_keep(&d1.key, d1.id, KeepCapture { capture: Arc::new(cap.clone()), file: fp, at_ms: 100 }).unwrap();

    let (reopen_ticket, reopened) = window.reopen(query.clone()).expect("initial reopen");
    let held_reopen = reopened.document().clone();
    window.end_unsaved(&reopen_ticket).unwrap();
    let (reopen_ticket_2, reopened_2) = window.reopen(query).expect("reopen after end_unsaved must succeed while previous restore is held");
    assert!(reopened_2.editor.can_undo());
    window.end(&reopen_ticket_2, Ok(2)).unwrap();

    let d2 = SessionDrawing { id: 2, key: d1.key.clone() };
    window.checkpoint(vec![d2.clone()], 2, false, vec![Capture { drawing: d2, capture: cap, stamp }]).unwrap();
    drop((held_reopen, reopened, reopened_2, window));

    let (mut restarted, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap(), None).unwrap();
    let (ticket_a, restored_a) = attempt(&mut restarted, &[]);
    let restored_a = restored_a.expect("first startup restore");
    let held_restore_a = restored_a.restore.document().clone();
    restarted.end(&ticket_a, Err("adopt failed".into())).unwrap();

    restarted.choose(&d1.key, RestoreChoice::Retry).unwrap();
    let (ticket_b, restored_b) = attempt(&mut restarted, &[]);
    let restored_b = restored_b.expect("retry startup restore must succeed while first restored document is held");
    let held_restore_b = restored_b.restore.document().clone();
    restarted.end(&ticket_b, Err("adopt failed again".into())).unwrap();

    restarted.choose(&d1.key, RestoreChoice::Discard).unwrap();
    restarted.checkpoint(Vec::new(), 0, false, Vec::new()).unwrap();
    let stores_dir = SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), restarted.key());
    assert!(stores_dir.join(&d1.key).join(".retired").exists(), "discarded copy must sweep even while abandoned restores are held");
    drop((held_restore_a, held_restore_b, restored_a, restored_b, restarted));
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn closing_an_unlisted_key_waits_for_accepted_work_and_refuses_old_bindings() {
    use std::{future::Future, task::{Context, Poll, Waker}};
    let make_tiles = |rgba: [u8; 4]| -> layer_core::raster_storage::RetainedTiles {
        use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
        let mut doc = layer_core::Document::new(PortableId::random(), 256, 256, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let tile = Arc::new(TileBlob::encode(RasterPlane::Color.descriptor(Default::default()), &rgba.repeat(256 * 256)).unwrap());
        *doc.target_raster_mut(doc.working.target.unwrap()).unwrap() = RasterRevision::backed(RasterData {
            tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, RasterTile::backed_shared(tile))].into(),
            ..Default::default()
        });
        layer_core::Editor::new(doc).retained_tiles()
    };
    let pack_bytes = |path: &Path| -> u64 {
        std::fs::read_dir(path.join("packs")).map_or(0, |entries| {
            entries.map(|entry| entry.unwrap().metadata().unwrap().len()).sum()
        })
    };
    let sessions = scratch("unlisted-close-waits");
    let scripted = Scripted::open(&sessions, SessionLayout::WINDOWS, []);
    let parked = scripted.parked.clone();
    let (mut window, _) = RecoveryWindow::open(scripted, None).unwrap();

    let old_binding = window.stores().bind(1, None).unwrap();
    let key = old_binding.key().to_owned();
    let path = old_binding.path().to_path_buf();
    let old_asset = window.stores().asset_writer(1).unwrap().resolve().unwrap().unwrap();
    assert!(!window.manifest().drawings.iter().any(|d| d.key == key));

    let r1 = window.stores().pressure(1, make_tiles([10, 20, 30, 255])).unwrap();
    assert!(matches!(r1.try_take(), Some(Ok(StoreResult::Durable(bytes))) if bytes > 0));
    assert!(pollster::block_on(SessionStore::try_open(&path)).unwrap().is_none());

    *parked.lock().unwrap() = Some(Vec::new());
    let r2 = window.stores().pressure(1, make_tiles([40, 50, 60, 255])).unwrap();
    assert!(r2.try_take().is_none());
    assert_eq!(parked.lock().unwrap().as_ref().unwrap().len(), 1);

    let mut cx = Context::from_waker(Waker::noop());
    {
        let mut closing = std::pin::pin!(window.0.close(&key));
        assert!(closing.as_mut().poll(&mut cx).is_pending(), "close on unlisted registered key must wait for accepted work");
        loop {
            let batch = std::mem::take(parked.lock().unwrap().as_mut().unwrap());
            if batch.is_empty() { break; }
            for work in batch { work.run(); }
        }
        assert!(matches!(r2.try_take(), Some(Ok(StoreResult::Durable(bytes))) if bytes > 0));
        assert_eq!(closing.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
    }

    assert!(parked.lock().unwrap().as_ref().unwrap().is_empty());
    let bytes_after_close = pack_bytes(&path);
    let (cap, stamp) = blank_capture();
    assert_eq!(
        pollster::block_on(old_binding.with_store(async |_| Ok(()))).unwrap_err(),
        layer_core::package::session_store::CLOSING_DRAWING
    );
    assert_eq!(
        (old_asset.write)(make_tiles([70, 80, 90, 255]), None).err().as_deref(),
        Some(layer_core::package::session_store::CLOSING_DRAWING)
    );
    assert_eq!(
        window.stores().checkpoint_bound(&old_binding, cap, stamp, true).err().as_deref(),
        Some(layer_core::package::session_store::CLOSING_DRAWING)
    );
    assert_eq!(pack_bytes(&path), bytes_after_close);
    assert!(pollster::block_on(SessionStore::try_open(&path)).unwrap().is_some());

    assert!(window.close("never-bound").is_ok());
    assert!(parked.lock().unwrap().as_ref().unwrap().is_empty());

    let kept_binding = window.stores().bind(2, None).unwrap();
    let kept_key = kept_binding.key().to_owned();
    {
        let mut failed_close = std::pin::pin!(window.0.close(&kept_key));
        assert!(failed_close.as_mut().poll(&mut cx).is_pending());
        parked.lock().unwrap().as_mut().unwrap().clear();
        assert!(matches!(failed_close.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
    }
    assert!(window.stores().bindings().iter().any(|(id, store)| *id == 2 && store.key() == kept_key));

    *parked.lock().unwrap() = None;
    window.close(&kept_key).unwrap();
    assert!(window.stores().bindings().is_empty());
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

const PER_WINDOW: [SessionLayout; 3] = [SessionLayout::WINDOWS, SessionLayout::APPLE, SessionLayout::ANDROID];

fn stored_copy(store: &Path) {
    copy_tree(&compat("1.1.0").join("drawing-a"), store);
    opened(store);
}

fn unneeded_copy(store: &Path) {
    stored_copy(store);
    pollster::block_on(pollster::block_on(SessionStore::open(store)).unwrap().mark_unneeded()).unwrap();
}

fn leftovers(window: &Path, tag: &str) -> [PathBuf; 4] {
    let copies = ["unneeded", "retired", "saved", "unmarked"].map(|kind| window.join(format!("{tag}-{kind}")));
    let [unneeded, retired, saved, unmarked] = &copies;
    unneeded_copy(unneeded);
    for store in [retired, unmarked] { stored_copy(store); }
    std::fs::write(retired.join(".retired"), b"").unwrap();
    let file = DestinationFingerprint::read(&b"saved"[..]).unwrap();
    let (capture, _) = capture_with_step(None, None, &file);
    let mark = layer_core::package::session_store::HeadMark::Saved { at_ms: 1, bytes: file.bytes, sha256: file.sha256 };
    pollster::block_on(capture.checkpoint_marked(&mut pollster::block_on(SessionStore::open(saved)).unwrap(), mark, &AtomicBool::new(false))).unwrap();
    copies
}

fn destroyed(store: &Path) -> bool {
    store.join(".retired").exists() && !has_head(store) && ["generations", "resources", "packs"].iter().all(|folder| !store.join(folder).exists())
}

fn start_and_sweep(sessions: &Path, layout: SessionLayout) -> String {
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(sessions, layout).unwrap(), None).unwrap();
    window.checkpoint(Vec::new(), 0, false, Vec::new()).unwrap();
    window.key().to_owned()
}

#[test]
fn four_starts_clear_only_the_marked_copies_in_folders_no_window_claims() {
    for layout in PER_WINDOW {
        let sessions = scratch("unclaimed");
        let packed = sessions.join("packed");
        let own = listed_store(&sessions, layout, "own", &[(1, "first")]).remove(0);
        place(&sessions, layout, "damaged", b"{not json", &[]);
        let damaged = leftovers(&layout.stores_path(&packed, "damaged"), "damaged");
        let unlisted = leftovers(&layout.stores_path(&packed, "unlisted"), "unlisted");
        for _ in 0..4 { start_and_sweep(&sessions, layout); }
        for [unneeded, retired, saved, _] in [&damaged, &unlisted] {
            assert!(destroyed(unneeded) && destroyed(retired), "{layout:?}: discarded copies are cleaned up");
            assert!(has_head(saved), "{layout:?}: a saved drawing's steps stay");
        }
        assert!(has_head(&own) && has_head(&unlisted[3]), "{layout:?}: a copy without a mark is never deleted");
        let offered = std::fs::read_dir(&packed).unwrap().flatten().any(|window| has_head(&window.path().join("damaged-unmarked")));
        assert!(offered, "{layout:?}: the damaged list's drawing is offered in a window of its own");
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn another_windows_folder_is_swept_only_unlocked_and_by_its_own_list() {
    for layout in PER_WINDOW {
        let sessions = scratch("unclaimed-listed");
        let packed = sessions.join("packed");
        let listed = listed_store(&sessions, layout, "other", &[(1, "listed")]).remove(0);
        listed_store(&sessions, layout, "a-own", &[(1, "first")]);
        let leftover = layout.stores_path(&packed, "other").join("leftover");
        unneeded_copy(&leftover);
        pollster::block_on(pollster::block_on(SessionStore::open(&listed)).unwrap().mark_unneeded()).unwrap();
        let open_elsewhere = OwnerLock::claim(&layout.lock_path(&packed, "other")).unwrap().unwrap();
        assert_eq!(start_and_sweep(&sessions, layout), "a-own");
        assert!(has_head(&leftover), "{layout:?}: an open window cleans up its own folder");
        drop(open_elsewhere);
        assert_eq!(start_and_sweep(&sessions, layout), "a-own");
        assert!(destroyed(&leftover) && has_head(&listed), "{layout:?}: a listed drawing outweighs its mark");
        std::fs::write(layout.manifest_path(&packed, "other"), b"{not json").unwrap();
        let storage = NativeSessionStorage::open(&sessions, layout).unwrap();
        let lease = storage.claim_unclaimed("other").unwrap().unwrap();
        assert!(storage.sweep_one(&lease, "listed", &BTreeSet::new()).is_err() && has_head(&listed), "{layout:?}: a list that can't be read keeps everything");
        drop(lease);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_start_waits_for_the_clean_up_instead_of_taking_its_window_for_open() {
    let sessions = scratch("unclaimed-start");
    listed_store(&sessions, SessionLayout::WINDOWS, "window", &[(1, "first")]);
    let [cleaning, starting] = [(); 2].map(|()| NativeSessionStorage::open(&sessions, SessionLayout::WINDOWS).unwrap());
    let cleaned = cleaning.claim_unclaimed("window").unwrap().unwrap();
    let start = std::thread::spawn(move || starting.claim(&starting.scan().unwrap(), "window").unwrap().is_some());
    std::thread::sleep(Duration::from_millis(50));
    drop(cleaned);
    assert!(start.join().unwrap(), "the window is claimed with its drawings");
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_copy_that_lost_its_head_is_deleted_only_after_an_explicit_discard() {
    for layout in LAYOUTS {
        let sessions = scratch("lost-head");
        let own = listed_store(&sessions, layout, "own", &[(1, "first")]).remove(0);
        let headless = own.with_file_name("headless");
        stored_copy(&headless);
        std::fs::remove_file(headless.join("head.1")).unwrap();
        for _ in 0..2 { start_and_sweep(&sessions, layout); }
        assert!(std::fs::read_dir(headless.join("generations")).unwrap().next().is_some(), "{layout:?}: a missing head proves nothing");
        let (window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        window.stores().close_copy("headless", CloseEnd::Unneeded).unwrap().wait_on_worker().unwrap();
        drop(window);
        start_and_sweep(&sessions, layout);
        assert!(destroyed(&headless), "{layout:?}: the discarded copy goes");
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_protected_save_is_in_both_head_slots_and_the_list_of_a_real_folder() {
    for layout in PER_WINDOW {
        let sessions = scratch("protected-save");
        let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        let file = DestinationFingerprint::read(&b"harbour"[..]).unwrap();
        let target = layer_ui::DoubtTarget::Location { location: DocumentLocation { uri: "file:///pictures/Harbour.capy".into(), name: "Harbour.capy".into() } };
        let (capture, stamp) = capture_with_step(None, None, &file);
        let drawing = SessionDrawing { id: 1, key: window.stores().bind(1, None).unwrap().key().to_owned() };
        let hold = window.stores().freeze_save(1).unwrap();
        let proof = pollster::block_on(RecoverySession::protect(&mut window.0, hold, target.clone(), file.clone(), Capture { drawing: drawing.clone(), capture, stamp })).unwrap();
        let window_key = window.key().to_owned();
        drop((proof, window));

        let packed = sessions.join("packed");
        let listed = SessionManifest::read(&layout.manifest_path(&packed, &window_key)).unwrap().unwrap();
        assert_eq!(listed.drawings, std::slice::from_ref(&drawing), "{layout:?}");
        let store = layout.stores_path(&packed, &window_key).join(&drawing.key);
        for lost in ["head.0", "head.1"] {
            let slot = std::fs::read(store.join(lost)).unwrap();
            std::fs::remove_file(store.join(lost)).unwrap();
            let copy = pollster::block_on(pollster::block_on(SessionStore::open(&store)).unwrap().load(ProjectLimits::default(), &AtomicBool::new(false))).unwrap().unwrap();
            let state = layer_ui::SessionRestore::from_core(copy).unwrap().state;
            let written = layer_ui::DoubtReason::Unverified { written: vec![file.clone()] };
            assert_eq!(state.doubt, Some(layer_ui::DestinationDoubt { target: target.clone(), reason: written }), "{layout:?} without {lost}");
            std::fs::write(store.join(lost), slot).unwrap();
        }
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

fn discarded_copy(store: &Path, at_ms: u64) {
    stored_copy(store);
    pollster::block_on(pollster::block_on(SessionStore::open(store)).unwrap().mark_discarded(at_ms)).unwrap();
}

fn hint(store: &Path) -> StoreHint { layer_core::package::session_store::store_hint(store).unwrap() }

#[test]
fn deleted_drawings_in_closed_windows_are_listed_restored_and_expire() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let localizer = layer_ui::Localizer::new(layer_ui::UiLanguage::English);
    for layout in PER_WINDOW {
        let sessions = scratch("deleted-elsewhere");
        let packed = sessions.join("packed");
        listed_store(&sessions, layout, "a-own", &[(1, "first")]);
        place(&sessions, layout, "damaged", b"{not json", &[]);
        let copies = ["closed", "open", "damaged", "unreadable"].map(|window| {
            std::fs::create_dir_all(layout.stores_path(&packed, window)).unwrap();
            layout.stores_path(&packed, window).join(format!("{window}-work"))
        });
        for copy in &copies { discarded_copy(copy, now); }
        let expired = copies[0].with_file_name("expired");
        discarded_copy(&expired, 0);
        std::fs::create_dir_all(copies[3].join("packs")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("elsewhere", copies[3].join("packs/odd")).unwrap();
        #[cfg(not(unix))]
        std::fs::create_dir(copies[3].join("packs/odd")).unwrap();
        let open_elsewhere = OwnerLock::claim(&layout.lock_path(&packed, "open")).unwrap().unwrap();

        let (mut window, _) = pollster::block_on(crate::recovery::open(&sessions, layout)).unwrap().unwrap();
        pollster::block_on(window.checkpoint(Vec::new(), 0, false, Vec::new())).unwrap();
        assert!(destroyed(&expired), "{layout:?}");
        let mut found = pollster::block_on(window.discarded()).unwrap();
        found.sort_by(|a, b| a.key.cmp(&b.key));
        assert_eq!(found.iter().map(|entry| entry.key.as_str()).collect::<Vec<_>>(), ["closed-work", "damaged-work"], "{layout:?}: one that can't be read hides no other");
        assert!(matches!(hint(&copies[3]), StoreHint::Discarded { .. }), "{layout:?}");
        assert!(found.iter().all(|entry| entry.at_ms == now && entry.size.is_some() && entry.bytes > 0), "{layout:?}: {found:?}");

        let copy = pollster::block_on(window.restore_discarded(&found[0], 7, None, &localizer)).unwrap();
        assert!(destroyed(&copies[0]) && window.saved_keys().contains(&copy.key), "{layout:?}");
        let ticket = pollster::block_on(window.begin(&copy.key)).unwrap();
        assert!(pollster::block_on(window.restore(&ticket)).unwrap().is_some(), "{layout:?}");
        pollster::block_on(window.delete_discarded(&found[1])).unwrap();
        assert!(destroyed(&copies[2]) && matches!(hint(&copies[1]), StoreHint::Discarded { .. }), "{layout:?}");
        assert!(pollster::block_on(window.discarded()).unwrap().is_empty(), "{layout:?}");
        drop((window, open_elsewhere));
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_damaged_drawing_is_marked_in_place_or_leaves_the_list_unmarked() {
    for layout in LAYOUTS {
        for broken_head in [false, true] {
            let sessions = scratch("deleted-damaged");
            let store = listed_store(&sessions, layout, "own", &[(1, "first")]).remove(0);
            if broken_head {
                std::fs::write(store.join("head.1"), b"broken").unwrap();
            } else {
                for generation in std::fs::read_dir(store.join("generations")).unwrap() { std::fs::write(generation.unwrap().path(), b"broken").unwrap(); }
            }
            let before = std::fs::read(store.join("head.1")).unwrap();
            let (mut window, _) = pollster::block_on(crate::recovery::open(&sessions, layout)).unwrap().unwrap();
            let ticket = pollster::block_on(window.begin("first")).unwrap();
            let refusal = pollster::block_on(window.restore(&ticket)).err().unwrap();
            pollster::block_on(window.end(&ticket, Err(refusal))).unwrap();
            pollster::block_on(window.discard(SessionDrawing { id: 1, key: "first".into() }, None, u64::MAX)).unwrap();
            assert!(window.saved_keys().is_empty(), "{layout:?}");
            let found = pollster::block_on(window.discarded()).unwrap();
            if broken_head {
                assert!(found.is_empty() && std::fs::read(store.join("head.1")).unwrap() == before, "{layout:?}");
            } else {
                assert_eq!(found.iter().map(|entry| (entry.key.as_str(), entry.size)).collect::<Vec<_>>(), [("first", None)], "{layout:?}");
                assert!(pollster::block_on(window.restore_discarded(&found[0], 7, None, &layer_ui::Localizer::new(layer_ui::UiLanguage::English))).is_err(), "{layout:?}");
                assert_eq!(pollster::block_on(window.discarded()).unwrap(), found, "{layout:?}");
            }
            drop(window);
            std::fs::remove_dir_all(sessions).unwrap();
        }
    }
}

#[cfg(unix)]
#[test]
fn a_damaged_copy_leaves_the_list_unmarked_only_when_both_its_heads_were_read() {
    use std::os::unix::fs::PermissionsExt;
    for (layout, readable) in PER_WINDOW.into_iter().flat_map(|layout| [(layout, true), (layout, false)]) {
        let sessions = scratch("discard-without-head");
        let manifest = SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: "broken".into() }], 1, false).unwrap();
        place(&sessions, layout, "window", &serde_json::to_vec(&manifest).unwrap(), &[("broken", &compat("1.1.0").join("drawing-a"))]);
        let store = layout.stores_path(&sessions.join("packed"), "window").join("broken");
        for slot in ["head.0", "head.1"] { std::fs::write(store.join(slot), b"not a head").unwrap(); }
        let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        let (ticket, restored) = attempt(&mut window, &[]);
        window.end(&ticket, Err(restored.err().unwrap())).unwrap();
        let before = store_files(&store);
        let mode = |mode| std::fs::set_permissions(store.join("head.0"), std::fs::Permissions::from_mode(mode)).unwrap();
        if !readable { mode(0o000); }
        let broken = SessionDrawing { id: 0, key: "broken".into() };
        let discarded = pollster::block_on(RecoverySession::discard(&mut window.0, broken, None, 1_000));
        let asked = matches!(window.next(&[]), RecoveryStep::Choose(choices) if choices[0].0.key == "broken");
        assert_eq!((discarded.is_ok(), asked, listed(&window).is_empty()), (readable, !readable, readable), "{layout:?}: {discarded:?}");
        assert!(pollster::block_on(RecoverySession::discarded(&mut window.0)).unwrap().is_empty(), "{layout:?}");
        mode(0o644);
        pollster::block_on(window.0.sweep(true));
        assert_eq!(store_files(&store), before, "{layout:?}: the folder stays as it was, also after a sweep");
        drop(window);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_discard_is_in_both_head_slots_and_out_of_the_list_of_a_real_folder() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    for layout in PER_WINDOW {
        let sessions = scratch("discarded-slots");
        let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        let (packed, window_key) = (sessions.join("packed"), window.key().to_owned());
        let list = || SessionManifest::read(&layout.manifest_path(&packed, &window_key)).unwrap().unwrap().drawings;
        let (capture, _) = capture_with_step(None, None, &DestinationFingerprint::read(&b"harbour"[..]).unwrap());
        let drawing = SessionDrawing { id: 1, key: window.stores().bind(1, None).unwrap().key().to_owned() };
        pollster::block_on(RecoverySession::discard(&mut window.0, drawing.clone(), Some(capture), now)).unwrap();
        assert!(list().is_empty(), "{layout:?}");
        let store = layout.stores_path(&packed, &window_key).join(&drawing.key);
        let slots = ["head.0", "head.1"].map(|slot| std::fs::read(store.join(slot)).unwrap());
        for (first, second) in [(Some(&slots[0][..]), None), (None, Some(&slots[1][..]))] {
            let mark = layer_core::package::session_store::decode_store_hint(false, false, first, second, None);
            assert!(matches!(mark, StoreHint::Discarded { at_ms, .. } if at_ms == now), "{layout:?}, first slot {}: {mark:?}", first.is_some());
        }
        let entry = pollster::block_on(RecoverySession::discarded(&mut window.0)).unwrap().remove(0);
        let copy = pollster::block_on(RecoverySession::restore_discarded(&mut window.0, &entry, 2, None, &layer_ui::Localizer::new(layer_ui::UiLanguage::English))).unwrap();
        assert_eq!(list(), [copy], "{layout:?}");
        assert!(destroyed(&store), "{layout:?}");
        drop(window);
        std::fs::remove_dir_all(sessions).unwrap();
    }
}

#[test]
fn a_failed_capture_write_does_not_stop_other_drawings() {
    let layout = SessionLayout::WINDOWS;
    let new_session = || {
        let document = layer_core::Document::new(PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        UiSession::new(crate::Renderer::default(), document, [256; 2], Platform::Gtk).unwrap()
    };
    let capture_of = |drawing: &SessionDrawing, session: &UiSession<crate::Renderer>| {
        Capture { drawing: drawing.clone(), capture: session.capture_session().unwrap(), stamp: session.session_stamp() }
    };
    let read_revision = |path: &Path| {
        let mut store = pollster::block_on(SessionStore::open(path)).unwrap();
        let open = pollster::block_on(store.load_checked(ProjectLimits::for_import(), &AtomicBool::new(false), MemoryBudget::process(), SessionRestore::validate_core))
            .unwrap().expect("stored checkpoint");
        (open.editor.document().revision, open.editor.document().artwork.paint.iter().count())
    };

    for clean_exit in [false, true] {
        let sessions = scratch("write-captures-partial");
        let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        let window_key = window.key().to_owned();
        let stores_dir = layout.stores_path(&sessions.join("packed"), &window_key);
        let live: Vec<_> = (1..=3).map(|id| allocated(&window, id)).collect();
        let mut drawings: Vec<_> = (0..3).map(|_| new_session()).collect();
        let initial: Vec<_> = live.iter().zip(&drawings).map(|(d, s)| capture_of(d, s)).collect();
        window.checkpoint(live.clone(), 1, false, initial).unwrap();

        for session in &mut drawings {
            session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
        }
        let expected: Vec<_> = drawings.iter().map(|s| (s.engine().document().revision, s.engine().document().artwork.paint.iter().count())).collect();
        let fresh: Vec<_> = live.iter().zip(&drawings).map(|(d, s)| capture_of(d, s)).collect();

        let broken = stores_dir.join(&live[1].key).join("generations");
        std::fs::remove_dir_all(&broken).unwrap();
        std::fs::write(&broken, b"not a directory").unwrap();

        let result = window.checkpoint(live.clone(), 1, clean_exit, fresh);
        assert!(result.is_err(), "clean_exit={clean_exit}: middle drawing failure is returned");
        assert!(!saved_list(&sessions, layout, &window_key).clean_exit, "clean_exit={clean_exit}: no clean exit on write error");
        assert!(window.stores().is_current(1, &drawings[0].session_stamp()));
        assert!(!window.stores().is_current(2, &drawings[1].session_stamp()));
        assert!(window.stores().is_current(3, &drawings[2].session_stamp()));
        drop(window);

        assert_eq!(read_revision(&stores_dir.join(&live[0].key)), expected[0], "clean_exit={clean_exit}: first drawing updated");
        assert_eq!(read_revision(&stores_dir.join(&live[2].key)), expected[2], "clean_exit={clean_exit}: third drawing updated past middle failure");
        std::fs::remove_dir_all(sessions).unwrap();
    }

    let sessions = scratch("write-captures-unbound");
    let (mut window, _) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
    let window_key = window.key().to_owned();
    let stores_dir = layout.stores_path(&sessions.join("packed"), &window_key);
    let live: Vec<_> = (1..=3).map(|id| allocated(&window, id)).collect();
    let mut drawings: Vec<_> = (0..3).map(|_| new_session()).collect();
    let initial: Vec<_> = live.iter().zip(&drawings).map(|(d, s)| capture_of(d, s)).collect();
    window.checkpoint(live.clone(), 1, false, initial).unwrap();

    for session in &mut drawings {
        session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
    }
    let expected: Vec<_> = drawings.iter().map(|s| (s.engine().document().revision, s.engine().document().artwork.paint.iter().count())).collect();
    let fresh: Vec<_> = live.iter().zip(&drawings).map(|(d, s)| capture_of(d, s)).collect();
    window.stores().release_binding(2);

    let result = pollster::block_on(crate::recovery::CopyOps::write_captures(window.stores(), &live, fresh, true));
    assert!(result.is_err(), "missing middle binding is returned");
    assert!(window.stores().is_current(1, &drawings[0].session_stamp()));
    assert!(window.stores().is_current(3, &drawings[2].session_stamp()));
    drop(window);
    assert_eq!(read_revision(&stores_dir.join(&live[0].key)), expected[0]);
    assert_eq!(read_revision(&stores_dir.join(&live[2].key)), expected[2]);
    std::fs::remove_dir_all(sessions).unwrap();
}
