use super::*;
use crate::session_stores::StoreWork;
use layer_core::package::{session_store::{CompactionActivity, MetadataStore, NativeStoreOpener, SessionImportError, SessionStore, import_session_directories, store_retired}, storage_budget::StorageFacts,
    store_io::{DirectoryEntry, FileAccess, FileFuture, FileTransport, NativeTransport, Removal, StoreFile}};
use layer_ui::{Platform, UiSession, session_recovery::{SessionCapture, SessionStamp, away::{AWAY_FOLDER, saved_names}}};
use std::{cell::RefCell, collections::VecDeque, sync::{Mutex, mpsc}, time::Duration};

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

fn listed<S: SessionStorage>(window: &RecoveryWindow<S>) -> Vec<String> { window.manifest().drawings.iter().map(|drawing| drawing.key.clone()).collect() }

fn attempt<S: SessionStorage>(window: &mut RecoveryWindow<S>, live: &[&str]) -> (RestoreTicket, Result<Restored, String>) {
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

fn allocated<S: SessionStorage>(window: &RecoveryWindow<S>, id: u64) -> SessionDrawing {
    SessionDrawing { id, key: window.stores().bind(id, None).unwrap().key().to_owned() }
}

fn capture(drawing: &SessionDrawing) -> Capture {
    let (capture, stamp) = blank_capture();
    Capture { drawing: drawing.clone(), capture, stamp, prepare: None }
}

#[derive(Clone, Copy)]
enum Fault { Pass, Refused, Unsynced, RenameThenRetire(&'static str) }

struct Scripted { inner: NativeSessionStorage, faults: RefCell<VecDeque<Fault>>, retire: Option<String>, parked: Arc<Mutex<Option<Vec<StoreWork>>>> }

impl Scripted {
    fn open(sessions: &Path, layout: SessionLayout, faults: impl IntoIterator<Item = Fault>) -> Self {
        Self { inner: NativeSessionStorage::open(sessions, layout).unwrap(), faults: RefCell::new(faults.into_iter().collect()), retire: None, parked: Arc::default() }
    }
}

impl SessionStorage for Scripted {
    type Lease = NativeLease<OwnerLock>;
    type Scan = NativeScan;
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
                let _ = self.inner.stores(lease).and_then(|stores| stores.retire_copy(drawing)).and_then(|reply| reply.wait_on_worker());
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
            .holding(Arc::new(Refusing(self.retire.clone(), lease.0.clone())))
    }
    fn collect(&self, lease: &Self::Lease, live: &BTreeSet<String>, cancel: &AtomicBool) -> Result<usize, String> { self.inner.collect(lease, live, cancel) }
    fn restore_cause(&self, lease: &Self::Lease, drawing: &str) -> Result<Option<String>, String> { self.inner.restore_cause(lease, drawing) }
    fn record_restore_cause(&self, lease: &Self::Lease, drawing: &str, cause: Option<&str>) -> Result<(), String> {
        self.inner.record_restore_cause(lease, drawing, cause)
    }
}

struct Refusing(Option<String>, Arc<NativeWindow<OwnerLock>>);

impl WindowLease for Refusing {
    fn admit_retirement(&self, drawing: &str) -> Result<Box<dyn Send>, String> {
        self.0.clone().map_or_else(|| self.1.admit_retirement(drawing), Err)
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
    pollster::block_on(collect_unreferenced_stores(&dir, &reachable, &AtomicBool::new(false)));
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
        pollster::block_on(collect_unreferenced_stores(&window, &reachable, &AtomicBool::new(false)));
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
                let mut session = UiSession::from_project(crate::Renderer::default(), restored.restore.document().clone(), None, [500, 400], Platform::Gtk).unwrap();
                let observed = restored.restore.state.destination.clone();
                session.restore_session(*restored.restore, restored.recovered, observed).unwrap();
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
    std::fs::remove_file(orphan.join("head.1")).unwrap();
    opened(&orphan);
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
        assert_eq!(storage.collect(&lease, &BTreeSet::new(), &AtomicBool::new(false)).unwrap(), 0, "{layout:?}");
        let stores = storage.stores(&lease).unwrap();
        assert!(stores.retire_copy("drawing-a").unwrap().wait_on_worker().is_err(), "{layout:?} drawing storage asks the lists first");
        let binding = stores.adopt_listed(1, "drawing-a").unwrap();
        assert!(pollster::block_on(binding.with_store(async |store| store.retire().await)).is_err(), "{layout:?} a handed-out binding asks the lists too");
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
            assert_eq!(window.key(), "newer", "{layout:?}");
            if restart == 0 {
                let [set_aside] = &opening.set_aside[..] else { panic!("{layout:?} reports the set-aside list") };
                assert!(set_aside.path.strip_prefix(&sessions).is_ok_and(|inside| inside.to_string_lossy().contains("preserved-")), "{layout:?}");
                assert_eq!(std::fs::read(&set_aside.path).unwrap(), b"{not json", "{layout:?}");
                kept = if layout.per_window { set_aside.path.with_file_name("kept") } else { packed.join("kept") };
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
                RecoveryStep::Busy | RecoveryStep::Done => break,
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
    window.checkpoint(vec![fresh.clone()], 1, false, vec![Capture { drawing: fresh.clone(), capture: current.capture.clone(), stamp: current.stamp.clone(), prepare: None }]).unwrap();
    *parked.lock().unwrap() = Some(Vec::new());
    window.stores().retire(fresh.id).unwrap();
    assert!(window.checkpoint(vec![fresh.clone()], 1, true, vec![current, capture(&fresh)]).is_err(), "two captures of one drawing are refused");
    assert!(!saved_list(&sessions, SessionLayout::WINDOWS, window.key()).clean_exit);
    drop(parked.lock().unwrap().take());
    let other = allocated(&window, 2);
    window.checkpoint(vec![fresh.clone(), other.clone()], 1, false, Vec::new()).unwrap();
    assert!(window.checkpoint(vec![fresh.clone()], 1, false, vec![capture(&other)]).is_err(), "a listed drawing that is not live is not captured");
    assert!(!has_head(&SessionLayout::WINDOWS.stores_path(&sessions.join("packed"), window.key()).join(&other.key)));
    window.checkpoint(vec![fresh.clone()], 1, false, vec![capture(&fresh)]).unwrap();
    *parked.lock().unwrap() = Some(Vec::new());
    window.stores().retire(fresh.id).unwrap();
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
    storage.retire = Some("The drawing copy could not be removed".into());
    let (mut window, _) = RecoveryWindow::open(storage, None).unwrap();
    window.close("first").unwrap();
    window.close("second").unwrap();
    assert!(listed(&window).is_empty() && saved_list(&sessions, SessionLayout::WINDOWS, "window").drawings.is_empty());
    assert_eq!(window.take_warnings().len(), 2, "both cleanup failures are reported");
    assert!(has_head(&stores.join("second")), "an unflushed close keeps the copy for collection");
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_refused_restore_end_moves_the_binding_only_once_published() {
    let sessions = scratch("end");
    place(&sessions, SessionLayout::WINDOWS, "window", &released(), &[("drawing-a", &compat("1.1.0").join("drawing-a"))]);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(&sessions, SessionLayout::WINDOWS, [Fault::Pass, Fault::Refused]), None).unwrap();
    let bound = |window: &RecoveryWindow<Scripted>| window.stores().bindings().into_iter().filter(|(id, _)| *id <= MAX_SESSION_DRAWING_ID)
        .map(|(id, store)| (id, store.key().to_owned())).collect::<BTreeMap<_, _>>();
    let (ticket, restored) = attempt(&mut window, &[]);
    restored.unwrap();
    assert!(window.end(&ticket, Ok(9)).is_err());
    assert!(bound(&window).is_empty(), "a refused end keeps the restore binding");
    window.end(&ticket, Ok(10)).unwrap();
    assert_eq!(bound(&window), BTreeMap::from([(10, "drawing-a".to_owned())]));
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
    window.close("first").unwrap();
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
            std::fs::read_dir(&sessions).unwrap().flatten().map(|entry| entry.path()).find(|path| path.to_string_lossy().contains("preserved-")).unwrap().join("kept")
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
        let stores = storage.stores(&lease).unwrap();
        assert!(stores.retire_copy(&key).unwrap().wait_on_worker().is_err());
        assert!(stores.prepare_retirement(&key).unwrap().wait_on_worker().is_err());
        let binding = stores.adopt_listed(1, &key).unwrap();
        assert!(pollster::block_on(binding.with_store(async |store| store.retire().await)).is_err());
        let replaced = pollster::block_on(binding.with_store(async |store| {
            store.guard_retirement(Arc::new(|| Ok(Box::new(()) as Box<dyn Send>)))?;
            store.retire().await
        }));
        assert!(replaced.is_err());
        assert!(storage.collect(&lease, &BTreeSet::new(), &AtomicBool::new(false)).is_ok());
    }
    protected
}

fn set_aside_lists_then_released_restarts(sessions: &Path) -> Vec<PathBuf> {
    let mut protected = Vec::new();
    for layout in [SessionLayout::GTK, SessionLayout::WINDOWS] {
        let root = sessions.join(format!("{}", layout.manifest.len()));
        listed_store(&root, layout, "broken", &[(1, "kept")]);
        std::fs::write(layout.manifest_path(&root.join("packed"), "broken"), b"{not json").unwrap();
        let (_window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&root, layout).unwrap(), None).unwrap();
        let [set_aside] = &opening.set_aside[..] else { panic!("{layout:?} sets the list aside") };
        protected.push(if layout.per_window { set_aside.path.with_file_name("kept") } else { root.join("packed").join("kept") });
        drop(_window);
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
            let aside = std::fs::read_dir(&root).unwrap().flatten().map(|entry| entry.path()).find(|path| path.to_string_lossy().contains("preserved-")).unwrap();
            protected = protected.into_iter().map(|store| if store.ends_with("kept") && store.starts_with(&root) { aside.join("kept") } else { store }).collect();
        }
    }
    protected
}

fn unflushed_closes_then_every_collector(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::GTK, "window", &[(1, "first")]);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(sessions, SessionLayout::GTK, [Fault::Unsynced, Fault::Refused]), None).unwrap();
    window.close("first").unwrap();
    assert!(window.stores().retire_copy("first").unwrap().wait_on_worker().is_err(), "the issuing window waits for its list");
    let sibling = NativeSessionStorage::open(sessions, SessionLayout::GTK).unwrap();
    let lease = sibling.create("sibling").unwrap();
    assert!(sibling.stores(&lease).unwrap().retire_copy("first").unwrap().wait_on_worker().is_err(), "a sibling waits for the list");
    released_gtk_restart(sessions);
    drop(window);
    released_gtk_restart(sessions);
    sibling.collect(&lease, &BTreeSet::new(), &AtomicBool::new(false)).unwrap();
    protected
}

