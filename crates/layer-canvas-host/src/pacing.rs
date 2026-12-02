//! Learn a stroke submission margin from actual presentation, without extra frames.

use crate::frame_clock::FrameClock;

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
    navigation_input: u64,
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
    let stroke_lead = (!navigation && stroke_pacing).then(|| clock.stroke_lead(period));
    let deadline = if navigation {
        clock.navigation_start(navigation_input, now)
    } else if stroke_pacing {
        clock.deadline_for(now, true).unwrap_or(fallback_deadline)
    } else {
        clock.deadline(now).unwrap_or(fallback_deadline)
    };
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
    if navigating {
        clock.navigation_aligned(next_deadline, period)
    } else if stroke_pacing {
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
    pub lead_ns: u64,
}

impl StrokeTarget {
    pub fn for_frame(
        clock: &FrameClock,
        now_ns: u64,
        presentation_ns: u64,
        paced: bool,
        stroke_pacing: bool,
    ) -> Option<Self> {
        if clock.immediate() || !paced || !stroke_pacing {
            return None;
        }
        let period_ns = clock.period();
        let lead_ns = clock.stroke_lead(period_ns);
        (presentation_ns.saturating_sub(now_ns).abs_diff(lead_ns) <= period_ns / 8).then_some(
            Self {
                presentation_ns,
                period_ns,
                lead_ns,
            },
        )
    }
}

#[derive(Default)]
pub struct StrokePacer {
    period: u64,
    lead: u64,
    floor: u64,
    good: u32,
    misses: u8,
    last_target: u64,
}

impl StrokePacer {
    /// Feedback may arrive after the policy changed. Only evaluate frames
    /// actually submitted with the current margin. Large desktop pauses don't
    /// teach us the normal compositor latch deadline.
    #[cfg(test)]
    pub fn observe(&mut self, sample: StrokeTarget, at: u64, refresh: u64) -> Option<u64> {
        self.observe_from(sample, at, refresh, refresh * 3 / 4)
    }

