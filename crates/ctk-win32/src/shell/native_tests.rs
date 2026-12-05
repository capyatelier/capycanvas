use super::*;
use ctk_runtime::state::SurfaceConfigure;
use windows::Win32::Graphics::Gdi::ClientToScreen;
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
