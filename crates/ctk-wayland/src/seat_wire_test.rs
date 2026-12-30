use super::*;
use ctk_runtime::linux::EventFdLoopWaker;
use std::{io::Read, os::unix::net::UnixStream, time::Duration};
use wayland_client::protocol::{wl_callback, wl_compositor, wl_display, wl_subcompositor};
use wayland_protocols::wp::tablet::zv2::client::{zwp_tablet_manager_v2, zwp_tablet_seat_v2, zwp_tablet_tool_v2, zwp_tablet_v2};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1;
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1;

const GLOBALS: [&str; 3] = ["wl_compositor", "xdg_wm_base", "wl_seat"];
const VERSIONS: [u32; 3] = [6, 6, 9];
const TABLET_GLOBAL: u32 = 9;
const OUTPUT_GLOBALS: [(u32, &str, u32); 2] = [(10, "wl_output", 4), (11, "zxdg_output_manager_v1", 3)];
const FRAME_GLOBALS: [(u32, &str, u32); 3] = [(12, "wl_subcompositor", 1), (13, "wp_viewporter", 1), (14, "wl_shm", 1)];
const ACTIVATION_GLOBAL: u32 = 15;
const TEXT_INPUT_GLOBAL: u32 = 16;

struct SeatServer {
    socket: UnixStream,
    unsent: Vec<u8>,
    registry: u32,
    globals: [u32; 4],
    color_version: Option<u32>,
    tablet_manager: Option<u32>,
    activation: Option<u32>,
    text_input_manager: Option<u32>,
    output: Option<[u32; 2]>,
    output_id: u32,
    xdg_output_manager: u32,
    frame: bool,
    subcompositor: u32,
    slices: Vec<u32>,
    surface: u32,
    devices: [u32; 3],
    created: Vec<u32>,
    released: Vec<u32>,
}

impl SeatServer {
    fn new(socket: UnixStream) -> Self {
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        Self { socket, unsent: Vec::new(), registry: 0, globals: [0; 4], color_version: None, tablet_manager: None, activation: None, text_input_manager: None, output: None, output_id: 0, xdg_output_manager: 0, frame: false, subcompositor: 0, slices: Vec::new(), surface: 0, devices: [0; 3], created: Vec::new(), released: Vec::new() }
    }

    fn event(&mut self, object: u32, opcode: u16, args: &[u32]) {
        let size = (2 + args.len()) as u32 * 4;
        let words = [object, size << 16 | u32::from(opcode)];
        for word in words.iter().chain(args) {
            self.unsent.extend(word.to_ne_bytes());
        }
    }

    fn flush(&mut self) {
        self.socket.write_all(&std::mem::take(&mut self.unsent)).unwrap();
    }

    fn announce_globals(&mut self) {
        let globals = GLOBALS.into_iter().zip(VERSIONS).chain(self.color_version.map(|v| ("wp_color_manager_v1", v)));
        let tablet = self.tablet_manager.map(|_| (TABLET_GLOBAL, "zwp_tablet_manager_v2", 1));
        let activation = self.activation.map(|_| (ACTIVATION_GLOBAL, "xdg_activation_v1", 1));
        let text_input = self.text_input_manager.map(|_| (TEXT_INPUT_GLOBAL, "zwp_text_input_manager_v3", 1));
        let outputs = self.output.map(|_| OUTPUT_GLOBALS).into_iter().flatten();
        let frame = self.frame.then_some(FRAME_GLOBALS).into_iter().flatten();
        for (name, interface, version) in globals.enumerate().map(|(index, (interface, version))| (index as u32 + 1, interface, version)).chain(tablet).chain(activation).chain(text_input).chain(outputs).chain(frame) {
            let mut args = vec![name];
            args.extend(Self::string(interface));
            args.push(version);
            self.event(self.registry, wl_registry::EVT_GLOBAL_OPCODE, &args);
        }
    }

    fn string(text: &str) -> Vec<u32> {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        let mut args = vec![bytes.len() as u32];
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        args.extend(bytes.as_chunks::<4>().0.iter().copied().map(u32::from_ne_bytes));
        args
    }

    fn request(&mut self) -> (u32, u16, Vec<u32>) {
        self.flush();
        let mut header = [0; 8];
        self.socket.read_exact(&mut header).unwrap();
        let object = u32::from_ne_bytes(header[..4].try_into().unwrap());
        let word = u32::from_ne_bytes(header[4..].try_into().unwrap());
        let opcode = word as u16;
        let mut bytes = vec![0; (word >> 16) as usize - 8];
        self.socket.read_exact(&mut bytes).unwrap();
        let args: Vec<_> = bytes.as_chunks::<4>().0.iter().copied().map(u32::from_ne_bytes).collect();
        if object == 1 {
            match opcode {
                wl_display::REQ_GET_REGISTRY_OPCODE => { self.registry = args[0]; self.announce_globals(); }
                wl_display::REQ_SYNC_OPCODE => self.event(args[0], wl_callback::EVT_DONE_OPCODE, &[0]),
                _ => panic!("unexpected wl_display request {opcode}"),
            }
        } else if object == self.registry && opcode == wl_registry::REQ_BIND_OPCODE && args[0] == TABLET_GLOBAL {
            self.tablet_manager = args.last().copied();
        } else if object == self.registry && opcode == wl_registry::REQ_BIND_OPCODE && args[0] == ACTIVATION_GLOBAL {
            self.activation = args.last().copied();
        } else if object == self.registry && opcode == wl_registry::REQ_BIND_OPCODE && args[0] == TEXT_INPUT_GLOBAL {
            self.text_input_manager = args.last().copied();
        } else if object == self.registry && opcode == wl_registry::REQ_BIND_OPCODE && OUTPUT_GLOBALS.iter().any(|global| global.0 == args[0]) {
            if args[0] == OUTPUT_GLOBALS[0].0 { self.output_id = *args.last().unwrap(); }
            if args[0] == OUTPUT_GLOBALS[1].0 { self.xdg_output_manager = *args.last().unwrap(); }
        } else if object == self.registry && opcode == wl_registry::REQ_BIND_OPCODE && FRAME_GLOBALS.iter().any(|global| global.0 == args[0]) {
            if args[0] == FRAME_GLOBALS[0].0 { self.subcompositor = *args.last().unwrap(); }
        } else if object == self.subcompositor && opcode == wl_subcompositor::REQ_GET_SUBSURFACE_OPCODE {
            self.slices.push(args[1]);
        } else if object == self.xdg_output_manager && opcode == zxdg_output_manager_v1::REQ_GET_XDG_OUTPUT_OPCODE {
            self.event(args[0], zxdg_output_v1::EVT_LOGICAL_SIZE_OPCODE, &self.output.unwrap());
        } else if object == self.registry && opcode == wl_registry::REQ_BIND_OPCODE {
            let global = args[0] as usize - 1;
            self.globals[global] = *args.last().unwrap();
            if GLOBALS.get(global) == Some(&"wl_seat") { self.capabilities(wl_seat::Capability::all().bits()); }
        } else if object == self.globals[0] && opcode == wl_compositor::REQ_CREATE_SURFACE_OPCODE && self.surface == 0 {
            self.surface = args[0];
        } else if object == self.globals[2] {
            let i = match opcode {
                wl_seat::REQ_GET_POINTER_OPCODE => 0,
                wl_seat::REQ_GET_KEYBOARD_OPCODE => 1,
                wl_seat::REQ_GET_TOUCH_OPCODE => 2,
                _ => panic!("unexpected wl_seat request {opcode}"),
            };
            self.devices[i] = args[0];
            self.created.push(args[0]);
        } else if let Some(i) = self.devices.iter().position(|&id| id == object) {
            let release = [wl_pointer::REQ_RELEASE_OPCODE, wl_keyboard::REQ_RELEASE_OPCODE, wl_touch::REQ_RELEASE_OPCODE];
            if opcode == release[i] {
                self.released.push(object);
                self.devices[i] = 0;
            }
        }
        (object, opcode, args)
    }

    fn wait_request(&mut self, target: u32, request: u16) -> Vec<u32> {
        loop {
            let (object, opcode, args) = self.request();
            if object == target && opcode == request { return args; }
        }
    }

    fn capabilities(&mut self, mask: u32) {
        self.event(self.globals[2], wl_seat::EVT_CAPABILITIES_OPCODE, &[mask]);
    }

    fn roundtrip(&mut self, serial: u32) {
        self.requests_until_pong(serial, 0, 0);
    }

    fn requests_until_pong(&mut self, serial: u32, target: u32, request: u16) -> Vec<Vec<u32>> {
        self.event(self.globals[1], xdg_wm_base::EVT_PING_OPCODE, &[serial]);
        let mut requests = Vec::new();
        loop {
            let (object, opcode, args) = self.request();
            if object == target && opcode == request { requests.push(args); }
            else if object == self.globals[1] && opcode == xdg_wm_base::REQ_PONG_OPCODE {
                assert_eq!(args, [serial]);
                break requests;
            }
        }
    }

    fn pointer_down(&mut self, serial: u32) {
        self.event(self.devices[0], wl_pointer::EVT_ENTER_OPCODE, &[serial, self.surface, 100 << 8, 100 << 8]);
        self.event(self.devices[0], wl_pointer::EVT_BUTTON_OPCODE, &[serial + 1, 100, 272, 1]);
        self.event(self.devices[0], wl_pointer::EVT_FRAME_OPCODE, &[]);
    }
}

struct Contacts(mpsc::Sender<PointerPhase>, mpsc::Sender<InputTimestamp>);
impl ContentEventSink for Contacts {
    fn on_content_event(&self, event: RoutedContentEvent) {
        match event {
            RoutedContentEvent::Touch(contacts) => for contact in contacts {
                self.1.send(contact.time).unwrap();
                self.0.send(contact.phase).unwrap();
            },
            RoutedContentEvent::Pointer { phase, .. } => self.0.send(phase).unwrap(),
            _ => {}
        }
    }
}

struct WireShell {
    shared: Arc<RuntimeCore>,
    comp_rx: mpsc::Receiver<CompMsg>,
    ui_rx: mpsc::Receiver<ShellUiMsg>,
    ready_rx: mpsc::Receiver<Result<ShellReady<WaylandEmbeddedSurface>, String>>,
    shell: std::thread::JoinHandle<Result<(), String>>,
}

impl WireShell {
    fn present_menu(&self, generation: u64, rect: ctk_scene::Rect) {
        let mut regions = (*self.shared.ui.presented_hits().regions).clone();
        regions.4 = Some(ctk_scene::PresentedMenu {
            generation,
            panes: vec![ctk_scene::PresentedMenuPane {
                id: generation,
                rows_id: generation,
                outline: ctk_scene::PopupOutline::rectangular(rect),
                rows: vec![].into(),
            }].into(),
        });
        let regions = regions.with_surfaces(
            std::sync::Arc::from([ctk_scene::SurfaceEntry {
                id: ctk_scene::SurfaceId::menu(generation),
                parent: None,
                preset: ctk_scene::SurfacePreset::POPUP_MODAL,
                steered_by: ctk_scene::SteerKeys::EMPTY,
            }]),
            8.0,
        );
        self.shared.ui.set_hit_regions(regions);
    }
}

fn wire_shell(conn: Connection, sink: Arc<dyn ContentEventSink>) -> WireShell { launched_wire_shell(conn, sink, Launches::new(None)) }

