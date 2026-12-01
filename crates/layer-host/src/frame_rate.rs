use layer_render::{FrameRate, FrameRateSource, PresentationRate};
use std::time::Instant;

pub struct CanvasFrameRate {
    epoch: Instant,
    submitted: PresentationRate,
    presented: PresentationRate,
}
impl Default for CanvasFrameRate {
    fn default() -> Self {
        Self { epoch: Instant::now(), submitted: PresentationRate::default(), presented: PresentationRate::default() }
    }
}
impl CanvasFrameRate {
    fn now(&self) -> u64 {
        self.epoch.elapsed().as_nanos().min(u128::from(u64::MAX - 1)) as u64 + 1
    }
    pub fn submitted(&self) { self.submitted.observe(self.now()); }
    pub fn presented(&self, presented_ns: u64, observed_ns: u64) { self.presented_at(self.now(), presented_ns, observed_ns); }
    fn presented_at(&self, now: u64, presented_ns: u64, observed_ns: u64) {
        if observed_ns < presented_ns { return; }
        let age = if presented_ns == 0 { 0 } else { observed_ns - presented_ns };
        if let Some(time) = now.checked_sub(age) { self.presented.observe(time); }
    }
    pub fn sample(&self) -> Option<FrameRate> { self.sample_at(self.now()) }
    fn sample_at(&self, now: u64) -> Option<FrameRate> {
        self.presented.fps(now).map(|fps| FrameRate { fps, source: FrameRateSource::Presented })
            .or_else(|| self.submitted.fps(now).map(|fps| FrameRate { fps, source: FrameRateSource::Submitted }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_feedback_precedes_submissions_even_after_it_expires() {
        let rate = CanvasFrameRate::default();
        assert_eq!(rate.sample_at(1_000_000_000), None);
        rate.submitted.observe(2_500_000_000);
        assert_eq!(rate.sample_at(3_000_000_000), Some(FrameRate { fps: 1., source: FrameRateSource::Submitted }));
        rate.presented.observe(1_000_000_000);
        assert_eq!(rate.sample_at(3_000_000_000), Some(FrameRate { fps: 0., source: FrameRateSource::Presented }));
    }

    #[test]
    fn invalid_feedback_and_retired_observers_do_not_leak_into_new_surfaces() {
        let previous = std::sync::Arc::new(CanvasFrameRate::default());
        let current = CanvasFrameRate::default();
        current.presented(2, 1);
        previous.submitted();
        previous.presented(1, 1);
        assert!(previous.sample().is_some());
        assert_eq!(current.sample(), None);
    }

    #[test]
    fn frames_shown_without_a_display_time_count_when_reported() {
        let rate = CanvasFrameRate::default();
        let second = 1_000_000_000;
        rate.presented_at(second, 900, 1_000);
        for frame in 0..90 { rate.presented_at(second + frame * 10_000_000, 0, 5); }
        assert_eq!(rate.sample_at(second + 900_000_000), Some(FrameRate { fps: 91., source: FrameRateSource::Presented }));
    }
}
