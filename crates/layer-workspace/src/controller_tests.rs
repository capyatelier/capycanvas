use crate::*;
use layer_ui::{Localizer, Platform, UiAction, UiLanguage};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

type SignalMap = std::collections::BTreeMap<String, (Arc<dyn Fn() + Send + Sync>, Vec<OwnerSignal>)>;
#[derive(Default)]
struct Backend {
    database: RefCell<BrowserDatabase>,
    now: Cell<u64>,
    fail: Cell<bool>,
    fail_receipt: Cell<bool>,
    fail_preferences: Cell<bool>,
    lose_reply: Cell<bool>,
    deliveries: RefCell<Vec<String>>,
    loads: RefCell<Vec<String>>,
    claims: RefCell<Vec<String>>,
    releases: RefCell<Vec<String>>,
    load_gate: RefCell<Option<async_channel::Receiver<()>>>,
    claim_gate: RefCell<Option<async_channel::Receiver<()>>>,
    release_gate: RefCell<Option<async_channel::Receiver<()>>>,
    editing_gate: RefCell<Option<async_channel::Receiver<()>>>,
    commit_gate: RefCell<Option<async_channel::Receiver<()>>>,
    switcher_gate: RefCell<Option<async_channel::Receiver<()>>>,
    order_gate: RefCell<Option<async_channel::Receiver<()>>>,
    fail_renew: RefCell<Option<ErrorKind>>,
    drop_signals: Cell<bool>,
    signals: RefCell<SignalMap>,
    live: RefCell<Option<Vec<String>>>,
    holder_watches: RefCell<Vec<(String, async_channel::Sender<()>)>>,
}
impl Backend {
    fn unlock(&self, owner: &Owner) {
        if let Some(live) = self.live.borrow_mut().as_mut() { live.retain(|id| *id != owner.id); }
        self.holder_watches.borrow_mut().retain(|(id, _)| *id != owner.id);
    }
    fn watching(&self) -> usize { self.holder_watches.borrow().iter().filter(|(_, watch)| !watch.is_closed()).count() }
    fn broadcast(&self, except: Option<&str>, signal: OwnerSignal) {
        if self.drop_signals.get() { return; }
        let wakes: Vec<_> = {
            let mut map = self.signals.borrow_mut();
            map.iter_mut()
                .filter(|(id, _)| except != Some(id.as_str()))
                .map(|(_, (wake, q))| {
                    q.push(signal.clone());
                    wake.clone()
                })
                .collect()
        };
        for wake in wakes { wake(); }
    }
}
#[derive(Clone)]
struct Store(Rc<Backend>);
impl WorkspaceStore for Store {
    fn retire_owner(&self, owner: &Owner) {
        self.0.signals.borrow_mut().remove(&owner.id);
    }
    fn watch_signals(&self, owner: &Owner, wake: Arc<dyn Fn() + Send + Sync>) {
        self.0.signals.borrow_mut()
            .entry(owner.id.clone())
            .and_modify(|s| s.0 = wake.clone())
            .or_insert((wake, Vec::new()));
    }
    fn drain_signals(&self, owner: &Owner) -> Vec<OwnerSignal> {
        self.0.signals.borrow_mut().get_mut(&owner.id).map(|s| std::mem::take(&mut s.1)).unwrap_or_default()
    }
    fn send_signal(&self, from: &Owner, signal: OwnerSignal) {
        self.0.broadcast(Some(&from.id), signal);
    }
    async fn holder_changed(&self, _: String, holder: Claim) -> Result<(), StoreError> {
        let Some(live) = self.0.live.borrow().clone() else { return std::future::pending().await };
        let (watch, changed) = async_channel::bounded::<()>(1);
        if live.contains(&holder.owner.id) { self.0.holder_watches.borrow_mut().push((holder.owner.id, watch)); } else { drop(watch); }
        let _ = changed.recv().await;
        Ok(())
    }
    async fn execute(&self, request: StoreRequest) -> Result<StoreResponse, StoreError> {
        if let Some(live) = self.0.live.borrow().as_ref() { self.0.database.borrow_mut().release_unlocked(live, self.0.now.get()); }
        let editing = matches!(request, StoreRequest::Editing {..});
        if matches!(request, StoreRequest::UpdateWorkspaceOrder { .. }) {
            let gate = self.0.order_gate.borrow_mut().take();
            if let Some(gate) = gate { let _ = gate.recv().await; }
        }
        if self.0.fail_preferences.get() && matches!(request, StoreRequest::UpdateSwitcher { .. } | StoreRequest::UpdateWorkspaceOrder { .. }) {
            return Err(StoreError::new(ErrorKind::StorageFull, "Storage full"));
        }
        if let StoreRequest::Load { id } = &request {
            self.0.loads.borrow_mut().push(id.clone());
            let gate = self.0.load_gate.borrow_mut().take();
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
        }
        if let StoreRequest::Claim { id, .. } = &request {
            self.0.claims.borrow_mut().push(id.clone());
            let gate = self.0.claim_gate.borrow_mut().take();
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
        }
        if let StoreRequest::Release { id, .. } = &request {
            self.0.releases.borrow_mut().push(id.clone());
            let gate = self.0.release_gate.borrow_mut().take();
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
        }
        if matches!(request, StoreRequest::Renew { .. })
            && let Some(kind) = self.0.fail_renew.borrow().clone()
        {
            return Err(StoreError::new(kind, "Renewal failed"));
        }
        if matches!(request, StoreRequest::Switcher) {
            let gate = self.0.switcher_gate.borrow_mut().take();
            if let Some(gate) = gate { let _ = gate.recv().await; }
        }
        let commit = matches!(request, StoreRequest::Commit { .. });
        if commit {
            let gate = self.0.commit_gate.borrow_mut().take();
            if let Some(gate) = gate { let _ = gate.recv().await; }
        }
        if let StoreRequest::Commit { batch } = &request {
            self.0
                .deliveries
                .borrow_mut()
                .push(batch.operation_id.clone());
            self.0.database.borrow_mut().prepare_delivery(batch)?;
        }
        if (self.0.fail.get() && (commit || matches!(request, StoreRequest::Receipt { .. })))
            || (self.0.fail_receipt.get() && matches!(request, StoreRequest::Receipt { .. }))
        {
            return Err(StoreError::new(ErrorKind::StorageFull, "Storage full"));
        }
        let released = match &request {
            StoreRequest::Release { id, owner, fence } => {
                fence.parse::<u64>().ok().map(|fence| (id.clone(), owner.clone(), fence))
            }
            _ => None,
        };
        let result = self
            .0
            .database
            .borrow_mut()
            .execute(request, self.0.now.get());
        if result.is_ok() && let Some((id, owner, fence)) = released {
            let sender_id = owner.id.clone();
            self.0.broadcast(Some(&sender_id), OwnerSignal::Released { id, owner, fence });
        }
        if editing {
            let gate = self.0.editing_gate.borrow_mut().take();
            if let Some(gate) = gate { let _ = gate.recv().await; }
        }
        if commit && self.0.lose_reply.replace(false) {
            return Err(StoreError::new(
                ErrorKind::Unavailable,
                "Lost acknowledgement",
            ));
        }
        result
    }
}
#[test]
fn workspace_pins_remain_available_during_inline_rename_publication() {
    let mut f = Fixture::new();
    let custom = f.controller.manager.items().into_iter().find(|item| !item.metadata.builtin).unwrap().id;
    f.input(serde_json::json!({"type":"switch","id":DEFAULT_WORKSPACES[0].0}));
    f.save();
    let active = f.controller.manager.active_id();
    let order = f.controller.manager.workspace_ids();
    let photo = "builtin:workspace:photographer";
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    f.input(serde_json::json!({"type":"select","id":photo}));
    let preview = f.host.session.state().workspace.layout.clone();
    f.input(serde_json::json!({"type":"form","action":{"type":"rename","value":custom}}));
    let (release, gate) = async_channel::bounded(1);
    *f.backend.commit_gate.borrow_mut() = Some(gate);
    f.input(serde_json::json!({"type":"submit","name":"Renamed While Unpinning"}));
    assert!(f.controller.view.busy);
    let pin = f.controller.view.rows.iter().find(|row| row.id == photo).unwrap().pin.clone().unwrap();
    assert!(pin.selected && pin.enabled, "inline Rename publication preserves accepted pin input");
    f.input(serde_json::json!({"type":"edit_switcher","edit":pin.edit}));
    assert!(!f.controller.view.rows.iter().find(|row| row.id == photo).unwrap().pin.as_ref().unwrap().selected);
    assert_eq!(f.host.session.state().workspace.layout, preview);
    release.try_send(()).unwrap();
    f.pump();
    assert!(!f.controller.manager.switcher_ids().iter().any(|id| id == photo));
    assert_eq!(f.controller.manager.items().into_iter().find(|item| item.id == custom).unwrap().metadata.name, "Renamed While Unpinning");
    assert_eq!(f.controller.view.selected.as_deref(), Some(photo));
    assert_eq!(f.host.session.state().workspace.layout, preview);
    assert_eq!(f.controller.manager.active_id(), active);
    assert_eq!(f.controller.manager.workspace_ids(), order);
    assert!(f.controller.view.error.is_none());
}

#[test]
fn workspace_creation_keeps_the_manager_open() {
    let mut f = Fixture::new();
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    f.input(serde_json::json!({"type":"form","action":{"type":"new"}}));
    f.input(serde_json::json!({"type":"submit","name":"Managed Workspace"}));
    let created = f.controller.manager.active_id().unwrap();
    assert_eq!(f.controller.manager.active_name().as_deref(), Some("Managed Workspace"));
    assert_eq!(f.controller.view.page, Some(ManagerPage::Workspaces));
    assert_eq!(f.controller.view.selected.as_ref(), Some(&created));
    assert!(f.controller.view.rows.iter().any(|row| row.id == created && row.current));
    assert!(f.controller.view.error.is_none());
}

#[test]
fn active_workspace_deletion_keeps_the_manager_open() {
    let mut f = Fixture::new();
    let created = f.controller.manager.items().into_iter().find(|item| !item.metadata.builtin).unwrap().id;
    f.input(serde_json::json!({"type":"switch","id":created}));
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    f.input(serde_json::json!({"type":"form","action":{"type":"delete","value":created}}));
    f.input(serde_json::json!({"type":"submit","name":""}));
    let fallback = f.controller.manager.active_id().unwrap();
    assert_ne!(fallback, created);
    assert_eq!(f.controller.view.page, Some(ManagerPage::Workspaces));
    assert_eq!(f.controller.view.selected.as_ref(), Some(&fallback));
    assert!(f.controller.view.rows.iter().any(|row| row.id == fallback && row.current));
    assert!(f.controller.manager.items().iter().all(|item| item.id != created));
    assert!(f.controller.view.error.is_none());
}

#[test]
fn manager_details_navigation_uses_shared_phone_layout_and_resets_on_open_and_close() {
    let mut f = Fixture::new();
    assert!(f.controller.view.dialog.is_none());
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    assert_eq!(f.controller.view.dialog, Some(ManagerPage::Workspaces.dialog()));
    f.input(serde_json::json!({"type":"open_details"}));
    assert!(!f.controller.view.details_requested);
    assert!(!f.controller.view.dialog_layout(true).toolbar);

    f.input(serde_json::json!({"type":"open","page":"this_workspace"}));
    assert_eq!(f.controller.view.dialog, Some(ManagerPage::ThisWorkspace.dialog()));
    let phone = f.controller.view.dialog_layout(true);
    assert!(phone.toolbar && phone.single_pane && !phone.subpage);
    let desktop = f.controller.view.dialog_layout(false);
    assert!(desktop.toolbar && !desktop.single_pane && !desktop.subpage);
    f.input(serde_json::json!({"type":"open_details"}));
    assert!(f.controller.view.details_requested);
    assert!(f.controller.view.dialog_layout(true).subpage, "activation opens the detail page while its content loads");
    let row = f.controller.view.rows[0].id.clone();
    f.input(serde_json::json!({"type":"select","id":row}));
    assert!(f.controller.view.details.is_some());
    assert!(f.controller.view.dialog_layout(true).subpage);
    assert!(!f.controller.view.dialog_layout(false).subpage);
    f.input(serde_json::json!({"type":"page_list"}));
    assert!(!f.controller.view.details_requested);
    assert!(!f.controller.view.dialog_layout(true).subpage);
    f.input(serde_json::json!({"type":"open_details"}));
    assert!(f.controller.view.dialog_layout(true).subpage);
    f.input(serde_json::json!({"type":"open","page":"toolbar_library"}));
    assert!(!f.controller.view.details_requested);
    assert!(!f.controller.view.dialog_layout(true).subpage);
    f.input(serde_json::json!({"type":"dismiss"}));
    assert!(f.controller.view.page.is_none() && f.controller.view.dialog.is_none());
    assert!(!f.controller.view.details_requested);
    f.input(serde_json::json!({"type":"open","page":"this_workspace"}));
    assert!(!f.controller.view.details_requested && !f.controller.view.dialog_layout(true).subpage);
}

#[test]
fn manager_prompt_wire_keeps_all_fields_inside_the_dialog_envelope() {
    let prompt = ManagerPrompt {
        title: "Title".into(), message: "Message".into(), confirm: "Confirm".into(),
        cancel: Some("Cancel".into()), destructive: true, name: Some("Name".into()),
        description: Some("Description".into()), choice_label: Some("Choice".into()),
        choices: vec![ManagerChoice { id: "choice-id".into(), label: "Choice label".into() }],
        selected: Some("choice-id".into()),
    };
    let mut view = WorkspaceView { prompt: Some(prompt.clone()), ..WorkspaceView::default() };
    let mut fields = serde_json::to_value(&prompt).unwrap();
    fields["dialog"] = serde_json::to_value(prompt.dialog_intent()).unwrap();
    assert_eq!(serde_json::to_value(&view).unwrap()["prompt"], fields);
    view.prompt = Some(ManagerPrompt::confirm("Alert", "Question", "Accept"));
    assert_eq!(serde_json::to_value(&view).unwrap()["prompt"]["dialog"], serde_json::to_value(layer_ui::DialogIntent::alert()).unwrap());
    view.prompt = None;
    assert!(serde_json::to_value(&view).unwrap()["prompt"].is_null());
}

#[test]
fn discovering_interrupted_changes_publishes_the_recover_status_in_the_same_poll() {
    let mut f = Fixture::new();
    assert_eq!(f.controller.view.interrupted, 0);
    assert!(f.controller.view.status.is_none());
    let mut batch = CommitBatch::prepare(Owner::fresh(), vec![]).unwrap();
    batch.editing_json = Some(serde_json::to_string(&layer_ui::EditingState::default()).unwrap());
    f.backend.database.borrow_mut().prepare_delivery(&batch).unwrap();
    f.backend.now.set(100_000);
    f.pump();
    assert_eq!(f.controller.view.interrupted, 1);
    let status = f.controller.view.status.as_ref().unwrap();
    assert!(!status.error);
    assert_eq!(status.actions.len(), 1);
    assert!(matches!(status.actions[0].action, ManagerAction::RecoverInterrupted));
    assert!(status.actions[0].primary);
    assert!(!f.controller.view.needs_attention());
    f.host.session.set_host_attention(false);
    assert!(f.host.session.launch_state(Default::default()).visible, "passive recovery offer must not bypass launch cover");
    f.input(serde_json::json!({"type":"form","action":{"type":"recover_interrupted"}}));
    assert!(f.controller.view.needs_attention());
    assert!(!f.host.session.launch_state(Default::default()).visible, "modal recovery prompt interrupts launch cover");
}

fn delete_selected_item_without_reloading(f: &mut Fixture, id: String, page: ManagerPage) {
    f.input(serde_json::json!({"type":"open","page":page}));
    f.input(serde_json::json!({"type":"select","id":id}));
    assert!(f.controller.view.details.is_some());
    f.input(serde_json::json!({"type":"form","action":{"type":"delete","value":id}}));
    f.backend.loads.borrow_mut().clear();
    f.input(serde_json::json!({"type":"submit"}));
    assert!(!f.backend.loads.borrow().contains(&id), "deleted selection was loaded again");
    assert!(f.controller.manager.items().iter().all(|item| item.id != id));
    assert!(f.controller.view.selected.is_none());
    assert!(f.controller.view.details.is_none());
    assert!(!f.controller.view.loading);
    assert_eq!(f.controller.view.page, Some(page));
    assert!(f.controller.view.error.is_none());
}

#[test]
fn deleting_selected_workspace_does_not_reload_the_deleted_item() {
    let mut f = Fixture::new();
    let id = f.controller.manager.active_id().unwrap();
    f.input(serde_json::json!({"type":"switch","id":DEFAULT_WORKSPACES[0].0}));
    delete_selected_item_without_reloading(&mut f, id, ManagerPage::Workspaces);
}

#[test]
fn deleting_selected_saved_toolbar_does_not_reload_the_deleted_item() {
    let mut f = Fixture::new();
    f.input(serde_json::json!({"type":"open","page":"this_workspace"}));
    let panel = serde_json::from_str(&f.controller.view.rows[0].id).unwrap();
    let id = pollster::block_on(f.controller.manager.save_toolbar(panel, "Saved toolbar", 1000)).unwrap();
    delete_selected_item_without_reloading(&mut f, id, ManagerPage::ToolbarLibrary);
}

#[test]
fn workspace_creation_outside_or_dismissed_during_the_manager_stays_closed() {
    for dismiss_pending in [false, true] {
        let mut f = Fixture::new();
        if dismiss_pending { f.input(serde_json::json!({"type":"open","page":"workspaces"})); }
        f.input(serde_json::json!({"type":"form","action":{"type":"new"}}));
        let (release, gate) = async_channel::bounded(1);
        if dismiss_pending { *f.backend.commit_gate.borrow_mut() = Some(gate); }
        f.input(serde_json::json!({"type":"submit","name":"Created Outside Manager"}));
        if dismiss_pending {
            assert!(f.controller.view.busy);
            f.input(serde_json::json!({"type":"dismiss"}));
            assert!(f.controller.view.page.is_none());
            release.try_send(()).unwrap();
            f.pump();
        }
        assert_eq!(f.controller.manager.active_name().as_deref(), Some("Created Outside Manager"));
        assert!(f.controller.view.page.is_none());
        assert!(f.controller.view.prompt.is_none());
        assert!(f.controller.view.error.is_none());
    }
}

#[test]
fn invalid_inline_names_preserve_the_prompt_and_preview_before_follow_up_actions() {
    for follow_up in ["new", "delete", "confirm", "select", "open", "switch"] {
        let mut f = Fixture::new();
        let custom = f.controller.manager.items().into_iter().find(|item| !item.metadata.builtin).unwrap().id;
        f.input(serde_json::json!({"type":"open","page":"workspaces"}));
        f.input(serde_json::json!({"type":"select","id":"builtin:workspace:photographer"}));
        f.input(serde_json::json!({"type":"form","action":{"type":"rename","value":custom}}));
        let prompt = serde_json::to_value(&f.controller.view.prompt).unwrap();
        let preview = f.host.session.state().workspace.layout.clone();
        let selected = f.controller.view.selected.clone();
        let active = f.controller.manager.active_id();
        let order = f.controller.manager.workspace_ids();
        let deliveries = f.backend.deliveries.borrow().len();
        let rejected = f.controller.input(&mut f.host.session,
            serde_json::from_value(serde_json::json!({"type":"submit","prompt":f.controller.view.prompt_id,"name":""})).unwrap(),
            f.backend.now.get());
        assert!(rejected.is_err());
        f.pump();
        assert!(!f.controller.view.busy);
        f.input(match follow_up {
            "new" => serde_json::json!({"type":"form","action":{"type":"new"}}),
            "delete" => serde_json::json!({"type":"action","action":{"type":"delete","value":custom}}),
            "confirm" => serde_json::json!({"type":"confirm"}),
            "select" => serde_json::json!({"type":"select","id":DEFAULT_WORKSPACES[1].0}),
            "open" => serde_json::json!({"type":"open","page":"this_workspace"}),
            "switch" => serde_json::json!({"type":"switch","id":DEFAULT_WORKSPACES[1].0}),
            _ => unreachable!(),
        });
        assert_eq!(f.controller.view.prompt_action, Some(ManagerAction::Rename(custom)), "{follow_up}");
        assert_eq!(serde_json::to_value(&f.controller.view.prompt).unwrap(), prompt, "{follow_up}");
        assert_eq!(f.host.session.state().workspace.layout, preview, "{follow_up}");
        assert_eq!(f.controller.view.selected, selected, "{follow_up}");
        assert_eq!(f.controller.manager.active_id(), active, "{follow_up}");
        assert_eq!(f.controller.manager.workspace_ids(), order, "{follow_up}");
        assert_eq!(f.backend.deliveries.borrow().len(), deliveries, "{follow_up}");
        assert!(!f.controller.view.busy, "{follow_up}");
    }
}

#[test]
fn failed_rename_does_not_execute_queued_workspace_inputs() {
    for follow_up in ["new", "delete", "confirm", "select"] {
        let mut f = Fixture::new();
        let custom = f.controller.manager.items().into_iter().find(|item| !item.metadata.builtin).unwrap().id;
        f.input(serde_json::json!({"type":"switch","id":DEFAULT_WORKSPACES[0].0}));
        f.save();
        f.input(serde_json::json!({"type":"open","page":"workspaces"}));
        f.input(serde_json::json!({"type":"select","id":"builtin:workspace:photographer"}));
        let presented = f.host.session.state().workspace.layout.clone();
        f.input(serde_json::json!({"type":"form","action":{"type":"rename","value":custom}}));
        let prompt = serde_json::to_value(&f.controller.view.prompt).unwrap();
        let (release, gate) = async_channel::bounded(1);
        *f.backend.commit_gate.borrow_mut() = Some(gate);
        f.input(serde_json::json!({"type":"submit","name":"Unsaved Rename"}));
        assert!(f.controller.view.busy);
        f.input(match follow_up {
            "new" => serde_json::json!({"type":"form","action":{"type":"new"}}),
            "delete" => serde_json::json!({"type":"action","action":{"type":"delete","value":custom}}),
            "confirm" => serde_json::json!({"type":"confirm"}),
            "select" => serde_json::json!({"type":"select","id":DEFAULT_WORKSPACES[1].0}),
            _ => unreachable!(),
        });
        f.backend.fail.set(true);
        release.try_send(()).unwrap();
        f.pump();
        assert_eq!(f.controller.view.prompt_action, Some(ManagerAction::Rename(custom)));
        assert_eq!(serde_json::to_value(&f.controller.view.prompt).unwrap(), prompt);
        assert!(f.controller.view.error.is_some());
        assert!(f.controller.manager.has_failed_operation());
        assert_eq!(f.host.session.state().workspace.layout, presented);
        assert_eq!(f.controller.view.selected.as_deref(), Some("builtin:workspace:photographer"));
    }
}

#[test]
fn failed_workspace_renames_retry_the_same_operation_without_replacing_the_preview() {
    for rename_active in [false, true] {
        let mut f = Fixture::new();
        let custom = f.controller.manager.items().into_iter().find(|item| !item.metadata.builtin).unwrap().id;
        let active = if rename_active { custom.as_str() } else { DEFAULT_WORKSPACES[0].0 };
        f.input(serde_json::json!({"type":"switch","id":active}));
        f.save();
        let order = f.controller.manager.workspace_ids();
        let pins = f.controller.manager.switcher_ids();
        let photo = "builtin:workspace:photographer";
        f.input(serde_json::json!({"type":"open","page":"workspaces"}));
        f.input(serde_json::json!({"type":"select","id":photo}));
        let presented = f.host.session.state().workspace.layout.clone();
        f.input(serde_json::json!({"type":"form","action":{"type":"rename","value":custom}}));
        f.backend.fail.set(true);
        f.input(serde_json::json!({"type":"submit","name":"Retried Rename"}));
        assert!(f.controller.view.error.is_some());
        assert!(f.controller.manager.has_failed_operation());
        let operation = f.backend.deliveries.borrow().last().unwrap().clone();
        let deliveries = f.backend.deliveries.borrow().len();
        assert_eq!(f.host.session.state().workspace.layout, presented);
        if !rename_active {
            let claim = pollster::block_on(f.controller.manager.load(&custom)).unwrap().claim.unwrap();
            f.backend.now.set(f.backend.now.get() + OWNER_RENEW_MS);
            f.pump();
            let renewed = pollster::block_on(f.controller.manager.load(&custom)).unwrap().claim.unwrap();
            assert_eq!(renewed.fence, claim.fence);
            assert!(renewed.expires_at_ms > claim.expires_at_ms, "failed metadata publication retains and renews its original fence");
            assert_eq!(f.host.session.state().workspace.layout, presented);
        }
        f.backend.fail.set(false);
        f.controller.input(&mut f.host.session, WorkspaceInput::Retry, f.backend.now.get()).unwrap();
        assert_eq!(f.host.session.state().workspace.layout, presented);
        for _ in 0..20 {
            f.controller.tick(&mut f.host.session, f.backend.now.get());
            assert_eq!(f.host.session.state().workspace.layout, presented, "rename retry preserves the Photo preview (active={rename_active})");
        }
        assert!(f.controller.view.error.is_none(), "{:?}", f.controller.manager.error());
        assert!(!f.controller.manager.has_failed_operation());
        assert_eq!(&f.backend.deliveries.borrow()[deliveries..], &[operation]);
        assert_eq!(f.controller.manager.active_id().as_deref(), Some(active));
        if rename_active { assert_eq!(f.controller.manager.active_name().as_deref(), Some("Retried Rename")); }
        assert_eq!(f.controller.manager.items().into_iter().find(|item| item.id == custom).unwrap().metadata.name, "Retried Rename");
        assert_eq!(f.controller.view.selected.as_deref(), Some(photo));
        assert_eq!(f.controller.view.page, Some(ManagerPage::Workspaces));
        assert_eq!(f.controller.manager.workspace_ids(), order);
        assert_eq!(f.controller.manager.switcher_ids(), pins);
        if rename_active {
            let mut working = f.host.session.workspace_working_state();
            working.zen_mode = !working.zen_mode;
            f.controller.manager.observe_working(working.clone());
            pollster::block_on(f.controller.manager.flush()).unwrap();
            let saved = pollster::block_on(f.controller.manager.load(&custom)).unwrap();
            assert_eq!(saved.entity.capture().unwrap().working, working);
            assert_eq!(saved.entity.metadata.name, "Retried Rename");
            assert!(!f.controller.manager.dirty());
        }
    }
}

#[test]
fn deleting_an_unselected_workspace_preserves_the_presented_preview_through_completion() {
    for fail_first in [false, true] {
        let mut f = Fixture::new();
        let custom = f.controller.manager.items().into_iter().find(|item| !item.metadata.builtin).unwrap().id;
        f.input(serde_json::json!({"type":"switch","id":DEFAULT_WORKSPACES[0].0}));
        f.input(serde_json::json!({"type":"edit_switcher","edit":{"type":"show","id":custom,"visible":true}}));
        let active = f.controller.manager.active_id();
        let mut order = f.controller.manager.workspace_ids();
        let mut pins = f.controller.manager.switcher_ids();
        order.retain(|id| id != &custom);
        pins.retain(|id| id != &custom);
        let photo = "builtin:workspace:photographer";
        f.input(serde_json::json!({"type":"open","page":"workspaces"}));
        f.input(serde_json::json!({"type":"select","id":photo}));
        let presented = f.host.session.state().workspace.layout.clone();
        f.input(serde_json::json!({"type":"form","action":{"type":"delete","value":custom}}));
        let (release, gate) = async_channel::bounded(1);
        *f.backend.commit_gate.borrow_mut() = Some(gate);
        f.backend.fail.set(fail_first);
        let prompt = f.controller.view.prompt_id;
        f.controller.input(&mut f.host.session, WorkspaceInput::Submit {
            prompt, name: String::new(), description: None, choice: None,
        }, f.backend.now.get()).unwrap();
        assert_eq!(f.host.session.state().workspace.layout, presented, "accepting unrelated Delete preserves the presented preview synchronously");
        for _ in 0..20 {
            f.controller.tick(&mut f.host.session, f.backend.now.get());
            assert_eq!(f.host.session.state().workspace.layout, presented, "pending unrelated Delete preserves the presented preview");
        }
        assert!(f.controller.view.busy);
        release.try_send(()).unwrap();
        for _ in 0..20 {
            f.controller.tick(&mut f.host.session, f.backend.now.get());
            assert_eq!(f.host.session.state().workspace.layout, presented, "completing unrelated Delete preserves the presented preview");
        }
        assert!(!f.controller.view.busy);
        if fail_first {
            assert!(f.controller.view.error.is_some());
            assert!(f.controller.manager.has_failed_operation(), "{:?}", f.controller.manager.error());
            assert!(f.controller.manager.items().iter().any(|item| item.id == custom));
            f.backend.fail.set(false);
            f.controller.input(&mut f.host.session, WorkspaceInput::Retry, f.backend.now.get()).unwrap();
            assert_eq!(f.host.session.state().workspace.layout, presented, "retrying unrelated Delete preserves the presented preview synchronously");
            for _ in 0..20 {
                f.controller.tick(&mut f.host.session, f.backend.now.get());
                assert_eq!(f.host.session.state().workspace.layout, presented, "retrying unrelated Delete preserves the presented preview through completion");
            }
            assert!(!f.controller.view.busy);
            assert!(f.controller.view.error.is_none(), "retry view={:?}; manager={:?}; deliveries={:?}",
                f.controller.view.error, f.controller.manager.error(), f.backend.deliveries.borrow());
        }
        assert_eq!(f.controller.view.selected.as_deref(), Some(photo));
        assert_eq!(f.controller.manager.active_id(), active);
        assert_eq!(f.controller.manager.workspace_ids(), order);
        assert_eq!(f.controller.manager.switcher_ids(), pins);
        assert!(f.controller.manager.items().iter().all(|item| item.id != custom));
        assert!(f.controller.view.error.is_none());
    }
}

