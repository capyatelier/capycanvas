use std::collections::HashMap;
use std::mem::Discriminant;
use std::ops::Range;

use ctk_scene::{ClipId, DrawCmd, EffectId, Radii, Rect, ShapeKind, TransformId, f32_key};

use crate::anim::{AnimProp, Curve, SpringParams};
use crate::paint::PaintCtx;
use crate::style::PopupMotion;

const RADIUS_SETTLE_TOLERANCE: f32 = 0.05;

pub trait MorphFace {
    fn rect(&self) -> Rect;
    fn radius(&self) -> f32;
    fn same_source(&self, other: &Self) -> bool;
    fn fades_presence(&self) -> bool { false }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct EdgeSpring {
    from: f32,
    target: f32,
    velocity: f32,
    start_ns: u64,
    settle_ns: u64,
    spring: Curve,
    epsilon: f32,
}

impl EdgeSpring {
    fn new(from: f32, target: f32, velocity: f32, params: SpringParams, start_ns: u64, epsilon: f32) -> Self {
        let spring = params.curve();
        let d0 = from - target;
        if d0.abs() <= epsilon {
            return Self { from: target, target, velocity: 0.0, start_ns, settle_ns: 0, spring, epsilon };
        }
        let omega = (params.stiffness / params.mass.max(1e-3)).max(1e-6).sqrt();
        let limit = -omega * d0;
        let velocity = if d0 > 0.0 { velocity.clamp(limit, 0.0) } else { velocity.clamp(0.0, limit) };
        let settle = spring.spring_settle_from(d0, velocity, epsilon).unwrap_or(0.0);
        let settle_ns = (settle.max(0.0) as f64 * 1e9).ceil() as u64;
        Self { from, target, velocity, start_ns, settle_ns, spring, epsilon }
    }

    fn is_active(self, now_ns: u64) -> bool {
        now_ns.saturating_sub(self.start_ns) < self.settle_ns
    }

    fn state(self, now_ns: u64) -> (f32, f32) {
        let elapsed = now_ns.saturating_sub(self.start_ns);
        if elapsed >= self.settle_ns {
            return (self.target, 0.0);
        }
        let Some((d, v)) = self.spring.spring_state(self.from - self.target, self.velocity, elapsed as f32 * 1e-9) else {
            return (self.target, 0.0);
        };
        let (lo, hi) = (self.from.min(self.target), self.from.max(self.target));
        ((self.target + d).clamp(lo, hi), v)
    }

