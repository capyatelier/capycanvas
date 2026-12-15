use std::collections::HashSet;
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

#[derive(Clone, Debug)]
pub struct GlassFrame<K> {
    moving: HashSet<K>,
    hidden: HashSet<K>,
}

impl<K> Default for GlassFrame<K> {
    fn default() -> Self {
        Self { moving: HashSet::new(), hidden: HashSet::new() }
    }
}

impl<K: Copy + Eq + Hash> GlassFrame<K> {
    pub fn is_moving(&self, id: K) -> bool { self.moving.contains(&id) }

    pub fn surface(&self, id: K) -> (GlassMode, bool) {
        if self.moving.contains(&id) || self.hidden.contains(&id) {
            (GlassMode::MovingOwnsBlur, false)
        } else {
            (GlassMode::StillContentBlur, true)
        }
    }

    pub fn need_full_cache(&self) -> bool { !self.moving.is_empty() }
}

#[derive(Clone, Debug)]
pub struct GlassOwnership<K> {
    moving: HashSet<K>,
    revision: crate::Epoch,
}

impl<K> Default for GlassOwnership<K> {
    fn default() -> Self {
        Self { moving: HashSet::new(), revision: crate::Epoch::ZERO }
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
        let changed = self.moving.insert(id);
        self.changed(changed)
    }

    pub fn remove(&mut self, id: K) -> bool {
        let changed = self.moving.remove(&id);
        self.changed(changed)
    }

    pub fn mark_settled(&mut self, id: K) -> bool { self.remove(id) }

    pub fn mark_all_moving_settled(&mut self) -> bool {
        let changed = !self.moving.is_empty();
        self.moving.clear();
        self.changed(changed)
    }

    pub fn frame(
        &self,
        moving: impl IntoIterator<Item = K>,
        hidden: impl IntoIterator<Item = K>,
        links: impl IntoIterator<Item = (K, K)>,
    ) -> GlassFrame<K> {
        let mut set = self.moving.clone();
        set.extend(moving);
        let links: Vec<(K, K)> = links.into_iter().collect();
        let mut changed = true;
        while changed {
            changed = false;
            for &(a, b) in &links {
                match (set.contains(&a), set.contains(&b)) {
                    (true, false) => { set.insert(b); changed = true; }
                    (false, true) => { set.insert(a); changed = true; }
                    _ => {}
                }
            }
        }
        GlassFrame { moving: set, hidden: hidden.into_iter().collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_ownership_tracks_moving_and_settled_states() {
        let mut glass = GlassOwnership::<u32>::new();
        let panel = 16;

        let rest = glass.frame([], [], []);
        assert_eq!(rest.surface(panel), (GlassMode::StillContentBlur, true));
        assert!(!rest.need_full_cache());

        assert!(glass.mark_moving(panel));
        let moving = glass.frame([], [], []);
        assert_eq!(moving.surface(panel), (GlassMode::MovingOwnsBlur, false));
        assert!(moving.need_full_cache());

        assert!(glass.mark_settled(panel));
        assert!(!glass.mark_settled(panel));
        let settled = glass.frame([], [], []);
        assert_eq!(settled.surface(panel), (GlassMode::StillContentBlur, true));
        assert!(!settled.need_full_cache());

        assert!(glass.mark_moving(panel));
        assert!(glass.remove(panel));
        assert!(!glass.remove(panel));
        let cleared = glass.frame([], [], []);
        assert!(!cleared.need_full_cache());
        assert_eq!(cleared.surface(panel), (GlassMode::StillContentBlur, true));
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

    #[test]
    fn linked_surfaces_share_one_glass_decision_before_paint() {
        let mut glass = GlassOwnership::<u32>::new();
        let (rail, bridge, panel, toolbar) = (1, 2, 3, 4);
        let links = [(rail, bridge), (bridge, panel)];

        let moving = glass.frame([panel], [], links);
        for id in [rail, bridge, panel] {
            assert!(moving.is_moving(id));
            assert_eq!(moving.surface(id), (GlassMode::MovingOwnsBlur, false));
        }
        assert_eq!(moving.surface(toolbar), (GlassMode::StillContentBlur, true));
        assert!(moving.need_full_cache());

        assert!(glass.mark_moving(panel));
        let persistent = glass.frame([], [], links);
        for id in [rail, bridge, panel] {
            assert!(persistent.is_moving(id));
            assert_eq!(persistent.surface(id), (GlassMode::MovingOwnsBlur, false));
        }

        assert!(glass.mark_settled(panel));
        let settled = glass.frame([], [], links);
        for id in [rail, bridge, panel] {
            assert!(!settled.is_moving(id));
            assert_eq!(settled.surface(id), (GlassMode::StillContentBlur, true));
        }
        assert!(!settled.need_full_cache());

        let hidden = glass.frame([], [rail, bridge, panel, toolbar], links);
        for id in [rail, bridge, panel, toolbar] {
            assert_eq!(hidden.surface(id), (GlassMode::MovingOwnsBlur, false));
        }
        assert!(!hidden.need_full_cache());

        assert!(glass.mark_moving(panel));
        let unlinked = glass.frame([], [], [(bridge, panel)]);
        assert!(!unlinked.is_moving(rail));
        assert!(unlinked.is_moving(bridge));
        assert!(unlinked.is_moving(panel));
    }
}
