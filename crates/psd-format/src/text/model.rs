//! The words of a Photoshop type layer and how they are set, apart from how the file spells them.
//! Lengths are document pixels at every resolution, as Photoshop's text engine stores them.

/// Affine that changes nothing, in PSD order: xx, xy, yx, yy, tx, ty.
pub const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

pub(super) const LINE_BREAK: char = '\u{3}';

/// How the space between two letters is chosen where none is set by hand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TypeKerning {
    /// The letters' own widths.
    Off,
    /// The pairs in the font. East Asian letters lose the empty part of their cells as well.
    #[default]
    Metrics,
    /// The pairs in the font. East Asian letters keep their whole cells.
    LatinMetrics,
    /// The shapes of the letters.
    Optical,
}

/// Capitals shown for lowercase letters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TypeCaps {
    /// None.
    #[default]
    Normal,
    /// Small capitals.
    Small,
    /// Full capitals.
    All,
}

/// Raised or lowered small letters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TypePosition {
    /// On the baseline.
    #[default]
    Normal,
    /// Raised.
    Superscript,
    /// Lowered.
    Subscript,
}

/// How Latin letters stand in a vertical column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RomanDirection {
    /// The run doesn't say, so letters lie along the column if their script runs across.
    #[default]
    Mixed,
    /// Each letter stands upright.
    Upright,
    /// Letters lie along the column.
    Sideways,
    /// The run is set across the column in one upright cell.
    Combined,
}

/// Fill of a run. Values run from 0 to 1, except for Lab: L from 0 to 100, a and b from -128 to 127.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TypeColor {
    /// White is 1.
    Gray(f64),
    /// Red, green, blue.
    Rgb([f64; 3]),
    /// Cyan, magenta, yellow, black, 1 for full ink.
    Cmyk([f64; 4]),
    /// L, a, b.
    Lab([f64; 3]),
}

/// A line along the edges of the letters, half inside them and half outside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeOutline {
    /// Color.
    pub color: TypeColor,
    /// Opacity.
    pub alpha: f64,
    /// Width.
    pub width: f64,
    /// Painted before the fill instead of over it.
    pub under_fill: bool,
}

/// Language tags in the order Photoshop numbers them.
pub const TYPE_LANGUAGES: [&str; 63] = [
    "en-us", "fi", "fr", "fr-ca", "de-1996", "de-1901", "de-ch-1901", "it", "nb", "nn", "pt-pt", "pt-br", "es", "sv", "en-gb", "nl", "da", "ca",
    "ru", "uk", "bg", "sr", "cs", "pl", "ro", "el", "tr", "is", "hu", "zh", "ja", "hr", "he", "sl", "be", "sq", "lt", "lv", "sk", "ar", "et", "fa",
    "de", "nl", "de-ch", "en-ca", "th", "vi", "lo", "hi", "mr", "bn-in", "pa", "gu", "or", "ta", "te", "kn", "ml", "my", "si", "km", "id",
];

/// The number Photoshop has for `tag`, or else for the same language elsewhere.
pub fn type_language(tag: &str) -> Option<usize> {
    fn primary(tag: &str) -> &str {
        tag.split('-').next().unwrap_or_default()
    }
    let number = |tag: &str| TYPE_LANGUAGES.iter().rposition(|known| known.eq_ignore_ascii_case(tag));
    number(tag)
        .or_else(|| number(primary(tag)))
        .or_else(|| TYPE_LANGUAGES.iter().position(|known| primary(known).eq_ignore_ascii_case(primary(tag))))
}

/// How a run of letters looks.
#[derive(Clone, Debug, PartialEq)]
pub struct TypeStyle {
    /// PostScript name. Empty when the file names no font.
    pub font: String,
    /// What the font file says of its version. Empty when unknown.
    pub font_version: String,
    /// Letter size.
    pub size: f64,
    /// Distance between baselines. `None` is the paragraph's automatic leading.
    pub leading: Option<f64>,
    /// Extra space after each letter in 1/1000 em.
    pub tracking: f64,
    /// Space between pairs of letters.
    pub kerning: TypeKerning,
    /// Distance above the baseline.
    pub baseline_shift: f64,
    /// Horizontal and vertical scale of the letters.
    pub scale: [f64; 2],
    /// Capitals.
    pub caps: TypeCaps,
    /// Superscript or subscript.
    pub position: TypePosition,
    /// Latin letters in vertical text.
    pub roman: RomanDirection,
    /// Letters thickened by the program.
    pub faux_bold: bool,
    /// Letters slanted by the program.
    pub faux_italic: bool,
    /// Underlined.
    pub underline: bool,
    /// Struck through.
    pub strikethrough: bool,
    /// Digits drawn as the ones of Arabic script.
    pub hindi_digits: bool,
    /// OpenType features in tag order. A feature left out keeps the shaper's default.
    pub features: Vec<([u8; 4], u32)>,
    /// Index into [`TYPE_LANGUAGES`].
    pub language: Option<usize>,
    /// The letters are filled.
    pub filled: bool,
    /// Fill color.
    pub color: TypeColor,
    /// Fill opacity.
    pub alpha: f64,
    /// Outline of the letters.
    pub outline: Option<TypeOutline>,
}

