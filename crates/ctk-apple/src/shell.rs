use crate::a11y::AppleAccessibility;
use crate::clock::{AppleClock, thread_cpu_ms, uptime_ns};
use crate::display::DisplayColor;
use crate::layers::LayerHandles;
use crate::native::{self, NativeWindow};
use crate::presented::PresentationFeedback;
use crate::text_input::{KeyCode, TextInput};
use ctk_runtime::ime::{ComposedKeys, ImeComposer};
use crate::vsync::{self, DisplayTiming, Vsync};
use ctk::{
    PlacementRequest, PressAuthority, PressGrant, TiledEdges, WindowCapabilities,
    WindowInsets, place_anchored,
};
use ctk_runtime::lifecycle::Lifecycle;
use ctk_runtime::platform::{
    AccessibilityFactory, CompositorPlatform, LoopHost, PopupAck,
    RuntimePlatform, ShellExit, ShellHandle, ShellLaunchConfig, ShellReady,
    SpawnedShell, ThreadLoopHost,
};
use ctk_runtime::router::{
    ContentEventSink, InputRouter, InputTimestamp, RoutedContentEvent, RouterInput,
};
use content_input::ContentBatch;
use ctk_runtime::router::ContactInput;
use ctk_runtime::state::{
    CompMsg, CompSender, DisplayRotation, PopupOpenSpec, PopupSlot, RuntimeCore,
    ShellCmd, ShellLayout, ShellUiMsg, ShellUiSender, SurfaceConfigure, SurfaceSize,
};
use ctk_scene::{CursorIcon, Rect, Size};
use dispatch2::{DispatchQueue, DispatchTime};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::{Arc, mpsc};

pub struct AppleEmbeddedSurface {
    pub canvas_layer: *mut c_void,
    pub canvas_target: Arc<std::sync::Mutex<ctk_scene::DrawableTarget>>,
    pub canvas_presented: Arc<PresentationFeedback>,
    pub surface_lease: Arc<dyn std::any::Any + Send + Sync>,
    pub display_timing: Arc<DisplayTiming>,
    pub screen_extent: Option<[u32; 2]>,
    pub screen_ppi: Option<f32>,
    pub display_color: Arc<DisplayColor>,
}

unsafe impl Send for AppleEmbeddedSurface {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WindowState {
    pub(crate) insets: WindowInsets,
    pub(crate) maximized: bool,
    pub(crate) fullscreen: bool,
    pub(crate) tiled: TiledEdges,
    pub(crate) capabilities: WindowCapabilities,
    #[cfg(target_os = "ios")]
    pub(crate) rotation: Option<DisplayRotation>,
}

impl WindowState {
    fn rotation(&self) -> Option<DisplayRotation> {
        #[cfg(target_os = "ios")]
        {
            self.rotation
        }
        #[cfg(not(target_os = "ios"))]
        {
            Some(DisplayRotation::R0)
        }
    }
}

const MOUSE_CONTACT: u64 = 1;

pub(crate) const NATIVE_FRAME: TiledEdges = TiledEdges { left: true, right: true, top: true, bottom: true };

#[derive(Default)]
pub struct AppleRuntimePlatform;

impl RuntimePlatform<AppleEmbeddedSurface> for AppleRuntimePlatform {
    fn thread_cpu_ms(&self) -> f64 {
        thread_cpu_ms()
    }

    fn loop_host(&self) -> Arc<dyn LoopHost> {
        Arc::new(ThreadLoopHost::with_condvars(Arc::new(AppleClock)))
    }

    fn accessibility_factory(&self) -> AccessibilityFactory {
        Box::new(|initial, action, activated| Box::new(AppleAccessibility::new(initial, action, activated)))
    }

