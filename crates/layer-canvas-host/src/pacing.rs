//! Learn how late stroke frames can start from their measured work and presentation feedback.

use crate::frame_clock::FrameClock;
use std::{
    collections::VecDeque,
    sync::{Arc, atomic::AtomicU64},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanvasDeadlinePlan {
    pub period: u64,
    pub deadline: u64,
    pub stroke_lead: Option<u64>,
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
            stroke_lead: None,
        };
    }
    let stroke = !navigation && stroke_pacing;
    let stroke_lead = stroke.then(|| clock.stroke_lead(period));
    let deadline = clock.deadline_for(now, stroke).unwrap_or(fallback_deadline);
    CanvasDeadlinePlan {
        period,
        deadline: clamp_deadline_not_before(deadline, not_before, period),
        stroke_lead,
    }
}

pub fn canvas_deadline_aligned(
    clock: &FrameClock,
    next_deadline: u64,
    period: u64,
    navigating: bool,
    stroke_pacing: bool,
    last_stroke_lead: Option<u64>,
) -> bool {
    if clock.immediate() {
        return false;
    }
    if stroke_pacing && !navigating {
        last_stroke_lead == Some(clock.stroke_lead(period))
            && clock.aligned_for(next_deadline, period, true)
    } else {
        last_stroke_lead.is_none() && clock.aligned(next_deadline, period)
    }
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
pub struct StrokeTarget {
    pub presentation_ns: u64,
    pub period_ns: u64,
    pub start_ns: u64,
}

impl StrokeTarget {
    pub fn for_frame(clock: &FrameClock, target_ns: u64, scheduled_ns: Option<u64>, stroke_pacing: bool) -> Option<Self> {
        let start_ns = scheduled_ns.filter(|_| stroke_pacing && !clock.immediate())?;
        Some(Self { presentation_ns: target_ns, period_ns: clock.period(), start_ns })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameAim {
    pub target_ns: u64,
    pub stroke: Option<StrokeTarget>,
}

#[derive(Clone, Debug)]
pub struct StrokeFrame {
    pub target: StrokeTarget,
    pub ready_ns: Arc<AtomicU64>,
}

impl StrokeFrame {
    pub fn new(target: StrokeTarget) -> Self {
        Self { target, ready_ns: Arc::default() }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FrameFeedback {
    pub target_ns: u64,
    pub stroke: Option<StrokeFrame>,
    pub presentation: u64,
}

impl FrameFeedback {
    pub fn new(aim: FrameAim) -> Self {
        Self { target_ns: aim.target_ns, stroke: aim.stroke.map(StrokeFrame::new), presentation: 0 }
    }
}

const WORK_FRAMES: usize = 128;
const REFRESH_PERIODS: usize = 4;

struct PeriodLead {
    period: u64,
    work: VecDeque<u64>,
    made_slack: u64,
    missed_slack: u64,
    last_made_vblank: u64,
}

impl PeriodLead {
    fn new(period: u64) -> Self {
        Self {
            period,
            work: VecDeque::with_capacity(WORK_FRAMES),
            made_slack: u64::MAX,
            missed_slack: 0,
            last_made_vblank: 0,
        }
    }
    fn step(&self) -> u64 {
        (self.period / 32).max(1)
    }
    fn observe(&mut self, target: StrokeTarget, ready_ns: u64, made: Option<bool>) {
        if self.work.len() == WORK_FRAMES {
            self.work.pop_front();
        }
        self.work.push_back(ready_ns - target.start_ns);
        let slack = target.presentation_ns.saturating_sub(ready_ns);
        let follows_made_vblank = target.presentation_ns.abs_diff(self.last_made_vblank + self.period) <= self.period / 8;
        match made {
            Some(true) => {
                self.made_slack = self.made_slack.min(slack);
                self.last_made_vblank = target.presentation_ns;
            }
            Some(false) if follows_made_vblank => {
                self.missed_slack = self.missed_slack.max(slack.min(self.made_slack));
            }
            _ => {}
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
        Some(((work + margin + step).div_ceil(step) * step).min(self.period - step))
    }
}

#[derive(Default)]
pub struct StrokePacer {
    periods: Vec<PeriodLead>,
    discarded: Vec<(StrokeTarget, u64)>,
}

impl StrokePacer {
    pub fn discarded(&mut self, target: StrokeTarget, ready_ns: u64) {
        self.discarded.push((target, ready_ns));
    }
    pub fn presented(&mut self, presented_ns: u64, refresh: u64, stroke: Option<(StrokeTarget, u64)>) {
        for (target, ready_ns) in std::mem::take(&mut self.discarded) {
            let missed = presented_ns >= target.presentation_ns + target.period_ns / 2;
            self.observe(target, ready_ns, missed.then_some(false));
        }
        if let Some((target, ready_ns)) = stroke.filter(|(target, _)| target.period_ns == refresh) {
            let on_vblank = |vblanks: u64| presented_ns.abs_diff(target.presentation_ns + vblanks * refresh) <= refresh / 8;
            let made = if on_vblank(0) { Some(true) } else if on_vblank(1) { Some(false) } else { None };
            self.observe(target, ready_ns, made);
        }
    }
    fn observe(&mut self, target: StrokeTarget, ready_ns: u64, made: Option<bool>) {
        if target.period_ns == 0 || ready_ns < target.start_ns {
            return;
        }
        let index = match self.periods.iter().position(|lead| lead.period == target.period_ns) {
            Some(index) => index,
            None => {
                if self.periods.len() == REFRESH_PERIODS {
                    self.periods.remove(0);
                }
                self.periods.push(PeriodLead::new(target.period_ns));
                self.periods.len() - 1
            }
        };
        self.periods[index].observe(target, ready_ns, made);
    }
    pub fn lead(&self, period: u64) -> Option<u64> {
        self.periods.iter().find(|lead| lead.period == period)?.lead()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const HZ60: u64 = 16_666_667;
    const HZ120: u64 = 8_333_333;

    fn draw(pacer: &mut StrokePacer, period: u64, deadline: u64, frames: std::ops::Range<u64>, work: impl Fn(u64) -> u64) -> (u64, usize) {
        let mut in_flight: VecDeque<(StrokeTarget, u64, u64)> = VecDeque::new();
        let mut misses = 0;
        let mut lead = 0;
        let feedback = |pacer: &mut StrokePacer, in_flight: &mut VecDeque<(StrokeTarget, u64, u64)>| {
            let (target, ready, shown) = in_flight.pop_front().unwrap();
            if in_flight.front().is_some_and(|next| next.2 <= shown) {
                pacer.discarded(target, ready);
            } else {
                pacer.presented(shown, period, Some((target, ready)));
            }
        };
        for frame in frames {
            lead = pacer.lead(period).unwrap_or(period * 3 / 4);
            let vblank = frame * period;
            let start_ns = vblank - lead;
            let ready = start_ns + work(frame);
            let shown = vblank + (ready + deadline).saturating_sub(vblank).div_ceil(period) * period;
            misses += usize::from(shown > vblank);
            in_flight.push_back((StrokeTarget { presentation_ns: vblank, period_ns: period, start_ns }, ready, shown));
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
    fn a_stroke_reaches_its_measured_work_and_compositor_deadline_within_a_few_frames() {
        let mut pacer = StrokePacer::default();
        let (lead, misses) = draw(&mut pacer, HZ60, 3_000_000, 1..25, varied);
        assert!(misses <= 3, "{misses} missed vblanks while learning");
        assert!((6_000_000..=6_000_000 + 3 * HZ60 / 32).contains(&lead), "lead {lead} after 24 frames");
        let (settled, misses) = draw(&mut pacer, HZ60, 3_000_000, 25..1_000, varied);
        assert_eq!((settled, misses), (lead, 0));
    }

    #[test]
    fn a_later_compositor_deadline_costs_a_few_frames_once() {
        let mut pacer = StrokePacer::default();
        draw(&mut pacer, HZ60, 2_000_000, 1..100, varied);
        let (lead, misses) = draw(&mut pacer, HZ60, 4_000_000, 100..130, varied);
        assert!(misses <= 5, "{misses} missed vblanks while relearning");
        assert!(lead >= 7_000_000, "lead {lead} meets the later deadline");
        assert_eq!(draw(&mut pacer, HZ60, 4_000_000, 130..1_000, varied), (lead, 0));
    }

    #[test]
    fn the_lead_follows_measured_work_within_one_refresh() {
        let mut pacer = StrokePacer::default();
        let (light, _) = draw(&mut pacer, HZ120, 1_000_000, 1..100, |_| 1_000_000);
        let (heavy, misses) = draw(&mut pacer, HZ120, 1_000_000, 100..200, |_| 5_000_000);
        assert!(misses <= 4 && heavy >= light + 4_000_000, "{light} -> {heavy} with {misses} missed vblanks");
        assert_eq!(draw(&mut pacer, HZ120, 1_000_000, 200..400, |_| 1_000_000).0, light);
        assert_eq!(draw(&mut pacer, HZ120, 1_000_000, 400..500, |_| 20_000_000).0, HZ120 - HZ120 / 32);
    }

    #[test]
    fn one_slow_frame_does_not_hold_back_the_frames_after_it() {
        let mut pacer = StrokePacer::default();
        let (lead, _) = draw(&mut pacer, HZ60, 3_000_000, 1..100, varied);
        let (after, misses) = draw(&mut pacer, HZ60, 3_000_000, 100..200, |frame| if frame == 120 { 9_000_000 } else { varied(frame) });
        assert_eq!((after, misses), (lead, 1));
    }

    #[test]
    fn a_frame_replaced_after_its_vblank_is_a_miss_but_one_replaced_before_it_is_not() {
        let mut pacer = StrokePacer::default();
        let (lead, _) = draw(&mut pacer, HZ60, 3_000_000, 1..100, varied);
        let vblank = 100 * HZ60;
        let target = StrokeTarget { presentation_ns: vblank, period_ns: HZ60, start_ns: vblank - lead };
        pacer.discarded(target, target.start_ns + 1_000_000);
        pacer.presented(vblank, HZ60, None);
        assert_eq!(pacer.lead(HZ60), Some(lead));
        pacer.discarded(target, target.start_ns + 1_000_000);
        pacer.presented(vblank + HZ60, HZ60, None);
        assert_eq!(pacer.lead(HZ60), Some(lead + HZ60 / 32));
    }

    #[test]
    fn misses_teach_nothing_unless_the_frame_before_made_its_vblank_on_time() {
        let mut pacer = StrokePacer::default();
        let (lead, _) = draw(&mut pacer, HZ60, 3_000_000, 1..100, varied);
        let target = |frame: u64| StrokeTarget { presentation_ns: frame * HZ60, period_ns: HZ60, start_ns: frame * HZ60 - lead };
        let ready = |frame: u64| target(frame).start_ns + 2_000_000;
        pacer.presented(201 * HZ60, HZ60, Some((target(200), ready(200))));
        pacer.presented(300 * HZ60 - HZ60 / 4, HZ60, Some((target(300), ready(300))));
        pacer.discarded(target(301), ready(301));
        pacer.presented(302 * HZ60, HZ60, None);
        for shown in [HZ60 / 2, 2 * HZ60] {
            pacer.presented(400 * HZ60 + shown, HZ60, Some((target(400), ready(400))));
        }
        pacer.presented(501 * HZ60, HZ120, Some((target(500), ready(500))));
        pacer.presented(601 * HZ60, HZ60, Some((target(600), 0)));
        assert_eq!(pacer.lead(HZ60), Some(lead));
        assert_eq!(pacer.lead(HZ120), None);
    }

    #[test]
    fn each_refresh_period_keeps_its_own_lead() {
        let mut pacer = StrokePacer::default();
        let (slow, _) = draw(&mut pacer, HZ60, 3_000_000, 1..100, varied);
        let (fast, _) = draw(&mut pacer, HZ120, 1_000_000, 200..300, varied);
        assert_ne!(slow, fast);
        assert_eq!((pacer.lead(HZ60), pacer.lead(HZ120)), (Some(slow), Some(fast)));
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
        assert_eq!(stroke.stroke_lead, Some(period * 3 / 4));
        assert!(canvas_deadline_aligned(
            &clock,
            stroke.deadline,
            period,
            false,
            true,
            stroke.stroke_lead,
        ));
        assert!(!canvas_deadline_aligned(
            &clock,
            stroke.deadline,
            period,
            false,
            false,
            stroke.stroke_lead,
        ));

        let nav = plan_canvas_deadline(&clock, phase, true, true, 0, 0);
        assert_eq!(nav, CanvasDeadlinePlan { period, deadline: clock.deadline(phase).unwrap(), stroke_lead: None });
        assert!(canvas_deadline_aligned(&clock, nav.deadline, period, true, true, None));
        assert!(!canvas_deadline_aligned(&clock, nav.deadline + period / 4, period, true, false, None));
    }

    #[test]
    fn immediate_clock_plans_now_respects_not_before_and_omits_stroke_target() {
        let clock = FrameClock::default();
        let period = 8_000_000;
        let phase = 10_000_000_000;
        clock.observe(phase, period);

        let start = Some(phase - period * 3 / 4);
        assert_eq!(
            StrokeTarget::for_frame(&clock, phase, start, true),
            Some(StrokeTarget {
                presentation_ns: phase,
                period_ns: period,
                start_ns: phase - period * 3 / 4,
            })
        );
        assert_eq!(StrokeTarget::for_frame(&clock, phase, None, true), None);
        assert_eq!(StrokeTarget::for_frame(&clock, phase, start, false), None);

        clock.set_present_timing(crate::frame_clock::PresentTiming::Immediate);
        assert_eq!(StrokeTarget::for_frame(&clock, phase, start, true), None);
        assert_eq!(StrokeTarget::for_frame(&clock, clock.target(phase), Some(phase), true), None);

        let now = phase + 1_000_000;
        assert_eq!(
            plan_canvas_deadline(&clock, now, false, true, now + period, 0),
            CanvasDeadlinePlan {
                period,
                deadline: now,
                stroke_lead: None,
            }
        );
        assert_eq!(
            plan_canvas_deadline(&clock, now, true, false, now + period, 0),
            CanvasDeadlinePlan {
                period,
                deadline: now,
                stroke_lead: None,
            }
        );
        assert_eq!(
            plan_canvas_deadline(&clock, now, false, true, now + period, now + period),
            CanvasDeadlinePlan {
                period,
                deadline: now + period,
                stroke_lead: None,
            }
        );
        assert!(!canvas_deadline_aligned(&clock, phase, period, false, true, None));
        assert!(!canvas_deadline_aligned(&clock, phase, period, true, false, None));
    }
}
