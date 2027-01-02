use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::JoinHandle;

use ctk::{
    DoubleClickPolicy, KeyModifiers, MouseButton, OutputScale, PhysicalPx, Point, PointerPhase,
    PointerSource, PressAuthority, PressGrant, WindowCapabilities,
};
use ctk_scene::{CursorIcon, Rect, WindowPart};
use ctk_runtime::ime::{ComposedKeys, ImeComposer, ImeEdit};
use ctk_runtime::shell::ContentSinkSlot;
use ctk_runtime::lifecycle::Lifecycle;
use ctk_runtime::platform::{
    AccessibilityFactory, CompositorPlatform, LoopHost, LoopWaker, PopupAck, RuntimePlatform,
    ShellHandle, ShellLaunchConfig, ShellReady, SpawnedShell, ThreadLoopHost,
};
use ctk_runtime::router::{
    CloseKind, ContactInput, InputRouter, InputTimestamp, PenPhase, RoutedContentEvent, RouterInput, ScrollDelta, ScrollMotion, ScrollPhase,
    ScrollSource, TouchInput,
};
use ctk_runtime::state::{
    CompMsg, CompSender, DisplayRotation, PopupOpenSpec, PopupSlot, RuntimeCore,
    ScreenMetrics, ShellCmd, ShellLayout, ShellUiMsg, ShellUiSender,
};
use windows::Win32::Foundation::{
    HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWM_TIMING_INFO, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea, DwmFlush,
    DwmGetCompositionTimingInfo, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, DEVMODEW, DMDO_DEFAULT, DMDO_90, DMDO_180, DMDO_270, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW,
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromWindow, ScreenToClient,
};
use windows::Win32::System::Ole::{IDropTarget, OleInitialize, OleUninitialize, RegisterDragDrop, RevokeDragDrop};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{MARGINS, POINTER_DEVICE_INFO, POINTER_DEVICE_TYPE_EXTERNAL_PEN};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, GetSystemMetricsForDpi,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::{GetCurrentInputMessageSource, IMDT_TOUCHPAD, INPUT_MESSAGE_SOURCE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GMMP_USE_DISPLAY_POINTS, GetDoubleClickTime, GetKeyState, GetMouseMovePointsEx, MOUSEMOVEPOINT, ReleaseCapture, SetCapture,
    TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Input::Pointer::{
    GetPointerDevice, GetPointerFrameTouchInfoHistory, GetPointerInfo, GetPointerPenInfoHistory, GetPointerType,
    POINTER_FLAG_CANCELED, POINTER_FLAG_DOWN, POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE, POINTER_FLAG_UP, POINTER_FLAG_UPDATE,
    POINTER_FLAGS, POINTER_INFO, POINTER_PEN_INFO, POINTER_TOUCH_INFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateIconFromResourceEx, CreateWindowExW,
    DefWindowProcW, DestroyCursor, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GWL_STYLE,
    GetClientRect, GetCursorPos, GetMessageTime, GetMessageW, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, HCURSOR, HTCAPTION, HTCLIENT, HTMAXBUTTON,
    HTTOP, IDC_APPSTARTING, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_NO, IDC_SIZEALL, IDC_SIZENESW,
    IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IsIconic, IsWindow, IsWindowArranged, IsZoomed, KillTimer, LR_DEFAULTCOLOR, LoadCursorW, MINMAXINFO, MSG,
    NCCALCSIZE_PARAMS, PM_REMOVE, PeekMessageW, PEN_FLAG_BARREL, PEN_FLAG_ERASER, PEN_FLAG_INVERTED, PEN_MASK_PRESSURE,
    PEN_MASK_ROTATION, PEN_MASK_TILT_X, PEN_MASK_TILT_Y, PT_PEN, PT_TOUCH, PostMessageW,
    PostQuitMessage, RegisterClassExW, SC_KEYMENU, SC_RESTORE, SM_CXCURSOR, SM_CXDOUBLECLK, SM_CXPADDEDBORDER,
    SM_CXSIZEFRAME, SM_CYDOUBLECLK, SM_CYSIZEFRAME, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW,
    SET_WINDOW_POS_FLAGS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SendMessageW,
    SetCursor, SetCursorPos, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_COPYDATA, WM_DESTROY, WM_DPICHANGED,
    WM_DISPLAYCHANGE, WM_ENDSESSION, WM_ENTERSIZEMOVE, WM_ERASEBKGND, WM_EXITMENULOOP, WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_GETOBJECT,
    WM_KEYDOWN, WM_NCRBUTTONUP, EnableMenuItem, GetSystemMenu, MF_BYCOMMAND, MF_ENABLED, MF_GRAYED, SC_CLOSE, SC_MAXIMIZE,
    SC_MINIMIZE, SC_MOVE, SC_SIZE, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenu,
    WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOVE, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN,
    WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE,
    WM_POINTERCAPTURECHANGED, WM_POINTERDOWN, WM_POINTERLEAVE, WM_POINTERUP, WM_POINTERUPDATE,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS, WM_SETTINGCHANGE, WM_SIZE, WM_SYSCOMMAND, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WM_TIMER, WNDCLASSEXW, WINDOWPLACEMENT, WS_EX_NOREDIRECTIONBITMAP, WS_MAXIMIZE, WS_MINIMIZE, WS_OVERLAPPEDWINDOW, WS_POPUP,
};
use windows::core::PCWSTR;

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_CAPTURECHANGED: u32 = 0x0215;
const ROUTER_TICK_TIMER_ID: usize = 1;

use crate::a11y::{WM_APP_A11Y, Win32A11yHub, Win32AccessibilityBridge, Win32ShellA11y};
use crate::clock::{
    WaitableTimerLoopWaker, Win32Clock, input_time_ns, pointer_timestamp, qpc_count_to_ns, qpc_now_ns, thread_cpu_ms,
};
use crate::dcomp::{DCompTree, VisualRole};
use crate::ime::{
    CompositionMessage, CompositionState, GCS_COMPATTR, GCS_COMPSTR, GCS_CURSORPOS, GCS_RESULTSTR,
    ISC_SHOWUICOMPOSITIONWINDOW, WM_CHAR, WM_DEADCHAR, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION,
    WM_IME_SETCONTEXT, WM_IME_STARTCOMPOSITION, WM_SYSCHAR, WM_SYSDEADCHAR, ime_allowed, ime_owns,
    translated_text,
};
use crate::keys::make_key_press;
use crate::mouse_trail::{TrailPoint, latest_made_ns, skipped_points, times_between};
use crate::protocol::{
    ContactMove, FramelessInsets, SingleInstance, arranged_edges, dwm_window_conventions, fit_to_work_area, ZOOM_IN_CUR,
    ZOOM_OUT_CUR, decode_open_paths_payload, extract_cur_resource, normalize_pen_pressure, place_popup_logical,
    rotation_deg_to_rad, tilt_deg_to_rad, workspace_work_area,
};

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
    fn ImmGetCompositionStringW(himc: *mut c_void, index: u32, buf: *mut c_void, len: u32) -> i32;
    fn ImmNotifyIME(himc: *mut c_void, action: u32, index: u32, value: u32) -> i32;
    fn ImmReleaseContext(hwnd: *mut c_void, himc: *mut c_void) -> i32;
    fn ImmSetCompositionWindow(himc: *mut c_void, form: *const CompositionForm) -> i32;
    fn ImmSetCandidateWindow(himc: *mut c_void, form: *const CandidateForm) -> i32;
}

pub(crate) fn ime_cursor_rect_physical(
    cursor_rect: Rect,
    scale: f64,
    client_px: [u32; 2],
) -> RECT {
    let safe_scale = if scale.is_finite() && scale > 0.0 {
        scale.max(0.5)
    } else {
        1.0
    };
    let [max_w, max_h] = client_px.map(|px| px.clamp(1, i32::MAX as u32) as i32);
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
type PenDevice = (Arc<content_input::InputDevice>, content_input::SampleFlags);
const WM_APP_BIND_CONTENT: u32 = WM_APP + 3;

pub(crate) fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn message_touch_phase(msg: u32, flags: POINTER_FLAGS) -> Option<PointerPhase> {
    if (flags & POINTER_FLAG_CANCELED).0 != 0 {
        return Some(PointerPhase::Cancel);
    }
    match msg {
        WM_POINTERDOWN => Some(PointerPhase::Down),
        WM_POINTERUPDATE => Some(PointerPhase::Move),
        WM_POINTERUP => Some(PointerPhase::Up),
        WM_POINTERCAPTURECHANGED | WM_POINTERLEAVE => Some(PointerPhase::Cancel),
        _ => None,
    }
}

fn frame_touch_phase(flags: POINTER_FLAGS) -> Option<PointerPhase> {
    let set = |flag: POINTER_FLAGS| (flags & flag).0 != 0;
    if set(POINTER_FLAG_CANCELED) {
        Some(PointerPhase::Cancel)
    } else if set(POINTER_FLAG_DOWN) {
        Some(PointerPhase::Down)
    } else if set(POINTER_FLAG_UP) {
        Some(PointerPhase::Up)
    } else if set(POINTER_FLAG_UPDATE) && set(POINTER_FLAG_INCONTACT) {
        Some(PointerPhase::Move)
    } else {
        None
    }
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

fn current_modifiers() -> KeyModifiers {
    let down = |vk: i32| (unsafe { GetKeyState(vk) } as u16 & 0x8000) != 0;
    KeyModifiers {
        shift: down(VK_SHIFT.0 as i32),
        ctrl: down(VK_CONTROL.0 as i32),
        alt: down(VK_MENU.0 as i32),
        logo: down(VK_LWIN.0 as i32) || down(VK_RWIN.0 as i32),
        ..KeyModifiers::default()
    }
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

fn resize_frame_insets(dpi: u32) -> FramelessInsets {
    let pad = unsafe { GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) };
    FramelessInsets {
        side: unsafe { GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) } + pad,
        bottom: unsafe { GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) } + pad,
    }
}

