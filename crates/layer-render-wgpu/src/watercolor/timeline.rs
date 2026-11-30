use super::Rate;

const MAX_STEPS_PER_FRAME: u64 = 2;
const SECOND_NS: u64 = 1_000_000_000;
const PAPER_UNITS_PER_SECOND: u64 = 360;
const GROWTH_UNITS: u64 = PAPER_UNITS_PER_SECOND / 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tick {
    pub serial: u64,
    pub rate: Rate,
    pub grow: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Timeline {
    rate: Rate,
    serial: u64,
    paper: u64,
    growth: u64,
    anchor: Option<(u64, u64)>,
}

impl Default for Timeline {
    fn default() -> Self { Self { rate: Rate::Sixty, serial: 0, paper: 0, growth: 0, anchor: None } }
}

impl Timeline {
    pub(crate) fn rate(&self) -> Rate { self.rate }
    pub(crate) fn running(&self) -> bool { self.anchor.is_some() }
    pub(crate) fn paper(&self) -> u64 { self.paper }
    #[cfg(test)]
    pub(crate) fn age(&mut self, units: u64) { self.paper += units; }
    pub(crate) fn set_display_rate(&mut self, hertz: f32) {
        if !self.running() { self.rate = Rate::for_display(hertz); }
    }
    pub(crate) fn start(&mut self, contact_ns: u64) { self.anchor.get_or_insert((contact_ns, 0)); }
    pub(crate) fn switch_rate(&mut self, rate: Rate) {
        if rate == self.rate { return; }
        self.anchor = self.seal().map(|seal| (seal, 0));
        self.rate = rate;
    }
    pub(crate) fn stop(&mut self) { self.anchor = None; }
    fn boundary(&self, ahead: u64) -> Option<u64> {
        self.anchor.map(|(base, count)| base + ((count + ahead) * SECOND_NS).div_ceil(u64::from(self.rate.per_second())))
    }
    pub(crate) fn seal(&self) -> Option<u64> { self.boundary(0) }
    #[cfg(test)]
    pub(crate) fn next_due(&self) -> Option<u64> { self.boundary(1) }
    pub(crate) fn tick(&self) -> Tick { Tick { serial: self.serial, rate: self.rate, grow: self.paper >= self.growth } }
    pub(crate) fn due(&mut self, present_ns: u64) -> u64 {
        let Some((base, count)) = self.anchor else { return 0 };
        let interval_steps = (present_ns.saturating_sub(base) * u64::from(self.rate.per_second()) / SECOND_NS).saturating_sub(count);
        let dropped = interval_steps.saturating_sub(MAX_STEPS_PER_FRAME);
        self.anchor = Some((base, count + dropped));
        interval_steps - dropped
    }
    pub(crate) fn advance(&mut self) {
        if let Some((_, count)) = self.anchor.as_mut() { *count += 1; }
        if self.paper >= self.growth { self.growth += GROWTH_UNITS; }
        self.paper += PAPER_UNITS_PER_SECOND / u64::from(self.rate.per_second());
        self.serial += 1;
    }
}