#[test]
fn workspace_selection_and_confirmation_wait_for_an_accepted_rename() {
    for confirm in [false, true] {
        let mut f = Fixture::new();
        f.host.session.set_viewport([1200., 900.], [1200, 900]).unwrap();
        let active = f.controller.manager.active_id();
        let custom = f.controller.manager.items().into_iter().find(|item| !item.metadata.builtin).unwrap().id;
        let photo = "builtin:workspace:photographer";
        let expected = pollster::block_on(f.controller.manager.load(photo)).unwrap().entity.capture().unwrap().history.layout().clone();
        f.input(serde_json::json!({"type":"open","page":"workspaces"}));
        if confirm { f.input(serde_json::json!({"type":"select","id":photo})); }
        let selected = f.controller.view.selected.clone();
        f.input(serde_json::json!({"type":"form","action":{"type":"rename","value":custom}}));
        let (release, gate) = async_channel::bounded(1);
        *f.backend.load_gate.borrow_mut() = Some(gate);
        f.input(serde_json::json!({"type":"submit","name":"Renamed Before Switch"}));
        assert!(f.controller.view.busy);
        f.input(if confirm { serde_json::json!({"type":"confirm"}) }
            else { serde_json::json!({"type":"select","id":photo}) });
        assert!(f.controller.view.busy);
        assert_eq!(f.controller.view.selected, selected);
        release.try_send(()).unwrap();
        f.pump();
        assert_eq!(f.controller.manager.items().into_iter().find(|item| item.id == custom).unwrap().metadata.name, "Renamed Before Switch");
        assert_eq!(layer_ui::durable_layout(&f.host.session.state().workspace.layout), layer_ui::durable_layout(&expected));
        if confirm {
            assert_eq!(f.controller.manager.active_id().as_deref(), Some(photo));
            assert!(f.controller.view.page.is_none());
        } else {
            assert_eq!(f.controller.manager.active_id(), active);
            assert_eq!(f.controller.view.page, Some(ManagerPage::Workspaces));
            assert_eq!(f.controller.view.selected.as_deref(), Some(photo));
        }
        assert!(f.controller.view.error.is_none());
    }
}

#[test]
fn workspace_metadata_prompts_preserve_settled_and_pending_selected_previews() {
    for pending in [false, true] {
        let mut f = Fixture::new();
        f.host.session.set_viewport([1200., 900.], [1200, 900]).unwrap();
        let active = f.controller.manager.active_id();
        let custom = f.controller.manager.items().into_iter().find(|item| !item.metadata.builtin).unwrap().id;
        let photo = "builtin:workspace:photographer";
        let expected = pollster::block_on(f.controller.manager.load(photo)).unwrap().entity.capture().unwrap().history.layout().clone();
        let order = f.controller.manager.workspace_ids();
        let pins = f.controller.manager.switcher_ids();
        f.input(serde_json::json!({"type":"open","page":"workspaces"}));
        let (release, gate) = async_channel::bounded(1);
        if pending { *f.backend.load_gate.borrow_mut() = Some(gate); }
        f.input(serde_json::json!({"type":"select","id":photo}));
        let presented = f.host.session.state().workspace.layout.clone();
        assert_eq!(f.controller.view.loading, pending);
        if !pending { assert_eq!(layer_ui::durable_layout(&presented), layer_ui::durable_layout(&expected)); }
        for action in ["rename", "delete"] {
            f.input(serde_json::json!({"type":"form","action":{"type":action,"value":custom}}));
            assert_eq!(f.controller.view.selected.as_deref(), Some(photo));
            assert_eq!(f.host.session.state().workspace.layout, presented, "opening {action} preserves the presented preview (pending={pending})");
            assert_eq!(f.controller.view.loading, pending, "opening {action} preserves the pending preview");
            f.input(serde_json::json!({"type":"cancel"}));
            assert_eq!(f.controller.view.selected.as_deref(), Some(photo));
            assert_eq!(f.host.session.state().workspace.layout, presented, "cancelling {action} preserves the presented preview");
            assert_eq!(f.controller.view.loading, pending, "cancelling {action} preserves the pending preview");
            assert_eq!(f.controller.manager.active_id(), active);
            assert_eq!(f.controller.manager.workspace_ids(), order);
            assert_eq!(f.controller.manager.switcher_ids(), pins);
        }
        if pending { release.try_send(()).unwrap(); f.pump(); }
        assert!(!f.controller.view.loading);
        assert_eq!(layer_ui::durable_layout(&f.host.session.state().workspace.layout), layer_ui::durable_layout(&expected));
        f.input(serde_json::json!({"type":"form","action":{"type":"rename","value":custom}}));
        f.input(serde_json::json!({"type":"submit","name":"Renamed Workspace"}));
        assert!(f.controller.view.prompt.is_none());
        assert_eq!(f.controller.view.selected.as_deref(), Some(photo));
        assert_eq!(layer_ui::durable_layout(&f.host.session.state().workspace.layout), layer_ui::durable_layout(&expected));
        assert_eq!(f.controller.manager.active_id(), active);
        assert_eq!(f.controller.manager.workspace_ids(), order);
        assert_eq!(f.controller.manager.switcher_ids(), pins);
        assert_eq!(f.controller.manager.items().into_iter().find(|item| item.id == custom).unwrap().metadata.name, "Renamed Workspace");
    }
}

#[test]
fn manager_workspace_options_contain_only_available_localized_metadata_actions() {
    let mut f = Fixture::new();
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    assert!(f.controller.manager.items().iter().any(|item| !item.metadata.builtin));
    for language in [UiLanguage::English, UiLanguage::Japanese] {
        let localization = Localizer::shared(language);
        f.controller.set_localization(localization.clone());
        f.pump();
        assert!(f.controller.view.intro.is_empty());
        for row in &f.controller.view.rows {
            let item = f.controller.manager.items().into_iter().find(|item| item.id == row.id).unwrap();
            let pin = row.pin.as_ref().unwrap();
            assert!(pin.enabled);
            assert!(matches!(&pin.edit, SwitcherEdit::Toggle { id } if id == &row.id));
            assert_eq!(pin.selected, f.controller.manager.switcher_ids().contains(&row.id));
            let expected = if item.metadata.builtin {
                vec![ManagerAction::Export(row.id.clone())]
            } else {
                vec![ManagerAction::Rename(row.id.clone()), ManagerAction::Export(row.id.clone()), ManagerAction::Delete(row.id.clone())]
            };
            assert_eq!(row.options.iter().map(|button| button.action.clone()).collect::<Vec<_>>(), expected);
            for button in &row.options {
                assert!(button.enabled && !button.primary);
                assert_eq!(button.label, localization.text(match button.action {
                    ManagerAction::Rename(_) => layer_ui::MessageId::WORKSPACE_ACTION_RENAME,
                    ManagerAction::Export(_) => layer_ui::MessageId::COMMAND_EXPORT_DOCUMENT,
                    ManagerAction::Delete(_) => layer_ui::MessageId::WORKSPACE_ACTION_DELETE,
                    _ => unreachable!(),
                }).as_ref());
            }
        }
    }
    f.input(serde_json::json!({"type":"open","page":"this_workspace"}));
    let row = f.controller.view.rows[0].clone();
    let panel: layer_ui::Panel = serde_json::from_str(&row.id).unwrap();
    f.input(serde_json::json!({"type":"select","id":row.id}));
    f.input(action(ManagerAction::SaveToolbar(panel)));
    f.input(serde_json::json!({"type":"submit","name":"Saved Ink"}));
    for page in ["history", "this_workspace", "toolbar_library"] {
        f.input(serde_json::json!({"type":"open","page":page}));
        assert!(!f.controller.view.rows.is_empty(), "{page}");
        assert!(f.controller.view.rows.iter().all(|row| row.options.is_empty() && row.pin.is_none()), "{page}");
    }
}

#[test]
fn manager_workspace_options_exclude_actions_owned_by_another_window() {
    let mut f = Fixture::new();
    f.input(serde_json::json!({"type":"switch","id":DEFAULT_WORKSPACES[0].0}));
    let id = f.controller.manager.items().into_iter().find(|item| !item.metadata.builtin).unwrap().id;
    let other = WorkspaceManager::new(Store(f.backend.clone()), Platform::Web);
    let claimed = pollster::block_on(other.prepare_switch(&id, f.backend.now.get())).unwrap();
    other.activate(claimed);
    f.input(serde_json::json!({"type":"refresh_switcher"}));
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    let row = f.controller.view.rows.iter().find(|row| row.id == id).unwrap();
    assert!(row.options.is_empty());
    assert!(row.pin.as_ref().unwrap().enabled);
    assert!(row.actions.iter().any(|button| button.enabled && matches!(&button.action,
        ManagerAction::SwitchToWindow(target) if target == &id)));
}

#[test]
fn manager_pin_activations_preserve_preview_and_compose_while_preferences_save() {
    let mut f = Fixture::new();
    let active = f.controller.view.switcher[0].id.clone();
    f.input(serde_json::json!({"type":"switch","id":active}));
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    let preview_id = f.controller.view.rows.iter().find(|row| row.id != active).unwrap().id.clone();
    f.input(serde_json::json!({"type":"select","id":preview_id}));
    let layout = f.host.session.state().workspace.layout.clone();
    let original = f.controller.manager.current_record().unwrap();
    let order = f.controller.view.order.clone();
    let pin = |f: &Fixture| f.controller.view.rows.iter().find(|row| row.id == active).unwrap().pin.clone().unwrap();
    let before = pin(&f);
    let revision = f.controller.view.switcher_revision;
    assert!(before.selected && before.enabled);
    let (release, gate) = async_channel::bounded(1);
    *f.backend.switcher_gate.borrow_mut() = Some(gate);
    for selected in [false, true, false] {
        f.input(serde_json::json!({"type":"edit_switcher","edit":before.edit}));
        assert_eq!(pin(&f).selected, selected, "each activation updates the requested pin immediately");
        assert!(pin(&f).enabled, "a pending save must not discard the next activation");
        assert!(f.controller.view.switcher.iter().any(|row| row.id == active), "the saved switcher stays confirmed until storage replies");
        assert_eq!(f.controller.view.selected.as_ref(), Some(&preview_id));
        assert_eq!(f.host.session.state().workspace.layout, layout);
    }
    release.try_send(()).unwrap();
    f.pump();
    let after = pin(&f);
    assert_eq!(f.controller.view.switcher_revision, revision + 3);
    assert!(!after.selected && after.enabled);
    assert_ne!(after.icon, before.icon);
    assert_ne!(after.label, before.label);
    assert_eq!(f.controller.view.switcher_display[0].id, active);
    assert_eq!(f.controller.view.selected.as_ref(), Some(&preview_id));
    assert_eq!(f.controller.view.order, order);
    assert_eq!(f.host.session.state().workspace.layout, layout);
    assert_eq!(f.controller.manager.current_record().unwrap(), original);
    f.backend.fail_preferences.set(true);
    let (release, gate) = async_channel::bounded(1);
    *f.backend.switcher_gate.borrow_mut() = Some(gate);
    for selected in [true, false, true] {
        f.input(serde_json::json!({"type":"edit_switcher","edit":after.edit}));
        assert_eq!(pin(&f).selected, selected);
        assert!(pin(&f).enabled);
    }
    release.try_send(()).unwrap();
    f.pump();
    assert!(f.controller.view.switcher_error.is_some());
    assert!(!pin(&f).selected && pin(&f).enabled);
    assert_eq!(f.controller.view.switcher_revision, revision + 3);
    assert_eq!(f.controller.view.selected.as_ref(), Some(&preview_id));
    f.backend.fail_preferences.set(false);
    f.input(serde_json::json!({"type":"edit_switcher","edit":pin(&f).edit}));
    assert!(pin(&f).selected);
    f.input(serde_json::json!({"type":"dismiss"}));
    assert!(f.controller.manager.switcher_ids().contains(&active));
    assert_eq!(f.controller.manager.current_record().unwrap(), original);
    f.input(serde_json::json!({"type":"open","page":"history"}));
    assert!(f.controller.view.rows.iter().all(|row| row.pin.is_none()));
}

#[test]
fn switcher_menu_toggles_saved_visibility_without_opening_or_editing_a_workspace() {
    let mut f = Fixture::new();
    let id = f.controller.view.switcher[0].id.clone();
    f.input(serde_json::json!({"type":"switch","id":id}));
    f.controller.observe(&mut f.host.session, f.backend.now.get());
    f.pump();
    let active = f.controller.view.id.clone().unwrap();
    let original = f.controller.manager.current_record().unwrap();
    let layout = f.host.session.state().workspace.layout.clone();
    let order = f.controller.view.order.clone();
    let options = &f.controller.view.switcher_options;
    assert!(f.controller.view.page.is_none());
    assert!(f.controller.view.rows.is_empty());
    let ids: Vec<_> = options.sections[0].iter().map(|item| match item.action.as_ref().unwrap() {
        UiAction::WorkspaceManager { command: layer_ui::WorkspaceCommand::ShowInSwitcher { id, .. } } => id.clone(),
        action => panic!("{action:?}"),
    }).collect();
    assert_eq!(ids, order);
    let index = ids.iter().position(|id| id == &active).unwrap();
    assert_eq!(options.sections[0][index].selected, Some(true));
    let hide = options.sections[0][index].action.clone().unwrap();
    f.action(serde_json::to_value(hide).unwrap());
    f.pump();
    assert_eq!(f.controller.view.switcher_options.sections[0][index].selected, Some(false));
    assert_eq!(f.controller.view.switcher_display[0].id, active);
    assert_eq!(f.controller.view.order, order);
    assert!(f.controller.view.page.is_none());
    assert_eq!(f.host.session.state().workspace.layout, layout);
    assert_eq!(f.controller.manager.current_record().unwrap(), original);
    assert_eq!(f.controller.view.switcher_menu.sections[0][0].selected, Some(true));
    assert_eq!(f.controller.view.switcher_menu.sections[1][0].sections[0][index].selected, Some(false));

    let show = f.controller.view.switcher_options.sections[0][index].action.clone().unwrap();
    f.action(serde_json::to_value(show).unwrap());
    f.pump();
    assert_eq!(f.controller.view.switcher_options.sections[0][index].selected, Some(true));
    assert_eq!(f.controller.manager.current_record().unwrap(), original);
    let manage = f.controller.view.switcher_options.sections.last().unwrap()[0].action.clone().unwrap();
    f.action(serde_json::to_value(manage).unwrap());
    f.pump();
    assert_eq!(f.controller.view.page, Some(ManagerPage::Workspaces));
    assert_eq!(f.controller.view.selected.as_deref(), Some(active.as_str()));
}

#[test]
fn manager_inputs_routed_as_ui_actions_drive_the_manager_row_menu_and_prompt_choice() {
    let mut f = Fixture::new();
    let send = |f: &mut Fixture, input: WorkspaceInput| {
        f.action(serde_json::to_value(layer_ui::workspace_input_action(input)).unwrap());
        f.pump();
    };
    send(&mut f, WorkspaceInput::Open { page: ManagerPage::Workspaces });
    assert_eq!(f.controller.view.page, Some(ManagerPage::Workspaces));
    let order = f.controller.view.order.clone();
    let menu = f.controller.view.row_menu(0, &f.controller.localization().clone()).unwrap();
    let down = menu.sections.last().unwrap()[1].action.clone().unwrap();
    f.action(serde_json::to_value(down).unwrap());
    f.pump();
    assert_eq!(f.controller.view.order[..2], [order[1].clone(), order[0].clone()]);
    send(&mut f, WorkspaceInput::Open { page: ManagerPage::ThisWorkspace });
    send(&mut f, WorkspaceInput::Form { action: ManagerAction::NewToolbar(None) });
    let prompt = f.controller.view.prompt_id;
    let choice = f.controller.view.prompt.as_ref().unwrap().choices.last().unwrap().id.clone();
    send(&mut f, WorkspaceInput::Choose { prompt, choice: choice.clone() });
    assert_eq!(f.controller.view.prompt.as_ref().unwrap().selected.as_ref(), Some(&choice));
    send(&mut f, WorkspaceInput::Choose { prompt, choice: "missing".into() });
    assert_eq!(f.controller.view.prompt.as_ref().unwrap().selected.as_ref(), Some(&choice));
}

#[test]
fn switcher_menu_preserves_confirmed_checks_during_pending_and_failed_writes() {
    let mut f = Fixture::new();
    let id = f.controller.view.switcher[0].id.clone();
    let action = f.controller.view.switcher_options.sections[0][0].action.clone().unwrap();
    let (release, gate) = async_channel::bounded(1);
    *f.backend.switcher_gate.borrow_mut() = Some(gate);
    f.backend.fail_preferences.set(true);
    f.action(serde_json::to_value(action.clone()).unwrap());
    f.pump();
    assert!(f.controller.view.switcher_busy);
    let item = &f.controller.view.switcher_options.sections[0][0];
    assert_eq!(item.selected, Some(true));
    assert!(!item.enabled);
    release.try_send(()).unwrap();
    f.pump();
    assert!(!f.controller.view.switcher_busy);
    assert!(f.controller.view.switcher_error.is_some());
    assert_eq!(f.host.session.state().notice.as_ref().map(|notice| &notice.text), f.controller.view.switcher_error.as_ref());
    let notice = f.host.session.state().notice.clone().unwrap();
    let japanese = Localizer::shared(UiLanguage::Japanese);
    f.host.session.set_localization(japanese.clone());
    f.controller.set_localization(japanese);
    f.pump();
    let translated = f.host.session.state().notice.as_ref().unwrap();
    assert_eq!(translated.id, notice.id);
    assert_ne!(translated.text, notice.text);
    assert_eq!(Some(&translated.text), f.controller.view.switcher_error.as_ref());
    assert_eq!(f.controller.view.switcher_options.sections[0][0].selected, Some(true));
    assert!(f.controller.view.switcher_options.sections[0][0].enabled);
    assert!(f.controller.view.switcher.iter().any(|row| row.id == id));
    f.backend.fail_preferences.set(false);
    f.action(serde_json::to_value(action).unwrap());
    f.pump();
    assert!(f.controller.view.switcher_error.is_none());
    assert_eq!(f.controller.view.switcher_options.sections[0][0].selected, Some(false));
}

#[test]
fn switcher_menu_localizes_chrome_without_changing_custom_names_or_actions() {
    let mut f = Fixture::new();
    let original = f.controller.view.switcher_options.clone();
    let order = f.controller.view.order.clone();
    let japanese = Localizer::shared(UiLanguage::Japanese);
    f.controller.set_localization(japanese.clone());
    let translated = &f.controller.view.switcher_options;
    assert_eq!(translated.title, japanese.text(layer_ui::MessageId::WORKSPACE_SHOW_IN_TOP_BAR).as_ref());
    assert_ne!(translated.title, original.title);
    assert_eq!(f.controller.view.switcher_options_label, japanese.text(layer_ui::MessageId::WORKSPACE_SWITCHER_OPTIONS).as_ref());
    for (a, b) in original.sections.iter().flatten().zip(translated.sections.iter().flatten()) {
        assert_eq!(a.action, b.action);
        assert_eq!(a.selected, b.selected);
    }
    assert_eq!(translated.sections[0].last().unwrap().label, "My Workspace");
    assert_eq!(f.controller.view.order, order);
    assert!(f.controller.view.page.is_none());
}
#[test]
fn controllers_begin_with_independent_languages() {
    use layer_ui::{Localizer, UiLanguage};
    use std::sync::Arc;
    let japanese = Localizer::shared(UiLanguage::Japanese);
    let korean = Localizer::shared(UiLanguage::Korean);
    let first = WorkspaceController::new_localized(Store(Rc::new(Backend::default())), Platform::Gtk, 0, japanese.clone(), Arc::new(|| {}));
    let second = WorkspaceController::new_owned_localized(Store(Rc::new(Backend::default())), Platform::Gtk, Owner::fresh(), 0, korean.clone(), Arc::new(|| {}));
    assert!(Arc::ptr_eq(first.localization(), &japanese));
    assert!(Arc::ptr_eq(second.localization(), &korean));
    assert_eq!(first.localization().language(), UiLanguage::Japanese);
    assert_eq!(second.localization().language(), UiLanguage::Korean);
}

struct Fixture {
    backend: Rc<Backend>,
    controller: WorkspaceController<Store>,
    host: layer_host::NativeHost,
}
impl Fixture {
    fn new() -> Self {
        Self::for_platform(Platform::Web)
    }
    fn for_platform(platform: Platform) -> Self {
        Self::with_wake(platform, Arc::new(|| {}))
    }
    fn with_wake(platform: Platform, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let backend = Rc::new(Backend::default());
        backend.now.set(1000);
        let mut host = crate::test_support::uncovered(layer_host::NativeHost::new(platform).unwrap());
        let capture = host.session.capture_workspace().unwrap();
        let baseline = capture.history.layout().clone();
        let entity = Entity::workspace("My Workspace", capture.history.into_history(), capture.working, baseline, 1000);
        let batch = CommitBatch::prepare(
            Owner::fresh(),
            vec![Mutation::Create {
                entity,
                claim: false,
                name_policy: NamePolicy::Unique,
            }],
        )
        .unwrap();
        pollster::block_on(Store(backend.clone()).execute(StoreRequest::Commit { batch })).unwrap();
        let controller = WorkspaceController::new_localized(Store(backend.clone()), platform, 1000, Localizer::shared(UiLanguage::English), wake);
        let mut f = Self {
            backend,
            controller,
            host,
        };
        f.pump();
        assert!(f.controller.view.ready);
        f
    }
    fn pump(&mut self) {
        for _ in 0..20 {
            self.controller
                .tick(&mut self.host.session, self.backend.now.get());
        }
    }
    fn input(&mut self, mut json: serde_json::Value) {
        if let Some(obj) = json.as_object_mut() {
            match obj.get("type").and_then(|v| v.as_str()) {
                Some("submit" | "cancel" | "choose") if !obj.contains_key("prompt") => {
                    obj.insert("prompt".into(), serde_json::json!(self.controller.view.prompt_id));
                }
                Some("confirm") if !obj.contains_key("workspace") => {
                    obj.insert("workspace".into(), serde_json::json!(self.controller.view.id.clone().unwrap_or_default()));
                    obj.insert("page".into(), serde_json::to_value(self.controller.view.page.unwrap_or(ManagerPage::Workspaces)).unwrap());
                    obj.insert("id".into(), serde_json::json!(self.controller.view.selected.clone().unwrap_or_default()));
                }
                Some("action") if !obj.contains_key("workspace") => {
                    obj.insert("workspace".into(), serde_json::json!(self.controller.view.id.clone().unwrap_or_default()));
                }
                _ => {}
            }
        }
        self.controller
            .input(
                &mut self.host.session,
                serde_json::from_value(json).unwrap(),
                self.backend.now.get(),
            )
            .unwrap();
        self.pump();
    }
    fn action(&mut self, json: serde_json::Value) {
        self.host
            .dispatch(serde_json::from_value::<UiAction>(json).unwrap())
            .unwrap();
        self.controller
            .observe(&mut self.host.session, self.backend.now.get());
        if self.host.session.workspace_layout_read().is_some() {
            self.pump();
        }
    }
    fn save(&mut self) {
        self.backend.now.set(self.backend.now.get() + 300);
        self.pump();
    }
}
#[test]
fn restoring_a_bound_window_claims_without_republishing_its_selection() {
    let mut f = Fixture::new();
    let id = f.controller.view.id.clone().unwrap();
    let owner = f.controller.manager.owner.clone();
    let before = f.controller.manager.current_record().unwrap();
    let other_id = DEFAULT_WORKSPACES[1].0;
    assert_ne!(id, other_id);
    let other = WorkspaceManager::new(Store(f.backend.clone()), Platform::Web);
    let selected = pollster::block_on(other.prepare_switch(other_id, 1500)).unwrap();
    other.activate(selected);
    let deliveries = f.backend.deliveries.borrow().len();
    f.backend.now.set(2000);
    f.controller =
        WorkspaceController::new_owned_localized(Store(f.backend.clone()), Platform::Web, owner.clone(), 2000, Localizer::shared(UiLanguage::English), Arc::new(|| {}));
    f.pump();
    assert!(f.controller.view.ready, "{:?}", f.controller.view.error);
    assert_eq!(f.controller.view.id.as_deref(), Some(id.as_str()));
    let restored = f.controller.manager.current_record().unwrap();
    assert_eq!(restored.entity, before.entity);
    assert_eq!(restored.generations, before.generations);
    assert_eq!(restored.claim.as_ref().unwrap().owner, owner);
    assert!(restored.claim.as_ref().unwrap().expires_at_ms > before.claim.as_ref().unwrap().expires_at_ms);
    assert_eq!(f.backend.deliveries.borrow().len(), deliveries);
    let binding = f.backend.database.borrow_mut().execute(
        StoreRequest::Binding { key: "last_workspace".into() }, 2000,
    ).unwrap();
    assert!(matches!(binding, StoreResponse::Binding(Some(bound)) if bound == other_id));
    // Explicit selection still updates recency and durably publishes bindings.
    f.backend.now.set(3000);
    let switched = pollster::block_on(f.controller.manager.prepare_switch(&id, 3000)).unwrap();
    assert_eq!(switched.entity.metadata.last_used_ms, 3000);
    assert_eq!(
        pollster::block_on(f.controller.manager.load(&id)).unwrap().entity.metadata.last_used_ms,
        3000
    );
    let binding = f.backend.database.borrow_mut().execute(
        StoreRequest::Binding { key: "last_workspace".into() }, 3000,
    ).unwrap();
    assert!(matches!(binding, StoreResponse::Binding(Some(bound)) if bound == id));
    assert_eq!(f.backend.deliveries.borrow().len(), deliveries);
}

#[test]
fn startup_with_an_occupied_window_binding_reuses_an_available_default() {
    let mut f = Fixture::new();
    let original = f.controller.view.id.clone().unwrap();
    let owner = f.controller.manager.owner.clone();
    f.input(serde_json::json!({"type":"suspend"}));
    let other = WorkspaceManager::new(Store(f.backend.clone()), Platform::Web);
    let claimed = pollster::block_on(other.prepare_switch(&original, 1_000)).unwrap();
    other.activate(claimed);
    f.controller =
        WorkspaceController::new_owned_localized(Store(f.backend.clone()), Platform::Web, owner, 1_000, Localizer::shared(UiLanguage::English), Arc::new(|| {}));
    f.pump();
    assert!(f.controller.view.ready, "{:?}", f.controller.view.error);
    assert_eq!(
        f.controller.view.id.as_deref(),
        Some(DEFAULT_WORKSPACES[1].0)
    );
    assert_eq!(f.controller.manager.items().len(), 4);
    assert_eq!(other.active_id().as_deref(), Some(original.as_str()));
    let saved = pollster::block_on(other.load(&original)).unwrap();
    assert_eq!(saved.claim.unwrap().owner, other.owner);
}

