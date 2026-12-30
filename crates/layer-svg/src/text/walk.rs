use crate::dom::select_switch_child;
use crate::limits::{SvgImportError, SvgImportLimits, check_cancelled};
use crate::paint::{
    PaintContext, PaintSlot, RasterPaintReason, ResolvedPaint, parse_paint_order,
    parse_stroke_params, resolve_text_paint,
};
use crate::style::{
    ComputedStyle, LengthAxis, SODIPODI_NS, Stylesheet, UnitContext, Visibility,
    extract_url_token, parse_opacity_value,
};
use crate::text::baseline::BaselineEdge;
use crate::text::fonts::{
    EmbeddedFonts, SYNTH_BOLD, build_requested_descriptor, parse_baseline_shift_step,
    parse_emphasis, parse_font_families, parse_font_features, parse_font_slant,
    parse_font_variations, parse_font_weight, parse_font_width, parse_kerning,
    parse_letter_spacing, parse_line_height, parse_optical_size, parse_paragraph_style,
    parse_text_case, parse_text_combine_upright, parse_text_decoration_bits,
    parse_text_orientation, parse_underline_side, resolve_font_entry, sanitize_language_tag,
};
use layer_core::authored::text::{
    CharStyle, FitAdjust, FitSpan, FontDescriptor, FontSlant, FrameKind, Length, LengthUnit,
    PairSpan, ParagraphStyle, PenAnchor, PenSpan, PivotAnchor, Span, SpanBody, Story, Tag4,
    TextAlign, TextPosition, TextRange, TreatmentPivot, TreatmentSpan,
    TreatmentTransform, TreatmentUnit, UprightMode, UprightSpan, WritingMode, canon_f64,
};
use layer_core::authored::text_edits::is_combining_mark;
use layer_core::authored::vector::{Fill, PaintEntry, Stroke, Style};
use layer_core::authored::{Affine64, ImportTextSetting};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, atomic::AtomicBool};

#[derive(Clone, Debug)]
pub enum TextWalkError {
    UnsupportedElement(&'static str),
    UnsupportedPaint,
}

#[derive(Clone, Debug)]
pub struct WrappedFallbackRun {
    pub byte_start: usize,
    pub byte_end: usize,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub anchor: Option<PenAnchor>,
}

#[derive(Clone, Debug)]
pub struct WalkOptions {
    pub frame_kind: FrameKind,
    pub writing: WritingMode,
    pub ignore_child_positions: bool,
    pub is_flow_root: bool,
    pub path_length_ratio: f64,
    pub text_to_frame: Affine64,
    pub child_range: Option<std::ops::Range<usize>>,
    pub apply_root_pos: bool,
    pub ignore_paint: bool,
    pub inherited_rotate: Vec<f64>,
    pub inherited_origin: (Option<f64>, Option<f64>),
}

impl WalkOptions {
    pub fn new(frame_kind: FrameKind, writing: WritingMode) -> Self {
        Self {
            frame_kind,
            writing,
            ignore_child_positions: false,
            is_flow_root: false,
            path_length_ratio: 1.0,
            text_to_frame: Affine64::default(),
            child_range: None,
            apply_root_pos: true,
            ignore_paint: false,
            inherited_rotate: Vec::new(),
            inherited_origin: (None, None),
        }
    }
}

#[derive(Clone, Debug)]
pub struct WalkedText {
    pub story: Story,
    pub folded_origin: Option<[f64; 2]>,
    pub first_fallback_baseline: Option<f64>,
    pub wrapped_fallback_runs: Vec<WrappedFallbackRun>,
    pub not_kept: Vec<ImportTextSetting>,
    pub raw_line_anchors: Vec<RawCharPos>,
    pub char_paint_attrs: Vec<String>,
    pub baseline_edges: Vec<BaselineEdge>,
    pub path_chunks: Vec<PathChunk>,
    pub addressable_count: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct PathChunk {
    pub start: usize,
    pub along: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct RawCharPos {
    pub byte_start: usize,
    pub byte_len: usize,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub font_size: f64,
    pub anchor: Option<PenAnchor>,
}

#[derive(Clone, Copy)]
struct Whitespace {
    collapses: bool,
    breaks_lines: bool,
}

impl Whitespace {
    fn of(style: &ComputedStyle, wraps: bool) -> Self {
        let declared = style
            .get("white-space-collapse")
            .or_else(|| style.get("white-space"))
            .map(|raw| raw.trim().to_ascii_lowercase());
        let (collapses, breaks_lines) = match declared.as_deref() {
            Some("pre" | "pre-wrap" | "preserve" | "preserve-spaces" | "break-spaces") => (false, wraps),
            Some("pre-line" | "preserve-breaks") => (true, wraps),
            Some("normal" | "nowrap" | "collapse") => (true, false),
            _ => (!style.xml_space_preserve, false),
        };
        Self { collapses, breaks_lines }
    }
}

fn parse_length_list(raw: Option<&str>, units: UnitContext, axis: LengthAxis) -> Vec<f64> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    raw.split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .filter_map(|tok| units.resolve_length(tok, axis))
        .filter(|v| v.is_finite())
        .collect()
}

pub(crate) fn parse_number_list(raw: Option<&str>) -> Vec<f64> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    raw.split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .filter_map(|tok| tok.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .collect()
}

fn parse_pen_anchor(style: &ComputedStyle) -> Option<PenAnchor> {
    match style
        .get("text-anchor")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("start") => Some(PenAnchor::Start),
        Some("middle") => Some(PenAnchor::Center),
        Some("end") => Some(PenAnchor::End),
        _ => None,
    }
}

fn is_addressable_char(ch: char) -> bool {
    !matches!(
        ch,
        '\n' | '\u{00AD}'
            | '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
    )
}

fn is_cluster_continuation(ch: char, prev: Option<char>) -> bool {
    is_combining_mark(ch)
        || ch == '\u{200D}'
        || prev == Some('\u{200D}')
        || ('\u{FE00}'..='\u{FE0F}').contains(&ch)
        || ('\u{E0100}'..='\u{E01EF}').contains(&ch)
        || ('\u{1F3FB}'..='\u{1F3FF}').contains(&ch)
}

#[derive(Clone)]
struct PosScope {
    x: Vec<f64>,
    y: Vec<f64>,
    dx: Vec<f64>,
    dy: Vec<f64>,
    rotate: Vec<f64>,
}

#[derive(Clone)]
struct RawChar {
    ch: char,
    trimmable_space: bool,
    style_idx: usize,
    para_idx: usize,
    font_size: f64,
    anchor: Option<PenAnchor>,
    hidden: bool,
    combine_upright: bool,
    x: Option<f64>,
    y: Option<f64>,
    dx: Option<f64>,
    dy: Option<f64>,
    rotate_deg: Option<(f64, bool)>,
    is_line_role: bool,
    opacity_chain: Vec<usize>,
    fit_chain: Vec<usize>,
}

#[derive(Clone)]
struct OpacityScope {
    opacity: f64,
}

#[derive(Clone)]
struct FitScope {
    length: f64,
    adjust: Option<FitAdjust>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CapyBoldMark {
    Plain,
    Wide,
}

#[derive(Clone)]
struct StyleDraft {
    families: Vec<String>,
    weight: f64,
    width: f64,
    slant: FontSlant,
    weight_explicit: bool,
    width_explicit: bool,
    slant_explicit: bool,
    size: f64,
    paint: Style,
    language: Option<Arc<str>>,
    tracking: Option<Length>,
    kerning: Option<layer_core::authored::text::Kerning>,
    leading: Option<Length>,
    baseline_shift_px: f64,
    baseline_edge: BaselineEdge,
    case: Option<layer_core::authored::text::TextCase>,
    position: Option<TextPosition>,
    decoration: Option<u8>,
    orientation: Option<layer_core::authored::text::GlyphOrientation>,
    features: Option<Box<[(layer_core::authored::text::Tag4, u32)]>>,
    axes: Option<Box<[(layer_core::authored::text::Tag4, f32)]>>,
    optical_size: Option<layer_core::authored::text::OpticalSize>,
    emphasis: Option<layer_core::authored::text::Emphasis>,
    underline_side: Option<layer_core::authored::text::UnderlineSide>,
    synth_disabled: bool,
    capy_bold: Option<CapyBoldMark>,
    raw_paint_attrs: String,
}

struct RawFallbackRun {
    char_start: usize,
    char_end: usize,
    x: Option<f64>,
    y: Option<f64>,
    anchor: Option<PenAnchor>,
}

struct WalkCtx<'a, 'input, 'r> {
    sheet: &'r Stylesheet<'input>,
    id_index: &'r HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    limits: &'r SvgImportLimits,
    cancelled: &'r AtomicBool,
    paint_ctx: &'r PaintContext,
    text_to_frame: Affine64,
    frame_kind: FrameKind,
    writing: WritingMode,
    ignore_child_positions: bool,
    is_flow_root: bool,
    path_length_ratio: f64,
    root_child_range: Option<std::ops::Range<usize>>,
    apply_root_pos: bool,
    ignore_paint: bool,
    inherited_rotate: Vec<f64>,
    chars: Vec<RawChar>,
    style_drafts: Vec<StyleDraft>,
    paragraphs: Vec<ParagraphStyle>,
    pending_scopes: Vec<(PosScope, usize, usize)>,
    opacity_scopes: Vec<OpacityScope>,
    active_opacities: Vec<usize>,
    fit_scopes: Vec<FitScope>,
    active_fits: Vec<usize>,
    not_kept: Vec<ImportTextSetting>,
    last_collapsible_space: bool,
    current_para_idx: usize,
    active_capy_bold: Option<CapyBoldMark>,
    first_tspan_anchor: Option<PenAnchor>,
    saw_first_tspan_pos: bool,
    first_fallback_baseline: Option<f64>,
    raw_fallback_runs: Vec<RawFallbackRun>,
}

impl<'a, 'input> WalkCtx<'a, 'input, '_> {
    fn intern_paragraph(&mut self, para: ParagraphStyle) -> usize {
        if let Some(pos) = self.paragraphs.iter().position(|p| *p == para) {
            return pos;
        }
        let idx = self.paragraphs.len();
        self.paragraphs.push(para);
        idx
    }

    fn push_not_kept(&mut self, setting: ImportTextSetting) {
        if !self.not_kept.contains(&setting) {
            self.not_kept.push(setting);
        }
    }