    fn spawn_shell(
        self: Box<Self>,
        config: ShellLaunchConfig,
        shared: Arc<RuntimeCore>,
        comp_tx: CompSender,
        ui_tx: ShellUiSender,
    ) -> Result<SpawnedShell<AppleEmbeddedSurface>, String> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (content_bind_tx, content_bind_rx) = mpsc::channel();
        let (exit_notice, exit) = ShellExit::pair();
        shared.ui.on_caption_band_change(Arc::new(|| DispatchQueue::main().exec_async(titlebar_band_changed)));
        let vsync = Vsync::new(Arc::clone(&shared), comp_tx.clone());
        let router = InputRouter::new(Arc::clone(&shared), comp_tx.clone(), ui_tx.clone());
        let display = Arc::new(DisplayColor::default());
        let parts = ShellParts { shared: Arc::clone(&shared), comp_tx, ui_tx, router, cmd_rx, vsync: Arc::clone(&vsync), display: Arc::clone(&display) };
        let opened = dispatch2::run_on_main(move |mtm| open_shell(mtm, config, parts))?;
        vsync::spawn(Arc::clone(&vsync), opened.link, exit_notice)?;
        let [canvas_presented, tooltip] = opened.feedback;
        {
            let vsync = Arc::clone(&vsync);
            tooltip.set_sink(Arc::new(move |seq, presented_ns, _| vsync.record_presented(seq, (presented_ns > 0).then_some(presented_ns), true)));
        }
        let compositor = Box::new(AppleCompositorPlatform {
            layers: opened.layers.clone(),
            feedback: tooltip,
            vsync: Arc::clone(&vsync),
        });
        std::thread::Builder::new()
            .name("ctk-apple-bind".into())
            .spawn(move || {
                if let Ok(sink) = content_bind_rx.recv() {
                    DispatchQueue::main().exec_async(move || {
                        with_state(|state| state.bind_content_sink(sink));
                    });
                }
            })
            .map_err(|e| format!("spawn ctk-apple-bind failed: {e}"))?;
        let services = Arc::new(crate::services::AppleServices::new(crate::services::preferred_languages()));
        services.follow_system();
        let ready = ShellReady {
            embedded: AppleEmbeddedSurface {
                canvas_layer: opened.layers.canvas(),
                canvas_target: opened.layers.canvas_target(),
                canvas_presented,
                surface_lease: Arc::new(opened.layers),
                display_timing: Arc::clone(&compositor.vsync.timing),
                screen_extent: opened.screen_extent,
                screen_ppi: opened.screen_ppi,
                display_color: display,
            },
            compositor,
            shell: Arc::new(AppleShellHandle { tx: cmd_tx }),
            services,
            initial_scale: opened.scale,
            form_factor: opened.form_factor,
        };
        Ok((ready, content_bind_tx, Box::new(exit)))
    }
}

struct ShellParts {
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
    router: InputRouter,
    cmd_rx: mpsc::Receiver<ShellCmd>,
    vsync: Arc<Vsync>,
    display: Arc<DisplayColor>,
}

struct OpenedShell {
    layers: LayerHandles,
    feedback: [Arc<PresentationFeedback>; 2],
    link: Option<vsync::DetachedLink>,
    scale: f64,
    screen_extent: Option<[u32; 2]>,
    screen_ppi: Option<f32>,
    form_factor: ctk_runtime::platform::FormFactor,
}

fn open_shell(mtm: objc2::MainThreadMarker, config: ShellLaunchConfig, parts: ShellParts) -> Result<OpenedShell, String> {
    let window = native::open_window(mtm, &config, &parts.vsync)?;
    let scale = window.native.scale();
    let layers = window.native.layers();
    let opened = OpenedShell {
        layers: layers.handles(),
        feedback: layers.feedback(),
        link: window.link.map(vsync::DetachedLink),
        scale,
        screen_extent: window.screen_extent,
        screen_ppi: window.screen_ppi,
        form_factor: window.form_factor,
    };
    let state = ShellState {
        native: window.native,
        shared: parts.shared,
        comp_tx: parts.comp_tx,
        ui_tx: parts.ui_tx,
        router: parts.router,
        cmd_rx: parts.cmd_rx,
        content_sink: None,
        vsync: parts.vsync,
        display: parts.display,
        lifecycle: Lifecycle::Active,
        configure_serial: 0,
        published: None,
        tooltip_popup: None,
        desired_cursor: CursorIcon::Default,
        pointer_inside: false,
        titlebar_band: None,
        next_press_gen: 0,
        ime: ImeComposer::default(),
        composed_keys: ComposedKeys::default(),
        presses: HashMap::new(),
        mouse_buttons_down: 0,
        router_deadline_ns: None,
        #[cfg(target_os = "ios")]
        pencil_settings: None,
    };
    SHELL.with(|cell| *cell.borrow_mut() = Some(state));
    layout_changed();
    #[cfg(target_os = "ios")]
    crate::uikit::report_pencil_settings(mtm);
    Ok(opened)
}

thread_local! {
    static SHELL: RefCell<Option<ShellState>> = const { RefCell::new(None) };
}

