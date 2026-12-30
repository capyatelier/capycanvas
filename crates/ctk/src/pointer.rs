use ctk_scene::CursorIcon;

use crate::dispatch::{PointerSource, PressId};
use crate::text_edit::KeyModifiers;

pub const LONG_PRESS_NS: u64 = contact_gestures::DEFAULT_HOLD_MS as u64 * 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorRole {
    Widget(accesskit::Role),
    NumericReadout { editing: bool },
    Handle { lifted: bool },
    Divider { columns: bool },
}

impl CursorRole {
    pub const fn icon(self) -> CursorIcon {
        use accesskit::Role;
        match self {
            Self::Widget(Role::Link) => CursorIcon::Pointer,
            Self::Widget(Role::TextInput | Role::MultilineTextInput | Role::SearchInput | Role::PasswordInput
                | Role::EmailInput | Role::PhoneNumberInput | Role::UrlInput)
                | Self::NumericReadout { editing: true } => CursorIcon::Text,
            Self::Widget(_) => CursorIcon::Default,
            Self::NumericReadout { editing: false } => CursorIcon::NsResize,
            Self::Handle { lifted: false } => CursorIcon::Grab,
            Self::Handle { lifted: true } => CursorIcon::Grabbing,
            Self::Divider { columns: true } => CursorIcon::ColResize,
            Self::Divider { columns: false } => CursorIcon::RowResize,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoverCursors { pub mouse: CursorIcon, pub pen: CursorIcon }
impl From<CursorIcon> for HoverCursors {
    fn from(icon: CursorIcon) -> Self { Self { mouse: icon, pen: icon } }
}
impl HoverCursors {
    pub(crate) fn for_source(self, source: Option<PointerSource>) -> CursorIcon {
        if matches!(source, Some(PointerSource::Pen { .. })) { self.pen } else { self.mouse }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CursorDevice { Pointer, Pen(u64) }
impl CursorDevice {
    pub const fn of(source: PointerSource) -> Option<Self> {
        match source {
            PointerSource::Mouse { .. } => Some(Self::Pointer),
            PointerSource::Pen { tool_id } => Some(Self::Pen(tool_id)),
            PointerSource::Touch { .. } => None,
        }
    }
}

pub const CURSOR_DEVICES: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CursorDecision {
    pub idle: CursorIcon,
    pub devices: [Option<(CursorDevice, CursorIcon)>; CURSOR_DEVICES],
}
impl CursorDecision {
    pub const fn uniform(icon: CursorIcon) -> Self { Self { idle: icon, devices: [None; CURSOR_DEVICES] } }
    pub fn for_device(&self, device: CursorDevice) -> CursorIcon {
        self.devices.iter().flatten().find(|(known, _)| *known == device).map_or(self.idle, |&(_, icon)| icon)
    }
    pub fn active(&self) -> CursorIcon {
        self.devices[0].map_or(self.idle, |(_, icon)| icon)
    }
}

pub const fn resolve_cursor(
    os_edge: Option<CursorIcon>,
    capture: Option<CursorIcon>,
    hovered: Option<CursorIcon>,
    canvas_hint: CursorIcon,
) -> CursorIcon {
    match (os_edge, capture, hovered) {
        (Some(icon), _, _) | (_, Some(icon), _) => icon,
        (_, _, Some(CursorIcon::Default | CursorIcon::Pointer)) if matches!(canvas_hint, CursorIcon::Progress) => canvas_hint,
        (_, _, Some(icon)) => icon,
        _ => canvas_hint,
    }
}

pub const fn allows_drag_scroll(source: PointerSource) -> bool {
    matches!(source, PointerSource::Touch { .. } | PointerSource::Pen { .. })
}

pub const fn allows_hover(source: PointerSource) -> bool {
    !matches!(source, PointerSource::Touch { .. })
}

pub const fn allows_long_press(source: PointerSource) -> bool {
    matches!(source, PointerSource::Touch { .. } | PointerSource::Pen { .. })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LongPressEvent {
    pub source: PointerSource,
    pub press: PressId,
    pub pos: [f32; 2],
    pub modifiers: KeyModifiers,
    pub now_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SecondaryClickEvent {
    pub source: PointerSource,
    pub pos: [f32; 2],
    pub modifiers: KeyModifiers,
    pub now_ns: u64,
}

pub trait ContentGestureRegion: Send + Sync {
    fn content_revision(&self, point: [f32; 2]) -> Option<u64>;
}

impl std::fmt::Debug for dyn ContentGestureRegion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("ContentGestureRegion") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::MouseButton;

    #[test]
    fn cursor_roles_match_gtk_controls() {
        use accesskit::Role;
        use CursorRole::{Divider, Handle, NumericReadout, Widget};
        for role in [Role::Button, Role::CheckBox, Role::Tab, Role::MenuItem, Role::MenuItemRadio,
            Role::Slider, Role::ScrollBar, Role::ListItem, Role::Label, Role::Image] {
            assert_eq!(Widget(role).icon(), CursorIcon::Default, "{role:?}");
        }
        for (role, expected) in [(Widget(Role::Link), CursorIcon::Pointer), (Widget(Role::TextInput), CursorIcon::Text),
            (NumericReadout { editing: true }, CursorIcon::Text), (NumericReadout { editing: false }, CursorIcon::NsResize),
            (Handle { lifted: false }, CursorIcon::Grab), (Handle { lifted: true }, CursorIcon::Grabbing),
            (Divider { columns: true }, CursorIcon::ColResize), (Divider { columns: false }, CursorIcon::RowResize)] {
            assert_eq!(role.icon(), expected);
        }
    }

    #[test]
    fn cursor_precedence_and_modality_rules() {
        assert_eq!(
            resolve_cursor(
                Some(CursorIcon::EwResize),
                Some(CursorIcon::Grabbing),
                Some(CursorIcon::Pointer),
                CursorIcon::Hidden,
            ),
            CursorIcon::EwResize
        );
        assert_eq!(
            resolve_cursor(
                None,
                Some(CursorIcon::Grabbing),
                Some(CursorIcon::Pointer),
                CursorIcon::Hidden,
            ),
            CursorIcon::Grabbing
        );
        assert_eq!(
            resolve_cursor(None, None, Some(CursorIcon::Pointer), CursorIcon::Hidden),
            CursorIcon::Pointer
        );
        assert_eq!(
            resolve_cursor(None, None, None, CursorIcon::Hidden),
            CursorIcon::Hidden
        );
        for (hovered, shown) in [(CursorIcon::Default, CursorIcon::Progress), (CursorIcon::Pointer, CursorIcon::Progress), (CursorIcon::Text, CursorIcon::Text)] {
            assert_eq!(resolve_cursor(None, None, Some(hovered), CursorIcon::Progress), shown);
        }

        let mouse = PointerSource::Mouse { button: MouseButton::Primary };
        let touch = PointerSource::Touch { id: 1 };
        let pen = PointerSource::Pen { tool_id: 2 };
        assert!(!allows_drag_scroll(mouse));
        assert!(allows_drag_scroll(touch));
        assert!(allows_drag_scroll(pen));
        assert!(allows_hover(mouse));
        assert!(!allows_hover(touch));
        assert!(allows_hover(pen));
        assert!(!allows_long_press(mouse));
        assert!(allows_long_press(touch));
        assert!(allows_long_press(pen));
    }
}
