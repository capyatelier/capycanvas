use super::*;
use crate::recovery::{Capture, Discarded, RecoverySession, SweepOutcome};
use crate::session_stores::SaveProof;
use layer_ui::{DestinationDoubt, DestinationFingerprint, DoubtReason, DoubtTarget};
use layer_core::package::{
    session_store::{CompactionActivity, MetadataStore, SessionStore, StoreOpener},
    storage_budget::StorageFacts,
    store_io::{DirectoryEntry, FileAccess, FileFuture, FileTransport, NativeTransport, Removal, StoreFile},
};
use layer_core::tile_io::ReadCache;
use layer_ui::session_recovery::{MAX_SESSION_DRAWINGS, RecoveryStep, RestoreChoice, SessionCapture, SessionDrawing, SessionManifest, SessionStamp, away::{AWAY_FOLDER, AwayList}};
use layer_ui::{Platform, UiSession};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};

const DRAWING_IN_USE: &str = "Recovery drawing is already open";

struct ClusterState {
    root: PathBuf,
    locks: BTreeMap<String, (u64, Weak<MockLease>)>,
    fail_window_write: BTreeSet<String>,
    fail_write_member: Option<String>,
    fail_read_dir: BTreeSet<String>,
    events: Vec<String>,
}

struct MockLease {
    state: Arc<Mutex<ClusterState>>,
    name: String,
    tab: u64,
}

impl Drop for MockLease {
    fn drop(&mut self) {
        let mut state = self.state.lock().unwrap();
        if state.locks.get(&self.name).is_some_and(|(owner, weak)| *owner == self.tab && weak.strong_count() == 0) {
            state.locks.remove(&self.name);
        }
    }
}

struct MockTransport {
    state: Arc<Mutex<ClusterState>>,
    name: String,
    inner: NativeTransport,
    _lease: Arc<MockLease>,
}

struct FailingFile(Arc<dyn StoreFile>);

impl layer_core::tile_io::RangeReader for FailingFile {
    fn read(&self, offset: u64, length: usize, crc: Option<u32>, completion: layer_core::tile_io::ReadCompletion) {
        self.0.read(offset, length, crc, completion);
    }
}

impl StoreFile for FailingFile {
    fn len(&self) -> FileFuture<'_, u64> { self.0.len() }
    fn read_at(&self, offset: u64, length: usize) -> FileFuture<'_, Arc<[u8]>> { self.0.read_at(offset, length) }
    fn write_at<'a>(&'a self, _offset: u64, _bytes: &'a [u8]) -> FileFuture<'a, ()> {
        Box::pin(std::future::ready(Err("Injected window write failure".into())))
    }
    fn flush(&self) -> FileFuture<'_, ()> { Box::pin(std::future::ready(Err("Injected window flush failure".into()))) }
}

impl FileTransport for MockTransport {
    fn storage_facts(&self) -> FileFuture<'_, StorageFacts> { self.inner.storage_facts() }
    fn open<'a>(&'a self, name: &'a str, access: FileAccess) -> FileFuture<'a, Arc<dyn StoreFile>> {
        let (fail_write, fail_read) = {
            let state = self.state.lock().unwrap();
            let fail_write = access != FileAccess::Read
                && (state.fail_window_write.contains(&self.name)
                    || (self.name.starts_with("windows/") && state.fail_write_member.as_deref() == Some(name)));
            let fail_read = access == FileAccess::Read && state.fail_read_dir.contains(&self.name);
            (fail_write, fail_read)
        };
        Box::pin(async move {
            if fail_read { return Err("Injected read failure".into()); }
            let file = self.inner.open(name, access).await?;
            if fail_write { Ok(Arc::new(FailingFile(file)) as Arc<dyn StoreFile>) } else { Ok(file) }
        })
    }
    fn list<'a>(&'a self, directory: &'a str) -> FileFuture<'a, Vec<DirectoryEntry>> {
        if self.state.lock().unwrap().fail_read_dir.contains(&self.name) {
            return Box::pin(std::future::ready(Err("Injected read failure".into())));
        }
        self.inner.list(directory)
    }
    fn remove<'a>(&'a self, name: &'a str) -> FileFuture<'a, Removal> { self.inner.remove(name) }
}

#[derive(Clone)]
struct MockTab {
    state: Arc<Mutex<ClusterState>>,
    tab: u64,
}

type Acquired<L> = Option<(Arc<dyn FileTransport>, Arc<L>)>;

impl MockTab {
    fn acquire(&self, name: &str) -> Result<Acquired<MockLease>, String> {
        let mut state = self.state.lock().unwrap();
        state.events.push(format!("tab{}:claim:{name}", self.tab));
        state.locks.retain(|_, (_, weak)| weak.strong_count() != 0);
        if let Some((owner, weak)) = state.locks.get(name) {
            if *owner != self.tab {
                return Ok(None);
            }
            if let Some(existing) = weak.upgrade() {
                let path = state.root.join(name);
                let io = Arc::new(MockTransport {
                    state: self.state.clone(),
                    name: name.to_owned(),
                    inner: NativeTransport::new(path),
                    _lease: existing.clone(),
                }) as Arc<dyn FileTransport>;
                return Ok(Some((io, existing)));
            }
        }
        let lease = Arc::new(MockLease { state: self.state.clone(), name: name.to_owned(), tab: self.tab });
        state.locks.insert(name.to_owned(), (self.tab, Arc::downgrade(&lease)));
        let path = state.root.join(name);
        let io = Arc::new(MockTransport {
            state: self.state.clone(),
            name: name.to_owned(),
            inner: NativeTransport::new(path),
            _lease: lease.clone(),
        }) as Arc<dyn FileTransport>;
        Ok(Some((io, lease)))
    }

    fn stores(&self) -> SessionStores {
        struct Opener(MockTab);
        impl StoreOpener for Opener {
            fn storage_facts<'a>(&'a self, path: &'a Path) -> FileFuture<'a, StorageFacts> {
                let root = self.0.state.lock().unwrap().root.join(path);
                Box::pin(async move { NativeTransport::new(root).storage_facts().await })
            }
            fn open<'a>(&'a self, path: &'a Path, retirement: bool) -> FileFuture<'a, Option<SessionStore>> {
                let tab = self.0.clone();
                let name = path.to_string_lossy().into_owned();
                Box::pin(async move {
                    let Some((io, lease)) = tab.acquire(&name)? else { return Err(DRAWING_IN_USE.into()); };
                    let lease = lease as Arc<dyn Send + Sync>;
                    if retirement {
                        if io.list("").await?.is_empty() {
                            return Ok(None);
                        }
                        SessionStore::retirement_transport(path.into(), io, lease).await
                    } else {
                        SessionStore::open_transport(path.into(), io, lease, ReadCache::process()).await.map(Some)
                    }
                })
            }
        }
        SessionStores::with_opener(
            PathBuf::from("drawings"),
            Arc::new(Opener(self.clone())),
            Arc::new(|work| work.run()),
            Arc::new(|| {}),
            || 0,
            CompactionActivity::default(),
        )
    }
}

impl WebStoreHost for MockTab {
    fn list_directories<'a>(&'a self, name: &'a str) -> Pending<'a, Result<Vec<String>, String>> {
        let dir = self.state.lock().unwrap().root.join(name);
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && let Some(name) = entry.file_name().to_str()
                {
                    out.push(name.to_owned());
                }
            }
        }
        out.sort();
        Box::pin(std::future::ready(Ok(out)))
    }
    fn read_window<'a>(&'a self, key: &'a str) -> Pending<'a, Result<MetadataSnapshot, String>> {
        let window = self.state.lock().unwrap().root.join("windows").join(key);
        let read = |path: &Path| std::fs::read(path).ok();
        let generations = std::fs::read_dir(window.join("generations")).into_iter().flatten().flatten().map(|entry| (entry.file_name().into_string().unwrap(), read(&entry.path()).unwrap())).collect();
        Box::pin(std::future::ready(Ok(MetadataSnapshot { slots: [read(&window.join("head.0")), read(&window.join("head.1"))], set_aside: window.join(".damaged").exists(), generations })))
    }

    fn read_heads<'a>(&'a self, skip: &'a BTreeSet<String>) -> Pending<'a, Result<Vec<(String, StoreHint)>, String>> {
        let dir = self.state.lock().unwrap().root.join("drawings");
        let skip = skip.clone();
        Box::pin(async move {
            let mut out = Vec::new();
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    if !entry.file_type().is_ok_and(|k| k.is_dir()) { continue; }
                    let Some(key) = entry.file_name().to_str().map(str::to_owned) else { continue };
                    if check_store_key(&key).is_err() || skip.contains(&key) { continue; }
                    let hint = layer_core::package::session_store::store_hint(&entry.path()).unwrap_or(StoreHint::Keep);
                    out.push((key, hint));
                }
            }
            out.sort_by(|a, b| a.0.cmp(&b.0));
            Ok(out)
        })
    }

    fn claim_window<'a>(&'a self, key: &'a str, _transient: Option<Arc<AtomicBool>>) -> Pending<'a, Result<Option<Arc<dyn FileTransport>>, String>> {
        let out = self.acquire(&format!("windows/{key}")).map(|opt| opt.map(|(io, _)| io));
        Box::pin(std::future::ready(out))
    }

    fn claim_drawing<'a>(&'a self, key: &'a str) -> Pending<'a, Result<Option<DrawingGuard>, String>> {
        let out = self.acquire(&format!("drawings/{key}")).map(|opt| {
            opt.map(|(io, lease)| DrawingGuard { io, lease: lease as Arc<dyn Send + Sync> })
        });
        Box::pin(std::future::ready(out))
    }

    fn claim_lists_gate<'a>(&'a self) -> Pending<'a, Result<Option<Arc<dyn FileTransport>>, String>> {
        let out = self.acquire(AWAY_FOLDER).map(|opt| opt.map(|(io, _)| io));
        Box::pin(std::future::ready(out))
    }
}

struct MockCluster {
    root: PathBuf,
    state: Arc<Mutex<ClusterState>>,
}

impl MockCluster {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("capy-browser-recovery-{tag}-{}", PortableId::random()));
        std::fs::create_dir_all(root.join("windows")).unwrap();
        std::fs::create_dir_all(root.join("drawings")).unwrap();
        let state = Arc::new(Mutex::new(ClusterState {
            root: root.clone(),
            locks: BTreeMap::new(),
            fail_window_write: BTreeSet::new(),
            fail_write_member: None,
            fail_read_dir: BTreeSet::new(),
            events: Vec::new(),
        }));
        Self { root, state }
    }

    fn tab(&self, tab: u64) -> MockTab {
        MockTab { state: self.state.clone(), tab }
    }

    fn seed_window(&self, key: &str, manifest: &SessionManifest) {
        let dir = self.root.join("windows").join(key);
        std::fs::create_dir_all(&dir).unwrap();
        let store = MetadataStore::new(Arc::new(NativeTransport::new(dir)), WINDOW_BYTES);
        pollster::block_on(publish_window_list(&store, manifest)).unwrap();
    }

    fn seed_damaged_window(&self, key: &str) {
        let dir = self.root.join("windows").join(key);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("head.1"), vec![0u8; 2048]).unwrap();
    }

    fn seed_drawing(&self, key: &str) {
        let dir = self.root.join("drawings").join(key);
        let mut store = pollster::block_on(SessionStore::open(&dir)).unwrap();
        let (cap, _) = blank_capture();
        pollster::block_on(cap.checkpoint(&mut store, &AtomicBool::new(false))).unwrap();
    }

    fn has_head(&self, key: &str) -> bool {
        let dir = self.root.join("drawings").join(key);
        ["head.0", "head.1", "head.json"].iter().any(|name| dir.join(name).exists())
    }
}

