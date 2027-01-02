use accesskit::NodeId;
use ctk::{
    ContactGesture, DirectDrag, DirectGlides, GestureIntent, GestureOffers, GlideSpec, Interaction,
    PointerEvent, PointerPhase, PointerSource, PressId, PressMap, PullDragStep, PullOut, PullStep,
    Update,
};
use ctk::style::RetainedTweens;
use ctk_scene::Rect;
use layer_ui::{
    BUBBLE_GLIDE_DECELERATION, BUBBLE_GLIDE_MAX_SPEED, BUBBLE_GLIDE_REBOUND, BUBBLE_GLIDE_STOP_SPEED, Bounds,
    BubbleAdjustment, BubbleGrab, BubbleHit, BubbleKind, BubblePlacement, BubblePresentation, ContactPhase,
    DropSurface, FADED_BUBBLE, pinched_size,
};

use super::motion::BubbleMotions;
use super::{BubbleA11y, BubbleMotionFrame, BubblePart, BubbleVisualState, bubble_fade_transition, bubble_lift_transition};

pub trait BubbleBinding: Sized {
    fn tap(id: u32, local: [f32; 2]) -> Self;
    fn drag(grab: BubbleGrab, phase: ContactPhase, position: [f32; 2], viewport: [f32; 2], velocity: Option<[f32; 2]>, drop_under: DropSurface) -> Self;
    fn adjust(id: u32, part: BubbleAdjustment, phase: ContactPhase, local: [f32; 2], contact: Option<layer_ui::ContactId>) -> Self;
    fn cancel_then(contact: Option<layer_ui::ContactId>, then: Self) -> Self;
    fn reset(id: u32, hit: BubbleHit, local: [f32; 2]) -> Option<Self>;
    fn resize(id: u32, scale: f32) -> Self;
    fn palette(id: u32, step: i32) -> Self;
}

const WHEEL_CATCH_UP_DECAY: f32 = 0.9;
const WHEEL_CATCH_UP_STEP_NS: f32 = 4_166_667.0;
const WHEEL_CATCH_UP_STOP: f32 = 0.5;
const WHEEL_RELEASE_SPRING: ctk::SpringParams = ctk::SpringParams::new(1.0, 1.0, 300.0);

#[derive(Clone, Copy, Debug)]
enum Contact {
    Face(BubbleHit),
    Drag,
    Wheel { gap: [f32; 2], at_ns: u64 },
    Adjust(BubblePart, BubbleAdjustment, Option<[f32; 2]>),
    Button(BubblePart),
    Pair { spread: f32, pinch: Option<(f32, f32)> },
}
impl Contact {
    fn moves_bubble(self) -> bool { matches!(self, Self::Drag | Self::Wheel { .. } | Self::Pair { .. }) }
    fn pinch(self) -> Option<(f32, f32)> { if let Self::Pair { pinch, .. } = self { pinch } else { None } }
}

#[derive(Clone, Copy, Debug)]
struct BubblePress { id: Option<u32>, center: [f32; 2], scale: f32, contact: Contact }

#[derive(Clone, Debug)]
struct BubblePull {
    grab: BubbleGrab,
    pull: PullOut,
    drag: DirectDrag<Option<u32>>,
    known: Vec<(u32, [f32; 2])>,
}

#[derive(Clone, Debug, Default)]
struct GlideMeta {
    homing: bool,
    pull_known: Vec<(u32, [f32; 2])>,
}

pub fn bubble_glide_spec(presented: Option<&BubblePresentation>, area: Option<Bounds>) -> GlideSpec {
    GlideSpec {
        bounds: presented.zip(area).map(|(b, a)| b.center_bounds(a)),
        deceleration: BUBBLE_GLIDE_DECELERATION, max_speed: BUBBLE_GLIDE_MAX_SPEED,
        stop_speed: BUBBLE_GLIDE_STOP_SPEED, rebound: BUBBLE_GLIDE_REBOUND,
    }
}

fn local(position: [f32; 2], center: [f32; 2], scale: f32) -> [f32; 2] { std::array::from_fn(|i| (position[i] - center[i]) / scale) }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BubbleFeedback { #[default] None, Grabbing, Palettes(u32) }

pub struct BubbleDown<'a> { pub part: BubblePart, pub face: Rect, pub presented: &'a BubblePresentation }

