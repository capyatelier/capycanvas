use crate::pacing::{StrokeFrame, StrokePacer};
use crate::platform::InkPresentation;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
};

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
    stroke_pacer: Mutex<StrokePacer>,
    stroke_lead: AtomicU64,
    draw_work_ns: AtomicU64,
    dedicated_owner: AtomicBool,
    timing: AtomicU8,
    latch_lead_ns: AtomicU64,
}
impl FrameClock {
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
    pub fn renders_on_arrival(&self) -> bool {
        matches!(self.present_timing(), PresentTiming::OnArrival | PresentTiming::VsyncOnArrival)
    }
    pub fn frame_rate(&self, now_ns: u64) -> Option<layer_render::FrameRate> {
        layer_render::FrameRate::measure(&self.presented_frames, &self.submitted_frames, now_ns)
    }
    pub fn submitted(&self, now_ns: u64) {
        self.submitted_frames.observe(now_ns);
    }
    pub fn observe_draw_work(&self, elapsed_ns: u64) {
        let previous = self.draw_work_ns.load(Ordering::Relaxed);
        self.draw_work_ns.store(elapsed_ns.max(previous.saturating_sub(previous / 16 + 1)), Ordering::Relaxed);
    }
    pub fn observe_target(&self, expected_present_ns: u64, deadline_ns: u64, period_ns: u64) {
        self.observe(expected_present_ns, period_ns);
        self.latch_lead_ns.store(expected_present_ns.saturating_sub(deadline_ns), Ordering::Relaxed);
    }
    fn default_lead(&self, period: u64) -> u64 {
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
        if latch > 0 {
            return latch + self.draw_work_ns.load(Ordering::Relaxed).max(period / 4);
        }
        if self.dedicated_owner.load(Ordering::Relaxed)
            && self.draw_work_ns.load(Ordering::Relaxed) <= period * 3 / 8
        {
            period * 11 / 16
        } else {
            period * 3 / 4
        }
    }
    fn initial_stroke_lead(&self, period: u64) -> u64 {
        let fallback = self.default_lead(period);
        if self.dedicated_owner.load(Ordering::Relaxed) && fallback == period * 3 / 4 {
            period * 11 / 16
        } else {
            fallback
        }
    }
    pub fn presented(&self, time: u64, refresh: u64, stroke: Option<&StrokeFrame>) {
        self.presented_frames.observe(time);
        self.inferred_presentation(time, refresh, stroke);
    }
    pub fn inferred_presentation(&self, time: u64, refresh: u64, stroke: Option<&StrokeFrame>) {
        self.observe(time, refresh);
        let mut pacer = self.stroke_pacer.lock().unwrap();
        pacer.presented(time, refresh, stroke.map(|stroke| (stroke.target, stroke.ready_ns.load(Ordering::Acquire))));
        let lead = pacer.lead(refresh).map_or(0, |lead| refresh << 32 | lead);
        self.stroke_lead.store(lead, Ordering::Release);
    }
    pub fn discarded(&self, stroke: &StrokeFrame) {
        self.stroke_pacer.lock().unwrap().discarded(stroke.target, stroke.ready_ns.load(Ordering::Acquire));
    }
    pub fn observe(&self, time: u64, period: u64) {
        let previous = self.phase_ns.load(Ordering::Relaxed);
        let old_period = self.period_ns.load(Ordering::Relaxed);
        let drift = if period > 0 {
            let delta = (time % period).abs_diff(previous % period);
            delta.min(period - delta)
        } else { 0 };
        if old_period != period || time.saturating_sub(previous) >= 1_000_000_000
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
    pub fn deadline(&self, now: u64) -> Option<u64> {
        self.deadline_for(now, false)
    }
    pub fn stroke_lead(&self, period: u64) -> u64 {
        let learned = self.stroke_lead.load(Ordering::Acquire);
        if learned >> 32 == period {
            learned & u64::from(u32::MAX)
        } else {
            self.initial_stroke_lead(period)
        }
    }
    pub fn deadline_for(&self, now: u64, stroke: bool) -> Option<u64> {
        let phase = self.phase_ns.load(Ordering::Acquire);
        if phase == 0 {
            return None;
        }
        let period = self.period();
        let lead = if stroke { self.stroke_lead(period) } else { self.default_lead(period) };
        let base = phase.saturating_sub(lead);
        Some(if base > now {
            base
        } else {
            base + ((now - base) / period + 1) * period
        })
    }
    pub fn navigation_start(&self, input: u64, now: u64) -> u64 {
        let period = self.period();
        let earliest = input + period / 4;
        let earliest = if earliest <= now {
            earliest + ((now - earliest) / period + 1) * period
        } else { earliest };
        let present = self.presentation(earliest);
        if present - earliest < period * 3 / 8 {
            present + period / 8
        } else {
            earliest
        }
    }
    pub fn navigation_aligned(&self, deadline: u64, interval: u64) -> bool {
        interval == self.period()
            && self.presentation(deadline) - deadline >= interval * 3 / 8
    }
    pub fn aligned(&self, deadline: u64, interval: u64) -> bool {
        self.aligned_for(deadline, interval, false)
    }
    pub fn aligned_for(&self, deadline: u64, interval: u64, stroke: bool) -> bool {
        let phase = self.phase_ns.load(Ordering::Acquire);
        let period = self.period();
        if interval != period {
            return false;
        }
        if phase == 0 {
            return true;
        }
        let lead = if stroke { self.stroke_lead(period) } else { self.default_lead(period) };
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
    pub fn presentation(&self, now: u64) -> u64 {
        match self.present_timing() {
            PresentTiming::Immediate => now,
            PresentTiming::OnArrival => now + self.period(),
            PresentTiming::Vsync | PresentTiming::VsyncOnArrival => self.next_presentation(now).unwrap_or_else(|| now + self.period()),
        }
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;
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
    fn a_learned_stroke_lead_lasts_through_idle_and_other_refresh_periods() {
        let clock = FrameClock::default();
        let period = 16_666_667;
        clock.observe(period, period);
        assert_eq!(clock.stroke_lead(period), period * 3 / 4);
        for frame in 2..40 {
            let vblank = frame * period;
            let lead = clock.stroke_lead(period);
            let stroke = StrokeFrame::new(crate::pacing::StrokeTarget { presentation_ns: vblank, period_ns: period, start_ns: vblank - lead });
            stroke.ready_ns.store(vblank - lead + 2_000_000, Ordering::Release);
            clock.presented(vblank, period, Some(&stroke));
        }
        let learned = clock.stroke_lead(period);
        assert!(learned < period / 4, "learned {learned}");
        clock.presented(100 * period, 8_333_333, None);
        assert_eq!(clock.stroke_lead(8_333_333), 8_333_333 * 3 / 4);
        clock.presented(600 * period, period, None);
        assert_eq!(clock.stroke_lead(period), learned);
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
    fn presentation_phase_shift_realigns_navigation_but_small_jitter_does_not() {
        let clock = FrameClock::default();
        let period = 8_000_000;
        let present = 100_000_000;
        clock.observe(present, period);
        let deadline = present - 4_000_000;
        assert!(clock.navigation_aligned(deadline, period));
        clock.observe(present + period + 100_000, period);
        assert_eq!(clock.phase_ns.load(Ordering::Relaxed), present);
        clock.observe(present + 2 * period - 2_000_000, period);
        assert!(!clock.navigation_aligned(deadline + 2 * period, period));
        let corrected = clock.navigation_start(present + 2 * period, present + 2 * period);
        assert!(clock.navigation_aligned(corrected, period));
        clock.observe(present + 3 * period, period * 2);
        assert!(!clock.navigation_aligned(corrected, period));
    }
    #[test]
    fn navigation_burst_coalesces_input_and_avoids_the_compositor_cutoff() {
        let clock = FrameClock::default();
        let period = 8_000_000;
        clock.period_ns.store(period, Ordering::Relaxed);
        clock.phase_ns.store(100_000_000, Ordering::Release);
        for now in (100_000_000..108_000_000).step_by(10_000) {
            let start = clock.navigation_start(now, now);
            assert!(start >= now + period / 4);
            assert!(start < now + period);
            assert!(clock.presentation(start) - start >= period * 3 / 8);
            let resumed = clock.navigation_start(now, now + period * 5);
            assert_eq!(resumed, start + period * 5);
            assert!(resumed > now + period * 5);
            clock.phase_ns.store(100_000_000 + period * 5, Ordering::Release);
            let resumed = clock.navigation_start(now, now + period * 5);
            assert_eq!(resumed, start + period * 5);
            assert!(clock.navigation_aligned(resumed, period));
            clock.phase_ns.store(100_000_000, Ordering::Release);
        }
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
        assert_eq!(clock.stroke_lead(period), period * 3 / 4);
        clock.observe_draw_work(2_000_000);
        let gtk_deadline = clock.deadline(phase).unwrap();
        assert_eq!((gtk_deadline + period * 3 / 4 - phase) % period, 0);

        clock.set_dedicated_owner(true);
        assert_eq!(clock.stroke_lead(period), period * 11 / 16);
        let medium = clock.deadline(phase).unwrap();
        assert_eq!((medium + period * 11 / 16 - phase) % period, 0);
        assert!(clock.aligned(medium, period));

        clock.observe_draw_work(4_000_000);
        let heavy = clock.deadline(phase).unwrap();
        assert_eq!((heavy + period * 3 / 4 - phase) % period, 0);
        assert!(clock.aligned(heavy, period));
        let light = clock.deadline_for(phase, true).unwrap();
        assert_eq!((light + period * 11 / 16 - phase) % period, 0);
        assert!(clock.aligned_for(light, period, true));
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
        clock.observe_draw_work(4_000_000);
        let start = clock.deadline(present - period).unwrap();
        assert_eq!((present - start) % period, (13_100_000 + 4_000_000) % period);
        assert!(clock.aligned(start, period));
        assert_eq!(clock.next_presentation(present - 1), Some(present));
    }
    #[test]
    fn a_front_buffer_renders_on_arrival_and_predicts_one_refresh_ahead() {
        let clock = FrameClock::default();
        let period = 11_111_111;
        clock.observe(100_000_000, period);
        clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::SharedDemandRefresh, InkPresentation::FrontBuffer));
        assert!(clock.immediate() && clock.renders_on_arrival());
        assert_eq!(clock.presentation(105_000_000), 105_000_000 + period);
        clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::Fifo, InkPresentation::FrontBuffer));
        assert!(!clock.immediate() && !clock.renders_on_arrival());
        assert_eq!(clock.presentation(105_000_000), 100_000_000 + period);
        clock.set_present_timing(PresentTiming::for_surface(wgpu::PresentMode::Fifo, InkPresentation::RetainedOnArrival));
        assert!(!clock.immediate() && clock.renders_on_arrival());
        assert_eq!(clock.presentation(105_000_000), 100_000_000 + period);
    }
}
