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

    const MASK: u16 = 0x3f;

    pub const fn bits(self) -> u16 { self.0 }
    pub const fn is_empty(self) -> bool { self.0 == 0 }
    pub const fn contains(self, other: Self) -> bool { (self.0 & other.0) == other.0 }
    pub const fn intersects(self, other: Self) -> bool { (self.0 & other.0) != 0 }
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
    pub focused_node: Option<NodeId>,
    pub focus_visible: bool,
}

impl<O, T> Default for InteractionSnapshot<O, T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<O, T> InteractionSnapshot<O, T> {
    pub const fn empty() -> Self {
        Self {
            hovered: None,
            pressed: None,
            focused_node: None,
            focus_visible: false,
        }
    }

    pub fn for_node(&self, node: NodeId) -> Interaction {
        if self.focused_node != Some(node) {
            return Interaction::NONE;
        }
        Interaction::FOCUSED.with(Interaction::FOCUS_VISIBLE, self.focus_visible)
    }

    pub fn for_target(&self, target: &T, node: Option<NodeId>) -> Interaction
    where
        T: PartialEq,
    {
        let mut state = node.map_or(Interaction::NONE, |id| self.for_node(id));
        if self.hovered.as_ref().is_some_and(|(_, t)| t == target) {
            state.insert(Interaction::HOVER);
        }
        if self.pressed.as_ref().is_some_and(|(_, t)| t == target) {
            state.insert(Interaction::PRESSED);
        }
        state
    }

    pub fn for_owned_target(&self, owner: &O, target: &T, node: Option<NodeId>) -> Interaction
    where
        O: PartialEq,
        T: PartialEq,
    {
        let mut state = node.map_or(Interaction::NONE, |id| self.for_node(id));
        if self.hovered.as_ref().is_some_and(|(o, t)| o == owner && t == target) {
            state.insert(Interaction::HOVER);
        }
        if self.pressed.as_ref().is_some_and(|(o, t)| o == owner && t == target) {
            state.insert(Interaction::PRESSED);
        }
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
        assert!(s.contains(Interaction::SELECTED | Interaction::FOCUSED | Interaction::FOCUS_VISIBLE));
        assert!(!s.contains(Interaction::HOVER));
        assert!(s.with(Interaction::DISABLED, true).contains(Interaction::DISABLED));
    }

    #[test]
    fn snapshot_resolves_target_and_focus_visible() {
        let node = NodeId(42);
        let snap = InteractionSnapshot {
            hovered: Some((1u8, "ok")),
            pressed: Some((1u8, "ok")),
            focused_node: Some(node),
            focus_visible: true,
        };
        let state = snap.for_owned_target(&1, &"ok", Some(node));
        assert!(state.contains(Interaction::HOVER | Interaction::PRESSED | Interaction::FOCUSED | Interaction::FOCUS_VISIBLE));
        assert_eq!(snap.for_owned_target(&1, &"cancel", None), Interaction::NONE);
    }
}
