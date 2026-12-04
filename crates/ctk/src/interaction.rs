use std::ops::{BitAnd, BitOr, BitOrAssign};

/// Bitflag set describing a widget's active interaction states.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Interaction(u16);

impl Interaction {
    pub const NONE: Self = Self(0);
    pub const HOVER: Self = Self(1 << 0);
    pub const PRESSED: Self = Self(1 << 1);
    pub const FOCUSED: Self = Self(1 << 2);
    pub const SELECTED: Self = Self(1 << 3);
    pub const DISABLED: Self = Self(1 << 4);

    const MASK: u16 = 0x1f;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interaction_flags_combine_and_clear() {
        let mut s = Interaction::HOVER | Interaction::SELECTED;
        s.set(Interaction::FOCUSED, true);
        s.remove(Interaction::HOVER);
        assert!(s.contains(Interaction::SELECTED | Interaction::FOCUSED));
        assert!(!s.contains(Interaction::HOVER));
        assert!(s.with(Interaction::DISABLED, true).contains(Interaction::DISABLED));
    }
}