fn system_double_click(scale: f64) -> DoubleClickPolicy {
    let dpi = (scale * 96.0).round() as u32;
    let extent = unsafe { GetSystemMetricsForDpi(SM_CXDOUBLECLK, dpi).max(GetSystemMetricsForDpi(SM_CYDOUBLECLK, dpi)) };
    DoubleClickPolicy {
        interval_ns: u64::from(unsafe { GetDoubleClickTime() }) * 1_000_000,
        distance: extent as f32 * 0.5 / scale.max(0.5) as f32,
    }
}

fn rect_edges(rect: RECT) -> [i32; 4] {
    [rect.left, rect.top, rect.right, rect.bottom]
}

fn monitor_areas(hwnd: HWND) -> Option<([i32; 4], [i32; 4])> {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    (!monitor.is_invalid() && unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool())
        .then(|| (rect_edges(info.rcWork), rect_edges(info.rcMonitor)))
}

fn place_client_in_work_area(hwnd: HWND, client_px: [i32; 2], flags: SET_WINDOW_POS_FLAGS) {
    let mut window = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut window) };
    let insets = resize_frame_insets(unsafe { GetDpiForWindow(hwnd) }.max(96));
    let left = window.left + insets.side;
    let outer = insets.outer_for_client([left, window.top, left + client_px[0], window.top + client_px[1]]);
    let [l, t, r, b] = monitor_areas(hwnd).map_or(outer, |(work, _)| fit_to_work_area(outer, work));
    let _ = unsafe { SetWindowPos(hwnd, None, l, t, r - l, b - t, flags | SWP_NOZORDER | SWP_NOACTIVATE) };
}

fn place_default_window(hwnd: HWND, client_px: [i32; 2]) -> bool {
    let Some((work, monitor)) = monitor_areas(hwnd) else {
        place_client_in_work_area(hwnd, client_px, SWP_FRAMECHANGED);
        return false;
    };
    let insets = resize_frame_insets(unsafe { GetDpiForWindow(hwnd) }.max(96));
    let [l, t, r, b] = insets.default_outer(client_px, work);
    let _ = unsafe { SetWindowPos(hwnd, None, l, t, r - l, b - t, SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE) };
    crate::protocol::fills_monitor(client_px, monitor)
}

fn show_window_menu(hwnd: HWND, at: POINT) {
    let menu = unsafe { GetSystemMenu(hwnd, false) };
    if menu.is_invalid() { return; }
    let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
    for (command, enabled) in [(SC_RESTORE, zoomed), (SC_MOVE, !zoomed), (SC_SIZE, !zoomed), (SC_MINIMIZE, true), (SC_MAXIMIZE, !zoomed), (SC_CLOSE, true)] {
        let _ = unsafe { EnableMenuItem(menu, command, MF_BYCOMMAND | if enabled { MF_ENABLED } else { MF_GRAYED }) };
    }
    let command = unsafe { TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_TOPALIGN, at.x, at.y, None, hwnd, None) };
    if command.0 != 0 {
        let _ = unsafe { PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(command.0 as usize), LPARAM(0)) };
    }
}

fn restore_within_work_area(hwnd: HWND) {
    let mut placement = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    let (Ok(()), Some((work, monitor))) = (unsafe { GetWindowPlacement(hwnd, &mut placement) }, monitor_areas(hwnd)) else {
        let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
        return;
    };
    let [left, top, right, bottom] =
        fit_to_work_area(rect_edges(placement.rcNormalPosition), workspace_work_area(work, monitor));
    placement.rcNormalPosition = RECT { left, top, right, bottom };
    placement.showCmd = SW_RESTORE.0 as u32;
    if unsafe { SetWindowPlacement(hwnd, &placement) }.is_err() {
        let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
    }
}

fn apply_pointer_outcome(cell: &RefCell<ShellState>, hwnd: HWND, outcome: PointerOutcome) -> bool {
    match outcome {
        PointerOutcome::Unhandled => return false,
        PointerOutcome::Handled => {}
        PointerOutcome::GrabWindowAt(pointer) => grab_window_at(cell, hwnd, pointer),
        PointerOutcome::MoveWindowTo([x, y]) => {
            let _ = unsafe { SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
        }
    }
    true
}

fn grab_window_at(cell: &RefCell<ShellState>, hwnd: HWND, pointer: POINT) {
    if unsafe { IsZoomed(hwnd) }.as_bool() {
        let (mut client, mut local) = (RECT::default(), pointer);
        let measured = unsafe { GetClientRect(hwnd, &mut client) }.is_ok() && unsafe { ScreenToClient(hwnd, &mut local) }.as_bool();
        restore_within_work_area(hwnd);
        let mut restored = RECT::default();
        if measured && unsafe { GetWindowRect(hwnd, &mut restored) }.is_ok() {
            let insets = resize_frame_insets(unsafe { GetDpiForWindow(hwnd) }.max(96));
            let [x, y] = insets.restored_origin_under_pointer(
                [pointer.x, pointer.y], [local.x, local.y], client.right - client.left, restored.right - restored.left);
            let _ = unsafe { SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
        }
    }
    let mut window = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut window) };
    if let Ok(mut state) = cell.try_borrow_mut() && let Some(drag) = state.contact_move.as_mut() {
        drag.grab_at([pointer.x, pointer.y], [window.left, window.top]);
    }
}

fn screen_metrics(hwnd: HWND) -> Option<ScreenMetrics> {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_invalid() {
        return None;
    }
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut mi) }.as_bool() {
        return None;
    }
    let w = (mi.rcMonitor.right - mi.rcMonitor.left).max(1) as u32;
    let h = (mi.rcMonitor.bottom - mi.rcMonitor.top).max(1) as u32;
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
    Some(ScreenMetrics { extent: [w, h], ppi: Some(dpi), physical_ppi: None })
}

fn display_info(hwnd: HWND) -> (u64, Option<DisplayRotation>) {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_invalid() {
        return (0, None);
    }
    let display_id = monitor.0 as usize as u64;
    let mut info = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, (&mut info as *mut MONITORINFOEXW).cast()) }.as_bool() {
        return (display_id, None);
    }
    let mut mode = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    if !unsafe { EnumDisplaySettingsW(PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool() {
        return (display_id, None);
    }
    let rotation = match unsafe { mode.Anonymous1.Anonymous2.dmDisplayOrientation } {
        DMDO_DEFAULT => Some(DisplayRotation::R0),
        DMDO_90 => Some(DisplayRotation::R270),
        DMDO_180 => Some(DisplayRotation::R180),
        DMDO_270 => Some(DisplayRotation::R90),
        _ => None,
    };
    (display_id, rotation)
}

pub struct Win32EmbeddedSurface {
    pub hwnd: usize,
    pub content_visual: *mut c_void,
    pub surface_lease: Arc<dyn std::any::Any + Send + Sync>,
    pub commit_dcomp: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
    pub set_content_clip: Arc<dyn Fn([u32; 2]) -> Result<(), String> + Send + Sync>,
    pub screen: Option<ScreenMetrics>,
}

unsafe impl Send for Win32EmbeddedSurface {}

pub type OpenFileHandler = Arc<dyn Fn(Vec<PathBuf>) + Send + Sync>;

pub struct Win32RuntimePlatform {
    instance: Option<SingleInstance>,
    on_open_file: Option<OpenFileHandler>,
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
        handler: OpenFileHandler,
    ) -> Self {
        self.on_open_file = Some(handler);
        self
    }
}

impl RuntimePlatform<Win32EmbeddedSurface> for Win32RuntimePlatform {
    fn thread_cpu_ms(&self) -> f64 {
        thread_cpu_ms()
    }

