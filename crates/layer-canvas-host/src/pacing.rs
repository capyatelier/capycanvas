//! Learn how late canvas frames can start from their measured work and presentation feedback.

use crate::frame_clock::FrameClock;
use std::{
    collections::VecDeque,
    sync::{Arc, atomic::{AtomicU64, AtomicU8, Ordering}},
};

const MAX_CUTOFF_REFRESHES: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lead {
    pub stroke: bool,
    pub ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scheduled {
    pub start_ns: u64,
    pub lead: Lead,
    pub refresh_ns: u64,
}

pub fn next_refresh(clock: &FrameClock, start_ns: u64, aim: FrameAim, lead: Option<Lead>) -> u64 {
    let period = clock.period();
    let lead_ns = lead.map_or(0, |lead| lead.ns);
    let refresh = match lead {
        Some(_) if aim.period_ns != 0 && same_refresh(aim.period_ns, period) => aim.target_ns + aim.period_ns,
        _ => start_ns + period + lead_ns,
    };
    clock.catch_up(refresh - lead_ns) + lead_ns
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaceTarget {
    pub presentation_ns: u64,
    pub period_ns: u64,
    pub start_ns: u64,
    pub stroke: bool,
}

impl PaceTarget {
    pub fn for_frame(clock: &FrameClock, target_ns: u64, period_ns: u64, scheduled: Option<Scheduled>) -> Option<Self> {
        let scheduled = scheduled.filter(|_| !clock.immediate())?;
        Some(Self { presentation_ns: target_ns, period_ns, start_ns: scheduled.start_ns, stroke: scheduled.lead.stroke })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameAim {
    pub id: u64,
    pub target_ns: u64,
    pub period_ns: u64,
    pub paced: Option<PaceTarget>,
}

const READY: u8 = 1;
const HANDED: u8 = 2;
const FAILED: u8 = 4;

#[derive(Debug, Default)]
pub struct FrameReady {
    ready_ns: AtomicU64,
    state: AtomicU8,
}

impl FrameReady {
    pub fn ns(&self) -> u64 {
        self.ready_ns.load(Ordering::Acquire)
    }
    pub(crate) fn ready(&self, ready_ns: u64) -> Option<u64> {
        self.ready_ns.store(ready_ns, Ordering::Release);
        (self.state.fetch_or(READY, Ordering::AcqRel) & (HANDED | FAILED) == HANDED).then_some(ready_ns)
    }
    pub(crate) fn handed(&self, presented: bool) -> Option<u64> {
        let state = self.state.fetch_or(if presented { HANDED } else { FAILED }, Ordering::AcqRel);
        (presented && state & READY != 0).then(|| self.ns())
    }
}

#[derive(Clone, Debug, Default)]
pub struct FrameFeedback {
    pub id: u64,
    pub present_id: u64,
    pub target_ns: u64,
    pub paced: Option<PaceTarget>,
    pub presentation: u64,
    pub ready: Option<Arc<FrameReady>>,
}

impl FrameFeedback {
    pub fn new(aim: FrameAim) -> Self {
        Self { id: aim.id, present_id: 0, target_ns: aim.target_ns, paced: aim.paced, presentation: 0, ready: (aim.period_ns != 0).then(Arc::default) }
    }
    pub fn ready_ns(&self) -> u64 {
        self.ready.as_ref().map_or(0, |ready| ready.ns())
    }
}

const WORK_FRAMES: usize = 128;
const LEARNED_LEADS: usize = 8;

pub fn same_refresh(a: u64, b: u64) -> bool {
    a.abs_diff(b) <= a.max(b) / 64
}

struct PeriodLead {
    period: u64,
    stroke: bool,
    work: VecDeque<u64>,
    made_slack: u64,
    missed_slack: u64,
}

impl PeriodLead {
    fn new(period: u64, stroke: bool) -> Self {
        Self {
            period,
            stroke,
            work: VecDeque::with_capacity(WORK_FRAMES),
            made_slack: u64::MAX,
            missed_slack: 0,
        }
    }
    fn step(&self) -> u64 {
        (self.period / 32).max(1)
    }
    fn observe(&mut self, work: u64, made_slack: Option<u64>, missed_slack: Option<u64>) {
        if self.work.len() == WORK_FRAMES {
            self.work.pop_front();
        }
        self.work.push_back(work);
        if let Some(slack) = made_slack {
            self.made_slack = self.made_slack.min(slack);
        }
        if let Some(slack) = missed_slack {
            self.missed_slack = self.missed_slack.max(slack.min(self.made_slack));
        }
        self.made_slack = self.made_slack.max(self.missed_slack + self.step());
    }
    fn second_slowest_work(&self) -> Option<u64> {
        let mut slowest = [0; 2];
        for &work in &self.work {
            if work > slowest[0] {
                slowest = [work, slowest[0]];
            } else {
                slowest[1] = slowest[1].max(work);
            }
        }
        match self.work.len() {
            0 => None,
            1 => Some(slowest[0]),
            _ => Some(slowest[1]),
        }
    }
    fn lead(&self) -> Option<u64> {
        let work = self.second_slowest_work()?;
        if self.made_slack == u64::MAX {
            return None;
        }
        let step = self.step();
        let margin = if self.made_slack > self.missed_slack + step {
            (self.made_slack + self.missed_slack) / 2
        } else {
            self.made_slack
        };
        Some((work + margin.min(self.period * MAX_CUTOFF_REFRESHES) + step).div_ceil(step) * step)
    }
}

#[derive(Default)]
pub struct FramePacer {
    periods: Vec<PeriodLead>,
    ready: Vec<PeriodLead>,
    discarded: Vec<(PaceTarget, u64)>,
    last_presented_ns: u64,
    behind: Option<(u64, u64, u64)>,
    caught_up_ns: u64,
    frozen: Vec<(u64, bool, u64)>,
}

impl FramePacer {
    pub fn discarded(&mut self, target: PaceTarget, ready_ns: u64) {
        self.discarded.push((target, ready_ns));
    }
    pub fn ready(&mut self, target: PaceTarget, ready_ns: u64) {
        if ready_ns >= target.start_ns {
            Self::entry(&mut self.ready, target).observe(ready_ns - target.start_ns, None, None);
        }
    }
    pub fn begin_run(&mut self) {
        self.frozen = self.ready.iter().filter_map(|ready| Some((ready.period, ready.stroke, ready.second_slowest_work()?))).collect();
    }
    pub fn work(&self, period: u64, stroke: bool) -> Option<u64> {
        self.frozen.iter().find(|&&(frozen, kind, _)| kind == stroke && same_refresh(frozen, period)).map(|&(_, _, work)| work)
    }
    pub fn presented(&mut self, presented_ns: u64, refresh: u64, paced: Option<(PaceTarget, u64)>, queued: bool) {
        let previous_ns = std::mem::replace(&mut self.last_presented_ns, presented_ns);
        let discarded = std::mem::take(&mut self.discarded);
        if refresh == 0 {
            return;
        }
        let free_refresh = ((presented_ns.saturating_sub(previous_ns) + refresh / 2) / refresh == 2).then(|| presented_ns - refresh);
        for (target, ready_ns) in discarded {
            self.observe(target, ready_ns, refresh, None, free_refresh);
        }
        if let Some((target, ready_ns)) = paced {
            let late = (presented_ns + refresh / 4).saturating_sub(target.presentation_ns) / refresh;
            if queued && late > 0 && same_refresh(target.period_ns, refresh) && previous_ns + refresh / 4 >= target.presentation_ns && target.start_ns >= self.caught_up_ns {
                self.behind = Some((presented_ns, late, refresh));
            }
            self.observe(target, ready_ns, refresh, Some(presented_ns), free_refresh);
        }
    }
    pub fn catch_up(&mut self, deadline: u64, period: u64) -> u64 {
        match self.behind.take() {
            Some((shown_ns, refreshes, refresh)) if same_refresh(refresh, period) && deadline < shown_ns + (MAX_CUTOFF_REFRESHES + 2) * period => {
                self.caught_up_ns = deadline + refreshes * period;
                self.caught_up_ns
            }
            _ => deadline,
        }
    }
    fn observe(&mut self, target: PaceTarget, ready_ns: u64, refresh: u64, shown: Option<u64>, free_refresh: Option<u64>) {
        if !same_refresh(target.period_ns, refresh) || ready_ns < target.start_ns {
            return;
        }
        let slack = |refresh: u64| refresh.saturating_sub(ready_ns);
        Self::entry(&mut self.periods, target).observe(ready_ns - target.start_ns, shown.map(slack), free_refresh.map(slack));
    }
    fn entry(leads: &mut Vec<PeriodLead>, target: PaceTarget) -> &mut PeriodLead {
        let index = match leads.iter().position(|lead| lead.stroke == target.stroke && same_refresh(lead.period, target.period_ns)) {
            Some(index) => index,
            None => {
                if leads.len() == LEARNED_LEADS {
                    leads.remove(0);
                }
                leads.push(PeriodLead::new(target.period_ns, target.stroke));
                leads.len() - 1
            }
        };
        &mut leads[index]
    }
    pub fn lead(&self, period: u64, stroke: bool) -> Option<u64> {
        self.periods.iter().find(|lead| lead.stroke == stroke && same_refresh(lead.period, period))?.lead()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const HZ60: u64 = 16_666_667;
    const HZ120: u64 = 8_333_333;

    fn draw(pacer: &mut FramePacer, period: u64, deadline: u64, frames: std::ops::Range<u64>, work: impl Fn(u64) -> u64) -> (u64, usize) {
        let mut in_flight: VecDeque<(PaceTarget, u64, u64)> = VecDeque::new();
        let mut misses = 0;
        let mut lead = 0;
        let feedback = |pacer: &mut FramePacer, in_flight: &mut VecDeque<(PaceTarget, u64, u64)>| {
            let (target, ready, shown) = in_flight.pop_front().unwrap();
            if in_flight.front().is_some_and(|next| next.2 <= shown) {
                pacer.discarded(target, ready);
            } else {
                pacer.presented(shown, period, Some((target, ready)), true);
            }
        };
        for frame in frames {
            lead = pacer.lead(period, true).unwrap_or(period * 3 / 4);
            let vblank = frame * period;
            let start_ns = vblank - lead;
            let ready = start_ns + work(frame);
            let shown = vblank + (ready + deadline).saturating_sub(vblank).div_ceil(period) * period;
            misses += usize::from(shown > vblank);
            in_flight.push_back((PaceTarget { presentation_ns: vblank, period_ns: period, start_ns, stroke: true }, ready, shown));
            if in_flight.len() > 2 {
                feedback(pacer, &mut in_flight);
            }
        }
        while !in_flight.is_empty() {
            feedback(pacer, &mut in_flight);
        }
        (lead, misses)
    }

    fn varied(frame: u64) -> u64 {
        2_000_000 + frame % 5 * 250_000
    }

    #[test]
    fn a_presentation_with_an_unknown_refresh_keeps_what_the_pacer_learned() {
        let mut pacer = FramePacer::default();
        draw(&mut pacer, HZ60, 3_000_000, 1..25, varied);
        let learned = (pacer.lead(HZ60, true), pacer.behind);
        let target = PaceTarget { presentation_ns: 26 * HZ60, period_ns: HZ60, start_ns: 26 * HZ60 - 6_000_000, stroke: true };
        pacer.discarded(target, 26 * HZ60 - 1_000_000);
        pacer.presented(28 * HZ60, 0, Some((target, 26 * HZ60 - 1_000_000)), true);
        assert_eq!((pacer.lead(HZ60, true), pacer.behind), learned);
    }

    #[test]
    fn a_stroke_reaches_its_measured_work_and_compositor_deadline_within_a_few_frames() {
        let mut pacer = FramePacer::default();
        let (lead, misses) = draw(&mut pacer, HZ60, 3_000_000, 1..25, varied);
        assert!(misses <= 3, "{misses} missed vblanks while learning");
        assert!((6_000_000..=6_000_000 + 3 * HZ60 / 32).contains(&lead), "lead {lead} after 24 frames");
        let (settled, misses) = draw(&mut pacer, HZ60, 3_000_000, 25..1_000, varied);
        assert_eq!((settled, misses), (lead, 0));
    }

    #[test]
    fn a_later_compositor_deadline_costs_a_few_frames_once() {
        let mut pacer = FramePacer::default();
        draw(&mut pacer, HZ60, 2_000_000, 1..100, varied);
        let (lead, misses) = draw(&mut pacer, HZ60, 4_000_000, 100..130, varied);
        assert!(misses <= 5, "{misses} missed vblanks while relearning");
        assert!(lead >= 7_000_000, "lead {lead} meets the later deadline");
        assert_eq!(draw(&mut pacer, HZ60, 4_000_000, 130..1_000, varied), (lead, 0));
    }

    #[test]
    fn the_lead_follows_measured_work_even_past_two_refreshes() {
        let mut pacer = FramePacer::default();
        let (light, _) = draw(&mut pacer, HZ120, 1_000_000, 1..100, |_| 1_000_000);
        let (heavy, misses) = draw(&mut pacer, HZ120, 1_000_000, 100..200, |_| 5_000_000);
        assert!(misses <= 4 && heavy >= light + 4_000_000, "{light} -> {heavy} with {misses} missed vblanks");
        assert_eq!(draw(&mut pacer, HZ120, 1_000_000, 200..400, |_| 1_000_000).0, light);
        let (slow, _) = draw(&mut pacer, HZ120, 1_000_000, 400..500, |_| 20_000_000);
        assert!((21_000_000..21_000_000 + HZ120).contains(&slow), "{slow}");
    }

    #[test]
    fn one_slow_frame_does_not_hold_back_the_frames_after_it() {
        let mut pacer = FramePacer::default();
        let (lead, _) = draw(&mut pacer, HZ60, 3_000_000, 1..100, varied);
        let (after, misses) = draw(&mut pacer, HZ60, 3_000_000, 100..200, |frame| if frame == 120 { 9_000_000 } else { varied(frame) });
        assert_eq!((after, misses), (lead, 1));
    }

    #[test]
    fn a_frame_not_shown_on_a_free_refresh_it_was_ready_for_proves_the_display_needs_more_time() {
        let mut pacer = FramePacer::default();
        let (lead, _) = draw(&mut pacer, HZ60, 3_000_000, 1..100, varied);
        let target = |frame: u64| PaceTarget { presentation_ns: frame * HZ60, period_ns: HZ60, start_ns: frame * HZ60 - 5_500_000, stroke: true };
        pacer.discarded(target(100), 100 * HZ60 - 3_500_000);
        pacer.presented(100 * HZ60, HZ60, None, true);
        pacer.presented(101 * HZ60, HZ60, None, true);
        assert_eq!(pacer.lead(HZ60, true), Some(lead), "the refresh it missed was taken");
        pacer.discarded(target(110), 110 * HZ60 - 3_500_000);
        pacer.presented(111 * HZ60, HZ60, None, true);
        assert_eq!(pacer.lead(HZ60, true), Some(lead), "the display was idle before the refresh it missed");
        pacer.discarded(target(112), 112 * HZ60 - 3_500_000);
        pacer.presented(113 * HZ60, HZ60, None, true);
        assert!(pacer.lead(HZ60, true).unwrap() > lead, "3.5 ms before a free refresh was not enough");
    }

    #[test]
    fn only_a_whole_refresh_lost_to_the_frame_before_puts_the_display_behind_once() {
        let mut pacer = FramePacer::default();
        let frame = |n: u64| (PaceTarget { presentation_ns: n * HZ120, period_ns: HZ120, start_ns: n * HZ120 - 10_000_000, stroke: false }, n * HZ120 - 6_000_000);
        pacer.presented(200 * HZ120, HZ120, Some(frame(200)), true);
        pacer.presented(201 * HZ120 + 4_180_000, HZ120, Some(frame(201)), true);
        pacer.presented(203 * HZ120, HZ120, Some(frame(202)), true);
        assert!(!pacer.behind.is_some(), "the refresh it aimed for was free");
        pacer.presented(204 * HZ120 + 4_180_000, HZ120, Some(frame(203)), true);
        assert!(pacer.behind.is_some(), "the frame before took the refresh it aimed for");
        assert_eq!(pacer.catch_up(205 * HZ120, HZ120), 206 * HZ120, "half a refresh more is not another refresh lost");
        pacer.presented(205 * HZ120 + 4_180_000, HZ120, Some(frame(204)), true);
        assert!(!pacer.behind.is_some(), "a frame started before the catch-up is not counted again");
    }

    #[test]
    fn a_frame_aimed_at_another_rate_never_puts_the_display_behind() {
        let mut pacer = FramePacer::default();
        let at_60 = (PaceTarget { presentation_ns: 50 * HZ60, period_ns: HZ60, start_ns: 48 * HZ60, stroke: false }, 49 * HZ60);
        pacer.presented(50 * HZ60, HZ120, None, true);
        pacer.presented(50 * HZ60 + HZ120, HZ120, Some(at_60), true);
        assert_eq!(pacer.catch_up(50 * HZ60 + 2 * HZ120, HZ120), 50 * HZ60 + 2 * HZ120);
        let mut pacer = FramePacer::default();
        let frame = |n: u64| (PaceTarget { presentation_ns: n * HZ120, period_ns: HZ120, start_ns: n * HZ120 - 10_000_000, stroke: false }, n * HZ120 - 6_000_000);
        pacer.presented(200 * HZ120, HZ120, Some(frame(200)), true);
        pacer.presented(202 * HZ120, HZ120, Some(frame(201)), true);
        pacer.presented(203 * HZ120, HZ120, Some(frame(202)), true);
        assert!(pacer.behind.is_some());
        assert_eq!(pacer.catch_up(203 * HZ120, HZ60), 203 * HZ120, "a correction counted at 120 Hz does not apply at 60 Hz");
    }

    #[test]
    fn frames_behind_a_taken_refresh_at_another_rate_or_without_a_ready_time_teach_nothing() {
        let mut pacer = FramePacer::default();
        let (lead, _) = draw(&mut pacer, HZ60, 3_000_000, 1..100, varied);
        let target = |frame: u64| PaceTarget { presentation_ns: frame * HZ60, period_ns: HZ60, start_ns: frame * HZ60 - lead, stroke: true };
        let ready = |frame: u64| target(frame).start_ns + 2_000_000;
        pacer.presented(200 * HZ60, HZ60, None, true);
        pacer.presented(201 * HZ60, HZ60, Some((target(200), ready(200))), true);
        pacer.presented(301 * HZ60, HZ120, Some((target(300), ready(300))), true);
        pacer.presented(401 * HZ60, HZ60, Some((target(400), 0)), true);
        assert_eq!(pacer.lead(HZ60, true), Some(lead));
        assert_eq!(pacer.lead(HZ120, true), None);
    }

    #[test]
    fn each_refresh_period_keeps_its_own_lead() {
        let mut pacer = FramePacer::default();
        let (slow, _) = draw(&mut pacer, HZ60, 3_000_000, 1..100, varied);
        let (fast, _) = draw(&mut pacer, HZ120, 1_000_000, 200..300, varied);
        assert_ne!(slow, fast);
        assert_eq!((pacer.lead(HZ60, true), pacer.lead(HZ120, true)), (Some(slow), Some(fast)));
        assert_eq!(draw(&mut pacer, HZ60, 3_000_000, 400..401, varied), (slow, 0));
    }

    #[test]
    fn an_immediate_clock_omits_the_pace_target() {
        let clock = FrameClock::default();
        let period = 8_000_000;
        let phase = 10_000_000_000;
        clock.observe(phase, period);

        let start = Some(Scheduled { start_ns: phase - period * 3 / 4, lead: Lead { stroke: false, ns: period * 3 / 4 }, refresh_ns: phase });
        assert_eq!(
            PaceTarget::for_frame(&clock, phase, period, start),
            Some(PaceTarget {
                presentation_ns: phase,
                period_ns: period,
                start_ns: phase - period * 3 / 4,
                stroke: false,
            })
        );
        assert_eq!(PaceTarget::for_frame(&clock, phase, period, None), None);

        clock.set_present_timing(crate::frame_clock::PresentTiming::Immediate);
        assert_eq!(PaceTarget::for_frame(&clock, phase, period, start), None);

    }
}
