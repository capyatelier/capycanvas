use std::collections::HashMap;
use std::time::Duration;

use accesskit::{NodeId, Role};
use ctk::a11y::{labeled_button, labeled_node};
use ctk::{
    AnimProp, AnimTarget, Animation, CompositorMotionState, DEFAULT_DRAG_SLOP, DoubleClickTracker,
    Effect, Interaction, LocalHit, OptimisticDrag, PointerEvent, PointerPhase, Transition, Update,
    hash_key,
};
use ctk_scene::{GlassMode, Rect, TransformId};
use layer_ui::{
    BubbleAction, BubbleAdjustment, BubbleGrab, BubbleHit, BubbleKind, BubblePlacement, ColorWheelGeometry, ContactPhase, UiAction, UiSnapshot,
};
use layer_ui_kit::{
    CAPY_METRICS,
    components::bubble::{
        BUBBLE_LIFTED_SCALE, BubbleHitPart, BubbleVisualState, paint_bubble,
    },
    metrics::bubble,
};
use crate::{
    a11y,
    glass::GlassSurfaceId,
    hit::ComponentKey,
    host::{CapyCtx, DirectGestureBinding, HostState},
    panels::AppIntent,
    property_nodes::PropertyTarget,
    retained::{CHROME_DEP_BUBBLES, CapyPaintCtx},
};

pub const BRUSH_STAMP_TEXTURE_BASE: u64 = 0x5000_0000;
const BUBBLE_NODE_BASE: u64 = 85_000;
const POLICY_BUBBLE_LIFT_DURATION_NS: u64 = 120_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BubblePart {
    Face { id: u32, transform_id: TransformId },
    HistoryHalf { id: u32, index: usize },
    Ring { id: u32, ring_index: usize },
    Bead { id: u32, bead_index: usize },
    Wheel { id: u32 },
    Intensity { id: u32 },
    Choose { id: u32, index: usize },
}
impl BubblePart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::Face { id, .. } => hash_key((1u8, *id)),
            Self::HistoryHalf { id, index } => hash_key((2u8, *id, *index)),
            Self::Ring { id, ring_index } => hash_key((3u8, *id, *ring_index)),
            Self::Bead { id, bead_index } => hash_key((4u8, *id, *bead_index)),
            Self::Wheel { id } => hash_key((5u8, *id)),
            Self::Intensity { id } => hash_key((6u8, *id)),
            Self::Choose { id, index } => hash_key((7u8, *id, *index)),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct BubbleDragKind { id: u32, start: [f32; 2] }

#[derive(Clone, Debug)]
enum BubbleContact {
    Pending {
        id: u32,
        start_center: [f32; 2],
        start_pos: [f32; 2],
        tx: Option<TransformId>,
        pressed_half: Option<usize>,
    },
    Moving(OptimisticDrag<BubbleDragKind>),
    Adjust {
        id: u32,
        center: [f32; 2],
        part: BubbleAdjustment,
    },
}

fn shift(c: [f32; 2], d: [f32; 2]) -> [f32; 2] { [c[0] + d[0], c[1] + d[1]] }
fn local_of(pos: [f32; 2], center: [f32; 2]) -> [f32; 2] { [pos[0] - center[0], pos[1] - center[1]] }
fn drag_intent(id: u32, phase: ContactPhase, position: [f32; 2], viewport: [f32; 2]) -> AppIntent {
    AppIntent::Ui(UiAction::Bubble {
        action: BubbleAction::Drag { grab: BubbleGrab::Bubble { id }, phase, position, viewport },
    })
}
fn placement(snap: &UiSnapshot, id: u32) -> Option<&BubblePlacement> {
    snap.bubble_placements.iter().find(|p| p.id == id)
}
fn lift_scale_tween(tx: TransformId, from: f32, to: f32, now_ns: u64) -> Animation {
    Animation::tween(
        AnimTarget::Transform(tx),
        Transition::new(
            AnimProp::Scale,
            CAPY_METRICS.motion.ease_out,
            Duration::from_nanos(POLICY_BUBBLE_LIFT_DURATION_NS),
        ),
        [from, from],
        [to, to],
        now_ns,
    )
}