    fn restyled(&mut self, style_idx: usize, change: impl FnOnce(&mut StyleDraft)) -> usize {
        let mut draft = self.style_drafts[style_idx].clone();
        change(&mut draft);
        self.style_drafts.push(draft);
        self.style_drafts.len() - 1
    }

    fn settle_positions_on_path(&mut self) -> Vec<PathChunk> {
        let vertical = self.writing != WritingMode::HorizontalTb;
        let mut chunks = Vec::new();
        let mut lifted: HashMap<(usize, u64), usize> = HashMap::new();
        let mut lift = 0.0;
        for at in 0..self.chars.len() {
            let letter = &mut self.chars[at];
            let [x, y] = [letter.x.take(), letter.y.take()];
            let [dx, dy] = [letter.dx.take().unwrap_or(0.0), letter.dy.take().unwrap_or(0.0)];
            let (start, step, rise) = if vertical { (y, dy, dx) } else { (x, dx, -dy) };
            lift += rise;
            if at == 0 || start.is_some() {
                chunks.push(PathChunk { start: at, along: start.unwrap_or(0.0) + step });
            } else if step.abs() > 1e-4 {
                self.chars[at - 1].style_idx = self.restyled(self.chars[at - 1].style_idx, |before| {
                    before.tracking = widened(before.tracking, before.size, step);
                });
            }
            if lift.abs() > 1e-4 {
                let plain = self.chars[at].style_idx;
                let key = (plain, f64::to_bits(lift));
                let raised = match lifted.get(&key) {
                    Some(&raised) => raised,
                    None => self.restyled(plain, |style| style.baseline_shift_px += lift),
                };
                lifted.insert(key, raised);
                self.chars[at].style_idx = raised;
            }
        }
        chunks
    }

    #[expect(clippy::too_many_arguments, reason = "Style draft resolution forwards style, units, weight, baseline, position, decoration, root flag and local opacity")]
    fn resolve_style_draft(
        &mut self,
        style: &ComputedStyle,
        units: UnitContext,
        parent_weight: f64,
        baseline_shift_px: f64,
        position: Option<TextPosition>,
        inherited_deco: u8,
        is_root: bool,
        tspan_opacity: f64,
    ) -> Result<(usize, f64, u8), TextWalkError> {
        let mut paint_entries = Vec::new();
        let raw_paint_attrs = if self.ignore_paint {
            build_raw_paint_attrs(style, units, is_root, tspan_opacity)
        } else {
            let stroke_dashed = style
                .get("stroke-dasharray")
                .map(str::trim)
                .is_some_and(|v| !v.is_empty() && !v.eq_ignore_ascii_case("none"));
            let fill_op = style
                .get("fill-opacity")
                .and_then(parse_opacity_value)
                .unwrap_or(1.0);
            let stroke_op = style
                .get("stroke-opacity")
                .and_then(parse_opacity_value)
                .unwrap_or(1.0);
            let fill_res = resolve_text_paint(
                style.get("fill"),
                true,
                fill_op,
                style.color,
                self.id_index,
                self.sheet,
                units,
                self.text_to_frame,
                self.paint_ctx,
                self.limits,
            );
            let stroke_res = resolve_text_paint(
                style.get("stroke"),
                false,
                stroke_op,
                style.color,
                self.id_index,
                self.sheet,
                units,
                self.text_to_frame,
                self.paint_ctx,
                self.limits,
            );
            if matches!(
                fill_res,
                ResolvedPaint::NeedsRaster(RasterPaintReason::Pattern | RasterPaintReason::MeshGradient)
            ) || matches!(
                stroke_res,
                ResolvedPaint::NeedsRaster(RasterPaintReason::Pattern | RasterPaintReason::MeshGradient)
            ) {
                return Err(TextWalkError::UnsupportedPaint);
            }
            let fill_paint = match fill_res {
                ResolvedPaint::Paint(p) => Some(p),
                _ => None,
            };
            let stroke_params = parse_stroke_params(style, units);
            let stroke_paint = match stroke_res {
                ResolvedPaint::Paint(p) if stroke_params.width > 0.0 => Some(p),
                _ => None,
            };
            if stroke_dashed && stroke_paint.is_some() {
                return Err(TextWalkError::UnsupportedPaint);
            }
            for slot in parse_paint_order(style) {
                match slot {
                    PaintSlot::Fill => {
                        if let Some(ref fp) = fill_paint {
                            paint_entries.push(PaintEntry::Fill(Fill {
                                paint: fp.clone(),
                                unknown: None,
                            }));
                        }
                    }
                    PaintSlot::Stroke => {
                        if let Some(ref sp) = stroke_paint {
                            paint_entries.push(PaintEntry::Stroke(Stroke {
                                paint: sp.clone(),
                                width: stroke_params.width,
                                cap: stroke_params.cap,
                                join: stroke_params.join,
                                miter_limit: stroke_params.miter_limit,
                                profile: None,
                                unknown: None,
                            }));
                        }
                    }
                    PaintSlot::Markers => {}
                }
            }
            String::new()
        };

        if style
            .get("word-spacing")
            .and_then(|v| units.resolve_length(v, LengthAxis::X))
            .is_some_and(|px| px.abs() > 0.05)
        {
            self.push_not_kept(ImportTextSetting::Spacing);
        }

        let families = style
            .get("font-family")
            .map(parse_font_families)
            .unwrap_or_default();
        let weight_explicit = style.get("font-weight").is_some();
        let weight = style
            .get("font-weight")
            .and_then(|v| parse_font_weight(v, parent_weight))
            .unwrap_or(parent_weight);
        let width_raw = style.get("font-width").or_else(|| style.get("font-stretch"));
        let width_explicit = width_raw.is_some();
        let width = width_raw.and_then(parse_font_width).unwrap_or(1.0);
        let slant_explicit = style.get("font-style").is_some();
        let slant = style
            .get("font-style")
            .and_then(parse_font_slant)
            .unwrap_or(FontSlant::Upright);

        let deco_bits = match parse_text_decoration_bits(style) {
            Some(0) => inherited_deco,
            Some(b) => inherited_deco | b,
            None => inherited_deco,
        };
        let (fixed_leading, _) = parse_line_height(style, units);
        let language = style.xml_lang.as_deref().and_then(sanitize_language_tag);
        let synth_disabled = style
            .get("font-synthesis")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("none"));