#[test]
fn active_deletion_uses_available_defaults_and_persists_the_replacement() {
    let defaults = [
        DEFAULT_WORKSPACES[1].0,
        DEFAULT_WORKSPACES[0].0,
        DEFAULT_WORKSPACES[2].0,
    ];
    for occupied in 0..=defaults.len() {
        let mut f = Fixture::new();
        f.input(serde_json::json!({"type":"switch","id":defaults[0]}));
        f.action(serde_json::json!({"type":"set_brush_size","value":73.0}));
        f.save();
        f.input(serde_json::json!({"type":"form","action":{"type":"new"}}));
        f.input(serde_json::json!({"type":"submit","name":"Delete Me"}));
        let deleted = f.controller.view.id.clone().unwrap();
        let capture = f.host.session.capture_workspace().unwrap();
        let count = f.controller.manager.items().len();
        let owner = Owner::fresh();
        for id in &defaults[..occupied] {
            pollster::block_on(Store(f.backend.clone()).execute(StoreRequest::Claim {
                id: (*id).into(),
                owner: owner.clone(),
            }))
            .unwrap();
        }
        f.input(serde_json::json!({"type":"open","page":"workspaces"}));
        f.input(serde_json::json!({"type":"form","action":{"type":"delete","value":deleted}}));
        f.input(serde_json::json!({"type":"cancel"}));
        assert_eq!(f.controller.view.id.as_ref(), Some(&deleted));
        assert_eq!(f.host.session.capture_workspace().unwrap(), capture);
        assert!(f.controller.manager.switcher_ids().contains(&deleted));
        f.input(serde_json::json!({"type":"form","action":{"type":"delete","value":deleted}}));
        f.input(serde_json::json!({"type":"submit","name":""}));
        let record = pollster::block_on(f.controller.manager.load(&deleted));
        if occupied == defaults.len() {
            assert!(f.controller.view.error.is_some());
            assert_eq!(f.controller.view.id.as_ref(), Some(&deleted));
            assert!(record.is_ok());
            assert_eq!(f.controller.manager.items().len(), count, "Deletion never adds a replacement row");
            assert_eq!(f.host.session.capture_workspace().unwrap(), capture);
        } else {
            let replacement = defaults[occupied];
            assert!(
                f.controller.view.error.is_none(),
                "{:?}",
                f.controller.view.error
            );
            assert_eq!(f.controller.view.id.as_deref(), Some(replacement));
            assert_eq!(record.unwrap_err().kind, ErrorKind::NotFound);
            assert!(
                !f.controller
                    .manager
                    .switcher_display_ids()
                    .contains(&deleted)
            );
            assert_eq!(
                f.controller.manager.items().len(),
                count - 1,
                "Deletion must not create a new workspace"
            );
            let saved = pollster::block_on(f.controller.manager.load(replacement))
                .unwrap()
                .entity
                .capture()
                .unwrap();
            let displayed = saved.clone();
            assert_eq!(f.host.session.capture_workspace().unwrap(), displayed);
            if occupied == 0 {
                assert_eq!(saved.working, capture.working);
            }
            f.input(serde_json::json!({"type":"open","page":"workspaces"}));
            assert!(!f.controller.view.rows.iter().any(|r| r.id == deleted));
            f.input(serde_json::json!({"type":"cancel"}));
            f.input(serde_json::json!({"type":"suspend"}));
            let reopened = WorkspaceManager::new(Store(f.backend.clone()), Platform::Web);
            let incoming = pollster::block_on(reopened.initialize(f.backend.now.get())).unwrap();
            assert_eq!(incoming.entity.id, replacement);
            assert_eq!(incoming.entity.capture().unwrap(), displayed);
        }
        for id in &defaults[..occupied] {
            let saved = pollster::block_on(f.controller.manager.load(id)).unwrap();
            assert_eq!(
                saved.claim.unwrap().owner,
                owner,
                "Deletion must not take another window’s workspace"
            );
        }
    }
}

