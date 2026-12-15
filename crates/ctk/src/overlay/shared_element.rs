use ctk_scene::Rect;

use crate::anim::SPRING_EPSILON;
use crate::style::SharedElementMotion;

const MAX_SCRUB_VELOCITY: f32 = 20.0;
const MAX_FRAME_STEP_NS: u64 = 33_333_333;
const OPEN_FIRST_FRAME_MOTION_NS: u64 = 16_666_667;
const EXTERIOR_REVEAL_START: f32 = 0.45;
const EXTERIOR_REVEAL_END: f32 = 0.98;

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
    pub backdrop_picture_opacity: f32,
    pub glass_fallback_weight: f32,
    pub hides_tile: bool,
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
    pub fn presence(&self, screen: ScreenTarget) -> crate::Presence {
        let shown = match screen {
            ScreenTarget::Primary => self.show_primary,
            ScreenTarget::Secondary => self.show_secondary,
        };
        match (shown, self.target == screen) {
            (false, _) => crate::Presence::Hidden,
            (true, false) => crate::Presence::Inert,
            (true, true) => crate::Presence::Live,
        }
    }

    pub fn glass_fallback_weight(&self) -> f32 {
        self.glass_fallback_weight
    }

    pub fn has_layout_motion(&self) -> bool {
        self.active
            && (self.target == ScreenTarget::Secondary
                || self.hide_live_canvas
                || self.show_secondary
                || self.primary_chrome_opacity < 1.0)
    }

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
                backdrop_picture_opacity: 0.0,
                glass_fallback_weight: 0.0,
                hides_tile: false,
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
                backdrop_picture_opacity: 0.0,
                glass_fallback_weight: 0.0,
                hides_tile: false,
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
struct RevealState {
    key: u64,
    canvas: Rect,
    reveal_ns: u64,
    start_glass_weight: f32,
    hero_active: bool,
    reduced_motion: bool,
}

