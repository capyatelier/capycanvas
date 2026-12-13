use std::collections::HashMap;
use std::hash::Hash;

use ctk_scene::{Color, GlassContrast, GlassMode, Radii, Rect, ShapeKind};

use crate::paint::PaintCtx;
use crate::window_chrome::concentric_window_radii;

pub fn backdrop_radii(radii: Radii) -> Radii {
    Radii(radii.0.map(|r| r.max(0.0)))
}

pub struct SignedGlass {
    pub rect: Rect,
    pub radii: Radii,
    pub tint: Color,
    pub mode: GlassMode,
    pub include_in_backdrops: bool,
}

impl SignedGlass {
    pub fn draw<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>) {
        if self.rect.is_empty() {
            return;
        }
        ctx.record_damage(self.rect);
        if self.include_in_backdrops {
            ctx.push_still_backdrop(self.rect, backdrop_radii(self.radii), ShapeKind::Squircle, None);
        }
        ctx.declare(self.rect)
            .radii(self.radii)
            .shape(ShapeKind::Squircle)
            .glass(self.tint, self.mode)
            .finish();
    }
}

pub struct ConcaveFillet {
    pub rect: Rect,
    pub radii: Radii,
    pub fill: Color,
}

impl ConcaveFillet {
    pub fn draw<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>) {
        if self.rect.is_empty() || self.fill.0[3] <= 0.0 {
            return;
        }
        ctx.declare(self.rect)
            .radii(self.radii)
            .shape(ShapeKind::Squircle)
            .fill(self.fill)
            .concave_fillet()
            .finish();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StillBackdropRect {
    pub rect: Rect,
    pub radii: Radii,
    pub shape: ShapeKind,
    pub contrast: Option<GlassContrast>,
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
    Settling { handoff_chrome_rev: Option<u64> },
}

#[derive(Debug)]
pub struct GlassOwnership<K> {
    states: HashMap<K, GlassSurfaceState>,
    placed: std::sync::Mutex<HashMap<K, Rect>>,
    last_placed: HashMap<K, Rect>,
    moved: Vec<K>,
    motion_held: bool,
    chrome_presented: u64,
    revision: crate::Epoch,
}

impl<K: Clone> Clone for GlassOwnership<K> {
    fn clone(&self) -> Self {
        Self {
            states: self.states.clone(), placed: std::sync::Mutex::new(self.placed.lock().map(|p| p.clone()).unwrap_or_default()),
            last_placed: self.last_placed.clone(), moved: self.moved.clone(), motion_held: self.motion_held,
            chrome_presented: self.chrome_presented, revision: self.revision,
        }
    }
}

impl<K> Default for GlassOwnership<K> {
    fn default() -> Self {
        Self { states: HashMap::new(), placed: Default::default(), last_placed: HashMap::new(), moved: Vec::new(), motion_held: false,
            chrome_presented: 0, revision: crate::Epoch::ZERO }
    }
}

impl<K: Copy + Eq + Hash> GlassOwnership<K> {
    pub fn new() -> Self { Self::default() }

    pub fn revision(&self) -> crate::Epoch { self.revision }

    fn changed(&mut self, changed: bool) -> bool {
        if changed { self.revision.bump(); }
        changed
    }

    pub fn mark_moving(&mut self, id: K) -> bool {
        let changed = self.states.insert(id, GlassSurfaceState::Moving) != Some(GlassSurfaceState::Moving);
        self.changed(changed)
    }

    pub fn remove(&mut self, id: K) -> bool {
        let changed = self.states.remove(&id).is_some();
        self.changed(changed)
    }

    pub fn mark_settled(&mut self, id: K) -> bool {
        if self.states.get(&id) != Some(&GlassSurfaceState::Moving) { return false; }
        self.states.insert(id, GlassSurfaceState::Settling { handoff_chrome_rev: None });
        self.changed(true)
    }

    pub fn settle_finished_motion(&mut self, mut previous: Vec<K>, current: impl Iterator<Item=K>) -> bool {
        for id in current {
            self.mark_moving(id);
            previous.retain(|old| *old != id);
        }
        let finished = !previous.is_empty();
        for id in previous { self.mark_settled(id); }
        finished
    }

    pub fn mark_all_moving_settled(&mut self) -> bool {
        let mut changed = false;
        for state in self.states.values_mut() {
            if *state == GlassSurfaceState::Moving {
                *state = GlassSurfaceState::Settling { handoff_chrome_rev: None };
                changed = true;
            }
        }
        self.changed(changed)
    }

    pub fn has_unbound_settling(&self) -> bool {
        self.states.values().any(|state| matches!(state, GlassSurfaceState::Settling { handoff_chrome_rev: None }))
    }

    pub fn bind_settling_receipt(&mut self, revision: u64) {
        if revision == 0 { return; }
        for state in self.states.values_mut() {
            if matches!(state, GlassSurfaceState::Settling { handoff_chrome_rev: None }) {
                *state = GlassSurfaceState::Settling { handoff_chrome_rev: Some(revision) };
            }
        }
    }

    pub fn ack_chrome_presented(&mut self, rev: u64) -> bool {
        if rev > self.chrome_presented { self.chrome_presented = rev; }
        let mut transitioned = false;
        self.states.retain(|_, state| match *state {
            GlassSurfaceState::Settling { handoff_chrome_rev: Some(handoff_chrome_rev) } if self.chrome_presented >= handoff_chrome_rev => {
                transitioned = true;
                false
            }
            GlassSurfaceState::Still => false,
            _ => true,
        });
        self.changed(transitioned)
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

    pub fn surface_state_at(&self, id: K, rect: Rect, moving: bool) -> (GlassMode, bool) {
        if let Ok(mut placed) = self.placed.lock() { placed.insert(id, rect); }
        self.surface_state(id, moving || (self.motion_held && self.last_placed.get(&id).is_some_and(|last| *last != rect)))
    }

    pub fn settle_placements(&mut self, motion_held: bool) -> bool {
        let placed = self.placed.lock().map(|mut placed| std::mem::take(&mut *placed)).unwrap_or_default();
        let moved: Vec<K> = placed.iter().filter(|(id, rect)| motion_held && self.last_placed.get(id).is_some_and(|last| last != *rect))
            .map(|(id, _)| *id).collect();
        self.motion_held = motion_held;
        let mut changed = false;
        for &id in &moved {
            changed |= self.mark_moving(id);
            if !self.moved.contains(&id) { self.moved.push(id); }
        }
        if !motion_held {
            for id in std::mem::take(&mut self.moved).into_iter().filter(|id| !moved.contains(id)) {
                changed |= self.mark_settled(id);
            }
            self.moved.extend(moved);
        }
        self.last_placed.extend(placed);
        changed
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

        assert!(glass.mark_settled(panel));
        assert!(glass.has_unbound_settling());
        assert!(!glass.ack_chrome_presented(3));
        glass.bind_settling_receipt(5);
        assert_eq!(glass.state(panel), GlassSurfaceState::Settling { handoff_chrome_rev: Some(5) });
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

    #[test]
    fn signed_glass_and_concave_fillet_emit_expected_commands_and_clamp_backdrops() {
        use crate::retained::SubtreeBuilder;
        use ctk_scene::DrawCmd;

        let mut builder: SubtreeBuilder<u32, u32> =
            SubtreeBuilder::new([200.0, 200.0], 1.0, false, crate::InteractionSnapshot::empty());
        {
            let mut ctx = crate::paint::PaintCtx::from_builder(&mut builder);
            SignedGlass {
                rect: Rect::new(10.0, 20.0, 6.0, 48.0),
                radii: Radii::new(-6.0, 0.0, 0.0, -6.0),
                tint: Color::rgba(0.2, 0.2, 0.2, 0.8),
                mode: GlassMode::StillContentBlur,
                include_in_backdrops: true,
            }
            .draw(&mut ctx);
            ConcaveFillet {
                rect: Rect::new(10.0, 14.0, 6.0, 6.0),
                radii: Radii::new(6.0, 0.0, 0.0, 0.0),
                fill: Color::rgba(0.2, 0.2, 0.2, 0.8),
            }
            .draw(&mut ctx);
        }
        assert_eq!(builder.still_backdrops.len(), 1);
        assert_eq!(builder.still_backdrops[0].radii, Radii::ZERO);
        assert!(matches!(
            builder.list.commands[0],
            DrawCmd::GlassPanel { radii, .. } if radii.0 == [-6.0, 0.0, 0.0, -6.0]
        ));
        assert!(matches!(
            builder.list.commands[1],
            DrawCmd::ConcaveFillet { radii, .. } if radii.0 == [6.0, 0.0, 0.0, 0.0]
        ));
    }
}
