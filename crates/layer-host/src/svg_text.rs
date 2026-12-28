use crate::svg_export::{
    StepBudget, SvgBuffer, cap_attr, fill_rule_attr, fmt_matrix_num, fmt_num, fmt_opacity,
    join_attr, srgb_hex_alpha, write_pt,
};
use layer_core::authored::{
    Affine64,
    text::{
        CharStyle, CoverageRef, DigitStyle, FamilyClass, FitAdjust, FontDescriptor, FontSlant,
        Frame, FrameKind, GlyphOrientation, Gradient, GradientBox, GradientKind, GradientMix,
        GradientSpread, Kerning, Length, LengthUnit, Operand, OpticalSize, OutlineSegment,
        PathAlign, ResultDraw, SpanBody, Story, Tag4, TextAlign, TextCase, TextItem, TextOutline,
        TextPosition, TextResult, TextState, UnderlineSide, UprightMode, WritingMode,
    },
    vector::{
        DrawPlan, FillRule, ItemId, Mask, MaskCache, MaskId, OutlineBudget, Paint, PaintEntry,
        PathGeometry, PlanOp, Record, Slot, Stroke, SuffixId, TextPlane, VectorObject, chain_stretch,
        map::PlaneMap, map_rings_through_chain, region, resolve_mask_rings, rings_bounds_opt,
    },
};
use layer_render_wgpu::snapshot::CaptureControl;
use layer_ui::{
    ColorFeatureError, SvgExportReport, SvgShapeNotice, SvgTextDecision, SvgTextMode,
    decide_text_export, draw_is_emoji_only, emoji_cluster_set,
};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

const FLATTEN_TOLERANCE: f64 = 0.25;

#[derive(Default)]
pub(crate) struct SvgIds {
    next: u32,
}

impl SvgIds {
    fn next_id(&mut self, prefix: &str) -> String {
        self.next = self.next.saturating_add(1);
        format!("capy-{prefix}-{}", self.next)
    }
}

pub(crate) fn escape_xml_text(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\n' | '\r' => out.push(ch),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
}

pub(crate) fn escape_xml_attr(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(' '),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
}

fn escape_css_family(name: &str) -> String {
    let mut quoted = String::with_capacity(name.len() + 2);
    quoted.push('\'');
    for ch in name.chars() {
        match ch {
            '\\' | '\'' => {
                quoted.push('\\');
                quoted.push(ch);
            }
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => quoted.push(c),
        }
    }
    quoted.push('\'');
    quoted
}

fn write_matrix_attr(out: &mut String, m: Affine64) {
    if m.is_identity() {
        return;
    }
    let [a, b, c, d, e, f] = m.0;
    let _ = write!(
        out,
        " transform=\"matrix({},{},{},{},{},{})\"",
        fmt_matrix_num(a),
        fmt_matrix_num(b),
        fmt_matrix_num(c),
        fmt_matrix_num(d),
        fmt_matrix_num(e),
        fmt_matrix_num(f),
    );
}

fn tag4_css(tag: Tag4) -> String {
    let mut s = String::with_capacity(6);
    s.push('"');
    for b in tag.0 {
        let ch = b as char;
        if ch == '"' || ch == '\\' {
            s.push('\\');
        }
        s.push(ch);
    }
    s.push('"');
    s
}

fn is_joined_script(s: &str) -> bool {
    s.chars().any(layer_text::shape::is_joining_char)
}

fn paragraph_at(story: &Story, byte_offset: usize) -> Option<(usize, usize, &layer_core::authored::text::ParagraphStyle)> {
    let bounds = layer_text::analyze::story_paragraph_bounds(&story.text);
    for (p_idx, &(start, end)) in bounds.iter().enumerate() {
        if byte_offset < end || p_idx + 1 == bounds.len() {
            let style_idx = story.para_rows.get(p_idx).map_or(0, |&(p, _)| p as usize);
            return story.paragraphs.get(style_idx).map(|p| (start, end, p));
        }
    }
    story.paragraphs.first().map(|p| (0, story.text.len(), p))
}

fn paragraph_is_rtl(story: &Story, byte_offset: usize) -> bool {
    let Some((start, end, para)) = paragraph_at(story, byte_offset) else {
        return false;
    };
    let slice = story.text.get(start..end).unwrap_or("");
    layer_text::analyze::paragraph_is_rtl(slice, para.direction)
}

fn apply_digit_style(text: &str, digits: Option<DigitStyle>) -> std::borrow::Cow<'_, str> {
    let Some(style) = digits else {
        return std::borrow::Cow::Borrowed(text);
    };
    if style == DigitStyle::AsTyped {
        return std::borrow::Cow::Borrowed(text);
    }
    let target_zero = match style {
        DigitStyle::AsTyped => return std::borrow::Cow::Borrowed(text),
        DigitStyle::Western => '0' as u32,
        DigitStyle::Arabic => '\u{0660}' as u32,
        DigitStyle::Persian => '\u{06F0}' as u32,
    };
    let mut changed = false;
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let d = match ch {
            '0'..='9' => Some((ch as u32) - ('0' as u32)),
            '\u{0660}'..='\u{0669}' => Some((ch as u32) - ('\u{0660}' as u32)),
            '\u{06F0}'..='\u{06F9}' => Some((ch as u32) - ('\u{06F0}' as u32)),
            _ => None,
        };
        if let Some(val) = d
            && let Some(mapped) = char::from_u32(target_zero + val)
        {
            if mapped != ch {
                changed = true;
            }
            out.push(mapped);
        } else {
            out.push(ch);
        }
    }
    if changed {
        std::borrow::Cow::Owned(out)
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

fn generic_fallback_for(
    requested: Option<&FontDescriptor>,
    actual: Option<&layer_core::authored::text::ActualFace>,
    result: &TextResult,
) -> &'static str {
    for desc in [actual.map(|f| &f.descriptor), requested].into_iter().flatten() {
        if let Some(digest) = desc.digest {
            let face_num = desc.face.unwrap_or(0);
            if let Some(hint) = result.hints.iter().find(|h| h.digest == digest && h.face == face_num) {
                return match hint.class {
                    FamilyClass::Serif => "serif",
                    FamilyClass::Sans => "sans-serif",
                    FamilyClass::Monospace => "monospace",
                    FamilyClass::Handwriting => "cursive",
                    FamilyClass::Display => "fantasy",
                    FamilyClass::Symbol | FamilyClass::Emoji | FamilyClass::Unknown => "sans-serif",
                };
            }
        }
    }
    for desc in [requested, actual.map(|f| &f.descriptor)].into_iter().flatten() {
        if let Some(first) = desc.families.first() {
            let low = first.to_ascii_lowercase();
            if low.contains("mono") || low.contains("code") || low.contains("courier") {
                return "monospace";
            }
            if (low.contains("serif") && !low.contains("sans"))
                || low.contains("times")
                || low.contains("georgia")
                || low.contains("garamond")
                || low.contains("mincho")
            {
                return "serif";
            }
        }
    }
    "sans-serif"
}

fn font_family_value(
    story: &Story,
    result: &TextResult,
    face_idx: u64,
    actual: Option<&layer_core::authored::text::ActualFace>,
) -> String {
    let requested = story.fonts.get(face_idx as usize);
    let generic = generic_fallback_for(requested, actual, result);
    let generics = ["serif", "sans-serif", "monospace", "cursive", "fantasy", "system-ui"];
    let mut parts: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut has_generic = false;
    let mut push_families = |desc: &FontDescriptor, allow_generic: bool| {
        for fam in desc.families.iter() {
            let trimmed = fam.trim();
            if trimmed.is_empty() {
                continue;
            }
            let low = trimmed.to_ascii_lowercase();
            if seen.contains(&low) {
                continue;
            }
            if generics.contains(&low.as_str()) {
                if allow_generic {
                    has_generic = true;
                    seen.push(low.clone());
                    parts.push(low);
                }
            } else {
                seen.push(low);
                parts.push(escape_css_family(trimmed));
            }
        }
    };
    if let Some(req) = requested {
        push_families(req, true);
    }
    if let Some(act) = actual {
        push_families(&act.descriptor, false);
    }
    if !has_generic {
        parts.push(generic.into());
    }
    if parts.is_empty() {
        generic.into()
    } else {
        parts.join(", ")
    }
}

