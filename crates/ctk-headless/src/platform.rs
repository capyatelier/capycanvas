use crate::{
    HeadlessAccessibility, HeadlessAccessibilityHandle, HeadlessEvent, HeadlessPresentationDriver,
    HeadlessWindowConfig, HeadlessWindowState, ImeEvent as HeadlessImeEvent,
    ImeState as HeadlessImeState, InputPhase, KeyEvent, KeyModifiers as HeadlessKeyModifiers,
    MouseButton as HeadlessMouseButton, OffscreenFrameSnapshot, PenPhase as HeadlessPenPhase,
    PenTool, PinchPhase, PopupSlot as HeadlessPopupSlot, PresentationCompletion, PresentationMode,
    SyntheticClock,
};
use accesskit::{ActionRequest, TreeUpdate};
use ctk::{
    ImeCursorState, ImeEvent as WidgetImeEvent, KeyModifiers as WidgetKeyModifiers,
    KeyPress as WidgetKeyPress, MouseButton as CtkMouseButton, PointerPhase, PointerSource,
    PressAuthority, PressGrant, TiledEdges, WindowCapabilities,
};
use ctk_scene::CursorIcon;
use ctk_runtime::platform::{
    AccessibilityFactory, AccessibilityPlatform, CompositorPlatform, LoopWaker, PopupAck,
    RuntimeClock, RuntimePlatform, ShellHandle, ShellLaunchConfig, ShellReady,
};
use ctk_runtime::router::{
    ContentEventSink, InputRouter, InputTimestamp, PenContactPhase, PenDeviceDescriptor,
    PenSample, PenToolKind, RoutedContentEvent, RouterInput, dispatch_content_action,
};
use ctk_runtime::state::{
    CompMsg, CompSender, GesturePhase, PopupFrameSample, PopupSlot as RuntimePopupSlot,
    PopupSurface, RuntimeCore, SharedTelemetry, ShellCmd, ShellLayout, ShellUiMsg, ShellUiSender,
};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

struct RuntimeClockAdapter(Arc<SyntheticClock>, HeadlessPresentationDriver);

impl RuntimeClock for RuntimeClockAdapter {
    fn now_ns(&self) -> u64 {
        self.0.now_ns()
    }

    fn on_wait_timeout(&self, deadline_ns: u64) {
        if self.1.mode() == PresentationMode::Auto {
            self.0.advance_to(deadline_ns);
        }
    }
}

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
                let wait = Duration::from_nanos(step);
                let (mut guard, timeout) = self.cv.wait_timeout(signaled, wait).unwrap();
                let was_signaled = *guard;
                *guard = false;
                if timeout.timed_out()
                    && !was_signaled
                    && self.driver.mode() == PresentationMode::Auto
                {
                    self.clock.advance_to(now.saturating_add(step));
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

fn to_headless_slot(slot: RuntimePopupSlot) -> HeadlessPopupSlot {
    match slot {
        RuntimePopupSlot::Menu => HeadlessPopupSlot::Menu,
        RuntimePopupSlot::Tooltip => HeadlessPopupSlot::Tooltip,
    }
}

fn to_runtime_slot(slot: HeadlessPopupSlot) -> RuntimePopupSlot {
    match slot {
        HeadlessPopupSlot::Menu => RuntimePopupSlot::Menu,
        HeadlessPopupSlot::Tooltip => RuntimePopupSlot::Tooltip,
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

fn to_pen_contact_phase(phase: HeadlessPenPhase) -> PenContactPhase {
    match phase {
        HeadlessPenPhase::Hover => PenContactPhase::Hover,
        HeadlessPenPhase::Down => PenContactPhase::Down,
        HeadlessPenPhase::Move => PenContactPhase::Move,
        HeadlessPenPhase::Up => PenContactPhase::Up,
        HeadlessPenPhase::Cancel => PenContactPhase::Cancel,
    }
}

fn to_pen_tool(tool: PenTool) -> PenToolKind {
    match tool {
        PenTool::Pen => PenToolKind::Pen,
        PenTool::Eraser => PenToolKind::Eraser,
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
                    is_menu: meta.slot == RuntimePopupSlot::Menu,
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
    slot: HeadlessPopupSlot,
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
}

impl CompositorPlatform for HeadlessCompositorAdapter {
    fn offscreen_format(&self) -> Option<wgpu::TextureFormat> {
        Some(self.driver.format())
    }

    fn on_offscreen_present(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: Option<RuntimePopupSlot>,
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
            .record_present(slot.map(to_headless_slot), snapshot)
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
        _slot: RuntimePopupSlot,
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
        self.driver.request_main_feedback(seq);
        true
    }

    fn set_popup_viewport(
        &self,
        slot: RuntimePopupSlot,
        source: (f64, f64, f64, f64),
        dest: (i32, i32),
    ) {
        self.driver
            .set_popup_viewport(to_headless_slot(slot), source, dest);
    }

    fn request_popup_presentation_feedback(&self, slot: RuntimePopupSlot, seq: u64) -> bool {
        self.driver
            .request_popup_feedback(to_headless_slot(slot), seq);
        true
    }

    fn commit_main_only(&self) {}

    fn flush(&self) {}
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
    wakers: Arc<Mutex<Vec<Arc<HeadlessLoopWaker>>>>,
    a11y: HeadlessAccessibilityHandle,
    ime_state: Arc<Mutex<HeadlessImeState>>,
    cursor: Arc<Mutex<CursorIcon>>,
}

impl HeadlessShellController {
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
        for waker in self.wakers.lock().unwrap().iter() {
            waker.wake();
        }
    }

    pub fn tick_vblank(&self) -> u64 {
        let completion = self.driver.tick_vblank();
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
    wakers: Arc<Mutex<Vec<Arc<HeadlessLoopWaker>>>>,
    a11y: HeadlessAccessibilityHandle,
    ime_state: Arc<Mutex<HeadlessImeState>>,
    cursor: Arc<Mutex<CursorIcon>>,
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
                a11y,
                ime_state,
                cursor,
                controller_tx: Mutex::new(Some(controller_tx)),
            }),
            controller_rx,
        )
    }
}

