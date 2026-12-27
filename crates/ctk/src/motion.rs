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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeclaredScale {
    pub key: u64,
    pub transform: TransformId,
    pub pivot: [f32; 2],
    pub target: f32,
    pub spring: Curve,
    pub started_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeclaredTranslation {
    pub key: u64,
    pub transform: TransformId,
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub damage: Rect,
    pub transition: Transition,
    pub started_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeclaredSettleTranslation {
    pub key: u64,
    pub transform: TransformId,
    pub base: [f32; 2],
    pub scale: [f32; 2],
    pub range: [f32; 2],
    pub damage: Rect,
    pub settle: crate::DragSettle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeclaredLiveTranslation {
    pub key: u64,
    pub transform: TransformId,
    pub base: [f32; 2],
    pub scale: [f32; 2],
    pub damage: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeclaredOpacity {
    pub key: u64,
    pub effect: EffectId,
    pub from: f32,
    pub to: f32,
    pub damage: Rect,
    pub transition: Transition,
    pub started_ns: u64,
}

pub(crate) fn sample_scale_spring(
    from: f32,
    from_velocity: f32,
    target: f32,
    spring: Curve,
    elapsed_ns: u64,
) -> (f32, f32, bool) {
    let elapsed_s = elapsed_ns as f32 * 1e-9;
    let Some((disp, vel)) = spring.spring_state(from - target, from_velocity, elapsed_s) else {
        return (target, 0.0, false);
    };
    let (pos_eps, vel_eps) = AnimProp::Scale.settle_tolerance();
    if disp.abs() < pos_eps && vel.abs() < vel_eps {
        (target, 0.0, false)
    } else {
        (target + disp, vel, true)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LiveScale {
    key: u64,
    transform: TransformId,
    pivot: [f32; 2],
    from: f32,
    from_velocity: f32,
    current: f32,
    target: f32,
    spring: Curve,
    start_ns: u64,
    last_step_ns: u64,
    active: bool,
    applied: bool,
    last_bounds: Option<Rect>,
}

impl LiveScale {
    fn sample(&self, now_ns: u64) -> (f32, f32, bool) {
        sample_scale_spring(
            self.from,
            self.from_velocity,
            self.target,
            self.spring,
            now_ns.saturating_sub(self.start_ns),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TranslationDriver {
    Transition {
        from: [f32; 2],
        to: [f32; 2],
        transition: Transition,
        start_ns: u64,
        decl_from: [f32; 2],
        decl_started_ns: u64,
    },
    Settle {
        base: [f32; 2],
        scale: [f32; 2],
        range: [f32; 2],
        settle: crate::DragSettle,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LiveTranslation {
    key: u64,
    transform: TransformId,
    driver: TranslationDriver,
    current: [f32; 2],
    damage: Rect,
    last_step_ns: u64,
    active: bool,
    applied: bool,
    last_bounds: Option<Rect>,
}

impl LiveTranslation {
    fn sample(&self, now_ns: u64) -> ([f32; 2], bool) {
        match self.driver {
            TranslationDriver::Transition { from, to, transition, start_ns, .. } => {
                match transition.progress(now_ns.saturating_sub(start_ns)) {
                    Some(p) => (
                        [from[0] + (to[0] - from[0]) * p, from[1] + (to[1] - from[1]) * p],
                        true,
                    ),
                    None => (to, false),
                }
            }
            TranslationDriver::Settle { base, scale, range, settle } => {
                let active = settle.settling(now_ns);
                let value = if active { settle.sample(now_ns) } else { settle.target() }.clamp(range[0], range[1]);
                ([base[0] + scale[0] * value, base[1] + scale[1] * value], active)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LiveOpacity {
    key: u64,
    effect: EffectId,
    from: f32,
    to: f32,
    current: f32,
    damage: Rect,
    transition: Transition,
    start_ns: u64,
    decl_from: f32,
    decl_started_ns: u64,
    last_step_ns: u64,
    active: bool,
    applied: bool,
}

impl LiveOpacity {
    fn sample(&self, now_ns: u64) -> (f32, bool) {
        match self.transition.progress(now_ns.saturating_sub(self.start_ns)) {
            Some(p) => ((self.from + (self.to - self.from) * p).clamp(0.0, 1.0), true),
            None => (self.to.clamp(0.0, 1.0), false),
        }
    }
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
    declared_scales: Vec<DeclaredScale>,
    live_scales: Vec<LiveScale>,
    declared_translations: Vec<DeclaredTranslation>,
    declared_settle_translations: Vec<DeclaredSettleTranslation>,
    live_translations: Vec<LiveTranslation>,
    declared_opacities: Vec<DeclaredOpacity>,
    live_opacities: Vec<LiveOpacity>,
    scroll_flings: Vec<ScrollFlingAnim>,
    scroll_offsets: HashMap<ScrollId, f32>,
    pub last_bounds: HashMap<TransformId, Rect>,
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
            self.live_scales.clear();
            self.live_translations.clear();
            self.live_opacities.clear();
            self.cross_fade = None;
        }
    }

    pub fn set_declared_scales(&mut self, scales: Vec<DeclaredScale>) {
        self.declared_scales = scales;
    }

    pub fn declared_scales(&self) -> &[DeclaredScale] {
        &self.declared_scales
    }

    pub fn live_scale(&self, key: u64) -> Option<f32> {
        self.live_scales.iter().find(|s| s.key == key).map(|s| s.current)
    }

    pub fn set_declared_translations(&mut self, translations: Vec<DeclaredTranslation>) {
        self.declared_translations = translations;
    }

    pub fn push_declared_translation(&mut self, translation: DeclaredTranslation) {
        self.declared_translations.push(translation);
    }

    pub fn declared_translations(&self) -> &[DeclaredTranslation] {
        &self.declared_translations
    }

    pub fn set_declared_settle_translations(&mut self, translations: Vec<DeclaredSettleTranslation>) {
        self.declared_settle_translations = translations;
    }

    pub fn push_declared_settle_translation(&mut self, translation: DeclaredSettleTranslation) {
        self.declared_settle_translations.push(translation);
    }

    pub fn declared_settle_translations(&self) -> &[DeclaredSettleTranslation] {
        &self.declared_settle_translations
    }

    pub fn live_translation(&self, key: u64) -> Option<[f32; 2]> {
        self.live_translations.iter().find(|t| t.key == key).map(|t| t.current)
    }

    pub fn set_declared_opacities(&mut self, opacities: Vec<DeclaredOpacity>) {
        self.declared_opacities = opacities;
    }

    pub fn push_declared_opacity(&mut self, opacity: DeclaredOpacity) {
        self.declared_opacities.push(opacity);
    }

    pub fn declared_opacities(&self) -> &[DeclaredOpacity] {
        &self.declared_opacities
    }

    pub fn live_opacity(&self, key: u64) -> Option<f32> {
        self.live_opacities.iter().find(|o| o.key == key).map(|o| o.current)
    }

    pub fn is_active(&self) -> bool {
        self.live_scales.iter().any(|s| s.active)
            || self.live_translations.iter().any(|t| t.active)
            || self.live_opacities.iter().any(|o| o.active)
            || !self.scroll_flings.is_empty()
            || self.cross_fade.is_some_and(|fade| fade.start_ns.is_some())
    }

    pub fn shapes_frames(&self) -> bool {
        self.is_active() || self.has_scroll_offsets()
            || !self.live_scales.is_empty() || !self.live_translations.is_empty() || !self.live_opacities.is_empty()
    }

    pub fn request_cross_fade(&mut self, transition: Transition, now_ns: u64) {
        let transition = transition.effective(self.reduced_motion);
        self.cross_fade = (!transition.duration.is_zero()).then_some(CrossFade { transition, requested_ns: now_ns, start_ns: None });
    }

    pub fn begin_cross_fade(&mut self, now_ns: u64) {
        if let Some(fade) = &mut self.cross_fade { fade.start_ns.get_or_insert(now_ns); }
    }

    pub fn cancel_cross_fade(&mut self) {
        self.cross_fade = None;
    }

    pub fn cross_fade_opacity(&self, now_ns: u64) -> Option<f32> {
        self.cross_fade?.outgoing_opacity(now_ns)
    }

    pub fn clear_active(&mut self) -> bool {
        let had = !self.scroll_flings.is_empty();
        self.scroll_flings.clear();
        self.cross_fade = None;
        had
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

    pub fn set_scroll_offset(&mut self, id: ScrollId, offset_y: f32) {
        self.scroll_flings.retain(|f| f.scroll_id != id);
        self.scroll_offsets.insert(id, offset_y);
    }
    pub fn is_scroll_coasting(&self, key: ScrollAreaKey) -> bool {
        self.scroll_flings.iter().any(|f| f.key == key)
    }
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
        if self.reduced_motion {
            self.live_scales.clear();
            self.live_translations.clear();
            self.live_opacities.clear();
        } else {
            let prev = std::mem::take(&mut self.live_scales);
            for decl in &other.declared_scales {
                if let Some(existing) = prev.iter().find(|s| s.key == decl.key) {
                    let mut next = *existing;
                    next.transform = decl.transform;
                    next.pivot = decl.pivot;
                    next.applied = false;
                    if (next.target - decl.target).abs() > 1e-5 {
                        let at = decl.started_ns.max(next.last_step_ns);
                        let (cur, vel, _) = if next.active { next.sample(at) } else { (next.current, 0.0, false) };
                        next.from = cur;
                        next.from_velocity = vel;
                        next.current = cur;
                        next.target = decl.target;
                        next.spring = decl.spring;
                        next.start_ns = at;
                        next.last_step_ns = at;
                        next.active = true;
                    }
                    self.live_scales.push(next);
                } else if (decl.target - 1.0).abs() > 1e-5 {
                    self.live_scales.push(LiveScale {
                        key: decl.key,
                        transform: decl.transform,
                        pivot: decl.pivot,
                        from: 1.0,
                        from_velocity: 0.0,
                        current: 1.0,
                        target: decl.target,
                        spring: decl.spring,
                        start_ns: decl.started_ns,
                        last_step_ns: decl.started_ns,
                        active: true,
                        applied: false,
                        last_bounds: None,
                    });
                }
            }
            let prev_translations = std::mem::take(&mut self.live_translations);
            for decl in &other.declared_translations {
                let transition = decl.transition.effective(false);
                if transition.is_instant() {
                    continue;
                }
                if let Some(existing) = prev_translations.iter().find(|t| t.key == decl.key) {
                    let same = matches!(
                        existing.driver,
                        TranslationDriver::Transition { decl_started_ns, decl_from, to, transition: prev_tr, .. }
                            if decl_started_ns == decl.started_ns
                                && decl_from == decl.from
                                && to == decl.to
                                && prev_tr == transition
                    );
                    if same {
                        let mut next = *existing;
                        next.transform = decl.transform;
                        next.damage = decl.damage;
                        next.applied = false;
                        self.live_translations.push(next);
                    } else {
                        let at = decl.started_ns.max(existing.last_step_ns);
                        let from = if existing.active { existing.sample(at).0 } else { decl.from };
                        self.live_translations.push(LiveTranslation {
                            key: decl.key,
                            transform: decl.transform,
                            driver: TranslationDriver::Transition {
                                from,
                                to: decl.to,
                                transition,
                                start_ns: at,
                                decl_from: decl.from,
                                decl_started_ns: decl.started_ns,
                            },
                            current: from,
                            damage: decl.damage,
                            last_step_ns: at,
                            active: true,
                            applied: false,
                            last_bounds: existing.last_bounds,
                        });
                    }
                } else if (decl.from[0] - decl.to[0]).abs() > 1e-4 || (decl.from[1] - decl.to[1]).abs() > 1e-4 {
                    self.live_translations.push(LiveTranslation {
                        key: decl.key,
                        transform: decl.transform,
                        driver: TranslationDriver::Transition {
                            from: decl.from,
                            to: decl.to,
                            transition,
                            start_ns: decl.started_ns,
                            decl_from: decl.from,
                            decl_started_ns: decl.started_ns,
                        },
                        current: decl.from,
                        damage: decl.damage,
                        last_step_ns: decl.started_ns,
                        active: true,
                        applied: false,
                        last_bounds: None,
                    });
                }
            }
            for decl in &other.declared_settle_translations {
                let driver = TranslationDriver::Settle {
                    base: decl.base,
                    scale: decl.scale,
                    range: decl.range,
                    settle: decl.settle,
                };
                if let Some(existing) = prev_translations.iter().find(|t| t.key == decl.key && t.driver == driver) {
                    let mut next = *existing;
                    next.transform = decl.transform;
                    next.damage = decl.damage;
                    next.applied = false;
                    self.live_translations.push(next);
                } else if decl.settle.is_moving() {
                    let v = decl.settle.target().clamp(decl.range[0], decl.range[1]);
                    let last_bounds = prev_translations.iter().find(|t| t.key == decl.key).and_then(|t| t.last_bounds);
                    self.live_translations.push(LiveTranslation {
                        key: decl.key,
                        transform: decl.transform,
                        driver,
                        current: [decl.base[0] + decl.scale[0] * v, decl.base[1] + decl.scale[1] * v],
                        damage: decl.damage,
                        last_step_ns: 0,
                        active: true,
                        applied: false,
                        last_bounds,
                    });
                }
            }
            let prev_opacities = std::mem::take(&mut self.live_opacities);
            for decl in &other.declared_opacities {
                let transition = decl.transition.effective(false);
                if transition.is_instant() {
                    continue;
                }
                let from = decl.from.clamp(0.0, 1.0);
                let to = decl.to.clamp(0.0, 1.0);
                if let Some(existing) = prev_opacities.iter().find(|o| o.key == decl.key) {
                    let same = existing.decl_started_ns == decl.started_ns
                        && (existing.decl_from - from).abs() <= 1e-5
                        && (existing.to - to).abs() <= 1e-5
                        && existing.transition == transition;
                    if same {
                        let mut next = *existing;
                        next.effect = decl.effect;
                        next.damage = decl.damage;
                        next.applied = false;
                        self.live_opacities.push(next);
                    } else {
                        let at = decl.started_ns.max(existing.last_step_ns);
                        let start_val = if existing.active { existing.sample(at).0 } else { from };
                        self.live_opacities.push(LiveOpacity {
                            key: decl.key,
                            effect: decl.effect,
                            from: start_val,
                            to,
                            current: start_val,
                            damage: decl.damage,
                            transition,
                            start_ns: at,
                            decl_from: from,
                            decl_started_ns: decl.started_ns,
                            last_step_ns: at,
                            active: true,
                            applied: false,
                        });
                    }
                } else if (from - to).abs() > 1e-4 {
                    self.live_opacities.push(LiveOpacity {
                        key: decl.key,
                        effect: decl.effect,
                        from,
                        to,
                        current: from,
                        damage: decl.damage,
                        transition,
                        start_ns: decl.started_ns,
                        decl_from: from,
                        decl_started_ns: decl.started_ns,
                        last_step_ns: decl.started_ns,
                        active: true,
                        applied: false,
                    });
                }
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
        let mut touched_scales: Vec<usize> = Vec::new();
        let mut touched_translations: Vec<usize> = Vec::new();
        let mut transforms_changed = false;
        let mut effects_changed = false;

        for (index, scale) in self.live_scales.iter_mut().enumerate() {
            let (value, active) = if scale.active { let (value, _, active) = scale.sample(now_ns); (value, active) } else { (scale.current, false) };
            let adopted = !std::mem::replace(&mut scale.applied, true);
            let was_active = std::mem::replace(&mut scale.active, active);
            scale.current = value;
            if was_active {
                scale.last_step_ns = scale.last_step_ns.max(now_ns);
            }
            if let Some(node) = scene.transforms.get(scale.transform) {
                if was_active || (adopted && (node.scale[0] - value).abs() > 1e-5) {
                    let prev = scale
                        .last_bounds
                        .unwrap_or_else(|| bounds_for_transform(scene, scale.transform));
                    if !prev.is_empty() {
                        outcome.dirty_rects.push(prev);
                    }
                    touched_scales.push(index);
                    outcome.changed = true;
                }
                let translation = [0, 1].map(|axis| scale.pivot[axis] * (1.0 - value));
                scene.transforms.set_translation(scale.transform, translation);
                scene.transforms.set_scale(scale.transform, [value, value]);
                scene.transforms.set_moving(scale.transform, active);
                transforms_changed = true;
            }
        }

        for (index, translation) in self.live_translations.iter_mut().enumerate() {
            let (value, active) = if translation.active { translation.sample(now_ns) } else { (translation.current, false) };
            let apart = |a: [f32; 2]| (value[0] - a[0]).abs() > 1e-4 || (value[1] - a[1]).abs() > 1e-4;
            let adopted = !std::mem::replace(&mut translation.applied, true);
            let was_active = std::mem::replace(&mut translation.active, active);
            let stepped = apart(translation.current) || was_active != active || (was_active && adopted);
            translation.current = value;
            if was_active {
                translation.last_step_ns = translation.last_step_ns.max(now_ns);
            }
            if let Some(node) = scene.transforms.get(translation.transform) {
                if stepped || (adopted && apart(node.translation)) {
                    if !translation.damage.is_empty() {
                        outcome.dirty_rects.push(translation.damage);
                    } else {
                        let prev = translation
                            .last_bounds
                            .unwrap_or_else(|| bounds_for_transform(scene, translation.transform));
                        if !prev.is_empty() {
                            outcome.dirty_rects.push(prev);
                        }
                        touched_translations.push(index);
                    }
                    outcome.changed = true;
                }
                scene.transforms.set_translation(translation.transform, value);
                scene.transforms.set_moving(translation.transform, active);
                transforms_changed = true;
            }
        }

        for opacity in &mut self.live_opacities {
            let (value, active) = if opacity.active { opacity.sample(now_ns) } else { (opacity.current, false) };
            let adopted = !std::mem::replace(&mut opacity.applied, true);
            let was_active = std::mem::replace(&mut opacity.active, active);
            let changed = (value - opacity.current).abs() > 1e-4 || was_active != active || (was_active && adopted);
            opacity.current = value;
            if was_active {
                opacity.last_step_ns = opacity.last_step_ns.max(now_ns);
            }
            if let Some(&built) = scene.effects.get(opacity.effect) {
                scene.effects.set_opacity(opacity.effect, value);
                effects_changed = true;
                if changed || (adopted && scene.effects.get(opacity.effect) != Some(&built)) {
                    let damage = if opacity.damage.is_empty() {
                        bounds_for_effect(scene, opacity.effect)
                    } else {
                        opacity.damage
                    };
                    if !damage.is_empty() {
                        outcome.dirty_rects.push(damage);
                    }
                    outcome.changed = true;
                }
            }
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
                transforms_changed = true;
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
                transforms_changed = true;
                outcome.changed = true;
            }
        }

        if transforms_changed {
            scene.transforms.resolve();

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
            for index in touched_scales {
                let scale = &mut self.live_scales[index];
                let new_bounds = bounds_for_transform(scene, scale.transform);
                scale.last_bounds = Some(new_bounds);
                if !new_bounds.is_empty() {
                    outcome.dirty_rects.push(new_bounds);
                }
            }
            for index in touched_translations {
                let translation = &mut self.live_translations[index];
                let new_bounds = bounds_for_transform(scene, translation.transform);
                translation.last_bounds = Some(new_bounds);
                if !new_bounds.is_empty() {
                    outcome.dirty_rects.push(new_bounds);
                }
            }
        }

        if effects_changed {
            scene.effects.resolve();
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
    let mut union = Rect::ZERO;
    for cmd in scene.display_list.commands.iter() {
        if transform_is_descendant(&scene.transforms, cmd.transform(), id) {
            union = union.union(cmd.paint_world_bounds(&scene.transforms));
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
    for cmd in scene.display_list.commands.iter() {
        if cmd.effect() == id {
            union = union.union(cmd.world_bounds(&scene.transforms));
        }
    }
    union
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scale_scene(rect: Rect, scale: f32) -> (SceneTransaction, TransformId) {
        let mut scene = SceneTransaction::empty(ctk_scene::Size::new(400.0, 400.0), 1.0);
        let pivot = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        let tr = [pivot[0] * (1.0 - scale), pivot[1] * (1.0 - scale)];
        let tx = scene.transforms.push(Some(TransformId::ROOT), tr, [scale, scale]);
        let list = std::sync::Arc::make_mut(&mut scene.display_list);
        list.push(ctk_scene::DrawCmd::QuadSdf {
            rect,
            radii: ctk_scene::Radii::ZERO,
            shape: ctk_scene::ShapeKind::Squircle,
            fill: [1.0; 4],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: tx,
            clip: None,
            effect: ctk_scene::EffectId::ROOT,
        });
        scene.transforms.resolve();
        (scene, tx)
    }

    #[test]
    fn a_scene_built_mid_slide_that_arrives_after_the_slide_ends_presents_the_end_in_every_frame() {
        let page = Rect::new(0.0, 0.0, 300.0, 200.0);
        let badge = Rect::new(20.0, 20.0, 40.0, 40.0);
        let slide = Transition::new(AnimProp::Translation, Curve::Smoothstep, std::time::Duration::from_millis(200));
        let fade = Transition::new(AnimProp::Opacity, Curve::Smoothstep, std::time::Duration::from_millis(200));
        let built_at = |at_ns: u64| {
            let (mut scene, tx) = scale_scene(page, 1.0);
            let progress = slide.progress(at_ns).unwrap_or(1.0);
            scene.transforms.set_translation(tx, [300.0 * (1.0 - progress), 0.0]);
            scene.transforms.resolve();
            let effect = scene.effects.push(Some(EffectId::ROOT), progress);
            scene.effects.resolve();
            let mut ui = CompositorMotionState::new();
            ui.set_declared_translations(vec![DeclaredTranslation {
                key: 3, transform: tx, from: [300.0, 0.0], to: [0.0, 0.0], damage: page, transition: slide, started_ns: 0,
            }]);
            ui.set_declared_opacities(vec![DeclaredOpacity {
                key: 4, effect, from: 0.0, to: 1.0, damage: badge, transition: fade, started_ns: 0,
            }]);
            (scene, tx, effect, ui)
        };
        let translation = |scene: &SceneTransaction, tx| scene.transforms.get(tx).unwrap().translation;

        let (first, _, _, ui) = built_at(0);
        let mut comp = CompositorMotionState::new();
        comp.sync_from(&ui);
        let mut t = 0;
        while comp.is_active() {
            t += 16 * MS;
            comp.apply_and_step(t, &mut first.clone());
        }

        let (mid_built, tx, effect, ui) = built_at(100 * MS);
        assert!(translation(&mid_built, tx)[0] > 1.0 && mid_built.effects.effective_opacity(effect) < 1.0, "the UI bakes the slide and fade part way");
        comp.sync_from(&ui);
        assert!(!comp.is_active() && comp.shapes_frames(), "nothing moves, yet every frame of the late scene needs the motions' ends");
        let mut presented = mid_built.clone();
        let step = comp.apply_and_step(t + 16 * MS, &mut presented);
        presented.effects.resolve();
        assert_eq!(translation(&presented, tx), [0.0, 0.0], "the late scene shows where the slide ended");
        assert_eq!(presented.effects.effective_opacity(effect), 1.0, "the late scene shows where the fade ended");
        assert!(!step.any_active && step.dirty_rects.contains(&page) && step.dirty_rects.contains(&badge),
            "the late scene repaints the page and the badge once: {:?}", step.dirty_rects);

        let mut redrawn = mid_built.clone();
        let step = comp.apply_and_step(t + 400 * MS, &mut redrawn);
        redrawn.effects.resolve();
        assert_eq!(translation(&redrawn, tx), [0.0, 0.0], "a later frame of the same scene keeps the slide's end");
        assert_eq!(redrawn.effects.effective_opacity(effect), 1.0, "a later frame of the same scene keeps the fade's end");
        assert!(step.dirty_rects.is_empty() && !step.any_active);

        comp.sync_from(&CompositorMotionState::new());
        assert!(!comp.shapes_frames(), "a scene built at rest declares nothing for frames to apply");
    }

    #[test]
    fn a_redraw_after_motions_end_leaves_the_next_same_key_motions_their_own_start() {
        let page = Rect::new(0.0, 0.0, 300.0, 200.0);
        let slide = Transition::new(AnimProp::Translation, Curve::Smoothstep, std::time::Duration::from_millis(200));
        let fade = Transition::new(AnimProp::Opacity, Curve::Smoothstep, std::time::Duration::from_millis(200));
        let (mut base, slid) = scale_scene(page, 1.0);
        let pressed = base.transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        base.transforms.resolve();
        let effect = base.effects.push(Some(EffectId::ROOT), 0.0);
        base.effects.resolve();
        let declare = |entering: bool, started_ns: u64| {
            let [from, to] = if entering { [0.0, 1.0] } else { [1.0, 0.0] };
            let mut ui = CompositorMotionState::new();
            ui.set_declared_translations(vec![DeclaredTranslation {
                key: 3, transform: slid, from: [300.0 * (1.0 - from), 0.0], to: [300.0 * (1.0 - to), 0.0], damage: page, transition: slide, started_ns,
            }]);
            ui.set_declared_scales(vec![DeclaredScale {
                key: 4, transform: pressed, pivot: [150.0, 100.0], target: if entering { 0.97 } else { 1.0 }, spring: Curve::critical_spring(80.0), started_ns,
            }]);
            ui.set_declared_opacities(vec![DeclaredOpacity {
                key: 5, effect, from, to, damage: page, transition: fade, started_ns,
            }]);
            ui
        };
        let shown_at_470_ms = |redraw_at_ns: Option<u64>| {
            let mut comp = CompositorMotionState::new();
            comp.sync_from(&declare(true, 0));
            let mut t = 0;
            while comp.is_active() {
                t += 16 * MS;
                comp.apply_and_step(t, &mut base.clone());
            }
            assert!(t < 250 * MS, "the first slide, press and fade end by {t} ns");
            if let Some(at) = redraw_at_ns {
                comp.apply_and_step(at, &mut base.clone());
            }
            comp.sync_from(&declare(false, 250 * MS));
            let mut shown = base.clone();
            comp.apply_and_step(470 * MS, &mut shown);
            shown.effects.resolve();
            (shown.transforms.get(slid).unwrap().translation, shown.transforms.get(pressed).unwrap().scale, shown.effects.effective_opacity(effect))
        };

        let quiet = shown_at_470_ms(None);
        assert_eq!(shown_at_470_ms(Some(460 * MS)), quiet, "a texture redraw while nothing moves does not delay the next slide, press or fade");
        assert_eq!((quiet.0, quiet.2), ([300.0, 0.0], 0.0), "the slide and fade that started at 250 ms have ended by 470 ms");
    }

    #[test]
    fn declared_scale_springs_smoothly_without_overshoot_idles_at_rest_and_retargets_continuously() {
        let rect = Rect::new(100.0, 100.0, 120.0, 120.0);
        let pivot = [160.0, 160.0];
        let press = Curve::critical_spring(56.0);
        let release = Curve::critical_spring(38.0);
        let (mut scene, tx) = scale_scene(rect, 0.97);

        let mut ui = CompositorMotionState::new();
        ui.set_declared_scales(vec![DeclaredScale {
            key: 7, transform: tx, pivot, target: 0.97, spring: press, started_ns: 0,
        }]);
        let mut comp = CompositorMotionState::new();
        comp.sync_from(&ui);
        assert!(comp.is_active());

        let mut samples = Vec::new();
        let mut t = 0u64;
        for _ in 0..40 {
            t += 8_333_333;
            let out = comp.apply_and_step(t, &mut scene);
            let s = scene.transforms.world_scale(tx)[0];
            samples.push(s);
            assert!((0.97 - 1e-5..=1.0 + 1e-5).contains(&s), "no bounce past 0.97: {s}");
            if !out.any_active { break; }
            assert_eq!(out.dirty_rects.len(), 2, "one previous and one new dirty rect per step");
        }
        assert!(!comp.is_active(), "must idle once pressed target settles");
        assert!(samples.windows(2).all(|w| w[1] <= w[0] + 1e-5), "monotone press-in: {samples:?}");
        assert_eq!(scene.transforms.world_scale(tx), [0.97, 0.97]);
        let settled_center = scene.transforms.transform_rect(tx, rect);
        assert!(((settled_center.x + settled_center.width * 0.5) - pivot[0]).abs() < 1e-3);
        assert!(((settled_center.y + settled_center.height * 0.5) - pivot[1]).abs() < 1e-3);

        comp.sync_from(&ui);
        assert!(!comp.is_active(), "resubmitting held press must not restart animation");

        let mid_release_ns = 30 * MS;
        let mut comp_mid = CompositorMotionState::new();
        let (mut scene_mid, tx_mid) = scale_scene(rect, 0.97);
        ui.set_declared_scales(vec![DeclaredScale {
            key: 7, transform: tx_mid, pivot, target: 0.97, spring: press, started_ns: 0,
        }]);
        comp_mid.sync_from(&ui);
        comp_mid.apply_and_step(mid_release_ns, &mut scene_mid);
        let at_release = comp_mid.live_scale(7).unwrap();
        assert!(at_release > 0.975 && at_release < 0.995, "{at_release}");

        let (mut scene_ret, tx_ret) = scale_scene(rect, 1.0);
        ui.set_declared_scales(vec![DeclaredScale {
            key: 7, transform: tx_ret, pivot, target: 1.0, spring: release, started_ns: mid_release_ns,
        }]);
        comp_mid.sync_from(&ui);
        assert!(comp_mid.is_active());
        comp_mid.apply_and_step(mid_release_ns, &mut scene_ret);
        assert!((scene_ret.transforms.world_scale(tx_ret)[0] - at_release).abs() < 1e-5, "release must continue from current scale");

        let mut rt = mid_release_ns;
        let mut ret_samples = Vec::new();
        for _ in 0..60 {
            rt += 8_333_333;
            let out = comp_mid.apply_and_step(rt, &mut scene_ret);
            let s = scene_ret.transforms.world_scale(tx_ret)[0];
            ret_samples.push(s);
            assert!(s <= 1.0 + 1e-5, "no overshoot past 1.0: {s}");
            if !out.any_active { break; }
        }
        assert!(!comp_mid.is_active(), "return must settle");
        assert_eq!(scene_ret.transforms.world_scale(tx_ret), [1.0, 1.0]);

        ui.set_declared_scales(Vec::new());
        comp_mid.sync_from(&ui);
        assert_eq!(comp_mid.live_scale(7), None);

        ui.set_declared_scales(vec![DeclaredScale {
            key: 7, transform: tx_ret, pivot, target: 1.0, spring: release, started_ns: rt,
        }]);
        comp_mid.sync_from(&ui);
        assert!(!comp_mid.is_active(), "stale returning declaration after drop must not animate");
    }

    #[test]
    fn unrelated_ui_rebuilds_during_press_and_return_preserve_exact_compositor_scale() {
        let rect = Rect::new(40.0, 60.0, 160.0, 160.0);
        let press = Curve::critical_spring(56.0);
        let release = Curve::critical_spring(38.0);
        let mut comp = CompositorMotionState::new();
        let mut ui = CompositorMotionState::new();

        let build_scene_with_extra_prefix = |extra_nodes: usize, shifted_y: f32, target: f32| {
            let mut scene = SceneTransaction::empty(ctk_scene::Size::new(400.0, 400.0), 1.0);
            for _ in 0..extra_nodes {
                scene.transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
            }
            let r = rect.translate(0.0, shifted_y);
            let pivot = [r.x + r.width * 0.5, r.y + r.height * 0.5];
            let tr = [pivot[0] * (1.0 - target), pivot[1] * (1.0 - target)];
            let tx = scene.transforms.push(Some(TransformId::ROOT), tr, [target, target]);
            let list = std::sync::Arc::make_mut(&mut scene.display_list);
            list.push(ctk_scene::DrawCmd::QuadSdf {
                rect: r,
                radii: ctk_scene::Radii::ZERO,
                shape: ctk_scene::ShapeKind::Squircle,
                fill: [1.0; 4],
                border_color: [0.0; 4],
                border_width: 0.0,
                transform: tx,
                clip: None,
                effect: ctk_scene::EffectId::ROOT,
            });
            scene.transforms.resolve();
            (scene, tx, pivot)
        };

        let (mut scene, tx, pivot) = build_scene_with_extra_prefix(0, 0.0, 0.97);
        ui.set_declared_scales(vec![DeclaredScale {
            key: 42, transform: tx, pivot, target: 0.97, spring: press, started_ns: 0,
        }]);
        comp.sync_from(&ui);

        for (step, extra, dy) in [(12 * MS, 2, 0.0), (32 * MS, 5, 18.0), (64 * MS, 1, 18.0)] {
            comp.apply_and_step(step, &mut scene);
            let before = comp.live_scale(42).unwrap();
            let (mut rebuilt, next_tx, next_pivot) = build_scene_with_extra_prefix(extra, dy, 0.97);
            ui.set_declared_scales(vec![DeclaredScale {
                key: 42, transform: next_tx, pivot: next_pivot, target: 0.97, spring: press, started_ns: 0,
            }]);
            comp.sync_from(&ui);
            let out = comp.apply_and_step(step, &mut rebuilt);
            let after = rebuilt.transforms.world_scale(next_tx)[0];
            assert_eq!(after.to_bits(), before.to_bits(), "press-in rebuild at {step} ns must not move scale");
            assert!(!out.dirty_rects.is_empty());
            scene = rebuilt;
        }

        let release_ns = 75 * MS;
        let (mut ret_scene, ret_tx, ret_pivot) = build_scene_with_extra_prefix(0, 18.0, 1.0);
        ui.set_declared_scales(vec![DeclaredScale {
            key: 42, transform: ret_tx, pivot: ret_pivot, target: 1.0, spring: release, started_ns: release_ns,
        }]);
        comp.sync_from(&ui);

        for (offset, extra, dy) in [(16 * MS, 3, 18.0), (48 * MS, 7, 36.0), (96 * MS, 2, 36.0)] {
            let at = release_ns + offset;
            comp.apply_and_step(at, &mut ret_scene);
            let before = comp.live_scale(42).unwrap();
            let (mut rebuilt, next_tx, next_pivot) = build_scene_with_extra_prefix(extra, dy, 1.0);
            ui.set_declared_scales(vec![DeclaredScale {
                key: 42, transform: next_tx, pivot: next_pivot, target: 1.0, spring: release, started_ns: release_ns,
            }]);
            comp.sync_from(&ui);
            let out = comp.apply_and_step(at, &mut rebuilt);
            let after = rebuilt.transforms.world_scale(next_tx)[0];
            assert_eq!(after.to_bits(), before.to_bits(), "return rebuild at +{offset} ns must not move scale");
            assert!(!out.dirty_rects.is_empty());
            ret_scene = rebuilt;
        }
    }

    fn scroll_edge_run(start: f32, drag: &[(f32, u64)], frame_ns: u64, reduced: bool) -> (Vec<f32>, Vec<f32>, u64, f32) {
        scroll_edge_end(start, drag, frame_ns, reduced, crate::PointerPhase::Up)
    }

    fn scroll_edge_end(start: f32, drag: &[(f32, u64)], frame_ns: u64, reduced: bool, end: crate::PointerPhase) -> (Vec<f32>, Vec<f32>, u64, f32) {
        use crate::{PointerEvent, PointerPhase, dispatch::Effect};
        let mut scene = SceneTransaction::empty(ctk_scene::Size::new(200.0, 400.0), 1.0);
        let tx = scene.transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let sid = scene.scrolls.push(ctk_scene::ScrollNode {
            offset: ctk_scene::SyncedScrollOffset::default(), content_size: ctk_scene::Size::new(200.0, 1400.0),
            viewport_size: ctk_scene::Size::new(200.0, 400.0), transform: tx,
        });
        let (max, ms) = (1000.0, 1_000_000u64);
        let binding = crate::ScrollBinding {
            built_offset_y: start, scroll_id: sid, transform_id: tx,
            viewport_rect: Rect::new(0.0, 0.0, 200.0, 400.0), max_scroll_y: max,
            axis: contact_gestures::Axis::Vertical,
        };
        let mut harness = crate::tests::ScrollChainHarness::new(ScrollAreaKey(9), binding, start);
        let touch = |phase, y: f32, at: u64| PointerEvent::from_source(crate::PointerSource::Touch { id: 1 }, phase, [100.0, y], [200.0, 400.0], at).with_device_ns(at);
        let mut shown = Vec::new();
        let _ = harness.route(touch(PointerPhase::Down, drag[0].0, drag[0].1 * ms));
        for &(y, at) in &drag[1..] {
            let _ = harness.route(touch(PointerPhase::Move, y, at * ms));
            shown.push(harness.scroll().shown_offset_y());
        }
        let release = drag.last().unwrap().1 * ms;
        let (up, _) = harness.route(touch(end, drag.last().unwrap().0, release));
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
        let mut scene = SceneTransaction::empty(ctk_scene::Size::new(200.0, 400.0), 1.0);
        let tx = scene.transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let sid = scene.scrolls.push(ctk_scene::ScrollNode { offset: ctk_scene::SyncedScrollOffset::default(),
            content_size: ctk_scene::Size::new(200.0, 1400.0), viewport_size: ctk_scene::Size::new(200.0, 400.0), transform: tx });
        let binding = crate::ScrollBinding {
            built_offset_y: 500.0, scroll_id: sid, transform_id: tx,
            viewport_rect: Rect::new(0.0, 0.0, 200.0, 400.0), max_scroll_y: 1000.0,
            axis: contact_gestures::Axis::Vertical,
        };
        let mut harness = crate::tests::ScrollChainHarness::new(ScrollAreaKey(9), binding, 500.0);
        let touch = |phase, y: f32, at: u64| crate::PointerEvent::from_source(crate::PointerSource::Touch { id: 1 }, phase, [100.0, y], [200.0, 400.0], at);
        let _ = harness.route(touch(crate::PointerPhase::Down, 300.0, 0));
        let _ = harness.route(touch(crate::PointerPhase::Move, 200.0, 8_000_000));
        let (cancel, _) = harness.cancel_now(16_000_000);
        assert!(cancel.effects_vec().is_empty() && harness.scroll().offset_y() == 600.0, "{:?}", cancel.effects_vec());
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

    #[test]
    fn a_coast_or_rebound_follows_a_resized_range_from_where_it_shows_and_rests_inside_it() {
        let edge = crate::settle::Zone::Resist { max_travel: 400.0, stiffness: crate::settle::RUBBER_BAND };
        for (from, speed, resize_ms, max) in [(500.0, 1000.0, 96, 550.0), (500.0, 1000.0, 96, 2000.0), (900.0, 3000.0, 64, 1100.0), (900.0, 3000.0, 64, 990.0)] {
            let case = format!("from {from} at {speed} pt/s, resized to {max} after {resize_ms} ms");
            let mut scene = SceneTransaction::empty(ctk_scene::Size::new(200.0, 400.0), 1.0);
            let transform = scene.transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
            let scroll_id = scene.scrolls.push(ctk_scene::ScrollNode {
                offset: ctk_scene::SyncedScrollOffset::default(), content_size: ctk_scene::Size::new(200.0, 1400.0),
                viewport_size: ctk_scene::Size::new(200.0, 400.0), transform,
            });
            let mut settle = crate::DragSettle::at(from);
            settle.settle_from(&crate::component::scroll_settle_spec(1000.0, edge), from, speed, 0, false);
            let mut comp = CompositorMotionState::new();
            comp.start_scroll_fling(ScrollFlingAnim { key: ScrollAreaKey(9), scroll_id, transform, offset_y: from, velocity_y: speed, max_scroll_y: 1000.0, edge, settle, settled_max: 1000.0 });
            let (mut now, mut path) = (0, vec![from]);
            while comp.is_active() && now < 5_000 * MS {
                now += 8 * MS;
                if now == resize_ms * MS { comp.rebind_scroll_fling(ScrollAreaKey(9), scroll_id, transform, max); }
                path.extend(comp.apply_and_step(now, &mut scene).scroll_updates.iter().map(|(_, y)| *y));
            }
            assert!(!comp.is_active() && path.windows(2).all(|pair| (pair[1] - pair[0]).abs() < speed * 0.008 + 1.0), "{case}: no jump: {path:?}");
            assert!((0.0..=max).contains(path.last().unwrap()), "{case}: it rests inside the new range: {path:?}");
        }
    }

    use crate::GlideSource::{App, Platform};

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
            scroll.on_binding(binding, crate::LayoutPhase::Stable);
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
                self.scroll.shown_offset_y()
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
        for gesture in [crate::ScrollGesture::Held, crate::ScrollGesture::Stream(App), crate::ScrollGesture::Stream(Platform)] {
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
            let effects = rig.send(crate::ScrollGesture::Lift(App), 0.0, 732);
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
        for (speed, peak, back) in [(1000.0, 9.1234, 0.4506), (2500.0, 22.8085, 0.5381), (5000.0, 45.617, 0.6026)] {
            let delta = speed / 125.0;
            let mut rig = TouchpadRig::at(1000.0 - 10.0 * delta);
            rig.stream(crate::ScrollGesture::Momentum, &[delta; 10], 0, 8);
            assert_eq!(rig.scroll.offset_y(), 1000.0);
            let effects = rig.send(crate::ScrollGesture::Momentum, delta, 80);
            let (fling, path) = rig.glide(&effects, 80 * MS, frame);
            assert!(matches!(fling.edge, crate::settle::Zone::Elastic { .. }), "{speed}: {:?}", fling.edge);
            let top = path.iter().copied().fold(f32::MIN, f32::max) - 1000.0;
            assert!((top - peak).abs() < 0.01 * peak, "{speed} px/s, bounded at 8000, peaks 0.31 v / (12.5 e) = {peak} past the end, not {top}");
            let after = path.iter().position(|y| *y - 1000.0 == top).unwrap();
            let within = path[after..].iter().position(|y| *y - 1000.0 <= 0.5).unwrap() + after + 1;
            let since_impact = (80 * MS + within as u64 * frame - 72 * MS) as f32 * 1e-9;
            assert!((back..back + frame as f32 * 1e-9 + 1e-3).contains(&since_impact), "{speed}: back within half a pixel {back} s after the impact, not {since_impact} s");
            assert!(path[after..].iter().all(|y| *y >= 1000.0 - 0.25) && *path.last().unwrap() == 1000.0, "{speed}: no bounce back past the end: {path:?}");
        }
    }

    #[test]
    fn platform_momentum_crossing_the_end_rebounds_from_it_at_its_own_speed_and_never_coasts_back() {
        let mut rig = TouchpadRig::at(954.0);
        assert_eq!(rig.stream(crate::ScrollGesture::Momentum, &[24.0, 16.0, 4.0], 0, 10), [978.0, 994.0, 998.0]);
        let effects = rig.send(crate::ScrollGesture::Momentum, 3.0, 30);
        let (fling, path) = rig.glide(&effects, 30 * MS, 8_333_333);
        assert!(fling.velocity_y > 0.0 && path.iter().all(|y| *y >= 998.0) && path.iter().any(|y| *y > 1000.0) && *path.last().unwrap() == 1000.0,
            "the stream hits the end at its own speed and rebounds: {fling:?} {path:?}");
        assert!(rig.send(crate::ScrollGesture::Momentum, 2.0, 40).iter().all(|e| !matches!(e, Effect::StartFling(_))), "the rest of the stream is spent");
    }

    #[test]
    fn momentum_past_a_stretched_end_or_in_one_tick_rebounds_only_outward() {
        let mut stretched = TouchpadRig::at(990.0);
        stretched.send(crate::ScrollGesture::Held, 30.0, 0);
        stretched.send(crate::ScrollGesture::Held, 10.0, 10);
        let effects = stretched.send(crate::ScrollGesture::Momentum, -10.0, 20);
        let (_, path) = stretched.glide(&effects, 20 * MS, 8_333_333);
        assert!(path.iter().all(|y| *y >= 1000.0 - 0.25) && *path.last().unwrap() == 1000.0, "an inward tail does not pull a stretched list inside: {path:?}");

        let mut merged = TouchpadRig::at(976.0);
        assert_eq!(merged.stream(crate::ScrollGesture::Momentum, &[8.0, 8.0], 0, 8), [984.0, 992.0]);
        merged.send(crate::ScrollGesture::Momentum, 8.0, 24);
        let effects = merged.send(crate::ScrollGesture::Momentum, 8.0, 24);
        let (_, path) = merged.glide(&effects, 24 * MS, 8_333_333);
        let top = path.iter().copied().fold(f32::MIN, f32::max) - 1000.0;
        assert!(top > 1.0 && *path.last().unwrap() == 1000.0, "deltas sharing a time still carry their speed into the rebound: {top} {path:?}");
    }

    #[test]
    fn a_touchpad_stream_that_slows_to_rest_before_the_lift_never_glides_backwards() {
        for (name, path, duration) in crate::tests::SLOWING_TO_REST {
            for every_ms in [8, 16] {
                let mut rig = TouchpadRig::at(200.0);
                let at: Vec<f32> = (0..=duration as u64 / every_ms).map(|i| path((i * every_ms) as f32)).collect();
                let deltas: Vec<f32> = at.windows(2).map(|pair| pair[1] - pair[0]).collect();
                rig.stream(crate::ScrollGesture::Held, &deltas, every_ms, every_ms);
                let effects = rig.send(crate::ScrollGesture::Lift(App), 0.0, deltas.len() as u64 * every_ms + 4);
                let glide = effects.iter().find_map(|e| match e { Effect::StartFling(f) => Some(f.velocity_y), _ => None });
                assert!(glide.is_none_or(|v| v > 0.0), "{name} every {every_ms} ms: fingers that moved one way glide that way or not at all, not {glide:?}");
            }
        }
    }

    #[test]
    fn a_touchpad_stream_that_ends_without_platform_momentum_glides_on_and_decays_to_rest() {
        for (lift, frame) in [(true, 16_666_667), (false, 16_666_667), (true, 8_333_333), (false, 8_333_333)] {
            let mut rig = TouchpadRig::at(200.0);
            let gesture = if lift { crate::ScrollGesture::Held } else { crate::ScrollGesture::Stream(App) };
            let shown = rig.stream(gesture, &[3.0, 7.0, 10.0, 12.0, 12.5, 13.0, 12.5, 12.0, 11.5, 11.0], 0, 8);
            assert_eq!(*shown.last().unwrap(), 200.0 + 104.5, "the fingers move the grid one to one, easing off a little before they lift");
            let (lifted_ns, effects) = if lift {
                assert_eq!(rig.scroll.scroll_release_due(), None, "resting fingers that will report their lift never time out");
                (80 * MS, rig.send(crate::ScrollGesture::Lift(App), 0.0, 80))
            } else {
                let released = rig.release_after_gap();
                assert!(rig.send(crate::ScrollGesture::Lift(App), 0.0, 200).is_empty(), "a late lift leaves the glide alone");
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
        let fingers = [4.0, 9.0, 12.0, 12.0];
        let momentum: Vec<f32> = (1..=40).map(|i| 12.0 * 0.92_f32.powi(i)).collect();
        let deltas: Vec<f32> = fingers.iter().copied().chain(momentum.iter().copied()).collect();
        let sent: f32 = deltas.iter().sum();
        for source in [App, Platform] {
            let mut rig = TouchpadRig::at(200.0);
            let shown = rig.stream(crate::ScrollGesture::Stream(source), &deltas, 0, 16);
            assert!((shown.last().unwrap() - (200.0 + sent)).abs() < 1e-3, "every momentum event moves the grid by exactly its delta");
            let (_, effects) = rig.release_after_gap();
            assert!(!starts_glide(&effects), "the platform's own glide is not extended: {effects:?}");
            assert!((rig.scroll.offset_y() - (200.0 + sent)).abs() < 1e-3, "the grid stays where the platform left it");
        }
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
        use crate::ScrollGesture::{End, Held, Momentum, Stream};
        let (epsilon, _) = AnimProp::Translation.settle_tolerance();
        for (hz, ratio, coalesced, momentum) in [
            (62.5, 0.92, false, Stream(App)), (62.5, 0.92, false, Stream(Platform)), (125.0, 0.95, false, Stream(App)), (125.0, 0.95, false, Stream(Platform)),
            (60.0, 0.95, false, Stream(App)), (60.0, 0.95, false, Stream(Platform)), (120.0, 0.975, false, Stream(App)), (120.0, 0.975, false, Stream(Platform)), (60.0, 0.95, true, Stream(App)), (60.0, 0.95, true, Stream(Platform)), (120.0, 0.975, true, Stream(App)), (120.0, 0.975, true, Stream(Platform)),
            (60.0, 0.94, false, Momentum), (120.0, 0.975, false, Momentum),
        ] {
            let case = format!("{hz} Hz, each delta {ratio} of the last, coalesced pairs {coalesced}, {momentum:?}");
            let (fingers, glide) = flick(hz, ratio, coalesced);
            let lift = 1000.0 - 0.8 * 3000.0 / hz * ratio / (1.0 - ratio);
            let mut rig = TouchpadRig::at(lift - fingers.iter().map(|finger| finger.0).sum::<f32>());
            for (delta, at) in &fingers { rig.send(if momentum == Momentum { Held } else { momentum }, *delta, *at); }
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
                (tail_end_ms + 16, rig.send(End, 0.0, tail_end_ms + 16))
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
            (Stream(App), 120.0, steady(120.0), "steady at 120 Hz"), (Stream(Platform), 60.0, steady(60.0), "steady at 60 Hz"), (Stream(App), 120.0, jittery, "jittery"),
            (Stream(App), 120.0, eased, "easing off less than momentum decays, then steady"), (Held, 120.0, decayed.clone(), "held and slowing"),
        ] {
            let (rig, effects) = pull(gesture, hz, &deltas);
            let shown: Vec<f32> = effects.iter().flatten().filter_map(|e| match e { Effect::ScrollTo(_, y) => Some(*y), _ => None }).collect();
            assert!(effects.iter().all(|step| !starts_glide(step)) && shown.len() == effects.len() && shown.windows(2).all(|pair| pair[1] > pair[0]),
                "{case}: fingers past the end keep stretching it: {shown:?}");
            assert!(rig.scroll.shown_offset_y() > 1000.0);
        }
        let (mut rig, effects) = pull(Stream(App), 120.0, &decayed);
        let sprang = effects.iter().position(|step| starts_glide(step));
        assert!(sprang.is_some_and(|at| at < 20), "a stream that decays like momentum springs back: {sprang:?}");
        assert!(effects[sprang.unwrap() + 1..].iter().all(Vec::is_empty) && rig.send(Stream(App), 1.0, 340).is_empty(), "its tail is ignored");
        let rising: Vec<Vec<Effect>> = [10.0, 16.0, 22.0, 28.0].iter().zip((348..).step_by(8)).map(|(delta, at)| rig.send(Stream(App), *delta, at)).collect();
        assert!(rising.iter().flatten().any(|e| *e == Effect::CancelFling(ScrollAreaKey(9))), "speeding up again is new fingers, which take over: {rising:?}");
        let (mut rig, _) = pull(Stream(App), 120.0, &decayed);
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
    fn a_stretched_list_springs_back_without_a_glide_when_the_platform_brings_no_momentum() {
        use crate::ScrollGesture::{End, Held, Lift, Momentum, Stream};
        for (fingers, last) in [(Held, Some(Lift(Platform))), (Stream(Platform), None), (Held, Some(End))] {
            let mut rig = TouchpadRig::at(60.0);
            rig.stream(fingers, &[-12.0; 10], 0, 8);
            assert!(rig.scroll.shown_offset_y() < 0.0);
            let ended = last.map(|gesture| rig.send(gesture, 0.0, 80));
            let effects = if last == Some(End) { ended.unwrap() } else { rig.release_after_gap().1 };
            let (fling, path) = rig.glide(&effects, 160 * MS, 8_333_333);
            assert_eq!((fling.velocity_y, *path.last().unwrap()), (0.0, 0.0), "{fingers:?} then {last:?}: it springs back from rest");
        }
        let mut late = TouchpadRig::at(200.0);
        late.stream(Held, &[12.0; 10], 0, 8);
        late.send(Lift(Platform), 0.0, 80);
        late.release_after_gap();
        assert_eq!(late.stream(Momentum, &[12.0, 11.0], 160, 8), [332.0, 343.0], "momentum that comes late still moves the list");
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
            let mut harness = crate::tests::ScrollChainHarness::new(ScrollAreaKey(9), rig.binding, 200.0);
            for (i, &delta) in [6.0, 12.0, 14.0, 14.0, 15.0].iter().enumerate() {
                let at = (i as u64 * 8) * MS;
                let _ = harness.wheel(&crate::ScrollInput::new([100.0, 200.0], [0.0, delta], at).with_gesture(crate::ScrollGesture::Held, at));
            }
            let lift = harness.wheel(&crate::ScrollInput::new([100.0, 200.0], [0.0, 0.0], 40 * MS).with_gesture(crate::ScrollGesture::Lift(App), 40 * MS)).unwrap().effects_vec();
            let fling = lift.iter().find_map(|e| match e { Effect::StartFling(f) => Some(*f), _ => None }).expect("the lift glides");
            let mut comp = CompositorMotionState::new();
            comp.start_scroll_fling(fling);
            comp.apply_and_step(60 * MS, &mut rig.scene);
            let pointer = |source| crate::PointerEvent::from_source(source, crate::PointerPhase::Down, [100.0, 200.0], [200.0, 400.0], 70 * MS);
            let scrolls = [crate::ScrollHitOffset {
                scroll_id: rig.binding.scroll_id,
                viewport_rect: rig.binding.viewport_rect,
                delta_y: 0.0,
                offset_y: None,
                axis: rig.binding.axis,
                coasting: comp.is_scroll_coasting(ScrollAreaKey(9)),
            }];
            let effects = match interrupt {
                0 => harness.route_with_scrolls(pointer(touch), &scrolls).0.effects_vec(),
                1 => harness.route_with_scrolls(pointer(mouse), &scrolls).0.effects_vec(),
                2 => harness.wheel(&crate::ScrollInput::new([100.0, 200.0], [0.0, 120.0], 70 * MS).with_gesture(crate::ScrollGesture::Detent, 70 * MS)).unwrap().effects_vec(),
                _ => harness.wheel(&crate::ScrollInput::new([100.0, 200.0], [0.0, 2.0], 70 * MS).with_gesture(crate::ScrollGesture::Held, 70 * MS)).unwrap().effects_vec(),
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
            let effects = rig.send(crate::ScrollGesture::Lift(App), 0.0, 48);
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
        let effects = rig.send(crate::ScrollGesture::Lift(App), 0.0, 80);
        let (fling, path) = rig.glide(&effects, 80 * MS, 8_333_333);
        assert_eq!((fling.settle.target(), *path.last().unwrap()), (0.0, 0.0), "it springs back exactly to the top");
        assert!(path.iter().all(|y| *y <= 0.25), "the spring never passes the top: {path:?}");

        let mut rig = TouchpadRig::at(0.0);
        rig.stream(crate::ScrollGesture::Held, &[-20.0; 10], 0, 8);
        let effects = rig.send(crate::ScrollGesture::Lift(App), 0.0, 80);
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
        let held = rig.scroll.shown_offset_y();
        assert!(held < 0.0 && (held - spring_at).abs() < 1.0, "the fingers pick the grid up where the spring had it: {held} vs {spring_at}");
    }

    #[test]
    fn reduced_motion_clears_live_scales_and_scroll_fling_rebinds_cleanly() {
        let rect = Rect::new(20.0, 20.0, 100.0, 100.0);
        let (mut scene, tx) = scale_scene(rect, 0.97);
        let mut ui = CompositorMotionState::new();
        ui.set_declared_scales(vec![DeclaredScale {
            key: 9,
            transform: tx,
            pivot: [70.0, 70.0],
            target: 0.97,
            spring: Curve::critical_spring(56.0),
            started_ns: 0,
        }]);
        let mut comp = CompositorMotionState::new();
        comp.sync_from(&ui);
        assert!(comp.is_active());
        comp.apply_and_step(20 * MS, &mut scene);

        ui.set_reduced_motion(true);
        comp.sync_from(&ui);
        assert!(!comp.is_active());
        assert_eq!(comp.live_scale(9), None);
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

    #[test]
    fn shared_scroll_coast_matches_scroll_view_along_1d_and_diagonal_rays() {
        let deltas = [3.0, 7.0, 10.0, 12.0, 12.5, 13.0, 12.5, 12.0, 11.5, 11.0];
        for (lift, frame) in [(true, 16_666_667u64), (false, 16_666_667), (true, 8_333_333), (false, 8_333_333)] {
            let gesture = if lift { crate::ScrollGesture::Held } else { crate::ScrollGesture::Stream(App) };
            let mut rig = TouchpadRig::at(200.0);
            rig.stream(gesture, &deltas, 0, 8);
            let (lifted_ns, effects) = if lift { (80 * MS, rig.send(crate::ScrollGesture::Lift(App), 0.0, 80)) } else { rig.release_after_gap() };
            let (fling, _) = rig.glide(&effects, lifted_ns, frame);

            let mut swipe = crate::ScrollSwipe::default();
            for (i, &d) in deltas.iter().enumerate() {
                let (delta, at_ns) = ([d * 0.6, d * 0.8], i as u64 * 8 * MS);
                swipe.receive(&crate::ScrollPacket { delta, gesture, input_ns: at_ns, now_ns: at_ns });
                swipe.moved_by(delta);
            }
            if lift { swipe.receive(&crate::ScrollPacket { delta: [0.0; 2], gesture: crate::ScrollGesture::Lift(App), input_ns: lifted_ns, now_ns: lifted_ns }); }
            assert_eq!((swipe.has_lifted(), swipe.release_due_ns()), (lift, Some((if lift { 80 } else { 72 }) * MS + crate::SCROLL_GESTURE_GAP_NS)));
            let handoff = swipe.release([0.0; 2], lifted_ns).unwrap();
            let mut coast = crate::ScrollCoast::start(handoff.velocity, handoff.start_ns, lifted_ns).expect("diagonal coast");
            let mut total = [0.0f32; 2];
            for k in 0..=120 {
                let at = lifted_ns + k * frame;
                let (step, moving) = coast.step(at);
                total[0] += step[0];
                total[1] += step[1];
                let list_dist = fling.settle.sample(at) - 304.5;
                let diag_dist = total[0].hypot(total[1]);
                assert!((diag_dist - list_dist).abs() < 1e-2, "lift={lift} frame={frame} k={k}: {diag_dist} vs {list_dist}");
                if !moving { break; }
            }
            assert!((total[0] / total[1] - 0.75).abs() < 1e-4);
        }

        let mut thousand = crate::ScrollCoast::start([600.0, 800.0], 0, 0).expect("1000 px/s coast");
        assert!((thousand.target_distance() - 194.3).abs() < 0.2, "target={}", thousand.target_distance());
        let (_, moving_before) = thousand.step(550 * MS);
        assert!(moving_before);
        let (_, moving_after) = thousand.step(560 * MS);
        assert!(!moving_after);

        let mut resting = crate::ScrollSwipe::default();
        for (at, delta, gesture) in (0..6).map(|i| (i * 8, 12.0, crate::ScrollGesture::Held)).chain([(120, 0.0, crate::ScrollGesture::Lift(App))]) {
            resting.receive(&crate::ScrollPacket { delta: [0.0, delta], gesture, input_ns: at * MS, now_ns: at * MS });
            if delta != 0.0 { resting.moved_by([0.0, delta]); }
        }
        let handoff = resting.release([0.0; 2], 120 * MS).unwrap();
        assert!(crate::ScrollCoast::start(handoff.velocity, handoff.start_ns, 120 * MS).is_none());
    }
}
