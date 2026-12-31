use crate::*;
use layer_core::DefaultBrushPreset;

#[derive(Debug)]
struct TestImportSource(Vec<u8>);
impl ImportSource for TestImportSource {
    fn read_bounded(&self, limit: usize) -> Result<Vec<u8>, StoreError> {
        if self.0.len() > limit { return Err(StoreError::invalid("The package exceeds the supported size.")); }
        Ok(self.0.clone())
    }
}

fn import_handle(bytes: Vec<u8>) -> ImportPayload {
    ImportPayload::Handle(Arc::new(TestImportSource(bytes)))
}
use layer_ui::{
    BrushLibraryAction, BrushLibraryOp, BrushMenuAction, BrushSettingsAction, BubbleSource,
    Localizer, Platform, ResolvedLibrary, SetKey, Tool, ToolSlotId, ToolVariant,
    ToolbarControl, UiAction, UiLanguage,
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

struct FixedClock(AtomicU64);
impl FixedClock {
    fn new(now: u64) -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(now)))
    }
    fn set(&self, now: u64) {
        self.0.store(now, Ordering::SeqCst);
    }
}
impl sqlite::Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

trait RawStoreInspect: WorkspaceStore + Clone + 'static {
    fn raw_editing_json(&self) -> Option<String>;
    fn set_raw_editing_json(&self, json: &str);
    fn pending_count(&self) -> usize;
    fn pending_ops_count(&self) -> usize;
    fn inject_pending(&self, batch: &CommitBatch);
    fn inject_pending_op(&self, pending: &PendingStructuralOp);
}

#[derive(Clone)]
struct SqliteTestStore {
    worker: StoreWorker,
    db_path: std::path::PathBuf,
}

impl SqliteTestStore {
    fn new(prefix: &str) -> Self {
        let dir = crate::test_support::temp_dir(prefix);
        let worker = StoreWorker::shared(&dir).unwrap();
        pollster::block_on(worker.execute(StoreRequest::List)).unwrap();
        Self { worker, db_path: dir.join("workspaces.sqlite3") }
    }
}

impl WorkspaceStore for SqliteTestStore {
    async fn execute(&self, request: StoreRequest) -> Result<StoreResponse, StoreError> {
        self.worker.execute(request).await
    }
}

impl RawStoreInspect for SqliteTestStore {
    fn raw_editing_json(&self) -> Option<String> {
        let conn = rusqlite::Connection::open(&self.db_path).unwrap();
        rusqlite::OptionalExtension::optional(
            conn.query_row("SELECT json FROM editing WHERE id = 1", [], |r| r.get(0)),
        )
        .unwrap()
    }
    fn set_raw_editing_json(&self, json: &str) {
        let conn = rusqlite::Connection::open(&self.db_path).unwrap();
        conn.execute("INSERT OR REPLACE INTO editing(id, json) VALUES(1, ?1)", [json])
            .unwrap();
    }
    fn pending_count(&self) -> usize {
        let conn = rusqlite::Connection::open(&self.db_path).unwrap();
        conn.query_row("SELECT COUNT(*) FROM pending", [], |r| r.get::<_, i64>(0)).unwrap() as usize
    }
    fn pending_ops_count(&self) -> usize {
        let conn = rusqlite::Connection::open(&self.db_path).unwrap();
        conn.query_row("SELECT COUNT(*) FROM pending_ops", [], |r| r.get::<_, i64>(0))
            .unwrap_or(0) as usize
    }
    fn inject_pending(&self, batch: &CommitBatch) {
        let conn = rusqlite::Connection::open(&self.db_path).unwrap();
        let encoded = batch.encoded().unwrap();
        let hash = content_id(encoded.as_bytes());
        conn.execute(
            "INSERT INTO pending(id,hash,payload) VALUES(?1,?2,?3)",
            rusqlite::params![batch.operation_id, hash, encoded],
        )
        .unwrap();
    }
    fn inject_pending_op(&self, pending: &PendingStructuralOp) {
        let conn = rusqlite::Connection::open(&self.db_path).unwrap();
        let hash = crate::store_rules::op_payload_hash(&pending.owner, &pending.op).unwrap();
        let encoded = serde_json::to_string(pending).unwrap();
        conn.execute(
            "INSERT INTO pending_ops(id,hash,payload) VALUES(?1,?2,?3)",
            rusqlite::params![pending.operation_id, hash, encoded],
        )
        .unwrap();
    }
}

#[derive(Clone)]
struct BrowserTestStore {
    db: Rc<RefCell<BrowserDatabase>>,
    now: Rc<AtomicU64>,
}

impl BrowserTestStore {
    fn new() -> Self {
        Self {
            db: Rc::new(RefCell::new(BrowserDatabase::default())),
            now: Rc::new(AtomicU64::new(1_000_000)),
        }
    }
}

impl WorkspaceStore for BrowserTestStore {
    async fn execute(&self, request: StoreRequest) -> Result<StoreResponse, StoreError> {
        match &request {
            StoreRequest::Commit { batch } => self.db.borrow_mut().prepare_delivery(batch)?,
            StoreRequest::ApplyOp { operation_id, owner, op, now } => {
                self.db.borrow_mut().prepare_op_delivery(operation_id, owner, op, *now)?;
            }
            _ => {}
        }
        self.db.borrow_mut().execute(request, self.now.load(Ordering::SeqCst))
    }
}

impl RawStoreInspect for BrowserTestStore {
    fn raw_editing_json(&self) -> Option<String> {
        serde_json::to_value(&*self.db.borrow()).unwrap()["editing"].as_str().map(str::to_owned)
    }
    fn set_raw_editing_json(&self, json: &str) {
        let mut value = serde_json::to_value(&*self.db.borrow()).unwrap();
        value["editing"] = serde_json::Value::String(json.to_owned());
        *self.db.borrow_mut() = serde_json::from_value(value).unwrap();
    }
    fn pending_count(&self) -> usize {
        serde_json::to_value(&*self.db.borrow()).unwrap()["pending"].as_object().unwrap().len()
    }
    fn pending_ops_count(&self) -> usize {
        serde_json::to_value(&*self.db.borrow())
            .unwrap()
            .get("pending_ops")
            .and_then(serde_json::Value::as_object)
            .map_or(0, serde_json::Map::len)
    }
    fn inject_pending(&self, batch: &CommitBatch) {
        self.db.borrow_mut().prepare_delivery(batch).unwrap();
    }
    fn inject_pending_op(&self, pending: &PendingStructuralOp) {
        self.db
            .borrow_mut()
            .prepare_op_delivery(&pending.operation_id, &pending.owner, &pending.op, pending.now)
            .unwrap();
    }
}

struct ControllerWindow<S: RawStoreInspect> {
    controller: WorkspaceController<S>,
    host: layer_host::NativeHost,
    now: u64,
    wake_rx: std::sync::mpsc::Receiver<()>,
}

impl<S: RawStoreInspect> ControllerWindow<S> {
    fn open(store: S, platform: Platform, now: u64) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = std::sync::Arc::new(move || { let _ = tx.send(()); });
        let host = crate::test_support::uncovered(layer_host::NativeHost::new(platform).unwrap());
        let controller = WorkspaceController::new_localized(
            store,
            platform,
            now,
            Localizer::shared(UiLanguage::English),
            wake,
        );
        let mut win = Self { controller, host, now, wake_rx: rx };
        win.pump();
        assert!(win.controller.view.ready, "{:?}", win.controller.view.error);
        win
    }

    fn pump(&mut self) {
        let give_up = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < give_up {
            self.controller.tick(&mut self.host.session, self.now);
            let pending_ws_req = self
                .host
                .session
                .state()
                .requests
                .iter()
                .any(|r| matches!(r.kind, layer_ui::HostRequestKind::Workspace { .. }));
            if !pending_ws_req && !self.host.session.has_queued_brush_input() && self.controller.idle() {
                return;
            }
            let _ = self.wake_rx.recv_timeout(std::time::Duration::from_millis(5));
        }
        panic!("controller window did not settle");
    }

    fn dispatch(&mut self, action: UiAction) {
        self.host.dispatch(action).unwrap();
        self.controller.observe(&mut self.host.session, self.now);
        self.pump();
    }

    fn dispatch_without_pump(&mut self, action: UiAction) {
        self.host.dispatch(action).unwrap();
        self.controller.observe(&mut self.host.session, self.now);
    }

    fn flush_save(&mut self) {
        self.now += 400;
        self.pump();
    }

    fn editing(&self) -> layer_ui::EditingState {
        self.host.session.editing_state()
    }
}

fn pinned_ids(tools: &layer_ui::ToolMemory) -> Vec<u32> {
    ResolvedLibrary::of(tools)
        .recent_brushes(tools)
        .into_iter()
        .filter(|(_, pinned)| *pinned)
        .map(|(id, _)| id)
        .collect()
}

fn run_concurrent_idempotency_queue_and_older_reload_suite<S: RawStoreInspect>(
    store: S,
    platform: Platform,
) {
    let gpen = DefaultBrushPreset::GPen as u32;
    let monoline = DefaultBrushPreset::Monoline as u32;
    let airbrush = DefaultBrushPreset::Airbrush as u32;
    let mut a = ControllerWindow::open(store.clone(), platform, 1_000);
    let mut b = ControllerWindow::open(store.clone(), platform, 2_000);

    a.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenLibrary });
    b.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenLibrary });
    a.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } });
    b.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } });

    let own_sets: Vec<SetKey> = ResolvedLibrary::of(&b.editing().tools)
        .sets_of(Tool::Pen)
        .iter()
        .copied()
        .filter(|s| s.is_own())
        .collect();
    assert_eq!(own_sets.len(), 2);
    assert_ne!(own_sets[0], own_sets[1]);

    a.dispatch(UiAction::SelectBrush { id: airbrush });
    b.dispatch(UiAction::SelectBrush { id: airbrush });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    b.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let copy_a = a.editing().preset;
    b.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let copy_b = b.editing().preset;
    assert_ne!(copy_a, copy_b);

    let resend_op = StructuralOp::Brush {
        op: Box::new(BrushLibraryOp::NewSet { tool: Tool::Pencil, library: layer_ui::LibraryKey::Main, keep_tool: false, brushes: Vec::new() }),
        language: UiLanguage::English,
    };
    let op_id = new_id();
    let first = pollster::block_on(a.controller.manager.apply_structural_op_with_id(
        op_id.clone(),
        resend_op.clone(),
        2_500,
    ))
    .unwrap();
    let second = pollster::block_on(a.controller.manager.apply_structural_op_with_id(
        op_id.clone(),
        resend_op,
        2_600,
    ))
    .unwrap();
    assert_eq!(first, second);
    let reuse_err = pollster::block_on(a.controller.manager.apply_structural_op_with_id(
        op_id,
        StructuralOp::Brush {
            op: Box::new(BrushLibraryOp::NewSet { tool: Tool::Eraser, library: layer_ui::LibraryKey::Main, keep_tool: false, brushes: Vec::new() }),
            language: UiLanguage::English,
        },
        2_700,
    ))
    .unwrap_err();
    assert_eq!(reuse_err.kind, ErrorKind::InvalidData);
    let pencil_sets: Vec<SetKey> = ResolvedLibrary::of(
        &pollster::block_on(a.controller.manager.reload_tools()).unwrap().unwrap().0,
    )
    .sets_of(Tool::Pencil)
    .iter()
    .copied()
    .filter(|s| s.is_own())
    .collect();
    assert_eq!(pencil_sets.len(), 1);
    a.pump();

    a.dispatch(UiAction::SelectBrush { id: gpen });
    a.dispatch_without_pump(UiAction::BrushLibrary { action: BrushLibraryAction::PinBrush { id: monoline } });
    assert!(a.host.session.has_queued_brush_input());
    a.host.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenLibrary }).unwrap();
    a.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.35 });
    a.dispatch_without_pump(UiAction::BrushLibrary { action: BrushLibraryAction::PinBrush { id: gpen } });
    a.pump();
    a.flush_save();
    let pins = pinned_ids(&a.editing().tools);
    assert!(pins.contains(&monoline));
    assert!(pins.contains(&gpen));
    assert!((a.editing().tools.overrides[&gpen]["hardness"] - 0.35).abs() < 1e-4);

    a.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.4 });
    a.now += 400;
    a.controller.tick(&mut a.host.session, a.now);
    a.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.8 });
    a.pump();
    assert!(a.controller.manager.dirty());
    a.flush_save();
    let fresh_tools = pollster::block_on(b.controller.manager.reload_tools()).unwrap().unwrap().0;
    assert!((fresh_tools.overrides[&gpen]["hardness"] - 0.8).abs() < 1e-4);

    let older_gen = b.controller.manager.editing_generation().saturating_sub(1);
    let stale_tools = Box::new(layer_ui::ToolMemory::default());
    assert!(b.controller.manager.install_tools_reload(stale_tools, Default::default(), older_gen).is_none());
    assert!(b.controller.manager.editing().unwrap().tools.has_own_brush(copy_b));
    let older_editing = Box::new(layer_ui::EditingState::default());
    let current_b = b.editing();
    let kept = b
        .controller
        .manager
        .refresh_editing(older_editing, b.controller.manager.editing_baseline(), older_gen, current_b.clone())
        .unwrap();
    assert_eq!(kept.tools, current_b.tools);
    assert_eq!(kept.tool_slots, current_b.tool_slots);
    assert_eq!(store.pending_count(), 0);
    assert_eq!(store.pending_ops_count(), 0);
}

#[test]
fn ui_dispatch_concurrent_idempotency_queue_and_older_reload_match_on_sqlite_and_browser() {
    run_concurrent_idempotency_queue_and_older_reload_suite(
        SqliteTestStore::new("p7a-fix2-conc-sqlite"),
        Platform::Gtk,
    );
    run_concurrent_idempotency_queue_and_older_reload_suite(BrowserTestStore::new(), Platform::Web);
}

