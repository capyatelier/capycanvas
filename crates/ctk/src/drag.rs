use ctk_scene::Rect;
use crate::dispatch::{PointerEvent, PointerPhase, PointerSource, PressId};
use crate::reorder::{PullOut, PullStep};
use crate::anim::{AnimProp, SpringParams, Transition};
use crate::settle::{DragGlide, DragSettle, DragVelocity, GlideSpec, ReleaseHandoff, SettleSpec, SwipeStep, free_spec};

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
    press: Option<PressId>,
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
        Self { payload, origin, anchor, current: origin, contact, press: None, glide, phase: DirectDragPhase::Pending }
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
            .with_press(event.press_or_alloc())
    }

    pub const fn with_press(mut self, press: PressId) -> Self {
        self.press = Some(press);
        self
    }

    pub fn accepts(&self, source: PointerSource) -> bool { self.contact.is_none_or(|c| c == source) }
    pub fn is_owned_by(&self, event: &PointerEvent) -> bool {
        self.press.map_or_else(|| self.accepts(event.source), |press| event.belongs_to(press))
    }
    pub fn map_payload<U>(self, f: impl FnOnce(K) -> U) -> DirectDrag<U> {
        DirectDrag {
            payload: f(self.payload),
            origin: self.origin,
            anchor: self.anchor,
            current: self.current,
            contact: self.contact,
            press: self.press,
            glide: self.glide,
            phase: self.phase,
        }
    }
    pub fn contact(&self) -> Option<PointerSource> { self.contact }
    pub fn press_id(&self) -> Option<PressId> { self.press }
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
        let active = |d: &&mut Self| d.is_held() && d.is_owned_by(event);
        match event.phase {
            PointerPhase::Down => {
                if slot.as_ref().is_some_and(|d| d.is_held() && event.yields_to(d.press_id())) {
                    return None;
                }
                let (payload, anchor) = start()?;
                *slot = Some(Self::pointer(payload, event, anchor));
                Some(DirectStep::Down)
            }
            PointerPhase::Move => {
                slot.as_mut().filter(active)?.move_free(event.pos, event.device_ns, event.now_ns);
                Some(DirectStep::Move)
            }
            PointerPhase::Up => {
                let handoff = slot.as_mut().filter(active)?.release_free_at(event.pos, event.device_ns, event.now_ns, ack_floor());
                Some(DirectStep::Up(handoff))
            }
            PointerPhase::Cancel | PointerPhase::Leave if settle_on_leave && event.is_window_leave() => {
                let handoff = slot.as_mut().filter(active)?.release_at(None, &GlideSpec::FREE, event.device_ns, event.now_ns, false, ack_floor());
                Some(DirectStep::Up(handoff))
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                slot.as_mut().filter(active)?.cancel(ack_floor());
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
        can_pull: bool,
        ack_floor: impl FnOnce() -> u64,
    ) -> PullDragStep {
        let was_pulled = pull.is_pulled();
        match pull.track_if(event, can_pull) {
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

#[derive(Clone, Debug)]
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

    pub fn for_each_mut(&mut self, mut update: impl FnMut(&mut K, &mut M)) {
        for entry in &mut self.entries {
            update(&mut entry.drag.payload, &mut entry.meta);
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

    pub fn step(
        &mut self,
        now_ns: u64,
        acked_seq: u64,
        reduced: bool,
        mut owner_state: impl FnMut(&K) -> Option<([f32; 2], bool)>,
    ) {
        if reduced {
            self.entries.clear();
            return;
        }
        self.entries.retain_mut(|entry| {
            let confirmed = entry.drag.is_confirmed(acked_seq);
            let Some((owner, moving)) = owner_state(&entry.drag.payload) else {
                return !confirmed;
            };
            if !confirmed {
                return true;
            }
            let target = entry.drag.target();
            let close = (owner[0] - target[0]).hypot(owner[1] - target[1]) <= 0.15;
            if !moving && !close {
                return false;
            }
            if entry.drag.is_settling(now_ns) {
                return true;
            }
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
enum SwipeOrigin {
    Released,
    Pending { press: f32, shown: f32 },
    Seeded(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectSwipe<K> {
    pub payload: K,
    origin: SwipeOrigin,
    start: f32,
    sign: f32,
    settle: DragSettle,
    finger: DragVelocity<1>,
}

impl<K> DirectSwipe<K> {
    pub fn press(payload: K, origin: f32, sign: f32, initial: f32, device_ns: u64, now_ns: u64) -> Self {
        Self::press_with_cancel(payload, origin, sign, initial, initial, device_ns, now_ns)
    }

    pub fn press_with_cancel(
        payload: K,
        origin: f32,
        sign: f32,
        initial: f32,
        cancel_target: f32,
        device_ns: u64,
        now_ns: u64,
    ) -> Self {
        let (mut settle, mut finger) = (DragSettle::at(initial), DragVelocity::default());
        let shown = settle.press_at(&mut finger, device_ns, now_ns);
        let sign = if sign < 0.0 { -1.0 } else { 1.0 };
        Self { payload, origin: SwipeOrigin::Pending { press: origin, shown }, start: cancel_target, sign, settle, finger }
    }

    pub fn accepts_source(source: PointerSource) -> bool { source.is_touch() }
    pub fn is_held(&self) -> bool { !matches!(self.origin, SwipeOrigin::Released) && self.settle.is_held() }
    pub fn is_moving(&self) -> bool { self.settle.is_moving() }
    pub fn settling(&self, now_ns: u64) -> bool { self.settle.settling(now_ns) }
    pub fn position(&self, now_ns: u64) -> f32 { self.settle.sample(now_ns) }
    pub fn target(&self) -> f32 { self.settle.target() }
    pub fn start(&self) -> f32 { self.start }
    pub fn settle(&self) -> DragSettle { self.settle }

    fn resolve_origin(&mut self, spec: &SettleSpec) -> Option<f32> {
        match self.origin {
            SwipeOrigin::Released => None,
            SwipeOrigin::Seeded(origin) => Some(origin),
            SwipeOrigin::Pending { press, shown } => {
                let seeded = press - spec.raw(shown) * self.sign;
                self.origin = SwipeOrigin::Seeded(seeded);
                Some(seeded)
            }
        }
    }

    pub fn drag(&mut self, spec: &SettleSpec, along: f32, device_ns: u64, now_ns: u64, reduced: bool) -> Option<f32> {
        let origin = self.resolve_origin(spec)?;
        Some(self.settle.drag_at(&mut self.finger, spec, (along - origin) * self.sign, device_ns, now_ns, reduced))
    }

    pub(crate) fn set_raw(&mut self, spec: &SettleSpec, raw: f32, device_ns: u64, now_ns: u64, reduced: bool) -> f32 {
        self.origin = SwipeOrigin::Seeded(0.0);
        self.settle.drag_at(&mut self.finger, spec, raw, device_ns, now_ns, reduced)
    }

    pub(crate) fn settle_from_handoff(&mut self, spec: &SettleSpec, from: f32, velocity: f32, start_ns: u64, now_ns: u64, reduced: bool) -> f32 {
        self.origin = SwipeOrigin::Released;
        let start_ns = if spec.no_overshoot
            && spec.target(from, velocity).is_some_and(|target| (target - from) * velocity <= 0.0)
        {
            now_ns
        } else {
            start_ns
        };
        self.settle.settle_from(spec, from, velocity, start_ns, reduced)
    }

    pub fn release(&mut self, spec: &SettleSpec, along: Option<f32>, device_ns: u64, now_ns: u64, reduced: bool) -> Option<f32> {
        let origin = self.resolve_origin(spec)?;
        self.origin = SwipeOrigin::Released;
        let raw = along.map(|value| (value - origin) * self.sign);
        Some(self.settle.release_at(&self.finger, spec, raw, device_ns, now_ns, reduced))
    }

    pub fn cancel(&mut self, spec: &SettleSpec, now_ns: u64, reduced: bool) -> f32 {
        self.origin = SwipeOrigin::Released;
        let from = self.settle.sample(now_ns);
        self.settle.snap(from);
        self.settle.spring_to(spec, from, self.start, 0.0, now_ns, reduced);
        self.start
    }

    pub fn cancel_immediate(&mut self, spec: &SettleSpec, now_ns: u64) -> f32 {
        self.cancel(spec, now_ns, true)
    }

    pub fn pointer(&mut self, spec: &SettleSpec, event: &PointerEvent, along: f32, reduced: bool) -> SwipeStep {
        if !self.is_held() { return SwipeStep::Ignored; }
        match event.phase {
            PointerPhase::Down => SwipeStep::Held,
            PointerPhase::Move => {
                self.drag(spec, along, event.device_ns, event.now_ns, reduced);
                SwipeStep::Moved
            }
            PointerPhase::Up => {
                let target = self.release(spec, Some(along), event.device_ns, event.now_ns, reduced).unwrap_or(self.start);
                SwipeStep::Released { target, index: spec.stop_index(target) }
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.cancel(spec, event.now_ns, reduced);
                SwipeStep::Cancelled
            }
        }
    }

    pub fn pointer_immediate_cancel(&mut self, spec: &SettleSpec, event: &PointerEvent, along: f32, reduced: bool) -> SwipeStep {
        let cancel_reduced = reduced || matches!(event.phase, PointerPhase::Cancel | PointerPhase::Leave);
        self.pointer(spec, event, along, cancel_reduced)
    }

    pub fn finish(&mut self, now_ns: u64) -> bool { self.settle.finish(now_ns) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SheetTrackStep {
    Ignored,
    Held,
    Tapped,
    Moved,
    Released { target: f32, stop: usize },
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SheetMotionMode {
    Reveal { base: f32, blend: Option<SheetGlassBlend> },
    Resize,
    Close { base: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SheetGlassBlend {
    from: f32,
    motion: Transition,
    since_ns: u64,
}

impl SheetMotionMode {
    fn glass(self, travel: f32, now_ns: u64) -> f32 {
        match self {
            Self::Reveal { base, blend: Some(SheetGlassBlend { from, motion, since_ns }) } => {
                motion.progress(now_ns.saturating_sub(since_ns)).map_or(base, |p| from + (base - from) * p)
            }
            Self::Reveal { base, blend: None } | Self::Close { base } => base,
            Self::Resize => travel,
        }
    }

    fn blending(self, now_ns: u64) -> bool {
        matches!(self, Self::Reveal { blend: Some(SheetGlassBlend { motion, since_ns, .. }), .. }
            if motion.progress(now_ns.saturating_sub(since_ns)).is_some())
    }
}

fn anchors_progress(progress: f32) -> bool {
    progress > 1e-4 && progress < 1.0 - 1e-4
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SheetLink {
    Transition {
        from: f32,
        to: f32,
        curve: crate::anim::Transition,
        started_ns: u64,
    },
    Progress {
        from: f32,
        to: f32,
        from_stop: usize,
        to_stop: usize,
        progress: f32,
        committed: bool,
        anchor: Option<(f32, f32)>,
    },
}

impl SheetLink {
    fn sample(self, now_ns: u64) -> f32 {
        match self {
            Self::Transition { from, to, curve, started_ns } => {
                match curve.progress(now_ns.saturating_sub(started_ns)) {
                    Some(p) => from + (to - from) * p,
                    None => to,
                }
            }
            Self::Progress { from, to, progress, anchor, .. } => {
                let p = progress.clamp(0.0, 1.0);
                match anchor {
                    Some((p0, h0)) if anchors_progress(p0) => {
                        if p <= p0 {
                            from + (h0 - from) * (p / p0)
                        } else {
                            h0 + (to - h0) * ((p - p0) / (1.0 - p0))
                        }
                    }
                    _ => from + (to - from) * p,
                }
            }
        }
    }

    fn shift(&mut self, by: f32) {
        match self {
            Self::Transition { from, to, .. } => (*from, *to) = (*from + by, *to + by),
            Self::Progress { from, to, anchor, .. } => {
                (*from, *to) = (*from + by, *to + by);
                if let Some((_, extent)) = anchor { *extent += by; }
            }
        }
    }

    fn target(self) -> f32 {
        match self {
            Self::Transition { to, .. } => to,
            Self::Progress { from, to, committed, .. } => if committed { to } else { from },
        }
    }

    fn settling(self, now_ns: u64) -> bool {
        match self {
            Self::Transition { curve, started_ns, .. } => curve.progress(now_ns.saturating_sub(started_ns)).is_some(),
            Self::Progress { .. } => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SheetTrack<K> {
    settle: DragSettle,
    swipe: Option<DirectSwipe<K>>,
    link: Option<SheetLink>,
    mode: SheetMotionMode,
    stop: usize,
    closed: f32,
    open: f32,
    reveal_gap: f32,
    contact: Option<PointerSource>,
    press: Option<PressId>,
    press_pos: [f32; 2],
    moved: bool,
    axis: usize,
    chain_raw: Option<f32>,
}

impl<K> SheetTrack<K> {
    pub fn new(initial: f32, stop: usize) -> Self {
        Self {
            settle: DragSettle::at(initial),
            swipe: None,
            link: None,
            mode: if stop == 0 { SheetMotionMode::Reveal { base: initial.max(1.0), blend: None } } else { SheetMotionMode::Resize },
            stop,
            closed: 0.0,
            open: initial.max(1.0),
            reveal_gap: 0.0,
            contact: None,
            press: None,
            press_pos: [0.0; 2],
            moved: false,
            axis: 1,
            chain_raw: None,
        }
    }

    pub fn is_held(&self) -> bool { self.swipe.as_ref().is_some_and(DirectSwipe::is_held) }
    pub fn is_linked(&self) -> bool { self.link.is_some() }
    pub fn is_owned_by(&self, source: PointerSource) -> bool { self.is_held() && self.contact == Some(source) }
    pub fn holds(&self, event: &PointerEvent) -> bool {
        self.is_held() && self.press.map_or_else(|| self.contact == Some(event.source), |press| event.belongs_to(press))
    }
    pub fn press_id(&self) -> Option<PressId> { self.is_held().then_some(self.press).flatten() }
    pub fn motion_mode_at(&self, now_ns: u64) -> SheetMotionMode {
        if self.stop > 0 && !self.is_held() && !self.has_progress_link() && !self.settling(now_ns) { SheetMotionMode::Resize } else { self.mode }
    }
    pub fn links_progress(&self, from: f32, progress: f32, now_ns: u64) -> bool {
        matches!(self.motion_mode_at(now_ns), SheetMotionMode::Resize) && (anchors_progress(progress) || (self.sample(now_ns) - from).abs() <= 0.5)
    }
    pub fn settling(&self, now_ns: u64) -> bool {
        self.mode.blending(now_ns) || self.link.map_or_else(|| self.settle().settling(now_ns), |link| link.settling(now_ns))
    }
    pub fn sample(&self, now_ns: u64) -> f32 {
        self.link.map_or_else(|| self.settle().sample(now_ns), |link| link.sample(now_ns))
    }
    pub fn target(&self) -> f32 {
        self.link.map_or_else(|| self.settle().target(), SheetLink::target)
    }
    pub fn stop(&self) -> usize { self.stop }
    pub fn settle(&self) -> DragSettle { self.swipe.as_ref().map_or(self.settle, DirectSwipe::settle) }
    pub fn contact(&self) -> Option<PointerSource> { self.contact }
    pub fn moved(&self) -> bool { self.moved }

    pub fn slide_extent(&self, now_ns: u64) -> f32 {
        self.motion_mode_at(now_ns).glass(self.sample(now_ns), now_ns).max(1.0)
    }

    fn reseat(&mut self, stop: usize, target: f32, motion: Transition, now_ns: u64) {
        let (travel, glass, base) = (self.sample(now_ns), self.slide_extent(now_ns), target.max(1.0));
        let reach = self.reveal_reach(glass, travel);
        let swapped = reach / (1.0 + self.reveal_gap / base);
        let trailing_hidden = 2.0 * reach <= glass.min(base);
        let mode = self.motion_mode_at(now_ns);
        self.stop = stop;
        self.mode = match mode {
            _ if stop == 0 => SheetMotionMode::Close { base: glass },
            _ if motion.is_instant() => SheetMotionMode::Resize,
            _ if travel <= 0.5 => SheetMotionMode::Reveal { base, blend: None },
            SheetMotionMode::Reveal { base: revealing, .. } if (revealing - base).abs() <= 0.5 => mode,
            _ if glass <= travel + 0.5 => SheetMotionMode::Resize,
            _ if trailing_hidden => {
                self.shift(swapped - travel);
                SheetMotionMode::Reveal { base, blend: None }
            }
            _ => SheetMotionMode::Reveal { base, blend: Some(SheetGlassBlend { from: glass, motion, since_ns: now_ns }) },
        };
    }

    fn reseat_to_settle(&mut self, spec: &SettleSpec, now_ns: u64, reduced: bool) {
        let motion = Transition::spring(AnimProp::Translation, spec.spring.curve()).effective(reduced);
        self.reseat(self.stop, self.settle.target(), motion, now_ns);
    }

    pub fn progress(&self, now_ns: u64) -> f32 {
        if self.link.is_some() {
            return 1.0;
        }
        ((self.sample(now_ns) - self.closed) / (self.open - self.closed).max(1.0)).clamp(0.0, 1.0)
    }

    pub fn set_reference_stops(&mut self, closed: f32, open: f32) {
        self.closed = closed;
        self.open = open.max(1.0);
    }

    pub fn set_reveal_gap(&mut self, gap: f32) {
        self.reveal_gap = gap.max(0.0);
    }

    fn reveal_reach(&self, glass: f32, travel: f32) -> f32 {
        travel * (1.0 + self.reveal_gap / glass.max(1.0))
    }

    pub fn link_transition(
        &mut self,
        stop: usize,
        target: f32,
        curve: crate::anim::Transition,
        started_ns: u64,
        now_ns: u64,
        reduced: bool,
    ) {
        let curve = curve.effective(reduced);
        self.reseat(stop, target, curve, now_ns);
        let from = self.sample(now_ns);
        self.swipe = None;
        self.contact = None;
        self.press = None;
        self.moved = false;
        self.chain_raw = None;
        self.settle.snap(target);
        self.link = (!curve.is_instant()).then_some(SheetLink::Transition { from, to: target, curve, started_ns });
    }

    pub fn begin_progress_link_from(
        &mut self,
        from_stop: usize,
        from: f32,
        to_stop: usize,
        to: f32,
        progress: f32,
        current_extent: f32,
    ) {
        let p0 = progress.clamp(0.0, 1.0);
        let anchor = anchors_progress(p0).then_some((p0, current_extent));
        self.swipe = None;
        self.contact = None;
        self.press = None;
        self.moved = false;
        self.chain_raw = None;
        self.stop = from_stop;
        self.mode = SheetMotionMode::Resize;
        let link = SheetLink::Progress { from, to, from_stop, to_stop, progress: p0, committed: false, anchor };
        self.link = Some(link);
        self.settle.snap(link.sample(0));
    }

    pub fn update_progress_link(&mut self, committed: bool, progress: f32) -> bool {
        let Some(link) = self.link.as_mut() else {
            return false;
        };
        let SheetLink::Progress { from_stop, to_stop, progress: cur, committed: link_committed, .. } = link else {
            return false;
        };
        let (fs, ts) = (*from_stop, *to_stop);
        *cur = progress.clamp(0.0, 1.0);
        *link_committed = committed;
        let sampled = link.sample(0);
        self.stop = if committed { ts } else { fs };
        self.settle.snap(sampled);
        true
    }

    pub fn has_progress_link(&self) -> bool {
        matches!(self.link, Some(SheetLink::Progress { .. }))
    }

    pub fn finish_progress_link(&mut self, committed: bool) -> bool {
        let Some(SheetLink::Progress { from, to, from_stop, to_stop, .. }) = self.link.take() else {
            return false;
        };
        let (stop, extent) = if committed { (to_stop, to) } else { (from_stop, from) };
        self.stop = stop;
        self.mode = SheetMotionMode::Resize;
        self.settle.snap(extent);
        true
    }

    pub fn apply_reduced_motion(&mut self, now_ns: u64) -> bool {
        if self.is_held() {
            return false;
        }
        if let Some(SheetLink::Transition { to, .. }) = self.link {
            self.link = None;
            self.settle.snap(to);
            if self.stop > 0 {
                self.mode = SheetMotionMode::Resize;
            }
            return true;
        }
        if self.settle().settling(now_ns) {
            let target = self.settle().target();
            self.swipe = None;
            self.settle.snap(target);
            if self.stop > 0 {
                self.mode = SheetMotionMode::Resize;
            }
            return true;
        }
        false
    }

    pub fn animate_to(&mut self, stop: usize, target: f32, spring: SpringParams, now_ns: u64, reduced: bool) {
        self.reseat(stop, target, Transition::spring(AnimProp::Translation, spring.curve()).effective(reduced), now_ns);
        if let Some(link) = self.link.take() {
            self.settle.snap(link.sample(now_ns));
        }
        let swipe = self.swipe.take();
        if let Some(swipe) = &swipe {
            self.settle = swipe.settle();
        }
        self.contact = None;
        self.press = None;
        self.moved = false;
        self.chain_raw = None;
        if reduced {
            self.settle.snap(target);
            if stop > 0 {
                self.mode = SheetMotionMode::Resize;
            }
        } else {
            self.settle.retarget(swipe.as_ref().map(|swipe| &swipe.finger), &free_spec(spring), target, now_ns, false);
        }
    }

    pub fn shift(&mut self, by: f32) {
        self.settle.shift(by);
        if let Some(swipe) = &mut self.swipe {
            swipe.settle.shift(by);
        }
        if let Some(link) = &mut self.link {
            link.shift(by);
        }
    }

    pub fn snap_to(&mut self, stop: usize, target: f32) {
        self.swipe = None;
        self.link = None;
        self.contact = None;
        self.press = None;
        self.moved = false;
        self.chain_raw = None;
        self.stop = stop;
        self.mode = if stop == 0 {
            SheetMotionMode::Reveal { base: self.open.max(1.0), blend: None }
        } else {
            SheetMotionMode::Resize
        };
        self.settle.snap(target);
    }

    pub fn press(&mut self, payload: K, origin: f32, sign: f32, device_ns: u64, now_ns: u64) -> bool {
        if self.is_held() {
            return false;
        }
        let initial = self.sample(now_ns);
        if self.motion_mode_at(now_ns) == SheetMotionMode::Resize {
            self.mode = SheetMotionMode::Close { base: initial.min(self.open).max(1.0) };
        }
        let cancel_target = self.link.take().map_or_else(
            || self.swipe.as_ref().map_or_else(|| self.settle.target(), DirectSwipe::start),
            SheetLink::target,
        );
        let swipe = DirectSwipe::press_with_cancel(payload, origin, sign, initial, cancel_target, device_ns, now_ns);
        self.settle = swipe.settle();
        self.swipe = Some(swipe);
        self.contact = None;
        self.press = None;
        self.moved = false;
        self.chain_raw = None;
        true
    }

    pub fn is_full(&self, spec: &SettleSpec, now_ns: u64) -> bool {
        spec.reaches_full(self.sample(now_ns))
    }

    pub fn begin_chain(&mut self, payload: K, event: &PointerEvent, now_ns: u64) -> bool {
        if event.yields_to(self.press_id()) {
            return false;
        }
        if self.is_held() {
            self.swipe = None;
            self.contact = None;
            self.press = None;
        }
        if !self.press(payload, 0.0, 1.0, event.device_ns, now_ns) {
            return false;
        }
        self.contact = Some(event.source);
        self.press = Some(event.press_or_alloc());
        true
    }

    fn step_chain_raw(&mut self, spec: &SettleSpec, next_raw: f32, device_ns: u64, now_ns: u64, reduced: bool) {
        let Some(swipe) = self.swipe.as_mut() else { return };
        self.chain_raw = Some(next_raw);
        swipe.set_raw(spec, next_raw, device_ns, now_ns, reduced);
        self.settle = swipe.settle();
    }

    pub fn pre_scroll(&mut self, spec: &SettleSpec, source: PointerSource, delta: f32, device_ns: u64, now_ns: u64, reduced: bool) -> f32 {
        if !self.is_owned_by(source) || delta == 0.0 { return 0.0; }
        let max_stop = spec.edges()[1];
        let cur_raw = self.chain_raw.unwrap_or_else(|| spec.raw(self.sample(now_ns)));
        if cur_raw > max_stop + 1e-3 && delta < 0.0 {
            let used = delta.max(max_stop - cur_raw);
            self.step_chain_raw(spec, cur_raw + used, device_ns, now_ns, reduced);
            return used;
        }
        if cur_raw >= max_stop - 0.5 || delta < 0.0 {
            return 0.0;
        }
        let used = delta.min(max_stop - cur_raw);
        self.step_chain_raw(spec, cur_raw + used, device_ns, now_ns, reduced);
        used
    }

    #[allow(clippy::too_many_arguments)]
    pub fn post_scroll(&mut self, spec: &SettleSpec, source: PointerSource, delta: f32, allow_overshoot: bool, device_ns: u64, now_ns: u64, reduced: bool) -> f32 {
        if !self.is_owned_by(source) || delta == 0.0 { return 0.0; }
        if delta > 0.0 && !allow_overshoot { return 0.0; }
        let min_stop = spec.free[0];
        let cur_raw = self.chain_raw.unwrap_or_else(|| spec.raw(self.sample(now_ns)));
        let next_raw = if delta < 0.0 && spec.below == crate::settle::Zone::Locked {
            (cur_raw + delta).max(min_stop)
        } else {
            cur_raw + delta
        };
        self.step_chain_raw(spec, next_raw, device_ns, now_ns, reduced);
        delta
    }

    pub fn release_chain(&mut self, spec: &SettleSpec, source: PointerSource, handoff: ReleaseHandoff, began_by_scrolling: bool, now_ns: u64, reduced: bool) -> SheetTrackStep {
        if !self.is_owned_by(source) { return SheetTrackStep::Ignored; }
        let scroll_spec = began_by_scrolling.then(|| spec.clone().never_flinging_to_first_stop());
        let spec = scroll_spec.as_ref().unwrap_or(spec);
        self.contact = None;
        self.press = None;
        self.moved = false;
        self.chain_raw = None;
        let Some(mut swipe) = self.swipe.take() else { return SheetTrackStep::Ignored };
        let from = swipe.position(now_ns);
        let target = swipe.settle_from_handoff(spec, from, handoff.velocity[0], handoff.start_ns, now_ns, reduced);
        self.settle = swipe.settle();
        let stop = spec.stop_index(target);
        self.stop = stop;
        self.reseat_to_settle(spec, now_ns, reduced);
        SheetTrackStep::Released { target, stop }
    }

    pub fn finish_chain_at_full(&mut self, spec: &SettleSpec, source: PointerSource) -> bool {
        if !self.is_owned_by(source) { return false; }
        self.contact = None;
        self.press = None;
        self.moved = false;
        self.chain_raw = None;
        self.swipe = None;
        let max_ext = spec.edges()[1];
        self.stop = spec.stop_index(max_ext);
        self.settle.snap(max_ext);
        true
    }

    pub fn begin_grip(&mut self, payload: K, event: &PointerEvent, axis: usize, sign: f32) -> bool {
        if event.yields_to(self.press_id()) {
            return false;
        }
        if self.is_held() {
            self.swipe = None;
            self.contact = None;
            self.press = None;
        }
        let axis = axis.min(1);
        if !self.press(payload, event.pos[axis], sign, event.device_ns, event.now_ns) {
            return false;
        }
        self.contact = Some(event.source);
        self.press = Some(event.press_or_alloc());
        self.press_pos = event.pos;
        self.axis = axis;
        self.moved = matches!(event.gesture, Some(contact_gestures::Intent::Drag(_)));
        true
    }

    pub fn grip_pointer(&mut self, spec: &SettleSpec, event: &PointerEvent, reduced: bool) -> SheetTrackStep {
        if !self.holds(event) {
            return SheetTrackStep::Ignored;
        }
        let Some(swipe) = self.swipe.as_mut() else { return SheetTrackStep::Ignored };
        if !swipe.is_held() {
            return SheetTrackStep::Ignored;
        }
        let along = event.pos[self.axis];
        match event.phase {
            PointerPhase::Down => SheetTrackStep::Held,
            PointerPhase::Move => {
                if !self.moved {
                    if !event.moved_past(self.press_pos) {
                        return SheetTrackStep::Held;
                    }
                    self.moved = true;
                }
                swipe.drag(spec, along, event.device_ns, event.now_ns, reduced);
                self.settle = swipe.settle();
                SheetTrackStep::Moved
            }
            PointerPhase::Up => {
                self.contact = None;
                self.press = None;
                let was_moved = std::mem::take(&mut self.moved);
                if !was_moved {
                    swipe.cancel(spec, event.now_ns, reduced);
                    self.settle = swipe.settle();
                    self.swipe = None;
                    self.reseat_to_settle(spec, event.now_ns, reduced);
                    return SheetTrackStep::Tapped;
                }
                let step = swipe.pointer(spec, event, along, reduced);
                self.settle = swipe.settle();
                self.swipe = None;
                match step {
                    SwipeStep::Released { target, index } => {
                        self.stop = index;
                        self.reseat_to_settle(spec, event.now_ns, reduced);
                        SheetTrackStep::Released { target, stop: index }
                    }
                    _ => SheetTrackStep::Ignored,
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.contact = None;
                self.press = None;
                self.moved = false;
                swipe.cancel(spec, event.now_ns, reduced);
                self.settle = swipe.settle();
                self.swipe = None;
                self.reseat_to_settle(spec, event.now_ns, reduced);
                SheetTrackStep::Cancelled
            }
        }
    }

    pub fn cancel_owned(&mut self, spec: &SettleSpec, source: PointerSource, now_ns: u64, reduced: bool) -> bool {
        if !self.is_owned_by(source) { return false; }
        self.cancel_active(spec, now_ns, reduced)
    }

    pub fn cancel_active(&mut self, spec: &SettleSpec, now_ns: u64, reduced: bool) -> bool {
        self.contact = None;
        self.press = None;
        self.moved = false;
        self.chain_raw = None;
        let Some(mut swipe) = self.swipe.take() else { return false };
        swipe.cancel(spec, now_ns, reduced);
        self.settle = swipe.settle();
        self.reseat_to_settle(spec, now_ns, reduced);
        true
    }

    pub fn pointer(&mut self, spec: &SettleSpec, event: &PointerEvent, along: f32, reduced: bool) -> SwipeStep {
        let Some(swipe) = self.swipe.as_mut() else { return SwipeStep::Ignored };
        let step = swipe.pointer(spec, event, along, reduced);
        self.settle = swipe.settle();
        match step {
            SwipeStep::Released { index, .. } => {
                self.stop = index;
                self.swipe = None;
                self.contact = None;
                self.press = None;
                self.moved = false;
                self.reseat_to_settle(spec, event.now_ns, reduced);
            }
            SwipeStep::Cancelled => {
                self.swipe = None;
                self.contact = None;
                self.press = None;
                self.moved = false;
                self.reseat_to_settle(spec, event.now_ns, reduced);
            }
            SwipeStep::Ignored | SwipeStep::Held | SwipeStep::Moved => {}
        }
        step
    }

    pub fn finish(&mut self, now_ns: u64) -> bool {
        let done = match self.link {
            Some(link @ SheetLink::Transition { .. }) if !link.settling(now_ns) => {
                self.link = None;
                self.settle.snap(link.target());
                true
            }
            Some(_) => return false,
            None => match self.swipe.as_mut() {
                Some(swipe) => {
                    let done = swipe.finish(now_ns);
                    self.settle = swipe.settle();
                    done
                }
                None => self.settle.finish(now_ns),
            },
        };
        let mode = self.motion_mode_at(now_ns);
        if mode != self.mode {
            self.mode = mode;
            return true;
        }
        done
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SwipeDirection {
    Both,
    Positive,
    Negative,
}

impl SwipeDirection {
    pub const fn from_rtl_back(rtl: bool) -> Self {
        if rtl { Self::Negative } else { Self::Positive }
    }

    pub const fn matches(self, delta: f32) -> bool {
        match self {
            Self::Both => true,
            Self::Positive => delta > 0.0,
            Self::Negative => delta < 0.0,
        }
    }

    pub const fn sign(self) -> f32 {
        match self {
            Self::Negative => -1.0,
            Self::Both | Self::Positive => 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwipeClaimStart {
    pub origin: [f32; 2],
    pub lane: crate::ContactLane,
    pub device_ns: u64,
    pub now_ns: u64,
}

pub fn directional_swipe_claim<C: crate::Component>(
    leaf: &crate::RoutedHit<C::Target, C::Key>,
    rect: ctk_scene::Rect,
    down: &PointerEvent,
    axis: contact_gestures::Axis,
    direction: SwipeDirection,
    mut on_accept: impl for<'a> FnMut(&mut C::EventCtx<'a>, SwipeClaimStart, &PointerEvent) -> bool + Send + 'static,
) -> Option<crate::DirectionalClaim<C>>
where
    C::Target: Clone + Send + 'static,
    C::Key: Clone + Send + 'static,
{
    if !DirectSwipe::<()>::accepts_source(down.source) {
        return None;
    }
    let start = SwipeClaimStart {
        origin: down.pos,
        lane: crate::ContactLane::of(down.source),
        device_ns: down.device_ns,
        now_ns: down.now_ns,
    };
    let pressed = leaf.clone();
    Some(crate::DirectionalClaim {
        axes: [axis == contact_gestures::Axis::Horizontal, axis == contact_gestures::Axis::Vertical],
        track: Box::new(move |ctx, ev, moved_axis| {
            if moved_axis != axis {
                return crate::ClaimProgress::Declined;
            }
            let delta = match axis {
                contact_gestures::Axis::Horizontal => ev.pos[0] - start.origin[0],
                contact_gestures::Axis::Vertical => ev.pos[1] - start.origin[1],
            };
            if !direction.matches(delta) {
                return crate::ClaimProgress::Declined;
            }
            if on_accept(ctx, start, ev) {
                crate::ClaimProgress::Accepted((pressed.clone(), rect))
            } else {
                crate::ClaimProgress::Declined
            }
        }),
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSwipeTrack<K> {
    settle: DragSettle,
    swipe: Option<DirectSwipe<()>>,
    press: Option<PressId>,
    payload: Option<K>,
    committed: Option<bool>,
    generation: u64,
}

impl<K> Default for PageSwipeTrack<K> {
    fn default() -> Self { Self::new() }
}

impl<K> PageSwipeTrack<K> {
    pub fn new() -> Self {
        Self { settle: DragSettle::at(0.0), swipe: None, press: None, payload: None, committed: None, generation: 0 }
    }

    pub fn is_held(&self) -> bool { self.swipe.as_ref().is_some_and(DirectSwipe::is_held) }
    pub fn press_id(&self) -> Option<PressId> { self.is_held().then_some(self.press).flatten() }
    pub fn is_owned_by(&self, event: &PointerEvent) -> bool {
        self.is_held() && self.press.is_none_or(|owner| event.belongs_to(owner))
    }
    pub fn settling(&self, now_ns: u64) -> bool { self.settle().settling(now_ns) }
    pub fn is_active(&self) -> bool { self.payload.is_some() || self.is_held() || self.settle.is_moving() }
    pub fn sample(&self, now_ns: u64) -> f32 { self.settle().sample(now_ns) }
    pub fn target(&self) -> f32 { self.settle().target() }
    pub fn settle(&self) -> DragSettle { self.swipe.as_ref().map_or(self.settle, DirectSwipe::settle) }
    pub fn payload(&self) -> Option<&K> { self.payload.as_ref() }
    pub fn committed(&self) -> Option<bool> { self.committed }

    pub fn reuse_key(&self, _now_ns: u64) -> (u64, u32) {
        (self.generation, u32::from(self.is_held()))
    }

    pub fn press(&mut self, payload: K, origin: f32, sign: f32, device_ns: u64, now_ns: u64) {
        let initial = self.sample(now_ns);
        self.press_from(payload, origin, sign, initial, device_ns, now_ns);
    }

    pub fn press_from(&mut self, payload: K, origin: f32, sign: f32, initial: f32, device_ns: u64, now_ns: u64) {
        let swipe = DirectSwipe::press_with_cancel((), origin, sign, initial, 0.0, device_ns, now_ns);
        self.settle = swipe.settle();
        self.swipe = Some(swipe);
        self.press = None;
        self.payload = Some(payload);
        self.committed = None;
        self.generation = self.generation.wrapping_add(1);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn press_owned(&mut self, payload: K, press: PressId, origin: f32, sign: f32, initial: f32, device_ns: u64, now_ns: u64) {
        self.press_from(payload, origin, sign, initial, device_ns, now_ns);
        self.press = Some(press);
    }

    pub fn drag(&mut self, spec: &SettleSpec, along: f32, device_ns: u64, now_ns: u64, reduced: bool) -> Option<f32> {
        let swipe = self.swipe.as_mut()?;
        let shown = swipe.drag(spec, along, device_ns, now_ns, reduced)?;
        self.settle = swipe.settle();
        Some(shown)
    }

    pub fn pointer(&mut self, spec: &SettleSpec, event: &PointerEvent, along: f32, reduced: bool) -> SwipeStep {
        if let Some(owner) = self.press && !event.belongs_to(owner) {
            return SwipeStep::Ignored;
        }
        let Some(swipe) = self.swipe.as_mut() else { return SwipeStep::Ignored };
        let step = swipe.pointer(spec, event, along, reduced);
        self.settle = swipe.settle();
        match step {
            SwipeStep::Released { target, .. } => {
                self.committed = Some(target != 0.0);
                self.swipe = None;
                self.press = None;
                self.generation = self.generation.wrapping_add(1);
            }
            SwipeStep::Cancelled => {
                self.committed = Some(false);
                self.swipe = None;
                self.press = None;
                self.generation = self.generation.wrapping_add(1);
            }
            SwipeStep::Ignored | SwipeStep::Held | SwipeStep::Moved => {}
        }
        step
    }

    pub fn cancel(&mut self, spec: &SettleSpec, now_ns: u64, reduced: bool) -> bool {
        let Some(mut swipe) = self.swipe.take() else { return false };
        self.press = None;
        swipe.cancel(spec, now_ns, reduced);
        self.settle = swipe.settle();
        self.committed = Some(false);
        self.generation = self.generation.wrapping_add(1);
        true
    }

    pub fn apply_reduced_motion(&mut self, now_ns: u64) -> bool {
        if self.is_held() || !self.settling(now_ns) {
            return false;
        }
        let target = self.settle().target();
        self.swipe = None;
        self.press = None;
        self.settle.snap(target);
        self.generation = self.generation.wrapping_add(1);
        true
    }

    pub fn retarget_home(&mut self, spec: &SettleSpec, now_ns: u64, reduced: bool) {
        let was_held = self.is_held();
        self.press = None;
        if let Some(swipe) = self.swipe.take() {
            self.settle = swipe.settle();
        }
        self.committed = Some(false);
        self.generation = self.generation.wrapping_add(1);
        if reduced {
            self.settle.snap(0.0);
        } else if was_held {
            let from = self.settle.sample(now_ns);
            self.settle.snap(from);
            self.settle.spring_to(spec, from, 0.0, 0.0, now_ns, false);
        } else {
            self.settle.retarget(None, spec, 0.0, now_ns, false);
        }
    }

    pub fn rebase_after_commit(&mut self, delta: f32, spec: &SettleSpec, now_ns: u64, reduced: bool) {
        self.press = None;
        if let Some(swipe) = self.swipe.take() {
            self.settle = swipe.settle();
        }
        let rebased = self.settle.sample(now_ns) + delta;
        let velocity = self.settle.motion_velocity(now_ns);
        self.payload = None;
        self.committed = None;
        self.generation = self.generation.wrapping_add(1);
        if reduced || (spec.no_overshoot && ((delta > 0.0 && rebased <= 0.0) || (delta < 0.0 && rebased >= 0.0))) {
            self.settle.snap(0.0);
        } else {
            let mut rebased_spec = free_spec(spec.spring);
            rebased_spec.no_overshoot = spec.no_overshoot;
            self.settle.snap(rebased);
            self.settle.spring_to(&rebased_spec, rebased, 0.0, velocity, now_ns, false);
        }
    }

    pub fn snap_home(&mut self) {
        self.swipe = None;
        self.press = None;
        self.payload = None;
        self.committed = None;
        self.generation = self.generation.wrapping_add(1);
        self.settle.snap(0.0);
    }

    pub fn finish(&mut self, now_ns: u64) -> bool {
        if self.is_held() || self.settling(now_ns) {
            return false;
        }
        let settled = self.settle.finish(now_ns);
        let had_payload = self.payload.take().is_some();
        self.committed = None;
        if settled || had_payload {
            self.generation = self.generation.wrapping_add(1);
        }
        settled || had_payload
    }

    pub fn page_swipe(&self, current_page: &K) -> crate::overlay::PageSwipe
    where
        K: PartialEq,
    {
        match self.payload.as_ref() {
            None => crate::overlay::PageSwipe::Rest,
            Some(page) => crate::overlay::PageSwipe::Active {
                settle: self.settle(),
                back: self.committed,
                left: page != current_page,
            },
        }
    }

    pub fn page_swipe_with_rtl(&self, current_page: &K, rtl: bool) -> crate::overlay::PageSwipe
    where
        K: PartialEq,
    {
        match self.payload.as_ref() {
            None => crate::overlay::PageSwipe::Rest.with_rtl(rtl),
            Some(page) if !self.is_held() && let Some(back) = self.committed => {
                crate::overlay::PageSwipe::Settling {
                    settle: self.settle(),
                    back,
                    left: page != current_page,
                    rtl,
                }
            }
            Some(page) => crate::overlay::PageSwipe::Active {
                settle: self.settle(),
                back: self.committed,
                left: page != current_page,
            }
            .with_rtl(rtl),
        }
    }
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
    fn track_slot_ignores_events_from_other_contacts() {
        let vp = [800.0, 600.0];
        let mouse_primary = PointerSource::Mouse { button: crate::MouseButton::Primary };
        let others = [
            PointerSource::Touch { id: 1 },
            PointerSource::Pen { tool_id: 2 },
            PointerSource::Mouse { button: crate::MouseButton::Secondary },
        ];
        for settle_on_leave in [false, true] {
            let mut slot = None;
            let press = crate::PressId::alloc(mouse_primary);
            let down = PointerEvent::from_source(mouse_primary, PointerPhase::Down, [100.0, 50.0], vp, 0).with_press_id(Some(press));
            let track = |slot: &mut Option<DirectDrag<()>>, ev: &PointerEvent, allow_start: bool| {
                let start = || allow_start.then_some(((), [100.0, 50.0]));
                if settle_on_leave {
                    DirectDrag::track_slot_settle_on_leave(slot, start, ev, || 0)
                } else {
                    DirectDrag::track_slot(slot, start, ev, || 0)
                }
            };
            assert_eq!(track(&mut slot, &down, true), Some(DirectStep::Down));
            let mut held = [None; crate::dispatch::MAX_CAPTURED_PRESSES];
            held[0] = Some(press.serial);
            for other in others {
                for phase in [PointerPhase::Down, PointerPhase::Move, PointerPhase::Up, PointerPhase::Cancel, PointerPhase::Leave] {
                    let ev = PointerEvent::from_source(other, phase, [320.0, 120.0], vp, 16 * MS).with_presses(held);
                    assert_eq!(track(&mut slot, &ev, true), None, "settle={settle_on_leave} {other:?} {phase:?} must be ignored");
                    assert!(slot.as_ref().is_some_and(DirectDrag::is_held));
                    assert_eq!(slot.as_ref().unwrap().current(), [100.0, 50.0]);
                }
            }
            let mut later_mouse = [None; crate::dispatch::MAX_CAPTURED_PRESSES];
            later_mouse[0] = Some(crate::PressId::alloc(mouse_primary).serial);
            let after_the_mouse_ended = PointerEvent::from_source(others[0], PointerPhase::Down, [320.0, 120.0], vp, 24 * MS).with_presses(later_mouse);
            assert_eq!(track(&mut slot.clone(), &after_the_mouse_ended, true), Some(DirectStep::Down));
            let mv = PointerEvent::from_source(mouse_primary, PointerPhase::Move, [160.0, 50.0], vp, 32 * MS).with_press_id(Some(press));
            assert_eq!(track(&mut slot, &mv, false), Some(DirectStep::Move));
            assert_eq!(slot.as_ref().unwrap().current(), [160.0, 50.0]);
            let restart_press = crate::PressId::alloc(mouse_primary);
            let restart = PointerEvent::from_source(mouse_primary, PointerPhase::Down, [220.0, 50.0], vp, 40 * MS).with_press_id(Some(restart_press));
            assert_eq!(track(&mut slot, &restart, true), Some(DirectStep::Down));
            assert_eq!(slot.as_ref().unwrap().origin(), [220.0, 50.0]);
            let up = PointerEvent::from_source(mouse_primary, PointerPhase::Up, [260.0, 50.0], vp, 48 * MS).with_press_id(Some(restart_press));
            assert!(matches!(track(&mut slot, &up, false), Some(DirectStep::Up(_))));
            assert!(slot.as_ref().is_some_and(DirectDrag::is_released));
        }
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
            first_stop_fling: crate::FirstStopFling::Ordinary,
            no_overshoot: false,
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

    #[test]
    fn a_sheet_dragged_to_a_stop_that_slows_to_rest_before_the_lift_settles_on_the_stop_it_reached() {
        let spring = SpringParams::new(1.0, 1.0, 500.0);
        let touch = |phase, y: f32, t: u64| {
            PointerEvent::from_source(PointerSource::Touch { id: 1 }, phase, [200.0, y], [400.0, 800.0], t).with_device_ns(t)
        };
        for threshold in [300.0, 800.0] {
            let spec = SettleSpec::stops(vec![0.0, 180.0, 420.0], spring, threshold);
            for (travel, duration_ms, reached) in [(170.0f32, 120.0f32, (180.0, 1)), (170.0, 60.0, (180.0, 1)), (400.0, 100.0, (420.0, 2))] {
                for still in 0..=1 {
                    let mut swipe = DirectSwipe::press((), 500.0, -1.0, 0.0, 0, 0);
                    let frame = 8_333_333u64;
                    let (mut t, mut y) = (0u64, 500.0);
                    while ((t + frame) as f32) / 1e6 <= duration_ms + 0.01 {
                        t += frame;
                        y = 500.0 - crate::tests::eased_out(travel, duration_ms, t as f32 / 1e6);
                        swipe.pointer(&spec, &touch(PointerPhase::Move, y, t), y, false);
                    }
                    for _ in 0..still {
                        t += frame;
                        swipe.pointer(&spec, &touch(PointerPhase::Move, y, t), y, false);
                    }
                    assert_eq!(
                        swipe.pointer(&spec, &touch(PointerPhase::Up, y, t + 4 * MS), y, false),
                        SwipeStep::Released { target: reached.0, index: reached.1 },
                        "threshold {threshold}: {travel} pt eased out over {duration_ms} ms, {still} still moves, lifted at {}", 500.0 - y
                    );
                }
            }
        }
    }

    #[test]
    fn direct_swipe_three_stop_handles_nearest_fling_cancel_and_rubber_band() {
        let spring = SpringParams::new(1.0, 1.0, 500.0);
        let spec = SettleSpec::stops(vec![0.0, 180.0, 420.0], spring, 300.0)
            .overshooting_below(48.0)
            .overshooting_above(48.0);
        let touch = |phase, y: f32, t: u64| {
            PointerEvent::from_source(PointerSource::Touch { id: 1 }, phase, [200.0, y], [400.0, 800.0], t).with_device_ns(t)
        };

        assert!(DirectSwipe::<()>::accepts_source(PointerSource::Touch { id: 1 }));
        assert!(!DirectSwipe::<()>::accepts_source(PointerSource::Mouse { button: crate::MouseButton::Primary }));
        assert!(!DirectSwipe::<()>::accepts_source(PointerSource::Pen { tool_id: 1 }));

        let mut slow_low = DirectSwipe::press((), 500.0, -1.0, 0.0, 0, 0);
        assert_eq!(slow_low.pointer(&spec, &touch(PointerPhase::Move, 420.0, 200 * MS), 420.0, false), SwipeStep::Moved);
        assert_eq!(
            slow_low.pointer(&spec, &touch(PointerPhase::Up, 420.0, 400 * MS), 420.0, false),
            SwipeStep::Released { target: 0.0, index: 0 }
        );

        let mut slow_mid = DirectSwipe::press((), 500.0, -1.0, 0.0, 0, 0);
        assert_eq!(slow_mid.pointer(&spec, &touch(PointerPhase::Move, 390.0, 200 * MS), 390.0, false), SwipeStep::Moved);
        assert_eq!(
            slow_mid.pointer(&spec, &touch(PointerPhase::Up, 390.0, 400 * MS), 390.0, false),
            SwipeStep::Released { target: 180.0, index: 1 }
        );

        let mut fling_up = DirectSwipe::press((), 500.0, -1.0, 0.0, 0, 0);
        for step in 1..=3u64 {
            let y = 500.0 - step as f32 * 20.0;
            assert_eq!(fling_up.pointer(&spec, &touch(PointerPhase::Move, y, step * 16 * MS), y, false), SwipeStep::Moved);
        }
        assert_eq!(
            fling_up.pointer(&spec, &touch(PointerPhase::Up, 440.0, 56 * MS), 440.0, false),
            SwipeStep::Released { target: 180.0, index: 1 }
        );

        let mut fling_top = DirectSwipe::press((), 400.0, -1.0, 180.0, 0, 0);
        for step in 1..=3u64 {
            let y = 400.0 - step as f32 * 20.0;
            assert_eq!(fling_top.pointer(&spec, &touch(PointerPhase::Move, y, step * 16 * MS), y, false), SwipeStep::Moved);
        }
        assert_eq!(
            fling_top.pointer(&spec, &touch(PointerPhase::Up, 340.0, 56 * MS), 340.0, false),
            SwipeStep::Released { target: 420.0, index: 2 }
        );

        let mut cancelled = DirectSwipe::press((), 400.0, -1.0, 180.0, 0, 0);
        assert_eq!(cancelled.pointer(&spec, &touch(PointerPhase::Move, 270.0, 16 * MS), 270.0, false), SwipeStep::Moved);
        assert_eq!(cancelled.position(16 * MS), 310.0);
        assert_eq!(cancelled.pointer(&spec, &touch(PointerPhase::Cancel, 270.0, 32 * MS), 270.0, false), SwipeStep::Cancelled);
        assert!(!cancelled.is_held());
        assert_eq!(cancelled.target(), 180.0);
        assert!(cancelled.settling(32 * MS));
        assert!((cancelled.position(32 * MS) - 310.0).abs() < 1e-3);
        assert!(cancelled.position(64 * MS) < 310.0 && cancelled.position(64 * MS) > 180.0);
        assert_eq!(cancelled.position(2_000 * MS), 180.0);
        assert_eq!(cancelled.pointer(&spec, &touch(PointerPhase::Move, 200.0, 48 * MS), 200.0, false), SwipeStep::Ignored);

        let mut reduced_cancel = DirectSwipe::press((), 400.0, -1.0, 180.0, 0, 0);
        assert_eq!(reduced_cancel.pointer(&spec, &touch(PointerPhase::Move, 270.0, 16 * MS), 270.0, true), SwipeStep::Moved);
        assert_eq!(reduced_cancel.pointer(&spec, &touch(PointerPhase::Leave, 270.0, 32 * MS), 270.0, true), SwipeStep::Cancelled);
        assert!(!reduced_cancel.settling(32 * MS));
        assert_eq!(reduced_cancel.position(32 * MS), 180.0);

        let mut band = DirectSwipe::press((), 500.0, -1.0, 0.0, 0, 0);
        let below = band.drag(&spec, 700.0, 16 * MS, 16 * MS, false).unwrap();
        assert!(below < 0.0 && below > -48.0, "{below}");
        let above = band.drag(&spec, -120.0, 32 * MS, 32 * MS, false).unwrap();
        assert!(above > 420.0 && above < 468.0, "{above}");
        assert_eq!(
            band.pointer(&spec, &touch(PointerPhase::Up, -120.0, 48 * MS), -120.0, false),
            SwipeStep::Released { target: 420.0, index: 2 }
        );
    }

    #[test]
    fn sheet_track_reports_progress_retargets_mid_flight_and_honours_reduced_motion() {
        let spring = SpringParams::new(1.0, 1.0, 500.0);
        let spec = SettleSpec::stops(vec![0.0, 160.0, 320.0], spring, 300.0).overshooting_above(32.0);
        let touch = |phase, y: f32, t: u64| {
            PointerEvent::from_source(PointerSource::Touch { id: 2 }, phase, [180.0, y], [390.0, 844.0], t).with_device_ns(t)
        };

        let mut track = SheetTrack::<u8>::new(0.0, 0);
        track.set_reference_stops(0.0, 320.0);
        assert!(!track.is_held() && !track.settling(0));
        assert_eq!((track.stop(), track.target(), track.progress(0)), (0, 0.0, 0.0));

        track.animate_to(1, 160.0, spring, 0, false);
        assert_eq!((track.stop(), track.target()), (1, 160.0));
        assert!(track.settling(0));
        let mid_t = 40 * MS;
        let mid = track.sample(mid_t);
        assert!(mid > 0.0 && mid < 160.0, "{mid}");
        assert!((track.progress(mid_t) - mid / 320.0).abs() < 1e-5);

        track.animate_to(2, 320.0, spring, mid_t, false);
        assert_eq!((track.stop(), track.target()), (2, 320.0));
        assert!((track.sample(mid_t) - mid).abs() < 1e-3);
        assert!(track.sample(mid_t + 32 * MS) > mid);
        assert!(track.finish(2_000 * MS));
        assert!(!track.settling(2_000 * MS));
        assert_eq!((track.sample(2_000 * MS), track.progress(2_000 * MS)), (320.0, 1.0));

        track.press(7, 300.0, -1.0, 2_100 * MS, 2_100 * MS);
        assert!(track.is_held());
        assert_eq!(track.pointer(&spec, &touch(PointerPhase::Move, 440.0, 2_140 * MS), 440.0, false), SwipeStep::Moved);
        assert_eq!(track.sample(2_140 * MS), 180.0);
        assert_eq!(track.pointer(&spec, &touch(PointerPhase::Cancel, 440.0, 2_160 * MS), 440.0, false), SwipeStep::Cancelled);
        assert!(!track.is_held() && track.stop() == 2 && track.target() == 320.0);

        track.press(8, 300.0, -1.0, 3_000 * MS, 3_000 * MS);
        assert_eq!(track.pointer(&spec, &touch(PointerPhase::Move, 460.0, 3_200 * MS), 460.0, false), SwipeStep::Moved);
        assert_eq!(
            track.pointer(&spec, &touch(PointerPhase::Up, 460.0, 3_400 * MS), 460.0, false),
            SwipeStep::Released { target: 160.0, index: 1 }
        );
        assert_eq!((track.stop(), track.target()), (1, 160.0));

        track.animate_to(0, 0.0, spring, 3_500 * MS, true);
        assert!(!track.settling(3_500 * MS));
        assert_eq!((track.stop(), track.sample(3_500 * MS), track.progress(3_500 * MS)), (0, 0.0, 0.0));

        track.snap_to(1, 160.0);
        assert_eq!((track.stop(), track.sample(3_500 * MS), track.progress(3_500 * MS)), (1, 160.0, 0.5));
    }

    #[test]
    fn sheet_track_mid_flight_grab_cancel_returns_to_pre_grab_destination_stop() {
        let spring = SpringParams::new(1.0, 1.0, 500.0);
        let spec = SettleSpec::stops(vec![0.0, 160.0, 320.0], spring, 300.0);
        let touch = |phase, y: f32, t: u64| {
            PointerEvent::from_source(PointerSource::Touch { id: 3 }, phase, [180.0, y], [390.0, 844.0], t).with_device_ns(t)
        };

        let mut track = SheetTrack::<u8>::new(0.0, 0);
        track.animate_to(1, 160.0, spring, 0, false);
        let grab_t = 35 * MS;
        let grabbed = track.sample(grab_t);
        assert!(grabbed > 20.0 && grabbed < 130.0, "{grabbed}");

        track.press(1, 500.0, -1.0, grab_t, grab_t);
        assert!(track.is_held());
        assert!((track.sample(grab_t) - grabbed).abs() < 1e-3);
        assert_eq!(track.pointer(&spec, &touch(PointerPhase::Move, 480.0, grab_t + 16 * MS), 480.0, false), SwipeStep::Moved);
        assert!((track.sample(grab_t + 16 * MS) - (grabbed + 20.0)).abs() < 1e-3);

        let cancel_t = grab_t + 32 * MS;
        assert_eq!(track.pointer(&spec, &touch(PointerPhase::Cancel, 480.0, cancel_t), 480.0, false), SwipeStep::Cancelled);
        assert!(!track.is_held());
        assert_eq!(track.stop(), 1);
        assert_eq!(track.target(), 160.0);
        assert!(track.settling(cancel_t));
        assert!((track.sample(cancel_t) - (grabbed + 20.0)).abs() < 1e-3);
        assert_eq!(track.sample(cancel_t + 2_000 * MS), 160.0);

        let mut reduced = SheetTrack::<u8>::new(0.0, 0);
        reduced.animate_to(1, 160.0, spring, 0, false);
        let reduced_grab = reduced.sample(grab_t);
        assert!(reduced_grab > 20.0 && reduced_grab < 130.0, "{reduced_grab}");
        reduced.press(2, 500.0, -1.0, grab_t, grab_t);
        assert_eq!(reduced.pointer(&spec, &touch(PointerPhase::Move, 485.0, grab_t + 16 * MS), 485.0, true), SwipeStep::Moved);
        assert_eq!(reduced.pointer(&spec, &touch(PointerPhase::Leave, 485.0, cancel_t), 485.0, true), SwipeStep::Cancelled);
        assert_eq!((reduced.stop(), reduced.target(), reduced.sample(cancel_t)), (1, 160.0, 160.0));
        assert!(!reduced.settling(cancel_t));

        let mut direct = DirectSwipe::press_with_cancel((), 500.0, -1.0, 60.0, 160.0, 0, 0);
        assert_eq!(direct.start(), 160.0);
        assert_eq!(direct.pointer(&spec, &touch(PointerPhase::Move, 490.0, 16 * MS), 490.0, false), SwipeStep::Moved);
        assert_eq!(direct.position(16 * MS), 70.0);
        assert_eq!(direct.pointer(&spec, &touch(PointerPhase::Cancel, 490.0, 32 * MS), 490.0, false), SwipeStep::Cancelled);
        assert_eq!(direct.target(), 160.0);
        assert_eq!(direct.position(2_000 * MS), 160.0);
    }

    #[test]
    fn regrab_in_resistance_zone_preserves_shown_position_and_display_velocity() {
        let spring = SpringParams::new(1.0, 1.0, 500.0);
        let spec = SettleSpec::stops(vec![0.0, 160.0, 320.0], spring, 300.0)
            .overshooting_below(32.0)
            .overshooting_above(32.0);
        let touch = |phase, y: f32, t: u64| {
            PointerEvent::from_source(PointerSource::Touch { id: 4 }, phase, [180.0, y], [390.0, 844.0], t).with_device_ns(t)
        };

        let mut swipe = DirectSwipe::press((), 500.0, -1.0, 336.0, 0, 0);
        let zero_move = swipe.drag(&spec, 500.0, 16 * MS, 16 * MS, false).unwrap();
        assert!((zero_move - 336.0).abs() < 1e-3, "zero movement must stay at 336, got {zero_move}");
        assert!(swipe.finger.velocity_at(16 * MS)[0].abs() < 1e-2);

        let outward = swipe.drag(&spec, 480.0, 32 * MS, 32 * MS, false).unwrap();
        assert!(outward > 336.0 && outward < 352.0, "outward drag moves smoothly past 336: {outward}");
        let expected_v = (outward - 336.0) / 0.016 * std::f32::consts::SQRT_2;
        let measured_v = swipe.finger.velocity_at(32 * MS)[0];
        assert!((measured_v - expected_v).abs() < 1.0, "velocity fits display coordinates: {measured_v} vs {expected_v}");

        let back = swipe.drag(&spec, 500.0, 48 * MS, 48 * MS, false).unwrap();
        assert!((back - 336.0).abs() < 1e-3, "{back}");

        let mut tap_release = DirectSwipe::press((), 500.0, -1.0, 336.0, 0, 0);
        assert_eq!(
            tap_release.pointer(&spec, &touch(PointerPhase::Up, 500.0, 8 * MS), 500.0, false),
            SwipeStep::Released { target: 320.0, index: 2 }
        );
        assert!((tap_release.position(8 * MS) - 336.0).abs() < 1e-3);

        let mut below = DirectSwipe::press((), 500.0, -1.0, -16.0, 0, 0);
        let zero_below = below.drag(&spec, 500.0, 16 * MS, 16 * MS, false).unwrap();
        assert!((zero_below - (-16.0)).abs() < 1e-3, "{zero_below}");

        let mut track = SheetTrack::<u8>::new(320.0, 2);
        track.press(1, 500.0, -1.0, 0, 0);
        assert_eq!(track.pointer(&spec, &touch(PointerPhase::Move, 440.0, 16 * MS), 440.0, false), SwipeStep::Moved);
        let stretched = track.sample(16 * MS);
        assert!(stretched > 330.0 && stretched < 352.0, "{stretched}");
        assert_eq!(
            track.pointer(&spec, &touch(PointerPhase::Up, 440.0, 80 * MS), 440.0, false),
            SwipeStep::Released { target: 320.0, index: 2 }
        );
        let regrab_t = 96 * MS;
        let shown = track.sample(regrab_t);
        assert!(shown > 322.0 && shown < stretched, "{shown}");
        track.press(2, 400.0, -1.0, regrab_t, regrab_t);
        assert_eq!(track.pointer(&spec, &touch(PointerPhase::Move, 400.0, regrab_t + 16 * MS), 400.0, false), SwipeStep::Moved);
        assert!((track.sample(regrab_t + 16 * MS) - shown).abs() < 1e-3, "sheet regrab stays at {shown}, got {}", track.sample(regrab_t + 16 * MS));
        assert_eq!(track.pointer(&spec, &touch(PointerPhase::Cancel, 400.0, regrab_t + 32 * MS), 400.0, false), SwipeStep::Cancelled);
        assert_eq!((track.stop(), track.target()), (2, 320.0));
    }

    #[test]
    fn a_scroll_chain_that_began_by_scrolling_never_flings_a_sheet_closed() {
        let spec = SettleSpec::stops(vec![0.0, 320.0], SpringParams::new(1.0, 1.0, 500.0), 800.0).flinging_to_first_stop_at(700.0);
        let source = PointerSource::Touch { id: 1 };
        let release = |pulled: f32, began_by_scrolling: bool| {
            let mut track = SheetTrack::<u8>::new(320.0, 1);
            let down = PointerEvent::from_source(source, PointerPhase::Down, [0.0, 0.0], [400.0, 800.0], 0);
            assert!(track.begin_chain(1, &down, 0));
            assert_eq!(track.post_scroll(&spec, source, -pulled, true, 8 * MS, 8 * MS, false), -pulled);
            let handoff = ReleaseHandoff { from: [320.0 - pulled, 0.0], velocity: [-3000.0, 0.0], start_ns: 16 * MS };
            match track.release_chain(&spec, source, handoff, began_by_scrolling, 16 * MS, false) {
                SheetTrackStep::Released { stop, .. } => stop,
                step => panic!("the chain releases the sheet: {step:?}"),
            }
        };
        assert_eq!(release(100.0, false), 0, "a strong swipe the sheet started closes it");
        assert_eq!(release(100.0, true), 1, "a strong swipe that began by scrolling keeps the sheet open");
        assert_eq!(release(250.0, true), 0, "a sheet pulled nearest to closed still closes");
    }

    #[test]
    fn sheet_track_grip_handles_tap_slop_pointer_identity_cancel_and_invalidation() {
        let spring = SpringParams::new(1.0, 1.0, 500.0);
        let spec = SettleSpec::stops(vec![0.0, 160.0, 320.0], spring, 300.0).overshooting_above(32.0);
        let touch = |id, phase, y: f32, t: u64| {
            PointerEvent::from_source(PointerSource::Touch { id }, phase, [180.0, y], [390.0, 844.0], t).with_device_ns(t)
        };

        let mut track = SheetTrack::<u8>::new(160.0, 1);
        track.set_reference_stops(0.0, 320.0);

        let down = touch(1, PointerPhase::Down, 500.0, 0);
        track.begin_grip(1, &down, 1, -1.0);
        assert!(track.is_held() && !track.moved() && track.contact() == Some(PointerSource::Touch { id: 1 }));
        assert_eq!(track.grip_pointer(&spec, &touch(2, PointerPhase::Move, 400.0, 8 * MS), false), SheetTrackStep::Ignored);
        assert_eq!(track.grip_pointer(&spec, &touch(1, PointerPhase::Move, 497.0, 16 * MS), false), SheetTrackStep::Held);
        assert_eq!(track.sample(16 * MS), 160.0);
        assert_eq!(track.grip_pointer(&spec, &touch(1, PointerPhase::Up, 497.0, 32 * MS), false), SheetTrackStep::Tapped);
        assert!(!track.is_held() && !track.settling(32 * MS) && track.contact().is_none());
        assert_eq!((track.stop(), track.sample(32 * MS)), (1, 160.0));

        track.begin_grip(2, &touch(3, PointerPhase::Down, 500.0, 100 * MS), 1, -1.0);
        assert_eq!(track.grip_pointer(&spec, &touch(3, PointerPhase::Move, 370.0, 260 * MS), false), SheetTrackStep::Moved);
        assert!(track.moved());
        assert_eq!(track.sample(260 * MS), 290.0);
        assert_eq!(
            track.grip_pointer(&spec, &touch(3, PointerPhase::Up, 370.0, 400 * MS), false),
            SheetTrackStep::Released { target: 320.0, stop: 2 }
        );
        assert_eq!((track.stop(), track.target()), (2, 320.0));
        assert!(track.finish(2_500 * MS));

        track.begin_grip(3, &touch(4, PointerPhase::Down, 300.0, 2_600 * MS), 1, -1.0);
        assert_eq!(track.grip_pointer(&spec, &touch(4, PointerPhase::Move, 380.0, 2_620 * MS), false), SheetTrackStep::Moved);
        assert_eq!(track.sample(2_620 * MS), 240.0);
        assert_eq!(track.grip_pointer(&spec, &touch(4, PointerPhase::Cancel, 380.0, 2_640 * MS), false), SheetTrackStep::Cancelled);
        assert!(!track.is_held() && track.contact().is_none());
        assert_eq!((track.stop(), track.target()), (2, 320.0));
        assert!(track.settling(2_640 * MS) && (track.sample(2_640 * MS) - 240.0).abs() < 1e-3);
        assert_eq!(track.sample(4_600 * MS), 320.0);

        track.begin_grip(4, &touch(5, PointerPhase::Down, 300.0, 5_000 * MS), 1, -1.0);
        assert_eq!(track.grip_pointer(&spec, &touch(5, PointerPhase::Move, 360.0, 5_020 * MS), false), SheetTrackStep::Moved);
        assert!(track.cancel_active(&spec, 5_040 * MS, false));
        assert!(!track.is_held() && track.contact().is_none() && track.target() == 320.0);
        assert!(!track.cancel_active(&spec, 5_060 * MS, false));
    }

    #[test]
    fn sheet_track_grip_pickup_seats_from_its_own_motion_at_the_input_time() {
        let touch = |phase, y: f32, t: u64| {
            PointerEvent::from_source(PointerSource::Touch { id: 1 }, phase, [180.0, y], [390.0, 844.0], t).with_device_ns(t)
        };
        let spring = SpringParams::new(0.9, 1.0, 700.0);
        let spec = SettleSpec::stops(vec![0.0, 320.0], spring, 300.0);
        let mut track = SheetTrack::<u8>::new(0.0, 0);
        track.set_reference_stops(0.0, 320.0);
        track.animate_to(1, 320.0, spring, 0, false);
        let revealing = track.motion_mode_at(0);
        assert!(matches!(revealing, SheetMotionMode::Reveal { .. }), "opening from closed reveals: {revealing:?}");
        let (at, extent) = (40 * MS, track.sample(40 * MS));
        assert!(extent > 10.0 && extent < 310.0, "the reveal is mid-flight at +40 ms: {extent}");
        assert!(track.begin_grip(1, &touch(PointerPhase::Down, 500.0, at), 1, -1.0));
        assert_eq!((track.motion_mode_at(at), track.sample(at)), (revealing, extent), "a pickup keeps the motion and extent sampled at its own time");
        assert!(track.cancel_active(&spec, at, true));
        track.snap_to(1, 320.0);
        track.animate_to(1, 200.0, spring, 100 * MS, false);
        let resized = track.sample(120 * MS);
        assert!(track.begin_grip(1, &touch(PointerPhase::Down, 500.0, 120 * MS), 1, -1.0));
        assert_eq!((track.motion_mode_at(120 * MS), track.sample(120 * MS)), (SheetMotionMode::Close { base: resized }, resized));
    }

    #[test]
    fn a_finished_reveal_links_progress_at_its_end_whether_or_not_finish_ran() {
        let spring = SpringParams::new(0.9, 1.0, 700.0);
        for reduced in [false, true] {
            let mut track = SheetTrack::<u8>::new(0.0, 0);
            track.set_reference_stops(0.0, 320.0);
            track.animate_to(1, 320.0, spring, 0, reduced);
            let end = (0..=1500).map(|t| t * MS).find(|t| !track.settling(*t)).expect("the reveal ends");
            if end > 0 {
                assert!([0.0, 0.3].iter().all(|p| !track.links_progress(320.0, *p, end - MS)), "reduced {reduced}: still revealing 1 ms before the end");
            }
            let before = [0.0, 0.3].map(|p| track.links_progress(320.0, p, end));
            let _ = track.finish(end);
            let after = [0.0, 0.3].map(|p| track.links_progress(320.0, p, end));
            assert_eq!((before, after), ([true, true], [true, true]), "reduced {reduced}: the end of the reveal links both before and after finish at {end}");
            assert_eq!(track.motion_mode_at(end), SheetMotionMode::Resize);
        }
        let mut blending = SheetTrack::<u8>::new(0.0, 0);
        blending.set_reference_stops(0.0, 320.0);
        blending.animate_to(1, 320.0, spring, 0, false);
        let mid = 60 * MS;
        blending.animate_to(1, 200.0, spring, mid, false);
        assert!(matches!(blending.motion_mode_at(mid), SheetMotionMode::Reveal { blend: Some(_), .. }), "retargeting a reveal blends the glass: {:?}", blending.motion_mode_at(mid));
        let settled = (0..=3000).map(|t| mid + t * MS).find(|t| !blending.settling(*t)).expect("the blend ends");
        assert!(!blending.links_progress(200.0, 0.3, settled - MS) && blending.links_progress(200.0, 0.3, settled), "a blending reveal links once its blend and spring are over");
    }

    #[test]
    fn page_swipe_track_springs_home_on_refusal_regrab_and_menu_page_swipe() {
        let spring = SpringParams::new(1.0, 1.0, 500.0);
        let pager_spec = SettleSpec::stops(vec![-390.0, 0.0, 390.0], spring, 300.0)
            .overshooting_below(39.0)
            .overshooting_above(39.0);
        let touch = |phase, x: f32, t: u64| {
            PointerEvent::from_source(PointerSource::Touch { id: 1 }, phase, [x, 400.0], [390.0, 844.0], t).with_device_ns(t)
        };

        let mut pager = PageSwipeTrack::<usize>::new();
        assert!(!pager.is_active() && pager.sample(0) == 0.0);
        pager.press(0, 300.0, -1.0, 0, 0);
        assert_eq!(pager.drag(&pager_spec, 160.0, 16 * MS, 16 * MS, false), Some(140.0));
        assert_eq!(
            pager.pointer(&pager_spec, &touch(PointerPhase::Up, 80.0, 32 * MS), 80.0, false),
            SwipeStep::Released { target: 390.0, index: 2 }
        );
        assert_eq!(pager.committed(), Some(true));
        let mid_t = 56 * MS;
        let mid = pager.sample(mid_t);
        assert!(mid > 220.0 && mid < 390.0, "{mid}");

        pager.retarget_home(&pager_spec, mid_t, false);
        assert_eq!((pager.target(), pager.committed()), (0.0, Some(false)));
        assert!(pager.settling(mid_t) && (pager.sample(mid_t) - mid).abs() < 1e-3);
        let returning = pager.sample(mid_t + 32 * MS);
        assert!(returning > 0.0 && returning < mid, "{returning} vs {mid}");

        pager.press(0, 200.0, -1.0, mid_t + 32 * MS, mid_t + 32 * MS);
        assert!(pager.is_held());
        assert_eq!(pager.pointer(&pager_spec, &touch(PointerPhase::Cancel, 200.0, mid_t + 48 * MS), 200.0, false), SwipeStep::Cancelled);
        assert_eq!(pager.target(), 0.0);
        assert!(pager.finish(mid_t + 2_000 * MS));
        assert!(!pager.is_active() && pager.sample(mid_t + 2_000 * MS) == 0.0);

        let edge_spec = SettleSpec::stops(vec![0.0, 390.0], spring, 300.0).overshooting_below(39.0);
        pager.press_from(0, 200.0, -1.0, -19.5, 0, 0);
        let held = pager.drag(&edge_spec, 200.0, 16 * MS, 16 * MS, false).unwrap();
        assert!((held - (-19.5)).abs() < 1e-3, "regrab in resistance zone stays at -19.5, got {held}");
        pager.snap_home();
        assert!(!pager.is_active() && pager.sample(16 * MS) == 0.0);

        let menu_spec = SettleSpec::stops(vec![0.0, 360.0], spring, 300.0);
        let mut menu = PageSwipeTrack::<u64>::new();
        assert_eq!(menu.page_swipe(&2), crate::overlay::PageSwipe::Rest);
        menu.press(2, 40.0, 1.0, 0, 0);
        assert_eq!(menu.pointer(&menu_spec, &touch(PointerPhase::Move, 240.0, 16 * MS), 240.0, false), SwipeStep::Moved);
        assert!(matches!(menu.page_swipe(&2), crate::overlay::PageSwipe::Active { back: None, left: false, .. }));
        assert_eq!(
            menu.pointer(&menu_spec, &touch(PointerPhase::Up, 260.0, 32 * MS), 260.0, false),
            SwipeStep::Released { target: 360.0, index: 1 }
        );
        assert!(matches!(menu.page_swipe(&2), crate::overlay::PageSwipe::Active { back: Some(true), left: false, .. }));
        assert!(matches!(menu.page_swipe(&1), crate::overlay::PageSwipe::Active { back: Some(true), left: true, .. }));
        assert!(!menu.finish(48 * MS));
        assert!(menu.finish(2_000 * MS));
        assert_eq!(menu.page_swipe(&1), crate::overlay::PageSwipe::Rest);
    }

    #[test]
    fn direct_swipe_cancel_immediate_snaps_back_without_a_spring() {
        let spring = SpringParams::new(1.0, 1.0, 500.0);
        let spec = SettleSpec::stops(vec![0.0, 400.0], spring, 300.0);
        let touch = |phase, x: f32, t: u64| {
            PointerEvent::from_source(PointerSource::Touch { id: 1 }, phase, [x, 200.0], [400.0, 600.0], t).with_device_ns(t)
        };

        let mut swipe = DirectSwipe::press(1u64, 40.0, 1.0, 0.0, 0, 0);
        assert_eq!(swipe.pointer_immediate_cancel(&spec, &touch(PointerPhase::Move, 140.0, 16 * MS), 140.0, false), SwipeStep::Moved);
        assert_eq!(swipe.position(16 * MS), 100.0);
        assert_eq!(swipe.pointer_immediate_cancel(&spec, &touch(PointerPhase::Cancel, 140.0, 32 * MS), 140.0, false), SwipeStep::Cancelled);
        assert!(!swipe.is_held() && !swipe.settling(32 * MS));
        assert_eq!((swipe.position(32 * MS), swipe.target()), (0.0, 0.0));

        let mut direct = DirectSwipe::press(2u64, 40.0, 1.0, 0.0, 0, 0);
        let _ = direct.drag(&spec, 140.0, 16 * MS, 16 * MS, false);
        assert_eq!(direct.cancel_immediate(&spec, 32 * MS), 0.0);
        assert!(!direct.is_held() && !direct.settling(32 * MS));
        assert_eq!(direct.position(32 * MS), 0.0);
    }

    #[test]
    fn page_swipe_track_rebase_after_commit_shifts_smoothly_without_jump() {
        let spring = SpringParams::new(1.0, 1.0, 500.0);
        let stride = 322.0;
        let spec = SettleSpec::stops(vec![-stride, 0.0, stride], spring, 300.0)
            .overshooting_below(32.0)
            .overshooting_above(32.0);
        let touch = |phase, x: f32, t: u64| {
            PointerEvent::from_source(PointerSource::Touch { id: 1 }, phase, [x, 400.0], [322.0, 844.0], t).with_device_ns(t)
        };

        let mut pager = PageSwipeTrack::<usize>::new();
        pager.press(0, 300.0, 1.0, 0, 0);
        assert_eq!(pager.drag(&spec, 220.0, 16 * MS, 16 * MS, false), Some(-80.0));
        assert_eq!(
            pager.pointer(&spec, &touch(PointerPhase::Up, 200.0, 32 * MS), 200.0, false),
            SwipeStep::Released { target: -stride, index: 0 }
        );
        assert_eq!(pager.committed(), Some(true));

        let mid_t = 40 * MS;
        let before = pager.sample(mid_t);
        let velocity = pager.settle().motion_velocity(mid_t);
        assert!(before < -90.0 && before > -stride, "{before}");
        assert!(velocity < -100.0, "{velocity}");

        pager.rebase_after_commit(stride, &spec, mid_t, false);
        assert!(pager.payload().is_none() && pager.committed().is_none());
        assert_eq!(pager.target(), 0.0);
        assert!(pager.is_active() && pager.settling(mid_t));
        assert!((pager.sample(mid_t) - (before + stride)).abs() < 1e-3);

        let rebased = before + stride;
        let mut zero_vel = DragSettle::at(rebased);
        zero_vel.spring_to(&free_spec(spring), rebased, 0.0, 0.0, mid_t, false);
        let next = pager.sample(mid_t + 16 * MS);
        assert!(next < rebased && next < zero_vel.sample(mid_t + 16 * MS), "{next} vs {}", zero_vel.sample(mid_t + 16 * MS));
        assert!(pager.finish(mid_t + 2_000 * MS));
        assert!(!pager.is_active() && pager.sample(mid_t + 2_000 * MS) == 0.0);

        let mut reduced = PageSwipeTrack::<usize>::new();
        reduced.press(0, 300.0, 1.0, 0, 0);
        assert_eq!(reduced.drag(&spec, 220.0, 16 * MS, 16 * MS, false), Some(-80.0));
        assert_eq!(
            reduced.pointer(&spec, &touch(PointerPhase::Up, 200.0, 32 * MS), 200.0, false),
            SwipeStep::Released { target: -stride, index: 0 }
        );
        reduced.rebase_after_commit(stride, &spec, 40 * MS, true);
        assert!(!reduced.is_active() && !reduced.settling(40 * MS) && reduced.sample(40 * MS) == 0.0);
        assert_eq!(reduced.page_swipe_with_rtl(&0, true), crate::overlay::PageSwipe::RestRtl);
    }

    #[test]
    fn directional_swipe_claim_gates_source_axis_direction_and_hands_off_start_timing() {
        use std::sync::{Arc, Mutex};
        use crate::{BuildInputs, ClaimProgress, Component, ContactLane, PaintCtx, RoutedHit};
        use contact_gestures::Axis;
        use ctk_scene::Rect;

        struct Dummy;
        impl Component for Dummy {
            type Key = u8;
            type Target = u8;
            type Msg = ();
            type BuildCtx<'a> = ();
            type EventCtx<'a> = bool;
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        }

        let leaf = RoutedHit { owner: 1u8, target: 7u8 };
        let rect = Rect::new(0.0, 0.0, 390.0, 844.0);
        let mouse_down = PointerEvent::mouse(crate::MouseButton::Primary, PointerPhase::Down, [100.0, 200.0], [390.0, 844.0], 10 * MS);
        assert!(directional_swipe_claim::<Dummy>(&leaf, rect, &mouse_down, Axis::Horizontal, SwipeDirection::Both, |_, _, _| true).is_none());

        let touch_down = PointerEvent::from_source(PointerSource::Touch { id: 3 }, PointerPhase::Down, [100.0, 200.0], [390.0, 844.0], 12 * MS)
            .with_device_ns(10 * MS);
        let seen = Arc::new(Mutex::new(None));
        let seen_cb = seen.clone();
        let mut claim = directional_swipe_claim::<Dummy>(
            &leaf,
            rect,
            &touch_down,
            Axis::Horizontal,
            SwipeDirection::from_rtl_back(false),
            move |allow, start, ev| {
                if !*allow {
                    return false;
                }
                *seen_cb.lock().unwrap() = Some((start, ev.pos));
                true
            },
        )
        .expect("touch down creates claim");

        let mut allow = true;
        let move_up = PointerEvent::from_source(PointerSource::Touch { id: 3 }, PointerPhase::Move, [100.0, 150.0], [390.0, 844.0], 20 * MS);
        assert!(matches!((claim.track)(&mut allow, &move_up, Axis::Vertical), ClaimProgress::Declined));

        let move_left = PointerEvent::from_source(PointerSource::Touch { id: 3 }, PointerPhase::Move, [70.0, 200.0], [390.0, 844.0], 22 * MS);
        assert!(matches!((claim.track)(&mut allow, &move_left, Axis::Horizontal), ClaimProgress::Declined));

        allow = false;
        let move_right = PointerEvent::from_source(PointerSource::Touch { id: 3 }, PointerPhase::Move, [140.0, 200.0], [390.0, 844.0], 24 * MS);
        assert!(matches!((claim.track)(&mut allow, &move_right, Axis::Horizontal), ClaimProgress::Declined));

        allow = true;
        let accepted = (claim.track)(&mut allow, &move_right, Axis::Horizontal);
        assert!(matches!(accepted, ClaimProgress::Accepted((ref hit, r)) if *hit == leaf && r == rect));
        assert_eq!(
            *seen.lock().unwrap(),
            Some((
                SwipeClaimStart {
                    origin: [100.0, 200.0],
                    lane: ContactLane::Touch,
                    device_ns: 10 * MS,
                    now_ns: 12 * MS,
                },
                [140.0, 200.0],
            ))
        );

        let mut rtl_claim = directional_swipe_claim::<Dummy>(
            &leaf,
            rect,
            &touch_down,
            Axis::Horizontal,
            SwipeDirection::from_rtl_back(true),
            |_, _, _| true,
        )
        .unwrap();
        assert!(matches!((rtl_claim.track)(&mut allow, &move_right, Axis::Horizontal), ClaimProgress::Declined));
        assert!(matches!((rtl_claim.track)(&mut allow, &move_left, Axis::Horizontal), ClaimProgress::Accepted(_)));

        let spring = SpringParams::new(1.0, 1.0, 500.0);
        let spec = SettleSpec::stops(vec![0.0, 360.0], spring, 300.0);
        let mut menu = PageSwipeTrack::<u64>::new();
        let k_rest = menu.reuse_key(0);
        menu.press(2, 40.0, 1.0, 0, 0);
        let k_drag1 = menu.reuse_key(0);
        assert_ne!(k_drag1, k_rest);
        let mv1 = PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Move, [80.0, 200.0], [360.0, 800.0], 16 * MS).with_device_ns(16 * MS);
        assert_eq!(menu.pointer(&spec, &mv1, 80.0, false), SwipeStep::Moved);
        let k_drag2 = menu.reuse_key(16 * MS);
        assert_eq!(k_drag2, k_drag1);
        let mv2 = PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Move, [230.0, 200.0], [360.0, 800.0], 32 * MS).with_device_ns(32 * MS);
        assert_eq!(menu.pointer(&spec, &mv2, 230.0, false), SwipeStep::Moved);
        let k_drag3 = menu.reuse_key(32 * MS);
        assert_eq!(k_drag3, k_drag1);
        let up = PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Up, [240.0, 200.0], [360.0, 800.0], 48 * MS).with_device_ns(48 * MS);
        assert_eq!(menu.pointer(&spec, &up, 240.0, false), SwipeStep::Released { target: 360.0, index: 1 });
        let k_settle1 = menu.reuse_key(48 * MS);
        let k_settle2 = menu.reuse_key(80 * MS);
        let k_settle3 = menu.reuse_key(112 * MS);
        assert_ne!(k_settle1, k_drag3);
        assert_eq!(k_settle1, k_settle2);
        assert_eq!(k_settle2, k_settle3);
        assert!(matches!(
            menu.page_swipe_with_rtl(&1, true),
            crate::overlay::PageSwipe::Settling { back: true, left: true, rtl: true, .. }
        ));
        assert!(menu.finish(2_000 * MS));
        assert_ne!(menu.reuse_key(2_000 * MS), k_settle3);
    }

    #[test]
    fn page_swipe_track_rebase_after_commit_respects_no_overshoot_without_crossing_zero() {
        let stride = 390.0f32;
        let spec = SettleSpec::stops(vec![-stride, 0.0, stride], crate::settle::CAROUSEL_SPRING, 300.0).no_overshoot();
        let touch = |phase, x: f32, t: u64| {
            PointerEvent::from_source(PointerSource::Touch { id: 1 }, phase, [x, 400.0], [stride, 844.0], t).with_device_ns(t)
        };

        let mut track = PageSwipeTrack::<usize>::new();
        track.press(0, 360.0, 1.0, 0, 0);
        for step in 1..=6u64 {
            let x = 360.0 - 50.0 * step as f32;
            let t = step * 8 * MS;
            assert_eq!(track.pointer(&spec, &touch(PointerPhase::Move, x, t), x, false), SwipeStep::Moved);
        }
        let release_ns = 56 * MS;
        assert_eq!(
            track.pointer(&spec, &touch(PointerPhase::Up, 20.0, release_ns), 20.0, false),
            SwipeStep::Released { target: -stride, index: 0 }
        );

        let rebase_ns = release_ns + 4 * MS;
        let before_pos = track.sample(rebase_ns);
        let before_vel = track.settle().motion_velocity(rebase_ns);
        assert!(before_pos < -300.0 && before_pos > -stride, "before_pos={before_pos}");
        assert!(before_vel < -2500.0, "before_vel={before_vel}");

        track.rebase_after_commit(stride, &spec, rebase_ns, false);
        let rebased_start = before_pos + stride;
        assert!((track.sample(rebase_ns) - rebased_start).abs() < 1e-3);
        assert!((track.settle().motion_velocity(rebase_ns) - before_vel).abs() < 1e-2);

        let mut prev = rebased_start;
        let mut finished_at = None;
        for step in 1..=200u64 {
            let t = rebase_ns + step * MS;
            let pos = track.sample(t);
            assert!(pos >= 0.0 && pos <= rebased_start + 1e-4, "crossed bounds at {step}ms: {pos}");
            assert!(pos <= prev + 1e-5, "non-monotonic after rebase at {step}ms: {pos} > {prev}");
            prev = pos;
            if !track.settling(t) {
                finished_at = Some(t);
                break;
            }
        }
        let end = finished_at.expect("rebased no-overshoot settle completes");
        assert_eq!(track.sample(end), 0.0);
        assert_eq!(track.settle().motion_velocity(end), 0.0);
        assert!(track.finish(end));

        let mut already_at_stop = PageSwipeTrack::<usize>::new();
        already_at_stop.press(0, 360.0, 1.0, 0, 0);
        assert_eq!(already_at_stop.pointer(&spec, &touch(PointerPhase::Move, 60.0, 8 * MS), 60.0, false), SwipeStep::Moved);
        assert_eq!(
            already_at_stop.pointer(&spec, &touch(PointerPhase::Up, 10.0, 16 * MS), 10.0, false),
            SwipeStep::Released { target: -stride, index: 0 }
        );
        let settled_ns = 500 * MS;
        assert!(!already_at_stop.settling(settled_ns));
        already_at_stop.rebase_after_commit(stride, &spec, settled_ns, false);
        assert!(!already_at_stop.settling(settled_ns));
        assert_eq!(already_at_stop.sample(settled_ns), 0.0);

        let mut reverse_at_stop = PageSwipeTrack::<usize>::new();
        reverse_at_stop.press(1, 30.0, 1.0, 0, 0);
        assert_eq!(reverse_at_stop.pointer(&spec, &touch(PointerPhase::Move, 330.0, 8 * MS), 330.0, false), SwipeStep::Moved);
        assert_eq!(
            reverse_at_stop.pointer(&spec, &touch(PointerPhase::Up, 380.0, 16 * MS), 380.0, false),
            SwipeStep::Released { target: stride, index: 2 }
        );
        reverse_at_stop.rebase_after_commit(-stride, &spec, settled_ns, false);
        assert!(!reverse_at_stop.settling(settled_ns));
        assert_eq!(reverse_at_stop.sample(settled_ns), 0.0);
    }

    #[test]
    fn sheet_track_rejects_competing_begins_and_validates_contact_source() {
        let spec = SettleSpec::stops(
            vec![0.0, 300.0, 600.0],
            SpringParams::new(1.0, 1.0, 300.0),
            800.0,
        );
        let a = PointerSource::Touch { id: 1 };
        let b = PointerSource::Touch { id: 2 };
        let pa = PressId::alloc(a);
        let pb = PressId::alloc(b);
        let ev = |press: PressId, phase, y, ms: u64| {
            PointerEvent::from_source(press.source, phase, [100.0, y], [390.0, 844.0], ms * MS)
                .with_device_ns(ms * MS)
                .with_press_id(Some(press))
        };
        let mut track = SheetTrack::new(300.0, 1);
        track.begin_grip(1u8, &ev(pa, PointerPhase::Down, 400.0, 10), 1, -1.0);
        assert!(track.is_held());
        assert_eq!(track.contact(), Some(a));

        track.begin_grip(1u8, &ev(pb, PointerPhase::Down, 500.0, 20).with_held(pa), 1, -1.0);
        assert_eq!(track.contact(), Some(a), "a competing begin_grip cannot take over an active drag");

        assert_eq!(track.grip_pointer(&spec, &ev(pb, PointerPhase::Move, 300.0, 30).with_held(pa), true), SheetTrackStep::Ignored);
        assert_eq!(track.grip_pointer(&spec, &ev(pb, PointerPhase::Up, 300.0, 40).with_held(pa), true), SheetTrackStep::Ignored);
        assert!(track.is_held());

        assert_eq!(track.grip_pointer(&spec, &ev(pa, PointerPhase::Move, 350.0, 50), true), SheetTrackStep::Moved);
        assert!(track.sample(50 * MS) > 330.0);
        assert!(matches!(track.grip_pointer(&spec, &ev(pa, PointerPhase::Up, 350.0, 60), true), SheetTrackStep::Released { .. }));
        assert!(!track.is_held());

        let mut bare = SheetTrack::new(300.0, 1);
        bare.press(1u8, 400.0, -1.0, 10 * MS, 10 * MS);
        assert_eq!(bare.grip_pointer(&spec, &ev(pb, PointerPhase::Up, 400.0, 20), true), SheetTrackStep::Ignored);
        assert!(bare.is_held());
    }

    #[test]
    fn sheet_track_honors_router_accepted_drag_below_slop_without_tapping() {
        let spec = SettleSpec::stops(
            vec![0.0, 390.0, 658.0],
            SpringParams::new(1.0, 1.0, 300.0),
            800.0,
        );
        let source = PointerSource::Touch { id: 7 };
        let ev = |phase, y, ms: u64, accepted: bool| {
            let mut e = PointerEvent::from_source(source, phase, [48.0, y], [390.0, 844.0], ms * MS)
                .with_device_ns(ms * MS)
                .with_slop(20.0);
            if accepted {
                e.gesture = Some(contact_gestures::Intent::Drag(contact_gestures::Axis::Vertical));
            }
            e
        };
        let mut accepted = SheetTrack::new(390.0, 1);
        assert!(accepted.begin_grip(1u8, &ev(PointerPhase::Down, 434.0, 10, true), 1, -1.0));
        assert_eq!(accepted.grip_pointer(&spec, &ev(PointerPhase::Move, 449.0, 26, true), true), SheetTrackStep::Moved);
        assert!(matches!(
            accepted.grip_pointer(&spec, &ev(PointerPhase::Up, 449.0, 42, true), true),
            SheetTrackStep::Released { .. }
        ));

        let mut direct = SheetTrack::new(390.0, 1);
        assert!(direct.begin_grip(1u8, &ev(PointerPhase::Down, 446.0, 10, false), 1, -1.0));
        assert_eq!(direct.grip_pointer(&spec, &ev(PointerPhase::Move, 461.0, 26, false), true), SheetTrackStep::Held);
        assert_eq!(direct.grip_pointer(&spec, &ev(PointerPhase::Up, 461.0, 42, false), true), SheetTrackStep::Tapped);
    }

    #[test]
    fn sheet_track_linked_transition_and_progress_own_extent_across_interrupts_and_reduced_motion() {
        let curve = crate::anim::Transition::new(
            crate::anim::AnimProp::Opacity,
            crate::anim::Curve::EASE_OUT_CUBIC,
            std::time::Duration::from_millis(200),
        );
        let spring = SpringParams::new(0.9, 1.0, 500.0);
        let mut track = SheetTrack::<u8>::new(400.0, 1);
        track.set_reference_stops(0.0, 400.0);

        track.link_transition(1, 700.0, curve, 10 * MS, 10 * MS, false);
        assert!(track.is_linked());
        assert!(track.settling(10 * MS));
        assert_eq!(track.sample(10 * MS), 400.0);
        assert_eq!(track.target(), 700.0);
        let mid_t = 90 * MS;
        let expected_mid = 400.0 + 300.0 * curve.progress(mid_t - 10 * MS).unwrap();
        assert!((track.sample(mid_t) - expected_mid).abs() < 1e-3);
        assert_eq!(track.progress(mid_t), 1.0);

        track.link_transition(1, 450.0, curve, mid_t, mid_t, false);
        assert!((track.sample(mid_t) - expected_mid).abs() < 1e-3);
        assert!(track.finish(mid_t + 250 * MS));
        assert!(!track.is_linked());
        assert_eq!(track.sample(mid_t + 250 * MS), 450.0);

        track.link_transition(1, 700.0, curve, 500 * MS, 500 * MS, false);
        let interrupt_t = 580 * MS;
        let before_close = track.sample(interrupt_t);
        track.animate_to(0, 0.0, spring, interrupt_t, false);
        assert!(!track.is_linked());
        assert!((track.sample(interrupt_t) - before_close).abs() < 1e-3);

        track.snap_to(1, 700.0);
        track.begin_progress_link_from(1, 700.0, 1, 400.0, 0.4, 580.2);
        assert!(track.is_linked() && track.has_progress_link());
        assert!(!track.settling(600 * MS));
        assert!((track.sample(600 * MS) - 580.2).abs() < 1e-3);
        assert_eq!(track.target(), 700.0);
        track.press(1, 300.0, -1.0, 600 * MS, 600 * MS);
        assert!(!track.is_linked());
        assert!((track.sample(600 * MS) - 580.2).abs() < 1e-3);
        let spec = SettleSpec::stops(vec![0.0, 400.0, 700.0], spring, 150.0);
        assert!(track.cancel_active(&spec, 616 * MS, false));
        assert_eq!(track.target(), 700.0);

        track.snap_to(1, 400.0);
        track.link_transition(1, 700.0, curve, 700 * MS, 700 * MS, true);
        assert!(!track.is_linked());
        assert!(!track.settling(700 * MS));
        assert_eq!(track.sample(700 * MS), 700.0);
    }

    #[test]
    fn direct_glides_step_respects_owner_rest_and_motion() {
        let make_glide = |key: u32, ack_floor: u64| {
            let spec = GlideSpec {
                bounds: Some([[0.0, 0.0], [1200.0, 800.0]]),
                deceleration: 9.0,
                max_speed: 1080.0,
                stop_speed: 12.0,
                rebound: 0.25,
            };
            let mut drag = DirectDrag::start(key, [100.0, 100.0], [100.0, 100.0], None, 0, 0);
            for step in 1..=6u64 {
                let t = step * 16_000_000;
                drag.move_to([100.0 + step as f32 * 40.0, 100.0], &spec, t, t);
            }
            let release_t = 7 * 16_000_000;
            let _ = drag.release_at(Some([380.0, 100.0]), &spec, release_t, release_t, false, ack_floor);
            assert!(drag.is_moving());
            let mid_t = release_t + 16_000_000;
            assert!(drag.is_settling(mid_t));
            let end_t = drag.end_ns();
            let target = drag.target();
            assert!((target[0] - 100.0).hypot(target[1] - 100.0) > 20.0);
            (drag, mid_t, end_t, target)
        };

        let (drag, mid_t, _, _) = make_glide(1, 5);
        let mut glides = DirectGlides::default();
        glides.push(drag, ());
        glides.step(mid_t, 4, false, |_| Some(([100.0, 100.0], false)));
        assert!(glides.any(|k| *k == 1));
        glides.step(mid_t, 5, false, |_| Some(([100.0, 100.0], false)));
        assert!(!glides.any(|k| *k == 1));

        let (drag, mid_t, end_t, target) = make_glide(2, 5);
        let mut glides = DirectGlides::default();
        glides.push(drag, ());
        glides.step(mid_t, 5, false, |_| Some(([200.0, 100.0], true)));
        assert!(glides.any(|k| *k == 2));
        glides.step(end_t, 5, false, |_| Some((target, false)));
        assert!(!glides.any(|k| *k == 2));

        let (drag, mid_t, end_t, target) = make_glide(3, 5);
        let mut glides = DirectGlides::default();
        glides.push(drag, ());
        glides.step(mid_t, 5, false, |_| Some((target, false)));
        assert!(glides.any(|k| *k == 3));
        glides.step(end_t, 5, false, |_| Some((target, false)));
        assert!(!glides.any(|k| *k == 3));
    }
}
