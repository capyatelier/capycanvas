pub(crate) const INITIAL_LATCH_LEAD_NS: u64 = 2_000_000;
const MIN_LATCH_LEAD_NS: u64 = 1_500_000;
const LATCH_WAKE_EPSILON_NS: u64 = 200_000;
const LATCH_PACED_SLACK_NS: u64 = 500_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameTarget {
    pub expected_present_ns: u64,
    pub deadline_ns: u64,
    pub period_ns: u64,
}

impl FrameTarget {
    pub fn latch_lead_ns(&self) -> u64 {
        self.expected_present_ns.saturating_sub(self.deadline_ns)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresentedFrame {
    pub seq: u64,
    pub presented_ns: u64,
}

pub trait PresentationClock: Send + Sync + 'static {
    fn refresh(&self) -> Option<u64>;
    fn next_presentation(&self, now_ns: u64) -> Option<u64>;
    fn observe(&self, presented_ns: u64, refresh_ns: u64);
    fn observe_target(&self, target: FrameTarget);
}

#[derive(Default)]
pub struct NullPresentationClock;

impl PresentationClock for NullPresentationClock {
    fn refresh(&self) -> Option<u64> {
        None
    }

    fn next_presentation(&self, _now_ns: u64) -> Option<u64> {
        None
    }

    fn observe(&self, _presented_ns: u64, _refresh_ns: u64) {}

    fn observe_target(&self, _target: FrameTarget) {}
}

pub(crate) fn next_latch_slot(
    clock: &dyn PresentationClock,
    now_ns: u64,
    last_submitted_present_ns: u64,
    lead_ns: u64,
) -> Option<(u64, u64)> {
    let period = clock.refresh()?;
    let mut target = clock.next_presentation(now_ns)?;
    if target <= last_submitted_present_ns.saturating_add(period / 4) {
        target = target.saturating_add(period);
    }
    Some((target, target.saturating_sub(lead_ns)))
}

const RECENT_REFRESH_INTERVALS: usize = 8;

#[derive(Default)]
pub struct RefreshEstimate {
    last_presentation_ns: u64,
    recent: std::collections::VecDeque<u64>,
}

impl RefreshEstimate {
    pub fn observe(&mut self, presentation_ns: u64) -> Option<u64> {
        let interval = presentation_ns.saturating_sub(std::mem::replace(&mut self.last_presentation_ns, presentation_ns));
        if (1_000_000..=100_000_000).contains(&interval) {
            if self.recent.len() == RECENT_REFRESH_INTERVALS {
                self.recent.pop_front();
            }
            self.recent.push_back(interval);
        }
        self.recent.iter().copied().min()
    }
}

#[derive(Default)]
pub struct UiLatchPacer {
    period_ns: u64,
    lead_ns: u64,
    good_streak: u32,
    misses: u8,
    last_target_ns: u64,
    recent_render_ns: u64,
    recent_wake_ns: u64,
    awaited_latch_ns: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LatchSlot {
    Open { present_ns: u64, paced: bool },
    Wait(u64),
}

impl UiLatchPacer {
    pub(crate) fn slot(&mut self, clock: &dyn PresentationClock, now_ns: u64, last_submitted_present_ns: u64) -> Option<LatchSlot> {
        let period_ns = clock.refresh()?;
        let woken = self.awaited_latch_ns.take().filter(|&latch| now_ns.saturating_add(LATCH_WAKE_EPSILON_NS) >= latch);
        if let Some(latch) = woken {
            self.recent_wake_ns = now_ns.saturating_sub(latch).min(period_ns).max(self.recent_wake_ns.saturating_sub(self.recent_wake_ns / 16 + 1));
        }
        let (present_ns, latch_ns) = next_latch_slot(clock, now_ns, last_submitted_present_ns, self.effective_lead(period_ns))?;
        if woken.is_some() || now_ns.saturating_add(LATCH_WAKE_EPSILON_NS) >= latch_ns {
            return Some(LatchSlot::Open { present_ns, paced: now_ns <= latch_ns.saturating_add(LATCH_PACED_SLACK_NS) });
        }
        self.awaited_latch_ns = Some(latch_ns);
        Some(LatchSlot::Wait(latch_ns))
    }

