use crate::authored::{Affine64, vector::{FillRule, ItemId, PaintEntry, PathGeometry, Style, Unknown}};
use crate::color::RgbColor;
use crate::package::values::DecodeError;
use std::sync::Arc;

pub const MAX_STORY_TEXT: usize = 4 << 20;
pub const MAX_STORY_BYTES: usize = 16 << 20;
pub const MAX_FRAME_BYTES: usize = 16 << 20;
pub const MAX_RESULT_BYTES: usize = 64 << 20;
pub const MAX_DRAWING_TEXT_BYTES: u64 = 512 << 20;
pub const MAX_SMALL_TABLE: usize = 65_536;
pub const MAX_LIST: usize = 1 << 20;
pub const MAX_EXPANDED_INK: usize = 4 << 20;
pub const MAX_TEXT_DEPTH: u32 = 64;
pub const MAX_GLYPH_ID: u64 = 16_777_215;
pub const MAX_EMPHASIS_BYTES: usize = 256;
pub const MAX_LANG_BYTES: usize = 128;
pub const MAX_CATALOG_BYTES: usize = 128;

pub const fn max_compressed_text_bytes(decoded: u64) -> u64 { 20 + ((decoded as u128 * 110) / 100) as u64 }

pub(crate) fn validate_drawing_text_budget<'a>(vectors: impl IntoIterator<Item = &'a super::vector::VectorObject>) -> Result<(), String> {
    validate_drawing_text_budget_limit(vectors, MAX_DRAWING_TEXT_BYTES)
}