fn run_undo_independent_remote_refusal_and_neighbors_suite<S: RawStoreInspect>(
    store: S,
    platform: Platform,
) {
    let gpen = DefaultBrushPreset::GPen as u32;
    let monoline = DefaultBrushPreset::Monoline as u32;
    let airbrush = DefaultBrushPreset::Airbrush as u32;
    let pencil = DefaultBrushPreset::Pencil as u32;
    let mut a = ControllerWindow::open(store.clone(), platform, 1_000);
    let mut b = ControllerWindow::open(store.clone(), platform, 2_000);

    a.dispatch(UiAction::SelectBrush { id: airbrush });
    b.dispatch(UiAction::SelectBrush { id: airbrush });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    b.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    let orig_hardness = a.host.session.engine().brush().hardness;

    a.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.25 });
    a.flush_save();
    b.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.88 });
    b.flush_save();
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    assert!((a.host.session.engine().brush().hardness - orig_hardness).abs() < 1e-3);
    assert!((a.editing().tools.overrides[&airbrush]["spacing"] - 0.88).abs() < 1e-3);

    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let copy_a = a.editing().preset;
    let _ = pollster::block_on(b.controller.manager.reload_tools()).unwrap();
    b.pump();
    b.dispatch(UiAction::SelectBrush { id: copy_a });
    b.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.15 });
    b.flush_save();
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    assert!(a.host.session.state().notice.is_some());
    assert!(a.editing().tools.has_own_brush(copy_a));
    assert!((a.editing().tools.overrides[&copy_a]["hardness"] - 0.15).abs() < 1e-3);

    a.dispatch(UiAction::SelectBrush { id: airbrush });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let copy_slot = a.editing().preset;
    a.dispatch(UiAction::SelectBrush { id: copy_slot });
    assert_eq!(a.editing().tool_slots.choices.get(&ToolSlotId::Paint), Some(&ToolVariant::BrushPreset { id: copy_slot }));
    a.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.22 });
    a.flush_save();
    a.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    a.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    a.pump();
    assert!(!a.editing().tools.has_own_brush(copy_slot));
    assert_eq!(a.editing().tools.deleted.get(&copy_slot), Some(&airbrush));
    assert_ne!(a.editing().tool_slots.choices.get(&ToolSlotId::Paint), Some(&ToolVariant::BrushPreset { id: copy_slot }));

    a.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::PinBrush { id: gpen } });
    a.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::PinBrush { id: monoline } });
    a.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::PinBrush { id: airbrush } });
    a.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::UnpinBrush { id: monoline } });
    b.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::PinBrush { id: pencil } });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    assert_eq!(pinned_ids(&a.editing().tools), vec![gpen, monoline, airbrush, pencil]);

    a.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::UnpinBrush { id: monoline } });
    b.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::UnpinBrush { id: gpen } });
    b.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::UnpinBrush { id: airbrush } });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    assert_eq!(pinned_ids(&a.editing().tools), vec![pencil, monoline]);
    assert_eq!(store.pending_count(), 0);
    assert_eq!(store.pending_ops_count(), 0);
}

#[test]
fn ui_dispatch_undo_independent_remote_refusal_and_neighbors_match_on_sqlite_and_browser() {
    run_undo_independent_remote_refusal_and_neighbors_suite(
        SqliteTestStore::new("p7a-fix2-undo-sqlite"),
        Platform::Gtk,
    );
    run_undo_independent_remote_refusal_and_neighbors_suite(BrowserTestStore::new(), Platform::Web);
}

fn run_tombstone_restart_suite<S: RawStoreInspect>(store: S, platform: Platform) {
    let airbrush = DefaultBrushPreset::Airbrush as u32;
    let pencil = DefaultBrushPreset::Pencil as u32;
    let mut a = ControllerWindow::open(store.clone(), platform, 1_000);
    a.dispatch(UiAction::SelectBrush { id: airbrush });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let copy = a.editing().preset;
    a.dispatch(UiAction::SelectBrush { id: copy });
    assert_eq!(a.editing().tool_slots.choices.get(&ToolSlotId::Paint), Some(&ToolVariant::BrushPreset { id: copy }));

    let mut layout = a.host.session.state().workspace.layout.clone();
    let first_tile = layout.panel(layer_ui::Panel::Toolbar).unwrap().tiles()[0].id;
    layout
        .insert_tools(layer_ui::Panel::Toolbar, Some(first_tile), &[ToolbarControl::Brush { id: copy }])
        .unwrap();
    let tile_id = layout.panel(layer_ui::Panel::Toolbar).unwrap().tiles()[0].id;
    layout
        .insert_tools(layer_ui::Panel::Toolbar, Some(tile_id), &[ToolbarControl::ToolSlot { slot: ToolSlotId::Paint }])
        .unwrap();
    let slot_tile_id = layout.panel(layer_ui::Panel::Toolbar).unwrap().tiles()[0].id;
    let mut layout_val = serde_json::to_value(&layout).unwrap();
    let bubble_id = layout_val["next_id"].as_u64().unwrap() as u32;
    layout_val["next_id"] = serde_json::json!(bubble_id + 1);
    layout_val["bubbles"]["bubbles"] = serde_json::json!([{
        "id": bubble_id,
        "source": BubbleSource::Control { control: ToolbarControl::Brush { id: copy } },
        "corner": "top_left",
        "offset": [220.0, 220.0],
    }]);
    let layout: layer_ui::DockLayout = serde_json::from_value(layout_val).unwrap();
    a.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(layer_ui::WorkspaceState { layout, ..a.host.session.state().workspace.clone() }),
    });
    a.flush_save();

    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Menu { id: copy, action: BrushMenuAction::Delete } });
    assert_eq!(a.editing().tools.deleted.get(&copy), Some(&airbrush));
    a.flush_save();
    pollster::block_on(a.controller.manager.close()).unwrap();

    let mut restarted = ControllerWindow::open(store.clone(), platform, 5_000);
    restarted.host.resize(1280, 800, 1.0);
    assert_eq!(restarted.editing().tools.deleted.get(&copy), Some(&airbrush));

    restarted.dispatch(UiAction::SelectBrush { id: pencil });
    restarted.dispatch(UiAction::ActivateTile { panel: layer_ui::Panel::Toolbar, tile: tile_id });
    assert_eq!(restarted.editing().preset, airbrush);

    restarted.dispatch(UiAction::SelectBrush { id: pencil });
    restarted.dispatch(UiAction::Bubble { action: layer_ui::BubbleAction::Tap { id: bubble_id, position: [220.0, 220.0] } });
    assert_eq!(restarted.editing().preset, airbrush);

    restarted.dispatch(UiAction::SelectBrush { id: pencil });
    restarted.dispatch(UiAction::ActivateTile { panel: layer_ui::Panel::Toolbar, tile: slot_tile_id });
    assert_eq!(restarted.editing().preset, airbrush);

    let anchor = layer_ui::DrawerAnchor::Tile { panel: layer_ui::Panel::Toolbar, tile: slot_tile_id };
    restarted.dispatch(UiAction::ActivateTile { panel: layer_ui::Panel::Toolbar, tile: slot_tile_id });
    let drawer = restarted.host.session.state().customization.drawer.as_ref().expect("slot drawer");
    assert_eq!(drawer.anchor, anchor);
    assert!(drawer.tool_set.as_ref().unwrap().subtools.iter().all(|item| item.action != UiAction::SelectBrush { id: copy }));
}

#[test]
fn tombstone_fallback_after_restart_covers_tile_bubble_slot_and_drawer_on_sqlite_and_browser() {
    run_tombstone_restart_suite(SqliteTestStore::new("p7a-fix2-tomb-sqlite"), Platform::Gtk);
    run_tombstone_restart_suite(BrowserTestStore::new(), Platform::Web);
}

fn run_leaf_guards_and_malformed_known_fields_suite<S: RawStoreInspect>(
    store: S,
    platform: Platform,
    make_empty: impl Fn() -> S,
) {
    let english = Localizer::shared(UiLanguage::English);
    let airbrush = DefaultBrushPreset::Airbrush as u32;
    let empty_store = make_empty();
    let mut initial_structural = layer_ui::EditingState::default();
    let _ = initial_structural.tools.duplicate(airbrush, &english).unwrap();
    let mut initial_batch = CommitBatch::prepare(Owner::fresh(), Vec::new()).unwrap();
    initial_batch.editing_json = Some(serde_json::to_string(&initial_structural).unwrap());
    let err = pollster::block_on(empty_store.execute(StoreRequest::Commit { batch: initial_batch })).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidData);
    assert!(!err.to_string().to_lowercase().contains("brush library"), "{err}");

    let mut a = ControllerWindow::open(store.clone(), platform, 1_000);
    a.dispatch(UiAction::SelectBrush { id: airbrush });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let own_id = a.editing().preset;
    let mut b = ControllerWindow::open(store.clone(), platform, 2_000);

    let valid_json = serde_json::to_string(&a.editing()).unwrap();
    for forbidden in [
        Some(vec!["".to_string()]),
        Some(vec!["/tools".to_string()]),
        Some(vec![format!("/tools/brushes/{own_id}")]),
        Some(vec![format!("/tools/deleted/{own_id}")]),
        Some(vec!["/tools/pins".to_string()]),
        Some(vec!["/tools/layouts/pen".to_string()]),
        Some(vec!["/tools/sets/16777216".to_string()]),
        Some(vec!["/tools/libraries".to_string()]),
        Some(vec!["/tools/library_order".to_string()]),
        Some(vec!["/tools/set_libraries/own:1".to_string()]),
        Some(vec!["/tools/main_library_name".to_string()]),
        None,
    ] {
        let mut bad = CommitBatch::prepare(a.controller.manager.owner.clone(), Vec::new()).unwrap();
        bad.editing_json = Some(valid_json.clone());
        bad.editing_fields = forbidden;
        let err = pollster::block_on(store.execute(StoreRequest::Commit { batch: bad })).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidData);
    }

    a.flush_save();
    let mut raw: serde_json::Value = serde_json::from_str(&store.raw_editing_json().unwrap()).unwrap();
    raw["colors"] = serde_json::json!("corrupt");
    raw["preset"] = serde_json::json!("unreadable");
    raw["tools"]["preview_size"] = serde_json::json!("corrupt");
    raw["tools"]["sculpt"] = serde_json::json!("corrupt");
    store.set_raw_editing_json(&raw.to_string());

    a.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::PinBrush { id: airbrush } });
    let raw_after_op: serde_json::Value = serde_json::from_str(&store.raw_editing_json().unwrap()).unwrap();
    assert_eq!(raw_after_op["colors"], serde_json::json!("corrupt"));
    assert_eq!(raw_after_op["preset"], serde_json::json!("unreadable"));
    assert_eq!(raw_after_op["tools"]["preview_size"], serde_json::json!("corrupt"));
    assert_eq!(raw_after_op["tools"]["sculpt"], serde_json::json!("corrupt"));

    a.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.42 });
    a.flush_save();
    let raw_after_leaf: serde_json::Value = serde_json::from_str(&store.raw_editing_json().unwrap()).unwrap();
    assert_eq!(raw_after_leaf["colors"], serde_json::json!("corrupt"));
    assert_eq!(raw_after_leaf["preset"], serde_json::json!("unreadable"));
    assert_eq!(raw_after_leaf["tools"]["preview_size"], serde_json::json!("corrupt"));
    assert_eq!(raw_after_leaf["tools"]["sculpt"], serde_json::json!("corrupt"));

    b.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Menu { id: own_id, action: BrushMenuAction::Delete } });
    let mut tomb_state = a.editing();
    tomb_state.tools.set_override(own_id, "hardness", 0.3, &english).unwrap();
    let mut tomb_batch = CommitBatch::prepare(a.controller.manager.owner.clone(), Vec::new()).unwrap();
    tomb_batch.editing_json = Some(serde_json::to_string(&tomb_state).unwrap());
    tomb_batch.editing_fields = Some(vec![format!("/tools/overrides/{own_id}/hardness")]);
    let tomb_err = pollster::block_on(store.execute(StoreRequest::Commit { batch: tomb_batch })).unwrap_err();
    assert_eq!(tomb_err.known, Some(WorkspaceRefusal::BrushesChangedInAnotherWindow));

    a.dispatch_without_pump(UiAction::SelectBrush { id: own_id });
    a.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.31 });
    let mut extra = a.editing();
    extra.region_smooth_edges = false;
    a.controller.manager.observe_editing(extra);
    a.flush_save();
    let final_raw: serde_json::Value = serde_json::from_str(&store.raw_editing_json().unwrap()).unwrap();
    assert!(final_raw["tools"]["brushes"].get(own_id.to_string()).is_none());
    assert!(final_raw["tools"].get("overrides").and_then(|v| v.get(own_id.to_string())).is_none());
    assert_eq!(final_raw["region_smooth_edges"], serde_json::json!(false));
    assert!(!a.editing().tools.has_own_brush(own_id));
}

#[test]
fn leaf_structural_guards_tombstone_refusal_and_malformed_known_fields_match_on_sqlite_and_browser() {
    run_leaf_guards_and_malformed_known_fields_suite(
        SqliteTestStore::new("p7a-fix2-guards-sqlite"),
        Platform::Gtk,
        || SqliteTestStore::new("p7a-fix2-guards-empty"),
    );
    run_leaf_guards_and_malformed_known_fields_suite(
        BrowserTestStore::new(),
        Platform::Web,
        BrowserTestStore::new,
    );
}

fn run_crash_recovery_suite<S: RawStoreInspect>(store: S, platform: Platform) {
    let english = Localizer::shared(UiLanguage::English);
    let airbrush = DefaultBrushPreset::Airbrush as u32;
    let mut a = ControllerWindow::open(store.clone(), platform, 1_000);
    a.dispatch(UiAction::SelectBrush { id: airbrush });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let deleted_brush = a.editing().preset;
    let base_editing = a.editing();

    let crashed_owner = Owner::fresh();
    let crashed_op = PendingStructuralOp {
        operation_id: new_id(),
        owner: crashed_owner,
        op: StructuralOp::Brush {
            op: Box::new(BrushLibraryOp::NewSet { tool: Tool::Pen, library: layer_ui::LibraryKey::Main, keep_tool: false, brushes: Vec::new() }),
            language: UiLanguage::English,
        },
        now: 1_500,
    };
    store.inject_pending_op(&crashed_op);
    assert_eq!(store.pending_ops_count(), 1);

    let mut leaf_state = base_editing.clone();
    leaf_state.tools.set_override(deleted_brush, "hardness", 0.3, &english).unwrap();
    leaf_state.region_stop_at_colors = false;
    let mut leaf_batch = CommitBatch::prepare(Owner::fresh(), Vec::new()).unwrap();
    leaf_batch.editing_json = Some(serde_json::to_string(&leaf_state).unwrap());
    leaf_batch.editing_fields = Some(
        crate::store_rules::changed_editing_paths(
            &serde_json::to_value(&base_editing).unwrap(),
            &serde_json::to_value(&leaf_state).unwrap(),
        )
        .into_iter()
        .filter(|p| !crate::store_rules::is_brush_generation_path(p))
        .collect(),
    );
    store.inject_pending(&leaf_batch);

    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Menu { id: deleted_brush, action: BrushMenuAction::Delete } });
    pollster::block_on(a.controller.manager.close()).unwrap();

    let restarted = ControllerWindow::open(store.clone(), platform, 5_000);
    assert_eq!(store.pending_ops_count(), 0);
    let own_pen_sets: Vec<SetKey> = ResolvedLibrary::of(&restarted.editing().tools)
        .sets_of(Tool::Pen)
        .iter()
        .copied()
        .filter(|s| s.is_own())
        .collect();
    assert_eq!(own_pen_sets.len(), 1);
    let _ = pollster::block_on(store.execute(StoreRequest::ApplyOp {
        operation_id: crashed_op.operation_id,
        owner: crashed_op.owner,
        op: crashed_op.op,
        now: crashed_op.now,
    }))
    .unwrap();
    let after_replay = pollster::block_on(restarted.controller.manager.reload_tools()).unwrap().unwrap().0;
    assert_eq!(
        ResolvedLibrary::of(&after_replay).sets_of(Tool::Pen).iter().filter(|s| s.is_own()).count(),
        1
    );

    pollster::block_on(restarted.controller.manager.recover_interrupted(&leaf_batch.operation_id, 6_000)).unwrap();
    let recovered = restarted.controller.manager.editing().unwrap();
    assert!(!recovered.tools.has_own_brush(deleted_brush));
    assert!(!recovered.tools.overrides.contains_key(&deleted_brush));
    assert!(!recovered.region_stop_at_colors);
    assert_eq!(store.pending_count(), 0);
}