        let draft = StyleDraft {
            families,
            weight,
            width,
            slant,
            weight_explicit,
            width_explicit,
            slant_explicit,
            size: style.font_size.max(0.01),
            paint: Style::new(paint_entries),
            language,
            tracking: parse_letter_spacing(style, units),
            kerning: parse_kerning(style),
            leading: fixed_leading,
            baseline_shift_px,
            baseline_edge: BaselineEdge::of(style),
            case: parse_text_case(style),
            position,
            decoration: (deco_bits != 0).then_some(deco_bits),
            orientation: parse_text_orientation(style),
            features: parse_font_features(style),
            axes: parse_font_variations(style),
            optical_size: parse_optical_size(style),
            emphasis: parse_emphasis(style),
            underline_side: parse_underline_side(style),
            synth_disabled,
            capy_bold: self.active_capy_bold,
            raw_paint_attrs,
        };
        let idx = self.style_drafts.len();
        self.style_drafts.push(draft);
        Ok((idx, weight, deco_bits))
    }

    #[expect(clippy::too_many_arguments, reason = "Text slice emission forwards whitespace mode, style, paragraph, metrics, visibility and line-role flags")]
    fn emit_text_slice(
        &mut self,
        raw: &str,
        whitespace: Whitespace,
        style_idx: usize,
        para_idx: usize,
        font_size: f64,
        anchor: Option<PenAnchor>,
        hidden: bool,
        combine_upright: bool,
        mark_first_line_role: &mut bool,
    ) {
        let mut rest = raw.chars().peekable();
        while let Some(ch) = rest.next() {
            if ch == '\r' && rest.peek() == Some(&'\n') {
                continue;
            }
            let is_break = matches!(ch, '\r' | '\n');
            let is_space = is_break || matches!(ch, '\t' | ' ');
            let starts_line = is_break && whitespace.breaks_lines;
            let collapsible = is_space && whitespace.collapses && !starts_line;
            if collapsible && self.last_collapsible_space {
                continue;
            }
            if starts_line && whitespace.collapses && self.chars.last().is_some_and(|c| c.trimmable_space) {
                self.chars.pop();
            }
            self.last_collapsible_space = is_space && whitespace.collapses;
            let kept = match (starts_line, is_space && (whitespace.collapses || !whitespace.breaks_lines)) {
                (true, _) => '\n',
                (false, true) => ' ',
                (false, false) => ch,
            };
            self.push_resolved_char(
                kept,
                collapsible,
                style_idx,
                para_idx,
                font_size,
                anchor,
                hidden,
                combine_upright,
                mark_first_line_role,
            );
        }
    }

    #[expect(clippy::too_many_arguments, reason = "Resolved character push attaches character, style, paragraph, geometry, visibility and line-role flags")]
    fn push_resolved_char(
        &mut self,
        ch: char,
        trimmable_space: bool,
        style_idx: usize,
        para_idx: usize,
        font_size: f64,
        anchor: Option<PenAnchor>,
        hidden: bool,
        combine_upright: bool,
        mark_first_line_role: &mut bool,
    ) {
        let is_line_role = *mark_first_line_role;
        *mark_first_line_role = false;
        self.chars.push(RawChar {
            ch,
            trimmable_space,
            style_idx,
            para_idx,
            font_size,
            anchor,
            hidden,
            combine_upright,
            x: None,
            y: None,
            dx: None,
            dy: None,
            rotate_deg: None,
            is_line_role,
            opacity_chain: self.active_opacities.clone(),
            fit_chain: self.active_fits.clone(),
        });
    }

    #[expect(clippy::too_many_arguments, reason = "Recursive DOM text walk forwards XML node, computed style, units, inherited font weight, baseline shift, position, decoration, depth and root flag")]
    fn walk_element(
        &mut self,
        xml: roxmltree::Node<'a, 'input>,
        style: &ComputedStyle,
        units: UnitContext,
        parent_weight: f64,
        accum_bshift_px: f64,
        accum_pos: Option<TextPosition>,
        inherited_deco: u8,
        depth: usize,
        is_root: bool,
    ) -> Result<Result<(), TextWalkError>, SvgImportError> {
        check_cancelled(self.cancelled)?;
        if depth > self.limits.max_depth {
            return Err(SvgImportError::DepthLimitExceeded);
        }
        if style.display_none {
            return Ok(Ok(()));
        }

        let tag = xml.tag_name().name();
        if !self.ignore_paint && matches!(tag, "tref" | "altGlyph" | "glyphRef") {
            return Ok(Err(TextWalkError::UnsupportedElement(
                "Unsupported SVG 1.1 text element",
            )));
        }
        if !self.ignore_paint
            && !is_root
            && (has_ref(style.get("filter"), self.id_index, "filter")
                || has_ref(style.get("mask"), self.id_index, "mask")
                || has_ref(style.get("clip-path"), self.id_index, "clipPath"))
        {
            return Ok(Err(TextWalkError::UnsupportedElement(
                "Effect on SVG text span",
            )));
        }

        let elem_units = units.with_font_size(style.font_size);
        let (step_pos, step_shift) = if is_root {
            (None, 0.0)
        } else {
            parse_baseline_shift_step(style, units.font_size, elem_units)
        };
        let next_pos = step_pos.or(accum_pos);
        let next_bshift = accum_bshift_px + step_shift;
        let tspan_opacity = if self.ignore_paint {
            let mut op = if is_root { 1.0 } else { style.opacity.clamp(0.0, 1.0) };
            for &oid in &self.active_opacities {
                op *= self.opacity_scopes[oid].opacity;
            }
            op
        } else {
            1.0
        };

        let prev_capy_bold = self.active_capy_bold;
        if let Some(mark) = xml.attribute("data-capy-bold").map(str::trim) {
            self.active_capy_bold = match mark {
                "wide" => Some(CapyBoldMark::Wide),
                "1" => Some(CapyBoldMark::Plain),
                _ => None,
            };
        } else if xml.has_attribute("font-weight") {
            self.active_capy_bold = None;
        }

        let (style_idx, cur_weight, cur_deco) = match self.resolve_style_draft(
            style,
            elem_units,
            parent_weight,
            next_bshift,
            next_pos,
            inherited_deco,
            is_root,
            tspan_opacity,
        ) {
            Ok(v) => v,
            Err(e) => {
                self.active_capy_bold = prev_capy_bold;
                return Ok(Err(e));
            }
        };

        let is_wrapped = self.ignore_child_positions;
        let para_idx = if is_root || (self.is_flow_root && tag == "flowPara") {
            let para = parse_paragraph_style(style, elem_units, is_wrapped);
            self.intern_paragraph(para)
        } else {
            self.current_para_idx
        };
        let prev_para_idx = self.current_para_idx;
        self.current_para_idx = para_idx;

        if !is_root && !self.saw_first_tspan_pos && tag == "tspan" {
            if let Some(a) = parse_pen_anchor(style) {
                self.first_tspan_anchor = Some(a);
            }
            if xml.has_attribute("x") || xml.has_attribute("y") {
                self.saw_first_tspan_pos = true;
            }
        }

        let pushed_opacity = if !is_root && style.opacity < 0.9999 {
            let oid = self.opacity_scopes.len();
            self.opacity_scopes.push(OpacityScope {
                opacity: style.opacity.clamp(0.0, 1.0),
            });
            self.active_opacities.push(oid);
            true
        } else {
            false
        };

        let pushed_fit = if let Some(tl_raw) = xml.attribute("textLength")
            && let Some(len) = elem_units.resolve_length(
                tl_raw,
                if self.writing == WritingMode::HorizontalTb {
                    LengthAxis::X
                } else {
                    LengthAxis::Y
                },
            )
            && len.is_finite()
            && len > 0.0
        {
            let adjust = match xml
                .attribute("lengthAdjust")
                .map(|s| s.trim().to_ascii_lowercase())
                .as_deref()
            {
                Some("spacingandglyphs") => Some(FitAdjust::Stretch),
                Some("spacing") => Some(FitAdjust::Spacing),
                _ => None,
            };
            let fid = self.fit_scopes.len();
            self.fit_scopes.push(FitScope { length: len, adjust });
            self.active_fits.push(fid);
            true
        } else {
            false
        };

        if self.ignore_child_positions
            && !is_root
            && self.first_fallback_baseline.is_none()
            && self.chars.iter().all(|c| c.trimmable_space)
            && (xml.has_attribute("x") || xml.has_attribute("y"))
            && xml
                .descendants()
                .any(|d| d.is_text() && d.text().is_some_and(|t| !t.trim().is_empty()))
        {
            let fx = parse_length_list(xml.attribute("x"), elem_units, LengthAxis::X)
                .first()
                .copied();
            let fy = parse_length_list(xml.attribute("y"), elem_units, LengthAxis::Y)
                .first()
                .copied();
            let baseline = if self.writing == WritingMode::HorizontalTb {
                fy.map(|y| self.text_to_frame.map([fx.unwrap_or(0.0), y])[1])
            } else {
                fx.map(|x| self.text_to_frame.map([x, fy.unwrap_or(0.0)])[0])
            };
            if let Some(b) = baseline && b.is_finite() {
                self.first_fallback_baseline = Some(b);
            }
        }

        let scope = if self.ignore_child_positions || (is_root && !self.apply_root_pos) {
            PosScope {
                x: Vec::new(),
                y: Vec::new(),
                dx: Vec::new(),
                dy: Vec::new(),
                rotate: Vec::new(),
            }
        } else {
            let mut xs = parse_length_list(xml.attribute("x"), elem_units, LengthAxis::X);
            let mut ys = parse_length_list(xml.attribute("y"), elem_units, LengthAxis::Y);
            let mut dxs = parse_length_list(xml.attribute("dx"), elem_units, LengthAxis::X);
            let mut dys = parse_length_list(xml.attribute("dy"), elem_units, LengthAxis::Y);
            if self.frame_kind == FrameKind::Path && (self.path_length_ratio - 1.0).abs() > 1e-9 {
                for v in &mut xs {
                    *v *= self.path_length_ratio;
                }
                for v in &mut dxs {
                    *v *= self.path_length_ratio;
                }
                if self.writing != WritingMode::HorizontalTb {
                    for v in &mut ys {
                        *v *= self.path_length_ratio;
                    }
                    for v in &mut dys {
                        *v *= self.path_length_ratio;
                    }
                }
            }
            PosScope {
                x: xs,
                y: ys,
                dx: dxs,
                dy: dys,
                rotate: parse_number_list(xml.attribute("rotate")),
            }
        };
        let char_start_idx = self.chars.len();
        let fallback_runs_before = self.raw_fallback_runs.len();
        let whitespace = Whitespace::of(style, self.ignore_child_positions);
        let anchor = parse_pen_anchor(style);
        let hidden = style.visibility != Visibility::Visible;
        let combine_upright = parse_text_combine_upright(style);
        let mut mark_line_role = !is_root
            && xml
                .attribute((SODIPODI_NS, "role"))
                .is_some_and(|v| v.eq_ignore_ascii_case("line"));

        let bidi_wrap: Option<(&[char], &[char])> = style
            .get("unicode-bidi")
            .and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
                "bidi-override" => {
                    let rtl = style
                        .get("direction")
                        .is_some_and(|d| d.trim().eq_ignore_ascii_case("rtl"));
                    Some(if rtl {
                        (&['\u{202E}'][..], &['\u{202C}'][..])
                    } else {
                        (&['\u{202D}'][..], &['\u{202C}'][..])
                    })
                }
                "isolate-override" => {
                    let rtl = style
                        .get("direction")
                        .is_some_and(|d| d.trim().eq_ignore_ascii_case("rtl"));
                    Some(if rtl {
                        (&['\u{2068}', '\u{202E}'][..], &['\u{202C}', '\u{2069}'][..])
                    } else {
                        (&['\u{2068}', '\u{202D}'][..], &['\u{202C}', '\u{2069}'][..])
                    })
                }
                _ => None,
            });
        if let Some((open_marks, _)) = bidi_wrap {
            for &m in open_marks {
                let mut dummy = false;
                self.push_resolved_char(
                    m,
                    false,
                    style_idx,
                    para_idx,
                    style.font_size.max(0.01),
                    anchor,
                    hidden,
                    false,
                    &mut dummy,
                );
            }
        }
        let bidi_open_end = self.chars.len();

        let mut prev_flow_para_seen = false;

        for (child_idx, child) in xml.children().enumerate() {
            if is_root
                && let Some(ref range) = self.root_child_range
                && !range.contains(&child_idx)
            {
                continue;
            }
            check_cancelled(self.cancelled)?;
            if child.is_text() {
                if let Some(txt) = child.text() {
                    if self.is_flow_root && tag == "flowRoot" && txt.trim().is_empty() {
                        continue;
                    }
                    self.emit_text_slice(
                        txt,
                        whitespace,
                        style_idx,
                        para_idx,
                        style.font_size.max(0.01),
                        anchor,
                        hidden,
                        combine_upright,
                        &mut mark_line_role,
                    );
                }
                continue;
            }
            if !child.is_element() {
                continue;
            }
            let ctag = child.tag_name().name();
            if matches!(
                ctag,
                "title"
                    | "desc"
                    | "metadata"
                    | "defs"
                    | "style"
                    | "script"
                    | "animate"
                    | "animateTransform"
                    | "animateMotion"
                    | "set"
                    | "flowRegion"
            ) {
                continue;
            }
            if ctag == "textPath" {
                continue;
            }
            if ctag == "switch" {
                if let Some(chosen) = select_switch_child(child, self.limits.language.as_deref()) {
                    let cstyle = ComputedStyle::resolve(chosen, Some(style), self.sheet, elem_units, self.limits);
                    if let Err(e) = self.walk_element(
                        chosen,
                        &cstyle,
                        elem_units,
                        cur_weight,
                        next_bshift,
                        next_pos,
                        cur_deco,
                        depth + 1,
                        false,
                    )? {
                        return Ok(Err(e));
                    }
                }
                continue;
            }

            if self.is_flow_root && ctag == "flowPara" {
                if prev_flow_para_seen {
                    let mut dummy = false;
                    self.push_resolved_char(
                        '\n',
                        false,
                        style_idx,
                        para_idx,
                        style.font_size.max(0.01),
                        anchor,
                        hidden,
                        false,
                        &mut dummy,
                    );
                }
                prev_flow_para_seen = true;
            }

            let cstyle = ComputedStyle::resolve(child, Some(style), self.sheet, elem_units, self.limits);
            if let Err(e) = self.walk_element(
                child,
                &cstyle,
                elem_units,
                cur_weight,
                next_bshift,
                next_pos,
                cur_deco,
                depth + 1,
                false,
            )? {
                return Ok(Err(e));
            }
        }

        if let Some((_, close_marks)) = bidi_wrap {
            if self.chars.len() == bidi_open_end {
                self.chars.truncate(char_start_idx);
            } else {
                for &m in close_marks {
                    let mut dummy = false;
                    self.push_resolved_char(
                        m,
                        false,
                        style_idx,
                        para_idx,
                        style.font_size.max(0.01),
                        anchor,
                        hidden,
                        false,
                        &mut dummy,
                    );
                }
            }
        }

        let char_end_idx = self.chars.len();
        if self.ignore_child_positions
            && !is_root
            && char_end_idx > char_start_idx
            && self.raw_fallback_runs.len() == fallback_runs_before
            && (xml.has_attribute("x") || xml.has_attribute("y"))
        {
            let fx = parse_length_list(xml.attribute("x"), elem_units, LengthAxis::X)
                .first()
                .copied();
            let fy = parse_length_list(xml.attribute("y"), elem_units, LengthAxis::Y)
                .first()
                .copied();
            if fx.is_some() || fy.is_some() {
                let mapped = self.text_to_frame.map([fx.unwrap_or(0.0), fy.unwrap_or(0.0)]);
                let frame_x = fx.map(|_| mapped[0]).filter(|v| v.is_finite());
                let frame_y = fy.map(|_| mapped[1]).filter(|v| v.is_finite());
                if frame_x.is_some() || frame_y.is_some() {
                    self.raw_fallback_runs.push(RawFallbackRun {
                        char_start: char_start_idx,
                        char_end: char_end_idx,
                        x: frame_x,
                        y: frame_y,
                        anchor,
                    });
                }
            }
        }
        if !scope.x.is_empty()
            || !scope.y.is_empty()
            || !scope.dx.is_empty()
            || !scope.dy.is_empty()
            || !scope.rotate.is_empty()
        {
            self.pending_scopes
                .push((scope, char_start_idx, char_end_idx));
        }
        if is_root && !self.inherited_rotate.is_empty() {
            let rot = std::mem::take(&mut self.inherited_rotate);
            self.pending_scopes.push((
                PosScope {
                    x: Vec::new(),
                    y: Vec::new(),
                    dx: Vec::new(),
                    dy: Vec::new(),
                    rotate: rot,
                },
                char_start_idx,
                char_end_idx,
            ));
        }

        if pushed_fit {
            self.active_fits.pop();
        }
        if pushed_opacity {
            self.active_opacities.pop();
        }
        self.current_para_idx = prev_para_idx;
        self.active_capy_bold = prev_capy_bold;
        Ok(Ok(()))
    }

    fn apply_all_scopes(&mut self, lead_trimmed: usize) {
        let len = self.chars.len();
        let scopes = std::mem::take(&mut self.pending_scopes);
        for (scope, raw_start, raw_end) in scopes {
            let eff_start = raw_start.saturating_sub(lead_trimmed).min(len);
            let eff_end = raw_end.saturating_sub(lead_trimmed).min(len);
            let mut local_cursor = 0usize;
            for c in &mut self.chars[eff_start..eff_end] {
                if !is_addressable_char(c.ch) {
                    continue;
                }
                if c.x.is_none()
                    && let Some(&v) = scope.x.get(local_cursor)
                {
                    c.x = Some(v);
                }
                if c.y.is_none()
                    && let Some(&v) = scope.y.get(local_cursor)
                {
                    c.y = Some(v);
                }
                if c.dx.is_none()
                    && let Some(&v) = scope.dx.get(local_cursor)
                {
                    c.dx = Some(v);
                }
                if c.dy.is_none()
                    && let Some(&v) = scope.dy.get(local_cursor)
                {
                    c.dy = Some(v);
                }
                if c.rotate_deg.is_none() && !scope.rotate.is_empty() {
                    let idx = local_cursor.min(scope.rotate.len() - 1);
                    let is_repeat_tail = local_cursor + 1 >= scope.rotate.len();
                    c.rotate_deg = Some((scope.rotate[idx], is_repeat_tail));
                }
                local_cursor += 1;
            }
        }
    }
}