impl RevealState {
    fn sample(self, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        let (stand_in, hero_faded) = if self.hero_active {
            let (q, faded, _) = travel(0.0, 0.0, 1.0, self.reveal_ns, now_ns, self.reduced_motion, motion);
            (if faded { 0.0 } else { fade_weights(q, self.reduced_motion, motion).0 }, faded)
        } else {
            (0.0, true)
        };
        let (glass_weight, glass_done) =
            glass_fade_down(self.start_glass_weight, now_ns.saturating_sub(self.reveal_ns), motion);
        if hero_faded && glass_done {
            ScreenSwitchSample::settled(ScreenTarget::Primary)
        } else {
            let hero_opacity = if hero_faded { 0.0 } else { stand_in };
            ScreenSwitchSample {
                active: true,
                hero_key: (!hero_faded).then_some(self.key),
                hero_rect: Some(self.canvas),
                hero_opacity,
                backdrop_picture_opacity: if glass_done { 0.0 } else { hero_opacity },
                glass_fallback_weight: glass_weight,
                hides_tile: !self.reduced_motion,
                ..ScreenSwitchSample::settled(ScreenTarget::Primary)
            }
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
        start_glass_weight: f32,
        stand_in_ready_ns: Option<u64>,
        reduced_motion: bool,
        offscreen: bool,
    },
    Revealing(RevealState),
    Closing {
        key: u64,
        tile: Rect,
        canvas: Rect,
        start_p: f32,
        start_v: f32,
        start_ns: u64,
        start_glass_weight: f32,
        awaiting_hero: bool,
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
struct FrameClock {
    motion_ns: Option<u64>,
    last_ns: Option<u64>,
    paced: bool,
    tick_pending: bool,
}

impl FrameClock {
    fn at(&self, now_ns: u64) -> u64 {
        if !self.paced {
            return now_ns;
        }
        let motion_ns = self.motion_ns.unwrap_or(now_ns);
        if !self.tick_pending {
            return motion_ns;
        }
        self.last_ns.map_or(motion_ns, |last_ns| {
            motion_ns.saturating_add(now_ns.saturating_sub(last_ns).min(MAX_FRAME_STEP_NS))
        })
    }

    fn advance(&mut self, now_ns: u64) -> u64 {
        if !self.paced {
            self.motion_ns = Some(now_ns);
            self.last_ns = Some(now_ns);
            return now_ns;
        }
        let next = self.at(now_ns);
        let first = self.last_ns.is_none();
        let ticked = std::mem::take(&mut self.tick_pending);
        if self.motion_ns.is_none() || first || ticked {
            self.motion_ns = Some(next);
            self.last_ns = Some(now_ns);
        }
        next
    }

    fn tick(&mut self) {
        self.paced = true;
        self.tick_pending = true;
    }

    fn restart(&mut self) {
        self.last_ns = None;
        self.tick_pending = false;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenSwitch {
    state: SwitchState,
    glide: Option<Glide>,
    clock: FrameClock,
}

impl Default for ScreenSwitch {
    fn default() -> Self {
        Self::new(ScreenTarget::Primary)
    }
}

impl ScreenSwitch {
    pub const fn new(initial: ScreenTarget) -> Self {
        Self { state: SwitchState::Settled(initial), glide: None, clock: FrameClock { motion_ns: None, last_ns: None, paced: false, tick_pending: false } }
    }

    pub fn target(&self) -> ScreenTarget {
        match self.state {
            SwitchState::Settled(target) => target,
            SwitchState::Opening { .. } | SwitchState::Revealing(_) => ScreenTarget::Primary,
            SwitchState::Closing { .. } | SwitchState::Scrubbing { .. } => ScreenTarget::Secondary,
        }
    }

    pub fn is_animating(&self) -> bool {
        !matches!(self.state, SwitchState::Settled(_))
    }

    pub fn has_layout_motion(&self) -> bool {
        matches!(
            self.state,
            SwitchState::Opening { .. } | SwitchState::Closing { .. } | SwitchState::Scrubbing { .. }
        )
    }

    pub fn is_scrubbing(&self) -> bool {
        matches!(self.state, SwitchState::Scrubbing { .. })
    }

    pub fn hero_key(&self) -> Option<u64> {
        match self.state {
            SwitchState::Settled(_) => None,
            SwitchState::Revealing(reveal) => reveal.hero_active.then_some(reveal.key),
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
        let now_ns = self.motion_now(now_ns);
        let current = self.sample_at(now_ns, motion);
        let offscreen = tile_rect.is_none();
        let tile = tile_rect.unwrap_or_else(|| scaled_rect(canvas_rect, motion.grid_scale));
        let (start_p, start_v, start_ns, start_glass_weight) = match self.state {
            SwitchState::Closing { key: prev_key, .. }
            | SwitchState::Scrubbing { key: prev_key, .. }
                if prev_key == key =>
            {
                let (p, v) = self.live_motion_state(now_ns, motion);
                let glass_weight = if current.show_primary { current.glass_fallback_weight } else { 1.0 };
                (p, v, now_ns, glass_weight)
            }
            _ => (0.0, 0.0, now_ns.saturating_sub(OPEN_FIRST_FRAME_MOTION_NS), 1.0),
        };
        self.glide = None;
        self.state = SwitchState::Opening {
            key,
            tile,
            canvas: canvas_rect,
            start_p: start_p.clamp(0.0, 1.0),
            start_v: if reduced_motion { 0.0 } else { start_v },
            start_ns,
            start_glass_weight: start_glass_weight.clamp(0.0, 1.0),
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
        let now_ns = self.motion_now(now_ns);
        let current = self.sample_at(now_ns, motion);
        let offscreen = tile_rect.is_none();
        let tile = tile_rect.unwrap_or_else(|| scaled_rect(canvas_rect, motion.grid_scale));
        let (start_p, start_v) = match self.state {
            SwitchState::Opening { key: prev_key, .. } if prev_key == key => {
                self.live_motion_state(now_ns, motion)
            }
            SwitchState::Scrubbing { .. } => self.live_motion_state(now_ns, motion),
            _ => (1.0, 0.0),
        };
        let start_glass_weight = if current.show_primary { current.glass_fallback_weight } else { 1.0 };
        self.glide = None;
        self.state = SwitchState::Closing {
            key,
            tile,
            canvas: canvas_rect,
            start_p: start_p.clamp(0.0, 1.0),
            start_v: if reduced_motion { 0.0 } else { start_v },
            start_ns: now_ns,
            start_glass_weight: start_glass_weight.clamp(0.0, 1.0),
            awaiting_hero: false,
            reduced_motion,
            offscreen,
        };
    }

    pub fn await_close_hero(&mut self) {
        if let SwitchState::Closing { start_p, start_v, awaiting_hero, .. } = &mut self.state
            && *start_p >= 1.0
            && *start_v == 0.0
        {
            *awaiting_hero = true;
        }
    }

    pub fn note_close_hero_ready(&mut self, now_ns: u64) {
        let now_ns = self.clock.at(now_ns);
        if let SwitchState::Closing { start_ns, awaiting_hero, .. } = &mut self.state
            && *awaiting_hero
        {
            *awaiting_hero = false;
            *start_ns = now_ns;
        }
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
            self.clock.restart();
            let now_ns = self.clock.at(now_ns);
            self.state = SwitchState::Closing {
                key,
                tile,
                canvas,
                start_p: p.clamp(0.0, 1.0),
                start_v: if reduced_motion { 0.0 } else { velocity },
                start_ns: now_ns,
                start_glass_weight: 1.0,
                awaiting_hero: false,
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
            self.clock.restart();
            let now_ns = self.clock.at(now_ns);
            self.state = SwitchState::Opening {
                key,
                tile,
                canvas,
                start_p: p.clamp(0.0, 1.0),
                start_v: if reduced_motion { 0.0 } else { velocity },
                start_ns: now_ns,
                start_glass_weight: 1.0,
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
        let now_ns = self.clock.at(now_ns);
        let from = self.sample_at(now_ns, motion).hero_rect;
        let moved = match &mut self.state {
            SwitchState::Settled(_) | SwitchState::Revealing(_) => false,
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
        let now_ns = self.clock.at(now_ns);
        let from = self.sample_at(now_ns, motion).hero_rect;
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
        let now_ns = self.clock.at(now_ns);
        if let SwitchState::Opening { stand_in_ready_ns, .. } = &mut self.state
            && stand_in_ready_ns.is_none()
        {
            *stand_in_ready_ns = Some(now_ns);
        }
    }

    pub fn snap_for_input(&mut self) -> bool {
        self.glide = None;
        match &mut self.state {
            SwitchState::Opening { .. } => {
                self.state = SwitchState::Settled(ScreenTarget::Primary);
                true
            }
            SwitchState::Revealing(reveal) => std::mem::replace(&mut reveal.hero_active, false),
            SwitchState::Closing { .. } | SwitchState::Scrubbing { .. } => {
                self.state = SwitchState::Settled(ScreenTarget::Secondary);
                true
            }
            SwitchState::Settled(_) => false,
        }
    }

    pub fn note_frame_tick(&mut self) {
        self.clock.tick();
    }

    fn motion_now(&mut self, now_ns: u64) -> u64 {
        if !self.is_animating() {
            self.clock.restart();
        }
        self.clock.at(now_ns)
    }

    fn opening_reveal(&self, now_ns: u64, motion: SharedElementMotion) -> Option<RevealState> {
        let SwitchState::Opening {
            key,
            canvas,
            start_p,
            start_v,
            start_ns,
            start_glass_weight,
            stand_in_ready_ns: Some(ready_ns),
            reduced_motion,
            ..
        } = self.state
        else {
            return None;
        };
        let (_, travel_done, travel_end_ns) =
            travel(start_p, start_v, 1.0, start_ns, now_ns, reduced_motion, motion);
        let glide_end_ns = self.glide.map(|glide| glide.start_ns.saturating_add(dur_ns(motion.retarget_glide)));
        let reveal_ns = ready_ns.max(travel_end_ns.max(glide_end_ns.unwrap_or(0)));
        (travel_done && now_ns >= reveal_ns).then_some(RevealState {
            key,
            canvas,
            reveal_ns,
            start_glass_weight,
            hero_active: true,
            reduced_motion,
        })
    }

    pub fn advance(&mut self, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        let motion_ns = self.clock.advance(now_ns);
        if let Some(reveal) = self.opening_reveal(motion_ns, motion) {
            self.state = SwitchState::Revealing(reveal);
            self.glide = None;
        }
        let sample = self.sample_at(motion_ns, motion);
        if !sample.active && !matches!(self.state, SwitchState::Settled(_)) {
            self.state = SwitchState::Settled(sample.target);
            self.glide = None;
        } else if let SwitchState::Revealing(reveal) = &mut self.state
            && sample.hero_opacity == 0.0
        {
            reveal.hero_active = false;
        }
        sample
    }

    pub fn sample(&self, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        self.sample_at(self.clock.at(now_ns), motion)
    }

    fn sample_at(&self, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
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
                start_glass_weight,
                reduced_motion,
                offscreen,
                ..
            } => {
                if let Some(reveal) = self.opening_reveal(now_ns, motion) {
                    return reveal.sample(now_ns, motion);
                }
                let (p, _, _) = travel(start_p, start_v, 1.0, start_ns, now_ns, reduced_motion, motion);
                let mut sample = Self::pose(key, tile, canvas, p, reduced_motion, offscreen, motion);
                sample.target = ScreenTarget::Primary;
                sample.glass_fallback_weight = if sample.show_primary { start_glass_weight } else { 0.0 };
                sample
            }
            SwitchState::Revealing(reveal) => reveal.sample(now_ns, motion),
            SwitchState::Closing { awaiting_hero: true, start_glass_weight, .. } => ScreenSwitchSample {
                active: true,
                target: ScreenTarget::Secondary,
                glass_fallback_weight: start_glass_weight,
                ..ScreenSwitchSample::settled(ScreenTarget::Primary)
            },
            SwitchState::Closing {
                key,
                tile,
                canvas,
                start_p,
                start_v,
                start_ns,
                start_glass_weight,
                reduced_motion,
                offscreen,
                ..
            } => {
                let (p, travel_done, _) = travel(start_p, start_v, 0.0, start_ns, now_ns, reduced_motion, motion);
                if travel_done {
                    return ScreenSwitchSample::settled(ScreenTarget::Secondary);
                }
                let mut sample = Self::pose(key, tile, canvas, p, reduced_motion, offscreen, motion);
                sample.glass_fallback_weight = if sample.show_primary {
                    glass_fade_up(start_glass_weight, now_ns.saturating_sub(start_ns), motion)
                } else {
                    0.0
                };
                sample
            }
            SwitchState::Scrubbing {
                key,
                tile,
                canvas,
                p,
                reduced_motion,
                offscreen,
                ..
            } => Self::pose(key, tile, canvas, p.clamp(0.0, 1.0), reduced_motion, offscreen, motion),
        }
    }

    fn live_motion_state(&self, now_ns: u64, motion: SharedElementMotion) -> (f32, f32) {
        match self.state {
            SwitchState::Settled(ScreenTarget::Primary) | SwitchState::Revealing(_) => (1.0, 0.0),
            SwitchState::Settled(ScreenTarget::Secondary) => (0.0, 0.0),
            SwitchState::Scrubbing { p, velocity, reduced_motion, .. } => {
                (p.clamp(0.0, 1.0), if reduced_motion { 0.0 } else { velocity })
            }
            SwitchState::Opening { start_p, start_v, start_ns, reduced_motion, .. } => {
                travel_state(start_p, start_v, 1.0, now_ns.saturating_sub(start_ns), reduced_motion, motion)
            }
            SwitchState::Closing { start_p, start_v, awaiting_hero: true, .. } => (start_p, start_v),
            SwitchState::Closing { start_p, start_v, start_ns, reduced_motion, .. } => {
                travel_state(start_p, start_v, 0.0, now_ns.saturating_sub(start_ns), reduced_motion, motion)
            }
        }
    }

    fn pose(
        key: u64,
        tile: Rect,
        canvas: Rect,
        p: f32,
        reduced_motion: bool,
        offscreen: bool,
        motion: SharedElementMotion,
    ) -> ScreenSwitchSample {
        let (secondary_opacity, primary_chrome_opacity) = fade_weights(p, reduced_motion, motion);
        let (hero_rect, hero_radius, hero_opacity, hero_progress) = if reduced_motion {
            (canvas, 0.0, 1.0 - secondary_opacity, 0.0)
        } else if offscreen {
            (scaled_rect(canvas, lerp(motion.grid_scale, 1.0, p)), 0.0, 1.0 - secondary_opacity, 1.0 - p)
        } else {
            (lerp_rect(tile, canvas, p), lerp(motion.corner_radius, 0.0, p), 1.0, 1.0 - p)
        };
        let (secondary_scale, primary_chrome_scale) = if reduced_motion {
            (1.0, 1.0)
        } else {
            (lerp(motion.grid_scale, 1.0, secondary_opacity), lerp(motion.chrome_scale, 1.0, primary_chrome_opacity))
        };

        let show_primary = primary_chrome_opacity > 0.0;
        let backdrop_picture_opacity = (exterior_reveal(p, reduced_motion) * hero_opacity).clamp(0.0, 1.0);

        ScreenSwitchSample {
            active: true,
            target: ScreenTarget::Secondary,
            hero_key: Some(key),
            hero_rect: Some(hero_rect),
            hero_radius,
            hero_opacity,
            hero_progress: hero_progress.clamp(0.0, 1.0),
            backdrop_picture_opacity,
            glass_fallback_weight: if show_primary { 1.0 } else { 0.0 },
            hides_tile: !reduced_motion,
            secondary_opacity,
            secondary_scale,
            primary_chrome_opacity,
            primary_chrome_scale,
            show_secondary: secondary_opacity > 0.0,
            show_primary,
            hide_live_canvas: true,
        }
    }
}

fn travel(
    start_p: f32,
    start_v: f32,
    target_p: f32,
    start_ns: u64,
    now_ns: u64,
    reduced_motion: bool,
    motion: SharedElementMotion,
) -> (f32, bool, u64) {
    let elapsed_ns = now_ns.saturating_sub(start_ns);
    let (remaining_ns, p) = if reduced_motion {
        let distance = (target_p - start_p).abs().clamp(0.0, 1.0);
        let remaining_ns = (distance * dur_ns(motion.reduced_fade) as f32).ceil() as u64;
        (remaining_ns, lerp(start_p, target_p, fraction(elapsed_ns, remaining_ns)))
    } else {
        let curve = motion.spring.curve();
        let d0 = start_p - target_p;
        let settle_s = curve.spring_settle_from(d0, start_v, SPRING_EPSILON).unwrap_or(0.0);
        let remaining_ns = (settle_s.max(0.0) * 1e9).ceil() as u64;
        let seconds = elapsed_ns as f32 * 1e-9;
        let (d, _) = curve.spring_state(d0, start_v, seconds).unwrap_or((0.0, 0.0));
        (remaining_ns, target_p + d)
    };
    let done = elapsed_ns >= remaining_ns;
    (if done { target_p } else { p.clamp(0.0, 1.0) }, done, start_ns.saturating_add(remaining_ns))
}

fn travel_state(
    start_p: f32,
    start_v: f32,
    target_p: f32,
    elapsed_ns: u64,
    reduced_motion: bool,
    motion: SharedElementMotion,
) -> (f32, f32) {
    let (p, done, _) = travel(start_p, start_v, target_p, 0, elapsed_ns, reduced_motion, motion);
    if done || reduced_motion {
        return (p, 0.0);
    }
    let d0 = start_p - target_p;
    let (_, v) = motion.spring.curve().spring_state(d0, start_v, elapsed_ns as f32 * 1e-9).unwrap_or((0.0, 0.0));
    (p, v)
}

fn fade_weights(p: f32, reduced_motion: bool, motion: SharedElementMotion) -> (f32, f32) {
    let p = p.clamp(0.0, 1.0);
    if reduced_motion {
        let eased = motion.reduced_curve.sample(p).clamp(0.0, 1.0);
        return (1.0 - eased, eased);
    }
    let q = 1.0 - p;
    ((q * q * q * (1.0 + 3.0 * p)).clamp(0.0, 1.0), (p * p * p * (1.0 + 3.0 * q)).clamp(0.0, 1.0))
}

fn smoothstep_01(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

fn exterior_reveal(p: f32, reduced_motion: bool) -> f32 {
    if reduced_motion {
        1.0
    } else {
        smoothstep_01((p - EXTERIOR_REVEAL_START) / (EXTERIOR_REVEAL_END - EXTERIOR_REVEAL_START))
    }
}

fn glass_fade_down(start: f32, elapsed_ns: u64, motion: SharedElementMotion) -> (f32, bool) {
    let start = start.clamp(0.0, 1.0);
    let total_ns = (start * dur_ns(motion.glass_fade) as f32).ceil() as u64;
    if total_ns == 0 || elapsed_ns >= total_ns {
        (0.0, true)
    } else {
        (start * (1.0 - smoothstep_01(fraction(elapsed_ns, total_ns))), false)
    }
}

fn glass_fade_up(start: f32, elapsed_ns: u64, motion: SharedElementMotion) -> f32 {
    let start = start.clamp(0.0, 1.0);
    let total_ns = ((1.0 - start) * dur_ns(motion.glass_fade) as f32).ceil() as u64;
    if total_ns == 0 || elapsed_ns >= total_ns {
        1.0
    } else {
        start + (1.0 - start) * smoothstep_01(fraction(elapsed_ns, total_ns))
    }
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
    fn the_screen_being_left_stops_taking_input_as_the_switch_starts() {
        use crate::Presence::{Hidden, Inert, Live};
        use ScreenTarget::{Primary, Secondary};
        let motion = MotionTokens::DEFAULT.shared_element();
        let canvas = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let tile = Some(Rect::new(40.0, 40.0, 200.0, 160.0));
        let presence = |switch: &ScreenSwitch, now_ns| {
            let sample = switch.sample(now_ns, motion);
            [sample.presence(Primary), sample.presence(Secondary)]
        };
        assert_eq!(presence(&ScreenSwitch::new(Primary), 0), [Live, Hidden]);
        assert_eq!(presence(&ScreenSwitch::new(Secondary), 0), [Hidden, Live]);
        for (start, open) in [(Primary, false), (Secondary, true)] {
            let mut switch = ScreenSwitch::new(start);
            let t0 = 1_000_000_000;
            if open {
                switch.begin_open(7, tile, canvas, false, t0, motion);
                switch.note_primary_ready(t0);
            } else {
                switch.begin_close(7, canvas, tile, false, t0, motion);
            }
            let end = if open { Primary } else { Secondary };
            let mut settled = None;
            for ms in (0..2_000).step_by(8) {
                let now = t0 + ms * 1_000_000;
                let sample = switch.advance(now, motion);
                assert_ne!(sample.presence(start), Live, "{start:?} at {ms} ms: the screen being left takes no input: {sample:?}");
                assert_ne!(sample.presence(end), Inert, "{start:?} at {ms} ms: the screen it goes to takes input wherever it shows");
                if ms == 0 {
                    assert_eq!(sample.presence(start), Inert, "{start:?}: it still paints as it starts to leave");
                }
                if !sample.active {
                    settled.get_or_insert(ms);
                    assert_eq!([sample.presence(start), sample.presence(end)], [Hidden, Live], "{start:?} at {ms} ms");
                }
            }
            assert!(settled.is_some(), "{start:?}: the switch settles");
        }
    }

    fn frame(sw: &mut ScreenSwitch, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        sw.note_frame_tick();
        sw.advance(now_ns, motion)
    }

    fn reporting_switch(target: ScreenTarget, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitch {
        let mut sw = ScreenSwitch::new(target);
        frame(&mut sw, now_ns, motion);
        sw
    }

    #[test]
    fn first_frame_of_a_switch_starts_at_zero_however_late_it_is_built() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = reporting_switch(ScreenTarget::Secondary, 0, motion);
        sw.begin_open(7, Some(tile), canvas, false, 2_000_000_000, motion);
        let first = frame(&mut sw, 2_170_000_000, motion);
        assert_eq!((first.hero_rect, first.hides_tile, first.show_primary, first.secondary_opacity), (Some(tile), true, false, 1.0), "{first:?}");
        assert!(frame(&mut sw, 2_170_000_000 + FRAME_NS, motion).hero_rect.unwrap().width > tile.width);

        let mut close = reporting_switch(ScreenTarget::Primary, 0, motion);
        close.begin_close(7, canvas, Some(tile), false, 2_000_000_000, motion);
        let first = frame(&mut close, 2_170_000_000, motion);
        assert_eq!((first.hero_rect, first.primary_chrome_opacity), (Some(canvas), 1.0), "{first:?}");
    }

    #[test]
    fn a_stall_pauses_every_switch_motion_and_resumes_where_it_paused() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let stall_ns = 170_000_000;
        let opens = |sw: &mut ScreenSwitch, reduced| sw.begin_open(3, Some(tile), canvas, reduced, 0, motion);
        let closes = |sw: &mut ScreenSwitch, reduced| sw.begin_close(3, canvas, Some(tile), reduced, 0, motion);
        let reverses = |sw: &mut ScreenSwitch, reduced| {
            sw.begin_open(3, Some(tile), canvas, reduced, 0, motion);
            for step in 0..5 {
                frame(sw, step * FRAME_NS, motion);
            }
            sw.begin_close(3, canvas, Some(tile), reduced, 5 * FRAME_NS, motion);
        };
        type Begin<'a> = (&'a str, &'a dyn Fn(&mut ScreenSwitch, bool));
        let begins: [Begin; 3] = [("open", &opens), ("close", &closes), ("reversal", &reverses)];
        for (name, begin) in begins {
            for reduced in [false, true] {
                let start = if name == "close" { ScreenTarget::Primary } else { ScreenTarget::Secondary };
                let mut stalled = reporting_switch(start, 0, motion);
                let mut steady = reporting_switch(start, 0, motion);
                begin(&mut stalled, reduced);
                begin(&mut steady, reduced);
                let first_ns = if name == "reversal" { 5 * FRAME_NS } else { 0 };
                for step in 0..4 {
                    assert_eq!(frame(&mut stalled, first_ns + step * FRAME_NS, motion), frame(&mut steady, first_ns + step * FRAME_NS, motion));
                }
                let paused_ns = first_ns + 3 * FRAME_NS;
                let resumed = frame(&mut stalled, paused_ns + stall_ns, motion);
                let expected = frame(&mut steady, paused_ns + MAX_FRAME_STEP_NS, motion);
                assert_eq!(resumed, expected, "{name} reduced={reduced}: the stall frame advances by one clamped step");
                for step in 1..40 {
                    let after = frame(&mut stalled, paused_ns + stall_ns + step * FRAME_NS, motion);
                    let reference = frame(&mut steady, paused_ns + MAX_FRAME_STEP_NS + step * FRAME_NS, motion);
                    assert_eq!(after, reference, "{name} reduced={reduced} step {step}: the motion resumes where it paused");
                }
            }
        }
    }

    #[test]
    fn rebuilds_without_a_tick_do_not_advance_the_switch_clock() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = reporting_switch(ScreenTarget::Secondary, 0, motion);
        sw.begin_open(3, Some(tile), canvas, false, 0, motion);
        let first = sw.advance(0, motion);
        let mut reference = reporting_switch(ScreenTarget::Secondary, 0, motion);
        reference.begin_open(3, Some(tile), canvas, false, 0, motion);
        assert_eq!(first, frame(&mut reference, 0, motion));

        for step in 1..=5 {
            let now_ns = step * 35_000_000;
            assert_eq!(sw.advance(now_ns, motion), first, "cold-open unticked rebuild {step}");
            assert_eq!(sw.sample(now_ns + 1_000_000, motion), first, "cold-open sample {step}");
        }

        let after_first_tick = frame(&mut sw, 200_000_000, motion);
        let one_step = frame(&mut reference, MAX_FRAME_STEP_NS, motion);
        assert_eq!(after_first_tick, one_step, "first tick after stall advances one clamped step");

        for step in 1..=5 {
            let now_ns = 200_000_000 + step * 35_000_000;
            assert_eq!(sw.advance(now_ns, motion), one_step, "mid-flight unticked rebuild {step}");
        }

        let after_second_tick = frame(&mut sw, 500_000_000, motion);
        let two_steps = frame(&mut reference, 2 * MAX_FRAME_STEP_NS, motion);
        assert_eq!(after_second_tick, two_steps, "next tick advances one more clamped step");
    }

    #[test]
    fn repeated_same_now_start_builds_advance_every_ticked_frame_and_settle_on_time() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let t0 = 2_000_000_000u64;
        let step_ns = 17_000_000u64;
        let mut steady = reporting_switch(ScreenTarget::Secondary, 1_000_000_000, motion);
        steady.begin_open(7, Some(tile), canvas, false, t0, motion);
        let steady_first = frame(&mut steady, t0, motion);
        steady.note_primary_ready(t0);
        let expected_steps = (1..=120u64)
            .find(|&step| !frame(&mut steady, t0 + step * step_ns, motion).active)
            .expect("steady switch must settle");

        let mut sw = reporting_switch(ScreenTarget::Secondary, 1_000_000_000, motion);
        sw.begin_open(7, Some(tile), canvas, false, t0, motion);
        let first = sw.advance(t0, motion);
        assert_eq!(first, steady_first);
        assert_eq!(sw.advance(t0, motion), first, "same-now unticked rebuild holds first pose");
        sw.note_primary_ready(t0);

        let mut prev = first;
        let mut settled_step = None;
        for step in 1..=120u64 {
            let next = frame(&mut sw, t0 + step * step_ns, motion);
            if !next.active {
                settled_step = Some(step);
                break;
            }
            assert_ne!(next, prev, "step {step}: consecutive ticked samples must differ");
            if let (Some(a), Some(b)) = (prev.hero_rect, next.hero_rect) {
                assert!(b.width >= a.width - 0.001, "step {step}: hero shrank backwards");
            }
            prev = next;
        }
        assert_eq!(settled_step, Some(expected_steps), "switch must settle in the exact steady frame count");
    }

    #[test]
    fn a_host_that_never_ticks_runs_the_switch_on_wall_time() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
        sw.begin_open(3, Some(tile), canvas, false, 0, motion);
        sw.note_primary_ready(0);
        sw.advance(0, motion);
        assert!(!sw.advance(2_000_000_000, motion).active, "an unticked host never freezes the switch");
    }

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
            assert!(s.hide_live_canvas, "step {step}: live canvas stays hidden until ready");
            let rect = s.hero_rect.unwrap();
            assert!(rect.width >= prev_w - 0.001 && rect.width <= canvas.width + 0.001);
            prev_w = rect.width;
        }

        let held = sw.advance(1_000_000 + 600_000_000, motion);
        assert!(held.active, "hero stays pinned until primary canvas presents");
        assert!(held.hide_live_canvas);
        assert_eq!(held.hero_rect, Some(canvas));
        assert_eq!(held.hero_opacity, 1.0);

        let ready_ns = 1_000_000 + 600_000_000;
        sw.note_primary_ready(ready_ns);
        let mut previous = held.hero_opacity;
        for step in 1..60 {
            let fading = sw.sample(ready_ns + step * 8_000_000, motion);
            assert!(fading.active && !fading.hide_live_canvas && fading.hero_opacity <= previous, "{step}: {fading:?}");
            previous = fading.hero_opacity;
        }
        let mid_fade = sw.sample(ready_ns + 100_000_000, motion);
        assert!(mid_fade.hero_opacity > 0.2 && mid_fade.hero_opacity < 0.8, "the stand-in fades on the flight's clock: {mid_fade:?}");

        let done = sw.advance(ready_ns + dur_ns(motion.open), motion);
        assert!(!done.active);
        assert!(!done.hide_live_canvas);
        assert_eq!(done.target, ScreenTarget::Primary);

    }

    #[test]
    fn an_open_lands_then_dissolves_into_the_canvas_once_it_is_ready() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let landing_ns = 1_000_000 + dur_ns(motion.open) - OPEN_FIRST_FRAME_MOTION_NS + FRAME_NS;
        let opened = || {
            let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
            sw.begin_open(8, Some(tile), canvas, false, 1_000_000, motion);
            sw
        };

        let mut early = opened();
        early.note_primary_ready(1_000_000 + 80_000_000);
        assert!(early.advance(1_000_000 + 120_000_000, motion).hide_live_canvas, "the canvas stays hidden while the preview flies");
        let landed = early.advance(landing_ns, motion);
        assert!(landed.active && !landed.hide_live_canvas && landed.hero_rect == Some(canvas) && landed.hero_opacity > 0.9, "a canvas ready before landing dissolves in, never cuts: {landed:?}");
        let dissolving = early.sample(landing_ns + 100_000_000, motion);
        assert!(dissolving.hero_opacity > 0.05 && dissolving.hero_opacity < 0.6, "{dissolving:?}");

        let mut pending = opened();
        let hold_ns = landing_ns + 2_000_000_000;
        for t in (landing_ns..hold_ns).step_by(FRAME_NS as usize) {
            let held = pending.advance(t, motion);
            assert!(held.active && held.hide_live_canvas && held.hero_opacity == 1.0 && held.hero_rect == Some(canvas), "the landed preview holds while tiles are pending at {t}: {held:?}");
        }
        pending.note_primary_ready(hold_ns);
        let fading = pending.sample(hold_ns + 100_000_000, motion);
        assert!(!fading.hide_live_canvas && fading.hero_opacity > 0.05 && fading.hero_opacity < 0.6, "{fading:?}");
        assert!(!pending.advance(hold_ns + dur_ns(motion.open), motion).active);

        let mut slow = opened();
        for t in (landing_ns..landing_ns + 6_000_000_000).step_by(FRAME_NS as usize) {
            let held = slow.advance(t, motion);
            assert!(held.active && held.hide_live_canvas && held.hero_opacity == 1.0, "a slow canvas keeps the preview over it until it is ready, at {t}: {held:?}");
        }

        let mut touched = opened();
        touched.advance(landing_ns + 300_000_000, motion);
        assert!(touched.snap_for_input());
        let revealed = touched.advance(landing_ns + 300_000_000 + FRAME_NS, motion);
        assert!(!revealed.active && !revealed.hide_live_canvas && revealed.target == ScreenTarget::Primary, "input during the hold reveals the canvas at once: {revealed:?}");

        let mut back = opened();
        back.advance(landing_ns + 300_000_000, motion);
        back.begin_close(8, canvas, Some(tile), false, landing_ns + 300_000_000, motion);
        let returning = back.advance(landing_ns + 300_000_000 + 4 * FRAME_NS, motion);
        assert!(returning.active && returning.target == ScreenTarget::Secondary && returning.hero_opacity == 1.0, "{returning:?}");
        assert!(returning.hero_rect.unwrap().width < canvas.width && returning.hero_rect.unwrap().width > tile.width, "Back during the hold flies the preview home: {returning:?}");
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
            assert!(s.hide_live_canvas, "step {step}: live canvas must stay hidden once hero takes over");
            if let Some(rect) = s.hero_rect {
                assert!(rect.width <= prev_w + 0.001 && rect.width >= tile.width - 0.001);
                prev_w = rect.width;
            }
        }

        let settled = sw.sample(dur_ns(motion.close), motion);
        assert!(!settled.active);
        assert_eq!(settled.target, ScreenTarget::Secondary);

        assert!(sw.snap_for_input());
        assert!(!sw.is_animating());
        assert_eq!(sw.target(), ScreenTarget::Secondary);
    }

    #[test]
    fn close_awaiting_its_hero_keeps_the_primary_at_rest_then_flies_from_the_ready_frame() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = ScreenSwitch::new(ScreenTarget::Primary);
        sw.begin_close(11, canvas, Some(tile), false, 0, motion);
        sw.await_close_hero();
        let at_rest = ScreenSwitchSample { active: true, target: ScreenTarget::Secondary, ..ScreenSwitchSample::settled(ScreenTarget::Primary) };
        for step in 0..40 {
            assert_eq!(sw.advance(step * 10_000_000, motion), at_rest, "step {step}");
        }
        let ready_ns = 400_000_000;
        sw.note_close_hero_ready(ready_ns);
        let mut flying = ScreenSwitch::new(ScreenTarget::Primary);
        flying.begin_close(11, canvas, Some(tile), false, ready_ns, motion);
        for step in 0..60 {
            let now = ready_ns + step * 8_000_000;
            assert_eq!(sw.sample(now, motion), flying.sample(now, motion), "step {step}");
        }
        assert!(!sw.advance(ready_ns + dur_ns(motion.close), motion).active);

        let mut reversing = ScreenSwitch::new(ScreenTarget::Secondary);
        reversing.begin_open(11, Some(tile), canvas, false, 0, motion);
        reversing.begin_close(11, canvas, Some(tile), false, 50_000_000, motion);
        reversing.await_close_hero();
        assert!(reversing.sample(50_000_000, motion).hero_rect.is_some(), "a reversal mid-flight keeps flying");
    }

