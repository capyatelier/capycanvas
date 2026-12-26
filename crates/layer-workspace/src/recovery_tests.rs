use crate::*;
use crate::snapshots::{RetainedCopy, SnapshotEnvironment, SnapshotInfo, VersionMarker};
use layer_ui::{Localizer, Platform, UiLanguage};
use std::{cell::{Cell, RefCell}, collections::BTreeMap, path::Path, rc::Rc, sync::Arc};

const WEB_NOW: u64 = 1_900_000_000_000;
const SKETCH: &str = "builtin:workspace:painter";
const PAINT: &str = "builtin:workspace:illustrator";
const PHOTO: &str = "builtin:workspace:photographer";
const RELEASE_1_0_12: &str = include_str!("../tests/fixtures/web-store-1.0.12.json");
const RELEASE_1_0_15: &str = include_str!("../tests/fixtures/web-store-1.0.15.json");

#[derive(Default)]
struct Records {
    records: RefCell<BTreeMap<String, String>>,
    marker: RefCell<Option<VersionMarker>>,
    checked: Cell<bool>,
    unavailable: Cell<bool>,
}
impl Records {
    fn new(database: &str, copies: &[(&str, &str)]) -> Rc<Self> {
        let records = Rc::new(Self::default());
        records.records.borrow_mut().insert("database".into(), database.into());
        if !copies.is_empty() {
            *records.marker.borrow_mut() = Some(VersionMarker {
                version: snapshots::VERSION.into(),
                unreadable_identity: None,
                copies: copies.iter().map(|(id, text)| {
                    records.records.borrow_mut().insert((*id).into(), (*text).into());
                    SnapshotInfo { id: (*id).into(), bytes: text.len() as u64 }
                }).collect(),
            });
        }
        records
    }
    fn json(&self, id: &str) -> serde_json::Value {
        serde_json::from_str(&self.records.borrow()[id]).unwrap()
    }
}
struct WebStore(Rc<Records>);
impl WorkspaceStore for WebStore {
    async fn execute(&self, request: StoreRequest) -> Result<StoreResponse, StoreError> {
        let records = &self.0;
        if records.unavailable.get() { return Err(StoreError::new(ErrorKind::Unavailable, "IndexedDB is unavailable")); }
        let protect = !records.checked.get() || request.needs_snapshots()
            || matches!(request, StoreRequest::Reopen | StoreRequest::Adopted);
        let snapshot = records.records.borrow().get("database").cloned();
        let protection = protect.then(|| {
            let copies = records.records.borrow().iter().filter(|(id, _)| id.starts_with("snapshot:"))
                .map(|(id, snapshot)| RetainedCopy { id: id.clone(), snapshot: snapshot.clone() }).collect();
            let unreadable = records.records.borrow().get("unreadable").cloned();
            snapshots::protect(snapshot.as_deref(), SnapshotEnvironment { marker: records.marker.borrow().clone(), unreadable, copies }, &request)
        }).transpose()?;
        let (plan, restored, response) = protection.map_or((None, None, None), |protection| (Some(protection.plan), protection.restored, protection.response));
        let mut database = match restored {
            Some(database) => database,
            None => snapshot.as_deref().map(BrowserDatabase::decode).transpose()?.unwrap_or_default(),
        };
        let response = match response {
            Some(response) => response,
            None => {
                let (next, response) = database.execute_owned(request, WEB_NOW)?;
                database = next;
                response
            }
        };
        if let Some(plan) = plan {
            let mut stored = records.records.borrow_mut();
            for copy in plan.copies { stored.insert(copy.info.id, copy.snapshot); }
            for id in plan.remove { stored.remove(&id); }
            *records.marker.borrow_mut() = Some(plan.marker);
        }
        records.records.borrow_mut().insert("database".into(), database.encoded()?);
        records.checked.set(true);
        Ok(response)
    }
}

fn copy_id(version: &str) -> String {
    format!("snapshot:{}", snapshots::name(version))
}
fn reload(records: &Records) {
    records.checked.set(false);
    let stored = records.records.borrow().get("database").and_then(|text| BrowserDatabase::decode(text).ok());
    if let Some(mut database) = stored && database.release_unlocked(&[], WEB_NOW) {
        records.records.borrow_mut().insert("database".into(), database.encoded().unwrap());
    }
}
fn start_web(records: &Rc<Records>) -> (WorkspaceController<WebStore>, layer_host::NativeHost) {
    let mut host = crate::test_support::uncovered(layer_host::NativeHost::new(Platform::Web).unwrap());
    let mut controller = WorkspaceController::new_localized(WebStore(records.clone()), Platform::Web, WEB_NOW, Localizer::shared(UiLanguage::English), Arc::new(|| {}));
    settle(&mut controller, &mut host, WEB_NOW, |c| c.view.ready && !c.view.busy);
    (controller, host)
}
fn settle<S: WorkspaceStore + 'static>(controller: &mut WorkspaceController<S>, host: &mut layer_host::NativeHost, now: u64, done: impl Fn(&WorkspaceController<S>) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !done(controller) && std::time::Instant::now() < deadline {
        controller.tick(&mut host.session, now);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    for _ in 0..5 { controller.tick(&mut host.session, now); }
    assert!(done(controller), "{:?}", controller.view.error);
}
fn send<S: WorkspaceStore + 'static>(controller: &mut WorkspaceController<S>, host: &mut layer_host::NativeHost, now: u64, input: WorkspaceInput) {
    controller.input(&mut host.session, input, now).unwrap();
    settle(controller, host, now, |c| !c.view.busy && !c.view.loading);
}
fn opens<S: WorkspaceStore + 'static>(controller: &WorkspaceController<S>, id: &str) -> bool {
    pollster::block_on(controller.manager.load(id)).is_ok_and(|stored| !stored.fallback)
}
fn starting_layout(id: &str, platform: Platform) -> layer_ui::DockLayout {
    EntityHead::from(Entity::included_workspace(id, platform, 0).unwrap()).layout().unwrap().clone()
}
fn opened_layout(name: &str, layout: layer_ui::DockLayout) -> layer_ui::DockLayout {
    let mut entity = Entity::workspace(name, layer_ui::LayoutHistory::new(&layout), Default::default(), layout, 0);
    entity.upgrade(Platform::Web);
    EntityHead::from(entity).layout().unwrap().clone()
}
fn stored_layout<S: WorkspaceStore + 'static>(controller: &WorkspaceController<S>, id: &str) -> layer_ui::DockLayout {
    pollster::block_on(controller.manager.load(id)).unwrap().entity.capture().unwrap().history.layout().clone()
}
fn switch<S: WorkspaceStore + 'static>(controller: &mut WorkspaceController<S>, host: &mut layer_host::NativeHost, now: u64, id: &str) {
    send(controller, host, now, WorkspaceInput::Switch { id: id.into() });
    assert_eq!(controller.manager.active_id().as_deref(), Some(id), "{:?}", controller.view.error);
    assert!(controller.view.error.is_none() && controller.view.status.is_none() && controller.view.prompt.is_none(), "{id}: {:?}", controller.view.status);
}
fn edit_layout<S: WorkspaceStore + 'static>(controller: &WorkspaceController<S>, now: u64) {
    let mut capture = controller.manager.current().unwrap().capture().unwrap();
    let mut layout = capture.history.layout().clone();
    layout.canvas_bar = !layout.canvas_bar;
    capture.history.append(&layout, layer_ui::LayoutChange::CanvasBar);
    controller.manager.observe(capture, now);
    pollster::block_on(controller.manager.flush()).unwrap();
}
fn web_content(records: &Records, id: &str) -> serde_json::Value {
    records.json("database")["items"][id]["entity"]["content"].clone()
}

