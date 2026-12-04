use std::collections::HashMap;
use ctk::{
    AnimProp, AnimTarget, CompositorMotionState, Effect, Interaction, LocalHit, OptimisticDrag,
    PointerEvent, PointerPhase, Update, hash_key,
};
use ctk_scene::{GlassMode, TransformId};
use layer_ui::{BubbleAction, BubbleGrab, BubblePlacement, CommandId, ContactPhase, UiAction, UiSnapshot};
use layer_ui_kit::{components::bubble::{BubbleHitOut, paint_bubble}, metrics::bubble};
use crate::{
    glass::GlassSurfaceId, hit::ComponentKey, host::{CapyCtx, DirectGestureBinding, HostState},
    panels::AppIntent, property_nodes::PropertyTarget, retained::{CHROME_DEP_BUBBLES, CapyPaintCtx},
};

pub const BRUSH_STAMP_TEXTURE_BASE: u64 = 0x5000_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BubblePart {
    Face { id: u32, transform_id: TransformId },
    HistoryHalf { id: u32, index: usize },
    Ring { id: u32, ring_index: usize },
    Bead { id: u32, bead_index: usize },
}
impl BubblePart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::Face { id, .. } => hash_key((1u8, *id)),
            Self::HistoryHalf { id, index } => hash_key((2u8, *id, *index)),
            Self::Ring { id, ring_index } => hash_key((3u8, *id, *ring_index)),
            Self::Bead { id, bead_index } => hash_key((4u8, *id, *bead_index)),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct BubbleDragKind { id: u32, start: [f32; 2] }
fn shift(c: [f32; 2], d: [f32; 2]) -> [f32; 2] { [c[0] + d[0], c[1] + d[1]] }
fn drag_intent(id: u32, phase: ContactPhase, ev: &PointerEvent) -> AppIntent {
    AppIntent::Ui(UiAction::Bubble { action: BubbleAction::Drag {
        grab: BubbleGrab::Bubble { id }, phase, position: ev.pos, viewport: ev.viewport,
    } })
}
fn placement(snap: &UiSnapshot, id: u32) -> Option<&BubblePlacement> {
    snap.bubble_placements.iter().find(|p| p.id == id)
}

#[derive(Clone, Debug, Default)]
pub struct BubblesController {
    stamp_textures: HashMap<u32, u64>, stamp_gens: HashMap<u32, u64>,
    drag: Option<OptimisticDrag<BubbleDragKind>>,
}
impl BubblesController {
    pub fn new() -> Self { Self::default() }
    pub fn has_active_interaction(&self) -> bool { self.drag.is_some() }
    pub fn is_dragging(&self, id: u32) -> bool {
        self.drag.as_ref().is_some_and(|d| d.kind.id == id && !d.is_released())
    }
    pub fn reconcile(&mut self, acked_action_seq: u64) -> Option<TransformId> {
        OptimisticDrag::reconcile(&mut self.drag, acked_action_seq).1
    }
    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        self.drag.as_ref().and_then(|d| d.direct_gesture(d.kind.start))
    }
    pub(crate) fn sync_drag_transform(&mut self, id: u32, tx: TransformId) {
        if let Some(d) = self.drag.as_mut().filter(|d| d.kind.id == id) { d.transform_id = Some(tx); }
    }
    pub fn set_stamp_texture(&mut self, bubble_id: u32, texture_id: Option<u64>) -> bool {
        let changed = match texture_id {
            Some(tid) => self.stamp_textures.insert(bubble_id, tid) != Some(tid),
            None => self.stamp_textures.remove(&bubble_id).is_some(),
        };
        if changed { let e = self.stamp_gens.entry(bubble_id).or_insert(0); *e = e.wrapping_add(1); }
        changed
    }
    pub(crate) fn center_for(
        &self, id: u32, snap: &UiSnapshot, motion: &CompositorMotionState, tx: Option<TransformId>,
    ) -> [f32; 2] {
        if let Some(d) = self.drag.filter(|d| d.kind.id == id) { return shift(d.kind.start, d.delta()); }
        let sp = tx.and_then(|t| motion.animation(AnimTarget::Transform(t), AnimProp::Translation));
        if let Some(s) = sp { return s.value; }
        placement(snap, id).map_or(bubble::FALLBACK_CENTER, |p| p.center)
    }
    pub(crate) fn handle_pointer_in(
        state: &mut HostState, event: &PointerEvent, hit: Option<LocalHit>,
    ) -> Update<AppIntent> {
        use {BubbleAction as A, BubblePart as P, ContactPhase as C};
        let (pos, act) = (event.pos, |action| Update::intent(AppIntent::Ui(UiAction::Bubble { action })));
        match event.phase {
            PointerPhase::Down => match hit.and_then(|h| state.parts.bubble(h)) {
                Some(P::Face { id, transform_id }) => {
                    let start = state.snapshot.as_deref()
                        .and_then(|s| placement(s, id)).map_or(pos, |p| p.center);
                    let tx = state.property_nodes
                        .transform(&PropertyTarget::Bubble(id)).or(Some(transform_id));
                    state.glass.mark_moving(GlassSurfaceId::Bubble(id));
                    state.generations.bump_glass();
                    state.bubbles.drag = Some(OptimisticDrag::start(BubbleDragKind { id, start }, tx, pos));
                    Update::intent(drag_intent(id, C::Down, event)).with_capture()
                }
                Some(P::HistoryHalf { index, .. }) => Update::intent(AppIntent::Ui(UiAction::Invoke {
                    command: layer_ui::HISTORY_COMMANDS.get(index).copied().unwrap_or(CommandId::Undo),
                })),
                Some(P::Ring { id, .. }) => act(A::Ring { id, phase: C::Down, position: pos }),
                Some(P::Bead { id, .. }) => act(A::Beads { id, phase: C::Down, position: pos }),
                None => Update::ignored(),
            },
            PointerPhase::Move | PointerPhase::Up => {
                let Some(d) = state.bubbles.drag.as_mut().filter(|d| !d.is_released()) else {
                    return Update::ignored();
                };
                if event.phase == PointerPhase::Move {
                    let next = shift(d.kind.start, d.move_to(pos));
                    let mut upd = Update::intent(drag_intent(d.kind.id, C::Move, event));
                    if let Some(tx) = d.transform_id {
                        upd.push_effect(Effect::OverrideTransform(tx, next));
                    }
                    upd
                } else {
                    let tx = d.release(pos, state.shell.next_action_seq());
                    state.generations.bump_glass();
                    Update::intent(drag_intent(d.kind.id, C::Up, event))
                        .with_release().with_clear_override_opt(tx)
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                state.generations.bump_glass();
                state.bubbles.cancel_interaction(event)
            }
        }
    }
    pub fn cancel_interaction(&mut self, event: &PointerEvent) -> Update<AppIntent> {
        let Some(d) = self.drag.take() else { return Update::ignored() };
        Update::intent(drag_intent(d.kind.id, ContactPhase::Cancel, event))
            .with_release().with_clear_override_opt(d.transform_id)
    }
}

