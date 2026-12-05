use super::*;
use ctk_runtime::state::SurfaceConfigure;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, CWPSTRUCT, GetCursor, GetWindowThreadProcessId,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_CALLWNDPROC, WM_NULL};

unsafe extern "system" fn observe_cursor(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let msg = unsafe { &*(l.0 as *const CWPSTRUCT) };
        if msg.message == WM_NULL && msg.wParam.0 == CURSOR_QUERY {
            OBSERVED_CURSOR.store(unsafe { GetCursor() }.0 as usize, Ordering::SeqCst);
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}
const CURSOR_QUERY: usize = 0x4354_4b43;
static OBSERVED_CURSOR: AtomicUsize = AtomicUsize::new(usize::MAX);

struct NativeWindow {
    ready: ShellReady<Win32EmbeddedSurface>,
    shared: Arc<RuntimeCore>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl NativeWindow {
    fn new(id: &str) -> Self {
        let platform = Box::new(Win32RuntimePlatform::new());
        let shared = Arc::new(RuntimeCore::default());
        let (comp, _rx) = mpsc::channel();
        let (ui, _ui_rx) = mpsc::channel();
        let comp = CompSender::new(comp, platform.create_loop_waker().unwrap());
        let (ready, _, thread) = platform.spawn_shell(ShellLaunchConfig {
            app_id: id.into(), title: id.into(), initial_size: [640, 480], min_size: [200, 200],
        }, shared.clone(), comp, ShellUiSender::from_channel(ui)).unwrap();
        Self { ready, shared, thread: Some(thread) }
    }
    fn hwnd(&self) -> HWND { HWND(self.ready.embedded.hwnd as _) }
    fn message(&self, msg: u32, w: usize, l: isize) {
        unsafe { SendMessageW(self.hwnd(), msg, Some(WPARAM(w)), Some(LPARAM(l))); }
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
    fn cursor(&self) -> HCURSOR {
        let owner = unsafe { GetWindowThreadProcessId(self.hwnd(), None) };
        let hook = unsafe { SetWindowsHookExW(WH_CALLWNDPROC, Some(observe_cursor), None, owner) }.unwrap();
        OBSERVED_CURSOR.store(usize::MAX, Ordering::SeqCst);
        self.message(WM_NULL, CURSOR_QUERY, 0);
        unsafe { UnhookWindowsHookEx(hook) }.unwrap();
        let handle = OBSERVED_CURSOR.load(Ordering::SeqCst);
        assert_ne!(handle, usize::MAX, "owning Win32 thread did not observe the native cursor");
        HCURSOR(handle as _)
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        self.ready.shell.send(ShellCmd::CloseWindow);
        self.thread.take().unwrap().join().unwrap();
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
fn captured_client_reentry_applies_the_current_native_cursor_without_setcursor() {
    let window = NativeWindow::new("ctk.test.native-cursor-source");
    window.message(WM_SETCURSOR, window.hwnd().0 as usize, HTCLIENT as isize);
    window.command(ShellCmd::SetCursor(CursorIcon::Hidden));
    assert!(window.cursor().is_invalid());
    window.message(WM_LBUTTONDOWN, 1, 20 | (20 << 16));
    window.message(WM_MOUSELEAVE, 0, 0);
    window.command(ShellCmd::SetCursor(CursorIcon::Text));
    window.message(WM_MOUSEMOVE, 1, 30 | (30 << 16));
    assert_eq!(window.cursor(), unsafe { LoadCursorW(None, IDC_IBEAM) }.unwrap());
    window.message(WM_LBUTTONUP, 0, 30 | (30 << 16));
}
