use std::collections::HashMap;

use ctk_scene::{EffectId, Rect, SceneTransaction, ScrollId, TransformId, TransformTree};

use crate::anim::{AnimProp, Curve, Transition};
use crate::dispatch::Effect;
use crate::widget::scrollbar::ScrollAreaKey;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectScrollTarget {
    pub key: ScrollAreaKey,
    pub scroll_id: ScrollId,
    pub viewport_rect: Rect,
    pub offset_y: f32,
    pub max_scroll_y: f32,
    pub axis: contact_gestures::Axis,
}

pub fn scroll_axis(node: &ctk_scene::ScrollNode) -> contact_gestures::Axis {
    if node.content_size.width > node.viewport_size.width { contact_gestures::Axis::Horizontal } else { contact_gestures::Axis::Vertical }
}

const SPRING_STEP_S: f32 = 1.0 / 240.0;

/// Scene property node an [`Animation`] drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnimTarget {
    Transform(TransformId),
    Effect(EffectId),
}

/// One compositor animation of an [`AnimProp`] on a scene node, timed by a cubic-bezier
/// [`Curve`] or integrated as a retargetable spring.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Animation {
    pub target: AnimTarget,
    pub prop: AnimProp,
    pub curve: Curve,
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub value: [f32; 2],
    velocity: [f32; 2],
    start_ns: u64,
    duration_ns: u64,
    last_ns: u64,
}

impl Animation {
    pub fn tween(target: AnimTarget, transition: Transition, from: [f32; 2], to: [f32; 2], now_ns: u64) -> Self {
        Self {
            target,
            prop: transition.prop,
            curve: transition.curve,
            from,
            to,
            value: from,
            velocity: [0.0, 0.0],
            start_ns: now_ns.saturating_add(transition.delay.as_nanos() as u64),
            duration_ns: transition.duration.as_nanos() as u64,
            last_ns: now_ns,
        }
    }

    pub fn spring(target: AnimTarget, prop: AnimProp, curve: Curve, from: [f32; 2], to: [f32; 2], now_ns: u64) -> Self {
        Self { target, prop, curve, from, to, value: from, velocity: [0.0, 0.0], start_ns: now_ns, duration_ns: 0, last_ns: now_ns }
    }

    pub fn step(&mut self, now_ns: u64) -> bool {
        let Curve::Spring { stiffness, damping, mass } = self.curve else {
            let done = self.duration_ns == 0 || now_ns >= self.start_ns.saturating_add(self.duration_ns);
            let eased = if done {
                1.0
            } else {
                self.curve.sample(now_ns.saturating_sub(self.start_ns) as f32 / self.duration_ns as f32)
            };
            self.value = [0, 1].map(|i| self.from[i] + (self.to[i] - self.from[i]) * eased);
            if self.prop == AnimProp::Opacity {
                self.value[0] = self.value[0].clamp(0.0, 1.0);
            }
            return !done;
        };
        let elapsed_s = ((now_ns.saturating_sub(self.last_ns)) as f32 / 1_000_000_000.0).min(0.05);
        self.last_ns = now_ns;
        if elapsed_s <= 0.0 {
            return !self.is_settled();
        }
        let mut remaining = elapsed_s;
        while remaining > 0.0 {
            let dt = remaining.min(SPRING_STEP_S);
            for axis in 0..2 {
                let disp = self.value[axis] - self.to[axis];
                let accel = (-stiffness * disp - damping * self.velocity[axis]) / mass;
                self.velocity[axis] += accel * dt;
                self.value[axis] += self.velocity[axis] * dt;
            }
            remaining -= dt;
        }
        if self.is_settled() {
            self.value = self.to;
            self.velocity = [0.0, 0.0];
            false
        } else {
            true
        }
    }

    pub fn is_settled(&self) -> bool {
        let (pos_eps, vel_eps) = self.prop.settle_tolerance();
        let d = [0, 1].map(|i| (self.value[i] - self.to[i]).abs());
        d[0] < pos_eps && d[1] < pos_eps && self.velocity[0].abs() < vel_eps && self.velocity[1].abs() < vel_eps
    }

    pub fn is_elapsed_tween(&self, now_ns: u64) -> bool {
        !self.is_spring() && (self.duration_ns == 0 || now_ns >= self.start_ns.saturating_add(self.duration_ns))
    }

    fn as_cut(self) -> Self {
        Self {
            curve: Curve::Smoothstep,
            from: self.to,
            value: self.to,
            velocity: [0.0, 0.0],
            duration_ns: 0,
            ..self
        }
    }

    fn is_spring(&self) -> bool {
        matches!(self.curve, Curve::Spring { .. })
    }

    fn same_slot(&self, other: &Self) -> bool {
        self.target == other.target && self.prop == other.prop
    }

    fn same_instance(&self, other: &Self) -> bool {
        self.same_slot(other) && self.start_ns == other.start_ns && self.curve == other.curve
    }

