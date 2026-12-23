pub(crate) const MAX_STEPS_PER_FRAME: u64 = 2;
const REFERENCE_RATE: u64 = 60;
const SECOND_NS: u64 = 1_000_000_000;
const PAPER_UNITS_PER_SECOND: u64 = 360;
const STEP_UNITS: u64 = PAPER_UNITS_PER_SECOND / REFERENCE_RATE;
const GROWTH_UNITS: u64 = PAPER_UNITS_PER_SECOND / 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tick {
    pub grow: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct Timeline {
    paper: u64,
    growth: u64,
    anchor: Option<(u64, u64)>,
    pace: u32,
    last_tick_ns: Option<u64>,
}

impl Timeline {
    pub(crate) fn paper(&self) -> u64 { self.paper }
    #[cfg(test)]
    pub(crate) fn age(&mut self, units: u64) { self.paper += units; }
    pub(crate) fn start(&mut self, contact_ns: u64) {
        if self.anchor.is_none() {
            self.anchor = Some((contact_ns, 0));
            self.last_tick_ns = None;
        }
    }
    pub(crate) fn stop(&mut self) {
        self.anchor = None;
        self.last_tick_ns = None;
    }
    #[cfg(test)]
    fn boundary(&self, ahead: u64) -> Option<u64> {
        self.anchor.map(|(base, count)| base + ((count + ahead) * SECOND_NS).div_ceil(REFERENCE_RATE))
    }
    #[cfg(test)]
    pub(crate) fn seal(&self) -> Option<u64> { self.boundary(0) }
    #[cfg(test)]
    pub(crate) fn next_due(&self) -> Option<u64> { self.boundary(1) }
    pub(crate) fn tick(&self, offset: u64) -> Tick {
        let until_growth = self.growth.saturating_sub(self.paper);
        Tick { grow: (until_growth + offset % GROWTH_UNITS).is_multiple_of(GROWTH_UNITS) }
    }
    #[cfg(test)]
    pub(crate) fn due(&mut self, present_ns: u64) -> u64 {
        self.due_paced(present_ns, 0, MAX_STEPS_PER_FRAME, 1, SECOND_NS / REFERENCE_RATE)
    }
    pub(crate) fn due_paced(&mut self, present_ns: u64, strain: u8, max_steps: u64, interval: u64, period_ns: u64) -> u64 {
        let Some((base, count)) = self.anchor else { return 0 };
        let interval = interval.max(1);
        let period_ns = period_ns.max(1);
        let interval_steps = (present_ns.saturating_sub(base) * REFERENCE_RATE / SECOND_NS).saturating_sub(count);
        if interval > 1
            && let Some(last_ns) = self.last_tick_ns
        {
            let last_slot = last_ns.saturating_sub(base) / period_ns;
            let now_slot = present_ns.saturating_sub(base) / period_ns;
            if now_slot.saturating_sub(last_slot) < interval {
                return 0;
            }
        }
        if interval_steps == 0 {
            return 0;
        }
        let run = if interval > 1 {
            1
        } else {
            let capped = interval_steps.min(max_steps);
            if strain == 0 {
                capped
            } else {
                let period = if strain == 1 { 4 } else { 2 };
                let mut kept = 0;
                for _ in 0..capped {
                    self.pace = (self.pace + 1) % period;
                    if self.pace != 0 { kept += 1; }
                }
                kept
            }
        };
        let dropped = interval_steps - run;
        self.anchor = Some((base, count + dropped));
        if run > 0 {
            self.last_tick_ns = Some(present_ns);
        }
        run
    }
    pub(crate) fn advance(&mut self) {
        if let Some((_, count)) = self.anchor.as_mut() { *count += 1; }
        if self.paper >= self.growth { self.growth += GROWTH_UNITS; }
        self.paper += STEP_UNITS;
    }
}

#[cfg(test)]
mod rewind_tests {
    use super::*;

    #[test]
    fn rewinding_one_wash_keeps_each_wash_on_its_own_growth_tick() {
        for phase in 0..4 {
            for delay in 1..=8 {
                let mut clock = Timeline::default();
                for _ in 0..phase { clock.advance(); }
                let mut original = clock;
                for _ in 0..delay { clock.advance(); }
                let offset = clock.paper() - original.paper();
                let mut other = clock;
                for _ in 0..12 {
                    assert_eq!(clock.tick(offset), original.tick(0));
                    assert_eq!(clock.tick(0), other.tick(0));
                    clock.advance();
                    original.advance();
                    other.advance();
                }
            }
        }
    }
}
