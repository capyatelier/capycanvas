use crate::*;
use layer_ui::{LayoutEdit, LayoutRevision, Platform, PreparedWorkspace, WorkspaceCapture, WorkspaceWorkingState};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, StoreError>;

pub async fn store_pending_brush_assets<S: WorkspaceStore>(store: &S, loc: &layer_ui::Localizer) -> std::collections::BTreeSet<(layer_ui::paper_library::BrushAssetKind, String)> {
    let mut assets = std::collections::BTreeSet::new();
    if let Ok(StoreResponse::Pending(batches)) = store.execute(StoreRequest::Pending).await {
        for json in batches.into_iter().filter_map(|b| b.editing_json) {
            assets.extend(layer_ui::EditingState::restore(&json, loc).tools.collect_referenced_brush_assets());
        }
    }
    assets
}
#[derive(Clone)]
struct PendingSave {
    batch: CommitBatch,
    snapshot: EntityHead,
    revisions: Option<Vec<String>>,
    editing: Option<Box<layer_ui::EditingState>>,
}
#[derive(Debug)]
pub enum Revalidated {
    Current,
    MetadataRebased,
    Adopt { incoming: Box<StoredEntity>, expected_id: String, expected_generations: Generations },
    Contended { workspace: String, holder: Claim },
}
#[derive(Default)]
struct State {
    restored_copy: bool,
    editing: Option<Box<layer_ui::EditingState>>,
    saved_editing: Option<Box<layer_ui::EditingState>>,
    editing_generation: u64,
    tools_generation: u64,
    pending_tools_reload: Option<(Box<layer_ui::ToolMemory>, layer_ui::ToolSlotMemory, u64)>,
    saved: Option<StoredEntity>,
    latest: Option<EntityHead>,
    unsaved: BTreeMap<String, LayoutRevision>,
    acknowledged: Vec<String>,
    written: std::collections::BTreeSet<String>,
    pending: Option<PendingSave>,
    failed_operation: Option<CommitBatch>,
    older_failed_operations: Vec<CommitBatch>,
    items: Vec<ItemSummary>,
    switcher: Option<Vec<String>>,
    workspace_order: Option<Vec<String>>,
    error: Option<StoreError>,
    error_operation: Option<String>,
}
/// Called from one UI/input owner. RefCell borrows never span storage awaits;
/// accepted live edits can continue while an immutable save is in flight.
pub struct WorkspaceManager<S: WorkspaceStore> {
    localization: RefCell<std::sync::Arc<layer_ui::Localizer>>,
    pub store: S,
    pub owner: Owner,
    pub platform: Platform,
    pub(crate) initial_workspace: Cell<layer_ui::WorkspacePreset>,
    state: RefCell<State>,
    saving: Cell<bool>,
    /// Replaces `store` for the rest of this manager's life once set.
    memory: RefCell<Option<BrowserDatabase>>,
    /// The latest host time, used for leases in `memory`.
    pub(crate) clock: Cell<u64>,
}
impl<S: WorkspaceStore> Drop for WorkspaceManager<S> {
    fn drop(&mut self) {
        self.store.retire_owner(&self.owner);
    }
}
impl<S: WorkspaceStore> WorkspaceManager<S> {
    pub fn new(store: S, platform: Platform) -> Self {
        Self::new_localized(store, platform, layer_ui::Localizer::shared(layer_ui::UiLanguage::English))
    }
    pub fn new_localized(store: S, platform: Platform, localization: std::sync::Arc<layer_ui::Localizer>) -> Self {
        Self {
            localization: RefCell::new(localization),
            store,
            owner: Owner::fresh(),
            platform,
            initial_workspace: Cell::new(layer_ui::WorkspacePreset::initial(platform, false)),
            state: RefCell::new(State::default()),
            saving: Cell::new(false),
            memory: RefCell::new(None),
            clock: Cell::new(0),
        }
    }
    pub fn localization(&self) -> std::sync::Arc<layer_ui::Localizer> {
        self.localization.borrow().clone()
    }
    pub fn set_localization(&self, localization: std::sync::Arc<layer_ui::Localizer>) -> bool {
        let mut current = self.localization.borrow_mut();
        if current.language() == localization.language() {
            return false;
        }
        *current = localization;
        true
    }
    pub(crate) async fn execute(&self, request: StoreRequest) -> Result<StoreResponse> {
        let mut response = if self.in_memory() {
            self.memory
                .borrow_mut()
                .as_mut()
                .unwrap()
                .execute(request, self.clock.get())?
        } else {
            self.store.execute(request).await?
        };
        match &mut response {
            StoreResponse::Entity(stored)
            | StoreResponse::ImportedPackage { stored: Some(stored), .. } => {
                if stored.fallback {
                    stored.entity.content = self.starting_content(&stored.entity.id);
                }
                stored.entity.resolve_phone()?;
                stored.entity.resolve_gallery()?;
                stored.entity.resolve_settings_presentation();
            }
            StoreResponse::Item(entity) => {
                entity.resolve_phone()?;
                entity.resolve_gallery()?;
                entity.resolve_settings_presentation();
            }
            _ => {}
        }
        Ok(response)
    }
    pub(crate) async fn set_aside_storage(&self) -> Result<()> {
        *self.state.borrow_mut() = State::default();
        if let StoreResponse::SetAside {restored} = self.execute(StoreRequest::SetAside).await? {
            self.state.borrow_mut().restored_copy = restored;
        }
        Ok(())
    }
    fn starting_content(&self, id: &str) -> HeadContent {
        let id = if is_default_item(id) { id } else { self.initial_id() };
        Entity::included_workspace(id, self.platform, 0).unwrap().content.into()
    }
    fn initial_id(&self) -> &'static str {
        DEFAULT_WORKSPACES.iter().find(|(_, preset)| *preset == self.initial_workspace.get()).unwrap().0
    }
    /// Continue on a new store that lives only in this manager.
    pub fn use_memory(&self) {
        *self.state.borrow_mut() = State::default();
        self.store.retire_owner(&self.owner);
        *self.memory.borrow_mut() = Some(BrowserDatabase::default());
    }
    pub fn in_memory(&self) -> bool {
        self.memory.borrow().is_some()
    }
    pub fn active_id(&self) -> Option<String> {
        self.state.borrow().latest.as_ref().map(|e| e.id.clone())
    }
    pub fn summary_display_name(&self, summary: &ItemSummary) -> String {
        summary.display_name(&self.localization())
    }
    pub fn display_name(&self, id: &str, metadata: &Metadata) -> String {
        workspace_display_name(id, metadata, &self.localization())
    }
    pub fn active_name(&self) -> Option<String> {
        self.state
            .borrow()
            .latest
            .as_ref()
            .map(|e| self.display_name(&e.id, &e.metadata))
    }
    pub fn current(&self) -> Option<EntityHead> {
        self.state.borrow().latest.clone()
    }
    pub fn current_record(&self) -> Option<StoredEntity> {
        let state = self.state.borrow();
        let mut saved = state.saved.clone()?;
        saved.entity = state.latest.clone()?;
        Some(saved)
    }
    pub fn items(&self) -> Vec<ItemSummary> {
        self.state.borrow().items.clone()
    }
    pub fn binding(&self) -> Option<layer_ui::ManagedWorkspace> {
        let current = self.current()?;
        let baseline = current.starting_layout(self.platform).ok()?;
        let mut items = self.items();
        items.retain(|i| i.metadata.kind == ItemKind::Workspace);
        let switcher_ids = self.switcher_display_ids();
        let mut switcher_phone_grids = BTreeMap::new();
        for id in &switcher_ids {
            let grid = if *id == current.id {
                match &current.content {
                    HeadContent::Workspace { head, .. } => head.current.layout.phone_grid.clone(),
                    _ => None,
                }
            } else {
                items.iter().find(|item| item.id == *id).and_then(|item| item.phone_grid.clone())
            };
            if let Some(grid) = grid {
                switcher_phone_grids.insert(id.clone(), grid);
            }
        }
        let switcher = switcher_ids.into_iter()
            .filter_map(|id| items.iter().find(|item| item.id == id))
            .map(|item| layer_ui::WorkspaceChoice { name: self.summary_display_name(item), id: item.id.clone() })
            .collect();
        items.sort_by_key(|i| std::cmp::Reverse(i.metadata.last_used_ms));
        Some(layer_ui::ManagedWorkspace {
            id: current.id.clone(),
            name: self.display_name(&current.id, &current.metadata),
            baseline,
            switcher,
            switcher_phone_grids,
            choices: items
                .into_iter()
                .map(|i| layer_ui::WorkspaceChoice {
                    name: self.summary_display_name(&i),
                    id: i.id,
                })
                .collect(),
        })
    }
    pub fn error(&self) -> Option<StoreError> {
        self.state.borrow().error.clone()
    }
    pub fn set_error(&self, error: StoreError) {
        let mut state = self.state.borrow_mut();
        state.error = Some(error);
        state.error_operation = None;
    }
    pub fn saving(&self) -> bool {
        self.saving.get()
    }
    pub fn dirty(&self) -> bool {
        let s = self.state.borrow();
        match (&s.saved, &s.latest) {
            (Some(saved), Some(latest)) => &saved.entity != latest || s.editing != s.saved_editing || s.pending.is_some(),
            _ => false,
        }
    }
    pub fn saved_generations(&self) -> Option<Generations> { self.state.borrow().saved.as_ref().map(|s| s.generations) }
    pub fn has_unsaved_workspace(&self) -> bool {
        let s = self.state.borrow();
        let Some(saved) = s.saved.as_ref() else { return false; };
        s.latest.as_ref().is_some_and(|l| &saved.entity != l) || !s.unsaved.is_empty() || self.has_workspace_delivery(&s, &saved.entity.id)
    }
    fn has_workspace_delivery(&self, s: &State, id: &str) -> bool {
        s.pending.as_ref().is_some_and(|p| p.batch.writes.iter().any(|w| w.id == id))
            || s.failed_operation.iter().chain(&s.older_failed_operations).any(|b| b.writes.iter().any(|w| w.id == id))
    }
    pub fn has_failed_resolution(&self) -> bool {
        let s = self.state.borrow();
        s.failed_operation.iter().chain(&s.older_failed_operations).any(|b| !b.abandon_operations.is_empty())
    }
    pub fn editing(&self) -> Option<Box<layer_ui::EditingState>> { self.state.borrow().editing.clone() }
    pub fn editing_generation(&self) -> u64 { self.state.borrow().editing_generation }
    pub fn take_tools_reload(&self) -> Option<(Box<layer_ui::ToolMemory>, layer_ui::ToolSlotMemory, u64)> {
        self.state.borrow_mut().pending_tools_reload.take()
    }
    pub(crate) fn restored_copy(&self) -> bool { self.state.borrow().restored_copy }
    pub async fn load_editing(&self) -> Result<()> {
        if let StoreResponse::Editing { state: editing, generation } = self.execute(StoreRequest::Editing {language:self.localization().language()}).await? {
            let mut state = self.state.borrow_mut();
            if generation < state.tools_generation {
                return Ok(());
            }
            state.saved_editing = editing.clone();
            state.editing = editing;
            state.editing_generation = state.editing_generation.max(generation);
            state.tools_generation = generation;
        }
        Ok(())
    }
    pub fn install_tools_reload(
        &self,
        tools: Box<layer_ui::ToolMemory>,
        tool_slots: layer_ui::ToolSlotMemory,
        generation: u64,
    ) -> Option<(Box<layer_ui::ToolMemory>, layer_ui::ToolSlotMemory, u64)> {
        let mut state = self.state.borrow_mut();
        if generation < state.tools_generation {
            return None;
        }
        state.tools_generation = generation;
        state.editing_generation = state.editing_generation.max(generation);
        let loc = self.localization();
        let old_saved = state.saved_editing.clone();
        let old_editing = state.editing.clone();
        let sync_state = |slot: &mut Option<Box<layer_ui::EditingState>>| {
            let entry = slot.get_or_insert_with(|| Box::new(layer_ui::EditingState::new_localized(&loc)));
            entry.tools = (*tools).clone();
            entry.tool_slots = tool_slots.clone();
            entry.repair_dependent_choices();
        };
        sync_state(&mut state.saved_editing);
        sync_state(&mut state.editing);
        if let (Some(base), Some(cur), Some(reloaded)) = (old_saved, old_editing, state.editing.as_deref())
            && base != cur
            && let Ok(merged) = overlay_live_editing(&base, &cur, reloaded)
        {
            state.editing = Some(Box::new(merged));
        }
        let effective = state.editing.as_ref().map_or((tools, tool_slots), |e| (Box::new(e.tools.clone()), e.tool_slots.clone()));
        state.pending_tools_reload = Some((effective.0.clone(), effective.1.clone(), generation));
        Some((effective.0, effective.1, generation))
    }
    pub async fn reload_tools(&self) -> Result<Option<(Box<layer_ui::ToolMemory>, layer_ui::ToolSlotMemory, u64)>> {
        let StoreResponse::Tools { tools, tool_slots, generation } = self
            .execute(StoreRequest::Tools {
                language: self.localization().language(),
            })
            .await?
        else {
            return Err(StoreError::invalid("Unexpected brushes reload reply."));
        };
        Ok(self.install_tools_reload(tools, tool_slots, generation))
    }
    pub async fn apply_structural_op(&self, op: StructuralOp, now: u64) -> Result<StructuralOpResult> {
        self.apply_structural_op_with_id(new_id(), op, now).await
    }
    pub async fn apply_structural_op_with_id(
        &self,
        operation_id: String,
        op: StructuralOp,
        now: u64,
    ) -> Result<StructuralOpResult> {
        let response = self
            .execute(StoreRequest::ApplyOp {
                operation_id: operation_id.clone(),
                owner: self.owner.clone(),
                op,
                now,
            })
            .await;
        match response {
            Ok(StoreResponse::OpApplied(result)) => Ok(*result),
            Ok(_) => Err(StoreError::invalid("Unexpected structural operation reply.")),
            Err(error) => {
                if matches!(
                    error.kind,
                    ErrorKind::InvalidData
                        | ErrorKind::Conflict
                        | ErrorKind::NotFound
                        | ErrorKind::NameCollision
                        | ErrorKind::OwnedElsewhere
                ) {
                    let _ = self.execute(StoreRequest::DiscardPendingOp { operation_id }).await;
                }
                Err(error)
            }
        }
    }
    pub fn live_workspace_layout(&self) -> Option<(String, layer_ui::DockLayout)> {
        self.state.borrow().latest.as_ref().and_then(|e| match &e.content {
            HeadContent::Workspace { head, .. } => Some((e.id.clone(), head.current.layout.clone())),
            HeadContent::Toolbar { .. } => None,
        })
    }
    pub async fn pending_referenced_brush_assets(&self) -> std::collections::BTreeSet<(layer_ui::paper_library::BrushAssetKind, String)> {
        store_pending_brush_assets(&self.store, &self.localization()).await
    }
    pub fn observe_editing(&self, editing: layer_ui::EditingState) { self.state.borrow_mut().editing = Some(Box::new(editing)); }
    pub(crate) fn adopt_editing(&self, editing: layer_ui::EditingState) {
        let mut state = self.state.borrow_mut();
        state.saved_editing = Some(Box::new(editing.clone()));
        state.editing = Some(Box::new(editing));
    }
    pub(crate) fn editing_baseline(&self) -> Box<layer_ui::EditingState> { self.state.borrow().saved_editing.clone().unwrap_or_else(||Box::new(layer_ui::EditingState::new_localized(&self.localization()))) }
    pub(crate) fn refresh_editing(
        &self,
        mut remote: Box<layer_ui::EditingState>,
        baseline: Box<layer_ui::EditingState>,
        generation: u64,
        current: layer_ui::EditingState,
    ) -> Result<layer_ui::EditingState> {
        let mut state = self.state.borrow_mut();
        let stale_tools = generation < state.tools_generation;
        if stale_tools {
            remote.tools = current.tools.clone();
            remote.tool_slots = current.tool_slots.clone();
        }
        if remote == baseline {
            state.editing_generation = state.editing_generation.max(generation);
            if !stale_tools {
                state.tools_generation = generation;
            }
            return Ok(current);
        }
        let merged = overlay_live_editing(&baseline, &current, &remote)?;
        state.saved_editing = Some(remote);
        state.editing = Some(Box::new(merged.clone()));
        state.editing_generation = state.editing_generation.max(generation);
        if !stale_tools {
            state.tools_generation = generation;
        }
        Ok(merged)
    }
    pub fn observe_working(&self, working: WorkspaceWorkingState) {
        if let Some(entity) = &mut self.state.borrow_mut().latest {
            entity.working = Some(working);
        }
    }
    pub fn observe(&self, capture: WorkspaceCapture, now: u64) {
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        let Some(entity) = &mut state.latest else { return };
        let HeadContent::Workspace { head, .. } = &mut entity.content else { return };
        let known = |id: &str| {
            state.unsaved.get(id).map(|revision| revision.timestamp_ms)
                .or_else(|| (head.current.id == id).then_some(head.current.timestamp_ms))
                .filter(|date| *date != 0)
        };
        let mut edit = capture.history;
        edit.unsaved.retain(|id, _| !state.acknowledged.contains(id));
        for revision in edit.unsaved.values_mut().filter(|revision| revision.timestamp_ms == 0) {
            revision.timestamp_ms = known(&revision.id).unwrap_or(now);
        }
        let current = &mut edit.head.current;
        if current.timestamp_ms == 0 {
            current.timestamp_ms = edit.unsaved.get(&current.id).map(|revision| revision.timestamp_ms)
                .or_else(|| known(&current.id)).unwrap_or(now);
        }
        **head = edit.head;
        let active_id = entity.id.clone();
        let active_grid = head.current.layout.phone_grid.clone();
        state.unsaved = edit.unsaved;
        entity.working = Some(capture.working);
        if let Some(item) = state.items.iter_mut().find(|item| item.id == active_id) {
            item.phone_grid = active_grid;
        }
    }
    pub fn take_acknowledged(&self) -> Vec<String> {
        std::mem::take(&mut self.state.borrow_mut().acknowledged)
    }
    pub fn activate(&self, incoming: StoredEntity) -> Option<StoredEntity> {
        let mut s = self.state.borrow_mut();
        let outgoing = s.saved.take();
        if let HeadContent::Workspace { head, .. } = &incoming.entity.content
            && let Some(item) = s.items.iter_mut().find(|item| item.id == incoming.entity.id)
        {
            item.phone_grid = head.current.layout.phone_grid.clone();
        }
        s.latest = Some(incoming.entity.clone());
        s.saved = Some(incoming);
        s.unsaved.clear();
        s.acknowledged.clear();
        s.written.clear();
        s.pending = None;
        s.error = None;
        s.error_operation = None;
        outgoing
    }
    async fn publish(&self, batch: CommitBatch) -> Result<CommitReceipt> {
        let id = batch.operation_id.clone();
        let response = match self
            .execute(StoreRequest::Commit {
                batch: batch.clone(),
            })
            .await
        {
            Ok(response) => response,
            Err(error) => {
                if let Ok(StoreResponse::Receipt(Some(receipt))) = self
                    .execute(StoreRequest::Receipt {
                        operation_id: id.clone(),
                    })
                    .await
                {
                    StoreResponse::Committed(receipt)
                } else {
                    let mut state = self.state.borrow_mut();
                    if matches!(
                        error.kind,
                        ErrorKind::Unavailable
                            | ErrorKind::FailedWrite
                            | ErrorKind::StorageFull
                            | ErrorKind::Conflict
                    ) && batch
                        .writes
                        .iter()
                        .any(|write| !(write.create && model::is_default_item(&write.id)))
                        && state
                            .pending
                            .as_ref()
                            .is_none_or(|p| p.batch.operation_id != id)
                    {
                        if let Some(previous) = state.failed_operation.take()
                            && previous.operation_id != id
                        {
                            state.older_failed_operations.retain(|b| {
                                b.operation_id != previous.operation_id && b.operation_id != id
                            });
                            state.older_failed_operations.push(previous);
                        }
                        state.failed_operation = Some(batch);
                        state.error = Some(error.clone());
                        state.error_operation = Some(id);
                    }
                    return Err(error);
                }
            }
        };
        let StoreResponse::Committed(receipt) = response else {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::UnexpectedWorkspaceCommitReply));
        };
        // A lost acknowledgement leaves delivery bookkeeping for later cleanup;
        // it does not turn a successfully committed operation into a failed save.
        let _ = self
            .execute(StoreRequest::Acknowledge { operation_id: id })
            .await;
        self.forget_operation(&receipt.operation_id);
        Ok(receipt)
    }
    fn forget_operation(&self, operation_id: &str) {
        let mut state = self.state.borrow_mut();
        if state
            .failed_operation
            .as_ref()
            .is_some_and(|b| b.operation_id == operation_id)
        {
            state.failed_operation = None;
        }
        state
            .older_failed_operations
            .retain(|b| b.operation_id != operation_id);
        if state.error_operation.as_deref() == Some(operation_id) {
            state.error = None;
            state.error_operation = None;
        }
    }
    fn attach_editing_patch(&self, s: &State, batch: &mut CommitBatch, skip_structural: bool) -> Result<Option<Box<layer_ui::EditingState>>> {
        let Some(editing) = (s.editing != s.saved_editing).then(|| s.editing.clone()).flatten() else { return Ok(None); };
        let previous = s.saved_editing.as_ref().map(serde_json::to_value)
            .unwrap_or_else(|| serde_json::to_value(layer_ui::EditingState::new_localized(&self.localization())))?;
        let fields: Vec<String> = crate::store_rules::changed_editing_paths(&previous, &serde_json::to_value(&editing)?)
            .into_iter()
            .filter(|p| !crate::store_rules::is_brush_generation_path(p) && (!skip_structural || !crate::store_rules::is_structural_editing_path(p)))
            .collect();
        if fields.is_empty() { return Ok(None); }
        batch.editing_fields = Some(fields);
        batch.editing_json = Some(serde_json::to_string(&editing)?);
        Ok(Some(editing))
    }
    async fn settle_editing_only_pending(&self) -> Result<()> {
        if self.state.borrow().pending.as_ref().is_some_and(|p| p.batch.writes.is_empty()) { self.save_once().await?; }
        Ok(())
    }
    async fn collect_workspace_abandon_ids(&self, workspace_id: &str) -> Result<Vec<String>> {
        let candidates: Vec<(String, bool)> = {
            let s = self.state.borrow();
            let mut ids: Vec<_> = s.pending.iter().filter(|p| p.batch.writes.iter().any(|w| w.id == workspace_id))
                .map(|p| (p.batch.operation_id.clone(), true)).collect();
            for b in s.failed_operation.iter().chain(&s.older_failed_operations) {
                if b.writes.iter().any(|w| w.id == workspace_id) && !ids.iter().any(|(id, _)| id == &b.operation_id) {
                    ids.push((b.operation_id.clone(), false));
                }
            }
            ids
        };
        let mut to_abandon = Vec::new();
        for (op_id, is_pending) in candidates {
            match self.execute(StoreRequest::Receipt { operation_id: op_id.clone() }).await? {
                StoreResponse::Receipt(Some(_)) if is_pending => self.save_once().await?,
                StoreResponse::Receipt(Some(_)) => {
                    let _ = self.execute(StoreRequest::Acknowledge { operation_id: op_id.clone() }).await;
                    self.forget_operation(&op_id);
                }
                _ => to_abandon.push(op_id),
            }
        }
        Ok(to_abandon)
    }
    pub(crate) async fn publish_with_editing_repair(&self, mut batch: CommitBatch, retry_invalid_data: bool) -> Result<CommitReceipt> {
        let abandoned = batch.abandon_operations.clone();
        let receipt = match self.publish(batch.clone()).await {
            Ok(receipt) => receipt,
            Err(error) if batch.editing_json.is_some()
                && (error.known == Some(WorkspaceRefusal::BrushesChangedInAnotherWindow) || (retry_invalid_data && error.kind == ErrorKind::InvalidData)) =>
            {
                let StoreResponse::Editing { state: remote, .. } = self.execute(StoreRequest::Editing { language: self.localization().language() }).await?
                else { return Err(error); };
                let remote = remote.map(|s| *s).unwrap_or_else(|| layer_ui::EditingState::new_localized(&self.localization()));
                let failed_id = std::mem::replace(&mut batch.operation_id, new_id());
                self.forget_operation(&failed_id);
                batch.abandon_operations.push(failed_id);
                if let (Some(fields), Some(raw_json)) = (batch.editing_fields.take(), batch.editing_json.take())
                    && let Ok(incoming_val) = serde_json::from_str::<serde_json::Value>(&raw_json)
                    && let Ok(Some(merged)) = overlay_repaired_editing(&remote, &incoming_val, &fields)
                    && let (Ok(remote_val), Ok(merged_val)) = (serde_json::to_value(&remote), serde_json::to_value(&merged))
                {
                    let kept: Vec<String> = crate::store_rules::changed_editing_paths(&remote_val, &merged_val).into_iter()
                        .filter(|p| !crate::store_rules::is_structural_editing_path(p) && !crate::store_rules::is_brush_generation_path(p)).collect();
                    if !kept.is_empty() {
                        batch.editing_json = Some(serde_json::to_string(&merged)?);
                        batch.editing_fields = Some(kept);
                    }
                }
                let receipt = self.publish(batch).await?;
                let _ = self.reload_tools().await;
                receipt
            }
            Err(error) => return Err(error),
        };
        for op in &abandoned { self.forget_operation(op); }
        let mut state = self.state.borrow_mut();
        if state.pending.as_ref().is_some_and(|p| abandoned.contains(&p.batch.operation_id)) { state.pending = None; }
        Ok(receipt)
    }
    fn record_editing_receipt(&self, submitted: Option<Box<layer_ui::EditingState>>, receipt: &CommitReceipt) {
        if let Some(editing) = submitted {
            let mut state = self.state.borrow_mut();
            state.saved_editing = Some(editing);
            if let Some(generation) = receipt.editing_generation { state.editing_generation = state.editing_generation.max(generation); }
        }
    }
    fn bind_window(&self, batch: &mut CommitBatch, id: &str) {
        batch
            .bindings
            .push(("last_workspace".into(), Some(id.into())));
        batch
            .bindings
            .push((format!("window:{}", self.owner.id), Some(id.into())));
    }
    pub fn has_failed_operation(&self) -> bool {
        let state = self.state.borrow();
        state.failed_operation.is_some() || !state.older_failed_operations.is_empty()
    }
    fn failed_claims(&self) -> std::collections::BTreeSet<(String, u64)> {
        let state = self.state.borrow();
        state.failed_operation.iter().chain(&state.older_failed_operations)
            .flat_map(|batch| &batch.writes).filter(|write| !write.create && write.fence != 0)
            .map(|write| (write.id.clone(), write.fence)).collect()
    }
    fn apply_metadata_receipt(&self, id: &str, metadata: Metadata, receipt: &CommitReceipt) {
        let Some((_, generations)) = receipt.items.iter().find(|(item, _)| item == id) else { return; };
        let mut state = self.state.borrow_mut();
        if let Some(saved) = state.saved.as_mut().filter(|saved| saved.entity.id == id) {
            saved.entity.metadata = metadata.clone();
            saved.generations = *generations;
        }
        if let Some(latest) = state.latest.as_mut().filter(|latest| latest.id == id) { latest.metadata = metadata; }
    }
    pub async fn retry_failed_operation(&self) -> Result<Option<StoredEntity>> {
        let batch = {
            let state = self.state.borrow();
            state
                .failed_operation
                .clone()
                .or_else(|| state.older_failed_operations.last().cloned())
        };
        let Some(batch) = batch else {
            return Ok(None);
        };
        let restores_editing = batch.editing_json.is_some();
        if batch.abandon_operations.is_empty() { self.flush().await?; }
        let incoming = batch
            .bindings
            .iter()
            .find(|(key, _)| key == &format!("window:{}", self.owner.id))
            .and_then(|(_, id)| id.clone())
            .or_else(|| self.active_id().filter(|id| batch.writes.iter().any(|write|
                &write.id == id && (write.content_json.is_some() || write.layout_json.is_some() || write.working_json.is_some()))));
        let claims: Vec<_> = batch.writes.iter().filter(|write| !write.create && write.fence != 0)
            .map(|write| (write.id.clone(), write.fence)).collect();
        let metadata: Vec<_> = batch.writes.iter().filter_map(|write| write.metadata.clone().map(|metadata| (write.id.clone(), metadata))).collect();
        let receipt = self.publish_with_editing_repair(batch, false).await?;
        if restores_editing { let _ = self.load_editing().await; }
        for (id, metadata) in metadata { self.apply_metadata_receipt(&id, metadata, &receipt); }
        for (id, fence) in claims {
            if self.active_id().as_ref() != Some(&id) && incoming.as_ref() != Some(&id)
                && !self.failed_claims().contains(&(id.clone(), fence))
            {
                let _ = self.execute(StoreRequest::Release { id, owner: self.owner.clone(), fence: fence.to_string() }).await;
            }
        }
        self.refresh().await?;
        self.refresh_switcher().await?;
        match incoming {
            Some(id) => self.claim(&id).await.map(Some),
            None => Ok(None),
        }
    }
    pub async fn refresh(&self) -> Result<()> {
        let StoreResponse::List(items) = self.execute(StoreRequest::List).await? else {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::UnexpectedWorkspaceListReply));
        };
        self.state.borrow_mut().items = items;
        Ok(())
    }
    pub async fn load(&self, id: &str) -> Result<StoredEntity> {
        match self.execute(StoreRequest::Load { id: id.into() }).await? {
            StoreResponse::Entity(entity) => Ok(*entity),
            _ => Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::UnexpectedWorkspaceLoadReply)),
        }
    }
    pub async fn item(&self, id: &str) -> Result<Entity> {
        match self.execute(StoreRequest::Item { id: id.into() }).await? {
            StoreResponse::Item(entity) => Ok(*entity),
            _ => Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::UnexpectedWorkspaceLoadReply)),
        }
    }
    pub async fn layout_revision(&self, id: &str, revision: &str) -> Result<LayoutRevision> {
        match self.execute(StoreRequest::Revision { id: id.into(), revision: revision.into() }).await? {
            StoreResponse::Revision(mut revision) => {
                let state = self.state.borrow();
                let written = state.latest.as_ref().is_some_and(|latest| latest.id == id) && state.written.contains(&revision.id);
                if !written {
                    model::admit_revision(&mut revision)?;
                    model::resolve_phone(id, &mut revision.layout)?;
                    model::resolve_gallery(id, &mut revision.layout)?;
                    model::resolve_settings_presentation(id, &mut revision.layout);
                }
                Ok(*revision)
            }
            _ => Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::UnexpectedWorkspaceLoadReply)),
        }
    }
    pub async fn layout_versions(&self, id: &str) -> Result<Vec<LayoutVersion>> {
        match self.execute(StoreRequest::Versions { id: id.into() }).await? {
            StoreResponse::Versions(versions) => Ok(layout_history_versions(versions)),
            _ => Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::UnexpectedWorkspaceLoadReply)),
        }
    }
    pub(crate) async fn claim(&self, id: &str) -> Result<StoredEntity> {
        match self
            .execute(StoreRequest::Claim {
                id: id.into(),
                owner: self.owner.clone(),
            })
            .await?
        {
            StoreResponse::Entity(entity) => Ok(*entity),
            _ => Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::UnexpectedWorkspaceClaimReply)),
        }
    }
    pub async fn release(&self, entity: &StoredEntity) {
        if entity.claim.as_ref().is_some_and(|claim| self.failed_claims().contains(&(entity.entity.id.clone(), claim.fence))) { return; }
        let _ = self.release_checked(entity).await;
    }
    async fn release_checked(&self, entity: &StoredEntity) -> Result<()> {
        if let Some(claim) = &entity.claim {
            self.execute(StoreRequest::Release {
                id: entity.entity.id.clone(),
                owner: self.owner.clone(),
                fence: claim.fence.to_string(),
            })
            .await?;
        }
        Ok(())
    }
    /// Populate built-ins without claiming or creating a window workspace.
    /// Native scene restoration can then prefer its own durable binding.
    pub async fn initialize_catalog(&self, now: u64) -> Result<()> {
        self.execute(StoreRequest::Maintenance {
            owner: None,
            clear_older: false,
        })
        .await?;
        self.refresh().await?;
        self.ensure_defaults(now).await
    }
    pub async fn initialize(&self, now: u64) -> Result<StoredEntity> {
        if self.has_failed_operation()
            && let Some(incoming) = self.retry_failed_operation().await?
        {
            return Ok(incoming);
        }
        self.refresh().await?;
        // Fresh included rows must not displace a user's prior workspace, even
        // when a host has already initialized the catalog for scene restoration.
        let prior_workspace = self
            .items()
            .into_iter()
            .filter(|i| i.metadata.kind == ItemKind::Workspace && !i.metadata.builtin)
            .max_by_key(|i| i.metadata.last_used_ms)
            .map(|i| i.id);
        self.initialize_catalog(now).await?;
        let binding = match self
            .execute(StoreRequest::Binding {
                key: "last_workspace".into(),
            })
            .await?
        {
            StoreResponse::Binding(binding) => binding,
            _ => None,
        };
        let id = binding
            .filter(|id| self.items().iter().any(|i| &i.id == id))
            .or(prior_workspace)
            .unwrap_or_else(|| self.initial_id().into());
        self.prepare_startup(&id, now).await
    }

    /// After catalog initialization, resume this window's workspace or reuse an
    /// available one. Explicit user switches must still use `prepare_switch`.
    pub async fn prepare_startup(&self, preferred: &str, now: u64) -> Result<StoredEntity> {
        self.prepare_startup_inner(preferred, now, false).await
    }
    /// Restoring this window's existing selection still acquires a fenced claim,
    /// but does not make that workspace a new selection in other windows.
    pub async fn resume_startup(&self, preferred: &str, now: u64) -> Result<StoredEntity> {
        self.prepare_startup_inner(preferred, now, true).await
    }
    fn ordered_workspace_candidates(&self, preferred: &str) -> Vec<ItemSummary> {
        let mut candidates: Vec<_> = self.items().into_iter().filter(|i| i.metadata.kind == ItemKind::Workspace).collect();
        candidates.sort_by_key(|i| {
            let p = if i.id == preferred { 0 } else { [1, 0, 2].iter().position(|&k| i.id == DEFAULT_WORKSPACES[k].0).map_or(4, |k| k + 1) };
            (p, std::cmp::Reverse(i.metadata.last_used_ms), i.id.clone())
        });
        candidates
    }
    pub(crate) async fn select_available_workspace(&self, exclude: &str, now: u64) -> Result<StoredEntity> {
        self.refresh().await?;
        for c in self.ordered_workspace_candidates("").into_iter().filter(|c| c.id != exclude) {
            match self.claim_and_select(&c.id, now, false).await {
                Ok(incoming) => return Ok(incoming),
                Err(e) if matches!(e.kind, ErrorKind::OwnedElsewhere | ErrorKind::InvalidData | ErrorKind::NotFound) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(crate::store_rules::owned_elsewhere())
    }
    async fn prepare_startup_inner(
        &self,
        preferred: &str,
        now: u64,
        resume: bool,
    ) -> Result<StoredEntity> {
        self.refresh().await?;
        let candidates = self.ordered_workspace_candidates(preferred);
        let mut occupied = false;
        for candidate in &candidates {
            match self
                .prepare_switch_inner(&candidate.id, now, resume && candidate.id == preferred)
                .await
            {
                Ok(incoming) => return Ok(incoming),
                Err(error) if error.kind == ErrorKind::OwnedElsewhere => occupied = true,
                Err(error) if error.kind == ErrorKind::InvalidData => continue,
                Err(error) => return Err(error),
            }
        }
        for candidate in candidates {
            let source = match self.item(&candidate.id).await {
                Ok(source) => source,
                Err(error) if error.kind == ErrorKind::InvalidData => continue,
                Err(error) => return Err(error),
            };
            let name = message(&self.localization(), layer_ui::MessageId::WORKSPACE_COPY_NAME, &[("name", self.display_name(&source.id, &source.metadata))]);
            return self.create_from_snapshot(source, &name, now).await;
        }
        if occupied { return Err(crate::store_rules::owned_elsewhere()); }
        let source = Entity::included_workspace(self.initial_id(),self.platform,now).unwrap();
        let name = self.display_name(&source.id,&source.metadata);
        self.create_from_snapshot(source,&name,now).await
    }

    async fn ensure_defaults(&self, now: u64) -> Result<()> {
        for (workspace_id, _) in DEFAULT_WORKSPACES {
            self.ensure_default(
                Entity::included_workspace(workspace_id, self.platform, now).unwrap(),
            )
            .await?;
        }
        Ok(())
    }
    async fn ensure_default(&self, entity: Entity) -> Result<()> {
        if self.items().iter().any(|i| i.id == entity.id) {
            return Ok(());
        }
        let batch = CommitBatch::prepare(
            self.owner.clone(),
            vec![Mutation::Create {
                entity,
                claim: false,
                name_policy: NamePolicy::Unique,
            }],
        )?;
        let operation = batch.operation_id.clone();
        let result = self.publish(batch).await;
        self.refresh().await?;
        if let Err(error) = result {
            if error.kind != ErrorKind::Conflict {
                return Err(error);
            }
            let mut cleanup = CommitBatch::prepare(self.owner.clone(), Vec::new())?;
            cleanup.abandon_operations.push(operation);
            self.publish(cleanup).await?;
        }
        Ok(())
    }
    /// Local scene/window restoration identity stays outside portable exports.
    pub async fn bind_resume_key(&self, key: &str) -> Result<()> {
        let id = self
            .active_id()
            .ok_or_else(|| StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::NoWorkspaceIsActive))?;
        let mut batch = CommitBatch::prepare(self.owner.clone(), Vec::new())?;
        batch.bindings.push((key.into(), Some(id)));
        self.publish(batch).await.map(|_| ())
    }
    pub(crate) async fn create_and_bind(&self, entity: Entity, name_policy: NamePolicy) -> Result<StoredEntity> {
        self.create_and_bind_with(entity, name_policy, Vec::new(), false).await
    }
    async fn create_and_bind_with(&self, entity: Entity, name_policy: NamePolicy, abandon: Vec<String>, with_editing: bool) -> Result<StoredEntity> {
        let id = entity.id.clone();
        let mut batch = CommitBatch::prepare(self.owner.clone(), vec![Mutation::Create { entity, claim: true, name_policy }])?;
        self.bind_window(&mut batch, &id);
        batch.pin_workspaces.push(id.clone());
        batch.abandon_operations = abandon;
        let submitted = if with_editing { self.attach_editing_patch(&self.state.borrow(), &mut batch, true)? } else { None };
        let receipt = self.publish_with_editing_repair(batch, false).await?;
        self.record_editing_receipt(submitted, &receipt);
        self.refresh().await?;
        self.refresh_switcher().await?;
        self.load(&id).await
    }
    pub async fn prepare_switch(&self, id: &str, now: u64) -> Result<StoredEntity> {
        self.prepare_switch_inner(id, now, false).await
    }
    async fn prepare_switch_inner(&self, id: &str, now: u64, resume: bool) -> Result<StoredEntity> {
        self.flush().await?;
        self.claim_and_select(id, now, resume).await
    }
    async fn claim_and_select(&self, id: &str, now: u64, resume: bool) -> Result<StoredEntity> {
        let mut incoming = self.claim(id).await?;
        let outcome = async {
            PreparedWorkspace::new(incoming.entity.capture()?).map_err(StoreError::workspace)?;
            if resume {
                return Ok(incoming.clone());
            }
            let mut metadata = incoming.entity.metadata.clone();
            metadata.last_used_ms = now;
            let mut batch = CommitBatch::prepare(
                self.owner.clone(),
                vec![update(&incoming, Some(metadata.clone()), None, None, None)?],
            )?;
            self.bind_window(&mut batch, id);
            let receipt = self.publish(batch).await?;
            incoming.entity.metadata = metadata;
            incoming.generations = receipt.items[0].1;
            Ok(incoming.clone())
        }
        .await;
        if outcome.is_err() && self.active_id().as_deref() != Some(id) {
            self.release(&incoming).await;
        }
        outcome
    }
    /// One pending operation keeps its payload/ID across retries. New live edits
    /// remain in `latest` and are compared against the acknowledged snapshot.
    pub async fn save_once(&self) -> Result<()> {
        if self.saving.replace(true) {
            return Err(StoreError::known(ErrorKind::Conflict, WorkspaceRefusal::WorkspaceSaveIsAlreadyInProgress));
        }
        struct Clear<'a>(&'a Cell<bool>);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _clear = Clear(&self.saving);
        let pending = {
            let mut s = self.state.borrow_mut();
            if let Some(pending) = &s.pending {
                Some(pending.clone())
            } else if let (Some(saved), Some(latest)) = (&s.saved, &s.latest) {
                if saved.entity == *latest && s.editing == s.saved_editing {
                    None
                } else {
                    let (content, layout) = match &latest.content {
                        HeadContent::Workspace { head, baseline } if saved.entity.content != latest.content => {
                            let mut edit = LayoutEdit { head: head.as_ref().clone(), unsaved: s.unsaved.clone() };
                            if saved.replaced {
                                if let HeadContent::Workspace { head: original, .. } = &saved.entity.content {
                                    edit.unsaved.entry(original.current.id.clone()).or_insert_with(|| original.current.clone());
                                }
                                (Some(ItemContent::Workspace { history: edit.into_history(), baseline: baseline.clone() }), None)
                            } else {
                                (None, Some(edit))
                            }
                        }
                        _ => (None, None),
                    };
                    let revisions = (content.is_some() || layout.is_some()).then(|| s.unsaved.keys().cloned().collect());
                    let mutations = if saved.entity == *latest { Vec::new() } else { vec![update(
                        saved,
                        (saved.entity.metadata != latest.metadata).then(|| latest.metadata.clone()),
                        content,
                        layout,
                        (saved.entity.working != latest.working).then(|| latest.working.clone()).flatten(),
                    )?] };
                    let mut batch = CommitBatch::prepare(self.owner.clone(), mutations)?;
                    let submitted_editing = self.attach_editing_patch(&s, &mut batch, false)?;
                    if batch.writes.is_empty() && submitted_editing.is_none() {
                        s.saved_editing = s.editing.clone();
                        None
                    } else {
                        let pending = PendingSave { batch, snapshot: latest.clone(), revisions, editing: submitted_editing };
                        s.pending = Some(pending.clone());
                        Some(pending)
                    }
                }
            } else {
                None
            }
        };
        let Some(pending) = pending else {
            return Ok(());
        };
        match self.publish(pending.batch.clone()).await {
            Ok(receipt) => {
                let mut s = self.state.borrow_mut();
                let s = &mut *s;
                if let Some(saved) = &mut s.saved
                    && saved.entity.id == pending.snapshot.id
                {
                    if !pending.batch.writes.is_empty() {
                        saved.entity = pending.snapshot;
                        if let Some((_, generations)) = receipt.items.first() { saved.generations = *generations; }
                        if let Some(revisions) = pending.revisions {
                            saved.replaced = false;
                            s.unsaved.retain(|id, _| !revisions.contains(id));
                            s.written.extend(revisions.iter().cloned());
                            s.acknowledged.extend(revisions);
                        }
                    }
                    if let Some(submitted) = pending.editing {
                        s.saved_editing = Some(submitted);
                        if let Some(generation) = receipt.editing_generation {
                            s.editing_generation = s.editing_generation.max(generation);
                        }
                    }
                    s.pending = None;
                    if s.error_operation.as_deref() == Some(&pending.batch.operation_id) {
                        s.error = None;
                        s.error_operation = None;
                    }
                }
                Ok(())
            }
            Err(error) if error.known == Some(WorkspaceRefusal::BrushesChangedInAnotherWindow) => {
                {
                    let mut state = self.state.borrow_mut();
                    state.pending = None;
                    if state.error_operation.as_deref() == Some(&pending.batch.operation_id) {
                        state.error = None;
                        state.error_operation = None;
                    }
                }
                if let Ok(mut cleanup) = CommitBatch::prepare(self.owner.clone(), Vec::new()) {
                    cleanup.abandon_operations.push(pending.batch.operation_id);
                    let _ = self.publish(cleanup).await;
                }
                let _ = self.reload_tools().await;
                Ok(())
            }
            Err(error) => {
                let mut state = self.state.borrow_mut();
                state.error = Some(error.clone());
                state.error_operation = Some(pending.batch.operation_id.clone());
                Err(error)
            }
        }
    }
    pub async fn flush(&self) -> Result<()> {
        while self.dirty() {
            self.save_once().await?;
        }
        Ok(())
    }
    pub async fn renew(&self) -> Result<()> {
        let saved = self
            .state
            .borrow()
            .saved
            .as_ref()
            .map(|s| (s.entity.id.clone(), s.claim.clone()));
        if let Some((id, Some(claim))) = saved {
            let result = self
                .execute(StoreRequest::Renew {
                    id: id.clone(),
                    owner: self.owner.clone(),
                    fence: claim.fence.to_string(),
                })
                .await;
            match result {
                Ok(StoreResponse::Claim(claim)) => {
                    if let Some(saved) = &mut self.state.borrow_mut().saved
                        && saved.entity.id == id
                    {
                        saved.claim = Some(claim);
                    }
                }
                Ok(_) => return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::UnexpectedOwnershipReply)),
                Err(error) => {
                    if self.active_id().as_deref() == Some(&id) {
                        self.set_error(error.clone());
                    }
                    return Err(error);
                }
            }
        }
        for (id, fence) in self.failed_claims() {
            if self.active_id().as_ref() != Some(&id) {
                let _ = self.execute(StoreRequest::Renew { id, owner: self.owner.clone(), fence: fence.to_string() }).await;
            }
        }
        Ok(())
    }
    pub fn current_claim(&self, id: &str) -> Option<Claim> { self.state.borrow().saved.as_ref().filter(|s| s.entity.id == id).and_then(|s| s.claim.clone()) }
    async fn claim_or_contended(&self, id: &str, now: u64, fallback_on_missing: bool) -> Result<std::result::Result<StoredEntity, Claim>> {
        match self.claim(id).await {
            Ok(incoming) => Ok(Ok(incoming)),
            Err(e) if e.kind == ErrorKind::OwnedElsewhere => match self.load(id).await?.claim.filter(|c| c.owner != self.owner && c.expires_at_ms > now) {
                Some(holder) => Ok(Err(holder)),
                None => self.claim(id).await.map(Ok),
            },
            Err(e) if e.kind == ErrorKind::NotFound && fallback_on_missing => self.select_available_workspace(id, now).await.map(Ok),
            Err(e) => Err(e),
        }
    }
    pub fn lease_valid(&self, now: u64) -> bool {
        self.state
            .borrow()
            .saved
            .as_ref()
            .and_then(|s| s.claim.as_ref())
            .is_some_and(|c| c.owner == self.owner && c.expires_at_ms > now)
    }

    fn clear_ownership_error(state: &mut State) {
        if state.error.as_ref().is_some_and(|e| matches!(e.kind, ErrorKind::Conflict | ErrorKind::OwnedElsewhere)) {
            state.error = None;
            state.error_operation = None;
        }
    }
    fn rebase_metadata(state: &mut State, incoming: StoredEntity) {
        if let Some(saved) = state.saved.as_mut() {
            saved.claim = incoming.claim.clone();
            saved.generations = incoming.generations;
            saved.entity.metadata = incoming.entity.metadata.clone();
        }
        if let Some(latest) = state.latest.as_mut() { latest.metadata = incoming.entity.metadata.clone(); }
        if let Some(item) = state.items.iter_mut().find(|item| item.id == incoming.entity.id) {
            (item.metadata, item.generations, item.claim) = (incoming.entity.metadata, incoming.generations, incoming.claim);
        }
        Self::clear_ownership_error(state);
    }

    pub async fn revalidate_owner(&self, now: u64) -> Result<Revalidated> {
        if self.lease_valid(now) {
            let before = self.error();
            match self.renew().await {
                Ok(()) => {
                    let mut state = self.state.borrow_mut();
                    if state.error_operation.is_none() && state.error == before
                        && state.error.as_ref().is_some_and(|e| matches!(e.kind, ErrorKind::Unavailable | ErrorKind::Conflict | ErrorKind::OwnedElsewhere))
                    { state.error = None; }
                    return Ok(Revalidated::Current);
                }
                Err(error) if error.known == Some(WorkspaceRefusal::ThisItemChangedInAnotherWindow) => {
                    let mut state = self.state.borrow_mut();
                    if let Some(saved) = state.saved.as_mut() { saved.claim = None; }
                    if state.error.as_ref() == Some(&error) && state.error_operation.is_none() { state.error = None; }
                }
                Err(error) => return Err(error),
            }
        }
        self.settle_editing_only_pending().await?;
        let pending = self.state.borrow().pending.clone();
        if let Some(pending) = pending {
            match self.execute(StoreRequest::Receipt { operation_id: pending.batch.operation_id.clone() }).await? {
                StoreResponse::Receipt(Some(_)) => self.save_once().await?,
                _ => return Err(StoreError::known(ErrorKind::Conflict, WorkspaceRefusal::OwnershipExpiredWhileASaveWasAwaitingConfirmation)),
            }
        }
        let saved = self.state.borrow().saved.clone()
            .ok_or_else(|| StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::NoWorkspaceIsActive))?;
        let incoming = match self.claim_or_contended(&saved.entity.id, now, !self.has_unsaved_workspace()).await {
            Ok(Ok(incoming)) => incoming,
            Ok(Err(holder)) => return Ok(Revalidated::Contended { workspace: saved.entity.id, holder }),
            Err(e) if e.kind == ErrorKind::NotFound => return Err(StoreError::known(ErrorKind::Conflict, WorkspaceRefusal::ThisWorkspaceChangedWhileTheWindowWasSuspended)),
            Err(e) => return Err(e),
        };
        if self.active_id().as_deref() != Some(&saved.entity.id) || self.saved_generations() != Some(saved.generations) {
            self.release(&incoming).await;
            return Ok(Revalidated::Current);
        }
        if incoming.entity.id == saved.entity.id && incoming.generations == saved.generations {
            let mut state = self.state.borrow_mut();
            state.saved.as_mut().unwrap().claim = incoming.claim;
            Self::clear_ownership_error(&mut state);
            return Ok(Revalidated::Current);
        }
        if incoming.entity.id == saved.entity.id
            && incoming.generations.layout == saved.generations.layout
            && incoming.generations.working == saved.generations.working
            && !self.has_workspace_delivery(&self.state.borrow(), &saved.entity.id)
        {
            Self::rebase_metadata(&mut self.state.borrow_mut(), incoming);
            return Ok(Revalidated::MetadataRebased);
        }
        if self.has_unsaved_workspace() {
            self.release(&incoming).await;
            return Err(StoreError::known(ErrorKind::Conflict, WorkspaceRefusal::ThisWorkspaceChangedWhileTheWindowWasSuspended));
        }
        Ok(Revalidated::Adopt { incoming: Box::new(incoming), expected_id: saved.entity.id, expected_generations: saved.generations })
    }
    pub(crate) async fn resolve_ignore(&self, now: u64, fallback_only: bool) -> Result<Revalidated> {
        let id = self.active_id().ok_or_else(|| StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::NoWorkspaceIsActive))?;
        self.settle_editing_only_pending().await?;
        let incoming = if fallback_only {
            self.select_available_workspace(&id, now).await?
        } else {
            match self.claim_or_contended(&id, now, true).await? {
                Ok(incoming) => incoming,
                Err(holder) => return Ok(Revalidated::Contended { workspace: id, holder }),
            }
        };
        let outcome: Result<()> = async {
            PreparedWorkspace::new(incoming.entity.capture()?).map_err(StoreError::workspace)?;
            let to_abandon = self.collect_workspace_abandon_ids(&id).await?;
            if !to_abandon.is_empty() {
                let mut batch = CommitBatch::prepare(self.owner.clone(), Vec::new())?;
                batch.abandon_operations = to_abandon;
                let submitted = self.attach_editing_patch(&self.state.borrow(), &mut batch, true)?;
                let receipt = self.publish_with_editing_repair(batch, false).await?;
                self.record_editing_receipt(submitted, &receipt);
            }
            {
                let mut state = self.state.borrow_mut();
                state.unsaved.clear();
                state.acknowledged.clear();
                state.written.clear();
                if let Some(saved) = state.saved.as_ref() { state.latest = Some(saved.entity.clone()); }
                Self::clear_ownership_error(&mut state);
            }
            self.refresh().await?;
            self.refresh_switcher().await
        }.await;
        if let Err(error) = outcome { self.release(&incoming).await; return Err(error); }
        Ok(Revalidated::Adopt { incoming: Box::new(incoming), expected_id: id, expected_generations: Generations::default() })
    }
    pub async fn create_workspace(&self, name: &str, now: u64) -> Result<StoredEntity> {
        validate_name(name.trim())?;
        let current = self
            .current()
            .ok_or_else(|| StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::NoWorkspaceIsActive))?;
        let layout = current.layout()?.clone();
        let working = current.working.clone().unwrap_or_default();
        self.flush().await?;
        self.create_and_bind(
            Entity::workspace(name, layer_ui::LayoutHistory::new(&layout), working, layout, now),
            NamePolicy::Exact,
        )
        .await
    }
    pub async fn rename(&self, id: &str, name: &str, description: &str, now: u64) -> Result<()> {
        self.flush().await?;
        let stored = self.claim(id).await?;
        let outcome: Result<()> = async {
            let mut metadata = stored.entity.metadata.clone();
            metadata.rename(name, description, now)?;
            let receipt = self
                .publish(CommitBatch::prepare(
                    self.owner.clone(),
                    vec![update(&stored, Some(metadata.clone()), None, None, None)?],
                )?)
                .await?;
            self.apply_metadata_receipt(id, metadata, &receipt);
            Ok(())
        }
        .await;
        if self.active_id().as_deref() != Some(id) {
            self.release(&stored).await;
        }
        outcome?;
        self.refresh().await
    }
    pub async fn close(&self) -> Result<()> {
        self.flush().await?;
        self.release_owner().await
    }

    /// Release only this owner's fenced claim. Teardown may use this after a
    /// failed save; it neither overwrites the saved copy nor discards recovery.
    pub async fn release_owner(&self) -> Result<()> {
        let saved = self.state.borrow().saved.clone();
        if let Some(saved) = saved {
            self.release_checked(&saved).await?;
            if let Some(current) = self.state.borrow_mut().saved.as_mut()
                && current.entity.id == saved.entity.id
                && current.claim == saved.claim
            {
                current.claim = None;
            }
        }
        for (id, fence) in self.failed_claims() {
            let _ = self.execute(StoreRequest::Release { id, owner: self.owner.clone(), fence: fence.to_string() }).await;
        }
        Ok(())
    }

    pub async fn complete_current(&self) -> Result<Entity> {
        let (id, metadata, working, edit, baseline) = {
            let state = self.state.borrow();
            match state.latest.clone() {
                Some(EntityHead { content: HeadContent::Workspace { head, baseline }, id, metadata, working }) => {
                    (id, metadata, working, LayoutEdit { head: *head, unsaved: state.unsaved.clone() }, baseline)
                }
                _ => return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::NoWorkspaceIsActive)),
            }
        };
        let history = match self.item(&id).await {
            Ok(Entity { content: ItemContent::Workspace { history, .. }, .. }) => {
                stored_workspace::applied_edit(&history, &edit).unwrap_or_else(|_| edit.into_history())
            }
            _ => edit.into_history(),
        };
        Ok(Entity { id, metadata, content: ItemContent::Workspace { history, baseline }, working })
    }
    pub async fn save_as_new(
        &self,
        capture: WorkspaceCapture,
        name: &str,
        now: u64,
    ) -> Result<StoredEntity> {
        self.observe(capture.clone(), now);
        let old_id = self.active_id();
        self.settle_editing_only_pending().await?;
        let to_abandon = match old_id.as_deref() {
            Some(id) => self.collect_workspace_abandon_ids(id).await?,
            None => Vec::new(),
        };
        let (history, baseline) = match self.complete_current().await {
            Ok(Entity { content: ItemContent::Workspace { history, baseline }, .. }) => (history, *baseline),
            _ => (capture.history.clone().into_history(), capture.history.layout().clone()),
        };
        let entity = Entity::workspace(name, history, capture.working, baseline, now);
        self.create_and_bind_with(entity, NamePolicy::Unique, to_abandon, true).await
    }
}
pub(crate) fn is_transient_storage_error(error: &StoreError) -> bool {
    matches!(error.kind, ErrorKind::Unavailable | ErrorKind::FailedWrite | ErrorKind::StorageFull)
        || (error.kind == ErrorKind::Conflict && error.known.is_none())
}

