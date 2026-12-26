use super::*;
use std::{
    future::Future,
    task::{Context, Waker},
    time::{Duration, Instant},
};

struct TestStore {
    worker: StoreWorker,
    fail: Cell<bool>,
    fail_release: Cell<bool>,
    lose_reply: Cell<bool>,
    block_receipts: Cell<bool>,
    gate: RefCell<Option<async_channel::Receiver<()>>>,
    waiting: Cell<bool>,
}
impl WorkspaceStore for TestStore {
    async fn execute(&self, request: StoreRequest) -> Result<StoreResponse> {
        if matches!(&request, StoreRequest::Release { .. }) && self.fail_release.get() {
            return Err(StoreError::new(
                ErrorKind::FailedWrite,
                "Simulated release failure",
            ));
        }
        if matches!(request, StoreRequest::Receipt { .. }) && self.block_receipts.get() {
            return Err(StoreError::new(
                ErrorKind::Unavailable,
                "Receipt temporarily unavailable",
            ));
        }
        let commit = matches!(&request, StoreRequest::Commit { .. } | StoreRequest::Select { .. } | StoreRequest::ImportPackage { .. });
        if commit && self.fail.get() {
            return Err(StoreError::new(
                ErrorKind::FailedWrite,
                "Simulated failed write",
            ));
        }
        let response = self.worker.request(request).await?;
        if commit && self.lose_reply.replace(false) {
            return Err(StoreError::new(
                ErrorKind::FailedWrite,
                "Simulated lost acknowledgement",
            ));
        }
        if commit {
            let gate = self.gate.borrow_mut().take();
            if let Some(gate) = gate {
                self.waiting.set(true);
                gate.recv().await.unwrap();
                self.waiting.set(false);
            }
        }
        Ok(response)
    }
}
struct Fixture {
    directory: std::path::PathBuf,
    manager: WorkspaceManager<TestStore>,
}
impl Fixture {
    fn expire_lease(&self, id: &str) {
        self.manager.state.borrow_mut().saved.as_mut().unwrap().claim.as_mut().unwrap().expires_at_ms = 0;
        let sql = rusqlite::Connection::open(self.directory.join("workspaces.sqlite3")).unwrap();
        sql.execute("UPDATE items SET lease_until='0' WHERE id=?1", [id]).unwrap();
    }

    fn new() -> Self {
        let directory = crate::test_support::temp_dir("workspace-manager");
        let worker = StoreWorker::shared(&directory).unwrap();
        let manager = WorkspaceManager::new(
            TestStore {
                worker,
                fail: Cell::new(false),
                fail_release: Cell::new(false),
                lose_reply: Cell::new(false),
                block_receipts: Cell::new(false),
                gate: RefCell::new(None),
                waiting: Cell::new(false),
            },
            Platform::Gtk,
        );
        let incoming = pollster::block_on(manager.initialize(1_000)).unwrap();
        manager.activate(incoming);
        Self { directory, manager }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

#[test]
fn editing_saves_from_two_windows_keep_both_changes() {
    pollster::block_on(async {
        let f = Fixture::new();
        let a = &f.manager;
        a.load_editing().await.unwrap();
        let b = WorkspaceManager::new(a.store.worker.clone(), Platform::Gtk);
        b.load_editing().await.unwrap();
        let incoming = b.initialize(2_000).await.unwrap();
        b.activate(incoming);
        let english = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let mut from_b = b.editing().map(|e| *e).unwrap_or_default();
        from_b.tools.set_override(from_b.preset, "size", 91., &english).unwrap();
        b.observe_editing(from_b);
        b.flush().await.unwrap();
        let mut from_a = a.editing().map(|e| *e).unwrap_or_default();
        from_a.tools.set_override(5, "size", 53., &english).unwrap();
        from_a.colors.set_rgba([0.4, 0.2, 0.7, 1.]).unwrap();
        a.observe_editing(from_a.clone());
        a.flush().await.unwrap();
        let reopened = WorkspaceManager::new(a.store.worker.clone(), Platform::Gtk);
        reopened.load_editing().await.unwrap();
        let stored = reopened.editing().unwrap();
        assert_eq!(stored.tools.overrides.get(&stored.preset).and_then(|o| o.get("size")).copied(), Some(91.), "window A's later colour save dropped window B's brush override");
        assert_eq!(stored.colors, from_a.colors);
        assert_eq!(*a.editing().unwrap(), from_a);
        from_a.region_smooth_edges = false;
        let palette = from_a.color_library.prepare_creation(layer_ui::ColorLibraryAction::CreatePalette {name:"Shared palette".into()},&english).unwrap();
        from_a.color_library.apply(palette).unwrap();
        a.observe_editing(from_a);
        a.flush().await.unwrap();
        let mut from_b = *b.editing().unwrap();
        from_b.tools.set_override(7, "size", 77., &english).unwrap();
        from_b.colors.set_rgba([0.7, 0.1, 0.3, 1.]).unwrap();
        from_b.color_library.history.push(from_b.colors.foreground);
        b.observe_editing(from_b.clone());
        b.flush().await.unwrap();
        reopened.load_editing().await.unwrap();
        let stored = reopened.editing().unwrap();
        assert_eq!(stored.colors, from_b.colors);
        assert!(!stored.region_smooth_edges);
        assert_eq!(stored.tools.overrides[&5]["size"], 53.);
        assert_eq!(stored.tools.overrides[&7]["size"], 77.);
        assert_eq!(stored.color_library.history, from_b.color_library.history);
        assert!(stored.color_library.palettes.iter().any(|palette|palette.name=="Shared palette"));
        from_b.color_library.palettes[0].name = "Later palette list".into();
        b.observe_editing(from_b.clone());
        b.flush().await.unwrap();
        reopened.load_editing().await.unwrap();
        assert_eq!(reopened.editing().unwrap().color_library.palettes, from_b.color_library.palettes);
    });
}

#[test]
fn released_editing_path_saves_survive_repeated_conversion() {
    pollster::block_on(async {
        let f = Fixture::new();
        let manager = &f.manager;
        let released = include_str!("../tests/compat/1.0.15/editing.json");
        let sql = rusqlite::Connection::open(f.directory.join("workspaces.sqlite3")).unwrap();
        sql.execute("INSERT INTO editing(id,json) VALUES(1,?1)", [released]).unwrap();
        manager.load_editing().await.unwrap();
        let mut expected = *manager.editing().unwrap();
        assert!(!expected.region_smooth_edges);
        assert_eq!(expected.region_sources, [layer_ui::RegionSource::Visible, layer_ui::RegionSource::Reference, layer_ui::RegionSource::Auto]);
        expected.region_smooth_edges = true;
        expected.region_sources[0] = layer_ui::RegionSource::Auto;
        manager.observe_editing(expected.clone());
        manager.flush().await.unwrap();
        let stored: String = sql.query_row("SELECT json FROM editing", [], |row| row.get(0)).unwrap();
        let mut unchanged: serde_json::Value = serde_json::from_str(released).unwrap();
        unchanged["region_smooth_edges"] = true.into();
        unchanged["region_sources"] = serde_json::to_value(expected.region_sources).unwrap();
        unchanged["editing_generation"] = 1.into();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&stored).unwrap(), unchanged);
        let reopened = WorkspaceManager::new(manager.store.worker.clone(), Platform::Gtk);
        reopened.load_editing().await.unwrap();
        let restored = *reopened.editing().unwrap();
        assert!(restored.region_smooth_edges);
        assert_eq!(restored.region_sources, expected.region_sources);
        assert_eq!(restored, expected);
    });
}