fn bubble_glass_state(id: u32, snap: &UiSnapshot, state: &HostState) -> (bool, GlassMode, bool) {
    let lifted = placement(snap, id).is_some_and(|p| p.lifted || p.homing);
    let (mode, include) = state.glass.surface_state(GlassSurfaceId::Bubble(id), lifted);
    (lifted, mode, include)
}
pub(crate) fn bubble_visible(id: u32, ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().snapshot.is_some_and(|s| s.bubbles.iter().any(|b| b.view.id == id))
}
pub(crate) fn bubble_translation(id: u32, ctx: &CapyCtx<'_>) -> [f32; 2] {
    let Some(snap) = ctx.frame().snapshot else { return [0.0, 0.0] };
    let s = ctx.state();
    s.bubbles.center_for(id, snap, &s.motion, s.property_nodes.transform(&PropertyTarget::Bubble(id)))
}
pub(crate) fn bubble_fingerprint(id: u32, ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    let Some(snap) = f.snapshot else { return 0 };
    let (lifted, mode, include) = bubble_glass_state(id, snap, s);
    s.generations.stamp_with(CHROME_DEP_BUBBLES, (
        s.bubbles.stamp_gens.get(&id).copied().unwrap_or(0), lifted, s.bubbles.is_dragging(id),
        std::mem::discriminant(&mode), include, f.scale.to_bits(), f.colors_fp,
    ))
}
pub(crate) fn build_bubble(id: u32, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let (f, s) = (ctx.frame(), ctx.state());
    let Some(snap) = f.snapshot else { return };
    let Some(bubble) = snap.bubbles.iter().find(|b| b.view.id == id) else { return };
    let (lifted, mode, include) = bubble_glass_state(id, snap, s);
    let tx = s.allocator.id_for(PropertyTarget::Bubble(id));
    let Some(mount) = out.mount_id(&ComponentKey::Bubble(id)) else { return };
    let face_part = BubblePart::Face { id, transform_id: tx };
    let face_state = if lifted || s.bubbles.is_dragging(id) { Interaction::PRESSED } else {
        let probe = LocalHit::probe(mount, face_part.part_key());
        out.interaction_for_owned(&ComponentKey::Bubble(id), &probe, None)
    };
    let (face_hit, hist, rings, beads) = {
        let (mut t, v) = (s.parts.take_bubble(mount), &bubble.view);
        let mut reg = |p: BubblePart| t.register_hit(mount, p.part_key(), p);
        let h = [0, 1].map(|index| reg(BubblePart::HistoryHalf { id, index }));
        let r: Vec<_> = (0..v.rings.len()).map(|i| reg(BubblePart::Ring { id, ring_index: i })).collect();
        let b: Vec<_> = (0..v.beads.len()).map(|i| reg(BubblePart::Bead { id, bead_index: i })).collect();
        let f_hit = reg(face_part);
        s.parts.put_bubble(mount, t);
        (f_hit, h, r, b)
    };
    out.set_root_transform(tx);
    let stamp = s.bubbles.stamp_textures.get(&id).copied();
    let res = out.with_transform(tx, |out| paint_bubble(
        out, &f.theme, bubble, stamp, lifted, mode, face_state,
        BubbleHitOut {
            face: face_hit, history_half: Box::new(move |i| hist[i]),
            ring: Box::new(move |i| rings[i]), bead: Box::new(move |i| beads[i]),
        },
    ));
    if include { out.push_still_backdrop(res.face_rect, res.face_radii); }
    out.set_base_rect(res.bounds, lifted);
}
