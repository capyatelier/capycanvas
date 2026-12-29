//! Transient application interaction state. Never saved in a workspace and
//! never mixed into the high-rate pen history queue.
use crate::{ContactPhase, UiChange};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modifiers {
    /// Ctrl on Linux/Windows; Ctrl or Command where supplied by the host.
    pub command: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Whether a focused native button, switch, check box or list row takes `key`
/// for its own activation instead of the canvas.
pub fn control_takes_key(key: &str, modifiers: Modifiers, keyboard_focus: bool) -> bool {
    !modifiers.command && !modifiers.alt && match key.to_ascii_lowercase().as_str() {
        "enter" => true,
        " " | "space" => keyboard_focus,
        _ => false,
    }
}

pub fn settings_search_key(key: &str, modifiers: Modifiers, editing: bool, capturing: bool) -> bool {
    !editing && !capturing && !modifiers.command && !modifiers.alt
        && key.chars().count() == 1
        && key.chars().all(|c| !c.is_control() && !c.is_whitespace())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerKind {
    Pen,
    Mouse,
    Touch,
}

impl From<layer_engine::ToolKind> for PointerKind {
    fn from(tool: layer_engine::ToolKind) -> Self {
        match tool {
            layer_engine::ToolKind::Mouse => Self::Mouse,
            layer_engine::ToolKind::Finger => Self::Touch,
            _ => Self::Pen,
        }
    }
}

/// The system's choice for a stylus gesture, such as an Apple Pencil double-tap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StylusAction {
    SwitchEraser,
    SwitchPrevious,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PenButton {
    Primary,
    Secondary,
    Tertiary,
}
impl PenButton {
    pub fn trigger(self) -> &'static str {
        match self {
            Self::Primary => "pen.button.primary",
            Self::Secondary => "pen.button.secondary",
            Self::Tertiary => "pen.button.tertiary",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollAmount {
    Detents([f32; 2]),
    Pixels([f32; 2]),
}

#[derive(Clone, Debug, Default)]
pub struct ScrollResult {
    pub change: crate::UiChange,
    pub pan_logical: Option<[f32; 2]>,
}

#[derive(Clone, Debug, Default)]
pub struct GlidePanStep {
    pub change: crate::UiChange,
    pub moved: bool,
    pub can_continue: bool,
}

impl ScrollAmount {
    const DETENT_PX: f32 = 40.0;

    pub fn logical_pixels(self) -> [f32; 2] {
        match self {
            Self::Detents(detents) => detents.map(|d| d * Self::DETENT_PX),
            Self::Pixels(pixels) => pixels,
        }
    }
}

fn default_hold_ms() -> u32 { contact_gestures::DEFAULT_HOLD_MS }
fn default_double_tap_ms() -> u32 { contact_gestures::DEFAULT_DOUBLE_TAP_MS }
fn default_slop() -> f32 { contact_gestures::DEFAULT_SLOP }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TouchPolicy {
    #[serde(rename = "tap_ms", default = "default_hold_ms")]
    pub hold_ms: u32,
    #[serde(default = "default_double_tap_ms")]
    pub double_tap_ms: u32,
    #[serde(default = "default_slop")]
    pub slop: f32,
}
impl Default for TouchPolicy {
    fn default() -> Self {
        Self::from(contact_gestures::Policy::logical(1.0))
    }
}

pub(crate) use contact_gestures::{Contacts as TouchGestures, Intent as TouchGesture};
impl TouchPolicy {
    pub fn logical(scale: f32) -> Self {
        Self::from(contact_gestures::Policy::logical(scale))
    }
    pub fn system(long_press_ms: Option<u32>, drag_threshold: Option<u32>, scale: f32) -> Self {
        Self::from(contact_gestures::Policy::system(long_press_ms, drag_threshold, scale))
    }
    pub fn resolve(
        touch_slop_pt: Option<f32>,
        drag_threshold: Option<u32>,
        long_press_ms: Option<u32>,
        double_tap_ms: Option<u32>,
        scale: f32,
    ) -> Self {
        Self::from(contact_gestures::Policy::resolve(touch_slop_pt, drag_threshold, long_press_ms, double_tap_ms, scale))
    }
    pub fn scaled(self, scale: f32) -> Self {
        Self::from(contact_gestures::Policy::from(self).scaled(scale))
    }
    pub const fn hold_ns(self) -> u64 { self.hold_ms as u64 * 1_000_000 }
    pub const fn double_tap_ns(self) -> u64 { self.double_tap_ms as u64 * 1_000_000 }
}
impl From<contact_gestures::Policy> for TouchPolicy {
    fn from(policy: contact_gestures::Policy) -> Self {
        Self { hold_ms: policy.hold_ms, double_tap_ms: policy.double_tap_ms, slop: policy.slop }
    }
}
impl From<TouchPolicy> for contact_gestures::Policy {
    fn from(policy: TouchPolicy) -> Self {
        Self { hold_ms: policy.hold_ms, double_tap_ms: policy.double_tap_ms, slop: policy.slop }
    }
}
impl From<ContactPhase> for contact_gestures::Phase {
    fn from(phase: ContactPhase) -> Self { match phase {
        ContactPhase::Down => Self::Down, ContactPhase::Move => Self::Move,
        ContactPhase::Up => Self::Up, ContactPhase::Cancel => Self::Cancel,
    } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerButton {
    Primary,
    Secondary,
    Pan,
    Other,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ChromeFacts {
    /// Native title-bar grab (or DOM header contact), including WM-owned grabs.
    pub held: bool,
    /// Native tool-tile DND only. DragWorkspace owns its own Zen lifecycle.
    pub dragging: bool,
    pub popup_open: bool,
    #[serde(default)]
    pub opens_popup: bool,
    /// Actual animated columns from shared layout, for outside contact.
    #[serde(default)]
    pub expanded_panel: Option<crate::PanelExpansion>,
    /// Actual animated content drawer; origin hit-testing stays in Rust.
    #[serde(default)]
    pub content_drawer: Option<crate::Bounds>,
    #[serde(default)]
    pub drawer_connection: Option<crate::Bounds>,
    #[serde(default)]
    pub quick_menu: Option<crate::Bounds>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quick_menu_tabs: Vec<crate::Bounds>,
    #[serde(default)]
    pub keep_quick_menu: bool,
    /// Native/DOM tab hit for the current contact; labels have host-measured widths.
    #[serde(default)]
    pub contact_tab: Option<crate::Panel>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChromeEvent {
    Refresh,
    Motion,
    Contact { position: [f32; 2] },
}

/// Positions are logical window units for chrome, physical canvas pixels for
/// pointers. Native timestamps, coalesced samples and pointer capture stay in
/// adapters. One pointer event chooses the route for its entire history batch.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiInput {
    Chrome {
        event: ChromeEvent,
        facts: ChromeFacts,
        viewport: [f32; 2],
    },
    Key {
        key: String,
        #[serde(default)]
        latin: Option<String>,
        pressed: bool,
        #[serde(default)]
        repeat: bool,
        #[serde(default)]
        modifiers: Modifiers,
        #[serde(default)]
        editing: bool,
        #[serde(default)]
        divider: Option<u32>,
    },
    Pointer {
        id: u64,
        phase: ContactPhase,
        kind: PointerKind,
        button: PointerButton,
        position: [f32; 2],
        #[serde(default)]
        time_ns: u64,
    },
    TrackpadTouch {
        id: u64,
        phase: ContactPhase,
        position: [f32; 2],
        time_ns: u64,
    },
    LayerTouch {
        surface: u64,
        id: u64,
        phase: ContactPhase,
        position: [f32; 2],
        row: Option<u64>,
        time_ns: u64,
    },
    ColorTouch {
        surface: u64,
        id: u64,
        phase: ContactPhase,
        position: [f32; 2],
        time_ns: u64,
    },
    EdgeContact {
        id: u64,
        phase: ContactPhase,
        kind: PointerKind,
        contact: crate::EdgeContact,
        position: [f32; 2],
        viewport: [f32; 2],
        time_ns: u64,
    },
    EdgeDoublePress {
        kind: PointerKind,
        contact: crate::EdgeContact,
        #[serde(default)]
        previous_position: Option<[f32; 2]>,
        position: [f32; 2],
        viewport: [f32; 2],
    },
    PenButton {
        button: PenButton,
        pressed: bool,
    },
    StylusAction {
        action: StylusAction,
    },
    Axes {
        pan: [f32; 2],
        zoom: f32,
    },
    CursorLeave,
    ReleaseKeys,
    /// Focus loss/unmap cancels canvas ownership; the host queues its last raw
    /// pen sample as Cancel when `cancel_paint` is returned.
    Blur,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct InputReply {
    pub change: UiChange,
    pub handled: bool,
    pub paint: bool,
    pub cancel_paint: bool,
    pub paint_cancelled: bool,
    pub dismiss_popups: bool,
    pub chrome_hidden: bool,
    /// Whether to show the standalone Capy while chrome is hidden.
    pub keep_zen_button: bool,
    pub pan_cursor: bool,
    pub navigation_cursor: Option<NavigationMode>,
    pub edge_hold: bool,
    pub edge_cursor: Option<&'static str>,
    pub edge_select_on_release: bool,
    pub edge_pending: bool,
    pub edge_retired: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NavigationMode {
    #[default]
    Pan,
    Zoom,
    ZoomOut,
    Rotate,
    BrushSize,
    BrushSizeFromSmallest,
    BrushDiameter,
    BrushDiameterFromSmallest,
    PickLayer,
    StraightLine,
}
impl NavigationMode {
    pub(crate) const fn resizes_brush(self) -> bool { matches!(self, Self::BrushSize | Self::BrushSizeFromSmallest) || self.drags_diameter() }
    pub(crate) const fn drags_diameter(self) -> bool { matches!(self, Self::BrushDiameter | Self::BrushDiameterFromSmallest) }
    pub(crate) const fn starts_from_smallest(self) -> bool { matches!(self, Self::BrushSizeFromSmallest | Self::BrushDiameterFromSmallest) }
}

#[derive(Clone, Copy)]
pub(crate) struct NavigationContact {
    pub mode: NavigationMode,
    pub origin: [f32; 2],
    pub dragged: bool,
    pub zoom: crate::ZoomToolSettings,
    pub brush_size: Option<crate::session::brush_size_drag::BrushSizeDrag>,
}

#[derive(Clone, Copy)]
pub(crate) struct PointerContact {
    pub id: u64,
    pub kind: PointerKind,
    pub paint: bool,
    pub position: [f32; 2],
    pub navigation: Option<NavigationContact>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ToolChoice {
    pub canvas: crate::LayerCanvasTool,
    pub preset: u32,
    pub erasing: bool,
}

/// What a momentary binding replaced, restored on release.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Restore {
    Toggle(crate::CommandId, bool),
    Slot(crate::ColorSlot),
    Tool(ToolChoice),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TouchCancelReason {
    #[default]
    Rollback,
    KeepView,
    Turn,
}

#[derive(Clone)]
pub(crate) struct GestureCamera {
    pub camera: crate::Camera,
    pub previous_view: Option<crate::session::ViewPosition>,
    pub initial_fit: bool,
    pub last_revision: u64,
    pub moved: bool,
    pub rollback_armed: bool,
    pub keep_view: bool,
    pub members: Vec<(u64, [f32; 2])>,
}

/// A tool or mode key held down: releasing it after use returns to `restore`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Spring {
    pub key: String,
    pub restore: Restore,
    pub used: bool,
}

#[derive(Default)]
pub(crate) struct Interaction {
    pub modifiers: Modifiers,
    pub hidden: bool,
    pub navigation: Option<(String, NavigationMode)>,
    pub navigation_tap: bool,
    pub keep_chrome_until_contact: bool,
    pub facts: ChromeFacts,
    pub viewport: Option<[f32; 2]>,
    pub pointer: Option<PointerContact>,
    pub secondary_pointer: Option<(u64, PointerButton)>,
    pub keys: std::collections::BTreeSet<String>,
    pub holds: Vec<(String, crate::UiAction)>,
    pub held_tool: Option<crate::UiAction>,
    pub momentary: Vec<(String, Restore)>,
    pub restores: Vec<Restore>,
    /// The eraser end's tool stays in use while that end is near the tablet.
    pub eraser_end: bool,
    /// Regions a hold changed outside `input`, reported by the next frame.
    pub hold_regions: u32,
    /// Keys held down, oldest first, by their canonical names.
    pub pressed: Vec<String>,
    /// Modifier keys in effect, by token, with the action each holds.
    pub modifier_holds: Vec<(String, String)>,
    /// Modifier keys an explicit tool choice ended, ignored until released.
    pub suppressed: Vec<String>,
    pub capture_suppressed: Vec<String>,
    pub spring: Option<Spring>,
    pub hold_base: Option<ToolChoice>,
    /// The current and previous tools the artist chose, ignoring holds.
    pub tools: [Option<ToolChoice>; 2],
    pub applying_hold: bool,
    pub gesture_camera: Option<GestureCamera>,
    pub touch_policy: TouchPolicy,
    pub axes: NavigationAxes,
}

#[derive(Default)]
pub(crate) struct NavigationAxes {
    pan: [f32; 2],
    zoom: f32,
    last_ns: Option<u64>,
}
impl NavigationAxes {
    const DEAD_ZONE: f32 = 0.15;
    fn shaped(value: f32) -> f32 {
        let magnitude = ((value.abs() - Self::DEAD_ZONE) / (1. - Self::DEAD_ZONE)).clamp(0., 1.);
        magnitude * magnitude * value.signum()
    }
    pub fn set(&mut self, pan: [f32; 2], zoom: f32) -> Result<bool, String> {
        if !pan.into_iter().chain([zoom]).all(|v| v.is_finite() && v.abs() <= 1.) {
            return Err("Axis values must be between -1 and 1".into());
        }
        let length = pan[0].hypot(pan[1]);
        let radial = if length > Self::DEAD_ZONE { Self::shaped(length) / length } else { 0. };
        self.pan = pan.map(|v| v * radial);
        self.zoom = Self::shaped(zoom);
        if !self.active() {
            self.last_ns = None;
        }
        Ok(self.active())
    }
    pub fn active(&self) -> bool {
        self.pan != [0.; 2] || self.zoom != 0.
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    pub fn advance(&mut self, now_ns: u64) -> Option<([f32; 2], f32)> {
        if !self.active() {
            return None;
        }
        let dt = self.last_ns.map_or(0., |last| now_ns.saturating_sub(last) as f32 / 1e9).min(0.1);
        self.last_ns = Some(now_ns);
        (dt > 0.).then(|| (self.pan.map(|v| v * dt), self.zoom * dt))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_search_preserves_text_and_respects_native_ownership() {
        let plain = Modifiers::default();
        for key in ["p", "P", "é", "日", "/"] {
            assert!(settings_search_key(key, plain, false, false), "{key}");
            assert!(settings_search_key(key, Modifiers { shift: true, ..plain }, false, false));
            assert!(!settings_search_key(key, plain, true, false));
            assert!(!settings_search_key(key, plain, false, true));
            assert!(!settings_search_key(key, Modifiers { command: true, ..plain }, false, false));
            assert!(!settings_search_key(key, Modifiers { alt: true, ..plain }, false, false));
        }
        for key in ["", " ", "\t", "\n", "\u{1b}", "\u{7f}", "arrowup", "home", "enter", "f1", "f24"] {
            assert!(!settings_search_key(key, plain, false, false), "{key:?}");
        }
    }

    #[test]
    fn space_activates_only_a_keyboard_focused_control_and_enter_always_does() {
        let plain = Modifiers::default();
        assert!(control_takes_key(" ", plain, true));
        assert!(!control_takes_key(" ", plain, false), "a clicked button leaves Space to the canvas");
        assert!(control_takes_key("Enter", plain, false) && control_takes_key("enter", plain, true));
        assert!(!control_takes_key(" ", Modifiers { command: true, ..plain }, true));
        assert!(!control_takes_key("Enter", Modifiers { alt: true, ..plain }, false));
        assert!(control_takes_key(" ", Modifiers { shift: true, ..plain }, true));
        assert!(!control_takes_key("a", plain, true));
    }
}