#[test]
fn startup_opens_an_unreadable_preference_with_the_initial_layout() {
    pollster::block_on(async {
        let f = Fixture::new();
        let worker = &f.manager.store.worker;
        let mut others = Vec::new();
        for _ in 0..2 {
            let other = WorkspaceManager::new(worker.clone(),Platform::Gtk);
            let incoming = other.initialize(2000).await.unwrap();
            other.activate(incoming);
            others.push(other);
        }
        let unreadable = crate::test_support::workspace("Unreadable preferred workspace");
        let id = unreadable.id.clone();
        let creator = Owner::fresh();
        let mut batch = CommitBatch::prepare(creator.clone(),vec![Mutation::Create {entity:unreadable,claim:true,name_policy:NamePolicy::Exact}]).unwrap();
        batch.bindings.push(("last_workspace".into(),Some(id.clone())));
        worker.execute(StoreRequest::Commit {batch}).await.unwrap();
        worker.execute(StoreRequest::Release {id:id.clone(),owner:creator,fence:"1".into()}).await.unwrap();
        let sql = rusqlite::Connection::open(f.directory.join("workspaces.sqlite3")).unwrap();
        sql.execute("UPDATE items SET content='{}' WHERE id=?1",[&id]).unwrap();
        let fourth = WorkspaceManager::new(worker.clone(),Platform::Gtk);
        let incoming = fourth.initialize(3000).await.unwrap();
        assert_eq!(incoming.entity.id,id);
        let initial = Entity::included_workspace(DEFAULT_WORKSPACES[1].0,Platform::Gtk,0).unwrap();
        assert_eq!(incoming.entity.layout().unwrap(),EntityHead::from(initial).layout().unwrap());
        incoming.entity.validate().unwrap();
        fourth.release(&incoming).await;
        assert_eq!(sql.query_row("SELECT content FROM items WHERE id=?1",[&id],|row|row.get::<_,String>(0)).unwrap(),"{}");
    });
}

#[test]
fn concurrent_default_catalog_creation_retires_only_the_duplicate_seed() {
    struct RacingStore {
        worker: StoreWorker,
        race: Cell<bool>,
    }
    impl WorkspaceStore for RacingStore {
        async fn execute(&self, request: StoreRequest) -> Result<StoreResponse> {
            if matches!(request, StoreRequest::Commit { .. }) && self.race.replace(false) {
                let other = WorkspaceManager::new(self.worker.clone(), Platform::Gtk);
                other.initialize_catalog(1_000).await?;
            }
            self.worker.execute(request).await
        }
    }
    pollster::block_on(async {
        let directory = crate::test_support::temp_dir("defaults-race");
        let worker = StoreWorker::shared(&directory).unwrap();
        let m = WorkspaceManager::new(
            RacingStore {
                worker,
                race: Cell::new(true),
            },
            Platform::Gtk,
        );
        m.initialize_catalog(1_000).await.unwrap();
        assert_eq!(m.items().len(), 3);
        assert!(!m.has_failed_operation());
        assert!(
            matches!(m.store.execute(StoreRequest::Pending).await.unwrap(), StoreResponse::Pending(p) if p.is_empty())
        );
        let initial = m.initialize(2_000).await.unwrap();
        assert_eq!(initial.entity.id, DEFAULT_WORKSPACES[1].0);
        m.activate(initial);
        let prompt = m.form_prompt(&ManagerAction::New, None).unwrap();
        assert!(prompt.choices.is_empty() && prompt.choice_label.is_none());
        assert_eq!(prompt.name.as_deref(), Some("New Workspace"));
        m.close().await.unwrap();
        drop(m);
        std::fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn startup_reuses_existing_workspaces_before_creating_an_independent_copy() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let second = WorkspaceManager::new(m.store.worker.clone(), Platform::Gtk);
        let incoming = second.initialize(2_000).await.unwrap();
        assert_eq!(incoming.entity.id, DEFAULT_WORKSPACES[0].0);
        second.activate(incoming);
        let third = WorkspaceManager::new(m.store.worker.clone(), Platform::Gtk);
        let incoming = third.initialize(3_000).await.unwrap();
        assert_eq!(incoming.entity.id, DEFAULT_WORKSPACES[2].0);
        third.activate(incoming);
        assert_eq!(third.items().len(), 3);

        second.close().await.unwrap();
        let reopened = WorkspaceManager::new(m.store.worker.clone(), Platform::Gtk);
        let incoming = reopened.initialize(4_000).await.unwrap();
        assert_eq!(incoming.entity.id, DEFAULT_WORKSPACES[0].0);
        reopened.activate(incoming);
        assert_eq!(reopened.items().len(), 3);

        // Existing user workspaces, including legacy names, are preserved and
        // reused when all built-ins are busy.
        let mut source = m.item(&m.active_id().unwrap()).await.unwrap();
        let working = source.working.as_mut().unwrap();
        working.zen_mode = true;
        let custom = m
            .create_from_snapshot(source, "My Workspace", 5_000)
            .await
            .unwrap();
        let custom_id = custom.entity.id.clone();
        let custom_capture = custom.entity.capture().unwrap();
        m.release(&custom).await;
        let fourth = WorkspaceManager::new(m.store.worker.clone(), Platform::Gtk);
        fourth.initialize_catalog(6_000).await.unwrap();
        let incoming = fourth
            .prepare_startup(DEFAULT_WORKSPACES[1].0, 6_000)
            .await
            .unwrap();
        assert_eq!(incoming.entity.id, custom_id);
        assert_eq!(incoming.entity.capture().unwrap(), custom_capture);
        fourth.activate(incoming);
        assert_eq!(fourth.items().len(), 4);

        // Only an additional window with no free workspace needs a new copy.
        let fifth = WorkspaceManager::new(m.store.worker.clone(), Platform::Gtk);
        let incoming = fifth.initialize(7_000).await.unwrap();
        let copy_id = incoming.entity.id.clone();
        assert_ne!(copy_id, custom_id);
        assert_eq!(incoming.entity.metadata.name, "My Workspace Copy");
        assert_eq!(incoming.entity.capture().unwrap(), custom_capture);
        fifth.activate(incoming);
        assert_eq!(fifth.items().len(), 5);
        fifth.close().await.unwrap();
        let reopened_copy = WorkspaceManager::new(m.store.worker.clone(), Platform::Gtk);
        let incoming = reopened_copy.initialize(8_000).await.unwrap();
        assert_eq!(incoming.entity.id, copy_id);
        reopened_copy.activate(incoming);
        assert_eq!(reopened_copy.items().len(), 5);
        for manager in [&reopened, &third, &fourth, &reopened_copy] {
            manager.close().await.unwrap();
        }
    });
}