fn refused_close_keeps_its_drawing_unmarked(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::WINDOWS, "window", &[(1, "first")]);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(sessions, SessionLayout::WINDOWS, [Fault::Refused]), None).unwrap();
    assert!(window.close("first").is_err());
    assert!(!protected[0].join(".retiring").exists(), "the close withdrew the old mark and wrote none");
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
    assert!(window.stores().retire_copy("shared").unwrap().wait_on_worker().is_err());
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
fn captures_must_match_the_drawings_their_ids_are_bound_to() {
    let sessions = scratch("swap");
    let (mut window, _) = RecoveryWindow::open(Scripted::open(&sessions, SessionLayout::WINDOWS, []), None).unwrap();
    let (a, b) = (allocated(&window, 1), allocated(&window, 2));
    window.checkpoint(vec![a.clone(), b.clone()], 1, false, vec![capture(&a), capture(&b)]).unwrap();
    let swapped = [SessionDrawing { id: 2, key: a.key.clone() }, SessionDrawing { id: 1, key: b.key.clone() }, allocated(&window, 3)];
    assert!(window.checkpoint(swapped.to_vec(), 2, true, swapped.iter().map(capture).collect()).is_err(), "swapped identities are refused");
    assert_eq!(saved_list(&sessions, SessionLayout::WINDOWS, window.key()).drawings, [a.clone(), b.clone()], "nothing is staged under swapped identities");
    let bound = window.stores().bindings().into_iter().map(|(id, store)| (id, store.key().to_owned())).collect::<BTreeMap<_, _>>();
    assert_eq!((&bound[&1], &bound[&2]), (&a.key, &b.key), "the bindings stay as they were");
    assert!(!saved_list(&sessions, SessionLayout::WINDOWS, window.key()).clean_exit);
    drop(window);
    std::fs::remove_dir_all(sessions).unwrap();
}