impl Drop for MockCluster {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn blank_capture() -> (SessionCapture, SessionStamp) {
    let document = layer_core::Document::new(
        PortableId::random(),
        64,
        64,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    let session = UiSession::new(crate::Renderer::default(), document, [256; 2], Platform::Gtk).unwrap();
    (session.capture_session().unwrap(), session.session_stamp())
}

fn make_capture(drawing: &SessionDrawing) -> Capture {
    let (capture, stamp) = blank_capture();
    Capture { drawing: drawing.clone(), capture, stamp }
}

#[test]
fn claim_merges_free_windows_leaves_oversized_donor_and_rescues_within_limit() {
    let cluster = MockCluster::new("merge-limit");
    let drawings_w1: Vec<SessionDrawing> = (1..=MAX_SESSION_DRAWINGS - 2)
        .map(|i| SessionDrawing { id: i as u64, key: format!("a{i}") })
        .collect();
    let w1 = SessionManifest::default().reconcile(drawings_w1, 1, false).unwrap();
    let w2 = SessionManifest::default()
        .reconcile(vec![SessionDrawing { id: 1, key: "b1".into() }], 1, true)
        .unwrap();
    let w3 = SessionManifest::default()
        .reconcile(
            vec![
                SessionDrawing { id: 1, key: "c1".into() },
                SessionDrawing { id: 2, key: "c2".into() },
            ],
            1,
            false,
        )
        .unwrap();
    cluster.seed_window("w1", &w1);
    cluster.seed_window("w2", &w2);
    cluster.seed_window("w3", &w3);
    cluster.seed_damaged_window("w4_damaged");
    cluster.seed_drawing("c1");
    cluster.seed_drawing("r0_marked");
    cluster.seed_drawing("r1_fit");
    cluster.seed_drawing("r2_overflow");
    {
        let mut store = pollster::block_on(SessionStore::open(&cluster.root.join("drawings/r0_marked"))).unwrap();
        pollster::block_on(store.mark_unneeded()).unwrap();
    }
    std::fs::write(cluster.root.join("drawings/r1_fit/.retiring"), b"retiring\n").unwrap();

    let tab0 = cluster.tab(0);
    let mut opening = Opening::default();
    let win = pollster::block_on(start_with(tab0.clone(), tab0.stores(), &mut opening)).unwrap();

    assert_eq!(win.key(), "w1");
    assert_eq!(win.manifest().drawings.len(), MAX_SESSION_DRAWINGS);
    assert!(win.manifest().drawings.iter().any(|d| d.key == "b1"), "w2 merged into w1");
    assert!(!win.manifest().drawings.iter().any(|d| d.key == "r0_marked"), "copy marked Unneeded is not rescued");
    assert!(win.manifest().drawings.iter().any(|d| d.key == "r1_fit"), "old .retiring readable head rescued to fit");
    assert!(!win.manifest().drawings.iter().any(|d| d.key == "c1"), "untouched donor key excluded from rescue");
    assert!(!win.manifest().drawings.iter().any(|d| d.key == "r2_overflow"), "overflow drawing left behind");
    assert_eq!(opening.others, 1, "oversized w3 reported as another window");
    assert_eq!(opening.set_aside.len(), 1);

    let w2_after = pollster::block_on(SessionManifest::read_index(&MetadataStore::new(
        Arc::new(NativeTransport::new(cluster.root.join("windows/w2"))),
        WINDOW_BYTES,
    )))
    .unwrap()
    .unwrap();
    assert!(w2_after.drawings.is_empty(), "merged donor w2 emptied after receiver published");

    let w3_after = pollster::block_on(SessionManifest::read_index(&MetadataStore::new(
        Arc::new(NativeTransport::new(cluster.root.join("windows/w3"))),
        WINDOW_BYTES,
    )))
    .unwrap()
    .unwrap();
    assert_eq!(w3_after.drawings.len(), 2, "oversized donor w3 stays untouched");

    let w4_store = MetadataStore::new(Arc::new(NativeTransport::new(cluster.root.join("windows/w4_damaged"))), WINDOW_BYTES);
    assert!(pollster::block_on(w4_store.is_set_aside()).unwrap(), "damaged list stays set-aside while r2_overflow remains");

    let tab1 = cluster.tab(1);
    let mut opening1 = Opening::default();
    let mut win1 = pollster::block_on(start_with(tab1.clone(), tab1.stores(), &mut opening1)).unwrap();
    assert_eq!(win1.key(), "w3", "later tab claims the untouched oversized donor");
    assert_eq!(win1.manifest().drawings.len(), 2);
    drop(win);

    let mut opening2 = Opening::default();
    let tab2 = cluster.tab(2);
    let _ = pollster::block_on(win1.close("c1"));
    drop(win1);
    let win2 = pollster::block_on(start_with(tab2.clone(), tab2.stores(), &mut opening2)).unwrap();
    let _ = win2;
    let _ = opening2;
}

#[test]
fn browser_sweep_takes_guard_before_lists_confirms_sibling_slots_and_retries_busy() {
    let cluster = MockCluster::new("sweep-order");
    cluster.seed_drawing("d_close");
    cluster.seed_drawing("d_sibling");
    cluster.seed_drawing("d_away");

    let w0_manifest = SessionManifest::default()
        .reconcile(vec![SessionDrawing { id: 1, key: "d_close".into() }], 1, false)
        .unwrap();
    let w1_manifest = SessionManifest::default()
        .reconcile(vec![SessionDrawing { id: 1, key: "d_sibling".into() }], 1, false)
        .unwrap();
    cluster.seed_window("w0", &w0_manifest);
    cluster.seed_window("w1", &w1_manifest);

    let away_store = AwayList::storage(Arc::new(NativeTransport::new(cluster.root.join(AWAY_FOLDER))));
    pollster::block_on(away_store.publish(
        &serde_json::to_vec(&serde_json::json!({
            "entries": [{
                "id": PortableId::random(),
                "store": { "window": serde_json::Value::Null, "key": "d_away" },
                "state": "unsaved"
            }]
        }))
        .unwrap(),
    ))
    .unwrap();
    {
        let mut store = pollster::block_on(SessionStore::open(&cluster.root.join("drawings/d_away"))).unwrap();
        pollster::block_on(store.mark_unneeded()).unwrap();
    }
    {
        let mut store = pollster::block_on(SessionStore::open(&cluster.root.join("drawings/d_sibling"))).unwrap();
        pollster::block_on(store.mark_unneeded()).unwrap();
    }

    let tab1 = cluster.tab(1);
    let _w1_lock = pollster::block_on(tab1.claim_window("w1", None)).unwrap().unwrap();
    let _d_sib_lock = pollster::block_on(tab1.claim_drawing("d_sibling")).unwrap().unwrap();

    let tab0 = cluster.tab(0);
    let mut opening = Opening::default();
    let mut win0 = pollster::block_on(start_with(tab0.clone(), tab0.stores(), &mut opening)).unwrap();
    assert_eq!(win0.key(), "w0");

    std::fs::write(cluster.root.join("windows/w1/head.0"), b"torn").unwrap();
    cluster.state.lock().unwrap().events.clear();
    pollster::block_on(win0.close("d_close")).unwrap();
    assert!(cluster.has_head("d_close"), "a busy sibling whose list can't be read keeps d_close until retry");

    let events = cluster.state.lock().unwrap().events.clone();
    let pos_drawing = events.iter().position(|e| e == "tab0:claim:drawings/d_close").expect("drawing guard claimed");
    let pos_gate = events.iter().rposition(|e| e == &format!("tab0:claim:{AWAY_FOLDER}")).expect("lists gate claimed");
    assert!(pos_drawing < pos_gate, "K's guard is acquired before the lists gate in sweep: {events:?}");

    cluster.state.lock().unwrap().events.clear();
    assert_eq!(
        pollster::block_on(crate::recovery::sweep_copy(win0.host(), "d_sibling", &BTreeSet::new())).unwrap(),
        SweepOutcome::Busy
    );
    let busy_events = cluster.state.lock().unwrap().events.clone();
    assert!(
        !busy_events.iter().any(|e| e.contains(AWAY_FOLDER)),
        "busy drawing returns before touching the lists gate: {busy_events:?}"
    );

    drop((_w1_lock, _d_sib_lock));
    std::fs::remove_file(cluster.root.join("windows/w1/head.0")).unwrap();
    assert!(!cluster.root.join("windows/w1/head.0").exists());

    pollster::block_on(win0.sweep(false));
    assert!(!cluster.has_head("d_close"), "retry deletes d_close once sibling is free");
    assert!(cluster.root.join("windows/w1/head.0").exists(), "sweep confirmed sibling window head slots");
    assert!(cluster.has_head("d_sibling"), "sibling-listed drawing survives even with Unneeded mark");
    assert!(cluster.has_head("d_away"), "put-away drawing survives even with Unneeded mark");
}

#[test]
fn browser_failed_close_publish_keeps_guard_and_freeze_until_next_confirmed_publish() {
    let cluster = MockCluster::new("failed-publish");
    let tab0 = cluster.tab(0);
    let mut opening = Opening::default();
    let mut win0 = pollster::block_on(start_with(tab0.clone(), tab0.stores(), &mut opening)).unwrap();

    let binding = win0.host().copies().bind(1, None).unwrap();
    let key = binding.key().to_owned();
    let drawing = SessionDrawing { id: 1, key: key.clone() };
    pollster::block_on(win0.checkpoint(vec![drawing.clone()], 1, false, vec![make_capture(&drawing)])).unwrap();
    assert!(cluster.has_head(&key));

    let win_name = format!("windows/{}", win0.key());
    cluster.state.lock().unwrap().fail_window_write.insert(win_name.clone());
    assert!(pollster::block_on(win0.close(&key)).is_err(), "refused W after mark surfaces error to caller");
    assert!(cluster.has_head(&key), "unconfirmed close keeps drawing on disk");

    let tab1 = cluster.tab(1);
    assert!(pollster::block_on(tab1.claim_drawing(&key)).unwrap().is_none(), "unconfirmed close keeps guard held");

    let (cap, stamp) = blank_capture();
    let late = win0.host().copies().checkpoint_bound(&binding, cap, stamp, true).unwrap();
    assert!(
        matches!(pollster::block_on(late), Ok(crate::session_stores::StoreResult::Superseded)),
        "close freeze supersedes late checkpoints without writing while W is unconfirmed"
    );
    assert!(
        win0.host().copies().adopt_binding(2, binding.clone()).is_err(),
        "close freeze refuses binding changes while W is unconfirmed"
    );
    drop(binding);
    assert!(pollster::block_on(tab1.claim_drawing(&key)).unwrap().is_none(), "window guard alone keeps drawing locked after caller drops binding");

    cluster.state.lock().unwrap().fail_window_write.remove(&win_name);
    pollster::block_on(win0.checkpoint(Vec::new(), 0, false, Vec::new())).unwrap();
    assert!(!cluster.has_head(&key), "next confirmed publish releases guard and sweeps copy");
    assert!(pollster::block_on(tab1.claim_drawing(&key)).unwrap().is_some(), "guard released after confirmation");
}

#[test]
fn browser_rescue_offers_noted_copy_and_restore_clears_retiring_note() {
    let cluster = MockCluster::new("rescue-noted");
    cluster.seed_damaged_window("w_damaged");
    cluster.seed_drawing("d_noted");
    std::fs::write(cluster.root.join("drawings/d_noted/.retiring"), b"retiring\n").unwrap();

    let tab0 = cluster.tab(0);
    let mut opening = Opening::default();
    let mut win0 = pollster::block_on(start_with(tab0.clone(), tab0.stores(), &mut opening)).unwrap();
    assert_eq!(opening.set_aside.len(), 1);
    match win0.next(&[]) {
        RecoveryStep::Choose(choices) => {
            assert_eq!(choices.len(), 1);
            assert_eq!(choices[0].0.key, "d_noted");
        }
        other => panic!("expected Choose for rescued noted drawing, got {other:?}"),
    }
    pollster::block_on(win0.choose("d_noted", RestoreChoice::Retry)).unwrap();
    let ticket = pollster::block_on(win0.begin("d_noted")).unwrap();
    let restored = pollster::block_on(win0.restore(&ticket)).unwrap().expect("readable head restores");
    assert_eq!(restored.0.key, "d_noted");
    assert!(!cluster.root.join("drawings/d_noted/.retiring").exists(), "restore removed .retiring durably");
    pollster::block_on(win0.end(&ticket, Ok(1))).unwrap();
    assert_eq!(win0.next(&["d_noted"]), RecoveryStep::Done);
}

#[test]
fn browser_failed_rescue_keeps_guards_offers_drawings_and_allows_next_checkpoint() {
    let cluster = MockCluster::new("failed-rescue-slot2");
    cluster.seed_damaged_window("w_damaged");
    cluster.seed_drawing("u1");
    cluster.seed_drawing("u2");
    cluster.state.lock().unwrap().fail_write_member = Some("head.0".into());

    let tab0 = cluster.tab(0);
    let mut opening = Opening::default();
    let mut win = pollster::block_on(start_with(tab0.clone(), tab0.stores(), &mut opening)).unwrap();
    cluster.state.lock().unwrap().fail_write_member = None;

    let tab1 = cluster.tab(1);
    assert!(pollster::block_on(tab1.claim_drawing("u1")).unwrap().is_none(), "u1 guard must stay held");
    assert!(pollster::block_on(tab1.claim_drawing("u2")).unwrap().is_none(), "u2 guard must stay held");
    assert!(win.manifest().drawings.iter().any(|d| d.key == "u1"), "u1 must still be offered");
    assert!(win.manifest().drawings.iter().any(|d| d.key == "u2"), "u2 must still be offered");
    let damaged_store = MetadataStore::new(Arc::new(NativeTransport::new(cluster.root.join("windows/w_damaged"))), WINDOW_BYTES);
    assert!(pollster::block_on(damaged_store.is_set_aside()).unwrap(), "damaged list stays until rescue write confirms");

    let binding = win.host().copies().bind(10, None).unwrap();
    let new_tab = SessionDrawing { id: 10, key: binding.key().to_owned() };
    pollster::block_on(win.checkpoint(vec![new_tab.clone()], new_tab.id, false, vec![make_capture(&new_tab)]))
        .expect("checkpoint of a new tab must succeed after failed rescue write");
    assert!(cluster.has_head(&new_tab.key));
}

#[test]
fn browser_rescue_skips_unreadable_copy_offers_neighbors_and_keeps_damaged_list() {
    let cluster = MockCluster::new("rescue-unreadable-neighbor");
    cluster.seed_damaged_window("w_damaged");
    cluster.seed_drawing("g1");
    cluster.seed_drawing("g2");
    cluster.seed_drawing("unreadable");
    cluster.state.lock().unwrap().fail_read_dir.insert("drawings/unreadable".into());

    let damaged_store = MetadataStore::new(Arc::new(NativeTransport::new(cluster.root.join("windows/w_damaged"))), WINDOW_BYTES);
    for attempt_no in 1..=2 {
        let tab = cluster.tab(attempt_no);
        let mut opening = Opening::default();
        let win = pollster::block_on(start_with(tab.clone(), tab.stores(), &mut opening)).unwrap();
        assert!(win.manifest().drawings.iter().any(|d| d.key == "g1"), "start {attempt_no}: good copy g1 must be rescued");
        assert!(win.manifest().drawings.iter().any(|d| d.key == "g2"), "start {attempt_no}: good copy g2 must be rescued");
        assert!(!win.manifest().drawings.iter().any(|d| d.key == "unreadable"));
        assert!(opening.set_aside.is_empty(), "start {attempt_no}: unreadable copy must not produce a useless set_aside Discard");
        assert!(!opening.unreadable.is_empty(), "start {attempt_no}: read error must go to opening.unreadable");
        assert!(pollster::block_on(damaged_store.is_set_aside()).unwrap(), "start {attempt_no}: damaged list stays while unreadable copy remains");
        drop(win);
    }

    cluster.state.lock().unwrap().fail_read_dir.clear();
    let tab3 = cluster.tab(3);
    let mut opening3 = Opening::default();
    let win3 = pollster::block_on(start_with(tab3.clone(), tab3.stores(), &mut opening3)).unwrap();
    assert!(win3.manifest().drawings.iter().any(|d| d.key == "g1"));
    assert!(win3.manifest().drawings.iter().any(|d| d.key == "g2"));
    assert!(win3.manifest().drawings.iter().any(|d| d.key == "unreadable"), "copy rescued once readable again");
    assert!(opening3.unreadable.is_empty(), "no unreadable notices once copy is readable");
    assert_eq!(opening3.set_aside.len(), 1);
    assert!(!pollster::block_on(damaged_store.is_set_aside()).unwrap(), "damaged list discarded once all copies rescued");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartupCutKind {
    Refused,
    Unconfirmed,
    AppEnds,
}

#[derive(Clone, Copy, Debug)]
struct StartupCut {
    at: usize,
    kind: StartupCutKind,
}

#[derive(Clone, Default)]
struct MemFileEntry {
    visible: Vec<u8>,
    durable: Option<Vec<u8>>,
    dirty: bool,
}

#[derive(Clone, Default)]
struct MemClusterDisk {
    files: BTreeMap<String, MemFileEntry>,
    dirs: BTreeSet<String>,
    writes: usize,
    cut: Option<StartupCut>,
    app_ended: bool,
}

struct MemClusterState {
    disk: MemClusterDisk,
    locks: BTreeMap<String, (u64, Weak<MemClusterLease>)>,
}

struct MemClusterLease {
    state: Arc<Mutex<MemClusterState>>,
    name: String,
    tab: u64,
}

impl Drop for MemClusterLease {
    fn drop(&mut self) {
        let mut state = self.state.lock().unwrap();
        if state.locks.get(&self.name).is_some_and(|(owner, weak)| *owner == self.tab && weak.strong_count() == 0) {
            state.locks.remove(&self.name);
        }
    }
}

struct MemClusterFile {
    state: Arc<Mutex<MemClusterState>>,
    full_path: String,
    _lease: Arc<MemClusterLease>,
}

impl layer_core::tile_io::RangeReader for MemClusterFile {
    fn read(&self, offset: u64, length: usize, crc: Option<u32>, completion: layer_core::tile_io::ReadCompletion) {
        let state = self.state.lock().unwrap();
        let res = state
            .disk
            .files
            .get(&self.full_path)
            .and_then(|e| e.visible.get(offset as usize..offset as usize + length))
            .ok_or_else(|| "Incomplete read".to_string())
            .and_then(|bytes| {
                layer_core::tile_io::verify_crc(bytes, crc)?;
                Ok(Arc::<[u8]>::from(bytes))
            });
        drop(state);
        completion.complete(res);
    }
}

impl StoreFile for MemClusterFile {
    fn len(&self) -> FileFuture<'_, u64> {
        Box::pin(async { Ok(self.state.lock().unwrap().disk.files.get(&self.full_path).map_or(0, |e| e.visible.len() as u64)) })
    }
    fn read_at(&self, offset: u64, length: usize) -> FileFuture<'_, Arc<[u8]>> {
        Box::pin(async move {
            let state = self.state.lock().unwrap();
            state
                .disk
                .files
                .get(&self.full_path)
                .and_then(|e| e.visible.get(offset as usize..offset as usize + length))
                .map(Arc::from)
                .ok_or_else(|| "Incomplete read".into())
        })
    }
    fn write_at<'a>(&'a self, offset: u64, bytes: &'a [u8]) -> FileFuture<'a, ()> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            if state.disk.app_ended { return Err("app ended".into()); }
            state.disk.writes += 1;
            if let Some(StartupCut { at, kind: StartupCutKind::Refused }) = state.disk.cut && at == state.disk.writes {
                return Err("write refused".into());
            }
            let e = state.disk.files.entry(self.full_path.clone()).or_default();
            let end = offset as usize + bytes.len();
            if e.visible.len() < end { e.visible.resize(end, 0); }
            e.visible[offset as usize..end].copy_from_slice(bytes);
            e.dirty |= !bytes.is_empty();
            if let Some(StartupCut { at, kind: StartupCutKind::AppEnds }) = state.disk.cut && at == state.disk.writes {
                state.disk.app_ended = true;
                return Err("app ended".into());
            }
            Ok(())
        })
    }
    fn flush(&self) -> FileFuture<'_, ()> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            if state.disk.app_ended { return Err("app ended".into()); }
            state.disk.writes += 1;
            match state.disk.cut {
                Some(StartupCut { at, kind: StartupCutKind::Unconfirmed }) if at == state.disk.writes => {
                    return Err("flush unconfirmed".into());
                }
                Some(StartupCut { at, kind: StartupCutKind::AppEnds }) if at == state.disk.writes => {
                    state.disk.app_ended = true;
                    return Err("app ended".into());
                }
                _ => {}
            }
            if let Some(e) = state.disk.files.get_mut(&self.full_path) && std::mem::take(&mut e.dirty) {
                e.durable = Some(e.visible.clone());
            }
            Ok(())
        })
    }
}