    fn loop_host(&self) -> Arc<dyn LoopHost> {
        Arc::new(ThreadLoopHost::new(Arc::new(Win32Clock), Arc::new(|| Ok(Arc::new(WaitableTimerLoopWaker::new()?) as Arc<dyn LoopWaker>))))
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
    ) -> Result<SpawnedShell<Win32EmbeddedSurface>, String> {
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
                    let (want_cb, popup_seqs) = {
                        let mut guard = runner.state.lock().unwrap();
                        while !guard.shutdown && !guard.frame_cb && guard.popup_seqs.is_empty() {
                            guard = runner.cv.wait(guard).unwrap();
                        }
                        if guard.shutdown {
                            break;
                        }
                        let cb = guard.frame_cb;
                        guard.frame_cb = false;
                        let ps = std::mem::take(&mut guard.popup_seqs);
                        (cb, ps)
                    };

                    if unsafe { DwmFlush() }.is_err() {
                        std::thread::sleep(std::time::Duration::from_millis(16));
                    }
                    let now_ns = qpc_now_ns();
                    let (vblank_ns, period_ns) = query_dwm_timing()
                        .unwrap_or((now_ns, 16_666_667));
                    let presented_ns = if vblank_ns > 0 { vblank_ns } else { now_ns };
                    let presented = |seq| ctk_runtime::state::PresentedFrame { seq, presented_ns };
                    shared.record_vblank(presented_ns, period_ns);
                    shared.record_presented(period_ns, [], popup_seqs.into_iter().map(|(_, seq)| presented(seq)));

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
    dcomp: Arc<Mutex<DCompTree>>,
    vblank: Arc<VBlankPacer>,
    vblank_thread: Option<JoinHandle<()>>,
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
    fn create_popup_surface(
        &self,
        instance: &wgpu::Instance,
        slot: PopupSlot,
    ) -> Result<wgpu::Surface<'static>, String> {
        let PopupSlot::Tooltip = slot;
        let raw = self.dcomp.lock().unwrap().visual_raw(VisualRole::TooltipPopup);
        unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CompositionVisual(raw)) }
            .map_err(|e| format!("create_popup_surface({slot:?}) failed: {e}"))
    }

    fn request_main_frame_callback(&self) {
        self.vblank.request_frame_callback();
    }

    fn set_popup_viewport(&self, slot: PopupSlot, source: (f64, f64, f64, f64), _dest: (i32, i32)) {
        let w = source.2.round().max(1.0) as f32;
        let h = source.3.round().max(1.0) as f32;
        let mut tree = self.dcomp.lock().unwrap();
        let _ = tree.set_popup_viewport_clip(slot, w, h);
    }

    fn request_popup_presentation_feedback(&self, slot: PopupSlot, seq: u64) -> bool {
        self.vblank.request_popup_feedback(slot, seq);
        true
    }

    fn flush_main_commit(&self) {
        let mut tree = self.dcomp.lock().unwrap();
        let _ = tree.commit_if_dirty();
    }

    fn flush(&self) {
        self.flush_main_commit();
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
    progress: HCURSOR,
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
            progress: load(IDC_APPSTARTING),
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
        use CursorIcon::*;
        match icon {
            Hidden => None,
            Default => Some(self.arrow),
            Pointer | Grab => Some(self.hand),
            Text => Some(self.ibeam),
            Crosshair => Some(self.cross),
            Grabbing | Move => Some(self.size_all),
            ZoomIn => Some(self.zoom_in.unwrap_or(self.cross)),
            ZoomOut => Some(self.zoom_out.unwrap_or(self.cross)),
            ColResize | EwResize | EResize | WResize => Some(self.size_we),
            RowResize | NsResize | NResize | SResize => Some(self.size_ns),
            NwseResize | NwResize | SeResize => Some(self.size_nwse),
            NeswResize | NeResize | SwResize => Some(self.size_nesw),
            NotAllowed => Some(self.no),
            Progress => Some(self.progress),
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
    generation: u64,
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
    scale: f64,
    last_display_rotation: Option<(u64, DisplayRotation)>,
    conventions: ctk::WindowConventions,
    fullscreen_restore: Option<FullscreenRestore>,
    resizing: bool,
    tracking_mouse_leave: bool,
    tracking_maximize_leave: bool,
    pointer_in_client: bool,
    mouse_buttons_down: u8,
    mouse_left_at: Option<POINT>,
    mouse_trail: Option<(TrailPoint, u64)>,
    configure_serial: u32,
    cursors: Win32CursorCache,
    desired_cursor: ctk::CursorDecision,
    cursor_device: ctk::CursorDevice,
    applied_cursor: Option<CursorIcon>,
    cached_modifiers: KeyModifiers,
    ime: ImeComposer,
    ime_composition: CompositionState,
    composing_keys: ComposedKeys,
    ime_enabled_applied: Option<bool>,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
    router: InputRouter,
    content: ContentSinkSlot,
    cmd_rx: mpsc::Receiver<ShellCmd>,
    dcomp: Arc<Mutex<DCompTree>>,
    a11y: Win32ShellA11y,
    open_paths: Option<(usize, OpenFileHandler)>,
    tooltip_popup: Option<ActivePopupRect>,
    pen_devices: HashMap<(usize, Option<Arc<str>>), PenDevice>,
    pen_keys: HashMap<u32, Option<Arc<str>>>,
    pen_down_ids: HashMap<u32, bool>,
    pen_normalizer: content_input::ContactNormalizer,
    next_press_gen: u64,
    active_win32_grants: HashMap<u64, (u64, bool)>,
    mouse_primary_grant_gen: Option<u64>,
    pointer_grant_gens: HashMap<u32, u64>,
    contact_move: Option<ContactMove>,
    routed_touch_frame: Option<u32>,
    router_deadline_ns: Option<u64>,
    services: Arc<crate::services::Win32Services>,
}

enum MoveHandoff {
    Mouse,
    Contact(u32),
}

enum PointerOutcome {
    Unhandled,
    Handled,
    GrabWindowAt(POINT),
    MoveWindowTo([i32; 2]),
}

impl ShellState {
    fn issue_win32_grant(&mut self, contact_id: u64) -> (u64, PressGrant) {
        self.next_press_gen = self.next_press_gen.wrapping_add(1).max(1);
        let press_gen = self.next_press_gen;
        self.active_win32_grants.insert(press_gen, (contact_id, false));
        (
            press_gen,
            PressGrant::from_native_boundary(PressAuthority::new(contact_id, press_gen)),
        )
    }

    fn consume_win32_grant(&mut self, grant: PressGrant) -> Option<u64> {
        let PressAuthority { contact_id, press_gen, native_serial: None } = grant.into_authority() else {
            return None;
        };
        let (stored_contact, consumed) = self.active_win32_grants.get_mut(&press_gen)?;
        if *consumed || *stored_contact != contact_id {
            return None;
        }
        *consumed = true;
        Some(press_gen)
    }

    fn yield_pointer_to_system_move(&mut self, grant: PressGrant) -> Option<MoveHandoff> {
        let press_gen = self.consume_win32_grant(grant)?;
        let contact = self.pointer_grant_gens.iter().find_map(|(&pointer_id, &granted)| (granted == press_gen).then_some(pointer_id));
        if contact.is_none() && let Some(press_gen) = self.mouse_primary_grant_gen.take() {
            self.active_win32_grants.remove(&press_gen);
        }
        let (touch_slots, _) = self.router.cancel_ui_captures(qpc_now_ns());
        for slot in touch_slots {
            self.clear_pointer_grant(slot as u32);
        }
        Some(contact.map_or(MoveHandoff::Mouse, MoveHandoff::Contact))
    }

    fn follow_contact_move(&mut self, msg: u32, info: &POINTER_INFO) -> PointerOutcome {
        let Some(drag) = self.contact_move else { return PointerOutcome::Unhandled };
        let held = (info.pointerFlags & POINTER_FLAG_INCONTACT).0 != 0 && (info.pointerFlags & POINTER_FLAG_CANCELED).0 == 0;
        if msg == WM_POINTERUPDATE && held {
            let pointer = info.ptPixelLocation;
            return drag.window_origin([pointer.x, pointer.y])
                .map_or(PointerOutcome::GrabWindowAt(pointer), PointerOutcome::MoveWindowTo);
        }
        self.contact_move = None;
        self.pen_down_ids.remove(&drag.pointer_id);
        self.clear_pointer_grant(drag.pointer_id);
        PointerOutcome::Handled
    }

    fn window_part_at(&self, screen: POINT) -> Option<WindowPart> {
        self.router.window_part_at(self.client_point_logical(self.screen_to_client_phys(screen)))
    }

    fn window_menu_anchor(&self) -> POINT {
        let mut origin = POINT::default();
        let _ = unsafe { ClientToScreen(self.hwnd, &mut origin) };
        let band = self.router.caption_band().unwrap_or(0.0) * self.scale.max(0.5) as f32;
        POINT { x: origin.x, y: origin.y + band.round() as i32 }
    }

    fn report_modifiers(&mut self) {
        let modifiers = self.refresh_modifiers();
        self.route_input(RouterInput::Key { key: ctk::KeyEvent::Modifiers(modifiers), time_ns: qpc_now_ns() });
    }

    fn clear_pointer_grant(&mut self, pointer_id: u32) {
        if let Some(press_gen) = self.pointer_grant_gens.remove(&pointer_id) {
            self.active_win32_grants.remove(&press_gen);
        }
    }
    fn apply_cursor(&mut self) {
        let icon = self.desired_cursor.for_device(self.cursor_device);
        unsafe {
            SetCursor(self.cursors.handle(icon));
        }
        if self.applied_cursor != Some(icon) {
            self.applied_cursor = Some(icon);
            *self.shared.telemetry.current_cursor.lock().unwrap() = icon;
        }
    }

    fn mouse_client_input(&mut self) {
        self.pointer_in_client = true;
        self.cursor_device = ctk::CursorDevice::Pointer;
        if self.applied_cursor != Some(self.desired_cursor.for_device(self.cursor_device)) { self.apply_cursor(); }
    }

    fn contact_cursor_input(&mut self, msg: u32, device: Option<ctk::CursorDevice>) {
        self.pointer_in_client = msg != WM_POINTERLEAVE;
        self.cursor_device = device.unwrap_or(self.cursor_device);
        if self.pointer_in_client { self.apply_cursor(); } else { self.applied_cursor = None; }
    }

    fn refresh_modifiers(&mut self) -> KeyModifiers {
        let mods = current_modifiers();
        self.cached_modifiers = mods;
        mods
    }

    fn apply_ime_state(&mut self, reset: bool) -> Option<HWND> {
        if reset {
            self.ime_composition.reset();
        }
        let enabled = ime_allowed(self.ime.enabled(), self.ime.state().purpose);
        if self.ime_enabled_applied != Some(enabled) {
            let flags = if enabled { IACE_DEFAULT } else { 0 };
            unsafe {
                ImmAssociateContextEx(self.hwnd.0, std::ptr::null_mut(), flags);
            }
            self.ime_enabled_applied = Some(enabled);
        }
        if !enabled {
            return None;
        }
        let himc = unsafe { ImmGetContext(self.hwnd.0) };
        if himc.is_null() {
            return None;
        }
        let rect = ime_cursor_rect_physical(
            self.ime.state().cursor_rect,
            self.scale,
            self.shared.shell.layout.load().physical_extent(),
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
        reset.then_some(self.hwnd)
    }

    fn sync_content_sink(&mut self) {
        self.content.sync(&self.shared);
    }

    fn translated_chars(&self) -> Vec<(u32, u16)> {
        let mut messages = Vec::new();
        let mut msg = MSG::default();
        for (first, last) in [(WM_CHAR, WM_DEADCHAR), (WM_SYSCHAR, WM_SYSDEADCHAR)] {
            while unsafe { PeekMessageW(&mut msg, Some(self.hwnd), first, last, PM_REMOVE) }.as_bool() {
                messages.push((msg.message, msg.wParam.0 as u16));
            }
        }
        messages
    }

    fn composition_message(&self, flags: u32) -> CompositionMessage {
        let himc = unsafe { ImmGetContext(self.hwnd.0) };
        if himc.is_null() {
            return CompositionMessage { flags, ..CompositionMessage::default() };
        }
        let read = |index: u32, want: bool| {
            let bytes = if !want { 0 } else { unsafe { ImmGetCompositionStringW(himc, index, std::ptr::null_mut(), 0) } };
            if bytes <= 0 {
                return Vec::new();
            }
            let mut units = vec![0u16; bytes as usize / 2];
            let read = unsafe { ImmGetCompositionStringW(himc, index, units.as_mut_ptr().cast(), (units.len() * 2) as u32) };
            units.truncate(read.max(0) as usize / 2);
            units
        };
        let want_comp = flags & GCS_COMPSTR != 0
            || (flags & GCS_RESULTSTR == 0 && flags & (GCS_COMPATTR | GCS_CURSORPOS) != 0);
        let attrs = if flags & (GCS_COMPSTR | GCS_COMPATTR) == 0 {
            Vec::new()
        } else {
            let bytes = unsafe { ImmGetCompositionStringW(himc, GCS_COMPATTR, std::ptr::null_mut(), 0) };
            if bytes <= 0 {
                Vec::new()
            } else {
                let mut attrs = vec![0u8; bytes as usize];
                let read = unsafe { ImmGetCompositionStringW(himc, GCS_COMPATTR, attrs.as_mut_ptr().cast(), attrs.len() as u32) };
                attrs.truncate(read.max(0) as usize);
                attrs
            }
        };
        let cursor = (flags & GCS_CURSORPOS != 0)
            .then(|| unsafe { ImmGetCompositionStringW(himc, GCS_CURSORPOS, std::ptr::null_mut(), 0) })
            .and_then(|at| usize::try_from(at).ok());
        let message = CompositionMessage {
            flags,
            result: read(GCS_RESULTSTR, flags & GCS_RESULTSTR != 0),
            composition: read(GCS_COMPSTR, want_comp),
            attrs,
            cursor,
        };
        unsafe { ImmReleaseContext(self.hwnd.0, himc) };
        message
    }

    fn route_ime(&mut self, edits: Vec<ImeEdit>) {
        for edit in edits {
            if let Some(ime) = self.ime.edit(edit) {
                self.route_input(RouterInput::Ime { ime, time_ns: qpc_now_ns() });
            }
        }
    }

    fn route_input(&mut self, input: RouterInput) {
        self.sync_content_sink();
        let sink = self.content.sink();
        self.router.handle(input, |act| ctk_runtime::router::dispatch_content_action(sink, act));
        let next = self.router.next_deadline_ns();
        if next != self.router_deadline_ns {
            self.router_deadline_ns = next;
            match next {
                Some(due) => {
                    let delay_ms = due.saturating_sub(qpc_now_ns()).div_ceil(1_000_000).clamp(1, u32::MAX as u64) as u32;
                    let _ = unsafe { SetTimer(Some(self.hwnd), ROUTER_TICK_TIMER_ID, delay_ms, None) };
                }
                None => {
                    let _ = unsafe { KillTimer(Some(self.hwnd), ROUTER_TICK_TIMER_ID) };
                }
            }
        }
    }

    fn client_point_logical(&self, point: [f32; 2]) -> [f32; 2] {
        let scale = OutputScale::new(self.scale.max(0.5));
        Point::<PhysicalPx>::from_array(point)
            .to_logical(scale)
            .to_array()
    }

    fn screen_to_client_phys(&self, pt: POINT) -> [f32; 2] {
        let mut local = pt;
        let _ = unsafe { ScreenToClient(self.hwnd, &mut local) };
        [local.x as f32, local.y as f32]
    }

    fn publish_layout(&mut self, input_ns: u64) {
        let mut client = RECT::default();
        if unsafe { GetClientRect(self.hwnd, &mut client) }.is_err() || client.right <= client.left || client.bottom <= client.top {
            return;
        }
        let client_px = [(client.right - client.left) as u32, (client.bottom - client.top) as u32];
        self.configure_serial = self.configure_serial.wrapping_add(1).max(1);
        let caps = WindowCapabilities {
            minimize: true,
            maximize: true,
            window_menu: true,
            close: true,
        };
        let refresh_hz = query_dwm_timing()
            .map(|(_, period_ns)| 1_000_000_000.0 / period_ns.max(1) as f64)
            .unwrap_or(60.0);
        let previous = self.shared.shell.layout.load();
        let (queried_display_id, queried_rotation) = display_info(self.hwnd);
        let display_id = if queried_display_id != 0 { queried_display_id } else { previous.display_id };
        let rotation = match queried_rotation {
            Some(rotation) => {
                if display_id != 0 {
                    self.last_display_rotation = Some((display_id, rotation));
                }
                Some(rotation)
            }
            None => match self.last_display_rotation {
                Some((prev_display, prev_rot)) if display_id != 0 && prev_display == display_id => Some(prev_rot),
                _ => {
                    if display_id != 0 {
                        self.last_display_rotation = None;
                    }
                    None
                }
            },
        };
        let layout = ShellLayout {
            geometry_epoch: previous.geometry_epoch.wrapping_add(1).max(1),
            size: ctk_runtime::state::SurfaceSize::Physical(client_px),
            scale: self.scale,
            refresh_hz,
            maximized: unsafe { IsZoomed(self.hwnd) }.as_bool(),
            fullscreen: fullscreen_style(window_style(self.hwnd)),
            tiled: arranged_edges(unsafe { IsWindowArranged(self.hwnd) }.as_bool()),
            conventions: self.conventions,
            capabilities: caps,
            double_click: system_double_click(self.scale),
            activated: previous.activated,
            configured: true,
            display_id,
            rotation,
            screen: screen_metrics(self.hwnd),
            ..ShellLayout::default()
        };
        self.sync_content_sink();
        let sink = self.content.sink();
        let layout = self.router.store_layout(layout, input_ns, |action| {
            ctk_runtime::router::dispatch_content_action(sink, action);
        });
        let configure = ctk_runtime::state::SurfaceConfigure::from_layout(&layout, self.configure_serial, self.resizing, input_ns);
        let _ = self.comp_tx.send(CompMsg::Configure(configure));
        self.ui_tx.send(ShellUiMsg::Viewport(configure));
        self.content.send_geometry(&self.shared);
    }

    fn commit_popup_placement(&self) {
        let _ = self.dcomp.lock().unwrap().commit_if_dirty();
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
            None => place_popup_logical(anchor, spec.logical_size, self.shared.shell.layout.load().logical_size()),
        };
        let s = self.scale.max(0.5) as f32;
        let offset_phys = [(rect[0] * s).round(), (rect[1] * s).round()];
        let size_phys = [(rect[2] * s).round().max(1.0), (rect[3] * s).round().max(1.0)];
        {
            let mut tree = self.dcomp.lock().unwrap();
            let _ = tree.set_popup_placement(spec.slot, offset_phys, size_phys, true);
        }
        self.commit_popup_placement();
        let PopupSlot::Tooltip = spec.slot;
        self.tooltip_popup = Some(ActivePopupRect { generation: spec.generation });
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
        let PopupSlot::Tooltip = slot;
        if let Some(expected) = expected_generation
            && self.tooltip_popup.as_ref().map(|p| p.generation) != Some(expected)
        {
            return;
        }
        let prev = self.tooltip_popup.take();
        {
            let mut tree = self.dcomp.lock().unwrap();
            let _ = tree.set_popup_placement(slot, [0.0, 0.0], [0.0, 0.0], false);
        }
        self.commit_popup_placement();
        self.shared
            .telemetry
            .tooltip_popup_mapped
            .store(false, Ordering::Release);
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

    fn request_close(cell: &RefCell<Self>, hwnd: HWND, kind: CloseKind) {
        let Ok(mut state) = cell.try_borrow_mut() else { return };
        state.sync_content_sink();
        let sink = state.content.sink().cloned();
        drop(state);
        match sink {
            Some(sink) => sink.on_content_event(RoutedContentEvent::RequestClose(kind)),
            None => {
                let _ = unsafe { DestroyWindow(hwnd) };
            }
        }
    }

    fn drain_commands(cell: &RefCell<Self>, hwnd: HWND) {
        loop {
            let Ok(cmd) = cell.borrow().cmd_rx.try_recv() else { return };
            match cmd {
                ShellCmd::Minimize => {
                    let _ = unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
                }
                ShellCmd::Maximize => {
                    let _ = unsafe { ShowWindow(hwnd, SW_MAXIMIZE) };
                }
                ShellCmd::Unmaximize => restore_within_work_area(hwnd),
                ShellCmd::ToggleMaximize => {
                    if unsafe { IsZoomed(hwnd) }.as_bool() {
                        restore_within_work_area(hwnd);
                    } else {
                        let _ = unsafe { ShowWindow(hwnd, SW_MAXIMIZE) };
                    }
                }
                ShellCmd::SetFullscreen(fullscreen) => {
                    if fullscreen == fullscreen_style(window_style(hwnd)) { continue; }
                    let (saved, serial) = { let state = cell.borrow(); (state.fullscreen_restore, state.configure_serial) };
                    let result = if fullscreen {
                        FullscreenRestore::enter(hwnd).map(Some)
                    } else if let Some(restore) = saved {
                        restore.leave(hwnd).map(|()| None)
                    } else { continue; };
                    match result {
                        Ok(restore) => {
                            let mut state = cell.borrow_mut();
                            state.fullscreen_restore = restore;
                            if state.configure_serial == serial { state.publish_layout(qpc_now_ns()); }
                        }
                        Err(error) => eprintln!("Win32 fullscreen: {error}"),
                    }
                }
                ShellCmd::StartMove(grant) => {
                    let handoff = cell.borrow_mut().yield_pointer_to_system_move(grant);
                    match handoff {
                        Some(MoveHandoff::Mouse) => {
                            let _ = unsafe { ReleaseCapture() };
                            let _ = unsafe {
                                SendMessageW(
                                    hwnd,
                                    WM_NCLBUTTONDOWN,
                                    Some(WPARAM(HTCAPTION as usize)),
                                    Some(LPARAM(0)),
                                )
                            };
                        }
                        Some(MoveHandoff::Contact(pointer_id)) => {
                            cell.borrow_mut().contact_move = Some(ContactMove::new(pointer_id));
                        }
                        None => {}
                    }
                }
                ShellCmd::ShowWindowMenu(_) => {
                    let _ = unsafe {
                        PostMessageW(
                            Some(hwnd),
                            WM_SYSCOMMAND,
                            WPARAM(SC_KEYMENU as usize),
                            LPARAM(b' ' as isize),
                        )
                    };
                }
                ShellCmd::SetLogicalSize(size) => {
                    if fullscreen_style(window_style(hwnd)) { continue; }
                    let (s, min_size) = { let state = cell.borrow(); (state.scale.max(0.5), state.min_size) };
                    let w = (f64::from(size[0].max(min_size[0])) * s).round() as i32;
                    let h = (f64::from(size[1].max(min_size[1])) * s).round() as i32;
                    place_client_in_work_area(hwnd, [w, h], SET_WINDOW_POS_FLAGS(0));
                }
                ShellCmd::SetTitle(title) => {
                    let wide = to_wide_null(&title.text);
                    let _ = unsafe { SetWindowTextW(hwnd, PCWSTR(wide.as_ptr())) };
                }
                ShellCmd::SetUnsavedWork(_) => {}
                ShellCmd::SetCursor(decision) => {
                    let mut state = cell.borrow_mut();
                    state.desired_cursor = decision;
                    if state.pointer_in_client {
                        state.apply_cursor();
                    }
                }
                ShellCmd::OpenPopup(spec) => {
                    cell.borrow_mut().open_popup(spec);
                }
                ShellCmd::ClosePopup { slot, generation } => {
                    cell.borrow_mut().close_popup_if_generation(slot, Some(generation), false);
                }
                ShellCmd::SetImeState(ime) => {
                    let cancel_hwnd = {
                        let mut state = cell.borrow_mut();
                        let sync = state.ime.set_state(ime);
                        state.apply_ime_state(sync.reset)
                    };
                    if let Some(hwnd) = cancel_hwnd {
                        cancel_ime_composition(hwnd);
                    }
                }
                ShellCmd::RequestClose => {
                    let mut state = cell.borrow_mut();
                    let ShellState { content, shared, .. } = &mut *state;
                    content.request_close(shared);
                }
                ShellCmd::BackUnhandled
                | ShellCmd::SetBackNavigable(_)
                | ShellCmd::SetSystemGestureExclusions(_)
                | ShellCmd::SetSystemBars(_) => {}
                ShellCmd::CloseWindow => {
                    let _ = unsafe { DestroyWindow(hwnd) };
                }
            }
        }
    }

    fn pen_device_for(&mut self, handle: HANDLE, pointer_id: u32) -> PenDevice {
        let os_key = self.pen_keys.entry(pointer_id).or_insert_with(|| crate::pen_id::pointer_pen_id_key(pointer_id)).clone();
        let id = self.pen_devices.len() as u64 + 1;
        self.pen_devices
            .entry((handle.0 as usize, os_key.clone()))
            .or_insert_with(|| {
                let mut info = POINTER_DEVICE_INFO::default();
                let external = unsafe { GetPointerDevice(handle, &mut info) }.is_ok()
                    && info.pointerDeviceType == POINTER_DEVICE_TYPE_EXTERNAL_PEN;
                (Arc::new(content_input::InputDevice {
                    identity: content_input::DeviceIdentity { name: "Windows Pen".into(), os_key, ..Default::default() },
                    ..content_input::InputDevice::pen(
                        id,
                        content_input::Axes(content_input::Axes::PRESSURE.0 | content_input::Axes::TILT.0 | content_input::Axes::TWIST.0),
                        content_input::DeviceFeatures(content_input::DeviceFeatures::HISTORY.0 | content_input::DeviceFeatures::HOVER.0),
                        2,
                    )
                }), if external { content_input::SampleFlags::INDIRECT_POINTER } else { content_input::SampleFlags::NONE })
            })
            .clone()
    }

    fn handle_pointer_message(&mut self, msg: u32, wparam: WPARAM) -> PointerOutcome {
        let pointer_id = pointer_id_from_wparam(wparam);
        if self.contact_move.is_some_and(|drag| drag.pointer_id == pointer_id) {
            let mut info = POINTER_INFO::default();
            let _ = unsafe { GetPointerInfo(pointer_id, &mut info) };
            return self.follow_contact_move(msg, &info);
        }
        let mut kind = windows::Win32::UI::WindowsAndMessaging::POINTER_INPUT_TYPE::default();
        if unsafe { GetPointerType(pointer_id, &mut kind) }.is_err() {
            return PointerOutcome::Unhandled;
        }
        match kind {
            PT_PEN => {
                self.handle_pen_pointer(msg, pointer_id);
                PointerOutcome::Handled
            }
            PT_TOUCH => {
                self.contact_cursor_input(msg, None);
                self.handle_touch_pointer(msg, pointer_id);
                PointerOutcome::Handled
            }
            _ => PointerOutcome::Unhandled,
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
        let modifiers = self.cached_modifiers;
        let (device, device_flags) = self.pen_device_for(base.sourceDevice, pointer_id);
        let device_id = device.id;
        self.contact_cursor_input(msg, Some(ctk::CursorDevice::Pen(device_id)));
        let scale = self.scale.max(0.5) as f32;
        struct PendingPenRun {
            in_contact: bool,
            tool: content_input::ToolKind,
            button: content_input::PressButton,
            flags: content_input::SampleFlags,
            press_grant: Option<PressGrant>,
            received_ns: u64,
            samples: [content_input::Sample; content_input::SampleRun::CAPACITY],
            len: usize,
        }
        let mut pending: Option<PendingPenRun> = None;
        let mut leave = None;

        for (idx, pen) in entries.iter().rev().enumerate() {
            let is_last = idx + 1 == entries.len();
            let pos_phys = self.screen_to_client_phys(pen.pointerInfo.ptPixelLocation);
            let pos_logical = self.client_point_logical(pos_phys);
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
                PenPhase::Cancel
            } else if is_last && msg == WM_POINTERLEAVE {
                if !was_down {
                    leave = Some(ts);
                    continue;
                }
                self.pen_down_ids.remove(&pointer_id);
                PenPhase::Cancel
            } else if is_last && msg == WM_POINTERUP {
                self.pen_down_ids.remove(&pointer_id);
                PenPhase::Up
            } else if msg == WM_POINTERDOWN && !was_down && in_contact {
                self.pen_down_ids.insert(pointer_id, true);
                PenPhase::Down
            } else if in_contact {
                if was_down {
                    PenPhase::Move
                } else {
                    self.pen_down_ids.insert(pointer_id, true);
                    PenPhase::Down
                }
            } else if was_down {
                self.pen_down_ids.remove(&pointer_id);
                PenPhase::Up
            } else {
                PenPhase::Hover
            };

            let press_grant = if phase == PenPhase::Down
                && self.router.hits_ui(pos_logical, ctk_scene::HitPointerKind::Pen)
            {
                self.clear_pointer_grant(pointer_id);
                let (press_gen, grant) = self.issue_win32_grant(u64::from(pointer_id));
                self.pointer_grant_gens.insert(pointer_id, press_gen);
                Some(grant)
            } else {
                if matches!(phase, PenPhase::Up | PenPhase::Cancel)
                    && !self.pointer_grant_gens.is_empty()
                {
                    self.clear_pointer_grant(pointer_id);
                }
                None
            };
            let has_pressure = (pen.penMask & PEN_MASK_PRESSURE) != 0;
            let has_tilt = (pen.penMask & (PEN_MASK_TILT_X | PEN_MASK_TILT_Y)) != 0;
            let has_rotation = (pen.penMask & PEN_MASK_ROTATION) != 0;
            let sample = content_input::Sample {
                position: pos_phys,
                pressure: if matches!(phase, PenPhase::Down | PenPhase::Move) {
                    normalize_pen_pressure(pen.pressure, has_pressure)
                } else {
                    0.0
                },
                tilt: if has_tilt { [tilt_deg_to_rad(pen.tiltX), tilt_deg_to_rad(pen.tiltY)] } else { [0.0, 0.0] },
                twist: if has_rotation { rotation_deg_to_rad(pen.rotation) } else { 0.0 },
                distance: 0.0,
                time_ns: ts,
                phase,
                estimate: None,
            };
            let contact_active = phase != PenPhase::Hover;
            let is_eraser = (pen.penFlags & (PEN_FLAG_ERASER | PEN_FLAG_INVERTED)) != 0;
            let flags = content_input::SampleFlags(
                device_flags.0
                    | if has_tilt { content_input::SampleFlags::MEASURED_TILT.0 } else { 0 }
                    | if has_rotation { content_input::SampleFlags::BARREL_TWIST.0 } else { 0 },
            );
            let tool = if is_eraser { content_input::ToolKind::Eraser } else { content_input::ToolKind::Pen };
            let button = content_input::PressButton::pen_side(content_input::PressButton::Primary, (pen.penFlags & PEN_FLAG_BARREL) != 0, false, false);
            let joins = pending.as_mut().filter(|run| {
                run.in_contact == contact_active
                    && run.tool == tool
                    && run.button == button
                    && run.flags == flags
                    && phase != PenPhase::Down
                    && run.len < content_input::SampleRun::CAPACITY
                    && !matches!(run.samples[run.len - 1].phase, PenPhase::Up | PenPhase::Cancel)
            });
            if let Some(run) = joins {
                run.samples[run.len] = sample;
                run.len += 1;
                continue;
            }
            if let Some(run) = pending.take() {
                let meta = content_input::BatchMeta::new(Arc::clone(&device), device_id, run.tool, run.flags, run.received_ns).with_button(run.button);
                let mut batches = Vec::new();
                self.pen_normalizer.normalize_real_into(meta, &run.samples[..run.len], |batch| batches.push(batch));
                let mut grant = run.press_grant;
                for batch in batches {
                    self.route_input(RouterInput::Contact(ContactInput { batch, scale, modifiers, press_grant: grant.take() }));
                }
            }
            pending = Some(PendingPenRun {
                in_contact: contact_active,
                tool,
                button,
                flags,
                press_grant,
                received_ns: qpc_now_ns(),
                samples: [sample; content_input::SampleRun::CAPACITY],
                len: 1,
            });
        }
        if let Some(run) = pending {
            let meta = content_input::BatchMeta::new(Arc::clone(&device), device_id, run.tool, run.flags, run.received_ns).with_button(run.button);
            let mut batches = Vec::new();
            self.pen_normalizer.normalize_real_into(meta, &run.samples[..run.len], |batch| batches.push(batch));
            let mut grant = run.press_grant;
            for batch in batches {
                self.route_input(RouterInput::Contact(ContactInput { batch, scale, modifiers, press_grant: grant.take() }));
            }
        }
        if let Some(time_ns) = leave {
            self.route_input(RouterInput::ContactLeave { contact: device_id, time_ns });
        }
        if msg == WM_POINTERLEAVE {
            self.pen_keys.remove(&pointer_id);
            self.leave_mouse_at_pen(&base);
        }
    }

    fn leave_mouse_at_pen(&mut self, pen: &POINTER_INFO) {
        if self.mouse_buttons_down > 0 || (pen.pointerFlags & POINTER_FLAG_INRANGE).0 != 0 { return; }
        let at = pen.ptPixelLocation;
        self.mouse_left_at = unsafe { SetCursorPos(at.x, at.y) }.is_ok().then_some(at);
    }

    fn handle_touch_pointer(&mut self, msg: u32, pointer_id: u32) {
        let (mut frames, mut pointers) = (0, 0);
        if unsafe { GetPointerFrameTouchInfoHistory(pointer_id, &mut frames, &mut pointers, None) }.is_err() || frames * pointers == 0 {
            return;
        }
        let mut touches = vec![POINTER_TOUCH_INFO::default(); (frames * pointers) as usize];
        if unsafe { GetPointerFrameTouchInfoHistory(pointer_id, &mut frames, &mut pointers, Some(touches.as_mut_ptr())) }.is_err() {
            return;
        }
        let infos: Vec<POINTER_INFO> = touches.iter().map(|touch| touch.pointerInfo).collect();
        self.route_touch_frames(msg, pointer_id, pointers as usize, &infos);
    }

    fn route_touch_frames(&mut self, msg: u32, pointer_id: u32, pointers: usize, newest_first: &[POINTER_INFO]) {
        let Some(own) = newest_first.iter().find(|info| info.pointerId == pointer_id) else { return };
        let framed = matches!(msg, WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP);
        if framed && self.routed_touch_frame == Some(own.frameId) {
            return;
        }
        if framed {
            self.routed_touch_frame = Some(own.frameId);
        }
        let frames = if framed { newest_first } else { &newest_first[..pointers] };
        for infos in frames.chunks(pointers).rev() {
            self.route_touch_frame(msg, pointer_id, framed, infos);
        }
    }

    fn route_touch_frame(&mut self, msg: u32, pointer_id: u32, framed: bool, infos: &[POINTER_INFO]) {
        let moving = self.contact_move.map(|drag| drag.pointer_id);
        let contacts = infos.iter()
            .filter(|info| (framed || info.pointerId == pointer_id) && moving != Some(info.pointerId))
            .filter_map(|info| {
                let phase = if info.pointerId == pointer_id { message_touch_phase(msg, info.pointerFlags) } else { frame_touch_phase(info.pointerFlags) }?;
                Some(self.touch_input(phase, info))
            })
            .collect();
        if let Some(frame) = RouterInput::touch_frame(self.scale.max(0.5) as f32, contacts) {
            self.route_input(frame);
        }
    }

    fn touch_input(&mut self, phase: PointerPhase, info: &POINTER_INFO) -> TouchInput {
        let pointer_id = info.pointerId;
        let pos_logical = self.client_point_logical(self.screen_to_client_phys(info.ptPixelLocation));
        let time = pointer_timestamp(info);
        let press_grant = if phase == PointerPhase::Down {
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
        TouchInput { slot: pointer_id as i32, phase, position_logical: Some(pos_logical), press_grant, time }
    }

    fn handle_mouse_move(&mut self, lparam: LPARAM, nonclient: bool) {
        if let Some(left_at) = self.mouse_left_at {
            let mut mouse = POINT::default();
            if unsafe { GetCursorPos(&mut mouse) }.is_ok() && mouse == left_at { return; }
            self.mouse_left_at = None;
        }
        let tracking = if nonclient { &mut self.tracking_maximize_leave } else { &mut self.tracking_mouse_leave };
        if !*tracking {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: if nonclient { TME_LEAVE | TME_NONCLIENT } else { TME_LEAVE },
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            *tracking = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
        let time = self.mouse_message_time();
        self.mouse_client_input();
        if self.mouse_buttons_down > 0 {
            self.follow_mouse_trail(lparam, time);
        }
        self.route_mouse_move(self.client_point_logical([signed_lo_word(lparam) as f32, signed_hi_word(lparam) as f32]), time);
    }

    fn mouse_message_time(&self) -> InputTimestamp {
        let now_ns = qpc_now_ns();
        let made_ns = latest_made_ns(input_time_ns(unsafe { GetMessageTime() } as u32, now_ns), now_ns);
        InputTimestamp::new(made_ns.max(self.mouse_trail.map_or(0, |(_, routed_ns)| routed_ns)), now_ns)
    }

    fn route_mouse_move(&mut self, position_logical: [f32; 2], time: InputTimestamp) {
        self.route_input(RouterInput::PointerMove {
            buttons: None,
            position_logical,
            scale: self.scale.max(0.5) as f32,
            modifiers: self.cached_modifiers,
            time,
        });
    }

    fn follow_mouse_trail(&mut self, lparam: LPARAM, time: InputTimestamp) {
        let mut at = POINT { x: signed_lo_word(lparam), y: signed_hi_word(lparam) };
        let _ = unsafe { ClientToScreen(self.hwnd, &mut at) };
        let at = MOUSEMOVEPOINT { x: at.x & 0xFFFF, y: at.y & 0xFFFF, ..Default::default() };
        let mut history = [MOUSEMOVEPOINT::default(); 64];
        let count = unsafe { GetMouseMovePointsEx(size_of::<MOUSEMOVEPOINT>() as u32, &at, &mut history, GMMP_USE_DISPLAY_POINTS) };
        let trail: Vec<TrailPoint> = history[..count.max(0) as usize].iter().map(|point| TrailPoint::from_history(point.x, point.y, point.time)).collect();
        let Some(newest) = trail.first() else { return };
        let Some((routed, routed_ns)) = self.mouse_trail.replace((*newest, time.event_ns)) else { return };
        if self.mouse_buttons_down == 0 { return; }
        let skipped = skipped_points(routed, &trail);
        let Some(first) = skipped.first() else { return };
        let first_tick_ns = input_time_ns(first.time_ms, time.receipt_ns);
        for (point, event_ns) in skipped.iter().zip(times_between(routed_ns, first_tick_ns, time.event_ns, skipped.len())) {
            let [x, y] = point.screen;
            let position = self.client_point_logical(self.screen_to_client_phys(POINT { x, y }));
            self.route_mouse_move(position, InputTimestamp { event_ns, ..time });
        }
    }

    fn mouse_capture_lost(&mut self) {
        if std::mem::take(&mut self.mouse_buttons_down) > 0 {
            let scale = self.scale.max(0.5) as f32;
            self.route_input(RouterInput::PointerCancel { scale, time: InputTimestamp::same(qpc_now_ns()) });
        }
    }

    fn handle_mouse_button(&mut self, button: MouseButton, pressed: bool, lparam: LPARAM) {
        self.mouse_client_input();
        let pos_logical = self.client_point_logical([signed_lo_word(lparam) as f32, signed_hi_word(lparam) as f32]);
        let time = self.mouse_message_time();
        let scale = self.scale.max(0.5) as f32;
        let modifiers = self.refresh_modifiers();
        self.mouse_left_at = None;
        self.follow_mouse_trail(lparam, time);
        let mut press_grant = None;
        if pressed {
            if self.mouse_buttons_down == 0 {
                unsafe { SetCapture(self.hwnd) };
            }
            self.mouse_buttons_down = self.mouse_buttons_down.saturating_add(1);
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
        self.route_mouse_move(pos_logical, time);
        if pressed && button == MouseButton::Secondary {
            self.sync_content_sink();
            let sink = self.content.sink();
            let handled = self.router.try_secondary_click(
                PointerSource::Mouse { button: MouseButton::Secondary },
                Some(pos_logical),
                modifiers,
                time.event_ns,
                |act| ctk_runtime::router::dispatch_content_action(sink, act),
            );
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
            time,
        });
    }

    fn handle_mouse_wheel(&mut self, horizontal: bool, wparam: WPARAM, lparam: LPARAM) {
        let pt = POINT {
            x: signed_lo_word(lparam),
            y: signed_hi_word(lparam),
        };
        let pos_logical = self.client_point_logical(self.screen_to_client_phys(pt));
        let value120 = i32::from(((wparam.0 >> 16) as u16) as i16);
        let mut source = INPUT_MESSAGE_SOURCE::default();
        let touchpad = unsafe { GetCurrentInputMessageSource(&mut source) }.is_ok() && source.deviceType == IMDT_TOUCHPAD;
        let motion = ScrollMotion {
            source: if touchpad { ScrollSource::Touchpad } else { ScrollSource::Wheel },
            delta: ScrollDelta::Value120(if horizontal { [value120, 0] } else { [0, -value120] }),
            phase: ScrollPhase::Unknown,
            host_momentum: true,
        };
        let modifiers = self.refresh_modifiers();
        self.route_input(RouterInput::Scroll {
            position_logical: Some(pos_logical), scale: self.scale.max(0.5) as f32,
            motion,
            modifiers,
            time_ns: qpc_now_ns(),
        });
    }

    fn handle_key(&mut self, wparam: WPARAM, lparam: LPARAM, pressed: bool) {
        let vk = (wparam.0 & 0xFFFF) as u16;
        let scan_code = ((lparam.0 >> 16) & 0x1FF) as u32;
        let extended = ((lparam.0 >> 24) & 1) != 0;
        if pressed && ime_owns(vk) {
            self.composing_keys.own(scan_code);
            return;
        }
        if !pressed && !self.composing_keys.release_reaches_app(scan_code) {
            return;
        }
        let modifiers = self.refresh_modifiers();
        let key = if crate::keys::modifier_vk(vk) {
            ctk::KeyEvent::Modifiers(modifiers)
        } else if pressed {
            let key = make_key_press(vk, extended, modifiers, translated_text(&self.translated_chars()));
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

fn dispatch_until_destroyed(hwnd: HWND) {
    let mut msg = MSG::default();
    while unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        match unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 {
            -1 => return,
            0 => {
                unsafe { PostQuitMessage(msg.wParam.0 as i32) };
                return;
            }
            _ => {
                let _ = unsafe { TranslateMessage(&msg) };
                unsafe { DispatchMessageW(&msg) };
            }
        }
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
        let insets = resize_frame_insets(unsafe { GetDpiForWindow(hwnd) }.max(96));
        params.rgrc[0].left += insets.side;
        params.rgrc[0].right -= insets.side;
        params.rgrc[0].bottom -= insets.bottom;
        return LRESULT(0);
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<ShellState>;
    if msg == WM_NCHITTEST {
        if fullscreen_style(window_style(hwnd)) { return LRESULT(HTCLIENT as isize); }
        let default = unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        if default.0 as u32 != HTCLIENT { return default; }
        let point = POINT { x: signed_lo_word(lparam), y: signed_hi_word(lparam) };
        let mut rect = RECT::default();
        if !unsafe { IsZoomed(hwnd) }.as_bool() && unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
            let top_frame = resize_frame_insets(unsafe { GetDpiForWindow(hwnd) }.max(96)).bottom;
            if point.y >= rect.top && point.y < rect.top + top_frame {
                return LRESULT(HTTOP as isize);
            }
        }
        let part = unsafe { ptr.as_ref() }.and_then(|cell| cell.try_borrow().ok()).and_then(|state| state.window_part_at(point));
        return LRESULT(match part {
            Some(WindowPart::Caption) => HTCAPTION,
            Some(WindowPart::Maximize) => HTMAXBUTTON,
            None => HTCLIENT,
        } as isize);
    }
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
            ShellState::drain_commands(cell, hwnd);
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
            if unsafe { IsIconic(hwnd) }.as_bool() {
                let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
            }
            let _ = unsafe { SetForegroundWindow(hwnd) };
            if !paths.is_empty() {
                cb(paths);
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
        WM_MOVE | WM_DISPLAYCHANGE => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                let current = state.shared.shell.layout.load();
                let (display_id, rotation) = display_info(hwnd);
                let display_changed = display_id != 0 && current.display_id != display_id;
                let rotation_changed = rotation.is_some_and(|r| current.rotation != Some(r));
                if current.screen != screen_metrics(hwnd) || display_changed || rotation_changed {
                    state.publish_layout(qpc_now_ns());
                }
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
                state.report_modifiers();
            }
            return LRESULT(0);
        }
        WM_EXITMENULOOP => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.report_modifiers();
            }
            return LRESULT(0);
        }
        WM_SIZE => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                let minimized = wparam.0 == windows::Win32::UI::WindowsAndMessaging::SIZE_MINIMIZED as usize;
                let lifecycle = if minimized { Lifecycle::Hidden } else { Lifecycle::Active };
                let scale = state.scale.max(0.5) as f32;
                state.route_input(RouterInput::Lifecycle { state: lifecycle, scale, time: InputTimestamp::same(qpc_now_ns()) });
                if !minimized {
                    state.publish_layout(qpc_now_ns());
                }
            }
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            let dpi = (wparam.0 & 0xffff).max(96) as u32;
            let scale = f64::from(dpi) / 96.0;
            let (serial, events) = {
                let mut state = cell.borrow_mut();
                state.scale = scale;
                state.cursors.reload_for_dpi(dpi);
                if state.pointer_in_client { state.apply_cursor(); }
                (state.configure_serial, state.a11y.update_scale(scale))
            };
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            let _ = unsafe { SetWindowPos(hwnd, None, suggested.left, suggested.top,
                suggested.right - suggested.left, suggested.bottom - suggested.top, SWP_NOZORDER | SWP_NOACTIVATE) };
            {
                let mut state = cell.borrow_mut();
                if serial == state.configure_serial { state.publish_layout(qpc_now_ns()); }
                if state.ime.enabled() { state.apply_ime_state(false); }
            }
            for batch in events { batch.raise(); }
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == ROUTER_TICK_TIMER_ID => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.router_deadline_ns = None;
                let _ = unsafe { KillTimer(Some(hwnd), ROUTER_TICK_TIMER_ID) };
                state.route_input(RouterInput::Tick { time_ns: qpc_now_ns() });
            }
            return LRESULT(0);
        }
        WM_SETFOCUS => {
            let events = {
                if let Ok(mut state) = cell.try_borrow_mut() {
                    let scale = state.scale.max(0.5) as f32;
                    state.route_input(RouterInput::WindowFocus { focused: true, scale, time: InputTimestamp::same(qpc_now_ns()) });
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
                    let scale = state.scale.max(0.5) as f32;
                    state.route_input(RouterInput::WindowFocus { focused: false, scale, time: InputTimestamp::same(qpc_now_ns()) });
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
        WM_SETTINGCHANGE => {
            if let Ok(state) = cell.try_borrow() { state.services.system_settings_changed(); }
        }
        WM_SYSCOMMAND => {
            if (wparam.0 & 0xFFF0) == SC_KEYMENU as usize && lparam.0 == 0 {
                return LRESULT(0);
            }
            if (wparam.0 & 0xFFF0) == SC_KEYMENU as usize && lparam.0 == ' ' as isize {
                let anchor = cell.try_borrow().ok().map(|state| state.window_menu_anchor());
                if let Some(anchor) = anchor { show_window_menu(hwnd, anchor); }
                return LRESULT(0);
            }
            if (wparam.0 & 0xFFF0) == SC_RESTORE as usize && unsafe { IsZoomed(hwnd) }.as_bool() {
                restore_within_work_area(hwnd);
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
                    let scale = state.scale.max(0.5) as f32;
                    state.route_input(RouterInput::WindowFocus { focused: active, scale, time: InputTimestamp::same(qpc_now_ns()) });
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
            let outcome = cell.try_borrow_mut().map_or(PointerOutcome::Unhandled, |mut state| state.handle_pointer_message(msg, wparam));
            if apply_pointer_outcome(cell, hwnd, outcome) {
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
                state.applied_cursor = None;
            }
        }
        WM_MOUSEMOVE => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.handle_mouse_move(lparam, false);
            }
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            if lparam.0 != hwnd.0 as isize && let Ok(mut state) = cell.try_borrow_mut() {
                state.mouse_capture_lost();
            }
            return LRESULT(0);
        }
        WM_NCRBUTTONUP if wparam.0 == HTCAPTION as usize => {
            show_window_menu(hwnd, POINT { x: signed_lo_word(lparam), y: signed_hi_word(lparam) });
            return LRESULT(0);
        }
        WM_NCMOUSEMOVE | WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK | WM_NCLBUTTONUP if wparam.0 == HTMAXBUTTON as usize => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                let [x, y] = state.screen_to_client_phys(POINT { x: signed_lo_word(lparam), y: signed_hi_word(lparam) });
                let client = LPARAM(((x as i32 & 0xffff) | ((y as i32 & 0xffff) << 16)) as isize);
                match msg {
                    WM_NCMOUSEMOVE => state.handle_mouse_move(client, true),
                    WM_NCLBUTTONUP => state.handle_mouse_button(MouseButton::Primary, false, client),
                    _ => state.handle_mouse_button(MouseButton::Primary, true, client),
                }
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE | WM_NCMOUSELEAVE => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                if msg == WM_NCMOUSELEAVE {
                    state.tracking_maximize_leave = false;
                } else {
                    state.tracking_mouse_leave = false;
                }
                if state.tracking_maximize_leave || state.tracking_mouse_leave {
                    return LRESULT(0);
                }
                state.pointer_in_client = false;
                state.applied_cursor = None;
                let scale = state.scale.max(0.5) as f32;
                state.route_input(RouterInput::PointerLeave {
                    scale,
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
        WM_IME_SETCONTEXT => {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, LPARAM(lparam.0 & !ISC_SHOWUICOMPOSITIONWINDOW)) };
        }
        WM_IME_STARTCOMPOSITION => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.ime_composition.start();
                state.apply_ime_state(false);
            }
            return LRESULT(0);
        }
        WM_IME_COMPOSITION => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                let message = state.composition_message(lparam.0 as u32);
                let edits = state.ime_composition.composition(&message);
                state.route_ime(edits);
            }
            return LRESULT(0);
        }
        WM_IME_ENDCOMPOSITION => {
            if let Ok(mut state) = cell.try_borrow_mut() {
                let edits = state.ime_composition.end();
                state.route_ime(edits);
            }
            return LRESULT(0);
        }
        WM_SYSKEYDOWN | WM_SYSKEYUP if crate::keys::system_window_key((wparam.0 & 0xFFFF) as u16) => {}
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
            ShellState::request_close(cell, hwnd, CloseKind::Request);
            return LRESULT(0);
        }
        WM_ENDSESSION if wparam.0 != 0 => {
            ShellState::request_close(cell, hwnd, CloseKind::Shutdown);
            dispatch_until_destroyed(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            if let Ok(state) = cell.try_borrow() {
                state.hwnd_atomic.store(0, Ordering::Release);
                state.shared.telemetry.closed.close();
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
    on_open_file: Option<OpenFileHandler>,
    a11y_hub: Arc<Win32A11yHub>,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
) -> Result<SpawnedShell<Win32EmbeddedSurface>, String> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<ShellReady<Win32EmbeddedSurface>, String>>();
    let (content, content_bind_tx) = ContentSinkSlot::new();
    let (cmd_tx, cmd_rx) = mpsc::channel::<ShellCmd>();
    let hwnd_atomic = Arc::new(AtomicUsize::new(0));
    let hwnd_for_shell = Arc::clone(&hwnd_atomic);

    let thread = std::thread::Builder::new()
        .name("ctk-win32-shell".into())
        .spawn(move || {
            let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
            let com_ok = unsafe { OleInitialize(None) }.is_ok();

            let mut start_maximized = false;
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
                let client_px = config.initial_size.map(|logical| (f64::from(logical) * scale).round() as i32);
                let margins = MARGINS {
                    cxLeftWidth: 0,
                    cxRightWidth: 0,
                    cyTopHeight: 1,
                    cyBottomHeight: 0,
                };
                let _ = unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) };
                let dwm_rounds = unsafe {
                    DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, std::ptr::from_ref(&DWMWCP_ROUND).cast(), size_of_val(&DWMWCP_ROUND) as u32)
                }.is_ok();
                start_maximized = place_default_window(hwnd, client_px);

                let dcomp = Arc::new(Mutex::new(DCompTree::new(hwnd)?));
                let content_visual = dcomp.lock().unwrap().visual_raw(VisualRole::Content);
                let dcomp_for_commit = Arc::clone(&dcomp);
                let commit_dcomp: Arc<dyn Fn() -> Result<(), String> + Send + Sync> =
                    Arc::new(move || dcomp_for_commit.lock().unwrap().commit());
                let dcomp_for_clip = Arc::clone(&dcomp);
                let set_content_clip: Arc<dyn Fn([u32; 2]) -> Result<(), String> + Send + Sync> =
                    Arc::new(move |physical| {
                        let mut tree = dcomp_for_clip.lock().unwrap();
                        tree.set_clip(
                            VisualRole::Content,
                            physical[0].max(1) as f32,
                            physical[1].max(1) as f32,
                        )?;
                        tree.commit_if_dirty()
                    });

                let screen = screen_metrics(hwnd);
                if let Some((vblank_ns, period_ns)) = query_dwm_timing() {
                    shared.compositor.ui_clock.observe(vblank_ns, period_ns);
                }

                let mut a11y = Win32ShellA11y::new(hwnd, scale, a11y_hub);
                a11y.ensure_placeholder_root(&config.title);

                let (vblank, vblank_thread) = VBlankPacer::start(Arc::clone(&shared), comp_tx.clone());
                let compositor = Box::new(Win32CompositorPlatform {
                    dcomp: Arc::clone(&dcomp),
                    vblank,
                    vblank_thread: Some(vblank_thread),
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
                    screen,
                };

                let router = InputRouter::new(Arc::clone(&shared), comp_tx.clone(), ui_tx.clone());
                let cursors = Win32CursorCache::new(cursor, dpi.round() as u32);
                let state = Rc::new(RefCell::new(ShellState {
                    hwnd,
                    hwnd_atomic: Arc::clone(&hwnd_for_shell),
                    min_size: config.min_size,
                    scale,
                    last_display_rotation: {
                        let (display_id, rotation) = display_info(hwnd);
                        (display_id != 0).then_some(display_id).zip(rotation)
                    },
                    conventions: dwm_window_conventions(dwm_rounds),
                    fullscreen_restore: None,
                    resizing: false,
                    tracking_mouse_leave: false,
                    tracking_maximize_leave: false,
                    pointer_in_client: false,
                    mouse_buttons_down: 0,
                    mouse_left_at: None,
                    mouse_trail: None,
                    configure_serial: 0,
                    cursors,
                    desired_cursor: ctk::CursorDecision::uniform(CursorIcon::Default),
                    cursor_device: ctk::CursorDevice::Pointer,
                    applied_cursor: None,
                    cached_modifiers: KeyModifiers::default(),
                    ime: ImeComposer::default(),
                    ime_composition: CompositionState::default(),
                    composing_keys: ComposedKeys::default(),
                    ime_enabled_applied: None,
                    shared,
                    comp_tx,
                    ui_tx,
                    router,
                    content,
                    cmd_rx,
                    dcomp,
                    a11y,
                    open_paths: instance
                        .as_ref()
                        .zip(on_open_file)
                        .map(|(i, cb)| (i.open_paths_tag, cb)),
                    tooltip_popup: None,
                    pen_devices: HashMap::new(),
                    pen_keys: HashMap::new(),
                    pen_down_ids: HashMap::new(),
                    pen_normalizer: content_input::ContactNormalizer::new(),
                    next_press_gen: 0,
                    active_win32_grants: HashMap::new(),
                    mouse_primary_grant_gen: None,
                    pointer_grant_gens: HashMap::new(),
                    contact_move: None,
                    routed_touch_frame: None,
                    router_deadline_ns: None,
                    services: Arc::new(crate::services::Win32Services::new(Arc::clone(&hwnd_for_shell))),
                }));

                unsafe {
                    SetWindowLongPtrW(
                        hwnd,
                        GWLP_USERDATA,
                        Rc::as_ptr(&state) as isize,
                    );
                }

                let _ = unsafe { RegisterDragDrop(hwnd, &IDropTarget::from(drop_target::DropTarget::new(hwnd))) };
                let ready = ShellReady {
                    embedded,
                    compositor,
                    shell: shell_handle,
                    services: state.borrow().services.clone(),
                    initial_scale: scale,
                    form_factor: ctk_runtime::platform::FormFactor::Desktop,
                };
                Ok((state, ready))
            })();

            let state = match init {
                Ok((state, ready)) => {
                    let hwnd = state.borrow().hwnd;
                    let _ = unsafe { ShowWindow(hwnd, if start_maximized { SW_MAXIMIZE } else { SW_SHOW }) };
                    state.borrow_mut().publish_layout(qpc_now_ns());
                    if ready_tx.send(Ok(ready)).is_err() {
                        let _ = unsafe { DestroyWindow(hwnd) };
                        if com_ok {
                            unsafe { OleUninitialize() };
                        }
                        return;
                    }
                    state
                }
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                    if com_ok {
                        unsafe { OleUninitialize() };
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
                let _ = RevokeDragDrop(hwnd);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            drop(state);
            if com_ok {
                unsafe { OleUninitialize() };
            }
        })
        .map_err(|e| format!("spawn ctk-win32-shell failed: {e}"))?;

    let ready = ready_rx
        .recv()
        .map_err(|_| "ctk-win32-shell exited before initialization".to_string())??;
    Ok((ready, content_bind_tx, Box::new(thread)))
}

