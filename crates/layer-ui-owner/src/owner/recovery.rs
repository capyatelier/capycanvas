use super::{OwnerRuntime, OwnerSender, WindowCloseState};
use crate::capy_app::CapyUiEvent;
use crate::owner_state::OwnerMsg;
use ctk_runtime::services::FileHandle;
use ctk_runtime::state::{Delivery, ShellCmd, UiMsg};
use layer_host::recovery::{Capture, Notice, RecoverySession, Restored, SessionLayout};
use layer_host::session_stores::SessionStores;
use layer_ui::session_recovery::{RecoveryStep, RestoreCause, RestoreChoice, RestoreTicket, SessionDrawing};
use layer_ui::{DestinationFingerprint, UiSession};

type RestoreOutcome = Result<Option<(Box<Restored>, Option<DestinationFingerprint>)>, String>;
use layer_ui_kit::components::header::overlays::{RecoveryOffer, RecoveryPrompt};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use ctk_runtime::platform::JobLane;
use std::sync::{Arc, Mutex};

enum Job {
    Next(Vec<String>),
    Attempt(String, Vec<String>),
    End(RestoreTicket, Result<u64, String>, Vec<String>),
    EndUnsaved(RestoreTicket, Vec<String>),
    Choose(String, RestoreChoice, Vec<String>),
    DiscardSetAside(PathBuf),
    Checkpoint {
        live: Vec<SessionDrawing>,
        active: u64,
        clean_exit: bool,
        captures: Vec<Capture>,
    },
    Close { binding: u64, key: String },
}

pub(crate) enum Done {
    Opened {
        stores: Result<SessionStores, String>,
        set_aside: Vec<Notice>,
        unreadable: Vec<Notice>,
        refused: Option<String>,
        active_key: Option<String>,
        saved_keys: Vec<String>,
    },
    Step(RecoveryStep, Vec<String>),
    Restored(RestoreTicket, RestoreOutcome),
    Checkpointed { clean_exit: bool, result: Result<(), String> },
    Finished(Result<(), String>),
}

pub struct RecoveryReply(pub(crate) Done);
impl RecoveryReply {
    pub(super) fn opens_drawing(&self) -> bool { matches!(self.0, Done::Restored(..)) }
}

enum Prompt { Drawing(String), SetAside(PathBuf) }

struct HeldRecovery {
    id: u64,
    key: String,
    capture: layer_ui::SessionCapture,
    stamp: layer_ui::SessionStamp,
}

pub(super) struct OwnerRecovery {
    lane: JobLane,
    window: Session,
    owner: OwnerSender,
    stores: Option<SessionStores>,
    jobs: usize,
    restoring: bool,
    prompt: Option<(u64, Prompt)>,
    serial: u64,
    set_aside: VecDeque<Notice>,
    installed: BTreeSet<u64>,
    closed: BTreeSet<u64>,
    held: BTreeMap<u64, HeldRecovery>,
    next_held_id: u64,
    next_checkpoint: web_time::Instant,
    closing: bool,
    last_error: Option<String>,
    active_key: Option<String>,
    saved_keys: Vec<String>,
    active_recovered_tab: Option<u64>,
    launch_notified: bool,
    adopted: Option<u64>,
    waiting: Option<RecoveryReply>,
    opens: Vec<FileHandle>,
}

#[cfg(test)]
impl OwnerRecovery {
    pub(super) fn is_ready(&self) -> bool {
        self.stores.is_some()
    }

    pub(super) fn is_idle(&self) -> bool {
        !self.restoring && self.jobs == 0
    }

    pub(super) fn is_current(&self, id: u64, stamp: &layer_ui::SessionStamp) -> bool {
        self.stores.as_ref().is_some_and(|stores| stores.is_current(id, stamp))
    }
}