#[test]
fn startup_write_failure_does_not_switch_elsewhere_or_create_a_workspace() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        m.store.fail.set(true);
        let error = m
            .prepare_startup(DEFAULT_WORKSPACES[1].0, 2_000)
            .await
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::FailedWrite);
        m.refresh().await.unwrap();
        assert_eq!(m.items().len(), 3);
        assert_eq!(m.active_id().as_deref(), Some(DEFAULT_WORKSPACES[1].0));
        assert!(!m.has_failed_operation());
    });
}

#[test]
fn an_unreadable_working_field_keeps_the_workspace_available() {
    pollster::block_on(async {
        let f = Fixture::new();
        f.manager.close().await.unwrap();
        let unreadable = DEFAULT_WORKSPACES[0].0;
        let db = rusqlite::Connection::open(f.directory.join("workspaces.sqlite3")).unwrap();
        db.execute(
            "UPDATE items SET working='{\"zen_mode\":{}}' WHERE id=?1",
            [unreadable],
        )
        .unwrap();
        let m = WorkspaceManager::new(StoreWorker::shared(&f.directory).unwrap(), Platform::Gtk);
        let incoming = m.initialize(2_000).await.unwrap();
        assert_eq!(incoming.entity.id, DEFAULT_WORKSPACES[1].0);
        assert_eq!(m.items().len(), DEFAULT_WORKSPACES.len());
        assert!(!m.load(unreadable).await.unwrap().entity.working.unwrap().zen_mode);
        assert!(!m.in_memory());
        assert!(m.error().is_none());
        m.activate(incoming);
        m.close().await.unwrap();
    });
}

#[test]
fn default_catalog_is_protected_and_workspace_edits_survive_switching_and_restart() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        assert_eq!(m.items().len(), 3);
        assert_eq!(m.active_id().as_deref(), Some(DEFAULT_WORKSPACES[1].0));
        for (id, preset) in DEFAULT_WORKSPACES {
            let workspace = m.load(id).await.unwrap();
            assert_eq!(workspace.entity.metadata.name, preset.name());
            assert!(workspace.entity.metadata.builtin);
            assert_eq!(
                workspace.entity.capture().unwrap().history.layout(),
                &preset.layout(Platform::Gtk)
            );
            assert!(m.delete_item(id, None, 2_000).await.is_err());
            assert!(m.rename(id, "Renamed", "", 2_000).await.is_err());
            assert_eq!(m.load(id).await.unwrap().entity, workspace.entity);
            let details = m.details(&workspace, true, 2_000);
            assert!(
                !details
                    .actions
                    .iter()
                    .any(|a| matches!(a.action, ManagerAction::Rename(_)))
            );
            assert!(
                !details
                    .actions
                    .iter()
                    .any(|a| matches!(a.action, ManagerAction::Delete(_)) && a.enabled)
            );
        }
        let paint = DEFAULT_WORKSPACES[1].0;
        let mut capture = m.current().unwrap().capture().unwrap();
        let mut layout = capture.history.layout().clone();
        layout.header.size = layer_ui::HeaderSize::Large;
        capture.history.append(&layout, layer_ui::LayoutChange::Automatic);
        capture.working.zen_mode = true;
        m.observe(capture.clone(), 4_000);
        m.flush().await.unwrap();
        let incoming = m
            .prepare_switch(DEFAULT_WORKSPACES[2].0, 6_000)
            .await
            .unwrap();
        let outgoing = m.activate(incoming).unwrap();
        m.release(&outgoing).await;
        let restored = m.prepare_switch(paint, 7_000).await.unwrap();
        assert_eq!(restored.entity.metadata.name, "Paint");
        assert_eq!(
            restored.entity.capture().unwrap(),
            m.load(paint).await.unwrap().entity.capture().unwrap()
        );
        assert_eq!(restored.entity.capture().unwrap().working, capture.working);
        assert_eq!(restored.entity.capture().unwrap().history.layout(), &layout);
        let outgoing = m.activate(restored).unwrap();
        m.release(&outgoing).await;
        m.close().await.unwrap();
        let reopened =
            WorkspaceManager::new(StoreWorker::shared(&f.directory).unwrap(), Platform::Gtk);
        let incoming = reopened.initialize(8_000).await.unwrap();
        assert_eq!(incoming.entity.id, paint);
        assert_eq!(incoming.entity.metadata.name, "Paint");
        assert_eq!(incoming.entity.capture().unwrap().history.layout(), &layout);
        assert_eq!(incoming.entity.capture().unwrap().working, capture.working);
        assert_eq!(reopened.items().len(), 3);
        reopened.activate(incoming);
        reopened.close().await.unwrap();
    });
}

