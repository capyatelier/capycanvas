use super::{HostCompletion, HostRequests, OpenBatch, OpenOrigin, Opened, Pixels, RequestId, ResultKind, Session, Tabs, requester};
use crate::OwnerMsg;
use ctk_runtime::platform::Outcome;
use layer_core::Document;
use layer_render_wgpu::snapshot::CaptureControl;
use layer_ui::{ColorChangeChoice, ColorChangeDecision, ColorWorkflow, UiChange};
use std::sync::mpsc;

pub(super) enum ColorResult {
    Ready(Result<(), String>),
    Compared(u64, Result<Box<Compared>, String>),
}

type Compared = (Document, bool, [Pixels; 2]);

pub(super) enum Adoption {
    Preparing,
    Discarding(mpsc::Receiver<()>, Result<bool, String>),
}

pub(super) struct ColorEdit {
    pub(super) workflow: Box<ColorWorkflow>,
    pub(super) device: layer_core::MemoryDevice,
    pub(super) job: Option<(u64, CaptureControl)>,
    pub(super) adoption: Option<Adoption>,
}

impl ColorEdit {
    fn cancel_job(&mut self) {
        if let Some((_, control)) = self.job.take() { control.cancel(); }
    }
}

impl HostRequests {
    pub(super) fn color_step(&mut self, id: RequestId, session: &mut Session) -> Result<u32, String> {
        let Some(edit) = self.colors.get_mut(&id) else {
            let workflow = ColorWorkflow::begin(session, id.request)?;
            let barrier = session.engine().backend().await_frames()?;
            let device = session.engine().backend().snapshot_gpu()?.memory_device();
            self.colors.insert(id, ColorEdit { workflow: Box::new(workflow), device, job: None, adoption: None });
            self.running.insert(id, CaptureControl::default());
            self.submit_async(id, move || async move { ResultKind::Color(ColorResult::Ready(barrier.resolve().await)) });
            return Ok(0);
        };
        match session.take_color_change_decision(id.request) {
            Some(ColorChangeDecision::Prepare { revision, choice }) => {
                edit.cancel_job();
                edit.workflow.candidate = None;
                let Some(ColorChangeChoice { change, flattened }) = choice else { return Ok(0) };
                let (plan, gpu) = match edit.workflow.select(Some(change), flattened)
                    .and_then(|plan| Ok((plan, session.engine().backend().snapshot_gpu()?))) {
                    Ok(prepared) => prepared,
                    Err(error) => return Ok(session.color_change_prepared(id.request, revision, Err(error))?.regions),
                };
                edit.device = gpu.memory_device();
                let control = CaptureControl::default();
                edit.job = Some((revision, control.clone()));
                let job = (edit.workflow.original.clone(), edit.workflow.context.clone(), plan);
                let owner = self.owner.clone();
                let ((original, context, plan), cancel) = (job, control.clone());
                self.previews.request_async(move || cancel.is_cancelled(), move || async move {
                    layer_host::delivery::compare_color(gpu, original, context, plan, control).await.map(Box::new)
                }, move |outcome| {
                    let result = match outcome {
                        Outcome::Done(result) => result,
                        Outcome::Cancelled => return,
                        Outcome::Failed(error) => Err(error),
                    };
                    owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result: ResultKind::Color(ColorResult::Compared(revision, result)) }));
                });
                Ok(0)
            }
            Some(ColorChangeDecision::Apply) => self.apply_color(id, session),
            Some(ColorChangeDecision::Cancel) => {
                self.forget_color(&id);
                Ok(session.complete_document_request(id.request, Ok(false))?.regions)
            }
            None => Ok(0),
        }
    }

    pub(super) fn forget_color(&mut self, id: &RequestId) {
        if let Some(mut edit) = self.colors.remove(id) { edit.cancel_job(); }
    }

    pub(super) fn color_ready(&mut self, id: RequestId, session: &mut Session, ready: Result<(), String>) -> Result<UiChange, String> {
        ready?;
        let edit = self.colors.get_mut(&id).ok_or("No color change is open")?;
        if edit.workflow.is_history() {
            edit.workflow.select(None, false)?;
            let regions = self.apply_color(id, session)?;
            return Ok(UiChange { revision: session.state().revision, regions, ..Default::default() });
        }
        session.begin_color_change_dialog(id.request)
    }

    pub(super) fn color_compared(&mut self, tabs: &mut Tabs, active: &mut Session, id: RequestId, revision: u64,
        result: Result<Box<Compared>, String>,
    ) -> Result<Option<UiChange>, String> {
        let Some(edit) = self.colors.get_mut(&id).filter(|edit| edit.job.as_ref().is_some_and(|(job, control)| *job == revision && !control.is_cancelled()))
            else { return Ok(None) };
        edit.job = None;
        let result = result.and_then(|compared| {
            let (candidate, clipped, images) = *compared;
            edit.workflow.candidate = Some(candidate);
            edit.workflow.comparison_completed()?;
            Ok((clipped, images))
        });
        let result = result.map(|(clipped, [before, after])| {
            self.upload_comparison(id, revision, [(0, before), (1, after)]);
            clipped
        });
        let Some((session, selected)) = requester(tabs, active, id) else { return Ok(None) };
        let change = session.color_change_prepared(id.request, revision, result)?;
        Ok(selected.then_some(change))
    }

    pub(super) fn apply_color(&mut self, id: RequestId, session: &mut Session) -> Result<u32, String> {
        let edit = self.colors.get_mut(&id).ok_or("No color change is open")?;
        if edit.workflow.is_copy() {
            let project = edit.workflow.copy_project(false)?.clone();
            self.forget_color(&id);
            self.running.insert(id, CaptureControl::default());
            self.load(OpenOrigin::Request(OpenBatch::single(id)), None, move |_, _| Ok(Opened::Drawing(Box::new(super::OpenedDrawing::unowned(project)))));
            return Ok(0);
        }
        let workflow = &edit.workflow;
        workflow.identity.validate(session, false, edit.device == session.engine().backend().snapshot_gpu()?.memory_device())?;
        let project = workflow.candidate.clone().ok_or("Color candidate is missing")?;
        let mut brush = session.engine().configured_brush().clone();
        layer_render::remap_document_colors(workflow.original.composition().color.space, project.composition().color.space, &mut brush);
        let view = session.engine().view();
        session.renderer_mut().prepare_color(project, workflow.context.clone(), brush, view)?;
        edit.adoption = Some(Adoption::Preparing);
        self.running.insert(id, CaptureControl::default());
        self.track(id, session);
        Ok(0)
    }

    pub(in crate::owner) fn adopting_color(&self) -> bool {
        self.colors.values().any(|edit| edit.adoption.is_some())
    }

    pub(in crate::owner) fn adopting_color_for(&self, tab: u64) -> bool {
        self.colors.iter().any(|(id, edit)| id.tab == tab && (edit.adoption.is_some() || edit.workflow.is_history()))
    }

    pub(in crate::owner) fn poll_colors(&mut self, tabs: &mut Tabs, active: &mut Session) -> Result<Option<UiChange>, String> {
        let Some(id) = self.colors.iter().find(|(_, edit)| edit.adoption.is_some()).map(|(id, _)| *id) else { return Ok(None) };
        let cancelled = self.running.get(&id).is_none_or(CaptureControl::is_cancelled);
        let Some((session, selected)) = requester(tabs, active, id) else {
            self.forget_color(&id);
            self.retire(&id);
            return Ok(None);
        };
        let edit = self.colors.get_mut(&id).ok_or("No color change is open")?;
        let change = match edit.adoption.take() {
            Some(Adoption::Preparing) => {
                let committed = match session.renderer_mut().poll_prepared_color() {
                    None if !cancelled => {
                        edit.adoption = Some(Adoption::Preparing);
                        return Ok(None);
                    }
                    Some(Ok(())) if !cancelled => {
                        let current = edit.device == session.engine().backend().snapshot_gpu()?.memory_device();
                        edit.workflow.prepare_commit(session, false, current)
                            .and_then(|prepared| session.commit_document_color_candidate(prepared, |_| {})).map(Some)
                    }
                    Some(Err(error)) => Err(error),
                    _ => Ok(None),
                };
                let (result, change) = match committed { Ok(change) => (Ok(change.is_some()), change), Err(error) => (Err(error), None) };
                edit.adoption = Some(Adoption::Discarding(session.renderer_mut().discard_prepared_color()?, result));
                change
            }
            Some(Adoption::Discarding(ack, result)) => {
                if matches!(ack.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    edit.adoption = Some(Adoption::Discarding(ack, result));
                    return Ok(None);
                }
                self.forget_color(&id);
                self.retire(&id);
                Some(session.complete_document_request(id.request, result)?)
            }
            None => None,
        };
        Ok(change.filter(|_| selected))
    }
}
