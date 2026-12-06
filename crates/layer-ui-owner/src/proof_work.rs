use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

use layer_canvas_host::render_thread::RenderWorker;
use layer_core::color::ProofRecipe;
use layer_render::CanvasRenderer;
use layer_ui::{ColorFeatureError, UiChange, UiSession, proof_panel::{PrintProofEdit, PrintProofRevision, PrintProofSettings, PrintProofView}, proof_workflow::{ProofPreparation, ProofView}};

use crate::{OwnerMsg, OwnerSender, worker::SerialWorker};

struct Job {
    owner: u64,
    edit: bool,
    preparation: ProofPreparation,
}

pub(crate) struct ProofWork {
    worker: SerialWorker,
    sender: OwnerSender,
    owner: Option<u64>,
    epoch: u64,
    saved: Option<ProofRecipe>,
    draft: PrintProofSettings,
    view: ProofView,
    active: Option<(u64, Arc<AtomicBool>)>,
    queued: Option<Job>,
    serial: u64,
    uploaded: Option<(u64, Option<Arc<layer_color::ProofLut>>, bool, bool)>,
    upload_serial: u64,
    revision: u64,
    error: Option<ColorFeatureError>,
    library: Option<std::path::PathBuf>,
}

impl ProofWork {
    pub(crate) fn new(worker: SerialWorker, sender: OwnerSender, library: Option<std::path::PathBuf>) -> Self {
        Self { worker, sender, library, owner: None, epoch: 0, saved: None, draft: Default::default(), view: Default::default(),
            active: None, queued: None, serial: 0, uploaded: None, upload_serial: 0, revision: 0, error: None }
    }

    fn cancel(&mut self) {
        if let Some((_, cancelled)) = &self.active { cancelled.store(true, Ordering::Release); }
        self.queued = None;
    }

    fn refresh<R: CanvasRenderer>(&mut self, session: &UiSession<R>, owner: u64) {
        let epoch = session.state().document_file.epoch;
        let saved = session.engine().document().output().proof.as_ref();
        if self.owner != Some(owner) || self.epoch != epoch || self.saved.as_ref() != saved {
            self.cancel();
            self.owner = Some(owner);
            self.epoch = epoch;
            self.saved = saved.cloned();
            match saved.map(PrintProofSettings::from_recipe).transpose() {
                Ok(settings) => { self.draft = settings.unwrap_or_default(); self.error = None; }
                Err(error) => { self.draft = Default::default(); self.error = Some(error.into()); }
            }
        }
        if session.proof_panel_mode() != layer_ui::ProofMode::Print && !session.state().gamut_warning {
            self.cancel();
        }
    }

