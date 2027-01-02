//! One cancellable color candidate, prepared on the existing GPU owner/device.
use super::*;
use layer_core::{BrushSnapshot, Document, color::DocumentColor};
const PREPARATION_TIMEOUT: Duration = Duration::from_secs(60);

#[cfg(any(test, feature = "test-support"))]
static COLOR_PROVIDER_HOOK: std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>> = std::sync::Mutex::new(None);

#[cfg(any(test, feature = "test-support"))]
pub fn set_color_provider_hook(hook: Option<Arc<dyn Fn() + Send + Sync>>) {
    *COLOR_PROVIDER_HOOK.lock().unwrap() = hook;
}

pub(super) struct Request {
    id: u64,
    project: Document,
    context: EvaluationContext,
    brush: BrushSnapshot,
    view: ViewState,
    cancelled: Arc<AtomicBool>,
    pub(super) reply: mpsc::Sender<Result<(), String>>,
}
pub(super) struct Pending {
    id: u64,
    color: DocumentColor,
    cancelled: Arc<AtomicBool>,
    reply: mpsc::Receiver<Result<(), String>>,
    ready: bool,
}
pub(super) struct Prepared {
    id: u64,
    renderer: Box<WgpuRasterizer>,
    presenter: ViewportPresenter,
}

impl RenderWorker {
    pub fn prepare_color(
        &mut self,
        project: Document,
        mut context: EvaluationContext,
        brush: BrushSnapshot,
        view: ViewState,
        ) -> Result<(), String> {
        if self.pending_color.is_some() {
            return Err("A color renderer is already being prepared".into());
        }
        self.next_color_request = self
            .next_color_request
            .checked_add(1)
            .ok_or("Color requests exhausted")?;
        let id = self.next_color_request;
        let color = project.composition().color;
        context.retain_effects(&project.artwork);
        let cancelled = Arc::new(AtomicBool::new(false));
        let (reply, receiver) = mpsc::channel();
        self.send(Command::PrepareColor(Box::new(Request {
            id,
            project,
            context,
            brush,
            view,
            cancelled: cancelled.clone(),
            reply,
        })))
        .map_err(error)?;
        self.pending_color = Some(Pending {
            id,
            color,
            cancelled,
            reply: receiver,
            ready: false,
        });
        Ok(())
    }

    pub fn poll_prepared_color(&mut self) -> Option<Result<(), String>> {
        let pending = self.pending_color.as_mut()?;
        if pending.ready {
            return None;
        }
        let result = match pending.reply.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("Color renderer preparation stopped".into())
            }
        };
        if result.is_ok() {
            pending.ready = true;
        } else {
            self.pending_color = None;
        }
        Some(result)
    }

    /// The acknowledgement follows candidate destruction, including when the
    /// prepare command is still running. Keep the document reserved until then.
    pub fn discard_prepared_color(&mut self) -> Result<mpsc::Receiver<()>, String> {
        let (reply, receiver) = mpsc::channel();
        if let Some(pending) = self.pending_color.take() {
            pending.cancelled.store(true, Ordering::Release);
            self.send(Command::DiscardColor(pending.id, reply))
                .map_err(error)?;
        } else {
            let _ = reply.send(());
        }
        Ok(receiver)
    }

    pub(super) fn adopt_color(&mut self, color: DocumentColor) -> Result<bool, BackendError> {
        let Some(pending) = &self.pending_color else {
            return Ok(false);
        };
        if !pending.ready || pending.color != color || pending.cancelled.load(Ordering::Acquire) {
            return Ok(false);
        }
        let id = pending.id;
        // Drain old interpretation-dependent replies before invalidating them.
        self.ready()
            .map_err(|_| BackendError("GPU worker stopped before color adoption"))?;
        self.send(Command::AdoptColor(id))?;
        self.awaiting_color_adoption = Some(id);
        self.pending_color = None;
        self.color = color;
        self.hdr_view = None;
        self.startup_generation += 1;
        self.startup = layer_render_wgpu::StartupProgress::COMPLETE;
        self.startup_key = None;
        let overlays = Arc::make_mut(&mut self.overlays);
        overlays.selection = None;
        overlays.paper_generation += 1;
        self.transform_preview = None;
        self.region = None;
        self.region_pending = false;
        self.color_sample = None;
        self.color_sample_pending = false;
        self.thumbnails.clear();
        self.effect_validation = None;
        self.effect_validation_pending = false;
        self.brush_sources.clear();
        Ok(true)
    }
}