#[test]
fn unreadable_workspaces_open_with_their_starting_layout_and_nothing_is_written() {
    let mut database: serde_json::Value = serde_json::from_str(RELEASE_1_0_15).unwrap();
    database["items"][SKETCH]["entity"]["content"] = "{not json".into();
    database["items"][PAINT]["entity"]["content"]["history"]["current"] = "missing".into();
    let records = Records::new(&database.to_string(), &[]);
    let (mut controller, mut host) = start_web(&records);
    for id in [SKETCH, PAINT, PHOTO] {
        switch(&mut controller, &mut host, WEB_NOW, id);
    }
    for id in [SKETCH, PAINT] {
        assert_eq!(stored_layout(&controller, id), starting_layout(id, Platform::Web), "{id}");
        assert_eq!(web_content(&records, id), database["items"][id]["entity"]["content"], "{id}");
    }
    drop(controller);
    records.checked.set(false);
    let (mut controller, mut host) = start_web(&records);
    for id in [SKETCH, PAINT] {
        assert_eq!(web_content(&records, id), database["items"][id]["entity"]["content"], "restart and maintenance keep {id}");
    }
    switch(&mut controller, &mut host, WEB_NOW, SKETCH);
    edit_layout(&controller, WEB_NOW);
    let saved: ItemContent = serde_json::from_value(web_content(&records, SKETCH)).unwrap();
    saved.validate().unwrap();
    assert_eq!(web_content(&records, PAINT), database["items"][PAINT]["entity"]["content"]);
}

fn released_content(id: &str) -> serde_json::Value {
    serde_json::from_str::<serde_json::Value>(RELEASE_1_0_12).unwrap()["items"][id]["entity"]["content"].clone()
}
fn released_layout(id: &str) -> layer_ui::DockLayout {
    fn removed(tile: &serde_json::Value) -> bool {
        matches!(tile["control"]["kind"].as_str(), Some("opacity" | "brush_opacity_slider")) || tile["control"]["command"] == "decoration"
    }
    fn retain(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Array(items) => {
                items.retain(|item| !removed(item));
                items.iter_mut().for_each(retain);
            }
            serde_json::Value::Object(fields) => fields.values_mut().for_each(retain),
            _ => {}
        }
    }
    let mut content = released_content(id);
    retain(&mut content);
    let mut entity = Entity { id: id.into(), metadata: Metadata::new(ItemKind::Workspace, "Released", 0), content: serde_json::from_value(content).unwrap(), working: Some(Default::default()) };
    entity.upgrade(Platform::Web);
    EntityHead::from(entity).layout().unwrap().clone()
}

#[test]
fn a_released_1_0_12_store_opens_every_workspace_without_asking() {
    let records = Records::new(RELEASE_1_0_12, &[]);
    let original = records.json("database");
    let (mut controller, mut host) = start_web(&records);
    assert!(notice(&host).is_none());
    for id in [SKETCH, PAINT, PHOTO] {
        switch(&mut controller, &mut host, WEB_NOW, id);
        assert_eq!(stored_layout(&controller, id), released_layout(id), "{id} keeps every released value this build reads");
        assert_eq!(web_content(&records, id), original["items"][id]["entity"]["content"], "{id}");
    }
    assert_ne!(released_layout(SKETCH), starting_layout(SKETCH, Platform::Web));
}

#[test]
fn a_native_store_with_released_1_0_12_workspaces_keeps_their_layouts() {
    let (directory, _) = native_store(false);
    let sql = rusqlite::Connection::open(directory.join("workspaces.sqlite3")).unwrap();
    for id in [SKETCH, PAINT] {
        sql.execute("UPDATE items SET content=?2 WHERE id=?1", (id, released_content(id).to_string())).unwrap();
    }
    drop(sql);
    let (mut controller, mut host) = crate::controller_tests::start_native(&directory);
    for id in [SKETCH, PAINT] {
        switch(&mut controller, &mut host, 1000, id);
        assert_eq!(stored_layout(&controller, id), released_layout(id), "{id}");
    }
    crate::controller_tests::close_native(controller, &mut host);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn an_unreadable_custom_workspace_opens_with_its_baseline_or_the_initial_layout() {
    let mut database = BrowserDatabase::decode(RELEASE_1_0_15).unwrap();
    let baseline = layer_ui::WorkspacePreset::Photographer.layout(Platform::Web);
    let custom = Entity::workspace("Mine", layer_ui::LayoutHistory::new(&baseline), Default::default(), baseline.clone(), WEB_NOW);
    let id = custom.id.clone();
    let batch = CommitBatch::prepare(Owner::fresh(), vec![Mutation::Create { entity: custom, claim: false, name_policy: NamePolicy::Exact }]).unwrap();
    database.execute(StoreRequest::Commit { batch }, WEB_NOW).unwrap();
    let mut database: serde_json::Value = serde_json::from_str(&database.encoded().unwrap()).unwrap();
    database["items"][&id]["entity"]["content"]["history"] = "{not json".into();
    let initial = DEFAULT_WORKSPACES.iter().find(|(_, preset)| *preset == layer_ui::WorkspacePreset::initial(Platform::Web, false)).unwrap().0;
    for (broken, expected) in [(false, opened_layout("Mine", baseline)), (true, starting_layout(initial, Platform::Web))] {
        if broken { database["items"][&id]["entity"]["content"]["baseline"] = "newer".into(); }
        let records = Records::new(&database.to_string(), &[]);
        let (mut controller, mut host) = start_web(&records);
        switch(&mut controller, &mut host, WEB_NOW, &id);
        assert_eq!(controller.manager.active_name().as_deref(), Some("Mine"));
        assert_eq!(stored_layout(&controller, &id), expected, "baseline broken: {broken}");
        assert_eq!(web_content(&records, &id), database["items"][&id]["entity"]["content"]);
    }
}

#[test]
fn native_stores_open_unreadable_workspaces_with_their_starting_layout() {
    let (directory, _) = native_store(false);
    let path = directory.join("workspaces.sqlite3");
    let content = |id: &str| rusqlite::Connection::open(&path).unwrap().query_row("SELECT content FROM items WHERE id=?1", [id], |row| row.get::<_, String>(0)).unwrap();
    rusqlite::Connection::open(&path).unwrap().execute("UPDATE items SET content='{not json' WHERE id=?1", [SKETCH]).unwrap();
    for launch in 0..2 {
        let (mut controller, mut host) = crate::controller_tests::start_native(&directory);
        assert!(controller.view.ready && controller.view.error.is_none(), "{:?}", controller.view.error);
        switch(&mut controller, &mut host, 1000, SKETCH);
        assert_eq!(stored_layout(&controller, SKETCH), starting_layout(SKETCH, Platform::Gtk));
        switch(&mut controller, &mut host, 1000, PAINT);
        assert_eq!(content(SKETCH), "{not json", "launch {launch}");
        crate::controller_tests::close_native(controller, &mut host);
    }
    let (mut controller, mut host) = crate::controller_tests::start_native(&directory);
    switch(&mut controller, &mut host, 1000, SKETCH);
    edit_layout(&controller, 1000);
    assert_ne!(content(SKETCH), "{not json");
    assert!(opens(&controller, SKETCH));
    crate::controller_tests::close_native(controller, &mut host);
    std::fs::remove_dir_all(directory).unwrap();
}

fn native_store(retained: bool) -> (std::path::PathBuf, String) {
    let directory = crate::test_support::temp_dir("workspace-recovery");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("workspaces.sqlite3");
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15/workspaces.sqlite3"), &path).unwrap();
    let pristine = format!("{}.sqlite3", snapshots::name(snapshots::VERSION));
    let mut marker = VersionMarker { version: snapshots::VERSION.into(), ..Default::default() };
    if retained {
        std::fs::copy(&path, directory.join(&pristine)).unwrap();
        marker.copies.push(SnapshotInfo { id: pristine.clone(), bytes: std::fs::metadata(directory.join(&pristine)).unwrap().len() });
    }
    std::fs::write(directory.join("last-version"), serde_json::to_vec(&marker).unwrap()).unwrap();
    (directory, pristine)
}
fn notice(host: &layer_host::NativeHost) -> Option<String> {
    host.session.state().notice.as_ref().map(|notice| notice.text.clone())
}
const DAMAGED_NOTICE: &str = "Your saved workspaces were damaged. Capy Canvas started new ones.";
const RESTORED_NOTICE: &str = "Your saved workspaces were damaged. Capy Canvas restored an earlier copy.";
fn quiet_start<S: WorkspaceStore + 'static>(controller: &WorkspaceController<S>) {
    assert!(controller.view.ready && controller.view.error.is_none() && controller.view.prompt.is_none() && controller.view.status.is_none(), "{:?} {:?}", controller.view.error, controller.view.prompt);
}

