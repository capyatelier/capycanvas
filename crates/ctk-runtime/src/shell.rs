use crate::platform::{AccessibilityAction, AccessibilityActivated, AccessibilityPlatform, PopupAck};
use crate::router::{
    ContentEventSink, InWindowMenu, InputRouter, InputTimestamp, RoutedContentEvent, RouterInput, ScrollMotion, TouchInput, dispatch_content_action,
};
use crate::state::{
    CompMsg, CompSender, PopupOpenSpec, PopupSlot, PopupSurface, RuntimeCore, ShellLayout, ShellUiMsg,
    ShellUiSender, SurfaceConfigure, SurfaceSize,
};
use accesskit::{ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, TreeUpdate};
use ctk::coords::OutputScale;
use ctk::{KeyModifiers, MouseButton, PlacementRequest, PointerPhase, PointerSource, PressAuthority, PressGrant, place_anchored};
use ctk_scene::{Rect, Size};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

pub struct ContentSinkSlot {
    bind_rx: mpsc::Receiver<Arc<dyn ContentEventSink>>,
    sink: Option<Arc<dyn ContentEventSink>>,
    close_requested: bool,
}

impl ContentSinkSlot {
    pub fn new() -> (Self, mpsc::Sender<Arc<dyn ContentEventSink>>) {
        let (bind_tx, bind_rx) = mpsc::channel();
        (Self { bind_rx, sink: None, close_requested: false }, bind_tx)
    }

    pub fn sync(&mut self, core: &RuntimeCore) {
        let layout = core.shell.layout.load_full();
        if self.bind() && layout.configured && let Some(sink) = &self.sink {
            sink.on_content_event(RoutedContentEvent::ContentGeometry { layout });
        }
    }

    pub fn send_geometry(&mut self, core: &RuntimeCore) {
        self.bind();
        if let Some(sink) = &self.sink {
            sink.on_content_event(RoutedContentEvent::ContentGeometry { layout: core.shell.layout.load_full() });
        }
    }

    pub fn sink(&self) -> Option<&Arc<dyn ContentEventSink>> {
        self.sink.as_ref()
    }

    pub fn request_close(&mut self, core: &RuntimeCore) {
        self.sync(core);
        match &self.sink {
            Some(sink) => sink.on_content_event(RoutedContentEvent::RequestClose),
            None => self.close_requested = true,
        }
    }

    fn bind(&mut self) -> bool {
        let mut bound = false;
        while let Ok(sink) = self.bind_rx.try_recv() {
            if std::mem::take(&mut self.close_requested) {
                sink.on_content_event(RoutedContentEvent::RequestClose);
            }
            self.sink = Some(sink);
            bound = true;
        }
        bound
    }
}

pub struct ShellLink {
    pub core: Arc<RuntimeCore>,
    pub comp_tx: CompSender,
    pub ui_tx: ShellUiSender,
    content: ContentSinkSlot,
}

impl ShellLink {
    pub fn new(
        core: Arc<RuntimeCore>,
        comp_tx: CompSender,
        ui_tx: ShellUiSender,
    ) -> (Self, mpsc::Sender<Arc<dyn ContentEventSink>>) {
        let (content, bind_tx) = ContentSinkSlot::new();
        (Self { core, comp_tx, ui_tx, content }, bind_tx)
    }

    pub fn sync_sink(&mut self) {
        self.content.sync(&self.core);
    }

    pub fn route(&mut self, router: &mut InputRouter, input: RouterInput) -> Vec<PopupSurface> {
        self.sync_sink();
        let mut dismissed = Vec::new();
        let sink = self.content.sink();
        router.handle(input, |action| dismissed.extend(dispatch_content_action(sink, action)));
        dismissed
    }

    pub fn sink(&self) -> Option<&Arc<dyn ContentEventSink>> {
        self.content.sink()
    }

    pub fn request_close(&mut self) {
        self.content.request_close(&self.core);
    }

    pub fn publish_layout(&mut self, layout: ShellLayout, serial: u32, resizing: bool, input_ns: u64) -> SurfaceConfigure {
        let geometry_epoch = self.core.shell.layout.load().geometry_epoch.wrapping_add(1).max(1);
        self.core.shell.layout.store(Arc::new(ShellLayout { geometry_epoch, ..layout }));
        self.send_configure(serial, resizing, input_ns)
    }

