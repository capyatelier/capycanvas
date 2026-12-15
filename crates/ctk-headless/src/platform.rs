use crate::{
    HeadlessAccessibility, HeadlessAccessibilityHandle, HeadlessEvent, HeadlessPresentationDriver,
    HeadlessWindowConfig, HeadlessWindowState, ImeEvent as HeadlessImeEvent,
    ImeState as HeadlessImeState, InputPhase, KeyEvent, KeyModifiers as HeadlessKeyModifiers,
    MouseButton as HeadlessMouseButton, OffscreenFrameSnapshot, PenPhase as HeadlessPenPhase,
    PenTool, PinchPhase, PresentationCompletion, PresentationMode,
    SyntheticClock,
};
use accesskit::{ActionRequest, TreeUpdate};
use ctk::{
    ImeCursorState, ImeEvent as WidgetImeEvent, KeyModifiers as WidgetKeyModifiers,
    KeyPress as WidgetKeyPress, MouseButton as CtkMouseButton, PointerPhase, PointerSource,
    NativeSerial, PressAuthority, PressGrant, TiledEdges, WindowCapabilities,
};
use ctk_scene::CursorIcon;
use ctk_runtime::platform::{
    AccessibilityFactory, AccessibilityPlatform, CompositorPlatform, LoopHost, LoopWaker, PopupAck,
    RuntimePlatform, ShellHandle, ShellLaunchConfig, ShellReady, SpawnedShell, SteppedLoopHost, ThreadLoopHost,
};
use ctk_runtime::router::{
    ContactInput, ContentEventSink, InputRouter, InputTimestamp, PenPhase, RoutedContentEvent, RouterInput, ScrollMotion, ScrollSource, TouchInput, dispatch_content_action,
};
use ctk_runtime::state::{
    CompMsg, CompSender, GesturePhase, PopupFrameSample, PopupSlot,
    PopupSurface, RuntimeCore, SharedTelemetry, ShellCmd, ShellLayout, ShellUiMsg, ShellUiSender,
};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, Weak, mpsc};
use std::time::Duration;

struct HeadlessLoopWaker {
    clock: Arc<SyntheticClock>,
    driver: HeadlessPresentationDriver,
    signaled: Mutex<bool>,
    cv: Condvar,
}

impl HeadlessLoopWaker {
    fn new(clock: Arc<SyntheticClock>, driver: HeadlessPresentationDriver) -> Self {
        Self {
            clock,
            driver,
            signaled: Mutex::new(false),
            cv: Condvar::new(),
        }
    }
}

impl LoopWaker for HeadlessLoopWaker {
    fn wake(&self) {
        let mut signaled = self.signaled.lock().unwrap();
        *signaled = true;
        self.cv.notify_all();
    }

    fn wait_until(&self, deadline_ns: Option<u64>) {
        let mut signaled = self.signaled.lock().unwrap();
        if *signaled {
            *signaled = false;
            return;
        }
        match deadline_ns {
            None => {
                while !*signaled {
                    signaled = self.cv.wait(signaled).unwrap();
                }
                *signaled = false;
            }
            Some(target) => {
                let now = self.clock.now_ns();
                if target <= now {
                    return;
                }
                let step = (target - now).min(2_000_000);
                let started = std::time::Instant::now();
                let (mut guard, _) = self.cv.wait_timeout(signaled, Duration::from_nanos(step)).unwrap();
                *guard = false;
                if self.driver.mode() == PresentationMode::Auto {
                    self.clock.advance_to(now.saturating_add((started.elapsed().as_nanos() as u64).min(step)));
                }
            }
        }
    }
}

struct AccessibilityAdapter(HeadlessAccessibility);

impl AccessibilityPlatform for AccessibilityAdapter {
    fn update_tree(&mut self, update: TreeUpdate) {
        self.0.update_tree(update);
    }

    fn set_root_bounds(&mut self, width: f64, height: f64) {
        self.0.set_root_bounds(width, height);
    }

    fn set_focused(&mut self, focused: bool) {
        self.0.set_focused(focused);
    }
}

fn to_ctk_button(button: HeadlessMouseButton) -> CtkMouseButton {
    match button {
        HeadlessMouseButton::Primary => CtkMouseButton::Primary,
        HeadlessMouseButton::Secondary => CtkMouseButton::Secondary,
        HeadlessMouseButton::Middle => CtkMouseButton::Middle,
        HeadlessMouseButton::Other(_) => CtkMouseButton::Other,
    }
}

fn to_pointer_phase(phase: InputPhase) -> PointerPhase {
    match phase {
        InputPhase::Down => PointerPhase::Down,
        InputPhase::Move => PointerPhase::Move,
        InputPhase::Up => PointerPhase::Up,
        InputPhase::Cancel => PointerPhase::Cancel,
    }
}

fn to_pen_phase(phase: HeadlessPenPhase) -> PenPhase {
    match phase {
        HeadlessPenPhase::Hover => PenPhase::Hover,
        HeadlessPenPhase::Down => PenPhase::Down,
        HeadlessPenPhase::Move => PenPhase::Move,
        HeadlessPenPhase::Up => PenPhase::Up,
        HeadlessPenPhase::Cancel => PenPhase::Cancel,
    }
}

fn to_pen_tool(tool: PenTool) -> content_input::ToolKind {
    match tool {
        PenTool::Pen => content_input::ToolKind::Pen,
        PenTool::Eraser => content_input::ToolKind::Eraser,
    }
}

fn to_gesture_phase(phase: PinchPhase) -> GesturePhase {
    match phase {
        PinchPhase::Begin => GesturePhase::Begin,
        PinchPhase::Update => GesturePhase::Update,
        PinchPhase::End => GesturePhase::End,
    }
}

