use crate::owner::OwnerSender;
use crate::owner_state::{OwnerMsg, dark_theme_override_from_env};
use ctk::{
    DirectGestureBinding, DirectScrollTarget, ImeCursorState, ImeEvent, KeyPress, MouseButton,
    PointerPhase, ScrollKey, StillBackdropRect, WindowChromeState,
};
use ctk_render::UiRenderer;
use ctk_runtime::compositor::upload_rgba_texture;
use ctk_runtime::pacing::PresentationClock;
use ctk_runtime::platform::{BackdropFrame, BackdropSource, GpuBackendFactory, GpuContext};
use ctk_runtime::router::{
    ContentEventSink, PenContactPhase, PenDeviceDescriptor, PenSample, PenToolKind,
    RoutedContentEvent,
};
use ctk_runtime::state::{
    ActionSink, PopupSlot, ScaledStillBackdrops, SharedState, TextureKey, TexturePoolSpec, UiMsg,
};
use ctk_runtime::ui::{AppDirty, AppEventOutcome, AppPopupDescriptor, BuiltAppScene, CtkApp};
use ctk_scene::SceneTransaction;
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::render_thread::PublishedBackdrop;
use layer_core::{Point, TiltAxes};
use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
use layer_render_wgpu::BackdropRegion;
use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    CloseDecision, ContactPhase, DocumentLocation, Localizer, PenDeviceInfo, PointerButton,
    UiAction, UiLanguage, UiSnapshot,
};
use layer_ui_app::a11y::ROOT_NODE_ID;
use layer_ui_app::{
    BRUSH_STAMP_TEXTURE_BASE, LAYER_THUMB_POOL_CAPACITY, LAYER_THUMB_TEXTURE_BASE,
    PROOF_DIAL_TEXTURE_EDGE, PROOF_DIAL_TEXTURE_ID, UiEventOutcome, WorkspaceHost,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

pub const BRUSH_STAMP_NAMESPACE: u32 = 1;
pub const LAYER_THUMB_NAMESPACE: u32 = 2;
pub const PROOF_DIAL_NAMESPACE: u32 = 3;

pub const PROOF_TEXTURE_KEY: TextureKey = TextureKey {
    namespace: PROOF_DIAL_NAMESPACE,
    id: 0,
    sub_id: 0,
    revision: 0,
};

pub fn brush_stamp_key(bubble_id: u32) -> TextureKey {
    TextureKey {
        namespace: BRUSH_STAMP_NAMESPACE,
        id: u64::from(bubble_id),
        sub_id: 0,
        revision: 0,
    }
}

pub fn brush_stamp_pool(bubble_id: u32) -> TexturePoolSpec {
    TexturePoolSpec::Direct {
        texture_id: BRUSH_STAMP_TEXTURE_BASE + u64::from(bubble_id),
    }
}

pub fn layer_thumb_key(layer_id: u64, mask: bool, revision: u64) -> TextureKey {
    TextureKey {
        namespace: LAYER_THUMB_NAMESPACE,
        id: layer_id,
        sub_id: u64::from(mask),
        revision,
    }
}

pub fn layer_thumb_pool() -> TexturePoolSpec {
    TexturePoolSpec::LruPool {
        pool_id: LAYER_THUMB_NAMESPACE,
        base_texture_id: LAYER_THUMB_TEXTURE_BASE,
        capacity: LAYER_THUMB_POOL_CAPACITY,
    }
}

pub enum CapyAction {
    Ui {
        action: UiAction,
        seq: u64,
        accepted_ns: u64,
    },
    Proof {
        action: ProofAction,
        seq: u64,
        accepted_ns: u64,
    },
    RespondDocumentClose {
        id: u32,
        decision: CloseDecision,
    },
    RespondWorkspaceCloseRecovery {
        discard: bool,
    },
}

pub enum CapyUiEvent {
    WorkspaceCloseRecovery(bool),
    #[cfg(any(test, feature = "test-support"))]
    QueryInventory(mpsc::Sender<layer_ui_app::WorkspaceInventory>),
    #[cfg(any(test, feature = "test-support"))]
    QueryRenameText(mpsc::Sender<Option<String>>),
}

pub type CapySharedState = SharedState<UiSnapshot>;
pub type CapyUiMsg = UiMsg<UiSnapshot, CapyAction, CapyUiEvent>;

struct ThumbnailRequestBatch(Vec<(u64, u64, bool)>);

pub trait HostServices: Send + Sync + 'static {
    fn init_process(&self) {}
    fn thread_cpu_ms(&self) -> f64 {
        0.0
    }
    fn workspaces_dir(&self) -> Option<PathBuf>;
    fn import_photo(
        &self,
        path: &Path,
        policy: layer_ui::PhotoOpenPolicy,
        localization: &layer_ui::Localizer,
    ) -> Result<(layer_core::Document, Option<DocumentLocation>), String>;
}

