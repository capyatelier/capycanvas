use crate::settle::{CAROUSEL_SPRING, DragSettle, DragVelocity, FirstStopFling, ReleaseHandoff, SCROLL_FLING_MAX, SettleSpec, SnapPoints, Zone};

pub const SCROLL_GESTURE_GAP_NS: u64 = 40_000_000;
const DECAY_RUN: usize = 12;
const DECAY_SPAN: usize = 4;
const DECAY_RISE: f32 = 0.04;
const DECAY_DROP: f32 = 0.15;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlideSource { App, Platform }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollGesture {
    #[default]
    Detent,
    Held,
    Stream(GlideSource),
    Momentum,
    Lift(GlideSource),
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollPacket {
    pub delta: [f32; 2],
    pub gesture: ScrollGesture,
    pub input_ns: u64,
    pub now_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollStep { Ignore, Begin, Follow }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SwipePhase { Following, Released, Stopped }

#[derive(Clone, Debug)]
struct Swipe {
    phase: SwipePhase,
    gesture: ScrollGesture,
    delta: [f32; 2],
    travel: [f32; 2],
    input_ns: u64,
    now_ns: u64,
    samples: [(f32, u64); DECAY_RUN],
    velocity: DragVelocity<2>,
    glide: Option<[f32; 2]>,
}

fn window_speeds(samples: &[(f32, u64); DECAY_RUN]) -> [f32; DECAY_RUN - DECAY_SPAN] {
    std::array::from_fn(|i| {
        let (from, to) = (samples[i].1, samples[i + DECAY_SPAN].1);
        let travel: f32 = samples[i + 1..=i + DECAY_SPAN].iter().map(|sample| sample.0).sum();
        if to > from { travel * 1e9 / (to - from) as f32 } else { 0.0 }
    })
}

fn decaying(speeds: &[f32]) -> bool {
    speeds[0] > 0.0 && speeds.windows(2).all(|pair| pair[1] <= pair[0] * (1.0 + DECAY_RISE))
        && speeds[speeds.len() - 1] <= speeds[0] * (1.0 - DECAY_DROP)
}

fn reverses(delta: [f32; 2], from: [f32; 2]) -> bool { delta[0] * from[0] + delta[1] * from[1] < 0.0 }

impl Swipe {
    fn begin(packet: &ScrollPacket) -> Self {
        Self {
            phase: SwipePhase::Following, gesture: packet.gesture, delta: [0.0; 2], travel: [0.0; 2], input_ns: packet.input_ns, now_ns: packet.now_ns,
            samples: [(0.0, u64::MAX); DECAY_RUN], velocity: DragVelocity::start([0.0; 2], packet.input_ns), glide: None,
        }
    }

    fn sampled(&self, packet: &ScrollPacket) -> [(f32, u64); DECAY_RUN] {
        let (mut samples, distance) = (self.samples, packet.delta[0].hypot(packet.delta[1]));
        if samples[DECAY_RUN - 1].1 == packet.input_ns { samples[DECAY_RUN - 1].0 += distance; } else {
            samples.rotate_left(1);
            samples[DECAY_RUN - 1] = (distance, packet.input_ns);
        }
        samples
    }

    fn outruns_glide(&self, cap: [f32; 2], packet: &ScrollPacket) -> bool {
        reverses(packet.delta, cap) || window_speeds(&self.sampled(packet))[DECAY_RUN - DECAY_SPAN - 1] > cap[0].hypot(cap[1])
    }

    fn slows_on(&self, packet: &ScrollPacket) -> bool {
        !reverses(packet.delta, self.delta) && packet.delta[0].hypot(packet.delta[1]) <= self.delta[0].hypot(self.delta[1]) * (1.0 + DECAY_RISE)
    }

    fn gives_way_to(&self, packet: &ScrollPacket) -> bool {
        match packet.gesture {
            ScrollGesture::Detent => true,
            ScrollGesture::Held => self.gesture != ScrollGesture::Held || self.phase != SwipePhase::Following,
            ScrollGesture::Stream(source) => {
                !matches!(self.gesture, ScrollGesture::Stream(_)) || packet.input_ns.saturating_sub(self.input_ns) > SCROLL_GESTURE_GAP_NS
                    || match self.glide {
                        Some(cap) => self.outruns_glide(cap, packet),
                        None => self.phase == SwipePhase::Stopped && !(source == GlideSource::Platform && self.slows_on(packet)),
                    }
            }
            ScrollGesture::Momentum | ScrollGesture::Lift(_) | ScrollGesture::End => false,
        }
    }

    fn observe(&mut self, packet: &ScrollPacket) {
        (self.gesture, self.input_ns, self.now_ns) = (packet.gesture, packet.input_ns, packet.now_ns);
        let distance = packet.delta[0].hypot(packet.delta[1]);
        if distance == 0.0 { return; }
        (self.samples, self.delta) = (self.sampled(packet), packet.delta);
        let speeds = window_speeds(&self.samples);
        let cap = speeds.iter().copied().fold(0.0, f32::max) * (1.0 + DECAY_DROP) / distance;
        if packet.gesture == ScrollGesture::Momentum || matches!(packet.gesture, ScrollGesture::Stream(_)) && decaying(&speeds) {
            self.glide = self.glide.or(Some(packet.delta.map(|d| d * cap)));
        }
    }

    fn may_glide_on(&self) -> bool {
        self.glide.is_none() && !matches!(self.gesture, ScrollGesture::Stream(GlideSource::Platform) | ScrollGesture::Lift(GlideSource::Platform) | ScrollGesture::End)
    }
}

#[derive(Clone, Debug, Default)]
pub struct ScrollSwipe(Option<Box<Swipe>>);

impl ScrollSwipe {
    pub fn receive(&mut self, packet: &ScrollPacket) -> ScrollStep {
        if self.0.as_ref().is_some_and(|swipe| swipe.gives_way_to(packet)) { self.clear(); }
        let begins = self.0.is_none();
        let empty_lift = matches!(packet.gesture, ScrollGesture::Lift(_)) && packet.delta == [0.0; 2];
        if begins && (empty_lift || matches!(packet.gesture, ScrollGesture::Detent | ScrollGesture::End)) { return ScrollStep::Ignore; }
        let swipe = self.0.get_or_insert_with(|| Box::new(Swipe::begin(packet)));
        swipe.observe(packet);
        if swipe.phase == SwipePhase::Stopped {
            if matches!(packet.gesture, ScrollGesture::Lift(_) | ScrollGesture::End) { self.clear(); }
            return ScrollStep::Ignore;
        }
        swipe.phase = SwipePhase::Following;
        if begins { ScrollStep::Begin } else { ScrollStep::Follow }
    }

    pub fn moved_by(&mut self, delta: [f32; 2]) {
        let Some(swipe) = &mut self.0 else { return };
        swipe.travel = [swipe.travel[0] + delta[0], swipe.travel[1] + delta[1]];
        swipe.velocity.move_to(swipe.travel, swipe.input_ns);
    }

    pub fn release(&mut self, shown: [f32; 2], now_ns: u64) -> Option<ReleaseHandoff> {
        let mut swipe = self.0.take().filter(|swipe| swipe.phase == SwipePhase::Following)?;
        let mut handoff = swipe.velocity.release(None, shown, swipe.input_ns, now_ns);
        if !swipe.may_glide_on() { handoff.velocity = [0.0; 2]; }
        if swipe.gesture == ScrollGesture::Lift(GlideSource::Platform) {
            swipe.phase = SwipePhase::Released;
            self.0 = Some(swipe);
        }
        Some(handoff)
    }

    pub fn stop(&mut self) { if let Some(swipe) = &mut self.0 { swipe.phase = SwipePhase::Stopped; } }
    pub fn clear(&mut self) { self.0 = None; }

    pub fn is_live(&self) -> bool { self.0.is_some() }
    pub fn is_following(&self) -> bool { self.0.as_ref().is_some_and(|swipe| swipe.phase == SwipePhase::Following) }
    pub fn is_platform_glide(&self) -> bool { self.0.as_ref().is_some_and(|swipe| swipe.glide.is_some()) }

    pub fn has_lifted(&self) -> bool {
        self.is_following() && self.0.as_ref().is_some_and(|swipe| matches!(swipe.gesture, ScrollGesture::Lift(GlideSource::App) | ScrollGesture::End))
    }

    pub fn release_due_ns(&self) -> Option<u64> {
        self.0.as_ref().filter(|swipe| swipe.phase != SwipePhase::Released && swipe.gesture != ScrollGesture::Held)
            .map(|swipe| swipe.now_ns.saturating_add(SCROLL_GESTURE_GAP_NS))
    }

    pub fn last_interval(&self) -> (u64, f32) {
        self.0.as_ref().map_or((0, 0.0), |swipe| {
            let [.., (_, before), (travel, at)] = swipe.samples;
            (at.saturating_sub(before), travel)
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ScrollCoast {
    settle: DragSettle,
    dir: [f32; 2],
    sampled: f32,
}

impl ScrollCoast {
    pub fn start(velocity: [f32; 2], start_ns: u64, now_ns: u64) -> Option<Self> {
        let raw_speed = velocity[0].hypot(velocity[1]);
        if !raw_speed.is_finite() || raw_speed <= 0.0 { return None; }
        let dir = [velocity[0] / raw_speed, velocity[1] / raw_speed];
        let spec = SettleSpec {
            free: [0.0, f32::MAX], below: Zone::Free, above: Zone::Free, detents: Vec::new(),
            snaps: SnapPoints::Scroll, spring: CAROUSEL_SPRING, fling_velocity: 0.0,
            first_stop_fling: FirstStopFling::Ordinary, no_overshoot: false,
        };
        let mut settle = DragSettle::at(0.0);
        settle.settle_from(&spec, 0.0, raw_speed.min(SCROLL_FLING_MAX), start_ns, false);
        settle.settling(now_ns).then_some(Self { settle, dir, sampled: 0.0 })
    }

    pub fn step(&mut self, now_ns: u64) -> ([f32; 2], bool) {
        let next = self.settle.sample(now_ns);
        let delta = next - self.sampled;
        self.sampled = next;
        let finished = self.settle.finish(now_ns);
        ([self.dir[0] * delta, self.dir[1] * delta], !finished && self.settle.is_moving())
    }

    pub fn target_distance(&self) -> f32 { self.settle.target() }
}
