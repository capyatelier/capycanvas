use ctk_scene::Rect;

use crate::style::SharedElementMotion;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenTarget {
    #[default]
    Primary,
    Secondary,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenSwitchSample {
    pub active: bool,
    pub target: ScreenTarget,
    pub hero_key: Option<u64>,
    pub hero_rect: Option<Rect>,
    pub hero_radius: f32,
    pub hero_opacity: f32,
    pub hero_progress: f32,
    pub secondary_opacity: f32,
    pub secondary_scale: f32,
    pub primary_chrome_opacity: f32,
    pub primary_chrome_scale: f32,
    pub show_secondary: bool,
    pub show_primary: bool,
    pub hide_live_canvas: bool,
}

impl ScreenSwitchSample {
    pub const fn settled(target: ScreenTarget) -> Self {
        match target {
            ScreenTarget::Primary => Self {
                active: false,
                target,
                hero_key: None,
                hero_rect: None,
                hero_radius: 0.0,
                hero_opacity: 0.0,
                hero_progress: 0.0,
                secondary_opacity: 0.0,
                secondary_scale: 1.0,
                primary_chrome_opacity: 1.0,
                primary_chrome_scale: 1.0,
                show_secondary: false,
                show_primary: true,
                hide_live_canvas: false,
            },
            ScreenTarget::Secondary => Self {
                active: false,
                target,
                hero_key: None,
                hero_rect: None,
                hero_radius: 0.0,
                hero_opacity: 0.0,
                hero_progress: 1.0,
                secondary_opacity: 1.0,
                secondary_scale: 1.0,
                primary_chrome_opacity: 0.0,
                primary_chrome_scale: 1.0,
                show_secondary: true,
                show_primary: false,
                hide_live_canvas: true,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SwitchState {
    Settled(ScreenTarget),
    Opening {
        key: u64,
        from: Rect,
        to: Rect,
        from_radius: f32,
        from_progress: f32,
        start_ns: u64,
        start_progress: f32,
        stand_in_ready_ns: Option<u64>,
        reduced_motion: bool,
        offscreen: bool,
    },
    Closing {
        key: u64,
        from: Rect,
        to: Rect,
        from_radius: f32,
        from_progress: f32,
        start_ns: u64,
        start_progress: f32,
        reduced_motion: bool,
        offscreen: bool,
    },
    Scrubbing {
        key: u64,
        from: Rect,
        to: Rect,
        progress: f32,
        reduced_motion: bool,
        offscreen: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenSwitch {
    state: SwitchState,
}

impl Default for ScreenSwitch {
    fn default() -> Self {
        Self::new(ScreenTarget::Primary)
    }
}

impl ScreenSwitch {
    pub const fn new(initial: ScreenTarget) -> Self {
        Self { state: SwitchState::Settled(initial) }
    }

    pub fn target(&self) -> ScreenTarget {
        match self.state {
            SwitchState::Settled(target) => target,
            SwitchState::Opening { .. } => ScreenTarget::Primary,
            SwitchState::Closing { .. } | SwitchState::Scrubbing { .. } => ScreenTarget::Secondary,
        }
    }

    pub fn is_animating(&self) -> bool {
        !matches!(self.state, SwitchState::Settled(_))
    }

    pub fn is_scrubbing(&self) -> bool {
        matches!(self.state, SwitchState::Scrubbing { .. })
    }

    pub fn hero_key(&self) -> Option<u64> {
        match self.state {
            SwitchState::Settled(_) => None,
            SwitchState::Opening { key, .. }
            | SwitchState::Closing { key, .. }
            | SwitchState::Scrubbing { key, .. } => Some(key),
        }
    }

    pub fn settle(&mut self, target: ScreenTarget) {
        self.state = SwitchState::Settled(target);
    }

    pub fn begin_open(
        &mut self,
        key: u64,
        tile_rect: Option<Rect>,
        canvas_rect: Rect,
        reduced_motion: bool,
        now_ns: u64,
        motion: SharedElementMotion,
    ) {
        let offscreen = tile_rect.is_none();
        let fallback_from = scaled_rect(canvas_rect, motion.grid_scale);
        let desired_from = tile_rect.unwrap_or(fallback_from);
        let (from, from_radius, from_progress, start_progress) = match self.state {
            SwitchState::Closing { key: prev_key, .. } if prev_key == key => {
                let live = self.sample(now_ns, motion);
                let live_t = self.close_linear_progress(now_ns, motion);
                (
                    live.hero_rect.unwrap_or(desired_from),
                    live.hero_radius,
                    live.hero_progress,
                    (1.0 - live_t).clamp(0.0, 1.0),
                )
            }
            SwitchState::Scrubbing { key: prev_key, progress, .. } if prev_key == key => {
                let live = self.sample(now_ns, motion);
                (
                    live.hero_rect.unwrap_or(desired_from),
                    live.hero_radius,
                    live.hero_progress,
                    (1.0 - progress).clamp(0.0, 1.0),
                )
            }
            _ => (desired_from, motion.corner_radius, 1.0, 0.0),
        };
        self.state = SwitchState::Opening {
            key,
            from,
            to: canvas_rect,
            from_radius,
            from_progress,
            start_ns: now_ns,
            start_progress,
            stand_in_ready_ns: None,
            reduced_motion,
            offscreen,
        };
    }

    pub fn begin_close(
        &mut self,
        key: u64,
        canvas_rect: Rect,
        tile_rect: Option<Rect>,
        reduced_motion: bool,
        now_ns: u64,
        motion: SharedElementMotion,
    ) {
        let offscreen = tile_rect.is_none();
        let desired_to = tile_rect.unwrap_or_else(|| scaled_rect(canvas_rect, motion.grid_scale));
        let (from, from_radius, from_progress, start_progress) = match self.state {
            SwitchState::Opening { key: prev_key, .. } if prev_key == key => {
                let live = self.sample(now_ns, motion);
                let live_t = self.open_linear_progress(now_ns, motion);
                (
                    live.hero_rect.unwrap_or(canvas_rect),
                    live.hero_radius,
                    live.hero_progress,
                    (1.0 - live_t).clamp(0.0, 1.0),
                )
            }
            SwitchState::Scrubbing { progress, .. } => {
                let live = self.sample(now_ns, motion);
                (
                    live.hero_rect.unwrap_or(canvas_rect),
                    live.hero_radius,
                    live.hero_progress,
                    progress.clamp(0.0, 1.0),
                )
            }
            _ => (canvas_rect, 0.0, 0.0, 0.0),
        };
        self.state = SwitchState::Closing {
            key,
            from,
            to: desired_to,
            from_radius,
            from_progress,
            start_ns: now_ns,
            start_progress,
            reduced_motion,
            offscreen,
        };
    }

    pub fn scrub_close(
        &mut self,
        key: u64,
        canvas_rect: Rect,
        tile_rect: Option<Rect>,
        progress: f32,
        reduced_motion: bool,
        motion: SharedElementMotion,
    ) {
        let offscreen = tile_rect.is_none();
        let to = tile_rect.unwrap_or_else(|| scaled_rect(canvas_rect, motion.grid_scale));
        self.state = SwitchState::Scrubbing {
            key,
            from: canvas_rect,
            to,
            progress: progress.clamp(0.0, 1.0),
            reduced_motion,
            offscreen,
        };
    }

    pub fn commit_scrub(&mut self, now_ns: u64, motion: SharedElementMotion) {
        if let SwitchState::Scrubbing { key, to, progress, reduced_motion, offscreen, .. } = self.state {
            let live = self.sample(now_ns, motion);
            self.state = SwitchState::Closing {
                key,
                from: live.hero_rect.unwrap_or(to),
                to,
                from_radius: live.hero_radius,
                from_progress: live.hero_progress,
                start_ns: now_ns,
                start_progress: progress.clamp(0.0, 1.0),
                reduced_motion,
                offscreen,
            };
        }
    }

    pub fn cancel_scrub(&mut self, now_ns: u64, motion: SharedElementMotion) {
        if let SwitchState::Scrubbing { key, from: canvas_rect, progress, reduced_motion, offscreen, .. } = self.state {
            let live = self.sample(now_ns, motion);
            self.state = SwitchState::Opening {
                key,
                from: live.hero_rect.unwrap_or(canvas_rect),
                to: canvas_rect,
                from_radius: live.hero_radius,
                from_progress: live.hero_progress,
                start_ns: now_ns,
                start_progress: (1.0 - progress).clamp(0.0, 1.0),
                stand_in_ready_ns: Some(now_ns),
                reduced_motion,
                offscreen,
            };
        }
    }

    pub fn retarget(
        &mut self,
        tile_rect: Option<Rect>,
        canvas_rect: Rect,
        motion: SharedElementMotion,
    ) {
        match &mut self.state {
            SwitchState::Settled(_) => {}
            SwitchState::Opening { from, to, offscreen, .. } => {
                *to = canvas_rect;
                match tile_rect {
                    Some(rect) => {
                        *from = rect;
                        *offscreen = false;
                    }
                    None => {
                        *from = scaled_rect(canvas_rect, motion.grid_scale);
                        *offscreen = true;
                    }
                }
            }
            SwitchState::Closing { from, to, offscreen, .. }
            | SwitchState::Scrubbing { from, to, offscreen, .. } => {
                *from = canvas_rect;
                match tile_rect {
                    Some(rect) => {
                        *to = rect;
                        *offscreen = false;
                    }
                    None => {
                        *to = scaled_rect(canvas_rect, motion.grid_scale);
                        *offscreen = true;
                    }
                }
            }
        }
    }

    pub fn note_primary_ready(&mut self, now_ns: u64) {
        if let SwitchState::Opening { stand_in_ready_ns, .. } = &mut self.state
            && stand_in_ready_ns.is_none()
        {
            *stand_in_ready_ns = Some(now_ns);
        }
    }

    pub fn snap_for_input(&mut self) -> bool {
        match self.state {
            SwitchState::Opening { .. } => {
                self.state = SwitchState::Settled(ScreenTarget::Primary);
                true
            }
            SwitchState::Closing { .. } | SwitchState::Scrubbing { .. } => {
                self.state = SwitchState::Settled(ScreenTarget::Secondary);
                true
            }
            SwitchState::Settled(_) => false,
        }
    }

    pub fn advance(&mut self, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        let sample = self.sample(now_ns, motion);
        if !sample.active && !matches!(self.state, SwitchState::Settled(_)) {
            self.state = SwitchState::Settled(sample.target);
        }
        sample
    }

    pub fn sample(&self, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        match self.state {
            SwitchState::Settled(target) => ScreenSwitchSample::settled(target),
            SwitchState::Opening {
                key,
                from,
                to,
                from_radius,
                from_progress,
                start_ns,
                start_progress,
                stand_in_ready_ns,
                reduced_motion,
                offscreen,
            } => {
                if reduced_motion {
                    let duration_ns = dur_ns(motion.reduced_fade);
                    let linear = progress_from(start_progress, now_ns.saturating_sub(start_ns), duration_ns);
                    let done = linear >= 1.0 && stand_in_ready_ns.is_some();
                    if done {
                        return ScreenSwitchSample::settled(ScreenTarget::Primary);
                    }
                    let out_t = motion.curve.sample((linear / 0.45).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                    let in_t = motion.curve.sample(((linear - 0.55) / 0.45).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                    let secondary_opacity = (1.0 - out_t).clamp(0.0, 1.0);
                    let primary_chrome_opacity = in_t;
                    return ScreenSwitchSample {
                        active: true,
                        target: ScreenTarget::Primary,
                        hero_key: Some(key),
                        hero_rect: None,
                        hero_radius: 0.0,
                        hero_opacity: 0.0,
                        hero_progress: 0.0,
                        secondary_opacity,
                        secondary_scale: 1.0,
                        primary_chrome_opacity,
                        primary_chrome_scale: 1.0,
                        show_secondary: secondary_opacity > 0.0,
                        show_primary: primary_chrome_opacity > 0.0,
                        hide_live_canvas: stand_in_ready_ns.is_none() || secondary_opacity > 0.0,
                    };
                }

                let open_ns = dur_ns(motion.open);
                let elapsed_ns = now_ns.saturating_sub(start_ns);
                let linear = progress_from(start_progress, elapsed_ns, open_ns);
                let travel_ns = remaining_ns(open_ns, start_progress).max(1);
                let hero_linear = fraction(elapsed_ns, travel_ns);
                let hero_eased = motion.curve.sample(hero_linear).clamp(0.0, 1.0);

                let effective_elapsed_ns = (linear * open_ns as f32) as u64;
                let grid_out_ns = dur_ns(motion.grid_out);
                let grid_t = motion.curve.sample(fraction(effective_elapsed_ns, grid_out_ns)).clamp(0.0, 1.0);
                let secondary_opacity = (1.0 - grid_t).clamp(0.0, 1.0);

                let chrome_delay_ns = dur_ns(motion.chrome_in_delay);
                let chrome_in_ns = dur_ns(motion.chrome_in);
                let chrome_t = if effective_elapsed_ns <= chrome_delay_ns {
                    0.0
                } else {
                    motion
                        .curve
                        .sample(fraction(effective_elapsed_ns.saturating_sub(chrome_delay_ns), chrome_in_ns))
                        .clamp(0.0, 1.0)
                };

                let travel_end_ns = start_ns.saturating_add(travel_ns);
                let (hero_opacity, hide_live_canvas, finished) = if hero_linear < 1.0 {
                    (if offscreen { hero_eased } else { 1.0 }, true, false)
                } else if let Some(ready_ns) = stand_in_ready_ns {
                    if ready_ns <= travel_end_ns {
                        (0.0, false, true)
                    } else {
                        let fade_ns = dur_ns(motion.stand_in_fade);
                        let fade_t = fraction(now_ns.saturating_sub(ready_ns), fade_ns);
                        ((1.0 - fade_t).clamp(0.0, 1.0), false, fade_t >= 1.0)
                    }
                } else {
                    (1.0, true, false)
                };

                if finished {
                    return ScreenSwitchSample::settled(ScreenTarget::Primary);
                }

                let hero_rect = if offscreen {
                    scaled_rect(to, lerp(motion.grid_scale, 1.0, hero_eased))
                } else {
                    lerp_rect(from, to, hero_eased)
                };
                let hero_radius = if offscreen {
                    0.0
                } else {
                    lerp(from_radius, 0.0, hero_eased)
                };

                let hero_progress = lerp(from_progress, 0.0, hero_eased).clamp(0.0, 1.0);

                ScreenSwitchSample {
                    active: true,
                    target: ScreenTarget::Primary,
                    hero_key: Some(key),
                    hero_rect: Some(hero_rect),
                    hero_radius,
                    hero_opacity,
                    hero_progress,
                    secondary_opacity,
                    secondary_scale: lerp(1.0, motion.grid_scale, grid_t),
                    primary_chrome_opacity: chrome_t,
                    primary_chrome_scale: lerp(motion.chrome_scale, 1.0, chrome_t),
                    show_secondary: secondary_opacity > 0.0,
                    show_primary: chrome_t > 0.0,
                    hide_live_canvas,
                }
            }
            SwitchState::Closing {
                key,
                from,
                to,
                from_radius,
                from_progress,
                start_ns,
                start_progress,
                reduced_motion,
                offscreen,
            } => {
                let duration_ns = dur_ns(if reduced_motion { motion.reduced_fade } else { motion.close });
                let elapsed_ns = now_ns.saturating_sub(start_ns);
                let linear = progress_from(start_progress, elapsed_ns, duration_ns);
                let travel_ns = remaining_ns(duration_ns, start_progress).max(1);
                let hero_linear = fraction(elapsed_ns, travel_ns);
                if hero_linear >= 1.0 {
                    return ScreenSwitchSample::settled(ScreenTarget::Secondary);
                }
                Self::sample_close(ClosePose {
                    key,
                    from,
                    to,
                    from_radius,
                    from_progress,
                    linear,
                    hero_linear,
                    reduced_motion,
                    offscreen,
                    motion,
                })
            }
            SwitchState::Scrubbing { key, from, to, progress, reduced_motion, offscreen } => {
                let p = progress.clamp(0.0, 1.0);
                Self::sample_close(ClosePose {
                    key,
                    from,
                    to,
                    from_radius: 0.0,
                    from_progress: 0.0,
                    linear: p,
                    hero_linear: p,
                    reduced_motion,
                    offscreen,
                    motion,
                })
            }
        }
    }

    fn sample_close(pose: ClosePose) -> ScreenSwitchSample {
        let ClosePose {
            key,
            from,
            to,
            from_radius,
            from_progress,
            linear,
            hero_linear,
            reduced_motion,
            offscreen,
            motion,
        } = pose;
        let hero_eased = motion.curve.sample(hero_linear).clamp(0.0, 1.0);
        if reduced_motion {
            let out_t = motion.curve.sample((linear / 0.45).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let in_t = motion.curve.sample(((linear - 0.55) / 0.45).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let primary_chrome_opacity = (1.0 - out_t).clamp(0.0, 1.0);
            let secondary_opacity = in_t;
            return ScreenSwitchSample {
                active: true,
                target: ScreenTarget::Secondary,
                hero_key: Some(key),
                hero_rect: None,
                hero_radius: 0.0,
                hero_opacity: 0.0,
                hero_progress: 1.0,
                secondary_opacity,
                secondary_scale: 1.0,
                primary_chrome_opacity,
                primary_chrome_scale: 1.0,
                show_secondary: secondary_opacity > 0.0,
                show_primary: primary_chrome_opacity > 0.0,
                hide_live_canvas: true,
            };
        }

        let close_ns = dur_ns(motion.close);
        let effective_elapsed_ns = (linear * close_ns as f32) as u64;
        let chrome_out_ns = dur_ns(motion.chrome_out);
        let chrome_t = motion.curve.sample(fraction(effective_elapsed_ns, chrome_out_ns)).clamp(0.0, 1.0);
        let primary_chrome_opacity = (1.0 - chrome_t).clamp(0.0, 1.0);

        let grid_delay_ns = dur_ns(motion.grid_in_delay);
        let grid_in_ns = dur_ns(motion.grid_in);
        let grid_t = if effective_elapsed_ns <= grid_delay_ns {
            0.0
        } else {
            motion
                .curve
                .sample(fraction(effective_elapsed_ns.saturating_sub(grid_delay_ns), grid_in_ns))
                .clamp(0.0, 1.0)
        };

        let (hero_rect, hero_radius, hero_opacity) = if offscreen {
            (scaled_rect(from, lerp(1.0, motion.grid_scale, hero_eased)), 0.0, (1.0 - hero_eased).clamp(0.0, 1.0))
        } else {
            (lerp_rect(from, to, hero_eased), lerp(from_radius, motion.corner_radius, hero_eased), 1.0)
        };

        ScreenSwitchSample {
            active: true,
            target: ScreenTarget::Secondary,
            hero_key: Some(key),
            hero_rect: Some(hero_rect),
            hero_radius,
            hero_opacity,
            hero_progress: lerp(from_progress, 1.0, hero_eased).clamp(0.0, 1.0),
            secondary_opacity: grid_t,
            secondary_scale: lerp(motion.grid_scale, 1.0, grid_t),
            primary_chrome_opacity,
            primary_chrome_scale: 1.0,
            show_secondary: grid_t > 0.0,
            show_primary: primary_chrome_opacity > 0.0,
            hide_live_canvas: true,
        }
    }

    fn open_linear_progress(&self, now_ns: u64, motion: SharedElementMotion) -> f32 {
        match self.state {
            SwitchState::Opening { start_ns, start_progress, reduced_motion, .. } => {
                let dur = dur_ns(if reduced_motion { motion.reduced_fade } else { motion.open });
                progress_from(start_progress, now_ns.saturating_sub(start_ns), dur)
            }
            _ => 0.0,
        }
    }

    fn close_linear_progress(&self, now_ns: u64, motion: SharedElementMotion) -> f32 {
        match self.state {
            SwitchState::Closing { start_ns, start_progress, reduced_motion, .. } => {
                let dur = dur_ns(if reduced_motion { motion.reduced_fade } else { motion.close });
                progress_from(start_progress, now_ns.saturating_sub(start_ns), dur)
            }
            _ => 0.0,
        }
    }
}

#[derive(Clone, Copy)]
struct ClosePose {
    key: u64,
    from: Rect,
    to: Rect,
    from_radius: f32,
    from_progress: f32,
    linear: f32,
    hero_linear: f32,
    reduced_motion: bool,
    offscreen: bool,
    motion: SharedElementMotion,
}

fn dur_ns(dur: std::time::Duration) -> u64 {
    dur.as_nanos().min(u64::MAX as u128).max(1) as u64
}

fn remaining_ns(total_ns: u64, start_progress: f32) -> u64 {
    ((1.0 - start_progress.clamp(0.0, 1.0)) * total_ns as f32).round() as u64
}

fn fraction(elapsed_ns: u64, total_ns: u64) -> f32 {
    if total_ns == 0 {
        1.0
    } else {
        (elapsed_ns as f32 / total_ns as f32).clamp(0.0, 1.0)
    }
}

fn progress_from(start_progress: f32, elapsed_ns: u64, total_ns: u64) -> f32 {
    let start = start_progress.clamp(0.0, 1.0);
    if total_ns == 0 {
        return 1.0;
    }
    (start + elapsed_ns as f32 / total_ns as f32).clamp(0.0, 1.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::new(
        lerp(a.x, b.x, t),
        lerp(a.y, b.y, t),
        lerp(a.width, b.width, t),
        lerp(a.height, b.height, t),
    )
}

fn scaled_rect(rect: Rect, scale: f32) -> Rect {
    let w = rect.width * scale;
    let h = rect.height * scale;
    Rect::new(rect.x + (rect.width - w) * 0.5, rect.y + (rect.height - h) * 0.5, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::MotionTokens;

    #[test]
    fn shared_element_open_holds_stand_in_until_ready_and_has_zero_overshoot() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
        sw.begin_open(7, Some(tile), canvas, false, 1_000_000, motion);

        let mut prev_w = tile.width;
        for step in 0..=24 {
            let s = sw.advance(1_000_000 + step * 10_000_000, motion);
            assert!(
                !(s.show_primary && s.show_secondary),
                "step {step}: primary and secondary chrome must never overlap"
            );
            assert!(s.hide_live_canvas, "step {step}: live canvas stays hidden until ready");
            let rect = s.hero_rect.unwrap();
            assert!(rect.width >= prev_w - 0.001 && rect.width <= canvas.width + 0.001);
            prev_w = rect.width;
        }
        let at_50 = sw.sample(1_000_000 + 50_000_000, motion);
        assert!(at_50.show_secondary && !at_50.show_primary);
        let at_110 = sw.sample(1_000_000 + 110_000_000, motion);
        assert!(!at_110.show_secondary && !at_110.show_primary);
        let at_180 = sw.sample(1_000_000 + 180_000_000, motion);
        assert!(!at_180.show_secondary && at_180.show_primary);

        let held = sw.advance(1_000_000 + 300_000_000, motion);
        assert!(held.active, "hero stays pinned until primary canvas presents");
        assert!(held.hide_live_canvas);
        assert_eq!(held.hero_rect, Some(canvas));
        assert_eq!(held.hero_opacity, 1.0);

        sw.note_primary_ready(1_000_000 + 300_000_000);
        let mid_fade = sw.advance(1_000_000 + 340_000_000, motion);
        assert!(mid_fade.active && !mid_fade.hide_live_canvas && mid_fade.hero_opacity > 0.4 && mid_fade.hero_opacity < 0.6);

        let done = sw.advance(1_000_000 + 380_000_000, motion);
        assert!(!done.active);
        assert!(!done.hide_live_canvas);
        assert_eq!(done.target, ScreenTarget::Primary);

        let mut fast = ScreenSwitch::new(ScreenTarget::Secondary);
        fast.begin_open(8, Some(tile), canvas, false, 1_000_000, motion);
        fast.note_primary_ready(1_000_000 + 80_000_000);
        let mid_fast = fast.advance(1_000_000 + 120_000_000, motion);
        assert!(mid_fast.hide_live_canvas, "live canvas stays hidden even if ready early");
        let landed = fast.advance(1_000_000 + 240_000_000, motion);
        assert!(!landed.active && !landed.hide_live_canvas, "already-ready canvas swaps in a single frame on landing");
    }

    #[test]
    fn shared_element_close_sequences_chrome_and_hides_live_canvas_immediately() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = ScreenSwitch::new(ScreenTarget::Primary);
        sw.begin_close(11, canvas, Some(tile), false, 0, motion);

        for step in 0..24 {
            let s = sw.sample(step * 10_000_000, motion);
            assert!(
                !(s.show_primary && s.show_secondary),
                "step {step}: close must never overlap canvas and gallery chrome"
            );
            assert!(s.hide_live_canvas, "step {step}: live canvas must stay hidden once hero takes over");
        }
        let at_40 = sw.sample(40_000_000, motion);
        assert!(at_40.show_primary && !at_40.show_secondary);
        let at_110 = sw.sample(110_000_000, motion);
        assert!(!at_110.show_primary && !at_110.show_secondary);
        let at_180 = sw.sample(180_000_000, motion);
        assert!(!at_180.show_primary && at_180.show_secondary);

        assert!(sw.snap_for_input());
        assert!(!sw.is_animating());
        assert_eq!(sw.target(), ScreenTarget::Secondary);
    }

    #[test]
    fn shared_element_reverses_continuously_mid_flight_and_retargets_on_rotation() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
        sw.begin_open(9, Some(tile), canvas, false, 0, motion);
        let mid_open = sw.sample(110_000_000, motion);
        let live_rect = mid_open.hero_rect.unwrap();

        sw.begin_close(9, canvas, Some(tile), false, 110_000_000, motion);
        let at_reverse = sw.sample(110_000_000, motion);
        assert!((at_reverse.hero_rect.unwrap().width - live_rect.width).abs() < 2.0);
        assert!(
            (at_reverse.hero_progress - mid_open.hero_progress).abs() < 1e-4,
            "reversing mid-flight must keep hero_progress continuous"
        );

        let rotated_canvas = Rect::new(0.0, 0.0, 900.0, 1200.0);
        let rotated_tile = Rect::new(20.0, 120.0, 160.0, 120.0);
        sw.retarget(Some(rotated_tile), rotated_canvas, motion);
        let after_rotate = sw.sample(150_000_000, motion);
        assert!(after_rotate.active);

        let settled = sw.advance(400_000_000, motion);
        assert!(!settled.active);
        assert_eq!(settled.target, ScreenTarget::Secondary);
    }

    #[test]
    fn shared_element_scrub_and_reduced_motion_behave_cleanly() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = ScreenSwitch::new(ScreenTarget::Primary);

        sw.scrub_close(5, canvas, Some(tile), 0.5, false, motion);
        assert!(sw.is_scrubbing());
        let scrubbed = sw.sample(0, motion);
        assert!(scrubbed.active && scrubbed.hero_rect.unwrap().width < canvas.width && scrubbed.hero_rect.unwrap().width > tile.width);
        sw.cancel_scrub(10_000_000, motion);
        assert_eq!(sw.target(), ScreenTarget::Primary);
        sw.snap_for_input();
        assert!(!sw.is_animating());

        let mut reduced = ScreenSwitch::new(ScreenTarget::Secondary);
        reduced.begin_open(5, Some(tile), canvas, true, 0, motion);
        let mid = reduced.sample(70_000_000, motion);
        assert!(mid.hero_rect.is_none());
        assert_eq!(mid.secondary_scale, 1.0);
        assert_eq!(mid.primary_chrome_scale, 1.0);
        reduced.note_primary_ready(0);
        assert!(!reduced.advance(140_000_000, motion).active);
    }
}