fn launched_wire_shell(conn: Connection, sink: Arc<dyn ContentEventSink>, launches: Launches) -> WireShell {
    let (ui_tx, ui_rx) = mpsc::channel();
    let (comp_tx, comp_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (bind_tx, bind_rx) = mpsc::channel();
    bind_tx.send(sink).unwrap();
    let shared = Arc::new(RuntimeCore::default());
    let shell_shared = Arc::clone(&shared);
    let shell = std::thread::spawn(move || run_shell(conn, ShellLaunchConfig {
        app_id: "ctk.wire-test".into(), title: String::new(), initial_size: [600, 500], min_size: [200, 200],
    }, launches, shell_shared, CompSender::new(comp_tx, Arc::new(EventFdLoopWaker::new().unwrap())),
       ShellUiSender::from_channel(ui_tx), ready_tx, bind_rx));

    WireShell { shared, comp_rx, ui_rx, ready_rx, shell }
}

#[path = "color_wire_test.rs"]
mod color_wire_test;

#[test]
fn readded_seat_capabilities_restore_native_input_after_cancelling_contacts() {
    let (client, server) = UnixStream::pair().unwrap();
    let conn = Connection::from_socket(client).unwrap();
    let mut server = SeatServer::new(server);
    let (content_tx, content_rx) = mpsc::channel();
    let (time_tx, time_rx) = mpsc::channel();
    let WireShell { ui_rx, ready_rx, shell, .. } = wire_shell(conn, Arc::new(Contacts(content_tx, time_tx)));

    while server.devices.contains(&0) { server.request(); }
    let ready = ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let first = server.devices;
    server.capabilities(wl_seat::Capability::all().bits());
    server.pointer_down(10);
    server.roundtrip(20);
    assert_eq!(content_rx.try_iter().collect::<Vec<_>>(), [PointerPhase::Down]);
    assert_eq!(server.created.len(), 3);

    server.capabilities(0);
    server.roundtrip(30);
    server.released.sort_unstable();
    let mut expected = first;
    expected.sort_unstable();
    let contacts_on_removal: Vec<_> = content_rx.try_iter().collect();
    server.capabilities(wl_seat::Capability::all().bits());
    server.roundtrip(40);
    assert_eq!((server.released.as_slice(), server.created.len()), (expected.as_slice(), 6),
        "removing and restoring capabilities must replace every input device");
    assert_eq!(contacts_on_removal, [PointerPhase::Cancel]);
    assert!(server.devices.iter().all(|id| *id != 0 && !first.contains(id)));
    server.pointer_down(50);
    server.event(server.devices[0], wl_pointer::EVT_BUTTON_OPCODE, &[52, 101, 272, 0]);
    server.event(server.devices[0], wl_pointer::EVT_FRAME_OPCODE, &[]);
    server.event(server.devices[1], wl_keyboard::EVT_ENTER_OPCODE, &[53, server.surface, 0]);
    server.event(server.devices[1], wl_keyboard::EVT_KEY_OPCODE, &[53, 102, 1, 1]);
    let foreign_epoch = (monotonic_ns() / 1_000_000) as u32 ^ (1 << 31);
    server.event(server.devices[2], wl_touch::EVT_DOWN_OPCODE, &[54, foreign_epoch, server.surface, 3, 100 << 8, 100 << 8]);
    server.roundtrip(56);
    server.event(server.devices[2], wl_touch::EVT_UP_OPCODE, &[55, foreign_epoch, 3]);
    server.event(server.devices[2], wl_touch::EVT_FRAME_OPCODE, &[]);
    server.roundtrip(60);
    assert_eq!(content_rx.try_iter().collect::<Vec<_>>(), [PointerPhase::Down, PointerPhase::Up, PointerPhase::Down, PointerPhase::Up]);
    let times: Vec<_> = time_rx.try_iter().collect();
    assert_eq!(times.len(), 2);
    assert!(times[1].receipt_ns > times[0].receipt_ns);
    assert_eq!(times[1].event_ns, times[0].event_ns, "two seat records in one device millisecond");
    assert!(ui_rx.try_iter().any(|msg| matches!(msg, ShellUiMsg::Key {
        key: ctk::KeyEvent::Press { key: KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, .. }, .. }, ..
    })));
    ready.shell.send(ShellCmd::CloseWindow);
    shell.join().unwrap().unwrap();
}

#[test]
fn a_pointer_leave_during_a_press_ends_its_capture_and_the_later_release_reaches_nothing() {
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    let (content_tx, content_rx) = mpsc::channel();
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(Contacts(content_tx, mpsc::channel().0)));
    while server.devices.contains(&0) { server.request(); }
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    server.pointer_down(10);
    server.roundtrip(12);
    server.event(server.devices[0], wl_pointer::EVT_LEAVE_OPCODE, &[13, server.surface]);
    server.event(server.devices[0], wl_pointer::EVT_FRAME_OPCODE, &[]);
    server.roundtrip(14);
    assert_eq!(content_rx.try_iter().collect::<Vec<_>>(), [PointerPhase::Down, PointerPhase::Cancel],
        "the compositor took the pointer mid-press, so the stroke is cancelled");
    server.event(server.devices[0], wl_pointer::EVT_ENTER_OPCODE, &[15, server.surface, 100 << 8, 100 << 8]);
    server.event(server.devices[0], wl_pointer::EVT_BUTTON_OPCODE, &[16, 200, 272, 0]);
    server.event(server.devices[0], wl_pointer::EVT_FRAME_OPCODE, &[]);
    server.roundtrip(17);
    assert!(content_rx.try_iter().all(|phase| phase != PointerPhase::Up), "the release after the grab ended reaches nothing");
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

struct TouchFrames(mpsc::Sender<Vec<(PointerPhase, [f32; 2])>>);
impl ContentEventSink for TouchFrames {
    fn on_content_event(&self, event: RoutedContentEvent) {
        if let RoutedContentEvent::Touch(contacts) = event {
            self.0.send(contacts.iter().map(|contact| (contact.phase, contact.position_physical)).collect()).unwrap();
        }
    }
}

#[test]
fn fingers_moving_in_one_touch_frame_reach_the_canvas_together() {
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    let (frame_tx, frame_rx) = mpsc::channel();
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(TouchFrames(frame_tx)));
    while server.devices.contains(&0) { server.request(); }
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let touch = server.devices[2];
    let ms = (monotonic_ns() / 1_000_000) as u32;
    server.event(touch, wl_touch::EVT_DOWN_OPCODE, &[1, ms, server.surface, 0, 200 << 8, 200 << 8]);
    server.event(touch, wl_touch::EVT_DOWN_OPCODE, &[2, ms, server.surface, 1, 300 << 8, 200 << 8]);
    server.event(touch, wl_touch::EVT_FRAME_OPCODE, &[]);
    server.event(touch, wl_touch::EVT_MOTION_OPCODE, &[ms + 8, 0, 190 << 8, 200 << 8]);
    server.event(touch, wl_touch::EVT_MOTION_OPCODE, &[ms + 8, 1, 310 << 8, 200 << 8]);
    server.event(touch, wl_touch::EVT_FRAME_OPCODE, &[]);
    server.roundtrip(4);
    assert_eq!(frame_rx.try_iter().collect::<Vec<_>>(), [
        vec![(PointerPhase::Down, [200., 200.]), (PointerPhase::Down, [300., 200.])],
        vec![(PointerPhase::Move, [190., 200.]), (PointerPhase::Move, [310., 200.])],
    ]);
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

#[test]
fn a_finger_lift_without_a_touch_frame_reaches_the_canvas_when_its_dispatch_batch_ends() {
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    let (frame_tx, frame_rx) = mpsc::channel();
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(TouchFrames(frame_tx)));
    while server.devices.contains(&0) { server.request(); }
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let touch = server.devices[2];
    let ms = (monotonic_ns() / 1_000_000) as u32;
    server.event(touch, wl_touch::EVT_DOWN_OPCODE, &[1, ms, server.surface, 0, 200 << 8, 200 << 8]);
    server.event(touch, wl_touch::EVT_FRAME_OPCODE, &[]);
    server.event(touch, wl_touch::EVT_UP_OPCODE, &[2, ms + 30, 0]);
    server.flush();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut phases = Vec::new();
    while phases.len() < 2 && std::time::Instant::now() < deadline {
        phases.extend(frame_rx.recv_timeout(Duration::from_millis(50)).into_iter().flatten().map(|(phase, _)| phase));
    }
    assert_eq!(phases, [PointerPhase::Down, PointerPhase::Up], "Mutter ends a lift without wl_touch.frame; it must not wait for later input");
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

struct Sources(mpsc::Sender<&'static str>);
impl ContentEventSink for Sources {
    fn on_content_event(&self, event: RoutedContentEvent) {
        match event {
            RoutedContentEvent::Touch(_) => self.0.send("touch").unwrap(),
            RoutedContentEvent::Pointer { phase: PointerPhase::Down, .. } => self.0.send("mouse").unwrap(),
            _ => {}
        }
    }
}

#[test]
fn a_mouse_press_after_a_touch_down_waits_for_the_touch_that_came_first() {
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    let (order_tx, order_rx) = mpsc::channel();
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(Sources(order_tx)));
    while server.devices.contains(&0) { server.request(); }
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let ms = (monotonic_ns() / 1_000_000) as u32;
    server.event(server.devices[2], wl_touch::EVT_DOWN_OPCODE, &[1, ms, server.surface, 0, 200 << 8, 200 << 8]);
    server.pointer_down(10);
    server.event(server.devices[2], wl_touch::EVT_FRAME_OPCODE, &[]);
    server.roundtrip(3);
    assert_eq!(order_rx.try_iter().collect::<Vec<_>>(), ["touch", "mouse"], "input reaches the canvas in arrival order across devices");
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

#[test]
fn a_secondary_press_after_a_touch_down_on_chrome_waits_for_the_touch_that_came_first() {
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(Sources(mpsc::channel().0)));
    while server.devices.contains(&0) { server.request(); }
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let mut chrome = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
    chrome.push(ctk_scene::Rect::new(0.0, 0.0, 300.0, 400.0), true, None);
    shell.shared.ui.set_hit_regions(chrome.build());
    let ms = (monotonic_ns() / 1_000_000) as u32;
    server.event(server.devices[0], wl_pointer::EVT_ENTER_OPCODE, &[20, server.surface, 100 << 8, 100 << 8]);
    server.event(server.devices[0], wl_pointer::EVT_FRAME_OPCODE, &[]);
    server.event(server.devices[2], wl_touch::EVT_DOWN_OPCODE, &[21, ms, server.surface, 0, 120 << 8, 120 << 8]);
    server.event(server.devices[0], wl_pointer::EVT_BUTTON_OPCODE, &[22, ms + 1, 273, 1]);
    server.event(server.devices[0], wl_pointer::EVT_FRAME_OPCODE, &[]);
    server.event(server.devices[2], wl_touch::EVT_FRAME_OPCODE, &[]);
    server.roundtrip(23);
    let order: Vec<_> = shell.ui_rx.try_iter().filter_map(|msg| match msg {
        ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { .. }, .. } => Some("touch"),
        ShellUiMsg::PointerSecondary { .. } => Some("secondary"),
        _ => None,
    }).collect();
    assert_eq!(order, ["touch", "secondary"], "the earlier touch reaches the chrome before the later secondary press");
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

#[test]
fn removing_pointer_and_touch_together_drops_a_tap_whose_frame_never_ended() {
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    let (order_tx, order_rx) = mpsc::channel();
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(Sources(order_tx)));
    while server.devices.contains(&0) { server.request(); }
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let ms = (monotonic_ns() / 1_000_000) as u32;
    server.event(server.devices[2], wl_touch::EVT_DOWN_OPCODE, &[30, ms, server.surface, 0, 400 << 8, 200 << 8]);
    server.event(server.devices[2], wl_touch::EVT_UP_OPCODE, &[31, ms + 1, 0]);
    server.capabilities(2);
    server.roundtrip(32);
    assert!(order_rx.try_iter().all(|source| source != "touch"), "a lost touch device never delivers its unfinished frame");
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

#[test]
fn keyboard_repeat_info_between_two_finger_moves_keeps_them_in_one_frame() {
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    let (frame_tx, frame_rx) = mpsc::channel();
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(TouchFrames(frame_tx)));
    while server.devices.contains(&0) { server.request(); }
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let (touch, keyboard) = (server.devices[2], server.devices[1]);
    let ms = (monotonic_ns() / 1_000_000) as u32;
    server.event(touch, wl_touch::EVT_DOWN_OPCODE, &[1, ms, server.surface, 0, 200 << 8, 200 << 8]);
    server.event(touch, wl_touch::EVT_DOWN_OPCODE, &[2, ms, server.surface, 1, 300 << 8, 200 << 8]);
    server.event(touch, wl_touch::EVT_FRAME_OPCODE, &[]);
    server.event(touch, wl_touch::EVT_MOTION_OPCODE, &[ms + 8, 0, 190 << 8, 200 << 8]);
    server.event(keyboard, wl_keyboard::EVT_REPEAT_INFO_OPCODE, &[25, 600]);
    server.event(touch, wl_touch::EVT_MOTION_OPCODE, &[ms + 8, 1, 310 << 8, 200 << 8]);
    server.event(touch, wl_touch::EVT_FRAME_OPCODE, &[]);
    server.roundtrip(3);
    assert_eq!(frame_rx.try_iter().collect::<Vec<_>>(), [
        vec![(PointerPhase::Down, [200., 200.]), (PointerPhase::Down, [300., 200.])],
        vec![(PointerPhase::Move, [190., 200.]), (PointerPhase::Move, [310., 200.])],
    ], "keyboard metadata is not input and never splits a touch frame");
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

#[test]
fn keyboard_repeat_info_before_seat_removal_still_drops_an_unframed_tap() {
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    let (order_tx, order_rx) = mpsc::channel();
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(Sources(order_tx)));
    while server.devices.contains(&0) { server.request(); }
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let ms = (monotonic_ns() / 1_000_000) as u32;
    server.event(server.devices[2], wl_touch::EVT_DOWN_OPCODE, &[40, ms, server.surface, 0, 400 << 8, 200 << 8]);
    server.event(server.devices[2], wl_touch::EVT_UP_OPCODE, &[41, ms + 1, 0]);
    server.event(server.devices[1], wl_keyboard::EVT_REPEAT_INFO_OPCODE, &[25, 600]);
    server.capabilities(2);
    server.roundtrip(42);
    assert!(order_rx.try_iter().all(|source| source != "touch"), "keyboard metadata does not deliver a tap whose touch device is gone");
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}


struct PopupShell {
    server: SeatServer,
    shell: WireShell,
    ready: ShellReady<WaylandEmbeddedSurface>,
    top: u32,
    surfaces: Vec<u32>,
    canvas: mpsc::Receiver<&'static str>,
}