    pub fn send_configure(&mut self, serial: u32, resizing: bool, input_ns: u64) -> SurfaceConfigure {
        let layout = self.core.shell.layout.load_full();
        let configure = SurfaceConfigure::from_layout(&layout, serial, resizing, input_ns);
        self.core.canvas_geometry.request_geometry(configure.generation, configure.physical_extent());
        let _ = self.comp_tx.send(CompMsg::Configure(configure));
        self.ui_tx.send(ShellUiMsg::Viewport(configure));
        self.content.send_geometry(&self.core);
        configure
    }
}

#[derive(Default)]
pub struct FrameCallbackGate {
    requested: AtomicBool,
}

impl FrameCallbackGate {
    pub fn request(&self) -> bool {
        !self.requested.swap(true, Ordering::AcqRel)
    }

    pub fn is_requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }

    pub fn frame(&self, comp_tx: &CompSender) {
        if self.requested.swap(false, Ordering::AcqRel) {
            let _ = comp_tx.send(CompMsg::FrameCallbackDone);
        }
    }
}

pub struct InactiveAccessibility;

impl AccessibilityPlatform for InactiveAccessibility {
    fn is_active(&self) -> bool {
        false
    }
    fn update_tree(&mut self, _update: TreeUpdate) {}
    fn set_root_bounds(&mut self, _width: f64, _height: f64) {}
    fn set_focused(&mut self, _focused: bool) {}
}

#[derive(Clone)]
pub struct AccessibilitySource {
    latest: Arc<Mutex<TreeUpdate>>,
    active: Arc<AtomicBool>,
    activated: Arc<AccessibilityActivated>,
}

impl AccessibilitySource {
    pub fn new(initial: TreeUpdate, activated: AccessibilityActivated) -> Self {
        Self { latest: Arc::new(Mutex::new(initial)), active: Arc::default(), activated: Arc::new(activated) }
    }

    pub fn record(&self, update: &TreeUpdate) {
        if update.tree.is_some() {
            *self.latest.lock().unwrap() = update.clone();
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }
}

impl ActivationHandler for AccessibilitySource {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.active.store(true, Ordering::Release);
        (self.activated)();
        Some(self.latest.lock().unwrap().clone())
    }
}

