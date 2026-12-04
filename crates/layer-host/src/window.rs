//! One window's drawing collection shared by the native hosts: membership,
//! parking, switch/resume validity and open adoption. Hosts own ABI, threading,
//! renderer installation and their platform resets.
use crate::{GpuContext, NativeHost, Renderer, RendererOptions};
use layer_core::color::DocumentColor;
use layer_render_wgpu::WgpuRasterizer;
use layer_ui::{
    CommandId, DocumentLocation, DocumentRequest, DocumentSessions, DocumentTabHit,
    HostRequestKind, UiSession,
};
use serde::Deserialize;
use serde_json::{Value, json};

pub trait Parked {
    fn session(&self) -> &UiSession<Renderer>;
    fn session_mut(&mut self) -> &mut UiSession<Renderer>;
}
impl Parked for Box<UiSession<Renderer>> {
    fn session(&self) -> &UiSession<Renderer> {
        self
    }
    fn session_mut(&mut self) -> &mut UiSession<Renderer> {
        self
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum TabRequest {
    PhoneMenu,
    View {
        #[serde(default)]
        width: f32,
    },
    Ready,
    Prepare {
        id: u64,
    },
    EndSwitch,
    Recovery {
        id: u64,
    },
    Adjacent {
        forward: bool,
    },
    Reorder {
        id: u64,
        before: Option<u64>,
    },
    RestoreOrder {
        ids: Vec<u64>,
    },
    Step {
        id: u64,
        forward: bool,
    },
    History {
        redo: bool,
    },
    Drop {
        #[serde(default)]
        id: u64,
        #[serde(default)]
        commit: bool,
        hits: Vec<DocumentTabHit>,
        point: [f32; 2],
        vertical: bool,
    },
    Slide {
        id: u64,
        #[serde(default)]
        commit: bool,
        hits: Vec<DocumentTabHit>,
        clip: layer_ui::Bounds,
        press: [f32; 2],
        point: [f32; 2],
    },
    Storage {
        error: Option<String>,
    },
    ResetClose,
}

/// Worker half of a drawing switch, using the window's shared GPU factory.
pub struct Activation {
    _activity:layer_core::package::session_store::CompactionActivity,
    selected: u64,
    epoch: u64,
    gpu: Option<GpuContext>,
    color: DocumentColor,
    options: RendererOptions,
    retired: Option<Box<WgpuRasterizer>>,
    retirement_barrier: bool,
    renderer: Option<Box<WgpuRasterizer>>,
}
impl Activation {
    pub fn selected(&self) -> u64 {
        self.selected
    }
    pub fn work(&mut self) -> Result<(), String> {
        if let Some(retired) = self.retired.take() {
            if self.retirement_barrier { drop(retired); }
            else { retire_render_resources(retired)?; }
        }
        if self.selected == 0 {
            return Ok(());
        }
        if self.renderer.is_some() {
            return Ok(());
        }
        let gpu = self
            .gpu
            .as_ref()
            .ok_or("The window GPU is unavailable; restart the canvas")?;
        self.renderer = Some(gpu.rasterizer(self.color, &self.options, true)?);
        Ok(())
    }
    pub fn take_renderer(&mut self) -> Option<Box<WgpuRasterizer>> {
        self.renderer.take()
    }
}

#[derive(Default)]
pub(crate) struct WarmTabs(Vec<(u64, Box<WgpuRasterizer>)>);
impl WarmTabs {
    fn park(&mut self, id: u64, mut gpu: Box<WgpuRasterizer>, document: &layer_core::Document, view: layer_render::ViewState, navigator: bool, wake: std::sync::Arc<dyn Fn() + Send + Sync>) -> Option<Box<WgpuRasterizer>> {
        if !gpu.park_warm(document, view, navigator) {
            return Some(gpu);
        }
        gpu.set_preparation_wake(wake);
        let cap = gpu.warm_tab_bytes();
        self.0.push((id, gpu));
        while self.bytes() > cap {
            let _ = retire_render_resources(self.0.remove(0).1);
        }
        None
    }
    fn take(&mut self, id: u64, device: Option<&wgpu::Device>) -> Option<Box<WgpuRasterizer>> {
        let index = self.0.iter().position(|(tab, _)| *tab == id)?;
        let gpu = self.0.remove(index).1;
        if device == Some(gpu.device()) && gpu.keeps_warm() { return Some(gpu); }
        let _ = retire_render_resources(gpu);
        None
    }
    pub(crate) fn retain(&mut self, keep: impl Fn(u64, &WgpuRasterizer) -> bool) {
        let mut index = 0;
        while index < self.0.len() {
            if keep(self.0[index].0, &self.0[index].1) { index += 1; }
            else { let _ = retire_render_resources(self.0.remove(index).1); }
        }
    }
    fn bytes(&self) -> u64 {
        self.0.iter().map(|(_, gpu)| gpu.warm_bytes()).sum()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn cleanup_worker() -> Result<&'static std::sync::mpsc::Sender<Box<dyn Send>>, String> {
    use std::sync::{OnceLock, mpsc};
    static CLEANUP: OnceLock<Result<mpsc::Sender<Box<dyn Send>>, String>> = OnceLock::new();
    let sender = CLEANUP.get_or_init(|| {
        let (sender, incoming) = mpsc::channel();
        std::thread::Builder::new().name("capy-renderer-cleanup".into()).spawn(move || {
            for resources in incoming {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(resources)));
            }
        }).map(|_| sender).map_err(|error| error.to_string())
    });
    sender.as_ref().map_err(Clone::clone)
}
#[cfg(target_arch = "wasm32")]
pub fn retire_render_resources(renderer: Box<WgpuRasterizer>) -> Result<(), String> { drop(renderer); Ok(()) }
#[cfg(not(target_arch = "wasm32"))]
pub fn retire_render_resources(resources: Box<dyn Send>) -> Result<(), String> {
    cleanup_worker()?.send(resources).map_err(|error| error.to_string())
}
pub(crate) fn prepare_cleanup() -> Result<(), String> {
    #[cfg(not(target_arch = "wasm32"))]
    cleanup_worker()?;
    Ok(())
}

pub struct OpenAdoption {
    pub epoch: u64,
    pub revision: u64,
    pub location: Option<DocumentLocation>,
}

pub type SessionIdentityMap = Vec<(u64, u64)>;

pub struct PreparedClose {
    activity:layer_core::package::session_store::CompactionActivity,
    suspended: bool,
    options: RendererOptions,
    selected: u64,
    order: Vec<u64>,
    source: CloseDocumentFence,
    target: Option<(u64, CloseDocumentFence)>,
}

#[derive(PartialEq)]
struct CloseDocumentFence {
    owner: u64,
    artwork: layer_core::authored::PortableId,
    epoch: u64,
    revision: u64,
    working: u64,
    checkpoint: u64,
    saved_checkpoint: u64,
    unpublished: bool,
    location: Option<DocumentLocation>,
    unsaved_name: Option<String>,
    recovered: bool,
    destination: Option<layer_ui::DestinationFingerprint>,
    last_export: Option<layer_ui::session_recovery::SessionExport>,
}
impl CloseDocumentFence {
    fn capture(session: &UiSession<Renderer>) -> Self {
        let document = session.engine().document();
        let layer_ui::SessionDocumentState {camera:_,location,unsaved_name,saved_checkpoint,unpublished,recovered,destination,last_export,saved_rasters:_} = session.session_stamp().state;
        Self {owner:document.owner,artwork:document.artwork.id,epoch:session.state().document_file.epoch,
            revision:document.revision,working:document.working.generation,checkpoint:session.engine().checkpoint(),
            saved_checkpoint,unpublished,location,unsaved_name,recovered,destination,last_export}
    }
}

pub struct DocumentWindow<P> {
    pub documents: DocumentSessions<P>,
    pub gpu: Option<GpuContext>,
    switching: Option<layer_ui::DocumentSwitch>,
}
impl<P> Default for DocumentWindow<P> {
    fn default() -> Self {
        Self::localized(&layer_ui::Localizer::shared(layer_ui::UiLanguage::English))
    }
}
impl<P> DocumentWindow<P> {
    pub fn localized(localization: &layer_ui::Localizer) -> Self {
        Self { documents: DocumentSessions::localized(localization), gpu: None, switching: None }
    }
    pub fn set_localization(&mut self, localization: std::sync::Arc<layer_ui::Localizer>) -> bool {
        self.documents.set_localization(&localization)
    }
}

impl<P: Parked> DocumentWindow<P> {
    pub fn session<'a>(
        &'a self,
        host: &'a NativeHost,
        id: u64,
    ) -> Result<&'a UiSession<Renderer>, String> {
        if id == self.documents.selected() {
            Ok(&host.session)
        } else {
            self.documents
                .parked()
                .find(|(key, _)| **key == id)
                .map(|(_, p)| p.owner.session())
                .ok_or_else(|| layer_ui::DocumentSessionError::TabClosed.message(host.session.localization()))
        }
    }

    pub fn park_ready(&self, host: &NativeHost) -> Result<bool, String> {
        let session = &host.session;
        Ok(session.can_park_document()
            && (session.rendering_suspended()
                || session.state().document_file.close_ready
                || session.retained_document_tiles().try_blobs()?.is_some()))
    }

    pub fn hold_switch(&mut self, host: &mut NativeHost) -> Result<(), String> {
        host.require_document_owner()?;
        self.switching = Some(host.session.hold_document_switch()?);
        Ok(())
    }

    pub fn end_switch(&mut self) -> bool {
        self.switching.take().is_some()
    }

    pub fn adoption_ready(&self, host: &NativeHost) -> Result<bool, String> {
        Ok(!host.document_close_prepared && host.session.can_park_document_after(&opening_requests(&host.session))
            && host.session.retained_document_tiles().try_blobs()?.is_some())
    }

    /// Takes the active renderer and retains its device for later activations.
    pub fn retire_gpu(&mut self, host: &mut NativeHost) -> Option<Box<WgpuRasterizer>> {
        let renderer = host.session.renderer_mut().0.take();
        if let Some(gpu) = &renderer {
            self.gpu = Some(GpuContext::of(gpu));
        }
        renderer
    }

    fn park_warm(&self, host: &mut NativeHost, renderer: Option<Box<WgpuRasterizer>>) -> Option<Box<WgpuRasterizer>> {
        let wake = host.wake_callback();
        let view = host.session.engine().view();
        host.warm.park(self.documents.selected(), renderer?, host.session.engine().document(), view, host.navigator_shown, wake)
    }

    pub fn changed(&self, host: &mut NativeHost) {
        host.warm.retain(|id, _| self.documents.contains_parked(id));
        host.document_count = self.documents.order().len();
        host.document_adopted();
        host.invalidate_snapshot();
    }

    pub fn view(&self, host: &NativeHost, width: f32) -> Value {
        let documents = &self.documents;
        json!({
            "dialog": layer_ui::DrawingSelector::DIALOG,
            "available": host.session.can_switch_document(),
            "tabs": documents.labels(&host.session.state().document_file, |p| &p.session().state().document_file, host.session.localization()),
            "selected": documents.selected(),
            "upcoming_id": documents.upcoming_id(),
            "upcoming_untitled": documents.upcoming_untitled(host.session.localization()),
            "compact": layer_ui::DocumentTabs::compact(width, documents.order().len()),
            "can_undo": documents.can_undo(),
            "can_redo": documents.can_redo(),
            "resident_bytes": documents.resident_bytes(),
            "storage_error": documents.storage_error(),
            "parked_renderers": documents.parked().filter(|(_, p)| p.owner.session().engine().backend().0.is_some()).count(),
            "session_stamps": documents.order().iter().filter_map(|id| self.session(host, *id).ok().map(|session| json!({"id": id, "stamp": session.session_stamp()}))).collect::<Vec<_>>(),
        })
    }

    pub fn request(&mut self, host: &mut NativeHost, request: TabRequest) -> Result<Value, String> {
        if !matches!(&request, TabRequest::View { .. } | TabRequest::PhoneMenu | TabRequest::Ready | TabRequest::EndSwitch | TabRequest::Recovery { .. } | TabRequest::Storage { .. }) {
            host.require_document_owner()?;
        }
        Ok(match request {
            TabRequest::PhoneMenu => {
                if !host.session.state().phone.menu { return Ok(Value::Null); }
                let localization = host.session.localization();
                let labels = self.documents.labels(&host.session.state().document_file, |p| &p.session().state().document_file, localization);
                let selector = layer_ui::DrawingSelector::new(&labels, self.documents.selected(), &host.session.command(CommandId::NewDocument), localization);
                json!(host.session.phone_menu().map(|menu| menu.view(&selector, host.session.state().platform, localization)))
            }
            TabRequest::View { width } => self.view(host, width),
            TabRequest::Prepare { id } => {
                let current = id == self.documents.selected();
                if !current { self.switching = Some(host.session.prepare_document_switch()?); }
                json!({"current": current})
            }
            TabRequest::EndSwitch => { self.end_switch(); Value::Null },
            TabRequest::Ready => json!({
                "available": host.session.can_switch_document(),
                "park": self.park_ready(host)?,
                "close": host.session.command(CommandId::CloseDocument).enabled,
                "approved": host.session.state().document_file.close_ready,
            }),
            TabRequest::Recovery { id } => {
                let s = self.session(host, id)?;
                let mut document = s.recovery_document();
                if !s.state().requests.is_empty()
                    && s.state().requests.iter().all(|r| opening(&r.kind))
                {
                    document.busy = s.capture_artwork().is_err();
                }
                json!(document)
            }
            TabRequest::Adjacent { forward } => json!(self.documents.adjacent(forward)),
            TabRequest::Drop { id, commit, hits, point, vertical } => {
                let target = self.documents.drop_target(&hits, point, vertical);
                if commit && let Some(before) = target {
                    self.arrange(host, |d| { d.reorder(id, before); })?;
                }
                json!(target.map(|before| json!({"before": before})))
            }
            TabRequest::Slide { id, commit, hits, clip, press, point } => {
                let preview = self.documents.drag(id, press, &hits, clip).and_then(|drag| drag.preview(point));
                if commit && let Some(preview) = preview.as_ref().filter(|p| p.attached && !p.in_place) {
                    self.arrange(host, |d| { d.reorder(id, preview.before); })?;
                }
                json!(preview)
            }
            TabRequest::Storage { error } => {
                self.documents.storage_completed(error.map_or(Ok(()), Err));
                Value::Null
            }
            TabRequest::ResetClose => {
                host.session.reset_document_close();
                for (_, parked) in self.documents.parked_mut() {
                    parked.owner.session_mut().reset_document_close();
                }
                self.changed(host);
                Value::Null
            }
            TabRequest::Reorder { id, before } => self.arrange(host, |d| {
                d.reorder(id, before);
            })?,
            TabRequest::RestoreOrder { ids } => {
                let order = self.documents.order();
                let restored = ids.into_iter().filter(|id| order.contains(id)).collect::<Vec<_>>();
                let order = order.iter().copied().filter(|id| !restored.contains(id)).chain(restored.iter().copied()).collect::<Vec<_>>();
                self.documents.restore_order(&order, self.documents.selected())?;
                self.changed(host);
                Value::Null
            }
            TabRequest::Step { id, forward } => self.arrange(host, |d| {
                if let Some(before) = d.step(id, forward) {
                    d.reorder(id, before);
                }
            })?,
            TabRequest::History { redo } => {
                self.arrange(host, |d| if redo { d.redo() } else { d.undo() })?
            }
        })
    }

    fn arrange(
        &mut self,
        host: &mut NativeHost,
        change: impl FnOnce(&mut DocumentSessions<P>),
    ) -> Result<Value, String> {
        if !host.session.can_park_document() {
            return Err("Finish the current operation before reordering drawings".into());
        }
        change(&mut self.documents);
        self.changed(host);
        Ok(Value::Null)
    }

    /// Parks the active drawing and selects `id` (or the drawing after the
    /// approved close). `exchange` receives the incoming parked owner after the
    /// session swap. Returns `None` when `id` is already selected, otherwise the
    /// worker activation and, when closing, the closed owner.
    pub fn switch(
        &mut self,
        host: &mut NativeHost,
        id: u64,
        closing: bool,
        options: RendererOptions,
        exchange: impl FnOnce(&mut P),
    ) -> Result<Option<(Activation, Option<P>)>, String> {
        host.require_document_owner()?;
        if closing {
            let prepared = self.prepare_close(host, options)?;
            return self.commit_close(host, prepared, exchange).map(Some);
        }
        let target = id;
        if target == self.documents.selected() {
            return Ok(None);
        }
        if !self.documents.contains_parked(target) {
            return Err(layer_ui::DocumentSessionError::TabClosed.message(host.session.localization()));
        }
        let activity=layer_core::package::session_store::CompactionActivity::hold();
        host.session.prepare_document_switch()?;
        if !self.park_ready(host)? {
            return Err("Wait for drawing capture before switching drawings".into());
        }
        if target != 0 {
            self.documents
                .parked_owner_mut(target)
                .ok_or_else(|| layer_ui::DocumentSessionError::TabClosed.message(host.session.localization()))?
                .session_mut()
                .inherit_window_state(&host.session)?;
        }
        let tiles = host.session.park_document()?;
        let retired = self.retire_gpu(host);
        let renderer = host.warm.take(target, self.gpu.as_ref().map(|gpu| &gpu.device));
        let retired = self.park_warm(host, retired);
        self.documents.exchange_with(target, tiles, |next| {
            std::mem::swap(&mut *host.session, next.session_mut());
            exchange(next);
        }).map_err(|reason| reason.message(host.session.localization()))?;
        self.changed(host);
        host.startup = Default::default();
        let activation = Activation {
            _activity:activity,
            selected: self.documents.selected(),
            epoch: host.session.state().document_file.epoch,
            gpu: self.gpu.clone(),
            color: host.session.engine().document().composition().color,
            options,
            retired,
            retirement_barrier: false,
            renderer,
        };
        Ok(Some((activation, None)))
    }

    pub fn prepare_close(&mut self, host: &mut NativeHost, options: RendererOptions) -> Result<PreparedClose, String> {
        host.require_document_owner()?;
        if !host.session.state().document_file.close_ready {
            return Err("Confirm closing the drawing first".into());
        }
        if !host.session.can_park_document() || !self.park_ready(host)? {
            return Err(layer_ui::DocumentTransportRefusal::CloseOperation.message(host.session.localization()).to_string());
        }
        if let Some(target) = self.documents.after_close() {
            self.documents.parked_owner_mut(target)
                .ok_or_else(|| layer_ui::DocumentSessionError::TabClosed.message(host.session.localization()))?
                .session_mut().inherit_window_state(&host.session)?;
        }
        let suspended = host.session.rendering_suspended();
        host.session.park_document()?;
        host.document_close_prepared = true;
        host.invalidate_snapshot();
        let target = self.documents.after_close().map(|id| (id, CloseDocumentFence::capture(self.session(host, id).unwrap())));
        Ok(PreparedClose {activity:layer_core::package::session_store::CompactionActivity::hold(),suspended,options,selected:self.documents.selected(),order:self.documents.order().to_vec(),
            source:CloseDocumentFence::capture(&host.session),target})
    }

    fn close_is_current(&self, host: &NativeHost, prepared: &PreparedClose) -> bool {
        host.document_close_prepared && host.session.rendering_suspended() && host.session.state().document_file.close_ready
            && self.documents.selected() == prepared.selected && self.documents.order() == prepared.order
            && CloseDocumentFence::capture(&host.session) == prepared.source
            && prepared.target.as_ref().is_none_or(|(id, fence)| self.session(host, *id).is_ok_and(|session| CloseDocumentFence::capture(session) == *fence))
    }

    pub fn validate_close(&self, host: &NativeHost, prepared: &PreparedClose) -> Result<(), String> {
        if !self.close_is_current(host, prepared) {
            return Err(layer_ui::DocumentTransportRefusal::SnapshotChanged.message(host.session.localization()).to_string());
        }
        Ok(())
    }

    pub fn cancel_close(&mut self, host: &mut NativeHost, prepared: PreparedClose) -> Result<(), String> {
        if !host.document_close_prepared || self.documents.selected() != prepared.selected
            || host.session.engine().document().owner != prepared.source.owner
            || host.session.engine().document().artwork.id != prepared.source.artwork
        {
            return Err(layer_ui::DocumentTransportRefusal::SnapshotChanged.message(host.session.localization()).to_string());
        }
        host.document_close_prepared = false;
        if !prepared.suspended {
            let previous = host.session.state().revision;
            let change = host.session.cancel_document_park()?;
            host.apply_change(previous, change);
        }
        host.session.reset_document_close();
        self.changed(host);
        Ok(())
    }

    pub fn commit_close(&mut self, host: &mut NativeHost, prepared: PreparedClose, exchange: impl FnOnce(&mut P)) -> Result<(Activation, Option<P>), String> {
        self.validate_close(host, &prepared)?;
        let retired = self.retire_gpu(host);
        let closed = self.documents.close_selected().map(|mut next| {
            next.session_mut().inherit_parked_viewport(&host.session);
            std::mem::swap(&mut *host.session, next.session_mut());
            exchange(&mut next);
            next
        });
        host.document_close_prepared = false;
        let renderer = host.warm.take(self.documents.selected(), self.gpu.as_ref().map(|gpu| &gpu.device));
        self.changed(host);
        host.startup = Default::default();
        Ok((Activation {_activity:prepared.activity,selected:self.documents.selected(),epoch:host.session.state().document_file.epoch,
            gpu:self.gpu.clone(),color:host.session.engine().document().composition().color,
            options:prepared.options,retired,retirement_barrier:true,renderer}, closed))
    }

    /// Checks that the activation still targets the selected drawing, its
    /// activation epoch and the window device, and takes the renderer to
    /// install. `None` means the window has no drawing left to activate.
    pub fn resume(
        &self,
        host: &NativeHost,
        job: &mut Activation,
    ) -> Result<Option<Box<WgpuRasterizer>>, String> {
        if job.selected != self.documents.selected()
            || job.epoch != host.session.state().document_file.epoch
            || job.gpu.as_ref().map(|g| &g.device) != self.gpu.as_ref().map(|g| &g.device)
            || host.session.engine().backend().0.is_some()
        {
            return Err("Drawing activation is no longer current".into());
        }
        if job.selected == 0 {
            return Ok(None);
        }
        job.renderer
            .take()
            .map(Some)
            .ok_or_else(|| "Drawing renderer is not prepared".into())
    }

    /// Publishes a prepared drawing as a new tab after its Open/New request
    /// completes. The candidate is taken only on success; the retired window
    /// renderer is returned for destruction off the owner.
    pub fn adopt(
        &mut self,
        host: &mut NativeHost,
        candidate: &mut Option<Box<UiSession<Renderer>>>,
        open: OpenAdoption,
        begin_commit: impl FnOnce() -> bool,
        park: impl FnOnce(Box<UiSession<Renderer>>) -> P,
    ) -> Result<Option<Box<WgpuRasterizer>>, String> {
        self.adopt_prepared(host, candidate, open, false, begin_commit, park)
    }

    pub fn adopt_session(
        &mut self,
        host: &mut NativeHost,
        candidate: &mut Option<Box<UiSession<Renderer>>>,
        open: OpenAdoption,
        begin_commit: impl FnOnce() -> bool,
        park: impl FnOnce(Box<UiSession<Renderer>>) -> P,
    ) -> Result<Option<Box<WgpuRasterizer>>, String> {
        self.adopt_prepared(host, candidate, open, true, begin_commit, park)
    }

    pub fn restore_sessions(
        &mut self,
        host: &mut NativeHost,
        candidates: &mut Vec<(u64, Box<UiSession<Renderer>>)>,
        selected: u64,
        stamp: layer_ui::SessionStamp,
        mut park: impl FnMut(Box<UiSession<Renderer>>) -> P,
    ) -> Result<Vec<Box<WgpuRasterizer>>, String> {
        host.require_document_owner()?;
        if self.documents.order().len() != 1 || !host.session.can_replace_startup_session(&stamp) {
            return Err(layer_ui::DocumentTransportRefusal::SnapshotChanged.message(host.session.localization()).to_string());
        }
        let order: Vec<_> = candidates.iter().map(|(id, _)| *id).collect();
        let unique: std::collections::BTreeSet<_> = order.iter().copied().collect();
        if order.is_empty() || unique.len() != order.len() || unique.contains(&0)
            || unique.contains(&u64::MAX) || !unique.contains(&selected)
        {
            return Err("The restored drawing membership is invalid".into());
        }
        let mut identities = DocumentSessions::<()>::localized(host.session.localization());
        for id in &order { identities.restore_identity(*id)?; }
        let mut metadata = 0usize;
        for (id, candidate) in candidates.iter() {
            if candidate.engine().backend().0.is_some() {
                if device(candidate) != device(&host.session) {
                    return Err(layer_ui::DocumentTransportRefusal::RecoveryGpuChanged.message(host.session.localization()).to_string());
                }
            } else if *id == selected || !candidate.rendering_suspended() {
                return Err(layer_ui::DocumentTransportRefusal::RecoveryGpuChanged.message(host.session.localization()).to_string());
            }
            let tiles = candidate.retained_document_tiles();
            if !candidate.can_park_document() || tiles.try_blobs()?.is_none() {
                return Err(layer_ui::DocumentTransportRefusal::RestoreOperation.message(host.session.localization()).to_string());
            }
            metadata = metadata.saturating_add(tiles.metadata_bytes);
        }
        if metadata > self.documents.budget.metadata {
            return Err(layer_ui::DocumentSessionError::MetadataBudgetExceeded.message(host.session.localization()));
        }
        for (id, candidate) in candidates.iter_mut() {
            candidate.set_document_replacement(false);
            if *id != selected { candidate.park_document()?; }
            candidate.inherit_restored_window_state(&host.session)?;
            if *id == selected && host.session.state().document_file.close_ready {
                candidate.request_session_close()?;
            }
        }
        let active = candidates.iter().position(|(id, _)| *id == selected).unwrap();
        let selected_candidate = candidates.remove(active);
        candidates.push(selected_candidate);
        let mut restored = DocumentSessions::localized(host.session.localization());
        restored.budget = self.documents.budget;
        let mut retired = Vec::new();
        let mut iter = candidates.drain(..);
        let (id, mut current) = iter.next().unwrap();
        restored.restore_identity(id).expect("validated restored identity");
        for (id, incoming) in iter {
            let tiles = current.retained_document_tiles();
            if let Some(renderer) = current.renderer_mut().0.take() { retired.push(renderer); }
            restored.append(park(current), tiles, host.session.localization());
            restored.restore_identity(id).expect("validated restored identity");
            current = incoming;
        }
        restored.restore_order(&order, selected).expect("validated restored membership");
        if let Some(renderer) = self.retire_gpu(host) { retired.push(renderer); }
        let outgoing = std::mem::replace(&mut host.session, current);
        self.documents = restored;
        self.changed(host);
        drop(outgoing);
        Ok(retired)
    }

    pub fn append_restored_sessions(
        &mut self,
        host: &mut NativeHost,
        candidates: &mut Vec<(u64, Box<UiSession<Renderer>>)>,
        mut park: impl FnMut(Box<UiSession<Renderer>>) -> P,
    ) -> Result<(SessionIdentityMap, Vec<Box<WgpuRasterizer>>), String> {
        host.require_document_owner()?;
        if !host.session.can_park_document() || self.documents.selected() == 0 {
            return Err(layer_ui::DocumentTransportRefusal::RestoreOperation.message(host.session.localization()).to_string());
        }
        let mut metadata = host.session.retained_document_tiles().metadata_bytes;
        for (_, existing) in self.documents.parked() { metadata = metadata.saturating_add(existing.tiles.metadata_bytes); }
        let mut identities = DocumentSessions::<()>::localized(host.session.localization());
        let mut unique = std::collections::BTreeSet::new();
        for (id, candidate) in candidates.iter() {
            identities.restore_identity(*id)?;
            if !unique.insert(*id) { return Err("The restored drawing membership is invalid".into()); }
            if device(candidate) != device(&host.session) {
                return Err(layer_ui::DocumentTransportRefusal::RecoveryGpuChanged.message(host.session.localization()).to_string());
            }
            let tiles = candidate.retained_document_tiles();
            if !candidate.can_park_document() || tiles.try_blobs()?.is_none() {
                return Err(layer_ui::DocumentTransportRefusal::RestoreOperation.message(host.session.localization()).to_string());
            }
            self.documents.admit(&host.session.retained_document_tiles(), candidate.engine().document())
                .map_err(|reason| reason.message(host.session.localization()))?;
            metadata = metadata.saturating_add(tiles.metadata_bytes);
        }
        if metadata > self.documents.budget.metadata {
            return Err(layer_ui::DocumentSessionError::MetadataBudgetExceeded.message(host.session.localization()));
        }
        for (_, candidate) in candidates.iter_mut() {
            candidate.set_document_replacement(false);
            candidate.park_document()?;
            candidate.inherit_restored_window_state(&host.session)?;
        }
        let mut mapping = Vec::with_capacity(candidates.len());
        let mut retired = Vec::with_capacity(candidates.len());
        self.documents.reserve_identities(&candidates.iter().map(|(id, _)| *id).collect::<Vec<_>>())?;
        for (old, mut candidate) in candidates.drain(..) {
            let tiles = candidate.retained_document_tiles();
            if let Some(renderer) = candidate.renderer_mut().0.take() { retired.push(renderer); }
            let id = if self.documents.order().contains(&old) {
                self.documents.append_parked(park(candidate), tiles, host.session.localization())
            } else {
                self.documents.append_parked_with_id(old, park(candidate), tiles, host.session.localization())
                    .unwrap_or_else(|_| unreachable!("validated restored identity"));
                old
            };
            mapping.push((old, id));
        }
        self.changed(host);
        Ok((mapping, retired))
    }

    pub fn hydrate_restored(
        &mut self,
        host: &mut NativeHost,
        candidate: &mut Option<Box<UiSession<Renderer>>>,
        id: u64,
        park: impl FnOnce(Box<UiSession<Renderer>>) -> P,
    ) -> Result<(u64, Option<Box<WgpuRasterizer>>), String> {
        host.require_document_owner()?;
        let next = candidate.as_mut().ok_or("Project preparation is incomplete")?;
        let mut identities = DocumentSessions::<()>::localized(host.session.localization());
        identities.restore_identity(id)?;
        if self.documents.selected() == 0 {
            return Err(layer_ui::DocumentTransportRefusal::RestoreOperation.message(host.session.localization()).to_string());
        }
        if next.engine().backend().0.is_some() {
            if device(next) != device(&host.session) {
                return Err(layer_ui::DocumentTransportRefusal::RecoveryGpuChanged.message(host.session.localization()).to_string());
            }
        } else if !next.rendering_suspended() {
            return Err(layer_ui::DocumentTransportRefusal::RestoreOperation.message(host.session.localization()).to_string());
        }
        let tiles = next.retained_document_tiles();
        if !next.can_park_document() || tiles.try_blobs()?.is_none() {
            return Err(layer_ui::DocumentTransportRefusal::RestoreOperation.message(host.session.localization()).to_string());
        }
        self.documents.admit(&host.session.retained_document_tiles(), next.engine().document())
            .map_err(|reason| reason.message(host.session.localization()))?;
        let metadata = self.documents.parked().fold(host.session.retained_document_tiles().metadata_bytes, |n, (_, parked)| n.saturating_add(parked.tiles.metadata_bytes));
        if metadata.saturating_add(tiles.metadata_bytes) > self.documents.budget.metadata {
            return Err(layer_ui::DocumentSessionError::MetadataBudgetExceeded.message(host.session.localization()));
        }
        next.set_document_replacement(false);
        next.park_document()?;
        next.inherit_restored_window_state(&host.session)?;
        let mut next = candidate.take().unwrap();
        let retired = next.renderer_mut().0.take();
        let id = if self.documents.order().contains(&id) {
            self.documents.append_parked(park(next), tiles, host.session.localization())
        } else {
            self.documents.append_parked_with_id(id, park(next), tiles, host.session.localization())
                .unwrap_or_else(|_| unreachable!("validated restored identity"));
            id
        };
        host.document_count = self.documents.order().len();
        host.invalidate_snapshot();
        host.dirty = true;
        Ok((id, retired))
    }

    fn adopt_prepared(
        &mut self,
        host: &mut NativeHost,
        candidate: &mut Option<Box<UiSession<Renderer>>>,
        open: OpenAdoption,
        restored: bool,
        begin_commit: impl FnOnce() -> bool,
        park: impl FnOnce(Box<UiSession<Renderer>>) -> P,
    ) -> Result<Option<Box<WgpuRasterizer>>, String> {
        host.require_document_owner()?;
        let next = candidate
            .as_mut()
            .ok_or("Project preparation is incomplete")?;
        if device(next) != device(&host.session) {
            return Err("The canvas changed while preparing this drawing; open it again".into());
        }
        if host.session.state().document_file.epoch != open.epoch
            || host.session.engine().document().revision != open.revision
        {
            return Err("The drawing changed while opening; try again".into());
        }
        if !self.adoption_ready(host)? {
            return Err(layer_ui::DocumentTransportRefusal::OpenOperation.message(host.session.localization()).to_string());
        }
        self.documents
            .admit(&host.session.retained_document_tiles(), next.engine().document()).map_err(|reason| reason.message(host.session.localization()))?;
        if !restored {
            next.initialize_document_location(open.location)?;
        }
        next.set_document_replacement(false);
        next.inherit_window_state(&host.session)?;
        if restored {
            next.restore_editing(host.session.editing_state())?;
        } else {
            next.inherit_initial_drawing_tools(&host.session)?;
            next.inherit_new_drawing_name(&host.session);
        }
        if !begin_commit() {
            return Err("Document operation cancelled".into());
        }
        for id in opening_requests(&host.session) {
            host.session.complete_document_request(id, Ok(true))?;
        }
        let tiles = host.session.park_document()?;
        let retired = self.retire_gpu(host);
        let retired = self.park_warm(host, retired);
        let outgoing = std::mem::replace(&mut host.session, candidate.take().unwrap());
        self.documents.append(park(outgoing), tiles, host.session.localization());
        self.changed(host);
        Ok(retired)
    }
}

