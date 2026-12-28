use ctk_scene::Rect;

use crate::anim::SPRING_EPSILON;
use crate::style::SharedElementMotion;

const MAX_SCRUB_VELOCITY: f32 = 20.0;
const MAX_FRAME_STEP_NS: u64 = 33_333_333;
const OPEN_FIRST_FRAME_MOTION_NS: u64 = 16_666_667;
const SECONDARY_GONE_AT: f32 = 0.7;
const CHROME_GONE_AT: f32 = 0.5;
const CHROME_SHOWN_FROM: f32 = 0.95;
const CHROME_FADE_NS: u64 = 150_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenTarget {
    #[default]
    Primary,
    Secondary,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeroPose {
    pub rect: Rect,
    pub degrees: f32,
}

impl From<Rect> for HeroPose {
    fn from(rect: Rect) -> Self {
        Self { rect, degrees: 0.0 }
    }
}

impl HeroPose {
    pub const fn new(rect: Rect, degrees: f32) -> Self {
        Self { rect, degrees }
    }

    pub fn turn_quarters(
        self,
        [ow, oh]: [f32; 2],
        [nw, nh]: [f32; 2],
        scale_ratio: f32,
        turns: u32,
    ) -> Self {
        let q = turns % 4;
        let dx = self.rect.x + self.rect.width * 0.5 - ow * 0.5;
        let dy = self.rect.y + self.rect.height * 0.5 - oh * 0.5;
        let (rx, ry) = match q {
            0 => (dx, dy),
            1 => (dy, -dx),
            2 => (-dx, -dy),
            _ => (-dy, dx),
        };
        let w = self.rect.width * scale_ratio;
        let h = self.rect.height * scale_ratio;
        let nx = nw * 0.5 + rx * scale_ratio;
        let ny = nh * 0.5 + ry * scale_ratio;
        Self {
            rect: Rect::new(nx - w * 0.5, ny - h * 0.5, w, h),
            degrees: wrap_degrees(self.degrees - 90.0 * q as f32),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenSwitchSample {
    pub active: bool,
    pub target: ScreenTarget,
    pub hero_key: Option<u64>,
    pub hero_rect: Option<Rect>,
    pub hero_angle: f32,
    pub hero_radius: f32,
    pub hero_opacity: f32,
    pub hero_progress: f32,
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

    pub fn hero_pose(&self) -> Option<HeroPose> {
        self.hero_rect.map(|rect| HeroPose::new(rect, self.hero_angle))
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
                hero_angle: 0.0,
                hero_radius: 0.0,
                hero_opacity: 0.0,
                hero_progress: 0.0,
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
                hero_angle: 0.0,
                hero_radius: 0.0,
                hero_opacity: 0.0,
                hero_progress: 1.0,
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
struct HeroElement {
    key: u64,
    tile: Rect,
    on_screen: bool,
}

impl HeroElement {
    fn from_input(element: Option<(u64, Option<Rect>)>, canvas: Rect, motion: SharedElementMotion) -> Option<Self> {
        let (key, tile_rect) = element?;
        Some(Self {
            key,
            tile: tile_rect.unwrap_or_else(|| canvas.scale_about_center(motion.grid_scale)),
            on_screen: tile_rect.is_some(),
        })
    }

    fn matches(a: Option<Self>, b: Option<Self>) -> bool {
        a.map(|e| e.key) == b.map(|e| e.key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct RevealState {
    key: u64,
    canvas: HeroPose,
    reveal_ns: u64,
    reduced_motion: bool,
    hides_tile: bool,
}

impl RevealState {
    fn sample(self, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        let (q, faded, _) = travel(0.0, 0.0, 1.0, self.reveal_ns, now_ns, self.reduced_motion, motion);
        if faded {
            return ScreenSwitchSample::settled(ScreenTarget::Primary);
        }
        ScreenSwitchSample {
            active: true,
            hero_key: Some(self.key),
            hero_rect: Some(self.canvas.rect),
            hero_angle: self.canvas.degrees,
            hero_opacity: stand_in_opacity(q, self.reduced_motion, motion),
            hides_tile: !self.reduced_motion && self.hides_tile,
            ..ScreenSwitchSample::settled(ScreenTarget::Primary)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Fades {
    secondary: f32,
    chrome: f32,
}

impl Fades {
    const PRIMARY: Self = Self { secondary: 0.0, chrome: 1.0 };
    const SECONDARY: Self = Self { secondary: 1.0, chrome: 0.0 };

    fn of(sample: ScreenSwitchSample) -> Self {
        Self { secondary: sample.secondary_opacity, chrome: sample.primary_chrome_opacity }
    }

    fn at(p: f32, target: ScreenTarget, reduced_motion: bool, motion: SharedElementMotion) -> Self {
        if reduced_motion {
            let chrome = motion.reduced_curve.sample(p.clamp(0.0, 1.0)).clamp(0.0, 1.0);
            return Self { secondary: 1.0 - chrome, chrome };
        }
        let chrome_from = if target == ScreenTarget::Primary { CHROME_SHOWN_FROM } else { CHROME_GONE_AT };
        Self {
            secondary: smoothstep_01((SECONDARY_GONE_AT - p) / SECONDARY_GONE_AT),
            chrome: smoothstep_01((p - chrome_from) / (1.0 - chrome_from)),
        }
    }

    fn continued_from(self, start: Self, at_start: Self, target: ScreenTarget) -> Self {
        let end = if target == ScreenTarget::Primary { Self::PRIMARY } else { Self::SECONDARY };
        let blend = |now: f32, start: f32, at_start: f32, end: f32| {
            let span = end - at_start;
            if span.abs() <= f32::EPSILON { end } else { start + (end - start) * (now - at_start) / span }
        };
        Self {
            secondary: blend(self.secondary, start.secondary, at_start.secondary, end.secondary).clamp(0.0, 1.0),
            chrome: blend(self.chrome, start.chrome, at_start.chrome, end.chrome).clamp(0.0, 1.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SwitchState {
    Settled(ScreenTarget),
    Opening {
        element: Option<HeroElement>,
        canvas: HeroPose,
        start_p: f32,
        start_v: f32,
        start_ns: u64,
        start_fades: Fades,
        chrome_shown_ns: Option<u64>,
        reduced_motion: bool,
    },
    Revealing(RevealState),
    Closing {
        element: Option<HeroElement>,
        canvas: HeroPose,
        start_p: f32,
        start_v: f32,
        start_ns: u64,
        start_fades: Fades,
        awaiting_hero: bool,
        reduced_motion: bool,
    },
    Scrubbing {
        element: Option<HeroElement>,
        canvas: HeroPose,
        p: f32,
        velocity: f32,
        last_ns: Option<u64>,
        reduced_motion: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Glide {
    from: HeroPose,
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

    pub fn needs_tick(&self, motion: SharedElementMotion) -> bool {
        match self.state {
            SwitchState::Settled(_) | SwitchState::Closing { awaiting_hero: true, .. } => false,
            SwitchState::Revealing(_) | SwitchState::Closing { awaiting_hero: false, .. } => true,
            SwitchState::Scrubbing { .. } => self.glide.is_some(),
            SwitchState::Opening { start_p, start_v, start_ns, chrome_shown_ns, reduced_motion, .. } => {
                self.clock.motion_ns.is_none_or(|now_ns| {
                    !travel(start_p, start_v, 1.0, start_ns, now_ns, reduced_motion, motion).1
                        || self.glide.is_some_and(|g| now_ns < g.start_ns.saturating_add(dur_ns(motion.retarget_glide)))
                        || chrome_shown_ns.is_some_and(|ns| now_ns < ns)
                })
            }
        }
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

    pub fn hides_live_canvas(&self) -> bool {
        match self.state {
            SwitchState::Settled(ScreenTarget::Secondary) => true,
            SwitchState::Opening { element, .. }
            | SwitchState::Closing { element, awaiting_hero: false, .. }
            | SwitchState::Scrubbing { element, .. } => element.is_some(),
            _ => false,
        }
    }

    pub fn hero_key(&self) -> Option<u64> {
        match self.state {
            SwitchState::Settled(_) => None,
            SwitchState::Revealing(RevealState { key, .. }) => Some(key),
            SwitchState::Opening { element, .. }
            | SwitchState::Closing { element, .. }
            | SwitchState::Scrubbing { element, .. } => element.map(|e| e.key),
        }
    }

    pub fn settle(&mut self, target: ScreenTarget) {
        self.state = SwitchState::Settled(target);
        self.glide = None;
    }

    pub fn begin_open(
        &mut self,
        element: Option<(u64, Option<Rect>)>,
        canvas: impl Into<HeroPose>,
        reduced_motion: bool,
        chrome_ready: bool,
        now_ns: u64,
        motion: SharedElementMotion,
    ) {
        let canvas = canvas.into();
        let now_ns = self.motion_now(now_ns);
        let current = self.sample_at(now_ns, motion);
        let element = HeroElement::from_input(element, canvas.rect, motion);
        let (start_p, start_v, start_ns, start_fades, chrome_shown) = match self.state {
            SwitchState::Closing { element: prev, .. }
            | SwitchState::Scrubbing { element: prev, .. }
                if HeroElement::matches(prev, element) =>
            {
                let (p, v) = self.live_motion_state(now_ns, motion);
                (p, v, now_ns, Fades::of(current), chrome_ready || current.primary_chrome_opacity > 0.0)
            }
            _ => (0.0, 0.0, now_ns.saturating_sub(OPEN_FIRST_FRAME_MOTION_NS), Fades::SECONDARY, chrome_ready),
        };
        self.glide = None;
        self.state = SwitchState::Opening {
            element,
            canvas,
            start_p: start_p.clamp(0.0, 1.0),
            start_v: if reduced_motion { 0.0 } else { start_v },
            start_ns,
            start_fades,
            chrome_shown_ns: chrome_shown.then_some(0),
            reduced_motion,
        };
    }

    pub fn begin_close(
        &mut self,
        element: Option<(u64, Option<Rect>)>,
        canvas: impl Into<HeroPose>,
        reduced_motion: bool,
        now_ns: u64,
        motion: SharedElementMotion,
    ) {
        let canvas = canvas.into();
        let now_ns = self.motion_now(now_ns);
        let current = self.sample_at(now_ns, motion);
        let element = HeroElement::from_input(element, canvas.rect, motion);
        let continues = match self.state {
            SwitchState::Opening { element: prev, .. } => HeroElement::matches(prev, element),
            SwitchState::Closing { element: None, .. } => element.is_none(),
            SwitchState::Scrubbing { element: prev, .. } => prev.is_some() == element.is_some(),
            _ => false,
        };
        let (start_p, start_v, start_fades) = if continues {
            let (p, v) = self.live_motion_state(now_ns, motion);
            (p, v, Fades::of(current))
        } else {
            (1.0, 0.0, Fades::PRIMARY)
        };
        self.glide = (continues && !reduced_motion && element.is_some() && self.glide.is_some_and(|g| now_ns < g.start_ns.saturating_add(dur_ns(motion.retarget_glide))))
            .then(|| current.hero_pose()).flatten().map(|from| Glide { from, start_ns: now_ns });
        self.state = SwitchState::Closing {
            element,
            canvas,
            start_p: start_p.clamp(0.0, 1.0),
            start_v: if reduced_motion { 0.0 } else { start_v },
            start_ns: now_ns,
            start_fades,
            awaiting_hero: false,
            reduced_motion,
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
        element: Option<(u64, Option<Rect>)>,
        canvas: impl Into<HeroPose>,
        sample: ScrubSample,
        reduced_motion: bool,
        motion: SharedElementMotion,
    ) {
        let canvas = canvas.into();
        let ScrubSample { progress, now_ns } = sample;
        let element = HeroElement::from_input(element, canvas.rect, motion);
        let next_p = (1.0 - progress.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let velocity = match self.state {
            SwitchState::Scrubbing { element: prev, p: prev_p, velocity: prev_v, last_ns: Some(prev_ns), .. }
                if HeroElement::matches(prev, element) =>
            {
                let dt_ns = now_ns.saturating_sub(prev_ns);
                if dt_ns > 0 { ((next_p - prev_p) / (dt_ns as f32 * 1e-9)).clamp(-MAX_SCRUB_VELOCITY, MAX_SCRUB_VELOCITY) } else { prev_v }
            }
            _ => 0.0,
        };
        self.state = SwitchState::Scrubbing { element, canvas, p: next_p, velocity, last_ns: Some(now_ns), reduced_motion };
    }

    pub fn commit_scrub(&mut self, now_ns: u64, motion: SharedElementMotion) {
        let start_fades = Fades::of(self.sample(now_ns, motion));
        if let SwitchState::Scrubbing { element, canvas, p, velocity, reduced_motion, .. } = self.state {
            self.clock.restart();
            let now_ns = self.clock.at(now_ns);
            self.state = SwitchState::Closing {
                element,
                canvas,
                start_p: p.clamp(0.0, 1.0),
                start_v: if reduced_motion { 0.0 } else { velocity },
                start_ns: now_ns,
                start_fades,
                awaiting_hero: false,
                reduced_motion,
            };
        }
    }

    pub fn cancel_scrub(&mut self, now_ns: u64, motion: SharedElementMotion) {
        let start_fades = Fades::of(self.sample(now_ns, motion));
        if let SwitchState::Scrubbing { element, canvas, p, velocity, reduced_motion, .. } = self.state {
            self.clock.restart();
            let now_ns = self.clock.at(now_ns);
            self.state = SwitchState::Opening {
                element,
                canvas,
                start_p: p.clamp(0.0, 1.0),
                start_v: if reduced_motion { 0.0 } else { velocity },
                start_ns: now_ns,
                start_fades,
                chrome_shown_ns: Some(0),
                reduced_motion,
            };
        }
    }

    pub fn retarget(
        &mut self,
        tile_rect: Option<Rect>,
        canvas_pose: impl Into<HeroPose>,
        now_ns: u64,
        motion: SharedElementMotion,
        remap_from: impl FnOnce(HeroPose, f32) -> HeroPose,
    ) {
        let canvas_pose = canvas_pose.into();
        let now_ns = self.clock.at(now_ns);
        let sample = self.sample_at(now_ns, motion);
        let unmapped = sample.hero_pose();
        let from = unmapped.map(|pose| remap_from(pose, sample.hero_progress));
        let rect_same = |a: Rect, b: Rect| {
            (a.x - b.x).abs() <= 0.01
                && (a.y - b.y).abs() <= 0.01
                && (a.width - b.width).abs() <= 0.01
                && (a.height - b.height).abs() <= 0.01
        };
        let pose_same = |a: HeroPose, b: HeroPose| rect_same(a.rect, b.rect) && wrap_degrees(a.degrees - b.degrees).abs() <= 0.01;
        let remapped = matches!((unmapped, from), (Some(a), Some(b)) if !pose_same(a, b));
        let (moved, reduced) = match &mut self.state {
            SwitchState::Settled(_) => (false, false),
            SwitchState::Revealing(reveal) => {
                reveal.canvas = canvas_pose;
                self.glide = None;
                (false, reveal.reduced_motion)
            }
            SwitchState::Opening { element, canvas, reduced_motion, .. }
            | SwitchState::Closing { element, canvas, reduced_motion, .. }
            | SwitchState::Scrubbing { element, canvas, reduced_motion, .. } => {
                let previous_canvas = *canvas;
                *canvas = canvas_pose;
                if let Some(el) = element {
                    let previous_tile = el.tile;
                    el.tile = tile_rect.unwrap_or_else(|| canvas_pose.rect.scale_about_center(motion.grid_scale));
                    el.on_screen = tile_rect.is_some();
                    (remapped || !rect_same(previous_tile, el.tile) || !pose_same(previous_canvas, *canvas), *reduced_motion)
                } else {
                    (false, false)
                }
            }
        };
        if moved && !reduced && let Some(from) = from {
            let target = self.sample_at_target(now_ns, motion).hero_pose();
            self.glide = (!target.is_some_and(|next| pose_same(from, next))).then_some(Glide { from, start_ns: now_ns });
        }
    }

    pub fn rebind_open(&mut self, next_key: u64, canvas_pose: impl Into<HeroPose>, now_ns: u64, motion: SharedElementMotion) {
        if let SwitchState::Opening { element: Some(el), .. } = &mut self.state {
            el.key = next_key;
        }
        self.retarget_open_canvas(canvas_pose, now_ns, motion);
    }

    pub fn retarget_open_canvas(&mut self, canvas_pose: impl Into<HeroPose>, now_ns: u64, motion: SharedElementMotion) {
        let canvas_pose = canvas_pose.into();
        let now_ns = self.clock.at(now_ns);
        let from = self.sample_at(now_ns, motion).hero_pose();
        let SwitchState::Opening { element, canvas, .. } = &mut self.state else { return };
        if *canvas == canvas_pose {
            return;
        }
        *canvas = canvas_pose;
        if element.is_some() && let Some(from) = from {
            self.glide = Some(Glide { from, start_ns: now_ns });
        }
    }

    pub fn note_chrome_ready(&mut self, now_ns: u64) {
        let now_ns = self.clock.at(now_ns);
        if let SwitchState::Opening { chrome_shown_ns: shown @ None, .. } = &mut self.state {
            *shown = Some(now_ns.saturating_add(CHROME_FADE_NS));
        }
    }

    pub fn snap_for_input(&mut self) -> bool {
        let had_glide = self.glide.take().is_some();
        match &mut self.state {
            SwitchState::Opening { start_p, start_v, .. } => {
                let moved = had_glide || *start_p < 1.0 || *start_v != 0.0;
                *start_p = 1.0;
                *start_v = 0.0;
                moved
            }
            SwitchState::Revealing(_) => {
                self.state = SwitchState::Settled(ScreenTarget::Primary);
                true
            }
            SwitchState::Closing { .. } | SwitchState::Scrubbing { .. } => {
                self.state = SwitchState::Settled(ScreenTarget::Secondary);
                true
            }
            SwitchState::Settled(_) => had_glide,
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

    fn opening_landed_ns(&self, now_ns: u64, motion: SharedElementMotion) -> Option<u64> {
        let SwitchState::Opening {
            start_p,
            start_v,
            start_ns,
            chrome_shown_ns: Some(chrome_ns),
            reduced_motion,
            ..
        } = self.state
        else {
            return None;
        };
        let (_, travel_done, travel_end_ns) =
            travel(start_p, start_v, 1.0, start_ns, now_ns, reduced_motion, motion);
        let landed_ns = travel_end_ns.max(chrome_ns);
        (travel_done && now_ns >= landed_ns).then_some(landed_ns)
    }

    pub fn primary_landed(&self, now_ns: u64, motion: SharedElementMotion) -> bool {
        match self.state {
            SwitchState::Settled(ScreenTarget::Primary) | SwitchState::Revealing(_) => true,
            SwitchState::Opening { .. } => self.opening_landed_ns(self.clock.at(now_ns), motion).is_some(),
            SwitchState::Settled(ScreenTarget::Secondary)
            | SwitchState::Closing { .. }
            | SwitchState::Scrubbing { .. } => false,
        }
    }

    pub fn advance(&mut self, now_ns: u64, motion: SharedElementMotion, release_primary: bool, interrupt_primary: bool) -> ScreenSwitchSample {
        let motion_ns = self.clock.advance(now_ns);
        if interrupt_primary && let SwitchState::Opening { element, start_p, start_v, .. } = &mut self.state {
            (*start_p, *start_v, self.glide) = (1.0, 0.0, None);
            if release_primary { *element = None; }
        }
        match self.state {
            SwitchState::Opening { element, canvas, reduced_motion, .. }
                if (element.is_none() || release_primary)
                    && self.glide.is_none_or(|g| motion_ns >= g.start_ns.saturating_add(dur_ns(motion.retarget_glide)))
                    && self.opening_landed_ns(motion_ns, motion).is_some() =>
            {
                self.state = match element {
                    Some(el) => SwitchState::Revealing(RevealState {
                        key: el.key, canvas, reveal_ns: motion_ns, reduced_motion, hides_tile: el.on_screen,
                    }),
                    None => SwitchState::Settled(ScreenTarget::Primary),
                };
                self.glide = None;
            }
            SwitchState::Revealing(_) if interrupt_primary && release_primary => {
                self.state = SwitchState::Settled(ScreenTarget::Primary);
                self.glide = None;
            }
            _ => {}
        }
        let sample = self.sample_at(motion_ns, motion);
        if !sample.active && !matches!(self.state, SwitchState::Settled(_)) {
            self.state = SwitchState::Settled(sample.target);
            self.glide = None;
        }
        sample
    }

    pub fn sample(&self, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        self.sample_at(self.clock.at(now_ns), motion)
    }

    fn sample_at(&self, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        let mut sample = self.sample_at_target(now_ns, motion);
        if let (Some(glide), Some(pose)) = (self.glide, sample.hero_pose()) {
            let elapsed_ns = now_ns.saturating_sub(glide.start_ns);
            let t = motion.curve.sample(fraction(elapsed_ns, dur_ns(motion.retarget_glide)));
            let blended = lerp_pose(glide.from, pose, t);
            sample.hero_rect = Some(blended.rect);
            sample.hero_angle = blended.degrees;
        }
        sample
    }

    fn sample_at_target(&self, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        match self.state {
            SwitchState::Settled(target) => ScreenSwitchSample::settled(target),
            SwitchState::Opening {
                element,
                canvas,
                start_p,
                start_v,
                start_ns,
                start_fades,
                chrome_shown_ns,
                reduced_motion,
            } => {
                let (p, _, _) = travel(start_p, start_v, 1.0, start_ns, now_ns, reduced_motion, motion);
                let chrome_ready = chrome_shown_ns.map_or(0.0, |shown_ns| smoothstep_01(1.0 - fraction(shown_ns.saturating_sub(now_ns), CHROME_FADE_NS)));
                let fades_at = |p| Fades::at(p, ScreenTarget::Primary, reduced_motion, motion);
                let mut fades = fades_at(p).continued_from(start_fades, fades_at(start_p), ScreenTarget::Primary);
                fades.chrome = fades.chrome.min(chrome_ready);
                ScreenSwitchSample {
                    target: ScreenTarget::Primary,
                    show_primary: true,
                    ..Self::pose(element, canvas, p, fades, reduced_motion, motion)
                }
            }
            SwitchState::Revealing(reveal) => reveal.sample(now_ns, motion),
            SwitchState::Closing { awaiting_hero: true, .. } => ScreenSwitchSample {
                active: true,
                target: ScreenTarget::Secondary,
                ..ScreenSwitchSample::settled(ScreenTarget::Primary)
            },
            SwitchState::Closing {
                element,
                canvas,
                start_p,
                start_v,
                start_ns,
                start_fades,
                reduced_motion,
                ..
            } => {
                let (p, travel_done, _) = travel(start_p, start_v, 0.0, start_ns, now_ns, reduced_motion, motion);
                let glide_done = self.glide.is_none_or(|glide| {
                    now_ns >= glide.start_ns.saturating_add(dur_ns(motion.retarget_glide))
                });
                if travel_done && glide_done {
                    return ScreenSwitchSample::settled(ScreenTarget::Secondary);
                }
                let fades_at = |p| Fades::at(p, ScreenTarget::Secondary, reduced_motion, motion);
                let fades = fades_at(p).continued_from(start_fades, fades_at(start_p), ScreenTarget::Secondary);
                ScreenSwitchSample { show_secondary: true, ..Self::pose(element, canvas, p, fades, reduced_motion, motion) }
            }
            SwitchState::Scrubbing { element, canvas, p, reduced_motion, .. } => {
                let p = p.clamp(0.0, 1.0);
                Self::pose(element, canvas, p, Fades::at(p, ScreenTarget::Secondary, reduced_motion, motion), reduced_motion, motion)
            }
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
        element: Option<HeroElement>,
        canvas: HeroPose,
        p: f32,
        fades: Fades,
        reduced_motion: bool,
        motion: SharedElementMotion,
    ) -> ScreenSwitchSample {
        let Fades { secondary: secondary_opacity, chrome: primary_chrome_opacity } = fades;
        let (secondary_scale, primary_chrome_scale) = if reduced_motion {
            (1.0, 1.0)
        } else {
            (lerp(motion.grid_scale, 1.0, secondary_opacity), lerp(motion.chrome_scale, 1.0, primary_chrome_opacity))
        };
        let (hero_key, hero_rect, hero_angle, hero_radius, hero_opacity, hero_progress, hides_tile) = match element {
            None => (None, None, 0.0, 0.0, 0.0, 0.0, false),
            Some(el) => {
                let (rect, angle, radius, opacity, progress) = if reduced_motion {
                    (canvas.rect, canvas.degrees, 0.0, 1.0 - secondary_opacity, 0.0)
                } else if !el.on_screen {
                    (canvas.rect.scale_about_center(lerp(motion.grid_scale, 1.0, p)), canvas.degrees, 0.0, 1.0 - secondary_opacity, 1.0 - p)
                } else {
                    let pose = lerp_pose(HeroPose::from(el.tile), canvas, p);
                    (pose.rect, pose.degrees, lerp(motion.corner_radius, 0.0, p), 1.0, 1.0 - p)
                };
                (Some(el.key), Some(rect), angle, radius, opacity, progress.clamp(0.0, 1.0), !reduced_motion && el.on_screen)
            }
        };

        ScreenSwitchSample {
            active: true,
            target: ScreenTarget::Secondary,
            hero_key,
            hero_rect,
            hero_angle,
            hero_radius,
            hero_opacity,
            hero_progress,
            hides_tile,
            secondary_opacity,
            secondary_scale,
            primary_chrome_opacity,
            primary_chrome_scale,
            show_secondary: secondary_opacity > 0.0,
            show_primary: primary_chrome_opacity > 0.0,
            hide_live_canvas: element.is_some(),
        }
    }
}

fn wrap_degrees(deg: f32) -> f32 {
    let d = (deg + 180.0).rem_euclid(360.0) - 180.0;
    if d <= -180.0 { 180.0 } else { d }
}

fn lerp_pose(a: HeroPose, b: HeroPose, t: f32) -> HeroPose {
    HeroPose {
        rect: lerp_rect(a.rect, b.rect, t),
        degrees: wrap_degrees(a.degrees + wrap_degrees(b.degrees - a.degrees) * t),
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

fn stand_in_opacity(q: f32, reduced_motion: bool, motion: SharedElementMotion) -> f32 {
    let q = q.clamp(0.0, 1.0);
    if reduced_motion {
        return 1.0 - motion.reduced_curve.sample(q).clamp(0.0, 1.0);
    }
    (1.0 - q).powi(3) * (1.0 + 3.0 * q)
}

fn smoothstep_01(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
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
                switch.begin_open(Some((7, tile)), canvas, false, true, t0, motion);
            } else {
                switch.begin_close(Some((7, tile)), canvas, false, t0, motion);
            }
            let end = if open { Primary } else { Secondary };
            let mut settled = None;
            for ms in (0..2_000).step_by(8) {
                let now = t0 + ms * 1_000_000;
                let sample = switch.advance(now, motion, true, false);
                assert_ne!(sample.presence(start), Live, "{start:?} at {ms} ms: the screen being left takes no input: {sample:?}");
                assert_eq!(sample.presence(end), Live, "{start:?} at {ms} ms: the screen it goes to takes input from the start");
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
        sw.advance(now_ns, motion, false, false)
    }

    fn frame_ready(sw: &mut ScreenSwitch, now_ns: u64, motion: SharedElementMotion) -> ScreenSwitchSample {
        sw.note_frame_tick();
        sw.advance(now_ns, motion, true, false)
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
        sw.begin_open(Some((7, Some(tile))), canvas, false, true, 2_000_000_000, motion);
        let first = frame(&mut sw, 2_170_000_000, motion);
        assert_eq!((first.hero_rect, first.hides_tile, first.show_primary, first.secondary_opacity), (Some(tile), true, true, 1.0), "{first:?}");
        assert_eq!(first.primary_chrome_opacity, 0.0);
        assert!(frame(&mut sw, 2_170_000_000 + FRAME_NS, motion).hero_rect.unwrap().width > tile.width);

        let mut close = reporting_switch(ScreenTarget::Primary, 0, motion);
        close.begin_close(Some((7, Some(tile))), canvas, false, 2_000_000_000, motion);
        let first = frame(&mut close, 2_170_000_000, motion);
        assert_eq!((first.hero_rect, first.primary_chrome_opacity), (Some(canvas), 1.0), "{first:?}");
    }

    #[test]
    fn a_stall_pauses_every_switch_motion_and_resumes_where_it_paused() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let stall_ns = 170_000_000;
        let opens = |sw: &mut ScreenSwitch, reduced| sw.begin_open(Some((3, Some(tile))), canvas, reduced, true, 0, motion);
        let closes = |sw: &mut ScreenSwitch, reduced| sw.begin_close(Some((3, Some(tile))), canvas, reduced, 0, motion);
        let reverses = |sw: &mut ScreenSwitch, reduced| {
            sw.begin_open(Some((3, Some(tile))), canvas, reduced, true, 0, motion);
            for step in 0..5 {
                frame(sw, step * FRAME_NS, motion);
            }
            sw.begin_close(Some((3, Some(tile))), canvas, reduced, 5 * FRAME_NS, motion);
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
        sw.begin_open(Some((3, Some(tile))), canvas, false, true, 0, motion);
        let first = sw.advance(0, motion, false, false);
        let mut reference = reporting_switch(ScreenTarget::Secondary, 0, motion);
        reference.begin_open(Some((3, Some(tile))), canvas, false, true, 0, motion);
        assert_eq!(first, frame(&mut reference, 0, motion));

        for step in 1..=5 {
            let now_ns = step * 35_000_000;
            assert_eq!(sw.advance(now_ns, motion, false, false), first, "cold-open unticked rebuild {step}");
            assert_eq!(sw.sample(now_ns + 1_000_000, motion), first, "cold-open sample {step}");
        }

        let after_first_tick = frame(&mut sw, 200_000_000, motion);
        let one_step = frame(&mut reference, MAX_FRAME_STEP_NS, motion);
        assert_eq!(after_first_tick, one_step, "first tick after stall advances one clamped step");

        for step in 1..=5 {
            let now_ns = 200_000_000 + step * 35_000_000;
            assert_eq!(sw.advance(now_ns, motion, false, false), one_step, "mid-flight unticked rebuild {step}");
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
        steady.begin_open(Some((7, Some(tile))), canvas, false, true, t0, motion);
        let steady_first = frame_ready(&mut steady, t0, motion);
        let expected_steps = (1..=120u64)
            .find(|&step| !frame_ready(&mut steady, t0 + step * step_ns, motion).active)
            .expect("steady switch must settle");

        let mut sw = reporting_switch(ScreenTarget::Secondary, 1_000_000_000, motion);
        sw.begin_open(Some((7, Some(tile))), canvas, false, true, t0, motion);
        let first = sw.advance(t0, motion, true, false);
        assert_eq!(first, steady_first);
        assert_eq!(sw.advance(t0, motion, true, false), first, "same-now unticked rebuild holds first pose");

        let mut prev = first;
        let mut settled_step = None;
        for step in 1..=120u64 {
            let next = frame_ready(&mut sw, t0 + step * step_ns, motion);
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
        sw.begin_open(Some((3, Some(tile))), canvas, false, true, 0, motion);
        sw.advance(0, motion, true, false);
        sw.advance(1_000_000_000, motion, true, false);
        assert!(!sw.advance(2_000_000_000, motion, true, false).active, "an unticked host never freezes the switch");
    }

    #[test]
    fn shared_element_open_holds_stand_in_until_ready_and_has_zero_overshoot() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
        sw.begin_open(Some((7, Some(tile))), canvas, false, true, 1_000_000, motion);

        let mut prev_w = tile.width;
        for step in 0..=52 {
            let s = sw.advance(1_000_000 + step * 10_000_000, motion, false, false);
            assert!(s.hide_live_canvas, "step {step}: live canvas stays hidden until ready");
            let rect = s.hero_rect.unwrap();
            assert!(rect.width >= prev_w - 0.001 && rect.width <= canvas.width + 0.001);
            prev_w = rect.width;
        }

        let held = sw.advance(1_000_000 + 600_000_000, motion, false, false);
        assert!(held.active, "hero stays pinned until primary canvas presents");
        assert!(held.hide_live_canvas);
        assert_eq!(held.hero_rect, Some(canvas));
        assert_eq!(held.hero_opacity, 1.0);

        let ready_ns = 1_000_000 + 600_000_000;
        let first_reveal = sw.advance(ready_ns, motion, true, false);
        assert!(first_reveal.active && !first_reveal.hide_live_canvas && first_reveal.hero_opacity == 1.0);
        let mut previous = first_reveal.hero_opacity;
        for step in 1..60 {
            let fading = sw.sample(ready_ns + step * 8_000_000, motion);
            assert!(fading.active && !fading.hide_live_canvas && fading.hero_opacity <= previous, "{step}: {fading:?}");
            previous = fading.hero_opacity;
        }
        let mid_fade = sw.sample(ready_ns + 100_000_000, motion);
        assert!(mid_fade.hero_opacity > 0.2 && mid_fade.hero_opacity < 0.8, "the stand-in fades on the flight's clock: {mid_fade:?}");

        let done = sw.advance(ready_ns + dur_ns(motion.open), motion, true, false);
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
            sw.begin_open(Some((8, Some(tile))), canvas, false, true, 1_000_000, motion);
            sw
        };

        let mut early = opened();
        assert!(early.advance(1_000_000 + 120_000_000, motion, true, false).hide_live_canvas, "the canvas stays hidden while the preview flies");
        let landed = early.advance(landing_ns, motion, true, false);
        assert!(landed.active && !landed.hide_live_canvas && landed.hero_rect == Some(canvas) && landed.hero_opacity > 0.9, "a canvas ready before landing dissolves in, never cuts: {landed:?}");
        let dissolving = early.sample(landing_ns + 100_000_000, motion);
        assert!(dissolving.hero_opacity > 0.05 && dissolving.hero_opacity < 0.8, "{dissolving:?}");

        let mut pending = opened();
        let hold_ns = landing_ns + 2_000_000_000;
        for t in (landing_ns..hold_ns).step_by(FRAME_NS as usize) {
            let held = pending.advance(t, motion, false, false);
            assert!(held.active && held.hide_live_canvas && held.hero_opacity == 1.0 && held.hero_rect == Some(canvas), "the landed preview holds while tiles are pending at {t}: {held:?}");
        }
        let start_reveal = pending.advance(hold_ns, motion, true, false);
        assert!(start_reveal.active && !start_reveal.hide_live_canvas && start_reveal.hero_opacity == 1.0);
        let fading = pending.sample(hold_ns + 100_000_000, motion);
        assert!(!fading.hide_live_canvas && fading.hero_opacity > 0.05 && fading.hero_opacity < 0.8, "{fading:?}");
        assert!(!pending.advance(hold_ns + dur_ns(motion.open), motion, true, false).active);

        let mut slow = opened();
        for t in (landing_ns..landing_ns + 6_000_000_000).step_by(FRAME_NS as usize) {
            let held = slow.advance(t, motion, false, false);
            assert!(held.active && held.hide_live_canvas && held.hero_opacity == 1.0, "a slow canvas keeps the preview over it until it is ready, at {t}: {held:?}");
        }

        let mut touched = opened();
        touched.advance(landing_ns + 300_000_000, motion, false, false);
        assert!(touched.snap_for_input());
        assert!(touched.advance(landing_ns + 300_000_000 + FRAME_NS, motion, false, false).hide_live_canvas);
        let revealed = touched.advance(landing_ns + 300_000_000 + 2 * FRAME_NS, motion, true, true);
        assert!(!revealed.active && !revealed.hide_live_canvas && revealed.target == ScreenTarget::Primary, "permitted interruption during the hold reveals the canvas at once: {revealed:?}");

        let mut back = opened();
        back.advance(landing_ns + 300_000_000, motion, false, false);
        back.begin_close(Some((8, Some(tile))), canvas, false, landing_ns + 300_000_000, motion);
        let returning = back.advance(landing_ns + 300_000_000 + 4 * FRAME_NS, motion, false, false);
        assert!(returning.active && returning.target == ScreenTarget::Secondary && returning.hero_opacity == 1.0, "{returning:?}");
        assert!(returning.hero_rect.unwrap().width < canvas.width && returning.hero_rect.unwrap().width > tile.width, "Back during the hold flies the preview home: {returning:?}");
    }

    #[test]
    fn shared_element_close_sequences_chrome_and_has_zero_overshoot() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut sw = ScreenSwitch::new(ScreenTarget::Primary);
        sw.begin_close(Some((11, Some(tile))), canvas, false, 0, motion);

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
        sw.begin_close(Some((11, Some(tile))), canvas, false, 0, motion);
        sw.await_close_hero();
        let at_rest = ScreenSwitchSample { active: true, target: ScreenTarget::Secondary, ..ScreenSwitchSample::settled(ScreenTarget::Primary) };
        for step in 0..40 {
            assert_eq!(sw.advance(step * 10_000_000, motion, false, false), at_rest, "step {step}");
        }
        let ready_ns = 400_000_000;
        sw.note_close_hero_ready(ready_ns);
        let mut flying = ScreenSwitch::new(ScreenTarget::Primary);
        flying.begin_close(Some((11, Some(tile))), canvas, false, ready_ns, motion);
        for step in 0..60 {
            let now = ready_ns + step * 8_000_000;
            assert_eq!(sw.sample(now, motion), flying.sample(now, motion), "step {step}");
        }
        assert!(!sw.advance(ready_ns + dur_ns(motion.close), motion, false, false).active);

        let mut reversing = ScreenSwitch::new(ScreenTarget::Secondary);
        reversing.begin_open(Some((11, Some(tile))), canvas, false, true, 0, motion);
        reversing.begin_close(Some((11, Some(tile))), canvas, false, 50_000_000, motion);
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
        sw.begin_close(Some((11, Some(tile))), canvas, false, close_ns, motion);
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
        sw.begin_open(Some((9, Some(tile))), canvas, false, true, 0, motion);

        let rev_t = 90_000_000u64;
        let eps = 1_000_000u64;
        let before = sw.sample(rev_t - eps, motion);
        let at = sw.sample(rev_t, motion);
        let v_before = (at.hero_rect.unwrap().width - before.hero_rect.unwrap().width) / (eps as f32 * 1e-9);
        assert!(v_before > 1000.0, "opening must have strong upward velocity at reversal");

        sw.begin_close(Some((9, Some(tile))), canvas, false, rev_t, motion);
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
        sw.retarget(Some(rotated_tile), rotated_canvas, rev_t + 90_000_000, motion, |r, _| r);
        let after_rotate = sw.sample(rev_t + 100_000_000, motion);
        assert!(after_rotate.active);

        let settled = sw.advance(rev_t + 700_000_000, motion, false, false);
        assert!(!settled.active);
        assert_eq!(settled.target, ScreenTarget::Secondary);
    }

    #[test]
    fn retargeting_close_mid_flight_holds_settle_until_glide_finishes_and_ignores_unchanged_updates() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let canvas = Rect::new(200.0, 40.0, 800.0, 600.0);
        let slot_zero = Rect::new(40.0, 80.0, 180.0, 135.0);
        let slot_one = Rect::new(260.0, 80.0, 180.0, 135.0);
        let glide_ns = motion.retarget_glide.as_nanos() as u64;

        let mut sw = ScreenSwitch::new(ScreenTarget::Primary);
        sw.begin_close(Some((7, Some(slot_zero))), canvas, false, 0, motion);
        let mut travel_end_ns = 0u64;
        for step in 1..200u64 {
            let t = step * 8_000_000;
            if !sw.sample(t, motion).active {
                travel_end_ns = t;
                break;
            }
        }
        assert!(travel_end_ns > glide_ns, "close travel must outlast a late retarget window");

        let retarget_ns = travel_end_ns - glide_ns / 3;
        let _ = sw.advance(retarget_ns, motion, false, false);
        let before = sw.sample(retarget_ns, motion).hero_rect.expect("hero before retarget");
        sw.retarget(Some(slot_one), canvas, retarget_ns, motion, |r, _| r);
        assert_eq!(sw.sample(retarget_ns, motion).hero_rect, Some(before), "retarget starts continuously where hero was");

        let repeat_ns = retarget_ns + glide_ns / 2;
        let _ = sw.advance(repeat_ns, motion, false, false);
        let mid_before_repeat = sw.sample(repeat_ns, motion);
        assert!(mid_before_repeat.active, "close must stay active past travel_end while glide finishes");
        let probe = sw;
        sw.retarget(Some(slot_one), canvas, repeat_ns, motion, |r, _| r);
        assert_eq!(
            sw.sample(repeat_ns + glide_ns / 4, motion).hero_rect,
            probe.sample(repeat_ns + glide_ns / 4, motion).hero_rect,
            "unchanged repeat retarget must not alter glide trajectory"
        );

        let before_glide_end = sw.advance(retarget_ns + glide_ns - 8_000_000, motion, false, false);
        assert!(before_glide_end.active, "must still be gliding just before glide deadline");
        let last_rect = before_glide_end.hero_rect.expect("hero rect near end of glide");
        assert!(
            (last_rect.x - slot_one.x).abs() < 6.0 && (last_rect.y - slot_one.y).abs() < 6.0,
            "last hero frame {last_rect:?} must reach new slot {slot_one:?}"
        );

        let settled = sw.advance(retarget_ns + glide_ns + 1_000_000, motion, false, false);
        assert!(!settled.active, "unchanged repeat retarget must not extend glide deadline");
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
        sw.begin_open(Some((3, Some(tile))), stand_in, false, true, 0, motion);
        assert_eq!(sw.sample(ready_ns, motion).hero_rect, Some(stand_in));

        sw.retarget_open_canvas(loaded, ready_ns, motion);
        assert_eq!(sw.sample(ready_ns, motion).hero_rect, Some(stand_in), "the glide starts where the hero is");
        let mut previous = stand_in.width;
        for step in 1..(glide_ns / 8_000_000) {
            let sample = sw.advance(ready_ns + step * 8_000_000, motion, true, false);
            let width = sample.hero_rect.expect("hero stays up while it glides").width;
            assert!(width >= previous && width - previous <= (loaded.width - stand_in.width) * 0.5, "{previous} to {width}");
            assert!(sample.hide_live_canvas && sample.hero_opacity == 1.0, "{sample:?}");
            previous = width;
        }
        let landed = sw.advance(ready_ns + glide_ns, motion, true, false);
        assert_eq!(landed.hero_rect, Some(loaded));
        assert!(!landed.hide_live_canvas);
        assert!(!sw.advance(ready_ns + glide_ns + dur_ns(motion.open), motion, true, false).active);
    }

    #[test]
    fn shared_element_scrub_carries_velocity_and_reduced_motion_unchanged() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);

        let mut fast_flick = ScreenSwitch::new(ScreenTarget::Primary);
        fast_flick.scrub_close(Some((5, Some(tile))), canvas, ScrubSample { progress: 0.2, now_ns: 10_000_000 }, false, motion);
        fast_flick.scrub_close(Some((5, Some(tile))), canvas, ScrubSample { progress: 0.5, now_ns: 26_000_000 }, false, motion);
        assert!(fast_flick.is_scrubbing());
        let scrubbed = fast_flick.sample(26_000_000, motion);
        assert!(scrubbed.active && scrubbed.hero_rect.unwrap().width < canvas.width && scrubbed.hero_rect.unwrap().width > tile.width);
        fast_flick.commit_scrub(26_000_000, motion);

        let mut static_release = ScreenSwitch::new(ScreenTarget::Primary);
        static_release.scrub_close(Some((5, Some(tile))), canvas, ScrubSample { progress: 0.5, now_ns: 26_000_000 }, false, motion);
        static_release.commit_scrub(26_000_000, motion);

        let fast_next = fast_flick.sample(26_000_000 + 30_000_000, motion).hero_rect.unwrap();
        let static_next = static_release.sample(26_000_000 + 30_000_000, motion).hero_rect.unwrap();
        assert!(
            fast_next.width < static_next.width - 20.0,
            "flick velocity toward gallery must carry into commit_scrub: fast={fast_next:?}, static={static_next:?}"
        );

        let mut cancelled = ScreenSwitch::new(ScreenTarget::Primary);
        cancelled.scrub_close(Some((5, Some(tile))), canvas, ScrubSample { progress: 0.5, now_ns: 10_000_000 }, false, motion);
        cancelled.cancel_scrub(10_000_000, motion);
        assert_eq!(cancelled.target(), ScreenTarget::Primary);
        cancelled.snap_for_input();
        assert!(!cancelled.advance(10_000_000, motion, true, false).hide_live_canvas);
        assert!(!cancelled.advance(10_000_000 + dur_ns(motion.open), motion, true, false).active);

        let mut reduced = ScreenSwitch::new(ScreenTarget::Secondary);
        reduced.begin_open(Some((5, Some(tile))), canvas, true, true, 0, motion);
        let mid = reduced.sample(70_000_000, motion);
        assert_eq!(mid.hero_rect, Some(canvas));
        assert_eq!(mid.secondary_scale, 1.0);
        assert_eq!(mid.primary_chrome_scale, 1.0);
        assert!(reduced.advance(dur_ns(motion.reduced_fade), motion, false, false).hide_live_canvas);
        assert!(!reduced.advance(dur_ns(motion.reduced_fade), motion, true, false).hide_live_canvas);
        assert!(!reduced.advance(2 * dur_ns(motion.reduced_fade), motion, true, false).active);
    }

    const FRAME_NS: u64 = 16_666_667;
    const SAMPLE_NS: u64 = 4_000_000;

    struct Timeline {
        landed_ns: u64,
        samples: Vec<(u64, f32, ScreenSwitchSample)>,
    }

    fn timeline(mut sw: ScreenSwitch, opening: bool, motion: SharedElementMotion) -> Timeline {
        let mut samples = Vec::new();
        let mut landed_ns = None;
        for step in 0..=250 {
            let t = step * SAMPLE_NS;
            let s = sw.advance(t, motion, true, false);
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
    fn a_switch_fades_one_screen_out_before_the_other_comes_in() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        for tile_rect in [Some(Rect::new(40.0, 80.0, 200.0, 150.0)), None] {
            let mut open = ScreenSwitch::new(ScreenTarget::Secondary);
            open.begin_open(Some((1, tile_rect)), canvas, false, true, 0, motion);
            let open = timeline(open, true, motion);
            let mut close = ScreenSwitch::new(ScreenTarget::Primary);
            close.begin_close(Some((1, tile_rect)), canvas, false, 0, motion);
            let close = timeline(close, false, motion);
            let mut released = ScreenSwitch::new(ScreenTarget::Primary);
            released.scrub_close(Some((1, tile_rect)), canvas, ScrubSample { progress: 0.3, now_ns: 0 }, false, motion);
            released.commit_scrub(0, motion);
            let released = timeline(released, false, motion);
            for (line, opening) in [(&open, true), (&close, false), (&released, false)] {
                let flight: Vec<_> = line.samples.iter().filter(|(_, _, s)| s.active && s.hide_live_canvas).collect();
                assert!(flight.iter().all(|(_, _, s)| s.hides_tile == tile_rect.is_some()));
                assert!(flight.is_sorted_by(|a, b| if opening { a.2.secondary_opacity >= b.2.secondary_opacity } else { a.2.secondary_opacity <= b.2.secondary_opacity }));
                assert!(flight.is_sorted_by(|a, b| if opening { a.2.primary_chrome_opacity <= b.2.primary_chrome_opacity } else { a.2.primary_chrome_opacity >= b.2.primary_chrome_opacity }));
                for (t, _, s) in flight {
                    let shared = s.secondary_opacity.min(s.primary_chrome_opacity);
                    assert!(if opening { shared == 0.0 } else { shared < 0.1 }, "opening={opening} at {t}: {s:?}");
                }
            }
            assert!(open.landed_ns.abs_diff(dur_ns(motion.open)) <= FRAME_NS && close.landed_ns.abs_diff(dur_ns(motion.close)) <= FRAME_NS);
            assert!(open.samples.iter().any(|(t, _, s)| *t < open.landed_ns - 2 * FRAME_NS && s.primary_chrome_opacity > 0.98), "the panels don't wait for the picture's last few pixels");
            assert!(close.samples.iter().all(|(t, _, s)| *t < 100_000_000 || s.primary_chrome_opacity == 0.0));
        }
    }

    #[test]
    fn turning_round_continues_from_what_is_on_screen() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Some(Rect::new(40.0, 80.0, 200.0, 150.0));
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let fades = |s: ScreenSwitchSample| [s.secondary_opacity, s.primary_chrome_opacity];
        for reduced in [false, true] {
            for turn_ms in (0..400u64).step_by(20) {
                for opening in [true, false] {
                    let turn = turn_ms * 1_000_000;
                    let mut sw = ScreenSwitch::new(if opening { ScreenTarget::Primary } else { ScreenTarget::Secondary });
                    if opening {
                        sw.begin_close(Some((1, tile)), canvas, reduced, 0, motion);
                    } else {
                        sw.begin_open(Some((1, tile)), canvas, reduced, true, 0, motion);
                    }
                    let before = sw.sample(turn, motion);
                    if !before.has_layout_motion() { continue; }
                    if opening {
                        sw.begin_open(Some((1, tile)), canvas, reduced, true, turn, motion);
                    } else {
                        sw.begin_close(Some((1, tile)), canvas, reduced, turn, motion);
                    }
                    let mut previous = fades(before);
                    for step in 0..90 {
                        let next = fades(sw.advance(turn + step * FRAME_NS / 2, motion, true, false));
                        let moved = (next[0] - previous[0]).abs().max((next[1] - previous[1]).abs());
                        assert!(moved < if step == 0 { 1e-5 } else { 0.35 },
                            "opening={opening} reduced={reduced} turned at {turn_ms} ms, step {step}: {previous:?} to {next:?}");
                        previous = next;
                    }
                    assert_eq!(previous, if opening { [0.0, 1.0] } else { [1.0, 0.0] });
                }
            }
        }
    }

    #[test]
    fn panels_wait_for_their_glass_and_the_picture_waits_for_the_panels() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Some(Rect::new(40.0, 80.0, 200.0, 150.0));
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        for reduced in [false, true] {
            let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
            sw.begin_open(Some((1, tile)), canvas, reduced, false, 0, motion);
            let late = 2_000_000_000;
            for t in (0..=late).step_by(FRAME_NS as usize) {
                let s = sw.advance(t, motion, true, false);
                assert!(s.primary_chrome_opacity == 0.0 && s.hide_live_canvas, "reduced={reduced} at {t}: {s:?}");
            }
            sw.note_chrome_ready(late);
            sw.note_chrome_ready(late + CHROME_FADE_NS / 2);
            let half = sw.sample(late + CHROME_FADE_NS / 2, motion);
            assert!((half.primary_chrome_opacity - 0.5).abs() < 1e-5 && half.hide_live_canvas, "{half:?}");
            let shown = sw.advance(late + CHROME_FADE_NS, motion, true, false);
            assert!(shown.primary_chrome_opacity == 1.0 && !shown.hide_live_canvas, "{shown:?}");
        }
    }

    #[test]
    fn an_opening_fades_its_panels_in_once() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Some(Rect::new(40.0, 80.0, 200.0, 150.0));
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        for reduced in [false, true] {
            for chrome_ready in [false, true] {
                let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
                sw.begin_open(Some((1, tile)), canvas, reduced, chrome_ready, 0, motion);
                let (mut shown, mut t) = (Vec::new(), 0);
                while sw.is_animating() && t < 3_000_000_000 {
                    if t >= 100_000_000 { sw.note_chrome_ready(t); }
                    if t == 30 * FRAME_NS { sw.rebind_open(2, canvas.scale_about_center(0.9), t, motion); }
                    shown.push(sw.advance(t, motion, t >= 900_000_000, false).primary_chrome_opacity);
                    t += FRAME_NS;
                }
                assert!(!sw.is_animating() && shown.windows(2).all(|w| w[1] >= w[0]), "reduced={reduced} ready={chrome_ready}: {shown:?}");
            }
        }
        let mut sw = ScreenSwitch::new(ScreenTarget::Primary);
        sw.scrub_close(Some((1, tile)), canvas, ScrubSample { progress: 0.3, now_ns: 0 }, false, motion);
        let before = sw.sample(FRAME_NS, motion).primary_chrome_opacity;
        sw.cancel_scrub(FRAME_NS, motion);
        assert!(before > 0.0 && sw.sample(FRAME_NS, motion).primary_chrome_opacity >= before);
    }

    #[test]
    fn reduced_motion_switch_is_one_still_ease_in_out_cross_fade() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let mut open = ScreenSwitch::new(ScreenTarget::Secondary);
        open.begin_open(Some((1, Some(tile))), canvas, true, true, 0, motion);
        let mut close = ScreenSwitch::new(ScreenTarget::Primary);
        close.begin_close(Some((1, Some(tile))), canvas, true, 0, motion);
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
    fn opening_and_revealing_handoff_starts_on_advance_without_backdating() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 80.0, 200.0, 150.0);
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        for reduced in [false, true] {
            let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
            sw.begin_open(Some((9, Some(tile))), canvas, reduced, true, 0, motion);
            let stalled_t = 2_000_000_000u64;
            assert!(sw.sample(stalled_t, motion).hide_live_canvas, "read-only sample never speculatively reveals");
            let first = sw.advance(stalled_t, motion, true, false);
            assert!(first.active && !first.hide_live_canvas && first.hero_opacity == 1.0, "reduced={reduced}: reveal begins at first permitted sample without backdating: {first:?}");
            assert!(!sw.has_layout_motion() && sw.is_animating());
            let mut prev = first.hero_opacity;
            for delta_ms in [16u64, 48, 100, 180, 250, 320, 520] {
                let s = sw.advance(stalled_t + delta_ms * 1_000_000, motion, true, false);
                assert!(s.hero_opacity <= prev + 1e-6);
                prev = s.hero_opacity;
            }
            assert!(!sw.is_animating());
        }
    }

    #[test]
    fn fade_only_switch_keeps_live_canvas_visible_hides_no_tile_and_survives_retarget_and_scrub() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let canvas = Rect::new(0.0, 0.0, 1200.0, 900.0);
        let resized = Rect::new(0.0, 0.0, 900.0, 700.0);
        let first_card = Rect::new(40.0, 80.0, 200.0, 150.0);
        for reduced in [false, true] {
            let mut sw = ScreenSwitch::new(ScreenTarget::Primary);
            sw.begin_close(None, canvas, reduced, 0, motion);
            assert_eq!(sw.hero_key(), None);
            let mut saw_mid = false;
            for step in 0..=250 {
                let t = step * SAMPLE_NS;
                if step == 8 {
                    sw.retarget(Some(first_card), resized, t, motion, |r, _| r);
                    assert_eq!(sw.hero_key(), None);
                }
                let s = sw.advance(t, motion, false, false);
                if s.active {
                    saw_mid = true;
                    assert_eq!(s.hero_key, None);
                    assert_eq!(s.hero_rect, None);
                    assert_eq!(s.hero_opacity, 0.0);
                    assert!(!s.hides_tile);
                    assert!(!s.hide_live_canvas);
                } else {
                    assert_eq!(s.target, ScreenTarget::Secondary);
                    assert!(s.hide_live_canvas);
                    break;
                }
            }
            assert!(saw_mid);
            assert!(!sw.is_animating());

            sw.begin_open(None, resized, reduced, true, 2_000_000_000, motion);
            assert_eq!(sw.hero_key(), None);
            let mut reopened = false;
            for step in 0..=250 {
                let s = sw.advance(2_000_000_000 + step * SAMPLE_NS, motion, false, false);
                assert!(s.hero_rect.is_none() && !s.hides_tile && !s.hide_live_canvas);
                if !s.active {
                    assert_eq!(s.target, ScreenTarget::Primary);
                    reopened = true;
                    break;
                }
            }
            assert!(reopened);

            let mut scrub = ScreenSwitch::new(ScreenTarget::Primary);
            scrub.scrub_close(None, canvas, ScrubSample { progress: 0.4, now_ns: 0 }, reduced, motion);
            scrub.retarget(Some(first_card), resized, 16_000_000, motion, |r, _| r);
            let mid = scrub.sample(16_000_000, motion);
            assert!(mid.active && mid.hero_rect.is_none() && !mid.hides_tile && !mid.hide_live_canvas);
            let mut cancelled = scrub;
            cancelled.cancel_scrub(16_000_000, motion);
            let mut settled_primary = false;
            for step in 1..=250 {
                let s = cancelled.advance(16_000_000 + step * SAMPLE_NS, motion, true, false);
                assert!(s.hero_rect.is_none() && !s.hides_tile && !s.hide_live_canvas);
                if !s.active {
                    assert_eq!(s.target, ScreenTarget::Primary);
                    settled_primary = true;
                    break;
                }
            }
            assert!(settled_primary);

            scrub.commit_scrub(16_000_000, motion);
            let mut settled_secondary = false;
            for step in 1..=250 {
                let s = scrub.advance(16_000_000 + step * SAMPLE_NS, motion, false, false);
                if s.active {
                    assert!(s.hero_rect.is_none() && !s.hides_tile && !s.hide_live_canvas);
                } else {
                    assert_eq!(s.target, ScreenTarget::Secondary);
                    settled_secondary = true;
                    break;
                }
            }
            assert!(settled_secondary);
        }
    }

    #[test]
    fn primary_landed_holds_once_open_flight_and_chrome_finish_even_before_primary_ready() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 120.0, 220.0, 160.0);
        let canvas = Rect::new(0.0, 0.0, 1280.0, 800.0);
        let resized = Rect::new(10.0, 0.0, 1260.0, 800.0);
        for reduced in [false, true] {
            let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
            assert!(!sw.primary_landed(0, motion));
            sw.begin_open(Some((7, Some(tile))), canvas, reduced, false, 0, motion);
            assert!(!sw.primary_landed(16_000_000, motion));

            let mut t = 0u64;
            for _ in 0..80 {
                t += FRAME_NS;
                let _ = sw.advance(t, motion, false, false);
                assert!(!sw.primary_landed(t, motion), "reduced={reduced}: chrome not ready yet");
            }

            sw.note_chrome_ready(t);
            assert!(!sw.primary_landed(t, motion));
            t += CHROME_FADE_NS;
            let _ = sw.advance(t, motion, false, false);
            assert!(sw.primary_landed(t, motion), "reduced={reduced}: landed once travel and chrome finish");
            assert!(sw.is_animating() && !sw.needs_tick(motion), "reduced={reduced}: stationary hold stops ticking without retiring");

            sw.retarget_open_canvas(resized, t, motion);
            assert!(sw.primary_landed(t, motion), "reduced={reduced}: retarget glide must not un-land primary");

            t += FRAME_NS * 10;
            let _ = sw.advance(t, motion, true, false);
            assert!(sw.primary_landed(t, motion), "reduced={reduced}: stays landed during reveal");

            sw.begin_close(Some((7, Some(tile))), resized, reduced, t, motion);
            assert!(!sw.primary_landed(t, motion), "reduced={reduced}: closing un-lands primary");
        }
    }

    #[test]
    fn snap_and_interruption_preserve_unready_preview_and_cold_chrome_without_jumping() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 120.0, 220.0, 160.0);
        let canvas = Rect::new(0.0, 0.0, 1280.0, 800.0);
        for reduced in [false, true] {
            let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
            sw.begin_open(Some((7, Some(tile))), canvas, reduced, false, 0, motion);
            let _ = sw.advance(60_000_000, motion, false, false);
            assert!(sw.snap_for_input());
            let snapped = sw.sample(60_000_000, motion);
            assert!(snapped.active && snapped.hide_live_canvas, "reduced={reduced}: snap keeps preview covering canvas: {snapped:?}");
            assert_eq!(snapped.primary_chrome_opacity, 0.0, "reduced={reduced}: cold chrome must not jump on snap: {snapped:?}");
            assert!(!sw.snap_for_input(), "second snap at rest is a no-op");

            let cut_unready = sw.advance(76_000_000, motion, false, true);
            assert!(cut_unready.active && cut_unready.hide_live_canvas && cut_unready.primary_chrome_opacity == 0.0);

            let exposed = sw.advance(92_000_000, motion, true, true);
            assert!(exposed.active && !exposed.hide_live_canvas && exposed.hero_rect.is_none() && exposed.primary_chrome_opacity == 0.0, "reduced={reduced}: permitted interruption exposes live without jumping cold chrome: {exposed:?}");
            sw.note_chrome_ready(100_000_000);
            let half = sw.advance(100_000_000 + CHROME_FADE_NS / 2, motion, true, true);
            assert!(half.active && !half.hide_live_canvas && (half.primary_chrome_opacity - 0.5).abs() < 1e-4);
            let done = sw.advance(100_000_000 + CHROME_FADE_NS, motion, true, true);
            assert!(!done.active && done.target == ScreenTarget::Primary && done.primary_chrome_opacity == 1.0);

            let mut dissolving = ScreenSwitch::new(ScreenTarget::Secondary);
            dissolving.begin_open(Some((7, Some(tile))), canvas, reduced, true, 0, motion);
            let t_rev = 600_000_000u64;
            let rev = dissolving.advance(t_rev, motion, true, false);
            assert!(rev.active && !rev.hide_live_canvas && dissolving.needs_tick(motion));
            let cut = dissolving.advance(t_rev + FRAME_NS, motion, true, true);
            assert!(!cut.active && cut.target == ScreenTarget::Primary && !dissolving.is_animating(), "reduced={reduced}: interruption during dissolve settles at once");
        }
    }

    #[test]
    fn back_during_resize_glide_keeps_hero_rect_continuous() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let tile = Rect::new(40.0, 120.0, 220.0, 160.0);
        let canvas_a = Rect::new(0.0, 0.0, 1000.0, 700.0);
        let canvas_b = Rect::new(0.0, 0.0, 1400.0, 900.0);
        let mut sw = ScreenSwitch::new(ScreenTarget::Secondary);
        sw.begin_open(Some((7, Some(tile))), canvas_a, false, true, 0, motion);
        let hold_ns = 900_000_000u64;
        let held = sw.advance(hold_ns, motion, false, false);
        assert!(held.active && held.hide_live_canvas);
        sw.retarget_open_canvas(canvas_b, hold_ns, motion);
        let mid_ns = hold_ns + dur_ns(motion.retarget_glide) / 2;
        let before = sw.advance(mid_ns, motion, false, false).hero_rect.expect("mid-glide hero rect");
        assert!((before.width - canvas_b.width).abs() > 20.0, "must be halfway through resize glide: {before:?}");

        sw.begin_close(Some((7, Some(tile))), canvas_b, false, mid_ns, motion);
        let first_close = sw.advance(mid_ns, motion, true, false).hero_rect.expect("first closing hero rect");
        assert!(
            (first_close.x - before.x).abs() < 0.5
                && (first_close.y - before.y).abs() < 0.5
                && (first_close.width - before.width).abs() < 0.5
                && (first_close.height - before.height).abs() < 0.5,
            "first closing frame jumped from {before:?} to {first_close:?}"
        );
    }

    #[test]
    fn retarget_with_remaps_opening_closing_scrub_reverse_and_revealing_poses() {
        let motion = MotionTokens::DEFAULT.shared_element();
        let vp = [800.0f32, 800.0];
        let flip180 = |p: HeroPose, _: f32| p.turn_quarters(vp, vp, 1.0, 2);
        let rot90 = |p: HeroPose, _: f32| p.turn_quarters(vp, vp, 1.0, 1);
        let tile_a = Rect::new(40.0, 100.0, 200.0, 160.0);
        let canvas_a = Rect::new(0.0, 0.0, 800.0, 800.0);
        let tile_b = Rect::new(560.0, 540.0, 200.0, 160.0);
        let canvas_b = Rect::new(20.0, 20.0, 760.0, 760.0);
        let near = |a: HeroPose, b: HeroPose| (a.rect.x - b.rect.x).abs() < 0.5 && (a.rect.y - b.rect.y).abs() < 0.5 && (a.rect.width - b.rect.width).abs() < 0.5 && (a.rect.height - b.rect.height).abs() < 0.5 && wrap_degrees(a.degrees - b.degrees).abs() < 0.5;

        for reduced in [false, true] {
            let mut opening = ScreenSwitch::new(ScreenTarget::Secondary);
            opening.begin_open(Some((7, Some(tile_a))), canvas_a, reduced, true, 0, motion);
            let before = opening.advance(40_000_000, motion, false, false).hero_pose().unwrap();
            opening.retarget(Some(tile_b), canvas_b, 40_000_000, motion, flip180);
            let after = opening.sample(40_000_000, motion).hero_pose().unwrap();
            assert!(near(after, if reduced { HeroPose::from(canvas_b) } else { flip180(before, 0.0) }), "opening reduced={reduced}: got {after:?} vs {:?}", flip180(before, 0.0));
            let settled = opening.advance(2_000_000_000, motion, true, false);
            assert!(settled.target == ScreenTarget::Primary);

            let mut same_ep = ScreenSwitch::new(ScreenTarget::Secondary);
            same_ep.begin_open(Some((7, Some(tile_a))), canvas_a, reduced, true, 0, motion);
            let before_same = same_ep.advance(40_000_000, motion, false, false).hero_pose().unwrap();
            same_ep.retarget(Some(tile_a), canvas_a, 40_000_000, motion, flip180);
            let after_same = same_ep.sample(40_000_000, motion).hero_pose().unwrap();
            assert!(near(after_same, if reduced { HeroPose::from(canvas_a) } else { flip180(before_same, 0.0) }), "same-endpoint flip reduced={reduced}: got {after_same:?} vs {:?}", flip180(before_same, 0.0));

            let mut closing = ScreenSwitch::new(ScreenTarget::Primary);
            closing.begin_close(Some((7, Some(tile_a))), canvas_a, reduced, 0, motion);
            let before_c = closing.advance(40_000_000, motion, true, false).hero_pose().unwrap();
            closing.retarget(Some(tile_b), canvas_b, 40_000_000, motion, rot90);
            let after_c = closing.sample(40_000_000, motion).hero_pose().unwrap();
            assert!(near(after_c, if reduced { HeroPose::from(canvas_b) } else { rot90(before_c, 0.0) }), "closing reduced={reduced}: got {after_c:?} vs {:?}", rot90(before_c, 0.0));
            assert!(!closing.advance(2_000_000_000, motion, true, false).active);

            let mut scrub = ScreenSwitch::new(ScreenTarget::Primary);
            scrub.scrub_close(Some((7, Some(tile_a))), canvas_a, ScrubSample { progress: 0.45, now_ns: 0 }, reduced, motion);
            scrub.retarget(Some(tile_b), canvas_b, 20_000_000, motion, flip180);
            let s = scrub.sample(20_000_000, motion);
            assert!(s.active && s.hero_rect.is_some());
            scrub.commit_scrub(20_000_000, motion);
            assert!(!scrub.advance(2_000_000_000, motion, true, false).active);

            let mut rev = ScreenSwitch::new(ScreenTarget::Secondary);
            rev.begin_open(Some((7, Some(tile_a))), canvas_a, reduced, true, 0, motion);
            let _ = rev.advance(50_000_000, motion, false, false);
            rev.begin_close(Some((7, Some(tile_a))), canvas_a, reduced, 50_000_000, motion);
            let before_r = rev.advance(70_000_000, motion, true, false).hero_pose().unwrap();
            rev.retarget(Some(tile_b), canvas_b, 70_000_000, motion, flip180);
            let after_r = rev.sample(70_000_000, motion).hero_pose().unwrap();
            assert!(near(after_r, if reduced { HeroPose::from(canvas_b) } else { flip180(before_r, 0.0) }), "reverse reduced={reduced}: got {after_r:?}");

            let mut revealing = ScreenSwitch::new(ScreenTarget::Secondary);
            revealing.begin_open(Some((7, Some(tile_a))), canvas_a, reduced, true, 0, motion);
            let rev_t = 600_000_000u64;
            let at_reveal = revealing.advance(rev_t, motion, true, false);
            assert!(at_reveal.active && !at_reveal.hide_live_canvas && at_reveal.hero_rect == Some(canvas_a));
            revealing.retarget(Some(tile_b), canvas_b, rev_t + 16_000_000, motion, flip180);
            let remapped = revealing.sample(rev_t + 16_000_000, motion);
            assert!(remapped.active && !remapped.hide_live_canvas && remapped.hero_rect == Some(canvas_b), "revealing reduced={reduced} must retarget canvas rect: {remapped:?}");
            for step in 1..=20 {
                let _ = revealing.advance(rev_t + 16_000_000 + step * 25_000_000, motion, true, false);
            }
            assert!(!revealing.is_animating(), "revealing reduced={reduced} must settle after retarget");
        }

        let centered = HeroPose::new(Rect::new(105.5, 237.0, 200.0, 200.0), 15.0);
        let browser_q1 = centered.turn_quarters([411.0, 674.0], [786.0, 275.0], 1.0, 1);
        assert!(near(browser_q1, HeroPose::new(Rect::new(293.0, 37.5, 200.0, 200.0), -75.0)));

        let offset = HeroPose::new(Rect::new(185.5, 277.0, 120.0, 80.0), 30.0);
        let scaled_q1 = offset.turn_quarters([411.0, 674.0], [786.0, 275.0], 2.0 / 3.0, 1);
        assert!(near(
            scaled_q1,
            HeroPose::new(Rect::new(393.0 - 40.0 / 3.0 - 40.0, 137.5 - 80.0 / 3.0 - 80.0 / 3.0, 80.0, 160.0 / 3.0), -60.0),
        ));

        let sized = offset.turn_quarters([411.0, 674.0], [786.0, 275.0], 2.0 / 3.0, 0);
        assert!(near(sized.turn_quarters([786.0, 275.0], [786.0, 275.0], 1.0, 1), scaled_q1));
        let turned = offset.turn_quarters([411.0, 674.0], [411.0, 674.0], 1.0, 1);
        assert!(near(turned.turn_quarters([411.0, 674.0], [786.0, 275.0], 2.0 / 3.0, 0), scaled_q1));

        let resized_q2 = offset.turn_quarters([411.0, 674.0], [520.0, 600.0], 1.0, 2);
        assert!(near(resized_q2, HeroPose::new(Rect::new(260.0 - 40.0 - 60.0, 300.0 + 20.0 - 40.0, 120.0, 80.0), -150.0)));
    }
}