struct MemClusterTransport {
    state: Arc<Mutex<MemClusterState>>,
    prefix: String,
    lease: Arc<MemClusterLease>,
}

impl FileTransport for MemClusterTransport {
    fn storage_facts(&self) -> FileFuture<'_, StorageFacts> {
        Box::pin(async {
            Ok(StorageFacts {
                scope: "mem-browser-startup".into(),
                available_bytes: Some(1 << 40),
                epoch: layer_core::package::storage_budget::StorageBudget::process().sample_epoch(),
            })
        })
    }
    fn open<'a>(&'a self, name: &'a str, access: FileAccess) -> FileFuture<'a, Arc<dyn StoreFile>> {
        Box::pin(async move {
            let full = format!("{}/{name}", self.prefix);
            let mut state = self.state.lock().unwrap();
            if access != FileAccess::Read && state.disk.app_ended { return Err("app ended".into()); }
            let exists = state.disk.files.contains_key(&full);
            if access == FileAccess::Create && exists { return Err("already exists".into()); }
            if access == FileAccess::Read && !exists { return Err("not found".into()); }
            if access == FileAccess::Create {
                state.disk.writes += 1;
                if let Some(StartupCut { at, kind: StartupCutKind::Refused }) = state.disk.cut && at == state.disk.writes {
                    return Err("create refused".into());
                }
                state.disk.files.entry(full.clone()).or_default();
                if let Some(StartupCut { at, kind: StartupCutKind::AppEnds }) = state.disk.cut && at == state.disk.writes {
                    state.disk.app_ended = true;
                    return Err("app ended".into());
                }
            } else {
                state.disk.files.entry(full.clone()).or_default();
            }
            Ok(Arc::new(MemClusterFile { state: self.state.clone(), full_path: full, _lease: self.lease.clone() }) as Arc<dyn StoreFile>)
        })
    }
    fn list<'a>(&'a self, directory: &'a str) -> FileFuture<'a, Vec<DirectoryEntry>> {
        Box::pin(async move {
            let dir_prefix = if directory.is_empty() { format!("{}/", self.prefix) } else { format!("{}/{directory}/", self.prefix) };
            let state = self.state.lock().unwrap();
            let mut out = BTreeMap::new();
            for path in state.disk.files.keys() {
                if let Some(rest) = path.strip_prefix(&dir_prefix) {
                    if let Some((sub, _)) = rest.split_once('/') {
                        out.entry(sub.to_owned()).or_insert(true);
                    } else {
                        out.insert(rest.to_owned(), false);
                    }
                }
            }
            Ok(out.into_iter().map(|(name, directory)| DirectoryEntry { name, directory }).collect())
        })
    }
    fn remove<'a>(&'a self, name: &'a str) -> FileFuture<'a, Removal> {
        Box::pin(async move {
            let full = format!("{}/{name}", self.prefix);
            let mut state = self.state.lock().unwrap();
            if state.disk.app_ended { return Err("app ended".into()); }
            state.disk.writes += 1;
            match state.disk.cut {
                Some(StartupCut { at, kind: StartupCutKind::Refused }) if at == state.disk.writes => {
                    return Err("remove refused".into());
                }
                Some(StartupCut { at, kind: StartupCutKind::Unconfirmed }) if at == state.disk.writes => {
                    state.disk.files.remove(&full);
                    return Err("remove unconfirmed".into());
                }
                Some(StartupCut { at, kind: StartupCutKind::AppEnds }) if at == state.disk.writes => {
                    state.disk.files.remove(&full);
                    state.disk.app_ended = true;
                    return Err("app ended".into());
                }
                _ => {
                    state.disk.files.remove(&full);
                }
            }
            Ok(Removal { scope: "mem-browser-startup".into(), bytes: 0 })
        })
    }
}

