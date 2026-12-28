use super::text_wire::{SetReader, WireReader, WireWriter, check_flags, decode_outline, encode_outline, enum_of, exact};
use super::vector_records::{self, PaintStreamContext};
use crate::authored::text::*;
use std::{collections::HashSet, f64::consts::FRAC_PI_2, sync::Arc};

fn px_em(w: &mut WireReader<'_>) -> CheckResult<Length> {
    let (u, v) = w.length_raw()?;
    match LengthUnit::from_byte(u) {
        Some(unit @ (LengthUnit::Px | LengthUnit::Em)) => Ok(Length { unit, value: v }),
        _ => Err(CheckError::settled(41, "disallowed length unit in S")),
    }
}
fn exact_l(data: &[u8]) -> CheckResult<Length> { exact(data, px_em) }
fn pair_l(data: &[u8], nonneg: bool) -> CheckResult<[Length; 2]> {
    exact(data, |w| {
        let (a, b) = (px_em(w)?, px_em(w)?);
        if nonneg && (a.value < 0. || b.value < 0.) { return Err(CheckError::settled(35, "negative spacing")); }
        Ok([a, b])
    })
}
fn pos_q(data: &[u8], rule: u8) -> CheckResult<f64> {
    let v = exact(data, WireReader::q)?;
    if v <= 0. { return Err(CheckError::settled(rule, "nonpositive number")); }
    Ok(v)
}

pub(crate) fn check_font_descriptor(d: &mut FontDescriptor, state: &mut CheckState) -> CheckResult<()> {
    let fin = |v: &mut f64| -> CheckResult<f64> { if !v.is_finite() { return Err(CheckError::invalid(2, "nonfinite f64")); } *v = canon_f64(*v); Ok(*v) };
    if d.families.len() > MAX_LIST { return Err(CheckError::picture(6, "list count exceeds admission limit")); }
    if d.families.is_empty() { state.settle(29, "D1 empty"); }
    if d.families.iter().any(|f| f.is_empty()) { state.settle(34, "empty family"); }
    if [d.subfamily.as_deref(), d.postscript.as_deref(), d.version.as_deref()].into_iter().flatten().any(str::is_empty) { state.settle(34, "empty font string"); }
    if let Some(v) = &mut d.weight && !(1.0..=1000.0).contains(&fin(v)?) { state.settle(34, "D5 weight range"); }
    if let Some(v) = &mut d.width && fin(v)? <= 0. { state.settle(34, "nonpositive D6"); }
    if let Some(FontSlant::Oblique(a)) = &mut d.slant { let a = fin(a)?; if a <= -FRAC_PI_2 || a >= FRAC_PI_2 { state.settle(34, "D7 angle range"); } }
    if let Some(s) = d.catalog.as_deref() && !is_valid_catalog_id(s) { state.settle(34, "D10 catalog syntax"); }
    Ok(())
}

pub(crate) fn decode_font_descriptor(data: &[u8], state: &mut CheckState) -> CheckResult<Option<FontDescriptor>> {
    let (mut set, mut d, mut has_d1) = (SetReader::new(data), FontDescriptor::default(), false);
    while let Some((num, flags, val)) = set.next_attr()? {
        if num <= 10 { check_flags(flags, 0)?; }
        match num {
            1 => {
                d.families = exact(val, |w| {
                    let n = w.list_count(1, MAX_LIST)?;
                    (0..n).map(|_| Ok(Arc::from(w.str()?))).collect::<CheckResult<Vec<_>>>()
                })?.into();
                has_d1 = true;
            }
            2..=4 => {
                let s = WireReader::raw_str(val)?;
                match num { 2 => d.subfamily = Some(s.into()), 3 => d.postscript = Some(s.into()), _ => d.version = Some(s.into()) }
            }
            5 => d.weight = Some(exact(val, WireReader::q)?),
            6 => d.width = Some(exact(val, WireReader::q)?),
            7 => {
                let mut w = WireReader::new(val);
                match w.byte()? {
                    0 => { w.finish()?; d.slant = Some(FontSlant::Upright); }
                    1 => { w.finish()?; d.slant = Some(FontSlant::Italic); }
                    2 => { let a = w.q()?; w.finish()?; d.slant = Some(FontSlant::Oblique(a)); }
                    _ => state.settle(8, "unknown D7 slant"),
                }
            }
            8 => d.face = Some(exact(val, WireReader::u)?),
            9 => d.digest = Some(exact(val, WireReader::hash)?),
            10 => d.catalog = Some(WireReader::raw_str(val)?.into()),
            _ => state.settle(8, "unknown D attribute"),
        }
    }
    if !has_d1 { state.settle(29, "D1 missing"); return Ok(None); }
    check_font_descriptor(&mut d, state)?;
    Ok(Some(d))
}

#[allow(dead_code)]
pub(crate) fn encode_font_descriptor(d: &FontDescriptor) -> Vec<u8> {
    let mut w = WireWriter::new();
    w.attr_with(1, 0, |b| { b.u(d.families.len() as u64); for f in d.families.iter() { b.str(f); } });
    if let Some(s) = &d.subfamily { w.attr(2, 0, s.as_bytes()); }
    if let Some(s) = &d.postscript { w.attr(3, 0, s.as_bytes()); }
    if let Some(s) = &d.version { w.attr(4, 0, s.as_bytes()); }
    if let Some(v) = d.weight { w.attr_with(5, 0, |b| b.q(v)); }
    if let Some(v) = d.width { w.attr_with(6, 0, |b| b.q(v)); }
    if let Some(s) = d.slant {
        w.attr_with(7, 0, |b| match s { FontSlant::Upright => b.byte(0), FontSlant::Italic => b.byte(1), FontSlant::Oblique(a) => { b.byte(2); b.q(a); } });
    }
    if let Some(v) = d.face { w.attr_with(8, 0, |b| b.u(v)); }
    if let Some(h) = &d.digest { w.attr(9, 0, h); }
    if let Some(s) = &d.catalog { w.attr(10, 0, s.as_bytes()); }
    w.into_bytes()
}