    pub(crate) fn edit<R: CanvasRenderer>(&mut self, session: &UiSession<R>, owner: u64, edit: PrintProofEdit) {
        self.revision = self.revision.wrapping_add(1);
        self.refresh(session, owner);
        if session.proof_panel_mode() != layer_ui::ProofMode::Print {
            self.error = Some(ColorFeatureError::ProofInactive);
            return;
        }
        let mut draft = self.draft.clone();
        draft.edit(edit);
        self.error = None;
        if draft.profile.is_none() {
            self.draft = draft;
            return;
        }
        let recipe = match draft.recipe() {
            Ok(recipe) => recipe,
            Err(error) => { self.error = Some(error); return; }
        };
        if self.saved.as_ref() == Some(&recipe) && self.active.is_none() && self.queued.is_none() {
            self.draft = draft;
            return;
        }
        match ProofPreparation::panel(session, recipe) {
            Ok(preparation) if preparation.preservation().is_some() && self.library.is_none() => self.error = Some(ColorFeatureError::ProofPreserveOriginal),
            Ok(preparation) => {
                self.draft = draft;
                self.queue(Job { owner, edit: true, preparation });
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn queue(&mut self, job: Job) {
        self.cancel();
        self.queued = Some(job);
        self.start();
    }

    fn start(&mut self) {
        if self.active.is_some() { return; }
        let Some(job) = self.queued.take() else { return; };
        self.serial = self.serial.wrapping_add(1).max(1);
        let ticket = self.serial;
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let sender = self.sender.clone();
        let library = self.library.clone();
        if self.worker.submit(move || {
            let result = job.preparation.build(|| worker_cancelled.load(Ordering::Acquire)).and_then(|lut| {
                let preserved = job.preparation.replaced().is_some();
                layer_host::profiles::preserve_replaced_proof(library.as_deref(), job.preparation.replaced(), &job.preparation.recipe)?;
                Ok((lut, preserved && library.is_some()))
            });
            sender.send(OwnerMsg::ProofPrepared(Box::new(crate::owner_state::PreparedProof { ticket, owner: job.owner, edit: job.edit, preparation: job.preparation, result })));
        }) {
            self.active = Some((ticket, cancelled));
        } else {
            self.error = Some(ColorFeatureError::Diagnostic("Proof preparation worker stopped".into()));
        }
    }

    pub(crate) fn complete<R: CanvasRenderer>(
        &mut self, session: &mut UiSession<R>, current_owner: u64, receipt: crate::owner_state::PreparedProof,
    ) -> Result<UiChange, ColorFeatureError> {
        let crate::owner_state::PreparedProof { ticket, owner, edit, preparation, result } = receipt;
        let Some((active, cancelled)) = self.active.take() else { return Ok(UiChange::default()); };
        if active != ticket {
            self.active = Some((active, cancelled));
            return Ok(UiChange::default());
        }
        let live = self.owner == Some(current_owner) && self.epoch == session.state().document_file.epoch
            && self.saved.as_ref() == session.engine().document().output().proof.as_ref();
        self.refresh(session, current_owner);
        self.revision = self.revision.wrapping_add(1);
        let mut change = UiChange::default();
        if live && !cancelled.load(Ordering::Acquire) && owner == current_owner {
            let result = preparation.validate(session).and(result);
            match result {
                Ok((lut, preserved)) => {
                    change = preparation.apply(session, preserved)?;
                    self.saved = session.engine().document().output().proof.clone();
                    self.view.retain(&preparation, lut)?;
                    self.error = None;
                }
                Err(error) => {
                    if edit {
                        self.draft = self.saved.as_ref().and_then(|r| PrintProofSettings::from_recipe(r).ok()).unwrap_or_default();
                        self.error = Some(error);
                    } else {
                        self.view.fail_reason(session, &preparation, error);
                    }
                }
            }
        }
        self.start();
        Ok(change)
    }

    pub(crate) fn revision(&self, renderer: u64) -> PrintProofRevision {
        PrintProofRevision { renderer, edits: self.revision }
    }

    pub(crate) fn sync(&mut self, session: &UiSession<RenderWorker>) -> PrintProofView {
        let renderer = session.engine().backend();
        let owner = renderer.proof_owner;
        self.refresh(session, owner);
        let (status, lut) = self.view.observe_with_lut(session);
        if status.needed && self.error.is_none() && self.active.is_none() && self.queued.is_none() {
            match ProofPreparation::begin(session, None, None) {
                Ok(preparation) => self.queue(Job { owner, edit: false, preparation }),
                Err(error) => self.error = Some(error),
            }
        }
        let enabled = lut.is_some() && session.state().soft_proof;
        let gamut = lut.is_some() && session.state().gamut_warning;
        let same = self.uploaded.as_ref().is_some_and(|(prior_owner, prior_lut, prior_enabled, prior_gamut)| {
            *prior_owner == owner && *prior_enabled == enabled && *prior_gamut == gamut
                && match (prior_lut, &lut) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                }
        });
        let clean_new_renderer = lut.is_none() && self.uploaded.as_ref().is_none_or(|(prior_owner, ..)| *prior_owner != owner);
        if !same && clean_new_renderer {
            self.uploaded = Some((owner, None, false, false));
        } else if !same {
            self.uploaded = Some((owner, lut.clone(), enabled, gamut));
            self.upload_serial = self.upload_serial.wrapping_add(1).max(1);
            let serial = self.upload_serial;
            match renderer.set_proof(lut, enabled, gamut) {
                Ok(rx) => {
                    let sender = self.sender.clone();
                    if !self.worker.submit(move || {
                        let result = rx.recv().unwrap_or_else(|_| Err("Proof GPU publication stopped".into()));
                        sender.send(OwnerMsg::ProofUploaded { owner, serial, result });
                    }) {
                        self.error = Some(ColorFeatureError::Diagnostic("Proof upload worker stopped".into()));
                    }
                }
                Err(error) => self.error = Some(error.into()),
            }
        }
        let mut view = self.draft.view();
        view.busy = self.active.is_some() || self.queued.is_some() || (status.needed && self.error.is_none());
        view.error = self.error.as_ref().or(status.error_reason.as_ref()).map(|r| r.proof_message(session.localization()));
        view
    }

    pub(crate) fn uploaded(&mut self, owner: u64, serial: u64, result: Result<(), String>) -> bool {
        if self.owner != Some(owner) || self.upload_serial != serial { return false; }
        if let Err(error) = result { self.error = Some(error.into()); self.revision = self.revision.wrapping_add(1); }
        true
    }
}

impl Drop for ProofWork { fn drop(&mut self) { self.cancel(); } }