async fn work(window: &mut dyn RecoverySession, owner: &OwnerSender, job: Job) {
    let send = |done| owner.send(OwnerMsg::Recovery(RecoveryReply(done)));
    let step = |window: &mut dyn RecoverySession, live: &[String], error: Option<String>| {
        let step = window.next(&live.iter().map(String::as_str).collect::<Vec<_>>());
        Done::Step(step, error.into_iter().chain(window.take_warnings()).collect())
    };
    match job {
        Job::Next(live) => send(step(window, &live, None)),
        Job::Attempt(key, live) => match window.begin(&key).await {
            Ok(ticket) => {
                let restored = window.restore(&ticket).await.map(|restored| restored.map(|restored| {
                    let observed = observe_restored_destination(&restored.restore.state);
                    (Box::new(restored), observed)
                }));
                send(Done::Restored(ticket, restored));
            }
            Err(error) => send(step(window, &live, Some(error))),
        },
        Job::End(ticket, result, live) => {
            let ended = window.end(&ticket, result).await.err();
            send(step(window, &live, ended));
        }
        Job::EndUnsaved(ticket, live) => {
            let ended = window.end_unsaved(&ticket).await.err();
            send(step(window, &live, ended));
        }
        Job::Choose(key, choice, live) => {
            let chosen = window.choose(&key, choice).await.err();
            send(step(window, &live, chosen));
        }
        Job::DiscardSetAside(path) => send(Done::Finished(window.discard_set_aside(&path).await)),
        Job::Checkpoint { live, active, clean_exit, captures } => {
            send(Done::Checkpointed { clean_exit, result: window.checkpoint(live, active, clean_exit, captures).await });
        }
        Job::Close { binding, key } => {
            let closed = window.close(&key).await;
            window.stores().release_binding(binding);
            send(Done::Finished(closed));
        }
    }
}

fn observe_restored_destination(state: &layer_ui::SessionDocumentState) -> Option<DestinationFingerprint> {
    let location = state.location.as_ref().filter(|loc| super::requests::is_local_location(loc))?;
    let expected = state.destination.as_ref()?;
    match layer_host::gallery::LocalFiles::default().observe(&super::requests::location_path(location), Some(expected.bytes.saturating_add(1))) {
        layer_ui::FileObservation::Present(fp) => Some(fp),
        _ => None,
    }
}

type Session = Arc<Mutex<Option<Box<dyn RecoverySession>>>>;

fn taken(session: &Session) -> Option<Box<dyn RecoverySession>> { session.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() }

fn returned(session: &Session, window: Box<dyn RecoverySession>) { *session.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(window); }

impl OwnerRecovery {
    pub(super) fn spawn(lane: JobLane, sessions: PathBuf, layout: SessionLayout, owner: OwnerSender) -> Result<Self, String> {
        let window: Session = Arc::default();
        let (opened, sender) = (window.clone(), owner.clone());
        let started = lane.spawn(Box::new(move || Box::pin(async move {
            let Some(opening) = layer_host::recovery::open(&sessions, layout).await else { return };
            let done = match opening {
                Ok((window, opening)) => {
                    let stores = window.stores().clone();
                    let (active_key, saved_keys) = (window.active_key(), window.saved_keys());
                    returned(&opened, window);
                    Done::Opened {
                        stores: Ok(stores),
                        set_aside: opening.set_aside,
                        unreadable: opening.unreadable,
                        refused: opening.refused,
                        active_key,
                        saved_keys,
                    }
                }
                Err(failure) => Done::Opened {
                    stores: Err(failure.error),
                    set_aside: failure.opening.set_aside,
                    unreadable: failure.opening.unreadable,
                    refused: None,
                    active_key: None,
                    saved_keys: Vec::new(),
                },
            };
            sender.send(OwnerMsg::Recovery(RecoveryReply(done)));
        }) as std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>));
        if !started { return Err("Session recovery could not start".into()); }
        Ok(Self {
            lane, window, owner, stores: None, jobs: 1, restoring: true, prompt: None, serial: 0, set_aside: VecDeque::new(), installed: BTreeSet::new(),
            closed: BTreeSet::new(), held: BTreeMap::new(), next_held_id: layer_ui::session_recovery::MAX_SESSION_DRAWING_ID, next_checkpoint: web_time::Instant::now() + interval(), closing: false, last_error: None,
            active_key: None, saved_keys: Vec::new(), active_recovered_tab: None, launch_notified: false, adopted: None, waiting: None, opens: Vec::new(),
        })
    }