#[test]
fn a_window_dropped_before_its_list_is_flushed_keeps_only_its_drawings_from_siblings() {
    let sessions = scratch("dropped-unflushed");
    let first = listed_store(&sessions, SessionLayout::GTK, "window", &[(1, "first")]).remove(0);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(&sessions, SessionLayout::GTK, [Fault::Unsynced, Fault::Refused]), None).unwrap();
    window.close("first").unwrap();
    drop(window);
    let orphan = sessions.join("packed").join("orphan");
    copy_tree(&compat("1.1.0").join("drawing-a"), &orphan);
    std::fs::remove_file(orphan.join("head.1")).unwrap();
    opened(&orphan);
    let sibling = NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap();
    let lease = sibling.create("sibling").unwrap();
    assert_eq!(sibling.collect(&lease, &BTreeSet::new(), &AtomicBool::new(false)).unwrap(), 1, "siblings keep cleaning up");
    assert!(orphan.join(".retired").exists() && has_head(&first), "only the drawings the unconfirmed lists name are kept");
    assert!(sibling.stores(&lease).unwrap().retire_copy("first").unwrap().wait_on_worker().is_err());
    drop(lease);
    std::fs::remove_dir_all(sessions).unwrap();
}

fn a_withdrawal_superseded_by_a_retire_fails_the_close(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::GTK, "window", &[(1, "first")]);
    let storage = Scripted::open(sessions, SessionLayout::GTK, []);
    let parked = storage.parked.clone();
    let (mut window, _) = RecoveryWindow::open(storage, None).unwrap();
    *parked.lock().unwrap() = Some(Vec::new());
    window.stores().retire_copy("first").unwrap();
    assert!(window.close("first").is_err(), "a withdrawal that did not happen fails the close");
    drop(parked.lock().unwrap().take());
    drop(window);
    released_gtk_restart(sessions);
    protected
}