fn device(session: &UiSession<Renderer>) -> Option<&wgpu::Device> {
    session.engine().backend().0.as_ref().map(|g| g.device())
}

fn opening_requests(session: &UiSession<Renderer>) -> Vec<u32> {
    session.state().requests.iter().filter_map(|r| opening(&r.kind).then_some(r.id)).collect()
}

fn opening(kind: &HostRequestKind) -> bool {
    matches!(
        kind,
        HostRequestKind::Document {
            request: DocumentRequest::New | DocumentRequest::Open | DocumentRequest::Paste { mode: layer_ui::PasteMode::NewImage }
                | DocumentRequest::ChangeColor { operation: layer_ui::DocumentColorOperation::Convert }
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open::OpenEnvironment;
    use layer_ui::{LayerAction, UiAction, UiInput};
    use std::time::{Duration, Instant};

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn renderer_cleanup_does_not_hold_the_activation_worker() {
        use std::sync::mpsc;
        struct Resource(mpsc::Sender<std::thread::ThreadId>, mpsc::Receiver<()>, mpsc::Sender<()>);
        impl Drop for Resource {
            fn drop(&mut self) {
                self.0.send(std::thread::current().id()).unwrap();
                self.1.recv().unwrap();
                self.2.send(()).unwrap();
            }
        }
        let (entered, cleanup) = mpsc::channel();
        let (release, waiting) = mpsc::channel();
        let (destroyed, complete) = mpsc::channel();
        let (accepted, activation) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            retire_render_resources(Box::new(Resource(entered, waiting, destroyed))).unwrap();
            accepted.send(std::thread::current().id()).unwrap();
        });
        let result = activation.recv_timeout(Duration::from_secs(5));
        let cleanup_thread = cleanup.recv_timeout(Duration::from_secs(5));
        assert!(complete.try_recv().is_err());
        release.send(()).unwrap();
        worker.join().unwrap();
        assert_ne!(result.expect("Activation waited for cleanup"), cleanup_thread.unwrap());
        complete.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn conversion_copy_is_completed_before_parking_the_original_drawing() {
        assert!(opening(&HostRequestKind::Document { request: DocumentRequest::ChangeColor {
            operation: layer_ui::DocumentColorOperation::Convert,
        } }));
        for operation in [layer_ui::DocumentColorOperation::Assign, layer_ui::DocumentColorOperation::Depth] {
            assert!(!opening(&HostRequestKind::Document { request: DocumentRequest::ChangeColor { operation } }));
        }
        assert!(!opening(&HostRequestKind::SoftProofSetup));
    }

    type Window = DocumentWindow<Box<UiSession<Renderer>>>;

    fn host() -> crate::test_storage::StoredHost {
        host_on(layer_ui::Platform::Mac)
    }
    fn host_on(platform: layer_ui::Platform) -> crate::test_storage::StoredHost {
        host_in(platform, desktop_memory())
    }
    fn host_in(platform: layer_ui::Platform, budget: layer_core::MemoryBudget) -> crate::test_storage::StoredHost {
        let document = layer_core::Document::new(layer_core::authored::PortableId::random(), 64, 48, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let gpu = desktop_gpu(document.composition().color, budget);
        host_with(platform, gpu, document, [64, 48])
    }
    fn desktop_memory() -> layer_core::MemoryBudget {
        layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { total_bytes: Some(16 << 30), available_bytes: Some(8 << 30), ..Default::default() })
    }
    fn desktop_gpu(color: layer_core::color::DocumentColor, budget: layer_core::MemoryBudget) -> Box<WgpuRasterizer> {
        WgpuRasterizer::new_native_headless_in(color, layer_core::DeviceMemoryFacts { budget_bytes: Some(4 << 30), ..Default::default() }, budget).unwrap()
    }
    fn host_with(platform: layer_ui::Platform, gpu: Box<WgpuRasterizer>, document: layer_core::Document, viewport: [u32; 2]) -> crate::test_storage::StoredHost {
        let mut host = NativeHost::new(platform).unwrap();
        *host.session = UiSession::new(Renderer(Some(gpu)), document, viewport, platform).unwrap();
        let mut host=crate::test_storage::StoredHost::new(host);
        host.session.set_document_replacement(false);
        settle(&mut host);
        host
    }

    fn settle(host: &mut NativeHost) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            host.prepare_canvas_frame(0, 0, true).unwrap();
            let gpu = host.session.engine().backend().0.as_ref().unwrap();
            gpu.device().poll(wgpu::PollType::Poll).unwrap();
            if host.session.can_park_document()
                && host
                    .session
                    .retained_document_tiles()
                    .try_blobs()
                    .unwrap()
                    .is_some()
            {
                return;
            }
            assert!(Instant::now() < deadline, "drawing did not settle");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn invoke(host: &mut NativeHost, command: CommandId) {
        host.dispatch(UiAction::Invoke { command }).unwrap();
    }

    fn fill(host: &mut NativeHost) {
        invoke(host, CommandId::SelectAll);
        host.dispatch(UiAction::Layer {
            action: LayerAction::FillSelection,
        })
        .unwrap();
        invoke(host, CommandId::Deselect);
        settle(host);
    }

    fn opened(host: &NativeHost) -> OpenAdoption {
        OpenAdoption {
            epoch: host.session.state().document_file.epoch,
            revision: host.session.engine().document().revision,
            location: None,
        }
    }

    fn candidate(window: &Window, host: &NativeHost) -> Option<Box<UiSession<Renderer>>> {
        let project = layer_ui::NewDocumentOptions::default().project(&layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        prepared(window, host, project)
    }

    fn prepared(window: &Window, host: &NativeHost, project: layer_core::Document) -> Option<Box<UiSession<Renderer>>> {
        let admission = window
            .documents
            .admission(&host.session.retained_document_tiles());
        let environment =
            OpenEnvironment::capture(&host.session, admission, Default::default()).unwrap();
        Some(environment.prepare(project, || false).unwrap())
    }

    fn settle_candidate(candidate: &mut UiSession<Renderer>) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            candidate.frame(0, 0).unwrap();
            candidate.engine().backend().0.as_ref().unwrap().device().poll(wgpu::PollType::Poll).unwrap();
            if candidate.can_park_document() && candidate.retained_document_tiles().try_blobs().unwrap().is_some() { return; }
            assert!(Instant::now() < deadline, "restored drawing did not settle");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn open(window: &mut Window, host: &mut NativeHost) {
        let next = candidate(window, host);
        open_with(window, host, next);
    }

    fn open_with(window: &mut Window, host: &mut NativeHost, mut next: Option<Box<UiSession<Renderer>>>) {
        let open = opened(host);
        drop(window.adopt(host, &mut next, open, || true, |s| s).unwrap());
        settle(host);
    }

    fn switch(window: &mut Window, host: &mut NativeHost, id: u64) -> Activation {
        let (activation, closed) = window
            .switch(host, id, false, Default::default(), |_| {})
            .unwrap()
            .unwrap();
        assert!(closed.is_none());
        activation
    }

    fn resume(window: &mut Window, host: &mut NativeHost, activation: &mut Activation) {
        let gpu = window.resume(host, activation).unwrap().unwrap();
        host.session.replace_renderer(Renderer(Some(gpu))).unwrap();
        window.changed(host);
        settle(host);
    }

    fn finish(host: crate::test_storage::StoredHost, window: Window) {
        drop(window);
        drop(host);
        layer_render_wgpu::finish_shader_compiler_shutdown();
    }

    fn digests(host: &NativeHost) -> Vec<[u8; 32]> {
        session_digests(&host.session)
    }

    fn session_digests(session: &UiSession<Renderer>) -> Vec<[u8; 32]> {
        let tiles = session.retained_document_tiles();
        let mut digests: Vec<_> = tiles.blobs().unwrap().iter().map(|b| b.content_digest().unwrap()).collect();
        digests.sort();
        digests
    }

    #[test]
    fn clipboard_drawing_adoption_keeps_the_source_and_cancels_before_commit() {
        let mut host = host();
        let mut window = Window::default();
        fill(&mut host);
        let original = host.session.engine().document().clone();
        let original_id = window.documents.selected();
        invoke(&mut host, CommandId::PasteAsNewImage);
        let request = host.session.state().requests[0].id;
        let source = layer_core::color::source::rgba8_source([7, 5], |_, _| [31, 72, 145, 90]);
        let project = layer_ui::clipboard_document(vec![("Clipboard".into(), std::sync::Arc::unwrap_or_clone(source))], Default::default(), host.session.localization()).unwrap();
        let environment = OpenEnvironment::capture(&host.session, window.documents.admission(&host.session.retained_document_tiles()), Default::default()).unwrap();
        let mut next = Some(environment.prepare(project, || false).unwrap());
        let adoption = opened(&host);
        assert!(window.adopt(&mut host, &mut next, adoption, || false, |s| s).is_err());
        assert!(next.is_some());
        assert!(host.session.document_request(request).is_ok());
        assert_eq!(*host.session.engine().document(), original);
        let adoption = opened(&host);
        drop(window.adopt(&mut host, &mut next, adoption, || true, |s| s).unwrap());
        settle(&mut host);
        assert_eq!(window.documents.order().len(), 2);
        assert_ne!(window.documents.selected(), original_id);
        assert_eq!(host.session.engine().document().composition().size, [7, 5]);
        assert!(host.session.state().document_file.modified);
        assert!(host.session.state().document_file.location.is_none());
        assert!(host.session.state().requests.is_empty());
        assert_eq!(window.session(&host, original_id).unwrap().engine().document().owner, original.owner);
        finish(host, window);
    }

    #[test]
    fn new_drawing_adoption_waits_for_its_settings_save_and_refusal_keeps_the_request() {
        use layer_ui::NewDrawingAction as A;
        let mut host = host();
        let mut window = Window::default();
        invoke(&mut host, CommandId::NewDocument);
        for action in [A::Open { screen: None, untitled: 2 }, A::Unit { unit: layer_ui::LengthUnit::Px }, A::Width { value: 128. }, A::Height { value: 96. }, A::Create] {
            host.dispatch(UiAction::NewDrawing { action }).unwrap();
        }
        let id = |host: &NativeHost, settings: bool| host.session.state().requests.iter()
            .find(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. }) == settings).unwrap().id;
        let (new, save) = (id(&host, false), id(&host, true));
        let environment = OpenEnvironment::capture(&host.session, window.documents.admission(&host.session.retained_document_tiles()), Default::default()).unwrap();
        let mut next = Some(environment.prepare(environment.new_drawing(None).unwrap().0, || false).unwrap());
        let adoption = opened(&host);
        let refused = window.adopt(&mut host, &mut next, adoption, || true, |s| s).err().unwrap();
        assert!(next.is_some());
        assert_eq!(host.session.document_request(new).err(), None, "{refused}");
        assert!(!window.adoption_ready(&host).unwrap());
        host.dispatch(UiAction::CompleteRequest { id: save, error: None }).unwrap();
        assert!(window.adoption_ready(&host).unwrap());
        let adoption = opened(&host);
        drop(window.adopt(&mut host, &mut next, adoption, || true, |s| s).unwrap());
        settle(&mut host);
        assert!(host.session.state().requests.is_empty());
        assert_eq!(window.documents.order().len(), 2);
        assert_eq!(host.session.engine().document().composition().size, [128, 96]);
        finish(host, window);
    }

    #[test]
    fn converted_copy_opens_as_an_unsaved_drawing_and_preserves_its_source() {
        let mut host = host();
        let mut window = Window::default();
        fill(&mut host);
        let original = host.session.engine().document().clone();
        let original_id = window.documents.selected();
        let original_epoch = host.session.state().document_file.epoch;
        invoke(&mut host, CommandId::ConvertColorSpace);
        let mut task = crate::tasks::ColorTask::capture(&host.session, None, layer_core::color::RgbSpace::Srgb).unwrap();
        task.work(Some(layer_color::DocumentColorChange::Convert {
            space: layer_core::color::RgbSpace::DisplayP3, options: Default::default(),
        }), true, Default::default()).unwrap();
        task.validate(&host, false).unwrap();
        assert!(task.validate(&host, true).is_err());
        assert!(task.copy_document(true).is_err());
        let project = task.copy_document(false).unwrap();
        assert_eq!(project.composition().color.space, layer_core::color::RgbSpace::DisplayP3);
        assert_eq!(*host.session.engine().document(), original);
        let environment = OpenEnvironment::capture(&host.session, window.documents.admission(&host.session.retained_document_tiles()), Default::default()).unwrap();
        let mut next = Some(environment.prepare(project, || false).unwrap());
        let adoption = opened(&host);
        assert!(window.adopt(&mut host, &mut next, adoption, || false, |s| s).is_err());
        task.validate(&host, false).unwrap();
        let adoption = opened(&host);
        drop(window.adopt(&mut host, &mut next, adoption, || true, |s| s).unwrap());
        settle(&mut host);
        assert_eq!(window.documents.order().len(), 2);
        assert_ne!(window.documents.selected(), original_id);
        assert!(host.session.state().document_file.modified);
        assert!(host.session.state().document_file.location.is_none());
        assert!(host.session.state().requests.is_empty());
        assert!(task.validate(&host, false).is_err());
        assert_eq!(window.session(&host, original_id).unwrap().engine().document(), &original);
        let mut activation = switch(&mut window, &mut host, original_id);
        activation.work().unwrap();
        resume(&mut window, &mut host, &mut activation);
        assert_eq!(host.session.engine().document().artwork, original.artwork);
        assert_eq!(host.session.engine().document().revision, original.revision);
        assert_eq!(host.session.engine().document().owner, original.owner);
        assert!(host.session.state().document_file.epoch > original_epoch);
        assert!(task.validate(&host, false).is_err(), "returning to the source cannot revive a completed color task");
        drop(task);
        finish(host, window);
    }

    #[test]
    fn parked_spill_keeps_exact_redo_pixels() {
        let mut host = host();
        let mut window = Window::default();
        fill(&mut host);
        let exact = digests(&host);
        invoke(&mut host, CommandId::Undo);
        settle(&mut host);
        open(&mut window, &mut host);
        assert_eq!(window.documents.order(), [1, 2]);
        window.documents.budget.inactive_ram = 0;
        let directory = std::env::temp_dir().join(format!("capy-window-{}", std::process::id()));
        while let Some((id,tiles)) = window.documents.spill_candidate() {
            let mut store=pollster::block_on(layer_core::package::session_store::SessionStore::open(&directory.join(id.to_string()))).unwrap();
            pollster::block_on(store.make_durable(&tiles,&std::sync::atomic::AtomicBool::new(false))).unwrap();
        }
        assert_eq!(window.documents.resident_bytes(), 0);
        let mut activation = switch(&mut window, &mut host, 1);
        activation.work().unwrap();
        resume(&mut window, &mut host, &mut activation);
        invoke(&mut host, CommandId::Redo);
        settle(&mut host);
        assert_eq!(digests(&host), exact);
        let _ = std::fs::remove_dir_all(directory);
        finish(host, window);
    }

    fn presented(host: &mut NativeHost) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !host.session.engine().backend().0.as_ref().unwrap().has_presentable_frame() {
            assert!(Instant::now() < deadline, "the drawing never presented");
            host.prepare_canvas_frame(0, 0, true).unwrap();
            std::thread::sleep(Duration::from_millis(2));
        }
        settle(host);
    }

    fn install(window: &mut Window, host: &mut NativeHost, mut activation: Activation) {
        activation.work().unwrap();
        let gpu = window.resume(host, &mut activation).unwrap().unwrap();
        host.replace_renderer(Renderer(Some(gpu))).unwrap();
        window.changed(host);
    }

    fn warm_switch(window: &mut Window, host: &mut NativeHost, id: u64) {
        let activation = switch(window, host, id);
        install(window, host, activation);
    }

    fn pressure(host: &NativeHost, budget: &layer_core::MemoryBudget) -> layer_core::MemoryOwner {
        let device = host.session.engine().backend().0.as_ref().unwrap().renderer_factory().memory_device();
        let active = budget.register_owner(layer_core::MemoryOwnerKind::Other, layer_core::MemoryClass::Visible, Some(device));
        active.report(layer_core::MemoryReport { demand_gpu_bytes: u64::MAX, ..Default::default() });
        budget.flush_reports();
        active
    }

    #[test]
    fn a_warm_switch_presents_the_retained_drawing_on_the_first_frame() {
        let mut host = host();
        let mut window = Window::default();
        fill(&mut host);
        let filled = window.documents.selected();
        open(&mut window, &mut host);
        assert_eq!(host.warm.0.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [filled], "the drawing left for a new one stays warm");
        warm_switch(&mut window, &mut host, filled);
        assert!(host.warm.0.iter().map(|(id, _)| *id).eq([2]), "the drawing switched away from stays warm");
        let gpu = host.session.engine().backend();
        assert!(layer_render::CanvasRenderer::showing_drawing(gpu) && gpu.0.as_ref().unwrap().has_presentable_frame(), "the first frame after a warm switch presents the retained drawing");
        assert!(host.startup.canvas_ready, "a warm drawing needs no canvas startup");
        settle(&mut host);
        finish(host, window);
    }

    #[test]
    fn warm_switches_between_two_equal_blank_drawings_present_each_retained_drawing() {
        let mut host = host();
        let mut window = Window::default();
        presented(&mut host);
        let first = window.documents.selected();
        let blank = layer_core::Document::new(layer_core::authored::PortableId::random(), 64, 48, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let next = prepared(&window, &host, blank);
        open_with(&mut window, &mut host, next);
        presented(&mut host);
        for target in [first, window.documents.selected(), first] {
            assert!(host.warm.0.iter().any(|(id, _)| *id == target), "drawing {target} stays warm in the background");
            warm_switch(&mut window, &mut host, target);
            for frames in 0..2 {
                let gpu = host.session.engine().backend();
                assert!(layer_render::CanvasRenderer::showing_drawing(gpu) && gpu.0.as_ref().unwrap().has_presentable_frame(), "drawing {target} presents its retained picture after {frames} frames");
                host.prepare_canvas_frame(0, 0, true).unwrap();
            }
        }
        finish(host, window);
    }

    #[test]
    fn a_dab_after_a_warm_switch_is_accepted_within_two_frames() {
        let mut host = host();
        let mut window = Window::default();
        let first = window.documents.selected();
        open(&mut window, &mut host);
        warm_switch(&mut window, &mut host, first);
        let transform = layer_core::Affine(host.session.state().camera.document_to_surface());
        let at = transform.map(layer_core::Point { x: 32., y: 24. });
        let down = 1_000_000_000u64;
        let records = [f64::from(at.x), f64::from(at.y), 0.5, 0., 0., 0., 0., down as f64, 1.,
            f64::from(at.x) + 4., f64::from(at.y), 0.5, 0., 0., 0., 0., (down + 8_000_000) as f64, 2.];
        let view_revision = host.session.state().camera.revision;
        host.pointer_batch(crate::PointerBatch { id: 7, tool: 0, button: 0, records: &records, predicted: false, view_revision, device_flags: layer_engine::SampleFlags(0) }).unwrap();
        for frame in 1..=2 {
            host.prepare_canvas_frame(down + frame * 8_000_000, down + frame * 8_000_000, true).unwrap();
        }
        assert!(host.session.engine().metrics().last_consumed_paint_ns >= down, "the pen-down after a warm switch paints within two frames");
        finish(host, window);
    }

    #[test]
    fn a_4k_drawing_of_32_layers_and_a_photo_alternating_on_a_12_gb_tablet_resume_warm_on_every_switch() {
        let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { total_bytes: Some(12 << 30), available_bytes: Some(6 << 30), tablet: true, ..Default::default() });
        let document = layer_core::Document::new(layer_core::authored::PortableId::random(), 3840, 2160, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let gpu = WgpuRasterizer::new_native_headless_in(document.composition().color, layer_core::DeviceMemoryFacts { unified: true, ..Default::default() }, budget).unwrap();
        let mut host = host_with(layer_ui::Platform::Android, gpu, document, [2880, 1800]);
        let mut window = Window::default();
        for _ in 1..32 { invoke(&mut host, CommandId::AddLayer); }
        host.dispatch(UiAction::SetZoom { zoom: 0.6455 }).unwrap();
        let drawing = window.documents.selected();
        let records = stroke(&window, &host, drawing, 1_000_000_000);
        pen(&mut host, 7, &records);
        settle_strokes(&mut host);
        presented(&mut host);
        let source = layer_core::color::source::rgba8_source([3000, 2000], |x, y| [(x % 251) as u8, (y % 241) as u8, ((x + y) % 239) as u8, 255]);
        let photo = layer_ui::clipboard_document(vec![("Photo".into(), std::sync::Arc::unwrap_or_clone(source))], Default::default(), host.session.localization()).unwrap();
        let next = prepared(&window, &host, photo);
        open_with(&mut window, &mut host, next);
        presented(&mut host);
        let photo = window.documents.selected();
        let cap = host.session.engine().backend().0.as_ref().unwrap().warm_tab_bytes();
        assert_eq!(cap, 192 << 20);
        let mut parked = std::collections::HashMap::new();
        for target in [drawing, photo, drawing, photo] {
            parked.extend(host.warm.0.iter().map(|(id, gpu)| (*id, gpu.warm_bytes())));
            let activation = switch(&mut window, &mut host, target);
            assert!(activation.renderer.is_some(), "switching to {target} built a new renderer; parked bytes {parked:?}, cap {cap}");
            install(&mut window, &mut host, activation);
            let gpu = host.session.engine().backend();
            assert!(layer_render::CanvasRenderer::showing_drawing(gpu) && gpu.0.as_ref().unwrap().has_presentable_frame(), "switching to {target} presents the retained drawing on its first frame");
            presented(&mut host);
        }
        assert!(parked[&drawing] <= cap && parked[&photo] <= cap && parked[&drawing] + parked[&photo] > cap, "parked bytes {parked:?} must each fit the {cap} cap and together exceed it");
        finish(host, window);
    }

    #[test]
    fn background_drawings_stay_within_the_warm_cap() {
        let mut host = host();
        let mut window = Window::default();
        for _ in 0..3 { open(&mut window, &mut host); }
        let cap = host.session.engine().backend().0.as_ref().unwrap().warm_tab_bytes();
        assert!(!host.warm.0.is_empty() && host.warm.bytes() <= cap, "{} warm bytes over the {cap} cap", host.warm.bytes());
        assert!(host.warm.0.iter().all(|(id, _)| window.documents.contains_parked(*id)));
        finish(host, window);
    }

    #[test]
    fn rapid_back_and_forth_warm_switches_never_stall_or_lose_pixels() {
        let mut host = host();
        let mut window = Window::default();
        fill(&mut host);
        let first = window.documents.selected();
        let filled = digests(&host);
        open(&mut window, &mut host);
        let second = window.documents.selected();
        for round in 0..6 {
            warm_switch(&mut window, &mut host, if round % 2 == 0 { first } else { second });
            host.prepare_canvas_frame(0, 0, true).unwrap();
        }
        settle(&mut host);
        assert_eq!(window.documents.selected(), second);
        assert!(host.warm.0.iter().map(|(id, _)| *id).eq([first]));
        warm_switch(&mut window, &mut host, first);
        settle(&mut host);
        assert_eq!(digests(&host), filled);
        finish(host, window);
    }

    #[test]
    fn an_evicted_background_drawing_switches_cold_without_stalling() {
        let mut host = host();
        let mut window = Window::default();
        fill(&mut host);
        let first = window.documents.selected();
        let filled = digests(&host);
        open(&mut window, &mut host);
        host.warm.retain(|_, _| false);
        warm_switch(&mut window, &mut host, first);
        assert!(!layer_render::CanvasRenderer::showing_drawing(host.session.engine().backend()), "an evicted drawing has no retained display");
        presented(&mut host);
        assert_eq!(digests(&host), filled);
        finish(host, window);
    }

    #[test]
    fn a_background_drawing_from_a_replaced_gpu_switches_cold_on_the_new_one() {
        let mut host = host();
        let mut window = Window::default();
        fill(&mut host);
        let first = window.documents.selected();
        open(&mut window, &mut host);
        assert!(host.warm.0.iter().map(|(id, _)| *id).eq([first]));
        let color = host.session.engine().document().composition().color;
        let recovered = desktop_gpu(color, desktop_memory());
        let device = recovered.device().clone();
        drop(host.replace_renderer(Renderer(Some(recovered))).unwrap());
        presented(&mut host);
        warm_switch(&mut window, &mut host, first);
        presented(&mut host);
        assert_eq!(host.session.engine().backend().0.as_ref().unwrap().device(), &device, "the drawing resumes on the recovered GPU");
        assert!(host.warm.0.iter().map(|(id, _)| *id).eq([2]));
        finish(host, window);
    }

    #[test]
    fn a_replaced_or_lost_gpu_releases_the_background_drawings_held_on_it() {
        let mut host = host();
        let mut window = Window::default();
        fill(&mut host);
        open(&mut window, &mut host);
        open(&mut window, &mut host);
        assert_eq!(host.warm.0.len(), 2);
        let color = host.session.engine().document().composition().color;
        let recovered = desktop_gpu(color, desktop_memory());
        let device = recovered.device().clone();
        drop(host.replace_renderer(Renderer(Some(recovered))).unwrap());
        host.poll_preparation();
        presented(&mut host);
        host.poll_preparation();
        assert!(host.warm.0.iter().all(|(_, gpu)| gpu.device() == &device),
            "{} background drawings still hold the replaced GPU", host.warm.0.iter().filter(|(_, gpu)| gpu.device() != &device).count());
        open(&mut window, &mut host);
        assert_eq!(host.warm.0.len(), 1);
        drop(host.release_gpu());
        assert!(host.warm.0.is_empty(), "a lost GPU releases every background drawing before recovery makes a device");
        finish(host, window);
    }

    #[test]
    fn a_renderer_suspended_after_gpu_failure_releases_background_drawings() {
        let mut host = host();
        let mut window = Window::default();
        fill(&mut host);
        open(&mut window, &mut host);
        open(&mut window, &mut host);
        assert_eq!(host.warm.0.len(), 2);
        host.suspend_renderer().unwrap();
        drop(host.session.renderer_mut().0.take());
        window.gpu = None;
        assert!(host.warm.0.is_empty(), "{} background drawings still hold the failed GPU after the Windows save-after-failure sequence", host.warm.0.len());
        finish(host, window);
    }

    #[test]
    fn pressure_before_a_switch_still_evicts_background_drawings() {
        let budget = desktop_memory();
        let mut host = host_in(layer_ui::Platform::Mac, budget.clone());
        let mut window = Window::default();
        fill(&mut host);
        let first = window.documents.selected();
        open(&mut window, &mut host);
        open(&mut window, &mut host);
        let third = window.documents.selected();
        assert_eq!(host.warm.0.len(), 2);
        let active = pressure(&host, &budget);
        assert!(host.warm.0.iter().all(|(_, gpu)| !gpu.keeps_warm()), "the pressure takes every background display");
        let activation = switch(&mut window, &mut host, first);
        let resumed = activation.renderer.as_ref().map(|_| first);
        install(&mut window, &mut host, activation);
        host.poll_preparation();
        let survivors: Vec<_> = host.warm.0.iter().map(|(id, _)| *id).chain(resumed).collect();
        assert!(survivors.is_empty(), "drawings {survivors:?} outlived the pressure that took their memory");
        drop(active);
        presented(&mut host);
        warm_switch(&mut window, &mut host, third);
        host.wake_callback()();
        host.poll_preparation();
        assert!(host.warm.0.iter().map(|(id, _)| *id).eq([first]), "only the drawing parked after the pressure lifted has a grant for its display");
        finish(host, window);
    }

    fn selects_a_drawing_whose_warm_grant_was_revoked(serviced: bool, closing: bool) {
        let budget = desktop_memory();
        let mut host = host_in(layer_ui::Platform::Mac, budget.clone());
        let mut window = Window::default();
        fill(&mut host);
        let first = window.documents.selected();
        let filled = digests(&host);
        open(&mut window, &mut host);
        assert!(host.warm.0.iter().map(|(id, _)| *id).eq([first]));
        let active = pressure(&host, &budget);
        if serviced {
            host.poll_preparation();
            assert!(host.warm.0.is_empty(), "the serviced pressure evicts the background drawing");
        }
        let (activation, closed) = if closing {
            invoke(&mut host, CommandId::CloseDocument);
            let prepared = window.prepare_close(&mut host, Default::default()).unwrap();
            window.commit_close(&mut host, prepared, |_| {}).unwrap()
        } else {
            (switch(&mut window, &mut host, first), None)
        };
        assert_eq!(window.documents.selected(), first);
        assert!(activation.renderer.is_none(), "the selected drawing resumes on the renderer its revoked grant no longer covers");
        drop(active);
        install(&mut window, &mut host, activation);
        drop(closed);
        presented(&mut host);
        assert_eq!(digests(&host), filled);
        finish(host, window);
    }

    #[test]
    fn pressure_before_a_switch_revokes_the_selected_warm_renderer() {
        selects_a_drawing_whose_warm_grant_was_revoked(false, false);
    }

    #[test]
    fn pressure_serviced_before_a_switch_leaves_the_selected_drawing_cold() {
        selects_a_drawing_whose_warm_grant_was_revoked(true, false);
    }

    #[test]
    fn pressure_before_a_close_revokes_the_selected_warm_renderer() {
        selects_a_drawing_whose_warm_grant_was_revoked(false, true);
    }

    #[test]
    fn switch_guards_parking_and_resume_fences_stale_activations() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        let epoch = |w: &mut Window| {
            w.documents
                .parked_owner_mut(1)
                .unwrap()
                .state()
                .document_file
                .epoch
        };
        let before = epoch(&mut window);
        invoke(&mut host, CommandId::DocumentProperties);
        assert_eq!(
            window
                .switch(&mut host, 1, false, Default::default(), |_| {})
                .err()
                .as_deref(),
            Some(layer_ui::DocumentTransportRefusal::SwitchOperation.message(host.session.localization()).as_ref())
        );
        assert_eq!(epoch(&mut window), before);
        let id = host.session.state().requests[0].id;
        host.session
            .complete_document_request(id, Ok(true))
            .unwrap();
        settle(&mut host);
        let mut stale = switch(&mut window, &mut host, 1);
        stale.work().unwrap();
        let mut current = switch(&mut window, &mut host, 2);
        assert!(window.resume(&host, &mut stale).is_err());
        current.work().unwrap();
        let context = window.gpu.take();
        assert!(window.resume(&host, &mut current).is_err());
        window.gpu = context;
        resume(&mut window, &mut host, &mut current);
        assert_eq!(window.documents.selected(), 2);
        drop((stale, current));
        finish(host, window);
    }

    #[test]
    fn phone_menu_lists_two_drawings_and_device_class_survives_activation() {
        for device in [layer_ui::DeviceClass::Phone,layer_ui::DeviceClass::Tablet] {
            let mut host = host_on(layer_ui::Platform::Gtk);
            let mut window = Window::default();
            host.dispatch(UiAction::RestoreWorkspace { workspace:Box::new(layer_ui::WorkspaceState {
                layout:layer_ui::WorkspacePreset::Painter.layout(layer_ui::Platform::Gtk),..Default::default()
            }) }).unwrap();
            host.set_device_class(device);
            assert!(host.session.finger_drawing());
            fill(&mut host);
            open(&mut window,&mut host);
            assert!(host.session.finger_drawing());
            fill(&mut host);
            host.resize(412,891,1.).unwrap();
            assert!(window.request(&mut host,TabRequest::PhoneMenu).unwrap().is_null());
            host.dispatch(UiAction::Phone { action:layer_ui::PhoneAction::Capy }).unwrap();
            let menu = window.request(&mut host,TabRequest::PhoneMenu).unwrap();
            let drawings = menu["pages"].as_array().unwrap().iter().find(|page|page["id"]["page"]["kind"]=="drawings").unwrap();
            let rows = drawings["sections"][0].as_array().unwrap();
            assert_eq!(rows.len(),2);
            for (row,id) in rows.iter().zip(window.documents.order()) {
                assert_eq!(row["action"]["action"]["kind"],"drawing");
                assert_eq!(row["action"]["action"]["id"],json!(id));
                assert_eq!(row["selected"],json!(*id==window.documents.selected()));
                assert!(row["label"].as_str().unwrap().starts_with('•'));
                assert_eq!(row["close"]["action"]["action"]["id"],json!(id));
                assert_eq!(row["close"]["action"]["action"]["close"],true);
            }
            host.dispatch(UiAction::Phone { action:layer_ui::PhoneAction::Capy }).unwrap();
            let mut activation = switch(&mut window,&mut host,1);
            activation.work().unwrap();
            resume(&mut window,&mut host,&mut activation);
            assert!(host.session.finger_drawing());
            finish(host,window);
        }
    }

    fn stroke(window: &Window, host: &NativeHost, drawing: u64, start_ns: u64) -> Vec<f64> {
        let view = layer_core::Affine(window.session(host, drawing).unwrap().state().camera.document_to_surface());
        let points = [[6., 6.], [18., 12.], [30., 20.], [42., 26.], [54., 36.]];
        points.iter().enumerate().flat_map(|(index, [x, y])| {
            let at = view.map(layer_core::Point { x: *x, y: *y });
            let phase = if index == 0 { 1. } else if index + 1 == points.len() { 3. } else { 2. };
            [f64::from(at.x), f64::from(at.y), 0.7, 0., 0., 0., 0., (start_ns + index as u64 * 8_000_000) as f64, phase]
        }).collect()
    }

    fn settle_strokes(host: &mut NativeHost) {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut now = 100_000_000_000;
        loop {
            now += 8_000_000;
            host.prepare_canvas_frame(now, now, true).unwrap();
            host.session.engine().backend().0.as_ref().unwrap().device().poll(wgpu::PollType::Poll).unwrap();
            for id in host.session.state().requests.iter().map(|request| request.id).collect::<Vec<_>>() {
                host.dispatch(UiAction::CompleteRequest { id, error: None }).unwrap();
            }
            if host.session.can_park_document() && host.session.retained_document_tiles().try_blobs().unwrap().is_some() { return; }
            assert!(Instant::now() < deadline, "strokes did not settle: {}", host.session.rendering_diagnostics());
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn pen(host: &mut NativeHost, id: u64, records: &[f64]) {
        let view_revision = host.session.state().camera.revision;
        pen_at(host, id, records, view_revision);
    }

    fn pen_at(host: &mut NativeHost, id: u64, records: &[f64], view_revision: u64) {
        host.pointer_batch(crate::PointerBatch { id, tool: 0, button: 0, records, predicted: false, view_revision,
            device_flags: layer_engine::SampleFlags(0) }).unwrap();
    }

    fn drawn_directly(host: &mut NativeHost, contacts: &[(u64, Vec<f64>)]) -> Vec<[u8; 32]> {
        for _ in contacts { invoke(host, CommandId::Undo); }
        settle_strokes(host);
        for (id, records) in contacts {
            let later: Vec<f64> = records.chunks(9).flat_map(|r| { let mut r = r.to_vec(); r[7] += 60e9; r }).collect();
            pen(host, *id, &later);
            settle_strokes(host);
        }
        digests(host)
    }

    #[test]
    fn contacts_before_the_switched_drawing_can_paint_keep_every_sample() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        let (outgoing, revision) = (window.documents.selected(), host.session.engine().document().revision);
        let blank = session_digests(window.session(&host, 1).unwrap());
        let first = stroke(&window, &host, 1, 1_000_000_000);
        let second = stroke(&window, &host, 1, 2_000_000_000);
        window.request(&mut host, TabRequest::Prepare { id: 1 }).unwrap();
        let mut activation = switch(&mut window, &mut host, 1);
        pen(&mut host, 7, &first[..18]);
        activation.work().unwrap();
        let gpu = window.resume(&host, &mut activation).unwrap().unwrap();
        host.session.replace_renderer(Renderer(Some(gpu))).unwrap();
        window.changed(&mut host);
        window.request(&mut host, TabRequest::EndSwitch).unwrap();
        pen(&mut host, 7, &first[18..]);
        pen(&mut host, 8, &second);
        settle_strokes(&mut host);
        let switched = digests(&host);
        assert_ne!(switched, blank);
        assert_eq!(window.session(&host, outgoing).unwrap().engine().document().revision, revision);
        assert_eq!(switched, drawn_directly(&mut host, &[(7, first), (8, second)]));
        finish(host, window);
    }

    #[test]
    fn contacts_after_a_switch_request_draw_into_the_switched_to_drawing() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        let (outgoing, revision) = (window.documents.selected(), host.session.engine().document().revision);
        let (empty, blank) = (digests(&host), session_digests(window.session(&host, 1).unwrap()));
        let first = stroke(&window, &host, 1, 1_000_000_000);
        let second = stroke(&window, &host, 1, 2_000_000_000);
        assert_eq!(window.request(&mut host, TabRequest::Prepare { id: 1 }).unwrap(), json!({"current": false}));
        pen(&mut host, 7, &first[..27]);
        settle_strokes(&mut host);
        assert_eq!(digests(&host), empty);
        let mut activation = switch(&mut window, &mut host, 1);
        pen(&mut host, 7, &first[27..]);
        pen(&mut host, 8, &second);
        activation.work().unwrap();
        let gpu = window.resume(&host, &mut activation).unwrap().unwrap();
        host.session.replace_renderer(Renderer(Some(gpu))).unwrap();
        window.changed(&mut host);
        window.request(&mut host, TabRequest::EndSwitch).unwrap();
        settle_strokes(&mut host);
        assert_eq!(window.session(&host, outgoing).unwrap().engine().document().revision, revision);
        let switched = digests(&host);
        assert_ne!(switched, blank);
        assert_eq!(switched, drawn_directly(&mut host, &[(7, first), (8, second)]));
        finish(host, window);
    }

    #[test]
    fn contacts_held_for_an_abandoned_switch_draw_into_the_current_drawing() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        let current = window.documents.selected();
        let empty = digests(&host);
        let contact = stroke(&window, &host, current, 1_000_000_000);
        window.request(&mut host, TabRequest::Prepare { id: 1 }).unwrap();
        pen(&mut host, 7, &contact[..18]);
        settle_strokes(&mut host);
        assert_eq!(digests(&host), empty);
        window.request(&mut host, TabRequest::EndSwitch).unwrap();
        pen(&mut host, 7, &contact[18..]);
        settle_strokes(&mut host);
        assert_eq!(window.documents.selected(), current);
        let held = digests(&host);
        assert_ne!(held, empty);
        assert_eq!(held, drawn_directly(&mut host, &[(7, contact)]));
        finish(host, window);
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Lift { BeforeTheSwitch, WhileTheSwitchIsOpen, AfterTheSwitchCloses }

    fn a_contact_carried_across_a_switch_ends(lift: Lift) {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        let carried = stroke(&window, &host, 1, 1_000_000_000);
        let next = stroke(&window, &host, 1, 2_000_000_000);
        window.request(&mut host, TabRequest::Prepare { id: 1 }).unwrap();
        let pressed_view = host.session.state().camera.revision;
        pen(&mut host, 7, if lift == Lift::BeforeTheSwitch { &carried } else { &carried[..18] });
        let mut activation = switch(&mut window, &mut host, 1);
        assert!(host.session.state().camera.revision > pressed_view);
        let committed = host.session.engine().metrics().committed_strokes;
        if lift == Lift::WhileTheSwitchIsOpen { pen_at(&mut host, 7, &carried[18..], pressed_view); }
        activation.work().unwrap();
        let gpu = window.resume(&host, &mut activation).unwrap().unwrap();
        host.session.replace_renderer(Renderer(Some(gpu))).unwrap();
        window.changed(&mut host);
        window.request(&mut host, TabRequest::EndSwitch).unwrap();
        if lift == Lift::AfterTheSwitchCloses {
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut now = 50_000_000_000;
            while !host.session.engine().has_active_stroke() {
                now += 8_000_000;
                host.prepare_canvas_frame(now, now, true).unwrap();
                host.session.engine().backend().0.as_ref().unwrap().device().poll(wgpu::PollType::Poll).unwrap();
                assert!(Instant::now() < deadline, "the held contact was not replayed: {}", host.session.rendering_diagnostics());
                std::thread::sleep(Duration::from_millis(2));
            }
            pen_at(&mut host, 7, &carried[18..], pressed_view);
        }
        pen(&mut host, 8, &next);
        settle_strokes(&mut host);
        assert_eq!(host.session.engine().metrics().committed_strokes, committed + 2);
        assert!(!host.accepts_pointer_input(pressed_view, 7));
        assert_eq!(digests(&host), drawn_directly(&mut host, &[(7, carried), (8, next)]));
        finish(host, window);
    }

    #[test]
    fn a_contact_carried_across_a_switch_ends_with_the_lift_its_old_view_stamped() {
        a_contact_carried_across_a_switch_ends(Lift::WhileTheSwitchIsOpen);
    }

    #[test]
    fn a_contact_that_lifts_before_the_switch_adopts_its_drawing_is_painted_there() {
        a_contact_carried_across_a_switch_ends(Lift::BeforeTheSwitch);
    }

    #[test]
    fn a_contact_carried_across_a_switch_ends_with_a_lift_that_arrives_after_the_switch_closes() {
        a_contact_carried_across_a_switch_ends(Lift::AfterTheSwitchCloses);
    }

    #[test]
    fn a_drawing_whose_renderer_did_not_resume_can_still_be_left_after_a_contact() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        let outgoing = window.documents.selected();
        let contact = stroke(&window, &host, 1, 1_000_000_000);
        window.request(&mut host, TabRequest::Prepare { id: 1 }).unwrap();
        drop(switch(&mut window, &mut host, 1));
        pen(&mut host, 7, &contact);
        window.request(&mut host, TabRequest::EndSwitch).unwrap();
        let mut back = window.switch(&mut host, outgoing, false, Default::default(), |_| {}).unwrap().unwrap().0;
        back.work().unwrap();
        resume(&mut window, &mut host, &mut back);
        finish(host, window);
    }

    #[test]
    fn a_finger_stroke_during_a_switch_draws_into_the_drawing_switched_to() {
        let mut host = host_on(layer_ui::Platform::Android);
        host.set_device_class(layer_ui::DeviceClass::Phone);
        let mut window = Window::default();
        open(&mut window, &mut host);
        let (outgoing, revision) = (window.documents.selected(), host.session.engine().document().revision);
        let blank = session_digests(window.session(&host, 1).unwrap());
        let contact = stroke(&window, &host, 1, 1_000_000_000);
        let finger = |host: &mut NativeHost, records: &[f64]| host.pointer_batch(crate::PointerBatch { id: 9, tool: 3, button: 0, records,
            predicted: false, view_revision: host.session.state().camera.revision, device_flags: layer_engine::SampleFlags(0) }).unwrap();
        window.request(&mut host, TabRequest::Prepare { id: 1 }).unwrap();
        finger(&mut host, &contact[..27]);
        let mut activation = switch(&mut window, &mut host, 1);
        finger(&mut host, &contact[27..]);
        activation.work().unwrap();
        resume(&mut window, &mut host, &mut activation);
        window.request(&mut host, TabRequest::EndSwitch).unwrap();
        settle_strokes(&mut host);
        assert_eq!(window.session(&host, outgoing).unwrap().engine().document().revision, revision);
        assert_ne!(digests(&host), blank);
        finish(host, window);
    }

    #[test]
    fn a_drawing_whose_renderer_did_not_resume_can_be_left_and_closed_after_later_contacts() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        let outgoing = window.documents.selected();
        let contact = stroke(&window, &host, 1, 1_000_000_000);
        window.request(&mut host, TabRequest::Prepare { id: 1 }).unwrap();
        pen(&mut host, 7, &contact[..18]);
        drop(switch(&mut window, &mut host, 1));
        pen(&mut host, 7, &contact[18..]);
        window.request(&mut host, TabRequest::EndSwitch).unwrap();
        let later = stroke(&window, &host, 1, 2_000_000_000);
        pen(&mut host, 8, &later);
        assert!(host.session.can_park_document() && !host.session.holding_input(), "after EndSwitch: park={} holding={}",
            host.session.can_park_document(), host.session.holding_input());
        let mut back = window.switch(&mut host, outgoing, false, Default::default(), |_| {}).unwrap().unwrap().0;
        back.work().unwrap();
        resume(&mut window, &mut host, &mut back);
        drop(switch(&mut window, &mut host, 1));
        let unprepared = stroke(&window, &host, 1, 3_000_000_000);
        pen(&mut host, 9, &unprepared);
        assert!(host.session.can_park_document() && !host.session.holding_input());
        host.session.request_session_close().unwrap();
        let (mut after_close, closed) = window.switch(&mut host, 0, true, Default::default(), |_| {}).unwrap().unwrap();
        assert!(closed.is_some());
        assert_eq!(window.documents.selected(), outgoing);
        after_close.work().unwrap();
        resume(&mut window, &mut host, &mut after_close);
        finish(host, window);
    }

    #[test]
    fn contacts_held_for_a_failed_switch_are_not_replayed_when_its_drawing_resumes_later() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        let contact = stroke(&window, &host, 1, 1_000_000_000);
        window.request(&mut host, TabRequest::Prepare { id: 1 }).unwrap();
        let mut activation = switch(&mut window, &mut host, 1);
        pen(&mut host, 7, &contact);
        window.request(&mut host, TabRequest::EndSwitch).unwrap();
        let blank = digests(&host);
        activation.work().unwrap();
        let gpu = window.resume(&host, &mut activation).unwrap().unwrap();
        host.session.replace_renderer(Renderer(Some(gpu))).unwrap();
        window.changed(&mut host);
        settle_strokes(&mut host);
        assert_eq!(digests(&host), blank, "a contact the drawing could not paint when its switch ended replays once it resumes");
        finish(host, window);
    }

    #[test]
    fn drawing_switch_applies_crop_and_restores_the_previous_tool() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        let before = host.session.engine().document().composition().size;
        invoke(&mut host, CommandId::Pencil);
        invoke(&mut host, CommandId::Crop);
        invoke(&mut host, CommandId::CropRatioSixteenNine);
        window.request(&mut host, TabRequest::Prepare { id: 1 }).unwrap();
        settle(&mut host);
        assert!(host.session.command(CommandId::Pencil).selected);
        assert_ne!(host.session.engine().document().composition().size, before);
        let size = host.session.engine().document().composition().size;
        let mut activation = switch(&mut window, &mut host, 1);
        activation.work().unwrap();
        resume(&mut window, &mut host, &mut activation);
        let mut activation = switch(&mut window, &mut host, 2);
        activation.work().unwrap();
        resume(&mut window, &mut host, &mut activation);
        assert_eq!(host.session.engine().document().composition().size, size);
        assert!(host.session.command(CommandId::Pencil).selected);
        finish(host, window);
    }

    #[test]
    fn adopt_inherits_window_state_and_tools() {
        let mut host = host();
        let mut window = Window::default();
        let red: UiAction =
            serde_json::from_value(json!({"type": "color", "action": {"op": "set_slot",
            "slot": "foreground", "color": {"space": "Srgb", "rgba": [0.9, 0.1, 0.1, 1.0]}}}))
            .unwrap();
        host.dispatch(red).unwrap();
        settle(&mut host);
        let brush = host.session.engine().configured_brush().color_rgba_linear;
        invoke(&mut host, CommandId::NewDocument);
        let mut next = candidate(&window, &host);
        let open = opened(&host);
        assert!(
            window
                .adopt(&mut host, &mut next, open, || false, |s| s)
                .is_err()
        );
        assert!(next.is_some());
        let open = opened(&host);
        window
            .adopt(&mut host, &mut next, open, || true, |s| s)
            .unwrap();
        assert!(next.is_none());
        assert!(host.session.state().requests.is_empty());
        assert_eq!(window.documents.order(), [1, 2]);
        assert_eq!(host.document_count, 2);
        assert_eq!(
            host.session.engine().configured_brush().color_rgba_linear,
            brush
        );
        finish(host, window);
    }

    #[test]
    fn session_adoption_preserves_destination_camera_and_edit_history() {
        let mut host = host();
        let mut window = Window::default();
        let mut next = candidate(&window, &host);
        let session = next.as_mut().unwrap();
        let location = DocumentLocation { uri: "private:test-drawing".into(), name: "Drawing.capy".into() };
        session.initialize_document_location(Some(location.clone())).unwrap();
        let count = session.engine().document().scene().order().len();
        session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        session.dispatch(UiAction::SetZoom { zoom: 1.25 }).unwrap();
        session.dispatch(UiAction::SetRotation { rotation: 0.4 }).unwrap();
        let rotation = session.state().camera.rotation;
        let brush = session.engine().configured_brush().clone();
        let checkpoint = session.engine().checkpoint();
        let open = opened(&host);
        drop(window.adopt_session(&mut host, &mut next, open, || true, |s| s).unwrap());
        assert!(next.is_none());
        assert_eq!(host.session.state().document_file.location, Some(location));
        assert!(host.session.state().document_file.modified);
        assert_eq!(host.session.state().camera.zoom, 1.25);
        assert_eq!(host.session.state().camera.rotation, rotation);
        assert_eq!(host.session.engine().configured_brush(), &brush);
        assert_eq!(host.session.engine().checkpoint(), checkpoint);
        settle(&mut host);
        invoke(&mut host, CommandId::Undo);
        assert_eq!(host.session.engine().document().scene().order().len(), count);
        assert!(!host.session.state().document_file.modified);
        finish(host, window);
    }

    #[test]
    fn startup_restore_keeps_approved_close_and_every_recovered_history() {
        let mut host = host();
        let mut window = Window::default();
        host.session.set_document_replacement(true);
        let stamp = host.session.session_stamp();
        let mut selected = candidate(&window, &host).unwrap();
        let mut parked = candidate(&window, &host).unwrap();
        for candidate in [&mut selected, &mut parked] {
            candidate.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
            candidate.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
            settle_candidate(candidate);
            candidate.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
            settle_candidate(candidate);
            assert!(candidate.state().document_file.modified);
            assert!(candidate.engine().can_undo());
            assert!(candidate.engine().can_redo());
        }
        let selected_artwork = selected.engine().document().artwork.id;
        let selected_checkpoint = selected.engine().checkpoint();
        let selected_layers = selected.engine().document().scene().order().len();
        let parked_artwork = parked.engine().document().artwork.id;
        let parked_checkpoint = parked.engine().checkpoint();
        let parked_layers = parked.engine().document().scene().order().len();
        let mut candidates = vec![(9, selected), (3, parked)];
        host.session.request_session_close().unwrap();
        assert!(host.session.state().document_file.close_ready);
        let retired = window.restore_sessions(&mut host, &mut candidates, 9, stamp, |s| s).unwrap();
        assert!(candidates.is_empty());
        assert_eq!(window.documents.order(), [9, 3]);
        assert_eq!(window.documents.selected(), 9);
        assert_eq!(host.session.engine().document().artwork.id, selected_artwork);
        assert_eq!(host.session.engine().checkpoint(), selected_checkpoint);
        assert_eq!(host.session.engine().document().scene().order().len(), selected_layers);
        assert!(host.session.state().document_file.modified);
        assert!(host.session.engine().can_undo());
        assert!(host.session.engine().can_redo());
        let parked = window.documents.parked_owner_mut(3).unwrap();
        assert_eq!(parked.engine().document().artwork.id, parked_artwork);
        assert_eq!(parked.engine().checkpoint(), parked_checkpoint);
        assert_eq!(parked.engine().document().scene().order().len(), parked_layers);
        assert!(parked.state().document_file.modified);
        assert!(parked.engine().can_undo());
        assert!(parked.engine().can_redo());
        assert!(parked.rendering_suspended());
        assert!(!parked.state().document_file.close_ready);
        drop(retired);
        assert!(host.session.state().document_file.close_ready);
        finish(host, window);
    }

    #[test]
    fn batch_restore_preserves_identity_order_and_rejects_changed_startup() {
        let mut host = host();
        let mut window = Window::default();
        host.session.set_document_replacement(true);
        let stamp = host.session.session_stamp();
        let mut first = candidate(&window, &host).unwrap();
        let mut second = candidate(&window, &host).unwrap();
        first.dispatch(UiAction::SetZoom { zoom: 1.25 }).unwrap();
        second.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        for candidate in [&mut first, &mut second] {
            settle_candidate(candidate);
        }
        let mut candidates = vec![(9, first), (3, second)];
        host.dispatch(UiAction::SetZoom { zoom: 1.5 }).unwrap();
        assert!(window.restore_sessions(&mut host, &mut candidates, 9, stamp, |s| s).is_err());
        assert_eq!(candidates.len(), 2);
        assert_eq!(window.documents.order(), [1]);
        assert_eq!(host.session.state().camera.zoom, 1.5);
        settle(&mut host);
        let stamp = host.session.session_stamp();
        let retired = window.restore_sessions(&mut host, &mut candidates, 9, stamp, |s| s).unwrap();
        assert!(candidates.is_empty());
        assert_eq!(window.documents.order(), [9, 3]);
        assert_eq!(window.documents.selected(), 9);
        assert_eq!(host.session.state().camera.zoom, 1.25);
        let parked = window.documents.parked_owner_mut(3).unwrap();
        assert!(parked.rendering_suspended());
        assert!(parked.engine().backend().0.is_none());
        assert!(parked.state().document_file.modified);
        assert!(parked.engine().can_undo());
        assert_eq!(retired.len(), 2);
        drop(retired);
        finish(host, window);
    }

    #[test]
    fn restored_append_preserves_live_edits_selection_and_renderer() {
        let mut host = host();
        let mut window = Window::default();
        host.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        host.dispatch(UiAction::SetZoom { zoom: 1.5 }).unwrap();
        settle(&mut host);
        let stamp = host.session.session_stamp();
        let document = host.session.engine().document().clone();
        let renderer = std::ptr::from_ref(host.session.engine().backend().0.as_ref().unwrap().as_ref());
        let mut candidates: Vec<_> = [1, 2, 9].into_iter().map(|id| {
            let mut next = candidate(&window, &host).unwrap();
            settle_candidate(&mut next);
            (id, next)
        }).collect();
        window.documents.budget.metadata = 1;
        assert!(window.append_restored_sessions(&mut host, &mut candidates, |s| s).is_err());
        assert_eq!(candidates.len(), 3);
        assert_eq!(window.documents.order(), [1]);
        window.documents.budget = Default::default();
        let (mapping, retired) = window.append_restored_sessions(&mut host, &mut candidates, |s| s).unwrap();
        assert_eq!(mapping, [(1, 3), (2, 2), (9, 9)]);
        assert_eq!(window.documents.order(), [1, 3, 2, 9]);
        assert_eq!(window.documents.selected(), 1);
        assert_eq!(host.session.session_stamp(), stamp);
        assert_eq!(host.session.engine().document(), &document);
        assert_eq!(std::ptr::from_ref(host.session.engine().backend().0.as_ref().unwrap().as_ref()), renderer);
        assert!(window.documents.parked_owner_mut(2).unwrap().rendering_suspended());
        assert_eq!(retired.len(), 3);
        drop(retired);
        finish(host, window);
    }

    #[test]
    fn drawing_drop_commits_before_a_following_cycle_request() {
        for vertical in [false, true] {
            let mut host = host();
            let mut window = Window::default();
            open(&mut window, &mut host);
            let hits = if vertical {
                json!([{"id":1,"bounds":{"x":0,"y":0,"width":140,"height":48}},
                    {"id":2,"bounds":{"x":0,"y":48,"width":140,"height":48}}])
            } else {
                json!([{"id":1,"bounds":{"x":0,"y":0,"width":140,"height":48}},
                    {"id":2,"bounds":{"x":140,"y":0,"width":140,"height":48}}])
            };
            let request = if vertical {
                json!({"op":"drop","id":2,"commit":true,"hits":hits,"point":[70,4],"vertical":true})
            } else {
                json!({"op":"slide","id":2,"commit":true,"hits":hits,"clip":{"x":0,"y":0,"width":280,"height":48},
                    "press":[200,20],"point":[90,20]})
            };
            window.request(&mut host, serde_json::from_value(request).unwrap()).unwrap();
            assert_eq!(window.documents.order(), [2, 1]);
            assert_eq!(window.documents.selected(), 2);
            if !vertical {
                let reply = window.request(&mut host, serde_json::from_value(json!({
                    "op":"slide","id":1,"commit":true,
                    "hits":[{"id":2,"bounds":{"x":0,"y":0,"width":140,"height":48}},
                        {"id":1,"bounds":{"x":140,"y":0,"width":140,"height":48}}],
                    "clip":{"x":0,"y":0,"width":280,"height":48},
                    "press":[200,20],"point":[209,20]
                })).unwrap()).unwrap();
                assert_eq!(window.documents.order(), [2, 1]);
                assert_eq!(reply["in_place"], true);
            }
            invoke(&mut host, CommandId::NextDrawing);
            assert!(!host.session.state().requests.is_empty());
            assert_eq!(window.documents.order(), [2, 1]);
            finish(host, window);
        }
    }

    #[test]
    fn restored_order_applies_while_the_window_is_busy() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        host.session.begin_workspace_transition().unwrap();
        assert!(window.request(&mut host, TabRequest::Reorder { id: 2, before: Some(1) }).is_err());
        window.request(&mut host, TabRequest::RestoreOrder { ids: vec![1] }).unwrap();
        assert_eq!(window.documents.order(), [2, 1]);
        assert!(!window.documents.can_undo());
        finish(host, window);
    }

    #[test]
    fn parked_hydration_preserves_queued_input_and_reserved_identities() {
        let mut host = host();
        let mut window = Window::default();
        window.documents.reserve_identities(&[1, 3]).unwrap();
        let mut next = candidate(&window, &host).unwrap();
        settle_candidate(&mut next);
        next.park_document().unwrap();
        drop(next.renderer_mut().0.take());
        let mut next = Some(next);
        let view_revision=host.session.state().camera.revision;
        host.session.pen(layer_engine::PenEvent {
            device_id:1,sequence:1,timestamp_ns:1,view_revision,
            surface_position:layer_core::Point {x:16.,y:16.},pressure:1.,tilt_radians:[0.;2],twist_radians:0.,distance:0.,
            phase:layer_engine::PenPhase::Down,tool:layer_engine::ToolKind::Pen,flags:layer_engine::SampleFlags::NONE,
        });
        assert!(host.session.engine().has_pending_input());
        let (id, retired) = window.hydrate_restored(&mut host, &mut next, 1, |s| s).unwrap();
        assert_eq!(id, 2);
        assert!(retired.is_none());
        assert!(next.is_none());
        assert_eq!(window.documents.selected(), 1);
        assert_eq!(window.documents.order(), [1, 2]);
        assert!(host.session.engine().has_pending_input());
        finish(host, window);
    }

    #[test]
    fn a_stale_prepared_close_is_refused_instead_of_committed() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        invoke(&mut host, CommandId::CloseDocument);
        let prepared = window.prepare_close(&mut host, Default::default()).unwrap();
        host.session.replace_renderer(Renderer::default()).unwrap();
        assert!(window.commit_close(&mut host, prepared, |_| {}).is_err());
        assert_eq!(window.documents.order(), [1, 2]);
    }

    #[test]
    fn prepared_close_cancel_restores_input_and_commit_changes_membership() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        let before = host.session.engine().document().clone();
        assert!(window.prepare_close(&mut host, Default::default()).is_err());
        assert_eq!(window.documents.order(), [1, 2]);
        assert!(!host.document_close_prepared());
        invoke(&mut host, CommandId::CloseDocument);
        assert!(host.session.state().document_file.close_ready);
        let prepared = window.prepare_close(&mut host, Default::default()).unwrap();
        assert_eq!(window.documents.order(), [1, 2]);
        assert_eq!(window.documents.selected(), 2);
        assert!(host.document_close_prepared());
        assert!(host.dispatch(UiAction::Invoke {command:CommandId::AddLayer}).is_err());
        assert!(window.switch(&mut host, 1, false, Default::default(), |_| {}).is_err());
        assert!(host.replace_renderer(Renderer::default()).is_err());
        window.cancel_close(&mut host, prepared).unwrap();
        assert!(!host.document_close_prepared());
        assert!(!host.session.rendering_suspended());
        assert!(!host.session.state().document_file.close_ready);
        assert_eq!(host.session.engine().document(), &before);
        invoke(&mut host, CommandId::CloseDocument);
        let prepared = window.prepare_close(&mut host, Default::default()).unwrap();
        let (mut activation, closed) = window.commit_close(&mut host, prepared, |_| {}).unwrap();
        assert_eq!(window.documents.order(), [1]);
        assert_eq!(window.documents.selected(), 1);
        assert!(!host.document_close_prepared());
        assert_eq!(closed.as_ref().unwrap().engine().document(), &before);
        drop(closed);
        activation.work().unwrap();
        resume(&mut window, &mut host, &mut activation);
        invoke(&mut host, CommandId::AddLayer);
        finish(host, window);
    }

    #[test]
    fn close_validation_rejects_another_owner_and_changed_file_state() {
        let mut source = host();
        let mut other = host();
        let mut window = Window::default();
        invoke(&mut source, CommandId::CloseDocument);
        let prepared = window.prepare_close(&mut source, Default::default()).unwrap();
        assert!(window.validate_close(&source, &prepared).is_ok());
        assert!(window.validate_close(&other, &prepared).is_err());
        source.session.initialize_document_location(Some(DocumentLocation {uri:"private:changed.capy".into(),name:"Changed.capy".into()})).unwrap();
        assert!(window.validate_close(&source, &prepared).is_err());
        window.cancel_close(&mut source, prepared).unwrap();
        assert!(!source.document_close_prepared());
        assert!(!source.session.rendering_suspended());
        assert_eq!(source.session.state().document_file.location.as_ref().unwrap().name,"Changed.capy");
        assert_eq!(window.documents.order(), [1]);
        drop(other.session.renderer_mut().0.take());
        drop(other);
        finish(source, window);
    }

    #[test]
    fn prepared_close_adopts_resize_received_during_storage_publication() {
        let mut host = host();
        let mut window = Window::default();
        host.resize(800, 600, 1.).unwrap();
        host.dispatch(UiAction::SetZoom {zoom:1.5}).unwrap();
        settle(&mut host);
        open(&mut window, &mut host);
        invoke(&mut host, CommandId::CloseDocument);
        let prepared = window.prepare_close(&mut host, Default::default()).unwrap();
        let target = window.documents.parked_owner_mut(1).unwrap().session_stamp();
        host.resize(1200, 800, 2.).unwrap();
        let source_view = host.session.state().camera.revision;
        window.validate_close(&host, &prepared).unwrap();
        let (mut activation, closed) = window.commit_close(&mut host, prepared, |_| {}).unwrap();
        assert!(host.session.session_stamp().same_editor(&target));
        assert_eq!(host.session.state().camera.viewport, [1200, 800]);
        assert_eq!(host.session.state().camera.zoom, 1.5);
        assert_eq!(host.logical, [600.,400.]);
        assert!(host.session.state().camera.revision > source_view);
        assert!(!host.accepts_pointer_input(source_view, 7));
        let work_area = host.session.layout(host.logical).work_area;
        assert_eq!(host.session.state().camera.work_area,
            [work_area.x*2.,work_area.y*2.,work_area.width*2.,work_area.height*2.]);
        let camera = host.session.state().camera.clone();
        host.resize(1200, 800, 2.).unwrap();
        assert_eq!(host.session.state().camera, camera);
        let view = host.session.engine().view();
        assert_eq!([view.width_px, view.height_px], [1200, 800]);
        drop(closed);
        activation.work().unwrap();
        resume(&mut window, &mut host, &mut activation);
        assert_eq!(host.session.state().camera.viewport, [1200, 800]);
        finish(host, window);
    }

    #[test]
    fn prepared_close_ignores_late_native_input_without_invalidating_commit_or_cancel() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        invoke(&mut host, CommandId::CloseDocument);
        let prepared = window.prepare_close(&mut host, Default::default()).unwrap();
        let stamp = host.session.session_stamp();
        let revision = host.session.state().revision;
        let document = host.session.engine().document().clone();
        let chrome = (host.chrome_hidden, host.keep_zen_button, host.session.navigation_mode() == Some(layer_ui::NavigationMode::Pan));
        let dirty = host.dirty;
        host.take_service_changes();
        for input in [
            UiInput::Chrome {event:layer_ui::ChromeEvent::Refresh,facts:Default::default(),viewport:[64.,48.]},
            UiInput::Blur,
            UiInput::Key { latin: None,key:"Space".into(),pressed:false,repeat:false,modifiers:Default::default(),editing:false,divider:None},
            UiInput::Axes {pan:[8.,4.],zoom:2.},
        ] {
            let reply = host.input(input).unwrap();
            assert!(reply.handled);
            assert!(!reply.paint && !reply.cancel_paint && !reply.change.canvas_wake);
            assert_eq!(reply.change.regions, 0);
            assert_eq!(reply.change.revision, revision);
            assert_eq!((reply.chrome_hidden, reply.keep_zen_button, reply.pan_cursor), chrome);
        }
        host.scroll([32.,24.], [8.,4.], 1., true, false).unwrap();
        host.gesture([32.,24.], 2., 0.5, true).unwrap();
        assert_eq!(host.session.session_stamp(), stamp);
        assert_eq!(host.session.engine().document(), &document);
        assert_eq!(host.dirty, dirty);
        assert_eq!(host.take_service_changes(), 0);
        assert!(host.dispatch(UiAction::Invoke {command:CommandId::AddLayer}).is_err());
        window.validate_close(&host, &prepared).unwrap();
        window.cancel_close(&mut host, prepared).unwrap();
        invoke(&mut host, CommandId::AddLayer);
        settle(&mut host);
        assert_ne!(host.session.engine().document(), &document);
        invoke(&mut host, CommandId::Undo);
        settle(&mut host);
        invoke(&mut host, CommandId::CloseDocument);
        let prepared = window.prepare_close(&mut host, Default::default()).unwrap();
        host.input(UiInput::Chrome {event:layer_ui::ChromeEvent::Refresh,facts:Default::default(),viewport:[64.,48.]}).unwrap();
        let (mut activation, closed) = window.commit_close(&mut host, prepared, |_| {}).unwrap();
        assert!(closed.is_some());
        drop(closed);
        activation.work().unwrap();
        resume(&mut window, &mut host, &mut activation);
        invoke(&mut host, CommandId::AddLayer);
        finish(host, window);
    }

    #[test]
    fn automatic_camera_revisions_publish_with_a_model_and_navigation_publishes_camera_only() {
        use layer_ui::{ContactPhase, PointerButton, PointerKind};
        fn automatic(host: &NativeHost) -> u64 { host.session.state().camera.revision - host.session.session_stamp().camera_navigation }
        fn publish(host: &mut NativeHost, published: &mut u64) -> Value {
            let packet = host.take_layout_update_bytes().unwrap().map_or(Value::Null, |bytes| serde_json::from_slice(&bytes).unwrap());
            let current = automatic(host);
            let model = ["state", "workspace_update", "layout", "command_search"].into_iter().any(|key| packet.get(key).is_some());
            assert!(current == *published || model, "Automatic camera revisions {published} -> {current} published without a model: {packet}");
            *published = current;
            packet
        }
        fn navigation_only(host: &mut NativeHost, published: &mut u64, navigate: impl FnOnce(&mut NativeHost)) {
            let navigation = host.session.session_stamp().camera_navigation;
            navigate(host);
            let packet = publish(host, published);
            let keys: Vec<_> = packet.as_object().unwrap().keys().map(String::as_str).collect();
            assert_eq!(keys, ["camera", "revision"], "{packet}");
            assert!(host.session.session_stamp().camera_navigation > navigation);
        }
        let mut host = host_on(layer_ui::Platform::Windows);
        let mut window = Window::default();
        let mut published = automatic(&host);
        publish(&mut host, &mut published);
        let resized = published;
        host.resize(1600, 1000, 1.).unwrap();
        publish(&mut host, &mut published);
        assert_ne!(published, resized);
        let wheel = |host: &mut NativeHost| host.scroll([800., 500.], [0., 40.], 1., false, false).unwrap();
        wheel(&mut host);
        publish(&mut host, &mut published);
        navigation_only(&mut host, &mut published, wheel);
        let touch = |host: &mut NativeHost, phase: ContactPhase, step: f32| for (id, x) in [(1, 700.), (2, 900.)] {
            host.input(UiInput::Pointer { id, phase, kind: PointerKind::Touch, button: PointerButton::Primary, position: [x + step * 40., 500. + step * 20.], time_ns: 1_000_000_000 + step as u64 * 16_000_000 }).unwrap();
        };
        touch(&mut host, ContactPhase::Down, 0.);
        touch(&mut host, ContactPhase::Move, 1.);
        publish(&mut host, &mut published);
        navigation_only(&mut host, &mut published, |host| touch(host, ContactPhase::Move, 2.));
        touch(&mut host, ContactPhase::Up, 2.);
        publish(&mut host, &mut published);
        for _ in 0..2 {
            invoke(&mut host, CommandId::ZenMode);
            publish(&mut host, &mut published);
        }
        open(&mut window, &mut host);
        publish(&mut host, &mut published);
        let mut activation = switch(&mut window, &mut host, 1);
        publish(&mut host, &mut published);
        activation.work().unwrap();
        resume(&mut window, &mut host, &mut activation);
        publish(&mut host, &mut published);
        invoke(&mut host, CommandId::CloseDocument);
        let prepared = window.prepare_close(&mut host, Default::default()).unwrap();
        let (mut activation, closed) = window.commit_close(&mut host, prepared, |_| {}).unwrap();
        publish(&mut host, &mut published);
        drop(closed);
        activation.work().unwrap();
        resume(&mut window, &mut host, &mut activation);
        publish(&mut host, &mut published);
        navigation_only(&mut host, &mut published, wheel);
        finish(host, window);
    }

    #[test]
    fn host_reports_reach_a_drawing_whose_close_is_prepared() {
        let mut host = host();
        let mut window = Window::default();
        open(&mut window, &mut host);
        for commit in [false, true] {
            invoke(&mut host, CommandId::CloseDocument);
            let prepared = window.prepare_close(&mut host, Default::default()).unwrap();
            let stamp = host.session.session_stamp();
            for report in [
                UiAction::MeasurePanels { measurements: layer_ui::PanelMeasurementBatch {
                    context:layer_ui::PanelMetricContext {layout_grid:0.,generation:1,scale:1.,text_scale:1.,style:"window-test".into()},
                    reports:vec![],
                } },
                UiAction::MeasureDrawerTiles { measurements: vec![] },
                UiAction::SystemThemeChanged { theme: layer_ui::Theme::Light, accent: None },
            ] {
                host.dispatch(report).unwrap();
            }
            assert_eq!(host.session.session_stamp(), stamp);
            assert!(host.dispatch(UiAction::Invoke {command:CommandId::AddLayer}).is_err());
            window.validate_close(&host, &prepared).unwrap();
            if !commit {
                window.cancel_close(&mut host, prepared).unwrap();
                continue;
            }
            let (mut activation, closed) = window.commit_close(&mut host, prepared, |_| {}).unwrap();
            assert!(closed.is_some());
            drop(closed);
            activation.work().unwrap();
            resume(&mut window, &mut host, &mut activation);
        }
        assert_eq!(window.documents.order(), [1]);
        finish(host, window);
    }

    #[test]
    fn language_adoption_keeps_open_candidates_save_completions_and_parked_documents() {
        use layer_ui::{Localizer, UiLanguage};
        let mut host = host();
        let mut window = Window::default();
        let mut next = candidate(&window, &host);
        let candidate_document = next.as_ref().unwrap().engine().document().clone();
        let open = opened(&host);
        let epoch = host.session.state().document_file.epoch;
        let japanese = Localizer::shared(UiLanguage::Japanese);
        assert!(host.set_localization(japanese.clone()));
        assert!(window.set_localization(japanese.clone()));
        assert_eq!(host.session.state().document_file.epoch, epoch);
        drop(window.adopt(&mut host, &mut next, open, || true, |s| s).unwrap());
        assert_eq!(host.session.engine().document().artwork, candidate_document.artwork);
        assert_eq!(host.session.localization().language(), UiLanguage::Japanese);
        assert_eq!(host.localization_generation(), 1);
        settle(&mut host);
        invoke(&mut host, CommandId::SaveDocument);
        let request = host.session.state().requests[0].id;
        let location = DocumentLocation { uri: "save-result".into(), name: "Untitled.capy".into() };
        host.session.capture_project_save(request, location.clone()).unwrap();
        let epoch = host.session.state().document_file.epoch;
        let korean = Localizer::shared(UiLanguage::Korean);
        assert!(host.set_localization(korean.clone()));
        assert!(window.set_localization(korean.clone()));
        assert_eq!(host.session.state().document_file.epoch, epoch);
        assert_eq!(window.documents.parked_owner_mut(1).unwrap().localization().language(), UiLanguage::Japanese);
        host.session.complete_document_request(request, Ok(true)).unwrap();
        assert_eq!(host.session.state().document_file.location, Some(location));
        assert!(!host.session.state().document_file.modified);
        let titles = window.view(&host, 800.);
        assert_eq!(titles["dialog"], json!(layer_ui::DrawingSelector::DIALOG));
        assert_eq!(titles["tabs"][1]["title"], "Untitled.capy");
        let mut activation = switch(&mut window, &mut host, 1);
        assert_eq!(host.session.localization().language(), UiLanguage::Korean);
        assert_eq!(host.localization_generation(), 2);
        activation.work().unwrap();
        let epoch = host.session.state().document_file.epoch;
        let chinese = Localizer::shared(UiLanguage::SimplifiedChinese);
        assert!(host.set_localization(chinese.clone()));
        assert!(window.set_localization(chinese));
        assert_eq!(host.session.state().document_file.epoch, epoch);
        resume(&mut window, &mut host, &mut activation);
        assert_eq!(host.localization_generation(), 3);
        finish(host, window);
    }
}
