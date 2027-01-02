use crate::a11y::AccessibilityState;
use crate::host::{Host, Layer, NativeWindow, ShellEvent, host};
use crate::ime::EditorState;
use crate::insets::AdjustmentBoundsProducer;
use crate::lifecycle::{PublishKind, PublishedView, ViewEvent};
use ctk_runtime::ime::ImeComposer;
use crate::looper::{FrameClock, FrameRequests, Looper};
use crate::pacing::FrameTimeline;
use crate::motion::{self, Contact, MotionEvent, Sample, Tool};
use crate::services::AndroidServices;
use content_input::PenPhase;
use ctk::{KeyModifiers, OutputScale, PhysicalPx, Point, PointerPhase};
use ctk_runtime::linux::thread_cpu_ms;
use ctk_runtime::shell::{AccessibilitySource, ContentSinkSlot, InWindowPopups, InactiveAccessibility, PopupLayers};
use ctk_runtime::platform::{
    AccessibilityAction, AccessibilityActivated, AccessibilityFactory, AccessibilityPlatform, CompositorPlatform, LoopHost, RuntimePlatform,
    FormFactor, ShellHandle, ShellLaunchConfig, ShellReady, SpawnedShell,
};
use ctk_runtime::router::{
    ContactInput, InputRouter, InputTimestamp, RouterInput, ScrollMotion, TouchInput,
};
use ctk_runtime::state::{
    CompMsg, CompSender, PinnedPresentation, PopupOpenSpec, PopupSlot, PresentedHitSnapshot, RuntimeCore,
    ShellCmd, ShellUiMsg, ShellUiSender, SurfaceConfigure, SurfaceSize,
};
use ctk_scene::Rect;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};


pub struct AndroidEmbeddedSurface {
    pub canvas: Arc<NativeWindow>,
    pub frame_timeline: Arc<FrameTimeline>,
    pub surface_lease: Arc<dyn std::any::Any + Send + Sync>,
}

#[derive(Default)]
pub struct AndroidRuntimePlatform;

impl RuntimePlatform<AndroidEmbeddedSurface> for AndroidRuntimePlatform {
    fn thread_cpu_ms(&self) -> f64 {
        thread_cpu_ms()
    }

    fn loop_host(&self) -> Arc<dyn LoopHost> {
        ctk_runtime::linux::loop_host()
    }

    fn accessibility_factory(&self) -> AccessibilityFactory {
        Box::new(|initial, action, activated| match host() {
            Ok(host) => Box::new(AndroidAccessibility::new(host, initial, action, activated)),
            Err(_) => Box::new(InactiveAccessibility),
        })
    }

    fn spawn_shell(
        self: Box<Self>,
        _config: ShellLaunchConfig,
        shared: Arc<RuntimeCore>,
        comp_tx: CompSender,
        ui_tx: ShellUiSender,
    ) -> Result<SpawnedShell<AndroidEmbeddedSurface>, String> {
        spawn_shell_thread(host()?, shared, comp_tx, ui_tx)
    }
}

struct AndroidAccessibility {
    host: &'static Host,
    state: Arc<Mutex<AccessibilityState>>,
    source: AccessibilitySource,
}

impl AndroidAccessibility {
    fn new(host: &'static Host, initial: accesskit::TreeUpdate, action: AccessibilityAction, activated: AccessibilityActivated) -> Self {
        let state = AccessibilityState::new(initial, action, activated, f64::from(host.density()));
        let source = state.source();
        let state = Arc::new(Mutex::new(state));
        host.serve_accessibility(&state);
        Self { host, state, source }
    }
}

impl AccessibilityPlatform for AndroidAccessibility {
    fn is_active(&self) -> bool {
        self.source.is_active()
    }

    fn update_tree(&mut self, update: accesskit::TreeUpdate) {
        let density = f64::from(self.host.density());
        if self.state.lock().unwrap().update(update, density) {
            self.host.raise_accessibility_events();
        }
    }

    fn set_root_bounds(&mut self, _width: f64, _height: f64) {}

    fn set_focused(&mut self, _focused: bool) {}
}

struct AndroidShellHandle {
    host: &'static Host,
    shared: Arc<RuntimeCore>,
    tx: mpsc::Sender<ShellCmd>,
    looper: Arc<Looper>,
    stopped: Arc<AtomicBool>,
    adjustments: Mutex<AdjustmentBoundsProducer>,
}