fn cancel_ime_composition(hwnd: HWND) {
    let himc = unsafe { ImmGetContext(hwnd.0) };
    if !himc.is_null() {
        unsafe {
            ImmNotifyIME(himc, crate::ime::NI_COMPOSITIONSTR, crate::ime::CPS_CANCEL, 0);
            ImmReleaseContext(hwnd.0, himc);
        }
    }
}

mod drop_target;
#[cfg(test)]
mod native_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_platform_cursor_uses_its_windows_handle() {
        use CursorIcon::*;
        let load = |id| unsafe { LoadCursorW(None, id) }.unwrap();
        let mut bank = Win32CursorCache::new(load(IDC_ARROW), 96);
        for (icon, native) in [(Default, IDC_ARROW), (Pointer, IDC_HAND), (Grab, IDC_HAND), (Text, IDC_IBEAM),
            (Crosshair, IDC_CROSS), (Grabbing, IDC_SIZEALL), (Move, IDC_SIZEALL),
            (ColResize, IDC_SIZEWE), (EwResize, IDC_SIZEWE), (EResize, IDC_SIZEWE), (WResize, IDC_SIZEWE),
            (RowResize, IDC_SIZENS), (NsResize, IDC_SIZENS), (NResize, IDC_SIZENS), (SResize, IDC_SIZENS),
            (NwseResize, IDC_SIZENWSE), (NwResize, IDC_SIZENWSE), (SeResize, IDC_SIZENWSE),
            (NeswResize, IDC_SIZENESW), (NeResize, IDC_SIZENESW), (SwResize, IDC_SIZENESW), (NotAllowed, IDC_NO), (Progress, IDC_APPSTARTING)] {
            assert_eq!(bank.handle(icon), Some(load(native)), "{icon:?}");
        }
        assert_eq!(bank.handle(Hidden), None);
        for (icon, handle) in [(ZoomIn, bank.zoom_in), (ZoomOut, bank.zoom_out)] {
            assert!(handle.is_some());
            assert_eq!(bank.handle(icon), handle);
        }
        bank.destroy_custom();
        assert_eq!(bank.handle(ZoomIn), Some(load(IDC_CROSS)));
        assert_eq!(bank.handle(ZoomOut), Some(load(IDC_CROSS)));
    }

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

        let fractional = ime_cursor_rect_physical(Rect::new(900.0, 700.0, 8.0, 16.0), 1.5, [1025, 769]);
        assert_eq!((fractional.left, fractional.top, fractional.right, fractional.bottom), (1024, 768, 1025, 769));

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