#[expect(clippy::too_many_arguments, reason = "Character style emission forwards output string, story, result, style, drawn face, optional size override, fallback paints, extra CSS and the words")]
fn write_char_style_attrs(
    out: &mut String,
    story: &Story,
    result: &TextResult,
    style: &CharStyle,
    actual_face: Option<&layer_core::authored::text::ActualFace>,
    size_override: Option<f64>,
    fallback_paints: Option<&[PaintEntry]>,
    extra_css: &[String],
    words: &str,
) {
    let CharStyle {
        face,
        size,
        paint,
        language,
        tracking,
        kerning,
        leading: _,
        baseline_shift: _,
        scale_x: _,
        scale_y: _,
        case,
        position,
        synthesis,
        decoration,
        orientation,
        features,
        axes,
        optical_size,
        overlap: _,
        emphasis: _,
        digits: _,
        underline_side,
        stand_in,
    } = style;

    let drawn_face = stand_in.as_ref().map_or(*face, |s| s.face);
    let fam = font_family_value(story, result, *face, actual_face);
    out.push_str(" font-family=\"");
    escape_xml_attr(out, &fam);
    out.push('"');
    let base_size = size.unwrap_or(16.0);
    let pos_kind = position.unwrap_or(TextPosition::Normal);
    let font_size = size_override.unwrap_or_else(|| {
        let (scale, _) = layer_text::metrics::position_adjustments(None, pos_kind, base_size);
        base_size * scale
    });
    let _ = write!(out, " font-size=\"{}\"", fmt_num(font_size));

    let desc = actual_face
        .map(|f| &f.descriptor)
        .or_else(|| story.fonts.get(drawn_face as usize));
    let (req_axes, req_synth) = stand_in.as_ref().map_or_else(
        || (axes.as_deref().unwrap_or_default(), synthesis.unwrap_or(0)),
        |s| (s.axes.as_ref(), s.synthesis),
    );
    let active_axes = (!req_axes.is_empty())
        .then_some(req_axes)
        .or_else(|| actual_face.map(|f| f.axes.as_ref()).filter(|a| !a.is_empty()));
    let synth = req_synth | actual_face.map_or(0, |f| f.synthesis);

    let mut weight = active_axes
        .and_then(|ax| ax.iter().find(|(tag, _)| tag.0 == *b"wght").map(|(_, v)| f64::from(*v)))
        .or_else(|| story.fonts.get(drawn_face as usize).and_then(|d| d.weight))
        .or_else(|| desc.and_then(|d| d.weight))
        .unwrap_or(400.0);
    if (synth & 1) != 0 {
        weight = weight.max(700.0);
    }
    if (weight - 400.0).abs() > 1.0 {
        let _ = write!(out, " font-weight=\"{}\"", fmt_num(weight));
    }
    match story
        .fonts
        .get(drawn_face as usize)
        .and_then(|d| d.slant)
        .or_else(|| desc.and_then(|d| d.slant))
    {
        Some(FontSlant::Italic) => out.push_str(" font-style=\"italic\""),
        Some(FontSlant::Oblique(deg)) => {
            let _ = write!(out, " font-style=\"oblique {}deg\"", fmt_num(deg));
        }
        _ if (synth & 2) != 0 => out.push_str(" font-style=\"italic\""),
        _ => {}
    }
    let mut letter_spacing = tracking.map_or(0.0, |tr| match tr.unit {
        LengthUnit::Px => tr.value,
        LengthUnit::Em | LengthUnit::Fraction => tr.value * base_size,
    });
    if (synth & 1) != 0 {
        if !is_joined_script(words) {
            letter_spacing += layer_text::bold::ADVANCE_EM * font_size;
            out.push_str(" data-capy-bold=\"wide\"");
        } else {
            out.push_str(" data-capy-bold=\"1\"");
        }
    }
    if letter_spacing.abs() > 1e-4 {
        let _ = write!(out, " letter-spacing=\"{}\"", fmt_num(letter_spacing));
    }
    if let Some(dec) = decoration {
        let mut decs = Vec::new();
        if (*dec & 1) != 0 {
            decs.push("underline");
        }
        if (*dec & 2) != 0 {
            decs.push("overline");
        }
        if (*dec & 4) != 0 {
            decs.push("line-through");
        }
        if !decs.is_empty() {
            let _ = write!(out, " text-decoration=\"{}\"", decs.join(" "));
        }
    }
    if let Some(lang) = language {
        out.push_str(" xml:lang=\"");
        escape_xml_attr(out, lang);
        out.push('"');
    }

    let mut css: Vec<String> = extra_css.to_vec();
    let stretch_pct = active_axes
        .and_then(|ax| ax.iter().find(|(tag, _)| tag.0 == *b"wdth").map(|(_, v)| f64::from(*v)))
        .or_else(|| {
            story
                .fonts
                .get(drawn_face as usize)
                .and_then(|d| d.width)
                .or_else(|| desc.and_then(|d| d.width))
                .map(|ratio| ratio * 100.0)
        });
    if let Some(pct) = stretch_pct
        && (pct - 100.0).abs() > 0.1
    {
        css.push(format!("font-stretch:{}%", fmt_num(pct)));
    }
    if let Some(k) = kerning {
        match k {
            Kerning::Metrics | Kerning::Optical => {}
            Kerning::Off => css.push("font-kerning:none".into()),
        }
    }
    let effective_case = stand_in.as_ref().and_then(|s| s.case).or(*case);
    if let Some(c) = effective_case {
        match c {
            TextCase::Normal => {}
            TextCase::Uppercase => css.push("text-transform:uppercase".into()),
            TextCase::Lowercase => css.push("text-transform:lowercase".into()),
            TextCase::Capitalize => css.push("text-transform:capitalize".into()),
            TextCase::SmallCaps => css.push("font-variant-caps:small-caps".into()),
        }
    }
    let merged_features: Vec<(Tag4, u32)> = {
        let mut out_feats = features.as_deref().unwrap_or_default().to_vec();
        if let Some(si) = stand_in {
            for &(tag, val) in si.features.iter() {
                if let Some(existing) = out_feats.iter_mut().find(|(t, _)| *t == tag) {
                    existing.1 = val;
                } else {
                    out_feats.push((tag, val));
                }
            }
        }
        out_feats
    };
    if !merged_features.is_empty() {
        let list: Vec<String> = merged_features
            .iter()
            .map(|&(tag, val)| format!("{} {val}", tag4_css(tag)))
            .collect();
        css.push(format!("font-feature-settings:{}", list.join(", ")));
    }
    if let Some(ax) = active_axes {
        let list: Vec<String> = ax
            .iter()
            .map(|&(tag, val)| format!("{} {}", tag4_css(tag), fmt_num(f64::from(val))))
            .collect();
        css.push(format!("font-variation-settings:{}", list.join(", ")));
    }
    if let Some(opt) = optical_size {
        match opt {
            OpticalSize::Auto => {}
            OpticalSize::FontDefault => css.push("font-optical-sizing:none".into()),
        }
    }
    if let Some(ori) = orientation {
        match ori {
            GlyphOrientation::Mixed => {}
            GlyphOrientation::Upright => css.push("text-orientation:upright".into()),
            GlyphOrientation::Sideways => css.push("text-orientation:sideways".into()),
        }
    }
    if let Some(side) = underline_side {
        match side {
            UnderlineSide::Auto => {}
            UnderlineSide::Left => css.push("text-underline-position:left".into()),
            UnderlineSide::Right => css.push("text-underline-position:right".into()),
        }
    }
    if !css.is_empty() {
        out.push_str(" style=\"");
        escape_xml_attr(out, &css.join(";"));
        out.push('"');
    }

    let paints = match paint {
        Some(s) => Some(s.entries.as_ref()),
        None => fallback_paints,
    };
    match paints {
        Some(entries) => {
            let mut fill_info = None;
            let mut stroke_info = None;
            let mut stroke_first = false;
            for entry in entries {
                match entry {
                    PaintEntry::Fill(f) => {
                        if let Some((hex, alpha)) = f.paint.rgb().and_then(srgb_hex_alpha) {
                            fill_info = Some((hex, alpha));
                        }
                    }
                    PaintEntry::Stroke(s) if s.width > 0.0 => {
                        if fill_info.is_none() {
                            stroke_first = true;
                        }
                        if let Some((hex, alpha)) = s.paint.rgb().and_then(srgb_hex_alpha) {
                            stroke_info = Some((s, hex, alpha));
                        }
                    }
                    PaintEntry::Stroke(_) | PaintEntry::Opaque(_) => {}
                }
            }
            match fill_info {
                Some((ref hex, alpha)) => {
                    let _ = write!(out, " fill=\"{hex}\"");
                    if alpha < 0.9999 {
                        let _ = write!(out, " fill-opacity=\"{}\"", fmt_opacity(alpha));
                    }
                }
                None => out.push_str(" fill=\"none\""),
            }
            if let Some((st, hex, alpha)) = stroke_info {
                let _ = write!(out, " stroke=\"{hex}\"");
                if alpha < 0.9999 {
                    let _ = write!(out, " stroke-opacity=\"{}\"", fmt_opacity(alpha));
                }
                let _ = write!(
                    out,
                    " stroke-width=\"{}\" stroke-linecap=\"{}\" stroke-linejoin=\"{}\"",
                    fmt_num(st.width),
                    cap_attr(st.cap),
                    join_attr(st.join),
                );
                if stroke_first && fill_info.is_some() {
                    out.push_str(" paint-order=\"stroke fill\"");
                }
            }
        }
        None => out.push_str(" fill=\"#000000\""),
    }
}

fn char_style_at(story: &Story, byte_offset: usize) -> Option<&CharStyle> {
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

fn run_slices_in_range(story: &Story, start: usize, end: usize) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    for &(len, style_idx) in story.runs.iter() {
        let run_end = cursor.saturating_add(len as usize);
        let lo = start.max(cursor);
        let hi = end.min(run_end);
        if lo < hi {
            out.push((lo, hi, style_idx as usize));
        }
        cursor = run_end;
    }
    if out.is_empty() && start < end {
        out.push((start, end, 0));
    }
    out
}

fn manual_upright_at(story: &Story, byte_offset: usize) -> Option<UprightMode> {
    for span in story.spans.iter() {
        if let SpanBody::Upright(u) = span.body {
            let s = span.range.start as usize;
            let e = span.range.end().unwrap_or(u64::MAX) as usize;
            if byte_offset >= s && byte_offset < e {
                return Some(u.mode);
            }
        }
    }
    None
}

fn is_combinable_punct(ch: char) -> bool {
    matches!(ch, '!' | '?' | '！' | '？')
}

fn fit_span_in(story: &Story, start: usize, end: usize) -> Option<(f64, Option<FitAdjust>)> {
    for span in story.spans.iter() {
        if let SpanBody::Fit(fit) = &span.body {
            let s = span.range.start as usize;
            let e = span.range.end().unwrap_or(u64::MAX) as usize;
            if start < e && s < end {
                return Some((fit.length, fit.adjust));
            }
        }
    }
    None
}

fn split_upright_subruns(
    story: &Story,
    lo: usize,
    hi: usize,
    writing: WritingMode,
) -> Vec<(usize, usize, Option<UprightMode>)> {
    if lo >= hi || story.text.get(lo..hi).is_none() {
        return Vec::new();
    }
    let mut manual_breaks = vec![lo, hi];
    for span in story.spans.iter() {
        if matches!(span.body, SpanBody::Upright(_)) {
            let s = (span.range.start as usize).clamp(lo, hi);
            let e = (span.range.end().unwrap_or(u64::MAX) as usize).clamp(lo, hi);
            manual_breaks.push(s);
            manual_breaks.push(e);
        }
    }
    manual_breaks.sort_unstable();
    manual_breaks.dedup();
    let mut out = Vec::new();
    for pair in manual_breaks.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if a >= b {
            continue;
        }
        if let Some(mode) = manual_upright_at(story, a) {
            out.push((a, b, Some(mode)));
            continue;
        }
        let auto = (writing != WritingMode::HorizontalTb)
            .then(|| paragraph_at(story, a).and_then(|(_, _, p)| p.upright_numbers))
            .flatten();
        let Some((max_digits, combine_pairs)) = auto.filter(|&(d, p)| d > 0 || p) else {
            out.push((a, b, None));
            continue;
        };
        let Some(slice) = story.text.get(a..b) else { continue };
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Kind { Other, Digit, Punct }
        let kind_of = |ch: char| {
            if ch.is_ascii_digit() {
                Kind::Digit
            } else if is_combinable_punct(ch) {
                Kind::Punct
            } else {
                Kind::Other
            }
        };
        let mut cursor = a;
        let mut chars = slice.char_indices().peekable();
        while let Some((off, ch)) = chars.next() {
            let k = kind_of(ch);
            let run_start = a + off;
            let mut count = 1usize;
            let mut run_end = run_start + ch.len_utf8();
            while let Some(&(next_off, next_ch)) = chars.peek() {
                if kind_of(next_ch) != k {
                    break;
                }
                chars.next();
                count += 1;
                run_end = a + next_off + next_ch.len_utf8();
            }
            let combine = match k {
                Kind::Digit => max_digits > 0 && count <= usize::from(max_digits),
                Kind::Punct => combine_pairs && count == 2,
                Kind::Other => false,
            };
            if combine {
                if cursor < run_start {
                    out.push((cursor, run_start, None));
                }
                out.push((run_start, run_end, Some(UprightMode::Combine)));
                cursor = run_end;
            }
        }
        if cursor < b {
            out.push((cursor, b, None));
        }
    }
    out
}

