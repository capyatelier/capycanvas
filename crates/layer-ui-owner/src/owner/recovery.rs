use super::{OwnerRuntime, OwnerSender, SwapPublish, WindowCloseState, wall_now_ms};
use crate::capy_app::CapyUiEvent;
use crate::owner_state::OwnerMsg;
use ctk_runtime::platform::{JobLane, Outcome};
use ctk_runtime::services::FileHandle;
use ctk_runtime::state::{Delivery, ShellCmd, UiMsg};
use layer_host::recovery::{Capture, Notice, RecoverySession, ReopenQuery, Reopened, Restored, SessionLayout};
use layer_host::session_stores::{KeepCapture, SessionStores};
use layer_ui::gallery::DocumentOrigin;
use layer_core::package::session_store::Refusal;
use layer_ui::session_recovery::{MAX_SESSION_DRAWINGS, RecoveryStep, RestoreChoice, RestoreTicket, SessionDrawing};
use layer_ui::{DestinationFingerprint, DocumentLocation, SessionRestore};
use layer_ui_kit::components::header::overlays::{RecoveryOffer, RecoveryPrompt};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, atomic::{AtomicU64, AtomicUsize, Ordering}};

type RestoreOutcome = Result<Option<(Box<Restored>, Option<DestinationFingerprint>)>, Refusal>;

pub(crate) enum PendingOpen { Path(Box<super::OpenedPath>), Gallery(Box<super::gallery::PendingGalleryOpen>) }

pub(super) struct PreparedPutAway { tab_id: u64, capture: Arc<layer_ui::SessionCapture>, file: DestinationFingerprint, at_ms: u64 }

pub(super) struct PreparedHeldRecovery { tab_id: u64, key: String, capture: layer_ui::SessionCapture, stamp: layer_ui::SessionStamp }

struct ReopenGuard(Arc<AtomicUsize>);
impl ReopenGuard {
    fn new(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self(counter)
    }
}
impl Drop for ReopenGuard {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::AcqRel); }
}

enum AfterEnd { Next(Vec<String>), Done }

enum Job {
    Next(Vec<String>),
    Attempt(String, Vec<String>),
    Copy(String, Vec<String>),
    End { ticket: RestoreTicket, result: Result<u64, Refusal>, after: AfterEnd },
    EndUnsaved { ticket: RestoreTicket, after: AfterEnd },
    Choose(String, RestoreChoice, Vec<String>),
    DiscardSetAside(PathBuf),
    Checkpoint {
        live: Vec<SessionDrawing>,
        active: u64,
        clean_exit: bool,
        captures: Vec<Capture>,
    },
    Close { binding: u64, key: String },
    Settle(String),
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
    Copied { key: String, restore: Box<SessionRestore>, listed: Vec<String> },
    Checkpointed { clean_exit: bool, result: Result<(), String> },
    Reopened(PendingOpen, Option<Reopened>, Option<String>),
    Finished(Result<(), String>),
    Lost { error: String, window_lost: bool },
}

enum LaneJob { Work(Job), Reopen { query: ReopenQuery, active: Option<(Arc<AtomicU64>, u64)> } }
enum LaneReply { Done(Done), Reopened(Option<Reopened>), Missing }

pub struct RecoveryReply(pub(crate) Done);
impl RecoveryReply {
    pub(super) fn opens_drawing(&self) -> bool { matches!(self.0, Done::Restored(..) | Done::Copied { .. }) }
    pub(super) fn leaves_drawing(&self) -> bool { self.opens_drawing() || matches!(self.0, Done::Reopened(..)) }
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
    pending_reopens: Arc<AtomicUsize>,
    owner: OwnerSender,
    stores: Option<SessionStores>,
    jobs: usize,
    restoring: bool,
    prompt: Option<(u64, Prompt)>,
    serial: u64,
    set_aside: VecDeque<Notice>,
    installed: BTreeSet<u64>,
    held: BTreeMap<u64, HeldRecovery>,
    next_held_id: u64,
    last_put_away: u64,
    next_checkpoint: u64,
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