pub(crate) fn validate_drawing_text_budget_limit<'a>(
    vectors: impl IntoIterator<Item = &'a super::vector::VectorObject>,
    limit: u64,
) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut total = 0u64;
    for object in vectors {
        if !object.chunks().iter().any(|c| c.summary().newer_required) { continue; }
        let slots = object.slots();
        for chunk in object.chunks() {
            if !chunk.summary().newer_required { continue; }
            for record in chunk.records() {
                if let super::vector::Record::Text(text) = record {
                    for idx in [text.story_slot, text.result_slot] {
                        if let Some(super::vector::Slot::TextStory(b) | super::vector::Slot::TextResult(b)) = slots.get(idx)
                            && seen.insert(b.id())
                        {
                            total = total.saturating_add(b.len() as u64);
                            if total > limit {
                                return Err("Drawing text resources exceed 512 MiB admission".into());
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum CheckOutcome { #[default] Fine, Ignore, Settled, Picture, Invalid }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckError { pub outcome: CheckOutcome, pub rule: u8, pub message: &'static str }
impl CheckError {
    pub const fn invalid(rule: u8, message: &'static str) -> Self { Self { outcome: CheckOutcome::Invalid, rule, message } }
    pub const fn picture(rule: u8, message: &'static str) -> Self { Self { outcome: CheckOutcome::Picture, rule, message } }
    pub const fn settled(rule: u8, message: &'static str) -> Self { Self { outcome: CheckOutcome::Settled, rule, message } }
    pub const fn ignore(rule: u8, message: &'static str) -> Self { Self { outcome: CheckOutcome::Ignore, rule, message } }
    pub fn into_decode_error(self) -> DecodeError {
        match self.outcome {
            CheckOutcome::Invalid => DecodeError::Invalid(format!("Invalid text data (rule {:02}): {}", self.rule, self.message)),
            _ => DecodeError::Unsupported(format!("Unsupported text data (rule {:02}): {}", self.rule, self.message)),
        }
    }
}

pub type CheckResult<T> = Result<T, CheckError>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CheckState { pub outcome: CheckOutcome, pub primary: Option<CheckError> }
impl CheckState {
    pub fn record(&mut self, error: CheckError) { if error.outcome > self.outcome { self.outcome = error.outcome; self.primary = Some(error); } }
    pub fn settle(&mut self, rule: u8, message: &'static str) { self.record(CheckError::settled(rule, message)); }
    pub fn picture(&mut self, rule: u8, message: &'static str) { self.record(CheckError::picture(rule, message)); }
    pub fn invalid(&mut self, rule: u8, message: &'static str) { self.record(CheckError::invalid(rule, message)); }
    pub fn is_settled(&self) -> bool { self.outcome >= CheckOutcome::Settled }
    pub fn resolve(self) -> CheckOutcome { self.outcome }
    pub fn merge(&mut self, other: Self) { if let Some(error) = other.primary { self.record(error); } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextRange { pub start: u64, pub len: u64 }
impl TextRange {
    pub const fn new(start: u64, len: u64) -> Self { Self { start, len } }
    pub const fn end(self) -> Option<u64> { self.start.checked_add(self.len) }
    pub const fn is_empty(self) -> bool { self.len == 0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tag4(pub [u8; 4]);
impl Tag4 {
    pub const fn valid(self) -> bool {
        let [a, b, c, d] = self.0;
        a >= 0x20 && a <= 0x7e && b >= 0x20 && b <= 0x7e && c >= 0x20 && c <= 0x7e && d >= 0x20 && d <= 0x7e
    }
    pub const fn is_script(self) -> bool {
        let [a, b, c, d] = self.0;
        a.is_ascii_uppercase() && b.is_ascii_lowercase() && c.is_ascii_lowercase() && d.is_ascii_lowercase()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LengthUnit { Px = 0, Em = 1, Fraction = 2 }
impl LengthUnit {
    pub const fn from_byte(b: u8) -> Option<Self> { match b { 0 => Some(Self::Px), 1 => Some(Self::Em), 2 => Some(Self::Fraction), _ => None } }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Length { pub unit: LengthUnit, pub value: f64 }
impl Length {
    pub fn px(value: f64) -> Self { Self { unit: LengthUnit::Px, value: canon_f64(value) } }
    pub fn em(value: f64) -> Self { Self { unit: LengthUnit::Em, value: canon_f64(value) } }
    pub fn fraction(value: f64) -> Self { Self { unit: LengthUnit::Fraction, value: canon_f64(value) } }
}

#[inline] pub fn canon_f64(v: f64) -> f64 { if v == 0. { 0. } else { v } }
#[inline] pub fn canon_f32(v: f32) -> f32 { if v == 0. { 0. } else { v } }
pub fn check_invertible(matrix: Affine64) -> bool { matrix.validate().is_ok() }
pub fn finite(values: &[f64]) -> bool { values.iter().all(|v| v.is_finite()) }
pub fn has_hard_break(s: &str) -> bool { s.contains('\n') || s.contains('\u{2028}') }
pub fn is_valid_catalog_id(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= MAX_CATALOG_BYTES
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..].iter().all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'.' || c == b'-')
}
pub fn is_valid_language_tag(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= MAX_LANG_BYTES
        && s.split('-').all(|p| !p.is_empty() && p.len() <= 8 && p.bytes().all(|c| c.is_ascii_alphanumeric()))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientKind {
    Linear { start: [f64; 2], end: [f64; 2] },
    Radial { center0: [f64; 2], radius0: f64, center1: [f64; 2], radius1: f64 },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GradientBox { OwnPiece = 0, Run = 1, WholeText = 2, Item = 3, Absolute = 4 }
impl GradientBox {
    pub const fn from_byte(b: u8) -> Option<Self> { match b { 0 => Some(Self::OwnPiece), 1 => Some(Self::Run), 2 => Some(Self::WholeText), 3 => Some(Self::Item), 4 => Some(Self::Absolute), _ => None } }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GradientSpread { Pad = 0, Repeat = 1, Reflect = 2 }
impl GradientSpread { pub const fn from_byte(b: u8) -> Option<Self> { match b { 0 => Some(Self::Pad), 1 => Some(Self::Repeat), 2 => Some(Self::Reflect), _ => None } } }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GradientMix { Srgb = 0, Linear = 1 }
impl GradientMix { pub const fn from_byte(b: u8) -> Option<Self> { match b { 0 => Some(Self::Srgb), 1 => Some(Self::Linear), _ => None } } }
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient { pub kind: GradientKind, pub box_mode: GradientBox, pub spread: GradientSpread, pub mix: GradientMix, pub transform: Affine64, pub stops: Box<[(f64, RgbColor)]> }

#[derive(Clone, Debug, PartialEq)]
pub enum StepOp {
    Affine(Affine64),
    Bend { style: u8, vertical: bool, bend: f64, hd: f64, vd: f64, rect: [f64; 4] },
    Perspective { rect: [f64; 4], corners: [[f64; 2]; 4] },
    Grid { rect: [f64; 4], u: Box<[f64]>, v: Box<[f64]>, controls: Box<[[f64; 2]]> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OutlineSegment { Line([f32; 2]), Cubic([f32; 2], [f32; 2], [f32; 2]) }
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineContour { pub start: [f32; 2], pub segments: Box<[OutlineSegment]> }
#[derive(Clone, Debug, PartialEq)]
pub struct TextOutline { pub rule: FillRule, pub contours: Arc<[OutlineContour]> }
impl TextOutline {
    pub fn stored_segments(&self) -> usize { self.contours.iter().map(|c| c.segments.len()).sum() }
    pub fn expanded_segments(&self) -> usize { self.contours.iter().map(|c| c.segments.len().saturating_add(1)).sum() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FontSlant { Upright, Italic, Oblique(f64) }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontDescriptor {
    pub families: Box<[Arc<str>]>, pub subfamily: Option<Arc<str>>, pub postscript: Option<Arc<str>>, pub version: Option<Arc<str>>,
    pub weight: Option<f64>, pub width: Option<f64>, pub slant: Option<FontSlant>, pub face: Option<u64>,
    pub digest: Option<[u8; 32]>, pub catalog: Option<Arc<str>>,
}
impl FontDescriptor {
    pub fn new(families: Vec<Arc<str>>) -> Self { Self { families: families.into(), ..Self::default() } }

    pub fn matches(&self, other: &Self) -> bool {
        self.catalog.is_some() && self.catalog == other.catalog
            || self.digest.is_some() && self.digest == other.digest
            || self.postscript.as_deref().zip(other.postscript.as_deref()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
            || self.families.iter().any(|a| other.families.iter().any(|b| a.eq_ignore_ascii_case(b)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum Kerning { Metrics = 0, Optical = 1, Off = 2 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum TextCase { Normal = 0, Uppercase = 1, SmallCaps = 2, Lowercase = 3, Capitalize = 4 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum TextPosition { Normal = 0, Superscript = 1, Subscript = 2 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum GlyphOrientation { Mixed = 0, Upright = 1, Sideways = 2 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum OpticalSize { Auto = 0, FontDefault = 1 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum OverlapMode { Joined = 0, Stacked = 1 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum EmphasisSide { Auto = 0, Over = 1, Under = 2 }
#[derive(Clone, Debug, PartialEq, Eq, Hash)] pub enum EmphasisKind { Dot, Sesame, Own(Arc<str>) }
#[derive(Clone, Debug, PartialEq, Eq, Hash)] pub struct Emphasis { pub kind: EmphasisKind, pub side: EmphasisSide }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum DigitStyle { AsTyped = 0, Western = 1, Arabic = 2, Persian = 3 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum UnderlineSide { Auto = 0, Left = 1, Right = 2 }

#[derive(Clone, Debug, PartialEq)]
pub struct StandIn {
    pub face: u64,
    pub size_ratio: f64,
    pub width_ratio: f64,
    pub axes: Box<[(Tag4, f32)]>,
    pub features: Box<[(Tag4, u32)]>,
    pub synthesis: u8,
    pub language: Option<Arc<str>>,
    pub case: Option<TextCase>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CharStyle {
    pub face: u64, pub size: Option<f64>, pub paint: Option<Arc<Style>>, pub language: Option<Arc<str>>,
    pub tracking: Option<Length>, pub kerning: Option<Kerning>, pub leading: Option<Length>, pub baseline_shift: Option<Length>,
    pub scale_x: Option<f64>, pub scale_y: Option<f64>, pub case: Option<TextCase>, pub position: Option<TextPosition>,
    pub synthesis: Option<u8>, pub decoration: Option<u8>, pub orientation: Option<GlyphOrientation>,
    pub features: Option<Box<[(Tag4, u32)]>>, pub axes: Option<Box<[(Tag4, f32)]>>, pub optical_size: Option<OpticalSize>,
    pub overlap: Option<OverlapMode>, pub emphasis: Option<Emphasis>, pub digits: Option<DigitStyle>, pub underline_side: Option<UnderlineSide>,
    pub stand_in: Option<Box<StandIn>>,
}
impl CharStyle {
    pub fn new(face: u64) -> Self { Self { face, ..Self::default() } }
    pub fn remap_faces(&mut self, mut map: impl FnMut(u64) -> u64) {
        self.face = map(self.face);
        if let Some(s) = &mut self.stand_in { s.face = map(s.face); }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum TextAlign { Start = 0, End = 1, Center = 2, Left = 3, Right = 4, Justify = 5 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum TextDirection { Auto = 0, Ltr = 1, Rtl = 2 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum LineBreaks { Ordinary = 0, Even = 1 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum Hyphens { Off = 0, On = 1 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum MixedSizeAlign { Baseline = 0, Top = 1, Center = 2, Bottom = 3 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum BreakRules { Auto = 0, Strict = 1, Normal = 2, Loose = 3 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum HangingStops { Off = 0, WhenNeeded = 1 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum PunctuationWidth { Auto = 0, Full = 1, Half = 2 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum KoreanBreaks { Words = 0, Syllables = 1 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum Justification { Auto = 0, Spaces = 1 }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParagraphStyle {
    pub alignment: Option<TextAlign>, pub last_line: Option<TextAlign>, pub direction: Option<TextDirection>,
    pub first_indent: Option<Length>, pub start_indent: Option<Length>, pub end_indent: Option<Length>,
    pub spacing: Option<[Length; 2]>, pub auto_leading: Option<f64>, pub breaks: Option<LineBreaks>,
    pub hyphens: Option<Hyphens>, pub mixed_sizes: Option<MixedSizeAlign>, pub upright_numbers: Option<(u8, bool)>,
    pub break_rules: Option<BreakRules>, pub hanging_stops: Option<HangingStops>, pub punctuation_width: Option<PunctuationWidth>,
    pub gap_beside_latin: Option<Length>, pub korean_breaks: Option<KoreanBreaks>, pub justification: Option<Justification>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum WritingMode { HorizontalTb = 0, VerticalRl = 1, VerticalLr = 2 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum TreatmentUnit { Whole = 0, EachLetter = 1 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum PivotAnchor { BaselineStart = 0, Center = 1 }
#[derive(Clone, Copy, Debug, PartialEq)] pub struct TreatmentPivot { pub anchor: PivotAnchor, pub inline: Length, pub descent: Length }
#[derive(Clone, Copy, Debug, PartialEq)] pub struct TreatmentTransform { pub scale_inline: f64, pub scale_descent: f64, pub shear: f64, pub turn: f64 }
#[derive(Clone, Debug, PartialEq)]
pub enum TreatmentReplacement { Glyph { face: u64, gid: u32 }, Drawing { outline: TextOutline, advance: f64 } }
#[derive(Clone, Debug, PartialEq)] pub struct PairSpan { pub seam: u64, pub kern: Option<Length> }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreatmentSpan {
    pub unit: Option<TreatmentUnit>, pub pivot: Option<TreatmentPivot>, pub transform: Option<TreatmentTransform>,
    pub offset: Option<[Length; 2]>, pub advance: Option<Length>, pub hidden: Option<bool>, pub order: Option<i64>,
    pub paints: Option<Arc<StepList>>, pub replacement: Option<TreatmentReplacement>, pub opacity: Option<f64>,
}
impl TreatmentSpan {
    pub fn is_piece(&self) -> bool {
        self.order.is_some_and(|o| o != 0)
            || self.opacity.is_some_and(|o| o < 1.0)
            || self.has_paint()
    }
    pub fn has_paint(&self) -> bool {
        self.paints.as_ref().is_some_and(|steps| {
            steps.entries.iter().any(|e| matches!(e, StepEntry::Paint(PaintEntry::Fill(_) | PaintEntry::Stroke(_))))
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum PenAnchor { Start = 0, Center = 1, End = 2 }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PenSpan { pub x: Option<f64>, pub y: Option<f64>, pub dx: Option<Length>, pub dy: Option<Length>, pub anchor: Option<PenAnchor> }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum FitAdjust { Spacing = 0, Stretch = 1 }
#[derive(Clone, Debug, PartialEq)] pub struct FitSpan { pub length: f64, pub adjust: Option<FitAdjust> }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum UprightMode { Combine = 0, Separate = 1 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub struct UprightSpan { pub mode: UprightMode }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum ReadingLayout { Apart = 0, Together = 1, Zhuyin = 2 }
pub const READING_DEFAULT_SIZE_RATIO: f64 = 0.5;
pub const ZHUYIN_DEFAULT_SIZE_RATIO: f64 = 0.3;
pub fn default_reading_size_px(base_size_px: f64, layout: ReadingLayout) -> f64 {
    let ratio = match layout {
        ReadingLayout::Zhuyin => ZHUYIN_DEFAULT_SIZE_RATIO,
        ReadingLayout::Apart | ReadingLayout::Together => READING_DEFAULT_SIZE_RATIO,
    };
    (base_size_px * ratio).max(1.0)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum ReadingSide { Auto = 0, Over = 1, Under = 2 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum ReadingOverhang { Auto = 0, None = 1 }
#[derive(Clone, Debug, PartialEq, Eq)] pub struct ReadingPair { pub base_len: u64, pub text: Arc<str> }
#[derive(Clone, Debug, PartialEq)]
pub struct ReadingSpan { pub pairs: Box<[ReadingPair]>, pub layout: Option<ReadingLayout>, pub style: Option<u64>, pub side: Option<ReadingSide>, pub overhang: Option<ReadingOverhang> }
#[derive(Clone, Debug, PartialEq)]
pub enum SpanBody { Pair(PairSpan), Treatment(Box<TreatmentSpan>), Pen(PenSpan), Fit(FitSpan), Upright(UprightSpan), Reading(ReadingSpan) }
#[derive(Clone, Debug, PartialEq)] pub struct Span { pub mark: u64, pub range: TextRange, pub body: SpanBody }
#[derive(Clone, Debug, PartialEq)]
pub struct Story {
    pub text: Arc<str>, pub fonts: Box<[FontDescriptor]>, pub chars: Box<[CharStyle]>, pub paragraphs: Box<[ParagraphStyle]>,
    pub runs: Box<[(u64, u64)]>, pub para_rows: Box<[(u64, u64)]>, pub spans: Box<[Span]>,
    pub writing: Option<WritingMode>, pub next_mark: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum FrameKind { Point = 0, Box = 1, Path = 2, Area = 3 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum PathAlign { Baseline = 0, Ascender = 1, Descender = 2, Center = 3 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum BlockAlign { Start = 0, Center = 1, End = 2, Justify = 3 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum BoxSizing { Fixed = 0, AutoBlock = 1 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum FitMode { Fixed = 0, Grow = 1, Shrink = 2 }

#[derive(Clone, Debug, PartialEq)]
pub enum Operand {
    Owned { geometry: Arc<PathGeometry>, rule: FillRule, transform: Affine64 },
    Linked { link: u64, part_key: u64 },
}
#[derive(Clone, Copy, Debug, PartialEq)] pub enum Padding { Edges([f64; 4]), Disk(f64) }
#[derive(Clone, Debug, PartialEq)] pub struct Region { pub operands: Box<[Operand]>, pub padding: Padding }
#[derive(Clone, Debug, PartialEq)] pub struct Exclusion { pub operand: Operand, pub distance: f64 }
#[derive(Clone, Copy, Debug, PartialEq)] pub struct FrameFit { pub mode: FitMode, pub min_ratio: f64, pub max_ratio: f64 }

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub kind: FrameKind, pub size: Option<[f64; 2]>, pub curve: Option<Arc<PathGeometry>>,
    pub start: Option<Length>, pub end: Option<Length>, pub path_flags: Option<u8>, pub path_align: Option<PathAlign>,
    pub block_align: Option<BlockAlign>, pub sizing: Option<BoxSizing>, pub regions: Option<Box<[Region]>>,
    pub exclusions: Option<Box<[Exclusion]>>, pub fit: Option<FrameFit>,
}
impl Frame {
    pub fn point() -> Self {
        Self { kind: FrameKind::Point, size: None, curve: None, start: None, end: None, path_flags: None, path_align: None, block_align: None, sizing: None, regions: None, exclusions: None, fit: None }
    }
    pub fn box_frame(width: f64, height: f64) -> Self { Self { kind: FrameKind::Box, size: Some([width, height]), ..Self::point() } }
    pub fn path(curve: Arc<PathGeometry>) -> Self { Self { kind: FrameKind::Path, curve: Some(curve), ..Self::point() } }
    pub fn area(regions: Vec<Region>) -> Self { Self { kind: FrameKind::Area, regions: Some(regions.into()), ..Self::point() } }
    pub fn linked_operands(&self) -> impl Iterator<Item = (u64, u64, bool)> + '_ {
        let reg = self.regions.iter().flat_map(|r| r.iter()).flat_map(|r| r.operands.iter()).filter_map(|o| match *o { Operand::Linked { link, part_key } => Some((link, part_key, true)), _ => None });
        let exc = self.exclusions.iter().flat_map(|e| e.iter()).filter_map(|e| match e.operand { Operand::Linked { link, part_key } => Some((link, part_key, false)), _ => None });
        reg.chain(exc)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BalloonBodyKind {
    Ellipse,
    RoundedRect([f64; 4]),
    Burst { reps: u64, depth: f64, phase: f64 },
    Cloud { reps: u64, depth: f64, phase: f64 },
    Wavy { reps: u64, depth: f64, phase: f64 },
    Drawn { geometry: Arc<PathGeometry>, rule: FillRule },
}
#[derive(Clone, Debug, PartialEq)]
pub struct BalloonBody {
    pub key: u64, pub frame: [f64; 4], pub rotation: f64, pub pin: [f64; 2], pub scale: f64, pub kind: BalloonBodyKind,
}
const ELLIPSE_STEPS: usize = 256;

fn ellipse_lengths(ax: f64, ay: f64) -> [f64; ELLIPSE_STEPS + 1] {
    let mut cum = [0.0f64; ELLIPSE_STEPS + 1];
    let mut prev = [0.0, -ay];
    for j in 1..=ELLIPSE_STEPS {
        let (sa, ca) = (std::f64::consts::TAU * j as f64 / ELLIPSE_STEPS as f64).sin_cos();
        let cur = [ax * sa, -ay * ca];
        cum[j] = cum[j - 1] + (cur[0] - prev[0]).hypot(cur[1] - prev[1]);
        prev = cur;
    }
    cum
}

fn ellipse_arc_samples(cx: f64, cy: f64, ax: f64, ay: f64, count: usize, phase: f64, half_step: bool) -> Vec<([f64; 2], [f64; 2])> {
    let cum = ellipse_lengths(ax, ay);
    let total = cum[ELLIPSE_STEPS].max(1e-12);
    let rem = phase.rem_euclid(std::f64::consts::TAU);
    let f0 = if rem < std::f64::consts::TAU { rem / std::f64::consts::TAU } else { 0.0 };
    let shift = if half_step { 0.5 } else { 0.0 };
    (0..count).map(|i| {
        let target = ((f0 + (i as f64 + shift) / count as f64).rem_euclid(1.0)) * total;
        let hi = cum.partition_point(|&v| v < target).clamp(1, ELLIPSE_STEPS);
        let u = ((target - cum[hi - 1]) / (cum[hi] - cum[hi - 1]).max(1e-12)).clamp(0.0, 1.0);
        let a = std::f64::consts::TAU * ((hi - 1) as f64 + u) / ELLIPSE_STEPS as f64;
        let (sa, ca) = a.sin_cos();
        let (nx, ny) = (ay * sa, -ax * ca);
        let nl = nx.hypot(ny).max(1e-12);
        ([cx + ax * sa, cy - ay * ca], [nx / nl, ny / nl])
    }).collect()
}

fn outline_has_area(geo: &PathGeometry, rule: FillRule) -> bool {
    let mut edge = 1u32;
    let flat = crate::authored::vector::region::flatten_geometry(geo, rule, |p| p, 0.25, &mut edge);
    if rule == FillRule::NonZero && flat.rings.iter().map(|r| r.signed_area()).sum::<f64>().abs() > 1e-6 {
        return true;
    }
    crate::authored::vector::region::normalize_shape(&flat.rings, flat.rule)
        .iter().map(|r| r.signed_area()).sum::<f64>() > 1e-9
}

const ELLIPSE_ARC: f64 = 0.552_284_749_830_793_4;

fn ellipse_geometry(cx: f64, cy: f64, ax: f64, ay: f64, m: Affine64) -> Result<PathGeometry, &'static str> {
    use crate::authored::vector::{Anchor, AnchorKind, Subpath};
    let anchors: Vec<Anchor> = [([cx, cy - ay], [ax, 0.]), ([cx + ax, cy], [0., ay]), ([cx, cy + ay], [-ax, 0.]), ([cx - ax, cy], [0., -ay])]
        .into_iter()
        .map(|(p, t)| { let h = m.map_vector([t[0] * ELLIPSE_ARC, t[1] * ELLIPSE_ARC]); Anchor::new(m.map(p), [-h[0], -h[1]], h, AnchorKind::SYMMETRIC) })
        .collect();
    PathGeometry::new(vec![Subpath::new(&anchors, true)])
}

struct BalloonBasis {
    frame: [f64; 4],
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    m: Affine64,
}

impl BalloonBody {
    fn checked_basis(&self) -> Result<BalloonBasis, &'static str> {
        let [x, y, w, h] = self.frame;
        if !(w > 0. && h > 0. && w.is_finite() && h.is_finite() && self.rotation.is_finite()
            && self.pin.iter().all(|v| v.is_finite()) && self.scale > 0. && self.scale.is_finite())
        { return Err("Invalid balloon body parameters"); }
        let (cx, cy, rx, ry) = (x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5);
        let (s, k) = self.rotation.sin_cos();
        let rot = Affine64([k, s, -s, k, cx - k * cx + s * cy, cy - s * cx - k * cy]);
        let scl = Affine64([self.scale, 0., 0., self.scale, self.pin[0] * (1. - self.scale), self.pin[1] * (1. - self.scale)]);
        Ok(BalloonBasis { frame: [x, y, w, h], cx, cy, rx, ry, m: scl.compose(rot) })
    }

    fn transformed(&self, affine: Affine64) -> Option<Self> {
        let ([x, y, w, h], (sin, cos)) = (self.frame, self.rotation.sin_cos());
        let (u, v) = (affine.map_vector([cos, sin]), affine.map_vector([-sin, cos]));
        let (p, q, det) = (u[0].hypot(u[1]), v[0].hypot(v[1]), u[0] * v[1] - u[1] * v[0]);
        let pin = affine.map(self.pin).map(canon_f64);
        let moved = if (u[0] * v[0] + u[1] * v[1]).abs() > 1e-9 * p * q {
            let (geometry, rule) = Self { scale: 1., ..self.clone() }.outline().ok()?;
            let geometry = geometry.transformed(|p| affine.map(p)).ok()?;
            let [x0, y0, x1, y1] = geometry.hull();
            Self { key: self.key, frame: [x0, y0, x1 - x0, y1 - y0], rotation: 0., pin, scale: self.scale, kind: BalloonBodyKind::Drawn { geometry: Arc::new(geometry), rule } }
        } else {
            let (p, q) = if (p - q).abs() <= 1e-9 * p.max(q) { (det.abs().sqrt(), det.abs().sqrt()) } else { (p, q) };
            let mirror = affine.mirror();
            let turned = self.rotation * mirror[0] * mirror[1];
            let (sin, cos) = turned.sin_cos();
            let across = u.map(|v| v * mirror[0]);
            let rotation = canon_f64(turned + (cos * across[1] - sin * across[0]).atan2(cos * across[0] + sin * across[1]));
            let center = [x + w * 0.5, y + h * 0.5];
            let ([cx, cy], w1, h1) = (affine.map(center), canon_f64(w * p), canon_f64(h * q));
            let phase = |phase: f64, bump: f64| match mirror {
                [1., 1.] => phase,
                [_, 1.] => (-phase - bump).rem_euclid(std::f64::consts::TAU),
                _ => (std::f64::consts::PI - phase - bump).rem_euclid(std::f64::consts::TAU),
            };
            let kind = match &self.kind {
                BalloonBodyKind::Ellipse => BalloonBodyKind::Ellipse,
                BalloonBodyKind::RoundedRect(r) => {
                    let [tl, tr, br, bl] = r.map(|v| canon_f64(v * p.min(q)));
                    let radii = match mirror { [1., 1.] => [tl, tr, br, bl], [_, 1.] => [tr, tl, bl, br], _ => [bl, br, tr, tl] };
                    if radii.iter().any(|v| !v.is_finite() || *v < 0.) { return None; }
                    BalloonBodyKind::RoundedRect(clamp_rounded_radii(radii, w1, h1))
                }
                BalloonBodyKind::Burst { reps, depth, phase: at } => BalloonBodyKind::Burst { reps: *reps, depth: *depth, phase: phase(*at, 0.) },
                BalloonBodyKind::Cloud { reps, depth, phase: at } => BalloonBodyKind::Cloud { reps: *reps, depth: *depth, phase: phase(*at, 0.) },
                BalloonBodyKind::Wavy { reps, depth, phase: at } => BalloonBodyKind::Wavy { reps: *reps, depth: *depth, phase: phase(*at, std::f64::consts::PI / *reps as f64) },
                BalloonBodyKind::Drawn { geometry, rule } => BalloonBodyKind::Drawn {
                    geometry: Arc::new(geometry.transformed(|at| [cx + mirror[0] * p * (at[0] - center[0]), cy + mirror[1] * q * (at[1] - center[1])]).ok()?),
                    rule: *rule,
                },
            };
            Self { key: self.key, frame: [canon_f64(cx - w1 * 0.5), canon_f64(cy - h1 * 0.5), w1, h1], rotation, pin, scale: self.scale, kind }
        };
        let [_, _, w, h] = moved.frame;
        (moved.frame.iter().chain(&moved.pin).all(|v| v.is_finite()) && w > 0. && h > 0. && moved.rotation.is_finite() && moved.outline().is_ok()).then_some(moved)
    }

    pub fn core(&self) -> Result<Option<PathGeometry>, &'static str> {
        let BalloonBasis { cx, cy, rx, ry, m, .. } = self.checked_basis()?;
        let m_rad = rx.min(ry);
        let (ax, ay) = match &self.kind {
            BalloonBodyKind::Burst { reps, depth, phase } | BalloonBodyKind::Wavy { reps, depth, phase } => {
                if *reps < 3 || !phase.is_finite() || !(0.0..1.0).contains(depth) { return Err("Invalid patterned body"); }
                let s = *depth * m_rad;
                (if rx <= ry { m_rad * (1.0 - *depth) } else { rx - s }, if ry < rx { m_rad * (1.0 - *depth) } else { ry - s })
            }
            BalloonBodyKind::Cloud { reps, depth, phase } => {
                if *reps < 3 || !phase.is_finite() || !(0.0..1.0).contains(depth) { return Err("Invalid patterned body"); }
                let perim = ellipse_lengths(rx, ry)[ELLIPSE_STEPS];
                let inset = *depth * (perim / (2.0 * *reps as f64 + std::f64::consts::TAU)).min(m_rad * 0.5);
                (rx - inset, ry - inset)
            }
            BalloonBodyKind::Ellipse | BalloonBodyKind::RoundedRect(_) | BalloonBodyKind::Drawn { .. } => return Ok(None),
        };
        Ok(Some(ellipse_geometry(cx, cy, ax, ay, m)?))
    }

    pub fn outline(&self) -> Result<(PathGeometry, FillRule), &'static str> {
        use crate::authored::vector::{Anchor, AnchorKind, Subpath};
        let BalloonBasis { frame: [x, y, w, h], cx, cy, rx, ry, m } = self.checked_basis()?;
        let m_rad = rx.min(ry);
        let max_a = crate::package::vector_records::MAX_PATH_ANCHORS;
        let (geo, rule) = match &self.kind {
            BalloonBodyKind::Ellipse => (ellipse_geometry(cx, cy, rx, ry, m)?, FillRule::NonZero),
            BalloonBodyKind::RoundedRect(r) => {
                if r.iter().any(|&v| !v.is_finite() || v < 0.) || r[0] + r[1] > w || r[1] + r[2] > h || r[2] + r[3] > w || r[3] + r[0] > h {
                    return Err("Invalid balloon rounded rectangle radii");
                }
                let specs = [([x + r[0], y], [x + w - r[1], y], [1., 0.], r[1]), ([x + w, y + r[1]], [x + w, y + h - r[2]], [0., 1.], r[2]),
                    ([x + w - r[2], y + h], [x + r[3], y + h], [-1., 0.], r[3]), ([x, y + h - r[3]], [x, y + r[0]], [0., -1.], r[0])];
                let mut raw = Vec::with_capacity(8);
                for (i, &(es, ee, dir, rad)) in specs.iter().enumerate() {
                    let prev_r = specs[(i + 3) % 4].3;
                    if prev_r > 0. { raw.push((es, [-dir[0] * prev_r * ELLIPSE_ARC, -dir[1] * prev_r * ELLIPSE_ARC], [0.; 2], AnchorKind::SMOOTH)); }
                    else if i == 0 { raw.push((es, [0.; 2], [0.; 2], AnchorKind::CORNER)); }
                    if rad > 0. {
                        let oh = [dir[0] * rad * ELLIPSE_ARC, dir[1] * rad * ELLIPSE_ARC];
                        if raw.last().is_some_and(|l| l.0 == ee) { raw.last_mut().unwrap().2 = oh; } else { raw.push((ee, [0.; 2], oh, AnchorKind::SMOOTH)); }
                        if i == 3 && raw[0].0 == specs[0].0 { raw[0].1 = [-specs[0].2[0] * rad * ELLIPSE_ARC, -specs[0].2[1] * rad * ELLIPSE_ARC]; }
                    } else if i < 3 { raw.push((ee, [0.; 2], [0.; 2], AnchorKind::CORNER)); }
                }
                let anchors: Vec<Anchor> = raw.into_iter().map(|(p, ih, oh, kind)| Anchor::new(m.map(p), m.map_vector(ih), m.map_vector(oh), kind)).collect();
                (PathGeometry::new(vec![Subpath::new(&anchors, true)])?, FillRule::NonZero)
            }
            BalloonBodyKind::Burst { reps, depth, phase } => {
                if *reps < 3 || !phase.is_finite() || !(0.0..1.0).contains(depth) { return Err("Invalid burst body"); }
                let count = usize::try_from(*reps).ok().and_then(|n| n.checked_mul(2)).filter(|&n| n <= max_a).ok_or("Balloon body exceeds anchor admission")?;
                let spike = *depth * m_rad;
                let (ax, ay) = (if rx <= ry { m_rad * (1.0 - *depth) } else { rx - spike }, if ry < rx { m_rad * (1.0 - *depth) } else { ry - spike });
                let samples = ellipse_arc_samples(cx, cy, ax, ay, count, *phase, false);
                let anchors: Vec<Anchor> = samples.into_iter().enumerate().map(|(i, (p, n))| {
                    let v = if i % 2 == 0 { [p[0] + n[0] * spike, p[1] + n[1] * spike] } else { p };
                    Anchor::corner(m.map(v))
                }).collect();
                (PathGeometry::new(vec![Subpath::new(&anchors, true)])?, FillRule::NonZero)
            }
            BalloonBodyKind::Cloud { reps, depth, phase } => {
                if *reps < 3 || !phase.is_finite() || !(0.0..1.0).contains(depth) { return Err("Invalid patterned body"); }
                let count = usize::try_from(*reps).ok().filter(|&n| n <= max_a).ok_or("Balloon body exceeds anchor admission")?;
                let perim = ellipse_lengths(rx, ry)[ELLIPSE_STEPS];
                let inset = *depth * (perim / (2.0 * count as f64 + std::f64::consts::TAU)).min(m_rad * 0.5);
                let feet: Vec<[f64; 2]> = ellipse_arc_samples(cx, cy, rx - inset, ry - inset, count, *phase, false).into_iter().map(|(p, _)| p).collect();
                let (mut ins, mut outs) = (vec![[0.; 2]; count], vec![[0.; 2]; count]);
                for i in 0..count {
                    let next = (i + 1) % count;
                    let (a, b) = (feet[i], feet[next]);
                    let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
                    let c = ex.hypot(ey).max(1e-12);
                    let u = depth.min(2.0 * inset / c);
                    let (tx, ty) = (ex / c, ey / c);
                    let (nx, ny) = (ty, -tx);
                    let (kt, kn) = ((c / 3.0) * (1.0 - u * u), (c / 3.0) * (2.0 * u));
                    outs[i] = [kt * tx + kn * nx, kt * ty + kn * ny];
                    ins[next] = [-kt * tx + kn * nx, -kt * ty + kn * ny];
                }
                let anchors: Vec<Anchor> = (0..count).map(|i| Anchor::new(m.map(feet[i]), m.map_vector(ins[i]), m.map_vector(outs[i]), AnchorKind::CORNER)).collect();
                (PathGeometry::new(vec![Subpath::new(&anchors, true)])?, FillRule::NonZero)
            }
            BalloonBodyKind::Wavy { reps, depth, phase } => {
                if *reps < 3 || !phase.is_finite() || !(0.0..1.0).contains(depth) { return Err("Invalid patterned body"); }
                let count = usize::try_from(*reps).ok().and_then(|n| n.checked_mul(2)).filter(|&n| n <= max_a).ok_or("Balloon body exceeds anchor admission")?;
                let amp = *depth * m_rad * 0.5;
                let (ax, ay) = (rx - amp, ry - amp);
                let verts: Vec<[f64; 2]> = ellipse_arc_samples(cx, cy, ax, ay, count, *phase, false).into_iter().map(|(p, _)| p).collect();
                let mids = ellipse_arc_samples(cx, cy, ax, ay, count, *phase, true);
                let (mut ins, mut outs) = (vec![[0.; 2]; count], vec![[0.; 2]; count]);
                for i in 0..count {
                    let next = (i + 1) % count;
                    let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
                    let (b, c, (mp, mn)) = (verts[i], verts[next], mids[i]);
                    let d = [mp[0] + sign * amp * mn[0], mp[1] + sign * amp * mn[1]];
                    let q = [2. * d[0] - 0.5 * (b[0] + c[0]), 2. * d[1] - 0.5 * (b[1] + c[1])];
                    outs[i] = [(q[0] - b[0]) * (2. / 3.), (q[1] - b[1]) * (2. / 3.)];
                    ins[next] = [(q[0] - c[0]) * (2. / 3.), (q[1] - c[1]) * (2. / 3.)];
                }
                let anchors: Vec<Anchor> = (0..count).map(|i| Anchor::new(m.map(verts[i]), m.map_vector(ins[i]), m.map_vector(outs[i]), AnchorKind::CORNER)).collect();
                (PathGeometry::new(vec![Subpath::new(&anchors, true)])?, FillRule::NonZero)
            }
            BalloonBodyKind::Drawn { geometry, rule } => (geometry.transformed(|p| m.map(p))?, *rule),
        };
        if !outline_has_area(&geo, rule) { return Err("Balloon body outline has no area"); }
        Ok((geo, rule))
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BalloonTailKind {
    Pointed,
    Round,
    Bubbles { count: u64, last_fraction: f64 },
    Link { other_body: u64, other_attach: f64, other_width: f64 },
}
#[derive(Clone, Debug, PartialEq)]
pub struct BalloonTail {
    pub key: u64, pub body_key: u64, pub attach: f64, pub centerline: Arc<PathGeometry>, pub base_width: f64, pub kind: BalloonTailKind,
}
pub fn clamp_rounded_radii(radii: [f64; 4], w: f64, h: f64) -> [f64; 4] {
    let cap = |a: &mut f64, b: &mut f64, lim: f64| {
        if *a + *b > lim {
            let k = lim / (*a + *b).max(1e-12);
            *a *= k;
            *b *= k;
            while *a + *b > lim {
                if *a >= *b { *a = a.next_down(); } else { *b = b.next_down(); }
            }
        }
    };
    let [mut a0, mut a1, mut a2, mut a3] = radii.map(|v| v.max(0.0));
    cap(&mut a0, &mut a1, w);
    cap(&mut a1, &mut a2, h);
    cap(&mut a2, &mut a3, w);
    cap(&mut a3, &mut a0, h);
    [a0, a1, a2, a3].map(canon_f64)
}

#[derive(Clone, Debug, PartialEq)]
pub struct BalloonRecipe { pub next_key: u64, pub bodies: Box<[BalloonBody]>, pub tails: Box<[BalloonTail]> }
impl BalloonRecipe {
    pub fn body(&self, key: u64) -> Option<&BalloonBody> { self.bodies.iter().find(|b| b.key == key) }
    pub fn transformed(&self, affine: Affine64) -> Option<Self> {
        affine.validate().ok()?;
        let [a, b, c, d, _, _] = affine.0;
        let det = a * d - b * c;
        let s = det.abs().sqrt();
        if !(s > 0. && s.is_finite()) { return None; }
        let keeps_fractions = affine.is_turn_and_even_scale();
        let bodies = self.bodies.iter().map(|body| body.transformed(affine)).collect::<Option<Vec<_>>>()?;
        let attach = |key: u64, at: f64| {
            if keeps_fractions { return Some(at); }
            let point = affine.map(self.body(key)?.attachment(at).ok()?.point);
            bodies.iter().find(|body| body.key == key)?.nearest_attachment(point).ok().map(|(at, _)| at)
        };
        let width = |w: f64| Some(canon_f64(w * s)).filter(|w| *w > 0. && w.is_finite());
        let tails = self.tails.iter().map(|tail| {
            let centerline = tail.centerline.transformed(|p| affine.map(p)).ok()?;
            if centerline.subpaths().len() != 1 || centerline.subpaths()[0].closed || !crate::package::text_frame::has_nonconstant_segment(&centerline.subpaths()[0]) { return None; }
            let kind = match tail.kind {
                BalloonTailKind::Link { other_body, other_attach, other_width } => BalloonTailKind::Link { other_body, other_attach: attach(other_body, other_attach)?, other_width: width(other_width)? },
                other => other,
            };
            Some(BalloonTail { key: tail.key, body_key: tail.body_key, attach: attach(tail.body_key, tail.attach)?, centerline: Arc::new(centerline), base_width: width(tail.base_width)?, kind })
        }).collect::<Option<Vec<_>>>()?;
        Some(Self { next_key: self.next_key, bodies: bodies.into(), tails: tails.into() })
    }
    pub fn footprint(&self) -> usize {
        let body_bytes: usize = self.bodies.iter().map(|b| 128 + match &b.kind { BalloonBodyKind::Drawn { geometry, .. } => geometry.anchor_count() * 48, _ => 32 }).sum();
        let tail_bytes: usize = self.tails.iter().map(|t| 128 + t.centerline.anchor_count() * 48).sum();
        64usize.saturating_add(body_bytes).saturating_add(tail_bytes)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum StepEntry {
    Paint(PaintEntry),
    Contents { unknown: Unknown },
    Map { op: Arc<StepOp>, unknown: Unknown },
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StepList { pub entries: Box<[StepEntry]> }
impl StepList {
    pub fn new(entries: Vec<StepEntry>) -> Self { Self { entries: entries.into() } }
    pub fn has_nonlinear_step(&self) -> bool {
        self.entries.iter().any(|e| matches!(e, StepEntry::Map { op, .. } if !matches!(op.as_ref(), StepOp::Affine(_))))
    }
    pub(crate) fn validate(&self, map_err: &'static str) -> Result<(), &'static str> {
        for entry in self.entries.iter() {
            match entry {
                StepEntry::Paint(PaintEntry::Stroke(s)) if s.ink_profile.is_some() => return Err("Ink profiles apply only to path strokes"),
                StepEntry::Map { op, .. } if crate::authored::vector::map::PlaneMap::new(op).is_none() => return Err(map_err),
                _ => {}
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum ResultMode { Native = 0, SourceOutlines = 1, SourcePixels = 2 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum MatchReason { Exact = 0, Catalog = 1, Name = 2, Substitute = 3, ScriptFallback = 4 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum CaretAffinity { Upstream = 0, Downstream = 1 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum ImageSampling { Nearest = 0, Linear = 1 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FamilyClass { Unknown = 0, Serif = 1, Sans = 2, Monospace = 3, Handwriting = 4, Display = 5, Symbol = 6, Emoji = 7 }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultStamp {
    pub mode: ResultMode, pub composer: Arc<str>, pub shaper: Arc<str>, pub unicode: Arc<str>, pub data_hash: Option<[u8; 32]>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ActualFace {
    pub descriptor: FontDescriptor, pub axes: Box<[(Tag4, f32)]>, pub synthesis: u8, pub reason: MatchReason,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResultRef { pub base: TextRange, pub aux: Option<(u64, TextRange)> }
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResultFragment {
    pub source: ResultRef, pub origin: [f64; 2], pub tangent: [f64; 2], pub ascent: f64, pub descent: f64, pub row: u64, pub region: u64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaretStop { pub offset: u64, pub caret: [f64; 2], pub affinity: CaretAffinity }
#[derive(Clone, Debug, PartialEq)]
pub struct ResultCluster {
    pub fragment: u64, pub source: ResultRef, pub primary_face: Option<u64>, pub bidi_level: u8,
    pub origin: [f64; 2], pub advance: [f64; 2], pub stops: Box<[CaretStop]>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct GlyphProv { pub face: u64, pub gid: u32 }
#[derive(Clone, Debug, PartialEq)]
pub struct ResultInstance {
    pub outline: u64, pub glyph: Option<GlyphProv>, pub cluster: Option<u64>, pub transform: Affine64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum CoverageRef { Instance(u64), Image(u64) }
#[derive(Clone, Debug, PartialEq)]
pub enum ResultDraw {
    Shape { coverage: Box<[CoverageRef]>, paints: Arc<Style> },
    Image { media_key: u64, transform: Affine64, sampling: ImageSampling, cluster: Option<u64>, glyph: Option<GlyphProv> },
    Group { opacity: f64, children: Box<[ResultDraw]> },
}
#[derive(Clone, Debug, PartialEq)]
pub struct FaceHint {
    pub digest: [u8; 32], pub face: u64, pub axes: Box<[(Tag4, f32)]>, pub class: FamilyClass,
    pub x_height: Option<f32>, pub scripts: Box<[Tag4]>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TextPlayback {
    pub stamp: ResultStamp, pub outlines: Box<[TextOutline]>, pub instances: Box<[ResultInstance]>,
    pub ink: Box<[ResultDraw]>, pub silhouette: Box<[CoverageRef]>,
}
impl TextPlayback {
    pub fn mode(&self) -> ResultMode { self.stamp.mode }
}
#[derive(Clone, Debug, PartialEq)]
pub struct TextResult {
    pub consumed: TextRange, pub faces: Box<[ActualFace]>,
    pub fragments: Box<[ResultFragment]>, pub clusters: Box<[ResultCluster]>,
    pub playback: TextPlayback, pub fit: f64, pub hints: Box<[FaceHint]>,
    pub unknown_ignorable: Box<[(u64, Arc<[u8]>)]>,
}
impl TextResult {
    pub fn waiting(consumed: TextRange) -> Self {
        let nothing: Arc<str> = "".into();
        let stamp = ResultStamp { mode: ResultMode::SourcePixels, composer: nothing.clone(), shaper: nothing.clone(), unicode: nothing, data_hash: None };
        Self {
            consumed, faces: Box::default(), fragments: Box::default(), clusters: Box::default(),
            playback: TextPlayback { stamp, outlines: Box::default(), instances: Box::default(), ink: Box::default(), silhouette: Box::default() },
            fit: 1.0, hints: Box::default(), unknown_ignorable: Box::default(),
        }
    }
    pub fn waits(&self) -> bool {
        let stamp = &self.playback.stamp;
        stamp.mode == ResultMode::SourcePixels
            && stamp.composer.is_empty()
            && stamp.shaper.is_empty()
            && stamp.unicode.is_empty()
            && stamp.data_hash.is_none()
            && self.faces.is_empty()
            && self.playback.outlines.is_empty()
            && self.playback.instances.is_empty()
            && self.playback.ink.is_empty()
            && self.playback.silhouette.is_empty()
            && self.hints.is_empty()
    }
    pub fn is_finite(&self) -> bool {
        fn placed(draws: &[ResultDraw]) -> bool {
            draws.iter().all(|draw| match draw {
                ResultDraw::Shape { .. } => true,
                ResultDraw::Image { transform, .. } => finite(&transform.0),
                ResultDraw::Group { children, .. } => placed(children),
            })
        }
        self.fit.is_finite()
            && self.fragments.iter().all(|f| finite(&f.origin) && finite(&f.tangent) && finite(&[f.ascent, f.descent]))
            && self.clusters.iter().all(|c| finite(&c.origin) && finite(&c.advance) && c.stops.iter().all(|s| finite(&s.caret)))
            && self.playback.instances.iter().all(|i| finite(&i.transform.0))
            && placed(&self.playback.ink)
    }
    pub fn stamp(&self) -> &ResultStamp { &self.playback.stamp }
    pub fn mode(&self) -> ResultMode { self.playback.stamp.mode }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TextState {
    Editable { story: Arc<Story>, frame: Arc<Frame>, result: Option<Arc<TextResult>> },
    Settled { playback: Option<Arc<TextPlayback>> },
}
impl TextState {
    pub fn is_settled(&self) -> bool { matches!(self, Self::Settled { .. }) }
    pub(crate) fn same_drawing(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Editable { result: a, .. }, Self::Editable { result: b, .. }) => a.as_ref().map(Arc::as_ptr) == b.as_ref().map(Arc::as_ptr),
            (Self::Settled { playback: a }, Self::Settled { playback: b }) => a.as_ref().map(Arc::as_ptr) == b.as_ref().map(Arc::as_ptr),
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextItem {
    pub id: ItemId,
    pub story_slot: usize,
    pub result_slot: usize,
    pub frame_bytes: Arc<[u8]>,
    pub steps: Option<Arc<StepList>>,
    pub hidden: bool,
    pub locked: bool,
    pub name: Option<Arc<str>>,
    pub placement: Affine64,
    pub media: Box<[usize]>,
    pub links: Box<[ItemId]>,
    pub(crate) state: TextState,
    pub unknown: Unknown,
}
impl TextItem {
    pub fn new(id: ItemId, story_slot: usize, result_slot: usize, frame_bytes: Arc<[u8]>) -> Self {
        Self {
            id, story_slot, result_slot, frame_bytes, steps: None, hidden: false, locked: false,
            name: None, placement: Affine64::default(), media: Box::default(), links: Box::default(),
            state: TextState::Settled { playback: None }, unknown: None,
        }
    }
    pub fn state(&self) -> &TextState { &self.state }
    pub fn region_links(&self) -> impl Iterator<Item = (ItemId, u64)> + '_ {
        let frame = if let TextState::Editable { frame, .. } = &self.state { Some(frame) } else { None };
        frame.into_iter().flat_map(|frame| frame.linked_operands()).filter(|&(.., in_regions)| in_regions)
            .filter_map(|(link, key, _)| Some((*self.links.get(usize::try_from(link).ok()?)?, key)))
    }
    pub fn is_unset(&self) -> bool {
        matches!(&self.state, TextState::Editable { result, .. } if result.as_ref().is_none_or(|result| result.waits()))
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.id.0 == 0 || self.id.0 == u64::MAX { return Err("A text item requires a valid identity"); }
        if self.frame_bytes.len() > MAX_FRAME_BYTES { return Err("Text frame exceeds admission"); }
        if self.media.len() > MAX_LIST { return Err("Text media table exceeds admission"); }
        if self.links.len() > MAX_LIST { return Err("Text link table exceeds admission"); }
        if self.name.as_deref().is_some_and(|n| n.len() > crate::authored::MAX_NAME_BYTES) { return Err("Text name exceeds admission"); }
        if self.steps.as_ref().is_some_and(|s| s.entries.len() > crate::package::vector_records::MAX_RECORDS) { return Err("Text steps exceed admission"); }
        if let Some(s) = &self.steps { s.validate("Text step map exceeds numerical support")?; }
        self.placement.validate().map_err(|_| "Invalid text placement")?;
        if self.links.iter().any(|id| id.0 == 0 || id.0 == u64::MAX) { return Err("Text link identity must be valid"); }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroupItem {
    pub id: ItemId,
    pub steps: Option<Arc<StepList>>,
    pub hidden: bool,
    pub locked: bool,
    pub name: Option<Arc<str>>,
    pub placement: Affine64,
    pub clip: Option<Arc<(PathGeometry, FillRule)>>,
    pub opacity: f64,
    pub unknown: Unknown,
}
impl GroupItem {
    pub fn new(id: ItemId) -> Self {
        Self { id, steps: None, hidden: false, locked: false, name: None, placement: Affine64::default(), clip: None, opacity: 1.0, unknown: None }
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.id.0 == 0 || self.id.0 == u64::MAX { return Err("A group item requires a valid identity"); }
        if self.name.as_deref().is_some_and(|n| n.len() > crate::authored::MAX_NAME_BYTES) { return Err("Group name exceeds admission"); }
        if self.steps.as_ref().is_some_and(|s| s.entries.len() > crate::package::vector_records::MAX_RECORDS) { return Err("Group steps exceed admission"); }
        if let Some(s) = &self.steps { s.validate("Group step map exceeds numerical support")?; }
        self.placement.validate().map_err(|_| "Invalid group placement")?;
        if !self.opacity.is_finite() || !(0.0..=1.0).contains(&self.opacity) { return Err("Invalid group opacity"); }
        if let Some(clip) = &self.clip {
            if clip.0.anchor_count() > crate::package::vector_records::MAX_PATH_ANCHORS { return Err("Group clip exceeds anchor admission"); }
            if !clip.0.subpaths().iter().all(|s| s.closed) { return Err("Group clip must be closed"); }
        }
        Ok(())
    }
}