fn to_widget_modifiers(modifiers: HeadlessKeyModifiers) -> WidgetKeyModifiers {
    WidgetKeyModifiers {
        ctrl: modifiers.ctrl,
        shift: modifiers.shift,
        alt: modifiers.alt,
        logo: modifiers.logo,
        ..WidgetKeyModifiers::default()
    }
}

fn to_widget_key(key: KeyEvent) -> WidgetKeyPress {
    WidgetKeyPress {
        keysym: key.keysym,
        utf8: key.utf8,
        modifiers: to_widget_modifiers(key.modifiers),
    }
}

fn to_widget_ime(ime: HeadlessImeEvent) -> WidgetImeEvent {
    WidgetImeEvent {
        delete_before: ime.delete_before,
        delete_after: ime.delete_after,
        commit: ime.commit,
        preedit: ime.preedit,
        preedit_cursor: ime.preedit_cursor,
    }
}

fn to_headless_ime_state(state: &ImeCursorState) -> HeadlessImeState {
    HeadlessImeState {
        enabled: state.enabled,
        cursor_rect: [
            state.cursor_rect.x,
            state.cursor_rect.y,
            state.cursor_rect.width,
            state.cursor_rect.height,
        ],
        surrounding_text: state.surrounding_text.clone(),
        cursor_byte: state.cursor_byte as usize,
        anchor_byte: state.anchor_byte as usize,
    }
}

fn apply_completion(
    telemetry: &SharedTelemetry,
    comp_tx: &CompSender,
    completion: PresentationCompletion,
) {
    for seq in completion.main_feedback_seqs {
        if let Some(meta) = telemetry.pending_feedback.lock().unwrap().remove(&seq) {
            let stamp = completion.presented_ns.max(meta.frame_end_ns);
            telemetry
                .window_frames
                .lock()
                .unwrap()
                .push(meta.into_sample(stamp));
        }
    }
    for (_slot, seq) in completion.popup_feedback_seqs {
        if let Some(meta) = telemetry
            .pending_popup_feedback
            .lock()
            .unwrap()
            .remove(&seq)
        {
            let stamp = completion.presented_ns.max(meta.presented_fallback_ns);
            telemetry
                .popup_frames
                .lock()
                .unwrap()
                .push(PopupFrameSample {
                    is_menu: meta.slot == PopupSlot::Menu,
                    generation: meta.generation,
                    opened_input_ns: meta.opened_input_ns,
                    presented_ns: stamp,
                });
        }
    }
    if completion.fire_frame_callback {
        let _ = comp_tx.send(CompMsg::FrameCallbackDone);
    }
}

struct HeadlessPopupAckAdapter {
    slot: PopupSlot,
    driver: HeadlessPresentationDriver,
}

impl PopupAck for HeadlessPopupAckAdapter {
    fn ack(&self, serial: u32, logical: [u32; 2]) {
        self.driver.ack_popup_configure(self.slot, serial, logical);
    }
}

struct HeadlessCompositorAdapter {
    driver: HeadlessPresentationDriver,
    telemetry: Arc<SharedTelemetry>,
    comp_tx: CompSender,
    composed_chrome: bool,
}

impl CompositorPlatform for HeadlessCompositorAdapter {
    fn composes_chrome(&self) -> bool {
        self.composed_chrome
    }

    fn offscreen_format(&self) -> Option<wgpu::TextureFormat> {
        Some(self.driver.format())
    }

    fn on_offscreen_present(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: Option<PopupSlot>,
        texture: &wgpu::Texture,
        extent: [u32; 2],
        damage: &[wgpu::SurfaceDamageRect],
    ) {
        let snapshot = OffscreenFrameSnapshot::new(
            device.clone(),
            queue.clone(),
            texture.clone(),
            extent,
            damage.to_vec(),
        );
        if let Some(completion) = self
            .driver
            .record_present(slot, snapshot)
        {
            apply_completion(&self.telemetry, &self.comp_tx, completion);
        }
    }

    fn create_main_surface(
        &self,
        _instance: &wgpu::Instance,
    ) -> Result<wgpu::Surface<'static>, String> {
        Err("headless compositor renders offscreen".into())
    }

    fn create_popup_surface(
        &self,
        _instance: &wgpu::Instance,
        _slot: PopupSlot,
    ) -> Result<wgpu::Surface<'static>, String> {
        Err("headless compositor renders offscreen".into())
    }

    fn set_main_viewport(&self, source: (f64, f64, f64, f64), dest: (i32, i32)) {
        self.driver.set_main_viewport(source, dest);
    }

    fn ack_main_configure(&self, serial: u32, logical: [u32; 2]) {
        self.driver.ack_main_configure(serial, logical);
    }

    fn request_main_frame_callback(&self) {
        self.driver.request_main_frame_callback();
    }

    fn request_main_presentation_feedback(&self, seq: u64) -> bool {
        if self.composed_chrome { return false; }
        self.driver.request_main_feedback(seq);
        true
    }

    fn set_popup_viewport(
        &self,
        slot: PopupSlot,
        source: (f64, f64, f64, f64),
        dest: (i32, i32),
    ) {
        self.driver
            .set_popup_viewport(slot, source, dest);
    }

    fn request_popup_presentation_feedback(&self, slot: PopupSlot, seq: u64) -> bool {
        self.driver
            .request_popup_feedback(slot, seq);
        true
    }

    fn commit_main_only(&self) {
        if let Some(completion) = self.driver.record_commit() {
            apply_completion(&self.telemetry, &self.comp_tx, completion);
        }
    }

    fn flush(&self) {}

    fn composed_configure_committer(&self) -> Option<Arc<dyn ctk_runtime::platform::CommitConfigure>> {
        let driver = self.driver.clone();
        Some(Arc::new(move |serial, logical| driver.ack_main_configure(serial, logical)))
    }

    fn composed_presentation_feedback(&self) -> Option<Arc<dyn ctk_runtime::platform::RequestFeedback>> {
        let (driver, telemetry, comp_tx) = (self.driver.clone(), self.telemetry.clone(), self.comp_tx.clone());
        Some(Arc::new(move |seq| {
            driver.request_main_feedback(seq);
            if let Some(completion) = driver.record_composed_commit() {
                apply_completion(&telemetry, &comp_tx, completion);
            }
        }))
    }
}