pub struct BubbleDropHooks<'a, D, N> {
    pub placements: &'a [BubblePlacement],
    pub drop_at: D,
    pub next_action_seq: N,
}

#[derive(Clone, Debug, Default)]
pub struct BubbleInteraction {
    contacts: PressMap<DirectDrag<BubblePress>>,
    pulls: PressMap<BubblePull>,
    pair: Option<DirectDrag<BubblePress>>,
    glides: DirectGlides<Option<u32>, GlideMeta>,
    lift: RetainedTweens<u32, f32>,
    fade: RetainedTweens<u32, f32>,
    motion: BubbleMotions,
    released_pinch: Option<(u32, f32, u64)>,
    acked: u64, now_ns: u64, work_area: Option<Bounds>, reduced: bool,
}

fn pair_spread([a, b]: [[f32; 2]; 2]) -> f32 { (a[0] - b[0]).hypot(a[1] - b[1]).max(1.) }
fn pair_center([a, b]: [[f32; 2]; 2]) -> [f32; 2] { [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5] }
fn raw_placement(id: u32, placements: &[BubblePlacement]) -> BubblePlacement {
    placements.iter().find(|p| p.id == id).copied().unwrap_or(BubblePlacement {
        id, center: crate::metrics::bubble::FALLBACK_CENTER, lifted: false, homing: false, displaced: false,
    })
}

impl BubbleInteraction {
    pub fn gesture_offers(down: BubbleDown<'_>, source: PointerSource, pos: [f32; 2]) -> ctk::LeafOffers {
        use GestureOffers as G;
        let hit = down.part.hit();
        let chords = if down.presented.view.kind == BubbleKind::Color {
            G::TRANSFORM | G::MULTI_TAP
        } else {
            G::TRANSFORM
        };
        let gestures = match source {
            PointerSource::Mouse { .. } => None,
            _ if matches!(hit, BubbleHit::Bead | BubbleHit::Item(_) | BubbleHit::Pill) => Some(crate::drag_roles::direct_press() | chords),
            _ if hit.adjusts() => Some(G::direct_surface() | chords),
            _ => Some(crate::drag_roles::sheet_grip() | G::HOLD_DRAG | chords),
        };
        let (center, scale) = super::bubble_pose(down.face, down.presented);
        let tap = (hit.adjusts() && hit.reset_action(down.part.id(), local(pos, center, scale)).is_some())
            .then_some(ctk::TapBinding::CONTROL);
        ctk::LeafOffers { gestures, tap, drag_keeps: None }
    }

    fn all_drags(&self) -> impl Iterator<Item = &DirectDrag<BubblePress>> {
        self.contacts.values().chain(self.pair.iter())
    }

    pub fn has_active_interaction(&self) -> bool {
        self.all_drags().any(DirectDrag::is_held) || self.pulls.values().any(|p| p.drag.is_held())
    }
    pub fn set_work_area(&mut self, area: Option<Bounds>) { self.work_area = area; }
    pub fn is_pulling(&self) -> bool {
        self.pulls.values().any(|p| p.drag.is_held() && p.pull.is_pulled())
    }
    pub fn is_dragging_bubble(&self) -> bool {
        self.all_drags().any(|d| d.is_held() && d.payload.contact.moves_bubble()) || self.is_pulling()
    }
    pub fn has_pull(&self, event: &PointerEvent, pred: impl FnOnce(BubbleGrab) -> bool) -> bool {
        self.pulls.resolve(event)
            .and_then(|press| self.pulls.get(press))
            .is_some_and(|entry| pred(entry.grab))
    }
    pub fn pulled_grab(&self) -> Option<BubbleGrab> {
        self.pulls.values().find_map(|p| (p.drag.is_held() && p.drag.payload.is_none() && p.pull.is_pulled()).then_some(p.grab))
    }

