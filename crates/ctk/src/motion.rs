use std::collections::HashMap;

use ctk_scene::{EffectId, Rect, SceneTransaction, ScrollId, TransformId, TransformTree};

use crate::component::slider_fraction;
use crate::dispatch::DEFAULT_DRAG_SLOP;
use crate::sliders::{ScrollKey, slider_thumb_offset};

#[derive(Clone, Debug, PartialEq)]
pub enum DirectGestureBinding {
    Translate {
        transforms: Vec<TransformId>,
        origin: [f32; 2],
        base_offset: [f32; 2],
        axis_mask: [f32; 2],
        clamp_min: [f32; 2],
        clamp_max: [f32; 2],
    },
    Scroll {
        key: ScrollKey,
        transform_id: TransformId,
        origin_y: f32,
        start_offset_y: f32,
        max_scroll_y: f32,
        slop_cleared: bool,
    },
    SliderThumb {
        transform_id: TransformId,
        track: Rect,
        vertical: bool,
    },
}

impl DirectGestureBinding {
    pub fn evaluate(&self, pos: [f32; 2]) -> Option<Vec<(TransformId, [f32; 2])>> {
        match self {
            Self::Translate {
                transforms,
                origin,
                base_offset,
                axis_mask,
                clamp_min,
                clamp_max,
            } => {
                if transforms.is_empty() {
                    return None;
                }
                let dx = ((pos[0] - origin[0]) * axis_mask[0]).clamp(clamp_min[0], clamp_max[0]);
                let dy = ((pos[1] - origin[1]) * axis_mask[1]).clamp(clamp_min[1], clamp_max[1]);
                let offset = [base_offset[0] + dx, base_offset[1] + dy];
                Some(transforms.iter().map(|&id| (id, offset)).collect())
            }
            Self::Scroll {
                transform_id,
                origin_y,
                start_offset_y,
                max_scroll_y,
                slop_cleared,
                ..
            } => {
                let dy = *origin_y - pos[1];
                if !*slop_cleared && dy.abs() < DEFAULT_DRAG_SLOP {
                    return None;
                }
                let next_y = (*start_offset_y + dy).clamp(0.0, (*max_scroll_y).max(0.0));
                Some(vec![(*transform_id, [0.0, -next_y])])
            }
            Self::SliderThumb {
                transform_id,
                track,
                vertical,
            } => {
                let frac = slider_fraction(*track, *vertical, pos);
                let offset = slider_thumb_offset(*track, *vertical, frac);
                Some(vec![(*transform_id, offset)])
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectScrollTarget {
    pub key: ScrollKey,
    pub transform_id: TransformId,
    pub viewport_rect: Rect,
    pub offset_y: f32,
    pub max_scroll_y: f32,
}

pub const ZEN_FADE_DURATION_NS: u64 = 180_000_000;
pub const BUBBLE_SPRING_STEP_S: f32 = 1.0 / 240.0;
const BUBBLE_SPRING_STIFFNESS: f32 = 420.0;
const BUBBLE_SPRING_DAMPING: f32 = 41.0;
const FLING_DECELERATION: f32 = 4.2;
const FLING_STOP_VELOCITY: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformAnim {
    pub id: TransformId,
    pub from_translation: [f32; 2],
    pub to_translation: [f32; 2],
    pub from_scale: [f32; 2],
    pub to_scale: [f32; 2],
    pub start_ns: u64,
    pub duration_ns: u64,
}

impl TransformAnim {
    pub fn evaluate(&self, now_ns: u64) -> ([f32; 2], [f32; 2], bool) {
        let (eased, done) = ease_out_cubic(now_ns, self.start_ns, self.duration_ns);
        let translation = [
            lerp(self.from_translation[0], self.to_translation[0], eased),
            lerp(self.from_translation[1], self.to_translation[1], eased),
        ];
        let scale = [
            lerp(self.from_scale[0], self.to_scale[0], eased),
            lerp(self.from_scale[1], self.to_scale[1], eased),
        ];
        (translation, scale, done)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpacityAnim {
    pub id: EffectId,
    pub from: f32,
    pub to: f32,
    pub start_ns: u64,
    pub duration_ns: u64,
}

impl OpacityAnim {
    pub fn evaluate(&self, now_ns: u64) -> (f32, bool) {
        let (eased, done) = ease_out_cubic(now_ns, self.start_ns, self.duration_ns);
        (lerp(self.from, self.to, eased).clamp(0.0, 1.0), done)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringBubbleAnim {
    pub bubble_id: u32,
    pub transform: TransformId,
    pub position: [f32; 2],
    pub velocity: [f32; 2],
    pub target: [f32; 2],
    pub last_ns: u64,
}

impl SpringBubbleAnim {
    pub fn new(
        bubble_id: u32,
        transform: TransformId,
        position: [f32; 2],
        target: [f32; 2],
        now_ns: u64,
    ) -> Self {
        Self {
            bubble_id,
            transform,
            position,
            velocity: [0.0, 0.0],
            target,
            last_ns: now_ns,
        }
    }

    pub fn step(&mut self, now_ns: u64) -> bool {
        let elapsed_s = ((now_ns.saturating_sub(self.last_ns)) as f32 / 1_000_000_000.0).min(0.05);
        self.last_ns = now_ns;
        if elapsed_s <= 0.0 {
            return !self.is_settled();
        }
        let mut remaining = elapsed_s;
        while remaining > 0.0 {
            let dt = remaining.min(BUBBLE_SPRING_STEP_S);
            for axis in 0..2 {
                let disp = self.position[axis] - self.target[axis];
                let accel =
                    -BUBBLE_SPRING_STIFFNESS * disp - BUBBLE_SPRING_DAMPING * self.velocity[axis];
                self.velocity[axis] += accel * dt;
                self.position[axis] += self.velocity[axis] * dt;
            }
            remaining -= dt;
        }
        if self.is_settled() {
            self.position = self.target;
            self.velocity = [0.0, 0.0];
            false
        } else {
            true
        }
    }

    pub fn is_settled(&self) -> bool {
        let dx = (self.position[0] - self.target[0]).abs();
        let dy = (self.position[1] - self.target[1]).abs();
        let vx = self.velocity[0].abs();
        let vy = self.velocity[1].abs();
        dx < 0.25 && dy < 0.25 && vx < 2.0 && vy < 2.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollFlingAnim {
    pub key: ScrollKey,
    pub scroll_id: ScrollId,
    pub transform: TransformId,
    pub offset_y: f32,
    pub velocity_y: f32,
    pub max_scroll_y: f32,
    pub last_ns: u64,
}

impl ScrollFlingAnim {
    pub fn step(&mut self, now_ns: u64) -> bool {
        let dt = ((now_ns.saturating_sub(self.last_ns)) as f32 / 1_000_000_000.0).min(0.05);
        self.last_ns = now_ns;
        if dt <= 0.0 {
            return self.velocity_y.abs() >= FLING_STOP_VELOCITY;
        }
        let decay = (-FLING_DECELERATION * dt).exp();
        let next_v = self.velocity_y * decay;
        let avg_v = 0.5 * (self.velocity_y + next_v);
        let next_y = (self.offset_y + avg_v * dt).clamp(0.0, self.max_scroll_y.max(0.0));
        let hit_bound =
            (next_y <= 0.0 && next_v < 0.0) || (next_y >= self.max_scroll_y && next_v > 0.0);
        self.offset_y = next_y;
        self.velocity_y = if hit_bound { 0.0 } else { next_v };
        !hit_bound && self.velocity_y.abs() >= FLING_STOP_VELOCITY
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimationStepOutcome {
    pub any_active: bool,
    pub changed: bool,
    pub dirty_rects: Vec<Rect>,
    pub completed_transforms: Vec<TransformId>,
    pub completed_effects: Vec<EffectId>,
    pub completed_bubbles: Vec<u32>,
    pub scroll_updates: Vec<(ScrollKey, f32)>,
}

#[derive(Clone, Debug, Default)]
pub struct CompositorMotionState {
    pub transform_anims: Vec<TransformAnim>,
    pub opacity_anims: Vec<OpacityAnim>,
    pub bubble_springs: Vec<SpringBubbleAnim>,
    pub scroll_flings: Vec<ScrollFlingAnim>,
    pub local_offsets: HashMap<TransformId, [f32; 2]>,
    pub last_bounds: HashMap<TransformId, Rect>,
    pub last_effect_bounds: HashMap<EffectId, Rect>,
}

impl CompositorMotionState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        !self.transform_anims.is_empty()
            || !self.opacity_anims.is_empty()
            || !self.bubble_springs.is_empty()
            || !self.scroll_flings.is_empty()
    }

    pub fn start_scroll_fling(&mut self, fling: ScrollFlingAnim) {
        self.scroll_flings.retain(|f| f.key != fling.key);
        if fling.velocity_y.abs() >= FLING_STOP_VELOCITY && fling.max_scroll_y > 0.0 {
            self.scroll_flings.push(fling);
        }
    }

    pub fn cancel_scroll_fling(&mut self, key: ScrollKey) {
        self.scroll_flings.retain(|f| f.key != key);
    }

    pub fn rebind_scroll_fling(
        &mut self,
        key: ScrollKey,
        scroll_id: ScrollId,
        transform: TransformId,
        max_scroll_y: f32,
    ) {
        for fling in &mut self.scroll_flings {
            if fling.key == key {
                fling.scroll_id = scroll_id;
                fling.transform = transform;
                fling.max_scroll_y = max_scroll_y;
                fling.offset_y = fling.offset_y.clamp(0.0, max_scroll_y.max(0.0));
            }
        }
    }

    pub fn start_transform(&mut self, anim: TransformAnim) {
        self.transform_anims.retain(|a| a.id != anim.id);
        self.transform_anims.push(anim);
    }

    pub fn start_opacity(&mut self, anim: OpacityAnim) {
        self.opacity_anims.retain(|a| a.id != anim.id);
        self.opacity_anims.push(anim);
    }

    pub fn set_bubble_target(
        &mut self,
        bubble_id: u32,
        transform: TransformId,
        current: [f32; 2],
        target: [f32; 2],
        now_ns: u64,
    ) {
        if let Some(existing) = self
            .bubble_springs
            .iter_mut()
            .find(|b| b.bubble_id == bubble_id)
        {
            existing.transform = transform;
            existing.target = target;
            existing.last_ns = now_ns;
        } else if (current[0] - target[0]).abs() > 0.5 || (current[1] - target[1]).abs() > 0.5 {
            self.bubble_springs.push(SpringBubbleAnim::new(
                bubble_id,
                transform,
                current,
                target,
                now_ns,
            ));
        }
    }

    pub fn set_local_offset(&mut self, id: TransformId, offset: [f32; 2]) {
        self.local_offsets.insert(id, offset);
    }

    pub fn clear_local_offset(&mut self, id: TransformId) {
        self.local_offsets.remove(&id);
    }

    pub fn clear_all_local_offsets(&mut self) {
        self.local_offsets.clear();
    }

    pub fn sync_from(&mut self, other: &CompositorMotionState) {
        self.transform_anims = other.transform_anims.clone();
        self.opacity_anims = other.opacity_anims.clone();
        self.bubble_springs = other.bubble_springs.clone();
        for fling in &other.scroll_flings {
            if let Some(existing) = self.scroll_flings.iter_mut().find(|f| f.key == fling.key) {
                existing.scroll_id = fling.scroll_id;
                existing.transform = fling.transform;
                existing.max_scroll_y = fling.max_scroll_y;
            } else {
                self.scroll_flings.push(*fling);
            }
        }
    }

    pub fn apply_and_step(
        &mut self,
        now_ns: u64,
        scene: &mut SceneTransaction,
    ) -> AnimationStepOutcome {
        let mut outcome = AnimationStepOutcome::default();
        let mut touched_transforms: Vec<TransformId> = Vec::new();
        let mut touched_effects: Vec<EffectId> = Vec::new();

        let mut remaining_tx = Vec::with_capacity(self.transform_anims.len());
        for anim in self.transform_anims.drain(..) {
            let (translation, scale, done) = anim.evaluate(now_ns);
            if scene.transforms.get(anim.id).is_some() {
                let prev = bounds_for_transform(scene, anim.id);
                if !prev.is_empty() {
                    outcome.dirty_rects.push(prev);
                }
                scene.transforms.set_translation(anim.id, translation);
                scene.transforms.set_scale(anim.id, scale);
                touched_transforms.push(anim.id);
                outcome.changed = true;
            }
            if done {
                outcome.completed_transforms.push(anim.id);
            } else {
                remaining_tx.push(anim);
            }
        }
        self.transform_anims = remaining_tx;

        let mut remaining_bubbles = Vec::with_capacity(self.bubble_springs.len());
        for mut spring in self.bubble_springs.drain(..) {
            let active = spring.step(now_ns);
            if scene.transforms.get(spring.transform).is_some() {
                let prev = bounds_for_transform(scene, spring.transform);
                if !prev.is_empty() {
                    outcome.dirty_rects.push(prev);
                }
                scene
                    .transforms
                    .set_translation(spring.transform, spring.position);
                touched_transforms.push(spring.transform);
                outcome.changed = true;
            }
            if active {
                remaining_bubbles.push(spring);
            } else {
                outcome.completed_bubbles.push(spring.bubble_id);
            }
        }
        self.bubble_springs = remaining_bubbles;

        let mut remaining_flings = Vec::with_capacity(self.scroll_flings.len());
        for mut fling in self.scroll_flings.drain(..) {
            let active = fling.step(now_ns);
            if scene.transforms.get(fling.transform).is_some() {
                let prev = self
                    .last_bounds
                    .get(&fling.transform)
                    .copied()
                    .unwrap_or_else(|| bounds_for_transform(scene, fling.transform));
                if !prev.is_empty() {
                    outcome.dirty_rects.push(prev);
                }
                scene
                    .transforms
                    .set_translation(fling.transform, [0.0, -fling.offset_y]);
                if let Some(node) = scene.scrolls.get_mut(fling.scroll_id) {
                    node.offset.base = [0.0, fling.offset_y];
                    node.offset.active_delta = [0.0, 0.0];
                    node.offset.pending_delta = [0.0, 0.0];
                }
                touched_transforms.push(fling.transform);
                outcome.scroll_updates.push((fling.key, fling.offset_y));
                outcome.changed = true;
            }
            if active {
                remaining_flings.push(fling);
            } else {
                outcome.completed_transforms.push(fling.transform);
            }
        }
        self.scroll_flings = remaining_flings;

        for (&id, &offset) in &self.local_offsets {
            if scene.transforms.get(id).is_some() {
                let prev = self
                    .last_bounds
                    .get(&id)
                    .copied()
                    .unwrap_or_else(|| bounds_for_transform(scene, id));
                if !prev.is_empty() {
                    outcome.dirty_rects.push(prev);
                }
                scene.transforms.set_translation(id, offset);
                touched_transforms.push(id);
                outcome.changed = true;
            }
        }

        let mut remaining_fx = Vec::with_capacity(self.opacity_anims.len());
        for anim in self.opacity_anims.drain(..) {
            let (opacity, done) = anim.evaluate(now_ns);
            if scene.effects.get(anim.id).is_some() {
                scene.effects.set_opacity(anim.id, opacity);
                touched_effects.push(anim.id);
                outcome.changed = true;
            }
            if done {
                outcome.completed_effects.push(anim.id);
            } else {
                remaining_fx.push(anim);
            }
        }
        self.opacity_anims = remaining_fx;

        if outcome.changed {
            scene.transforms.resolve();
            scene.effects.resolve();

            for id in touched_transforms {
                let new_bounds = bounds_for_transform(scene, id);
                if let Some(prev) = self.last_bounds.insert(id, new_bounds) {
                    if !prev.is_empty() {
                        outcome.dirty_rects.push(prev);
                    }
                }
                if !new_bounds.is_empty() {
                    outcome.dirty_rects.push(new_bounds);
                }
            }
            for id in touched_effects {
                let b = bounds_for_effect(scene, id);
                if let Some(prev) = self.last_effect_bounds.insert(id, b) {
                    if !prev.is_empty() {
                        outcome.dirty_rects.push(prev);
                    }
                }
                if !b.is_empty() {
                    outcome.dirty_rects.push(b);
                }
            }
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
    let mut union = Rect::ZERO;
    for cmd in &scene.display_list.commands {
        let cmd_tx = match cmd {
            ctk_scene::DrawCmd::QuadSdf { transform, .. }
            | ctk_scene::DrawCmd::ShadowSdf { transform, .. }
            | ctk_scene::DrawCmd::GlassPanel { transform, .. }
            | ctk_scene::DrawCmd::GlyphRun { transform, .. }
            | ctk_scene::DrawCmd::Image { transform, .. }
            | ctk_scene::DrawCmd::Icon { transform, .. }
            | ctk_scene::DrawCmd::PunchHole { transform, .. } => *transform,
            ctk_scene::DrawCmd::Custom(draw) => draw.transform,
            ctk_scene::DrawCmd::TextRun(run) => run.transform,
        };
        if transform_is_descendant(&scene.transforms, cmd_tx, id) {
            union = union.union(cmd.world_bounds(&scene.transforms));
        }
    }
    if union.is_empty() {
        union
    } else {
        union.expand(4.0)
    }
}

fn bounds_for_effect(scene: &SceneTransaction, id: EffectId) -> Rect {
    let mut union = Rect::ZERO;
    for cmd in &scene.display_list.commands {
        let cmd_fx = match cmd {
            ctk_scene::DrawCmd::QuadSdf { effect, .. }
            | ctk_scene::DrawCmd::ShadowSdf { effect, .. }
            | ctk_scene::DrawCmd::GlassPanel { effect, .. }
            | ctk_scene::DrawCmd::GlyphRun { effect, .. }
            | ctk_scene::DrawCmd::Image { effect, .. }
            | ctk_scene::DrawCmd::Icon { effect, .. }
            | ctk_scene::DrawCmd::PunchHole { effect, .. } => *effect,
            ctk_scene::DrawCmd::Custom(draw) => draw.effect,
            ctk_scene::DrawCmd::TextRun(run) => run.effect,
        };
        if cmd_fx == id {
            union = union.union(cmd.world_bounds(&scene.transforms));
        }
    }
    if union.is_empty() {
        union
    } else {
        union.expand(4.0)
    }
}

fn ease_out_cubic(now_ns: u64, start_ns: u64, duration_ns: u64) -> (f32, bool) {
    if duration_ns == 0 || now_ns >= start_ns.saturating_add(duration_ns) {
        return (1.0, true);
    }
    let t = (now_ns.saturating_sub(start_ns) as f32 / duration_ns as f32).clamp(0.0, 1.0);
    let inv = 1.0 - t;
    (1.0 - inv * inv * inv, false)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