enum ShellMessage {
    Cmd(ShellCmd),
    Event {
        event: HeadlessEvent,
        timestamp_ns: u64,
    },
    Sync(mpsc::Sender<()>),
    Stop,
}

struct HeadlessShellHandle {
    tx: mpsc::Sender<ShellMessage>,
}

impl ShellHandle for HeadlessShellHandle {
    fn send(&self, cmd: ShellCmd) {
        let _ = self.tx.send(ShellMessage::Cmd(cmd));
    }

    fn stop(&self) {
        let _ = self.tx.send(ShellMessage::Stop);
    }
}

pub struct HeadlessEmbeddedHost {
    pub driver: HeadlessPresentationDriver,
}

pub struct HeadlessShellController {
    tx: mpsc::Sender<ShellMessage>,
    clock: Arc<SyntheticClock>,
    driver: HeadlessPresentationDriver,
    telemetry: Arc<SharedTelemetry>,
    comp_tx: CompSender,
    wakers: Arc<Mutex<Vec<Weak<HeadlessLoopWaker>>>>,
    stepped: Option<Arc<SteppedLoopHost>>,
    a11y: HeadlessAccessibilityHandle,
    ime_state: Arc<Mutex<HeadlessImeState>>,
    cursor: Arc<Mutex<CursorIcon>>,
}

impl HeadlessShellController {
    pub fn step_idle(&self) -> bool {
        self.driver.mode() == PresentationMode::Auto && self.advance_to_next_deadline()
    }

    pub fn advance_to_next_deadline(&self) -> bool {
        let Some(deadline) = self.stepped.as_ref().and_then(|stepped| stepped.settle()) else { return false };
        self.clock.advance_to(deadline);
        self.wake_wakers();
        true
    }

    pub fn clock(&self) -> &Arc<SyntheticClock> {
        &self.clock
    }

    pub fn presentation(&self) -> &HeadlessPresentationDriver {
        &self.driver
    }

    pub fn accessibility(&self) -> &HeadlessAccessibilityHandle {
        &self.a11y
    }

    pub fn ime_state(&self) -> HeadlessImeState {
        self.ime_state.lock().unwrap().clone()
    }

    pub fn cursor(&self) -> CursorIcon {
        *self.cursor.lock().unwrap()
    }

    pub fn set_modifiers(&self, modifiers: HeadlessKeyModifiers) -> u64 {
        self.inject(HeadlessEvent::Modifiers(modifiers))
    }

    pub fn inject(&self, event: HeadlessEvent) -> u64 {
        let timestamp_ns = self.clock.now_ns();
        let _ = self.tx.send(ShellMessage::Event {
            event,
            timestamp_ns,
        });
        timestamp_ns
    }

    pub fn sync_shell(&self) {
        let (tx, rx) = mpsc::channel();
        let _ = self.tx.send(ShellMessage::Sync(tx));
        let _ = rx.recv_timeout(Duration::from_secs(5));
    }

    pub fn wake_wakers(&self) {
        for waker in self.wakers.lock().unwrap().iter().filter_map(Weak::upgrade) {
            waker.wake();
        }
        if let Some(stepped) = &self.stepped {
            stepped.wake_all();
        }
    }

    pub fn tick_vblank(&self) -> u64 {
        self.complete_vblank(self.driver.tick_vblank())
    }

    pub fn tick_vblank_at(&self, target_ns: u64) -> u64 {
        self.complete_vblank(self.driver.tick_vblank_at(target_ns))
    }

    fn complete_vblank(&self, completion: PresentationCompletion) -> u64 {
        let presented_ns = completion.presented_ns;
        apply_completion(&self.telemetry, &self.comp_tx, completion);
        self.wake_wakers();
        presented_ns
    }
}

pub struct HeadlessRuntimePlatform {
    window: HeadlessWindowConfig,
    clock: Arc<SyntheticClock>,
    driver: HeadlessPresentationDriver,
    wakers: Arc<Mutex<Vec<Weak<HeadlessLoopWaker>>>>,
    stepped: Option<Arc<SteppedLoopHost>>,
    a11y: HeadlessAccessibilityHandle,
    ime_state: Arc<Mutex<HeadlessImeState>>,
    cursor: Arc<Mutex<CursorIcon>>,
    services: crate::HeadlessServices,
    controller_tx: Mutex<Option<mpsc::Sender<HeadlessShellController>>>,
}

impl HeadlessRuntimePlatform {
    pub fn new(
        window: HeadlessWindowConfig,
    ) -> (Box<Self>, mpsc::Receiver<HeadlessShellController>) {
        let clock = Arc::new(SyntheticClock::new(
            window.initial_time_ns,
            window.refresh_hz,
        ));
        let driver = HeadlessPresentationDriver::new(
            clock.clone(),
            window.presentation_mode,
            window.surface_format,
        );
        let wakers = Arc::new(Mutex::new(Vec::new()));
        let stepped = window.stepped.then(|| Arc::new(SteppedLoopHost::new(clock.clone()).expect("start the stepped loop thread")));
        let a11y = HeadlessAccessibilityHandle::default();
        let ime_state = Arc::new(Mutex::new(HeadlessImeState::default()));
        let cursor = Arc::new(Mutex::new(CursorIcon::Default));
        let (controller_tx, controller_rx) = mpsc::channel();
        (
            Box::new(Self {
                window,
                clock,
                driver,
                wakers,
                stepped,
                a11y,
                ime_state,
                cursor,
                services: crate::HeadlessServices::default(),
                controller_tx: Mutex::new(Some(controller_tx)),
            }),
            controller_rx,
        )
    }