#[derive(Clone, Debug, Default)]
pub struct BubblesController {
    stamp_textures: HashMap<u32, (u64, f32)>,
    stamp_gens: HashMap<u32, u64>,
    contact: Option<BubbleContact>,
    last_ring_click: DoubleClickTracker<(u32, usize)>,
    last_intensity_click: DoubleClickTracker<u32>,
}
impl BubblesController {
    pub fn new() -> Self { Self::default() }
    pub fn has_active_interaction(&self) -> bool { self.contact.is_some() }
    pub fn is_dragging(&self, id: u32) -> bool {
        matches!(
            self.contact,
            Some(BubbleContact::Moving(ref d)) if d.kind.id == id && !d.is_released()
        )
    }
    pub(crate) fn has_face_contact(&self, id: u32) -> bool {
        match self.contact.as_ref() {
            Some(BubbleContact::Pending { id: bid, .. }) => *bid == id,
            Some(BubbleContact::Moving(d)) => d.kind.id == id && !d.is_released(),
            _ => false,
        }
    }
    fn pressed_history_half(&self, id: u32) -> Option<usize> {
        match self.contact.as_ref() {
            Some(BubbleContact::Pending { id: bid, pressed_half, .. }) if *bid == id => *pressed_half,
            _ => None,
        }
    }
    pub fn reconcile(&mut self, acked_action_seq: u64) -> Option<TransformId> {
        let mut clear_contact = false;
        let cleared_tx = if let Some(BubbleContact::Moving(d)) = self.contact.as_mut() {
            let mut slot = Some(*d);
            let (_, tx) = OptimisticDrag::reconcile(&mut slot, acked_action_seq);
            match slot {
                Some(updated) => *d = updated,
                None => clear_contact = true,
            }
            tx
        } else {
            None
        };
        if clear_contact {
            self.contact = None;
        }
        cleared_tx
    }
    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        match self.contact.as_ref() {
            Some(BubbleContact::Moving(d)) => d.direct_gesture(d.kind.start),
            _ => None,
        }
    }
    pub(crate) fn sync_drag_transform(&mut self, id: u32, tx: TransformId) {
        match self.contact.as_mut() {
            Some(BubbleContact::Pending { id: bid, tx: slot, .. }) if *bid == id => *slot = Some(tx),
            Some(BubbleContact::Moving(d)) if d.kind.id == id => d.transform_id = Some(tx),
            _ => {}
        }
    }
    pub fn set_stamp_preview(&mut self, bubble_id: u32, preview: Option<(u64, f32)>) -> bool {
        let changed = match preview {
            Some(value) => self.stamp_textures.insert(bubble_id, value) != Some(value),
            None => self.stamp_textures.remove(&bubble_id).is_some(),
        };
        if changed { let e = self.stamp_gens.entry(bubble_id).or_insert(0); *e = e.wrapping_add(1); }
        changed
    }
    pub(crate) fn retain_stamp_previews(&mut self, snapshot: &UiSnapshot) {
        self.stamp_textures.retain(|id, _| snapshot.bubbles.iter().any(|b| b.view.id == *id && b.view.stamp.is_some()));
        self.stamp_gens.retain(|id, _| snapshot.bubbles.iter().any(|b| b.view.id == *id));
    }
    pub(crate) fn center_for(
        &self, id: u32, snap: &UiSnapshot, motion: &CompositorMotionState, tx: Option<TransformId>,
    ) -> [f32; 2] {
        if let Some(BubbleContact::Moving(d)) = self.contact.as_ref()
            && d.kind.id == id
        {
            return shift(d.kind.start, d.delta());
        }
        let sp = tx.and_then(|t| motion.animation(AnimTarget::Transform(t), AnimProp::Translation));
        if let Some(s) = sp { return s.value; }
        placement(snap, id).map_or(bubble::FALLBACK_CENTER, |p| p.center)
    }
    fn current_center(state: &HostState, id: u32, fallback: [f32; 2]) -> [f32; 2] {
        state.snapshot.as_deref().map_or(fallback, |snap| {
            let tx = state.property_nodes.transform(&PropertyTarget::Bubble(id));
            state.bubbles.center_for(id, snap, &state.motion, tx)
        })
    }
    pub(crate) fn handle_pointer_in(
        state: &mut HostState, event: &PointerEvent, hit: Option<LocalHit>,
    ) -> Update<AppIntent> {
        use {BubbleAction as A, BubblePart as P, ContactPhase as C};
        let (pos, act) = (event.pos, |action| Update::intent(AppIntent::Ui(UiAction::Bubble { action })));
        match event.phase {
            PointerPhase::Down => match hit.and_then(|h| state.parts.bubble(h)) {
                Some(part @ (P::Face { id, .. } | P::HistoryHalf { id, .. })) => {
                    let start_center = Self::current_center(state, id, pos);
                    let (fallback, pressed_half) = match part {
                        P::Face { transform_id, .. } => (Some(transform_id), None),
                        P::HistoryHalf { index, .. } => (None, Some(index)),
                        _ => unreachable!(),
                    };
                    let tx = state.property_nodes.transform(&PropertyTarget::Bubble(id)).or(fallback);
                    state.glass.mark_moving(GlassSurfaceId::Bubble(id));
                    state.generations.bump_glass();
                    state.bubbles.contact = Some(BubbleContact::Pending {
                        id, start_center, start_pos: pos, tx, pressed_half,
                    });
                    Update::consumed().with_capture()
                }
                Some(part @ (P::Ring { id, .. } | P::Bead { id, .. })) => {
                    let center = Self::current_center(state, id, pos);
                    let local = local_of(pos, center);
                    let part = match part {
                        P::Ring { ring_index, .. } => {
                            if state.bubbles.last_ring_click.record((id, ring_index), pos, event.now_ns) {
                                return act(A::ResetRing { id, position: local });
                            }
                            BubbleAdjustment::Ring
                        }
                        P::Bead { .. } => BubbleAdjustment::Beads,
                        _ => unreachable!(),
                    };
                    state.bubbles.contact = Some(BubbleContact::Adjust { id, center, part });
                    act(part.action(id, C::Down, local)).with_capture()
                }
                Some(p @ (P::Wheel { id } | P::Intensity { id } | P::Choose { id, .. })) => {
                    let center = Self::current_center(state, id, pos);
                    let local = local_of(pos, center);
                    let part = match p {
                        P::Wheel { .. } => {
                            let Some(snap) = state.snapshot.as_deref() else { return Update::ignored(); };
                            let Some((layout, colors)) = snap.bubbles.iter().find(|b| b.view.id == id).and_then(|b| b.view.color.zip(b.wheel.as_ref())) else { return Update::ignored(); };
                            let size = layout.wheel_size();
                            let wheel = ColorWheelGeometry::new(size).and_then(|g| g.hit_shape(local.map(|v| v + size * 0.5), colors.shape));
                            let Some(part) = BubbleAdjustment::for_hit(BubbleHit::Wheel, wheel) else { return Update::consumed(); };
                            part
                        }
                        P::Intensity { .. } => {
                            if state.bubbles.last_intensity_click.record(id, pos, event.now_ns) {
                                return act(A::SetIntensity { id, stops: 0. });
                            }
                            BubbleAdjustment::Intensity
                        }
                        P::Choose { .. } => BubbleAdjustment::Choose,
                        _ => unreachable!(),
                    };
                    state.bubbles.contact = Some(BubbleContact::Adjust { id, center, part });
                    act(part.action(id, C::Down, local)).with_capture()
                }
                None => Update::ignored(),
            },
            PointerPhase::Move => match state.bubbles.contact.take() {
                Some(BubbleContact::Pending { id, start_center, start_pos, tx, pressed_half }) => {
                    let dist = (pos[0] - start_pos[0]).hypot(pos[1] - start_pos[1]);
                    if dist >= DEFAULT_DRAG_SLOP {
                        let mut drag = OptimisticDrag::start(
                            BubbleDragKind { id, start: start_center }, tx, start_pos,
                        );
                        let next = shift(start_center, drag.move_to(pos));
                        state.bubbles.contact = Some(BubbleContact::Moving(drag));
                        state.shell.set_capture_cursor(Some(ctk_scene::CursorIcon::Grabbing));
                        let mut upd = Update::intent(drag_intent(id, C::Down, start_pos, event.viewport))
                            .with_intent(drag_intent(id, C::Move, pos, event.viewport));
                        if let Some(t) = tx {
                            upd.push_effect(Effect::OverrideTransform(t, next));
                            state.shell.motion.start(lift_scale_tween(
                                t, 1.0, BUBBLE_LIFTED_SCALE, event.now_ns,
                            ));
                        }
                        upd
                    } else {
                        state.bubbles.contact = Some(BubbleContact::Pending {
                            id, start_center, start_pos, tx, pressed_half,
                        });
                        Update::consumed()
                    }
                }
                Some(BubbleContact::Moving(mut d)) => {
                    if d.is_released() {
                        state.bubbles.contact = Some(BubbleContact::Moving(d));
                        return Update::ignored();
                    }
                    let next = shift(d.kind.start, d.move_to(pos));
                    let id = d.kind.id;
                    let tx = d.transform_id;
                    state.bubbles.contact = Some(BubbleContact::Moving(d));
                    let mut upd = Update::intent(drag_intent(id, C::Move, pos, event.viewport));
                    if let Some(t) = tx {
                        upd.push_effect(Effect::OverrideTransform(t, next));
                    }
                    upd
                }
                Some(BubbleContact::Adjust { id, center, part }) => {
                    if part == BubbleAdjustment::Ring { state.bubbles.last_ring_click = DoubleClickTracker::default(); }
                    if part == BubbleAdjustment::Intensity { state.bubbles.last_intensity_click = DoubleClickTracker::default(); }
                    state.bubbles.contact = Some(BubbleContact::Adjust { id, center, part });
                    act(part.action(id, C::Move, local_of(pos, center)))
                }
                None => Update::ignored(),
            },
            PointerPhase::Up => match state.bubbles.contact.take() {
                Some(BubbleContact::Pending { id, start_center, start_pos, pressed_half, .. }) => {
                    if state.glass.remove(GlassSurfaceId::Bubble(id)) {
                        state.generations.bump_glass();
                    }
                    let local = local_of(pos, start_center);
                    let within_slop = (pos[0] - start_pos[0]).hypot(pos[1] - start_pos[1]) < DEFAULT_DRAG_SLOP;
                    let eligible = state.snapshot.as_deref()
                        .and_then(|s| s.bubbles.iter().find(|b| b.view.id == id))
                        .and_then(|b| b.view.hit(local))
                        .is_some_and(|hit| match (pressed_half, hit) {
                            (Some(i), layer_ui::BubbleHit::Half(j)) => i == j,
                            (None, layer_ui::BubbleHit::Face) => true,
                            _ => false,
                        });
                    if within_slop && eligible {
                        act(A::Tap { id, position: local }).with_release()
                    } else { Update::consumed().with_release() }
                }
                Some(BubbleContact::Moving(mut d)) => {
                    if d.is_released() {
                        state.bubbles.contact = Some(BubbleContact::Moving(d));
                        return Update::ignored();
                    }
                    let id = d.kind.id;
                    let tx = d.release(pos, state.shell.next_action_seq());
                    if let Some(t) = tx {
                        state.shell.motion.start(lift_scale_tween(
                            t, BUBBLE_LIFTED_SCALE, 1.0, event.now_ns,
                        ));
                    }
                    state.bubbles.contact = Some(BubbleContact::Moving(d));
                    state.generations.bump_glass();
                    Update::intent(drag_intent(id, C::Up, pos, event.viewport))
                        .with_release().with_clear_override_opt(tx)
                }
                Some(BubbleContact::Adjust { id, center, part }) => {
                    act(part.action(id, C::Up, local_of(pos, center))).with_release()
                }
                None => Update::ignored(),
            },
            PointerPhase::Cancel | PointerPhase::Leave => {
                if let Some(BubbleContact::Moving(d)) = state.bubbles.contact.as_ref()
                    && let Some(tx) = d.transform_id
                { state.shell.motion.cancel_target(AnimTarget::Transform(tx)); }
                state.generations.bump_glass();
                state.bubbles.cancel_interaction(event)
            }
        }
    }
    pub fn cancel_interaction(&mut self, event: &PointerEvent) -> Update<AppIntent> {
        let Some(contact) = self.contact.take() else { return Update::ignored() };
        match contact {
            BubbleContact::Pending { .. } => Update::consumed().with_release(),
            BubbleContact::Moving(d) => Update::intent(drag_intent(
                d.kind.id, ContactPhase::Cancel, event.pos, event.viewport,
            ))
            .with_release()
            .with_clear_override_opt(d.transform_id),
            BubbleContact::Adjust { id, center, part } => Update::intent(AppIntent::Ui(UiAction::Bubble {
                action: part.action(id, ContactPhase::Cancel, local_of(event.pos, center)),
            }))
            .with_release(),
        }
    }
}

