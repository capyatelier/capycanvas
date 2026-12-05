use accesskit::NodeId;
use ctk::{DEFAULT_DRAG_SLOP, DoubleClickTracker, Interaction, OptimisticDrag, PointerEvent, PointerPhase, Update};
use ctk::style::RetainedTweens;
use ctk_scene::Rect;
use layer_ui::{BubbleAdjustment, BubbleHit, BubblePlacement, BubblePresentation, ContactPhase};

use super::{BubbleA11y, BubblePart, BubbleVisualState, bubble_lift_transition};

pub trait BubbleBinding: Sized {
    fn tap(id: u32, local: [f32; 2]) -> Self;
    fn drag(id: u32, phase: ContactPhase, position: [f32; 2], viewport: [f32; 2]) -> Self;
    fn adjust(id: u32, part: BubbleAdjustment, phase: ContactPhase, local: [f32; 2]) -> Self;
    fn reset(id: u32, hit: BubbleHit, local: [f32; 2]) -> Option<Self>;
}

#[derive(Clone, Copy, Debug)]
enum Contact { Face(BubbleHit), Drag, Adjust(BubbleAdjustment) }

#[derive(Clone, Copy, Debug)]
struct BubblePress { id: u32, center: [f32; 2], scale: f32, contact: Contact }

