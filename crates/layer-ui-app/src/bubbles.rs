use std::collections::HashMap;

use ctk::{
    AnimProp, AnimTarget, CompositorMotionState, Effect, Interaction, LocalHit, OptimisticDrag,
    PointerEvent, PointerPhase, Update, hash_key,
};
use ctk_scene::{GlassMode, TransformId};
use layer_ui::{
    BubbleAction, BubbleGrab, BubblePlacement, CommandId, ContactPhase, UiAction, UiSnapshot,
};
use layer_ui_kit::components::bubble::{BubbleHitOut, paint_bubble};
use layer_ui_kit::metrics::bubble;

use crate::glass::GlassSurfaceId;
use crate::hit::ComponentKey;
use crate::host::{CapyCtx, DirectGestureBinding, HostState};
use crate::panels::AppIntent;
use crate::property_nodes::PropertyTarget;
use crate::retained::{CHROME_DEP_BUBBLES, CapyPaintCtx};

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
struct BubbleDragKind {
    id: u32,
    start_center: [f32; 2],
}

impl BubbleDragKind {
    fn shifted(&self, delta: [f32; 2]) -> [f32; 2] {
        [self.start_center[0] + delta[0], self.start_center[1] + delta[1]]
    }
}

fn drag_intent(id: u32, phase: ContactPhase, event: &PointerEvent) -> AppIntent {
    AppIntent::Ui(UiAction::Bubble {
        action: BubbleAction::Drag {
            grab: BubbleGrab::Bubble { id },
            phase,
            position: event.pos,
            viewport: event.viewport,
        },
    })
}

fn placement(snapshot: &UiSnapshot, id: u32) -> Option<&BubblePlacement> {
    snapshot.bubble_placements.iter().find(|p| p.id == id)
}

#[derive(Clone, Debug, Default)]
pub struct BubblesController {
    stamp_textures: HashMap<u32, u64>,
    stamp_gens: HashMap<u32, u64>,
    drag: Option<OptimisticDrag<BubbleDragKind>>,
}

impl BubblesController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_active_interaction(&self) -> bool {
        self.drag.is_some()
    }

    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        let drag = self.drag.as_ref()?;
        drag.direct_gesture(drag.kind.start_center)
    }

    pub fn set_stamp_texture(&mut self, bubble_id: u32, texture_id: Option<u64>) -> bool {
        let changed = match texture_id {
            Some(tid) => self.stamp_textures.insert(bubble_id, tid) != Some(tid),
            None => self.stamp_textures.remove(&bubble_id).is_some(),
        };
        if changed {
            let entry = self.stamp_gens.entry(bubble_id).or_insert(0);
            *entry = entry.wrapping_add(1);
        }
        changed
    }

    pub(crate) fn sync_drag_transform(&mut self, id: u32, tx: TransformId) {
        if let Some(drag) = self.drag.as_mut().filter(|d| d.kind.id == id) {
            drag.transform_id = Some(tx);
        }
    }

    pub(crate) fn center_for(
        &self,
        id: u32,
        snapshot: &UiSnapshot,
        motion: &CompositorMotionState,
        tx: Option<TransformId>,
    ) -> [f32; 2] {
        if let Some(drag) = self.drag.filter(|d| d.kind.id == id) {
            return drag.kind.shifted(drag.delta());
        }
        if let Some(spring) =
            tx.and_then(|tx| motion.animation(AnimTarget::Transform(tx), AnimProp::Translation))
        {
            return spring.value;
        }
        placement(snapshot, id).map_or(bubble::FALLBACK_CENTER, |p| p.center)
    }

    pub fn is_dragging(&self, id: u32) -> bool {
        self.drag.as_ref().is_some_and(|d| d.kind.id == id && !d.is_released())
    }

    pub fn reconcile(&mut self, acked_action_seq: u64) -> Option<TransformId> {
        OptimisticDrag::reconcile(&mut self.drag, acked_action_seq).1
    }

    pub(crate) fn handle_pointer_in(
        state: &mut HostState,
        event: &PointerEvent,
        hit: Option<LocalHit>,
    ) -> Update<AppIntent> {
        let part = hit.and_then(|h| state.parts.resolve_bubble(h));
        let bubble_action = |action| Update::intent(AppIntent::Ui(UiAction::Bubble { action }));
        match event.phase {
            PointerPhase::Down => match part {
                Some(BubblePart::Face { id, transform_id }) => {
                    let start_center = state
                        .snapshot
                        .as_deref()
                        .and_then(|s| placement(s, id))
                        .map_or(event.pos, |p| p.center);
                    let tx = state
                        .property_nodes
                        .transform(&PropertyTarget::Bubble(id))
                        .or(Some(transform_id));
                    state.glass.mark_moving(GlassSurfaceId::Bubble(id));
                    state.generations.bump_glass();
                    state.bubbles.drag = Some(OptimisticDrag::start(
                        BubbleDragKind { id, start_center },
                        tx,
                        event.pos,
                    ));
                    Update::intent(drag_intent(id, ContactPhase::Down, event)).with_capture()
                }
                Some(BubblePart::HistoryHalf { index, .. }) => {
                    let command =
                        layer_ui::HISTORY_COMMANDS.get(index).copied().unwrap_or(CommandId::Undo);
                    Update::intent(AppIntent::Ui(UiAction::Invoke { command }))
                }
                Some(BubblePart::Ring { id, .. }) => bubble_action(BubbleAction::Ring {
                    id,
                    phase: ContactPhase::Down,
                    position: event.pos,
                }),
                Some(BubblePart::Bead { id, .. }) => bubble_action(BubbleAction::Beads {
                    id,
                    phase: ContactPhase::Down,
                    position: event.pos,
                }),
                None => Update::ignored(),
            },
            PointerPhase::Move => {
                let Some(drag) = state.bubbles.drag.as_mut().filter(|d| !d.is_released()) else {
                    return Update::ignored();
                };
                let delta = drag.move_to(event.pos);
                let next_center = drag.kind.shifted(delta);
                let mut upd = Update::intent(drag_intent(drag.kind.id, ContactPhase::Move, event));
                upd.effects
                    .extend(drag.transform_id.map(|tx| Effect::OverrideTransform(tx, next_center)));
                upd
            }
            PointerPhase::Up => {
                let Some(drag) = state.bubbles.drag.as_mut().filter(|d| !d.is_released()) else {
                    return Update::ignored();
                };
                let tx = drag.release(event.pos, state.shell.next_action_seq());
                state.generations.bump_glass();
                Update::intent(drag_intent(drag.kind.id, ContactPhase::Up, event))
                    .with_release()
                    .with_clear_override_opt(tx)
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                state.generations.bump_glass();
                state.bubbles.cancel_interaction(event)
            }
        }
    }

    pub fn cancel_interaction(&mut self, event: &PointerEvent) -> Update<AppIntent> {
        let Some(drag) = self.drag.take() else { return Update::ignored() };
        Update::intent(drag_intent(drag.kind.id, ContactPhase::Cancel, event))
            .with_release()
            .with_clear_override_opt(drag.transform_id)
    }
}