    fn settled_key(&self) -> SettledAnimation {
        SettledAnimation {
            start_ns: self.start_ns,
            to_bits: self.to.map(f32::to_bits),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SettledAnimation {
    start_ns: u64,
    to_bits: [u32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollFlingAnim {
    pub key: ScrollAreaKey,
    pub scroll_id: ScrollId,
    pub transform: TransformId,
    pub offset_y: f32,
    pub velocity_y: f32,
    pub max_scroll_y: f32,
    pub edge: crate::settle::Zone,
    pub settle: crate::DragSettle,
    pub settled_max: f32,
}

impl ScrollFlingAnim {
    fn step(&mut self, now_ns: u64, reduced: bool) -> bool {
        if (self.max_scroll_y - self.settled_max).abs() > 0.5 {
            let (offset, velocity) = (self.settle.sample(now_ns), self.settle.motion_velocity(now_ns));
            self.settle.fling(&crate::component::scroll_settle_spec(self.max_scroll_y, self.edge), offset, velocity, now_ns, reduced);
            self.settled_max = self.max_scroll_y;
        }
        self.offset_y = self.settle.sample(now_ns);
        let active = self.settle.settling(now_ns);
        if !active {
            self.settle.finish(now_ns);
            self.offset_y = self.settle.sample(now_ns);
        }
        active
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct CrossFade {
    transition: Transition,
    requested_ns: u64,
    start_ns: Option<u64>,
}

impl CrossFade {
    fn outgoing_opacity(&self, now_ns: u64) -> Option<f32> {
        let duration = self.transition.duration.as_nanos() as u64;
        let elapsed = now_ns.saturating_sub(self.start_ns?);
        (elapsed < duration).then(|| 1.0 - self.transition.curve.sample(elapsed as f32 / duration as f32))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimationStepOutcome {
    pub any_active: bool,
    pub changed: bool,
    pub dirty_rects: Vec<Rect>,
    pub scroll_updates: Vec<(ScrollAreaKey, f32)>,
}

#[derive(Clone, Debug, Default)]
pub struct CompositorMotionState {
    animations: Vec<Animation>,
    scroll_flings: Vec<ScrollFlingAnim>,
    settled_animations: HashMap<(AnimTarget, AnimProp), SettledAnimation>,
    scroll_offsets: HashMap<ScrollId, f32>,
    pub last_bounds: HashMap<TransformId, Rect>,
    last_effect_bounds: HashMap<EffectId, Rect>,
    reduced_motion: bool,
    cross_fade: Option<CrossFade>,
    adopted_cross_fade_ns: u64,
}

impl CompositorMotionState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            for anim in &mut self.animations {
                *anim = anim.as_cut();
            }
            self.cross_fade = None;
        }
    }

    pub fn is_active(&self) -> bool {
        !self.animations.is_empty() || !self.scroll_flings.is_empty() || self.cross_fade.is_some_and(|fade| fade.start_ns.is_some())
    }

    pub fn request_cross_fade(&mut self, transition: Transition, now_ns: u64) {
        let transition = transition.effective(self.reduced_motion);
        self.cross_fade = (!transition.duration.is_zero()).then_some(CrossFade { transition, requested_ns: now_ns, start_ns: None });
    }

    pub fn begin_cross_fade(&mut self, now_ns: u64) {
        if let Some(fade) = &mut self.cross_fade { fade.start_ns.get_or_insert(now_ns); }
    }

    pub fn cross_fade_opacity(&self, now_ns: u64) -> Option<f32> {
        self.cross_fade?.outgoing_opacity(now_ns)
    }

    pub fn has_active_target(&self, target: AnimTarget) -> bool {
        self.animations.iter().any(|a| a.target == target)
    }

    pub fn cancel_target(&mut self, target: AnimTarget) -> bool {
        let before = self.animations.len();
        self.animations.retain(|a| a.target != target);
        self.animations.len() != before
    }

    pub fn settle_elapsed_tweens(&mut self, now_ns: u64) {
        self.animations.retain(|anim| {
            if anim.is_elapsed_tween(now_ns) {
                self.settled_animations.insert((anim.target, anim.prop), anim.settled_key());
                false
            } else {
                true
            }
        });
    }

    pub fn clear_active(&mut self) -> bool {
        let had = !self.animations.is_empty() || !self.scroll_flings.is_empty();
        self.animations.clear();
        self.scroll_flings.clear();
        self.cross_fade = None;
        had
    }

    pub fn animation(&self, target: AnimTarget, prop: AnimProp) -> Option<&Animation> {
        self.animations.iter().find(|a| a.target == target && a.prop == prop)
    }

    pub fn start(&mut self, anim: Animation) {
        self.animations.retain(|a| !a.same_slot(&anim));
        self.animations.push(if self.reduced_motion { anim.as_cut() } else { anim });
    }

    pub fn retarget(&mut self, anim: Animation) -> bool {
        if self.reduced_motion {
            self.start(anim);
            return true;
        }
        let (pos_eps, _) = anim.prop.settle_tolerance();
        let threshold = pos_eps * 2.0;
        if let Some(existing) = self.animations.iter_mut().find(|a| a.same_slot(&anim)) {
            existing.to = anim.to;
            existing.last_ns = anim.last_ns;
            true
        } else if (anim.from[0] - anim.to[0]).abs() > threshold || (anim.from[1] - anim.to[1]).abs() > threshold {
            self.animations.push(anim);
            true
        } else {
            false
        }
    }

    pub fn start_scroll_fling(&mut self, fling: ScrollFlingAnim) {
        self.scroll_offsets.remove(&fling.scroll_id);
        self.scroll_flings.retain(|f| f.key != fling.key);
        if fling.settle.is_moving() {
            self.scroll_flings.push(ScrollFlingAnim { settle: if self.reduced_motion { fling.settle.reduced() } else { fling.settle }, ..fling });
        }
    }

    pub fn cancel_scroll_fling(&mut self, key: ScrollAreaKey) {
        self.scroll_flings.retain(|f| f.key != key);
    }

    pub fn rebind_scroll_fling(
        &mut self,
        key: ScrollAreaKey,
        scroll_id: ScrollId,
        transform: TransformId,
        max_scroll_y: f32,
    ) {
        for fling in &mut self.scroll_flings {
            if fling.key == key {
                fling.scroll_id = scroll_id;
                fling.transform = transform;
                fling.max_scroll_y = max_scroll_y;
            }
        }
    }

    pub fn set_scroll_offset(&mut self, id: ScrollId, offset_y: f32) { self.scroll_offsets.insert(id, offset_y); }
    pub fn has_scroll_offsets(&self) -> bool { !self.scroll_offsets.is_empty() }
    pub fn has_scroll_motion(&self) -> bool { self.has_scroll_offsets() || !self.scroll_flings.is_empty() }
    pub fn clear_scroll_offsets(&mut self) { self.scroll_offsets.clear(); }

    pub fn apply_effects(&mut self, effects: &[Effect]) {
        for effect in effects {
            match *effect {
                Effect::CancelFling(key) => self.cancel_scroll_fling(key),
                Effect::StartFling(fling) => self.start_scroll_fling(fling),
                Effect::ScrollTo(..) | Effect::WriteClipboardText(_) | Effect::ReadClipboardText(_)
                    | Effect::WritePrimaryText(_) | Effect::ReadPrimaryText(_) | Effect::OpenUri(_) => {}
            }
        }
    }

    pub fn sync_from(&mut self, other: &CompositorMotionState) -> bool {
        self.reduced_motion = other.reduced_motion;
        let prev = std::mem::take(&mut self.animations);
        for next in &other.animations {
            if let Some(existing) = prev.iter().find(|a| a.same_instance(next)) {
                let mut kept = *existing;
                kept.to = next.to;
                self.animations.push(kept);
            } else if self
                .settled_animations
                .get(&(next.target, next.prop))
                .copied()
                != Some(next.settled_key())
            {
                self.animations.push(*next);
            }
        }
        for fling in &other.scroll_flings {
            if let Some(existing) = self.scroll_flings.iter_mut().find(|f| f.key == fling.key) {
                existing.scroll_id = fling.scroll_id;
                existing.transform = fling.transform;
                existing.max_scroll_y = fling.max_scroll_y;
            }
        }
        let requested = other.cross_fade.filter(|fade| fade.requested_ns != self.adopted_cross_fade_ns);
        if let Some(fade) = requested {
            self.adopted_cross_fade_ns = fade.requested_ns;
            self.cross_fade = Some(fade);
        }
        requested.is_some()
    }

    pub fn apply_and_step(
        &mut self,
        now_ns: u64,
        scene: &mut SceneTransaction,
    ) -> AnimationStepOutcome {
        let mut outcome = AnimationStepOutcome::default();
        let mut touched_transforms: Vec<TransformId> = Vec::new();
        let mut touched_effects: Vec<EffectId> = Vec::new();

        for springs in [false, true] {
            self.animations.retain_mut(|anim| {
                let AnimTarget::Transform(id) = anim.target else { return true };
                if anim.is_spring() != springs {
                    return true;
                }
                let active = anim.step(now_ns);
                if scene.transforms.get(id).is_some() {
                    let prev = bounds_for_transform(scene, id);
                    if !prev.is_empty() {
                        outcome.dirty_rects.push(prev);
                    }
                    match anim.prop {
                        AnimProp::Scale => scene.transforms.set_scale(id, anim.value),
                        AnimProp::Translation | AnimProp::Opacity => scene.transforms.set_translation(id, anim.value),
                    }
                    scene.transforms.set_moving(id, active);
                    touched_transforms.push(id);
                    outcome.changed = true;
                }
                if !active {
                    self.settled_animations.insert((anim.target, anim.prop), anim.settled_key());
                }
                active
            });
        }

        let mut remaining_flings = Vec::with_capacity(self.scroll_flings.len());
        for mut fling in self.scroll_flings.drain(..) {
            let active = fling.step(now_ns, self.reduced_motion);
            if scene.transforms.get(fling.transform).is_some() {
                let prev = self
                    .last_bounds
                    .get(&fling.transform)
                    .copied()
                    .unwrap_or_else(|| bounds_for_transform(scene, fling.transform));
                if !prev.is_empty() {
                    outcome.dirty_rects.push(prev);
                }
                let axis = scene.scrolls.get(fling.scroll_id).map_or(contact_gestures::Axis::Vertical, scroll_axis);
                let [dx, dy] = axis.vector(-fling.offset_y);
                scene.transforms.set_translation(fling.transform, [dx, dy]);
                scene.transforms.set_moving(fling.transform, active);
                if let Some(node) = scene.scrolls.get_mut(fling.scroll_id) {
                    node.offset.base = axis.vector(fling.offset_y);
                    node.offset.active_delta = [0.0, 0.0];
                    node.offset.pending_delta = [0.0, 0.0];
                }
                touched_transforms.push(fling.transform);
                outcome.scroll_updates.push((fling.key, fling.offset_y));
                outcome.changed = true;
            }
            if active {
                remaining_flings.push(fling);
            }
        }
        self.scroll_flings = remaining_flings;

        for (&scroll, &offset_y) in &self.scroll_offsets {
            if let Some(node) = scene.scrolls.get_mut(scroll) {
                let (id, axis, y) = (node.transform, scroll_axis(node), offset_y);
                node.offset = ctk_scene::SyncedScrollOffset { base: axis.vector(y), ..Default::default() };
                let prev = self
                    .last_bounds
                    .get(&id)
                    .copied()
                    .unwrap_or_else(|| bounds_for_transform(scene, id));
                if !prev.is_empty() {
                    outcome.dirty_rects.push(prev);
                }
                let [dx, dy] = axis.vector(-y);
                scene.transforms.set_translation(id, [dx, dy]);
                scene.transforms.set_moving(id, true);
                touched_transforms.push(id);
                outcome.changed = true;
            }
        }

        self.animations.retain_mut(|anim| {
            let AnimTarget::Effect(id) = anim.target else { return true };
            let active = anim.step(now_ns);
            if scene.effects.get(id).is_some() {
                scene.effects.set_opacity(id, anim.value[0]);
                touched_effects.push(id);
                outcome.changed = true;
            }
            if !active {
                self.settled_animations.insert((anim.target, anim.prop), anim.settled_key());
            }
            active
        });

        if outcome.changed {
            scene.transforms.resolve();
            scene.effects.resolve();

            for id in touched_transforms {
                let new_bounds = bounds_for_transform(scene, id);
                if let Some(prev) = self.last_bounds.insert(id, new_bounds)
                    && !prev.is_empty()
                {
                    outcome.dirty_rects.push(prev);
                }
                if !new_bounds.is_empty() {
                    outcome.dirty_rects.push(new_bounds);
                }
            }
            for id in touched_effects {
                let b = bounds_for_effect(scene, id);
                if let Some(prev) = self.last_effect_bounds.insert(id, b)
                    && !prev.is_empty()
                {
                    outcome.dirty_rects.push(prev);
                }
                if !b.is_empty() {
                    outcome.dirty_rects.push(b);
                }
            }
        }

        if self.cross_fade.is_some_and(|fade| fade.start_ns.is_some() && fade.outgoing_opacity(now_ns).is_none()) {
            self.cross_fade = None;
        }
        outcome.any_active = self.is_active();
        outcome
    }
}

fn transform_is_descendant(transforms: &TransformTree, mut node: TransformId, ancestor: TransformId) -> bool {
    let mut depth = 0usize;
    let limit = transforms.len();
    while depth <= limit {
        if node == ancestor {
            return true;
        }
        let Some(parent) = transforms.get(node).and_then(|n| n.parent) else {
            return false;
        };
        if parent == node {
            return false;
        }
        node = parent;
        depth += 1;
    }
    false
}

fn bounds_for_transform(scene: &SceneTransaction, id: TransformId) -> Rect {
    commands_bounds(scene, |tx, _| transform_is_descendant(&scene.transforms, tx, id))
}

fn bounds_for_effect(scene: &SceneTransaction, id: EffectId) -> Rect {
    commands_bounds(scene, |_, fx| fx == id)
}

fn commands_bounds(scene: &SceneTransaction, include: impl Fn(TransformId, EffectId) -> bool) -> Rect {
    let mut union = Rect::ZERO;
    for cmd in scene.display_list.commands.iter() {
        if include(cmd.transform(), cmd.effect()) {
            union = union.union(cmd.world_bounds(&scene.transforms));
        }
    }
    if union.is_empty() {
        union
    } else {
        union.expand(4.0)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn old_ease_out_cubic(now_ns: u64, start_ns: u64, duration_ns: u64) -> (f32, bool) {
        if duration_ns == 0 || now_ns >= start_ns.saturating_add(duration_ns) {
            return (1.0, true);
        }
        let t = (now_ns.saturating_sub(start_ns) as f32 / duration_ns as f32).clamp(0.0, 1.0);
        let inv = 1.0 - t;
        (1.0 - inv * inv * inv, false)
    }

    struct OldSpring { position: [f32; 2], velocity: [f32; 2], target: [f32; 2], last_ns: u64 }

    impl OldSpring {
        fn step(&mut self, now_ns: u64) -> bool {
            let elapsed_s = ((now_ns.saturating_sub(self.last_ns)) as f32 / 1_000_000_000.0).min(0.05);
            self.last_ns = now_ns;
            let settled = |s: &Self| (0..2).all(|a| (s.position[a] - s.target[a]).abs() < 0.25 && s.velocity[a].abs() < 2.0);
            if elapsed_s <= 0.0 {
                return !settled(self);
            }
            let mut remaining = elapsed_s;
            while remaining > 0.0 {
                let dt = remaining.min(1.0 / 240.0);
                for axis in 0..2 {
                    let disp = self.position[axis] - self.target[axis];
                    let accel = -420.0 * disp - 41.0 * self.velocity[axis];
                    self.velocity[axis] += accel * dt;
                    self.position[axis] += self.velocity[axis] * dt;
                }
                remaining -= dt;
            }
            if settled(self) {
                self.position = self.target;
                self.velocity = [0.0, 0.0];
                false
            } else {
                true
            }
        }
    }

    #[test]
    fn animation_samples_match_ease_out_and_spring_curves() {
        let (from, to, start, dur) = ([-3.5, 120.25], [418.0, -0.75], 1_000_000u64, 180_000_000u64);
        let curve = Transition::new(AnimProp::Translation, Curve::EASE_OUT_CUBIC, Duration::from_nanos(dur));
        let mut tween = Animation::tween(AnimTarget::Transform(TransformId::ROOT), curve, from, to, start);
        let fade = Transition::new(AnimProp::Opacity, Curve::EASE_OUT_CUBIC, Duration::from_nanos(dur));
        let mut opacity = Animation::tween(AnimTarget::Effect(EffectId::ROOT), fade, [1.0, 0.0], [0.0, 0.0], start);
        for now in (0..dur + 20_000_000).step_by(97_003).chain([start, start + dur - 1, start + dur]) {
            let (eased, done) = old_ease_out_cubic(now, start, dur);
            let old = [0, 1].map(|i| from[i] + (to[i] - from[i]) * eased);
            assert_eq!((tween.step(now), tween.value.map(f32::to_bits)), (!done, old.map(f32::to_bits)), "tween at {now}");
            let old_opacity = (1.0 + (0.0 - 1.0) * eased).clamp(0.0, 1.0);
            assert_eq!((opacity.step(now), opacity.value[0].to_bits()), (!done, old_opacity.to_bits()), "opacity at {now}");
        }

        let spring_curve = Curve::Spring { stiffness: 420.0, damping: 41.0, mass: 1.0 };
        let mut old = OldSpring { position: [400.0, 300.0], velocity: [0.0, 0.0], target: [520.0, 360.0], last_ns: 0 };
        let mut spring = Animation::spring(
            AnimTarget::Transform(TransformId::ROOT), AnimProp::Translation, spring_curve, old.position, old.target, 0,
        );
        let mut now = 0u64;
        for frame in 0..240u64 {
            now += [8_333_333, 16_666_667, 4_166_667, 70_000_000][(frame % 4) as usize];
            if frame == 30 {
                old.target = [180.0, 610.0];
                old.last_ns = now - 3_000_000;
                let mut motion = CompositorMotionState::new();
                motion.start(spring);
                motion.retarget(Animation::spring(spring.target, AnimProp::Translation, spring_curve, [0.0; 2], old.target, now - 3_000_000));
                spring = motion.animations[0];
            }
            assert_eq!(spring.step(now), old.step(now), "spring active at frame {frame}");
            assert_eq!(spring.value.map(f32::to_bits), old.position.map(f32::to_bits), "spring at frame {frame}");
        }
    }

    fn scroll_edge_run(start: f32, drag: &[(f32, u64)], frame_ns: u64, reduced: bool) -> (Vec<f32>, Vec<f32>, u64, f32) {
        scroll_edge_end(start, drag, frame_ns, reduced, crate::PointerPhase::Up)
    }

    fn scroll_edge_end(start: f32, drag: &[(f32, u64)], frame_ns: u64, reduced: bool, end: crate::PointerPhase) -> (Vec<f32>, Vec<f32>, u64, f32) {
        use crate::{PointerEvent, PointerPhase, component::ScrollView, dispatch::Effect};
        let mut scene = SceneTransaction::empty(ctk_scene::Size::new(200.0, 400.0), 1.0);
        let tx = scene.transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let sid = scene.scrolls.push(ctk_scene::ScrollNode {
            offset: ctk_scene::SyncedScrollOffset::default(), content_size: ctk_scene::Size::new(200.0, 1400.0),
            viewport_size: ctk_scene::Size::new(200.0, 400.0), transform: tx,
        });
        let (max, ms) = (1000.0, 1_000_000u64);
        let mut scroll = ScrollView::new(ScrollAreaKey(9));
        scroll.sync_offset(start, Some(max));
        let touch = |phase, y: f32, at: u64| PointerEvent::from_source(crate::PointerSource::Touch { id: 1 }, phase, [100.0, y], [200.0, 400.0], at).with_device_ns(at);
        let mut shown = Vec::new();
        let _ = scroll.handle_pointer::<()>(&touch(PointerPhase::Down, drag[0].0, drag[0].1 * ms), Some((sid, tx, max)));
        for &(y, at) in &drag[1..] {
            let _ = scroll.handle_pointer::<()>(&touch(PointerPhase::Move, y, at * ms), Some((sid, tx, max)));
            shown.push(scroll.offset_y());
        }
        let release = drag.last().unwrap().1 * ms;
        let up = scroll.handle_pointer::<()>(&touch(end, drag.last().unwrap().0, release), Some((sid, tx, max)));
        let fling = up.effects_iter().find_map(|e| match e { Effect::StartFling(f) => Some(*f), _ => None }).expect("the release settles on the compositor");
        let mut comp = CompositorMotionState::new();
        comp.set_reduced_motion(reduced);
        comp.start_scroll_fling(fling);
        let (mut now, mut path) = (release, Vec::new());
        loop {
            now += frame_ns;
            let out = comp.apply_and_step(now, &mut scene);
            path.extend(out.scroll_updates.iter().map(|(_, y)| *y));
            if !out.any_active || now > release + 5_000 * ms { break; }
        }
        let settle = fling.settle.target();
        (shown, path, now - release, settle)
    }

    #[test]
    fn scroll_edges_resist_an_overdrag_and_spring_back_within_the_analytic_time_at_60_and_120_hz() {
        let drag: Vec<(f32, u64)> = (0..=12).map(|i| (100.0 + 40.0 * i as f32, 8 * i as u64)).collect();
        let (shown, _, _, _) = scroll_edge_run(0.0, &drag, 16_666_667, false);
        let over: Vec<f32> = shown.iter().map(|y| -y).collect();
        assert!(over.windows(2).all(|pair| pair[1] > pair[0]), "an overdrag keeps following the finger: {over:?}");
        assert!(over.last().unwrap() < &(40.0 * 12.0 - 1.0), "past the top edge the list moves less than the finger: {over:?}");
        let steps: Vec<f32> = over.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(steps.windows(2).all(|pair| pair[1] < pair[0] + 1e-3), "each further pixel gives less: {steps:?}");
        let still: Vec<(f32, u64)> = drag.iter().copied().chain([(580.0, 200)]).collect();
        for frame in [16_666_667, 8_333_333] {
            let (shown, path, took, target) = scroll_edge_run(0.0, &still, frame, false);
            let from = *shown.last().unwrap();
            let analytic = crate::settle::CAROUSEL_SPRING.curve().spring_settle_from(from, 0.0, 0.25).unwrap();
            assert_eq!((target, *path.last().unwrap()), (0.0, 0.0), "it springs back to the top edge");
            assert!(took as f32 * 1e-9 <= analytic + frame as f32 * 1e-9, "settles within {analytic} s, took {took} ns at {frame} ns frames");
            assert!(path.iter().all(|y| *y <= 0.25) && path.windows(2).all(|pair| pair[1] >= pair[0] - 1e-3), "critically damped: no bounce past the edge: {path:?}");
        }
    }

    #[test]
    fn a_cancelled_overdrag_springs_back_to_the_edge_and_a_cancel_inside_the_range_stays_put() {
        let drag: Vec<(f32, u64)> = (0..=12).map(|i| (100.0 + 40.0 * i as f32, 8 * i as u64)).collect();
        let (shown, path, _, target) = scroll_edge_end(0.0, &drag, 8_333_333, false, crate::PointerPhase::Cancel);
        assert!(*shown.last().unwrap() < -20.0 && target == 0.0 && *path.last().unwrap() == 0.0, "{shown:?} {path:?}");
        assert!(path.iter().all(|y| *y <= 0.25 && *y >= *shown.last().unwrap()), "the cancel springs back from where the overdrag was: {path:?}");
        let mut scroll = crate::component::ScrollView::new(ScrollAreaKey(9));
        let mut scene = SceneTransaction::empty(ctk_scene::Size::new(200.0, 400.0), 1.0);
        let tx = scene.transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let sid = scene.scrolls.push(ctk_scene::ScrollNode { offset: ctk_scene::SyncedScrollOffset::default(),
            content_size: ctk_scene::Size::new(200.0, 1400.0), viewport_size: ctk_scene::Size::new(200.0, 400.0), transform: tx });
        scroll.sync_offset(500.0, Some(1000.0));
        let touch = |phase, y: f32, at: u64| crate::PointerEvent::from_source(crate::PointerSource::Touch { id: 1 }, phase, [100.0, y], [200.0, 400.0], at);
        let _ = scroll.handle_pointer::<()>(&touch(crate::PointerPhase::Down, 300.0, 0), Some((sid, tx, 1000.0)));
        let _ = scroll.handle_pointer::<()>(&touch(crate::PointerPhase::Move, 200.0, 8_000_000), Some((sid, tx, 1000.0)));
        let cancel = scroll.cancel_drag::<()>();
        assert!(cancel.effects_vec().is_empty() && scroll.offset_y() == 600.0, "{:?}", cancel.effects_vec());
    }

    #[test]
    fn a_fling_into_the_scroll_end_overshoots_with_its_speed_and_returns_without_oscillating_and_low_motion_stops_at_the_edge() {
        let drag: Vec<(f32, u64)> = (0..=6).map(|i| (300.0 - 20.0 * i as f32, 8 * i as u64)).collect();
        for frame in [16_666_667, 8_333_333] {
            let (_, path, _, target) = scroll_edge_run(820.0, &drag, frame, false);
            let peak = path.iter().copied().fold(f32::MIN, f32::max);
            assert_eq!(target, 1000.0);
            assert!(peak > 1000.0, "the fling's speed carries past the end: {peak}");
            let after = path.iter().position(|y| *y == peak).unwrap();
            assert!(path[after..].iter().all(|y| *y >= 1000.0 - 0.25) && *path.last().unwrap() == 1000.0, "it returns to the end without oscillating");
        }
        let (_, path, _, _) = scroll_edge_run(820.0, &drag, 16_666_667, true);
        assert!(path.iter().all(|y| *y <= 1000.0) && *path.last().unwrap() == 1000.0, "low motion stops at the end without overshoot");
        let still: Vec<(f32, u64)> = (0..=12).map(|i| (100.0 + 40.0 * i as f32, 8 * i as u64)).chain([(580.0, 200)]).collect();
        let (_, path, _, _) = scroll_edge_run(0.0, &still, 16_666_667, true);
        assert_eq!(path.first().copied(), Some(0.0), "low motion snaps an overdrag back to the edge at once");
    }

    struct TouchpadRig {
        scene: SceneTransaction,
        binding: crate::widget::scrollbar::ScrollBinding,
        scroll: crate::component::ScrollView,
    }

    const MS: u64 = 1_000_000;
    const LATE_TIMER_NS: u64 = 30 * MS;

    impl TouchpadRig {
        fn at(start: f32) -> Self {
            let mut scene = SceneTransaction::empty(ctk_scene::Size::new(200.0, 400.0), 1.0);
            let transform_id = scene.transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
            let scroll_id = scene.scrolls.push(ctk_scene::ScrollNode {
                offset: ctk_scene::SyncedScrollOffset::default(), content_size: ctk_scene::Size::new(200.0, 1400.0),
                viewport_size: ctk_scene::Size::new(200.0, 400.0), transform: transform_id,
            });
            let binding = crate::widget::scrollbar::ScrollBinding {
                built_offset_y: start, scroll_id, transform_id, viewport_rect: Rect::new(0.0, 0.0, 200.0, 400.0),
                max_scroll_y: 1000.0, axis: contact_gestures::Axis::Vertical,
            };
            let mut scroll = crate::component::ScrollView::new(ScrollAreaKey(9));
            scroll.on_binding(binding);
            scroll.sync_offset(start, Some(1000.0));
            Self { scene, binding, scroll }
        }

        fn send(&mut self, gesture: crate::ScrollGesture, delta: f32, at_ms: u64) -> Vec<Effect> {
            let input = crate::ScrollInput::new([100.0, 200.0], [0.0, delta], at_ms * MS).with_gesture(gesture, at_ms * MS);
            self.scroll.handle_scroll::<()>(&input, self.binding).effects_vec()
        }

        fn stream(&mut self, gesture: crate::ScrollGesture, deltas: &[f32], from_ms: u64, every_ms: u64) -> Vec<f32> {
            deltas.iter().enumerate().map(|(i, delta)| {
                self.send(gesture, *delta, from_ms + every_ms * i as u64);
                self.scroll.offset_y()
            }).collect()
        }

        fn release_after_gap(&mut self) -> (u64, Vec<Effect>) {
            let late = self.scroll.scroll_release_due().expect("a touchpad stream waits for its fingers to lift") + LATE_TIMER_NS;
            (late, self.scroll.release_scroll::<()>(late).effects_vec())
        }

        fn glide(&mut self, effects: &[Effect], from_ns: u64, frame_ns: u64) -> (ScrollFlingAnim, Vec<f32>) {
            let fling = effects.iter().find_map(|e| match e { Effect::StartFling(f) => Some(*f), _ => None }).expect("the lift glides on the compositor");
            let mut comp = CompositorMotionState::new();
            comp.start_scroll_fling(fling);
            let (mut now, mut path) = (from_ns, Vec::new());
            while comp.is_active() && now < from_ns + 5_000 * MS {
                now += frame_ns;
                path.extend(comp.apply_and_step(now, &mut self.scene).scroll_updates.iter().map(|(_, y)| *y));
            }
            assert!(!comp.is_active(), "the glide comes to rest");
            (fling, path)
        }
    }

    fn starts_glide(effects: &[Effect]) -> bool { effects.iter().any(|e| matches!(e, Effect::StartFling(_))) }

    const APPKIT_REBOUND_RATE: f32 = 12.5;

    fn appkit_overshoot_bound(velocity: f32) -> f32 { 0.31 * velocity / (APPKIT_REBOUND_RATE * std::f32::consts::E) }

    #[test]
    fn touchpad_fingers_stretch_the_end_on_appkits_trackpad_curve_and_touch_drags_on_uiscrollviews() {
        let travels = [50usize, 100, 200, 400, 800];
        let pinned = |shown: &[f32]| -> Vec<f32> { travels.iter().map(|travel| -shown[travel / 10 - 1]).collect() };
        let close = |got: &[f32], want: [f32; 5]| got.iter().zip(want).all(|(got, want)| (got - want).abs() < 0.01);
        for gesture in [crate::ScrollGesture::Held, crate::ScrollGesture::Stream] {
            let mut rig = TouchpadRig::at(0.0);
            let stretch = pinned(&rig.stream(gesture, &[-10.0; 80], 0, 8));
            assert!(close(&stretch, [3.7152, 7.3620, 14.4578, 27.9070, 52.1739]), "{gesture:?}: 400 (1 - 1 / (1 + 0.075 x / 400)), not {stretch:?}");
        }
        let drag: Vec<(f32, u64)> = (0..=80).map(|i| (100.0 + 10.0 * i as f32, 8 * i as u64)).collect();
        let stretch = pinned(&scroll_edge_run(0.0, &drag, 8_333_333, false).0);
        assert!(close(&stretch, [25.7310, 48.3516, 86.2745, 141.9355, 209.5238]), "touch keeps 400 (1 - 1 / (1 + 0.55 x / 400)), not {stretch:?}");
    }

    #[test]
    fn a_touchpad_stretch_springs_back_on_appkits_rebound_once_the_fingers_lift() {
        for frame in [16_666_667, 8_333_333] {
            let mut rig = TouchpadRig::at(0.0);
            rig.stream(crate::ScrollGesture::Held, &[-10.0; 80], 0, 8);
            let effects = rig.send(crate::ScrollGesture::Lift, 0.0, 732);
            let (fling, path) = rig.glide(&effects, 732 * MS, frame);
            assert!(matches!(fling.edge, crate::settle::Zone::Elastic { .. }), "the touchpad's edge stays with its spring: {:?}", fling.edge);
            let seconds = |frames: usize| (frames as u64 * frame) as f32 * 1e-9;
            let curve = |at: usize| -52.1739 * (-APPKIT_REBOUND_RATE * seconds(at + 1)).exp();
            assert!(path.iter().enumerate().all(|(at, y)| (y - curve(at)).abs() < 0.05 || *y == 0.0 && curve(at).abs() < 0.25),
                "52.17 px at rest falls as e^(-12.5 t): {path:?}");
            let within = seconds(path.iter().position(|y| y.abs() <= 0.5).unwrap() + 1);
            assert!((0.3718..0.3718 + seconds(1) + 1e-3).contains(&within), "within half a pixel after ln(52.17 / 0.5) / 12.5 = 0.372 s, not {within} s");
            assert!((0.4273..0.4273 + seconds(1) + 1e-3).contains(&seconds(path.len())), "at rest after {} s", seconds(path.len()));
            assert_eq!((fling.settle.target(), *path.last().unwrap()), (0.0, 0.0), "it springs back exactly to the top");
        }
    }

    #[test]
    fn platform_momentum_reaching_the_end_overshoots_and_returns_on_appkits_rebound() {
        let frame = 8_333_333;
        for (speed, peak, back) in [(1000.0, 9.1234, 0.4506), (2500.0, 22.8085, 0.5381), (5000.0, 36.4936, 0.5820)] {
            let delta = speed / 125.0;
            let mut rig = TouchpadRig::at(1000.0 - 10.0 * delta);
            rig.stream(crate::ScrollGesture::Momentum, &[delta; 10], 0, 8);
            assert_eq!(rig.scroll.offset_y(), 1000.0);
            let effects = rig.send(crate::ScrollGesture::Momentum, delta, 80);
            let (fling, path) = rig.glide(&effects, 80 * MS, frame);
            assert!(matches!(fling.edge, crate::settle::Zone::Elastic { .. }), "{speed}: {:?}", fling.edge);
            let top = path.iter().copied().fold(f32::MIN, f32::max) - 1000.0;
            assert!((top - peak).abs() < 0.01 * peak, "{speed} px/s, capped at 4000, peaks 0.31 v / (12.5 e) = {peak} past the end, not {top}");
            let after = path.iter().position(|y| *y - 1000.0 == top).unwrap();
            let within = path[after..].iter().position(|y| *y - 1000.0 <= 0.5).unwrap() + after + 1;
            let since_impact = (80 * MS + within as u64 * frame - 72 * MS) as f32 * 1e-9;
            assert!((back..back + frame as f32 * 1e-9 + 1e-3).contains(&since_impact), "{speed}: back within half a pixel {back} s after the impact, not {since_impact} s");
            assert!(path[after..].iter().all(|y| *y >= 1000.0 - 0.25) && *path.last().unwrap() == 1000.0, "{speed}: no bounce back past the end: {path:?}");
        }
    }

    #[test]
    fn a_touchpad_stream_that_ends_without_platform_momentum_glides_on_and_decays_to_rest() {
        for (lift, frame) in [(true, 16_666_667), (false, 16_666_667), (true, 8_333_333), (false, 8_333_333)] {
            let mut rig = TouchpadRig::at(200.0);
            let gesture = if lift { crate::ScrollGesture::Held } else { crate::ScrollGesture::Stream };
            let shown = rig.stream(gesture, &[3.0, 7.0, 10.0, 12.0, 12.5, 13.0, 12.5, 12.0, 11.5, 11.0], 0, 8);
            assert_eq!(*shown.last().unwrap(), 200.0 + 104.5, "the fingers move the grid one to one, easing off a little before they lift");
            let (lifted_ns, effects) = if lift {
                assert_eq!(rig.scroll.scroll_release_due(), None, "resting fingers that will report their lift never time out");
                (80 * MS, rig.send(crate::ScrollGesture::Lift, 0.0, 80))
            } else {
                let released = rig.release_after_gap();
                assert!(rig.send(crate::ScrollGesture::Lift, 0.0, 200).is_empty(), "a late lift leaves the glide alone");
                released
            };
            let (fling, path) = rig.glide(&effects, lifted_ns, frame);
            assert!(fling.velocity_y > 1000.0, "lift {lift}: the glide carries the fingers' speed, {}", fling.velocity_y);
            assert!(path.windows(2).all(|pair| pair[1] >= pair[0]), "lift {lift}: the glide keeps going the same way: {path:?}");
            let steps: Vec<f32> = path.windows(2).map(|pair| pair[1] - pair[0]).collect();
            assert!(steps.windows(2).all(|pair| pair[1] <= pair[0] + 1e-3), "lift {lift}: the glide slows down: {steps:?}");
            assert!(*path.last().unwrap() > 304.5 + 150.0 && *path.last().unwrap() < 1000.0, "lift {lift}: it glides on and rests inside the range: {path:?}");
            assert_eq!(*path.last().unwrap(), fling.settle.target(), "lift {lift}: it rests where the curve ends");
        }
    }

    #[test]
    fn platform_momentum_is_applied_as_sent_and_never_boosted() {
        let mut rig = TouchpadRig::at(200.0);
        let fingers = [4.0, 9.0, 12.0, 12.0];
        let momentum: Vec<f32> = (1..=40).map(|i| 12.0 * 0.92_f32.powi(i)).collect();
        let deltas: Vec<f32> = fingers.iter().copied().chain(momentum.iter().copied()).collect();
        let shown = rig.stream(crate::ScrollGesture::Stream, &deltas, 0, 16);
        let sent: f32 = deltas.iter().sum();
        assert!((shown.last().unwrap() - (200.0 + sent)).abs() < 1e-3, "every momentum event moves the grid by exactly its delta");
        let (_, effects) = rig.release_after_gap();
        assert!(!starts_glide(&effects), "the platform's own glide is not extended: {effects:?}");
        assert!((rig.scroll.offset_y() - (200.0 + sent)).abs() < 1e-3, "the grid stays where the platform left it");
    }

    fn at_rate(hz: f32, from: usize, count: usize) -> impl Iterator<Item = u64> {
        (from..from + count).map(move |i| (i as f32 * 1000.0 / hz) as u64)
    }

    type Events = Vec<(f32, u64)>;

    fn flick(hz: f32, ratio: f32, coalesced: bool) -> (Events, Events) {
        let fingers = [750.0, 1500.0, 2250.0, 2750.0, 3000.0].iter().map(|speed| speed / hz).zip(at_rate(hz, 0, 5)).collect();
        let tail = (0.6 * hz) as usize;
        let deltas: Vec<f32> = (1..).map(|i| 3000.0 / hz * ratio.powi(i)).take_while(|delta| *delta > 1.0)
            .chain(std::iter::repeat_n(1.0, tail)).chain(std::iter::repeat_n(0.4, tail)).collect();
        let mut momentum = Events::new();
        for (i, (delta, at)) in deltas.iter().copied().zip(at_rate(hz, 5, deltas.len())).enumerate() {
            match momentum.last_mut() {
                Some(last) if coalesced && i % 3 == 1 => *last = (last.0 + delta, at),
                _ => momentum.push((delta, at)),
            }
        }
        (fingers, momentum)
    }

    #[test]
    fn platform_momentum_into_the_end_springs_back_at_impact_and_its_tail_never_stretches_the_grid() {
        use crate::ScrollGesture::{Held, Lift, Momentum, Stream};
        let (epsilon, _) = AnimProp::Translation.settle_tolerance();
        for (hz, ratio, coalesced, momentum) in [
            (62.5, 0.92, false, Stream), (125.0, 0.95, false, Stream),
            (60.0, 0.95, false, Stream), (120.0, 0.975, false, Stream), (60.0, 0.95, true, Stream), (120.0, 0.975, true, Stream),
            (60.0, 0.94, false, Momentum), (120.0, 0.975, false, Momentum),
        ] {
            let case = format!("{hz} Hz, each delta {ratio} of the last, coalesced pairs {coalesced}, {momentum:?}");
            let (fingers, glide) = flick(hz, ratio, coalesced);
            let lift = 1000.0 - 0.8 * 3000.0 / hz * ratio / (1.0 - ratio);
            let mut rig = TouchpadRig::at(lift - fingers.iter().map(|finger| finger.0).sum::<f32>());
            for (delta, at) in &fingers { rig.send(if momentum == Momentum { Held } else { Stream }, *delta, *at); }
            let impact = glide.iter().scan(lift, |y, event| { *y += event.0; Some(*y) }).position(|y| y > 1000.0).unwrap();
            let (impact_ms, tail_end_ms) = (glide[impact].1, glide.last().unwrap().1);
            let impact_speed = glide[impact].0 * 1000.0 / (impact_ms - glide[impact - 1].1) as f32;
            assert!(tail_end_ms > impact_ms + 1_000, "{case}: the platform's tail goes on for over a second after the impact");
            let mut spring_at = None;
            for (delta, at) in &glide {
                let effects = rig.send(momentum, *delta, *at);
                match spring_at {
                    Some(_) => assert!(effects.is_empty(), "{case}: the tail neither moves nor stretches the grid at {at} ms: {effects:?}"),
                    None => spring_at = starts_glide(&effects).then_some((*at, effects)),
                }
            }
            let (end_ms, ended) = if momentum == Momentum {
                (tail_end_ms + 16, rig.send(Lift, 0.0, tail_end_ms + 16))
            } else {
                let (late, effects) = rig.release_after_gap();
                (late / MS, effects)
            };
            let (spring_ms, effects) = match spring_at {
                Some(spring) => {
                    assert!(ended.is_empty(), "{case}: the end of the tail leaves the spring alone: {ended:?}");
                    spring
                }
                None => (end_ms, ended),
            };
            assert_eq!(spring_ms, impact_ms, "{case}: the spring starts when the momentum reaches the end, not after its tail ends at {tail_end_ms} ms");
            let frame = if hz > 100.0 { 8_333_333 } else { 16_666_667 };
            let (fling, path) = rig.glide(&effects, spring_ms * MS, frame);
            let peak = path.iter().copied().fold(f32::MIN, f32::max);
            let bound = appkit_overshoot_bound(fling.velocity_y);
            assert!((fling.velocity_y / impact_speed - 1.0).abs() < 0.3 && peak > 1000.0 && peak - 1000.0 <= bound,
                "{case}: it carries its speed at impact {impact_speed}, {}, a little past the end, at most {bound}: {peak}", fling.velocity_y);
            let after = path.iter().position(|y| *y == peak).unwrap();
            assert!(path[after..].iter().all(|y| *y >= 1000.0 - 0.25), "{case}: no bounce back past the edge: {path:?}");
            assert_eq!((fling.settle.target(), *path.last().unwrap()), (1000.0, 1000.0), "{case}: it settles exactly at the end");
            let settle = Curve::critical_spring(APPKIT_REBOUND_RATE).spring_settle_from(0.0, 0.31 * fling.velocity_y, epsilon).unwrap();
            let took = path.len() as f32 * frame as f32 * 1e-9;
            assert!(took <= settle + 2.0 * frame as f32 * 1e-9, "{case}: it settles on the spring's time {settle} s, not the tail's: {took} s");
        }
    }

    #[test]
    fn fingers_past_the_end_keep_their_stretch_unless_their_speed_decays_like_momentum() {
        use crate::ScrollGesture::{Held, Stream};
        let pull = |gesture, hz: f32, deltas: &[f32]| {
            let mut rig = TouchpadRig::at(1000.0);
            let effects: Vec<Vec<Effect>> = deltas.iter().zip(at_rate(hz, 0, deltas.len())).map(|(delta, at)| rig.send(gesture, *delta, at)).collect();
            (rig, effects)
        };
        let steady = |hz: f32| vec![960.0 / hz; hz as usize];
        let jittery: Vec<f32> = (0..120).map(|i| 8.0 * [1.0, 1.1, 0.92, 1.05, 0.95, 1.08, 0.9][i % 7]).collect();
        let eased: Vec<f32> = [8.0; 12].into_iter().chain([7.8, 7.6]).chain([7.4; 100]).collect();
        let decayed: Vec<f32> = (0..40).map(|i| 8.0 * 0.97_f32.powi(i)).collect();
        for (gesture, hz, deltas, case) in [
            (Stream, 120.0, steady(120.0), "steady at 120 Hz"), (Stream, 60.0, steady(60.0), "steady at 60 Hz"), (Stream, 120.0, jittery, "jittery"),
            (Stream, 120.0, eased, "easing off less than momentum decays, then steady"), (Held, 120.0, decayed.clone(), "held and slowing"),
        ] {
            let (rig, effects) = pull(gesture, hz, &deltas);
            let shown: Vec<f32> = effects.iter().flatten().filter_map(|e| match e { Effect::ScrollTo(_, y) => Some(*y), _ => None }).collect();
            assert!(effects.iter().all(|step| !starts_glide(step)) && shown.len() == effects.len() && shown.windows(2).all(|pair| pair[1] > pair[0]),
                "{case}: fingers past the end keep stretching it: {shown:?}");
            assert!(rig.scroll.offset_y() > 1000.0);
        }
        let (mut rig, effects) = pull(Stream, 120.0, &decayed);
        let sprang = effects.iter().position(|step| starts_glide(step));
        assert!(sprang.is_some_and(|at| at < 20), "a stream that decays like momentum springs back: {sprang:?}");
        assert!(effects[sprang.unwrap() + 1..].iter().all(Vec::is_empty) && rig.send(Stream, 1.0, 340).is_empty(), "its tail is ignored");
        let rising: Vec<Vec<Effect>> = [10.0, 16.0, 22.0, 28.0].iter().zip((348..).step_by(8)).map(|(delta, at)| rig.send(Stream, *delta, at)).collect();
        assert!(rising.iter().flatten().any(|e| *e == Effect::CancelFling(ScrollAreaKey(9))), "speeding up again is new fingers, which take over: {rising:?}");
        let (mut rig, _) = pull(Stream, 120.0, &decayed);
        assert!(rig.send(Held, 0.0, 340).contains(&Effect::CancelFling(ScrollAreaKey(9))), "fingers that touch down take over the spring");

        let mut rig = TouchpadRig::at(990.0);
        rig.stream(crate::ScrollGesture::Momentum, &[6.0, 4.0], 0, 8);
        assert_eq!(rig.scroll.offset_y(), 1000.0);
        let effects = rig.send(crate::ScrollGesture::Momentum, 3.0, 16);
        let (fling, path) = rig.glide(&effects, 16 * MS, 8_333_333);
        assert!(path.iter().all(|y| *y >= 1000.0) && *path.last().unwrap() == 1000.0 && fling.settle.target() == 1000.0,
            "momentum from exactly the end springs back to it: {path:?}");
    }

    #[test]
    fn mouse_wheel_notches_step_and_never_glide() {
        let mut rig = TouchpadRig::at(200.0);
        for at in 0..5 {
            let effects = rig.send(crate::ScrollGesture::Detent, 120.0, at * 16);
            assert!(effects.contains(&Effect::CancelFling(ScrollAreaKey(9))) && !starts_glide(&effects));
        }
        assert_eq!(rig.scroll.offset_y(), 800.0);
        assert_eq!(rig.scroll.scroll_release_due(), None, "a notch never waits for a lift");
        rig.send(crate::ScrollGesture::Detent, 400.0, 100);
        assert_eq!(rig.scroll.offset_y(), 1000.0, "a notch stops at the end without overscrolling");
    }

    #[test]
    fn a_new_touch_wheel_click_or_touchpad_scroll_stops_a_glide() {
        let touch = crate::PointerSource::Touch { id: 1 };
        let mouse = crate::PointerSource::Mouse { button: crate::MouseButton::Primary };
        for interrupt in 0..4 {
            let mut rig = TouchpadRig::at(200.0);
            rig.stream(crate::ScrollGesture::Held, &[6.0, 12.0, 14.0, 14.0, 15.0], 0, 8);
            let lift = rig.send(crate::ScrollGesture::Lift, 0.0, 40);
            let fling = lift.iter().find_map(|e| match e { Effect::StartFling(f) => Some(*f), _ => None }).expect("the lift glides");
            let mut comp = CompositorMotionState::new();
            comp.start_scroll_fling(fling);
            comp.apply_and_step(60 * MS, &mut rig.scene);
            let area = Some((rig.binding.scroll_id, rig.binding.transform_id, 1000.0));
            let pointer = |source| crate::PointerEvent::from_source(source, crate::PointerPhase::Down, [100.0, 200.0], [200.0, 400.0], 70 * MS);
            let effects = match interrupt {
                0 => rig.scroll.handle_pointer::<()>(&pointer(touch), area).effects_vec(),
                1 => rig.scroll.handle_pointer::<()>(&pointer(mouse), area).effects_vec(),
                2 => rig.send(crate::ScrollGesture::Detent, 120.0, 70),
                _ => rig.send(crate::ScrollGesture::Held, 2.0, 70),
            };
            comp.apply_effects(&effects);
            assert!(!comp.is_active(), "interrupt {interrupt} stops the glide: {effects:?}");
        }
    }

    #[test]
    fn a_touchpad_glide_into_the_end_overshoots_within_a_bound_and_settles_exactly_at_the_edge() {
        for frame in [16_666_667, 8_333_333] {
            let mut rig = TouchpadRig::at(700.0);
            rig.stream(crate::ScrollGesture::Held, &[8.0, 16.0, 20.0, 20.0, 20.0, 20.0], 0, 8);
            let effects = rig.send(crate::ScrollGesture::Lift, 0.0, 48);
            let (fling, path) = rig.glide(&effects, 48 * MS, frame);
            let peak = path.iter().copied().fold(f32::MIN, f32::max);
            let bound = appkit_overshoot_bound(fling.velocity_y);
            assert!(peak > 1000.0 && peak - 1000.0 <= bound, "the glide carries a little past the end, at most {bound}: {peak}");
            let after = path.iter().position(|y| *y == peak).unwrap();
            assert!(path[after..].iter().all(|y| *y >= 1000.0 - 0.25), "it returns without bouncing back past the edge: {path:?}");
            assert_eq!((fling.settle.target(), *path.last().unwrap()), (1000.0, 1000.0), "it settles exactly at the end");
        }
    }

    #[test]
    fn a_touchpad_scroll_past_the_edge_resists_springs_back_and_new_input_takes_over_the_spring() {
        let mut rig = TouchpadRig::at(0.0);
        let shown = rig.stream(crate::ScrollGesture::Held, &[-20.0; 10], 0, 8);
        let over: Vec<f32> = shown.iter().map(|y| -y).collect();
        assert!(over.windows(2).all(|pair| pair[1] > pair[0]) && over[9] < 200.0, "the grid follows the fingers past the top, less than they move: {over:?}");
        let steps: Vec<f32> = over.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(steps.windows(2).all(|pair| pair[1] < pair[0]), "each further pixel gives less: {steps:?}");
        let effects = rig.send(crate::ScrollGesture::Lift, 0.0, 80);
        let (fling, path) = rig.glide(&effects, 80 * MS, 8_333_333);
        assert_eq!((fling.settle.target(), *path.last().unwrap()), (0.0, 0.0), "it springs back exactly to the top");
        assert!(path.iter().all(|y| *y <= 0.25), "the spring never passes the top: {path:?}");

        let mut rig = TouchpadRig::at(0.0);
        rig.stream(crate::ScrollGesture::Held, &[-20.0; 10], 0, 8);
        let effects = rig.send(crate::ScrollGesture::Lift, 0.0, 80);
        let fling = effects.iter().find_map(|e| match e { Effect::StartFling(f) => Some(*f), _ => None }).unwrap();
        let mut comp = CompositorMotionState::new();
        comp.start_scroll_fling(fling);
        let mut spring_at = 0.0;
        for frame in 1..=3 {
            for (_, y) in comp.apply_and_step(80 * MS + frame * 8_333_333, &mut rig.scene).scroll_updates {
                rig.scroll.sync_offset(y, Some(1000.0));
                spring_at = y;
            }
        }
        assert!(spring_at < -1.0, "the spring is still under way: {spring_at}");
        let effects = rig.send(crate::ScrollGesture::Held, 1.0, 110);
        comp.apply_effects(&effects);
        assert!(!comp.is_active(), "new fingers stop the spring: {effects:?}");
        let held = rig.scroll.offset_y();
        assert!(held < 0.0 && (held - spring_at).abs() < 1.0, "the fingers pick the grid up where the spring had it: {held} vs {spring_at}");
    }

    #[test]
    fn sync_from_preserves_running_progress_and_never_resurrects_settled_motion() {
        let mut scene = SceneTransaction::empty(ctk_scene::Size::new(400.0, 400.0), 1.0);
        let tx = scene.transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let scroll_tx = scene.transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let scroll_id = scene.scrolls.push(ctk_scene::ScrollNode {
            offset: ctk_scene::SyncedScrollOffset::default(),
            content_size: ctk_scene::Size::new(200.0, 400.0),
            viewport_size: ctk_scene::Size::new(200.0, 200.0),
            transform: scroll_tx,
        });

        let spring_curve = Curve::Spring { stiffness: 420.0, damping: 41.0, mass: 1.0 };
        let spring = Animation::spring(
            AnimTarget::Transform(tx),
            AnimProp::Translation,
            spring_curve,
            [100.0, 100.0],
            [240.0, 180.0],
            1_000_000,
        );
        let edge = crate::settle::Zone::Resist { max_travel: 300.0, stiffness: crate::settle::RUBBER_BAND };
        let mut settle = crate::DragSettle::at(0.0);
        settle.fling(&crate::component::scroll_settle_spec(200.0, edge), 0.0, 400.0, 1_000_000, false);
        let fling = ScrollFlingAnim {
            key: ScrollAreaKey(1),
            scroll_id,
            transform: scroll_tx,
            offset_y: 0.0,
            velocity_y: 400.0,
            max_scroll_y: 200.0,
            edge,
            settle,
            settled_max: 200.0,
        };

        let mut ui = CompositorMotionState::new();
        ui.start(spring);
        ui.start_scroll_fling(fling);

        let mut comp = CompositorMotionState::new();
        comp.start_scroll_fling(fling);
        comp.sync_from(&ui);
        assert!(comp.is_active());

        let mut t = 1_000_000u64;
        for _ in 0..4 {
            t += 8_333_333;
            comp.apply_and_step(t, &mut scene);
        }
        let mid = comp.animation(AnimTarget::Transform(tx), AnimProp::Translation).unwrap().value;
        assert!((mid[0] - 100.0).abs() > 1.0);

        comp.sync_from(&ui);
        let kept = comp.animation(AnimTarget::Transform(tx), AnimProp::Translation).unwrap().value;
        assert_eq!(kept, mid);

        for _ in 0..240 {
            t += 16_666_667;
            if !comp.apply_and_step(t, &mut scene).any_active {
                break;
            }
        }
        assert!(!comp.is_active());

        comp.sync_from(&ui);
        assert!(!comp.is_active());

        assert!(ui.clear_active());
        assert!(!ui.is_active());

        let next_spring = Animation::spring(
            AnimTarget::Transform(tx),
            AnimProp::Translation,
            spring_curve,
            [240.0, 180.0],
            [120.0, 140.0],
            t + 1_000_000,
        );
        ui.start(next_spring);
        comp.sync_from(&ui);
        assert!(comp.is_active());
    }

    #[test]
    fn settle_tolerance_is_per_property_and_reduced_motion_cuts_immediately() {
        let spring_curve = Curve::Spring { stiffness: 420.0, damping: 41.0, mass: 1.0 };
        let scale = Animation::spring(
            AnimTarget::Transform(TransformId::ROOT),
            AnimProp::Scale,
            spring_curve,
            [0.85, 0.85],
            [1.0, 1.0],
            0,
        );
        assert!(!scale.is_settled());

        let opacity = Animation::spring(
            AnimTarget::Effect(EffectId::ROOT),
            AnimProp::Opacity,
            spring_curve,
            [0.85, 0.0],
            [1.0, 0.0],
            0,
        );
        assert!(!opacity.is_settled());

        let near_translation = Animation::spring(
            AnimTarget::Transform(TransformId::ROOT),
            AnimProp::Translation,
            spring_curve,
            [99.9, 50.1],
            [100.0, 50.0],
            0,
        );
        assert!(near_translation.is_settled());

        let mut motion = CompositorMotionState::new();
        motion.set_reduced_motion(true);
        let tr = Transition::new(AnimProp::Translation, Curve::Smoothstep, Duration::from_millis(200));
        motion.start(Animation::tween(AnimTarget::Transform(TransformId::ROOT), tr, [-200.0, 0.0], [0.0, 0.0], 10));
        let mut scene = SceneTransaction::empty(ctk_scene::Size::new(200.0, 200.0), 1.0);
        let outcome = motion.apply_and_step(11, &mut scene);
        assert!(!outcome.any_active);
        assert_eq!(scene.transforms.world_offset(TransformId::ROOT), [0.0, 0.0]);
    }

    #[test]
    fn cross_fade_runs_once_from_its_first_frame_settles_within_its_token_and_is_instant_under_reduced_motion() {
        let tokens = crate::MotionTokens::DEFAULT;
        let token_ns = tokens.fast.as_nanos() as u64;
        let mut ui = CompositorMotionState::new();
        ui.request_cross_fade(tokens.cross_fade(), 5);
        assert!(!ui.is_active(), "a request is not motion on the UI side");
        let mut comp = CompositorMotionState::new();
        let mut scene = SceneTransaction::empty(ctk_scene::Size::new(200.0, 200.0), 1.0);
        assert!(comp.sync_from(&ui));
        assert!(!comp.sync_from(&ui), "a carried request is adopted once");
        assert_eq!(comp.cross_fade_opacity(40), None, "the fade waits for the frame that captures the outgoing chrome");
        comp.begin_cross_fade(40);
        assert!(comp.apply_and_step(40, &mut scene).any_active);
        assert_eq!(comp.cross_fade_opacity(40), Some(1.0));
        let middle = comp.cross_fade_opacity(40 + token_ns / 2).unwrap();
        assert!((middle - (1.0 - tokens.ease_out.sample(0.5))).abs() < 1e-6, "{middle}");
        assert!(comp.apply_and_step(40 + token_ns - 1, &mut scene).any_active);
        assert!(!comp.apply_and_step(40 + token_ns, &mut scene).any_active);
        assert_eq!(comp.cross_fade_opacity(40 + token_ns), None);
        assert!(!comp.sync_from(&ui) && !comp.is_active(), "a settled fade never restarts");

        ui.set_reduced_motion(true);
        ui.request_cross_fade(tokens.cross_fade(), 50);
        assert!(!comp.sync_from(&ui));
        comp.begin_cross_fade(60);
        assert!(!comp.is_active() && comp.cross_fade_opacity(60).is_none());
    }
}