pub struct FrameClockAdapter(pub Arc<FrameClock>);

impl PresentationClock for FrameClockAdapter {
    fn refresh(&self) -> Option<u64> {
        self.0.refresh()
    }

    fn next_presentation(&self, now_ns: u64) -> Option<u64> {
        self.0.next_presentation(now_ns)
    }

    fn observe(&self, presented_ns: u64, refresh_ns: u64) {
        self.0.observe(presented_ns, refresh_ns);
    }
}

pub struct PublishedBackdropSource(pub Arc<Mutex<Option<PublishedBackdrop>>>);

impl BackdropSource for PublishedBackdropSource {
    fn latest(&self) -> Option<BackdropFrame> {
        let guard = self.0.lock().ok()?;
        let backdrop = guard.as_ref()?;
        Some(BackdropFrame {
            texture: backdrop.texture.clone(),
            extent: backdrop.extent,
            reprojection: backdrop.reprojection.0,
        })
    }
}

pub fn to_backdrop_regions(backdrops: &ScaledStillBackdrops) -> Vec<BackdropRegion> {
    let scale = backdrops.scale.max(0.5);
    backdrops
        .rects
        .iter()
        .map(|entry| {
            let px = entry.rect.scale(scale);
            let r = entry.radii.scale(scale).0;
            BackdropRegion::rounded(
                [px.x, px.y, px.width, px.height],
                r,
                BackdropRegion::SQUIRCLE,
            )
        })
        .collect()
}

pub struct CapyGpuFactory;

impl GpuBackendFactory for CapyGpuFactory {
    fn create_instance(&self) -> wgpu::Instance {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::VULKAN;
        layer_host::gpu::native_instance(descriptor)
    }

    fn create_headless(&self, instance: &wgpu::Instance) -> Result<GpuContext, String> {
        let localization = Localizer::shared(UiLanguage::English);
        let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
            instance,
            &localization,
            wgpu::PowerPreference::HighPerformance,
        ))?;
        Ok(GpuContext {
            adapter: gpu.factory.adapter().clone(),
            device: gpu.factory.device().clone(),
            queue: gpu.factory.queue().clone(),
        })
    }

    fn create_for_surface(
        &self,
        instance: &wgpu::Instance,
        surface: &wgpu::Surface<'static>,
    ) -> Result<GpuContext, String> {
        let localization = Localizer::shared(UiLanguage::English);
        let gpu = pollster::block_on(layer_host::gpu::process_gpu(
            instance,
            surface,
            &localization,
            wgpu::PowerPreference::HighPerformance,
            &|_| None,
        ))?;
        Ok(GpuContext {
            adapter: gpu.factory.adapter().clone(),
            device: gpu.factory.device().clone(),
            queue: gpu.factory.queue().clone(),
        })
    }
}

pub struct CapyActionSink {
    owner: OwnerSender,
}

impl CapyActionSink {
    pub fn new(owner: OwnerSender) -> Self {
        Self { owner }
    }
}

impl ActionSink<CapyAction> for CapyActionSink {
    fn send_action(&self, action: CapyAction) {
        match action {
            CapyAction::Ui {
                action,
                seq,
                accepted_ns,
            } => {
                self.owner.send(OwnerMsg::DispatchAsync {
                    action,
                    seq,
                    accepted_ns,
                });
            }
            CapyAction::Proof {
                action,
                seq,
                accepted_ns,
            } => {
                self.owner.send(OwnerMsg::DispatchProofAsync {
                    action,
                    seq,
                    accepted_ns,
                });
            }
            CapyAction::RespondDocumentClose { id, decision } => {
                self.owner.send(OwnerMsg::RespondDocumentClose {
                    id,
                    decision,
                    reply: None,
                });
            }
            CapyAction::RespondWorkspaceCloseRecovery { discard } => {
                self.owner
                    .send(OwnerMsg::RespondWorkspaceCloseRecovery { discard });
            }
        }
    }

