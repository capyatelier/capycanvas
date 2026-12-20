use crate::a11y::AccessibilityState;
use crate::host::{Host, Layer, NativeWindow, ShellEvent, ViewState, host};
use crate::ime::EditorState;
use ctk_runtime::ime::ImeComposer;
use crate::looper::{FrameClock, FrameRequests, Looper};
use crate::pacing::FrameTimeline;
use crate::motion::{self, Contact, MotionEvent, Sample, Tool};
use crate::services::AndroidServices;
use content_input::PenPhase;
use ctk::{KeyModifiers, MouseButton, OutputScale, PhysicalPx, Point, PointerPhase, TiledEdges, WindowCapabilities, WindowLogical};
use ctk_runtime::linux::thread_cpu_ms;
use ctk_runtime::shell::{AccessibilitySource, ContentSinkSlot, InWindowPopups, InactiveAccessibility, PopupLayers};
use ctk_runtime::platform::{
    AccessibilityAction, AccessibilityActivated, AccessibilityFactory, AccessibilityPlatform, CompositorPlatform, LoopHost, RuntimePlatform,
    FormFactor, ShellHandle, ShellLaunchConfig, ShellReady, SpawnedShell,
};
use ctk_runtime::router::{
    ContactInput, InputRouter, InputTimestamp, RouterAction, RouterInput, ScrollMotion, TouchInput,
};
use ctk_runtime::state::{
    CompMsg, CompSender, DisplayRotation, PopupOpenSpec, PopupSlot, PopupSurface, RuntimeCore, ScreenMetrics, ShellCmd, ShellLayout,
    ShellUiMsg, ShellUiSender, SurfaceConfigure, SurfaceSize,
};
use ctk_scene::{HitTestRegions, Rect};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};


pub struct AndroidEmbeddedSurface {
    pub canvas: Arc<NativeWindow>,
    pub frame_timeline: Arc<FrameTimeline>,
    pub buffer_quarter_turns: Arc<AtomicU32>,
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
        let state = AccessibilityState::new(initial, action, activated, f64::from(host.view().density));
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
        let density = f64::from(self.host.view().density);
        if self.state.lock().unwrap().update(update, density) {
            self.host.raise_accessibility_events();
        }
    }

    fn set_root_bounds(&mut self, _width: f64, _height: f64) {}

    fn set_focused(&mut self, _focused: bool) {}
}

struct AndroidShellHandle {
    tx: mpsc::Sender<ShellCmd>,
    looper: Arc<Looper>,
    stopped: Arc<AtomicBool>,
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
    match slot {
        PopupSlot::Menu => Layer::Menu,
        PopupSlot::Tooltip => Layer::Tooltip,
    }
}