#[test]
fn included_workspace_history_restores_layout_but_respects_active_owners() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let id = m.active_id().unwrap();
        let mut capture = m.current().unwrap().capture().unwrap();
        let original = capture.history.layout().clone();
        let mut changed = original.clone();
        changed.bands[0].extent += 60.;
        capture.history.append(&changed, layer_ui::LayoutChange::Automatic);
        m.observe(capture.clone(), 2_000);
        m.flush().await.unwrap();
        let other =
            WorkspaceManager::new(StoreWorker::shared(&f.directory).unwrap(), Platform::Gtk);
        assert_eq!(other.prepare_switch(&id, 3_000).await.unwrap_err().kind, ErrorKind::OwnedElsewhere);
        let earlier = other.layout_revision(&id, "r0").await.unwrap();
        assert_eq!(earlier.layout, original);
        capture.history.append(&earlier.layout, layer_ui::LayoutChange::RestoredEarlier);
        m.observe(capture.clone(), 4_000);
        m.flush().await.unwrap();
        let restored = m.load(&id).await.unwrap();
        assert_eq!(
            restored.entity.capture().unwrap().history.layout(),
            &original
        );
        assert_eq!(restored.entity.capture().unwrap().history.head.undo.len(), 2);
        assert_eq!(restored.entity.capture().unwrap().working, capture.working);
        assert!(restored.entity.metadata.builtin);
        assert!(m.rename(&id, "Renamed", "", 5_000).await.is_err());
        assert!(m.delete_item(&id, None, 5_000).await.is_err());
    });
}

#[test]
fn close_retains_ownership_until_release_is_acknowledged_and_can_be_retried() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let id = m.active_id().unwrap();
        let claim = m.current_record().unwrap().claim;
        m.store.fail_release.set(true);
        assert!(m.close().await.is_err());
        assert_eq!(m.current_record().unwrap().claim, claim);
        assert!(m.load(&id).await.unwrap().claim.is_some());
        m.store.fail_release.set(false);
        m.close().await.unwrap();
        assert!(m.load(&id).await.unwrap().claim.is_none());
        assert!(m.current_record().unwrap().claim.is_none());
        m.revalidate_owner(2_000).await.unwrap();
        assert!(m.load(&id).await.unwrap().claim.is_some());
    });
}

#[test]
fn resumed_owner_revalidates_without_losing_dirty_edits_or_overwriting_successors() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let id = m.active_id().unwrap();
        let mut capture = m.current().unwrap().capture().unwrap();
        capture.working.zen_mode = true;
        m.observe(capture.clone(), 2_000);
        f.expire_lease(&id);
        m.revalidate_owner(1).await.unwrap();
        assert!(m.dirty());
        assert_eq!(m.current().unwrap().working, Some(capture.working.clone()));
        assert_eq!(
            m.current_record().unwrap().claim.unwrap().fence,
            1,
            "a suspended native window retains its kernel lock and fence"
        );
        m.flush().await.unwrap();
        f.expire_lease(&id);
        let held = m.current_record().unwrap().claim.unwrap();
        m.store
            .worker
            .request(StoreRequest::Release {
                id: id.clone(),
                owner: held.owner,
                fence: held.fence.to_string(),
            })
            .await
            .unwrap();
        let other = Owner::fresh();
        let StoreResponse::Entity(successor) = m
            .store
            .worker
            .request(StoreRequest::Claim {
                id: id.clone(),
                owner: other.clone(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        let mut working = capture.working.clone();
        working.zen_mode = false;
        m.store
            .worker
            .request(StoreRequest::Commit {
                batch: CommitBatch::prepare(
                    other.clone(),
                    vec![update(&successor, None, None, None, Some(working)).unwrap()],
                )
                .unwrap(),
            })
            .await
            .unwrap();
        let Revalidated::Contended { workspace, holder } = m.revalidate_owner(1).await.unwrap() else {
            panic!("active peer claim reports Contended");
        };
        assert_eq!(workspace, id);
        assert_eq!(holder.owner, other);
        assert_eq!(m.current().unwrap().working, Some(capture.working.clone()));
        m.store
            .worker
            .request(StoreRequest::Release {
                id: id.clone(),
                owner: other,
                fence: successor.claim.unwrap().fence.to_string(),
            })
            .await
            .unwrap();
        let Revalidated::Adopt { incoming, .. } = m.revalidate_owner(1).await.unwrap() else {
            panic!("clean resumed owner adopts successor changes");
        };
        assert!(!incoming.entity.working.as_ref().unwrap().zen_mode);
        m.release(&incoming).await;
        let mut dirty_capture = capture.clone();
        dirty_capture.working.zen_mode = true;
        let mut dirty_layout = dirty_capture.history.layout().clone();
        dirty_layout.canvas_bar = !dirty_layout.canvas_bar;
        dirty_capture.history.append(&dirty_layout, layer_ui::LayoutChange::CanvasBar);
        m.observe(dirty_capture.clone(), 2_500);
        assert_eq!(
            m.revalidate_owner(1).await.unwrap_err().kind,
            ErrorKind::Conflict
        );
        let recovered = m
            .save_as_new(dirty_capture.clone(), "Recovered", 3_000)
            .await
            .unwrap();
        assert_ne!(recovered.entity.id, id);
        assert_eq!(recovered.entity.working, Some(dirty_capture.working));
        assert!(!m.load(&id).await.unwrap().entity.working.unwrap().zen_mode);
    });
}

#[test]
fn expired_owner_resolves_a_committed_save_before_reacquiring_its_claim() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let id = m.active_id().unwrap();
        let mut capture = m.current().unwrap().capture().unwrap();
        capture.working.zen_mode = true;
        m.observe(capture.clone(), 2_000);
        let mut editing = layer_ui::EditingState::default();
        editing.colors.set_rgba([0.2, 0.3, 0.4, 1.]).unwrap();
        m.observe_editing(editing.clone());
        m.store.lose_reply.set(true);
        m.store.block_receipts.set(true);
        assert!(m.save_once().await.is_err());
        assert!(m.dirty());
        m.store.block_receipts.set(false);
        f.expire_lease(&id);
        m.revalidate_owner(1).await.unwrap();
        assert!(!m.dirty());
        m.load_editing().await.unwrap();
        assert_eq!(m.editing(), Some(Box::new(editing)));
        assert!(m.error().is_none());
        assert_eq!(m.current().unwrap().working, Some(capture.working));
    });
}