fn has_ref<'a, 'input>(
    prop: Option<&str>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    expected_tag: &str,
) -> bool {
    let Some(raw) = prop else { return false };
    let Some(url) = extract_url_token(raw) else {
        return false;
    };
    let Some(id) = url.strip_prefix('#') else {
        return false;
    };
    id_index
        .get(id)
        .is_some_and(|n| n.tag_name().name() == expected_tag)
}

#[expect(clippy::too_many_arguments, reason = "SVG text DOM walk forwards root XML node, style, units, stylesheet, ID index, fonts, walk options, paint context, limits and cancellation")]
pub fn walk_svg_text<'a, 'input>(
    root_xml: roxmltree::Node<'a, 'input>,
    root_style: &ComputedStyle,
    root_units: UnitContext,
    sheet: &Stylesheet<'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    embedded_fonts: &EmbeddedFonts,
    opts: WalkOptions,
    paint_ctx: &PaintContext,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Result<Option<WalkedText>, TextWalkError>, SvgImportError> {
    let frame_kind = opts.frame_kind;
    let writing = opts.writing;
    let ignore_child_positions = opts.ignore_child_positions;
    let ignore_paint = opts.ignore_paint;
    let inherited_origin = opts.inherited_origin;
    let mut ctx = WalkCtx {
        sheet,
        id_index,
        limits,
        cancelled,
        paint_ctx,
        text_to_frame: opts.text_to_frame,
        frame_kind,
        writing,
        ignore_child_positions,
        is_flow_root: opts.is_flow_root,
        path_length_ratio: opts.path_length_ratio,
        root_child_range: opts.child_range,
        apply_root_pos: opts.apply_root_pos,
        ignore_paint,
        inherited_rotate: opts.inherited_rotate,
        chars: Vec::new(),
        style_drafts: Vec::new(),
        paragraphs: Vec::new(),
        pending_scopes: Vec::new(),
        opacity_scopes: Vec::new(),
        active_opacities: Vec::new(),
        fit_scopes: Vec::new(),
        active_fits: Vec::new(),
        not_kept: Vec::new(),
        last_collapsible_space: false,
        current_para_idx: 0,
        active_capy_bold: None,
        first_tspan_anchor: None,
        saw_first_tspan_pos: false,
        first_fallback_baseline: None,
        raw_fallback_runs: Vec::new(),
    };

    if let Err(e) = ctx.walk_element(
        root_xml,
        root_style,
        root_units,
        400.0,
        0.0,
        None,
        0,
        0,
        true,
    )? {
        return Ok(Err(e));
    }

    let mut lead_trimmed = 0usize;
    while ctx.chars.first().is_some_and(|c| c.trimmable_space) {
        ctx.chars.remove(0);
        lead_trimmed += 1;
    }
    while ctx.chars.last().is_some_and(|c| c.trimmable_space) {
        ctx.chars.pop();
    }
    if ctx.chars.is_empty() {
        return Ok(Ok(None));
    }
    ctx.apply_all_scopes(lead_trimmed);
    let addressable_count = ctx.chars.iter().filter(|c| is_addressable_char(c.ch)).count();

    if let Some(first_addr) = ctx.chars.iter().position(|c| is_addressable_char(c.ch)) {
        if ctx.chars[first_addr].x.is_none()
            && let Some(ix) = inherited_origin.0
        {
            ctx.chars[first_addr].x = Some(ix + ctx.chars[first_addr].dx.unwrap_or(0.0));
            ctx.chars[first_addr].dx = None;
        }
        if ctx.chars[first_addr].y.is_none()
            && let Some(iy) = inherited_origin.1
        {
            ctx.chars[first_addr].y = Some(iy + ctx.chars[first_addr].dy.unwrap_or(0.0));
            ctx.chars[first_addr].dy = None;
        }
    }

    let mut carry_dx = 0.0f64;
    let mut carry_dy = 0.0f64;
    let mut prev_ch: Option<char> = None;
    for c in &mut ctx.chars {
        if !is_addressable_char(c.ch) {
            prev_ch = None;
            continue;
        }
        if is_cluster_continuation(c.ch, prev_ch) {
            c.x = None;
            c.y = None;
            c.rotate_deg = None;
            carry_dx += c.dx.unwrap_or(0.0);
            carry_dy += c.dy.unwrap_or(0.0);
            c.dx = None;
            c.dy = None;
        } else {
            if carry_dx.abs() > 1e-9 {
                c.dx = Some(c.dx.unwrap_or(0.0) + carry_dx);
                carry_dx = 0.0;
            }
            if carry_dy.abs() > 1e-9 {
                c.dy = Some(c.dy.unwrap_or(0.0) + carry_dy);
                carry_dy = 0.0;
            }
        }
        prev_ch = Some(c.ch);
    }

    let mut path_chunks = match frame_kind {
        FrameKind::Path => ctx.settle_positions_on_path(),
        _ => Vec::new(),
    };

    if let Some(p0) = ctx.paragraphs.first_mut()
        && p0.alignment.is_none()
        && let Some(a) = ctx.first_tspan_anchor
    {
        p0.alignment = Some(match a {
            PenAnchor::Start => TextAlign::Start,
            PenAnchor::Center => TextAlign::Center,
            PenAnchor::End => TextAlign::End,
        });
    }

    if frame_kind == FrameKind::Point && !ignore_child_positions {
        normalize_multiline_point_text(&mut ctx);
    }

    let mut folded_origin = None;
    if frame_kind == FrameKind::Point && !ignore_child_positions {
        let first_addr = ctx
            .chars
            .iter()
            .position(|c| is_addressable_char(c.ch))
            .unwrap_or(0);
        let first_x = ctx.chars.get(first_addr).and_then(|c| c.x);
        let first_y = ctx.chars.get(first_addr).and_then(|c| c.y);
        if first_x.is_some() || first_y.is_some() {
            let ox = first_x.unwrap_or(0.0);
            let oy = first_y.unwrap_or(0.0);
            folded_origin = Some([ox, oy]);
            for c in &mut ctx.chars {
                if let Some(ref mut x) = c.x {
                    *x -= ox;
                }
                if let Some(ref mut y) = c.y {
                    *y -= oy;
                }
            }
            if let Some(c0) = ctx.chars.get_mut(first_addr) {
                if c0.x.is_some_and(|v| v.abs() <= 1e-6) {
                    c0.x = None;
                }
                if c0.y.is_some_and(|v| v.abs() <= 1e-6) {
                    c0.y = None;
                }
            }
        }
    }

    let mut text = String::with_capacity(ctx.chars.len() * 2);
    let mut byte_starts = Vec::with_capacity(ctx.chars.len());
    let mut byte_lens = Vec::with_capacity(ctx.chars.len());
    for c in &ctx.chars {
        let s = text.len();
        text.push(c.ch);
        byte_starts.push(s);
        byte_lens.push(text.len() - s);
    }
    for chunk in &mut path_chunks {
        chunk.start = byte_starts[chunk.start];
    }

    let mut fonts: Vec<FontDescriptor> = Vec::new();
    let mut char_styles = StyleTable { shared: !ignore_paint, ..StyleTable::default() };
    let mut draft_to_char_idx: Vec<Option<usize>> = vec![None; ctx.style_drafts.len()];

    let mut used_drafts: Vec<bool> = vec![false; ctx.style_drafts.len()];
    let mut sample_by_draft: Vec<String> = vec![String::new(); ctx.style_drafts.len()];
    for c in &ctx.chars {
        used_drafts[c.style_idx] = true;
        if sample_by_draft[c.style_idx].len() < 128 {
            sample_by_draft[c.style_idx].push(c.ch);
        }
    }

    for (d_idx, draft) in ctx.style_drafts.iter().enumerate() {
        if !used_drafts[d_idx] {
            continue;
        }
        let requested = build_requested_descriptor(
            &draft.families,
            draft.weight,
            draft.width,
            draft.slant,
            draft.weight_explicit,
            draft.width_explicit,
            draft.slant_explicit,
        );
        let sample = if sample_by_draft[d_idx].is_empty() {
            text.as_str()
        } else {
            sample_by_draft[d_idx].as_str()
        };
        let mut resolved = resolve_font_entry(
            &mut fonts,
            requested,
            sample,
            draft.language.as_deref(),
            embedded_fonts,
        );
        if draft.synth_disabled {
            resolved.synthesis = 0;
            if let Some(ref mut si) = resolved.stand_in {
                si.synthesis = 0;
            }
        }
        let has_explicit_wght = draft
            .axes
            .as_deref()
            .is_some_and(|ax| ax.iter().any(|(t, _)| t.0 == *b"wght"));
        if let Some(ref mut si) = resolved.stand_in {
            if let Some(ref explicit_axes) = draft.axes {
                let mut merged = si.axes.to_vec();
                for &(tag, val) in explicit_axes.iter() {
                    if let Some(slot) = merged.iter_mut().find(|(t, _)| *t == tag) {
                        slot.1 = val;
                    } else {
                        merged.push((tag, val));
                    }
                }
                merged.sort_by_key(|(t, _)| t.0);
                si.axes = merged.into();
                if has_explicit_wght && draft.capy_bold.is_none() {
                    si.synthesis &= !SYNTH_BOLD;
                }
            }
            if !draft.synth_disabled && draft.capy_bold.is_some() && draft.weight >= 600.0 {
                si.synthesis |= SYNTH_BOLD;
            }
        }
        let mut cs = CharStyle::new(resolved.face_idx);
        cs.size = Some(canon_f64(draft.size));
        cs.paint = (!ignore_paint).then(|| Arc::new(draft.paint.clone()));
        cs.language = draft.language.clone();
        cs.tracking = draft.tracking;
        cs.kerning = draft.kerning;
        cs.leading = draft.leading;
        if draft.baseline_shift_px.abs() > 1e-4 {
            cs.baseline_shift = Some(Length::px(draft.baseline_shift_px));
        }
        cs.case = draft.case;
        cs.position = draft.position;
        cs.decoration = draft.decoration;
        cs.orientation = draft.orientation;
        cs.features = draft.features.clone();
        if resolved.axes.is_empty() {
            cs.axes = draft.axes.clone();
        } else {
            let mut merged: Vec<(Tag4, f32)> = draft
                .axes
                .as_ref()
                .map(|a| a.to_vec())
                .unwrap_or_default();
            for (tag, val) in resolved.axes {
                if !merged.iter().any(|(t, _)| *t == tag) {
                    merged.push((tag, val));
                }
            }
            merged.sort_by_key(|(t, _)| t.0);
            cs.axes = Some(merged.into());
        }
        cs.optical_size = draft.optical_size;
        cs.emphasis = draft.emphasis.clone();
        cs.underline_side = draft.underline_side;
        if draft.synth_disabled {
            cs.synthesis = Some(0);
        } else {
            let mut synth = resolved.synthesis;
            if has_explicit_wght && draft.capy_bold.is_none() {
                synth &= !SYNTH_BOLD;
            }
            if draft.capy_bold.is_some() && draft.weight >= 600.0 {
                synth |= SYNTH_BOLD;
            }
            if synth != 0 {
                cs.synthesis = Some(synth);
            }
        }
        cs.stand_in = resolved.stand_in;
        let eff_synth = cs
            .stand_in
            .as_ref()
            .map_or(cs.synthesis.unwrap_or(0), |si| si.synthesis);
        if draft.capy_bold == Some(CapyBoldMark::Wide)
            && (eff_synth & SYNTH_BOLD) != 0
            && !sample.chars().any(layer_text::shape::is_joining_char)
            && let Some(tr) = cs.tracking
        {
            cs.tracking = match tr.unit {
                LengthUnit::Px => {
                    let v = tr.value - layer_text::bold::ADVANCE_EM * draft.size;
                    (v.abs() > 1e-3).then(|| Length::px(v))
                }
                LengthUnit::Em | LengthUnit::Fraction => {
                    let v = tr.value - layer_text::bold::ADVANCE_EM;
                    (v.abs() > 1e-5).then(|| Length::em(v))
                }
            };
        }
        draft_to_char_idx[d_idx] = Some(char_styles.add(cs, draft.raw_paint_attrs.clone(), draft.baseline_edge));
    }

    let mut char_idx_per_char: Vec<usize> = ctx
        .chars
        .iter()
        .map(|c| draft_to_char_idx[c.style_idx].unwrap_or(0))
        .collect();

    if ctx.writing == WritingMode::HorizontalTb && ctx.frame_kind != FrameKind::Path {
        for i in 1..ctx.chars.len() {
            let c = &ctx.chars[i];
            let dx = c.dx.unwrap_or(0.0);
            if c.x.is_some()
                || c.y.is_some()
                || c.dy.unwrap_or(0.0).abs() > 1e-4
                || c.anchor.is_some()
                || dx.abs() <= 1e-4
                || c.ch == '\n'
            {
                continue;
            }
            let Some(p_idx) = (0..i).rev().find(|&k| {
                ctx.chars[k].ch == '\n' || is_addressable_char(ctx.chars[k].ch)
            }) else {
                continue;
            };
            if ctx.chars[p_idx].ch == '\n' {
                continue;
            }
            let prev_ci = char_idx_per_char[p_idx];
            let cur_ci = char_idx_per_char[i];
            if !(style_kerning_disabled(&char_styles.chars[prev_ci])
                || style_kerning_disabled(&char_styles.chars[cur_ci]))
            {
                continue;
            }
            let mut updated = char_styles.chars[prev_ci].clone();
            updated.tracking = widened(updated.tracking, updated.size.unwrap_or(16.0), dx);
            let (attrs, edge) = (char_styles.paint_attrs[prev_ci].clone(), char_styles.edges[prev_ci]);
            char_idx_per_char[p_idx] = char_styles.add(updated, attrs, edge);
            ctx.chars[i].dx = None;
        }
    }

    let mut runs: Vec<(u64, u64)> = Vec::new();
    for (ci, &style_id_usize) in char_idx_per_char.iter().enumerate() {
        let style_id = style_id_usize as u64;
        let len = byte_lens[ci] as u64;
        if let Some(last) = runs.last_mut()
            && last.1 == style_id
        {
            last.0 += len;
        } else {
            runs.push((len, style_id));
        }
    }

    let mut para_rows: Vec<(u64, u64)> = Vec::new();
    let mut cur_p = ctx.chars[0].para_idx as u64;
    let mut cur_c = char_idx_per_char[0] as u64;
    for (ci, c) in ctx.chars.iter().enumerate() {
        cur_p = c.para_idx as u64;
        cur_c = char_idx_per_char[ci] as u64;
        if c.ch == '\n' {
            para_rows.push((cur_p, cur_c));
        }
    }
    para_rows.push((cur_p, cur_c));

    let spans = build_story_spans(
        &ctx,
        &text,
        &byte_starts,
        &byte_lens,
        &char_styles.chars,
        &char_idx_per_char,
    );
    let next_mark = (!spans.is_empty()).then_some(spans.len() as u64 + 1);

    let raw_line_anchors: Vec<RawCharPos> = ctx
        .chars
        .iter()
        .enumerate()
        .filter(|(_, c)| c.x.is_some() || c.y.is_some())
        .map(|(i, c)| RawCharPos {
            byte_start: byte_starts[i],
            byte_len: byte_lens[i],
            x: c.x,
            y: c.y,
            font_size: c.font_size,
            anchor: c.anchor,
        })
        .collect();

    let story = Story {
        text: Arc::from(text),
        fonts: fonts.into(),
        chars: char_styles.chars.into(),
        paragraphs: ctx.paragraphs.into(),
        runs: runs.into(),
        para_rows: para_rows.into(),
        spans: spans.into(),
        writing: (writing != WritingMode::HorizontalTb).then_some(writing),
        next_mark,
    };

    let wrapped_fallback_runs: Vec<WrappedFallbackRun> = ctx
        .raw_fallback_runs
        .iter()
        .filter_map(|run| {
            let s = run.char_start.saturating_sub(lead_trimmed);
            let e = run.char_end.saturating_sub(lead_trimmed).min(ctx.chars.len());
            if s >= e {
                return None;
            }
            Some(WrappedFallbackRun {
                byte_start: byte_starts[s],
                byte_end: byte_starts[e - 1] + byte_lens[e - 1],
                x: run.x,
                y: run.y,
                anchor: run.anchor,
            })
        })
        .collect();

    Ok(Ok(Some(WalkedText {
        story,
        folded_origin,
        first_fallback_baseline: ctx.first_fallback_baseline,
        wrapped_fallback_runs,
        not_kept: ctx.not_kept,
        raw_line_anchors,
        char_paint_attrs: char_styles.paint_attrs,
        baseline_edges: char_styles.edges,
        path_chunks,
        addressable_count,
    })))
}

fn build_raw_paint_attrs(
    style: &ComputedStyle,
    units: UnitContext,
    is_root: bool,
    tspan_opacity: f64,
) -> String {
    use crate::raster::push_escaped_attr;
    use std::fmt::Write;
    let mut out = String::new();
    let cur_hex = format!("#{:02x}{:02x}{:02x}", style.color[0], style.color[1], style.color[2]);
    for prop in ["fill", "stroke"] {
        if let Some(v) = style.get(prop).map(str::trim).filter(|s| !s.is_empty()) {
            push_escaped_attr(&mut out, prop, if v.eq_ignore_ascii_case("currentcolor") { &cur_hex } else { v });
        }
    }
    if let Some(raw) = style.get("stroke-width") {
        if let Some(px) = units.resolve_length(raw, LengthAxis::Other).filter(|v| v.is_finite() && *v >= 0.0) {
            let _ = write!(out, " stroke-width=\"{px}\"");
        } else {
            push_escaped_attr(&mut out, "stroke-width", raw.trim());
        }
    }
    for prop in [
        "fill-opacity", "stroke-opacity", "stroke-linecap", "stroke-linejoin",
        "stroke-miterlimit", "stroke-dasharray", "stroke-dashoffset", "paint-order",
    ] {
        if let Some(v) = style.get(prop).map(str::trim).filter(|s| !s.is_empty()) {
            push_escaped_attr(&mut out, prop, v);
        }
    }
    if tspan_opacity < 0.9999 {
        let _ = write!(out, " opacity=\"{:.4}\"", tspan_opacity.clamp(0.0, 1.0));
    }
    if !is_root {
        for prop in ["filter", "mask", "clip-path"] {
            if let Some(v) = style.get(prop).map(str::trim).filter(|s| !s.is_empty()) {
                push_escaped_attr(&mut out, prop, v);
            }
        }
    }
    if style.visibility != Visibility::Visible {
        out.push_str(" visibility=\"hidden\"");
    }
    out
}

#[derive(Default)]
struct StyleTable {
    shared: bool,
    chars: Vec<CharStyle>,
    paint_attrs: Vec<String>,
    edges: Vec<BaselineEdge>,
}

impl StyleTable {
    fn add(&mut self, style: CharStyle, paint_attrs: String, edge: BaselineEdge) -> usize {
        let known = (0..self.chars.len()).find(|&at| self.shared && self.chars[at] == style && self.edges[at] == edge);
        known.unwrap_or_else(|| {
            self.chars.push(style);
            self.paint_attrs.push(paint_attrs);
            self.edges.push(edge);
            self.chars.len() - 1
        })
    }
}

fn widened(tracking: Option<Length>, size: f64, by: f64) -> Option<Length> {
    let own = tracking.map_or(0.0, |own| if own.unit == LengthUnit::Px { own.value } else { own.value * size });
    ((own + by).abs() > 1e-4).then(|| Length::px(own + by))
}

fn normalize_multiline_point_text(ctx: &mut WalkCtx<'_, '_, '_>) {
    if ctx.chars.iter().any(|c| c.ch == '\n') || !ctx.fit_scopes.is_empty() {
        return;
    }
    let is_vert = ctx.writing != WritingMode::HorizontalTb;
    let first_addr = ctx
        .chars
        .iter()
        .position(|c| is_addressable_char(c.ch))
        .unwrap_or(0);
    let mut line_starts: Vec<(usize, f64, f64, Option<PenAnchor>, bool)> = Vec::new();
    let mut cur_x = 0.0;
    let mut cur_y = 0.0;
    for (i, c) in ctx.chars.iter().enumerate() {
        if i == first_addr {
            cur_x = c.x.unwrap_or(0.0) + c.dx.unwrap_or(0.0);
            cur_y = c.y.unwrap_or(0.0) + c.dy.unwrap_or(0.0);
            line_starts.push((i, cur_x, cur_y, c.anchor, c.is_line_role));
            continue;
        }
        if c.is_line_role {
            let eff_x = c.x.unwrap_or(cur_x) + c.dx.unwrap_or(0.0);
            let eff_y = c.y.unwrap_or(cur_y) + c.dy.unwrap_or(0.0);
            let aligned = if is_vert {
                (eff_y - cur_y).abs() <= 0.5
                    && if ctx.writing == WritingMode::VerticalRl {
                        cur_x - eff_x > 0.5
                    } else {
                        eff_x - cur_x > 0.5
                    }
            } else {
                (eff_x - cur_x).abs() <= 0.5 && eff_y - cur_y > 0.5
            };
            if aligned {
                cur_x = eff_x;
                cur_y = eff_y;
                line_starts.push((i, eff_x, eff_y, c.anchor, true));
            } else {
                return;
            }
        } else if let (Some(x), Some(y)) = (c.x, c.y) {
            let aligned = if is_vert {
                (y - cur_y).abs() <= 0.5
                    && if ctx.writing == WritingMode::VerticalRl {
                        cur_x - x > 0.5
                    } else {
                        x - cur_x > 0.5
                    }
            } else {
                (x - cur_x).abs() <= 0.5 && y - cur_y > 0.5
            };
            if aligned {
                cur_x = x;
                cur_y = y;
                line_starts.push((i, x, y, c.anchor, false));
            } else {
                return;
            }
        } else if c.x.is_some() || c.y.is_some() {
            return;
        }
    }
    if line_starts.len() < 2 {
        return;
    }
    let first_anchor = line_starts[0].3;
    if line_starts.iter().any(|l| l.3 != first_anchor) {
        return;
    }
    let steps: Vec<f64> = line_starts
        .windows(2)
        .map(|w| {
            if ctx.writing == WritingMode::VerticalRl {
                w[0].1 - w[1].1
            } else if ctx.writing == WritingMode::VerticalLr {
                w[1].1 - w[0].1
            } else {
                w[1].2 - w[0].2
            }
        })
        .collect();
    if steps.iter().any(|&s| !(s > 0.5 && s.is_finite())) {
        return;
    }
    for (li, &step) in steps.iter().enumerate() {
        if !line_starts[li + 1].4 {
            let line_fs = ctx.chars[line_starts[li].0..line_starts[li + 1].0]
                .iter()
                .map(|c| c.font_size)
                .fold(0.0f64, f64::max);
            if step < line_fs * 0.5 {
                return;
            }
        }
    }
    let base_step = steps.iter().copied().fold(f64::INFINITY, f64::min);
    let mut para_index_by_line = vec![ctx.chars[0].para_idx; line_starts.len()];
    for (li, &step) in steps.iter().enumerate() {
        let extra = step - base_step;
        if extra > 0.5 {
            let mut p = ctx.paragraphs[ctx.chars[line_starts[li + 1].0].para_idx].clone();
            p.spacing = Some([Length::px(extra), Length::px(0.0)]);
            para_index_by_line[li + 1] = ctx.intern_paragraph(p);
        }
    }

    let mut style_cache: HashMap<(usize, bool), usize> = HashMap::new();
    let mut new_chars: Vec<RawChar> = Vec::with_capacity(ctx.chars.len() + line_starts.len());
    let mut line_k = 0usize;
    for (i, mut c) in std::mem::take(&mut ctx.chars).into_iter().enumerate() {
        if line_k + 1 < line_starts.len() && i == line_starts[line_k + 1].0 {
            while new_chars.last().is_some_and(|prev| prev.trimmable_space) {
                new_chars.pop();
            }
            let prev_para = para_index_by_line[line_k];
            let prev_st = new_chars.last().map_or(c.style_idx, |prev| prev.style_idx);
            let mut nl = c.clone();
            nl.ch = '\n';
            nl.x = None;
            nl.y = None;
            nl.dx = None;
            nl.dy = None;
            nl.rotate_deg = None;
            nl.para_idx = prev_para;
            nl.style_idx = prev_st;
            nl.opacity_chain.clear();
            nl.fit_chain.clear();
            new_chars.push(nl);
            line_k += 1;
            c.x = None;
            c.y = None;
            c.dx = None;
            c.dy = None;
        }
        let target_para = para_index_by_line[line_k];
        let old_st = c.style_idx;
        let use_p8 = ctx.paragraphs[target_para]
            .auto_leading
            .is_some_and(|ratio| (ratio * ctx.style_drafts[old_st].size - base_step).abs() <= 0.05);
        let new_st = *style_cache.entry((old_st, use_p8)).or_insert_with(|| {
            let mut d = ctx.style_drafts[old_st].clone();
            d.leading = if use_p8 { None } else { Some(Length::px(base_step)) };
            let idx = ctx.style_drafts.len();
            ctx.style_drafts.push(d);
            idx
        });
        c.para_idx = target_para;
        c.style_idx = new_st;
        new_chars.push(c);
    }
    ctx.chars = new_chars;
}

fn style_kerning_disabled(cs: &CharStyle) -> bool {
    cs.kerning == Some(layer_core::authored::text::Kerning::Off)
        || cs.features.as_deref().is_some_and(|fs| {
            fs.iter()
                .any(|&(tag, val)| tag == Tag4(*b"kern") && val == 0)
        })
}

fn can_kern_styles(prev: &CharStyle, cur: &CharStyle) -> bool {
    prev.stand_in.is_none()
        && cur.stand_in.is_none()
        && !style_kerning_disabled(prev)
        && !style_kerning_disabled(cur)
        && (prev.size.unwrap_or(16.0) - cur.size.unwrap_or(16.0)).abs() <= 1e-4
        && prev.baseline_shift == cur.baseline_shift
        && prev.position == cur.position
}

fn build_story_spans(
    ctx: &WalkCtx<'_, '_, '_>,
    text: &str,
    byte_starts: &[usize],
    byte_lens: &[usize],
    char_styles: &[CharStyle],
    char_idx_per_char: &[usize],
) -> Vec<Span> {
    let mut raw_spans: Vec<(TextRange, u8, SpanBody)> = Vec::new();
    let mut used_seams: HashSet<usize> = HashSet::new();
    let mut used_pen_starts: HashSet<usize> = HashSet::new();
    let is_rtl = layer_text::analyze::paragraph_is_rtl(
        text,
        ctx.paragraphs.first().and_then(|p| p.direction),
    );

    for (i, c) in ctx.chars.iter().enumerate() {
        let bs = byte_starts[i];
        let bl = byte_lens[i];
        let mut emit_dx = c.dx.unwrap_or(0.0);
        let emit_dy = c.dy.unwrap_or(0.0);
        let pair_eligible = i > 0
            && !is_rtl
            && ctx.writing == WritingMode::HorizontalTb
            && ctx.frame_kind != FrameKind::Path
            && c.x.is_none()
            && c.y.is_none()
            && emit_dy.abs() <= 1e-4
            && ctx.chars[i - 1].fit_chain == c.fit_chain
            && emit_dx.abs() > 1e-4
            && emit_dx.abs() <= c.font_size * 0.5
            && !used_seams.contains(&bs)
            && can_kern_styles(
                &char_styles[char_idx_per_char[i - 1]],
                &char_styles[char_idx_per_char[i]],
            );
        if pair_eligible && let Some([p_start, p_end]) = letters_beside(text, bs) {
            used_seams.insert(bs);
            raw_spans.push((
                TextRange::new(p_start as u64, (p_end - p_start) as u64),
                0,
                SpanBody::Pair(PairSpan {
                    seam: (bs - p_start) as u64,
                    kern: Some(Length::em(emit_dx / c.font_size.max(0.01))),
                }),
            ));
            emit_dx = 0.0;
        }
        let has_pen = c.x.is_some()
            || c.y.is_some()
            || emit_dx.abs() > 1e-4
            || emit_dy.abs() > 1e-4;
        if has_pen && used_pen_starts.insert(bs) {
            raw_spans.push((
                TextRange::new(bs as u64, bl as u64),
                2,
                SpanBody::Pen(PenSpan {
                    x: c.x.map(canon_f64),
                    y: c.y.map(canon_f64),
                    dx: (emit_dx.abs() > 1e-4).then(|| Length::px(emit_dx)),
                    dy: (emit_dy.abs() > 1e-4).then(|| Length::px(emit_dy)),
                    anchor: (c.x.is_some() || c.y.is_some()).then_some(c.anchor).flatten(),
                }),
            ));
        }
    }

    for (fid, fscope) in ctx.fit_scopes.iter().enumerate() {
        let mut lo = usize::MAX;
        let mut hi = 0usize;
        for (i, c) in ctx.chars.iter().enumerate() {
            if c.fit_chain.contains(&fid) {
                lo = lo.min(byte_starts[i]);
                hi = hi.max(byte_starts[i] + byte_lens[i]);
            }
        }
        if lo < hi
            && let Some(slice) = text.get(lo..hi)
            && !slice.contains('\n')
            && !slice.contains('\u{2028}')
        {
            raw_spans.push((
                TextRange::new(lo as u64, (hi - lo) as u64),
                3,
                SpanBody::Fit(FitSpan {
                    length: canon_f64(fscope.length),
                    adjust: fscope.adjust,
                }),
            ));
        }
    }

    let mut u_idx = 0usize;
    while u_idx < ctx.chars.len() {
        if !ctx.chars[u_idx].combine_upright || ctx.chars[u_idx].ch == '\n' {
            u_idx += 1;
            continue;
        }
        let start = byte_starts[u_idx];
        let mut end = start + byte_lens[u_idx];
        u_idx += 1;
        while u_idx < ctx.chars.len()
            && ctx.chars[u_idx].combine_upright
            && ctx.chars[u_idx].ch != '\n'
        {
            end = byte_starts[u_idx] + byte_lens[u_idx];
            u_idx += 1;
        }
        if start < end {
            raw_spans.push((
                TextRange::new(start as u64, (end - start) as u64),
                4,
                SpanBody::Upright(UprightSpan {
                    mode: UprightMode::Combine,
                }),
            ));
        }
    }

    emit_hierarchical_treatments(ctx, byte_starts, byte_lens, &mut raw_spans);

    raw_spans.sort_by(|a, b| {
        a.0.start
            .cmp(&b.0.start)
            .then_with(|| b.0.len.cmp(&a.0.len))
            .then_with(|| a.1.cmp(&b.1))
    });

    raw_spans
        .into_iter()
        .enumerate()
        .map(|(idx, (range, _, body))| Span {
            mark: (idx as u64) + 1,
            range,
            body,
        })
        .collect()
}

fn emit_hierarchical_treatments(
    ctx: &WalkCtx<'_, '_, '_>,
    byte_starts: &[usize],
    byte_lens: &[usize],
    out: &mut Vec<(TextRange, u8, SpanBody)>,
) {
    let mut opacity_ranges: Vec<(usize, usize, f64)> = Vec::new();
    for (oid, oscope) in ctx.opacity_scopes.iter().enumerate() {
        let mut lo = usize::MAX;
        let mut hi = 0usize;
        for (i, c) in ctx.chars.iter().enumerate() {
            if c.opacity_chain.contains(&oid) {
                lo = lo.min(byte_starts[i]);
                hi = hi.max(byte_starts[i] + byte_lens[i]);
            }
        }
        if lo < hi {
            opacity_ranges.push((lo, hi, oscope.opacity));
        }
    }

    let mut cut_points: Vec<usize> = vec![0];
    if let (Some(&last_s), Some(&last_l)) = (byte_starts.last(), byte_lens.last()) {
        cut_points.push(last_s + last_l);
    }
    for &(lo, hi, op) in &opacity_ranges {
        cut_points.push(lo);
        cut_points.push(hi);
        out.push((
            TextRange::new(lo as u64, (hi - lo) as u64),
            1,
            SpanBody::Treatment(Box::new(TreatmentSpan {
                unit: Some(TreatmentUnit::Whole),
                opacity: Some(canon_f64(op)),
                ..TreatmentSpan::default()
            })),
        ));
    }
    cut_points.sort_unstable();
    cut_points.dedup();

    let mut i = 0usize;
    while i < ctx.chars.len() {
        let c = &ctx.chars[i];
        let rot = c.rotate_deg.filter(|&(deg, _)| (deg % 360.0).abs() > 1e-4);
        let hidden = c.hidden;
        if rot.is_none() && !hidden {
            i += 1;
            continue;
        }
        let seg_start = byte_starts[i];
        let seg_limit = cut_points
            .iter()
            .copied()
            .find(|&p| p > seg_start)
            .unwrap_or(usize::MAX);
        let mut end_idx = i + 1;
        while end_idx < ctx.chars.len() && byte_starts[end_idx] < seg_limit {
            let nc = &ctx.chars[end_idx];
            let nrot = nc.rotate_deg.filter(|&(deg, _)| (deg % 360.0).abs() > 1e-4);
            let same_rot = match (rot, nrot) {
                (Some((a, _)), Some((b, _))) => (a - b).abs() <= 1e-4,
                (None, None) => true,
                _ => false,
            };
            if nc.hidden == hidden && same_rot {
                end_idx += 1;
            } else {
                break;
            }
        }
        let seg_end = byte_starts[end_idx - 1] + byte_lens[end_idx - 1];
        let mut tr = TreatmentSpan::default();
        if hidden {
            tr.hidden = Some(true);
        }
        if let Some((deg, is_repeat_tail)) = rot {
            let rad = normalize_deg(deg).to_radians();
            tr.pivot = Some(TreatmentPivot {
                anchor: PivotAnchor::BaselineStart,
                inline: Length::px(0.0),
                descent: Length::px(0.0),
            });
            tr.transform = Some(TreatmentTransform {
                scale_inline: 1.0,
                scale_descent: 1.0,
                shear: 0.0,
                turn: canon_f64(rad),
            });
            tr.unit = Some(if end_idx - i > 1 || is_repeat_tail {
                TreatmentUnit::EachLetter
            } else {
                TreatmentUnit::Whole
            });
        } else {
            tr.unit = Some(TreatmentUnit::Whole);
        }
        let priority = if tr.unit == Some(TreatmentUnit::EachLetter) {
            2
        } else {
            1
        };
        out.push((
            TextRange::new(seg_start as u64, (seg_end - seg_start) as u64),
            priority,
            SpanBody::Treatment(Box::new(tr)),
        ));
        i = end_idx;
    }
}

fn normalize_deg(deg: f64) -> f64 {
    let mut a = deg % 360.0;
    if a > 180.0 {
        a -= 360.0;
    } else if a <= -180.0 {
        a += 360.0;
    }
    a
}

pub fn letters_beside(text: &str, seam: usize) -> Option<[usize; 2]> {
    let (before, after) = text.split_at_checked(seam)?;
    let begins = |src: &str, at: usize, letter: char| {
        !is_combining_mark(letter)
            && !matches!(letter, '\u{200d}' | '\u{1f3fb}'..='\u{1f3ff}')
            && !src[..at].ends_with('\u{200d}')
    };
    let in_line = |letter: char| !matches!(letter, '\n' | '\u{2028}');
    let (start, first) = before
        .char_indices()
        .rev()
        .find(|&(at, letter)| begins(before, at, letter))?;
    let second = after.chars().next()?;
    let whole = begins(text, seam, second);
    let mut rest = after.char_indices().skip(1);
    let end = rest
        .find(|&(at, letter)| begins(after, at, letter))
        .map_or(after.len(), |(at, _)| at);
    (whole && in_line(first) && in_line(second)).then_some([start, seam + end])
}

fn compose_point_story(
    composer: &mut layer_text::Composer,
    story: &Story,
    fonts: &dyn layer_text::FontSource,
    cancelled: &AtomicBool,
) -> Result<Option<layer_core::authored::text::TextResult>, SvgImportError> {
    let input = layer_text::ComposeInput::new(Arc::new(story.clone()), Arc::new(layer_core::authored::text::Frame::point()));
    match composer.compose(&input, fonts, &mut layer_text::Work::with_cancel(cancelled)) {
        layer_text::Outcome::Ready(proposal) => Ok(Some(proposal.result)),
        layer_text::Outcome::NeedAssets(_) => Err(SvgImportError::PendingFonts),
        layer_text::Outcome::Cancelled => Err(SvgImportError::Cancelled),
        _ => Ok(None),
    }
}

pub fn refine_dx_pair_kerning(
    story: &mut Story,
    fonts: &dyn layer_text::FontSource,
    cancelled: &AtomicBool,
) -> Result<(), SvgImportError> {
    let pairs: Vec<(usize, u64, u64, u64)> = story.spans.iter().enumerate().filter_map(|(idx, sp)| match &sp.body {
        SpanBody::Pair(p) if p.kern.is_some() => Some((idx, sp.range.start, sp.range.start + p.seam, sp.range.end()?)),
        _ => None,
    }).collect();
    if pairs.is_empty() { return Ok(()); }
    let mut plain = story.clone();
    plain.spans = story.spans.iter().filter(|sp| !matches!(sp.body, SpanBody::Pair(_) | SpanBody::Pen(_) | SpanBody::Fit(_))).cloned().collect();
    let mut composer = layer_text::Composer::new();
    let Some(nat) = compose_point_story(&mut composer, &plain, fonts, cancelled)? else { return Ok(()); };
    if nat.faces.is_empty() { return Ok(()); }
    let is_rtl = |start: u64| nat.clusters.iter().find(|c| c.source.aux.is_none() && c.source.base.start == start).is_some_and(|c| c.bidi_level % 2 == 1);
    let coords: Vec<(u64, u64, u64)> = pairs.iter().map(|&(_, l, s, r)| (l, s, r)).collect();
    let bases = layer_text::auto_pair_kerns_em(&plain, &coords, Some(&nat), |p| compose_point_story(&mut composer, p, fonts, cancelled))?;
    let mut spans = story.spans.to_vec();
    let mut demoted = false;
    for ((idx, l, s, r), base) in pairs.into_iter().zip(bases) {
        let Some(dx_len) = (match &spans[idx].body { SpanBody::Pair(p) => p.kern, _ => None }) else { continue; };
        let em = char_size_at(story, s as usize).max(0.01);
        let dx_px = layer_text::metrics::resolve_length(dx_len, em);
        if let Some(base_em) = base.filter(|_| !is_rtl(l) && !is_rtl(s)) {
            if let SpanBody::Pair(p) = &mut spans[idx].body {
                p.kern = Some(Length::em(canon_f64(base_em + dx_px / em)));
            }
        } else {
            spans[idx].range = TextRange::new(s, r - s);
            spans[idx].body = SpanBody::Pen(PenSpan { x: None, y: None, dx: Some(Length::px(canon_f64(dx_px))), dy: None, anchor: None });
            demoted = true;
        }
    }
    if demoted {
        spans.sort_by(|a, b| a.range.start.cmp(&b.range.start).then_with(|| b.range.len.cmp(&a.range.len)));
    }
    story.spans = spans.into();
    Ok(())
}

pub fn refine_x_list_kerning(
    story: &mut Story,
    fonts: &dyn layer_text::FontSource,
    cancelled: &AtomicBool,
) -> Result<(), SvgImportError> {
    if story.writing.unwrap_or(WritingMode::HorizontalTb) != WritingMode::HorizontalTb {
        return Ok(());
    }
    let text_str = story.text.as_ref();
    let para_dir = story.paragraphs.first().and_then(|p| p.direction);
    if layer_text::analyze::paragraph_is_rtl(text_str, para_dir) {
        return Ok(());
    }
    let mut pen_spans: Vec<(usize, f64)> = Vec::new();
    for sp in story.spans.iter() {
        if let SpanBody::Pen(p) = &sp.body {
            if p.y.is_some_and(|yv| yv.abs() > 0.25)
                || p.dx.is_some_and(|d| d.value.abs() > 1e-4)
                || p.dy.is_some_and(|d| d.value.abs() > 1e-4)
                || p.anchor.is_some()
            {
                return Ok(());
            }
            if let Some(x) = p.x {
                pen_spans.push((sp.range.start as usize, x));
            }
        }
    }
    if pen_spans.is_empty() || text_str.contains('\n') {
        return Ok(());
    }
    for &(bs, _) in &pen_spans {
        if bs == 0 {
            continue;
        }
        let Some([p_start, _]) = letters_beside(text_str, bs) else {
            return Ok(());
        };
        let (Some(prev_cs), Some(cur_cs)) =
            (char_style_at_byte(story, p_start), char_style_at_byte(story, bs))
        else {
            return Ok(());
        };
        if !can_kern_styles(prev_cs, cur_cs) {
            return Ok(());
        }
    }

    let mut composer = layer_text::Composer::new();
    let mut compose_positions = |probe: &Story| -> Result<Option<HashMap<usize, f64>>, SvgImportError> {
        Ok(compose_point_story(&mut composer, probe, fonts, cancelled)?.map(|res| {
            res.clusters.iter().filter(|cl| cl.source.aux.is_none()).map(|cl| (cl.source.base.start as usize, cl.origin[0])).collect()
        }))
    };

    let mut plain_story = story.clone();
    plain_story.spans = story
        .spans
        .iter()
        .filter(|sp| !matches!(sp.body, SpanBody::Pen(_) | SpanBody::Fit(_)))
        .cloned()
        .collect();
    let Some(mut natural_x) = compose_positions(&plain_story)? else {
        return Ok(());
    };

    let mut need_split: Vec<(usize, usize, usize)> = Vec::new();
    let mut probe_acc = 0.0f64;
    for &(bs, target_x) in &pen_spans {
        if bs == 0 {
            continue;
        }
        let Some(&nat_x) = natural_x.get(&bs) else {
            return Ok(());
        };
        let delta = target_x - (nat_x + probe_acc);
        if delta.abs() > 0.05
            && let Some([p_start, p_end]) = letters_beside(text_str, bs)
        {
            probe_acc += delta;
            need_split.push((p_start, p_end, bs));
        }
    }
    if !need_split.is_empty() {
        let mut split_spans: Vec<(TextRange, SpanBody)> = plain_story
            .spans
            .iter()
            .map(|sp| (sp.range, sp.body.clone()))
            .collect();
        for &(p_start, p_end, bs) in &need_split {
            split_spans.push((
                TextRange::new(p_start as u64, (p_end - p_start) as u64),
                SpanBody::Pair(PairSpan {
                    seam: (bs - p_start) as u64,
                    kern: Some(Length::em(0.0)),
                }),
            ));
        }
        split_spans.sort_by(|a, b| a.0.start.cmp(&b.0.start).then_with(|| b.0.len.cmp(&a.0.len)));
        let spans: Vec<Span> = split_spans
            .into_iter()
            .enumerate()
            .map(|(i, (range, body))| Span { mark: (i as u64) + 1, range, body })
            .collect();
        plain_story.next_mark = (!spans.is_empty()).then_some(spans.len() as u64 + 1);
        plain_story.spans = spans.into();
        let Some(split_x) = compose_positions(&plain_story)? else {
            return Ok(());
        };
        natural_x = split_x;
    }

    let mut acc_kern = 0.0f64;
    let mut new_pairs: Vec<(usize, usize, usize, f64)> = Vec::new();
    let mut removable_pen_starts: HashSet<usize> = HashSet::new();
    let mut all_convertible = true;

    for &(bs, target_x) in &pen_spans {
        if bs == 0 {
            continue;
        }
        let Some(&nat_x) = natural_x.get(&bs) else {
            all_convertible = false;
            break;
        };
        let delta = target_x - (nat_x + acc_kern);
        let font_size = char_size_at(story, bs);
        if delta.abs() <= 0.05 {
            removable_pen_starts.insert(bs);
        } else if delta.abs() <= font_size * 0.5
            && let Some([p_start, p_end]) = letters_beside(text_str, bs)
        {
            acc_kern += delta;
            new_pairs.push((p_start, p_end, bs, delta / font_size.max(0.01)));
            removable_pen_starts.insert(bs);
        } else {
            all_convertible = false;
            break;
        }
    }

    if !all_convertible || removable_pen_starts.is_empty() {
        return Ok(());
    }

    let mut existing_seams: HashSet<usize> = story
        .spans
        .iter()
        .filter_map(|sp| match &sp.body {
            SpanBody::Pair(p) => Some((sp.range.start + p.seam) as usize),
            _ => None,
        })
        .collect();
    let mut rebuilt: Vec<(TextRange, SpanBody)> = story
        .spans
        .iter()
        .filter(|sp| {
            !(matches!(sp.body, SpanBody::Pen(_))
                && removable_pen_starts.contains(&(sp.range.start as usize)))
        })
        .map(|sp| (sp.range, sp.body.clone()))
        .collect();
    for (p_start, p_end, bs, kern_em) in new_pairs {
        if existing_seams.insert(bs) {
            rebuilt.push((
                TextRange::new(p_start as u64, (p_end - p_start) as u64),
                SpanBody::Pair(PairSpan {
                    seam: (bs - p_start) as u64,
                    kern: Some(Length::em(kern_em)),
                }),
            ));
        }
    }
    rebuilt.sort_by(|a, b| {
        a.0.start
            .cmp(&b.0.start)
            .then_with(|| b.0.len.cmp(&a.0.len))
    });
    let spans: Vec<Span> = rebuilt
        .into_iter()
        .enumerate()
        .map(|(i, (range, body))| Span {
            mark: (i as u64) + 1,
            range,
            body,
        })
        .collect();
    story.next_mark = (!spans.is_empty()).then_some(spans.len() as u64 + 1);
    story.spans = spans.into();
    Ok(())
}

fn char_style_at_byte(story: &Story, byte_offset: usize) -> Option<&CharStyle> {
    let mut cursor = 0usize;
    for &(len, idx) in story.runs.iter() {
        let end = cursor.saturating_add(len as usize);
        if byte_offset < end {
            return story.chars.get(idx as usize);
        }
        cursor = end;
    }
    story.chars.first()
}

fn char_size_at(story: &Story, byte_offset: usize) -> f64 {
    char_style_at_byte(story, byte_offset)
        .and_then(|c| c.size)
        .unwrap_or(16.0)
}