fn geometry_d_sync(geometry: &PathGeometry, transform: Affine64) -> String {
    let mut d = String::new();
    for subpath in geometry.subpaths() {
        if subpath.is_empty() {
            continue;
        }
        if !d.is_empty() {
            d.push(' ');
        }
        let first = transform.map(subpath.anchor(0).point());
        d.push('M');
        write_pt(&mut d, first);
        let seg_count = subpath.segment_count();
        if seg_count == 0 {
            d.push_str(" L");
            write_pt(&mut d, first);
            continue;
        }
        for i in 0..seg_count {
            let seg = subpath.segment(i).map(|p| transform.map(p));
            if seg.is_line() {
                if !(subpath.closed && i + 1 == seg_count) {
                    d.push_str(" L");
                    write_pt(&mut d, seg.to);
                }
            } else {
                d.push_str(" C");
                write_pt(&mut d, seg.control[0]);
                write_pt(&mut d, seg.control[1]);
                write_pt(&mut d, seg.to);
            }
        }
        if subpath.closed {
            d.push_str(" Z");
        }
    }
    d
}

fn outline_d_sync(out: &mut String, outline: &TextOutline, transform: Affine64) {
    for contour in outline.contours.iter() {
        if !out.is_empty() {
            out.push(' ');
        }
        let start = transform.map([f64::from(contour.start[0]), f64::from(contour.start[1])]);
        out.push('M');
        write_pt(out, start);
        for seg in contour.segments.iter() {
            match *seg {
                OutlineSegment::Line(to) => {
                    let p = transform.map([f64::from(to[0]), f64::from(to[1])]);
                    out.push_str(" L");
                    write_pt(out, p);
                }
                OutlineSegment::Cubic(c0, c1, to) => {
                    let p1 = transform.map([f64::from(c0[0]), f64::from(c0[1])]);
                    let p2 = transform.map([f64::from(c1[0]), f64::from(c1[1])]);
                    let p3 = transform.map([f64::from(to[0]), f64::from(to[1])]);
                    out.push_str(" C");
                    write_pt(out, p1);
                    write_pt(out, p2);
                    write_pt(out, p3);
                }
            }
        }
        out.push_str(" Z");
    }
}

fn rings_d_sync(rings: &[region::Ring]) -> String {
    let mut d = String::new();
    for ring in rings {
        if ring.points.len() < 3 {
            continue;
        }
        if !d.is_empty() {
            d.push(' ');
        }
        d.push('M');
        write_pt(&mut d, ring.points[0]);
        for &p in &ring.points[1..] {
            d.push_str(" L");
            write_pt(&mut d, p);
        }
        d.push_str(" Z");
    }
    d
}

fn encode_source_image_base64(image: &layer_core::authored::Image) -> Result<String, ColorFeatureError> {
    let mut png = Vec::new();
    layer_color::photo::write_png(&mut png, image.storage()).map_err(ColorFeatureError::from)?;
    Ok(crate::base64::encode(&png))
}

fn collect_area_path_d(object: &VectorObject, text: &TextItem, frame: &Frame) -> Option<String> {
    let regions = frame.regions.as_ref()?;
    let mut d = String::new();
    for region in regions.iter() {
        for operand in region.operands.iter() {
            match operand {
                Operand::Owned { geometry, transform, .. } => {
                    let part = geometry_d_sync(geometry, *transform);
                    if !part.is_empty() {
                        if !d.is_empty() {
                            d.push(' ');
                        }
                        d.push_str(&part);
                    }
                }
                Operand::Linked { link, part_key } => {
                    let Some(&target_id) = text.links.get(*link as usize) else { continue };
                    let Some(pos) = object.find(target_id) else { continue };
                    if let Some(Record::Path(path)) = object.record(pos) {
                        let geom = path
                            .balloon
                            .as_ref()
                            .and_then(|b| b.body(*part_key))
                            .and_then(|body| body.outline().ok().map(|(g, _)| g));
                        let part = match geom {
                            Some(g) => geometry_d_sync(&g, Affine64::default()),
                            None => geometry_d_sync(&path.geometry, Affine64::default()),
                        };
                        if !part.is_empty() {
                            if !d.is_empty() {
                                d.push(' ');
                            }
                            d.push_str(&part);
                        }
                    }
                }
            }
        }
    }
    (!d.is_empty()).then_some(d)
}

fn cluster_turn_degrees(story: &Story, result: &TextResult, cluster_idx: usize) -> f64 {
    let cluster = &result.clusters[cluster_idx];
    let c_start = cluster.source.base.start;
    let c_end = c_start.saturating_add(cluster.source.base.len);
    for span in story.spans.iter() {
        if let SpanBody::Treatment(tr) = &span.body
            && let Some(t) = tr.transform
            && t.turn.abs() > 1e-4
        {
            let s_end = span.range.start.saturating_add(span.range.len);
            if c_start < s_end && span.range.start < c_end {
                return t.turn.to_degrees();
            }
        }
    }
    0.0
}

fn cluster_treatment_offset(
    story: &Story,
    c_start: u64,
    c_end: u64,
    font_size: f64,
    tangent: [f64; 2],
) -> [f64; 2] {
    let mut mi = 0.0;
    let mut md = 0.0;
    for span in story.spans.iter() {
        if let SpanBody::Treatment(tr) = &span.body
            && let Some([li, ld]) = tr.offset
        {
            let s_end = span.range.start.saturating_add(span.range.len);
            if c_start < s_end && span.range.start < c_end {
                let resolve = |l: Length| match l.unit {
                    LengthUnit::Px => l.value,
                    LengthUnit::Em | LengthUnit::Fraction => l.value * font_size,
                };
                mi += resolve(li);
                md += resolve(ld);
            }
        }
    }
    [tangent[0] * mi - tangent[1] * md, tangent[1] * mi + tangent[0] * md]
}

fn cluster_placed_origin(story: &Story, result: &TextResult, ci: usize, tangent: [f64; 2]) -> [f64; 2] {
    let cl = &result.clusters[ci];
    let c_start = cl.source.base.start;
    let c_end = c_start.saturating_add(cl.source.base.len);
    let font_size = char_style_at(story, c_start as usize)
        .and_then(|s| s.size)
        .unwrap_or(16.0);
    let [dx, dy] = cluster_treatment_offset(story, c_start, c_end, font_size, tangent);
    [cl.origin[0] + dx, cl.origin[1] + dy]
}