#[test]
fn failed_named_creation_retries_its_identity_and_keeps_later_outgoing_edits() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let outgoing = m.active_id().unwrap();
        let before = m.items().len();
        m.store.lose_reply.set(true);
        m.store.block_receipts.set(true);
        assert!(m.create_workspace("Pending Creation", 2_000).await.is_err());
        assert!(m.has_failed_operation());
        assert_eq!(m.active_id(), Some(outgoing.clone()));
        let mut capture = m.current().unwrap().capture().unwrap();
        capture.working.zen_mode = true;
        m.observe(capture, 3_000);
        m.store.block_receipts.set(false);
        let incoming = m.retry_failed_operation().await.unwrap().unwrap();
        m.activate(incoming);
        assert_eq!(m.active_name().as_deref(), Some("Pending Creation"));
        assert_eq!(
            m.switcher_ids()
                .iter()
                .filter(|id| Some(*id) == m.active_id().as_ref())
                .count(),
            1
        );
        assert_eq!(m.items().len(), before + 1);
        assert!(!m.has_failed_operation());
        assert!(m.error().is_none());
        assert!(
            m.load(&outgoing)
                .await
                .unwrap()
                .entity
                .working
                .unwrap()
                .zen_mode
        );
        assert!(!m.current().unwrap().working.unwrap().zen_mode);
        m.store.fail.set(true);
        assert!(
            m.save_toolbar(layer_ui::Panel::Toolbar, "Pending Toolbar", 4_000)
                .await
                .is_err()
        );
        assert!(m.has_failed_operation());
        m.store.fail.set(false);
        m.retry_failed_operation().await.unwrap();
        assert_eq!(
            m.items()
                .iter()
                .filter(|i| i.metadata.name == "Pending Toolbar")
                .count(),
            1
        );
    });
}

#[test]
fn immediate_receipt_recovery_prevents_duplicate_named_actions() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let before = m.items().len();
        m.store.lose_reply.set(true);
        let incoming = m.create_workspace("Accepted Once", 2_000).await.unwrap();
        assert_eq!(incoming.entity.metadata.name, "Accepted Once");
        assert_eq!(m.items().len(), before + 1);
        assert!(!m.has_failed_operation());
    });
}

#[test]
fn interrupted_publication_recovers_after_reopen_and_cancels_delayed_delivery_atomically() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let mut capture = m.current().unwrap().capture().unwrap();
        capture.working.zen_mode = true;
        m.observe(capture, 2_000);
        let sql = rusqlite::Connection::open(f.directory.join("workspaces.sqlite3")).unwrap();
        sql.execute_batch("CREATE TRIGGER interrupt_creation BEFORE INSERT ON items WHEN NEW.name='Interrupted Copy' BEGIN SELECT RAISE(ABORT,'interrupted publication'); END;").unwrap();
        m.flush().await.unwrap();
        let source = m.item(&m.active_id().unwrap()).await.unwrap();
        assert!(
            m.create_from_snapshot(source, "Interrupted Copy", 3_000)
                .await
                .is_err()
        );
        let StoreResponse::Pending(pending) =
            m.store.worker.request(StoreRequest::Pending).await.unwrap()
        else {
            panic!()
        };
        let original = pending
            .iter()
            .find(|b| {
                b.writes.iter().any(|w| {
                    w.metadata
                        .as_ref()
                        .is_some_and(|m| m.name == "Interrupted Copy")
                })
            })
            .unwrap()
            .clone();
        sql.execute_batch("DROP TRIGGER interrupt_creation; UPDATE items SET owner=NULL,epoch=NULL,lease_until=NULL;").unwrap();
        let reopened = WorkspaceManager::new(m.store.worker.clone(), Platform::Gtk);
        let incoming = reopened.initialize(4_000).await.unwrap();
        reopened.activate(incoming);
        let choices = reopened.interrupted_changes(4_000).await.unwrap();
        assert!(choices.iter().any(|(id, _)| id == &original.operation_id));
        let before = reopened.items().len();
        sql.execute_batch("CREATE TRIGGER interrupt_recovery BEFORE INSERT ON receipts BEGIN SELECT RAISE(ABORT,'interrupted recovery'); END;").unwrap();
        assert!(
            reopened
                .recover_interrupted(&original.operation_id, 5_000)
                .await
                .is_err()
        );
        assert_eq!(
            sql.query_row(
                "SELECT count(*) FROM cancelled_operations WHERE id=?1",
                [&original.operation_id],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        reopened.refresh().await.unwrap();
        assert_eq!(reopened.items().len(), before);
        sql.execute_batch("DROP TRIGGER interrupt_recovery;")
            .unwrap();
        let recovered = reopened.retry_failed_operation().await.unwrap().unwrap();
        assert_eq!(recovered.entity.metadata.name, "Interrupted Copy Recovered");
        assert!(recovered.entity.working.as_ref().unwrap().zen_mode);
        assert_ne!(recovered.entity.id, original.writes[0].id);
        assert_eq!(reopened.items().len(), before + 1);
        assert_eq!(
            m.store
                .worker
                .request(StoreRequest::Commit {
                    batch: original.clone()
                })
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Conflict
        );
        assert!(
            reopened
                .interrupted_changes(6_000)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(reopened.load(&original.writes[0].id).await.is_err());
    });
}