    pub(crate) fn effective_lead(&self, period_ns: u64) -> u64 {
        let half = (period_ns / 2).max(1);
        let max_lead = (period_ns * 3 / 4).max(half);
        let min_lead = MIN_LATCH_LEAD_NS.min(half);
        let base = if self.period_ns == period_ns && self.lead_ns > 0 {
            self.lead_ns
        } else {
            INITIAL_LATCH_LEAD_NS.min(half)
        };
        let work_cushion = self.recent_render_ns.saturating_add(self.recent_wake_ns).saturating_add(1_000_000);
        base.max(work_cushion).clamp(min_lead, max_lead)
    }

    pub(crate) fn observe_render_duration(&mut self, duration_ns: u64) {
        self.recent_render_ns =
            duration_ns.max(self.recent_render_ns.saturating_sub(self.recent_render_ns / 16 + 1));
    }

    pub fn observe_presentation(
        &mut self,
        target_present_ns: u64,
        presented_ns: u64,
        period_ns: u64,
    ) {
        if target_present_ns == 0 || period_ns < 1_000_000 {
            return;
        }
        let half = period_ns / 2;
        let min_lead = MIN_LATCH_LEAD_NS.min(half);
        if self.period_ns != period_ns
            || target_present_ns.saturating_sub(self.last_target_ns) > 2_000_000_000
        {
            self.period_ns = period_ns;
            self.lead_ns = INITIAL_LATCH_LEAD_NS.min(half);
            self.good_streak = 0;
            self.misses = 0;
            self.last_target_ns = 0;
        }
        if target_present_ns <= self.last_target_ns {
            return;
        }
        self.last_target_ns = target_present_ns;
        let late = presented_ns.saturating_sub(target_present_ns);
        let drift = presented_ns.abs_diff(target_present_ns) % period_ns;
        if late > period_ns * 2 || drift.min(period_ns - drift) > period_ns / 8 {
            self.good_streak = 0;
            self.misses = 0;
            return;
        }
        let step = (period_ns / 32).max(200_000);
        let missed = late > half;
        self.misses = (self.misses << 1) | u8::from(missed);
        if self.misses.count_ones() >= 2 {
            self.lead_ns = (self.lead_ns + 2 * step).min(period_ns * 3 / 4);
            self.good_streak = 0;
            self.misses = 0;
        } else if missed {
            self.good_streak = 0;
        } else {
            self.good_streak += 1;
            if self.good_streak >= 48 {
                self.lead_ns = self.lead_ns.saturating_sub(step).max(min_lead);
                self.good_streak = 0;
                self.misses = 0;
            }
        }
    }
}

#[cfg(test)]
pub(crate) struct TestPresentationClock {
    state: std::sync::Mutex<Option<(u64, u64)>>,
}

#[cfg(test)]
impl Default for TestPresentationClock {
    fn default() -> Self {
        Self {
            state: std::sync::Mutex::new(None),
        }
    }
}

#[cfg(test)]
impl PresentationClock for TestPresentationClock {
    fn refresh(&self) -> Option<u64> {
        self.state.lock().unwrap().map(|(_, period)| period)
    }

    fn next_presentation(&self, now_ns: u64) -> Option<u64> {
        let (phase, period) = (*self.state.lock().unwrap())?;
        if period == 0 {
            return None;
        }
        if now_ns < phase {
            return Some(phase);
        }
        let steps = (now_ns - phase) / period + 1;
        Some(phase.saturating_add(steps.saturating_mul(period)))
    }

    fn observe(&self, presented_ns: u64, refresh_ns: u64) {
        if refresh_ns > 0 {
            *self.state.lock().unwrap() = Some((presented_ns, refresh_ns));
        }
    }

