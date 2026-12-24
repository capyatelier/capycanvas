use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU64;

use ctk_scene::Rect;

use crate::retained::RetainedSubtree;
use crate::style::ElevationTokens;

use super::WidgetId;

pub fn hash_key(value: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

#[derive(Clone, Debug, PartialEq)]
struct PodDamageRecord {
    generation: u64,
    world_bounds: Rect,
    shadow_bounds: Rect,
    content_damage: Vec<Rect>,
    z_index: usize,
}

/// Tracks per-widget generations and bounds across frames to emit minimal dirty rects.
#[derive(Clone, Debug, Default)]
pub struct PodDamageTracker {
    prev_surface_hash: Option<u64>,
    prev_records: HashMap<WidgetId, PodDamageRecord>,
    curr_records: HashMap<WidgetId, PodDamageRecord>,
    next_z_index: usize,
}

impl PodDamageTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin_frame(&mut self) {
        self.curr_records.clear();
        self.next_z_index = 0;
    }

    pub fn record(
        &mut self,
        id: WidgetId,
        generation: u64,
        world_bounds: Rect,
        shadow_bounds: Rect,
        content_damage: Vec<Rect>,
    ) {
        if world_bounds.is_empty() && shadow_bounds.is_empty() && content_damage.is_empty() {
            return;
        }
        let z_index = self.next_z_index;
        self.next_z_index += 1;
        self.curr_records.insert(
            id,
            PodDamageRecord {
                generation,
                world_bounds,
                shadow_bounds,
                content_damage,
                z_index,
            },
        );
    }

    pub fn record_subtree<T, O>(
        &mut self,
        key: impl Hash,
        subtree: &RetainedSubtree<T, O>,
        translation: [f32; 2],
        elevation: &ElevationTokens,
        expand_pad: f32,
    ) {
        if subtree.base_rect.is_empty() && subtree.content_damage_base.is_empty() {
            return;
        }
        let world_bounds = subtree.base_rect.translate(translation[0], translation[1]);
        let inside = |r: Rect, outer: Rect| !outer.is_empty() && r.x >= outer.x && r.y >= outer.y
            && r.max_x() <= outer.max_x() && r.max_y() <= outer.max_y();
        let declared: Vec<Rect> = std::iter::once(world_bounds)
            .chain(subtree.content_damage_base.iter().map(|r| r.translate(translation[0], translation[1])).filter(|r| !inside(*r, world_bounds)))
            .filter(|r| !r.is_empty()).collect();
        let shadow_bounds = declared.iter().fold(Rect::ZERO, |u, r| u.union(elevation.shadow_bounds(*r, subtree.elevated)));
        let painted = subtree.painted.translate(translation[0], translation[1]);
        let outside = (!painted.is_empty() && !inside(painted, shadow_bounds)).then_some(painted);
        let content_damage = declared.iter().map(|r| r.expand(expand_pad)).chain(outside).collect();
        let shadow_bounds = shadow_bounds.union(painted);
        let id = WidgetId::keyed(WidgetId::from_raw(NonZeroU64::new(1).unwrap()), key);
        self.record(id, subtree.revision, world_bounds, shadow_bounds, content_damage);
    }

    pub fn finish_frame(
        &mut self,
        surface_hash: u64,
        viewport: [f32; 2],
        force_full: bool,
    ) -> (bool, Vec<Rect>) {
        let full_redraw =
            force_full || self.prev_surface_hash != Some(surface_hash) || self.prev_records.is_empty();
        let screen = Rect::new(0.0, 0.0, viewport[0], viewport[1]);
        let mut dirty_rects = Vec::new();
        let mut push_clamped = |rect: Rect| {
            let clipped = rect.intersect(screen);
            if !clipped.is_empty() {
                dirty_rects.push(clipped);
            }
        };

        if full_redraw {
            dirty_rects.push(screen);
        } else {
            for (id, prev) in &self.prev_records {
                if !self.curr_records.contains_key(id) && !prev.shadow_bounds.is_empty() {
                    push_clamped(prev.shadow_bounds);
                }
            }
            for (id, curr) in &self.curr_records {
                match self.prev_records.get(id) {
                    None => {
                        if !curr.shadow_bounds.is_empty() {
                            push_clamped(curr.shadow_bounds);
                        }
                    }
                    Some(prev) => {
                        let moved = (prev.world_bounds.x - curr.world_bounds.x).abs() > 0.01
                            || (prev.world_bounds.y - curr.world_bounds.y).abs() > 0.01
                            || (prev.world_bounds.width - curr.world_bounds.width).abs() > 0.01
                            || (prev.world_bounds.height - curr.world_bounds.height).abs() > 0.01
                            || prev.shadow_bounds != curr.shadow_bounds
                            || prev.z_index != curr.z_index;
                        if moved {
                            if !prev.shadow_bounds.is_empty() {
                                push_clamped(prev.shadow_bounds);
                            }
                            if !curr.shadow_bounds.is_empty() {
                                push_clamped(curr.shadow_bounds);
                            }
                        } else if prev.generation != curr.generation {
                            if curr.content_damage.is_empty() {
                                if !curr.shadow_bounds.is_empty() {
                                    push_clamped(curr.shadow_bounds);
                                }
                            } else {
                                for &rect in &curr.content_damage {
                                    push_clamped(rect);
                                }
                            }
                        }
                    }
                }
            }
        }

        self.prev_surface_hash = Some(surface_hash);
        std::mem::swap(&mut self.prev_records, &mut self.curr_records);
        self.curr_records.clear();
        (full_redraw, dirty_rects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rebuilt_subtree_damages_its_base_area_even_when_it_records_smaller_content_damage() {
        use crate::interaction::InteractionSnapshot;
        use crate::retained::SubtreeBuilder;
        let elevation = crate::style::Tokens::light().elevation;
        let (base, corner) = (Rect::new(8.0, 450.0, 395.0, 364.0), Rect::new(4.0, 814.0, 42.0, 16.0));
        let subtree = |revision: u64| {
            let mut out: SubtreeBuilder<(), u8> = SubtreeBuilder::new([411.0, 869.0], 1.0, false, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = crate::PaintCtx::from_builder(&mut out);
            ctx.set_base_rect(base, false);
            ctx.record_damage(corner);
            out.finish_owned(revision, 1)
        };
        let covers = |dirty: &[Rect], want: Rect| dirty.iter().any(|r| r.x <= want.x && r.y <= want.y && r.max_x() >= want.max_x() && r.max_y() >= want.max_y());
        let mut tracker = PodDamageTracker::new();
        for revision in [1, 1, 2] {
            tracker.begin_frame();
            tracker.record_subtree("menu", &subtree(revision), [0.0; 2], &elevation, 0.0);
            let (full, dirty) = tracker.finish_frame(7, [411.0, 869.0], false);
            if revision == 2 {
                assert!(!full && covers(&dirty, base) && covers(&dirty, corner),
                    "a new revision repaints the whole base area, not only the recorded corner: {dirty:?}");
            }
        }
    }

    #[test]
    fn a_subtree_that_paints_outside_its_base_area_damages_what_it_painted() {
        use crate::interaction::InteractionSnapshot;
        use crate::retained::SubtreeBuilder;
        let elevation = crate::style::Tokens::light().elevation;
        let (base, card) = (Rect::new(100.0, 100.0, 80.0, 60.0), Rect::new(300.0, 100.0, 120.0, 200.0));
        let subtree = |revision: u64, card: Option<Rect>| {
            let mut out: SubtreeBuilder<(), u8> = SubtreeBuilder::new([600.0, 400.0], 1.0, false, InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = crate::PaintCtx::from_builder(&mut out);
            ctx.set_base_rect(base, false);
            if let Some(card) = card { ctx.declare(card).fill(ctk_scene::Color([0.0, 0.0, 0.0, 1.0])).finish(); }
            out.finish_owned(revision, 1)
        };
        let mut tracker = PodDamageTracker::new();
        let mut frame = |subtree: &RetainedSubtree<(), u8>| {
            tracker.begin_frame();
            tracker.record_subtree("group", subtree, [10.0, 0.0], &elevation, 0.0);
            tracker.finish_frame(7, [600.0, 400.0], false).1
        };
        let shown = card.translate(10.0, 0.0);
        let covers = |dirty: &[Rect]| dirty.iter().any(|r| r.intersect(shown) == shown);
        frame(&subtree(1, None));
        assert!(covers(&frame(&subtree(2, Some(card)))), "the card is drawn where it appears");
        assert!(covers(&frame(&subtree(3, Some(card)))), "a change inside the card redraws it");
        assert!(covers(&frame(&subtree(4, None))), "nothing of the card stays behind once it is gone");
        assert!(!covers(&frame(&subtree(5, None))), "only what was painted is redrawn");
    }

    #[test]
    fn pod_damage_tracks_selective_invalidation() {
        let id_a = WidgetId::next();
        let id_b = WidgetId::next();
        let rect_a = Rect::new(10.0, 10.0, 100.0, 40.0);
        let rect_b = Rect::new(200.0, 10.0, 100.0, 40.0);
        let mut tracker = PodDamageTracker::new();

        tracker.begin_frame();
        tracker.record(id_a, 1, rect_a, rect_a, vec![rect_a]);
        tracker.record(id_b, 1, rect_b, rect_b, vec![rect_b]);
        let (full, _) = tracker.finish_frame(7, [800.0, 600.0], false);
        assert!(full);

        tracker.begin_frame();
        tracker.record(id_a, 2, rect_a, rect_a, vec![rect_a]);
        tracker.record(id_b, 1, rect_b, rect_b, vec![rect_b]);
        let (full, dirty) = tracker.finish_frame(7, [800.0, 600.0], false);
        assert!(!full);
        assert_eq!(dirty, vec![rect_a]);

        tracker.begin_frame();
        tracker.record(id_a, 2, rect_a, rect_a, vec![rect_a]);
        let (full, dirty) = tracker.finish_frame(7, [800.0, 600.0], false);
        assert!(!full);
        assert_eq!(dirty, vec![rect_b]);
    }
}