#[test]
fn manager_recovery_library_and_backup_round_trip() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let painting = m.create_workspace("Painting", 3_000).await.unwrap();
        m.activate(painting.clone());
        let original = painting.entity.capture().unwrap().history.layout().clone();
        let mut capture = painting.entity.capture().unwrap();
        let mut changed = original.clone();
        changed.bands[0].extent += 80.;
        capture.history.append(&changed, layer_ui::LayoutChange::Automatic);
        capture.working.zen_mode = true;
        capture.working.zen_mode = true;
        m.observe(capture.clone(), 4_000);
        let details = m.details(&m.current_record().unwrap(), true, 6_000);
        assert_eq!(
            details
                .actions
                .iter()
                .map(|a| a.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Current workspace", "Rename…", "Export…", "Delete…"]
        );
        let starting = m.current().unwrap().starting_layout(Platform::Gtk).unwrap();
        capture.history.append(&starting, layer_ui::LayoutChange::Restored);
        m.observe(capture.clone(), 8_000);
        m.flush().await.unwrap();
        let reset = m.load(&painting.entity.id).await.unwrap();
        let reset_capture = reset.entity.capture().unwrap();
        assert_eq!(reset_capture.history.layout(), &original);
        assert_eq!(reset_capture.working, capture.working);
        m.activate(reset);
        let mut recovered = m.current().unwrap().capture().unwrap();
        let previous = m.layout_revision(&painting.entity.id, recovered.history.target(false).unwrap()).await.unwrap();
        assert!(recovered.history.navigate(false, previous));
        assert_eq!(recovered.history.layout(), &changed);
        m.observe(recovered.clone(), 9_000);
        m.flush().await.unwrap();
        let source = m.item(&painting.entity.id).await.unwrap();
        #[derive(Debug)]
        struct MemImport(Vec<u8>);
        impl ImportSource for MemImport {
            fn read_bounded(&self, limit: usize) -> std::result::Result<Vec<u8>, StoreError> {
                if self.0.len() > limit { return Err(StoreError::invalid("The package exceeds the supported size.")); }
                Ok(self.0.clone())
            }
        }
        let handle = |b: &[u8]| ImportPayload::Handle(std::sync::Arc::new(MemImport(b.to_vec())));
        let bytes = export_package(&source).unwrap();
        let restored = m.import_workspace_payload_detailed(handle(&bytes), 10_000).await.unwrap().0;
        assert_ne!(restored.entity.id, source.id);
        assert_ne!(restored.entity.metadata.name, source.metadata.name);
        assert_eq!(restored.entity.working, source.working);
        let mut backup = restored.entity.capture().unwrap();
        assert_eq!(backup.history.layout(), &changed);
        let next = m.layout_revision(&restored.entity.id, backup.history.target(true).unwrap()).await.unwrap();
        assert!(backup.history.navigate(true, next));
        assert_eq!(backup.history.layout(), &original);
        let ItemContent::Workspace { history: copied, .. } = m.item(&restored.entity.id).await.unwrap().content else { panic!() };
        let ItemContent::Workspace { history: kept, .. } = source.content else { panic!() };
        assert_eq!(copied.revisions.len(), kept.revisions.len());
        assert!(copied.revisions.keys().all(|id| !kept.revisions.contains_key(id)));
        let HeadContent::Workspace { baseline, .. } = &restored.entity.content else {
            panic!()
        };
        assert_eq!(baseline.as_ref(), &original);
        m.release(&restored).await;
        let toolbar_panel = original
            .panels
            .iter()
            .find(|p| p.id.kind() == layer_ui::PanelKind::Tiles)
            .unwrap()
            .id;
        let library = m
            .save_toolbar(toolbar_panel, "Reusable Tools", 14_000)
            .await
            .unwrap();
        let library_entity = m.item(&library).await.unwrap();
        for (ids, valid) in [([1, 2], true), ([u32::MAX - 1, 2], true),
            ([u32::MAX, 2], false), ([0, 2], false), ([1, 1], false)] {
            let mut candidate = library_entity.clone();
            let ItemContent::Toolbar { definition } = &mut candidate.content else { panic!() };
            for (tile, id) in definition.tiles.iter_mut().zip(ids) { tile.id = id; }
            assert_eq!(export_package(&candidate).is_ok(), valid, "tile identities {ids:?}");
        }
        let toolbar_bytes = export_package(&library_entity).unwrap();
        let imported_library = m
            .import_reusable_payload_detailed(handle(&toolbar_bytes), PackageKind::Toolbar, 15_000)
            .await
            .unwrap()
            .0;
        assert_eq!(
            m.load(&imported_library)
                .await
                .unwrap()
                .entity
                .metadata
                .name,
            "Reusable Tools (2)"
        );
        m.delete_item(&library, None, 16_000).await.unwrap();
        assert_eq!(
            m.load(&library).await.unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            m.current().unwrap().capture().unwrap().history.layout(),
            &changed
        );
    });
}

#[test]
fn package_validation_and_failed_publication_never_expose_partial_imports() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let bytes = export_package(&m.item(&m.active_id().unwrap()).await.unwrap()).unwrap();
        let before = m.items().len();
        #[derive(Debug)]
        struct MemImport(Vec<u8>);
        impl ImportSource for MemImport {
            fn read_bounded(&self, limit: usize) -> std::result::Result<Vec<u8>, StoreError> {
                if self.0.len() > limit { return Err(StoreError::invalid("The package exceeds the supported size.")); }
                Ok(self.0.clone())
            }
        }
        let handle = |b: &[u8]| ImportPayload::Handle(std::sync::Arc::new(MemImport(b.to_vec())));
        let mut corrupt: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let components = corrupt["components"].as_object_mut().unwrap();
        let key = components.keys().next().unwrap().clone();
        components[&key] = "corrupt component".into();
        assert!(
            m.import_workspace_payload_detailed(handle(&serde_json::to_vec(&corrupt).unwrap()), 2_000)
                .await
                .is_err()
        );
        let mut missing: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        missing["components"].as_object_mut().unwrap().remove(&key);
        assert!(
            import_package(
                &serde_json::to_vec(&missing).unwrap(),
                PackageKind::WorkspaceBackup,
                2_000
            )
            .is_err()
        );
        let mut newer: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        newer["version"] = 99.into();
        assert!(import_package(&serde_json::to_vec(&newer).unwrap(),PackageKind::WorkspaceBackup,2000).is_ok());
        newer["version"] = "invalid".into();
        assert_eq!(
            import_package(
                &serde_json::to_vec(&newer).unwrap(),
                PackageKind::WorkspaceBackup,
                2_000
            )
            .unwrap_err()
            .kind,
            ErrorKind::UnsupportedSchema
        );
        m.store.fail.set(true);
        assert!(m.import_workspace_payload_detailed(handle(&bytes), 2_000).await.is_err());
        m.store.fail.set(false);
        m.refresh().await.unwrap();
        assert_eq!(m.items().len(), before);
        assert_eq!(m.active_name().as_deref(), Some("Paint"));
        assert!(m.import_workspace_payload_detailed(handle(&bytes), 2_000).await.is_ok());
    });
}