impl Default for TypeStyle {
    fn default() -> Self {
        Self {
            font: String::new(),
            font_version: String::new(),
            size: 12.0,
            leading: None,
            tracking: 0.0,
            kerning: TypeKerning::default(),
            baseline_shift: 0.0,
            scale: [1.0; 2],
            caps: TypeCaps::default(),
            position: TypePosition::default(),
            roman: RomanDirection::default(),
            faux_bold: false,
            faux_italic: false,
            underline: false,
            strikethrough: false,
            hindi_digits: false,
            features: Vec::new(),
            language: None,
            filled: true,
            color: TypeColor::Rgb([0.0; 3]),
            alpha: 1.0,
            outline: None,
        }
    }
}

impl TypeStyle {
    /// The value the style asks for, if it names the feature.
    pub fn feature(&self, tag: &[u8; 4]) -> Option<u32> {
        self.features.iter().find(|(t, _)| t == tag).map(|(_, value)| *value)
    }

    /// Asks for `tag` at `value`, replacing what the style asked before.
    pub fn set_feature(&mut self, tag: [u8; 4], value: u32) {
        match self.features.binary_search_by_key(&tag, |(t, _)| *t) {
            Ok(at) => self.features[at].1 = value,
            Err(at) => self.features.insert(at, (tag, value)),
        }
    }
}

/// Paragraph alignment, in the order of Photoshop's `Justification` numbers. The justified ones
/// say where the last line goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum TypeAlign {
    #[default]
    Left,
    Right,
    Center,
    JustifyLeft,
    JustifyRight,
    JustifyCenter,
    JustifyAll,
}

impl TypeAlign {
    /// Every alignment in the order of its number.
    pub const ALL: [Self; 7] =
        [Self::Left, Self::Right, Self::Center, Self::JustifyLeft, Self::JustifyRight, Self::JustifyCenter, Self::JustifyAll];
}

/// Which characters Photoshop's own rules keep from starting or ending a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeLineRules {
    /// No rule at all.
    Off,
    /// Brackets and stops.
    Soft,
    /// Small kana and marks as well.
    Hard,
}

/// Photoshop's own sets for the spaces in Japanese text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypePunctuation {
    /// No space beside Latin letters and none taken from punctuation.
    Off,
    /// Set 1, punctuation half as wide.
    Half,
    /// Set 2, full width except where a line ends.
    FullInside,
    /// Set 3, full width for most characters.
    FullMostly,
    /// Set 4, full width.
    Full,
}

impl TypePunctuation {
    /// Photoshop's four sets in their order.
    pub const SETS: [Self; 4] = [Self::Half, Self::FullInside, Self::FullMostly, Self::Full];
}

/// Where letters of different sizes meet on a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeLineUp {
    /// On the baseline.
    Baseline,
    /// At the top, the right side of a column.
    Top,
    /// At the bottom, the left side of a column.
    Bottom,
}

/// How a paragraph is set. A setting is `None` where the file doesn't state it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeParagraph {
    /// Alignment.
    pub align: TypeAlign,
    /// Added to the start indent on the first line.
    pub first_indent: f64,
    /// Indent at the start of each line.
    pub start_indent: f64,
    /// Indent at the end of each line.
    pub end_indent: f64,
    /// Space above the paragraph.
    pub space_before: f64,
    /// Space below the paragraph.
    pub space_after: f64,
    /// Automatic leading as a multiple of the letter size.
    pub auto_leading: f64,
    /// Words are broken with hyphens where lines end.
    pub hyphenate: bool,
    /// Characters kept from starting or ending a line.
    pub line_rules: Option<TypeLineRules>,
    /// Stops may stand outside the end of a line.
    pub hanging_stops: bool,
    /// Spaces in Japanese text.
    pub punctuation: Option<TypePunctuation>,
    /// The paragraph runs from right to left.
    pub right_to_left: Option<bool>,
    /// Where letters of different sizes meet.
    pub line_up: Option<TypeLineUp>,
}

impl Default for TypeParagraph {
    fn default() -> Self {
        Self {
            align: TypeAlign::default(),
            first_indent: 0.0,
            start_indent: 0.0,
            end_indent: 0.0,
            space_before: 0.0,
            space_after: 0.0,
            auto_leading: 1.2,
            hyphenate: false,
            line_rules: None,
            hanging_stops: false,
            punctuation: None,
            right_to_left: None,
            line_up: None,
        }
    }
}