impl RuntimePlatform<HeadlessEmbeddedHost> for HeadlessRuntimePlatform {
    fn clock(&self) -> Arc<dyn RuntimeClock> {
        Arc::new(RuntimeClockAdapter(self.clock.clone(), self.driver.clone()))
    }

    fn create_loop_waker(&self) -> Result<Arc<dyn LoopWaker>, String> {
        let waker = Arc::new(HeadlessLoopWaker::new(
            self.clock.clone(),
            self.driver.clone(),
        ));
        self.wakers.lock().unwrap().push(waker.clone());
        Ok(waker)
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
    ) -> Result<
        (
            ShellReady<HeadlessEmbeddedHost>,
            mpsc::Sender<Arc<dyn ContentEventSink>>,
            JoinHandle<()>,
        ),
        String,
    > {
        let (tx, rx) = mpsc::channel::<ShellMessage>();
        let (content_bind_tx, content_bind_rx) = mpsc::channel::<Arc<dyn ContentEventSink>>();
        let compositor: Box<dyn CompositorPlatform> = Box::new(HeadlessCompositorAdapter {
            driver: self.driver.clone(),
            telemetry: shared.telemetry.clone(),
            comp_tx: comp_tx.clone(),
        });
        let shell_handle: Arc<dyn ShellHandle> = Arc::new(HeadlessShellHandle { tx: tx.clone() });

        let controller = HeadlessShellController {
            tx,
            clock: self.clock.clone(),
            driver: self.driver.clone(),
            telemetry: shared.telemetry.clone(),
            comp_tx: comp_tx.clone(),
            wakers: self.wakers.clone(),
            a11y: self.a11y.clone(),
            ime_state: self.ime_state.clone(),
            cursor: self.cursor.clone(),
        };
        if let Some(sender) = self.controller_tx.lock().unwrap().take() {
            let _ = sender.send(controller);
        }

        let initial_scale = self.window.clamped_scale();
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
                initial_scale,
            },
            content_bind_tx,
            thread,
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
    modifiers: WidgetKeyModifiers,
    next_press_serial: u32,
    next_press_gen: u64,
    active_grants: HashMap<u64, (u64, u32, bool)>,
    pen_sequence: u64,
    pen_device: Arc<PenDeviceDescriptor>,
}

impl ShellBridge {
    fn issue_grant(&mut self, contact_id: u64) -> PressGrant {
        self.next_press_serial = self.next_press_serial.wrapping_add(1).max(1);
        self.next_press_gen = self.next_press_gen.wrapping_add(1).max(1);
        let serial = self.next_press_serial;
        let press_gen = self.next_press_gen;
        self.active_grants.insert(press_gen, (contact_id, serial, false));
        PressGrant::from_native_boundary(PressAuthority::Headless {
            contact_id,
            press_gen,
            serial,
        })
    }

