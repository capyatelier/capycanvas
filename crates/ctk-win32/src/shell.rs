use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::JoinHandle;

use ctk::{
    ImeCursorState, KeyModifiers, MouseButton, OutputScale, PhysicalPx, Point, PointerPhase,
    PointerSource, PressAuthority, PressGrant, TiledEdges, WindowCapabilities, WindowLogical,
};
use ctk_scene::{CursorIcon, Rect};
use ctk_runtime::platform::{
    AccessibilityFactory, CompositorPlatform, LoopWaker, PopupAck, RuntimeClock, RuntimePlatform,
    ShellHandle, ShellLaunchConfig, ShellReady,
};
use ctk_runtime::router::{
    ContentEventSink, InputRouter, InputTimestamp, PenContactPhase, PenDeviceDescriptor, PenSample,
    PenToolKind, RoutedContentEvent, RouterAction, RouterInput,
};
use ctk_runtime::state::{
    CompMsg, CompSender, PopupFrameSample, PopupOpenSpec, PopupSlot, PopupSurface, RuntimeCore,
    ShellCmd, ShellLayout, ShellUiMsg, ShellUiSender,
};
use windows::Win32::Foundation::{
    HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWM_TIMING_INFO, DwmExtendFrameIntoClientArea, DwmFlush, DwmGetCompositionTimingInfo,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ScreenToClient,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, GetSystemMetricsForDpi,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardState, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    ToUnicode, TrackMouseEvent, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Input::Pointer::{
    GetPointerInfo, GetPointerPenInfoHistory, GetPointerTouchInfo, GetPointerType,
    POINTER_FLAG_CANCELED, POINTER_FLAG_INCONTACT, POINTER_INFO, POINTER_PEN_INFO,
    POINTER_TOUCH_INFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateIconFromResourceEx, CreateWindowExW,
    DefWindowProcW, DestroyCursor, DestroyWindow, DispatchMessageW, FindWindowW, GWLP_USERDATA, GWL_STYLE,
    GetClientRect, GetMessageW, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, HCURSOR, HTCAPTION, HTCLIENT,
    HTTOP, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_NO, IDC_SIZEALL, IDC_SIZENESW,
    IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IsZoomed, LR_DEFAULTCOLOR, LoadCursorW, MINMAXINFO, MSG,
    NCCALCSIZE_PARAMS, PEN_FLAG_BARREL, PEN_FLAG_ERASER, PEN_FLAG_INVERTED, PEN_MASK_PRESSURE,
    PEN_MASK_ROTATION, PEN_MASK_TILT_X, PEN_MASK_TILT_Y, PT_PEN, PT_TOUCH, PostMessageW,
    PostQuitMessage, RegisterClassExW, SC_KEYMENU, SM_CXCURSOR, SM_CXPADDEDBORDER, SM_CXSIZEFRAME,
    SM_CYSIZEFRAME, SMTO_ABORTIFHUNG, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW, SendMessageW,
    SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_COPYDATA, WM_DESTROY, WM_DPICHANGED,
    WM_ENTERSIZEMOVE, WM_ERASEBKGND, WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_GETOBJECT, WM_KEYDOWN,
    WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDOWN,
    WM_POINTERCAPTURECHANGED, WM_POINTERDOWN, WM_POINTERLEAVE, WM_POINTERUP, WM_POINTERUPDATE,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS, WM_SIZE, WM_SYSCOMMAND, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WNDCLASSEXW, WINDOWPLACEMENT, WS_EX_NOREDIRECTIONBITMAP, WS_MAXIMIZE, WS_MINIMIZE, WS_OVERLAPPEDWINDOW, WS_POPUP,
};
use windows::core::PCWSTR;

const WM_MOUSELEAVE: u32 = 0x02A3;

use crate::a11y::{WM_APP_A11Y, Win32A11yHub, Win32AccessibilityBridge, Win32ShellA11y};
use crate::clock::{
    WaitableTimerLoopWaker, Win32Clock, qpc_count_to_ns, qpc_now_ns, thread_cpu_ms,
};
use crate::dcomp::{DCompTree, VisualRole};
use crate::keys::make_key_press;
use crate::protocol::{
    SingleInstance, ZOOM_IN_CUR, ZOOM_OUT_CUR, decode_open_paths_payload,
    encode_open_paths_payload, extract_cur_resource, normalize_pen_pressure, place_popup_logical,
    rotation_deg_to_rad, tilt_deg_to_rad,
};

type SpawnedShell = (
    ShellReady<Win32EmbeddedSurface>,
    mpsc::Sender<Arc<dyn ContentEventSink>>,
    JoinHandle<()>,
);

const IACE_DEFAULT: u32 = 0x0010;
const CFS_FORCE_POSITION: u32 = 0x0020;
const CFS_EXCLUDE: u32 = 0x0080;

#[repr(C)]
struct CompositionForm {
    dw_style: u32,
    pt_current_pos: POINT,
    rc_area: RECT,
}

#[repr(C)]
struct CandidateForm {
    dw_index: u32,
    dw_style: u32,
    pt_current_pos: POINT,
    rc_area: RECT,
}

#[link(name = "imm32")]
unsafe extern "system" {
    fn ImmAssociateContextEx(hwnd: *mut c_void, himc: *mut c_void, flags: u32) -> i32;
    fn ImmGetContext(hwnd: *mut c_void) -> *mut c_void;
    fn ImmReleaseContext(hwnd: *mut c_void, himc: *mut c_void) -> i32;
    fn ImmSetCompositionWindow(himc: *mut c_void, form: *const CompositionForm) -> i32;
    fn ImmSetCandidateWindow(himc: *mut c_void, form: *const CandidateForm) -> i32;
}

pub(crate) fn ime_cursor_rect_physical(
    cursor_rect: Rect,
    scale: f64,
    client_logical_size: [u32; 2],
) -> RECT {
    let safe_scale = if scale.is_finite() && scale > 0.0 {
        scale.max(0.5)
    } else {
        1.0
    };
    let max_w = (f64::from(client_logical_size[0].max(1)) * safe_scale)
        .round()
        .max(1.0) as i32;
    let max_h = (f64::from(client_logical_size[1].max(1)) * safe_scale)
        .round()
        .max(1.0) as i32;
    let x = if cursor_rect.x.is_finite() {
        f64::from(cursor_rect.x)
    } else {
        0.0
    };
    let y = if cursor_rect.y.is_finite() {
        f64::from(cursor_rect.y)
    } else {
        0.0
    };
    let w = if cursor_rect.width.is_finite() {
        f64::from(cursor_rect.width).max(0.0)
    } else {
        0.0
    };
    let h = if cursor_rect.height.is_finite() {
        f64::from(cursor_rect.height).max(0.0)
    } else {
        0.0
    };
    let left = (x * safe_scale).round().clamp(0.0, f64::from(max_w - 1)) as i32;
    let top = (y * safe_scale).round().clamp(0.0, f64::from(max_h - 1)) as i32;
    let phys_w = (w * safe_scale).round().max(1.0) as i32;
    let phys_h = (h * safe_scale).round().max(1.0) as i32;
    let right = left.saturating_add(phys_w).clamp(left + 1, max_w);
    let bottom = top.saturating_add(phys_h).clamp(top + 1, max_h);
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

const WM_APP_SHELL_CMD: u32 = WM_APP + 1;
const WM_APP_BIND_CONTENT: u32 = WM_APP + 3;
const WHEEL_DELTA_F32: f32 = 120.0;
const SCROLL_LINES_PX: f32 = 48.0;

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pointer_id_from_wparam(wparam: WPARAM) -> u32 {
    (wparam.0 & 0xFFFF) as u32
}

fn signed_lo_word(lparam: LPARAM) -> i32 {
    (lparam.0 as u16) as i16 as i32
}

fn signed_hi_word(lparam: LPARAM) -> i32 {
    ((lparam.0 >> 16) as u16) as i16 as i32
}

fn wheel_delta(wparam: WPARAM) -> f32 {
    (((wparam.0 >> 16) as u16) as i16) as f32 / WHEEL_DELTA_F32
}

fn current_modifiers() -> KeyModifiers {
    let down = |vk: i32| (unsafe { GetKeyState(vk) } as u16 & 0x8000) != 0;
    KeyModifiers {
        shift: down(VK_SHIFT.0 as i32),
        ctrl: down(VK_CONTROL.0 as i32),
        alt: down(VK_MENU.0 as i32),
        logo: down(VK_LWIN.0 as i32) || down(VK_RWIN.0 as i32),
    }
}

fn translate_vk_utf8(vk: u32, scan_code: u32) -> String {
    let mut kb = [0u8; 256];
    if unsafe { GetKeyboardState(&mut kb) }.is_err() {
        return String::new();
    }
    let mut buf = [0u16; 8];
    let len = unsafe { ToUnicode(vk, scan_code, Some(&kb), &mut buf, 0) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn query_dwm_timing() -> Option<(u64, u64)> {
    let mut info = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) }.ok()?;
    let vblank_ns = qpc_count_to_ns(info.qpcVBlank as i64);
    let period_ns = qpc_count_to_ns(info.qpcRefreshPeriod as i64);
    if period_ns == 0 {
        return None;
    }
    Some((vblank_ns, period_ns))
}

fn resize_frame_insets(dpi: u32) -> (i32, i32) {
    let pad = unsafe { GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) };
    let fx = unsafe { GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) } + pad;
    let fy = unsafe { GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) } + pad;
    (fx, fy)
}

fn frameless_window_outer_size(client_w: i32, client_h: i32, dpi: u32) -> (i32, i32) {
    let (fx, fy) = resize_frame_insets(dpi);
    (client_w + fx * 2, client_h + fy)
}

fn query_monitor_info(hwnd: HWND) -> (Option<[u32; 2]>, Option<f32>) {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_invalid() {
        return (None, None);
    }
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut mi) }.as_bool() {
        return (None, None);
    }
    let w = (mi.rcMonitor.right - mi.rcMonitor.left).max(1) as u32;
    let h = (mi.rcMonitor.bottom - mi.rcMonitor.top).max(1) as u32;
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
    (Some([w, h]), Some(dpi))
}