pub(crate) fn with_state<R>(apply: impl FnOnce(&mut ShellState) -> R) -> Option<R> {
    SHELL.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(apply))
}

pub(crate) fn accessibility_view() -> Option<*mut c_void> {
    with_state(|state| state.native.accessibility_view())
}

pub(crate) fn native_window() -> Option<Rc<dyn NativeWindow>> {
    with_state(|state| Rc::clone(&state.native))
}

pub(crate) fn layout_changed() {
    with_state(|state| state.sync_layout(uptime_ns()));
}

fn titlebar_band_changed() {
    with_state(ShellState::sync_titlebar_band);
}

pub(crate) fn lifecycle_changed(lifecycle: Lifecycle) {
    with_state(|state| state.publish_lifecycle(lifecycle));
}

#[cfg(target_os = "macos")]
pub(crate) fn native_lifecycle_changed() {
    with_state(|state| state.publish_lifecycle(state.native.lifecycle()));
}

#[cfg(target_os = "ios")]
pub(crate) fn suspend(release: ctk_runtime::platform::Job) {
    let mut release = Some(release);
    with_state(|state| {
        if let Some(release) = release.take() {
            state.shared.shell.background.hold(release);
        }
        state.publish_lifecycle(Lifecycle::Suspended);
    });
    if let Some(release) = release {
        release();
    }
}

#[cfg(target_os = "ios")]
pub(crate) fn memory_pressure() {
    with_state(|state| {
        ctk_runtime::lifecycle::PlatformEvent::MemoryPressure(ctk_runtime::lifecycle::MemoryPressure::Critical).publish(&state.shared, &state.comp_tx, &state.ui_tx);
    });
}

#[cfg(target_os = "macos")]
pub(crate) fn is_open() -> bool {
    with_state(|_| ()).is_some()
}

pub(crate) fn request_close() {
    let close_now = with_state(|state| {
        match &state.content_sink {
            Some(sink) => {
                sink.on_content_event(RoutedContentEvent::RequestClose(ctk_runtime::router::CloseKind::Request));
                false
            }
            None => true,
        }
    });
    if close_now == Some(true) {
        close_window();
    }
}

fn close_window() {
    let Some(state) = SHELL.with(|cell| cell.try_borrow_mut().ok()?.take()) else { return };
    state.shared.telemetry.closed.close();
    state.vsync.stop();
    let native = Rc::clone(&state.native);
    drop(state);
    native.close();
}

fn drain_commands() {
    while let Some(Ok(cmd)) = with_state(|state| state.cmd_rx.try_recv()) {
        match cmd {
            ShellCmd::OpenPopup(spec) => {
                with_state(|state| state.open_popup(spec));
            }
            ShellCmd::ClosePopup { slot, generation } => {
                with_state(|state| state.close_popup(slot, Some(generation), false));
            }
            ShellCmd::SetCursor(decision) => {
                let icon = decision.active();
                if let Some((native, inside)) = with_state(|state| {
                    state.desired_cursor = icon;
                    *state.shared.telemetry.current_cursor.lock().unwrap() = icon;
                    (Rc::clone(&state.native), state.pointer_inside)
                }) && inside
                {
                    native.set_cursor(icon);
                }
            }
            ShellCmd::StartMove(grant) => {
                if with_state(|state| state.consume_grant(grant)) == Some(true)
                    && let Some(native) = native_window()
                {
                    native.start_move();
                }
            }
            ShellCmd::RequestClose => request_close(),
            ShellCmd::BackUnhandled | ShellCmd::SetBackNavigable(_) | ShellCmd::SetSystemGestureExclusions(_) => {}
            ShellCmd::CloseWindow => close_window(),
            ShellCmd::SetImeState(ime) => {
                let planned = with_state(|state| {
                    let plan = state.ime.inspect_state(&ime);
                    let text_changed = plan.reset || state.ime.state().surrounding_text != ime.surrounding_text;
                    let rect_changed = state.ime.state().cursor_rect != ime.cursor_rect
                        || state.ime.state().vertical != ime.vertical;
                    (Rc::clone(&state.native), plan, text_changed, rect_changed)
                });
                if let Some((native, plan, text_changed, _)) = &planned
                    && plan.keyboard != Some(ctk_runtime::ime::KeyboardRequest::Hide)
                    && (plan.reset || plan.changed)
                {
                    native.text_input_will_change(*text_changed);
                }
                let applied = with_state(|state| (Rc::clone(&state.native), state.ime.set_state(ime)));
                let text_changed = planned.as_ref().is_some_and(|(_, _, changed, _)| *changed);
                let rect_changed = planned.as_ref().is_some_and(|(_, _, _, changed)| *changed);
                if let Some((native, sync)) = applied
                    && (sync.keyboard.is_some() || sync.reset || sync.changed || rect_changed)
                {
                    native.text_input_changed(sync.keyboard, sync.reset, sync.changed, text_changed);
                }
            }
            command => {
                if let Some(native) = native_window() {
                    native.apply(&command);
                }
            }
        }
    }
}