#[derive(Clone)]
struct MemClusterTab {
    state: Arc<Mutex<MemClusterState>>,
    tab: u64,
}

impl MemClusterTab {
    fn acquire(&self, name: &str) -> Result<Acquired<MemClusterLease>, String> {
        let mut state = self.state.lock().unwrap();
        state.locks.retain(|_, (_, weak)| weak.strong_count() != 0);
        if let Some((owner, weak)) = state.locks.get(name) {
            if *owner != self.tab { return Ok(None); }
            if let Some(existing) = weak.upgrade() {
                let io = Arc::new(MemClusterTransport { state: self.state.clone(), prefix: name.to_owned(), lease: existing.clone() }) as Arc<dyn FileTransport>;
                return Ok(Some((io, existing)));
            }
        }
        let lease = Arc::new(MemClusterLease { state: self.state.clone(), name: name.to_owned(), tab: self.tab });
        state.locks.insert(name.to_owned(), (self.tab, Arc::downgrade(&lease)));
        if let Some((root, sub)) = name.split_once('/') {
            state.disk.dirs.insert(format!("{root}/{sub}"));
        }
        let io = Arc::new(MemClusterTransport { state: self.state.clone(), prefix: name.to_owned(), lease: lease.clone() }) as Arc<dyn FileTransport>;
        Ok(Some((io, lease)))
    }

    fn stores(&self) -> SessionStores {
        struct Opener(MemClusterTab);
        impl StoreOpener for Opener {
            fn storage_facts<'a>(&'a self, _path: &'a Path) -> FileFuture<'a, StorageFacts> {
                Box::pin(async {
                    Ok(StorageFacts {
                        scope: "mem-browser-startup".into(),
                        available_bytes: Some(1 << 40),
                        epoch: layer_core::package::storage_budget::StorageBudget::process().sample_epoch(),
                    })
                })
            }
            fn open<'a>(&'a self, path: &'a Path, retirement: bool) -> FileFuture<'a, Option<SessionStore>> {
                let tab = self.0.clone();
                let name = path.to_string_lossy().into_owned();
                Box::pin(async move {
                    let Some((io, lease)) = tab.acquire(&name)? else { return Err(DRAWING_IN_USE.into()); };
                    let lease = lease as Arc<dyn Send + Sync>;
                    if retirement {
                        if io.list("").await?.is_empty() { return Ok(None); }
                        SessionStore::retirement_transport(path.into(), io, lease).await
                    } else {
                        SessionStore::open_transport(path.into(), io, lease, ReadCache::process()).await.map(Some)
                    }
                })
            }
        }
        SessionStores::with_opener(
            PathBuf::from("drawings"),
            Arc::new(Opener(self.clone())),
            Arc::new(|work| work.run()),
            Arc::new(|| {}),
            || 0,
            CompactionActivity::default(),
        )
    }
}

impl WebStoreHost for MemClusterTab {
    fn read_window<'a>(&'a self, key: &'a str) -> Pending<'a, Result<MetadataSnapshot, String>> {
        let (state, folder) = (self.state.lock().unwrap(), format!("windows/{key}/generations/"));
        let read = |name: &str| state.disk.files.get(&format!("windows/{key}/{name}")).map(|file| file.visible.clone());
        let generations = state.disk.files.iter().filter_map(|(name, file)| Some((name.strip_prefix(&folder)?.to_owned(), file.visible.clone()))).collect();
        Box::pin(std::future::ready(Ok(MetadataSnapshot { slots: [read("head.0"), read("head.1")], set_aside: read(".damaged").is_some(), generations })))
    }
    fn list_directories<'a>(&'a self, name: &'a str) -> Pending<'a, Result<Vec<String>, String>> {
        let prefix = format!("{name}/");
        let state = self.state.lock().unwrap();
        let mut dirs: BTreeSet<String> = state.disk.dirs.iter().filter_map(|d| d.strip_prefix(&prefix).map(str::to_owned)).collect();
        for f in state.disk.files.keys() {
            if let Some(rest) = f.strip_prefix(&prefix) && let Some((sub, _)) = rest.split_once('/') {
                dirs.insert(sub.to_owned());
            }
        }
        Box::pin(std::future::ready(Ok(dirs.into_iter().collect())))
    }
    fn read_heads<'a>(&'a self, skip: &'a BTreeSet<String>) -> Pending<'a, Result<Vec<(String, StoreHint)>, String>> {
        let state = self.state.lock().unwrap();
        let mut dirs: BTreeSet<String> = state.disk.dirs.iter().filter_map(|d| d.strip_prefix("drawings/").map(str::to_owned)).collect();
        for f in state.disk.files.keys() {
            if let Some(rest) = f.strip_prefix("drawings/") && let Some((sub, _)) = rest.split_once('/') {
                dirs.insert(sub.to_owned());
            }
        }
        let mut out = Vec::new();
        for key in dirs {
            if check_store_key(&key).is_err() || skip.contains(&key) { continue; }
            let prefix = format!("drawings/{key}/");
            let members: Vec<&str> = state.disk.files.keys().filter_map(|k| k.strip_prefix(&prefix)).collect();
            let empty_retired = members.contains(&".retired") && members.iter().all(|m| matches!(*m, ".retired" | ".lock"));
            let retiring = (members.contains(&".retired") && !empty_retired) || members.contains(&".retiring");
            let get = |name: &str| state.disk.files.get(&format!("{prefix}{name}")).map(|e| e.visible.as_slice());
            let hint = layer_core::package::session_store::decode_store_hint(empty_retired, retiring, get("head.0"), get("head.1"), get("head.json"));
            out.push((key, hint));
        }
        Box::pin(std::future::ready(Ok(out)))
    }
    fn claim_window<'a>(&'a self, key: &'a str, _transient: Option<Arc<AtomicBool>>) -> Pending<'a, Result<Option<Arc<dyn FileTransport>>, String>> {
        let out = self.acquire(&format!("windows/{key}")).map(|opt| opt.map(|(io, _)| io));
        Box::pin(std::future::ready(out))
    }
    fn claim_drawing<'a>(&'a self, key: &'a str) -> Pending<'a, Result<Option<DrawingGuard>, String>> {
        let out = self.acquire(&format!("drawings/{key}")).map(|opt| opt.map(|(io, lease)| DrawingGuard { io, lease: lease as Arc<dyn Send + Sync> }));
        Box::pin(std::future::ready(out))
    }
    fn claim_lists_gate<'a>(&'a self) -> Pending<'a, Result<Option<Arc<dyn FileTransport>>, String>> {
        let out = self.acquire(AWAY_FOLDER).map(|opt| opt.map(|(io, _)| io));
        Box::pin(std::future::ready(out))
    }
}

fn mem_power_outcomes(disk: &MemClusterDisk) -> Vec<MemClusterDisk> {
    let dirty_keys: Vec<String> = disk
        .files
        .iter()
        .filter(|(_, e)| e.dirty || e.durable.as_ref() != Some(&e.visible))
        .map(|(k, _)| k.clone())
        .collect();
    assert!(dirty_keys.len() <= 8, "unexpected number of unflushed files: {}", dirty_keys.len());
    let mut out = Vec::with_capacity(1usize << dirty_keys.len());
    for mask in 0..(1usize << dirty_keys.len()) {
        let mut next = disk.clone();
        next.cut = None;
        next.app_ended = false;
        next.writes = 0;
        for (bit, key) in dirty_keys.iter().enumerate() {
            let keep = (mask >> bit) & 1 == 1;
            if keep {
                if let Some(e) = next.files.get_mut(key) {
                    e.durable = Some(e.visible.clone());
                    e.dirty = false;
                }
            } else {
                let dur = next.files.get(key).and_then(|e| e.durable.clone());
                match dur {
                    Some(bytes) => {
                        if let Some(e) = next.files.get_mut(key) {
                            e.visible = bytes;
                            e.dirty = false;
                        }
                    }
                    None => {
                        next.files.remove(key);
                    }
                }
            }
        }
        out.push(next);
    }
    out
}

fn make_mem_state(disk: MemClusterDisk) -> Arc<Mutex<MemClusterState>> {
    Arc::new(Mutex::new(MemClusterState { disk, locks: BTreeMap::new() }))
}