#[test]
fn starting_layout_dialog_previews_without_saving_and_restore_is_undoable() {
    for builtin in [None, Some(DEFAULT_WORKSPACES[0]), Some(DEFAULT_WORKSPACES[1]), Some(DEFAULT_WORKSPACES[2])] {
        let mut f = Fixture::new();
        f.host.session.set_viewport([1200., 900.], [1200, 900]).unwrap();
        let baseline = if let Some((id, preset)) = builtin {
            // Persist an older baseline with user edits, so ordinary adoption must
            // preserve it and only explicit Restore selects the current default.
            let mut old = layer_ui::DockLayout::for_platform(Platform::Web);
            old.header.size = layer_ui::HeaderSize::Large;
            let mut edited = old.clone();
            edited.header.size = layer_ui::HeaderSize::Small;
            let mut edit = layer_ui::LayoutEdit::starting(&old);
            edit.append(&edited, layer_ui::LayoutChange::Automatic);
            assert!(edit.step(false));
            let history = edit.into_history();
            let mut database: serde_json::Value = serde_json::from_str(&f.backend.database.borrow().encoded().unwrap()).unwrap();
            database["items"][id]["entity"]["content"] = serde_json::to_value(ItemContent::Workspace {
                history, baseline: Box::new(old.clone()),
            }).unwrap();
            *f.backend.database.borrow_mut() = BrowserDatabase::decode(&database.to_string()).unwrap();
            f.input(serde_json::json!({"type":"switch", "id":id}));
            old.resolve_settings_defaults(preset);
            assert_eq!(f.host.session.capture_workspace().unwrap().history.layout(), &old);
            assert!(f.host.session.command(layer_ui::CommandId::ResetLayout).enabled,
                "An unchanged old baseline must still offer the latest default");
            preset.layout(Platform::Web)
        } else {
            f.controller.manager.current().unwrap().starting_layout(Platform::Web).unwrap()
        };
        f.action(serde_json::json!({"type":"move_panel","panel":"toolbar","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
        f.action(serde_json::json!({"type":"set_brush_size","value":73}));
        f.save();
        let before = f.host.session.capture_workspace().unwrap();
        let before_layout = f.host.session.state().workspace.layout.clone();
        let baseline = before_layout.starting_layout_candidate(&baseline, false).unwrap();
        assert_ne!(before.history.layout(), &baseline);
        for confirm in [false, true] {
            let saved = f.controller.manager.current().unwrap();
            f.input(serde_json::json!({"type":"form","action":{"type":"reset","value":saved.id}}));
            assert_eq!(layer_ui::durable_layout(&f.host.session.state().workspace.layout), baseline);
            assert_eq!(f.host.session.capture_workspace().unwrap(), before);
            f.save();
            assert_eq!(
                f.controller.manager.current().unwrap(),
                saved,
                "preview is never persisted"
            );
            let prompt = f.controller.view.prompt.as_ref().unwrap();
            let expected = f
                .controller
                .manager
                .form_prompt(
                    &ManagerAction::Reset(saved.id.clone()),
                    Some(&saved.metadata),
                )
                .unwrap();
            assert_eq!(prompt.message, expected.message);
            assert!(prompt.message.contains(&format!("{} → {}", f.host.session.localization().text(layer_ui::MessageId::WORKSPACE_MENU),
                f.host.session.command(layer_ui::CommandId::UndoWorkspace).label)));
            if builtin.is_some() {
                assert!(prompt.message.contains("latest default"));
            } else {
                assert!(prompt.message.contains("saved starting layout"));
            }
            if confirm {
                let prompt = f.controller.view.prompt_id;
                f.controller
                    .input(&mut f.host.session, serde_json::from_value(serde_json::json!({"type":"submit","prompt":prompt,"name":""})).unwrap(), f.backend.now.get())
                    .unwrap();
                assert_eq!(
                    layer_ui::durable_layout(&f.host.session.state().workspace.layout),
                    baseline,
                    "the outgoing layout is never presented between confirmation and adoption"
                );
                f.pump();
            } else {
                f.input(serde_json::json!({"type":"cancel"}));
            }
            if !confirm {
                assert_eq!(f.host.session.capture_workspace().unwrap(), before);
                assert_eq!(
                    f.host.session.state().workspace.layout,
                    before_layout
                );
            }
        }
        let restored = f.host.session.capture_workspace().unwrap();
        assert!(!f.host.session.command(layer_ui::CommandId::ResetLayout).enabled);
        assert_eq!(restored.history.layout(), &baseline);
        assert_eq!(restored.working, before.working);
        assert_eq!(restored.history.head.undo.len(), before.history.head.undo.len() + 1);
        f.action(serde_json::json!({"type":"invoke","command":"undo_workspace"}));
        assert_eq!(
            &layer_ui::durable_layout(&f.host.session.state().workspace.layout),
            before.history.layout()
        );
        f.action(serde_json::json!({"type":"invoke","command":"redo_workspace"}));
        assert_eq!(layer_ui::durable_layout(&f.host.session.state().workspace.layout), baseline);
    }
}

#[test]
fn previews_cancel_pending_replies_and_never_publish_temporary_layouts() {
    let mut f = Fixture::new();
    let original = f.controller.view.id.clone().unwrap();
    f.input(serde_json::json!({"type":"form","action":{"type":"new"}}));
    f.input(serde_json::json!({"type":"submit","name":"Painting"}));
    let painting = f.controller.view.id.clone().unwrap();
    assert_ne!(painting, original);
    f.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
    f.action(serde_json::json!({"type":"invoke","command":"eraser"}));
    f.save();
    let saved = f.controller.manager.current().unwrap();
    let capture = f.host.session.capture_workspace().unwrap();
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    let (release, gate) = async_channel::bounded(1);
    *f.backend.load_gate.borrow_mut() = Some(gate);
    f.input(serde_json::json!({"type":"select","id":original}));
    assert!(!f.controller.view.enabled);
    f.input(serde_json::json!({"type":"dismiss"}));
    let _ = release.try_send(());
    f.pump();
    assert!(f.controller.view.page.is_none());
    assert_eq!(f.host.session.capture_workspace().unwrap(), capture);
    assert_eq!(f.controller.manager.current().unwrap(), saved);
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    f.input(serde_json::json!({"type":"select","id":original}));
    assert_eq!(f.controller.view.id.as_deref(), Some(painting.as_str()));
    assert_eq!(f.host.session.capture_workspace().unwrap(), capture);
    f.input(serde_json::json!({"type":"dismiss"}));
    f.input(serde_json::json!({"type":"open","page":"history"}));
    f.input(serde_json::json!({"type":"select","id":"r0"}));
    assert_eq!(f.host.session.capture_workspace().unwrap(), capture);
    f.input(serde_json::json!({"type":"confirm"}));
    let restored = f.host.session.capture_workspace().unwrap();
    assert_eq!(restored.working, capture.working);
    assert_eq!(restored.history.head.undo.len(), capture.history.head.undo.len() + 1);
    f.action(serde_json::json!({"type":"invoke","command":"undo_workspace"}));
    assert_eq!(
        f.host.session.capture_workspace().unwrap().history.layout(),
        capture.history.layout()
    );
}
#[test]
fn save_failure_lost_ack_suspend_and_restart_preserve_working_history() {
    let mut f = Fixture::new();
    let id = f.controller.view.id.clone();
    f.backend.lose_reply.set(true);
    f.action(serde_json::json!({"type":"invoke","command":"eraser"}));
    f.save();
    assert!(!f.controller.manager.dirty());
    assert!(f.controller.view.error.is_none());
    f.backend.fail.set(true);
    f.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
    f.save();
    assert!(f.controller.manager.dirty());
    assert!(f.controller.view.error.is_some());
    let expected = f.host.session.capture_workspace().unwrap();
    f.input(serde_json::json!({"type":"suspend"}));
    assert!(f.controller.view.error.is_some());
    assert_eq!(f.host.session.capture_workspace().unwrap(), expected);
    f.backend.fail.set(false);
    f.input(serde_json::json!({"type":"resume"}));
    f.input(serde_json::json!({"type":"retry"}));
    assert!(!f.controller.manager.dirty());
    assert!(f.controller.view.error.is_none());
    f.input(serde_json::json!({"type":"suspend"}));
    assert!(!f.controller.manager.lease_valid(f.backend.now.get()));
    f.input(serde_json::json!({"type":"resume"}));
    // Renewal is deliberately due on resume, even before the old lease deadline.
    assert!(f.controller.manager.lease_valid(f.backend.now.get()));
    f.backend.now.set(12000);
    f.pump();
    assert!(f.controller.manager.lease_valid(12000));
    assert!(f.controller.view.error.is_none());
    f.input(serde_json::json!({"type":"suspend"}));
    let manager = WorkspaceManager::new(Store(f.backend.clone()), Platform::Web);
    let incoming = pollster::block_on(manager.initialize(12000)).unwrap();
    assert_eq!(Some(incoming.entity.id.clone()), id);
    let saved = incoming.entity.capture().unwrap();
    assert_eq!(saved.working, expected.working);
    assert_eq!(saved.history.layout(), expected.history.layout());
    assert_eq!(saved.history.head.undo, expected.history.head.undo);
}

#[test]
fn default_switches_preserve_editing_and_brush_reset_is_shared() {
    let mut f = Fixture::new();
    let original = f.controller.view.id.clone().unwrap();
    let initial = f.host.session.capture_workspace().unwrap();
    let painter = "builtin:workspace:painter";
    f.input(serde_json::json!({"type":"switch","id":painter}));
    f.action(serde_json::json!({"type":"set_brush_size","value":73.0}));
    f.action(serde_json::json!({"type":"invoke","command":"eraser"}));
    f.action(serde_json::json!({"type":"set_brush_size","value":91.0}));
    f.action(serde_json::json!({"type":"set_color","rgba":[0.2,0.3,0.4,1.0]}));
    f.save();
    let edited = f.host.session.capture_workspace().unwrap();
    let editing = f.host.session.editing_state();
    f.input(serde_json::json!({"type":"switch","id":"builtin:workspace:photographer"}));
    assert_eq!(f.host.session.editing_state(), editing);
    f.input(serde_json::json!({"type":"switch","id":painter}));
    assert_eq!(f.host.session.capture_workspace().unwrap(), edited);
    f.input(serde_json::json!({"type":"form","action":{"type":"reset_brushes"}}));
    f.input(serde_json::json!({"type":"cancel"}));
    assert_eq!(f.host.session.capture_workspace().unwrap(), edited);
    f.input(serde_json::json!({"type":"form","action":{"type":"reset_brushes"}}));
    f.input(serde_json::json!({"type":"submit","name":""}));
    let reset = f.host.session.capture_workspace().unwrap();
    assert_eq!(reset.history, edited.history);
    let mut expected = editing;
    assert!(!expected.tools.overrides.is_empty());
    expected.tools.overrides.clear();
    assert_eq!(reset, edited);
    assert_eq!(f.host.session.editing_state(), expected);
    assert_eq!(*f.controller.manager.editing().unwrap(), expected);
    f.input(serde_json::json!({"type":"form","action":{"type":"rename","value":painter}}));
    f.input(serde_json::json!({"type":"submit","name":"My Painter"}));
    assert!(
        f.controller
            .view
            .error
            .as_deref()
            .is_some_and(|error| error.contains("cannot be renamed"))
    );
    assert_eq!(
        f.controller
            .manager
            .items()
            .iter()
            .find(|i| i.id == painter)
            .unwrap()
            .metadata
            .name,
        "Sketch"
    );
    f.input(serde_json::json!({"type":"cancel"}));
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    let row = f
        .controller
        .view
        .rows
        .iter()
        .find(|r| r.id == painter)
        .unwrap();
    assert!(!row.actions.iter().any(|b| {
        b.enabled && matches!(b.action, ManagerAction::Rename(_) | ManagerAction::Delete(_))
    }));
    f.input(serde_json::json!({"type":"dismiss"}));
    assert!(
        pollster::block_on(
            f.controller
                .manager
                .delete_item(painter, None, f.backend.now.get())
        )
        .is_err()
    );
    f.input(serde_json::json!({"type":"switch","id":original}));
    assert_eq!(f.host.session.capture_workspace().unwrap(), initial);
}

#[test]
fn failed_creation_keeps_recovery_visible_and_retries_immutable_delivery() {
    let mut f = Fixture::new();
    let original = f.controller.view.id.clone();
    let pins = f.controller.manager.switcher_ids();
    f.input(serde_json::json!({"type":"form","action":{"type":"new"}}));
    f.backend.fail.set(true);
    f.input(serde_json::json!({"type":"submit","name":"Painting"}));
    assert!(f.controller.view.error.is_some());
    assert!(f.controller.view.status.as_ref().is_some_and(|s| s.actions.iter().any(|b| b.action == ManagerAction::RetryStorage && b.primary)));
    assert_eq!(f.controller.view.id, original);
    assert_eq!(f.controller.manager.switcher_ids(), pins);
    let failed = f.backend.deliveries.borrow().last().unwrap().clone();
    f.input(serde_json::json!({"type":"cancel"}));
    assert!(
        f.controller.view.error.is_some(),
        "Cancel keeps the failed delivery available for recovery"
    );
    f.input(serde_json::json!({"type":"form","action":{"type":"new"}}));
    f.backend.fail.set(false);
    f.input(serde_json::json!({"type":"submit","name":"Painting"}));
    assert!(f.controller.view.error.is_none());
    assert_ne!(f.controller.view.id, original);
    assert_eq!(f.controller.view.name, "Painting");
    assert!(
        f.controller
            .manager
            .switcher_ids()
            .contains(f.controller.view.id.as_ref().unwrap())
    );
    assert_eq!(
        f.backend
            .deliveries
            .borrow()
            .iter()
            .filter(|id| **id == failed)
            .count(),
        2
    );
    assert_eq!(
        f.controller
            .manager
            .items()
            .iter()
            .filter(|i| i.metadata.name == "Painting")
            .count(),
        1
    );
}

#[test]
fn new_workspaces_are_pinned_without_repinning_hidden_workspaces() {
    let mut f = Fixture::new();
    let original = f.controller.view.id.clone().unwrap();
    let painter = DEFAULT_WORKSPACES[0].0;
    f.input(serde_json::json!({"type":"edit_switcher","edit":{"type":"show","id":painter,"visible":false}}));
    let pins = f.controller.manager.switcher_ids();
    let revision = f.controller.view.switcher_revision;
    f.input(serde_json::json!({"type":"form","action":{"type":"new"}}));
    f.input(serde_json::json!({"type":"cancel"}));
    assert_eq!(f.controller.manager.switcher_ids(), pins);
    f.input(serde_json::json!({"type":"form","action":{"type":"new"}}));
    f.input(serde_json::json!({"type":"submit","name":"Sketching"}));
    let created = f.controller.view.id.clone().unwrap();
    let expected: Vec<_> = pins.into_iter().chain([created.clone()]).collect();
    assert_eq!(f.controller.manager.switcher_ids(), expected);
    assert!(
        f.controller.view.switcher_revision > revision,
        "creation notifies other windows of the new pin"
    );
    f.input(serde_json::json!({"type":"switch","id":original}));
    assert_eq!(f.controller.manager.switcher_ids(), expected);
    let reopened = WorkspaceManager::new(Store(f.backend.clone()), Platform::Web);
    pollster::block_on(async {
        reopened.refresh().await.unwrap();
        reopened.refresh_switcher().await.unwrap();
    });
    assert_eq!(reopened.switcher_ids(), expected);
    f.input(serde_json::json!({"type":"edit_switcher","edit":{"type":"show","id":created,"visible":false}}));
    f.input(serde_json::json!({"type":"switch","id":created}));
    assert!(
        !f.controller.manager.switcher_ids().contains(&created),
        "switching back does not repin an explicitly hidden workspace"
    );
}

#[test]
fn closing_before_adoption_drains_claims() {
    let mut f = Fixture::new();
    f.input(serde_json::json!({"type":"suspend"}));
    let mut closing = WorkspaceController::new_localized(Store(f.backend.clone()), Platform::Web, 1000, Localizer::shared(UiLanguage::English), Arc::new(|| {}));
    closing
        .input(&mut f.host.session, WorkspaceInput::Close, 1000)
        .unwrap();
    for _ in 0..20 {
        closing.tick(&mut f.host.session, 1000);
    }
    assert!(!closing.view.busy);
    assert!(
        !closing.view.ready,
        "A closing host must not wait for a canvas adoption"
    );
    assert!(closing.view.error.is_none());
}

#[test]
fn workspace_order_presents_accepted_moves_until_store_completion() {
    let mut f = Fixture::new();
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    let [p, i, h] = DEFAULT_WORKSPACES.map(|(id, _)| id.to_string());
    f.input(serde_json::json!({"type":"select","id":h}));
    let original = f.controller.manager.current_record().unwrap();
    let preview = f.host.session.state().workspace.layout.clone();
    let revision = f.controller.view.switcher_revision;
    let initial = f.controller.manager.workspace_ids();
    let custom = initial.iter().find(|id| ![&p, &i, &h].contains(id)).unwrap().clone();
    let ids = |rows: &[WorkspaceRow]| rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
    let assert_order = |f: &Fixture, order: &[String]| {
        assert_eq!(f.controller.view.order, order, "accepted order is visible before its store acknowledgement");
        assert_eq!(ids(&f.controller.view.rows), order, "manager rows follow the accepted order");
        let pins = f.controller.manager.switcher_ids();
        let mut display: Vec<_> = order.iter().filter(|id| pins.contains(id)).cloned().collect();
        assert_eq!(ids(&f.controller.view.switcher), display);
        if let Some(active) = f.controller.manager.active_id() && !display.contains(&active) { display.insert(0, active); }
        assert_eq!(ids(&f.controller.view.switcher_display), display);
        assert_eq!(f.controller.view.selected.as_ref(), Some(&h));
        assert_eq!(f.host.session.state().workspace.layout, preview);
        assert_eq!(f.controller.manager.current_record().unwrap(), original);
    };
    let edit = |f: &mut Fixture, id: &str, before: Option<&str>| {
        f.controller.input(&mut f.host.session, WorkspaceInput::EditSwitcher {
            edit: SwitcherEdit::Move { id: id.into(), before: before.map(str::to_string) },
        }, f.backend.now.get()).unwrap();
    };
    let (first, gate) = async_channel::bounded(1);
    *f.backend.order_gate.borrow_mut() = Some(gate);
    edit(&mut f, &h, Some(&p));
    let first_order = [h.clone(), p.clone(), i.clone(), custom.clone()];
    assert_order(&f, &first_order);
    f.pump();
    assert!(f.controller.view.switcher_busy);
    assert_eq!(f.controller.manager.workspace_ids(), initial);
    edit(&mut f, &p, None);
    let second_order = [h.clone(), i.clone(), custom.clone(), p.clone()];
    assert_order(&f, &second_order);
    f.pump();
    assert_order(&f, &second_order);
    let (second, gate) = async_channel::bounded(1);
    *f.backend.order_gate.borrow_mut() = Some(gate);
    first.try_send(()).unwrap();
    f.pump();
    assert_eq!(f.controller.manager.workspace_ids(), first_order);
    assert_order(&f, &second_order);
    second.try_send(()).unwrap();
    f.pump();
    assert_eq!(f.controller.manager.workspace_ids(), second_order);
    assert_order(&f, &second_order);
    assert!(!f.controller.view.switcher_busy);
    assert_eq!(f.controller.view.switcher_revision, revision + 2);

    let (failed, gate) = async_channel::bounded(1);
    *f.backend.order_gate.borrow_mut() = Some(gate);
    edit(&mut f, &p, Some(&h));
    let retried_order = [p.clone(), h.clone(), i.clone(), custom];
    assert_order(&f, &retried_order);
    f.pump();
    f.backend.fail_preferences.set(true);
    failed.try_send(()).unwrap();
    f.pump();
    assert_order(&f, &second_order);
    assert_eq!(f.controller.manager.workspace_ids(), second_order);
    assert!(f.controller.view.switcher_error.is_some());
    assert!(f.controller.view.error.is_none());
    assert!(!f.controller.view.switcher_busy);
    assert_eq!(f.controller.view.switcher_revision, revision + 2);
    f.backend.fail_preferences.set(false);
    let (retry, gate) = async_channel::bounded(1);
    *f.backend.order_gate.borrow_mut() = Some(gate);
    edit(&mut f, &p, Some(&h));
    assert_order(&f, &retried_order);
    assert!(f.controller.view.switcher_error.is_none());
    f.pump();
    retry.try_send(()).unwrap();
    f.pump();
    assert_order(&f, &retried_order);
    assert_eq!(f.controller.manager.workspace_ids(), retried_order);
    assert_eq!(f.controller.view.switcher_revision, revision + 3);
    assert!(!f.controller.view.switcher_busy);
    f.pump();
    assert_order(&f, &retried_order);
}

#[test]
fn switcher_edits_preserve_pending_preview_and_workspace_contents() {
    let mut f = Fixture::new();
    let revision = f.controller.view.switcher_revision;
    let original = f.controller.manager.current_record().unwrap();
    let [painter, illustrator, photographer] = DEFAULT_WORKSPACES.map(|(id, _)| id.to_string());
    assert_eq!(
        f.controller
            .view
            .switcher
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        [&painter, &illustrator, &photographer]
    );
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    let (release, gate) = async_channel::bounded(1);
    *f.backend.load_gate.borrow_mut() = Some(gate);
    f.input(serde_json::json!({"type":"select","id":painter}));
    assert!(!f.controller.view.enabled);
    f.input(serde_json::json!({"type":"edit_switcher","edit":{"type":"show","id":photographer,"visible":false}}));
    f.input(serde_json::json!({"type":"edit_switcher","edit":{"type":"move","id":photographer,"before":painter}}));
    assert_eq!(f.controller.view.selected.as_ref(), Some(&painter));
    assert!(
        !f.controller.view.enabled,
        "preference acknowledgement must not restart a pending preview"
    );
    assert_eq!(f.controller.view.order[0], photographer);
    assert_eq!(f.controller.view.switcher.len(), 2);
    assert_eq!(f.controller.view.switcher_revision, revision + 2);
    assert_eq!(f.controller.manager.current_record().unwrap(), original);
    release.try_send(()).unwrap();
    f.pump();
    let preview = f.host.session.state().workspace.layout.clone();
    assert!(f.controller.view.enabled);
    // Another window updates app preferences without claiming this workspace.
    let other = WorkspaceManager::new(Store(f.backend.clone()), Platform::Web);
    pollster::block_on(other.edit_switcher(SwitcherEdit::Move {
        id: illustrator.clone(),
        before: Some(painter.clone()),
    }))
    .unwrap();
    f.input(serde_json::json!({"type":"refresh_switcher"}));
    assert_eq!(f.controller.view.switcher[0].id, illustrator);
    assert_eq!(
        f.controller.view.switcher_revision,
        revision + 2,
        "refresh must not broadcast another edit"
    );
    assert_eq!(f.controller.view.selected.as_ref(), Some(&painter));
    assert_eq!(f.host.session.state().workspace.layout, preview);
    assert_eq!(f.controller.manager.current_record().unwrap(), original);
    f.input(serde_json::json!({"type":"edit_switcher","edit":{"type":"move","id":"missing","before":null}}));
    assert!(f.controller.view.switcher_error.is_some());
    assert!(
        f.controller.view.error.is_none(),
        "preference failures are separate from workspace saves"
    );
    assert_eq!(f.host.session.state().workspace.layout, preview);
    f.input(serde_json::json!({"type":"dismiss"}));
    assert_eq!(f.controller.view.switcher[0].id, illustrator);
    assert_eq!(f.controller.manager.current_record().unwrap(), original);
    assert_eq!(
        layer_ui::durable_layout(&f.host.session.state().workspace.layout),
        layer_ui::durable_layout(original.entity.capture().unwrap().history.layout())
    );
}

#[test]
fn a_layout_change_keeps_a_save_pending_until_its_debounced_save_lands() {
    let mut f = Fixture::new();
    assert!(!f.controller.save_pending());
    f.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
    assert!(f.controller.save_pending(), "a changed layout waits for its debounced save");
    let (release, gate) = async_channel::bounded(1);
    *f.backend.commit_gate.borrow_mut() = Some(gate);
    f.save();
    assert!(f.controller.save_pending(), "a save still being written is pending");
    release.try_send(()).unwrap();
    f.pump();
    assert!(!f.controller.save_pending());
}

#[test]
fn switcher_edit_during_autosave_is_acknowledged_without_interrupting_the_save() {
    let mut f = Fixture::new();
    f.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
    let capture = f.host.session.capture_workspace().unwrap();
    let revision = f.controller.view.switcher_revision;
    let (release, gate) = async_channel::bounded(1);
    *f.backend.commit_gate.borrow_mut() = Some(gate);
    f.save();
    assert!(f.controller.manager.saving());
    assert!(!f.controller.view.busy);
    let id = f.controller.view.switcher[0].id.clone();
    f.input(serde_json::json!({"type":"edit_switcher","edit":{"type":"show","id":id,"visible":false}}));
    assert_eq!(f.controller.view.switcher_revision, revision + 1);
    assert!(!f.controller.view.switcher.iter().any(|row| row.id == id));
    assert!(f.controller.manager.saving());
    release.try_send(()).unwrap();
    f.pump();
    assert!(!f.controller.manager.saving());
    assert!(!f.controller.manager.dirty());
    let saved = f.host.session.capture_workspace().unwrap();
    assert_eq!((saved.history.head, saved.working), (capture.history.head, capture.working));
    assert!(saved.history.unsaved.is_empty(), "the session lets go of stored revisions");
    assert!(f.controller.view.error.is_none());
}

#[test]
fn switcher_edits_wait_for_refresh_and_close_drains_them_in_order() {
    let mut f = Fixture::new();
    let revision = f.controller.view.switcher_revision;
    let id = f.controller.view.switcher[0].id.clone();
    let (release, gate) = async_channel::bounded(1);
    *f.backend.switcher_gate.borrow_mut() = Some(gate);
    f.input(serde_json::json!({"type":"refresh_switcher"}));
    assert!(f.controller.view.switcher_busy);
    for _ in 0..3 {
        f.input(serde_json::json!({"type":"edit_switcher","edit":{"type":"toggle","id":id}}));
    }
    assert_eq!(f.controller.view.switcher_revision, revision);
    f.input(serde_json::json!({"type":"close"}));
    assert!(!f.controller.view.closed);
    release.try_send(()).unwrap();
    f.pump();
    assert_eq!(f.controller.view.switcher_revision, revision + 3);
    assert!(f.controller.view.closed);
    assert!(!f.controller.view.switcher.iter().any(|row| row.id == id));
    assert!(!f.controller.view.switcher_busy);
    assert!(f.controller.view.error.is_none());
    assert!(f.controller.view.switcher_error.is_none());
}

#[test]
fn unpinned_current_workspace_is_temporary_and_previews_do_not_replace_it() {
    let mut f = Fixture::new();
    let [p, i, h] = DEFAULT_WORKSPACES.map(|(id, _)| id.to_string());
    let shown = |f: &Fixture| {
        f.controller
            .view
            .switcher_display
            .iter()
            .map(|row| row.id.clone())
            .collect::<Vec<_>>()
    };
    f.input(serde_json::json!({"type":"switch","id":i}));
    let original = f.controller.manager.current_record().unwrap();
    let order = f.controller.view.order.clone();
    f.input(
        serde_json::json!({"type":"edit_switcher","edit":{"type":"show","id":i,"visible":false}}),
    );
    assert_eq!(shown(&f), [i.clone(), p.clone(), h.clone()]);
    assert_eq!(f.controller.manager.switcher_ids(), [p.clone(), h.clone()]);
    assert_eq!(f.controller.view.order, order);
    assert_eq!(f.controller.manager.current_record().unwrap(), original);

    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    f.input(serde_json::json!({"type":"select","id":p}));
    assert_eq!(shown(&f), [i.clone(), p.clone(), h.clone()]);
    f.input(serde_json::json!({"type":"dismiss"}));
    let displayed = original.clone();
    assert_eq!(f.controller.manager.current_record().unwrap(), displayed);

    // Pinning returns it to the saved order without duplicating it.
    f.input(
        serde_json::json!({"type":"edit_switcher","edit":{"type":"show","id":i,"visible":true}}),
    );
    assert_eq!(shown(&f), [p.clone(), i.clone(), h.clone()]);
    f.input(
        serde_json::json!({"type":"edit_switcher","edit":{"type":"show","id":i,"visible":false}}),
    );
    f.input(serde_json::json!({"type":"switch","id":p}));
    assert_eq!(shown(&f), [p.clone(), h.clone()]);
    f.input(serde_json::json!({"type":"switch","id":i}));
    assert_eq!(shown(&f), [i.clone(), p.clone(), h.clone()]);

    for id in [&p, &h] {
        f.input(serde_json::json!({"type":"edit_switcher","edit":{"type":"show","id":id,"visible":false}}));
    }
    assert_eq!(shown(&f).as_slice(), std::slice::from_ref(&i));
    assert!(f.controller.view.switcher.is_empty());
    f.input(serde_json::json!({"type":"switch","id":"missing-workspace"}));
    assert!(f.controller.view.error.is_some());
    assert_eq!(shown(&f), [i]);
    f.input(serde_json::json!({"type":"switch","id":p}));
    assert_eq!(shown(&f), [p]);
    assert!(f.controller.view.switcher.is_empty());
    assert_eq!(f.controller.view.order, order);

    // A window without an adopted workspace sees only the saved pins.
    let other = WorkspaceManager::new(Store(f.backend.clone()), Platform::Web);
    pollster::block_on(async {
        other.refresh().await.unwrap();
        other.refresh_switcher().await.unwrap();
    });
    assert!(other.switcher_display_ids().is_empty());
}

#[test]
fn host_workspace_requests_complete_once() {
    let mut f = Fixture::new();
    let pending = |f: &Fixture| {
        f.host
            .session
            .state()
            .requests
            .iter()
            .filter(|r| matches!(r.kind, layer_ui::HostRequestKind::Workspace { .. }))
            .count()
    };
    f.action(serde_json::json!({"type":"workspace_manager","command":{"type":"manage"}}));
    f.action(serde_json::json!({"type":"workspace_manager","command":{"type":"new"}}));
    assert_eq!(pending(&f), 2);
    f.pump();
    assert_eq!(pending(&f), 0);
    assert_eq!(f.controller.view.page, Some(ManagerPage::Workspaces));
    assert_eq!(f.controller.view.prompt_action, Some(ManagerAction::New));
    f.input(serde_json::json!({"type":"cancel"}));
    f.input(serde_json::json!({"type":"dismiss"}));
    f.pump();
    assert!(f.controller.view.page.is_none());
    assert!(
        f.controller.view.prompt.is_none(),
        "a completed request is never replayed"
    );
    f.action(serde_json::json!({"type":"workspace_manager","command":{"type":"manage_toolbars"}}));
    f.pump();
    assert_eq!(pending(&f), 0);
    assert!(!f.host.session.state().customization.is_open());
    assert_eq!(f.controller.view.page, Some(ManagerPage::ThisWorkspace));
}

#[test]
fn transient_renew_error_keeps_editing_but_takeover_goes_read_only() {
    let mut f = Fixture::new();
    let id = f.controller.view.id.clone().unwrap();
    let brush = |size: f64| serde_json::json!({"type":"set_brush_size","value":size});
    *f.backend.fail_renew.borrow_mut() = Some(ErrorKind::Unavailable);
    f.backend.now.set(f.backend.now.get() + OWNER_RENEW_MS);
    f.pump();
    assert!(f.controller.view.error.is_some());
    assert!(!f.controller.view.owner_lost);
    f.action(brush(41.0));
    *f.backend.fail_renew.borrow_mut() = None;
    f.backend.now.set(f.backend.now.get() + OWNER_RENEW_MS);
    f.pump();
    assert!(f.controller.view.error.is_none());
    f.save();
    assert!(!f.controller.manager.dirty());
    f.backend.now.set(f.backend.now.get() + OWNER_LEASE_MS + 1);
    let (mut peer, mut peer_host) = new_web_tab(&f.backend, None, f.backend.now.get());
    assert_eq!(peer.view.id.as_deref(), Some(id.as_str()));
    for _ in 0..20 {
        f.controller.tick(&mut f.host.session, f.backend.now.get());
        peer.tick(&mut peer_host.session, f.backend.now.get());
    }
    assert!(!f.controller.view.owner_lost, "clean window falls back writable on visible peer takeover");
    assert_ne!(f.controller.view.id.as_deref(), Some(id.as_str()));
    assert_eq!(f.host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable);

    let fallback_id = f.controller.view.id.clone().unwrap();
    f.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
    assert!(f.controller.manager.has_unsaved_workspace());
    f.backend.now.set(f.backend.now.get() + OWNER_LEASE_MS + 1);
    let (mut peer2, mut peer2_host) = new_web_tab(&f.backend, None, f.backend.now.get());
    peer2.input(&mut peer2_host.session, WorkspaceInput::Switch { id: fallback_id.clone() }, f.backend.now.get()).unwrap();
    pump_tab(&mut peer2, &mut peer2_host, &f.backend);
    assert_eq!(peer2.view.id.as_deref(), Some(fallback_id.as_str()));
    for _ in 0..20 {
        f.controller.tick(&mut f.host.session, f.backend.now.get());
        peer2.tick(&mut peer2_host.session, f.backend.now.get());
    }
    assert!(f.controller.view.owner_lost, "dirty window protects edits and goes read-only on takeover");
    assert!(f.controller.view.error.is_some());
    assert!(
        f.host
            .dispatch(serde_json::from_value::<UiAction>(brush(52.0)).unwrap())
            .is_err()
    );
}

fn action(action: ManagerAction) -> serde_json::Value {
    serde_json::json!({"type":"action","action":action})
}

fn toolbar_names(f: &Fixture) -> Vec<String> {
    f.host
        .session
        .state()
        .workspace
        .layout
        .panels
        .iter()
        .filter(|p| p.id.kind() == layer_ui::PanelKind::Tiles)
        .map(|p| p.canonical_title().to_string())
        .collect()
}

fn saved_toolbar(f: &Fixture, name: &str) -> Option<ItemSummary> {
    f.controller
        .manager
        .items()
        .into_iter()
        .find(|i| i.metadata.kind == ItemKind::Toolbar && i.metadata.name == name)
}

#[test]
fn toolbar_install_is_one_undo_step_and_retry_flushes_without_reinstalling() {
    let mut f = Fixture::new();
    f.input(serde_json::json!({"type":"form","action":{"type":"new_toolbar","value":null}}));
    f.input(serde_json::json!({"type":"submit","name":"Taken"}));
    f.save();
    let before = f.host.session.state().workspace.layout.clone();
    f.input(serde_json::json!({"type":"form","action":{"type":"new_toolbar","value":null}}));
    let prompt = f.controller.view.prompt.clone().unwrap();
    assert_eq!(prompt.name.as_deref(), Some("New Toolbar"));
    assert_eq!(prompt.selected.as_deref(), Some(""));
    f.input(serde_json::json!({"type":"submit","name":"Taken"}));
    assert!(
        f.controller.view.error.is_some(),
        "typed toolbar names must not collide"
    );
    assert_eq!(f.host.session.state().workspace.layout, before);
    f.backend.fail.set(true);
    f.input(serde_json::json!({"type":"submit","name":"Inks"}));
    f.save();
    assert!(f.controller.view.error.is_some());
    assert!(f.controller.view.status.as_ref().is_some_and(|s| s.actions.iter().any(|b| b.action == ManagerAction::RetryStorage && b.primary)));
    assert!(f.controller.view.prompt.is_none());
    let installed = |f: &Fixture| toolbar_names(f).iter().filter(|n| *n == "Inks").count();
    assert_eq!(installed(&f), 1);
    f.backend.fail.set(false);
    f.input(serde_json::json!({"type":"retry"}));
    assert!(f.controller.view.error.is_none());
    assert!(!f.controller.manager.dirty());
    assert_eq!(installed(&f), 1, "retry flushes without reinstalling");
    let saved = f.controller.manager.current().unwrap().capture().unwrap();
    let shown = f.host.session.capture_workspace().unwrap();
    assert_eq!(saved.history.layout(), shown.history.layout());
    f.action(serde_json::json!({"type":"invoke","command":"undo_workspace"}));
    assert_eq!(
        layer_ui::durable_layout(&f.host.session.state().workspace.layout),
        layer_ui::durable_layout(&before)
    );
}

#[test]
fn saved_toolbar_save_add_rename_delete_are_independent_copies() {
    let mut f = Fixture::new();
    f.input(serde_json::json!({"type":"open","page":"this_workspace"}));
    let row = f.controller.view.rows[0].clone();
    let panel: layer_ui::Panel = serde_json::from_str(&row.id).unwrap();
    f.input(serde_json::json!({"type":"select","id":row.id}));
    assert!(f.controller.view.details.is_some());
    f.input(action(ManagerAction::SaveToolbar(panel)));
    assert_eq!(
        f.controller.view.prompt.as_ref().unwrap().name.as_deref(),
        Some(row.title.as_str())
    );
    f.input(serde_json::json!({"type":"submit","name":"Saved Ink"}));
    let saved = saved_toolbar(&f, "Saved Ink").unwrap().id;
    f.input(serde_json::json!({"type":"open","page":"toolbar_library"}));
    f.input(serde_json::json!({"type":"select","id":saved}));
    let details = f.controller.view.details.clone().unwrap();
    assert!(
        details
            .actions
            .iter()
            .any(|b| b.action == ManagerAction::UpdateToolbar(saved.clone()) && b.enabled)
    );
    assert_eq!(f.controller.view.primary, "Add to Workspace");
    f.input(serde_json::json!({"type":"confirm"}));
    assert!(f.controller.view.page.is_none());
    assert!(toolbar_names(&f).contains(&"Saved Ink".to_string()));
    f.input(serde_json::json!({"type":"open","page":"toolbar_library"}));
    f.input(serde_json::json!({"type":"form","action":{"type":"rename","value":saved}}));
    assert!(f.controller.view.prompt.as_ref().unwrap().description.is_some());
    f.input(serde_json::json!({"type":"submit","name":"Renamed Ink","description":"Pens"}));
    let renamed = saved_toolbar(&f, "Renamed Ink").unwrap();
    assert_eq!(renamed.metadata.description, "Pens");
    assert!(toolbar_names(&f).contains(&"Saved Ink".to_string()));
    f.input(serde_json::json!({"type":"form","action":{"type":"delete","value":saved}}));
    f.input(serde_json::json!({"type":"submit"}));
    assert!(saved_toolbar(&f, "Renamed Ink").is_none());
    assert!(toolbar_names(&f).contains(&"Saved Ink".to_string()));
    f.input(serde_json::json!({"type":"dismiss"}));
    f.save();
    let stored = f.controller.manager.current().unwrap().capture().unwrap();
    assert!(
        stored
            .history
            .layout()
            .panels
            .iter()
            .any(|p| p.canonical_title() == "Saved Ink")
    );
}

#[test]
fn toolbar_pages_skip_layout_preview_and_reject_stale_actions() {
    let mut f = Fixture::new();
    f.input(serde_json::json!({"type":"open","page":"this_workspace"}));
    let row = f.controller.view.rows[0].clone();
    let panel: layer_ui::Panel = serde_json::from_str(&row.id).unwrap();
    f.input(serde_json::json!({"type":"select","id":row.id}));
    f.input(action(ManagerAction::SaveToolbar(panel)));
    f.input(serde_json::json!({"type":"submit","name":"Library Ink"}));
    let saved = saved_toolbar(&f, "Library Ink").unwrap().id;
    let layout = f.host.session.state().workspace.layout.clone();
    f.input(serde_json::json!({"type":"open","page":"toolbar_library"}));
    let (release, gate) = async_channel::bounded(1);
    *f.backend.load_gate.borrow_mut() = Some(gate);
    f.input(serde_json::json!({"type":"select","id":saved}));
    assert!(f.controller.view.loading);
    assert_eq!(f.host.session.state().workspace.layout, layout);
    f.input(serde_json::json!({"type":"open","page":"this_workspace"}));
    let _ = release.try_send(());
    f.pump();
    assert!(
        f.controller.view.details.is_none(),
        "a late library read cannot replace the current page"
    );
    f.input(serde_json::json!({"type":"select","id":row.id}));
    assert_eq!(f.host.session.state().workspace.layout, layout);
    let names = toolbar_names(&f);
    f.input(action(ManagerAction::AddToolbar(saved.clone())));
    f.input(action(ManagerAction::DeleteToolbar(layer_ui::Panel::Layers)));
    assert_eq!(toolbar_names(&f), names);
    assert_eq!(f.controller.view.page, Some(ManagerPage::ThisWorkspace));
    let visible = f.host.session.state().workspace.layout.panel_group(panel).is_some();
    f.input(action(ManagerAction::ShowToolbar(panel, visible)));
    assert_eq!(
        f.host.session.state().workspace.layout.panel_group(panel).is_some(),
        visible
    );
    f.input(action(ManagerAction::ShowToolbar(panel, !visible)));
    assert_eq!(
        f.host.session.state().workspace.layout.panel_group(panel).is_some(),
        !visible
    );
    assert_eq!(
        f.controller.view.details.as_ref().unwrap().actions[0].action,
        ManagerAction::ShowToolbar(panel, visible)
    );
}

#[test]
fn phone_manager_selection_keeps_the_live_layout_until_confirmation() {
    for page in ["workspaces", "history"] {
        let mut f = Fixture::for_platform(Platform::Gtk);
        f.action(serde_json::json!({"type":"move_panel","panel":"toolbar","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
        f.save();
        f.host.session.set_viewport([412., 891.], [412, 891]).unwrap();
        assert!(f.host.session.phone_layout().is_some());
        let before = f.host.session.capture_workspace().unwrap();
        let live = f.host.session.state().workspace.layout.clone();
        let selected = if page == "workspaces" { "builtin:workspace:photographer" } else { "r0" };
        let expected = if page == "workspaces" {
            pollster::block_on(f.controller.manager.load(selected)).unwrap().entity.capture().unwrap().history.layout().clone()
        } else {
            let active = f.controller.manager.active_id().unwrap();
            pollster::block_on(f.controller.manager.layout_revision(&active, selected)).unwrap().layout
        };
        f.input(serde_json::json!({"type":"open","page":page}));
        f.input(serde_json::json!({"type":"select","id":selected}));
        assert_eq!(f.controller.view.selected.as_deref(), Some(selected));
        assert!(f.controller.view.enabled);
        if page == "workspaces" { assert!(f.controller.view.details.is_some()); }
        assert_eq!(f.host.session.state().workspace.layout, live);
        assert_eq!(f.host.session.capture_workspace().unwrap(), before);
        f.input(serde_json::json!({"type":"confirm"}));
        assert_eq!(f.host.session.capture_workspace().unwrap().history.layout(), &expected);
        assert!(f.controller.view.page.is_none());
    }
}

#[test]
fn discard_close_releases_claims_without_saving_and_resume_cancels() {
    let mut f = Fixture::new();
    let id = f.controller.view.id.clone().unwrap();
    let saved = f.controller.manager.current_record().unwrap();
    f.backend.fail.set(true);
    f.action(serde_json::json!({"type":"set_brush_size","value":61.0}));
    f.input(serde_json::json!({"type":"close"}));
    assert!(f.controller.view.closing);
    assert!(!f.controller.view.closed);
    assert!(f.controller.view.error.is_some());
    f.input(serde_json::json!({"type":"resume"}));
    assert!(!f.controller.view.closing);
    f.pump();
    assert!(f.controller.manager.lease_valid(f.backend.now.get()));
    f.input(serde_json::json!({"type":"close"}));
    assert!(f.controller.view.closing);
    assert!(f.controller.view.error.is_some());
    f.input(serde_json::json!({"type":"discard_close"}));
    assert!(f.controller.view.closed);
    assert!(!f.controller.view.closing);
    let stored = pollster::block_on(f.controller.manager.load(&id)).unwrap();
    assert!(stored.claim.is_none());
    assert_eq!(stored.entity, saved.entity);
    f.input(serde_json::json!({"type":"resume"}));
    assert!(!f.controller.view.closed);
    f.input(serde_json::json!({"type":"close"}));
    assert!(f.controller.view.closing && !f.controller.view.closed && f.controller.view.error.is_some(), "an answer that drops the layout counts for one close");
}

#[test]
fn a_window_that_stays_open_after_its_workspace_closed_claims_it_again() {
    let mut f = Fixture::new();
    let id = f.controller.view.id.clone().unwrap();
    f.input(serde_json::json!({"type":"close"}));
    assert!(f.controller.view.closed);
    assert!(pollster::block_on(f.controller.manager.load(&id)).unwrap().claim.is_none());
    f.input(serde_json::json!({"type":"resume"}));
    f.pump();
    assert!(!f.controller.view.closed && f.controller.manager.lease_valid(f.backend.now.get()));
    assert!(pollster::block_on(f.controller.manager.load(&id)).unwrap().claim.is_some());
}

#[test]
fn constructor_wakes_the_first_pending_startup_reply() {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    let backend = Rc::new(Backend::default());
    backend.now.set(1000);
    let (release, gate) = async_channel::bounded(1);
    *backend.editing_gate.borrow_mut() = Some(gate);
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let mut controller = WorkspaceController::new_localized(
        Store(backend), Platform::Web, 1000, Localizer::shared(UiLanguage::English),
        Arc::new(move || { counter.fetch_add(1, Ordering::SeqCst); }),
    );
    let mut host = crate::test_support::uncovered(layer_host::NativeHost::new(Platform::Web).unwrap());
    controller.tick(&mut host.session, 1000);
    assert!(!controller.view.ready);
    assert_eq!(wakes.load(Ordering::SeqCst), 0);
    release.try_send(()).unwrap();
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    controller.tick(&mut host.session, 1000);
    assert!(controller.view.ready);
}

#[test]
fn wake_fires_on_store_reply_and_stop_disarms() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let mut f = Fixture::with_wake(Platform::Web, Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    for (index, id) in [DEFAULT_WORKSPACES[0].0, DEFAULT_WORKSPACES[2].0]
        .into_iter()
        .enumerate()
    {
        if index == 1 {
            f.controller.stop();
        }
        let (release, gate) = async_channel::bounded(1);
        *f.backend.load_gate.borrow_mut() = Some(gate);
        f.input(serde_json::json!({"type":"select","id":id}));
        assert!(f.controller.view.loading);
        let before = wakes.load(Ordering::SeqCst);
        release.try_send(()).unwrap();
        assert_eq!(wakes.load(Ordering::SeqCst), before + usize::from(index == 0));
        f.pump();
        assert!(!f.controller.view.loading);
    }
}

#[test]
fn focus_target_carries_owner_and_failed_focus_sets_error() {
    let mut f = Fixture::new();
    let original = f.controller.view.id.clone();
    let painter = DEFAULT_WORKSPACES[0].0;
    let other = WorkspaceManager::new(Store(f.backend.clone()), Platform::Web);
    let taken = pollster::block_on(other.prepare_switch(painter, f.backend.now.get())).unwrap();
    other.activate(taken);
    let target = Some(FocusTarget {
        id: painter.into(),
        owner: other.owner.id.clone(),
    });
    f.input(serde_json::json!({"type":"switch","id":painter}));
    assert_eq!(f.controller.view.focus_window, target);
    assert_eq!(f.controller.view.id, original);
    f.input(serde_json::json!({"type":"focus_failed","error":"The other window is unavailable."}));
    assert_eq!(
        f.controller.view.error.as_deref(),
        Some("The other window is unavailable.")
    );
    assert!(f.controller.view.focus_window.is_none());
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    f.input(serde_json::json!({"type":"select","id":painter}));
    assert_eq!(f.controller.view.primary, "Switch to Window");
    f.input(serde_json::json!({"type":"confirm"}));
    assert_eq!(f.controller.view.focus_window, target);
    assert!(f.controller.view.page.is_none());
    assert_eq!(f.controller.view.id, original);
}

fn binding(f: &Fixture, key: &str) -> Option<String> {
    match pollster::block_on(
        Store(f.backend.clone()).execute(StoreRequest::Binding { key: key.into() }),
    )
    .unwrap()
    {
        StoreResponse::Binding(id) => id,
        _ => None,
    }
}
#[test]
fn resume_key_restores_the_scene_workspace_before_last_used() {
    let mut f = Fixture::new();
    let first = f.controller.view.id.clone().unwrap();
    let key = "apple:scene:one".to_string();
    let mut host = crate::test_support::uncovered(layer_host::NativeHost::new(Platform::Web).unwrap());
    let now = f.backend.now.get();
    let mut run = |c: &mut WorkspaceController<Store>, input: Option<serde_json::Value>| {
        if let Some(input) = input {
            c.input(&mut host.session, serde_json::from_value(input).unwrap(), now)
                .unwrap();
        }
        for _ in 0..20 {
            c.tick(&mut host.session, now);
        }
    };
    let start = |f: &Fixture| {
        WorkspaceController::new_localized(Store(f.backend.clone()), Platform::Web, now, Localizer::shared(UiLanguage::English), Arc::new(|| {}))
            .with_resume_key(key.clone(), now)
    };
    let mut scene = start(&f);
    run(&mut scene, None);
    assert!(scene.view.ready, "{:?}", scene.view.error);
    let restored = scene.view.id.clone().unwrap();
    assert_ne!(restored, first);
    assert_eq!(binding(&f, &key).as_deref(), Some(restored.as_str()));
    run(&mut scene, Some(serde_json::json!({"type":"close"})));
    assert!(scene.view.closed);
    let other = DEFAULT_WORKSPACES
        .iter()
        .map(|w| w.0)
        .find(|id| *id != first && *id != restored)
        .unwrap();
    f.input(serde_json::json!({"type":"switch","id":other}));
    assert_eq!(f.controller.view.id.as_deref(), Some(other));
    f.input(serde_json::json!({"type":"close"}));
    assert!(f.controller.view.closed);
    assert_eq!(binding(&f, "last_workspace").as_deref(), Some(other));
    let mut scene = start(&f);
    run(&mut scene, None);
    assert_eq!(scene.view.id.as_deref(), Some(restored.as_str()));
    run(&mut scene, Some(serde_json::json!({"type":"detach"})));
    assert!(scene.view.closed);
    let stored = pollster::block_on(f.controller.manager.load(&restored)).unwrap();
    assert!(stored.claim.is_none());
}
#[test]
fn import_toolbar_package_selects_it_and_backup_adopts() {
    let mut f = Fixture::new();
    let current = f.controller.manager.current().unwrap();
    let panel = current
        .capture()
        .unwrap()
        .history
        .layout()
        .panels
        .iter()
        .find(|p| p.id.kind() == layer_ui::PanelKind::Tiles)
        .unwrap()
        .id;
    let m = f.controller.manager.clone();
    let saved = pollster::block_on(m.save_toolbar(panel, "Shared Ink", 1000)).unwrap();
    let package = export_package(&pollster::block_on(m.item(&saved)).unwrap()).unwrap();
    let toolbar_path = std::env::temp_dir().join(format!("capy-ctrl-tb-{}.capytoolbar", new_id()));
    std::fs::write(&toolbar_path, &package).unwrap();
    f.input(serde_json::json!({
        "type":"import","kind":"toolbar","path":toolbar_path.to_string_lossy()
    }));
    let _ = std::fs::remove_file(&toolbar_path);
    assert_eq!(f.controller.view.page, Some(ManagerPage::ToolbarLibrary));
    let selected = f.controller.view.selected.clone().unwrap();
    assert_ne!(selected, saved);
    assert!(f.controller.view.rows.iter().any(|row| row.id == selected));
    assert!(f.controller.view.details.is_some());
    f.input(serde_json::json!({"type":"dismiss"}));
    let before = f.controller.view.id.clone();
    let backup = export_package(&pollster::block_on(m.item(&current.id)).unwrap()).unwrap();
    let backup_path = std::env::temp_dir().join(format!("capy-ctrl-ws-{}.capyworkspace", new_id()));
    std::fs::write(&backup_path, &backup).unwrap();
    f.input(serde_json::json!({"type":"import","kind":"workspace_backup","path":backup_path.to_string_lossy()}));
    let _ = std::fs::remove_file(&backup_path);
    assert!(f.controller.view.error.is_none(), "{:?}", f.controller.view.error);
    assert_ne!(f.controller.view.id, before);
    assert!(f.controller.view.name.starts_with("My Workspace"));
    assert!(!f.controller.view.busy && f.controller.view.page.is_none());
}

/// Answers like `Store` until request `fail_from`, then fails every request
struct Faulty {
    database: RefCell<BrowserDatabase>,
    requests: Cell<usize>,
    fail_from: usize,
    aside_heals: bool,
    kind: ErrorKind,
    healed: Cell<bool>,
    set_aside: Cell<bool>,
}
#[derive(Clone)]
struct FaultyStore(Rc<Faulty>);
impl FaultyStore {
    fn new(fail_from: usize, aside_heals: bool) -> Self {
        Self::failing(fail_from, aside_heals, ErrorKind::InvalidData)
    }
    fn failing(fail_from: usize, aside_heals: bool, kind: ErrorKind) -> Self {
        Self(Rc::new(Faulty {
            database: RefCell::default(),
            requests: Cell::new(0),
            fail_from,
            aside_heals,
            kind,
            healed: Cell::new(false),
            set_aside: Cell::new(false),
        }))
    }
}
impl WorkspaceStore for FaultyStore {
    async fn execute(&self, request: StoreRequest) -> Result<StoreResponse, StoreError> {
        let f = &self.0;
        let index = f.requests.replace(f.requests.get() + 1);
        let aside = matches!(request, StoreRequest::SetAside);
        f.set_aside.set(f.set_aside.get() || aside);
        if index >= f.fail_from && !f.healed.get() && !(aside && f.aside_heals) {
            return Err(StoreError::new(f.kind.clone(), "invalid type: map, expected a boolean"));
        }
        f.healed.set(f.healed.get() || aside);
        if aside { *f.database.borrow_mut() = BrowserDatabase::default(); return Ok(StoreResponse::SetAside { restored: false }); }
        if let StoreRequest::Commit { batch } = &request {
            f.database.borrow_mut().prepare_delivery(batch)?;
        }
        f.database.borrow_mut().execute(request, 1000)
    }
}
fn start<S: WorkspaceStore + 'static>(
    store: S,
    platform: Platform,
) -> (WorkspaceController<S>, layer_host::NativeHost) {
    let mut host = crate::test_support::uncovered(layer_host::NativeHost::new(platform).unwrap());
    let mut controller = WorkspaceController::new_localized(store, platform, 1000, Localizer::shared(UiLanguage::English), Arc::new(|| {}));
    for _ in 0..20 {
        if controller.view.ready {
            break;
        }
        controller.tick(&mut host.session, 1000);
    }
    (controller, host)
}

#[test]
fn released_or_incomplete_editing_states_keep_readable_fields_without_a_notice() {
    for (version, missing) in [(1, "region_edges"), (2, "region_edges"), (3, "region_edges"),
        (4, "region_edges"), (4, "region_close_gaps"), (4, "preset"), (999, "preset")] {
        let obsolete = version == 1;
        let mut editing = layer_ui::EditingState { version, ..Default::default() };
        if obsolete {
            editing.region_values.insert("smoothing".into(), 0.5);
        }
        let mut editing = serde_json::to_value(editing).unwrap();
        editing.as_object_mut().unwrap().remove(missing);
        let backend = Rc::new(Backend::default());
        let mut stored: serde_json::Value = serde_json::from_str(&backend.database.borrow().encoded().unwrap()).unwrap();
        stored["editing"] = serde_json::Value::String(editing.to_string());
        *backend.database.borrow_mut() = BrowserDatabase::decode(&stored.to_string()).unwrap();
        let (controller, mut host) = start(Store(backend), Platform::Web);
        assert_started(&controller, &mut host, "invalid editing state");
        assert_eq!(notice(&host), None);
        assert!(controller.manager.editing().is_some());
        assert_eq!(host.session.editing_state().version, 4);
        assert_eq!(host.session.editing_state().fill_scope, layer_ui::FillScope::Connected);
        assert!(host.session.editing_state().region_smooth_edges);
        assert!(host.session.editing_state().region_stop_at_colors);
        assert!(host.session.editing_state().region_close_gaps);
        assert_eq!(host.session.editing_state().region_edges, layer_render::RegionEdges::LineMiddle);
    }
}

#[test]
fn release_fixtures_load_without_loss() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat");
    for entry in std::fs::read_dir(&root).unwrap() {
        let directory=entry.unwrap().path();
        if !directory.is_dir() || directory.file_name().unwrap()=="expected" {continue;}
        let release=directory.file_name().unwrap().to_str().unwrap();
        let backend = Rc::new(Backend::default());
        *backend.database.borrow_mut() = BrowserDatabase::decode(&std::fs::read_to_string(directory.join("browser.json")).unwrap()).unwrap();
        let (controller,host) = start(Store(backend),Platform::Web);
        assert!(controller.view.ready, "{:?}",controller.view.error);
        assert!(controller.view.error.is_none());
        assert!(!controller.manager.in_memory());
        assert_eq!(notice(&host),None);
        let expected = serde_json::from_slice(&std::fs::read(root.join(format!("expected/{release}/editing.json.expected.json"))).unwrap()).unwrap();
        assert_eq!(*controller.manager.editing().unwrap(),host.session.adopted_editing(expected).unwrap());
    }
}

#[test]
fn saved_slots_alias_released_ids_and_drop_unknown_tiles_without_resetting_storage() {
    for slot in ["lasso_fill", "unknown_slot"] {
        let backend = Rc::new(Backend::default());
        let layout = layer_ui::WorkspacePreset::Illustrator.layout(Platform::Web);
        let entity = Entity::workspace("Saved Paint", layer_ui::LayoutHistory::new(&layout), Default::default(), layout, 1000);
        let id = entity.id.clone();
        let batch = CommitBatch::prepare(Owner::fresh(), vec![Mutation::Create { entity, claim: false, name_policy: NamePolicy::Unique }]).unwrap();
        pollster::block_on(Store(backend.clone()).execute(StoreRequest::Commit { batch })).unwrap();
        let stored = backend.database.borrow().encoded().unwrap().replace("\"slot\":\"fill\"", &format!("\"slot\":\"{slot}\""));
        *backend.database.borrow_mut() = BrowserDatabase::decode(&stored).unwrap();
        let (controller, mut host) = start(Store(backend), Platform::Web);
        assert!(controller.view.ready);
        assert!(controller.view.error.is_none());
        assert!(host.session.state().workspace_ready);
        assert_eq!(notice(&host), None);
        assert_eq!(controller.manager.current().unwrap().id, id, "{slot}");
        let mut expected = serde_json::to_value(layer_ui::WorkspacePreset::Illustrator.layout(Platform::Web)).unwrap();
        if slot == "unknown_slot" {
            fn retain(value: &mut serde_json::Value) {
                match value {
                    serde_json::Value::Array(items) => {
                        items.retain(|item| item["control"] != serde_json::json!({"kind":"tool_slot","slot":"fill"}));
                        items.iter_mut().for_each(retain);
                    }
                    serde_json::Value::Object(fields) => fields.values_mut().for_each(retain),
                    _ => {}
                }
            }
            retain(&mut expected);
        }
        assert_eq!(serde_json::to_value(host.session.capture_workspace().unwrap().history.layout()).unwrap(), expected);
        let loaded = pollster::block_on(controller.manager.load(&id)).unwrap();
        assert_eq!(serde_json::to_value(loaded.entity.capture().unwrap().history.layout()).unwrap(), expected);
        assert_eq!(serde_json::from_str::<layer_ui::ToolSlotId>("\"lasso_fill\"").unwrap(), layer_ui::ToolSlotId::Fill);
        assert_eq!(controller.manager.items().len(), DEFAULT_WORKSPACES.len() + 1);
        assert!(!controller.manager.in_memory());
    }
}
#[test]
fn startup_notices_relabel_in_place_and_do_not_resurrect_dismissed_or_replaced_notices() {
    for (reset_heals, replace) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut controller, mut host) = start(FaultyStore::new(0, reset_heals), Platform::Web);
        assert!(controller.view.ready);
        let before = host.session.state().notice.clone().unwrap();
        let original = controller.manager.current().unwrap();
        let japanese = Localizer::shared(UiLanguage::Japanese);
        host.session.set_localization(japanese.clone());
        controller.set_localization(japanese);
        controller.tick(&mut host.session, 1000);
        let after = host.session.state().notice.as_ref().unwrap();
        assert_eq!(after.id, before.id);
        assert_eq!(after.actions.iter().map(|a| a.id).collect::<Vec<_>>(), before.actions.iter().map(|a| a.id).collect::<Vec<_>>());
        assert_ne!(after.text, before.text);
        assert_eq!(controller.manager.current().unwrap(), original);
        let copy = after.text.clone();
        controller.tick(&mut host.session, 1000);
        assert_eq!(host.session.state().notice.as_ref().unwrap().text, copy);
        if replace {
            host.session.notify("a later literal notice");
        } else {
            host.session.dispatch(UiAction::Notice { id: before.id, accept: false, action: None }).unwrap();
        }
        let replacement = host.session.state().notice.clone();
        let korean = Localizer::shared(UiLanguage::Korean);
        host.session.set_localization(korean.clone());
        controller.set_localization(korean);
        controller.tick(&mut host.session, 1000);
        let current = host.session.state().notice.as_ref();
        assert_eq!(current.map(|n| (n.id, &n.text, &n.actions)), replacement.as_ref().map(|n| (n.id, &n.text, &n.actions)));
        if let (Some(current), Some(replacement)) = (current, replacement.as_ref()) {
            assert_ne!(current.name, replacement.name);
        }
    }
}
fn notice(host: &layer_host::NativeHost) -> Option<String> {
    host.session.state().notice.as_ref().map(|n| n.text.clone())
}
#[test]
fn startup_notices_survive_initial_drawing_recovery_without_reappearing_after_dismissal() {
    let (mut controller,mut host) = start(FaultyStore::failing(0,false,ErrorKind::Unavailable),Platform::Web);
    let notice = host.session.state().notice.clone().unwrap();
    let mut restored = crate::test_support::uncovered(layer_host::NativeHost::new(Platform::Web).unwrap());
    restored.session.inherit_window_state(&host.session).unwrap();
    std::mem::swap(&mut host.session,&mut restored.session);
    controller.tick(&mut host.session,2000);
    assert_eq!(host.session.state().notice.as_ref().map(|notice|(&notice.text,notice.id)),Some((&notice.text,notice.id)));
    host.session.dispatch(UiAction::Notice {id:notice.id,accept:false,action:None}).unwrap();
    restored.session.inherit_window_state(&host.session).unwrap();
    std::mem::swap(&mut host.session,&mut restored.session);
    controller.tick(&mut host.session,3000);
    assert!(host.session.state().notice.is_none());
}

#[test]
fn failed_set_aside_keeps_the_database_and_uses_memory() {
    let directory = crate::test_support::temp_dir("failed-set-aside");
    std::fs::create_dir_all(directory.join("workspaces.sqlite3-wal")).unwrap();
    let path = directory.join("workspaces.sqlite3");
    std::fs::write(&path,b"damaged database").unwrap();
    let (controller,mut host) = start_native(&directory);
    assert_started(&controller,&mut host,"failed set aside");
    assert!(controller.manager.in_memory());
    assert_eq!(notice(&host).as_deref(),Some("Capy Canvas can't open your saved workspaces. Restart Capy Canvas to save changes to workspaces, palettes and brush settings."));
    assert_eq!(std::fs::read(&path).unwrap(),b"damaged database");
    assert!(!std::fs::read_dir(&directory).unwrap().any(|entry|entry.unwrap().file_name().to_string_lossy().starts_with("workspaces.damaged.")));
    close_native(controller,&mut host);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
#[cfg(unix)]
fn damaged_storage_with_a_live_reader_is_kept_aside_and_replaced() {
    let directory = crate::test_support::temp_dir("damaged-store-in-use");
    let path = directory.join("workspaces.sqlite3");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::copy(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15/workspaces.sqlite3"),&path).unwrap();
    let reader = rusqlite::Connection::open(std::fs::canonicalize(&path).unwrap()).unwrap();
    reader.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,true).unwrap();
    reader.execute_batch("BEGIN; SELECT count(*) FROM items;").unwrap();
    std::fs::write(&path,b"damaged SQLite store").unwrap();
    let (controller,mut host) = start_native(&directory);
    assert_started(&controller,&mut host,"damaged store in use");
    assert!(!controller.manager.in_memory());
    assert_eq!(notice(&host).as_deref(),Some("Your saved workspaces were damaged. Capy Canvas started new ones."));
    let copies = std::fs::read_dir(&directory).unwrap().map(|entry|entry.unwrap().path())
        .filter(|path|path.file_name().unwrap().to_string_lossy().starts_with("workspaces.damaged.") && path.extension().is_some_and(|value|value=="sqlite3"))
        .collect::<Vec<_>>();
    assert_eq!(copies.len(),1);
    assert_eq!(std::fs::read(&copies[0]).unwrap(),b"damaged SQLite store");
    close_native(controller,&mut host);
    drop(reader);
    assert_eq!(std::fs::read(&copies[0]).unwrap(),b"damaged SQLite store");
    let (controller,mut host) = start_native(&directory);
    assert_started(&controller,&mut host,"fresh store after live reader closed");
    assert!(!controller.manager.in_memory());
    assert!(notice(&host).is_none());
    close_native(controller,&mut host);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn a_stale_damage_report_does_not_set_aside_repaired_or_newer_storage() {
    for version in [SCHEMA_VERSION,SCHEMA_VERSION+1] {
        let directory = crate::test_support::temp_dir("stale-damage-report");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("workspaces.sqlite3");
        std::fs::write(&path,b"damaged SQLite store").unwrap();
        let worker = StoreWorker::shared(&directory).unwrap();
        assert_eq!(pollster::block_on(worker.execute(StoreRequest::Reopen)).unwrap_err().kind,ErrorKind::DamagedStorage);
        std::fs::copy(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15/workspaces.sqlite3"),&path).unwrap();
        let sql = rusqlite::Connection::open(std::fs::canonicalize(&path).unwrap()).unwrap();
        sql.pragma_update(None,"user_version",version).unwrap();
        drop(sql);
        let original = std::fs::read(&path).unwrap();
        let error = pollster::block_on(worker.execute(StoreRequest::SetAside)).unwrap_err();
        assert_eq!(error.kind,if version==SCHEMA_VERSION {ErrorKind::Conflict}else{ErrorKind::UnsupportedSchema});
        assert!(std::fs::read(&path).unwrap()==original);
        assert!(!std::fs::read_dir(&directory).unwrap().any(|entry|entry.unwrap().file_name().to_string_lossy().starts_with("workspaces.damaged.")));
        drop(worker);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
fn assert_started<S: WorkspaceStore + 'static>(
    controller: &WorkspaceController<S>,
    host: &mut layer_host::NativeHost,
    context: &str,
) {
    assert!(
        controller.view.ready,
        "{context}: {:?}",
        controller.view.error
    );
    assert!(controller.view.error.is_none(), "{context}");
    assert!(!controller.view.busy, "{context}");
    assert_eq!(
        controller.manager.current().map(|e| e.id),
        Some(DEFAULT_WORKSPACES.iter().find(|(_, preset)| *preset == layer_ui::WorkspacePreset::initial(host.session.state().platform, false)).unwrap().0.to_string()),
        "{context}"
    );
    assert!(host.session.capture_workspace().is_ok(), "{context}");
    assert!(host.session.state().workspace_ready, "{context}");
}

#[test]
fn startup_on_every_platform_adopts_from_empty_or_unusable_storage() {
    for platform in Platform::ALL {
        let (controller, mut host) = start(FaultyStore::new(usize::MAX, false), platform);
        assert_started(&controller, &mut host, &format!("{platform:?} empty"));
        assert_eq!(controller.view.name, if matches!(platform, Platform::Android | Platform::Ios) { "Sketch" } else { "Paint" });
        assert!(!controller.manager.in_memory());
        assert_eq!(notice(&host), None);

        let (controller, mut host) = start(FaultyStore::new(0, false), platform);
        assert_started(&controller, &mut host, &format!("{platform:?} unusable"));
        assert!(controller.manager.in_memory());
        assert_eq!(
            notice(&host).as_deref(),
            Some(
                "Capy Canvas can't open your saved workspaces. Restart Capy Canvas to save changes to workspaces, palettes and brush settings."
            )
        );
    }
}

#[test]
fn mobile_browsers_start_in_sketch_and_desktop_browsers_start_in_paint() {
    for (mobile, expected) in [(false, "Paint"), (true, "Sketch")] {
        let store = Store(Rc::new(Backend::default()));
        let mut host = crate::test_support::uncovered(layer_host::NativeHost::new(Platform::Web).unwrap());
        let mut controller = WorkspaceController::new_localized(store, Platform::Web, 1000, Localizer::shared(UiLanguage::English), Arc::new(|| {}))
            .with_mobile_browser(mobile);
        assert!(!host.session.state().workspace_ready);
        for _ in 0..20 { controller.tick(&mut host.session, 1000); }
        assert!(host.session.state().workspace_ready);
        assert_eq!(controller.view.name, expected);
        controller.input(&mut host.session, WorkspaceInput::Switch { id: DEFAULT_WORKSPACES[1].0.into() }, 1100).unwrap();
        for _ in 0..20 { controller.tick(&mut host.session, 1100); }
        assert_eq!(layer_ui::durable_layout(&host.session.state().workspace.layout),
            layer_ui::WorkspacePreset::Illustrator.layout(Platform::Web));
    }
}

#[test]
fn workspace_controls_become_ready_with_the_restored_layout_on_every_platform() {
    for platform in Platform::ALL {
        let store = Store(Rc::new(Backend::default()));
        store.0.now.set(1000);
        let manager = WorkspaceManager::new(store.clone(), platform);
        let incoming = pollster::block_on(manager.initialize(1000)).unwrap();
        manager.activate(incoming);
        let saved = pollster::block_on(manager.prepare_switch(DEFAULT_WORKSPACES[2].0, 1000)).unwrap();
        let expected = saved.entity.capture().unwrap().history.layout().clone();
        manager.activate(saved);
        pollster::block_on(manager.close()).unwrap();
        let (release, hold) = async_channel::bounded(1);
        *store.0.switcher_gate.borrow_mut() = Some(hold);
        let mut host = crate::test_support::uncovered(layer_host::NativeHost::new(platform).unwrap());
        let mut controller = WorkspaceController::new_localized(store, platform, 1000, Localizer::shared(UiLanguage::English), Arc::new(|| {}));
        for _ in 0..20 {
            controller.tick(&mut host.session, 1000);
            assert!(!controller.view.ready, "{platform:?}");
            assert!(!host.session.state().workspace_ready, "{platform:?}");
        }
        release.try_send(()).unwrap();
        for _ in 0..20 {
            controller.tick(&mut host.session, 1000);
            if host.session.state().workspace_ready {
                assert!(controller.view.ready, "{platform:?}");
                assert_eq!(controller.view.name, "Photo", "{platform:?}");
                assert_eq!(layer_ui::durable_layout(&host.session.state().workspace.layout), layer_ui::durable_layout(&expected), "{platform:?}");
                break;
            }
        }
        assert!(host.session.state().workspace_ready, "{platform:?}");
    }
}

#[test]
fn startup_on_every_platform_restores_the_last_selected_workspace() {
    pollster::block_on(async {
        for platform in Platform::ALL {
            let store = Store(Rc::new(Backend::default()));
            store.0.now.set(1000);
            let mut manager = WorkspaceManager::new(store.clone(), platform);
            let incoming = manager.initialize(1000).await.unwrap();
            manager.activate(incoming);
            let custom = manager.create_workspace("My Workspace", 1000).await.unwrap();
            let custom_id = custom.entity.id.clone();
            manager.release(&custom).await;
            for id in [DEFAULT_WORKSPACES[1].0, DEFAULT_WORKSPACES[2].0, DEFAULT_WORKSPACES[0].0, &custom_id] {
                let incoming = manager.prepare_switch(id, 1000).await.unwrap();
                let expected = incoming.entity.capture().unwrap();
                let outgoing = manager.activate(incoming).unwrap();
                manager.release(&outgoing).await;
                manager.close().await.unwrap();

                manager = WorkspaceManager::new(store.clone(), platform);
                let restored = manager.initialize(1000).await.unwrap();
                assert_eq!(restored.entity.id, id, "{platform:?}");
                assert_eq!(restored.entity.capture().unwrap(), expected, "{platform:?}: {id}");
                manager.activate(restored);
            }
            manager.close().await.unwrap();
        }
    });
}

#[test]
fn startup_survives_a_failure_at_every_storage_request() {
    let clean = FaultyStore::new(usize::MAX, false);
    let (_, _) = start(clean.clone(), Platform::Web);
    let requests = clean.0.requests.get();
    assert!(requests > 10);
    for fail_from in 0..requests {
        for kind in [ErrorKind::InvalidData, ErrorKind::UnsupportedSchema, ErrorKind::DamagedStorage] {
            for reset_heals in [true, false] {
                let store = FaultyStore::failing(fail_from, reset_heals, kind.clone());
                let (mut controller, mut host) = start(store.clone(), Platform::Web);
                let context = format!("{kind:?} at request {fail_from}, reset heals: {reset_heals}");
                assert_started(&controller, &mut host, &context);
                assert!(!store.0.set_aside.get() || kind == ErrorKind::DamagedStorage, "{context}");
                if controller.manager.in_memory() {
                    assert_eq!(notice(&host).as_deref(),Some(if kind==ErrorKind::UnsupportedSchema {"Your workspaces were saved by a newer version of Capy Canvas. Update Capy Canvas to save changes to workspaces, palettes and brush settings."}else{"Capy Canvas can't open your saved workspaces. Restart Capy Canvas to save changes to workspaces, palettes and brush settings."}), "{context}");
                } else {
                    assert_eq!(notice(&host).as_deref(), store.0.set_aside.get().then_some("Your saved workspaces were damaged. Capy Canvas started new ones."), "{context}");
                }
                if !store.0.set_aside.get() && !controller.manager.in_memory() { continue; }
                let before = host.session.editing_state();
                host.dispatch(UiAction::Invoke {command:layer_ui::CommandId::Eraser}).unwrap();
                controller.observe(&mut host.session, 2000);
                for _ in 0..3 { controller.tick(&mut host.session, 2400); }
                assert!(controller.view.error.is_none(), "{context}");
                assert!(!controller.manager.dirty(), "{context}");
                assert_ne!(*controller.manager.editing().unwrap(), before);
            }
        }
    }
}

#[test]
fn startup_replaces_only_storage_it_cannot_read() {
    let clean = FaultyStore::new(usize::MAX, false);
    let (_, _) = start(clean.clone(), Platform::Web);
    for fail_from in 0..clean.0.requests.get() {
        for kind in [ErrorKind::InvalidData, ErrorKind::Unavailable, ErrorKind::Conflict, ErrorKind::OwnedElsewhere, ErrorKind::FailedWrite, ErrorKind::StorageFull] {
            let store = FaultyStore::failing(fail_from, true, kind.clone());
            let (controller, mut host) = start(store.clone(), Platform::Web);
            let context = format!("{kind:?} from request {fail_from}");
            assert_started(&controller, &mut host, &context);
            assert!(!store.0.set_aside.get(), "{context}");
        }
    }
}

pub(crate) fn start_native(
    directory: &std::path::Path,
) -> (WorkspaceController<StoreWorker>, layer_host::NativeHost) {
    let mut host = crate::test_support::uncovered(layer_host::NativeHost::new(Platform::Gtk).unwrap());
    let mut controller =
        WorkspaceController::new_localized(StoreWorker::shared(directory).unwrap(), Platform::Gtk, 1000, Localizer::shared(UiLanguage::English), Arc::new(|| {}));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !controller.view.ready && std::time::Instant::now() < deadline {
        controller.tick(&mut host.session, 1000);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    (controller, host)
}
pub(crate) fn close_native(
    mut controller: WorkspaceController<StoreWorker>,
    host: &mut layer_host::NativeHost,
) {
    controller
        .input(&mut host.session, WorkspaceInput::Close, 1000)
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !controller.view.closed && std::time::Instant::now() < deadline {
        controller.tick(&mut host.session, 1000);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(controller.view.closed);
}

#[test]
fn sqlite_startup_retention_does_not_delay_workspace_forms() {
    let directory = crate::test_support::temp_dir("startup-retention-form");
    let (mut controller,mut host) = start_native(&directory);
    controller.input(&mut host.session,WorkspaceInput::Form {action:ManagerAction::New},1000).unwrap();
    assert!(controller.view.prompt.is_some());
    close_native(controller,&mut host);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn sqlite_startup_opens_unreadable_workspaces_without_rewriting_them() {
    let directory = crate::test_support::temp_dir("workspace-stale");
    let (controller, mut host) = start_native(&directory);
    assert_started(&controller, &mut host, "first start");
    close_native(controller, &mut host);
    let db = rusqlite::Connection::open(directory.join("workspaces.sqlite3")).unwrap();
    let entities: Vec<Entity> = serde_json::from_str(include_str!("../tests/compat/1.0.15/entities.json")).unwrap();
    let toolbar = entities.into_iter().find(|entity|entity.metadata.kind==ItemKind::Toolbar).unwrap();
    let toolbar_id = toolbar.id.clone();
    {
        let mut store = SqliteStore::open(&directory.join("workspaces.sqlite3")).unwrap();
        store.handle(StoreRequest::Commit {batch:CommitBatch::prepare(Owner::fresh(),vec![Mutation::Create {entity:toolbar,claim:false,name_policy:NamePolicy::Exact}]).unwrap()}).unwrap();
    }
    let toolbar_content: String = db.query_row("SELECT content FROM items WHERE id=?1",[&toolbar_id],|row|row.get(0)).unwrap();
    let editing = include_str!("../tests/compat/1.0.15/editing.json");
    db.execute("INSERT INTO editing(id,json) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET json=excluded.json",[editing]).unwrap();
    let stale = db
        .execute(
            "UPDATE items SET content='{}' WHERE kind='workspace'",
            [],
        )
        .unwrap();
    assert_eq!(stale, DEFAULT_WORKSPACES.len());

    let unreadable_rows = || {
        let mut query = db.prepare("SELECT id,content,working FROM items WHERE content='{}' ORDER BY id").unwrap();
        let columns = query.column_count();
        query.query_map([],|row| (0..columns).map(|column| row.get::<_,rusqlite::types::Value>(column)).collect::<rusqlite::Result<Vec<_>>>()).unwrap()
            .collect::<rusqlite::Result<Vec<_>>>().unwrap()
    };
    let original = unreadable_rows();
    for launch in ["stale start","restart"] {
        let (controller, mut host) = start_native(&directory);
        assert!(controller.view.ready && !controller.view.busy, "{launch}: {:?}",controller.view.error);
        assert!(controller.view.error.is_none());
        assert!(host.session.state().workspace_ready);
        assert_eq!(notice(&host), None, "{launch}");
        assert!(!controller.manager.in_memory());
        let id = controller.manager.active_id().unwrap();
        let included = Entity::included_workspace(&id,Platform::Gtk,0).unwrap();
        assert_eq!(host.session.capture_workspace().unwrap().history.layout(),EntityHead::from(included).layout().unwrap(),"{launch}");
        assert_eq!(controller.manager.items().iter().filter(|item|item.metadata.kind==ItemKind::Workspace).count(),stale);
        close_native(controller, &mut host);
        assert_eq!(unreadable_rows(),original);
    }
    assert_eq!(db.query_row("SELECT content FROM items WHERE id=?1",[&toolbar_id],|row|row.get::<_,String>(0)).unwrap(),toolbar_content);
    let restored = layer_ui::EditingState::restore(&db.query_row("SELECT json FROM editing WHERE id=1",[],|row|row.get::<_,String>(0)).unwrap(), &Localizer::shared(UiLanguage::English));
    assert!(restored.color_library.palettes.iter().any(|palette|palette.name=="Release palette"));
    assert!(!directory.join("workspaces.unreadable.sqlite3").exists());
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn sqlite_startup_on_a_released_store_rewrites_no_editing_entry() {
    let directory = crate::test_support::temp_dir("released-editing-quiet");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::copy(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15/workspaces.sqlite3"),directory.join("workspaces.sqlite3")).unwrap();
    let stored = || rusqlite::Connection::open(directory.join("workspaces.sqlite3")).unwrap()
        .query_row("SELECT json FROM editing WHERE id=1",[],|row|row.get::<_,String>(0)).unwrap();
    let released = stored();
    for launch in ["first launch","relaunch"] {
        let (mut controller,mut host) = start_native(&directory);
        assert!(controller.view.ready && controller.view.error.is_none(),"{launch}: {:?}",controller.view.error);
        controller.observe(&mut host.session,1000);
        assert!(!controller.manager.dirty(),"{launch}");
        close_native(controller,&mut host);
        assert_eq!(stored(),released,"{launch}");
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn sqlite_startup_sets_damaged_files_aside_and_recovers_a_complete_wal() {
    let released = include_bytes!("../tests/compat/1.0.15/workspaces.sqlite3");
    for bytes in [&released[..released.len()/2], b"not a SQLite database".as_slice()] {
        for sidecars in [true, false] {
            let directory = crate::test_support::temp_dir("damaged-workspace-file");
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("workspaces.sqlite3"), bytes).unwrap();
            if sidecars {
                for name in ["workspaces.sqlite3-wal", "workspaces.sqlite3-shm"] {
                    std::fs::write(directory.join(name), b"unreadable sidecar bytes").unwrap();
                }
            }
            let (controller, mut host) = start_native(&directory);
            assert_started(&controller, &mut host, "damaged start");
            assert!(!controller.manager.in_memory());
            assert_eq!(notice(&host).as_deref(),Some("Your saved workspaces were damaged. Capy Canvas started new ones."));
            let copies = std::fs::read_dir(&directory).unwrap().map(|entry|entry.unwrap().path())
                .filter(|path|path.file_name().unwrap().to_string_lossy().starts_with("workspaces.damaged.") && path.extension().is_some_and(|value|value=="sqlite3"))
                .collect::<Vec<_>>();
            assert_eq!(copies.len(),1);
            let kept = &copies[0];
            assert_eq!(std::fs::read(kept).unwrap(),bytes);
            if sidecars {
                assert_eq!(std::fs::read(format!("{}-wal",kept.display())).unwrap(),b"unreadable sidecar bytes");
                assert!(std::path::Path::new(&format!("{}-shm",kept.display())).is_file());
            }
            let mut editing = host.session.editing_state();
            editing.region_smooth_edges = false;
            host.session.restore_editing(editing.clone()).unwrap();
            controller.manager.observe_editing(editing);
            pollster::block_on(controller.manager.flush()).unwrap();
            close_native(controller, &mut host);
            let (controller, mut host) = start_native(&directory);
            assert_started(&controller, &mut host, "damaged restart");
            assert!(!controller.manager.in_memory());
            assert_eq!(notice(&host),None);
            assert!(!controller.manager.editing().unwrap().region_smooth_edges);
            close_native(controller, &mut host);
            assert_eq!(std::fs::read(kept).unwrap(),bytes);
            if sidecars { assert_eq!(std::fs::read(format!("{}-wal",kept.display())).unwrap(),b"unreadable sidecar bytes"); }
            assert!(!directory.join("workspaces.unreadable.sqlite3").exists());
            std::fs::remove_dir_all(directory).unwrap();
        }
    }
    let directory = crate::test_support::temp_dir("repairing-workspace-wal");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("workspaces.sqlite3");
    std::fs::write(&path, released).unwrap();
    let sql = rusqlite::Connection::open(std::fs::canonicalize(&path).unwrap()).unwrap();
    sql.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true).unwrap();
    sql.execute_batch("PRAGMA wal_autocheckpoint=0; VACUUM;").unwrap();
    drop(sql);
    std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len((released.len()/2) as u64).unwrap();
    let (controller, mut host) = start_native(&directory);
    assert!(controller.view.ready && controller.view.error.is_none());
    assert!(!controller.manager.in_memory());
    assert!(controller.manager.editing().unwrap().color_library.palettes.iter().any(|palette|palette.name=="Release palette"));
    assert!(host.session.state().workspace_ready && host.session.capture_workspace().is_ok());
    close_native(controller, &mut host);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn sqlite_startup_keeps_a_newer_store_and_runs_in_memory() {
    let directory = crate::test_support::temp_dir("workspace-newer");
    let (controller, mut host) = start_native(&directory);
    close_native(controller, &mut host);
    let db = rusqlite::Connection::open(directory.join("workspaces.sqlite3")).unwrap();
    db.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    let rows = || -> u32 {
        db.query_row("SELECT count(*) FROM items", [], |r| r.get(0))
            .unwrap()
    };
    let before = rows();

    let (controller, mut host) = start_native(&directory);
    assert_started(&controller, &mut host, "newer store");
    assert!(controller.manager.in_memory());
    assert_eq!(notice(&host).as_deref(),Some("Your workspaces were saved by a newer version of Capy Canvas. Update Capy Canvas to save changes to workspaces, palettes and brush settings."));
    assert!(!std::fs::read_dir(&directory).unwrap().any(|entry|entry.unwrap().file_name().to_string_lossy().starts_with("workspaces.damaged.")));
    close_native(controller, &mut host);
    let version: u32 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION + 1);
    assert_eq!(rows(), before);
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn workspace_projection_uses_one_identity_without_publishing_or_dirtying() {
    for language in layer_ui::UiLanguage::ALL {
        let backend = Rc::new(Backend::default());
        backend.now.set(1000);
        let localization = layer_ui::Localizer::shared(language);
        let manager = WorkspaceManager::new_localized(Store(backend.clone()), Platform::Gtk, localization.clone());
        let mut stored = pollster::block_on(manager.initialize(1000)).unwrap();
        stored.entity.metadata.name = "stored name suffix 2".into();
        let id = stored.entity.id.clone();
        manager.activate(stored.clone());
        let before = serde_json::to_string(&manager.current().unwrap()).unwrap();
        let publications = backend.deliveries.borrow().len();
        let expected = workspace_display_name(&id, &stored.entity.metadata, &localization);
        assert_eq!(manager.active_name().as_deref(), Some(expected.as_str()));
        assert_eq!(manager.binding().unwrap().name, expected);
        assert!(manager.binding().unwrap().switcher.iter().any(|choice| choice.id == id && choice.name == expected));
        assert_eq!(manager.details(&stored, true, 1000).title, expected);
        let rows = manager.rows(ManagerPage::Workspaces, "Ｐａｉｎｔ", 1000);
        assert_eq!(rows[0].title, expected);
        let prompt = manager.form_prompt(&ManagerAction::Delete(id), Some(&stored.entity.metadata)).unwrap();
        assert!(prompt.message.contains(&expected));
        assert!(!prompt.message.contains("stored name suffix 2"));
        assert!(!manager.dirty());
        assert_eq!(serde_json::to_string(&manager.current().unwrap()).unwrap(), before);
        assert_eq!(backend.deliveries.borrow().len(), publications);
    }
}

#[test]
fn unchanged_focus_refresh_preserves_the_session_and_has_no_changed_paths() {
    let mut f = Fixture::new();
    let mut editing = f.host.session.editing_state();
    for palette in &mut editing.color_library.palettes { palette.swatches.clear(); }
    editing.color_library.apply(layer_ui::ColorLibraryAction::Import {
        name: "Large palette".into(),
        swatches: (0..layer_ui::ColorLibrary::MAX_SWATCHES).map(|i| (format!("Swatch {i}"),editing.colors.definition())).collect(),
    }).unwrap();
    f.host.session.restore_editing(editing).unwrap();
    f.controller.observe(&mut f.host.session,f.backend.now.get());
    f.save();
    assert!(!f.controller.manager.dirty());
    let baseline = f.controller.manager.editing_baseline();
    let (send,receive) = async_channel::bounded(1);
    *f.backend.editing_gate.borrow_mut() = Some(receive);
    f.input(serde_json::json!({"type":"focus"}));
    assert!(f.controller.view.switcher_busy);
    let mut editing = f.host.session.editing_state();
    let palette = editing.color_library.active_palette().id;
    let id = editing.color_library.active_palette().swatches[0].id;
    editing.color_library.apply(layer_ui::ColorLibraryAction::Reorder {palette,id,before:None}).unwrap();
    editing.color_library.apply(layer_ui::ColorLibraryAction::UndoReorder {palette}).unwrap();
    f.host.session.restore_editing(editing).unwrap();
    f.controller.observe(&mut f.host.session,f.backend.now.get());
    let before = f.host.session.editing_state();
    let revision = f.host.session.state().revision;
    assert!(before.color_library.can_undo_reorder(palette,true));
    send.try_send(()).unwrap();
    f.pump();
    let after = f.host.session.editing_state();
    assert!(!f.controller.view.switcher_busy);
    assert!(f.controller.view.error.is_none());
    assert!(after.color_library.can_undo_reorder(palette,true),"An unchanged remote must preserve local reorder history");
    assert!(after==before,"An unchanged remote must leave editing state untouched");
    assert_eq!(f.host.session.state().revision,revision);
    assert!(crate::store_rules::changed_editing_paths(&serde_json::to_value(baseline).unwrap(),&serde_json::to_value(after).unwrap()).is_empty());
}

#[test]
fn focus_refresh_keeps_pending_and_submitted_paths_and_saves_remote_palettes_without_broadcasting() {
    for submitted in [false,true] {
    let mut a = Fixture::new();
    let (mut b,mut host_b) = start(Store(a.backend.clone()),Platform::Web);
    let released = layer_ui::EditingState::restore(include_str!("../tests/compat/1.0.15/editing.json"),a.host.session.localization());
    let mut editing = a.host.session.editing_state();
    editing.color_library = released.color_library;
    a.host.session.restore_editing(editing).unwrap();
    a.controller.observe(&mut a.host.session,1000);
    pollster::block_on(a.controller.manager.flush()).unwrap();
    assert_ne!(host_b.session.editing_state().color_library,a.host.session.editing_state().color_library);
    let (send,receive) = async_channel::bounded(1);
    *a.backend.editing_gate.borrow_mut() = Some(receive);
    b.input(&mut host_b.session,WorkspaceInput::Focus,1000).unwrap();
    for _ in 0..20 { b.tick(&mut host_b.session,1000); }
    assert!(b.view.switcher_busy);
    let mut editing = host_b.session.editing_state();
    editing.tools.set_override(editing.preset,"size",55.,host_b.session.localization()).unwrap();
    editing.region_smooth_edges = false;
    host_b.session.restore_editing(editing).unwrap();
    b.observe(&mut host_b.session,1000);
    if submitted {pollster::block_on(b.manager.flush()).unwrap();}
    send.try_send(()).unwrap();
    for _ in 0..20 { b.tick(&mut host_b.session,1000); }
    assert!(!b.view.switcher_busy);
    assert_eq!(host_b.session.state().brush.diameter,55.);
    assert!(!host_b.session.editing_state().region_smooth_edges);
    assert_eq!(host_b.session.editing_state().color_library,a.host.session.editing_state().color_library);
    assert!(b.manager.dirty());
    pollster::block_on(b.manager.flush()).unwrap();
    let (_,c) = start(Store(a.backend.clone()),Platform::Web);
    assert_eq!(c.session.state().brush.diameter,55.);
    assert_eq!(c.session.editing_state().color_library,a.host.session.editing_state().color_library);
    assert!(!c.session.editing_state().region_smooth_edges);
    }
}

#[test]
fn spawned_release_and_queued_switch_progress_without_double_tick() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let wakes = Arc::new(AtomicUsize::new(0));
    let wake_count = wakes.clone();
    let mut f = Fixture::with_wake(
        Platform::Web,
        Arc::new(move || {
            wake_count.fetch_add(1, Ordering::AcqRel);
        }),
    );
    let now = f.backend.now.get();
    let original = f.controller.view.id.clone().unwrap();
    let photo = "builtin:workspace:photographer".to_string();
    let painter = "builtin:workspace:painter".to_string();
    assert_ne!(original, photo);
    assert_ne!(original, painter);

    let (send_claim, recv_claim) = async_channel::bounded(1);
    *f.backend.claim_gate.borrow_mut() = Some(recv_claim);
    f.backend.claims.borrow_mut().clear();
    f.backend.releases.borrow_mut().clear();
    wakes.store(0, Ordering::Release);

    f.controller
        .input(
            &mut f.host.session,
            WorkspaceInput::Switch { id: photo.clone() },
            now,
        )
        .unwrap();
    assert_eq!(f.backend.claims.borrow().as_slice(), std::slice::from_ref(&photo));

    let (send_release, recv_release) = async_channel::bounded(1);
    *f.backend.release_gate.borrow_mut() = Some(recv_release);
    send_claim.try_send(()).unwrap();
    assert!(wakes.load(Ordering::Acquire) > 0);
    wakes.store(0, Ordering::Release);

    f.controller.tick(&mut f.host.session, now);
    assert_eq!(f.controller.view.id.as_deref(), Some(photo.as_str()));
    assert_eq!(f.backend.releases.borrow().as_slice(), &[original]);

    let (send_next_claim, recv_next_claim) = async_channel::bounded(1);
    *f.backend.claim_gate.borrow_mut() = Some(recv_next_claim);
    f.controller
        .input(
            &mut f.host.session,
            WorkspaceInput::Switch { id: painter.clone() },
            now,
        )
        .unwrap();
    assert_eq!(f.backend.claims.borrow().as_slice(), std::slice::from_ref(&photo));

    send_release.try_send(()).unwrap();
    assert!(wakes.load(Ordering::Acquire) > 0);
    wakes.store(0, Ordering::Release);

    f.controller.tick(&mut f.host.session, now);
    assert_eq!(
        f.backend.claims.borrow().as_slice(),
        &[photo.clone(), painter.clone()]
    );

    send_next_claim.try_send(()).unwrap();
    assert!(wakes.load(Ordering::Acquire) > 0);
    f.controller.tick(&mut f.host.session, now);
    assert_eq!(f.controller.view.id.as_deref(), Some(painter.as_str()));
}

#[path = "phone_restore_command_tests.rs"]
mod phone_restore_commands;
#[test]
fn a_pending_switch_admits_only_host_reports_and_the_end_of_held_gestures_and_contacts() {
    use layer_ui::{CommandId, ContactPhase, DockItem, WorkspaceCommand};
    let mut f = Fixture::new();
    let original = f.controller.view.id.clone().unwrap();
    f.input(serde_json::json!({"type":"form","action":{"type":"new"}}));
    f.input(serde_json::json!({"type":"submit","name":"Painting"}));
    let now = f.backend.now.get();
    let drag = |phase| UiAction::DragWorkspace { item: DockItem::Group { group: 1 }, phase, position: [10., 10.], viewport: [1200., 900.], tabs: Default::default(), drop_under: layer_ui::DropSurface::Canvas };
    let refused = [drag(ContactPhase::Down), drag(ContactPhase::Move), UiAction::Invoke { command: CommandId::AddLayer }];
    let admitted = [drag(ContactPhase::Up), drag(ContactPhase::Cancel), UiAction::CompleteRequest { id: 1, error: None },
        UiAction::WorkspaceManager { command: WorkspaceCommand::Manage }];
    assert!(refused.iter().chain(&admitted).all(|action| f.controller.admits(action, now)));
    let (release, gate) = async_channel::bounded(1);
    *f.backend.claim_gate.borrow_mut() = Some(gate);
    f.input(serde_json::json!({"type":"switch","id":original}));
    assert!(f.controller.view.busy);
    assert!(refused.iter().all(|action| !f.controller.admits(action, now)));
    assert!(admitted.iter().all(|action| f.controller.admits(action, now)));
    assert!([ContactPhase::Down, ContactPhase::Move].iter().all(|contact| !f.controller.admits(contact, now)));
    assert!([ContactPhase::Up, ContactPhase::Cancel].iter().all(|contact| f.controller.admits(contact, now)));
    let _ = release.try_send(());
    f.pump();
    assert_eq!(f.controller.view.id.as_deref(), Some(original.as_str()));
    assert!(refused.iter().all(|action| f.controller.admits(action, now)));
    assert!(f.controller.admits(&ContactPhase::Down, now));
}

#[test]
fn brush_pack_import_arriving_while_resume_revalidates_applies_on_success_and_refuses_on_takeover() {
    use layer_core::DefaultBrushPreset;
    use layer_ui::brush_library::BrushLibraryAction;
    use layer_ui::brush_pack::{BrushArchiveKind, BrushArchiveManifest, ImportPackFilePlan, PackBrush, PortableBrushRef};
    use layer_ui::{ResolvedLibrary, WorkspaceAccess};

    let make_pack = |set_name: &str, brush_name: &str| {
        let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
        manifest.name = Some(set_name.into());
        manifest.brushes.push(PackBrush {
            uid: layer_core::PortableId::random(),
            base: PortableBrushRef::Builtin(DefaultBrushPreset::GPen),
            name: brush_name.into(),
            set: None,
            settings: Default::default(),
            colors: Default::default(),
            curves: Default::default(),
            tip: None,
            second_tip: None,
            texture: None,
            brush_type: None,
            options: None,
            meta: None,
        });
        UiAction::BrushLibrary {
            action: BrushLibraryAction::CommitImportPack {
                files: vec![ImportPackFilePlan { source_name: format!("{set_name}.capybrushes"), pack: manifest.into_pack().unwrap(), notes: Vec::new() }],
                skipped: Vec::new(),
            },
        }
    };
    let set_count = |f: &Fixture, label: &str| {
        let tools = &f.host.session.editing_state().tools;
        let resolved = ResolvedLibrary::of(tools);
        resolved.all_sets().iter().filter(|&&s| s.is_own() && resolved.set_label(tools, s, f.host.session.localization()).as_ref() == label).count()
    };

    let mut f = Fixture::new();
    let id = f.controller.view.id.clone().unwrap();
    let now = f.backend.now.get();
    f.controller.input(&mut f.host.session, WorkspaceInput::Suspend, now).unwrap();
    f.pump();
    assert!(f.controller.suspend_settled());
    assert_eq!(f.host.session.workspace_access(), WorkspaceAccess::Checking);
    assert_eq!(
        f.host.session.dispatch(UiAction::SetBrushSize { value: 42.0 }).unwrap_err(),
        "The workspace is still loading. Try again when it is ready."
    );

    let (release_renew, claim_gate) = async_channel::bounded(1);
    *f.backend.claim_gate.borrow_mut() = Some(claim_gate);
    f.controller.input(&mut f.host.session, WorkspaceInput::Resume, now + 100).unwrap();
    let _ = f.controller.tick(&mut f.host.session, now + 100);
    assert_eq!(f.host.session.workspace_access(), WorkspaceAccess::Checking);
    assert!(!f.controller.view.owner_lost);

    let _ = f.host.session.dispatch_workspace_completion(make_pack("Resumed Pack", "Swift Ink")).unwrap();
    assert_eq!(set_count(&f, "Resumed Pack"), 0);
    assert!(f.host.session.state().notice.is_none());

    release_renew.try_send(()).unwrap();
    f.pump();
    assert_eq!(f.host.session.workspace_access(), WorkspaceAccess::Writable);
    assert_eq!(set_count(&f, "Resumed Pack"), 1);
    assert!(f.host.session.state().notice.as_ref().is_none_or(|n| !n.text.contains("ownership")));

    let t2 = now + 200;
    f.backend.now.set(t2);
    f.controller.input(&mut f.host.session, WorkspaceInput::Suspend, t2).unwrap();
    f.pump();
    assert!(f.controller.suspend_settled());

    f.backend.now.set(t2 + 10);
    let mut other_host = crate::test_support::uncovered(layer_host::NativeHost::new(Platform::Android).unwrap());
    let mut other = WorkspaceController::new_localized(
        Store(f.backend.clone()),
        Platform::Android,
        t2 + 10,
        Localizer::shared(UiLanguage::English),
        Arc::new(|| {}),
    );
    pump_tab(&mut other, &mut other_host, &f.backend);
    assert_eq!(other.view.id.as_deref(), Some(id.as_str()));

    let (release_fail, fail_gate) = async_channel::bounded(1);
    *f.backend.claim_gate.borrow_mut() = Some(fail_gate);
    f.backend.now.set(t2 + 20);
    f.controller.input(&mut f.host.session, WorkspaceInput::Resume, t2 + 20).unwrap();
    let _ = f.controller.tick(&mut f.host.session, t2 + 20);
    assert_eq!(f.host.session.workspace_access(), WorkspaceAccess::Checking);
    assert!(!f.controller.view.owner_lost);

    let _ = f.host.session.dispatch_workspace_completion(make_pack("Blocked Pack", "Lost Ink")).unwrap();
    assert_eq!(set_count(&f, "Blocked Pack"), 0);

    release_fail.try_send(()).unwrap();
    for _ in 0..20 {
        f.controller.tick(&mut f.host.session, t2 + 20);
        other.tick(&mut other_host.session, t2 + 20);
    }
    assert_ne!(f.controller.view.id.as_deref(), Some(id.as_str()), "clean window falls back to a different workspace");
    assert_eq!(f.host.session.workspace_access(), WorkspaceAccess::Writable);
    assert_eq!(set_count(&f, "Blocked Pack"), 0, "queued import for W must be rejected once before unlocking fallback");
    let notice = f.host.session.state().notice.as_ref().expect("owner loss notifies for dropped import");
    assert_eq!(notice.text, "Workspace ownership needs recovery. Use Save as New Workspace or export a backup.");
}

#[test]
fn stale_inline_rename_submit_cannot_delete_or_overwrite_another_workspace() {
    let mut f = Fixture::new();
    let ws_a = f.controller.manager.items().into_iter().find(|item| !item.metadata.builtin).unwrap().id;
    f.input(serde_json::json!({"type":"form","action":{"type":"new"}}));
    f.input(serde_json::json!({"type":"submit","name":"Keep B"}));
    let ws_b = f.controller.view.id.clone().unwrap();
    assert_ne!(ws_a, ws_b);
    f.input(serde_json::json!({"type":"switch","id":DEFAULT_WORKSPACES[0].0}));
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));

    f.input(serde_json::json!({"type":"form","action":{"type":"rename","value":ws_a}}));
    let rename_prompt_id = f.controller.view.prompt_id;
    assert_ne!(rename_prompt_id, 0);
    let stale_rename_submit = WorkspaceInput::Submit {
        prompt: rename_prompt_id,
        name: "Renamed A".into(),
        description: None,
        choice: None,
    };
    f.input(serde_json::json!({"type":"cancel"}));
    f.input(serde_json::json!({"type":"form","action":{"type":"delete","value":ws_b}}));
    assert_ne!(f.controller.view.prompt_id, rename_prompt_id);
    assert_eq!(f.controller.view.prompt_action, Some(ManagerAction::Delete(ws_b.clone())));

    f.controller.input(&mut f.host.session, stale_rename_submit.clone(), f.backend.now.get()).unwrap();
    f.pump();
    assert!(
        f.controller.manager.items().iter().any(|item| item.id == ws_b && item.metadata.name == "Keep B"),
        "stale inline Rename submit must not delete workspace B"
    );
    assert_eq!(f.controller.view.prompt_action, Some(ManagerAction::Delete(ws_b.clone())));

    f.input(serde_json::json!({"type":"cancel"}));
    f.input(serde_json::json!({"type":"form","action":{"type":"rename","value":ws_b}}));
    f.controller.input(&mut f.host.session, stale_rename_submit.clone(), f.backend.now.get()).unwrap();
    f.pump();
    assert_eq!(
        f.controller.manager.items().into_iter().find(|item| item.id == ws_b).unwrap().metadata.name,
        "Keep B",
        "stale inline Rename submit must not overwrite workspace B's name"
    );
    assert_eq!(f.controller.view.prompt_action, Some(ManagerAction::Rename(ws_b)));

    f.input(serde_json::json!({"type":"cancel"}));
    assert!(f.controller.view.prompt.is_none());
    f.controller.input(&mut f.host.session, stale_rename_submit, f.backend.now.get()).unwrap();
    f.pump();
    assert!(f.controller.view.error.is_none());
    assert_eq!(
        f.controller.manager.items().into_iter().find(|item| item.id == ws_a).unwrap().metadata.name,
        "My Workspace"
    );
}

#[test]
fn stale_prompt_cancel_and_choose_do_not_close_replacement_prompt_or_manager() {
    let mut f = Fixture::new();
    let ws_a = f.controller.manager.items().into_iter().find(|item| !item.metadata.builtin).unwrap().id;
    f.input(serde_json::json!({"type":"form","action":{"type":"new"}}));
    f.input(serde_json::json!({"type":"submit","name":"Keep B"}));
    let ws_b = f.controller.view.id.clone().unwrap();
    f.input(serde_json::json!({"type":"switch","id":DEFAULT_WORKSPACES[0].0}));
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));

    f.input(serde_json::json!({"type":"form","action":{"type":"rename","value":ws_a}}));
    let stale_cancel = WorkspaceInput::Cancel { prompt: f.controller.view.prompt_id };
    f.controller.input(&mut f.host.session, stale_cancel.clone(), f.backend.now.get()).unwrap();
    f.pump();
    assert!(f.controller.view.prompt.is_none());
    assert_eq!(f.controller.view.page, Some(ManagerPage::Workspaces));

    f.controller.input(&mut f.host.session, stale_cancel.clone(), f.backend.now.get()).unwrap();
    f.pump();
    assert_eq!(
        f.controller.view.page,
        Some(ManagerPage::Workspaces),
        "stale prompt cancel after prompt closed must not dismiss the workspace manager"
    );

    f.input(serde_json::json!({"type":"form","action":{"type":"delete","value":ws_b}}));
    f.controller.input(&mut f.host.session, stale_cancel, f.backend.now.get()).unwrap();
    f.pump();
    assert_eq!(
        f.controller.view.prompt_action,
        Some(ManagerAction::Delete(ws_b)),
        "stale prompt cancel must not close a replacement prompt"
    );
    f.input(serde_json::json!({"type":"dismiss"}));

    f.input(serde_json::json!({"type":"open","page":"this_workspace"}));
    let panel: layer_ui::Panel = serde_json::from_str(&f.controller.view.rows[0].id).unwrap();
    f.input(serde_json::json!({"type":"select","id":f.controller.view.rows[0].id}));
    f.input(action(ManagerAction::SaveToolbar(panel)));
    f.input(serde_json::json!({"type":"submit","name":"Choice Bar"}));
    f.input(serde_json::json!({"type":"form","action":{"type":"new_toolbar","value":null}}));
    let other_choice = f.controller.view.prompt.as_ref().unwrap().choices.last().unwrap().id.clone();
    let stale_choose = WorkspaceInput::Choose { prompt: f.controller.view.prompt_id, choice: other_choice.clone() };
    f.input(serde_json::json!({"type":"cancel"}));
    f.input(serde_json::json!({"type":"form","action":{"type":"new_toolbar","value":null}}));
    let initial_selected = f.controller.view.prompt.as_ref().unwrap().selected.clone();
    assert_ne!(initial_selected.as_deref(), Some(other_choice.as_str()));

    f.controller.input(&mut f.host.session, stale_choose, f.backend.now.get()).unwrap();
    f.pump();
    assert_eq!(
        f.controller.view.prompt.as_ref().unwrap().selected,
        initial_selected,
        "stale Choose must not mutate a replacement prompt's selected option"
    );
}

#[test]
fn stale_confirm_cannot_restore_wrong_history_revision_or_switch_wrong_workspace() {
    let mut f = Fixture::new();
    let active_ws = f.controller.view.id.clone().unwrap();
    f.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
    f.save();
    f.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[520,260]}}));
    f.save();
    let before_restore = f.host.session.capture_workspace().unwrap();
    f.input(serde_json::json!({"type":"open","page":"history"}));
    assert!(f.controller.view.rows.len() >= 3);
    let rev_a = f.controller.view.rows[1].id.clone();
    let rev_b = f.controller.view.rows[2].id.clone();
    f.input(serde_json::json!({"type":"select","id":rev_a}));
    assert!(f.controller.view.enabled);
    let stale_history_confirm = WorkspaceInput::Confirm {
        workspace: active_ws.clone(),
        page: ManagerPage::History,
        id: rev_a,
    };
    f.input(serde_json::json!({"type":"select","id":rev_b}));
    assert!(f.controller.view.enabled);

    f.controller.input(&mut f.host.session, stale_history_confirm, f.backend.now.get()).unwrap();
    f.pump();
    assert_eq!(
        f.controller.view.page,
        Some(ManagerPage::History),
        "stale Confirm must not restore the newly selected layout revision"
    );
    assert_eq!(
        f.host.session.capture_workspace().unwrap().history.head.undo.len(),
        before_restore.history.head.undo.len()
    );
    f.input(serde_json::json!({"type":"dismiss"}));

    let active_before = f.controller.manager.active_id();
    let photo = "builtin:workspace:photographer";
    let painter = "builtin:workspace:painter";
    assert_ne!(active_before.as_deref(), Some(photo));
    assert_ne!(active_before.as_deref(), Some(painter));
    f.input(serde_json::json!({"type":"open","page":"workspaces"}));
    f.input(serde_json::json!({"type":"select","id":photo}));
    let stale_switch_confirm = WorkspaceInput::Confirm {
        workspace: active_ws,
        page: ManagerPage::Workspaces,
        id: photo.into(),
    };
    f.input(serde_json::json!({"type":"select","id":painter}));
    f.controller.input(&mut f.host.session, stale_switch_confirm, f.backend.now.get()).unwrap();
    f.pump();
    assert_eq!(
        f.controller.manager.active_id(),
        active_before,
        "stale Confirm must not switch to the newly selected workspace"
    );
    assert_eq!(f.controller.view.page, Some(ManagerPage::Workspaces));
}

#[test]
fn stale_manager_action_after_dismiss_or_workspace_switch_cannot_mutate_toolbar() {
    let mut f = Fixture::new();
    let ws_a = f.controller.view.id.clone().unwrap();
    f.input(serde_json::json!({"type":"open","page":"this_workspace"}));
    let panel = layer_ui::Panel::Toolbar;
    f.input(serde_json::json!({"type":"select","id":serde_json::to_string(&panel).unwrap()}));
    let visible_a = f.host.session.state().workspace.layout.panel_group(panel).is_some();
    let stale_hide = WorkspaceInput::Action {
        workspace: ws_a,
        action: ManagerAction::ShowToolbar(panel, !visible_a),
    };
    f.input(serde_json::json!({"type":"dismiss"}));
    assert!(f.controller.view.page.is_none());

    f.controller.input(&mut f.host.session, stale_hide.clone(), f.backend.now.get()).unwrap();
    f.pump();
    assert_eq!(
        f.host.session.state().workspace.layout.panel_group(panel).is_some(),
        visible_a,
        "stale ShowToolbar Action after dismiss must not toggle a toolbar"
    );

    f.input(serde_json::json!({"type":"switch","id":DEFAULT_WORKSPACES[1].0}));
    f.input(serde_json::json!({"type":"open","page":"this_workspace"}));
    f.input(serde_json::json!({"type":"select","id":serde_json::to_string(&panel).unwrap()}));
    let visible_b = f.host.session.state().workspace.layout.panel_group(panel).is_some();
    assert_eq!(visible_b, visible_a);

    f.controller.input(&mut f.host.session, stale_hide, f.backend.now.get()).unwrap();
    f.pump();
    assert_eq!(
        f.host.session.state().workspace.layout.panel_group(panel).is_some(),
        visible_b,
        "stale ShowToolbar Action from workspace A must not toggle workspace B's toolbar"
    );
}

#[test]
fn stale_workspace_commands_across_workspace_switch_drop_silently() {
    let mut f = Fixture::new();
    let ws_a = f.controller.view.id.clone().unwrap();
    let move_first_panel = |f: &mut Fixture| {
        let panel = f.host.session.state().workspace.layout.panels.iter()
            .find(|p| f.host.session.state().workspace.layout.panel_group(p.id).is_some())
            .unwrap()
            .id;
        f.action(serde_json::json!({"type":"move_panel","panel":panel,"viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
        f.save();
    };
    move_first_panel(&mut f);
    let panel = f.host.session.state().workspace.layout.panels.iter()
        .find(|p| p.id.kind() == layer_ui::PanelKind::Tiles && f.host.session.state().workspace.layout.panel_group(p.id).is_some())
        .unwrap()
        .id;
    let group = f.host.session.state().workspace.layout.panel_group(panel).unwrap();
    let app_menu = f.host.session.application_menu(layer_ui::ApplicationMenu::Window);
    let workspaces_menu = app_menu.sections.iter().flatten()
        .find(|item| item.page == Some(layer_ui::MenuPageId::Workspaces))
        .unwrap();
    let stale_history = workspaces_menu.sections[2][0].action.clone().unwrap();
    let stale_reset = workspaces_menu.sections[2][1].action.clone().unwrap();
    let stale_save_toolbar = f.host.session.context_menu(layer_ui::ContextTarget::Panel { panel }).unwrap()
        .sections.iter().flatten()
        .find(|item| matches!(&item.action, Some(UiAction::WorkspaceManager { command: layer_ui::WorkspaceCommand::SaveToolbar { .. } })))
        .unwrap()
        .action.clone().unwrap();
    let stale_new_toolbar = f.host.session.context_menu(layer_ui::ContextTarget::Group { group }).unwrap()
        .sections.iter().flatten()
        .find(|item| matches!(&item.action, Some(UiAction::WorkspaceManager { command: layer_ui::WorkspaceCommand::NewToolbar { .. } })))
        .unwrap()
        .action.clone().unwrap();

    let ws_b = DEFAULT_WORKSPACES[0].0.to_string();
    assert_ne!(ws_a, ws_b);
    let (release_switch, switch_gate) = async_channel::bounded(1);
    *f.backend.claim_gate.borrow_mut() = Some(switch_gate);
    f.host.dispatch(UiAction::WorkspaceManager { command: layer_ui::WorkspaceCommand::Switch { id: ws_b.clone() } }).unwrap();
    f.host.dispatch(stale_reset.clone()).unwrap();
    let _ = f.controller.tick(&mut f.host.session, f.backend.now.get());
    assert!(f.controller.view.busy);
    release_switch.try_send(()).unwrap();
    f.pump();
    assert_eq!(f.controller.view.id.as_deref(), Some(ws_b.as_str()));
    assert!(f.controller.view.prompt.is_none());
    assert!(f.controller.view.error.is_none());

    move_first_panel(&mut f);
    let b_layout = f.host.session.state().workspace.layout.clone();

    for (label, stale_action) in [
        ("reset_layout", stale_reset),
        ("layout_history", stale_history),
        ("save_toolbar", stale_save_toolbar),
        ("new_toolbar", stale_new_toolbar),
    ] {
        f.host.dispatch(stale_action).unwrap();
        f.pump();
        assert!(f.controller.view.prompt.is_none(), "stale {label} from workspace A must not open a prompt on workspace B");
        assert!(f.controller.view.page.is_none(), "stale {label} from workspace A must not open a manager page on workspace B");
        assert!(f.controller.view.error.is_none(), "stale {label} must drop silently without error");
        assert_eq!(f.host.session.state().workspace.layout, b_layout, "stale {label} must not preview or alter workspace B's layout");
    }
}

fn pump_tab(
    controller: &mut WorkspaceController<Store>,
    host: &mut layer_host::NativeHost,
    backend: &Backend,
) {
    for _ in 0..20 {
        controller.tick(&mut host.session, backend.now.get());
    }
}

fn status_actions<S: WorkspaceStore + 'static>(controller: &WorkspaceController<S>) -> Vec<(ManagerAction, bool)> {
    controller
        .view
        .status
        .as_ref()
        .map(|s| s.actions.iter().map(|b| (b.action.clone(), b.primary)).collect())
        .unwrap_or_default()
}

fn new_web_tab(
    backend: &Rc<Backend>,
    owner: Option<Owner>,
    now: u64,
) -> (WorkspaceController<Store>, layer_host::NativeHost) {
    let mut host = crate::test_support::uncovered(layer_host::NativeHost::new(Platform::Web).unwrap());
    host.resize(1200, 900, 1.0).unwrap();
    host.session.set_gallery_shown(false);
    let loc = Localizer::shared(UiLanguage::English);
    let mut controller = match owner {
        Some(owner) => WorkspaceController::new_owned_localized(Store(backend.clone()), Platform::Web, owner, now, loc, Arc::new(|| {})),
        None => WorkspaceController::new_localized(Store(backend.clone()), Platform::Web, now, loc, Arc::new(|| {})),
    };
    pump_tab(&mut controller, &mut host, backend);
    (controller, host)
}

#[test]
fn alternating_web_tabs_recover_metadata_changes_and_save_next_edit() {
    let mut a = Fixture::new();
    a.host.resize(1200, 900, 1.0).unwrap();
    a.host.session.set_gallery_shown(false);
    let ws = a.controller.view.id.clone().unwrap();
    let backend = a.backend.clone();

    backend.now.set(2_000);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, 2_000).unwrap();
    a.pump();
    assert!(a.controller.suspend_settled());

    backend.now.set(2_500);
    let (mut b, mut b_host) = new_web_tab(&backend, None, 2_500);
    assert!(b.view.ready);
    assert_eq!(b.view.id.as_deref(), Some(ws.as_str()));

    backend.now.set(3_000);
    b.input(&mut b_host.session, WorkspaceInput::Suspend, 3_000).unwrap();
    pump_tab(&mut b, &mut b_host, &backend);
    assert!(b.suspend_settled());

    backend.now.set(3_500);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, 3_500).unwrap();
    a.pump();
    assert!(a.controller.view.error.is_none(), "returning tab A must recover silently: {:?}", a.controller.view.error);
    assert!(!a.controller.view.owner_lost);
    assert!(a.controller.view.status.is_none());
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable);

    a.action(serde_json::json!({"type":"invoke","command":"zen_mode"}));
    a.save();
    assert!(a.controller.view.error.is_none(), "next local edit after recovery must save: {:?}", a.controller.view.error);
    assert!(!a.controller.manager.dirty());
    let stored = pollster::block_on(a.controller.manager.load(&ws)).unwrap();
    assert!(stored.entity.working.unwrap().zen_mode);

    a.host.session.dispatch(layer_ui::HeaderAction::Edit { editing: true }.action()).unwrap();
    a.host.session.dispatch(layer_ui::HeaderAction::SetSize { size: layer_ui::HeaderSize::Large }.action()).unwrap();
    assert!(a.host.session.state().customization.header_editing);

    backend.now.set(4_000);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, 4_000).unwrap();
    a.pump();
    assert!(a.controller.suspend_settled());

    backend.now.set(4_500);
    b.input(&mut b_host.session, WorkspaceInput::Resume, 4_500).unwrap();
    pump_tab(&mut b, &mut b_host, &backend);
    assert!(b.view.error.is_none());
    b.input(&mut b_host.session, WorkspaceInput::Form { action: ManagerAction::Rename(ws.clone()) }, 4_500).unwrap();
    pump_tab(&mut b, &mut b_host, &backend);
    let pid = b.view.prompt_id;
    b.input(&mut b_host.session, WorkspaceInput::Submit { prompt: pid, name: "Studio Desk".into(), description: None, choice: None }, 4_600).unwrap();
    pump_tab(&mut b, &mut b_host, &backend);
    assert!(b.view.error.is_none());

    backend.now.set(5_000);
    b.input(&mut b_host.session, WorkspaceInput::Suspend, 5_000).unwrap();
    pump_tab(&mut b, &mut b_host, &backend);

    backend.now.set(5_500);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, 5_500).unwrap();
    a.pump();
    assert!(a.controller.view.error.is_none());
    assert_eq!(a.controller.view.name, "Studio Desk");
    assert_eq!(a.controller.manager.binding().unwrap().name, "Studio Desk");
    assert!(a.host.session.state().customization.header_editing, "metadata rebase must leave title-bar draft intact");
    assert_eq!(a.host.session.state().workspace.layout.header.size, layer_ui::HeaderSize::Large);
    a.host.session.dispatch(layer_ui::HeaderAction::Cancel.action()).unwrap();

    a.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
    assert!(a.controller.manager.has_unsaved_workspace());
    let held = a.controller.manager.current_record().unwrap().claim.unwrap();
    let now = backend.now.get();
    backend.database.borrow_mut().execute(
        StoreRequest::Release { id: ws.clone(), owner: held.owner, fence: held.fence.to_string() },
        now,
    ).unwrap();
    let peer = WorkspaceManager::new(Store(backend.clone()), Platform::Web);
    let claimed = pollster::block_on(peer.prepare_switch(&ws, now + 10)).unwrap();
    peer.activate(claimed);
    pollster::block_on(peer.rename(&ws, "Studio Desk 2", "", now + 20)).unwrap();
    pollster::block_on(peer.close()).unwrap();

    backend.now.set(now + OWNER_RENEW_MS);
    assert!(a.controller.manager.lease_valid(backend.now.get()));
    a.pump();
    assert!(a.controller.view.error.is_none(), "fence loss with metadata-only change must rebase even when dirty: {:?}", a.controller.view.error);
    assert_eq!(a.controller.view.name, "Studio Desk 2");
    a.save();
    assert!(a.controller.view.error.is_none());
    assert!(!a.controller.manager.dirty());
    let stored = pollster::block_on(a.controller.manager.load(&ws)).unwrap();
    assert_eq!(stored.entity.metadata.name, "Studio Desk 2");
    assert_eq!(
        layer_ui::durable_layout(stored.entity.layout().unwrap()),
        layer_ui::durable_layout(&a.host.session.state().workspace.layout)
    );
}

