use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU64;
use std::ops::BitOr;
use std::sync::Arc;

use ctk_scene::Rect;

use crate::retained::RetainedSubtree;
use crate::style::ElevationTokens;

use super::WidgetId;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DepMask(u64);

impl DepMask {
    pub const NONE: Self = Self(0);

    pub const fn bit(index: u8) -> Self {
        Self(1u64 << (index & 63))
    }

    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u64 {
        self.0
    }
}

impl BitOr for DepMask {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

/// Monotonic per-slice generation table driving automatic widget invalidation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DepGenerations {
    slots: [u64; 64],
}

impl Default for DepGenerations {
    fn default() -> Self {
        Self::new()
    }
}

impl DepGenerations {
    pub const fn new() -> Self {
        Self { slots: [1; 64] }
    }

    pub const fn generation(&self, bit: u8) -> u64 {
        self.slots[(bit & 63) as usize]
    }

    pub fn bump(&mut self, mask: DepMask) {
        let mut bits = mask.0;
        while bits != 0 {
            let idx = bits.trailing_zeros() as usize;
            self.slots[idx] = self.slots[idx].wrapping_add(1);
            bits &= bits - 1;
        }
    }

    pub fn bump_bit(&mut self, bit: u8) {
        let idx = (bit & 63) as usize;
        self.slots[idx] = self.slots[idx].wrapping_add(1);
    }

    pub fn bump_all(&mut self) {
        for slot in &mut self.slots {
            *slot = slot.wrapping_add(1);
        }
    }

    pub fn advance_if(&mut self, bit: u8, changed: bool) -> bool {
        if changed {
            self.bump_bit(bit);
        }
        changed
    }

    pub fn advance_arc_if<T: ?Sized>(&mut self, bit: u8, prev: &Arc<T>, next: &Arc<T>) -> bool {
        self.advance_if(bit, !Arc::ptr_eq(prev, next))
    }

    pub fn stamp(&self, mask: DepMask) -> u64 {
        let mut bits = mask.0;
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        while bits != 0 {
            let idx = bits.trailing_zeros() as usize;
            let slot_gen = self.slots[idx];
            hash ^= slot_gen.wrapping_add((idx as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
            hash = hash.wrapping_mul(0x1000_0000_01b3);
            bits &= bits - 1;
        }
        hash
    }

    pub fn stamp_with<T: Hash>(&self, mask: DepMask, extra: T) -> u64 {
        hash_key((self.stamp(mask), extra))
    }
}

pub fn hash_key(value: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

#[derive(Clone, Debug, Default)]
pub struct KeyedGenerations<K> {
    gens: HashMap<K, u64>,
}

impl<K: Eq + Hash> KeyedGenerations<K> {
    pub fn new() -> Self { Self { gens: HashMap::new() } }
    pub fn get(&self, key: &K) -> u64 { self.gens.get(key).copied().unwrap_or(1) }
    pub fn bump(&mut self, key: K) -> u64 {
        let entry = self.gens.entry(key).or_insert(1);
        *entry = entry.wrapping_add(1);
        *entry
    }
    pub fn advance_if(&mut self, key: K, changed: bool) -> bool {
        if changed { self.bump(key); }
        changed
    }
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
    fn dep_generations_and_pod_damage_track_selective_invalidation() {
        let mut gens = DepGenerations::new();
        let dep_a = DepMask::bit(0);
        let dep_b = DepMask::bit(1);
        let both = dep_a | dep_b;

        let s_a_0 = gens.stamp(dep_a);
        let s_b_0 = gens.stamp(dep_b);
        let s_both_0 = gens.stamp(both);

        let a = Arc::new(10u32);
        let b = Arc::clone(&a);
        assert!(!gens.advance_arc_if(0, &a, &b));
        assert_eq!(gens.stamp(dep_a), s_a_0);

        let c = Arc::new(20u32);
        assert!(gens.advance_arc_if(0, &a, &c));
        assert_ne!(gens.stamp(dep_a), s_a_0);
        assert_eq!(gens.stamp(dep_b), s_b_0);
        assert_ne!(gens.stamp(both), s_both_0);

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
