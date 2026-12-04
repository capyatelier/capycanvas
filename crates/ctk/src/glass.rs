use std::collections::HashMap;
use std::hash::Hash;

use ctk_scene::{GlassMode, Radii, Rect};

use crate::window_chrome::concentric_window_radii;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StillBackdropRect {
    pub rect: Rect,
    pub radii: Radii,
}

pub fn clip_concentric_backdrops(backdrops: &mut Vec<StillBackdropRect>, viewport: [f32; 2], outer_corner_radius: f32) {
    if outer_corner_radius <= 0.0 { return; }
    let vp_rect = Rect::new(0.0, 0.0, viewport[0], viewport[1]);
    backdrops.retain_mut(|entry| {
        let clipped = entry.rect.intersect(vp_rect);
        if clipped.is_empty() { return false; }
        entry.rect = clipped;
        entry.radii = concentric_window_radii(clipped, entry.radii, viewport, outer_corner_radius);
        true
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassSurfaceState {
    Still,
    Moving,
    Settling { handoff_chrome_rev: u64 },
}

#[derive(Clone, Debug)]
pub struct GlassOwnership<K> {
    states: HashMap<K, GlassSurfaceState>,
    chrome_presented: u64,
}

impl<K> Default for GlassOwnership<K> {
    fn default() -> Self { Self { states: HashMap::new(), chrome_presented: 0 } }
}

impl<K: Copy + Eq + Hash> GlassOwnership<K> {
    pub fn new() -> Self { Self::default() }

    pub fn mark_moving(&mut self, id: K) -> bool {
        self.states.insert(id, GlassSurfaceState::Moving) != Some(GlassSurfaceState::Moving)
    }

    pub fn remove(&mut self, id: K) -> bool {
        self.states.remove(&id).is_some()
    }

    pub fn mark_settled(&mut self, id: K, handoff_chrome_rev: u64) -> bool {
        let target_rev = handoff_chrome_rev.max(self.chrome_presented.saturating_add(1));
        match self.states.get(&id).copied() {
            Some(GlassSurfaceState::Moving) => {
                self.states.insert(id, GlassSurfaceState::Settling { handoff_chrome_rev: target_rev });
                true
            }
            Some(GlassSurfaceState::Settling { handoff_chrome_rev }) if handoff_chrome_rev < target_rev => {
                self.states.insert(id, GlassSurfaceState::Settling { handoff_chrome_rev: target_rev });
                true
            }
            _ => false,
        }
    }

    pub fn mark_all_moving_settled(&mut self, handoff_chrome_rev: u64) -> bool {
        let target_rev = handoff_chrome_rev.max(self.chrome_presented.saturating_add(1));
        let mut changed = false;
        for state in self.states.values_mut() {
            if *state == GlassSurfaceState::Moving {
                *state = GlassSurfaceState::Settling { handoff_chrome_rev: target_rev };
                changed = true;
            }
        }
        changed
    }

    pub fn ack_chrome_presented(&mut self, rev: u64) -> bool {
        if rev > self.chrome_presented { self.chrome_presented = rev; }
        let mut transitioned = false;
        self.states.retain(|_, state| match *state {
            GlassSurfaceState::Settling { handoff_chrome_rev } if self.chrome_presented >= handoff_chrome_rev => {
                transitioned = true;
                false
            }
            GlassSurfaceState::Still => false,
            _ => true,
        });
        transitioned
    }

    pub fn state(&self, id: K) -> GlassSurfaceState { self.states.get(&id).copied().unwrap_or(GlassSurfaceState::Still) }

    pub fn mode_for(&self, id: K) -> GlassMode {
        match self.state(id) {
            GlassSurfaceState::Still => GlassMode::StillContentBlur,
            GlassSurfaceState::Moving | GlassSurfaceState::Settling { .. } => GlassMode::MovingOwnsBlur,
        }
    }

    pub fn include_in_embedded_backdrops(&self, id: K) -> bool {
        matches!(self.state(id), GlassSurfaceState::Still | GlassSurfaceState::Settling { .. })
    }

    pub fn surface_state(&self, id: K, moving: bool) -> (GlassMode, bool) {
        if moving {
            (GlassMode::MovingOwnsBlur, false)
        } else {
            (self.mode_for(id), self.include_in_embedded_backdrops(id))
        }
    }

    fn any_moving(&self) -> bool { self.states.values().any(|s| matches!(s, GlassSurfaceState::Moving)) }
    fn any_settling(&self) -> bool { self.states.values().any(|s| matches!(s, GlassSurfaceState::Settling { .. })) }
    pub fn need_full_cache(&self) -> bool { self.any_moving() || self.any_settling() }
    pub fn need_embedded_sync(&self, embedded_content_moving: bool) -> bool { self.any_settling() || (embedded_content_moving && self.any_moving()) }
    pub fn chrome_presented(&self) -> u64 { self.chrome_presented }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_ownership_handoff_prevents_premature_still_switch_and_syncs_only_when_required() {
        let mut glass = GlassOwnership::<u32>::new();
        let panel = 16;

        assert_eq!(glass.mode_for(panel), GlassMode::StillContentBlur);
        assert!(glass.include_in_embedded_backdrops(panel));
        assert_eq!(glass.surface_state(panel, false), (GlassMode::StillContentBlur, true));
        assert_eq!(glass.surface_state(panel, true), (GlassMode::MovingOwnsBlur, false));
        assert!(!glass.need_full_cache());
        assert!(!glass.need_embedded_sync(false));
        assert!(!glass.need_embedded_sync(true));

        assert!(glass.mark_moving(panel));
        assert_eq!(glass.mode_for(panel), GlassMode::MovingOwnsBlur);
        assert!(!glass.include_in_embedded_backdrops(panel));
        assert!(glass.need_full_cache());
        assert!(!glass.need_embedded_sync(false));
        assert!(glass.need_embedded_sync(true));

        assert!(glass.mark_settled(panel, 5));
        assert_eq!(glass.state(panel), GlassSurfaceState::Settling { handoff_chrome_rev: 5 });
        assert_eq!(glass.mode_for(panel), GlassMode::MovingOwnsBlur);
        assert!(glass.include_in_embedded_backdrops(panel));
        assert!(glass.need_full_cache());
        assert!(glass.need_embedded_sync(false));

        assert!(!glass.ack_chrome_presented(4));
        assert_eq!(glass.mode_for(panel), GlassMode::MovingOwnsBlur);

        assert!(glass.ack_chrome_presented(5));
        assert_eq!(glass.mode_for(panel), GlassMode::StillContentBlur);
        assert!(glass.include_in_embedded_backdrops(panel));
        assert_eq!(glass.surface_state(panel, false), (GlassMode::StillContentBlur, true));
        assert_eq!(glass.surface_state(panel, true), (GlassMode::MovingOwnsBlur, false));
        assert!(!glass.need_full_cache());
        assert!(!glass.need_embedded_sync(false));
        assert!(!glass.need_embedded_sync(true));

        assert!(glass.mark_moving(panel));
        assert!(glass.need_full_cache());
        assert!(glass.remove(panel));
        assert!(!glass.remove(panel));
        assert!(!glass.need_full_cache());
        assert_eq!(glass.mode_for(panel), GlassMode::StillContentBlur);
    }
}