#[test]
fn clean_returning_tab_silently_adopts_layout_and_working_changes_from_peer() {
    let mut a = Fixture::new();
    a.host.resize(1200, 900, 1.0).unwrap();
    a.host.session.set_gallery_shown(false);
    let ws = a.controller.view.id.clone().unwrap();
    let backend = a.backend.clone();
    let initial_layout = a.host.session.state().workspace.layout.clone();

    backend.now.set(2_000);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, 2_000).unwrap();
    a.pump();

    backend.now.set(2_500);
    let (mut b, mut b_host) = new_web_tab(&backend, None, 2_500);
    assert_eq!(b.view.id.as_deref(), Some(ws.as_str()));

    b_host.dispatch(serde_json::from_value::<UiAction>(serde_json::json!({"type":"move_panel","panel":"toolbar","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}})).unwrap()).unwrap();
    b.observe(&mut b_host.session, 2_600);
    b_host.dispatch(serde_json::from_value::<UiAction>(serde_json::json!({"type":"invoke","command":"zen_mode"})).unwrap()).unwrap();
    b.observe(&mut b_host.session, 2_600);
    backend.now.set(3_000);
    pump_tab(&mut b, &mut b_host, &backend);
    let b_layout = layer_ui::durable_layout(&b_host.session.state().workspace.layout);
    assert_ne!(b_layout, layer_ui::durable_layout(&initial_layout));
    assert!(b_host.session.workspace_working_state().zen_mode);

    b.input(&mut b_host.session, WorkspaceInput::Suspend, 3_100).unwrap();
    pump_tab(&mut b, &mut b_host, &backend);

    backend.now.set(3_500);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, 3_500).unwrap();
    a.pump();
    assert!(a.controller.view.error.is_none(), "clean tab A must adopt peer layout silently: {:?}", a.controller.view.error);
    assert!(!a.controller.view.owner_lost);
    assert!(a.controller.view.status.is_none());
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable);
    assert_eq!(layer_ui::durable_layout(&a.host.session.state().workspace.layout), b_layout);
    assert!(a.host.session.workspace_working_state().zen_mode);

    a.action(serde_json::json!({"type":"invoke","command":"zen_mode"}));
    a.save();
    assert!(a.controller.view.error.is_none());
    assert!(!pollster::block_on(a.controller.manager.load(&ws)).unwrap().entity.working.unwrap().zen_mode);

    *backend.fail_renew.borrow_mut() = Some(ErrorKind::Unavailable);
    backend.now.set(backend.now.get() + OWNER_RENEW_MS);
    a.pump();
    assert_eq!(status_actions(&a.controller), vec![(ManagerAction::RetryStorage, true)]);
    *backend.fail_renew.borrow_mut() = None;
    backend.now.set(backend.now.get() + OWNER_LEASE_MS + 100);
    let other = WorkspaceManager::new(Store(backend.clone()), Platform::Web);
    let claimed = pollster::block_on(other.prepare_switch(&ws, backend.now.get())).unwrap();
    let mut cap = claimed.entity.capture().unwrap();
    cap.working.zen_mode = true;
    other.activate(claimed);
    other.observe(cap, backend.now.get());
    pollster::block_on(other.close()).unwrap();

    a.input(serde_json::json!({"type":"retry"}));
    assert!(a.controller.view.error.is_none(), "Retry must adopt clean changed W: {:?}", a.controller.view.error);
    assert!(a.host.session.workspace_working_state().zen_mode);
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable);
}