#[test]
fn crash_with_journaled_op_and_legacy_leaf_recovery_match_on_sqlite_and_browser() {
    run_crash_recovery_suite(SqliteTestStore::new("p7a-fix2-crash-sqlite"), Platform::Gtk);
    run_crash_recovery_suite(BrowserTestStore::new(), Platform::Web);
}

#[test]
fn op_results_table_prunes_by_age_and_count_without_row_copies_on_sqlite_and_browser() {
    let dir = crate::test_support::temp_dir("p7a-fix2-prune");
    let db_path = dir.join("workspaces.sqlite3");
    let clock = FixedClock::new(1_000);
    let mut sqlite = SqliteStore::with_clock(&db_path, clock.clone()).unwrap();
    let mut browser = BrowserDatabase::default();
    let owner = Owner::fresh();
    let noop_op = StructuralOp::Brush {
        op: Box::new(layer_ui::BrushLibraryOp::SetPin { id: 1, pinned: false }),
        language: layer_ui::UiLanguage::English,
    };
    let noop_result = StructuralOpResult::Brush {
        receipt: Box::new(layer_ui::BrushLibraryReceipt::default()),
        editing_generation: 0,
    };

    let old_id = "op-old".to_string();
    sqlite.handle(StoreRequest::ApplyOp {
        operation_id: old_id.clone(),
        owner: owner.clone(),
        op: noop_op.clone(),
        now: 1_000,
    }).unwrap();
    browser.execute(StoreRequest::ApplyOp {
        operation_id: old_id.clone(),
        owner: owner.clone(),
        op: noop_op.clone(),
        now: 1_000,
    }, 1_000).unwrap();

    let after_week = 1_000 + crate::store_rules::OP_RESULT_MAX_AGE_MS + 1;
    clock.set(after_week);
    sqlite.handle(StoreRequest::Maintenance { owner: None, clear_older: false }).unwrap();
    browser.execute(StoreRequest::Maintenance { owner: None, clear_older: false }, after_week).unwrap();

    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let sql_count: i64 = conn.query_row("SELECT COUNT(*) FROM op_results", [], |r| r.get(0)).unwrap();
    assert_eq!(sql_count, 0);
    let browser_val = serde_json::to_value(&browser).unwrap();
    assert!(browser_val.get("op_results").is_none());

    let base_t = after_week + 10_000;
    clock.set(base_t);
    {
        let tx = conn.unchecked_transaction().unwrap();
        let res_json = serde_json::to_string(&noop_result).unwrap();
        for i in 0..(crate::store_rules::OP_RESULT_MAX_COUNT + 5) {
            tx.execute(
                "INSERT INTO op_results(id,hash,result,recorded_at_ms) VALUES(?1,?2,?3,?4)",
                rusqlite::params![format!("bulk-{i}"), "h", res_json, (base_t + i as u64) as i64],
            ).unwrap();
        }
        tx.commit().unwrap();
    }
    clock.set(base_t + 5000);
    sqlite.handle(StoreRequest::ApplyOp {
        operation_id: "op-final".into(),
        owner: owner.clone(),
        op: noop_op.clone(),
        now: base_t + 5000,
    }).unwrap();
    let sql_count: i64 = conn.query_row("SELECT COUNT(*) FROM op_results", [], |r| r.get(0)).unwrap();
    assert_eq!(sql_count as usize, crate::store_rules::OP_RESULT_MAX_COUNT);
    let oldest_exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM op_results WHERE id='bulk-0')", [], |r| r.get(0)).unwrap();
    let newest_exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM op_results WHERE id='op-final')", [], |r| r.get(0)).unwrap();
    assert!(!oldest_exists && newest_exists);

    let mut b_val = serde_json::to_value(&browser).unwrap();
    let mut map = serde_json::Map::new();
    let res_val = serde_json::to_value(&noop_result).unwrap();
    for i in 0..(crate::store_rules::OP_RESULT_MAX_COUNT + 5) {
        map.insert(format!("bulk-{i}"), serde_json::json!({
            "hash": "h",
            "result": res_val,
            "recorded_at_ms": base_t + i as u64,
            "seq": i as u64,
        }));
    }
    b_val["op_results"] = serde_json::Value::Object(map);
    let mut browser = serde_json::from_value::<BrowserDatabase>(b_val).unwrap();
    browser.execute(StoreRequest::ApplyOp {
        operation_id: "op-final".into(),
        owner,
        op: noop_op,
        now: base_t + 5000,
    }, base_t + 5000).unwrap();
    let final_b = serde_json::to_value(&browser).unwrap();
    let op_map = final_b["op_results"].as_object().unwrap();
    assert_eq!(op_map.len(), crate::store_rules::OP_RESULT_MAX_COUNT);
    assert!(!op_map.contains_key("bulk-0") && op_map.contains_key("op-final"));
    assert!(!serde_json::to_string(&op_map["op-final"]).unwrap().contains("editing_json"));
}

fn run_ui_portable_export_and_import_suite<S: RawStoreInspect>(
    store: S,
    fresh_store: S,
    platform: Platform,
) {
    let airbrush = DefaultBrushPreset::Airbrush as u32;
    let mut win = ControllerWindow::open(store.clone(), platform, 1_000);
    win.dispatch(UiAction::SelectBrush { id: airbrush });
    win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let legacy_brush = win.editing().preset;
    win.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } });
    let SetKey::Own(legacy_set_id) = ResolvedLibrary::of(&win.editing().tools)
        .sets_of(Tool::Pen)
        .iter()
        .copied()
        .find(|s| s.is_own())
        .unwrap()
    else {
        panic!()
    };

    let mut raw: serde_json::Value = serde_json::from_str(&store.raw_editing_json().unwrap()).unwrap();
    raw["tools"]["brushes"][legacy_brush.to_string()] = serde_json::json!({"base": DefaultBrushPreset::GPen as u32, "name": "Old Pen", "settings": {"size": 21.0}});
    raw["tools"]["sets"][legacy_set_id.to_string()].as_object_mut().unwrap().remove("uid");
    store.set_raw_editing_json(&raw.to_string());
    pollster::block_on(win.controller.manager.close()).unwrap();

    let mut win2 = ControllerWindow::open(store.clone(), platform, 2_000);
    let brush_uid = win2.editing().tools.own_brush_uid(legacy_brush).unwrap();
    assert_eq!(win2.editing().tools.own_set_uid(legacy_set_id), None);

    win2.dispatch(UiAction::SelectBrush { id: legacy_brush });
    win2.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.33 });
    win2.flush_save();
    assert_eq!(win2.editing().tools.own_brush_uid(legacy_brush), Some(brush_uid));

    let mut layout = win2.host.session.state().workspace.layout.clone();
    layout.insert_tools(
        layer_ui::Panel::Toolbar,
        None,
        &[
            ToolbarControl::Brush { id: legacy_brush },
            ToolbarControl::BrushSet { set: SetKey::Own(legacy_set_id) },
        ],
    ).unwrap();
    win2.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(layer_ui::WorkspaceState { layout, ..win2.host.session.state().workspace.clone() }),
    });
    win2.flush_save();

    let active_ws_id = win2.controller.manager.active_id().unwrap();
    win2.controller.input(&mut win2.host.session, WorkspaceInput::Export { id: active_ws_id.clone() }, 2_200).unwrap();
    win2.pump();
    let exported1 = win2.controller.take_exported_package().expect("exported package");
    assert_eq!(exported1.kind, PackageKind::WorkspaceBackup);
    let set_uid = win2.editing().tools.own_set_uid(legacy_set_id).expect("export assigns set uid");
    let gen_after_first = win2.controller.manager.editing_generation();

    win2.controller.input(&mut win2.host.session, WorkspaceInput::Export { id: active_ws_id }, 2_300).unwrap();
    win2.pump();
    let exported2 = win2.controller.take_exported_package().expect("second export");
    assert_eq!(win2.controller.manager.editing_generation(), gen_after_first);
    let pkg1: serde_json::Value = serde_json::from_slice(&exported1.bytes).unwrap();
    let pkg2: serde_json::Value = serde_json::from_slice(&exported2.bytes).unwrap();
    assert_eq!(pkg1["portable_brushes"], pkg2["portable_brushes"]);
    assert_eq!(pkg1["portable_sets"], pkg2["portable_sets"]);

    win2.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    win2.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Rename { id: legacy_brush, name: "Renamed Once".into() } });
    win2.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    assert_eq!(win2.editing().tools.own_brush_uid(legacy_brush), Some(brush_uid));
    assert_eq!(win2.editing().tools.own_set_uid(legacy_set_id), Some(set_uid));

    let pkg_path = std::env::temp_dir().join(format!("capy-ws-import-{}.capyworkspace", new_id()));
    std::fs::write(&pkg_path, &exported1.bytes).unwrap();
    let pkg_path_str = pkg_path.to_string_lossy().into_owned();
    win2.controller.input(
        &mut win2.host.session,
        WorkspaceInput::Import { path: pkg_path_str.clone(), kind: PackageKind::WorkspaceBackup },
        2_500,
    ).unwrap();
    win2.pump();
    assert!(win2.host.session.state().workspace.layout.panels.iter().flat_map(|p| p.tiles())
        .any(|t| t.control == ToolbarControl::Brush { id: legacy_brush }));
    assert!(win2.host.session.state().workspace.layout.panels.iter().flat_map(|p| p.tiles())
        .any(|t| t.control == ToolbarControl::BrushSet { set: SetKey::Own(legacy_set_id) }));

    let mut fresh = ControllerWindow::open(fresh_store, platform, 3_000);
    fresh.controller.input(
        &mut fresh.host.session,
        WorkspaceInput::Import { path: pkg_path_str, kind: PackageKind::WorkspaceBackup },
        3_100,
    ).unwrap();
    fresh.pump();
    let _ = std::fs::remove_file(&pkg_path);
    let notice = fresh.host.session.state().notice.as_ref().expect("skipped refs notice");
    assert!(notice.text.contains('2') || notice.text.contains('4'), "{}", notice.text);
    assert!(fresh.host.session.state().workspace.layout.panels.iter().flat_map(|p| p.tiles())
        .all(|t| t.control != ToolbarControl::Brush { id: legacy_brush }));

    let mut dup_pkg = pkg1.clone();
    dup_pkg["portable_brushes"][(legacy_brush + 1).to_string()] = pkg1["portable_brushes"][legacy_brush.to_string()].clone();
    let dup_err = import_package_with_tools(&serde_json::to_vec(&dup_pkg).unwrap(), PackageKind::WorkspaceBackup, 3_200, Some(&win2.editing().tools)).unwrap_err();
    assert!(dup_err.message.contains("duplicate"), "{}", dup_err.message);

    let english = Localizer::shared(UiLanguage::English);
    let mut ambiguous_tools = win2.editing().tools.clone();
    let extra = ambiguous_tools.duplicate(airbrush, &english).unwrap();
    let mut amb_val = serde_json::to_value(&ambiguous_tools).unwrap();
    amb_val["brushes"][extra.to_string()] = serde_json::json!({"base": airbrush, "name": "Twin", "uid": pkg1["portable_brushes"][legacy_brush.to_string()]});
    let ambiguous_tools: layer_ui::ToolMemory = serde_json::from_value(amb_val).unwrap();
    let amb_err = import_package_with_tools(&exported1.bytes, PackageKind::WorkspaceBackup, 3_200, Some(&ambiguous_tools)).unwrap_err();
    assert!(amb_err.message.contains("Multiple local brushes"), "{}", amb_err.message);
}

#[test]
fn ui_production_portable_export_and_worker_import_round_trip_on_sqlite_and_browser() {
    run_ui_portable_export_and_import_suite(
        SqliteTestStore::new("p7a-fix2-export-sqlite"),
        SqliteTestStore::new("p7a-fix2-export-sqlite-fresh"),
        Platform::Gtk,
    );
    run_ui_portable_export_and_import_suite(
        BrowserTestStore::new(),
        BrowserTestStore::new(),
        Platform::Web,
    );
}

#[derive(Default)]
struct FaultState {
    fail_commits: usize,
    fail_tools: usize,
    tools_calls: usize,
    apply_op_gate: Option<async_channel::Receiver<()>>,
    tools_gate: Option<async_channel::Receiver<()>>,
    captured_imports: Vec<(usize, usize, Option<String>)>,
    reject_imports: bool,
}

#[derive(Clone)]
struct FaultyStore {
    inner: BrowserTestStore,
    faults: Rc<RefCell<FaultState>>,
}

impl FaultyStore {
    fn new(inner: BrowserTestStore) -> Self {
        Self { inner, faults: Rc::new(RefCell::new(FaultState::default())) }
    }
}

impl WorkspaceStore for FaultyStore {
    async fn execute(&self, request: StoreRequest) -> Result<StoreResponse, StoreError> {
        match &request {
            StoreRequest::Commit { .. } => {
                let mut f = self.faults.borrow_mut();
                if f.fail_commits > 0 {
                    f.fail_commits -= 1;
                    return Err(StoreError::new(ErrorKind::FailedWrite, "injected commit failure"));
                }
            }
            StoreRequest::ApplyOp { .. } => {
                let gate = self.faults.borrow_mut().apply_op_gate.take();
                if let Some(gate) = gate { let _ = gate.recv().await; }
            }
            StoreRequest::Tools { .. } => {
                let fail = {
                    let mut f = self.faults.borrow_mut();
                    f.tools_calls += 1;
                    if f.fail_tools > 0 {
                        f.fail_tools -= 1;
                        true
                    } else {
                        false
                    }
                };
                if fail {
                    return Err(StoreError::new(ErrorKind::Unavailable, "injected reload failure"));
                }
                let gate = self.faults.borrow_mut().tools_gate.take();
                if let Some(gate) = gate { let _ = gate.recv().await; }
            }
            StoreRequest::ImportPackage { payload, .. } if self.faults.borrow().reject_imports => {
                let record = match payload {
                    ImportPayload::Handle(_) => (1, 0, None),
                    ImportPayload::Path(p) => (0, 0, Some(p.clone())),
                    ImportPayload::Detached => (0, 0, None),
                };
                self.faults.borrow_mut().captured_imports.push(record);
                return Err(StoreError::invalid("spy import"));
            }
            _ => {}
        }
        self.inner.execute(request).await
    }
}