    pub fn press_pull(&mut self, grab: BubbleGrab, event: &PointerEvent, source: Rect) -> PressId {
        self.now_ns = event.now_ns;
        let press = event.press_or_alloc();
        self.pulls.retain_live(event);
        let drag = DirectDrag::press(None, event.pos, event.pos, Some(event.source), event.device_ns, event.now_ns);
        self.pulls.insert(press, BubblePull { grab, pull: PullOut::press(event, source), drag, known: Vec::new() });
        press
    }
    pub fn cancel_pull(&mut self, press: PressId) {
        let _ = self.pulls.take(press);
    }
    pub fn cancel_pull_intent<I: BubbleBinding>(&mut self, press: PressId, position: [f32; 2], viewport: [f32; 2]) -> Option<I> {
        let entry = self.pulls.take(press)?;
        entry.pull.is_pulled().then(|| I::drag(entry.grab, ContactPhase::Cancel, position, viewport, None, DropSurface::Canvas))
    }
    pub fn track_pull<I: BubbleBinding>(
        &mut self, event: &PointerEvent, live: &[BubblePresentation], placements: &[BubblePlacement],
        drop_at: impl Fn([f32; 2], Option<u32>) -> DropSurface, next_action_seq: impl FnOnce() -> u64,
    ) -> (PullStep, Update<I>) {
        self.now_ns = event.now_ns;
        let Some(press) = self.pulls.resolve(event) else { return (PullStep::Cancelled, Update::consumed()) };
        let Some(mut entry) = self.pulls.take(press) else { return (PullStep::Cancelled, Update::consumed()) };
        let can_pull = !self.is_dragging_bubble();
        let id = entry.drag.payload;
        let grab = entry.grab;
        let spec = bubble_glide_spec(id.and_then(|id| live.iter().find(|b| b.view.id == id)), self.work_area);
        let homing = self.is_homing(id, event.pos, placements);
        let step = entry.drag.track_pull(&mut entry.pull, event, &spec, self.reduced || homing, can_pull, next_action_seq);
        let action = |phase, velocity| {
            let under = if phase == ContactPhase::Cancel { DropSurface::Canvas } else { drop_at(event.pos, id) };
            I::drag(grab, phase, event.pos, event.viewport, velocity, under)
        };
        match step {
            PullDragStep::Pending => { self.pulls.insert(press, entry); (PullStep::Pending, Update::consumed()) }
            PullDragStep::Pulled => {
                entry.known = placements.iter().map(|p| (p.id, p.center)).collect();
                self.pulls.insert(press, entry);
                (PullStep::Pulled, Update::intent(action(ContactPhase::Down, None)).with_intent(action(ContactPhase::Move, None)).with_capture().with_rebuild())
            }
            PullDragStep::Following => { self.pulls.insert(press, entry); (PullStep::Following, Update::intent(action(ContactPhase::Move, None)).with_rebuild()) }
            PullDragStep::Released(h) => {
                self.push_glide(entry.drag, GlideMeta { homing, pull_known: entry.known });
                (PullStep::Released, Update::intent(action(ContactPhase::Up, Some(h.velocity))).with_release().with_rebuild())
            }
            PullDragStep::Cancelled { pulled } => (PullStep::Cancelled, if pulled { Update::intent(action(ContactPhase::Cancel, None)).with_rebuild() } else { Update::consumed() }.with_release()),
            PullDragStep::Clicked => (PullStep::Clicked, Update::consumed().with_release()),
        }
    }
    fn is_homing(&self, id: Option<u32>, pos: [f32; 2], placements: &[BubblePlacement]) -> bool {
        id.is_some_and(|id| placements.iter().any(|p| p.id == id && p.homing)) || self.work_area.is_some_and(|area| !area.contains(pos[0], pos[1]))
    }
    fn push_glide(&mut self, drag: DirectDrag<Option<u32>>, meta: GlideMeta) {
        if let Some(id) = drag.payload { self.glides.retain(|key| *key != Some(id)); }
        self.glides.push(drag, meta);
    }
    fn wheel_gap(&self, contact: Contact, now_ns: u64) -> Option<[f32; 2]> {
        if self.reduced {
            return None;
        }
        let Contact::Wheel { gap, at_ns } = contact else { return None };
        let scale = WHEEL_CATCH_UP_DECAY.powf(now_ns.saturating_sub(at_ns) as f32 / WHEEL_CATCH_UP_STEP_NS);
        let remaining = [gap[0] * scale, gap[1] * scale];
        (remaining[0].hypot(remaining[1]) >= WHEEL_CATCH_UP_STOP).then_some(remaining)
    }
    fn drawn_center(&self, drag: &DirectDrag<BubblePress>, now_ns: u64) -> ([f32; 2], bool) {
        let target = drag.position(now_ns);
        match self.wheel_gap(drag.payload.contact, now_ns) {
            Some(gap) => ([target[0] + gap[0], target[1] + gap[1]], true),
            None => (target, false),
        }
    }
    fn finish_drag(&mut self, mut finished: DirectDrag<BubblePress>, point: [f32; 2], spec: &GlideSpec, (device_ns, now_ns): (u64, u64), placements: &[BubblePlacement], ack_floor: u64) -> [f32; 2] {
        let homing = self.is_homing(finished.payload.id, point, placements);
        let (from, catching) = self.drawn_center(&finished, now_ns);
        let handoff = finished.release_at(Some(point), spec, device_ns, now_ns, self.reduced || homing, ack_floor);
        if catching && !homing {
            let from_shown = ctk::ReleaseHandoff { from, velocity: handoff.velocity, start_ns: now_ns };
            finished.spring_into(from_shown, finished.target(), WHEEL_RELEASE_SPRING, false, ack_floor);
        }
        self.push_glide(finished.map_payload(|p| p.id), GlideMeta { homing, pull_known: Vec::new() });
        handoff.velocity
    }
    fn resolve_pull_id(known: &[(u32, [f32; 2])], placements: &[BubblePlacement], settled: bool) -> Option<u32> {
        placements.iter().find(|p| p.lifted).map(|p| p.id).or_else(|| settled.then(||
            placements.iter().find(|p| !known.iter().any(|(id, _)| *id == p.id))
                .or_else(|| placements.iter().find(|p| known.iter().any(|(id, c)| *id == p.id && *c != p.center))).map(|p| p.id)
        ).flatten())
    }
    fn bind_pull_ids(&mut self, placements: &[BubblePlacement]) {
        let mut bound = None;
        for entry in self.pulls.values_mut() {
            if entry.drag.payload.is_none() && entry.pull.is_pulled() {
                if let Some(id) = Self::resolve_pull_id(&entry.known, placements, false) {
                    entry.drag.payload = Some(id);
                    entry.known.clear();
                    bound = Some(id);
                }
                break;
            }
        }
        if let Some(id) = bound {
            self.glides.retain(|key| *key != Some(id));
        }
        self.glides.for_each_mut(|key, meta| {
            if key.is_none() && let Some(id) = Self::resolve_pull_id(&meta.pull_known, placements, true) {
                *key = Some(id);
                meta.pull_known.clear();
            }
        });
    }
    pub fn reconcile(&mut self, acked: u64) -> bool {
        let acked = self.acked.max(acked);
        self.acked = acked;
        let contacts_before = self.contacts.len();
        self.contacts.retain(|_, drag| !drag.can_retire(self.now_ns, acked));
        let pulls_before = self.pulls.len();
        self.pulls.retain(|_, entry| !entry.drag.can_retire(self.now_ns, acked));
        let retired = self.contacts.len() != contacts_before || self.pulls.len() != pulls_before;
        retired
            | DirectDrag::reconcile_slot(&mut self.pair, self.now_ns, acked)
            | self.glides.reconcile(acked)
            | self.released_pinch.take_if(|&mut (_, _, floor)| acked >= floor).is_some()
    }
    fn preview_diameter(&self, id: u32, press: Option<Contact>) -> Option<f32> {
        press.and_then(Contact::pinch).map(|(_, diameter)| diameter)
            .or_else(|| self.released_pinch.filter(|&(held, _, floor)| held == id && self.acked < floor).map(|(_, diameter, _)| diameter))
    }
    fn active_press(&self, placement: BubblePlacement) -> Option<&DirectDrag<BubblePress>> {
        self.all_drags().find(|d| d.payload.id == Some(placement.id))
    }
    fn project(&self, mut placement: BubblePlacement) -> BubblePlacement {
        if let Some(drag) = self.active_press(placement) && drag.payload.contact.moves_bubble() {
            (placement.center, placement.lifted) = (self.drawn_center(drag, self.now_ns).0, drag.is_held());
        } else if let Some(entry) = self.pulls.values().find(|p| {
            p.pull.is_pulled() && (p.drag.payload == Some(placement.id) || (p.drag.payload.is_none() && placement.lifted))
        }) {
            (placement.center, placement.lifted) = (entry.drag.position(self.now_ns), entry.drag.is_held());
        } else if let Some((drag, meta)) = self.glides.find(|key| *key == Some(placement.id)) {
            (placement.center, placement.lifted, placement.homing) = (drag.position(self.now_ns), false, meta.homing);
        }
        placement
    }
    pub fn placement_for(&self, id: u32, placements: &[BubblePlacement]) -> BubblePlacement { self.project(raw_placement(id, placements)) }