#[test]
fn clean_recovery_settles_editing_only_pending_and_preserves_unrelated_failed_toolbar() {
    let mut a = Fixture::new();
    a.host.resize(1200, 900, 1.0).unwrap();
    a.host.session.set_gallery_shown(false);
    let ws = a.controller.view.id.clone().unwrap();
    let backend = a.backend.clone();

    a.input(serde_json::json!({"type":"form","action":{"type":"save_toolbar","value":"toolbar"}}));
    a.input(serde_json::json!({"type":"submit","name":"My Bar"}));
    let toolbar_id = a.controller.manager.items().into_iter()
        .find(|i| i.metadata.kind == ItemKind::Toolbar && i.metadata.name == "My Bar")
        .unwrap().id;
    a.input(serde_json::json!({"type":"form","action":{"type":"update_toolbar","value":toolbar_id}}));
    backend.fail.set(true);
    a.input(serde_json::json!({"type":"submit","choice":"\"toolbar\""}));
    assert!(a.controller.manager.has_failed_operation());
    backend.fail.set(false);
    a.input(serde_json::json!({"type":"cancel"}));

    let mut editing = a.host.session.editing_state();
    editing.colors.set_rgba([0.1, 0.7, 0.2, 1.0]).unwrap();
    a.host.session.restore_editing(editing.clone()).unwrap();
    a.controller.observe(&mut a.host.session, 2_000);
    backend.lose_reply.set(true);
    backend.fail_receipt.set(true);
    assert!(pollster::block_on(a.controller.manager.save_once()).is_err());
    backend.fail_receipt.set(false);
    assert!(!a.controller.manager.has_unsaved_workspace());

    backend.now.set(2_000 + OWNER_LEASE_MS + 100);
    let other = WorkspaceManager::new(Store(backend.clone()), Platform::Web);
    let claimed = pollster::block_on(other.prepare_switch(&ws, backend.now.get())).unwrap();
    let mut cap = claimed.entity.capture().unwrap();
    cap.working.zen_mode = true;
    other.activate(claimed);
    other.observe(cap, backend.now.get());
    pollster::block_on(other.close()).unwrap();

    backend.now.set(backend.now.get() + 100);
    a.pump();
    assert!(!a.controller.view.owner_lost);
    assert!(a.host.session.workspace_working_state().zen_mode);
    assert!(a.controller.manager.has_failed_operation(), "unrelated failed toolbar op must stay recoverable");
    let StoreResponse::Editing { state: stored_editing, .. } = backend.database.borrow_mut()
        .execute(StoreRequest::Editing { language: UiLanguage::English }, backend.now.get()).unwrap()
    else { panic!() };
    assert_eq!(stored_editing.unwrap().colors.foreground.rgba, editing.colors.foreground.rgba);
}