#[test]
fn a_damaged_web_store_installs_its_newest_readable_copy_once() {
    let truncated = &RELEASE_1_0_15[..RELEASE_1_0_15.len() / 2];
    let earlier = copy_id("1.0.14");
    let newest = copy_id(snapshots::VERSION);
    for retained in [false, true] {
        let copies = if retained { vec![(earlier.as_str(), RELEASE_1_0_15), (newest.as_str(), truncated)] } else { Vec::new() };
        let records = Records::new(truncated, &copies);
        let (controller, host) = start_web(&records);
        quiet_start(&controller);
        assert!(!controller.manager.in_memory());
        assert_eq!(notice(&host).as_deref(), Some(if retained { RESTORED_NOTICE } else { DAMAGED_NOTICE }));
        let damaged: Vec<_> = records.records.borrow().iter().filter(|(id, _)| id.starts_with("damaged:")).map(|(_, text)| text.clone()).collect();
        assert_eq!(damaged, vec![truncated.to_string()]);
        assert!(records.records.borrow().get(&earlier).is_none(), "the installed copy is consumed");
        assert!(records.marker.borrow().as_ref().unwrap().copies.iter().all(|copy| copy.id != earlier));
        if retained {
            assert!(records.records.borrow().contains_key(&newest), "a copy that can't be read stays retained");
            for (id, _) in DEFAULT_WORKSPACES {
                assert!(opens(&controller, id), "{id}");
            }
            let editing = serde_json::from_str::<serde_json::Value>(RELEASE_1_0_15).unwrap()["editing"].as_str().unwrap().to_owned();
            assert_eq!(*controller.manager.editing().unwrap(), host.session.adopted_editing(layer_ui::EditingState::restore(&editing, &Localizer::shared(UiLanguage::English))).unwrap());
        }
        drop(controller);
        records.checked.set(false);
        let (controller, host) = start_web(&records);
        quiet_start(&controller);
        assert!(!controller.manager.in_memory());
        assert_eq!(notice(&host), None);
        assert_eq!(records.records.borrow().keys().filter(|id| id.starts_with("damaged:")).count(), 1);
    }
}

#[test]
fn a_damaged_native_store_installs_its_newest_readable_copy_once() {
    for (retained, older) in [(false, false), (true, false), (true, true)] {
        let (directory, pristine) = native_store(retained);
        let database = directory.join("workspaces.sqlite3");
        if older {
            rusqlite::Connection::open(&database).unwrap().pragma_update(None, "user_version", SCHEMA_VERSION - 1).unwrap();
        } else {
            std::fs::write(&database, b"damaged SQLite store").unwrap();
        }
        let damaged_bytes = std::fs::read(&database).unwrap();
        let expected: Option<String> = retained.then(|| rusqlite::Connection::open(directory.join(&pristine)).unwrap().query_row("SELECT json FROM editing", [], |row| row.get(0)).unwrap());
        let (mut controller, mut host) = crate::controller_tests::start_native(&directory);
        settle(&mut controller, &mut host, 1000, |c| c.view.ready && !c.view.busy);
        quiet_start(&controller);
        assert!(!controller.manager.in_memory());
        assert_eq!(notice(&host).as_deref(), Some(if retained { RESTORED_NOTICE } else { DAMAGED_NOTICE }));
        let damaged: Vec<_> = std::fs::read_dir(&directory).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with("workspaces.damaged.") && name.ends_with(".sqlite3")).collect();
        assert_eq!(damaged.len(), 1);
        assert_eq!(std::fs::read(directory.join(&damaged[0])).unwrap(), damaged_bytes);
        assert!(!directory.join(&pristine).exists(), "the installed copy is consumed");
        if retained {
            for (id, _) in DEFAULT_WORKSPACES {
                assert!(opens(&controller, id), "{id}");
            }
            let installed: String = rusqlite::Connection::open(&database).unwrap().query_row("SELECT json FROM editing", [], |row| row.get(0)).unwrap();
            assert_eq!(Some(installed), expected);
        }
        crate::controller_tests::close_native(controller, &mut host);
        let (mut controller, mut host) = crate::controller_tests::start_native(&directory);
        settle(&mut controller, &mut host, 1000, |c| c.view.ready && !c.view.busy);
        quiet_start(&controller);
        assert_eq!(notice(&host), None);
        crate::controller_tests::close_native(controller, &mut host);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[derive(Clone, Copy, Debug)]
enum Saved { Released1012, UnreadableEditingEntries, UnreadableEditing, UnreadableContent, UnreadableMetadata, InterruptedMissingItem, Truncated { copy: bool }, Newer, Unavailable }
const STARTS: [(Saved, Option<StartupNotice>); 10] = [
    (Saved::Released1012, None),
    (Saved::UnreadableEditingEntries, None),
    (Saved::UnreadableEditing, None),
    (Saved::UnreadableContent, None),
    (Saved::UnreadableMetadata, None),
    (Saved::InterruptedMissingItem, None),
    (Saved::Truncated { copy: true }, Some(StartupNotice::Restored)),
    (Saved::Truncated { copy: false }, Some(StartupNotice::Damaged)),
    (Saved::Newer, Some(StartupNotice::Newer)),
    (Saved::Unavailable, Some(StartupNotice::Unavailable)),
];
fn repeats(notice: StartupNotice) -> bool {
    match notice {
        StartupNotice::Restored | StartupNotice::Damaged => false,
        StartupNotice::Newer | StartupNotice::Unavailable => true,
    }
}
fn with_unreadable_entries(editing: &str) -> String {
    let mut editing: serde_json::Value = serde_json::from_str(editing).unwrap();
    editing["color_library"]["palettes"].as_array_mut().unwrap().push(serde_json::json!({"id": "future", "swatches": 3}));
    editing["tool_slots"]["choices"]["future_slot"] = serde_json::json!({"kind": "future"});
    editing.to_string()
}
const INTERRUPTED: &str = "interrupted-change";
fn interrupted() -> CommitBatch {
    let metadata = Entity::included_workspace(SKETCH,Platform::Gtk, 0).unwrap().metadata;
    let mut batch = CommitBatch::prepare(Owner { id: "closed-window".into(), epoch: "1".into() }, vec![Mutation::Update {
        id: "deleted-workspace".into(), generations: Default::default(), fence: 0, metadata: Some(metadata), content: None, layout: None, working: None, name_policy: NamePolicy::Unique,
    }]).unwrap();
    batch.operation_id = INTERRUPTED.into();
    batch
}
fn web_records(saved: Saved) -> Rc<Records> {
    let mut database: serde_json::Value = serde_json::from_str(RELEASE_1_0_15).unwrap();
    let workspaces = |database: &mut serde_json::Value, field: &str| for record in database["items"].as_object_mut().unwrap().values_mut() {
        if record["entity"]["metadata"]["kind"] == "workspace" { record["entity"][field] = "{not json".into(); }
    };
    let (truncated, earlier) = (&RELEASE_1_0_15[..RELEASE_1_0_15.len() / 2], copy_id("1.0.14"));
    match saved {
        Saved::Released1012 => return Records::new(RELEASE_1_0_12, &[]),
        Saved::Truncated { copy } => return Records::new(truncated, &[(earlier.as_str(), RELEASE_1_0_15)][..usize::from(copy)]),
        Saved::UnreadableEditingEntries => database["editing"] = with_unreadable_entries(database["editing"].as_str().unwrap()).into(),
        Saved::UnreadableEditing => database["editing"] = "{not json".into(),
        Saved::UnreadableContent => workspaces(&mut database, "content"),
        Saved::UnreadableMetadata => workspaces(&mut database, "metadata"),
        Saved::InterruptedMissingItem => database["pending"][INTERRUPTED] = serde_json::to_value(interrupted()).unwrap(),
        Saved::Newer => database["schema"] = (database["schema"].as_u64().unwrap() + 1).into(),
        Saved::Unavailable => {},
    };
    let records = Records::new(&database.to_string(), &[]);
    records.unavailable.set(matches!(saved, Saved::Unavailable));
    records
}
fn native_directory(saved: Saved) -> std::path::PathBuf {
    if let Saved::Unavailable = saved {
        let path = crate::test_support::temp_dir("workspace-recovery");
        std::fs::write(&path, b"not a directory").unwrap();
        return path;
    }
    let (directory, _) = native_store(matches!(saved, Saved::Truncated { copy: true }));
    let path = directory.join("workspaces.sqlite3");
    let sql = rusqlite::Connection::open(&path).unwrap();
    match saved {
        Saved::Released1012 => for id in [SKETCH, PAINT, PHOTO] {
            sql.execute("UPDATE items SET content=?2 WHERE id=?1", (id, released_content(id).to_string())).unwrap();
        },
        Saved::UnreadableEditingEntries => {
            let editing: String = sql.query_row("SELECT json FROM editing", [], |row| row.get(0)).unwrap();
            sql.execute("UPDATE editing SET json=?1", [with_unreadable_entries(&editing)]).unwrap();
        },
        Saved::UnreadableEditing => { sql.execute("UPDATE editing SET json='{not json'", []).unwrap(); },
        Saved::UnreadableContent => { sql.execute("UPDATE items SET content='{not json' WHERE kind='workspace'", []).unwrap(); },
        Saved::UnreadableMetadata => { sql.execute("UPDATE items SET metadata='{not json' WHERE kind='workspace'", []).unwrap(); },
        Saved::InterruptedMissingItem => {
            let encoded = interrupted().encoded().unwrap();
            sql.execute("INSERT INTO pending(id,hash,payload) VALUES(?1,?2,?3)", (INTERRUPTED, content_id(encoded.as_bytes()), &encoded)).unwrap();
        },
        Saved::Newer => sql.pragma_update(None, "user_version", SCHEMA_VERSION + 1).unwrap(),
        Saved::Truncated { .. } => { drop(sql); std::fs::write(&path, b"damaged SQLite store").unwrap(); },
        Saved::Unavailable => unreachable!(),
    }
    directory
}
#[derive(Debug, PartialEq)]
struct Start { notice: Option<String>, items: Vec<String>, stored: Vec<String>, offered: Vec<String> }
fn three_starts<S: WorkspaceStore + 'static>(now: u64, start: impl Fn() -> (WorkspaceController<S>, layer_host::NativeHost),
    close: impl Fn(WorkspaceController<S>, &mut layer_host::NativeHost), stored: impl Fn() -> Vec<String>) -> Vec<Start> {
    (0..3).map(|_| {
        let (mut controller, mut host) = start();
        settle(&mut controller, &mut host, now, |c| c.view.ready && !c.view.busy);
        quiet_start(&controller);
        let mut items: Vec<_> = controller.manager.items().into_iter().map(|item| item.id).collect();
        items.sort();
        let notice = notice(&host);
        let offered = pollster::block_on(controller.manager.interrupted_changes(now)).unwrap().into_iter().map(|(id, _)| id).collect();
        close(controller, &mut host);
        Start { notice, items, stored: stored(), offered }
    }).collect()
}