pub fn try_forward_to_existing_instance(
    instance: &SingleInstance,
    paths: &[String],
) -> Result<bool, String> {
    let class_name = to_wide_null(&instance.window_class);
    let hwnd = unsafe { FindWindowW(PCWSTR(class_name.as_ptr()), PCWSTR::null()) }
        .unwrap_or(HWND::default());
    if hwnd.0.is_null() {
        return Ok(false);
    }
    let payload = encode_open_paths_payload(paths);
    let cds = COPYDATASTRUCT {
        dwData: instance.open_paths_tag,
        cbData: payload.len() as u32,
        lpData: if payload.is_empty() {
            std::ptr::null_mut()
        } else {
            payload.as_ptr() as *mut c_void
        },
    };
    let mut result: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cds as *const COPYDATASTRUCT as isize),
            SMTO_ABORTIFHUNG,
            5000,
            Some(&mut result),
        )
    };
    if ok.0 == 0 {
        return Err("WM_COPYDATA forward to existing instance timed out".into());
    }
    let _ = unsafe { SetForegroundWindow(hwnd) };
    Ok(true)
}

pub struct Win32EmbeddedSurface {
    pub hwnd: usize,
    pub content_visual: *mut c_void,
    pub surface_lease: Arc<dyn std::any::Any + Send + Sync>,
    pub commit_dcomp: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
    pub set_content_clip: Arc<dyn Fn([u32; 2]) -> Result<(), String> + Send + Sync>,
    pub screen_extent: Option<[u32; 2]>,
    pub screen_ppi: Option<f32>,
}

unsafe impl Send for Win32EmbeddedSurface {}

pub struct Win32RuntimePlatform {
    instance: Option<SingleInstance>,
    on_open_file: Option<Arc<dyn Fn(PathBuf) + Send + Sync>>,
    a11y_hub: Arc<Win32A11yHub>,
}

impl Default for Win32RuntimePlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl Win32RuntimePlatform {
    pub fn new() -> Self {
        Self {
            instance: None,
            on_open_file: None,
            a11y_hub: Arc::new(Win32A11yHub::default()),
        }
    }

    pub fn with_single_instance(mut self, instance: SingleInstance) -> Self {
        self.instance = Some(instance);
        self
    }

    pub fn with_open_file_handler(
        mut self,
        handler: Arc<dyn Fn(PathBuf) + Send + Sync>,
    ) -> Self {
        self.on_open_file = Some(handler);
        self
    }
}

impl RuntimePlatform<Win32EmbeddedSurface> for Win32RuntimePlatform {
    fn clock(&self) -> Arc<dyn RuntimeClock> {
        Arc::new(Win32Clock)
    }

    fn thread_cpu_ms(&self) -> f64 {
        thread_cpu_ms()
    }

    fn create_loop_waker(&self) -> Result<Arc<dyn LoopWaker>, String> {
        Ok(Arc::new(WaitableTimerLoopWaker::new()?))
    }

    fn accessibility_factory(&self) -> AccessibilityFactory {
        let hub = Arc::clone(&self.a11y_hub);
        Box::new(move |initial, on_action, on_activate| {
            Box::new(Win32AccessibilityBridge::new(
                hub,
                initial,
                on_action,
                on_activate,
            ))
        })
    }

    fn spawn_shell(
        self: Box<Self>,
        config: ShellLaunchConfig,
        shared: Arc<RuntimeCore>,
        comp_tx: CompSender,
        ui_tx: ShellUiSender,
    ) -> Result<SpawnedShell, String> {
        spawn_win32_shell_thread(
            config,
            self.instance,
            self.on_open_file,
            self.a11y_hub,
            shared,
            comp_tx,
            ui_tx,
        )
    }
}

struct NoopPopupAck;

impl PopupAck for NoopPopupAck {
    fn ack(&self, _serial: u32, _logical: [u32; 2]) {}
}

struct Win32ShellHandle {
    hwnd: Arc<AtomicUsize>,
    tx: mpsc::Sender<ShellCmd>,
}

impl Win32ShellHandle {
    fn post_cmd(&self) {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(raw as *mut _)),
                    WM_APP_SHELL_CMD,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }
}

impl ShellHandle for Win32ShellHandle {
    fn send(&self, cmd: ShellCmd) {
        let _ = self.tx.send(cmd);
        self.post_cmd();
    }

    fn stop(&self) {
        let _ = self.tx.send(ShellCmd::CloseWindow);
        self.post_cmd();
    }
}

#[derive(Default)]
struct VBlankQueue {
    frame_cb: bool,
    main_seqs: Vec<u64>,
    popup_seqs: Vec<(PopupSlot, u64)>,
    shutdown: bool,
}

struct VBlankPacer {
    state: Mutex<VBlankQueue>,
    cv: Condvar,
}

impl VBlankPacer {
    fn start(shared: Arc<RuntimeCore>, comp_tx: CompSender) -> (Arc<Self>, JoinHandle<()>) {
        let pacer = Arc::new(Self {
            state: Mutex::new(VBlankQueue::default()),
            cv: Condvar::new(),
        });
        let runner = Arc::clone(&pacer);
        let thread = std::thread::Builder::new()
            .name("ctk-win32-vblank".into())
            .spawn(move || {
                loop {
                    let (want_cb, main_seqs, popup_seqs) = {
                        let mut guard = runner.state.lock().unwrap();
                        while !guard.shutdown
                            && !guard.frame_cb
                            && guard.main_seqs.is_empty()
                            && guard.popup_seqs.is_empty()
                        {
                            guard = runner.cv.wait(guard).unwrap();
                        }
                        if guard.shutdown {
                            break;
                        }
                        let cb = guard.frame_cb;
                        guard.frame_cb = false;
                        let ms = std::mem::take(&mut guard.main_seqs);
                        let ps = std::mem::take(&mut guard.popup_seqs);
                        (cb, ms, ps)
                    };

                    if unsafe { DwmFlush() }.is_err() {
                        std::thread::sleep(std::time::Duration::from_millis(16));
                    }
                    let now_ns = qpc_now_ns();
                    let (vblank_ns, period_ns) = query_dwm_timing()
                        .unwrap_or((now_ns, 16_666_667));
                    let presented_ns = if vblank_ns > 0 { vblank_ns } else { now_ns };
                    shared.compositor.ui_clock.observe(presented_ns, period_ns);

                    if !main_seqs.is_empty() {
                        let mut pending = shared.telemetry.pending_feedback.lock().unwrap();
                        let mut samples = Vec::with_capacity(main_seqs.len());
                        for seq in main_seqs {
                            if let Some(meta) = pending.remove(&seq) {
                                if meta.target_present_ns > 0 {
                                    shared.compositor.ui_latch.lock().unwrap().observe_presentation(
                                        meta.target_present_ns,
                                        presented_ns,
                                        period_ns,
                                    );
                                }
                                samples.push(meta.into_sample(presented_ns));
                            }
                        }
                        drop(pending);
                        if !samples.is_empty() {
                            shared.telemetry.window_frames.lock().unwrap().extend(samples);
                        }
                    }

                    if !popup_seqs.is_empty() {
                        let mut pending = shared.telemetry.pending_popup_feedback.lock().unwrap();
                        let mut samples = Vec::with_capacity(popup_seqs.len());
                        for (_, seq) in popup_seqs {
                            if let Some(meta) = pending.remove(&seq) {
                                samples.push(PopupFrameSample {
                                    is_menu: meta.slot == PopupSlot::Menu,
                                    generation: meta.generation,
                                    opened_input_ns: meta.opened_input_ns,
                                    presented_ns,
                                });
                            }
                        }
                        drop(pending);
                        if !samples.is_empty() {
                            shared.telemetry.popup_frames.lock().unwrap().extend(samples);
                        }
                    }

                    if want_cb {
                        let _ = comp_tx.send(CompMsg::FrameCallbackDone);
                    }
                }
            })
            .expect("spawn ctk-win32-vblank");
        (pacer, thread)
    }

    fn request_frame_callback(&self) {
        let mut guard = self.state.lock().unwrap();
        guard.frame_cb = true;
        self.cv.notify_one();
    }

    fn request_main_feedback(&self, seq: u64) {
        let mut guard = self.state.lock().unwrap();
        guard.main_seqs.push(seq);
        self.cv.notify_one();
    }

    fn request_popup_feedback(&self, slot: PopupSlot, seq: u64) {
        let mut guard = self.state.lock().unwrap();
        guard.popup_seqs.push((slot, seq));
        self.cv.notify_one();
    }

    fn stop(&self) {
        let mut guard = self.state.lock().unwrap();
        guard.shutdown = true;
        self.cv.notify_all();
    }
}

struct Win32CompositorPlatform {
    geometry_gate: Arc<ctk_runtime::state::CanvasGeometryGate>,
    dcomp: Arc<Mutex<DCompTree>>,
    vblank: Arc<VBlankPacer>,
    vblank_thread: Option<JoinHandle<()>>,
    last_main_clip: Mutex<[u32; 2]>,
    last_popup_clip: Mutex<[[u32; 2]; 2]>,
}

impl Drop for Win32CompositorPlatform {
    fn drop(&mut self) {
        self.vblank.stop();
        if let Some(t) = self.vblank_thread.take() {
            let _ = t.join();
        }
    }
}

