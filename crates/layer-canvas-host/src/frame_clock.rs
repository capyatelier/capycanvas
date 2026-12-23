use crate::pacing::{same_refresh, FrameAim, FrameFeedback, FramePacer, PaceTarget, Scheduled};
use crate::platform::InkPresentation;
use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
};

const PRESENTATION_BOUND_PERIODS: u64 = 4;
const QUEUED_INK_FRAMES: usize = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum PresentTiming {
    #[default]
    Vsync,
    Immediate,
    OnArrival,
    VsyncOnArrival,
}

impl PresentTiming {
    pub fn for_surface(mode: wgpu::PresentMode, ink: InkPresentation) -> Self {
        match mode {
            wgpu::PresentMode::Immediate => Self::Immediate,
            wgpu::PresentMode::SharedDemandRefresh => Self::OnArrival,
            _ if ink == InkPresentation::RetainedOnArrival => Self::VsyncOnArrival,
            _ => Self::Vsync,
        }
    }
}

/// The compositor's display phase, not the frequency of GTK scene updates.
/// Presentation feedback corrects startup/monitor phase shifts without input-thread locks.
#[derive(Default)]
pub struct FrameClock {
    presented_frames: layer_render::PresentationRate,
    submitted_frames: layer_render::PresentationRate,
    phase_ns: AtomicU64,
    period_ns: AtomicU64,
    pacer: Mutex<FramePacer>,
    leads: [AtomicU64; 2],
    dedicated_owner: AtomicBool,
    timing: AtomicU8,
    latch_lead_ns: AtomicU64,
    run_latch_ns: AtomicU64,
    last_ready: Mutex<(u64, u64)>,
    grid_epoch: AtomicU64,
    frames_aimed: AtomicU64,
    glass: Mutex<layer_render::GlassLatency>,
    updates: AtomicU64,
    updates_used: AtomicU64,
    update_taken: AtomicU64,
    update_wanted: AtomicBool,
    presentations: Mutex<VecDeque<(u64, u64)>>,
    next_presentation: AtomicU64,
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    worker_wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    recorder: crate::frame_record::RecorderSlot,
    #[cfg(any(test, feature = "bench"))]
    shown_source: AtomicU8,
}
impl FrameClock {
    pub fn set_recorder(&self, recorder: Option<Arc<crate::frame_record::FrameRecorder>>) {
        self.recorder.set(recorder);
    }
    pub fn recorder(&self) -> &crate::frame_record::RecorderSlot {
        &self.recorder
    }
    #[cfg(any(test, feature = "bench"))]
    pub fn shown_source(&self) -> crate::frame_record::ShownSource {
        crate::frame_record::ShownSource::from_code(self.shown_source.load(Ordering::Relaxed))
    }
    #[cfg(any(test, feature = "bench"))]
    fn record_shown(&self, frame: &FrameFeedback, time: u64, source: crate::frame_record::ShownSource) {
        self.shown_source.store(source as u8, Ordering::Relaxed);
        let shown = source.shown();
        if frame.present_id != 0 {
            self.recorder.with(|recorder| recorder.shown(frame.present_id, time, shown));
        }
    }
    pub fn set_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        *self.wake.lock().unwrap() = Some(wake);
    }
    pub fn set_worker_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        *self.worker_wake.lock().unwrap() = Some(wake);
    }
    fn wake(&self) {
        let wake = self.wake.lock().unwrap().clone();
        if let Some(wake) = wake {
            wake();
        }
    }
    fn wake_worker(&self) {
        let wake = self.worker_wake.lock().unwrap().clone();
        if let Some(wake) = wake {
            wake();
        }
    }
    pub fn set_dedicated_owner(&self, dedicated: bool) {
        self.dedicated_owner.store(dedicated, Ordering::Relaxed);
    }
    pub fn set_present_timing(&self, timing: PresentTiming) {
        if self.timing.swap(timing as u8, Ordering::AcqRel) != timing as u8 {
            self.grid_epoch.fetch_add(1, Ordering::AcqRel);
        }
    }
    fn present_timing(&self) -> PresentTiming {
        match self.timing.load(Ordering::Acquire) {
            1 => PresentTiming::Immediate,
            2 => PresentTiming::OnArrival,
            3 => PresentTiming::VsyncOnArrival,
            _ => PresentTiming::Vsync,
        }
    }
    pub fn immediate(&self) -> bool {
        matches!(self.present_timing(), PresentTiming::Immediate | PresentTiming::OnArrival)
    }
    fn targets_vblank(&self) -> bool {
        matches!(self.present_timing(), PresentTiming::Vsync | PresentTiming::VsyncOnArrival)
    }
    fn holds_until_presented(&self) -> bool {
        self.present_timing() == PresentTiming::VsyncOnArrival
    }
    pub fn tick(&self, expected_present_ns: u64, deadline_ns: u64, period_ns: u64) {
        self.observe_target(expected_present_ns, deadline_ns, period_ns);
        self.updates.fetch_add(1, Ordering::SeqCst);
        if self.update_wanted.swap(false, Ordering::SeqCst) {
            self.wake();
        }
    }
    pub fn input_frame(&self, fresh_input: bool) -> Option<bool> {
        if !fresh_input {
            return None;
        }
        match self.present_timing() {
            PresentTiming::OnArrival | PresentTiming::Immediate => Some(true),
            PresentTiming::VsyncOnArrival => Some(self.update_due()),
            PresentTiming::Vsync => None,
        }
    }
    fn update_due(&self) -> bool {
        let used = self.updates_used.load(Ordering::SeqCst);
        if self.updates.load(Ordering::SeqCst) <= used {
            self.update_wanted.store(true, Ordering::SeqCst);
        }
        let updates = self.updates.load(Ordering::SeqCst);
        self.update_taken.store(updates, Ordering::SeqCst);
        updates > used
    }
    pub fn awaiting_update(&self) -> bool {
        self.update_wanted.load(Ordering::SeqCst)
    }
    pub fn frame_submitted(&self) {
        self.updates_used.fetch_max(self.update_taken.load(Ordering::SeqCst), Ordering::SeqCst);
    }
    pub fn presenting(&self, now_ns: u64, ink: bool) -> u64 {
        if !self.holds_until_presented() || !ink {
            return 0;
        }
        let presentation = self.next_presentation.fetch_add(1, Ordering::Relaxed) + 1;
        self.presentations.lock().unwrap().push_back((presentation, now_ns));
        presentation
    }
    pub fn admits_frame(&self, in_flight: usize, frames_in_flight: usize, now_ns: u64) -> bool {
        if !self.holds_until_presented() {
            return in_flight < frames_in_flight;
        }
        self.expire_presentations(now_ns);
        in_flight == 0 && self.presentations.lock().unwrap().len() <= QUEUED_INK_FRAMES && self.update_due()
    }
    pub fn presentations_expire_at(&self) -> Option<u64> {
        let presentations = self.presentations.lock().unwrap();
        (self.holds_until_presented() && presentations.len() > QUEUED_INK_FRAMES)
            .then(|| presentations.front().map(|&(_, started_ns)| started_ns + PRESENTATION_BOUND_PERIODS * self.period()))
            .flatten()
    }
    pub fn presentation_pending(&self) -> bool {
        !self.presentations.lock().unwrap().is_empty()
    }
    pub fn expire_presentations(&self, now_ns: u64) {
        let bound = PRESENTATION_BOUND_PERIODS * self.period();
        self.release(|&(_, started_ns)| now_ns.saturating_sub(started_ns) >= bound);
    }
    pub fn release_presentations(&self) {
        self.release(|_| true);
    }
    fn release(&self, done: impl Fn(&(u64, u64)) -> bool) {
        let (owner_admitted, worker_idle) = {
            let mut presentations = self.presentations.lock().unwrap();
            let before = presentations.len();
            presentations.retain(|presentation| !done(presentation));
            let after = presentations.len();
            (
                before > QUEUED_INK_FRAMES && after <= QUEUED_INK_FRAMES,
                before > 0 && after == 0,
            )
        };
        if owner_admitted {
            self.wake();
        }
        if worker_idle {
            self.wake_worker();
        }
    }
    fn resolved(&self, frame: &FrameFeedback) {
        if frame.presentation != 0 {
            self.release(|&(presentation, _)| presentation == frame.presentation);
        }
    }
    pub fn frame_rate(&self, now_ns: u64) -> Option<layer_render::FrameRate> {
        layer_render::FrameRate::measure(&self.presented_frames, &self.submitted_frames, now_ns)
    }
    pub fn submitted(&self, now_ns: u64) {
        self.submitted_frames.observe(now_ns);
    }
    pub fn frame_ready(&self, frame: &FrameFeedback, ready_ns: u64) {
        #[cfg(any(test, feature = "bench"))]
        self.gpu_done(frame.present_id, ready_ns);
        if let Some(ready_ns) = frame.ready.as_ref().and_then(|ready| ready.ready(ready_ns)) {
            self.settled(frame, ready_ns);
        }
    }
    pub fn frame_handed(&self, frame: &FrameFeedback, presented: bool) {
        if let Some(ready_ns) = frame.ready.as_ref().and_then(|ready| ready.handed(presented)) {
            self.settled(frame, ready_ns);
        }
    }
    #[cfg(any(test, feature = "bench"))]
    pub fn gpu_done(&self, present_id: u64, done_ns: u64) {
        if present_id != 0 {
            self.recorder.with(|recorder| recorder.done(present_id, done_ns));
        }
    }
    fn settled(&self, frame: &FrameFeedback, ready_ns: u64) {
        if let Some(target) = frame.paced {
            self.pacer.lock().unwrap().ready(target, ready_ns);
        }
        let mut last_ready = self.last_ready.lock().unwrap();
        if frame.id >= last_ready.0 {
            *last_ready = (frame.id, ready_ns);
        }
    }
    pub fn ready_for(&self, id: u64) -> Option<u64> {
        let (ready_id, ready_ns) = *self.last_ready.lock().unwrap();
        (ready_id == id && id != 0).then_some(ready_ns)
    }
    pub fn grid_epoch(&self) -> u64 {
        self.grid_epoch.load(Ordering::Acquire)
    }
    pub fn begin_run(&self) {
        if self.immediate() {
            return;
        }
        self.run_latch_ns.store(self.latch_lead_ns.load(Ordering::Relaxed), Ordering::Relaxed);
        self.pacer.lock().unwrap().begin_run();
    }
    pub fn latch(&self) -> u64 {
        self.run_latch_ns.load(Ordering::Relaxed)
    }
    pub fn observe_target(&self, expected_present_ns: u64, deadline_ns: u64, period_ns: u64) {
        self.latch_lead_ns.store(expected_present_ns.saturating_sub(deadline_ns), Ordering::Relaxed);
        self.observe(expected_present_ns, period_ns);
    }
    fn default_lead(&self, period: u64, stroke: bool) -> u64 {
        let latch = self.latch();
        let work = self.pacer.lock().unwrap().work(period, stroke);
        if latch > 0 {
            return latch + work.map_or(period, |work| (work + period / 32).clamp(period / 4, period));
        }
        if self.dedicated_owner.load(Ordering::Relaxed) && (stroke || work.unwrap_or(0) <= period * 3 / 8) {
            period * 11 / 16
        } else {
            period * 3 / 4
        }
    }
    pub fn presented(&self, time: u64, refresh: u64, frame: &FrameFeedback) {
        #[cfg(any(test, feature = "bench"))]
        self.record_shown(frame, time, crate::frame_record::ShownSource::Wayland);
        self.presented_frames.observe(time);
        self.learn(time, refresh, frame, false);
    }
    pub fn reported(&self, presented_ns: u64, observed_ns: u64, refresh: u64, frame: &FrameFeedback) {
        #[cfg(any(test, feature = "bench"))]
        if presented_ns > 0 {
            self.record_shown(frame, presented_ns, crate::frame_record::ShownSource::Presented);
        } else if frame.present_id != 0 {
            self.recorder.with(|recorder| recorder.discarded(frame.present_id));
        }
        if presented_ns > 0 {
            self.presented_frames.observe(presented_ns);
            self.learn(presented_ns, refresh, frame, true);
        } else {
            self.presented_frames.observe(observed_ns);
            self.resolved(frame);
        }
    }
    pub fn inferred_presentation(&self, time: u64, refresh: u64, frame: &FrameFeedback) {
        #[cfg(any(test, feature = "bench"))]
        self.record_shown(frame, time, crate::frame_record::ShownSource::DxgiInferred);
        self.learn(time, refresh, frame, false);
    }
    fn learn(&self, time: u64, refresh: u64, frame: &FrameFeedback, queued: bool) {
        self.observe(time, refresh);
        self.glass.lock().unwrap().presented(time, frame.target_ns);
        {
            let mut pacer = self.pacer.lock().unwrap();
            pacer.presented(time, refresh, frame.paced.map(|target| (target, frame.ready_ns())), queued);
            for (stroke, lead) in [false, true].into_iter().zip(&self.leads) {
                lead.store(pacer.lead(refresh, stroke).map_or(0, |ns| refresh << 32 | ns), Ordering::Release);
            }
        }
        self.resolved(frame);
    }
    pub fn discarded(&self, frame: &FrameFeedback) {
        if frame.present_id != 0 {
            self.recorder.with(|recorder| recorder.discarded(frame.present_id));
        }
        if let Some(target) = frame.paced {
            self.pacer.lock().unwrap().discarded(target, frame.ready_ns());
        }
        self.resolved(frame);
    }
    pub fn observe(&self, time: u64, period: u64) {
        let previous = self.phase_ns.load(Ordering::Relaxed);
        let old_period = self.period_ns.load(Ordering::Relaxed);
        let drift = if period > 0 {
            let delta = (time % period).abs_diff(previous % period);
            delta.min(period - delta)
        } else { 0 };
        let rate_changed = !same_refresh(old_period, period);
        if rate_changed || drift > period / 16 || time.saturating_sub(previous) >= 1_000_000_000 {
            self.period_ns.store(period, Ordering::Relaxed);
            self.phase_ns.store(if period > 0 { time } else { 0 }, Ordering::Release);
        }
        if rate_changed {
            self.grid_epoch.fetch_add(1, Ordering::AcqRel);
        }
    }
    pub fn refresh(&self) -> Option<u64> {
        Some(self.period_ns.load(Ordering::Relaxed)).filter(|period| (1_000_000..=1_000_000_000).contains(period))
    }
    pub fn period(&self) -> u64 {
        self.refresh().unwrap_or(crate::clock::FRAME_NS)
    }
    pub fn catch_up(&self, deadline: u64) -> u64 {
        self.pacer.lock().unwrap().catch_up(deadline, self.period())
    }
    pub fn lead(&self, period: u64, stroke: bool) -> u64 {
        let learned = self.leads[usize::from(stroke)].load(Ordering::Acquire);
        if same_refresh(learned >> 32, period) {
            learned & u64::from(u32::MAX)
        } else {
            self.default_lead(period, stroke)
        }
    }
    pub fn grid(&self) -> Option<Grid> {
        let phase_ns = self.phase_ns.load(Ordering::Acquire);
        let period_ns = self.refresh()?;
        (phase_ns != 0).then_some(Grid { phase_ns, period_ns })
    }
    pub fn next_presentation(&self, now: u64) -> Option<u64> {
        Some(self.grid()?.next(now))
    }
    pub fn nearest_refresh(&self, time_ns: u64) -> u64 {
        match self.grid() {
            Some(grid) if self.targets_vblank() => grid.nearest(time_ns),
            _ => time_ns,
        }
    }
    pub fn target(&self, now: u64) -> u64 {
        match self.present_timing() {
            PresentTiming::Immediate => now,
            PresentTiming::OnArrival => now + self.period(),
            PresentTiming::Vsync | PresentTiming::VsyncOnArrival => self.next_presentation(now).unwrap_or_else(|| now + self.period()),
        }
    }
    pub fn presentation(&self, now: u64) -> u64 {
        let target = self.target(now);
        if self.targets_vblank() { self.glass.lock().unwrap().presentation(target) } else { target }
    }
    pub fn aim(&self, now: u64, scheduled: Option<Scheduled>, stroke: bool) -> (FrameAim, u64) {
        if !self.targets_vblank() {
            return (FrameAim::default(), self.target(now));
        }
        let grid = self.grid();
        let period = grid.map_or_else(|| self.period(), |grid| grid.period_ns);
        let paced_target = grid.map(|grid| match scheduled {
            Some(frame) => grid.nearest(frame.refresh_ns),
            None => grid.after_lead(now, self.lead(period, stroke)),
        });
        let target_ns = paced_target.unwrap_or_else(|| self.target(now));
        let period_ns = if paced_target.is_some() { period } else { 0 };
        let id = self.frames_aimed.fetch_add(1, Ordering::Relaxed) + 1;
        let aim = FrameAim { id, target_ns, period_ns, paced: PaceTarget::for_frame(self, target_ns, period, scheduled) };
        (aim, self.glass.lock().unwrap().presentation(target_ns))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub phase_ns: u64,
    pub period_ns: u64,
}