struct AppleShellHandle {
    tx: mpsc::Sender<ShellCmd>,
}

impl ShellHandle for AppleShellHandle {
    fn send(&self, cmd: ShellCmd) {
        let _ = self.tx.send(cmd);
        DispatchQueue::main().exec_async(drain_commands);
    }

    fn stop(&self) {
        self.send(ShellCmd::CloseWindow);
    }
}

struct NoPopupAck;

impl PopupAck for NoPopupAck {
    fn ack(&self, _serial: u32, _logical: [u32; 2]) {}
}

struct AppleCompositorPlatform {
    layers: LayerHandles,
    feedback: Arc<PresentationFeedback>,
    vsync: Arc<Vsync>,
}


impl AppleCompositorPlatform {
    fn surface(instance: &wgpu::Instance, layer: *mut c_void) -> Result<wgpu::Surface<'static>, String> {
        unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer)) }
            .map_err(|e| format!("CAMetalLayer surface creation failed: {e}"))
    }
}

impl CompositorPlatform for AppleCompositorPlatform {
    fn create_popup_surface(&self, instance: &wgpu::Instance, slot: PopupSlot) -> Result<wgpu::Surface<'static>, String> {
        Self::surface(instance, self.layers.popup(slot))
    }

    fn crops_swapchain(&self) -> bool {
        false
    }

    fn request_main_frame_callback(&self) {
        self.vsync.request_frame_callback();
    }

    fn set_popup_viewport(&self, _slot: PopupSlot, _source: (f64, f64, f64, f64), _dest: (i32, i32)) {}

    fn request_popup_presentation_feedback(&self, slot: PopupSlot, seq: u64) -> bool {
        let PopupSlot::Tooltip = slot;
        self.feedback.tag_latest(seq)
    }

    fn flush(&self) {}
}

struct ActivePopup {
    generation: u64,
}

pub(crate) struct ShellState {
    native: Rc<dyn NativeWindow>,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
    router: InputRouter,
    cmd_rx: mpsc::Receiver<ShellCmd>,
    content_sink: Option<Arc<dyn ContentEventSink>>,
    vsync: Arc<Vsync>,
    display: Arc<DisplayColor>,
    lifecycle: Lifecycle,
    configure_serial: u32,
    published: Option<(SurfaceSize, u64, WindowState)>,
    tooltip_popup: Option<ActivePopup>,
    desired_cursor: CursorIcon,
    pointer_inside: bool,
    titlebar_band: Option<f32>,
    next_press_gen: u64,
    ime: ImeComposer,
    composed_keys: ComposedKeys,
    presses: HashMap<u64, u64>,
    mouse_buttons_down: u8,
    router_deadline_ns: Option<u64>,
    #[cfg(target_os = "ios")]
    pencil_settings: Option<content_input::PencilSettings>,
}

impl ShellState {
    pub(crate) fn scale(&self) -> f32 {
        self.native.scale().max(0.5) as f32
    }

    fn sync_titlebar_band(&mut self) {
        let Some(band) = self.router.caption_band().filter(|band| Some(*band) != self.titlebar_band) else { return };
        self.titlebar_band = Some(band);
        self.native.set_titlebar_band(band);
        self.sync_layout(uptime_ns());
    }

    fn sync_layout(&mut self, input_ns: u64) {
        #[cfg(target_os = "ios")]
        if !self.native.refresh_canvas() { return; }
        self.publish_layout(input_ns);
    }

