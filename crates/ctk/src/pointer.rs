use std::hash::Hash;

use ctk_scene::CursorIcon;

use crate::dispatch::{DEFAULT_DRAG_SLOP, DoubleClickTracker, MouseButton, PointerPhase, PointerSource};
use crate::mount::{HitKey, MountRegistry};
use crate::update::PressGrant;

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
    pub target: HitKey,
    pub pos: [f32; 2],
    pub source: PointerSource,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DownRecognition {
    pub is_double_click: bool,
    pub is_secondary: bool,
}

#[derive(Clone, Debug)]
pub struct PointerSession {
    active_source: Option<PointerSource>,
    capture: Option<HitKey>,
    capture_cursor: Option<CursorIcon>,
    down_pos: [f32; 2],
    down_ns: u64,
    drag_slop: f32,
    dragging: bool,
    long_press_target: Option<HitKey>,
    long_press_due_ns: Option<u64>,
    long_press_fired: bool,
    double_click: DoubleClickTracker<HitKey>,
}

impl Default for PointerSession {
    fn default() -> Self {
        Self::new()
    }
}

impl PointerSession {
    pub fn new() -> Self {
        Self {
            active_source: None,
            capture: None,
            capture_cursor: None,
            down_pos: [0.0, 0.0],
            down_ns: 0,
            drag_slop: DEFAULT_DRAG_SLOP,
            dragging: false,
            long_press_target: None,
            long_press_due_ns: None,
            long_press_fired: false,
            double_click: DoubleClickTracker::new(),
        }
    }

    pub fn active_source(&self) -> Option<PointerSource> {
        self.active_source
    }

    pub fn capture(&self) -> Option<HitKey> {
        self.capture
    }