#[test]
fn auto_adopt_rechecks_handoff_and_retires_stale_incoming_on_expiry() {
    let mut a = Fixture::new();
    a.host.resize(1200, 900, 1.0).unwrap();
    a.host.session.set_gallery_shown(false);
    let ws = a.controller.view.id.clone().unwrap();
    let backend = a.backend.clone();

    let held = a.controller.manager.current_record().unwrap().claim.unwrap();
    backend.database.borrow_mut().execute(
        StoreRequest::Release { id: ws.clone(), owner: held.owner, fence: held.fence.to_string() },
        2_000,
    ).unwrap();
    let other = WorkspaceManager::new(Store(backend.clone()), Platform::Web);
    let claimed = pollster::block_on(other.prepare_switch(&ws, 2_010)).unwrap();
    let mut cap = claimed.entity.capture().unwrap();
    cap.working.zen_mode = true;
    other.activate(claimed);
    other.observe(cap, 2_010);
    pollster::block_on(other.close()).unwrap();

    let (release_claim, claim_gate) = async_channel::bounded(1);
    *backend.claim_gate.borrow_mut() = Some(claim_gate);
    backend.now.set(1_000 + OWNER_RENEW_MS);
    assert!(a.controller.manager.lease_valid(backend.now.get()));
    a.controller.tick(&mut a.host.session, backend.now.get());
    a.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
    let releases_before = backend.releases.borrow().len();
    release_claim.try_send(()).unwrap();
    a.pump();
    assert!(backend.releases.borrow().len() > releases_before, "obsolete auto-adopt claim must be released");
    assert!(a.controller.view.owner_lost);
    assert_eq!(
        status_actions(&a.controller),
        vec![(ManagerAction::SaveAsNew, false), (ManagerAction::IgnoreConflict, true)]
    );
    assert!(!a.host.session.workspace_working_state().zen_mode, "late local edit must not be overwritten");

    let mut f = Fixture::new();
    f.host.resize(1200, 900, 1.0).unwrap();
    let f_ws = f.controller.view.id.clone().unwrap();
    f.host.session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::SaveDocument }).unwrap();
    assert!(f.host.session.require_workspace_idle().is_err());

    let peer_at = 1_000 + OWNER_LEASE_MS + 100;
    f.backend.now.set(peer_at);
    let peer = WorkspaceManager::new(Store(f.backend.clone()), Platform::Web);
    let peer_ws = pollster::block_on(peer.prepare_switch(&f_ws, peer_at)).unwrap();
    let mut peer_cap = peer_ws.entity.capture().unwrap();
    peer_cap.working.zen_mode = true;
    peer.activate(peer_ws);
    peer.observe(peer_cap, peer_at);
    pollster::block_on(peer.close()).unwrap();

    f.backend.now.set(peer_at + 100);
    f.pump();
    assert!(f.controller.view.busy, "auto-adopt must wait for idle while holding incoming");

    let expire_at = peer_at + 100 + OWNER_LEASE_MS + 100;
    f.backend.now.set(expire_at);
    let holder = WorkspaceManager::new(Store(f.backend.clone()), Platform::Web);
    let held_ws = pollster::block_on(holder.prepare_switch(&f_ws, expire_at)).unwrap();
    holder.activate(held_ws);

    f.backend.now.set(expire_at + 100);
    f.pump();
    assert!(f.controller.view.error.is_some());
    assert!(!f.controller.view.busy, "expired stale incoming must retire instead of blocking buttons");
}

#[test]
fn dirty_conflict_preserves_decision_across_cancel_and_suspend_and_save_as_new_abandons_pending() {
    let mut a = Fixture::new();
    a.host.resize(1200, 900, 1.0).unwrap();
    a.host.session.set_gallery_shown(false);
    let ws = a.controller.view.id.clone().unwrap();
    let owner = a.controller.manager.owner.clone();
    let backend = a.backend.clone();

    let mut editing = a.host.session.editing_state();
    editing.colors.set_rgba([0.85, 0.2, 0.15, 1.0]).unwrap();
    a.host.session.restore_editing(editing.clone()).unwrap();
    a.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
    backend.fail.set(true);
    assert!(pollster::block_on(a.controller.manager.save_once()).is_err());
    backend.fail.set(false);
    let staged_batch = match backend.database.borrow_mut().execute(StoreRequest::Pending, backend.now.get()).unwrap() {
        StoreResponse::Pending(batches) => batches.into_iter().find(|b| b.writes.iter().any(|w| w.id == ws)).unwrap(),
        _ => panic!(),
    };

    backend.now.set(1_000 + OWNER_LEASE_MS + 100);
    let other = WorkspaceManager::new(Store(backend.clone()), Platform::Web);
    let claimed = pollster::block_on(other.prepare_switch(&ws, backend.now.get())).unwrap();
    let mut other_capture = claimed.entity.capture().unwrap();
    let mut layout = other_capture.history.layout().clone();
    layout.canvas_bar = !layout.canvas_bar;
    other_capture.history.append(&layout, layer_ui::LayoutChange::CanvasBar);
    other_capture.working.zen_mode = true;
    let peer_layout = layer_ui::durable_layout(other_capture.history.layout());
    other.activate(claimed);
    other.observe(other_capture, backend.now.get());
    pollster::block_on(other.close()).unwrap();

    backend.now.set(backend.now.get() + 100);
    a.pump();
    assert!(a.controller.view.owner_lost);
    assert!(a.controller.view.error.is_some());
    assert_eq!(
        status_actions(&a.controller),
        vec![(ManagerAction::SaveAsNew, false), (ManagerAction::IgnoreConflict, true)]
    );
    assert_eq!(a.controller.next_tick_ms(), None);
    assert!(!a.controller.regaining_ownership());

    let claims_before = backend.claims.borrow().len();
    let releases_before = backend.releases.borrow().len();
    for step in 1..=3 {
        backend.now.set(backend.now.get() + OWNER_RENEW_MS * step);
        a.pump();
    }
    assert_eq!(backend.claims.borrow().len(), claims_before, "undecided conflict must not claim in a loop");
    assert_eq!(backend.releases.borrow().len(), releases_before, "undecided conflict must not release in a loop");

    a.input(serde_json::json!({"type":"form","action":{"type":"save_as_new"}}));
    a.input(serde_json::json!({"type":"cancel"}));
    assert!(a.controller.view.error.is_some(), "cancelling Save as New must keep the conflict decision visible");
    assert_eq!(
        status_actions(&a.controller),
        vec![(ManagerAction::SaveAsNew, false), (ManagerAction::IgnoreConflict, true)]
    );

    let t = backend.now.get() + 100;
    backend.now.set(t);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, t).unwrap();
    a.pump();
    assert!(a.controller.suspend_settled());
    backend.now.set(t + 100);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, t + 100).unwrap();
    a.pump();
    assert_eq!(
        status_actions(&a.controller),
        vec![(ManagerAction::SaveAsNew, false), (ManagerAction::IgnoreConflict, true)]
    );

    let stale_id = a.controller.view.conflict_id;
    assert_ne!(stale_id, 0);
    a.controller.input(
        &mut a.host.session,
        WorkspaceInput::IgnoreConflict { workspace: "wrong-workspace".into(), conflict: stale_id },
        backend.now.get(),
    ).unwrap();
    a.pump();
    assert!(a.controller.view.owner_lost);
    a.controller.input(
        &mut a.host.session,
        WorkspaceInput::IgnoreConflict { workspace: ws.clone(), conflict: stale_id + 99 },
        backend.now.get(),
    ).unwrap();
    a.pump();
    assert!(a.controller.view.owner_lost, "stale conflict_id Ignore must do nothing");

    let (release_ignore_claim, ignore_gate) = async_channel::bounded(1);
    *backend.claim_gate.borrow_mut() = Some(ignore_gate);
    let t_ignore = backend.now.get() + 100;
    backend.now.set(t_ignore);
    a.controller.input(
        &mut a.host.session,
        WorkspaceInput::IgnoreConflict { workspace: ws.clone(), conflict: stale_id },
        t_ignore,
    ).unwrap();
    a.controller.tick(&mut a.host.session, t_ignore);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, t_ignore + 10).unwrap();
    release_ignore_claim.try_send(()).unwrap();
    a.pump();
    assert!(a.controller.suspend_settled(), "Suspend during Ignore must release acquired claim cleanly");
    assert!(pollster::block_on(a.controller.manager.load(&ws)).unwrap().claim.is_none(), "no stranded lease after Suspend during Ignore");

    backend.now.set(t_ignore + 200);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, t_ignore + 200).unwrap();
    a.pump();
    assert!(a.controller.view.error.is_none());
    assert!(!a.controller.view.owner_lost);
    assert!(a.controller.view.status.is_none());
    assert_eq!(a.controller.view.interrupted, 0);
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable);
    assert_eq!(layer_ui::durable_layout(&a.host.session.state().workspace.layout), peer_layout);
    assert!(a.host.session.workspace_working_state().zen_mode);
    let StoreResponse::Editing { state: stored_editing, .. } = backend.database.borrow_mut()
        .execute(StoreRequest::Editing { language: UiLanguage::English }, backend.now.get()).unwrap()
    else { panic!() };
    assert_eq!(stored_editing.unwrap().colors.foreground.rgba, editing.colors.foreground.rgba, "Ignore must preserve palette changes from mixed pending");

    backend.now.set(backend.now.get() + OWNER_RENEW_MS);
    a.pump();
    assert!(a.controller.view.status.is_none());
    backend.now.set(backend.now.get() + 100);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, backend.now.get()).unwrap();
    a.pump();
    backend.now.set(backend.now.get() + 100);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, backend.now.get()).unwrap();
    a.pump();
    assert!(a.controller.view.status.is_none());

    let StoreResponse::Pending(remaining) = backend.database.borrow_mut().execute(StoreRequest::Pending, backend.now.get()).unwrap() else { panic!() };
    assert!(!remaining.iter().any(|b| b.operation_id == staged_batch.operation_id), "cancelled batch must be removed from Pending");
    let replay = backend.database.borrow_mut().execute(StoreRequest::Commit { batch: staged_batch }, backend.now.get());
    assert_eq!(replay.unwrap_err().kind, ErrorKind::Conflict, "late replay of cancelled batch must fail");

    backend.now.set(backend.now.get() + 100);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, backend.now.get()).unwrap();
    a.pump();
    let (reloaded, reloaded_host) = new_web_tab(&backend, Some(owner), backend.now.get() + 100);
    assert!(reloaded.view.error.is_none());
    assert!(reloaded.view.status.is_none());
    assert_eq!(reloaded.view.interrupted, 0);
    assert_eq!(layer_ui::durable_layout(&reloaded_host.session.state().workspace.layout), peer_layout);
}

#[test]
fn save_as_new_resolves_conflict_atomically_across_failure_and_lost_reply() {
    let mut a = Fixture::new();
    a.host.resize(1200, 900, 1.0).unwrap();
    a.host.session.set_gallery_shown(false);
    let ws = a.controller.view.id.clone().unwrap();
    let backend = a.backend.clone();

    let mut editing = a.host.session.editing_state();
    editing.colors.set_rgba([0.2, 0.35, 0.9, 1.0]).unwrap();
    a.host.session.restore_editing(editing.clone()).unwrap();
    a.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
    let a_layout = layer_ui::durable_layout(&a.host.session.state().workspace.layout);
    backend.fail.set(true);
    assert!(pollster::block_on(a.controller.manager.save_once()).is_err());
    backend.fail.set(false);
    let staged_batch = match backend.database.borrow_mut().execute(StoreRequest::Pending, backend.now.get()).unwrap() {
        StoreResponse::Pending(batches) => batches.into_iter().find(|b| b.writes.iter().any(|w| w.id == ws)).unwrap(),
        _ => panic!(),
    };

    backend.now.set(1_000 + OWNER_LEASE_MS + 100);
    let other = WorkspaceManager::new(Store(backend.clone()), Platform::Web);
    let claimed = pollster::block_on(other.prepare_switch(&ws, backend.now.get())).unwrap();
    let mut other_capture = claimed.entity.capture().unwrap();
    let mut layout = other_capture.history.layout().clone();
    layout.canvas_bar = !layout.canvas_bar;
    other_capture.history.append(&layout, layer_ui::LayoutChange::CanvasBar);
    let b_layout = layer_ui::durable_layout(other_capture.history.layout());
    other.activate(claimed);
    other.observe(other_capture, backend.now.get());
    pollster::block_on(other.close()).unwrap();

    backend.now.set(backend.now.get() + 100);
    a.pump();
    assert_eq!(
        status_actions(&a.controller),
        vec![(ManagerAction::SaveAsNew, false), (ManagerAction::IgnoreConflict, true)]
    );

    a.input(serde_json::json!({"type":"form","action":{"type":"save_as_new"}}));
    backend.fail.set(true);
    a.input(serde_json::json!({"type":"submit","name":"Kept Copy"}));
    assert!(a.controller.view.error.is_some());
    assert_eq!(status_actions(&a.controller), vec![(ManagerAction::RetryStorage, true)]);
    let StoreResponse::Pending(still_pending) = backend.database.borrow_mut().execute(StoreRequest::Pending, backend.now.get()).unwrap() else { panic!() };
    assert!(still_pending.iter().any(|b| b.operation_id == staged_batch.operation_id), "failed Save as New must not abandon pending early");

    backend.fail.set(false);
    backend.lose_reply.set(true);
    backend.fail_receipt.set(true);
    a.input(serde_json::json!({"type":"retry"}));
    assert!(a.controller.view.error.is_some());
    assert_eq!(status_actions(&a.controller), vec![(ManagerAction::RetryStorage, true)]);

    backend.fail_receipt.set(false);
    a.input(serde_json::json!({"type":"submit","name":"Kept Copy"}));
    assert!(a.controller.view.error.is_none());
    assert!(!a.controller.view.owner_lost);
    assert_eq!(a.controller.view.name, "Kept Copy");
    assert_ne!(a.controller.view.id.as_deref(), Some(ws.as_str()));
    assert_eq!(layer_ui::durable_layout(&a.host.session.state().workspace.layout), a_layout);
    let copies: Vec<_> = a.controller.manager.items().into_iter().filter(|i| i.metadata.name == "Kept Copy").collect();
    assert_eq!(copies.len(), 1, "retry after lost reply must create exactly one copy");
    let stored_w = pollster::block_on(a.controller.manager.load(&ws)).unwrap();
    assert_eq!(layer_ui::durable_layout(stored_w.entity.layout().unwrap()), b_layout, "peer workspace W must remain unchanged");
    let StoreResponse::Editing { state: stored_editing, .. } = backend.database.borrow_mut()
        .execute(StoreRequest::Editing { language: UiLanguage::English }, backend.now.get()).unwrap()
    else { panic!() };
    assert_eq!(stored_editing.unwrap().colors.foreground.rgba, editing.colors.foreground.rgba);
    let StoreResponse::Pending(remaining) = backend.database.borrow_mut().execute(StoreRequest::Pending, backend.now.get()).unwrap() else { panic!() };
    assert!(!remaining.iter().any(|b| b.operation_id == staged_batch.operation_id));
    assert_eq!(
        backend.database.borrow_mut().execute(StoreRequest::Commit { batch: staged_batch }, backend.now.get()).unwrap_err().kind,
        ErrorKind::Conflict
    );
}

