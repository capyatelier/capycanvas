use accesskit::NodeId;
use ctk::{
    ContactGesture, DoubleClickTracker, GestureIntent, GestureOffers, Interaction, OptimisticDrag, PULL_OUT_THRESHOLD,
    PointerEvent, PointerPhase, PointerSource, Update,
};
use ctk::style::RetainedTweens;
use ctk_scene::Rect;
use layer_ui::{BubbleAdjustment, BubbleGrab, BubbleHit, BubbleKind, BubblePlacement, BubblePresentation, ContactPhase, FADED_BUBBLE, pinched_size};

use super::motion::BubbleMotions;
use super::{BubbleA11y, BubbleMotionFrame, BubblePart, BubbleVisualState, bubble_fade_transition, bubble_lift_transition};

pub trait BubbleBinding: Sized {
    fn tap(id: u32, local: [f32; 2]) -> Self;
    fn drag(grab: BubbleGrab, phase: ContactPhase, position: [f32; 2], viewport: [f32; 2]) -> Self;
    fn adjust(id: u32, part: BubbleAdjustment, phase: ContactPhase, local: [f32; 2]) -> Self;
    fn reset(id: u32, hit: BubbleHit, local: [f32; 2]) -> Option<Self>;
    fn resize(id: u32, scale: f32) -> Self;
    fn palette(id: u32, step: i32) -> Self;
}

#[derive(Clone, Copy, Debug)]
enum Contact { Face(BubbleHit), Drag, Rim, Adjust(BubbleHit, BubbleAdjustment), Button(BubblePart), Pair { spread: f32, pinch: Option<f32> } }
impl Contact {
    fn moves_bubble(self) -> bool { matches!(self, Self::Drag | Self::Pair { .. }) }
    fn pinch(self) -> f32 { if let Self::Pair { pinch: Some(pinch), .. } = self { pinch } else { 1. } }
}

#[derive(Clone, Copy, Debug)]
struct BubblePress { id: u32, center: [f32; 2], scale: f32, contact: Contact }

