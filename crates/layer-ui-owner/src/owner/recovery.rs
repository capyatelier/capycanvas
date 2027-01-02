use super::{Ending, OwnerRuntime, OwnerSender, SwapPublish, WindowCloseState, wall_now_ms};
use crate::capy_app::CapyUiEvent;
use crate::owner_state::OwnerMsg;
use ctk_runtime::platform::{JobLane, Outcome};
use ctk_runtime::services::FileHandle;
use ctk_runtime::state::{Delivery, ShellCmd, UiMsg};
use layer_host::gallery::{GalleryDecodedThumb, premultiply_rgba};
use layer_host::recovery::{Capture, Discarded, Notice, RecoverySession, ReopenQuery, Reopened, Restored, SessionLayout};
use layer_host::session_stores::{KeepCapture, SaveHold, SaveProof, SessionStores};
use layer_ui::gallery::{DocumentOrigin, GalleryDrawing, GalleryRef, GalleryThumb};
use layer_core::package::{preview::Preview, session_store::Refusal};
use layer_ui::session_recovery::{MAX_SESSION_DRAWINGS, RecoveryStep, RestoreChoice, RestoreTicket, SessionDrawing};
use layer_canvas_host::render_thread::{FrameBarrier, RenderWorker};
use layer_ui::{BeginSource, EditorStamp, LeaveProof, MessageId, Place, SessionRestore, UiSession};
use layer_ui_kit::components::header::overlays::{RecoveryOffer, RecoveryPrompt};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering}};

const NOT_READY: &str = "Session recovery is not ready";

type RestoreOutcome = Result<Option<Box<Restored>>, Refusal>;

pub(crate) enum PendingOpen { Path(Box<super::OpenedPath>), Gallery(Box<super::gallery::PendingGalleryOpen>) }

pub(super) enum Departure { Nothing, SavedOnly, Kept(KeepCapture), Discarded(EditorStamp) }

impl Departure {
    pub(super) fn take(self, tab: u64, session: &mut UiSession<RenderWorker>, recovery: Option<&mut OwnerRecovery>) -> Result<(), String> {
        match self {
            Self::Kept(keep) => return recovery.ok_or("Session recovery stopped")?.put_away(tab, keep, session),
            Self::Nothing => session.leave(LeaveProof::NothingOwed)?,
            Self::SavedOnly => session.leave(LeaveProof::SavedOnly)?,
            Self::Discarded(stamp) => session.leave(LeaveProof::Discarded(stamp))?,
        }
        recovery.map_or(Ok(()), |recovery| recovery.close_copy(tab))
    }
}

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
    Attempt { key: String, live: Vec<String>, shows: bool },
    Copy(String, Vec<String>),
    End { ticket: RestoreTicket, result: Result<u64, Refusal>, after: AfterEnd },
    EndUnsaved { ticket: RestoreTicket, after: AfterEnd },
    Choose(String, RestoreChoice, Vec<String>),
    DiscardSetAside(PathBuf),
    Discard { drawing: SessionDrawing, capture: Box<layer_ui::SessionCapture>, at_ms: u64 },
    ListDiscarded,
    ReadDiscardedPreview { entry: Discarded, thumb: GalleryThumb, bound: u32, job: super::gallery::ThumbJob },
    WriteDiscardedPreview { key: String, at_ms: u64, preview: Preview, cancel: Arc<AtomicBool> },
    RestoreDiscarded { copy: GalleryRef, id: u64, open: Vec<Option<String>>, localization: Arc<layer_ui::Localizer>, shows: bool },
    DeleteDiscarded(Vec<GalleryRef>),
    Checkpoint {
        live: Vec<SessionDrawing>,
        active: u64,
        clean_exit: bool,
        closing: bool,
        captures: Vec<Capture>,
    },
    Protect { id: super::requests::RequestId, hold: SaveHold, target: layer_ui::DoubtTarget, file: layer_ui::DestinationFingerprint, capture: Box<Capture> },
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
    Restored { ticket: RestoreTicket, restored: RestoreOutcome, shows: bool },
    Copied { key: String, restore: Box<SessionRestore>, listed: Vec<String> },
    Checkpointed { closing: bool, result: Result<(), String> },
    Protected { id: super::requests::RequestId, result: Result<Option<SaveProof>, String> },
    Reopened(PendingOpen, Option<Reopened>, Option<String>),
    Finished(Result<(), String>),
    Discarded { tab: u64, result: Result<GalleryRef, String> },
    ListedDiscarded(Result<Vec<Discarded>, String>),
    DiscardedPreviewRead { thumb: GalleryThumb, bound: u32, job: super::gallery::ThumbJob, result: Option<super::gallery::LoadedThumb> },
    DiscardedPreviewWritten { key: String, at_ms: u64, written: bool },
    DiscardedChanged(Result<(), String>),
    Lost { error: String, window_lost: bool },
}

enum LaneJob { Work(Job), Reopen { query: ReopenQuery, active: Option<(Arc<AtomicU64>, u64)> } }
enum LaneReply { Done(Done), Reopened(Option<Reopened>), Missing }

pub struct RecoveryReply(pub(crate) Done, pub(crate) bool);
impl RecoveryReply {
    pub(super) fn opens_drawing(&self) -> bool { matches!(self.0, Done::Restored { .. } | Done::Copied { .. }) }
    pub(super) fn leaves_drawing(&self) -> bool { self.opens_drawing() || matches!(self.0, Done::Reopened(..)) }
}

enum Prompt { Drawing(String), SetAside(PathBuf) }

type DiscardPreview = (String, u64, layer_core::ArtworkCapture, Option<FrameBarrier>);