fn cluster_explicitly_moved(story: &Story, c_start: u64, c_end: u64) -> bool {
    story.spans.iter().any(|span| {
        let s_end = span.range.start.saturating_add(span.range.len);
        if !(c_start < s_end && span.range.start < c_end) {
            return false;
        }
        match &span.body {
            SpanBody::Pen(p) => p.x.is_some() || p.y.is_some() || p.dx.is_some() || p.dy.is_some(),
            SpanBody::Treatment(tr) => tr.offset.is_some(),
            SpanBody::Pair(_) | SpanBody::Fit(_) | SpanBody::Upright(_) | SpanBody::Reading(_) => false,
        }
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RtlAnchor {
    Right,
    Center,
    Left,
}

fn rtl_anchor_for(story: &Story, f_start: usize, f_end: usize) -> RtlAnchor {
    let text_str = story.text.as_ref();
    let eff_align = if let Some((_, p_end, para)) = paragraph_at(story, f_start) {
        let is_last = f_end >= p_end
            || text_str
                .get(f_end..p_end)
                .is_some_and(|rest| rest.trim().is_empty());
        if para.alignment == Some(TextAlign::Justify) && is_last {
            para.last_line.unwrap_or(TextAlign::Start)
        } else {
            para.alignment.unwrap_or(TextAlign::Start)
        }
    } else {
        TextAlign::Start
    };
    match eff_align {
        TextAlign::Start | TextAlign::Right | TextAlign::Justify => RtlAnchor::Right,
        TextAlign::Center => RtlAnchor::Center,
        TextAlign::End | TextAlign::Left => RtlAnchor::Left,
    }
}

fn rtl_anchor_attrs(anchor: RtlAnchor) -> &'static str {
    match anchor {
        RtlAnchor::Right => " direction=\"rtl\" unicode-bidi=\"embed\" text-anchor=\"start\"",
        RtlAnchor::Center => " direction=\"rtl\" unicode-bidi=\"embed\" text-anchor=\"middle\"",
        RtlAnchor::Left => " direction=\"rtl\" unicode-bidi=\"embed\" text-anchor=\"end\"",
    }
}

fn rtl_anchor_x(anchor: RtlAnchor, min_x: f64, max_x: f64) -> f64 {
    match anchor {
        RtlAnchor::Right => max_x,
        RtlAnchor::Center => 0.5 * (min_x + max_x),
        RtlAnchor::Left => min_x,
    }
}

fn cluster_position_and_size(
    story: &Story,
    result: &TextResult,
    ci: usize,
    tangent: [f64; 2],
    writing: WritingMode,
) -> ([f64; 2], Option<f64>, bool) {
    let base = cluster_placed_origin(story, result, ci, tangent);
    let cl = &result.clusters[ci];
    let style = char_style_at(story, cl.source.base.start as usize);
    let pos_kind = style.and_then(|s| s.position).unwrap_or(TextPosition::Normal);
    let has_bshift = style.and_then(|s| s.baseline_shift).is_some();
    if pos_kind == TextPosition::Normal && !has_bshift {
        return (base, None, false);
    }
    let base_size = style.and_then(|s| s.size).unwrap_or(16.0);
    if let Some(inst) = result.playback.instances.iter().find(|i| {
        i.cluster == Some(ci as u64) && i.transform.0[2].hypot(i.transform.0[3]) > 1.0
    }) {
        let sy = inst.transform.0[2].hypot(inst.transform.0[3]);
        let pos = if writing == WritingMode::HorizontalTb {
            [base[0], inst.transform.0[5]]
        } else {
            [inst.transform.0[4], base[1]]
        };
        return (pos, Some(sy), true);
    }
    let (pos_scale, pos_shift) =
        layer_text::metrics::position_adjustments(None, pos_kind, base_size);
    let bshift = style.and_then(|s| s.baseline_shift).map_or(0.0, |l| match l.unit {
        LengthUnit::Px => l.value,
        LengthUnit::Em | LengthUnit::Fraction => l.value * base_size,
    });
    let total = bshift + pos_shift;
    let pos = [base[0] + tangent[1] * total, base[1] - tangent[0] * total];
    let size = (pos_kind != TextPosition::Normal).then_some(base_size * pos_scale);
    (pos, size, true)
}

fn split_face_subruns(result: &TextResult, lo: usize, hi: usize) -> Vec<(usize, usize, Option<u64>)> {
    if lo >= hi {
        return Vec::new();
    }
    let mut parts: Vec<(usize, usize, Option<u64>)> = result
        .clusters
        .iter()
        .filter(|c| c.source.aux.is_none())
        .filter_map(|c| {
            let cs = (c.source.base.start as usize).max(lo);
            let ce = (c.source.base.end().unwrap_or(u64::MAX) as usize).min(hi);
            (cs < ce).then_some((cs, ce, c.primary_face))
        })
        .collect();
    if parts.is_empty() {
        return vec![(lo, hi, None)];
    }
    parts.sort_by_key(|&(s, e, _)| (s, e));
    let mut out: Vec<(usize, usize, Option<u64>)> = Vec::new();
    let mut cursor = lo;
    for (cs, ce, face) in parts {
        if cs > cursor {
            let gap_face = out.last().map_or(face, |last| last.2);
            if out.last().is_some_and(|last| last.2 == gap_face && last.1 == cursor) {
                out.last_mut().unwrap().1 = cs;
            } else {
                out.push((cursor, cs, gap_face));
            }
        }
        let s = cs.max(cursor);
        if s < ce {
            if out.last().is_some_and(|last| last.2 == face && last.1 == s) {
                out.last_mut().unwrap().1 = ce;
            } else {
                out.push((s, ce, face));
            }
            cursor = ce;
        }
    }
    if cursor < hi {
        let tail_face = out.last().and_then(|last| last.2);
        if out.last().is_some_and(|last| last.2 == tail_face && last.1 == cursor) {
            out.last_mut().unwrap().1 = hi;
        } else {
            out.push((cursor, hi, tail_face));
        }
    }
    out
}

struct CombinedCellEmit {
    lo: usize,
    hi: usize,
    cx: f64,
    y_base: f64,
    compress_x: f64,
}

#[expect(clippy::too_many_arguments, reason = "Styled tspan emission forwards output buffer, story, result, style, drawn face, size override, fallback paint, text slice, fit and extra attributes")]
fn emit_styled_slice(
    out: &mut SvgBuffer<'_>,
    story: &Story,
    result: &TextResult,
    style: Option<&CharStyle>,
    actual_face: Option<&layer_core::authored::text::ActualFace>,
    size_override: Option<f64>,
    fallback_paints: Option<&[PaintEntry]>,
    slice: &str,
    fit: Option<(f64, Option<FitAdjust>)>,
    extra_attrs: &str,
) -> Result<(), ColorFeatureError> {
    let mut span = String::from("<tspan");
    span.push_str(extra_attrs);
    if let Some((len, adjust)) = fit {
        let _ = write!(span, " textLength=\"{}\"", fmt_num(len));
        if let Some(adj) = adjust {
            let val = match adj {
                FitAdjust::Spacing => "spacing",
                FitAdjust::Stretch => "spacingAndGlyphs",
            };
            let _ = write!(span, " lengthAdjust=\"{val}\"");
        }
    }
    if let Some(st) = style {
        write_char_style_attrs(
            &mut span,
            story,
            result,
            st,
            actual_face,
            size_override,
            fallback_paints,
            &[],
            slice,
        );
    }
    span.push('>');
    let mapped = apply_digit_style(slice, style.and_then(|s| s.digits));
    escape_xml_text(&mut span, &mapped);
    span.push_str("</tspan>");
    out.push_str(&span)
}

#[expect(clippy::too_many_arguments, reason = "Styled range emission forwards output buffer, story, result, byte range, writing mode, size override, fallback paints and optional single-span attrs")]
fn emit_styled_range(
    out: &mut SvgBuffer<'_>,
    story: &Story,
    result: &TextResult,
    range_lo: usize,
    range_hi: usize,
    writing: WritingMode,
    skip_combined: bool,
    size_override: Option<f64>,
    fallback_paints: Option<&[PaintEntry]>,
    extra_attrs: &str,
) -> Result<(), ColorFeatureError> {
    let text_str = story.text.as_ref();
    let mut parts = Vec::new();
    for (lo, hi, style_idx) in run_slices_in_range(story, range_lo, range_hi) {
        if skip_combined && writing != WritingMode::HorizontalTb {
            for (sub_lo, sub_hi, upright) in split_upright_subruns(story, lo, hi, writing) {
                if upright == Some(UprightMode::Combine) {
                    continue;
                }
                for (f_lo, f_hi, face_opt) in split_face_subruns(result, sub_lo, sub_hi) {
                    if text_str.get(f_lo..f_hi).is_some_and(|s| !s.is_empty()) {
                        parts.push((f_lo, f_hi, style_idx, face_opt));
                    }
                }
            }
        } else {
            for (f_lo, f_hi, face_opt) in split_face_subruns(result, lo, hi) {
                if text_str.get(f_lo..f_hi).is_some_and(|s| !s.is_empty()) {
                    parts.push((f_lo, f_hi, style_idx, face_opt));
                }
            }
        }
    }
    if parts.is_empty() {
        return Ok(());
    }
    if parts.len() == 1 || extra_attrs.is_empty() {
        for (f_lo, f_hi, style_idx, face_opt) in parts {
            let slice = &text_str[f_lo..f_hi];
            let fit = fit_span_in(story, f_lo, f_hi);
            let actual = face_opt.and_then(|i| result.faces.get(i as usize));
            emit_styled_slice(
                out,
                story,
                result,
                story.chars.get(style_idx),
                actual,
                size_override,
                fallback_paints,
                slice,
                fit,
                extra_attrs,
            )?;
        }
    } else {
        out.push_str(&format!("<tspan{extra_attrs}>"))?;
        for (f_lo, f_hi, style_idx, face_opt) in parts {
            let slice = &text_str[f_lo..f_hi];
            let fit = fit_span_in(story, f_lo, f_hi);
            let actual = face_opt.and_then(|i| result.faces.get(i as usize));
            emit_styled_slice(
                out,
                story,
                result,
                story.chars.get(style_idx),
                actual,
                size_override,
                fallback_paints,
                slice,
                fit,
                "",
            )?;
        }
        out.push_str("</tspan>")?;
    }
    Ok(())
}

#[expect(clippy::too_many_arguments, reason = "Live SVG text emission forwards output buffer, vector object, text item, story, frame, result, transform and id generator")]
fn emit_live_text(
    out: &mut SvgBuffer<'_>,
    object: &VectorObject,
    text: &TextItem,
    story: &Story,
    frame: &Frame,
    result: &TextResult,
    suffix_affine: Affine64,
    ids: &mut SvgIds,
) -> Result<(), ColorFeatureError> {
    let total_tx = suffix_affine;
    let emoji_clusters = emoji_cluster_set(result);
    struct EmojiGroupEmit<'a> {
        cluster: Option<usize>,
        shapes: Vec<(&'a [CoverageRef], &'a [PaintEntry])>,
        images: Vec<(u64, Affine64)>,
    }
    let mut emoji_groups: Vec<EmojiGroupEmit<'_>> = Vec::new();
    let push_emoji_group = |groups: &mut Vec<EmojiGroupEmit<'_>>, cl: Option<usize>| -> usize {
        if let Some(pos) = groups.iter().position(|g| g.cluster == cl) {
            pos
        } else {
            let pos = groups.len();
            groups.push(EmojiGroupEmit { cluster: cl, shapes: Vec::new(), images: Vec::new() });
            pos
        }
    };
    for draw in result.playback.ink.iter() {
        match draw {
            ResultDraw::Image { media_key, transform, cluster, .. } => {
                let idx = push_emoji_group(&mut emoji_groups, cluster.map(|c| c as usize));
                emoji_groups[idx].images.push((*media_key, *transform));
            }
            ResultDraw::Shape { coverage, paints }
                if draw_is_emoji_only(result, coverage, &emoji_clusters) =>
            {
                let cl = coverage.iter().find_map(|cov| match cov {
                    CoverageRef::Instance(ii) => {
                        result.playback.instances.get(*ii as usize)?.cluster.map(|c| c as usize)
                    }
                    CoverageRef::Image(_) => None,
                });
                let idx = push_emoji_group(&mut emoji_groups, cl);
                emoji_groups[idx].shapes.push((coverage.as_ref(), paints.entries.as_ref()));
            }
            ResultDraw::Shape { .. } | ResultDraw::Group { .. } => {}
        }
    }
    emoji_groups.sort_by_key(|g| {
        g.cluster
            .and_then(|ci| result.clusters.get(ci))
            .map_or(u64::MAX, |c| c.source.base.start)
    });
    let fallback_paints = result.playback.ink.iter().find_map(|draw| match draw {
        ResultDraw::Shape { coverage, paints }
            if !draw_is_emoji_only(result, coverage, &emoji_clusters) =>
        {
            Some(paints.entries.as_ref())
        }
        ResultDraw::Shape { .. } | ResultDraw::Image { .. } | ResultDraw::Group { .. } => None,
    });

    let mut defs = String::new();
    let mut styles = Vec::new();
    let mut frame_attr: Option<&'static str> = None;
    let mut path_id: Option<String> = None;

    match frame.kind {
        FrameKind::Box => {
            if let Some([w, h]) = frame.size {
                let area_id = ids.next_id("area");
                let _ = writeln!(
                    defs,
                    "<rect id=\"{area_id}\" x=\"0\" y=\"0\" width=\"{}\" height=\"{}\"/>",
                    fmt_num(w),
                    fmt_num(h),
                );
                styles.push(format!("shape-inside:url(#{area_id})"));
                frame_attr = Some("box");
            }
        }
        FrameKind::Area => {
            if let Some(area_d) = collect_area_path_d(object, text, frame) {
                let area_id = ids.next_id("area");
                let _ = writeln!(defs, "<path id=\"{area_id}\" d=\"{area_d}\"/>");
                styles.push(format!("shape-inside:url(#{area_id})"));
                frame_attr = Some("area");
            }
        }
        FrameKind::Path => {
            if let Some(curve) = &frame.curve {
                let pid = ids.next_id("path");
                let d = geometry_d_sync(curve, Affine64::default());
                let _ = writeln!(defs, "<path id=\"{pid}\" d=\"{d}\"/>");
                path_id = Some(pid);
            }
        }
        FrameKind::Point => {}
    }

    if !defs.is_empty() {
        out.push_str("<defs>\n")?;
        out.push_str(&defs)?;
        out.push_str("</defs>\n")?;
    }

    let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
    let root_rtl = paragraph_is_rtl(story, 0);
    let text_str = story.text.as_ref();
    let consumed_start = (result.consumed.start as usize).min(text_str.len());
    let consumed_end = result
        .consumed
        .end()
        .unwrap_or(text_str.len() as u64)
        .min(text_str.len() as u64) as usize;

    let mut combined_cells: Vec<CombinedCellEmit> = Vec::new();
    let mut combined_clusters: HashSet<usize> = HashSet::new();
    if writing != WritingMode::HorizontalTb && path_id.is_none() && !result.fragments.is_empty() {
        for (frag_idx, frag) in result.fragments.iter().enumerate() {
            if frag.source.aux.is_some() {
                continue;
            }
            let f_start = (frag.source.base.start as usize).min(text_str.len());
            let f_end = frag
                .source
                .base
                .end()
                .unwrap_or(text_str.len() as u64)
                .min(text_str.len() as u64) as usize;
            let frag_clusters: Vec<usize> = result
                .clusters
                .iter()
                .enumerate()
                .filter(|(_, c)| c.fragment == frag_idx as u64 && c.source.aux.is_none())
                .map(|(ci, _)| ci)
                .collect();
            let line_start = frag_clusters
                .first()
                .map(|&ci| result.clusters[ci].origin)
                .unwrap_or(frag.origin);
            for (sub_lo, sub_hi, upright) in split_upright_subruns(story, f_start, f_end, writing) {
                if upright != Some(UprightMode::Combine) || sub_lo >= sub_hi {
                    continue;
                }
                let matching: Vec<usize> = frag_clusters
                    .iter()
                    .copied()
                    .filter(|&ci| {
                        let b = result.clusters[ci].source.base;
                        let cs = b.start as usize;
                        let ce = b.end().unwrap_or(u64::MAX) as usize;
                        cs >= sub_lo && ce <= sub_hi
                    })
                    .collect();
                let font_size = char_style_at(story, sub_lo)
                    .and_then(|s| s.size)
                    .unwrap_or(16.0);
                let (cx, y_base, compress_x) = if let Some(&ci) = matching.first() {
                    for &m in &matching {
                        combined_clusters.insert(m);
                    }
                    let placed = cluster_placed_origin(story, result, ci, frag.tangent);
                    if let Some(inst) = result.playback.instances.iter().find(|i| {
                        i.cluster == Some(ci as u64) && i.transform.0[3].abs() > 1.0
                    }) {
                        let sy = inst.transform.0[3].abs();
                        let sx = inst.transform.0[0].abs();
                        let comp = if sx < sy * 0.999 {
                            (sx / sy).clamp(0.25, 1.0)
                        } else {
                            1.0
                        };
                        (placed[0], inst.transform.0[5], comp)
                    } else {
                        (placed[0], placed[1] + font_size * 0.8, 1.0)
                    }
                } else {
                    (line_start[0], line_start[1] + font_size * 0.8, 1.0)
                };
                combined_cells.push(CombinedCellEmit {
                    lo: sub_lo,
                    hi: sub_hi,
                    cx,
                    y_base,
                    compress_x,
                });
            }
        }
    }

    let wrap_group = !combined_cells.is_empty() || !emoji_groups.is_empty();
    if wrap_group {
        let mut g_open = String::from("<g");
        write_matrix_attr(&mut g_open, total_tx);
        g_open.push_str(">\n");
        out.push_str(&g_open)?;
    }

    let mut open = String::from("<text");
    if !wrap_group {
        write_matrix_attr(&mut open, total_tx);
    }
    if let Some(kind) = frame_attr {
        let _ = write!(open, " data-capy-frame=\"{kind}\"");
    }
    match writing {
        WritingMode::HorizontalTb => {}
        WritingMode::VerticalRl => {
            open.push_str(" writing-mode=\"vertical-rl\"");
            styles.push("writing-mode:vertical-rl".into());
        }
        WritingMode::VerticalLr => {
            open.push_str(" writing-mode=\"vertical-lr\"");
            styles.push("writing-mode:vertical-lr".into());
        }
    }
    let all_rtl = {
        let bounds = layer_text::analyze::story_paragraph_bounds(text_str);
        !bounds.is_empty() && bounds.iter().all(|&(s, _)| paragraph_is_rtl(story, s))
    };
    if all_rtl || (root_rtl && path_id.is_some()) {
        open.push_str(" direction=\"rtl\" unicode-bidi=\"embed\"");
    }
    if let Some(para) = story.paragraphs.first() {
        if let Some(align) = para.alignment {
            let anchor = match align {
                TextAlign::Center => Some("middle"),
                TextAlign::End | TextAlign::Right => Some("end"),
                _ => None,
            };
            if let Some(anchor) = anchor && path_id.is_some() {
                let _ = write!(open, " text-anchor=\"{anchor}\"");
            }
            if frame_attr.is_some() {
                let css_align = match align {
                    TextAlign::Start => None,
                    TextAlign::End => Some("end"),
                    TextAlign::Left => Some("left"),
                    TextAlign::Right => Some("right"),
                    TextAlign::Center => Some("center"),
                    TextAlign::Justify => Some("justify"),
                };
                if let Some(css_align) = css_align {
                    styles.push(format!("text-align:{css_align}"));
                }
            }
        }
        if frame_attr.is_some()
            && let Some(last) = para.last_line
        {
            let css_last = match last {
                TextAlign::Start => Some("start"),
                TextAlign::End => Some("end"),
                TextAlign::Left => Some("left"),
                TextAlign::Right => Some("right"),
                TextAlign::Center => Some("center"),
                TextAlign::Justify => Some("justify"),
            };
            if let Some(css_last) = css_last {
                styles.push(format!("text-align-last:{css_last}"));
            }
        }
    }
    open.push_str(" xml:space=\"preserve\"");
    if !styles.is_empty() {
        open.push_str(" style=\"");
        escape_xml_attr(&mut open, &styles.join(";"));
        open.push('"');
    }
    open.push('>');
    out.push_str(&open)?;

    if let Some(pid) = path_id {
        let mut tp = format!("<textPath href=\"#{pid}\"");
        if let Some(Length { unit, value }) = frame.start {
            match unit {
                LengthUnit::Fraction => {
                    let _ = write!(tp, " startOffset=\"{}%\"", fmt_num(value * 100.0));
                }
                LengthUnit::Px | LengthUnit::Em => {
                    let _ = write!(tp, " startOffset=\"{}\"", fmt_num(value));
                }
            }
        }
        if frame.path_flags.is_some_and(|f| (f & 1) != 0) {
            tp.push_str(" side=\"right\"");
        }
        if let Some(pa) = frame.path_align {
            match pa {
                PathAlign::Center => tp.push_str(" dominant-baseline=\"central\""),
                PathAlign::Ascender => tp.push_str(" dominant-baseline=\"hanging\""),
                PathAlign::Descender => tp.push_str(" dominant-baseline=\"text-bottom\""),
                PathAlign::Baseline => {}
            }
        }
        tp.push('>');
        out.push_str(&tp)?;
        emit_styled_range(out, story, result, consumed_start, consumed_end, writing, false, None, fallback_paints, "")?;
        out.push_str("</textPath>")?;
    } else if !result.fragments.is_empty() {
        for (frag_idx, frag) in result.fragments.iter().enumerate() {
            if frag.source.aux.is_some() {
                continue;
            }
            let f_start = (frag.source.base.start as usize).min(text_str.len());
            let f_end = frag
                .source
                .base
                .end()
                .unwrap_or(text_str.len() as u64)
                .min(text_str.len() as u64) as usize;
            let frag_text = text_str.get(f_start..f_end).unwrap_or("");
            let line_rtl = paragraph_is_rtl(story, f_start);
            let rtl_anchor = rtl_anchor_for(story, f_start, f_end);
            let joined = is_joined_script(frag_text);

            let visual_clusters: Vec<usize> = result
                .clusters
                .iter()
                .enumerate()
                .filter(|(_, c)| c.fragment == frag_idx as u64 && c.source.aux.is_none())
                .map(|(ci, _)| ci)
                .collect();

            let line_start = visual_clusters
                .first()
                .map(|&ci| result.clusters[ci].origin)
                .unwrap_or(frag.origin);

            let line_justified = if let Some((_, p_end, para)) = paragraph_at(story, f_start) {
                let is_last_of_para = f_end >= p_end
                    || text_str
                        .get(f_end..p_end)
                        .is_some_and(|rest| rest.trim().is_empty());
                para.alignment == Some(TextAlign::Justify)
                    && (!is_last_of_para || para.last_line == Some(TextAlign::Justify))
            } else {
                false
            };

            let mut moved_clusters: HashSet<usize> = HashSet::new();
            for (vpos, &ci) in visual_clusters.iter().enumerate() {
                let cl = &result.clusters[ci];
                let c_start = cl.source.base.start;
                let c_end = c_start.saturating_add(cl.source.base.len);
                if cluster_explicitly_moved(story, c_start, c_end) {
                    moved_clusters.insert(ci);
                } else if joined {
                    let cross_off = if writing == WritingMode::HorizontalTb {
                        (cl.origin[1] - line_start[1]).abs()
                    } else {
                        (cl.origin[0] - line_start[0]).abs()
                    };
                    if cross_off > 0.25 {
                        moved_clusters.insert(ci);
                    }
                } else if vpos > 0 {
                    let prev = &result.clusters[visual_clusters[vpos - 1]];
                    let exp_x = prev.origin[0] + prev.advance[0];
                    let exp_y = prev.origin[1] + prev.advance[1];
                    if (cl.origin[0] - exp_x).abs() > 0.25 || (cl.origin[1] - exp_y).abs() > 0.25 {
                        moved_clusters.insert(ci);
                    }
                }
            }

            let has_emoji_on_line = visual_clusters
                .iter()
                .any(|&ci| emoji_clusters.contains(&(ci as u64)));
            let has_combined_on_line = visual_clusters
                .iter()
                .any(|&ci| combined_clusters.contains(&ci));

            let mut logical_clusters: Vec<usize> = visual_clusters
                .iter()
                .copied()
                .filter(|&ci| !emoji_clusters.contains(&(ci as u64)) && !combined_clusters.contains(&ci))
                .collect();
            logical_clusters.sort_by_key(|&ci| {
                let b = result.clusters[ci].source.base;
                (b.start, b.len)
            });

            let mut has_turn = false;
            let mut has_shift = false;
            let mut all_single_char = !logical_clusters.is_empty();
            let mut xs = Vec::new();
            let mut ys = Vec::new();
            let mut rots = Vec::new();
            for &ci in &logical_clusters {
                let cl = &result.clusters[ci];
                let deg = cluster_turn_degrees(story, result, ci);
                if deg.abs() > 0.05 {
                    has_turn = true;
                }
                let cs = (cl.source.base.start as usize).min(text_str.len());
                let ce = cl
                    .source
                    .base
                    .end()
                    .unwrap_or(text_str.len() as u64)
                    .min(text_str.len() as u64) as usize;
                let char_count = text_str.get(cs..ce).map_or(0, |s| s.chars().count());
                if char_count != 1 {
                    all_single_char = false;
                }
                let (pos, _, shifted) =
                    cluster_position_and_size(story, result, ci, frag.tangent, writing);
                if shifted {
                    has_shift = true;
                }
                xs.push(fmt_num(pos[0]));
                ys.push(fmt_num(pos[1]));
                rots.push(fmt_num(deg));
            }

            let rtl_attrs = if line_rtl {
                rtl_anchor_attrs(rtl_anchor)
            } else {
                ""
            };
            let need_chunks = has_emoji_on_line
                || has_combined_on_line
                || has_shift
                || line_justified
                || (line_rtl && (!moved_clusters.is_empty() || has_turn))
                || (joined && (!moved_clusters.is_empty() || has_turn))
                || (!all_single_char && (!moved_clusters.is_empty() || has_turn));

            if need_chunks {
                let mut line = String::from("<tspan");
                line.push_str(rtl_attrs);
                line.push('>');
                out.push_str(&line)?;

                let mut chunks: Vec<Vec<usize>> = Vec::new();
                for &ci in &logical_clusters {
                    let cl = &result.clusters[ci];
                    let cs = (cl.source.base.start as usize).min(text_str.len());
                    let deg = cluster_turn_degrees(story, result, ci);
                    let (cur_pos, cur_sz, _) =
                        cluster_position_and_size(story, result, ci, frag.tangent, writing);
                    let cur_moved = moved_clusters.contains(&ci);
                    let cur_turned = deg.abs() > 0.05;
                    let can_merge = !cur_moved
                        && !cur_turned
                        && (joined || moved_clusters.is_empty())
                        && chunks.last().is_some_and(|prev_chunk| {
                            let &prev_ci = prev_chunk.last().unwrap();
                            let prev_cl = &result.clusters[prev_ci];
                            let prev_cs = (prev_cl.source.base.start as usize).min(text_str.len());
                            let prev_ce = prev_cl
                                .source
                                .base
                                .end()
                                .unwrap_or(text_str.len() as u64)
                                .min(text_str.len() as u64) as usize;
                            let prev_deg = cluster_turn_degrees(story, result, prev_ci);
                            let (prev_pos, prev_sz, _) = cluster_position_and_size(
                                story,
                                result,
                                prev_ci,
                                frag.tangent,
                                writing,
                            );
                            let same_cross = if writing == WritingMode::HorizontalTb {
                                (cur_pos[1] - prev_pos[1]).abs() <= 0.05
                            } else {
                                (cur_pos[0] - prev_pos[0]).abs() <= 0.05
                            };
                            let same_sz = match (cur_sz, prev_sz) {
                                (Some(a), Some(b)) => (a - b).abs() <= 0.05,
                                (None, None) => true,
                                _ => false,
                            };
                            let prev_is_space = line_justified
                                && text_str
                                    .get(prev_cs..prev_ce)
                                    .is_some_and(|s| s.chars().all(char::is_whitespace));
                            !prev_is_space
                                && same_cross
                                && same_sz
                                && prev_ce == cs
                                && !moved_clusters.contains(&prev_ci)
                                && prev_deg.abs() <= 0.05
                        });
                    if can_merge {
                        chunks.last_mut().unwrap().push(ci);
                    } else {
                        chunks.push(vec![ci]);
                    }
                }

                for chunk in chunks {
                    let first_cl = &result.clusters[chunk[0]];
                    let last_cl = &result.clusters[*chunk.last().unwrap()];
                    let c_lo = (first_cl.source.base.start as usize).min(text_str.len());
                    let c_hi = last_cl
                        .source
                        .base
                        .end()
                        .unwrap_or(text_str.len() as u64)
                        .min(text_str.len() as u64) as usize;
                    if c_lo >= c_hi {
                        continue;
                    }
                    let (first_pos, chunk_size_override, _) =
                        cluster_position_and_size(story, result, chunk[0], frag.tangent, writing);
                    let (cx, cy) = if writing == WritingMode::HorizontalTb {
                        let min_x = chunk
                            .iter()
                            .map(|&ci| {
                                cluster_position_and_size(story, result, ci, frag.tangent, writing)
                                    .0[0]
                            })
                            .fold(f64::INFINITY, f64::min);
                        let max_x = chunk
                            .iter()
                            .map(|&ci| {
                                let p = cluster_position_and_size(
                                    story,
                                    result,
                                    ci,
                                    frag.tangent,
                                    writing,
                                )
                                .0;
                                p[0] + result.clusters[ci].advance[0]
                            })
                            .fold(f64::NEG_INFINITY, f64::max);
                        let x = if line_rtl {
                            rtl_anchor_x(rtl_anchor, min_x, max_x)
                        } else {
                            min_x
                        };
                        (x, first_pos[1])
                    } else {
                        let min_y = chunk
                            .iter()
                            .map(|&ci| {
                                cluster_position_and_size(story, result, ci, frag.tangent, writing)
                                    .0[1]
                            })
                            .fold(f64::INFINITY, f64::min);
                        (first_pos[0], min_y)
                    };
                    let deg = if chunk.len() == 1 {
                        cluster_turn_degrees(story, result, chunk[0])
                    } else {
                        0.0
                    };
                    let mut extra = format!(" x=\"{}\" y=\"{}\"", fmt_num(cx), fmt_num(cy));
                    if deg.abs() > 0.05 {
                        let _ = write!(extra, " rotate=\"{}\"", fmt_num(deg));
                    }
                    emit_styled_range(out, story, result, c_lo, c_hi, writing, true, chunk_size_override, fallback_paints, &extra)?;
                }
                out.push_str("</tspan>")?;
            } else if !moved_clusters.is_empty() || has_turn {
                let mut line = format!("<tspan x=\"{}\" y=\"{}\"", xs.join(" "), ys.join(" "));
                if has_turn {
                    let _ = write!(line, " rotate=\"{}\"", rots.join(" "));
                }
                line.push_str(rtl_attrs);
                line.push('>');
                out.push_str(&line)?;
                let mut merged: Vec<(usize, usize, Option<&CharStyle>, Option<u64>)> = Vec::new();
                for &ci in &logical_clusters {
                    let cl = &result.clusters[ci];
                    let cs = (cl.source.base.start as usize).min(text_str.len());
                    let ce = cl
                        .source
                        .base
                        .end()
                        .unwrap_or(text_str.len() as u64)
                        .min(text_str.len() as u64) as usize;
                    if cs >= ce {
                        continue;
                    }
                    let st = char_style_at(story, cs);
                    if merged
                        .last()
                        .is_some_and(|last| last.1 == cs && last.2 == st && last.3 == cl.primary_face)
                    {
                        merged.last_mut().unwrap().1 = ce;
                    } else {
                        merged.push((cs, ce, st, cl.primary_face));
                    }
                }
                for (cs, ce, st, face_opt) in merged {
                    let actual = face_opt.and_then(|i| result.faces.get(i as usize));
                    for (sub_lo, sub_hi, upright) in split_upright_subruns(story, cs, ce, writing) {
                        if writing != WritingMode::HorizontalTb
                            && upright == Some(UprightMode::Combine)
                        {
                            continue;
                        }
                        let Some(slice) = text_str.get(sub_lo..sub_hi) else { continue };
                        let fit = fit_span_in(story, sub_lo, sub_hi);
                        emit_styled_slice(
                            out,
                            story,
                            result,
                            st,
                            actual,
                            None,
                            fallback_paints,
                            slice,
                            fit,
                            "",
                        )?;
                    }
                }
                out.push_str("</tspan>")?;
            } else {
                let mut emit_end = f_end;
                let mut trim_end = f_end;
                if let Some(slice) = text_str.get(f_start..f_end) {
                    let trimmed = slice.trim_end_matches(['\n', '\r']);
                    emit_end = f_start + trimmed.len();
                    trim_end = emit_end;
                    if f_end < text_str.len() && !slice.ends_with('\n') && !slice.ends_with('\r') {
                        trim_end = f_start + trimmed.trim_end_matches(' ').len();
                    }
                }
                let line_x = if line_rtl && writing == WritingMode::HorizontalTb {
                    let mut min_x = f64::INFINITY;
                    let mut max_x = f64::NEG_INFINITY;
                    for &ci in &visual_clusters {
                        let cl = &result.clusters[ci];
                        if (cl.source.base.start as usize) < trim_end {
                            min_x = min_x.min(cl.origin[0]);
                            max_x = max_x.max(cl.origin[0] + cl.advance[0]);
                        }
                    }
                    if min_x.is_finite() && max_x.is_finite() {
                        rtl_anchor_x(rtl_anchor, min_x, max_x)
                    } else {
                        line_start[0]
                    }
                } else {
                    line_start[0]
                };
                let line = format!(
                    "<tspan x=\"{}\" y=\"{}\"{rtl_attrs}>",
                    fmt_num(line_x),
                    fmt_num(line_start[1]),
                );
                out.push_str(&line)?;
                emit_styled_range(out, story, result, f_start, emit_end, writing, true, None, fallback_paints, "")?;
                out.push_str("</tspan>")?;
            }
        }
    } else if consumed_start < consumed_end {
        emit_styled_range(out, story, result, consumed_start, consumed_end, writing, false, None, fallback_paints, "")?;
    }
    out.push_str("</text>\n")?;

    for cell in combined_cells {
        let mut cell_open = String::from("<text");
        if cell.compress_x < 0.999 {
            let _ = write!(
                cell_open,
                " transform=\"translate({},{}) scale({},1)\"",
                fmt_num(cell.cx),
                fmt_num(cell.y_base),
                fmt_num(cell.compress_x),
            );
        } else {
            let _ = write!(
                cell_open,
                " x=\"{}\" y=\"{}\"",
                fmt_num(cell.cx),
                fmt_num(cell.y_base),
            );
        }
        if let Some(digits) = text_str.get(cell.lo..cell.hi) {
            let offset = cell.lo.saturating_sub(consumed_start);
            let _ = write!(cell_open, " data-capy-upright=\"{offset}:");
            escape_xml_attr(&mut cell_open, digits);
            cell_open.push('"');
        }
        cell_open.push_str(" text-anchor=\"middle\" xml:space=\"preserve\">");
        out.push_str(&cell_open)?;
        emit_styled_range(out, story, result, cell.lo, cell.hi, WritingMode::HorizontalTb, false, None, fallback_paints, "")?;
        out.push_str("</text>\n")?;
    }

    let emoji_tx = if wrap_group { Affine64::default() } else { total_tx };
    for eg in emoji_groups {
        let mark_attr = eg
            .cluster
            .and_then(|ci| result.clusters.get(ci))
            .and_then(|cl| {
                let s = (cl.source.base.start as usize).min(text_str.len());
                let e = cl.source.base.end()?.min(text_str.len() as u64) as usize;
                let grapheme = text_str.get(s..e).filter(|g| !g.is_empty())?;
                Some((s.saturating_sub(consumed_start), grapheme))
            });
        if let Some((offset, grapheme)) = mark_attr {
            let mut g_open = format!("<g data-capy-emoji=\"{offset}:");
            escape_xml_attr(&mut g_open, grapheme);
            g_open.push_str("\">\n");
            out.push_str(&g_open)?;
        }
        for (coverage, paints) in eg.shapes {
            let mut d = String::new();
            let mut rule = FillRule::NonZero;
            for cov in coverage {
                if let CoverageRef::Instance(ii) = cov
                    && let Some(inst) = result.playback.instances.get(*ii as usize)
                    && let Some(outline) = result.playback.outlines.get(inst.outline as usize)
                {
                    rule = outline.rule;
                    outline_d_sync(&mut d, outline, emoji_tx.compose(inst.transform));
                }
            }
            if d.is_empty() {
                continue;
            }
            for entry in paints {
                if let PaintEntry::Fill(fill) = entry {
                    let paint_ref = match &fill.paint {
                        Paint::Color { color, .. } => srgb_hex_alpha(*color),
                        Paint::Gradient { gradient, .. } => {
                            let gid = emit_gradient_def(out, gradient, None, emoji_tx, ids)?;
                            Some((format!("url(#{gid})"), 1.0))
                        }
                        Paint::Opaque(_) => None,
                    };
                    if let Some((paint_val, alpha)) = paint_ref {
                        let mut elem = format!("<path d=\"{d}\" fill=\"{paint_val}\"");
                        if alpha < 0.9999 {
                            let _ = write!(elem, " fill-opacity=\"{}\"", fmt_opacity(alpha));
                        }
                        let _ = writeln!(elem, " fill-rule=\"{}\" stroke=\"none\"/>", fill_rule_attr(rule));
                        out.push_str(&elem)?;
                    }
                }
            }
        }
        for (media_key, transform) in eg.images {
            let Some(&slot) = text.media.get(media_key as usize) else { continue };
            let Some(Slot::Image(img)) = object.slots().get(slot) else { continue };
            let b64 = encode_source_image_base64(img)?;
            let img_tx = emoji_tx.compose(transform);
            let [w, h] = img.extent;
            let mut elem = format!("<image x=\"0\" y=\"0\" width=\"{w}\" height=\"{h}\"");
            write_matrix_attr(&mut elem, img_tx);
            elem.push_str(" preserveAspectRatio=\"none\" href=\"data:image/png;base64,");
            out.push_str(&elem)?;
            out.push_str(&b64)?;
            out.push_str("\"/>\n")?;
        }
        if mark_attr.is_some() {
            out.push_str("</g>\n")?;
        }
    }

    if wrap_group {
        out.push_str("</g>\n")?;
    }
    Ok(())
}