    pub fn capture_cursor(&self) -> Option<CursorIcon> {
        self.capture.and(self.capture_cursor)
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn next_timer_ns(&self) -> Option<u64> {
        self.long_press_due_ns
    }

    pub fn set_capture(&mut self, key: HitKey, cursor: Option<CursorIcon>) {
        self.capture = Some(key);
        self.capture_cursor = cursor;
    }

    pub fn release_capture(&mut self) {
        self.capture = None;
        self.capture_cursor = None;
        self.long_press_due_ns = None;
        self.long_press_target = None;
    }

    pub fn on_down(
        &mut self,
        source: PointerSource,
        hit: Option<HitKey>,
        cursor: Option<CursorIcon>,
        pos: [f32; 2],
        now_ns: u64,
        grant: Option<PressGrant>,
    ) -> (DownRecognition, Option<PressGrant>) {
        self.active_source = Some(source);
        self.down_pos = pos;
        self.down_ns = now_ns;
        self.dragging = false;
        self.long_press_fired = false;
        let is_secondary = matches!(source, PointerSource::Mouse { button: MouseButton::Secondary });
        let is_double_click = if !is_secondary
            && let Some(target) = hit
        {
            self.double_click.record(target, pos, now_ns)
        } else {
            self.double_click.clear();
            false
        };
        if allows_long_press(source)
            && let Some(target) = hit
        {
            self.long_press_target = Some(target);
            self.long_press_due_ns = Some(now_ns.saturating_add(LONG_PRESS_NS));
        } else {
            self.long_press_target = None;
            self.long_press_due_ns = None;
        }
        if let Some(target) = hit {
            self.capture_cursor = cursor;
            let _ = target;
        }
        (DownRecognition { is_double_click, is_secondary }, grant)
    }

    pub fn on_move(&mut self, source: PointerSource, pos: [f32; 2]) -> bool {
        if self.active_source != Some(source) {
            return false;
        }
        let dist = (pos[0] - self.down_pos[0]).hypot(pos[1] - self.down_pos[1]);
        if dist >= self.drag_slop {
            self.dragging = true;
        }
        if dist >= LONG_PRESS_SLOP {
            self.long_press_due_ns = None;
            self.long_press_target = None;
        }
        self.dragging
    }

    pub fn on_timer(&mut self, now_ns: u64) -> Option<LongPressEvent> {
        let due = self.long_press_due_ns?;
        if now_ns < due || self.long_press_fired {
            return None;
        }
        let target = self.long_press_target.take()?;
        let source = self.active_source?;
        self.long_press_due_ns = None;
        self.long_press_fired = true;
        Some(LongPressEvent { target, pos: self.down_pos, source })
    }

    pub fn on_end(&mut self, source: PointerSource, phase: PointerPhase) {
        if !matches!(phase, PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave) {
            return;
        }
        if self.active_source.is_none_or(|cur| cur == source || phase != PointerPhase::Up) {
            self.active_source = None;
            self.capture = None;
            self.capture_cursor = None;
            self.dragging = false;
            self.long_press_due_ns = None;
            self.long_press_target = None;
            self.long_press_fired = false;
        }
    }

    pub fn reconcile_mounts<K: Eq + Hash + Clone>(&mut self, mounts: &MountRegistry<K>) -> bool {
        let mut changed = false;
        if let Some(cap) = self.capture
            && !mounts.is_live(cap.mount)
        {
            self.capture = None;
            self.capture_cursor = None;
            changed = true;
        }
        if let Some(target) = self.long_press_target
            && !mounts.is_live(target.mount)
        {
            self.long_press_target = None;
            self.long_press_due_ns = None;
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            resolve_cursor(None, Some(CursorIcon::Grabbing), Some(CursorIcon::Pointer), CursorIcon::Hidden),
            CursorIcon::Grabbing
        );
        assert_eq!(
            resolve_cursor(None, None, Some(CursorIcon::Pointer), CursorIcon::Hidden),
            CursorIcon::Pointer
        );
        assert_eq!(resolve_cursor(None, None, None, CursorIcon::Hidden), CursorIcon::Hidden);

        assert!(!allows_drag_scroll(PointerSource::Mouse { button: MouseButton::Primary }));
        assert!(allows_drag_scroll(PointerSource::Touch { id: 1 }));
        assert!(allows_drag_scroll(PointerSource::Pen { tool_id: 7 }));
        assert!(!allows_hover(PointerSource::Touch { id: 1 }));
        assert!(allows_hover(PointerSource::Pen { tool_id: 7 }));
    }

    #[test]
    fn pointer_session_long_press_fires_for_pen_and_touch_not_mouse_and_survives_mount() {
        let mut mounts = MountRegistry::new();
        let m = mounts.mount(&"layers");
        let target = HitKey::new(m, 42);

        let mut session = PointerSession::new();
        let (_, grant) = session.on_down(
            PointerSource::Mouse { button: MouseButton::Primary },
            Some(target),
            Some(CursorIcon::Pointer),
            [10.0, 20.0],
            1_000,
            Some(PressGrant::from_native_boundary(
                crate::update::PressAuthority::Headless { contact_id: 1, press_gen: 1, serial: 99 },
            )),
        );
        assert_eq!(grant.and_then(|g| g.serial()), Some(99));
        assert_eq!(session.next_timer_ns(), None);

        let _ = session.on_down(
            PointerSource::Pen { tool_id: 5 },
            Some(target),
            Some(CursorIcon::Grab),
            [10.0, 20.0],
            1_000,
            None,
        );
        session.set_capture(target, Some(CursorIcon::Grab));
        assert_eq!(session.next_timer_ns(), Some(1_000 + LONG_PRESS_NS));
        assert_eq!(session.on_timer(1_000 + LONG_PRESS_NS - 1), None);
        let lp = session.on_timer(1_000 + LONG_PRESS_NS).unwrap();
        assert_eq!(lp.target, target);
        assert_eq!(lp.source, PointerSource::Pen { tool_id: 5 });

        assert!(!session.reconcile_mounts(&mounts));
        assert_eq!(session.capture(), Some(target));
        mounts.unmount(&"layers");
        assert!(session.reconcile_mounts(&mounts));
        assert_eq!(session.capture(), None);
    }
}