fn decode_features(w: &mut WireReader<'_>) -> CheckResult<Box<[(Tag4, u32)]>> {
    let n = w.list_count(5, MAX_LIST)?;
    let (mut seen, mut list) = (HashSet::with_capacity(n), Vec::with_capacity(n));
    for _ in 0..n {
        let (tag, v) = (Tag4(w.take(4)?.try_into().unwrap()), w.u()?);
        if !tag.valid() { return Err(CheckError::settled(34, "feature Tag4")); }
        if !seen.insert(tag) { return Err(CheckError::settled(32, "duplicate feature tag")); }
        if v > u64::from(u32::MAX) { return Err(CheckError::settled(34, "feature value")); }
        list.push((tag, v as u32));
    }
    Ok(list.into())
}

fn decode_axes(w: &mut WireReader<'_>) -> CheckResult<Box<[(Tag4, f32)]>> {
    let n = w.list_count(8, MAX_LIST)?;
    let (mut seen, mut list) = (HashSet::with_capacity(n), Vec::with_capacity(n));
    for _ in 0..n {
        let (tag, v) = (Tag4(w.take(4)?.try_into().unwrap()), w.h()?);
        if !tag.valid() { return Err(CheckError::settled(34, "axis Tag4")); }
        if !seen.insert(tag) { return Err(CheckError::settled(32, "duplicate axis tag")); }
        list.push((tag, v));
    }
    Ok(list.into())
}

#[allow(dead_code)]
fn encode_features(b: &mut WireWriter, list: &[(Tag4, u32)]) {
    let mut s: Vec<_> = list.to_vec();
    s.sort_by_key(|(t, _)| t.0);
    b.u(s.len() as u64);
    for (t, v) in s { b.tag4(t); b.u(u64::from(v)); }
}

#[allow(dead_code)]
fn encode_axes(b: &mut WireWriter, list: &[(Tag4, f32)]) {
    let mut s: Vec<_> = list.to_vec();
    s.sort_by_key(|(t, _)| t.0);
    b.u(s.len() as u64);
    for (t, v) in s { b.tag4(t); b.h(v); }
}

fn decode_char_style(data: &[u8], max_media: &mut Option<u64>, state: &mut CheckState) -> CheckResult<CharStyle> {
    let (mut set, mut c, mut face) = (SetReader::new(data), CharStyle::default(), None);
    while let Some((num, flags, val)) = set.next_attr()? {
        if num <= 23 { check_flags(flags, 0)?; }
        match num {
            1 => face = Some(exact(val, WireReader::u)?),
            2 => c.size = Some(pos_q(val, 35)?),
            3 => {
                let (paint, hi) = vector_records::decode_paint_stream(val, 0, PaintStreamContext::StoryCharPaint, usize::MAX, state)?;
                *max_media = (*max_media).max(hi);
                c.paint = Some(Arc::new(paint));
            }
            4 => { let s = WireReader::raw_str(val)?; if !is_valid_language_tag(s) { return Err(CheckError::settled(35, "C4 language syntax")); } c.language = Some(s.to_ascii_lowercase().into()); }
            5 => c.tracking = Some(exact_l(val)?),
            6 => c.kerning = Some(enum_of(val, &[Kerning::Metrics, Kerning::Optical, Kerning::Off])?),
            7 => { let l = exact_l(val)?; if l.value <= 0. { return Err(CheckError::settled(35, "C7 nonpositive")); } c.leading = Some(l); }
            8 => c.baseline_shift = Some(exact_l(val)?),
            9 => c.scale_x = Some(pos_q(val, 35)?),
            10 => c.scale_y = Some(pos_q(val, 35)?),
            11 => c.case = Some(enum_of(val, &[TextCase::Normal, TextCase::Uppercase, TextCase::SmallCaps, TextCase::Lowercase, TextCase::Capitalize])?),
            12 => c.position = Some(enum_of(val, &[TextPosition::Normal, TextPosition::Superscript, TextPosition::Subscript])?),
            13 => { let m = exact(val, WireReader::byte)?; if m & !3 != 0 { return Err(CheckError::settled(8, "C13 mask")); } c.synthesis = Some(m); }
            14 => { let m = exact(val, WireReader::byte)?; if m & !7 != 0 { return Err(CheckError::settled(8, "C14 mask")); } c.decoration = Some(m); }
            15 => c.orientation = Some(enum_of(val, &[GlyphOrientation::Mixed, GlyphOrientation::Upright, GlyphOrientation::Sideways])?),
            16 => c.features = Some(exact(val, decode_features)?),
            17 => c.axes = Some(exact(val, decode_axes)?),
            18 => c.optical_size = Some(enum_of(val, &[OpticalSize::Auto, OpticalSize::FontDefault])?),
            19 => c.overlap = Some(enum_of(val, &[OverlapMode::Joined, OverlapMode::Stacked])?),
            20 => c.emphasis = Some(exact(val, |w| {
                let kind = match w.byte()? {
                    0 => EmphasisKind::Dot,
                    1 => EmphasisKind::Sesame,
                    2 => { let s = w.str()?; if s.is_empty() || s.len() > MAX_EMPHASIS_BYTES || has_hard_break(s) { return Err(CheckError::settled(35, "C20 own")); } EmphasisKind::Own(s.into()) }
                    _ => return Err(CheckError::settled(8, "C20 kind")),
                };
                let side = match w.byte()? { 0 => EmphasisSide::Auto, 1 => EmphasisSide::Over, 2 => EmphasisSide::Under, _ => return Err(CheckError::settled(8, "C20 side")) };
                Ok(Emphasis { kind, side })
            })?),
            21 => c.digits = Some(enum_of(val, &[DigitStyle::AsTyped, DigitStyle::Western, DigitStyle::Arabic, DigitStyle::Persian])?),
            22 => c.underline_side = Some(enum_of(val, &[UnderlineSide::Auto, UnderlineSide::Left, UnderlineSide::Right])?),
            23 => c.stand_in = Some(Box::new(exact(val, |w| {
                let face = w.u()?;
                let (size_ratio, width_ratio) = (w.q()?, w.q()?);
                if size_ratio <= 0. || width_ratio <= 0. { return Err(CheckError::settled(35, "C23 nonpositive ratio")); }
                let (axes, features, synthesis) = (decode_axes(w)?, decode_features(w)?, w.byte()?);
                if synthesis & !3 != 0 { return Err(CheckError::settled(8, "C23 synthesis mask")); }
                let language = w.opt(|w| {
                    let s = w.str()?;
                    if !is_valid_language_tag(s) { return Err(CheckError::settled(35, "C23 language syntax")); }
                    Ok(Arc::<str>::from(s.to_ascii_lowercase()))
                })?;
                let case = w.opt(|w| {
                    [TextCase::Normal, TextCase::Uppercase, TextCase::SmallCaps, TextCase::Lowercase, TextCase::Capitalize]
                        .get(usize::from(w.byte()?)).copied().ok_or_else(|| CheckError::settled(8, "C23 case"))
                })?;
                Ok(StandIn { face, size_ratio, width_ratio, axes, features, synthesis, language, case })
            })?)),
            _ => return Err(CheckError::settled(8, "unknown C attribute")),
        }
    }
    c.face = face.ok_or_else(|| CheckError::settled(29, "C1 missing"))?;
    Ok(c)
}