impl CompositorPlatform for Win32CompositorPlatform {
    fn create_main_surface(
        &self,
        instance: &wgpu::Instance,
    ) -> Result<wgpu::Surface<'static>, String> {
        let mut tree = self.dcomp.lock().unwrap();
        let raw = tree.visual_raw(VisualRole::Ui);
        tree.mark_dirty();
        drop(tree);
        unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CompositionVisual(raw)) }
            .map_err(|e| format!("create_main_surface(CompositionVisual) failed: {e}"))
    }

    fn create_popup_surface(
        &self,
        instance: &wgpu::Instance,
        slot: PopupSlot,
    ) -> Result<wgpu::Surface<'static>, String> {
        let role = match slot {
            PopupSlot::Menu => VisualRole::MenuPopup,
            PopupSlot::Tooltip => VisualRole::TooltipPopup,
        };
        let mut tree = self.dcomp.lock().unwrap();
        let raw = tree.visual_raw(role);
        tree.mark_dirty();
        drop(tree);
        unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CompositionVisual(raw)) }
            .map_err(|e| format!("create_popup_surface({slot:?}) failed: {e}"))
    }

    fn finish_main_viewport(&self, source: (f64, f64, f64, f64), _dest: (i32, i32)) {
        let w = source.2.round().max(1.0) as u32;
        let h = source.3.round().max(1.0) as u32;
        let mut prev = self.last_main_clip.lock().unwrap();
        if *prev != [w, h] {
            *prev = [w, h];
            drop(prev);
            let mut tree = self.dcomp.lock().unwrap();
            let _ = tree.set_clip(VisualRole::Ui, w as f32, h as f32);
        }
    }

    fn ack_main_configure(&self, _serial: u32, _logical: [u32; 2]) {}

    fn flush_before_main_present(&self) {}

    fn request_main_frame_callback(&self) {
        self.vblank.request_frame_callback();
    }

    fn request_main_presentation_feedback(&self, seq: u64) -> bool {
        self.vblank.request_main_feedback(seq);
        true
    }

    fn set_popup_viewport(&self, slot: PopupSlot, source: (f64, f64, f64, f64), _dest: (i32, i32)) {
        let idx = match slot {
            PopupSlot::Menu => 0,
            PopupSlot::Tooltip => 1,
        };
        let w = source.2.round().max(1.0) as u32;
        let h = source.3.round().max(1.0) as u32;
        let mut prev = self.last_popup_clip.lock().unwrap();
        if prev[idx] != [w, h] {
            prev[idx] = [w, h];
            drop(prev);
            let role = match slot {
                PopupSlot::Menu => VisualRole::MenuPopup,
                PopupSlot::Tooltip => VisualRole::TooltipPopup,
            };
            let mut tree = self.dcomp.lock().unwrap();
            let _ = tree.set_clip(role, w as f32, h as f32);
        }
    }

    fn request_popup_presentation_feedback(&self, slot: PopupSlot, seq: u64) -> bool {
        self.vblank.request_popup_feedback(slot, seq);
        true
    }

    fn commit_main_only(&self) {
        let mut tree = self.dcomp.lock().unwrap();
        let _ = tree.commit();
    }

    fn flush_main_commit(&self) {
        let mut tree = self.dcomp.lock().unwrap();
        let _ = tree.commit_if_dirty();
    }

    fn flush(&self) {
        self.geometry_gate.commit_parent_only(|| self.flush_main_commit());
    }
}

fn load_cur_bytes(data: &[u8], target_px: u32) -> Option<HCURSOR> {
    let res = extract_cur_resource(data, target_px)?;
    let icon = unsafe {
        CreateIconFromResourceEx(
            &res.bytes,
            false,
            0x0003_0000,
            res.width,
            res.height,
            LR_DEFAULTCOLOR,
        )
    }
    .ok()?;
    Some(HCURSOR(icon.0))
}

struct Win32CursorCache {
    arrow: HCURSOR,
    hand: HCURSOR,
    ibeam: HCURSOR,
    cross: HCURSOR,
    size_all: HCURSOR,
    size_we: HCURSOR,
    size_ns: HCURSOR,
    size_nwse: HCURSOR,
    size_nesw: HCURSOR,
    no: HCURSOR,
    zoom_in: Option<HCURSOR>,
    zoom_out: Option<HCURSOR>,
    cursor_px: u32,
}

impl Win32CursorCache {
    fn new(arrow: HCURSOR, dpi: u32) -> Self {
        let load = |id| unsafe { LoadCursorW(None, id) }.unwrap_or(arrow);
        let cursor_px = unsafe { GetSystemMetricsForDpi(SM_CXCURSOR, dpi) }.max(16) as u32;
        Self {
            arrow,
            hand: load(IDC_HAND),
            ibeam: load(IDC_IBEAM),
            cross: load(IDC_CROSS),
            size_all: load(IDC_SIZEALL),
            size_we: load(IDC_SIZEWE),
            size_ns: load(IDC_SIZENS),
            size_nwse: load(IDC_SIZENWSE),
            size_nesw: load(IDC_SIZENESW),
            no: load(IDC_NO),
            zoom_in: load_cur_bytes(ZOOM_IN_CUR, cursor_px),
            zoom_out: load_cur_bytes(ZOOM_OUT_CUR, cursor_px),
            cursor_px,
        }
    }

    fn reload_for_dpi(&mut self, dpi: u32) {
        let next_px = unsafe { GetSystemMetricsForDpi(SM_CXCURSOR, dpi) }.max(16) as u32;
        if next_px == self.cursor_px {
            return;
        }
        self.destroy_custom();
        self.cursor_px = next_px;
        self.zoom_in = load_cur_bytes(ZOOM_IN_CUR, next_px);
        self.zoom_out = load_cur_bytes(ZOOM_OUT_CUR, next_px);
    }

    fn handle(&self, icon: CursorIcon) -> Option<HCURSOR> {
        match icon {
            CursorIcon::Hidden => None,
            CursorIcon::Default => Some(self.arrow),
            CursorIcon::Pointer | CursorIcon::Grab => Some(self.hand),
            CursorIcon::Text => Some(self.ibeam),
            CursorIcon::Crosshair => Some(self.cross),
            CursorIcon::Grabbing | CursorIcon::Move => Some(self.size_all),
            CursorIcon::ZoomIn => Some(self.zoom_in.unwrap_or(self.cross)),
            CursorIcon::ZoomOut => Some(self.zoom_out.unwrap_or(self.cross)),
            CursorIcon::ColResize
            | CursorIcon::EwResize
            | CursorIcon::EResize
            | CursorIcon::WResize => Some(self.size_we),
            CursorIcon::RowResize
            | CursorIcon::NsResize
            | CursorIcon::NResize
            | CursorIcon::SResize => Some(self.size_ns),
            CursorIcon::NwseResize | CursorIcon::NwResize | CursorIcon::SeResize => {
                Some(self.size_nwse)
            }
            CursorIcon::NeswResize | CursorIcon::NeResize | CursorIcon::SwResize => {
                Some(self.size_nesw)
            }
            CursorIcon::NotAllowed => Some(self.no),
        }
    }

    fn destroy_custom(&mut self) {
        if let Some(h) = self.zoom_in.take() {
            let _ = unsafe { DestroyCursor(h) };
        }
        if let Some(h) = self.zoom_out.take() {
            let _ = unsafe { DestroyCursor(h) };
        }
    }
}

impl Drop for Win32CursorCache {
    fn drop(&mut self) {
        self.destroy_custom();
    }
}

struct ActivePopupRect {
    input_region: Option<ctk_scene::HitTestRegions>,
    generation: u64,
    rect_logical: [f32; 4],
}

#[derive(Clone, Copy)]
struct FullscreenRestore {
    style: u32,
    placement: WINDOWPLACEMENT,
}

fn window_style(hwnd: HWND) -> u32 {
    (unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) }) as u32
}

fn fullscreen_style(style: u32) -> bool {
    style & WS_POPUP.0 != 0 && style & WS_OVERLAPPEDWINDOW.0 == 0
}

fn set_window_style(hwnd: HWND, style: u32) -> windows::core::Result<()> {
    if unsafe { SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize) } == 0 {
        return Err(windows::core::Error::from_thread());
    }
    Ok(())
}

impl FullscreenRestore {
    fn enter(hwnd: HWND) -> windows::core::Result<Self> {
        let mut placement = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        unsafe { GetWindowPlacement(hwnd, &mut placement)?; }
        let style = window_style(hwnd);
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return Err(windows::core::Error::from_thread());
        }
        let restore = Self { style, placement };
        set_window_style(hwnd, (style & !(WS_OVERLAPPEDWINDOW.0 | WS_MAXIMIZE.0 | WS_MINIMIZE.0)) | WS_POPUP.0)?;
        let rect = info.rcMonitor;
        if let Err(error) = unsafe {
            SetWindowPos(hwnd, None, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top,
                SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE)
        } {
            let _ = restore.leave(hwnd);
            return Err(error);
        }
        Ok(restore)
    }

    fn leave(&self, hwnd: HWND) -> windows::core::Result<()> {
        set_window_style(hwnd, self.style)?;
        unsafe {
            SetWindowPlacement(hwnd, &self.placement)?;
            SetWindowPos(hwnd, None, 0, 0, 0, 0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)
        }
    }
}

struct ShellState {
    hwnd: HWND,
    hwnd_atomic: Arc<AtomicUsize>,
    min_size: [u32; 2],
    logical_size: [u32; 2],
    scale: f64,
    maximized: bool,
    fullscreen_restore: Option<FullscreenRestore>,
    resizing: bool,
    tracking_mouse_leave: bool,
    pointer_in_client: bool,
    mouse_buttons_down: u8,
    configure_serial: u32,
    cursors: Win32CursorCache,
    desired_cursor: CursorIcon,
    applied_cursor: Option<CursorIcon>,
    cached_modifiers: KeyModifiers,
    ime_desired: ImeCursorState,
    ime_enabled_applied: Option<bool>,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
    router: InputRouter,
    content_sink: Option<Arc<dyn ContentEventSink>>,
    content_bind_rx: mpsc::Receiver<Arc<dyn ContentEventSink>>,
    cmd_rx: mpsc::Receiver<ShellCmd>,
    dcomp: Arc<Mutex<DCompTree>>,
    a11y: Win32ShellA11y,
    open_paths: Option<(usize, Arc<dyn Fn(PathBuf) + Send + Sync>)>,
    menu_popup: Option<ActivePopupRect>,
    tooltip_popup: Option<ActivePopupRect>,
    pen_devices: HashMap<usize, Arc<PenDeviceDescriptor>>,
    pen_sequence: u64,
    pen_down_ids: HashMap<u32, bool>,
    pen_barrel_ids: HashMap<u32, bool>,
    next_press_gen: u64,
    active_win32_grants: HashMap<u64, (u64, bool)>,
    mouse_primary_grant_gen: Option<u64>,
    pointer_grant_gens: HashMap<u32, u64>,
}

