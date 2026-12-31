mod change;
mod compile;
mod convert;
mod forgive;
mod laws;
mod needs;
mod pair;
mod pictures;
mod read;
mod saved;
pub mod table;
#[cfg(test)]
mod tests;
mod update;
mod write;

pub use change::RecipeChange;
pub(crate) use compile::part_seed;
pub use compile::{Compiled, compile};
pub use convert::{Converted, RuleShape, draw_curves, draws_a_line, from_snapshot, is_procreate, pressure_curves, rule_shapes, smooth_curves};
pub use forgive::read_saved;
pub use needs::asleep;
pub use pair::beside;
pub use pictures::{PictureUse, built_in_picture, built_in_picture_name};
pub use read::{KNOWN_VERSION, Reading, image_names, read};
pub use saved::SavedRecipe;
pub use update::{differences, updated};
pub use write::write;

pub use crate::PictureColor;
use crate::BrushSensor;
use forgive::Piece;
use serde_json::{Map, Value as Json};
use std::{collections::BTreeMap, fmt};
use table::Value;

macro_rules! closed_words {
    ($(pub enum $name:ident { $($variant:ident $id:literal),+ $(,)? })+) => {$(
        #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
        #[repr(u8)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const ALL: &[Self] = &[$(Self::$variant),+];

            pub const fn id(self) -> &'static str {
                match self { $(Self::$variant => $id),+ }
            }

            pub fn from_id(id: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|word| word.id() == id)
            }
        }
    )+};
}

closed_words! {
    pub enum Tool {
        Pen "pen", Pencil "pencil", Brush "brush", Eraser "eraser", Airbrush "airbrush", Blend "blend", Liquify "liquify",
        Clone "clone", Heal "heal", SpotHeal "spot_heal",
    }
    pub enum Engine {
        Stamp "stamp", Ink "ink", DryMedia "dry_media", Watercolor "watercolor", Blend "blend", Filter "filter", Liquify "liquify",
        Retouch "retouch", Procreate "procreate",
    }
    pub enum Shape { Round "round", Images "images", Rectangle "rectangle" }
    pub enum TipOrder { Repeat "repeat", BackAndForth "back_and_forth", Random "random", Once "once" }
    pub enum How { Replace "replace", Multiply "multiply", Add "add" }
    pub enum Input {
        Pressure "pressure", Tilt "tilt", Twist "twist", Direction "direction", SpeedPx "speed_px", Distance "distance",
        DistancePx "distance_px", Stamp "stamp", Random "random", StrokeRandom "stroke_random",
    }
    pub enum Join {
        Normal "normal", Multiply "multiply", Darken "darken", Lighten "lighten", LinearBurn "linear_burn", ColorBurn "color_burn",
        ColorDodge "color_dodge", Overlay "overlay", HardMix "hard_mix", Difference "difference", Divide "divide", Wash "wash",
        LinearHeight "linear_height", LinearLight "linear_light",
    }
    pub enum ColorSpace { Srgb "srgb", SrgbLinear "srgb-linear", DisplayP3 "display-p3" }
}

impl Engine {
    pub const fn bit(self) -> table::Engines { 1 << self as u8 }
    pub const fn draws_a_line(self) -> bool { matches!(self, Self::Ink | Self::DryMedia | Self::Retouch) }
    pub const fn has_second_brush(self) -> bool { matches!(self, Self::Stamp | Self::Procreate) }
    pub const fn has_second_color(self) -> bool { matches!(self, Self::Stamp) }
    pub const fn stays_in_the_app(self) -> bool { matches!(self, Self::Filter) }

    pub const fn textured(self) -> bool {
        matches!(self, Self::Stamp | Self::Ink | Self::DryMedia | Self::Blend | Self::Procreate)
    }

    pub const fn shapes(self) -> &'static [Shape] {
        match self {
            Self::Stamp | Self::Blend | Self::Filter | Self::Procreate => &[Shape::Round, Shape::Images],
            Self::Ink => &[Shape::Round, Shape::Rectangle],
            Self::DryMedia | Self::Watercolor | Self::Liquify | Self::Retouch => &[Shape::Round],
        }
    }

    pub const fn tip_images(self) -> usize { if matches!(self, Self::Blend | Self::Filter) { 1 } else { table::TIP_IMAGES } }
}

