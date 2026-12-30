use super::{Engine, Input, Shape, Tool};
use crate::{
    AlphaCutoffMode, AntiAliasingStrength, BlenderKind, BrushAccumulation, BrushBlendMode, BrushContact, BrushDryMedia, BrushDryPose, BrushGrain, BrushOptions,
    BrushSensor as Sensor, BrushSnapshot, BrushTarget as Target, BrushTransport, ColorMixSpace, GrainBlendMode, GrainPlacement, LiquifyMode,
    ResponseChannel as Channel, SecondColorSource, StrokePreviewParams, TaperClock, TaperMode, TiltGateChannel as Gate, WatercolorTip, WetTransparency,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use Fact::{Above, Is, Mixes, Not, NotTool, Off, On, OnEngine, PictureSecondColor, PlainTip, RuleBy, SecondColor, Texture, Tip, TipSecondColor};
use Field::{Amount, Count, Degrees, Number, OneMinus, Power15, Reversed, Slot, Switch, TiltStart, Words};
use Need::{Any, One, Strict};

pub const RECIPE_BYTES: usize = 1 << 20;
pub const PROCREATE_RECIPE_BYTES: usize = 16 << 20;
pub const NAME_LENGTH: usize = 256;
pub const PART_RULES: usize = 64;
pub const IMAGE_RULES: usize = 8;
pub const TIP_IMAGES: usize = 16;
pub const CURVE_POINTS: usize = 64;
pub const PRESSURE_CURVE_POINTS: usize = 4096;
pub const SOURCE_IMAGES: usize = 32;
pub const WEIGHT: [f64; 2] = [0.01, 100.0];
pub const SHARE: &str = "0 to 1 = 0 to 100%";
pub const FOLLOWS_TILT_START: Value = Value::Word("tilt_start");

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    Number(f64),
    Switch(bool),
    Word(&'static str),
    Point([f64; 5]),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Number,
    Switch,
    Choice,
    Point,
}

pub struct Word {
    pub id: &'static str,
    pub(super) put: fn(&mut BrushSnapshot),
}

type Place<T> = fn(&mut BrushSnapshot) -> &mut T;

#[derive(Clone, Copy)]
pub enum Field {
    Slot,
    Number(Place<f32>),
    Degrees(Place<f32>),
    OneMinus(Place<f32>),
    Power15(Place<f32>),
    Count(Place<u8>),
    Switch(Place<bool>),
    Reversed(Place<bool>),
    Words(&'static [Word]),
    Point(usize),
    TiltStart(Gate),
    Amount(Target, Sensor),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rules {
    No,
    PerStamp,
    PerPrint,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MainOnly {
    Color,
    Depth,
    Edge,
    Mixing,
    Path,
    Picture,
    Preview,
    Size,
}

impl MainOnly {
    pub const ALL: [Self; 8] = [Self::Color, Self::Depth, Self::Edge, Self::Mixing, Self::Path, Self::Picture, Self::Preview, Self::Size];

    pub const fn why(self) -> &'static str {
        match self {
            Self::Color => "the stroke has one color, the main brush's",
            Self::Depth => "Wet edge needs to know how deep inside the tip a pixel lies, and only the main brush keeps that",
            Self::Edge => "Burnt edge darkens the color, and only the main brush has one",
            Self::Mixing => "only the main brush mixes paint",
            Self::Path => "both brushes follow one smoothed stroke, the main brush's",
            Self::Picture => "only the joined stroke meets the picture under it",
            Self::Preview => "the picture in the brush list is drawn with the main brush's sample stroke",
            Self::Size => "its size follows the main brush's, by `size_ratio` and `size_offset_px`",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fact {
    Is(&'static str, &'static [&'static str]),
    Not(&'static str, &'static [&'static str]),
    On(&'static [&'static str]),
    Off(&'static [&'static str]),
    Above(&'static str),
    Mixes(bool),
    RuleBy(&'static str, Input),
    Texture,
    SecondColor,
    TipSecondColor,
    PictureSecondColor,
    PlainTip,
    Tip(&'static [Shape]),
    Images(usize),
    RandomOrder,
    Tool(&'static [Tool]),
    NotTool(&'static [Tool]),
    OnEngine(Engines),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Need {
    One(Fact),
    Any(&'static [&'static [Fact]]),
    Strict(Fact),
}

pub type Engines = u16;
const S: Engines = Engine::Stamp.bit();
const I: Engines = Engine::Ink.bit();
const D: Engines = Engine::DryMedia.bit();
const C: Engines = Engine::Watercolor.bit();
const M: Engines = Engine::Blend.bit();
const F: Engines = Engine::Filter.bit();
const L: Engines = Engine::Liquify.bit();
const R: Engines = Engine::Retouch.bit();
const P: Engines = Engine::Procreate.bit();
const ALL: Engines = S | I | D | C | M | F | L | R;

const NOT_YET: &str = "no control yet";
const NO_PAINT: &str = "only draws the picture in the brush list";

type Variation = (Engines, fn(Setting) -> Setting);

#[derive(Clone, Copy)]
pub struct Setting {
    pub id: &'static str,
    pub engines: Engines,
    pub unit: &'static str,
    pub min: f64,
    pub max: f64,
    pub whole: bool,
    pub default: Value,
    pub rules: Rules,
    pub target: Option<Target>,
    pub needs: &'static [Need],
    pub rule_needs: &'static [Need],
    pub word_needs: &'static [(&'static str, &'static [Need])],
    pub main_only: Option<MainOnly>,
    pub no_control: Option<(Engines, &'static str)>,
    pub means: &'static str,
    pub version: u8,
    pub(super) field: Field,
    varies: Option<Variation>,
}

impl Setting {
    const fn since(self, version: u8) -> Self { Self { version, ..self } }
    const fn whole(self) -> Self { Self { whole: true, ..self } }
    const fn per_print(self, target: Target) -> Self { Self { rules: Rules::PerPrint, target: Some(target), ..self } }
    const fn per_stamp(self, target: Target) -> Self { Self { rules: Rules::PerStamp, target: Some(target), ..self } }
    const fn needs(self, needs: &'static [Need]) -> Self { Self { needs, ..self } }
    const fn rule_needs(self, rule_needs: &'static [Need]) -> Self { Self { rule_needs, ..self } }
    const fn word_needs(self, word_needs: &'static [(&'static str, &'static [Need])]) -> Self { Self { word_needs, ..self } }
    const fn main_only(self, reason: MainOnly) -> Self { Self { main_only: Some(reason), ..self } }
    const fn no_control(self, engines: Engines, reason: &'static str) -> Self { Self { no_control: Some((engines, reason)), ..self } }
    const fn varies(self, engines: Engines, how: fn(Self) -> Self) -> Self { Self { varies: Some((engines, how)), ..self } }

    pub const fn kind(&self) -> Kind {
        match (self.field, self.default) {
            (_, Value::Switch(_)) => Kind::Switch,
            (Field::Words(_), _) => Kind::Choice,
            (Field::Point(_), _) => Kind::Point,
            _ => Kind::Number,
        }
    }

    pub const fn words(&self) -> &'static [Word] {
        if let Field::Words(words) = self.field { words } else { &[] }
    }

    pub fn read(&self, probe: &mut BrushSnapshot) -> Option<Value> { super::convert::value_of(probe, self, &mut Vec::new()) }

    pub fn write(&self, brush: &mut BrushSnapshot, value: Value) { super::compile::put(brush, self, value); }

    pub fn no_control_on(&self, engine: Engine) -> Option<&'static str> {
        self.no_control.filter(|(engines, _)| engines & engine.bit() != 0).map(|(_, reason)| reason)
    }

    pub fn on(self, engine: Engine) -> Option<Self> {
        if self.engines & engine.bit() == 0 { return None; }
        let varied = self.varies.filter(|(engines, _)| engines & engine.bit() != 0).map_or(self, |(_, how)| how(self));
        Some(if engine == Engine::Procreate { varied.on_procreate() } else { varied })
    }

    fn on_procreate(self) -> Self {
        let ruled = matches!(self.target, Some(Target::Pull | Target::Hardness | Target::Deposit));
        Self {
            rules: if ruled { Rules::PerStamp } else { Rules::No }, target: self.target.filter(|_| ruled),
            needs: if self.needs.contains(&TEXTURED) { &[TEXTURED] } else { &[] }, rule_needs: &[], word_needs: &[], ..self
        }
    }
}

const fn setting(id: &'static str, engines: Engines, default: Value, field: Field, means: &'static str) -> Setting {
    Setting {
        id, engines, unit: "", min: 0.0, max: 0.0, whole: false, default, rules: Rules::No, target: None, needs: &[], rule_needs: &[],
        word_needs: &[], main_only: None, no_control: None, means, version: 1, field, varies: None,
    }
}

#[allow(clippy::too_many_arguments)]
const fn number(
    id: &'static str, engines: Engines, unit: &'static str, min: f64, max: f64, default: f64, field: Field, means: &'static str,
) -> Setting {
    Setting { unit, min, max, ..setting(id, engines, Value::Number(default), field, means) }
}

const fn share(id: &'static str, engines: Engines, default: f64, field: Field, means: &'static str) -> Setting {
    number(id, engines, SHARE, 0.0, 1.0, default, field, means)
}

const fn switch(id: &'static str, engines: Engines, default: bool, field: Field, means: &'static str) -> Setting {
    setting(id, engines, Value::Switch(default), field, means)
}

const fn choice(id: &'static str, engines: Engines, default: &'static str, words: &'static [Word], means: &'static str) -> Setting {
    setting(id, engines, Value::Word(default), Words(words), means)
}

const fn point(id: &'static str, pose: usize, means: &'static str) -> Setting {
    Setting {
        unit: "width, height, middle height, rim slope, rim bend", min: 0.02, max: 8.0,
        ..setting(id, D, Value::Point([0.5, 0.5, 0.0, 0.5, 0.0]), Field::Point(pose), means)
    }
}

const fn tilt_start(id: &'static str, field: Field, means: &'static str) -> Setting {
    Setting { unit: "0 to 1", max: 1.0, ..setting(id, P, FOLLOWS_TILT_START, field, means) }
}

pub const POINT_ENDS: [[f64; 2]; 5] = [[0.02, 8.0], [0.02, 8.0], [0.0, 4.0], [0.0, 4.0], [0.0, 4.0]];

pub struct PressureCurve {
    pub id: &'static str,
    pub main_only: Option<MainOnly>,
    pub shapes: &'static str,
    pub(super) channel: Channel,
}

const fn curve(id: &'static str, channel: Channel, main_only: Option<MainOnly>, shapes: &'static str) -> PressureCurve {
    PressureCurve { id, main_only, shapes, channel }
}

pub(super) fn grain(b: &mut BrushSnapshot) -> &mut BrushGrain { b.grain.get_or_insert_default() }
pub(super) fn contact(b: &mut BrushSnapshot) -> &mut BrushContact { b.contact.get_or_insert_default() }
pub(super) fn options(b: &mut BrushSnapshot) -> &mut BrushOptions { Arc::make_mut(b.options.get_or_insert_default()) }
fn preview(b: &mut BrushSnapshot) -> &mut StrokePreviewParams { options(b).preview.get_or_insert_default() }

pub(super) fn transport(b: &mut BrushSnapshot) -> &mut BrushTransport {
    b.transport.get_or_insert(BrushTransport { water_load: 0.86, capacity: 1.0, pull_scale: 1.0 })
}

pub(super) fn dry(b: &mut BrushSnapshot) -> &mut BrushDryMedia {
    let upright = BrushDryPose { radii: [0.5; 2], relief: [0.0, 0.5, 0.0] };
    contact(b).dry.get_or_insert(BrushDryMedia { poses: [upright; 3], softness: 0.1, loading: 0.5, corner: 0.0, relief_offset: 0.0 })
}

macro_rules! words {
    ($b:ident => $place:expr, $owner:ident { $($id:literal $variant:ident),+ $(,)? }) => {{
        const WORDS: &[Word] = &[$(Word { id: $id, put: |$b| $place = $owner::$variant }),+];
        WORDS
    }};
}

macro_rules! blend_words {
    ($b:ident => $place:expr) => {
        words!($b => $place, BrushBlendMode {
            "normal" Normal, "multiply" Multiply, "screen" Screen, "add" Add, "subtract" Subtract, "darken" Darken, "lighten" Lighten,
            "overlay" Overlay, "behind" Behind, "soft_light" SoftLight, "color" Color, "color_burn" ColorBurn, "linear_burn" LinearBurn,
            "color_dodge" ColorDodge, "hard_light" HardLight, "vivid_light" VividLight, "linear_light" LinearLight, "pin_light" PinLight,
            "hard_mix" HardMix, "difference" Difference, "exclusion" Exclusion, "divide" Divide, "hue" Hue, "saturation" Saturation,
            "luminosity" Luminosity, "shade" Shade, "darker_color" DarkerColor, "lighter_color" LighterColor,
        })
    };
}

const TAPERS: &[Word] = &[
    Word { id: "off", put: |b| b.taper.mode = TaperMode::Off },
    Word { id: "fixed", put: |b| b.taper.mode = TaperMode::Fixed },
    Word { id: "share", put: |b| b.taper.mode = TaperMode::Proportional },
    Word { id: "auto", put: |b| (b.taper.mode, b.fixed_auto_taper) = (TaperMode::Auto, false) },
    Word { id: "auto_even", put: |b| (b.taper.mode, b.fixed_auto_taper) = (TaperMode::Auto, true) },
];

pub(super) const TEXTURED: Need = One(Texture);
const IN_CONTACT: Need = One(Is("grain_mode", &["contact"]));
const TEXTURE_SHOWS: Need = One(Above("grain_depth"));
const FOLLOWS: Need = One(Is("grain_placement", &["follows_stroke"]));
const STILL: Need = One(Not("grain_placement", &["follows_stroke"]));
const MOVING: Need = One(Is("grain_placement", &["moving"]));
const SCATTERS: Need = One(On(&["scatter_along", "scatter_across"]));
const BLOTS: Need = One(On(&["edge_roughness"]));
const PAINTS: Need = One(NotTool(&[Tool::Eraser]));
const STAMP_PAINTS: Need = Any(&[&[OnEngine(C | M | F)], &[NotTool(&[Tool::Eraser])]]);
const STAMP_MIXES: Need = Any(&[&[OnEngine(I | M | F)], &[Mixes(true)]]);
const FRESH_PAINT: Need = Any(&[&[OnEngine(I)], &[Above("charge")]]);
const DILUTES: Need = Any(&[&[OnEngine(I)], &[Above("charge")], &[On(&["mix_as_one"])]]);
const SEPARATE_MIX: Need = One(Off(&["mix_as_one"]));
const PICTURED: Need = Any(&[&[Tip(&[Shape::Images])], &[TipSecondColor]]);
const NOT_ROUND: Need = Any(&[&[Tip(&[Shape::Images, Shape::Rectangle])], &[TipSecondColor], &[On(&["aspect"])], &[OnEngine(D | C | R)]]);

pub const TEXTURE_NEEDS: &[Need] = &[Any(&[&[OnEngine(S | M)], &[On(&["paper_grip"])]])];
pub const TEXTURE_COLOR_NEEDS: &[Need] = &[One(PlainTip)];
pub const SECOND_COLOR_NEEDS: &[Need] = &[One(Is("secondary_color_source", &["brush"]))];
pub const TIP_SECOND_COLOR_NEEDS: &[Need] = &[PAINTS];
pub const ORDER_NEEDS: &[Need] = &[One(Fact::Images(2))];
pub const WEIGHT_NEEDS: &[Need] = &[One(Fact::RandomOrder)];
pub const RETOUCH_NEEDS: &[Need] = &[One(Fact::Tool(RETOUCH_TOOLS))];
pub const RETOUCH_TOOL_NEEDS: &[Need] = &[One(OnEngine(R))];
pub const RETOUCH_TOOLS: &[Tool] = &[Tool::Clone, Tool::Heal, Tool::SpotHeal];
pub const MIXING: [&str; 8] = ["charge", "dilution", "pull", "over_paint", "charge_depletion", "blur", "wetness_jitter", "mix_as_one"];

pub const SIZE_RATIO: Setting = number("size_ratio", S | P, "× the main brush's Brush size", 0.0, 100.0, 1.0, Slot,
    "How much of the main brush's Brush size the second brush takes on. At 0 it keeps its size when that slider moves.");
pub const SIZE_OFFSET: Setting = number("size_offset_px", S | P, "px", -32768.0, 32768.0, 0.0, Slot,
    "Pixels that are added to it at every Brush size, or taken away below 0.");
pub const JOIN_STRENGTH: Setting = share("strength", S | P, 1.0, Slot, "How much the join shows. At 0 the main brush paints alone.");
pub const TIP_COLOR_STRENGTH: Setting = share("strength", S, 1.0, Slot, "How much of the second color lies where the image is white.");

pub fn is_paper(id: &str) -> bool { id == "document" || crate::paper::is_builtin_paper_asset(&crate::paper::paper_asset_id(id)) }
pub fn settings() -> impl Iterator<Item = &'static Setting> { SETTINGS.iter().flat_map(|(_, rows)| *rows) }
pub fn procreate_settings() -> impl Iterator<Item = &'static Setting> { PROCREATE.iter().flat_map(|(_, rows)| *rows) }
pub fn procreate_setting(id: &str) -> Option<&'static Setting> { procreate_settings().find(|s| s.id == id) }
pub fn procreate_takes(target: Target, sensor: Sensor) -> bool {
    procreate_settings().any(|s| matches!(s.field, Field::Amount(to, by) if (to, by) == (target, sensor)))
        || settings().filter_map(|s| s.on(Engine::Procreate)).any(|s| s.rules != Rules::No && s.target == Some(target))
}
pub fn setting_on(engine: Engine, id: &str) -> Option<Setting> { settings().find(|s| s.id == id)?.on(engine) }
pub fn default_of(id: &str) -> Option<Value> { settings().find(|s| s.id == id).map(|s| s.default) }
pub fn version_of(engine: Engine, id: &str) -> u8 { settings().find(|s| s.id == id).map_or(1, |s| s.on(engine).unwrap_or(*s).version) }

pub const SETTINGS: &[(&str, &[Setting])] = &[
    ("Size and shape", &[
        number("size", ALL | P, "px", 0.01, 32768.0, 12.0, Number(|b| &mut b.diameter), "How wide the brush is, in pixels of the drawing.")
            .per_print(Target::Diameter).main_only(MainOnly::Size),
        switch("screen_size", S | I | D | M | F | R | P, false, Switch(|b| &mut options(b).screen_size),
            "Keeps the brush the size it has at 100% zoom while you zoom. `size` then counts pixels of the screen instead of the drawing.")
            .main_only(MainOnly::Size).since(2),
        number("aspect", S | I | D | C | M | F | L | R | P, "width ÷ height", 0.02, 50.0, 1.0, Number(|b| &mut b.aspect),
            "Squashes the tip into an oval. The slider shows how thick the oval is, compared with its length: 100% is round, 25% is 4 or 0.25 here.")
            .per_print(Target::Aspect)
            .varies(P, |s| Setting { min: 0.05, max: 20.0, means: "Flattens the tip. 1 is round, 4 and 0.25 both make it four times as wide as it is tall. The slider shows 25% for both, and 100% is round.", ..s }),
        number("angle", ALL | P, "°", -360.0, 360.0, 0.0, Degrees(|b| &mut b.angle_radians), "How far the tip is turned.")
            .per_print(Target::Rotation).needs(&[NOT_ROUND]).no_control(C, NOT_YET),
        number("follow_direction", ALL | P, "-1 to 1", -1.0, 1.0, 0.0, Number(|b| &mut b.shape.follow_direction),
            "How closely the tip turns with the stroke. Below 0 it turns the other way.")
            .needs(&[NOT_ROUND]),
        share("follow_tilt", ALL | P, 0.0, Number(|b| &mut b.shape.follow_tilt), "How closely the tip turns toward the side the pen leans to.")
            .needs(&[NOT_ROUND]).varies(P, |s| Setting { means: "Above 0.5 the tip turns toward the side the pen leans to.", ..s }).no_control(D, NOT_YET),
        share("follow_twist", ALL | P, 0.0, Number(|b| &mut b.shape.follow_twist), "How closely the tip turns when you roll the pen in your fingers.")
            .needs(&[NOT_ROUND]).varies(P, |s| Setting { means: "Above 0.5 the tip turns when you roll the pen in your fingers.", ..s }),
        switch("follow_stroke_start", S, false, Switch(|b| &mut b.shape.initial_direction), "The tip keeps the direction the stroke started in.")
            .needs(&[One(On(&["follow_direction", "scatter_along", "scatter_across", "shift_along", "shift_across"]))]).no_control(S, NOT_YET),
        share("size_jitter", S | I | C | P, 0.0, Number(|b| &mut b.shape.size_jitter), "Makes each print randomly larger or smaller.")
            .varies(P, |s| Setting { means: "Makes each print randomly smaller.", ..s }).no_control(C, NOT_YET),
        share("rotation_jitter", S | I | C | P, 0.0, Number(|b| &mut b.shape.rotation_jitter),
            "Turns each print by a random angle. At 1 it can land any way up.")
            .needs(&[NOT_ROUND]).no_control(C, NOT_YET),
        share("flip_x", S | P, 0.0, Number(|b| &mut b.shape.flip_x_probability), "How often a print is mirrored left to right.")
            .needs(&[PICTURED]),
        share("flip_y", S | P, 0.0, Number(|b| &mut b.shape.flip_y_probability), "How often a print is mirrored top to bottom.")
            .needs(&[PICTURED]),
    ]),
    ("Stroke", &[
        number("spacing", S | C | M | F | L | P, "× pressed width", 0.005, 10.0, 0.12, Number(|b| &mut b.spacing),
            "The gap between stamps, compared with the width of the brush.")
            .per_stamp(Target::Spacing).no_control(C, NOT_YET),
        number("spacing_offset_px", S, "px", 0.0, 16.0, 0.0, Number(|b| &mut b.path.spacing_offset_px),
            "Widens every gap by the same few pixels at any brush size.")
            .no_control(S, NOT_YET),
        share("spacing_jitter", S | P, 0.0, Number(|b| &mut b.path.spacing_jitter), "Makes the gaps between stamps uneven."),
        number("count", S | P, "prints", 1.0, 100.0, 1.0, Count(|b| &mut b.shape.count), "How many prints each stamp makes.")
            .whole().per_stamp(Target::Count).varies(P, |s| Setting { max: 16.0, ..s }),
        share("count_jitter", S | P, 0.0, Number(|b| &mut b.shape.count_jitter), "Randomly makes fewer prints at some stamps.")
            .needs(&[One(On(&["count"]))]),
        number("scatter_along", S | P, "× pressed width", 0.0, 16.0, 0.0, Number(|b| &mut b.path.jitter_along),
            "Spreads prints forward and back along the stroke.")
            .per_stamp(Target::ScatterAlong).varies(P, |s| Setting { unit: "× half the tip's diagonal", ..s }),
        number("scatter_across", S | P, "× pressed width", 0.0, 16.0, 0.0, Number(|b| &mut b.path.jitter_across),
            "Spreads prints to both sides of the stroke.")
            .per_stamp(Target::ScatterAcross).varies(P, |s| Setting { unit: "× half the tip's diagonal", ..s }),
        switch("scatter_radial", S | P, false, Switch(|b| &mut b.path.scatter_radial), "Scatters prints over a round patch around the pen.")
            .needs(&[SCATTERS]),
        number("scatter_bias", S | P, "-1 to 1", -1.0, 1.0, 0.0, Number(|b| &mut b.path.particle_bias),
            "Gathers scattered prints toward the middle or toward the edge.")
            .needs(&[SCATTERS]),
        number("timed_emission", S | L | P, "per second", 0.0, 1000.0, 0.0, Number(|b| &mut b.path.continuous_rate_hz),
            "How many stamps a second fall while the pen rests, like an airbrush. 0 turns it off.")
            .needs(&[Any(&[&[OnEngine(S)], &[Not("liquify_mode", &["push"])]])]),
        number("smoothing_strength", ALL | P, "0 to 1", 0.0, 1.0, 0.1, Number(|b| &mut b.stabilization.strength),
            "Smooths shaky lines. Higher values lag further behind the pen.")
            .main_only(MainOnly::Path),
        share("pressure_smoothing", ALL | P, 0.0, Number(|b| &mut b.stabilization.pressure_smoothing), "Evens out sudden changes in how hard you press.")
            .main_only(MainOnly::Path).no_control(ALL, NOT_YET),
        choice("taper", S | I | D, "off", TAPERS,
            "Whether strokes start and end in points. `fixed` measures them in brush sizes, `share` as a part of the stroke. `auto` and `auto_even` add them only when you draw without pen pressure; with `auto` a fast lift gives a longer end.")
            .needs(&[One(Mixes(false)), Any(&[&[Is("blend_mode", &["normal"])], &[Is("blend_mode", &["multiply"]), OnEngine(I)]]), Any(&[&[OnEngine(S | D)], &[Is("overlap", &["glaze"])]]), One(RuleBy("size", Input::Pressure))]).no_control(S | D, NOT_YET),
        number("taper_start_widths", S | I | D, "× brush size", 0.0, 200.0, 5.0, Number(|b| &mut b.taper.fixed_widths[0]),
            "How long the point at the start of a stroke is, for the Fixed taper type.")
            .needs(&[One(Is("taper", &["fixed"]))]),
        number("taper_start_share", S | I | D, "0 to 0.5 of the stroke", 0.0, 0.5, 0.3, Number(|b| &mut b.taper.proportional_shares[0]),
            "How much of the stroke the point at the start takes up, for the Proportional taper type.")
            .needs(&[One(Is("taper", &["share"]))]),
        number("taper_end_widths", S | I | D, "× brush size", 0.0, 200.0, 5.0, Number(|b| &mut b.taper.fixed_widths[1]),
            "How long the point at the end of a stroke is, for the Fixed taper type.")
            .needs(&[One(Is("taper", &["fixed"]))]),
        number("taper_end_share", S | I | D, "0 to 0.5 of the stroke", 0.0, 0.5, 0.3, Number(|b| &mut b.taper.proportional_shares[1]),
            "How much of the stroke the point at the end takes up, for the Proportional taper type.")
            .needs(&[One(Is("taper", &["share"]))]),
        share("taper_pointiness", S | I | D, 0.5, Number(|b| &mut b.taper.pointiness), "How sharp the points are.")
            .needs(&[One(Is("taper", &["fixed", "share"]))]),
        share("corner_sharpness", I, 0.0, Number(|b| &mut b.corner_sharpness), "Adds a point where the line turns sharply. 0 keeps corners round.")
            .needs(&[One(Tip(&[Shape::Round])), One(Off(&["aspect"])), One(Off(&["paper_grip"])), One(Off(&["streak_strength"]))])
            .since(2),
    ]),
    ("Tip", &[
        share("hardness", S | I | M | F | L | R | P, 0.82, Number(|b| &mut b.hardness), "How crisp the edge of a round tip is. Lower values blur it.")
            .per_stamp(Target::Hardness).needs(&[One(Tip(&[Shape::Round, Shape::Rectangle]))]),
        share("tilt_gradation", S | P, 0.0, Number(|b| &mut b.shape.tilt_gradation), "Fades one side of the tip as the pen leans."),
        number("shift_along", S, "× pressed width", -16.0, 16.0, 0.0, Number(|b| &mut b.path.shift[0]), "Moves the print forward along the stroke, or back when below 0.")
            .per_print(Target::ShiftAlong).no_control(S, NOT_YET),
        number("shift_across", S, "× pressed width", -16.0, 16.0, 0.0, Number(|b| &mut b.path.shift[1]), "Moves the print to the right of the stroke, or to the left when below 0.")
            .per_print(Target::ShiftAcross).no_control(S, NOT_YET),
        share("alpha_threshold", S | M | F | L | P, 0.0, Number(|b| &mut b.rendering.alpha_threshold),
            "Cuts away the faint parts of the paint for a solid edge. With Overlap `glaze` or `maximum` the cut is this times Flow.")
            .varies(P, |s| Setting { means: "Cuts away the faint parts of the paint for a solid edge.", ..s }).no_control(M | F | L, NOT_YET),
        switch("anti_aliasing", S | I | P, true, Switch(|b| &mut b.rendering.anti_aliasing), "Softens the jagged pixel steps along an edge.")
            .varies(I, |s| s.since(2)),
        choice("anti_aliasing_strength", S | I, "weak", words!(b => b.rendering.anti_aliasing_strength, AntiAliasingStrength { "weak" Weak, "medium" Medium, "strong" Strong }),
            "How wide the softened edge is.").needs(&[Strict(Off(&["anti_aliasing"]))]).since(2),
    ]),
    ("Texture", &[
        share("grain_depth", S | I | D | M | P, 1.0, Number(|b| &mut grain(b).depth), "How strongly the paper or texture shows in the stroke.")
            .per_print(Target::GrainDepth).needs(&[TEXTURED, One(Not("grain_mode", &["contact"])), Any(&[&[OnEngine(S | M)], &[On(&["paper_grip"])]])])
            .rule_needs(&[One(Not("grain_placement", &["whole_stroke"]))]).varies(I | D | M, |s| Setting { max: 2.0, ..s }).no_control(I | D, NOT_YET),
        choice("grain_placement", S | P, "each_stamp", words!(b => grain(b).placement, GrainPlacement { "whole_stroke" PerStroke, "each_stamp" CanvasFixed, "moving" Moving, "follows_stroke" FollowsStroke }),
            "What the texture sticks to: `whole_stroke` and `each_stamp` leave it still on the canvas, `moving` carries it with the brush, `follows_stroke` runs it along the stroke.")
            .needs(&[TEXTURED]).word_needs(&[("whole_stroke", &[One(Not("grain_mode", &["contact"]))])])
            .varies(P, |s| Setting { means: "What the texture sticks to: `whole_stroke` and `each_stamp` leave it still on the canvas, `moving` carries it with the brush.", field: Words(words!(b => grain(b).placement, GrainPlacement { "whole_stroke" PerStroke, "each_stamp" CanvasFixed, "moving" Moving })), ..s }),
        choice("grain_mode", S | P, "multiply", words!(b => grain(b).mode, GrainBlendMode { "multiply" Multiply, "subtract" Subtract, "height" Height, "linear_height" LinearHeight, "outline" Outline, "burn" Burn, "dodge" Dodge, "overlay" Overlay, "darken" Darken, "hard_mix" HardMix, "compare" Compare, "contact" Contact }),
            "How the texture breaks up the paint.")
            .needs(&[TEXTURED])
            .varies(P, |s| Setting { field: Words(words!(b => grain(b).mode, GrainBlendMode { "multiply" Multiply, "subtract" Subtract, "height" Height, "linear_height" LinearHeight, "outline" Outline, "burn" Burn, "dodge" Dodge, "overlay" Overlay, "darken" Darken, "hard_mix" HardMix, "compare" Compare, "linear_burn" LinearBurn, "divide" Divide })), ..s }),
        number("grain_fill_gaps", S, "×", 0.0, 4.0, 1.0, Number(|b| &mut grain(b).contact_fill),
            "How much paint reaches the gaps in the texture. Low values look dry, high values look wet.")
            .per_print(Target::GrainFillGaps).needs(&[TEXTURED, IN_CONTACT]),
        share("grain_interior_streaks", S, 0.0, Number(|b| &mut grain(b).interior_streaks), "How much of the texture stays visible inside the stroke.")
            .per_print(Target::GrainInteriorStreaks).needs(&[TEXTURED, IN_CONTACT, One(Is("overlap", &["build_up", "glaze"]))]),
        number("grain_edge_softness", S, "0.005 to 1", 0.005, 1.0, 0.08, Number(|b| &mut grain(b).edge_softness),
            "How softly each speck and streak of the texture fades at its edge.")
            .per_print(Target::GrainEdgeSoftness).needs(&[TEXTURED, IN_CONTACT]),
        number("grain_texture_width", S, "× pressed width", 0.05, 16.0, 1.0, Number(|b| &mut grain(b).texture_width),
            "How wide the texture lies across the stroke. Higher values make its streaks coarser.")
            .per_print(Target::GrainTextureWidth).needs(&[TEXTURED, FOLLOWS]),
        number("grain_repeat_length", S, "× pressed width", 0.25, 64.0, 8.0, Number(|b| &mut grain(b).repeat_length),
            "How far the stroke runs before the texture repeats.")
            .needs(&[TEXTURED, FOLLOWS]),
        switch("grain_start_at_stroke_start", S, false, Switch(|b| &mut grain(b).start_at_stroke_start),
            "Every stroke begins at the beginning of the texture.")
            .needs(&[TEXTURED, FOLLOWS]),
        switch("grain_repeat_across", S, false, Switch(|b| &mut grain(b).repeat_across), "Repeats the texture across the width of the stroke.")
            .needs(&[TEXTURED, FOLLOWS]),
        switch("grain_gaps_stay_empty", S, false, Switch(|b| &mut grain(b).gaps_stay_empty), "Keeps the deepest gaps free of paint however hard you press.")
            .needs(&[TEXTURED, IN_CONTACT]),
        share("grain_paper_tooth", S, 0.0, Number(|b| &mut grain(b).paper_tooth), "How much the drawing's own paper breaks up the stroke.")
            .needs(&[TEXTURED, IN_CONTACT]),
        number("grain_contact_gain", S, "×", 0.0, 4.0, 1.0, Number(|b| &mut grain(b).contact_gain),
            "How quickly the texture fills as you press. Higher values fill it with a lighter touch.")
            .needs(&[TEXTURED, IN_CONTACT]),
        number("grain_contact_contrast", S, "×", 0.0, 4.0, 1.0, Number(|b| &mut grain(b).contact_contrast),
            "How clearly the high spots of the texture catch paint before the low ones.")
            .needs(&[TEXTURED, IN_CONTACT]),
        number("grain_contact_rim_relief", S, "×", 0.0, 2.0, 0.25, Number(|b| &mut grain(b).contact_rim_relief),
            "How much drier the rim of the brush paints than its middle.")
            .needs(&[TEXTURED, IN_CONTACT]),
        number("grain_contact_rim_fade", S, "0.01 to 1", 0.01, 1.0, 0.15, Number(|b| &mut grain(b).contact_rim_fade),
            "How far that drier rim reaches into the stroke.")
            .needs(&[TEXTURED, IN_CONTACT]),
        number("grain_scale", S | P, "×", 0.05, 16.0, 1.0, Number(|b| &mut grain(b).scale), "Makes the texture pattern larger or smaller.")
            .needs(&[TEXTURED, STILL]).varies(P, |s| Setting { min: crate::MIN_GRAIN_SCALE as f64, ..s }),
        number("grain_rotation", S | P, "°", -360.0, 360.0, 0.0, Degrees(|b| &mut grain(b).rotation_radians), "Turns the texture pattern.")
            .needs(&[TEXTURED, STILL]),
        number("grain_brightness", S | P, "-1 to 1", -1.0, 1.0, 0.0, Number(|b| &mut grain(b).brightness),
            "Lightens or darkens the texture before it touches the paint.")
            .needs(&[TEXTURED]),
        number("grain_contrast", S | P, "-1 to 1", -1.0, 1.0, 0.0, Number(|b| &mut grain(b).contrast),
            "Strengthens or flattens the lights and darks of the texture.")
            .needs(&[TEXTURED]),
        switch("grain_invert", S | P, false, Switch(|b| &mut grain(b).invert), "Swaps the lights and darks of the texture.")
            .needs(&[TEXTURED]),
        switch("grain_new_position", S | P, false, Switch(|b| &mut grain(b).offset_jitter), "Starts each stroke at another place in the texture.")
            .needs(&[TEXTURED, STILL]),
        share("grain_grows", S, 0.0, Number(|b| &mut grain(b).scale_with_size), "How much the texture grows with a bigger brush.")
            .needs(&[TEXTURED, MOVING]),
        number("grain_turns", S | P, "-1 to 1", -1.0, 1.0, 0.0, Number(|b| &mut grain(b).rotate_with_stroke),
            "How much the texture turns as the stroke changes direction.")
            .needs(&[TEXTURED, MOVING]),
        switch("grain_keep_size", S, true, Reversed(|b| &mut grain(b).tilt_size_compression), "Stops the texture stretching when the pen leans.")
            .needs(&[TEXTURED, MOVING]),
    ]),
    ("Paint", &[
        share("flow", S | I | D | C | M | F | R | P, 0.9, Number(|b| &mut b.flow),
            "How densely each stamp covers what is under it. With Texture mode `contact` the slider is how much paint the brush carries, and rules fade the stamp.")
            .per_print(Target::Flow).varies(P, |s| Setting { means: "How densely each stamp covers what is under it.", ..s }).no_control(C, NOT_YET),
        share("opacity", S | I | D | C | M | F | R | P, 1.0, Number(|b| &mut b.opacity), "How solid one stroke can get, however often it crosses itself.").no_control(C, NOT_YET),
        share("stamp_opacity", S | I | D | C | R, 1.0, Number(|b| &mut b.stamp_opacity), "How solid each stamp is. Pressure and the other pen inputs fade the stroke here.")
            .per_stamp(Target::Opacity).no_control(S | I | D | C | R, NOT_YET),
        choice("overlap", S | I | R | P, "build_up", words!(b => b.rendering.accumulation, BrushAccumulation { "build_up" Flow, "glaze" Uniform, "maximum" Max, "gradual" Gradual }),
            "What happens where stamps of one stroke overlap: `build_up` gets denser each time, `glaze` stays even, `maximum` keeps the strongest stamp, `gradual` gets denser more slowly.")
            .word_needs(&[("maximum", &[One(OnEngine(S))]), ("gradual", &[One(OnEngine(S))])])
            .varies(P, |s| Setting { means: "What happens where stamps of one stroke overlap: `build_up` gets denser each time, `glaze` stays even, `maximum` keeps the strongest stamp, `gradual` gets denser more slowly, `capped` gets denser up to a limit set by how hard you press.", field: Words(words!(b => b.rendering.accumulation, BrushAccumulation { "build_up" Flow, "glaze" Uniform, "maximum" Max, "gradual" Gradual, "capped" Capped })), ..s }).no_control(I | R, NOT_YET),
        choice("blend_mode", S | I | P, "normal", blend_words!(b => b.rendering.blend_mode), "How the stroke combines with the picture under it.")
            .main_only(MainOnly::Picture).needs(&[PAINTS, Any(&[&[Mixes(false)], &[Is("blend_mode", &["behind"])], &[Not("wet_transparency", &["smear"])], &[On(&["mix_as_one"])]])]).no_control(I, NOT_YET),
        share("charge", S | P, 1.0, Number(|b| &mut b.wet_mix.charge),
            "How much of the color on the brush is new paint. The rest is what it picked up. At 0 the brush only moves paint that is already there.")
            .per_stamp(Target::Deposit).main_only(MainOnly::Mixing).needs(&[STAMP_PAINTS]),
        share("dilution", S | P, 0.0, Number(|b| &mut b.wet_mix.dilution),
            "Thins the paint so it goes on more transparent. Over clear canvas thinned paint still covers more than less paint does. At 1 no new paint goes on, only what the brush picks up.")
            .per_stamp(Target::Dilution).main_only(MainOnly::Mixing).needs(&[STAMP_PAINTS, DILUTES]),
        share("pull", S | C | M | F | P, 0.0, Number(|b| &mut b.wet_mix.pull), "How much color the brush picks up from the canvas and drags along.")
            .per_stamp(Target::Pull).main_only(MainOnly::Mixing)
            .needs(&[STAMP_PAINTS, Any(&[&[OnEngine(S | C | M)], &[Is("filter_kind", &["texture", "hue", "marbling", "painterly", "scatter"])]])]),
        number("over_paint", S, "-1 to 1", -1.0, 1.0, 0.0, Number(|b| &mut b.wet_mix.over_paint),
            "Changes the share of new paint where the canvas already has paint. At 0 the share is the one `charge` and `dilution` give. Below 0 it moves toward no new paint, which it reaches at -1. Above 0 it moves toward only new paint, which it reaches at 1.")
            .main_only(MainOnly::Mixing).needs(&[STAMP_PAINTS, FRESH_PAINT, SEPARATE_MIX]),
        share("average_pickup", S | P, 0.0, Number(|b| &mut b.wet_mix.average), "Mixes the picked-up paint across the tip into one color.")
            .main_only(MainOnly::Mixing).needs(&[STAMP_PAINTS, STAMP_MIXES, SEPARATE_MIX]),
        share("charge_depletion", S | I | P, 0.0, Number(|b| &mut b.wet_mix.charge_depletion),
            "How quickly the brush runs out of paint along the stroke. After a distance of `d` brush widths `exp(−Paint fade × d)` of it is left.")
            .main_only(MainOnly::Mixing)
            .needs(&[Any(&[&[OnEngine(I)], &[OnEngine(C | M | F)], &[NotTool(&[Tool::Eraser])]]), Any(&[&[OnEngine(I)], &[OnEngine(I | M | F)], &[Mixes(true)]]), FRESH_PAINT])
            .varies(I, |s| Setting { field: Number(|b| &mut contact(b).depletion), ..s }).no_control(I, NOT_YET),
        share("wetness_jitter", S | P, 0.0, Number(|b| &mut b.wet_mix.wetness_jitter),
            "Changes new paint and dilution together from stamp to stamp, by one random number.")
            .main_only(MainOnly::Mixing).needs(&[STAMP_PAINTS, STAMP_MIXES, FRESH_PAINT]),
        share("blur", S | P, 0.0, Number(|b| &mut b.wet_mix.blur), "Softens the color picked up from the canvas, measured on the tip.")
            .main_only(MainOnly::Mixing).needs(&[STAMP_PAINTS, STAMP_MIXES, SEPARATE_MIX]),
        choice("color_mixing", S | M | F | P, "paint", words!(b => b.wet_mix.mix_space, ColorMixSpace { "light" LinearRgb, "perceptual" Oklab, "classic" Classic, "paint" Paint }),
            "How two colors mix: `paint` like real paint, `light` like colored light, `perceptual` in even steps to the eye, `classic` as in older apps.")
            .main_only(MainOnly::Mixing)
            .needs(&[STAMP_PAINTS, STAMP_MIXES, Any(&[&[OnEngine(F)], &[Is("blend_mode", &["normal", "behind"])], &[Is("wet_transparency", &["smear"])]]), Any(&[&[OnEngine(S | M)], &[Not("filter_kind", &["dither"])]])]),
        choice("wet_transparency", S | P, "fill", words!(b => b.wet_mix.transparency, WetTransparency { "fill" Fill, "keep" Keep, "smear" Smear }),
            "What happens to clear areas: `fill` paints them, `keep` leaves them clear, `smear` drags the clearness along like paint.")
            .main_only(MainOnly::Mixing).needs(&[STAMP_PAINTS, STAMP_MIXES, SEPARATE_MIX]).word_needs(&[("smear", &[One(Not("blend_mode", &["behind"]))])]),
        switch("mix_as_one", S, false, Switch(|b| &mut b.wet_mix.mix_as_one),
            "Mixes one color across the whole tip on each stamp and thins or builds existing paint toward the stamp's opacity. With carried opacity `h`, target opacity is `T = (1 − dilution) + dilution × h` and new paint's share is `charge ÷ (charge + (1 − charge) × h)`.")
            .main_only(MainOnly::Mixing).needs(&[STAMP_PAINTS]).since(2),
        share("wet_edge", S | P, 0.0, Number(|b| &mut b.rendering.wet_edge),
            "Gathers paint along the edge of the stroke while you draw, like a wash that dries. The middle keeps its color.")
            .main_only(MainOnly::Depth)
            .needs(&[Any(&[&[Mixes(false)], &[Above("charge")], &[On(&["mix_as_one"])]]), Any(&[&[Mixes(false)], &[Is("wet_transparency", &["fill"])], &[On(&["mix_as_one"])]])])
            .varies(P, |s| Setting { main_only: None, means: "Lightens the middle of the stroke and keeps its edge dense, by Procreate's own curve.", ..s }),
    ]),
    ("Color", &[
        share("stamp_hue_jitter", S | I | D | C | P, 0.0, Number(|b| &mut b.color_dynamics.stamp_hue_jitter), "Shifts the hue of each print by a random amount.")
            .main_only(MainOnly::Color).needs(&[PAINTS]),
        share("stamp_saturation_jitter", S | I | D | C | P, 0.0, Number(|b| &mut b.color_dynamics.stamp_saturation_jitter),
            "Makes each print randomly more or less vivid.")
            .main_only(MainOnly::Color).needs(&[PAINTS]),
        share("stamp_lightness_jitter", S | I | D | C | P, 0.0, Number(|b| &mut b.color_dynamics.stamp_lightness_jitter), "Randomly lightens or darkens each print.")
            .main_only(MainOnly::Color).needs(&[PAINTS]).varies(P, |s| Setting { means: "Randomly lightens each print.", ..s }),
        share("stamp_secondary_jitter", S | I | D | C | P, 0.0, Number(|b| &mut b.color_dynamics.stamp_secondary_jitter),
            "Mixes a random amount of the second color into each print.")
            .main_only(MainOnly::Color).needs(&[PAINTS]),
        number("hue_shift", S | I | D | C, "-1 to 1 around the color wheel", -1.0, 1.0, 0.0, Slot,
            "Moves the color around the color wheel. 1 is all the way round.")
            .per_print(Target::Hue).main_only(MainOnly::Color).needs(&[PAINTS]).no_control(S | I | D | C, NOT_YET),
        number("saturation_shift", S | I | D | C, "-1 to 1", -1.0, 1.0, 0.0, Slot, "Makes the color more vivid, or grayer when below 0.")
            .per_print(Target::Saturation).main_only(MainOnly::Color).needs(&[PAINTS]).no_control(S | I | D | C, NOT_YET),
        number("lightness_shift", S | I | D | C, "-1 to 1", -1.0, 1.0, 0.0, Slot, "Makes the color lighter, or darker when below 0.")
            .per_print(Target::Lightness).main_only(MainOnly::Color).needs(&[PAINTS]).no_control(S | I | D | C, NOT_YET),
        share("second_color_mix", S | I | D | C, 0.0, Slot, "How much of the second color is mixed into the paint.")
            .per_print(Target::SecondaryColor).main_only(MainOnly::Color).needs(&[PAINTS]).no_control(S | I | D | C, NOT_YET),
        switch("classic_second_color_mix", S, false, Switch(|b| &mut b.color_dynamics.classic_second_color_mix),
            "Mixes the main and second colors by their RGB numbers in the drawing's color space, as older apps do, instead of like colored light.")
            .main_only(MainOnly::Color).needs(&[PAINTS]).since(2).no_control(S, NOT_YET),
        choice("secondary_color_source", S | I | D | C | P, "color_panel", words!(b => b.color_dynamics.secondary_color_source, SecondColorSource { "color_panel" ColorPanel, "brush" Brush }),
            "Takes the second color from the Color panel or from the brush itself.")
            .main_only(MainOnly::Color)
            .word_needs(&[("brush", &[One(SecondColor), Any(&[&[On(&["second_color_mix", "stamp_secondary_jitter"])], &[TipSecondColor], &[PictureSecondColor]])])]),
    ]),
    ("Paper contact", &[
        share("paper_grip", I | D, 0.0, Number(|b| &mut contact(b).paper), "How much the paper breaks up the line.")
            .needs(&[TEXTURED]).varies(D, |s| Setting { max: 3.0, ..s }).no_control(I | D, "paint only sees it times Texture strength, which reaches every result alone"),
        share("paper_pressure", I | D, 0.65, Number(|b| &mut contact(b).pressure_gain), "How easily pressing pushes the brush into the hollows of the paper.")
            .needs(&[Any(&[&[OnEngine(D)], &[On(&["paper_grip"])]])]).no_control(I | D, NOT_YET),
    ]),
    ("Ink", &[
        share("edge_roughness", I | C, 0.0, Number(|b| &mut contact(b).edge_roughness), "How much the ink blots along the edges.").no_control(I | C, NOT_YET),
        share("edge_size", I, 0.0, Number(|b| &mut contact(b).edge_relative),
            "How big the blots are, compared with the brush. At 0 the size in pixels counts instead.")
            .needs(&[BLOTS]).no_control(I, NOT_YET),
        number("edge_scale_px", I | C, "px", 0.25, 256.0, 2.0, Number(|b| &mut contact(b).edge_scale), "How big the blots are at any brush size.")
            .needs(&[BLOTS, Any(&[&[OnEngine(C)], &[Off(&["edge_size"])]])]).no_control(I | C, NOT_YET),
        number("streak_count", I | C, "hairs", 1.0, 128.0, 24.0, Number(|b| &mut contact(b).fibers), "How many hairs leave their own streak.")
            .needs(&[Any(&[&[OnEngine(C)], &[On(&["streak_strength"])]])]).no_control(I, NOT_YET),
        share("streak_strength", I, 0.0, Number(|b| &mut contact(b).fiber_strength), "How clearly the streaks of the hairs show.").no_control(I, NOT_YET),
        switch("straight_edge", I | R, false, Switch(|b| &mut contact(b).linear_edge), "Fades a soft edge evenly from solid to clear.")
            .needs(&[One(Tip(&[Shape::Round]))]).no_control(R, NOT_YET),
    ]),
    ("Dry media", &[
        point("point_upright", 0, "The worn shape of the pencil point with the pencil held upright.").no_control(D, NOT_YET),
        point("point_writing", 1, "The worn shape of the pencil point with the pencil held as for writing (40° lean).").no_control(D, NOT_YET),
        point("point_side", 2, "The worn shape of the pencil point with the pencil on its side (60° lean).").no_control(D, NOT_YET),
        number("point_softness", D, "0.005 to 0.8", 0.005, 0.8, 0.1, Number(|b| &mut dry(b).softness),
            "How softly the mark fades where the point lifts off the paper."),
        share("material_hardness", D, 0.5, Number(|b| &mut dry(b).loading), "Harder leads and chalks need more pressure to go dark."),
        share("point_corner", D, 0.0, Number(|b| &mut dry(b).corner), "Cuts the round point into a flat one with corners, like a chalk stick.").no_control(D, NOT_YET),
        number("point_shift", D, "× half the brush size", -1.0, 1.0, 0.0, Number(|b| &mut dry(b).relief_offset),
            "Moves the darkest part of the mark off the middle of the stroke.")
            .needs(&[Strict(Off(&["point_corner"]))]).no_control(D, NOT_YET),
    ]),
    ("Watercolor", &[
        choice("watercolor_tip", C, "round", words!(b => b.shape.watercolor_tip, WatercolorTip { "round" Round, "flat" Flat, "mop" Mop, "rigger" Rigger, "filbert" Filbert }),
            "The shape of the brush hairs on the paper."),
        share("watercolor_strength", C, 1.0, Power15(|b| &mut b.wet_mix.amount_of_paint), "How strong the color is. 0 paints with clean water.").no_control(C, NOT_YET),
        share("watercolor_edge_softness", C, 0.0, OneMinus(|b| &mut b.hardness), "How soft the edges of the wash are."),
        share("water_load", C, 0.86, Number(|b| &mut transport(b).water_load), "How much water each stroke leaves on the paper."),
        number("watercolor_capacity", C, "×", 0.01, 16.0, 1.0, Number(|b| &mut transport(b).capacity),
            "How much paint the hairs carry before the stroke runs dry.")
            .no_control(C, NOT_YET),
        number("watercolor_pull_scale", C, "×", 0.0, 4.0, 1.0, Number(|b| &mut transport(b).pull_scale), "How strongly the brush drags wet color along.").no_control(C, NOT_YET),
        share("watercolor_character", C, 0.25, Number(|b| &mut contact(b).fiber_strength), "How clearly bristle marks show in the stroke.").no_control(C, NOT_YET),
        number("watercolor_ridge", C, "×", 0.0, 4.0, 1.0, Number(|b| &mut contact(b).ridge), "How clearly the hairs leave darker lines in the wash."),
        number("watercolor_hair_drag", C, "×", 0.0, 4.0, 1.0, Number(|b| &mut contact(b).hair_drag), "How much each hair pulls the water into streaks.").no_control(C, NOT_YET),
    ]),
    ("Blend", &[
        choice("blend_kind", M, "soft", words!(b => b.blender.kind, BlenderKind { "soft" Soft, "bristle" Bristle, "knife" Knife }),
            "What the brush does to the paint.")
            .no_control(M, NOT_YET),
        share("spread", M, 0.15, Number(|b| &mut b.blender.reach), "How far around the tip it gathers color.")
            .needs(&[One(Not("blend_kind", &["knife"]))]),
        number("blend_rate", M | F, "×", 0.0, 1000.0, 3.0, Number(|b| &mut b.blender.rate), "How quickly colors blend as you rub."),
        share("streaks", M, 0.0, Number(|b| &mut b.blender.character), "How streaky the blended paint looks."),
        share("streak_fineness", M, 0.0, Number(|b| &mut b.blender.scale), "How fine the streaks across the brush are.")
            .needs(&[Any(&[&[On(&["streaks"])], &[Is("blend_kind", &["knife"]), Texture]])]).no_control(M, NOT_YET),
        number("blend_pressure", M, "×", 0.0, 16.0, 1.4, Number(|b| &mut b.blender.pressure_gain), "How easily pressing pushes the blender into the paper.")
            .needs(&[TEXTURED, TEXTURE_SHOWS]).no_control(M, NOT_YET),
        number("blend_contact_softness", M, "0.001 to 1", 0.001, 1.0, 0.1, Number(|b| &mut b.blender.engagement),
            "How softly the blending fades where the tip lifts off the paper.")
            .needs(&[TEXTURED, TEXTURE_SHOWS]).no_control(M, NOT_YET),
        share("blend_rim", M, 0.4, Number(|b| &mut b.blender.recess), "How much less the rim of the tip blends than its middle.")
            .needs(&[TEXTURED, TEXTURE_SHOWS]).no_control(M, NOT_YET),
        number("blend_lift", M, "×", 0.0, 16.0, 0.0, Number(|b| &mut b.blender.lift), "How much paint it wipes off the canvas.")
            .needs(&[One(Is("blend_kind", &["soft"]))]).no_control(M, NOT_YET),
    ]),
    ("Filter", &[
        choice("filter_kind", F, "blur", words!(b => b.blender.kind, BlenderKind { "blur" Blur, "sharpen" Sharpen, "texture" TextureKeeping, "hue" Hue, "comb" Comb, "marbling" Marbling, "dither" Dither, "painterly" Painterly, "crystal" Crystal, "scatter" Scatter }),
            "How the brush changes the picture under it.")
            .no_control(F, NOT_YET),
        share("radius", F, 0.15, Number(|b| &mut b.blender.reach), "How far around each point it looks, compared with the brush.")
            .needs(&[One(Not("filter_kind", &["marbling"]))]),
        number("cell_size", F, "px", 1.0, 50.0, 1.0, Number(|b| &mut b.blender.cell_size), "The size of the dots or grains.")
            .whole().needs(&[One(Is("filter_kind", &["dither", "scatter"]))]),
        number("sharpness", F, "×", 0.0, 4.0, 0.0, Number(|b| &mut b.blender.character), "How strongly edges are sharpened.")
            .needs(&[One(Is("filter_kind", &["sharpen"]))]),
        share("texture_kept", F, 0.0, Number(|b| &mut b.blender.character), "How much fine texture survives blending.")
            .needs(&[One(Is("filter_kind", &["texture"]))]),
        share("detail_size", F, 0.0, Number(|b| &mut b.blender.scale), "The size of the texture that blending keeps, compared with the brush.")
            .needs(&[One(Is("filter_kind", &["texture"]))]),
        share("blend_lightness", F, 0.0, Number(|b| &mut b.blender.character), "How much lightness blends along with hue.")
            .needs(&[One(Is("filter_kind", &["hue"]))]),
        number("swirl", F, "×", 0.0, 4.0, 0.0, Number(|b| &mut b.blender.character), "How strongly the paint swirls.")
            .needs(&[One(Is("filter_kind", &["marbling"]))]),
        share("swirl_size", F, 0.0, Number(|b| &mut b.blender.scale), "How big each swirl is, compared with the brush.")
            .needs(&[One(Is("filter_kind", &["marbling"]))]),
        share("edge_keeping", F, 0.0, Number(|b| &mut b.blender.character), "Keeps edges sharp while blending.")
            .needs(&[One(Is("filter_kind", &["comb"]))]),
        share("crystal_size", F, 0.0, Number(|b| &mut b.blender.scale), "How big each crystal is, compared with the brush.")
            .needs(&[One(Is("filter_kind", &["crystal"]))]),
        number("stretch", F, "×", 0.0, 4.0, 0.0, Number(|b| &mut b.blender.character), "How long the dabs or crystals are along the stroke.")
            .needs(&[One(Is("filter_kind", &["painterly", "crystal"]))]),
        share("grit", F, 0.0, Number(|b| &mut b.blender.character), "How hard each moved grain stands out. At 0 the grains blend with the color under them.")
            .needs(&[One(Is("filter_kind", &["scatter"]))]),
    ]),
    ("Liquify", &[
        choice("liquify_mode", L, "push", words!(b => b.deform.mode, LiquifyMode { "push" Push, "twirl_counterclockwise" TwirlCounterclockwise, "twirl_clockwise" TwirlClockwise, "pinch" Pinch, "expand" Expand, "crystals" Crystals, "edge" Edge, "reconstruct" Reconstruct }),
            "What the brush does to the picture: pushes, twirls, pinches or expands it, breaks it into crystals, warps along edges, or restores it.")
            .word_needs(&[("crystals", &[One(Above("distortion"))])]).no_control(L, NOT_YET),
        share("strength", L, 0.5, Number(|b| &mut b.deform.strength), "How strongly each stamp warps the picture.")
            .per_stamp(Target::DeformStrength),
        share("momentum", L, 0.0, Number(|b| &mut b.deform.momentum), "Keeps the warp moving a little after you lift the pen.")
            .needs(&[One(Not("liquify_mode", &["reconstruct"]))]),
        share("distortion", L, 0.0, Number(|b| &mut b.deform.distortion), "Makes the warp rough and uneven.")
            .needs(&[One(Not("liquify_mode", &["reconstruct"]))]),
    ]),
];

pub const PROCREATE: &[(&str, &[Setting])] = &[
    ("Size and opacity range", &[
        number("min_size", P, "px", 0.0, 32768.0, 0.0, Number(|b| &mut b.bounds.minimum_size),
            "How thin the brush can get. With Size by pressure at 1, the lightest touch is this wide. A smaller Brush size lowers it."),
        number("max_size", P, "px", 0.01, 32768.0, 256.0, Number(|b| &mut b.bounds.maximum_size),
            "How wide the brush can get. A larger Brush size raises it."),
        share("min_opacity", P, 0.0, Number(|b| &mut b.bounds.minimum_opacity), "How solid the paint stays at the lightest touch."),
        share("max_opacity", P, 1.0, Number(|b| &mut b.bounds.maximum_opacity), "How solid the paint gets when you press hard, with Flow at 100%."),
    ]),
    ("Pressure, speed and tilt", &[
        number("size_by_pressure", P, "-1 to 1", -1.0, 1.0, 0.0, Amount(Target::Diameter, Sensor::Pressure),
            "How much thinner a light touch paints. Below 0, pressing makes the brush thinner."),
        number("size_by_speed", P, "-1 to 1", -1.0, 1.0, 0.0, Amount(Target::Diameter, Sensor::Speed),
            "How much thinner fast strokes get. Below 0, slow strokes get thinner."),
        share("size_by_tilt", P, 0.0, Number(|b| &mut options(b).size_tilt), "How much wider the brush gets as the pen leans."),
        share("tilt_compression", P, 1.0, Number(|b| &mut options(b).tilt_compression),
            "How much of that extra width is lost when you draw across the way the pen leans."),
        number("opacity_by_pressure", P, "-1 to 1", -1.0, 1.0, 0.0, Amount(Target::Opacity, Sensor::Pressure),
            "How much fainter a light touch paints. Below 0, pressing makes the paint fainter."),
        number("opacity_by_speed", P, "-1 to 1", -1.0, 1.0, 0.0, Amount(Target::Opacity, Sensor::Speed),
            "How much fainter fast strokes get. Below 0, slow strokes get fainter."),
        share("opacity_by_tilt", P, 0.0, Amount(Target::Opacity, Sensor::TiltMagnitude), "How much the paint fades as the pen leans."),
        share("flow_by_pressure", P, 0.0, Amount(Target::Flow, Sensor::Pressure), "How much less paint a light touch puts down."),
        share("bleed_by_pressure", P, 0.0, Number(|b| &mut options(b).bleed[0]),
            "A light touch paints only the densest parts of the tip, pressing fills in the rest."),
        share("bleed_by_tilt", P, 0.0, Number(|b| &mut options(b).bleed[1]), "As the pen leans, dense parts of the tip turn solid and faint parts drop out."),
        number("roundness_by_pressure", P, "-1 to 1", -1.0, 1.0, 0.0, Number(|b| &mut options(b).pressure_roundness_amount),
            "How much a light touch flattens the tip. Below 0 it makes the tip taller."),
        number("roundness_by_tilt", P, "-1 to 1", -1.0, 1.0, 0.0, Number(|b| &mut options(b).tilt_roundness_amount),
            "How much the tip flattens as the pen leans. Below 0 the tip gets taller."),
        share("roundness_upright", P, 1.0, Number(|b| &mut options(b).tilt_roundness_max), "How round the tip is while the pen is upright."),
        number("hue_by_pressure", P, "-1 to 1", -1.0, 1.0, 0.0, Amount(Target::Hue, Sensor::Pressure), "Moves the color around the color wheel as you press.")
            .main_only(MainOnly::Color),
        number("hue_by_tilt", P, "-1 to 1", -1.0, 1.0, 0.0, Amount(Target::Hue, Sensor::TiltMagnitude),
            "Moves the color around the color wheel as the pen leans.")
            .main_only(MainOnly::Color),
        number("saturation_by_pressure", P, "-1 to 1", -1.0, 1.0, 0.0, Amount(Target::Saturation, Sensor::Pressure),
            "Makes the color more vivid, or grayer when below 0, as you press.")
            .main_only(MainOnly::Color),
        number("saturation_by_tilt", P, "-1 to 1", -1.0, 1.0, 0.0, Amount(Target::Saturation, Sensor::TiltMagnitude),
            "Makes the color more vivid, or grayer when below 0, as the pen leans.")
            .main_only(MainOnly::Color),
        number("lightness_by_pressure", P, "-1 to 1", -1.0, 1.0, 0.0, Amount(Target::Lightness, Sensor::Pressure),
            "Makes the color lighter, or darker when below 0, as you press.")
            .main_only(MainOnly::Color),
        number("lightness_by_tilt", P, "-1 to 1", -1.0, 1.0, 0.0, Amount(Target::Lightness, Sensor::TiltMagnitude),
            "Makes the color lighter, or darker when below 0, as the pen leans.")
            .main_only(MainOnly::Color),
        number("second_color_by_pressure", P, "-1 to 1", -1.0, 1.0, 0.0, Amount(Target::SecondaryColor, Sensor::Pressure),
            "Mixes in the second color as you press.")
            .main_only(MainOnly::Color),
        number("second_color_by_tilt", P, "-1 to 1", -1.0, 1.0, 0.0, Amount(Target::SecondaryColor, Sensor::TiltMagnitude),
            "Mixes in the second color as the pen leans.")
            .main_only(MainOnly::Color),
        share("size_pressure_lag", P, 0.0, Number(|b| &mut options(b).lane_response[0]), "How slowly size follows a change in pressure during fast strokes."),
        share("opacity_pressure_lag", P, 0.0, Number(|b| &mut options(b).lane_response[1]),
            "How slowly opacity follows a change in pressure during fast strokes."),
        share("bleed_pressure_lag", P, 0.0, Number(|b| &mut options(b).lane_response[2]),
            "How slowly bleed follows a change in pressure during fast strokes."),
        share("roundness_pressure_lag", P, 0.0, Number(|b| &mut options(b).lane_response[3]),
            "How slowly roundness follows a change in pressure during fast strokes."),
        share("pressure_lag", P, 0.0, Number(|b| &mut options(b).lane_response[4]), "The same for everything else that pressure changes."),
        share("finger_pressure", P, 1.0, Number(|b| &mut options(b).finger_pressure[0]), "How hard a finger presses when fingers are set to press.")
            .main_only(MainOnly::Path),
        share("finger_pressure_erasing", P, 1.0, Number(|b| &mut options(b).finger_pressure[2]), "The same while the brush erases.")
            .main_only(MainOnly::Path),
    ]),
    ("Where tilt starts", &[
        number("tilt_start", P, "0 to 1", 0.0, 1.0, 0.1, Number(|b| &mut options(b).global_tilt_angle),
            "How early a leaning pen counts as tilted: 0 at 56° of lean, 1 as soon as it leans."),
        switch("scatter_across_with_tilt", P, false, Switch(|b| &mut options(b).tilt_gates.entry(Gate::ScatterAcross).or_default().enabled),
            "Leaves out Scatter across while the pen is upright and brings it in as the pen leans."),
        switch("scatter_along_with_tilt", P, false, Switch(|b| &mut options(b).tilt_gates.entry(Gate::ScatterAlong).or_default().enabled),
            "Leaves out Scatter along while the pen is upright and brings it in as the pen leans."),
        switch("count_with_tilt", P, false, Switch(|b| &mut options(b).tilt_gates.entry(Gate::StampCount).or_default().enabled),
            "Paints one print while the pen is upright and more as it leans."),
        switch("grain_depth_with_tilt", P, false, Switch(|b| &mut options(b).tilt_gates.entry(Gate::GrainDepth).or_default().enabled),
            "Weakens the texture as the pen leans."),
        switch("stamp_hue_jitter_with_tilt", P, false, Switch(|b| &mut options(b).tilt_gates.entry(Gate::HueJitter).or_default().enabled),
            "Leaves out Hue variation while the pen is upright and brings it in as the pen leans.")
            .main_only(MainOnly::Color),
        switch("stamp_saturation_jitter_with_tilt", P, false, Switch(|b| &mut options(b).tilt_gates.entry(Gate::SaturationJitter).or_default().enabled),
            "Leaves out Saturation variation while the pen is upright and brings it in as the pen leans.")
            .main_only(MainOnly::Color),
        switch("stamp_lightness_jitter_with_tilt", P, false, Switch(|b| &mut options(b).tilt_gates.entry(Gate::LightnessJitter).or_default().enabled),
            "Leaves out Lightness variation while the pen is upright and brings it in as the pen leans.")
            .main_only(MainOnly::Color),
        switch("stamp_darkness_jitter_with_tilt", P, false, Switch(|b| &mut options(b).tilt_gates.entry(Gate::DarknessJitter).or_default().enabled),
            "Leaves out Darkness variation while the pen is upright and brings it in as the pen leans.")
            .main_only(MainOnly::Color),
        switch("stamp_secondary_jitter_with_tilt", P, false, Switch(|b| &mut options(b).tilt_gates.entry(Gate::SecondaryColorJitter).or_default().enabled),
            "Leaves out Second color variation while the pen is upright and brings it in as the pen leans.")
            .main_only(MainOnly::Color),
        tilt_start("scatter_across_tilt_start", TiltStart(Gate::ScatterAcross), "Its own Tilt starts for Scatter across."),
        tilt_start("scatter_along_tilt_start", TiltStart(Gate::ScatterAlong), "Its own Tilt starts for Scatter along."),
        tilt_start("count_tilt_start", TiltStart(Gate::StampCount), "Its own Tilt starts for Copies."),
        tilt_start("grain_depth_tilt_start", TiltStart(Gate::GrainDepth), "Its own Tilt starts for Texture strength."),
        tilt_start("stamp_hue_jitter_tilt_start", TiltStart(Gate::HueJitter), "Its own Tilt starts for Hue variation.")
            .main_only(MainOnly::Color),
        tilt_start("stamp_saturation_jitter_tilt_start", TiltStart(Gate::SaturationJitter), "Its own Tilt starts for Saturation variation.")
            .main_only(MainOnly::Color),
        tilt_start("stamp_lightness_jitter_tilt_start", TiltStart(Gate::LightnessJitter), "Its own Tilt starts for Lightness variation.")
            .main_only(MainOnly::Color),
        tilt_start("stamp_darkness_jitter_tilt_start", TiltStart(Gate::DarknessJitter), "Its own Tilt starts for Darkness variation.")
            .main_only(MainOnly::Color),
        tilt_start("stamp_secondary_jitter_tilt_start", TiltStart(Gate::SecondaryColorJitter), "Its own Tilt starts for Second color variation.")
            .main_only(MainOnly::Color),
        tilt_start("size_tilt_start", TiltStart(Gate::Size), "Its own Tilt starts for Size."),
        tilt_start("opacity_tilt_start", TiltStart(Gate::Opacity), "Its own Tilt starts for Opacity."),
        tilt_start("tilt_gradation_tilt_start", TiltStart(Gate::Gradation), "Its own Tilt starts for Fade one side with tilt."),
        tilt_start("bleed_tilt_start", TiltStart(Gate::Bleed), "Its own Tilt starts for Bleed."),
        tilt_start("roundness_tilt_start", TiltStart(Gate::Roundness), "Its own Tilt starts for Roundness."),
        tilt_start("hue_tilt_start", TiltStart(Gate::Hue), "Its own Tilt starts for Hue.")
            .main_only(MainOnly::Color),
        tilt_start("saturation_tilt_start", TiltStart(Gate::Saturation), "Its own Tilt starts for Saturation.")
            .main_only(MainOnly::Color),
        tilt_start("lightness_tilt_start", TiltStart(Gate::Brightness), "Its own Tilt starts for Lightness.")
            .main_only(MainOnly::Color),
        tilt_start("second_color_tilt_start", TiltStart(Gate::SecondaryColor), "Its own Tilt starts for Second color.")
            .main_only(MainOnly::Color),
    ]),
    ("Stroke", &[
        share("motion_filter", P, 0.0, Number(|b| &mut options(b).motion[0]), "Takes quick shakes of the hand out of the line.")
            .main_only(MainOnly::Path),
        share("motion_filter_expression", P, 0.0, Number(|b| &mut options(b).motion[1]),
            "Gives back some of the liveliness that the motion filter takes out.")
            .main_only(MainOnly::Path),
        share("stabilization", P, 0.0, Number(|b| &mut options(b).motion[2]), "Evens the line out by averaging the path of the pen.")
            .main_only(MainOnly::Path),
        switch("tight_spacing", P, false, Switch(|b| &mut options(b).legacy_spacing_stride),
            "Places stamps 0.71 times as far apart, as older Procreate brushes do."),
        share("spacing_by_speed", P, 0.0, Number(|b| &mut options(b).spacing_speed),
            "How much wider the gaps between stamps get in fast strokes. At 1, up to eleven times."),
        share("run_out", P, 0.0, Number(|b| &mut options(b).run_out), "How quickly the stroke fades out as you draw on."),
        share("random_start_angle", P, 0.0, Amount(Target::Rotation, Sensor::StrokeRandom),
            "Turns the tip by a random angle for each stroke. At 1 it can start any way up."),
        switch("twist_from_start", P, false, Switch(|b| &mut options(b).roll_relative), "Counts the roll of the pen from where the stroke started."),
    ]),
    ("Tip", &[
        share("height_jitter", P, 0.0, Number(|b| &mut options(b).axis_jitter[0]), "Makes each print randomly flatter."),
        share("width_jitter", P, 0.0, Number(|b| &mut options(b).axis_jitter[1]), "Makes each print randomly narrower."),
        switch("hard_threshold", P, false, Words(words!(b => b.rendering.alpha_cutoff_mode, AlphaCutoffMode { "off" Smooth, "on" Hard })),
            "Turns paint above Threshold fully solid and drops the rest."),
        switch("older_tip_filter", P, false, Switch(|b| &mut options(b).classic_tip_lod),
            "Draws a small tip a little crisper, as older Procreate brushes do."),
    ]),
    ("Texture", &[
        share("grain_movement", P, 0.0, Number(|b| &mut options(b).grain_movement),
            "0 drags the same patch of texture along and leaves streaks, 1 rolls the brush over a still texture."),
        share("grain_zoom", P, 0.0, Number(|b| &mut options(b).grain_zoom), "0 makes the texture grow with the brush, 1 keeps it the same size."),
        share("grain_depth_min", P, 0.0, Number(|b| &mut options(b).grain_depth_min), "How much texture shows even at the weakest."),
        share("grain_depth_jitter", P, 0.0, Number(|b| &mut options(b).grain_depth_jitter), "Makes the texture randomly weaker in some prints."),
        switch("grain_with_screen", P, false, Switch(|b| &mut options(b).oriented),
            "Moves the texture with the screen instead of the canvas when you turn the view."),
        switch("sharp_grain", P, false, Switch(|b| &mut options(b).sharp_grain), "Shows the pixels of the texture without smoothing them."),
    ]),
    ("Paint", &[
        share("opacity_jitter", P, 0.0, Amount(Target::Opacity, Sensor::Random), "Makes each print randomly fainter."),
        switch("recursive_mixing", P, false, Switch(|b| &mut options(b).recursive_mixing),
            "Each stamp mixes with the paint already there, also from the same stroke."),
        share("attack", P, 1.0, Number(|b| &mut b.wet_mix.attack), "How much paint sticks to the canvas as you press.")
            .main_only(MainOnly::Mixing),
        share("burnt_edge", P, 0.0, Number(|b| &mut b.rendering.burnt_edge), "Darkens the color along the edge of the stroke.")
            .main_only(MainOnly::Edge),
        choice("burnt_edge_blend", P, "multiply", blend_words!(b => *options(b).burnt_edge_blend.get_or_insert_default()),
            "How the burnt edge combines with the picture under it.")
            .main_only(MainOnly::Edge),
        switch("light_blending", P, false, Switch(|b| &mut options(b).gamma_blend),
            "Blends the stroke with the picture the way light mixes, so mixed colors stay bright.")
            .main_only(MainOnly::Picture),
    ]),
    ("Color", &[
        share("stamp_darkness_jitter", P, 0.0, Number(|b| &mut options(b).darkness_jitter[0]), "Randomly darkens each print.")
            .main_only(MainOnly::Color),
        share("stroke_hue_jitter", P, 0.0, Number(|b| &mut b.color_dynamics.stroke_hue_jitter), "Gives each stroke a slightly different hue.")
            .main_only(MainOnly::Color),
        share("stroke_saturation_jitter", P, 0.0, Number(|b| &mut b.color_dynamics.stroke_saturation_jitter),
            "Makes each stroke randomly more or less vivid.")
            .main_only(MainOnly::Color),
        share("stroke_lightness_jitter", P, 0.0, Number(|b| &mut b.color_dynamics.stroke_lightness_jitter), "Randomly lightens each stroke.")
            .main_only(MainOnly::Color),
        share("stroke_darkness_jitter", P, 0.0, Number(|b| &mut options(b).darkness_jitter[1]), "Randomly darkens each stroke.")
            .main_only(MainOnly::Color),
        share("stroke_secondary_jitter", P, 0.0, Number(|b| &mut b.color_dynamics.stroke_secondary_jitter),
            "Mixes a random amount of the second color into each stroke.")
            .main_only(MainOnly::Color),
    ]),
    ("Taper", &[
        number("pen_taper_start", P, "0 to 1 = 0 to 83 ms of drawing, or 0 to 512 px of the stroke with Taper by length", 0.0, 1.0, 0.0, Number(|b| &mut options(b).pen_taper.get_or_insert([0.0; 5])[0]),
            "How long the point at the start of a stroke is."),
        number("pen_taper_end", P, "0 to 1 = 0 to 83 ms of drawing, or 0 to 512 px of the stroke with Taper by length", 0.0, 1.0, 0.0, Number(|b| &mut options(b).pen_taper.get_or_insert([0.0; 5])[1]),
            "How long the point at the end of a stroke is."),
        share("pen_taper_size", P, 0.0, Number(|b| &mut options(b).pen_taper.get_or_insert([0.0; 5])[2]), "How thin the points get. 1 tapers to nothing."),
        share("pen_taper_opacity", P, 0.0, Number(|b| &mut options(b).pen_taper.get_or_insert([0.0; 5])[3]), "How much the points fade. 1 fades to nothing."),
        share("pen_taper_shape", P, 0.0, Number(|b| &mut options(b).pen_taper.get_or_insert([0.0; 5])[4]), "0 makes a sharp point, 1 a blunt one."),
        number("touch_taper_start", P, "0 to 1 = 0 to 83 ms of drawing, or 0 to 512 px of the stroke with Taper by length", 0.0, 1.0, 0.0, Number(|b| &mut options(b).touch_taper.get_or_insert([0.0; 5])[0]),
            "How long the point at the start of a stroke is."),
        number("touch_taper_end", P, "0 to 1 = 0 to 83 ms of drawing, or 0 to 512 px of the stroke with Taper by length", 0.0, 1.0, 0.0, Number(|b| &mut options(b).touch_taper.get_or_insert([0.0; 5])[1]),
            "How long the point at the end of a stroke is."),
        share("touch_taper_size", P, 0.0, Number(|b| &mut options(b).touch_taper.get_or_insert([0.0; 5])[2]), "How thin the points get. 1 tapers to nothing."),
        share("touch_taper_opacity", P, 0.0, Number(|b| &mut options(b).touch_taper.get_or_insert([0.0; 5])[3]),
            "How much the points fade. 1 fades to nothing."),
        share("touch_taper_shape", P, 0.0, Number(|b| &mut options(b).touch_taper.get_or_insert([0.0; 5])[4]), "0 makes a sharp point, 1 a blunt one."),
        share("taper_pressure", P, 0.0, Number(|b| &mut options(b).taper_pressure), "How much the points also lighten the pressure of the pen."),
        switch("taper_by_length", P, false, Words(words!(b => *options(b).taper_clock.get_or_insert(TaperClock::Timed), TaperClock { "off" Timed, "on" Classic })),
            "Measures the points along the stroke, up to 512 px, instead of by drawing time."),
        switch("taper_while_drawing", P, true, Switch(|b| &mut options(b).animate_tip), "Shows the point at the end while you are still drawing."),
    ]),
    ("Picture in the brush list", &[
        number("preview_size", P, "-1 to 1", -1.0, 1.0, 0.3, Number(|b| &mut preview(b).size), "The size of the brush in the picture.")
            .main_only(MainOnly::Preview).no_control(P, NO_PAINT),
        number("preview_pressure_min", P, "-1 to 1", -1.0, 1.0, 0.0, Number(|b| &mut preview(b).pressure_min),
            "The pressure at the ends of the sample stroke.")
            .main_only(MainOnly::Preview).no_control(P, NO_PAINT),
        number("preview_pressure", P, "-1 to 1", -1.0, 1.0, 0.5, Number(|b| &mut preview(b).pressure_scale),
            "How much harder the middle of the sample stroke presses.")
            .main_only(MainOnly::Preview).no_control(P, NO_PAINT),
        switch("preview_tilt", P, false, Switch(|b| &mut preview(b).tilt_enabled), "Lets the lean of the pen change the tip's roundness in the picture.")
            .main_only(MainOnly::Preview).no_control(P, NO_PAINT),
        number("preview_tilt_direction", P, "-1 to 1", -1.0, 1.0, 0.0, Number(|b| &mut preview(b).tilt_offset),
            "Which way the pen leans in the picture. 1 is a quarter turn.")
            .main_only(MainOnly::Preview).no_control(P, NO_PAINT),
        switch("preview_wet_mix", P, false, Switch(|b| &mut preview(b).wet_mix), "Shows wet paint in the picture.")
            .main_only(MainOnly::Preview).no_control(P, NO_PAINT),
        switch("preview_single_stamp", P, false, Switch(|b| &mut preview(b).stamp), "Shows one print of the tip instead of a stroke.")
            .main_only(MainOnly::Preview).no_control(P, NO_PAINT),
    ]),
];

pub const CURVES: &[PressureCurve] = &[
    curve("pressure", Channel::PressureOverall, None, "Pressure itself, before every other curve."),
    curve("size", Channel::PressureSize, None, "Size by pressure."),
    curve("opacity", Channel::PressureOpacity, None, "Opacity by pressure."),
    curve("flow", Channel::TransferModulation, None, "Flow by pressure."),
    curve("bleed", Channel::Bleed, None, "Bleed by pressure."),
    curve("roundness", Channel::ShapeRoundness, None, "Roundness by pressure."),
    curve("spacing_jitter", Channel::PlotSpacingJitter, None, "Spacing variation."),
    curve("scatter_across", Channel::PlotJitter, None, "Scatter across."),
    curve("scatter_along", Channel::PlotJitterLongitudinal, None, "Scatter along."),
    curve("count", Channel::StampCount, None, "Copies."),
    curve("count_jitter", Channel::StampCountJitter, None, "Copies variation."),
    curve("size_jitter", Channel::SizeJitter, None, "Size variation."),
    curve("opacity_jitter", Channel::OpacityJitter, None, "Opacity variation."),
    curve("rotation_jitter", Channel::ShapeScatter, None, "Rotation variation."),
    curve("height_jitter", Channel::ShapeRoundnessVerticalJitter, None, "Height variation."),
    curve("width_jitter", Channel::ShapeRoundnessHorizontalJitter, None, "Width variation."),
    curve("grain_movement", Channel::GrainMovement, None, "Texture movement."),
    curve("grain_scale", Channel::GrainScale, None, "Texture scale."),
    curve("grain_zoom", Channel::GrainZoom, None, "Texture zoom."),
    curve("grain_depth", Channel::GrainDepth, None, "Texture strength."),
    curve("grain_depth_jitter", Channel::GrainDepthJitter, None, "Texture strength variation."),
    curve("hue", Channel::Hue, Some(MainOnly::Color), "Hue by pressure."),
    curve("saturation", Channel::Saturation, Some(MainOnly::Color), "Saturation by pressure."),
    curve("lightness", Channel::Brightness, Some(MainOnly::Color), "Lightness by pressure."),
    curve("second_color", Channel::SecondaryColor, Some(MainOnly::Color), "Second color by pressure."),
    curve("stamp_hue_jitter", Channel::HueJitter, Some(MainOnly::Color), "Hue variation."),
    curve("stamp_saturation_jitter", Channel::SaturationJitter, Some(MainOnly::Color), "Saturation variation."),
    curve("stamp_lightness_jitter", Channel::LightnessJitter, Some(MainOnly::Color), "Lightness variation."),
    curve("stamp_darkness_jitter", Channel::DarknessJitter, Some(MainOnly::Color), "Darkness variation."),
    curve("stamp_secondary_jitter", Channel::SecondaryColorJitter, Some(MainOnly::Color), "Second color variation."),
    curve("pull", Channel::WetPull, Some(MainOnly::Mixing), "Color pickup, when a rule changes it by pressure."),
];
