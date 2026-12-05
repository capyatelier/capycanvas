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
    BubbleAction, BubbleGrab, BubbleKind, BubblePlacement, ContactPhase, UiAction, UiSnapshot,
};
use layer_ui_kit::{
    CAPY_METRICS,
    components::bubble::{
        BUBBLE_LIFTED_SCALE, BubbleHitOut, BubbleVisualState, paint_bubble,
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
    Ring {
        id: u32,
        center: [f32; 2],
    },
    Bead {
        id: u32,
        center: [f32; 2],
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
    stamp_textures: HashMap<u32, u64>,
    stamp_gens: HashMap<u32, u64>,
    contact: Option<BubbleContact>,
    last_ring_click: DoubleClickTracker<(u32, usize)>,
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
                Some(P::Face { id, transform_id }) => {
                    let start_center = Self::current_center(state, id, pos);
                    let tx = state.property_nodes
                        .transform(&PropertyTarget::Bubble(id)).or(Some(transform_id));
                    state.glass.mark_moving(GlassSurfaceId::Bubble(id));
                    state.generations.bump_glass();
                    state.bubbles.contact = Some(BubbleContact::Pending {
                        id, start_center, start_pos: pos, tx, pressed_half: None,
                    });
                    Update::consumed().with_capture()
                }
                Some(P::HistoryHalf { id, index }) => {
                    let start_center = Self::current_center(state, id, pos);
                    let tx = state.property_nodes.transform(&PropertyTarget::Bubble(id));
                    state.glass.mark_moving(GlassSurfaceId::Bubble(id));
                    state.generations.bump_glass();
                    state.bubbles.contact = Some(BubbleContact::Pending {
                        id, start_center, start_pos: pos, tx, pressed_half: Some(index),
                    });
                    Update::consumed().with_capture()
                }
                Some(P::Ring { id, ring_index }) => {
                    let center = Self::current_center(state, id, pos);
                    let local = local_of(pos, center);
                    if state.bubbles.last_ring_click.record((id, ring_index), pos, event.now_ns) {
                        return act(A::ResetRing { id, position: local });
                    }
                    state.bubbles.contact = Some(BubbleContact::Ring { id, center });
                    act(A::Ring { id, phase: C::Down, position: local }).with_capture()
                }
                Some(P::Bead { id, .. }) => {
                    let center = Self::current_center(state, id, pos);
                    let local = local_of(pos, center);
                    state.bubbles.contact = Some(BubbleContact::Bead { id, center });
                    act(A::Beads { id, phase: C::Down, position: local }).with_capture()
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
                Some(BubbleContact::Ring { id, center }) => {
                    state.bubbles.last_ring_click = DoubleClickTracker::default();
                    state.bubbles.contact = Some(BubbleContact::Ring { id, center });
                    act(A::Ring { id, phase: C::Move, position: local_of(pos, center) })
                }
                Some(BubbleContact::Bead { id, center }) => {
                    state.bubbles.contact = Some(BubbleContact::Bead { id, center });
                    act(A::Beads { id, phase: C::Move, position: local_of(pos, center) })
                }
                None => Update::ignored(),
            },
            PointerPhase::Up => match state.bubbles.contact.take() {
                Some(BubbleContact::Pending { id, start_center, .. }) => {
                    if state.glass.remove(GlassSurfaceId::Bubble(id)) {
                        state.generations.bump_glass();
                    }
                    act(A::Tap { id, position: local_of(pos, start_center) }).with_release()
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
                Some(BubbleContact::Ring { id, center }) => {
                    act(A::Ring { id, phase: C::Up, position: local_of(pos, center) }).with_release()
                }
                Some(BubbleContact::Bead { id, center }) => {
                    act(A::Beads { id, phase: C::Up, position: local_of(pos, center) }).with_release()
                }
                None => Update::ignored(),
            },
            PointerPhase::Cancel | PointerPhase::Leave => {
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
            BubbleContact::Ring { id, center } => Update::intent(AppIntent::Ui(UiAction::Bubble {
                action: BubbleAction::Ring {
                    id, phase: ContactPhase::Cancel, position: local_of(event.pos, center),
                },
            }))
            .with_release(),
            BubbleContact::Bead { id, center } => Update::intent(AppIntent::Ui(UiAction::Bubble {
                action: BubbleAction::Beads {
                    id, phase: ContactPhase::Cancel, position: local_of(event.pos, center),
                },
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
    s.generations.stamp_with(CHROME_DEP_BUBBLES, (
        s.bubbles.stamp_gens.get(&id).copied().unwrap_or(0), lifted, homing,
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
            visual,
            mode,
            BubbleHitOut {
                face: face_hit,
                history_half: Box::new(move |i| hist[i]),
                ring: Box::new(move |i| rings[i]),
                bead: Box::new(move |i| beads[i]),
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
    struct StubRenderer;

    impl layer_render::CanvasRenderer for StubRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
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
            StubRenderer,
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