impl Input {
    pub const fn turns(self) -> bool { matches!(self, Self::Twist | Self::Direction) }
    pub const fn is_random(self) -> bool { matches!(self, Self::Random | Self::StrokeRandom) }
    pub fn works_on(self, engine: Engine) -> bool { self != Self::Stamp || !engine.draws_a_line() }

    pub const fn reach(self) -> [f64; 2] {
        match self {
            Self::Pressure | Self::Random | Self::StrokeRandom => [0.0, 1.0],
            Self::Tilt => [0.0, 90.0],
            Self::Twist | Self::Direction => [0.0, 360.0],
            Self::SpeedPx | Self::Distance | Self::DistancePx => [0.0, f64::INFINITY],
            Self::Stamp => [1.0, f64::INFINITY],
        }
    }

    pub const fn least_width(self) -> f64 {
        match self {
            Self::Tilt | Self::Twist | Self::Direction => 0.001,
            Self::Stamp => 1.0,
            _ => 0.000001,
        }
    }

    pub const fn unit(self) -> &'static str {
        match self {
            Self::Pressure | Self::Random | Self::StrokeRandom => "0 to 1",
            Self::Tilt => "°",
            Self::Twist => "°, clockwise",
            Self::Direction => "°, 0 is right, 90 is down",
            Self::SpeedPx => "drawing pixels per second",
            Self::Distance => "brush widths",
            Self::DistancePx => "drawing pixels",
            Self::Stamp => "a number, the first stamp is 1",
        }
    }

    pub const fn means(self) -> &'static str {
        match self {
            Self::Pressure => "How hard the pen presses.",
            Self::Tilt => "How far the pen leans: 0 is upright, 90 is flat.",
            Self::Twist => "How far the pen is rolled between the fingers.",
            Self::Direction => "Where the stroke is going.",
            Self::SpeedPx => "How fast the pen moves over the drawing.",
            Self::Distance => "How far the stroke has run, compared with Brush size.",
            Self::DistancePx => "How far the stroke has run on the drawing.",
            Self::Stamp => "Which stamp of the stroke this is.",
            Self::Random => "A new random number for each stamp, in an image's own rule for each print.",
            Self::StrokeRandom => "One random number for the whole stroke.",
        }
    }

    const fn sensor(self) -> BrushSensor {
        match self {
            Self::Pressure => BrushSensor::Pressure,
            Self::Tilt => BrushSensor::TiltMagnitude,
            Self::Twist => BrushSensor::Twist,
            Self::Direction => BrushSensor::Direction,
            Self::SpeedPx => BrushSensor::Speed,
            Self::Distance => BrushSensor::StrokeDiameters,
            Self::DistancePx => BrushSensor::StrokeDistance,
            Self::Stamp => BrushSensor::FadeSteps,
            Self::Random => BrushSensor::Random,
            Self::StrokeRandom => BrushSensor::StrokeRandom,
        }
    }
}

impl Join {
    pub const fn version(self) -> u8 { self.as_brush_join().version() }

