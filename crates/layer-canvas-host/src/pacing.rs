//! Learn how late canvas frames can start from their measured work and presentation feedback.

use crate::frame_clock::FrameClock;
use std::{
    collections::VecDeque,
    sync::{Arc, atomic::AtomicU64},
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanvasDeadlinePlan {
    pub period: u64,
    pub deadline: u64,
    pub lead: Option<Lead>,
}

pub fn clamp_deadline_not_before(deadline: u64, not_before: u64, period: u64) -> u64 {
    if deadline < not_before {
        deadline + (not_before - deadline).div_ceil(period) * period
    } else {
        deadline
    }
}

pub fn stroke_rearm_not_before(
    frame_now: u64,
    period: u64,
    expedited: bool,
    stroke_guard: bool,
    fallback_floor: u64,
) -> u64 {
    if !expedited && stroke_guard {
        frame_now + period / 2
    } else {
        fallback_floor
    }
}

pub fn plan_canvas_deadline(
    clock: &FrameClock,
    now: u64,
    navigation: bool,
    stroke_pacing: bool,
    fallback_deadline: u64,
    not_before: u64,
) -> CanvasDeadlinePlan {
    let period = clock.period();
    if clock.immediate() {
        return CanvasDeadlinePlan {
            period,
            deadline: now.max(not_before),
            lead: None,
        };
    }
    let stroke = !navigation && stroke_pacing;
    let deadline = clock.deadline_for(now, stroke).unwrap_or(fallback_deadline);
    CanvasDeadlinePlan {
        period,
        deadline: clock.catch_up(clamp_deadline_not_before(deadline, not_before, period)),
        lead: Some(Lead { stroke, ns: clock.lead(period, stroke) }),
    }
}

pub fn canvas_deadline_aligned(
    clock: &FrameClock,
    next_deadline: u64,
    period: u64,
    navigating: bool,
    stroke_pacing: bool,
    last_lead: Option<Lead>,
) -> bool {
    if clock.immediate() {
        return false;
    }
    let stroke = stroke_pacing && !navigating;
    last_lead == Some(Lead { stroke, ns: clock.lead(period, stroke) }) && clock.aligned_for(next_deadline, period, stroke) && !clock.behind()
}

pub fn should_expedite_pen_down(
    pen_down_arrived: bool,
    was_active_stroke: bool,
    deadline_ns: u64,
    now_ns: u64,
    period_ns: u64,
) -> bool {
    pen_down_arrived && !was_active_stroke && deadline_ns > now_ns.saturating_add(period_ns / 4)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaceTarget {
    pub presentation_ns: u64,
    pub period_ns: u64,
    pub start_ns: u64,
    pub stroke: bool,
}

impl PaceTarget {
    pub fn for_frame(clock: &FrameClock, target_ns: u64, scheduled: Option<Scheduled>) -> Option<Self> {
        let scheduled = scheduled.filter(|_| !clock.immediate())?;
        Some(Self { presentation_ns: target_ns, period_ns: clock.period(), start_ns: scheduled.start_ns, stroke: scheduled.lead.stroke })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameAim {
    pub target_ns: u64,
    pub paced: Option<PaceTarget>,
}

#[derive(Clone, Debug)]
pub struct PacedFrame {
    pub target: PaceTarget,
    pub ready_ns: Arc<AtomicU64>,
}

impl PacedFrame {
    pub fn new(target: PaceTarget) -> Self {
        Self { target, ready_ns: Arc::default() }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FrameFeedback {
    pub target_ns: u64,
    pub paced: Option<PacedFrame>,
    pub presentation: u64,
}

impl FrameFeedback {
    pub fn new(aim: FrameAim) -> Self {
        Self { target_ns: aim.target_ns, paced: aim.paced.map(PacedFrame::new), presentation: 0 }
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
    discarded: Vec<(PaceTarget, u64)>,
    last_presented_ns: u64,
    behind: Option<(u64, u64, u64)>,
    caught_up_ns: u64,
}

impl FramePacer {
    pub fn discarded(&mut self, target: PaceTarget, ready_ns: u64) {
        self.discarded.push((target, ready_ns));
    }
    pub fn presented(&mut self, presented_ns: u64, refresh: u64, paced: Option<(PaceTarget, u64)>) {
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
            if late > 0 && same_refresh(target.period_ns, refresh) && previous_ns + refresh / 4 >= target.presentation_ns && target.start_ns >= self.caught_up_ns {
                self.behind = Some((presented_ns, late, refresh));
            }
            self.observe(target, ready_ns, refresh, Some(presented_ns), free_refresh);
        }
    }
    pub fn behind(&self) -> bool {
        self.behind.is_some()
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
        let index = match self.periods.iter().position(|lead| lead.stroke == target.stroke && same_refresh(lead.period, target.period_ns)) {
            Some(index) => index,
            None => {
                if self.periods.len() == LEARNED_LEADS {
                    self.periods.remove(0);
                }
                self.periods.push(PeriodLead::new(target.period_ns, target.stroke));
                self.periods.len() - 1
            }
        };
        let slack = |refresh: u64| refresh.saturating_sub(ready_ns);
        self.periods[index].observe(ready_ns - target.start_ns, shown.map(slack), free_refresh.map(slack));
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
                pacer.presented(shown, period, Some((target, ready)));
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
        let learned = (pacer.lead(HZ60, true), pacer.behind());
        let target = PaceTarget { presentation_ns: 26 * HZ60, period_ns: HZ60, start_ns: 26 * HZ60 - 6_000_000, stroke: true };
        pacer.discarded(target, 26 * HZ60 - 1_000_000);
        pacer.presented(28 * HZ60, 0, Some((target, 26 * HZ60 - 1_000_000)));
        assert_eq!((pacer.lead(HZ60, true), pacer.behind()), learned);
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
        pacer.presented(100 * HZ60, HZ60, None);
        pacer.presented(101 * HZ60, HZ60, None);
        assert_eq!(pacer.lead(HZ60, true), Some(lead), "the refresh it missed was taken");
        pacer.discarded(target(110), 110 * HZ60 - 3_500_000);
        pacer.presented(111 * HZ60, HZ60, None);
        assert_eq!(pacer.lead(HZ60, true), Some(lead), "the display was idle before the refresh it missed");
        pacer.discarded(target(112), 112 * HZ60 - 3_500_000);
        pacer.presented(113 * HZ60, HZ60, None);
        assert!(pacer.lead(HZ60, true).unwrap() > lead, "3.5 ms before a free refresh was not enough");
    }

    #[test]
    fn only_a_whole_refresh_lost_to_the_frame_before_puts_the_display_behind_once() {
        let mut pacer = FramePacer::default();
        let frame = |n: u64| (PaceTarget { presentation_ns: n * HZ120, period_ns: HZ120, start_ns: n * HZ120 - 10_000_000, stroke: false }, n * HZ120 - 6_000_000);
        pacer.presented(200 * HZ120, HZ120, Some(frame(200)));
        pacer.presented(201 * HZ120 + 4_180_000, HZ120, Some(frame(201)));
        pacer.presented(203 * HZ120, HZ120, Some(frame(202)));
        assert!(!pacer.behind(), "the refresh it aimed for was free");
        pacer.presented(204 * HZ120 + 4_180_000, HZ120, Some(frame(203)));
        assert!(pacer.behind(), "the frame before took the refresh it aimed for");
        assert_eq!(pacer.catch_up(205 * HZ120, HZ120), 206 * HZ120, "half a refresh more is not another refresh lost");
        pacer.presented(205 * HZ120 + 4_180_000, HZ120, Some(frame(204)));
        assert!(!pacer.behind(), "a frame started before the catch-up is not counted again");
    }

    #[test]
    fn a_frame_aimed_at_another_rate_never_puts_the_display_behind() {
        let mut pacer = FramePacer::default();
        let at_60 = (PaceTarget { presentation_ns: 50 * HZ60, period_ns: HZ60, start_ns: 48 * HZ60, stroke: false }, 49 * HZ60);
        pacer.presented(50 * HZ60, HZ120, None);
        pacer.presented(50 * HZ60 + HZ120, HZ120, Some(at_60));
        assert_eq!(pacer.catch_up(50 * HZ60 + 2 * HZ120, HZ120), 50 * HZ60 + 2 * HZ120);
        let mut pacer = FramePacer::default();
        let frame = |n: u64| (PaceTarget { presentation_ns: n * HZ120, period_ns: HZ120, start_ns: n * HZ120 - 10_000_000, stroke: false }, n * HZ120 - 6_000_000);
        pacer.presented(200 * HZ120, HZ120, Some(frame(200)));
        pacer.presented(202 * HZ120, HZ120, Some(frame(201)));
        pacer.presented(203 * HZ120, HZ120, Some(frame(202)));
        assert!(pacer.behind());
        assert_eq!(pacer.catch_up(203 * HZ120, HZ60), 203 * HZ120, "a correction counted at 120 Hz does not apply at 60 Hz");
    }

    #[test]
    fn frames_behind_a_taken_refresh_at_another_rate_or_without_a_ready_time_teach_nothing() {
        let mut pacer = FramePacer::default();
        let (lead, _) = draw(&mut pacer, HZ60, 3_000_000, 1..100, varied);
        let target = |frame: u64| PaceTarget { presentation_ns: frame * HZ60, period_ns: HZ60, start_ns: frame * HZ60 - lead, stroke: true };
        let ready = |frame: u64| target(frame).start_ns + 2_000_000;
        pacer.presented(200 * HZ60, HZ60, None);
        pacer.presented(201 * HZ60, HZ60, Some((target(200), ready(200))));
        pacer.presented(301 * HZ60, HZ120, Some((target(300), ready(300))));
        pacer.presented(401 * HZ60, HZ60, Some((target(400), 0)));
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
    fn rearmed_deadline_guards_strokes_without_delaying_other_frames() {
        let period = 8_333_333;
        let frame_now = 1_000_000_000;
        let after = frame_now + 300_000;
        let shifted_target = frame_now + 750_000;

        let stroke_floor = stroke_rearm_not_before(frame_now, period, false, true, after);
        let stroke_next = clamp_deadline_not_before(shifted_target, stroke_floor, period);
        assert_eq!(stroke_next, shifted_target + period);
        assert!(stroke_next >= frame_now + period / 2);

        let non_stroke_floor = stroke_rearm_not_before(frame_now, period, false, false, after);
        let non_stroke_next = clamp_deadline_not_before(shifted_target, non_stroke_floor, period);
        assert_eq!(non_stroke_next, shifted_target);

        let past_target = frame_now + 100_000;
        let past_next = clamp_deadline_not_before(past_target, non_stroke_floor, period);
        assert_eq!(past_next, past_target + period);

        assert_eq!(stroke_rearm_not_before(frame_now, period, true, true, 0), 0);
        assert_eq!(
            stroke_rearm_not_before(frame_now, period, false, true, 0),
            frame_now + period / 2
        );
    }

    #[test]
    fn idle_pen_down_expedites_only_when_next_deadline_is_far() {
        let period = 8_333_333;
        let now = 1_000_000_000;
        assert!(should_expedite_pen_down(true, false, now + 5_000_000, now, period));
        assert!(!should_expedite_pen_down(true, false, now + 1_000_000, now, period));
        assert!(!should_expedite_pen_down(true, true, now + 5_000_000, now, period));
        assert!(!should_expedite_pen_down(false, false, now + 5_000_000, now, period));
    }

    #[test]
    fn shared_policy_plans_and_checks_alignment_for_stroke_and_navigation() {
        let clock = FrameClock::default();
        let period = 8_000_000;
        let phase = 10_000_000_000;
        clock.observe(phase, period);

        let stroke = plan_canvas_deadline(&clock, phase, false, true, 0, 0);
        assert_eq!(stroke.period, period);
        assert_eq!(stroke.lead, Some(Lead { stroke: true, ns: period * 3 / 4 }));
        assert!(canvas_deadline_aligned(&clock, stroke.deadline, period, false, true, stroke.lead));
        assert!(!canvas_deadline_aligned(&clock, stroke.deadline, period, false, false, stroke.lead));

        let nav = plan_canvas_deadline(&clock, phase, true, true, 0, 0);
        assert_eq!(nav, CanvasDeadlinePlan { period, deadline: clock.deadline(phase).unwrap(), lead: Some(Lead { stroke: false, ns: clock.lead(period, false) }) });
        assert!(canvas_deadline_aligned(&clock, nav.deadline, period, true, true, nav.lead));
        assert!(!canvas_deadline_aligned(&clock, nav.deadline, period, true, true, None));
        assert!(!canvas_deadline_aligned(&clock, nav.deadline + period / 4, period, true, false, nav.lead));
    }

    #[test]
    fn immediate_clock_plans_now_respects_not_before_and_omits_pace_target() {
        let clock = FrameClock::default();
        let period = 8_000_000;
        let phase = 10_000_000_000;
        clock.observe(phase, period);

        let start = Some(Scheduled { start_ns: phase - period * 3 / 4, lead: Lead { stroke: false, ns: period * 3 / 4 } });
        assert_eq!(
            PaceTarget::for_frame(&clock, phase, start),
            Some(PaceTarget {
                presentation_ns: phase,
                period_ns: period,
                start_ns: phase - period * 3 / 4,
                stroke: false,
            })
        );
        assert_eq!(PaceTarget::for_frame(&clock, phase, None), None);

        clock.set_present_timing(crate::frame_clock::PresentTiming::Immediate);
        assert_eq!(PaceTarget::for_frame(&clock, phase, start), None);

        let now = phase + 1_000_000;
        assert_eq!(
            plan_canvas_deadline(&clock, now, false, true, now + period, 0),
            CanvasDeadlinePlan {
                period,
                deadline: now,
                lead: None,
            }
        );
        assert_eq!(
            plan_canvas_deadline(&clock, now, true, false, now + period, 0),
            CanvasDeadlinePlan {
                period,
                deadline: now,
                lead: None,
            }
        );
        assert_eq!(
            plan_canvas_deadline(&clock, now, false, true, now + period, now + period),
            CanvasDeadlinePlan {
                period,
                deadline: now + period,
                lead: None,
            }
        );
        assert!(!canvas_deadline_aligned(&clock, phase, period, false, true, None));
        assert!(!canvas_deadline_aligned(&clock, phase, period, true, false, None));
    }
}