fn seed_mem_rescue_disk() -> MemClusterDisk {
    let state = make_mem_state(MemClusterDisk::default());
    let tab = MemClusterTab { state: state.clone(), tab: 0 };
    for key in ["u1", "u2"] {
        let DrawingGuard { io, lease } = pollster::block_on(tab.claim_drawing(key)).unwrap().unwrap();
        let mut store = pollster::block_on(SessionStore::open_transport(PathBuf::from(format!("drawings/{key}")), io, lease, ReadCache::process())).unwrap();
        let (cap, _) = blank_capture();
        pollster::block_on(cap.checkpoint(&mut store, &AtomicBool::new(false))).unwrap();
    }
    let mut disk = state.lock().unwrap().disk.clone();
    disk.dirs.insert("windows/w_damaged".into());
    disk.files.insert(
        "windows/w_damaged/head.1".into(),
        MemFileEntry { visible: vec![0u8; 2048], durable: Some(vec![0u8; 2048]), dirty: false },
    );
    disk.writes = 0;
    disk
}

#[test]
fn browser_startup_exhaustive_power_outcomes_preserve_invariants() {
    let base_disk = seed_mem_rescue_disk();
    let probe_state = make_mem_state(base_disk.clone());
    let probe_tab = MemClusterTab { state: probe_state.clone(), tab: 1 };
    let mut probe_opening = Opening::default();
    let probe_win = pollster::block_on(start_with(probe_tab.clone(), probe_tab.stores(), &mut probe_opening)).unwrap();
    let rescue_writes = probe_state.lock().unwrap().disk.writes;
    drop(probe_win);
    assert!(rescue_writes >= 4, "rescue should exercise multiple writes, got {rescue_writes}");

    let mut checked_cases = 0usize;
    for at in 1..=rescue_writes {
        for kind in [StartupCutKind::Refused, StartupCutKind::Unconfirmed, StartupCutKind::AppEnds] {
            let mut d = base_disk.clone();
            d.cut = Some(StartupCut { at, kind });
            let state = make_mem_state(d);
            let tab = MemClusterTab { state: state.clone(), tab: 1 };
            let mut opening = Opening::default();
            let started = pollster::block_on(start_with(tab.clone(), tab.stores(), &mut opening));
            let after_disk = state.lock().unwrap().disk.clone();

            if kind != StartupCutKind::AppEnds {
                state.lock().unwrap().disk.cut = None;
                state.lock().unwrap().disk.app_ended = false;
                if let Ok(mut win) = started {
                    let tab_other = MemClusterTab { state: state.clone(), tab: 2 };
                    let damaged_exists = state.lock().unwrap().disk.files.contains_key("windows/w_damaged/.set-aside")
                        || state.lock().unwrap().disk.files.contains_key("windows/w_damaged/head.1");
                    for key in ["u1", "u2"] {
                        let listed = win.manifest().drawings.iter().any(|d| d.key == key);
                        let guarded = pollster::block_on(tab_other.claim_drawing(key)).unwrap().is_none();
                        assert!(
                            listed || guarded || damaged_exists,
                            "rescue cut ({kind:?} @{at}): {key} lost list, guard, and damaged list"
                        );
                    }
                    let binding = win.host().copies().bind(10, None).unwrap();
                    let new_tab = SessionDrawing { id: 10, key: binding.key().to_owned() };
                    pollster::block_on(win.checkpoint(vec![new_tab.clone()], new_tab.id, false, vec![make_capture(&new_tab)]))
                        .unwrap_or_else(|e| panic!("rescue cut ({kind:?} @{at}): next checkpoint failed: {e}"));
                    drop(win);
                }
            } else {
                drop(started);
            }

            for outcome in mem_power_outcomes(&after_disk) {
                checked_cases += 1;
                let r_state = make_mem_state(outcome);
                let r_tab = MemClusterTab { state: r_state.clone(), tab: 3 };
                let mut r_opening = Opening::default();
                let mut r_win = pollster::block_on(start_with(r_tab.clone(), r_tab.stores(), &mut r_opening))
                    .unwrap_or_else(|e| panic!("rescue power restart ({kind:?} @{at}): {e}"));
                for key in ["u1", "u2"] {
                    assert!(
                        r_win.manifest().drawings.iter().any(|d| d.key == key),
                        "rescue power restart ({kind:?} @{at}): {key} missing from recovered list {:?}",
                        r_win.manifest().drawings
                    );
                }
                let binding = r_win.host().copies().bind(20, None).unwrap();
                let new_tab = SessionDrawing { id: 20, key: binding.key().to_owned() };
                pollster::block_on(r_win.checkpoint(vec![new_tab.clone()], new_tab.id, false, vec![make_capture(&new_tab)]))
                    .unwrap_or_else(|e| panic!("rescue power restart ({kind:?} @{at}): checkpoint failed: {e}"));
            }
        }
    }

    for (phase, kind_pub) in [("import-add", PublishKind::Attempt), ("import-remove", PublishKind::Keep)] {
        let seed_phase = || -> (Arc<Mutex<MemClusterState>>, MemClusterTab, Claimed, SessionManifest) {
            let state = make_mem_state(MemClusterDisk::default());
            let tab = MemClusterTab { state: state.clone(), tab: 1 };
            let DrawingGuard { io, lease } = pollster::block_on(tab.claim_drawing("imp1")).unwrap().unwrap();
            let mut store = pollster::block_on(SessionStore::open_transport(PathBuf::from("drawings/imp1"), io, lease, ReadCache::process())).unwrap();
            let (cap, _) = blank_capture();
            pollster::block_on(cap.checkpoint(&mut store, &AtomicBool::new(false))).unwrap();
            drop(store);
            let mut own = pollster::block_on(Claimed::fresh(&tab)).unwrap();
            let base_list = SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: "imp1".into() }], 1, false).unwrap();
            let target = if kind_pub == PublishKind::Attempt {
                let g = pollster::block_on(tab.claim_drawing("imp1")).unwrap().unwrap();
                own.guards.insert("imp1".into(), g);
                base_list
            } else {
                let g = pollster::block_on(tab.claim_drawing("imp1")).unwrap().unwrap();
                own.guards.insert("imp1".into(), g);
                pollster::block_on(own.publish(base_list.clone(), PublishKind::Keep)).unwrap();
                base_list.remove(1).unwrap()
            };
            state.lock().unwrap().disk.writes = 0;
            (state, tab, own, target)
        };

        let (p_state, _p_tab, mut p_own, p_target) = seed_phase();
        pollster::block_on(p_own.publish(p_target, kind_pub)).unwrap();
        let pub_writes = p_state.lock().unwrap().disk.writes;
        assert!(pub_writes >= 2, "{phase} writes: {pub_writes}");

        for at in 1..=pub_writes {
            for cut_kind in [StartupCutKind::Refused, StartupCutKind::Unconfirmed, StartupCutKind::AppEnds] {
                let (state, tab, mut own, target) = seed_phase();
                state.lock().unwrap().disk.cut = Some(StartupCut { at, kind: cut_kind });
                let pub_res = pollster::block_on(own.publish(target, kind_pub));
                let after_disk = state.lock().unwrap().disk.clone();

                if cut_kind != StartupCutKind::AppEnds {
                    state.lock().unwrap().disk.cut = None;
                    state.lock().unwrap().disk.app_ended = false;
                    let tab_other = MemClusterTab { state: state.clone(), tab: 2 };
                    if pub_res.is_err() {
                        assert!(!own.confirmed, "{phase} ({cut_kind:?} @{at}): failed publish must clear confirmed");
                        assert!(pollster::block_on(tab_other.claim_drawing("imp1")).unwrap().is_none(), "{phase} ({cut_kind:?} @{at}): guard stays held");
                    }
                    let Claimed { window, list, confirmed, guards, unclean } = own;
                    let key = window.key.clone();
                    let mut win = pollster::block_on(RecoveryWindow::start(
                        ClaimedWindow {
                            host: BrowserHost { web: tab.clone(), window, stores: tab.stores(), adopted: true, imported: Ok(BTreeMap::new()) },
                            key,
                            manifest: list,
                            confirmed,
                            guards,
                            unclean,
                            causes: BTreeMap::new(),
                            warnings: Vec::new(),
                        },
                        None,
                    ))
                    .unwrap();
                    let binding = win.host().copies().bind(30, None).unwrap();
                    let new_tab = SessionDrawing { id: 30, key: binding.key().to_owned() };
                    pollster::block_on(win.checkpoint(vec![new_tab.clone()], new_tab.id, false, vec![make_capture(&new_tab)]))
                        .unwrap_or_else(|e| panic!("{phase} ({cut_kind:?} @{at}): next checkpoint failed: {e}"));
                    drop(win);
                } else {
                    drop(own);
                }

                for outcome in mem_power_outcomes(&after_disk) {
                    checked_cases += 1;
                    let r_state = make_mem_state(outcome);
                    let r_tab = MemClusterTab { state: r_state.clone(), tab: 3 };
                    let mut r_opening = Opening::default();
                    let mut r_win = pollster::block_on(start_with(r_tab.clone(), r_tab.stores(), &mut r_opening))
                        .unwrap_or_else(|e| panic!("{phase} power restart ({cut_kind:?} @{at}): {e}"));
                    let binding = r_win.host().copies().bind(40, None).unwrap();
                    let new_tab = SessionDrawing { id: 40, key: binding.key().to_owned() };
                    pollster::block_on(r_win.checkpoint(vec![new_tab.clone()], new_tab.id, false, vec![make_capture(&new_tab)]))
                        .unwrap_or_else(|e| panic!("{phase} power restart ({cut_kind:?} @{at}): checkpoint failed: {e}"));
                }
            }
        }
    }
    assert!(checked_cases >= 40, "expected exhaustive startup power cases, checked {checked_cases}");
}

