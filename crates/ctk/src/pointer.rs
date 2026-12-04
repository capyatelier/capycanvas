use ctk_scene::CursorIcon;

use crate::dispatch::PointerSource;
use crate::text_edit::KeyModifiers;

pub const LONG_PRESS_NS: u64 = 500_000_000;
pub const LONG_PRESS_SLOP: f32 = 8.0;

pub const fn resolve_cursor(
    os_edge: Option<CursorIcon>,
    capture: Option<CursorIcon>,
    hovered: Option<CursorIcon>,
    canvas_hint: CursorIcon,
) -> CursorIcon {
    if let Some(edge) = os_edge {
        return edge;
    }
    if let Some(cap) = capture {
        return cap;
    }
    if let Some(hov) = hovered {
        return hov;
    }
    canvas_hint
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::MouseButton;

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