    pub fn services(&self) -> crate::HeadlessServices { self.services.clone() }
}

impl RuntimePlatform<HeadlessEmbeddedHost> for HeadlessRuntimePlatform {
    fn loop_host(&self) -> Arc<dyn LoopHost> {
        if let Some(stepped) = &self.stepped {
            return stepped.clone();
        }
        let (clock, driver, wakers) = (self.clock.clone(), self.driver.clone(), self.wakers.clone());
        Arc::new(ThreadLoopHost::new(self.clock.clone(), Arc::new(move || {
            let waker = Arc::new(HeadlessLoopWaker::new(clock.clone(), driver.clone()));
            let mut wakers = wakers.lock().unwrap();
            wakers.retain(|waker| waker.strong_count() > 0);
            wakers.push(Arc::downgrade(&waker));
            Ok(waker as Arc<dyn LoopWaker>)
        })))
    }

    fn accessibility_factory(&self) -> AccessibilityFactory {
        let handle = self.a11y.clone();
        Box::new(
            move |initial: TreeUpdate,
                  on_action: Box<dyn Fn(ActionRequest) + Send + Sync>,
                  _on_activate: Box<dyn Fn() + Send + Sync>| {
                Box::new(AccessibilityAdapter(handle.bind(initial, on_action)))
            },
        )
    }

    fn spawn_shell(
        self: Box<Self>,
        _config: ShellLaunchConfig,
        shared: Arc<RuntimeCore>,
        comp_tx: CompSender,
        ui_tx: ShellUiSender,
    ) -> Result<SpawnedShell<HeadlessEmbeddedHost>, String> {
        let (tx, rx) = mpsc::channel::<ShellMessage>();
        let (content_bind_tx, content_bind_rx) = mpsc::channel::<Arc<dyn ContentEventSink>>();
        let compositor: Box<dyn CompositorPlatform> = Box::new(HeadlessCompositorAdapter {
            driver: self.driver.clone(),
            telemetry: shared.telemetry.clone(),
            comp_tx: comp_tx.clone(),
            composed_chrome: self.window.composed_chrome,
        });
        let shell_handle: Arc<dyn ShellHandle> = Arc::new(HeadlessShellHandle { tx: tx.clone() });

        let controller = HeadlessShellController {
            tx,
            clock: self.clock.clone(),
            driver: self.driver.clone(),
            telemetry: shared.telemetry.clone(),
            comp_tx: comp_tx.clone(),
            wakers: self.wakers.clone(),
            stepped: self.stepped.clone(),
            a11y: self.a11y.clone(),
            ime_state: self.ime_state.clone(),
            cursor: self.cursor.clone(),
        };
        if let Some(sender) = self.controller_tx.lock().unwrap().take() {
            let _ = sender.send(controller);
        }

        let initial_scale = self.window.clamped_scale();
        let form_factor = self.window.form_factor;
        let embedded = HeadlessEmbeddedHost {
            driver: self.driver.clone(),
        };
        let window_config = self.window;
        let clock = self.clock;
        let driver = self.driver;
        let ime_state = self.ime_state;
        let cursor = self.cursor;

        let thread = std::thread::Builder::new()
            .name("ctk-headless-shell".into())
            .spawn(move || {
                run_headless_shell(
                    window_config,
                    clock,
                    driver,
                    shared,
                    comp_tx,
                    ui_tx,
                    ime_state,
                    cursor,
                    content_bind_rx,
                    rx,
                );
            })
            .map_err(|e| e.to_string())?;

        Ok((
            ShellReady {
                embedded,
                compositor,
                shell: shell_handle,
                services: Arc::new(self.services),
                initial_scale,
                form_factor,
            },
            content_bind_tx,
            Box::new(thread),
        ))
    }
}

struct ShellBridge {
    window: HeadlessWindowState,
    router: InputRouter,
    clock: Arc<SyntheticClock>,
    driver: HeadlessPresentationDriver,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
    content_sink: Option<Arc<dyn ContentEventSink>>,
    pending_close_request: bool,
    ime_state: Arc<Mutex<HeadlessImeState>>,
    cursor: Arc<Mutex<CursorIcon>>,
    cursors: ctk::CursorDecision,
    cursor_device: ctk::CursorDevice,
    modifiers: WidgetKeyModifiers,
    next_press_serial: u32,
    next_press_gen: u64,
    active_grants: HashMap<u64, (u64, u32, bool)>,
    pen_device: Arc<content_input::InputDevice>,
    pen_normalizer: content_input::ContactNormalizer,
}

impl ShellBridge {
    #[allow(clippy::too_many_arguments)]
    fn pen_batch(&mut self, phase: PenPhase, position: [f32; 2], pressure: f32, tilt: [f32; 2], twist: f32, distance: f32, tool: PenTool, now: u64) -> Option<content_input::ContentBatch> {
        let sample = content_input::Sample { position, pressure, tilt, twist, distance, time_ns: now, phase, estimate: None };
        let meta = content_input::BatchMeta::new(Arc::clone(&self.pen_device), self.pen_device.id, to_pen_tool(tool), content_input::SampleFlags::NONE, now);
        self.pen_normalizer.normalize_real_one(meta, sample)
    }

    fn issue_grant(&mut self, contact_id: u64) -> PressGrant {
        self.next_press_serial = self.next_press_serial.wrapping_add(1).max(1);
        self.next_press_gen = self.next_press_gen.wrapping_add(1).max(1);
        let serial = self.next_press_serial;
        let press_gen = self.next_press_gen;
        self.active_grants.insert(press_gen, (contact_id, serial, false));
        PressGrant::from_native_boundary(PressAuthority::new(contact_id, press_gen).with_native_serial(0, serial))
    }