#[test]
fn duplication_switching_and_original_baselines_are_independent() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        assert_eq!(m.active_name().as_deref(), Some("Paint"));
        let initial = m.current().unwrap();
        let mut capture = initial.capture().unwrap();
        let mut layout = capture.history.layout().clone();
        layout.bands[0].extent += 100.;
        capture.history.append(&layout, layer_ui::LayoutChange::Automatic);
        capture.working.zen_mode = true;
        capture.working.zen_mode = true;
        m.observe(capture.clone(), 2_000);
        m.flush().await.unwrap();
        let duplicate = m
            .create_from_snapshot(m.item(&initial.id).await.unwrap(), "Experiment", 4_000)
            .await
            .unwrap();
        assert_eq!(
            duplicate.entity.capture().unwrap().history.layout().phone_grid,
            capture.history.layout().phone_grid
        );
        let revisions = |entity: Entity| match entity.content {
            ItemContent::Workspace { history, .. } => history.revisions.len(),
            ItemContent::Toolbar { .. } => 0,
        };
        assert_eq!(revisions(m.item(&duplicate.entity.id).await.unwrap()), 2);
        assert_eq!(duplicate.entity.capture().unwrap().working, capture.working);
        let HeadContent::Workspace { baseline, .. } = &duplicate.entity.content else {
            unreachable!()
        };
        let HeadContent::Workspace {
            baseline: original, ..
        } = initial.content
        else {
            unreachable!()
        };
        assert_eq!(baseline, &original);
        let outgoing = m.activate(duplicate).unwrap();
        m.release(&outgoing).await;
        let original = m.prepare_switch(&initial.id, 6_000).await.unwrap();
        assert_eq!(original.entity.capture().unwrap().working, capture.working);
        assert_eq!(revisions(m.item(&original.entity.id).await.unwrap()), 2);
        m.close().await.unwrap();
    });
}

#[test]
fn failed_outgoing_save_prevents_switch_and_retains_accepted_edits_for_retry() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let source = m.current().unwrap();
        let target = m.create_workspace("Inking", 2_000).await.unwrap();
        m.release(&target).await;
        let mut working = source.working.unwrap();
        working.zen_mode = true;
        m.observe_working(working.clone());
        m.store.fail.set(true);
        assert!(m.prepare_switch(&target.entity.id, 3_000).await.is_err());
        assert_eq!(m.active_id().as_deref(), Some(source.id.as_str()));
        assert!(m.dirty());
        assert_eq!(m.current().unwrap().working, Some(working.clone()));
        m.store.fail.set(false);
        let mut latest = working;
        latest.zen_mode = false;
        m.observe_working(latest.clone());
        m.flush().await.unwrap();
        assert!(!m.dirty());
        assert!(m.error().is_none());
        assert_eq!(
            m.load(&source.id).await.unwrap().entity.working,
            Some(latest)
        );
        let missing = m.prepare_switch("missing", 4_000).await.unwrap_err();
        assert_eq!(missing.kind, ErrorKind::NotFound);
        assert_eq!(m.active_id().as_deref(), Some(source.id.as_str()));
        m.close().await.unwrap();
    });
}
#[test]
fn late_save_completion_keeps_newer_dirty_values_and_unrelated_errors() {
    let f = Fixture::new();
    let m = &f.manager;
    let mut working = m.current().unwrap().working.unwrap();
    working.zen_mode = true;
    m.observe_working(working.clone());
    let mut editing = layer_ui::EditingState::default();
    m.observe_editing(editing.clone());
    let (open, gate) = async_channel::bounded(1);
    *m.store.gate.borrow_mut() = Some(gate);
    let mut saving = Box::pin(m.save_once());
    let mut context = Context::from_waker(Waker::noop());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !m.store.waiting.get() {
        assert!(saving.as_mut().poll(&mut context).is_pending());
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let pending = m.state.borrow().pending.clone().unwrap();
    let saved = m.current_record().unwrap();
    assert!(m.set_localization(layer_ui::Localizer::shared(layer_ui::UiLanguage::Japanese)));
    assert!(m.saving());
    assert_eq!(serde_json::to_value(&m.state.borrow().pending.as_ref().unwrap().batch).unwrap(), serde_json::to_value(&pending.batch).unwrap());
    assert_eq!(m.state.borrow().pending.as_ref().unwrap().snapshot, pending.snapshot);
    assert_eq!(m.current_record().unwrap().claim, saved.claim);
    assert_eq!(m.current_record().unwrap().generations, saved.generations);
    assert_eq!(m.current().unwrap().working, Some(working.clone()));
    editing.colors.set_rgba([0.3, 0.4, 0.5, 1.]).unwrap();
    m.observe_editing(editing.clone());
    working.zen_mode = false;
    m.observe_working(working.clone());
    let newer_error = StoreError::new(ErrorKind::Conflict, "Ownership needs revalidation");
    m.set_error(newer_error.clone());
    open.try_send(()).unwrap();
    pollster::block_on(saving).unwrap();
    assert!(m.dirty());
    assert_eq!(m.error(), Some(newer_error));
    assert_eq!(m.current().unwrap().working, Some(working.clone()));
    pollster::block_on(m.save_once()).unwrap();
    pollster::block_on(m.load_editing()).unwrap();
    assert_eq!(m.editing(), Some(Box::new(editing)));
    assert_eq!(
        pollster::block_on(m.load(&m.active_id().unwrap()))
            .unwrap()
            .entity
            .working,
        Some(working)
    );
    pollster::block_on(m.close()).unwrap();
}

#[test]
fn switcher_preferences_survive_restart_and_do_not_edit_or_claim_workspaces() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        m.refresh_switcher().await.unwrap();
        let defaults = DEFAULT_WORKSPACES.map(|(id, _)| id.to_string()).to_vec();
        assert_eq!(m.switcher_ids(), defaults);
        let initial = m.current_record().unwrap();
        let other =
            WorkspaceManager::new(StoreWorker::shared(&f.directory).unwrap(), Platform::Gtk);
        other.refresh().await.unwrap();
        other.refresh_switcher().await.unwrap();
        // Reordering a workspace held by another window needs no workspace lease.
        other
            .edit_switcher(SwitcherEdit::Move {
                id: defaults[1].clone(),
                before: Some(defaults[0].clone()),
            })
            .await
            .unwrap();
        m.edit_switcher(SwitcherEdit::Toggle {
            id: defaults[2].clone(),
        })
        .await
        .unwrap();
        assert_eq!(m.switcher_ids(), [defaults[1].clone(), defaults[0].clone()]);
        assert_eq!(m.load(&initial.entity.id).await.unwrap(), initial);
        assert!(!m.dirty());
        assert!(other.active_id().is_none());
        let row_ids = m
            .rows(ManagerPage::Workspaces, "", 10_000)
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>();
        assert_eq!(
            row_ids,
            [
                defaults[1].clone(),
                defaults[0].clone(),
                defaults[2].clone()
            ]
        );
        let custom = m
            .create_workspace("Sketching", 11_000)
            .await
            .unwrap();
        m.release(&custom).await;
        assert!(m.switcher_ids().contains(&custom.entity.id));
        m.edit_switcher(SwitcherEdit::Show {
            id: custom.entity.id.clone(),
            visible: true,
        })
        .await
        .unwrap();
        m.edit_switcher(SwitcherEdit::Show {
            id: custom.entity.id.clone(),
            visible: true,
        })
        .await
        .unwrap();
        assert_eq!(m.switcher_ids().last(), Some(&custom.entity.id));
        assert_eq!(m.switcher_ids().len(), 3);
        let pins = m.switcher_ids();
        // Hidden rows can move anywhere without becoming visible in the bar.
        m.edit_switcher(SwitcherEdit::Move {
            id: defaults[2].clone(),
            before: Some(defaults[1].clone()),
        })
        .await
        .unwrap();
        assert_eq!(m.workspace_ids()[0], defaults[2]);
        assert_eq!(m.switcher_ids(), pins);
        assert_eq!(m.load(&initial.entity.id).await.unwrap(), initial);

        let reopened =
            WorkspaceManager::new(StoreWorker::shared(&f.directory).unwrap(), Platform::Gtk);
        reopened.refresh().await.unwrap();
        reopened.refresh_switcher().await.unwrap();
        assert_eq!(reopened.switcher_ids(), m.switcher_ids());
        assert_eq!(reopened.workspace_ids(), m.workspace_ids());
        for id in reopened.switcher_ids() {
            reopened
                .edit_switcher(SwitcherEdit::Show { id, visible: false })
                .await
                .unwrap();
        }
        m.refresh_switcher().await.unwrap();
        assert!(m.switcher_ids().is_empty());
        assert!(
            matches!(m.store.execute(StoreRequest::Switcher).await.unwrap(), StoreResponse::Switcher(Some(ids)) if ids.is_empty())
        );
        // Failed publication keeps the acknowledged configuration available.
        assert!(
            m.store
                .execute(StoreRequest::UpdateSwitcher {
                    expected: None,
                    ids: defaults.clone()
                })
                .await
                .is_err()
        );
        assert!(
            m.store
                .execute(StoreRequest::UpdateSwitcher {
                    expected: Some(vec![]),
                    ids: vec![defaults[0].clone(), defaults[0].clone()]
                })
                .await
                .is_err()
        );
        assert!(
            m.store
                .execute(StoreRequest::UpdateSwitcher {
                    expected: Some(vec![]),
                    ids: vec!["missing".into()]
                })
                .await
                .is_err()
        );
        assert!(
            matches!(m.store.execute(StoreRequest::Switcher).await.unwrap(), StoreResponse::Switcher(Some(ids)) if ids.is_empty())
        );
        m.close().await.unwrap();
    });
}