fn a_retire_between_the_rename_and_the_flush(sessions: &Path) -> Vec<PathBuf> {
    let protected = listed_store(sessions, SessionLayout::WINDOWS, "window", &[(1, "gone")]);
    let (mut window, _) = RecoveryWindow::open(Scripted::open(sessions, SessionLayout::WINDOWS, [Fault::RenameThenRetire("gone"), Fault::Refused]), None).unwrap();
    window.close("gone").unwrap();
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
    window.close("first").unwrap();
    let alias = sessions.with_extension("alias");
    #[cfg(unix)]
    std::os::unix::fs::symlink(sessions, &alias).unwrap();
    let sibling = NativeSessionStorage::open(&alias, SessionLayout::GTK).unwrap();
    let lease = sibling.create("sibling").unwrap();
    assert!(sibling.stores(&lease).unwrap().retire_copy("first").unwrap().wait_on_worker().is_err(), "the same folder under another path shares the unconfirmed list");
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
}

fn offered<S: SessionStorage>(window: &RecoveryWindow<S>) -> Vec<String> {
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
        copy_tree(&drawing, &window_stores.join("not.a.key"));
        let (mut window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert_eq!(offered(&window), ["one", "two"], "{layout:?} every complete drawing is offered");
        let [set_aside] = &opening.set_aside[..] else { panic!("{layout:?} reports the unreadable list") };
        let aside = set_aside.path.parent().unwrap().to_path_buf();
        window.discard_set_aside(&set_aside.path).unwrap();
        assert!(!set_aside.path.exists(), "{layout:?}");
        if layout.per_window {
            assert!(!aside.join("torn").exists() && !aside.join("leaving").exists(), "{layout:?} Discard removes torn and retiring drawings");
            assert!(has_head(&aside.join("not.a.key")), "{layout:?} Discard keeps a complete drawing it could not offer");
        }
        window.choose("one", RestoreChoice::Later).unwrap();
        window.choose("two", RestoreChoice::Later).unwrap();
        let stores = layout.stores_path(&packed, window.key());
        drop(window);
        let (window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, layout).unwrap(), None).unwrap();
        assert!(opening.set_aside.is_empty(), "{layout:?}");
        assert_eq!(offered(&window), ["one", "two"], "{layout:?} drawings left for later are offered again");
        assert!(has_head(&stores.join("one")) && has_head(&stores.join("two")), "{layout:?}");
        if !layout.per_window {
            assert!(["torn", "leaving"].iter().all(|store| window_stores.join(store).join(".retired").exists()), "collection resumes once the list is discarded");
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
    let (_window, opening) = RecoveryWindow::open(NativeSessionStorage::open(&sessions, SessionLayout::GTK).unwrap(), None).unwrap();
    assert!(opening.set_aside.is_empty());
    assert!(packed.join("torn").join(".retired").exists(), "collection resumes");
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
    assert!(window.end(&ticket, Ok(5)).is_err());
    assert_eq!(cause().as_deref(), Some("The drawing could not be decoded"), "a refused end keeps the saved cause");
    assert_eq!(listed(&window), ["drawing-a"]);
    window.end(&ticket, Ok(5)).unwrap();
    assert_eq!(cause(), None, "an accepted restore clears it");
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
            let stores = storage.stores(&lease).unwrap();
            assert!(stores.retire_copy("away").unwrap().wait_on_worker().is_err(), "{layout:?} listed {listed}: direct retirement asks the list");
            assert!(stores.prepare_retirement("away").unwrap().wait_on_worker().is_err(), "{layout:?} listed {listed}");
            assert!(has_head(&home.join("away")), "{layout:?} listed {listed}: collection keeps the drawing");
            drop((stores, lease));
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
        assert!(storage.stores(&lease).unwrap().retire_copy("same").unwrap().wait_on_worker().is_err(), "{layout:?}");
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
            assert!(storage.stores(&lease).unwrap().retire_copy("away").unwrap().wait_on_worker().is_err(), "{case}");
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
    assert_eq!(pollster::block_on(collect_unreferenced_stores(&drawings, &named, &AtomicBool::new(false))), 1);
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
        pollster::block_on(collect_unreferenced_stores(&drawings, &named, &AtomicBool::new(false)))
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
    let closed = |listed| pollster::block_on(store_retired(&NativeTransport::new(drawings.join("failed")), listed)).unwrap();
    assert!(!closed(true) && closed(false), "the released import brings back a marked drawing only while a window lists it");
    pollster::block_on(store.withdraw_retirement()).unwrap();
    assert!(!closed(false), "a drawing that was opened again is no longer meant to go");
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
        Ok::<_, String>(pollster::block_on(collect_unreferenced_stores(&drawings, &named, &AtomicBool::new(false))))
    };
    assert!(sweep().is_err());
    pollster::block_on(window.set_aside()).unwrap();
    assert!(sweep().is_err(), "nobody knows any more which drawings the list named");
    assert!(has_head(&drawings.join("named")));
    std::fs::remove_dir_all(root).unwrap();
}
