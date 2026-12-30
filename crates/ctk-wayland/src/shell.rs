use crate::a11y::AccessibilityBridge;
use crate::clock::WaylandEventClock;
use crate::launch::{Activate, Launches};
use ctk_runtime::ime::{ImeComposer, KeyboardRequest};
use ctk_runtime::linux::{monotonic_ns, thread_cpu_ms};
use crate::tablet::{TabletRegistry, TabletSurface};
use calloop::channel::Event as ChannelEvent;
use calloop::{EventLoop, LoopHandle, LoopSignal};
use calloop_wayland_source::WaylandSource;
use ctk::{
    ImeEvent, KeyModifiers, KeyPress, MouseButton, PointerPhase, PointerSource,
    NativeSerial, PressAuthority, PressGrant, TiledEdges, WindowCapabilities,
};
use ctk_scene::CursorIcon;
use ctk_runtime::lifecycle::Lifecycle;
use ctk_runtime::platform::{
    AccessibilityFactory, CompositorPlatform, LoopHost, PopupAck, RuntimePlatform,
    ShellHandle, ShellLaunchConfig, ShellReady, SpawnedShell,
};
use ctk_runtime::router::{
    CloseKind, ContactInput, ContentEventSink, InputRouter, InputTimestamp, PenPhase, RoutedContentEvent, RouterAction,
    RouterInput, ScrollDelta, ScrollMotion, ScrollPhase, ScrollSource, TouchInput, dispatch_content_action,
};
use ctk_runtime::state::{
    CompMsg, CompSender, GesturePhase, PopupFrameSample, PopupOpenSpec, PopupSlot,
    RuntimeCore, ShellCmd, ShellLayout, ShellUiMsg, ShellUiSender,
};
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use std::collections::HashMap;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd};
use std::ptr::NonNull;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use wayland_client::backend::{ObjectId, WaylandError};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_data_device_manager::WlDataDeviceManager;
use wayland_protocols::wp::primary_selection::zv1::client::zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1;
use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use crate::frame_shadow::{FrameShadow, FrameSliceTag};
use wayland_client::protocol::wl_surface::{self, WlSurface};
use wayland_client::protocol::wl_touch::{self, WlTouch};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    Shape as CursorShape, WpCursorShapeDeviceV1,
};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::{
    WpCursorShapeManagerV1,
};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::{
    WpFractionalScaleManagerV1,
};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gesture_pinch_v1::{
    self, ZwpPointerGesturePinchV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gestures_v1::ZwpPointerGesturesV1;
use wayland_protocols::wp::presentation_time::client::wp_presentation::{self, WpPresentation};
use wayland_protocols::wp::presentation_time::client::wp_presentation_feedback::{
    self, WpPresentationFeedback,
};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_manager_v2::ZwpTabletManagerV2;
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_pad_group_v2::{self, ZwpTabletPadGroupV2};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_pad_ring_v2::ZwpTabletPadRingV2;
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_pad_strip_v2::ZwpTabletPadStripV2;
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_pad_v2::{self, ZwpTabletPadV2};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_seat_v2::{self, ZwpTabletSeatV2};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_tool_v2::{self, ZwpTabletToolV2};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_v2::{self, ZwpTabletV2};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_manager_v3::ZwpTextInputManagerV3;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{
    self, ZwpTextInputV3,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
use wayland_protocols::xdg::foreign::zv2::client::{zxdg_exported_v2::{self, ZxdgExportedV2}, zxdg_exporter_v2::ZxdgExporterV2};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1::ZxdgOutputManagerV1, zxdg_output_v1::{self, ZxdgOutputV1}};
use wayland_protocols::xdg::shell::client::xdg_popup::{self, XdgPopup};
use wayland_protocols::xdg::shell::client::xdg_positioner::{
    Anchor, ConstraintAdjustment, Gravity, XdgPositioner,
};
use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
use wayland_protocols::xdg::shell::client::xdg_toplevel::{self, ResizeEdge, XdgToplevel};
use wayland_protocols::xdg::shell::client::xdg_wm_base::{self, XdgWmBase};
use xkbcommon::xkb;

const CSD_RESIZE_BORDER: f32 = 6.0;
const CSD_RESIZE_CORNER: f32 = 16.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ToplevelStateFlags {
    maximized: bool,
    fullscreen: bool,
    tiled: TiledEdges,
    activated: bool,
    resizing: bool,
    suspended: bool,
}

impl ToplevelStateFlags {
    fn lifecycle(self) -> Lifecycle {
        if self.suspended { Lifecycle::Hidden } else { Lifecycle::Active }
    }
}

pub(crate) fn parse_toplevel_states(states: &[u8]) -> ToplevelStateFlags {
    let mut flags = ToplevelStateFlags::default();
    for chunk in states.as_chunks::<4>().0 {
        let raw = u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if raw == xdg_toplevel::State::Maximized as u32 {
            flags.maximized = true;
        } else if raw == xdg_toplevel::State::Fullscreen as u32 {
            flags.fullscreen = true;
        } else if raw == xdg_toplevel::State::TiledLeft as u32 {
            flags.tiled.left = true;
        } else if raw == xdg_toplevel::State::TiledRight as u32 {
            flags.tiled.right = true;
        } else if raw == xdg_toplevel::State::TiledTop as u32 {
            flags.tiled.top = true;
        } else if raw == xdg_toplevel::State::TiledBottom as u32 {
            flags.tiled.bottom = true;
        } else if raw == xdg_toplevel::State::Activated as u32 {
            flags.activated = true;
        } else if raw == xdg_toplevel::State::Resizing as u32 {
            flags.resizing = true;
        } else if raw == xdg_toplevel::State::Suspended as u32 {
            flags.suspended = true;
        }
    }
    flags
}

pub(crate) fn parse_wm_capabilities(raw: &[u8]) -> WindowCapabilities {
    let mut caps = WindowCapabilities {
        window_menu: false,
        maximize: false,
        minimize: false,
        close: true,
    };
    for chunk in raw.as_chunks::<4>().0 {
        let value = u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if value == xdg_toplevel::WmCapabilities::WindowMenu as u32 {
            caps.window_menu = true;
        } else if value == xdg_toplevel::WmCapabilities::Maximize as u32 {
            caps.maximize = true;
        } else if value == xdg_toplevel::WmCapabilities::Minimize as u32 {
            caps.minimize = true;
        }
    }
    caps
}

pub(crate) fn resolve_configured_size(
    current_size: [u32; 2],
    floating_size: &mut [u32; 2],
    was_floating: bool,
    is_floating: bool,
    pending_size: Option<[u32; 2]>,
    configure_bounds: Option<[u32; 2]>,
) -> [u32; 2] {
    if was_floating && !is_floating {
        *floating_size = [current_size[0].max(280), current_size[1].max(280)];
    }
    let next = match pending_size {
        Some(sz) => [sz[0].max(280), sz[1].max(280)],
        None if is_floating && !was_floating => match configure_bounds {
            Some(bounds) => [
                floating_size[0].min(bounds[0]).max(280),
                floating_size[1].min(bounds[1]).max(280),
            ],
            None => [floating_size[0].max(280), floating_size[1].max(280)],
        },
        None => match configure_bounds {
            Some(bounds) => [
                current_size[0].min(bounds[0]).max(280),
                current_size[1].min(bounds[1]).max(280),
            ],
            None => [current_size[0].max(280), current_size[1].max(280)],
        },
    };
    if is_floating {
        *floating_size = next;
    }
    next
}

pub(crate) fn resize_edge_for_layout(
    layout: &ShellLayout,
    pos: [f32; 2],
    frame: Option<[u32; 2]>,
) -> Option<ResizeEdge> {
    if layout.maximized || layout.fullscreen {
        return None;
    }
    let [w, h] = frame.unwrap_or_else(|| layout.logical_size()).map(|side| side as f32);
    let reach = crate::frame_shadow::RESIZE_REACH;
    if !pos[0].is_finite()
        || !pos[1].is_finite()
        || pos[0] < -reach
        || pos[1] < -reach
        || pos[0] >= w + reach
        || pos[1] >= h + reach
    {
        return None;
    }
    let outline = ctk_scene::Rect::from_size([w, h]);
    if frame.is_some()
        && ctk_scene::rect_contains_shape(
            outline,
            ctk_scene::ShapeKind::Squircle,
            ctk_scene::Radii::uniform(layout.outer_corner_radius()),
            pos,
            ctk_scene::CornerCurve::CIRCLE,
        )
    {
        return None;
    }
    let inset = if frame.is_some() {
        if outline.contains(pos) { CSD_RESIZE_CORNER } else { 0.0 }
    } else {
        CSD_RESIZE_BORDER
    };
    let on_left = !layout.tiled.left && pos[0] < inset;
    let on_right = !layout.tiled.right && pos[0] >= w - inset;
    let on_top = !layout.tiled.top && pos[1] < inset;
    let on_bottom = !layout.tiled.bottom && pos[1] >= h - inset;
    if !on_left && !on_right && !on_top && !on_bottom {
        return None;
    }
    let near_left = !layout.tiled.left && pos[0] < CSD_RESIZE_CORNER;
    let near_right = !layout.tiled.right && pos[0] >= w - CSD_RESIZE_CORNER;
    let near_top = !layout.tiled.top && pos[1] < CSD_RESIZE_CORNER;
    let near_bottom = !layout.tiled.bottom && pos[1] >= h - CSD_RESIZE_CORNER;
    if (on_left && near_top) || (on_top && near_left) {
        Some(ResizeEdge::TopLeft)
    } else if (on_right && near_top) || (on_top && near_right) {
        Some(ResizeEdge::TopRight)
    } else if (on_left && near_bottom) || (on_bottom && near_left) {
        Some(ResizeEdge::BottomLeft)
    } else if (on_right && near_bottom) || (on_bottom && near_right) {
        Some(ResizeEdge::BottomRight)
    } else if on_left {
        Some(ResizeEdge::Left)
    } else if on_right {
        Some(ResizeEdge::Right)
    } else if on_top {
        Some(ResizeEdge::Top)
    } else if on_bottom {
        Some(ResizeEdge::Bottom)
    } else {
        None
    }
}

pub(crate) fn cursor_shape_for_icon(icon: CursorIcon) -> Option<CursorShape> {
    match icon {
        CursorIcon::Default => Some(CursorShape::Default),
        CursorIcon::Hidden => None,
        CursorIcon::Pointer => Some(CursorShape::Pointer),
        CursorIcon::Text => Some(CursorShape::Text),
        CursorIcon::Crosshair => Some(CursorShape::Crosshair),
        CursorIcon::Grab => Some(CursorShape::Grab),
        CursorIcon::Grabbing => Some(CursorShape::Grabbing),
        CursorIcon::Move => Some(CursorShape::Move),
        CursorIcon::ZoomIn => Some(CursorShape::ZoomIn),
        CursorIcon::ZoomOut => Some(CursorShape::ZoomOut),
        CursorIcon::ColResize => Some(CursorShape::ColResize),
        CursorIcon::RowResize => Some(CursorShape::RowResize),
        CursorIcon::EwResize => Some(CursorShape::EwResize),
        CursorIcon::NsResize => Some(CursorShape::NsResize),
        CursorIcon::NwseResize => Some(CursorShape::NwseResize),
        CursorIcon::NeswResize => Some(CursorShape::NeswResize),
        CursorIcon::NResize => Some(CursorShape::NResize),
        CursorIcon::SResize => Some(CursorShape::SResize),
        CursorIcon::EResize => Some(CursorShape::EResize),
        CursorIcon::WResize => Some(CursorShape::WResize),
        CursorIcon::NeResize => Some(CursorShape::NeResize),
        CursorIcon::NwResize => Some(CursorShape::NwResize),
        CursorIcon::SeResize => Some(CursorShape::SeResize),
        CursorIcon::SwResize => Some(CursorShape::SwResize),
        CursorIcon::NotAllowed => Some(CursorShape::NotAllowed),
        CursorIcon::Progress => Some(CursorShape::Progress),
    }
}

pub(crate) fn cursor_icon_for_edge(edge: ResizeEdge) -> CursorIcon {
    match edge {
        ResizeEdge::Top => CursorIcon::NResize,
        ResizeEdge::Bottom => CursorIcon::SResize,
        ResizeEdge::Left => CursorIcon::WResize,
        ResizeEdge::Right => CursorIcon::EResize,
        ResizeEdge::TopLeft => CursorIcon::NwResize,
        ResizeEdge::TopRight => CursorIcon::NeResize,
        ResizeEdge::BottomLeft => CursorIcon::SwResize,
        ResizeEdge::BottomRight => CursorIcon::SeResize,
        _ => CursorIcon::Default,
    }
}

pub(crate) fn resolve_effective_cursor(
    on_popup: bool,
    resize_edge: Option<ResizeEdge>,
    desired: CursorIcon,
) -> CursorIcon {
    match (on_popup, resize_edge, desired) {
        (true, _, CursorIcon::Hidden) => CursorIcon::Default,
        (false, Some(edge), _) => cursor_icon_for_edge(edge),
        _ => desired,
    }
}

const FALLBACK_CURSOR_SIZE: u32 = 24;
const FALLBACK_CURSOR_DARK: u32 = 0xFF14_1418;
const FALLBACK_CURSOR_LIGHT: u32 = 0xFFFF_FFFF;

const VISIBLE_CURSOR_ICONS: [CursorIcon; 25] = [
    CursorIcon::Default,
    CursorIcon::Pointer,
    CursorIcon::Text,
    CursorIcon::Crosshair,
    CursorIcon::Grab,
    CursorIcon::Grabbing,
    CursorIcon::Move,
    CursorIcon::ZoomIn,
    CursorIcon::ZoomOut,
    CursorIcon::ColResize,
    CursorIcon::RowResize,
    CursorIcon::EwResize,
    CursorIcon::NsResize,
    CursorIcon::NwseResize,
    CursorIcon::NeswResize,
    CursorIcon::NResize,
    CursorIcon::SResize,
    CursorIcon::EResize,
    CursorIcon::WResize,
    CursorIcon::NeResize,
    CursorIcon::NwResize,
    CursorIcon::SeResize,
    CursorIcon::SwResize,
    CursorIcon::NotAllowed,
    CursorIcon::Progress,
];

fn visible_cursor_index(icon: CursorIcon) -> Option<usize> {
    VISIBLE_CURSOR_ICONS.iter().position(|&candidate| candidate == icon)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CursorImage {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) hotspot: [i32; 2],
    pub(crate) argb8888: Vec<u32>,
}

struct CursorCanvas {
    fill: [bool; (FALLBACK_CURSOR_SIZE * FALLBACK_CURSOR_SIZE) as usize],
}

impl CursorCanvas {
    fn new() -> Self {
        Self {
            fill: [false; (FALLBACK_CURSOR_SIZE * FALLBACK_CURSOR_SIZE) as usize],
        }
    }

    fn set(&mut self, x: i32, y: i32) {
        let size = FALLBACK_CURSOR_SIZE as i32;
        if x >= 0 && y >= 0 && x < size && y < size {
            self.fill[(y * size + x) as usize] = true;
        }
    }

    fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.set(x, y);
            }
        }
    }

    fn line(&mut self, mut x0: i32, mut y0: i32, x1: i32, y1: i32) {
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            self.set(x0, y0);
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = err * 2;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    fn thick_line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.line(x0, y0, x1, y1);
        self.line(x0 + 1, y0, x1 + 1, y1);
        self.line(x0, y0 + 1, x1, y1 + 1);
    }

    fn ring(&mut self, cx: i32, cy: i32, r_inner_sq: i32, r_outer_sq: i32) {
        let size = FALLBACK_CURSOR_SIZE as i32;
        for y in 1..size - 1 {
            for x in 1..size - 1 {
                let d2 = (x - cx) * (x - cx) + (y - cy) * (y - cy);
                if d2 >= r_inner_sq && d2 <= r_outer_sq {
                    self.set(x, y);
                }
            }
        }
    }

    fn arrow_left(&mut self, tip_x: i32, cy: i32) {
        for step in 0..=4 {
            self.rect(tip_x + step, cy - step, tip_x + step, cy + step + 1);
        }
    }

    fn arrow_right(&mut self, tip_x: i32, cy: i32) {
        for step in 0..=4 {
            self.rect(tip_x - step, cy - step, tip_x - step, cy + step + 1);
        }
    }

    fn arrow_up(&mut self, cx: i32, tip_y: i32) {
        for step in 0..=4 {
            self.rect(cx - step, tip_y + step, cx + step + 1, tip_y + step);
        }
    }

    fn arrow_down(&mut self, cx: i32, tip_y: i32) {
        for step in 0..=4 {
            self.rect(cx - step, tip_y - step, cx + step + 1, tip_y - step);
        }
    }

    fn corner_head(&mut self, tip_x: i32, tip_y: i32, sx: i32, sy: i32) {
        for step in 0..=5 {
            let x_end = tip_x + sx * (5 - step);
            let y = tip_y + sy * step;
            self.rect(tip_x.min(x_end), y, tip_x.max(x_end), y);
        }
    }

    fn into_image(self, hotspot: [i32; 2]) -> CursorImage {
        let size = FALLBACK_CURSOR_SIZE as i32;
        let mut argb8888 = vec![0u32; self.fill.len()];
        for y in 0..size {
            for x in 0..size {
                let idx = (y * size + x) as usize;
                if self.fill[idx] {
                    argb8888[idx] = FALLBACK_CURSOR_DARK;
                    continue;
                }
                let mut border = false;
                for ny in (y - 1).max(0)..=(y + 1).min(size - 1) {
                    for nx in (x - 1).max(0)..=(x + 1).min(size - 1) {
                        if self.fill[(ny * size + nx) as usize] {
                            border = true;
                            break;
                        }
                    }
                    if border {
                        break;
                    }
                }
                if border {
                    argb8888[idx] = FALLBACK_CURSOR_LIGHT;
                }
            }
        }
        CursorImage {
            width: FALLBACK_CURSOR_SIZE,
            height: FALLBACK_CURSOR_SIZE,
            hotspot,
            argb8888,
        }
    }
}

pub(crate) fn fallback_cursor_image(icon: CursorIcon) -> Option<CursorImage> {
    if icon == CursorIcon::Hidden {
        return None;
    }
    let mut canvas = CursorCanvas::new();
    let hotspot = match icon {
        CursorIcon::Hidden => return None,
        CursorIcon::Default => {
            for dy in 0..=11 {
                canvas.rect(2, 2 + dy, 2 + dy, 2 + dy);
            }
            canvas.rect(2, 14, 11, 14);
            canvas.rect(2, 15, 6, 15);
            canvas.rect(2, 16, 5, 16);
            canvas.rect(2, 17, 3, 17);
            canvas.rect(8, 15, 10, 15);
            canvas.rect(9, 16, 11, 17);
            canvas.rect(10, 18, 12, 19);
            canvas.rect(11, 20, 12, 20);
            [2, 2]
        }
        CursorIcon::Pointer => {
            canvas.rect(8, 2, 10, 12);
            canvas.rect(11, 8, 13, 12);
            canvas.rect(14, 9, 16, 13);
            canvas.rect(17, 10, 18, 15);
            canvas.line(5, 11, 8, 15);
            canvas.line(6, 11, 8, 14);
            canvas.rect(7, 12, 17, 19);
            canvas.rect(8, 20, 16, 21);
            [9, 2]
        }
        CursorIcon::Text => {
            canvas.rect(8, 2, 15, 3);
            canvas.rect(11, 4, 12, 19);
            canvas.rect(8, 20, 15, 21);
            [12, 12]
        }
        CursorIcon::Crosshair => {
            canvas.rect(3, 11, 20, 12);
            canvas.rect(11, 3, 12, 20);
            [12, 12]
        }
        CursorIcon::Grab => {
            canvas.rect(6, 5, 7, 12);
            canvas.rect(9, 3, 10, 12);
            canvas.rect(12, 3, 13, 12);
            canvas.rect(15, 5, 16, 12);
            canvas.rect(4, 11, 6, 15);
            canvas.rect(6, 12, 16, 19);
            canvas.rect(8, 20, 15, 20);
            [11, 12]
        }
        CursorIcon::Grabbing => {
            canvas.rect(7, 8, 16, 9);
            canvas.rect(6, 10, 17, 18);
            canvas.rect(8, 19, 15, 20);
            [11, 13]
        }
        CursorIcon::Move => {
            canvas.rect(5, 11, 18, 12);
            canvas.rect(11, 5, 12, 18);
            canvas.arrow_left(2, 11);
            canvas.arrow_right(21, 11);
            canvas.arrow_up(11, 2);
            canvas.arrow_down(11, 21);
            [12, 12]
        }
        CursorIcon::ZoomIn => {
            canvas.ring(10, 10, 20, 40);
            canvas.thick_line(14, 14, 20, 20);
            canvas.rect(8, 10, 12, 10);
            canvas.rect(10, 8, 10, 12);
            [10, 10]
        }
        CursorIcon::ZoomOut => {
            canvas.ring(10, 10, 20, 40);
            canvas.thick_line(14, 14, 20, 20);
            canvas.rect(8, 10, 12, 10);
            [10, 10]
        }
        CursorIcon::ColResize => {
            canvas.rect(11, 4, 12, 19);
            canvas.rect(5, 11, 9, 12);
            canvas.rect(14, 11, 18, 12);
            canvas.arrow_left(2, 11);
            canvas.arrow_right(21, 11);
            [12, 12]
        }
        CursorIcon::RowResize => {
            canvas.rect(4, 11, 19, 12);
            canvas.rect(11, 5, 12, 9);
            canvas.rect(11, 14, 12, 18);
            canvas.arrow_up(11, 2);
            canvas.arrow_down(11, 21);
            [12, 12]
        }
        CursorIcon::EwResize => {
            canvas.rect(5, 11, 18, 12);
            canvas.arrow_left(2, 11);
            canvas.arrow_right(21, 11);
            [12, 12]
        }
        CursorIcon::EResize => {
            canvas.rect(6, 11, 18, 12);
            canvas.rect(5, 8, 6, 15);
            canvas.arrow_right(21, 11);
            [12, 12]
        }
        CursorIcon::WResize => {
            canvas.rect(5, 11, 17, 12);
            canvas.rect(17, 8, 18, 15);
            canvas.arrow_left(2, 11);
            [12, 12]
        }
        CursorIcon::NsResize => {
            canvas.rect(11, 5, 12, 18);
            canvas.arrow_up(11, 2);
            canvas.arrow_down(11, 21);
            [12, 12]
        }
        CursorIcon::NResize => {
            canvas.rect(11, 5, 12, 17);
            canvas.rect(8, 17, 15, 18);
            canvas.arrow_up(11, 2);
            [12, 12]
        }
        CursorIcon::SResize => {
            canvas.rect(11, 6, 12, 18);
            canvas.rect(8, 5, 15, 6);
            canvas.arrow_down(11, 21);
            [12, 12]
        }
        CursorIcon::NwseResize => {
            canvas.thick_line(5, 5, 18, 18);
            canvas.corner_head(3, 3, 1, 1);
            canvas.corner_head(20, 20, -1, -1);
            [12, 12]
        }
        CursorIcon::NwResize => {
            canvas.thick_line(5, 5, 17, 17);
            canvas.corner_head(3, 3, 1, 1);
            [12, 12]
        }
        CursorIcon::SeResize => {
            canvas.thick_line(6, 6, 18, 18);
            canvas.corner_head(20, 20, -1, -1);
            [12, 12]
        }
        CursorIcon::NeswResize => {
            canvas.thick_line(18, 5, 5, 18);
            canvas.corner_head(20, 3, -1, 1);
            canvas.corner_head(3, 20, 1, -1);
            [12, 12]
        }
        CursorIcon::NeResize => {
            canvas.thick_line(18, 5, 6, 17);
            canvas.corner_head(20, 3, -1, 1);
            [12, 12]
        }
        CursorIcon::SwResize => {
            canvas.thick_line(17, 6, 5, 18);
            canvas.corner_head(3, 20, 1, -1);
            [12, 12]
        }
        CursorIcon::NotAllowed => {
            canvas.ring(12, 12, 36, 64);
            canvas.thick_line(7, 7, 17, 17);
            [12, 12]
        }
        CursorIcon::Progress => {
            canvas.ring(12, 12, 36, 64);
            canvas.thick_line(12, 7, 12, 12);
            canvas.thick_line(12, 12, 15, 14);
            [12, 12]
        }
    };
    Some(canvas.into_image(hotspot))
}