    pub fn observe_from(
        &mut self,
        sample: StrokeTarget,
        at: u64,
        refresh: u64,
        initial_lead: u64,
    ) -> Option<u64> {
        if refresh == 0 || sample.period_ns != refresh {
            return None;
        }
        if self.period != refresh
            || sample.presentation_ns.saturating_sub(self.last_target) > 2_000_000_000
        {
            self.period = refresh;
            self.lead = initial_lead.clamp(refresh / 4, refresh * 3 / 4);
            self.floor = refresh / 4;
            self.good = 0;
            self.misses = 0;
            self.last_target = 0;
        }
        if sample.presentation_ns <= self.last_target {
            return Some(self.lead);
        }
        self.last_target = sample.presentation_ns;
        if sample.lead_ns != self.lead {
            return Some(self.lead);
        }
        let late = at.saturating_sub(sample.presentation_ns);
        let drift = at.abs_diff(sample.presentation_ns) % refresh;
        if late > refresh * 2
            || at.saturating_add(refresh / 2) < sample.presentation_ns
            || drift.min(refresh - drift) > refresh / 8
        {
            self.good = 0;
            self.misses = 0;
            return Some(self.lead);
        }
        let step = (refresh / 32).max(1);
        self.misses = (self.misses << 1) | u8::from(late > refresh / 2);
        if self.misses.count_ones() >= 2 {
            // A single scheduling outlier does not establish the cutoff. Two
            // misses in eight frames do. Never grow past the original margin.
            self.lead = (self.lead + 2 * step).min(refresh * 3 / 4);
            // Remember the failed probe. Do not keep probing past that limit
            // and introducing another dropped refresh every few dozen frames.
            self.floor = self.lead;
            self.good = 0;
            self.misses = 0;
        } else {
            self.good += u32::from(late <= refresh / 2);
            if self.good >= 32 {
                self.lead = self.lead.saturating_sub(step).max(self.floor);
                self.good = 0;
                self.misses = 0;
            }
        }
        Some(self.lead)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PERIOD: u64 = 8_000_000;

    fn feedback(p: &mut StrokePacer, frame: u64, lead: u64, late: u64) -> u64 {
        let target = frame * PERIOD;
        p.observe(
            StrokeTarget {
                presentation_ns: target,
                period_ns: PERIOD,
                lead_ns: lead,
            },
            target + late,
            PERIOD,
        )
        .unwrap()
    }

    #[test]
    fn learns_later_margin_and_remembers_failed_probe() {
        let mut p = StrokePacer::default();
        let mut lead = 6_000_000;
        for frame in 1..=256 {
            lead = feedback(&mut p, frame, lead, 0);
        }
        assert_eq!(lead, 4_000_000);
        lead = feedback(&mut p, 257, lead, PERIOD);
        assert_eq!(lead, 4_000_000);
        lead = feedback(&mut p, 258, lead, PERIOD);
        assert_eq!(lead, 4_500_000);
        for frame in 259..=600 {
            lead = feedback(&mut p, frame, lead, 0);
        }
        assert_eq!(lead, 4_500_000, "do not repeatedly probe a failed deadline");
    }

    #[test]
    fn old_feedback_and_long_desktop_stall_do_not_change_margin() {
        let mut p = StrokePacer::default();
        let mut lead = 6_000_000;
        for frame in 1..=32 {
            lead = feedback(&mut p, frame, lead, 0);
        }
        assert_eq!(lead, 5_750_000);
        assert_eq!(feedback(&mut p, 33, 6_000_000, PERIOD), lead);
        assert_eq!(feedback(&mut p, 34, lead, 100_000_000), lead);
        assert_eq!(feedback(&mut p, 32, lead, PERIOD), lead);
    }

    #[test]
    fn sustained_load_backs_off_and_idle_resets_training() {
        let mut p = StrokePacer::default();
        let mut lead = 6_000_000;
        for frame in 1..=20 {
            lead = feedback(&mut p, frame, lead, PERIOD);
        }
        assert_eq!(lead, PERIOD * 3 / 4);
        assert_eq!(feedback(&mut p, 400, lead, 0), PERIOD * 3 / 4);
    }

    #[test]
    fn monitor_change_ignores_old_period_then_retrains() {
        let mut p = StrokePacer::default();
        assert_eq!(
            p.observe(
                StrokeTarget {
                    presentation_ns: 8_000_000,
                    period_ns: PERIOD,
                    lead_ns: 6_000_000
                },
                8_000_000,
                PERIOD * 2
            ),
            None
        );
        assert_eq!(
            p.observe(
                StrokeTarget {
                    presentation_ns: 16_000_000,
                    period_ns: PERIOD * 2,
                    lead_ns: 12_000_000
                },
                16_000_000,
                PERIOD * 2
            ),
            Some(12_000_000)
        );
    }

    #[test]
    fn isolated_misses_do_not_pin_the_policy_to_an_early_deadline() {
        let mut p = StrokePacer::default();
        let mut lead = 6_000_000;
        for frame in 1..=64 {
            lead = feedback(
                &mut p,
                frame,
                lead,
                if frame % 16 == 0 { PERIOD } else { 0 },
            );
        }
        assert!(lead < 6_000_000);
        assert_eq!(p.floor, PERIOD / 4);
    }

    #[test]
    fn a_display_phase_jump_is_not_a_missed_refresh() {
        let mut p = StrokePacer::default();
        let mut lead = 6_000_000;
        for frame in 1..=32 {
            lead = feedback(&mut p, frame, lead, 0);
        }
        for frame in 33..=40 {
            assert_eq!(feedback(&mut p, frame, lead, 5_000_000), lead);
        }
        assert_eq!(p.floor, PERIOD / 4);
    }

    #[test]
    fn dedicated_initial_lead_steps_down_and_backs_off_to_conservative_ceiling() {
        let mut p = StrokePacer::default();
        let initial = PERIOD * 11 / 16;
        let mut lead = initial;
        for frame in 1..=32 {
            lead = p
                .observe_from(
                    StrokeTarget {
                        presentation_ns: frame * PERIOD,
                        period_ns: PERIOD,
                        lead_ns: lead,
                    },
                    frame * PERIOD,
                    PERIOD,
                    initial,
                )
                .unwrap();
        }
        assert_eq!(lead, initial - PERIOD / 32);
        for frame in 33..=40 {
            lead = p
                .observe_from(
                    StrokeTarget {
                        presentation_ns: frame * PERIOD,
                        period_ns: PERIOD,
                        lead_ns: lead,
                    },
                    frame * PERIOD + PERIOD,
                    PERIOD,
                    initial,
                )
                .unwrap();
        }
        assert_eq!(lead, PERIOD * 3 / 4);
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

        let stroke = plan_canvas_deadline(&clock, phase, false, 0, true, 0, 0);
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

        let nav = plan_canvas_deadline(&clock, phase, true, phase, false, 0, 0);
        assert_eq!(nav.stroke_lead, None);
        assert!(canvas_deadline_aligned(&clock, nav.deadline, period, true, false, None));
    }

    #[test]
    fn immediate_clock_plans_now_respects_not_before_and_omits_stroke_target() {
        let clock = FrameClock::default();
        let period = 8_000_000;
        let phase = 10_000_000_000;
        clock.observe(phase, period);

        let vsync_now = phase - period * 3 / 4;
        assert_eq!(
            StrokeTarget::for_frame(&clock, vsync_now, phase, true, true),
            Some(StrokeTarget {
                presentation_ns: phase,
                period_ns: period,
                lead_ns: period * 3 / 4,
            })
        );
        assert_eq!(StrokeTarget::for_frame(&clock, vsync_now, phase, false, true), None);
        assert_eq!(StrokeTarget::for_frame(&clock, vsync_now, phase, true, false), None);

        clock.set_immediate(true);
        assert_eq!(StrokeTarget::for_frame(&clock, vsync_now, phase, true, true), None);
        assert_eq!(
            StrokeTarget::for_frame(&clock, phase, clock.presentation(phase), true, true),
            None
        );

        let now = phase + 1_000_000;
        assert_eq!(
            plan_canvas_deadline(&clock, now, false, 0, true, now + period, 0),
            CanvasDeadlinePlan {
                period,
                deadline: now,
                stroke_lead: None,
            }
        );
        assert_eq!(
            plan_canvas_deadline(&clock, now, true, phase, false, now + period, 0),
            CanvasDeadlinePlan {
                period,
                deadline: now,
                stroke_lead: None,
            }
        );
        assert_eq!(
            plan_canvas_deadline(&clock, now, false, 0, true, now + period, now + period),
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