fn local(position: [f32; 2], center: [f32; 2], scale: f32) -> [f32; 2] {
    std::array::from_fn(|i| (position[i] - center[i]) / scale)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BubbleFeedback { #[default] None, BeginFace(u32), Remove(u32), Grabbing }

pub struct BubbleDown<'a> {
    pub part: BubblePart,
    pub face: Rect,
    pub presented: &'a BubblePresentation,
}

#[derive(Clone, Debug, Default)]
pub struct BubbleInteraction {
    contact: Option<OptimisticDrag<BubblePress>>,
    lift: RetainedTweens<u32, f32>,
    last_adjust_click: DoubleClickTracker<BubblePart>,
}

impl BubbleInteraction {
    pub fn has_active_interaction(&self) -> bool { self.contact.is_some() }
    pub fn reconcile(&mut self, acked: u64) -> bool { OptimisticDrag::reconcile(&mut self.contact, acked) }

    fn project(&self, mut placement: BubblePlacement) -> BubblePlacement {
        if let Some(drag) = &self.contact && drag.kind.id == placement.id && matches!(drag.kind.contact, Contact::Drag) {
            let delta = drag.delta();
            placement.center = std::array::from_fn(|i| drag.kind.center[i] + delta[i]);
            placement.lifted = !drag.is_released();
        }
        placement
    }

    pub fn placement_for(&self, id: u32, placements: &[BubblePlacement]) -> BubblePlacement {
        self.project(placements.iter().find(|p| p.id == id).copied().unwrap_or(BubblePlacement {
            id, center: crate::metrics::bubble::FALLBACK_CENTER, lifted: false, homing: false,
        }))
    }

    pub fn step_layout_motion(&mut self, placements: &[BubblePlacement], now_ns: u64, reduced: bool) {
        self.lift.retain(|id| placements.iter().any(|p| p.id == *id));
        for &p in placements {
            let target = self.project(p).lift_scale();
            self.lift.set_target(p.id, target, target, bubble_lift_transition(), now_ns, reduced);
        }
        self.lift.step(now_ns);
    }
    pub fn has_layout_motion(&self) -> bool { self.motion_ids().next().is_some() }
    pub fn motion_ids(&self) -> impl Iterator<Item=u32> + '_ { self.lift.active().copied() }

    pub fn visual_state(&self, id: u32, placements: &[BubblePlacement], ids: BubbleA11y,
        mut probe: impl FnMut(BubblePart, NodeId) -> Interaction,
    ) -> BubbleVisualState {
        let p = self.placement_for(id, placements);
        let held = self.contact.as_ref().filter(|drag| drag.kind.id == id)
            .and_then(|drag| match drag.kind.contact { Contact::Face(hit) => Some(hit), _ => None });
        let mut state_of = |part: BubblePart, node| {
            let state = probe(part, node);
            if p.lifted || held.is_some() {
                state.with(Interaction::HOVER, false).with(Interaction::PRESSED, !p.lifted && held == Some(part.hit()))
            } else { state }
        };
        BubbleVisualState {
            face: state_of(BubblePart::Face { id }, ids.root),
            history_halves: [0, 1].map(|index| state_of(BubblePart::HistoryHalf { id, index }, ids.half(index))),
            lifted: p.lifted, homing: p.homing, lift_scale: self.lift.sample(&id, p.lift_scale()),
        }
    }

    pub fn handle_pointer<I: BubbleBinding>(&mut self, event: &PointerEvent, down: Option<BubbleDown<'_>>, live: &[BubblePresentation],
        next_action_seq: impl FnOnce() -> u64, feedback: &mut BubbleFeedback,
    ) -> Update<I> {
        use ContactPhase as C;
        let pos = event.pos;
        if event.phase == PointerPhase::Down {
            let Some(BubbleDown { part, face, presented }) = down else { return Update::ignored(); };
            let (id, hit) = (part.id(), part.hit());
            let (center, scale) = super::bubble_pose(face, presented);
            let (contact, update) = if hit.face_contact() {
                *feedback = BubbleFeedback::BeginFace(id);
                (Contact::Face(hit), Update::consumed())
            } else {
                let local = local(pos, center, scale);
                if let Some(action) = I::reset(id, hit, local).filter(|_| self.last_adjust_click.record(part, pos, event.now_ns)) {
                    return Update::intent(action);
                }
                let wheel = if hit == BubbleHit::Wheel {
                    let Some((layout, colors)) = presented.view.color.zip(presented.wheel.as_ref()) else { return Update::ignored(); };
                    layout.wheel_hit(local, colors.shape)
                } else { None };
                let Some(adjust) = BubbleAdjustment::for_hit(hit, wheel) else { return Update::consumed(); };
                (Contact::Adjust(adjust), Update::intent(I::adjust(id, adjust, C::Down, local)))
            };
            self.contact = Some(OptimisticDrag::start(BubblePress { id, center, scale, contact }, pos));
            return update.with_capture();
        }

        let Some(drag) = self.contact.as_mut().filter(|d| !d.is_released()) else { return Update::ignored(); };
        let phase = match event.phase { PointerPhase::Move => C::Move, PointerPhase::Up => C::Up, _ => C::Cancel };
        let press = drag.kind;
        drag.move_to(pos);
        let update = match press.contact {
            Contact::Face(hit) => {
                let within_slop = drag.distance() < DEFAULT_DRAG_SLOP;
                match phase {
                    C::Move if within_slop => return Update::consumed(),
                    C::Move => {
                        drag.kind.contact = Contact::Drag;
                        *feedback = BubbleFeedback::Grabbing;
                        return Update::intent(I::drag(press.id, C::Down, drag.origin, event.viewport))
                            .with_intent(I::drag(press.id, C::Move, pos, event.viewport));
                    }
                    _ => {
                        *feedback = BubbleFeedback::Remove(press.id);
                        let position = local(pos, press.center, press.scale);
                        let tap = phase == C::Up && within_slop && live.iter().find(|b| b.view.id == press.id)
                            .is_some_and(|b| b.view.accepts_face_tap(hit, position));
                        if tap { Update::intent(I::tap(press.id, position)) } else { Update::consumed() }
                    }
                }
            }
            Contact::Adjust(adjust) => {
                if phase == C::Move && matches!(adjust, BubbleAdjustment::Ring | BubbleAdjustment::Intensity) {
                    self.last_adjust_click.clear();
                }
                Update::intent(I::adjust(press.id, adjust, phase, local(pos, press.center, press.scale)))
            }
            Contact::Drag => Update::intent(I::drag(press.id, phase, pos, event.viewport)),
        };
        if phase == C::Move { return update; }
        if phase == C::Up && matches!(press.contact, Contact::Drag) {
            drag.release(pos, next_action_seq());
        } else {
            self.contact = None;
        }
        update.with_release()
    }
}