#[test]
fn retry_is_offered_only_for_recoverable_storage_failures() {
    let mut f = Fixture::new();
    let ws = f.controller.view.id.clone().unwrap();
    let painter = DEFAULT_WORKSPACES[0].0;
    f.input(serde_json::json!({"type":"form","action":{"type":"rename","value":painter}}));
    f.input(serde_json::json!({"type":"submit","name":"Renamed Builtin"}));
    assert!(f.controller.view.error.is_some());
    assert!(status_actions(&f.controller).is_empty(), "non-storage refusal must not offer Retry Storage");
    f.input(serde_json::json!({"type":"cancel"}));

    f.controller.input(
        &mut f.host.session,
        WorkspaceInput::Import { path: "/nonexistent/capy-import-missing.capyworkspace".into(), kind: PackageKind::WorkspaceBackup },
        f.backend.now.get(),
    ).unwrap();
    f.pump();
    assert!(f.controller.view.error.is_some());
    assert!(status_actions(&f.controller).is_empty(), "failed import file read cannot be replayed by Retry");

    *f.backend.fail_renew.borrow_mut() = Some(ErrorKind::Conflict);
    f.backend.now.set(f.backend.now.get() + OWNER_RENEW_MS);
    f.pump();
    assert_eq!(status_actions(&f.controller), vec![(ManagerAction::RetryStorage, true)], "SQLite busy/locked Conflict (known: None) must offer primary Retry");

    *f.backend.fail_renew.borrow_mut() = Some(ErrorKind::Unavailable);
    f.backend.now.set(f.backend.now.get() + OWNER_RENEW_MS);
    f.pump();
    assert_eq!(status_actions(&f.controller), vec![(ManagerAction::RetryStorage, true)]);
    *f.backend.fail_renew.borrow_mut() = None;
    f.backend.now.set(f.backend.now.get() + OWNER_RENEW_MS);
    f.pump();
    assert!(f.controller.view.status.is_none());

    f.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
    f.backend.now.set(f.backend.now.get() + OWNER_LEASE_MS + 100);
    let (mut other, mut other_host) = new_web_tab(&f.backend, None, f.backend.now.get());
    assert_eq!(other.view.id.as_deref(), Some(ws.as_str()));
    for _ in 0..20 {
        f.controller.tick(&mut f.host.session, f.backend.now.get());
        other.tick(&mut other_host.session, f.backend.now.get());
    }
    assert!(f.controller.view.owner_lost);
    assert_eq!(
        status_actions(&f.controller),
        vec![(ManagerAction::SaveAsNew, false)],
        "OwnedElsewhere must not offer Retry Storage and Save as New must not be primary"
    );
}

#[test]
fn delayed_release_stays_on_workspace_without_banner_and_saves_next_edit() {
    let mut a = Fixture::new();
    a.host.resize(1200, 900, 1.0).unwrap();
    a.host.session.set_gallery_shown(false);
    let ws = a.controller.view.id.clone().unwrap();
    let backend = a.backend.clone();

    backend.now.set(2_000);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, 2_000).unwrap();
    a.pump();

    backend.now.set(2_500);
    let (mut b, mut b_host) = new_web_tab(&backend, None, 2_500);
    assert_eq!(b.view.id.as_deref(), Some(ws.as_str()));
    b_host.dispatch(serde_json::from_value::<UiAction>(serde_json::json!({"type":"invoke","command":"zen_mode"})).unwrap()).unwrap();
    b.observe(&mut b_host.session, 2_600);

    let (release_commit, commit_gate) = async_channel::bounded(1);
    let (release_lock, release_gate) = async_channel::bounded(1);
    *backend.commit_gate.borrow_mut() = Some(commit_gate);
    *backend.release_gate.borrow_mut() = Some(release_gate);
    backend.now.set(2_700);
    b.input(&mut b_host.session, WorkspaceInput::Suspend, 2_700).unwrap();
    pump_tab(&mut b, &mut b_host, &backend);
    assert!(!b.suspend_settled());

    backend.now.set(2_800);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, 2_800).unwrap();
    for _ in 0..10 {
        a.controller.tick(&mut a.host.session, 2_800);
        b.tick(&mut b_host.session, 2_800);
    }
    assert_eq!(a.controller.view.id.as_deref(), Some(ws.as_str()));
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Checking);
    assert!(a.controller.view.error.is_none(), "delayed release must not show an error banner: {:?}", a.controller.view.error);
    assert!(a.controller.view.status.is_none());
    assert!(!a.controller.view.owner_lost);

    release_commit.try_send(()).unwrap();
    for _ in 0..10 {
        b.tick(&mut b_host.session, 2_850);
        a.controller.tick(&mut a.host.session, 2_850);
    }
    assert_eq!(a.controller.view.id.as_deref(), Some(ws.as_str()));
    assert!(a.controller.view.error.is_none());

    backend.now.set(2_900);
    release_lock.try_send(()).unwrap();
    for _ in 0..20 {
        b.tick(&mut b_host.session, 2_900);
        a.controller.tick(&mut a.host.session, 2_900);
    }
    assert!(b.suspend_settled());
    assert_eq!(a.controller.view.id.as_deref(), Some(ws.as_str()));
    assert!(a.controller.view.error.is_none());
    assert!(a.controller.view.status.is_none());
    assert!(!a.controller.view.owner_lost);
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable);
    assert!(a.host.session.workspace_working_state().zen_mode);

    a.action(serde_json::json!({"type":"invoke","command":"zen_mode"}));
    a.save();
    assert!(a.controller.view.error.is_none());
    assert!(!pollster::block_on(a.controller.manager.load(&ws)).unwrap().entity.working.unwrap().zen_mode);

    backend.now.set(3_500);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, 3_500).unwrap();
    a.pump();
    backend.now.set(3_600);
    b.input(&mut b_host.session, WorkspaceInput::Resume, 3_600).unwrap();
    pump_tab(&mut b, &mut b_host, &backend);
    assert_eq!(b.view.id.as_deref(), Some(ws.as_str()));
    b.input(&mut b_host.session, WorkspaceInput::Suspend, 3_700).unwrap();
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, 3_700).unwrap();
    a.controller.tick(&mut a.host.session, 3_700);
    a.controller.tick(&mut a.host.session, 3_700);
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Checking);
    b.input(&mut b_host.session, WorkspaceInput::Resume, 3_750).unwrap();
    for _ in 0..20 {
        b.tick(&mut b_host.session, 3_750);
        a.controller.tick(&mut a.host.session, 3_750);
    }
    assert_eq!(b.view.id.as_deref(), Some(ws.as_str()));
    assert_eq!(b_host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable);
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable);
    assert_ne!(a.controller.view.id.as_deref(), Some(ws.as_str()), "cancelled suspend must answer deferred Ask once retention is confirmed");
}

#[test]
fn visible_peer_keeps_workspace_while_clean_tab_falls_back_writable_and_dirty_tab_protects_edits() {
    let mut a = Fixture::new();
    a.host.resize(1200, 900, 1.0).unwrap();
    a.host.session.set_gallery_shown(false);
    let ws = a.controller.view.id.clone().unwrap();
    let backend = a.backend.clone();

    backend.now.set(2_000);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, 2_000).unwrap();
    a.pump();

    backend.now.set(2_500);
    let (mut b, mut b_host) = new_web_tab(&backend, None, 2_500);
    assert_eq!(b.view.id.as_deref(), Some(ws.as_str()));

    backend.now.set(3_000);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, 3_000).unwrap();
    for _ in 0..20 {
        a.controller.tick(&mut a.host.session, 3_000);
        b.tick(&mut b_host.session, 3_000);
    }
    assert_eq!(b.view.id.as_deref(), Some(ws.as_str()));
    assert!(!b.view.owner_lost);
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable, "clean tab must fall back writable when peer stays visible");
    let fallback = a.controller.view.id.clone().unwrap();
    assert_ne!(fallback, ws);
    assert!(a.controller.view.error.is_none());
    assert!(a.controller.view.status.is_none());

    backend.now.set(3_500);
    b.input(&mut b_host.session, WorkspaceInput::Suspend, 3_500).unwrap();
    for _ in 0..20 {
        b.tick(&mut b_host.session, 3_500);
        a.controller.tick(&mut a.host.session, 3_500);
    }
    assert_eq!(a.controller.view.id.as_deref(), Some(fallback.as_str()), "fallback tab must not jump back when peer closes");

    a.action(serde_json::json!({"type":"move_panel","panel":"layers","viewport":[1200,900],"target":{"kind":"float","position":[480,220]}}));
    let mut editing = a.host.session.editing_state();
    editing.colors.set_rgba([0.3, 0.8, 0.4, 1.0]).unwrap();
    a.host.session.restore_editing(editing.clone()).unwrap();
    a.controller.observe(&mut a.host.session, 3_600);
    backend.fail.set(true);
    assert!(pollster::block_on(a.controller.manager.save_once()).is_err());
    backend.fail.set(false);
    backend.now.set(3_600 + OWNER_LEASE_MS + 100);
    let peer = WorkspaceManager::new(Store(backend.clone()), Platform::Web);
    let claimed = pollster::block_on(peer.prepare_switch(&fallback, backend.now.get())).unwrap();
    let mut cap = claimed.entity.capture().unwrap();
    cap.working.zen_mode = true;
    peer.activate(claimed);
    peer.observe(cap, backend.now.get());
    pollster::block_on(peer.close()).unwrap();
    backend.now.set(backend.now.get() + 100);
    a.pump();
    assert_eq!(status_actions(&a.controller), vec![(ManagerAction::SaveAsNew, false), (ManagerAction::IgnoreConflict, true)]);
    let cid = a.controller.view.conflict_id;
    let count_before = a.controller.manager.items().len();
    let (mut holder, mut holder_host) = new_web_tab(&backend, None, backend.now.get());
    holder.input(&mut holder_host.session, WorkspaceInput::Switch { id: fallback.clone() }, backend.now.get()).unwrap();
    pump_tab(&mut holder, &mut holder_host, &backend);
    assert_eq!(holder.view.id.as_deref(), Some(fallback.as_str()));

    a.controller.input(&mut a.host.session, WorkspaceInput::IgnoreConflict { workspace: fallback.clone(), conflict: cid }, backend.now.get()).unwrap();
    for _ in 0..20 {
        a.controller.tick(&mut a.host.session, backend.now.get());
        holder.tick(&mut holder_host.session, backend.now.get());
    }
    assert!(a.controller.view.error.is_none());
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable);
    assert_ne!(a.controller.view.id.as_deref(), Some(fallback.as_str()));
    assert_eq!(a.controller.manager.items().len(), count_before, "Ignore fallback must not create a workspace copy");
    let StoreResponse::Editing { state: stored_editing, .. } = backend.database.borrow_mut()
        .execute(StoreRequest::Editing { language: UiLanguage::English }, backend.now.get()).unwrap()
    else { panic!() };
    assert_eq!(stored_editing.unwrap().colors.foreground.rgba, editing.colors.foreground.rgba);

    let mut d = Fixture::new();
    let d_ws = d.controller.view.id.clone().unwrap();
    let d_now = 2_000;
    d.backend.now.set(d_now);
    d.controller.input(&mut d.host.session, WorkspaceInput::Suspend, d_now).unwrap();
    d.pump();
    let deleter = WorkspaceManager::new(Store(d.backend.clone()), Platform::Web);
    pollster::block_on(deleter.delete_item(&d_ws, None, d_now + 10)).unwrap();
    d.backend.now.set(d_now + 20);
    d.controller.input(&mut d.host.session, WorkspaceInput::Resume, d_now + 20).unwrap();
    d.pump();
    assert!(d.controller.view.error.is_none(), "deleted W must fall back silently for clean tab");
    assert_ne!(d.controller.view.id.as_deref(), Some(d_ws.as_str()));
    assert_eq!(d.host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable);

    let mut all = Fixture::new();
    let all_ws = all.controller.view.id.clone().unwrap();
    let all_count = all.controller.manager.items().len();
    all.backend.now.set(2_000);
    all.controller.input(&mut all.host.session, WorkspaceInput::Suspend, 2_000).unwrap();
    all.pump();
    let mut holders = Vec::new();
    for item in all.controller.manager.items().into_iter().filter(|i| i.metadata.kind == ItemKind::Workspace) {
        let (mut h, mut hh) = new_web_tab(&all.backend, None, 2_100);
        if h.view.id.as_deref() != Some(item.id.as_str()) {
            h.input(&mut hh.session, WorkspaceInput::Switch { id: item.id.clone() }, 2_100).unwrap();
            pump_tab(&mut h, &mut hh, &all.backend);
        }
        holders.push((h, hh));
    }
    all.backend.now.set(2_200);
    all.controller.input(&mut all.host.session, WorkspaceInput::Resume, 2_200).unwrap();
    for _ in 0..20 {
        all.controller.tick(&mut all.host.session, 2_200);
        for (h, hh) in &mut holders { h.tick(&mut hh.session, 2_200); }
    }
    assert!(all.controller.view.owner_lost);
    assert_eq!(all.controller.view.id.as_deref(), Some(all_ws.as_str()));
    assert_eq!(all.controller.manager.items().len(), all_count, "all-held fallback must not create a workspace copy");
}

#[test]
fn contended_release_during_load_stale_keeping_and_missed_signal_at_expiry() {
    let mut a = Fixture::new();
    let ws = a.controller.view.id.clone().unwrap();
    let backend = a.backend.clone();

    backend.now.set(2_000);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, 2_000).unwrap();
    a.pump();
    backend.now.set(2_500);
    let (mut b, mut b_host) = new_web_tab(&backend, None, 2_500);
    assert_eq!(b.view.id.as_deref(), Some(ws.as_str()));

    let (release_load, load_gate) = async_channel::bounded(1);
    *backend.load_gate.borrow_mut() = Some(load_gate);
    backend.now.set(2_600);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, 2_600).unwrap();
    a.controller.tick(&mut a.host.session, 2_600);
    b.input(&mut b_host.session, WorkspaceInput::Suspend, 2_650).unwrap();
    pump_tab(&mut b, &mut b_host, &backend);
    assert!(b.suspend_settled());
    release_load.try_send(()).unwrap();
    a.pump();
    assert_eq!(a.controller.view.id.as_deref(), Some(ws.as_str()));
    assert!(a.controller.view.error.is_none());
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable, "release during Load must reclaim W immediately");

    backend.now.set(3_000);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, 3_000).unwrap();
    a.pump();
    backend.now.set(3_100);
    b.input(&mut b_host.session, WorkspaceInput::Resume, 3_100).unwrap();
    pump_tab(&mut b, &mut b_host, &backend);
    let b_claim = b.manager.current_claim(&ws).unwrap();

    backend.drop_signals.set(true);
    backend.now.set(3_200);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, 3_200).unwrap();
    a.pump();
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Checking);
    assert!(a.controller.view.error.is_none());
    assert_eq!(a.controller.next_tick_ms(), Some(b_claim.expires_at_ms));
    backend.drop_signals.set(false);

    backend.broadcast(None, OwnerSignal::Keeping {
        id: ws.clone(), owner: b_claim.owner.clone(), fence: b_claim.fence, request: "stale-request".into(),
    });
    a.pump();
    assert_eq!(a.controller.view.id.as_deref(), Some(ws.as_str()), "stale request Keeping must be ignored");
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Checking);

    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, 3_300).unwrap();
    a.pump();
    backend.broadcast(None, OwnerSignal::Keeping {
        id: ws.clone(), owner: b_claim.owner.clone(), fence: b_claim.fence, request: "after-hide".into(),
    });
    a.pump();
    assert_eq!(a.controller.view.id.as_deref(), Some(ws.as_str()), "Keeping after hide must be ignored");

    backend.drop_signals.set(true);
    backend.now.set(3_400);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, 3_400).unwrap();
    a.pump();
    assert_eq!(a.controller.next_tick_ms(), Some(b_claim.expires_at_ms));
    b.input(&mut b_host.session, WorkspaceInput::Suspend, 3_500).unwrap();
    pump_tab(&mut b, &mut b_host, &backend);
    assert!(b.suspend_settled());
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Checking, "missed Released waits for observed expiry");

    backend.now.set(b_claim.expires_at_ms);
    a.pump();
    assert_eq!(a.controller.view.id.as_deref(), Some(ws.as_str()));
    assert!(a.controller.view.error.is_none());
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Writable, "missed signal recovers cleanly at observed lease expiry");
}

fn held_by_live_peer(wake: Arc<dyn Fn() + Send + Sync>) -> (Fixture, String, Owner, WorkspaceController<Store>, layer_host::NativeHost) {
    let mut a = Fixture::with_wake(Platform::Web, wake);
    a.host.resize(1200, 900, 1.0).unwrap();
    a.host.session.set_gallery_shown(false);
    let (ws, b_owner) = (a.controller.view.id.clone().unwrap(), Owner::fresh());
    *a.backend.live.borrow_mut() = Some(vec![a.controller.manager.owner.id.clone(), b_owner.id.clone()]);
    a.backend.now.set(2_000);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, 2_000).unwrap();
    a.pump();
    a.backend.now.set(2_500);
    let (b, b_host) = new_web_tab(&a.backend, Some(b_owner.clone()), 2_500);
    assert_eq!(b.manager.current_claim(&ws).map(|c| c.fence), Some(2));
    a.backend.drop_signals.set(true);
    (a, ws, b_owner, b, b_host)
}
fn resume_contended(a: &mut Fixture, now: u64) {
    a.backend.now.set(now);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, now).unwrap();
    a.pump();
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Checking);
}
fn claims_of(backend: &Backend, ws: &str) -> usize { backend.claims.borrow().iter().filter(|id| *id == ws).count() }
fn quiet() -> Arc<dyn Fn() + Send + Sync> { Arc::new(|| {}) }
fn writable(a: &Fixture) -> bool { a.host.session.workspace_access() == layer_ui::WorkspaceAccess::Writable }

#[test]
fn contended_tab_reclaims_once_when_the_holder_lock_vanishes_without_release() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let (mut a, ws, b_owner, b, _b_host) = held_by_live_peer(Arc::new(move || { counter.fetch_add(1, SeqCst); }));
    let expiry = b.manager.current_claim(&ws).unwrap().expires_at_ms;
    resume_contended(&mut a, 3_000);
    assert!(a.controller.view.error.is_none());
    a.pump();
    let (claims, woke) = (claims_of(&a.backend, &ws), wakes.load(SeqCst));
    drop(b);
    a.backend.unlock(&b_owner);
    assert!(wakes.load(SeqCst) > woke, "losing the holder lock must wake the contended tab");
    a.pump();
    assert!(a.backend.now.get() < expiry);
    assert_eq!(claims_of(&a.backend, &ws), claims + 1);
    assert!(writable(&a));
    assert_eq!(a.controller.manager.current_claim(&ws).map(|c| c.fence), Some(3));
    assert!(a.controller.view.error.is_none() && a.controller.view.status.is_none());
    assert_eq!(a.controller.view.id.as_deref(), Some(ws.as_str()));
    a.action(serde_json::json!({"type":"invoke","command":"zen_mode"}));
    a.save();
    assert!(a.controller.view.error.is_none());
    assert!(pollster::block_on(a.controller.manager.load(&ws)).unwrap().entity.working.unwrap().zen_mode);
}

#[test]
fn holder_gone_before_its_observation_registers_wakes_once_and_ignores_a_late_release() {
    let (mut a, ws, b_owner, _b, _b_host) = held_by_live_peer(quiet());
    let (open_load, load_gate) = async_channel::bounded(1);
    *a.backend.load_gate.borrow_mut() = Some(load_gate);
    let claims = claims_of(&a.backend, &ws);
    a.backend.now.set(3_000);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, 3_000).unwrap();
    a.controller.tick(&mut a.host.session, 3_000);
    a.backend.unlock(&b_owner);
    open_load.try_send(()).unwrap();
    a.pump();
    assert!(writable(&a), "a holder that vanished before the observation registered wakes it at once");
    assert_eq!(claims_of(&a.backend, &ws), claims + 2);
    a.backend.drop_signals.set(false);
    a.backend.broadcast(None, OwnerSignal::Released { id: ws.clone(), owner: b_owner.clone(), fence: 2 });
    a.pump();
    assert!(writable(&a));
    assert_eq!(claims_of(&a.backend, &ws), claims + 2, "a delayed Released after the reclaim is stale");
}

#[test]
fn keeping_and_suspension_cancel_the_holder_observation() {
    let (mut a, ws, _, mut b, mut b_host) = held_by_live_peer(quiet());
    a.backend.drop_signals.set(false);
    a.backend.now.set(3_000);
    a.controller.input(&mut a.host.session, WorkspaceInput::Resume, 3_000).unwrap();
    for _ in 0..20 {
        a.controller.tick(&mut a.host.session, 3_000);
        b.tick(&mut b_host.session, 3_000);
    }
    assert_ne!(a.controller.view.id.as_deref(), Some(ws.as_str()), "Keeping falls back");
    assert_eq!(a.backend.watching(), 0, "Keeping cancels the observation");

    let (mut a, ws, b_owner, _b, _b_host) = held_by_live_peer(quiet());
    resume_contended(&mut a, 3_000);
    assert_eq!(a.backend.watching(), 1);
    a.controller.input(&mut a.host.session, WorkspaceInput::Suspend, 3_100).unwrap();
    a.pump();
    assert_eq!(a.backend.watching(), 0, "suspension cancels the observation");
    let claims = claims_of(&a.backend, &ws);
    a.backend.unlock(&b_owner);
    a.pump();
    assert_eq!(claims_of(&a.backend, &ws), claims);
}

#[test]
fn a_successor_that_wins_the_race_is_observed_afresh() {
    let (mut a, ws, b_owner, b, _b_host) = held_by_live_peer(quiet());
    resume_contended(&mut a, 3_000);
    drop(b);
    a.backend.unlock(&b_owner);
    let c_owner = Owner::fresh();
    a.backend.live.borrow_mut().as_mut().unwrap().push(c_owner.id.clone());
    let (c, _c_host) = new_web_tab(&a.backend, Some(c_owner.clone()), 3_000);
    assert_eq!(c.view.id.as_deref(), Some(ws.as_str()));
    let claims = claims_of(&a.backend, &ws);
    a.pump();
    assert_eq!(claims_of(&a.backend, &ws), claims + 1, "the wake revalidates once and contends with the successor");
    assert_eq!(a.host.session.workspace_access(), layer_ui::WorkspaceAccess::Checking);
    assert_eq!(a.backend.watching(), 1);
    a.backend.unlock(&c_owner);
    a.pump();
    assert!(writable(&a));
    assert_eq!(claims_of(&a.backend, &ws), claims + 2);
}

#[test]
fn released_and_unlock_together_revalidate_once() {
    let (mut a, ws, b_owner, b, _b_host) = held_by_live_peer(quiet());
    resume_contended(&mut a, 3_000);
    let claims = claims_of(&a.backend, &ws);
    a.backend.drop_signals.set(false);
    pollster::block_on(Store(a.backend.clone()).execute(StoreRequest::Release { id: ws.clone(), owner: b_owner.clone(), fence: "2".into() })).unwrap();
    drop(b);
    a.backend.unlock(&b_owner);
    a.pump();
    assert!(writable(&a));
    assert_eq!(claims_of(&a.backend, &ws), claims + 1, "Released and unlock together revalidate once");
}

#[test]
fn native_shared_worker_delayed_release_and_live_kernel_lock_past_expiry() {
    let dir = crate::test_support::temp_dir("wstabs4-native");
    std::fs::create_dir_all(&dir).unwrap();
    let worker = StoreWorker::shared(&dir).unwrap();
    let loc = Localizer::shared(UiLanguage::English);
    let tick_native = |c: &mut WorkspaceController<StoreWorker>, h: &mut layer_host::NativeHost, now: u64| {
        for _ in 0..80 {
            c.tick(&mut h.session, now);
            if c.view.ready && c.idle() && !c.regaining_ownership() { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let mut host_a = crate::test_support::uncovered(layer_host::NativeHost::new(Platform::Gtk).unwrap());
    let mut a = WorkspaceController::new_localized(worker.clone(), Platform::Gtk, 1_000, loc.clone(), Arc::new(|| {}));
    tick_native(&mut a, &mut host_a, 1_000);
    let ws = a.view.id.clone().unwrap();

    a.input(&mut host_a.session, WorkspaceInput::Suspend, 2_000).unwrap();
    for _ in 0..80 {
        a.tick(&mut host_a.session, 2_000);
        if a.suspend_settled() { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(a.suspend_settled());

    let mut host_b = crate::test_support::uncovered(layer_host::NativeHost::new(Platform::Gtk).unwrap());
    let mut b = WorkspaceController::new_localized(worker.clone(), Platform::Gtk, 2_500, loc, Arc::new(|| {}));
    tick_native(&mut b, &mut host_b, 2_500);
    assert_eq!(b.view.id.as_deref(), Some(ws.as_str()));

    b.input(&mut host_b.session, WorkspaceInput::Suspend, 3_000).unwrap();
    a.input(&mut host_a.session, WorkspaceInput::Resume, 3_050).unwrap();
    for _ in 0..120 {
        b.tick(&mut host_b.session, 3_050);
        a.tick(&mut host_a.session, 3_050);
        if b.suspend_settled() && host_a.session.workspace_access() == layer_ui::WorkspaceAccess::Writable { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(a.view.id.as_deref(), Some(ws.as_str()));
    assert!(a.view.error.is_none());
    assert_eq!(host_a.session.workspace_access(), layer_ui::WorkspaceAccess::Writable);

    let contend_externally = |a: &mut WorkspaceController<StoreWorker>, host: &mut layer_host::NativeHost, now: u64| {
        a.input(&mut host.session, WorkspaceInput::Suspend, now).unwrap();
        for _ in 0..80 {
            a.tick(&mut host.session, now);
            if a.suspend_settled() { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut external = SqliteStore::open(&dir.join("workspaces.sqlite3")).unwrap();
        let StoreResponse::Entity(claimed) = external.handle(StoreRequest::Claim { id: ws.clone(), owner: Owner::fresh() }).unwrap() else { panic!() };
        let expiry = claimed.claim.unwrap().expires_at_ms;
        a.input(&mut host.session, WorkspaceInput::Resume, now + 500).unwrap();
        for _ in 0..80 {
            a.tick(&mut host.session, now + 500);
            if a.next_tick_ms() == Some(expiry) { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(a.view.id.as_deref(), Some(ws.as_str()));
        assert!(a.view.error.is_none());
        assert_eq!(host.session.workspace_access(), layer_ui::WorkspaceAccess::Checking);
        assert_eq!(a.next_tick_ms(), Some(expiry));
        (external, expiry)
    };
    let (external, _) = contend_externally(&mut a, &mut host_a, 4_000);
    drop(external);
    for _ in 0..200 {
        a.tick(&mut host_a.session, 4_500);
        if host_a.session.workspace_access() == layer_ui::WorkspaceAccess::Writable { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(host_a.session.workspace_access(), layer_ui::WorkspaceAccess::Writable, "a vanished native holder wakes the window before its lease expires");
    assert!(a.view.error.is_none());

    let (external, expiry) = contend_externally(&mut a, &mut host_a, 5_000);

    for _ in 0..100 {
        a.tick(&mut host_a.session, expiry + 100);
        if a.view.owner_lost { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(a.view.owner_lost, "live native kernel lock past expiry must surface OwnedElsewhere without looping");
    assert_eq!(a.view.id.as_deref(), Some(ws.as_str()), "silence past expiry must not auto-switch away from W");
    assert_eq!(status_actions(&a), vec![(ManagerAction::SaveAsNew, false)]);
    drop(external);
    drop(a);
    drop(b);
    drop(worker);
    let _ = std::fs::remove_dir_all(&dir);
}