    pub fn step_layout_motion(&mut self, bubbles: &[BubblePresentation], placements: &[BubblePlacement], acked: u64, faded: &[u32], now_ns: u64, reduced: bool) {
        (self.now_ns, self.acked, self.reduced) = (now_ns, self.acked.max(acked), reduced);
        self.bind_pull_ids(placements);
        self.glides.step(now_ns, acked, reduced, |key| {
            (*key).and_then(|id| placements.iter().find(|p| p.id == id).map(|p| (p.center, p.displaced)))
        });
        let turning = self.contacts.values()
            .find(|d| matches!(d.payload.contact, Contact::Adjust(_, BubbleAdjustment::Beads, _)))
            .and_then(|d| d.payload.id);
        self.motion.step(bubbles, turning, now_ns, reduced);
        let live = |id: &u32| placements.iter().any(|p| p.id == *id);
        self.lift.retain(live); self.fade.retain(live);
        for &p in placements {
            let target = if self.project(p).lifted { super::BUBBLE_LIFTED_SCALE } else { 1.0 };
            self.lift.set_target(p.id, target, target, bubble_lift_transition(), now_ns, reduced);
            let fading = faded.contains(&p.id);
            self.fade.set_target(p.id, if fading { FADED_BUBBLE } else { 1. }, 1., bubble_fade_transition(!fading), now_ns, reduced);
        }
        self.lift.step(now_ns); self.fade.step(now_ns);
    }

