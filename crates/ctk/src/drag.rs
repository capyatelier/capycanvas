use ctk_scene::Rect;
use crate::dispatch::{PointerEvent, PointerPhase, PointerSource};
use crate::reorder::{PullOut, PullStep};
use crate::anim::SpringParams;
use crate::settle::{DragGlide, DragSettle, GlideSpec, ReleaseHandoff, SettleSpec, SwipeSpec, SwipeStep};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DirectStep { Down, Move, Up(ReleaseHandoff), Cancel }

#[derive(Clone, Copy, Debug)]
pub enum PullDragStep {
    Pending,
    Pulled,
    Following,
    Released(ReleaseHandoff),
    Clicked,
    Cancelled { pulled: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirectDragPhase {
    Pending,
    Dragging,
    Settling { ack_floor: u64 },
    Rest { ack_floor: u64 },
}

#[derive(Clone, Copy, Debug)]
pub struct DirectDrag<K> {
    pub payload: K,
    origin: [f32; 2],
    anchor: [f32; 2],
    current: [f32; 2],
    contact: Option<PointerSource>,
    glide: DragGlide,
    phase: DirectDragPhase,
}

impl<K> DirectDrag<K> {
    pub fn press(
        payload: K,
        origin: [f32; 2],
        anchor: [f32; 2],
        contact: Option<PointerSource>,
        device_ns: u64,
        now_ns: u64,
    ) -> Self {
        let mut glide = DragGlide::at(anchor);
        glide.press_at(device_ns, now_ns);
        Self { payload, origin, anchor, current: origin, contact, glide, phase: DirectDragPhase::Pending }
    }

    pub fn start(
        payload: K,
        origin: [f32; 2],
        anchor: [f32; 2],
        contact: Option<PointerSource>,
        device_ns: u64,
        now_ns: u64,
    ) -> Self {
        let mut drag = Self::press(payload, origin, anchor, contact, device_ns, now_ns);
        drag.phase = DirectDragPhase::Dragging;
        drag
    }

    pub fn pointer(payload: K, event: &PointerEvent, anchor: [f32; 2]) -> Self {
        Self::start(payload, event.pos, anchor, Some(event.source), event.device_ns, event.now_ns)
    }

    pub fn accepts(&self, source: PointerSource) -> bool { self.contact.is_none_or(|c| c == source) }
    pub fn map_payload<U>(self, f: impl FnOnce(K) -> U) -> DirectDrag<U> {
        DirectDrag {
            payload: f(self.payload),
            origin: self.origin,
            anchor: self.anchor,
            current: self.current,
            contact: self.contact,
            glide: self.glide,
            phase: self.phase,
        }
    }
    pub fn contact(&self) -> Option<PointerSource> { self.contact }
    pub fn origin(&self) -> [f32; 2] { self.origin }
    pub fn anchor(&self) -> [f32; 2] { self.anchor }
    pub fn current(&self) -> [f32; 2] { self.current }
    pub fn delta(&self) -> [f32; 2] { [self.current[0] - self.origin[0], self.current[1] - self.origin[1]] }
    pub fn distance(&self) -> f32 { let d = self.delta(); d[0].hypot(d[1]) }

    pub fn is_held(&self) -> bool { matches!(self.phase, DirectDragPhase::Pending | DirectDragPhase::Dragging) }
    pub fn is_dragging(&self) -> bool { matches!(self.phase, DirectDragPhase::Dragging) }
    pub fn is_released(&self) -> bool { matches!(self.phase, DirectDragPhase::Settling { .. } | DirectDragPhase::Rest { .. }) }
    pub fn is_settling(&self, now_ns: u64) -> bool {
        matches!(self.phase, DirectDragPhase::Settling { .. }) && self.glide.settling(now_ns)
    }
    pub fn is_moving(&self) -> bool { matches!(self.phase, DirectDragPhase::Settling { .. }) && self.glide.is_moving() }

    pub fn position(&self, now_ns: u64) -> [f32; 2] { self.glide.sample(now_ns) }
    pub fn delta_at(&self, now_ns: u64) -> [f32; 2] {
        let pos = self.position(now_ns);
        [pos[0] - self.anchor[0], pos[1] - self.anchor[1]]
    }
    pub fn target(&self) -> [f32; 2] { self.glide.target() }
    pub fn end_ns(&self) -> u64 { self.glide.end_ns() }
    pub fn glide(&self) -> DragGlide { self.glide }

    pub fn ack_floor(&self) -> Option<u64> {
        match self.phase {
            DirectDragPhase::Settling { ack_floor } | DirectDragPhase::Rest { ack_floor } => Some(ack_floor),
            DirectDragPhase::Pending | DirectDragPhase::Dragging => None,
        }
    }

    fn raw_for(&self, point: [f32; 2]) -> [f32; 2] {
        [self.anchor[0] + point[0] - self.origin[0], self.anchor[1] + point[1] - self.origin[1]]
    }

    pub fn begin_drag(
        &mut self,
        anchor: [f32; 2],
        origin: [f32; 2],
        point: [f32; 2],
        spec: &GlideSpec,
        device_ns: u64,
        now_ns: u64,
    ) -> [f32; 2] {
        self.anchor = anchor;
        self.origin = origin;
        self.current = point;
        self.phase = DirectDragPhase::Dragging;
        self.glide = DragGlide::at(anchor);
        self.glide.press_at(device_ns, now_ns);
        self.glide.drag_at(spec, self.raw_for(point), device_ns, now_ns)
    }

    pub fn move_to(&mut self, point: [f32; 2], spec: &GlideSpec, device_ns: u64, now_ns: u64) -> [f32; 2] {
        self.current = point;
        if self.phase == DirectDragPhase::Pending {
            self.phase = DirectDragPhase::Dragging;
        }
        let raw = self.raw_for(point);
        self.glide.drag_at(spec, raw, device_ns, now_ns)
    }

    pub fn move_free(&mut self, point: [f32; 2], device_ns: u64, now_ns: u64) -> [f32; 2] {
        self.move_to(point, &GlideSpec::FREE, device_ns, now_ns)
    }

    pub fn release_at(
        &mut self,
        point: Option<[f32; 2]>,
        spec: &GlideSpec,
        device_ns: u64,
        now_ns: u64,
        reduced: bool,
        ack_floor: u64,
    ) -> ReleaseHandoff {
        if let Some(point) = point {
            self.current = point;
        }
        let raw = point.map(|p| self.raw_for(p));
        let handoff = self.glide.release_at(spec, raw, device_ns, now_ns, reduced);
        self.settle_released(ack_floor);
        handoff
    }

    fn settle_released(&mut self, ack_floor: u64) {
        self.phase = if self.glide.is_moving() {
            DirectDragPhase::Settling { ack_floor }
        } else {
            DirectDragPhase::Rest { ack_floor }
        };
    }

    pub fn release_free_at(&mut self, point: [f32; 2], device_ns: u64, now_ns: u64, ack_floor: u64) -> ReleaseHandoff {
        self.release_at(Some(point), &GlideSpec::FREE, device_ns, now_ns, false, ack_floor)
    }

    pub fn spring_into(&mut self, handoff: ReleaseHandoff, target: [f32; 2], spring: SpringParams, reduced: bool, ack_floor: u64) {
        self.glide.spring_from(handoff, target, spring, reduced);
        self.settle_released(ack_floor);
    }

    pub fn retarget(&mut self, target: [f32; 2], now_ns: u64, reduced: bool) {
        let Some(ack_floor) = self.ack_floor() else { return };
        self.glide.retarget(target, now_ns, reduced);
        self.settle_released(ack_floor);
    }

    pub fn cancel(&mut self, ack_floor: u64) {
        self.current = self.origin;
        self.glide = DragGlide::at(self.anchor);
        self.phase = DirectDragPhase::Rest { ack_floor };
    }

    pub fn stop_motion(&mut self) {
        if let DirectDragPhase::Settling { ack_floor } = self.phase {
            self.glide = DragGlide::at(self.glide.target());
            self.phase = DirectDragPhase::Rest { ack_floor };
        }
    }

    pub fn step_motion(&mut self, now_ns: u64, reduced: bool) {
        if reduced {
            self.stop_motion();
        } else if let DirectDragPhase::Settling { ack_floor } = self.phase
            && self.glide.finish(now_ns)
        {
            self.phase = DirectDragPhase::Rest { ack_floor };
        }
    }

    pub fn is_confirmed(&self, acked_seq: u64) -> bool {
        self.ack_floor().is_some_and(|seq| acked_seq >= seq)
    }

    pub fn can_retire(&mut self, now_ns: u64, acked_seq: u64) -> bool {
        self.step_motion(now_ns, false);
        matches!(self.phase, DirectDragPhase::Rest { ack_floor } if acked_seq >= ack_floor)
    }

    pub fn reconcile_slot(slot: &mut Option<Self>, now_ns: u64, acked_seq: u64) -> bool {
        if slot.as_mut().is_some_and(|drag| drag.can_retire(now_ns, acked_seq)) {
            *slot = None;
            true
        } else {
            false
        }
    }

    pub fn track_slot(
        slot: &mut Option<Self>,
        start: impl FnOnce() -> Option<(K, [f32; 2])>,
        event: &PointerEvent,
        ack_floor: impl FnOnce() -> u64,
    ) -> Option<DirectStep> {
        Self::track_slot_with(slot, start, event, false, ack_floor)
    }

    pub fn track_slot_settle_on_leave(
        slot: &mut Option<Self>,
        start: impl FnOnce() -> Option<(K, [f32; 2])>,
        event: &PointerEvent,
        ack_floor: impl FnOnce() -> u64,
    ) -> Option<DirectStep> {
        Self::track_slot_with(slot, start, event, true, ack_floor)
    }

    fn track_slot_with(
        slot: &mut Option<Self>,
        start: impl FnOnce() -> Option<(K, [f32; 2])>,
        event: &PointerEvent,
        settle_on_leave: bool,
        ack_floor: impl FnOnce() -> u64,
    ) -> Option<DirectStep> {
        match event.phase {
            PointerPhase::Down => {
                let (payload, anchor) = start()?;
                *slot = Some(Self::pointer(payload, event, anchor));
                Some(DirectStep::Down)
            }
            PointerPhase::Move => {
                slot.as_mut().filter(|d| d.is_held())?.move_free(event.pos, event.device_ns, event.now_ns);
                Some(DirectStep::Move)
            }
            PointerPhase::Up => {
                let handoff = slot.as_mut().filter(|d| d.is_held())?.release_free_at(event.pos, event.device_ns, event.now_ns, ack_floor());
                Some(DirectStep::Up(handoff))
            }
            PointerPhase::Cancel | PointerPhase::Leave if settle_on_leave && event.is_window_leave() => {
                let handoff = slot.as_mut().filter(|d| d.is_held())?.release_at(None, &GlideSpec::FREE, event.device_ns, event.now_ns, false, ack_floor());
                Some(DirectStep::Up(handoff))
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                slot.as_mut().filter(|d| d.is_held())?.cancel(ack_floor());
                Some(DirectStep::Cancel)
            }
        }
    }

    pub fn clamped_rect(&self, size: [f32; 2], viewport: [f32; 2], now_ns: u64) -> Rect {
        let [x, y] = self.position(now_ns);
        Rect::new(x.clamp(0.0, (viewport[0] - size[0]).max(0.0)), y.clamp(0.0, (viewport[1] - size[1]).max(0.0)), size[0], size[1])
    }

    pub fn track_pull(
        &mut self,
        pull: &mut PullOut,
        event: &PointerEvent,
        spec: &GlideSpec,
        reduced: bool,
        ack_floor: impl FnOnce() -> u64,
    ) -> PullDragStep {
        let was_pulled = pull.is_pulled();
        match pull.track(event) {
            PullStep::Pending => PullDragStep::Pending,
            PullStep::Pulled => {
                self.begin_drag(event.pos, event.pos, event.pos, spec, event.device_ns, event.now_ns);
                PullDragStep::Pulled
            }
            PullStep::Following => {
                self.move_to(event.pos, spec, event.device_ns, event.now_ns);
                PullDragStep::Following
            }
            PullStep::Released => PullDragStep::Released(
                self.release_at(Some(event.pos), spec, event.device_ns, event.now_ns, reduced, ack_floor()),
            ),
            PullStep::Clicked => PullDragStep::Clicked,
            PullStep::Cancelled => PullDragStep::Cancelled { pulled: was_pulled },
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SettlingEntry<K, M> {
    drag: DirectDrag<K>,
    meta: M,
    owner_pos: Option<[f32; 2]>,
}

#[derive(Clone, Debug)]
pub struct DirectGlides<K, M = ()> {
    entries: Vec<SettlingEntry<K, M>>,
}

impl<K, M> Default for DirectGlides<K, M> {
    fn default() -> Self { Self { entries: Vec::new() } }
}

impl<K, M> DirectGlides<K, M> {
    pub fn push(&mut self, drag: DirectDrag<K>, meta: M) {
        self.entries.push(SettlingEntry { drag, meta, owner_pos: None });
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.entries.retain(|entry| keep(&entry.drag.payload));
    }

    pub fn any(&self, mut pred: impl FnMut(&K) -> bool) -> bool {
        self.entries.iter().any(|entry| pred(&entry.drag.payload))
    }

    pub fn map_keys(&mut self, mut update: impl FnMut(&mut K)) {
        for entry in &mut self.entries {
            update(&mut entry.drag.payload);
        }
    }

    pub fn find(&self, mut pred: impl FnMut(&K) -> bool) -> Option<(&DirectDrag<K>, &M)> {
        self.entries.iter().find(|entry| pred(&entry.drag.payload)).map(|entry| (&entry.drag, &entry.meta))
    }

    pub fn reconcile(&mut self, acked_seq: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.drag.is_moving() || !entry.drag.is_confirmed(acked_seq));
        self.entries.len() != before
    }

    pub fn step(&mut self, now_ns: u64, acked_seq: u64, reduced: bool, mut owner_pos: impl FnMut(&K) -> Option<[f32; 2]>) {
        if reduced {
            self.entries.clear();
            return;
        }
        self.entries.retain_mut(|entry| {
            let Some(owner) = owner_pos(&entry.drag.payload) else {
                return !entry.drag.is_confirmed(acked_seq);
            };
            if entry.drag.is_settling(now_ns) || !entry.drag.is_confirmed(acked_seq) {
                return true;
            }
            let target = entry.drag.target();
            let close = (owner[0] - target[0]).hypot(owner[1] - target[1]) <= 0.15;
            let moved_late = now_ns >= entry.drag.end_ns().saturating_add(150_000_000)
                && entry.owner_pos.is_some_and(|prev| prev != owner);
            entry.owner_pos = Some(owner);
            !(close || moved_late)
        });
    }

    pub fn is_settling(&self, now_ns: u64) -> bool {
        self.entries.iter().any(|entry| entry.drag.is_settling(now_ns))
    }

    pub fn settling_keys(&self, now_ns: u64) -> impl Iterator<Item = &K> + '_ {
        self.entries.iter().filter(move |entry| entry.drag.is_settling(now_ns)).map(|entry| &entry.drag.payload)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectSwipe<K> {
    pub payload: K,
    origin: Option<f32>,
    sign: f32,
    settle: DragSettle,
}

impl<K> DirectSwipe<K> {
    pub fn press(payload: K, origin: f32, sign: f32, initial: f32, device_ns: u64, now_ns: u64) -> Self {
        let mut settle = DragSettle::at(initial);
        let offset = settle.press_at(device_ns, now_ns);
        let sign = if sign < 0.0 { -1.0 } else { 1.0 };
        Self { payload, origin: Some(origin - offset * sign), sign, settle }
    }

    pub fn accepts_source(source: PointerSource) -> bool { crate::settle::SwipeTrack::accepts(source) }
    pub fn is_held(&self) -> bool { self.origin.is_some() && self.settle.is_held() }
    pub fn is_moving(&self) -> bool { self.settle.is_moving() }
    pub fn settling(&self, now_ns: u64) -> bool { self.settle.settling(now_ns) }
    pub fn position(&self, now_ns: u64) -> f32 { self.settle.sample(now_ns) }
    pub fn target(&self) -> f32 { self.settle.target() }
    pub fn settle(&self) -> DragSettle { self.settle }

    pub fn drag(&mut self, spec: &SettleSpec, along: f32, device_ns: u64, now_ns: u64, reduced: bool) -> Option<f32> {
        let origin = self.origin?;
        Some(self.settle.drag_at(spec, (along - origin) * self.sign, device_ns, now_ns, reduced))
    }

    pub fn drag_swipe(&mut self, spec: &SwipeSpec, along: f32, device_ns: u64, now_ns: u64, reduced: bool) -> bool {
        self.drag(&spec.settle(), along, device_ns, now_ns, reduced).is_some()
    }

    pub fn release(&mut self, spec: &SettleSpec, along: Option<f32>, device_ns: u64, now_ns: u64, reduced: bool) -> Option<f32> {
        let origin = self.origin.take()?;
        let raw = along.map(|value| (value - origin) * self.sign);
        Some(self.settle.release_at(spec, raw, device_ns, now_ns, reduced))
    }

    pub fn pointer(&mut self, spec: &SwipeSpec, event: &PointerEvent, along: f32, reduced: bool) -> SwipeStep {
        if !self.is_held() { return SwipeStep::Ignored; }
        let settle_spec = spec.settle();
        match event.phase {
            PointerPhase::Down => SwipeStep::Held,
            PointerPhase::Move => {
                self.drag(&settle_spec, along, event.device_ns, event.now_ns, reduced);
                SwipeStep::Moved
            }
            PointerPhase::Up => {
                let target = self.release(&settle_spec, Some(along), event.device_ns, event.now_ns, reduced).unwrap_or(0.0);
                SwipeStep::Released(target >= spec.travel)
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.release(&settle_spec, None, event.device_ns, event.now_ns, true);
                SwipeStep::Released(false)
            }
        }
    }

    pub fn finish(&mut self, now_ns: u64) -> bool { self.settle.finish(now_ns) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settle::{SnapPoints, Zone};

    const MS: u64 = 1_000_000;

    #[test]
    fn direct_drag_follows_motion_and_glides_without_waiting_for_owner_acks() {
        let spec = GlideSpec { bounds: Some([[40.0, 40.0], [1200.0, 800.0]]), deceleration: 5.0, max_speed: 3200.0, stop_speed: 12.0, rebound: 0.45 };
        let mut drag = DirectDrag::start(1u32, [200.0, 200.0], [200.0, 200.0], None, 0, 0);
        let mut prev = drag.position(0);
        for step in 1..=6 {
            let t = step * 8 * MS;
            let pos = [200.0 + step as f32 * 24.0, 200.0 + step as f32 * 10.0];
            let shown = drag.move_to(pos, &spec, t, t);
            assert_eq!(shown, pos);
            assert!(shown[0] > prev[0] && shown[1] > prev[1]);
            prev = shown;
        }
        let release_ns = 50 * MS;
        let handoff = drag.release_at(None, &spec, release_ns, release_ns, false, 99);
        assert!(handoff.velocity[0] > 500.0);
        assert!(drag.is_settling(release_ns + 16 * MS));
        let p1 = drag.position(release_ns + 16 * MS);
        let p2 = drag.position(release_ns + 32 * MS);
        assert!(p1[0] > prev[0] && p2[0] > p1[0]);
        assert!(!drag.can_retire(release_ns + 16 * MS, 999));
        let end = drag.end_ns() + MS;
        assert!(!drag.can_retire(end, 98));
        assert!(drag.can_retire(end, 99));
    }

    #[test]
    fn direct_drag_springs_from_the_release_handoff_into_a_retargetable_slot() {
        let spring = crate::settle::CAROUSEL_SPRING;
        let curve = spring.curve();
        let event = |phase, x: f32, t: u64| PointerEvent::mouse(crate::MouseButton::Primary, phase, [x, 50.0], [800.0, 600.0], t);
        let mut slot = None;
        assert_eq!(DirectDrag::track_slot(&mut slot, || Some(((), [100.0, 40.0])), &event(PointerPhase::Down, 100.0, 0), || 0), Some(DirectStep::Down));
        for step in 1..=4u64 {
            DirectDrag::track_slot(&mut slot, || None, &event(PointerPhase::Move, 100.0 + 20.0 * step as f32, step * 8 * MS), || 0);
        }
        let Some(DirectStep::Up(handoff)) = DirectDrag::track_slot(&mut slot, || None, &event(PointerPhase::Up, 200.0, 40 * MS), || 0) else {
            panic!("release hands off")
        };
        assert_eq!((handoff.from, handoff.start_ns), ([200.0, 40.0], 40 * MS));
        assert!((handoff.velocity[0] - 2500.0).abs() < 0.5 && handoff.velocity[1] == 0.0, "{handoff:?}");
        let drag = slot.as_mut().unwrap();
        drag.spring_into(handoff, [300.0, 40.0], spring, false, 7);
        let expected = 300.0 + curve.spring_state(-100.0, 2500.0, 0.016).unwrap().0;
        assert!((drag.position(56 * MS)[0] - expected).abs() < 1e-3 && drag.position(56 * MS)[1] == 40.0);
        assert!(drag.is_settling(56 * MS) && !drag.is_confirmed(6) && drag.is_confirmed(7));
        let before = drag.position(56 * MS);
        let (_, speed) = curve.spring_state(-100.0, 2500.0, 0.016).unwrap();
        drag.retarget([320.0, 40.0], 56 * MS, false);
        assert!((drag.position(56 * MS)[0] - before[0]).abs() < 1e-3, "retargeting keeps the bar where it is");
        assert_eq!(drag.target(), [320.0, 40.0]);
        let carried = 320.0 + curve.spring_state(before[0] - 320.0, speed, 0.094).unwrap().0;
        let dropped = 320.0 + curve.spring_state(before[0] - 320.0, 0.0, 0.094).unwrap().0;
        assert!((drag.position(150 * MS)[0] - carried).abs() < 1e-3 && carried - dropped > 5.0, "{} vs {carried}", drag.position(150 * MS)[0]);
        let end = drag.end_ns();
        assert!(drag.is_settling(end - 1) && !drag.is_settling(end) && drag.position(end) == [320.0, 40.0]);
        assert!(!drag.can_retire(end - 1, 7) && !drag.can_retire(end, 6) && drag.can_retire(end, 7));
        drag.spring_into(handoff, [300.0, 40.0], spring, true, 7);
        assert_eq!((drag.position(40 * MS), drag.is_settling(40 * MS)), ([300.0, 40.0], false));
        assert!(!drag.can_retire(40 * MS, 6) && drag.can_retire(40 * MS, 7));
        drag.retarget([310.0, 40.0], 40 * MS, true);
        assert_eq!((drag.position(40 * MS), drag.can_retire(40 * MS, 7)), ([310.0, 40.0], true));
    }

    #[test]
    fn direct_swipe_tracks_both_directions_and_settles_without_owner_acks() {
        let spec = SettleSpec {
            free: [0.0, 240.0],
            below: Zone::Locked,
            above: Zone::Locked,
            detents: Vec::new(),
            snaps: SnapPoints::Points(vec![0.0, 240.0]),
            spring: SpringParams::new(1.0, 1.0, 500.0),
            fling_velocity: 120.0,
            deceleration: 0.0,
        };
        let mut swipe = DirectSwipe::press("drawer", 400.0, -1.0, 0.0, 0, 0);
        let p1 = swipe.drag(&spec, 340.0, 8 * MS, 8 * MS, false).unwrap();
        let p2 = swipe.drag(&spec, 280.0, 16 * MS, 16 * MS, false).unwrap();
        assert!(p1 > 0.0 && p2 > p1);
        let target = swipe.release(&spec, Some(220.0), 24 * MS, 24 * MS, false).unwrap();
        assert_eq!(target, 240.0);
        assert!(swipe.settling(32 * MS));
        assert!(swipe.position(40 * MS) > swipe.position(24 * MS));
    }
}