fn bubble_glass_state(id: u32, snap: &UiSnapshot, state: &HostState) -> (bool, bool, GlassMode, bool) {
    let p = placement(snap, id);
    let lifted = p.is_some_and(|p| p.lifted);
    let homing = p.is_some_and(|p| p.homing);
    let (mode, include) = state.glass.surface_state(GlassSurfaceId::Bubble(id), lifted || homing);
    (lifted, homing, mode, include)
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
    let (lifted, homing, mode, include) = bubble_glass_state(id, snap, s);
    let swatches = snap.bubbles.iter().find(|b| b.view.id == id).into_iter().flat_map(|b| b.view.brush_previews()).fold(0, |fp, p| hash_key((
        fp, p, s.panels.shared.brush_swatches.get(&p).copied(), s.panels.shared.brush_swatch_revs.get(&p).copied(),
    )));
    s.generations.stamp_with(CHROME_DEP_BUBBLES, (
        swatches, s.bubbles.stamp_gens.get(&id).copied().unwrap_or(0), lifted, homing,
        std::mem::discriminant(&mode), include, f.scale.to_bits(), f.colors_fp,
    ))
}
pub(crate) fn build_bubble(id: u32, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let (f, s) = (ctx.frame(), ctx.state());
    let Some(snap) = f.snapshot else { return };
    let Some(bubble) = snap.bubbles.iter().find(|b| b.view.id == id) else { return };
    let (lifted, homing, mode, include) = bubble_glass_state(id, snap, s);
    let tx = s.allocator.id_for(PropertyTarget::Bubble(id));
    let owner = ComponentKey::Bubble(id);
    let Some(mount) = out.mount_id(&owner) else { return };
    let face_part = BubblePart::Face { id, transform_id: tx };
    let bubble_nid = NodeId(BUBBLE_NODE_BASE + u64::from(id) * 4);
    let active_contact = lifted || s.bubbles.has_face_contact(id);
    let pressed_half = s.bubbles.pressed_history_half(id);
    let face_state = if active_contact && pressed_half.is_none() {
        Interaction::PRESSED
    } else if active_contact {
        Interaction::default()
    } else {
        let face_probe = LocalHit::probe(mount, face_part.part_key());
        out.interaction_for_owned(&owner, &face_probe, Some(bubble_nid))
    };
    let half_states = if active_contact {
        [0usize, 1].map(|index| {
            if pressed_half == Some(index) { Interaction::PRESSED } else { Interaction::default() }
        })
    } else {
        [0usize, 1].map(|index| {
            let probe = LocalHit::probe(mount, BubblePart::HistoryHalf { id, index }.part_key());
            out.interaction_for_owned(&owner, &probe, Some(NodeId(bubble_nid.0 + 1 + index as u64)))
        })
    };
    let mut parts = s.parts.take_bubble(mount);
    out.set_root_transform(tx);
    let stamp = s.bubbles.stamp_textures.get(&id).copied();
    let swatch = |p| s.panels.shared.brush_swatches.get(&p).map(|s| s.0);
    let wheel_display = (layer_ui_kit::components::charts::hdr_headroom(bubble.color.is_some(), snap.preview_sdr, snap.display_headroom), snap.sdr_rendition);
    let visual = BubbleVisualState {
        face: face_state,
        history_halves: half_states,
        lifted,
        homing,
        apply_lift_scale: !s.bubbles.is_dragging(id),
    };
    let res = out.with_transform(tx, |out| {
        let painted = paint_bubble(
            out,
            &f.theme,
            bubble,
            stamp,
            swatch,
            wheel_display,
            visual,
            mode,
            |part| {
                let part = match part {
                    BubbleHitPart::Face => face_part,
                    BubbleHitPart::HistoryHalf(index) => BubblePart::HistoryHalf { id, index },
                    BubbleHitPart::Ring(ring_index) => BubblePart::Ring { id, ring_index },
                    BubbleHitPart::Bead(bead_index) => BubblePart::Bead { id, bead_index },
                    BubbleHitPart::Wheel => BubblePart::Wheel { id },
                    BubbleHitPart::Intensity => BubblePart::Intensity { id },
                    BubbleHitPart::Choose(index) => BubblePart::Choose { id, index },
                };
                parts.register_hit(mount, part.part_key(), part)
            },
        );
        if bubble.view.kind == BubbleKind::History && bubble.view.buttons.len() >= 2 {
            out.a11y(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), bubble_nid, || {
                labeled_node(
                    Role::Group,
                    format!("bubble-{id}"),
                    &bubble.view.label,
                    Some(painted.face_rect),
                )
            });
            let half_sz = f.theme.metrics.bubble_history_btn_size;
            for (idx, btn) in bubble.view.buttons.iter().take(2).enumerate() {
                let hc = bubble.history[idx];
                let hr = Rect::new(hc[0] - half_sz * 0.5, hc[1] - half_sz * 0.5, half_sz, half_sz);
                let suffix = if idx == 0 { "undo" } else { "redo" };
                out.a11y(Some(bubble_nid), NodeId(bubble_nid.0 + 1 + idx as u64), || {
                    let mut n = labeled_button(format!("bubble-{id}-{suffix}"), &btn.label, hr);
                    if !btn.enabled { n.set_disabled(); }
                    n
                });
            }
        } else {
            out.a11y(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), bubble_nid, || {
                let mut n = labeled_button(format!("bubble-{id}"), &bubble.view.label, painted.face_rect);
                if !bubble.view.enabled { n.set_disabled(); }
                n
            });
        }
        painted
    });
    s.parts.put_bubble(mount, parts);
    if include { out.push_still_backdrop(res.face_rect, res.face_radii); }
    out.set_base_rect(res.bounds, lifted);
}