#[test]
fn browser_concurrent_reopen_holds_guard_through_adoption_so_second_tab_opens_alone() {
    let cluster = MockCluster::new("reopen-guard");
    let tab0 = cluster.tab(0);
    let mut opening0 = Opening::default();
    let mut win0 = pollster::block_on(start_with(tab0.clone(), tab0.stores(), &mut opening0)).unwrap();

    let document = layer_core::Document::new(
        PortableId::random(),
        64,
        64,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    let target = document.working.target.unwrap();
    let mut session = UiSession::new(crate::Renderer::default(), document, [256; 2], Platform::Gtk).unwrap();
    session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
    let _ = target;
    let fp = layer_ui::DestinationFingerprint::read(&b"shared-drawing-bytes"[..]).unwrap();
    let loc = layer_ui::DocumentLocation { uri: "browser:shared.capy".into(), name: "Shared.capy".into() };
    let cap = session.capture_session().unwrap();
    let mut cap_saved = cap.clone();
    cap_saved.state.location = Some(loc.clone());
    cap_saved.state.destination = Some(fp.clone());
    cap_saved.state.unpublished = false;

    let key = win0.host().copies().bind(1, None).unwrap().key().to_owned();
    let keep = crate::session_stores::KeepCapture { capture: Arc::new(cap_saved), file: fp.clone(), at_ms: 1000 };
    win0.host().copies().put_away(1, 100, keep).unwrap();
    let warning = pollster::block_on(win0.settle(Some(&key))).unwrap();
    assert!(warning.is_none());

    let query = crate::recovery::ReopenQuery {
        file: fp,
        location: Some(loc),
        origin: None,
        gallery_entries: BTreeSet::new(),
    };
    let (ticket0, restore0) = pollster::block_on(win0.reopen(query.clone())).expect("tab 0 claims kept copy");
    assert!(restore0.editor.can_undo());

    let tab1 = cluster.tab(1);
    let mut opening1 = Opening::default();
    let mut win1 = pollster::block_on(start_with(tab1.clone(), tab1.stores(), &mut opening1)).unwrap();
    cluster.state.lock().unwrap().events.clear();
    assert!(
        pollster::block_on(win1.reopen(query.clone())).is_none(),
        "second tab finds guard held through adoption and opens file alone"
    );
    assert!(
        cluster.state.lock().unwrap().events.iter().any(|e| e == &format!("tab1:claim:drawings/{key}")),
        "second tab attempted drawing guard and found it held by tab 0"
    );

    drop(restore0);
    pollster::block_on(win0.end_unsaved(&ticket0)).unwrap();
    drop(win0);
    let (ticket1, restore1) = pollster::block_on(win1.reopen(query)).expect("second tab reopens once first cancels and closes");
    assert!(restore1.editor.can_undo());
    pollster::block_on(win1.end(&ticket1, Ok(1))).unwrap();
}

#[test]
fn browser_unlisted_heads_reads_hints_when_not_adopted_while_sweep_skips() {
    let cluster = MockCluster::new("unlisted-unadopted");
    let tab0 = cluster.tab(0);
    let mut opening0 = Opening::default();
    let mut win0 = pollster::block_on(start_with(tab0.clone(), tab0.stores(), &mut opening0)).unwrap();

    let document = layer_core::Document::new(
        PortableId::random(),
        64,
        64,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    let mut session = UiSession::new(crate::Renderer::default(), document, [256; 2], Platform::Gtk).unwrap();
    session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
    let fp = layer_ui::DestinationFingerprint::read(&b"unadopted-reopen-bytes"[..]).unwrap();
    let loc = layer_ui::DocumentLocation { uri: "browser:unadopted.capy".into(), name: "Unadopted.capy".into() };
    let mut cap_saved = session.capture_session().unwrap();
    cap_saved.state.location = Some(loc.clone());
    cap_saved.state.destination = Some(fp.clone());
    cap_saved.state.unpublished = false;

    let key = win0.host().copies().bind(1, None).unwrap().key().to_owned();
    let keep = crate::session_stores::KeepCapture { capture: Arc::new(cap_saved), file: fp.clone(), at_ms: 1000 };
    win0.host().copies().put_away(1, 100, keep).unwrap();
    assert!(pollster::block_on(win0.settle(Some(&key))).unwrap().is_none());

    let gate = pollster::block_on(tab0.claim_lists_gate()).unwrap().expect("tab0 holds list gate");
    let tab1 = cluster.tab(1);
    let mut opening1 = Opening::default();
    let mut win1 = pollster::block_on(start_with(tab1.clone(), tab1.stores(), &mut opening1)).unwrap();

    let hints = pollster::block_on(win1.host().unlisted_heads(&BTreeSet::new())).unwrap();
    assert!(
        hints.iter().any(|(k, h)| k == &key && matches!(h, layer_core::package::session_store::StoreHint::Saved { .. })),
        "unadopted BrowserHost must still read unlisted_heads hints; got {hints:?}"
    );
    assert!(
        matches!(pollster::block_on(win1.host().claim_for_sweep(&key)).unwrap(), layer_core::package::session_store::SweepClaim::Missing),
        "unadopted BrowserHost keeps claim_for_sweep returning Missing"
    );

    drop(gate);
    drop(win0);
    let query = crate::recovery::ReopenQuery { file: fp, location: Some(loc), origin: None, gallery_entries: BTreeSet::new() };
    let (ticket, restored) = pollster::block_on(win1.reopen(query)).expect("unadopted BrowserHost reopens saved copy once gate and tab 0 are free");
    assert!(restored.editor.can_undo());
    pollster::block_on(win1.end(&ticket, Ok(1))).unwrap();
}

type MemWindow = RecoveryWindow<BrowserHost<MemClusterTab>>;

fn mem_window(disk: MemClusterDisk) -> (Arc<Mutex<MemClusterState>>, MemWindow) {
    let state = make_mem_state(disk);
    let tab = MemClusterTab { state: state.clone(), tab: 1 };
    let win = pollster::block_on(start_with(tab.clone(), tab.stores(), &mut Opening::default())).unwrap();
    (state, win)
}

struct Painter { session: UiSession<crate::Renderer>, drawing: SessionDrawing, bound: bool, file: Option<DestinationFingerprint>, doubt: Option<DestinationDoubt> }

impl Painter {
    fn new(win: &MemWindow, id: u64) -> Self {
        let document = layer_core::Document::new(PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let session = UiSession::new(crate::Renderer::default(), document, [256; 2], Platform::Gtk).unwrap();
        let key = win.host().copies().bind(id, None).unwrap().key().to_owned();
        let mut painter = Self { session, drawing: SessionDrawing { id, key }, bound: true, file: None, doubt: None };
        painter.paint();
        painter
    }
    fn paint(&mut self) {
        self.session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
    }
    fn stamp(&self) -> SessionStamp {
        let mut stamp = self.session.session_stamp();
        (stamp.state.destination, stamp.state.doubt, stamp.state.unpublished) = (self.file.clone(), self.doubt.clone(), self.doubt.is_some());
        let DoubtTarget::Gallery(own) = own_file() else { unreachable!() };
        stamp.state.gallery = Some(if self.bound { layer_ui::DocumentOrigin::Gallery { folder: own.folder, entry: own.entry } } else { layer_ui::DocumentOrigin::GalleryPending });
        stamp
    }
    fn capture(&self) -> Capture {
        let (mut capture, stamp) = (self.session.capture_session().unwrap(), self.stamp());
        capture.state = stamp.state.clone();
        Capture { drawing: self.drawing.clone(), capture, stamp }
    }
    fn checkpoint(&self, win: &mut MemWindow, clean_exit: bool, capture: Capture) -> Result<(), String> {
        pollster::block_on(win.checkpoint(vec![self.drawing.clone()], self.drawing.id, clean_exit, vec![capture]))
    }
    fn protect(&self, win: &mut MemWindow, target: DoubtTarget, bytes: &[u8]) -> Result<SaveProof, String> {
        let hold = win.host().copies().freeze_save(self.drawing.id)?;
        self.is_due(win, true);
        pollster::block_on(RecoverySession::protect(win, hold, target, written(bytes), self.capture()))?
            .ok_or_else(|| "Superseded".into())
    }
    fn is_due(&self, win: &MemWindow, force: bool) -> bool {
        win.host().copies().checkpoint_due(self.drawing.id, self.stamp(), force).unwrap()
    }
}

fn own_file() -> DoubtTarget {
    DoubtTarget::Gallery(layer_ui::gallery::GalleryRef { folder: layer_ui::FolderId::primary(), entry: layer_ui::GalleryEntryId::new("Harbour.capy").unwrap() })
}

fn elsewhere() -> DoubtTarget {
    DoubtTarget::Gallery(layer_ui::gallery::GalleryRef { folder: layer_ui::FolderId::primary(), entry: layer_ui::GalleryEntryId::new("Pier.capy").unwrap() })
}

fn written(bytes: &[u8]) -> DestinationFingerprint { DestinationFingerprint::read(bytes).unwrap() }

fn doubt(target: DoubtTarget, contents: &[&[u8]]) -> Option<DestinationDoubt> {
    Some(DestinationDoubt { target, reason: DoubtReason::Unverified { written: contents.iter().map(|bytes| written(bytes)).collect() } })
}

fn attempted(painter: &Painter, target: DoubtTarget, earlier: &Option<DestinationDoubt>, bytes: &[u8]) -> Option<DestinationDoubt> {
    let may_come_back = target == own_file() || !painter.bound && earlier.is_none();
    match may_come_back {
        false => earlier.clone(),
        true if earlier.is_some() => doubt(target, &[b"one layer", bytes]),
        true => doubt(target, &[bytes]),
    }
}

fn power_cut(disk: &MemClusterDisk) -> MemClusterDisk {
    mem_power_outcomes(disk).swap_remove(0)
}

fn reopened(disk: MemClusterDisk, key: &str) -> Option<(Arc<Mutex<MemClusterState>>, MemWindow, usize, layer_ui::SessionDocumentState)> {
    let (state, mut win) = mem_window(disk);
    if !win.manifest().drawings.iter().any(|drawing| drawing.key == key) { return None; }
    let ticket = pollster::block_on(win.begin(key)).unwrap();
    let Ok(Some((_, mut restore, _))) = pollster::block_on(win.restore(&ticket)) else { return None };
    pollster::block_on(win.end(&ticket, Ok(1))).unwrap();
    let mut steps = 0;
    while restore.editor.undo().unwrap() { steps += 1; }
    Some((state, win, steps, restore.state))
}

fn copy_state(disk: MemClusterDisk, key: &str) -> Option<(usize, Option<DestinationDoubt>, bool)> {
    reopened(disk, key).map(|(_, _, steps, state)| (steps, state.doubt, state.unpublished))
}

#[test]
fn a_save_has_its_proof_only_when_picture_steps_and_attempt_outlive_every_cut() {
    let attempted = doubt(own_file(), &[b"two layers"]);
    for copied in 0..3 {
        let seed = || {
            let (state, mut win) = mem_window(MemClusterDisk::default());
            let mut painter = Painter::new(&win, 1);
            if copied == 1 { painter.checkpoint(&mut win, false, painter.capture()).unwrap(); }
            painter.paint();
            if copied == 2 { painter.checkpoint(&mut win, false, painter.capture()).unwrap(); }
            state.lock().unwrap().disk.writes = 0;
            (state, win, painter)
        };
        let (state, mut win, painter) = seed();
        let proof = painter.protect(&mut win, own_file(), b"two layers").unwrap();
        assert_eq!(proof.file(), &written(b"two layers"));
        let disk = state.lock().unwrap().disk.clone();
        drop((proof, win));
        let key = &painter.drawing.key;
        for lost in [None, Some("head.0"), Some("head.1")] {
            let mut disk = power_cut(&disk);
            if let Some(slot) = lost { assert!(disk.files.remove(&format!("drawings/{key}/{slot}")).is_some()); }
            assert_eq!(copy_state(disk, key), Some((2, attempted.clone(), true)), "copied {copied}, lost {lost:?}");
        }

        for at in 1..=disk.writes {
            for kind in [StartupCutKind::Refused, StartupCutKind::Unconfirmed, StartupCutKind::AppEnds] {
                let case = format!("copied {copied}, {kind:?} @{at}");
                let (state, mut win, painter) = seed();
                state.lock().unwrap().disk.cut = Some(StartupCut { at, kind });
                let proof = painter.protect(&mut win, own_file(), b"two layers");
                let (proven, cut) = (proof.is_ok(), state.lock().unwrap().disk.clone());
                let continued = (kind != StartupCutKind::AppEnds && !proven).then(|| {
                    state.lock().unwrap().disk.cut = None;
                    assert!(painter.is_due(&win, false), "{case}");
                    painter.checkpoint(&mut win, false, painter.capture()).unwrap_or_else(|error| panic!("{case}: {error}"));
                    power_cut(&state.lock().unwrap().disk)
                });
                drop((proof, win));
                for outcome in mem_power_outcomes(&cut) {
                    match copy_state(outcome, &painter.drawing.key) {
                        Some((2, found, true)) if found == attempted => {}
                        Some((steps, None, false)) if steps == copied && !proven => {}
                        None if copied == 0 && !proven => {}
                        found => panic!("{case}: proof {proven}, found {found:?}"),
                    }
                }
                if let Some(disk) = continued { assert_eq!(copy_state(disk, &painter.drawing.key), Some((2, None, false)), "{case}"); }
            }
        }
    }
}

#[test]
fn a_save_is_protected_with_the_newest_work_and_never_puts_an_older_picture_in_its_place() {
    let (state, mut win) = mem_window(MemClusterDisk::default());
    let mut painter = Painter::new(&win, 1);
    painter.file = Some(written(b"last saved"));
    let key = painter.drawing.key.clone();
    let protect = |win: &mut MemWindow, capture| {
        let hold = win.host().copies().freeze_save(1).unwrap();
        pollster::block_on(RecoverySession::protect(win, hold, own_file(), written(b"frozen"), capture))
    };
    painter.is_due(&win, true);
    let frozen = painter.capture();
    painter.paint();
    assert!(painter.is_due(&win, true));
    painter.checkpoint(&mut win, false, painter.capture()).unwrap();
    assert!(protect(&mut win, frozen).unwrap().is_none());
    let refused = power_cut(&state.lock().unwrap().disk);
    assert!(win.host().copies().is_current(1, &painter.stamp()));
    let proof = protect(&mut win, painter.capture()).unwrap().unwrap();
    assert!(win.host().copies().is_current(1, &painter.stamp()));
    let protected = power_cut(&state.lock().unwrap().disk);
    drop((proof, win));
    assert_eq!(copy_state(refused, &key), Some((2, None, false)));
    let (_, _, steps, state) = reopened(protected, &key).unwrap();
    assert_eq!((steps, state.destination, state.doubt, state.unpublished), (2, Some(written(b"last saved")), doubt(own_file(), &[b"frozen"]), true));
}

#[test]
fn a_shutdown_during_a_save_keeps_every_stroke_and_only_a_doubt_that_may_come_back() {
    for (bound, doubted) in [(true, false), (true, true), (false, false), (false, true)] {
        for target in [own_file(), elsewhere(), DoubtTarget::Unknown] {
            let case = format!("{target:?}, has a file {bound}, earlier doubt {doubted}");
            let (state, mut win) = mem_window(MemClusterDisk::default());
            let mut painter = Painter::new(&win, 1);
            let earlier = if doubted { doubt(own_file(), &[b"one layer"]) } else { None };
            (painter.bound, painter.doubt) = (bound, earlier.clone());
            let key = painter.drawing.key.clone();
            painter.paint();
            let proof = painter.protect(&mut win, target.clone(), b"two layers").unwrap();
            let protected = power_cut(&state.lock().unwrap().disk);
            painter.paint();
            assert!(painter.is_due(&win, true), "{case}");
            painter.checkpoint(&mut win, true, painter.capture()).unwrap();
            assert!(win.host().copies().is_current(1, &painter.stamp()), "{case}");
            let shut_down = power_cut(&state.lock().unwrap().disk);
            drop((proof, win));
            let expected = attempted(&painter, target, &earlier, b"two layers");
            assert_eq!(copy_state(protected, &key), Some((2, expected.clone(), true)), "{case}");
            assert_eq!(copy_state(shut_down, &key), Some((3, expected, true)), "{case}");
        }
    }
}

#[test]
fn a_capture_from_before_the_answer_keeps_its_strokes_and_the_next_one_drops_the_attempt() {
    #[derive(Debug, Clone, Copy)]
    enum Outcome { Verified, NoDoubt, Doubted }
    for (bound, doubted) in [(true, false), (true, true), (false, false), (false, true)] {
        for (target, outcome) in [
            (own_file(), Outcome::Verified), (own_file(), Outcome::NoDoubt), (own_file(), Outcome::Doubted),
            (elsewhere(), Outcome::Verified), (elsewhere(), Outcome::NoDoubt), (DoubtTarget::Unknown, Outcome::NoDoubt),
        ] {
            let case = format!("{outcome:?} {target:?}, has a file {bound}, earlier doubt {doubted}");
            let (state, mut win) = mem_window(MemClusterDisk::default());
            let mut painter = Painter::new(&win, 1);
            let earlier = if doubted { doubt(own_file(), &[b"one layer"]) } else { None };
            (painter.bound, painter.doubt) = (bound, earlier.clone());
            let key = painter.drawing.key.clone();
            let proof = painter.protect(&mut win, target.clone(), b"one more").unwrap();
            painter.paint();
            assert!(painter.is_due(&win, true), "{case}");
            let before_answer = painter.capture();
            let expected = attempted(&painter, target, &earlier, b"one more");
            match outcome {
                Outcome::Verified => (painter.file, painter.doubt) = (Some(written(b"one more")), None),
                Outcome::NoDoubt => {}
                Outcome::Doubted => painter.doubt = expected.clone(),
            }
            proof.answer();
            painter.checkpoint(&mut win, false, before_answer).unwrap();
            let stale = power_cut(&state.lock().unwrap().disk);

            let copies = win.host().copies().clone();
            assert!(copies.save_unrecorded(1, &painter.stamp()) && !copies.is_current(1, &painter.stamp()), "{case}");
            for force in [false, true] { assert!(painter.is_due(&win, force), "{case}: asked for again without an edit"); }
            painter.checkpoint(&mut win, true, painter.capture()).unwrap();
            assert!(copies.is_current(1, &painter.stamp()) && !painter.is_due(&win, true), "{case}");
            let last = power_cut(&state.lock().unwrap().disk);
            drop((win, copies));
            assert_eq!(copy_state(stale, &key), Some((2, expected, true)), "{case}");
            assert_eq!(copy_state(last, &key), Some((2, painter.doubt.clone(), painter.doubt.is_some())), "{case}");
        }
    }
}

#[test]
fn a_save_that_never_answers_stays_in_doubt_until_a_later_one_does() {
    let (state, mut win) = mem_window(MemClusterDisk::default());
    let mut painter = Painter::new(&win, 1);
    let key = painter.drawing.key.clone();
    let mut copies = Vec::new();
    let mut holds = |steps: usize, written: &[&[u8]]| copies.push((power_cut(&state.lock().unwrap().disk), (steps, if written.is_empty() { None } else { doubt(own_file(), written) })));
    drop(painter.protect(&mut win, own_file(), b"one layer").unwrap());
    for steps in 2..4 {
        painter.paint();
        painter.checkpoint(&mut win, false, painter.capture()).unwrap();
        holds(steps, &[b"one layer"]);
        drop(win.host().copies().freeze_save(1).unwrap());
    }
    for save in 0..9 { drop(painter.protect(&mut win, own_file(), format!("save {save}").as_bytes()).unwrap()); }
    let saves: Vec<_> = (1..9).map(|save| format!("save {save}")).collect();
    holds(3, &saves.iter().map(String::as_bytes).collect::<Vec<_>>());
    painter.checkpoint(&mut win, false, painter.capture()).unwrap();
    painter.protect(&mut win, own_file(), b"not written").unwrap().answer();
    painter.protect(&mut win, own_file(), b"next").unwrap().answer();
    holds(3, &[b"next"]);
    assert!(painter.is_due(&win, false));
    painter.checkpoint(&mut win, false, painter.capture()).unwrap();
    holds(3, &[]);
    drop(win);
    for (at, (disk, (steps, doubt))) in copies.into_iter().enumerate() { assert_eq!(copy_state(disk, &key), Some((steps, doubt.clone(), doubt.is_some())), "copy {at}"); }
}

#[test]
fn a_drawing_being_saved_is_not_closed_saved_twice_or_protected_for_another() {
    let (_, mut win) = mem_window(MemClusterDisk::default());
    let painters = [Painter::new(&win, 1), Painter::new(&win, 2)];
    let live: Vec<_> = painters.iter().map(|painter| painter.drawing.clone()).collect();
    pollster::block_on(win.checkpoint(live.clone(), 1, false, painters.iter().map(Painter::capture).collect())).unwrap();
    let hold = win.host().copies().freeze_save(1).unwrap();
    assert!(win.host().copies().freeze_save(1).is_err());
    assert!(pollster::block_on(win.close(&live[0].key)).is_err());
    assert!(win.manifest().drawings.contains(&live[0]));
    assert!(pollster::block_on(RecoverySession::protect(&mut win, hold, own_file(), written(b"first"), painters[1].capture())).is_err());
    pollster::block_on(win.close(&live[0].key)).unwrap();
    assert_eq!(win.manifest().drawings, live[1..]);
}

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

fn discarded(win: &mut MemWindow) -> Vec<Discarded> { pollster::block_on(RecoverySession::discarded(win)).unwrap() }

fn restore(win: &mut MemWindow, entry: &Discarded) -> Result<SessionDrawing, String> {
    pollster::block_on(RecoverySession::restore_discarded(win, entry, 9, None, &layer_ui::Localizer::new(layer_ui::UiLanguage::English))).map_err(String::from)
}

impl Painter {
    fn discard(&self, win: &mut MemWindow, at_ms: u64) -> Result<(), String> {
        pollster::block_on(RecoverySession::discard(win, self.drawing.clone(), Some(self.capture().capture), at_ms))
    }
}

fn listed_and_discarded(disk: &MemClusterDisk, key: &str) -> (Option<usize>, Option<usize>) {
    let listed = reopened(disk.clone(), key).map(|(_, _, steps, _)| steps);
    let (state, mut win) = mem_window(disk.clone());
    let deleted = discarded(&mut win).into_iter().find(|entry| entry.key == key).map(|entry| {
        let copy = restore(&mut win, &entry).unwrap();
        drop(win);
        reopened(power_cut(&state.lock().unwrap().disk), &copy.key).unwrap().2
    });
    (listed, deleted)
}

fn every_cut(writes: usize) -> impl Iterator<Item = StartupCut> {
    (1..=writes).flat_map(|at| [StartupCutKind::Refused, StartupCutKind::Unconfirmed, StartupCutKind::AppEnds].map(|kind| StartupCut { at, kind }))
}

#[test]
fn a_discard_leaves_the_drawing_open_or_deleted_with_all_steps_at_every_cut() {
    for listed in [true, false] {
        let seed = || {
            let (state, mut win) = mem_window(MemClusterDisk::default());
            let mut painter = Painter::new(&win, 1);
            if listed { painter.checkpoint(&mut win, false, painter.capture()).unwrap(); }
            painter.paint();
            state.lock().unwrap().disk.writes = 0;
            (state, win, painter)
        };
        let (state, mut win, painter) = seed();
        let at_ms = now_ms();
        painter.discard(&mut win, at_ms).unwrap();
        let writes = state.lock().unwrap().disk.writes;
        let [entry] = &discarded(&mut win)[..] else { panic!("one deleted drawing") };
        assert_eq!((entry.at_ms, entry.size, entry.name.as_deref()), (at_ms, Some([64; 2]), Some("Harbour")));
        assert!(entry.bytes > 0 && win.manifest().drawings.is_empty());

        for cut in every_cut(writes) {
            let case = format!("listed {listed}, {cut:?}");
            let (state, mut win, mut painter) = seed();
            state.lock().unwrap().disk.cut = Some(cut);
            let done = painter.discard(&mut win, at_ms);
            let key = painter.drawing.key.clone();
            let disk = state.lock().unwrap().disk.clone();
            let continued = (cut.kind != StartupCutKind::AppEnds && done.is_err()).then(|| {
                state.lock().unwrap().disk.cut = None;
                assert!(win.manifest().drawings == [painter.drawing.clone()] && discarded(&mut win).is_empty(), "{case}: still open");
                painter.paint();
                assert!(painter.is_due(&win, false), "{case}");
                painter.checkpoint(&mut win, true, painter.capture()).unwrap_or_else(|error| panic!("{case}: {error}"));
                power_cut(&state.lock().unwrap().disk)
            });
            drop(win);
            for outcome in mem_power_outcomes(&disk) {
                match listed_and_discarded(&outcome, &key) {
                    (None, Some(2)) => {}
                    (Some(2), None) if done.is_err() => {}
                    (Some(1), None) if done.is_err() && listed => {}
                    (None, None) if done.is_err() && !listed => {}
                    found => panic!("{case}: done {done:?}, found {found:?}"),
                }
            }
            if let Some(disk) = continued { assert_eq!(listed_and_discarded(&disk, &key), (Some(3), None), "{case}"); }
        }
    }
}

#[test]
fn a_marked_drawing_that_its_list_still_names_opens_and_outlives_the_clean_up() {
    let seed = || {
        let (state, mut win) = mem_window(MemClusterDisk::default());
        let painter = Painter::new(&win, 1);
        painter.checkpoint(&mut win, false, painter.capture()).unwrap();
        state.lock().unwrap().disk.writes = 0;
        (state, win, painter)
    };
    let mark = |disk: &MemClusterDisk, key: &str| {
        let slot = |slot: &str| disk.files.get(&format!("drawings/{key}/{slot}")).map(|file| file.visible.as_slice());
        layer_core::package::session_store::decode_store_hint(false, false, slot("head.0"), slot("head.1"), None)
    };
    let (state, mut win, painter) = seed();
    painter.discard(&mut win, now_ms()).unwrap();
    let writes = state.lock().unwrap().disk.writes;
    let mut marked_and_listed = 0;
    for cut in every_cut(writes) {
        let (state, mut win, mut painter) = seed();
        state.lock().unwrap().disk.cut = Some(cut);
        if painter.discard(&mut win, 0).is_ok() { continue; }
        drop(win);
        let key = painter.drawing.key.clone();
        let disk = state.lock().unwrap().disk.clone();
        for outcome in mem_power_outcomes(&disk) {
            let (state, mut win) = mem_window(outcome.clone());
            let named = win.manifest().drawings.iter().any(|drawing| drawing.key == key);
            if !named || !matches!(mark(&outcome, &key), StoreHint::Discarded { .. }) { continue; }
            marked_and_listed += 1;
            pollster::block_on(win.sweep(true));
            assert!(discarded(&mut win).is_empty(), "{cut:?}");
            drop(win);
            let disk = power_cut(&state.lock().unwrap().disk);
            let (state, mut win, steps, _) = reopened(disk, &key).unwrap();
            assert_eq!(steps, 1, "{cut:?}");
            painter.paint();
            painter.checkpoint(&mut win, true, painter.capture()).unwrap();
            assert_eq!(mark(&state.lock().unwrap().disk, &key), StoreHint::Keep, "{cut:?}");
        }
    }
    assert!(marked_and_listed > 0);
}

fn deleted_drawing(at_ms: u64) -> (Arc<Mutex<MemClusterState>>, MemWindow, Discarded) {
    let (state, mut win) = mem_window(MemClusterDisk::default());
    let mut painter = Painter::new(&win, 1);
    painter.paint();
    painter.file = Some(written(b"file"));
    let mut capture = painter.capture().capture;
    capture.state.location = Some(layer_ui::DocumentLocation { uri: "browser:Harbour.capy".into(), name: "Harbour.capy".into() });
    pollster::block_on(RecoverySession::discard(&mut win, painter.drawing.clone(), Some(capture), at_ms)).unwrap();
    let entry = discarded(&mut win).remove(0);
    state.lock().unwrap().disk.writes = 0;
    (state, win, entry)
}

#[test]
fn a_restored_drawing_is_in_the_list_before_its_deleted_copy_goes() {
    let (state, mut win, entry) = deleted_drawing(now_ms());
    assert_eq!(entry.name.as_deref(), Some("Harbour"));
    let copy = restore(&mut win, &entry).unwrap();
    let writes = state.lock().unwrap().disk.writes;
    assert!(copy.key != entry.key && win.manifest().drawings == [copy.clone()]);
    assert!(discarded(&mut win).is_empty() && restore(&mut win, &entry).is_err());
    assert!(pollster::block_on(RecoverySession::delete_discarded(&mut win, &entry)).is_err());
    let ticket = pollster::block_on(win.begin(&copy.key)).unwrap();
    let (_, opened, _) = pollster::block_on(win.restore(&ticket)).unwrap().unwrap();
    assert_eq!((&opened.state.gallery, &opened.state.location, &opened.state.destination), (&Some(layer_ui::DocumentOrigin::External), &None, &None));
    assert!(opened.state.unpublished && opened.editor.can_undo());

    for cut in every_cut(writes) {
        let (state, mut win, entry) = deleted_drawing(now_ms());
        state.lock().unwrap().disk.cut = Some(cut);
        let restored = restore(&mut win, &entry);
        let disk = state.lock().unwrap().disk.clone();
        if cut.kind != StartupCutKind::AppEnds && restored.is_err() {
            state.lock().unwrap().disk.cut = None;
            assert_eq!(discarded(&mut win), std::slice::from_ref(&entry), "{cut:?}");
            restore(&mut win, &entry).unwrap_or_else(|error| panic!("{cut:?}: {error}"));
            assert_eq!(win.manifest().drawings.len(), 1, "{cut:?}");
        }
        drop(win);
        for outcome in mem_power_outcomes(&disk) {
            let (_, deleted) = listed_and_discarded(&outcome, &entry.key);
            let (_, win) = mem_window(outcome.clone());
            let copies: Vec<_> = win.manifest().drawings.iter().filter_map(|drawing| reopened(outcome.clone(), &drawing.key)).map(|(_, _, steps, _)| steps).collect();
            assert!(copies == [2] || copies.is_empty() && deleted == Some(2), "{cut:?}: {restored:?}, open {copies:?}, deleted {deleted:?}");
            assert!(restored.is_err() || copies == [2], "{cut:?}");
        }
    }
}

#[test]
fn a_deleted_drawing_goes_for_good_only_unlisted_and_on_request_or_after_thirty_days() {
    let delete = |win: &mut MemWindow, entry: &Discarded| pollster::block_on(RecoverySession::delete_discarded(win, entry));
    let kept = |disk: &MemClusterDisk, key: &str| disk.files.keys().any(|file| file.starts_with(&format!("drawings/{key}/generations/")));
    let (state, mut win, entry) = deleted_drawing(now_ms());
    delete(&mut win, &entry).unwrap();
    let writes = state.lock().unwrap().disk.writes;
    assert!(!kept(&state.lock().unwrap().disk, &entry.key) && restore(&mut win, &entry).is_err());
    for cut in every_cut(writes) {
        let (state, mut win, entry) = deleted_drawing(now_ms());
        state.lock().unwrap().disk.cut = Some(cut);
        let done = delete(&mut win, &entry);
        let disk = state.lock().unwrap().disk.clone();
        drop(win);
        for outcome in mem_power_outcomes(&disk) {
            let (_, mut win) = mem_window(outcome);
            let found = discarded(&mut win);
            assert!(found.is_empty() || done.is_err() && found == [entry.clone()], "{cut:?}: {done:?}, {found:?}");
        }
    }

    let (state, mut win) = mem_window(MemClusterDisk::default());
    let painter = Painter::new(&win, 1);
    painter.discard(&mut win, now_ms() - 31 * DAY_MS).unwrap();
    assert!(!kept(&state.lock().unwrap().disk, &painter.drawing.key));

    let (state, mut win, entry) = deleted_drawing(now_ms() - 29 * DAY_MS);
    pollster::block_on(win.sweep(true));
    assert_eq!(discarded(&mut win), std::slice::from_ref(&entry));
    let other = MemClusterTab { state: state.clone(), tab: 2 };
    let list = SessionManifest::default().reconcile(vec![SessionDrawing { id: 1, key: entry.key.clone() }], 1, false).unwrap();
    let io = pollster::block_on(other.claim_window("other", None)).unwrap().unwrap();
    pollster::block_on(list.publish_index(&MetadataStore::new(io, WINDOW_BYTES))).unwrap();
    assert!(discarded(&mut win).is_empty() && delete(&mut win, &entry).is_err() && restore(&mut win, &entry).is_err());
    assert!(kept(&state.lock().unwrap().disk, &entry.key));
}

#[test]
fn a_second_open_tab_keeps_only_the_copies_its_list_could_name() {
    for (list, kept) in [("names nothing", false), ("names it", true), ("named it in one slot", true), ("torn slot", true), ("lost generation", true), ("set aside", true)] {
        let (state, mut win) = mem_window(MemClusterDisk::default());
        let painter = Painter::new(&win, 1);
        painter.checkpoint(&mut win, false, painter.capture()).unwrap();
        let key = painter.drawing.key.clone();

        let io = pollster::block_on(MemClusterTab { state: state.clone(), tab: 2 }.claim_window("other", None)).unwrap().unwrap();
        let other = MetadataStore::new(io, WINDOW_BYTES);
        let naming = SessionManifest::default().reconcile(vec![painter.drawing.clone()], 1, false).unwrap();
        pollster::block_on(naming.publish_index(&other)).unwrap();
        let older: BTreeMap<_, _> = state.lock().unwrap().disk.files.iter().filter(|(name, _)| name.starts_with("windows/other/")).map(|(name, file)| (name.clone(), file.clone())).collect();
        if list != "names it" {
            let empty = SessionManifest { generation: naming.generation + 1, ..SessionManifest::default() };
            pollster::block_on(empty.publish_index(&other)).unwrap();
        }
        let slot = "windows/other/head.1";
        match list {
            "named it in one slot" => state.lock().unwrap().disk.files.extend(older.into_iter().filter(|(name, _)| name == slot || name.contains("/generations/"))),
            "lost generation" => { state.lock().unwrap().disk.files.insert(slot.into(), older[slot].clone()); }
            "torn slot" => state.lock().unwrap().disk.files.get_mut(slot).unwrap().visible.truncate(9),
            "set aside" => pollster::block_on(other.set_aside()).unwrap(),
            _ => {}
        }

        pollster::block_on(win.close(&key)).unwrap();
        let found = state.lock().unwrap().disk.files.keys().any(|name| name.starts_with(&format!("drawings/{key}/generations/")));
        assert_eq!(found, kept, "{list}");
    }
}