    fn on_chrome_changed(&self) {
        self.owner.send(OwnerMsg::ChromeChanged);
    }

    fn on_extra_request(&self, payload: Box<dyn std::any::Any + Send>) {
        if let Ok(batch) = payload.downcast::<ThumbnailRequestBatch>() {
            if !batch.0.is_empty() {
                self.owner.send(OwnerMsg::RequestThumbnails(batch.0));
            }
        }
    }

    fn on_request_close(&self) {
        self.owner.send(OwnerMsg::RequestClose);
    }
}

fn to_contact_phase(phase: PointerPhase) -> ContactPhase {
    match phase {
        PointerPhase::Down => ContactPhase::Down,
        PointerPhase::Move => ContactPhase::Move,
        PointerPhase::Up => ContactPhase::Up,
        PointerPhase::Cancel | PointerPhase::Leave => ContactPhase::Cancel,
    }
}

fn to_pointer_button(button: MouseButton) -> PointerButton {
    match button {
        MouseButton::Primary => PointerButton::Primary,
        MouseButton::Secondary | MouseButton::Middle => PointerButton::Pan,
        MouseButton::Other => PointerButton::Other,
    }
}

fn to_engine_pen_phase(phase: PenContactPhase) -> PenPhase {
    match phase {
        PenContactPhase::Hover => PenPhase::Hover,
        PenContactPhase::Down => PenPhase::Down,
        PenContactPhase::Move => PenPhase::Move,
        PenContactPhase::Up => PenPhase::Up,
        PenContactPhase::Cancel => PenPhase::Cancel,
    }
}

fn to_tool_kind(tool: PenToolKind) -> ToolKind {
    match tool {
        PenToolKind::Pen => ToolKind::Pen,
        PenToolKind::Eraser => ToolKind::Eraser,
    }
}

pub fn wayland_pen_device_info(desc: &PenDeviceDescriptor) -> Arc<PenDeviceInfo> {
    let name = if desc.name.is_empty() {
        "Wayland Tablet"
    } else {
        desc.name.as_str()
    };
    let identity = serde_json::json!([
        desc.vendor_hex.as_deref(),
        desc.product_hex.as_deref(),
        name,
        desc.hardware_serial,
        desc.hardware_id_wacom
    ]);
    Arc::new(PenDeviceInfo {
        id: desc.device_id,
        key: format!("gtk:{identity}"),
        label: name.to_owned(),
        native_to_surface: TiltAxes::default(),
    })
}

pub fn headless_pen_device_info(desc: &PenDeviceDescriptor) -> Arc<PenDeviceInfo> {
    Arc::new(PenDeviceInfo {
        id: desc.device_id,
        key: "headless:pen".into(),
        label: if desc.name.is_empty() {
            "Headless Pen".into()
        } else {
            desc.name.clone()
        },
        native_to_surface: TiltAxes::default(),
    })
}

pub struct CapyContentSink {
    owner: OwnerSender,
    pen_info_fn: Arc<dyn Fn(&PenDeviceDescriptor) -> Arc<PenDeviceInfo> + Send + Sync>,
    pen_info_cache: Mutex<std::collections::HashMap<u64, Arc<PenDeviceInfo>>>,
}

impl CapyContentSink {
    pub fn new(
        owner: OwnerSender,
        pen_info_fn: Arc<dyn Fn(&PenDeviceDescriptor) -> Arc<PenDeviceInfo> + Send + Sync>,
    ) -> Self {
        Self {
            owner,
            pen_info_fn,
            pen_info_cache: Mutex::new(std::collections::HashMap::new()),
        }
    }

    fn resolve_pen_info(&self, desc: &PenDeviceDescriptor) -> Arc<PenDeviceInfo> {
        let mut cache = self.pen_info_cache.lock().unwrap();
        cache
            .entry(desc.device_id)
            .or_insert_with(|| (self.pen_info_fn)(desc))
            .clone()
    }
}