impl ShellHandle for AndroidShellHandle {
    fn send(&self, cmd: ShellCmd) {
        let _ = self.tx.send(cmd);
        crate::host::Wake::wake(&*self.looper);
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        crate::host::Wake::wake(&*self.looper);
    }

    fn note_presented_snapshot(&self, snapshot: &Arc<PresentedHitSnapshot>) {
        let changed = self.adjustments.lock().unwrap().offer(snapshot, &self.shared.shell.layout.load());
        if let Some(coords) = changed {
            self.host.set_adjustment_bounds(snapshot, &coords);
        }
    }
}

struct AndroidCompositorPlatform {
    host: &'static Host,
    requests: Arc<FrameRequests>,
}

impl CompositorPlatform for AndroidCompositorPlatform {
    fn create_popup_surface(&self, instance: &wgpu::Instance, slot: PopupSlot) -> Result<wgpu::Surface<'static>, String> {
        let layer = popup_layer(slot);
        unsafe { instance.create_surface_unsafe(self.host.window(layer).target()) }
            .map_err(|error| format!("Android {layer:?} surface: {error}"))
    }

    fn crops_swapchain(&self) -> bool {
        false
    }

    fn request_main_frame_callback(&self) {
        self.requests.frame();
    }

    fn set_popup_viewport(&self, _slot: PopupSlot, _source: (f64, f64, f64, f64), _dest: (i32, i32)) {}

    fn request_popup_presentation_feedback(&self, _slot: PopupSlot, _seq: u64) -> bool {
        false
    }

    fn present_attached(&self, present: &mut dyn FnMut()) -> bool {
        self.host.present_attached(present)
    }

    fn flush(&self) {}
}

fn popup_layer(slot: PopupSlot) -> Layer {
    let PopupSlot::Tooltip = slot;
    Layer::Tooltip
}