pub(crate) fn overlay_repaired_editing(
    remote: &layer_ui::EditingState,
    incoming_val: &serde_json::Value,
    fields: &[String],
) -> Result<Option<layer_ui::EditingState>> {
    let live_paths: Vec<String> = fields
        .iter()
        .filter(|path| !crate::store_rules::is_structural_editing_path(path))
        .filter(|path| !targets_dead_brush(path, &remote.tools))
        .cloned()
        .collect();
    if live_paths.is_empty() {
        return Ok(None);
    }
    let mut merged: layer_ui::EditingState = serde_json::from_value(
        crate::store_rules::overlay_editing(serde_json::to_value(remote)?, incoming_val, &live_paths)?,
    )?;
    merged.repair_dependent_choices();
    merged.validate().map_err(StoreError::workspace)?;
    Ok(Some(merged))
}

pub(crate) fn overlay_live_editing(
    baseline: &layer_ui::EditingState,
    current: &layer_ui::EditingState,
    remote: &layer_ui::EditingState,
) -> Result<layer_ui::EditingState> {
    let current_val = serde_json::to_value(current)?;
    let fields = crate::store_rules::changed_editing_paths(&serde_json::to_value(baseline)?, &current_val);
    Ok(overlay_repaired_editing(remote, &current_val, &fields)?.unwrap_or_else(|| remote.clone()))
}

