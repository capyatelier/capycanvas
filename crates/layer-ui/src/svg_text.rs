use crate::{FluentArgs, Localizer, MessageId};
use layer_core::authored::{
    Artwork, SceneIndex, SceneView,
    text::{
        CharStyle, CoverageRef, DigitStyle, FamilyClass, Kerning, OpticalSize, OverlapMode,
        ParagraphStyle, ResultDraw, SpanBody, StepEntry, StepOp, TextCase, TextItem, TextPosition,
        TextResult, TextState, TreatmentSpan, UnderlineSide, UprightMode,
    },
    vector::{DrawPlan, ItemEntry, PaintEntry, PlanOp, PlanStep, Record},
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SvgTextMode {
    #[default]
    KeepText,
    AsShapes,
}

impl SvgTextMode {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::KeepText)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SvgShapeReason {
    TextAsShapes,
    ScaledOrSlantedLetters,
    CustomLetterOrder,
    SharedOutline,
    Bend,
    Perspective,
    GridWarp,
    SettledText,
    HiddenOrFadedLetters,
    ComplexTextPaint,
    Readings,
    EmphasisMarks,
    OpticalKerning,
}

impl SvgShapeReason {
    pub fn message_id(self) -> MessageId {
        match self {
            Self::TextAsShapes => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_AS_SHAPES,
            Self::ScaledOrSlantedLetters => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_SCALED_SLANTED,
            Self::CustomLetterOrder => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_LETTER_ORDER,
            Self::SharedOutline => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_SHARED_OUTLINE,
            Self::Bend => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_BEND,
            Self::Perspective => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_PERSPECTIVE,
            Self::GridWarp => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_GRID_WARP,
            Self::SettledText => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_SETTLED,
            Self::HiddenOrFadedLetters => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_HIDDEN_OR_FADED,
            Self::ComplexTextPaint => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_COMPLEX_PAINT,
            Self::Readings => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_READINGS,
            Self::EmphasisMarks => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_EMPHASIS,
            Self::OpticalKerning => MessageId::COLOR_FEATURES_EXPORT_SVG_REASON_OPTICAL_KERNING,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SvgShapeNotice {
    pub layer: String,
    pub item_name: Option<String>,
    pub reason: SvgShapeReason,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SvgExportReport {
    pub has_text: bool,
    pub became_shapes: Vec<SvgShapeNotice>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SvgTextDecision {
    AsText,
    AsShapes(SvgShapeReason),
}

fn step_op_shape_reason(op: &StepOp) -> Option<SvgShapeReason> {
    match op {
        StepOp::Affine(_) => None,
        StepOp::Bend { .. } => Some(SvgShapeReason::Bend),
        StepOp::Perspective { .. } => Some(SvgShapeReason::Perspective),
        StepOp::Grid { .. } => Some(SvgShapeReason::GridWarp),
    }
}

pub fn emoji_cluster_set(result: &TextResult) -> HashSet<u64> {
    let mut emoji_clusters = HashSet::new();
    for draw in result.playback.ink.iter() {
        if let ResultDraw::Image { cluster: Some(c), .. } = draw {
            emoji_clusters.insert(*c);
        }
    }
    let mut emoji_faces = HashSet::new();
    for (fi, face) in result.faces.iter().enumerate() {
        let desc = &face.descriptor;
        let hint_is_emoji = desc.digest.is_some_and(|digest| {
            let face_num = desc.face.unwrap_or(0);
            result
                .hints
                .iter()
                .any(|h| h.digest == digest && h.face == face_num && h.class == FamilyClass::Emoji)
        });
        let name_is_emoji = desc
            .families
            .iter()
            .any(|f| f.to_ascii_lowercase().contains("emoji"));
        if hint_is_emoji || name_is_emoji {
            emoji_faces.insert(fi as u64);
        }
    }
    if !emoji_faces.is_empty() {
        for (ci, cl) in result.clusters.iter().enumerate() {
            if cl.primary_face.is_some_and(|fi| emoji_faces.contains(&fi)) {
                emoji_clusters.insert(ci as u64);
            }
        }
    }
    emoji_clusters
}

pub fn draw_is_emoji_only(result: &TextResult, coverage: &[CoverageRef], emoji_clusters: &HashSet<u64>) -> bool {
    if coverage.is_empty() || emoji_clusters.is_empty() {
        return false;
    }
    coverage.iter().all(|c| match c {
        CoverageRef::Instance(ii) => result
            .playback
            .instances
            .get(*ii as usize)
            .and_then(|inst| inst.cluster)
            .is_some_and(|ci| emoji_clusters.contains(&ci)),
        CoverageRef::Image(_) => true,
    })
}

fn paint_is_simple_solid(paints: &[PaintEntry]) -> bool {
    let mut fills = 0usize;
    let mut strokes = 0usize;
    for entry in paints {
        match entry {
            PaintEntry::Fill(f) if f.paint.rgb().is_some() => fills += 1,
            PaintEntry::Stroke(s) if s.paint.rgb().is_some() && s.profile.is_none() => strokes += 1,
            PaintEntry::Fill(_) | PaintEntry::Stroke(_) | PaintEntry::Opaque(_) => return false,
        }
    }
    fills <= 1 && strokes <= 1
}

fn check_char_style(style: &CharStyle) -> Option<SvgShapeReason> {
    let CharStyle {
        face: _,
        size: _,
        paint,
        language: _,
        tracking: _,
        kerning,
        leading: _,
        baseline_shift: _,
        scale_x,
        scale_y,
        case,
        position,
        synthesis,
        decoration,
        orientation: _,
        features: _,
        axes: _,
        optical_size,
        overlap,
        emphasis,
        digits,
        underline_side,
        stand_in: _,
    } = style;
    if scale_x.is_some_and(|v| (v - 1.0).abs() > 1e-4)
        || scale_y.is_some_and(|v| (v - 1.0).abs() > 1e-4)
    {
        return Some(SvgShapeReason::ScaledOrSlantedLetters);
    }
    if let Some(k) = kerning {
        match k {
            Kerning::Metrics | Kerning::Off => {}
            Kerning::Optical => return Some(SvgShapeReason::OpticalKerning),
        }
    }
    if let Some(c) = case {
        match c {
            TextCase::Normal
            | TextCase::Uppercase
            | TextCase::SmallCaps
            | TextCase::Lowercase
            | TextCase::Capitalize => {}
        }
    }
    if let Some(p) = position {
        match p {
            TextPosition::Normal | TextPosition::Superscript | TextPosition::Subscript => {}
        }
    }
    if let Some(bits) = synthesis && (*bits & !3) != 0 {
        return Some(SvgShapeReason::ComplexTextPaint);
    }
    if let Some(bits) = decoration && (*bits & !7) != 0 {
        return Some(SvgShapeReason::ComplexTextPaint);
    }
    if let Some(opt) = optical_size {
        match opt {
            OpticalSize::Auto | OpticalSize::FontDefault => {}
        }
    }
    if emphasis.is_some() {
        return Some(SvgShapeReason::EmphasisMarks);
    }
    if let Some(d) = digits {
        match d {
            DigitStyle::AsTyped | DigitStyle::Western | DigitStyle::Arabic | DigitStyle::Persian => {}
        }
    }
    if let Some(side) = underline_side {
        match side {
            UnderlineSide::Auto | UnderlineSide::Left | UnderlineSide::Right => {}
        }
    }
    if let Some(p) = paint {
        if !paint_is_simple_solid(&p.entries) {
            return Some(SvgShapeReason::ComplexTextPaint);
        }
        if overlap.unwrap_or(OverlapMode::Joined) == OverlapMode::Joined
            && p.entries.iter().any(|e| matches!(e, PaintEntry::Stroke(s) if s.width > 0.0))
        {
            return Some(SvgShapeReason::SharedOutline);
        }
    }
    None
}

fn check_paragraph_style(para: &ParagraphStyle) -> Option<SvgShapeReason> {
    let ParagraphStyle {
        alignment: _,
        last_line: _,
        direction: _,
        first_indent: _,
        start_indent: _,
        end_indent: _,
        spacing: _,
        auto_leading: _,
        breaks: _,
        hyphens: _,
        mixed_sizes: _,
        upright_numbers: _,
        break_rules: _,
        hanging_stops: _,
        punctuation_width: _,
        gap_beside_latin: _,
        korean_breaks: _,
        justification: _,
    } = para;
    None
}

fn check_span_body(body: &SpanBody) -> Option<SvgShapeReason> {
    match body {
        SpanBody::Pair(_) | SpanBody::Pen(_) | SpanBody::Fit(_) => None,
        SpanBody::Upright(u) => match u.mode {
            UprightMode::Combine | UprightMode::Separate => None,
        },
        SpanBody::Reading(_) => Some(SvgShapeReason::Readings),
        SpanBody::Treatment(tr) => {
            let TreatmentSpan {
                unit: _,
                pivot: _,
                transform,
                offset: _,
                advance: _,
                hidden,
                order,
                paints,
                replacement,
                opacity,
            } = tr.as_ref();
            if order.is_some() {
                return Some(SvgShapeReason::CustomLetterOrder);
            }
            if let Some(t) = transform
                && ((t.scale_inline - 1.0).abs() > 1e-4
                    || (t.scale_descent - 1.0).abs() > 1e-4
                    || t.shear.abs() > 1e-4)
            {
                return Some(SvgShapeReason::ScaledOrSlantedLetters);
            }
            if hidden == &Some(true) || opacity.is_some_and(|o| o < 0.9999) {
                return Some(SvgShapeReason::HiddenOrFadedLetters);
            }
            if replacement.is_some() || paints.is_some() {
                return Some(SvgShapeReason::ComplexTextPaint);
            }
            None
        }
    }
}

pub fn decide_text_export(
    plan: &DrawPlan,
    entry: &ItemEntry,
    text: &TextItem,
    text_mode: SvgTextMode,
) -> SvgTextDecision {
    if text_mode == SvgTextMode::AsShapes {
        return SvgTextDecision::AsShapes(SvgShapeReason::TextAsShapes);
    }
    let TextState::Editable { story, result: Some(result), .. } = text.state() else {
        return SvgTextDecision::AsShapes(SvgShapeReason::SettledText);
    };
    let first_suffix = plan.ops[entry.op_range.start as usize..entry.op_range.end as usize]
        .iter()
        .find_map(|op| match op {
            PlanOp::Paint { suffix, .. } | PlanOp::Image { suffix, .. } => *suffix,
            PlanOp::Begin { .. } | PlanOp::End { .. } => None,
        });
    for step in plan.suffix_steps(first_suffix) {
        if let PlanStep::Map(op) = step
            && let Some(reason) = step_op_shape_reason(&op)
        {
            return SvgTextDecision::AsShapes(reason);
        }
    }
    if let Some(steps) = &text.steps {
        for step in steps.entries.iter() {
            match step {
                StepEntry::Map { op, .. } => {
                    if let Some(reason) = step_op_shape_reason(op) {
                        return SvgTextDecision::AsShapes(reason);
                    }
                }
                StepEntry::Paint(_) => return SvgTextDecision::AsShapes(SvgShapeReason::SharedOutline),
                StepEntry::Contents { .. } => {}
            }
        }
    }
    for span in story.spans.iter() {
        if let Some(reason) = check_span_body(&span.body) {
            return SvgTextDecision::AsShapes(reason);
        }
    }
    for ch in story.chars.iter() {
        if let Some(reason) = check_char_style(ch) {
            return SvgTextDecision::AsShapes(reason);
        }
    }
    for para in story.paragraphs.iter() {
        if let Some(reason) = check_paragraph_style(para) {
            return SvgTextDecision::AsShapes(reason);
        }
    }
    let emoji_clusters = emoji_cluster_set(result);
    for draw in result.playback.ink.iter() {
        match draw {
            ResultDraw::Group { .. } => return SvgTextDecision::AsShapes(SvgShapeReason::ComplexTextPaint),
            ResultDraw::Shape { coverage, paints }
                if !draw_is_emoji_only(result, coverage, &emoji_clusters)
                    && !paint_is_simple_solid(&paints.entries) =>
            {
                return SvgTextDecision::AsShapes(SvgShapeReason::ComplexTextPaint);
            }
            ResultDraw::Shape { .. } | ResultDraw::Image { .. } => {}
        }
    }
    SvgTextDecision::AsText
}

fn inspect_vector_layer(
    vector: &layer_core::authored::vector::VectorObject,
    layer_name: &str,
    text_mode: SvgTextMode,
    report: &mut SvgExportReport,
) {
    if !vector.has_tree_or_text() {
        return;
    }
    let plan = vector.draw_plan();
    for entry in plan.items.iter() {
        if entry.hidden || entry.op_range.is_empty() {
            continue;
        }
        let Some(Record::Text(text)) = vector.record(entry.position) else { continue };
        report.has_text = true;
        if let SvgTextDecision::AsShapes(reason) = decide_text_export(&plan, entry, text, text_mode) {
            report.became_shapes.push(SvgShapeNotice {
                layer: layer_name.to_string(),
                item_name: text.name.as_ref().map(|n| n.to_string()),
                reason,
            });
        }
    }
}

pub fn inspect_svg_text(scene: SceneView<'_>, text_mode: SvgTextMode) -> SvgExportReport {
    let mut report = SvgExportReport::default();
    for &h in scene.order() {
        let Some(occ) = scene.occurrence(h) else { continue };
        if !occ.visible {
            continue;
        }
        let Some(vector) = scene.vector_layer(h) else { continue };
        inspect_vector_layer(vector, &occ.name, text_mode, &mut report);
    }
    report
}

pub fn inspect_artwork_svg_text(artwork: &Artwork, text_mode: SvgTextMode) -> SvgExportReport {
    let Ok(index) = SceneIndex::build(artwork) else {
        return SvgExportReport::default();
    };
    let index = std::sync::Arc::new(index);
    inspect_svg_text(SceneView::new(artwork, &index), text_mode)
}

pub fn format_svg_export_changes(report: &SvgExportReport, localizer: &Localizer) -> Vec<String> {
    report
        .became_shapes
        .iter()
        .map(|notice| {
            let mut args = FluentArgs::new();
            args.set("layer", notice.layer.as_str());
            localizer.format(notice.reason.message_id(), &args)
        })
        .collect()
}