    pub(super) fn drop_window(&self) {
        let _ = taken(&self.window);
    }

    pub(super) fn take_window(&self) -> Option<Box<dyn RecoverySession>> {
        taken(&self.window)
    }

    pub(super) fn replace_window(&self, mut session: Box<dyn RecoverySession>) {
        session.set_sweep_yield(self.pending_reopens.clone());
        returned(&self.window, session);
    }

    pub(super) fn replace_window_and_stores(&mut self, session: Box<dyn RecoverySession>) {
        self.stores = Some(session.stores().clone());
        self.installed.clear();
        self.replace_window(session);
    }

    pub(super) fn pending_reopens(&self) -> usize {
        self.pending_reopens.load(Ordering::Acquire)
    }

    pub(super) fn stores(&self) -> Option<&SessionStores> {
        self.stores.as_ref()
    }

    pub(super) fn outstanding_jobs(&self) -> usize {
        self.jobs
    }

    pub(super) fn has_window(&self) -> bool {
        !is_empty(&self.window)
    }

    pub(super) fn has_waiting(&self) -> bool {
        self.waiting.is_some()
    }
}

async fn work(window: &mut dyn RecoverySession, job: Job) -> Done {
    let step = |window: &mut dyn RecoverySession, live: &[String], error: Option<String>| {
        let step = window.next(&live.iter().map(String::as_str).collect::<Vec<_>>());
        Done::Step(step, error.into_iter().chain(window.take_warnings()).collect())
    };
    match job {
        Job::Next(live) => step(window, &live, None),
        Job::Attempt(key, live) => match window.begin(&key).await {
            Ok(ticket) => {
                let restored = window.restore(&ticket).await.map(|restored| restored.map(|restored| {
                    let observed = observe_restored_destination(&restored.restore.state);
                    (Box::new(restored), observed)
                }));
                Done::Restored(ticket, restored)
            }
            Err(error) => step(window, &live, Some(error)),
        },
        Job::Copy(key, live) => match window.copy(&key).await {
            Ok(restore) => Done::Copied { key, restore, listed: window.saved_keys() },
            Err(error) => step(window, &live, Some(error)),
        },
        Job::End { ticket, result, after } => {
            let ended = window.end(&ticket, result).await;
            match after { AfterEnd::Next(live) => step(window, &live, ended.err()), AfterEnd::Done => Done::Finished(ended) }
        }
        Job::EndUnsaved { ticket, after } => {
            let ended = window.end_unsaved(&ticket).await;
            match after { AfterEnd::Next(live) => step(window, &live, ended.err()), AfterEnd::Done => Done::Finished(ended) }
        }
        Job::Choose(key, choice, live) => {
            let chosen = window.choose(&key, choice).await.err();
            step(window, &live, chosen)
        }
        Job::DiscardSetAside(path) => Done::Finished(window.discard_set_aside(&path).await),
        Job::Checkpoint { live, active, clean_exit, captures } => {
            Done::Checkpointed { clean_exit, result: window.checkpoint(live, active, clean_exit, captures).await }
        }
        Job::Close { binding, key } => {
            let closed = window.close(&key).await;
            window.stores().release_binding(binding);
            Done::Finished(closed)
        }
        Job::Settle(key) => Done::Finished(window.settle(Some(&key)).await.and_then(|warning| warning.map_or(Ok(()), Err))),
    }
}

fn observe_restored_destination(state: &layer_ui::SessionDocumentState) -> Option<DestinationFingerprint> {
    let path = state.location.as_ref()?.local_path()?;
    let expected = state.destination.as_ref()?;
    match layer_host::gallery::LocalFiles::default().observe(&path, Some(expected.bytes.saturating_add(1))) {
        layer_ui::FileObservation::Present(fp) => Some(fp),
        _ => None,
    }
}

type Session = Arc<Mutex<Option<Box<dyn RecoverySession>>>>;

fn taken(session: &Session) -> Option<Box<dyn RecoverySession>> { session.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() }

fn returned(session: &Session, window: Box<dyn RecoverySession>) { *session.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(window); }