impl ContentEventSink for CapyContentSink {
    fn on_content_event(&self, event: RoutedContentEvent) {
        match event {
            RoutedContentEvent::Pointer {
                id,
                phase,
                button,
                position_physical,
                time_ns,
            } => {
                self.owner.send(OwnerMsg::Pointer {
                    id,
                    phase: to_contact_phase(phase),
                    button: to_pointer_button(button),
                    position_physical,
                    time_ns,
                });
            }
            RoutedContentEvent::PointerHover(hover) => {
                self.owner.send(OwnerMsg::PointerHover(hover.map(
                    |(pos, timestamp_ns)| PenEvent {
                        device_id: 1,
                        sequence: 0,
                        timestamp_ns,
                        view_revision: 0,
                        surface_position: Point {
                            x: pos[0],
                            y: pos[1],
                        },
                        pressure: 0.0,
                        tilt_radians: [0.0; 2],
                        twist_radians: 0.0,
                        distance: 0.0,
                        phase: PenPhase::Hover,
                        tool: ToolKind::Mouse,
                        flags: SampleFlags::PRIMARY,
                    },
                )));
            }
            RoutedContentEvent::Touch {
                id,
                phase,
                position_physical,
                time_ns,
            } => {
                self.owner.send(OwnerMsg::Touch {
                    id,
                    phase: to_contact_phase(phase),
                    position_physical,
                    time_ns,
                });
            }
            RoutedContentEvent::Pinch {
                phase,
                origin_physical,
                delta_physical,
                scale,
                rotation,
            } => {
                self.owner.send(OwnerMsg::Pinch {
                    phase,
                    origin_physical,
                    delta_physical,
                    scale,
                    rotation,
                });
            }
            RoutedContentEvent::Pen(sample) => {
                let info = self.resolve_pen_info(&sample.device);
                let PenSample {
                    device,
                    sequence,
                    timestamp_ns,
                    phase,
                    position_physical,
                    pressure,
                    tilt_radians,
                    twist_radians,
                    distance,
                    tool,
                    has_tilt,
                    has_rotation,
                    buttons,
                } = sample;
                let mut flag_bits = SampleFlags::PRIMARY.0;
                if device.indirect_pointer {
                    flag_bits |= SampleFlags::INDIRECT_POINTER.0;
                }
                if has_tilt {
                    flag_bits |= SampleFlags::MEASURED_TILT.0;
                }
                if has_rotation {
                    flag_bits |= SampleFlags::BARREL_TWIST.0;
                }
                let pen_event = PenEvent {
                    device_id: device.device_id,
                    sequence,
                    timestamp_ns,
                    view_revision: 0,
                    surface_position: Point {
                        x: position_physical[0],
                        y: position_physical[1],
                    },
                    pressure,
                    tilt_radians,
                    twist_radians,
                    distance,
                    phase: to_engine_pen_phase(phase),
                    tool: to_tool_kind(tool),
                    flags: SampleFlags(flag_bits),
                };
                self.owner.send(OwnerMsg::Pen {
                    event: pen_event,
                    info,
                    buttons,
                });
            }
            RoutedContentEvent::CanvasGeometry {
                logical_size,
                scale,
            } => {
                self.owner.send(OwnerMsg::CanvasGeometry {
                    logical_size,
                    scale,
                });
            }
            RoutedContentEvent::RequestClose => {
                self.owner.send(OwnerMsg::RequestClose);
            }
        }
    }
}

pub struct CapyCtkApp {
    host: WorkspaceHost,
}

impl Default for CapyCtkApp {
    fn default() -> Self {
        Self::new()
    }
}

impl CapyCtkApp {
    pub fn new() -> Self {
        Self {
            host: WorkspaceHost::new(),
        }
    }