    pub(crate) fn publish_layout(&mut self, input_ns: u64) {
        self.display.observe(self.native.display_sample());
        let size = self.native.logical_size();
        let scale = self.native.scale().max(0.5);
        let physical = crate::placement::physical_extent(size, scale);
        let window = self.native.window_state();
        let key = (SurfaceSize::Physical(physical), scale.to_bits(), window);
        let previous_key = self.published;
        if previous_key == Some(key) {
            return;
        }
        self.published = Some(key);
        #[cfg(not(target_os = "ios"))]
        self.native.layers().resize(size, scale, 0);
        self.configure_serial = self.configure_serial.wrapping_add(1).max(1);
        let previous = self.shared.shell.layout.load();
        let layout = ShellLayout {
            geometry_epoch: previous.geometry_epoch.wrapping_add(1).max(1),
            turned_at: 0,
            size: SurfaceSize::Physical(physical),
            scale,
            refresh_hz: self.vsync.timing.refresh_hz(),
            maximized: window.maximized,
            fullscreen: window.fullscreen,
            browser_fullscreen: false,
            tiled: window.tiled,
            conventions: ctk::WindowConventions::default(),
            capabilities: window.capabilities,
            activated: true,
            configured: true,
            double_click: self.native.double_click(),
            display_density: self.native.display_density(),
            insets: window.insets,
            display_id: 0,
            rotation: window.rotation(),
            screen: None,
        };
        #[cfg(target_os = "ios")]
        if let Some(target) = crate::placement::target_for_publish(
            previous_key.map(|(s, sc, w)| (s, sc, w.rotation().unwrap_or_default().quarter_turns())),
            (layout.size, scale.to_bits(), layout.rotation.unwrap_or_default().quarter_turns()),
            layout.geometry_epoch,
        ) {
            *self.native.layers().handles().canvas_target().lock().unwrap() = target;
        }
        if layout.next_turned_at(&previous).0 {
            self.close_popup(PopupSlot::Tooltip, None, true);
        }
        let sink = self.content_sink.as_ref();
        let layout = self.router.store_layout(layout, input_ns, |action| {
            ctk_runtime::router::dispatch_content_action(sink, action);
        });
        let configure = SurfaceConfigure::from_layout(&layout, self.configure_serial, false, input_ns);
        let _ = self.comp_tx.send(CompMsg::Configure(configure));
        self.ui_tx.send(ShellUiMsg::Viewport(configure));
        if let Some(sink) = &self.content_sink {
            sink.on_content_event(RoutedContentEvent::ContentGeometry { layout });
        }
    }