fn try_exact_bezier_d(plan: &DrawPlan, mask: MaskId, aff: Affine64) -> Option<(String, FillRule)> {
    match plan.mask(mask) {
        Mask::Path { geometry, rule } => Some((geometry_d_sync(geometry, aff), *rule)),
        Mask::Instance { playback, index } => {
            let inst = playback.get().instances.get(*index as usize)?;
            let outline = playback.get().outlines.get(inst.outline as usize)?;
            let mut d = String::new();
            outline_d_sync(&mut d, outline, aff.compose(inst.transform));
            Some((d, outline.rule))
        }
        Mask::Union(range) => {
            let members = plan.union_members(range.clone());
            let mut d = String::new();
            let mut common_rule: Option<FillRule> = None;
            for &mid in members {
                let (part, rule) = try_exact_bezier_d(plan, mid, aff)?;
                if let Some(prev) = common_rule && prev != rule {
                    return None;
                }
                common_rule = Some(rule);
                if !part.is_empty() {
                    if !d.is_empty() {
                        d.push(' ');
                    }
                    d.push_str(&part);
                }
            }
            Some((d, common_rule.unwrap_or(FillRule::NonZero)))
        }
        _ => None,
    }
}

fn gradient_box_affine(box_mode: GradientBox, bounds: Option<[f64; 4]>) -> Affine64 {
    if box_mode == GradientBox::Absolute {
        return Affine64::default();
    }
    match bounds {
        Some([x0, y0, x1, y1]) if x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite() => {
            let w = if x1 > x0 { x1 - x0 } else { 1.0 };
            let h = if y1 > y0 { y1 - y0 } else { 1.0 };
            Affine64([w, 0.0, 0.0, h, x0, y0])
        }
        _ => Affine64::default(),
    }
}

