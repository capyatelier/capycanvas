use std::collections::HashMap;
use std::hash::Hash;

use ctk_scene::{Color, EffectId};

use crate::anim::{AnimProp, Transition};
use crate::motion::{AnimTarget, Animation, CompositorMotionState};
use crate::style::{Border, FocusRing, Shadow};

pub trait Lerp: Copy {
    fn lerp(self, other: Self, t: f32) -> Self;
}

impl Lerp for f32 {
    fn lerp(self, other: Self, t: f32) -> Self { self + (other - self) * t.clamp(0.0, 1.0) }
}

impl Lerp for Color {
    fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Color([0, 1, 2, 3].map(|i| self.0[i].lerp(other.0[i], t)))
    }
}

impl Lerp for Border {
    fn lerp(self, other: Self, t: f32) -> Self {
        Self { color: self.color.lerp(other.color, t), width: self.width.lerp(other.width, t) }
    }
}

impl Lerp for FocusRing {
    fn lerp(self, other: Self, t: f32) -> Self {
        Self { color: self.color.lerp(other.color, t), width: self.width.lerp(other.width, t), offset: self.offset.lerp(other.offset, t) }
    }
}

impl Lerp for Shadow {
    fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            color: self.color.lerp(other.color, t),
            offset: [self.offset[0].lerp(other.offset[0], t), self.offset[1].lerp(other.offset[1], t)],
            blur_radius: self.blur_radius.lerp(other.blur_radius, t),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct TweenEntry<V> { from: V, to: V, transition: Transition, start_ns: u64 }

impl<V: Lerp> TweenEntry<V> {
    fn sample(&self, now_ns: u64) -> (V, bool) {
        let dur = self.transition.duration.as_nanos() as u64;
        let start = self.start_ns.saturating_add(self.transition.delay.as_nanos() as u64);
        if dur == 0 || now_ns >= start.saturating_add(dur) { return (self.to, true); }
        let raw = now_ns.saturating_sub(start) as f32 / dur as f32;
        (self.from.lerp(self.to, self.transition.curve.sample(raw)), false)
    }
}

#[derive(Clone, Debug)]
pub struct StyleTweens<K, V = Color> { entries: HashMap<K, TweenEntry<V>> }

impl<K, V> Default for StyleTweens<K, V> {
    fn default() -> Self { Self { entries: HashMap::new() } }
}

impl<K: Eq + Hash, V: Lerp + PartialEq> StyleTweens<K, V> {
    pub fn new() -> Self { Self::default() }
    pub fn is_empty(&self) -> bool { self.entries.is_empty() }

    pub fn set_target(&mut self, key: K, target: V, transition: Transition, now_ns: u64, reduced_motion: bool) {
        let effective = transition.effective(reduced_motion);
        if effective.duration.is_zero() { self.entries.remove(&key); return; }
        let current = self.entries.get(&key).map(|e| e.sample(now_ns).0);
        if self.entries.get(&key).is_some_and(|e| e.to == target) { return; }
        let from = current.unwrap_or(target);
        if current.is_some() && from == target { self.entries.remove(&key); return; }
        self.entries.insert(key, TweenEntry { from, to: target, transition: effective, start_ns: now_ns });
    }

    pub fn start(&mut self, key: K, from: V, to: V, transition: Transition, now_ns: u64, reduced_motion: bool) {
        let effective = transition.effective(reduced_motion);
        if effective.duration.is_zero() || from == to { self.entries.remove(&key); return; }
        self.entries.insert(key, TweenEntry { from, to, transition: effective, start_ns: now_ns });
    }

    pub fn sample(&self, key: &K, fallback: V, now_ns: u64) -> V {
        self.entries.get(key).map_or(fallback, |e| e.sample(now_ns).0)
    }