impl PopupShell {
    fn new() -> Self {
        let (client, socket) = UnixStream::pair().unwrap();
        let mut server = SeatServer::new(socket);
        let (canvas_tx, canvas) = mpsc::channel();
        let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(Sources(canvas_tx)));
        let mut surfaces = Vec::new();
        let xdg = loop {
            let (object, opcode, args) = server.request();
            if object == server.globals[0] && opcode == wl_compositor::REQ_CREATE_SURFACE_OPCODE { surfaces.push(args[0]); }
            if object == server.globals[1] && opcode == xdg_wm_base::REQ_GET_XDG_SURFACE_OPCODE { break args[0]; }
        };
        let top = server.wait_request(xdg, xdg_surface::REQ_GET_TOPLEVEL_OPCODE)[0];
        while server.devices.contains(&0) { server.request(); }
        let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        server.event(top, xdg_toplevel::EVT_CONFIGURE_OPCODE, &[600, 500, 0]);
        server.event(xdg, xdg_surface::EVT_CONFIGURE_OPCODE, &[100]);
        server.roundtrip(101);
        Self { server, shell, ready, top, surfaces, canvas }
    }

    fn surface(&self, slot: PopupSlot) -> u32 {
        let PopupSlot::Tooltip = slot;
        self.surfaces[1]
    }

    fn open(&mut self, slot: PopupSlot, generation: u64) {
        self.ready.shell.send(ShellCmd::OpenPopup(PopupOpenSpec {
            slot, generation, grab: false, input_region: None, placed_origin: Some([60., 60.]),
            logical_size: [120, 120], anchor_rect: ctk_scene::Rect::new(50., 50., 10., 10.), opened_input_ns: 1000,
        }));
    }

    fn role(&mut self) -> u32 {
        self.server.wait_request(self.server.globals[1], xdg_wm_base::REQ_GET_XDG_SURFACE_OPCODE)[1]
    }

    fn reopen_waits_for_the_compositor(&mut self, slot: PopupSlot, closed: u64, generation: u64) {
        use wayland_client::protocol::wl_surface;
        let surface = self.surface(slot);
        self.open(slot, generation);
        self.ready.shell.send(ShellCmd::SetTitle(ctk_runtime::state::WindowTitle { text: "barrier".into(), edited: false }));
        let mut early = Vec::new();
        loop {
            let (object, opcode, args) = self.server.request();
            if object == self.server.globals[1] && opcode == xdg_wm_base::REQ_GET_XDG_SURFACE_OPCODE { early.push(args[1]); }
            if object == self.top && opcode == xdg_toplevel::REQ_SET_TITLE_OPCODE { break; }
        }
        assert!(!early.contains(&surface), "the {slot:?} surface took a new role while the compositor could still present to it");
        let retired = self.shell.comp_rx.try_iter().find_map(|msg| match msg {
            CompMsg::PopupClose { slot: closed_slot, generation } if closed_slot == slot => Some(generation),
            _ => None,
        });
        assert_eq!(retired, Some(closed));
        self.ready.compositor.popup_closed(slot, closed);
        let mut cleared = Vec::new();
        let remapped = loop {
            let (object, opcode, args) = self.server.request();
            if object == surface && matches!(opcode, wl_surface::REQ_ATTACH_OPCODE | wl_surface::REQ_COMMIT_OPCODE) {
                cleared.push((opcode, args.first().copied()));
            }
            if object == self.server.globals[1] && opcode == xdg_wm_base::REQ_GET_XDG_SURFACE_OPCODE { break args[1]; }
        };
        assert_eq!(remapped, surface);
        assert_eq!(cleared[..2], [(wl_surface::REQ_ATTACH_OPCODE, Some(0)), (wl_surface::REQ_COMMIT_OPCODE, None)],
            "the compositor detaches the {slot:?} surface's buffer before the shell gives it a new role");
    }

    fn close(self) {
        self.ready.shell.send(ShellCmd::CloseWindow);
        self.shell.shell.join().unwrap().unwrap();
    }
}

#[test]
fn a_reopened_popup_takes_its_role_only_after_the_compositor_clears_the_slot_surface() {
    let mut popups = PopupShell::new();
    popups.open(PopupSlot::Tooltip, 3);
    assert_eq!(popups.role(), popups.surface(PopupSlot::Tooltip));
    popups.reopen_waits_for_the_compositor(PopupSlot::Tooltip, 3, 4);
    popups.close();
}

#[test]
fn a_window_that_fills_the_monitor_asks_to_be_maximized_before_its_first_commit() {
    use wayland_client::protocol::wl_surface;
    for (output, maximized) in [([600, 500], true), ([1440, 900], false)] {
        let (client, socket) = UnixStream::pair().unwrap();
        let mut server = SeatServer::new(socket);
        server.output = Some(output);
        let (contact_tx, _) = mpsc::channel();
        let (time_tx, _) = mpsc::channel();
        let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(Contacts(contact_tx, time_tx)));
        let (mut top, mut order) = (0, Vec::new());
        let xdg = loop {
            let (object, opcode, args) = server.request();
            if object == server.globals[1] && opcode == xdg_wm_base::REQ_GET_XDG_SURFACE_OPCODE { break args[0]; }
        };
        loop {
            let (object, opcode, args) = server.request();
            match (object, opcode) {
                (object, xdg_surface::REQ_GET_TOPLEVEL_OPCODE) if object == xdg => { top = args[0]; order.push("role"); }
                (object, xdg_toplevel::REQ_SET_MAXIMIZED_OPCODE) if object == top => order.push("maximize"),
                (object, wl_surface::REQ_ATTACH_OPCODE) if object == server.surface => order.push("buffer"),
                (object, wl_surface::REQ_COMMIT_OPCODE) if object == server.surface => { order.push("commit"); break; }
                _ => {}
            }
        }
        assert_eq!(order, if maximized { vec!["role", "maximize", "commit"] } else { vec!["role", "commit"] }, "{output:?}");
        let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        let states: &[u32] = if maximized { &[4, xdg_toplevel::State::Maximized as u32] } else { &[0] };
        server.event(top, xdg_toplevel::EVT_CONFIGURE_OPCODE, &[[600, 500].as_slice(), states].concat());
        server.event(xdg, xdg_surface::EVT_CONFIGURE_OPCODE, &[7]);
        server.roundtrip(8);
        let configure = shell.comp_rx.try_iter().find_map(|msg| match msg { CompMsg::Configure(configure) => Some(configure), _ => None }).unwrap();
        assert_eq!((configure.serial, configure.chrome.maximized), (7, maximized), "the first buffer acks the configure that carries the state");
        ready.shell.send(ShellCmd::CloseWindow);
        shell.shell.join().unwrap().unwrap();
    }
}

struct PenTrail(mpsc::Sender<(PenPhase, [f32; 2])>);
impl ContentEventSink for PenTrail {
    fn on_content_event(&self, event: RoutedContentEvent) {
        if let RoutedContentEvent::Contact { batch, .. } = event { self.0.send((batch.last().phase, batch.last().position)).unwrap(); }
    }
}

struct FrameShell {
    server: SeatServer,
    shell: WireShell,
    ready: ShellReady<WaylandEmbeddedSurface>,
    xdg: u32,
    top: u32,
    pen_ms: u32,
}

impl FrameShell {
    const TABLET: u32 = 0xff00_0000;
    const TOOL: u32 = 0xff00_0001;
    const SNAPPED_LEFT: [xdg_toplevel::State; 3] = [xdg_toplevel::State::TiledLeft, xdg_toplevel::State::TiledTop, xdg_toplevel::State::TiledBottom];

    fn new(frame: bool, sink: Arc<dyn ContentEventSink>) -> Self {
        let (client, socket) = UnixStream::pair().unwrap();
        let mut server = SeatServer::new(socket);
        server.frame = frame;
        server.tablet_manager = Some(0);
        let shell = wire_shell(Connection::from_socket(client).unwrap(), sink);
        let (mut xdg, mut top, mut tablet_seat) = (0, 0, 0);
        while server.devices.contains(&0) || top == 0 || tablet_seat == 0 || (frame && server.slices.len() < 8) {
            let (object, opcode, args) = server.request();
            if object == server.globals[1] && opcode == xdg_wm_base::REQ_GET_XDG_SURFACE_OPCODE { xdg = args[0]; }
            if object == xdg && opcode == xdg_surface::REQ_GET_TOPLEVEL_OPCODE { top = args[0]; }
            if Some(object) == server.tablet_manager && opcode == zwp_tablet_manager_v2::REQ_GET_TABLET_SEAT_OPCODE { tablet_seat = args[0]; }
        }
        let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        server.event(tablet_seat, zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE, &[Self::TABLET]);
        server.event(Self::TABLET, zwp_tablet_v2::EVT_DONE_OPCODE, &[]);
        server.event(tablet_seat, zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE, &[Self::TOOL]);
        server.event(Self::TOOL, zwp_tablet_tool_v2::EVT_TYPE_OPCODE, &[0x140]);
        server.event(Self::TOOL, zwp_tablet_tool_v2::EVT_DONE_OPCODE, &[]);
        let mut window = Self { server, shell, ready, xdg, top, pen_ms: 0 };
        window.configure(7, [600, 500], &[]);
        window
    }

    fn configure(&mut self, serial: u32, [w, h]: [u32; 2], states: &[xdg_toplevel::State]) {
        let states: Vec<_> = states.iter().map(|&state| state as u32).collect();
        self.server.event(self.top, xdg_toplevel::EVT_CONFIGURE_OPCODE, &[&[w, h, states.len() as u32 * 4], states.as_slice()].concat());
        self.server.event(self.xdg, xdg_surface::EVT_CONFIGURE_OPCODE, &[serial]);
        self.server.roundtrip(serial + 1);
    }

    fn commit(&self, serial: u32, size: [u32; 2]) {
        self.ready.compositor.composed_configure_committer().unwrap()(serial, size);
    }

    fn cursor_and_resizes(&mut self) -> (CursorIcon, Vec<[u32; 2]>) {
        let resizes = self.server.requests_until_pong(90, self.top, xdg_toplevel::REQ_RESIZE_OPCODE);
        (*self.shell.shared.telemetry.current_cursor.lock().unwrap(), resizes.iter().map(|args| [args[1], args[2]]).collect())
    }

    fn pen(&mut self, opcode: u16, args: &[u32]) {
        self.pen_ms += 1;
        self.server.event(Self::TOOL, opcode, args);
        self.server.event(Self::TOOL, zwp_tablet_tool_v2::EVT_FRAME_OPCODE, &[self.pen_ms]);
    }

    fn pen_over(&mut self, surface: u32, [x, y]: [u32; 2]) {
        self.server.event(Self::TOOL, zwp_tablet_tool_v2::EVT_PROXIMITY_IN_OPCODE, &[80, Self::TABLET, surface]);
        self.pen(zwp_tablet_tool_v2::EVT_MOTION_OPCODE, &[x << 8, y << 8]);
    }

    fn pen_presses_on_slice(&mut self, slice: usize, [x, y]: [u32; 2]) -> (CursorIcon, Vec<[u32; 2]>) {
        self.pen_over(self.server.slices[slice], [x, y]);
        let (cursor, resizes) = self.cursor_and_resizes();
        assert!(resizes.is_empty(), "hovering resizes nothing");
        for pressed in [1, 0] { self.pen(zwp_tablet_tool_v2::EVT_BUTTON_OPCODE, &[81, 0x14c, pressed]); }
        self.pen(zwp_tablet_tool_v2::EVT_DOWN_OPCODE, &[82]);
        self.pen(zwp_tablet_tool_v2::EVT_MOTION_OPCODE, &[(x + 1) << 8, y << 8]);
        self.pen(zwp_tablet_tool_v2::EVT_UP_OPCODE, &[]);
        self.pen(zwp_tablet_tool_v2::EVT_DOWN_OPCODE, &[83]);
        self.pen(zwp_tablet_tool_v2::EVT_PROXIMITY_OUT_OPCODE, &[]);
        (cursor, self.cursor_and_resizes().1)
    }

    fn ui_input(&self) -> Vec<&'static str> {
        self.shell.ui_rx.try_iter().filter_map(|msg| match msg {
            ShellUiMsg::Pointer { .. } => Some("press"),
            ShellUiMsg::PointerSecondary { .. } => Some("secondary"),
            ShellUiMsg::PointerHover { .. } => Some("hover"),
            ShellUiMsg::PenButton { .. } => Some("side button"),
            ShellUiMsg::SurfacesDismissed { ids, .. }
                if ids.iter().any(|id| id.owner == ctk_scene::SurfaceOwner::Menu) => Some("menu dismissed"),
            _ => None,
        }).collect()
    }

    fn close(self) {
        self.ready.shell.send(ShellCmd::CloseWindow);
        self.shell.shell.join().unwrap().unwrap();
    }
}