fn emit_gradient_def(
    out: &mut SvgBuffer<'_>,
    gradient: &Gradient,
    box_bounds: Option<[f64; 4]>,
    suffix_affine: Affine64,
    ids: &mut SvgIds,
) -> Result<String, ColorFeatureError> {
    let gid = ids.next_id("grad");
    let grad_tx = suffix_affine
        .compose(gradient_box_affine(gradient.box_mode, box_bounds))
        .compose(gradient.transform);
    let spread = match gradient.spread {
        GradientSpread::Pad => "pad",
        GradientSpread::Repeat => "repeat",
        GradientSpread::Reflect => "reflect",
    };
    let interp = match gradient.mix {
        GradientMix::Srgb => "sRGB",
        GradientMix::Linear => "linearRGB",
    };
    let mut def = String::from("<defs>\n");
    match gradient.kind {
        GradientKind::Linear { start, end } => {
            let _ = write!(
                def,
                "<linearGradient id=\"{gid}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" spreadMethod=\"{spread}\" color-interpolation=\"{interp}\"",
                fmt_num(start[0]),
                fmt_num(start[1]),
                fmt_num(end[0]),
                fmt_num(end[1]),
            );
        }
        GradientKind::Radial { center0, radius0, center1, radius1 } => {
            let _ = write!(
                def,
                "<radialGradient id=\"{gid}\" gradientUnits=\"userSpaceOnUse\" fx=\"{}\" fy=\"{}\" fr=\"{}\" cx=\"{}\" cy=\"{}\" r=\"{}\" spreadMethod=\"{spread}\" color-interpolation=\"{interp}\"",
                fmt_num(center0[0]),
                fmt_num(center0[1]),
                fmt_num(radius0.max(0.0)),
                fmt_num(center1[0]),
                fmt_num(center1[1]),
                fmt_num(radius1.max(0.0)),
            );
        }
    }
    if !grad_tx.is_identity() {
        let [a, b, c, d, e, f] = grad_tx.0;
        let _ = write!(
            def,
            " gradientTransform=\"matrix({},{},{},{},{},{})\"",
            fmt_matrix_num(a),
            fmt_matrix_num(b),
            fmt_matrix_num(c),
            fmt_matrix_num(d),
            fmt_matrix_num(e),
            fmt_matrix_num(f),
        );
    }
    def.push_str(">\n");
    for &(offset, color) in gradient.stops.iter() {
        if let Some((hex, alpha)) = srgb_hex_alpha(color) {
            let _ = write!(def, "<stop offset=\"{}\" stop-color=\"{hex}\"", fmt_num(offset));
            if alpha < 0.9999 {
                let _ = write!(def, " stop-opacity=\"{}\"", fmt_opacity(alpha));
            }
            def.push_str("/>\n");
        }
    }
    match gradient.kind {
        GradientKind::Linear { .. } => def.push_str("</linearGradient>\n"),
        GradientKind::Radial { .. } => def.push_str("</radialGradient>\n"),
    }
    def.push_str("</defs>\n");
    out.push_str(&def)?;
    Ok(gid)
}

