use crate::platform::{AccessibilityAction, AccessibilityActivated, AccessibilityPlatform, PopupAck};
use crate::router::{
    ContentEventSink, InWindowMenu, InputRouter, InputTimestamp, RoutedContentEvent, RouterInput, ScrollMotion, TouchInput, dispatch_content_action,
};
use crate::state::{
    CompMsg, CompSender, PopupOpenSpec, PopupSlot, PopupSurface, RuntimeCore, ShellLayout, ShellUiMsg,
    ShellUiSender, SurfaceConfigure,
};
use accesskit::{ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, TreeUpdate};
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

pub trait PopupLayers: Send + Sync + 'static {
    fn place(&self, slot: PopupSlot, rect_logical: Rect, scale: f64);
}

#[derive(Clone)]
pub struct InWindowPopups {
    layers: Arc<dyn PopupLayers>,
    open: Arc<Mutex<[Option<u64>; 2]>>,
}

impl InWindowPopups {
    pub fn new(layers: Arc<dyn PopupLayers>) -> Self {
        Self { layers, open: Arc::default() }
    }

    pub fn open(&self, spec: &PopupOpenSpec, window: [u32; 2], scale: f64, comp_tx: &CompSender) -> Rect {
        let size = Size::new(spec.logical_size[0].max(1) as f32, spec.logical_size[1].max(1) as f32);
        let rect = match spec.placed_origin {
            Some([x, y]) => Rect::new(x, y, size.width, size.height),
            None => place_anchored(PlacementRequest::new(spec.anchor_rect, size, Rect::new(0.0, 0.0, window[0].max(1) as f32, window[1].max(1) as f32))).rect,
        };
        self.open.lock().unwrap()[spec.slot as usize] = Some(spec.generation);
        let ack = PlaceWhenPresented { popups: self.clone(), slot: spec.slot, generation: spec.generation, rect_logical: rect, scale };
        let _ = comp_tx.send(CompMsg::PopupConfigure {
            slot: spec.slot,
            generation: spec.generation,
            serial: 0,
            ack: Box::new(ack),
            logical_size: spec.logical_size,
            scale,
            opened_input_ns: spec.opened_input_ns,
        });
        rect
    }

    pub fn close(&self, slot: PopupSlot) {
        self.open.lock().unwrap()[slot as usize] = None;
    }
}

struct PlaceWhenPresented {
    popups: InWindowPopups,
    slot: PopupSlot,
    generation: u64,
    rect_logical: Rect,
    scale: f64,
}

impl PopupAck for PlaceWhenPresented {
    fn ack(&self, _serial: u32, _logical: [u32; 2]) {}

    fn presented(&self) {
        let open = self.popups.open.lock().unwrap();
        if open[self.slot as usize] == Some(self.generation) {
            self.popups.layers.place(self.slot, self.rect_logical, self.scale);
        }
    }
}

struct PlacedPopup {
    generation: u64,
}

pub struct InWindowShell {
    pub link: ShellLink,
    pub router: InputRouter,
    pub grants: PressGrants,
    popups: InWindowPopups,
    menu: Option<PlacedPopup>,
    tooltip: Option<PlacedPopup>,
}

const MOUSE_CONTACT: u64 = 1;

impl InWindowShell {
    pub fn new(link: ShellLink, layers: Arc<dyn PopupLayers>) -> Self {
        let router = InputRouter::new(link.core.clone(), link.comp_tx.clone(), link.ui_tx.clone());
        Self { link, router, grants: PressGrants::default(), popups: InWindowPopups::new(layers), menu: None, tooltip: None }
    }

    pub fn route(&mut self, input: RouterInput) -> Vec<PopupSlot> {
        let dismissed = self.link.route(&mut self.router, input);
        dismissed.into_iter().filter(|surface| self.close_popup(surface.slot, Some(surface.generation), false)).map(|surface| surface.slot).collect()
    }

    pub fn open_popup(&mut self, spec: PopupOpenSpec, scale: f64) {
        let rect = self.popups.open(&spec, self.link.core.shell.layout.load().logical_size(), scale, &self.link.comp_tx);
        self.router.set_popup_generation(spec.slot, spec.input_generation());
        if spec.slot == PopupSlot::Menu {
            self.router.place_in_window_menu(Some(InWindowMenu { generation: spec.generation, rect, input_region: spec.input_region }));
        }
        let placed = PlacedPopup { generation: spec.generation };
        *self.slot(spec.slot) = Some(placed);
    }