#[test]
fn editing_only_save_retries_and_loads_without_advancing_layout_generations() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let record = m.current_record().unwrap();
        let mut editing = layer_ui::EditingState::default();
        editing.tools.set_override(editing.preset, "size", 91., &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        editing.colors.set_rgba([0.4, 0.2, 0.7, 1.]).unwrap();
        m.observe_editing(editing.clone());
        m.store.lose_reply.set(true);
        m.store.block_receipts.set(true);
        assert!(m.save_once().await.is_err());
        assert!(m.dirty());
        m.store.block_receipts.set(false);
        m.flush().await.unwrap();
        assert!(!m.dirty());
        assert_eq!(m.current_record().unwrap(), record);
        let reopened = WorkspaceManager::new(m.store.worker.clone(), Platform::Gtk);
        reopened.load_editing().await.unwrap();
        assert_eq!(reopened.editing(), Some(Box::new(editing)));
    });
}

#[test]
fn interrupted_editing_recovers_without_creating_a_workspace() {
    pollster::block_on(async {
        let f = Fixture::new();
        let m = &f.manager;
        let mut editing = layer_ui::EditingState::default();
        editing.tools.set_override(editing.preset, "size", 91., &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let mut batch = CommitBatch::prepare(Owner::fresh(), vec![]).unwrap();
        batch.editing_json = Some(serde_json::to_string(&editing).unwrap());
        batch.editing_fields = Some(vec!["/tools/overrides/2/size".into()]);
        let sql = rusqlite::Connection::open(f.directory.join("workspaces.sqlite3")).unwrap();
        sql.execute_batch("CREATE TRIGGER interrupt_editing BEFORE INSERT ON editing BEGIN SELECT RAISE(ABORT,'interrupted editing'); END;").unwrap();
        assert!(m.store.worker.request(StoreRequest::Commit { batch: batch.clone() }).await.is_err());
        assert!(m.interrupted_changes(3000).await.unwrap().iter().any(|(id, _)| id == &batch.operation_id));
        let count = m.items().len();
        sql.execute_batch("DROP TRIGGER interrupt_editing;").unwrap();
        let mut other = layer_ui::EditingState::default();
        other.colors.set_rgba([0.4,0.2,0.7,1.]).unwrap();
        m.observe_editing(other.clone());
        m.flush().await.unwrap();
        assert!(m.recover_interrupted(&batch.operation_id, 4000).await.unwrap().is_none());
        editing.colors = other.colors;
        assert_eq!(m.editing(), Some(Box::new(editing)));
        assert_eq!(m.items().len(), count);
        assert!(m.interrupted_changes(5000).await.unwrap().is_empty());
    });
}