#[test]
fn touches_and_clicks_on_the_window_shadow_resize_from_the_edge_they_are_outside_and_never_reach_the_canvas() {
    let (content_tx, content_rx) = mpsc::channel();
    let window = FrameShell::new(true, Arc::new(Contacts(content_tx, mpsc::channel().0)));
    window.commit(7, [600, 500]);
    let FrameShell { mut server, shell, ready, top, .. } = window;
    let resize = |server: &mut SeatServer| server.wait_request(top, xdg_toplevel::REQ_RESIZE_OPCODE);
    let (right, bottom_left) = (server.slices[5], server.slices[3]);
    let ms = (monotonic_ns() / 1_000_000) as u32;
    server.event(server.devices[2], wl_touch::EVT_DOWN_OPCODE, &[20, ms, right, 3, 6 << 8, 200 << 8]);
    server.event(server.devices[2], wl_touch::EVT_FRAME_OPCODE, &[]);
    assert_eq!(resize(&mut server), [server.globals[2], 20, ResizeEdge::Right as u32], "a finger 6px right of the window resizes its right edge");
    server.event(server.devices[0], wl_pointer::EVT_ENTER_OPCODE, &[30, bottom_left, 14 << 8, 18 << 8]);
    server.event(server.devices[0], wl_pointer::EVT_BUTTON_OPCODE, &[31, 100, 272, 1]);
    server.event(server.devices[0], wl_pointer::EVT_FRAME_OPCODE, &[]);
    assert_eq!(resize(&mut server), [server.globals[2], 31, ResizeEdge::BottomLeft as u32], "a click just outside the bottom-left corner resizes from that corner");
    server.roundtrip(40);
    assert_eq!(content_rx.try_iter().collect::<Vec<_>>(), [], "nothing on the shadow reaches the canvas");
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

#[test]
fn frame_strip_and_resize_edge_presses_dismiss_open_menus_and_consuming_editors_without_resizing() {
    let (content_tx, content_rx) = mpsc::channel();
    let window = FrameShell::new(true, Arc::new(Contacts(content_tx, mpsc::channel().0)));
    window.commit(7, [600, 500]);
    let FrameShell { mut server, shell, ready, top, .. } = window;

    let assert_no_resize = |server: &mut SeatServer, serial: u32| {
        assert_eq!(server.requests_until_pong(serial, top, xdg_toplevel::REQ_RESIZE_OPCODE), Vec::<Vec<u32>>::new(),
            "unexpected interactive resize while a consuming popup was open");
    };

    shell.present_menu(11, ctk_scene::Rect::new(100.0, 50.0, 140.0, 120.0));
    shell.ui_rx.try_iter().for_each(drop);

    let (right, bottom_left) = (server.slices[5], server.slices[3]);
    let (pointer, touch, main) = (server.devices[0], server.devices[2], server.surface);
    server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[30, bottom_left, 14 << 8, 18 << 8]);
    server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[31, 100, 272, 1]);
    server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
    server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[32, 110, 272, 0]);
    server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
    assert_no_resize(&mut server, 41);
    let msgs: Vec<_> = shell.ui_rx.try_iter().collect();
    assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.contains(&ctk_scene::SurfaceId::menu(11)))),
        "frame-strip mouse press must dismiss the open menu");

    let publish_editor = |generation| {
        let mut builder = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let editor_id = ctk_scene::SurfaceId::popover(generation);
        let idx = builder.push(ctk_scene::Rect::new(180.0, 220.0, 180.0, 160.0), true, None);
        builder.set_surface(idx, Some(editor_id));
        let regions = builder.build().with_surfaces(
            std::sync::Arc::from([ctk_scene::SurfaceEntry {
                id: editor_id,
                parent: None,
                preset: ctk_scene::SurfacePreset::POPUP_MODAL,
                steered_by: ctk_scene::SteerKeys::EMPTY,
            }]),
            8.0,
        );
        shell.shared.ui.set_hit_regions(regions);
    };

    publish_editor(12);
    shell.ui_rx.try_iter().for_each(drop);
    server.event(pointer, wl_pointer::EVT_LEAVE_OPCODE, &[33, bottom_left]);
    server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[34, main, 598 << 8, 2 << 8]);
    server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[35, 120, 272, 1]);
    server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
    server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[36, 130, 272, 0]);
    server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
    assert_no_resize(&mut server, 42);
    let msgs: Vec<_> = shell.ui_rx.try_iter().collect();
    assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.contains(&ctk_scene::SurfaceId::popover(12)))),
        "inner resize-edge click must dismiss the consuming editor");

    publish_editor(13);
    shell.ui_rx.try_iter().for_each(drop);
    let ms = (monotonic_ns() / 1_000_000) as u32;
    server.event(touch, wl_touch::EVT_DOWN_OPCODE, &[37, ms, right, 3, 6 << 8, 200 << 8]);
    server.event(touch, wl_touch::EVT_FRAME_OPCODE, &[]);
    server.event(touch, wl_touch::EVT_UP_OPCODE, &[38, ms + 5, 3]);
    server.event(touch, wl_touch::EVT_FRAME_OPCODE, &[]);
    assert_no_resize(&mut server, 43);
    let msgs: Vec<_> = shell.ui_rx.try_iter().collect();
    assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.contains(&ctk_scene::SurfaceId::popover(13)))),
        "frame-strip touch must dismiss the consuming editor");

    assert_eq!(content_rx.try_iter().collect::<Vec<_>>(), [], "dismissal presses never reach the canvas");
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

#[test]
fn presses_two_px_inside_the_right_edge_reach_content_with_shadow_and_resize_without_it() {
    struct EdgeContacts(mpsc::Sender<&'static str>);
    impl ContentEventSink for EdgeContacts {
        fn on_content_event(&self, event: RoutedContentEvent) {
            match event {
                RoutedContentEvent::Pointer { phase: PointerPhase::Down, .. } => self.0.send("mouse").unwrap(),
                RoutedContentEvent::Touch(contacts) => for contact in contacts {
                    if contact.phase == PointerPhase::Down { self.0.send("touch").unwrap(); }
                },
                RoutedContentEvent::Contact { batch, .. } if batch.last().phase == PenPhase::Down => {
                    self.0.send("pen").unwrap();
                }
                _ => {}
            }
        }
    }

    for with_frame in [true, false] {
        let (content_tx, content_rx) = mpsc::channel();
        let FrameShell { mut server, shell, ready, xdg, top, .. } = FrameShell::new(with_frame, Arc::new(EdgeContacts(content_tx)));
        let (tablet, tool) = (FrameShell::TABLET, FrameShell::TOOL);
        let committer = ready.compositor.composed_configure_committer().unwrap();
        let drain_frame_attaches = |server: &mut SeatServer, serial: u32| -> [Option<u32>; 8] {
            let mut attached = [None; 8];
            server.event(server.globals[1], xdg_wm_base::EVT_PING_OPCODE, &[serial]);
            loop {
                let (object, opcode, args) = server.request();
                if opcode == wl_surface::REQ_ATTACH_OPCODE
                    && let Some(index) = server.slices.iter().position(|&id| id == object)
                {
                    attached[index] = Some(args[0]);
                } else if object == server.globals[1] && opcode == xdg_wm_base::REQ_PONG_OPCODE {
                    assert_eq!(args, [serial]);
                    break;
                }
            }
            attached
        };
        committer(7, [600, 500]);
        let floating_buffers = drain_frame_attaches(&mut server, 10);
        assert!(floating_buffers.iter().all(|buffer| buffer.is_some_and(|id| id != 0) == with_frame),
            "floating window maps all eight shadow slices: {floating_buffers:?}");

        let drain_resizes = |server: &mut SeatServer, serial: u32| server.requests_until_pong(serial, top, xdg_toplevel::REQ_RESIZE_OPCODE);

        let (pointer, touch, main) = (server.devices[0], server.devices[2], server.surface);
        let ms = (monotonic_ns() / 1_000_000) as u32;

        server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[20, main, 598 << 8, 200 << 8]);
        server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
        let resizes = drain_resizes(&mut server, 21);
        assert!(resizes.is_empty());
        if with_frame {
            assert_eq!(*shell.shared.telemetry.current_cursor.lock().unwrap(), CursorIcon::Default);
        }

        server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[22, 100, 272, 1]);
        server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
        server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[23, 110, 272, 0]);
        server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
        let mouse_resizes = drain_resizes(&mut server, 24);

        server.event(touch, wl_touch::EVT_DOWN_OPCODE, &[25, ms, main, 1, 598 << 8, 200 << 8]);
        server.event(touch, wl_touch::EVT_FRAME_OPCODE, &[]);
        server.event(touch, wl_touch::EVT_UP_OPCODE, &[26, ms + 5, 1]);
        server.event(touch, wl_touch::EVT_FRAME_OPCODE, &[]);
        let touch_resizes = drain_resizes(&mut server, 27);

        server.event(tool, zwp_tablet_tool_v2::EVT_PROXIMITY_IN_OPCODE, &[28, tablet, main]);
        server.event(tool, zwp_tablet_tool_v2::EVT_MOTION_OPCODE, &[598 << 8, 200 << 8]);
        server.event(tool, zwp_tablet_tool_v2::EVT_FRAME_OPCODE, &[1]);
        if with_frame {
            assert!(drain_resizes(&mut server, 29).is_empty());
            assert_eq!(*shell.shared.telemetry.current_cursor.lock().unwrap(), CursorIcon::Default);
        }
        server.event(tool, zwp_tablet_tool_v2::EVT_DOWN_OPCODE, &[30]);
        server.event(tool, zwp_tablet_tool_v2::EVT_FRAME_OPCODE, &[2]);
        server.event(tool, zwp_tablet_tool_v2::EVT_UP_OPCODE, &[]);
        server.event(tool, zwp_tablet_tool_v2::EVT_FRAME_OPCODE, &[3]);
        server.event(tool, zwp_tablet_tool_v2::EVT_PROXIMITY_OUT_OPCODE, &[]);
        server.event(tool, zwp_tablet_tool_v2::EVT_FRAME_OPCODE, &[4]);
        let pen_resizes = drain_resizes(&mut server, 31);

        let delivered: Vec<_> = content_rx.try_iter().collect();
        if with_frame {
            assert_eq!(delivered, ["mouse", "touch", "pen"], "with shadow frame, 2 px inside right edge reaches content");
            assert!(mouse_resizes.is_empty() && touch_resizes.is_empty() && pen_resizes.is_empty(),
                "with shadow frame, 2 px inside right edge sends no resize: {mouse_resizes:?} {touch_resizes:?} {pen_resizes:?}");

            server.event(pointer, wl_pointer::EVT_LEAVE_OPCODE, &[32, main]);
            server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[33, server.slices[5], 2 << 8, 200 << 8]);
            server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
            assert!(drain_resizes(&mut server, 34).is_empty());
            assert_eq!(*shell.shared.telemetry.current_cursor.lock().unwrap(), CursorIcon::EResize);

            server.event(pointer, wl_pointer::EVT_LEAVE_OPCODE, &[35, server.slices[5]]);
            server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[36, main, 2 << 8, 2 << 8]);
            server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
            assert!(drain_resizes(&mut server, 37).is_empty());
            assert_eq!(*shell.shared.telemetry.current_cursor.lock().unwrap(), CursorIcon::NwResize);
            server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[38, 120, 272, 1]);
            server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
            assert_eq!(drain_resizes(&mut server, 39), vec![vec![server.globals[2], 38, ResizeEdge::TopLeft as u32]]);
            assert!(content_rx.try_iter().next().is_none(), "rounded corner cut-off press must not reach content");

            server.event(top, xdg_toplevel::EVT_CONFIGURE_OPCODE, &[
                600, 500, 12,
                xdg_toplevel::State::TiledLeft as u32,
                xdg_toplevel::State::TiledTop as u32,
                xdg_toplevel::State::TiledBottom as u32,
            ]);
            server.event(xdg, xdg_surface::EVT_CONFIGURE_OPCODE, &[41]);
            server.roundtrip(42);
            committer(41, [600, 500]);
            let snapped_buffers = drain_frame_attaches(&mut server, 43);
            for (index, buffer) in snapped_buffers.iter().enumerate() {
                if index == 5 {
                    assert!(buffer.is_some_and(|id| id != 0 && Some(id) != floating_buffers[5]),
                        "free right slice keeps transparent handle buffer: {snapped_buffers:?}");
                } else {
                    assert_eq!(*buffer, Some(0), "snapped slice {index} must detach: {snapped_buffers:?}");
                }
            }

            server.event(pointer, wl_pointer::EVT_MOTION_OPCODE, &[130, 598 << 8, 200 << 8]);
            server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
            assert!(drain_resizes(&mut server, 44).is_empty());
            assert_eq!(*shell.shared.telemetry.current_cursor.lock().unwrap(), CursorIcon::Default);
            server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[45, 140, 272, 1]);
            server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
            server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[46, 145, 272, 0]);
            server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
            assert!(drain_resizes(&mut server, 47).is_empty());
            assert_eq!(content_rx.try_iter().collect::<Vec<_>>(), ["mouse"],
                "snapped left: 2 px inside right edge must reach content");

            for (serial, local_y) in [(48, 200), (60, 2)] {
                server.event(pointer, wl_pointer::EVT_LEAVE_OPCODE, &[serial, main]);
                server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[serial + 1, server.slices[5], 2 << 8, local_y << 8]);
                server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
                assert!(drain_resizes(&mut server, serial + 2).is_empty());
                assert_eq!(*shell.shared.telemetry.current_cursor.lock().unwrap(), CursorIcon::EResize);
                server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[serial + 3, 150, 272, 1]);
                server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
                assert_eq!(drain_resizes(&mut server, serial + 4), vec![vec![server.globals[2], serial + 3, ResizeEdge::Right as u32]]);
                server.event(pointer, wl_pointer::EVT_LEAVE_OPCODE, &[serial + 5, server.slices[5]]);
                server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[serial + 6, main, 300 << 8, 200 << 8]);
                server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
                assert!(drain_resizes(&mut server, serial + 7).is_empty());
            }
            assert!(content_rx.try_iter().next().is_none(), "snapped outside right presses must not reach content");

            for (base, inside, outside_slice, outside_pos) in [
                (80, [300, 2], server.slices[4], [300, 18]),
                (100, [300, 498], server.slices[6], [300, 2]),
                (120, [2, 200], server.slices[7], [18, 200]),
            ] {
                server.event(pointer, wl_pointer::EVT_MOTION_OPCODE, &[base + 1, inside[0] << 8, inside[1] << 8]);
                server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
                assert!(drain_resizes(&mut server, base + 2).is_empty());
                assert_eq!(*shell.shared.telemetry.current_cursor.lock().unwrap(), CursorIcon::Default);
                server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[base + 3, base + 4, 272, 1]);
                server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
                server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[base + 4, base + 5, 272, 0]);
                server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
                assert!(drain_resizes(&mut server, base + 5).is_empty());
                assert_eq!(content_rx.try_iter().collect::<Vec<_>>(), ["mouse"]);

                server.event(pointer, wl_pointer::EVT_LEAVE_OPCODE, &[base + 6, main]);
                server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[base + 7, outside_slice, outside_pos[0] << 8, outside_pos[1] << 8]);
                server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
                assert!(drain_resizes(&mut server, base + 8).is_empty());
                assert_eq!(*shell.shared.telemetry.current_cursor.lock().unwrap(), CursorIcon::Default);
                server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[base + 9, base + 10, 272, 1]);
                server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
                assert!(drain_resizes(&mut server, base + 10).is_empty());
                server.event(pointer, wl_pointer::EVT_LEAVE_OPCODE, &[base + 11, outside_slice]);
                server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[base + 12, main, 300 << 8, 200 << 8]);
                server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
                assert!(drain_resizes(&mut server, base + 13).is_empty());
            }
        } else {
            assert!(delivered.is_empty(), "without shadow frame, 2 px inside right edge must not reach content: {delivered:?}");
            assert_eq!(mouse_resizes, vec![vec![server.globals[2], 22, ResizeEdge::Right as u32]]);
            assert_eq!(touch_resizes, vec![vec![server.globals[2], 25, ResizeEdge::Right as u32]]);
            assert_eq!(pen_resizes, vec![vec![server.globals[2], 30, ResizeEdge::Right as u32]]);
        }

        ready.shell.send(ShellCmd::CloseWindow);
        shell.shell.join().unwrap().unwrap();
    }
}