#[test]
fn starting_three_times_shows_no_repeating_notice() {
    for notice in [StartupNotice::Restored, StartupNotice::Damaged, StartupNotice::Newer, StartupNotice::Unavailable] {
        assert!(STARTS.iter().any(|(_, expected)| *expected == Some(notice)), "{notice:?} needs a saved-data case");
    }
    let english = Localizer::shared(UiLanguage::English);
    for (saved, expected) in STARTS {
        let records = web_records(saved);
        let web = three_starts(WEB_NOW, || { reload(&records); start_web(&records) }, |controller, _| drop(controller),
            || records.records.borrow().keys().cloned().collect());
        let directory = native_directory(saved);
        let native = three_starts(1000, || crate::controller_tests::start_native(&directory), crate::controller_tests::close_native,
            || std::fs::read_dir(&directory).map_or(Vec::new(), |entries| {
                let mut names: Vec<_> = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).filter(|name| !name.ends_with("-wal") && !name.ends_with("-shm")).collect();
                names.sort();
                names
            }));
        let first = expected.map(|notice| english.text(notice.message()).to_string());
        let later = if expected.is_some_and(repeats) { first.clone() } else { None };
        for (store, starts) in [("web", web), ("native", native)] {
            assert_eq!(starts[0].notice, first, "{store} {saved:?}: first start");
            assert!(starts.iter().all(|start| start.offered.is_empty()), "{store} {saved:?}: offered {:?}", starts.iter().map(|start| &start.offered).collect::<Vec<_>>());
            for start in &starts[1..] {
                assert_eq!(start.notice, later, "{store} {saved:?}: later start");
                assert_eq!((&start.items, &start.stored), (&starts[0].items, &starts[0].stored), "{store} {saved:?}: later starts change nothing");
            }
        }
        if let Saved::InterruptedMissingItem = saved {
            assert!(records.json("database")["pending"].get(INTERRUPTED).is_some(), "web interrupted change stays stored");
            let stored: i64 = rusqlite::Connection::open(directory.join("workspaces.sqlite3")).unwrap().query_row("SELECT COUNT(*) FROM pending WHERE id=?1", [INTERRUPTED], |row| row.get(0)).unwrap();
            assert_eq!(stored, 1, "native interrupted change stays stored");
        }
        if directory.is_dir() { std::fs::remove_dir_all(&directory).unwrap(); } else { std::fs::remove_file(&directory).unwrap(); }
    }
}

#[derive(Clone)]
struct RecordingWebStore {
    db: Rc<RefCell<BrowserDatabase>>,
    now: Rc<Cell<u64>>,
    requests: Rc<RefCell<Vec<String>>>,
    writes: Rc<Cell<usize>>,
    fail_commit_after_prepare: Rc<Cell<bool>>,
}
impl RecordingWebStore {
    fn new(db: BrowserDatabase, now: u64) -> Self {
        Self {
            db: Rc::new(RefCell::new(db)),
            now: Rc::new(Cell::new(now)),
            requests: Rc::new(RefCell::new(Vec::new())),
            writes: Rc::new(Cell::new(0)),
            fail_commit_after_prepare: Rc::new(Cell::new(false)),
        }
    }
}
fn is_read_only_request(request: &StoreRequest) -> bool {
    matches!(
        request,
        StoreRequest::Editing { .. }
            | StoreRequest::Tools { .. }
            | StoreRequest::List
            | StoreRequest::Load { .. }
            | StoreRequest::Item { .. }
            | StoreRequest::Revision { .. }
            | StoreRequest::Versions { .. }
            | StoreRequest::Receipt { .. }
            | StoreRequest::Binding { .. }
            | StoreRequest::Pending
            | StoreRequest::PendingOps
            | StoreRequest::Reopen
            | StoreRequest::Adopted
            | StoreRequest::Switcher
            | StoreRequest::WorkspaceOrder
    )
}
impl WorkspaceStore for RecordingWebStore {
    async fn execute(&self, request: StoreRequest) -> Result<StoreResponse, StoreError> {
        let tag = serde_json::to_value(&request).unwrap()["type"].as_str().unwrap().to_owned();
        self.requests.borrow_mut().push(tag);
        if !is_read_only_request(&request) {
            self.writes.set(self.writes.get() + 1);
        }
        if let StoreRequest::Commit { batch } = &request {
            self.db.borrow_mut().prepare_delivery(batch)?;
            if self.fail_commit_after_prepare.replace(false) {
                return Err(StoreError::new(ErrorKind::FailedWrite, "simulated crash between tx1 and tx2"));
            }
        }
        self.db.borrow_mut().execute(request, self.now.get())
    }
}

#[derive(Clone)]
struct RecordingNativeStore {
    store: Rc<RefCell<SqliteStore>>,
    requests: Rc<RefCell<Vec<String>>>,
    writes: Rc<Cell<usize>>,
}
impl RecordingNativeStore {
    fn new(path: &Path, now: u64) -> Self {
        let clock = Arc::new(crate::test_support::TestClock(std::sync::atomic::AtomicU64::new(now)));
        Self {
            store: Rc::new(RefCell::new(SqliteStore::with_clock(path, clock).unwrap())),
            requests: Rc::new(RefCell::new(Vec::new())),
            writes: Rc::new(Cell::new(0)),
        }
    }
}
impl WorkspaceStore for RecordingNativeStore {
    async fn execute(&self, request: StoreRequest) -> Result<StoreResponse, StoreError> {
        let tag = serde_json::to_value(&request).unwrap()["type"].as_str().unwrap().to_owned();
        self.requests.borrow_mut().push(tag);
        if !is_read_only_request(&request) {
            self.writes.set(self.writes.get() + 1);
        }
        self.store.borrow_mut().handle(request)
    }
}