impl ShellState {
    fn issue_win32_grant(&mut self, contact_id: u64) -> (u64, PressGrant) {
        self.next_press_gen = self.next_press_gen.wrapping_add(1).max(1);
        let press_gen = self.next_press_gen;
        self.active_win32_grants.insert(press_gen, (contact_id, false));
        (
            press_gen,
            PressGrant::from_native_boundary(PressAuthority::Win32 {
                contact_id,
                press_gen,
            }),
        )
    }

    fn consume_win32_grant(&mut self, grant: PressGrant) -> bool {
        let PressAuthority::Win32 {
            contact_id,
            press_gen,
        } = grant.into_authority()
        else {
            return false;
        };
        let Some((stored_contact, consumed)) = self.active_win32_grants.get_mut(&press_gen) else {
            return false;
        };
        if *consumed || *stored_contact != contact_id {
            return false;
        }
        *consumed = true;
        true
    }

    fn clear_pointer_grant(&mut self, pointer_id: u32) {
        if let Some(press_gen) = self.pointer_grant_gens.remove(&pointer_id) {
            self.active_win32_grants.remove(&press_gen);
        }
    }
    fn apply_cursor(&mut self) {
        unsafe {
            SetCursor(self.cursors.handle(self.desired_cursor));
        }
        if self.applied_cursor != Some(self.desired_cursor) {
            self.applied_cursor = Some(self.desired_cursor);
            *self.shared.telemetry.current_cursor.lock().unwrap() = self.desired_cursor;
        }
    }

    fn refresh_modifiers(&mut self) -> KeyModifiers {
        let mods = current_modifiers();
        self.cached_modifiers = mods;
        mods
    }

    fn apply_ime_state(&mut self) {
        let enabled = self.ime_desired.enabled;
        if self.ime_enabled_applied != Some(enabled) {
            let flags = if enabled { IACE_DEFAULT } else { 0 };
            unsafe {
                ImmAssociateContextEx(self.hwnd.0, std::ptr::null_mut(), flags);
            }
            self.ime_enabled_applied = Some(enabled);
        }
        if !enabled {
            return;
        }
        let himc = unsafe { ImmGetContext(self.hwnd.0) };
        if himc.is_null() {
            return;
        }
        let rect = ime_cursor_rect_physical(
            self.ime_desired.cursor_rect,
            self.scale,
            self.logical_size,
        );
        let comp = CompositionForm {
            dw_style: CFS_FORCE_POSITION,
            pt_current_pos: POINT {
                x: rect.left,
                y: rect.top,
            },
            rc_area: rect,
        };
        let cand = CandidateForm {
            dw_index: 0,
            dw_style: CFS_EXCLUDE,
            pt_current_pos: POINT {
                x: rect.left,
                y: rect.bottom,
            },
            rc_area: rect,
        };
        unsafe {
            ImmSetCompositionWindow(himc, &comp);
            ImmSetCandidateWindow(himc, &cand);
            ImmReleaseContext(self.hwnd.0, himc);
        }
    }

    fn sync_content_sink(&mut self) {
        while let Ok(sink) = self.content_bind_rx.try_recv() {
            sink.on_content_event(RoutedContentEvent::ContentGeometry { layout: self.shared.shell.layout.load_full() });
            self.content_sink = Some(sink);
        }
    }

    fn dispatch_router_action(&mut self, action: RouterAction) {
        match action {
            RouterAction::ContentPointer {
                id,
                phase,
                button,
                position_physical,
                time_ns,
            } => {
                if let Some(sink) = &self.content_sink {
                    sink.on_content_event(RoutedContentEvent::Pointer {
                        id,
                        phase,
                        button,
                        position_physical,
                        time_ns,
                    });
                }
            }
            RouterAction::ContentPointerHover(hover) => {
                if let Some(sink) = &self.content_sink {
                    sink.on_content_event(RoutedContentEvent::PointerHover(hover));
                }
            }
            RouterAction::ContentTouch {
                id,
                phase,
                position_physical,
                time_ns,
            } => {
                if let Some(sink) = &self.content_sink {
                    sink.on_content_event(RoutedContentEvent::Touch {
                        id,
                        phase,
                        position_physical,
                        time_ns,
                    });
                }
            }
            RouterAction::ContentPinch {
                phase,
                origin_physical,
                delta_physical,
                scale,
                rotation,
            } => {
                if let Some(sink) = &self.content_sink {
                    sink.on_content_event(RoutedContentEvent::Pinch {
                        phase,
                        origin_physical,
                        delta_physical,
                        scale,
                        rotation,
                    });
                }
            }
            RouterAction::DismissPopup { slot, generation } => {
                self.close_popup_if_generation(slot, Some(generation), false);
            }
        }
    }

    fn route_input(&mut self, input: RouterInput) {
        self.sync_content_sink();
        let mut actions = Vec::new();
        self.router.handle(input, |act| actions.push(act));
        for action in actions {
            self.dispatch_router_action(action);
        }
    }

    fn client_point_logical(&self, x_phys: i32, y_phys: i32) -> [f32; 2] {
        let scale = OutputScale::new(self.scale.max(0.5) as f32);
        Point::<PhysicalPx>::new(x_phys as f32, y_phys as f32)
            .to_logical(scale)
            .to_array()
    }

    fn screen_to_client_phys(&self, pt: POINT) -> [f32; 2] {
        let mut local = pt;
        let _ = unsafe { ScreenToClient(self.hwnd, &mut local) };
        [local.x as f32, local.y as f32]
    }

    fn popup_hit(&self, pos_logical: [f32; 2]) -> Option<(PopupSurface, [f32; 2])> {
        if let Some(menu) = &self.menu_popup {
            let r = menu.rect_logical;
            let rect = Rect::new(r[0], r[1], r[2], r[3]);
            if rect.contains(pos_logical) {
                let local = Point::<WindowLogical>::from_array(pos_logical)
                    .to_popup_local(rect)
                    .to_array();
                if menu.input_region.as_ref().is_some_and(|hits| hits.hit_test(local).is_none()) { return None; }
                return Some((
                    PopupSurface {
                        slot: PopupSlot::Menu,
                        generation: menu.generation,
                    },
                    local,
                ));
            }
        }
        None
    }

    fn publish_layout(&mut self, input_ns: u64) {
        self.configure_serial = self.configure_serial.wrapping_add(1).max(1);
        let caps = WindowCapabilities {
            minimize: true,
            maximize: true,
            window_menu: true,
        };
        let refresh_hz = query_dwm_timing()
            .map(|(_, period_ns)| 1_000_000_000.0 / period_ns.max(1) as f64)
            .unwrap_or(60.0);
        let previous = self.shared.shell.layout.load();
        let layout = ShellLayout {
            geometry_epoch: previous.geometry_epoch.wrapping_add(1).max(1),
            logical_size: self.logical_size,
            scale: self.scale,
            refresh_hz,
            maximized: self.maximized,
            fullscreen: fullscreen_style(window_style(self.hwnd)),
            tiled: TiledEdges::default(),
            capabilities: caps,
            activated: previous.activated,
            configured: true,
        };
        let configure = ctk_runtime::state::SurfaceConfigure::from_layout(&layout, self.configure_serial, self.resizing, input_ns);
        self.shared.shell.layout.store(Arc::new(layout));
        self.shared.canvas_geometry.request_geometry(configure.generation, configure.physical_extent());
        let _ = self.comp_tx.send(CompMsg::Configure(configure));
        self.ui_tx.send(ShellUiMsg::Viewport(configure));
        self.sync_content_sink();
        if let Some(sink) = &self.content_sink {
            sink.on_content_event(RoutedContentEvent::ContentGeometry { layout: self.shared.shell.layout.load_full() });
        }
    }

    fn commit_popup_placement(&self) {
        if !self.shared.canvas_geometry.try_commit_parent_only(|| {
            let _ = self.dcomp.lock().unwrap().commit_if_dirty();
        }) {
            let _ = self.comp_tx.send(CompMsg::ParentCommitOnly);
        }
    }

    fn open_popup(&mut self, spec: PopupOpenSpec) {
        let anchor = [
            spec.anchor_rect.x,
            spec.anchor_rect.y,
            spec.anchor_rect.width,
            spec.anchor_rect.height,
        ];
        let rect = match spec.placed_origin {
            Some([x, y]) => [x, y, spec.logical_size[0] as f32, spec.logical_size[1] as f32],
            None => place_popup_logical(anchor, spec.logical_size, self.logical_size),
        };
        let s = self.scale.max(0.5) as f32;
        let offset_phys = [(rect[0] * s).round(), (rect[1] * s).round()];
        let size_phys = [(rect[2] * s).round().max(1.0), (rect[3] * s).round().max(1.0)];
        {
            let mut tree = self.dcomp.lock().unwrap();
            let _ = tree.set_popup_placement(spec.slot, offset_phys, size_phys, true);
        }
        self.commit_popup_placement();
        let active = ActivePopupRect {
            input_region: spec.input_region,
            generation: spec.generation,
            rect_logical: rect,
        };
        match spec.slot {
            PopupSlot::Menu => self.menu_popup = Some(active),
            PopupSlot::Tooltip => self.tooltip_popup = Some(active),
        }
        self.router
            .set_popup_generation(spec.slot, Some(spec.generation));
        let _ = self.comp_tx.send(CompMsg::PopupConfigure {
            slot: spec.slot,
            generation: spec.generation,
            serial: 0,
            ack: Box::new(NoopPopupAck),
            logical_size: spec.logical_size,
            scale: self.scale,
            opened_input_ns: spec.opened_input_ns,
        });
    }