#[test]
fn a_pen_on_the_window_shadow_shows_the_resize_arrow_and_resizes_without_reaching_the_app() {
    let (content_tx, content_rx) = mpsc::channel();
    let mut window = FrameShell::new(true, Arc::new(PenTrail(content_tx)));
    window.commit(7, [600, 500]);
    let mut chrome = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
    chrome.push(ctk_scene::Rect::new(0.0, 0.0, 100.0, 500.0), true, None);
    window.shell.shared.ui.set_hit_regions(chrome.build());

    let mut outcomes = [(5, [6, 200]), (4, [200, 14]), (1, [17, 25])].map(|(slice, local)| window.pen_presses_on_slice(slice, local)).to_vec();
    window.configure(41, [900, 500], &FrameShell::SNAPPED_LEFT);
    window.commit(41, [900, 500]);
    outcomes.push(window.pen_presses_on_slice(5, [6, 2]));
    let expected = [
        (CursorIcon::EResize, ResizeEdge::Right),
        (CursorIcon::NResize, ResizeEdge::Top),
        (CursorIcon::NeResize, ResizeEdge::TopRight),
        (CursorIcon::EResize, ResizeEdge::Right),
    ].map(|(cursor, edge)| (cursor, vec![[82, edge as u32], [83, edge as u32]]));
    assert_eq!(outcomes, expected, "floating right, top and top-right, then the free right side of a snapped window");
    assert_eq!((content_rx.try_iter().collect::<Vec<_>>(), window.ui_input()), (vec![], vec![]), "nothing on the shadow reaches the app");
    window.close();
}

#[test]
fn a_pen_press_on_a_shadow_piece_that_offers_no_resize_reaches_nothing_and_a_stroke_may_still_leave_the_window() {
    let (content_tx, content_rx) = mpsc::channel();
    let mut window = FrameShell::new(true, Arc::new(PenTrail(content_tx)));
    window.commit(7, [600, 500]);
    window.configure(41, [900, 500], &FrameShell::SNAPPED_LEFT);
    assert_eq!(window.pen_presses_on_slice(4, [200, 14]), (CursorIcon::Default, vec![]), "the top edge is snapped before its piece is gone");
    assert_eq!((content_rx.try_iter().collect::<Vec<_>>(), window.ui_input()), (vec![], vec![]));

    window.pen_over(window.server.surface, [300, 200]);
    window.pen(zwp_tablet_tool_v2::EVT_DOWN_OPCODE, &[84]);
    window.pen(zwp_tablet_tool_v2::EVT_MOTION_OPCODE, &[606 << 8, 200 << 8]);
    window.pen(zwp_tablet_tool_v2::EVT_UP_OPCODE, &[]);
    assert!(window.cursor_and_resizes().1.is_empty());
    assert_eq!(content_rx.try_iter().collect::<Vec<_>>(), [
        (PenPhase::Hover, [300., 200.]), (PenPhase::Down, [300., 200.]), (PenPhase::Move, [606., 200.]), (PenPhase::Up, [606., 200.]),
    ]);
    window.close();
}

#[test]
fn a_pen_press_on_the_shadow_closes_the_open_menu_and_does_not_resize() {
    let (content_tx, content_rx) = mpsc::channel();
    let mut window = FrameShell::new(true, Arc::new(PenTrail(content_tx)));
    window.commit(7, [600, 500]);
    window.shell.present_menu(11, ctk_scene::Rect::new(0.0, 50.0, 140.0, 300.0));
    window.pen_over(window.server.slices[5], [6, 200]);
    assert_eq!(window.cursor_and_resizes(), (CursorIcon::Default, vec![]));
    window.pen(zwp_tablet_tool_v2::EVT_DOWN_OPCODE, &[82]);
    window.pen(zwp_tablet_tool_v2::EVT_UP_OPCODE, &[]);
    assert_eq!(window.cursor_and_resizes(), (CursorIcon::EResize, vec![]));
    assert_eq!((content_rx.try_iter().collect::<Vec<_>>(), window.ui_input()), (vec![], vec!["menu dismissed"]));
    window.close();
}

#[test]
fn resize_handles_follow_the_shadow_that_is_on_screen_before_the_first_commit_and_during_a_snap() {
    let (content_tx, content_rx) = mpsc::channel();
    let mut window = FrameShell::new(true, Arc::new(PenTrail(content_tx)));
    let (pointer, touch, main) = (window.server.devices[0], window.server.devices[2], window.server.surface);
    let ms = (monotonic_ns() / 1_000_000) as u32;
    let press_everywhere = |window: &mut FrameShell, surface: u32, [x, y]: [u32; 2]| {
        window.server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[30, surface, x << 8, y << 8]);
        let (cursor, _) = window.cursor_and_resizes();
        window.server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[31, ms, 272, 1]);
        window.server.event(pointer, wl_pointer::EVT_LEAVE_OPCODE, &[32, surface]);
        window.server.event(touch, wl_touch::EVT_DOWN_OPCODE, &[33, ms, surface, 3, x << 8, y << 8]);
        window.server.event(touch, wl_touch::EVT_FRAME_OPCODE, &[]);
        window.pen_over(surface, [x, y]);
        window.pen(zwp_tablet_tool_v2::EVT_DOWN_OPCODE, &[34]);
        window.pen(zwp_tablet_tool_v2::EVT_PROXIMITY_OUT_OPCODE, &[]);
        (cursor, window.cursor_and_resizes().1)
    };
    let right = (CursorIcon::EResize, [31, 33, 34].map(|serial| [serial, ResizeEdge::Right as u32]).to_vec());
    let before_the_first_commit = press_everywhere(&mut window, main, [598, 200]);
    window.commit(7, [600, 500]);
    window.configure(41, [900, 500], &FrameShell::SNAPPED_LEFT);
    let top_right = window.server.slices[1];
    let during_the_snap = press_everywhere(&mut window, top_right, [17, 25]);
    window.commit(41, [900, 500]);
    let free_side = window.server.slices[5];
    let after_the_snap = press_everywhere(&mut window, free_side, [2, 5]);
    assert_eq!([before_the_first_commit, during_the_snap, after_the_snap], [right.clone(), right.clone(), right]);
    assert_eq!(content_rx.try_iter().collect::<Vec<_>>(), [(PenPhase::Hover, [598., 200.])], "only the pen over the window itself hovers");
    window.close();
}

fn without_shared_memory(work: impl FnOnce() + Send) {
    std::thread::scope(|threads| {
        threads.spawn(|| {
            let mut filter = unsafe { [
                libc::BPF_STMT((libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16, 0),
                libc::BPF_JUMP((libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16, libc::SYS_memfd_create as u32, 0, 1),
                libc::BPF_STMT((libc::BPF_RET | libc::BPF_K) as u16, libc::SECCOMP_RET_ERRNO | libc::ENOMEM as u32),
                libc::BPF_STMT((libc::BPF_RET | libc::BPF_K) as u16, libc::SECCOMP_RET_ALLOW),
            ] };
            let program = libc::sock_fprog { len: filter.len() as u16, filter: filter.as_mut_ptr() };
            unsafe {
                assert_eq!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), 0);
                assert_eq!(libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program), 0);
            }
            work();
        });
    });
}

#[test]
fn a_shadow_whose_memory_failed_once_comes_back_with_the_next_size_and_leaves_the_inner_handle_until_then() {
    use wayland_client::protocol::wl_surface;
    let (client, socket) = UnixStream::pair().unwrap();
    let conn = Connection::from_socket(client).unwrap();
    let served = std::thread::spawn(move || {
        let mut server = SeatServer::new(socket);
        server.frame = true;
        while server.slices.len() < 8 { server.request(); }
        server
    });
    let (globals, queue) = registry_queue_init::<ShellState>(&conn).unwrap();
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 1..=6, ()).unwrap();
    let shm: WlShm = globals.bind(&qh, 1..=1, ()).unwrap();
    let window = compositor.create_surface(&qh, ());
    let shadow = FrameShadow::new(&compositor, &globals.bind(&qh, 1..=1, ()).unwrap(), &globals.bind(&qh, 1..=1, ()).unwrap(), &window, &qh, 15);
    conn.flush().unwrap();
    let mut server = served.join().unwrap();
    let mut applied = |size| {
        shadow.apply(size);
        window.commit();
        conn.flush().unwrap();
        let mut attached = 0;
        loop {
            match server.request() {
                (object, wl_surface::REQ_ATTACH_OPCODE, args) if server.slices.contains(&object) => attached += usize::from(args[0] != 0),
                (object, wl_surface::REQ_COMMIT_OPCODE, _) if object == server.surface => break (attached, shadow.shown_window()),
                _ => {}
            }
        }
    };
    shadow.set_window_state(true, true, ctk::TiledEdges::default());
    shadow.prepare_scale(&shm, 1.0);
    let at_first = applied([600, 500]);
    without_shared_memory(|| shadow.prepare_scale(&shm, 2.0));
    let failed = applied([600, 500]);
    shadow.prepare_scale(&shm, 2.0);
    let waiting = shadow.shown_window();
    let resized = applied([610, 500]);
    assert_eq!((at_first, failed, waiting, resized), ((8, Some([600, 500])), (0, None), None, (8, Some([610, 500]))));
}

