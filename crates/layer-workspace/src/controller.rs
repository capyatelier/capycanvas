//! Toolkit-independent manager interaction and lifecycle. Hosts schedule `tick`
//! on their editor owner and render `view`; storage futures never borrow a UI
//! session and preview replies are fenced by a selection/lifetime generation.
use crate::*;
#[cfg(feature = "native")]
#[path = "saved_data.rs"]
mod saved_data;
#[cfg(feature = "native")]
pub use saved_data::*;
use layer_render::CanvasRenderer;
use layer_ui::{
    CustomizationAction, DockLayout, HostRequestKind, LayoutChange, LayoutRead, LayoutRevision, Panel, PanelConfig, Platform,
    PreparedWorkspace, UiAction, UiChange, UiSession, WorkspaceAccess, WorkspaceAdmission, WorkspaceCommand, regions,
};
use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

type Result<T> = std::result::Result<T, StoreError>;
type WakeSlot = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;
/// Accepted editor changes that can alter the saved layout or working state.
pub const OBSERVED_REGIONS: u32 = regions::LAYOUT
    | regions::BRUSH
    | regions::DOCUMENT
    | regions::COMMANDS
    | regions::CUSTOMIZATION;
struct Signal {
    ready: AtomicBool,
    wake: WakeSlot,
}
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref()
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.ready.store(true, Ordering::Release);
        if let Ok(slot) = self.wake.lock()
            && let Some(wake) = slot.as_ref()
        {
            wake();
        }
    }
}
fn merge(into: &mut UiChange, change: UiChange) {
    *into = into.merged(change);
}
#[cfg(test)]
mod change_tests {
    use super::*;
    #[test]
    fn controller_merges_engine_and_presentation_demand() {
        let navigation = UiChange { revision: 3, regions: layer_ui::regions::CAMERA, canvas_wake: true, ..Default::default() };
        let presentation = UiChange { revision: 4, regions: layer_ui::regions::SETTINGS, presentation_wake: true, ..Default::default() };
        for (mut change, next) in [(navigation, presentation), (presentation, navigation)] {
            merge(&mut change, next);
            assert_eq!(change.revision, 4);
            assert_eq!(change.regions, layer_ui::regions::CAMERA | layer_ui::regions::SETTINGS);
            assert!(change.canvas_wake && change.presentation_wake && change.needs_present());
        }
    }
}
struct Task<T> {
    future: Pin<Box<dyn Future<Output = Result<T>>>>,
    signal: Arc<Signal>,
}
impl<T> Task<T> {
    fn new(wake: &WakeSlot, future: impl Future<Output = Result<T>> + 'static) -> Self {
        Self {
            future: Box::pin(future),
            signal: Arc::new(Signal {
                ready: AtomicBool::new(true),
                wake: wake.clone(),
            }),
        }
    }
    fn started(mut self) -> Self
    where
        T: 'static,
    {
        match self.poll() {
            Some(result) => {
                let ready = Self::new(&self.signal.wake, std::future::ready(result));
                ready.signal.wake_by_ref();
                ready
            }
            None => self,
        }
    }
    fn poll(&mut self) -> Option<Result<T>> {
        if !self.signal.ready.swap(false, Ordering::AcqRel) {
            return None;
        }
        match self
            .future
            .as_mut()
            .poll(&mut Context::from_waker(&Waker::from(self.signal.clone())))
        {
            Poll::Ready(r) => Some(r),
            Poll::Pending => None,
        }
    }
}
struct Install {
    config: PanelConfig,
    replace: Option<Panel>,
    group: Option<u32>,
    exact_name: bool,
}
enum Outcome {
    Adopt(Box<StoredEntity>, Vec<String>),
    Contended(String, Claim, bool),
    Editing(Option<Box<StoredEntity>>),
    BrushOpAccepted {
        receipt: Box<layer_ui::BrushLibraryReceipt>,
        tools: Option<(Box<layer_ui::ToolMemory>, layer_ui::ToolSlotMemory, u64)>,
        reload_failed: bool,
    },
    ToolsReloadRetried {
        tools: Option<(Box<layer_ui::ToolMemory>, layer_ui::ToolSlotMemory, u64)>,
        error: Option<StoreError>,
    },
    BrushOpRejected {
        error: StoreError,
        history_step: Option<u64>,
        tools: Option<(Box<layer_ui::ToolMemory>, layer_ui::ToolSlotMemory, u64)>,
    },
    Exported(Box<ExportedPackage>),
    Done,
    Deleted(String),
    Dismiss,
    Closed,
    Focus(FocusTarget),
    Install(Box<Install>),
    Show(ManagerPage, String, Vec<String>),
    History(Vec<LayoutVersion>),
    Restore(Box<DockLayout>, LayoutChange),
}
impl Outcome {
    fn adopt(entity: StoredEntity) -> Self {
        Self::Adopt(Box::new(entity), Vec::new())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Startup {
    Stored,
    SetAside,
    InMemory,
}
impl Startup {
    fn next(self, error: &StoreError) -> Option<Self> {
        match self {
            Self::Stored if error.kind == ErrorKind::DamagedStorage => Some(Self::SetAside),
            Self::Stored | Self::SetAside => Some(Self::InMemory),
            Self::InMemory => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum StartupNotice { Restored, Damaged, Newer, Unavailable }
impl StartupNotice {
    pub(crate) fn message(self) -> layer_ui::MessageId {
        use layer_ui::MessageId as M;
        match self {
            Self::Restored => M::WORKSPACE_STORAGE_RESTORED_NOTICE,
            Self::Damaged => M::WORKSPACE_STORAGE_DAMAGED_NOTICE,
            Self::Newer => M::WORKSPACE_STORAGE_NEWER_NOTICE,
            Self::Unavailable => M::WORKSPACE_STORAGE_UNAVAILABLE_NOTICE,
        }
    }
}
enum WorkspaceNoticeCopy {
    Startup(StartupNotice),
    SwitcherError(StoreError),
    BrushError(StoreError),
    ImportNotes(String),
}
impl WorkspaceNoticeCopy {
    fn text(&self, localization: &layer_ui::Localizer) -> String {
        match self {
            Self::SwitcherError(error) | Self::BrushError(error) => error.localized_message(localization),
            Self::Startup(notice) => localization.text(notice.message()).to_string(),
            Self::ImportNotes(text) => text.clone(),
        }
    }
}
struct WorkspaceNotice {
    id: u64,
    generation: u64,
    copy: WorkspaceNoticeCopy,
}
type Selection = (Option<StoredEntity>, Option<DockLayout>);
type EditingRefresh = (Box<layer_ui::EditingState>, Box<layer_ui::EditingState>, u64);
#[derive(Clone, Copy, PartialEq)]
enum RestoreScope { Desktop, Phone }
impl RestoreScope {
    fn phone(self) -> bool { self == Self::Phone }
}
fn is_workspace_conflict(error: &StoreError) -> bool {
    matches!(error.known, Some(WorkspaceRefusal::ThisWorkspaceChangedWhileTheWindowWasSuspended | WorkspaceRefusal::OwnershipExpiredWhileASaveWasAwaitingConfirmation))
}
struct ConflictDecision { id: u64, workspace: String, reason: WorkspaceRefusal }
struct Contended { workspace: String, holder: Claim, request: String, ignore: bool, expired: bool, holder_changed: Option<Task<()>> }
impl Contended { fn matches(&self, id: &str, owner: &Owner, fence: u64) -> bool { !self.expired && self.workspace == id && self.holder.owner == *owner && self.holder.fence == fence } }

pub struct WorkspaceController<S: WorkspaceStore + 'static> {
    localization: Arc<layer_ui::Localizer>,
    localization_generation: u64,
    pub manager: Rc<WorkspaceManager<S>>,
    pub view: WorkspaceView,
    wake: WakeSlot,
    task: Option<Task<Outcome>>,
    quiet: bool,
    preferences: Option<Task<Option<EditingRefresh>>>,
    refresh_editing: bool,
    refreshed_editing: Option<EditingRefresh>,
    preference_edit: Option<SwitcherEdit>,
    preference_edits: VecDeque<SwitcherEdit>,
    refresh_preferences: bool,
    incoming: Option<(StoredEntity, Option<(String, Generations)>)>,
    incoming_renew: Option<Task<StoredEntity>>,
    releases: Vec<Task<()>>,
    install: Option<Box<Install>>,
    queued: Option<(Option<String>, WorkspaceInput)>,
    brush_ops: VecDeque<Box<layer_ui::BrushLibraryOp>>,
    tools_reload_retry: bool,
    exported_package: Option<ExportedPackage>,
    terminating: bool,
    discard: bool,
    resume_key: Option<String>,
    renew: Option<Task<(Revalidated, Vec<manager::InterruptedChange>)>>,
    preview: Option<(u64, Task<Selection>)>,
    layout_read: Option<(String, LayoutRead, Task<Option<LayoutRevision>>)>,
    history: Vec<LayoutVersion>,
    interrupted: Vec<manager::InterruptedChange>,
    selection_generation: u64,
    generation: Option<u64>,
    last_renew: u64,
    last_edit: u64,
    last_observed: u64,
    preview_open: bool,
    transition: bool,
    suspended: bool,
    close_after_task: bool,
    binding_key: Option<String>,
    pending_binding: Option<layer_ui::ManagedWorkspace>,
    selected_elsewhere: bool,
    error: Option<StoreError>,
    switcher_error: Option<StoreError>,
    renew_error: Option<StoreError>,
    conflict: Option<ConflictDecision>,
    contended: Option<Contended>,
    deferred_ask: Option<OwnerSignal>,
    recent_releases: Vec<(String, Owner, u64)>,
    next_conflict_id: u64,
    details_source: Option<StoredEntity>,
    prompt_source: Option<Metadata>,
    prompt_scope: RestoreScope,
    next_prompt_id: u64,
    routed: UiChange,
    startup: Option<Startup>,
    startup_error: Option<StoreError>,
    notice: Option<WorkspaceNotice>,
    published_switcher: Vec<String>,
}
impl<S: WorkspaceStore + 'static> Drop for WorkspaceController<S> {
    fn drop(&mut self) { self.stop(); }
}
impl<S: WorkspaceStore + 'static> WorkspaceController<S> {
    pub fn new_localized(store: S, platform: Platform, now: u64, localization: Arc<layer_ui::Localizer>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::new_owned_localized(store, platform, Owner::fresh(), now, localization, wake)
    }
    pub fn localization(&self) -> &Arc<layer_ui::Localizer> {
        &self.localization
    }
    pub fn manager(&self) -> &WorkspaceManager<S> {
        &self.manager
    }
    pub fn set_localization(&mut self, localization: Arc<layer_ui::Localizer>) -> bool {
        if self.localization.language() == localization.language() {
            return false;
        }
        self.manager.set_localization(localization.clone());
        self.localization = localization;
        self.localization_generation = self.localization_generation.wrapping_add(1);
        let now = self.manager.clock.get();
        self.refresh_details(now);
        if let (Some(action), Some(previous)) = (&self.view.prompt_action, &self.view.prompt) {
            let refreshed = match action {
                ManagerAction::RecoverInterrupted => recover_prompt(&self.localization, self.interrupted_choices()),
                _ => self.manager.form_prompt_for_scope(action, self.prompt_source.as_ref(), self.prompt_scope.phone()),
            };
            if let Ok(mut prompt) = refreshed {
                prompt.name = previous.name.clone();
                prompt.description = previous.description.clone();
                prompt.selected = previous.selected.clone();
                self.view.prompt = Some(prompt);
            }
        }
        if let Some(error) = &self.error {
            self.view.error = Some(error.localized_message(&self.localization));
        }
        if let Some(error) = &self.switcher_error {
            self.view.switcher_error = Some(error.localized_message(&self.localization));
        }
        self.pending_binding = self.manager.binding();
        self.present(now);
        self.publish_flags();
        true
    }
    pub fn set_error(&mut self, error: StoreError) {
        self.view.error = Some(error.localized_message(&self.localization));
        self.error = Some(error);
        self.publish_flags();
    }
    fn clear_error(&mut self) {
        self.view.error = None;
        self.error = None;
    }
    fn set_switcher_error(&mut self, error: Option<StoreError>) {
        self.view.switcher_error = error.as_ref().map(|error| error.localized_message(&self.localization));
        self.switcher_error = error;
    }
    fn interrupted_choices(&self) -> Vec<(String, String)> {
        self.interrupted.iter().map(|change| (change.id.clone(), change.label(&self.localization))).collect()
    }
    fn refresh_details(&mut self, now: u64) {
        self.view.details = if self.view.page == Some(ManagerPage::ThisWorkspace) {
            self.view.selected.as_ref().and_then(|id| serde_json::from_str(id).ok())
                .and_then(|panel| self.manager.toolbar_details(panel, true).ok())
        } else {
            self.details_source.as_ref().map(|stored| {
                let mut details = self.manager.details(stored, true, now);
                details.preview = None;
                details
            })
        };
    }
    pub fn new_owned_localized(store: S, platform: Platform, owner: Owner, now: u64, localization: Arc<layer_ui::Localizer>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let mut manager = WorkspaceManager::new_localized(store, platform, localization.clone());
        manager.owner = owner;
        manager.clock.set(now);
        let mut c = Self {
            localization,
            localization_generation: 0,
            manager: Rc::new(manager),
            view: Default::default(),
            wake: Arc::new(Mutex::new(Some(wake))),
            task: None,
            quiet: false,
            preferences: None,
            refresh_editing: false,
            refreshed_editing: None,
            preference_edit: None,
            preference_edits: VecDeque::new(),
            refresh_preferences: false,
            incoming: None,
            incoming_renew: None,
            releases: Vec::new(),
            install: None,
            queued: None,
            brush_ops: VecDeque::new(),
            tools_reload_retry: false,
            exported_package: None,
            terminating: false,
            discard: false,
            resume_key: None,
            renew: None,
            preview: None,
            layout_read: None,
            history: Vec::new(),
            interrupted: Vec::new(),
            selection_generation: 0,
            generation: None,
            last_renew: now,
            last_edit: now,
            last_observed: 0,
            preview_open: false,
            transition: false,
            suspended: false,
            close_after_task: false,
            binding_key: None,
            pending_binding: None,
            selected_elsewhere: false,
            error: None,
            switcher_error: None,
            renew_error: None,
            conflict: None,
            contended: None, deferred_ask: None, recent_releases: Vec::new(),
            next_conflict_id: 0,
            details_source: None,
            prompt_source: None,
            prompt_scope: RestoreScope::Desktop,
            next_prompt_id: 0,
            routed: UiChange::default(),
            startup: None,
            startup_error: None,
            notice: None,
            published_switcher: Vec::new(),
        };
        c.view.owner = c.manager.owner.id.clone();
        let wake_slot = c.wake.clone();
        c.manager.store.watch_signals(&c.manager.owner, Arc::new(move || if let Ok(slot) = wake_slot.lock() && let Some(wake) = slot.as_ref() { wake(); }));
        c.initialize(now);
        c
    }
    /// Scene restoration identity: startup prefers the workspace bound to
    /// `key` over this window's binding, and every adoption rebinds it.
    pub fn with_resume_key(mut self, key: String, now: u64) -> Self {
        self.resume_key = Some(key);
        self.initialize(now);
        self
    }
    pub fn accepts_input(&self, now: u64) -> bool {
        let view = &self.view;
        !view.busy && !view.owner_lost && !view.closing && !view.closed && (!view.ready || self.manager.lease_valid(now))
    }
    pub fn admits(&self, input: &impl WorkspaceAdmission, now: u64) -> bool {
        input.admitted_while_workspace_busy() || self.accepts_input(now)
    }
    pub fn with_mobile_browser(self, mobile: bool) -> Self {
        self.manager.initial_workspace.set(layer_ui::WorkspacePreset::initial(self.manager.platform, mobile));
        self
    }
    /// After `stop` returns, no storage reply calls the wake callback.
    pub fn stop(&mut self) {
        if let Ok(mut slot) = self.wake.lock() {
            *slot = None;
        }
    }
    fn spawn<T: 'static>(&self, future: impl Future<Output = Result<T>> + 'static) -> Option<Task<T>> {
        Some(Task::new(&self.wake, future).started())
    }
    fn run(&mut self, future: impl Future<Output = Result<Outcome>> + 'static) {
        self.task = self.spawn(future);
        self.quiet = false;
    }
    /// Autosaves and releases keep editing available and are not shown as busy.
    fn run_quietly(&mut self, future: impl Future<Output = Result<Outcome>> + 'static) {
        self.task = self.spawn(future);
        self.quiet = true;
    }
    fn initialize(&mut self, now: u64) {
        self.start(Startup::Stored, now, false);
    }
    fn start(&mut self, stage: Startup, now: u64, start_now: bool) {
        self.startup = Some(stage);
        self.incoming = None;
        self.incoming_renew = None;
        let m = self.manager.clone();
        let keys: Vec<String> = self
            .resume_key
            .iter()
            .cloned()
            .chain([format!("window:{}", m.owner.id)])
            .collect();
        let future = async move {
            match stage {
                Startup::Stored => {}
                Startup::SetAside => m.set_aside_storage().await?,
                Startup::InMemory => m.use_memory(),
            }
            m.execute(StoreRequest::Reopen).await?;
            m.refresh().await?;
            let _ = m.replay_pending_ops(now).await;
            m.load_editing().await?;
            m.refresh_switcher().await?;
            let mut bound = Vec::new();
            for key in keys {
                if let StoreResponse::Binding(Some(id)) =
                    m.execute(StoreRequest::Binding { key }).await?
                {
                    bound.push(id);
                }
            }
            if bound.is_empty() {
                return Ok(Outcome::adopt(m.initialize(now).await?));
            }
            m.initialize_catalog(now).await?;
            let items = m.items();
            Ok(Outcome::adopt(
                match bound
                    .iter()
                    .find(|id| items.iter().any(|item| &item.id == *id))
                {
                    Some(id) => m.resume_startup(id, now).await?,
                    None => m.initialize(now).await?,
                },
            ))
        };
        if start_now {
            self.run(future);
        } else {
            self.task = Some(Task::new(&self.wake, future));
            self.quiet = false;
        }
    }
    /// Returns false once startup has finished, is closing, or has no next stage.
    fn restart(&mut self, error: StoreError, now: u64) -> bool {
        let Some(next) = self
            .startup
            .and_then(|stage| stage.next(&error))
            .filter(|_| !self.terminating)
        else {
            return false;
        };
        self.startup_error = Some(error);
        self.start(next, now, true);
        true
    }
    fn startup_notice(&self) -> Option<StartupNotice> {
        Some(match self.startup? {
            Startup::Stored => return None,
            Startup::SetAside if self.manager.restored_copy() => StartupNotice::Restored,
            Startup::SetAside => StartupNotice::Damaged,
            Startup::InMemory if self.startup_error.as_ref().is_some_and(|error| error.kind == ErrorKind::UnsupportedSchema) => StartupNotice::Newer,
            Startup::InMemory => StartupNotice::Unavailable,
        })
    }
    fn notify<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, copy: WorkspaceNoticeCopy) {
        session.notify_window(copy.text(&self.localization));
        self.notice = Some(WorkspaceNotice { id: session.last_notice_id(), generation: self.localization_generation, copy });
    }
    fn refresh_notice<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>) {
        if let Some(notice) = &mut self.notice
            && notice.generation != self.localization_generation
        {
            if session.update_notice_text(notice.id, notice.copy.text(&self.localization)) {
                notice.generation = self.localization_generation;
            } else {
                self.notice = None;
            }
        }
    }
    pub fn observe<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, now: u64) {
        self.observe_state(session, now, false);
    }
    fn set_access<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, access: WorkspaceAccess, now: u64) -> UiChange {
        let had_queued = access == WorkspaceAccess::Writable && session.has_queued_brush_input();
        let mut change = session.set_workspace_access(access);
        if had_queued {
            self.route_requests(session, now);
            merge(&mut change, std::mem::take(&mut self.routed));
            self.observe_state(session, now, true);
        }
        change
    }
    fn observe_state<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, now: u64, allow_closing: bool) {
        if !self.view.ready || self.transition || self.discard || (self.suspended && !(allow_closing && self.terminating)) {
            return;
        }
        self.manager.observe_editing(session.editing_state());
        if let Some(generation) = session.workspace_layout_generation() {
            let layout_changed = self.generation != Some(generation);
            let working = session.workspace_working_state();
            let working_changed = self.manager.current().and_then(|e| e.working) != Some(working.clone());
            if layout_changed {
                if let Ok(capture) = session.capture_workspace() {
                    self.manager.observe(capture, now);
                    self.generation = Some(generation);
                }
            } else {
                self.manager.observe_working(working);
            }
            self.last_edit = now;
            if (layout_changed || working_changed) && let Some(conflict) = self.conflict.as_mut() {
                self.next_conflict_id = self.next_conflict_id.wrapping_add(1).max(1);
                conflict.id = self.next_conflict_id;
            }
        }
        self.read_layout(session);
    }
    fn reject_queued_brush_ops<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>) -> UiChange {
        let mut change = UiChange::default();
        while let Some(cmd) = self.brush_ops.pop_front() {
            merge(&mut change, session.finish_rejected_brush_op(cmd.history_step_id()));
        }
        change
    }
    fn read_layout<R: CanvasRenderer>(&mut self, session: &UiSession<R>) {
        let (Some(read), Some(id)) = (session.workspace_layout_read(), self.manager.active_id()) else { return };
        if self.layout_read.as_ref().is_some_and(|(workspace, reading, _)| *workspace == id && reading == read) {
            return;
        }
        let m = self.manager.clone();
        let (workspace, revision) = (id.clone(), read.revision.clone());
        self.layout_read = self
            .spawn(async move {
                match m.layout_revision(&workspace, &revision).await {
                    Ok(revision) => Ok(Some(revision)),
                    Err(error) if error.kind == ErrorKind::InvalidData => Ok(None),
                    Err(error) => Err(error),
                }
            })
            .map(|task| (id, read.clone(), task));
    }
    /// Observe the regions of accepted host changes, ignoring camera-only motion.
    pub fn observe_regions<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        changed: u32,
        now: u64,
    ) {
        if changed & OBSERVED_REGIONS != 0 {
            self.observe(session, now);
        }
    }
    fn capture<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, now: u64) -> Result<()> {
        let capture = session.capture_workspace().map_err(StoreError::invalid)?;
        self.manager.observe(capture, now);
        self.manager.observe_editing(session.editing_state());
        self.generation = session.workspace_layout_generation();
        self.last_edit = now;
        Ok(())
    }
    fn adopt_editing<R: CanvasRenderer>(&self, session: &mut UiSession<R>, editing: layer_ui::EditingState) -> Result<UiChange> {
        let adopted = session.adopted_editing(editing).map_err(StoreError::invalid)?;
        let change = session.restore_editing(adopted.clone()).map_err(StoreError::invalid)?;
        self.manager.adopt_editing(adopted);
        Ok(change)
    }
    fn stop_preview<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>) -> UiChange {
        self.hold_preview();
        session.cancel_workspace_layout_preview()
    }
    fn hold_preview(&mut self) {
        self.selection_generation = self.selection_generation.wrapping_add(1);
        self.preview = None;
        self.preview_open = false;
    }
    fn end_transition<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>) -> UiChange {
        self.transition = false;
        let refused = session.refuse_phone_workspace_switch();
        session.end_workspace_transition();
        refused
    }
    fn apply_pending_binding<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, change: &mut UiChange) {
        if self.pending_binding.is_some() && session.require_workspace_idle().is_ok() {
            let binding = self.pending_binding.take().unwrap();
            if let Ok(key) = serde_json::to_string(&binding)
                && self.binding_key.as_ref() != Some(&key)
            {
                match session.configure_workspace_manager(binding) {
                    Ok(c) => {
                        self.binding_key = Some(key);
                        merge(change, c);
                    }
                    Err(e) => {
                        self.error = None;
                        self.view.error = Some(e);
                    }
                }
            }
        }
    }
    fn start_transition<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>) -> Result<()> {
        if !self.transition {
            session
                .begin_workspace_transition()
                .map_err(StoreError::invalid)?;
            self.transition = true;
        }
        Ok(())
    }
    fn close_prompt(&mut self) {
        self.view.prompt = None;
        self.view.prompt_action = None;
        self.view.prompt_id = 0;
        self.prompt_source = None;
        self.prompt_scope = RestoreScope::Desktop;
    }
    fn renaming_workspace(&self) -> bool {
        matches!(self.view.prompt_action, Some(ManagerAction::Rename(_)))
            && self.workspace_metadata_prompt()
    }
    fn workspace_metadata_prompt(&self) -> bool {
        matches!(self.view.prompt_action, Some(ManagerAction::Rename(_) | ManagerAction::Delete(_)))
            && self.prompt_source.as_ref().is_some_and(|source| source.kind == ItemKind::Workspace)
    }
    fn metadata_submit_preserves_preview(&self) -> bool {
        self.renaming_workspace() || (self.workspace_metadata_prompt()
            && matches!(&self.view.prompt_action, Some(ManagerAction::Delete(id))
                if self.view.selected.as_ref() != Some(id) && self.manager.active_id().as_ref() != Some(id)))
    }
    fn dismiss<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>) -> UiChange {
        let mut change = self.stop_preview(session);
        self.close_prompt();
        self.view.page = None;
        self.view.details = None;
        self.details_source = None;
        self.view.selected = None;
        self.view.query.clear();
        self.view.details_requested=false;
        if self.task.is_none() && self.incoming.is_none() && self.install.is_none() {
            merge(&mut change, self.end_transition(session));
        }
        change
    }
    fn focus_target(&self, id: &str, now: u64) -> Option<FocusTarget> {
        self.manager
            .items()
            .into_iter()
            .find(|i| i.id == id)
            .and_then(|i| i.claim)
            .filter(|c| c.owner != self.manager.owner && c.expires_at_ms > now)
            .map(|c| FocusTarget {
                id: id.into(),
                owner: c.owner.id,
            })
    }
    fn present(&mut self, now: u64) {
        let m = self.manager.clone();
        self.view.id = m.active_id();
        self.view.name = m.active_name().unwrap_or_default();
        self.view.order = m.workspace_ids();
        for edit in self.preference_edit.iter().chain(&self.preference_edits) {
            let _ = apply_switcher_order(edit, &mut self.view.order);
        }
        let items = m.items();
        let active = self.view.id.clone();
        let switcher_rows = |ids: Vec<String>| {
            ids.into_iter()
                .filter_map(|id| {
                    let item = items.iter().find(|item| item.id == id)?;
                    Some(WorkspaceRow {
                        current: active.as_ref() == Some(&id),
                        title: m.summary_display_name(item),
                        subtitle: String::new(),
                        actions: Vec::new(),
                        options: Vec::new(),
                        pin: None,
                        id,
                    })
                })
                .collect()
        };
        self.view.switcher = switcher_rows(m.switcher_ids_in(&self.view.order));
        self.view.switcher_display = switcher_rows(m.switcher_display_ids_in(&self.view.order));
        self.view.present_switcher_menus(&self.localization, switcher_rows(self.view.order.clone()));
        self.view.copy = layer_ui::ManagerCopy::new(&self.localization);
        let page = self.view.page;
        self.view.dialog=page.map(ManagerPage::dialog);
        let (title, intro) = match page {
            Some(ManagerPage::History) => (message(&self.localization, layer_ui::MessageId::WORKSPACE_HISTORY_TITLE, &[("name", self.view.name.clone())]), String::new()),
            Some(ManagerPage::ThisWorkspace) => (
                self.localization.text(layer_ui::MessageId::WORKSPACE_MANAGE_TOOLBARS).to_string(),
                self.localization.text(layer_ui::MessageId::WORKSPACE_TOOLBARS_INTRO).to_string(),
            ),
            Some(ManagerPage::ToolbarLibrary) => (
                self.localization.text(layer_ui::MessageId::WORKSPACE_MANAGE_TOOLBARS).to_string(),
                self.localization.text(layer_ui::MessageId::WORKSPACE_LIBRARY_INTRO).to_string(),
            ),
            _ => (
                self.localization.text(layer_ui::MessageId::WORKSPACE_WORKSPACES).to_string(),
                String::new(),
            ),
        };
        self.view.title = title;
        self.view.intro = intro;
        let current = m.current();
        let head = current.as_ref().and_then(|e| match &e.content {
            HeadContent::Workspace { head, .. } => Some(head),
            HeadContent::Toolbar { .. } => None,
        });
        self.view.rows = match page {
            None => Vec::new(),
            Some(ManagerPage::History) => self
                .history
                .iter()
                .map(|r| {
                    let current = head.is_some_and(|head| r.id == head.current.id);
                    WorkspaceRow {
                        subtitle: if current {
                            message(&self.localization, layer_ui::MessageId::WORKSPACE_HISTORY_CURRENT, &[("date", layer_core::dates::date(r.timestamp_ms))])
                        } else {
                            layer_core::dates::date(r.timestamp_ms)
                        },
                        current,
                        id: r.id.clone(),
                        title: r.description.display(&self.localization),
                        actions: Vec::new(),
                        options: Vec::new(),
                        pin: None,
                    }
                })
                .collect(),
            Some(ManagerPage::ThisWorkspace) => m
                .rows(ManagerPage::ThisWorkspace, &self.view.query, now)
                .into_iter()
                .map(|r| {
                    let actions = serde_json::from_str::<Panel>(&r.id)
                        .ok()
                        .zip(head)
                        .map(|(panel, head)| {
                            toolbar_actions(
                                &self.localization,
                                panel,
                                head.layout().panel_group(panel).is_some(),
                                true,
                            )
                        })
                        .unwrap_or_default();
                    WorkspaceRow {
                        actions,
                        ..r
                    }
                })
                .collect(),
            Some(page) => m
                .rows(page, &self.view.query, now)
                .into_iter()
                .map(|r| WorkspaceRow {
                    actions: items
                        .iter()
                        .find(|i| i.id == r.id)
                        .map(|i| m.summary_actions(i, true, now))
                        .unwrap_or_default(),
                    current: active.as_ref() == Some(&r.id),
                    ..r
                })
                .collect(),
        };
        let pins = self.requested_pin_ids();
        self.view.present_manager_rows(&self.localization, &pins);
        let selected = self
            .view
            .selected
            .clone()
            .filter(|id| self.view.rows.iter().any(|r| &r.id == id));
        self.selected_elsewhere = page == Some(ManagerPage::Workspaces)
            && selected
                .as_ref()
                .is_some_and(|id| self.focus_target(id, now).is_some());
        let idle = self.preview.is_none();
        match page {
            Some(ManagerPage::Workspaces | ManagerPage::History) => {
                let current = if page == Some(ManagerPage::History) {
                    head.map(|head| head.current.id.clone())
                } else {
                    active
                };
                self.view.primary = if page == Some(ManagerPage::History) {
                    self.localization.text(layer_ui::MessageId::WORKSPACE_RESTORE_VERSION).to_string()
                } else if self.selected_elsewhere {
                    ManagerAction::SwitchToWindow(String::new()).label(&self.localization)
                } else {
                    self.localization.text(layer_ui::MessageId::WORKSPACE_SWITCH_WORKSPACE).to_string()
                };
                self.view.enabled = idle && selected.is_some_and(|id| current != Some(id));
            }
            Some(_) => {
                let primary = self
                    .view
                    .details
                    .as_ref()
                    .and_then(|d| d.actions.iter().find(|a| a.primary));
                self.view.primary = primary.map(|a| a.label.clone()).unwrap_or_default();
                self.view.enabled =
                    idle && selected.is_some() && primary.is_some_and(|a| a.enabled);
            }
            None => {
                self.view.primary.clear();
                self.view.enabled = false;
            }
        }
    }
    fn offered(&self, action: &ManagerAction) -> bool {
        self.view
            .rows
            .iter()
            .flat_map(|r| &r.actions)
            .chain(self.view.details.iter().flat_map(|d| &d.actions))
            .any(|b| b.enabled && &b.action == action)
    }
    fn select<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        id: Option<String>,
        _now: u64,
    ) -> Result<UiChange> {
        let change = self.stop_preview(session);
        self.view.selected = id.clone();
        self.view.details = None;
        self.details_source = None;
        self.view.enabled = false;
        let (Some(id), Some(page)) = (id, self.view.page) else {
            return Ok(change);
        };
        if page == ManagerPage::ThisWorkspace {
            let panel = serde_json::from_str(&id)
                .map_err(|error| {
                    eprintln!("Invalid toolbar identity: {error}");
                    let mut reason = StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::InvalidToolbarIdentity); reason.message = error.to_string(); reason
                })?;
            self.view.details = Some(self.manager.toolbar_details(panel, true)?);
            return Ok(change);
        }
        if page != ManagerPage::ToolbarLibrary && session.phone_layout().is_none() {
            session.begin_workspace_layout_preview().map_err(StoreError::invalid)?;
            self.preview_open = true;
        }
        let m = self.manager.clone();
        self.preview = self
            .spawn(async move {
                if page == ManagerPage::History {
                    let active = m.active_id().ok_or_else(|| StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::OpenAWorkspace))?;
                    return Ok((None, Some(m.layout_revision(&active, &id).await?.layout)));
                }
                let stored = match m.current_record().filter(|s| s.entity.id == id) {
                    Some(stored) => stored,
                    None => m.load(&id).await?,
                };
                let layout = match &stored.entity.content {
                    HeadContent::Workspace { head, .. } => Some(head.layout().clone()),
                    HeadContent::Toolbar { .. } => None,
                };
                Ok((Some(stored), layout))
            })
            .map(|task| (self.selection_generation, task));
        Ok(change)
    }
    pub fn input<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        input: WorkspaceInput,
        now: u64,
    ) -> Result<UiChange> {
        self.input_for_workspace(session, None, input, now)
    }
    fn input_for_workspace<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        target_workspace: Option<String>,
        input: WorkspaceInput,
        now: u64,
    ) -> Result<UiChange> {
        let mut change = self.apply_input(session, target_workspace, input, now)?;
        merge(&mut change, session.set_workspace_attention(self.view.needs_attention()));
        Ok(change)
    }
    fn input_is_stale(&self, input: &WorkspaceInput) -> bool {
        match input {
            WorkspaceInput::Submit { prompt, .. } => {
                self.view.prompt.is_none()
                    || self.view.prompt_id != *prompt
                    || (!self.quiet && self.task.is_some())
            }
            WorkspaceInput::Choose { prompt, .. } | WorkspaceInput::Cancel { prompt } => {
                self.view.prompt.is_none() || self.view.prompt_id != *prompt
            }
            WorkspaceInput::Confirm { workspace, page, id } => {
                self.view.id.as_deref() != Some(workspace.as_str())
                    || self.view.page != Some(*page)
                    || self.view.selected.as_deref() != Some(id.as_str())
            }
            WorkspaceInput::Action { workspace, action } => {
                self.view.id.as_deref() != Some(workspace.as_str())
                    || self.view.page.is_none()
                    || !self.offered(action)
            }
            WorkspaceInput::IgnoreConflict { workspace, conflict } => {
                self.conflict.as_ref().is_none_or(|c| c.workspace != *workspace || c.id != *conflict)
                    || self.manager.active_id().as_deref() != Some(workspace.as_str())
            }
            _ => false,
        }
    }
    fn apply_input<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        target_workspace: Option<String>,
        input: WorkspaceInput,
        now: u64,
    ) -> Result<UiChange> {
        if target_workspace.as_deref().is_some_and(|workspace| self.manager.active_id().as_deref() != Some(workspace))
            || self.input_is_stale(&input)
        {
            return Ok(UiChange::default());
        }
        if self.renaming_workspace() && self.task.is_none()
            && matches!(input, WorkspaceInput::Open { .. } | WorkspaceInput::Form { .. }
                | WorkspaceInput::Action { .. } | WorkspaceInput::Switch { .. }
                | WorkspaceInput::Confirm { .. } | WorkspaceInput::Import { .. })
        {
            return Ok(if matches!(input, WorkspaceInput::Switch { .. }) {
                session.refuse_phone_workspace_switch()
            } else {
                UiChange::default()
            });
        }
        if matches!(input, WorkspaceInput::Submit { .. })
            && self.manager.has_failed_operation()
            && (self.manager.has_failed_resolution()
                || self
                    .view
                    .prompt_action
                    .as_ref()
                    .is_some_and(|action| *action != ManagerAction::SaveAsNew))
        {
            return self.apply_input(session, None, WorkspaceInput::Retry, now);
        }
        if !matches!(
            input,
            WorkspaceInput::Resume
                | WorkspaceInput::Focus
                | WorkspaceInput::RefreshSwitcher
                | WorkspaceInput::EditSwitcher { .. }
                | WorkspaceInput::Search { .. }
                | WorkspaceInput::OpenDetails | WorkspaceInput::PageList | WorkspaceInput::Choose { .. }
                | WorkspaceInput::FocusFailed { .. }
        ) && (self.view.ready || !matches!(input, WorkspaceInput::Close))
        {
            self.clear_error();
            if matches!(input, WorkspaceInput::Cancel { .. } | WorkspaceInput::Dismiss) {
                let error = self.conflict.as_ref()
                    .filter(|_| !self.manager.has_failed_resolution())
                    .map(|c| StoreError::known(ErrorKind::Conflict, c.reason))
                    .or_else(|| self.manager.error())
                    .or_else(|| self.conflict.as_ref().map(|c| StoreError::known(ErrorKind::Conflict, c.reason)));
                if let Some(error) = error { self.set_error(error); }
            }
        }
        self.view.focus_window = None;
        let mut change = UiChange::default();
        match input {
            WorkspaceInput::EditSwitcher { edit } => {
                if !self.view.ready || self.terminating {
                    return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::OpenAWorkspaceBeforeEditingItsSwitcher));
                }
                self.set_switcher_error(None);
                let edit = match edit {
                    SwitcherEdit::Toggle { id } => SwitcherEdit::Show { visible: !self.requested_pin_ids().contains(&id), id },
                    edit => edit,
                };
                self.preference_edits.push_back(edit);
            }
            WorkspaceInput::RefreshSwitcher => self.refresh_preferences = true,
            WorkspaceInput::Focus => { self.refresh_preferences = true; self.refresh_editing = true; },
            WorkspaceInput::FocusFailed { error } => {
                self.error = None;
                self.view.error = Some(error);
            },
            WorkspaceInput::OpenDetails => { self.view.details_requested=self.view.page.is_some_and(ManagerPage::toolbar); }
            WorkspaceInput::PageList => { self.view.details_requested=false; }
            WorkspaceInput::Choose { choice, .. } => {
                if let Some(prompt) = self.view.prompt.as_mut().filter(|prompt| prompt.choices.iter().any(|c| c.id == choice)) {
                    prompt.selected = Some(choice);
                }
            }
            WorkspaceInput::Search { query } => {
                if self.view.page.is_some() && self.view.prompt.is_none() {
                    self.view.query = query;
                    self.present(now);
                    if self
                        .view
                        .selected
                        .as_ref()
                        .is_some_and(|id| !self.view.rows.iter().any(|row| &row.id == id))
                    {
                        change = self.select(session, None, now)?;
                    }
                }
            }
            WorkspaceInput::Cancel { .. } | WorkspaceInput::Dismiss => {
                let queued_switch = matches!(self.queued.take(), Some((_, WorkspaceInput::Switch { .. })));
                if matches!(input, WorkspaceInput::Dismiss) {
                    change = self.dismiss(session);
                } else {
                    let keep_preview = self.workspace_metadata_prompt();
                    if !keep_preview { change = self.stop_preview(session); }
                    self.close_prompt();
                    if self.view.page.is_none() && self.task.is_none() {
                        merge(&mut change, self.end_transition(session));
                    } else if !keep_preview && self.view.page.is_some() && self.task.is_none() {
                        merge(
                            &mut change,
                            self.select(session, self.view.selected.clone(), now)?,
                        );
                    }
                }
                if queued_switch {
                    merge(&mut change, session.refuse_phone_workspace_switch());
                }
            }
            WorkspaceInput::Suspend | WorkspaceInput::Close | WorkspaceInput::Detach => {
                if self.view.closed {
                    return Ok(change);
                }
                self.terminating |= !matches!(input, WorkspaceInput::Suspend);
                self.discard |= matches!(input, WorkspaceInput::Detach);
                let queued_switch = matches!(self.queued.take(), Some((_, WorkspaceInput::Switch { .. })));
                self.observe(session, now);
                change = self.dismiss(session);
                if queued_switch {
                    merge(&mut change, session.refuse_phone_workspace_switch());
                }
                if self.discard {
                    merge(&mut change, self.reject_queued_brush_ops(session));
                }
                if self.contended.take().is_some() { self.view.owner_lost = true; }
                self.suspended = true;
                let access = if !matches!(input, WorkspaceInput::Suspend) { WorkspaceAccess::Closed }
                    else if self.conflict.is_some() { WorkspaceAccess::OwnerLost } else { WorkspaceAccess::Checking };
                merge(&mut change, session.set_workspace_access(access));
                self.close_after_task = true;
            }
            WorkspaceInput::Resume => {
                if self.terminating && self.task.is_some() {
                    return Ok(change);
                }
                if self.terminating {
                    self.terminating = false;
                    self.view.closed = false;
                    self.discard = false;
                    merge(&mut change, session.reset_document_close());
                }
                self.suspended = false;
                self.close_after_task = false;
                self.contended = None;
                self.refresh_preferences = true;
                self.refresh_editing = true;
                if let Some(conflict) = &self.conflict {
                    self.view.owner_lost = true;
                    if self.view.error.is_none() { self.set_error(StoreError::known(ErrorKind::Conflict, conflict.reason)); }
                    merge(&mut change, session.set_workspace_access(WorkspaceAccess::OwnerLost));
                } else {
                    if self.view.error.is_none() { self.view.owner_lost = false; }
                    merge(&mut change, session.set_workspace_access(WorkspaceAccess::Checking));
                    self.last_renew = 0;
                }
            }
            WorkspaceInput::DiscardClose => {
                if !self.terminating || self.view.closed {
                    return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::CloseTheWindowFirst));
                }
                self.discard = true;
                merge(&mut change, self.reject_queued_brush_ops(session));
                self.close_after_task = true;
            }
            WorkspaceInput::Select { id } => {
                if self.renaming_workspace() && self.task.is_some() {
                    self.queued = Some((None, WorkspaceInput::Select { id }));
                } else if self.view.page.is_some() && self.view.prompt.is_none() {
                    change = self.select(session, id, now)?;
                }
            }
            input => {
                if matches!(input, WorkspaceInput::Retry)
                    && self.incoming.is_some()
                    && self.task.is_none()
                {
                    self.clear_error();
                    return Ok(change);
                }
                if self.task.is_some() || self.incoming.is_some() || self.install.is_some() {
                    if matches!(
                        input,
                        WorkspaceInput::Open { .. }
                            | WorkspaceInput::Form { .. }
                            | WorkspaceInput::Action { .. }
                            | WorkspaceInput::Switch { .. }
                            | WorkspaceInput::Confirm { .. }
                            | WorkspaceInput::Import { .. }
                            | WorkspaceInput::Export { .. }
                            | WorkspaceInput::Retry
                            | WorkspaceInput::IgnoreConflict { .. }
                    ) || (self.quiet && matches!(input, WorkspaceInput::Submit { .. })) {
                        self.queued = Some((target_workspace, input));
                        self.view.busy = true;
                        return Ok(change);
                    }
                    return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::WaitForTheCurrentWorkspaceOperationToFinish));
                }
                self.observe(session, now);
                if matches!(input, WorkspaceInput::IgnoreConflict { .. }) && self.input_is_stale(&input) {
                    if let Some(c) = &self.conflict { self.set_error(StoreError::known(ErrorKind::Conflict, c.reason)); }
                    self.present(now);
                    self.publish_flags();
                    return Ok(change);
                }
                change = match input {
                    WorkspaceInput::Open { page } => self.open(session, page)?,
                    WorkspaceInput::Form { action } => self.form(session, action)?,
                    WorkspaceInput::Action { action, .. } => self.act(session, action, now)?,
                    WorkspaceInput::Submit {
                        name,
                        description,
                        choice,
                        ..
                    } => self.submit(session, name, description, choice, now)?,
                    WorkspaceInput::Switch { id } => self.switch(session, id, now)?,
                    WorkspaceInput::Confirm { workspace, page, id } => self.confirm(session, workspace, page, id, now)?,
                    WorkspaceInput::Retry => self.retry(session, now)?,
                    WorkspaceInput::IgnoreConflict { .. } => self.ignore_conflict(session, now, false)?,
                    WorkspaceInput::Import { path, kind } => {
                        self.import_payload(session, ImportPayload::Path(path), kind, now)?
                    }
                    WorkspaceInput::Export { id } => self.export(session, id)?,
                    _ => unreachable!(),
                };
            }
        }
        self.present(now);
        self.publish_flags();
        Ok(change)
    }
    fn requested_pin_ids(&self) -> Vec<String> {
        let mut pins = self.manager.switcher_ids();
        for edit in self.preference_edit.iter().chain(&self.preference_edits) {
            if let SwitcherEdit::Show { id, visible } = edit {
                if *visible {
                    if !pins.contains(id) { pins.push(id.clone()); }
                } else {
                    pins.retain(|pinned| pinned != id);
                }
            }
        }
        pins
    }
    fn status_error_actions(&self) -> Vec<ManagerButton> {
        let Some(error) = self.error.as_ref().filter(|_| self.view.error.is_some()) else { return Vec::new(); };
        let retryable = manager::is_transient_storage_error(error)
            && (self.manager.has_failed_operation() || self.manager.dirty() || !self.view.ready || self.renew_error.as_ref() == Some(error));
        if retryable {
            vec![ManagerButton::new(&self.localization, ManagerAction::RetryStorage, true, true)]
        } else if self.conflict.is_some() {
            vec![
                ManagerButton::new(&self.localization, ManagerAction::SaveAsNew, true, false),
                ManagerButton::new(&self.localization, ManagerAction::IgnoreConflict, true, true),
            ]
        } else if self.view.owner_lost {
            vec![ManagerButton::new(&self.localization, ManagerAction::SaveAsNew, true, false)]
        } else {
            Vec::new()
        }
    }
    fn release_claim(&mut self, claimed: StoredEntity) {
        let m = self.manager.clone();
        if let Some(task) = self.spawn(async move { m.release(&claimed).await; Ok(()) }) { self.releases.push(task); }
    }
    fn enter_conflict<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, error: StoreError) -> UiChange {
        let reason = error.known.unwrap_or(WorkspaceRefusal::ThisWorkspaceChangedWhileTheWindowWasSuspended);
        if let Some(workspace) = self.manager.active_id() {
            if let Some(c) = self.conflict.as_mut().filter(|c| c.workspace == workspace) { c.reason = reason; } else {
                self.next_conflict_id = self.next_conflict_id.wrapping_add(1).max(1);
                self.conflict = Some(ConflictDecision { id: self.next_conflict_id, workspace, reason });
            }
        }
        self.view.owner_lost = true;
        self.renew_error = None;
        self.set_error(StoreError::known(ErrorKind::Conflict, reason));
        session.set_workspace_access(WorkspaceAccess::OwnerLost)
    }
    fn lose_ownership<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, error: StoreError) -> UiChange {
        self.view.owner_lost = true; self.renew_error = Some(error.clone()); self.set_error(error);
        session.set_workspace_access(WorkspaceAccess::OwnerLost)
    }
    fn fail_error<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, error: StoreError) -> UiChange {
        if error.kind == ErrorKind::OwnedElsewhere { self.lose_ownership(session, error) } else { self.set_error(error); UiChange::default() }
    }
    fn retry_contended<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, ignore: bool, now: u64) {
        if ignore { if let Err(e) = self.ignore_conflict(session, now, false) { self.set_error(e); } } else { self.last_renew = 0; }
    }
    fn send_keeping(&self, id: String, owner: Owner, fence: u64, request: String) {
        if self.manager.current_claim(&id).is_some_and(|c| c.owner == owner && c.fence == fence) { self.manager.store.send_signal(&self.manager.owner, OwnerSignal::Keeping { id, owner, fence, request }); }
    }
    fn enter_contended<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, workspace: String, holder: Claim, ignore: bool, now: u64) -> UiChange {
        if self.suspended || self.terminating { return UiChange::default(); }
        if let Some(i) = self.recent_releases.iter().position(|(id, o, f)| id == &workspace && o == &holder.owner && *f == holder.fence) {
            self.recent_releases.remove(i); self.contended = None; self.retry_contended(session, ignore, now); return UiChange::default();
        }
        if self.contended.take().is_some_and(|c| c.expired) || (!ignore && self.view.owner_lost) { return self.lose_ownership(session, crate::store_rules::owned_elsewhere()); }
        let request = new_id();
        self.manager.store.send_signal(&self.manager.owner, OwnerSignal::Ask { id: workspace.clone(), owner: holder.owner.clone(), fence: holder.fence, request: request.clone() });
        let (m, id, claim) = (self.manager.clone(), workspace.clone(), holder.clone());
        let holder_changed = self.spawn(async move { m.store.holder_changed(id, claim).await });
        self.contended = Some(Contended { workspace, holder, request, ignore, expired: false, holder_changed });
        self.clear_error();
        session.set_workspace_access(WorkspaceAccess::Checking)
    }
    fn drain_owner_signals<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, now: u64) -> UiChange {
        let mut change = UiChange::default();
        for signal in self.manager.store.drain_signals(&self.manager.owner) {
            match signal {
                OwnerSignal::Ask { id, owner, fence, request } if !self.terminating && !self.view.closed && self.manager.current_claim(&id).is_some_and(|c| c.owner == owner && c.fence == fence) => {
                    if !self.suspended && !self.close_after_task && session.workspace_access() == WorkspaceAccess::Writable { self.send_keeping(id, owner, fence, request); }
                    else { self.deferred_ask = Some(OwnerSignal::Ask { id, owner, fence, request }); }
                }
                OwnerSignal::Released { id, owner, fence } if owner != self.manager.owner => {
                    if self.task.is_none() && self.renew.is_none() && self.contended.as_ref().is_some_and(|c| c.matches(&id, &owner, fence)) {
                        let ignore = self.contended.take().unwrap().ignore; self.retry_contended(session, ignore, now);
                    } else if self.renew.is_some() || self.task.is_some() {
                        if self.recent_releases.len() >= 16 { self.recent_releases.remove(0); }
                        self.recent_releases.push((id, owner, fence));
                    }
                }
                OwnerSignal::Keeping { id, owner, fence, request } if !self.suspended && !self.terminating && self.contended.as_ref().is_some_and(|c| c.matches(&id, &owner, fence) && c.request == request) => {
                    let ignore = self.contended.take().unwrap().ignore; self.observe(session, now);
                    if !ignore && self.manager.has_unsaved_workspace() { merge(&mut change, self.lose_ownership(session, crate::store_rules::owned_elsewhere())); }
                    else if self.task.is_none() && self.incoming.is_none() {
                        if ignore { if let Err(e) = self.ignore_conflict(session, now, true) { self.set_error(e); } }
                        else { let m = self.manager.clone(); self.run(async move { Ok(Outcome::adopt(m.select_available_workspace(&id, now).await?)) }); }
                    }
                }
                _ => {}
            }
        }
        if !self.suspended && !self.terminating && self.task.is_none() && self.renew.is_none() && let Some(c) = self.contended.as_mut().filter(|c| !c.expired && now >= c.holder.expires_at_ms) {
            (c.expired, c.holder_changed) = (true, None); let ignore = c.ignore; self.retry_contended(session, ignore, now);
        }
        change
    }
    fn check_auto_adopt<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, incoming: &StoredEntity, expected_id: &str, expected_generations: Generations, now: u64) -> (bool, UiChange) {
        self.observe(session, now);
        if self.manager.active_id().as_deref() != Some(expected_id) || self.manager.saved_generations() != Some(expected_generations) {
            return (false, UiChange::default());
        }
        if self.manager.has_unsaved_workspace() {
            return (false, self.enter_conflict(session, StoreError::known(ErrorKind::Conflict, WorkspaceRefusal::ThisWorkspaceChangedWhileTheWindowWasSuspended)));
        }
        if incoming.claim.as_ref().is_none_or(|c| c.owner != self.manager.owner || c.expires_at_ms <= now) {
            self.last_renew = 0;
            return (false, UiChange::default());
        }
        (true, UiChange::default())
    }
    fn publish_flags(&mut self) {
        self.view.switcher_busy = self.preferences.is_some() || !self.preference_edits.is_empty();
        self.view.busy = (self.task.is_some() && !self.quiet)
            || self.incoming.is_some()
            || self.install.is_some()
            || self.queued.is_some();
        self.view.loading = self.preview.is_some();
        self.view.dirty = self.manager.dirty();
        self.view.saving = self.manager.saving();
        self.view.closing = self.terminating && !self.view.closed;
        self.view.conflict_id = self.conflict.as_ref().map_or(0, |c| c.id);
        self.view.update_switcher_menu_availability();
        let actions = self.status_error_actions();
        self.view.present_status(&self.localization, actions);
    }
    fn open<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        page: ManagerPage,
    ) -> Result<UiChange> {
        let history = self.manager.current().and_then(|e| match e.content {
            HeadContent::Workspace { head, .. } => Some((e.id, head.current.id)),
            HeadContent::Toolbar { .. } => None,
        });
        if page == ManagerPage::History && history.is_none() {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::OpenAWorkspaceFirst));
        }
        self.start_transition(session)?;
        let change = self.stop_preview(session);
        self.close_prompt();
        if self.view.page != Some(page) {
            self.view.query.clear();
        }
        self.view.page = Some(page);
        self.view.details_requested=false;
        self.view.details = None;
        self.details_source = None;
        self.view.selected = match (page, &history) {
            (ManagerPage::Workspaces, _) => self.manager.active_id(),
            (ManagerPage::History, Some((_, current))) => Some(current.clone()),
            _ => None,
        };
        self.history.clear();
        let m = self.manager.clone();
        let active = history.filter(|_| page == ManagerPage::History).map(|(id, _)| id);
        self.run(async move {
            m.refresh().await?;
            m.refresh_switcher().await?;
            Ok(match active {
                Some(id) => {
                    m.flush().await?;
                    Outcome::History(m.layout_versions(&id).await?)
                }
                None => Outcome::Done,
            })
        });
        Ok(change)
    }
    fn form<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        action: ManagerAction,
    ) -> Result<UiChange> {
        let current = self.manager.current();
        let source = match &action {
            ManagerAction::Reset(id) => {
                if self.manager.active_id().as_ref() != Some(id) {
                    return Ok(UiChange::default());
                }
                current.as_ref().map(|e| e.metadata.clone())
            }
            ManagerAction::Rename(id)
            | ManagerAction::Delete(id)
            | ManagerAction::UpdateToolbar(id) => self
                .manager
                .items()
                .into_iter()
                .find(|i| &i.id == id)
                .map(|i| i.metadata),
            _ => None,
        };
        let scope = if session.phone_layout().is_some() { RestoreScope::Phone } else { RestoreScope::Desktop };
        let prompt = match &action {
            ManagerAction::RecoverInterrupted => recover_prompt(&self.localization, self.interrupted_choices())?,
            _ => self.manager.form_prompt_for_scope(&action, source.as_ref(), scope.phone())?,
        };
        self.start_transition(session)?;
        let mut change = if matches!(action, ManagerAction::Rename(_) | ManagerAction::Delete(_))
            && source.as_ref().is_some_and(|source| source.kind == ItemKind::Workspace)
        { UiChange::default() } else { self.stop_preview(session) };
        if let (ManagerAction::Reset(_), Some(entity)) = (&action, &current) && scope == RestoreScope::Desktop {
            session.begin_workspace_layout_preview().map_err(StoreError::invalid)?;
            self.preview_open = true;
            merge(
                &mut change,
                session
                    .preview_workspace_layout(&session.state().workspace.layout.starting_layout_candidate(&entity.starting_layout(self.manager.platform)?, scope.phone()).map_err(StoreError::invalid)?)
                    .map_err(StoreError::invalid)?,
            );
        }
        self.prompt_source = source;
        self.prompt_scope = scope;
        self.next_prompt_id = self.next_prompt_id.wrapping_add(1).max(1);
        self.view.prompt = Some(prompt);
        self.view.prompt_action = Some(action);
        self.view.prompt_id = self.next_prompt_id;
        Ok(change)
    }
    fn submit<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        name: String,
        description: Option<String>,
        choice: Option<String>,
        now: u64,
    ) -> Result<UiChange> {
        let (Some(action), Some(prompt)) =
            (self.view.prompt_action.clone(), self.view.prompt.clone())
        else {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::OpenAWorkspaceDialogFirst));
        };
        if prompt.name.is_some() {
            validate_name(&name)?;
        }
        let choice = choice.or(prompt.selected).unwrap_or_default();
        if !prompt.choices.is_empty() && !prompt.choices.iter().any(|c| c.id == choice) {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::ChooseOneOfTheListedOptions));
        }
        let mut change = if matches!(action, ManagerAction::Reset(_)) {
            self.hold_preview();
            UiChange::default()
        } else if self.metadata_submit_preserves_preview() {
            UiChange::default()
        } else {
            self.stop_preview(session)
        };
        self.start_transition(session)?;
        let m = self.manager.clone();
        let phone = self.prompt_scope.phone();
        if action == ManagerAction::ResetBrushes {
            merge(
                &mut change,
                session
                    .reset_brushes()
                    .map_err(StoreError::invalid)?,
            );
            m.observe_working(session.workspace_working_state());
            m.observe_editing(session.editing_state());
            self.run(async move {
                m.flush().await?;
                Ok(Outcome::Done)
            });
            return Ok(change);
        }
        let capture = (action == ManagerAction::SaveAsNew)
            .then(|| session.capture_workspace())
            .transpose()
            .map_err(StoreError::invalid)?;
        self.run(async move {
            let install = |config, replace, group, exact_name| {
                Outcome::Install(Box::new(Install {
                    config,
                    replace,
                    group,
                    exact_name,
                }))
            };
            Ok(match action {
                ManagerAction::New => Outcome::adopt(m.create_workspace(&name, now).await?),
                ManagerAction::Rename(id) => {
                    let metadata = m.load(&id).await?.entity.metadata;
                    let description = match description {
                        Some(text) if metadata.kind == ItemKind::Toolbar => text,
                        _ => metadata.description,
                    };
                    m.rename(&id, &name, &description, now).await?;
                    Outcome::Done
                }
                ManagerAction::Delete(id) => match m.delete_item(&id, None, now).await? {
                    Some(s) => Outcome::adopt(s),
                    None => Outcome::Deleted(id),
                },
                ManagerAction::Reset(id) => {
                    m.flush().await?;
                    let current = m.current().filter(|current| current.id == id)
                        .ok_or_else(|| StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::SwitchToThisWorkspaceBeforeRestoringItsLayout))?;
                    let starting = current.starting_layout(m.platform)?;
                    let layout = current.layout()?.starting_layout_candidate(&starting, phone).map_err(StoreError::invalid)?;
                    Outcome::Restore(Box::new(layout), LayoutChange::Restored)
                }
                ManagerAction::SaveAsNew => {
                    Outcome::adopt(m.save_as_new(capture.unwrap(), &name, now).await?)
                }
                ManagerAction::SaveToolbar(panel) => {
                    m.save_toolbar(panel, &name, now).await?;
                    Outcome::Done
                }
                ManagerAction::UpdateToolbar(id) => {
                    let panel = serde_json::from_str(&choice)
                        .map_err(|_| StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::ChooseAToolbar))?;
                    m.update_toolbar_from(&id, panel, now).await?;
                    Outcome::Done
                }
                ManagerAction::ReplaceToolbar(panel) => {
                    if choice.is_empty() {
                        return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::ChooseASavedToolbar));
                    }
                    m.flush().await?;
                    let config = m.toolbar_config(Some(&choice), None).await?;
                    install(config, Some(panel), None, false)
                }
                ManagerAction::NewToolbar(group) => {
                    m.flush().await?;
                    let config = m.toolbar_config(Some(&choice), Some(&name)).await?;
                    install(config, None, group, true)
                }
                ManagerAction::RecoverInterrupted => {
                    Outcome::Editing(m.recover_interrupted(&choice, now).await?.map(Box::new))
                }
                _ => {
                    return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::ThisActionDoesNotUseAWorkspaceForm));
                }
            })
        });
        Ok(change)
    }
    fn act<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        action: ManagerAction,
        now: u64,
    ) -> Result<UiChange> {
        if self.view.page.is_none() || !self.offered(&action) {
            return Ok(UiChange::default());
        }
        let customize = |action| UiAction::Customize { action };
        Ok(match action {
            ManagerAction::Switch(id) | ManagerAction::SwitchToWindow(id) => {
                self.switch(session, id, now)?
            }
            ManagerAction::History(_) => self.open(session, ManagerPage::History)?,
            ManagerAction::RetryStorage => self.retry(session, now)?,
            ManagerAction::AddToolbar(id) => {
                self.start_transition(session)?;
                let change = self.stop_preview(session);
                let m = self.manager.clone();
                self.run(async move {
                    m.flush().await?;
                    let config = m.toolbar_config(Some(&id), None).await?;
                    Ok(Outcome::Install(Box::new(Install {
                        config,
                        replace: None,
                        group: None,
                        exact_name: false,
                    })))
                });
                change
            }
            ManagerAction::ShowToolbar(panel, visible) => {
                let mut change = self.end_transition(session);
                let result = session.dispatch(customize(CustomizationAction::SetPanelVisible {
                    panel,
                    visible,
                }));
                self.start_transition(session)?;
                merge(&mut change, result.map_err(StoreError::invalid)?);
                self.capture(session, now)?;
                merge(
                    &mut change,
                    self.select(session, self.view.selected.clone(), now)?,
                );
                change
            }
            ManagerAction::RenameToolbar(panel)
            | ManagerAction::DuplicateToolbar(panel)
            | ManagerAction::DeleteToolbar(panel) => {
                let mut change = self.dismiss(session);
                let action = match action {
                    ManagerAction::RenameToolbar(_) => CustomizationAction::RenameToolbar { panel },
                    ManagerAction::DuplicateToolbar(_) => {
                        CustomizationAction::DuplicateToolbar { panel }
                    }
                    _ => CustomizationAction::DeleteToolbar { panel },
                };
                merge(
                    &mut change,
                    session
                        .dispatch(customize(action))
                        .map_err(StoreError::invalid)?,
                );
                change
            }
            ManagerAction::Export(id) => self.export(session, id)?,
            action => self.form(session, action)?,
        })
    }
    fn switch<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        id: String,
        now: u64,
    ) -> Result<UiChange> {
        if self.manager.active_id().as_deref() == Some(&id) {
            return Ok(session.refuse_phone_workspace_switch());
        }
        self.contended = None;
        self.hold_preview();
        self.start_transition(session)?;
        let m = self.manager.clone();
        self.run(async move {
            m.refresh().await?;
            if let Some(claim) = m
                .items()
                .into_iter()
                .find(|item| item.id == id)
                .and_then(|item| item.claim)
                .filter(|c| c.owner != m.owner && c.expires_at_ms > now)
            {
                return Ok(Outcome::Focus(FocusTarget {
                    id,
                    owner: claim.owner.id,
                }));
            }
            Ok(Outcome::adopt(m.prepare_switch(&id, now).await?))
        });
        Ok(UiChange::default())
    }
    #[cfg(all(test, feature = "native"))]
    pub(crate) fn idle(&self) -> bool {
        self.task.is_none() && self.brush_ops.is_empty() && !self.tools_reload_retry && !self.view.busy
    }
    pub fn take_exported_package(&mut self) -> Option<ExportedPackage> {
        self.exported_package.take()
    }
    pub async fn export_package(&self, entity: &Entity) -> Result<Vec<u8>> {
        self.manager.export_package_portable(entity).await
    }
    pub async fn export_item(&self, id: &str) -> Result<Vec<u8>> {
        self.manager.export_item(id).await
    }
    fn export<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        id: String,
    ) -> Result<UiChange> {
        self.start_transition(session)?;
        let m = self.manager.clone();
        self.run(async move {
            let exported = m.export_item_package(&id).await?;
            Ok(Outcome::Exported(Box::new(exported)))
        });
        Ok(UiChange::default())
    }
    pub fn import_payload<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, payload: ImportPayload, kind: PackageKind, now: u64) -> Result<UiChange> {
        let change = self.stop_preview(session);
        self.close_prompt();
        self.start_transition(session)?;
        let m = self.manager.clone();
        self.run(async move {
            Ok(match kind {
                PackageKind::WorkspaceBackup => {
                    let (stored, notes) = m.import_workspace_payload_detailed(payload, now).await?;
                    Outcome::Adopt(Box::new(stored), notes)
                }
                PackageKind::Toolbar => {
                    let (id, notes) = m.import_reusable_payload_detailed(payload, kind, now).await?;
                    Outcome::Show(ManagerPage::ToolbarLibrary, id, notes)
                }
            })
        });
        Ok(change)
    }
    fn confirm<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        workspace: String,
        page: ManagerPage,
        id: String,
        now: u64,
    ) -> Result<UiChange> {
        if !self.view.enabled
            || self.view.id.as_deref() != Some(workspace.as_str())
            || self.view.page != Some(page)
            || self.view.selected.as_deref() != Some(id.as_str())
        {
            return Ok(UiChange::default());
        }
        match page {
            ManagerPage::History => {
                self.hold_preview();
                self.start_transition(session)?;
                let m = self.manager.clone();
                self.run(async move {
                    let active = m
                        .active_id()
                        .ok_or_else(|| StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::OpenAWorkspace))?;
                    let revision = m.layout_revision(&active, &id).await?;
                    Ok(Outcome::Restore(Box::new(revision.layout), LayoutChange::RestoredEarlier))
                });
                Ok(UiChange::default())
            }
            ManagerPage::Workspaces => self.switch(session, id, now),
            _ => {
                let primary = self
                    .view
                    .details
                    .as_ref()
                    .and_then(|d| d.actions.iter().find(|a| a.primary && a.enabled))
                    .map(|a| a.action.clone());
                match primary {
                    Some(action) => self.act(session, action, now),
                    None => Ok(UiChange::default()),
                }
            }
        }
    }
    fn ignore_conflict<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, now: u64, fallback_only: bool) -> Result<UiChange> {
        self.start_transition(session)?;
        let m = self.manager.clone();
        self.run(async move {
            Ok(match m.resolve_ignore(now, fallback_only).await? {
                Revalidated::Adopt { incoming, .. } => Outcome::adopt(*incoming),
                Revalidated::Contended { workspace, holder } => Outcome::Contended(workspace, holder, true),
                Revalidated::Current | Revalidated::MetadataRebased => Outcome::Done,
            })
        });
        Ok(UiChange::default())
    }
    fn retry<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        now: u64,
    ) -> Result<UiChange> {
        if self.incoming.is_some() {
            return Ok(UiChange::default());
        }
        if !self.view.ready {
            self.start(Startup::Stored, now, true);
            return Ok(UiChange::default());
        }
        self.close_after_task |= self.terminating;
        let m = self.manager.clone();
        let key = self.resume_key.clone();
        self.start_transition(session)?;
        self.run(async move {
            m.execute(StoreRequest::Reopen).await?;
            if m.has_failed_resolution() {
                return Ok(m.retry_failed_operation().await?.map_or(Outcome::Done, Outcome::adopt));
            }
            match m.revalidate_owner(now).await? {
                Revalidated::Adopt { incoming, .. } => return Ok(Outcome::adopt(*incoming)),
                Revalidated::Contended { workspace, holder } => return Ok(Outcome::Contended(workspace, holder, false)),
                Revalidated::Current | Revalidated::MetadataRebased => {}
            }
            m.flush().await?;
            if let Some(stored) = m.retry_failed_operation().await? { return Ok(Outcome::adopt(stored)); }
            if let Some(key) = key { m.bind_resume_key(&key).await?; }
            Ok(Outcome::Done)
        });
        Ok(UiChange::default())
    }
    fn command_input(
        &mut self,
        command: WorkspaceCommand,
    ) -> Result<Option<(Option<String>, WorkspaceInput)>> {
        let target_workspace = command.target_workspace().map(str::to_owned);
        if target_workspace.as_deref().is_some_and(|workspace| self.manager.active_id().as_deref() != Some(workspace)) {
            return Ok(None);
        }
        let form = |action| WorkspaceInput::Form { action };
        let input = match command {
            WorkspaceCommand::Manage => WorkspaceInput::Open {
                page: ManagerPage::Workspaces,
            },
            WorkspaceCommand::LayoutHistory { .. } => WorkspaceInput::Open {
                page: ManagerPage::History,
            },
            WorkspaceCommand::New => form(ManagerAction::New),
            WorkspaceCommand::ResetBrushes => form(ManagerAction::ResetBrushes),
            WorkspaceCommand::ResetLayout { workspace } => form(ManagerAction::Reset(workspace)),
            WorkspaceCommand::Switch { id } => WorkspaceInput::Switch { id },
            WorkspaceCommand::ShowInSwitcher { id, visible } => WorkspaceInput::EditSwitcher {
                edit: SwitcherEdit::Show { id, visible },
            },
            WorkspaceCommand::SaveToolbar { panel, .. } => form(ManagerAction::SaveToolbar(panel)),
            WorkspaceCommand::ManageToolbars => WorkspaceInput::Open {
                page: ManagerPage::ThisWorkspace,
            },
            WorkspaceCommand::NewToolbar { group, .. } => {
                form(ManagerAction::NewToolbar(group))
            }
            WorkspaceCommand::ReadLayout => return Ok(None),
            WorkspaceCommand::BrushLibraryOp { op } => {
                self.brush_ops.push_back(op);
                return Ok(None);
            }
            WorkspaceCommand::Input { input } => input,
        };
        Ok(Some((target_workspace, input)))
    }
    /// Complete each host workspace request once and run it as controller input.
    fn route_requests<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, now: u64) {
        let requests: Vec<_> = session
            .state()
            .requests
            .iter()
            .filter_map(|r| match &r.kind {
                HostRequestKind::Workspace { command } => Some((r.id, command.clone())),
                _ => None,
            })
            .collect();
        for (id, command) in requests {
            match session.dispatch(UiAction::CompleteRequest { id, error: None }) {
                Ok(c) => merge(&mut self.routed, c),
                Err(error) => {
                    self.error = None;
                    self.view.error = Some(error);
                    continue;
                }
            }
            let is_switch = matches!(command, WorkspaceCommand::Switch { .. });
            if self.terminating {
                if let WorkspaceCommand::BrushLibraryOp { op } = command {
                    merge(&mut self.routed, session.finish_rejected_brush_op(op.history_step_id()));
                } else if is_switch {
                    merge(&mut self.routed, session.refuse_phone_workspace_switch());
                }
                continue;
            }
            match self
                .command_input(command)
                .and_then(|input| input.map_or(Ok(UiChange::default()), |(target_workspace, input)| self.input_for_workspace(session, target_workspace, input, now))) {
                Ok(c) => merge(&mut self.routed, c),
                Err(error) => {
                    self.set_error(error);
                    if is_switch {
                        merge(&mut self.routed, session.refuse_phone_workspace_switch());
                    }
                }
            }
        }
    }
    fn install_toolbar<R: CanvasRenderer>(
        &mut self,
        session: &mut UiSession<R>,
        install: Install,
        now: u64,
    ) -> Result<UiChange> {
        if self.view.owner_lost || !self.manager.lease_valid(now) {
            return Err(StoreError::known(ErrorKind::OwnedElsewhere, WorkspaceRefusal::WorkspaceOwnershipChangedWhileLoadingTheToolbar));
        }
        let (_, change) = session
            .install_workspace_toolbar(
                install.config,
                install.replace,
                install.group,
                install.exact_name,
            )
            .map_err(StoreError::invalid)?;
        self.close_prompt();
        self.capture(session, now)?;
        let m = self.manager.clone();
        self.run(async move {
            m.flush().await?;
            Ok(Outcome::Dismiss)
        });
        Ok(change)
    }
    pub fn save_pending(&self) -> bool {
        self.view.ready && !self.suspended && (self.manager.dirty() || self.manager.saving())
    }

    pub fn next_tick_ms(&self) -> Option<u64> {
        if let Some(c) = self.contended.as_ref().filter(|c| !c.expired) { return (self.view.ready && !self.suspended).then_some(c.holder.expires_at_ms); }
        let active = self.view.ready && !self.suspended && self.conflict.is_none();
        let save = (active && self.view.error.is_none() && self.manager.dirty())
            .then(|| self.last_edit.saturating_add(250).min(self.last_observed.saturating_add(2000)));
        let renew = active.then(|| self.last_renew.saturating_add(OWNER_RENEW_MS));
        let incoming = self.incoming.as_ref().map(|(entity, _)| {
            entity.claim.as_ref().map_or(0, |claim| claim.expires_at_ms.saturating_sub(OWNER_RENEW_MS))
        });
        [save, renew, incoming].into_iter().flatten().min()
    }

    pub fn regaining_ownership(&self) -> bool {
        !self.view.closed
            && self.conflict.is_none()
            && (self.suspended || !self.view.ready || self.renew.is_some() || self.contended.is_some() || self.last_renew == 0)
    }

    pub fn suspend_settled(&self) -> bool {
        self.suspended && !self.close_after_task && self.task.is_none()
    }

    pub fn tick<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, now: u64) -> UiChange {
        self.manager.clock.set(now);
        self.releases.retain_mut(|task| task.poll().is_none());
        self.refresh_notice(session);
        self.route_requests(session, now);
        let mut change = std::mem::take(&mut self.routed);
        merge(&mut change, self.drain_owner_signals(session, now));
        let mut presentation_changed = false;
        if !self.view.ready {
            merge(&mut change, session.set_workspace_access(WorkspaceAccess::Loading));
        }
        // App preferences run independently of layout previews and workspace
        // publication. Their acknowledgement must not select/reload a row.
        if let Some(result) = self.preferences.as_mut().and_then(Task::poll) {
            self.preferences = None;
            let edited = self.preference_edit.take().is_some();
            presentation_changed = true;
            match result {
                Ok(editing) => {
                    if editing.is_some() { self.refreshed_editing = editing; }
                    self.set_switcher_error(None);
                    self.published_switcher = self.manager.switcher_ids();
                    if edited {
                        self.view.switcher_revision = self.view.switcher_revision.wrapping_add(1);
                    }
                    self.pending_binding = self.manager.binding();
                }
                Err(error) => {
                    if edited && self.view.page.is_none() {
                        self.notify(session, WorkspaceNoticeCopy::SwitcherError(error.clone()));
                    }
                    self.set_switcher_error(Some(error));
                },
            }
        }
        if self.view.ready
            && (self.task.is_none() || self.quiet)
            && self.incoming.is_none()
            && self.preferences.is_none()
        {
            let manager = self.manager.clone();
            if let Some(edit) = self.preference_edits.pop_front() {
                self.preference_edit = Some(edit.clone());
                self.preferences = self.spawn(async move { manager.edit_switcher(edit).await?; Ok(None) });
            } else if self.refresh_preferences && !self.terminating && self.task.is_none() {
                self.refresh_preferences = false;
                let editing = std::mem::take(&mut self.refresh_editing);
                let baseline = manager.editing_baseline();
                self.preferences = self.spawn(async move {
                    manager.refresh().await?;
                    manager.refresh_switcher().await?;
                    if editing
                        && let StoreResponse::Editing { state, generation } = manager
                            .execute(StoreRequest::Editing { language: manager.localization().language() })
                            .await?
                    {
                        return Ok(Some((
                            state.unwrap_or_else(|| Box::new(layer_ui::EditingState::new_localized(&manager.localization()))),
                            baseline,
                            generation,
                        )));
                    }
                    Ok(None)
                });
            }
        }
        if let Some(result) = self.task.as_mut().and_then(Task::poll) {
            self.task = None;
            presentation_changed = true;
            match result {
                Ok(outcome) => {
                    let keep_prompt = matches!(
                        outcome,
                        Outcome::Adopt(_, _) | Outcome::Editing(Some(_)) | Outcome::Install(_)
                    );
                    match outcome {
                        Outcome::Adopt(incoming, notes) => {
                            let switcher = self.manager.switcher_ids();
                            if self.published_switcher != switcher {
                                self.published_switcher = switcher;
                                self.view.switcher_revision =
                                    self.view.switcher_revision.wrapping_add(1);
                            }
                            if !notes.is_empty() {
                                self.notify(session, WorkspaceNoticeCopy::ImportNotes(notes.join(" ")));
                            }
                            if self.conflict.take().is_some() {
                                self.interrupted.clear();
                                self.renew_error = None;
                                self.clear_error();
                                self.refresh_preferences = true;
                                self.refresh_editing = true;
                                self.last_renew = 0;
                            }
                            self.incoming = Some((*incoming, None));
                        }
                        Outcome::Contended(workspace, holder, ignore) => merge(&mut change, self.enter_contended(session, workspace, holder, ignore, now)),
                        Outcome::Editing(incoming) => {
                            if let Some(editing) = self.manager.editing() {
                                match self.adopt_editing(session, *editing) {
                                    Ok(c) => merge(&mut change, c),
                                    Err(e) => self.set_error(e),
                                }
                            }
                            self.incoming = incoming.map(|s| (*s, None));
                        }
                        Outcome::BrushOpAccepted { receipt, tools, reload_failed } => {
                            let _ = self.manager.take_tools_reload();
                            let (tools, tool_slots) = tools.map_or((None, None), |(t, s, _)| (Some(*t), Some(s)));
                            match session.apply_accepted_brush_op(tools, tool_slots, *receipt) {
                                Ok(c) => merge(&mut change, c),
                                Err(e) => self.notify(session, WorkspaceNoticeCopy::BrushError(StoreError::refusal(ErrorKind::InvalidData, e))),
                            }
                            self.tools_reload_retry = reload_failed;
                            self.route_requests(session, now);
                            self.observe_state(session, now, true);
                        }
                        Outcome::ToolsReloadRetried { tools, error } => {
                            let _ = self.manager.take_tools_reload();
                            if let Some((tools, tool_slots, _)) = tools && let Ok(c) = session.apply_tools_reload(*tools, tool_slots) {
                                merge(&mut change, c);
                            } else if let Some(error) = error {
                                self.set_error(error);
                            }
                        }
                        Outcome::BrushOpRejected { error, history_step, tools } => {
                            let _ = self.manager.take_tools_reload();
                            if let Some((tools, tool_slots, _)) = tools && let Ok(c) = session.apply_tools_reload(*tools, tool_slots) {
                                merge(&mut change, c);
                            }
                            merge(&mut change, session.finish_rejected_brush_op(history_step));
                            self.route_requests(session, now);
                            self.observe_state(session, now, true);
                            if matches!(error.kind, ErrorKind::StorageFull | ErrorKind::Unavailable | ErrorKind::FailedWrite) {
                                self.set_error(error);
                            } else {
                                self.notify(session, WorkspaceNoticeCopy::BrushError(error));
                            }
                        }
                        Outcome::Exported(exported) => {
                            self.exported_package = Some(*exported);
                            if let Some((tools, tool_slots, _)) = self.manager.take_tools_reload()
                                && let Ok(c) = session.apply_tools_reload(*tools, tool_slots)
                            {
                                merge(&mut change, c);
                            }
                        }
                        Outcome::Focus(target) => {
                            self.view.focus_window = Some(target);
                            merge(&mut change, self.dismiss(session));
                        }
                        Outcome::Dismiss => merge(&mut change, self.dismiss(session)),
                        Outcome::Closed => {
                            self.close_after_task = false;
                            self.deferred_ask = None;
                            if self.terminating {
                                self.view.closed = true;
                                merge(&mut change, session.set_workspace_access(WorkspaceAccess::Closed));
                            }
                        }
                        Outcome::Install(install) => self.install = Some(install),
                        Outcome::Show(page, id, notes) => {
                            if !notes.is_empty() {
                                self.notify(session, WorkspaceNoticeCopy::ImportNotes(notes.join(" ")));
                            }
                            self.view.page = Some(page);
                            self.view.query.clear();
                            self.view.selected = Some(id);
                        }
                        Outcome::Done => {
                            if self.conflict.is_none() && self.view.owner_lost && self.manager.lease_valid(now) {
                                self.view.owner_lost = false;
                                self.renew_error = None;
                                let access = if self.suspended { WorkspaceAccess::Checking } else { WorkspaceAccess::Writable };
                                merge(&mut change, self.set_access(session, access, now));
                            }
                        }
                        Outcome::Deleted(id) => {
                            if self.view.selected.as_ref() == Some(&id) { self.view.selected = None; }
                        }
                        Outcome::History(versions) => self.history = versions,
                        Outcome::Restore(layout, description) => {
                            match session.restore_workspace_layout(&layout, description).map_err(StoreError::invalid)
                                .and_then(|restored| self.capture(session, now).map(|()| restored)) {
                                Ok(c) => merge(&mut change, c),
                                Err(e) => self.set_error(e),
                            }
                            merge(&mut change, self.dismiss(session));
                        }
                    }
                    if self.incoming.is_none() && !self.preview_open {
                        merge(&mut change, session.cancel_workspace_layout_preview());
                    }
                    if !keep_prompt {
                        let keep_preview = self.renaming_workspace() || (self.workspace_metadata_prompt() && self.preview_open);
                        self.close_prompt();
                        if !keep_preview && self.view.page.is_some() && !self.suspended {
                            match self.select(session, self.view.selected.clone(), now) {
                                Ok(c) => merge(&mut change, c),
                                Err(e) => self.set_error(e),
                            }
                        }
                    }
                    if self.view.page.is_none() && self.task.is_none() && self.incoming.is_none() && self.install.is_none()
                    {
                        merge(&mut change, self.end_transition(session));
                    }
                    self.pending_binding = self.manager.binding();
                }
                Err(e) => {
                    if self.renaming_workspace() { self.queued = None; }
                    if !self.preview_open {
                        merge(&mut change, session.cancel_workspace_layout_preview());
                    }
                    if is_workspace_conflict(&e) {
                        merge(&mut change, self.enter_conflict(session, e));
                        if self.view.page.is_none() && self.view.prompt.is_none() {
                            merge(&mut change, self.end_transition(session));
                        }
                    } else if !self.restart(e.clone(), now) {
                        merge(&mut change, self.fail_error(session, e));
                        if self.view.page.is_none() && self.view.prompt.is_none() {
                            merge(&mut change, self.end_transition(session));
                        }
                        self.close_after_task &= self.discard;
                    }
                }
            }
        }
        let acknowledged = self.manager.take_acknowledged();
        if !acknowledged.is_empty() {
            session.acknowledge_workspace_layouts(&acknowledged);
        }
        if let Some((workspace, read, result)) = self.layout_read.as_mut()
            .and_then(|(workspace, read, task)| task.poll().map(|result| (workspace.clone(), read.clone(), result)))
        {
            self.layout_read = None;
            presentation_changed = true;
            if self.manager.active_id() == Some(workspace) {
                match result {
                    Ok(revision) => match session.finish_workspace_layout_read(&read, revision) {
                        Ok(c) => merge(&mut change, c),
                        Err(_) => session.cancel_workspace_layout_read(),
                    },
                    Err(e) => {
                        session.cancel_workspace_layout_read();
                        self.set_error(e);
                    }
                }
                self.observe(session, now);
            }
        }
        self.read_layout(session);
        if self.install.is_some()
            && self.task.is_none()
            && !session.has_queued_brush_input()
            && session.require_workspace_idle().is_ok()
        {
            presentation_changed = true;
            let install = *self.install.take().unwrap();
            if self.terminating {
                merge(&mut change, self.end_transition(session));
            } else {
                match self.install_toolbar(session, install, now) {
                    Ok(c) => merge(&mut change, c),
                    Err(e) => {
                        self.set_error(e);
                        if self.view.page.is_none() && self.view.prompt.is_none() {
                            merge(&mut change, self.end_transition(session));
                        }
                    }
                }
            }
        }
        if let Some(result) = self.renew.as_mut().and_then(Task::poll) {
            self.renew = None;
            presentation_changed = true;
            match result {
                Ok((revalidated, interrupted)) => {
                    self.interrupted = interrupted;
                    if self.conflict.is_some() {
                        if let Revalidated::Adopt { incoming, .. } = revalidated { self.release_claim(*incoming); }
                    } else {
                        if let Some(error) = self.renew_error.take() && self.error.as_ref() == Some(&error) { self.clear_error(); }
                        match revalidated {
                            Revalidated::Current | Revalidated::MetadataRebased => {
                                self.contended = None;
                                if matches!(revalidated, Revalidated::MetadataRebased) { self.pending_binding = self.manager.binding(); }
                                self.view.owner_lost = false;
                                let access = if self.suspended { WorkspaceAccess::Checking } else { WorkspaceAccess::Writable };
                                merge(&mut change, self.set_access(session, access, now));
                                if !self.suspended && !self.terminating && !self.close_after_task && let Some(OwnerSignal::Ask { id, owner, fence, request }) = self.deferred_ask.take() { self.send_keeping(id, owner, fence, request); }
                            }
                            Revalidated::Adopt { incoming, expected_id, expected_generations } => {
                                self.contended = None;
                                let (ok, c) = if self.incoming.is_some() { (false, UiChange::default()) }
                                    else { self.check_auto_adopt(session, &incoming, &expected_id, expected_generations, now) };
                                merge(&mut change, c);
                                if ok { self.incoming = Some((*incoming, Some((expected_id, expected_generations)))); }
                                else { self.release_claim(*incoming); }
                            }
                            Revalidated::Contended { workspace, holder } => merge(&mut change, self.enter_contended(session, workspace, holder, false, now)),
                        }
                    }
                }
                Err(e) if is_workspace_conflict(&e) => merge(&mut change, self.enter_conflict(session, e)),
                Err(e) => {
                    if e.kind == ErrorKind::OwnedElsewhere || (e.kind == ErrorKind::Conflict && e.known.is_some()) || !self.manager.lease_valid(now) {
                        merge(&mut change, self.lose_ownership(session, e));
                    } else {
                        if !self.suspended { merge(&mut change, self.set_access(session, WorkspaceAccess::Writable, now)); }
                        self.renew_error = Some(e.clone());
                        self.set_error(e);
                    }
                }
            }
        }
        if let Some(result) = self.incoming_renew.as_mut().and_then(Task::poll) {
            self.incoming_renew = None;
            match result {
                Ok(claimed) => {
                    if let Some((entity, _)) = self.incoming.as_mut() {
                        *entity = claimed;
                    } else {
                        self.release_claim(claimed);
                    }
                }
                Err(e) => {
                    if !self.restart(e.clone(), now) {
                        if let Some((stale, _)) = self.incoming.take() {
                            self.release_claim(stale);
                        }
                        merge(&mut change, self.fail_error(session, e));
                        if self.view.page.is_none() && self.view.prompt.is_none() {
                            merge(&mut change, self.end_transition(session));
                        }
                    }
                }
            }
        }
        if self.incoming.is_some()
            && self.terminating
            && self.task.is_none()
            && self.incoming_renew.is_none()
        {
            let (incoming, _) = self.incoming.take().unwrap();
            let current = self.manager.current_record().filter(|_| self.discard);
            let discard = self.discard;
            let m = self.manager.clone();
            self.run(async move {
                m.release(&incoming).await;
                if let Some(current) = current { m.release(&current).await; } else if !discard { m.close().await?; }
                Ok(Outcome::Closed)
            });
        }
        if let Some((entity, auto_adopt)) = &self.incoming
            && !self.terminating
            && self.incoming_renew.is_none()
            && (self.startup.is_some() || self.view.error.is_none() || auto_adopt.is_some())
            && entity
                .claim
                .as_ref()
                .is_none_or(|c| c.expires_at_ms <= now.saturating_add(OWNER_RENEW_MS))
        {
            let m = self.manager.clone();
            let original = entity.clone();
            let latest_ok = auto_adopt.is_some();
            self.incoming_renew = self.spawn(async move {
                let claimed = m.claim(&original.entity.id).await?;
                if claimed.generations != original.generations {
                    if latest_ok {
                        PreparedWorkspace::new(claimed.entity.capture()?).map_err(StoreError::workspace)?;
                        return Ok(claimed);
                    }
                    m.release(&claimed).await;
                    return Err(StoreError::conflict());
                }
                Ok(claimed)
            });
        }
        if self.incoming.as_ref().is_some_and(|(_, auto_adopt)| {
            !self.terminating
                && self.incoming_renew.is_none()
                && (self.startup.is_some() || self.view.error.is_none() || auto_adopt.is_some())
                && session.require_workspace_idle().is_ok()
        }) {
            presentation_changed = true;
            let (incoming, auto_adopt) = self.incoming.take().unwrap();
            let mut handoff_ok = true;
            if let Some((expected_id, expected_generations)) = &auto_adopt {
                let (ok, c) = self.check_auto_adopt(session, &incoming, expected_id, *expected_generations, now);
                merge(&mut change, c);
                if !ok {
                    self.release_claim(incoming.clone());
                    handoff_ok = false;
                }
            }
            if handoff_ok {
                let prepared = incoming
                    .entity
                    .capture()
                    .and_then(|c| PreparedWorkspace::new(c).map_err(StoreError::workspace));
                if prepared.is_ok()
                    && let Some(notice) = self.startup_notice()
                {
                    self.notify(session, WorkspaceNoticeCopy::Startup(notice));
                }
                let editing = self.startup.is_some().then(|| self.manager.editing()).flatten();
                match prepared.and_then(|p| {
                    if let Some(editing) = editing { merge(&mut change, self.adopt_editing(session, *editing)?); }
                    session.adopt_workspace(p).map_err(StoreError::invalid)
                }) {
                    Ok(c) => {
                        merge(&mut change, c);
                        let keep_manager = self.view.page == Some(ManagerPage::Workspaces)
                            && matches!(self.view.prompt_action, Some(ManagerAction::New | ManagerAction::Delete(_)));
                        self.startup = None;
                        self.startup_error = None;
                        self.conflict = None;
                        (self.contended, self.deferred_ask) = (None, None);
                        self.recent_releases.clear();
                        self.renew_error = None;
                        let id = incoming.entity.id.clone();
                        self.layout_read = None;
                        let outgoing = self
                            .manager
                            .activate(incoming)
                            .filter(|outgoing| outgoing.entity.id != id);
                        if self.view.ready && outgoing.is_some() && session.workspace_access() == WorkspaceAccess::Checking { merge(&mut change, session.set_workspace_access(WorkspaceAccess::OwnerLost)); }
                        let key = self.resume_key.clone();
                        if outgoing.is_some() || key.is_some() {
                            let m = self.manager.clone();
                            self.run_quietly(async move {
                                if let Some(outgoing) = outgoing {
                                    m.release(&outgoing).await;
                                }
                                if let Some(key) = key {
                                    m.bind_resume_key(&key).await?;
                                }
                                Ok(Outcome::Done)
                            });
                        }
                        if !self.view.ready {
                            self.last_renew = 0;
                            merge(&mut change, session.finish_workspace_startup());
                        }
                        self.view.ready = true;
                        self.clear_error();
                        self.view.owner_lost = false;
                        self.view.page = keep_manager.then_some(ManagerPage::Workspaces);
                        self.view.details = None;
                        self.details_source = None;
                        self.view.selected = keep_manager.then_some(id);
                        self.view.query.clear();
                        self.close_prompt();
                        self.generation = session.workspace_layout_generation();
                        self.pending_binding = self.manager.binding();
                        self.apply_pending_binding(session, &mut change);
                        merge(&mut change, self.end_transition(session));
                        let access = if self.suspended { WorkspaceAccess::Checking } else { WorkspaceAccess::Writable };
                        merge(&mut change, self.set_access(session, access, now));
                        if keep_manager && let Err(error) = self.start_transition(session) { self.set_error(error); }
                    }
                    Err(e) => {
                        if !self.preview_open {
                            merge(&mut change, session.cancel_workspace_layout_preview());
                        }
                        if !self.restart(e.clone(), now) {
                            if auto_adopt.is_none() {
                                self.incoming = Some((incoming, None));
                            } else {
                                self.release_claim(incoming);
                                if self.view.page.is_none() && self.view.prompt.is_none() {
                                    merge(&mut change, self.end_transition(session));
                                }
                            }
                            self.set_error(e);
                        }
                    }
                }
            }
        }
        if let Some((generation, result)) = self
            .preview
            .as_mut()
            .and_then(|(g, task)| task.poll().map(|r| (*g, r)))
        {
            self.preview = None;
            presentation_changed = true;
            if generation == self.selection_generation && self.view.page.is_some() {
                let shown = result.and_then(|(details, layout)| {
                    self.details_source = details;
                    self.refresh_details(now);
                    match layout.filter(|_| self.preview_open) {
                        Some(layout) => session
                            .preview_workspace_layout(&layout)
                            .map_err(StoreError::invalid),
                        None => Ok(UiChange::default()),
                    }
                });
                match shown {
                    Ok(c) => merge(&mut change, c),
                    Err(e) => {
                        self.set_error(e);
                        self.view.selected = None;
                    }
                }
            }
        }
        if !self.suspended && !self.terminating && self.task.is_none() && self.renew.is_none()
            && let Some(c) = self.contended.as_mut().filter(|c| !c.expired && now < c.holder.expires_at_ms)
            && let Some(result) = c.holder_changed.as_mut().and_then(Task::poll)
        {
            c.holder_changed = None;
            match result {
                Ok(()) => { let ignore = self.contended.take().unwrap().ignore; self.retry_contended(session, ignore, now); }
                Err(e) => self.set_error(e),
            }
        }
        if self.view.ready
            && !self.suspended
            && self.conflict.is_none()
            && self.contended.as_ref().is_none_or(|c| c.expired)
            && self.task.is_none()
            && self.incoming.is_none()
            && self.renew.is_none()
            && (self.last_renew == 0 || now.saturating_sub(self.last_renew) >= OWNER_RENEW_MS)
        {
            let prune_copies = self.last_renew == 0;
            self.last_renew = now;
            let m = self.manager.clone();
            if !m.lease_valid(now) {
                merge(&mut change, session.set_workspace_access(WorkspaceAccess::Checking));
            }
            self.renew = self.spawn(async move {
                let revalidated = m.revalidate_owner(now).await?;
                if prune_copies { let _ = m.execute(StoreRequest::Adopted).await; }
                let interrupted = m.interrupted_change_sources(now).await.unwrap_or_default();
                Ok((revalidated, interrupted))
            });
        }
        if self.view.ready
            && self.task.is_none()
            && session.require_workspace_idle().is_ok()
            && let Some((tools, tool_slots, _)) = self.manager.take_tools_reload()
            && let Ok(c) = session.apply_tools_reload(*tools, tool_slots)
        {
            merge(&mut change, c);
        }
        if (self.view.ready || self.discard) && self.task.is_none() && self.incoming.is_none() {
            if self.view.ready && !self.transition && !self.discard && self.conflict.is_none() && self.install.is_none()
                && let Some(op) = self.brush_ops.pop_front()
            {
                self.observe_state(session, now, true);
                let m = self.manager.clone();
                self.run_quietly(async move {
                    let history_step = op.history_step_id();
                    let reject = |error, tools| Ok(Outcome::BrushOpRejected { error, history_step, tools });
                    if m.dirty() && let Err(error) = m.flush().await { return reject(error, None); }
                    let language = m.localization().language();
                    match m.apply_structural_op(StructuralOp::Brush { op, language }, now).await {
                        Ok(StructuralOpResult::Brush { receipt, .. }) => match m.reload_tools().await {
                            Ok(tools) => Ok(Outcome::BrushOpAccepted { receipt, tools, reload_failed: false }),
                            Err(_) => Ok(Outcome::BrushOpAccepted { receipt, tools: None, reload_failed: true }),
                        },
                        Err(error) => reject(error, m.reload_tools().await.ok().flatten()),
                    }
                });
            } else if self.close_after_task && self.renew.is_none() && self.releases.is_empty()
                && self.preferences.is_none() && self.preference_edits.is_empty()
            {
                merge(&mut change, self.reject_queued_brush_ops(session));
                let discard = self.discard || (!self.terminating && (self.conflict.is_some() || self.view.owner_lost));
                let m = self.manager.clone();
                self.run(async move {
                    if discard {
                        let _ = m.release_owner().await;
                    } else {
                        m.close().await?;
                    }
                    Ok(Outcome::Closed)
                });
            } else if self.view.ready && !self.transition && !self.suspended && self.tools_reload_retry {
                self.tools_reload_retry = false;
                let m = self.manager.clone();
                self.run_quietly(async move {
                    Ok(match m.reload_tools().await {
                        Ok(tools) => Outcome::ToolsReloadRetried { tools, error: None },
                        Err(error) => Outcome::ToolsReloadRetried { tools: None, error: Some(error) },
                    })
                });
            } else if self.view.ready
                && !self.transition
                && !self.suspended
                && self.conflict.is_none()
                && self.contended.is_none()
                && self.manager.lease_valid(now)
                && self.manager.dirty()
                && self.preferences.is_none() && self.refreshed_editing.is_none()
                && self.view.error.is_none()
                && (now.saturating_sub(self.last_edit) >= 250
                    || now.saturating_sub(self.last_observed) >= 2000)
            {
                self.last_observed = now;
                let m = self.manager.clone();
                self.run_quietly(async move {
                    m.save_once().await.map(|()| Outcome::Done).map_err(|e| {
                        if e.known == Some(WorkspaceRefusal::ThisItemChangedInAnotherWindow) {
                            StoreError::known(ErrorKind::Conflict, WorkspaceRefusal::ThisWorkspaceChangedWhileTheWindowWasSuspended)
                        } else { e }
                    })
                });
            }
        }
        if self.task.is_none()
            && self.incoming.is_none()
            && self.install.is_none()
            && !self.terminating
            && let Some((target_workspace, input)) = self.queued.take()
        {
            let is_switch = matches!(input, WorkspaceInput::Switch { .. });
            match self.input_for_workspace(session, target_workspace, input, now) {
                Ok(c) => merge(&mut change, c),
                Err(e) => {
                    self.set_error(e);
                    if is_switch {
                        merge(&mut change, session.refuse_phone_workspace_switch());
                    }
                }
            }
        }
        if self.view.ready && self.task.is_none() && self.incoming.is_none() && !self.transition && !self.suspended
            && session.require_workspace_idle().is_ok()
            && let Some((editing, baseline, generation)) = self.refreshed_editing.take()
        {
            let current = session.editing_state();
            match session.adopted_editing(*editing).map_err(StoreError::invalid)
                .and_then(|remote| self.manager.refresh_editing(Box::new(remote), baseline, generation, current.clone())) {
                Ok(editing) if editing != current => match session.apply_external_editing_state(editing) {
                    Ok(c) => merge(&mut change, c),
                    Err(error) => self.set_error(StoreError::invalid(error)),
                },
                Ok(_) => {},
                Err(error) => self.set_error(error),
            }
        }
        if presentation_changed {
            self.present(now);
            if self.view.page.is_some()
                && self.view.prompt.is_none()
                && self
                    .view
                    .selected
                    .as_ref()
                    .is_some_and(|id| !self.view.rows.iter().any(|row| &row.id == id))
            {
                match self.select(session, None, now) {
                    Ok(c) => merge(&mut change, c),
                    Err(error) => self.set_error(error),
                }
            }
        }
        // Autosave acknowledgements do not change menus. Reconfiguring them
        // during a resize refreshes command state and invalidates retained tool
        // controls. Publish actual catalog changes only at an idle boundary.
        self.apply_pending_binding(session, &mut change);
        self.view.interrupted = self.interrupted.len();
        self.publish_flags();
        merge(&mut change, session.set_workspace_attention(self.view.needs_attention()));
        change
    }
}