#[allow(dead_code)]
pub(crate) fn encode_char_style(c: &CharStyle) -> Vec<u8> {
    let mut w = WireWriter::new();
    w.attr_with(1, 0, |b| b.u(c.face));
    if let Some(v) = c.size { w.attr_with(2, 0, |b| b.q(v)); }
    if let Some(s) = &c.paint { w.attr(3, 0, &vector_records::encode_style(s)); }
    if let Some(s) = &c.language { w.attr(4, 0, s.to_ascii_lowercase().as_bytes()); }
    if let Some(v) = c.tracking { w.attr_with(5, 0, |b| b.length(v)); }
    if let Some(v) = c.kerning { w.attr(6, 0, &[v as u8]); }
    if let Some(v) = c.leading { w.attr_with(7, 0, |b| b.length(v)); }
    if let Some(v) = c.baseline_shift { w.attr_with(8, 0, |b| b.length(v)); }
    if let Some(v) = c.scale_x { w.attr_with(9, 0, |b| b.q(v)); }
    if let Some(v) = c.scale_y { w.attr_with(10, 0, |b| b.q(v)); }
    if let Some(v) = c.case { w.attr(11, 0, &[v as u8]); }
    if let Some(v) = c.position { w.attr(12, 0, &[v as u8]); }
    if let Some(v) = c.synthesis { w.attr(13, 0, &[v]); }
    if let Some(v) = c.decoration { w.attr(14, 0, &[v]); }
    if let Some(v) = c.orientation { w.attr(15, 0, &[v as u8]); }
    if let Some(list) = &c.features { w.attr_with(16, 0, |b| encode_features(b, list)); }
    if let Some(list) = &c.axes { w.attr_with(17, 0, |b| encode_axes(b, list)); }
    if let Some(v) = c.optical_size { w.attr(18, 0, &[v as u8]); }
    if let Some(v) = c.overlap { w.attr(19, 0, &[v as u8]); }
    if let Some(e) = &c.emphasis {
        w.attr_with(20, 0, |b| {
            match &e.kind { EmphasisKind::Dot => b.byte(0), EmphasisKind::Sesame => b.byte(1), EmphasisKind::Own(s) => { b.byte(2); b.str(s); } }
            b.byte(e.side as u8);
        });
    }
    if let Some(v) = c.digits { w.attr(21, 0, &[v as u8]); }
    if let Some(v) = c.underline_side { w.attr(22, 0, &[v as u8]); }
    if let Some(st) = &c.stand_in {
        w.attr_with(23, 0, |b| {
            b.u(st.face); b.q(st.size_ratio); b.q(st.width_ratio);
            encode_axes(b, &st.axes);
            encode_features(b, &st.features);
            b.byte(st.synthesis);
            match &st.language { Some(l) => { b.bool(true); b.str(&l.to_ascii_lowercase()); } None => b.bool(false) }
            match st.case { Some(v) => { b.bool(true); b.byte(v as u8); } None => b.bool(false) }
        });
    }
    w.into_bytes()
}

