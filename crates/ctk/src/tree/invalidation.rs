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
        let shadow_bounds = if subtree.content_damage_base.is_empty() {
            elevation.shadow_bounds(world_bounds, subtree.elevated)
        } else {
            subtree.content_damage_base.iter().fold(Rect::ZERO, |u, r| {
                u.union(elevation.shadow_bounds(
                    r.translate(translation[0], translation[1]),
                    subtree.elevated,
                ))
            })
        };
        let content_damage = if subtree.content_damage_base.is_empty() {
            if world_bounds.is_empty() {
                Vec::new()
            } else {
                vec![world_bounds.expand(expand_pad)]
            }
        } else {
            subtree
                .content_damage_base
                .iter()
                .filter(|r| !r.is_empty())
                .map(|r| r.translate(translation[0], translation[1]).expand(expand_pad))
                .collect()
        };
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
        let mut dirty_rects = Vec::new();

        if full_redraw {
            dirty_rects.push(Rect::new(0.0, 0.0, viewport[0], viewport[1]));
        } else {
            for (id, prev) in &self.prev_records {
                if !self.curr_records.contains_key(id) && !prev.shadow_bounds.is_empty() {
                    dirty_rects.push(prev.shadow_bounds);
                }
            }
            for (id, curr) in &self.curr_records {
                match self.prev_records.get(id) {
                    None => {
                        if !curr.shadow_bounds.is_empty() {
                            dirty_rects.push(curr.shadow_bounds);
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
                                dirty_rects.push(prev.shadow_bounds);
                            }
                            if !curr.shadow_bounds.is_empty() {
                                dirty_rects.push(curr.shadow_bounds);
                            }
                        } else if prev.generation != curr.generation {
                            if curr.content_damage.is_empty() {
                                if !curr.shadow_bounds.is_empty() {
                                    dirty_rects.push(curr.shadow_bounds);
                                }
                            } else {
                                dirty_rects.extend_from_slice(&curr.content_damage);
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