struct AndroidPopupLayers(&'static Host);

impl PopupLayers for AndroidPopupLayers {
    fn place(&self, slot: PopupSlot, rect_logical: Rect, scale: f64) {
        let PopupSlot::Tooltip = slot;
        let size = [rect_logical.width as u32, rect_logical.height as u32];
        let physical = SurfaceSize::Logical(size).physical_extent(OutputScale::new(scale));
        let origin = [(f64::from(rect_logical.x) * scale).round() as i32, (f64::from(rect_logical.y) * scale).round() as i32];
        self.0.place_tooltip(origin, physical, true);
    }
}

struct PlacedPopup {
    generation: u64,
}

struct ShellState {
    host: &'static Host,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
    router: InputRouter,
    content: ContentSinkSlot,
    cmd_rx: mpsc::Receiver<ShellCmd>,
    stopped: Arc<AtomicBool>,
    visible: bool,
    activity: ctk_runtime::lifecycle::Lifecycle,
    window_focus: crate::lifecycle::WindowFocusState,
    popups: InWindowPopups,
    tooltip: Option<PlacedPopup>,
    pens: HashMap<(i32, bool), Arc<content_input::InputDevice>>,
    pen_normalizer: content_input::ContactNormalizer,
    pen_side_button: content_input::PressButton,
    ime: ImeComposer,
    mouse_buttons: i32,
    trackpad: motion::AndroidTrackpadGesture,
    last_exclusions: Vec<Rect>,
    last_exclusion_scale: f64,
    services: Arc<AndroidServices>,
}

impl ShellState {
    fn scale(&self) -> f64 {
        self.shared.shell.layout.load().scale
    }

    fn rotation(&self) -> u32 {
        self.shared.shell.layout.load().rotation.map_or(0, |r| r.quarter_turns())
    }

    fn logical(&self, physical: [f32; 2]) -> [f32; 2] {
        Point::<PhysicalPx>::from_array(physical).to_logical(OutputScale::new(self.scale())).to_array()
    }

    fn route_input(&mut self, input: RouterInput) {
        self.route_input_pinned(input, None);
    }

    fn route_input_pinned(
        &mut self,
        input: RouterInput,
        pinned: Option<&Arc<ctk_runtime::state::PresentedHitSnapshot>>,
    ) {
        self.content.sync(&self.shared);
        let sink = self.content.sink();
        self.router.handle_pinned(input, pinned, |action| {
            ctk_runtime::router::dispatch_content_action(sink, action);
        });
    }

    fn apply_view(&mut self, event: ViewEvent, input_ns: u64) {
        match event {
            ViewEvent::Revoked { bound, detached } => {
                let prev = self.shared.shell.layout.load_full();
                if prev.turned_at < bound {
                    let mut fenced = (*prev).clone();
                    fenced.turned_at = bound;
                    self.shared.shell.layout.store(Arc::new(fenced));
                }
                if detached {
                    if std::mem::replace(&mut self.visible, false) {
                        self.publish_lifecycle(self.scale());
                    }
                    self.close_popup(PopupSlot::Tooltip, None, true);
                }
            }
            ViewEvent::Published(published) => {
                let incoming_scale = f64::from(published.sample.density).max(0.5);
                if !std::mem::replace(&mut self.visible, true) {
                    self.publish_lifecycle(incoming_scale);
                }
                self.publish_layout(published, input_ns);
            }
        }
    }

    fn publish_lifecycle(&mut self, scale: f64) {
        let state = crate::lifecycle::presented(self.activity, self.visible);
        let time = InputTimestamp::same(ctk_runtime::linux::monotonic_ns());
        let scale = scale as f32;
        self.route_input(RouterInput::Lifecycle { state, scale, time });
        if let Some(focused) = self.window_focus.sync(state) {
            self.route_input(RouterInput::WindowFocus { focused, scale, time });
        }
    }

    fn publish_layout(&mut self, published: PublishedView, input_ns: u64) {
        let prev = self.shared.shell.layout.load_full();
        let layout = published.to_shell_layout(self.visible);
        if !self.last_exclusions.is_empty() && layout.scale.to_bits() != self.last_exclusion_scale.to_bits() {
            self.last_exclusion_scale = layout.scale;
            self.host.set_system_gesture_exclusions(&self.last_exclusions, layout.scale);
        }
        self.content.sync(&self.shared);
        let sink = self.content.sink();
        let layout = self.router.store_layout(layout, input_ns, |action| {
            ctk_runtime::router::dispatch_content_action(sink, action);
        });
        if layout.turned_at > prev.turned_at {
            self.pen_normalizer.reset();
            self.trackpad.reset();
        }
        if published.kind != PublishKind::Metrics {
            self.close_popup(PopupSlot::Tooltip, None, true);
        }
        let configure = SurfaceConfigure::from_layout(&layout, 0, false, input_ns);
        let _ = self.comp_tx.send(CompMsg::Configure(configure));
        self.ui_tx.send(ShellUiMsg::Viewport(configure));
        self.content.send_geometry(&self.shared);
    }

    fn open_popup(&mut self, spec: PopupOpenSpec) {
        let PopupSlot::Tooltip = spec.slot;
        self.popups.open(&spec, self.shared.shell.layout.load().logical_size(), self.scale(), &self.comp_tx);
        self.tooltip = Some(PlacedPopup { generation: spec.generation });
    }

    fn close_popup(&mut self, slot: PopupSlot, expected_generation: Option<u64>, notify_ui: bool) {
        let PopupSlot::Tooltip = slot;
        let popup = &mut self.tooltip;
        if expected_generation.is_some_and(|expected| popup.as_ref().map(|p| p.generation) != Some(expected)) {
            return;
        }
        let previous = popup.take();
        self.popups.close(slot);
        self.host.place_tooltip([0, 0], [1, 1], false);
        if let Some(previous) = previous {
            let _ = self.comp_tx.send(CompMsg::PopupClose { slot, generation: previous.generation });
            if notify_ui {
                self.ui_tx.send(ShellUiMsg::PopupDismissed { slot, generation: previous.generation });
            }
        }
    }

    fn drain_commands(&mut self) {
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            match cmd {
                ShellCmd::OpenPopup(spec) => self.open_popup(spec),
                ShellCmd::ClosePopup { slot, generation } => self.close_popup(slot, Some(generation), false),
                ShellCmd::SetCursor(decision) => *self.shared.telemetry.current_cursor.lock().unwrap() = decision.for_device(ctk::CursorDevice::Pointer),
                ShellCmd::RequestClose => {
                    self.content.request_close(&self.shared);
                }
                ShellCmd::CloseWindow => {
                    self.shared.telemetry.closed.close();
                    self.stopped.store(true, Ordering::Release);
                    self.host.finish();
                }
                ShellCmd::BackUnhandled => self.host.move_to_back(),
                ShellCmd::SetBackNavigable(enabled) => self.host.set_back_enabled(enabled),
                ShellCmd::SetSystemGestureExclusions(rects) => {
                    let scale = self.scale();
                    self.last_exclusions = rects;
                    self.last_exclusion_scale = scale;
                    self.host.set_system_gesture_exclusions(&self.last_exclusions, scale);
                }
                ShellCmd::SetSystemBars(bars) => self.host.set_system_bars(bars),
                ShellCmd::Minimize
                | ShellCmd::Maximize
                | ShellCmd::Unmaximize
                | ShellCmd::ToggleMaximize
                | ShellCmd::SetFullscreen(_)
                | ShellCmd::StartMove(_)
                | ShellCmd::ShowWindowMenu(_)
                | ShellCmd::SetLogicalSize(_)
                | ShellCmd::SetTitle(_)
                | ShellCmd::SetUnsavedWork(_) => {}
                ShellCmd::SetImeState(state) => {
                    let purpose_changed = self.ime.state().purpose != state.purpose;
                    let sync = self.ime.set_state(state);
                    if sync.keyboard.is_some() || sync.reset || sync.changed || purpose_changed {
                        self.host.set_text_input(&EditorState::of(&self.ime, sync.reset), sync.keyboard);
                    }
                }
            }
        }
    }

    fn drain_events(&mut self) {
        for event in self.host.take_events() {
            match event {
                ShellEvent::View(view) => {
                    self.apply_view(view, ctk_runtime::linux::monotonic_ns());
                }
                ShellEvent::Motion(event, pinned) => self.route_motion(&event, pinned),
                ShellEvent::Ime(edit) => {
                    if let Some(ime) = self.ime.edit(edit) {
                        self.route_input(RouterInput::Ime { ime, time_ns: ctk_runtime::linux::monotonic_ns() });
                    }
                    self.host.set_text_input(&EditorState::of(&self.ime, false), None);
                }
                ShellEvent::Key(key) => self.route_input(RouterInput::Key { key, time_ns: ctk_runtime::linux::monotonic_ns() }),
                ShellEvent::Drop { drag, phase, physical, files } => {
                    let input = drag.input(phase, self.logical(physical), files, ctk_runtime::linux::monotonic_ns());
                    self.route_input(RouterInput::Drop(input));
                }
                ShellEvent::Locales => self.services.locales_changed(),
                ShellEvent::TouchSettings => self.services.touch_settings_changed(),
                ShellEvent::Appearance => self.services.appearance_changed(),
                ShellEvent::Focus(focused) => {
                    let state = crate::lifecycle::presented(self.activity, self.visible);
                    if let Some(effective) = self.window_focus.set_focus(focused, state) {
                        if !effective { self.trackpad.reset(); }
                        let time = InputTimestamp::same(ctk_runtime::linux::monotonic_ns());
                        self.route_input(RouterInput::WindowFocus { focused: effective, scale: self.scale() as f32, time });
                    }
                }
                ShellEvent::Back => self.route_input(RouterInput::Back { time_ns: ctk_runtime::linux::monotonic_ns() }),
                ShellEvent::BackGesture(phase) => self.route_input(RouterInput::BackGesture {
                    phase,
                    time_ns: ctk_runtime::linux::monotonic_ns(),
                }),
                ShellEvent::Platform(ctk_runtime::lifecycle::PlatformEvent::Lifecycle(state)) => {
                    self.activity = state;
                    self.publish_lifecycle(self.scale());
                }
                ShellEvent::Platform(event) => event.publish(&self.shared, &self.comp_tx, &self.ui_tx),
            }
        }
    }

    fn end_contacts_for_turn(&mut self, receipt_ns: u64) {
        self.content.sync(&self.shared);
        let sink = self.content.sink();
        self.router.end_contacts_for_turn(receipt_ns, |action| {
            ctk_runtime::router::dispatch_content_action(sink, action);
        });
        self.pen_normalizer.reset();
        self.pen_side_button = content_input::PressButton::Primary;
        self.trackpad.reset();
    }

    fn route_motion(&mut self, event: &MotionEvent, pinned: Option<PinnedPresentation>) {
        let action = event.action();
        let flags = event.flags();
        if !motion::rotation_matches(event.display_rotation, self.rotation()) {
            for pointer in 0..event.pointer_count() {
                if motion::tool(event.tool_type(pointer)) == Tool::Mouse
                    && let Some(contact) = motion::mouse_contact(action, flags, pointer)
                {
                    self.mouse_buttons = motion::mouse_buttons(contact, event.button_state());
                }
            }
            if self.router.has_live_contacts() || self.pen_normalizer.is_active() || self.trackpad.is_active() {
                self.end_contacts_for_turn(event.receipt_ns);
            }
            return;
        }
        let modifiers = motion::modifiers(event.meta_state());
        let scale = self.scale() as f32;
        if motion::is_trackpad_gesture(event.classification) || self.trackpad.is_active() {
            let anchor = event.trackpad_anchor_logical(scale);
            let samples = event.trackpad_samples(scale);
            let (consumed, inputs) = self.trackpad.step(
                event.classification, action, flags, anchor, scale, modifiers,
                &samples, self.router.has_active_touches(), event.receipt_ns,
            );
            for input in inputs { self.route_input(input); }
            if consumed { return; }
        }
        if let Some(motion) = motion::wheel(action, event.scroll_axes()) {
            if let Some(sample) = event.samples(0, Contact::Hover).last() {
                self.route_wheel(motion, sample, modifiers);
            }
            return;
        }
        let pinned_snap = pinned.as_ref().map(PinnedPresentation::snapshot);
        for pointer in 0..event.pointer_count() {
            let tool = motion::tool(event.tool_type(pointer));
            let contact = match tool {
                Tool::Mouse => motion::mouse_contact(action, flags, pointer),
                Tool::Pen | Tool::Eraser => {
                    self.pen_side_button = motion::pen_side_button(action, event.button_state(), self.pen_side_button);
                    let id = u64::from(event.device_id().unsigned_abs()).max(1);
                    let tip_down = self.pen_normalizer.active_contact().is_some_and(|(active, _)| active == id);
                    motion::pen_contact(action, flags, pointer, tip_down)
                }
                Tool::Finger | Tool::Palm => motion::contact(action, flags, pointer),
            };
            let Some(contact) = contact else { continue };
            match tool {
                Tool::Pen | Tool::Eraser => {
                    let device = self.pen_device(event.device_id(), event.prediction_available);
                    self.route_pen(&device, tool, contact, &event.samples(pointer, contact), event.predicted, modifiers, pinned_snap, event.receipt_ns);
                }
                Tool::Mouse => {
                    self.route_mouse(contact, motion::mouse_buttons(contact, event.button_state()), &event.samples(pointer, contact), modifiers, pinned_snap);
                }
                Tool::Finger | Tool::Palm => {}
            }
        }
        let pointers = (0..event.pointer_count()).map(|pointer| (event.pointer_id(pointer), event.tool_type(pointer)));
        let fingers = motion::finger_samples(action, flags, pointers, |pointer, contact| event.samples(pointer, contact));
        let scale = self.scale() as f32;
        let items: Vec<_> = fingers.iter().map(|&(id, phase, palm, sample)| (self.touch_input(id, phase, &sample, event.receipt_ns), palm)).collect();
        for frame in motion::split_finger_frames(scale, items) {
            self.route_input_pinned(frame, pinned_snap);
        }
    }

    fn pen_device(&mut self, device_id: i32, predicts: bool) -> Arc<content_input::InputDevice> {
        Arc::clone(self.pens.entry((device_id, predicts)).or_insert_with(|| {
            let prediction = if predicts { content_input::DeviceFeatures::PREDICTION.0 } else { 0 };
            Arc::new(content_input::InputDevice::pen(
                u64::from(device_id.unsigned_abs()).max(1),
                content_input::Axes(content_input::Axes::PRESSURE.0 | content_input::Axes::TILT.0 | content_input::Axes::DISTANCE.0),
                content_input::DeviceFeatures(content_input::DeviceFeatures::HISTORY.0 | content_input::DeviceFeatures::HOVER.0 | prediction),
                2,
            ))
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn route_pen(
        &mut self,
        device: &Arc<content_input::InputDevice>,
        tool: Tool,
        contact: Contact,
        samples: &[Sample],
        predicted: bool,
        modifiers: KeyModifiers,
        pinned: Option<&Arc<ctk_runtime::state::PresentedHitSnapshot>>,
        receipt_ns: u64,
    ) {
        if contact == Contact::Leave {
            let time_ns = samples.last().map_or(receipt_ns, |sample| sample.time_ns.min(receipt_ns));
            self.route_input(RouterInput::ContactHoverExit { contact: device.id, time_ns });
            return;
        }
        let phase = match contact {
            Contact::Down => PenPhase::Down,
            Contact::Move => PenPhase::Move,
            Contact::Up => PenPhase::Up,
            Contact::Cancel => PenPhase::Cancel,
            Contact::Hover | Contact::Leave => PenPhase::Hover,
        };
        let last = samples.len().saturating_sub(1);
        let content: Vec<_> = samples.iter().enumerate().map(|(index, sample)| content_input::Sample {
            position: sample.position,
            pressure: if matches!(phase, PenPhase::Down | PenPhase::Move) { sample.pressure } else { 0.0 },
            tilt: sample.tilt,
            twist: 0.0,
            distance: sample.distance,
            time_ns: if predicted { sample.time_ns } else { sample.time_ns.min(receipt_ns) },
            phase: if index == last || matches!(phase, PenPhase::Hover) { phase } else { PenPhase::Move },
            estimate: None,
        }).collect();
        let tool = if tool == Tool::Eraser { content_input::ToolKind::Eraser } else { content_input::ToolKind::Pen };
        let scale = self.scale() as f32;
        let meta = content_input::BatchMeta::new(Arc::clone(device), device.id, tool, content_input::SampleFlags::MEASURED_TILT, receipt_ns).with_button(self.pen_side_button);
        let mut batches = Vec::new();
        if predicted {
            self.pen_normalizer.normalize_predicted_into(meta, &content, |batch| batches.push(batch));
        } else {
            self.pen_normalizer.normalize_real_into(meta, &content, |batch| batches.push(batch));
        }
        for batch in batches {
            self.route_input_pinned(RouterInput::Contact(ContactInput { batch, scale, modifiers, press_grant: None }), pinned);
        }
    }

    fn touch_input(&mut self, pointer_id: i32, phase: PointerPhase, sample: &Sample, receipt_ns: u64) -> TouchInput {
        let position_logical = self.logical(sample.position);
        TouchInput { slot: pointer_id, phase, position_logical: Some(position_logical), press_grant: None, time: InputTimestamp::new(sample.time_ns.min(receipt_ns), receipt_ns) }
    }

    fn route_wheel(&mut self, motion: ScrollMotion, sample: &Sample, modifiers: KeyModifiers) {
        let position_logical = self.logical(sample.position);
        let scale = self.scale() as f32;
        self.route_input(RouterInput::Scroll { position_logical: Some(position_logical), scale, motion, modifiers, time_ns: sample.time_ns });
    }

    fn route_mouse(
        &mut self,
        contact: Contact,
        buttons: i32,
        samples: &[Sample],
        modifiers: KeyModifiers,
        pinned: Option<&Arc<ctk_runtime::state::PresentedHitSnapshot>>,
    ) {
        let path: Vec<_> = samples.iter().map(|sample| (self.logical(sample.position), sample.time_ns)).collect();
        let scale = self.scale() as f32;
        self.content.sync(&self.shared);
        let sink = self.content.sink();
        motion::mouse_inputs(
            &mut self.mouse_buttons,
            contact,
            buttons,
            &path,
            scale,
            modifiers,
            |input| {
                self.router.handle_pinned(input, pinned, |action| {
                    ctk_runtime::router::dispatch_content_action(sink, action);
                });
            },
        );
    }
}

fn spawn_shell_thread(
    host: &'static Host,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
) -> Result<SpawnedShell<AndroidEmbeddedSurface>, String> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<ShellReady<AndroidEmbeddedSurface>, String>>();
    let (content, content_bind_tx) = ContentSinkSlot::new();
    let thread = std::thread::Builder::new()
        .name("ctk-android-shell".into())
        .spawn(move || {
            let looper = match Looper::prepare() {
                Ok(looper) => Arc::new(looper),
                Err(error) => {
                    let _ = ready_tx.send(Err(error));
                    return;
                }
            };
            let requests = Arc::new(FrameRequests::new(Arc::clone(&looper)));
            let timeline = Arc::new(FrameTimeline::default());
            let (initial, bound, attached) = match host.connect(looper.clone(), Arc::clone(&shared)) {
                Ok(initial) => initial,
                Err(error) => {
                    let _ = ready_tx.send(Err(error));
                    return;
                }
            };
            let clock = match FrameClock::new(Arc::clone(&shared), comp_tx.clone(), Arc::clone(&requests), Arc::clone(&timeline), initial.sample.refresh_hz) {
                Ok(clock) => clock,
                Err(error) => {
                    host.disconnect();
                    let _ = ready_tx.send(Err(error));
                    return;
                }
            };
            let (cmd_tx, cmd_rx) = mpsc::channel();
            let stopped = Arc::new(AtomicBool::new(false));
            let canvas = host.window(Layer::Canvas);
            let services = Arc::new(AndroidServices::new(host));
            let ready = ShellReady {
                embedded: AndroidEmbeddedSurface {
                    surface_lease: Arc::clone(&canvas) as Arc<dyn std::any::Any + Send + Sync>,
                    canvas,
                    frame_timeline: timeline,
                },
                compositor: Box::new(AndroidCompositorPlatform { host, requests }),
                shell: Arc::new(AndroidShellHandle {
                    host,
                    shared: Arc::clone(&shared),
                    tx: cmd_tx,
                    looper: Arc::clone(&looper),
                    stopped: Arc::clone(&stopped),
                    adjustments: Mutex::default(),
                }),
                services: Arc::clone(&services) as Arc<dyn ctk_runtime::services::PlatformServices>,
                initial_scale: f64::from(initial.sample.density).max(0.5),
                form_factor: FormFactor::from_smallest_display_width(initial.sample.smallest_display_dp()),
            };
            let activity = shared.shell.lifecycle();
            let mut state = ShellState {
                host,
                router: InputRouter::new(Arc::clone(&shared), comp_tx.clone(), ui_tx.clone()),
                shared,
                comp_tx,
                ui_tx,
                content,
                cmd_rx,
                stopped,
                visible: false,
                activity,
                window_focus: crate::lifecycle::WindowFocusState::default(),
                popups: InWindowPopups::new(Arc::new(AndroidPopupLayers(host))),
                tooltip: None,
                pens: HashMap::new(),
                pen_normalizer: content_input::ContactNormalizer::new(),
                pen_side_button: content_input::PressButton::Primary,
                ime: ImeComposer::default(),
                mouse_buttons: 0,
                trackpad: motion::AndroidTrackpadGesture::default(),
                last_exclusions: Vec::new(),
                last_exclusion_scale: 0.0,
                services,
            };
            let now = ctk_runtime::linux::monotonic_ns();
            if attached {
                state.apply_view(ViewEvent::Published(initial), now);
            } else {
                state.publish_layout(initial, now);
                if bound > initial.generation {
                    state.apply_view(ViewEvent::Revoked { bound, detached: false }, now);
                }
            }
            if ready_tx.send(Ok(ready)).is_err() {
                host.disconnect();
                return;
            }
            while !state.stopped.load(Ordering::Acquire) {
                let timeout_ms = state.router.next_deadline_ns().map_or(-1, |due| {
                    due.saturating_sub(ctk_runtime::linux::monotonic_ns()).div_ceil(1_000_000).min(i32::MAX as u64) as i32
                });
                looper.poll(timeout_ms);
                state.drain_events();
                state.route_input(RouterInput::Tick { time_ns: ctk_runtime::linux::monotonic_ns() });
                state.drain_commands();
                state.content.sync(&state.shared);
                clock.service(state.visible);
            }
            host.disconnect();
            drop(clock);
        })
        .map_err(|error| format!("spawn ctk-android-shell failed: {error}"))?;
    let ready = ready_rx.recv().map_err(|_| "ctk-android-shell exited before initialization".to_string())??;
    Ok((ready, content_bind_tx, Box::new(thread)))
}