    fn close_popup_if_generation(
        &mut self,
        slot: PopupSlot,
        expected_generation: Option<u64>,
        notify_ui: bool,
    ) {
        if let Some(expected) = expected_generation {
            let active_gen = match slot {
                PopupSlot::Menu => self.menu_popup.as_ref().map(|p| p.generation),
                PopupSlot::Tooltip => self.tooltip_popup.as_ref().map(|p| p.generation),
            };
            if active_gen != Some(expected) {
                return;
            }
        }
        let prev = match slot {
            PopupSlot::Menu => self.menu_popup.take(),
            PopupSlot::Tooltip => self.tooltip_popup.take(),
        };
        self.router.set_popup_generation(slot, None);
        {
            let mut tree = self.dcomp.lock().unwrap();
            let _ = tree.set_popup_placement(slot, [0.0, 0.0], [0.0, 0.0], false);
        }
        self.commit_popup_placement();
        match slot {
            PopupSlot::Menu => self
                .shared
                .telemetry
                .menu_popup_mapped
                .store(false, Ordering::Release),
            PopupSlot::Tooltip => self
                .shared
                .telemetry
                .tooltip_popup_mapped
                .store(false, Ordering::Release),
        }
        if let Some(active) = prev {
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

    fn set_fullscreen(&mut self, fullscreen: bool) {
        if fullscreen == fullscreen_style(window_style(self.hwnd)) { return; }
        let result = if fullscreen {
            FullscreenRestore::enter(self.hwnd).map(|restore| self.fullscreen_restore = Some(restore))
        } else if let Some(restore) = self.fullscreen_restore {
            restore.leave(self.hwnd).map(|()| self.fullscreen_restore = None)
        } else {
            return;
        };
        if let Err(error) = result {
            eprintln!("Win32 fullscreen: {error}");
        }
        let mut client = RECT::default();
        if unsafe { GetClientRect(self.hwnd, &mut client) }.is_ok() {
            let scale = f64::from(unsafe { GetDpiForWindow(self.hwnd) }.max(96)) / 96.0;
            if (self.scale - scale).abs() > 1e-4 {
                self.scale = scale;
                self.cursors.reload_for_dpi((scale * 96.0).round() as u32);
                if self.pointer_in_client { self.apply_cursor(); }
            }
            self.logical_size = [
                (f64::from(client.right - client.left) / scale).round().max(1.0) as u32,
                (f64::from(client.bottom - client.top) / scale).round().max(1.0) as u32,
            ];
        }
        self.maximized = unsafe { IsZoomed(self.hwnd) }.as_bool();
        self.publish_layout(qpc_now_ns());
    }

    fn drain_commands(&mut self) {
        let mut cmds = Vec::new();
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            cmds.push(cmd);
        }
        for cmd in cmds {
            match cmd {
                ShellCmd::Minimize => {
                    let _ = unsafe { ShowWindow(self.hwnd, SW_MINIMIZE) };
                }
                ShellCmd::Maximize => {
                    let _ = unsafe { ShowWindow(self.hwnd, SW_MAXIMIZE) };
                }
                ShellCmd::Unmaximize => {
                    let _ = unsafe { ShowWindow(self.hwnd, SW_RESTORE) };
                }
                ShellCmd::ToggleMaximize => {
                    let zoomed = unsafe { IsZoomed(self.hwnd) }.as_bool();
                    let _ = unsafe {
                        ShowWindow(self.hwnd, if zoomed { SW_RESTORE } else { SW_MAXIMIZE })
                    };
                }
                ShellCmd::SetFullscreen(fullscreen) => self.set_fullscreen(fullscreen),
                ShellCmd::StartMove(grant) => {
                    if self.consume_win32_grant(grant) {
                        let _ = unsafe { ReleaseCapture() };
                        let _ = unsafe {
                            SendMessageW(
                                self.hwnd,
                                WM_NCLBUTTONDOWN,
                                Some(WPARAM(HTCAPTION as usize)),
                                Some(LPARAM(0)),
                            )
                        };
                    }
                }
                ShellCmd::ShowWindowMenu(_) => {
                    let _ = unsafe {
                        PostMessageW(
                            Some(self.hwnd),
                            WM_SYSCOMMAND,
                            WPARAM(SC_KEYMENU as usize),
                            LPARAM(b' ' as isize),
                        )
                    };
                }
                ShellCmd::SetLogicalSize(size) => {
                    if fullscreen_style(window_style(self.hwnd)) { continue; }
                    let s = self.scale.max(0.5);
                    let w = (f64::from(size[0].max(self.min_size[0])) * s).round() as i32;
                    let h = (f64::from(size[1].max(self.min_size[1])) * s).round() as i32;
                    let dpi = (s * 96.0).round() as u32;
                    let (outer_w, outer_h) = frameless_window_outer_size(w, h, dpi);
                    let _ = unsafe {
                        SetWindowPos(
                            self.hwnd,
                            None,
                            0,
                            0,
                            outer_w,
                            outer_h,
                            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                        )
                    };
                }
                ShellCmd::SetTitle(title) => {
                    let wide = to_wide_null(&title);
                    let _ = unsafe { SetWindowTextW(self.hwnd, PCWSTR(wide.as_ptr())) };
                }
                ShellCmd::SetCursor(icon) => {
                    self.desired_cursor = icon;
                    if self.pointer_in_client {
                        self.apply_cursor();
                    }
                }
                ShellCmd::OpenPopup(spec) => {
                    self.open_popup(spec);
                }
                ShellCmd::ClosePopup { slot, generation } => {
                    self.close_popup_if_generation(slot, Some(generation), false);
                }
                ShellCmd::SetImeState(ime) => {
                    self.ime_desired = ime;
                    self.apply_ime_state();
                }
                ShellCmd::RequestClose => {
                    self.sync_content_sink();
                    if let Some(sink) = &self.content_sink {
                        sink.on_content_event(RoutedContentEvent::RequestClose);
                    }
                }
                ShellCmd::CloseWindow => {
                    self.hwnd_atomic.store(0, Ordering::Release);
                    let _ = unsafe { DestroyWindow(self.hwnd) };
                }
            }
        }
    }

    fn pen_device_for(&mut self, handle: HANDLE) -> Arc<PenDeviceDescriptor> {
        let key = handle.0 as usize;
        self.pen_devices
            .entry(key)
            .or_insert_with(|| {
                let id = if key == 0 { 1 } else { key as u64 };
                Arc::new(PenDeviceDescriptor {
                    device_id: id,
                    vendor_hex: None,
                    product_hex: None,
                    name: "Windows Pen".into(),
                    hardware_serial: id,
                    hardware_id_wacom: 0,
                    indirect_pointer: false,
                })
            })
            .clone()
    }

    fn handle_pointer_message(&mut self, msg: u32, wparam: WPARAM) -> bool {
        let pointer_id = pointer_id_from_wparam(wparam);
        let mut kind = windows::Win32::UI::WindowsAndMessaging::POINTER_INPUT_TYPE::default();
        if unsafe { GetPointerType(pointer_id, &mut kind) }.is_err() {
            return false;
        }
        match kind {
            PT_PEN => {
                self.handle_pen_pointer(msg, pointer_id);
                true
            }
            PT_TOUCH => {
                self.handle_touch_pointer(msg, pointer_id);
                true
            }
            _ => false,
        }
    }

    fn handle_pen_pointer(&mut self, msg: u32, pointer_id: u32) {
        let mut base = POINTER_INFO::default();
        if unsafe { GetPointerInfo(pointer_id, &mut base) }.is_err() {
            return;
        }
        let history_count = base.historyCount.clamp(1, 64);
        let mut entries_buf = [POINTER_PEN_INFO::default(); 64];
        let mut count = history_count;
        if unsafe { GetPointerPenInfoHistory(pointer_id, &mut count, Some(entries_buf.as_mut_ptr())) }
            .is_err()
            || count == 0
        {
            return;
        }
        let entries = &entries_buf[..(count as usize).min(entries_buf.len())];
        self.sync_content_sink();
        let scale = self.scale.max(0.5) as f32;
        let modifiers = self.cached_modifiers;
        let device = self.pen_device_for(base.sourceDevice);
        let device_id = device.device_id;
        let mut actions = Vec::new();

        for (idx, pen) in entries.iter().rev().enumerate() {
            let is_last = idx + 1 == entries.len();
            let pos_phys = self.screen_to_client_phys(pen.pointerInfo.ptPixelLocation);
            let pos_logical = [pos_phys[0] / scale, pos_phys[1] / scale];
            let ts = if pen.pointerInfo.PerformanceCount > 0 {
                qpc_count_to_ns(pen.pointerInfo.PerformanceCount as i64)
            } else {
                qpc_now_ns()
            };
            let in_contact = (pen.pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT).0 != 0;
            let canceled = (pen.pointerInfo.pointerFlags & POINTER_FLAG_CANCELED).0 != 0;
            let was_down = self.pen_down_ids.get(&pointer_id).copied().unwrap_or(false);

            let phase = if is_last && (msg == WM_POINTERCAPTURECHANGED || canceled) {
                self.pen_down_ids.remove(&pointer_id);
                PenContactPhase::Cancel
            } else if is_last && msg == WM_POINTERLEAVE {
                if was_down {
                    self.pen_down_ids.remove(&pointer_id);
                    PenContactPhase::Cancel
                } else {
                    PenContactPhase::Hover
                }
            } else if is_last && msg == WM_POINTERUP {
                self.pen_down_ids.remove(&pointer_id);
                PenContactPhase::Up
            } else if msg == WM_POINTERDOWN && !was_down && in_contact {
                self.pen_down_ids.insert(pointer_id, true);
                PenContactPhase::Down
            } else if in_contact {
                if was_down {
                    PenContactPhase::Move
                } else {
                    self.pen_down_ids.insert(pointer_id, true);
                    PenContactPhase::Down
                }
            } else if was_down {
                self.pen_down_ids.remove(&pointer_id);
                PenContactPhase::Up
            } else {
                PenContactPhase::Hover
            };

            let (popup_surface, routed_pos) = match self.popup_hit(pos_logical) {
                Some((ps, local)) => (Some(ps), local),
                None => (None, pos_logical),
            };
            let press_grant = if phase == PenContactPhase::Down
                && popup_surface.is_none()
                && self.router.hits_ui(routed_pos)
            {
                self.clear_pointer_grant(pointer_id);
                let (press_gen, grant) = self.issue_win32_grant(u64::from(pointer_id));
                self.pointer_grant_gens.insert(pointer_id, press_gen);
                Some(grant)
            } else {
                if matches!(phase, PenContactPhase::Up | PenContactPhase::Cancel)
                    && !self.pointer_grant_gens.is_empty()
                {
                    self.clear_pointer_grant(pointer_id);
                }
                None
            };
            let deliver_to_content = self.router.route_pen(
                device_id,
                popup_surface,
                phase,
                routed_pos,
                modifiers,
                press_grant,
                ts,
                |act| actions.push(act),
            );
            for action in actions.drain(..) {
                self.dispatch_router_action(action);
            }
            if deliver_to_content {
                self.pen_sequence = self.pen_sequence.wrapping_add(1).max(1);
                let has_pressure = (pen.penMask & PEN_MASK_PRESSURE) != 0;
                let has_tilt = (pen.penMask & (PEN_MASK_TILT_X | PEN_MASK_TILT_Y)) != 0;
                let has_rotation = (pen.penMask & PEN_MASK_ROTATION) != 0;
                let is_eraser = (pen.penFlags & (PEN_FLAG_ERASER | PEN_FLAG_INVERTED)) != 0;
                let barrel = (pen.penFlags & PEN_FLAG_BARREL) != 0;
                let prev_barrel = self.pen_barrel_ids.insert(pointer_id, barrel);
                let buttons = if prev_barrel.unwrap_or(false) != barrel {
                    vec![(0x14b, barrel)]
                } else {
                    Vec::new()
                };
                let sample = PenSample {
                    device: Arc::clone(&device),
                    sequence: self.pen_sequence,
                    timestamp_ns: ts,
                    phase,
                    position_physical: pos_phys,
                    pressure: if matches!(phase, PenContactPhase::Down | PenContactPhase::Move) {
                        normalize_pen_pressure(pen.pressure, has_pressure)
                    } else {
                        0.0
                    },
                    tilt_radians: if has_tilt {
                        [tilt_deg_to_rad(pen.tiltX), tilt_deg_to_rad(pen.tiltY)]
                    } else {
                        [0.0, 0.0]
                    },
                    twist_radians: if has_rotation {
                        rotation_deg_to_rad(pen.rotation)
                    } else {
                        0.0
                    },
                    distance: 0.0,
                    tool: if is_eraser {
                        PenToolKind::Eraser
                    } else {
                        PenToolKind::Pen
                    },
                    has_tilt,
                    has_rotation,
                    buttons,
                };
                if let Some(sink) = &self.content_sink {
                    sink.on_content_event(RoutedContentEvent::Pen(sample));
                }
            }
            if (is_last && matches!(msg, WM_POINTERLEAVE | WM_POINTERCAPTURECHANGED)) || canceled {
                self.pen_barrel_ids.remove(&pointer_id);
            }
        }
    }

    fn handle_touch_pointer(&mut self, msg: u32, pointer_id: u32) {
        let mut touch = POINTER_TOUCH_INFO::default();
        if unsafe { GetPointerTouchInfo(pointer_id, &mut touch) }.is_err() {
            return;
        }
        let pos_phys = self.screen_to_client_phys(touch.pointerInfo.ptPixelLocation);
        let scale = self.scale.max(0.5) as f32;
        let pos_logical = [pos_phys[0] / scale, pos_phys[1] / scale];
        let ts = if touch.pointerInfo.PerformanceCount > 0 {
            qpc_count_to_ns(touch.pointerInfo.PerformanceCount as i64)
        } else {
            qpc_now_ns()
        };
        let canceled = (touch.pointerInfo.pointerFlags & POINTER_FLAG_CANCELED).0 != 0;
        let phase = match msg {
            WM_POINTERDOWN => PointerPhase::Down,
            WM_POINTERUPDATE => PointerPhase::Move,
            WM_POINTERUP => PointerPhase::Up,
            WM_POINTERCAPTURECHANGED | WM_POINTERLEAVE => PointerPhase::Cancel,
            _ => return,
        };
        let phase = if canceled {
            PointerPhase::Cancel
        } else {
            phase
        };
        let popup = if phase == PointerPhase::Down {
            self.popup_hit(pos_logical)
        } else {
            self.router.touch_popup(pointer_id as i32).and_then(|ps| {
                let active = self.menu_popup.as_ref().filter(|p| p.generation == ps.generation)?;
                Some((ps, [pos_logical[0] - active.rect_logical[0], pos_logical[1] - active.rect_logical[1]]))
            })
        };
        let (surface, routed_pos) = popup.map_or((None, Some(pos_logical)), |(ps, local)| (Some(ps), Some(local)));
        let press_grant = if phase == PointerPhase::Down && surface.is_none() {
            self.clear_pointer_grant(pointer_id);
            let (press_gen, grant) = self.issue_win32_grant(u64::from(pointer_id));
            self.pointer_grant_gens.insert(pointer_id, press_gen);
            Some(grant)
        } else {
            if matches!(phase, PointerPhase::Up | PointerPhase::Cancel) {
                self.clear_pointer_grant(pointer_id);
            }
            None
        };
        self.route_input(RouterInput::Touch {
            slot: pointer_id as i32,
            surface,
            phase,
            position_logical: routed_pos,
            scale,
            press_grant,
            time: InputTimestamp::same(ts),
        });
    }

    fn handle_mouse_move(&mut self, lparam: LPARAM) {
        if !self.tracking_mouse_leave {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                self.tracking_mouse_leave = true;
            }
        }
        let pos_logical = self.client_point_logical(signed_lo_word(lparam), signed_hi_word(lparam));
        let now = qpc_now_ns();
        let scale = self.scale.max(0.5) as f32;
        let modifiers = self.cached_modifiers;
        self.pointer_in_client = true;
        if let Some((ps, local)) = self.popup_hit(pos_logical) {
            self.route_input(RouterInput::PopupPointerMotion {
                slot: ps.slot,
                generation: ps.generation,
                position_logical: local,
            });
            return;
        }
        self.route_input(RouterInput::PointerMove {
            position_logical: pos_logical,
            scale,
            modifiers,
            time: InputTimestamp::same(now),
        });
    }