#[cfg(test)]
#[path = "controller_localization_tests.rs"]
mod localization_tests;

#[cfg(test)]
mod lifetime_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct UnusedStore;
    impl WorkspaceStore for UnusedStore {
        async fn execute(&self,_:StoreRequest)->Result<StoreResponse> { panic!("Unused store"); }
    }

    #[test]
    fn dropping_controller_disarms_retained_storage_wakers() {
        let calls=Arc::new(AtomicUsize::new(0));let observed=calls.clone();
        let controller=WorkspaceController::new_localized(UnusedStore,Platform::Windows,0,
            layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
            Arc::new(move|| {observed.fetch_add(1,Ordering::SeqCst);}));
        let retained=Waker::from(Arc::new(Signal {ready:AtomicBool::new(false),wake:controller.wake.clone()}));
        retained.wake_by_ref();assert_eq!(calls.load(Ordering::SeqCst),1);
        drop(controller);
        std::thread::spawn(move||retained.wake()).join().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst),1);
    }

    #[derive(Clone, Default)]
    struct TestDbStore(std::rc::Rc<std::cell::RefCell<crate::BrowserDatabase>>);
    impl WorkspaceStore for TestDbStore {
        async fn execute(&self, request: StoreRequest) -> Result<StoreResponse> {
            self.0.borrow_mut().execute(request, 1000)
        }
    }

    #[test]
    fn phone_workspace_switch_commits_and_refuses_through_controller() {
        let store = TestDbStore::default();
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let mut controller = WorkspaceController::new_localized(
            store.clone(),
            Platform::Ios,
            1000,
            loc.clone(),
            Arc::new(|| {}),
        );
        let mut host = layer_host::NativeHost::new(Platform::Ios).unwrap();
        let mut now = 1001;
        for _ in 0..8 {
            controller.tick(&mut host.session, now);
            now += 10;
        }
        assert!(controller.view.ready);
        let initial_id = controller.view.id.clone().unwrap();
        let switcher = controller.manager.binding().unwrap().switcher;
        let from_index = switcher.iter().position(|c| c.id == initial_id).unwrap();
        let target_index = switcher.iter().position(|c| c.id != initial_id).unwrap();
        let target_id = switcher[target_index].id.clone();

        host.session
            .dispatch(UiAction::Phone {
                action: layer_ui::PhoneAction::BeginWorkspaceSwitch {
                    target: target_id.clone(),
                    adoption_serial: None,
                },
            })
            .unwrap();
        let seq = host.session.state().phone.pending_workspace_switch.as_ref().unwrap().seq;
        let mut commit_change = UiChange::default();
        for _ in 0..16 {
            merge(&mut commit_change, controller.tick(&mut host.session, now));
            now += 10;
        }
        assert_eq!(controller.view.id.as_deref(), Some(target_id.as_str()));
        assert!(host.session.state().phone.pending_workspace_switch.is_none());
        assert_ne!(commit_change.regions & layer_ui::regions::LAYOUT, 0);
        assert_eq!(
            host.session.state().phone.last_workspace_switch,
            Some(layer_ui::PhoneWorkspaceSwitchEvent {
                seq,
                from_index,
                target_index,
                outcome: layer_ui::PhoneWorkspaceSwitchOutcome::Committed,
            })
        );

        let mut peer = WorkspaceController::new_localized(
            store,
            Platform::Ios,
            now,
            loc,
            Arc::new(|| {}),
        );
        let mut peer_host = layer_host::NativeHost::new(Platform::Ios).unwrap();
        for _ in 0..8 {
            peer.tick(&mut peer_host.session, now);
            now += 10;
        }
        let claimed_by_peer = peer.view.id.clone().unwrap();
        assert_ne!(claimed_by_peer, target_id);
        let claimed_index = controller
            .manager
            .binding()
            .unwrap()
            .switcher
            .iter()
            .position(|c| c.id == claimed_by_peer)
            .unwrap();

        host.session
            .dispatch(UiAction::Phone {
                action: layer_ui::PhoneAction::BeginWorkspaceSwitch {
                    target: claimed_by_peer,
                    adoption_serial: None,
                },
            })
            .unwrap();
        let refused_seq = host.session.state().phone.pending_workspace_switch.as_ref().unwrap().seq;
        let mut refuse_change = UiChange::default();
        for _ in 0..16 {
            merge(&mut refuse_change, controller.tick(&mut host.session, now));
            now += 10;
        }
        assert_eq!(controller.view.id.as_deref(), Some(target_id.as_str()));
        assert!(host.session.state().phone.pending_workspace_switch.is_none());
        assert_ne!(refuse_change.regions & layer_ui::regions::LAYOUT, 0);
        assert_eq!(
            host.session.state().phone.last_workspace_switch,
            Some(layer_ui::PhoneWorkspaceSwitchEvent {
                seq: refused_seq,
                from_index: target_index,
                target_index: claimed_index,
                outcome: layer_ui::PhoneWorkspaceSwitchOutcome::Refused,
            })
        );
    }
}