impl DeactivationHandler for AccessibilitySource {
    fn deactivate_accessibility(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

#[derive(Clone)]
pub struct AccessibilityActions(Arc<AccessibilityAction>);

impl AccessibilityActions {
    pub fn new(action: AccessibilityAction) -> Self {
        Self(Arc::new(action))
    }
}

impl ActionHandler for AccessibilityActions {
    fn do_action(&mut self, request: ActionRequest) {
        (self.0)(request);
    }
}

pub struct NoopPopupAck;

impl PopupAck for NoopPopupAck {
    fn ack(&self, _serial: u32, _logical: [u32; 2]) {}
}

#[derive(Default)]
pub struct PressGrants {
    next: u64,
}

impl PressGrants {
    pub fn issue(&mut self, contact_id: u64) -> PressGrant {
        self.next = self.next.wrapping_add(1).max(1);
        PressGrant::from_native_boundary(PressAuthority::new(contact_id, self.next))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupPlacement {
    pub rect_logical: Rect,
    pub origin_physical: [i32; 2],
    pub extent_physical: [u32; 2],
}

struct PlacedPopup {
    generation: u64,
}

pub struct InWindowShell {
    pub link: ShellLink,
    pub router: InputRouter,
    pub grants: PressGrants,
    menu: Option<PlacedPopup>,
    tooltip: Option<PlacedPopup>,
}

const MOUSE_CONTACT: u64 = 1;

impl InWindowShell {
    pub fn new(link: ShellLink) -> Self {
        let router = InputRouter::new(link.core.clone(), link.comp_tx.clone(), link.ui_tx.clone());
        Self { link, router, grants: PressGrants::default(), menu: None, tooltip: None }
    }

    pub fn route(&mut self, input: RouterInput) -> Vec<PopupSlot> {
        let dismissed = self.link.route(&mut self.router, input);
        dismissed.into_iter().filter(|surface| self.close_popup(surface.slot, Some(surface.generation), false)).map(|surface| surface.slot).collect()
    }

    pub fn open_popup(&mut self, spec: PopupOpenSpec, scale: f64) -> PopupPlacement {
        let size = Size::new(spec.logical_size[0].max(1) as f32, spec.logical_size[1].max(1) as f32);
        let window = self.link.core.shell.layout.load().logical_size();
        let rect = match spec.placed_origin {
            Some([x, y]) => Rect::new(x, y, size.width, size.height),
            None => place_anchored(PlacementRequest::new(spec.anchor_rect, size, Rect::new(0.0, 0.0, window[0].max(1) as f32, window[1].max(1) as f32))).rect,
        };
        let extent_physical = SurfaceSize::Logical(spec.logical_size).physical_extent(OutputScale::new(scale));
        let origin_physical = [(f64::from(rect.x) * scale).round() as i32, (f64::from(rect.y) * scale).round() as i32];
        self.router.set_popup_generation(spec.slot, spec.input_generation());
        if spec.slot == PopupSlot::Menu {
            self.router.place_in_window_menu(Some(InWindowMenu { generation: spec.generation, rect, input_region: spec.input_region }));
        }
        let placed = PlacedPopup { generation: spec.generation };
        *self.slot(spec.slot) = Some(placed);
        let _ = self.link.comp_tx.send(CompMsg::PopupConfigure {
            slot: spec.slot,
            generation: spec.generation,
            serial: 0,
            ack: Box::new(NoopPopupAck),
            logical_size: spec.logical_size,
            scale,
            opened_input_ns: spec.opened_input_ns,
        });
        PopupPlacement { rect_logical: rect, origin_physical, extent_physical }
    }

    pub fn close_popup(&mut self, slot: PopupSlot, expected_generation: Option<u64>, notify_ui: bool) -> bool {
        let placed = self.slot(slot);
        if expected_generation.is_some_and(|expected| placed.as_ref().map(|p| p.generation) != Some(expected)) {
            return false;
        }
        let Some(previous) = placed.take() else { return false };
        if slot == PopupSlot::Menu {
            self.router.place_in_window_menu(None);
        }
        self.router.set_popup_generation(slot, None);
        let telemetry = &self.link.core.telemetry;
        let mapped = match slot {
            PopupSlot::Menu => &telemetry.menu_popup_mapped,
            PopupSlot::Tooltip => &telemetry.tooltip_popup_mapped,
        };
        mapped.store(false, Ordering::Release);
        let _ = self.link.comp_tx.send(CompMsg::PopupClose { slot, generation: previous.generation });
        if notify_ui {
            self.link.ui_tx.send(ShellUiMsg::PopupDismissed { slot, generation: previous.generation });
        }
        true
    }

    pub fn popup_hit(&self, position: [f32; 2]) -> Option<(PopupSurface, [f32; 2])> {
        self.router.in_window_menu_hit(position)
    }

    pub fn pointer_target(&self, position: [f32; 2]) -> (Option<PopupSurface>, [f32; 2]) {
        self.popup_hit(position).map_or((None, position), |(surface, local)| (Some(surface), local))
    }

    pub fn touch(&mut self, slot: i32, phase: PointerPhase, position: [f32; 2], scale: f32, time: InputTimestamp) -> Vec<PopupSlot> {
        let contact = TouchInput { slot, surface: None, phase, position_logical: Some(position), press_grant: None, time };
        self.route(RouterInput::TouchSample { scale, contact })
    }

    pub fn touch_frame(&mut self) -> Vec<PopupSlot> {
        self.route(RouterInput::TouchFrame)
    }

    pub fn mouse_move(&mut self, position: [f32; 2], scale: f32, modifiers: KeyModifiers, buttons: Option<crate::router::MouseButtons>, time_ns: u64) -> Vec<PopupSlot> {
        let mut closed = self.touch_frame();
        closed.extend(match self.popup_hover(position) {
            Some(hover) => hover,
            None => self.route(RouterInput::PointerMove { buttons, position_logical: position, scale, modifiers, time: InputTimestamp::same(time_ns) }),
        });
        closed
    }

    pub fn mouse_button(&mut self, button: MouseButton, pressed: bool, position: [f32; 2], scale: f32, modifiers: KeyModifiers, time_ns: u64) -> Vec<PopupSlot> {
        let mut closed = self.touch_frame();
        closed.extend(self.route_mouse_button(button, pressed, position, scale, modifiers, time_ns));
        closed
    }

    fn route_mouse_button(&mut self, button: MouseButton, pressed: bool, position: [f32; 2], scale: f32, modifiers: KeyModifiers, time_ns: u64) -> Vec<PopupSlot> {
        let time = InputTimestamp::same(time_ns);
        if pressed && !self.router.has_pointer_capture() && let Some((popup, local)) = self.popup_hit(position) {
            return self.route(RouterInput::PopupPointerClick {
                slot: popup.slot,
                generation: popup.generation,
                source: PointerSource::Mouse { button },
                position_logical: local,
                time_ns,
            });
        }
        let press_grant = (pressed && button == MouseButton::Primary).then(|| self.grants.issue(MOUSE_CONTACT));
        let mut closed = self.route(RouterInput::PointerMove { buttons: None, position_logical: position, scale, modifiers, time });
        if pressed && button == MouseButton::Secondary && self.router.pointer_surface().is_none() {
            let mut dismissed = Vec::new();
            let sink = self.link.sink();
            let handled = self.router.try_secondary_click(PointerSource::Mouse { button }, Some(position), modifiers, time_ns, |action| {
                dismissed.extend(dispatch_content_action(sink, action));
            });
            for surface in dismissed {
                if self.close_popup(surface.slot, Some(surface.generation), false) {
                    closed.push(surface.slot);
                }
            }
            if handled {
                return closed;
            }
        }
        let released_capture = !pressed && self.router.has_pointer_capture();
        closed.extend(self.route(RouterInput::PointerButton { button, pressed, scale, modifiers, press_grant, time }));
        if released_capture {
            closed.extend(self.popup_hover(position).unwrap_or_default());
        }
        closed
    }

    pub fn scroll(&mut self, position: [f32; 2], scale: f32, motion: ScrollMotion, modifiers: KeyModifiers, time_ns: u64) -> Vec<PopupSlot> {
        let mut closed = self.touch_frame();
        let (surface, position) = self.pointer_target(position);
        closed.extend(self.route(RouterInput::Scroll { surface, position_logical: Some(position), scale, motion, modifiers, time_ns }));
        closed
    }

    fn popup_hover(&mut self, position: [f32; 2]) -> Option<Vec<PopupSlot>> {
        if self.router.has_pointer_capture() {
            return None;
        }
        let (popup, local) = self.popup_hit(position)?;
        Some(self.route(RouterInput::PopupPointerMotion { slot: popup.slot, generation: popup.generation, position_logical: local }))
    }

    fn slot(&mut self, slot: PopupSlot) -> &mut Option<PlacedPopup> {
        match slot {
            PopupSlot::Menu => &mut self.menu,
            PopupSlot::Tooltip => &mut self.tooltip,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::SurfaceSize;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Events(Mutex<Vec<String>>);

    impl ContentEventSink for Events {
        fn on_content_event(&self, event: RoutedContentEvent) {
            let name = match event {
                RoutedContentEvent::RequestClose => "close".to_owned(),
                RoutedContentEvent::ContentGeometry { layout } => format!("geometry {}", layout.geometry_epoch),
                RoutedContentEvent::Touch(contacts) => {
                    format!("touch {:?}", contacts.iter().map(|contact| (contact.id, contact.time.event_ns)).collect::<Vec<_>>())
                }
                _ => "other".to_owned(),
            };
            self.0.lock().unwrap().push(name);
        }
    }

    #[test]
    fn a_browser_frame_answers_one_requested_frame_callback_and_never_paces_the_ui_by_latch_slots() {
        let core = RuntimeCore::default();
        let (raw_comp, comp_rx) = mpsc::channel();
        let comp_tx = CompSender::new(raw_comp, Arc::new(ctk_loop::CondvarWaker::new(Arc::new(crate::platform::StdMonotonicClock))));
        let gate = FrameCallbackGate::default();
        let period = 16_666_667;
        for frame in 1..=3u64 {
            gate.frame(&comp_tx);
            assert!(comp_rx.try_recv().is_err(), "a frame with no pending callback sends nothing");
            assert!(gate.request());
            gate.frame(&comp_tx);
            assert!(matches!(comp_rx.try_recv(), Ok(CompMsg::FrameCallbackDone)));
            let callback_ns = frame * period + 500_000;
            assert!(crate::pacing::next_latch_slot(core.compositor.ui_clock.as_ref(), callback_ns, 0, crate::pacing::INITIAL_LATCH_LEAD_NS).is_none(),
                "a changed UI presents in the frame that answered its callback, not at a latch slot between browser frames");
        }
    }

    fn test_shell() -> (InWindowShell, Arc<Events>, mpsc::Receiver<ShellUiMsg>) {
        let (raw_comp, _comp_rx) = mpsc::channel();
        let comp_tx = CompSender::new(raw_comp, Arc::new(ctk_loop::CondvarWaker::new(Arc::new(crate::platform::StdMonotonicClock))));
        let (raw_ui, ui_rx) = mpsc::channel();
        let (link, bind) = ShellLink::new(Arc::new(RuntimeCore::default()), comp_tx, ShellUiSender::from_channel(raw_ui));
        let events = Arc::new(Events::default());
        bind.send(events.clone()).unwrap();
        (InWindowShell::new(link), events, ui_rx)
    }

    #[test]
    fn a_touch_frame_reaches_content_as_one_batch_with_every_coalesced_sample_in_time_order() {
        let (mut shell, events, _ui_rx) = test_shell();
        let at = |event_ns| InputTimestamp::new(event_ns, 100);
        shell.touch(1, PointerPhase::Down, [10., 10.], 1., at(20));
        shell.touch_frame();
        for (position, event_ns) in [([12., 10.], 40), ([14., 10.], 30), ([16., 10.], 50)] {
            shell.touch(1, PointerPhase::Move, position, 1., at(event_ns));
        }
        shell.touch_frame();
        shell.touch_frame();
        let touches: Vec<_> = events.0.lock().unwrap().iter().filter(|event| event.starts_with("touch")).cloned().collect();
        assert_eq!(touches.len(), 2, "one content batch per frame and none for an empty frame: {touches:?}");
        assert!(touches[1].contains("30)") && touches[1].find("30)") < touches[1].find("40)") && touches[1].find("40)") < touches[1].find("50)"),
            "a frame keeps every coalesced sample in time order: {touches:?}");
    }

    #[test]
    fn a_stationary_tap_on_a_menu_row_delivers_the_same_local_point_for_down_and_up_in_one_frame() {
        let (mut shell, _events, ui_rx) = test_shell();
        shell.open_popup(PopupOpenSpec {
            input_region: None, slot: PopupSlot::Menu, generation: 3, anchor_rect: Rect::new(0., 0., 1., 1.),
            placed_origin: Some([100., 80.]), logical_size: [200, 120], grab: true, opened_input_ns: 0,
        }, 1.);
        let at = |event_ns| InputTimestamp::new(event_ns, 100);
        shell.touch(1, PointerPhase::Down, [110., 90.], 1., at(10));
        shell.touch(1, PointerPhase::Up, [110., 90.], 1., at(20));
        shell.touch_frame();
        let taps: Vec<_> = ui_rx.try_iter().filter_map(|msg| match msg {
            ShellUiMsg::PopupGesture { gesture: crate::state::PopupGesture::Touch { phase, pos, .. }, .. } => Some((phase, pos)),
            _ => None,
        }).collect();
        assert_eq!(taps, [(PointerPhase::Down, [10., 10.]), (PointerPhase::Up, [10., 10.])]);
    }

    #[test]
    fn a_link_replays_an_early_close_and_publishes_each_layout_to_compositor_ui_and_bound_content() {
        let core = Arc::new(RuntimeCore::default());
        let (raw_comp, comp_rx) = mpsc::channel();
        let comp_tx = CompSender::new(raw_comp, Arc::new(ctk_loop::CondvarWaker::new(Arc::new(crate::platform::StdMonotonicClock))));
        let (raw_ui, ui_rx) = mpsc::channel();
        let (mut link, bind) = ShellLink::new(core.clone(), comp_tx, ShellUiSender::from_channel(raw_ui));
        link.request_close();
        let events = Arc::new(Events::default());
        bind.send(events.clone()).unwrap();
        let layout = ShellLayout { size: SurfaceSize::Physical([800, 600]), scale: 2.0, configured: true, ..ShellLayout::default() };
        let configure = link.publish_layout(layout.clone(), 7, false, 11);
        link.publish_layout(layout, 8, true, 12);
        assert_eq!((configure.generation, configure.serial, configure.input_ns), (1, 7, 11));
        assert_eq!(core.shell.layout.load().geometry_epoch, 2);
        assert_eq!(*events.0.lock().unwrap(), ["close", "geometry 1", "geometry 2"]);
        assert_eq!(comp_rx.try_iter().filter(|msg| matches!(msg, CompMsg::Configure(_))).count(), 2);
        assert_eq!(ui_rx.try_iter().filter(|msg| matches!(msg, ShellUiMsg::Viewport(_))).count(), 2);
    }
}