    #[test]
    fn a_close_awaiting_its_hero_after_a_long_idle_flies_home_on_the_presented_clock() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = reporting_switch(ScreenTarget::Primary, 0, motion);
        let close_ns = 60_000_000_000;
        sw.begin_close(11, canvas, Some(tile), false, close_ns, motion);
        sw.await_close_hero();
        for step in 0..3 {
            frame(&mut sw, close_ns + step * FRAME_NS, motion);
        }
        let ready_ns = close_ns + 3 * FRAME_NS;
        sw.note_close_hero_ready(ready_ns);
        let frames = dur_ns(motion.close) / FRAME_NS + 2;
        let progress: Vec<f32> = (0..frames).map(|step| frame(&mut sw, ready_ns + step * FRAME_NS, motion).hero_progress).collect();
        assert!(progress[1] > progress[0], "the flight leaves the canvas on the first frame after its hero is ready: {progress:?}");
        assert!(!sw.is_animating() && sw.target() == ScreenTarget::Secondary, "the close lands within its duration: {progress:?}");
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
        assert!(!sw.advance(ready_ns + glide_ns + dur_ns(motion.open), motion).active);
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
        assert_eq!(mid.hero_rect, Some(canvas));
        assert_eq!(mid.secondary_scale, 1.0);
        assert_eq!(mid.primary_chrome_scale, 1.0);
        reduced.note_primary_ready(0);
        assert!(!reduced.sample(dur_ns(motion.reduced_fade), motion).hide_live_canvas);
        let after_hero = reduced.sample(2 * dur_ns(motion.reduced_fade), motion);
        assert!(after_hero.active && after_hero.hero_opacity == 0.0 && after_hero.glass_fallback_weight() > 0.0);
        assert!(!reduced.advance(dur_ns(motion.reduced_fade) + dur_ns(motion.glass_fade), motion).active);
    }

    const FRAME_NS: u64 = 16_666_667;
    const SAMPLE_NS: u64 = 4_000_000;

    struct Timeline {
        landed_ns: u64,
        samples: Vec<(u64, f32, ScreenSwitchSample)>,
    }

    fn timeline(sw: ScreenSwitch, opening: bool, motion: SharedElementMotion) -> Timeline {
        let mut samples = Vec::new();
        let mut landed_ns = None;
        for step in 0..=250 {
            let t = step * SAMPLE_NS;
            let s = sw.sample(t, motion);
            let travel = match (s.active, opening) {
                (false, _) => 1.0,
                (true, true) => 1.0 - s.hero_progress,
                (true, false) => s.hero_progress,
            };
            if (!s.active || !s.hide_live_canvas) && landed_ns.is_none() {
                landed_ns = Some(t);
            }
            samples.push((t, travel, s));
        }
        Timeline { landed_ns: landed_ns.expect("the switch settles"), samples }
    }

    fn assert_fade(name: &str, line: &Timeline, value: impl Fn(&ScreenSwitchSample) -> f32, end: f32, rising: bool, min_travel: f32) {
        let mut previous = value(&line.samples[0].2);
        let mut ended_ns = None;
        for (t, travel, s) in &line.samples {
            let v = value(s);
            if s.active {
                assert!(if rising { v >= previous - 1e-6 } else { v <= previous + 1e-6 }, "{name} at {t}: {previous} to {v}");
                previous = v;
                assert!((v - end).abs() > 1.0 / 255.0 || *travel >= min_travel, "{name} finished at {travel} of the travel: {s:?}");
            }
            if v == end && ended_ns.is_none() {
                ended_ns = Some(*t);
            }
            if v != end {
                ended_ns = None;
            }
        }
        let ended_ns = ended_ns.expect("fade reaches its end value");
        assert!(ended_ns.abs_diff(line.landed_ns) <= FRAME_NS, "{name} settled at {ended_ns} and the hero at {}", line.landed_ns);
    }

    #[test]
    fn every_gallery_switch_fade_runs_on_the_flight_clock() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        for tile_rect in [Some(tile), None] {
            let mut open = ScreenSwitch::new(ScreenTarget::Secondary);
            open.begin_open(1, tile_rect, canvas, false, 0, motion);
            open.note_primary_ready(0);
            let open = timeline(open, true, motion);
            assert!(open.landed_ns.abs_diff(dur_ns(motion.open)) <= FRAME_NS, "{}", open.landed_ns);
            assert_fade("open grid", &open, |s| s.secondary_opacity, 0.0, false, 0.6);
            assert!(open.samples.iter().filter(|(_, _, s)| s.active).all(|(_, _, s)| s.hides_tile));
            assert_fade("open chrome", &open, |s| s.primary_chrome_opacity, 1.0, true, 0.6);

            let mut close = ScreenSwitch::new(ScreenTarget::Primary);
            close.begin_close(1, canvas, tile_rect, false, 0, motion);
            let close = timeline(close, false, motion);
            assert!(close.landed_ns.abs_diff(dur_ns(motion.close)) <= FRAME_NS, "{}", close.landed_ns);
            assert_fade("close grid", &close, |s| s.secondary_opacity, 1.0, true, 0.6);
            assert_fade("close chrome", &close, |s| s.primary_chrome_opacity, 0.0, false, 0.6);

            if tile_rect.is_none() {
                let hero = |s: &ScreenSwitchSample| if s.active { s.hero_opacity } else { 0.0 };
                assert!(open.samples.iter().filter(|(_, _, s)| s.hide_live_canvas).is_sorted_by(|a, b| a.2.hero_opacity <= b.2.hero_opacity));
                assert_fade("offscreen close hero", &close, hero, 0.0, false, 0.6);
            }

            let mut released = ScreenSwitch::new(ScreenTarget::Primary);
            released.scrub_close(1, canvas, tile_rect, ScrubSample { progress: 0.3, now_ns: 0 }, false, motion);
            released.commit_scrub(0, motion);
            let released = timeline(released, false, motion);
            assert!(released.samples.iter().filter(|(_, _, s)| s.active).is_sorted_by(|a, b| a.2.secondary_opacity <= b.2.secondary_opacity));
            assert!(released.samples.iter().filter(|(_, _, s)| s.active).is_sorted_by(|a, b| a.2.primary_chrome_opacity >= b.2.primary_chrome_opacity));
        }
    }

    #[test]
    fn reduced_motion_switch_is_one_still_ease_in_out_cross_fade() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut open = ScreenSwitch::new(ScreenTarget::Secondary);
        open.begin_open(1, Some(tile), canvas, true, 0, motion);
        open.note_primary_ready(0);
        let mut close = ScreenSwitch::new(ScreenTarget::Primary);
        close.begin_close(1, canvas, Some(tile), true, 0, motion);
        for (line, opening) in [(timeline(open, true, motion), true), (timeline(close, false, motion), false)] {
            assert!(line.landed_ns.abs_diff(250_000_000) <= FRAME_NS, "{}", line.landed_ns);
            for (t, _, s) in line.samples.iter().filter(|(_, _, s)| s.active) {
                assert_eq!(s.hero_rect, Some(canvas), "the hero never moves at {t}");
                assert!(!s.hides_tile, "the tile stays in the grid at {t}");
            }
            let quarter = line.samples.iter().find(|(t, _, _)| *t == 64_000_000).unwrap().2;
            let early = if opening { 1.0 - quarter.secondary_opacity } else { quarter.secondary_opacity };
            assert!(early < 0.25, "the cross-fade eases in: {quarter:?}");
            assert_fade("reduced grid", &line, |s| s.secondary_opacity, if opening { 0.0 } else { 1.0 }, !opening, 0.0);
            assert_fade("reduced chrome", &line, |s| s.primary_chrome_opacity, if opening { 1.0 } else { 0.0 }, opening, 0.0);
        }
    }

    #[test]
    fn glass_fallback_weight_holds_during_travel_eases_independently_and_reverses_from_current_weight() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let glass_ns = dur_ns(motion.glass_fade);
        assert_eq!(ScreenSwitchSample::settled(ScreenTarget::Primary).glass_fallback_weight(), 0.0);
        assert_eq!(ScreenSwitchSample::settled(ScreenTarget::Secondary).glass_fallback_weight(), 0.0);

        for (reduced, tile_rect) in [(false, Some(tile)), (true, Some(tile)), (false, None)] {
            let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
            sw.begin_open(1, tile_rect, canvas, reduced, 0, motion);
            let mut saw_travel = false;
            for step in 1..40u64 {
                let s = sw.advance(step * FRAME_NS, motion);
                if s.show_primary && s.hide_live_canvas {
                    saw_travel = true;
                    assert_eq!(s.glass_fallback_weight(), 1.0, "reduced={reduced} tile={tile_rect:?} step={step}: {s:?}");
                } else if !s.show_primary {
                    assert_eq!(s.glass_fallback_weight(), 0.0);
                }
            }
            assert!(saw_travel);
            let hold = sw.advance(1_000_000_000, motion);
            assert!(hold.hide_live_canvas && hold.show_primary);
            assert_eq!(hold.glass_fallback_weight(), 1.0);
            assert_eq!(hold.backdrop_picture_opacity, 1.0);
            sw.note_primary_ready(1_000_000_000);
            let mut prev_w = 1.0f32;
            let mut saw_dissolve = false;
            for step in 1..80u64 {
                let t = 1_000_000_000 + step * 8_000_000;
                let s = sw.advance(t, motion);
                if !s.active {
                    assert_eq!(s.glass_fallback_weight(), 0.0);
                    break;
                }
                if !s.hide_live_canvas {
                    let w = s.glass_fallback_weight();
                    assert!(w <= prev_w + 1e-6, "glass fallback weight must decrease monotonically: {prev_w} -> {w}");
                    prev_w = w;
                    let elapsed = t - 1_000_000_000;
                    let expected = if elapsed >= glass_ns {
                        0.0
                    } else {
                        1.0 - smoothstep_01(elapsed as f32 / glass_ns as f32)
                    };
                    assert!((w - expected).abs() < 1e-5, "step={step}: w={w} expected={expected}");
                    if elapsed == 152_000_000 && !reduced {
                        assert!(
                            (w - s.hero_opacity).abs() > 0.2,
                            "glass fallback weight ({w}) must ease independently of hero_opacity ({})",
                            s.hero_opacity
                        );
                    }
                    if w > 0.0 && w < 1.0 {
                        saw_dissolve = true;
                    }
                }
            }
            assert!(saw_dissolve, "reduced={reduced} tile={tile_rect:?}");
        }

        let mut mid_rev = ScreenSwitch::new(ScreenTarget::Secondary);
        mid_rev.begin_open(2, Some(tile), canvas, false, 0, motion);
        mid_rev.note_primary_ready(1_000_000_000);
        let at_half = mid_rev.advance(1_000_000_000 + glass_ns / 2, motion);
        assert!((at_half.glass_fallback_weight() - 0.5).abs() < 1e-5);
        mid_rev.begin_close(2, canvas, Some(tile), false, 1_000_000_000 + glass_ns / 2, motion);
        mid_rev.await_close_hero();
        let awaiting = mid_rev.sample(1_000_000_000 + glass_ns / 2 + 16_000_000, motion);
        assert!((awaiting.glass_fallback_weight() - 0.5).abs() < 1e-5, "awaiting close hero keeps current glass weight: {awaiting:?}");
        let ready = 1_000_000_000 + glass_ns / 2 + 20_000_000;
        mid_rev.note_close_hero_ready(ready);
        let start_close = mid_rev.sample(ready, motion);
        assert!((start_close.glass_fallback_weight() - 0.5).abs() < 1e-5);
        let quarter_back = mid_rev.sample(ready + glass_ns / 4, motion);
        assert!((quarter_back.glass_fallback_weight() - 0.75).abs() < 1e-5);
        let full_back = mid_rev.sample(ready + glass_ns / 2, motion);
        assert_eq!(full_back.glass_fallback_weight(), 1.0);

        let mut close_then_open = ScreenSwitch::new(ScreenTarget::Primary);
        close_then_open.begin_close(3, canvas, Some(tile), false, 0, motion);
        close_then_open.await_close_hero();
        assert_eq!(close_then_open.sample(16_000_000, motion).glass_fallback_weight(), 0.0);
        close_then_open.note_close_hero_ready(20_000_000);
        assert_eq!(close_then_open.sample(20_000_000, motion).glass_fallback_weight(), 0.0);
        let closing_mid = close_then_open.sample(20_000_000 + 60_000_000, motion);
        assert!(closing_mid.glass_fallback_weight() > 0.05 && closing_mid.glass_fallback_weight() < 0.25);
        close_then_open.begin_open(3, Some(tile), canvas, false, 20_000_000 + 60_000_000, motion);
        let reopened = close_then_open.sample(20_000_000 + 60_000_000, motion);
        assert!(
            (reopened.glass_fallback_weight() - closing_mid.glass_fallback_weight()).abs() < 1e-5,
            "re-opening mid-close continues from current glass weight"
        );
        assert!(close_then_open.snap_for_input());
        assert_eq!(close_then_open.sample(20_000_000 + 60_000_000, motion).glass_fallback_weight(), 0.0);

        let mut scrub = ScreenSwitch::new(ScreenTarget::Primary);
        scrub.scrub_close(1, canvas, Some(tile), ScrubSample { progress: 0.3, now_ns: 0 }, false, motion);
        assert_eq!(scrub.sample(0, motion).glass_fallback_weight(), 1.0);
        scrub.cancel_scrub(16_000_000, motion);
        assert_eq!(scrub.sample(32_000_000, motion).glass_fallback_weight(), 1.0);
        let mut saw_scrub_dissolve = false;
        let mut scrub_settled = false;
        for step in 1..120u64 {
            let s = scrub.advance(16_000_000 + step * FRAME_NS, motion);
            if !s.active {
                assert_eq!(s.glass_fallback_weight(), 0.0);
                scrub_settled = true;
                break;
            }
            if !s.hide_live_canvas && s.glass_fallback_weight() > 0.0 && s.glass_fallback_weight() < 1.0 {
                saw_scrub_dissolve = true;
            }
        }
        assert!(saw_scrub_dissolve && scrub_settled);
    }

    #[test]
    fn backdrop_picture_opacity_eases_in_late_travel_dissolves_and_reverses_on_close() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut open = ScreenSwitch::new(ScreenTarget::Secondary);
        open.begin_open(4, Some(tile), canvas, false, 0, motion);
        assert_eq!(open.sample(30_000_000, motion).backdrop_picture_opacity, 0.0, "early travel keeps exterior hidden");
        let mut prev = 0.0f32;
        for step in 1..35u64 {
            let s = open.sample(step * 16_000_000, motion);
            assert!(s.backdrop_picture_opacity >= prev - 1e-6);
            prev = s.backdrop_picture_opacity;
        }
        assert_eq!(open.sample(450_000_000, motion).backdrop_picture_opacity, 1.0, "late travel reaches full exterior coverage before landing");
        open.note_primary_ready(600_000_000);
        let mid_reveal = open.sample(600_000_000 + 80_000_000, motion);
        assert!(!mid_reveal.hide_live_canvas && mid_reveal.backdrop_picture_opacity > 0.0 && mid_reveal.backdrop_picture_opacity < 1.0);
        let after_glass = open.sample(600_000_000 + dur_ns(motion.glass_fade) + 10_000_000, motion);
        assert_eq!(after_glass.backdrop_picture_opacity, 0.0, "exterior picture clears once glass is live");

        let mut close = ScreenSwitch::new(ScreenTarget::Primary);
        close.begin_close(4, canvas, Some(tile), false, 0, motion);
        assert_eq!(close.sample(0, motion).backdrop_picture_opacity, 1.0, "close starts with full exterior coverage");
        let mut prev_close = 1.0f32;
        for step in 1..20u64 {
            let s = close.sample(step * 16_000_000, motion);
            assert!(s.backdrop_picture_opacity <= prev_close + 1e-6);
            prev_close = s.backdrop_picture_opacity;
        }
        assert_eq!(close.sample(200_000_000, motion).backdrop_picture_opacity, 0.0);
    }

    #[test]
    fn glass_only_tail_reports_no_layout_motion_and_ignores_input_snap() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);

        let mut reduced = ScreenSwitch::new(ScreenTarget::Secondary);
        reduced.begin_open(6, Some(tile), canvas, true, 0, motion);
        reduced.note_primary_ready(0);
        let t_tail = 2 * dur_ns(motion.reduced_fade) + 10_000_000;
        let tail = reduced.advance(t_tail, motion);
        assert!(tail.active && !tail.has_layout_motion() && tail.hero_opacity == 0.0 && tail.glass_fallback_weight() > 0.0);
        assert!(reduced.is_animating() && !reduced.has_layout_motion());
        assert_eq!(reduced.target(), ScreenTarget::Primary);
        assert_eq!(reduced.hero_key(), None);
        assert!(!reduced.snap_for_input(), "input snap leaves the glass-only tail untouched");
        assert_eq!(reduced.sample(t_tail, motion).glass_fallback_weight(), tail.glass_fallback_weight());

        let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
        sw.begin_open(7, Some(tile), canvas, false, 0, motion);
        sw.note_primary_ready(0);
        let mut reveal_ns = None;
        for step in 1..60u64 {
            let t = step * FRAME_NS;
            let s = sw.advance(t, motion);
            if s.active && !s.has_layout_motion() {
                reveal_ns = Some(t);
                break;
            }
            assert!(sw.has_layout_motion(), "step {step}: layout motion stays true during travel");
        }
        let t_reveal = reveal_ns.expect("open enters post-landing reveal");
        assert!(sw.is_animating() && !sw.has_layout_motion(), "reveal has no layout motion");

        let t_mid = t_reveal + 8 * FRAME_NS;
        let s_mid = sw.advance(t_mid, motion);
        let mid_weight = s_mid.glass_fallback_weight();
        assert!(s_mid.active && !s_mid.has_layout_motion() && mid_weight > 0.2 && mid_weight < 0.9);
        assert!(sw.snap_for_input(), "first stroke snap during hero dissolve clears only the stand-in");
        assert!(!sw.snap_for_input(), "subsequent snap in glass-only tail is a no-op");
        assert!(sw.is_animating() && !sw.has_layout_motion());
        let after_snap = sw.sample(t_mid, motion);
        assert_eq!(after_snap.hero_opacity, 0.0);
        assert!(
            (after_snap.glass_fallback_weight() - mid_weight).abs() < 1e-5,
            "clearing the stand-in preserves the live glass weight: {} vs {mid_weight}",
            after_snap.glass_fallback_weight()
        );
        let next = sw.advance(t_mid + FRAME_NS, motion);
        assert!(next.active && !next.has_layout_motion());
        assert!(
            next.glass_fallback_weight() < mid_weight && (mid_weight - next.glass_fallback_weight()) < 0.2,
            "glass continues smoothly after snap_for_input: {mid_weight} -> {}",
            next.glass_fallback_weight()
        );

        let mut closing = sw;
        closing.begin_close(7, canvas, Some(tile), false, t_mid + FRAME_NS, motion);
        assert!(closing.has_layout_motion());
        let reversed = closing.sample(t_mid + FRAME_NS, motion);
        assert!(
            (reversed.glass_fallback_weight() - next.glass_fallback_weight()).abs() < 1e-4,
            "closing during the glass tail reverses from the live weight: {} vs {}",
            reversed.glass_fallback_weight(),
            next.glass_fallback_weight()
        );
    }

    #[test]
    fn opening_and_revealing_handoff_produce_identical_samples() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        for reduced in [false, true] {
            let mut opening = ScreenSwitch::new(ScreenTarget::Secondary);
            opening.begin_open(9, Some(tile), canvas, reduced, 0, motion);
            opening.note_primary_ready(0);
            let mut handoff_ns = None;
            for step in 1..60u64 {
                let t = step * FRAME_NS;
                let s = opening.sample(t, motion);
                if s.active && !s.has_layout_motion() {
                    handoff_ns = Some(t);
                    break;
                }
            }
            let t0 = handoff_ns.expect("handoff instant");
            let mut revealing = opening;
            let _ = revealing.advance(t0, motion);
            assert!(opening.has_layout_motion(), "unadvanced Opening stays Opening");
            assert!(!revealing.has_layout_motion(), "advanced copy transitioned to Revealing");
            for delta_ms in [0u64, 1, 16, 48, 100, 180, 220, 250, 299, 300, 320, 520] {
                let t = t0 + delta_ms * 1_000_000;
                assert_eq!(
                    opening.sample(t, motion),
                    revealing.sample(t, motion),
                    "reduced={reduced} delta_ms={delta_ms}: Opening and Revealing must match bit-for-bit"
                );
            }
        }
    }
}