fn decode_paragraph_style(data: &[u8]) -> CheckResult<ParagraphStyle> {
    let (mut set, mut p) = (SetReader::new(data), ParagraphStyle::default());
    let aligns = [TextAlign::Start, TextAlign::End, TextAlign::Center, TextAlign::Left, TextAlign::Right, TextAlign::Justify];
    while let Some((num, flags, val)) = set.next_attr()? {
        if num <= 18 { check_flags(flags, 0)?; }
        match num {
            1 => p.alignment = Some(enum_of(val, &aligns)?),
            2 => p.last_line = Some(enum_of(val, &aligns)?),
            3 => p.direction = Some(enum_of(val, &[TextDirection::Auto, TextDirection::Ltr, TextDirection::Rtl])?),
            4 => p.first_indent = Some(exact_l(val)?),
            5 => p.start_indent = Some(exact_l(val)?),
            6 => p.end_indent = Some(exact_l(val)?),
            7 => p.spacing = Some(pair_l(val, true)?),
            8 => p.auto_leading = Some(pos_q(val, 35)?),
            9 => p.breaks = Some(enum_of(val, &[LineBreaks::Ordinary, LineBreaks::Even])?),
            10 => p.hyphens = Some(enum_of(val, &[Hyphens::Off, Hyphens::On])?),
            11 => p.mixed_sizes = Some(enum_of(val, &[MixedSizeAlign::Baseline, MixedSizeAlign::Top, MixedSizeAlign::Center, MixedSizeAlign::Bottom])?),
            12 => p.upright_numbers = Some(exact(val, |w| { let (n, b) = (w.u()?, w.bool()?); if n > 4 { return Err(CheckError::settled(35, "P12 > 4")); } Ok((n as u8, b)) })?),
            13 => p.break_rules = Some(enum_of(val, &[BreakRules::Auto, BreakRules::Strict, BreakRules::Normal, BreakRules::Loose])?),
            14 => p.hanging_stops = Some(enum_of(val, &[HangingStops::Off, HangingStops::WhenNeeded])?),
            15 => p.punctuation_width = Some(enum_of(val, &[PunctuationWidth::Auto, PunctuationWidth::Full, PunctuationWidth::Half])?),
            16 => { let l = exact_l(val)?; if l.value < 0. { return Err(CheckError::settled(35, "P16 negative")); } p.gap_beside_latin = Some(l); }
            17 => p.korean_breaks = Some(enum_of(val, &[KoreanBreaks::Words, KoreanBreaks::Syllables])?),
            18 => p.justification = Some(enum_of(val, &[Justification::Auto, Justification::Spaces])?),
            _ => return Err(CheckError::settled(8, "unknown P attribute")),
        }
    }
    Ok(p)
}

#[allow(dead_code)]
pub(crate) fn encode_paragraph_style(p: &ParagraphStyle) -> Vec<u8> {
    let mut w = WireWriter::new();
    if let Some(v) = p.alignment { w.attr(1, 0, &[v as u8]); }
    if let Some(v) = p.last_line { w.attr(2, 0, &[v as u8]); }
    if let Some(v) = p.direction { w.attr(3, 0, &[v as u8]); }
    if let Some(v) = p.first_indent { w.attr_with(4, 0, |b| b.length(v)); }
    if let Some(v) = p.start_indent { w.attr_with(5, 0, |b| b.length(v)); }
    if let Some(v) = p.end_indent { w.attr_with(6, 0, |b| b.length(v)); }
    if let Some([a, c]) = p.spacing { w.attr_with(7, 0, |b| { b.length(a); b.length(c); }); }
    if let Some(v) = p.auto_leading { w.attr_with(8, 0, |b| b.q(v)); }
    if let Some(v) = p.breaks { w.attr(9, 0, &[v as u8]); }
    if let Some(v) = p.hyphens { w.attr(10, 0, &[v as u8]); }
    if let Some(v) = p.mixed_sizes { w.attr(11, 0, &[v as u8]); }
    if let Some((n, c)) = p.upright_numbers { w.attr_with(12, 0, |b| { b.u(u64::from(n)); b.bool(c); }); }
    if let Some(v) = p.break_rules { w.attr(13, 0, &[v as u8]); }
    if let Some(v) = p.hanging_stops { w.attr(14, 0, &[v as u8]); }
    if let Some(v) = p.punctuation_width { w.attr(15, 0, &[v as u8]); }
    if let Some(v) = p.gap_beside_latin { w.attr_with(16, 0, |b| b.length(v)); }
    if let Some(v) = p.korean_breaks { w.attr(17, 0, &[v as u8]); }
    if let Some(v) = p.justification { w.attr(18, 0, &[v as u8]); }
    w.into_bytes()
}

fn collect_hard_breaks(s: &str) -> Vec<usize> {
    let mut breaks = Vec::new();
    for (i, ch) in s.char_indices() {
        if ch == '\n' || ch == '\u{2028}' { breaks.push(i); }
    }
    breaks
}

fn has_hard_break_in(breaks: &[usize], start: usize, end: usize) -> bool {
    let pos = breaks.partition_point(|&i| i < start);
    breaks.get(pos).is_some_and(|&i| i < end)
}

struct SpanCtx<'a> {
    hard_breaks: &'a [usize], fonts: &'a [FontDescriptor], chars_len: usize, max_media: Option<u64>,
    total_text: usize, reading_pairs: usize, drawn_contours: usize, drawn_segments: usize,
}

fn scalar_slice(text: &str, range: TextRange) -> CheckResult<&str> {
    let end = range.end().and_then(|e| usize::try_from(e).ok()).filter(|&e| e <= text.len())
        .ok_or_else(|| CheckError::settled(31, "span range exceeds S1"))?;
    let start = range.start as usize;
    if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return Err(CheckError::settled(31, "span splits scalar"));
    }
    Ok(&text[start..end])
}

