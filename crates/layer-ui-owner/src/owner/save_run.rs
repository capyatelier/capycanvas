use super::gallery::{DocumentIdentity, prepare_gallery_save_in};
use super::{OwnerRuntime, SnapshotSource};
use layer_ui::{CommandId, UiAction, gallery::GalleryImportProgressView, snapshot::RequestProgress};
use std::{collections::VecDeque, sync::Arc};

#[derive(Default)]
pub(super) struct SavesEnded {
    pub(super) unsaved: Vec<u64>,
    pub(super) reason: Option<String>,
    pub(super) cancelled: bool,
}

pub(super) struct SaveRun {
    pub(super) job: u64,
    waiting: VecDeque<(u64, DocumentIdentity)>,
    total: usize,
    saving: bool,
    result: SavesEnded,
    ended: fn(&mut OwnerRuntime, SavesEnded),
}

impl SaveRun {
    pub(super) fn progress(&self) -> [usize; 2] { [self.total - self.waiting.len(), self.total] }
    pub(super) fn saves(&self, tab: u64) -> bool { self.saving && self.waiting.front().is_some_and(|&(next, _)| next == tab) }
    pub(super) fn keep_reason(&mut self, reason: String) { self.result.reason.get_or_insert(reason); }
}

impl OwnerRuntime {
    pub(super) fn save_drawings(&mut self, tabs: Vec<u64>, ended: fn(&mut OwnerRuntime, SavesEnded)) {
        if self.requests.save_run.is_some() { return; }
        let waiting: VecDeque<_> = tabs.into_iter().filter_map(|tab| Some((tab, DocumentIdentity::of_session(self.drawing_tabs.session_for(&self.session, tab)?)))).collect();
        self.requests.save_run = Some(SaveRun { job: self.requests.new_job(), total: waiting.len(), waiting, saving: false, result: SavesEnded::default(), ended });
        self.advance_saves();
    }

    pub(super) fn save_notice(&self) -> Option<Arc<RequestProgress>> {
        let Some(run) = &self.requests.save_run else { return self.requests.save_progress(self.drawing_tabs.selected()) };
        let title = GalleryImportProgressView::of_saves(run.progress(), &self.localization).label.into();
        (!self.gallery.is_gallery_screen()).then(|| Arc::new(RequestProgress { job: run.job, title, cancellable: true }))
    }

    pub(super) fn cancel_saves(&mut self) {
        let Some(run) = &mut self.requests.save_run else { return };
        run.result.cancelled = true;
        if let Some(&(tab, _)) = run.waiting.front() { self.requests.cancel_save(tab); }
        self.advance_saves();
    }

    pub(super) fn advance_saves(&mut self) {
        while let Some(run) = &self.requests.save_run && let Some(&(tab, identity)) = run.waiting.front() {
            let may_start = !run.saving && !run.result.cancelled;
            let asks = self.requests.save_asks(tab);
            let unsaved = match self.drawing_tabs.session_for(&self.session, tab).filter(|session| DocumentIdentity::of_session(session) == identity) {
                Some(session) if self.discarding(tab) || session.active_save_key().is_some() && !asks || may_start && session.finishing_paint() => return,
                session => session.is_some_and(|session| session.save_status().unsaved()),
            };
            if unsaved && may_start {
                if let Some(run) = &mut self.requests.save_run { run.saving = true; }
                let waits = tab != self.drawing_tabs.selected() && self.drawing_tabs.session_for(&self.session, tab).is_some_and(|session| session.waits_for_painter().is_some());
                let started = if asks || waits { Err(super::requests::open_to_save(&self.drawing_title(tab), &self.localization)) } else { self.save_drawing(tab) };
                if let Err(reason) = started { self.requests.save_refused(tab, reason); }
            } else if let Some(run) = &mut self.requests.save_run {
                run.waiting.pop_front();
                run.saving = false;
                if unsaved { run.result.unsaved.push(tab); }
            }
        }
        if let Some(run) = self.requests.save_run.take() {
            (run.ended)(self, run.result);
            self.publish_gallery_snapshot();
        }
    }

    pub(super) fn save_drawing(&mut self, tab: u64) -> Result<(), String> {
        let selected = tab == self.drawing_tabs.selected();
        let session = self.drawing_tabs.session_for_mut(&mut self.session, tab).ok_or("Drawing tab closed")?;
        let change = session.dispatch(UiAction::Invoke { command: CommandId::SaveDocument })?;
        if selected {
            self.publish_snapshot(change, SnapshotSource::Action);
            return Ok(());
        }
        session.defer_publication(change);
        let mut parked = self.drawing_tabs.entries.get_mut(&tab).and_then(|entry| entry.parked.take()).ok_or("Drawing tab closed")?;
        let started = self.requests.serve_save(tab, &mut parked, self.gallery.snapshot_gpu.clone(),
            |tab, session| prepare_gallery_save_in(&mut self.gallery, &self.drawing_tabs, &self.session, &self.localization, tab, session));
        if let Some(entry) = self.drawing_tabs.entries.get_mut(&tab) { entry.parked = Some(parked); }
        self.publish_gallery_snapshot();
        started
    }
}
