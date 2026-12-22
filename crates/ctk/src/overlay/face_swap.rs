use std::collections::HashMap;
use std::hash::Hash;
use std::mem::Discriminant;
use std::ops::Range;

use ctk_scene::{ClipId, DrawCmd, EffectId, Rect, TransformId, f32_key};

use crate::paint::PaintCtx;
use crate::style::PopupMotion;
use crate::{StableTransformPool, SurfaceFrame};

pub trait SwapFace {
    fn rect(&self) -> Rect;
    fn same_source(&self, other: &Self) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceFrame { pub surface: f32, pub content: f32, pub scale: f32 }

impl FaceFrame {
    const SETTLED: Self = Self { surface: 1.0, content: 1.0, scale: 1.0 };
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Swap { start_ns: u64, now_ns: u64, motion: PopupMotion }

impl Swap {
    fn elapsed_ns(self) -> u64 { self.now_ns.saturating_sub(self.start_ns) }
    fn open_ns(self) -> u64 { self.motion.open.as_nanos() as u64 }
    fn fading_in(self) -> bool { self.elapsed_ns() < self.open_ns() }

    fn finished(self, shared_surface: bool) -> bool {
        self.elapsed_ns() >= self.open_ns() + if shared_surface { 0 } else { self.motion.close.as_nanos() as u64 }
    }

    fn incoming(self) -> f32 { self.motion.curve.sample(self.elapsed_ns() as f32 / self.open_ns().max(1) as f32) }

    fn outgoing_surface(self) -> f32 {
        let fading = self.elapsed_ns().saturating_sub(self.open_ns());
        1.0 - self.motion.curve.sample(fading as f32 / self.motion.close.as_nanos().max(1) as f32)
    }
}

pub struct FaceSwap<F> {
    shown: Option<F>,
    outgoing: Option<F>,
    swap: Option<Swap>,
    changes: u64,
}

impl<F> Default for FaceSwap<F> {
    fn default() -> Self { Self { shown: None, outgoing: None, swap: None, changes: 0 } }
}

impl<F: SwapFace> FaceSwap<F> {
    pub fn sync(&mut self, live: Option<F>, hold: impl FnOnce(&F) -> bool, motion: PopupMotion, reduced: bool, now_ns: u64) {
        if let Some(swap) = self.swap.as_mut() { swap.now_ns = swap.now_ns.max(now_ns); }
        let previous = std::mem::replace(&mut self.shown, live);
        match (&self.shown, previous) {
            (Some(next), Some(previous)) if !next.same_source(&previous) => {
                self.changes += 1;
                if reduced {
                    (self.outgoing, self.swap) = (None, None);
                } else if !self.swap.is_some_and(Swap::fading_in) {
                    (self.outgoing, self.swap) = (Some(previous), Some(Swap { start_ns: now_ns, now_ns, motion }));
                }
            }
            (Some(_), Some(_)) => {}
            (Some(_), None) => (self.outgoing, self.swap) = (None, None),
            (None, previous) => {
                let held = previous.or_else(|| self.outgoing.take().filter(|_| self.swap.is_none()));
                (self.outgoing, self.swap) = (held.filter(|face| hold(face)), None);
            }
        }
        if self.swap.is_some_and(|swap| swap.finished(self.shares_surface())) { (self.outgoing, self.swap) = (None, None); }
    }

    pub fn shown(&self) -> Option<&F> { self.shown.as_ref() }
    pub fn held(&self) -> Option<&F> { self.outgoing.as_ref().filter(|_| self.swap.is_none()) }
    pub fn is_animating(&self) -> bool { self.swap.is_some() }

    fn shares_surface(&self) -> bool {
        self.outgoing.as_ref().zip(self.shown.as_ref()).is_some_and(|(from, to)| from.rect() == to.rect())
    }

    fn faces(&self) -> impl Iterator<Item = (&F, FaceFrame, bool)> {
        let outgoing = self.outgoing.as_ref().map(|face| {
            let frame = self.swap.map_or(FaceFrame::SETTLED, |swap| FaceFrame { surface: swap.outgoing_surface(), content: 1.0 - swap.incoming(), scale: 1.0 });
            (face, frame, true)
        });
        let incoming = self.shown.as_ref().map(|face| {
            let frame = self.swap.map_or(FaceFrame::SETTLED, |swap| {
                let opacity = swap.incoming();
                let from = if self.shares_surface() { 1.0 } else { swap.motion.scale };
                FaceFrame { surface: opacity, content: opacity, scale: from + (1.0 - from) * opacity }
            });
            (face, frame, false)
        });
        outgoing.into_iter().chain(incoming)
    }