    fn handle_mouse_button(&mut self, button: MouseButton, pressed: bool, lparam: LPARAM) {
        let pos_logical = self.client_point_logical(signed_lo_word(lparam), signed_hi_word(lparam));
        let now = qpc_now_ns();
        let scale = self.scale.max(0.5) as f32;
        let modifiers = self.refresh_modifiers();
        let mut press_grant = None;
        if pressed {
            if self.mouse_buttons_down == 0 {
                unsafe { SetCapture(self.hwnd) };
            }
            self.mouse_buttons_down = self.mouse_buttons_down.saturating_add(1);
            if let Some((ps, local)) = self.popup_hit(pos_logical) {
                self.route_input(RouterInput::PopupPointerClick {
                    slot: ps.slot,
                    generation: ps.generation,
                    source: PointerSource::Mouse { button },
                    position_logical: local,
                    time_ns: now,
                });
                return;
            }
            if button == MouseButton::Primary {
                if let Some(prev) = self.mouse_primary_grant_gen.take() {
                    self.active_win32_grants.remove(&prev);
                }
                let (press_gen, grant) = self.issue_win32_grant(1);
                self.mouse_primary_grant_gen = Some(press_gen);
                press_grant = Some(grant);
            }
        } else {
            self.mouse_buttons_down = self.mouse_buttons_down.saturating_sub(1);
            if self.mouse_buttons_down == 0 {
                let _ = unsafe { ReleaseCapture() };
            }
            if button == MouseButton::Primary
                && let Some(prev) = self.mouse_primary_grant_gen.take()
            {
                self.active_win32_grants.remove(&prev);
            }
        }
        self.route_input(RouterInput::PointerMove {
            position_logical: pos_logical,
            scale,
            modifiers,
            time: InputTimestamp::same(now),
        });
        if pressed
            && button == MouseButton::Secondary
            && self.router.pointer_surface().is_none()
        {
            let mut actions = Vec::new();
            let handled = self.router.try_secondary_click(
                PointerSource::Mouse { button: MouseButton::Secondary },
                Some(pos_logical),
                modifiers,
                now,
                |act| actions.push(act),
            );
            for action in actions {
                self.dispatch_router_action(action);
            }
            if handled {
                return;
            }
        }
        self.route_input(RouterInput::PointerButton {
            button,
            pressed,
            scale,
            modifiers,
            press_grant,
            time: InputTimestamp::same(now),
        });
    }

    fn handle_mouse_wheel(&mut self, horizontal: bool, wparam: WPARAM, lparam: LPARAM) {
        let pt = POINT {
            x: signed_lo_word(lparam),
            y: signed_hi_word(lparam),
        };
        let pos_phys = self.screen_to_client_phys(pt);
        let scale = self.scale.max(0.5) as f32;
        let pos_logical = [pos_phys[0] / scale, pos_phys[1] / scale];
        let delta = wheel_delta(wparam) * SCROLL_LINES_PX;
        let delta_logical = if horizontal {
            [delta, 0.0]
        } else {
            [0.0, -delta]
        };
        let modifiers = self.refresh_modifiers();
        let (surface, pos) = self.popup_hit(pos_logical).map_or((None, pos_logical), |(ps, local)| (Some(ps), local));
        self.route_input(RouterInput::Scroll {
            surface, position_logical: Some(pos),
            delta_logical,
            modifiers,
            time_ns: qpc_now_ns(),
        });
    }