fn targets_dead_brush(path: &str, tools: &layer_ui::ToolMemory) -> bool {
    let mut segments = path.split('/').skip(1);
    if segments.next() != Some("tools") {
        return false;
    }
    let Some(section) = segments.next() else { return false };
    if crate::store_rules::LEAF_BRUSH_SECTIONS.contains(&section)
        && let Some(id) = segments.next().and_then(|s| s.parse::<u32>().ok())
    {
        return tools.deleted.contains_key(&id) || !tools.exists(id);
    }
    false
}

fn update(
    stored: &StoredEntity,
    metadata: Option<Metadata>,
    content: Option<ItemContent>,
    layout: Option<LayoutEdit>,
    working: Option<WorkspaceWorkingState>,
) -> Result<Mutation> {
    Ok(Mutation::Update {
        id: stored.entity.id.clone(),
        generations: stored.generations,
        fence: stored
            .claim
            .as_ref()
            .ok_or_else(StoreError::conflict)?
            .fence,
        metadata,
        content,
        layout: layout.map(Box::new),
        working,
        name_policy: NamePolicy::Exact,
    })
}

#[cfg(all(test, feature = "native"))]
#[path = "manager_tests.rs"]
mod tests;

#[path = "manager_operations.rs"]
mod operations;

#[path = "manager_recovery.rs"]
mod recovery;
pub(crate) use recovery::InterruptedChange;

#[path = "manager_switcher.rs"]
mod switcher;
pub(crate) use switcher::{apply_switcher_order, readable_ids, validate_ids as validate_switcher_ids, with_created_pins};