#[test]
fn a_protocol_error_ends_the_shell_loop_and_closes_the_window() {
    let mut shell = PopupShell::new();
    let mut error = vec![shell.server.globals[1], 4];
    error.extend(SeatServer::string("wl_surface already has a buffer committed"));
    shell.server.event(1, wl_display::EVT_ERROR_OPCODE, &error);
    shell.server.flush();
    shell.server.socket.shutdown(std::net::Shutdown::Both).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !shell.shell.shell.is_finished() {
        assert!(std::time::Instant::now() < deadline, "the shell kept dispatching a dead connection");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(shell.shell.shared.telemetry.closed.is_closed(), "the app sees its window closed");
    let ended = shell.shell.shell.join().unwrap();
    assert!(ended.as_ref().is_err_and(|error| error.contains("Protocol error 4")), "{ended:?}");
}

#[test]
fn a_pointer_entering_a_live_menu_waits_for_a_touch_on_the_menu_that_came_first() {
    let mut popups = PopupShell::new();
    popups.shell.present_menu(5, ctk_scene::Rect::new(60., 60., 120., 120.));
    popups.shell.ui_rx.try_iter().for_each(drop);
    let ms = (monotonic_ns() / 1_000_000) as u32;
    let surface = popups.server.surface;
    popups.server.event(popups.server.devices[2], wl_touch::EVT_DOWN_OPCODE, &[110, ms, surface, 0, 80 << 8, 80 << 8]);
    popups.server.event(popups.server.devices[0], wl_pointer::EVT_ENTER_OPCODE, &[111, surface, 80 << 8, 120 << 8]);
    popups.server.roundtrip(112);
    let order: Vec<_> = popups.shell.ui_rx.try_iter().filter_map(|msg| match msg {
        ShellUiMsg::MenuGesture { .. } => Some("touch"),
        ShellUiMsg::MenuPointerMotion { .. } => Some("pointer"),
        _ => None,
    }).collect();
    assert_eq!(order.first(), Some(&"touch"), "the menu sees the earlier touch before the pointer that entered after it: {order:?}");
    popups.close();
}

#[test]
fn a_pen_leaving_before_a_touch_cancel_does_not_deliver_the_cancelled_tap() {
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    server.tablet_manager = Some(0);
    let (order_tx, order_rx) = mpsc::channel();
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(Sources(order_tx)));
    let mut manager = 0;
    while manager == 0 || server.devices.contains(&0) {
        if let (object, zwp_tablet_manager_v2::REQ_GET_TABLET_SEAT_OPCODE, args) = server.request()
            && Some(object) == server.tablet_manager { manager = args[0]; }
    }
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let (tablet, tool) = (0xff00_0000, 0xff00_0001);
    server.event(manager, zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE, &[tablet]);
    server.event(tablet, zwp_tablet_v2::EVT_DONE_OPCODE, &[]);
    server.event(manager, zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE, &[tool]);
    server.event(tool, zwp_tablet_tool_v2::EVT_TYPE_OPCODE, &[0x140]);
    server.event(tool, zwp_tablet_tool_v2::EVT_DONE_OPCODE, &[]);
    server.event(tool, zwp_tablet_tool_v2::EVT_PROXIMITY_IN_OPCODE, &[300, tablet, server.surface]);
    server.event(tool, zwp_tablet_tool_v2::EVT_MOTION_OPCODE, &[200 << 8, 200 << 8]);
    server.event(tool, zwp_tablet_tool_v2::EVT_FRAME_OPCODE, &[1]);
    server.roundtrip(301);
    let ms = (monotonic_ns() / 1_000_000) as u32;
    server.event(server.devices[2], wl_touch::EVT_DOWN_OPCODE, &[60, ms, server.surface, 0, 400 << 8, 200 << 8]);
    server.event(server.devices[2], wl_touch::EVT_UP_OPCODE, &[61, ms + 1, 0]);
    server.event(tool, zwp_tablet_tool_v2::EVT_PROXIMITY_OUT_OPCODE, &[]);
    server.event(tool, zwp_tablet_tool_v2::EVT_FRAME_OPCODE, &[2]);
    server.event(server.devices[2], wl_touch::EVT_CANCEL_OPCODE, &[]);
    server.roundtrip(62);
    assert!(order_rx.try_iter().all(|source| source != "touch"), "a leave-only pen frame does not end the touch frame the cancel drops");
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

fn popup_touch_order(shell: &WireShell) -> Vec<&'static str> {
    shell.ui_rx.try_iter().filter_map(|msg| match msg {
        ShellUiMsg::MenuGesture { gesture: ctk_runtime::state::PopupGesture::Touch { .. }, .. } => Some("touch"),
        ShellUiMsg::MenuGesture { gesture: ctk_runtime::state::PopupGesture::Scroll { .. }, .. } => Some("scroll"),
        ShellUiMsg::SurfacesDismissed { .. } => Some("dismissed"),
        _ => None,
    }).collect()
}

#[test]
fn a_menu_tap_reaches_the_menu_before_a_second_finger_on_the_border_closes_it() {
    let mut popups = PopupShell::new();
    popups.shell.present_menu(6, ctk_scene::Rect::new(60., 60., 120., 120.));
    popups.shell.ui_rx.try_iter().for_each(drop);
    let ms = (monotonic_ns() / 1_000_000) as u32;
    let (touch, surface) = (popups.server.devices[2], popups.server.surface);
    popups.server.event(touch, wl_touch::EVT_DOWN_OPCODE, &[120, ms, surface, 0, 80 << 8, 80 << 8]);
    popups.server.event(touch, wl_touch::EVT_UP_OPCODE, &[121, ms + 1, 0]);
    popups.server.event(touch, wl_touch::EVT_DOWN_OPCODE, &[122, ms + 2, surface, 1, 1 << 8, 250 << 8]);
    popups.server.event(touch, wl_touch::EVT_FRAME_OPCODE, &[]);
    popups.server.roundtrip(123);
    let order = popup_touch_order(&popups.shell);
    assert!(!order.is_empty() && order.iter().all(|event| *event == "touch"), "the menu sees its tap, and the border touch waits for its lift: {order:?}");
    popups.server.event(touch, wl_touch::EVT_UP_OPCODE, &[124, ms + 3, 1]);
    popups.server.event(touch, wl_touch::EVT_FRAME_OPCODE, &[]);
    popups.server.roundtrip(125);
    assert_eq!(popup_touch_order(&popups.shell), ["dismissed"], "lifting the border touch closes the menu");
    popups.close();
}

#[test]
fn motion_while_the_button_that_dismissed_a_menu_is_held_does_not_deliver_a_cancelled_tap() {
    let mut popups = PopupShell::new();
    popups.shell.present_menu(7, ctk_scene::Rect::new(60., 60., 120., 120.));
    popups.shell.ui_rx.try_iter().for_each(drop);
    let ms = (monotonic_ns() / 1_000_000) as u32;
    let (pointer, touch, surface) = (popups.server.devices[0], popups.server.devices[2], popups.server.surface);
    popups.server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[130, surface, 400 << 8, 300 << 8]);
    popups.server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[131, ms, 272, 1]);
    popups.server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
    popups.server.roundtrip(132);
    assert_eq!(popup_touch_order(&popups.shell), ["dismissed"], "the press outside the menu dismisses it and keeps its button");
    popups.server.event(touch, wl_touch::EVT_DOWN_OPCODE, &[133, ms + 1, surface, 0, 400 << 8, 200 << 8]);
    popups.server.event(touch, wl_touch::EVT_UP_OPCODE, &[134, ms + 2, 0]);
    popups.server.event(pointer, wl_pointer::EVT_MOTION_OPCODE, &[ms + 3, 410 << 8, 300 << 8]);
    popups.server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
    popups.server.event(touch, wl_touch::EVT_CANCEL_OPCODE, &[]);
    popups.server.roundtrip(135);
    assert!(popups.canvas.try_iter().all(|source| source != "touch"), "motion the dismissal capture ignores does not end the touch frame the cancel drops");
    popups.close();
}

#[test]
fn a_chrome_press_after_a_tap_that_dismisses_a_menu_keeps_its_move_grant() {
    let mut popups = PopupShell::new();
    let mut chrome = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
    chrome.push(ctk_scene::Rect::new(0.0, 0.0, 600.0, 40.0), true, None);
    popups.shell.shared.ui.set_hit_regions(chrome.build());
    popups.shell.present_menu(8, ctk_scene::Rect::new(60., 60., 120., 120.));
    popups.shell.ui_rx.try_iter().for_each(drop);
    let ms = (monotonic_ns() / 1_000_000) as u32;
    let (pointer, touch, surface) = (popups.server.devices[0], popups.server.devices[2], popups.server.surface);
    popups.server.event(touch, wl_touch::EVT_DOWN_OPCODE, &[210, ms, surface, 0, 400 << 8, 300 << 8]);
    popups.server.event(touch, wl_touch::EVT_UP_OPCODE, &[211, ms + 1, 0]);
    popups.server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[212, surface, 300 << 8, 20 << 8]);
    popups.server.event(pointer, wl_pointer::EVT_BUTTON_OPCODE, &[213, ms + 2, 272, 1]);
    popups.server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
    popups.server.roundtrip(214);
    let presses: Vec<_> = popups.shell.ui_rx.try_iter().filter_map(|msg| match msg {
        ShellUiMsg::SurfacesDismissed { .. } => Some("dismissed"),
        ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Mouse { .. }, press_grant, .. } =>
            Some(if press_grant.is_some() { "granted press" } else { "press" }),
        _ => None,
    }).collect();
    assert_eq!(presses, ["dismissed", "granted press"], "the chrome press after the tap that closed the menu can still move the window");
    popups.close();
}

struct PenContacts(mpsc::Sender<(PenPhase, content_input::SampleFlags)>);
impl ContentEventSink for PenContacts {
    fn on_content_event(&self, event: RoutedContentEvent) {
        if let RoutedContentEvent::Contact { batch, .. } = event { self.0.send((batch.last().phase, batch.flags())).unwrap(); }
    }
}

#[test]
fn display_tablet_tool_and_resting_mouse_take_their_own_decisions_while_drawing() {
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    server.tablet_manager = Some(0);
    let (pen_tx, pen_rx) = mpsc::channel();
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(PenContacts(pen_tx)));
    let mut manager = 0;
    while manager == 0 || server.devices.contains(&0) {
        if let (object, zwp_tablet_manager_v2::REQ_GET_TABLET_SEAT_OPCODE, args) = server.request()
            && Some(object) == server.tablet_manager { manager = args[0]; }
    }
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let (tablet, tool) = (0xff00_0000, 0xff00_0001);
    server.event(server.devices[0], wl_pointer::EVT_ENTER_OPCODE, &[290, server.surface, 10 << 8, 10 << 8]);
    server.event(server.devices[0], wl_pointer::EVT_FRAME_OPCODE, &[]);
    server.event(manager, zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE, &[tablet]);
    server.event(tablet, zwp_tablet_v2::EVT_NAME_OPCODE, &SeatServer::string("ctk wire display pen"));
    server.event(tablet, zwp_tablet_v2::EVT_DONE_OPCODE, &[]);
    server.event(manager, zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE, &[tool]);
    server.event(tool, zwp_tablet_tool_v2::EVT_TYPE_OPCODE, &[0x140]);
    server.event(tool, zwp_tablet_tool_v2::EVT_DONE_OPCODE, &[]);
    server.event(tool, zwp_tablet_tool_v2::EVT_PROXIMITY_IN_OPCODE, &[300, tablet, server.surface]);
    server.event(tool, zwp_tablet_tool_v2::EVT_MOTION_OPCODE, &[200 << 8, 200 << 8]);
    server.event(tool, zwp_tablet_tool_v2::EVT_FRAME_OPCODE, &[1]);
    server.event(tool, zwp_tablet_tool_v2::EVT_DOWN_OPCODE, &[301]);
    server.event(tool, zwp_tablet_tool_v2::EVT_FRAME_OPCODE, &[2]);
    server.roundtrip(302);
    let contacts: Vec<_> = pen_rx.try_iter().collect();
    assert_eq!(contacts.last().map(|(phase, _)| *phase), Some(PenPhase::Down));
    assert!(contacts.iter().all(|(_, flags)| !flags.contains(content_input::SampleFlags::INDIRECT_POINTER)), "a display tablet is a screen pointer");
    let mut decision = ctk::CursorDecision::uniform(CursorIcon::Hidden);
    decision.devices[0] = Some((ctk::CursorDevice::Pointer, CursorIcon::Default));
    ready.shell.send(ShellCmd::SetCursor(decision));
    let pointer = server.devices[0];
    let before_tool = std::iter::from_fn(|| Some(server.request()))
        .take_while(|(object, opcode, _)| (*object, *opcode) != (tool, zwp_tablet_tool_v2::REQ_SET_CURSOR_OPCODE))
        .filter(|(object, _, _)| *object == pointer).count();
    assert_eq!(before_tool, 0, "the mouse resting on chrome keeps its own cursor while the pen hides");
    ready.shell.send(ShellCmd::SetCursor(ctk::CursorDecision::uniform(CursorIcon::Hidden)));
    assert_eq!(server.wait_request(pointer, wl_pointer::REQ_SET_CURSOR_OPCODE), [290, 0, 0, 0],
        "the mouse follows its own decision with its enter serial");
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

#[derive(Debug, PartialEq)]
enum Delivered {
    Pen(PenPhase, f32, [f32; 2]),
    Scroll,
}