    fn consume_grant(&mut self, grant: PressGrant) -> Option<u32> {
        let PressAuthority::Headless {
            contact_id,
            press_gen,
            serial,
        } = grant.into_authority()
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
        let menu = self.window.popup(HeadlessPopupSlot::Menu)?;
        let surface = PopupSurface { slot: RuntimePopupSlot::Menu, generation: menu.generation };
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
                to_headless_slot(surface.slot),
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
            logical_size: self.window.logical_size,
            scale: self.window.scale,
            refresh_hz: self.clock.refresh_hz(),
            maximized: self.window.maximized,
            fullscreen: self.window.fullscreen(),
            tiled: TiledEdges::default(),
            capabilities: WindowCapabilities::default(),
            activated: self.window.activated,
            configured: self.window.configured,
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
        self.shared.telemetry.closed.store(true, Ordering::Release);
    }

    fn set_popup_mapped_flag(&self, slot: HeadlessPopupSlot, mapped: bool) {
        match slot {
            HeadlessPopupSlot::Menu => self
                .shared
                .telemetry
                .menu_popup_mapped
                .store(mapped, Ordering::Release),
            HeadlessPopupSlot::Tooltip => self
                .shared
                .telemetry
                .tooltip_popup_mapped
                .store(mapped, Ordering::Release),
        }
    }

    fn close_popup(&mut self, slot: HeadlessPopupSlot, notify_ui: bool) {
        self.close_popup_if_generation(slot, None, notify_ui);
    }

    fn close_popup_if_generation(
        &mut self,
        slot: HeadlessPopupSlot,
        expected_generation: Option<u64>,
        notify_ui: bool,
    ) {
        if let Some(expected) = expected_generation
            && self.window.popup(slot).is_none_or(|p| p.generation != expected)
        {
            return;
        }
        let removed = self.window.close_popup(slot);
        let rt_slot = to_runtime_slot(slot);
        self.set_popup_mapped_flag(slot, false);
        self.router.set_popup_generation(rt_slot, None);
        if let Some(active) = removed {
            let _ = self.comp_tx.send(CompMsg::PopupClose {
                slot: rt_slot,
                generation: active.generation,
            });
            if notify_ui {
                self.ui_tx.send(ShellUiMsg::PopupDismissed {
                    slot: rt_slot,
                    generation: active.generation,
                });
            }
        }
    }

    fn close_all_popups(&mut self, notify_ui: bool) {
        for (slot, active) in self.window.close_all_popups() {
            let rt_slot = to_runtime_slot(slot);
            self.set_popup_mapped_flag(slot, false);
            self.router.set_popup_generation(rt_slot, None);
            let _ = self.comp_tx.send(CompMsg::PopupClose {
                slot: rt_slot,
                generation: active.generation,
            });
            if notify_ui {
                self.ui_tx.send(ShellUiMsg::PopupDismissed {
                    slot: rt_slot,
                    generation: active.generation,
                });
            }
        }
    }

    fn handle_cmd(&mut self, cmd: ShellCmd) {
        match cmd {
            ShellCmd::Minimize | ShellCmd::ShowWindowMenu(_) | ShellCmd::SetTitle(_) => {}
            ShellCmd::StartMove(grant) => {
                let _ = self.consume_grant(grant);
            }
            ShellCmd::SetCursor(icon) => {
                self.window.cursor = icon;
                *self.cursor.lock().unwrap() = icon;
                *self.shared.telemetry.current_cursor.lock().unwrap() = icon;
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
                let slot = to_headless_slot(spec.slot);
                let (closed, serial, size) = self.window.open_popup(
                    slot,
                    spec.generation,
                    spec.placed_origin.unwrap_or([spec.anchor_rect.x, spec.anchor_rect.max_y()]),
                    spec.logical_size,
                    spec.opened_input_ns,
                );
                for (closed_slot, generation) in closed {
                    let rt_slot = to_runtime_slot(closed_slot);
                    self.set_popup_mapped_flag(closed_slot, false);
                    self.router.set_popup_generation(rt_slot, None);
                    let _ = self.comp_tx.send(CompMsg::PopupClose {
                        slot: rt_slot,
                        generation,
                    });
                }
                self.router
                    .set_popup_generation(spec.slot, Some(spec.generation));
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
                self.close_popup_if_generation(to_headless_slot(slot), Some(generation), false);
            }
            ShellCmd::SetImeState(ime) => {
                let state = to_headless_ime_state(&ime);
                self.window.ime_state = state.clone();
                *self.ime_state.lock().unwrap() = state;
            }
            ShellCmd::RequestClose => {
                self.request_close();
            }
            ShellCmd::CloseWindow => {
                self.close_window();
            }
        }
    }