    fn consume_grant(&mut self, grant: PressGrant) -> Option<u32> {
        let PressAuthority { contact_id, press_gen, native_serial: Some(NativeSerial { serial, .. }) } = grant.into_authority()
        else {
            return None;
        };
        let (stored_contact, stored_serial, consumed) = self.active_grants.get_mut(&press_gen)?;
        if *consumed || *stored_contact != contact_id || *stored_serial != serial {
            return None;
        }
        *consumed = true;
        Some(serial)
    }

    fn clear_contact_grants(&mut self, contact_id: u64) {
        self.active_grants.retain(|_, (cid, _, _)| *cid != contact_id);
    }

    fn menu_position(&self, pos: [f32; 2], captured: Option<PopupSurface>) -> Option<(PopupSurface, [f32; 2])> {
        let menu = self.window.popup(PopupSlot::Menu)?;
        let surface = PopupSurface { slot: PopupSlot::Menu, generation: self.router.popup_generation(PopupSlot::Menu)? };
        let rect = ctk_scene::Rect::new(menu.origin[0], menu.origin[1], menu.logical_size[0] as f32, menu.logical_size[1] as f32);
        if captured.map_or_else(|| rect.contains(pos), |owner| owner == surface) {
            Some((surface, [pos[0] - rect.x, pos[1] - rect.y]))
        } else { None }
    }

    fn route_input(&mut self, input: RouterInput) {
        let mut dismiss = None;
        let sink = self.content_sink.as_ref();
        self.router.handle(input, |action| {
            if let Some(surface) = dispatch_content_action(sink, action) {
                dismiss = Some(surface);
            }
        });
        if let Some(surface) = dismiss {
            self.close_popup_if_generation(
                surface.slot,
                Some(surface.generation),
                false,
            );
        }
    }

    fn publish_layout(&self, advance: bool) {
        let previous = self.shared.shell.layout.load();
        let geometry_epoch = if advance { previous.geometry_epoch.wrapping_add(1).max(1) } else { previous.geometry_epoch };
        self.shared.shell.layout.store(Arc::new(ShellLayout {
            geometry_epoch,
            size: ctk_runtime::state::SurfaceSize::Logical(self.window.logical_size),
            scale: self.window.scale,
            refresh_hz: self.clock.refresh_hz(),
            maximized: self.window.maximized,
            fullscreen: self.window.fullscreen(),
            tiled: TiledEdges::default(),
            conventions: ctk::WindowConventions::default(),
            capabilities: WindowCapabilities::default(),
            double_click: ctk::DoubleClickPolicy::default(),
            activated: self.window.activated,
            configured: self.window.configured,
            insets: self.window.insets,
            rotation: self.window.rotation,
            buffer_transform: Default::default(),
            screen: None,
        }));
    }

    fn send_configure(&mut self, serial: u32, resizing: bool, focus_changed: bool, input_ns: u64) {
        self.publish_layout(true);
        let configure = ctk_runtime::state::SurfaceConfigure::from_layout(&self.shared.shell.layout.load(), serial, resizing, input_ns);
        self.shared.canvas_geometry.request_geometry(configure.generation, configure.physical_extent());
        if focus_changed {
            self.ui_tx
                .send(ShellUiMsg::WindowFocus(self.window.activated));
        }
        self.shared
            .telemetry
            .newest_ui_input_ns
            .store(input_ns, Ordering::Release);
        let _ = self.comp_tx.send(CompMsg::Configure(configure));
        self.ui_tx.send(ShellUiMsg::Viewport(configure));
        if let Some(sink) = &self.content_sink {
            sink.on_content_event(RoutedContentEvent::ContentGeometry { layout: self.shared.shell.layout.load_full() });
        }
    }

    fn request_close(&mut self) {
        if let Some(sink) = &self.content_sink {
            sink.on_content_event(RoutedContentEvent::RequestClose);
        } else {
            self.pending_close_request = true;
        }
    }

    fn close_window(&mut self) {
        self.close_all_popups(false);
        self.window.closed = true;
        self.shared.telemetry.closed.close();
    }

    fn close_popup(&mut self, slot: PopupSlot, notify_ui: bool) {
        self.close_popup_if_generation(slot, None, notify_ui);
    }

    fn close_popup_if_generation(
        &mut self,
        slot: PopupSlot,
        expected_generation: Option<u64>,
        notify_ui: bool,
    ) {
        if let Some(expected) = expected_generation
            && self.window.popup(slot).is_none_or(|p| p.generation != expected)
        {
            return;
        }
        let removed = self.window.close_popup(slot);
        self.router.set_popup_generation(slot, None);
        if let Some(active) = removed {
            let _ = self.comp_tx.send(CompMsg::PopupClose {
                slot,
                generation: active.generation,
            });
            if notify_ui {
                self.ui_tx.send(ShellUiMsg::PopupDismissed {
                    slot,
                    generation: active.generation,
                });
            }
        }
    }

    fn close_all_popups(&mut self, notify_ui: bool) {
        for (slot, active) in self.window.close_all_popups() {
            self.router.set_popup_generation(slot, None);
            let _ = self.comp_tx.send(CompMsg::PopupClose {
                slot,
                generation: active.generation,
            });
            if notify_ui {
                self.ui_tx.send(ShellUiMsg::PopupDismissed {
                    slot,
                    generation: active.generation,
                });
            }
        }
    }