pub(super) struct Preparation {
    request: Request,
    deadline: u64,
    renderer: Box<WgpuRasterizer>,
    presenter: Option<ViewportPresenter>,
    stage: Stage,
}

#[derive(Clone)]
enum Stage { Startup, Submit, Gpu(Arc<AtomicBool>), Chrome }

impl Worker {
    pub(super) fn prepare_color(&mut self, request: Request, startup_busy: bool) {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(hook) = COLOR_PROVIDER_HOOK.lock().unwrap().clone() { hook(); }
        if startup_busy || self.prepared_color.is_some() || self.color_preparation.is_some() {
            return self.finish_color(request, Err("The canvas renderer is still preparing another operation".into()));
        }
        match self.begin_color(&request) {
            Ok(renderer) => self.color_preparation = Some(Preparation {
                request, deadline: self.stamp().after(PREPARATION_TIMEOUT), renderer, presenter: None, stage: Stage::Startup,
            }),
            Err(failure) => self.finish_color(request, Err(failure)),
        }
    }

    pub(super) fn color_deadline(&self) -> Option<u64> {
        self.color_preparation.as_ref().map(|preparation| preparation.deadline)
    }

    pub(super) fn advance_color(&mut self) {
        let Some(mut preparation) = self.color_preparation.take() else { return };
        match self.step_color(&mut preparation) {
            Ok(false) => self.color_preparation = Some(preparation),
            Ok(true) => {
                let Preparation { request, renderer, presenter, .. } = preparation;
                let prepared = Prepared { id: request.id, renderer, presenter: presenter.expect("a prepared candidate has its presenter") };
                self.finish_color(request, Ok(prepared));
            }
            Err(failure) => self.finish_color(preparation.request, Err(failure)),
        }
    }

    fn finish_color(&mut self, request: Request, result: Result<Prepared, String>) {
        let result = result.map(|candidate| {
            self.prepared_color = Some(candidate);
        });
        if request.reply.send(result).is_err() {
            self.prepared_color = None;
        }
        self.wake.wake_canvas();
    }

    fn begin_color(&self, request: &Request) -> Result<Box<WgpuRasterizer>, String> {
        request.project.validate(Default::default())?;
        let mut renderer = Box::new(self.renderer.color_candidate_staged(request.project.composition().color).map_err(error)?);
        renderer.configure_ui_previews(self.view_color.space()).map_err(error)?;
        renderer.resize_surface(request.view.width_px, request.view.height_px).map_err(error)?;
        renderer.prepare_startup(&request.project, &request.brush, false).map_err(error)?;
        renderer.finish_startup_catalog();
        Ok(renderer)
    }