struct PenAndScroll(mpsc::Sender<Delivered>);
impl ContentEventSink for PenAndScroll {
    fn on_content_event(&self, event: RoutedContentEvent) {
        match event {
            RoutedContentEvent::Contact { batch, .. } if batch.last().phase != PenPhase::Hover => {
                let sample = batch.last();
                let tilt = sample.tilt.map(|radians| (radians.to_degrees() * 10.0).round() / 10.0);
                self.0.send(Delivered::Pen(sample.phase, (sample.pressure * 100.0).round() / 100.0, tilt)).unwrap();
            }
            RoutedContentEvent::Scroll(_) => self.0.send(Delivered::Scroll).unwrap(),
            _ => {}
        }
    }
}

fn delivered_within_batch(rx: &mpsc::Receiver<Delivered>, count: usize) -> Vec<Delivered> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut delivered = Vec::new();
    while delivered.len() < count && std::time::Instant::now() < deadline {
        delivered.extend(rx.recv_timeout(Duration::from_millis(50)));
    }
    delivered
}

#[test]
fn tablet_and_axis_parts_without_their_frame_reach_the_canvas_when_their_dispatch_batch_ends() {
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    server.tablet_manager = Some(0);
    let (tx, rx) = mpsc::channel();
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(PenAndScroll(tx)));
    let mut manager = 0;
    while manager == 0 || server.devices.contains(&0) {
        if let (object, zwp_tablet_manager_v2::REQ_GET_TABLET_SEAT_OPCODE, args) = server.request()
            && Some(object) == server.tablet_manager { manager = args[0]; }
    }
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let (tablet, tool) = (0xff00_0000, 0xff00_0001);
    let pointer = server.devices[0];
    server.event(pointer, wl_pointer::EVT_ENTER_OPCODE, &[290, server.surface, 10 << 8, 10 << 8]);
    server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
    server.event(manager, zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE, &[tablet]);
    server.event(tablet, zwp_tablet_v2::EVT_DONE_OPCODE, &[]);
    server.event(manager, zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE, &[tool]);
    server.event(tool, zwp_tablet_tool_v2::EVT_TYPE_OPCODE, &[0x140]);
    server.event(tool, zwp_tablet_tool_v2::EVT_CAPABILITY_OPCODE, &[1]);
    server.event(tool, zwp_tablet_tool_v2::EVT_CAPABILITY_OPCODE, &[2]);
    server.event(tool, zwp_tablet_tool_v2::EVT_DONE_OPCODE, &[]);
    server.event(tool, zwp_tablet_tool_v2::EVT_PROXIMITY_IN_OPCODE, &[300, tablet, server.surface]);
    server.event(tool, zwp_tablet_tool_v2::EVT_MOTION_OPCODE, &[200 << 8, 200 << 8]);
    server.event(tool, zwp_tablet_tool_v2::EVT_FRAME_OPCODE, &[1]);
    server.roundtrip(301);

    server.event(tool, zwp_tablet_tool_v2::EVT_MOTION_OPCODE, &[210 << 8, 200 << 8]);
    server.event(tool, zwp_tablet_tool_v2::EVT_PRESSURE_OPCODE, &[32768]);
    server.event(tool, zwp_tablet_tool_v2::EVT_TILT_OPCODE, &[45 << 8, 30 << 8]);
    server.event(tool, zwp_tablet_tool_v2::EVT_DOWN_OPCODE, &[302]);
    server.flush();
    assert_eq!(delivered_within_batch(&rx, 1), [Delivered::Pen(PenPhase::Down, 0.5, [45.0, 30.0])],
        "a tip-down whose frame is late reaches the canvas at the end of its batch, with its pressure and tilt");

    server.event(tool, zwp_tablet_tool_v2::EVT_FRAME_OPCODE, &[2]);
    server.event(tool, zwp_tablet_tool_v2::EVT_MOTION_OPCODE, &[220 << 8, 200 << 8]);
    server.event(tool, zwp_tablet_tool_v2::EVT_TILT_OPCODE, &[40 << 8, 20 << 8]);
    server.flush();
    assert_eq!(delivered_within_batch(&rx, 1), [Delivered::Pen(PenPhase::Move, 0.5, [40.0, 20.0])],
        "the late frame emits nothing again; the next unframed motion keeps the tool's last pressure");

    server.event(tool, zwp_tablet_tool_v2::EVT_PRESSURE_OPCODE, &[0]);
    server.event(tool, zwp_tablet_tool_v2::EVT_UP_OPCODE, &[]);
    server.flush();
    assert_eq!(delivered_within_batch(&rx, 1), [Delivered::Pen(PenPhase::Up, 0.0, [40.0, 20.0])],
        "a tip-up with no frame ends the stroke without waiting for later input");

    server.event(tool, zwp_tablet_tool_v2::EVT_PROXIMITY_OUT_OPCODE, &[]);
    server.event(pointer, wl_pointer::EVT_AXIS_OPCODE, &[5, 0, 15 << 8]);
    server.flush();
    assert_eq!(delivered_within_batch(&rx, 1), [Delivered::Scroll], "a wheel step with no wl_pointer.frame scrolls at the end of its batch");

    server.event(tool, zwp_tablet_tool_v2::EVT_FRAME_OPCODE, &[3]);
    server.event(pointer, wl_pointer::EVT_FRAME_OPCODE, &[]);
    server.roundtrip(303);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [], "late frames after a flush deliver nothing twice");
    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