    fn handle_cmd(&mut self, cmd: ShellCmd) {
        match cmd {
            ShellCmd::Minimize | ShellCmd::ShowWindowMenu(_) | ShellCmd::SetTitle(_) | ShellCmd::SetUnsavedWork(_) => {}
            ShellCmd::StartMove(grant) => {
                let _ = self.consume_grant(grant);
            }
            ShellCmd::SetCursor(decision) => {
                self.cursors = decision;
                self.apply_cursor();
            }
            ShellCmd::Maximize => {
                let serial = self.window.maximize();
                let now = self.clock.now_ns();
                self.send_configure(serial, false, false, now);
            }
            ShellCmd::Unmaximize => {
                let serial = self.window.unmaximize();
                let now = self.clock.now_ns();
                self.send_configure(serial, false, false, now);
            }
            ShellCmd::ToggleMaximize => {
                let serial = if self.window.maximized {
                    self.window.unmaximize()
                } else {
                    self.window.maximize()
                };
                let now = self.clock.now_ns();
                self.send_configure(serial, false, false, now);
            }
            ShellCmd::SetFullscreen(fullscreen) => {
                let serial = self.window.set_fullscreen(fullscreen);
                self.send_configure(serial, false, false, self.clock.now_ns());
            }
            ShellCmd::SetLogicalSize(size) => {
                let focus_changed = self.window.apply_configure(
                    size,
                    self.window.scale,
                    self.window.maximized,
                    self.window.activated,
                );
                let now = self.clock.now_ns();
                self.send_configure(0, false, focus_changed, now);
            }
            ShellCmd::OpenPopup(spec) => {
                let slot = spec.slot;
                let (closed, serial, size) = self.window.open_popup(
                    slot,
                    spec.generation,
                    spec.placed_origin.unwrap_or([spec.anchor_rect.x, spec.anchor_rect.max_y()]),
                    spec.logical_size,
                    spec.opened_input_ns,
                );
                for (closed_slot, generation) in closed {
                    self.router.set_popup_generation(closed_slot, None);
                    let _ = self.comp_tx.send(CompMsg::PopupClose {
                        slot: closed_slot,
                        generation,
                    });
                }
                self.router
                    .set_popup_generation(spec.slot, spec.input_generation());
                let _ = self.comp_tx.send(CompMsg::PopupConfigure {
                    slot: spec.slot,
                    generation: spec.generation,
                    serial,
                    ack: Box::new(HeadlessPopupAckAdapter {
                        slot,
                        driver: self.driver.clone(),
                    }),
                    logical_size: size,
                    scale: self.window.scale,
                    opened_input_ns: spec.opened_input_ns,
                });
            }
            ShellCmd::ClosePopup { slot, generation } => {
                self.close_popup_if_generation(slot, Some(generation), false);
            }
            ShellCmd::SetImeState(ime) => {
                let state = to_headless_ime_state(&ime);
                self.window.ime_state = state.clone();
                *self.ime_state.lock().unwrap() = state;
            }
            ShellCmd::RequestClose => {
                self.request_close();
            }
            ShellCmd::BackUnhandled | ShellCmd::SetBackNavigable(_) => {}
            ShellCmd::CloseWindow => {
                self.close_window();
            }
        }
    }

    fn apply_cursor(&mut self) {
        let icon = self.cursors.for_device(self.cursor_device);
        self.window.cursor = icon;
        *self.cursor.lock().unwrap() = icon;
        *self.shared.telemetry.current_cursor.lock().unwrap() = icon;
    }