    fn send(&mut self, job: Job) -> bool {
        let (window, owner) = (self.window.clone(), self.owner.clone());
        let queued = self.lane.spawn(Box::new(move || Box::pin(async move {
            let Some(mut session) = taken(&window) else { return };
            work(session.as_mut(), &owner, job).await;
            returned(&window, session);
        }) as std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>));
        self.jobs += usize::from(queued);
        queued
    }

    pub(super) fn checkpoint_due(&self) -> Option<web_time::Instant> {
        (self.stores.is_some() && self.jobs == 0 && !self.restoring && !self.closing).then_some(self.next_checkpoint)
    }

    pub(super) fn checkpointed(&self, now: web_time::Instant) -> bool {
        self.jobs == 0 && self.checkpoint_due().is_none_or(|due| due > now)
    }
}

fn interval() -> std::time::Duration { std::time::Duration::from_millis(SessionStores::checkpoint_interval_ms()) }

fn prompt_cause(cause: RestoreCause) -> Option<String> {
    match cause { RestoreCause::Failed(cause) => Some(cause), RestoreCause::Interrupted { previous } => previous }
}

impl OwnerRuntime {
    pub(super) fn start_recovery(&mut self, owner: OwnerSender) {
        let sessions = layer_host::recovery::sessions(self.services.storage_roots().ok().flatten().as_ref());
        let Some((sessions, layout)) = sessions.zip(SessionLayout::released(self.services.platform())) else { return };
        let lane = match self.loop_host.job_lane("capy-recovery") {
            Ok(lane) => lane,
            Err(error) => return eprintln!("capy-owner recovery unavailable: {error}"),
        };
        match OwnerRecovery::spawn(lane, sessions, layout, owner) {
            Ok(recovery) => self.recovery = Some(recovery),
            Err(error) => eprintln!("capy-owner recovery unavailable: {error}"),
        }
    }

    fn recovery_placeholder(&self) -> Option<u64> {
        (self.drawing_tabs.startup_replaceable && self.drawing_tabs.order().len() == 1 && !self.session.state().document_file.modified)
            .then(|| self.drawing_tabs.selected())
    }

    fn recovery_key(&self, id: u64) -> Option<String> {
        let stores = self.recovery.as_ref()?.stores.as_ref()?;
        stores.bindings().into_iter().find(|(bound, _)| *bound == id).map(|(_, store)| store.key().to_owned())
    }

    fn restored_tab_after(&self, key: &str) -> Option<u64> {
        let saved = &self.recovery.as_ref()?.saved_keys;
        let index = |key: &str| saved.iter().position(|saved| saved == key);
        let position = index(key);
        self.drawing_tabs.order().iter().copied().find(|&id| self.recovery_key(id).and_then(|key| index(&key)) > position)
    }

    pub(super) fn recovery_live_keys(&self) -> Vec<String> {
        self.drawing_tabs
            .order()
            .iter()
            .filter_map(|&id| self.recovery_key(id))
            .chain(
                self.recovery
                    .as_ref()
                    .into_iter()
                    .flat_map(|recovery| recovery.held.values().map(|held| held.key.clone())),
            )
            .collect()
    }

    fn surface_recovery_error(&mut self, error: String) {
        let Some(recovery) = self.recovery.as_mut() else { return };
        if recovery.last_error.as_ref() == Some(&error) { return; }
        recovery.last_error = Some(error.clone());
        self.surface_host_error(error);
    }