    fn convert_outcome(
        &mut self,
        out: UiEventOutcome,
        accepted_ns: u64,
    ) -> AppEventOutcome<CapyAction> {
        let mut actions = Vec::with_capacity(out.actions.len() + out.proof_actions.len() + 2);
        if let Some((id, decision)) = out.close_confirm_response {
            actions.push(CapyAction::RespondDocumentClose { id, decision });
        }
        if let Some(discard) = out.workspace_close_recovery {
            actions.push(CapyAction::RespondWorkspaceCloseRecovery { discard });
        }
        for action in out.actions {
            let seq = self.host.next_action_seq();
            actions.push(CapyAction::Ui {
                action,
                seq,
                accepted_ns,
            });
        }
        for action in out.proof_actions {
            let seq = self.host.next_action_seq();
            actions.push(CapyAction::Proof {
                action,
                seq,
                accepted_ns,
            });
        }
        AppEventOutcome {
            actions,
            compositor_override: out.compositor_override,
            clear_compositor_override: out.clear_compositor_override,
            scroll_update: out.scroll_update,
            start_scroll_fling: out.start_scroll_fling,
            cancel_scroll_fling: out.cancel_scroll_fling,
            window_command: out.window_command,
            needs_rebuild: out.needs_rebuild || out.glass_changed,
            popup_changed: out.popup_changed,
            ime_changed: out.ime_changed,
            a11y_changed: out.a11y_changed,
            consumed: out.consumed,
        }
    }
}

impl CtkApp for CapyCtkApp {
    type Snapshot = UiSnapshot;
    type Action = CapyAction;
    type Query = CapyUiEvent;

    fn initial_accessibility_tree(&self) -> accesskit::TreeUpdate {
        let mut root = accesskit::Node::new(accesskit::Role::Window);
        root.set_label("Capy Canvas");
        accesskit::TreeUpdate {
            nodes: vec![(ROOT_NODE_ID, root)],
            tree: Some(accesskit::TreeInfo::new(ROOT_NODE_ID)),
            tree_id: accesskit::TreeId::ROOT,
            focus: ROOT_NODE_ID,
        }
    }

    fn register_render_nodes(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut UiRenderer,
        ui_tx: &mpsc::Sender<CapyUiMsg>,
    ) -> Vec<wgpu::Texture> {
        layer_ui_app::register_capy_render_nodes(renderer);
        let proof_rgba = layer_ui::proof_panel::sdr_direction_texture(PROOF_DIAL_TEXTURE_EDGE);
        let proof_texture = upload_rgba_texture(
            device,
            queue,
            "ui proof dial",
            PROOF_DIAL_TEXTURE_EDGE,
            PROOF_DIAL_TEXTURE_EDGE,
            &proof_rgba,
        );
        let proof_view = proof_texture.create_view(&wgpu::TextureViewDescriptor::default());
        renderer.register_texture(device, PROOF_DIAL_TEXTURE_ID, &proof_view);
        let _ = ui_tx.send(UiMsg::TextureReady {
            key: PROOF_TEXTURE_KEY,
            texture_id: PROOF_DIAL_TEXTURE_ID,
        });
        vec![proof_texture]
    }

    fn build_resize_fallback_scene(
        logical_size: [u32; 2],
        scale: f64,
        chrome: WindowChromeState,
        snapshot: Option<Arc<UiSnapshot>>,
        now_ns: u64,
    ) -> (SceneTransaction, Vec<StillBackdropRect>) {
        let mut host = WorkspaceHost::new();
        host.set_window_chrome(chrome);
        if let Some(snap) = snapshot {
            host.update_snapshot(snap, now_ns);
        }
        let built = host.build_scene(
            [logical_size[0].max(1) as f32, logical_size[1].max(1) as f32],
            scale.max(0.5) as f32,
            dark_theme_override_from_env(),
            now_ns,
        );
        (built.scene, built.still_backdrops)
    }

    fn update_snapshot(&mut self, snap: Arc<UiSnapshot>, now_ns: u64) -> AppDirty {
        let was_renaming = self.host.is_renaming_layer();
        let rebuild = self.host.update_snapshot(snap, now_ns);
        let ime = self.host.is_renaming_layer() != was_renaming;
        AppDirty {
            rebuild,
            popup: false,
            ime,
            a11y: rebuild || ime,
        }
    }

    fn set_window_chrome(&mut self, chrome: WindowChromeState) -> bool {
        self.host.set_window_chrome(chrome)
    }

