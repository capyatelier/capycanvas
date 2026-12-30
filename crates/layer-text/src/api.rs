use crate::analyze::{Boundaries, analyze_story};
use crate::treat::{DrawnLetters, caret_correction, uppermost_letter};
use layer_core::authored::{
    Affine64,
    text::{
        ActualFace, BoxSizing, CaretAffinity, FamilyClass, FitMode, FontDescriptor, Frame,
        FrameKind, Operand, ResultRef, Story, Tag4, TextRange, TextResult, WritingMode,
    },
};
use parley_engine::{Analysis, Analyzer};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub const COMPOSER_STAMP: &str = "capy-text/2";
pub const SHAPER_STAMP: &str = "harfrust/0.15.0";
pub const UNICODE_STAMP: &str = "17.0";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FaceKey(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssetTicket(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontOrigin {
    Library,
    Device,
    Substitute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlyphPresentation {
    Text,
    Emoji,
    Icon,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub descriptor: FontDescriptor,
    pub axes: Vec<(Tag4, f32)>,
    pub language: String,
    pub script: Tag4,
    pub sequence: String,
    pub presentation: GlyphPresentation,
    pub allow_fallback: bool,
    pub require_verified: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AxisRange {
    pub tag: Tag4,
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub key: FaceKey,
    pub descriptor: FontDescriptor,
    pub axes: Vec<AxisRange>,
    pub scripts: Vec<Tag4>,
    pub languages: Vec<String>,
    pub origin: FontOrigin,
    pub catalog_order: u32,
    pub family_class: FamilyClass,
    pub is_color: bool,
    pub is_icon_font: bool,
    pub is_menu_font: bool,
    pub fetchable: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidates {
    pub inventory_version: u64,
    pub pending_index: Option<AssetTicket>,
    pub entries: Vec<Candidate>,
}

#[derive(Clone)]
pub enum FontDataSource {
    WholeFile {
        bytes: Arc<[u8]>,
        face_index: u32,
        digest: Option<[u8; 32]>,
        digest_checked: bool,
    },
    TableCallback {
        tables: harfrust::font::TableFunction,
        face_index: u32,
    },
}

impl std::fmt::Debug for FontDataSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WholeFile {
                bytes,
                face_index,
                digest,
                ..
            } => f
                .debug_struct("WholeFile")
                .field("len", &bytes.len())
                .field("face_index", face_index)
                .field("has_digest", &digest.is_some())
                .finish(),
            Self::TableCallback { face_index, .. } => f
                .debug_struct("TableCallback")
                .field("face_index", face_index)
                .finish(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Load {
    Ready(FontDataSource),
    Pending(AssetTicket),
    Unavailable,
}

pub trait FontSource {
    fn candidates(&self, query: &Query) -> Candidates;
    fn load(&self, key: FaceKey) -> Load;
    fn covers(&self, _key: FaceKey, _sequence: &str) -> Option<bool> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubstitutionConsent {
    RequireVerified,
    AllowFallback,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PreviousClusterFace {
    pub source: ResultRef,
    pub face: Option<ActualFace>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PreviousComposition {
    pub consumed: TextRange,
    pub cluster_faces: Vec<PreviousClusterFace>,
    pub preserved_ranges: Vec<TextRange>,
    pub preserved_reading_ranges: Vec<(u64, TextRange)>,
}

impl PreviousComposition {
    pub fn from_result(
        result: &TextResult,
        preserved_ranges: Vec<TextRange>,
        preserved_reading_ranges: Vec<(u64, TextRange)>,
    ) -> Self {
        let cluster_faces = result
            .clusters
            .iter()
            .map(|c| PreviousClusterFace {
                source: c.source,
                face: c
                    .primary_face
                    .and_then(|idx| usize::try_from(idx).ok())
                    .and_then(|i| result.faces.get(i))
                    .cloned(),
            })
            .collect();
        Self {
            consumed: result.consumed,
            cluster_faces,
            preserved_ranges,
            preserved_reading_ranges,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComposeInput {
    pub story: Arc<Story>,
    pub frame: Arc<Frame>,
    pub placement: Affine64,
    pub area_sources: Option<Arc<crate::area::AreaSources>>,
    pub revision: u64,
    pub previous: Option<Arc<PreviousComposition>>,
    pub consent: SubstitutionConsent,
    pub policy_version: u32,
}

impl ComposeInput {
    pub fn new(story: Arc<Story>, frame: Arc<Frame>) -> Self {
        Self {
            story,
            frame,
            placement: Affine64::default(),
            area_sources: None,
            revision: 0,
            previous: None,
            consent: SubstitutionConsent::AllowFallback,
            policy_version: 1,
        }
    }

    pub fn with_area_sources(mut self, sources: Arc<crate::area::AreaSources>) -> Self {
        self.area_sources = Some(sources);
        self
    }

    pub fn with_placement(mut self, placement: Affine64) -> Self {
        self.placement = placement;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnsupportedFeature {
    AreaFrame,
    Exclusions,
    FrameFit,
    PenSpan,
    FitSpan,
    MongolianScript,
}

impl UnsupportedFeature {
    pub fn reason(self) -> &'static str {
        match self {
            Self::AreaFrame => "Text inside a shape area cannot be retyped yet",
            Self::Exclusions => "Text with wrap exclusions cannot be retyped yet",
            Self::FrameFit => "Text with auto-fit scaling cannot be retyped yet",
            Self::PenSpan => "Text with manual pen positions cannot be retyped yet",
            Self::FitSpan => "Text with fitted span lengths cannot be retyped yet",
            Self::MongolianScript => "Mongolian vertical text cannot be retyped yet",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChoiceReason {
    MissingFont {
        descriptor: FontDescriptorLite,
        range: TextRange,
    },
    UnverifiedFace {
        descriptor: FontDescriptorLite,
        range: TextRange,
    },
    AmbiguousFace {
        descriptor: FontDescriptorLite,
        range: TextRange,
    },
    AmbiguousPreviousFace {
        range: TextRange,
    },
    MissingGlyphReplacement {
        mark: u64,
        gid: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontDescriptorLite {
    pub families: Vec<String>,
    pub postscript: Option<String>,
    pub catalog: Option<String>,
    pub digest: Option<[u8; 32]>,
    pub face: u64,
}

impl From<&FontDescriptor> for FontDescriptorLite {
    fn from(d: &FontDescriptor) -> Self {
        Self {
            families: d.families.iter().map(|s| s.to_string()).collect(),
            postscript: d.postscript.as_ref().map(|s| s.to_string()),
            catalog: d.catalog.as_ref().map(|s| s.to_string()),
            digest: d.digest,
            face: d.face.unwrap_or(0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposeError {
    Unsupported(UnsupportedFeature),
    InvalidStory(&'static str),
    InvalidFrame(&'static str),
    BudgetExceeded(&'static str),
    AdmissionExceeded(&'static str),
    NonFiniteGeometry(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkBudget {
    pub max_scalars_shaped: u64,
    pub max_states: u64,
    pub max_transitions: u64,
}

impl Default for WorkBudget {
    fn default() -> Self {
        Self {
            max_scalars_shaped: 1 << 24,
            max_states: 1 << 20,
            max_transitions: 1 << 22,
        }
    }
}

#[derive(Default)]
pub struct Work<'a> {
    pub budget: WorkBudget,
    pub scalars_shaped: u64,
    pub states: u64,
    pub transitions: u64,
    pub cancel: Option<&'a AtomicBool>,
}

impl<'a> Work<'a> {
    pub fn with_cancel(cancel: &'a AtomicBool) -> Self {
        Self {
            cancel: Some(cancel),
            ..Self::default()
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    pub fn charge_scalars(&mut self, count: u64) -> Result<(), ComposeError> {
        self.scalars_shaped = self.scalars_shaped.saturating_add(count);
        if self.scalars_shaped > self.budget.max_scalars_shaped {
            return Err(ComposeError::BudgetExceeded("Shaping scalar budget exceeded"));
        }
        Ok(())
    }

    pub fn charge_states(&mut self, count: u64) -> Result<(), ComposeError> {
        self.states = self.states.saturating_add(count);
        if self.states > self.budget.max_states {
            return Err(ComposeError::BudgetExceeded("Layout state budget exceeded"));
        }
        Ok(())
    }

    pub fn charge_transitions(&mut self, count: u64) -> Result<(), ComposeError> {
        self.transitions = self.transitions.saturating_add(count);
        if self.transitions > self.budget.max_transitions {
            return Err(ComposeError::BudgetExceeded("Layout transition budget exceeded"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CaretPos {
    pub offset: u64,
    pub affinity: CaretAffinity,
}

impl CaretPos {
    pub const fn new(offset: u64, affinity: CaretAffinity) -> Self {
        Self { offset, affinity }
    }

    pub const fn downstream(offset: u64) -> Self {
        Self {
            offset,
            affinity: CaretAffinity::Downstream,
        }
    }

    pub const fn upstream(offset: u64) -> Self {
        Self {
            offset,
            affinity: CaretAffinity::Upstream,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaretGeometry {
    pub origin: [f64; 2],
    pub ascent_vec: [f64; 2],
    pub descent_vec: [f64; 2],
    pub row: u64,
    pub bidi_level: u8,
    pub offset: u64,
    pub affinity: CaretAffinity,
}

impl CaretGeometry {
    pub fn start_point(&self) -> [f64; 2] {
        [
            self.origin[0] + self.ascent_vec[0],
            self.origin[1] + self.ascent_vec[1],
        ]
    }

    pub fn end_point(&self) -> [f64; 2] {
        [
            self.origin[0] + self.descent_vec[0],
            self.origin[1] + self.descent_vec[1],
        ]
    }

    pub fn bounds(&self) -> [f64; 4] {
        let a = self.start_point();
        let b = self.end_point();
        [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaretPair {
    pub primary: CaretGeometry,
    pub secondary: Option<CaretGeometry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HitResult {
    pub pos: CaretPos,
    pub row: u64,
    pub inside: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SelectionRange {
    pub anchor: u64,
    pub focus: u64,
    pub focus_affinity: CaretAffinity,
}

impl SelectionRange {
    pub const fn caret(pos: CaretPos) -> Self {
        Self {
            anchor: pos.offset,
            focus: pos.offset,
            focus_affinity: pos.affinity,
        }
    }

    pub const fn ordered(self) -> (u64, u64) {
        if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }

    pub const fn is_empty(self) -> bool {
        self.anchor == self.focus
    }

    pub const fn as_text_range(self) -> TextRange {
        let (a, b) = self.ordered();
        TextRange::new(a, b - a)
    }

    pub const fn focus_pos(self) -> CaretPos {
        CaretPos {
            offset: self.focus,
            affinity: self.focus_affinity,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionQuad {
    pub origin: [f64; 2],
    pub inline_vec: [f64; 2],
    pub ascent_vec: [f64; 2],
    pub descent_vec: [f64; 2],
    pub row: u64,
    pub range: TextRange,
}

impl SelectionQuad {
    pub fn corners(&self) -> [[f64; 2]; 4] {
        let p0 = [
            self.origin[0] + self.ascent_vec[0],
            self.origin[1] + self.ascent_vec[1],
        ];
        let p1 = [p0[0] + self.inline_vec[0], p0[1] + self.inline_vec[1]];
        let p2 = [
            self.origin[0] + self.inline_vec[0] + self.descent_vec[0],
            self.origin[1] + self.inline_vec[1] + self.descent_vec[1],
        ];
        let p3 = [
            self.origin[0] + self.descent_vec[0],
            self.origin[1] + self.descent_vec[1],
        ];
        [p0, p1, p2, p3]
    }

    pub fn bounds(&self) -> [f64; 4] {
        let c = self.corners();
        let min_x = c[0][0].min(c[1][0]).min(c[2][0]).min(c[3][0]);
        let min_y = c[0][1].min(c[1][1]).min(c[2][1]).min(c[3][1]);
        let max_x = c[0][0].max(c[1][0]).max(c[2][0]).max(c[3][0]);
        let max_y = c[0][1].max(c[1][1]).max(c[2][1]).max(c[3][1]);
        [min_x, min_y, max_x, max_y]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClusterEditInfo {
    pub source: TextRange,
    pub origin: [f64; 2],
    pub advance: [f64; 2],
    pub bidi_level: u8,
    pub is_whitespace: bool,
    pub is_hard_break: bool,
    pub drawn: Affine64,
    pub cluster: usize,
}

impl ClusterEditInfo {
    fn owns(&self, stop: &CaretGeometry) -> bool {
        let end = self.source.end().unwrap_or(self.source.start);
        match stop.affinity {
            CaretAffinity::Downstream => (self.source.start..end).contains(&stop.offset),
            CaretAffinity::Upstream => self.source.start < stop.offset && stop.offset <= end,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LineEditInfo {
    pub row: u64,
    pub region: u64,
    pub paragraph_index: usize,
    pub source_range: TextRange,
    pub content_range: TextRange,
    pub baseline_origin: [f64; 2],
    pub tangent: [f64; 2],
    pub ascent: f64,
    pub descent: f64,
    pub inline_start: f64,
    pub inline_end: f64,
    pub paragraph_level: u8,
    pub visual_stops: Vec<CaretGeometry>,
    pub clusters: Vec<ClusterEditInfo>,
}

fn cross(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

impl LineEditInfo {
    fn heights_along(&self, [x, y]: [f64; 2]) -> ([f64; 2], [f64; 2]) {
        ([y * self.ascent, -x * self.ascent], [-y * self.descent, x * self.descent])
    }

    fn offset_from_start(&self, point: [f64; 2]) -> [f64; 2] {
        [point[0] - self.baseline_origin[0], point[1] - self.baseline_origin[1]]
    }

    fn is_curved(&self) -> bool {
        self.clusters.iter().any(|cluster| {
            cross(self.tangent, self.offset_from_start(cluster.origin)).abs() > 1e-6
                || cross(self.tangent, cluster.advance).abs() > 1e-6
        })
    }

    fn letter_directions(&self) -> impl Iterator<Item = [f64; 2]> {
        let curved = self.is_curved();
        self.clusters.iter().scan(self.tangent, move |direction, cluster| {
            let [x, y] = cluster.advance;
            let length = x.hypot(y);
            if curved && length > 1e-6 {
                *direction = [x / length, y / length];
            }
            Some(*direction)
        })
    }

    fn letter_quads(&self) -> impl Iterator<Item = SelectionQuad> {
        self.clusters.iter().zip(self.letter_directions()).map(|(cluster, direction)| {
            let (ascent_vec, descent_vec) = self.heights_along(direction);
            SelectionQuad {
                origin: cluster.origin,
                inline_vec: cluster.advance,
                ascent_vec,
                descent_vec,
                row: self.row,
                range: cluster.source,
            }
        })
    }

    fn distance_to(&self, letter: &ClusterEditInfo, direction: [f64; 2], point: [f64; 2]) -> f64 {
        let from = [point[0] - letter.origin[0], point[1] - letter.origin[1]];
        let (along, down) = (dot(from, direction), cross(direction, from));
        let length = dot(letter.advance, direction);
        let beside = (-along).max(along - length).max(0.0);
        let above = (-self.ascent - down).max(down - self.descent).max(0.0);
        beside.hypot(above)
    }

    fn nearest_turned_letter(&self, point: [f64; 2]) -> Option<(f64, &ClusterEditInfo, [f64; 2])> {
        if !self.is_curved() {
            return None;
        }
        let letters = self.clusters.iter().zip(self.letter_directions());
        letters
            .map(|(cluster, direction)| (self.distance_to(cluster, direction, point), cluster, direction))
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    fn letters_drawn_over(&self, point: [f64; 2]) -> impl Iterator<Item = (&Self, &ClusterEditInfo)> {
        self.clusters.iter().zip(self.letter_directions()).filter_map(move |(letter, direction)| {
            let laid_out = letter.drawn.inverse()?.map(point);
            (!letter.is_hard_break && self.distance_to(letter, direction, laid_out) == 0.0).then_some((self, letter))
        })
    }

    pub fn bounds(&self) -> [f64; 4] {
        if self.is_curved() {
            let nowhere = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
            return self.letter_quads().fold(nowhere, |all, quad| {
                let [x0, y0, x1, y1] = quad.bounds();
                [all[0].min(x0), all[1].min(y0), all[2].max(x1), all[3].max(y1)]
            });
        }
        let (av, dv) = self.heights_along(self.tangent);
        let len = (self.inline_end - self.inline_start).max(0.0);
        let orig = [
            self.baseline_origin[0] + self.tangent[0] * self.inline_start,
            self.baseline_origin[1] + self.tangent[1] * self.inline_start,
        ];
        let quad = SelectionQuad {
            origin: orig,
            inline_vec: [self.tangent[0] * len, self.tangent[1] * len],
            ascent_vec: av,
            descent_vec: dv,
            row: self.row,
            range: self.source_range,
        };
        quad.bounds()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MoveDirection {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MoveUnit {
    Letter,
    Word,
    LineEdge,
    Row,
    Paragraph,
    StoryEdge,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoveResult {
    pub pos: CaretPos,
    pub preferred_cross: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditMap {
    pub writing: WritingMode,
    pub story_len: u64,
    pub consumed: TextRange,
    pub overset: TextRange,
    pub lines: Vec<LineEditInfo>,
    pub paragraph_ranges: Vec<TextRange>,
    pub word_boundaries: Vec<u64>,
    pub grapheme_boundaries: Vec<u64>,
}

impl EditMap {
    pub fn empty(writing: WritingMode) -> Self {
        Self {
            writing,
            story_len: 0,
            consumed: TextRange::new(0, 0),
            overset: TextRange::new(0, 0),
            lines: Vec::new(),
            paragraph_ranges: vec![TextRange::new(0, 0)],
            word_boundaries: vec![0],
            grapheme_boundaries: vec![0],
        }
    }

    pub fn writing(&self) -> WritingMode {
        self.writing
    }

    pub fn is_vertical(&self) -> bool {
        self.writing != WritingMode::HorizontalTb
    }

    pub fn rows(&self) -> &[LineEditInfo] {
        &self.lines
    }

    pub fn row(&self, row: u64) -> Option<&LineEditInfo> {
        self.lines.iter().find(|l| l.row == row)
    }

    pub fn row_fragments(&self, row: u64) -> impl Iterator<Item = &LineEditInfo> {
        self.lines.iter().filter(move |l| l.row == row)
    }

    fn distinct_rows(&self) -> Vec<u64> {
        let mut rows = Vec::new();
        for l in &self.lines {
            if rows.last().copied() != Some(l.row) {
                rows.push(l.row);
            }
        }
        rows
    }

    pub fn row_count(&self) -> usize {
        self.distinct_rows().len()
    }

    fn fragment_index_for(&self, pos: CaretPos) -> Option<(usize, usize)> {
        let clamped = pos.offset.min(self.story_len);
        let mut fallback: Option<(usize, usize)> = None;
        for (li, line) in self.lines.iter().enumerate() {
            for (si, stop) in line.visual_stops.iter().enumerate() {
                if stop.offset == clamped {
                    if stop.affinity == pos.affinity {
                        return Some((li, si));
                    }
                    if fallback.is_none() {
                        fallback = Some((li, si));
                    }
                }
            }
        }
        if fallback.is_some() {
            return fallback;
        }
        let mut best: Option<(u64, usize, usize)> = None;
        for (li, line) in self.lines.iter().enumerate() {
            for (si, stop) in line.visual_stops.iter().enumerate() {
                let dist = stop.offset.abs_diff(clamped);
                if best.is_none_or(|(bd, _, _)| dist < bd) {
                    best = Some((dist, li, si));
                }
            }
        }
        best.map(|(_, li, si)| (li, si))
    }

    fn row_visual_fragments(&self, row: u64) -> Vec<usize> {
        let mut idxs: Vec<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.row == row)
            .map(|(i, _)| i)
            .collect();
        idxs.sort_by(|&a, &b| {
            let mid = |l: &LineEditInfo| {
                let m = 0.5 * (l.inline_start + l.inline_end);
                dot(l.baseline_origin, l.tangent) + m
            };
            mid(&self.lines[a]).total_cmp(&mid(&self.lines[b]))
        });
        idxs
    }

    pub fn row_of(&self, pos: CaretPos) -> Option<u64> {
        self.caret_for_pos_opt(pos).map(|c| c.row)
    }

    fn default_caret(&self, pos: CaretPos) -> CaretGeometry {
        let (av, dv) = match self.writing {
            WritingMode::HorizontalTb => ([0.0, -16.0], [0.0, 4.0]),
            WritingMode::VerticalRl | WritingMode::VerticalLr => ([8.0, 0.0], [-8.0, 0.0]),
        };
        CaretGeometry {
            origin: [0.0, 0.0],
            ascent_vec: av,
            descent_vec: dv,
            row: 0,
            bidi_level: 0,
            offset: pos.offset.min(self.story_len),
            affinity: pos.affinity,
        }
    }

    fn caret_for_pos_opt(&self, pos: CaretPos) -> Option<CaretGeometry> {
        let (li, si) = self.fragment_index_for(pos)?;
        Some(self.lines[li].visual_stops[si])
    }

    pub fn caret_at(&self, pos: CaretPos) -> CaretGeometry {
        self.caret_for_pos_opt(pos)
            .unwrap_or_else(|| self.default_caret(pos))
    }

    pub fn carets_for_offset(&self, offset: u64) -> CaretPair {
        let clamped = offset.min(self.story_len);
        let mut matches: Vec<CaretGeometry> = Vec::new();
        for line in &self.lines {
            for stop in &line.visual_stops {
                if stop.offset == clamped {
                    matches.push(*stop);
                }
            }
        }
        if matches.is_empty() {
            return CaretPair {
                primary: self.caret_at(CaretPos::downstream(clamped)),
                secondary: None,
            };
        }
        let primary_idx = matches
            .iter()
            .position(|c| c.affinity == CaretAffinity::Downstream)
            .unwrap_or(0);
        let primary = matches[primary_idx];
        let secondary = matches
            .iter()
            .enumerate()
            .find(|&(i, c)| {
                i != primary_idx
                    && ((c.origin[0] - primary.origin[0]).abs() > 1e-4
                        || (c.origin[1] - primary.origin[1]).abs() > 1e-4
                        || c.row != primary.row
                        || c.bidi_level != primary.bidi_level)
            })
            .map(|(_, &c)| c);
        CaretPair { primary, secondary }
    }

    pub fn ime_anchor_rect(&self, pos: CaretPos) -> [f64; 4] {
        self.caret_at(pos).bounds()
    }

    fn point_row_distance(line: &LineEditInfo, point: [f64; 2]) -> (f64, bool) {
        if let Some((distance, ..)) = line.nearest_turned_letter(point) {
            return (distance, distance == 0.0);
        }
        let dx = point[0] - line.baseline_origin[0];
        let dy = point[1] - line.baseline_origin[1];
        let nx = -line.tangent[1];
        let ny = line.tangent[0];
        let cross = dx * nx + dy * ny;
        if cross < -line.ascent {
            ((-line.ascent - cross).abs(), false)
        } else if cross > line.descent {
            ((cross - line.descent).abs(), false)
        } else {
            (0.0, true)
        }
    }

    fn hit_test_in_fragment(line: &LineEditInfo, point: [f64; 2]) -> (CaretPos, f64) {
        if line.visual_stops.is_empty() {
            return (CaretPos::downstream(line.source_range.start), f64::INFINITY);
        }
        let letter = line.nearest_turned_letter(point);
        let direction = letter.map_or(line.tangent, |(_, _, direction)| direction);
        let proj = |p: [f64; 2]| dot(line.offset_from_start(p), direction);
        let in_letter = |offset: u64| {
            letter.is_none_or(|(_, cluster, _)| {
                let end = cluster.source.end().unwrap_or(cluster.source.start);
                (cluster.source.start..=end).contains(&offset)
            })
        };
        let target = proj(point);
        let mut best_idx = 0usize;
        let mut best_dist = f64::INFINITY;
        for (i, stop) in line.visual_stops.iter().enumerate().filter(|(_, stop)| in_letter(stop.offset)) {
            let d = (proj(stop.origin) - target).abs();
            if d < best_dist {
                best_dist = d;
                best_idx = i;
            }
        }
        let stop = line.visual_stops[best_idx];
        (CaretPos::new(stop.offset, stop.affinity), best_dist)
    }

    pub fn hit_test_in_row(&self, row: u64, point: [f64; 2]) -> CaretPos {
        let mut best: Option<(f64, CaretPos)> = None;
        for line in self.row_fragments(row) {
            let (pos, dist) = Self::hit_test_in_fragment(line, point);
            if best.is_none_or(|(bd, _)| dist < bd) {
                best = Some((dist, pos));
            }
        }
        best.map_or(CaretPos::downstream(0), |(_, pos)| pos)
    }

    fn hit_test_letters(&self, result: Option<&TextResult>, point: [f64; 2]) -> Option<HitResult> {
        let hits: Vec<_> = self.lines.iter().flat_map(|line| line.letters_drawn_over(point)).collect();
        let (line, letter) = match hits[..] {
            [] => return None,
            [hit] if self.lines.iter().flat_map(|line| &line.clusters).any(|letter| letter.drawn != Affine64::default()) => hit,
            [_] => return None,
            _ => {
                let letters: Vec<_> = hits.iter().map(|(_, letter)| (letter.cluster, letter.source.start)).collect();
                hits[uppermost_letter(result, &letters)?]
            }
        };
        let along = letter.drawn.map_vector(letter.advance);
        let distance = |stop: &CaretGeometry| dot([stop.origin[0] - point[0], stop.origin[1] - point[1]], along).abs();
        let stop = line.visual_stops.iter().filter(|stop| letter.owns(stop)).min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
        Some(HitResult { pos: CaretPos::new(stop.offset, stop.affinity), row: line.row, inside: true })
    }

    pub fn hit_test(&self, result: Option<&TextResult>, point: [f64; 2]) -> HitResult {
        if self.lines.is_empty() {
            return HitResult {
                pos: CaretPos::downstream(0),
                row: 0,
                inside: false,
            };
        }
        if let Some(hit) = self.hit_test_letters(result, point) {
            return hit;
        }

        let frag_dists = |line: &LineEditInfo| -> (f64, bool, f64) {
            let (cross_dist, in_band) = Self::point_row_distance(line, point);
            let inline_pos = (point[0] - line.baseline_origin[0]) * line.tangent[0]
                + (point[1] - line.baseline_origin[1]) * line.tangent[1];
            let inline_dist = if line.is_curved() {
                cross_dist
            } else if inline_pos < line.inline_start {
                line.inline_start - inline_pos
            } else if inline_pos > line.inline_end {
                inline_pos - line.inline_end
            } else {
                0.0
            };
            (cross_dist, in_band, inline_dist)
        };

        for line in &self.lines {
            let (_, in_band, inline_dist) = frag_dists(line);
            if in_band && inline_dist <= 1e-6 {
                let (pos, _) = Self::hit_test_in_fragment(line, point);
                return HitResult { pos, row: line.row, inside: true };
            }
        }

        let mut region_bounds: Vec<(u64, [f64; 4])> = Vec::new();
        for line in &self.lines {
            let b = line.bounds();
            if let Some((_, rb)) = region_bounds.iter_mut().find(|(r, _)| *r == line.region) {
                rb[0] = rb[0].min(b[0]);
                rb[1] = rb[1].min(b[1]);
                rb[2] = rb[2].max(b[2]);
                rb[3] = rb[3].max(b[3]);
            } else {
                region_bounds.push((line.region, b));
            }
        }
        let target_region = if region_bounds.len() > 1 {
            region_bounds
                .iter()
                .map(|&(reg, [x0, y0, x1, y1])| {
                    let dx = (x0 - point[0]).max(point[0] - x1).max(0.0);
                    let dy = (y0 - point[1]).max(point[1] - y1).max(0.0);
                    (reg, dx.hypot(dy))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(reg, _)| reg)
        } else {
            None
        };

        let mut best_line_idx = 0usize;
        let mut best_cross = f64::INFINITY;
        let mut best_in_band = false;
        let mut best_inline_dist = f64::INFINITY;

        for (i, line) in self.lines.iter().enumerate() {
            if let Some(reg) = target_region
                && line.region != reg
            {
                continue;
            }
            let (cross_dist, in_band, inline_dist) = frag_dists(line);
            let better = cross_dist < best_cross - 1e-6
                || ((cross_dist - best_cross).abs() <= 1e-6 && inline_dist < best_inline_dist);
            if better {
                best_line_idx = i;
                best_cross = cross_dist;
                best_in_band = in_band;
                best_inline_dist = inline_dist;
            }
        }

        let line = &self.lines[best_line_idx];
        let (pos, _) = Self::hit_test_in_fragment(line, point);
        HitResult {
            pos,
            row: line.row,
            inside: best_in_band && best_inline_dist <= 1e-6,
        }
    }

    pub fn selection_shapes(&self, start: u64, end: u64) -> Vec<SelectionQuad> {
        let (lo, hi) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        if lo == hi {
            return Vec::new();
        }
        let mut quads: Vec<SelectionQuad> = Vec::new();
        for line in &self.lines {
            for (cl, direction) in line.clusters.iter().zip(line.letter_directions()) {
                let (av, dv) = line.heights_along(direction);
                let cs = cl.source.start;
                let ce = cl.source.end().unwrap_or(cs);
                let ov_s = cs.max(lo);
                let ov_e = ce.min(hi);
                if ov_s >= ov_e {
                    continue;
                }
                let (mut orig, mut adv) = (cl.origin, cl.advance);
                if ov_s > cs || ov_e < ce {
                    let span = (ce - cs) as f64;
                    let t0 = (ov_s - cs) as f64 / span;
                    let t1 = (ov_e - cs) as f64 / span;
                    let (a, b) = if cl.bidi_level % 2 == 1 {
                        (1.0 - t1, 1.0 - t0)
                    } else {
                        (t0, t1)
                    };
                    orig = [
                        cl.origin[0] + cl.advance[0] * a,
                        cl.origin[1] + cl.advance[1] * a,
                    ];
                    adv = [cl.advance[0] * (b - a), cl.advance[1] * (b - a)];
                }
                let q = SelectionQuad {
                    origin: cl.drawn.map(orig),
                    inline_vec: cl.drawn.map_vector(adv),
                    ascent_vec: cl.drawn.map_vector(av),
                    descent_vec: cl.drawn.map_vector(dv),
                    row: line.row,
                    range: TextRange::new(ov_s, ov_e - ov_s),
                };
                if let Some(prev) = quads.last_mut()
                    && prev.row == q.row
                    && prev.ascent_vec == q.ascent_vec
                    && prev.descent_vec == q.descent_vec
                    && (prev.origin[0] + prev.inline_vec[0] - q.origin[0]).abs() < 1e-4
                    && (prev.origin[1] + prev.inline_vec[1] - q.origin[1]).abs() < 1e-4
                {
                    prev.inline_vec[0] += q.inline_vec[0];
                    prev.inline_vec[1] += q.inline_vec[1];
                    let prev_end = prev.range.end().unwrap_or(prev.range.start);
                    let new_start = prev.range.start.min(q.range.start);
                    let new_end = prev_end.max(q.range.end().unwrap_or(q.range.start));
                    prev.range = TextRange::new(new_start, new_end - new_start);
                } else {
                    quads.push(q);
                }
            }
        }
        quads
    }

    pub fn prev_grapheme(&self, offset: u64) -> u64 {
        let idx = self.grapheme_boundaries.partition_point(|&b| b < offset);
        if idx == 0 {
            0
        } else {
            self.grapheme_boundaries[idx - 1]
        }
    }

    pub fn next_grapheme(&self, offset: u64) -> u64 {
        let idx = self.grapheme_boundaries.partition_point(|&b| b <= offset);
        self.grapheme_boundaries
            .get(idx)
            .copied()
            .unwrap_or(self.story_len)
    }

    pub fn prev_word(&self, offset: u64) -> u64 {
        let idx = self.word_boundaries.partition_point(|&b| b < offset);
        if idx == 0 {
            0
        } else {
            self.word_boundaries[idx - 1]
        }
    }

    pub fn next_word(&self, offset: u64) -> u64 {
        let idx = self.word_boundaries.partition_point(|&b| b <= offset);
        self.word_boundaries
            .get(idx)
            .copied()
            .unwrap_or(self.story_len)
    }

    pub fn prev_paragraph(&self, offset: u64) -> u64 {
        let mut prev = 0u64;
        for r in &self.paragraph_ranges {
            if r.start < offset {
                prev = r.start;
            } else {
                break;
            }
        }
        prev
    }

    pub fn next_paragraph(&self, offset: u64) -> u64 {
        for r in &self.paragraph_ranges {
            if r.start > offset {
                return r.start;
            }
        }
        self.story_len
    }

    pub fn word_range_at(&self, offset: u64) -> TextRange {
        let clamped = offset.min(self.story_len);
        let idx = self.word_boundaries.partition_point(|&b| b <= clamped);
        let start = if idx > 0 {
            self.word_boundaries[idx - 1]
        } else {
            0
        };
        let end = self
            .word_boundaries
            .get(idx)
            .copied()
            .unwrap_or(self.story_len);
        TextRange::new(start, end.saturating_sub(start))
    }

    pub fn line_range_at(&self, pos: CaretPos) -> TextRange {
        if let Some(row) = self.row_of(pos) {
            let mut frags = self.row_fragments(row);
            if let Some(first) = frags.next() {
                let last = frags.last().unwrap_or(first);
                let start = first.source_range.start;
                let end = last.source_range.end().unwrap_or(last.source_range.start);
                return TextRange::new(start, end.saturating_sub(start));
            }
        }
        TextRange::new(0, 0)
    }

    pub fn paragraph_range_at(&self, offset: u64) -> TextRange {
        let clamped = offset.min(self.story_len);
        for r in &self.paragraph_ranges {
            let end = r.end().unwrap_or(r.start);
            if clamped >= r.start && clamped <= end {
                return *r;
            }
        }
        self.paragraph_ranges
            .last()
            .copied()
            .unwrap_or(TextRange::new(0, 0))
    }

    pub fn erase_range(&self, offset: u64, backward: bool, by_word: bool) -> TextRange {
        let clamped = offset.min(self.story_len);
        if backward {
            let start = if by_word {
                self.prev_word(clamped)
            } else {
                self.prev_grapheme(clamped)
            };
            TextRange::new(start, clamped.saturating_sub(start))
        } else {
            let end = if by_word {
                self.next_word(clamped)
            } else {
                self.next_grapheme(clamped)
            };
            TextRange::new(clamped, end.saturating_sub(clamped))
        }
    }

    pub fn line_start(&self, pos: CaretPos) -> CaretPos {
        if let Some(row) = self.row_of(pos)
            && let Some(first) = self.row_fragments(row).next()
        {
            return CaretPos::downstream(first.content_range.start);
        }
        CaretPos::downstream(0)
    }

    pub fn line_end(&self, pos: CaretPos) -> CaretPos {
        if let Some(row) = self.row_of(pos)
            && let Some(last) = self.row_fragments(row).last()
        {
            let end = last.content_range.end().unwrap_or(last.content_range.start);
            return CaretPos::upstream(end);
        }
        CaretPos::upstream(self.story_len)
    }

    fn inline_delta(&self, dir: MoveDirection) -> Option<i32> {
        match (self.writing, dir) {
            (WritingMode::HorizontalTb, MoveDirection::Left) => Some(-1),
            (WritingMode::HorizontalTb, MoveDirection::Right) => Some(1),
            (WritingMode::VerticalRl | WritingMode::VerticalLr, MoveDirection::Up) => Some(-1),
            (WritingMode::VerticalRl | WritingMode::VerticalLr, MoveDirection::Down) => Some(1),
            _ => None,
        }
    }

    fn row_delta(&self, dir: MoveDirection) -> Option<i32> {
        match (self.writing, dir) {
            (WritingMode::HorizontalTb, MoveDirection::Up) => Some(-1),
            (WritingMode::HorizontalTb, MoveDirection::Down) => Some(1),
            (WritingMode::VerticalRl, MoveDirection::Right) => Some(-1),
            (WritingMode::VerticalRl, MoveDirection::Left) => Some(1),
            (WritingMode::VerticalLr, MoveDirection::Left) => Some(-1),
            (WritingMode::VerticalLr, MoveDirection::Right) => Some(1),
            _ => None,
        }
    }

    pub fn move_letter(&self, pos: CaretPos, dir: MoveDirection) -> CaretPos {
        let Some(delta) = self.inline_delta(dir) else {
            return self.move_row(pos, dir, None).pos;
        };
        let Some((line_idx, cur_idx)) = self.fragment_index_for(pos) else {
            return pos;
        };
        let line = &self.lines[line_idx];
        let stops = &line.visual_stops;
        if stops.is_empty() {
            return pos;
        }
        let cur = stops[cur_idx];

        let pick_entry = |target_line: &LineEditInfo, from_start: bool| -> Option<CaretPos> {
            let iter: Box<dyn Iterator<Item = &CaretGeometry>> = if from_start {
                Box::new(target_line.visual_stops.iter())
            } else {
                Box::new(target_line.visual_stops.iter().rev())
            };
            let mut first_stop: Option<CaretPos> = None;
            for s in iter {
                let cand = CaretPos::new(s.offset, s.affinity);
                if first_stop.is_none() {
                    first_stop = Some(cand);
                }
                if cand != CaretPos::new(cur.offset, cur.affinity) {
                    return Some(cand);
                }
            }
            first_stop
        };

        if delta > 0 {
            let mut next = cur_idx + 1;
            while next < stops.len() && stops[next].offset == cur.offset {
                next += 1;
            }
            if next < stops.len() {
                let s = stops[next];
                return CaretPos::new(s.offset, s.affinity);
            }
        } else if cur_idx > 0 {
            let mut prev = cur_idx;
            while prev > 0 {
                prev -= 1;
                if stops[prev].offset != cur.offset {
                    let s = stops[prev];
                    return CaretPos::new(s.offset, s.affinity);
                }
            }
        }

        let vis_row = self.row_visual_fragments(line.row);
        if let Some(pos_in_row) = vis_row.iter().position(|&i| i == line_idx) {
            if delta > 0
                && pos_in_row + 1 < vis_row.len()
                && let Some(p) = pick_entry(&self.lines[vis_row[pos_in_row + 1]], true)
            {
                return p;
            } else if delta < 0
                && pos_in_row > 0
                && let Some(p) = pick_entry(&self.lines[vis_row[pos_in_row - 1]], false)
            {
                return p;
            }
        }

        let distinct = self.distinct_rows();
        let Some(row_pos) = distinct.iter().position(|&r| r == line.row) else {
            return pos;
        };
        let is_rtl_h = self.writing == WritingMode::HorizontalTb && line.paragraph_level % 2 == 1;
        let forward_row = (delta > 0) ^ is_rtl_h;
        let target_row = if forward_row {
            distinct.get(row_pos + 1).copied()
        } else if row_pos > 0 {
            Some(distinct[row_pos - 1])
        } else {
            None
        };
        if let Some(tr) = target_row {
            let target_vis = self.row_visual_fragments(tr);
            let enter_from_start = delta > 0;
            let chosen = if enter_from_start {
                target_vis.first().copied()
            } else {
                target_vis.last().copied()
            };
            if let Some(ti) = chosen
                && let Some(p) = pick_entry(&self.lines[ti], enter_from_start)
            {
                return p;
            }
        }
        pos
    }

    pub fn move_word(&self, pos: CaretPos, dir: MoveDirection) -> CaretPos {
        let Some(delta) = self.inline_delta(dir) else {
            return self.move_paragraph(pos, dir);
        };
        let cur = self.caret_at(pos);
        let rtl_visual = cur.bidi_level % 2 == 1;
        let logical_forward = (delta > 0) ^ rtl_visual;
        let next_off = if logical_forward {
            self.next_word(pos.offset)
        } else {
            self.prev_word(pos.offset)
        };
        CaretPos::downstream(next_off)
    }

    pub fn move_row(
        &self,
        pos: CaretPos,
        dir: MoveDirection,
        preferred_cross: Option<f64>,
    ) -> MoveResult {
        let Some(delta) = self.row_delta(dir) else {
            return MoveResult {
                pos: self.move_letter(pos, dir),
                preferred_cross: None,
            };
        };
        if self.lines.is_empty() {
            return MoveResult {
                pos,
                preferred_cross,
            };
        }
        let cur = self.caret_at(pos);
        let distinct = self.distinct_rows();
        let cur_row_pos = distinct.iter().position(|&r| r == cur.row).unwrap_or(0);
        let inline_coord = preferred_cross.unwrap_or(match self.writing {
            WritingMode::HorizontalTb => cur.origin[0],
            WritingMode::VerticalRl | WritingMode::VerticalLr => cur.origin[1],
        });

        let target_row = if delta < 0 {
            if cur_row_pos == 0 {
                return MoveResult {
                    pos: CaretPos::downstream(0),
                    preferred_cross: Some(inline_coord),
                };
            }
            distinct[cur_row_pos - 1]
        } else {
            if cur_row_pos + 1 >= distinct.len() {
                return MoveResult {
                    pos: CaretPos::upstream(self.story_len),
                    preferred_cross: Some(inline_coord),
                };
            }
            distinct[cur_row_pos + 1]
        };

        let target_line = self.row(target_row).unwrap_or(&self.lines[0]);
        let query_pt = match self.writing {
            WritingMode::HorizontalTb => [inline_coord, target_line.baseline_origin[1]],
            WritingMode::VerticalRl | WritingMode::VerticalLr => {
                [target_line.baseline_origin[0], inline_coord]
            }
        };
        let next_pos = self.hit_test_in_row(target_row, query_pt);
        MoveResult {
            pos: next_pos,
            preferred_cross: Some(inline_coord),
        }
    }

    pub fn move_paragraph(&self, pos: CaretPos, dir: MoveDirection) -> CaretPos {
        let forward = self
            .row_delta(dir)
            .or_else(|| self.inline_delta(dir))
            .is_some_and(|d| d > 0);
        let offset = if forward {
            self.next_paragraph(pos.offset)
        } else {
            self.prev_paragraph(pos.offset)
        };
        CaretPos::downstream(offset)
    }

    pub fn move_caret(
        &self,
        pos: CaretPos,
        dir: MoveDirection,
        unit: MoveUnit,
        preferred_cross: Option<f64>,
    ) -> MoveResult {
        match unit {
            MoveUnit::Letter => MoveResult {
                pos: self.move_letter(pos, dir),
                preferred_cross: None,
            },
            MoveUnit::Word => MoveResult {
                pos: self.move_word(pos, dir),
                preferred_cross: None,
            },
            MoveUnit::Row => self.move_row(pos, dir, preferred_cross),
            MoveUnit::Paragraph => MoveResult {
                pos: self.move_paragraph(pos, dir),
                preferred_cross: None,
            },
            MoveUnit::LineEdge => {
                let to_end = self
                    .inline_delta(dir)
                    .or_else(|| self.row_delta(dir))
                    .is_some_and(|d| d > 0);
                let next = if to_end {
                    self.line_end(pos)
                } else {
                    self.line_start(pos)
                };
                MoveResult {
                    pos: next,
                    preferred_cross: None,
                }
            }
            MoveUnit::StoryEdge => {
                let to_end = self
                    .row_delta(dir)
                    .or_else(|| self.inline_delta(dir))
                    .is_some_and(|d| d > 0);
                let next = if to_end {
                    CaretPos::upstream(self.story_len)
                } else {
                    CaretPos::downstream(0)
                };
                MoveResult {
                    pos: next,
                    preferred_cross: None,
                }
            }
        }
    }

    pub fn text_bounds(&self) -> Option<[f64; 4]> {
        let mut bounds: Option<[f64; 4]> = None;
        for line in &self.lines {
            let b = line.bounds();
            bounds = Some(match bounds {
                None => b,
                Some(a) => [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])],
            });
        }
        bounds
    }

    pub fn from_result(story: &Story, result: &TextResult) -> Self {
        let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
        let story_len = story.text.len() as u64;
        let consumed_end = result.consumed.end().unwrap_or(0).min(story_len);
        let overset = TextRange::new(consumed_end, story_len.saturating_sub(consumed_end));

        let analyzed = analyze_story(story, &mut Analyzer::new(), &mut Analysis::new()).unwrap_or_default();
        let Boundaries { paragraphs: paragraph_ranges, words: word_boundaries, graphemes: grapheme_boundaries } = Boundaries::of(&analyzed.paragraphs, story_len);

        let letters = if story.has_treatments() { DrawnLetters::read(story, result) } else { DrawnLetters::default() };
        let mut lines: Vec<LineEditInfo> = Vec::new();
        for (frag_idx, frag) in result.fragments.iter().enumerate() {
            if frag.source.aux.is_some() {
                continue;
            }
            let mut stops = Vec::new();
            let mut clusters = Vec::new();
            let mut min_inline = f64::INFINITY;
            let mut max_inline = f64::NEG_INFINITY;

            for (cl_idx, cl) in result.clusters.iter().enumerate() {
                if cl.fragment != frag_idx as u64 || cl.source.aux.is_some() {
                    continue;
                }
                let cs = cl.source.base.start as usize;
                let ce = cl.source.base.end().unwrap_or(cl.source.base.start) as usize;
                let slice = story.text.get(cs..ce).unwrap_or("");
                let is_hard_break = slice == "\n" || slice == "\u{2028}";
                let is_whitespace = !slice.is_empty() && slice.chars().all(|c| c.is_whitespace());
                let p0 = (cl.origin[0] - frag.origin[0]) * frag.tangent[0]
                    + (cl.origin[1] - frag.origin[1]) * frag.tangent[1];
                let p1 = p0 + cl.advance[0] * frag.tangent[0] + cl.advance[1] * frag.tangent[1];
                min_inline = min_inline.min(p0).min(p1);
                max_inline = max_inline.max(p0).max(p1);
                let drawn = letters.cluster(cl_idx).map_or_else(
                    || caret_correction(Affine64::default(), cl.origin, cl.advance, &cl.stops),
                    |(_, drawn)| drawn,
                );
                clusters.push(ClusterEditInfo {
                    source: cl.source.base,
                    origin: cl.origin,
                    advance: cl.advance,
                    bidi_level: cl.bidi_level,
                    is_whitespace,
                    is_hard_break,
                    drawn,
                    cluster: cl_idx,
                });
                stops.push(&cl.stops);
            }
            if !min_inline.is_finite() {
                min_inline = 0.0;
                max_inline = 0.0;
            }
            let base = frag.source.base;
            let mut content_end = base.end().unwrap_or(base.start);
            if content_end > base.start {
                let s = story
                    .text
                    .get(base.start as usize..content_end as usize)
                    .unwrap_or("");
                if s.ends_with('\n') {
                    content_end -= 1;
                } else if s.ends_with('\u{2028}') {
                    content_end -= '\u{2028}'.len_utf8() as u64;
                }
            }
            let para_idx = paragraph_ranges
                .iter()
                .position(|r| base.start >= r.start && base.start <= r.end().unwrap_or(r.start))
                .unwrap_or(0);
            let paragraph_level = clusters.first().map_or(0, |c| c.bidi_level & 1);
            let mut line = LineEditInfo {
                row: frag.row,
                region: frag.region,
                paragraph_index: para_idx,
                source_range: base,
                content_range: TextRange::new(base.start, content_end.saturating_sub(base.start)),
                baseline_origin: frag.origin,
                tangent: frag.tangent,
                ascent: frag.ascent,
                descent: frag.descent,
                inline_start: min_inline,
                inline_end: max_inline,
                paragraph_level,
                visual_stops: Vec::new(),
                clusters,
            };
            line.visual_stops = line
                .letter_quads()
                .zip(&line.clusters)
                .zip(stops)
                .flat_map(|((letter, cluster), stops)| {
                    stops.iter().map(move |stop| CaretGeometry {
                        origin: stop.caret,
                        ascent_vec: cluster.drawn.map_vector(letter.ascent_vec),
                        descent_vec: cluster.drawn.map_vector(letter.descent_vec),
                        row: letter.row,
                        bidi_level: cluster.bidi_level,
                        offset: stop.offset,
                        affinity: stop.affinity,
                    })
                })
                .collect();
            lines.push(line);
        }

        let mut para_rtl = vec![false; paragraph_ranges.len().max(1)];
        for (p_idx, is_rtl) in para_rtl.iter_mut().enumerate() {
            let min_lvl = lines
                .iter()
                .filter(|l| l.paragraph_index == p_idx)
                .flat_map(|l| l.clusters.iter().map(|c| c.bidi_level))
                .min();
            if min_lvl.is_some_and(|l| l % 2 == 1) {
                *is_rtl = true;
            }
        }
        for line in &mut lines {
            if let Some(&is_rtl) = para_rtl.get(line.paragraph_index) {
                line.paragraph_level = u8::from(is_rtl);
            }
        }

        Self {
            writing,
            story_len,
            consumed: result.consumed,
            overset,
            lines,
            paragraph_ranges,
            word_boundaries,
            grapheme_boundaries,
        }
    }

    pub fn from_result_for_frame(story: &Story, frame: &Frame, result: &TextResult) -> Self {
        let mut map = Self::from_result(story, result);
        if map.lines.is_empty() {
            let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
            let is_vert = writing != WritingMode::HorizontalTb;
            let tangent = if is_vert { [0.0, 1.0] } else { [1.0, 0.0] };
            let ins_c = story
                .para_rows
                .first()
                .and_then(|&(_, c)| story.chars.get(c as usize));
            let size = ins_c.and_then(|c| c.size).unwrap_or(16.0);
            let (ascent, descent) = if is_vert {
                (size * 0.5, size * 0.5)
            } else {
                (size * 0.8, size * 0.2)
            };
            let origin = match (frame.kind, writing) {
                (FrameKind::Box, WritingMode::HorizontalTb) => [0.0, ascent],
                (FrameKind::Box, WritingMode::VerticalRl) => {
                    let w = frame.size.map_or(0.0, |s| s[0]);
                    [w - ascent, 0.0]
                }
                (FrameKind::Box, WritingMode::VerticalLr) => [descent, 0.0],
                _ => [0.0, 0.0],
            };
            let av = [tangent[1] * ascent, -tangent[0] * ascent];
            let dv = [-tangent[1] * descent, tangent[0] * descent];
            map.lines.push(LineEditInfo {
                row: 0,
                region: 0,
                paragraph_index: 0,
                source_range: TextRange::new(0, 0),
                content_range: TextRange::new(0, 0),
                baseline_origin: origin,
                tangent,
                ascent,
                descent,
                inline_start: 0.0,
                inline_end: 0.0,
                paragraph_level: 0,
                visual_stops: vec![CaretGeometry {
                    origin,
                    ascent_vec: av,
                    descent_vec: dv,
                    row: 0,
                    bidi_level: 0,
                    offset: 0,
                    affinity: CaretAffinity::Downstream,
                }],
                clusters: Vec::new(),
            });
        }
        map
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoBlockAdjustment {
    pub new_size: [f64; 2],
    pub new_placement: Affine64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposalMedia {
    pub width: u32,
    pub height: u32,
    pub rgba8: Arc<[u8]>,
}

impl ProposalMedia {
    pub fn to_image(&self) -> Result<layer_core::authored::Image, String> {
        use layer_core::color::{
            SampleDepth,
            source::{SourceBuilder, SourceChannels, SourceInterpretation},
        };
        let mut builder = SourceBuilder::new(
            [self.width, self.height],
            SourceInterpretation {
                channels: SourceChannels::Rgba,
                depth: SampleDepth::U8,
                profile: Default::default(),
                profile_assumed: false,
            },
            layer_core::ProjectLimits::default().asset_bytes as usize,
        )?;
        let row_bytes = (self.width as usize) * 4;
        for y in 0..self.height as usize {
            builder.push_row(&self.rgba8[y * row_bytes..(y + 1) * row_bytes])?;
        }
        Ok(layer_core::authored::Image::new(Arc::new(builder.finish()?)))
    }

    pub fn has_coverage_alpha(&self) -> bool {
        self.rgba8.as_chunks::<4>().0.iter().any(|px| px[3] > 0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub result: TextResult,
    pub edit_map: EditMap,
    pub auto_block: Option<AutoBlockAdjustment>,
    pub media: Vec<ProposalMedia>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Ready(Box<Proposal>),
    NeedAssets(Vec<AssetTicket>),
    NeedChoice(Vec<ChoiceReason>),
    Cancelled,
    Failed(ComposeError),
}

#[derive(Default)]
pub struct Composer {
    state: crate::compose::ComposerState,
}

impl Composer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn compose(
        &mut self,
        input: &ComposeInput,
        fonts: &dyn FontSource,
        work: &mut Work<'_>,
    ) -> Outcome {
        self.state.compose(input, fonts, work)
    }

    pub fn clear_caches(&mut self) {
        self.state.clear_caches();
    }

    #[cfg(test)]
    pub fn last_shaped_paragraphs(&self) -> usize {
        self.state.last_shaped_paragraphs()
    }

    #[cfg(test)]
    pub fn cache_lens(&self) -> (usize, usize) {
        self.state.cache_lens()
    }

    #[cfg(test)]
    pub fn outline_cache_faces(&self) -> usize {
        self.state.outline_cache_faces()
    }
}

pub fn check_supported(story: &Story, frame: &Frame) -> Result<(), ComposeError> {
    if let Some(fit) = frame.fit {
        if !matches!(frame.kind, FrameKind::Box | FrameKind::Area) {
            return Err(ComposeError::InvalidFrame("Frame fit is only allowed on box and area frames"));
        }
        if !(fit.min_ratio.is_finite()
            && fit.max_ratio.is_finite()
            && fit.min_ratio > 0.0
            && fit.max_ratio > 0.0
            && fit.min_ratio <= fit.max_ratio)
        {
            return Err(ComposeError::InvalidFrame("Invalid frame fit ratios"));
        }
        if frame.sizing == Some(BoxSizing::AutoBlock) && fit.mode != FitMode::Fixed {
            return Err(ComposeError::InvalidFrame("Auto-block box requires fixed fit"));
        }
        match fit.mode {
            FitMode::Fixed if fit.min_ratio != 1.0 || fit.max_ratio != 1.0 => {
                return Err(ComposeError::InvalidFrame("Fixed fit requires ratios 1, 1"));
            }
            FitMode::Shrink if fit.max_ratio > 1.0 => {
                return Err(ComposeError::InvalidFrame("Shrink fit requires ratios <= 1"));
            }
            FitMode::Grow => {
                if fit.min_ratio < 1.0 {
                    return Err(ComposeError::InvalidFrame("Grow fit requires ratios >= 1"));
                }
                if frame.kind != FrameKind::Area {
                    return Err(ComposeError::InvalidFrame("Grow fit requires an area frame"));
                }
                let has_pos = frame.regions.as_deref().is_some_and(|regs| {
                    regs.iter().any(|r| {
                        r.operands
                            .iter()
                            .any(|o| matches!(*o, Operand::Linked { part_key, .. } if part_key > 0))
                    })
                });
                if !has_pos {
                    return Err(ComposeError::InvalidFrame(
                        "Grow fit requires a positive linked balloon body in regions",
                    ));
                }
            }
            _ => {}
        }
    }
    for sp in story.spans.iter() {
        match &sp.body {
            layer_core::authored::text::SpanBody::Pen(_) => {
                return Err(ComposeError::Unsupported(UnsupportedFeature::PenSpan));
            }
            layer_core::authored::text::SpanBody::Fit(_) => {
                return Err(ComposeError::Unsupported(UnsupportedFeature::FitSpan));
            }
            _ => {}
        }
    }
    for c in story.chars.iter() {
        if let Some(lang) = c.language.as_deref() {
            let lower = lang.to_ascii_lowercase();
            if lower == "mn-mong" || lower.starts_with("mn-mong-") {
                return Err(ComposeError::Unsupported(UnsupportedFeature::MongolianScript));
            }
        }
    }
    if story
        .text
        .chars()
        .any(|ch| ('\u{1800}'..='\u{18AF}').contains(&ch))
    {
        return Err(ComposeError::Unsupported(UnsupportedFeature::MongolianScript));
    }
    Ok(())
}

fn pair_cluster_gap(result: &TextResult, left_start: u64, right_start: u64) -> Option<f64> {
    let left = result.clusters.iter().find(|c| c.source.aux.is_none() && c.source.base.start == left_start)?;
    let right = result.clusters.iter().find(|c| c.source.aux.is_none() && c.source.base.start == right_start)?;
    let frag = (left.fragment == right.fragment).then(|| result.fragments.get(left.fragment as usize))??;
    let sign = if left.bidi_level % 2 == 1 { -1.0 } else { 1.0 };
    let (dx, dy) = (right.origin[0] - left.origin[0], right.origin[1] - left.origin[1]);
    Some(sign * (dx * frag.tangent[0] + dy * frag.tangent[1]))
}

pub fn auto_pair_kerns_em<E>(
    story: &Story,
    pairs: &[(u64, u64, u64)],
    natural: Option<&TextResult>,
    mut compose: impl FnMut(&Story) -> Result<Option<TextResult>, E>,
) -> Result<Vec<Option<f64>>, E> {
    if pairs.is_empty() { return Ok(Vec::new()); }
    let owned_nat;
    let nat = match natural.filter(|r| pairs.iter().all(|&(l, s, _)| pair_cluster_gap(r, l, s).is_some())) {
        Some(r) => r,
        None => match compose(story)? {
            Some(r) => { owned_nat = r; &owned_nat }
            None => return Ok(vec![None; pairs.len()]),
        },
    };
    let mut zero_story = story.clone();
    let valid: Vec<bool> = pairs
        .iter()
        .map(|&(l, s, r)| {
            pair_cluster_gap(nat, l, s).is_some()
                && zero_story.set_pair_kern(l, s, r, Some(layer_core::authored::text::Length::em(0.0))).map(|n| zero_story = n).is_ok()
        })
        .collect();
    if !valid.iter().any(|&ok| ok) { return Ok(vec![None; pairs.len()]); }
    let Some(zero) = compose(&zero_story)? else { return Ok(vec![None; pairs.len()]); };
    Ok(pairs
        .iter()
        .zip(valid)
        .map(|(&(l, s, _), ok)| {
            let em = ok.then(|| story.base_char_style_at(l as usize).size.unwrap_or(16.0).max(1e-6))?;
            Some((pair_cluster_gap(nat, l, s)? - pair_cluster_gap(&zero, l, s)?) / em)
        })
        .collect())
}