impl RawStoreInspect for FaultyStore {
    fn raw_editing_json(&self) -> Option<String> { self.inner.raw_editing_json() }
    fn set_raw_editing_json(&self, json: &str) { self.inner.set_raw_editing_json(json); }
    fn pending_count(&self) -> usize { self.inner.pending_count() }
    fn pending_ops_count(&self) -> usize { self.inner.pending_ops_count() }
    fn inject_pending(&self, batch: &CommitBatch) { self.inner.inject_pending(batch); }
    fn inject_pending_op(&self, pending: &PendingStructuralOp) { self.inner.inject_pending_op(pending); }
}

#[test]
fn pending_brush_op_completes_on_flush_error_reload_error_retry_and_close() {
    let gpen = DefaultBrushPreset::GPen as u32;
    let airbrush = DefaultBrushPreset::Airbrush as u32;

    let store = FaultyStore::new(BrowserTestStore::new());
    let mut win = ControllerWindow::open(store.clone(), Platform::Gtk, 1_000);
    win.dispatch(UiAction::SelectBrush { id: airbrush });
    win.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.31 });
    assert!(win.controller.manager.dirty());
    store.faults.borrow_mut().fail_commits = 1;
    win.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::PinBrush { id: gpen } });
    assert!(!win.host.session.has_queued_brush_input());
    assert!(win.controller.idle());
    assert!(win.controller.view.error.is_some());
    assert!(!pinned_ids(&win.editing().tools).contains(&gpen));
    win.controller.input(&mut win.host.session, WorkspaceInput::Retry, win.now + 50).unwrap();
    win.pump();
    assert!(win.controller.view.error.is_none());
    win.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.44 });
    win.flush_save();
    assert!((win.editing().tools.overrides.get(&airbrush).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.44).abs() < 1e-3);

    let store2 = FaultyStore::new(BrowserTestStore::new());
    let mut win2 = ControllerWindow::open(store2.clone(), Platform::Gtk, 2_000);
    win2.dispatch(UiAction::SelectBrush { id: airbrush });
    win2.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    let (op_tx, op_rx) = async_channel::bounded(1);
    {
        let mut f = store2.faults.borrow_mut();
        f.apply_op_gate = Some(op_rx);
        f.fail_tools = 2;
        f.tools_calls = 0;
    }
    win2.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    win2.controller.tick(&mut win2.host.session, win2.now);
    assert!(win2.host.session.has_queued_brush_input());
    win2.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.27 });
    op_tx.try_send(()).unwrap();
    let mut drained_before_retry = false;
    for _ in 0..50 {
        win2.controller.tick(&mut win2.host.session, win2.now);
        if !win2.host.session.has_queued_brush_input() {
            drained_before_retry = true;
            break;
        }
    }
    assert!(drained_before_retry);
    let copy2 = win2.editing().preset;
    assert!(win2.editing().tools.has_own_brush(copy2));
    assert!((win2.editing().tools.overrides.get(&copy2).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.27).abs() < 1e-3);
    win2.pump();
    assert_eq!(store2.faults.borrow().tools_calls, 2);
    assert!(win2.controller.view.error.is_some());
    assert!(win2.controller.idle());

    let store3 = FaultyStore::new(BrowserTestStore::new());
    let mut win3 = ControllerWindow::open(store3.clone(), Platform::Gtk, 3_000);
    win3.dispatch(UiAction::SelectBrush { id: airbrush });
    win3.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    let (op_tx3, op_rx3) = async_channel::bounded(1);
    {
        let mut f = store3.faults.borrow_mut();
        f.apply_op_gate = Some(op_rx3);
        f.fail_tools = 1;
        f.tools_calls = 0;
    }
    win3.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    win3.controller.tick(&mut win3.host.session, win3.now);
    win3.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.19 });
    op_tx3.try_send(()).unwrap();
    win3.pump();
    assert_eq!(store3.faults.borrow().tools_calls, 2);
    assert!(win3.controller.view.error.is_none());
    let copy3 = win3.editing().preset;
    assert!(win3.editing().tools.has_own_brush(copy3));
    assert!((win3.editing().tools.overrides.get(&copy3).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.19).abs() < 1e-3);
    win3.flush_save();
    let persisted: layer_ui::EditingState = serde_json::from_str(&store3.raw_editing_json().unwrap()).unwrap();
    assert!((persisted.tools.overrides.get(&copy3).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.19).abs() < 1e-3);

    let store4 = FaultyStore::new(BrowserTestStore::new());
    let mut win4 = ControllerWindow::open(store4.clone(), Platform::Gtk, 4_000);
    win4.dispatch(UiAction::SelectBrush { id: airbrush });
    let (op_tx4, op_rx4) = async_channel::bounded(1);
    store4.faults.borrow_mut().apply_op_gate = Some(op_rx4);
    win4.dispatch_without_pump(UiAction::BrushLibrary { action: BrushLibraryAction::PinBrush { id: gpen } });
    win4.controller.tick(&mut win4.host.session, win4.now);
    win4.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.35 });
    win4.controller.input(&mut win4.host.session, WorkspaceInput::Close, win4.now + 10).unwrap();
    op_tx4.try_send(()).unwrap();
    win4.pump();
    assert!(win4.controller.view.closed);
    assert!(!win4.host.session.has_queued_brush_input());
    let after_close: layer_ui::EditingState = serde_json::from_str(&store4.raw_editing_json().unwrap()).unwrap();
    assert!(pinned_ids(&after_close.tools).contains(&gpen));
    assert!((after_close.tools.overrides.get(&airbrush).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.35).abs() < 1e-3);
}

#[test]
fn drawing_switch_copy_deleted_before_reload_and_queued_selection_tip_undo_drain_cleanly() {
    let gpen = DefaultBrushPreset::GPen as u32;
    let monoline = DefaultBrushPreset::Monoline as u32;
    let airbrush = DefaultBrushPreset::Airbrush as u32;

    let store = FaultyStore::new(BrowserTestStore::new());
    let mut win = ControllerWindow::open(store.clone(), Platform::Gtk, 1_000);
    win.dispatch(UiAction::SelectBrush { id: airbrush });
    let (op_tx, op_rx) = async_channel::bounded(1);
    store.faults.borrow_mut().apply_op_gate = Some(op_rx);
    win.dispatch_without_pump(UiAction::BrushLibrary { action: BrushLibraryAction::PinBrush { id: gpen } });
    win.controller.tick(&mut win.host.session, win.now);
    assert!(win.host.session.has_queued_brush_input());
    win.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.29 });

    let mut host_b = crate::test_support::uncovered(layer_host::NativeHost::new(Platform::Gtk).unwrap());
    host_b.dispatch(UiAction::SelectBrush { id: airbrush }).unwrap();
    host_b.session.inherit_window_state(&win.host.session).unwrap();
    win.host.session.suspend_renderer().unwrap();
    win.host.session.park_document().unwrap();
    assert!(host_b.session.has_queued_brush_input());
    assert!(!win.host.session.has_queued_brush_input());
    let mut host_a = std::mem::replace(&mut win.host, host_b);
    op_tx.try_send(()).unwrap();
    win.pump();
    assert!(!win.host.session.has_queued_brush_input());
    assert!(pinned_ids(&win.editing().tools).contains(&gpen));
    assert!((win.editing().tools.overrides.get(&airbrush).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.29).abs() < 1e-3);
    host_a.session.inherit_window_state(&win.host.session).unwrap();
    assert!(!host_a.session.has_queued_brush_input());
    assert!(pinned_ids(&host_a.session.editing_state().tools).contains(&gpen));

    let shared = BrowserTestStore::new();
    let faulty_a = FaultyStore::new(shared.clone());
    let mut a = ControllerWindow::open(faulty_a.clone(), Platform::Gtk, 2_000);
    a.dispatch(UiAction::SelectBrush { id: airbrush });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    let (tools_tx, tools_rx) = async_channel::bounded(1);
    faulty_a.faults.borrow_mut().tools_gate = Some(tools_rx);
    a.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let mut created_copy = None;
    for _ in 0..50 {
        a.controller.tick(&mut a.host.session, a.now);
        if let Some(raw) = shared.raw_editing_json()
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
            && let Some(id) = val["tools"]["brushes"].as_object().and_then(|m| m.keys().next()).and_then(|k| k.parse::<u32>().ok())
        {
            created_copy = Some(id);
            break;
        }
    }
    let copy_id = created_copy.expect("duplicate committed before reload");
    assert!(a.host.session.has_queued_brush_input());
    a.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.24 });
    pollster::block_on(shared.execute(StoreRequest::ApplyOp {
        operation_id: "peer-delete-before-reload".into(),
        owner: Owner::fresh(),
        op: StructuralOp::Brush {
            op: Box::new(BrushLibraryOp::DeleteBrush { id: copy_id }),
            language: UiLanguage::English,
        },
        now: 2_100,
    }))
    .unwrap();
    tools_tx.try_send(()).unwrap();
    a.pump();
    assert!(!a.host.session.has_queued_brush_input());
    assert!(!a.editing().tools.exists(copy_id));
    assert_eq!(a.editing().preset, airbrush);
    assert!((a.editing().tools.overrides.get(&airbrush).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.24).abs() < 1e-3);

    let store_q = FaultyStore::new(BrowserTestStore::new());
    let mut wq = ControllerWindow::open(store_q.clone(), Platform::Gtk, 3_000);
    wq.dispatch(UiAction::SelectBrush { id: airbrush });
    wq.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    wq.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::ImportTip { target: layer_ui::TipTarget::Primary } });
    let tip_req = wq.host.session.state().requests.iter()
        .find_map(|r| matches!(r.kind, layer_ui::HostRequestKind::Paper { request: layer_ui::paper_library::PaperRequest::ImportTip }).then_some(r.id))
        .unwrap();
    let (q_tx, q_rx) = async_channel::bounded(1);
    store_q.faults.borrow_mut().apply_op_gate = Some(q_rx);
    wq.dispatch_without_pump(UiAction::BrushLibrary { action: BrushLibraryAction::PinBrush { id: gpen } });
    wq.controller.tick(&mut wq.host.session, wq.now);
    wq.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.21 });
    let tip_id = "a".repeat(64);
    let tip_entry = layer_ui::paper_library::PaperEntry {
        id: tip_id.clone(),
        name: "Queued Tip".into(),
        bytes: 16,
        preview: Arc::from(vec![255u8; 16]),
    };
    wq.host.session.tip_imported(Some(tip_req), vec![tip_entry], &tip_id, (layer_core::tip_masks::PictureKind::Gray, 4, 4, Arc::from(vec![255u8; 16]))).unwrap();
    wq.dispatch_without_pump(UiAction::SelectBrush { id: monoline });
    q_tx.try_send(()).unwrap();
    wq.pump();
    assert_eq!(wq.editing().preset, monoline);
    assert!((wq.editing().tools.overrides.get(&airbrush).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.21).abs() < 1e-3);
    assert!(wq.editing().tools.tips.contains_key(&airbrush));
    assert!(!wq.editing().tools.tips.contains_key(&monoline));

    let store_u = FaultyStore::new(BrowserTestStore::new());
    let mut wu = ControllerWindow::open(store_u.clone(), Platform::Gtk, 4_000);
    wu.dispatch(UiAction::SelectBrush { id: airbrush });
    wu.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    let (u_tx, u_rx) = async_channel::bounded(1);
    store_u.faults.borrow_mut().apply_op_gate = Some(u_rx);
    wu.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    wu.controller.tick(&mut wu.host.session, wu.now);
    let reply = wu.host.session.input(layer_ui::UiInput::Key {
        key: "z".into(),
        latin: Some("z".into()),
        pressed: true,
        repeat: false,
        modifiers: layer_ui::Modifiers { command: true, shift: false, alt: false },
        editing: false,
        divider: None,
    }).unwrap();
    assert!(reply.handled);
    u_tx.try_send(()).unwrap();
    wu.pump();
    assert!(serde_json::to_value(&wu.editing().tools).unwrap()["brushes"].as_object().is_none_or(|m| m.is_empty()));
    assert_eq!(wu.editing().preset, airbrush);
}

fn run_saved_brush_change_suite<S: RawStoreInspect>(store: S, platform: Platform) {
    let paintbrush = DefaultBrushPreset::Paintbrush as u32;
    let mut a = ControllerWindow::open(store.clone(), platform, 1_000);
    a.dispatch(UiAction::SelectBrush { id: paintbrush });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let own = a.editing().preset;
    a.flush_save();
    pollster::block_on(a.controller.manager.close()).unwrap();
    let mut raw: serde_json::Value = serde_json::from_str(&store.raw_editing_json().unwrap()).unwrap();
    raw["tools"]["brushes"][own.to_string()] = serde_json::json!({
        "base": paintbrush, "name": "Old", "settings": {"second_mode": 0.0, "second_strength": 0.7},
        "second_tip": {"kind": "image", "asset": layer_core::LEAF_TIP_ASSET},
    });
    raw["tools"]["overrides"][own.to_string()] = serde_json::json!({"second_mode": 1.0});
    store.set_raw_editing_json(&raw.to_string());

    let strength = |win: &ControllerWindow<S>| win.host.session.engine().configured_brush().second_brush.as_ref().map(|second| second.strength);
    let mut a = ControllerWindow::open(store.clone(), platform, 2_000);
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    assert_eq!(strength(&a), Some(0.7));
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "second_strength".into() } });
    assert_eq!(strength(&a), Some(0.0));
    a.flush_save();
    let mut b = ControllerWindow::open(store.clone(), platform, 3_000);
    b.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    assert_eq!(strength(&b), Some(0.0), "a value that was reset stays reset");

    let paint = |win: &ControllerWindow<S>| { let brush = win.host.session.engine().configured_brush(); (brush.hardness, brush.spacing) };
    let save = |win: &mut ControllerWindow<S>, setting: &str, value: f32| {
        pollster::block_on(win.controller.manager.reload_tools()).unwrap();
        win.pump();
        win.dispatch(UiAction::SetToolSetting { id: setting.into(), value });
        win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::UpdateDefault });
    };
    let undo_and_reset = |win: &mut ControllerWindow<S>| {
        win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
        win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetAll });
    };
    let undone = |win: &ControllerWindow<S>| win.host.session.state().notice.as_ref().map(|notice| notice.text.starts_with("Undone: "));
    let (hardness, _) = paint(&a);
    save(&mut a, "hardness", 0.4);
    save(&mut b, "spacing", 0.5);
    undo_and_reset(&mut a);
    assert_eq!((paint(&a), undone(&a)), ((hardness, 0.5), Some(true)), "undo keeps what the other window saved");
    save(&mut a, "hardness", 0.4);
    save(&mut b, "hardness", 0.6);
    undo_and_reset(&mut a);
    assert_eq!((paint(&a), undone(&a)), ((0.6, 0.5), Some(false)), "undo leaves a value the other window saved later");
}

