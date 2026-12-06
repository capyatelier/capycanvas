use super::*;
use layer_core::package::session_store::{SessionImportError, import_session_directories};
use layer_ui::session_recovery::SessionDrawing;
use std::sync::mpsc;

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
        let binding = stores.adopt(1, "drawing-a").unwrap();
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