pub(crate) fn create_shm_file(bytes: &[u8]) -> Option<std::fs::File> {
    let raw_fd = unsafe { libc::memfd_create(c"ctk-wayland-shm".as_ptr(), libc::MFD_CLOEXEC) };
    if raw_fd < 0 {
        return None;
    }
    let mut file = unsafe { std::fs::File::from_raw_fd(raw_fd) };
    file.write_all(bytes).ok()?;
    Some(file)
}

#[derive(Clone, Copy, Debug)]
struct CursorSurfaceTag;

#[derive(Clone, Copy, Debug)]
struct FramePointer {
    slice: usize,
    local: [f32; 2],
}

struct ShmCursorPool {
    pool: WlShmPool,
    buffers: [Option<WlBuffer>; VISIBLE_CURSOR_ICONS.len()],
    hotspots: [[i32; 2]; VISIBLE_CURSOR_ICONS.len()],
}

impl ShmCursorPool {
    fn new(shm: &WlShm, qh: &QueueHandle<ShellState>) -> Option<Self> {
        let slot_bytes = (FALLBACK_CURSOR_SIZE * FALLBACK_CURSOR_SIZE * 4) as usize;
        let mut packed = Vec::with_capacity(slot_bytes * VISIBLE_CURSOR_ICONS.len());
        let mut hotspots = [[0i32; 2]; VISIBLE_CURSOR_ICONS.len()];
        for (idx, &icon) in VISIBLE_CURSOR_ICONS.iter().enumerate() {
            let image = fallback_cursor_image(icon)?;
            hotspots[idx] = image.hotspot;
            for pixel in image.argb8888 {
                packed.extend_from_slice(&pixel.to_ne_bytes());
            }
        }
        let file = create_shm_file(&packed)?;
        let pool = shm.create_pool(file.as_fd(), packed.len() as i32, qh, ());
        Some(Self {
            pool,
            buffers: [const { None }; VISIBLE_CURSOR_ICONS.len()],
            hotspots,
        })
    }

    fn buffer_for(
        &mut self,
        icon: CursorIcon,
        qh: &QueueHandle<ShellState>,
    ) -> Option<(&WlBuffer, [i32; 2])> {
        let idx = visible_cursor_index(icon)?;
        let size = FALLBACK_CURSOR_SIZE as i32;
        let stride = size * 4;
        let offset = (idx * (size as usize) * (stride as usize)) as i32;
        let buffer = self.buffers[idx].get_or_insert_with(|| {
            self.pool
                .create_buffer(offset, size, size, stride, wl_shm::Format::Argb8888, qh, ())
        });
        Some((buffer, self.hotspots[idx]))
    }