#[test]
fn a_reset_and_two_windows_change_a_saved_brush_the_same_on_sqlite_and_browser() {
    run_saved_brush_change_suite(SqliteTestStore::new("saved-brush-change"), Platform::Gtk);
    run_saved_brush_change_suite(BrowserTestStore::new(), Platform::Web);
}

#[test]
fn mixed_save_repairs_deleted_selection_on_window_and_recovery_while_store_enforces_placement() {
    let airbrush = DefaultBrushPreset::Airbrush as u32;
    let paintbrush = DefaultBrushPreset::Paintbrush as u32;
    let gpen = DefaultBrushPreset::GPen as u32;
    let store = BrowserTestStore::new();
    let mut a = ControllerWindow::open(store.clone(), Platform::Gtk, 1_000);
    let mut b = ControllerWindow::open(store.clone(), Platform::Gtk, 2_000);

    a.dispatch(UiAction::SelectBrush { id: airbrush });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let brush_x = a.editing().preset;
    a.dispatch(UiAction::SelectBrush { id: paintbrush });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let brush_y = a.editing().preset;
    a.flush_save();

    a.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.28 });
    a.dispatch_without_pump(UiAction::SelectBrush { id: brush_x });
    assert_eq!(a.editing().preset, brush_x);

    pollster::block_on(b.controller.manager.reload_tools()).unwrap();
    b.pump();
    b.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::Menu { id: brush_x, action: BrushMenuAction::Delete },
    });
    a.flush_save();
    let stored_after_mixed: layer_ui::EditingState = serde_json::from_str(&store.raw_editing_json().unwrap()).unwrap();
    assert!(!stored_after_mixed.tools.exists(brush_x));
    assert_ne!(stored_after_mixed.preset, brush_x);
    assert!((stored_after_mixed.tools.overrides.get(&brush_y).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.28).abs() < 1e-3);

    a.dispatch(UiAction::SelectBrush { id: airbrush });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let brush_z = a.editing().preset;
    a.flush_save();

    let mut crashed_ed: layer_ui::EditingState = serde_json::from_str(&store.raw_editing_json().unwrap()).unwrap();
    let loc = Localizer::shared(UiLanguage::English);
    crashed_ed.preset = brush_z;
    crashed_ed.tools.set_override(brush_y, "hardness", 0.61, &loc).unwrap();
    crashed_ed.tools.set_override(brush_z, "hardness", 0.42, &loc).unwrap();
    let mut pending_batch = CommitBatch::prepare(Owner::fresh(), vec![]).unwrap();
    pending_batch.editing_json = Some(serde_json::to_string(&crashed_ed).unwrap());
    pending_batch.editing_fields = Some(vec![
        "/preset".into(),
        format!("/tools/overrides/{brush_y}/hardness"),
        format!("/tools/overrides/{brush_z}/hardness"),
    ]);
    pollster::block_on(b.controller.manager.reload_tools()).unwrap();
    b.pump();
    b.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::Menu { id: brush_z, action: BrushMenuAction::Delete },
    });
    store.inject_pending(&pending_batch);
    pollster::block_on(a.controller.manager.recover_interrupted(&pending_batch.operation_id, 3_000)).unwrap();
    let recovered: layer_ui::EditingState = serde_json::from_str(&store.raw_editing_json().unwrap()).unwrap();
    assert!(!recovered.tools.exists(brush_z));
    assert_ne!(recovered.preset, brush_z);
    assert!((recovered.tools.overrides.get(&brush_y).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.61).abs() < 1e-3);

    a.dispatch(UiAction::SelectBrush { id: gpen });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let moved_p = a.editing().preset;
    pollster::block_on(b.controller.manager.reload_tools()).unwrap();
    b.pump();
    b.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::MoveBrushes {
            ids: [moved_p].into(),
            destination: SetKey::Builtin(layer_ui::ToolGroup::Blend),
            index: None,
        },
    });
    let base_raw = store.raw_editing_json().unwrap();
    for (field, mutator) in [
        ("/tools/tools/brush", Box::new(|v: &mut serde_json::Value| { v["tools"]["tools"]["brush"] = serde_json::json!(moved_p); }) as Box<dyn Fn(&mut serde_json::Value)>),
        ("/tools/groups/pen", Box::new(|v: &mut serde_json::Value| { v["tools"]["groups"]["pen"] = serde_json::json!(moved_p); })),
        ("/tools/remembered_sets/builtin:pen", Box::new(|v: &mut serde_json::Value| { v["tools"]["remembered_sets"]["builtin:pen"] = serde_json::json!(moved_p); })),
    ] {
        let mut val: serde_json::Value = serde_json::from_str(&base_raw).unwrap();
        mutator(&mut val);
        let mut bad = CommitBatch::prepare(Owner::fresh(), vec![]).unwrap();
        bad.editing_json = Some(val.to_string());
        bad.editing_fields = Some(vec![field.into()]);
        let err = pollster::block_on(store.execute(StoreRequest::Commit { batch: bad })).unwrap_err();
        assert!(matches!(err.kind, ErrorKind::Conflict | ErrorKind::InvalidData), "{field}: {err:?}");
    }
}

#[test]
fn import_handle_and_path_never_read_bytes_on_editor_thread() {
    #[derive(Debug)]
    struct UnreadHandle(Arc<std::sync::atomic::AtomicUsize>);
    impl ImportSource for UnreadHandle {
        fn read_bounded(&self, _limit: usize) -> Result<Vec<u8>, StoreError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Vec::new())
        }
    }
    let store = FaultyStore::new(BrowserTestStore::new());
    let mut win = ControllerWindow::open(store.clone(), Platform::Gtk, 1_000);
    store.faults.borrow_mut().reject_imports = true;

    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    win.controller
        .import_payload(
            &mut win.host.session,
            ImportPayload::Handle(Arc::new(UnreadHandle(Arc::clone(&reads)))),
            PackageKind::WorkspaceBackup,
            win.now + 10,
        )
        .unwrap();
    win.pump();
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(store.faults.borrow().captured_imports[0], (1, 0, None));

    let path = "/nonexistent/capycanvas-128mib-import.capy".to_string();
    win.controller
        .import_payload(&mut win.host.session, ImportPayload::Path(path.clone()), PackageKind::WorkspaceBackup, win.now + 20)
        .unwrap();
    win.pump();
    assert_eq!(store.faults.borrow().captured_imports[1], (0, 0, Some(path)));
}

#[test]
fn gated_reset_move_tile_and_phone_move_tool_survive_pending_ops() {
    let airbrush = DefaultBrushPreset::Airbrush as u32;
    let store = FaultyStore::new(BrowserTestStore::new());
    let mut win = ControllerWindow::open(store.clone(), Platform::Gtk, 1_000);
    win.dispatch(UiAction::SelectBrush { id: airbrush });
    win.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.21 });
    win.flush_save();
    win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });

    let (dup_tx, dup_rx) = async_channel::bounded(1);
    store.faults.borrow_mut().apply_op_gate = Some(dup_rx);
    win.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    win.controller.tick(&mut win.host.session, win.now);
    assert!(win.host.session.has_queued_brush_input());

    win.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.66 });
    win.dispatch_without_pump(UiAction::Invoke { command: layer_ui::CommandId::ResetBrush });
    win.dispatch_without_pump(UiAction::BrushSettings {
        action: BrushSettingsAction::Menu { id: airbrush, action: BrushMenuAction::Reset },
    });
    assert!((win.editing().tools.overrides.get(&airbrush).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.21).abs() < 1e-3);
    dup_tx.try_send(()).unwrap();
    win.pump();
    win.flush_save();

    let copy = win.editing().preset;
    assert!(win.editing().tools.has_own_brush(copy));
    assert!(!win.editing().tools.overrides.contains_key(&copy));
    assert!(!win.editing().tools.overrides.contains_key(&airbrush));
    let persisted: layer_ui::EditingState = serde_json::from_str(&store.inner.raw_editing_json().unwrap()).unwrap();
    assert!(!persisted.tools.overrides.contains_key(&copy));
    assert!(!persisted.tools.overrides.contains_key(&airbrush));

    let toolbar_tiles: Vec<u32> = win
        .host
        .session
        .state()
        .workspace
        .layout
        .panel(layer_ui::Panel::Toolbar)
        .unwrap()
        .tiles()
        .iter()
        .map(|t| t.id)
        .collect();
    assert!(toolbar_tiles.len() >= 2);
    let moved_tile = toolbar_tiles[0];
    let target_before = toolbar_tiles[2];

    let (op_tx, op_rx) = async_channel::bounded(1);
    store.faults.borrow_mut().apply_op_gate = Some(op_rx);
    win.dispatch_without_pump(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } });
    win.controller.tick(&mut win.host.session, win.now);
    assert!(win.host.session.has_queued_brush_input());
    win.dispatch_without_pump(UiAction::MoveTile {
        panel: layer_ui::Panel::Toolbar,
        tile: moved_tile,
        target: layer_ui::DockTarget::Tile { panel: layer_ui::Panel::Toolbar, before: Some(target_before) },
        viewport: [1200., 800.],
    });
    assert_eq!(
        win.host.session.state().workspace.layout.panel(layer_ui::Panel::Toolbar).unwrap().tiles()[0].id,
        moved_tile
    );
    op_tx.try_send(()).unwrap();
    win.pump();
    win.flush_save();

    let after_ids: Vec<u32> = win
        .host
        .session
        .state()
        .workspace
        .layout
        .panel(layer_ui::Panel::Toolbar)
        .unwrap()
        .tiles()
        .iter()
        .map(|t| t.id)
        .collect();
    assert_ne!(after_ids[0], moved_tile);
    assert_eq!(after_ids.iter().position(|&id| id == moved_tile).unwrap() + 1, after_ids.iter().position(|&id| id == target_before).unwrap());
    assert!(ResolvedLibrary::of(&win.editing().tools).all_sets().iter().any(|s| s.is_own()));

    let phone_store = FaultyStore::new(BrowserTestStore::new());
    let mut phone = ControllerWindow::open(phone_store.clone(), Platform::Android, 2_000);
    let phone_ids: Vec<u32> = phone
        .host
        .session
        .state()
        .effective_phone_grid()
        .tiles
        .iter()
        .map(|t| t.id)
        .collect();
    assert!(phone_ids.len() >= 3);
    let moved_phone = phone_ids[0];
    let phone_before = phone_ids[2];

    let (phone_tx, phone_rx) = async_channel::bounded(1);
    phone_store.faults.borrow_mut().apply_op_gate = Some(phone_rx);
    phone.dispatch_without_pump(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } });
    phone.controller.tick(&mut phone.host.session, phone.now);
    assert!(phone.host.session.has_queued_brush_input());
    phone.dispatch_without_pump(UiAction::Phone {
        action: layer_ui::PhoneAction::MoveTool { tile: moved_phone, before: Some(phone_before), adoption_serial: None },
    });
    assert_eq!(phone.host.session.state().effective_phone_grid().tiles[0].id, moved_phone);
    phone_tx.try_send(()).unwrap();
    phone.pump();
    phone.flush_save();

    let after_phone: Vec<u32> = phone
        .host
        .session
        .state()
        .workspace
        .layout
        .phone_grid
        .as_ref()
        .unwrap()
        .tiles
        .iter()
        .map(|t| t.id)
        .collect();
    assert_ne!(after_phone[0], moved_phone);
    assert_eq!(after_phone.iter().position(|&id| id == moved_phone).unwrap() + 1, after_phone.iter().position(|&id| id == phone_before).unwrap());
    let ws_id = phone.controller.manager.active_id().unwrap();
    let StoreResponse::Entity(stored) = pollster::block_on(phone_store.inner.execute(StoreRequest::Load { id: ws_id })).unwrap() else {
        panic!()
    };
    let HeadContent::Workspace { head, .. } = stored.entity.content else { panic!() };
    let stored_phone: Vec<u32> = head.current.layout.phone_grid.as_ref().unwrap().tiles.iter().map(|t| t.id).collect();
    assert_eq!(stored_phone, after_phone);
    assert!(ResolvedLibrary::of(&phone.editing().tools).all_sets().iter().any(|s| s.is_own()));
}

#[test]
fn failed_reload_after_peer_allocation_uses_committed_id_for_queued_edit() {
    let airbrush = DefaultBrushPreset::Airbrush as u32;
    let shared = BrowserTestStore::new();
    let faulty_a = FaultyStore::new(shared.clone());
    let mut a = ControllerWindow::open(faulty_a.clone(), Platform::Gtk, 1_000);
    let mut b = ControllerWindow::open(shared.clone(), Platform::Gtk, 2_000);

    b.dispatch(UiAction::SelectBrush { id: airbrush });
    b.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    b.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let peer_copy = b.editing().preset;
    assert_eq!(peer_copy, layer_ui::OWN_BRUSH_FIRST);

    a.dispatch(UiAction::SelectBrush { id: airbrush });
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    let (op_tx, op_rx) = async_channel::bounded(1);
    let (retry_tx, retry_rx) = async_channel::bounded(1);
    {
        let mut f = faulty_a.faults.borrow_mut();
        f.apply_op_gate = Some(op_rx);
        f.fail_tools = 1;
        f.tools_gate = Some(retry_rx);
        f.tools_calls = 0;
    }
    a.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    a.controller.tick(&mut a.host.session, a.now);
    assert!(a.host.session.has_queued_brush_input());
    a.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.31 });
    op_tx.try_send(()).unwrap();

    let committed_copy = peer_copy + 1;
    for _ in 0..100 {
        a.controller.tick(&mut a.host.session, a.now);
        if !a.host.session.has_queued_brush_input() && faulty_a.faults.borrow().tools_calls >= 1 {
            break;
        }
        let _ = a.wake_rx.recv_timeout(std::time::Duration::from_millis(5));
    }
    assert!(!a.host.session.has_queued_brush_input());
    assert_eq!(a.editing().preset, committed_copy);
    assert!(a.editing().tools.has_own_brush(committed_copy));
    assert!((a.editing().tools.overrides.get(&committed_copy).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.31).abs() < 1e-3);
    assert_eq!(a.editing().tools.overrides.get(&peer_copy), None);

    retry_tx.try_send(()).unwrap();
    a.pump();
    assert_eq!(faulty_a.faults.borrow().tools_calls, 2);
    assert_eq!(a.editing().preset, committed_copy);

    a.flush_save();
    let persisted: layer_ui::EditingState = serde_json::from_str(&shared.raw_editing_json().unwrap()).unwrap();
    assert!((persisted.tools.overrides.get(&committed_copy).and_then(|m| m.get("hardness")).copied().unwrap_or(0.0) - 0.31).abs() < 1e-3);
    assert_eq!(persisted.tools.overrides.get(&peer_copy).and_then(|m| m.get("hardness")), None);
}