fn bubble_glass_state(id: u32, snapshot: &UiSnapshot, state: &HostState) -> (bool, GlassMode, bool) {
    let lifted = placement(snapshot, id).is_some_and(|p| p.lifted || p.homing);
    let (mode, include) = state.glass.surface_state(GlassSurfaceId::Bubble(id), lifted);
    (lifted, mode, include)
}

pub(crate) fn bubble_visible(id: u32, ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().snapshot.is_some_and(|s| s.bubbles.iter().any(|b| b.view.id == id))
}

pub(crate) fn bubble_translation(id: u32, ctx: &CapyCtx<'_>) -> [f32; 2] {
    let Some(snapshot) = ctx.frame().snapshot else { return [0.0, 0.0] };
    let s = ctx.state();
    let tx = s.property_nodes.transform(&PropertyTarget::Bubble(id));
    s.bubbles.center_for(id, snapshot, &s.motion, tx)
}

pub(crate) fn bubble_fingerprint(id: u32, ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    let Some(snapshot) = f.snapshot else { return 0 };
    let (lifted, glass_mode, include_in_backdrops) = bubble_glass_state(id, snapshot, s);
    let dragging = s.bubbles.is_dragging(id);
    s.generations.stamp_with(
        CHROME_DEP_BUBBLES,
        (
            s.bubbles.stamp_gens.get(&id).copied().unwrap_or(0),
            lifted,
            dragging,
            std::mem::discriminant(&glass_mode),
            include_in_backdrops,
            f.scale.to_bits(),
            f.colors_fp,
        ),
    )
}

pub(crate) fn build_bubble(id: u32, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let f = ctx.frame();
    let Some(snapshot) = f.snapshot else { return };
    let Some(bubble) = snapshot.bubbles.iter().find(|b| b.view.id == id) else { return };
    let s = ctx.state();
    let (lifted, mode, include_in_backdrops) = bubble_glass_state(id, snapshot, s);
    let tx = s.allocator.id_for(PropertyTarget::Bubble(id));
    let mount = s.parts.mount_for(ComponentKey::Bubble(id));
    let face_part = BubblePart::Face { id, transform_id: tx };
    let face_probe = LocalHit::probe(mount, face_part.part_key());
    let face_state = if lifted || s.bubbles.is_dragging(id) {
        Interaction::PRESSED
    } else {
        out.interaction_for_owned(&ComponentKey::Bubble(id), &face_probe, None)
    };

    let (face_hit, history_hits, ring_hits, bead_hits) = {
        let mut bubbles = s.parts.bubbles.borrow_mut();
        let table = bubbles.entry(id).or_default();
        table.clear();
        let face_hit = table.register_hit(mount, face_part.part_key(), face_part);
        let history_hits: Vec<LocalHit> = (0..2)
            .map(|index| {
                let p = BubblePart::HistoryHalf { id, index };
                table.register_hit(mount, p.part_key(), p)
            })
            .collect();
        let ring_hits: Vec<LocalHit> = (0..bubble.view.rings.len())
            .map(|ring_index| {
                let p = BubblePart::Ring { id, ring_index };
                table.register_hit(mount, p.part_key(), p)
            })
            .collect();
        let bead_hits: Vec<LocalHit> = (0..bubble.view.beads.len())
            .map(|bead_index| {
                let p = BubblePart::Bead { id, bead_index };
                table.register_hit(mount, p.part_key(), p)
            })
            .collect();
        (face_hit, history_hits, ring_hits, bead_hits)
    };

    out.set_root_transform(tx);
    let result = out.with_transform(tx, |out| {
        paint_bubble(
            out,
            &f.theme,
            bubble,
            s.bubbles.stamp_textures.get(&id).copied(),
            lifted,
            mode,
            face_state,
            BubbleHitOut {
                face: face_hit,
                history_half: Box::new(move |index| history_hits[index]),
                ring: Box::new(move |ring_index| ring_hits[ring_index]),
                bead: Box::new(move |bead_index| bead_hits[bead_index]),
            },
        )
    });
    if include_in_backdrops {
        out.push_still_backdrop(result.face_rect, result.face_radii);
    }
    out.set_base_rect(result.bounds, lifted);
}
