use super::*;
use ctk_runtime::router::ContentEventSink;
use ctk_runtime::state::SurfaceConfigure;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_E, VK_ESCAPE};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, CWPSTRUCT, GetCursor, GetWindowThreadProcessId,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_CALLWNDPROC, WM_NULL};

type ShellStep = Option<Box<dyn FnOnce(&RefCell<ShellState>, HWND) + Send>>;
const SHELL_STEP: usize = 0x4354_4b53;

unsafe extern "system" fn run_shell_step(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let msg = unsafe { &*(l.0 as *const CWPSTRUCT) };
        let state = unsafe { GetWindowLongPtrW(msg.hwnd, GWLP_USERDATA) } as *const RefCell<ShellState>;
        if msg.message == WM_NULL && msg.wParam.0 == SHELL_STEP
            && let Some(step) = unsafe { (*(msg.lParam.0 as *mut ShellStep)).take() }
            && let Some(cell) = unsafe { state.as_ref() }
        {
            step(cell, msg.hwnd);
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

struct NativeWindow {
    ready: ShellReady<Win32EmbeddedSurface>,
    shared: Arc<RuntimeCore>,
    ui: mpsc::Receiver<ShellUiMsg>,
    thread: Option<Box<dyn ctk_runtime::platform::ShellJoin>>,
}

impl NativeWindow {
    fn new(id: &str) -> Self { Self::with_size(id, [640, 480]) }
    fn with_size(id: &str, initial_size: [u32; 2]) -> Self {
        let platform = Box::new(Win32RuntimePlatform::new());
        let shared = Arc::new(RuntimeCore::default());
        let (comp, _rx) = mpsc::channel();
        let (ui, ui_rx) = mpsc::channel();
        let comp = CompSender::new(comp, platform.loop_host().register(ctk_runtime::platform::COMPOSITOR_STAGE, "ctk-comp").unwrap().waker);
        let (ready, _, thread) = platform.spawn_shell(ShellLaunchConfig {
            app_id: id.into(), title: id.into(), initial_size, min_size: [200, 200],
        }, shared.clone(), comp, ShellUiSender::from_channel(ui)).unwrap();
        Self { ready, shared, ui: ui_rx, thread: Some(thread) }
    }
    fn hwnd(&self) -> HWND { HWND(self.ready.embedded.hwnd as _) }
    fn on_shell(&self, step: impl FnOnce(&RefCell<ShellState>, HWND) + Send + 'static) {
        let owner = unsafe { GetWindowThreadProcessId(self.hwnd(), None) };
        let hook = unsafe { SetWindowsHookExW(WH_CALLWNDPROC, Some(run_shell_step), None, owner) }.unwrap();
        let mut step: ShellStep = Some(Box::new(step));
        self.message(WM_NULL, SHELL_STEP, (&mut step as *mut ShellStep) as isize);
        unsafe { UnhookWindowsHookEx(hook) }.unwrap();
        assert!(step.is_none(), "the shell thread did not run the step");
    }
    fn screen_point(&self, [x, y]: [f32; 2]) -> POINT {
        let (client, scale) = (self.client_rect(), self.shared.shell.layout.load().scale as f32);
        POINT { x: client.left + (x * scale).round() as i32, y: client.top + (y * scale).round() as i32 }
    }
    fn hit_test(&self, logical: [f32; 2]) -> u32 {
        let POINT { x, y } = self.screen_point(logical);
        let lparam = ((x & 0xFFFF) | ((y & 0xFFFF) << 16)) as isize;
        unsafe { SendMessageW(self.hwnd(), WM_NCHITTEST, None, Some(LPARAM(lparam))) }.0 as u32
    }
    fn message(&self, msg: u32, w: usize, l: isize) {
        unsafe { SendMessageW(self.hwnd(), msg, Some(WPARAM(w)), Some(LPARAM(l))); }
    }
    fn uninterrupted(&self, batch: &[(u32, usize, isize)]) -> HCURSOR {
        let (sent, cursor) = mpsc::channel();
        let batch = batch.to_vec();
        self.on_shell(move |_, hwnd| {
            for (msg, w, l) in batch { unsafe { SendMessageW(hwnd, msg, Some(WPARAM(w)), Some(LPARAM(l))); } }
            sent.send(unsafe { GetCursor() }.0 as usize).unwrap();
        });
        HCURSOR(cursor.recv().unwrap() as _)
    }
    fn command(&self, cmd: ShellCmd) {
        self.ready.shell.send(cmd);
        self.message(WM_APP_SHELL_CMD, 0, 0);
    }
    fn client_rect(&self) -> RECT {
        let mut rect = RECT::default();
        unsafe { GetClientRect(self.hwnd(), &mut rect) }.unwrap();
        let mut origin = POINT::default();
        assert!(unsafe { ClientToScreen(self.hwnd(), &mut origin) }.as_bool());
        rect.left += origin.x; rect.right += origin.x;
        rect.top += origin.y; rect.bottom += origin.y;
        rect
    }
    fn extent(&self) -> [u32; 2] {
        SurfaceConfigure::from_layout(&self.shared.shell.layout.load(), 1, false, 0).physical_extent()
    }
    fn cursor(&self) -> HCURSOR { self.uninterrupted(&[]) }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        self.ready.shell.send(ShellCmd::CloseWindow);
        self.thread.take().unwrap().join();
    }
}

#[test]
fn native_maximize_restore_and_dpi_publish_the_actual_client_allocation() {
    let window = NativeWindow::new("ctk.test.native-client-allocation");
    let normal = window.client_rect();
    let mut monitor = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    assert!(unsafe { GetMonitorInfoW(MonitorFromWindow(window.hwnd(), MONITOR_DEFAULTTONEAREST), &mut monitor) }.as_bool());
    for (command, expected) in [(ShellCmd::Maximize, monitor.rcWork), (ShellCmd::Unmaximize, normal),
        (ShellCmd::SetFullscreen(true), monitor.rcMonitor), (ShellCmd::SetFullscreen(false), normal)] {
        window.command(command);
        assert_eq!(window.client_rect(), expected);
        assert_eq!(window.extent(), [(expected.right - expected.left) as u32, (expected.bottom - expected.top) as u32]);
    }
    for dpi in [96, 144, 192] {
        let mut outer = RECT::default();
        unsafe { GetWindowRect(window.hwnd(), &mut outer) }.unwrap();
        outer.right = outer.left + 1031;
        outer.bottom = outer.top + 785;
        window.message(WM_DPICHANGED, dpi | (dpi << 16), (&outer as *const RECT) as isize);
        let client = window.client_rect();
        assert_eq!(window.shared.shell.layout.load().scale, dpi as f64 / 96.);
        assert_eq!(window.extent(), [(client.right - client.left) as u32, (client.bottom - client.top) as u32]);
    }
}

#[test]
fn in_window_menu_routes_window_presses_and_nonmodal_panel_preserves_parent_capture() {
    let window = NativeWindow::new("ctk.test.nonmodal-paint-surface");
    let scale = window.shared.shell.layout.load().scale as f32;
    let point = |x: f32, y: f32| ((x * scale).round() as isize) | (((y * scale).round() as isize) << 16);
    let mut hits = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(Rect::new(10., 10., 400., 250.), true, None);
    let visible = Rect::new(60., 60., 120., 120.);
    let panel_id = ctk_scene::SurfaceId::popover(3);
    let idx = hits.push(visible, true, None);
    hits.set_surface(idx, Some(panel_id));
    let mut regions = hits.build().with_surfaces(
        std::sync::Arc::from([ctk_scene::SurfaceEntry {
            id: panel_id,
            parent: None,
            preset: ctk_scene::SurfacePreset::POPUP_PASS_THROUGH,
            steered_by: ctk_scene::SteerKeys::EMPTY,
        }]),
        8.0,
    );
    window.shared.ui.publish_presented_hits(19, regions.clone());
    window.uninterrupted(&[(WM_LBUTTONDOWN, 1, point(100., 100.)), (WM_MOUSEMOVE, 1, point(240., 120.)), (WM_LBUTTONUP, 0, point(240., 120.))]);
    let mut packets = Vec::new();
    for message in window.ui.try_iter() {
        match message {
            ShellUiMsg::Pointer { phase, press_grant, position_logical: [x, _], .. } =>
                packets.push((phase, press_grant.is_some(), x.round() as i32)),
            ShellUiMsg::SurfacesDismissed { ids, .. }
                if ids.iter().any(|id| id.owner == ctk_scene::SurfaceOwner::Menu) =>
                panic!("the nonmodal panel dismissed a menu"),
            _ => {}
        }
    }
    assert_eq!(packets.first(), Some(&(PointerPhase::Down, true, 100)));
    assert!(packets.contains(&(PointerPhase::Move, false, 240)));
    assert_eq!(packets.last(), Some(&(PointerPhase::Up, false, 240)));

    regions.4 = Some(ctk_scene::PresentedMenu {
        generation: 4,
        panes: vec![ctk_scene::PresentedMenuPane {
            id: 4,
            rows_id: 44,
            outline: ctk_scene::PopupOutline::rectangular(visible),
            rows: vec![].into(),
        }].into(),
    });
    let regions = regions.with_surfaces(
        std::sync::Arc::from([ctk_scene::SurfaceEntry {
            id: ctk_scene::SurfaceId::menu(4),
            parent: None,
            preset: ctk_scene::SurfacePreset::POPUP_MODAL,
            steered_by: ctk_scene::SteerKeys::EMPTY,
        }]),
        8.0,
    );
    window.shared.ui.publish_presented_hits(20, regions);
    window.message(WM_LBUTTONDOWN, 1, point(100., 100.));
    assert!(window.ui.try_iter().any(|message| matches!(message, ShellUiMsg::MenuPointerClick {
        generation: 4, rows_id: 44, position_logical: [x, y], ..
    } if (x - 100.).abs() < 1. && (y - 100.).abs() < 1.)));
    window.message(WM_LBUTTONUP, 0, point(100., 100.));
}

#[test]
fn captured_client_reentry_applies_the_current_native_cursor_without_setcursor() {
    let window = NativeWindow::new("ctk.test.native-cursor-source");
    window.message(WM_SETCURSOR, window.hwnd().0 as usize, HTCLIENT as isize);
    window.command(ShellCmd::SetCursor(ctk::CursorDecision::uniform(CursorIcon::Hidden)));
    assert!(window.cursor().is_invalid());
    window.message(WM_LBUTTONDOWN, 1, 20 | (20 << 16));
    window.message(WM_MOUSELEAVE, 0, 0);
    window.command(ShellCmd::SetCursor(ctk::CursorDecision::uniform(CursorIcon::Text)));
    let cursor = window.uninterrupted(&[(WM_MOUSEMOVE, 1, 30 | (30 << 16))]);
    assert_eq!(cursor, unsafe { LoadCursorW(None, IDC_IBEAM) }.unwrap());
    window.message(WM_LBUTTONUP, 0, 30 | (30 << 16));
}

mod surface_pro { include!("../../tests/fixtures/surface_pro_taps.rs"); }

const TOUCH_REPLAY: usize = 0x4354_4b54;

unsafe extern "system" fn replay_touch(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let msg = unsafe { &*(l.0 as *const CWPSTRUCT) };
        if msg.message == WM_NULL && msg.wParam.0 == TOUCH_REPLAY
            && let Some(contact) = surface_pro::CONTACTS.get(msg.lParam.0 as usize)
        {
            let state = unsafe { GetWindowLongPtrW(msg.hwnd, GWLP_USERDATA) } as *const RefCell<ShellState>;
            if let Some(cell) = unsafe { state.as_ref() } && let Ok(mut state) = cell.try_borrow_mut() {
                let ratio = (unsafe { GetDpiForWindow(msg.hwnd) }) as f32 / 192.;
                for (frame, &(message, wparam, flags, pixel, ticks, _, _)) in contact.messages.iter().enumerate() {
                    let [x,y] = pixel.map(|p| (p as f32 * ratio).round() as i32);
                    let mut point = POINT { x, y };
                    if unsafe { ClientToScreen(msg.hwnd, &mut point) }.as_bool() {
                        let id = pointer_id_from_wparam(WPARAM(wparam));
                        let info = POINTER_INFO { pointerType: PT_TOUCH, pointerId: id, frameId: frame as u32,
                            pointerFlags: windows::Win32::UI::Input::Pointer::POINTER_FLAGS(flags),
                            ptPixelLocation: point, PerformanceCount: ticks, ..Default::default() };
                        state.route_touch_frames(message, id, 1, &[info]);
                    }
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

#[test]
fn recorded_surface_pro_button_tab_and_rail_use_the_hwnd_origin_and_monitor_dpi() {
    use windows::Win32::UI::HiDpi::{AreDpiAwarenessContextsEqual, GetWindowDpiAwarenessContext};

    let window = NativeWindow::with_size("ctk.test.surface-pro-contacts", [1440, 912]);
    window.command(ShellCmd::SetLogicalSize([1440, 912]));
    let hwnd = window.hwnd();
    unsafe { SetWindowPos(hwnd, None, 73, 91, 0, 0, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE) }.unwrap();
    let client = window.client_rect();
    assert!(client.left != 0 && client.top != 0);
    assert!(unsafe { AreDpiAwarenessContextsEqual(GetWindowDpiAwarenessContext(hwnd), DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.as_bool());
    let dpi = unsafe { GetDpiForWindow(hwnd) } as f32;
    let scale = dpi / 96.;
    assert_eq!(window.shared.shell.layout.load().scale as f32, scale);
    let mut hits = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
    for contact in &surface_pro::CONTACTS {
        let [x,y,w,h] = contact.bounds_px.map(|p| p as f32 / 2.);
        let [px, py] = contact.messages[0].3.map(|p| (p as f32 * dpi / 192.).round() as i32);
        assert!((0..client.right - client.left).contains(&px) && (0..client.bottom - client.top).contains(&py));
        hits.push(Rect::new(x,y,w,h), true, None);
    }
    window.shared.ui.publish_presented_hits(17, hits.build());
    let owner = unsafe { GetWindowThreadProcessId(hwnd, None) };
    let hook = unsafe { SetWindowsHookExW(WH_CALLWNDPROC, Some(replay_touch), None, owner) }.unwrap();
    for (index, contact) in surface_pro::CONTACTS.iter().enumerate() {
        window.message(WM_NULL, TOUCH_REPLAY, index as isize);
        let events: Vec<_> = window.ui.try_iter().filter_map(|msg| match msg {
            ShellUiMsg::Pointer { source, phase, position_logical, press_grant, presentation, input_ns, .. } =>
                Some((source, phase, position_logical, press_grant, presentation, input_ns)),
            _ => None,
        }).collect();
        let received = contact.messages.iter().filter(|m| matches!(m.6, Some(PointerPhase::Down | PointerPhase::Move | PointerPhase::Up)));
        assert_eq!(events.len(), received.clone().count());
        let source = PointerSource::Touch { id: index as u64 + 1 };
        for ((actual_source, phase, point, grant, frame, device_ns), sample) in events.into_iter().zip(received) {
            let expected_point = sample.3.map(|v| (v as f32 * dpi / 192.).round() / scale);
            assert_eq!((actual_source, Some(phase)), (source, sample.6));
            for (actual, expected) in point.into_iter().zip(expected_point) { assert!((actual - expected).abs() < 0.001); }
            assert_eq!(device_ns, qpc_count_to_ns(sample.4 as i64));
            assert_eq!(grant.is_some(), phase == PointerPhase::Down);
            assert_eq!(frame.map(|f| f.scene_seq), (phase == PointerPhase::Down).then_some(17));
        }
    }
    unsafe { UnhookWindowsHookEx(hook) }.unwrap();
}

#[test]
fn caption_regions_answer_htcaption_while_controls_menus_and_the_resize_band_keep_theirs() {
    let window = NativeWindow::new("ctk.test.caption-hit-test");
    let mut hits = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
    let caption = hits.push(Rect::new(0., 0., 640., 48.), true, None);
    hits.set_window_part(caption, ctk_scene::WindowPart::Caption);
    hits.push(Rect::new(100., 8., 120., 32.), true, None);
    let maximize = hits.push(Rect::new(560., 8., 32., 32.), true, None);
    hits.set_window_part(maximize, ctk_scene::WindowPart::Maximize);
    window.shared.ui.publish_presented_hits(23, hits.clone().build());
    assert_eq!(window.hit_test([400., 30.]), HTCAPTION);
    assert_eq!(window.hit_test([570., 20.]), HTMAXBUTTON);
    assert_eq!(window.hit_test([150., 30.]), HTCLIENT);
    assert_eq!(window.hit_test([400., 200.]), HTCLIENT);
    assert_eq!(window.hit_test([400., 0.]), HTTOP);
    let mut regions = hits.build();
    regions.4 = Some(ctk_scene::PresentedMenu {
        generation: 5,
        panes: vec![ctk_scene::PresentedMenuPane {
            id: 5,
            rows_id: 5,
            outline: ctk_scene::PopupOutline::rectangular(Rect::new(300., 100., 120., 120.)),
            rows: vec![].into(),
        }].into(),
    });
    window.shared.ui.publish_presented_hits(24, regions);
    assert_eq!(window.hit_test([400., 30.]), HTCLIENT, "a press outside an open menu dismisses it before any window move");
}

#[test]
fn moving_between_the_client_area_and_the_maximize_button_keeps_the_pointer_in_the_window() {
    let window = NativeWindow::new("ctk.test.maximize-hover");
    window.on_shell(|cell, _| {
        let mut state = cell.borrow_mut();
        (state.tracking_mouse_leave, state.tracking_maximize_leave, state.pointer_in_client) = (false, true, true);
    });
    window.message(WM_MOUSELEAVE, 0, 0);
    window.on_shell(|cell, _| assert!(cell.borrow().pointer_in_client, "the client leave that follows a move onto Maximize keeps its hover"));
    window.on_shell(|cell, _| cell.borrow_mut().tracking_mouse_leave = true);
    window.message(WM_NCMOUSELEAVE, 0, 0);
    window.on_shell(|cell, _| assert!(cell.borrow().pointer_in_client, "the Maximize leave that follows a move into the client keeps its hover"));
    window.message(WM_MOUSELEAVE, 0, 0);
    window.on_shell(|cell, _| assert!(!cell.borrow().pointer_in_client, "leaving the window ends the hover"));
}

#[test]
fn closing_the_window_menu_or_a_keyboard_move_reports_the_modifiers_held_now() {
    let window = NativeWindow::new("ctk.test.menu-loop-modifiers");
    for msg in [WM_EXITMENULOOP, WM_EXITSIZEMOVE] {
        let _ = window.ui.try_iter().count();
        window.message(msg, 0, 0);
        let reported: Vec<_> = window.ui.try_iter().filter_map(|sent| match sent {
            ShellUiMsg::Key { key: ctk::KeyEvent::Modifiers(modifiers), .. } => Some(modifiers),
            _ => None,
        }).collect();
        assert_eq!(reported, [ctk::KeyModifiers::default()], "message {msg:#x} reports that Alt is no longer held");
    }
}

fn keys_reaching_the_app_after(window: &NativeWindow, keys: &'static [(u16, u32)], open_menu: impl FnOnce(HWND) + Send + 'static) -> (Vec<u32>, bool) {
    let _ = window.ui.try_iter().count();
    window.on_shell(move |_, hwnd| {
        for &(vk, scan) in keys {
            for (msg, flags) in [(WM_KEYDOWN, 0), (WM_KEYUP, 3 << 30)] {
                let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(vk as usize), LPARAM((1 | (scan << 16) | flags) as isize)) };
            }
        }
        open_menu(hwnd);
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE) }.as_bool() {
            let _ = unsafe { TranslateMessage(&msg) };
            unsafe { DispatchMessageW(&msg) };
        }
    });
    let (mut pressed, mut menu_closed) = (Vec::new(), false);
    for sent in window.ui.try_iter() {
        match sent {
            ShellUiMsg::Key { key: ctk::KeyEvent::Press { key, .. }, .. } => pressed.push(key.keysym),
            ShellUiMsg::Key { key: ctk::KeyEvent::Modifiers(_), .. } => menu_closed = true,
            _ => {}
        }
    }
    (pressed, menu_closed)
}

#[test]
fn esc_closes_the_alt_space_window_menu_and_the_next_key_reaches_the_app() {
    let window = NativeWindow::new("ctk.test.alt-space-menu");
    let e = crate::keys::vk_to_keysym(VK_E.0, false, ctk::KeyModifiers::default(), "");
    let (pressed, menu_closed) = keys_reaching_the_app_after(&window, &[(VK_ESCAPE.0, 0x01), (VK_E.0, 0x12)], |hwnd| unsafe {
        SendMessageW(hwnd, WM_SYSCOMMAND, Some(WPARAM(SC_KEYMENU as usize)), Some(LPARAM(' ' as isize)));
    });
    assert!(menu_closed, "the window menu opened and closed");
    assert_eq!(pressed, [e], "Esc only closes the menu, and E reaches the app instead of the menu");
}

#[test]
fn right_clicking_the_empty_header_opens_the_window_menu() {
    let window = NativeWindow::new("ctk.test.caption-menu");
    let at = window.screen_point([200.0, 12.0]);
    let (pressed, menu_closed) = keys_reaching_the_app_after(&window, &[(VK_ESCAPE.0, 0x01)], move |hwnd| unsafe {
        SendMessageW(hwnd, WM_NCRBUTTONUP, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(((at.x & 0xFFFF) | ((at.y & 0xFFFF) << 16)) as isize)));
    });
    assert!(menu_closed, "the window menu opened and closed");
    assert_eq!(pressed, Vec::<u32>::new(), "Esc closed the window menu");
}

#[test]
fn touch_on_a_control_keeps_its_capture_and_a_window_move_handoff_follows_the_screen_until_release() {
    static FRAME: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    fn touch(cell: &RefCell<ShellState>, hwnd: HWND, message: u32, id: u32, point: POINT, flags: u32) {
        let info = POINTER_INFO { pointerType: PT_TOUCH, pointerId: id, frameId: FRAME.fetch_add(1, Ordering::Relaxed), ptPixelLocation: point,
            pointerFlags: windows::Win32::UI::Input::Pointer::POINTER_FLAGS(flags), ..Default::default() };
        let outcome = {
            let mut state = cell.borrow_mut();
            if state.contact_move.is_some_and(|drag| drag.pointer_id == id) {
                state.follow_contact_move(message, &info)
            } else {
                state.route_touch_frames(message, id, 1, &[info]);
                PointerOutcome::Handled
            }
        };
        apply_pointer_outcome(cell, hwnd, outcome);
    }
    const HELD: u32 = 0x6;
    let window = NativeWindow::new("ctk.test.contact-window-move");
    let mut hits = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(Rect::new(100., 8., 120., 32.), true, None);
    window.shared.ui.publish_presented_hits(29, hits.build());
    let path = [[150., 24.], [160., 24.], [175., 26.], [190., 30.], [200., 90.], [205., 160.]].map(|p| window.screen_point(p));
    window.on_shell(move |cell, hwnd| {
        touch(cell, hwnd, WM_POINTERDOWN, 41, path[0], HELD);
        for point in &path[1..] { touch(cell, hwnd, WM_POINTERUPDATE, 41, *point, HELD); }
        touch(cell, hwnd, WM_POINTERUP, 41, path[5], 0);
    });
    let packets: Vec<_> = window.ui.try_iter().filter_map(|msg| match msg {
        ShellUiMsg::Pointer { phase, position_logical, .. } => Some((phase, position_logical)),
        _ => None,
    }).collect();
    assert_eq!(packets.iter().map(|(phase, _)| *phase).collect::<Vec<_>>(),
        [PointerPhase::Down, PointerPhase::Move, PointerPhase::Move, PointerPhase::Move, PointerPhase::Move, PointerPhase::Move, PointerPhase::Up]);
    assert!(packets.windows(2).all(|pair| pair[1].1[0] > pair[0].1[0] || pair[1].0 == PointerPhase::Up));
    assert!((packets[5].1[1] - 160.).abs() < 1., "the contact keeps tracking after it leaves the control");

    let start = window.screen_point([150., 24.]);
    window.on_shell(move |cell, hwnd| touch(cell, hwnd, WM_POINTERDOWN, 42, start, HELD));
    let grant = window.ui.try_iter().find_map(|msg| match msg {
        ShellUiMsg::Pointer { phase: PointerPhase::Down, press_grant, .. } => press_grant,
        _ => None,
    }).unwrap();
    window.command(ShellCmd::StartMove(grant));
    assert!(window.ui.try_iter().any(|msg| matches!(msg, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, .. })));
    let mut before = RECT::default();
    unsafe { GetWindowRect(window.hwnd(), &mut before) }.unwrap();
    window.on_shell(move |cell, hwnd| {
        touch(cell, hwnd, WM_POINTERUPDATE, 42, POINT { x: start.x + 2, y: start.y + 3 }, HELD);
        touch(cell, hwnd, WM_POINTERUPDATE, 42, POINT { x: start.x + 32, y: start.y + 43 }, HELD);
        touch(cell, hwnd, WM_POINTERUP, 42, POINT { x: start.x + 32, y: start.y + 43 }, 0);
    });
    let mut after = RECT::default();
    unsafe { GetWindowRect(window.hwnd(), &mut after) }.unwrap();
    assert_eq!([after.left - before.left, after.top - before.top], [30, 40]);
    assert!(!window.ui.try_iter().any(|msg| matches!(msg, ShellUiMsg::Pointer { .. })), "a moving contact never reaches the UI");
    let next = window.screen_point([150., 24.]);
    window.on_shell(move |cell, hwnd| touch(cell, hwnd, WM_POINTERDOWN, 42, next, HELD));
    assert!(window.ui.try_iter().any(|msg| matches!(msg, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
        "the released contact id routes to the UI again");
}

#[test]
fn pen_hover_from_the_resize_edge_into_the_client_applies_the_requested_cursor() {
    let window = NativeWindow::new("ctk.test.pen-edge-cursor");
    let pen = Some(ctk::CursorDevice::Pen(7));
    let edge = window.uninterrupted(&[(WM_SETCURSOR, window.hwnd().0 as usize, HTTOP as isize | ((WM_MOUSEMOVE as isize) << 16))]);
    assert_eq!(edge, unsafe { LoadCursorW(None, IDC_SIZENS) }.unwrap(), "the top band shows the resize shape");
    window.command(ShellCmd::SetCursor(ctk::CursorDecision::uniform(CursorIcon::Hidden)));
    window.on_shell(move |cell, _| cell.borrow_mut().contact_cursor_input(WM_POINTERUPDATE, pen));
    assert!(window.cursor().is_invalid(), "a client pen hover applies the canvas cursor without WM_SETCURSOR");
    window.on_shell(move |cell, _| cell.borrow_mut().contact_cursor_input(WM_POINTERLEAVE, pen));
    let mut decision = ctk::CursorDecision::uniform(CursorIcon::Hidden);
    decision.devices[0] = Some((ctk::CursorDevice::Pointer, CursorIcon::Text));
    window.command(ShellCmd::SetCursor(decision));
    let cursor = window.uninterrupted(&[(WM_MOUSEMOVE, 0, 30 | (30 << 16))]);
    assert_eq!(cursor, unsafe { LoadCursorW(None, IDC_IBEAM) }.unwrap(), "the mouse shows its own decision");
    window.on_shell(move |cell, _| cell.borrow_mut().contact_cursor_input(WM_POINTERUPDATE, pen));
    assert!(window.cursor().is_invalid(), "the pen shows its own decision");
}

#[test]
fn a_pen_leaving_range_leaves_the_mouse_there_without_showing_it_until_it_moves() {
    let window = NativeWindow::new("ctk.test.pen-mouse-position");
    let [start, pen] = [[80., 90.], [420., 300.]].map(|point| window.screen_point(point));
    let mouse = || { let mut at = POINT::default(); unsafe { GetCursorPos(&mut at) }.unwrap(); at };
    let leave = |flags, buttons| window.on_shell(move |cell, _| {
        let mut state = cell.borrow_mut();
        state.mouse_buttons_down = buttons;
        state.contact_cursor_input(WM_POINTERLEAVE, Some(ctk::CursorDevice::Pen(7)));
        state.leave_mouse_at_pen(&POINTER_INFO { pointerType: PT_PEN, ptPixelLocation: pen, pointerFlags: flags, ..Default::default() });
        state.mouse_buttons_down = 0;
    });
    unsafe { SetCursorPos(start.x, start.y) }.unwrap();
    leave(POINTER_FLAG_INRANGE, 0);
    assert_eq!(mouse(), start, "a pen crossing the window edge keeps the mouse");
    leave(POINTER_FLAGS(0), 1);
    assert_eq!(mouse(), start, "a mouse drag keeps the mouse");
    leave(POINTER_FLAGS(0), 0);
    assert_eq!(mouse(), pen);
    let client = window.client_rect();
    let shown = |at: POINT| {
        let [x, y] = [at.x - client.left, at.y - client.top].map(|v| v as isize);
        window.message(WM_MOUSEMOVE, 0, x | (y << 16));
        let (device, shown) = mpsc::channel();
        window.on_shell(move |cell, _| device.send(cell.borrow().cursor_device).unwrap());
        shown.recv().unwrap()
    };
    for late in [start, pen] { assert_eq!(shown(late), ctk::CursorDevice::Pen(7), "a late mouse message keeps the pen's cursor"); }
    unsafe { SetCursorPos(pen.x + 1, pen.y) }.unwrap();
    assert_eq!(shown(POINT { x: pen.x + 1, ..pen }), ctk::CursorDevice::Pointer);
}

#[test]
fn an_oversized_window_opens_maximized_and_restores_onto_the_work_area() {
    let window = NativeWindow::with_size("ctk.test.restore-stale-normal", [4000, 3000]);
    let hwnd = window.hwnd();
    let (work, _) = monitor_areas(hwnd).unwrap();
    assert!(unsafe { IsZoomed(hwnd) }.as_bool(), "a window as large as the display opens maximized");
    window.message(WM_SYSCOMMAND, SC_RESTORE as usize, 0);
    let mut outer = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut outer) }.unwrap();
    assert_eq!(fit_to_work_area(rect_edges(outer), work), rect_edges(outer), "the default frame starts inside the work area");
    assert!(outer.right - outer.left < work[2] - work[0] && outer.bottom - outer.top < work[3] - work[1]);
    let mut placement = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe { GetWindowPlacement(hwnd, &mut placement) }.unwrap();
    placement.rcNormalPosition = RECT { left: work[0] - 300, top: work[1] + 200, right: work[2] + 900, bottom: work[3] + 600 };
    placement.showCmd = SW_MAXIMIZE.0 as u32;
    unsafe { SetWindowPlacement(hwnd, &placement) }.unwrap();
    assert!(unsafe { IsZoomed(hwnd) }.as_bool());
    window.message(WM_SYSCOMMAND, SC_RESTORE as usize, 0);
    unsafe { GetWindowRect(hwnd, &mut outer) }.unwrap();
    assert!(!unsafe { IsZoomed(hwnd) }.as_bool());
    assert_eq!(rect_edges(outer), work);
}

#[test]
fn a_two_finger_pointer_frame_reaches_the_canvas_as_one_batch() {
    struct Batches(mpsc::Sender<Vec<(PointerPhase, i32)>>);
    impl ContentEventSink for Batches {
        fn on_content_event(&self, event: RoutedContentEvent) {
            if let RoutedContentEvent::Touch(touches) = event {
                let _ = self.0.send(touches.iter().map(|touch| (touch.phase, touch.position_physical[0].round() as i32)).collect());
            }
        }
    }
    const DOWN: u32 = 0x10000 | 0x6;
    const MOVE: u32 = 0x20000 | 0x6;
    let window = NativeWindow::new("ctk.test.touch-frame");
    let (sent, batches) = mpsc::channel();
    let [left, right] = [[300., 200.], [400., 200.]].map(|point| window.screen_point(point));
    let origin = window.client_rect().left;
    window.on_shell(move |cell, _| {
        let mut state = cell.borrow_mut();
        let (content, bind) = ContentSinkSlot::new();
        bind.send(Arc::new(Batches(sent))).unwrap();
        state.content = content;
        let shared = state.shared.clone();
        state.content.sync(&shared);
        let info = |id, frame, point: POINT, flags| POINTER_INFO { pointerType: PT_TOUCH, pointerId: id, frameId: frame,
            ptPixelLocation: point, pointerFlags: POINTER_FLAGS(flags), ..Default::default() };
        state.route_touch_frames(WM_POINTERDOWN, 61, 1, &[info(61, 1, left, DOWN)]);
        state.route_touch_frames(WM_POINTERDOWN, 62, 2, &[info(61, 2, left, MOVE), info(62, 2, right, DOWN)]);
        let apart = |frame, by| [info(61, frame, POINT { x: left.x - by, ..left }, MOVE), info(62, frame, POINT { x: right.x + by, ..right }, MOVE)];
        let moved = [apart(5, 30), apart(4, 20), apart(3, 10)].concat();
        state.route_touch_frames(WM_POINTERUPDATE, 61, 2, &moved);
        state.route_touch_frames(WM_POINTERUPDATE, 62, 2, &moved);
    });
    let [left, right] = [left, right].map(|point| point.x - origin);
    let apart = |by| vec![(PointerPhase::Move, left - by), (PointerPhase::Move, right + by)];
    assert_eq!(batches.try_iter().collect::<Vec<_>>(),
        [vec![(PointerPhase::Down, left)], vec![(PointerPhase::Move, left), (PointerPhase::Down, right)], apart(10), apart(20), apart(30)]);
}

#[test]
fn a_busy_window_still_draws_through_every_mouse_point() {
    struct Points(mpsc::Sender<(PointerPhase, [i32; 2], u64)>);
    impl ContentEventSink for Points {
        fn on_content_event(&self, event: RoutedContentEvent) {
            if let RoutedContentEvent::Pointer { phase, position_physical, time, .. } = event {
                let _ = self.0.send((phase, position_physical.map(|value| value.round() as i32), time.event_ns));
            }
        }
    }
    let window = NativeWindow::new("ctk.test.mouse-trail");
    let (sent, points) = mpsc::channel();
    let path = [[100., 100.], [140., 220.], [180., 100.], [220., 220.], [260., 100.]].map(|point| window.screen_point(point));
    let client = window.client_rect();
    let drawn = path.map(|at| [at.x - client.left, at.y - client.top]);
    window.on_shell(move |cell, _| {
        let mut state = cell.borrow_mut();
        let (content, bind) = ContentSinkSlot::new();
        bind.send(Arc::new(Points(sent))).unwrap();
        state.content = content;
        let shared = state.shared.clone();
        state.content.sync(&shared);
        let [start, end] = [drawn[0], drawn[4]].map(|[x, y]| LPARAM((x | (y << 16)) as isize));
        unsafe { SetCursorPos(path[0].x, path[0].y) }.unwrap();
        state.handle_mouse_button(MouseButton::Primary, true, start);
        for at in &path[1..] {
            std::thread::sleep(std::time::Duration::from_millis(5));
            unsafe { SetCursorPos(at.x, at.y) }.unwrap();
        }
        state.handle_mouse_move(end, false);
        state.handle_mouse_button(MouseButton::Primary, false, end);
    });
    let points: Vec<_> = points.try_iter().collect();
    assert_eq!(points.first().map(|point| point.0), Some(PointerPhase::Down));
    assert_eq!(points.last().map(|point| point.0), Some(PointerPhase::Up));
    assert!(points.iter().map(|point| point.2).is_sorted());
    let mut through: Vec<_> = points.iter().map(|point| point.1).collect();
    through.dedup();
    assert_eq!(through, drawn);
}

#[test]
fn win3_a_session_end_returns_only_after_the_requested_close_has_closed_the_window() {
    struct CloseFromOwner(Arc<dyn ctk_runtime::platform::ShellHandle>);
    impl ContentEventSink for CloseFromOwner {
        fn on_content_event(&self, event: RoutedContentEvent) {
            if let RoutedContentEvent::RequestClose(CloseKind::Shutdown) = event {
                let shell = Arc::clone(&self.0);
                std::thread::spawn(move || shell.send(ShellCmd::CloseWindow));
            }
        }
    }
    let window = NativeWindow::new("ctk.test.end-session");
    let shell = Arc::clone(&window.ready.shell);
    window.on_shell(move |cell, _| {
        let mut state = cell.borrow_mut();
        let (content, bind) = ContentSinkSlot::new();
        bind.send(Arc::new(CloseFromOwner(shell))).unwrap();
        state.content = content;
        let shared = state.shared.clone();
        state.content.sync(&shared);
    });
    window.message(WM_ENDSESSION, 1, 0);
    assert!(!unsafe { IsWindow(Some(window.hwnd())) }.as_bool());
}