    pub fn step(&mut self, now_ns: u64) -> bool {
        self.entries.retain(|_, entry| !entry.sample(now_ns).1);
        !self.entries.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct HoverOverlaySlot { effect: EffectId, active: bool }

#[derive(Clone, Debug)]
pub struct ActiveHoverOverlays<K> { slots: HashMap<K, HoverOverlaySlot> }

impl<K> Default for ActiveHoverOverlays<K> {
    fn default() -> Self { Self { slots: HashMap::new() } }
}

impl<K: Eq + Hash + Clone> ActiveHoverOverlays<K> {
    pub fn new() -> Self { Self::default() }
    pub fn len(&self) -> usize { self.slots.len() }
    pub fn is_empty(&self) -> bool { self.slots.is_empty() }
    pub fn effect_for(&self, key: &K) -> Option<EffectId> { self.slots.get(key).map(|s| s.effect) }

    pub fn sync(
        &mut self, active_key: Option<K>, transition: Transition, now_ns: u64,
        motion: &mut CompositorMotionState, mut alloc_effect: impl FnMut() -> EffectId,
    ) {
        let fade_tr = Transition { prop: AnimProp::Opacity, ..transition };
        let start_fade = |motion: &mut CompositorMotionState, fx: EffectId, to: f32, default_from: f32| {
            let from = motion.animation(AnimTarget::Effect(fx), AnimProp::Opacity).map_or(default_from, |a| a.value[0]);
            motion.start(Animation::tween(AnimTarget::Effect(fx), fade_tr, [from, 0.0], [to, 0.0], now_ns));
        };
        for (key, slot) in &mut self.slots {
            if slot.active && active_key.as_ref() != Some(key) {
                slot.active = false;
                start_fade(motion, slot.effect, 0.0, 1.0);
            }
        }
        if let Some(key) = active_key {
            let slot = self.slots.entry(key).or_insert_with(|| HoverOverlaySlot { effect: alloc_effect(), active: false });
            if !slot.active {
                slot.active = true;
                start_fade(motion, slot.effect, 1.0, 0.0);
            }
        }
        self.prune_settled(motion);
    }

    pub fn prune_settled(&mut self, motion: &CompositorMotionState) {
        self.slots.retain(|_, slot| slot.active || motion.has_active_target(AnimTarget::Effect(slot.effect)));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use ctk_scene::EffectTree;
    use super::*;
    use crate::anim::Curve;

    #[test]
    fn lerp_covers_continuous_types_and_style_tweens_advance() {
        let (a, b) = (Color::rgba(0.0, 0.5, 1.0, 0.0), Color::rgba(1.0, 0.5, 0.0, 1.0));
        assert_eq!(a.lerp(b, 0.5), Color::rgba(0.5, 0.5, 0.5, 0.5));
        assert_eq!(Border { color: a, width: 1.0 }.lerp(Border { color: b, width: 3.0 }, 0.5).width, 2.0);
        assert_eq!(FocusRing { color: a, width: 1.0, offset: 0.0 }.lerp(FocusRing { color: b, width: 3.0, offset: 2.0 }, 0.5).offset, 1.0);
        assert_eq!(Shadow { color: a, offset: [0.0, 2.0], blur_radius: 4.0 }.lerp(Shadow { color: b, offset: [2.0, 6.0], blur_radius: 12.0 }, 0.5).blur_radius, 8.0);

        let mut tweens = StyleTweens::new();
        let tr = Transition::new(AnimProp::Opacity, Curve::Smoothstep, Duration::from_millis(100));
        tweens.start(1u32, a, b, tr, 0, false);
        assert_eq!(tweens.sample(&1, b, 50_000_000), Color::rgba(0.5, 0.5, 0.5, 0.5));
        assert!(tweens.step(50_000_000));
        assert!(!tweens.step(100_000_000));
        assert!(tweens.is_empty());
    }

    #[test]
    fn active_hover_overlays_hold_zero_entries_at_rest() {
        let mut effects = EffectTree::new();
        let mut motion = CompositorMotionState::new();
        let mut overlays = ActiveHoverOverlays::<u32>::new();
        let tr = Transition::new(AnimProp::Opacity, Curve::Smoothstep, Duration::from_millis(120));

        assert!(overlays.is_empty());
        overlays.sync(Some(7), tr, 0, &mut motion, || effects.push(Some(EffectId::ROOT), 0.0));
        assert_eq!(overlays.len(), 1);
        let fx = overlays.effect_for(&7).expect("active hover effect");
        assert!(motion.has_active_target(AnimTarget::Effect(fx)));

        overlays.sync(None, tr, 60_000_000, &mut motion, || effects.push(Some(EffectId::ROOT), 0.0));
        assert_eq!(overlays.len(), 1);
        let _ = motion.settle_elapsed_tweens(200_000_000);
        overlays.prune_settled(&motion);
        assert!(overlays.is_empty());
        assert_eq!(overlays.effect_for(&7), None);
    }
}