    pub const fn formula(self) -> &'static str {
        match self {
            Self::Normal => "m + s × (1 − m)",
            Self::Multiply => "m × s",
            Self::Darken => "min(m, s)",
            Self::Lighten => "max(m, s)",
            Self::LinearBurn => "max(0, m + s − 1)",
            Self::ColorBurn => "1 if m ≥ 1, else 0 if s = 0, else 1 − min(1, (1 − m) ÷ s)",
            Self::ColorDodge => "min(1, m ÷ max(1 − s, 1/16384))",
            Self::Overlay => "2 × m × s if m ≤ 0.5, else 1 − 2 × (1 − m) × (1 − s)",
            Self::HardMix => "1 if m + s ≥ 1, else 0",
            Self::Difference => "abs(m − s)",
            Self::Divide => "min(1, m ÷ max(s, 1/16384))",
            Self::Wash => "min(m, s, clamp(3 × m + s − 1, 0, 1))",
            Self::LinearHeight => "min(1, m × (2 − s))",
            Self::LinearLight => "clamp(m + 2 × s − 1, 0, 1)",
        }
    }

    pub const fn means(self) -> &'static str {
        match self {
            Self::Normal => "The main brush lies over the second one, and both show.",
            Self::Multiply => "The main brush shows only where the second one also paints.",
            Self::Darken => "The fainter of the two counts.",
            Self::Lighten => "The denser of the two counts.",
            Self::LinearBurn => "The second brush eats faint parts of the main one away.",
            Self::ColorBurn => "The same, and dense parts stay whole.",
            Self::ColorDodge => "The second brush makes the main one denser.",
            Self::Overlay => "Faint parts get fainter and dense parts denser.",
            Self::HardMix => "Paint is there in full or not at all.",
            Self::Difference => "Where both paint, they cancel each other.",
            Self::Divide => "Where the second brush is faint, the main one gets denser.",
            Self::Wash => "Paint stays only where both brushes paint, and faint paint goes first.",
            Self::LinearHeight => "Where the second brush is faint, the main one gets denser, up to twice as dense.",
            Self::LinearLight => "Where the second brush is faint, the main one gets fainter; where dense, it gets denser.",
        }
    }

    pub(super) const fn as_brush_join(self) -> crate::SecondBrushJoin {
        match self {
            Self::Normal => crate::SecondBrushJoin::Normal,
            Self::Multiply => crate::SecondBrushJoin::Multiply,
            Self::Darken => crate::SecondBrushJoin::Darken,
            Self::Lighten => crate::SecondBrushJoin::Lighten,
            Self::LinearBurn => crate::SecondBrushJoin::LinearBurn,
            Self::ColorBurn => crate::SecondBrushJoin::ColorBurn,
            Self::ColorDodge => crate::SecondBrushJoin::ColorDodge,
            Self::Overlay => crate::SecondBrushJoin::Overlay,
            Self::HardMix => crate::SecondBrushJoin::HardMix,
            Self::Difference => crate::SecondBrushJoin::Difference,
            Self::Divide => crate::SecondBrushJoin::Divide,
            Self::Wash => crate::SecondBrushJoin::Wash,
            Self::LinearHeight => crate::SecondBrushJoin::LinearHeight,
            Self::LinearLight => crate::SecondBrushJoin::LinearLight,
        }
    }

    pub(super) const fn from_brush_join(join: crate::SecondBrushJoin) -> Option<Self> {
        match join {
            crate::SecondBrushJoin::Off => None,
            crate::SecondBrushJoin::Normal => Some(Self::Normal),
            crate::SecondBrushJoin::Multiply => Some(Self::Multiply),
            crate::SecondBrushJoin::Darken => Some(Self::Darken),
            crate::SecondBrushJoin::Lighten => Some(Self::Lighten),
            crate::SecondBrushJoin::LinearBurn => Some(Self::LinearBurn),
            crate::SecondBrushJoin::ColorBurn => Some(Self::ColorBurn),
            crate::SecondBrushJoin::ColorDodge => Some(Self::ColorDodge),
            crate::SecondBrushJoin::Overlay => Some(Self::Overlay),
            crate::SecondBrushJoin::HardMix => Some(Self::HardMix),
            crate::SecondBrushJoin::Difference => Some(Self::Difference),
            crate::SecondBrushJoin::Divide => Some(Self::Divide),
            crate::SecondBrushJoin::Wash => Some(Self::Wash),
            crate::SecondBrushJoin::LinearHeight => Some(Self::LinearHeight),
            crate::SecondBrushJoin::LinearLight => Some(Self::LinearLight),
        }
    }
}

pub type Settings = BTreeMap<&'static str, Value>;
pub type When = BTreeMap<Input, [Option<f64>; 2]>;