fn seeded_browser_and_sqlite(name: &str, now: u64) -> (std::path::PathBuf, BrowserDatabase, SqliteStore, StoredEntity, Owner) {
    let dir = crate::test_support::temp_dir(name);
    let clock = Arc::new(crate::test_support::TestClock(std::sync::atomic::AtomicU64::new(now)));
    let mut sqlite = SqliteStore::with_clock(&dir.join("workspaces.sqlite3"), clock).unwrap();
    let mut browser = BrowserDatabase::default();
    let owner = Owner::fresh();
    let entity = Entity::included_workspace(SKETCH, Platform::Web, now).unwrap();
    let batch = CommitBatch::prepare(owner.clone(), vec![Mutation::Create { entity, claim: true, name_policy: NamePolicy::Exact }]).unwrap();
    let op_id = batch.operation_id.clone();
    browser.prepare_delivery(&batch).unwrap();
    browser.execute(StoreRequest::Commit { batch: batch.clone() }, now).unwrap();
    browser.execute(StoreRequest::Acknowledge { operation_id: op_id.clone() }, now).unwrap();
    sqlite.handle(StoreRequest::Commit { batch }).unwrap();
    sqlite.handle(StoreRequest::Acknowledge { operation_id: op_id }).unwrap();
    let StoreResponse::Entity(stored) = browser.execute(StoreRequest::Load { id: SKETCH.into() }, now).unwrap() else { panic!() };
    (dir, browser, sqlite, *stored, owner)
}

fn pending_ids_browser(browser: &mut BrowserDatabase, now: u64) -> Vec<String> {
    let StoreResponse::Pending(list) = browser.execute(StoreRequest::Pending, now).unwrap() else { panic!() };
    list.into_iter().map(|b| b.operation_id).collect()
}
fn pending_ids_sqlite(sqlite: &mut SqliteStore) -> Vec<String> {
    let StoreResponse::Pending(list) = sqlite.handle(StoreRequest::Pending).unwrap() else { panic!() };
    list.into_iter().map(|b| b.operation_id).collect()
}

fn last_used_only_batch(stored: &StoredEntity, owner: &Owner, fence: u64, next_ms: u64) -> CommitBatch {
    let mut metadata = stored.entity.metadata.clone();
    metadata.last_used_ms = next_ms;
    let mut batch = CommitBatch::prepare(owner.clone(), vec![Mutation::Update {
        id: stored.entity.id.clone(),
        generations: stored.generations,
        fence,
        metadata: Some(metadata),
        content: None,
        layout: None,
        working: None,
        name_policy: NamePolicy::Exact,
    }]).unwrap();
    batch.bindings.push(("last_workspace".into(), Some(stored.entity.id.clone())));
    batch.bindings.push((format!("window:{}", owner.id), Some(stored.entity.id.clone())));
    batch
}

