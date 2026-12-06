use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplaySample {
    pub headroom: f32,
    pub potential_headroom: f32,
    pub wide: bool,
}

impl Default for DisplaySample {
    fn default() -> Self { Self { headroom: 1., potential_headroom: 1., wide: false } }
}

impl DisplaySample {
    pub(crate) fn new(headroom: f64, potential_headroom: f64, wide: bool) -> Self {
        let ratio = |value: f64| if value.is_finite() { (value as f32).max(1.) } else { 1. };
        Self { headroom: ratio(headroom), potential_headroom: ratio(potential_headroom.max(headroom)), wide }
    }

    pub fn extended_range(&self) -> bool { self.potential_headroom > 1. }

    pub fn peak_headroom(&self) -> f32 { if self.headroom > 1. { self.headroom } else { self.potential_headroom } }
}

#[derive(Default)]
pub struct DisplayColor {
    observed: Mutex<(u64, DisplaySample)>,
}

impl DisplayColor {
    pub fn current(&self) -> (u64, DisplaySample) { *self.observed.lock().unwrap() }

    pub(crate) fn observe(&self, sample: DisplaySample) {
        let mut observed = self.observed.lock().unwrap();
        if observed.1 != sample {
            *observed = (observed.0 + 1, sample);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i_16_edr_headroom_reports_extended_range_once_the_display_can_exceed_sdr_white() {
        let sdr = DisplaySample::new(1., 1., false);
        assert!(!sdr.extended_range());
        assert_eq!(sdr.peak_headroom(), 1.);
        let idle_xdr = DisplaySample::new(1., 16., true);
        assert!(idle_xdr.extended_range());
        assert_eq!(idle_xdr.peak_headroom(), 16., "before EDR content shows, the potential headroom stands in");
        assert_eq!(DisplaySample::new(2.5, 16., true).peak_headroom(), 2.5, "the current headroom wins once the screen reports it");
        assert_eq!(DisplaySample::new(f64::NAN, 0.5, false), DisplaySample::default());
        let display = DisplayColor::default();
        display.observe(sdr);
        assert_eq!(display.current().0, 0, "an unchanged screen keeps its revision");
        display.observe(idle_xdr);
        display.observe(idle_xdr);
        assert_eq!(display.current(), (1, idle_xdr));
    }
}