#[test]
fn maximize_and_unmaximize_keep_window_geometry_and_ack_atomic_with_commits() {
    use ctk_runtime::platform::ChromeConfigure;
    use wayland_client::protocol::wl_surface;
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    let (contact_tx, _) = mpsc::channel();
    let (time_tx, _) = mpsc::channel();
    let conn = Connection::from_socket(client).unwrap();
    let shell = wire_shell(conn.clone(), Arc::new(Contacts(contact_tx, time_tx)));
    let xdg = loop {
        let (object, opcode, args) = server.request();
        if object == server.globals[1] && opcode == xdg_wm_base::REQ_GET_XDG_SURFACE_OPCODE { break args[0]; }
    };
    let top = server.wait_request(xdg, xdg_surface::REQ_GET_TOPLEVEL_OPCODE)[0];
    server.wait_request(server.surface, wl_surface::REQ_COMMIT_OPCODE);
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let committer = ready.compositor.composed_configure_committer().expect("Wayland defers configure ack to buffer commit");
    shell.shared.composed_chrome.set_configure_committer(committer);
    let surface = ready.embedded.surface_lease.downcast_ref::<WlSurface>().unwrap();

    #[derive(Debug, PartialEq, Eq)]
    struct CommitRecord {
        geometry: Option<[i32; 4]>,
        acked: Option<u32>,
        attach_origin: [i32; 2],
        buffer_logical: [i32; 2],
    }

    let mut current_geometry: Option<[i32; 4]> = None;
    let mut commits: Vec<CommitRecord> = Vec::new();
    let mut drain_until_pong = |server: &mut SeatServer, commits: &mut Vec<CommitRecord>, ping_serial: u32, buffer_logical: [i32; 2]| {
        server.event(server.globals[1], xdg_wm_base::EVT_PING_OPCODE, &[ping_serial]);
        let mut pending_geometry = current_geometry;
        let mut pending_ack: Option<u32> = None;
        let mut pending_origin = [0i32; 2];
        let mut saw_xdg_before_commit = false;
        loop {
            let (object, opcode, args) = server.request();
            if object == xdg && opcode == xdg_surface::REQ_SET_WINDOW_GEOMETRY_OPCODE {
                pending_geometry = Some([args[0] as i32, args[1] as i32, args[2] as i32, args[3] as i32]);
                saw_xdg_before_commit = true;
            } else if object == xdg && opcode == xdg_surface::REQ_ACK_CONFIGURE_OPCODE {
                pending_ack = Some(args[0]);
                saw_xdg_before_commit = true;
            } else if object == server.surface && opcode == wl_surface::REQ_ATTACH_OPCODE {
                pending_origin = [args[1] as i32, args[2] as i32];
            } else if object == server.surface && opcode == wl_surface::REQ_COMMIT_OPCODE {
                current_geometry = pending_geometry;
                saw_xdg_before_commit = false;
                commits.push(CommitRecord {
                    geometry: current_geometry,
                    acked: pending_ack.take(),
                    attach_origin: pending_origin,
                    buffer_logical,
                });
            } else if object == server.globals[1] && opcode == xdg_wm_base::REQ_PONG_OPCODE {
                assert_eq!(args, [ping_serial]);
                break;
            }
        }
        assert!(!saw_xdg_before_commit, "set_window_geometry or ack_configure emitted without a matching wl_surface.commit");
    };

    let present_surface = |generation: u64, logical: [u32; 2]| {
        shell.shared.composed_chrome.commit_configure(generation, logical);
        surface.attach(None, 0, 0);
        surface.commit();
        let _ = conn.flush();
    };

    server.event(top, xdg_toplevel::EVT_WM_CAPABILITIES_OPCODE, &[12,
        xdg_toplevel::WmCapabilities::WindowMenu as u32,
        xdg_toplevel::WmCapabilities::Maximize as u32,
        xdg_toplevel::WmCapabilities::Minimize as u32,
    ]);
    server.event(top, xdg_toplevel::EVT_CONFIGURE_OPCODE, &[600, 500, 0]);
    server.event(xdg, xdg_surface::EVT_CONFIGURE_OPCODE, &[10]);
    server.roundtrip(100);
    let cfg1 = shell.comp_rx.try_iter().find_map(|m| match m { CompMsg::Configure(c) => Some(c), _ => None }).unwrap();
    assert_eq!((cfg1.serial, cfg1.size.logical_size(ctk::OutputScale::new(cfg1.scale))), (10, [600, 500]));

    ready.compositor.flush_before_main_present();
    shell.shared.composed_chrome.queue_configure(ChromeConfigure {
        generation: cfg1.generation, serial: cfg1.serial, logical: [600, 500], physical: [600, 500],
    });
    drain_until_pong(&mut server, &mut commits, 101, [600, 500]);
    assert!(commits.is_empty(), "UI publish before surface present must not commit or emit configure requests");

    present_surface(cfg1.generation, [600, 500]);
    drain_until_pong(&mut server, &mut commits, 102, [600, 500]);

    ready.shell.send(ShellCmd::Maximize);
    server.wait_request(top, xdg_toplevel::REQ_SET_MAXIMIZED_OPCODE);
    server.event(top, xdg_toplevel::EVT_CONFIGURE_OPCODE, &[1920, 1080, 4, xdg_toplevel::State::Maximized as u32]);
    server.event(xdg, xdg_surface::EVT_CONFIGURE_OPCODE, &[11]);
    server.roundtrip(103);
    let cfg2 = shell.comp_rx.try_iter().find_map(|m| match m { CompMsg::Configure(c) => Some(c), _ => None }).unwrap();
    assert_eq!((cfg2.serial, cfg2.chrome.maximized, cfg2.size.logical_size(ctk::OutputScale::new(cfg2.scale))), (11, true, [1920, 1080]));

    shell.shared.composed_chrome.queue_configure(ChromeConfigure {
        generation: cfg2.generation, serial: cfg2.serial, logical: [1920, 1080], physical: [1920, 1080],
    });
    present_surface(cfg1.generation, [600, 500]);
    drain_until_pong(&mut server, &mut commits, 104, [600, 500]);
    present_surface(cfg2.generation, [1920, 1080]);
    drain_until_pong(&mut server, &mut commits, 105, [1920, 1080]);

    ready.shell.send(ShellCmd::Unmaximize);
    server.wait_request(top, xdg_toplevel::REQ_UNSET_MAXIMIZED_OPCODE);
    server.event(top, xdg_toplevel::EVT_CONFIGURE_OPCODE, &[0, 0, 0]);
    server.event(xdg, xdg_surface::EVT_CONFIGURE_OPCODE, &[12]);
    server.roundtrip(106);
    let cfg3 = shell.comp_rx.try_iter().find_map(|m| match m { CompMsg::Configure(c) => Some(c), _ => None }).unwrap();
    assert_eq!((cfg3.serial, cfg3.chrome.maximized, cfg3.size.logical_size(ctk::OutputScale::new(cfg3.scale))), (12, false, [600, 500]));

    shell.shared.composed_chrome.queue_configure(ChromeConfigure {
        generation: cfg3.generation, serial: cfg3.serial, logical: [600, 500], physical: [600, 500],
    });
    present_surface(cfg2.generation, [1920, 1080]);
    drain_until_pong(&mut server, &mut commits, 107, [1920, 1080]);
    present_surface(cfg3.generation, [600, 500]);
    drain_until_pong(&mut server, &mut commits, 108, [600, 500]);

    assert_eq!(commits, vec![
        CommitRecord { geometry: Some([0, 0, 600, 500]), acked: Some(10), attach_origin: [0, 0], buffer_logical: [600, 500] },
        CommitRecord { geometry: Some([0, 0, 600, 500]), acked: None, attach_origin: [0, 0], buffer_logical: [600, 500] },
        CommitRecord { geometry: Some([0, 0, 1920, 1080]), acked: Some(11), attach_origin: [0, 0], buffer_logical: [1920, 1080] },
        CommitRecord { geometry: Some([0, 0, 1920, 1080]), acked: None, attach_origin: [0, 0], buffer_logical: [1920, 1080] },
        CommitRecord { geometry: Some([0, 0, 600, 500]), acked: Some(12), attach_origin: [0, 0], buffer_logical: [600, 500] },
    ]);
    for commit in &commits {
        let geom = commit.geometry.expect("every commit has window geometry");
        assert_eq!([geom[0], geom[1]], [0, 0], "window geometry origin stays at (0, 0)");
        assert_eq!([geom[2], geom[3]], commit.buffer_logical, "window geometry must match committed buffer size");
        assert_eq!(commit.attach_origin, [0, 0], "buffer attach origin stays at (0, 0)");
    }

    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

#[test]
fn every_launch_is_finished_once_on_the_main_window_and_the_first_ones_just_before_its_first_frame() {
    use ctk_runtime::platform::ChromeConfigure;
    #[derive(Debug, PartialEq)]
    enum Sent { Ack(u32), Activate(Vec<u32>), Commit }
    for supported in [true, false] {
        let (client, socket) = UnixStream::pair().unwrap();
        let mut server = SeatServer::new(socket);
        server.activation = supported.then_some(0);
        let conn = Connection::from_socket(client).unwrap();
        let launches = Launches::new(Some("own".into()));
        let shell = launched_wire_shell(conn.clone(), Arc::new(Contacts(mpsc::channel().0, mpsc::channel().0)), launches.clone());
        let xdg = loop {
            let (object, opcode, args) = server.request();
            if object == server.globals[1] && opcode == xdg_wm_base::REQ_GET_XDG_SURFACE_OPCODE { break args[0]; }
        };
        let next = |server: &mut SeatServer| loop {
            let (object, opcode, args) = server.request();
            if object == xdg && opcode == xdg_surface::REQ_ACK_CONFIGURE_OPCODE { return Some(Sent::Ack(args[0])); }
            if Some(object) == server.activation && opcode == xdg_activation_v1::REQ_ACTIVATE_OPCODE { return Some(Sent::Activate(args)); }
            if object == server.surface && opcode == wl_surface::REQ_COMMIT_OPCODE { return Some(Sent::Commit); }
            if object == server.globals[1] && opcode == xdg_wm_base::REQ_PONG_OPCODE { return None; }
        };
        let sent_until_pong = |server: &mut SeatServer, serial: u32| {
            server.event(server.globals[1], xdg_wm_base::EVT_PING_OPCODE, &[serial]);
            std::iter::from_fn(|| next(server)).collect::<Vec<_>>()
        };
        let activated = |server: &SeatServer, id: &str| supported.then(|| Sent::Activate([SeatServer::string(id), vec![server.surface]].concat()));
        launches.finish("second".into());
        assert_eq!(next(&mut server), Some(Sent::Commit), "a launch waits for the first frame");
        let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        shell.shared.composed_chrome.set_configure_committer(ready.compositor.composed_configure_committer().unwrap());
        let surface = ready.embedded.surface_lease.downcast_ref::<WlSurface>().unwrap();
        let present = |server: &mut SeatServer, serial: u32, generation: u64| {
            shell.shared.composed_chrome.queue_configure(ChromeConfigure { generation, serial, logical: [600, 500], physical: [600, 500] });
            shell.shared.composed_chrome.commit_configure(generation, [600, 500]);
            surface.commit();
            conn.flush().unwrap();
            server.flush();
        };
        present(&mut server, 10, 1);
        let expected: Vec<_> = [Some(Sent::Ack(10)), activated(&server, "own"), activated(&server, "second"), Some(Sent::Commit)].into_iter().flatten().collect();
        assert_eq!(sent_until_pong(&mut server, 2), expected);
        present(&mut server, 11, 2);
        assert_eq!(sent_until_pong(&mut server, 3), [Sent::Ack(11), Sent::Commit], "a later configure finishes nothing again");
        launches.finish("while idle".into());
        if supported { assert_eq!(next(&mut server), activated(&server, "while idle"), "an idle window finishes a launch at once"); }
        assert_eq!(sent_until_pong(&mut server, 4), []);
        ready.shell.send(ShellCmd::CloseWindow);
        shell.shell.join().unwrap().unwrap();
    }
}

#[test]
fn wayland_scale_change_raises_bound_and_refresh_preserves_it() {
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    server.output = Some([1440, 900]);
    let (contact_tx, content_rx) = mpsc::channel();
    let (time_tx, _) = mpsc::channel();
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(Contacts(contact_tx, time_tx)));
    let xdg = loop {
        let (object, opcode, args) = server.request();
        if object == server.globals[1] && opcode == xdg_wm_base::REQ_GET_XDG_SURFACE_OPCODE { break args[0]; }
    };
    let _ = server.wait_request(server.surface, wl_surface::REQ_COMMIT_OPCODE);
    server.event(xdg, xdg_surface::EVT_CONFIGURE_OPCODE, &[10]);
    server.roundtrip(11);
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert!(server.output_id != 0, "wl_output must be bound");

    let initial_epoch = shell.shared.shell.layout.load().geometry_epoch;
    let mut hits = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(ctk_scene::Rect::new(0.0, 0.0, 200.0, 200.0), true, None);
    shell.shared.ui.set_hit_regions(hits.build());

    server.event(server.output_id, wl_output::EVT_SCALE_OPCODE, &[2]);
    server.roundtrip(12);
    let scaled = shell.shared.shell.layout.load();
    assert_eq!(scaled.scale, 2.0);
    assert!(scaled.geometry_epoch > initial_epoch);
    assert_eq!(scaled.turned_at, scaled.geometry_epoch, "Wayland scale change must raise turned_at");

    server.event(server.output_id, wl_output::EVT_MODE_OPCODE, &[wl_output::Mode::Current.bits(), 1440, 900, 120_000]);
    server.roundtrip(13);
    let refreshed = shell.shared.shell.layout.load();
    assert_eq!(refreshed.refresh_hz, 120.0);
    assert_eq!(refreshed.turned_at, scaled.geometry_epoch, "Wayland refresh update must preserve turned_at");

    let _ = shell.ui_rx.try_iter().count();
    server.pointer_down(14);
    server.roundtrip(15);
    assert!(content_rx.try_iter().next().is_none(), "Down before new-scale hits accept must not reach content");
    assert!(
        shell.ui_rx.try_iter().all(|m| !matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
        "Down before new-scale hits accept must be refused on Wayland"
    );

    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}

#[test]
fn text_input_v3_requests_follow_keyboard_requests_across_enter_and_leave() {
    use wayland_protocols::wp::text_input::zv3::client::{zwp_text_input_manager_v3, zwp_text_input_v3};
    let (client, socket) = UnixStream::pair().unwrap();
    let mut server = SeatServer::new(socket);
    server.text_input_manager = Some(0);
    let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(Contacts(mpsc::channel().0, mpsc::channel().0)));
    let (mut xdg, mut top, mut ti) = (0, 0, 0);
    while top == 0 || ti == 0 || server.devices.contains(&0) {
        let (object, opcode, args) = server.request();
        if object == server.globals[1] && opcode == xdg_wm_base::REQ_GET_XDG_SURFACE_OPCODE { xdg = args[0]; }
        if object == xdg && opcode == xdg_surface::REQ_GET_TOPLEVEL_OPCODE { top = args[0]; }
        if Some(object) == server.text_input_manager && opcode == zwp_text_input_manager_v3::REQ_GET_TEXT_INPUT_OPCODE { ti = args[0]; }
    }
    let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();

    let decode = |opcode, args: &[u32]| match opcode {
        zwp_text_input_v3::REQ_ENABLE_OPCODE => "enable",
        zwp_text_input_v3::REQ_DISABLE_OPCODE => "disable",
        zwp_text_input_v3::REQ_SET_CONTENT_TYPE_OPCODE if args.get(1) == Some(&(zwp_text_input_v3::ContentPurpose::Number as u32)) => "content_type:number",
        zwp_text_input_v3::REQ_SET_CONTENT_TYPE_OPCODE => "content_type",
        zwp_text_input_v3::REQ_SET_SURROUNDING_TEXT_OPCODE => "surrounding",
        zwp_text_input_v3::REQ_SET_CURSOR_RECTANGLE_OPCODE => "cursor_rect",
        zwp_text_input_v3::REQ_COMMIT_OPCODE => "commit",
        other => panic!("unexpected zwp_text_input_v3 request {other}"),
    };
    let send_ime = |server: &mut SeatServer, state: ctk::ImeCursorState| {
        ready.shell.send(ShellCmd::SetImeState(state));
        ready.shell.send(ShellCmd::SetTitle(ctk_runtime::state::WindowTitle { text: "sync".into(), edited: false }));
        let mut reqs = Vec::new();
        loop {
            let (object, opcode, args) = server.request();
            if object == ti { reqs.push(decode(opcode, &args)); }
            if object == top && opcode == xdg_toplevel::REQ_SET_TITLE_OPCODE { break reqs; }
        }
    };
    let roundtrip_ti = |server: &mut SeatServer, serial: u32| {
        server.event(server.globals[1], xdg_wm_base::EVT_PING_OPCODE, &[serial]);
        let mut reqs = Vec::new();
        loop {
            let (object, opcode, args) = server.request();
            if object == ti { reqs.push(decode(opcode, &args)); }
            if object == server.globals[1] && opcode == xdg_wm_base::REQ_PONG_OPCODE {
                assert_eq!(args, [serial]);
                break reqs;
            }
        }
    };
    let field = |request, purpose, text: &str, cursor| ctk::ImeCursorState {
        enabled: true,
        keyboard_request: request,
        purpose,
        cursor_rect: ctk_scene::Rect::new(10.0, 20.0, 2.0, 18.0),
        surrounding_text: text.into(),
        cursor_byte: cursor,
        anchor_byte: cursor,
        ..ctk::ImeCursorState::default()
    };
    let enable_commit = ["enable", "content_type", "surrounding", "cursor_rect", "commit"];
    let number_state = ["content_type:number", "surrounding", "cursor_rect", "commit"];
    let number_enable = ["enable", "content_type:number", "surrounding", "cursor_rect", "commit"];

    assert_eq!(send_ime(&mut server, field(1, ctk::TextFieldKind::Text, "a", 1)), Vec::<&str>::new());
    assert_eq!(send_ime(&mut server, ctk::ImeCursorState::default()), Vec::<&str>::new());
    server.event(ti, zwp_text_input_v3::EVT_ENTER_OPCODE, &[server.surface]);
    assert_eq!(roundtrip_ti(&mut server, 10), Vec::<&str>::new(), "Show waiting then closed before Enter sends nothing at Enter");

    assert_eq!(send_ime(&mut server, field(2, ctk::TextFieldKind::Text, "hi", 2)), [enable_commit, enable_commit].concat(), "field opened after Enter commits enable twice");
    assert_eq!(send_ime(&mut server, field(3, ctk::TextFieldKind::Text, "hi", 2)), enable_commit, "same field with new keyboard_request sends one enable");
    assert_eq!(send_ime(&mut server, field(4, ctk::TextFieldKind::Number, "42", 2)), number_enable, "other field with new keyboard_request sends one enable");
    assert_eq!(send_ime(&mut server, field(4, ctk::TextFieldKind::Number, "420", 1)), number_state, "caret or text only commits without enable");

    server.event(ti, zwp_text_input_v3::EVT_LEAVE_OPCODE, &[server.surface]);
    server.event(ti, zwp_text_input_v3::EVT_ENTER_OPCODE, &[server.surface]);
    assert_eq!(roundtrip_ti(&mut server, 20), number_enable, "Leave then Enter without new request sends one enable");

    assert_eq!(send_ime(&mut server, ctk::ImeCursorState::default()), ["disable", "commit"], "field closed after Enter disables and commits");
    server.event(ti, zwp_text_input_v3::EVT_LEAVE_OPCODE, &[server.surface]);
    assert_eq!(roundtrip_ti(&mut server, 30), Vec::<&str>::new());
    assert_eq!(send_ime(&mut server, field(5, ctk::TextFieldKind::Text, "open", 4)), Vec::<&str>::new());
    server.event(ti, zwp_text_input_v3::EVT_ENTER_OPCODE, &[server.surface]);
    assert_eq!(roundtrip_ti(&mut server, 40), [enable_commit, enable_commit].concat(), "field opened before Enter commits enable twice at Enter");

    let mut reset_only = field(5, ctk::TextFieldKind::Text, "open", 4);
    reset_only.reset_seq = 1;
    assert_eq!(
        send_ime(&mut server, reset_only),
        [&["disable", "commit"][..], &enable_commit[..]].concat(),
        "reset without a waiting Show disables then enables once",
    );

    let mut reset_with_show = field(6, ctk::TextFieldKind::Text, "open", 4);
    reset_with_show.reset_seq = 2;
    assert_eq!(
        send_ime(&mut server, reset_with_show),
        [&["disable", "commit"][..], &enable_commit[..], &enable_commit[..]].concat(),
        "reset with a waiting Show disables then commits enable twice",
    );

    ready.shell.send(ShellCmd::CloseWindow);
    shell.shell.join().unwrap().unwrap();
}
