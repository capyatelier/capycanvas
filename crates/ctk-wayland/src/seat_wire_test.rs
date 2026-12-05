use super::*;
use std::{io::Read, os::unix::net::UnixStream, time::Duration};
use wayland_client::protocol::{wl_callback, wl_compositor, wl_display};

const GLOBALS: [&str; 3] = ["wl_compositor", "xdg_wm_base", "wl_seat"];
const VERSIONS: [u32; 3] = [6, 6, 9];

struct SeatServer {
    socket: UnixStream,
    registry: u32,
    globals: [u32; 4],
    color_version: Option<u32>,
    surface: u32,
    devices: [u32; 3],
    created: Vec<u32>,
    released: Vec<u32>,
}

impl SeatServer {
    fn new(socket: UnixStream) -> Self {
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        Self { socket, registry: 0, globals: [0; 4], color_version: None, surface: 0, devices: [0; 3], created: Vec::new(), released: Vec::new() }
    }

    fn event(&mut self, object: u32, opcode: u16, args: &[u32]) {
        let size = (2 + args.len()) as u32 * 4;
        let words = [object, size << 16 | u32::from(opcode)];
        for word in words.iter().chain(args) {
            self.socket.write_all(&word.to_ne_bytes()).unwrap();
        }
    }

    fn announce_globals(&mut self) {
        let globals = GLOBALS.into_iter().zip(VERSIONS).chain(self.color_version.map(|v| ("wp_color_manager_v1", v)));
        for (index, (name, version)) in globals.enumerate() {
            let mut bytes = name.as_bytes().to_vec();
            bytes.push(0);
            let mut args = vec![index as u32 + 1, bytes.len() as u32];
            bytes.resize(bytes.len().next_multiple_of(4), 0);
            args.extend(bytes.as_chunks::<4>().0.iter().copied().map(u32::from_ne_bytes));
            args.push(version);
            self.event(self.registry, wl_registry::EVT_GLOBAL_OPCODE, &args);
        }
    }

    fn request(&mut self) -> (u32, u16, Vec<u32>) {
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
        self.event(self.globals[1], xdg_wm_base::EVT_PING_OPCODE, &[serial]);
        assert_eq!(self.wait_request(self.globals[1], xdg_wm_base::REQ_PONG_OPCODE), [serial]);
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
            RoutedContentEvent::Touch { phase, time, .. } => {
                self.1.send(time).unwrap();
                self.0.send(phase).unwrap();
            }
            RoutedContentEvent::Pointer { phase, .. } => self.0.send(phase).unwrap(),
            _ => {}
        }
    }
}

struct WireShell {
    comp_rx: mpsc::Receiver<CompMsg>,
    ui_rx: mpsc::Receiver<ShellUiMsg>,
    ready_rx: mpsc::Receiver<Result<ShellReady<WaylandEmbeddedSurface>, String>>,
    shell: std::thread::JoinHandle<Result<(), String>>,
}

fn wire_shell(conn: Connection, sink: Arc<dyn ContentEventSink>) -> WireShell {
    let (ui_tx, ui_rx) = mpsc::channel();
    let (comp_tx, comp_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (bind_tx, bind_rx) = mpsc::channel();
    bind_tx.send(sink).unwrap();
    let shell = std::thread::spawn(move || run_shell(conn, ShellLaunchConfig {
        app_id: "ctk.wire-test".into(), title: String::new(), initial_size: [600, 500], min_size: [200, 200],
    }, Arc::new(RuntimeCore::default()), CompSender::new(comp_tx, Arc::new(EventFdLoopWaker::new().unwrap())),
       ShellUiSender::from_channel(ui_tx), ready_tx, bind_rx));

    WireShell { comp_rx, ui_rx, ready_rx, shell }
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