    pub(super) fn surface_close_recovery_error(&mut self, error: Option<String>) {
        let cause = error
            .or_else(|| self.recovery.as_ref().and_then(|recovery| recovery.last_error.clone()))
            .unwrap_or_else(|| layer_ui::document_recovery_unavailable(&self.localization, "Session recovery is not ready"));
        if let Some(recovery) = self.recovery.as_mut() {
            recovery.last_error = Some(cause.clone());
        }
        self.surface_host_error(cause);
    }

    fn set_recovery_prompt(&mut self, offer: Option<(Prompt, RecoveryOffer)>) {
        let Some(recovery) = self.recovery.as_mut() else { return };
        let prompt = offer.map(|(prompt, offer)| {
            recovery.serial += 1;
            recovery.prompt = Some((recovery.serial, prompt));
            Arc::new(RecoveryPrompt { serial: recovery.serial, offer })
        });
        if prompt.is_none() { recovery.prompt = None; }
        let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::SessionRecovery(prompt), Delivery::BeforeRender));
    }

    pub(super) fn open_files(&mut self, files: Vec<FileHandle>) {
        match self.recovery.as_mut().filter(|recovery| !recovery.launch_notified) {
            Some(recovery) => recovery.opens.extend(files),
            None if files.is_empty() => {}
            None => self.requests.classify_files(files, None),
        }
    }

    fn restoring_waits(&self) -> bool { self.close_state == WindowCloseState::Open && self.has_pending_document_request() }

    pub(super) fn resume_restoring(&mut self) {
        if self.restoring_waits() { return; }
        let open = self.close_state == WindowCloseState::Open;
        let Some(recovery) = self.recovery.as_mut() else { return };
        if let Some(reply) = recovery.waiting.take() {
            recovery.owner.send(OwnerMsg::Recovery(reply));
        } else if open && recovery.restoring && recovery.jobs == 0 && recovery.prompt.is_none() && recovery.stores.is_some() {
            let live = self.recovery_live_keys();
            if let Some(recovery) = self.recovery.as_mut() { recovery.send(Job::Next(live)); }
        }
    }

    pub(super) fn on_recovery(&mut self, reply: RecoveryReply) {
        let waits = reply.opens_drawing() && self.restoring_waits();
        let Some(recovery) = self.recovery.as_mut() else { return };
        if waits { recovery.waiting = Some(reply); return; }
        recovery.jobs -= 1;
        match reply.0 {
            Done::Opened { stores, set_aside, unreadable, refused, active_key, saved_keys } => {
                recovery.set_aside.extend(set_aside);
                recovery.active_key = active_key;
                recovery.saved_keys = saved_keys;
                match stores {
                    Ok(stores) => {
                        recovery.stores = Some(stores);
                        let live = self.recovery_live_keys();
                        if let Some(recovery) = self.recovery.as_mut() { recovery.send(Job::Next(live)); }
                    }
                    Err(error) => {
                        recovery.restoring = false;
                        self.surface_recovery_error(layer_ui::document_recovery_unavailable(&self.localization, &error));
                        self.finish_gallery_recovery_launch();
                    }
                }
                for notice in unreadable {
                    eprintln!("capy-owner recovery: {}: {}", notice.path.display(), notice.error);
                }
                if let Some(refused) = refused { self.surface_recovery_error(layer_ui::document_recovery_unavailable(&self.localization, &refused)); }
                self.show_next_set_aside();
            }
            Done::Step(step, warnings) => {
                for warning in warnings { eprintln!("capy-owner recovery: {warning}"); }
                self.advance_recovery(step);
            }
            Done::Restored(ticket, restored) => {
                let live = self.recovery_live_keys();
                let job = match restored {
                    Ok(None) => Job::EndUnsaved(ticket, live),
                    Ok(Some((restored, observed))) if self.close_state == WindowCloseState::Open => {
                        let result = self.adopt_recovered(*restored, observed);
                        let live = if result.is_ok() { self.recovery_live_keys() } else { live };
                        Job::End(ticket, result, live)
                    }
                    Ok(Some(_)) => Job::End(ticket, Err(layer_ui::bootstrap_view(&self.localization).editor_closed.to_string()), live),
                    Err(cause) => Job::End(ticket, Err(cause), live),
                };
                if let Some(recovery) = self.recovery.as_mut() { recovery.send(job); }
            }
            Done::Checkpointed { clean_exit, result } => {
                if clean_exit {
                    recovery.closing = false;
                    let error = result.err();
                    if self.close_state == WindowCloseState::AwaitingRecoveryCheckpoint {
                        self.close_after_capture(error);
                    } else if let Some(error) = error {
                        eprintln!("capy-owner recovery: {error}");
                    }
                } else if let Err(error) = result {
                    self.surface_recovery_error(error);
                }
            }
            Done::Finished(result) => {
                if let Err(error) = result { self.surface_recovery_error(error); }
            }
        }
    }

    fn advance_recovery(&mut self, step: RecoveryStep) {
        let live = self.recovery_live_keys();
        let open = self.close_state == WindowCloseState::Open;
        let Some(recovery) = self.recovery.as_mut() else { return };
        match step {
            RecoveryStep::Attempt(drawing) if open => { recovery.send(Job::Attempt(drawing.key, live)); }
            RecoveryStep::Choose(mut choices) if open && !choices.is_empty() => {
                let (drawing, cause) = choices.remove(0);
                self.set_recovery_prompt(Some((Prompt::Drawing(drawing.key), RecoveryOffer::Drawing { cause: prompt_cause(cause) })));
                self.finish_gallery_recovery_launch();
            }
            RecoveryStep::Attempt(_) | RecoveryStep::Choose(_) if !open => {}
            _ => {
                recovery.restoring = false;
                self.finish_gallery_recovery_launch();
                self.show_next_set_aside();
            }
        }
    }

    fn finish_gallery_recovery_launch(&mut self) {
        let (target_tab, files) = {
            let Some(recovery) = self.recovery.as_mut() else { return };
            if recovery.launch_notified {
                return;
            }
            recovery.launch_notified = true;
            (recovery.active_recovered_tab, std::mem::take(&mut recovery.opens))
        };
        if self.gallery.launch_pending()
            && let Some(target) = target_tab
            && target != self.drawing_tabs.selected()
            && let Err(error) = self.select_drawing_tab_without_flush(&target.to_string())
        {
            eprintln!("capy-owner recovery: {error}");
        }
        if target_tab.is_none() {
            self.open_gallery_without_launch_drawing();
        }
        self.gallery.settle_launch();
        self.open_files(files);
    }

    fn show_next_set_aside(&mut self) {
        let Some(recovery) = self.recovery.as_mut() else { return };
        if recovery.restoring || recovery.prompt.is_some() || self.close_state != WindowCloseState::Open { return; }
        let Some(notice) = recovery.set_aside.pop_front() else { return };
        self.set_recovery_prompt(Some((Prompt::SetAside(notice.path), RecoveryOffer::SetAside)));
    }

    pub(super) fn answer_recovery(&mut self, serial: u64, choice: RestoreChoice) {
        let live = self.recovery_live_keys();
        let Some(recovery) = self.recovery.as_mut() else { return };
        let Some((_, prompt)) = recovery.prompt.take_if(|(shown, _)| *shown == serial) else { return };
        match prompt {
            Prompt::Drawing(key) => { recovery.send(Job::Choose(key, choice, live)); }
            Prompt::SetAside(path) => if choice == RestoreChoice::Discard { recovery.send(Job::DiscardSetAside(path)); },
        }
        self.set_recovery_prompt(None);
        self.show_next_set_aside();
    }

    fn adopt_recovered(&mut self, restored: Restored, observed: Option<DestinationFingerprint>) -> Result<u64, String> {
        let Restored { drawing, restore, recovered } = restored;
        let project = restore.document().clone();
        self.release_canvas_input();
        let intent = self.canvas_switch_intent();
        let transition = self.retire_for_switch(intent);
        let renderer = self.spawn_worker_for_color(project.composition().color, transition)?;
        let mut session = UiSession::from_project_localized_boxed(renderer, project, None, self.physical_extent(), self.services.platform(), self.localization.clone())?;
        let restored = session.restore_session(*restore, recovered, observed)?;
        session.defer_publication(restored);
        if self.gallery.is_enabled()
            && session.state().document_file.location.is_none()
            && !session.state().document_file.origin.is_gallery()
        {
            let upgraded = session.set_document_origin(layer_ui::gallery::DocumentOrigin::GalleryPending)?;
            session.defer_publication(upgraded);
        }
        session.renderer_mut().finish_startup_catalog()?;
        let inherited = session.inherit_restored_window_state(&self.session)?;
        session.defer_publication(inherited);
        session.renderer_mut().geometry = Some(self.geometry());
        session.renderer_mut().present_frames = true;
        let before = self.restored_tab_after(&drawing.key);
        let front = self.recovery_placeholder().is_none().then(|| self.drawing_tabs.selected())
            .filter(|front| self.recovery.as_ref().is_some_and(|recovery| !recovery.launch_notified && recovery.adopted != Some(*front)));
        self.drawing_tabs.adopt_session(&mut self.session, session, false, before);
        let live = self.drawing_tabs.selected();
        self.register_adopted_gallery_tab(live);
        self.finish_active_session_swap(super::SwapPublish::Canvas)?;
        let recovery = self.recovery.as_mut().ok_or("Session recovery stopped")?;
        if recovery.active_key.as_deref() == Some(drawing.key.as_str()) {
            recovery.active_recovered_tab = Some(live);
        }
        recovery.stores.as_ref().ok_or("Session recovery stopped")?.install_storage(live, &self.session)?;
        recovery.installed.insert(live);
        recovery.closed.remove(&live);
        recovery.adopted = Some(live);
        if let Some(front) = front { self.select_drawing_tab_without_flush(&front.to_string())?; }
        Ok(live)
    }

    fn recovery_captures(&mut self, clean_exit: bool) -> Result<(Vec<SessionDrawing>, u64, Vec<Capture>), String> {
        let placeholder = self.recovery_placeholder();
        let selected = self.drawing_tabs.selected();
        let order = self.drawing_tabs.order().to_vec();
        let recovery = self.recovery.as_mut().ok_or("Session recovery stopped")?;
        let stores = recovery.stores.clone().ok_or("Session recovery is not ready")?;
        let (mut live, mut captures) = (Vec::new(), Vec::new());
        for id in order {
            if Some(id) == placeholder || recovery.closed.contains(&id) { continue; }
            let Some(session) = self.drawing_tabs.session_for(&self.session, id) else { continue };
            if recovery.installed.insert(id) && let Err(error) = stores.install_storage(id, session) {
                recovery.installed.remove(&id);
                eprintln!("capy-owner recovery: {error}");
                if clean_exit && recovery.last_error.is_none() { recovery.last_error = Some(error); }
                continue;
            }
            let drawing = SessionDrawing { id, key: stores.bind(id, None)?.key().to_owned() };
            let stamp = session.session_stamp();
            let due = match stores.checkpoint_due(id, stamp.clone(), clean_exit || self.backgrounded) {
                Err(_) if !clean_exit => false,
                due => due?,
            };
            if !session.recovery_document().busy && (due || (clean_exit && stores.is_current(id, &stamp))) {
                let captured = session.capture_session().and_then(|capture| {
                    let context = (due && id == selected).then(|| session.engine().backend().capture_context()).transpose()?;
                    Ok((capture, context))
                });
                match captured {
                    Ok((capture, context)) => {
                        let prepare = context.map(|context| Box::pin(async move {
                            let context = context.resolve().await?;
                            Ok(Box::new(move |capture: &mut layer_ui::SessionCapture| layer_canvas_host::render_thread::install_context(context, capture.artwork_mut()))
                                as layer_host::session_stores::CaptureInstall)
                        }) as layer_host::session_stores::CapturePreparation);
                        captures.push(Capture { drawing: drawing.clone(), capture, stamp, prepare });
                    }
                    Err(error) => {
                        eprintln!("capy-owner recovery: {error}");
                        if clean_exit && recovery.last_error.is_none() { recovery.last_error = Some(error); }
                    }
                }
            }
            live.push(drawing);
        }
        for held in recovery.held.values() {
            let drawing = SessionDrawing { id: held.id, key: held.key.clone() };
            let current = stores.is_current(held.id, &held.stamp);
            if !current || clean_exit {
                captures.push(Capture {
                    drawing: drawing.clone(),
                    capture: held.capture.clone(),
                    stamp: held.stamp.clone(),
                    prepare: None,
                });
            }
            live.push(drawing);
        }
        let active = if live.iter().any(|drawing| drawing.id == selected) {
            selected
        } else {
            live.first().map_or(0, |drawing| drawing.id)
        };
        Ok((live, active, captures))
    }

    pub(super) fn checkpoint_recovery(&mut self) {
        if self.close_state != WindowCloseState::Open || self.session.engine().has_active_stroke() { return; }
        let Some(recovery) = self.recovery.as_mut() else { return };
        recovery.next_checkpoint = web_time::Instant::now() + interval();
        match self.recovery_captures(false) {
            Ok((live, active, captures)) => if let Some(recovery) = self.recovery.as_mut() {
                recovery.send(Job::Checkpoint { live, active, clean_exit: false, captures });
            },
            Err(error) => eprintln!("capy-owner recovery: {error}"),
        }
    }

    pub(super) fn checkpoint_recovery_soon(&mut self) {
        let Some(recovery) = self.recovery.as_mut() else { return };
        if recovery.checkpoint_due().is_some() {
            self.checkpoint_recovery();
        } else {
            recovery.next_checkpoint = web_time::Instant::now();
        }
    }

    pub(super) fn sync_unsaved_work(&mut self) {
        let unsaved = self.unsaved_work();
        if unsaved != self.last_unsaved_work {
            self.last_unsaved_work = unsaved;
            self.shell.send(ShellCmd::SetUnsavedWork(unsaved));
            if self.save_unrecorded() { self.checkpoint_recovery_soon(); }
        }
    }

    fn save_unrecorded(&self) -> bool {
        let placeholder = self.recovery_placeholder();
        self.recovery.as_ref().and_then(|recovery| recovery.stores.as_ref()).is_some_and(|stores| {
            self.drawing_tabs.order().iter().filter(|&&id| Some(id) != placeholder).any(|&id| {
                self.drawing_tabs.session_for(&self.session, id).is_some_and(|session| stores.save_unrecorded(id, &session.session_stamp()))
            })
        })
    }

    pub(super) fn unsaved_work_without_copy(&self) -> bool {
        let closed = |id| self.recovery.as_ref().is_some_and(|recovery| recovery.closed.contains(&id));
        let stores = self.recovery.as_ref().and_then(|recovery| recovery.stores.as_ref());
        self.drawing_tabs.order().iter().filter(|&&id| !closed(id)).any(|&id| {
            self.drawing_tabs.session_for(&self.session, id).is_some_and(|session| {
                session.state().document_file.modified && (session.engine().has_stroke_outside_history()
                    || stores.is_none_or(|stores| !stores.is_current(id, &session.session_stamp())))
            })
        }) || self.recovery.as_ref().is_some_and(|recovery| {
            recovery.held.values().any(|held| {
                stores.is_none_or(|stores| !stores.is_current(held.id, &held.stamp))
            })
        })
    }

    fn unsaved_work(&self) -> bool {
        self.unsaved_work_without_copy() || self.save_unrecorded()
    }

    pub(super) fn begin_clean_exit(&mut self) -> Result<(), Option<String>> {
        let Some(recovery) = self.recovery.as_mut() else { return Err(None); };
        if recovery.stores.is_none() {
            return Err(recovery.last_error.clone());
        }
        recovery.last_error = None;
        if recovery.prompt.is_some() {
            self.set_recovery_prompt(None);
        }
        let (live, active, captures) = self.recovery_captures(true).map_err(Some)?;
        let Some(recovery) = self.recovery.as_mut() else { return Err(None); };
        if !recovery.send(Job::Checkpoint { live, active, clean_exit: true, captures }) {
            return Err(Some(layer_ui::document_recovery_unavailable(&self.localization, "Session recovery could not start")));
        }
        recovery.closing = true;
        Ok(())
    }

    pub(super) fn hold_closing_recovery(&mut self, id: u64) -> Option<u64> {
        let session = self.drawing_tabs.session_for(&self.session, id)?;
        let stamp = session.session_stamp();
        let capture = session.capture_session().ok()?;
        let recovery = self.recovery.as_mut()?;
        let stores = recovery.stores.clone()?;
        if recovery.installed.insert(id) && stores.install_storage(id, session).is_err() {
            recovery.installed.remove(&id);
            return None;
        }
        let key = stores.bind(id, None).ok()?.key().to_owned();
        let held_id = recovery.next_held_id;
        recovery.next_held_id = recovery.next_held_id.saturating_sub(1).max(1);
        recovery.installed.remove(&id);
        stores.transfer_binding(id, held_id);
        recovery.held.insert(held_id, HeldRecovery { id: held_id, key, capture, stamp });
        Some(held_id)
    }

    pub(super) fn update_held_recovery_gallery_save(
        &mut self,
        held_id: u64,
        origin: layer_ui::gallery::DocumentOrigin,
        location: Option<layer_ui::DocumentLocation>,
        fingerprint: DestinationFingerprint,
        saved_cp: u64,
    ) {
        let Some(held) = self.recovery.as_mut().and_then(|recovery| recovery.held.get_mut(&held_id)) else {
            return;
        };
        let checkpoint = held.stamp.checkpoint;
        for state in [&mut held.capture.state, &mut held.stamp.state] {
            state.gallery = Some(origin.clone());
            if let Some(location) = &location {
                state.location = Some(location.clone());
                state.unsaved_name = None;
            }
            state.destination = Some(fingerprint.clone());
            state.unpublished = false;
            state.recovered = false;
            if saved_cp != checkpoint {
                state.saved_checkpoint = saved_cp;
            } else {
                state.saved_rasters = Some(0);
            }
        }
        self.checkpoint_recovery_soon();
    }

    pub(super) fn release_held_recovery(&mut self, held_id: u64) {
        let Some(recovery) = self.recovery.as_mut() else { return };
        let Some(held) = recovery.held.remove(&held_id) else { return };
        drop(held.capture);
        recovery.send(Job::Close { binding: held_id, key: held.key });
    }

    #[cfg(test)]
    pub(super) fn held_recovery_current(&self) -> bool {
        let Some(recovery) = self.recovery.as_ref() else { return false };
        let Some(stores) = recovery.stores.as_ref() else { return false };
        !recovery.held.is_empty()
            && recovery.is_idle()
            && recovery
                .held
                .values()
                .all(|held| stores.is_current(held.id, &held.stamp))
    }

    #[cfg(test)]
    pub(super) fn held_recovery_count(&self) -> usize {
        self.recovery.as_ref().map_or(0, |recovery| recovery.held.len())
    }

    pub(super) fn take_recovered_tab(&mut self, id: u64, keep_out: bool) {
        let key = self.recovery_key(id);
        let Some(recovery) = self.recovery.as_mut() else { return };
        recovery.installed.remove(&id);
        if keep_out { recovery.closed.insert(id); }
        let (Some(stores), Some(key)) = (&recovery.stores, key) else { return };
        let binding = recovery.next_held_id;
        recovery.next_held_id = recovery.next_held_id.saturating_sub(1).max(1);
        stores.transfer_binding(id, binding);
        recovery.send(Job::Close { binding, key });
    }
}