pub(crate) fn accessibility_action(
    id: u32,
    ctx: &mut crate::host::CapyEventCtx<'_>,
    req: &accesskit::ActionRequest,
) -> Option<Update<AppIntent>> {
    if req.action != accesskit::Action::Click {
        return None;
    }
    let base = BUBBLE_NODE_BASE + u64::from(id) * 4;
    if req.target_node.0 < base || req.target_node.0 >= base + 3 {
        return None;
    }
    let sub = req.target_node.0 - base;
    let snap = ctx.state().snapshot.as_deref()?;
    let bubble = snap.bubbles.iter().find(|b| b.view.id == id)?;
    let (enabled, position) = match sub {
        0 => (bubble.view.enabled, [0.0, 0.0]),
        1 | 2 => {
            let idx = (sub - 1) as usize;
            let btn = bubble.view.buttons.get(idx)?;
            (btn.enabled, bubble.history[idx])
        }
        _ => return None,
    };
    let mut upd = Update::consumed();
    if enabled {
        upd.push_intent(AppIntent::Ui(UiAction::Bubble {
            action: BubbleAction::Tap { id, position },
        }));
    }
    Some(upd)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ctk::Effect;
    use ctk_scene::DrawCmd;
    use layer_ui::{
        BubbleAction, BubbleGrab, ContactPhase, Localizer, Platform, PointerButton,
        PreparedWorkspace, ToolVariant, ToolbarControl, UiAction, UiChange, UiLanguage, UiSession,
        UiSnapshot, WorkspaceCapture, WorkspacePreset, regions,
    };

    use crate::{TargetQuery, WorkspaceHost};

    #[derive(Default)]
    struct StubRenderer { color: layer_core::color::DocumentColor }

    impl layer_render::CanvasRenderer for StubRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn document_color(&self) -> layer_core::color::DocumentColor { self.color }
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(
            &mut self,
            _: &layer_core::AssetId,
            _: layer_render::HostImage<'_>,
        ) -> Result<(), Self::Error> {
            Ok(())
        }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }

    fn make_session() -> UiSession<StubRenderer> {
        let mut session = UiSession::blank_localized(
            StubRenderer::default(),
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = WorkspaceCapture::from_template(&layout).unwrap();
        let prepared = PreparedWorkspace::new(capture).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        session
    }

    fn snap(session: &mut UiSession<StubRenderer>, prev: Option<&UiSnapshot>, seq: u64) -> Arc<UiSnapshot> {
        let change = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let next = match prev {
            Some(p) => p.publish_session(session, change, seq),
            None => UiSnapshot::from_state(session.state(), change, 0).publish_session(session, change, seq),
        };
        Arc::new(next)
    }

    fn spawn_bubble(session: &mut UiSession<StubRenderer>, grab: BubbleGrab, at: [f32; 2]) -> u32 {
        let vp = [1600.0, 1000.0];
        for (phase, pos) in [
            (ContactPhase::Down, [120.0, 200.0]),
            (ContactPhase::Move, at),
            (ContactPhase::Up, at),
        ] {
            let _ = session.dispatch(UiAction::Bubble {
                action: BubbleAction::Drag { grab, phase, position: pos, viewport: vp },
            });
        }
        session.state().workspace.layout.bubbles.bubbles.last().expect("spawned bubble").id
    }

    fn color_tile(session: &mut UiSession<StubRenderer>) -> BubbleGrab {
        let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
        session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        session.state().workspace.layout.panels.iter().find_map(|cfg| {
            let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
            let tile = tiles.iter().find(|t| t.control == ToolbarControl::Color)?;
            Some(BubbleGrab::Tile { panel: cfg.id, tile: tile.id })
        }).expect("color tile")
    }

    #[test]
    fn color_bubble_draws_the_shared_wheel_and_keeps_the_native_part_during_drag() {
        let vp = [1600., 1000.];
        let mut session = make_session();
        let grab = color_tile(&mut session);
        let id = spawn_bubble(&mut session, grab, [720., 450.]);
        let snap0 = snap(&mut session, None, 1);
        let view = &snap0.bubbles.iter().find(|b| b.view.id == id).unwrap().view;
        let size = view.color.unwrap().wheel_size();
        let center = snap0.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let local = [size * 0.44, 0.];
        let hue = [center[0] + local[0], center[1]];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap0, 0);
        let built = host.build_scene(vp, 1., Some(true), 0);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Custom(draw)
            if draw.rect.to_array() == [-size * 0.5, -size * 0.5, size, size]) && crate::is_color_control_cmd(c, crate::ColorControlKind::Wheel)));
        for (phase, point) in [(ContactPhase::Down, hue), (ContactPhase::Move, center), (ContactPhase::Up, center)] {
            let update = host.pointer_event(phase, PointerButton::Primary, point, vp, 1_000_000);
            assert!(update.actions().iter().any(|action| matches!(action,
                UiAction::Bubble { action: BubbleAction::Wheel { id: bid, phase: emitted, part: layer_ui::ColorWheelPart::Hue, .. } }
                if *bid == id && *emitted == phase)));
            for action in update.actions() { session.dispatch(action.clone()).unwrap(); }
        }
    }

    #[test]
    fn hdr_bubble_draws_and_captures_the_actual_intensity_arc() {
        let vp = [1600., 1000.];
        let mut doc = layer_core::Document::new(layer_core::PortableId::random(), 32, 32,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F16;
        let mut session = UiSession::new(StubRenderer { color: doc.composition().color }, doc, [1600, 1000], Platform::Gtk).unwrap();
        let grab = color_tile(&mut session);
        let id = spawn_bubble(&mut session, grab, [720., 450.]);
        let snap0 = snap(&mut session, None, 1);
        let color = snap0.bubbles.iter().find(|b| b.view.id == id).unwrap().color.as_ref().unwrap();
        let local = color.intensity.geometry.point(0.55);
        let center = snap0.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let point = [center[0] + local[0], center[1] + local[1]];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap0, 0);
        let built = host.build_scene(vp, 1., Some(true), 0);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Custom(draw) if draw.rect.x < 0. && draw.rect.y < 0.)
            && crate::is_color_control_cmd(c, crate::ColorControlKind::HdrArc)));
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            let update = host.pointer_event(phase, PointerButton::Primary, point, vp, 2_000_000);
            assert!(update.actions().iter().any(|action| matches!(action,
                UiAction::Bubble { action: BubbleAction::Intensity { id: bid, phase: emitted, .. } } if *bid == id && *emitted == phase)));
            for action in update.actions() { session.dispatch(action.clone()).unwrap(); }
        }
    }

    #[test]
    fn medium_bubble_chooser_requests_real_previews_and_routes_the_selected_brush() {
        let vp = [1600., 1000.];
        let mut session = make_session();
        let id = spawn_bubble(&mut session, BubbleGrab::Variant { variant: ToolVariant::BrushGroup { group: layer_ui::ToolGroup::Pastel } }, [720., 450.]);
        session.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id, position: [0.; 2] } }).unwrap();
        let snap0 = snap(&mut session, None, 1);
        let view = &snap0.bubbles.iter().find(|b| b.view.id == id).unwrap().view;
        let item = view.chooser.iter().find(|item| !item.selected && item.enabled).expect("alternate brush");
        let brush = item.preview.unwrap();
        let center = snap0.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let point = [center[0] + item.center[0], center[1] + item.center[1]];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap0, 0);
        let built = host.build_scene(vp, 1., Some(true), 0);
        assert!(built.requested_brush_swatches.contains(&brush));
        assert!(host.set_brush_swatch(brush, 1, 0x1234, 64, 16));
        let built = host.build_scene(vp, 1., Some(true), 1);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(*c, DrawCmd::Image { texture_id: 0x1234, rect, .. }
            if (rect.width - layer_ui::BRUSH_PILL[0] * 0.68).abs() < 0.01 && rect.height == 14.)));
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            let update = host.pointer_event(phase, PointerButton::Primary, point, vp, 2_000_000);
            assert!(update.actions().iter().any(|action| matches!(action,
                UiAction::Bubble { action: BubbleAction::Choose { id: bid, phase: emitted, .. } } if *bid == id && *emitted == phase)));
            for action in update.actions() { session.dispatch(action.clone()).unwrap(); }
        }
        assert_eq!(session.state().brush.preset, brush);
    }

    #[test]
    fn bubble_face_and_history_distinguish_tap_from_drag_and_expose_a11y_nodes() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let brush_id = spawn_bubble(
            &mut session,
            BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } },
            [500.0, 360.0],
        );
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        let s0 = snap(&mut session, None, 1);
        host.update_snapshot(s0.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        let tree = host.build_accessibility_tree();
        let expected_aid = format!("bubble-{brush_id}");
        let node = tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some(expected_aid.as_str()))
            .map(|(_, n)| n)
            .expect("visible bubble a11y node");
        assert!(node.bounds().is_some());

        let brect = host.target_rect(TargetQuery::Bubble(brush_id)).expect("brush bubble");
        let bc = [brect.x + brect.width * 0.5, brect.y + brect.height * 0.5];
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, vp, 1_000_000);
        assert!(down.consumed && down.actions().is_empty());
        let nudge = host.pointer_event(
            ContactPhase::Move,
            PointerButton::Primary,
            [bc[0] + 2.0, bc[1] + 1.0],
            vp,
            5_000_000,
        );
        assert!(nudge.actions().is_empty());
        let up = host.pointer_event(
            ContactPhase::Up,
            PointerButton::Primary,
            [bc[0] + 2.0, bc[1] + 1.0],
            vp,
            10_000_000,
        );
        assert!(up.actions().iter().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Tap { id, position } }
                if *id == brush_id && position[0].abs() < 5.0 && position[1].abs() < 5.0
        )));

        let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, vp, 20_000_000);
        let drag_mv = host.pointer_event(
            ContactPhase::Move,
            PointerButton::Primary,
            [bc[0] + 40.0, bc[1] + 20.0],
            vp,
            30_000_000,
        );
        assert!(drag_mv.actions().iter().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Drag { phase: ContactPhase::Down, .. } }
        )));
        assert!(drag_mv.actions().iter().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Drag { phase: ContactPhase::Move, .. } }
        )));
        assert!(drag_mv.effects().iter().any(|e| matches!(e, Effect::OverrideTransform(_, _))));
        let drag_up = host.pointer_event(
            ContactPhase::Up,
            PointerButton::Primary,
            [bc[0] + 40.0, bc[1] + 20.0],
            vp,
            40_000_000,
        );
        assert!(drag_up.actions().iter().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Drag { phase: ContactPhase::Up, .. } }
        )));
        assert!(!drag_up.actions().iter().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Tap { .. } }
        )));
    }

    #[test]
    fn disabled_controls_ring_at_visible_icon_does_not_cover_canvas() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
        session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        let grab = session.state().workspace.layout.panels.iter().find_map(|cfg| {
            let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
            let tile = tiles.iter().find(|t| t.control == ToolbarControl::ColorPicker)?;
            Some(BubbleGrab::Tile { panel: cfg.id, tile: tile.id })
        }).expect("color picker tile");
        let id = spawn_bubble(&mut session, grab, [700.0, 450.0]);
        session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Eyedropper }).unwrap();
        let s0 = snap(&mut session, None, 1);
        let view = &s0.bubbles.iter().find(|b| b.view.id == id).unwrap().view;
        let ring = view.rings.iter().find(|r| !r.enabled).expect("picker disables a control ring");
        let point = ring.arc.icon_point();
        assert!(ring.arc.covers(point));
        let center = s0.bubble_placements.iter().find(|b| b.id == id).unwrap().center;
        let pos = [center[0] + point[0], center[1] + point[1]];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(s0, 0);
        host.build_scene(vp, 1.0, Some(true), 0);
        assert!(host.hits().hit_test(pos).is_none_or(|(_, hit, _)| host.parts().bubble(*hit).is_none()));
        host.pointer_hover(Some(pos), 1_000_000);
        assert_ne!(host.desired_cursor(), ctk_scene::CursorIcon::Grab);
    }

    #[test]
    fn bubble_ring_captures_move_up_with_local_coords_double_clicks_reset_and_draws_ring_arc() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let brush_id = spawn_bubble(
            &mut session,
            BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } },
            [600.0, 400.0],
        );
        let s0 = snap(&mut session, None, 1);
        let pres = s0.bubbles.iter().find(|b| b.view.id == brush_id).expect("brush bubble");
        if pres.view.rings.is_empty() {
            let _ = session.dispatch(UiAction::Bubble {
                action: BubbleAction::ToggleSliders { id: brush_id },
            });
        }
        let s1 = snap(&mut session, Some(&s0), 2);
        let pres = s1.bubbles.iter().find(|b| b.view.id == brush_id).expect("brush bubble");
        assert!(!pres.view.rings.is_empty(), "selected brush bubble must expose rings");
        let center = s1.bubble_placements.iter().find(|p| p.id == brush_id).unwrap().center;
        let arc = pres.view.rings[0].arc;
        let p_start_local = arc.point(0.5);
        let p_start = [center[0] + p_start_local[0], center[1] + p_start_local[1]];
        let p_move_local = arc.point(0.8);
        let p_move = [center[0] + p_move_local[0], center[1] + p_move_local[1]];

        let mut host = WorkspaceHost::new();
        host.update_snapshot(s1, 0);
        let built = host.build_scene(vp, 1.0, Some(true), 0);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(*c, DrawCmd::GlassArc { .. })));
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(*c, DrawCmd::RingArc { .. })));

        let local_icon = arc.icon_point();
        assert!(arc.covers(local_icon));
        let icon_pos = [center[0] + local_icon[0], center[1] + local_icon[1]];
        let (_, icon_hit, _) = host.hits().hit_test(icon_pos).expect("visible lead icon is a hit");
        assert!(matches!(host.parts().bubble(*icon_hit), Some(super::BubblePart::Ring { id, ring_index: 0 }) if id == brush_id));
        let tex = 0x1234_u64;
        assert!(built.requested_brush_swatches.contains(&1));
        assert!(host.set_brush_swatch(1, 1, tex, 32, 8));
        let preview = host.build_scene(vp, 1.0, Some(true), 100);
        assert!(preview.scene.display_list.commands.iter().any(|c| matches!(*c,
            DrawCmd::Image { texture_id, rect, .. }
            if texture_id == tex && rect.to_array() == [-16., 7., 32., 8.]
        )), "idle brush bubble must use a real swatch texture receipt");
        assert!(host.set_brush_swatch(2, 2, tex, 32, 8));
        let evicted = host.build_scene(vp, 1.0, Some(true), 200);
        assert!(evicted.requested_brush_swatches.contains(&1));
        assert!(!evicted.scene.display_list.commands.iter().any(|c| matches!(*c,
            DrawCmd::Image { texture_id, rect, .. }
            if texture_id == tex && rect.to_array() == [-16., 7., 32., 8.]
        )));
        assert!(host.set_brush_swatch(1, 3, tex, 32, 8));
        let restored = host.build_scene(vp, 1.0, Some(true), 300);
        assert!(restored.scene.display_list.commands.iter().any(|c| matches!(*c,
            DrawCmd::Image { texture_id, rect, .. }
            if texture_id == tex && rect.to_array() == [-16., 7., 32., 8.]
        )));

        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, p_start, vp, 1_000_000);
        assert!(host.has_pointer_capture());
        assert!(down.actions().iter().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Down, position } }
                if *id == brush_id
                    && (position[0] - p_start_local[0]).abs() < 1.0
                    && (position[1] - p_start_local[1]).abs() < 1.0
        )));
        let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, p_move, vp, 10_000_000);
        assert!(mv.actions().iter().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Move, position } }
                if *id == brush_id
                    && (position[0] - p_move_local[0]).abs() < 1.0
                    && (position[1] - p_move_local[1]).abs() < 1.0
        )));
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, p_move, vp, 20_000_000);
        assert!(!host.has_pointer_capture());
        assert!(up.actions().iter().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Up, .. } }
                if *id == brush_id
        )));

        let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, p_start, vp, 1_000_000_000);
        let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, p_start, vp, 1_010_000_000);
        let dbl = host.pointer_event(ContactPhase::Down, PointerButton::Primary, p_start, vp, 1_060_000_000);
        assert!(dbl.actions().iter().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::ResetRing { id, position } }
                if *id == brush_id
                    && (position[0] - p_start_local[0]).abs() < 1.0
                    && (position[1] - p_start_local[1]).abs() < 1.0
        )));
    }

    #[test]
    fn history_bubble_tap_vs_drag_and_color_bead_capture_use_local_coords() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let find_tile = |s: &UiSession<StubRenderer>, target: ToolbarControl| -> Option<BubbleGrab> {
            let layout = &s.state().workspace.layout;
            for entry in layout.header.zones.iter().flatten() {
                if let layer_ui::HeaderItem::Tool { control } = entry.item
                    && control == target
                {
                    return Some(BubbleGrab::Header { id: entry.id });
                }
            }
            for cfg in &layout.panels {
                if let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content
                    && let Some(tile) = tiles.iter().find(|t| t.control == target)
                {
                    return Some(BubbleGrab::Tile { panel: cfg.id, tile: tile.id });
                }
            }
            None
        };
        let undo_grab = find_tile(
            &session,
            ToolbarControl::Command { command: layer_ui::CommandId::Undo },
        )
        .expect("undo tile in default layout");
        let color_grab = find_tile(&session, ToolbarControl::Color).expect("color tile in default layout");

        let history_id = spawn_bubble(&mut session, undo_grab, [500.0, 320.0]);
        let color_id = spawn_bubble(&mut session, color_grab, [780.0, 320.0]);
        let _ = session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer });
        let layers_after_add = session.state().layers.len();

        let s0 = snap(&mut session, None, 1);
        let h_pres = s0.bubbles.iter().find(|b| b.view.id == history_id).expect("history bubble");
        assert_eq!(h_pres.view.kind, layer_ui::BubbleKind::History);
        let h_center = s0.bubble_placements.iter().find(|p| p.id == history_id).unwrap().center;
        let undo_pt = [h_center[0] + h_pres.history[0][0], h_center[1] + h_pres.history[0][1]];

        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(s0.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        let tree = host.build_accessibility_tree();
        assert!(tree.nodes.iter().any(|(_, n)| n.author_id() == Some(&format!("bubble-{history_id}-undo"))));
        assert!(tree.nodes.iter().any(|(_, n)| n.author_id() == Some(&format!("bubble-{history_id}-redo"))));

        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, undo_pt, vp, 1_000_000);
        assert!(down.actions().is_empty());
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, undo_pt, vp, 5_000_000);
        let tap = up.actions().into_iter().find(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Tap { id, position } }
                if *id == history_id && position[0] < 0.0
        ));
        let tap_action = tap.expect("history left half tap dispatches BubbleAction::Tap with local negative x");
        session.dispatch(tap_action).unwrap();
        assert_eq!(session.state().layers.len(), layers_after_add - 1);

        let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, undo_pt, vp, 20_000_000);
        let drag_mv = host.pointer_event(
            ContactPhase::Move,
            PointerButton::Primary,
            [undo_pt[0] + 40.0, undo_pt[1] + 15.0],
            vp,
            30_000_000,
        );
        assert!(drag_mv.actions().iter().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Drag { phase: ContactPhase::Move, .. } }
        )));
        let drag_up = host.pointer_event(
            ContactPhase::Up,
            PointerButton::Primary,
            [undo_pt[0] + 40.0, undo_pt[1] + 15.0],
            vp,
            40_000_000,
        );
        assert!(!drag_up.actions().iter().any(|a| matches!(
            a,
            UiAction::Bubble { action: BubbleAction::Tap { .. } }
        )));

        let c_pres = s0.bubbles.iter().find(|b| b.view.id == color_id).expect("color bubble");
        if let Some(bead) = c_pres.view.beads.first() {
            let c_center = s0.bubble_placements.iter().find(|p| p.id == color_id).unwrap().center;
            let b_local = bead.placement.center;
            let b_world = [c_center[0] + b_local[0], c_center[1] + b_local[1]];
            let b_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, b_world, vp, 50_000_000);
            assert!(host.has_pointer_capture());
            assert!(b_down.actions().iter().any(|a| matches!(
                a,
                UiAction::Bubble { action: BubbleAction::Beads { id, phase: ContactPhase::Down, position } }
                    if *id == color_id
                        && (position[0] - b_local[0]).abs() < 1.0
                        && (position[1] - b_local[1]).abs() < 1.0
            )));
            let b_mv = host.pointer_event(
                ContactPhase::Move,
                PointerButton::Primary,
                [b_world[0] + 6.0, b_world[1]],
                vp,
                60_000_000,
            );
            assert!(b_mv.actions().iter().any(|a| matches!(
                a,
                UiAction::Bubble { action: BubbleAction::Beads { id, phase: ContactPhase::Move, .. } }
                    if *id == color_id
            )));
            let b_cancel = host.pointer_event(
                ContactPhase::Cancel,
                PointerButton::Primary,
                [b_world[0] + 6.0, b_world[1]],
                vp,
                70_000_000,
            );
            assert!(!host.has_pointer_capture());
            assert!(b_cancel.actions().iter().any(|a| matches!(
                a,
                UiAction::Bubble { action: BubbleAction::Beads { id, phase: ContactPhase::Cancel, .. } }
                    if *id == color_id
            )));
        }
    }
}