fn is_empty(session: &Session) -> bool { session.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_none() }

fn open_failed(error: String, opening: layer_host::recovery::Opening) -> Done {
    Done::Opened { stores: Err(error), set_aside: opening.set_aside, unreadable: opening.unreadable, refused: None, active_key: None, saved_keys: Vec::new() }
}

impl OwnerRecovery {
    pub(super) fn spawn(lane: JobLane, sessions: PathBuf, layout: SessionLayout, owner: OwnerSender, now_ns: u64) -> Self {
        let window: Session = Arc::default();
        let pending_reopens = Arc::new(AtomicUsize::new(0));
        let (opened, sender, yield_counter) = (window.clone(), owner.clone(), pending_reopens.clone());
        lane.request_async(|| false, move || async move {
            match layer_host::recovery::open(&sessions, layout).await {
                Some(Ok((mut window, opening))) => {
                    window.set_sweep_yield(yield_counter);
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
                Some(Err(failure)) => open_failed(failure.error, failure.opening),
                None => open_failed("Session recovery is unavailable".into(), Default::default()),
            }
        }, move |outcome| {
            let done = match outcome {
                Outcome::Done(done) => done,
                Outcome::Failed(error) => open_failed(error, Default::default()),
                Outcome::Cancelled => open_failed("Session recovery stopped".into(), Default::default()),
            };
            sender.send(OwnerMsg::Recovery(RecoveryReply(done)));
        });
        Self {
            lane, window, pending_reopens, owner, stores: None, jobs: 1, restoring: true, prompt: None, serial: 0, set_aside: VecDeque::new(), installed: BTreeSet::new(),
            held: BTreeMap::new(), next_held_id: layer_ui::session_recovery::MAX_SESSION_DRAWING_ID, last_put_away: u64::MAX, next_checkpoint: now_ns.saturating_add(interval_ns()), closing: false, last_error: None,
            active_key: None, saved_keys: Vec::new(), active_recovered_tab: None, launch_notified: false, adopted: None, waiting: None, opens: Vec::new(),
        }
    }

    fn alloc_held_id(&mut self) -> u64 {
        let id = self.next_held_id;
        self.next_held_id = self.next_held_id.saturating_sub(1).max(1);
        id
    }

    fn submit(&mut self, job: LaneJob, open: Option<PendingOpen>) {
        self.jobs += 1;
        let reopen_guard = matches!(job, LaneJob::Reopen { .. }).then(|| ReopenGuard::new(self.pending_reopens.clone()));
        let (cutoff, window, owner) = (self.last_put_away, self.window.clone(), self.owner.clone());
        let check = window.clone();
        self.lane.request_async(|| false, move || async move {
            let _reopen_guard = reopen_guard;
            if let LaneJob::Reopen { active: Some((cur, id)), .. } = &job && cur.load(Ordering::Acquire) != *id { return LaneReply::Reopened(None); }
            let Some(mut session) = taken(&window) else { return LaneReply::Missing; };
            session.set_put_away_cutoff(cutoff);
            let reply = match job {
                LaneJob::Work(job) => LaneReply::Done(work(session.as_mut(), job).await),
                LaneJob::Reopen { query, active } => LaneReply::Reopened(match session.reopen(query).await {
                    Some(r) if active.is_some_and(|(cur, id)| cur.load(Ordering::Acquire) != id) => { let _ = session.end_unsaved(&r.ticket).await; None }
                    other => other,
                }),
            };
            returned(&window, session);
            reply
        }, move |outcome| {
            let err = |o: Outcome<LaneReply>| match o { Outcome::Failed(e) => e, _ => "Session recovery stopped".into() };
            let done = match (open, outcome) {
                (Some(open), Outcome::Done(LaneReply::Reopened(r))) => Done::Reopened(open, r, None),
                (Some(open), Outcome::Done(_)) => Done::Reopened(open, None, None),
                (Some(open), other) => Done::Reopened(open, None, is_empty(&check).then(|| err(other))),
                (None, Outcome::Done(LaneReply::Done(done))) => done,
                (None, Outcome::Done(_)) => Done::Lost { error: "Session recovery stopped".into(), window_lost: true },
                (None, other) => Done::Lost { error: err(other), window_lost: is_empty(&check) },
            };
            owner.send(OwnerMsg::Recovery(RecoveryReply(done)));
        });
    }

    fn send(&mut self, job: Job) { self.submit(LaneJob::Work(job), None); }

    pub(super) fn commit_put_away(&mut self, prepared: PreparedPutAway) -> Result<(), String> {
        let stores = self.stores.clone().ok_or("Session recovery is not ready")?;
        let held_id = self.alloc_held_id();
        let keep = KeepCapture { capture: prepared.capture, file: prepared.file, at_ms: prepared.at_ms };
        let key = stores.put_away(prepared.tab_id, held_id, keep)?;
        self.installed.remove(&prepared.tab_id);
        self.last_put_away = held_id;
        self.send(Job::Settle(key));
        Ok(())
    }

    pub(super) fn checkpoint_due(&self) -> Option<u64> {
        (self.stores.is_some() && self.jobs == 0 && !self.restoring && !self.closing).then_some(self.next_checkpoint)
    }

    pub(super) fn checkpointed(&self, now_ns: u64) -> bool {
        self.jobs == 0 && self.checkpoint_due().is_none_or(|due| due > now_ns)
    }
}

fn interval_ns() -> u64 { SessionStores::checkpoint_interval_ms().saturating_mul(1_000_000) }

impl OwnerRuntime {
    pub(super) fn start_recovery(&mut self, owner: OwnerSender) {
        let sessions = layer_host::recovery::sessions(self.services.storage_roots().ok().flatten().as_ref());
        let Some((sessions, layout)) = sessions.zip(SessionLayout::released(self.services.platform())) else { return };
        let lane = match self.loop_host.job_lane("capy-recovery") {
            Ok(lane) => lane,
            Err(error) => return eprintln!("capy-owner recovery unavailable: {error}"),
        };
        self.recovery = Some(OwnerRecovery::spawn(lane, sessions, layout, owner, self.now_ns()));
    }

