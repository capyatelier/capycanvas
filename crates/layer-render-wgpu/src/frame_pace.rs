use std::{collections::VecDeque, sync::{Arc, Mutex, OnceLock}, time::Duration};
use web_time::Instant;

pub(crate) const FASTEST_INTERVAL_MS: f64 = 1000. / 120.;
const SLOWEST_INTERVAL_MS: f64 = 1000. / 60.;
const SPACINGS: usize = 32;
pub(crate) const MOVING_TAPS: u64 = 1 << 20;
pub(crate) const IDLE_TAPS: u64 = 8 << 20;
const UNIT: u64 = crate::scene::PASS_TAPS;
const RECOVERY_FRAMES: u64 = 8;
pub(crate) const SETTLE_PRESENTATION: Duration = Duration::from_millis(50);

fn milliseconds(duration: Duration) -> f64 { duration.as_secs_f64() * 1000. }

pub(crate) fn busy_ms(earlier_done: Option<Instant>, submitted: Instant, done: Instant) -> f64 {
    milliseconds(done.saturating_duration_since(earlier_done.map_or(submitted, |earlier| earlier.max(submitted))))
}

#[derive(Clone, Copy)]
struct Grant { kind: usize, taps: u64, generation: u64 }
impl Grant {
    fn full(&self) -> bool { self.taps > UNIT }
}