fn local(position: [f32; 2], center: [f32; 2], scale: f32) -> [f32; 2] {
    std::array::from_fn(|i| (position[i] - center[i]) / scale)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BubbleFeedback { #[default] None, BeginFace(u32), Remove(u32), Grabbing, Palettes(u32) }

pub struct BubbleDown<'a> {
    pub part: BubblePart,
    pub face: Rect,
    pub presented: &'a BubblePresentation,
}

#[derive(Clone, Debug, Default)]
pub struct BubbleInteraction {
    contact: Option<OptimisticDrag<BubblePress>>,
    lift: RetainedTweens<u32, f32>,
    fade: RetainedTweens<u32, f32>,
    motion: BubbleMotions,
    last_adjust_click: DoubleClickTracker<BubblePart>,
    acked: u64,
}

fn pair_spread([a, b]: [[f32; 2]; 2]) -> f32 { (a[0] - b[0]).hypot(a[1] - b[1]).max(1.) }
fn pair_center([a, b]: [[f32; 2]; 2]) -> [f32; 2] { [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5] }

impl BubbleInteraction {
    pub fn gesture_offers(bubble: &BubblePresentation, source: PointerSource) -> Option<GestureOffers> {
        use GestureOffers as G;
        let single = G::TAP | G::DRAG | G::HOLD_DRAG;
        match source {
            PointerSource::Touch { .. } if bubble.view.kind == BubbleKind::Color => Some(single | G::TRANSFORM | G::MULTI_TAP),
            PointerSource::Touch { .. } => Some(single | G::TRANSFORM),
            PointerSource::Pen { .. } => Some(single),
            PointerSource::Mouse { .. } => None,
        }
    }

    pub fn has_active_interaction(&self) -> bool { self.contact.as_ref().is_some_and(|drag| !drag.is_released()) }
    pub fn reconcile(&mut self, acked: u64) -> bool {
        self.acked = self.acked.max(acked);
        OptimisticDrag::reconcile(&mut self.contact, self.acked)
    }

    fn shown_press(&self, id: u32, acked: u64) -> Option<&OptimisticDrag<BubblePress>> {
        self.contact.as_ref().filter(|drag| drag.kind.id == id && !drag.is_acknowledged(acked.max(self.acked)))
    }

    fn project(&self, mut placement: BubblePlacement, acked: u64) -> BubblePlacement {
        if let Some(drag) = self.shown_press(placement.id, acked) && drag.kind.contact.moves_bubble() {
            let delta = drag.delta();
            placement.center = std::array::from_fn(|i| drag.kind.center[i] + delta[i]);
            placement.lifted = !drag.is_released();
        }
        placement
    }

    pub fn placement_for(&self, id: u32, placements: &[BubblePlacement], acked: u64) -> BubblePlacement {
        self.project(placements.iter().find(|p| p.id == id).copied().unwrap_or(BubblePlacement {
            id, center: crate::metrics::bubble::FALLBACK_CENTER, lifted: false, homing: false,
        }), acked)
    }

    pub fn step_layout_motion(&mut self, bubbles: &[BubblePresentation], placements: &[BubblePlacement], acked: u64, faded: &[u32], now_ns: u64, reduced: bool) {
        let turning = self.contact.as_ref().filter(|d| matches!(d.kind.contact, Contact::Adjust(_, BubbleAdjustment::Beads))).map(|d| d.kind.id);
        self.motion.step(bubbles, turning, now_ns, reduced);
        let live = |id: &u32| placements.iter().any(|p| p.id == *id);
        self.lift.retain(live);
        self.fade.retain(live);
        for &p in placements {
            let target = self.project(p, acked).lift_scale();
            self.lift.set_target(p.id, target, target, bubble_lift_transition(), now_ns, reduced);
            let fading = faded.contains(&p.id);
            self.fade.set_target(p.id, if fading { FADED_BUBBLE } else { 1. }, 1., bubble_fade_transition(!fading), now_ns, reduced);
        }
        self.lift.step(now_ns);
        self.fade.step(now_ns);
    }
    pub fn has_layout_motion(&self) -> bool { self.motion_ids().next().is_some() }
    pub fn motion_ids(&self) -> impl Iterator<Item=u32> + '_ { self.lift.active().chain(self.fade.active()).copied().chain(self.motion.active()) }
    pub fn motion_frame<'a>(&'a self, bubble: &'a BubblePresentation) -> BubbleMotionFrame<'a> { self.motion.frame(bubble) }

    pub fn visual_state(&self, id: u32, placements: &[BubblePlacement], acked: u64, ids: BubbleA11y,
        mut probe: impl FnMut(BubblePart, NodeId) -> Interaction,
    ) -> BubbleVisualState {
        let p = self.placement_for(id, placements, acked);
        let press = self.shown_press(id, acked).map(|drag| drag.kind.contact);
        let held = press.and_then(|contact| match contact { Contact::Face(hit) => Some(hit), _ => None });
        let (opacity, face_in) = (self.fade.sample(&id, 1.), self.motion.face(id));
        let mut state_of = |part: BubblePart, node| {
            let state = probe(part, node);
            if p.lifted || held.is_some() {
                state.with(Interaction::HOVER, false).with(Interaction::PRESSED, !p.lifted && held == Some(part.hit()))
            } else { state }
        };
        BubbleVisualState {
            face: state_of(BubblePart::Face { id }, ids.root),
            history_halves: [0, 1].map(|index| state_of(BubblePart::HistoryHalf { id, index }, ids.half(index))),
            lifted: p.lifted, homing: p.homing,
            lift_scale: self.lift.sample(&id, p.lift_scale()) * press.map_or(1., Contact::pinch) * (0.6 + 0.4 * face_in),
            opacity: opacity * face_in, targetable: self.fade.target(&id).is_none_or(|target| target >= 1.) && opacity > FADED_BUBBLE,
        }
    }

    pub fn contact_gesture<I: BubbleBinding, T, K>(&mut self, gesture: &ContactGesture<'_, T, K>, down: BubbleDown<'_>,
        viewport: [f32; 2], history: impl FnOnce(u8) -> Option<I>, next_action_seq: impl FnOnce() -> u64,
    ) -> Update<I> {
        use ContactPhase as C;
        let id = down.part.id();
        match (gesture.intent, gesture.phase) {
            (GestureIntent::Tap(fingers), PointerPhase::Up) => return history(fingers).map_or_else(Update::consumed, Update::intent),
            (GestureIntent::Transform, _) => {}
            _ => return Update::consumed(),
        }
        let mut update = Update::consumed();
        if gesture.first && let Some(pair) = gesture.pair {
            let (center, scale) = super::bubble_pose(down.face, down.presented);
            let pinch = (down.presented.view.kind == BubbleKind::Color).then_some(1.);
            let origin = pair_center(pair.origins);
            let press = BubblePress { id, center, scale, contact: Contact::Pair { spread: pair_spread(pair.origins), pinch } };
            self.contact = Some(OptimisticDrag::start(press, origin));
            update = Update::intent(I::drag(BubbleGrab::Bubble { id }, C::Down, origin, viewport));
        }
        let Some(drag) = self.contact.as_mut().filter(|d| d.kind.id == id && !d.is_released() && d.kind.contact.moves_bubble()) else {
            return update;
        };
        if let Some(pair) = gesture.pair {
            drag.move_to(pair_center(pair.current));
            if let Contact::Pair { spread, pinch: Some(pinch) } = &mut drag.kind.contact {
                let size = down.presented.view.diameter.max(1.);
                *pinch = pinched_size(size, pair_spread(pair.current) / *spread) / size;
            }
        }
        let at = drag.current;
        match gesture.phase {
            PointerPhase::Move => update.with_intent(I::drag(BubbleGrab::Bubble { id }, C::Move, at, viewport)),
            PointerPhase::Up => {
                let scale = drag.kind.contact.pinch();
                let resized = (scale - 1.).abs() > 0.01;
                drag.release(at, next_action_seq() + u64::from(resized));
                let update = update.with_intent(I::drag(BubbleGrab::Bubble { id }, C::Up, at, viewport));
                if resized { update.with_intent(I::resize(id, scale)) } else { update }
            }
            _ => {
                self.contact = None;
                update.with_intent(I::drag(BubbleGrab::Bubble { id }, C::Cancel, at, viewport))
            }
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
            } else if hit == BubbleHit::Pill {
                (Contact::Button(part), Update::consumed())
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
                (Contact::Adjust(hit, adjust), Update::intent(I::adjust(id, adjust, C::Down, local)))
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
                let within_slop = drag.distance() < PULL_OUT_THRESHOLD;
                match phase {
                    C::Move if within_slop => return Update::consumed(),
                    C::Move => {
                        drag.kind.contact = Contact::Drag;
                        *feedback = BubbleFeedback::Grabbing;
                        let grab = BubbleGrab::Bubble { id: press.id };
                        return Update::intent(I::drag(grab, C::Down, drag.origin, event.viewport))
                            .with_intent(I::drag(grab, C::Move, pos, event.viewport));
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
            Contact::Adjust(hit, adjust) => {
                let position = local(pos, press.center, press.scale);
                if phase == C::Move && live.iter().find(|b| b.view.id == press.id).is_some_and(|b| b.view.lifts_out(hit, position)) {
                    drag.kind.contact = Contact::Rim;
                    *feedback = BubbleFeedback::Grabbing;
                    return Update::intent(I::drag(BubbleGrab::Rim { id: press.id }, C::Down, pos, event.viewport));
                }
                if phase == C::Move && matches!(adjust, BubbleAdjustment::Ring | BubbleAdjustment::Intensity) {
                    self.last_adjust_click.clear();
                }
                Update::intent(I::adjust(press.id, adjust, phase, position))
            }
            Contact::Drag => Update::intent(I::drag(BubbleGrab::Bubble { id: press.id }, phase, pos, event.viewport)),
            Contact::Rim => Update::intent(I::drag(BubbleGrab::Rim { id: press.id }, phase, pos, event.viewport)),
            Contact::Button(part) => match (phase, part) {
                (C::Move, _) => return Update::consumed(),
                (C::Up, BubblePart::PaletteStep { id, step }) if drag.distance() < PULL_OUT_THRESHOLD => Update::intent(I::palette(id, step)),
                (C::Up, BubblePart::PaletteMenu { id }) if drag.distance() < PULL_OUT_THRESHOLD => {
                    *feedback = BubbleFeedback::Palettes(id);
                    Update::consumed()
                }
                _ => Update::consumed(),
            },
            Contact::Pair { .. } => return Update::consumed(),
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