    fn publish_lifecycle(&mut self, lifecycle: Lifecycle) {
        self.display.observe(self.native.display_sample());
        let previous = std::mem::replace(&mut self.lifecycle, lifecycle);
        if previous != lifecycle {
            if lifecycle != Lifecycle::Active {
                clear_staged_paste();
            }
            let time = InputTimestamp::same(uptime_ns());
            let scale = self.scale();
            self.route(RouterInput::Lifecycle { state: lifecycle, scale, time });
            if (previous == Lifecycle::Active) != (lifecycle == Lifecycle::Active) {
                self.route(RouterInput::WindowFocus { focused: lifecycle == Lifecycle::Active, scale, time });
            }
        }
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn pencil_settings(&mut self, settings: content_input::PencilSettings) {
        if self.pencil_settings == Some(settings) {
            return;
        }
        self.pencil_settings = Some(settings);
        if let Some(sink) = &self.content_sink {
            sink.on_content_event(RoutedContentEvent::PencilSettings(settings));
        }
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn pencil_gesture(
        &mut self,
        settings: content_input::PencilSettings,
        gesture: content_input::PencilGesture,
        position_logical: Option<[f32; 2]>,
    ) {
        self.pencil_settings(settings);
        if let Some(sink) = &self.content_sink {
            sink.on_content_event(RoutedContentEvent::PencilGesture { gesture, position_logical });
        }
    }

    fn bind_content_sink(&mut self, sink: Arc<dyn ContentEventSink>) {
        sink.on_content_event(RoutedContentEvent::ContentGeometry { layout: self.shared.shell.layout.load_full() });
        #[cfg(target_os = "ios")]
        if let Some(settings) = self.pencil_settings {
            sink.on_content_event(RoutedContentEvent::PencilSettings(settings));
        }
        self.content_sink = Some(sink);
    }

    pub(crate) fn ime(&self) -> &ImeComposer {
        &self.ime
    }

    pub(crate) fn text_input(&mut self, inputs: impl IntoIterator<Item = TextInput>) {
        if !self.ime.enabled() { return; }
        clear_staged_paste();
        for input in inputs {
            let routed = match input {
                TextInput::Edit(edit) => self.ime.edit(edit).map(|ime| RouterInput::Ime { ime, time_ns: uptime_ns() }),
                TextInput::Key(key) => Some(RouterInput::Key { key, time_ns: uptime_ns() }),
            };
            if let Some(input) = routed {
                self.route(input);
            }
        }
    }

    pub(crate) fn own_key(&mut self, code: KeyCode) {
        self.composed_keys.own(code.code());
    }

    pub(crate) fn key(&mut self, code: KeyCode, text: &str, base: &str, modifiers: ctk::KeyModifiers, pressed: bool, repeat: bool) -> bool {
        if pressed {
            clear_staged_paste();
        }
        if !pressed && !self.composed_keys.release_reaches_app(code.code()) {
            return true;
        }
        let Some(key) = crate::text_input::key_event(code, text, base, modifiers, pressed, repeat) else { return false };
        self.route(RouterInput::Key { key, time_ns: uptime_ns() });
        true
    }

    pub(crate) fn route(&mut self, input: RouterInput) {
        let sink = self.content_sink.as_ref();
        self.router.handle(input, |action| ctk_runtime::router::dispatch_content_action(sink, action));
        let next = self.router.next_deadline_ns();
        if next != self.router_deadline_ns {
            self.router_deadline_ns = next;
            if let Some(due) = next {
                let delta = due.saturating_sub(uptime_ns()).min(i64::MAX as u64) as i64;
                let _ = DispatchQueue::main().after(DispatchTime::NOW.time(delta), move || {
                    with_state(|state| {
                        if state.router_deadline_ns == Some(due) {
                            state.router_deadline_ns = None;
                            state.route(RouterInput::Tick { time_ns: uptime_ns() });
                        }
                    });
                });
            }
        }
    }

    fn press(&mut self, contact_id: u64) -> PressGrant {
        self.next_press_gen = self.next_press_gen.wrapping_add(1).max(1);
        self.presses.insert(contact_id, self.next_press_gen);
        PressGrant::from_native_boundary(PressAuthority::new(contact_id, self.next_press_gen))
    }

    fn consume_grant(&mut self, grant: PressGrant) -> bool {
        let PressAuthority { contact_id, press_gen, native_serial: None } = grant.into_authority() else { return false };
        let pressed = self.presses.get(&contact_id) == Some(&press_gen);
        if pressed {
            self.presses.remove(&contact_id);
        }
        pressed
    }

    fn open_popup(&mut self, spec: PopupOpenSpec) {
        let PopupSlot::Tooltip = spec.slot;
        let rect = match spec.placed_origin {
            Some([x, y]) => [x, y, spec.logical_size[0] as f32, spec.logical_size[1] as f32],
            None => {
                let viewport = self.shared.shell.layout.load().logical_size();
                let placed = place_anchored(PlacementRequest::new(
                    spec.anchor_rect,
                    Size::new(spec.logical_size[0].max(1) as f32, spec.logical_size[1].max(1) as f32),
                    Rect::new(0.0, 0.0, viewport[0].max(1) as f32, viewport[1].max(1) as f32),
                ))
                .rect;
                [placed.x, placed.y, placed.width, placed.height]
            }
        };
        self.native.layers().place_popup(spec.slot, Some(rect));
        self.tooltip_popup = Some(ActivePopup { generation: spec.generation });
        let _ = self.comp_tx.send(CompMsg::PopupConfigure {
            slot: spec.slot,
            generation: spec.generation,
            serial: 0,
            ack: Box::new(NoPopupAck),
            logical_size: spec.logical_size,
            scale: self.native.scale(),
            opened_input_ns: spec.opened_input_ns,
        });
    }

    fn close_popup(&mut self, slot: PopupSlot, expected_generation: Option<u64>, notify_ui: bool) {
        let PopupSlot::Tooltip = slot;
        let active = &mut self.tooltip_popup;
        if expected_generation.is_some_and(|expected| active.as_ref().map(|p| p.generation) != Some(expected)) {
            return;
        }
        let previous = active.take();
        self.native.layers().place_popup(slot, None);
        if let Some(active) = previous {
            let _ = self.comp_tx.send(CompMsg::PopupClose { slot, generation: active.generation });
            if notify_ui {
                self.ui_tx.send(ShellUiMsg::PopupDismissed { slot, generation: active.generation });
            }
        }
    }

}

impl ShellState {
    #[cfg(target_os = "macos")]
    pub(crate) fn pointer_entered(&mut self) -> CursorIcon {
        self.pointer_inside = true;
        self.desired_cursor
    }

    pub(crate) fn pointer_move(&mut self, position: [f32; 2], modifiers: ctk::KeyModifiers, time_ns: u64) {
        self.pointer_inside = true;
        let scale = self.scale();
        self.route(RouterInput::PointerMove { buttons: None, position_logical: position, scale, modifiers, time: InputTimestamp::new(time_ns, uptime_ns()) });
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn hits_ui(&self, position: [f32; 2]) -> bool {
        self.router.hits_ui(position, ctk_scene::HitPointerKind::Mouse)
    }

    pub(crate) fn pointer_leave(&mut self, time_ns: u64) {
        self.pointer_inside = false;
        if self.mouse_buttons_down == 0 {
            self.route(RouterInput::PointerLeave { scale: self.scale(), time_ns });
        }
    }

    pub(crate) fn pointer_button(&mut self, button: ctk::MouseButton, pressed: bool, position: [f32; 2], modifiers: ctk::KeyModifiers, time_ns: u64) {
        let scale = self.scale();
        let time = InputTimestamp::new(time_ns, uptime_ns());
        let mut press_grant = None;
        if pressed {
            clear_staged_paste();
            self.mouse_buttons_down = self.mouse_buttons_down.saturating_add(1);
            if button == ctk::MouseButton::Primary {
                press_grant = Some(self.press(MOUSE_CONTACT));
            }
        } else {
            self.mouse_buttons_down = self.mouse_buttons_down.saturating_sub(1);
            if button == ctk::MouseButton::Primary {
                self.presses.remove(&MOUSE_CONTACT);
            }
        }
        self.route(RouterInput::PointerMove { buttons: None, position_logical: position, scale, modifiers, time });
        if pressed && button == ctk::MouseButton::Secondary {
            let sink = self.content_sink.as_ref();
            let handled = self.router.try_secondary_click(
                ctk::PointerSource::Mouse { button: ctk::MouseButton::Secondary },
                Some(position),
                modifiers,
                time_ns,
                |action| ctk_runtime::router::dispatch_content_action(sink, action),
            );
            if handled {
                return;
            }
        }
        self.route(RouterInput::PointerButton { button, pressed, scale, modifiers, press_grant, time });
    }

    pub(crate) fn scroll(&mut self, position: [f32; 2], motion: ctk_runtime::router::ScrollMotion, modifiers: ctk::KeyModifiers, time_ns: u64) {
        let scale = self.scale();
        self.route(RouterInput::Scroll { position_logical: Some(position), scale, motion, modifiers, time_ns });
    }

    pub(crate) fn contact(&mut self, batch: ContentBatch) {
        if batch.samples().iter().any(|sample| sample.phase == content_input::PenPhase::Down) {
            clear_staged_paste();
        }
        let scale = self.scale();
        self.route(RouterInput::Contact(ContactInput { batch, scale, modifiers: crate::text_input::no_modifiers(), press_grant: None }));
    }
}

impl ShellState {
    pub(crate) fn touches(&mut self, samples: Vec<(i32, ctk::PointerPhase, [f32; 2], u64)>) {
        if samples.iter().any(|&(_, phase, _, _)| phase == ctk::PointerPhase::Down) {
            clear_staged_paste();
        }
        let contacts = samples.into_iter().map(|(slot, phase, position, time_ns)| self.touch(slot, phase, position, time_ns)).collect();
        if let Some(frame) = RouterInput::touch_frame(self.scale(), contacts) {
            self.route(frame);
        }
    }

    fn touch(&mut self, slot: i32, phase: ctk::PointerPhase, position: [f32; 2], time_ns: u64) -> ctk_runtime::router::TouchInput {
        let contact = u64::from(slot as u32) + 2;
        if matches!(phase, ctk::PointerPhase::Up | ctk::PointerPhase::Cancel) {
            self.presses.remove(&contact);
        }
        let press_grant = (phase == ctk::PointerPhase::Down).then(|| self.press(contact));
        ctk_runtime::router::TouchInput { slot, phase, position_logical: Some(position), press_grant, time: InputTimestamp::new(time_ns, uptime_ns()) }
    }
}

fn clear_staged_paste() {
    #[cfg(target_os = "ios")]
    crate::pasteboard::clear_system_paste();
}
