use ctk_scene::Rect;

use crate::pointer::CursorDecision;

use crate::text_edit::ImeCursorState;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Epoch(u64);

impl Epoch {
    pub const ZERO: Self = Self(0);

    pub const fn raw(self) -> u64 {
        self.0
    }

    pub fn bump(&mut self) -> Self {
        self.0 = self.0.wrapping_add(1);
        *self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tracked<T> {
    value: T,
    epoch: Epoch,
}

impl<T> Tracked<T> {
    pub const fn new(value: T) -> Self {
        Self { value, epoch: Epoch::ZERO }
    }

    pub const fn get(&self) -> &T {
        &self.value
    }

    pub const fn epoch(&self) -> Epoch {
        self.epoch
    }

    pub fn set(&mut self, next: T) -> bool
    where
        T: PartialEq,
    {
        if self.value == next {
            return false;
        }
        self.value = next;
        self.epoch.bump();
        true
    }

    pub fn mutate<R>(&mut self, f: impl FnOnce(&mut T) -> (bool, R)) -> R {
        let (changed, out) = f(&mut self.value);
        if changed {
            self.epoch.bump();
        }
        out
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShellEpochs {
    pub scene: Epoch,
    pub interaction: Epoch,
    pub motion: Epoch,
    pub a11y: Epoch,
    pub ime: Epoch,
    pub cursor: Epoch,
}

impl ShellEpochs {
    pub fn bump_scene(&mut self) {
        self.scene.bump();
    }

    pub fn bump_interaction(&mut self) {
        self.interaction.bump();
        self.scene.bump();
    }

    pub fn bump_ime(&mut self) {
        self.ime.bump();
        self.scene.bump();
    }

    pub fn bump_a11y(&mut self) {
        self.a11y.bump();
    }

    pub fn bump_cursor(&mut self) {
        self.cursor.bump();
    }

    pub fn bump_motion(&mut self) {
        self.motion.bump();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PopupSlot {
    Menu,
    Tooltip,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupSurfaceSpec {
    pub id: u64,
    pub anchor_rect: Rect,
    pub placed_origin: Option<[f32; 2]>,
    pub logical_size: [u32; 2],
    pub grab: bool,
    pub opened_input_ns: u64,
    pub content_rev: u64,
    pub scale_bits: u32,
}

impl PopupSurfaceSpec {
    pub fn surface_changed(&self, prev: &Self) -> bool {
        self.id != prev.id
            || self.anchor_rect != prev.anchor_rect
            || self.placed_origin != prev.placed_origin
            || self.logical_size != prev.logical_size
            || self.grab != prev.grab
            || self.scale_bits != prev.scale_bits
    }

    pub fn content_changed(&self, prev: &Self) -> bool {
        self.id != prev.id
            || self.content_rev != prev.content_rev
            || self.logical_size != prev.logical_size
            || self.scale_bits != prev.scale_bits
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DesiredPlatformState {
    pub cursor: CursorDecision,
    pub ime: Option<ImeCursorState>,
    pub menu_popup: Option<PopupSurfaceSpec>,
    pub tooltip_popup: Option<PopupSurfaceSpec>,
    pub a11y_epoch: Epoch,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlatformDiff {
    pub cursor: Option<CursorDecision>,
    pub ime: Option<Option<ImeCursorState>>,
    pub menu_popup: Option<Option<PopupSurfaceSpec>>,
    pub tooltip_popup: Option<Option<PopupSurfaceSpec>>,
    pub a11y_changed: bool,
}

impl PlatformDiff {
    pub fn is_empty(&self) -> bool {
        self.cursor.is_none()
            && self.ime.is_none()
            && self.menu_popup.is_none()
            && self.tooltip_popup.is_none()
            && !self.a11y_changed
    }
}

#[derive(Clone, Debug, Default)]
pub struct PlatformReconciler {
    applied: Option<DesiredPlatformState>,
}

impl PlatformReconciler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn applied(&self) -> Option<&DesiredPlatformState> {
        self.applied.as_ref()
    }

    pub fn reconcile(&mut self, desired: &DesiredPlatformState) -> PlatformDiff {
        let Some(prev) = &self.applied else {
            self.applied = Some(desired.clone());
            return PlatformDiff {
                cursor: Some(desired.cursor),
                ime: Some(desired.ime.clone()),
                menu_popup: desired.menu_popup.map(Some),
                tooltip_popup: desired.tooltip_popup.map(Some),
                a11y_changed: true,
            };
        };
        let diff = PlatformDiff {
            cursor: (prev.cursor != desired.cursor).then_some(desired.cursor),
            ime: (prev.ime != desired.ime).then_some(desired.ime.clone()),
            menu_popup: (prev.menu_popup != desired.menu_popup).then_some(desired.menu_popup),
            tooltip_popup: (prev.tooltip_popup != desired.tooltip_popup)
                .then_some(desired.tooltip_popup),
            a11y_changed: prev.a11y_epoch != desired.a11y_epoch,
        };
        if !diff.is_empty() {
            self.applied = Some(desired.clone());
        }
        diff
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_bumps_only_on_change_and_reconciler_emits_deltas() {
        let mut t = Tracked::new(10u32);
        assert!(!t.set(10));
        assert_eq!(t.epoch(), Epoch::ZERO);
        assert!(t.set(11));
        assert_eq!(t.epoch().raw(), 1);

        let mut rec = PlatformReconciler::new();
        let mut desired = DesiredPlatformState {
            cursor: CursorDecision::uniform(ctk_scene::CursorIcon::Default),
            ..Default::default()
        };
        let first = rec.reconcile(&desired);
        assert_eq!(first.cursor, Some(CursorDecision::uniform(ctk_scene::CursorIcon::Default)));
        assert!(first.a11y_changed);

        let second = rec.reconcile(&desired);
        assert!(second.is_empty());

        desired.cursor = CursorDecision::uniform(ctk_scene::CursorIcon::Pointer);
        let third = rec.reconcile(&desired);
        assert_eq!(third.cursor, Some(CursorDecision::uniform(ctk_scene::CursorIcon::Pointer)));
        assert!(!third.a11y_changed);
    }
}