struct AndroidPopupLayers(&'static Host);

impl PopupLayers for AndroidPopupLayers {
    fn place(&self, slot: PopupSlot, rect_logical: Rect, scale: f64) {
        let size = [rect_logical.width as u32, rect_logical.height as u32];
        let physical = SurfaceSize::Logical(size).physical_extent(OutputScale::new(scale));
        let origin = [(f64::from(rect_logical.x) * scale).round() as i32, (f64::from(rect_logical.y) * scale).round() as i32];
        self.0.place(popup_layer(slot), origin, physical, true);
    }
}

struct PlacedPopup {
    input_region: Option<HitTestRegions>,
    generation: u64,
    rect_logical: [f32; 4],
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
    view: ViewState,
    activity: ctk_runtime::lifecycle::Lifecycle,
    buffer_quarter_turns: Arc<AtomicU32>,
    configure_serial: u32,
    popups: InWindowPopups,
    menu: Option<PlacedPopup>,
    tooltip: Option<PlacedPopup>,
    pens: HashMap<(i32, bool), Arc<content_input::InputDevice>>,
    pen_normalizer: content_input::ContactNormalizer,
    ime: ImeComposer,
    mouse_buttons: i32,
    last_exclusions: Vec<Rect>,
    last_exclusion_scale: f64,
    services: Arc<AndroidServices>,
}

impl ShellState {
    fn scale(&self) -> f64 {
        f64::from(self.view.density).max(0.5)
    }

    fn logical(&self, physical: [f32; 2]) -> [f32; 2] {
        Point::<PhysicalPx>::from_array(physical).to_logical(OutputScale::new(self.scale())).to_array()
    }

    fn dispatch_router_action(&mut self, action: RouterAction) {
        if let Some(surface) = ctk_runtime::router::dispatch_content_action(self.content.sink(), action) {
            self.close_popup(surface.slot, Some(surface.generation), false);
        }
    }

    fn route_input(&mut self, input: RouterInput) {
        self.content.sync(&self.shared);
        let mut actions = Vec::new();
        self.router.handle(input, |action| actions.push(action));
        for action in actions {
            self.dispatch_router_action(action);
        }
    }

    fn apply_view(&mut self, view: ViewState, input_ns: u64) {
        let previous = std::mem::replace(&mut self.view, view);
        self.buffer_quarter_turns.store(view.buffer_quarter_turns, Ordering::Release);
        if previous.visible != view.visible {
            self.publish_lifecycle();
        }
        if crate::lifecycle::publishes_layout(previous != view, view.visible, view.physical) {
            self.publish_layout(input_ns);
        }
    }

    fn publish_lifecycle(&mut self) {
        let state = crate::lifecycle::presented(self.activity, self.view.visible);
        let time = InputTimestamp::same(ctk_runtime::linux::monotonic_ns());
        self.route_input(RouterInput::Lifecycle { state, scale: self.scale() as f32, time });
    }

    fn publish_layout(&mut self, input_ns: u64) {
        let physical = self.view.physical;
        let scale = self.scale();
        if !self.last_exclusions.is_empty() && scale.to_bits() != self.last_exclusion_scale.to_bits() {
            self.last_exclusion_scale = scale;
            self.host.set_system_gesture_exclusions(&self.last_exclusions, scale);
        }
        self.host.place(Layer::Canvas, [0, 0], physical, true);
        self.configure_serial = self.configure_serial.wrapping_add(1).max(1);
        let previous = self.shared.shell.layout.load();
        let layout = ShellLayout {
            geometry_epoch: previous.geometry_epoch.wrapping_add(1).max(1),
            size: SurfaceSize::Physical(physical),
            scale,
            refresh_hz: f64::from(self.view.refresh_hz).max(1.0),
            maximized: true,
            fullscreen: true,
            tiled: TiledEdges::default(),
            capabilities: WindowCapabilities { window_menu: false, maximize: false, minimize: false, close: false },
            activated: self.view.visible,
            configured: true,
            rotation: Some(DisplayRotation::from_quarter_turns(self.view.rotation_quarter_turns)),
            buffer_transform: DisplayRotation::from_quarter_turns(self.view.buffer_quarter_turns),
            insets: crate::insets::window_insets(
                crate::insets::RawInsets {
                    safe_area_px: self.view.safe_area_px,
                    cutout_px: self.view.cutout_px,
                    system_bars_px: self.view.system_bars_px,
                    keyboard_px: self.view.keyboard_px,
                    corners_px: self.view.corners_px,
                    system_gestures_px: self.view.system_gestures_px,
                    system_bars_visible: self.view.system_bars_visible,
                },
                scale,
            ),
            screen: Some(ScreenMetrics { extent: physical, ppi: None }),
            ..ShellLayout::default()
        };
        let configure = SurfaceConfigure::from_layout(&layout, self.configure_serial, false, input_ns);
        self.shared.shell.layout.store(Arc::new(layout));
        let _ = self.comp_tx.send(CompMsg::Configure(configure));
        self.ui_tx.send(ShellUiMsg::Viewport(configure));
        self.content.send_geometry(&self.shared);
    }

    fn popup_hit(&self, position: [f32; 2]) -> Option<(PopupSurface, [f32; 2])> {
        let menu = self.menu.as_ref()?;
        let [x, y, width, height] = menu.rect_logical;
        let rect = Rect::new(x, y, width, height);
        if !rect.contains(position) {
            return None;
        }
        let local = Point::<WindowLogical>::from_array(position).to_popup_local(rect).to_array();
        if menu.input_region.as_ref().is_some_and(|hits| hits.hit_test(local).is_none()) {
            return None;
        }
        Some((PopupSurface { slot: PopupSlot::Menu, generation: menu.generation }, local))
    }

    fn open_popup(&mut self, spec: PopupOpenSpec) {
        let rect = self.popups.open(&spec, self.shared.shell.layout.load().logical_size(), self.scale(), &self.comp_tx);
        self.router.set_popup_generation(spec.slot, spec.input_generation());
        let placed = PlacedPopup { input_region: spec.input_region, generation: spec.generation, rect_logical: [rect.x, rect.y, rect.width, rect.height] };
        match spec.slot {
            PopupSlot::Menu => self.menu = Some(placed),
            PopupSlot::Tooltip => self.tooltip = Some(placed),
        }
    }

    fn close_popup(&mut self, slot: PopupSlot, expected_generation: Option<u64>, notify_ui: bool) {
        let popup = match slot {
            PopupSlot::Menu => &mut self.menu,
            PopupSlot::Tooltip => &mut self.tooltip,
        };
        if expected_generation.is_some_and(|expected| popup.as_ref().map(|p| p.generation) != Some(expected)) {
            return;
        }
        let previous = popup.take();
        self.popups.close(slot);
        self.router.set_popup_generation(slot, None);
        self.host.place(popup_layer(slot), [0, 0], [1, 1], false);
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
                    self.ime.set_state(state);
                    self.host.set_text_input(&EditorState::of(&self.ime));
                }
            }
        }
    }

    fn drain_events(&mut self) {
        for event in self.host.take_events() {
            match event {
                ShellEvent::View => {
                    let view = self.host.view();
                    self.apply_view(view, ctk_runtime::linux::monotonic_ns());
                }
                ShellEvent::Motion(event) => self.route_motion(&event),
                ShellEvent::Ime(edit) => {
                    if let Some(ime) = self.ime.edit(edit) {
                        self.route_input(RouterInput::Ime { ime, time_ns: ctk_runtime::linux::monotonic_ns() });
                    }
                }
                ShellEvent::Key(key) => self.route_input(RouterInput::Key { key, time_ns: ctk_runtime::linux::monotonic_ns() }),
                ShellEvent::Drop { drag, phase, physical, files } => {
                    let input = drag.input(phase, self.logical(physical), files, ctk_runtime::linux::monotonic_ns());
                    self.route_input(RouterInput::Drop(input));
                }
                ShellEvent::Locales => self.services.locales_changed(),
                ShellEvent::Back => self.route_input(RouterInput::Back { time_ns: ctk_runtime::linux::monotonic_ns() }),
                ShellEvent::BackGesture(phase) => self.route_input(RouterInput::BackGesture {
                    phase,
                    time_ns: ctk_runtime::linux::monotonic_ns(),
                }),
                ShellEvent::Platform(ctk_runtime::lifecycle::PlatformEvent::Lifecycle(state)) => {
                    self.activity = state;
                    self.publish_lifecycle();
                }
                ShellEvent::Platform(event) => event.publish(&self.shared, &self.comp_tx, &self.ui_tx),
            }
        }
    }

    fn route_motion(&mut self, event: &MotionEvent) {
        let action = event.action();
        let flags = event.flags();
        let modifiers = motion::modifiers(event.meta_state());
        if let Some(motion) = motion::wheel(action, event.scroll_axes()) {
            if let Some(sample) = event.samples(0, Contact::Hover).last() {
                self.route_wheel(motion, sample, modifiers);
            }
            return;
        }
        for pointer in 0..event.pointer_count() {
            let tool = motion::tool(event.tool_type(pointer));
            let contact = if tool == Tool::Mouse { motion::mouse_contact(action, flags, pointer) } else { motion::contact(action, flags, pointer) };
            let Some(contact) = contact else { continue };
            match tool {
                Tool::Pen | Tool::Eraser => {
                    let device = self.pen_device(event.device_id(), event.prediction_available);
                    self.route_pen(&device, tool, contact, &event.samples(pointer, contact), event.predicted, modifiers, event.receipt_ns);
                }
                Tool::Mouse => {
                    if let Some(sample) = event.samples(pointer, contact).last() {
                        self.route_mouse(contact, motion::mouse_buttons(contact, event.button_state()), sample, modifiers);
                    }
                }
                Tool::Finger | Tool::Palm => {}
            }
        }
        let pointers = (0..event.pointer_count()).map(|pointer| (event.pointer_id(pointer), event.tool_type(pointer)));
        let fingers = motion::finger_samples(action, flags, pointers, |pointer, contact| event.samples(pointer, contact));
        let contacts = fingers.iter().map(|&(id, phase, sample)| self.touch_input(id, phase, &sample, event.receipt_ns)).collect();
        if let Some(frame) = RouterInput::touch_frame(self.scale() as f32, contacts) {
            self.route_input(frame);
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
        receipt_ns: u64,
    ) {
        if contact == Contact::Leave {
            let time_ns = samples.last().map_or(receipt_ns, |sample| sample.time_ns.min(receipt_ns));
            self.route_input(RouterInput::ContactLeave { contact: device.id, time_ns });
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
        let meta = content_input::BatchMeta::new(Arc::clone(device), device.id, tool, content_input::SampleFlags::MEASURED_TILT, receipt_ns);
        let mut batches = Vec::new();
        if predicted {
            self.pen_normalizer.normalize_predicted_into(meta, &content, |batch| batches.push(batch));
        } else {
            self.pen_normalizer.normalize_real_into(meta, &content, |batch| batches.push(batch));
        }
        for batch in batches {
            let last = *batch.last();
            let popup = self.popup_hit(self.logical(last.position));
            let batch = match popup {
                Some((_, local)) => {
                    let offset = [local[0] * scale - last.position[0], local[1] * scale - last.position[1]];
                    let Some(shifted) = batch.translated(offset) else { continue };
                    shifted
                }
                None => batch,
            };
            let surface = popup.map(|(surface, _)| surface);
            self.route_input(RouterInput::Contact(ContactInput { surface, batch, scale, modifiers, press_grant: None }));
        }
    }

    fn touch_input(&mut self, pointer_id: i32, phase: PointerPhase, sample: &Sample, receipt_ns: u64) -> TouchInput {
        let position_logical = self.logical(sample.position);
        let popup = if phase == PointerPhase::Down {
            self.popup_hit(position_logical)
        } else {
            self.router.touch_popup(pointer_id).and_then(|surface| {
                let menu = self.menu.as_ref().filter(|menu| menu.generation == surface.generation)?;
                Some((surface, [position_logical[0] - menu.rect_logical[0], position_logical[1] - menu.rect_logical[1]]))
            })
        };
        let (surface, position) = popup.map_or((None, position_logical), |(surface, local)| (Some(surface), local));
        TouchInput { slot: pointer_id, surface, phase, position_logical: Some(position), press_grant: None, time: InputTimestamp::new(sample.time_ns.min(receipt_ns), receipt_ns) }
    }

    fn route_wheel(&mut self, motion: ScrollMotion, sample: &Sample, modifiers: KeyModifiers) {
        let position_logical = self.logical(sample.position);
        let (surface, position) = self.popup_hit(position_logical).map_or((None, position_logical), |(surface, local)| (Some(surface), local));
        let scale = self.scale() as f32;
        self.route_input(RouterInput::Scroll { surface, position_logical: Some(position), scale, motion, modifiers, time_ns: sample.time_ns });
    }

    fn route_mouse(&mut self, contact: Contact, buttons: i32, sample: &Sample, modifiers: KeyModifiers) {
        let position_logical = self.logical(sample.position);
        let scale = self.scale() as f32;
        let time = InputTimestamp::same(sample.time_ns);
        if contact == Contact::Leave {
            self.route_input(RouterInput::PointerLeave { scale, time_ns: sample.time_ns });
            return;
        }
        self.route_input(RouterInput::PointerMove { buttons: None, position_logical, scale, modifiers, time });
        for (button, pressed) in motion::button_changes(std::mem::replace(&mut self.mouse_buttons, buttons), buttons) {
            if pressed && button == MouseButton::Primary && let Some((popup, local)) = self.popup_hit(position_logical) {
                self.route_input(RouterInput::PopupPointerClick {
                    slot: popup.slot,
                    generation: popup.generation,
                    source: ctk::PointerSource::Mouse { button },
                    position_logical: local,
                    time_ns: sample.time_ns,
                });
                continue;
            }
            self.route_input(RouterInput::PointerButton { button, pressed, scale, modifiers, press_grant: None, time });
        }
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
            let view = host.connect(looper.clone());
            let clock = match FrameClock::new(Arc::clone(&shared), comp_tx.clone(), Arc::clone(&requests), Arc::clone(&timeline), view.refresh_hz) {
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
            let buffer_quarter_turns = Arc::new(AtomicU32::new(view.buffer_quarter_turns));
            let services = Arc::new(AndroidServices::new(host));
            let ready = ShellReady {
                embedded: AndroidEmbeddedSurface {
                    surface_lease: Arc::clone(&canvas) as Arc<dyn std::any::Any + Send + Sync>,
                    canvas,
                    frame_timeline: timeline,
                    buffer_quarter_turns: Arc::clone(&buffer_quarter_turns),
                },
                compositor: Box::new(AndroidCompositorPlatform { host, requests }),
                shell: Arc::new(AndroidShellHandle { tx: cmd_tx, looper: Arc::clone(&looper), stopped: Arc::clone(&stopped) }),
                services: Arc::clone(&services) as Arc<dyn ctk_runtime::services::PlatformServices>,
                initial_scale: f64::from(view.density).max(0.5),
                form_factor: FormFactor::from_smallest_display_width(view.smallest_display_dp),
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
                view: ViewState::default(),
                activity,
                buffer_quarter_turns,
                configure_serial: 0,
                popups: InWindowPopups::new(Arc::new(AndroidPopupLayers(host))),
                menu: None,
                tooltip: None,
                pens: HashMap::new(),
                pen_normalizer: content_input::ContactNormalizer::new(),
                ime: ImeComposer::default(),
                mouse_buttons: 0,
                last_exclusions: Vec::new(),
                last_exclusion_scale: 0.0,
                services,
            };
            state.apply_view(view, ctk_runtime::linux::monotonic_ns());
            if ready_tx.send(Ok(ready)).is_err() {
                host.disconnect();
                return;
            }
            while !state.stopped.load(Ordering::Acquire) {
                looper.poll();
                state.drain_events();
                state.drain_commands();
                state.content.sync(&state.shared);
                clock.service(state.view.visible);
            }
            host.disconnect();
            drop(clock);
        })
        .map_err(|error| format!("spawn ctk-android-shell failed: {error}"))?;
    let ready = ready_rx.recv().map_err(|_| "ctk-android-shell exited before initialization".to_string())??;
    Ok((ready, content_bind_tx, Box::new(thread)))
}