#[test]
fn refused_commit_clears_pending_in_tx2_on_web_and_native() {
    let now = 10_000;
    let (dir, mut browser, mut sqlite, stored, owner_a) = seeded_browser_and_sqlite("refused-clears-pending", now);
    let owner_b = Owner::fresh();

    let mut working = stored.entity.working.clone().unwrap();
    working.zen_mode = true;
    let valid_update = CommitBatch::prepare(owner_a.clone(), vec![Mutation::Update {
        id: SKETCH.into(), generations: stored.generations, fence: 1, metadata: None, content: None, layout: None, working: Some(working.clone()), name_policy: NamePolicy::Exact,
    }]).unwrap();
    browser.prepare_delivery(&valid_update).unwrap();
    browser.execute(StoreRequest::Commit { batch: valid_update.clone() }, now).unwrap();
    browser.execute(StoreRequest::Acknowledge { operation_id: valid_update.operation_id.clone() }, now).unwrap();
    sqlite.handle(StoreRequest::Commit { batch: valid_update.clone() }).unwrap();
    sqlite.handle(StoreRequest::Acknowledge { operation_id: valid_update.operation_id }).unwrap();

    let stale_gen = CommitBatch::prepare(owner_a.clone(), vec![Mutation::Update {
        id: SKETCH.into(), generations: stored.generations, fence: 1, metadata: None, content: None, layout: None, working: Some(working.clone()), name_policy: NamePolicy::Exact,
    }]).unwrap();
    browser.prepare_delivery(&stale_gen).unwrap();
    assert_eq!(browser.execute(StoreRequest::Commit { batch: stale_gen.clone() }, now).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(sqlite.handle(StoreRequest::Commit { batch: stale_gen }).unwrap_err().kind, ErrorKind::Conflict);
    assert!(pending_ids_browser(&mut browser, now).is_empty(), "browser conflict refusal must not leave pending");
    assert!(pending_ids_sqlite(&mut sqlite).is_empty(), "sqlite conflict refusal must not leave pending");

    let StoreResponse::Entity(current) = browser.execute(StoreRequest::Load { id: SKETCH.into() }, now).unwrap() else { panic!() };
    let toctou = CommitBatch::prepare(owner_a.clone(), vec![Mutation::Update {
        id: SKETCH.into(), generations: current.generations, fence: 1, metadata: None, content: None, layout: None, working: Some(working.clone()), name_policy: NamePolicy::Exact,
    }]).unwrap();
    browser.prepare_delivery(&toctou).unwrap();
    browser.execute(StoreRequest::Release { id: SKETCH.into(), owner: owner_a.clone(), fence: "1".into() }, now).unwrap();
    browser.execute(StoreRequest::Claim { id: SKETCH.into(), owner: owner_b.clone() }, now).unwrap();
    sqlite.handle(StoreRequest::Release { id: SKETCH.into(), owner: owner_a.clone(), fence: "1".into() }).unwrap();
    sqlite.handle(StoreRequest::Claim { id: SKETCH.into(), owner: owner_b.clone() }).unwrap();
    assert_eq!(browser.execute(StoreRequest::Commit { batch: toctou.clone() }, now).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(sqlite.handle(StoreRequest::Commit { batch: toctou }).unwrap_err().kind, ErrorKind::Conflict);
    assert!(pending_ids_browser(&mut browser, now).is_empty(), "browser TOCTOU takeover refusal must not leave pending");
    assert!(pending_ids_sqlite(&mut sqlite).is_empty(), "sqlite takeover refusal must not leave pending");

    let owner_b_pending = CommitBatch::prepare(owner_b.clone(), vec![Mutation::Update {
        id: SKETCH.into(), generations: current.generations, fence: 2, metadata: None, content: None, layout: None, working: Some(working), name_policy: NamePolicy::Exact,
    }]).unwrap();
    let encoded_b = owner_b_pending.encoded().unwrap();
    browser.prepare_delivery(&owner_b_pending).unwrap();
    let sql = rusqlite::Connection::open(dir.join("workspaces.sqlite3")).unwrap();
    sql.execute("INSERT INTO pending(id,hash,payload) VALUES(?1,?2,?3)", (&owner_b_pending.operation_id, content_id(encoded_b.as_bytes()), &encoded_b)).unwrap();
    drop(sql);

    let mut owned_elsewhere_abandon = CommitBatch::prepare(owner_a.clone(), vec![]).unwrap();
    owned_elsewhere_abandon.abandon_operations.push(owner_b_pending.operation_id.clone());
    browser.prepare_delivery(&owned_elsewhere_abandon).unwrap();
    assert_eq!(browser.execute(StoreRequest::Commit { batch: owned_elsewhere_abandon.clone() }, now).unwrap_err().kind, ErrorKind::OwnedElsewhere);
    assert_eq!(sqlite.handle(StoreRequest::Commit { batch: owned_elsewhere_abandon }).unwrap_err().kind, ErrorKind::OwnedElsewhere);
    assert_eq!(pending_ids_browser(&mut browser, now), vec![owner_b_pending.operation_id.clone()]);
    assert_eq!(pending_ids_sqlite(&mut sqlite), vec![owner_b_pending.operation_id.clone()]);

    let mut mismatched_reuse = CommitBatch::prepare(owner_a, vec![]).unwrap();
    mismatched_reuse.operation_id = owner_b_pending.operation_id.clone();
    mismatched_reuse.bindings.push(("last_workspace".into(), None));
    assert_eq!(browser.execute(StoreRequest::Commit { batch: mismatched_reuse.clone() }, now).unwrap_err().kind, ErrorKind::InvalidData);
    assert_eq!(sqlite.handle(StoreRequest::Commit { batch: mismatched_reuse }).unwrap_err().kind, ErrorKind::InvalidData);
    assert_eq!(pending_ids_browser(&mut browser, now), vec![owner_b_pending.operation_id.clone()]);
    assert_eq!(pending_ids_sqlite(&mut sqlite), vec![owner_b_pending.operation_id]);

    drop(sqlite);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn transient_commit_failure_retains_authoring_pending_and_recovers() {
    let now = 20_000;
    let (dir, browser, sqlite, stored, owner) = seeded_browser_and_sqlite("transient-keeps-pending", now);

    let mut capture = stored.entity.capture().unwrap();
    let mut layout = capture.history.layout().clone();
    layout.canvas_bar = !layout.canvas_bar;
    capture.history.append(&layout, layer_ui::LayoutChange::CanvasBar);
    let edit_batch = CommitBatch::prepare(owner, vec![Mutation::Update {
        id: SKETCH.into(),
        generations: stored.generations,
        fence: 1,
        metadata: None,
        content: None,
        layout: Some(Box::new(capture.history)),
        working: None,
        name_policy: NamePolicy::Exact,
    }]).unwrap();

    let web_store = RecordingWebStore::new(browser, now);
    web_store.fail_commit_after_prepare.set(true);
    assert_eq!(
        pollster::block_on(web_store.execute(StoreRequest::Commit { batch: edit_batch.clone() })).unwrap_err().kind,
        ErrorKind::FailedWrite
    );
    assert_eq!(pending_ids_browser(&mut web_store.db.borrow_mut(), now), vec![edit_batch.operation_id.clone()]);
    web_store.now.set(now + OWNER_LEASE_MS + 2);
    let web_mgr = WorkspaceManager::new(web_store.clone(), Platform::Web);
    pollster::block_on(web_mgr.refresh()).unwrap();
    let web_choices = pollster::block_on(web_mgr.interrupted_changes(now + OWNER_LEASE_MS + 1)).unwrap();
    assert!(web_choices.iter().any(|(id, _)| id == &edit_batch.operation_id));
    let recovered_web = pollster::block_on(web_mgr.recover_interrupted(&edit_batch.operation_id, now + OWNER_LEASE_MS + 2)).unwrap().unwrap();
    assert_eq!(recovered_web.entity.capture().unwrap().history.layout().canvas_bar, layout.canvas_bar);

    let db_path = dir.join("workspaces.sqlite3");
    let sql = rusqlite::Connection::open(&db_path).unwrap();
    sql.execute_batch("CREATE TRIGGER fail_tx2 BEFORE INSERT ON receipts BEGIN SELECT RAISE(ABORT, 'disk error'); END;").unwrap();
    drop(sql);
    let native_live = RecordingNativeStore {
        store: Rc::new(RefCell::new(sqlite)),
        requests: Rc::new(RefCell::new(Vec::new())),
        writes: Rc::new(Cell::new(0)),
    };
    assert_eq!(
        pollster::block_on(native_live.execute(StoreRequest::Commit { batch: edit_batch.clone() })).unwrap_err().kind,
        ErrorKind::FailedWrite
    );
    assert_eq!(pending_ids_sqlite(&mut native_live.store.borrow_mut()), vec![edit_batch.operation_id.clone()]);
    drop(native_live);
    let sql = rusqlite::Connection::open(&db_path).unwrap();
    sql.execute_batch("DROP TRIGGER fail_tx2; UPDATE items SET owner=NULL,epoch=NULL,lease_until=NULL;").unwrap();
    drop(sql);
    let native_store = RecordingNativeStore::new(&db_path, now + OWNER_LEASE_MS + 2);
    let native_mgr = WorkspaceManager::new(native_store, Platform::Gtk);
    pollster::block_on(native_mgr.refresh()).unwrap();
    let native_choices = pollster::block_on(native_mgr.interrupted_changes(now + OWNER_LEASE_MS + 1)).unwrap();
    assert!(native_choices.iter().any(|(id, _)| id == &edit_batch.operation_id));
    let recovered_native = pollster::block_on(native_mgr.recover_interrupted(&edit_batch.operation_id, now + OWNER_LEASE_MS + 2)).unwrap().unwrap();
    assert_eq!(recovered_native.entity.capture().unwrap().history.layout().canvas_bar, layout.canvas_bar);

    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn startup_selection_and_bind_resume_key_stage_zero_pending_entries() {
    let now = 30_000;
    let dir = crate::test_support::temp_dir("select-no-pending");
    let db_path = dir.join("workspaces.sqlite3");

    let web_store = RecordingWebStore::new(BrowserDatabase::default(), now);
    web_store.now.set(now + OWNER_LEASE_MS + 2);
    let web_mgr = WorkspaceManager::new(web_store.clone(), Platform::Web);
    let initial = pollster::block_on(web_mgr.initialize(now)).unwrap();
    web_mgr.activate(initial);
    web_store.requests.borrow_mut().clear();

    let switched = pollster::block_on(web_mgr.prepare_switch(PAINT, now + 500)).unwrap();
    web_mgr.activate(switched.clone());
    assert_eq!(switched.entity.metadata.last_used_ms, now + 500);
    pollster::block_on(web_mgr.bind_resume_key("resume:tab-1")).unwrap();
    assert!(!web_store.requests.borrow().iter().any(|r| r == "commit"), "web selection/bind must not use Commit: {:?}", web_store.requests.borrow());
    assert!(pending_ids_browser(&mut web_store.db.borrow_mut(), now + 500).is_empty());
    assert!(matches!(
        pollster::block_on(web_store.execute(StoreRequest::Binding { key: "last_workspace".into() })).unwrap(),
        StoreResponse::Binding(Some(id)) if id == PAINT
    ));
    assert!(matches!(
        pollster::block_on(web_store.execute(StoreRequest::Binding { key: "resume:tab-1".into() })).unwrap(),
        StoreResponse::Binding(Some(id)) if id == PAINT
    ));
    let reloaded = pollster::block_on(web_mgr.load(PAINT)).unwrap();
    assert_eq!(reloaded.entity.metadata.last_used_ms, now + 500);

    let native_store = RecordingNativeStore::new(&db_path, now);
    let native_mgr = WorkspaceManager::new(native_store.clone(), Platform::Gtk);
    let initial = pollster::block_on(native_mgr.initialize(now)).unwrap();
    native_mgr.activate(initial);
    native_store.requests.borrow_mut().clear();

    let switched = pollster::block_on(native_mgr.prepare_switch(PAINT, now + 500)).unwrap();
    native_mgr.activate(switched.clone());
    assert_eq!(switched.entity.metadata.last_used_ms, now + 500);
    pollster::block_on(native_mgr.bind_resume_key("resume:win-1")).unwrap();
    assert!(!native_store.requests.borrow().iter().any(|r| r == "commit"), "native selection/bind must not use Commit: {:?}", native_store.requests.borrow());
    assert!(pending_ids_sqlite(&mut native_store.store.borrow_mut()).is_empty());
    assert!(matches!(
        pollster::block_on(native_store.execute(StoreRequest::Binding { key: "last_workspace".into() })).unwrap(),
        StoreResponse::Binding(Some(id)) if id == PAINT
    ));
    assert!(matches!(
        pollster::block_on(native_store.execute(StoreRequest::Binding { key: "resume:win-1".into() })).unwrap(),
        StoreResponse::Binding(Some(id)) if id == PAINT
    ));
    let reloaded = pollster::block_on(native_mgr.load(PAINT)).unwrap();
    assert_eq!(reloaded.entity.metadata.last_used_ms, now + 500);

    drop(native_mgr);
    drop(native_store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn legacy_last_used_ms_only_batches_killed_before_tx2_are_never_offered() {
    let now = 40_000;
    let mut database = BrowserDatabase::decode(RELEASE_1_0_15).unwrap();
    let custom = Entity::workspace("Disposable", layer_ui::LayoutHistory::new(&starting_layout(SKETCH, Platform::Web)), Default::default(), starting_layout(SKETCH, Platform::Web), now);
    let custom_id = custom.id.clone();
    let seed_owner = Owner::fresh();
    let create_batch = CommitBatch::prepare(seed_owner.clone(), vec![Mutation::Create { entity: custom, claim: false, name_policy: NamePolicy::Exact }]).unwrap();
    let create_op = create_batch.operation_id.clone();
    database.execute(StoreRequest::Commit { batch: create_batch }, now).unwrap();
    database.execute(StoreRequest::Acknowledge { operation_id: create_op }, now).unwrap();

    let StoreResponse::Entity(sketch) = database.execute(StoreRequest::Load { id: SKETCH.into() }, now).unwrap() else { panic!() };
    let StoreResponse::Entity(disp) = database.execute(StoreRequest::Load { id: custom_id.clone() }, now).unwrap() else { panic!() };
    let dead_owner = Owner::fresh();
    let legacy_select = last_used_only_batch(&sketch, &dead_owner, 1, now + 100);
    let mut rep_meta = sketch.entity.metadata.clone();
    rep_meta.last_used_ms = now + 200;
    let mut delete_with_replacement = CommitBatch::prepare(dead_owner, vec![
        Mutation::Delete { id: custom_id, generations: disp.generations, fence: 1 },
        Mutation::Update {
            id: SKETCH.into(), generations: sketch.generations, fence: 1, metadata: Some(rep_meta),
            content: None, layout: None, working: None, name_policy: NamePolicy::Exact,
        },
    ]).unwrap();
    delete_with_replacement.bindings.push(("last_workspace".into(), Some(SKETCH.into())));
    database.prepare_delivery(&legacy_select).unwrap();
    database.prepare_delivery(&delete_with_replacement).unwrap();

    let records = Records::new(&database.encoded().unwrap(), &[]);
    let (controller, _host) = start_web(&records);
    assert_eq!(controller.view.interrupted, 0);
    assert!(controller.view.status.is_none());
    assert!(pollster::block_on(controller.manager.interrupted_changes(WEB_NOW)).unwrap().is_empty());

    let (dir, _) = native_store(false);
    let native_clock = Arc::new(crate::test_support::TestClock(std::sync::atomic::AtomicU64::new(now)));
    let mut native_sqlite = SqliteStore::with_clock(&dir.join("workspaces.sqlite3"), native_clock).unwrap();
    let StoreResponse::Entity(native_sketch) = native_sqlite.handle(StoreRequest::Load { id: SKETCH.into() }).unwrap() else { panic!() };
    drop(native_sqlite);
    let native_legacy_select = last_used_only_batch(&native_sketch, &Owner::fresh(), 1, now + 100);
    let mut native_rep_meta = native_sketch.entity.metadata.clone();
    native_rep_meta.last_used_ms = now + 200;
    let native_delete_with_replacement = CommitBatch::prepare(Owner::fresh(), vec![
        Mutation::Delete { id: "missing-custom".into(), generations: Default::default(), fence: 1 },
        Mutation::Update {
            id: SKETCH.into(), generations: native_sketch.generations, fence: 1, metadata: Some(native_rep_meta),
            content: None, layout: None, working: None, name_policy: NamePolicy::Exact,
        },
    ]).unwrap();
    let sql = rusqlite::Connection::open(dir.join("workspaces.sqlite3")).unwrap();
    for batch in [&native_legacy_select, &native_delete_with_replacement] {
        let encoded = batch.encoded().unwrap();
        sql.execute("INSERT INTO pending(id,hash,payload) VALUES(?1,?2,?3)", (&batch.operation_id, content_id(encoded.as_bytes()), &encoded)).unwrap();
    }
    drop(sql);
    let (native_controller, mut native_host) = crate::controller_tests::start_native(&dir);
    assert_eq!(native_controller.view.interrupted, 0);
    assert!(native_controller.view.status.is_none());
    assert!(pollster::block_on(native_controller.manager.interrupted_changes(now + OWNER_LEASE_MS + 1)).unwrap().is_empty());
    crate::controller_tests::close_native(native_controller, &mut native_host);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn existing_store_with_leaked_pending_reads_without_writing_and_maintenance_prunes() {
    let now = 50_000;
    let (dir, mut browser, mut sqlite, stored, owner) = seeded_browser_and_sqlite("leaked-read-and-prune", now);
    let dead_owner = Owner::fresh();

    let mut leaked_ids = Vec::new();
    for i in 0..10u64 {
        let batch = last_used_only_batch(&stored, &dead_owner, 1, now + 10 + i);
        leaked_ids.push(batch.operation_id.clone());
        let encoded = batch.encoded().unwrap();
        browser.prepare_delivery(&batch).unwrap();
        let sql = rusqlite::Connection::open(dir.join("workspaces.sqlite3")).unwrap();
        sql.execute("INSERT INTO pending(id,hash,payload) VALUES(?1,?2,?3)", (&batch.operation_id, content_id(encoded.as_bytes()), &encoded)).unwrap();
    }

    let mut working = stored.entity.working.clone().unwrap();
    working.zen_mode = true;
    let receipted = CommitBatch::prepare(owner.clone(), vec![Mutation::Update {
        id: SKETCH.into(), generations: stored.generations, fence: 1, metadata: None, content: None, layout: None, working: Some(working), name_policy: NamePolicy::Exact,
    }]).unwrap();
    let receipted_id = receipted.operation_id.clone();
    browser.prepare_delivery(&receipted).unwrap();
    browser.execute(StoreRequest::Commit { batch: receipted.clone() }, now).unwrap();
    sqlite.handle(StoreRequest::Commit { batch: receipted }).unwrap();

    let mut structural = CommitBatch::prepare(dead_owner.clone(), vec![]).unwrap();
    structural.editing_json = Some(serde_json::to_string(&layer_ui::EditingState::default()).unwrap());
    structural.editing_fields = Some(vec!["/tools/pins".into()]);
    let structural_id = structural.operation_id.clone();
    let structural_encoded = structural.encoded().unwrap();
    browser.prepare_delivery(&structural).unwrap();

    let mut capture = stored.entity.capture().unwrap();
    let mut layout = capture.history.layout().clone();
    layout.canvas_bar = !layout.canvas_bar;
    capture.history.append(&layout, layer_ui::LayoutChange::CanvasBar);
    let real_edit = CommitBatch::prepare(dead_owner, vec![Mutation::Update {
        id: SKETCH.into(), generations: stored.generations, fence: 1, metadata: None, content: None, layout: Some(Box::new(capture.history)), working: None, name_policy: NamePolicy::Exact,
    }]).unwrap();
    let real_id = real_edit.operation_id.clone();
    let real_encoded = real_edit.encoded().unwrap();
    browser.prepare_delivery(&real_edit).unwrap();

    let mut raw_browser: serde_json::Value = serde_json::from_str(&browser.encoded().unwrap()).unwrap();
    raw_browser["pending"]["unreadable-future-op"] = serde_json::json!({"future_schema": 99});
    let browser = BrowserDatabase::decode(&raw_browser.to_string()).unwrap();

    drop(sqlite);
    let db_path = dir.join("workspaces.sqlite3");
    let sql = rusqlite::Connection::open(&db_path).unwrap();
    sql.execute("INSERT INTO pending(id,hash,payload) VALUES(?1,?2,?3)", (&structural_id, content_id(structural_encoded.as_bytes()), &structural_encoded)).unwrap();
    sql.execute("INSERT INTO pending(id,hash,payload) VALUES(?1,?2,?3)", (&real_id, content_id(real_encoded.as_bytes()), &real_encoded)).unwrap();
    sql.execute("INSERT INTO pending(id,hash,payload) VALUES(?1,?2,?3)", ("unreadable-future-op", "future-hash", r#"{"future_schema":99}"#)).unwrap();
    drop(sql);

    let read_now = now + OWNER_LEASE_MS + 100;
    let web_store = RecordingWebStore::new(browser, read_now);
    web_store.now.set(now + OWNER_LEASE_MS + 2);
    let web_mgr = WorkspaceManager::new(web_store.clone(), Platform::Web);
    pollster::block_on(web_mgr.refresh()).unwrap();
    let before_web_bytes = web_store.db.borrow().encoded().unwrap();
    web_store.writes.set(0);
    let web_offered = pollster::block_on(web_mgr.interrupted_changes(read_now)).unwrap();
    assert_eq!(web_offered.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), vec![real_id.clone()]);
    assert_eq!(web_store.writes.get(), 0, "interrupted_changes must not write on web");
    assert_eq!(web_store.db.borrow().encoded().unwrap(), before_web_bytes);

    pollster::block_on(web_store.execute(StoreRequest::Maintenance { owner: None, clear_older: false })).unwrap();
    let after_web: serde_json::Value = serde_json::from_str(&web_store.db.borrow().encoded().unwrap()).unwrap();
    let web_pending_keys: std::collections::BTreeSet<String> = after_web["pending"].as_object().unwrap().keys().cloned().collect();
    assert_eq!(web_pending_keys, std::collections::BTreeSet::from([real_id.clone(), "unreadable-future-op".into()]));

    let native_store = RecordingNativeStore::new(&db_path, read_now);
    let native_mgr = WorkspaceManager::new(native_store.clone(), Platform::Gtk);
    pollster::block_on(native_mgr.refresh()).unwrap();
    native_store.writes.set(0);
    let native_offered = pollster::block_on(native_mgr.interrupted_changes(read_now)).unwrap();
    assert_eq!(native_offered.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), vec![real_id.clone()]);
    assert_eq!(native_store.writes.get(), 0, "interrupted_changes must not write on native");

    pollster::block_on(native_store.execute(StoreRequest::Maintenance { owner: None, clear_older: false })).unwrap();
    drop(native_mgr);
    drop(native_store);
    let sql = rusqlite::Connection::open(&db_path).unwrap();
    let mut stmt = sql.prepare("SELECT id FROM pending ORDER BY id").unwrap();
    let native_pending_keys: std::collections::BTreeSet<String> = stmt.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(native_pending_keys, std::collections::BTreeSet::from([real_id, "unreadable-future-op".into()]));
    let _ = (leaked_ids, receipted_id);
    drop(stmt);
    drop(sql);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn user_rename_killed_before_tx2_is_still_offered_and_recovers() {
    let now = 60_000;
    let dir = crate::test_support::temp_dir("rename-interrupted");
    let db_path = dir.join("workspaces.sqlite3");
    let clock = Arc::new(crate::test_support::TestClock(std::sync::atomic::AtomicU64::new(now)));
    let mut sqlite = SqliteStore::with_clock(&db_path, clock).unwrap();
    let mut browser = BrowserDatabase::default();
    let owner = Owner::fresh();
    let custom = Entity::workspace("Original", layer_ui::LayoutHistory::new(&starting_layout(SKETCH, Platform::Web)), Default::default(), starting_layout(SKETCH, Platform::Web), now);
    let id = custom.id.clone();
    let create_batch = CommitBatch::prepare(owner.clone(), vec![Mutation::Create { entity: custom, claim: true, name_policy: NamePolicy::Exact }]).unwrap();
    let create_op = create_batch.operation_id.clone();
    browser.prepare_delivery(&create_batch).unwrap();
    browser.execute(StoreRequest::Commit { batch: create_batch.clone() }, now).unwrap();
    browser.execute(StoreRequest::Acknowledge { operation_id: create_op.clone() }, now).unwrap();
    sqlite.handle(StoreRequest::Commit { batch: create_batch }).unwrap();
    sqlite.handle(StoreRequest::Acknowledge { operation_id: create_op }).unwrap();

    let StoreResponse::Entity(stored) = browser.execute(StoreRequest::Load { id: id.clone() }, now).unwrap() else { panic!() };
    let mut renamed = stored.entity.metadata.clone();
    renamed.rename("Renamed Copy", "New notes", now + 10).unwrap();
    let rename_batch = CommitBatch::prepare(Owner::fresh(), vec![Mutation::Update {
        id, generations: stored.generations, fence: 1, metadata: Some(renamed), content: None, layout: None, working: None, name_policy: NamePolicy::Exact,
    }]).unwrap();
    let rename_encoded = rename_batch.encoded().unwrap();
    browser.prepare_delivery(&rename_batch).unwrap();
    drop(sqlite);
    let sql = rusqlite::Connection::open(&db_path).unwrap();
    sql.execute("INSERT INTO pending(id,hash,payload) VALUES(?1,?2,?3)", (&rename_batch.operation_id, content_id(rename_encoded.as_bytes()), &rename_encoded)).unwrap();
    drop(sql);

    let later = now + OWNER_LEASE_MS + 100;
    let web_store = RecordingWebStore::new(browser, later);
    let web_mgr = WorkspaceManager::new(web_store, Platform::Web);
    pollster::block_on(web_mgr.refresh()).unwrap();
    let web_choices = pollster::block_on(web_mgr.interrupted_changes(later)).unwrap();
    assert!(web_choices.iter().any(|(op, _)| op == &rename_batch.operation_id));
    let web_recovered = pollster::block_on(web_mgr.recover_interrupted(&rename_batch.operation_id, later + 1)).unwrap().unwrap();
    assert!(web_recovered.entity.metadata.name.contains("Renamed Copy"));
    assert_eq!(web_recovered.entity.metadata.description, "New notes");

    let native_store = RecordingNativeStore::new(&db_path, later);
    let native_mgr = WorkspaceManager::new(native_store, Platform::Gtk);
    pollster::block_on(native_mgr.refresh()).unwrap();
    let native_choices = pollster::block_on(native_mgr.interrupted_changes(later)).unwrap();
    assert!(native_choices.iter().any(|(op, _)| op == &rename_batch.operation_id));
    let native_recovered = pollster::block_on(native_mgr.recover_interrupted(&rename_batch.operation_id, later + 1)).unwrap().unwrap();
    assert!(native_recovered.entity.metadata.name.contains("Renamed Copy"));
    assert_eq!(native_recovered.entity.metadata.description, "New notes");

    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn closing_clean_vs_dirty_tab_interrupted_between_tx1_and_tx2() {
    let now = WEB_NOW;
    let mut clean_db = BrowserDatabase::decode(RELEASE_1_0_15).unwrap();
    clean_db.release_unlocked(&[], now);
    let web_clean = RecordingWebStore::new(clean_db, now);
    let clean_mgr = WorkspaceManager::new(web_clean.clone(), Platform::Web);
    let initial = pollster::block_on(clean_mgr.initialize(now)).unwrap();
    clean_mgr.activate(initial);
    web_clean.fail_commit_after_prepare.set(true);
    let switched = pollster::block_on(clean_mgr.prepare_switch(PAINT, now + 10)).unwrap();
    clean_mgr.activate(switched);
    pollster::block_on(clean_mgr.close()).unwrap();
    assert!(pending_ids_browser(&mut web_clean.db.borrow_mut(), now + 20).is_empty());
    web_clean.now.set(now + OWNER_LEASE_MS + 100);
    let clean_reopened = WorkspaceManager::new(web_clean, Platform::Web);
    pollster::block_on(clean_reopened.refresh()).unwrap();
    assert!(pollster::block_on(clean_reopened.interrupted_changes(now + OWNER_LEASE_MS + 100)).unwrap().is_empty());

    let mut dirty_db = BrowserDatabase::decode(RELEASE_1_0_15).unwrap();
    dirty_db.release_unlocked(&[], now);
    let web_dirty = RecordingWebStore::new(dirty_db, now);
    let dirty_mgr = WorkspaceManager::new(web_dirty.clone(), Platform::Web);
    let initial = pollster::block_on(dirty_mgr.initialize(now)).unwrap();
    dirty_mgr.activate(initial);
    let mut capture = dirty_mgr.current().unwrap().capture().unwrap();
    let mut layout = capture.history.layout().clone();
    layout.canvas_bar = !layout.canvas_bar;
    capture.history.append(&layout, layer_ui::LayoutChange::CanvasBar);
    dirty_mgr.observe(capture, now + 10);
    web_dirty.fail_commit_after_prepare.set(true);
    assert_eq!(pollster::block_on(dirty_mgr.close()).unwrap_err().kind, ErrorKind::FailedWrite);
    web_dirty.now.set(now + OWNER_LEASE_MS + 101);
    let dirty_reopened = WorkspaceManager::new(web_dirty, Platform::Web);
    pollster::block_on(dirty_reopened.refresh()).unwrap();
    let offered = pollster::block_on(dirty_reopened.interrupted_changes(now + OWNER_LEASE_MS + 100)).unwrap();
    assert_eq!(offered.len(), 1);
    let recovered = pollster::block_on(dirty_reopened.recover_interrupted(&offered[0].0, now + OWNER_LEASE_MS + 101)).unwrap().unwrap();
    assert_eq!(recovered.entity.capture().unwrap().history.layout().canvas_bar, layout.canvas_bar);
}