#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub id: String,
    pub name: String,
    pub tool: Tool,
    pub main: Part,
    pub second: Option<Second>,
    pub second_color: Option<Color>,
    pub controls: Vec<String>,
    pub info: Map<String, Json>,
    pub extra: Map<String, Json>,
    pub source: Option<Source>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub id: String,
    pub engine: Engine,
    pub settings: Settings,
    pub procreate: Settings,
    pub curves: BTreeMap<&'static str, Vec<[f64; 2]>>,
    pub tip: Tip,
    pub texture: Option<Texture>,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Second {
    pub part: Part,
    pub combine: Join,
    pub strength: f64,
    pub size_ratio: f64,
    pub size_offset_px: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tip {
    pub shape: Shape,
    pub order: Option<TipOrder>,
    pub images: Vec<TipImage>,
    pub second_color: Option<TipColor>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TipImage {
    pub id: String,
    pub image: String,
    pub color: Option<PictureColor>,
    pub when: When,
    pub weight: Option<f64>,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TipColor {
    pub image: String,
    pub strength: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    pub id: String,
    pub picture: Picture,
    pub color: Option<PictureColor>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Picture {
    Image(String),
    Paper(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub id: String,
    pub target: &'static str,
    pub how: How,
    pub effect: Effect,
    pub when: When,
    pub scale: Option<Response>,
}

impl Rule {
    fn steady(&self) -> Option<f64> {
        match self.effect {
            Effect::Value(v) => Some(v),
            Effect::Driven(_, [low, high]) => (low == high).then_some(low),
        }
    }

    fn starting_value(&self) -> Option<f64> {
        self.steady().filter(|_| self.how == How::Replace && self.when.is_empty() && self.scale.is_none())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Value(f64),
    Driven(Response, [f64; 2]),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    pub by: Input,
    pub range: [f64; 2],
    pub curve: Option<Curve>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    pub points: Vec<[f64; 2]>,
    pub straight: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub space: ColorSpace,
    pub rgba: [f64; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub app: String,
    pub importer: String,
    pub original: Original,
    pub second: Option<Original>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Original {
    pub values: Map<String, Json>,
    pub images: Vec<[String; 2]>,
    pub missing: Vec<String>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Mistake {
    pub place: String,
    pub why: String,
    piece: Piece,
}

impl Mistake {
    fn new(place: impl Into<String>, why: impl Into<String>) -> Self { Self { place: place.into(), why: why.into(), piece: Piece::Place } }

    fn of(self, piece: Piece) -> Self { Self { piece, ..self } }
}

impl fmt::Display for Mistake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "{}: {}", self.place, self.why) }
}

impl Recipe {
    fn canonical(mut self) -> Self {
        self.main.tidy();
        if let Some(second) = &mut self.second { second.part.tidy(); }
        self
    }
}

impl Part {
    fn setting(&self, id: &str) -> Value {
        self.settings.get(id).copied().or_else(|| table::default_of(id)).expect("a setting of the table")
    }

    fn number(&self, id: &str) -> f64 {
        if let Value::Number(v) = self.setting(id) { v } else { 0.0 }
    }

    fn all_rules(&self) -> impl Iterator<Item = &Rule> {
        self.rules.iter().chain(self.tip.images.iter().flat_map(|image| &image.rules))
    }

    fn tidy(&mut self) {
        self.settings.retain(|id, value| table::default_of(id) != Some(*value));
        self.procreate.retain(|id, value| table::procreate_settings().all(|s| s.id != *id || s.default != *value));
        self.tip.order = self.tip.order.filter(|order| *order != TipOrder::Repeat);
        tidy_rules(&mut self.rules);
        for image in &mut self.tip.images {
            image.weight = image.weight.filter(|weight| *weight != 1.0);
            tidy_rules(&mut image.rules);
        }
    }
}

impl Rule {
    pub fn by(&self) -> Option<Input> {
        if let Effect::Driven(response, _) = &self.effect { Some(response.by) } else { None }
    }
}

impl Response {
    pub const FULL: [f64; 2] = [0.0, 1.0];

    fn tidy(&mut self) {
        self.curve = self.curve.take().filter(|curve| curve.points != [[0.0, 0.0], [1.0, 1.0]]);
    }
}

fn tidy_rules(rules: &mut [Rule]) {
    rules.sort_by(|a, b| a.id.cmp(&b.id));
    for rule in rules {
        if let Effect::Driven(response, _) = &mut rule.effect { response.tidy(); }
        if let Some(scale) = &mut rule.scale { scale.tidy(); }
    }
}