impl Grid {
    pub fn next(self, time_ns: u64) -> u64 {
        if self.phase_ns > time_ns {
            self.phase_ns - (self.phase_ns - time_ns - 1) / self.period_ns * self.period_ns
        } else {
            self.phase_ns + ((time_ns - self.phase_ns) / self.period_ns + 1) * self.period_ns
        }
    }
    pub fn nearest(self, time_ns: u64) -> u64 {
        let offset = i128::from(time_ns) - i128::from(self.phase_ns);
        let period = i128::from(self.period_ns);
        u64::try_from(i128::from(self.phase_ns) + (offset + period / 2).div_euclid(period) * period).unwrap_or(time_ns)
    }
    pub fn after_lead(self, start_ns: u64, lead_ns: u64) -> u64 {
        self.next((start_ns + lead_ns).saturating_sub(self.period_ns / 16))
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;
    use crate::pacing::{next_refresh, Lead};
    fn paced_target(clock: &FrameClock, start_ns: u64, lead: u64) -> Option<u64> {
        Some(clock.grid()?.after_lead(start_ns, lead))
    }
    use layer_render::{FrameRate, FrameRateSource};
    #[test]
    fn the_next_refresh_before_an_observed_future_presentation_is_at_most_one_period_away() {
        let (now, period) = (1_000_000_000, 11_111_111);
        let clock = FrameClock::default();
        clock.observe_target(now + 4 * period + 300_000, now + 3 * period, period);
        for time in [now, now + 300_000, now + 300_001, now + 4 * period + 299_999] {
            let next = clock.next_presentation(time).unwrap();
            assert!(time < next && next <= time + period && (now + 4 * period + 300_000 - next) % period == 0, "{time}: {next}");
        }
        assert_eq!(clock.grid().unwrap().after_lead(now, period / 2), now + period + 300_000);
    }
    #[test]
    fn frame_rate_counts_canvas_presents_not_display_targets() {
        let clock = FrameClock::default();
        let (second, period) = (1_000_000_000, 8_333_333);
        clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::SharedDemandRefresh, InkPresentation::FrontBuffer));
        for input in 1..=240 {
            let now = second + input * second / 240;
            if input % 60 == 0 { clock.observe_target(now + 2 * period, now + period, period); }
            clock.submitted(now);
        }
        assert_eq!(clock.frame_rate(2 * second), Some(FrameRate { fps: 240., source: FrameRateSource::Submitted }));
        clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::Fifo, InkPresentation::Retained));
        for vblank in 1..=120 {
            let now = 2 * second + vblank * period;
            clock.observe_target(now + 2 * period, now + period, period);
            clock.submitted(now);
        }
        assert_eq!(clock.frame_rate(3 * second), Some(FrameRate { fps: 120., source: FrameRateSource::Submitted }));
    }
    #[test]
    fn frames_shown_without_a_display_time_count_as_presented_and_leave_pacing_and_glass_alone() {
        let (mixed, timed) = (FrameClock::default(), FrameClock::default());
        let period = 8_333_333;
        let shown = |index: u64| index * 603 / 814 == (index + 1) * 603 / 814;
        for clock in [&mixed, &timed] {
            clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::Fifo, InkPresentation::Retained));
            clock.observe(period, period);
        }
        for index in 0..814 {
            let vblank = (index + 2) * period;
            for clock in [&mixed, &timed] {
                let lead = clock.lead(period, true);
                let frame = FrameFeedback::new(FrameAim { id: index + 1, target_ns: vblank, period_ns: period, paced: Some(PaceTarget { presentation_ns: vblank, period_ns: period, start_ns: vblank - lead, stroke: true }) });
                clock.frame_ready(&frame, vblank - lead + 2_000_000);
                let displayed = vblank + period;
                if shown(index) { clock.reported(displayed, displayed + 1_000_000, period, &frame) }
                else if std::ptr::eq(clock, &mixed) { clock.reported(0, displayed + 1_000_000, period, &frame) }
            }
        }
        assert_eq!((0..814).filter(|&index| !shown(index)).count(), 603);
        let end = 816 * period + 2_000_000;
        assert_eq!(mixed.frame_rate(end).map(|rate| (rate.fps.round(), rate.source)), Some((120., FrameRateSource::Presented)));
        assert_eq!((mixed.lead(period, true), mixed.presentation(end)), (timed.lead(period, true), timed.presentation(end)));
    }
    #[test]
    fn a_learned_stroke_lead_lasts_through_idle_and_other_refresh_periods() {
        let clock = FrameClock::default();
        let period = 16_666_667;
        clock.observe(period, period);
        assert_eq!(clock.lead(period, true), period * 3 / 4);
        for frame in 2..40 {
            let vblank = frame * period;
            let lead = clock.lead(period, true);
            let frame = FrameFeedback::new(FrameAim { id: frame, target_ns: vblank, period_ns: period, paced: Some(PaceTarget { presentation_ns: vblank, period_ns: period, start_ns: vblank - lead, stroke: true }) });
            clock.frame_ready(&frame, vblank - lead + 2_000_000);
            clock.presented(vblank, period, &frame);
        }
        let learned = clock.lead(period, true);
        assert!(learned < period / 4, "learned {learned}");
        clock.presented(100 * period, 8_333_333, &FrameFeedback::default());
        assert_eq!(clock.lead(8_333_333, true), 8_333_333 * 3 / 4);
        clock.presented(600 * period, period, &FrameFeedback::default());
        assert_eq!(clock.lead(period, true), learned);
    }
    #[test]
    fn the_display_refresh_is_the_compositor_period_once_it_is_known() {
        let clock = FrameClock::default();
        assert_eq!((clock.refresh(), clock.period()), (None, crate::clock::FRAME_NS));
        clock.observe(100_000_000, 11_111_111);
        assert_eq!((clock.refresh(), clock.period()), (Some(11_111_111), 11_111_111));
        clock.observe(200_000_000, 0);
        assert_eq!(clock.refresh(), None, "an output with no fixed refresh reports none");
    }
    fn ready(clock: &FrameClock, period: u64, stroke: bool, work: u64) {
        let start_ns = 1_000_000_000;
        let frame = FrameFeedback::new(FrameAim { id: 1, target_ns: start_ns + period, period_ns: period, paced: Some(PaceTarget { presentation_ns: start_ns + period, period_ns: period, start_ns, stroke }) });
        clock.frame_ready(&frame, start_ns + work);
        clock.frame_handed(&frame, true);
    }
    #[test]
    fn display_phase_survives_idle_and_period_changes() {
        let clock = FrameClock::default();
        assert_eq!(paced_target(&clock, 1_000_000_000, 0), None);
        assert_eq!(clock.period(), crate::clock::FRAME_NS);
        for period in [8_333_333, 16_666_667, 6_944_444] {
            let phase = 10_000_000_000;
            clock.period_ns.store(period, Ordering::Relaxed);
            clock.phase_ns.store(phase, Ordering::Release);
            let lead = clock.lead(period, false);
            for start in [phase, phase + period / 2 + 1, phase + period * 1234 + 1] {
                let target = paced_target(&clock, start, lead).unwrap();
                assert!(target + period / 16 >= start + lead && target + period / 16 < start + lead + period, "{period}: {start} aims at {target}");
                assert_eq!((target - phase) % period, 0);
                assert_eq!(paced_target(&clock, target - lead + 123 * period, lead), Some(target + 123 * period));
            }
        }
    }
    #[test]
    fn an_update_that_arrives_while_a_frame_is_sent_stays_for_the_next_frame() {
        let clock = FrameClock::default();
        let period = 8_333_333;
        clock.set_present_timing(PresentTiming::VsyncOnArrival);
        clock.tick(period, period, period);
        assert_eq!(clock.input_frame(true), Some(true));
        clock.tick(2 * period, 2 * period, period);
        clock.frame_submitted();
        assert_eq!(clock.input_frame(true), Some(true), "the update that arrived during the send is not spent by it");
        clock.frame_submitted();
        assert_eq!(clock.input_frame(true), Some(false));
        assert!(clock.awaiting_update());
        clock.tick(3 * period, 3 * period, period);
        assert!(!clock.awaiting_update());
    }
    #[test]
    fn an_older_frames_late_callback_keeps_the_newer_frames_readiness() {
        let clock = FrameClock::default();
        let period = 16_666_667;
        let frame = |id| FrameFeedback::new(FrameAim { id, target_ns: 50_000_000, period_ns: period, paced: None });
        let (older, newer) = (frame(1), frame(2));
        clock.frame_handed(&newer, true);
        clock.frame_ready(&newer, 9_000_000);
        clock.frame_handed(&older, true);
        clock.frame_ready(&older, 12_000_000);
        assert_eq!(clock.ready_for(2), Some(9_000_000));
        assert_eq!(clock.ready_for(1), None);
    }
    #[test]
    fn dedicated_owner_tightens_steady_stroke_lead_until_work_exceeds_three_eighths_period() {
        let clock = FrameClock::default();
        let period = 8_000_000;
        let phase = 10_000_000_000;
        clock.observe(phase, period);
        assert_eq!((clock.lead(period, true), clock.lead(period, false)), (period * 3 / 4, period * 3 / 4));
        ready(&clock, period, false, 2_000_000);
        assert_eq!(clock.lead(period, false), period * 3 / 4);
        clock.set_dedicated_owner(true);
        assert_eq!((clock.lead(period, true), clock.lead(period, false)), (period * 11 / 16, period * 11 / 16));
        ready(&clock, period, false, 4_000_000);
        ready(&clock, period, false, 4_000_000);
        clock.begin_run();
        assert_eq!((clock.lead(period, true), clock.lead(period, false)), (period * 11 / 16, period * 3 / 4));
    }
    #[test]
    fn immediate_clock_presents_now_and_restores_vsync_when_cleared() {
        let clock = FrameClock::default();
        assert!(!clock.immediate());
        clock.set_present_timing(PresentTiming::Immediate);
        assert!(clock.immediate());
        assert_eq!(clock.presentation(50_000_000), 50_000_000);

        let period = 8_000_000;
        let phase = 100_000_000;
        clock.observe(phase, period);
        assert_eq!(clock.presentation(phase + 2_000_000), phase + 2_000_000);

        clock.set_present_timing(PresentTiming::Vsync);
        assert!(!clock.immediate());
        assert_eq!(clock.presentation(phase + 2_000_000), phase + period);
    }
    #[test]
    fn a_compositor_deadline_moves_frame_starts_a_whole_refresh_before_it_until_the_gpu_reports_work() {
        let clock = FrameClock::default();
        let period = 11_111_111;
        let present = 1_000_000_000;
        clock.observe_target(present, present - 13_100_000, period);
        assert_eq!(clock.lead(period, false), period * 3 / 4, "a compositor deadline applies from the next run");
        clock.begin_run();
        assert_eq!(clock.lead(period, false), 13_100_000 + period);
        ready(&clock, period, false, 4_000_000);
        clock.observe_target(present, present - 2_000_000, period);
        assert_eq!(clock.lead(period, false), 13_100_000 + period, "a run keeps its deadline and work");
        clock.observe_target(present, present - 13_100_000, period);
        clock.begin_run();
        assert_eq!(clock.lead(period, false), 13_100_000 + 4_000_000 + period / 32);
        ready(&clock, period, false, 1_000_000);
        ready(&clock, period, true, 30_000_000);
        clock.begin_run();
        assert_eq!((clock.lead(period, false), clock.lead(period, true)), (13_100_000 + period / 4, 13_100_000 + period));
        let refused = FrameFeedback { target_ns: present, paced: Some(PaceTarget { presentation_ns: present, period_ns: period, start_ns: present - period, stroke: false }), ..FrameFeedback::default() };
        clock.frame_handed(&refused, false);
        clock.frame_ready(&refused, present - period + 40_000_000);
        clock.begin_run();
        assert_eq!(clock.lead(period, false), 13_100_000 + period / 4, "a frame the compositor refused teaches nothing");
        assert_eq!(clock.ready_for(present), None);
        assert_eq!(paced_target(&clock, present - clock.lead(period, false), clock.lead(period, false)), Some(present));
        assert_eq!(clock.next_presentation(present - 1), Some(present));
    }
    #[test]
    fn every_frame_shows_at_the_refresh_it_aims_for_and_no_refresh_goes_empty() {
        let displays = [
            (16_666_667, 16_665_583, 16_666_667, 13_000_000, [5_600_000, 6_400_000, 9_500_000, 6_000_000, 7_100_000]),
            (8_333_333, 8_333_416, 4_000_000, 5_500_000, [3_800_000, 5_000_000, 5_700_000, 4_400_000, 4_900_000]),
            (8_333_333, 8_333_333, 0, 6_500_000, [10_500_000, 12_000_000, 15_500_000, 11_000_000, 14_000_000]),
        ];
        for (refresh, link_period, latch, cutoff, work) in displays {
            for stroke in [false, true] {
                let clock = FrameClock::default();
                ready(&clock, link_period, stroke, 1_900_000);
                let mut in_flight: VecDeque<(FrameFeedback, u64)> = VecDeque::new();
                let (mut now, mut last_shown, mut start, mut aimed) = (refresh, 0, 0, FrameAim::default());
                for frame in 0..600 {
                    let vsync = (now / refresh + 2) * refresh;
                    clock.observe_target(vsync, vsync - latch, link_period);
                    let lead = Lead { stroke, ns: clock.lead(clock.period(), stroke) };
                    let planned = if start == 0 || now >= start + 2 * refresh {
                        start = now;
                        clock.begin_run();
                        clock.grid().unwrap().after_lead(now, lead.ns)
                    } else {
                        let planned = next_refresh(&clock, start, aimed, Some(lead));
                        start = planned - lead.ns;
                        planned
                    };

                    while let Some((feedback, shown)) = in_flight.pop_front_if(|(_, shown)| *shown <= start) {
                        clock.reported(shown, shown + 1_000_000, refresh, &feedback);
                    }
                    let (aim, _) = clock.aim(start, Some(Scheduled { start_ns: start, lead, refresh_ns: planned }), stroke);
                    aimed = aim;
                    let feedback = FrameFeedback::new(aim);
                    let ready = start + work[frame % work.len()];
                    clock.frame_ready(&feedback, ready);
                    clock.frame_handed(&feedback, true);
                    let shown = (ready + cutoff).div_ceil(refresh).max(last_shown / refresh + 1) * refresh;
                    if frame >= 60 {
                        let case = format!("frame {frame} at {refresh} ns refresh (stroke {stroke}) started {start}, aimed at {} and was shown at {shown}", aim.target_ns);
                        assert!(shown.abs_diff(aim.target_ns) < refresh / 16, "{case}");
                        assert!(frame == 301 || shown - last_shown == refresh, "{case}");
                        assert!(aim.target_ns - start <= cutoff + work.iter().max().unwrap() + 3 * refresh / 32, "{case}");
                    }
                    last_shown = shown;
                    in_flight.push_back((feedback, shown));
                    now = start + if frame == 300 { 30 * refresh } else { refresh / 2 };
                }
            }
        }
    }
    #[test]
    fn two_estimates_of_one_refresh_keep_the_clock_period_and_the_planned_grid() {
        let clock = FrameClock::default();
        let (link, feedback, phase) = (16_665_583, 16_666_667, 10_000_000_000);
        clock.observe_target(phase, phase - 4_000_000, link);
        let lead = clock.lead(link, false);
        let target = paced_target(&clock, phase - lead, lead).unwrap();
        clock.observe(phase + feedback, feedback);
        assert_eq!(clock.period(), link);
        assert_eq!(paced_target(&clock, target - lead + link, lead), Some(target + link));
        clock.observe(phase + 2 * feedback, 8_333_333);
        assert_eq!(clock.period(), 8_333_333, "a new refresh rate replaces the period");
    }

    #[test]
    fn a_front_buffer_renders_on_arrival_and_predicts_one_refresh_ahead() {
        let clock = FrameClock::default();
        let period = 11_111_111;
        clock.observe(100_000_000, period);
        clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::SharedDemandRefresh, InkPresentation::FrontBuffer));
        assert!(clock.immediate() && clock.input_frame(true) == Some(true));
        assert_eq!(clock.presentation(105_000_000), 105_000_000 + period);
        clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::Fifo, InkPresentation::FrontBuffer));
        assert!(!clock.immediate() && clock.input_frame(true).is_none());
        assert_eq!(clock.presentation(105_000_000), 100_000_000 + period);
        clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::Fifo, InkPresentation::RetainedOnArrival));
        assert!(!clock.immediate() && clock.input_frame(true) == Some(false));
        assert_eq!(clock.presentation(105_000_000), 100_000_000 + period);
    }
    #[test]
    fn frames_aim_at_their_vblank_plus_the_glass_delay_presented_feedback_measured() {
        let clock = FrameClock::default();
        let period = 8_333_333;
        clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::Fifo, InkPresentation::RetainedOnArrival));
        clock.observe(period, period);
        let unmeasured = clock.aim(100 * period + 1_000_000, None, true);
        assert_eq!(unmeasured, (FrameAim { id: 1, target_ns: 101 * period, period_ns: period, paced: None }, 101 * period), "unmeasured frames aim at their vblank");
        for frame in 0..15 {
            let target = (200 + frame) * period;
            let delay = match frame { 3 => 0, 7 => 3 * period, _ => period };
            clock.presented(target + delay, period, &FrameFeedback { target_ns: target, ..FrameFeedback::default() });
        }
        let (aim, presentation) = clock.aim(300 * period + 1_000_000, None, true);
        assert_eq!((aim.target_ns, presentation), (301 * period, 302 * period), "frames aim one measured refresh past their vblank");
        clock.set_present_timing(PresentTiming::Immediate);
        assert_eq!(clock.aim(300 * period + 1_000_000, None, true), (FrameAim::default(), 300 * period + 1_000_000));
    }
    fn fifo_glass_latencies(ink: bool, slow_frame: Option<usize>) -> Vec<u64> {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        enum Step { Sample, Tick, Grid, HandedOff(usize), Presented(u64, u64) }
        let period: u64 = 8_333_333;
        let clock = FrameClock::default();
        clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::Fifo, InkPresentation::RetainedOnArrival));
        let mut steps = BinaryHeap::new();
        for refresh in 0..240 {
            let vblank = refresh * period;
            steps.push(Reverse((vblank + 500_000, Step::Tick)));
            if ink {
                for sample in [vblank + 100_000, vblank + 4_266_667] {
                    steps.extend([Reverse((sample, Step::Sample)), Reverse((sample + 50_000, Step::Sample))]);
                }
            } else {
                steps.push(Reverse((vblank + 2_000_000, Step::Grid)));
            }
        }
        let (mut wanted, mut newest, mut in_flight, mut last_glass) = (false, 0, false, 0);
        let (mut frames, mut latencies) = (Vec::new(), Vec::new());
        while let Some(Reverse((now, step))) = steps.pop() {
            match step {
                Step::Sample | Step::Grid => (wanted, newest) = (true, now.max(newest)),
                Step::Tick => clock.tick(now.div_ceil(period) * period, now.div_ceil(period) * period, period),
                Step::HandedOff(frame) => {
                    in_flight = false;
                    let presentation = clock.presenting(now, ink);
                    let glass = (now.div_ceil(period) * period + period).max(last_glass + period);
                    last_glass = glass;
                    latencies.push(glass - frames[frame]);
                    steps.push(Reverse((glass + 300_000, Step::Presented(glass, presentation))));
                }
                Step::Presented(glass, presentation) => {
                    clock.presented(glass, period, &FrameFeedback { target_ns: glass, presentation, ..FrameFeedback::default() });
                }
            }
            let due = !ink || clock.input_frame(wanted) == Some(true);
            if wanted && due && !in_flight && clock.admits_frame(0, 2, now) {
                clock.frame_submitted();
                (wanted, in_flight) = (false, true);
                let draw = if slow_frame == Some(frames.len()) { 12_000_000 } else { 3_000_000 };
                steps.push(Reverse((now + draw, Step::HandedOff(frames.len()))));
                frames.push(newest);
            }
        }
        latencies
    }
    #[test]
    fn ink_renders_every_update_one_frame_behind_the_glass_and_recovers_from_a_slow_frame() {
        let period = 8_333_333;
        let steady = fifo_glass_latencies(true, None);
        assert!(steady.len() >= 238, "ink keeps the full refresh rate while frames wait two refreshes for the glass: {}", steady.len());
        let fastest = *steady[4..].iter().min().unwrap();
        assert!(steady[4..].iter().all(|&latency| latency < fastest + period), "ink never queues a second frame: {steady:?}");
        let slowed = fifo_glass_latencies(true, Some(60));
        assert!(slowed[70..].iter().all(|&latency| latency < fastest + period), "a slow frame does not leave the queue deeper: {:?}", &slowed[56..80]);
        assert!(slowed.len() >= 236);
    }
    #[test]
    fn navigation_renders_every_refresh_without_waiting_for_presented_feedback() {
        let latencies = fifo_glass_latencies(false, None);
        assert!(latencies.len() >= 238, "one navigation frame per refresh: {}", latencies.len());
        assert!(latencies[4..].windows(2).all(|pair| pair[0] == pair[1]), "every navigation frame keeps the grid phase: {latencies:?}");
    }
    #[test]
    fn ink_frames_whose_presented_callback_never_comes_release_the_gate_within_four_refreshes() {
        let clock = FrameClock::default();
        let period: u64 = 8_333_333;
        clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::Fifo, InkPresentation::RetainedOnArrival));
        clock.observe(period, period);
        let wakes = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&wakes);
        clock.set_wake(Arc::new(move || { counter.fetch_add(1, Ordering::Relaxed); }));
        let start = 10 * period;
        clock.tick(start, start, period);
        assert_eq!(clock.presenting(start, false), 0, "navigation frames never wait for the glass");
        let lost = clock.presenting(start, true);
        assert!(clock.admits_frame(0, 2, start), "one ink frame may wait behind the displayed one");
        clock.presenting(start + period, true);
        assert!(!clock.admits_frame(0, 2, start + 3 * period), "a second waiting ink frame holds the next one");
        assert!(clock.admits_frame(0, 2, start + 4 * period), "a lost callback releases the gate within four refreshes");
        assert_eq!(wakes.load(Ordering::Relaxed), 1, "the release wakes the owner");
        clock.presented(start + 5 * period, period, &FrameFeedback { presentation: lost, ..FrameFeedback::default() });
        clock.presenting(start + 5 * period, true);
        clock.presenting(start + 5 * period, true);
        assert!(!clock.admits_frame(0, 2, start + 5 * period));
        clock.release_presentations();
        assert!(clock.admits_frame(0, 2, start + 5 * period), "teardown releases every waiting frame");
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn single_ink_feedback_wakes_worker_without_spurious_owner_wake() {
        let clock = FrameClock::default();
        let period: u64 = 8_333_333;
        clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::Fifo, InkPresentation::RetainedOnArrival));
        clock.observe(period, period);
        let owner_wakes = Arc::new(AtomicU64::new(0));
        let worker_wakes = Arc::new(AtomicU64::new(0));
        let o = Arc::clone(&owner_wakes);
        let w = Arc::clone(&worker_wakes);
        clock.set_wake(Arc::new(move || { o.fetch_add(1, Ordering::Relaxed); }));
        clock.set_worker_wake(Arc::new(move || { w.fetch_add(1, Ordering::Relaxed); }));

        let start = 10 * period;
        let p1 = clock.presenting(start, true);
        assert!(p1 > 0 && clock.presentation_pending());
        clock.presented(start + period, period, &FrameFeedback { target_ns: start + period, presentation: p1, ..FrameFeedback::default() });
        assert!(!clock.presentation_pending());
        assert_eq!(worker_wakes.load(Ordering::Relaxed), 1, "feedback clearing presentation_pending must wake worker immediately");
        assert_eq!(owner_wakes.load(Ordering::Relaxed), 0, "single static-camera presentation feedback must not spuriously wake owner");

        let p2 = clock.presenting(start + 2 * period, true);
        let p3 = clock.presenting(start + 3 * period, true);
        assert!(!clock.admits_frame(0, 2, start + 3 * period));
        clock.presented(start + 4 * period, period, &FrameFeedback { target_ns: start + 4 * period, presentation: p2, ..FrameFeedback::default() });
        assert_eq!(owner_wakes.load(Ordering::Relaxed), 1, "unblocking owner backpressure must wake owner");
        assert_eq!(worker_wakes.load(Ordering::Relaxed), 1, "worker still has one pending presentation");
        clock.presented(start + 5 * period, period, &FrameFeedback { target_ns: start + 5 * period, presentation: p3, ..FrameFeedback::default() });
        assert_eq!(owner_wakes.load(Ordering::Relaxed), 1, "clearing the remaining non-blocking presentation must not wake owner again");
        assert_eq!(worker_wakes.load(Ordering::Relaxed), 2, "clearing the final pending presentation must wake worker");
    }
}
