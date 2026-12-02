use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The compositor's display phase, not the frequency of GTK scene updates.
/// Presentation feedback corrects startup/monitor phase shifts without input-thread locks.
pub struct FrameClock {
    now_ns: fn() -> u64,
    presentations: layer_render::PresentationRate,
    phase_ns: AtomicU64,
    period_ns: AtomicU64,
    stroke_lead_ns: AtomicU64,
    stroke_feedback_ns: AtomicU64,
    draw_work_ns: AtomicU64,
    dedicated_owner: AtomicBool,
    immediate: AtomicBool,
}
#[cfg(test)]
impl Default for FrameClock {
    fn default() -> Self {
        Self::new(crate::platform::test_now_ns)
    }
}
impl FrameClock {
    pub fn new(now_ns: fn() -> u64) -> Self {
        Self {
            now_ns,
            presentations: Default::default(),
            phase_ns: Default::default(),
            period_ns: Default::default(),
            stroke_lead_ns: Default::default(),
            stroke_feedback_ns: Default::default(),
            draw_work_ns: Default::default(),
            dedicated_owner: Default::default(),
            immediate: Default::default(),
        }
    }
    pub fn set_dedicated_owner(&self, dedicated: bool) {
        self.dedicated_owner.store(dedicated, Ordering::Relaxed);
    }
    pub fn set_immediate(&self, immediate: bool) {
        self.immediate.store(immediate, Ordering::Release);
    }
    pub fn immediate(&self) -> bool {
        self.immediate.load(Ordering::Acquire)
    }
    pub fn presented_fps(&self, now_ns: u64) -> Option<f32> {
        self.presentations.fps(now_ns)
    }
    pub fn stroke_work_fits(&self) -> bool {
        self.draw_work_ns.load(Ordering::Relaxed) <= self.period() / 8
    }
    pub fn observe_draw_work(&self, elapsed_ns: u64) {
        let previous = self.draw_work_ns.load(Ordering::Relaxed);
        self.draw_work_ns.store(elapsed_ns.max(previous.saturating_sub(previous / 16 + 1)), Ordering::Relaxed);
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
        if self.dedicated_owner.load(Ordering::Relaxed)
            && self.draw_work_ns.load(Ordering::Relaxed) <= period * 3 / 8
        {
            period * 11 / 16
        } else {
            period * 3 / 4
        }
    }
    pub fn initial_stroke_lead(&self, period: u64) -> u64 {
        let fallback = self.default_lead(period);
        if self.dedicated_owner.load(Ordering::Relaxed) && fallback == period * 3 / 4 {
            period * 11 / 16
        } else {
            fallback
        }
    }
    pub fn record_stroke_lead(&self, lead: u64, time: u64) {
        self.stroke_lead_ns.store(lead, Ordering::Relaxed);
        self.stroke_feedback_ns.store(time, Ordering::Release);
    }
    pub fn observe(&self, time: u64, period: u64) {
        self.presentations.observe(time);
        let previous = self.phase_ns.load(Ordering::Relaxed);
        let old_period = self.period_ns.load(Ordering::Relaxed);
        if old_period != period {
            self.stroke_lead_ns.store(0, Ordering::Relaxed);
        }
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
        self.stroke_lead_at(period, (self.now_ns)())
    }
    fn stroke_lead_at(&self, period: u64, now: u64) -> u64 {
        let initial = self.initial_stroke_lead(period);
        if now.saturating_sub(self.stroke_feedback_ns.load(Ordering::Acquire)) > 2_000_000_000 {
            return initial;
        }
        match self.stroke_lead_ns.load(Ordering::Relaxed) {
            0 => initial,
            lead => lead.clamp(period / 4, period * 3 / 4),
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
        if self.immediate() {
            now
        } else {
            self.next_presentation(now).unwrap_or_else(|| now + self.period())
        }
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;
    #[test]
    fn first_stroke_after_idle_starts_with_the_conservative_margin() {
        let clock = FrameClock::default();
        clock.stroke_lead_ns.store(4_500_000, Ordering::Relaxed);
        clock.stroke_feedback_ns.store(1_000_000_000, Ordering::Release);
        assert_eq!(clock.stroke_lead_at(8_000_000, 1_500_000_000), 4_500_000);
        assert_eq!(clock.stroke_lead_at(8_000_000, 3_100_000_000), 6_000_000);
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
    fn expensive_frames_keep_the_original_margin_until_work_recovers() {
        let clock = FrameClock::default();
        clock.observe(100_000_000, 8_000_000);
        assert!(clock.stroke_work_fits());
        clock.observe_draw_work(2_000_000);
        assert!(!clock.stroke_work_fits());
        for _ in 0..4 { clock.observe_draw_work(200_000); }
        assert!(!clock.stroke_work_fits());
        for _ in 0..32 { clock.observe_draw_work(200_000); }
        assert!(clock.stroke_work_fits());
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
        assert_eq!(clock.stroke_lead_at(period, phase), period * 3 / 4);
        clock.observe_draw_work(2_000_000);
        assert!(!clock.stroke_work_fits());
        let gtk_deadline = clock.deadline(phase).unwrap();
        assert_eq!((gtk_deadline + period * 3 / 4 - phase) % period, 0);

        clock.set_dedicated_owner(true);
        assert_eq!(clock.stroke_lead_at(period, phase), period * 11 / 16);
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
        clock.set_immediate(true);
        assert!(clock.immediate());
        assert_eq!(clock.presentation(50_000_000), 50_000_000);

        let period = 8_000_000;
        let phase = 100_000_000;
        clock.observe(phase, period);
        assert_eq!(clock.presentation(phase + 2_000_000), phase + 2_000_000);

        clock.set_immediate(false);
        assert!(!clock.immediate());
        assert_eq!(clock.presentation(phase + 2_000_000), phase + period);
    }
}