    fn handle_key(&mut self, wparam: WPARAM, lparam: LPARAM, pressed: bool) {
        let vk = (wparam.0 & 0xFFFF) as u16;
        let scan_code = ((lparam.0 >> 16) & 0xFF) as u32;
        let extended = ((lparam.0 >> 24) & 1) != 0;
        let modifiers = self.refresh_modifiers();
        let key = if pressed {
            let key = make_key_press(vk, extended, modifiers, translate_vk_utf8(u32::from(vk), scan_code));
            let phase = if lparam.0 & (1 << 30) != 0 { ctk::KeyPhase::Repeat } else { ctk::KeyPhase::Down(None) };
            ctk::KeyEvent::Press { key, phase }
        } else {
            ctk::KeyEvent::End(ctk::KeyEnd::Released(crate::keys::vk_to_keysym(vk, extended, modifiers, "")))
        };
        self.route_input(RouterInput::Key {
            key,
            time_ns: qpc_now_ns(),
        });
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        if fullscreen_style(window_style(hwnd)) { return LRESULT(0); }
        let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
        if unsafe { IsZoomed(hwnd) }.as_bool() {
            let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            if !monitor.is_invalid() {
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if unsafe { GetMonitorInfoW(monitor, &mut mi) }.as_bool() {
                    params.rgrc[0] = mi.rcWork;
                    return LRESULT(0);
                }
            }
        }
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let (fx, fy) = resize_frame_insets(dpi);
        params.rgrc[0].left += fx;
        params.rgrc[0].right -= fx;
        params.rgrc[0].bottom -= fy;
        return LRESULT(0);
    }
    if msg == WM_NCHITTEST {
        if fullscreen_style(window_style(hwnd)) { return LRESULT(HTCLIENT as isize); }
        let default = unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        if default.0 as u32 == HTCLIENT && !unsafe { IsZoomed(hwnd) }.as_bool() {
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
                let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
                let (_, fy) = resize_frame_insets(dpi);
                let y = signed_hi_word(lparam);
                if y >= rect.top && y < rect.top + fy {
                    return LRESULT(HTTOP as isize);
                }
            }
        }
        return default;
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<ShellState>;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let cell = unsafe { &*ptr };