fn decode_span_body(kind: u8, range: TextRange, slice: &str, data: &[u8], ctx: &mut SpanCtx<'_>, state: &mut CheckState) -> CheckResult<SpanBody> {
    let mut set = SetReader::new(data);
    let check_no_break = || {
        if has_hard_break_in(ctx.hard_breaks, range.start as usize, range.start as usize + slice.len()) {
            return Err(CheckError::settled(36, "hard break in span"));
        }
        Ok(())
    };
    match kind {
        0 => {
            let (mut seam, mut kern) = (None, None);
            while let Some((num, flags, val)) = set.next_attr()? {
                if num <= 2 { check_flags(flags, 0)?; }
                match num { 1 => seam = Some(exact(val, WireReader::u)?), 2 => kern = Some(exact_l(val)?), _ => return Err(CheckError::settled(8, "unknown S7.0")) }
            }
            let seam = seam.ok_or_else(|| CheckError::settled(29, "S7.0 seam missing"))?;
            check_no_break()?;
            match usize::try_from(seam) {
                Ok(s) if s <= slice.len() && slice.is_char_boundary(s) => {
                    if s == 0 || s == slice.len() { return Err(CheckError::settled(36, "S7.0 seam at endpoint")); }
                }
                _ => return Err(CheckError::settled(31, "S7.0 seam out of range")),
            }
            Ok(SpanBody::Pair(PairSpan { seam, kern }))
        }
        1 => {
            let mut t = TreatmentSpan::default();
            while let Some((num, flags, val)) = set.next_attr()? {
                if num <= 10 { check_flags(flags, 0)?; }
                match num {
                    1 => t.unit = Some(enum_of(val, &[TreatmentUnit::Whole, TreatmentUnit::EachLetter])?),
                    2 => t.pivot = Some(exact(val, |w| {
                        let anchor = match w.byte()? { 0 => PivotAnchor::BaselineStart, 1 => PivotAnchor::Center, _ => return Err(CheckError::settled(8, "S7.1.2 anchor")) };
                        Ok(TreatmentPivot { anchor, inline: px_em(w)?, descent: px_em(w)? })
                    })?),
                    3 => t.transform = Some(exact(val, |w| Ok(TreatmentTransform { scale_inline: w.q()?, scale_descent: w.q()?, shear: w.q()?, turn: w.q()? }))?),
                    4 => t.offset = Some(pair_l(val, false)?),
                    5 => t.advance = Some(exact_l(val)?),
                    6 => t.hidden = Some(exact(val, WireReader::bool)?),
                    7 => t.order = Some(exact(val, WireReader::z)?),
                    8 => {
                        let (steps, hi) = vector_records::decode_step_stream(val, 0, PaintStreamContext::TreatmentPaints, usize::MAX, state)?;
                        ctx.max_media = ctx.max_media.max(hi);
                        t.paints = Some(Arc::new(steps));
                    }
                    9 => t.replacement = Some(exact(val, |w| match w.byte()? {
                        0 => {
                            let (face, gid) = (w.u()?, w.u()?);
                            let Some(d) = usize::try_from(face).ok().and_then(|i| ctx.fonts.get(i)) else {
                                return Err(CheckError::settled(30, "S7.1.9 face outside S2"));
                            };
                            if d.digest.is_none() { return Err(CheckError::settled(38, "S7.1.9 lacks D9")); }
                            if gid > MAX_GLYPH_ID { return Err(CheckError::settled(38, "S7.1.9 gid range")); }
                            Ok(TreatmentReplacement::Glyph { face, gid: gid as u32 })
                        }
                        1 => {
                            let outline = decode_outline(w, &mut ctx.drawn_contours, &mut ctx.drawn_segments, CheckOutcome::Settled, 38)?;
                            let advance = w.q()?;
                            if advance < 0. { return Err(CheckError::settled(38, "S7.1.9 negative advance")); }
                            Ok(TreatmentReplacement::Drawing { outline, advance })
                        }
                        _ => Err(CheckError::settled(8, "unknown S7.1.9 kind")),
                    })?),
                    10 => { let v = exact(val, WireReader::q)?; if !(0.0..=1.0).contains(&v) { return Err(CheckError::settled(37, "S7.1 opacity")); } t.opacity = Some(v); }
                    _ => return Err(CheckError::settled(8, "unknown S7.1")),
                }
            }
            if t.unit == Some(TreatmentUnit::EachLetter) && (t.advance.is_some() || t.replacement.is_some()) { return Err(CheckError::settled(37, "each-letter forbids 5/9")); }
            Ok(SpanBody::Treatment(Box::new(t)))
        }
        2 => {
            let mut p = PenSpan::default();
            while let Some((num, flags, val)) = set.next_attr()? {
                if num <= 5 { check_flags(flags, 0)?; }
                match num {
                    1 => p.x = Some(exact(val, WireReader::q)?), 2 => p.y = Some(exact(val, WireReader::q)?),
                    3 => p.dx = Some(exact_l(val)?), 4 => p.dy = Some(exact_l(val)?),
                    5 => p.anchor = Some(enum_of(val, &[PenAnchor::Start, PenAnchor::Center, PenAnchor::End])?),
                    _ => return Err(CheckError::settled(8, "unknown S7.2")),
                }
            }
            let mut it = slice.chars();
            if it.next().is_none() || it.next().is_some() { return Err(CheckError::settled(39, "S7.2 must span one scalar")); }
            Ok(SpanBody::Pen(p))
        }
        3 => {
            let (mut length, mut adjust) = (None, None);
            while let Some((num, flags, val)) = set.next_attr()? {
                if num <= 2 { check_flags(flags, 0)?; }
                match num {
                    1 => { let v = exact(val, WireReader::q)?; if v < 0. { return Err(CheckError::settled(39, "S7.3 negative")); } length = Some(v); }
                    2 => adjust = Some(enum_of(val, &[FitAdjust::Spacing, FitAdjust::Stretch])?),
                    _ => return Err(CheckError::settled(8, "unknown S7.3")),
                }
            }
            check_no_break()?;
            Ok(SpanBody::Fit(FitSpan { length: length.ok_or_else(|| CheckError::settled(29, "S7.3 length missing"))?, adjust }))
        }
        4 => {
            let mut mode = None;
            while let Some((num, flags, val)) = set.next_attr()? {
                if num == 1 { check_flags(flags, 0)?; mode = Some(enum_of(val, &[UprightMode::Combine, UprightMode::Separate])?); }
                else { return Err(CheckError::settled(8, "unknown S7.4")); }
            }
            check_no_break()?;
            Ok(SpanBody::Upright(UprightSpan { mode: mode.ok_or_else(|| CheckError::settled(29, "S7.4 mode missing"))? }))
        }
        5 => {
            let (mut pairs, mut layout, mut style, mut side, mut overhang) = (None, None, None, None, None);
            while let Some((num, flags, val)) = set.next_attr()? {
                if num <= 5 { check_flags(flags, 0)?; }
                match num {
                    1 => pairs = Some(exact(val, |w| {
                        let n = w.list_count(2, MAX_LIST)?;
                        if n == 0 { return Err(CheckError::settled(29, "S7.5 pairs empty")); }
                        ctx.reading_pairs = ctx.reading_pairs.saturating_add(n);
                        if ctx.reading_pairs > MAX_LIST { return Err(CheckError::settled(6, "reading pair limit")); }
                        let (mut list, mut sum) = (Vec::with_capacity(n), 0u64);
                        for _ in 0..n {
                            let (base_len, text) = (w.u()?, w.str()?);
                            ctx.total_text = ctx.total_text.saturating_add(text.len());
                            if ctx.total_text > MAX_STORY_TEXT { return Err(CheckError::settled(6, "story text limit")); }
                            if base_len == 0 { return Err(CheckError::settled(39, "S7.5 empty base")); }
                            let next = sum.checked_add(base_len).filter(|&k| k <= range.len)
                                .ok_or_else(|| CheckError::settled(31, "S7.5 partition exceeds base"))?;
                            if !usize::try_from(next).is_ok_and(|k| k <= slice.len() && slice.is_char_boundary(k)) {
                                return Err(CheckError::settled(31, "S7.5 partition splits scalar"));
                            }
                            sum = next;
                            list.push(ReadingPair { base_len, text: text.into() });
                        }
                        if sum < range.len { return Err(CheckError::settled(39, "S7.5 short partition")); }
                        Ok(list)
                    })?.into()),
                    2 => layout = Some(enum_of(val, &[ReadingLayout::Apart, ReadingLayout::Together, ReadingLayout::Zhuyin])?),
                    3 => { let i = exact(val, WireReader::u)?; if i >= ctx.chars_len as u64 { return Err(CheckError::settled(30, "S7.5.3 style outside S3")); } style = Some(i); }
                    4 => side = Some(enum_of(val, &[ReadingSide::Auto, ReadingSide::Over, ReadingSide::Under])?),
                    5 => overhang = Some(enum_of(val, &[ReadingOverhang::Auto, ReadingOverhang::None])?),
                    _ => return Err(CheckError::settled(8, "unknown S7.5")),
                }
            }
            check_no_break()?;
            Ok(SpanBody::Reading(ReadingSpan { pairs: pairs.ok_or_else(|| CheckError::settled(29, "S7.5 pairs missing"))?, layout, style, side, overhang }))
        }
        _ => Err(CheckError::settled(8, "unknown S7 kind")),
    }
}