    fn step_color(&self, preparation: &mut Preparation) -> Result<bool, String> {
        loop {
            if preparation.request.cancelled.load(Ordering::Acquire) {
                return Err("Color preparation cancelled".into());
            }
            if self.runtime.now_ns() >= preparation.deadline {
                return Err("Color renderer preparation timed out".into());
            }
            match preparation.stage.clone() {
                Stage::Startup => {
                    if !preparation.renderer.poll_startup().map_err(error)?.brush_ready { return Ok(false); }
                    preparation.stage = Stage::Submit;
                }
                Stage::Submit => {
                    let document = &preparation.request.project;
                    let scene = document.scene().with_context(&preparation.request.context);
                    let restored: Vec<_> = scene.targets().filter_map(|t| scene.raster(t).map(|r| (t, r.clone()))).collect();
                    let packet = FramePacket {
                        commit_rasters: true,
                        time_seconds: preparation.request.context.elapsed,
                        view: preparation.request.view,
                        document_extent: document.composition().size,
                        scene,
                        inspect_mask: None,
                        selection_overlays: Some(&document.working.selection_overlays),
                        dabs: &[],
                        dab_batches: &[],
                        restore_rasters: &restored,
                        stamp_publication: None,
                        reset_layers: true,
                        composite_all: true,
                        blend_space: document.composition().blend,
                    };
                    match preparation.renderer.submit_when_ready(packet, None) {
                        std::task::Poll::Ready(result) => result.map_err(error)?,
                        std::task::Poll::Pending => return Ok(false),
                    }
                    let done = Arc::new(AtomicBool::new(false));
                    let (completed, signal) = (done.clone(), self.preparation.clone());
                    preparation.renderer.on_gpu_done(move || {
                        completed.store(true, Ordering::Release);
                        if let Some(signal) = signal { signal.notify(); }
                    });
                    preparation.stage = Stage::Gpu(done);
                }
                Stage::Gpu(done) => {
                    if !done.load(Ordering::Acquire) { return Ok(false); }
                    let mut presenter = workspace_presenter(
                        &preparation.renderer,
                        self.config.format,
                        self.hdr.output.map_or_else(|| self.view_color.surface(), HdrOutput::encoding),
                        chrome_uses_glass(self.chrome_layer.as_ref()),
                    )?;
                    let sdr = preparation.request.project.composition().color.depth.is_float().then_some(preparation.request.project.output().sdr);
                    self.hdr.apply(&mut presenter, &preparation.renderer, sdr)?;
                    preparation.presenter = Some(presenter);
                    preparation.stage = Stage::Chrome;
                }
                Stage::Chrome => {
                    let presenter = preparation.presenter.as_mut().expect("the chrome stage has its presenter");
                    if presenter.prepare_chrome(&preparation.renderer) { return Ok(true); }
                    preparation.renderer.poll_startup().map_err(error)?;
                    return Ok(false);
                }
            }
        }
    }

    pub(super) fn adopt_color(&mut self, id: u64, telemetry: bool) -> Result<(), String> {
        if self.prepared_color.as_ref().is_none_or(|p| p.id != id) {
            return Err("Prepared color renderer is missing".into());
        }
        let mut candidate = self.prepared_color.take().unwrap();
        let evaporation = self.renderer.watercolor_evaporation();
        self.renderer = *candidate.renderer;
        self.renderer.set_yield_cutoff(Arc::clone(&self.report.yield_cutoff));
        self.renderer.set_watercolor_evaporation(evaporation);
        if self.display_rate_hz > 0 {
            self.renderer.set_display_rate(self.display_rate_hz);
        }
        self.overlays = None;
        candidate.presenter.inherit_target(&self.presenter);
        self.presenter = candidate.presenter;
        self.report.presenter_generation.fetch_add(1, Ordering::AcqRel);
        self.launch_frame.request(None);
        self.renderer.set_telemetry_enabled(telemetry);
        self.sync_navigator_visibility();
        self.last_view = None;
        self.clear_pending_present();
        Ok(())
    }

    pub(super) fn discard_color(&mut self, id: u64) {
        if self.prepared_color.as_ref().is_some_and(|p| p.id == id) {
            self.prepared_color = None;
        }
        if self.color_preparation.as_ref().is_some_and(|p| p.request.id == id) {
            let preparation = self.color_preparation.take().unwrap();
            self.finish_color(preparation.request, Err("Color preparation cancelled".into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_adoption_rejects_paper_receipts_from_the_previous_renderer() {
        let (mut renderer, _commands, _chrome, _reply) = RenderWorker::channels(crate::platform::CanvasPlatform::test(), Default::default(), Arc::new(crate::render_thread::tests::NoopWake), crate::render_thread::tests::test_waker());
        let document = layer_ui::new_drawing(32, 24, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let paper = document.nearest_paper_binding(None).unwrap();
        renderer.set_paper_overlay(Some(layer_render::PaperOverlay { paper: paper.clone(), opacity: 0.5, moving: true }));
        let previous = renderer.overlays.clone();
        renderer.report.paper_drawn.store(previous.paper_generation, Ordering::Release);
        assert!(renderer.paper_overlay_ready(&paper));
        renderer.pending_color = Some(Pending { id: 1, color: renderer.color, cancelled: Arc::default(), reply: mpsc::channel().1, ready: true });
        assert!(renderer.adopt_color(renderer.color).unwrap());
        renderer.report.paper_drawn.store(previous.paper_generation, Ordering::Release);
        assert!(!renderer.paper_overlay_ready(&paper));
        renderer.report.paper_drawn.store(renderer.overlays.paper_generation, Ordering::Release);
        assert!(renderer.paper_overlay_ready(&paper));
    }
}