#[test]
fn exported_toolbar_uids_survive_undo_and_redo_for_brush_and_set() {
    let airbrush = DefaultBrushPreset::Airbrush as u32;
    let store = BrowserTestStore::new();
    let mut win = ControllerWindow::open(store.clone(), Platform::Gtk, 1_000);

    win.dispatch(UiAction::SelectBrush { id: airbrush });
    win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let copy = win.editing().preset;
    let mut layout = win.host.session.state().workspace.layout.clone();
    layout.insert_tools(layer_ui::Panel::Toolbar, None, &[ToolbarControl::Brush { id: copy }]).unwrap();
    win.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(layer_ui::WorkspaceState { layout, ..win.host.session.state().workspace.clone() }),
    });
    win.flush_save();

    let brush_bar_id = pollster::block_on(win.controller.manager.save_toolbar(layer_ui::Panel::Toolbar, "Brush Bar", 1_100)).unwrap();
    win.controller.input(&mut win.host.session, WorkspaceInput::Export { id: brush_bar_id }, 1_200).unwrap();
    win.pump();
    let brush_pkg = win.controller.take_exported_package().expect("exported brush toolbar");
    assert_eq!(brush_pkg.kind, PackageKind::Toolbar);
    let brush_uid = win.editing().tools.own_brush_uid(copy).expect("export assigned brush uid");

    win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    assert!(!win.editing().tools.exists(copy));
    assert_eq!(win.editing().tools.deleted_brush_uids.get(&copy), Some(&brush_uid));
    win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo });
    assert!(win.editing().tools.exists(copy));
    assert_eq!(win.editing().tools.own_brush_uid(copy), Some(brush_uid));
    assert_eq!(win.editing().tools.deleted_brush_uids.get(&copy), None);

    let imported_brush_bar_id = pollster::block_on(
        win.controller.manager.import_reusable_payload_detailed(
            import_handle(brush_pkg.bytes),
            PackageKind::Toolbar,
            1_300,
        ),
    )
    .unwrap()
    .0;
    let StoreResponse::Entity(imported_brush_bar) = pollster::block_on(store.execute(StoreRequest::Load { id: imported_brush_bar_id })).unwrap() else {
        panic!()
    };
    let HeadContent::Toolbar { definition } = imported_brush_bar.entity.content else { panic!() };
    assert!(definition.tiles.iter().any(|t| t.control == ToolbarControl::Brush { id: copy }));

    win.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } });
    let own_set = ResolvedLibrary::of(&win.editing().tools)
        .sets_of(Tool::Pen)
        .iter()
        .copied()
        .find(|s| s.is_own())
        .unwrap();
    let SetKey::Own(set_id) = own_set else { panic!() };
    let mut layout = win.host.session.state().workspace.layout.clone();
    layout.insert_tools(layer_ui::Panel::Toolbar, None, &[ToolbarControl::BrushSet { set: own_set }]).unwrap();
    win.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(layer_ui::WorkspaceState { layout, ..win.host.session.state().workspace.clone() }),
    });
    win.flush_save();

    let set_bar_id = pollster::block_on(win.controller.manager.save_toolbar(layer_ui::Panel::Toolbar, "Set Bar", 1_400)).unwrap();
    win.controller.input(&mut win.host.session, WorkspaceInput::Export { id: set_bar_id }, 1_500).unwrap();
    win.pump();
    let set_pkg = win.controller.take_exported_package().expect("exported set toolbar");
    assert_eq!(set_pkg.kind, PackageKind::Toolbar);
    let set_uid = win.editing().tools.own_set_uid(set_id).expect("export assigned set uid");

    win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    assert!(!ResolvedLibrary::of(&win.editing().tools).all_sets().contains(&own_set));
    assert_eq!(win.editing().tools.deleted_set_uids.get(&set_id), Some(&set_uid));
    win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo });
    assert!(ResolvedLibrary::of(&win.editing().tools).all_sets().contains(&own_set));
    assert_eq!(win.editing().tools.own_set_uid(set_id), Some(set_uid));
    assert_eq!(win.editing().tools.deleted_set_uids.get(&set_id), None);

    let imported_set_bar_id = pollster::block_on(
        win.controller.manager.import_reusable_payload_detailed(
            import_handle(set_pkg.bytes),
            PackageKind::Toolbar,
            1_600,
        ),
    )
    .unwrap()
    .0;
    let StoreResponse::Entity(imported_set_bar) = pollster::block_on(store.execute(StoreRequest::Load { id: imported_set_bar_id })).unwrap() else {
        panic!()
    };
    let HeadContent::Toolbar { definition } = imported_set_bar.entity.content else { panic!() };
    assert!(definition.tiles.iter().any(|t| t.control == ToolbarControl::BrushSet { set: own_set }));

    let mut check_editing = win.editing();
    let receipt = BrushLibraryOp::DeleteBrush { id: copy }
        .apply_editing(&mut check_editing, &Localizer::shared(UiLanguage::English))
        .unwrap();
    let patch_json = serde_json::to_value(&receipt.patch).unwrap();
    assert!(patch_json["brushes"][copy.to_string()][0].get("uid").is_none(), "{patch_json}");
    let brushes = ResolvedLibrary::of(&check_editing.tools).brushes_of(own_set).to_vec();
    let set_receipt = BrushLibraryOp::DeleteSet { set: own_set, brushes }
        .apply_editing(&mut check_editing, &Localizer::shared(UiLanguage::English))
        .unwrap();
    let set_patch_json = serde_json::to_value(&set_receipt.patch).unwrap();
    assert!(set_patch_json["sets"][set_id.to_string()][0].get("uid").is_none(), "{set_patch_json}");
}

#[test]
fn non_dispatch_spring_release_and_reset_brushes_apply_after_reload_without_swallowing_change() {
    let airbrush = DefaultBrushPreset::Airbrush as u32;
    let gpen = DefaultBrushPreset::GPen as u32;
    let store = FaultyStore::new(BrowserTestStore::new());
    let mut win = ControllerWindow::open(store.clone(), Platform::Gtk, 1_000);
    win.dispatch(UiAction::SelectBrush { id: airbrush });
    win.dispatch(UiAction::SelectBrush { id: gpen });
    assert_eq!(
        win.editing().tool_slots.choices.get(&ToolSlotId::Paint),
        Some(&ToolVariant::BrushPreset { id: airbrush })
    );

    let key = |pressed: bool| layer_ui::UiInput::Key {
        key: "b".into(),
        latin: None,
        pressed,
        repeat: false,
        modifiers: layer_ui::Modifiers::default(),
        editing: false,
        divider: None,
    };
    win.host.session.input(key(true)).unwrap();
    assert_ne!(win.host.session.state().brush.preset, gpen);
    assert_ne!(win.host.session.state().brush.preset, airbrush);
    assert_eq!(win.host.session.state().brush.tool, Tool::Brush);
    assert_eq!(
        win.editing().tool_slots.choices.get(&ToolSlotId::Paint),
        Some(&ToolVariant::BrushPreset { id: airbrush })
    );

    win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    let (dup_tx, dup_rx) = async_channel::bounded(1);
    store.faults.borrow_mut().apply_op_gate = Some(dup_rx);
    win.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    win.controller.tick(&mut win.host.session, win.now);
    assert!(win.host.session.has_queued_brush_input());

    win.host.session.input(key(false)).unwrap();
    let next_change = win
        .host
        .session
        .dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::Section { section: layer_ui::BrushSettingsSection::Stroke },
        })
        .unwrap();
    assert_ne!(next_change.regions, 0);

    dup_tx.try_send(()).unwrap();
    win.pump();
    win.flush_save();

    let copy = win.editing().preset;
    assert!(win.editing().tools.has_own_brush(copy));
    assert_eq!(
        win.editing().tool_slots.choices.get(&ToolSlotId::Paint),
        Some(&ToolVariant::BrushPreset { id: copy })
    );
    let persisted: layer_ui::EditingState = serde_json::from_str(&store.inner.raw_editing_json().unwrap()).unwrap();
    assert_eq!(
        persisted.tool_slots.choices.get(&ToolSlotId::Paint),
        Some(&ToolVariant::BrushPreset { id: copy })
    );

    let after_reload = win.host.session.dispatch(UiAction::SetColor { rgba: [0.15, 0.35, 0.55, 1.0] }).unwrap();
    assert_ne!(after_reload.regions, 0);

    win.dispatch(UiAction::SelectBrush { id: airbrush });
    win.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.24 });
    win.flush_save();

    let (dup2_tx, dup2_rx) = async_channel::bounded(1);
    store.faults.borrow_mut().apply_op_gate = Some(dup2_rx);
    win.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    win.controller.tick(&mut win.host.session, win.now);
    win.dispatch_without_pump(UiAction::SetToolSetting { id: "hardness".into(), value: 0.72 });
    win.host.session.reset_brushes().unwrap();

    let after_reset_defer = win.host.session.dispatch(UiAction::SetColor { rgba: [0.45, 0.25, 0.15, 1.0] }).unwrap();
    assert_ne!(after_reset_defer.regions, 0);

    dup2_tx.try_send(()).unwrap();
    win.pump();
    win.flush_save();
    assert!(win.editing().tools.overrides.is_empty());
    let after_reset: layer_ui::EditingState = serde_json::from_str(&store.inner.raw_editing_json().unwrap()).unwrap();
    assert!(after_reset.tools.overrides.is_empty());

    win.dispatch(UiAction::SelectBrush { id: airbrush });
    win.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.33 });
    win.flush_save();
    let (dup3_tx, dup3_rx) = async_channel::bounded(1);
    store.faults.borrow_mut().apply_op_gate = Some(dup3_rx);
    win.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    assert!(win.host.session.has_queued_brush_input());
    win.controller
        .input(
            &mut win.host.session,
            WorkspaceInput::Form { action: ManagerAction::ResetBrushes },
            win.now + 10,
        )
        .unwrap();
    let prompt = win.controller.view.prompt_id;
    win.controller
        .input(
            &mut win.host.session,
            WorkspaceInput::Submit { prompt, name: String::new(), description: None, choice: None },
            win.now + 20,
        )
        .unwrap();
    dup3_tx.try_send(()).unwrap();
    win.pump();
    win.flush_save();
    assert!(win.editing().tools.has_own_brush(win.editing().preset));
    assert!(win.editing().tools.overrides.is_empty());
    let after_controller_reset: layer_ui::EditingState = serde_json::from_str(&store.inner.raw_editing_json().unwrap()).unwrap();
    assert!(after_controller_reset.tools.overrides.is_empty());

    win.dispatch(UiAction::SelectBrush { id: airbrush });
    win.dispatch(UiAction::SelectBrush { id: gpen });
    win.host.session.input(key(true)).unwrap();
    let (dup4_tx, dup4_rx) = async_channel::bounded(1);
    store.faults.borrow_mut().apply_op_gate = Some(dup4_rx);
    win.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    win.controller.tick(&mut win.host.session, win.now + 40);
    win.host.session.input(layer_ui::UiInput::Blur).unwrap();
    let after_blur_defer = win.host.session.dispatch(UiAction::SetColor { rgba: [0.25, 0.55, 0.35, 1.0] }).unwrap();
    assert_ne!(after_blur_defer.regions, 0);
    dup4_tx.try_send(()).unwrap();
    win.pump();
    let blur_copy = win.editing().preset;
    assert_eq!(
        win.editing().tool_slots.choices.get(&ToolSlotId::Paint),
        Some(&ToolVariant::BrushPreset { id: blur_copy })
    );
}

#[test]
fn lookup_completion_succeeds_while_brush_op_is_pending() {
    let airbrush = DefaultBrushPreset::Airbrush as u32;
    let store = FaultyStore::new(BrowserTestStore::new());
    let mut win = ControllerWindow::open(store.clone(), Platform::Gtk, 1_000);
    win.dispatch(UiAction::SelectBrush { id: airbrush });
    win.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    win.dispatch(UiAction::Effect {
        action: layer_ui::EffectAction::Insert { effect: "color_lookup".into() },
    });
    let layer = win.host.session.state().layer_properties.layer.unwrap();
    let epoch = win.host.session.state().layer_properties.epoch;
    win.dispatch(UiAction::Effect {
        action: layer_ui::EffectAction::ImportLookup { layer, epoch },
    });
    let request = win
        .host
        .session
        .state()
        .requests
        .iter()
        .find_map(|r| {
            matches!(
                &r.kind,
                layer_ui::HostRequestKind::Document { request: layer_ui::DocumentRequest::ImportLookup { .. } }
            )
            .then_some(r.id)
        })
        .unwrap();

    let (op_tx, op_rx) = async_channel::bounded(1);
    store.faults.borrow_mut().apply_op_gate = Some(op_rx);
    win.dispatch_without_pump(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    win.controller.tick(&mut win.host.session, win.now + 10);
    assert!(win.host.session.has_queued_brush_input());

    let lut = std::sync::Arc::new(
        layer_core::Lut3d::from_samples(
            2,
            [[0.0; 3], [1.0; 3]],
            "Pending Op LUT".into(),
            vec![[0.35; 3]; 8].into(),
        )
        .unwrap(),
    );
    assert!(win.host.session.apply_lookup(request, lut.clone()).unwrap());
    win.host.session.complete_document_request(request, Ok(true)).unwrap();
    assert_eq!(
        win.host.session.state().layer_properties.resource_name.as_deref(),
        Some("Pending Op LUT")
    );

    op_tx.try_send(()).unwrap();
    win.pump();
    assert!(win.editing().tools.has_own_brush(win.editing().preset));
    assert_eq!(
        win.host.session.state().layer_properties.resource_name.as_deref(),
        Some("Pending Op LUT")
    );
}

#[test]
fn managed_brush_export_and_backup_restore() {
    let store = BrowserTestStore::new();
    let mut win = ControllerWindow::open(store.clone(), Platform::Gtk, 1_000);
    let loc = Localizer::shared(UiLanguage::English);

    win.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenLibrary });
    win.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } });
    let own_set = win
        .host
        .session
        .state()
        .brush_settings
        .as_ref()
        .unwrap()
        .library
        .as_ref()
        .unwrap()
        .sets
        .iter()
        .find(|s| s.own)
        .unwrap()
        .key;
    let SetKey::Own(own_set_id) = own_set else { panic!() };
    assert!(win.editing().tools.own_set_uid(own_set_id).is_none());

    win.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::RequestExport { target: layer_ui::BrushExportTarget::LibraryBackup },
    });
    assert!(win.editing().tools.own_set_uid(own_set_id).is_some(), "EnsureUids persists portable UIDs before export request");
    assert!(win.host.session.state().requests.iter().any(|r| matches!(
        &r.kind,
        layer_ui::HostRequestKind::BrushLibrary {
            request: layer_ui::BrushLibraryHostRequest::Export { target: layer_ui::BrushExportTarget::LibraryBackup }
        }
    )));

    let backup = win.editing().tools.capture_brush_pack(&layer_ui::BrushExportTarget::LibraryBackup, &loc).unwrap();
    win.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::CommitRestoreBackup {
            pack: Box::new(backup),
            mode: layer_ui::RestoreBackupMode::Replace,
            skipped: Vec::new(),
        },
    });
    assert!(ResolvedLibrary::of(&win.editing().tools).all_sets().contains(&own_set));
}