    fn destroy(mut self) {
        for buffer in &mut self.buffers {
            if let Some(buf) = buffer.take() {
                buf.destroy();
            }
        }
        self.pool.destroy();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppliedCursorBackend {
    Hidden,
    ShapeProtocol(CursorShape),
    ShmSurface {
        width: u32,
        height: u32,
        hotspot: [i32; 2],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AppliedCursorReceipt {
    pub(crate) icon: CursorIcon,
    pub(crate) serial: u32,
    pub(crate) backend: AppliedCursorBackend,
}

pub(crate) trait CursorTarget {
    fn hide(&mut self, serial: u32) -> bool;
    fn set_shape(&mut self, serial: u32, shape: CursorShape) -> bool;
    fn set_fallback_surface(
        &mut self,
        serial: u32,
        icon: CursorIcon,
    ) -> Option<AppliedCursorBackend>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CursorApplyTracker {
    enter_serial: Option<u32>,
    applied: Option<AppliedCursorReceipt>,
}

impl CursorApplyTracker {
    pub(crate) fn on_enter(&mut self, serial: u32) {
        self.enter_serial = (serial != 0).then_some(serial);
        self.applied = None;
    }

    pub(crate) fn on_leave(&mut self) {
        self.enter_serial = None;
        self.applied = None;
    }

    pub(crate) fn applied(&self) -> Option<AppliedCursorReceipt> {
        self.applied
    }

    pub(crate) fn apply(
        &mut self,
        next: CursorIcon,
        target: &mut impl CursorTarget,
    ) -> Option<AppliedCursorReceipt> {
        let serial = self.enter_serial?;
        if self
            .applied()
            .is_some_and(|receipt| receipt.icon == next && receipt.serial == serial)
        {
            return None;
        }
        let backend = match cursor_shape_for_icon(next) {
            None => target.hide(serial).then_some(AppliedCursorBackend::Hidden),
            Some(shape) => {
                if target.set_shape(serial, shape) {
                    Some(AppliedCursorBackend::ShapeProtocol(shape))
                } else {
                    target.set_fallback_surface(serial, next)
                }
            }
        }?;
        let receipt = AppliedCursorReceipt {
            icon: next,
            serial,
            backend,
        };
        self.applied = Some(receipt);
        Some(receipt)
    }
}

fn apply_shm_cursor_surface(
    compositor: &WlCompositor,
    shm: Option<&WlShm>,
    shm_pool: &mut Option<ShmCursorPool>,
    cursor_surface: &mut Option<WlSurface>,
    qh: &QueueHandle<ShellState>,
    icon: CursorIcon,
    attach_to_device: impl FnOnce(&WlSurface, [i32; 2]),
) -> Option<AppliedCursorBackend> {
    if shm_pool.is_none() {
        let shm = shm?;
        *shm_pool = ShmCursorPool::new(shm, qh);
    }
    let pool = shm_pool.as_mut()?;
    let (buffer, hotspot) = pool.buffer_for(icon, qh)?;
    let surface =
        cursor_surface.get_or_insert_with(|| compositor.create_surface(qh, CursorSurfaceTag));
    let size = FALLBACK_CURSOR_SIZE as i32;
    surface.attach(Some(buffer), 0, 0);
    surface.damage(0, 0, size, size);
    surface.commit();
    attach_to_device(surface, hotspot);
    Some(AppliedCursorBackend::ShmSurface {
        width: FALLBACK_CURSOR_SIZE,
        height: FALLBACK_CURSOR_SIZE,
        hotspot,
    })
}

struct WaylandPointerCursorTarget<'a> {
    pointer: &'a WlPointer,
    shape_device: Option<&'a WpCursorShapeDeviceV1>,
    compositor: &'a WlCompositor,
    shm: Option<&'a WlShm>,
    shm_pool: &'a mut Option<ShmCursorPool>,
    cursor_surface: &'a mut Option<WlSurface>,
    qh: &'a QueueHandle<ShellState>,
}

impl CursorTarget for WaylandPointerCursorTarget<'_> {
    fn hide(&mut self, serial: u32) -> bool {
        self.pointer.set_cursor(serial, None, 0, 0);
        true
    }

    fn set_shape(&mut self, serial: u32, shape: CursorShape) -> bool {
        let Some(device) = self.shape_device else {
            return false;
        };
        device.set_shape(serial, shape);
        true
    }

    fn set_fallback_surface(
        &mut self,
        serial: u32,
        icon: CursorIcon,
    ) -> Option<AppliedCursorBackend> {
        let pointer = self.pointer;
        apply_shm_cursor_surface(
            self.compositor,
            self.shm,
            self.shm_pool,
            self.cursor_surface,
            self.qh,
            icon,
            |surface, hotspot| {
                pointer.set_cursor(serial, Some(surface), hotspot[0], hotspot[1]);
            },
        )
    }
}

struct WaylandTabletCursorTarget<'a> {
    tool: &'a ZwpTabletToolV2,
    shape_device: Option<&'a WpCursorShapeDeviceV1>,
    compositor: &'a WlCompositor,
    shm: Option<&'a WlShm>,
    shm_pool: &'a mut Option<ShmCursorPool>,
    cursor_surface: &'a mut Option<WlSurface>,
    qh: &'a QueueHandle<ShellState>,
}

impl CursorTarget for WaylandTabletCursorTarget<'_> {
    fn hide(&mut self, serial: u32) -> bool {
        self.tool.set_cursor(serial, None, 0, 0);
        true
    }

    fn set_shape(&mut self, serial: u32, shape: CursorShape) -> bool {
        let Some(device) = self.shape_device else {
            return false;
        };
        device.set_shape(serial, shape);
        true
    }

    fn set_fallback_surface(
        &mut self,
        serial: u32,
        icon: CursorIcon,
    ) -> Option<AppliedCursorBackend> {
        let tool = self.tool;
        apply_shm_cursor_surface(
            self.compositor,
            self.shm,
            self.shm_pool,
            self.cursor_surface,
            self.qh,
            icon,
            |surface, hotspot| {
                tool.set_cursor(serial, Some(surface), hotspot[0], hotspot[1]);
            },
        )
    }
}

struct TabletToolCursor {
    proxy: ZwpTabletToolV2,
    shape_device: Option<WpCursorShapeDeviceV1>,
    cursor_surface: Option<WlSurface>,
    tracker: CursorApplyTracker,
}

#[derive(Clone, Copy, Debug)]
struct FeedbackTag {
    seq: u64,
    popup_slot: Option<PopupSlot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PopupTag {
    pub(crate) slot: PopupSlot,
    pub(crate) generation: u64,
    pub(crate) mapping_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActiveMoveDevice {
    Pointer,
    Touch(i32),
    Pen(u64),
}

impl ActiveMoveDevice {
    const fn contact_id(self) -> u64 {
        match self {
            Self::Pointer => 1,
            Self::Touch(slot) => (1u64 << 62) | (slot as u32 as u64),
            Self::Pen(device_id) => (1u64 << 63) | (device_id & ((1u64 << 62) - 1)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuSerialSource {
    Pointer,
    Pen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LivePressEntry {
    seat_id: u32,
    device: ActiveMoveDevice,
    serial: u32,
    consumed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InputSerials {
    next_press_gen: u64,
    active_grants: HashMap<u64, LivePressEntry>,
    pointer_primary_gen: Option<u64>,
    pointer_secondary: Option<u32>,
    touch_down_gens: HashMap<i32, u64>,
    pen_down_gens: HashMap<u64, u64>,
    pen_secondary: Option<u32>,
    keyboard: Option<u32>,
    latest: Option<u32>,
    last_menu_source: Option<MenuSerialSource>,
}

impl InputSerials {
    fn issue_grant(
        &mut self,
        seat_id: u32,
        device: ActiveMoveDevice,
        serial: u32,
    ) -> (u64, PressGrant) {
        self.next_press_gen = self.next_press_gen.wrapping_add(1).max(1);
        self.latest = Some(serial);
        let press_gen = self.next_press_gen;
        self.active_grants.insert(
            press_gen,
            LivePressEntry {
                seat_id,
                device,
                serial,
                consumed: false,
            },
        );
        (
            press_gen,
            PressGrant::from_native_boundary(
                PressAuthority::new(device.contact_id(), press_gen).with_native_serial(seat_id, serial),
            ),
        )
    }

    pub(crate) fn record_pointer_primary(&mut self, seat_id: u32, serial: u32) -> PressGrant {
        if let Some(prev) = self.pointer_primary_gen.take() {
            self.active_grants.remove(&prev);
        }
        let (press_gen, grant) = self.issue_grant(seat_id, ActiveMoveDevice::Pointer, serial);
        self.pointer_primary_gen = Some(press_gen);
        grant
    }

    pub(crate) fn clear_pointer_primary(&mut self) {
        if let Some(prev) = self.pointer_primary_gen.take() {
            self.active_grants.remove(&prev);
        }
    }

    pub(crate) fn record_pointer_secondary(&mut self, serial: u32) {
        self.pointer_secondary = Some(serial);
        self.latest = Some(serial);
        self.last_menu_source = Some(MenuSerialSource::Pointer);
    }

    pub(crate) fn record_touch_down(&mut self, seat_id: u32, slot: i32, serial: u32) -> PressGrant {
        if let Some(prev) = self.touch_down_gens.remove(&slot) {
            self.active_grants.remove(&prev);
        }
        let (press_gen, grant) = self.issue_grant(seat_id, ActiveMoveDevice::Touch(slot), serial);
        self.touch_down_gens.insert(slot, press_gen);
        grant
    }

    pub(crate) fn clear_touch_down(&mut self, slot: i32) {
        if let Some(prev) = self.touch_down_gens.remove(&slot) {
            self.active_grants.remove(&prev);
        }
    }

    pub(crate) fn clear_all_touches(&mut self) {
        for (_, prev) in self.touch_down_gens.drain() {
            self.active_grants.remove(&prev);
        }
    }

    pub(crate) fn record_pen_down(
        &mut self,
        seat_id: u32,
        device_id: u64,
        serial: u32,
    ) -> PressGrant {
        if let Some(prev) = self.pen_down_gens.remove(&device_id) {
            self.active_grants.remove(&prev);
        }
        let (press_gen, grant) =
            self.issue_grant(seat_id, ActiveMoveDevice::Pen(device_id), serial);
        self.pen_down_gens.insert(device_id, press_gen);
        grant
    }

    pub(crate) fn clear_pen_down(&mut self, device_id: u64) {
        if let Some(prev) = self.pen_down_gens.remove(&device_id) {
            self.active_grants.remove(&prev);
        }
    }

    pub(crate) fn record_pen_secondary(&mut self, serial: u32) {
        self.pen_secondary = Some(serial);
        self.last_menu_source = Some(MenuSerialSource::Pen);
    }

    pub(crate) fn record_keyboard(&mut self, serial: u32) {
        self.keyboard = Some(serial);
        self.latest = Some(serial);
    }

    pub(crate) fn latest_input(&self) -> Option<u32> { self.latest }

    pub(crate) fn consume_move_grant(&mut self, seat_id: u32, grant: PressGrant) -> Option<u32> {
        let PressAuthority {
            contact_id,
            press_gen,
            native_serial: Some(NativeSerial { seat_id: grant_seat, serial }),
        } = grant.into_authority()
        else {
            return None;
        };
        if grant_seat != seat_id {
            return None;
        }
        let entry = self.active_grants.get_mut(&press_gen)?;
        if entry.consumed
            || entry.seat_id != seat_id
            || entry.device.contact_id() != contact_id
            || entry.serial != serial
        {
            return None;
        }
        entry.consumed = true;
        Some(entry.serial)
    }

    pub(crate) fn window_menu_serial(&self) -> Option<u32> {
        match self.last_menu_source {
            Some(MenuSerialSource::Pointer) => self.pointer_secondary.or(self.pen_secondary),
            Some(MenuSerialSource::Pen) => self.pen_secondary.or(self.pointer_secondary),
            None => self.pointer_secondary.or(self.pen_secondary),
        }
    }
}

pub(crate) struct ActivePopupMapping<S, P> {
    pub(crate) generation: u64,
    pub(crate) mapping_id: u64,
    pub(crate) grab: bool,
    pub(crate) xdg_surface: S,
    pub(crate) xdg_popup: P,
    pub(crate) logical_size: [u32; 2],
    pub(crate) opened_input_ns: u64,
}

pub(crate) trait PopupSurfaceOps<S, P> {
    fn create_popup(&mut self, spec: &PopupOpenSpec, tag: PopupTag) -> (S, P);
    fn can_reposition(&self, popup: &P) -> bool;
    fn reposition_popup(&mut self, popup: &P, spec: &PopupOpenSpec, token: u32);
    fn destroy_popup(&mut self, slot: PopupSlot, xdg_surface: S, xdg_popup: P);
}

pub(crate) struct WaylandPopupSlots<S, P> {
    tooltip: Option<ActivePopupMapping<S, P>>,
    draining: Option<u64>,
    deferred: Option<PopupOpenSpec>,
    next_mapping_id: u64,
    next_reposition_token: u32,
}

impl<S, P> Default for WaylandPopupSlots<S, P> {
    fn default() -> Self {
        Self {
            tooltip: None,
            draining: None,
            deferred: None,
            next_mapping_id: 1,
            next_reposition_token: 1,
        }
    }
}

impl<S, P> WaylandPopupSlots<S, P> {
    fn slot(&self, slot: PopupSlot) -> &Option<ActivePopupMapping<S, P>> {
        let PopupSlot::Tooltip = slot;
        &self.tooltip
    }

    fn slot_mut(&mut self, slot: PopupSlot) -> &mut Option<ActivePopupMapping<S, P>> {
        let PopupSlot::Tooltip = slot;
        &mut self.tooltip
    }

    fn alloc_mapping_id(&mut self) -> u64 {
        let id = self.next_mapping_id;
        self.next_mapping_id = self.next_mapping_id.wrapping_add(1).max(1);
        id
    }

    fn alloc_reposition_token(&mut self) -> u32 {
        let token = self.next_reposition_token;
        self.next_reposition_token = self.next_reposition_token.wrapping_add(1).max(1);
        token
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn close_if_generation(
        &mut self,
        slot: PopupSlot,
        expected_generation: Option<u64>,
        notify_ui: bool,
        comp_tx: &CompSender,
        ui_tx: &ShellUiSender,
        mut set_mapped: impl FnMut(PopupSlot, bool),
        ops: &mut impl PopupSurfaceOps<S, P>,
    ) {
        let deferred = self.deferred.as_ref().map(|spec| spec.generation);
        if let Some(expected) = expected_generation
            && self.slot(slot).as_ref().is_none_or(|active| active.generation != expected)
            && deferred != Some(expected)
        {
            return;
        }
        let removed = self.slot_mut(slot).take();
        set_mapped(slot, false);
        if let Some(generation) = self.deferred.take().map(|spec| spec.generation)
            && notify_ui
        {
            ui_tx.send(ShellUiMsg::PopupDismissed { slot, generation });
        }
        if let Some(active) = removed {
            let _ = comp_tx.send(CompMsg::PopupClose {
                slot,
                generation: active.generation,
            });
            ops.destroy_popup(slot, active.xdg_surface, active.xdg_popup);
            self.draining = Some(active.generation);
            if notify_ui {
                ui_tx.send(ShellUiMsg::PopupDismissed {
                    slot,
                    generation: active.generation,
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_popup_cleared(
        &mut self,
        slot: PopupSlot,
        generation: u64,
        configured: bool,
        comp_tx: &CompSender,
        ui_tx: &ShellUiSender,
        set_mapped: impl FnMut(PopupSlot, bool),
        ops: &mut impl PopupSurfaceOps<S, P>,
    ) {
        let PopupSlot::Tooltip = slot;
        if self.draining != Some(generation) {
            return;
        }
        self.draining = None;
        if let Some(spec) = self.deferred.take() {
            self.open_popup(spec, configured, comp_tx, ui_tx, set_mapped, ops);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open_popup(
        &mut self,
        spec: PopupOpenSpec,
        configured: bool,
        comp_tx: &CompSender,
        ui_tx: &ShellUiSender,
        mut set_mapped: impl FnMut(PopupSlot, bool),
        ops: &mut impl PopupSurfaceOps<S, P>,
    ) {
        if !configured {
            self.close_if_generation(
                spec.slot,
                None,
                false,
                comp_tx,
                ui_tx,
                &mut set_mapped,
                ops,
            );
            return;
        }
        let size = [spec.logical_size[0].max(1), spec.logical_size[1].max(1)];
        let same_gen = self
            .slot(spec.slot)
            .as_ref()
            .is_some_and(|a| a.generation == spec.generation);
        if same_gen {
            let can_repo = self
                .slot(spec.slot)
                .as_ref()
                .is_some_and(|a| a.grab == spec.grab && ops.can_reposition(&a.xdg_popup));
            if can_repo {
                let token = self.alloc_reposition_token();
                if let Some(active) = self.slot_mut(spec.slot).as_mut() {
                    ops.reposition_popup(&active.xdg_popup, &spec, token);
                    active.logical_size = size;
                    active.opened_input_ns = active.opened_input_ns.max(spec.opened_input_ns);
                }
                return;
            }
            if let Some(old) = self.slot_mut(spec.slot).take() {
                let _ = comp_tx.send(CompMsg::PopupDetach { slot: spec.slot, generation: old.generation });
                ops.destroy_popup(spec.slot, old.xdg_surface, old.xdg_popup);
                self.draining = Some(old.generation);
            }
        } else if self.slot(spec.slot).is_some() {
            self.close_if_generation(
                spec.slot,
                None,
                false,
                comp_tx,
                ui_tx,
                &mut set_mapped,
                ops,
            );
        }
        if self.draining.is_some() {
            self.deferred = Some(spec);
            return;
        }
        let mapping_id = self.alloc_mapping_id();
        let tag = PopupTag {
            slot: spec.slot,
            generation: spec.generation,
            mapping_id,
        };
        let (xdg_surface, xdg_popup) = ops.create_popup(&spec, tag);
        *self.slot_mut(spec.slot) = Some(ActivePopupMapping {
            generation: spec.generation,
            mapping_id,
            grab: spec.grab,
            xdg_surface,
            xdg_popup,
            logical_size: size,
            opened_input_ns: spec.opened_input_ns,
        });
    }

    pub(crate) fn on_popup_configure(&mut self, tag: PopupTag, width: i32, height: i32) {
        if width > 0
            && height > 0
            && let Some(active) = self.slot_mut(tag.slot).as_mut()
            && active.generation == tag.generation
            && active.mapping_id == tag.mapping_id
        {
            active.logical_size = [width as u32, height as u32];
        }
    }

    pub(crate) fn matches_active(&self, tag: PopupTag) -> bool {
        self.slot(tag.slot).as_ref().is_some_and(|active| {
            active.generation == tag.generation && active.mapping_id == tag.mapping_id
        })
    }

    pub(crate) fn on_surface_configure(
        &self,
        tag: PopupTag,
        serial: u32,
        ack: Box<dyn PopupAck>,
        scale: f64,
        comp_tx: &CompSender,
    ) {
        if let Some(active) = self
            .slot(tag.slot)
            .as_ref()
            .filter(|a| a.generation == tag.generation && a.mapping_id == tag.mapping_id)
        {
            let _ = comp_tx.send(CompMsg::PopupConfigure {
                slot: tag.slot,
                generation: tag.generation,
                serial,
                ack,
                logical_size: active.logical_size,
                scale,
                opened_input_ns: active.opened_input_ns,
            });
        }
    }
}

struct WaylandPopupBackend<'a> {
    compositor: &'a WlCompositor,
    wm_base: &'a XdgWmBase,
    qh: &'a QueueHandle<ShellState>,
    parent_xdg: &'a XdgSurface,
    tooltip_surface: &'a WlSurface,
    conn: &'a Connection,
}

impl WaylandPopupBackend<'_> {
    fn surface_for(&self, slot: PopupSlot) -> &WlSurface {
        let PopupSlot::Tooltip = slot;
        self.tooltip_surface
    }

    fn set_input_region(&self, spec: &PopupOpenSpec) {
        let surface = self.surface_for(spec.slot);
        let region = spec.input_region.as_ref().map(|input| {
            let region = self.compositor.create_region(self.qh, ());
            for i in 0..input.0.len() {
                let r = input.visible_part(i);
                if r.is_empty() { continue; }
                let [x, y] = [(r.x - 0.5).ceil() as i32, (r.y - 0.5).ceil() as i32];
                let [right, bottom] = [(r.max_x() - 0.5).ceil() as i32, (r.max_y() - 0.5).ceil() as i32];
                if right > x && bottom > y { region.add(x, y, right-x, bottom-y); }
            }
            region
        });
        surface.set_input_region(region.as_ref());
        if let Some(region) = region { region.destroy(); }
    }

    fn build_positioner(&self, spec: &PopupOpenSpec) -> XdgPositioner {
        let pos = self.wm_base.create_positioner(self.qh, ());
        let w = spec.logical_size[0].max(1) as i32;
        let h = spec.logical_size[1].max(1) as i32;
        pos.set_size(w, h);
        if let Some([x, y]) = spec.placed_origin {
            pos.set_anchor_rect(x.round() as i32, y.round() as i32, 1, 1);
            pos.set_anchor(Anchor::TopLeft);
        } else {
            let r = spec.anchor_rect;
            pos.set_anchor_rect(r.x.round() as i32, r.y.round() as i32,
                r.width.round().max(1.0) as i32, r.height.round().max(1.0) as i32);
            pos.set_anchor(Anchor::BottomLeft);
        }
        pos.set_gravity(Gravity::BottomRight);
        if spec.placed_origin.is_none() {
            pos.set_constraint_adjustment(
                ConstraintAdjustment::FlipX | ConstraintAdjustment::FlipY
                    | ConstraintAdjustment::SlideX | ConstraintAdjustment::SlideY
                    | ConstraintAdjustment::ResizeX | ConstraintAdjustment::ResizeY,
            );
        }
        pos
    }
}

impl PopupSurfaceOps<XdgSurface, XdgPopup> for WaylandPopupBackend<'_> {
    fn create_popup(&mut self, spec: &PopupOpenSpec, tag: PopupTag) -> (XdgSurface, XdgPopup) {
        self.set_input_region(spec);
        let pos = self.build_positioner(spec);
        let surf = self.surface_for(spec.slot);
        let xdg_surface = self.wm_base.get_xdg_surface(surf, self.qh, tag);
        let xdg_popup = xdg_surface.get_popup(Some(self.parent_xdg), &pos, self.qh, tag);
        pos.destroy();
        surf.commit();
        let _ = self.conn.flush();
        (xdg_surface, xdg_popup)
    }

    fn can_reposition(&self, popup: &XdgPopup) -> bool {
        popup.version() >= 3
    }

    fn reposition_popup(&mut self, popup: &XdgPopup, spec: &PopupOpenSpec, token: u32) {
        self.set_input_region(spec);
        let pos = self.build_positioner(spec);
        popup.reposition(&pos, token);
        pos.destroy();
        let _ = self.conn.flush();
    }

    fn destroy_popup(&mut self, _: PopupSlot, xdg_surface: XdgSurface, xdg_popup: XdgPopup) {
        xdg_popup.destroy();
        xdg_surface.destroy();
        let _ = self.conn.flush();
    }
}

#[derive(Default)]
struct ScrollFrame {
    source: Option<ScrollSource>,
    active_source: Option<ScrollSource>,
    value120: Option<[i32; 2]>,
    pixels: [f32; 2],
    active_axes: [bool; 2],
    stopped_axes: [bool; 2],
    time_ns: Option<u64>,
}

impl ScrollFrame {
    fn axis(axis: WEnum<wl_pointer::Axis>) -> Option<usize> {
        match axis {
            WEnum::Value(wl_pointer::Axis::HorizontalScroll) => Some(0),
            WEnum::Value(wl_pointer::Axis::VerticalScroll) => Some(1),
            _ => None,
        }
    }

    fn add_value120(&mut self, axis: WEnum<wl_pointer::Axis>, value120: i32) {
        if let Some(index) = Self::axis(axis) {
            self.value120.get_or_insert([0; 2])[index] += value120;
        }
    }

    fn record_axis(&mut self, index: usize, value: f32, time_ns: u64) {
        (self.pixels[index], self.active_axes[index], self.time_ns) = (self.pixels[index] + value, true, Some(time_ns));
    }

    fn record_stop(&mut self, index: Option<usize>, time_ns: u64) {
        match index {
            Some(i) => (self.stopped_axes[i], self.active_axes[i]) = (true, false),
            None => (self.stopped_axes, self.active_axes) = ([true; 2], [false; 2]),
        }
        self.time_ns = Some(time_ns);
    }

    fn take(&mut self) -> Option<(ScrollMotion, u64)> {
        let time_ns = self.time_ns.take()?;
        let (frame_source, value120) = (self.source.take(), self.value120.take());
        let (pixels, stopped_axes) = (std::mem::take(&mut self.pixels), std::mem::take(&mut self.stopped_axes));
        let source = frame_source.or(self.active_source).unwrap_or(ScrollSource::Wheel);
        if pixels != [0.0, 0.0] || value120.is_some() || frame_source.is_some() { self.active_source = Some(source); }
        let all_stopped = stopped_axes.iter().any(|&s| s) && !self.active_axes.iter().any(|&a| a);
        if all_stopped { self.active_source = None; }
        if source == ScrollSource::Wheel { self.active_axes = [false; 2]; }
        let delta = match value120 {
            Some(value120) if source == ScrollSource::Wheel => ScrollDelta::Value120(value120),
            _ => ScrollDelta::Pixels(pixels),
        };
        let phase = if all_stopped { ScrollPhase::End } else { ScrollPhase::Update };
        Some((ScrollMotion { source, delta, phase, host_momentum: false }, time_ns))
    }
}

#[derive(Default)]
struct PendingImeBuffer {
    delete_before: u32,
    delete_after: u32,
    commit: Option<String>,
    preedit: Option<String>,
    preedit_cursor: Option<(i32, i32)>,
}

struct WaylandShellHandle {
    cmd_tx: calloop::channel::Sender<ShellCmd>,
    loop_signal: LoopSignal,
}

impl ShellHandle for WaylandShellHandle {
    fn send(&self, cmd: ShellCmd) {
        let _ = self.cmd_tx.send(cmd);
    }
    fn stop(&self) {
        self.loop_signal.stop();
    }
}

struct WaylandPopupAck(XdgSurface);

impl PopupAck for WaylandPopupAck {
    fn ack(&self, serial: u32, logical: [u32; 2]) {
        self.0
            .set_window_geometry(0, 0, logical[0] as i32, logical[1] as i32);
        if serial != 0 {
            self.0.ack_configure(serial);
        }
    }
}

struct WaylandCompositorPlatform {
    colors: Arc<color_output::ColorOutputs>,
    conn: Connection,
    qh: QueueHandle<ShellState>,
    surface: WlSurface,
    xdg_surface: XdgSurface,
    presentation: Option<WpPresentation>,
    tooltip_surface: WlSurface,
    tooltip_viewport: Option<WpViewport>,
    popup_cleared: calloop::channel::Sender<(PopupSlot, u64)>,
    frame_shadow: Option<Arc<FrameShadow<ShellState>>>,
    launches: Launches,
    activation: Option<XdgActivationV1>,
}

impl CompositorPlatform for WaylandCompositorPlatform {
    fn srgb_description(&self, slot: Option<PopupSlot>) -> Option<ctk_runtime::platform::DescribeSurface> {
        let slot @ PopupSlot::Tooltip = slot?;
        self.colors.prepare(slot, &self.tooltip_surface, &self.qh)
    }

    fn composed_configure_committer(&self) -> Option<Arc<dyn ctk_runtime::platform::CommitConfigure>> {
        let xdg_surface = self.xdg_surface.clone();
        let conn = self.conn.clone();
        let frame_shadow = self.frame_shadow.clone();
        let launches = self.launches.clone();
        let activate = self.activation.clone().map(|activation| {
            let (surface, conn) = (self.surface.clone(), conn.clone());
            Arc::new(move |token| {
                activation.activate(token, &surface);
                let _ = conn.flush();
            }) as Activate
        });
        Some(Arc::new(move |serial, logical| {
            if let Some(shadow) = &frame_shadow { shadow.apply(logical); }
            xdg_surface.set_window_geometry(0, 0, logical[0] as i32, logical[1] as i32);
            if serial != 0 {
                xdg_surface.ack_configure(serial);
            }
            launches.window_maps(&activate);
            let _ = conn.flush();
        }))
    }

    fn composed_presentation_feedback(&self) -> Option<Arc<dyn ctk_runtime::platform::RequestFeedback>> {
        let presentation = self.presentation.clone()?;
        let (surface, qh) = (self.surface.clone(), self.qh.clone());
        Some(Arc::new(move |seq| {
            let _ = presentation.feedback(&surface, &qh, FeedbackTag { seq, popup_slot: None });
        }))
    }

    fn create_popup_surface(
        &self,
        instance: &wgpu::Instance,
        slot: PopupSlot,
    ) -> Result<wgpu::Surface<'static>, String> {
        let PopupSlot::Tooltip = slot;
        let wl_surface = &self.tooltip_surface;
        let raw_display_handle = RawDisplayHandle::Wayland(WaylandDisplayHandle::new(
            NonNull::new(self.conn.backend().display_ptr().cast())
                .ok_or("null Wayland display pointer")?,
        ));
        let raw_window_handle = RawWindowHandle::Wayland(WaylandWindowHandle::new(
            NonNull::new(wl_surface.id().as_ptr().cast())
                .ok_or("null Wayland surface pointer")?,
        ));
        unsafe {
            instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(raw_display_handle),
                    raw_window_handle,
                })
                .map_err(|e| e.to_string())
        }
    }

    fn request_main_frame_callback(&self) {
        let _ = self.surface.frame(&self.qh, ());
    }

    fn set_popup_viewport(
        &self,
        slot: PopupSlot,
        source: (f64, f64, f64, f64),
        dest: (i32, i32),
    ) {
        let PopupSlot::Tooltip = slot;
        if let Some(viewport) = &self.tooltip_viewport {
            viewport.set_source(source.0, source.1, source.2, source.3);
            viewport.set_destination(dest.0, dest.1);
        }
    }

    fn popup_closed(&self, slot: PopupSlot, generation: u64) {
        let PopupSlot::Tooltip = slot;
        self.tooltip_surface.attach(None, 0, 0);
        self.tooltip_surface.commit();
        let _ = self.conn.flush();
        let _ = self.popup_cleared.send((slot, generation));
    }

    fn request_popup_presentation_feedback(&self, slot: PopupSlot, seq: u64) -> bool {
        let PopupSlot::Tooltip = slot;
        let Some(pres) = &self.presentation else {
            return false;
        };
        let _ = pres.feedback(
            &self.tooltip_surface,
            &self.qh,
            FeedbackTag {
                seq,
                popup_slot: Some(slot),
            },
        );
        true
    }

    fn flush_before_main_present(&self) {
        self.flush();
    }

    fn flush_main_commit(&self) {
        self.flush();
    }

    fn flush(&self) {
        let _ = self.conn.flush();
    }
}

pub struct WaylandEmbeddedSurface {
    pub display_ptr: usize,
    pub surface_ptr: usize,
    pub surface_lease: Arc<dyn std::any::Any + Send + Sync>,
    pub screen_extent: Option<[u32; 2]>,
    pub screen_ppi: Option<u32>,
}

pub struct WaylandRuntimePlatform {
    pub launches: Launches,
}

impl RuntimePlatform<WaylandEmbeddedSurface> for WaylandRuntimePlatform {
    fn thread_cpu_ms(&self) -> f64 {
        thread_cpu_ms()
    }

    fn loop_host(&self) -> Arc<dyn LoopHost> {
        ctk_runtime::linux::loop_host()
    }

    fn accessibility_factory(&self) -> AccessibilityFactory {
        Box::new(|initial, on_action, on_activate| {
            Box::new(AccessibilityBridge::new_lazy(initial, on_action, on_activate))
        })
    }

    fn spawn_shell(
        self: Box<Self>,
        config: ShellLaunchConfig,
        shared: Arc<RuntimeCore>,
        comp_tx: CompSender,
        ui_tx: ShellUiSender,
    ) -> Result<SpawnedShell<WaylandEmbeddedSurface>, String> {
        spawn_shell_thread(config, self.launches, shared, comp_tx, ui_tx)
    }
}

#[path = "color_feedback.rs"]
mod color_feedback;
#[path = "color_output.rs"]
mod color_output;
#[path = "data_device.rs"]
mod data_device;

struct ShellState {
    color_feedback: color_feedback::ColorFeedback,
    services: Arc<crate::services::WaylandServices>,
    data: Option<data_device::DataDevice>,
    primary: Option<data_device::PrimarySelection>,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
    router: InputRouter,
    content_sink: Option<Arc<dyn ContentEventSink>>,
    pointer_clock: WaylandEventClock,
    scroll_frame: ScrollFrame,
    touch_clock: WaylandEventClock,
    keyboard_clock: WaylandEventClock,
    qh: QueueHandle<ShellState>,
    wl_compositor: WlCompositor,
    shm: Option<WlShm>,
    shm_cursor_pool: Option<ShmCursorPool>,
    frame_shadow: Option<Arc<FrameShadow<ShellState>>>,
    frame_pointer: Option<FramePointer>,
    conventions: ctk::WindowConventions,
    wm_base: XdgWmBase,
    surface: WlSurface,
    xdg_surface: XdgSurface,
    xdg_toplevel: XdgToplevel,
    tooltip_surface: WlSurface,
    tooltip_viewport: Option<WpViewport>,
    popups: WaylandPopupSlots<XdgSurface, XdgPopup>,
    seat: Option<WlSeat>,
    pointer: Option<WlPointer>,
    touch: Option<WlTouch>,
    keyboard: Option<WlKeyboard>,
    pinch: Option<ZwpPointerGesturePinchV1>,
    pinch_active: bool,
    tablet_manager: Option<ZwpTabletManagerV2>,
    tablet_seat: Option<ZwpTabletSeatV2>,
    pointer_gestures: Option<ZwpPointerGesturesV1>,
    text_input_manager: Option<ZwpTextInputManagerV3>,
    text_input: Option<ZwpTextInputV3>,
    cursor_shape_manager: Option<WpCursorShapeManagerV1>,
    cursor_shape_device: Option<WpCursorShapeDeviceV1>,
    fractional_scale: Option<WpFractionalScaleV1>,
    presentation_monotonic: bool,
    tablet: TabletRegistry,
    xkb_context: xkb::Context,
    xkb_state: Option<xkb::State>,
    compose: crate::text_input::Compose,
    composed_keys: ctk_runtime::ime::ComposedKeys,
    key_repeat: Option<ctk::KeyRepeat>,
    cached_modifiers: KeyModifiers,
    ime_entered: bool,
    ime_enabled_sent: bool,
    ime_show_pending: bool,
    ime: ImeComposer,
    ime_commit_serial: u32,
    ime_ignore_before: u32,
    ime_reset_sent: u64,
    pending_ime: PendingImeBuffer,
    serials: InputSerials,
    desired_cursor: ctk::CursorDecision,
    pointer_cursor: CursorApplyTracker,
    pointer_cursor_surface: Option<WlSurface>,
    tablet_cursors: HashMap<ObjectId, TabletToolCursor>,
    logical_size: [u32; 2],
    floating_logical_size: [u32; 2],
    configure_bounds: Option<[u32; 2]>,
    pending_size: Option<[u32; 2]>,
    pending_maximized: bool,
    pending_fullscreen: bool,
    pending_tiled: TiledEdges,
    pending_capabilities: WindowCapabilities,
    pending_activated: bool,
    pending_resizing: bool,
    scale: f64,
    has_fractional_scale: bool,
    refresh_hz: f64,
    output_extent: Option<[u32; 2]>,
    output_logical: Option<[u32; 2]>,
    output_width_mm: i32,
    running: bool,
    pending_close_request: bool,
    loop_signal: LoopSignal,
}

impl ShellState {
    fn framed_window(&self) -> Option<[u32; 2]> {
        self.frame_shadow.as_ref()?.shown_window()
    }

    fn resize_edge_at(&self, pos: [f32; 2]) -> Option<ResizeEdge> {
        resize_edge_for_layout(&self.shared.shell.layout.load(), pos, self.framed_window())
    }

    fn refresh_modifiers(&mut self) {
        self.cached_modifiers = match self.xkb_state.as_ref() {
            Some(kb) => KeyModifiers {
                ctrl: kb.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE),
                shift: kb.mod_name_is_active(xkb::MOD_NAME_SHIFT, xkb::STATE_MODS_EFFECTIVE),
                alt: kb.mod_name_is_active(xkb::MOD_NAME_ALT, xkb::STATE_MODS_EFFECTIVE),
                logo: kb.mod_name_is_active(xkb::MOD_NAME_LOGO, xkb::STATE_MODS_EFFECTIVE),
                ..KeyModifiers::default()
            },
            None => KeyModifiers::default(),
        };
    }

    fn current_modifiers(&self) -> KeyModifiers {
        self.cached_modifiers
    }

    fn apply_pointer_cursor(&mut self, conn: &Connection) {
        let Some(pointer) = self.pointer.as_ref() else {
            return;
        };
        let on_menu = self.frame_pointer.is_none() && self.router.has_active_menu();
        let consuming_popup = self.router.has_consuming_popup();
        let resize_edge = match self.frame_pointer {
            _ if consuming_popup || self.router.has_pointer_capture() => None,
            Some(frame) => self.resize_edge_at(self.frame_position(Some(frame.slice), frame.local)),
            None => self.resize_edge_at(self.router.pointer_logical()),
        };
        let next = resolve_effective_cursor(on_menu, resize_edge, self.desired_cursor.for_device(ctk::CursorDevice::Pointer));
        let mut target = WaylandPointerCursorTarget {
            pointer,
            shape_device: self.cursor_shape_device.as_ref(),
            compositor: &self.wl_compositor,
            shm: self.shm.as_ref(),
            shm_pool: &mut self.shm_cursor_pool,
            cursor_surface: &mut self.pointer_cursor_surface,
            qh: &self.qh,
        };
        if let Some(receipt) = self.pointer_cursor.apply(next, &mut target) {
            *self.shared.telemetry.current_cursor.lock().unwrap() = receipt.icon;
            let _ = conn.flush();
        }
    }

    fn seat_id(&self) -> u32 {
        self.seat.as_ref().map_or(0, |s| s.id().protocol_id())
    }

    fn frame_slice(&self, surface: &WlSurface) -> Option<usize> {
        self.frame_shadow.as_ref()?.slice_of(surface)
    }

    fn frame_position(&self, slice: Option<usize>, local: [f32; 2]) -> [f32; 2] {
        self.frame_shadow.as_ref().zip(slice).map_or(local, |(shadow, slice)| shadow.window_position(slice, local))
    }

    fn apply_tablet_cursors(&mut self, conn: &Connection) {
        let layout = self.shared.shell.layout.load();
        let frame = self.framed_window();
        let mut last_applied = None;
        let on_menu = self.router.has_active_menu();
        let consuming_popup = self.router.has_consuming_popup();
        for (id, tc) in &mut self.tablet_cursors {
            let Some(tool) = self.tablet.tools.get(id) else { continue };
            let resize_edge = if consuming_popup {
                None
            } else {
                tool.hover_position().and_then(|pos| resize_edge_for_layout(&layout, pos, frame))
            };
            let desired = self.desired_cursor.for_device(ctk::CursorDevice::Pen(tool.device_id));
            let next = resolve_effective_cursor(on_menu && tool.surface.frame_slice().is_none(), resize_edge, desired);
            let mut target = WaylandTabletCursorTarget {
                tool: &tc.proxy,
                shape_device: tc.shape_device.as_ref(),
                compositor: &self.wl_compositor,
                shm: self.shm.as_ref(),
                shm_pool: &mut self.shm_cursor_pool,
                cursor_surface: &mut tc.cursor_surface,
                qh: &self.qh,
            };
            if let Some(receipt) = tc.tracker.apply(next, &mut target) {
                last_applied = Some(receipt.icon);
            }
        }
        if let Some(icon) = last_applied {
            *self.shared.telemetry.current_cursor.lock().unwrap() = icon;
            let _ = conn.flush();
        }
    }

    fn bind_content_sink(&mut self, sink: Arc<dyn ContentEventSink>) {
        if std::mem::take(&mut self.pending_close_request) {
            sink.on_content_event(RoutedContentEvent::RequestClose(CloseKind::Request));
        }
        self.content_sink = Some(sink);
        if self.shared.shell.layout.load().configured { self.notify_content_geometry(); }
    }

    fn request_close(&mut self) {
        if let Some(sink) = &self.content_sink {
            sink.on_content_event(RoutedContentEvent::RequestClose(CloseKind::Request));
        } else {
            self.pending_close_request = true;
        }
    }

    fn notify_content_geometry(&self) {
        if let Some(sink) = &self.content_sink {
            sink.on_content_event(RoutedContentEvent::ContentGeometry { layout: self.shared.shell.layout.load_full() });
        }
    }

    fn close_window(&mut self, conn: &Connection) {
        self.close_all_popups(conn, false);
        self.running = false;
        self.shared.telemetry.closed.close();
        self.loop_signal.stop();
    }

    fn route_scroll_frame(&mut self, conn: &Connection) {
        let Some((motion, time_ns)) = self.scroll_frame.take() else { return };
        let input = RouterInput::Scroll {
            position_logical: None,
            scale: self.scale as f32,
            motion,
            modifiers: self.current_modifiers(),
            time_ns,
        };
        self.route_input(input, conn);
    }

    fn cancel_ui_captures(&mut self, now_ns: u64) {
        if self.router.pointer_captured_by_ui() {
            self.serials.clear_pointer_primary();
        }
        let (touch_slots, pen_tools) = self.router.cancel_ui_captures(now_ns);
        for slot in touch_slots {
            self.serials.clear_touch_down(slot);
        }
        for tool_id in pen_tools {
            self.serials.clear_pen_down(tool_id);
        }
    }

    fn start_interactive_resize(
        &mut self,
        edge: ResizeEdge,
        serial: u32,
        event_ns: u64,
        conn: &Connection,
    ) -> bool {
        let Some(seat) = self.seat.clone() else {
            return false;
        };
        self.router.note_ui_input(event_ns);
        self.cancel_ui_captures(event_ns);
        self.xdg_toplevel.resize(&seat, serial, edge);
        let _ = conn.flush();
        true
    }

    fn with_router<R>(&mut self, _conn: &Connection, route: impl FnOnce(&mut InputRouter, &mut dyn FnMut(RouterAction)) -> R) -> R {
        let sink = self.content_sink.as_ref();
        route(&mut self.router, &mut |action| {
            dispatch_content_action(sink, action);
        })
    }

    fn route_input(&mut self, input: RouterInput, conn: &Connection) {
        self.with_router(conn, |router, emit| router.handle(input, emit));
    }

    fn commit_pen_frame(&mut self, tid: &ObjectId, event_ms: u32, conn: &Connection) {
        let now = monotonic_ns();
        let scale = self.scale as f32;
        let Some(committed) = self.tablet.commit_frame(tid, [0.0, 0.0], scale, event_ms, now) else { return };
        let tool_id = committed.device_id;
        let pen_secondary_serial = committed
            .button_serials
            .iter()
            .rev()
            .find_map(|&(btn, pressed, serial)| {
                (pressed && (btn == 332 || btn == 273)).then_some(serial)
            });
        if committed.surface.frame_slice().is_some() {
            let position = committed.logical_position;
            if self.router.has_consuming_popup() {
                if committed.down_serial.or(pen_secondary_serial).is_some() {
                    self.try_secondary_click(PointerSource::Pen { tool_id }, Some(position), self.current_modifiers(), now, conn);
                }
            } else if let (Some(serial), Some(edge)) = (committed.down_serial, self.resize_edge_at(position)) {
                self.end_touch_frame(conn);
                self.start_interactive_resize(edge, serial, now, conn);
                return;
            }
            self.apply_tablet_cursors(conn);
            return;
        }
        if let Some(batch) = committed.batch {
            self.end_touch_frame(conn);
            let phase = batch.last().phase;
            if phase == PenPhase::Down
                && !self.router.has_consuming_popup()
                && let (Some(edge), Some(serial)) = (
                    self.resize_edge_at(committed.logical_position),
                    committed.down_serial,
                )
                && self.start_interactive_resize(edge, serial, now, conn)
            {
                self.router.capture_pen_for_ui(tool_id);
                return;
            }
            let press_grant = if phase == PenPhase::Down
                && !self.router.has_consuming_popup()
                && self.router.hits_ui(committed.logical_position, ctk_scene::HitPointerKind::Pen)
            {
                let seat_id = self.seat_id();
                committed
                    .down_serial
                    .map(|s| self.serials.record_pen_down(seat_id, tool_id, s))
            } else {
                None
            };
            let modifiers = self.current_modifiers();
            let sink = self.content_sink.as_ref();
            let mut deliver_to_content = false;
            let contact = ContactInput { batch, scale, modifiers, press_grant };
            self.router.handle(RouterInput::Contact(contact), |action| {
                deliver_to_content |= matches!(action, RouterAction::ContentContact { .. });
                dispatch_content_action(sink, action);
            });
            if phase == PenPhase::Hover {
                self.apply_tablet_cursors(conn);
            }
            if !deliver_to_content {
                if let Some(serial) = pen_secondary_serial
                    && self.try_secondary_click(
                        PointerSource::Pen { tool_id },
                        Some(committed.logical_position),
                        modifiers,
                        now,
                        conn,
                    )
                {
                    self.serials.record_pen_secondary(serial);
                }
                if matches!(phase, PenPhase::Up | PenPhase::Cancel) {
                    self.serials.clear_pen_down(tool_id);
                }
            }
        } else if committed.left {
            self.serials.clear_pen_down(tool_id);
            let sink = self.content_sink.as_ref();
            self.router.handle(RouterInput::ContactLeave { contact: tool_id, time_ns: now }, |action| {
                dispatch_content_action(sink, action);
            });
        } else if let Some(serial) = pen_secondary_serial {
            let modifiers = self.current_modifiers();
            if self.try_secondary_click(
                PointerSource::Pen { tool_id },
                Some(committed.logical_position),
                modifiers,
                now,
                conn,
            ) {
                self.serials.record_pen_secondary(serial);
            }
        }
    }

    fn end_dispatch_batch(&mut self, conn: &Connection) {
        self.end_touch_frame(conn);
        self.route_input(RouterInput::Tick { time_ns: monotonic_ns() }, conn);
        let receipt_ms = (monotonic_ns() / 1_000_000) as u32;
        for tool in self.tablet.unframed_tools() {
            self.commit_pen_frame(&tool, receipt_ms, conn);
        }
        if self.scroll_frame.time_ns.is_some() {
            self.route_scroll_frame(conn);
        }
    }

    fn end_touch_frame(&mut self, conn: &Connection) {
        self.route_input(RouterInput::TouchFrame, conn);
    }

    fn try_secondary_click(
        &mut self,
        source: PointerSource,
        position_logical: Option<[f32; 2]>,
        modifiers: KeyModifiers,
        input_ns: u64,
        conn: &Connection,
    ) -> bool {
        self.with_router(conn, |router, emit| router.try_secondary_click(source, position_logical, modifiers, input_ns, emit))
    }

    fn update_layout(&self, configured: bool, advance: bool) {
        let prev = self.shared.shell.layout.load();
        let geometry_epoch = if advance { prev.geometry_epoch.wrapping_add(1).max(1) } else { prev.geometry_epoch };
        let mut layout = ShellLayout {
            geometry_epoch,
            size: ctk_runtime::state::SurfaceSize::Logical(self.logical_size),
            scale: self.scale,
            refresh_hz: self.refresh_hz,
            maximized: self.pending_maximized,
            fullscreen: self.pending_fullscreen,
            tiled: self.pending_tiled,
            capabilities: self.pending_capabilities,
            double_click: ctk::DoubleClickPolicy::default(),
            activated: self.pending_activated,
            configured,
            conventions: self.conventions,
            ..ShellLayout::default()
        };
        layout.turned_at = layout.next_turned_at(&prev).1;
        self.shared.shell.layout.store(Arc::new(layout));
        if let Some(shadow) = &self.frame_shadow {
            if let Some(shm) = &self.shm { shadow.prepare_scale(shm, self.scale); }
            let visible = !self.pending_maximized && !self.pending_fullscreen;
            shadow.set_window_state(visible, self.pending_activated, self.pending_tiled);
        }
    }

    fn send_configure(&self, serial: u32, resizing: bool, input_ns: u64) {
        let layout = self.shared.shell.layout.load();
        let configure = ctk_runtime::state::SurfaceConfigure::from_layout(&layout, serial, resizing, input_ns);
        let _ = self.comp_tx.send(CompMsg::Configure(configure));
        self.ui_tx.send(ShellUiMsg::Viewport(configure));
        self.notify_content_geometry();
    }

    fn close_popup(&mut self, slot: PopupSlot, conn: &Connection, notify_ui: bool) {
        self.close_popup_if_generation(slot, None, conn, notify_ui);
    }

    fn close_popup_if_generation(
        &mut self,
        slot: PopupSlot,
        expected_generation: Option<u64>,
        conn: &Connection,
        notify_ui: bool,
    ) {
        let telemetry = Arc::clone(&self.shared.telemetry);
        let mut backend = WaylandPopupBackend {
            compositor: &self.wl_compositor,
            wm_base: &self.wm_base,
            qh: &self.qh,
            parent_xdg: &self.xdg_surface,
            tooltip_surface: &self.tooltip_surface,
            conn,
        };
        self.popups.close_if_generation(
            slot,
            expected_generation,
            notify_ui,
            &self.comp_tx,
            &self.ui_tx,
            |PopupSlot::Tooltip, mapped| telemetry.tooltip_popup_mapped.store(mapped, Ordering::Release),
            &mut backend,
        );
    }

    fn popup_cleared(&mut self, slot: PopupSlot, generation: u64, conn: &Connection) {
        let configured = self.shared.shell.layout.load().configured;
        let telemetry = Arc::clone(&self.shared.telemetry);
        let mut backend = WaylandPopupBackend {
            compositor: &self.wl_compositor,
            wm_base: &self.wm_base,
            qh: &self.qh,
            parent_xdg: &self.xdg_surface,
            tooltip_surface: &self.tooltip_surface,
            conn,
        };
        self.popups.on_popup_cleared(
            slot,
            generation,
            configured,
            &self.comp_tx,
            &self.ui_tx,
            |PopupSlot::Tooltip, mapped| telemetry.tooltip_popup_mapped.store(mapped, Ordering::Release),
            &mut backend,
        );
    }

    fn close_all_popups(&mut self, conn: &Connection, notify_ui: bool) {
        self.close_popup(PopupSlot::Tooltip, conn, notify_ui);
    }

    fn open_popup(&mut self, spec: PopupOpenSpec, conn: &Connection) {
        let configured = self.shared.shell.layout.load().configured;
        let telemetry = Arc::clone(&self.shared.telemetry);
        let mut backend = WaylandPopupBackend {
            compositor: &self.wl_compositor,
            wm_base: &self.wm_base,
            qh: &self.qh,
            parent_xdg: &self.xdg_surface,
            tooltip_surface: &self.tooltip_surface,
            conn,
        };
        self.popups.open_popup(
            spec,
            configured,
            &self.comp_tx,
            &self.ui_tx,
            |PopupSlot::Tooltip, mapped| telemetry.tooltip_popup_mapped.store(mapped, Ordering::Release),
            &mut backend,
        );
    }

    fn ime_commit(&mut self, ti: &ZwpTextInputV3) {
        ti.commit();
        self.ime_commit_serial = self.ime_commit_serial.wrapping_add(1);
    }

    fn sync_text_input(&mut self, conn: &Connection) {
        if !self.ime_entered {
            return;
        }
        let Some(ti) = self.text_input.clone() else {
            return;
        };
        let enabled = self.ime.state().enabled;
        let reset_seq = self.ime.state().reset_seq;
        if enabled {
            let reset = reset_seq != self.ime_reset_sent;
            if reset {
                self.ime_reset_sent = reset_seq;
                if self.ime_enabled_sent {
                    ti.disable();
                    self.ime_commit(&ti);
                    self.ime_enabled_sent = false;
                }
            }
            let need_enable = !self.ime_enabled_sent;
            let show = std::mem::take(&mut self.ime_show_pending);
            let desired = self.ime.state();
            let (hint, purpose) = crate::text_input::content_type(desired.purpose);
            let (text, cursor, anchor) = crate::text_input::surrounding_window(&desired.surrounding_text, desired.cursor_byte as usize, desired.anchor_byte as usize);
            let text = text.to_owned();
            let r = desired.cursor_rect;
            for _ in 0..if need_enable && show { 2 } else { 1 } {
                if need_enable || show {
                    ti.enable();
                }
                ti.set_content_type(hint, purpose);
                ti.set_surrounding_text(text.clone(), cursor, anchor);
                ti.set_cursor_rectangle(
                    r.x.round() as i32,
                    r.y.round() as i32,
                    r.width.round().max(1.0) as i32,
                    r.height.round().max(1.0) as i32,
                );
                self.ime_commit(&ti);
            }
            self.ime_enabled_sent = true;
            if reset {
                self.ime_ignore_before = self.ime_commit_serial;
            }
            let _ = conn.flush();
        } else if self.ime_enabled_sent {
            self.ime_reset_sent = reset_seq;
            ti.disable();
            self.ime_commit(&ti);
            self.ime_ignore_before = self.ime_commit_serial;
            self.ime_enabled_sent = false;
            let _ = conn.flush();
        }
    }

    fn handle_cmd(&mut self, cmd: ShellCmd, conn: &Connection) {
        match cmd {
            ShellCmd::Minimize => {
                if self.pending_capabilities.minimize {
                    self.xdg_toplevel.set_minimized();
                    let _ = conn.flush();
                }
            }
            ShellCmd::Maximize => {
                if self.pending_capabilities.maximize {
                    self.xdg_toplevel.set_maximized();
                    let _ = conn.flush();
                }
            }
            ShellCmd::Unmaximize => {
                if self.pending_capabilities.maximize {
                    self.xdg_toplevel.unset_maximized();
                    let _ = conn.flush();
                }
            }
            ShellCmd::ToggleMaximize => {
                if self.pending_capabilities.maximize {
                    if self.pending_maximized {
                        self.xdg_toplevel.unset_maximized();
                    } else {
                        self.xdg_toplevel.set_maximized();
                    }
                    let _ = conn.flush();
                }
            }
            ShellCmd::SetFullscreen(fullscreen) => {
                if fullscreen {
                    self.xdg_toplevel.set_fullscreen(None);
                } else {
                    self.xdg_toplevel.unset_fullscreen();
                }
                let _ = conn.flush();
            }
            ShellCmd::StartMove(grant) => {
                let seat_id = self.seat_id();
                if let (Some(seat), Some(serial)) = (
                    self.seat.clone(),
                    self.serials.consume_move_grant(seat_id, grant),
                ) {
                    let now = monotonic_ns();
                    self.cancel_ui_captures(now);
                    self.xdg_toplevel._move(&seat, serial);
                    let _ = conn.flush();
                }
            }
            ShellCmd::ShowWindowMenu(pos) => {
                if self.pending_capabilities.window_menu
                    && let (Some(seat), Some(serial)) =
                        (&self.seat, self.serials.window_menu_serial())
                {
                    self.xdg_toplevel.show_window_menu(
                        seat,
                        serial,
                        pos[0].round() as i32,
                        pos[1].round() as i32,
                    );
                    let _ = conn.flush();
                }
            }
            ShellCmd::SetLogicalSize(size) => {
                self.logical_size = [size[0].max(280), size[1].max(280)];
                if !self.pending_maximized
                    && !self.pending_fullscreen
                    && !self.pending_tiled.any()
                {
                    self.floating_logical_size = self.logical_size;
                }
                self.update_layout(true, true);
                self.send_configure(0, false, monotonic_ns());
                let _ = conn.flush();
            }
            ShellCmd::SetTitle(title) => {
                self.xdg_toplevel.set_title(title.text);
                let _ = conn.flush();
            }
            ShellCmd::SetUnsavedWork(_) => {}
            ShellCmd::SetCursor(decision) => {
                self.desired_cursor = decision;
                self.apply_pointer_cursor(conn);
                self.apply_tablet_cursors(conn);
            }
            ShellCmd::OpenPopup(spec) => {
                self.open_popup(spec, conn);
            }
            ShellCmd::ClosePopup { slot, generation } => {
                self.close_popup_if_generation(slot, Some(generation), conn, false);
            }
            ShellCmd::SetImeState(ime) => {
                match self.ime.set_state(ime).keyboard {
                    Some(KeyboardRequest::Show) => self.ime_show_pending = true,
                    Some(KeyboardRequest::Hide) => self.ime_show_pending = false,
                    None => {}
                }
                self.sync_text_input(conn);
            }
            ShellCmd::RequestClose => {
                self.request_close();
            }
            ShellCmd::BackUnhandled
            | ShellCmd::SetBackNavigable(_)
            | ShellCmd::SetSystemGestureExclusions(_)
            | ShellCmd::SetSystemBars(_) => {}
            ShellCmd::CloseWindow => {
                self.close_window(conn);
            }
        }
    }
}

fn spawn_shell_thread(
    config: ShellLaunchConfig,
    launches: Launches,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
) -> Result<SpawnedShell<WaylandEmbeddedSurface>, String> {
    let (ready_tx, ready_rx) = mpsc::channel();
    let (content_bind_tx, content_bind_rx) = mpsc::channel::<Arc<dyn ContentEventSink>>();

    let thread = std::thread::Builder::new()
        .name("ctk-shell".into())
        .spawn(move || {
            let result = Connection::connect_to_env().map_err(|err| err.to_string()).and_then(|conn| {
                run_shell(conn, config, launches, shared, comp_tx, ui_tx, ready_tx, content_bind_rx)
            });
            if let Err(err) = result {
                eprintln!("ctk-shell error: {err}");
            }
        })
        .map_err(|e| e.to_string())?;

    let ready = ready_rx
        .recv()
        .map_err(|_| "ctk-shell exited before initialization".to_string())??;
    Ok((ready, content_bind_tx, Box::new(thread)))
}

#[allow(clippy::too_many_arguments)]
fn run_shell(
    conn: Connection,
    config: ShellLaunchConfig,
    launches: Launches,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
    ready_tx: mpsc::Sender<Result<ShellReady<WaylandEmbeddedSurface>, String>>,
    content_bind_rx: mpsc::Receiver<Arc<dyn ContentEventSink>>,
) -> Result<(), String> {
    let (globals, event_queue) = registry_queue_init::<ShellState>(&conn).map_err(|e| e.to_string())?;
    let qh = event_queue.handle();

    let wl_compositor: WlCompositor = globals
        .bind(&qh, 4..=6, ())
        .or_else(|_| globals.bind(&qh, 1..=3, ()))
        .map_err(|e| e.to_string())?;
    let shm: Option<WlShm> = globals
        .bind(&qh, 1..=2, ())
        .or_else(|_| globals.bind(&qh, 1..=1, ()))
        .ok();
    let wm_base: XdgWmBase = globals
        .bind(&qh, 1..=6, ())
        .map_err(|e| e.to_string())?;
    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
    let subcompositor: Option<WlSubcompositor> = globals.bind(&qh, 1..=1, ()).ok();
    let fractional_mgr: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let presentation: Option<WpPresentation> = globals.bind(&qh, 1..=1, ()).ok();
    let activation: Option<XdgActivationV1> = globals.bind(&qh, 1..=1, ()).ok();
    let tablet_manager: Option<ZwpTabletManagerV2> = globals.bind(&qh, 1..=1, ()).ok();
    let pointer_gestures: Option<ZwpPointerGesturesV1> = globals.bind(&qh, 1..=3, ()).ok();
    let text_input_manager: Option<ZwpTextInputManagerV3> = globals.bind(&qh, 1..=1, ()).ok();
    let cursor_shape_manager: Option<WpCursorShapeManagerV1> = globals.bind(&qh, 1..=2, ()).ok();
    let seat: Option<WlSeat> = globals
        .bind(&qh, 5..=9, ())
        .or_else(|_| globals.bind(&qh, 1..=4, ()))
        .ok();
    let outputs: Vec<WlOutput> = globals.contents().with_list(|list| {
        list.iter()
            .filter(|g| g.interface == "wl_output")
            .map(|g| {
                globals
                    .registry()
                    .bind::<WlOutput, _, _>(g.name, g.version.min(4), &qh, ())
            })
            .collect()
    });
    let _logical_outputs: Vec<ZxdgOutputV1> = globals.bind::<ZxdgOutputManagerV1, _, _>(&qh, 1..=3, ()).ok()
        .map(|manager| outputs.iter().map(|output| manager.get_xdg_output(output, &qh, ())).collect())
        .unwrap_or_default();

    let _color_manager = globals.bind::<color_feedback::ColorManager, _, _>(&qh, 1..=3, ()).ok();
    let mut event_queue = event_queue;
    let surface = wl_compositor.create_surface(&qh, ());
    let tooltip_surface = wl_compositor.create_surface(&qh, PopupSlot::Tooltip);
    let tooltip_viewport = viewporter
        .as_ref()
        .map(|vp| vp.get_viewport(&tooltip_surface, &qh, ()));
    let fractional_scale = fractional_mgr
        .as_ref()
        .map(|mgr| mgr.get_fractional_scale(&surface, &qh, ()));
    let xdg_surface = wm_base.get_xdg_surface(&surface, &qh, ());
    let xdg_toplevel = xdg_surface.get_toplevel(&qh, ());
    let conventions = desktop_conventions(&globals.contents().with_list(|list| list.iter().map(|global| global.interface.clone()).collect::<Vec<_>>()));
    let frame_shadow = match (&subcompositor, &viewporter, &shm) {
        (Some(subcompositor), Some(viewporter), Some(_)) => {
            Some(Arc::new(FrameShadow::new(&wl_compositor, subcompositor, viewporter, &surface, &qh, conventions.corner_radius as u32)))
        }
        _ => None,
    };
    let _export = globals.bind::<ZxdgExporterV2, _, _>(&qh, 1..=1, ()).ok()
        .map(|exporter| exporter.export_toplevel(&surface, &qh, ()));
    xdg_toplevel.set_title(config.title);
    xdg_toplevel.set_app_id(config.app_id);
    xdg_toplevel.set_min_size(config.min_size[0] as i32, config.min_size[1] as i32);

    let tablet_seat = seat
        .as_ref()
        .zip(tablet_manager.as_ref())
        .map(|(s, mgr)| mgr.get_tablet_seat(s, &qh, ()));
    let text_input = seat
        .as_ref()
        .zip(text_input_manager.as_ref())
        .map(|(s, mgr)| mgr.get_text_input(s, &qh, ()));
    let data = seat.as_ref().zip(globals.bind::<WlDataDeviceManager, _, _>(&qh, 1..=3, ()).ok())
        .map(|(seat, manager)| data_device::DataDevice::new(manager, seat, &qh));
    let primary = seat.as_ref().zip(globals.bind::<ZwpPrimarySelectionDeviceManagerV1, _, _>(&qh, 1..=1, ()).ok())
        .map(|(seat, manager)| data_device::PrimarySelection::new(manager, seat, &qh));

    let mut event_loop: EventLoop<ShellState> =
        EventLoop::try_new().map_err(|e| e.to_string())?;
    let loop_handle: LoopHandle<ShellState> = event_loop.handle();
    let loop_signal = event_loop.get_signal();

    let (cmd_tx, cmd_rx) = calloop::channel::channel::<ShellCmd>();
    let conn_for_cmd = conn.clone();
    loop_handle
        .insert_source(cmd_rx, move |event, _, state| {
            if let ChannelEvent::Msg(cmd) = event {
                state.handle_cmd(cmd, &conn_for_cmd);
            }
        })
        .map_err(|e| e.to_string())?;
    let (popup_cleared, popup_cleared_rx) = calloop::channel::channel::<(PopupSlot, u64)>();
    let conn_for_popups = conn.clone();
    loop_handle
        .insert_source(popup_cleared_rx, move |event, _, state| {
            if let ChannelEvent::Msg((slot, generation)) = event {
                state.popup_cleared(slot, generation, &conn_for_popups);
            }
        })
        .map_err(|e| e.to_string())?;
    let (data_tx, data_rx) = calloop::channel::channel::<crate::services::DataRequest>();
    let conn_for_data = conn.clone();
    loop_handle
        .insert_source(data_rx, move |event, _, state| {
            if let ChannelEvent::Msg(request) = event {
                state.serve_data(request, &conn_for_data);
            }
        })
        .map_err(|e| e.to_string())?;

    let display_ptr = conn.backend().display_ptr() as usize;
    let surface_ptr = surface.id().as_ptr() as usize;

    let colors = Arc::new(color_output::ColorOutputs::default());
    let compositor = Box::new(WaylandCompositorPlatform {
        colors: colors.clone(),
        conn: conn.clone(),
        qh: qh.clone(),
        surface: surface.clone(),
        xdg_surface: xdg_surface.clone(),
        presentation,
        tooltip_surface: tooltip_surface.clone(),
        tooltip_viewport: tooltip_viewport.clone(),
        popup_cleared,
        frame_shadow: frame_shadow.clone(),
        launches,
        activation,
    });

    let router = InputRouter::new(shared.clone(), comp_tx.clone(), ui_tx.clone());
    let initial_size = config.initial_size;
    let xkb_context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let mut state = ShellState {
        color_feedback: color_feedback::ColorFeedback::new(colors),
        services: Arc::new(crate::services::WaylandServices::new(data_tx)),
        data,
        primary,
        shared,
        comp_tx,
        ui_tx,
        router,
        pointer_clock: Default::default(),
        scroll_frame: ScrollFrame::default(),
        touch_clock: Default::default(),
        keyboard_clock: Default::default(),
        content_sink: None,
        qh: qh.clone(),
        wl_compositor,
        shm,
        shm_cursor_pool: None,
        frame_shadow,
        frame_pointer: None,
        conventions,
        wm_base,
        surface: surface.clone(),
        xdg_surface,
        xdg_toplevel,
        tooltip_surface,
        tooltip_viewport,
        popups: WaylandPopupSlots::default(),
        seat,
        pointer: None,
        touch: None,
        keyboard: None,
        pinch: None,
        pinch_active: false,
        tablet_manager,
        tablet_seat,
        pointer_gestures,
        text_input_manager,
        text_input,
        cursor_shape_manager,
        cursor_shape_device: None,
        fractional_scale,
        presentation_monotonic: false,
        tablet: TabletRegistry::default(),
        compose: crate::text_input::Compose::from_locale(&xkb_context),
        composed_keys: ctk_runtime::ime::ComposedKeys::default(),
        xkb_context,
        xkb_state: None,
        key_repeat: None,
        cached_modifiers: KeyModifiers::default(),
        ime_entered: false,
        ime_enabled_sent: false,
        ime_show_pending: false,
        ime: ImeComposer::default(),
        ime_commit_serial: 0,
        ime_ignore_before: 0,
        ime_reset_sent: 0,
        pending_ime: PendingImeBuffer::default(),
        serials: InputSerials::default(),
        desired_cursor: ctk::CursorDecision::uniform(CursorIcon::Default),
        pointer_cursor: CursorApplyTracker::default(),
        pointer_cursor_surface: None,
        tablet_cursors: HashMap::new(),
        logical_size: initial_size,
        floating_logical_size: [initial_size[0].max(280), initial_size[1].max(280)],
        configure_bounds: None,
        pending_size: None,
        pending_maximized: false,
        pending_fullscreen: false,
        pending_tiled: TiledEdges::default(),
        pending_capabilities: WindowCapabilities::default(),
        pending_activated: false,
        pending_resizing: false,
        scale: 1.0,
        has_fractional_scale: false,
        refresh_hz: 60.0,
        output_extent: None,
        output_logical: None,
        output_width_mm: 0,
        running: true,
        pending_close_request: false,
        loop_signal: loop_signal.clone(),
    };

    let _ = event_queue.roundtrip(&mut state);
    while state.color_feedback.srgb_request.is_some() && event_queue.blocking_dispatch(&mut state).is_ok() {}
    let screen_extent = state.output_extent;
    let screen_ppi = screen_extent.and_then(|extent| {
        (state.output_width_mm > 0).then(|| {
            (f64::from(extent[0]) / (f64::from(state.output_width_mm) / 25.4)).round() as u32
        })
    });
    let initial_scale = state.scale;

    if state.output_logical.is_some_and(|area| initial_size[0] >= area[0] && initial_size[1] >= area[1]) {
        state.xdg_toplevel.set_maximized();
    }
    state.surface.commit();
    let _ = conn.flush();

    WaylandSource::new(conn.clone(), event_queue)
        .insert(loop_handle)
        .map_err(|e| e.to_string())?;

    let _ = ready_tx.send(Ok(ShellReady {
        embedded: WaylandEmbeddedSurface {
            display_ptr,
            surface_ptr,
            surface_lease: Arc::new(surface),
            screen_extent,
            screen_ppi,
        },
        compositor,
        shell: Arc::new(WaylandShellHandle {
            cmd_tx,
            loop_signal,
        }),
        services: state.services.clone(),
        initial_scale,
        form_factor: ctk_runtime::platform::FormFactor::Desktop,
    }));

    match content_bind_rx.recv() {
        Ok(sink) => state.bind_content_sink(sink),
        Err(_) => state.running = false,
    }

    let mut failure = None;
    while state.running && failure.is_none() {
        let timeout = state.router.next_deadline_ns()
            .map(|due| std::time::Duration::from_nanos(due.saturating_sub(monotonic_ns())));
        let dispatched = event_loop.dispatch(timeout, &mut state);
        state.end_dispatch_batch(&conn);
        failure = match dispatched {
            Err(err) => Some(format!("dispatch: {err}")),
            Ok(()) => match conn.flush() {
                Err(WaylandError::Io(err)) if err.kind() == std::io::ErrorKind::WouldBlock => None,
                result => result.err().map(|err| err.to_string()),
            },
        };
    }
    if failure.is_some() {
        state.shared.telemetry.closed.close();
    }

    state.close_all_popups(&conn, false);
    for (_, tc) in state.tablet_cursors.drain() {
        if let Some(dev) = tc.shape_device {
            dev.destroy();
        }
        if let Some(surf) = tc.cursor_surface {
            surf.destroy();
        }
    }
    if let Some(surf) = state.pointer_cursor_surface.take() {
        surf.destroy();
    }
    if let Some(pool) = state.shm_cursor_pool.take() {
        pool.destroy();
    }
    if let Some(dev) = state.cursor_shape_device.take() {
        dev.destroy();
    }
    if let Some(ti) = state.text_input.take() {
        ti.destroy();
    }
    state.xdg_toplevel.destroy();
    state.xdg_surface.destroy();
    if let Some(vp) = state.tooltip_viewport.take() {
        vp.destroy();
    }
    if let Some(fs) = state.fractional_scale.take() {
        fs.destroy();
    }
    state.tooltip_surface.destroy();
    state.surface.destroy();
    let _ = conn.flush();
    failure.map_or(Ok(()), Err)
}

delegate_noop!(ShellState: ignore WlCompositor);
delegate_noop!(ShellState: ignore WlDataDeviceManager);
delegate_noop!(ShellState: ignore ZwpPrimarySelectionDeviceManagerV1);
delegate_noop!(ShellState: ignore WlRegion);
delegate_noop!(ShellState: ignore WlShm);
delegate_noop!(ShellState: ignore WlShmPool);
delegate_noop!(ShellState: ignore WlBuffer);
delegate_noop!(ShellState: ignore WlSubcompositor);
delegate_noop!(ShellState: ignore WlSubsurface);
delegate_noop!(ShellState: ignore WpViewporter);
delegate_noop!(ShellState: ignore XdgActivationV1);
delegate_noop!(ShellState: ignore ZxdgExporterV2);
delegate_noop!(ShellState: ignore ZxdgOutputManagerV1);

impl Dispatch<ZxdgOutputV1, ()> for ShellState {
    fn event(state: &mut Self, _: &ZxdgOutputV1, event: zxdg_output_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let zxdg_output_v1::Event::LogicalSize { width, height } = event && width > 0 && height > 0 && state.output_logical.is_none() {
            state.output_logical = Some([width as u32, height as u32]);
        }
    }
}

impl Dispatch<ZxdgExportedV2, ()> for ShellState {
    fn event(state: &mut Self, _: &ZxdgExportedV2, event: zxdg_exported_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let zxdg_exported_v2::Event::Handle { handle } = event { state.services.exported(handle); }
    }
}
delegate_noop!(ShellState: ignore WpViewport);
delegate_noop!(ShellState: ignore WpFractionalScaleManagerV1);
delegate_noop!(ShellState: ignore ZwpTabletManagerV2);
delegate_noop!(ShellState: ignore ZwpTabletPadRingV2);
delegate_noop!(ShellState: ignore ZwpTabletPadStripV2);
delegate_noop!(ShellState: ignore ZwpPointerGesturesV1);
delegate_noop!(ShellState: ignore ZwpTextInputManagerV3);
delegate_noop!(ShellState: ignore WpCursorShapeManagerV1);
delegate_noop!(ShellState: ignore WpCursorShapeDeviceV1);
delegate_noop!(ShellState: ignore XdgPositioner);

impl Dispatch<WlSurface, FrameSliceTag> for ShellState {
    fn event(_: &mut Self, _: &WlSurface, _: wl_surface::Event, _: &FrameSliceTag, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WlSurface, CursorSurfaceTag> for ShellState {
    fn event(
        _state: &mut Self,
        _proxy: &WlSurface,
        _event: wl_surface::Event,
        _data: &CursorSurfaceTag,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSurface, PopupSlot> for ShellState {
    fn event(
        _state: &mut Self,
        _proxy: &WlSurface,
        _event: wl_surface::Event,
        _data: &PopupSlot,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgPopup, PopupTag> for ShellState {
    fn event(
        state: &mut Self,
        _proxy: &XdgPopup,
        event: xdg_popup::Event,
        tag: &PopupTag,
        conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            xdg_popup::Event::Configure { width, height, .. } => {
                state.popups.on_popup_configure(*tag, width, height);
            }
            xdg_popup::Event::PopupDone if state.popups.matches_active(*tag) => {
                state.close_popup(tag.slot, conn, true);
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgSurface, PopupTag> for ShellState {
    fn event(
        state: &mut Self,
        proxy: &XdgSurface,
        event: xdg_surface::Event,
        tag: &PopupTag,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            state.popups.on_surface_configure(
                *tag,
                serial,
                Box::new(WaylandPopupAck(proxy.clone())),
                state.scale,
                &state.comp_tx,
            );
        }
    }
}

fn desktop_conventions(interfaces: &[String]) -> ctk::WindowConventions {
    let kwin = ["org_kde_plasma_shell", "org_kde_kwin_shadow_manager"].iter().all(|kde| interfaces.iter().any(|name| name == kde));
    if kwin {
        ctk::WindowConventions { corner_radius: ctk::BREEZE_WINDOW_CORNER_RADIUS, controls: ctk::WindowControlShape::Breeze, outline: true }
    } else {
        ctk::WindowConventions { outline: true, ..Default::default() }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for ShellState {
    fn event(
        _state: &mut Self,
        _proxy: &WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSurface, ()> for ShellState {
    fn event(
        state: &mut Self,
        _proxy: &WlSurface,
        event: wl_surface::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_surface::Event::PreferredBufferScale { factor } = event
            && !state.has_fractional_scale
            && factor > 0
        {
            let new_scale = factor as f64;
            if (state.scale - new_scale).abs() > 1e-4 {
                state.scale = new_scale;
                let configured = state.shared.shell.layout.load().configured;
                state.update_layout(configured, configured);
                if configured {
                    state.send_configure(0, state.pending_resizing, 0);
                }
            }
        }
    }
}

impl Dispatch<WlCallback, ()> for ShellState {
    fn event(
        state: &mut Self,
        _proxy: &WlCallback,
        event: wl_callback::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. }) {
            let _ = state.comp_tx.send(CompMsg::FrameCallbackDone);
        }
    }
}

impl Dispatch<XdgWmBase, ()> for ShellState {
    fn event(
        _state: &mut Self,
        wm_base: &XdgWmBase,
        event: xdg_wm_base::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

impl Dispatch<XdgToplevel, ()> for ShellState {
    fn event(
        state: &mut Self,
        _proxy: &XdgToplevel,
        event: xdg_toplevel::Event,
        _data: &(),
        conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } => {
                if width > 0 && height > 0 {
                    state.pending_size = Some([width as u32, height as u32]);
                }
                let flags = parse_toplevel_states(&states);
                let prev_activated = state.pending_activated;
                state.pending_maximized = flags.maximized;
                state.pending_fullscreen = flags.fullscreen;
                state.pending_tiled = flags.tiled;
                state.pending_activated = flags.activated;
                state.pending_resizing = flags.resizing;
                let time = InputTimestamp::same(monotonic_ns());
                if flags.activated != prev_activated {
                    state.route_input(RouterInput::WindowFocus { focused: flags.activated, scale: state.scale as f32, time }, conn);
                }
                state.route_input(RouterInput::Lifecycle { state: flags.lifecycle(), scale: state.scale as f32, time }, conn);
            }
            xdg_toplevel::Event::ConfigureBounds { width, height } => {
                if width > 0 && height > 0 {
                    state.configure_bounds = Some([width as u32, height as u32]);
                }
            }
            xdg_toplevel::Event::WmCapabilities { capabilities } => {
                state.pending_capabilities = parse_wm_capabilities(&capabilities);
            }
            xdg_toplevel::Event::Close => {
                state.request_close();
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgSurface, ()> for ShellState {
    fn event(
        state: &mut Self,
        _proxy: &XdgSurface,
        event: xdg_surface::Event,
        _data: &(),
        conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            let prev = state.shared.shell.layout.load();
            let was_floating = !prev.maximized && !prev.fullscreen && !prev.tiled.any();
            let is_floating =
                !state.pending_maximized && !state.pending_fullscreen && !state.pending_tiled.any();
            let pending_size = state.pending_size.take();
            state.logical_size = resolve_configured_size(
                state.logical_size,
                &mut state.floating_logical_size,
                was_floating,
                is_floating,
                pending_size,
                state.configure_bounds,
            );
            state.update_layout(true, true);
            state.apply_pointer_cursor(conn);
            state.apply_tablet_cursors(conn);
            let input_ns = state
                .shared
                .telemetry
                .newest_ui_input_ns
                .load(Ordering::Acquire);
            state.send_configure(serial, state.pending_resizing, input_ns);
        }
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for ShellState {
    fn event(
        state: &mut Self,
        _proxy: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event && scale > 0 {
            state.has_fractional_scale = true;
            let new_scale = scale as f64 / 120.0;
            if (state.scale - new_scale).abs() > 1e-4 {
                state.scale = new_scale;
                let configured = state.shared.shell.layout.load().configured;
                state.update_layout(configured, configured);
                if configured {
                    state.send_configure(0, state.pending_resizing, 0);
                }
            }
        }
    }
}

impl Dispatch<WlOutput, ()> for ShellState {
    fn event(
        state: &mut Self,
        _proxy: &WlOutput,
        event: wl_output::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_output::Event::Geometry { physical_width, .. } => {
                if physical_width > 0 && state.output_width_mm == 0 {
                    state.output_width_mm = physical_width;
                }
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                refresh,
            } => {
                if let WEnum::Value(f) = flags && f.contains(wl_output::Mode::Current) {
                    if width > 0 && height > 0 && state.output_extent.is_none() {
                        state.output_extent = Some([width as u32, height as u32]);
                    }
                    if refresh > 0 {
                        let hz = refresh as f64 / 1000.0;
                        if hz >= 30.0 {
                            state.refresh_hz = hz;
                            state.update_layout(state.shared.shell.layout.load().configured, false);
                        }
                    }
                }
            }
            wl_output::Event::Scale { factor } if !state.has_fractional_scale && factor > 0 => {
                let new_scale = factor as f64;
                if (state.scale - new_scale).abs() > 1e-4 {
                    state.scale = new_scale;
                    let configured = state.shared.shell.layout.load().configured;
                    state.update_layout(configured, configured);
                    if configured {
                        state.send_configure(0, state.pending_resizing, 0);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WpPresentation, ()> for ShellState {
    fn event(
        state: &mut Self,
        _proxy: &WpPresentation,
        event: wp_presentation::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            state.presentation_monotonic = clk_id == libc::CLOCK_MONOTONIC as u32;
        }
    }
}

impl Dispatch<WpPresentationFeedback, FeedbackTag> for ShellState {
    fn event(
        state: &mut Self,
        _proxy: &WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        tag: &FeedbackTag,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wp_presentation_feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                refresh,
                ..
            } => {
                let sec = ((tv_sec_hi as u64) << 32) | (tv_sec_lo as u64);
                let presented_ns = sec
                    .saturating_mul(1_000_000_000)
                    .saturating_add(tv_nsec as u64);
                if refresh > 0 {
                    let hz = 1_000_000_000.0 / refresh as f64;
                    if (30.0..=500.0).contains(&hz) {
                        state.refresh_hz = hz;
                    }
                }
                if tag.popup_slot.is_some() {
                    if let Some(meta) = state
                        .shared
                        .telemetry
                        .pending_popup_feedback
                        .lock()
                        .unwrap()
                        .remove(&tag.seq)
                    {
                        state
                            .shared
                            .telemetry
                            .popup_frames
                            .lock()
                            .unwrap()
                            .push(PopupFrameSample {
                                generation: meta.generation,
                                opened_input_ns: meta.opened_input_ns,
                                presented_ns,
                            });
                    }
                    return;
                }
                state.shared.main_frame_presented(tag.seq, presented_ns, u64::from(refresh), state.presentation_monotonic);
            }
            wp_presentation_feedback::Event::Discarded if tag.popup_slot.is_some() => {
                state
                    .shared
                    .telemetry
                    .pending_popup_feedback
                    .lock()
                    .unwrap()
                    .remove(&tag.seq);
            }
            _ => {}
        }
    }
}

fn release_seat_device<P: Proxy>(device: P, since: u32, release: impl FnOnce(&P), conn: &Connection) {
    if device.version() >= since {
        release(&device);
    } else {
        let _ = conn.backend().destroy_object(&device.id());
    }
}

impl Dispatch<WlSeat, ()> for ShellState {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _data: &(),
        conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            let now = monotonic_ns();
            if !caps.contains(wl_seat::Capability::Touch) && let Some(touch) = state.touch.take() {
                state.touch_clock = Default::default();
                state.serials.clear_all_touches();
                state.route_input(RouterInput::TouchCancelAll { scale: state.scale as f32, time: InputTimestamp::same(now) }, conn);
                release_seat_device(touch, wl_touch::REQ_RELEASE_SINCE, WlTouch::release, conn);
            }
            if !caps.contains(wl_seat::Capability::Pointer) && let Some(pointer) = state.pointer.take() {
                state.pointer_clock = Default::default();
                if let Some(pinch) = state.pinch.take() {
                    pinch.destroy();
                }
                state.pinch_active = false;
                if let Some(shape) = state.cursor_shape_device.take() { shape.destroy(); }
                if let Some(surface) = state.pointer_cursor_surface.take() { surface.destroy(); }
                state.pointer_cursor.on_leave();
                state.serials.clear_pointer_primary();
                state.serials.pointer_secondary = None;
                state.route_input(RouterInput::PointerCancel { scale: state.scale as f32, time: InputTimestamp::same(now) }, conn);
                state.route_input(RouterInput::PointerLeave { scale: state.scale as f32, time_ns: now }, conn);
                release_seat_device(pointer, wl_pointer::REQ_RELEASE_SINCE, WlPointer::release, conn);
            }
            if !caps.contains(wl_seat::Capability::Keyboard) && let Some(keyboard) = state.keyboard.take() {
                state.keyboard_clock = Default::default();
                state.xkb_state = None;
                state.key_repeat = None;
                state.cached_modifiers = KeyModifiers::default();
                state.serials.keyboard = None;
                state.route_input(RouterInput::Key { key: ctk::KeyEvent::End(ctk::KeyEnd::Cancel), time_ns: now }, conn);
                release_seat_device(keyboard, wl_keyboard::REQ_RELEASE_SINCE, WlKeyboard::release, conn);
            }
            let mut bound = false;
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                let ptr = seat.get_pointer(qh, ());
                if let Some(mgr) = &state.pointer_gestures {
                    state.pinch = Some(mgr.get_pinch_gesture(&ptr, qh, ()));
                }
                if let Some(mgr) = &state.cursor_shape_manager {
                    state.cursor_shape_device = Some(mgr.get_pointer(&ptr, qh, ()));
                }
                state.pointer = Some(ptr);
                bound = true;
            }
            if caps.contains(wl_seat::Capability::Touch) && state.touch.is_none() {
                state.touch = Some(seat.get_touch(qh, ()));
                bound = true;
            }
            if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
                bound = true;
            }
            if state.tablet_seat.is_none() && let Some(mgr) = &state.tablet_manager {
                state.tablet_seat = Some(mgr.get_tablet_seat(seat, qh, ()));
                bound = true;
            }
            if state.text_input.is_none() && let Some(mgr) = &state.text_input_manager {
                state.text_input = Some(mgr.get_text_input(seat, qh, ()));
                bound = true;
            }
            if bound {
                let _ = conn.flush();
            }
        }
    }
}

fn wayland_mouse_button(button: u32) -> MouseButton {
    match button {
        272 => MouseButton::Primary,
        273 => MouseButton::Secondary,
        274 => MouseButton::Middle,
        _ => MouseButton::Other,
    }
}

impl Dispatch<WlPointer, ()> for ShellState {
    fn event(
        state: &mut Self,
        proxy: &WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if state.pointer.as_ref() != Some(proxy) { return; }
        if state.frame_pointer.is_some() && !matches!(event,
            wl_pointer::Event::Enter { .. } | wl_pointer::Event::Leave { .. } | wl_pointer::Event::Motion { .. } | wl_pointer::Event::Button { .. })
        {
            return;
        }
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
            } if let Some(slice) = state.frame_slice(&surface) => {
                state.frame_pointer = Some(FramePointer { slice, local: [surface_x as f32, surface_y as f32] });
                state.pointer_cursor.on_enter(serial);
                state.apply_pointer_cursor(conn);
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } if let Some(frame) = state.frame_pointer => {
                state.frame_pointer = Some(FramePointer { local: [surface_x as f32, surface_y as f32], ..frame });
                state.apply_pointer_cursor(conn);
            }
            wl_pointer::Event::Leave { .. } if state.frame_pointer.take().is_some() => {
                state.pointer_cursor.on_leave();
            }
            wl_pointer::Event::Button { serial, time, button, state: WEnum::Value(btn_state) } if let Some(frame) = state.frame_pointer => {
                let now = monotonic_ns();
                let event_ns = state.pointer_clock.timestamp_ns(time, now);
                let pos = state.frame_position(Some(frame.slice), frame.local);
                let pressed = btn_state == wl_pointer::ButtonState::Pressed;
                if state.router.has_consuming_popup() || state.router.has_pointer_capture() {
                    let mapped_button = wayland_mouse_button(button);
                    let scale = state.scale as f32;
                    let modifiers = state.current_modifiers();
                    let time = InputTimestamp::new(event_ns, now);
                    state.route_input(
                        RouterInput::PointerMove {
                            buttons: None,
                            position_logical: pos,
                            scale,
                            modifiers,
                            time,
                        },
                        conn,
                    );
                    state.route_input(
                        RouterInput::PointerButton {
                            button: mapped_button,
                            pressed,
                            scale,
                            modifiers,
                            press_grant: None,
                            time,
                        },
                        conn,
                    );
                    if !pressed && !state.router.has_pointer_capture() {
                        state.apply_pointer_cursor(conn);
                    }
                    return;
                }
                if pressed && button == 272
                    && let Some(edge) = state.resize_edge_at(pos)
                {
                    state.start_interactive_resize(edge, serial, event_ns, conn);
                }
            }
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
            } => {
                let is_known_surface = surface == state.surface
                    || surface == state.tooltip_surface;
                if is_known_surface {
                    state.pointer_cursor.on_enter(serial);
                } else {
                    state.pointer_cursor.on_leave();
                }
                state.route_input(
                    RouterInput::PointerEnter {
                        position_logical: [surface_x as f32, surface_y as f32],
                        scale: state.scale as f32,
                        modifiers: state.current_modifiers(),
                        time: InputTimestamp::same(monotonic_ns()),
                    },
                    conn,
                );
                state.apply_pointer_cursor(conn);
            }
            wl_pointer::Event::Motion {
                time,
                surface_x,
                surface_y,
            } => {
                let now = monotonic_ns();
                let event_ns = state.pointer_clock.timestamp_ns(time, now);
                let position_logical = [surface_x as f32, surface_y as f32];
                if !state.router.has_consuming_popup()
                    && (state.pending_resizing || state.resize_edge_at(position_logical).is_some())
                {
                    state.router.note_ui_input(event_ns);
                }
                let scale = state.scale as f32;
                let modifiers = state.current_modifiers();
                state.route_input(
                    RouterInput::PointerMove {
                        buttons: None,
                        position_logical,
                        scale,
                        modifiers,
                        time: InputTimestamp::new(event_ns, now),
                    },
                    conn,
                );
                if !state.router.has_pointer_capture() {
                    state.apply_pointer_cursor(conn);
                }
            }
            wl_pointer::Event::Leave { .. } => {
                state.pointer_cursor.on_leave();
                state.scroll_frame = ScrollFrame::default();
                if !state.router.pointer_captured_by_ui() {
                    state.serials.clear_pointer_primary();
                }
                state.route_input(
                    RouterInput::PointerLeave {
                        scale: state.scale as f32,
                        time_ns: monotonic_ns(),
                    },
                    conn,
                );
            }
            wl_pointer::Event::Button {
                serial,
                time,
                button,
                state: WEnum::Value(btn_state),
            } => {
                let now = monotonic_ns();
                let event_ns = state.pointer_clock.timestamp_ns(time, now);
                let pressed = btn_state == wl_pointer::ButtonState::Pressed;
                let modifiers = state.current_modifiers();
                if !pressed && button == 272 {
                    state.serials.clear_pointer_primary();
                }
                let mut press_grant = None;
                if pressed {
                    if button == 272 {
                        if !state.router.has_consuming_popup()
                            && let Some(edge) = state.resize_edge_at(state.router.pointer_logical())
                        {
                            state.end_touch_frame(conn);
                            if state.start_interactive_resize(edge, serial, event_ns, conn) {
                                return;
                            }
                        }
                        if state.with_router(conn, |router, emit| router.begin_mouse_press(emit))
                            && state.router.hits_ui(state.router.pointer_logical(), ctk_scene::HitPointerKind::Mouse)
                            && !state.router.has_consuming_popup()
                        {
                            let seat_id = state.seat_id();
                            press_grant = Some(state.serials.record_pointer_primary(seat_id, serial));
                        }
                    } else if button == 273
                        && state.try_secondary_click(
                            PointerSource::Mouse { button: MouseButton::Secondary },
                            None,
                            modifiers,
                            event_ns,
                            conn,
                        )
                    {
                        state.serials.record_pointer_secondary(serial);
                        return;
                    }
                }
                let mapped_button = wayland_mouse_button(button);
                let scale = state.scale as f32;
                state.route_input(
                    RouterInput::PointerButton {
                        button: mapped_button,
                        pressed,
                        scale,
                        modifiers,
                        press_grant,
                        time: InputTimestamp::new(event_ns, now),
                    },
                    conn,
                );
                if !pressed && !state.router.has_pointer_capture() {
                    state.apply_pointer_cursor(conn);
                }
            }
            wl_pointer::Event::Axis { time, axis, value } => {
                let event_ns = state.pointer_clock.timestamp_ns(time, monotonic_ns());
                if let Some(index) = ScrollFrame::axis(axis) {
                    state.scroll_frame.record_axis(index, value as f32, event_ns);
                }
                if proxy.version() < wl_pointer::EVT_FRAME_SINCE {
                    state.route_scroll_frame(conn);
                }
            }
            wl_pointer::Event::AxisSource { axis_source: WEnum::Value(source) } => {
                state.scroll_frame.source = Some(match source {
                    wl_pointer::AxisSource::Finger => ScrollSource::Touchpad,
                    _ => ScrollSource::Wheel,
                });
            }
            wl_pointer::Event::AxisStop { time, axis } => {
                let event_ns = state.pointer_clock.timestamp_ns(time, monotonic_ns());
                state.scroll_frame.record_stop(ScrollFrame::axis(axis), event_ns);
            }
            wl_pointer::Event::AxisDiscrete { axis, discrete } => state.scroll_frame.add_value120(axis, discrete * 120),
            wl_pointer::Event::AxisValue120 { axis, value120 } => state.scroll_frame.add_value120(axis, value120),
            wl_pointer::Event::Frame => state.route_scroll_frame(conn),
            _ => {}
        }
    }
}

impl Dispatch<WlTouch, ()> for ShellState {
    fn event(
        state: &mut Self,
        proxy: &WlTouch,
        event: wl_touch::Event,
        _data: &(),
        conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if state.touch.as_ref() != Some(proxy) { return; }
        let now = monotonic_ns();
        let scale = state.scale as f32;
        match event {
            wl_touch::Event::Down { serial, time, surface, id, x, y } => {
                let event_ns = state.touch_clock.timestamp_ns(time, now);
                let frame_slice = state.frame_slice(&surface);
                let pos = state.frame_position(frame_slice, [x as f32, y as f32]);
                let mut press_grant = None;
                if !state.router.has_consuming_popup()
                    && let Some(edge) = state.resize_edge_at(pos)
                {
                    state.end_touch_frame(conn);
                    if state.start_interactive_resize(edge, serial, event_ns, conn) {
                        return;
                    }
                }
                if frame_slice.is_some() {
                    if state.router.has_consuming_popup() {
                        state.route_input(RouterInput::TouchSample { scale, contact: TouchInput {
                            slot: id,
                            phase: PointerPhase::Down,
                            position_logical: Some(pos),
                            press_grant: None,
                            time: InputTimestamp::new(event_ns, now),
                        } }, conn);
                    }
                    return;
                }
                if state.router.hits_ui(pos, ctk_scene::HitPointerKind::Touch) && !state.router.has_consuming_popup() {
                    let seat_id = state.seat_id();
                    press_grant = Some(state.serials.record_touch_down(seat_id, id, serial));
                }
                state.route_input(RouterInput::TouchSample { scale, contact: TouchInput {
                    slot: id,
                    phase: PointerPhase::Down,
                    position_logical: Some(pos),
                    press_grant,
                    time: InputTimestamp::new(event_ns, now),
                } }, conn);
            }
            wl_touch::Event::Motion { time, id, x, y } => {
                let event_ns = state.touch_clock.timestamp_ns(time, now);
                state.route_input(RouterInput::TouchSample { scale, contact: TouchInput {
                    slot: id,
                    phase: PointerPhase::Move,
                    position_logical: Some([x as f32, y as f32]),
                    press_grant: None,
                    time: InputTimestamp::new(event_ns, now),
                } }, conn);
            }
            wl_touch::Event::Up { time, id, .. } => {
                state.serials.clear_touch_down(id);
                let event_ns = state.touch_clock.timestamp_ns(time, now);
                state.route_input(RouterInput::TouchSample { scale, contact: TouchInput {
                    slot: id,
                    phase: PointerPhase::Up,
                    position_logical: None,
                    press_grant: None,
                    time: InputTimestamp::new(event_ns, now),
                } }, conn);
            }
            wl_touch::Event::Frame => state.route_input(RouterInput::TouchFrame, conn),
            wl_touch::Event::Cancel => {
                state.serials.clear_all_touches();
                state.route_input(
                    RouterInput::TouchCancelAll { scale, time: InputTimestamp::same(now) },
                    conn,
                );
            }
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for ShellState {
    fn event(
        state: &mut Self,
        proxy: &WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if state.keyboard.as_ref() != Some(proxy) { return; }
        match event {
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
                fd,
                size,
            } => {
                if let Ok(Some(keymap)) = unsafe {
                    xkb::Keymap::new_from_fd(
                        &state.xkb_context,
                        fd,
                        size as usize,
                        xkb::KEYMAP_FORMAT_TEXT_V1,
                        xkb::KEYMAP_COMPILE_NO_FLAGS,
                    )
                } {
                    state.xkb_state = Some(xkb::State::new(&keymap));
                    state.refresh_modifiers();
                }
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                if let Some(kb) = state.xkb_state.as_mut() {
                    kb.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                    let previous = state.cached_modifiers;
                    state.refresh_modifiers();
                    if previous != state.cached_modifiers {
                        state.route_input(RouterInput::Key { key: ctk::KeyEvent::Modifiers(state.cached_modifiers), time_ns: monotonic_ns() }, conn);
                    }
                }
            }
            wl_keyboard::Event::Leave { .. } => {
                state.compose.reset();
                state.route_input(RouterInput::Key { key: ctk::KeyEvent::End(ctk::KeyEnd::Cancel), time_ns: monotonic_ns() }, conn);
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.key_repeat = ctk::KeyRepeat::from_rate(rate, delay);
            }
            wl_keyboard::Event::Key { serial, time, key, state: WEnum::Value(phase) } => {
                let kc = xkb::Keycode::new(key + 8);
                let kb = state.xkb_state.as_ref();
                let without_keymap = match key {
                    1 => ctk::text_edit::KEYSYM_ESCAPE, 14 => ctk::text_edit::KEYSYM_BACKSPACE,
                    28 => ctk::text_edit::KEYSYM_RETURN, _ => 0,
                };
                let key = match phase {
                    wl_keyboard::KeyState::Pressed => {
                        state.serials.record_keyboard(serial);
                        let repeat = state.key_repeat.filter(|_| kb.is_some_and(|kb| kb.get_keymap().key_repeats(kc)));
                        let Some((keysym, utf8)) = kb.map_or(Some((without_keymap, String::new())), |kb| typed_key(&mut state.compose, kb, kc)) else {
                            state.composed_keys.own(key);
                            return;
                        };
                        ctk::KeyEvent::Press { key: KeyPress { keysym, utf8, modifiers: state.current_modifiers() }, phase: ctk::KeyPhase::Down(repeat) }
                    }
                    wl_keyboard::KeyState::Released if !state.composed_keys.release_reaches_app(key) => return,
                    wl_keyboard::KeyState::Released => ctk::KeyEvent::End(ctk::KeyEnd::Released(kb.map_or(without_keymap, |kb| shortcut_keysym(kb, kc)))),
                    _ => return,
                };
                state.route_input(RouterInput::Key { key, time_ns: state.keyboard_clock.timestamp_ns(time, monotonic_ns()) }, conn);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpTextInputV3, ()> for ShellState {
    fn event(
        state: &mut Self,
        _proxy: &ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _data: &(),
        conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v3::Event::Enter { .. } => {
                state.ime_entered = true;
                state.ime_enabled_sent = false;
                state.sync_text_input(conn);
            }
            zwp_text_input_v3::Event::Leave { .. } => {
                state.ime_entered = false;
                state.ime_enabled_sent = false;
                state.ime_show_pending = false;
                state.pending_ime = PendingImeBuffer::default();
                state.ime_ignore_before = state.ime_commit_serial;
                if state.ime.state().enabled {
                    state.route_input(
                        RouterInput::Ime {
                            ime: ImeEvent { dropped: true, ..ImeEvent::default() },
                            time_ns: monotonic_ns(),
                        },
                        conn,
                    );
                }
            }
            zwp_text_input_v3::Event::PreeditString {
                text,
                cursor_begin,
                cursor_end,
            } => {
                state.pending_ime.preedit = text;
                state.pending_ime.preedit_cursor = Some((cursor_begin, cursor_end));
            }
            zwp_text_input_v3::Event::CommitString { text } => {
                state.pending_ime.commit = text;
            }
            zwp_text_input_v3::Event::DeleteSurroundingText {
                before_length,
                after_length,
            } => {
                state.pending_ime.delete_before = before_length;
                state.pending_ime.delete_after = after_length;
            }
            zwp_text_input_v3::Event::Done { serial } => {
                let pending = std::mem::take(&mut state.pending_ime);
                if !state.ime_enabled_sent || !crate::text_input::done_after_fence(serial, state.ime_ignore_before) {
                    return;
                }
                state.route_input(
                    RouterInput::Ime {
                        ime: ImeEvent {
                            delete_before: pending.delete_before,
                            delete_after: pending.delete_after,
                            commit: pending.commit,
                            preedit: pending.preedit,
                            preedit_cursor: pending.preedit_cursor,
                            dropped: false,
                            reset_seq: Some(state.ime_reset_sent),
                            ..ImeEvent::default()
                        },
                        time_ns: monotonic_ns(),
                    },
                    conn,
                );
            }
            _ => {}
        }
    }
}

enum WaylandPinch {
    Begin { time: u32, fingers: u32 },
    Update { time: u32, dx: f64, dy: f64, scale: f64, rotation: f64 },
    End { time: u32, cancelled: bool },
}

fn wayland_pinch_input(
    event: WaylandPinch,
    active: &mut bool,
    scale_factor: f32,
    clock: &mut WaylandEventClock,
    now_ns: u64,
) -> Option<RouterInput> {
    let (phase, delta_logical, gesture_scale, rotation_radians, time) = match event {
        WaylandPinch::Begin { time, fingers } => {
            *active = fingers == 2;
            if !*active { return None; }
            (GesturePhase::Begin, [0.0, 0.0], Some(1.0), 0.0, time)
        }
        WaylandPinch::Update { time, dx, dy, scale, rotation } => {
            if !*active { return None; }
            (GesturePhase::Update, [dx as f32, dy as f32], Some(scale as f32), (rotation as f32).to_radians(), time)
        }
        WaylandPinch::End { time, cancelled } => {
            if !std::mem::take(active) { return None; }
            (if cancelled { GesturePhase::Cancel } else { GesturePhase::End }, [0.0, 0.0], None, 0.0, time)
        }
    };
    Some(RouterInput::Pinch {
        phase,
        origin_logical: None,
        delta_logical,
        scale_factor,
        gesture_scale,
        rotation_radians,
        time_ns: clock.timestamp_ns(time, now_ns),
        explicit_end: true,
    })
}

impl Dispatch<ZwpPointerGesturePinchV1, ()> for ShellState {
    fn event(
        state: &mut Self,
        proxy: &ZwpPointerGesturePinchV1,
        event: zwp_pointer_gesture_pinch_v1::Event,
        _data: &(),
        conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if state.pinch.as_ref() != Some(proxy) { return; }
        let pinch = match event {
            zwp_pointer_gesture_pinch_v1::Event::Begin { time, fingers, .. } => WaylandPinch::Begin { time, fingers },
            zwp_pointer_gesture_pinch_v1::Event::Update { time, dx, dy, scale, rotation } => {
                WaylandPinch::Update { time, dx, dy, scale, rotation }
            }
            zwp_pointer_gesture_pinch_v1::Event::End { time, cancelled, .. } => {
                WaylandPinch::End { time, cancelled: cancelled != 0 }
            }
            _ => return,
        };
        let scale_factor = state.scale as f32;
        if let Some(input) = wayland_pinch_input(pinch, &mut state.pinch_active, scale_factor, &mut state.pointer_clock, monotonic_ns()) {
            state.route_input(input, conn);
        }
    }
}

impl Dispatch<ZwpTabletSeatV2, ()> for ShellState {
    fn event(
        state: &mut Self,
        _proxy: &ZwpTabletSeatV2,
        event: zwp_tablet_seat_v2::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_tablet_seat_v2::Event::TabletAdded { id } => {
                state.tablet.register_tablet(id.id());
            }
            zwp_tablet_seat_v2::Event::ToolAdded { id } => {
                let oid = id.id();
                let shape_device = state
                    .cursor_shape_manager
                    .as_ref()
                    .map(|mgr| mgr.get_tablet_tool_v2(&id, qh, ()));
                state.tablet.register_tool(oid.clone());
                state.tablet_cursors.insert(
                    oid,
                    TabletToolCursor {
                        proxy: id,
                        shape_device,
                        cursor_surface: None,
                        tracker: CursorApplyTracker::default(),
                    },
                );
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(ShellState, ZwpTabletSeatV2, [
        zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE => (ZwpTabletV2, ()),
        zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE => (ZwpTabletToolV2, ()),
        zwp_tablet_seat_v2::EVT_PAD_ADDED_OPCODE => (ZwpTabletPadV2, ()),
    ]);
}

impl Dispatch<ZwpTabletPadV2, ()> for ShellState {
    fn event(
        _state: &mut Self,
        pad: &ZwpTabletPadV2,
        event: zwp_tablet_pad_v2::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zwp_tablet_pad_v2::Event::Removed = event {
            pad.destroy();
        }
    }

    wayland_client::event_created_child!(ShellState, ZwpTabletPadV2, [
        zwp_tablet_pad_v2::EVT_GROUP_OPCODE => (ZwpTabletPadGroupV2, ()),
    ]);
}

impl Dispatch<ZwpTabletPadGroupV2, ()> for ShellState {
    fn event(
        _state: &mut Self,
        _group: &ZwpTabletPadGroupV2,
        _event: zwp_tablet_pad_group_v2::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }

    wayland_client::event_created_child!(ShellState, ZwpTabletPadGroupV2, [
        zwp_tablet_pad_group_v2::EVT_RING_OPCODE => (ZwpTabletPadRingV2, ()),
        zwp_tablet_pad_group_v2::EVT_STRIP_OPCODE => (ZwpTabletPadStripV2, ()),
    ]);
}

impl Dispatch<ZwpTabletV2, ()> for ShellState {
    fn event(
        state: &mut Self,
        tablet: &ZwpTabletV2,
        event: zwp_tablet_v2::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let tid = tablet.id();
        match event {
            zwp_tablet_v2::Event::Name { name } => {
                if let Some(meta) = state.tablet.tablets.get_mut(&tid) {
                    meta.name = name;
                }
            }
            zwp_tablet_v2::Event::Id { vid, pid } => {
                if let Some(meta) = state.tablet.tablets.get_mut(&tid) {
                    meta.vid = if vid == 0 { None } else { Some(vid) };
                    meta.pid = if pid == 0 { None } else { Some(pid) };
                }
            }
            zwp_tablet_v2::Event::Done => {
                state.tablet.finalize_tablet(&tid);
            }
            zwp_tablet_v2::Event::Removed => {
                state.tablet.tablets.remove(&tid);
                tablet.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpTabletToolV2, ()> for ShellState {
    fn event(
        state: &mut Self,
        tool: &ZwpTabletToolV2,
        event: zwp_tablet_tool_v2::Event,
        _data: &(),
        conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let tid = tool.id();
        match event {
            zwp_tablet_tool_v2::Event::Type {
                tool_type: WEnum::Value(kind),
            } => {
                if let Some(t) = state.tablet.tools.get_mut(&tid) {
                    t.set_type(kind);
                }
            }
            zwp_tablet_tool_v2::Event::HardwareSerial {
                hardware_serial_hi,
                hardware_serial_lo,
            } => {
                if let Some(t) = state.tablet.tools.get_mut(&tid) {
                    t.hardware_serial =
                        ((hardware_serial_hi as u64) << 32) | (hardware_serial_lo as u64);
                }
            }
            zwp_tablet_tool_v2::Event::HardwareIdWacom {
                hardware_id_hi,
                hardware_id_lo,
            } => {
                if let Some(t) = state.tablet.tools.get_mut(&tid) {
                    t.hardware_id_wacom =
                        ((hardware_id_hi as u64) << 32) | (hardware_id_lo as u64);
                }
            }
            zwp_tablet_tool_v2::Event::Capability {
                capability: WEnum::Value(cap),
            } => {
                if let Some(t) = state.tablet.tools.get_mut(&tid) {
                    match cap {
                        zwp_tablet_tool_v2::Capability::Tilt => t.has_tilt = true,
                        zwp_tablet_tool_v2::Capability::Rotation => t.has_rotation = true,
                        zwp_tablet_tool_v2::Capability::Distance => t.has_distance = true,
                        _ => {}
                    }
                }
            }
            zwp_tablet_tool_v2::Event::ProximityIn {
                serial,
                tablet,
                surface,
            } => {
                let target_surface = match state.frame_slice(&surface) {
                    Some(slice) => TabletSurface::Frame(slice),
                    None if surface == state.surface => TabletSurface::Toplevel,
                    None => TabletSurface::None,
                };
                if let Some(t) = state.tablet.part(&tid) {
                    t.active_tablet = Some(tablet.id());
                    t.surface = target_surface;
                }
                if let Some(tc) = state.tablet_cursors.get_mut(&tid) {
                    if target_surface.is_active() {
                        tc.tracker.on_enter(serial);
                    } else {
                        tc.tracker.on_leave();
                    }
                }
                if target_surface.is_active() {
                    state.apply_tablet_cursors(conn);
                }
            }
            zwp_tablet_tool_v2::Event::ProximityOut => {
                if let Some(t) = state.tablet.part(&tid) {
                    t.pending_leave = Some(std::mem::take(&mut t.surface));
                }
                if let Some(tc) = state.tablet_cursors.get_mut(&tid) {
                    tc.tracker.on_leave();
                }
            }
            zwp_tablet_tool_v2::Event::Down { serial } => {
                if let Some(t) = state.tablet.part(&tid) {
                    t.pending_down = true;
                    t.pending_down_serial = Some(serial);
                }
            }
            zwp_tablet_tool_v2::Event::Up => {
                if let Some(t) = state.tablet.part(&tid) {
                    t.pending_up = true;
                }
            }
            zwp_tablet_tool_v2::Event::Motion { x, y } => {
                let slice = state.tablet.tools.get(&tid).and_then(|t| t.surface.frame_slice());
                let position = state.frame_position(slice, [x as f32, y as f32]);
                if let Some(t) = state.tablet.part(&tid) {
                    t.logical_position = position;
                    t.pending_motion = true;
                }
            }
            zwp_tablet_tool_v2::Event::Pressure { pressure } => {
                if let Some(t) = state.tablet.part(&tid) {
                    t.has_pressure = true;
                    t.pressure = (pressure as f32 / 65535.0).clamp(0.0, 1.0);
                }
            }
            zwp_tablet_tool_v2::Event::Distance { distance } => {
                if let Some(t) = state.tablet.part(&tid) {
                    t.has_distance = true;
                    t.distance = (distance as f32 / 65535.0).clamp(0.0, 1.0);
                }
            }
            zwp_tablet_tool_v2::Event::Tilt { tilt_x, tilt_y } => {
                if let Some(t) = state.tablet.part(&tid) {
                    t.has_tilt = true;
                    t.tilt_deg = [tilt_x as f32, tilt_y as f32];
                }
            }
            zwp_tablet_tool_v2::Event::Rotation { degrees } => {
                if let Some(t) = state.tablet.part(&tid) {
                    t.has_rotation = true;
                    t.rotation_deg = degrees as f32;
                }
            }
            zwp_tablet_tool_v2::Event::Button {
                serial,
                button,
                state: WEnum::Value(btn_state),
            } => {
                let pressed = btn_state == zwp_tablet_tool_v2::ButtonState::Pressed;
                if let Some(t) = state.tablet.part(&tid) {
                    t.button_serials.push((button, pressed, serial));
                }
            }
            zwp_tablet_tool_v2::Event::Frame { time } => state.commit_pen_frame(&tid, time, conn),
            zwp_tablet_tool_v2::Event::Removed => {
                if let Some(tc) = state.tablet_cursors.remove(&tid) {
                    if let Some(dev) = tc.shape_device {
                        dev.destroy();
                    }
                    if let Some(surf) = tc.cursor_surface {
                        surf.destroy();
                    }
                }
                if let Some(removed) = state.tablet.tools.remove(&tid) {
                    state.serials.clear_pen_down(removed.device_id);
                    let sink = state.content_sink.as_ref();
                    state.router.handle(RouterInput::ContactLeave { contact: removed.device_id, time_ns: monotonic_ns() }, |action| {
                        dispatch_content_action(sink, action);
                    });
                }
                tool.destroy();
            }
            _ => {}
        }
    }
}

fn typed_key(compose: &mut crate::text_input::Compose, state: &xkb::State, key: xkb::Keycode) -> Option<(u32, String)> {
    let own = state.key_get_one_sym(key).into();
    let (keysym, utf8) = compose.key(own, state.key_get_utf8(key))?;
    Some((if keysym == own { shortcut_keysym(state, key) } else { keysym }, utf8))
}

fn shortcut_keysym(state: &xkb::State, key: xkb::Keycode) -> u32 {
    let latin = |keysym: u32| (0x20..=0x7e).contains(&keysym);
    let keysym: u32 = state.key_get_one_sym(key).into();
    if latin(keysym) { return keysym; }
    let keymap = state.get_keymap();
    let level = state.key_get_level(key, state.key_get_layout(key));
    (0..keymap.num_layouts_for_key(key))
        .find_map(|layout| keymap.key_get_syms_by_level(key, layout, level).iter().map(|&sym| u32::from(sym)).find(|&sym| latin(sym)))
        .unwrap_or(keysym)
}

#[cfg(test)]
mod tests {
    #[test]
    fn kwin_is_known_by_its_wayland_globals_and_gets_breeze_window_conventions() {
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let kwin = super::desktop_conventions(&names(&["wl_compositor", "org_kde_plasma_shell", "org_kde_kwin_shadow_manager", "xdg_wm_base"]));
        assert_eq!((kwin.controls, kwin.corner_radius, kwin.outline), (ctk::WindowControlShape::Breeze, ctk::BREEZE_WINDOW_CORNER_RADIUS, true));
        for other in [&["wl_compositor", "xdg_wm_base"][..], &["org_kde_kwin_server_decoration_manager", "zwlr_layer_shell_v1"], &["org_kde_kwin_shadow_manager"]] {
            let conventions = super::desktop_conventions(&names(other));
            assert_eq!((conventions.controls, conventions.corner_radius), (ctk::WindowControlShape::Disc, ctk::FLOATING_WINDOW_CORNER_RADIUS), "{other:?}");
        }
    }

    #[test]
    fn k4_non_latin_layouts_keep_the_latin_shortcut_key_and_their_own_text() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(&context, "", "", "us,ru", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS).expect("us and ru layouts");
        let mut state = xkb::State::new(&keymap);
        let z = xkb::Keycode::new(44 + 8);
        assert_eq!(shortcut_keysym(&state, z), u32::from('z'));
        state.update_mask(0, 0, 0, 0, 0, 1);
        assert_eq!(state.key_get_utf8(z), "я");
        assert_eq!(shortcut_keysym(&state, z), u32::from('z'), "Ctrl+Z still undoes on a Russian layout");
        let press = ctk::KeyPress { keysym: shortcut_keysym(&state, z), utf8: state.key_get_utf8(z), modifiers: Default::default() };
        assert_eq!(press.name(), Some(ctk::KeyName { name: "я".into(), latin: Some("z".into()) }));
    }

    #[test]
    fn an_accent_key_joins_the_next_letter_with_a_second_layout_set_up() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let table = xkb::compose::Table::new_from_buffer(&context, "<dead_acute> <e> : \"é\" eacute\n", "C",
            xkb::compose::FORMAT_TEXT_V1, xkb::compose::COMPILE_NO_FLAGS).ok();
        let mut compose = crate::text_input::Compose::from_table(table);
        let keymap = xkb::Keymap::new_from_names(&context, "", "", "de,us", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS).expect("de and us layouts");
        let state = xkb::State::new(&keymap);
        let (accent, e) = (xkb::Keycode::new(13 + 8), xkb::Keycode::new(18 + 8));
        assert_eq!(typed_key(&mut compose, &state, accent), None);
        assert_eq!(typed_key(&mut compose, &state, e), Some((0xe9, "é".into())));
        assert_eq!(typed_key(&mut compose, &state, e), Some((0x65, "e".into())));
    }

    use super::*;
    use ctk_runtime::platform::LoopWaker;

    #[test]
    fn tablet_seat_accepts_every_object_a_pad_tablet_creates() {
        let (socket, _server) = std::os::unix::net::UnixStream::pair().unwrap();
        let conn = Connection::from_socket(socket).unwrap();
        let queue = conn.new_event_queue::<ShellState>();
        let qh = queue.handle();
        for opcode in [
            zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE,
            zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE,
            zwp_tablet_seat_v2::EVT_PAD_ADDED_OPCODE,
        ] {
            <ShellState as Dispatch<ZwpTabletSeatV2, ()>>::event_created_child(opcode, &qh);
        }
        <ShellState as Dispatch<ZwpTabletPadV2, ()>>::event_created_child(
            zwp_tablet_pad_v2::EVT_GROUP_OPCODE,
            &qh,
        );
        for opcode in [
            zwp_tablet_pad_group_v2::EVT_RING_OPCODE,
            zwp_tablet_pad_group_v2::EVT_STRIP_OPCODE,
        ] {
            <ShellState as Dispatch<ZwpTabletPadGroupV2, ()>>::event_created_child(opcode, &qh);
        }
    }

    fn encode_states(states: &[xdg_toplevel::State]) -> Vec<u8> {
        let mut raw = Vec::with_capacity(states.len() * 4);
        for &state in states {
            raw.extend_from_slice(&(state as u32).to_ne_bytes());
        }
        raw
    }

    fn encode_capabilities(caps: &[xdg_toplevel::WmCapabilities]) -> Vec<u8> {
        let mut raw = Vec::with_capacity(caps.len() * 4);
        for &cap in caps {
            raw.extend_from_slice(&(cap as u32).to_ne_bytes());
        }
        raw
    }

    #[test]
    fn a_suspended_toplevel_is_hidden_and_a_shown_one_is_active() {
        let suspended = parse_toplevel_states(&encode_states(&[xdg_toplevel::State::Activated, xdg_toplevel::State::Suspended]));
        assert_eq!(suspended.lifecycle(), Lifecycle::Hidden);
        let shown = parse_toplevel_states(&encode_states(&[xdg_toplevel::State::Maximized]));
        assert_eq!(shown.lifecycle(), Lifecycle::Active);
    }

    #[test]
    fn toplevel_states_drive_floating_vs_square_outer_corner_radius() {
        let floating = parse_toplevel_states(&encode_states(&[xdg_toplevel::State::Activated]));
        let mut layout = ShellLayout {
            maximized: floating.maximized,
            fullscreen: floating.fullscreen,
            tiled: floating.tiled,
            ..ShellLayout::default()
        };
        assert_eq!(layout.outer_corner_radius(), 15.0);

        for state in [
            xdg_toplevel::State::Maximized,
            xdg_toplevel::State::Fullscreen,
            xdg_toplevel::State::TiledLeft,
            xdg_toplevel::State::TiledRight,
            xdg_toplevel::State::TiledTop,
            xdg_toplevel::State::TiledBottom,
        ] {
            let flags = parse_toplevel_states(&encode_states(&[state]));
            layout.maximized = flags.maximized;
            layout.fullscreen = flags.fullscreen;
            layout.tiled = flags.tiled;
            assert_eq!(
                layout.outer_corner_radius(),
                0.0,
                "expected square corners for {state:?}"
            );
        }
    }

    #[test]
    fn resize_edge_hit_testing_covers_all_eight_edges_and_disables_when_maximized_or_fullscreen() {
        let layout = ShellLayout {
            size: ctk_runtime::state::SurfaceSize::Logical([1200, 800]),
            ..ShellLayout::default()
        };
        let framed = Some([1200, 800]);

        assert_eq!(resize_edge_for_layout(&layout, [2.0, 2.0], None), Some(ResizeEdge::TopLeft));
        assert_eq!(resize_edge_for_layout(&layout, [12.0, 2.0], None), Some(ResizeEdge::TopLeft));
        assert_eq!(resize_edge_for_layout(&layout, [2.0, 12.0], None), Some(ResizeEdge::TopLeft));
        assert_eq!(resize_edge_for_layout(&layout, [1198.0, 2.0], None), Some(ResizeEdge::TopRight));
        assert_eq!(resize_edge_for_layout(&layout, [1188.0, 2.0], None), Some(ResizeEdge::TopRight));
        assert_eq!(resize_edge_for_layout(&layout, [1198.0, 12.0], None), Some(ResizeEdge::TopRight));
        assert_eq!(resize_edge_for_layout(&layout, [2.0, 798.0], None), Some(ResizeEdge::BottomLeft));
        assert_eq!(resize_edge_for_layout(&layout, [12.0, 798.0], None), Some(ResizeEdge::BottomLeft));
        assert_eq!(resize_edge_for_layout(&layout, [1198.0, 798.0], None), Some(ResizeEdge::BottomRight));
        assert_eq!(resize_edge_for_layout(&layout, [1198.0, 788.0], None), Some(ResizeEdge::BottomRight));
        assert_eq!(resize_edge_for_layout(&layout, [600.0, 2.0], None), Some(ResizeEdge::Top));
        assert_eq!(resize_edge_for_layout(&layout, [600.0, 798.0], None), Some(ResizeEdge::Bottom));
        assert_eq!(resize_edge_for_layout(&layout, [2.0, 400.0], None), Some(ResizeEdge::Left));
        assert_eq!(resize_edge_for_layout(&layout, [1198.0, 400.0], None), Some(ResizeEdge::Right));

        assert_eq!(resize_edge_for_layout(&layout, [600.0, 2.0], framed), None);
        assert_eq!(resize_edge_for_layout(&layout, [600.0, 798.0], framed), None);
        assert_eq!(resize_edge_for_layout(&layout, [2.0, 400.0], framed), None);
        assert_eq!(resize_edge_for_layout(&layout, [1198.0, 400.0], framed), None);
        assert_eq!(resize_edge_for_layout(&layout, [12.0, 2.0], framed), None);
        assert_eq!(resize_edge_for_layout(&layout, [2.0, 12.0], framed), None);
        assert_eq!(resize_edge_for_layout(&layout, [1188.0, 2.0], framed), None);
        assert_eq!(resize_edge_for_layout(&layout, [1198.0, 12.0], framed), None);
        assert_eq!(resize_edge_for_layout(&layout, [1198.0, 788.0], framed), None);
        assert_eq!(resize_edge_for_layout(&layout, [5.0, 5.0], framed), None);
        assert_eq!(resize_edge_for_layout(&layout, [2.0, 2.0], framed), Some(ResizeEdge::TopLeft));
        assert_eq!(resize_edge_for_layout(&layout, [4.0, 4.0], framed), Some(ResizeEdge::TopLeft));
        assert_eq!(resize_edge_for_layout(&layout, [1198.0, 2.0], framed), Some(ResizeEdge::TopRight));
        assert_eq!(resize_edge_for_layout(&layout, [2.0, 798.0], framed), Some(ResizeEdge::BottomLeft));
        assert_eq!(resize_edge_for_layout(&layout, [1198.0, 798.0], framed), Some(ResizeEdge::BottomRight));

        let breeze = ShellLayout {
            conventions: ctk::WindowConventions {
                corner_radius: ctk::BREEZE_WINDOW_CORNER_RADIUS,
                ..layout.conventions
            },
            ..layout.clone()
        };
        assert_eq!(resize_edge_for_layout(&breeze, [1.0, 1.0], framed), Some(ResizeEdge::TopLeft));
        assert_eq!(resize_edge_for_layout(&breeze, [2.0, 2.0], framed), None);

        for frame in [None, framed] {
            assert_eq!(resize_edge_for_layout(&layout, [600.0, 400.0], frame), None);
            assert_eq!(resize_edge_for_layout(&layout, [1176.0, 24.0], frame), None);
            assert_eq!(resize_edge_for_layout(&layout, [1193.0, 7.0], frame), None);
            assert_eq!(resize_edge_for_layout(&layout, [7.0, 7.0], frame), None);
            assert_eq!(resize_edge_for_layout(&layout, [-1.0, 10.0], frame), Some(ResizeEdge::TopLeft));
            assert_eq!(resize_edge_for_layout(&layout, [10.0, -1.0], frame), Some(ResizeEdge::TopLeft));
            assert_eq!(resize_edge_for_layout(&layout, [1200.0, 10.0], frame), Some(ResizeEdge::TopRight));
            assert_eq!(resize_edge_for_layout(&layout, [1190.0, -1.0], frame), Some(ResizeEdge::TopRight));
            assert_eq!(resize_edge_for_layout(&layout, [-1.0, 790.0], frame), Some(ResizeEdge::BottomLeft));
            assert_eq!(resize_edge_for_layout(&layout, [1200.0, 790.0], frame), Some(ResizeEdge::BottomRight));
            assert_eq!(resize_edge_for_layout(&layout, [-11.0, 400.0], frame), Some(ResizeEdge::Left));
            assert_eq!(resize_edge_for_layout(&layout, [1200.0, 400.0], frame), Some(ResizeEdge::Right));
            assert_eq!(resize_edge_for_layout(&layout, [600.0, -1.0], frame), Some(ResizeEdge::Top));
            assert_eq!(resize_edge_for_layout(&layout, [600.0, 811.0], frame), Some(ResizeEdge::Bottom));
            assert_eq!(resize_edge_for_layout(&layout, [1211.0, 811.0], frame), Some(ResizeEdge::BottomRight));
            assert_eq!(resize_edge_for_layout(&layout, [-13.0, 400.0], frame), None);
            assert_eq!(resize_edge_for_layout(&layout, [600.0, 812.0], frame), None);
            assert_eq!(resize_edge_for_layout(&layout, [f32::NAN, 2.0], frame), None);
        }

        let maximized = ShellLayout {
            maximized: true,
            ..layout.clone()
        };
        let fullscreen = ShellLayout {
            fullscreen: true,
            ..layout.clone()
        };
        let half_left_tiled = ShellLayout {
            tiled: parse_toplevel_states(&encode_states(&[
                xdg_toplevel::State::TiledLeft,
                xdg_toplevel::State::TiledTop,
                xdg_toplevel::State::TiledBottom,
            ]))
            .tiled,
            ..layout.clone()
        };
        let top_left_quarter_tiled = ShellLayout {
            tiled: parse_toplevel_states(&encode_states(&[
                xdg_toplevel::State::TiledLeft,
                xdg_toplevel::State::TiledTop,
            ]))
            .tiled,
            ..layout
        };
        for frame in [None, framed] {
            assert_eq!(resize_edge_for_layout(&maximized, [1.0, 1.0], frame), None);
            assert_eq!(resize_edge_for_layout(&maximized, [600.0, 1.0], frame), None);
            assert_eq!(resize_edge_for_layout(&fullscreen, [1199.0, 799.0], frame), None);

            assert_eq!(resize_edge_for_layout(&half_left_tiled, [2.0, 400.0], frame), None);
            assert_eq!(resize_edge_for_layout(&half_left_tiled, [600.0, 2.0], frame), None);
            assert_eq!(resize_edge_for_layout(&half_left_tiled, [600.0, 798.0], frame), None);
            assert_eq!(resize_edge_for_layout(&half_left_tiled, [2.0, 2.0], frame), None);
            assert_eq!(resize_edge_for_layout(&half_left_tiled, [-2.0, 400.0], frame), None);
            assert_eq!(resize_edge_for_layout(&half_left_tiled, [600.0, -2.0], frame), None);
            assert_eq!(resize_edge_for_layout(&half_left_tiled, [600.0, 802.0], frame), None);
            assert_eq!(resize_edge_for_layout(&half_left_tiled, [1190.0, -2.0], frame), None);
            assert_eq!(resize_edge_for_layout(&half_left_tiled, [1200.0, 400.0], frame), Some(ResizeEdge::Right));
            assert_eq!(resize_edge_for_layout(&half_left_tiled, [1200.0, 2.0], frame), Some(ResizeEdge::Right));
            assert_eq!(resize_edge_for_layout(&half_left_tiled, [1200.0, 798.0], frame), Some(ResizeEdge::Right));

            assert_eq!(resize_edge_for_layout(&top_left_quarter_tiled, [1200.0, 790.0], frame), Some(ResizeEdge::BottomRight));
            assert_eq!(resize_edge_for_layout(&top_left_quarter_tiled, [1200.0, 800.0], frame), Some(ResizeEdge::BottomRight));
            assert_eq!(resize_edge_for_layout(&top_left_quarter_tiled, [1190.0, 800.0], frame), Some(ResizeEdge::BottomRight));
            assert_eq!(resize_edge_for_layout(&top_left_quarter_tiled, [1200.0, 2.0], frame), Some(ResizeEdge::Right));
            assert_eq!(resize_edge_for_layout(&top_left_quarter_tiled, [2.0, 800.0], frame), Some(ResizeEdge::Bottom));
            assert_eq!(resize_edge_for_layout(&top_left_quarter_tiled, [1190.0, -2.0], frame), None);
        }
        assert_eq!(resize_edge_for_layout(&half_left_tiled, [1198.0, 400.0], None), Some(ResizeEdge::Right));
        assert_eq!(resize_edge_for_layout(&half_left_tiled, [1198.0, 2.0], None), Some(ResizeEdge::Right));
        assert_eq!(resize_edge_for_layout(&half_left_tiled, [1198.0, 400.0], framed), None);
        assert_eq!(resize_edge_for_layout(&half_left_tiled, [1198.0, 2.0], framed), None);
        assert_eq!(resize_edge_for_layout(&top_left_quarter_tiled, [1198.0, 798.0], None), Some(ResizeEdge::BottomRight));
        assert_eq!(resize_edge_for_layout(&top_left_quarter_tiled, [1198.0, 2.0], None), Some(ResizeEdge::Right));
        assert_eq!(resize_edge_for_layout(&top_left_quarter_tiled, [2.0, 798.0], None), Some(ResizeEdge::Bottom));
        assert_eq!(resize_edge_for_layout(&top_left_quarter_tiled, [1198.0, 798.0], framed), None);
        assert_eq!(resize_edge_for_layout(&top_left_quarter_tiled, [1198.0, 2.0], framed), None);
        assert_eq!(resize_edge_for_layout(&top_left_quarter_tiled, [2.0, 798.0], framed), None);
    }

    #[test]
    fn wm_capabilities_parses_compositor_flags() {
        let none = parse_wm_capabilities(&encode_capabilities(&[]));
        assert_eq!(
            none,
            WindowCapabilities {
                window_menu: false,
                maximize: false,
                minimize: false,
                close: true,
            }
        );

        let no_minimize = parse_wm_capabilities(&encode_capabilities(&[
            xdg_toplevel::WmCapabilities::WindowMenu,
            xdg_toplevel::WmCapabilities::Maximize,
            xdg_toplevel::WmCapabilities::Fullscreen,
        ]));
        assert_eq!(
            no_minimize,
            WindowCapabilities {
                window_menu: true,
                maximize: true,
                minimize: false,
                close: true,
            }
        );
    }

    #[test]
    fn floating_size_is_remembered_and_restored_on_zero_configure() {
        let mut floating = [1100, 760];
        let mut current = [1100, 760];

        current = resolve_configured_size(current, &mut floating, true, true, Some([1180, 820]), None);
        assert_eq!(current, [1180, 820]);
        assert_eq!(floating, [1180, 820]);

        current = resolve_configured_size(current, &mut floating, true, false, Some([1920, 1080]), None);
        assert_eq!(current, [1920, 1080]);
        assert_eq!(floating, [1180, 820]);

        current = resolve_configured_size(current, &mut floating, false, false, Some([2560, 1440]), None);
        assert_eq!(current, [2560, 1440]);
        assert_eq!(floating, [1180, 820]);

        current = resolve_configured_size(current, &mut floating, false, true, None, None);
        assert_eq!(current, [1180, 820]);
        assert_eq!(floating, [1180, 820]);

        current = resolve_configured_size(current, &mut floating, true, false, Some([1920, 1080]), None);
        assert_eq!(current, [1920, 1080]);
        current = resolve_configured_size(
            current,
            &mut floating,
            false,
            true,
            None,
            Some([1000, 700]),
        );
        assert_eq!(current, [1000, 700]);
    }

    #[test]
    fn input_serials_validate_originating_one_use_grants_and_reject_stale_or_released() {
        let seat = 7;
        let mut serials = InputSerials::default();

        let touch_grant = serials.record_touch_down(seat, 3, 101);
        serials.record_keyboard(102);
        let pen_grant = serials.record_pen_down(seat, 7, 201);
        assert_eq!(serials.consume_move_grant(seat, touch_grant), Some(101));

        let pointer_grant = serials.record_pointer_primary(seat, 401);
        let duplicate = PressGrant::from_native_boundary(pointer_grant.authority());
        assert_eq!(serials.consume_move_grant(seat, pointer_grant), Some(401));
        assert_eq!(serials.consume_move_grant(seat, duplicate), None);

        let wrong_seat = serials.record_pointer_primary(seat, 402);
        assert_eq!(serials.consume_move_grant(seat + 1, wrong_seat), None);

        serials.clear_pen_down(7);
        assert_eq!(serials.consume_move_grant(seat, pen_grant), None);

        let touch_a = serials.record_touch_down(seat, 4, 501);
        let touch_b = serials.record_touch_down(seat, 4, 502);
        assert_eq!(serials.consume_move_grant(seat, touch_a), None);
        assert_eq!(serials.consume_move_grant(seat, touch_b), Some(502));

        serials.record_pen_secondary(203);
        serials.record_keyboard(204);
        assert_eq!(serials.window_menu_serial(), Some(203));
        serials.record_pointer_secondary(301);
        assert_eq!(serials.window_menu_serial(), Some(301));
    }

    #[test]
    fn effective_cursor_prioritizes_resize_edges_and_keeps_popup_visible() {
        assert_eq!(
            resolve_effective_cursor(false, None, CursorIcon::Hidden),
            CursorIcon::Hidden
        );
        assert_eq!(
            resolve_effective_cursor(false, None, CursorIcon::Grab),
            CursorIcon::Grab
        );
        assert_eq!(
            resolve_effective_cursor(false, Some(ResizeEdge::Right), CursorIcon::Hidden),
            CursorIcon::EResize
        );
        assert_eq!(
            resolve_effective_cursor(false, Some(ResizeEdge::TopLeft), CursorIcon::Grabbing),
            CursorIcon::NwResize
        );
        assert_eq!(
            resolve_effective_cursor(true, Some(ResizeEdge::Right), CursorIcon::Hidden),
            CursorIcon::Default
        );
        assert_eq!(
            resolve_effective_cursor(true, None, CursorIcon::Pointer),
            CursorIcon::Pointer
        );
    }

    #[test]
    fn cursor_shape_maps_every_cursor_icon_and_all_resize_edges() {
        assert_eq!(cursor_shape_for_icon(CursorIcon::Hidden), None);
        let mapped = [
            (CursorIcon::Default, CursorShape::Default),
            (CursorIcon::Pointer, CursorShape::Pointer),
            (CursorIcon::Text, CursorShape::Text),
            (CursorIcon::Crosshair, CursorShape::Crosshair),
            (CursorIcon::Grab, CursorShape::Grab),
            (CursorIcon::Grabbing, CursorShape::Grabbing),
            (CursorIcon::Move, CursorShape::Move),
            (CursorIcon::ZoomIn, CursorShape::ZoomIn),
            (CursorIcon::ZoomOut, CursorShape::ZoomOut),
            (CursorIcon::ColResize, CursorShape::ColResize),
            (CursorIcon::RowResize, CursorShape::RowResize),
            (CursorIcon::EwResize, CursorShape::EwResize),
            (CursorIcon::NsResize, CursorShape::NsResize),
            (CursorIcon::NwseResize, CursorShape::NwseResize),
            (CursorIcon::NeswResize, CursorShape::NeswResize),
            (CursorIcon::NResize, CursorShape::NResize),
            (CursorIcon::SResize, CursorShape::SResize),
            (CursorIcon::EResize, CursorShape::EResize),
            (CursorIcon::WResize, CursorShape::WResize),
            (CursorIcon::NeResize, CursorShape::NeResize),
            (CursorIcon::NwResize, CursorShape::NwResize),
            (CursorIcon::SeResize, CursorShape::SeResize),
            (CursorIcon::SwResize, CursorShape::SwResize),
            (CursorIcon::NotAllowed, CursorShape::NotAllowed),
            (CursorIcon::Progress, CursorShape::Progress),
        ];
        for (icon, expected) in mapped {
            assert_eq!(cursor_shape_for_icon(icon), Some(expected));
        }

        assert_eq!(cursor_icon_for_edge(ResizeEdge::Top), CursorIcon::NResize);
        assert_eq!(cursor_icon_for_edge(ResizeEdge::Bottom), CursorIcon::SResize);
        assert_eq!(cursor_icon_for_edge(ResizeEdge::Left), CursorIcon::WResize);
        assert_eq!(cursor_icon_for_edge(ResizeEdge::Right), CursorIcon::EResize);
        assert_eq!(cursor_icon_for_edge(ResizeEdge::TopLeft), CursorIcon::NwResize);
        assert_eq!(cursor_icon_for_edge(ResizeEdge::TopRight), CursorIcon::NeResize);
        assert_eq!(cursor_icon_for_edge(ResizeEdge::BottomLeft), CursorIcon::SwResize);
        assert_eq!(cursor_icon_for_edge(ResizeEdge::BottomRight), CursorIcon::SeResize);
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum RecordedCursorOp {
        Hide {
            serial: u32,
        },
        Shape {
            serial: u32,
            shape: CursorShape,
        },
        ShmSurface {
            serial: u32,
            icon: CursorIcon,
            width: u32,
            height: u32,
            hotspot: [i32; 2],
            opaque_pixels: usize,
        },
    }

    struct RecordingCursorTarget {
        has_shape_device: bool,
        has_shm_fallback: bool,
        ops: Vec<RecordedCursorOp>,
    }

    impl RecordingCursorTarget {
        fn new(has_shape_device: bool, has_shm_fallback: bool) -> Self {
            Self {
                has_shape_device,
                has_shm_fallback,
                ops: Vec::new(),
            }
        }
    }

    impl CursorTarget for RecordingCursorTarget {
        fn hide(&mut self, serial: u32) -> bool {
            self.ops.push(RecordedCursorOp::Hide { serial });
            true
        }

        fn set_shape(&mut self, serial: u32, shape: CursorShape) -> bool {
            if !self.has_shape_device {
                return false;
            }
            self.ops.push(RecordedCursorOp::Shape { serial, shape });
            true
        }

        fn set_fallback_surface(
            &mut self,
            serial: u32,
            icon: CursorIcon,
        ) -> Option<AppliedCursorBackend> {
            if !self.has_shm_fallback {
                return None;
            }
            let image = fallback_cursor_image(icon)?;
            let opaque_pixels = image
                .argb8888
                .iter()
                .filter(|&&pixel| (pixel >> 24) == 0xFF)
                .count();
            self.ops.push(RecordedCursorOp::ShmSurface {
                serial,
                icon,
                width: image.width,
                height: image.height,
                hotspot: image.hotspot,
                opaque_pixels,
            });
            Some(AppliedCursorBackend::ShmSurface {
                width: image.width,
                height: image.height,
                hotspot: image.hotspot,
            })
        }
    }

    #[test]
    fn fallback_cursor_images_cover_every_visible_icon_with_valid_hotspots() {
        assert_eq!(fallback_cursor_image(CursorIcon::Hidden), None);
        let mut packed = Vec::new();
        for icon in VISIBLE_CURSOR_ICONS {
            let image = fallback_cursor_image(icon).expect("visible icon image");
            assert_eq!(image.width, FALLBACK_CURSOR_SIZE);
            assert_eq!(image.height, FALLBACK_CURSOR_SIZE);
            assert_eq!(
                image.argb8888.len(),
                (FALLBACK_CURSOR_SIZE * FALLBACK_CURSOR_SIZE) as usize
            );
            assert!(
                image.hotspot[0] >= 0 && image.hotspot[0] < FALLBACK_CURSOR_SIZE as i32,
                "invalid x hotspot for {icon:?}"
            );
            assert!(
                image.hotspot[1] >= 0 && image.hotspot[1] < FALLBACK_CURSOR_SIZE as i32,
                "invalid y hotspot for {icon:?}"
            );
            assert!(image.argb8888.contains(&FALLBACK_CURSOR_DARK));
            assert!(image.argb8888.contains(&FALLBACK_CURSOR_LIGHT));
            for pixel in &image.argb8888 {
                packed.extend_from_slice(&pixel.to_ne_bytes());
            }
        }
        for (i, &a) in VISIBLE_CURSOR_ICONS.iter().enumerate() {
            for &b in &VISIBLE_CURSOR_ICONS[i + 1..] {
                assert_ne!(
                    fallback_cursor_image(a).unwrap().argb8888,
                    fallback_cursor_image(b).unwrap().argb8888,
                    "expected distinct fallback pixels for {a:?} vs {b:?}"
                );
            }
        }
        let file = create_shm_file(&packed).expect("memfd shm file");
        assert_eq!(file.metadata().unwrap().len() as usize, packed.len());
    }

    #[test]
    fn cursor_fallback_restores_visible_shapes_and_tracks_receipts_without_shape_protocol() {
        let shared = RuntimeCore::default();
        let mut pointer_tracker = CursorApplyTracker::default();
        let mut tablet_tracker = CursorApplyTracker::default();
        let mut pointer_target = RecordingCursorTarget::new(false, true);
        let mut tablet_target = RecordingCursorTarget::new(false, true);

        assert_eq!(pointer_tracker.apply(CursorIcon::Pointer, &mut pointer_target), None);
        assert_eq!(pointer_tracker.applied(), None);
        assert!(pointer_target.ops.is_empty());
        assert_eq!(*shared.telemetry.current_cursor.lock().unwrap(), CursorIcon::Default);

        pointer_tracker.on_enter(0);
        assert_eq!(pointer_tracker.apply(CursorIcon::Pointer, &mut pointer_target), None);
        assert_eq!(pointer_tracker.applied(), None);
        assert!(pointer_target.ops.is_empty());

        tablet_tracker.on_enter(0);
        assert_eq!(tablet_tracker.apply(CursorIcon::Hidden, &mut tablet_target), None);
        assert_eq!(tablet_tracker.applied(), None);
        assert!(tablet_target.ops.is_empty());

        let pointer_serial = 41;
        let tablet_serial = 77;
        pointer_tracker.on_enter(pointer_serial);
        tablet_tracker.on_enter(tablet_serial);

        let sequence = [
            resolve_effective_cursor(false, None, CursorIcon::Hidden),
            resolve_effective_cursor(false, None, CursorIcon::Pointer),
            resolve_effective_cursor(false, None, CursorIcon::ColResize),
            resolve_effective_cursor(false, None, CursorIcon::EwResize),
            resolve_effective_cursor(false, Some(ResizeEdge::Right), CursorIcon::Hidden),
            resolve_effective_cursor(false, None, CursorIcon::Hidden),
        ];

        for &expected_icon in &sequence {
            for (tracker, target, serial) in [
                (&mut pointer_tracker, &mut pointer_target, pointer_serial),
                (&mut tablet_tracker, &mut tablet_target, tablet_serial),
            ] {
                let receipt = tracker
                    .apply(expected_icon, target)
                    .expect("expected cursor transition to apply");
                *shared.telemetry.current_cursor.lock().unwrap() = receipt.icon;
                assert_eq!(receipt.icon, expected_icon);
                assert_eq!(receipt.serial, serial);
                assert_eq!(tracker.applied(), Some(receipt));
                assert_eq!(*shared.telemetry.current_cursor.lock().unwrap(), expected_icon);
                if expected_icon == CursorIcon::Hidden {
                    assert_eq!(receipt.backend, AppliedCursorBackend::Hidden);
                    assert_eq!(target.ops.last(), Some(&RecordedCursorOp::Hide { serial }));
                } else {
                    let expected_image = fallback_cursor_image(expected_icon).unwrap();
                    assert_eq!(
                        receipt.backend,
                        AppliedCursorBackend::ShmSurface {
                            width: FALLBACK_CURSOR_SIZE,
                            height: FALLBACK_CURSOR_SIZE,
                            hotspot: expected_image.hotspot,
                        }
                    );
                    match target.ops.last().unwrap() {
                        RecordedCursorOp::ShmSurface {
                            serial: op_serial,
                            icon,
                            width,
                            height,
                            hotspot,
                            opaque_pixels,
                        } => {
                            assert_eq!(*op_serial, serial);
                            assert_eq!(*icon, expected_icon);
                            assert_eq!((*width, *height), (FALLBACK_CURSOR_SIZE, FALLBACK_CURSOR_SIZE));
                            assert_eq!(*hotspot, expected_image.hotspot);
                            assert!(*opaque_pixels > 0);
                        }
                        other => panic!("expected ShmSurface op, got {other:?}"),
                    }
                }
            }
        }

        let op_count_before_repeat = pointer_target.ops.len();
        assert_eq!(pointer_tracker.apply(CursorIcon::Hidden, &mut pointer_target), None);
        assert_eq!(pointer_target.ops.len(), op_count_before_repeat);
        assert_eq!(
            pointer_tracker.applied(),
            Some(AppliedCursorReceipt {
                icon: CursorIcon::Hidden,
                serial: pointer_serial,
                backend: AppliedCursorBackend::Hidden,
            })
        );

        pointer_tracker.on_leave();
        assert_eq!(pointer_tracker.applied(), None);
        assert_eq!(pointer_tracker.apply(CursorIcon::Pointer, &mut pointer_target), None);
        assert_eq!(pointer_tracker.applied(), None);
        assert_eq!(
            tablet_tracker.applied(),
            Some(AppliedCursorReceipt {
                icon: CursorIcon::Hidden,
                serial: tablet_serial,
                backend: AppliedCursorBackend::Hidden,
            })
        );

        let mut unavailable_target = RecordingCursorTarget::new(false, false);
        let mut unavailable_tracker = CursorApplyTracker::default();
        unavailable_tracker.on_enter(99);
        assert_eq!(
            unavailable_tracker.apply(CursorIcon::Pointer, &mut unavailable_target),
            None
        );
        assert_eq!(unavailable_tracker.applied(), None);
        assert!(unavailable_target.ops.is_empty());

        let mut shape_target = RecordingCursorTarget::new(true, true);
        let mut shape_tracker = CursorApplyTracker::default();
        shape_tracker.on_enter(105);
        let shape_receipt = shape_tracker
            .apply(CursorIcon::ColResize, &mut shape_target)
            .expect("shape protocol applies");
        assert_eq!(
            shape_receipt,
            AppliedCursorReceipt {
                icon: CursorIcon::ColResize,
                serial: 105,
                backend: AppliedCursorBackend::ShapeProtocol(CursorShape::ColResize),
            }
        );
    }

    #[test]
    fn same_generation_popup_relayout_keeps_popup_alive_and_renders_replacement_scenes() {
        use ctk_runtime::compositor::{PendingPopupConfigure, PopupSlotTracker};
        use ctk_scene::{Rect, SceneTransaction, Size};

        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }
        struct NoopAck;
        impl PopupAck for NoopAck {
            fn ack(&self, _: u32, _: [u32; 2]) {}
        }
        #[derive(Debug, PartialEq)]
        enum RecordedPopupOp {
            Create(PopupTag, [u32; 2]),
            Reposition(PopupTag, [u32; 2], u32),
            Destroy(PopupTag),
        }
        struct RecordingPopupOps {
            supports_reposition: bool,
            ops: Vec<RecordedPopupOp>,
        }
        impl PopupSurfaceOps<PopupTag, PopupTag> for RecordingPopupOps {
            fn create_popup(&mut self, spec: &PopupOpenSpec, tag: PopupTag) -> (PopupTag, PopupTag) {
                self.ops.push(RecordedPopupOp::Create(tag, spec.logical_size));
                (tag, tag)
            }
            fn can_reposition(&self, _: &PopupTag) -> bool {
                self.supports_reposition
            }
            fn reposition_popup(&mut self, popup: &PopupTag, spec: &PopupOpenSpec, token: u32) {
                self.ops.push(RecordedPopupOp::Reposition(*popup, spec.logical_size, token));
            }
            fn destroy_popup(&mut self, _: PopupSlot, xdg_surface: PopupTag, _: PopupTag) {
                self.ops.push(RecordedPopupOp::Destroy(xdg_surface));
            }
        }

        let drain_into_tracker = |comp_rx: &mpsc::Receiver<CompMsg>, tracker: &mut PopupSlotTracker| {
            for msg in comp_rx.try_iter() {
                match msg {
                    CompMsg::PopupScene { generation, scene, opened_input_ns, .. } => {
                        tracker.on_scene(generation, scene, opened_input_ns);
                    }
                    CompMsg::PopupConfigure {
                        generation,
                        serial,
                        ack,
                        logical_size,
                        scale,
                        opened_input_ns,
                        ..
                    } => {
                        tracker.on_configure(
                            generation,
                            PendingPopupConfigure {
                                serial,
                                ack,
                                logical_size,
                                scale,
                                opened_input_ns,
                            },
                        );
                    }
                    CompMsg::PopupClose { generation, .. } => tracker.on_close(generation),
                    CompMsg::PopupDetach { .. } => tracker.on_detach(),
                    _ => {}
                }
            }
        };

        for supports_reposition in [true, false] {
            let (raw_comp_tx, comp_rx) = mpsc::channel();
            let comp_tx = CompSender::new(raw_comp_tx, Arc::new(NoopWaker));
            let (ui_tx_raw, _ui_rx) = mpsc::channel();
            let ui_tx = ShellUiSender::from_channel(ui_tx_raw);
            let mut slots: WaylandPopupSlots<PopupTag, PopupTag> = WaylandPopupSlots::default();
            let mut ops = RecordingPopupOps { supports_reposition, ops: Vec::new() };
            let mut tracker = PopupSlotTracker::new();

            let spec1 = PopupOpenSpec {
                input_region: None,
                slot: PopupSlot::Tooltip,
                generation: 7,
                anchor_rect: Rect::new(100.0, 40.0, 80.0, 24.0),
                placed_origin: None,
                logical_size: [200, 140],
                grab: false,
                opened_input_ns: 1_000,
            };
            slots.open_popup(spec1, true, &comp_tx, &ui_tx, |_, _| {}, &mut ops);
            let tag1 = PopupTag { slot: PopupSlot::Tooltip, generation: 7, mapping_id: 1 };
            assert!(slots.matches_active(tag1));

            let _ = comp_tx.send(CompMsg::PopupScene {
                slot: PopupSlot::Tooltip,
                generation: 7,
                scene: Arc::new(SceneTransaction::empty(Size::new(200.0, 140.0), 1.0)),
                opened_input_ns: 1_000,
            });
            slots.on_popup_configure(tag1, 200, 140);
            slots.on_surface_configure(tag1, 10, Box::new(NoopAck), 1.0, &comp_tx);
            drain_into_tracker(&comp_rx, &mut tracker);
            let frame1 = tracker.prepare_render(true).expect("initial gen 7 renders");
            assert_eq!(frame1.generation, 7);
            assert_eq!(frame1.logical_size(), [200, 140]);
            assert_eq!(frame1.physical_size(), [200, 140]);
            tracker.finish_render(&frame1);

            let spec2 = PopupOpenSpec {
                input_region: None,
                slot: PopupSlot::Tooltip,
                generation: 7,
                anchor_rect: Rect::new(140.0, 60.0, 80.0, 24.0),
                placed_origin: Some([12.0, 40.0]),
                logical_size: [220, 160],
                grab: false,
                opened_input_ns: 2_000,
            };
            slots.open_popup(spec2, true, &comp_tx, &ui_tx, |_, _| {}, &mut ops);
            if !supports_reposition {
                drain_into_tracker(&comp_rx, &mut tracker);
                slots.on_popup_cleared(PopupSlot::Tooltip, 7, true, &comp_tx, &ui_tx, |_, _| {}, &mut ops);
            }

            let active_tag = if supports_reposition {
                assert!(
                    ops.ops.iter().any(|op| matches!(op, RecordedPopupOp::Reposition(t, [220, 160], 1) if *t == tag1)),
                    "xdg_shell v3+ must reposition live popup in-place: {:?}",
                    ops.ops
                );
                assert!(
                    !ops.ops.iter().any(|op| matches!(op, RecordedPopupOp::Destroy(_))),
                    "in-place reposition must not destroy live popup: {:?}",
                    ops.ops
                );
                tag1
            } else {
                let tag2 = PopupTag { slot: PopupSlot::Tooltip, generation: 7, mapping_id: 2 };
                assert!(!slots.matches_active(tag1), "retired mapping tag must not match remapped popup");
                assert!(slots.matches_active(tag2));
                slots.on_surface_configure(tag1, 11, Box::new(NoopAck), 1.0, &comp_tx);
                tag2
            };

            let _ = comp_tx.send(CompMsg::PopupScene {
                slot: PopupSlot::Tooltip,
                generation: 7,
                scene: Arc::new(SceneTransaction::empty(Size::new(220.0, 160.0), 2.0)),
                opened_input_ns: 2_000,
            });
            slots.on_popup_configure(active_tag, 220, 160);
            slots.on_surface_configure(active_tag, 12, Box::new(NoopAck), 2.0, &comp_tx);
            drain_into_tracker(&comp_rx, &mut tracker);

            assert_eq!(tracker.closed_gen(), 0, "same-generation relayout must never retire generation 7");
            let frame2 = tracker.prepare_render(true).expect("relayout gen 7 replacement scene must render");
            assert_eq!(frame2.generation, 7);
            assert_eq!(frame2.logical_size(), [220, 160]);
            assert_eq!(frame2.physical_size(), [440, 320]);
            tracker.finish_render(&frame2);
        }
    }

    #[test]
    fn wayland_scroll_frame_separates_finger_from_continuous_and_ends_once_after_last_axis_stop() {
        let mut frame = ScrollFrame { source: Some(ScrollSource::Touchpad), ..ScrollFrame::default() };
        frame.record_axis(0, 6.0, 10);
        frame.record_axis(1, 8.0, 10);
        let (first, t0) = frame.take().expect("diagonal move");
        assert_eq!((first.source, first.phase, first.delta, t0), (ScrollSource::Touchpad, ScrollPhase::Update, ScrollDelta::Pixels([6.0, 8.0]), 10));

        frame.record_stop(Some(0), 20);
        frame.record_axis(1, 5.0, 20);
        let (mid, t1) = frame.take().expect("x stop while y continues");
        assert_eq!((mid.source, mid.phase, mid.delta, t1), (ScrollSource::Touchpad, ScrollPhase::Update, ScrollDelta::Pixels([0.0, 5.0]), 20));

        frame.record_stop(Some(1), 30);
        let (end, t2) = frame.take().expect("last axis stop with zero delta and no source event");
        assert_eq!((end.source, end.phase, end.delta, t2), (ScrollSource::Touchpad, ScrollPhase::End, ScrollDelta::Pixels([0.0, 0.0]), 30));

        frame.source = Some(ScrollSource::Wheel);
        frame.record_axis(1, 10.0, 40);
        let (cont, _) = frame.take().expect("continuous/wheel stays non-touchpad");
        assert_eq!((cont.source, cont.delta), (ScrollSource::Wheel, ScrollDelta::Pixels([0.0, 10.0])));

        frame.source = Some(ScrollSource::Touchpad);
        frame.record_axis(0, 6.0, 50);
        assert_eq!(frame.take().unwrap().0.phase, ScrollPhase::Update);
        frame.record_stop(Some(0), 60);
        assert_eq!(frame.take().unwrap().0.phase, ScrollPhase::End, "a wheel turn before it does not keep a sideways swipe open");
    }

    #[test]
    fn wayland_pinch_ignores_non_two_finger_pinches_and_forwards_two_finger_pinches() {
        let mut clock = WaylandEventClock::default();
        let mut active = false;
        assert!(wayland_pinch_input(WaylandPinch::Begin { time: 400, fingers: 3 }, &mut active, 2.0, &mut clock, 400_000_000).is_none());
        assert!(wayland_pinch_input(WaylandPinch::Update { time: 420, dx: 4.0, dy: -2.0, scale: 0.65, rotation: 15.0 }, &mut active, 2.0, &mut clock, 420_000_000).is_none());
        assert!(wayland_pinch_input(WaylandPinch::End { time: 440, cancelled: false }, &mut active, 2.0, &mut clock, 440_000_000).is_none());
        assert!(wayland_pinch_input(WaylandPinch::Begin { time: 460, fingers: 4 }, &mut active, 2.0, &mut clock, 460_000_000).is_none());
        assert!(wayland_pinch_input(WaylandPinch::End { time: 480, cancelled: true }, &mut active, 2.0, &mut clock, 480_000_000).is_none());

        let begin2 = wayland_pinch_input(WaylandPinch::Begin { time: 500, fingers: 2 }, &mut active, 2.0, &mut clock, 500_000_000).unwrap();
        let update = wayland_pinch_input(
            WaylandPinch::Update { time: 560, dx: 4.0, dy: -2.0, scale: 0.65, rotation: 15.0 },
            &mut active, 2.0, &mut clock, 560_000_000,
        ).unwrap();
        let end = wayland_pinch_input(WaylandPinch::End { time: 600, cancelled: false }, &mut active, 2.0, &mut clock, 600_000_000).unwrap();
        assert!(wayland_pinch_input(WaylandPinch::Update { time: 605, dx: 1.0, dy: 0.0, scale: 0.9, rotation: 0.0 }, &mut active, 2.0, &mut clock, 605_000_000).is_none());
        let _ = wayland_pinch_input(WaylandPinch::Begin { time: 610, fingers: 2 }, &mut active, 2.0, &mut clock, 610_000_000).unwrap();
        let cancel = wayland_pinch_input(WaylandPinch::End { time: 620, cancelled: true }, &mut active, 2.0, &mut clock, 620_000_000).unwrap();
        assert!(matches!(begin2, RouterInput::Pinch { phase: GesturePhase::Begin, explicit_end: true, time_ns: 500_000_000, .. }));
        assert!(matches!(update, RouterInput::Pinch {
            phase: GesturePhase::Update, delta_logical: [4.0, -2.0], gesture_scale: Some(s), rotation_radians: r, time_ns: 560_000_000, ..
        } if (s - 0.65).abs() < 1e-6 && (r - 15.0f32.to_radians()).abs() < 1e-6));
        assert!(matches!(end, RouterInput::Pinch { phase: GesturePhase::End, time_ns: 600_000_000, .. }));
        assert!(matches!(cancel, RouterInput::Pinch { phase: GesturePhase::Cancel, time_ns: 620_000_000, .. }));
    }
}

#[cfg(test)]
#[path = "seat_wire_test.rs"]
mod seat_wire_test;