    fn handle_pointer(
        &mut self,
        phase: PointerPhase,
        button: MouseButton,
        pos: [f32; 2],
        vp: [f32; 2],
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<CapyAction> {
        let out = self.host.pointer_event(
            to_contact_phase(phase),
            to_pointer_button(button),
            pos,
            vp,
            input_ns,
        );
        self.convert_outcome(out, now_ns)
    }

    fn handle_pointer_secondary(
        &mut self,
        pos: [f32; 2],
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<CapyAction> {
        let out = self.host.secondary_click(pos, input_ns);
        self.convert_outcome(out, now_ns)
    }

    fn handle_pointer_hover(
        &mut self,
        pos: Option<[f32; 2]>,
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<CapyAction> {
        let out = self.host.pointer_hover(pos, input_ns);
        self.convert_outcome(out, now_ns)
    }

    fn handle_touch(
        &mut self,
        id: u64,
        phase: PointerPhase,
        pos: [f32; 2],
        vp: [f32; 2],
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<CapyAction> {
        let out = self
            .host
            .touch_event(id, to_contact_phase(phase), pos, vp, input_ns);
        self.convert_outcome(out, now_ns)
    }

    fn handle_scroll(
        &mut self,
        pos: [f32; 2],
        delta: [f32; 2],
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<CapyAction> {
        let out = self.host.scroll_event(pos, delta, input_ns);
        self.convert_outcome(out, now_ns)
    }

    fn handle_key(
        &mut self,
        key: &KeyPress,
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<CapyAction> {
        let out = self.host.key_event(key, input_ns);
        self.convert_outcome(out, now_ns)
    }

    fn handle_ime(
        &mut self,
        ime: &ImeEvent,
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<CapyAction> {
        let out = self.host.ime_event(ime, input_ns);
        self.convert_outcome(out, now_ns)
    }

    fn handle_popup_motion(&mut self, slot: PopupSlot, pos: [f32; 2]) -> bool {
        slot == PopupSlot::Menu && self.host.popup_pointer_motion(pos)
    }

    fn handle_popup_click(
        &mut self,
        slot: PopupSlot,
        pos: [f32; 2],
        now_ns: u64,
    ) -> AppEventOutcome<CapyAction> {
        if slot == PopupSlot::Menu {
            let out = self.host.popup_pointer_click(pos);
            self.convert_outcome(out, now_ns)
        } else {
            AppEventOutcome::default()
        }
    }

    fn handle_popup_dismissed(&mut self, slot: PopupSlot) -> bool {
        match slot {
            PopupSlot::Menu => self.host.close_menu_popup(),
            PopupSlot::Tooltip => self.host.close_tooltip_popup(),
        }
    }

    fn handle_window_focus(&mut self, focused: bool) -> bool {
        !focused && self.host.dismiss_all_popups()
    }

    fn handle_a11y_action(
        &mut self,
        req: accesskit::ActionRequest,
        now_ns: u64,
    ) -> AppEventOutcome<CapyAction> {
        let out = self.host.apply_accessibility_action(req, now_ns);
        self.convert_outcome(out, now_ns)
    }

    fn build_a11y_tree(&mut self) -> accesskit::TreeUpdate {
        self.host.build_accessibility_tree()
    }

    fn build_scene(&mut self, vp: [f32; 2], scale: f32, now_ns: u64) -> BuiltAppScene {
        let built = self
            .host
            .build_scene(vp, scale, dark_theme_override_from_env(), now_ns);
        let mut extra_requests: Vec<Box<dyn std::any::Any + Send>> = Vec::new();
        if !built.requested_thumbnails.is_empty() {
            extra_requests.push(Box::new(ThumbnailRequestBatch(built.requested_thumbnails)));
        }
        BuiltAppScene {
            scene: built.scene,
            still_backdrops: built.still_backdrops,
            need_full_cache: built.need_full_cache,
            need_subsurface_sync: built.need_subsurface_sync,
            motion: built.motion,
            navigator_overviews: built.navigator_overviews,
            extra_requests,
            ime_active: self.host.is_renaming_layer(),
        }
    }

    fn direct_scroll_targets(&self) -> Vec<DirectScrollTarget> {
        self.host.direct_scroll_targets()
    }

    fn has_active_drag(&self) -> bool {
        self.host.has_active_drag()
    }

    fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        self.host.active_direct_gesture()
    }

    fn active_popup(&self, slot: PopupSlot) -> Option<AppPopupDescriptor> {
        let popup = match slot {
            PopupSlot::Menu => self.host.active_menu_popup()?,
            PopupSlot::Tooltip => self.host.active_tooltip_popup()?,
        };
        Some(AppPopupDescriptor {
            id: popup.id,
            anchor_rect: popup.anchor_rect,
            logical_size: popup.logical_size,
            grab: popup.grab,
            opened_input_ns: popup.opened_input_ns,
            hovered_item: popup.hovered_item,
        })
    }

    fn build_popup_scene(&mut self, slot: PopupSlot, scale: f32) -> Option<SceneTransaction> {
        let popup = match slot {
            PopupSlot::Menu => self.host.active_menu_popup()?.clone(),
            PopupSlot::Tooltip => self.host.active_tooltip_popup()?.clone(),
        };
        Some(
            self.host
                .build_popup_scene(&popup, dark_theme_override_from_env(), scale),
        )
    }

    fn ime_state(&mut self) -> ImeCursorState {
        self.host.ime_state()
    }

    fn on_texture_ready(&mut self, key: TextureKey, texture_id: u64) -> bool {
        match key.namespace {
            BRUSH_STAMP_NAMESPACE => self.host.set_stamp_texture(key.id as u32, Some(texture_id)),
            LAYER_THUMB_NAMESPACE => {
                self.host
                    .set_layer_thumbnail(key.id, key.sub_id != 0, key.revision, texture_id)
            }
            PROOF_DIAL_NAMESPACE => self.host.set_proof_texture_ready(true),
            _ => false,
        }
    }

    fn sync_scroll_offset(&mut self, key: ScrollKey, offset_y: f32) -> (bool, f32) {
        let changed = self.host.sync_scroll_offset(key, offset_y);
        (changed, self.host.scroll_offset(key))
    }

    fn ack_chrome_presented(&mut self, rev: u64) -> bool {
        self.host.ack_chrome_presented(rev)
    }

    fn set_content_moving(&mut self, moving: bool) -> Option<bool> {
        self.host
            .set_canvas_camera_moving(moving)
            .then(|| self.host.glass().need_subsurface_sync(moving))
    }

    fn on_compositor_settled(&mut self, now_ns: u64) -> bool {
        self.host.on_compositor_settled(now_ns)
    }

    fn has_animating_drawers(&self) -> bool {
        self.host.has_animating_drawers()
    }

    fn query_target(&self, name: &str) -> Option<[f32; 4]> {
        self.host.query_target(name)
    }

    fn handle_custom(
        &mut self,
        query: CapyUiEvent,
        vp: [f32; 2],
        scale: f32,
        now_ns: u64,
    ) -> AppDirty {
        match query {
            CapyUiEvent::WorkspaceCloseRecovery(open) => {
                let changed = self.host.set_workspace_close_recovery(open);
                AppDirty {
                    rebuild: changed,
                    popup: false,
                    ime: false,
                    a11y: changed,
                }
            }
            #[cfg(any(test, feature = "test-support"))]
            CapyUiEvent::QueryInventory(reply) => {
                let (_built, inv) = self.host.build_scene_with_inventory(
                    vp,
                    scale,
                    dark_theme_override_from_env(),
                    now_ns,
                );
                let _ = reply.send(inv);
                AppDirty::default()
            }
            #[cfg(any(test, feature = "test-support"))]
            CapyUiEvent::QueryRenameText(reply) => {
                let _ = reply.send(self.host.inline_rename_editor().map(|e| e.display_text()));
                AppDirty::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_key_matches_gtk_identity_format() {
        let desc = PenDeviceDescriptor {
            device_id: 2,
            vendor_hex: Some("056a".into()),
            product_hex: Some("1234".into()),
            name: "CapyCanvas test tablet".into(),
            hardware_serial: 42,
            hardware_id_wacom: 7,
            indirect_pointer: false,
        };
        let info = wayland_pen_device_info(&desc);
        assert_eq!(info.key, r#"gtk:["056a","1234","CapyCanvas test tablet",42,7]"#);
    }
}