/// The names Photoshop gives its warps, from `Arc` to `Twist`.
pub const WARP_STYLES: [&str; 15] = [
    "warpArc",
    "warpArcLower",
    "warpArcUpper",
    "warpArch",
    "warpBulge",
    "warpShellLower",
    "warpShellUpper",
    "warpFlag",
    "warpWave",
    "warpFish",
    "warpRise",
    "warpFisheye",
    "warpInflate",
    "warpSqueeze",
    "warpTwist",
];

/// One of the preset bends. Amounts run from -1 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeWarp {
    /// Index into [`WARP_STYLES`].
    pub style: usize,
    /// The bend runs down instead of across.
    pub vertical: bool,
    /// Amount of the bend.
    pub bend: f64,
    /// Horizontal distortion.
    pub horizontal: f64,
    /// Vertical distortion.
    pub perspective: f64,
}

/// A curve the words run along.
#[derive(Clone, Debug, PartialEq)]
pub struct TypePath {
    /// Cubic segments, each starting where the one before ends.
    pub segments: Vec<[[f64; 2]; 4]>,
    /// The last segment ends where the first starts.
    pub closed: bool,
    /// Distance along the curve at which the words begin.
    pub start: f64,
    /// Distance at which they stop. `None` runs to the end, or once around.
    pub end: Option<f64>,
    /// The words run from the end of the curve to its start.
    pub reversed: bool,
}

/// What the lines are set in.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum TypeShape {
    /// Lines run on from the origin, the first baseline.
    #[default]
    Point,
    /// Lines wrap in a rectangle: left, top, right, bottom.
    Box([f64; 4]),
    /// Lines wrap inside a closed curve of cubic segments.
    Area(Vec<[[f64; 2]; 4]>),
    /// One line follows a curve.
    Path(TypePath),
}

/// A setting the file holds that this model has no field for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TypeSetting {
    /// Limits for word and letter spacing in justified lines, and squeezed Asian spacing.
    Spacing,
    /// Hyphenation limits, words kept together, and the rules for where Asian lines break.
    LineBreaks,
    /// Where letters of different sizes meet.
    LineUp,
    /// Letters drawn without soft edges.
    HardEdges,
    /// Picked alternates of letters whose OpenType tag can't be one.
    Alternates,
    /// Named character or paragraph styles.
    NamedStyles,
    /// Letters in a font the file doesn't name.
    Font,
}

/// The words of one type layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TypeText {
    /// Paragraphs end at `\n`. U+2028 breaks a line inside a paragraph.
    pub text: String,
    /// Byte lengths over `text` with their styles.
    pub runs: Vec<(usize, TypeStyle)>,
    /// Style of the mark that ends the last paragraph.
    pub end_style: TypeStyle,
    /// One per paragraph, so one more than there are `\n`.
    pub paragraphs: Vec<TypeParagraph>,
    /// Kerning set by hand: the byte offset between two letters and the amount in 1/1000 em.
    pub kerns: Vec<(usize, i64)>,
    /// Lines run down, the next one to the left.
    pub vertical: bool,
    /// Not one letter fits into what the lines are set in.
    pub no_room: bool,
    /// What the lines are set in.
    pub shape: TypeShape,
    /// Text space to document pixels.
    pub transform: [f64; 6],
    /// Preset bend.
    pub warp: Option<TypeWarp>,
    /// Extent of the set text in text space: left, top, right, bottom.
    pub bounds: [f64; 4],
    /// Sorted and without repeats.
    pub not_kept: Vec<TypeSetting>,
}

pub(super) fn compose(outer: [f64; 6], inner: [f64; 6]) -> [f64; 6] {
    let [a, b, c, d, x, y] = outer;
    let [e, f, g, h, u, v] = inner;
    [a * e + c * f, b * e + d * f, a * g + c * h, b * g + d * h, a * u + c * v + x, b * u + d * v + y]
}

pub(super) fn inverse([a, b, c, d, x, y]: [f64; 6]) -> Option<[f64; 6]> {
    let scale = a * d - b * c;
    let out = [d / scale, -b / scale, -c / scale, a / scale, (c * y - d * x) / scale, (b * x - a * y) / scale];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

pub(super) fn extent(points: impl IntoIterator<Item = [f64; 2]>) -> [f64; 4] {
    points
        .into_iter()
        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |[l, t, r, b], [x, y]| [l.min(x), t.min(y), r.max(x), b.max(y)])
}

pub(super) fn apply(affine: [f64; 6], point: [f64; 2]) -> [f64; 2] {
    let [a, b, c, d, x, y] = affine;
    [a * point[0] + c * point[1] + x, b * point[0] + d * point[1] + y]
}