    fn retarget(self, target: f32, params: SpringParams, now_ns: u64) -> Self {
        if (self.target - target).abs() <= 1e-4 {
            return self;
        }
        let (value, velocity) = self.state(now_ns);
        Self::new(value, target, velocity, params, now_ns, self.epsilon)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RectMorph {
    edges: [EdgeSpring; 4],
    radius: EdgeSpring,
    spring: SpringParams,
}

impl RectMorph {
    fn rect_edges(rect: Rect) -> [f32; 4] {
        [rect.x, rect.y, rect.max_x(), rect.max_y()]
    }

    pub fn new(from: (Rect, f32), to: (Rect, f32), spring: SpringParams, now_ns: u64) -> Option<Self> {
        let eps = AnimProp::Translation.settle_tolerance().0;
        let (fe, te) = (Self::rect_edges(from.0), Self::rect_edges(to.0));
        let edges = std::array::from_fn(|i| EdgeSpring::new(fe[i], te[i], 0.0, spring, now_ns, eps));
        let radius = EdgeSpring::new(from.1, to.1, 0.0, spring, now_ns, RADIUS_SETTLE_TOLERANCE);
        let morph = Self { edges, radius, spring };
        morph.is_active(now_ns).then_some(morph)
    }

    pub fn retarget(&mut self, to: (Rect, f32), now_ns: u64) -> bool {
        let te = Self::rect_edges(to.0);
        for (edge, target) in self.edges.iter_mut().zip(te) {
            *edge = edge.retarget(target, self.spring, now_ns);
        }
        self.radius = self.radius.retarget(to.1, self.spring, now_ns);
        self.is_active(now_ns)
    }

    pub fn is_active(&self, now_ns: u64) -> bool {
        self.edges.iter().any(|edge| edge.is_active(now_ns)) || self.radius.is_active(now_ns)
    }

    pub fn sample(&self, now_ns: u64) -> (Rect, f32) {
        let [l, t, r, b] = self.edges.map(|edge| edge.state(now_ns).0);
        let radius = self.radius.state(now_ns).0.max(0.0);
        (Rect::new(l, t, (r - l).max(0.0), (b - t).max(0.0)), radius)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct OpacityRamp {
    start_ns: u64,
    duration_ns: u64,
    curve: Curve,
    from: f32,
    to: f32,
}

impl OpacityRamp {
    fn new(start_ns: u64, duration_ns: u64, curve: Curve, from: f32, to: f32) -> Option<Self> {
        let (from, to) = (from.clamp(0.0, 1.0), to.clamp(0.0, 1.0));
        (duration_ns > 0 && (from - to).abs() > 1e-4).then_some(Self { start_ns, duration_ns, curve, from, to })
    }

    fn is_active(self, now_ns: u64) -> bool {
        now_ns.saturating_sub(self.start_ns) < self.duration_ns
    }

    fn value(self, now_ns: u64) -> f32 {
        let elapsed = now_ns.saturating_sub(self.start_ns);
        if elapsed >= self.duration_ns {
            return self.to;
        }
        let p = self.curve.sample(elapsed as f32 / self.duration_ns as f32);
        (self.from + (self.to - self.from) * p).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MorphSample {
    pub rect: Rect,
    pub radius: f32,
    pub surface_opacity: f32,
    pub outgoing_opacity: f32,
    pub incoming_opacity: f32,
    pub clip_contents: bool,
}

pub struct SurfaceMorph<F> {
    shown: Option<F>,
    outgoing: Option<F>,
    rect: Option<RectMorph>,
    crossfade: Option<OpacityRamp>,
    presence: Option<OpacityRamp>,
    now_ns: u64,
    changes: u64,
}

impl<F> Default for SurfaceMorph<F> {
    fn default() -> Self {
        Self { shown: None, outgoing: None, rect: None, crossfade: None, presence: None, now_ns: 0, changes: 0 }
    }
}

impl<F: MorphFace> SurfaceMorph<F> {
    fn geometry_of(face: &F) -> (Rect, f32) {
        (face.rect(), face.radius())
    }

    fn current_geometry(&self, now_ns: u64) -> Option<(Rect, f32)> {
        self.rect
            .map(|r| r.sample(now_ns))
            .or_else(|| self.shown.as_ref().map(Self::geometry_of))
            .or_else(|| self.outgoing.as_ref().map(Self::geometry_of))
    }

    fn retarget_rect(&mut self, from: (Rect, f32), to: (Rect, f32), spring: SpringParams, now_ns: u64) {
        if let Some(morph) = self.rect.as_mut() {
            if !morph.retarget(to, now_ns) {
                self.rect = None;
            }
        } else {
            self.rect = RectMorph::new(from, to, spring, now_ns);
        }
    }

    pub fn sync(&mut self, live: Option<F>, motion: PopupMotion, reduced: bool, now_ns: u64) {
        let now_ns = self.now_ns.max(now_ns);
        self.now_ns = now_ns;
        let open_ns = motion.open.as_nanos() as u64;
        let cur_geom = self.current_geometry(now_ns);
        let cur_incoming = self.crossfade.map_or(1.0, |ramp| ramp.value(now_ns));
        let cur_presence = self.presence.map_or(1.0, |ramp| ramp.value(now_ns));
        let previous = std::mem::replace(&mut self.shown, live);

        match (&self.shown, previous) {
            (Some(next), Some(prev)) if next.same_source(&prev) => {
                if reduced {
                    (self.outgoing, self.rect, self.crossfade, self.presence) = (None, None, None, None);
                } else if Self::geometry_of(next) != Self::geometry_of(&prev) {
                    (self.outgoing, self.rect, self.crossfade) = (None, None, None);
                }
            }
            (Some(next), Some(prev)) => {
                self.changes += 1;
                if reduced {
                    (self.outgoing, self.rect, self.crossfade, self.presence) = (None, None, None, None);
                } else {
                    let from = cur_geom.unwrap_or_else(|| Self::geometry_of(&prev));
                    let to = Self::geometry_of(next);
                    let reversed = self.crossfade.is_some()
                        && self.outgoing.as_ref().is_some_and(|out| next.same_source(out));
                    let crossfading = self.crossfade.is_some();
                    self.retarget_rect(from, to, motion.switch, now_ns);
                    if reversed || (crossfading && cur_incoming > 0.5) {
                        let start_in = (1.0 - cur_incoming).clamp(0.0, 1.0);
                        let dur = ((open_ns as f64) * f64::from(cur_incoming)).round().max(1.0) as u64;
                        self.outgoing = Some(prev);
                        self.crossfade = OpacityRamp::new(now_ns, dur, motion.curve, start_in, 1.0);
                    } else if !crossfading {
                        self.outgoing = Some(prev);
                        self.crossfade = OpacityRamp::new(now_ns, open_ns, motion.curve, 0.0, 1.0);
                    }
                    self.presence = (cur_presence < 1.0 - 1e-4)
                        .then(|| OpacityRamp::new(now_ns, open_ns, motion.curve, cur_presence, 1.0))
                        .flatten();
                }
            }
            (Some(next), None) => {
                self.changes += 1;
                if reduced {
                    (self.outgoing, self.rect, self.crossfade, self.presence) = (None, None, None, None);
                } else if let Some(out) = self.outgoing.take() {
                    let from = cur_geom.unwrap_or_else(|| Self::geometry_of(&out));
                    let to = Self::geometry_of(next);
                    let same = next.same_source(&out);
                    self.retarget_rect(from, to, motion.switch, now_ns);
                    if same {
                        self.crossfade = None;
                    } else {
                        self.outgoing = Some(out);
                        self.crossfade = OpacityRamp::new(now_ns, open_ns, motion.curve, 0.0, 1.0);
                    }
                    let dur = ((open_ns as f64) * f64::from(1.0 - cur_presence)).round().max(1.0) as u64;
                    self.presence = OpacityRamp::new(now_ns, dur, motion.curve, cur_presence, 1.0);
                } else {
                    (self.rect, self.crossfade) = (None, None);
                    self.presence = next
                        .fades_presence()
                        .then(|| OpacityRamp::new(now_ns, open_ns, motion.curve, 0.0, 1.0))
                        .flatten();
                }
            }
            (None, Some(prev)) => {
                self.changes += 1;
                if !reduced && prev.fades_presence() {
                    let start_op = cur_presence;
                    let dur = ((open_ns as f64) * f64::from(start_op)).round().max(1.0) as u64;
                    self.outgoing = Some(prev);
                    self.rect = None;
                    self.crossfade = None;
                    self.presence = OpacityRamp::new(now_ns, dur, motion.curve, start_op, 0.0);
                    if self.presence.is_none() {
                        self.outgoing = None;
                    }
                } else {
                    (self.outgoing, self.rect, self.crossfade, self.presence) = (None, None, None, None);
                }
            }
            (None, None) => {
                if reduced {
                    (self.outgoing, self.rect, self.crossfade, self.presence) = (None, None, None, None);
                }
            }
        }

        if self.rect.is_some_and(|morph| !morph.is_active(now_ns)) {
            self.rect = None;
        }
        if self.crossfade.is_some_and(|ramp| !ramp.is_active(now_ns)) {
            self.crossfade = None;
        }
        if let Some(presence) = self.presence
            && !presence.is_active(now_ns)
        {
            if presence.to <= 0.0 {
                self.outgoing = None;
            }
            self.presence = None;
        }
        if self.shown.is_some() && self.crossfade.is_none() {
            self.outgoing = None;
        }
    }

    pub fn shown(&self) -> Option<&F> { self.shown.as_ref() }
    pub fn outgoing(&self) -> Option<&F> { self.outgoing.as_ref() }
    pub fn is_visible(&self) -> bool { self.shown.is_some() || self.outgoing.is_some() }
    pub fn is_animating(&self) -> bool { self.rect.is_some() || self.crossfade.is_some() || self.presence.is_some() }

    pub fn sample(&self) -> Option<MorphSample> {
        let (rect, radius) = self.current_geometry(self.now_ns)?;
        let surface_opacity = self.presence.map_or(1.0, |ramp| ramp.value(self.now_ns));
        let (outgoing_opacity, incoming_opacity) = match (&self.shown, &self.outgoing, self.crossfade) {
            (Some(_), Some(_), Some(ramp)) => {
                let incoming = ramp.value(self.now_ns);
                ((1.0 - incoming).clamp(0.0, 1.0), incoming)
            }
            (Some(_), _, _) => (0.0, 1.0),
            (None, Some(_), _) => (1.0, 0.0),
            (None, None, _) => return None,
        };
        let clip_contents = self.rect.is_some()
            || self.shown.as_ref().zip(self.outgoing.as_ref()).is_some_and(|(a, b)| a.rect() != b.rect());
        Some(MorphSample { rect, radius, surface_opacity, outgoing_opacity, incoming_opacity, clip_contents })
    }

    pub fn bounds(&self) -> Option<Rect> {
        self.sample().map(|sample| sample.rect).filter(|rect| !rect.is_empty())
    }

    pub fn revision(&self) -> (u64, Option<[u32; 8]>) {
        let animating = self.is_animating().then(|| self.sample()).flatten().map(|s| [
            s.rect.x.to_bits(),
            s.rect.y.to_bits(),
            s.rect.width.to_bits(),
            s.rect.height.to_bits(),
            s.radius.to_bits(),
            s.surface_opacity.to_bits(),
            s.outgoing_opacity.to_bits(),
            s.incoming_opacity.to_bits(),
        ]);
        (self.changes, animating)
    }
}

impl<T, O> PaintCtx<'_, T, O> {
    pub fn paint_surface_morph<F: MorphFace>(
        &mut self,
        morph: &SurfaceMorph<F>,
        block: Option<T>,
        mut surface: impl FnMut(&mut Self, Rect, f32),
        mut content: impl FnMut(&mut Self, &F),
    ) {
        let Some(sample) = morph.sample() else { return };
        if sample.rect.is_empty() { return; }
        let block_rect = morph.shown().map_or(sample.rect, |live| {
            let target = live.rect();
            if target.is_empty() { sample.rect } else { sample.rect.union(target) }
        });
        let surface_effect = if sample.surface_opacity >= 1.0 {
            self.effect
        } else {
            self.alloc_effect(sample.surface_opacity)
        };
        self.with_effect(surface_effect, |ctx| {
            surface(ctx, sample.rect, sample.radius);
            if let Some(target) = block {
                ctx.block_content(block_rect, target);
            }
            let mut paint_contents = |ctx: &mut Self| {
                let mut paint_layer = |ctx: &mut Self, face: &F, interactive: bool, opacity: f32| {
                    let effect = if opacity >= 1.0 { ctx.effect } else { ctx.alloc_effect(opacity) };
                    let start = ctx.out.list.commands.len();
                    ctx.with_interactive(interactive, |ctx| {
                        ctx.with_accessibility(interactive, |ctx| {
                            ctx.with_effect(effect, |ctx| content(ctx, face))
                        })
                    });
                    (start..ctx.out.list.commands.len(), effect)
                };
                let outgoing = morph.outgoing()
                    .filter(|_| sample.outgoing_opacity > 0.0)
                    .map(|face| paint_layer(ctx, face, false, sample.outgoing_opacity));
                let incoming = morph.shown()
                    .map(|face| paint_layer(ctx, face, true, sample.incoming_opacity));
                if let (Some(outgoing), Some(incoming)) = (outgoing, incoming) {
                    ctx.draw_shared_commands_once(outgoing, incoming);
                }
            };
            if sample.clip_contents {
                let clip_id = ctx.push_shaped_clip(ctx.clip, sample.rect, Radii::uniform(sample.radius), ShapeKind::Squircle, ctx.transform);
                ctx.with_clip_id_raw(Some(clip_id), paint_contents);
            } else {
                paint_contents(ctx);
            }
        });
    }

    fn draw_shared_commands_once(&mut self, (outgoing, from): (Range<usize>, EffectId), (incoming, to): (Range<usize>, EffectId)) {
        let commands = &mut self.out.list.commands;
        let mut unmatched: HashMap<_, Vec<usize>> = HashMap::new();
        for index in outgoing.filter(|&index| commands[index].effect() == from) {
            unmatched.entry(match_key(&commands[index])).or_default().push(index);
        }
        let mut shared = Vec::new();
        for index in incoming {
            if commands[index].effect() != to { continue; }
            let Some(bucket) = unmatched.get_mut(&match_key(&commands[index])) else { continue };
            *commands[index].properties_mut().2 = from;
            if let Some(found) = bucket.iter().position(|&old| commands[old] == commands[index]) {
                shared.push((bucket.remove(found), index));
            }
            *commands[index].properties_mut().2 = to;
        }
        if shared.is_empty() { return; }
        let (hidden, base) = (self.alloc_effect(0.0), self.effect);
        for (old, new) in shared {
            *self.out.list.commands[old].properties_mut().2 = hidden;
            *self.out.list.commands[new].properties_mut().2 = base;
        }
    }
}

fn match_key(command: &DrawCmd) -> (Discriminant<DrawCmd>, TransformId, Option<ClipId>, [u32; 4]) {
    let bounds = command.local_bounds();
    (std::mem::discriminant(command), command.transform(), command.clip(), [bounds.x, bounds.y, bounds.width, bounds.height].map(f32_key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained::SubtreeBuilder;
    use ctk_scene::{Color, TransformTree};

    const MS: u64 = 1_000_000;

    #[derive(Clone, Debug, PartialEq)]
    struct Face(&'static str, Rect, f32, bool);

    impl MorphFace for Face {
        fn rect(&self) -> Rect { self.1 }
        fn radius(&self) -> f32 { self.2 }
        fn same_source(&self, other: &Self) -> bool { self.0 == other.0 }
        fn fades_presence(&self) -> bool { self.3 }
    }

    fn motion() -> PopupMotion { crate::MotionTokens::DEFAULT.popup() }
    fn open_ns() -> u64 { motion().open.as_nanos() as u64 }
    fn eased(progress: f32) -> f32 { motion().curve.sample(progress) }
    fn wide(name: &'static str) -> Face { Face(name, Rect::new(100.0, 20.0, 400.0, 36.0), 18.0, false) }
    fn narrow(name: &'static str) -> Face { Face(name, Rect::new(190.0, 20.0, 220.0, 36.0), 18.0, false) }
    fn tall(name: &'static str) -> Face { Face(name, Rect::new(100.0, 20.0, 400.0, 140.0), 12.0, false) }
    fn pill(name: &'static str) -> Face { Face(name, Rect::new(240.0, 20.0, 120.0, 36.0), 18.0, true) }

    fn step(morph: &mut SurfaceMorph<Face>, face: Option<Face>, at: u64) {
        morph.sync(face, motion(), false, at);
    }

    type PaintedCmd = (Rect, f32, Option<ClipId>);

    fn painted(morph: &SurfaceMorph<Face>) -> (Vec<PaintedCmd>, Vec<(Rect, bool)>) {
        let mut builder: SubtreeBuilder<u32, u32> =
            SubtreeBuilder::new([600.0, 200.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let item = |x: f32| Rect::new(x, 30.0, 10.0, 10.0);
        PaintCtx::from_builder(&mut builder).paint_surface_morph(
            morph,
            Some(7),
            |ctx, rect, radius| {
                ctx.declare(rect).radius(radius).fill(Color::rgba(0.9, 0.9, 0.9, 1.0)).finish();
            },
            |ctx, face| {
                ctx.declare(item(200.0)).fill(Color::rgba(0.2, 0.2, 0.2, 0.3)).finish();
                ctx.declare(item(if face.0 == "a" { 220.0 } else { 240.0 })).fill(Color::rgba(0.2, 0.2, 0.2, 0.3)).finish();
                ctx.hit(face.1, if face.0 == "a" { 1 } else { 2 });
            },
        );
        let opacity = |mut effect: EffectId| {
            let mut opacity = 1.0;
            while let Some(index) = effect.local_index() {
                (effect, opacity) = (builder.effects[index].0, opacity * builder.effects[index].1);
            }
            opacity
        };
        let cmds = builder.list.commands.iter()
            .map(|cmd| (cmd.world_bounds(&TransformTree::new()), opacity(cmd.effect()), cmd.clip()))
            .collect();
        let hits = builder.hits.drain_entries().into_iter()
            .map(|entry| (entry.rect, entry.targeting == crate::hit::HitTargeting::BlockContent))
            .collect();
        (cmds, hits)
    }

    #[test]
    fn rect_morph_follows_menu_switch_spring_without_overshoot_and_retargets_continuously() {
        let spring = motion().switch;
        let from = (Rect::new(100.0, 80.0, 400.0, 36.0), 18.0);
        let to = (Rect::new(280.0, 80.0, 220.0, 140.0), 12.0);
        let morph = RectMorph::new(from, to, spring, 0).expect("moving morph");
        let curve = spring.curve();
        let mut prev = from;
        for ms in (0..=260u64).step_by(4) {
            let (rect, rad) = morph.sample(ms * MS);
            assert!((rect.max_x() - 500.0).abs() < 1e-4, "pinned right edge stays fixed at {ms}ms: {rect:?}");
            assert!((rect.y - 80.0).abs() < 1e-4, "pinned top edge stays fixed at {ms}ms: {rect:?}");
            assert!(rect.x >= prev.0.x - 1e-4 && rect.x <= to.0.x + 1e-4, "left monotonic at {ms}ms");
            assert!(rect.height >= prev.0.height - 1e-4 && rect.height <= to.0.height + 1e-4, "height monotonic at {ms}ms");
            assert!(rad <= prev.1 + 1e-4 && rad >= to.1 - 1e-4, "radius monotonic at {ms}ms");
            if ms <= 150 {
                let (d_x, _) = curve.spring_state(from.0.x - to.0.x, 0.0, ms as f32 * 1e-3).unwrap();
                assert!((rect.x - (to.0.x + d_x)).abs() < 0.3, "matches menu_switch spring at {ms}ms");
            }
            prev = (rect, rad);
        }
        assert!(!morph.is_active(260 * MS));
        assert_eq!(morph.sample(260 * MS), to);

        let mut retargeted = RectMorph::new(from, to, spring, 0).unwrap();
        let mid_t = 40 * MS;
        let before = retargeted.sample(mid_t);
        let next = (Rect::new(150.0, 80.0, 350.0, 36.0), 18.0);
        assert!(retargeted.retarget(next, mid_t));
        assert_eq!(retargeted.sample(mid_t), before, "retarget has zero position jump");
        let mut prev_r = before.0;
        for ms in (44..=320u64).step_by(4) {
            let (rect, rad) = retargeted.sample(ms * MS);
            assert!(rect.x <= prev_r.x + 1e-4 && rect.x >= next.0.x - 1e-4, "retargeted left monotonic without overshoot at {ms}ms");
            assert!(rect.height <= prev_r.height + 1e-4 && rect.height >= next.0.height - 1e-4, "retargeted height monotonic at {ms}ms");
            assert!(rad >= before.1 - 1e-4 && rad <= next.1 + 1e-4);
            prev_r = rect;
        }
        assert!(!retargeted.is_active(320 * MS));
        assert_eq!(retargeted.sample(320 * MS), next);
    }

    #[test]
    fn one_surface_stays_opaque_morphs_rect_and_crossfades_contents_summing_to_one() {
        for next in [wide, narrow, tall] {
            let mut morph = SurfaceMorph::default();
            step(&mut morph, Some(wide("a")), 0);
            for t in (0..=260u64).step_by(5) {
                step(&mut morph, Some(next("b")), t * MS);
                let s = morph.sample().expect("visible surface");
                assert_eq!(s.surface_opacity, 1.0, "at {t}ms: glass stays fully opaque");
                assert!((s.outgoing_opacity + s.incoming_opacity - 1.0).abs() < 1e-6, "at {t}ms: content sum == 1");
                if t * MS < open_ns() {
                    let expected = eased(t as f32 * MS as f32 / open_ns() as f32);
                    assert!((s.incoming_opacity - expected).abs() < 1e-5, "at {t}ms");
                } else {
                    assert_eq!((s.outgoing_opacity, s.incoming_opacity), (0.0, 1.0), "at {t}ms");
                }
                let (cmds, hits) = painted(&morph);
                let surface_cmds: Vec<_> = cmds.iter().filter(|(_, _, clip)| clip.is_none()).collect();
                if s.clip_contents {
                    assert_eq!(surface_cmds.len(), 1, "at {t}ms: strictly one unclipped surface command");
                    assert_eq!(surface_cmds[0].0, s.rect);
                    assert_eq!(surface_cmds[0].1, 1.0);
                    assert!(cmds[1..].iter().all(|(_, _, clip)| clip.is_some()), "at {t}ms: contents clipped to morphing surface");
                }
                let block = hits.iter().find(|(_, is_block)| *is_block).expect("canvas blocker").0;
                assert_eq!(block, s.rect.union(next("b").1), "at {t}ms: blocker covers sample U shown");
            }
            assert!(!morph.is_animating());
            let (cmds, _) = painted(&morph);
            assert!(cmds.iter().all(|(_, _, clip)| clip.is_none()), "settled surface emits no morph clip");
            assert_eq!(cmds[0].0, next("b").1);
        }

        let mut same = SurfaceMorph::default();
        step(&mut same, Some(wide("a")), 0);
        step(&mut same, Some(wide("b")), 0);
        step(&mut same, Some(wide("b")), 50 * MS);
        let into = eased(50.0 * MS as f32 / open_ns() as f32);
        let (cmds, _) = painted(&same);
        let item = |x: f32| Rect::new(x, 30.0, 10.0, 10.0);
        assert_eq!(
            cmds.into_iter().map(|(r, o, _)| (r, o)).collect::<Vec<_>>(),
            [
                (wide("b").1, 1.0),
                (item(200.0), 0.0),
                (item(220.0), 1.0 - into),
                (item(200.0), 1.0),
                (item(240.0), into),
            ]
        );

        let mut grow = SurfaceMorph::default();
        step(&mut grow, Some(narrow("a")), 0);
        step(&mut grow, Some(wide("b")), 0);
        step(&mut grow, Some(wide("b")), 20 * MS);
        let grow_sample = grow.sample().unwrap();
        assert!(grow_sample.rect.width < wide("b").1.width - 1.0);
        let (_, grow_hits) = painted(&grow);
        let grow_block = grow_hits.iter().find(|(_, is_block)| *is_block).expect("growing blocker").0;
        assert_eq!(grow_block, wide("b").1, "growing surface blocks full destination rect");

        let mut shrink = SurfaceMorph::default();
        step(&mut shrink, Some(wide("a")), 0);
        step(&mut shrink, Some(narrow("b")), 0);
        step(&mut shrink, Some(narrow("b")), 20 * MS);
        let shrink_sample = shrink.sample().unwrap();
        assert!(shrink_sample.rect.width < wide("a").1.width - 1.0 && shrink_sample.rect.width > narrow("b").1.width + 1.0);
        let (_, shrink_hits) = painted(&shrink);
        let shrink_block = shrink_hits.iter().find(|(_, is_block)| *is_block).expect("shrinking blocker").0;
        assert_eq!(shrink_block, shrink_sample.rect, "shrinking surface blocks only current rect");
    }

    #[test]
    fn mid_morph_retargeting_and_reversal_avoid_jumps_in_rect_and_opacity() {
        let mut rev = SurfaceMorph::default();
        step(&mut rev, Some(wide("a")), 0);
        step(&mut rev, Some(narrow("b")), 0);
        step(&mut rev, Some(narrow("b")), 50 * MS);
        let mid = rev.sample().unwrap();
        step(&mut rev, Some(wide("a")), 50 * MS);
        let after_rev = rev.sample().unwrap();
        assert_eq!(after_rev.rect, mid.rect, "reversal keeps exact rect");
        assert!((after_rev.incoming_opacity - mid.outgoing_opacity).abs() < 1e-5, "a resumes from its current opacity");
        assert!((after_rev.outgoing_opacity - mid.incoming_opacity).abs() < 1e-5, "b fades out from its current opacity");
        step(&mut rev, Some(wide("a")), 350 * MS);
        assert!(!rev.is_animating() && rev.sample().unwrap().rect == wide("a").1);

        let mut third_early = SurfaceMorph::default();
        step(&mut third_early, Some(wide("a")), 0);
        step(&mut third_early, Some(narrow("b")), 0);
        step(&mut third_early, Some(narrow("b")), 20 * MS);
        let before_early = third_early.sample().unwrap();
        assert!(before_early.incoming_opacity <= 0.5);
        step(&mut third_early, Some(tall("c")), 20 * MS);
        let after_early = third_early.sample().unwrap();
        assert_eq!(after_early.rect, before_early.rect);
        assert_eq!(third_early.outgoing().map(|f| f.0), Some("a"));
        assert!((after_early.incoming_opacity - before_early.incoming_opacity).abs() < 1e-5);
        assert!((after_early.outgoing_opacity - before_early.outgoing_opacity).abs() < 1e-5);
        assert_eq!(after_early.surface_opacity, 1.0);
        step(&mut third_early, Some(tall("c")), 400 * MS);
        assert!(!third_early.is_animating() && third_early.sample().unwrap().rect == tall("c").1);

        let mut third_late = SurfaceMorph::default();
        step(&mut third_late, Some(wide("a")), 0);
        step(&mut third_late, Some(narrow("b")), 0);
        step(&mut third_late, Some(narrow("b")), 50 * MS);
        let before_late = third_late.sample().unwrap();
        let x = before_late.incoming_opacity;
        assert!(x > 0.5);
        step(&mut third_late, Some(tall("c")), 50 * MS);
        let after_late = third_late.sample().unwrap();
        assert_eq!(after_late.rect, before_late.rect);
        assert_eq!(third_late.outgoing().map(|f| f.0), Some("b"));
        assert!((after_late.outgoing_opacity - x).abs() < 1e-5);
        assert!((after_late.incoming_opacity - (1.0 - x)).abs() < 1e-5);
        assert_eq!(after_late.surface_opacity, 1.0);
        let dur = ((open_ns() as f64) * f64::from(x)).round() as u64;
        step(&mut third_late, Some(tall("c")), 50 * MS + dur / 2);
        let mid_late = third_late.sample().unwrap();
        assert_eq!(third_late.outgoing().map(|f| f.0), Some("b"));
        assert!(mid_late.outgoing_opacity > 0.0 && mid_late.outgoing_opacity < x);
        assert!((mid_late.outgoing_opacity + mid_late.incoming_opacity - 1.0).abs() < 1e-5);
        step(&mut third_late, Some(tall("c")), 50 * MS + dur);
        let fade_done = third_late.sample().unwrap();
        assert!(third_late.outgoing().is_none());
        assert_eq!((fade_done.outgoing_opacity, fade_done.incoming_opacity), (0.0, 1.0));
        step(&mut third_late, Some(tall("c")), 400 * MS);
        assert!(!third_late.is_animating() && third_late.sample().unwrap().rect == tall("c").1);
    }

    #[test]
    fn reduced_motion_swaps_in_one_frame_without_travel() {
        let mut morph = SurfaceMorph::default();
        step(&mut morph, Some(wide("a")), 0);
        step(&mut morph, Some(narrow("b")), 0);
        morph.sync(Some(tall("c")), motion(), true, 10 * MS);
        let s = morph.sample().unwrap();
        assert!(!morph.is_animating());
        assert_eq!((s.rect, s.radius, s.surface_opacity, s.outgoing_opacity, s.incoming_opacity), (tall("c").1, 12.0, 1.0, 0.0, 1.0));
    }

    #[test]
    fn presence_fade_handles_none_roundtrips_and_interruptions() {
        let mut morph = SurfaceMorph::default();
        step(&mut morph, Some(pill("name")), 0);
        assert_eq!(morph.sample().unwrap().surface_opacity, 0.0);
        step(&mut morph, Some(pill("name")), open_ns() / 2);
        let mid_in = morph.sample().unwrap().surface_opacity;
        assert!((mid_in - eased(0.5)).abs() < 1e-5);
        step(&mut morph, Some(pill("name")), open_ns());
        assert!(!morph.is_animating() && morph.sample().unwrap().surface_opacity == 1.0);

        step(&mut morph, None, 200 * MS);
        assert_eq!(morph.sample().unwrap().surface_opacity, 1.0);
        step(&mut morph, None, 200 * MS + open_ns() / 2);
        let mid_out = morph.sample().unwrap().surface_opacity;
        assert!((mid_out - (1.0 - eased(0.5))).abs() < 1e-5);

        step(&mut morph, Some(wide("settings")), 200 * MS + open_ns() / 2);
        let interrupted = morph.sample().unwrap();
        assert!((interrupted.surface_opacity - mid_out).abs() < 1e-5);
        assert_eq!(interrupted.rect, pill("name").1);
        assert_eq!(interrupted.incoming_opacity, 0.0);

        step(&mut morph, Some(wide("settings")), 500 * MS);
        assert!(!morph.is_animating());
        assert_eq!(morph.sample().unwrap().rect, wide("settings").1);
        assert_eq!(morph.sample().unwrap().surface_opacity, 1.0);
    }

    #[test]
    fn same_source_relocation_mid_morph_clears_stale_morph_instead_of_double_animating() {
        let mut morph = SurfaceMorph::default();
        step(&mut morph, Some(wide("a")), 0);
        step(&mut morph, Some(narrow("b")), 0);
        step(&mut morph, Some(narrow("b")), 20 * MS);
        assert!(morph.is_animating());
        let relocated = Face("b", Rect::new(400.0, 120.0, 220.0, 36.0), 18.0, false);
        step(&mut morph, Some(relocated.clone()), 20 * MS);
        assert!(!morph.is_animating());
        assert_eq!(morph.sample().unwrap().rect, relocated.1);
        assert_eq!(morph.sample().unwrap().incoming_opacity, 1.0);
        assert!(morph.outgoing().is_none());
    }
}