    pub fn close_popup(&mut self, slot: PopupSlot, expected_generation: Option<u64>, notify_ui: bool) -> bool {
        let placed = self.slot(slot);
        if expected_generation.is_some_and(|expected| placed.as_ref().map(|p| p.generation) != Some(expected)) {
            return false;
        }
        let Some(previous) = placed.take() else { return false };
        self.popups.close(slot);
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

    #[derive(Default)]
    struct MenuLayer(Mutex<Option<Rect>>);

    impl PopupLayers for MenuLayer {
        fn place(&self, slot: PopupSlot, rect_logical: Rect, _scale: f64) {
            if slot == PopupSlot::Menu { *self.0.lock().unwrap() = Some(rect_logical); }
        }
    }

    fn test_shell(layers: Arc<dyn PopupLayers>) -> (InWindowShell, Arc<Events>, mpsc::Receiver<ShellUiMsg>, mpsc::Receiver<CompMsg>) {
        let (raw_comp, comp_rx) = mpsc::channel();
        let comp_tx = CompSender::new(raw_comp, Arc::new(ctk_loop::CondvarWaker::new(Arc::new(crate::platform::StdMonotonicClock))));
        let (raw_ui, ui_rx) = mpsc::channel();
        let (link, bind) = ShellLink::new(Arc::new(RuntimeCore::default()), comp_tx, ShellUiSender::from_channel(raw_ui));
        let events = Arc::new(Events::default());
        bind.send(events.clone()).unwrap();
        (InWindowShell::new(link, layers), events, ui_rx, comp_rx)
    }

    #[test]
    fn a_menu_switch_shows_its_popup_over_the_menus_on_every_frame_from_the_switch_to_settle() {
        use ctk::{DefaultClass, DefaultTheme, Interaction, MenuCatalog, PopupItemSpec, PopupStack, SurfaceTone};
        let theme = DefaultTheme::light();
        let style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let rows = |labels: &[&str]| vec![labels.iter().map(|label| PopupItemSpec::command(*label, Some(()))).collect()];
        let pane = |scene: &ctk_scene::SceneTransaction, origin: Rect| scene.display_list.commands.iter().find_map(|command| match command {
            ctk_scene::DrawCmd::Popover { outline, .. } => Some(outline.rect.translate(origin.x, origin.y)),
            _ => None,
        }).expect("a menu pane");
        let ms = 1_000_000;
        for (from, to) in [(Rect::new(10., 0., 40., 30.), Rect::new(60., 0., 40., 30.)), (Rect::new(420., 0., 60., 30.), Rect::new(60., 0., 40., 30.))] {
            let layer = Arc::new(MenuLayer::default());
            let (mut shell, _events, _ui_rx, comp_rx) = test_shell(layer.clone());
            let mut tracker = crate::compositor::PopupSlotTracker::new();
            let mut menus = PopupStack::<u8, ()>::new();
            menus.set_viewport(Rect::new(0., 0., 1200., 800.));
            menus.open_menu(1, "File".into(), rows(&["New", "Open", "Save"]), from, &style, 0);
            let (mut built, mut shown, mut panes, mut switched) = (None::<ctk::PopupSurfaceSpec>, None, Vec::new(), false);
            for (frame, now) in (0..).map(|frame| (frame, 500 * ms + frame * 16_666_667)) {
                if now >= 600 * ms && !std::mem::replace(&mut switched, true) {
                    menus.open_menu(2, "Edit".into(), rows(&["Undo", "Redo", "Cut", "Copy", "Paste", "Paste Special"]), to, &style, now);
                }
                let moving = menus.step_motion(now);
                let spec = menus.surface_spec(PopupSlot::Menu, 1., || 0).expect("the menu stays open");
                let scene = Arc::new(menus.surface_scene(PopupSlot::Menu, DefaultClass, 1., &theme).unwrap());
                let [x, y] = spec.placed_origin.unwrap();
                let wanted = pane(&scene, Rect::new(x, y, 0., 0.));
                if built.is_none_or(|prior| spec.surface_changed(&prior)) {
                    shell.open_popup(PopupOpenSpec {
                        input_region: Some(scene.hit_regions.clone()), slot: PopupSlot::Menu, generation: spec.id, anchor_rect: spec.anchor_rect,
                        placed_origin: spec.placed_origin, logical_size: spec.logical_size, grab: spec.grab, opened_input_ns: spec.opened_input_ns,
                    }, 1.);
                }
                if built.is_none_or(|prior| spec.content_changed(&prior)) { tracker.on_scene(spec.id, scene, 0); }
                built = Some(spec);
                for message in comp_rx.try_iter() {
                    if let CompMsg::PopupConfigure { generation, serial, ack, logical_size, scale, opened_input_ns, .. } = message {
                        tracker.on_configure(generation, crate::compositor::PendingPopupConfigure { serial, ack, logical_size, scale, opened_input_ns });
                    }
                }
                let warming = frame == 6;
                if !warming && let Some(prepared) = tracker.prepare_render(false) {
                    if let Some(configure) = &prepared.configure { configure.ack.ack(configure.serial, configure.logical_size); }
                    tracker.finish_render(&prepared);
                    shown = Some((prepared.scene.clone(), wanted));
                }
                let placed = layer.0.lock().unwrap().expect("the menu is placed once its first frame is presented");
                let (scene, presented) = shown.clone().expect("a presented menu frame");
                let size = scene.display_list.viewport;
                assert_eq!([size.width, size.height], [placed.width, placed.height], "frame {frame}: the layer shows content drawn for its placement");
                assert_eq!(pane(&scene, placed), presented, "frame {frame}: the layer shows the pane of the last presented frame where it was built");
                if !warming { assert_eq!(presented, wanted, "frame {frame}: a presented frame shows the pane the UI built for it"); }
                if panes.last() != Some(&presented) { panes.push(presented); }
                if !moving && switched { break; }
            }
            assert!(panes.len() > 3, "the pane slides from the old menu to the new one: {panes:?}");
        }
    }

    #[test]
    fn a_touch_frame_reaches_content_as_one_batch_with_every_coalesced_sample_in_time_order() {
        let (mut shell, events, _ui_rx, _comp_rx) = test_shell(Arc::new(MenuLayer::default()));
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
        let (mut shell, _events, ui_rx, _comp_rx) = test_shell(Arc::new(MenuLayer::default()));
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