    pub fn has_layout_motion(&self) -> bool { self.motion_ids().next().is_some() || self.glides.is_settling(self.now_ns) }
    pub fn motion_ids(&self) -> impl Iterator<Item=u32> + '_ {
        self.lift.active().chain(self.fade.active()).copied().chain(self.motion.active())
            .chain(self.glides.settling_keys(self.now_ns).filter_map(|id| *id))
            .chain(self.contacts.values().filter_map(|d| self.drawn_center(d, self.now_ns).1.then_some(d.payload.id).flatten()))
    }
    pub fn card_content_moving(&self, id: u32, placements: &[BubblePlacement], splice_moved: bool) -> bool {
        let p = self.placement_for(id, placements);
        p.lifted || p.homing || p.displaced || splice_moved || self.motion_ids().any(|m| m == id)
    }
    pub fn motion_frame<'a>(&'a self, bubble: &'a BubblePresentation) -> BubbleMotionFrame<'a> { self.motion.frame(bubble) }

    pub fn visual_state(&self, id: u32, placements: &[BubblePlacement], ids: BubbleA11y,
        mut probe: impl FnMut(BubblePart, NodeId) -> Interaction,
    ) -> BubbleVisualState {
        let raw = raw_placement(id, placements);
        let (p, press) = (self.project(raw), self.active_press(raw).map(|d| d.payload.contact));
        let held = press.and_then(|c| match c { Contact::Face(hit) => Some(hit), _ => None });
        let (opacity, face_in) = (self.fade.sample(&id, 1.), self.motion.face(id));
        let mut state_of = |part: BubblePart, node| {
            let state = probe(part, node);
            if p.lifted || held.is_some() { state.with(Interaction::HOVER, false).with(Interaction::PRESSED, !p.lifted && held == Some(part.hit())) } else { state }
        };
        BubbleVisualState {
            face: state_of(BubblePart::Face { id }, ids.root),
            history_halves: [0, 1].map(|index| state_of(BubblePart::HistoryHalf { id, index }, ids.half(index))),
            lifted: p.lifted, homing: p.homing,
            lift_scale: self.lift.sample(&id, if p.lifted { super::BUBBLE_LIFTED_SCALE } else { 1.0 }) * (0.6 + 0.4 * face_in),
            diameter: self.preview_diameter(id, press),
            opacity: opacity * face_in, targetable: self.fade.target(&id).is_none_or(|target| target >= 1.) && opacity > FADED_BUBBLE,
        }
    }

    pub fn contact_gesture<I: BubbleBinding, T, K, D, N>(
        &mut self,
        gesture: &ContactGesture<'_, T, K>,
        down: BubbleDown<'_>,
        viewport: [f32; 2],
        history: impl FnOnce(u8) -> Option<I>,
        hooks: BubbleDropHooks<'_, D, N>,
    ) -> Update<I>
    where
        D: Fn([f32; 2], Option<u32>) -> DropSurface,
        N: FnOnce() -> u64,
    {
        let BubbleDropHooks { placements, drop_at, next_action_seq } = hooks;
        use ContactPhase as C;
        let id = down.part.id();
        match (gesture.intent, gesture.phase) {
            (GestureIntent::Tap(fingers), PointerPhase::Up) => return history(fingers).map_or_else(Update::consumed, Update::intent),
            (GestureIntent::Transform, _) => {}
            _ => return Update::consumed(),
        }
        self.now_ns = gesture.now_ns;
        let spec = bubble_glide_spec(Some(down.presented), self.work_area);
        let mut update = Update::consumed();
        if gesture.first && let Some(pair) = gesture.pair && !self.is_dragging_bubble() {
            let (center, scale) = super::bubble_pose(down.face, down.presented);
            let size = down.presented.view.diameter.max(1.);
            let (pinch, origin) = ((down.presented.view.kind == BubbleKind::Color).then_some((size, size)), pair_center(pair.origins));
            self.glides.retain(|key| *key != Some(id));
            let press = BubblePress { id: Some(id), center, scale, contact: Contact::Pair { spread: pair_spread(pair.origins), pinch } };
            self.pair = Some(DirectDrag::start(press, origin, center, None, gesture.device_ns, gesture.now_ns));
            update = Update::intent(I::drag(BubbleGrab::Bubble { id }, C::Down, origin, viewport, None, drop_at(origin, Some(id)))).with_rebuild();
        }
        let Some(drag) = self.pair.as_mut().filter(|d| d.payload.id == Some(id) && d.is_held() && d.payload.contact.moves_bubble()) else { return update };
        let point = if let Some(pair) = gesture.pair {
            if let Contact::Pair { spread, pinch: Some((start, target)) } = &mut drag.payload.contact {
                *target = pinched_size(*start, pair_spread(pair.current) / *spread);
            }
            pair_center(pair.current)
        } else { drag.current() };
        match gesture.phase {
            PointerPhase::Move => {
                drag.move_to(point, &spec, gesture.device_ns, gesture.now_ns);
                update.with_intent(I::drag(BubbleGrab::Bubble { id }, C::Move, point, viewport, None, drop_at(point, Some(id)))).with_rebuild()
            }
            PointerPhase::Up => {
                let resize = drag.payload.contact.pinch().and_then(|(start, target)| {
                    let scale = target / start;
                    ((scale - 1.).abs() > 0.01).then_some((target, scale))
                });
                let floor = next_action_seq() + 1 + u64::from(resize.is_some());
                if let Some((diameter, _)) = resize { self.released_pinch = Some((id, diameter, floor)); }
                let finished = self.pair.take().unwrap();
                let velocity = self.finish_drag(finished, point, &spec, (gesture.device_ns, gesture.now_ns), placements, floor);
                let update = update.with_intent(I::drag(BubbleGrab::Bubble { id }, C::Up, point, viewport, Some(velocity), drop_at(point, Some(id)))).with_rebuild();
                if let Some((_, scale)) = resize { update.with_intent(I::resize(id, scale)) } else { update }
            }
            _ => { self.pair = None; update.with_intent(I::drag(BubbleGrab::Bubble { id }, C::Cancel, point, viewport, None, DropSurface::Canvas)).with_rebuild() }
        }
    }

    pub fn handle_pointer<I: BubbleBinding, D, N, A>(
        &mut self,
        event: &PointerEvent,
        down: Option<BubbleDown<'_>>,
        live: &[BubblePresentation],
        hooks: BubbleDropHooks<'_, D, N>,
        mut adjust_contact: A,
        feedback: &mut BubbleFeedback,
    ) -> Update<I>
    where
        D: Fn([f32; 2], Option<u32>) -> DropSurface,
        N: FnOnce() -> u64,
        A: FnMut(PressId, BubbleAdjustment, ContactPhase) -> Option<Option<layer_ui::ContactId>>,
    {
        let BubbleDropHooks { placements, drop_at, next_action_seq } = hooks;
        use ContactPhase as C;
        self.now_ns = event.now_ns;
        let pos = event.pos;
        if event.phase == PointerPhase::Down {
            if self.pair.as_ref().is_some_and(DirectDrag::is_held) {
                return Update::consumed();
            }
            let Some(BubbleDown { part, face, presented }) = down else { return Update::ignored(); };
            if matches!(part, BubblePart::SurfaceBody { .. }) {
                return Update::consumed();
            }
            let (id, hit) = (part.id(), part.hit());
            let incoming_adjust = matches!(part, BubblePart::Ring { .. } | BubblePart::Wheel { .. } | BubblePart::Intensity { .. });
            let blocked = self.contacts.iter().any(|(p, d)| {
                d.is_held() && event.yields_to(p) && match d.payload.contact {
                    Contact::Adjust(existing, _, _) if incoming_adjust => existing == part,
                    _ => true,
                }
            });
            if blocked {
                return Update::consumed();
            }
            self.contacts.retain(|p, d| {
                if !d.is_held() {
                    d.payload.id != Some(id) || incoming_adjust
                } else {
                    p.source != event.source
                        && (event.press_id().is_none() || event.yields_to(p))
                }
            });
            self.glides.retain(|key| *key != Some(id));
            let (center, scale) = super::bubble_pose(face, presented);
            let local = local(pos, center, scale);
            let press = event.press_or_alloc();
            let (contact, update) = if hit.face_contact() {
                (Contact::Face(hit), Update::consumed())
            } else if hit == BubbleHit::Pill {
                (Contact::Button(part), Update::consumed())
            } else {
                let wheel = if hit == BubbleHit::Wheel {
                    let Some((layout, colors)) = presented.view.color.zip(presented.wheel.as_ref()) else { return Update::ignored(); };
                    layout.wheel_hit(local, colors.shape)
                } else { None };
                let Some(adjust) = BubbleAdjustment::for_hit(hit, wheel, crate::pointer_kind(event.source)) else {
                    return Update::consumed();
                };
                if event.is_double_click() && let Some(reset_intent) = I::reset(id, hit, local) {
                    return Update::intent(reset_intent);
                }
                let reset_at = I::reset(id, hit, local).map(|_| local);
                let update = match adjust_contact(press, adjust, C::Down) {
                    Some(contact) => Update::intent(I::adjust(id, adjust, C::Down, local, contact)),
                    None => Update::consumed(),
                };
                (Contact::Adjust(part, adjust, reset_at), update)
            };
            self.contacts.insert(press, DirectDrag::press(BubblePress { id: Some(id), center, scale, contact }, pos, center, Some(event.source), event.device_ns, event.now_ns));
            return update.with_capture();
        }
        let Some(press_id) = self.contacts.resolve(event) else { return Update::ignored(); };
        let moving = self.is_dragging_bubble();
        let Some(drag) = self.contacts.get_mut(press_id).filter(|d| d.is_held()) else { return Update::ignored(); };
        let Some(id) = drag.payload.id else { return Update::ignored(); };
        let phase = match event.phase { PointerPhase::Move => C::Move, PointerPhase::Up => C::Up, _ => C::Cancel };
        let (press, origin, presented) = (drag.payload, drag.origin(), live.iter().find(|b| b.view.id == id));
        let spec = bubble_glide_spec(presented, self.work_area);
        let past_slop = event.moved_past(origin);
        let tap_ok = phase == C::Up && !past_slop && event.activation().is_some();
        let update = match press.contact {
            Contact::Face(hit) => match phase {
                C::Move if !past_slop => return Update::consumed(),
                C::Move if moving => return Update::consumed().veto_tap(),
                C::Move => {
                    drag.payload.contact = Contact::Drag;
                    drag.move_to(pos, &spec, event.device_ns, event.now_ns);
                    *feedback = BubbleFeedback::Grabbing;
                    let grab = BubbleGrab::Bubble { id };
                    return Update::intent(I::drag(grab, C::Down, origin, event.viewport, None, drop_at(origin, Some(id))))
                        .with_intent(I::drag(grab, C::Move, pos, event.viewport, None, drop_at(pos, Some(id))))
                        .with_rebuild();
                }
                _ => {
                    let position = local(pos, press.center, press.scale);
                    if tap_ok && presented.is_some_and(|b| b.view.accepts_face_tap(hit, position)) {
                        Update::intent(I::tap(id, position))
                    } else {
                        Update::consumed()
                    }
                }
            },
            Contact::Adjust(part, adjust, reset_at) => {
                let hit = part.hit();
                let position = local(pos, press.center, press.scale);
                if phase == C::Move && !moving && presented.is_some_and(|b| b.view.lifts_out(hit, position)) {
                    let Some(contact) = adjust_contact(press_id, adjust, C::Cancel) else {
                        return Update::consumed();
                    };
                    let target = drag.move_to(pos, &spec, event.device_ns, event.now_ns);
                    let gap = if self.reduced { [0.0; 2] } else { [press.center[0] - target[0], press.center[1] - target[1]] };
                    drag.payload.contact = Contact::Wheel { gap, at_ns: event.now_ns };
                    *feedback = BubbleFeedback::Grabbing;
                    let grab = BubbleGrab::Wheel { id };
                    let down = I::drag(grab, C::Down, origin, event.viewport, None, drop_at(origin, Some(id)));
                    let mv = I::drag(grab, C::Move, pos, event.viewport, None, drop_at(pos, Some(id)));
                    return Update::intent(I::cancel_then(contact, down))
                        .with_intent(mv)
                        .with_rebuild()
                        .veto_tap();
                }
                if phase == C::Move {
                    return match adjust_contact(press_id, adjust, C::Move) {
                        Some(contact) => Update::intent(I::adjust(id, adjust, C::Move, position, contact)),
                        None => Update::consumed(),
                    };
                }
                if phase == C::Up && event.is_double_click()
                    && let Some(reset_intent) = reset_at.and_then(|at| I::reset(id, hit, at))
                {
                    match adjust_contact(press_id, adjust, C::Cancel) {
                        Some(contact) => Update::intent(I::cancel_then(contact, reset_intent)),
                        None => Update::consumed(),
                    }
                } else {
                    match adjust_contact(press_id, adjust, phase) {
                        Some(contact) => Update::intent(I::adjust(id, adjust, phase, position, contact)),
                        None => Update::consumed(),
                    }
                }
            }
            Contact::Drag | Contact::Wheel { .. } => {
                let grab = if matches!(press.contact, Contact::Wheel { .. }) { BubbleGrab::Wheel { id } } else { BubbleGrab::Bubble { id } };
                match phase {
                    C::Move => { drag.move_to(pos, &spec, event.device_ns, event.now_ns); return Update::intent(I::drag(grab, C::Move, pos, event.viewport, None, drop_at(pos, Some(id)))).with_rebuild(); }
                    C::Up => {
                        let finished = self.contacts.take(press_id).unwrap();
                        let velocity = self.finish_drag(finished, pos, &spec, (event.device_ns, event.now_ns), placements, next_action_seq());
                        return Update::intent(I::drag(grab, C::Up, pos, event.viewport, Some(velocity), drop_at(pos, Some(id)))).with_release().with_rebuild();
                    }
                    _ => Update::intent(I::drag(grab, phase, pos, event.viewport, None, DropSurface::Canvas)).with_rebuild(),
                }
            }
            Contact::Button(part) => match (phase, part) {
                (C::Move, _) => return Update::consumed(),
                (C::Up, BubblePart::PaletteStep { id, step }) if tap_ok => Update::intent(I::palette(id, step)),
                (C::Up, BubblePart::PaletteMenu { id }) if tap_ok => { *feedback = BubbleFeedback::Palettes(id); Update::consumed() }
                _ => Update::consumed(),
            },
            Contact::Pair { .. } => return Update::consumed(),
        };
        if phase == C::Move { return update; }
        let _ = self.contacts.take(press_id);
        update.with_release()
    }
}