#[derive(Clone, Copy)]
struct Chunk { taps: u64, cap: u64, adapts: bool, generation: u64, floor_ms: Option<[f64; 2]>, resume: u64, full_gpu_ms: Option<f64> }
impl Chunk {
    const fn new(cap: u64, adapts: bool) -> Self { Self { taps: cap, cap, adapts, generation: 0, floor_ms: None, resume: 0, full_gpu_ms: None } }
    fn work_ms(&self) -> f64 { self.full_gpu_ms.unwrap_or(f64::INFINITY) }
    fn observe(&mut self, grant: Grant, ms: [f64; 2], interval_ms: f64) {
        if !grant.full() {
            if self.floor_ms.replace(ms).is_none() { self.taps = self.taps.max(std::mem::take(&mut self.resume)); }
        } else {
            self.full_gpu_ms = Some(ms[1]);
            if self.floor_ms.is_some_and(|floor_ms| (0..2).any(|resource| ms[resource] < floor_ms[resource])) { self.floor_ms = None; }
        }
        if !self.adapts { return; }
        let floor_ms = self.floor_ms.unwrap_or_default();
        if (0..2).all(|resource| ms[resource] <= interval_ms + floor_ms[resource]) { self.taps = (self.taps + (self.cap / RECOVERY_FRAMES).min(self.taps)).min(self.cap); }
        else if grant.generation == self.generation {
            self.generation += 1;
            if self.floor_ms.is_some() { self.taps = (self.taps / 2).max(UNIT); } else { self.resume = std::mem::replace(&mut self.taps, UNIT); }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FinishKind { StampMerge = 0, NativeCapture = 1, Readback = 2, Heal = 3 }

#[derive(Default)]
struct FinishTrack { samples: VecDeque<(usize, f64)> }
impl FinishTrack {
    const WINDOW: usize = 4;
    fn ms_per_unit(&self) -> Option<f64> {
        (!self.samples.is_empty()).then(|| {
            let (u, m) = self.samples.iter().fold((0usize, 0.), |(u, m), &(su, sm)| (u + su, m + sm));
            (m / u.max(1) as f64).max(1e-4)
        })
    }
    fn step_cap(&self) -> usize { self.samples.iter().map(|&(u, _)| u).max().unwrap_or(1).saturating_mul(2).max(1) }
    fn observe(&mut self, units: usize, gpu_ms: f64, interval_ms: f64) {
        if units == 0 { return; }
        if gpu_ms > interval_ms * 0.5 { self.samples.clear(); }
        if self.samples.len() == Self::WINDOW { self.samples.pop_front(); }
        self.samples.push_back((units, gpu_ms.max(1e-4)));
    }
    #[cfg(test)]
    fn pin(&mut self, ms_per_unit: f64, interval_ms: f64) {
        let rate = ms_per_unit.max(1e-4);
        let units = (interval_ms * 0.5 / rate).floor().max(1.) as usize;
        self.samples.clear();
        self.samples.push_back((units, units as f64 * rate));
    }
}

struct Chunks {
    kinds: [Chunk; 2],
    in_flight: [usize; 2],
    in_flight_frames: usize,
    last_gpu_ms: Option<f64>,
    last_paint: Option<(u64, f64, bool)>,
    interval_ms: f64,
    finish: [FinishTrack; 4],
    live_reserved_ms: f64,
    finish_reserved_ms: f64,
    finish_in_flight: usize,
    progress_credit: bool,
}
impl Default for Chunks {
    fn default() -> Self { Self::new([MOVING_TAPS, IDLE_TAPS]) }
}
impl Chunks {
    fn new([moving, idle]: [u64; 2]) -> Self {
        Self {
            kinds: [Chunk::new(moving, true), Chunk::new(idle, false)],
            in_flight: [0; 2], in_flight_frames: 0, last_gpu_ms: None, last_paint: None,
            interval_ms: FASTEST_INTERVAL_MS, finish: Default::default(),
            live_reserved_ms: 0., finish_reserved_ms: 0., finish_in_flight: 0, progress_credit: false,
        }
    }
    fn outstanding_ms(&self) -> f64 {
        self.kinds.iter().zip(self.in_flight).filter(|(_, frames)| *frames > 0).map(|(chunk, frames)| chunk.work_ms() * frames as f64).sum()
    }
    fn in_flight_gpu_ms(&self) -> f64 {
        if self.in_flight_frames == 0 { 0. } else { self.in_flight_frames as f64 * self.last_gpu_ms.unwrap_or(f64::INFINITY) }
    }
    fn total_reserved_ms(&self) -> f64 { self.live_reserved_ms + self.finish_reserved_ms }
    fn card_empty(&self) -> bool { self.in_flight_frames == 0 && self.finish_in_flight == 0 }
    fn grant(&self, motion: bool, interval_ms: f64) -> Grant {
        let kind = usize::from(!motion);
        let chunk = self.kinds[kind];
        let busy = self.outstanding_ms() + if motion { 0. } else { self.finish_reserved_ms };
        Grant { kind, taps: if busy > interval_ms { 0 } else { chunk.taps }, generation: chunk.generation }
    }
    fn submit(&mut self, grant: Grant) -> Grant {
        self.in_flight[grant.kind] += usize::from(grant.full());
        self.in_flight_frames += 1;
        grant
    }
    fn complete(&mut self, grant: Grant, ms: [f64; 2], interval_ms: f64) {
        self.discard(grant);
        self.last_gpu_ms = Some(ms[1]);
        self.kinds[grant.kind].observe(grant, ms, interval_ms);
    }
    fn discard(&mut self, grant: Grant) {
        self.in_flight[grant.kind] -= usize::from(grant.full());
        self.in_flight_frames -= 1;
    }
    fn release_live(&mut self, reserved_ms: f64) {
        self.live_reserved_ms = if self.in_flight_frames == 0 { 0. } else { (self.live_reserved_ms - reserved_ms).max(0.) };
    }
    fn release_finish(&mut self, reserved_ms: f64, restore_progress: bool) {
        self.finish_in_flight -= 1;
        self.finish_reserved_ms = if self.finish_in_flight == 0 { 0. } else { (self.finish_reserved_ms - reserved_ms).max(0.) };
        if restore_progress { self.progress_credit = true; }
    }
    fn plan_finish(&self, kind: FinishKind, remaining: usize, window: usize, interval_ms: f64) -> Option<(usize, f64, bool)> {
        let limit = remaining.min(window);
        if limit == 0 { return None; }
        let half = interval_ms * 0.5;
        let room = (interval_ms - self.total_reserved_ms()).max(0.);
        let progress = self.progress_credit && self.finish_in_flight == 0 && self.total_reserved_ms() <= interval_ms + 1e-9;
        let track = &self.finish[kind as usize];
        match track.ms_per_unit() {
            None => if self.card_empty() { Some((1, interval_ms, false)) } else if progress { Some((1, interval_ms, true)) } else { None },
            Some(rate) => {
                let half_fit = ((half + 1e-9) / rate).floor() as usize;
                let room_fit = ((room.min(half) + 1e-9) / rate).floor() as usize;
                let target = half_fit.min(track.step_cap()).min(limit);
                if room_fit >= 1 && (self.finish_in_flight == 0 || room_fit >= target) {
                    let units = room_fit.min(track.step_cap()).min(limit);
                    Some((units, units as f64 * rate, false))
                } else if self.card_empty() || self.finish_in_flight == 0 && room + 1e-9 >= rate {
                    Some((1, rate, false))
                } else if progress {
                    Some((1, rate, true))
                } else {
                    None
                }
            }
        }
    }
    fn plan_inline(&self, kind: FinishKind, pages: usize, interval_ms: f64) -> Option<f64> {
        if pages == 0 { return None; }
        let cost = pages as f64 * self.finish[kind as usize].ms_per_unit()?;
        (cost <= (interval_ms - self.total_reserved_ms()).max(0.)).then_some(cost)
    }
    fn plan_worker(&self, kind: FinishKind, remaining: usize, interval_ms: f64) -> Option<(usize, f64)> {
        if remaining == 0 { return None; }
        let half = interval_ms * 0.5;
        let track = &self.finish[kind as usize];
        match track.ms_per_unit() {
            None => Some((1, half)),
            Some(rate) => {
                let units = (((half + 1e-9) / rate).floor() as usize).min(track.step_cap()).max(1).min(remaining);
                Some((units, units as f64 * rate))
            }
        }
    }
    fn step_hint(&self, kind: FinishKind, interval_ms: f64) -> usize {
        let track = &self.finish[kind as usize];
        track.ms_per_unit().map_or(1, |rate| ((interval_ms / rate).floor() as usize).min(track.step_cap()).max(1))
    }
}

struct LiveFlight { chunks: Arc<Mutex<Chunks>>, grant: Option<(Grant, f64)> }
impl LiveFlight {
    fn new(chunks: Arc<Mutex<Chunks>>, grant: Grant, interval_ms: f64) -> Self {
        let reserved = {
            let mut c = chunks.lock().unwrap();
            c.submit(grant);
            let est = if grant.full() { c.kinds[grant.kind].full_gpu_ms } else { c.kinds[grant.kind].floor_ms.map(|m| m[1]) };
            let r = est.or(c.last_gpu_ms).unwrap_or(0.).min(interval_ms);
            c.live_reserved_ms += r;
            c.progress_credit = true;
            r
        };
        Self { chunks, grant: Some((grant, reserved)) }
    }
    fn complete(mut self, ms: [f64; 2], interval_ms: f64, paint_cells: u64, live_preview: bool) {
        let Some((grant, reserved)) = self.grant.take() else { return };
        let mut c = self.chunks.lock().unwrap();
        c.complete(grant, ms, interval_ms);
        c.release_live(reserved);
        if paint_cells > 0 { c.last_paint = Some((paint_cells, ms[1], live_preview)); }
    }
}
impl Drop for LiveFlight {
    fn drop(&mut self) {
        if let Some((grant, reserved)) = self.grant.take() {
            let mut c = self.chunks.lock().unwrap();
            c.discard(grant);
            c.release_live(reserved);
        }
    }
}

pub(crate) struct FinishGuard {
    chunks: Arc<Mutex<Chunks>>,
    kind: FinishKind,
    units: usize,
    reserved_ms: f64,
    teach: bool,
    interval_ms: f64,
    cleared_progress: bool,
}
impl FinishGuard {
    fn open(chunks: Arc<Mutex<Chunks>>, c: &mut Chunks, kind: FinishKind, step: (usize, f64), teach: bool, used_progress: bool) -> Self {
        let (units, reserved_ms) = step;
        let interval_ms = c.interval_ms;
        c.finish_reserved_ms += reserved_ms;
        c.finish_in_flight += 1;
        let cleared_progress = used_progress && std::mem::take(&mut c.progress_credit);
        Self { chunks, kind, units, reserved_ms, teach, interval_ms, cleared_progress }
    }
    pub fn units(&self) -> usize { self.units }
    pub fn adjust(&mut self, actual_units: usize, teach: bool) {
        if self.units == 0 { return; }
        self.teach &= teach;
        if actual_units == 0 {
            self.units = 0;
            self.chunks.lock().unwrap().release_finish(self.reserved_ms, self.cleared_progress);
        } else if actual_units < self.units {
            let next_ms = self.reserved_ms * (actual_units as f64 / self.units as f64);
            let refund = (self.reserved_ms - next_ms).max(0.);
            (self.reserved_ms, self.units) = (next_ms, actual_units);
            let mut c = self.chunks.lock().unwrap();
            c.finish_reserved_ms = (c.finish_reserved_ms - refund).max(0.);
        }
    }
    pub fn complete(mut self, gpu_ms: f64) {
        if self.units == 0 { return; }
        let (kind, units, teach, interval_ms) = (self.kind, self.units, self.teach, self.interval_ms);
        self.units = 0;
        let mut c = self.chunks.lock().unwrap();
        c.release_finish(self.reserved_ms, false);
        if teach { c.finish[kind as usize].observe(units, gpu_ms, interval_ms); }
    }
}
impl Drop for FinishGuard {
    fn drop(&mut self) {
        if self.units > 0 {
            self.units = 0;
            self.chunks.lock().unwrap().release_finish(self.reserved_ms, self.cleared_progress);
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct FinishLedger(Arc<Mutex<Chunks>>);
impl FinishLedger {
    pub fn reserve_worker(&self, kind: FinishKind, remaining: usize) -> Option<FinishGuard> {
        let mut c = self.0.lock().unwrap();
        let step = c.plan_worker(kind, remaining, c.interval_ms)?;
        Some(FinishGuard::open(self.0.clone(), &mut c, kind, step, true, false))
    }
}

#[derive(Default)]
pub(crate) struct FramePace {
    chunks: Arc<Mutex<Chunks>>,
    spacings: [VecDeque<f64>; 2],
    starts: [Option<Instant>; 2],
    begun: Option<(Instant, Arc<OnceLock<Instant>>)>,
    grant: Option<Grant>,
}
impl FramePace {
    pub fn ledger(&self) -> FinishLedger { FinishLedger(self.chunks.clone()) }
    pub fn set_display_rate(&mut self, hertz: u32) {
        let interval_ms = if hertz > 0 {
            (1000. / f64::from(hertz)).clamp(FASTEST_INTERVAL_MS, SLOWEST_INTERVAL_MS)
        } else {
            FASTEST_INTERVAL_MS
        };
        self.chunks.lock().unwrap().interval_ms = interval_ms;
    }
    pub fn adopt(&mut self, previous: &Self) { (self.chunks, self.spacings) = (previous.chunks.clone(), previous.spacings.clone()); }
    pub fn start(&mut self, device: &crate::PipelineDevice, queue: &wgpu::Queue) {
        let earlier = device.latest_completion(queue);
        self.grant = None;
        self.begun = Some((Instant::now(), earlier));
    }
    pub fn begin(&mut self, motion: bool) -> u64 {
        let kind = usize::from(!motion);
        if let Some((begun, _)) = self.begun && let Some(previous) = self.starts[kind].replace(begun) { self.space(kind, milliseconds(begun.saturating_duration_since(previous))); }
        let grant = self.chunks.lock().unwrap().grant(motion, self.interval_ms(kind));
        self.grant = Some(grant);
        grant.taps
    }
    pub fn submitted(&mut self, encoder: &crate::submission::CommandEncoder, submitted: Instant, paint_cells: u64, live_preview: bool) {
        let (Some(grant), Some((begun, earlier))) = (self.grant.take(), self.begun.clone()) else { return };
        let (cpu_ms, interval_ms) = (milliseconds(submitted.saturating_duration_since(begun)), self.interval_ms(grant.kind));
        let flight = LiveFlight::new(self.chunks.clone(), grant, interval_ms);
        encoder.on_submitted_work_done(move || {
            flight.complete([cpu_ms, busy_ms(earlier.get().copied(), submitted, Instant::now())], interval_ms, paint_cells, live_preview);
        });
    }
    pub fn finish_ready(&self, kind: FinishKind) -> bool {
        let c = self.chunks.lock().unwrap();
        c.plan_finish(kind, 1, 1, c.interval_ms).is_some()
    }
    pub fn finish_in_flight(&self) -> bool { self.chunks.lock().unwrap().finish_in_flight > 0 }
    pub fn reserve_finish(&self, kind: FinishKind, remaining: usize, window: usize) -> Option<FinishGuard> {
        let mut c = self.chunks.lock().unwrap();
        let (units, cost, used_progress) = c.plan_finish(kind, remaining, window, c.interval_ms)?;
        Some(FinishGuard::open(self.chunks.clone(), &mut c, kind, (units, cost), true, used_progress))
    }
    pub fn inline_fits(&self, kind: FinishKind, pages: usize) -> bool {
        let c = self.chunks.lock().unwrap();
        c.plan_inline(kind, pages, c.interval_ms).is_some()
    }
    pub fn reserve_inline(&self, kind: FinishKind, pages: usize) -> Option<FinishGuard> {
        let mut c = self.chunks.lock().unwrap();
        let cost = c.plan_inline(kind, pages, c.interval_ms)?;
        Some(FinishGuard::open(self.chunks.clone(), &mut c, kind, (pages, cost), false, false))
    }
    pub fn step_hint(&self, kind: FinishKind) -> usize {
        let c = self.chunks.lock().unwrap();
        c.step_hint(kind, c.interval_ms)
    }
    pub fn attach_finish(guard: FinishGuard, encoder: &crate::submission::CommandEncoder, earlier: Arc<OnceLock<Instant>>, submitted: Instant) {
        encoder.on_submitted_work_done(move || guard.complete(busy_ms(earlier.get().copied(), submitted, Instant::now())));
    }
    pub fn take_paint_timing(&self) -> Option<(u64, f64, bool)> {
        self.chunks.lock().unwrap().last_paint.take()
    }
    pub fn allow_stamp_preview(&self) -> bool {
        let chunks = self.chunks.lock().unwrap();
        chunks.in_flight_frames == 0 || chunks.in_flight_gpu_ms() <= self.interval_ms(0)
    }
    pub fn idle_budget_ready(&self) -> bool {
        self.chunks.lock().unwrap().grant(false, self.interval_ms(1)).taps > 0
    }
    #[cfg(test)]
    pub(crate) fn pin(&mut self, interval_ms: f64, taps: [u64; 2]) {
        {
            let mut chunks = self.chunks.lock().unwrap();
            chunks.interval_ms = interval_ms.clamp(FASTEST_INTERVAL_MS, SLOWEST_INTERVAL_MS);
            chunks.kinds = [Chunk::new(taps[0], true), Chunk::new(taps[1], false)];
            for chunk in &mut chunks.kinds { chunk.full_gpu_ms = Some(0.); }
            chunks.last_gpu_ms = (chunks.in_flight_frames > 0).then_some(0.);
        }
        for kind in 0..2 { for _ in 0..SPACINGS { self.space(kind, interval_ms); } }
    }
    #[cfg(test)]
    pub(crate) fn pin_finish_cost(&mut self, kind: FinishKind, ms_per_unit: f64) {
        let mut c = self.chunks.lock().unwrap();
        let interval_ms = c.interval_ms;
        c.finish[kind as usize].pin(ms_per_unit, interval_ms);
    }
    fn space(&mut self, kind: usize, spacing_ms: f64) {
        let spacings = &mut self.spacings[kind];
        if spacings.len() == SPACINGS { spacings.pop_front(); }
        spacings.push_back(spacing_ms);
    }
    fn interval_ms(&self, kind: usize) -> f64 {
        self.spacings[kind].iter().copied().reduce(f64::min).map_or(FASTEST_INTERVAL_MS, |spacing| spacing.clamp(FASTEST_INTERVAL_MS, SLOWEST_INTERVAL_MS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(chunks: &mut Chunks, motion: bool, frames: usize, cost: impl Fn(u64) -> f64) -> Vec<u64> {
        (0..frames).map(|_| {
            let grant = chunks.submit(chunks.grant(motion, FASTEST_INTERVAL_MS));
            chunks.complete(grant, [0., cost(grant.taps)], FASTEST_INTERVAL_MS);
            grant.taps
        }).collect()
    }

    #[test]
    fn a_host_meeting_its_interval_keeps_the_fixed_budgets() {
        let mut chunks = Chunks::default();
        let moving = frames(&mut chunks, true, 64, |taps| 1.5 + taps as f64 / 2e5);
        let idle = frames(&mut chunks, false, 64, |taps| 1.5 + taps as f64 / 2e6);
        assert!(moving.iter().all(|taps| *taps == MOVING_TAPS) && idle.iter().all(|taps| *taps == IDLE_TAPS), "frames within their interval admitted {moving:?} moving and {idle:?} idle");
    }

    #[test]
    fn one_slow_frame_after_open_does_not_hold_the_next_frames_to_one_unit() {
        let mut chunks = Chunks::default();
        frames(&mut chunks, false, 1, |_| 150.);
        let admitted = frames(&mut chunks, false, RECOVERY_FRAMES as usize, |taps| 1. + taps as f64 / 2e7);
        assert_eq!(admitted.last(), Some(&IDLE_TAPS), "after one 150 ms frame, eight frames that cost 1 ms plus 2e7 taps a millisecond admitted {admitted:?}");
    }

    #[test]
    fn a_frame_cost_above_its_interval_still_admits_more_than_one_unit_an_idle_frame() {
        let mut chunks = Chunks::default();
        let admitted = frames(&mut chunks, false, 64, |taps| 12. + taps as f64 / 2e7);
        assert!(admitted[32..].iter().all(|taps| *taps >= 1 << 20), "frames that cost 12 ms plus 2e7 taps a millisecond admitted {:?}", &admitted[32..]);
    }

    #[test]
    fn a_fixed_gpu_cost_above_its_interval_behind_a_frame_in_flight_admits_the_chunk_at_least_every_other_frame() {
        let (mut chunks, mut previous) = (Chunks::default(), None::<Grant>);
        let admitted: Vec<u64> = (0..64).map(|_| {
            let grant = chunks.submit(chunks.grant(false, FASTEST_INTERVAL_MS));
            if let Some(previous) = previous.replace(grant) { chunks.complete(previous, [1., 12. + previous.taps as f64 / 2e7], FASTEST_INTERVAL_MS); }
            grant.taps
        }).collect();
        assert!(admitted[32..].chunks(2).all(|pair| pair.contains(&IDLE_TAPS)), "frames that cost 12 ms of GPU plus 2e7 taps a millisecond, one in flight, admitted {:?}", &admitted[32..]);
    }

    #[test]
    fn one_slow_first_gpu_frame_does_not_pin_the_budget_below_its_cap() {
        let mut chunks = Chunks::default();
        frames(&mut chunks, false, 1, |_| 30.);
        let admitted = frames(&mut chunks, false, 32, |taps| taps as f64 / 1e7);
        assert!(admitted.iter().any(|taps| *taps >= 8 << 20), "frames that ran at 1e7 taps a millisecond after one 30 ms first frame admitted {admitted:?}");
    }

    #[test]
    fn two_slow_frames_after_open_do_not_hold_the_next_frames_to_one_unit_for_good() {
        let mut chunks = Chunks::default();
        frames(&mut chunks, false, 1, |_| 150.);
        frames(&mut chunks, false, 1, |_| 100.);
        let admitted = frames(&mut chunks, false, 64, |taps| 1. + taps as f64 / 2e7);
        assert!(admitted[32..].iter().all(|taps| *taps >= 1 << 20), "after a 150 ms and a 100 ms frame, frames that cost 1 ms plus 2e7 taps a millisecond admitted {:?}", &admitted[32..]);
    }

    #[test]
    fn frames_that_grow_slower_at_the_same_taps_shrink_the_next_frames_work() {
        let mut chunks = Chunks::default();
        frames(&mut chunks, true, 64, |taps| 1. + taps as f64 / 2e7);
        let admitted = frames(&mut chunks, true, 64, |taps| 1. + taps as f64 / 1e5);
        let ms = 1. + *admitted.last().unwrap() as f64 / 1e5;
        assert!(ms < 2. * FASTEST_INTERVAL_MS, "after the cost per tap rose 200x, the 64th frame admitted {} taps and took {ms} ms", admitted.last().unwrap());
    }

    #[test]
    fn idle_frames_after_a_stroke_reach_half_their_steady_work_within_four_frames() {
        let (mut chunks, rate) = (Chunks::default(), 1e6);
        frames(&mut chunks, true, 100, |taps| 5. + taps as f64 / rate);
        let admitted = frames(&mut chunks, false, 16, |taps| 0.5 + taps as f64 / rate);
        let steady = (FASTEST_INTERVAL_MS - 0.5) * rate;
        assert!(admitted[4..].iter().all(|taps| *taps as f64 >= steady / 2.), "after a stroke whose dabs took 5 ms of GPU a frame, idle frames that cost 0.5 ms plus 1e6 taps a millisecond admitted {admitted:?}, not {steady}");
    }

    #[test]
    fn a_presentation_finished_before_the_next_frame_does_not_hold_a_pan_frame_to_one_unit() {
        let (mut chunks, start) = (Chunks::default(), Instant::now());
        let at = |ms: f64| start + Duration::from_secs_f64(ms / 1000.);
        let admitted: Vec<u64> = (0..16).map(|frame| {
            let now = frame as f64 * FASTEST_INTERVAL_MS;
            let presented = (frame > 0).then(|| at(now - FASTEST_INTERVAL_MS + 1.55));
            let grant = chunks.submit(chunks.grant(true, FASTEST_INTERVAL_MS));
            let busy = busy_ms(presented, at(now + 0.5), at(now + 0.5 + grant.taps as f64 / 1e7));
            chunks.complete(grant, [0.5, busy], FASTEST_INTERVAL_MS);
            grant.taps
        }).collect();
        assert!(admitted.iter().all(|taps| *taps == MOVING_TAPS), "a pan at 120 Hz on a 1e7 taps a millisecond GPU, presenting 1 ms after each frame, admitted {admitted:?}");
    }

    #[test]
    fn moving_frames_in_flight_together_halve_the_budget_once_and_recover_within_eight_frames() {
        let mut chunks = Chunks::default();
        let frame = |chunks: &mut Chunks, ms: [f64; 2]| { let grant = chunks.submit(chunks.grant(true, FASTEST_INTERVAL_MS)); chunks.complete(grant, ms, FASTEST_INTERVAL_MS); grant.taps };
        let probed = [frame(&mut chunks, [40., 0.]), frame(&mut chunks, [1., 0.])];
        assert_eq!([probed[0], probed[1], chunks.kinds[0].taps], [MOVING_TAPS, UNIT, MOVING_TAPS], "a first miss measures the fixed cost in one frame at the floor and resumes its budget");
        let grants: Vec<_> = (0..2).map(|_| chunks.submit(chunks.grant(true, FASTEST_INTERVAL_MS))).collect();
        for grant in grants { chunks.complete(grant, [40., 0.], FASTEST_INTERVAL_MS); }
        assert_eq!(chunks.kinds[0].taps, MOVING_TAPS / 2, "two slow frames in flight together");
        let recovered = frames(&mut chunks, true, RECOVERY_FRAMES as usize, |_| 1.);
        assert_eq!(recovered.last(), Some(&MOVING_TAPS), "after one halving, on-time frames admitted {recovered:?}");
    }

    #[test]
    fn idle_frames_past_their_interval_keep_their_chunk_and_moving_frames_halve_theirs() {
        let mut chunks = Chunks::default();
        let mut frame = |motion: bool| {
            let grant = chunks.submit(chunks.grant(motion, FASTEST_INTERVAL_MS));
            let ms = 1. + grant.taps as f64 / 2e4;
            chunks.complete(grant, [ms, ms], FASTEST_INTERVAL_MS);
            grant.taps
        };
        let idle: Vec<u64> = (0..16).map(|_| frame(false)).collect();
        assert!(idle.iter().all(|taps| *taps == IDLE_TAPS), "idle frames costing 1 ms plus 2e4 taps a millisecond of CPU and GPU admitted {idle:?}");
        let moving: Vec<u64> = (0..16).map(|_| frame(true)).collect();
        assert!(moving[8..].iter().all(|taps| 1. + *taps as f64 / 2e4 < 2. * FASTEST_INTERVAL_MS), "moving frames costing 1 ms plus 2e4 taps a millisecond of CPU and GPU admitted {moving:?}");
    }

    #[test]
    fn a_pen_down_behind_idle_frames_slower_than_their_interval_waits_for_at_most_one_interval_beyond_one_idle_frame() {
        for gpu_ms_per_mi in [0.5, 2., 6., 20.] {
            let (mut chunks, interval) = (Chunks::default(), FASTEST_INTERVAL_MS);
            let (mut in_flight, mut gpu_free) = (VecDeque::<(Grant, f64, f64)>::new(), 0f64);
            let (idle_frame_ms, unit_ms) = ((IDLE_TAPS >> 20) as f64 * gpu_ms_per_mi, UNIT as f64 / (1 << 20) as f64 * gpu_ms_per_mi);
            let bound = interval + idle_frame_ms + (idle_frame_ms / interval).ceil() * unit_ms;
            for frame in 0..96 {
                let now = frame as f64 * interval;
                while in_flight.front().is_some_and(|(.., end)| *end <= now) {
                    let (grant, busy, _) = in_flight.pop_front().unwrap();
                    chunks.complete(grant, [1., busy], interval);
                }
                let pen_down = frame >= 32 && frame % 8 == 0;
                let grant = chunks.submit(chunks.grant(pen_down, interval));
                let busy = if pen_down { 1. } else { grant.taps.max(UNIT) as f64 / (1 << 20) as f64 * gpu_ms_per_mi };
                let submitted = now + 1.;
                let ahead = (gpu_free - submitted).max(0.);
                assert!(!pen_down || ahead <= bound, "at {gpu_ms_per_mi} ms of GPU a Mi, a pen-down waited behind {ahead} ms of queued work, more than one interval, one {idle_frame_ms} ms idle frame and the one-unit floors queued behind it ({bound} ms)");
                gpu_free = gpu_free.max(submitted) + busy;
                in_flight.push_back((grant, busy, gpu_free));
            }
        }
    }

    #[test]
    fn a_pen_down_behind_idle_frames_with_a_fixed_gpu_cost_waits_for_at_most_one_interval_beyond_one_idle_frame() {
        let (mut chunks, interval, fixed_ms, gpu_ms_per_mi) = (Chunks::default(), FASTEST_INTERVAL_MS, 8., 0.125);
        let (mut in_flight, mut gpu_free, mut worst) = (VecDeque::<(Grant, f64, f64)>::new(), 0f64, 0f64);
        let idle_frame_ms = fixed_ms + (IDLE_TAPS >> 20) as f64 * gpu_ms_per_mi;
        let floor_frame_ms = fixed_ms + UNIT as f64 / (1 << 20) as f64 * gpu_ms_per_mi;
        let bound = interval + idle_frame_ms + (idle_frame_ms / interval).ceil() * floor_frame_ms;
        for frame in 0..512 {
            let now = frame as f64 * interval;
            while in_flight.front().is_some_and(|(.., end)| *end <= now) {
                let (grant, busy, _) = in_flight.pop_front().unwrap();
                chunks.complete(grant, [1., busy], interval);
            }
            let pen_down = frame >= 256 && frame % 64 == 0;
            let grant = chunks.submit(chunks.grant(pen_down, interval));
            let busy = if pen_down { 1. } else { fixed_ms + grant.taps.max(UNIT) as f64 / (1 << 20) as f64 * gpu_ms_per_mi };
            let submitted = now + 1.;
            if pen_down { worst = worst.max((gpu_free - submitted).max(0.)); }
            gpu_free = gpu_free.max(submitted) + busy;
            in_flight.push_back((grant, busy, gpu_free));
        }
        assert!(worst <= bound, "idle frames with {fixed_ms} ms of fixed GPU cost and {idle_frame_ms} ms in all left a pen-down {worst} ms of queued GPU work, more than one interval, one idle frame and the floor frames queued behind it ({bound} ms)");
    }

    #[test]
    fn a_floor_frame_slowed_by_a_stall_does_not_hide_later_misses_for_good() {
        let mut chunks = Chunks::default();
        frames(&mut chunks, true, 1, |_| 150.);
        frames(&mut chunks, true, 1, |_| 100.);
        let admitted = frames(&mut chunks, true, 64, |taps| 1. + taps as f64 / 2e4);
        let ms = 1. + *admitted.last().unwrap() as f64 / 2e4;
        assert!(ms < 2. * FASTEST_INTERVAL_MS, "after a 150 ms frame and a 100 ms frame at the floor, moving frames that cost 1 ms plus 2e4 taps a millisecond still admitted {} taps and took {ms} ms", admitted.last().unwrap());
    }

    #[test]
    fn a_gated_frame_completing_does_not_open_the_gate_behind_full_frames_in_flight() {
        let mut chunks = Chunks::default();
        frames(&mut chunks, false, 1, |_| 5.);
        let queued = [0; 3].map(|_| chunks.submit(chunks.grant(false, FASTEST_INTERVAL_MS)));
        assert_eq!(queued.map(|grant| grant.taps), [IDLE_TAPS, IDLE_TAPS, 0]);
        for grant in &queued[..2] { chunks.complete(*grant, [0., 5.], FASTEST_INTERVAL_MS); }
        let behind = chunks.submit(chunks.grant(false, FASTEST_INTERVAL_MS));
        assert_eq!(behind.taps, IDLE_TAPS);
        chunks.complete(queued[2], [0., 0.5], FASTEST_INTERVAL_MS);
        let next = [0; 4].map(|_| chunks.submit(chunks.grant(false, FASTEST_INTERVAL_MS)).taps);
        assert!(next.iter().filter(|taps| **taps > UNIT).count() <= 1, "with one 8 Mi frame of 4.5 ms best-effort work still in flight, the next frames admitted {next:?}");
    }

    #[test]
    fn best_effort_waits_while_the_frames_in_flight_hold_more_than_one_interval_of_gpu_work() {
        let mut chunks = Chunks::default();
        frames(&mut chunks, false, 1, |_| 5.);
        let behind_presentations = [0; 5].map(|_| chunks.submit(chunks.grant(false, FASTEST_INTERVAL_MS)).taps);
        assert_eq!(behind_presentations[..2], [IDLE_TAPS; 2], "frames whose own GPU work fits one interval wait only for each other");
        assert_eq!([chunks.grant(true, FASTEST_INTERVAL_MS).taps, chunks.grant(false, FASTEST_INTERVAL_MS).taps], [0, 0], "best-effort behind more than one interval of queued frames");
        let mut chunks = Chunks::default();
        frames(&mut chunks, false, 1, |_| 1.);
        let behind_presentations = [0; 8].map(|_| chunks.submit(chunks.grant(false, FASTEST_INTERVAL_MS)).taps);
        assert_eq!(behind_presentations, [IDLE_TAPS; 8], "frames queued behind presentations with 1 ms of their own work each");
    }

    #[test]
    fn allow_stamp_preview_drops_when_in_flight_exceeds_interval() {
        let mut pace = FramePace::default();
        assert!(pace.allow_stamp_preview());

        let grant = {
            let mut c = pace.chunks.lock().unwrap();
            let g0 = c.grant(true, FASTEST_INTERVAL_MS);
            let g = c.submit(g0);
            c.complete(g, [0.5, 10.0], FASTEST_INTERVAL_MS);
            let g1 = c.grant(true, FASTEST_INTERVAL_MS);
            c.submit(g1)
        };
        assert!(!pace.allow_stamp_preview());
        pace.chunks
            .lock()
            .unwrap()
            .complete(grant, [0.5, 10.0], FASTEST_INTERVAL_MS);
        assert!(pace.allow_stamp_preview());

        for _ in 0..SPACINGS {
            pace.space(0, SLOWEST_INTERVAL_MS);
        }
        let g1 = {
            let mut c = pace.chunks.lock().unwrap();
            let g = c.grant(true, SLOWEST_INTERVAL_MS);
            c.submit(g)
        };
        assert!(pace.allow_stamp_preview());
        let g2 = {
            let mut c = pace.chunks.lock().unwrap();
            let g = c.grant(true, SLOWEST_INTERVAL_MS);
            c.submit(g)
        };
        assert!(!pace.allow_stamp_preview());
        pace.chunks
            .lock()
            .unwrap()
            .complete(g1, [0.5, 10.0], SLOWEST_INTERVAL_MS);
        assert!(pace.allow_stamp_preview());
        pace.chunks
            .lock()
            .unwrap()
            .complete(g2, [0.5, 10.0], SLOWEST_INTERVAL_MS);
    }

    #[test]
    fn finishing_and_readback_do_not_suppress_live_tip_or_moving_taps_but_gate_idle() {
        let mut pace = FramePace::default();
        let interval = FASTEST_INTERVAL_MS;
        let moving_taps = {
            let mut c = pace.chunks.lock().unwrap();
            let g0 = c.grant(true, interval);
            let seed = c.submit(g0);
            c.complete(seed, [0.5, 5.0], interval);
            c.grant(true, interval).taps
        };
        let live = {
            let g = pace.chunks.lock().unwrap().grant(true, interval);
            LiveFlight::new(pace.chunks.clone(), g, interval)
        };
        pace.pin_finish_cost(FinishKind::StampMerge, 1.1);
        pace.pin_finish_cost(FinishKind::Readback, 0.05);
        let finish = pace.reserve_finish(FinishKind::StampMerge, 3, 3).unwrap();
        let readback = pace.ledger().reserve_worker(FinishKind::Readback, 100).unwrap();
        assert!(pace.allow_stamp_preview());
        assert_eq!(pace.chunks.lock().unwrap().grant(true, interval).taps, moving_taps);
        assert_eq!(pace.chunks.lock().unwrap().grant(false, interval).taps, 0);
        assert!(!pace.idle_budget_ready());
        drop((readback, finish, live));
    }

    #[test]
    fn allow_stamp_preview_stays_enabled_with_only_finishing_and_readback_in_flight() {
        let mut pace = FramePace::default();
        pace.pin_finish_cost(FinishKind::StampMerge, 1.0);
        pace.pin_finish_cost(FinishKind::Readback, 0.05);
        let step1 = pace.reserve_finish(FinishKind::StampMerge, 16, 16).unwrap();
        let step2 = pace.reserve_finish(FinishKind::StampMerge, 16, 16).unwrap();
        let readback = pace.ledger().reserve_worker(FinishKind::Readback, 100).unwrap();
        assert!(pace.allow_stamp_preview());
        assert_eq!(pace.chunks.lock().unwrap().grant(true, FASTEST_INTERVAL_MS).taps, MOVING_TAPS);
        assert_eq!(pace.chunks.lock().unwrap().grant(false, FASTEST_INTERVAL_MS).taps, 0);
        assert!(!pace.idle_budget_ready());
        drop((readback, step2, step1));
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn discarding_or_retiring_a_submitted_encoder_releases_in_flight_frame_pace() {
        let r = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut pace = FramePace::default();
        pace.start(&r.device, &r.queue);
        pace.begin(true);
        let encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        pace.submitted(&encoder, Instant::now(), 0, false);
        assert!(!pace.allow_stamp_preview());
        drop(encoder);
        {
            let chunks = pace.chunks.lock().unwrap();
            assert_eq!(chunks.in_flight, [0, 0]);
            assert_eq!(chunks.in_flight_frames, 0);
        }
        assert!(pace.allow_stamp_preview());

        pace.start(&r.device, &r.queue);
        pace.begin(true);
        let encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        pace.submitted(&encoder, Instant::now(), 0, false);
        r.device.poll_binding().retire_lost(|| {});
        assert!(encoder.submit(&r.queue).is_none());
        {
            let chunks = pace.chunks.lock().unwrap();
            assert_eq!(chunks.in_flight, [0, 0]);
            assert_eq!(chunks.in_flight_frames, 0);
        }
        assert!(pace.allow_stamp_preview());
    }

    #[test]
    fn finishing_ledger_model_holds_across_all_combinations() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Mode { Steady, JumpUp4x, JumpDown4x, ForeignLoad, DiscardSteps, LiveHalf, LiveFull }

        let run_on = |pace: &mut FramePace, cost_per_page: f64, fixed_ms: f64, pages: usize, thread_ms: f64, window: usize, mode: Mode| -> (f64, f64, usize) {
            let interval_ms = pace.chunks.lock().unwrap().interval_ms;
            let (mut now, mut gpu_free, mut earlier_done) = (0.0f64, 0.0f64, None::<f64>);
            let (mut remaining, mut done_pages, mut steps, mut pictures) = (pages, 0usize, 0usize, 0usize);
            let mut live_flight: Option<(f64, LiveFlight, f64)> = None;
            let mut finish_flights: VecDeque<(f64, FinishGuard, f64)> = VecDeque::new();
            let mut next_live_at = 0.0f64;
            let mut observed_window: VecDeque<usize> = pace.chunks.lock().unwrap().finish[FinishKind::StampMerge as usize].samples.iter().map(|&(u, _)| u).collect();
            let mut prev_step_end = 0.0f64;
            let mut ramped = false;
            let mut max_idle = 0.0f64;
            let half = interval_ms * 0.5;
            let steady_u = if fixed_ms + cost_per_page <= half {
                ((half - fixed_ms) / cost_per_page).floor().max(1.) as usize
            } else { 0 };
            let steady_card_bound = steady_u >= 1 && fixed_ms + steady_u as f64 * cost_per_page >= thread_ms + 1e-6;

            let drain = |at: f64, live: &mut Option<(f64, LiveFlight, f64)>, finishes: &mut VecDeque<(f64, FinishGuard, f64)>, window_u: &mut VecDeque<usize>| {
                loop {
                    let live_end = live.as_ref().map(|(e, ..)| *e).filter(|&e| e <= at + 1e-9);
                    let fin_end = finishes.front().map(|(e, ..)| *e).filter(|&e| e <= at + 1e-9);
                    match (live_end, fin_end) {
                        (Some(le), Some(fe)) if le <= fe => {
                            let (_, flight, busy) = live.take().unwrap();
                            flight.complete([0., busy], interval_ms, 0, false);
                        }
                        (_, Some(_)) => {
                            let (_, guard, busy) = finishes.pop_front().unwrap();
                            let u = guard.units();
                            if busy > interval_ms * 0.5 { window_u.clear(); }
                            if window_u.len() == FinishTrack::WINDOW { window_u.pop_front(); }
                            window_u.push_back(u);
                            guard.complete(busy);
                        }
                        (Some(_), None) => {
                            let (_, flight, busy) = live.take().unwrap();
                            flight.complete([0., busy], interval_ms, 0, false);
                        }
                        (None, None) => break,
                    }
                }
            };

            let max_iters = pages.saturating_mul(8) + 256;
            for iter in 0..max_iters {
                drain(now, &mut live_flight, &mut finish_flights, &mut observed_window);
                if remaining == 0 { break; }
                if matches!(mode, Mode::LiveHalf | Mode::LiveFull) && live_flight.is_none() && now + 1e-9 >= next_live_at {
                    let grant = pace.chunks.lock().unwrap().grant(true, interval_ms);
                    let flight = LiveFlight::new(pace.chunks.clone(), grant, interval_ms);
                    let live_gpu = if mode == Mode::LiveFull { interval_ms } else { interval_ms * 0.5 };
                    let start = gpu_free.max(now);
                    let end = start + live_gpu;
                    let busy = end - earlier_done.map_or(now, |e| e.max(now));
                    (gpu_free, earlier_done) = (end, Some(end));
                    live_flight = Some((end, flight, busy));
                    pictures += 1;
                    next_live_at = now + interval_ms;
                }
                let known_before = pace.chunks.lock().unwrap().finish[FinishKind::StampMerge as usize].ms_per_unit();
                let smallest_before = known_before.unwrap_or(interval_ms);
                if let Some(guard) = pace.reserve_finish(FinishKind::StampMerge, remaining, window) {
                    let units = guard.units();
                    assert!(units >= 1 && units <= window.min(remaining), "window violation: units={units} window={window} remaining={remaining}");
                    if let Some(cap) = observed_window.iter().copied().max() {
                        assert!(units <= cap.saturating_mul(2).max(1), "2x step cap violation: units={units} max={cap}");
                    }
                    let total = pace.chunks.lock().unwrap().total_reserved_ms();
                    assert!(total <= interval_ms + smallest_before + 1e-6,
                        "reserved {total} exceeded interval {interval_ms} + smallest {smallest_before} (cost={cost_per_page} fixed={fixed_ms} pages={pages} mode={mode:?})");
                    if units > 1 {
                        assert!(total <= interval_ms + 1e-6, "multi-page step reserved {total} > interval {interval_ms}");
                    }
                    steps += 1;
                    if mode == Mode::DiscardSteps && steps % 4 == 2 {
                        drop(guard);
                        now += thread_ms.max(0.01);
                        continue;
                    }
                    now += thread_ms;
                    if mode == Mode::Steady && window == usize::MAX && thread_ms < half && steady_card_bound && ramped {
                        max_idle = max_idle.max((now - prev_step_end).max(0.0));
                    }
                    let mult = match mode {
                        Mode::JumpUp4x if done_pages >= pages / 2 => 4.0,
                        Mode::JumpDown4x if done_pages >= pages / 2 => 0.25,
                        _ => 1.0,
                    };
                    let foreign = if mode == Mode::ForeignLoad && steps % 3 == 0 { interval_ms * 0.75 } else { 0.0 };
                    let actual_gpu = fixed_ms + units as f64 * cost_per_page * mult;
                    let start = gpu_free.max(now) + foreign;
                    let end = start + actual_gpu;
                    let busy = end - earlier_done.map_or(now, |e| e.max(now));
                    (gpu_free, earlier_done) = (end, Some(end));
                    if known_before.is_some() && units >= steady_u && actual_gpu >= thread_ms {
                        ramped = true;
                    }
                    prev_step_end = end;
                    finish_flights.push_back((end, guard, busy));
                    remaining -= units;
                    done_pages += units;
                } else {
                    let next = [
                        live_flight.as_ref().map(|(e, ..)| *e),
                        finish_flights.front().map(|(e, ..)| *e),
                        (matches!(mode, Mode::LiveHalf | Mode::LiveFull) && live_flight.is_none()).then_some(next_live_at),
                    ].into_iter().flatten().reduce(f64::min);
                    let next = next.unwrap_or_else(|| panic!("stalled with remaining={remaining} iter={iter} mode={mode:?}"));
                    now = next.max(now + 1e-6);
                }
            }
            assert_eq!(remaining, 0, "did not finish (cost={cost_per_page} fixed={fixed_ms} pages={pages} interval={interval_ms} thread={thread_ms} window={window} mode={mode:?})");
            if mode == Mode::LiveFull {
                assert!(pictures <= pages, "live-full took {pictures} pictures for {pages} pages");
            }
            let end_all = live_flight.as_ref().map(|(e, ..)| *e).into_iter()
                .chain(finish_flights.iter().map(|(e, ..)| *e))
                .reduce(f64::max).unwrap_or(now);
            drain(end_all + 1., &mut live_flight, &mut finish_flights, &mut observed_window);
            let c = pace.chunks.lock().unwrap();
            assert_eq!(c.finish_in_flight, 0);
            assert_eq!(c.finish_reserved_ms, 0.);
            assert_eq!(c.in_flight_frames, 0);
            assert_eq!(c.in_flight, [0, 0]);
            assert_eq!(c.live_reserved_ms, 0.);
            (end_all, max_idle, steps)
        };

        let run = |cost_per_page: f64, fixed_ms: f64, pages: usize, hertz: u32, thread_ms: f64, window: usize, mode: Mode| -> (f64, f64, usize) {
            let mut pace = FramePace::default();
            pace.set_display_rate(hertz);
            for _ in 0..SPACINGS { pace.space(1, 1.0); }
            run_on(&mut pace, cost_per_page, fixed_ms, pages, thread_ms, window, mode)
        };

        let mut tcl_pace = FramePace::default();
        tcl_pace.set_display_rate(60);
        for _ in 0..SPACINGS { tcl_pace.space(1, 1.0); }
        assert!((tcl_pace.chunks.lock().unwrap().interval_ms - SLOWEST_INTERVAL_MS).abs() < 1e-6);
        let (tcl_cold_ms, tcl_cold_idle, tcl_cold_steps) = run_on(&mut tcl_pace, 0.95, 0.0, 318, 4.0, usize::MAX, Mode::Steady);
        let (tcl_warm_ms, tcl_warm_idle, tcl_warm_steps) = run_on(&mut tcl_pace, 0.95, 0.0, 318, 4.0, usize::MAX, Mode::Steady);
        assert!(tcl_cold_idle <= 1e-6 && tcl_warm_idle <= 1e-6,
            "property (e): TCL 318-page finish waited between steps (cold={tcl_cold_ms:.2}ms idle={tcl_cold_idle:.3}ms, warm={tcl_warm_ms:.2}ms idle={tcl_warm_idle:.3}ms)");
        assert!(tcl_cold_steps <= 46 && tcl_warm_steps <= 41,
            "property (e): TCL 60 Hz 318-page finish took cold={tcl_cold_steps} warm={tcl_warm_steps} steps");

        for cost in [0.005, 0.05, 0.95, 3.0, 10.0] {
            for fixed in [0.0, 1.0, 5.0] {
                for pages in [1, 17, 200, 6000] {
                    for hertz in [120, 90, 60] {
                        for thread in [0.0, 4.0, 20.0] {
                            for window in [1, 16, usize::MAX] {
                                for mode in [Mode::Steady, Mode::JumpUp4x, Mode::JumpDown4x, Mode::ForeignLoad, Mode::DiscardSteps, Mode::LiveHalf, Mode::LiveFull] {
                                    let (_, idle, _) = run(cost, fixed, pages, hertz, thread, window, mode);
                                    assert!(idle <= 1e-6, "property (e): card waited {idle:.3} ms between steps after ramp (cost={cost} fixed={fixed} pages={pages} hertz={hertz} thread={thread})");
                                }
                            }
                        }
                    }
                }
            }
        }

        let pace = FramePace::default();
        assert!(!pace.inline_fits(FinishKind::StampMerge, 1));
        assert!(pace.reserve_inline(FinishKind::StampMerge, 1).is_none());
        let g = pace.reserve_finish(FinishKind::StampMerge, 4, 4).unwrap();
        assert_eq!(g.units(), 1);
        g.complete(2.0);
        assert!(pace.inline_fits(FinishKind::StampMerge, 4));
        assert!(!pace.inline_fits(FinishKind::StampMerge, 5));
        let inline = pace.reserve_inline(FinishKind::StampMerge, 3).unwrap();
        assert!((pace.chunks.lock().unwrap().finish_reserved_ms - 6.0).abs() < 1e-6);
        inline.complete(99.0);
        assert!((pace.chunks.lock().unwrap().finish[FinishKind::StampMerge as usize].ms_per_unit().unwrap() - 2.0).abs() < 1e-6);

        let mut g = pace.reserve_finish(FinishKind::StampMerge, 10, 10).unwrap();
        assert_eq!(g.units(), 2);
        g.adjust(1, true);
        assert!((pace.chunks.lock().unwrap().finish_reserved_ms - 2.0).abs() < 1e-6);
        g.adjust(0, false);
        assert_eq!(pace.chunks.lock().unwrap().finish_in_flight, 0);
        assert_eq!(pace.chunks.lock().unwrap().finish_reserved_ms, 0.);
        g.complete(10.0);
        assert_eq!(pace.chunks.lock().unwrap().finish_in_flight, 0);

        let ledger = pace.ledger();
        let live_grant = pace.chunks.lock().unwrap().grant(true, FASTEST_INTERVAL_MS);
        let live = LiveFlight::new(pace.chunks.clone(), live_grant, FASTEST_INTERVAL_MS);
        let worker = ledger.reserve_worker(FinishKind::Readback, 8).unwrap();
        assert_eq!(worker.units(), 1);
        drop(worker);
        drop(live);
        let c = pace.chunks.lock().unwrap();
        assert_eq!(c.finish_in_flight, 0);
        assert_eq!(c.finish_reserved_ms, 0.);
        assert_eq!(c.in_flight_frames, 0);
    }

    #[test]
    fn finishing_ledger_worker_and_window_model_avoids_deadlock_and_starvation() {
        let run = |pages: usize, step_cost: f64, copy_cost: f64, map_wait: f64, hertz: u32, thread_ms: f64, window: usize, check_speed: bool| -> f64 {
            let mut pace = FramePace::default();
            pace.set_display_rate(hertz);
            for _ in 0..SPACINGS { pace.space(1, 1.0); }
            let interval_ms = pace.chunks.lock().unwrap().interval_ms;
            let ledger = pace.ledger();
            let (mut now, mut gpu_free, mut earlier_done) = (0.0f64, 0.0f64, None::<f64>);
            let (mut remaining, mut in_window, mut ready_for_worker, mut recycled) = (pages, 0usize, 0usize, 0usize);
            let mut finish_flights: VecDeque<(f64, FinishGuard, usize, f64)> = VecDeque::new();
            let mut worker_gpu: Option<(f64, FinishGuard, usize, f64)> = None;
            let mut worker_map_end: Option<(f64, usize)> = None;
            let mut finisher_free_at = 0.0f64;
            let mut worker_chunks = 0usize;

            let max_iters = pages.saturating_mul(12) + 512;
            for iter in 0..max_iters {
                loop {
                    let fe = finish_flights.front().map(|(e, ..)| *e).filter(|&e| e <= now + 1e-9);
                    let wg = worker_gpu.as_ref().map(|(e, ..)| *e).filter(|&e| e <= now + 1e-9);
                    let wm = worker_map_end.map(|(e, _)| e).filter(|&e| e <= now + 1e-9);
                    let earliest = [fe, wg, wm].into_iter().flatten().reduce(f64::min);
                    let Some(t) = earliest else { break; };
                    if fe == Some(t) {
                        let (_, guard, units, busy) = finish_flights.pop_front().unwrap();
                        guard.complete(busy);
                        ready_for_worker += units;
                    } else if wg == Some(t) {
                        let (_, guard, units, busy) = worker_gpu.take().unwrap();
                        guard.complete(busy);
                        worker_map_end = Some((t + map_wait, units));
                    } else {
                        let (_, units) = worker_map_end.take().unwrap();
                        in_window -= units;
                        recycled += units;
                    }
                }
                if remaining == 0 && recycled == pages { break; }

                let mut progressed = false;
                if worker_gpu.is_none() && worker_map_end.is_none() && ready_for_worker > 0 {
                    let guard = ledger.reserve_worker(FinishKind::Readback, ready_for_worker).unwrap();
                    let w = guard.units();
                    assert!(w >= 1 && w <= ready_for_worker);
                    let c = pace.chunks.lock().unwrap();
                    let smallest = c.finish[FinishKind::StampMerge as usize].ms_per_unit().unwrap_or(interval_ms);
                    let worker_chunk = (interval_ms * 0.5).max(c.finish[FinishKind::Readback as usize].ms_per_unit().unwrap_or(interval_ms * 0.5));
                    assert!(c.total_reserved_ms() <= interval_ms + worker_chunk + smallest + 1e-6,
                        "worker pushed reserved {} > bound {}", c.total_reserved_ms(), interval_ms + worker_chunk + smallest);
                    drop(c);
                    ready_for_worker -= w;
                    worker_chunks += 1;
                    let start = gpu_free.max(now);
                    let end = start + w as f64 * copy_cost;
                    let busy = end - earlier_done.map_or(now, |e| e.max(now));
                    (gpu_free, earlier_done) = (end, Some(end));
                    worker_gpu = Some((end, guard, w, busy));
                    progressed = true;
                }

                let avail = window.saturating_sub(in_window);
                if remaining > 0 && avail > 0 && now + 1e-9 >= finisher_free_at
                    && let Some(guard) = pace.reserve_finish(FinishKind::StampMerge, remaining, avail)
                {
                    let u = guard.units();
                    assert!(u >= 1 && u <= avail.min(remaining));
                    let c = pace.chunks.lock().unwrap();
                    let smallest = c.finish[FinishKind::StampMerge as usize].ms_per_unit().unwrap_or(interval_ms);
                    let worker_chunk = (interval_ms * 0.5).max(c.finish[FinishKind::Readback as usize].ms_per_unit().unwrap_or(interval_ms * 0.5));
                    assert!(c.total_reserved_ms() <= interval_ms + worker_chunk + smallest + 1e-6,
                        "finisher pushed reserved {} > bound {}", c.total_reserved_ms(), interval_ms + worker_chunk + smallest);
                    drop(c);
                    let submitted = now + thread_ms;
                    finisher_free_at = submitted;
                    let start = gpu_free.max(submitted);
                    let end = start + u as f64 * step_cost;
                    let busy = end - earlier_done.map_or(submitted, |e| e.max(submitted));
                    (gpu_free, earlier_done) = (end, Some(end));
                    finish_flights.push_back((end, guard, u, busy));
                    remaining -= u;
                    in_window += u;
                    progressed = true;
                }

                if !progressed {
                    let next = [
                        finish_flights.front().map(|(e, ..)| *e),
                        worker_gpu.as_ref().map(|(e, ..)| *e),
                        worker_map_end.map(|(e, _)| e),
                        (remaining > 0 && avail > 0 && finisher_free_at > now + 1e-9).then_some(finisher_free_at),
                    ].into_iter().flatten().reduce(f64::min);
                    let next = next.unwrap_or_else(|| panic!("property (f): deadlock remaining={remaining} in_window={in_window} ready={ready_for_worker} recycled={recycled} iter={iter}"));
                    now = next.max(now + 1e-6);
                }
            }
            assert_eq!(remaining, 0);
            assert_eq!(recycled, pages);
            let c = pace.chunks.lock().unwrap();
            assert_eq!(c.finish_in_flight, 0);
            assert_eq!(c.finish_reserved_ms, 0.);
            drop(c);
            if check_speed {
                let steps_ms = pages as f64 * step_cost;
                let copies_gpu = pages as f64 * copy_cost;
                let max_half = ((interval_ms * 0.5 / copy_cost).floor().max(1.) as usize).min(pages);
                let chunk_cap = if window == usize::MAX { max_half } else { (window / 2).max(1).min(max_half) };
                let mut ramp_chunks = 0usize;
                let mut ramp_tiles = 0usize;
                let mut sz = 1usize;
                while sz < chunk_cap && ramp_tiles + sz < pages {
                    ramp_chunks += 1;
                    ramp_tiles += sz;
                    sz = sz.saturating_mul(2);
                }
                let min_chunks = ramp_chunks + (pages - ramp_tiles).div_ceil(chunk_cap);
                let copies_ms = copies_gpu + min_chunks as f64 * map_wait;
                let bound = 1.3 * (steps_ms + copies_gpu).max(copies_ms);
                assert!(now <= bound,
                    "property (f): finish took {now:.2} ms > 1.3 * max({:.2}, {copies_ms:.2}) = {bound:.2} ms (pages={pages} step={step_cost} copy={copy_cost} map={map_wait} window={window} chunks={worker_chunks} min={min_chunks})",
                    steps_ms + copies_gpu);
                assert!(worker_chunks <= min_chunks + 24,
                    "property (f): worker starved into {worker_chunks} chunks (expected <= {min_chunks} + 24, window={window})");
            }
            now
        };

        for window in [1, 4, 16, 64, usize::MAX] {
            for step_cost in [0.05, 0.95, 3.0, 10.0] {
                for hertz in [120, 60] {
                    run(64, step_cost, 0.036, 8.0, hertz, 2.0, window, false);
                }
            }
        }
        for window in [1, 4, 16, 32, 64, usize::MAX] {
            run(318, 0.95, 0.036, 8.0, 60, 4.0, window, window >= 32);
        }
        for window in [64, usize::MAX] {
            run(318, 1.04, 0.036, 8.0, 60, 4.0, window, true);
            run(2000, 0.05, 0.036, 8.0, 60, 1.0, window, true);
            run(1000, 0.95, 0.5, 4.0, 120, 2.0, window, true);
        }
    }

    #[test]
    fn sixty_hz_finish_keeps_two_eight_page_steps_in_flight_after_fast_idle_frames() {
        let mut pace = FramePace::default();
        pace.set_display_rate(60);
        for _ in 0..SPACINGS {
            pace.space(0, 1.0);
            pace.space(1, 1.0);
        }
        for _ in 0..4 {
            let g = pace.reserve_finish(FinishKind::StampMerge, 318, 318).unwrap();
            let u = g.units();
            g.complete(u as f64 * 0.95);
        }
        let first = pace.reserve_finish(FinishKind::StampMerge, 318, 318).unwrap();
        let second = pace.reserve_finish(FinishKind::StampMerge, 318 - first.units(), 318 - first.units()).unwrap();
        assert_eq!([first.units(), second.units()], [8, 8]);
        assert!(pace.reserve_finish(FinishKind::StampMerge, 302, 302).is_none());
        assert!((pace.interval_ms(0) - FASTEST_INTERVAL_MS).abs() < 1e-6);
        assert!((pace.interval_ms(1) - FASTEST_INTERVAL_MS).abs() < 1e-6);
        drop((second, first));
    }

    #[test]
    fn one_page_remainder_keeps_full_step_for_next_stroke_while_overrun_clears() {
        let mut pace = FramePace::default();
        pace.set_display_rate(60);
        for _ in 0..4 {
            let g = pace.reserve_finish(FinishKind::StampMerge, 318, 318).unwrap();
            let u = g.units();
            g.complete(u as f64 * 0.95);
        }
        let rem = pace.reserve_finish(FinishKind::StampMerge, 1, 1).unwrap();
        assert_eq!(rem.units(), 1);
        rem.complete(0.95);

        let first = pace.reserve_finish(FinishKind::StampMerge, 318, 318).unwrap();
        let second = pace.reserve_finish(FinishKind::StampMerge, 310, 310).unwrap();
        assert_eq!([first.units(), second.units()], [8, 8]);
        drop(second);

        first.complete(12.0);
        let after_overrun = pace.reserve_finish(FinishKind::StampMerge, 318, 318).unwrap();
        assert_eq!(after_overrun.units(), 5);
        drop(after_overrun);
    }

    #[test]
    fn display_rate_changes_adjust_finish_step_immediately() {
        let mut pace = FramePace::default();
        pace.set_display_rate(60);
        for _ in 0..4 {
            let g = pace.reserve_finish(FinishKind::StampMerge, 318, 318).unwrap();
            let u = g.units();
            g.complete(u as f64 * 0.95);
        }
        for (hertz, expected) in [(60, 8), (120, 4), (90, 5), (60, 8)] {
            pace.set_display_rate(hertz);
            let g = pace.reserve_finish(FinishKind::StampMerge, 318, 318).unwrap();
            assert_eq!(g.units(), expected, "rate {hertz} Hz");
            drop(g);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn renderer_display_rate_controls_finish_step_across_rate_changes() {
        use layer_render::CanvasRenderer;
        let mut r = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        r.set_display_rate(60);
        for _ in 0..SPACINGS { r.frame_pace.space(1, 1.0); }
        for _ in 0..4 {
            let g = r.frame_pace.reserve_finish(FinishKind::StampMerge, 318, 318).unwrap();
            let u = g.units();
            g.complete(u as f64 * 0.95);
        }
        for (hertz, expected) in [(60, 8), (120, 4), (90, 5)] {
            r.set_display_rate(hertz);
            let g = r.frame_pace.reserve_finish(FinishKind::StampMerge, 318, 318).unwrap();
            assert_eq!(g.units(), expected, "renderer rate {hertz} Hz");
            drop(g);
        }
    }
}
