use crate::pacing::{same_refresh, FrameAim, FrameFeedback, FramePacer, PacedFrame, PaceTarget, Scheduled};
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
    glass: Mutex<layer_render::GlassLatency>,
    update_ready: AtomicBool,
    update_wanted: AtomicBool,
    presentations: Mutex<VecDeque<(u64, u64)>>,
    next_presentation: AtomicU64,
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}
impl FrameClock {
    pub fn set_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        *self.wake.lock().unwrap() = Some(wake);
    }
    fn wake(&self) {
        let wake = self.wake.lock().unwrap().clone();
        if let Some(wake) = wake {
            wake();
        }
    }
    pub fn set_dedicated_owner(&self, dedicated: bool) {
        self.dedicated_owner.store(dedicated, Ordering::Relaxed);
    }
    pub fn set_present_timing(&self, timing: PresentTiming) {
        self.timing.store(timing as u8, Ordering::Release);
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
        self.update_ready.store(true, Ordering::SeqCst);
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
        if !self.update_ready.load(Ordering::SeqCst) {
            self.update_wanted.store(true, Ordering::SeqCst);
        }
        self.update_ready.load(Ordering::SeqCst)
    }
    pub fn frame_submitted(&self) {
        self.update_ready.store(false, Ordering::SeqCst);
    }
    pub fn presenting(&self, now_ns: u64, ink: bool) -> u64 {
        if !self.holds_until_presented() || !ink {
            return 0;
        }
        let presentation = self.next_presentation.fetch_add(1, Ordering::Relaxed) + 1;
        self.presentations.lock().unwrap().push_back((presentation, now_ns));
        presentation
    }
    pub fn frame_slots(&self, frames_in_flight: usize) -> usize {
        if self.holds_until_presented() { 1 } else { frames_in_flight }
    }
    pub fn admits_frame(&self, in_flight: usize, frames_in_flight: usize, now_ns: u64) -> bool {
        if !self.holds_until_presented() {
            return in_flight < frames_in_flight;
        }
        self.expire_presentations(now_ns);
        in_flight == 0 && self.presentations.lock().unwrap().len() <= QUEUED_INK_FRAMES && self.update_due()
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
        let admitted = {
            let mut presentations = self.presentations.lock().unwrap();
            let before = presentations.len();
            presentations.retain(|presentation| !done(presentation));
            presentations.len() < before && presentations.len() <= QUEUED_INK_FRAMES
        };
        if admitted {
            self.wake();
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
    pub fn frame_ready(&self, frame: &PacedFrame, ready_ns: u64) {
        frame.ready_ns.store(ready_ns, Ordering::Release);
        self.pacer.lock().unwrap().ready(frame.target, ready_ns);
    }
    pub fn observe_target(&self, expected_present_ns: u64, deadline_ns: u64, period_ns: u64) {
        self.observe(expected_present_ns, period_ns);
        self.latch_lead_ns.store(expected_present_ns.saturating_sub(deadline_ns), Ordering::Relaxed);
    }
    fn default_lead(&self, period: u64, stroke: bool) -> u64 {
        #[cfg(any(test, feature = "test-support"))]
        {
            static OVERRIDE: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
            if let Some(lead) = *OVERRIDE.get_or_init(||
                std::env::var("LAYER_PACING_LEAD_NS").ok().map(|v| v.parse().unwrap()))
            {
                assert!(lead > 0 && lead < period);
                return lead;
            }
        }
        let latch = self.latch_lead_ns.load(Ordering::Relaxed);
        let work = self.pacer.lock().unwrap().work(period, stroke);
        if latch > 0 {
            return latch + work.unwrap_or(period);
        }
        if self.dedicated_owner.load(Ordering::Relaxed) && (stroke || work.unwrap_or(0) <= period * 3 / 8) {
            period * 11 / 16
        } else {
            period * 3 / 4
        }
    }
    pub fn presented(&self, time: u64, refresh: u64, frame: &FrameFeedback) {
        self.presented_frames.observe(time);
        self.inferred_presentation(time, refresh, frame);
    }
    pub fn reported(&self, presented_ns: u64, observed_ns: u64, refresh: u64, frame: &FrameFeedback) {
        if presented_ns > 0 {
            self.presented(presented_ns, refresh, frame);
        } else {
            self.presented_frames.observe(observed_ns);
            self.resolved(frame);
        }
    }
    pub fn inferred_presentation(&self, time: u64, refresh: u64, frame: &FrameFeedback) {
        self.observe(time, refresh);
        self.glass.lock().unwrap().presented(time, frame.target_ns);
        {
            let mut pacer = self.pacer.lock().unwrap();
            pacer.presented(time, refresh, frame.paced.as_ref().map(|paced| (paced.target, paced.ready_ns.load(Ordering::Acquire))));
            for (stroke, lead) in [false, true].into_iter().zip(&self.leads) {
                lead.store(pacer.lead(refresh, stroke).map_or(0, |ns| refresh << 32 | ns), Ordering::Release);
            }
        }
        self.resolved(frame);
    }
    pub fn discarded(&self, frame: &FrameFeedback) {
        if let Some(paced) = &frame.paced {
            self.pacer.lock().unwrap().discarded(paced.target, paced.ready_ns.load(Ordering::Acquire));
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
        if !same_refresh(old_period, period) || time.saturating_sub(previous) >= 1_000_000_000
            || drift > period / 16
        {
            self.period_ns.store(period, Ordering::Relaxed);
            self.phase_ns.store(if period > 0 { time } else { 0 }, Ordering::Release);
        }
    }
    pub fn refresh(&self) -> Option<u64> {
        Some(self.period_ns.load(Ordering::Relaxed)).filter(|period| (1_000_000..=1_000_000_000).contains(period))
    }
    pub fn period(&self) -> u64 {
        self.refresh().unwrap_or(crate::clock::FRAME_NS)
    }
    pub fn behind(&self) -> bool {
        self.pacer.lock().unwrap().behind()
    }
    pub fn catch_up(&self, deadline: u64) -> u64 {
        self.pacer.lock().unwrap().catch_up(deadline, self.period())
    }
    pub fn deadline(&self, now: u64) -> Option<u64> {
        let period = self.period();
        self.deadline_for(now, period, self.lead(period, false))
    }
    pub fn lead(&self, period: u64, stroke: bool) -> u64 {
        self.lead_and_learned(period, stroke).0
    }
    pub fn lead_and_learned(&self, period: u64, stroke: bool) -> (u64, bool) {
        let learned = self.leads[usize::from(stroke)].load(Ordering::Acquire);
        if same_refresh(learned >> 32, period) {
            (learned & u64::from(u32::MAX), true)
        } else {
            (self.default_lead(period, stroke), false)
        }
    }
    pub fn deadline_for(&self, now: u64, period: u64, lead: u64) -> Option<u64> {
        let phase = self.phase_ns.load(Ordering::Acquire);
        if phase == 0 {
            return None;
        }
        let base = phase.saturating_sub(lead);
        Some(if base > now {
            base
        } else {
            base + ((now - base) / period + 1) * period
        })
    }
    pub fn aligned(&self, deadline: u64, interval: u64) -> bool {
        self.aligned_for(deadline, interval, self.lead(self.period(), false))
    }
    pub fn aligned_for(&self, deadline: u64, interval: u64, lead: u64) -> bool {
        let phase = self.phase_ns.load(Ordering::Acquire);
        let period = self.period();
        if !same_refresh(interval, period) {
            return false;
        }
        if phase == 0 {
            return true;
        }
        let drift = ((deadline + lead) % period).abs_diff(phase % period);
        drift.min(period - drift) <= period / 16
    }
    pub fn next_presentation(&self, now: u64) -> Option<u64> {
        let phase = self.phase_ns.load(Ordering::Acquire);
        let period = self.refresh()?;
        if phase == 0 {
            return None;
        }
        Some(if phase > now {
            phase
        } else {
            phase + ((now - phase) / period + 1) * period
        })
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
        let reachable = scheduled.map_or_else(|| now + self.lead(self.period(), stroke), |frame| frame.start_ns + frame.lead.ns);
        let target_ns = self.next_presentation(reachable.saturating_sub(self.period() / 16)).unwrap_or_else(|| self.target(now));
        let aim = FrameAim { target_ns, paced: PaceTarget::for_frame(self, target_ns, scheduled) };
        (aim, self.glass.lock().unwrap().presentation(target_ns))
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;
    use crate::pacing::plan_canvas_deadline;
    use layer_render::{FrameRate, FrameRateSource};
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
                let frame = FrameFeedback::new(FrameAim { target_ns: vblank, paced: Some(PaceTarget { presentation_ns: vblank, period_ns: period, start_ns: vblank - lead, stroke: true }) });
                clock.frame_ready(frame.paced.as_ref().unwrap(), vblank - lead + 2_000_000);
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
            let frame = FrameFeedback::new(FrameAim { target_ns: 0, paced: Some(PaceTarget { presentation_ns: vblank, period_ns: period, start_ns: vblank - lead, stroke: true }) });
            clock.frame_ready(frame.paced.as_ref().unwrap(), vblank - lead + 2_000_000);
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
    #[test]
    fn display_phase_survives_idle_and_period_changes() {
        let clock = FrameClock::default();
        assert_eq!(clock.deadline(0), None);
        assert_eq!(clock.period(), crate::clock::FRAME_NS);
        assert!(clock.aligned(123, crate::clock::FRAME_NS));
        for period in [8_333_333, 16_666_667, 6_944_444] {
            let phase = 10_000_000_000;
            clock.period_ns.store(period, Ordering::Relaxed);
            clock.phase_ns.store(phase, Ordering::Release);
            for now in [phase, phase + period / 2, phase + period * 1234 + 1] {
                let next = clock.deadline(now).unwrap();
                assert!(next > now && next - now <= period);
                assert_eq!((next + period * 3 / 4 - phase) % period, 0);
                assert!(clock.aligned(next, period));
                assert!(clock.aligned(next + 123 * period, period));
                assert!(!clock.aligned(next, period * 2));
                assert!(clock.aligned(next + period / 32, period));
                assert!(clock.aligned(next - period / 32, period));
                assert!(!clock.aligned(next + period / 4, period));
                assert!(!clock.aligned(next - period / 4, period));
                clock.phase_ns.store(phase + period / 4, Ordering::Release);
                assert!(!clock.aligned(next, period));
                assert!(clock.aligned(clock.deadline(now).unwrap(), period));
                clock.phase_ns.store(phase, Ordering::Release);
            }
        }
    }
    #[test]
    fn dedicated_owner_tightens_steady_stroke_lead_until_work_exceeds_three_eighths_period() {
        let clock = FrameClock::default();
        let period = 8_000_000;
        let phase = 10_000_000_000;
        clock.observe(phase, period);
        assert_eq!(clock.lead(period, true), period * 3 / 4);
        let work = |stroke, ns| {
            let target = PaceTarget { presentation_ns: phase, period_ns: period, start_ns: phase - period, stroke };
            clock.frame_ready(&PacedFrame::new(target), target.start_ns + ns);
        };
        work(false, 2_000_000);
        let gtk_deadline = clock.deadline(phase).unwrap();
        assert_eq!((gtk_deadline + period * 3 / 4 - phase) % period, 0);

        clock.set_dedicated_owner(true);
        assert_eq!(clock.lead(period, true), period * 11 / 16);
        let medium = clock.deadline(phase).unwrap();
        assert_eq!((medium + period * 11 / 16 - phase) % period, 0);
        assert!(clock.aligned(medium, period));

        work(false, 4_000_000);
        work(false, 4_000_000);
        let heavy = clock.deadline(phase).unwrap();
        assert_eq!((heavy + period * 3 / 4 - phase) % period, 0);
        assert!(clock.aligned(heavy, period));
        let stroke_lead = clock.lead(period, true);
        assert_eq!(stroke_lead, period * 11 / 16);
        let light = clock.deadline_for(phase, period, stroke_lead).unwrap();
        assert_eq!((light + stroke_lead - phase) % period, 0);
        assert!(clock.aligned_for(light, period, stroke_lead));

        clock.observe_target(phase + period, phase + period - 3_000_000, period);
        work(true, 3_000_000);
        assert_eq!(clock.lead(period, true), 6_000_000, "with a deadline the stroke lead is the latch plus measured work");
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
    fn a_compositor_deadline_moves_frame_starts_before_it_by_the_measured_work() {
        let clock = FrameClock::default();
        let period = 11_111_111;
        let present = 1_000_000_000;
        clock.observe_target(present, present - 13_100_000, period);
        clock.frame_ready(&PacedFrame::new(PaceTarget { presentation_ns: present, period_ns: period, start_ns: present - 20_000_000, stroke: false }), present - 16_000_000);
        let start = clock.deadline(present - period).unwrap();
        assert_eq!((present - start) % period, (13_100_000 + 4_000_000) % period);
        assert!(clock.aligned(start, period));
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
                let mut ready_frames: VecDeque<(PacedFrame, u64)> = VecDeque::new();
                let mut in_flight: VecDeque<(FrameFeedback, u64)> = VecDeque::new();
                let until = |time: u64, ready_frames: &mut VecDeque<(PacedFrame, u64)>, in_flight: &mut VecDeque<(FrameFeedback, u64)>| {
                    while let Some((paced, ready)) = ready_frames.pop_front_if(|(_, ready)| *ready <= time) {
                        clock.frame_ready(&paced, ready);
                    }
                    while let Some((feedback, shown)) = in_flight.pop_front_if(|(_, shown)| *shown <= time) {
                        clock.presented(shown, refresh, &feedback);
                    }
                };
                let (mut now, mut last_shown) = (refresh, 0);
                for frame in 0..600 {
                    let vsync = (now / refresh + 2) * refresh;
                    clock.observe_target(vsync, vsync - latch, link_period);
                    until(now, &mut ready_frames, &mut in_flight);
                    let plan = plan_canvas_deadline(&clock, now, !stroke, stroke, 0, |_, _| 0);
                    let (start, lead) = (plan.deadline, plan.lead.unwrap());
                    until(start, &mut ready_frames, &mut in_flight);
                    let (aim, _) = clock.aim(start, Some(Scheduled { start_ns: start, lead }), stroke);
                    let feedback = FrameFeedback::new(aim);
                    let ready = start + work[frame % work.len()];
                    ready_frames.push_back((feedback.paced.clone().unwrap(), ready));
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
        let deadline = clock.deadline(phase).unwrap();
        clock.observe(phase + feedback, feedback);
        assert_eq!(clock.period(), link);
        assert!(clock.aligned(deadline + link, link));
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
        assert_eq!(unmeasured, (FrameAim { target_ns: 101 * period, paced: None }, 101 * period), "unmeasured frames aim at their vblank");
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
}