fn decode_story_inner(data: &[u8], state: &mut CheckState) -> CheckResult<(Story, Option<u64>)> {
    if data.len() > MAX_STORY_BYTES { return Err(CheckError::settled(6, "story exceeds 16 MiB")); }
    let mut set = SetReader::new(data);
    let (mut text, mut fonts): (Option<Arc<str>>, Option<Vec<FontDescriptor>>) = (None, None);
    let (mut chars, mut paragraphs): (Option<Vec<CharStyle>>, Option<Vec<ParagraphStyle>>) = (None, None);
    let (mut runs, mut para_rows, mut spans, mut writing, mut next_mark) = (None, None, Vec::new(), None, None);
    let (mut total_text, mut max_mark, mut seen_marks, mut max_media) = (0usize, 0u64, HashSet::new(), None::<u64>);

    while let Some((num, flags, val)) = set.next_attr()? {
        if num <= 9 { check_flags(flags, 0)?; }
        match num {
            1 => {
                let s = WireReader::raw_str(val)?;
                total_text = total_text.saturating_add(s.len());
                if total_text > MAX_STORY_TEXT { return Err(CheckError::settled(6, "story text exceeds 4 MiB")); }
                text = Some(s.into());
            }
            2 => fonts = Some(exact(val, |w| {
                let n = w.list_count(1, MAX_SMALL_TABLE)?;
                if n == 0 { return Err(CheckError::settled(29, "S2 empty")); }
                let mut list = Vec::with_capacity(n);
                for _ in 0..n {
                    let d = decode_font_descriptor(w.blob()?, state)?;
                    if let Some(err) = state.primary.filter(|_| state.is_settled()) { return Err(err); }
                    list.push(d.ok_or_else(|| CheckError::settled(29, "D1 missing"))?);
                }
                Ok(list)
            })?),
            3 => chars = Some(exact(val, |w| {
                let n = w.list_count(1, MAX_SMALL_TABLE)?;
                if n == 0 { return Err(CheckError::settled(29, "S3 empty")); }
                (0..n).map(|_| decode_char_style(w.blob()?, &mut max_media, state)).collect()
            })?),
            4 => paragraphs = Some(exact(val, |w| {
                let n = w.list_count(1, MAX_SMALL_TABLE)?;
                if n == 0 { return Err(CheckError::settled(29, "S4 empty")); }
                (0..n).map(|_| decode_paragraph_style(w.blob()?)).collect()
            })?),
            5 => runs = Some(exact(val, |w| { let n = w.list_count(2, MAX_LIST)?; (0..n).map(|_| Ok((w.u()?, w.u()?))).collect::<CheckResult<Vec<_>>>() })?),
            6 => para_rows = Some(exact(val, |w| { let n = w.list_count(2, MAX_LIST)?; (0..n).map(|_| Ok((w.u()?, w.u()?))).collect::<CheckResult<Vec<_>>>() })?),
            7 => exact(val, |w| {
                let (Some(s1), Some(fonts), Some(chars)) = (text.as_deref(), fonts.as_deref(), chars.as_ref()) else {
                    return Err(CheckError::settled(29, "missing required S table"));
                };
                let n = w.list_count(5, MAX_LIST)?;
                let hard_breaks = collect_hard_breaks(s1);
                let mut ctx = SpanCtx {
                    hard_breaks: &hard_breaks, fonts, chars_len: chars.len(),
                    max_media, total_text, reading_pairs: 0, drawn_contours: 0, drawn_segments: 0,
                };
                let (mut prev, mut seams, mut pens) = (None::<(u64, u64)>, HashSet::new(), HashSet::new());
                let (mut treats, mut fits, mut uprights, mut readings) = (Vec::<(u64, u64, bool)>::new(), Vec::<(u64, u64)>::new(), Vec::new(), Vec::new());
                spans.reserve(n);
                for _ in 0..n {
                    let (mark, kind, range, body_bytes) = (w.u()?, w.byte()?, w.range()?, w.blob()?);
                    if mark == 0 || !seen_marks.insert(mark) { return Err(CheckError::settled(32, "zero or duplicate S7 mark")); }
                    max_mark = max_mark.max(mark);
                    if range.is_empty() { return Err(CheckError::settled(36, "empty S7 span")); }
                    let slice = scalar_slice(s1, range)?;
                    let end = range.start + range.len;
                    if let Some((ps, pe)) = prev && (ps > range.start || (ps == range.start && pe < end)) {
                        return Err(CheckError::settled(36, "S7 out of order"));
                    }
                    prev = Some((range.start, end));
                    let body = decode_span_body(kind, range, slice, body_bytes, &mut ctx, state)?;
                    match &body {
                        SpanBody::Pair(p) => if !seams.insert(range.start + p.seam) { return Err(CheckError::settled(36, "repeated S7.0 seam")); },
                        SpanBody::Treatment(t) => {
                            while treats.last().is_some_and(|top| top.1 <= range.start) { treats.pop(); }
                            if let Some(&(_, te, each)) = treats.last() && (te < end || each) { return Err(CheckError::settled(37, "invalid S7.1 nesting")); }
                            treats.push((range.start, end, t.unit == Some(TreatmentUnit::EachLetter)));
                            if treats.len() > MAX_TEXT_DEPTH as usize { return Err(CheckError::settled(6, "span nesting depth exceeded")); }
                        }
                        SpanBody::Pen(_) => if !pens.insert(range.start) { return Err(CheckError::settled(36, "repeated S7.2 start")); },
                        SpanBody::Fit(_) => {
                            while fits.last().is_some_and(|top| top.1 <= range.start) { fits.pop(); }
                            if fits.last().is_some_and(|top| top.1 < end) { return Err(CheckError::settled(39, "crossing S7.3 fits")); }
                            fits.push((range.start, end));
                            if fits.len() > MAX_TEXT_DEPTH as usize { return Err(CheckError::settled(6, "span nesting depth exceeded")); }
                        }
                        SpanBody::Upright(_) => uprights.push((range.start, end)),
                        SpanBody::Reading(_) => readings.push((range.start, end)),
                    }
                    spans.push(Span { mark, range, body });
                }
                total_text = ctx.total_text;
                max_media = ctx.max_media;
                for list in [&mut uprights, &mut readings] {
                    if list.windows(2).any(|p| p[0].1 > p[1].0) { return Err(CheckError::settled(39, "overlapping spans")); }
                }
                Ok(())
            })?,
            8 => writing = Some(enum_of(val, &[WritingMode::HorizontalTb, WritingMode::VerticalRl, WritingMode::VerticalLr])?),
            9 => { let nm = exact(val, WireReader::u)?; if nm == 0 { return Err(CheckError::settled(33, "S9 is zero")); } next_mark = Some(nm); }
            _ => return Err(CheckError::settled(8, "unknown S attribute")),
        }
    }

    let (Some(text), Some(fonts), Some(chars), Some(paragraphs), Some(runs), Some(para_rows)) = (text, fonts, chars, paragraphs, runs, para_rows) else {
        return Err(CheckError::settled(29, "missing required S attribute"));
    };
    for c in &chars {
        if c.face >= fonts.len() as u64 || c.stand_in.as_ref().is_some_and(|s| s.face >= fonts.len() as u64) {
            return Err(CheckError::settled(30, "C face outside S2"));
        }
    }
    let mut sum = 0u64;
    for &(len, c_idx) in &runs {
        if len == 0 { return Err(CheckError::settled(33, "S5 zero run")); }
        if c_idx >= chars.len() as u64 { return Err(CheckError::settled(30, "S5 index outside S3")); }
        let n = sum.checked_add(len).and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n <= text.len() && text.is_char_boundary(n))
            .ok_or_else(|| CheckError::settled(31, "S5 exceeds or splits S1"))?;
        sum = n as u64;
    }
    if sum < text.len() as u64 { return Err(CheckError::settled(33, "S5 short partition")); }
    if para_rows.len() != text.bytes().filter(|&b| b == b'\n').count() + 1 { return Err(CheckError::settled(33, "S6 row count")); }
    for &(p, c) in &para_rows {
        if p >= paragraphs.len() as u64 { return Err(CheckError::settled(30, "S6 paragraph outside S4")); }
        if c >= chars.len() as u64 { return Err(CheckError::settled(30, "S6 char outside S3")); }
    }
    if !seen_marks.is_empty() && next_mark.unwrap_or(1) <= max_mark { return Err(CheckError::settled(33, "S9 not above live marks")); }
    Ok((Story { text, fonts: fonts.into(), chars: chars.into(), paragraphs: paragraphs.into(), runs: runs.into(), para_rows: para_rows.into(), spans: spans.into(), writing, next_mark }, max_media))
}