    match msg {
        WM_GETOBJECT => {
            let pending = {
                let Ok(mut state) = cell.try_borrow_mut() else {
                    return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
                };
                state.a11y.handle_wm_getobject(wparam, lparam)
            };
            if let Some(result) = pending {
                let raw: accesskit_windows::LRESULT = result.into();
                return LRESULT(raw.0);
            }
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        WM_APP_A11Y => {
            let events = {
                let Ok(mut state) = cell.try_borrow_mut() else {
                    return LRESULT(0);
                };
                state.sync_content_sink();
                state.a11y.drain_pending()
            };
            for batch in events {
                batch.raise();
            }
            return LRESULT(0);
        }
        WM_APP_SHELL_CMD => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.drain_commands();
            }
            return LRESULT(0);
        }
        WM_APP_BIND_CONTENT => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.sync_content_sink();
            }
            return LRESULT(0);
        }
        WM_COPYDATA => {
            let (paths, cb) = {
                let cds = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
                let Some((tag, cb)) = cell.try_borrow().ok().and_then(|state| state.open_paths.clone())
                else {
                    return LRESULT(0);
                };
                if cds.dwData != tag {
                    return LRESULT(0);
                }
                let slice = if cds.cbData == 0 || cds.lpData.is_null() {
                    &[][..]
                } else {
                    unsafe {
                        std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)
                    }
                };
                (decode_open_paths_payload(slice), cb)
            };
            for path in paths {
                cb(path);
            }
            return LRESULT(1);
        }
        WM_GETMINMAXINFO => {
            if let Ok(state) = cell.try_borrow() {
                let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                let s = state.scale.max(0.5);
                mmi.ptMinTrackSize.x = (f64::from(state.min_size[0]) * s).round() as i32;
                mmi.ptMinTrackSize.y = (f64::from(state.min_size[1]) * s).round() as i32;
                return LRESULT(0);
            }
        }
        WM_ENTERSIZEMOVE => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.resizing = true;
                state.publish_layout(qpc_now_ns());
            }
            return LRESULT(0);
        }
        WM_EXITSIZEMOVE => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.resizing = false;
                state.publish_layout(qpc_now_ns());
            }
            return LRESULT(0);
        }
        WM_SIZE => {
            let width = signed_lo_word(lparam);
            let height = signed_hi_word(lparam);
            if width > 0
                && height > 0
                && let Ok(mut state) = cell.try_borrow_mut()
            {
                let s = state.scale.max(0.5);
                state.logical_size = [
                    (f64::from(width) / s).round().max(1.0) as u32,
                    (f64::from(height) / s).round().max(1.0) as u32,
                ];
                state.maximized = unsafe { IsZoomed(hwnd) }.as_bool();
                state.publish_layout(qpc_now_ns());
            }
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF).max(96) as f64;
            let new_scale = new_dpi / 96.0;
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            let _ = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            let events = {
                if let Ok(mut state) = cell.try_borrow_mut() {
                    state.scale = new_scale;
                    state.cursors.reload_for_dpi(new_dpi.round() as u32);
                    if state.pointer_in_client {
                        state.apply_cursor();
                    }
                    let mut client = RECT::default();
                    if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
                        let w = (client.right - client.left).max(1) as f64;
                        let h = (client.bottom - client.top).max(1) as f64;
                        state.logical_size = [
                            (w / new_scale).round().max(1.0) as u32,
                            (h / new_scale).round().max(1.0) as u32,
                        ];
                    }
                    if state.ime_desired.enabled {
                        state.apply_ime_state();
                    }
                    state.publish_layout(qpc_now_ns());
                    state.a11y.update_scale(new_scale)
                } else {
                    Vec::new()
                }
            };
            for batch in events {
                batch.raise();
            }
            return LRESULT(0);
        }
        WM_SETFOCUS => {
            let events = {
                if let Ok(mut state) = cell.try_borrow_mut() {
                    state.ui_tx.send(ShellUiMsg::WindowFocus(true));
                    state.a11y.update_focus(true)
                } else {
                    None
                }
            };
            if let Some(batch) = events {
                batch.raise();
            }
            return LRESULT(0);
        }
        WM_KILLFOCUS => {
            let events = {
                if let Ok(mut state) = cell.try_borrow_mut() {
                    state.ui_tx.send(ShellUiMsg::WindowFocus(false));
                    state.a11y.update_focus(false)
                } else {
                    None
                }
            };
            if let Some(batch) = events {
                batch.raise();
            }
            return LRESULT(0);
        }
        WM_ERASEBKGND => {
            return LRESULT(1);
        }
        WM_SYSCOMMAND => {
            if (wparam.0 & 0xFFF0) == SC_KEYMENU as usize && lparam.0 == 0 {
                return LRESULT(0);
            }
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) != 0;
            let events = {
                if let Ok(mut state) = cell.try_borrow_mut() {
                    state.refresh_modifiers();
                    state.sync_content_sink();
                    let mut layout = (*state.shared.shell.layout.load_full()).clone();
                    layout.activated = active;
                    state.shared.shell.layout.store(Arc::new(layout));
                    state.ui_tx.send(ShellUiMsg::WindowFocus(active));
                    state.a11y.update_focus(active)
                } else {
                    None
                }
            };
            if let Some(batch) = events {
                batch.raise();
            }
        }
        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP | WM_POINTERLEAVE
        | WM_POINTERCAPTURECHANGED => {
            if let Ok(mut state) = cell.try_borrow_mut()
                && state.handle_pointer_message(msg, wparam)
            {
                return LRESULT(0);
            }
        }
        WM_SETCURSOR => {
            let hit = (lparam.0 & 0xFFFF) as u32;
            if let Ok(mut state) = cell.try_borrow_mut() {
                if hit == HTCLIENT {
                    state.pointer_in_client = true;
                    state.apply_cursor();
                    return LRESULT(1);
                }
                state.pointer_in_client = false;
            }
        }
        WM_MOUSEMOVE => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.handle_mouse_move(lparam);
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.tracking_mouse_leave = false;
                state.pointer_in_client = false;
                state.route_input(RouterInput::PointerLeave {
                    time_ns: qpc_now_ns(),
                });
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.handle_mouse_button(MouseButton::Primary, true, lparam);
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.handle_mouse_button(MouseButton::Primary, false, lparam);
            }
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.handle_mouse_button(MouseButton::Secondary, true, lparam);
            }
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.handle_mouse_button(MouseButton::Secondary, false, lparam);
            }
            return LRESULT(0);
        }
        WM_MBUTTONDOWN => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.handle_mouse_button(MouseButton::Middle, true, lparam);
            }
            return LRESULT(0);
        }
        WM_MBUTTONUP => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.handle_mouse_button(MouseButton::Middle, false, lparam);
            }
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.handle_mouse_wheel(false, wparam, lparam);
            }
            return LRESULT(0);
        }
        WM_MOUSEHWHEEL => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.handle_mouse_wheel(true, wparam, lparam);
            }
            return LRESULT(0);
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.handle_key(wparam, lparam, true);
            }
            return LRESULT(0);
        }
        WM_KEYUP | WM_SYSKEYUP => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.handle_key(wparam, lparam, false);
            }
        }
        WM_CLOSE => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.sync_content_sink();
                if let Some(sink) = &state.content_sink {
                    sink.on_content_event(RoutedContentEvent::RequestClose);
                } else {
                    let _ = unsafe { DestroyWindow(hwnd) };
                }
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            if let Ok(state) = cell.try_borrow() {
                state.hwnd_atomic.store(0, Ordering::Release);
                state
                    .shared
                    .telemetry
                    .closed
                    .store(true, Ordering::Release);
            }
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => {}
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn spawn_win32_shell_thread(
    config: ShellLaunchConfig,
    instance: Option<SingleInstance>,
    on_open_file: Option<Arc<dyn Fn(PathBuf) + Send + Sync>>,
    a11y_hub: Arc<Win32A11yHub>,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
) -> Result<SpawnedShell, String> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<ShellReady<Win32EmbeddedSurface>, String>>();
    let (content_bind_tx, content_bind_rx) = mpsc::channel::<Arc<dyn ContentEventSink>>();
    let (cmd_tx, cmd_rx) = mpsc::channel::<ShellCmd>();
    let hwnd_atomic = Arc::new(AtomicUsize::new(0));
    let hwnd_for_shell = Arc::clone(&hwnd_atomic);

    let thread = std::thread::Builder::new()
        .name("ctk-win32-shell".into())
        .spawn(move || {
            let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
            let com_ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();

            let init = (|| -> Result<(Rc<RefCell<ShellState>>, ShellReady<Win32EmbeddedSurface>), String> {
                let hmodule = unsafe { GetModuleHandleW(PCWSTR::null()) }
                    .map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
                let hinstance = HINSTANCE(hmodule.0);
                let class_wide = to_wide_null(
                    instance.as_ref().map_or(config.app_id.as_str(), |i| i.window_class.as_str()),
                );
                let title_wide = to_wide_null(&config.title);
                let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }
                    .map_err(|e| format!("LoadCursorW failed: {e}"))?;

                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(wnd_proc),
                    hInstance: hinstance,
                    hCursor: cursor,
                    lpszClassName: PCWSTR(class_wide.as_ptr()),
                    ..Default::default()
                };
                unsafe { RegisterClassExW(&wc) };

                let hwnd = unsafe {
                    CreateWindowExW(
                        WS_EX_NOREDIRECTIONBITMAP,
                        PCWSTR(class_wide.as_ptr()),
                        PCWSTR(title_wide.as_ptr()),
                        WS_OVERLAPPEDWINDOW,
                        CW_USEDEFAULT,
                        CW_USEDEFAULT,
                        config.initial_size[0].max(config.min_size[0]) as i32,
                        config.initial_size[1].max(config.min_size[1]) as i32,
                        None,
                        None,
                        Some(hinstance),
                        None,
                    )
                }
                .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

                let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f64;
                let scale = dpi / 96.0;
                let client_w = (f64::from(config.initial_size[0]) * scale).round() as i32;
                let client_h = (f64::from(config.initial_size[1]) * scale).round() as i32;
                let (outer_w, outer_h) =
                    frameless_window_outer_size(client_w, client_h, dpi.round() as u32);
                let margins = MARGINS {
                    cxLeftWidth: 0,
                    cxRightWidth: 0,
                    cyTopHeight: 1,
                    cyBottomHeight: 0,
                };
                let _ = unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) };
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        outer_w,
                        outer_h,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    )
                };

                let mut client = RECT::default();
                let _ = unsafe { GetClientRect(hwnd, &mut client) };
                let logical_size = [
                    (f64::from((client.right - client.left).max(1)) / scale)
                        .round()
                        .max(1.0) as u32,
                    (f64::from((client.bottom - client.top).max(1)) / scale)
                        .round()
                        .max(1.0) as u32,
                ];

                let dcomp = Arc::new(Mutex::new(DCompTree::new(hwnd)?));
                let content_visual = dcomp.lock().unwrap().visual_raw(VisualRole::Content);
                let dcomp_for_commit = Arc::clone(&dcomp);
                let geometry_for_commit = shared.canvas_geometry.clone();
                let commit_dcomp: Arc<dyn Fn() -> Result<(), String> + Send + Sync> =
                    Arc::new(move || {
                        let mut tree = dcomp_for_commit.lock().unwrap();
                        if geometry_for_commit.can_parent_commit() { tree.commit() } else { Ok(()) }
                    });
                let dcomp_for_clip = Arc::clone(&dcomp);
                let geometry_for_clip = shared.canvas_geometry.clone();
                let set_content_clip: Arc<dyn Fn([u32; 2]) -> Result<(), String> + Send + Sync> =
                    Arc::new(move |physical| {
                        let mut tree = dcomp_for_clip.lock().unwrap();
                        tree.set_clip(
                            VisualRole::Content,
                            physical[0].max(1) as f32,
                            physical[1].max(1) as f32,
                        )?;
                        if geometry_for_clip.can_parent_commit() { tree.commit_if_dirty() } else { Ok(()) }
                    });

                let (screen_extent, screen_ppi) = query_monitor_info(hwnd);
                if let Some((vblank_ns, period_ns)) = query_dwm_timing() {
                    shared.compositor.ui_clock.observe(vblank_ns, period_ns);
                }

                let mut a11y = Win32ShellA11y::new(hwnd, scale, a11y_hub);
                a11y.ensure_placeholder_root(&config.title);

                let (vblank, vblank_thread) = VBlankPacer::start(Arc::clone(&shared), comp_tx.clone());
                let compositor = Box::new(Win32CompositorPlatform {
                    geometry_gate: shared.canvas_geometry.clone(),
                    dcomp: Arc::clone(&dcomp),
                    vblank,
                    vblank_thread: Some(vblank_thread),
                    last_main_clip: Mutex::new([0, 0]),
                    last_popup_clip: Mutex::new([[0, 0], [0, 0]]),
                });

                hwnd_for_shell.store(hwnd.0 as usize, Ordering::Release);
                let shell_handle: Arc<dyn ShellHandle> = Arc::new(Win32ShellHandle {
                    hwnd: Arc::clone(&hwnd_for_shell),
                    tx: cmd_tx,
                });

                let embedded = Win32EmbeddedSurface {
                    hwnd: hwnd.0 as usize,
                    content_visual,
                    surface_lease: Arc::clone(&dcomp) as Arc<dyn std::any::Any + Send + Sync>,
                    commit_dcomp,
                    set_content_clip,
                    screen_extent,
                    screen_ppi,
                };

                let router = InputRouter::new(Arc::clone(&shared), comp_tx.clone(), ui_tx.clone());
                let cursors = Win32CursorCache::new(cursor, dpi.round() as u32);
                let state = Rc::new(RefCell::new(ShellState {
                    hwnd,
                    hwnd_atomic: Arc::clone(&hwnd_for_shell),
                    min_size: config.min_size,
                    logical_size,
                    scale,
                    maximized: false,
                    fullscreen_restore: None,
                    resizing: false,
                    tracking_mouse_leave: false,
                    pointer_in_client: false,
                    mouse_buttons_down: 0,
                    configure_serial: 0,
                    cursors,
                    desired_cursor: CursorIcon::Default,
                    applied_cursor: None,
                    cached_modifiers: KeyModifiers::default(),
                    ime_desired: ImeCursorState::default(),
                    ime_enabled_applied: None,
                    shared,
                    comp_tx,
                    ui_tx,
                    router,
                    content_sink: None,
                    content_bind_rx,
                    cmd_rx,
                    dcomp,
                    a11y,
                    open_paths: instance
                        .as_ref()
                        .zip(on_open_file)
                        .map(|(i, cb)| (i.open_paths_tag, cb)),
                    menu_popup: None,
                    tooltip_popup: None,
                    pen_devices: HashMap::new(),
                    pen_sequence: 0,
                    pen_down_ids: HashMap::new(),
                    pen_barrel_ids: HashMap::new(),
                    next_press_gen: 0,
                    active_win32_grants: HashMap::new(),
                    mouse_primary_grant_gen: None,
                    pointer_grant_gens: HashMap::new(),
                }));

                unsafe {
                    SetWindowLongPtrW(
                        hwnd,
                        GWLP_USERDATA,
                        Rc::as_ptr(&state) as isize,
                    );
                }

                let ready = ShellReady {
                    embedded,
                    compositor,
                    shell: shell_handle,
                    initial_scale: scale,
                };
                Ok((state, ready))
            })();

            let state = match init {
                Ok((state, ready)) => {
                    let hwnd = state.borrow().hwnd;
                    let _ = unsafe { ShowWindow(hwnd, SW_SHOW) };
                    state.borrow_mut().publish_layout(qpc_now_ns());
                    if ready_tx.send(Ok(ready)).is_err() {
                        let _ = unsafe { DestroyWindow(hwnd) };
                        if com_ok {
                            unsafe { CoUninitialize() };
                        }
                        return;
                    }
                    state
                }
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                    if com_ok {
                        unsafe { CoUninitialize() };
                    }
                    return;
                }
            };

            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                let _ = unsafe { TranslateMessage(&msg) };
                unsafe { DispatchMessageW(&msg) };
            }

            let hwnd = state.borrow().hwnd;
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            drop(state);
            if com_ok {
                unsafe { CoUninitialize() };
            }
        })
        .map_err(|e| format!("spawn ctk-win32-shell failed: {e}"))?;

    let ready = ready_rx
        .recv()
        .map_err(|_| "ctk-win32-shell exited before initialization".to_string())??;
    Ok((ready, content_bind_tx, thread))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ime_cursor_rect_scales_and_clamps_to_physical_client_bounds() {
        let scaled = ime_cursor_rect_physical(Rect::new(100.0, 50.0, 2.0, 18.0), 1.5, [1200, 800]);
        assert_eq!(
            (scaled.left, scaled.top, scaled.right, scaled.bottom),
            (150, 75, 153, 102)
        );

        let negative = ime_cursor_rect_physical(Rect::new(-20.0, -10.0, 0.0, 16.0), 2.0, [800, 600]);
        assert_eq!(
            (negative.left, negative.top, negative.right, negative.bottom),
            (0, 0, 1, 32)
        );

        let overflow = ime_cursor_rect_physical(Rect::new(900.0, 700.0, 200.0, 50.0), 1.0, [800, 600]);
        assert_eq!(
            (overflow.left, overflow.top, overflow.right, overflow.bottom),
            (799, 599, 800, 600)
        );

        let invalid = ime_cursor_rect_physical(
            Rect::new(f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0),
            f64::NAN,
            [800, 600],
        );
        assert_eq!(
            (invalid.left, invalid.top, invalid.right, invalid.bottom),
            (0, 0, 1, 1)
        );
    }
}
