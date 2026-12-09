use ctk_scene::Rect;

use crate::anim::SPRING_EPSILON;
use crate::style::SharedElementMotion;

const MAX_SCRUB_VELOCITY: f32 = 20.0;
const CHROME_FADE_LOW: f32 = 0.45;
const CHROME_FADE_HIGH: f32 = 0.55;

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


#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrubSample {
    pub progress: f32,
    pub now_ns: u64,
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
        tile: Rect,
        canvas: Rect,
        start_p: f32,
        start_v: f32,
        start_ns: u64,
        stand_in_ready_ns: Option<u64>,
        reduced_motion: bool,
        offscreen: bool,
    },
    Closing {
        key: u64,
        tile: Rect,
        canvas: Rect,
        start_p: f32,
        start_v: f32,
        start_ns: u64,
        reduced_motion: bool,
        offscreen: bool,
    },
    Scrubbing {
        key: u64,
        tile: Rect,
        canvas: Rect,
        p: f32,
        velocity: f32,
        last_ns: Option<u64>,
        reduced_motion: bool,
        offscreen: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Glide {
    from: Rect,
    start_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenSwitch {
    state: SwitchState,
    glide: Option<Glide>,
}

impl Default for ScreenSwitch {
    fn default() -> Self {
        Self::new(ScreenTarget::Primary)
    }
}

impl ScreenSwitch {
    pub const fn new(initial: ScreenTarget) -> Self {
        Self { state: SwitchState::Settled(initial), glide: None }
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
        self.glide = None;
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
        let tile = tile_rect.unwrap_or_else(|| scaled_rect(canvas_rect, motion.grid_scale));
        let (start_p, start_v) = match self.state {
            SwitchState::Closing { key: prev_key, .. }
            | SwitchState::Scrubbing { key: prev_key, .. }
                if prev_key == key =>
            {
                self.live_motion_state(now_ns, motion)
            }
            _ => (0.0, 0.0),
        };
        self.glide = None;
        self.state = SwitchState::Opening {
            key,
            tile,
            canvas: canvas_rect,
            start_p: start_p.clamp(0.0, 1.0),
            start_v: if reduced_motion { 0.0 } else { start_v },
            start_ns: now_ns,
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
        let tile = tile_rect.unwrap_or_else(|| scaled_rect(canvas_rect, motion.grid_scale));
        let (start_p, start_v) = match self.state {
            SwitchState::Opening { key: prev_key, .. } if prev_key == key => {
                self.live_motion_state(now_ns, motion)
            }
            SwitchState::Scrubbing { .. } => self.live_motion_state(now_ns, motion),
            _ => (1.0, 0.0),
        };
        self.glide = None;
        self.state = SwitchState::Closing {
            key,
            tile,
            canvas: canvas_rect,
            start_p: start_p.clamp(0.0, 1.0),
            start_v: if reduced_motion { 0.0 } else { start_v },
            start_ns: now_ns,
            reduced_motion,
            offscreen,
        };
    }

    pub fn scrub_close(
        &mut self,
        key: u64,
        canvas_rect: Rect,
        tile_rect: Option<Rect>,
        sample: ScrubSample,
        reduced_motion: bool,
        motion: SharedElementMotion,
    ) {
        let ScrubSample { progress, now_ns } = sample;
        let offscreen = tile_rect.is_none();
        let tile = tile_rect.unwrap_or_else(|| scaled_rect(canvas_rect, motion.grid_scale));
        let next_p = (1.0 - progress.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let velocity = match self.state {
            SwitchState::Scrubbing {
                key: prev_key,
                p: prev_p,
                velocity: prev_v,
                last_ns: Some(prev_ns),
                ..
            } if prev_key == key => {
                let dt_ns = now_ns.saturating_sub(prev_ns);
                if dt_ns > 0 {
                    let dt = dt_ns as f32 * 1e-9;
                    ((next_p - prev_p) / dt).clamp(-MAX_SCRUB_VELOCITY, MAX_SCRUB_VELOCITY)
                } else {
                    prev_v
                }
            }
            _ => 0.0,
        };
        self.state = SwitchState::Scrubbing {
            key,
            tile,
            canvas: canvas_rect,
            p: next_p,
            velocity,
            last_ns: Some(now_ns),
            reduced_motion,
            offscreen,
        };
    }

    pub fn commit_scrub(&mut self, now_ns: u64, _motion: SharedElementMotion) {
        if let SwitchState::Scrubbing {
            key,
            tile,
            canvas,
            p,
            velocity,
            reduced_motion,
            offscreen,
            ..
        } = self.state
        {
            self.state = SwitchState::Closing {
                key,
                tile,
                canvas,
                start_p: p.clamp(0.0, 1.0),
                start_v: if reduced_motion { 0.0 } else { velocity },
                start_ns: now_ns,
                reduced_motion,
                offscreen,
            };
        }
    }

    pub fn cancel_scrub(&mut self, now_ns: u64, _motion: SharedElementMotion) {
        if let SwitchState::Scrubbing {
            key,
            tile,
            canvas,
            p,
            velocity,
            reduced_motion,
            offscreen,
            ..
        } = self.state
        {
            self.state = SwitchState::Opening {
                key,
                tile,
                canvas,
                start_p: p.clamp(0.0, 1.0),
                start_v: if reduced_motion { 0.0 } else { velocity },
                start_ns: now_ns,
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
        now_ns: u64,
        motion: SharedElementMotion,
    ) {
        let from = self.sample(now_ns, motion).hero_rect;
        let moved = match &mut self.state {
            SwitchState::Settled(_) => false,
            SwitchState::Opening { tile, canvas, offscreen, .. }
            | SwitchState::Closing { tile, canvas, offscreen, .. }
            | SwitchState::Scrubbing { tile, canvas, offscreen, .. } => {
                let (previous_tile, previous_canvas) = (*tile, *canvas);
                *canvas = canvas_rect;
                match tile_rect {
                    Some(rect) => {
                        *tile = rect;
                        *offscreen = false;
                    }
                    None => {
                        *tile = scaled_rect(canvas_rect, motion.grid_scale);
                        *offscreen = true;
                    }
                }
                previous_tile != *tile || previous_canvas != *canvas
            }
        };
        if moved && let Some(from) = from {
            self.glide = Some(Glide { from, start_ns: now_ns });
        }
    }

    pub fn retarget_open_canvas(&mut self, canvas_rect: Rect, now_ns: u64, motion: SharedElementMotion) {
        let from = self.sample(now_ns, motion).hero_rect;
        let SwitchState::Opening { canvas, .. } = &mut self.state else { return };
        if *canvas == canvas_rect {
            return;
        }
        *canvas = canvas_rect;
        if let Some(from) = from {
            self.glide = Some(Glide { from, start_ns: now_ns });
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
        self.glide = None;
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
            self.glide = None;
        }
        sample
    }

    pub fn sample(&self, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        let mut sample = self.sample_at_target(now_ns, motion);
        if let (Some(glide), Some(rect)) = (self.glide, sample.hero_rect) {
            let elapsed_ns = now_ns.saturating_sub(glide.start_ns);
            let t = motion.curve.sample(fraction(elapsed_ns, dur_ns(motion.retarget_glide)));
            sample.hero_rect = Some(lerp_rect(glide.from, rect, t));
        }
        sample
    }

    fn sample_at_target(&self, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        match self.state {
            SwitchState::Settled(target) => ScreenSwitchSample::settled(target),
            SwitchState::Opening {
                key,
                tile,
                canvas,
                start_p,
                start_v,
                start_ns,
                stand_in_ready_ns,
                reduced_motion,
                offscreen,
            } => {
                if reduced_motion {
                    let duration_ns = dur_ns(motion.reduced_fade);
                    let linear = progress_from(start_p, now_ns.saturating_sub(start_ns), duration_ns);
                    let done = linear >= 1.0 && stand_in_ready_ns.is_some();
                    if done {
                        return ScreenSwitchSample::settled(ScreenTarget::Primary);
                    }
                    let (secondary_opacity, primary_chrome_opacity) =
                        reduced_opacities(linear, motion);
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

                let elapsed_ns = now_ns.saturating_sub(start_ns);
                let (p, travel_done, travel_end_ns) =
                    evaluate_spring(start_p, start_v, 1.0, start_ns, elapsed_ns, motion);

                let glide_end_ns = self.glide.map(|glide| glide.start_ns.saturating_add(dur_ns(motion.retarget_glide)));
                let stand_in_ready_ns = stand_in_ready_ns.map(|ready_ns| ready_ns.max(glide_end_ns.unwrap_or(0)));
                let (hero_opacity, hide_live_canvas, finished) = if !travel_done {
                    (if offscreen { p } else { 1.0 }, true, false)
                } else if let Some(ready_ns) = stand_in_ready_ns {
                    if ready_ns <= travel_end_ns {
                        (0.0, false, true)
                    } else {
                        let fade_ns = dur_ns(motion.stand_in_fade);
                        let fade_t = fraction(now_ns.saturating_sub(ready_ns), fade_ns);
                        ((1.0 - fade_t).clamp(0.0, 1.0), now_ns < ready_ns, fade_t >= 1.0)
                    }
                } else {
                    (1.0, true, false)
                };

                if finished {
                    return ScreenSwitchSample::settled(ScreenTarget::Primary);
                }

                let (secondary_opacity, primary_chrome_opacity) = chrome_opacities(p);
                let hero_rect = if offscreen {
                    scaled_rect(canvas, lerp(motion.grid_scale, 1.0, p))
                } else {
                    lerp_rect(tile, canvas, p)
                };
                let hero_radius = if offscreen {
                    0.0
                } else {
                    lerp(motion.corner_radius, 0.0, p)
                };

                ScreenSwitchSample {
                    active: true,
                    target: ScreenTarget::Primary,
                    hero_key: Some(key),
                    hero_rect: Some(hero_rect),
                    hero_radius,
                    hero_opacity,
                    hero_progress: (1.0 - p).clamp(0.0, 1.0),
                    secondary_opacity,
                    secondary_scale: lerp(motion.grid_scale, 1.0, secondary_opacity),
                    primary_chrome_opacity,
                    primary_chrome_scale: lerp(motion.chrome_scale, 1.0, primary_chrome_opacity),
                    show_secondary: secondary_opacity > 0.0,
                    show_primary: primary_chrome_opacity > 0.0,
                    hide_live_canvas,
                }
            }
            SwitchState::Closing {
                key,
                tile,
                canvas,
                start_p,
                start_v,
                start_ns,
                reduced_motion,
                offscreen,
            } => {
                if reduced_motion {
                    let duration_ns = dur_ns(motion.reduced_fade);
                    let elapsed_ns = now_ns.saturating_sub(start_ns);
                    let close_linear = progress_from(1.0 - start_p, elapsed_ns, duration_ns);
                    if close_linear >= 1.0 {
                        return ScreenSwitchSample::settled(ScreenTarget::Secondary);
                    }
                    let p = (1.0 - close_linear).clamp(0.0, 1.0);
                    return Self::sample_close_pose(key, tile, canvas, p, true, offscreen, motion);
                }

                let elapsed_ns = now_ns.saturating_sub(start_ns);
                let (p, travel_done, _) =
                    evaluate_spring(start_p, start_v, 0.0, start_ns, elapsed_ns, motion);
                if travel_done {
                    return ScreenSwitchSample::settled(ScreenTarget::Secondary);
                }
                Self::sample_close_pose(key, tile, canvas, p, false, offscreen, motion)
            }
            SwitchState::Scrubbing {
                key,
                tile,
                canvas,
                p,
                reduced_motion,
                offscreen,
                ..
            } => Self::sample_close_pose(key, tile, canvas, p.clamp(0.0, 1.0), reduced_motion, offscreen, motion),
        }
    }

    fn live_motion_state(&self, now_ns: u64, motion: SharedElementMotion) -> (f32, f32) {
        match self.state {
            SwitchState::Settled(ScreenTarget::Primary) => (1.0, 0.0),
            SwitchState::Settled(ScreenTarget::Secondary) => (0.0, 0.0),
            SwitchState::Scrubbing { p, velocity, reduced_motion, .. } => {
                (p.clamp(0.0, 1.0), if reduced_motion { 0.0 } else { velocity })
            }
            SwitchState::Opening { start_p, start_v, start_ns, reduced_motion, .. } => {
                if reduced_motion {
                    let linear = progress_from(start_p, now_ns.saturating_sub(start_ns), dur_ns(motion.reduced_fade));
                    return (linear, 0.0);
                }
                spring_live_state(start_p, start_v, 1.0, now_ns.saturating_sub(start_ns), motion)
            }
            SwitchState::Closing { start_p, start_v, start_ns, reduced_motion, .. } => {
                if reduced_motion {
                    let close_linear = progress_from(1.0 - start_p, now_ns.saturating_sub(start_ns), dur_ns(motion.reduced_fade));
                    return ((1.0 - close_linear).clamp(0.0, 1.0), 0.0);
                }
                spring_live_state(start_p, start_v, 0.0, now_ns.saturating_sub(start_ns), motion)
            }
        }
    }

    fn sample_close_pose(
        key: u64,
        tile: Rect,
        canvas: Rect,
        p: f32,
        reduced_motion: bool,
        offscreen: bool,
        motion: SharedElementMotion,
    ) -> ScreenSwitchSample {
        if reduced_motion {
            let (secondary_opacity, primary_chrome_opacity) = reduced_opacities(p, motion);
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

        let (secondary_opacity, primary_chrome_opacity) = chrome_opacities(p);
        let (hero_rect, hero_radius, hero_opacity) = if offscreen {
            (scaled_rect(canvas, lerp(motion.grid_scale, 1.0, p)), 0.0, p)
        } else {
            (lerp_rect(tile, canvas, p), lerp(motion.corner_radius, 0.0, p), 1.0)
        };

        ScreenSwitchSample {
            active: true,
            target: ScreenTarget::Secondary,
            hero_key: Some(key),
            hero_rect: Some(hero_rect),
            hero_radius,
            hero_opacity,
            hero_progress: (1.0 - p).clamp(0.0, 1.0),
            secondary_opacity,
            secondary_scale: lerp(motion.grid_scale, 1.0, secondary_opacity),
            primary_chrome_opacity,
            primary_chrome_scale: 1.0,
            show_secondary: secondary_opacity > 0.0,
            show_primary: primary_chrome_opacity > 0.0,
            hide_live_canvas: true,
        }
    }
}

fn evaluate_spring(
    start_p: f32,
    start_v: f32,
    target_p: f32,
    start_ns: u64,
    elapsed_ns: u64,
    motion: SharedElementMotion,
) -> (f32, bool, u64) {
    let curve = motion.spring.curve();
    let d0 = start_p - target_p;
    let settle_s = curve.spring_settle_from(d0, start_v, SPRING_EPSILON).unwrap_or(0.0);
    let settle_ns = (settle_s.max(0.0) * 1e9).ceil() as u64;
    let travel_end_ns = start_ns.saturating_add(settle_ns);
    if elapsed_ns >= settle_ns {
        return (target_p, true, travel_end_ns);
    }
    let seconds = elapsed_ns as f32 * 1e-9;
    let (d, _) = curve.spring_state(d0, start_v, seconds).unwrap_or((0.0, 0.0));
    ((target_p + d).clamp(0.0, 1.0), false, travel_end_ns)
}

fn spring_live_state(
    start_p: f32,
    start_v: f32,
    target_p: f32,
    elapsed_ns: u64,
    motion: SharedElementMotion,
) -> (f32, f32) {
    let curve = motion.spring.curve();
    let d0 = start_p - target_p;
    let settle_s = curve.spring_settle_from(d0, start_v, SPRING_EPSILON).unwrap_or(0.0);
    let settle_ns = (settle_s.max(0.0) * 1e9).ceil() as u64;
    if elapsed_ns >= settle_ns {
        return (target_p, 0.0);
    }
    let seconds = elapsed_ns as f32 * 1e-9;
    let (d, v) = curve.spring_state(d0, start_v, seconds).unwrap_or((0.0, 0.0));
    ((target_p + d).clamp(0.0, 1.0), v)
}

fn chrome_opacities(p: f32) -> (f32, f32) {
    let secondary = ((CHROME_FADE_LOW - p) / CHROME_FADE_LOW).clamp(0.0, 1.0);
    let primary = ((p - CHROME_FADE_HIGH) / (1.0 - CHROME_FADE_HIGH)).clamp(0.0, 1.0);
    (secondary, primary)
}

fn reduced_opacities(p: f32, motion: SharedElementMotion) -> (f32, f32) {
    let secondary = 1.0 - motion.curve.sample((p / CHROME_FADE_LOW).clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let primary = motion.curve.sample(((p - CHROME_FADE_HIGH) / (1.0 - CHROME_FADE_HIGH)).clamp(0.0, 1.0)).clamp(0.0, 1.0);
    (secondary.clamp(0.0, 1.0), primary.clamp(0.0, 1.0))
}

fn dur_ns(dur: std::time::Duration) -> u64 {
    dur.as_nanos().min(u64::MAX as u128).max(1) as u64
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
        for step in 0..=52 {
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
        let at_95 = sw.sample(1_000_000 + 95_000_000, motion);
        assert!(!at_95.show_secondary && !at_95.show_primary);
        let at_180 = sw.sample(1_000_000 + 180_000_000, motion);
        assert!(!at_180.show_secondary && at_180.show_primary);

        let held = sw.advance(1_000_000 + 600_000_000, motion);
        assert!(held.active, "hero stays pinned until primary canvas presents");
        assert!(held.hide_live_canvas);
        assert_eq!(held.hero_rect, Some(canvas));
        assert_eq!(held.hero_opacity, 1.0);

        sw.note_primary_ready(1_000_000 + 600_000_000);
        let mid_fade = sw.advance(1_000_000 + 640_000_000, motion);
        assert!(mid_fade.active && !mid_fade.hide_live_canvas && mid_fade.hero_opacity > 0.4 && mid_fade.hero_opacity < 0.6);

        let done = sw.advance(1_000_000 + 680_000_000, motion);
        assert!(!done.active);
        assert!(!done.hide_live_canvas);
        assert_eq!(done.target, ScreenTarget::Primary);

        let mut fast = ScreenSwitch::new(ScreenTarget::Secondary);
        fast.begin_open(8, Some(tile), canvas, false, 1_000_000, motion);
        fast.note_primary_ready(1_000_000 + 80_000_000);
        let mid_fast = fast.advance(1_000_000 + 120_000_000, motion);
        assert!(mid_fast.hide_live_canvas, "live canvas stays hidden even if ready early");
        let open_ns = dur_ns(motion.open);
        let landed = fast.advance(1_000_000 + open_ns, motion);
        assert!(!landed.active && !landed.hide_live_canvas, "already-ready canvas swaps in a single frame on landing");
    }

    #[test]
    fn shared_element_close_sequences_chrome_and_has_zero_overshoot() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = ScreenSwitch::new(ScreenTarget::Primary);
        sw.begin_close(11, canvas, Some(tile), false, 0, motion);

        let mut prev_w = canvas.width;
        for step in 0..51 {
            let s = sw.sample(step * 10_000_000, motion);
            assert!(
                !(s.show_primary && s.show_secondary),
                "step {step}: close must never overlap canvas and gallery chrome"
            );
            assert!(s.hide_live_canvas, "step {step}: live canvas must stay hidden once hero takes over");
            if let Some(rect) = s.hero_rect {
                assert!(rect.width <= prev_w + 0.001 && rect.width >= tile.width - 0.001);
                prev_w = rect.width;
            }
        }
        let at_40 = sw.sample(40_000_000, motion);
        assert!(at_40.show_primary && !at_40.show_secondary);
        let at_95 = sw.sample(95_000_000, motion);
        assert!(!at_95.show_primary && !at_95.show_secondary);
        let at_180 = sw.sample(180_000_000, motion);
        assert!(!at_180.show_primary && at_180.show_secondary);

        let settled = sw.sample(dur_ns(motion.close), motion);
        assert!(!settled.active);
        assert_eq!(settled.target, ScreenTarget::Secondary);

        assert!(sw.snap_for_input());
        assert!(!sw.is_animating());
        assert_eq!(sw.target(), ScreenTarget::Secondary);
    }

    #[test]
    fn shared_element_reverses_with_velocity_continuity_and_zero_overshoot() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
        sw.begin_open(9, Some(tile), canvas, false, 0, motion);

        let rev_t = 90_000_000u64;
        let eps = 1_000_000u64;
        let before = sw.sample(rev_t - eps, motion);
        let at = sw.sample(rev_t, motion);
        let v_before = (at.hero_rect.unwrap().width - before.hero_rect.unwrap().width) / (eps as f32 * 1e-9);
        assert!(v_before > 1000.0, "opening must have strong upward velocity at reversal");

        sw.begin_close(9, canvas, Some(tile), false, rev_t, motion);
        let at_rev = sw.sample(rev_t, motion);
        assert!((at_rev.hero_rect.unwrap().width - at.hero_rect.unwrap().width).abs() < 1e-3);
        assert!((at_rev.hero_progress - at.hero_progress).abs() < 1e-5);
        assert!((at_rev.secondary_opacity - at.secondary_opacity).abs() < 1e-5);
        assert!((at_rev.primary_chrome_opacity - at.primary_chrome_opacity).abs() < 1e-5);

        let just_after = sw.sample(rev_t + eps, motion);
        let v_after = (just_after.hero_rect.unwrap().width - at_rev.hero_rect.unwrap().width) / (eps as f32 * 1e-9);
        assert!(
            v_after > 0.0 && (v_after - v_before).abs() < v_before * 0.25,
            "reversal must keep momentum continuous instead of snapping velocity: v_before={v_before}, v_after={v_after}"
        );

        let mut max_w = at_rev.hero_rect.unwrap().width;
        for step in 1..=65 {
            let s = sw.sample(rev_t + step * 10_000_000, motion);
            assert!(!(s.show_primary && s.show_secondary));
            if let Some(rect) = s.hero_rect {
                max_w = max_w.max(rect.width);
                assert!(rect.width >= tile.width - 0.01 && rect.width <= canvas.width + 0.01);
            }
        }
        assert!(max_w > at_rev.hero_rect.unwrap().width, "carried momentum should smoothly peak before turning back");
        assert!(max_w < canvas.width, "reversed spring must never overshoot canvas");

        let rotated_canvas = Rect::new(0.0, 0.0, 900.0, 1200.0);
        let rotated_tile = Rect::new(20.0, 120.0, 160.0, 120.0);
        sw.retarget(Some(rotated_tile), rotated_canvas, rev_t + 90_000_000, motion);
        let after_rotate = sw.sample(rev_t + 100_000_000, motion);
        assert!(after_rotate.active);

        let settled = sw.advance(rev_t + 700_000_000, motion);
        assert!(!settled.active);
        assert_eq!(settled.target, ScreenTarget::Secondary);
    }

    #[test]
    fn retargeting_the_open_canvas_glides_from_the_displayed_rect_and_holds_the_stand_in_until_it_lands() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let stand_in = Rect::new(100.0, 60.0, 600.0, 450.0);
        let loaded = Rect::new(20.0, 10.0, 1100.0, 825.0);
        let ready_ns = 1_000_000_000u64;
        let glide_ns = motion.retarget_glide.as_nanos() as u64;
        let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
        sw.begin_open(3, Some(tile), stand_in, false, 0, motion);
        assert_eq!(sw.sample(ready_ns, motion).hero_rect, Some(stand_in));

        sw.retarget_open_canvas(loaded, ready_ns, motion);
        sw.note_primary_ready(ready_ns);
        assert_eq!(sw.sample(ready_ns, motion).hero_rect, Some(stand_in), "the glide starts where the hero is");
        let mut previous = stand_in.width;
        for step in 1..(glide_ns / 8_000_000) {
            let sample = sw.sample(ready_ns + step * 8_000_000, motion);
            let width = sample.hero_rect.expect("hero stays up while it glides").width;
            assert!(width >= previous && width - previous <= (loaded.width - stand_in.width) * 0.5, "{previous} to {width}");
            assert!(sample.hide_live_canvas && sample.hero_opacity == 1.0, "{sample:?}");
            previous = width;
        }
        let landed = sw.sample(ready_ns + glide_ns, motion);
        assert_eq!(landed.hero_rect, Some(loaded));
        assert!(!sw.advance(ready_ns + glide_ns + dur_ns(motion.stand_in_fade), motion).active);
    }

    #[test]
    fn shared_element_scrub_carries_velocity_and_reduced_motion_unchanged() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);

        let mut fast_flick = ScreenSwitch::new(ScreenTarget::Primary);
        fast_flick.scrub_close(5, canvas, Some(tile), ScrubSample { progress: 0.2, now_ns: 10_000_000 }, false, motion);
        fast_flick.scrub_close(5, canvas, Some(tile), ScrubSample { progress: 0.5, now_ns: 26_000_000 }, false, motion);
        assert!(fast_flick.is_scrubbing());
        let scrubbed = fast_flick.sample(26_000_000, motion);
        assert!(scrubbed.active && scrubbed.hero_rect.unwrap().width < canvas.width && scrubbed.hero_rect.unwrap().width > tile.width);
        fast_flick.commit_scrub(26_000_000, motion);

        let mut static_release = ScreenSwitch::new(ScreenTarget::Primary);
        static_release.scrub_close(5, canvas, Some(tile), ScrubSample { progress: 0.5, now_ns: 26_000_000 }, false, motion);
        static_release.commit_scrub(26_000_000, motion);

        let fast_next = fast_flick.sample(26_000_000 + 30_000_000, motion).hero_rect.unwrap();
        let static_next = static_release.sample(26_000_000 + 30_000_000, motion).hero_rect.unwrap();
        assert!(
            fast_next.width < static_next.width - 20.0,
            "flick velocity toward gallery must carry into commit_scrub: fast={fast_next:?}, static={static_next:?}"
        );

        let mut cancelled = ScreenSwitch::new(ScreenTarget::Primary);
        cancelled.scrub_close(5, canvas, Some(tile), ScrubSample { progress: 0.5, now_ns: 10_000_000 }, false, motion);
        cancelled.cancel_scrub(10_000_000, motion);
        assert_eq!(cancelled.target(), ScreenTarget::Primary);
        cancelled.snap_for_input();
        assert!(!cancelled.is_animating());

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