pub(crate) fn decode_story_parsed(data: &[u8], state: &mut CheckState) -> (Option<Story>, Option<u64>) {
    match decode_story_inner(data, state) {
        Ok((s, max_media)) => (Some(s), max_media),
        Err(err) => { state.settle(err.rule, err.message); (None, None) }
    }
}

#[allow(dead_code)]
pub(crate) fn encode_span_body(body: &SpanBody) -> (u8, Vec<u8>) {
    let mut w = WireWriter::new();
    let kind = match body {
        SpanBody::Pair(p) => { w.attr_with(1, 0, |b| b.u(p.seam)); if let Some(k) = p.kern { w.attr_with(2, 0, |b| b.length(k)); } 0 }
        SpanBody::Treatment(t) => {
            if let Some(u) = t.unit { w.attr(1, 0, &[u as u8]); }
            if let Some(p) = t.pivot { w.attr_with(2, 0, |b| { b.byte(p.anchor as u8); b.length(p.inline); b.length(p.descent); }); }
            if let Some(tr) = t.transform { w.attr_with(3, 0, |b| { b.q(tr.scale_inline); b.q(tr.scale_descent); b.q(tr.shear); b.q(tr.turn); }); }
            if let Some([a, c]) = t.offset { w.attr_with(4, 0, |b| { b.length(a); b.length(c); }); }
            if let Some(a) = t.advance { w.attr_with(5, 0, |b| b.length(a)); }
            if let Some(h) = t.hidden { w.attr(6, 0, &[u8::from(h)]); }
            if let Some(o) = t.order { w.attr_with(7, 0, |b| b.z(o)); }
            if let Some(p) = &t.paints { w.attr(8, 0, &vector_records::encode_steps(p)); }
            if let Some(r) = &t.replacement {
                w.attr_with(9, 0, |b| match r {
                    TreatmentReplacement::Glyph { face, gid } => { b.byte(0); b.u(*face); b.u(u64::from(*gid)); }
                    TreatmentReplacement::Drawing { outline, advance } => { b.byte(1); encode_outline(b, outline); b.q(*advance); }
                });
            }
            if let Some(o) = t.opacity { w.attr_with(10, 0, |b| b.q(o)); }
            1
        }
        SpanBody::Pen(p) => {
            if let Some(v) = p.x { w.attr_with(1, 0, |b| b.q(v)); }
            if let Some(v) = p.y { w.attr_with(2, 0, |b| b.q(v)); }
            if let Some(v) = p.dx { w.attr_with(3, 0, |b| b.length(v)); }
            if let Some(v) = p.dy { w.attr_with(4, 0, |b| b.length(v)); }
            if let Some(v) = p.anchor { w.attr(5, 0, &[v as u8]); }
            2
        }
        SpanBody::Fit(f) => { w.attr_with(1, 0, |b| b.q(f.length)); if let Some(a) = f.adjust { w.attr(2, 0, &[a as u8]); } 3 }
        SpanBody::Upright(u) => { w.attr(1, 0, &[u.mode as u8]); 4 }
        SpanBody::Reading(r) => {
            w.attr_with(1, 0, |b| { b.u(r.pairs.len() as u64); for p in r.pairs.iter() { b.u(p.base_len); b.str(&p.text); } });
            if let Some(v) = r.layout { w.attr(2, 0, &[v as u8]); }
            if let Some(v) = r.style { w.attr_with(3, 0, |b| b.u(v)); }
            if let Some(v) = r.side { w.attr(4, 0, &[v as u8]); }
            if let Some(v) = r.overhang { w.attr(5, 0, &[v as u8]); }
            5
        }
    };
    (kind, w.into_bytes())
}