    fn handle_event(&mut self, event: HeadlessEvent, time: InputTimestamp) {
        let scale = self.window.scale as f32;
        let now = time.event_ns;
        let device = match event {
            HeadlessEvent::PointerMove { .. } | HeadlessEvent::PointerButton { .. } => Some(ctk::CursorDevice::Pointer),
            HeadlessEvent::Pen { .. } => Some(ctk::CursorDevice::Pen(self.pen_device.id)),
            _ => None,
        };
        if let Some(device) = device.filter(|device| *device != self.cursor_device) {
            self.cursor_device = device;
            self.apply_cursor();
        }
        match event {
            HeadlessEvent::PointerMove { position_logical } => {
                self.route_input(RouterInput::PointerMove {
                    buttons: None,
                    position_logical,
                    scale,
                    modifiers: self.modifiers,
                    time,
                });
            }
            HeadlessEvent::PointerButton { button, pressed } => {
                if pressed
                    && button == HeadlessMouseButton::Secondary
                    && self.router.pointer_surface().is_none()
                {
                    let mut dismiss = None;
                    let sink = self.content_sink.as_ref();
                    if self.router.try_secondary_click(
                        PointerSource::Mouse { button: CtkMouseButton::Secondary },
                        None,
                        self.modifiers,
                        now,
                        |action| {
                            if let Some(surface) = dispatch_content_action(sink, action) {
                                dismiss = Some(surface);
                            }
                        },
                    ) {
                        if let Some(surface) = dismiss {
                            self.close_popup_if_generation(
                                surface.slot,
                                Some(surface.generation),
                                false,
                            );
                        }
                        return;
                    }
                }
                let press_grant = if pressed && button == HeadlessMouseButton::Primary {
                    Some(self.issue_grant(1))
                } else {
                    if !pressed && button == HeadlessMouseButton::Primary {
                        self.clear_contact_grants(1);
                    }
                    None
                };
                self.route_input(RouterInput::PointerButton {
                    button: to_ctk_button(button),
                    pressed,
                    scale,
                    modifiers: self.modifiers,
                    press_grant,
                    time,
                });
            }
            HeadlessEvent::PointerLeave => {
                self.route_input(RouterInput::PointerLeave { scale: self.window.scale as f32, time_ns: now });
            }
            HeadlessEvent::Drop(input) => self.route_input(RouterInput::Drop(input)),
            HeadlessEvent::PopupPointerMove {
                slot,
                position_logical,
            } => {
                if let Some(active) = self.window.popup(slot) {
                    self.route_input(RouterInput::PopupPointerMotion {
                        slot,
                        generation: active.generation,
                        position_logical,
                    });
                }
            }
            HeadlessEvent::PopupPointerClick {
                slot,
                position_logical,
            } => {
                if let Some(active) = self.window.popup(slot) {
                    self.route_input(RouterInput::PopupPointerClick {
                        slot,
                        generation: active.generation,
                        source: PointerSource::Mouse {
                            button: CtkMouseButton::Primary,
                        },
                        position_logical,
                        time_ns: now,
                    });
                }
            }
            HeadlessEvent::PopupPen {
                slot,
                phase,
                position_logical,
            } => {
                let popup_surface = self.window.popup(slot).map(|active| PopupSurface {
                    slot,
                    generation: active.generation,
                });
                let mut dismiss = None;
                let Some(batch) = self.pen_batch(to_pen_phase(phase), [position_logical[0] * scale, position_logical[1] * scale], 0.5, [0.; 2], 0., 0., PenTool::Pen, now) else { return };
                let sink = self.content_sink.as_ref();
                let contact = ContactInput { surface: popup_surface, batch, scale, modifiers: self.modifiers, press_grant: None };
                self.router.handle(RouterInput::Contact(contact), |action| {
                    if let Some(surface) = dispatch_content_action(sink, action) {
                        dismiss = Some(surface);
                    }
                });
                if let Some(surface) = dismiss {
                    self.close_popup_if_generation(
                        surface.slot,
                        Some(surface.generation),
                        false,
                    );
                }
            }
            HeadlessEvent::PopupConfigure { slot, logical_size } => {
                let serial = self.window.next_serial();
                let info = self.window.popup_mut(slot).as_mut().map(|active| {
                    active.logical_size = [logical_size[0].max(1), logical_size[1].max(1)];
                    (active.generation, active.logical_size, active.opened_input_ns)
                });
                if let Some((generation, sz, opened_input_ns)) = info {
                    let _ = self.comp_tx.send(CompMsg::PopupConfigure {
                        slot,
                        generation,
                        serial,
                        ack: Box::new(HeadlessPopupAckAdapter {
                            slot,
                            driver: self.driver.clone(),
                        }),
                        logical_size: sz,
                        scale: self.window.scale,
                        opened_input_ns,
                    });
                }
            }
            HeadlessEvent::PopupDismiss { slot } => {
                self.close_popup(slot, true);
            }
            HeadlessEvent::Touch {
                slot,
                phase,
                position_logical,
            } => {
                let p = to_pointer_phase(phase);
                let captured = self.router.touch_popup(slot);
                let popup = if p == PointerPhase::Down || captured.is_some() { self.menu_position(position_logical, captured) } else { None };
                let (surface, pos) = popup.map_or((None, position_logical), |(ps, local)| (Some(ps), local));
                let contact_id = (1u64 << 62) | (slot as u32 as u64);
                let press_grant = if p == PointerPhase::Down && surface.is_none() {
                    Some(self.issue_grant(contact_id))
                } else {
                    if matches!(p, PointerPhase::Up | PointerPhase::Cancel) {
                        self.clear_contact_grants(contact_id);
                    }
                    None
                };
                self.route_input(RouterInput::Touch { scale, contacts: vec![TouchInput { slot, surface, phase: p, position_logical: Some(pos), press_grant, time }] });
            }
            HeadlessEvent::Pen {
                phase,
                position_logical,
                pressure,
                tilt_radians,
                twist_radians,
                distance,
                tool,
            } => {
                let pen_phase = to_pen_phase(phase);
                let contact_id = (1u64 << 63) | self.pen_device.id;
                let press_grant = if pen_phase == PenPhase::Down {
                    Some(self.issue_grant(contact_id))
                } else {
                    if matches!(pen_phase, PenPhase::Up | PenPhase::Cancel) {
                        self.clear_contact_grants(contact_id);
                    }
                    None
                };
                let mut dismiss = None;
                let Some(batch) = self.pen_batch(pen_phase, [position_logical[0] * scale, position_logical[1] * scale], pressure, tilt_radians, twist_radians, distance, tool, now) else { return };
                let sink = self.content_sink.as_ref();
                let contact = ContactInput { surface: None, batch, scale, modifiers: self.modifiers, press_grant };
                self.router.handle(RouterInput::Contact(contact), |action| {
                    if let Some(surface) = dispatch_content_action(sink, action) {
                        dismiss = Some(surface);
                    }
                });
                if let Some(surface) = dismiss {
                    self.close_popup_if_generation(
                        surface.slot,
                        Some(surface.generation),
                        false,
                    );
                }
            }
            HeadlessEvent::Contact(batch) => {
                self.route_input(RouterInput::Contact(ContactInput { surface: None, batch: *batch, scale, modifiers: self.modifiers, press_grant: None }));
            }
            HeadlessEvent::Delayed { by_ns, event } => {
                self.handle_event(*event, InputTimestamp::new(now.saturating_sub(by_ns), time.receipt_ns));
            }
            HeadlessEvent::PenLeave => {
                let sink = self.content_sink.as_ref();
                self.router.handle(RouterInput::ContactLeave { contact: self.pen_device.id, time_ns: now }, |action| {
                    let _ = dispatch_content_action(sink, action);
                });
            }
            HeadlessEvent::Scroll {
                position_logical,
                delta_logical,
            } => {
                let (surface, pos) = self.menu_position(position_logical, None)
                    .map_or((None, position_logical), |(ps, local)| (Some(ps), local));
                self.route_input(RouterInput::Scroll {
                    surface, position_logical: Some(pos), scale,
                    motion: ScrollMotion::pixels(ScrollSource::Wheel, delta_logical),
                    modifiers: self.modifiers,
                    time_ns: now,
                });
            }
            HeadlessEvent::Pinch {
                phase,
                origin_logical,
                delta_logical,
                scale: gesture_scale,
                rotation,
            } => {
                self.route_input(RouterInput::Pinch {
                    phase: to_gesture_phase(phase),
                    origin_logical: Some(origin_logical),
                    delta_logical,
                    scale_factor: scale,
                    gesture_scale: Some(gesture_scale),
                    rotation_radians: rotation,
                });
            }
            HeadlessEvent::Key { key } => {
                let key = to_widget_key(key);
                let end = ctk::KeyEvent::End(ctk::KeyEnd::Released(key.keysym));
                for key in [key.into(), end] { self.route_input(RouterInput::Key { key, time_ns: now }); }
            }
            HeadlessEvent::Modifiers(modifiers) => {
                self.modifiers = to_widget_modifiers(modifiers);
            }
            HeadlessEvent::Ime { ime } => {
                self.route_input(RouterInput::Ime {
                    ime: to_widget_ime(ime),
                    time_ns: now,
                });
            }
            HeadlessEvent::WindowConfigure {
                logical_size,
                scale,
                resizing,
                maximized,
                activated,
            } => {
                let focus_changed =
                    self.window
                        .apply_configure(logical_size, scale, maximized, activated);
                let serial = self.window.next_serial();
                self.send_configure(serial, resizing, focus_changed, now);
            }
            HeadlessEvent::WindowFocus(focused) => {
                if self.window.activated != focused {
                    self.window.activated = focused;
                    self.publish_layout(false);
                    self.ui_tx.send(ShellUiMsg::WindowFocus(focused));
                }
            }
            HeadlessEvent::Insets { insets, rotation } => {
                self.window.insets = insets;
                self.window.rotation = rotation;
                let serial = self.window.next_serial();
                self.send_configure(serial, false, false, now);
            }
            HeadlessEvent::Platform(event) => event.publish(&self.shared, &self.comp_tx, &self.ui_tx),
            HeadlessEvent::CloseWindow => {
                self.request_close();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_headless_shell(
    config: HeadlessWindowConfig,
    clock: Arc<SyntheticClock>,
    driver: HeadlessPresentationDriver,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
    ime_state: Arc<Mutex<HeadlessImeState>>,
    cursor: Arc<Mutex<CursorIcon>>,
    content_bind_rx: mpsc::Receiver<Arc<dyn ContentEventSink>>,
    rx: mpsc::Receiver<ShellMessage>,
) {
    let pen_device = Arc::new(content_input::InputDevice {
        identity: content_input::DeviceIdentity { name: "Headless Pen".into(), ..Default::default() },
        ..content_input::InputDevice::pen(2, content_input::Axes(content_input::Axes::PRESSURE.0 | content_input::Axes::TILT.0),
            content_input::DeviceFeatures::HOVER, 1)
    });
    let Ok(sink) = content_bind_rx.recv() else {
        return;
    };
    let router = InputRouter::new(shared.clone(), comp_tx.clone(), ui_tx.clone());
    let mut bridge = ShellBridge {
        window: HeadlessWindowState::new(&config),
        router,
        clock,
        driver,
        shared,
        comp_tx,
        ui_tx,
        content_sink: Some(sink),
        pending_close_request: false,
        ime_state,
        cursor,
        cursors: ctk::CursorDecision::uniform(CursorIcon::Default),
        cursor_device: ctk::CursorDevice::Pointer,
        modifiers: WidgetKeyModifiers::default(),
        next_press_serial: 0,
        next_press_gen: 0,
        active_grants: HashMap::new(),
        pen_device,
        pen_normalizer: content_input::ContactNormalizer::new(),
    };

    let focus_changed = bridge.window.apply_configure(
        bridge.window.logical_size,
        bridge.window.scale,
        false,
        true,
    );
    let serial = bridge.window.next_serial();
    let initial_now = bridge.clock.now_ns();
    bridge.send_configure(serial, false, focus_changed, initial_now);

    while !bridge.window.closed {
        match rx.recv() {
            Ok(ShellMessage::Cmd(cmd)) => bridge.handle_cmd(cmd),
            Ok(ShellMessage::Event {
                event,
                timestamp_ns,
            }) => bridge.handle_event(event, InputTimestamp::same(timestamp_ns)),
            Ok(ShellMessage::Sync(reply)) => {
                let _ = reply.send(());
            }
            Ok(ShellMessage::Stop) | Err(_) => break,
        }
    }
    bridge.close_all_popups(false);
}

#[cfg(test)]
mod waker_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_waiting_loop_woken_more_often_than_its_wait_step_still_reaches_its_deadline() {
        let clock = Arc::new(SyntheticClock::new(1_000_000, 60.0));
        let driver = HeadlessPresentationDriver::new(clock.clone(), PresentationMode::Auto, wgpu::TextureFormat::Bgra8Unorm);
        let waker = Arc::new(HeadlessLoopWaker::new(clock.clone(), driver));
        let target = clock.now_ns() + 3_000_000;
        let stop = Arc::new(AtomicBool::new(false));
        let poller = {
            let (waker, stop) = (waker.clone(), stop.clone());
            std::thread::spawn(move || while !stop.load(Ordering::Acquire) {
                waker.wake();
                std::thread::sleep(Duration::from_micros(300));
            })
        };
        let started = std::time::Instant::now();
        while clock.now_ns() < target && started.elapsed() < Duration::from_secs(2) {
            waker.wait_until(Some(target));
        }
        stop.store(true, Ordering::Release);
        poller.join().unwrap();
        assert!(clock.now_ns() >= target, "steady wakes must not starve synthetic time: {} of {target}", clock.now_ns());
    }
}