pub(super) struct OwnerRecovery {
    lane: JobLane,
    preview_lane: Option<JobLane>,
    preview_cancel: Arc<AtomicBool>,
    window: Session,
    pending_reopens: Arc<AtomicUsize>,
    owner: OwnerSender,
    stores: Option<SessionStores>,
    jobs: usize,
    pub(super) restoring: bool,
    prompt: Option<(u64, Prompt)>,
    serial: u64,
    set_aside: VecDeque<Notice>,
    installed: BTreeSet<u64>,
    discarding: BTreeMap<u64, (EditorStamp, Option<DiscardPreview>)>,
    discarded: Vec<(String, GalleryRef)>,
    discarded_entries: HashMap<GalleryRef, Discarded>,
    refused: Vec<(u64, String)>,
    next_held_id: u64,
    last_put_away: u64,
    next_checkpoint: u64,
    closing: Option<Vec<layer_ui::SessionStamp>>,
    last_error: Option<String>,
    active_key: Option<String>,
    saved_keys: Vec<String>,
    active_recovered_tab: Option<u64>,
    launch_notified: bool,
    adopted: Option<u64>,
    waiting: VecDeque<RecoveryReply>,
    opens: Vec<FileHandle>,
}

#[cfg(test)]
impl OwnerRecovery {
    pub(super) fn is_idle(&self) -> bool {
        !self.restoring && self.jobs == 0
    }