    fn observe_target(&self, target: FrameTarget) {
        self.observe(target.expected_present_ns, target.period_ns);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_animation_keeps_presenting_when_every_wake_misses_its_latch() {
        let wakes = [
            ("4 ms after its latch", 4_000_000, 0, 0, 1),
            ("half its wait late", 0, 5, 0, 1),
            ("nine tenths of a period late", 0, 0, 9, 2),
        ];
        for period in [16_666_667, 11_111_111, 8_333_333] {
            for (lateness, late_ns, wait_tenths, period_tenths, periods) in wakes {
                let clock = TestPresentationClock::default();
                clock.observe(1_000_000_000, period);
                let mut pacer = UiLatchPacer::default();
                let (mut now, mut submitted, mut presents) = (1_000_000_001, 0, Vec::new());
                while presents.len() < 40 && now < 3_000_000_000 {
                    match pacer.slot(&clock, now, submitted).unwrap() {
                        LatchSlot::Open { present_ns, .. } => {
                            pacer.observe_render_duration(500_000);
                            presents.push(present_ns);
                            (submitted, now) = (present_ns, now + 500_000);
                        }
                        LatchSlot::Wait(latch_ns) => now = latch_ns + late_ns + (latch_ns - now) * wait_tenths / 10 + period * period_tenths / 10,
                    }
                }
                assert!(presents.len() == 40 && presents.windows(2).skip(5).all(|pair| pair[1] - pair[0] <= periods * period),
                    "an animation whose loop wakes {lateness} at {period} ns presents every {periods} period(s): {presents:?}");
            }
        }
    }

    #[test]
    fn refresh_estimate_ignores_skipped_updates_and_follows_rate_changes() {
        let (fast, slow) = (8_333_333, 16_666_667);
        let mut estimate = RefreshEstimate::default();
        let mut presentation = 1_000_000_000;
        assert_eq!(estimate.observe(presentation), None);
        for frames in [1, 2, 1, 3] {
            presentation += frames * fast;
            assert_eq!(estimate.observe(presentation), Some(fast));
        }
        for _ in 0..RECENT_REFRESH_INTERVALS {
            presentation += slow;
            estimate.observe(presentation);
        }
        assert_eq!(estimate.observe(presentation + slow), Some(slow));
        assert_eq!(estimate.observe(presentation + 5_000_000_000), Some(slow));
    }

    #[test]
    fn latch_lead_widens_on_misses_and_recovers_down_while_active() {
        let period = 16_666_667u64;
        let mut pacer = UiLatchPacer::default();
        let initial = pacer.effective_lead(period);
        assert_eq!(initial, INITIAL_LATCH_LEAD_NS);

        let mut target = 1_000_000_000u64;
        pacer.observe_presentation(target, target + period, period);
        target += period;
        pacer.observe_presentation(target, target + period, period);
        let widened = pacer.effective_lead(period);
        assert!(widened > initial);

        for _ in 0..240 {
            target += period;
            pacer.observe_presentation(target, target, period);
        }
        let recovered = pacer.effective_lead(period);
        assert!(recovered < widened);
        assert_eq!(recovered, MIN_LATCH_LEAD_NS);
    }

    #[test]
    fn next_latch_slot_uses_frame_clock_and_advances_past_submitted_slot() {
        let clock = TestPresentationClock::default();
        assert!(next_latch_slot(&clock, 1_000_000_000, 0, INITIAL_LATCH_LEAD_NS).is_none());
        let period = 8_333_333u64;
        let phase = 1_000_000_000u64;
        clock.observe(phase, period);
        let (slot1, latch1) =
            next_latch_slot(&clock, phase + 1_000_000, 0, INITIAL_LATCH_LEAD_NS).unwrap();
        assert_eq!(slot1, phase + period);
        assert_eq!(latch1, slot1 - INITIAL_LATCH_LEAD_NS);
        let (slot2, _) =
            next_latch_slot(&clock, phase + 1_000_000, slot1, INITIAL_LATCH_LEAD_NS).unwrap();
        assert_eq!(slot2, phase + 2 * period);
    }
}