#[expect(clippy::too_many_arguments, reason = "Plan paint emission forwards buffer, plan, mask, paint, stroke, box mask, suffix, scale, ids and caches")]
fn emit_plan_paint(
    out: &mut SvgBuffer<'_>,
    plan: &DrawPlan,
    mask: MaskId,
    paint: &Paint,
    stroke: Option<&Stroke>,
    box_mask: MaskId,
    suffix: Option<SuffixId>,
    scale: f64,
    ids: &mut SvgIds,
    next_edge: &mut u32,
    mask_cache: &mut MaskCache,
) -> Result<(), ColorFeatureError> {
    let mut budget = OutlineBudget::default();
    let tol = FLATTEN_TOLERANCE / scale.max(1e-3);
    if let Some(aff) = plan.suffix_affine(suffix) {
        if let (Some(st), Mask::PathStroke { geometry, .. }) = (stroke, plan.mask(mask)) {
            if st.width <= 0.0 {
                return Ok(());
            }
            let d = if st.profile.is_some() {
                let tmp = layer_core::authored::vector::PathItem::new(
                    ItemId(1),
                    geometry.clone(),
                    std::sync::Arc::new(layer_core::authored::vector::Style::new(vec![PaintEntry::Stroke(st.clone())])),
                );
                let rings: Vec<region::Ring> = tmp
                    .stroke_outline(st, tol / aff.max_scale().max(1e-3))
                    .into_iter()
                    .map(|pts| region::Ring::simple(pts.into_iter().map(|p| aff.map(p)).collect()))
                    .collect();
                rings_d_sync(&rings)
            } else {
                geometry_d_sync(geometry, aff)
            };
            if d.is_empty() {
                return Ok(());
            }
            let paint_ref = match paint {
                Paint::Color { color, .. } => srgb_hex_alpha(*color),
                Paint::Gradient { gradient, .. } => {
                    let bounds = (gradient.box_mode != GradientBox::Absolute)
                        .then(|| rings_bounds_opt(&resolve_mask_rings(plan, box_mask, tol, next_edge, mask_cache, &mut budget)))
                        .flatten();
                    let gid = emit_gradient_def(out, gradient, bounds, aff, ids)?;
                    Some((format!("url(#{gid})"), 1.0))
                }
                Paint::Opaque(_) => None,
            };
            let Some((paint_val, alpha)) = paint_ref else {
                return Ok(());
            };
            if st.profile.is_some() {
                let mut elem = format!("<path d=\"{d}\" fill=\"{paint_val}\"");
                if alpha < 0.9999 {
                    let _ = write!(elem, " fill-opacity=\"{}\"", fmt_opacity(alpha));
                }
                elem.push_str(" fill-rule=\"nonzero\" stroke=\"none\"/>\n");
                return out.push_str(&elem);
            }
            let sw = st.width * aff.max_scale();
            let mut elem = format!("<path d=\"{d}\" fill=\"none\" stroke=\"{paint_val}\"");
            if alpha < 0.9999 {
                let _ = write!(elem, " stroke-opacity=\"{}\"", fmt_opacity(alpha));
            }
            let _ = write!(
                elem,
                " stroke-width=\"{}\" stroke-linecap=\"{}\" stroke-linejoin=\"{}\"",
                fmt_num(sw),
                cap_attr(st.cap),
                join_attr(st.join),
            );
            if st.join == layer_core::authored::vector::Join::Miter && (st.miter_limit - 4.0).abs() > 1e-4 {
                let _ = write!(elem, " stroke-miterlimit=\"{}\"", fmt_num(st.miter_limit));
            }
            elem.push_str("/>\n");
            return out.push_str(&elem);
        }

        let (d, rule) = if let Some(exact) = try_exact_bezier_d(plan, mask, aff) {
            exact
        } else {
            let local_tol = tol / aff.max_scale().max(1e-3);
            let rings: Vec<region::Ring> = resolve_mask_rings(plan, mask, local_tol, next_edge, mask_cache, &mut budget)
                .into_iter()
                .map(|r| r.map_affine(aff))
                .collect();
            (rings_d_sync(&rings), FillRule::NonZero)
        };
        if d.is_empty() {
            return Ok(());
        }
        let paint_ref = match paint {
            Paint::Color { color, .. } => srgb_hex_alpha(*color),
            Paint::Gradient { gradient, .. } => {
                let local_tol = tol / aff.max_scale().max(1e-3);
                let bounds = (gradient.box_mode != GradientBox::Absolute)
                    .then(|| rings_bounds_opt(&resolve_mask_rings(plan, box_mask, local_tol, next_edge, mask_cache, &mut budget)))
                    .flatten();
                let gid = emit_gradient_def(out, gradient, bounds, aff, ids)?;
                Some((format!("url(#{gid})"), 1.0))
            }
            Paint::Opaque(_) => None,
        };
        let Some((paint_val, alpha)) = paint_ref else {
            return Ok(());
        };
        let mut elem = format!("<path d=\"{d}\" fill=\"{paint_val}\"");
        if alpha < 0.9999 {
            let _ = write!(elem, " fill-opacity=\"{}\"", fmt_opacity(alpha));
        }
        let _ = writeln!(elem, " fill-rule=\"{}\" stroke=\"none\"/>", fill_rule_attr(rule));
        return out.push_str(&elem);
    }

    let Some(maps) = plan.suffix_maps(suffix) else {
        return Ok(());
    };
    let initial = resolve_mask_rings(plan, mask, tol, next_edge, mask_cache, &mut budget);
    if initial.is_empty() {
        return Ok(());
    }
    let base_rings = if let Some(b) = rings_bounds_opt(&initial) {
        let stretch = chain_stretch(&maps, b);
        if stretch > 1.25 {
            resolve_mask_rings(plan, mask, (tol / stretch).max(1e-5), next_edge, mask_cache, &mut budget)
        } else {
            initial
        }
    } else {
        initial
    };
    let mapped = map_rings_through_chain(&base_rings, &maps, tol);
    let d = rings_d_sync(&mapped);
    if d.is_empty() {
        return Ok(());
    }
    let paint_ref = match paint {
        Paint::Color { color, .. } => srgb_hex_alpha(*color),
        Paint::Gradient { gradient, .. } => {
            let bounds = (gradient.box_mode != GradientBox::Absolute)
                .then(|| rings_bounds_opt(&resolve_mask_rings(plan, box_mask, tol, next_edge, mask_cache, &mut budget)))
                .flatten();
            let placed = rings_bounds_opt(&base_rings).and_then(|painted| affine_at_middle(maps, painted));
            let gid = emit_gradient_def(out, gradient, bounds, placed.unwrap_or_default(), ids)?;
            Some((format!("url(#{gid})"), 1.0))
        }
        Paint::Opaque(_) => None,
    };
    let Some((paint_val, alpha)) = paint_ref else {
        return Ok(());
    };
    let mut elem = format!("<path d=\"{d}\" fill=\"{paint_val}\"");
    if alpha < 0.9999 {
        let _ = write!(elem, " fill-opacity=\"{}\"", fmt_opacity(alpha));
    }
    elem.push_str(" fill-rule=\"nonzero\" stroke=\"none\"/>\n");
    out.push_str(&elem)
}