    fn recovery_placeholder(&self) -> Option<u64> {
        (self.drawing_tabs.startup_replaceable && self.drawing_tabs.order().len() == 1 && self.session.is_startup_drawing())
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
                    Ok(None) => Job::EndUnsaved { ticket, after: AfterEnd::Next(live) },
                    Ok(Some((restored, observed))) if self.close_state == WindowCloseState::Open => {
                        let result = self.adopt_recovered(*restored, observed);
                        let live = if result.is_ok() { self.recovery_live_keys() } else { live };
                        Job::End { ticket, result: result.map_err(Refusal::from), after: AfterEnd::Next(live) }
                    }
                    Ok(Some(_)) => Job::End { ticket, result: Err(layer_ui::bootstrap_view(&self.localization).editor_closed.to_string().into()), after: AfterEnd::Next(live) },
                    Err(cause) => Job::End { ticket, result: Err(cause), after: AfterEnd::Next(live) },
                };
                if let Some(recovery) = self.recovery.as_mut() { recovery.send(job); }
            }
            Done::Copied { key, restore, listed } if self.close_state == WindowCloseState::Open => {
                let adopted = self.adopt_copy(&key, *restore, &listed);
                let live = self.recovery_live_keys();
                let job = match adopted {
                    Ok(tab) => { self.show_adopted_gallery_tab(tab); Job::Choose(key, RestoreChoice::Copy, live) }
                    Err(error) => { self.surface_recovery_error(error); Job::Next(live) }
                };
                if let Some(recovery) = self.recovery.as_mut() { recovery.send(job); }
            }
            Done::Copied { .. } => {}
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
            Done::Reopened(open, reopened, lost) => {
                let lost = lost.filter(|_| recovery.stores.is_some());
                if lost.is_some() { recovery.stores = None; (recovery.restoring, recovery.closing) = (false, false); }
                let reopened = reopened.filter(|r| if self.close_state == WindowCloseState::Open && !self.window_close_queued { true } else { self.cancel_reopened(r.ticket.clone()); false });
                self.deliver_pending_open(open, reopened);
                if let Some(error) = lost { self.on_recovery_lost(layer_ui::document_recovery_unavailable(&self.localization, &error), false); }
            }
            Done::Finished(result) => if let Err(error) = result { self.surface_recovery_error(error); },
            Done::Lost { error, window_lost } => self.on_recovery_lost(error, window_lost),
        }
        if self.close_state == WindowCloseState::AwaitingSessionCapture { self.advance_window_close(); }
    }

    fn on_recovery_lost(&mut self, error: String, window_lost: bool) {
        let silent = window_lost && self.recovery.as_ref().is_none_or(|r| r.stores.is_none());
        if let Some(recovery) = self.recovery.as_mut() {
            if window_lost { recovery.stores = None; }
            (recovery.restoring, recovery.closing) = (false, false);
        }
        if !silent { self.surface_recovery_error(if window_lost { layer_ui::document_recovery_unavailable(&self.localization, &error) } else { error }); }
        self.finish_gallery_recovery_launch();
        if self.close_state == WindowCloseState::AwaitingRecoveryCheckpoint {
            self.close_after_capture(self.recovery.as_ref().and_then(|r| r.last_error.clone()));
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
                self.set_recovery_prompt(Some((Prompt::Drawing(drawing.key), RecoveryOffer::Drawing(cause))));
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
            Prompt::Drawing(key) => recovery.send(if choice == RestoreChoice::Copy { Job::Copy(key, live) } else { Job::Choose(key, choice, live) }),
            Prompt::SetAside(path) => if choice == RestoreChoice::Discard { recovery.send(Job::DiscardSetAside(path)); },
        }
        self.set_recovery_prompt(None);
        self.show_next_set_aside();
    }

    fn adopt_copy(&mut self, key: &str, restore: SessionRestore, listed: &[String]) -> Result<u64, String> {
        let placeholder = self.recovery_placeholder();
        let unlisted = self.recovery_live_keys().iter().filter(|key| !listed.contains(key)).count()
            + self.drawing_tabs.order().iter().filter(|&&id| Some(id) != placeholder && self.recovery_key(id).is_none()).count();
        if listed.len() + unlisted >= MAX_SESSION_DRAWINGS { return Err("Too many session drawings".into()); }
        let drawing = SessionDrawing { id: 0, key: key.to_owned() };
        self.adopt_recovered(Restored { drawing, restore: Box::new(restore.into_copy(&self.localization)), recovered: false }, None)
    }

    fn adopt_recovered(&mut self, restored: Restored, observed: Option<DestinationFingerprint>) -> Result<u64, String> {
        let Restored { drawing, restore, recovered } = restored;
        let project = restore.document().clone();
        let gallery_enabled = self.gallery.is_enabled();
        let session = self.build_session_for_project(project, None, |session, current| {
            let restored = session.restore_session(*restore, recovered, observed)?;
            session.defer_publication(restored);
            if gallery_enabled
                && session.state().document_file.location.is_none()
                && !session.state().document_file.origin.is_gallery()
            {
                let upgraded = session.set_document_origin(DocumentOrigin::GalleryPending)?;
                session.defer_publication(upgraded);
            }
            let inherited = session.inherit_restored_window_state(current)?;
            session.defer_publication(inherited);
            Ok(())
        })?;
        let before = self.restored_tab_after(&drawing.key);
        let front = self.recovery_placeholder().is_none().then(|| self.drawing_tabs.selected())
            .filter(|front| self.recovery.as_ref().is_some_and(|recovery| !recovery.launch_notified && recovery.adopted != Some(*front)));
        self.drawing_tabs.adopt_session(&mut self.session, session, false, before);
        let live = self.drawing_tabs.selected();
        self.register_adopted_gallery_tab(live);
        self.finish_active_session_swap(SwapPublish::Canvas);
        if let Some(recovery) = self.recovery.as_mut() {
            if recovery.active_key.as_deref() == Some(drawing.key.as_str()) { recovery.active_recovered_tab = Some(live); }
            if let Some(stores) = recovery.stores.clone() {
                match stores.install_storage(live, &self.session) { Ok(_) => { recovery.installed.insert(live); } Err(e) => eprintln!("capy-owner recovery: {e}") }
            }
            recovery.adopted = Some(live);
        }
        if let Some(front) = front && let Err(error) = self.select_drawing_tab_without_flush(&front.to_string()) { self.surface_host_error(error); }
        Ok(live)
    }

    pub(super) fn adopt_opened_project(&mut self, project: layer_core::Document, reopened: Option<Reopened>, fingerprint: Option<DestinationFingerprint>, location: Option<DocumentLocation>, origin: DocumentOrigin, publish: SwapPublish) -> Result<([u32; 2], u64), String> {
        if let Some((mut reopened, fp)) = reopened.and_then(|r| match fingerprint { Some(fp) => Some((r, fp)), None => { self.cancel_reopened(r.ticket); None } }) {
            reopened.restore.apply_opened_file(fp.clone(), location, origin, None)
                .inspect_err(|_| self.cancel_reopened(reopened.ticket.clone()))?;
            let doc = reopened.restore.document().clone();
            let size = doc.composition().size;
            let session = self.build_session_for_project(doc, None, |s, cur| {
                let restored = s.restore_session(*reopened.restore, false, Some(fp))?;
                s.defer_publication(restored);
                let inherited = s.inherit_window_and_tools(cur)?;
                s.defer_publication(inherited);
                Ok(())
            }).inspect_err(|_| self.cancel_reopened(reopened.ticket.clone()))?;
            let live = self.adopt_built_session(session, false);
            if let Some(recovery) = self.recovery.as_mut() {
                if let Some(stores) = recovery.stores.clone() && stores.install_storage(live, &self.session).is_ok() { recovery.installed.insert(live); }
                recovery.send(Job::End { ticket: reopened.ticket, result: Ok(live), after: AfterEnd::Done });
            }
            self.finish_active_session_swap(publish);
            self.checkpoint_recovery_soon();
            return Ok((size, live));
        }
        Ok((self.adopt_project(project, location, false, publish)?, self.drawing_tabs.selected()))
    }

    fn recovery_captures(&mut self, clean_exit: bool) -> Result<(Vec<SessionDrawing>, u64, Vec<Capture>), String> {
        let placeholder = self.recovery_placeholder();
        let selected = self.drawing_tabs.selected();
        let order = self.drawing_tabs.order().to_vec();
        let recovery = self.recovery.as_mut().ok_or("Session recovery stopped")?;
        let stores = recovery.stores.clone().ok_or("Session recovery is not ready")?;
        let (mut live, mut captures) = (Vec::new(), Vec::new());
        for id in order {
            if Some(id) == placeholder { continue; }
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
                match session.capture_session() {
                    Ok(capture) => captures.push(Capture { drawing: drawing.clone(), capture, stamp }),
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
        let now_ns = self.now_ns();
        let Some(recovery) = self.recovery.as_mut() else { return };
        recovery.next_checkpoint = now_ns.saturating_add(interval_ns());
        match self.recovery_captures(false) {
            Ok((live, active, captures)) => if let Some(recovery) = self.recovery.as_mut() {
                recovery.send(Job::Checkpoint { live, active, clean_exit: false, captures });
            },
            Err(error) => eprintln!("capy-owner recovery: {error}"),
        }
    }

    pub(super) fn checkpoint_recovery_soon(&mut self) {
        let now_ns = self.now_ns();
        let Some(recovery) = self.recovery.as_mut() else { return };
        if recovery.checkpoint_due().is_some() {
            self.checkpoint_recovery();
        } else {
            recovery.next_checkpoint = now_ns;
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
        let stores = self.recovery.as_ref().and_then(|recovery| recovery.stores.as_ref());
        self.drawing_tabs.order().iter().any(|&id| {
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

    pub(super) fn recovery_busy(&self) -> bool { self.recovery.as_ref().is_some_and(|recovery| recovery.jobs > 0) }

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
        recovery.send(Job::Checkpoint { live, active, clean_exit: true, captures });
        recovery.closing = true;
        Ok(())
    }

    fn capture_for_hold(&mut self, id: u64) -> Result<Option<(String, layer_ui::SessionCapture, layer_ui::SessionStamp)>, String> {
        let Some(session) = self.drawing_tabs.session_for(&self.session, id) else { return Ok(None); };
        let Some(recovery) = self.recovery.as_mut() else { return Ok(None); };
        let Some(stores) = recovery.stores.clone() else { return Ok(None); };
        if recovery.installed.insert(id) && let Err(error) = stores.install_storage(id, session) {
            recovery.installed.remove(&id);
            return Err(error);
        }
        Ok(Some((stores.bind(id, None)?.key().to_owned(), session.capture_session()?, session.session_stamp())))
    }

    #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Shared single-threaded Wasm ownership preserves the native Arc contract"))]
    pub(super) fn prepare_put_away(&mut self, id: u64) -> Result<Option<PreparedPutAway>, String> {
        let Some(session) = self.drawing_tabs.session_for_mut(&mut self.session, id) else { return Ok(None); };
        let Some(file) = session.saved_for_away() else { return Ok(None); };
        let Some((_, capture, _)) = self.capture_for_hold(id)? else { return Ok(None); };
        Ok(Some(PreparedPutAway { tab_id: id, capture: Arc::new(capture), file, at_ms: wall_now_ms() }))
    }

    pub(super) fn commit_put_away(&mut self, prepared: PreparedPutAway) -> Result<(), String> { self.recovery.as_mut().ok_or("Session recovery stopped")?.commit_put_away(prepared) }

    pub(super) fn stop_for_reopen(&mut self, query: Option<ReopenQuery>, open: PendingOpen, active: Option<(Arc<AtomicU64>, u64)>) {
        if let Some(query) = query && self.close_state == WindowCloseState::Open && !self.window_close_queued
            && let Some(recovery) = self.recovery.as_mut() {
            recovery.submit(LaneJob::Reopen { query, active }, Some(open));
        } else {
            self.deliver_pending_open(open, None);
        }
    }

    pub(super) fn cancel_reopened(&mut self, ticket: RestoreTicket) {
        if let Some(recovery) = self.recovery.as_mut() { recovery.send(Job::EndUnsaved { ticket, after: AfterEnd::Done }); }
    }

    fn deliver_pending_open(&mut self, open: PendingOpen, reopened: Option<Reopened>) {
        match open {
            PendingOpen::Path(opened) => self.finish_opened_path(*opened, reopened),
            PendingOpen::Gallery(pending) => self.finish_gallery_open(*pending, reopened),
        }
    }

    pub(super) fn prepare_closing_recovery(&mut self, id: u64) -> Option<PreparedHeldRecovery> {
        let (key, capture, stamp) = self.capture_for_hold(id).ok()??;
        Some(PreparedHeldRecovery { tab_id: id, key, capture, stamp })
    }

    pub(super) fn commit_closing_recovery(&mut self, prepared: PreparedHeldRecovery) -> Option<u64> {
        let recovery = self.recovery.as_mut()?;
        let held_id = recovery.alloc_held_id();
        recovery.stores.as_ref()?.transfer_binding(prepared.tab_id, held_id).ok()?;
        recovery.installed.remove(&prepared.tab_id);
        recovery.held.insert(held_id, HeldRecovery { id: held_id, key: prepared.key, capture: prepared.capture, stamp: prepared.stamp });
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

    pub(super) fn take_recovered_tab(&mut self, id: u64) {
        let key = self.recovery_key(id);
        let Some(recovery) = self.recovery.as_mut() else { return };
        recovery.installed.remove(&id);
        let (Some(stores), Some(key)) = (recovery.stores.clone(), key) else { return };
        let binding = recovery.alloc_held_id();
        match stores.transfer_binding(id, binding) {
            Ok(()) => recovery.send(Job::Close { binding, key }),
            Err(error) => eprintln!("capy-owner recovery close {key}: {error}"),
        }
    }
}