    pub fn bounds(&self) -> Option<Rect> {
        self.faces().map(|(face, _, _)| face.rect()).filter(|rect| !rect.is_empty()).reduce(|a, b| a.union(b))
    }

    pub fn revision(&self) -> (u64, [Option<FaceFrame>; 2]) {
        let mut frames = [None; 2];
        for (_, frame, outgoing) in self.faces().filter(|_| self.swap.is_some()) { frames[usize::from(!outgoing)] = Some(frame); }
        (self.changes, frames)
    }
}

impl<T, O> PaintCtx<'_, T, O> {
    pub fn paint_face_swap<F: SwapFace, K: Eq + Hash + Clone>(
        &mut self, faces: &FaceSwap<F>, (pool, key): (&StableTransformPool<K>, K), block: Option<T>,
        mut surface: impl FnMut(&mut Self, &F), mut content: impl FnMut(&mut Self, &F),
    ) {
        let mut layers = [None, None];
        for (face, frame, outgoing) in faces.faces() {
            let rect = face.rect();
            if rect.is_empty() { continue; }
            let transform = if frame.scale == 1.0 { self.transform } else {
                let pivot = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                let (translation, scale) = SurfaceFrame { scale: frame.scale, ..SurfaceFrame::SETTLED }.transform(pivot);
                self.alloc_transform(pool, key.clone(), translation, scale)
            };
            layers[usize::from(!outgoing)] = Some((face, frame, outgoing, transform));
        }
        let paint = |ctx: &mut Self, (face, _, outgoing, transform): (&F, FaceFrame, bool, TransformId), opacity: f32, painter: &mut dyn FnMut(&mut Self, &F)| {
            let effect = if opacity >= 1.0 { ctx.effect } else { ctx.alloc_effect(opacity) };
            let start = ctx.out.list.commands.len();
            ctx.with_transform(transform, |ctx| ctx.with_interactive(!outgoing, |ctx| {
                ctx.with_accessibility(!outgoing, |ctx| ctx.with_effect(effect, |ctx| painter(ctx, face)))
            }));
            (start..ctx.out.list.commands.len(), effect)
        };
        match faces.shown().filter(|_| faces.shares_surface()) {
            Some(face) => surface(self, face),
            None => for &layer in layers.iter().flatten() { paint(self, layer, layer.1.surface, &mut surface); },
        }
        if let (Some(target), Some((face, ..))) = (block, layers[0]) { self.block_content(face.rect(), target); }
        let [outgoing, incoming] = layers.map(|layer| {
            layer.filter(|(_, frame, outgoing, _)| !outgoing || frame.content > 0.0).map(|layer| paint(self, layer, layer.1.content, &mut content))
        });
        if let (Some(outgoing), Some(incoming)) = (outgoing, incoming) { self.draw_shared_commands_once(outgoing, incoming); }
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
            if let Some(found) = bucket.iter().position(|&old| commands[old] == commands[index]) { shared.push((bucket.remove(found), index)); }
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

    #[derive(Debug, PartialEq)]
    struct Face(&'static str, Rect);

    impl SwapFace for Face {
        fn rect(&self) -> Rect { self.1 }
        fn same_source(&self, other: &Self) -> bool { self.0 == other.0 }
    }

    fn motion() -> PopupMotion { crate::MotionTokens::DEFAULT.popup() }
    fn open() -> u64 { motion().open.as_nanos() as u64 }
    fn close() -> u64 { motion().close.as_nanos() as u64 }
    fn eased(progress: f32) -> f32 { motion().curve.sample(progress) }
    fn wide(name: &'static str) -> Face { Face(name, Rect::new(10.0, 20.0, 400.0, 36.0)) }
    fn narrow(name: &'static str) -> Face { Face(name, Rect::new(100.0, 20.0, 220.0, 36.0)) }

    fn swap(faces: &mut FaceSwap<Face>, face: Face, at: u64) { faces.sync(Some(face), |_| false, motion(), false, at); }

    fn frames(faces: &FaceSwap<Face>) -> Vec<(&'static str, FaceFrame, bool)> {
        faces.faces().map(|(face, frame, outgoing)| (face.0, frame, outgoing)).collect()
    }

    fn frame(surface: f32, content: f32, scale: f32) -> FaceFrame { FaceFrame { surface, content, scale } }

    #[test]
    fn one_surface_is_fully_opaque_and_the_contents_sum_to_one_on_every_frame_of_a_swap() {
        for next in [wide, narrow] {
            let mut faces = FaceSwap::default();
            swap(&mut faces, wide("a"), 0);
            for t in 0..=300 {
                swap(&mut faces, next("b"), t * MS);
                let frames = frames(&faces);
                let surface = frames.iter().map(|f| f.1.surface).fold(0.0f32, f32::max);
                let content: f32 = frames.iter().map(|f| f.1.content).sum();
                assert!(surface == 1.0 && (content - 1.0).abs() < 1e-6, "at {t} ms: {frames:?}");
            }
            assert_eq!(frames(&faces), [("b", FaceFrame::SETTLED, false)]);
            assert!(!faces.is_animating());
        }
    }

    #[test]
    fn the_new_face_fades_in_over_open_and_a_wider_old_surface_then_fades_out_over_close() {
        let (m, mut faces) = (motion(), FaceSwap::default());
        swap(&mut faces, wide("a"), 0);
        swap(&mut faces, narrow("b"), 0);
        assert_eq!(frames(&faces), [("a", frame(1.0, 1.0, 1.0), true), ("b", frame(0.0, 0.0, m.scale), false)]);
        swap(&mut faces, narrow("b"), open() / 2);
        let half = eased(0.5);
        assert_eq!(frames(&faces), [("a", frame(1.0, 1.0 - half, 1.0), true), ("b", frame(half, half, m.scale + (1.0 - m.scale) * half), false)]);
        swap(&mut faces, narrow("b"), open());
        assert_eq!(frames(&faces), [("a", frame(1.0, 0.0, 1.0), true), ("b", FaceFrame::SETTLED, false)]);
        swap(&mut faces, narrow("b"), open() + close() / 2);
        assert_eq!(frames(&faces), [("a", frame(1.0 - half, 0.0, 1.0), true), ("b", FaceFrame::SETTLED, false)]);
        swap(&mut faces, narrow("b"), open() + close());
        assert_eq!(frames(&faces), [("b", FaceFrame::SETTLED, false)]);
        assert!(!faces.is_animating());
    }

    #[test]
    fn a_swap_on_one_shared_surface_never_scales_and_ends_once_the_new_face_is_in() {
        let mut faces = FaceSwap::default();
        swap(&mut faces, wide("a"), 0);
        swap(&mut faces, wide("b"), 0);
        for t in [0, 10, 40, 80, 149] {
            swap(&mut faces, wide("b"), t * MS);
            assert!(faces.shares_surface() && frames(&faces).iter().all(|f| f.1.scale == 1.0), "at {t} ms: {:?}", frames(&faces));
        }
        swap(&mut faces, wide("b"), open());
        assert_eq!(frames(&faces), [("b", FaceFrame::SETTLED, false)]);
        assert!(!faces.is_animating());
    }

    #[test]
    fn a_change_while_fading_in_keeps_the_opaque_surface_and_the_incoming_opacity() {
        let mut faces = FaceSwap::default();
        swap(&mut faces, wide("a"), 0);
        swap(&mut faces, narrow("b"), 0);
        swap(&mut faces, narrow("b"), 50 * MS);
        let incoming = frames(&faces)[1].1;
        swap(&mut faces, narrow("c"), 50 * MS);
        assert_eq!(frames(&faces), [("a", frame(1.0, 1.0 - incoming.content, 1.0), true), ("c", incoming, false)]);
    }

    #[test]
    fn a_change_while_the_old_surface_fades_out_makes_the_opaque_face_the_outgoing_one() {
        let mut faces = FaceSwap::default();
        swap(&mut faces, wide("a"), 0);
        swap(&mut faces, narrow("b"), 0);
        swap(&mut faces, narrow("b"), open() + 30 * MS);
        assert!(frames(&faces)[0].1.surface < 1.0);
        swap(&mut faces, wide("c"), open() + 30 * MS);
        assert_eq!(frames(&faces), [("b", FaceFrame::SETTLED, true), ("c", frame(0.0, 0.0, motion().scale), false)]);
    }

    #[test]
    fn reduced_motion_swaps_at_once() {
        let mut faces = FaceSwap::default();
        swap(&mut faces, wide("a"), 0);
        swap(&mut faces, narrow("b"), 0);
        faces.sync(Some(wide("c")), |_| false, motion(), true, 10 * MS);
        assert_eq!(frames(&faces), [("c", FaceFrame::SETTLED, false)]);
        assert!(!faces.is_animating());
    }

    #[test]
    fn a_vanished_face_is_held_inert_while_the_caller_holds_it_without_a_new_revision() {
        let mut faces = FaceSwap::default();
        swap(&mut faces, wide("a"), 0);
        let shown = faces.revision();
        faces.sync(None, |face| face.0 == "a", motion(), false, MS);
        assert_eq!(faces.held(), Some(&wide("a")));
        assert_eq!(faces.revision(), shown);
        assert_eq!(frames(&faces), [("a", FaceFrame::SETTLED, true)]);
        faces.sync(None, |_| false, motion(), false, 2 * MS);
        assert_eq!(frames(&faces), []);
    }

    fn painted(faces: &FaceSwap<Face>) -> Vec<(Rect, f32)> {
        let pool = StableTransformPool::default();
        let mut builder: SubtreeBuilder<u32, u32> =
            SubtreeBuilder::new([600.0, 200.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let item = |x: f32| Rect::new(x, 30.0, 10.0, 10.0);
        PaintCtx::from_builder(&mut builder).paint_face_swap(faces, (&pool, 0u8), Some(7),
            |ctx, face| { ctx.declare(face.1).fill(Color::rgba(0.9, 0.9, 0.9, 1.0)).finish(); },
            |ctx, face| {
                ctx.declare(item(200.0)).fill(Color::rgba(0.2, 0.2, 0.2, 0.3)).finish();
                ctx.declare(item(if face.0 == "a" { 220.0 } else { 240.0 })).fill(Color::rgba(0.2, 0.2, 0.2, 0.3)).finish();
                if face.0 == "a" { ctx.declare(item(260.0)).fill(Color::rgba(0.8, 0.2, 0.2, 1.0)).finish(); }
                ctx.declare(item(260.0)).fill(Color::rgba(0.2, 0.2, 0.8, 1.0)).finish();
            });
        let opacity = |mut effect: EffectId| {
            let mut opacity = 1.0;
            while let Some(index) = effect.local_index() { (effect, opacity) = (builder.effects[index].0, opacity * builder.effects[index].1); }
            opacity
        };
        builder.list.commands.iter().map(|cmd: &DrawCmd| (cmd.world_bounds(&TransformTree::new()), opacity(cmd.effect()))).collect()
    }

    #[test]
    fn surfaces_paint_beneath_both_contents_and_what_both_faces_draw_alike_draws_once_at_full_opacity() {
        let mut faces = FaceSwap::default();
        swap(&mut faces, wide("a"), 0);
        swap(&mut faces, wide("b"), 0);
        swap(&mut faces, wide("b"), 50 * MS);
        let into = eased(50.0 * MS as f32 / open() as f32);
        let item = |x: f32| Rect::new(x, 30.0, 10.0, 10.0);
        assert_eq!(painted(&faces), [
            (wide("b").1, 1.0), (item(200.0), 0.0), (item(220.0), 1.0 - into), (item(260.0), 1.0 - into), (item(260.0), 0.0),
            (item(200.0), 1.0), (item(240.0), into), (item(260.0), 1.0),
        ]);

        let mut resized = FaceSwap::default();
        swap(&mut resized, wide("a"), 0);
        swap(&mut resized, narrow("b"), 0);
        swap(&mut resized, narrow("b"), open() + close() / 2);
        let out = 1.0 - eased(0.5);
        assert_eq!(painted(&resized), [(wide("a").1, out), (narrow("b").1, 1.0), (item(200.0), 1.0), (item(240.0), 1.0), (item(260.0), 1.0)]);
    }
}
