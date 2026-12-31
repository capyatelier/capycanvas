use std::ops::{BitAnd, BitOr, BitOrAssign};

use accesskit::NodeId;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Interaction(u16);

impl Interaction {
    pub const NONE: Self = Self(0);
    pub const HOVER: Self = Self(1 << 0);
    pub const PRESSED: Self = Self(1 << 1);
    pub const FOCUSED: Self = Self(1 << 2);
    pub const SELECTED: Self = Self(1 << 3);
    pub const DISABLED: Self = Self(1 << 4);
    pub const FOCUS_VISIBLE: Self = Self(1 << 5);
    pub const CONTACT: Self = Self(1 << 6);
    pub const MENU_OPEN: Self = Self(1 << 7);

    const MASK: u16 = 0xff;

    pub const fn bits(self) -> u16 { self.0 }
    pub const fn is_empty(self) -> bool { self.0 == 0 }
    pub const fn contains(self, other: Self) -> bool { (self.0 & other.0) == other.0 }
    pub const fn intersects(self, other: Self) -> bool { (self.0 & other.0) != 0 }
    pub const fn is_hovered(self) -> bool { self.contains(Self::HOVER) }
    pub const fn is_pressed(self) -> bool { self.contains(Self::PRESSED) }
    pub const fn is_focused(self) -> bool { self.contains(Self::FOCUSED) }
    pub const fn is_selected(self) -> bool { self.contains(Self::SELECTED) }
    pub const fn is_disabled(self) -> bool { self.contains(Self::DISABLED) }
    pub const fn is_focus_visible(self) -> bool { self.contains(Self::FOCUS_VISIBLE) }
    pub const fn is_contacted(self) -> bool { self.contains(Self::CONTACT) }
    pub const fn is_menu_open(self) -> bool { self.contains(Self::MENU_OPEN) }
    pub fn insert(&mut self, flag: Self) { self.0 |= flag.0 & Self::MASK; }
    pub fn remove(&mut self, flag: Self) { self.0 &= !flag.0; }
    pub fn set(&mut self, flag: Self, enabled: bool) {
        if enabled { self.insert(flag); } else { self.remove(flag); }
    }
    pub const fn with(self, flag: Self, enabled: bool) -> Self {
        if enabled { Self(self.0 | (flag.0 & Self::MASK)) } else { Self(self.0 & !flag.0) }
    }
}

impl BitOr for Interaction {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self { Self((self.0 | rhs.0) & Self::MASK) }
}

impl BitOrAssign for Interaction {
    fn bitor_assign(&mut self, rhs: Self) { self.insert(rhs); }
}

impl BitAnd for Interaction {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self { Self(self.0 & rhs.0) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InteractionSnapshot<O, T> {
    pub hovered: Option<(O, T)>,
    pub pressed: Option<(O, T)>,
    pub contact: Option<(O, T)>,
    pub focused_node: Option<NodeId>,
    pub focus_visible: bool,
    pub menu_opener: Option<NodeId>,
}

impl<O, T> Default for InteractionSnapshot<O, T> {
    fn default() -> Self { Self::empty() }
}

impl<O, T> InteractionSnapshot<O, T> {
    pub const fn empty() -> Self {
        Self { hovered: None, pressed: None, contact: None, focused_node: None, focus_visible: false, menu_opener: None }
    }

    pub fn for_node(&self, node: NodeId) -> Interaction {
        let focused = if self.focused_node == Some(node) {
            Interaction::FOCUSED.with(Interaction::FOCUS_VISIBLE, self.focus_visible)
        } else {
            Interaction::NONE
        };
        focused.with(Interaction::MENU_OPEN, self.menu_opener == Some(node))
    }

    pub fn for_target(&self, target: &T, node: Option<NodeId>) -> Interaction
    where
        T: PartialEq,
    {
        self.for_matching(node, |(_, t)| t == target)
    }

    pub fn for_owned_target(&self, owner: &O, target: &T, node: Option<NodeId>) -> Interaction
    where
        O: PartialEq,
        T: PartialEq,
    {
        self.for_matching(node, |(o, t)| o == owner && t == target)
    }

    fn for_matching(&self, node: Option<NodeId>, matches: impl Fn(&(O, T)) -> bool) -> Interaction {
        let mut state = node.map_or(Interaction::NONE, |id| self.for_node(id));
        if self.hovered.as_ref().is_some_and(&matches) { state.insert(Interaction::HOVER); }
        if self.pressed.as_ref().is_some_and(&matches) { state.insert(Interaction::PRESSED); }
        if self.contact.as_ref().is_some_and(&matches) { state.insert(Interaction::CONTACT); }
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interaction_flags_combine_and_clear() {
        let mut s = Interaction::HOVER | Interaction::SELECTED;
        s.set(Interaction::FOCUSED, true);
        s.set(Interaction::FOCUS_VISIBLE, true);
        s.remove(Interaction::HOVER);
        assert!(s.is_selected() && s.is_focused() && s.is_focus_visible());
        assert!(!s.is_hovered() && !s.is_pressed() && !s.is_disabled());
        assert!(s.with(Interaction::DISABLED, true).is_disabled());
    }

    #[test]
    fn snapshot_resolves_target_and_focus_visible() {
        let node = NodeId(42);
        let opener = NodeId(99);
        let snap = InteractionSnapshot {
            hovered: Some((1u8, "ok")),
            pressed: Some((1u8, "ok")),
            contact: Some((1u8, "touch")),
            focused_node: Some(node),
            focus_visible: true,
            menu_opener: Some(opener),
        };
        let state = snap.for_owned_target(&1, &"ok", Some(node));
        assert!(state.is_hovered() && state.is_pressed() && !state.is_contacted() && !state.is_menu_open());
        assert!(state.is_focused() && state.is_focus_visible());
        let menu = snap.for_owned_target(&1, &"other", Some(opener));
        assert!(menu.is_menu_open() && !menu.is_pressed() && !menu.is_contacted());
        let touched = snap.for_owned_target(&1, &"touch", None);
        assert!(touched.is_contacted() && !touched.is_pressed() && !touched.is_hovered());
        assert_eq!(snap.for_owned_target(&1, &"cancel", None), Interaction::NONE);
    }
}