#[allow(dead_code)]
pub(crate) fn encode_story(s: &Story) -> Vec<u8> {
    let mut w = WireWriter::new();
    w.attr(1, 0, s.text.as_bytes());
    w.attr_with(2, 0, |b| { b.u(s.fonts.len() as u64); for d in s.fonts.iter() { b.blob(&encode_font_descriptor(d)); } });
    w.attr_with(3, 0, |b| { b.u(s.chars.len() as u64); for c in s.chars.iter() { b.blob(&encode_char_style(c)); } });
    w.attr_with(4, 0, |b| { b.u(s.paragraphs.len() as u64); for p in s.paragraphs.iter() { b.blob(&encode_paragraph_style(p)); } });
    w.attr_with(5, 0, |b| { b.u(s.runs.len() as u64); for &(l, c) in s.runs.iter() { b.u(l); b.u(c); } });
    w.attr_with(6, 0, |b| { b.u(s.para_rows.len() as u64); for &(p, c) in s.para_rows.iter() { b.u(p); b.u(c); } });
    if !s.spans.is_empty() {
        w.attr_with(7, 0, |b| {
            b.u(s.spans.len() as u64);
            for sp in s.spans.iter() { let (k, body) = encode_span_body(&sp.body); b.u(sp.mark); b.byte(k); b.range(sp.range); b.blob(&body); }
        });
    }
    if let Some(m) = s.writing { w.attr(8, 0, &[m as u8]); }
    if let Some(nm) = s.next_mark { w.attr_with(9, 0, |b| b.u(nm)); }
    w.into_bytes()
}