#[test]
fn sqlite_store_reader_loads_beta_brush_library_without_modifying_bytes() {
    let store = SqliteTestStore::new("beta-brushes-read-only");
    let gpen = DefaultBrushPreset::GPen as u32;
    let pencil = DefaultBrushPreset::Pencil as u32;
    let smudge = DefaultBrushPreset::Smudge as u32;
    let own_ink = layer_ui::OWN_BRUSH_FIRST;
    let own_mix = layer_ui::OWN_BRUSH_FIRST + 1;
    let next_brush = layer_ui::OWN_BRUSH_FIRST + 10;
    let next_set = 10u32;
    let beta_json = serde_json::json!({
        "version": 1,
        "tools": {
            "tools": { "pen": own_ink, "blend": own_mix },
            "groups": { "pen": own_ink, "blend": own_mix },
            "drawing": own_ink,
            "sculpt": own_mix,
            "overrides": {},
            "brushes": {
                own_ink.to_string(): { "base": gpen, "name": "Beta Ink", "settings": {}, "generation": 1 },
                own_mix.to_string(): { "base": smudge, "name": "Beta Smudge", "settings": {}, "generation": 1 }
            },
            "next_brush": next_brush,
            "sets": {
                "1": { "id": 1, "tool": "pen", "name": "Studio Inks", "generation": 1 },
                "2": { "id": 2, "tool": "blend", "name": "Studio Mixers", "generation": 1 }
            },
            "next_set": next_set,
            "members": { "own:1": [own_ink, gpen], "own:2": [own_mix] },
            "pins": [own_ink, pencil],
            "recent": [own_ink, pencil, own_mix],
            "remembered_sets": { "own:1": own_ink, "own:2": own_mix },
            "hidden_sets": ["builtin:pastel"],
            "hidden_brushes": [gpen],
            "preview_size": "large",
            "layouts": { "pen": ["own:1", "builtin:pen"], "eraser": ["builtin:eraser"] },
            "family_layouts": {
                "drawing": ["own:1", "builtin:oil", "builtin:pen", "builtin:pencil", "builtin:pastel", "builtin:paint", "builtin:watercolor", "builtin:airbrush"],
                "sculpt": ["own:2", "builtin:liquify", "builtin:blend", "builtin:wet_paint", "builtin:effects", "builtin:retouch"]
            }
        }
    }).to_string();
    store.set_raw_editing_json(&beta_json);
    let before = store.raw_editing_json().unwrap();

    let StoreResponse::Editing { state: Some(editing), .. } = pollster::block_on(
        store.execute(StoreRequest::Editing { language: UiLanguage::English }),
    ).unwrap() else { panic!("expected editing state") };
    assert_eq!(store.raw_editing_json().as_deref(), Some(before.as_str()));

    let StoreResponse::Tools { tools, .. } = pollster::block_on(
        store.execute(StoreRequest::Tools { language: UiLanguage::English }),
    ).unwrap() else { panic!("expected tools state") };
    assert_eq!(store.raw_editing_json().as_deref(), Some(before.as_str()));
    assert_eq!(editing.tools, *tools);

    let loc = Localizer::shared(UiLanguage::English);
    let resolved = ResolvedLibrary::of(&tools);
    assert_eq!(resolved.sets_of_family(layer_ui::BrushSetFamily::Drawing)[0], SetKey::Own(1));
    assert_eq!(resolved.sets_of_family(layer_ui::BrushSetFamily::Drawing)[1], SetKey::Builtin(layer_ui::ToolGroup::Oil));
    assert_eq!(resolved.sets_of_family(layer_ui::BrushSetFamily::Sculpt)[0], SetKey::Own(2));
    assert_eq!(resolved.brushes_of(SetKey::Own(1)), &[own_ink, gpen]);
    assert_eq!(tools.tool(Tool::Pen), own_ink);
    assert_eq!(tools.tool(Tool::Blend), own_mix);

    let mut mutable = (*tools).clone();
    assert!(mutable.duplicate(gpen, &loc).unwrap() >= next_brush);
    assert_eq!(mutable.new_set(Tool::Brush, layer_ui::LibraryKey::Main, &loc).unwrap(), SetKey::Own(next_set));
    assert_eq!(store.raw_editing_json().as_deref(), Some(before.as_str()));
}

#[test]
fn two_windows_on_one_store_reconcile_remembered_eraser_across_sketch_paint_photo_sketch() {
    let eraser = DefaultBrushPreset::Eraser as u32;
    let soft = DefaultBrushPreset::SoftEraser as u32;
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let painter = model::DEFAULT_WORKSPACES[0].0;
    let illustrator = model::DEFAULT_WORKSPACES[1].0;
    let photographer = model::DEFAULT_WORKSPACES[2].0;

    let store = SqliteTestStore::new("eraser-two-windows-switch");
    let mut b = ControllerWindow::open(store.clone(), Platform::Gtk, 1_000);
    let mut a = ControllerWindow::open(store.clone(), Platform::Gtk, 2_000);
    b.host.resize(1280, 800, 1.0);
    a.host.resize(1280, 800, 1.0);
    assert_eq!(b.controller.manager.active_id().as_deref(), Some(illustrator));
    assert_eq!(a.controller.manager.active_id().as_deref(), Some(painter));

    let switch = |w: &mut ControllerWindow<SqliteTestStore>, id: &str| {
        let _ = w.controller.input(&mut w.host.session, WorkspaceInput::Switch { id: id.into() }, w.now).unwrap();
        w.pump();
        assert_eq!(w.controller.manager.active_id().as_deref(), Some(id));
    };
    let focus = |w: &mut ControllerWindow<SqliteTestStore>| {
        let _ = w.controller.input(&mut w.host.session, WorkspaceInput::Focus, w.now).unwrap();
        for _ in 0..300 {
            w.controller.tick(&mut w.host.session, w.now);
            if !w.controller.view.switcher_busy && w.controller.idle() {
                break;
            }
            let _ = w.wake_rx.recv_timeout(std::time::Duration::from_millis(5));
        }
        w.pump();
    };

    a.dispatch(UiAction::SelectEraserBrush { id: charcoal });
    a.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 96.0 });
    a.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.42 });
    a.flush_save();

    focus(&mut b);
    assert_eq!(b.host.session.state().brush.preset, eraser);
    assert_eq!(b.host.session.state().brush.tool, Tool::Eraser);
    assert_eq!(serde_json::to_value(&b.editing().tools).unwrap()["eraser"], serde_json::json!(charcoal));

    switch(&mut a, photographer);
    assert_eq!(a.host.session.state().brush.preset, eraser);
    assert_eq!(a.host.session.state().brush.tool, Tool::Eraser);
    a.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 180.0 });
    a.flush_save();

    switch(&mut b, painter);
    assert_eq!(b.host.session.state().brush.preset, charcoal);
    assert_eq!(b.host.session.state().brush.tool, Tool::Eraser);
    assert!((b.host.session.state().brush.diameter - 96.0).abs() < 1e-3);
    assert!((b.host.session.engine().configured_brush().flow - 0.42).abs() < 1e-3);

    switch(&mut b, illustrator);
    assert_eq!(b.host.session.state().brush.preset, eraser);
    assert_eq!(b.host.session.state().brush.tool, Tool::Eraser);

    switch(&mut a, painter);
    assert_eq!(a.host.session.state().brush.preset, charcoal);
    assert_eq!(a.host.session.state().brush.tool, Tool::Eraser);
    assert!((a.host.session.state().brush.diameter - 96.0).abs() < 1e-3);
    assert!((a.host.session.engine().configured_brush().flow - 0.42).abs() < 1e-3);

    b.dispatch(UiAction::SelectBrush { id: soft });
    b.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 72.0 });
    b.flush_save();

    switch(&mut a, photographer);
    switch(&mut b, painter);
    assert_eq!(b.host.session.state().brush.preset, soft);
    assert_eq!(b.host.session.state().brush.tool, Tool::Eraser);
    assert!((b.host.session.state().brush.diameter - 72.0).abs() < 1e-3);
}

#[test]
fn delete_own_brush_undo_restores_drawing_and_erasing_working_values_across_store_reload() {
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let painter = model::DEFAULT_WORKSPACES[0].0;

    let store = SqliteTestStore::new("delete-undo-working-values-reload");
    let mut w = ControllerWindow::open(store.clone(), Platform::Gtk, 1_000);
    let _ = w.controller.input(&mut w.host.session, WorkspaceInput::Switch { id: painter.into() }, w.now).unwrap();
    w.pump();

    w.dispatch(UiAction::SelectBrush { id: charcoal });
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let copy = w.host.session.state().brush.preset;
    w.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 72.0 });
    w.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.42 });

    w.dispatch(UiAction::SelectEraserBrush { id: copy });
    w.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 88.0 });
    w.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.35 });

    w.dispatch(UiAction::SelectBrush { id: copy });
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Delete });
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    assert_eq!(w.host.session.state().brush.preset, copy);
    assert_eq!(w.host.session.state().brush.tool, Tool::Pencil);
    assert!((w.host.session.state().brush.diameter - 72.0).abs() < 1e-3);
    assert!((w.host.session.engine().configured_brush().flow - 0.42).abs() < 1e-3);

    w.dispatch(UiAction::SelectEraserBrush { id: copy });
    assert!((w.host.session.state().brush.diameter - 88.0).abs() < 1e-3);
    assert!((w.host.session.engine().configured_brush().flow - 0.35).abs() < 1e-3);

    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Delete });
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    assert_eq!(w.host.session.state().brush.preset, copy);
    assert_eq!(w.host.session.state().brush.tool, Tool::Eraser);
    assert!((w.host.session.state().brush.diameter - 88.0).abs() < 1e-3);
    assert!((w.host.session.engine().configured_brush().flow - 0.35).abs() < 1e-3);

    w.flush_save();
    let _ = w.controller.input(&mut w.host.session, WorkspaceInput::Close, w.now).unwrap();
    w.pump();
    drop(w);

    let mut reopened = ControllerWindow::open(store, Platform::Gtk, 3_000);
    assert_eq!(reopened.controller.manager.active_id().as_deref(), Some(painter));
    assert_eq!(reopened.host.session.state().brush.preset, copy);
    assert_eq!(reopened.host.session.state().brush.tool, Tool::Eraser);
    assert!((reopened.host.session.state().brush.diameter - 88.0).abs() < 1e-3);
    assert!((reopened.host.session.engine().configured_brush().flow - 0.35).abs() < 1e-3);

    reopened.dispatch(UiAction::SelectBrush { id: copy });
    assert_eq!(reopened.host.session.state().brush.tool, Tool::Pencil);
    assert!((reopened.host.session.state().brush.diameter - 72.0).abs() < 1e-3);
    assert!((reopened.host.session.engine().configured_brush().flow - 0.42).abs() < 1e-3);
}

fn run_hand_pairs_and_beta_second_tips_store<S: RawStoreInspect>(store: S, platform: Platform) {
    let fixtures: [(&str, &str); 4] = [
        ("ink", include_str!("../../layer-engine/tests/fixtures/ink.json")),
        ("pastel", include_str!("../../layer-engine/tests/fixtures/pastel.json")),
        ("dual-complete", include_str!("../../layer-engine/tests/fixtures/dual-complete.json")),
        ("two-colors-and-second", include_str!("../../layer-engine/tests/fixtures/two-colors-and-second.json")),
    ];
    let mut raw: serde_json::Value = serde_json::to_value(layer_ui::EditingState::default()).unwrap();
    let mut expected = Vec::new();
    for (idx, (name, text)) in fixtures.into_iter().enumerate() {
        let recipe = match layer_core::recipe::read(text.as_bytes()) {
            layer_core::recipe::Reading::Recipe(r) => *r,
            other => panic!("{name}: {other:?}"),
        };
        let compiled = layer_core::recipe::compile(&recipe, &layer_ui::brush_recipes::picture_asset).unwrap().brush;
        let id = layer_ui::OWN_BRUSH_FIRST + idx as u32;
        let saved_recipe = layer_core::recipe::SavedRecipe::try_from(&recipe).unwrap();
        raw["tools"]["brushes"][id.to_string()] = serde_json::json!({
            "base": DefaultBrushPreset::Paintbrush as u32,
            "name": recipe.name,
            "recipe": saved_recipe,
        });
        expected.push((id, name, compiled));
    }
    store.set_raw_editing_json(&raw.to_string());

    let mut win = ControllerWindow::open(store.clone(), platform, 2_000);
    for (id, name, compiled) in &expected {
        win.dispatch(UiAction::SelectBrush { id: *id });
        let live = win.host.session.engine().configured_brush();
        assert_eq!(live.second_brush, compiled.second_brush, "{name} base size second_brush");
        assert_eq!(live.second_color, compiled.second_color, "{name} base size second_color");
        assert_eq!(live.diameter, compiled.diameter, "{name} base size diameter");
        let doubled = compiled.diameter * 2.0;
        win.dispatch(UiAction::SetToolSetting { id: "size".into(), value: doubled });
        let grown = win.host.session.engine().configured_brush();
        assert_eq!(
            grown.second_brush.as_ref().unwrap().resolved_diameter(grown.resolved_diameter()),
            compiled.second_brush.as_ref().unwrap().resolved_diameter(doubled),
            "{name} 2x second diameter",
        );
    }
    win.flush_save();
    pollster::block_on(win.controller.manager.close()).unwrap();
    drop(win);

    let mut reopened = ControllerWindow::open(store.clone(), platform, 3_000);
    for (id, name, compiled) in &expected {
        reopened.dispatch(UiAction::SelectBrush { id: *id });
        let grown = reopened.host.session.engine().configured_brush();
        let doubled = compiled.diameter * 2.0;
        assert_eq!(grown.diameter, doubled, "{name} reopened 2x diameter");
        assert_eq!(grown.second_brush, compiled.second_brush, "{name} reopened second_brush");
        assert_eq!(grown.second_color, compiled.second_color, "{name} reopened second_color");
    }
    pollster::block_on(reopened.controller.manager.close()).unwrap();
    drop(reopened);

    let beta_json = include_str!("../../layer-host/tests/compat/1.2.0-beta/library.json");
    store.set_raw_editing_json(beta_json);
    let mut beta_a = ControllerWindow::open(store.clone(), platform, 4_000);
    let beta_ids = [16777232u32, 16777233, 16777234, 16777235, 16777236, 16777237, 16777238, 4];
    let first_pass: Vec<_> = beta_ids.iter().map(|&id| {
        beta_a.dispatch(UiAction::SelectBrush { id });
        let b = beta_a.host.session.engine().configured_brush();
        (id, b.second_brush.clone(), b.second_color.clone())
    }).collect();
    beta_a.flush_save();
    pollster::block_on(beta_a.controller.manager.close()).unwrap();
    drop(beta_a);

    let mut beta_b = ControllerWindow::open(store, platform, 5_000);
    for (id, sb, sc) in first_pass {
        beta_b.dispatch(UiAction::SelectBrush { id });
        let b = beta_b.host.session.engine().configured_brush();
        assert_eq!(b.second_brush, sb, "beta brush {id} second_brush after store save/reopen");
        assert_eq!(b.second_color, sc, "beta brush {id} second_color after store save/reopen");
    }
}