fn affine_at_middle(maps: Vec<PlaneMap>, painted: [f64; 4]) -> Option<Affine64> {
    let middle = [(painted[0] + painted[2]) * 0.5, (painted[1] + painted[3]) * 0.5];
    let plane = TextPlane::new(maps, painted, Affine64::default());
    let (turned, at) = (plane.derivative(middle)?, plane.map(middle)?);
    let from = turned.map(middle);
    Some(Affine64([1., 0., 0., 1., at[0] - from[0], at[1] - from[1]]).compose(turned))
}

fn text_accessible_words(text: &TextItem) -> Option<String> {
    if let TextState::Editable { story, result, .. } = text.state() {
        let raw = if let Some(res) = result {
            let s = (res.consumed.start as usize).min(story.text.len());
            let e = res.consumed.end().unwrap_or(story.text.len() as u64).min(story.text.len() as u64) as usize;
            story.text.get(s..e).unwrap_or(story.text.as_ref())
        } else {
            story.text.as_ref()
        };
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    text.name.as_ref().map(|n| n.to_string()).filter(|s| !s.trim().is_empty())
}

#[expect(clippy::too_many_arguments, reason = "Single-walk plan emission passes buffer, vector, layer label, text mode, id generator, report and cooperative budget")]
pub(crate) async fn emit_vector_plan<Y: AsyncFnMut()>(
    out: &mut SvgBuffer<'_>,
    object: &VectorObject,
    layer_name: &str,
    text_mode: SvgTextMode,
    ids: &mut SvgIds,
    report: &mut SvgExportReport,
    control: &CaptureControl,
    step: &mut StepBudget<Y>,
) -> Result<(), ColorFeatureError> {
    let plan = object.draw_plan();
    let scale = object.transform().max_scale().max(1e-3);
    let mut text_starts: HashMap<u32, usize> = HashMap::new();
    for (idx, entry) in plan.items.iter().enumerate() {
        if !entry.hidden
            && !entry.op_range.is_empty()
            && matches!(object.record(entry.position), Some(Record::Text(_)))
        {
            text_starts.insert(entry.op_range.start, idx);
        }
    }
    let mut close_text_at: Vec<usize> = Vec::new();
    let mut next_edge = 1u32;
    let mut mask_cache: HashMap<(MaskId, u64), Vec<region::Ring>> = HashMap::new();
    let mut op_idx = 0usize;

    while op_idx < plan.ops.len() {
        step.maybe_yield(control).await?;
        while close_text_at.last().is_some_and(|&end| end == op_idx) {
            close_text_at.pop();
            out.push_str("</g>\n")?;
        }
        if let Some(&item_idx) = text_starts.get(&(op_idx as u32)) {
            let entry = &plan.items[item_idx];
            if let Some(Record::Text(text)) = object.record(entry.position) {
                report.has_text = true;
                match decide_text_export(&plan, entry, text, text_mode) {
                    SvgTextDecision::AsText => {
                        if let TextState::Editable { story, frame, result: Some(result) } = text.state() {
                            let first_suffix = plan.ops[entry.op_range.start as usize..entry.op_range.end as usize]
                                .iter()
                                .find_map(|op| match op {
                                    PlanOp::Paint { suffix, .. } | PlanOp::Image { suffix, .. } => *suffix,
                                    PlanOp::Begin { .. } | PlanOp::End { .. } => None,
                                });
                            let suffix_aff = plan.suffix_affine(first_suffix).unwrap_or_default();
                            emit_live_text(out, object, text, story, frame, result, suffix_aff, ids)?;
                            op_idx = entry.op_range.end as usize;
                            continue;
                        }
                    }
                    SvgTextDecision::AsShapes(reason) => {
                        report.became_shapes.push(SvgShapeNotice {
                            layer: layer_name.to_string(),
                            item_name: text.name.as_ref().map(|n| n.to_string()),
                            reason,
                        });
                        if let Some(words) = text_accessible_words(text) {
                            let mut open = String::from("<g role=\"img\" aria-label=\"");
                            escape_xml_attr(&mut open, &words);
                            open.push_str("\"><title>");
                            escape_xml_text(&mut open, &words);
                            open.push_str("</title>\n");
                            out.push_str(&open)?;
                            close_text_at.push(entry.op_range.end as usize);
                        }
                    }
                }
            }
        }

        match &plan.ops[op_idx] {
            PlanOp::Begin { end, .. } => {
                let mut open = String::from("<g");
                if let Some(PlanOp::End { cut, opacity }) = plan.ops.get(*end as usize) {
                    if let Some(cut_mask) = cut {
                        let cid = ids.next_id("clip");
                        let cut_d = if let Some(aff) = plan.suffix_affine(cut_mask.suffix) {
                            geometry_d_sync(&cut_mask.geometry, aff)
                        } else if let Some(maps) = plan.suffix_maps(cut_mask.suffix) {
                            let tol = FLATTEN_TOLERANCE / scale;
                            let shape = region::flatten_geometry(&cut_mask.geometry, cut_mask.rule, |p| p, tol, &mut next_edge);
                            let norm = region::normalize_shape(&shape.rings, shape.rule);
                            let mapped = map_rings_through_chain(&norm, &maps, tol);
                            rings_d_sync(&mapped)
                        } else {
                            String::new()
                        };
                        if !cut_d.is_empty() {
                            let def = format!(
                                "<defs>\n<clipPath id=\"{cid}\"><path d=\"{cut_d}\" clip-rule=\"{}\"/></clipPath>\n</defs>\n",
                                fill_rule_attr(cut_mask.rule),
                            );
                            out.push_str(&def)?;
                            let _ = write!(open, " clip-path=\"url(#{cid})\"");
                        }
                    }
                    if *opacity < 0.9999 {
                        let _ = write!(open, " opacity=\"{}\"", fmt_opacity(*opacity));
                    }
                }
                open.push_str(">\n");
                out.push_str(&open)?;
            }
            PlanOp::End { .. } => {
                out.push_str("</g>\n")?;
            }
            PlanOp::Paint { mask, paint, stroke, box_mask, suffix, .. } => {
                emit_plan_paint(
                    out,
                    &plan,
                    *mask,
                    paint,
                    stroke.as_ref(),
                    *box_mask,
                    *suffix,
                    scale,
                    ids,
                    &mut next_edge,
                    &mut mask_cache,
                )?;
            }
            PlanOp::Image { binding, suffix, .. } => {
                if let Some(b) = plan.bindings.get(binding.0 as usize)
                    && let Some(aff) = plan.suffix_affine(*suffix)
                {
                    let b64 = encode_source_image_base64(&b.image)?;
                    let img_tx = aff.compose(b.transform);
                    let [w, h] = b.image.extent;
                    let mut elem = format!("<image x=\"0\" y=\"0\" width=\"{w}\" height=\"{h}\"");
                    write_matrix_attr(&mut elem, img_tx);
                    elem.push_str(" preserveAspectRatio=\"none\" href=\"data:image/png;base64,");
                    out.push_str(&elem)?;
                    out.push_str(&b64)?;
                    out.push_str("\"/>\n")?;
                }
            }
        }
        op_idx += 1;
    }
    while close_text_at.pop().is_some() {
        out.push_str("</g>\n")?;
    }
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "svg_text_tests.rs"]
mod tests;