    pub(super) fn replace_stores(&mut self, stores: SessionStores) {
        self.stores = Some(stores);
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

    pub(super) fn waiting(&self) -> usize {
        self.waiting.len()
    }
}

fn discarded_ref(entry: &Discarded) -> GalleryRef { GalleryRef::discarded(&entry.key, entry.at_ms) }

fn check_room(listed: &[String], open: &[Option<String>]) -> Result<(), String> {
    let unlisted = open.iter().filter(|key| key.as_ref().is_none_or(|key| !listed.contains(key))).count();
    if listed.len() + unlisted >= MAX_SESSION_DRAWINGS { return Err("Too many session drawings".into()); }
    Ok(())
}

async fn work(window: &mut dyn RecoverySession, job: Job) -> Done {
    let step = |window: &mut dyn RecoverySession, live: &[String], error: Option<String>| {
        let step = window.next(&live.iter().map(String::as_str).collect::<Vec<_>>());
        Done::Step(step, error.into_iter().chain(window.take_warnings()).collect())
    };
    match job {
        Job::Next(live) => step(window, &live, None),
        Job::Attempt { key, live, shows } => match window.begin(&key).await {
            Ok(ticket) => {
                let restored = window.restore(&ticket).await.map(|restored| restored.map(Box::new));
                Done::Restored { ticket, restored, shows }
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
            let chosen = match choice {
                RestoreChoice::Discard => window.discard(SessionDrawing { id: 0, key: key.clone() }, None, wall_now_ms()).await,
                _ => window.choose(&key, choice).await,
            };
            if choice == RestoreChoice::Retry && chosen.is_ok() { return Box::pin(work(window, Job::Attempt { key, live, shows: true })).await; }
            step(window, &live, chosen.err())
        }
        Job::DiscardSetAside(path) => Done::Finished(window.discard_set_aside(&path).await),
        Job::Discard { drawing, capture, at_ms } => {
            let (tab, discarded) = (drawing.id, GalleryRef::discarded(&drawing.key, at_ms));
            Done::Discarded { tab, result: window.discard(drawing, Some(*capture), at_ms).await.map(|()| discarded) }
        }
        Job::ListDiscarded => Done::ListedDiscarded(window.discarded().await),
        Job::ReadDiscardedPreview { entry, thumb, bound, job } => {
            let pixels = window.read_discarded_preview(&entry).await.ok().flatten().and_then(|preview| {
                let [width, height] = preview.size();
                super::gallery::fit_thumb(GalleryDecodedThumb { width, height, rgba: premultiply_rgba(preview.pixels()) }, bound)
            });
            let result = pixels.map(|pixels| super::gallery::LoadedThumb { pixels: Some(pixels), cache: None, size: None });
            Done::DiscardedPreviewRead { thumb, bound, job, result }
        }
        Job::WriteDiscardedPreview { key, at_ms, preview, cancel } => {
            let written = !cancel.load(Ordering::Acquire) && window.write_discarded_preview(&key, at_ms, &preview).await.unwrap_or(false);
            Done::DiscardedPreviewWritten { key, at_ms, written }
        }
        Job::RestoreDiscarded { copy, id, open, localization, shows } => {
            let restored = async {
                check_room(&window.saved_keys(), &open)?;
                let Some(entry) = window.discarded().await?.into_iter().find(|entry| discarded_ref(entry) == copy) else { return Ok(None) };
                window.restore_discarded(&entry, id, None, &localization).await.map(Some).map_err(|refusal| refusal.cause)
            }.await;
            match restored {
                Ok(Some(drawing)) => Box::pin(work(window, Job::Attempt { key: drawing.key, live: open.into_iter().flatten().collect(), shows })).await,
                unchanged => Done::DiscardedChanged(unchanged.map(|_| ())),
            }
        }
        Job::DeleteDiscarded(copies) => Done::DiscardedChanged(async {
            for entry in window.discarded().await? {
                if copies.contains(&discarded_ref(&entry)) { window.delete_discarded(&entry).await?; }
            }
            Ok(())
        }.await),
        Job::Checkpoint { live, active, clean_exit, closing, captures } => {
            Done::Checkpointed { closing, result: window.checkpoint(live, active, clean_exit, captures).await }
        }
        Job::Protect { id, hold, target, file, capture } => {
            Done::Protected { id, result: window.protect(hold, target, file, *capture).await }
        }
        Job::Close { binding, key } => {
            let closed = window.close(&key).await;
            window.stores().release_binding(binding);
            Done::Finished(closed)
        }
        Job::Settle(key) => Done::Finished(window.settle(Some(&key)).await.and_then(|warning| warning.map_or(Ok(()), Err))),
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
    pub(super) fn spawn(lane: JobLane, preview_lane: Option<JobLane>, sessions: PathBuf, layout: SessionLayout, owner: OwnerSender, now_ns: u64) -> Self {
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
            sender.send(OwnerMsg::Recovery(RecoveryReply(done, true)));
        });
        Self {
            lane, preview_lane, preview_cancel: Arc::new(AtomicBool::new(false)), window, pending_reopens, owner, stores: None, jobs: 1, restoring: true, prompt: None, serial: 0, set_aside: VecDeque::new(), installed: BTreeSet::new(), discarding: BTreeMap::new(), discarded: Vec::new(), discarded_entries: HashMap::new(), refused: Vec::new(),
            next_held_id: layer_ui::session_recovery::MAX_SESSION_DRAWING_ID, last_put_away: u64::MAX, next_checkpoint: now_ns.saturating_add(interval_ns()), closing: None, last_error: None,
            active_key: None, saved_keys: Vec::new(), active_recovered_tab: None, launch_notified: false, adopted: None, waiting: VecDeque::new(), opens: Vec::new(),
        }
    }

    fn alloc_held_id(&mut self) -> u64 {
        let id = self.next_held_id;
        self.next_held_id = self.next_held_id.saturating_sub(1).max(1);
        id
    }

    fn submit(&mut self, job: LaneJob, open: Option<PendingOpen>) {
        let counted = !matches!(job, LaneJob::Work(Job::ReadDiscardedPreview { .. } | Job::WriteDiscardedPreview { .. }));
        if counted { self.jobs += 1; }
        let reopen_guard = matches!(job, LaneJob::Reopen { .. }).then(|| ReopenGuard::new(self.pending_reopens.clone()));
        let (cutoff, window, owner) = (self.last_put_away, self.window.clone(), self.owner.clone());
        let check = window.clone();
        let discards = match &job { LaneJob::Work(Job::Discard { drawing, .. }) => Some(drawing.id), _ => None };
        let read_thumb = match &job { LaneJob::Work(Job::ReadDiscardedPreview { thumb, bound, job, .. }) => Some((thumb.clone(), *bound, *job)), _ => None };
        let writes_preview = matches!(job, LaneJob::Work(Job::WriteDiscardedPreview { .. }));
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
                (None, other) => match (discards, read_thumb, writes_preview, is_empty(&check)) {
                    (Some(tab), _, _, false) => Done::Discarded { tab, result: Err(err(other)) },
                    (_, Some((thumb, bound, job)), _, false) => Done::DiscardedPreviewRead { thumb, bound, job, result: None },
                    (_, _, true, false) => Done::DiscardedPreviewWritten { key: String::new(), at_ms: 0, written: false },
                    (_, _, _, window_lost) => Done::Lost { error: err(other), window_lost },
                },
            };
            owner.send(OwnerMsg::Recovery(RecoveryReply(done, counted)));
        });
    }

    pub(super) fn is_ready(&self) -> bool { self.stores.is_some() }
    pub(super) fn discarded_entry(&self, id: &GalleryRef) -> Option<&Discarded> { self.discarded_entries.get(id) }
    pub(super) fn read_discarded_preview(&mut self, entry: Discarded, thumb: GalleryThumb, bound: u32, job: super::gallery::ThumbJob) {
        self.send(Job::ReadDiscardedPreview { entry, thumb, bound, job });
    }
    pub(super) fn cancel_previews(&mut self) { layer_core::cancel(&self.preview_cancel); self.preview_lane = None; }

    fn send(&mut self, job: Job) { self.submit(LaneJob::Work(job), None); }

    fn key(&self, id: u64) -> Option<String> {
        self.stores.as_ref()?.bindings().into_iter().find(|(bound, _)| *bound == id).map(|(_, store)| store.key().to_owned())
    }

    fn bound(&mut self, id: u64, session: &UiSession<RenderWorker>) -> Result<String, String> {
        let stores = self.stores.as_ref().ok_or(NOT_READY)?;
        if !self.installed.contains(&id) {
            stores.install_storage(id, session)?;
            self.installed.insert(id);
        }
        Ok(stores.bind(id, None)?.key().to_owned())
    }

    fn unavailable(&self) -> bool { self.stores.is_none() && !self.restoring }
    pub(super) fn opening(&self) -> bool { self.stores.is_none() && self.restoring }

    fn close_copy(&mut self, id: u64) -> Result<(), String> {
        if let Some((stores, key)) = self.stores.clone().zip(self.key(id)) {
            let binding = self.alloc_held_id();
            stores.transfer_binding(id, binding)?;
            self.send(Job::Close { binding, key });
        }
        self.installed.remove(&id);
        Ok(())
    }

    fn put_away(&mut self, id: u64, keep: KeepCapture, session: &mut UiSession<RenderWorker>) -> Result<(), String> {
        let stores = self.stores.clone().ok_or("Session recovery is not ready")?;
        session.leave(LeaveProof::Kept(keep.capture.editor_stamp().clone()))?;
        let held_id = self.alloc_held_id();
        let key = stores.put_away(id, held_id, keep)?;
        self.installed.remove(&id);
        self.last_put_away = held_id;
        self.send(Job::Settle(key));
        Ok(())
    }

    pub(super) fn checkpoint_due(&self) -> Option<u64> {
        (self.stores.is_some() && self.jobs == 0 && !self.restoring && self.closing.is_none()).then_some(self.next_checkpoint)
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
        let preview_lane = self.loop_host.job_lane("capy-discard-preview").ok();
        self.recovery = Some(OwnerRecovery::spawn(lane, preview_lane, sessions, layout, owner, self.now_ns()));
    }

    fn recovery_placeholder(&self) -> Option<u64> {
        self.drawing_tabs.replaceable(&self.session).then(|| self.drawing_tabs.selected())
    }

    fn recovery_key(&self, id: u64) -> Option<String> {
        self.recovery.as_ref()?.key(id)
    }

    fn restored_tab_after(&self, key: &str) -> Option<u64> {
        let saved = &self.recovery.as_ref()?.saved_keys;
        let index = |key: &str| saved.iter().position(|saved| saved == key);
        let position = index(key);
        self.drawing_tabs.order().iter().copied().find(|&id| self.recovery_key(id).and_then(|key| index(&key)) > position)
    }

    fn open_keys(&self) -> Vec<Option<String>> {
        let placeholder = self.recovery_placeholder();
        self.drawing_tabs.order().iter().filter(|&&id| Some(id) != placeholder).map(|&id| self.recovery_key(id)).collect()
    }

    pub(super) fn recovery_live_keys(&self) -> Vec<String> {
        self.drawing_tabs
            .order()
            .iter()
            .filter_map(|&id| self.recovery_key(id))
            .collect()
    }

    fn surface_recovery_error(&mut self, error: String) {
        let Some(recovery) = self.recovery.as_mut() else { return };
        if recovery.last_error.as_ref() == Some(&error) { return; }
        recovery.last_error = Some(error.clone());
        self.surface_host_error(error);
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

    fn restoring_waits(&self) -> bool { !self.window_ends() && self.session.has_pending_document_request() }

    pub(super) fn resume_restoring(&mut self) {
        if self.restoring_waits() { return; }
        let open = self.close_state == WindowCloseState::Open;
        let Some(recovery) = self.recovery.as_mut() else { return };
        if let Some(reply) = recovery.waiting.pop_front() {
            recovery.owner.send(OwnerMsg::Recovery(reply));
        } else if open && recovery.restoring && recovery.jobs == 0 && recovery.prompt.is_none() && recovery.stores.is_some() {
            let live = self.recovery_live_keys();
            if let Some(recovery) = self.recovery.as_mut() { recovery.send(Job::Next(live)); }
        }
    }

    pub(super) fn on_recovery(&mut self, reply: RecoveryReply) {
        let (waits, ends) = (reply.opens_drawing() && self.restoring_waits(), self.window_ends());
        let Some(recovery) = self.recovery.as_mut() else { return };
        if waits { recovery.waiting.push_back(reply); return; }
        if reply.1 { recovery.jobs -= 1; }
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
            Done::Restored { ticket, restored, shows } => {
                let restoring = recovery.restoring;
                let live = self.recovery_live_keys();
                let job = match restored {
                    Ok(None) => Job::EndUnsaved { ticket, after: AfterEnd::Next(live) },
                    Ok(Some(restored)) if !ends => {
                        let result = self.adopt_recovered(*restored, shows);
                        if let Ok(tab) = result && shows && !restoring { self.show_adopted_gallery_tab(tab); }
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
            Done::Checkpointed { closing, result } => {
                if closing {
                    let copied = recovery.closing.take();
                    let error = result.err().or_else(|| recovery.last_error.take());
                    if self.close_state == WindowCloseState::Ends(Ending::Checkpoint) {
                        self.end_with_checkpoint(error, copied);
                    } else if let Some(error) = error {
                        eprintln!("capy-owner recovery: {error}");
                    }
                } else if let Err(error) = result {
                    self.surface_recovery_error(error);
                }
            }
            Done::Protected { id, result } => match result {
                Ok(Some(proof)) => {
                    if !self.requests.install_save_proof(id, proof) {
                        self.checkpoint_recovery_soon();
                    }
                }
                Ok(None) => {
                    if let Some(ask) = self.requests.saves.get_mut(&id).and_then(|save| save.ask.as_mut()) {
                        ask.sent = false;
                    }
                }
                Err(error) => {
                    eprintln!("capy-owner recovery: {error}");
                    self.reply_protect(id, Err(self.save_unprotected()));
                }
            },
            Done::Reopened(open, reopened, lost) => {
                let lost = lost.filter(|_| recovery.stores.is_some());
                if lost.is_some() { recovery.stores = None; (recovery.restoring, recovery.closing) = (false, None); }
                let reopened = reopened.filter(|r| if ends { self.cancel_reopened(r.ticket.clone()); false } else { true });
                self.deliver_pending_open(open, reopened);
                if let Some(error) = lost { self.on_recovery_lost(layer_ui::document_recovery_unavailable(&self.localization, &error), false); }
            }
            Done::Finished(result) => if let Err(error) = result { self.surface_recovery_error(error); },
            Done::Discarded { tab, result } => self.finish_discard(tab, result),
            Done::ListedDiscarded(listed) => self.show_discarded(listed),
            Done::DiscardedPreviewRead { thumb, bound, job, result } => self.finish_gallery_thumb(thumb, bound, job, result),
            Done::DiscardedPreviewWritten { key, at_ms, written } => if written && !self.window_ends() { self.retry_discarded_thumb(&GalleryRef::discarded(&key, at_ms)); },
            Done::DiscardedChanged(result) => if let Err(error) = result { self.surface_host_error(error); },
            Done::Lost { error, window_lost } => self.on_recovery_lost(error, window_lost),
        }
        self.poll_protect_asks();
    }

    fn on_recovery_lost(&mut self, error: String, window_lost: bool) {
        let silent = window_lost && self.recovery.as_ref().is_none_or(|r| r.stores.is_none());
        if let Some(recovery) = self.recovery.as_mut() {
            if window_lost { recovery.stores = None; recovery.discarded_entries.clear(); layer_core::cancel(&recovery.preview_cancel); }
            (recovery.restoring, recovery.closing) = (false, None);
        }
        if !silent { self.surface_recovery_error(if window_lost { layer_ui::document_recovery_unavailable(&self.localization, &error) } else { error.clone() }); }
        self.finish_gallery_recovery_launch();
        if self.close_state == WindowCloseState::Ends(Ending::Checkpoint) {
            self.end_with_checkpoint(self.recovery.as_ref().and_then(|r| r.last_error.clone()), None);
        }
        if self.recovery.as_ref().is_some_and(|recovery| recovery.stores.is_none()) {
            for tab in self.drawing_tabs.order().to_vec() { self.finish_discard(tab, Err(error.clone())); }
            self.list_discarded();
        }
        let unavailable = self.recovery.as_ref().is_none_or(OwnerRecovery::unavailable);
        let refused = self.save_unprotected();
        for save in self.requests.saves.values_mut() {
            if save.ask.as_ref().is_some_and(|ask| ask.sent)
                && let Some(ask) = save.ask.take()
            {
                let reply = if unavailable {
                    Ok(layer_host::gallery::WritePermit::without_storage())
                } else {
                    Err(refused.clone())
                };
                let _ = ask.reply.send(reply);
            }
        }
    }

    fn advance_recovery(&mut self, step: RecoveryStep) {
        let live = self.recovery_live_keys();
        let open = self.close_state == WindowCloseState::Open;
        let Some(recovery) = self.recovery.as_mut() else { return };
        match step {
            RecoveryStep::Attempt(drawing) if open => { recovery.send(Job::Attempt { key: drawing.key, live, shows: true }); }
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
                self.list_discarded();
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
            && let Err(error) = self.select_drawing_tab(&target.to_string())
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

    pub(super) fn room_beside(&self, listed: &[String]) -> Result<(), String> { check_room(listed, &self.open_keys()) }

    fn adopt_copy(&mut self, key: &str, restore: SessionRestore, listed: &[String]) -> Result<u64, String> {
        self.room_beside(listed)?;
        let drawing = SessionDrawing { id: 0, key: key.to_owned() };
        self.adopt_recovered(Restored { drawing, restore: Box::new(restore.into_copy(&self.localization)), recovered: false }, true)
    }

    fn adopt_recovered(&mut self, restored: Restored, shows: bool) -> Result<u64, String> {
        let Restored { drawing, restore, recovered } = restored;
        let project = restore.document().clone();
        let gallery_enabled = self.gallery.is_enabled();
        let session = self.build_session_for_project(project, BeginSource::Clean, |session, current| {
            let restored = session.restore_session(*restore, recovered, gallery_enabled)?;
            session.defer_publication(restored);
            let inherited = session.inherit_restored_window_state(current)?;
            session.defer_publication(inherited);
            Ok(())
        })?;
        let before = self.restored_tab_after(&drawing.key);
        let front = self.recovery_placeholder().is_none().then(|| self.drawing_tabs.selected())
            .filter(|front| !shows || self.recovery.as_ref().is_some_and(|recovery| !recovery.launch_notified && recovery.adopted != Some(*front)));
        let live = self.adopt_built_session(session, before);
        self.register_adopted_gallery_tab(live);
        self.finish_active_session_swap(SwapPublish::Canvas);
        if let Some(recovery) = self.recovery.as_mut() {
            if recovery.active_key.as_deref() == Some(drawing.key.as_str()) { recovery.active_recovered_tab = Some(live); }
            if let Err(error) = recovery.bound(live, &self.session) { eprintln!("capy-owner recovery: {error}"); }
            recovery.adopted = Some(live);
        }
        if let Some(front) = front && let Err(error) = self.select_drawing_tab(&front.to_string()) { self.surface_host_error(error); }
        Ok(live)
    }

    pub(super) fn adopt_opened_project(&mut self, project: layer_core::Document, reopened: Option<Reopened>, source: BeginSource, publish: SwapPublish) -> Result<([u32; 2], u64), String> {
        let bound = match &source {
            BeginSource::Bound { place, fingerprint } => Some((place.clone(), fingerprint.clone())),
            _ => None,
        };
        if let Some((mut reopened, (place, fp))) = reopened.and_then(|r| match bound { Some(b) => Some((r, b)), None => { self.cancel_reopened(r.ticket); None } }) {
            let (location, origin) = match place {
                Place::Outside(loc) => (Some(loc), DocumentOrigin::External),
                Place::Gallery { reference, path } => (path, DocumentOrigin::Gallery { folder: reference.folder, entry: reference.entry }),
            };
            reopened.restore.apply_opened_file(fp, location, origin, None)
                .inspect_err(|_| self.cancel_reopened(reopened.ticket.clone()))?;
            let doc = reopened.restore.document().clone();
            let size = doc.composition().size;
            let gallery_enabled = self.gallery.is_enabled();
            let session = self.build_session_for_project(doc, BeginSource::Clean, |s, cur| {
                let restored = s.restore_session(*reopened.restore, false, gallery_enabled)?;
                s.defer_publication(restored);
                let inherited = s.inherit_window_and_tools(cur)?;
                s.defer_publication(inherited);
                Ok(())
            }).inspect_err(|_| self.cancel_reopened(reopened.ticket.clone()))?;
            let live = self.adopt_built_session(session, None);
            if let Some(recovery) = self.recovery.as_mut() {
                let _ = recovery.bound(live, &self.session);
                recovery.send(Job::End { ticket: reopened.ticket, result: Ok(live), after: AfterEnd::Done });
            }
            self.finish_active_session_swap(publish);
            self.checkpoint_recovery_soon();
            return Ok((size, live));
        }
        Ok((self.adopt_project(project, source, false, publish)?, self.drawing_tabs.selected()))
    }

    fn recovery_captures(&mut self, clean_exit: bool) -> Result<(Vec<SessionDrawing>, u64, Vec<Capture>), String> {
        let placeholder = self.recovery_placeholder();
        let selected = self.drawing_tabs.selected();
        let order = self.drawing_tabs.order().to_vec();
        let recovery = self.recovery.as_mut().ok_or("Session recovery stopped")?;
        let stores = recovery.stores.clone().ok_or("Session recovery is not ready")?;
        let (mut live, mut captures) = (Vec::new(), Vec::new());
        let record_error = |recovery: &mut OwnerRecovery, error: String| {
            eprintln!("capy-owner recovery: {error}");
            if clean_exit && recovery.last_error.is_none() { recovery.last_error = Some(error); }
        };
        for id in order {
            if Some(id) == placeholder { continue; }
            let Some(session) = self.drawing_tabs.session_for(&self.session, id) else { continue };
            let key = match recovery.bound(id, session) {
                Ok(key) => key,
                Err(error) => { record_error(recovery, error); continue; }
            };
            let drawing = SessionDrawing { id, key };
            let stamp = session.session_stamp();
            let due = match stores.checkpoint_due(id, stamp.clone(), clean_exit || self.backgrounded) {
                Ok(due) => Some(due),
                Err(error) => {
                    if clean_exit { record_error(recovery, error); }
                    None
                }
            };
            if let Some(due) = due
                && !session.recovery_document().busy
                && (due || (clean_exit && stores.is_current(id, &stamp)))
            {
                match session.capture_session() {
                    Ok(capture) => {
                        let captured = Capture { drawing: drawing.clone(), capture, stamp };
                        let owner = session.engine().document().owner;
                        for (save_id, save) in &mut self.requests.saves {
                            if save_id.tab == id && save_id.drawing == owner {
                                save.newest = Some(captured.clone());
                            }
                        }
                        captures.push(captured);
                    }
                    Err(error) => record_error(recovery, error),
                }
            } else if clean_exit && due == Some(true) && session.recovery_document().busy {
                record_error(recovery, "Drawing was busy".into());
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

    fn save_unprotected(&self) -> String {
        self.localization.text(MessageId::DOCUMENTS_SAVE_UNPROTECTED).to_string()
    }

    fn reply_protect(&mut self, id: super::requests::RequestId, res: Result<layer_host::gallery::WritePermit, String>) {
        if let Some(ask) = self.requests.saves.get_mut(&id).and_then(|save| save.ask.take()) {
            let _ = ask.reply.send(res);
        }
    }

    pub(super) fn protect_save(&mut self, ask: super::requests::SaveAsk) {
        if let Some(save) = self.requests.saves.get_mut(&ask.id) {
            save.ask = Some(ask);
            self.poll_protect_asks();
        }
    }

    fn capture_for_save(recovery: &mut OwnerRecovery, tab: u64, session: &UiSession<RenderWorker>) -> Result<Capture, String> {
        let key = recovery.bound(tab, session)?;
        let stamp = session.session_stamp();
        Ok(Capture { drawing: SessionDrawing { id: tab, key }, capture: session.capture_session()?, stamp })
    }

    pub(super) fn poll_protect_asks(&mut self) {
        let unavailable = self.recovery.as_ref().is_none_or(OwnerRecovery::unavailable);
        let ids: Vec<_> = self.requests.saves.iter()
            .filter_map(|(&id, save)| (save.newest.is_none() || save.ask.as_ref().is_some_and(|ask| !ask.sent)).then_some(id))
            .collect();
        for id in ids {
            let waiting = self.requests.saves.get(&id).is_some_and(|save| save.ask.as_ref().is_some_and(|ask| !ask.sent));
            if waiting && unavailable {
                self.reply_protect(id, Ok(layer_host::gallery::WritePermit::without_storage()));
                continue;
            }
            let Some(stores) = self.recovery.as_ref().and_then(|recovery| recovery.stores.clone()) else { continue };
            let Some(session) = self.drawing_tabs.session_for(&self.session, id.tab)
                .filter(|session| session.engine().document().owner == id.drawing)
            else {
                if let Some(save) = self.requests.saves.get_mut(&id) { save.ask = None; }
                continue;
            };
            let Some(recovery) = self.recovery.as_mut() else { continue };
            let capture = if session.can_capture_session() {
                match Self::capture_for_save(recovery, id.tab, session) {
                    Ok(capture) => {
                        if let Some(save) = self.requests.saves.get_mut(&id) { save.newest = Some(capture.clone()); }
                        Ok(capture)
                    }
                    Err(error) if waiting => Err(error),
                    Err(_) => continue,
                }
            } else if waiting && let Some(saved) = self.requests.saves.get(&id).and_then(|save| save.newest.clone()) {
                Ok(saved)
            } else {
                continue;
            };
            if !waiting { continue; }
            let started = capture.and_then(|capture| {
                stores.checkpoint_due(id.tab, capture.stamp.clone(), true)?;
                Ok((stores.freeze_save(id.tab)?, capture))
            });
            match started {
                Ok((hold, capture)) => {
                    if let Some(ask) = self.requests.saves.get_mut(&id).and_then(|save| save.ask.as_mut()) {
                        ask.sent = true;
                        recovery.send(Job::Protect {
                            id,
                            hold,
                            target: ask.target.clone(),
                            file: ask.file.clone(),
                            capture: Box::new(capture),
                        });
                    }
                }
                Err(error) => {
                    eprintln!("capy-owner recovery: {error}");
                    self.reply_protect(id, Err(self.save_unprotected()));
                }
            }
        }
    }

    pub(super) fn checkpoint_recovery(&mut self) {
        if matches!(self.close_state, WindowCloseState::Ends(Ending::Checkpoint) | WindowCloseState::Closed) || self.session.engine().has_active_stroke() { return; }
        let now_ns = self.now_ns();
        let Some(recovery) = self.recovery.as_mut() else { return };
        recovery.next_checkpoint = now_ns.saturating_add(interval_ns());
        match self.recovery_captures(false) {
            Ok((live, active, captures)) => if let Some(recovery) = self.recovery.as_mut() {
                recovery.send(Job::Checkpoint { live, active, clean_exit: false, closing: false, captures });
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
        })
    }

    fn unsaved_work(&self) -> bool {
        self.unsaved_work_without_copy() || self.save_unrecorded()
    }

    pub(super) fn discards_kept(&self) -> bool { self.recovery.as_ref().is_some_and(|recovery| !recovery.unavailable()) }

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
        let copied = self.session_stamps();
        let Some(recovery) = self.recovery.as_mut() else { return Err(None); };
        let clean_exit = recovery.last_error.is_none();
        recovery.send(Job::Checkpoint { live, active, clean_exit, closing: true, captures });
        recovery.closing = Some(copied);
        Ok(())
    }

    fn capture_for_hold(&mut self, id: u64) -> Result<Option<layer_ui::SessionCapture>, String> {
        let Some(session) = self.drawing_tabs.session_for(&self.session, id) else { return Ok(None); };
        let Some(recovery) = self.recovery.as_mut() else { return Ok(None); };
        if recovery.stores.is_none() { return Ok(None); }
        recovery.bound(id, session)?;
        session.capture_session().map(Some)
    }

    #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Shared single-threaded Wasm ownership preserves the native Arc contract"))]
    pub(super) fn prepare_leave(&mut self, tab: u64) -> Result<Departure, String> {
        let session = self.drawing_tabs.session_for_mut(&mut self.session, tab).ok_or("Drawing tab closed")?;
        if !session.is_startup_drawing() && session.ready_to_close().is_none() {
            if let Some(reason) = session.waits_for_painter() { return Err(reason); }
            if session.owes_edit() {
                return Err(layer_ui::DocumentIdleReason::CanvasOperation.message(&self.localization).to_string());
            }
        }
        let file = session.saved_for_away();
        if let Some(file) = file && let Some(capture) = self.capture_for_hold(tab)? {
            return Ok(Departure::Kept(KeepCapture { capture: Arc::new(capture), file, at_ms: wall_now_ms() }));
        }
        let session = self.drawing_tabs.session_for_mut(&mut self.session, tab).ok_or("Drawing tab closed")?;
        if session.ready_to_close().is_some() && self.recovery.as_ref().is_none_or(OwnerRecovery::unavailable) { return Ok(Departure::SavedOnly); }
        session.leave(LeaveProof::NothingOwed).map(|()| Departure::Nothing)
    }

    pub(super) fn take_leave(&mut self, tab: u64, departure: Departure) -> Result<(), String> {
        let session = self.drawing_tabs.session_for_mut(&mut self.session, tab).ok_or("Drawing tab closed")?;
        departure.take(tab, session, self.recovery.as_mut())
    }

    pub(super) fn discarding(&self, tab: u64) -> bool { self.recovery.as_ref().is_some_and(|recovery| recovery.discarding.contains_key(&tab)) }

    pub(super) fn needs_discard(&self, tab: u64) -> bool {
        self.drawing_tabs.session_for(&self.session, tab).is_some_and(|session| {
            let status = session.save_status();
            status.unsaved() || status == layer_ui::SaveStatus::CleanNew && session.editor_stamp().has_steps()
        })
    }

    pub(super) fn discard_tabs(&mut self, asked: &[(u64, EditorStamp)]) -> Result<(), String> {
        let selected = self.drawing_tabs.selected();
        let mut tabs: Vec<_> = asked.iter().filter(|(tab, _)| !self.discarding(*tab)).filter_map(|(tab, stamp)| {
            let now = self.drawing_tabs.session_for(&self.session, *tab)?.editor_stamp();
            now.same_steps(stamp).then_some((*tab, now))
        }).collect();
        tabs.sort_by_key(|(tab, _)| *tab == selected);
        let Some(&(first, _)) = tabs.first() else { return Ok(()) };
        let stored = match self.recovery.as_mut().filter(|recovery| !recovery.unavailable()) {
            Some(recovery) if recovery.stores.is_none() => return Err(self.discard_refusal(first, NOT_READY)),
            Some(recovery) => { recovery.discarding.extend(tabs.iter().map(|(tab, stamp)| (*tab, (stamp.clone(), None)))); true }
            None => false,
        };
        let mut selected_barrier = (stored && self.discarding(selected) && !self.session.rendering_suspended())
            .then(|| self.session.engine().backend().await_frames().ok())
            .flatten();
        if stored && self.discarding(selected) && let Err(error) = self.step_off(selected) {
            for (tab, _) in &tabs { self.stop_discarding(*tab); }
            return Err(error);
        }
        let mut refused = Vec::new();
        for (tab, stamp) in tabs {
            let barrier = (tab == selected).then(|| selected_barrier.take()).flatten();
            let sent = if stored { self.send_discard(tab, barrier) } else { self.finish_leave(tab, Departure::Discarded(stamp), true, SwapPublish::Canvas) };
            if let Err(error) = sent {
                refused.push((tab, self.discard_refusal(tab, &error)));
                self.stop_discarding(tab);
                self.reset_close(tab);
            }
        }
        match self.recovery.as_mut().filter(|recovery| !recovery.discarding.is_empty()) {
            Some(recovery) => recovery.refused.extend(refused),
            None => if let Some((_, error)) = refused.into_iter().next() { return Err(error); },
        }
        Ok(())
    }

    fn step_off(&mut self, selected: u64) -> Result<(), String> {
        let order = self.drawing_tabs.order();
        let stays = order.iter().copied().filter(|&tab| tab == selected || !self.discarding(tab));
        if let Some(next) = layer_ui::drawing_after_close(stays, selected) { return self.select_drawing_tab(&next.to_string()); }
        if order.len() > 1 || self.closes_to_gallery() { self.hold_switch(); return Ok(()); }
        let blank = layer_ui::startup_drawing(self.screen, &self.localization, self.memory_budget.clone());
        self.adopt_project(blank, BeginSource::Clean, true, SwapPublish::Canvas).map(drop)
    }

    fn stop_discarding(&mut self, tab: u64) -> Option<(EditorStamp, Option<DiscardPreview>)> { self.recovery.as_mut()?.discarding.remove(&tab) }

    fn send_discard(&mut self, tab: u64, barrier: Option<FrameBarrier>) -> Result<(), String> {
        let capture = self.capture_for_hold(tab)?.ok_or(NOT_READY)?;
        let recovery = self.recovery.as_mut().ok_or(NOT_READY)?;
        let key = recovery.key(tab).ok_or(NOT_READY)?;
        let at_ms = wall_now_ms();
        let preview = (key.clone(), at_ms, capture.editor.artwork().clone(), barrier);
        recovery.discarding.insert(tab, (capture.editor_stamp().clone(), Some(preview)));
        recovery.send(Job::Discard { drawing: SessionDrawing { id: tab, key }, capture: Box::new(capture), at_ms });
        Ok(())
    }

    fn spawn_discarded_preview(&self, (key, at_ms, mut artwork, barrier): DiscardPreview) {
        if self.window_ends() { return; }
        let gpu = self.session.engine().backend().snapshot_gpu().ok().or_else(|| self.gallery.snapshot_gpu.clone());
        let (Some(gpu), Some(recovery)) = (gpu, self.recovery.as_ref()) else { return };
        let Some(lane) = recovery.preview_lane.clone() else { return };
        let (cancelled, owner) = (recovery.preview_cancel.clone(), recovery.owner.clone());
        lane.request_async(|| false, move || async move {
            if let Some(barrier) = barrier && layer_core::unless_cancelled(&cancelled, barrier.resolve()).await.is_none() { return None; }
            if cancelled.load(Ordering::Acquire) { return None; }
            gpu.capture_vector_fallbacks_async(&mut artwork, &cancelled).await;
            (!cancelled.load(Ordering::Acquire)).then_some(())?;
            gpu.package_preview_async(&artwork, &cancelled).await.map(|captured| captured.preview)
        }, move |outcome| {
            if let Outcome::Done(Some(preview)) = outcome {
                owner.send(OwnerMsg::Gallery(super::gallery::GalleryReply(super::gallery::GalleryDone::DiscardedPreviewRendered { key, at_ms, preview })));
            }
        });
    }

    pub(super) fn write_discarded_preview(&mut self, key: String, at_ms: u64, preview: Preview) {
        if self.window_ends() { return; }
        let Some(recovery) = self.recovery.as_mut().filter(|r| r.stores.is_some()) else { return };
        let cancel = recovery.preview_cancel.clone();
        recovery.send(Job::WriteDiscardedPreview { key, at_ms, preview, cancel });
    }

    fn finish_discard(&mut self, tab: u64, result: Result<GalleryRef, String>) {
        let Some((stamp, preview)) = self.stop_discarding(tab) else { return };
        let name = self.drawing_title(tab);
        let left = result.and_then(|discarded| {
            self.finish_leave(tab, Departure::Discarded(stamp), true, SwapPublish::Canvas)
                .map_err(|_| layer_ui::DocumentTransportRefusal::SnapshotChanged.message(&self.localization).to_string())?;
            Ok((name, discarded))
        }).map_err(|cause| ((tab, self.discard_refusal(tab, &cause)), cause));
        if left.is_ok() && let Some(preview) = preview { self.spawn_discarded_preview(preview); }
        if left.is_err() {
            self.reset_close(tab);
            if let Some((recovery, session)) = self.recovery.as_mut().zip(self.drawing_tabs.session_for(&self.session, tab)) {
                recovery.installed.remove(&tab);
                if let Err(error) = recovery.bound(tab, session) { eprintln!("capy-owner recovery: {error}"); }
            }
        }
        let Some(recovery) = self.recovery.as_mut() else { return };
        match left {
            Ok(copy) => recovery.discarded.push(copy),
            Err((refusal, cause)) => { recovery.refused.push(refusal); recovery.last_error = Some(cause); }
        }
        if recovery.discarding.is_empty() {
            let (discarded, refused) = (std::mem::take(&mut recovery.discarded), std::mem::take(&mut recovery.refused));
            self.gallery.state.keep_selected(&refused.iter().map(|(tab, _)| *tab).collect::<Vec<_>>());
            self.session.raise_discarded_notice(discarded);
            if let Some((_, error)) = refused.into_iter().next() { self.surface_host_error(error); }
            self.list_discarded();
        }
        self.publish_gallery_snapshot();
        self.drain_queued_requests();
    }

    pub(super) fn drawing_title(&self, tab: u64) -> String {
        self.drawing_tabs.session_for(&self.session, tab).map(|session| session.state().document_file.title().to_owned()).unwrap_or_default()
    }

    fn discard_refusal(&self, tab: u64, detail: &str) -> String {
        let mut args = layer_ui::FluentArgs::new();
        args.set("name", self.drawing_title(tab));
        args.set("detail", detail);
        self.localization.format(MessageId::DOCUMENTS_DISCARD_REFUSED, &args)
    }

    pub(super) fn list_discarded(&mut self) {
        if !self.gallery.is_enabled() { return; }
        if let Some(recovery) = self.recovery.as_mut().filter(|recovery| recovery.stores.is_some()) {
            recovery.send(Job::ListDiscarded);
        } else if self.recovery.as_ref().is_none_or(OwnerRecovery::unavailable) {
            self.show_discarded(Err(NOT_READY.into()));
        }
    }

    fn show_discarded(&mut self, listed: Result<Vec<Discarded>, String>) {
        if let Some(recovery) = self.recovery.as_mut() {
            recovery.discarded_entries = match &listed {
                Ok(found) => found.iter().map(|entry| (discarded_ref(entry), entry.clone())).collect(),
                Err(_) => HashMap::new(),
            };
        }
        self.gallery.state.discarded = Some(listed.map(|found| found.into_iter().map(|entry| {
            let name = entry.name.unwrap_or_else(|| self.localization.text(MessageId::DOCUMENTS_UNTITLED).to_string());
            GalleryDrawing::discarded(&entry.key, entry.at_ms, name, entry.size, entry.bytes)
        }).collect()));
        let live: BTreeSet<GalleryRef> = self.gallery.state.discarded.iter().flatten().flatten().map(|d| d.id.clone()).collect();
        self.gallery.state.unavailable_thumbs.retain(|id, _| !id.is_discarded() || live.contains(id));
        if self.gallery.state.listed { self.gallery.state.prune_selected_drawings(); }
        self.gallery.plan_gallery_thumbs(None);
        self.fill_gallery_thumbs();
        self.publish_gallery_snapshot();
    }

    pub(super) fn restore_discarded(&mut self, copies: Vec<GalleryRef>) {
        let (open, localization) = (self.open_keys(), self.localization.clone());
        let Some(recovery) = self.recovery.as_mut().filter(|recovery| recovery.stores.is_some() && !copies.is_empty()) else { return };
        let shows = copies.len() == 1;
        for copy in copies {
            let id = recovery.alloc_held_id();
            recovery.send(Job::RestoreDiscarded { copy, id, open: open.clone(), localization: localization.clone(), shows });
        }
        self.list_discarded();
    }

    pub(super) fn delete_discarded(&mut self, copies: Vec<GalleryRef>) {
        let Some(recovery) = self.recovery.as_mut().filter(|recovery| recovery.stores.is_some() && !copies.is_empty()) else { return };
        recovery.send(Job::DeleteDiscarded(copies));
        self.list_discarded();
    }

    pub(super) fn stop_for_reopen(&mut self, query: Option<ReopenQuery>, open: PendingOpen, active: Option<(Arc<AtomicU64>, u64)>) {
        if let Some(query) = query && !self.window_ends()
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
}