#[test]
fn hand_pairs_and_beta_second_tips_survive_sqlite_and_browser_stores() {
    run_hand_pairs_and_beta_second_tips_store(SqliteTestStore::new("hand-pairs-and-beta"), Platform::Gtk);
    run_hand_pairs_and_beta_second_tips_store(BrowserTestStore::new(), Platform::Web);
}

fn run_colored_tips_and_strips_store<S: RawStoreInspect>(store: S, platform: Platform) {
    use layer_core::{GrainPlacement, PictureColor, tip_masks::PictureKind};
    use layer_ui::{SavedBrushTexture, SavedBrushTip};

    let tip_a_id = "33".repeat(32);
    let tip_b_id = "44".repeat(32);
    let strip_id = "55".repeat(32);
    let tip_a = layer_core::tip_masks::tip_asset_id(&tip_a_id);
    let tip_b = layer_core::tip_masks::tip_asset_id(&tip_b_id);
    let strip = layer_core::paper::paper_asset_id(&strip_id);
    let pb = DefaultBrushPreset::Paintbrush as u32;
    let own = layer_ui::OWN_BRUSH_FIRST;
    let recipe = serde_json::json!({
        "format": "capy.brush", "version": 2, "id": "6".repeat(32), "name": "Colored", "tool": "brush",
        "parts": [{
            "id": "main", "engine": "stamp", "settings": {},
            "tip": {
                "shape": "images", "order": "repeat",
                "images": [
                    {"id": "slot-1", "image": tip_a_id, "color": "picture"},
                    {"id": "slot-2", "image": tip_b_id, "color": "second_color"},
                ],
            },
        }],
    }).to_string();

    let mut raw: serde_json::Value = serde_json::to_value(layer_ui::EditingState::default()).unwrap();
    raw["tools"]["brushes"][own.to_string()] = serde_json::json!({
        "base": pb, "name": "Colored", "recipe": recipe,
    });
    raw["tools"]["textures"][pb.to_string()] = serde_json::json!({
        "kind": "image", "asset": strip, "color": "second_color",
    });
    raw["tools"]["overrides"][pb.to_string()] = serde_json::json!({
        "grain_placement": GrainPlacement::FollowsStroke as u8 as f32,
    });
    store.set_raw_editing_json(&raw.to_string());

    let pixels: std::sync::Arc<[u8]> = vec![200u8; 16 * 16].into();
    let two_inks: std::sync::Arc<[u8]> = [200u8, 255].repeat(16 * 16).into();
    let mut win = ControllerWindow::open(store.clone(), platform, 2_000);
    win.host.session.tip_loaded(&tip_a_id, 16, 16, pixels.clone()).unwrap();
    win.host.session.tip_loaded(&tip_b_id, 16, 16, pixels.clone()).unwrap();
    win.host.session.texture_picture_loaded(&strip_id, PictureKind::GrayAlpha, 16, 16, two_inks.clone()).unwrap();
    win.dispatch(UiAction::SelectBrush { id: own });
    let own_brush = win.host.session.engine().configured_brush();
    assert_eq!(own_brush.tip_colors.as_ref(), &[Some(PictureColor::Picture), Some(PictureColor::SecondColor)]);
    win.dispatch(UiAction::SelectBrush { id: pb });
    assert_eq!(win.host.session.engine().configured_brush().active_ribbon_color(), Some(PictureColor::SecondColor));
    win.flush_save();
    pollster::block_on(win.controller.manager.close()).unwrap();
    drop(win);

    let mut reopened = ControllerWindow::open(store.clone(), platform, 3_000);
    let saved_own = reopened.host.session.editing_state().tools.brush(own).unwrap();
    assert_eq!(saved_own.tip_colors.as_ref(), &[Some(PictureColor::Picture), Some(PictureColor::SecondColor)]);
    assert_eq!(saved_own.tip_ids.iter().map(AsRef::as_ref).collect::<Vec<_>>(), ["slot-1", "slot-2"]);
    assert_eq!(saved_own.tip.assets().iter().map(|a| a.0.as_ref()).collect::<Vec<_>>(), [tip_a.as_str(), tip_b.as_str()]);
    reopened.host.session.tip_loaded(&tip_a_id, 16, 16, pixels.clone()).unwrap();
    reopened.host.session.tip_loaded(&tip_b_id, 16, 16, pixels).unwrap();
    reopened.host.session.texture_picture_loaded(&strip_id, PictureKind::GrayAlpha, 16, 16, two_inks).unwrap();
    reopened.dispatch(UiAction::SelectBrush { id: own });
    assert_eq!(reopened.host.session.engine().configured_brush().tip_colors.as_ref(), &[Some(PictureColor::Picture), Some(PictureColor::SecondColor)]);
    reopened.dispatch(UiAction::SelectBrush { id: pb });
    assert_eq!(reopened.host.session.engine().configured_brush().active_ribbon_color(), Some(PictureColor::SecondColor));
    pollster::block_on(reopened.controller.manager.close()).unwrap();
    drop(reopened);

    let mut bad_raw: serde_json::Value = serde_json::to_value(layer_ui::EditingState::default()).unwrap();
    bad_raw["tools"]["tips"][pb.to_string()] = serde_json::json!({"kind": "image", "asset": tip_a, "color": "unknown_kind"});
    bad_raw["tools"]["textures"][pb.to_string()] = serde_json::json!({"kind": "image", "asset": strip, "color": "unknown_kind"});
    let bad_text = bad_raw.to_string();
    store.set_raw_editing_json(&bad_text);

    let bad_win = ControllerWindow::open(store.clone(), platform, 4_000);
    let restored_tools = bad_win.host.session.editing_state().tools;
    assert_eq!(restored_tools.tips.get(&pb), Some(&SavedBrushTip::image(tip_a)));
    assert_eq!(restored_tools.textures.get(&pb), Some(&SavedBrushTexture::image(strip)));
    assert_eq!(store.raw_editing_json().as_deref(), Some(bad_text.as_str()));
    pollster::block_on(bad_win.controller.manager.close()).unwrap();
}

#[test]
fn colored_tips_and_strips_survive_sqlite_and_browser_stores_and_bad_color_never_writes() {
    run_colored_tips_and_strips_store(SqliteTestStore::new("colored-tips-and-strips"), Platform::Gtk);
    run_colored_tips_and_strips_store(BrowserTestStore::new(), Platform::Web);
}

fn run_mix_as_one_store<S: RawStoreInspect>(store: S, platform: Platform) {
    let pb = DefaultBrushPreset::Paintbrush as u32;
    let own = layer_ui::OWN_BRUSH_FIRST;
    let recipe = serde_json::json!({
        "format": "capy.brush", "version": 2, "id": "7".repeat(32), "name": "Whole Mix", "tool": "brush",
        "parts": [{
            "id": "main", "engine": "stamp",
            "settings": {"mix_as_one": true, "charge": 0, "dilution": 0.5, "pull": 0.6666667, "color_mixing": "classic", "size": 30},
            "tip": {"shape": "round"},
        }],
    }).to_string();
    let mut raw: serde_json::Value = serde_json::to_value(layer_ui::EditingState::default()).unwrap();
    raw["tools"]["brushes"][own.to_string()] = serde_json::json!({ "base": pb, "name": "Whole Mix", "recipe": recipe });
    store.set_raw_editing_json(&raw.to_string());

    let mut win = ControllerWindow::open(store.clone(), platform, 2_000);
    win.dispatch(UiAction::SelectBrush { id: own });
    let live = win.host.session.engine().configured_brush();
    assert!(live.wet_mix.mix_as_one);
    assert_eq!((live.wet_mix.charge, live.wet_mix.dilution, live.diameter), (0.0, 0.5, 30.0));
    win.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 64.0 });
    win.flush_save();
    pollster::block_on(win.controller.manager.close()).unwrap();
    drop(win);

    let mut reopened = ControllerWindow::open(store.clone(), platform, 3_000);
    reopened.dispatch(UiAction::SelectBrush { id: own });
    let after = reopened.host.session.engine().configured_brush();
    assert!(after.wet_mix.mix_as_one);
    assert_eq!((after.wet_mix.charge, after.wet_mix.dilution, after.diameter), (0.0, 0.5, 64.0));
    pollster::block_on(reopened.controller.manager.close()).unwrap();
}

#[test]
fn mix_as_one_brush_survives_sqlite_and_browser_stores() {
    run_mix_as_one_store(SqliteTestStore::new("mix-as-one-store"), Platform::Gtk);
    run_mix_as_one_store(BrowserTestStore::new(), Platform::Web);
}

fn run_delete_of_a_set_another_window_filled<S: RawStoreInspect>(store: S, platform: Platform) {
    let mut a = ControllerWindow::open(store.clone(), platform, 1_000);
    a.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenLibrary });
    a.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } });
    let set = *ResolvedLibrary::of(&a.editing().tools).all_sets().iter().find(|set| set.is_own()).unwrap();
    let mut b = ControllerWindow::open(store.clone(), platform, 2_000);
    b.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open });
    b.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    let copy = b.editing().preset;
    b.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::MoveBrushes { ids: [copy].into(), destination: set, index: None } });

    let delete = |win: &ControllerWindow<S>| {
        let menu = win.host.session.brush_library_set_menu(set).unwrap();
        menu.sections.last().unwrap()[0].action.clone().unwrap()
    };
    let unseen = delete(&a);
    a.dispatch(unseen);
    assert!(a.host.session.state().notice.is_some());
    for win in [&a, &b] {
        assert!(win.editing().tools.has_own_brush(copy));
        assert_eq!(ResolvedLibrary::of(&win.editing().tools).brushes_of(set), [copy], "both windows show the brush in its set");
    }

    let seen = delete(&a);
    a.dispatch(seen);
    assert!(!a.editing().tools.has_own_brush(copy));
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    assert_eq!(ResolvedLibrary::of(&a.editing().tools).brushes_of(set), [copy]);
}

#[test]
fn a_set_another_window_filled_is_not_deleted_unseen_on_sqlite_and_browser() {
    run_delete_of_a_set_another_window_filled(SqliteTestStore::new("delete-unseen-brushes"), Platform::Gtk);
    run_delete_of_a_set_another_window_filled(BrowserTestStore::new(), Platform::Web);
}

fn run_brush_libraries_suite<S: RawStoreInspect>(store: S, platform: Platform) {
    let library_of = |window: &ControllerWindow<S>, set| ResolvedLibrary::of(&window.editing().tools).library_of(set);
    let library_action = |action| UiAction::BrushLibrary { action };
    let catch_up = |window: &mut ControllerWindow<S>| {
        pollster::block_on(window.controller.manager.reload_tools()).unwrap();
        window.pump();
    };
    let mut a = ControllerWindow::open(store.clone(), platform, 1_000);
    let mut b = ControllerWindow::open(store.clone(), platform, 2_000);
    for window in [&mut a, &mut b] { window.dispatch(library_action(BrushLibraryAction::OpenLibrary)); }
    a.dispatch(library_action(BrushLibraryAction::NewSet { tool: Tool::Pen }));
    let set = *ResolvedLibrary::of(&a.editing().tools).all_sets().iter().find(|set| set.is_own()).unwrap();
    let before = a.editing().tools;

    a.dispatch(library_action(BrushLibraryAction::NewLibrary { sets: vec![set] }));
    let coast = library_of(&a, set);
    assert!(!coast.is_main());
    a.dispatch(library_action(BrushLibraryAction::RenameLibrary { library: coast, name: "Coast".into() }));
    a.dispatch(library_action(BrushLibraryAction::FoldLibrary { library: coast, folded: true }));
    a.flush_save();
    catch_up(&mut b);
    assert_eq!(library_of(&b, set), coast);
    let reopened = ControllerWindow::open(store.clone(), platform, 3_000);
    let resolved = ResolvedLibrary::of(&reopened.editing().tools);
    assert_eq!((resolved.library_label(&reopened.editing().tools, coast, &Localizer::shared(UiLanguage::English)).as_ref(), resolved.folded_libraries.contains(&coast)), ("Coast", true));

    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    a.flush_save();
    assert_eq!(library_of(&a, set), layer_ui::LibraryKey::Main);
    assert_eq!(ResolvedLibrary::of(&a.editing().tools), ResolvedLibrary::of(&before), "creation, move and name are one step");
    let saved: serde_json::Value = serde_json::from_str(&store.raw_editing_json().unwrap()).unwrap();
    for key in ["libraries", "library_order", "set_libraries", "main_library_name"] { assert!(saved["tools"].get(key).is_none(), "{key}: {}", saved["tools"]); }
    a.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo });
    assert_eq!(library_of(&a, set), coast);

    catch_up(&mut b);
    let brushes = ResolvedLibrary::of(&b.editing().tools).brushes_of(set).into();
    b.dispatch(library_action(BrushLibraryAction::DeleteLibrary { library: coast, sets: vec![set], brushes }));
    a.dispatch(library_action(BrushLibraryAction::MoveSets { sets: vec![SetKey::Builtin(layer_ui::ToolGroup::Pen)], library: coast, before: None }));
    assert!(!ResolvedLibrary::of(&a.editing().tools).has_library(coast) && a.host.session.state().notice.is_some());
    b.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo });
    catch_up(&mut a);
    assert_eq!((library_of(&a, set), library_of(&b, set)), (coast, coast));
}

#[test]
fn brush_libraries_are_shared_by_windows_and_undone_in_one_step_on_sqlite_and_browser() {
    run_brush_libraries_suite(SqliteTestStore::new("brush-libraries"), Platform::Gtk);
    run_brush_libraries_suite(BrowserTestStore::new(), Platform::Web);
}