    fn handle_event(&mut self, event: HeadlessEvent, now: u64) {
        let scale = self.window.scale as f32;
        let time = InputTimestamp::same(now);
        match event {
            HeadlessEvent::PointerMove { position_logical } => {
                self.route_input(RouterInput::PointerMove {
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
                                to_headless_slot(surface.slot),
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
                self.route_input(RouterInput::PointerLeave { time_ns: now });
            }
            HeadlessEvent::PopupPointerMove {
                slot,
                position_logical,
            } => {
                if let Some(active) = self.window.popup(slot) {
                    self.route_input(RouterInput::PopupPointerMotion {
                        slot: to_runtime_slot(slot),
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
                        slot: to_runtime_slot(slot),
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
                let pen_phase = to_pen_contact_phase(phase);
                let popup_surface = self.window.popup(slot).map(|active| PopupSurface {
                    slot: to_runtime_slot(slot),
                    generation: active.generation,
                });
                let mut dismiss = None;
                let sink = self.content_sink.as_ref();
                let _ = self.router.route_pen(
                    self.pen_device.device_id,
                    popup_surface,
                    pen_phase,
                    position_logical,
                    self.modifiers,
                    None,
                    now,
                    |action| {
                        if let Some(surface) = dispatch_content_action(sink, action) {
                            dismiss = Some(surface);
                        }
                    },
                );
                if let Some(surface) = dismiss {
                    self.close_popup_if_generation(
                        to_headless_slot(surface.slot),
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
                        slot: to_runtime_slot(slot),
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
                self.route_input(RouterInput::Touch {
                    slot,
                    surface,
                    phase: p,
                    position_logical: Some(pos),
                    scale,
                    press_grant,
                    time,
                });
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
                let pen_phase = to_pen_contact_phase(phase);
                let contact_id = (1u64 << 63) | self.pen_device.device_id;
                let press_grant = if pen_phase == PenContactPhase::Down {
                    Some(self.issue_grant(contact_id))
                } else {
                    if matches!(pen_phase, PenContactPhase::Up | PenContactPhase::Cancel) {
                        self.clear_contact_grants(contact_id);
                    }
                    None
                };
                let mut dismiss = None;
                let sink = self.content_sink.as_ref();
                let deliver_to_content = self.router.route_pen(
                    self.pen_device.device_id,
                    None,
                    pen_phase,
                    position_logical,
                    self.modifiers,
                    press_grant,
                    now,
                    |action| {
                        if let Some(surface) = dispatch_content_action(sink, action) {
                            dismiss = Some(surface);
                        }
                    },
                );
                if let Some(surface) = dismiss {
                    self.close_popup_if_generation(
                        to_headless_slot(surface.slot),
                        Some(surface.generation),
                        false,
                    );
                }
                if deliver_to_content {
                    self.pen_sequence = self.pen_sequence.wrapping_add(1).max(1);
                    let sample = PenSample {
                        device: self.pen_device.clone(),
                        sequence: self.pen_sequence,
                        timestamp_ns: now,
                        phase: pen_phase,
                        position_physical: [position_logical[0] * scale, position_logical[1] * scale],
                        pressure,
                        tilt_radians,
                        twist_radians,
                        distance,
                        tool: to_pen_tool(tool),
                        has_tilt: false,
                        has_rotation: false,
                        buttons: Vec::new(),
                    };
                    if let Some(sink) = &self.content_sink {
                        sink.on_content_event(RoutedContentEvent::Pen(sample));
                    }
                }
            }
            HeadlessEvent::PenLeave => {
                let sink = self.content_sink.as_ref();
                self.router
                    .pen_leave(self.pen_device.device_id, now, |action| {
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
                    surface, position_logical: Some(pos),
                    delta_logical,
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
                self.route_input(RouterInput::Key {
                    key: to_widget_key(key),
                    time_ns: now,
                });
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
    let pen_device = Arc::new(PenDeviceDescriptor {
        device_id: 2,
        vendor_hex: None,
        product_hex: None,
        name: "Headless Pen".into(),
        hardware_serial: 0,
        hardware_id_wacom: 0,
        indirect_pointer: false,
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
        modifiers: WidgetKeyModifiers::default(),
        next_press_serial: 0,
        next_press_gen: 0,
        active_grants: HashMap::new(),
        pen_sequence: 0,
        pen_device,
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
            }) => bridge.handle_event(event, timestamp_ns),
            Ok(ShellMessage::Sync(reply)) => {
                let _ = reply.send(());
            }
            Ok(ShellMessage::Stop) | Err(_) => break,
        }
    }
    bridge.close_all_popups(false);
}
