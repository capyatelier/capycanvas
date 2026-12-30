use crate::authored::{
    text::*,
    vector::{Fill, Paint, PaintEntry, Style},
};
use crate::color::RgbColor;
use crate::package::{
    text_frame::{decode_frame_parsed, encode_frame},
    text_story::{
        decode_story_parsed, encode_char_style, encode_font_descriptor, encode_paragraph_style,
        encode_story,
    },
};
use std::{collections::{HashMap, HashSet}, sync::Arc};

#[derive(Clone, Debug, PartialEq)]
pub struct StoryClip {
    pub story: Story,
    pub first_complete: bool,
    pub last_complete: bool,
    pub clipped_treatments: Vec<(u64, bool, bool)>,
}

pub fn grapheme_boundaries(text: &str) -> Vec<usize> {
    const { icu_segmenter::GraphemeClusterSegmenter::new() }
        .segment_str(text)
        .collect()
}

pub fn letters_beside(bounds: &[usize], text: &str, seam: usize) -> Option<[usize; 2]> {
    if seam == 0 || seam >= text.len() || !text.is_char_boundary(seam) {
        return None;
    }
    let idx = bounds.binary_search(&seam).ok()?;
    let (start, end) = (*bounds.get(idx.checked_sub(1)?)?, *bounds.get(idx + 1)?);
    let in_line = |s: &str| !s.chars().any(|c| matches!(c, '\n' | '\u{2028}'));
    (in_line(&text[start..seam]) && in_line(&text[seam..end])).then_some([start, end])
}

pub fn normalize_story_input(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => { if chars.peek() == Some(&'\n') { chars.next(); } out.push('\n'); }
            '\u{2029}' => out.push('\n'),
            other => out.push(other),
        }
    }
    out
}

fn is_default_char_paint(style: &Style) -> bool {
    matches!(style.entries.as_ref(),
        [PaintEntry::Fill(Fill { paint: Paint::Color { color, unknown: None }, unknown: None })] if *color == RgbColor::BLACK)
}

fn has_run_relative_gradient(style: &CharStyle) -> bool {
    style.paint.as_ref().is_some_and(|s| s.entries.iter().any(|e| match e {
        PaintEntry::Fill(f) => matches!(&f.paint, Paint::Gradient { gradient, .. } if gradient.box_mode == GradientBox::Run),
        PaintEntry::Stroke(st) => matches!(&st.paint, Paint::Gradient { gradient, .. } if gradient.box_mode == GradientBox::Run),
        PaintEntry::Opaque(_) => false,
    }))
}

pub(crate) fn is_plain_contents_steps(steps: &StepList) -> bool {
    matches!(steps.entries.as_ref(), [StepEntry::Contents { unknown: None }])
}

fn clen(l: Length) -> Length { Length { unit: l.unit, value: canon_f64(l.value) } }
fn zero_opt(l: Option<Length>) -> Option<Length> { l.filter(|v| v.value != 0.0).map(clen) }
fn sort_features(list: &[(Tag4, u32)]) -> Box<[(Tag4, u32)]> { let mut v = list.to_vec(); v.sort_by_key(|(t, _)| t.0); v.into() }
fn sort_axes(list: &[(Tag4, f32)]) -> Box<[(Tag4, f32)]> { let mut v: Vec<_> = list.iter().map(|&(t, x)| (t, canon_f32(x))).collect(); v.sort_by_key(|(t, _)| t.0); v.into() }

pub(crate) fn canonical_font(d: &FontDescriptor) -> FontDescriptor {
    FontDescriptor {
        families: d.families.clone(), subfamily: d.subfamily.clone(), postscript: d.postscript.clone(),
        version: d.version.clone(), weight: d.weight.map(canon_f64).filter(|&v| v != 400.0),
        width: d.width.map(canon_f64).filter(|&v| v != 1.0),
        slant: match d.slant { None | Some(FontSlant::Upright) => None, Some(FontSlant::Italic) => Some(FontSlant::Italic), Some(FontSlant::Oblique(a)) => Some(FontSlant::Oblique(canon_f64(a))) },
        face: d.face.filter(|&v| v != 0), digest: d.digest, catalog: d.catalog.clone(),
    }
}

pub(crate) fn canonical_char(c: &CharStyle) -> CharStyle {
    CharStyle {
        face: c.face, size: c.size.map(canon_f64).filter(|&v| v != 16.0),
        paint: c.paint.as_ref().filter(|s| !is_default_char_paint(s)).cloned(),
        language: c.language.as_deref().map(str::to_ascii_lowercase).filter(|s| s != "und").map(Arc::from),
        tracking: zero_opt(c.tracking), kerning: c.kerning.filter(|&k| k != Kerning::Metrics),
        leading: c.leading.map(clen), baseline_shift: zero_opt(c.baseline_shift),
        scale_x: c.scale_x.map(canon_f64).filter(|&v| v != 1.0), scale_y: c.scale_y.map(canon_f64).filter(|&v| v != 1.0),
        case: c.case.filter(|&v| v != TextCase::Normal), position: c.position.filter(|&v| v != TextPosition::Normal),
        synthesis: c.synthesis.filter(|&v| v != 0), decoration: c.decoration.filter(|&v| v != 0),
        orientation: c.orientation.filter(|&v| v != GlyphOrientation::Mixed),
        features: c.features.as_ref().filter(|l| !l.is_empty()).map(|l| sort_features(l)),
        axes: c.axes.as_ref().filter(|l| !l.is_empty()).map(|l| sort_axes(l)),
        optical_size: c.optical_size.filter(|&v| v != OpticalSize::Auto),
        overlap: c.overlap.filter(|&v| v != OverlapMode::Joined), emphasis: c.emphasis.clone(),
        digits: c.digits.filter(|&v| v != DigitStyle::AsTyped),
        underline_side: c.underline_side.filter(|&v| v != UnderlineSide::Auto),
        stand_in: c.stand_in.as_ref().map(|s| Box::new(StandIn {
            face: s.face, size_ratio: canon_f64(s.size_ratio), width_ratio: canon_f64(s.width_ratio),
            axes: sort_axes(&s.axes), features: sort_features(&s.features), synthesis: s.synthesis,
            language: s.language.as_deref().map(str::to_ascii_lowercase).map(Arc::from), case: s.case,
        })),
    }
}

pub(crate) fn canonical_paragraph(p: &ParagraphStyle) -> ParagraphStyle {
    ParagraphStyle {
        alignment: p.alignment.filter(|&v| v != TextAlign::Start), last_line: p.last_line.filter(|&v| v != TextAlign::Start),
        direction: p.direction.filter(|&v| v != TextDirection::Auto),
        first_indent: zero_opt(p.first_indent), start_indent: zero_opt(p.start_indent), end_indent: zero_opt(p.end_indent),
        spacing: p.spacing.map(|[a, b]| [clen(a), clen(b)]).filter(|[a, b]| a.value != 0.0 || b.value != 0.0),
        auto_leading: p.auto_leading.map(canon_f64).filter(|&v| v != 1.2),
        breaks: p.breaks.filter(|&v| v != LineBreaks::Ordinary), hyphens: p.hyphens.filter(|&v| v != Hyphens::Off),
        mixed_sizes: p.mixed_sizes, upright_numbers: p.upright_numbers.filter(|&v| v != (0, false)),
        break_rules: p.break_rules.filter(|&v| v != BreakRules::Auto), hanging_stops: p.hanging_stops.filter(|&v| v != HangingStops::Off),
        punctuation_width: p.punctuation_width.filter(|&v| v != PunctuationWidth::Auto),
        gap_beside_latin: p.gap_beside_latin.map(clen), korean_breaks: p.korean_breaks.filter(|&v| v != KoreanBreaks::Words),
        justification: p.justification.filter(|&v| v != Justification::Auto),
    }
}

fn canonical_span_body(body: &SpanBody) -> SpanBody {
    match body {
        SpanBody::Pair(p) => SpanBody::Pair(PairSpan { seam: p.seam, kern: p.kern.map(clen) }),
        SpanBody::Treatment(t) => SpanBody::Treatment(Box::new(TreatmentSpan {
            unit: t.unit.filter(|&u| u != TreatmentUnit::Whole),
            pivot: t.pivot.map(|p| TreatmentPivot { anchor: p.anchor, inline: clen(p.inline), descent: clen(p.descent) })
                .filter(|p| !(p.anchor == PivotAnchor::BaselineStart && p.inline.value == 0.0 && p.descent.value == 0.0)),
            transform: t.transform.map(|tr| TreatmentTransform { scale_inline: canon_f64(tr.scale_inline), scale_descent: canon_f64(tr.scale_descent), shear: canon_f64(tr.shear), turn: canon_f64(tr.turn) })
                .filter(|tr| !(tr.scale_inline == 1.0 && tr.scale_descent == 1.0 && tr.shear == 0.0 && tr.turn == 0.0)),
            offset: t.offset.map(|[a, b]| [clen(a), clen(b)]).filter(|[a, b]| a.value != 0.0 || b.value != 0.0),
            advance: zero_opt(t.advance), hidden: t.hidden.filter(|&h| h), order: t.order.filter(|&o| o != 0),
            paints: t.paints.as_ref().filter(|s| !is_plain_contents_steps(s)).cloned(),
            replacement: t.replacement.as_ref().map(|r| match r {
                TreatmentReplacement::Glyph { face, gid } => TreatmentReplacement::Glyph { face: *face, gid: *gid },
                TreatmentReplacement::Drawing { outline, advance } => TreatmentReplacement::Drawing { outline: outline.clone(), advance: canon_f64(*advance) },
            }),
            opacity: t.opacity.map(canon_f64).filter(|&o| o != 1.0),
        })),
        SpanBody::Pen(p) => SpanBody::Pen(PenSpan { x: p.x.map(canon_f64), y: p.y.map(canon_f64), dx: zero_opt(p.dx), dy: zero_opt(p.dy), anchor: p.anchor }),
        SpanBody::Fit(f) => SpanBody::Fit(FitSpan { length: canon_f64(f.length), adjust: f.adjust.filter(|&a| a != FitAdjust::Spacing) }),
        SpanBody::Upright(u) => SpanBody::Upright(*u),
        SpanBody::Reading(r) => SpanBody::Reading(ReadingSpan {
            pairs: r.pairs.clone(), layout: r.layout.filter(|&v| v != ReadingLayout::Apart),
            style: r.style, side: r.side.filter(|&v| v != ReadingSide::Auto), overhang: r.overhang.filter(|&v| v != ReadingOverhang::Auto),
        }),
    }
}

pub fn canonical_frame(f: &Frame) -> Frame {
    let op = |o: &Operand| match o {
        Operand::Owned { geometry, rule, transform } => Operand::Owned { geometry: geometry.clone(), rule: *rule, transform: transform.canonical() },
        Operand::Linked { link, part_key } => Operand::Linked { link: *link, part_key: *part_key },
    };
    Frame {
        kind: f.kind, size: f.size.map(|xy| xy.map(canon_f64)), curve: f.curve.clone(),
        start: f.start.map(clen).filter(|l| !(l.unit == LengthUnit::Px && l.value == 0.0)), end: f.end.map(clen),
        path_flags: f.path_flags.filter(|&fl| fl != 0), path_align: f.path_align.filter(|&a| a != PathAlign::Baseline),
        block_align: f.block_align.filter(|&a| a != BlockAlign::Start), sizing: f.sizing.filter(|&s| s != BoxSizing::Fixed),
        regions: f.regions.as_ref().map(|regs| regs.iter().map(|r| Region {
            operands: r.operands.iter().map(op).collect(),
            padding: match r.padding { Padding::Edges(e) => Padding::Edges(e.map(canon_f64)), Padding::Disk(d) => Padding::Disk(canon_f64(d)) },
        }).collect()),
        exclusions: f.exclusions.as_ref().filter(|e| !e.is_empty()).map(|exs| exs.iter().map(|e| Exclusion { operand: op(&e.operand), distance: canon_f64(e.distance) }).collect()),
        fit: f.fit.map(|fit| FrameFit { mode: fit.mode, min_ratio: canon_f64(fit.min_ratio), max_ratio: canon_f64(fit.max_ratio) })
            .filter(|fit| !(fit.mode == FitMode::Fixed && fit.min_ratio == 1.0 && fit.max_ratio == 1.0)),
    }
}

impl Frame {
    pub(crate) fn canonical_encode_parsed(&self) -> Result<(Vec<u8>, Frame, Option<u64>), &'static str> {
        let bytes = encode_frame(&canonical_frame(self));
        if bytes.len() > MAX_FRAME_BYTES { return Err("Text frame exceeds 16 MiB admission"); }
        let mut st = CheckState::default();
        let (parsed, max_link) = decode_frame_parsed(&bytes, &mut st);
        if st.is_settled() || parsed.is_none() { return Err(st.primary.map_or("Invalid text frame", |e| e.message)); }
        Ok((bytes, parsed.unwrap(), max_link))
    }

    pub fn canonical_encode(&self) -> Result<Vec<u8>, &'static str> {
        Ok(self.canonical_encode_parsed()?.0)
    }
}

#[derive(Default)]
struct Interner {
    fonts: Vec<FontDescriptor>, font_map: HashMap<Vec<u8>, u64>,
    chars: Vec<CharStyle>, char_map: HashMap<Vec<u8>, u64>,
    paragraphs: Vec<ParagraphStyle>, para_map: HashMap<Vec<u8>, u64>,
}

impl Interner {
    fn put<T>(table: &mut Vec<T>, map: &mut HashMap<Vec<u8>, u64>, val: T, key: Vec<u8>, err: &'static str) -> Result<u64, &'static str> {
        if let Some(&idx) = map.get(&key) { return Ok(idx); }
        if table.len() >= MAX_SMALL_TABLE { return Err(err); }
        let idx = table.len() as u64;
        table.push(val);
        map.insert(key, idx);
        Ok(idx)
    }
    fn font(&mut self, d: &FontDescriptor) -> Result<u64, &'static str> {
        let d = canonical_font(d);
        let key = encode_font_descriptor(&d);
        Self::put(&mut self.fonts, &mut self.font_map, d, key, "Story font table exceeds admission")
    }
    fn char(&mut self, c: &CharStyle, src_fonts: &[FontDescriptor]) -> Result<u64, &'static str> {
        let mut c = canonical_char(c);
        let mut err = None;
        c.remap_faces(|fi| match usize::try_from(fi).ok().and_then(|i| src_fonts.get(i)) {
            Some(fd) => self.font(fd).unwrap_or_else(|e| { err = Some(e); 0 }),
            None => { err = Some("Character style names a missing font"); 0 }
        });
        if let Some(e) = err { return Err(e); }
        let key = encode_char_style(&c);
        Self::put(&mut self.chars, &mut self.char_map, c, key, "Story character style table exceeds admission")
    }
    fn para(&mut self, p: &ParagraphStyle) -> Result<u64, &'static str> {
        let p = canonical_paragraph(p);
        let key = encode_paragraph_style(&p);
        Self::put(&mut self.paragraphs, &mut self.para_map, p, key, "Story paragraph style table exceeds admission")
    }
}

fn paragraph_bounds(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (i, b) in text.bytes().enumerate() { if b == b'\n' { out.push((start, i + 1)); start = i + 1; } }
    out.push((start, text.len()));
    out
}

type CanonStory = (Story, Option<u64>, CheckState, Vec<u8>);

fn canonicalize_story(
    text: Arc<str>,
    tables: (&[FontDescriptor], &[CharStyle], &[ParagraphStyle]),
    raw_runs: &[(u64, u64)],
    raw_para_rows: &[(u64, u64)],
    mut spans: Vec<Span>,
    writing: Option<WritingMode>,
    next_mark: Option<u64>,
) -> Result<CanonStory, &'static str> {
    let (src_fonts, src_chars, src_paras) = tables;
    let mut intern = Interner::default();
    let bounds = paragraph_bounds(&text);
    if raw_para_rows.len() != bounds.len() { return Err("Story paragraph row count mismatch"); }
    if raw_para_rows.len() > MAX_LIST { return Err("Story paragraph rows exceed admission"); }

    let (mut run_cursor, mut run_offset) = (0usize, 0usize);
    let mut runs: Vec<(u64, u64)> = Vec::with_capacity(raw_runs.len());
    let mut para_rows: Vec<(u64, u64)> = Vec::with_capacity(raw_para_rows.len());
    for (&(p_start, p_end), &(old_p, old_ins_c)) in bounds.iter().zip(raw_para_rows) {
        let p_ref = usize::try_from(old_p).ok().and_then(|i| src_paras.get(i)).ok_or("Missing paragraph style")?;
        let ins_ref = usize::try_from(old_ins_c).ok().and_then(|i| src_chars.get(i)).ok_or("Missing insertion style")?;
        para_rows.push((intern.para(p_ref)?, intern.char(ins_ref, src_fonts)?));
        let mut pos = p_start;
        while pos < p_end {
            let &(r_len, old_c) = raw_runs.get(run_cursor).ok_or("Story runs do not cover text")?;
            let take = (r_len as usize - run_offset).min(p_end - pos);
            let c_ref = usize::try_from(old_c).ok().and_then(|i| src_chars.get(i)).ok_or("Missing character style")?;
            let new_c = intern.char(c_ref, src_fonts)?;
            if (run_offset > 0 || !has_run_relative_gradient(&intern.chars[new_c as usize]))
                && let Some(last) = runs.last_mut() && last.1 == new_c
            {
                last.0 += take as u64;
            } else {
                runs.push((take as u64, new_c));
            }
            pos += take;
            run_offset += take;
            if run_offset == r_len as usize { run_cursor += 1; run_offset = 0; }
        }
    }
    if runs.len() > MAX_LIST || spans.len() > MAX_LIST { return Err("Story table exceeds admission"); }
    spans.sort_by(|a, b| a.range.start.cmp(&b.range.start).then_with(|| b.range.len.cmp(&a.range.len)));
    for sp in &mut spans {
        sp.body = canonical_span_body(&sp.body);
        match &mut sp.body {
            SpanBody::Treatment(t) => if let Some(TreatmentReplacement::Glyph { face, .. }) = &mut t.replacement {
                let fd = usize::try_from(*face).ok().and_then(|i| src_fonts.get(i)).ok_or("Missing replacement font")?;
                *face = intern.font(fd)?;
            },
            SpanBody::Reading(r) => if let Some(c_idx) = &mut r.style {
                let c_ref = usize::try_from(*c_idx).ok().and_then(|i| src_chars.get(i)).ok_or("Missing reading style")?;
                *c_idx = intern.char(c_ref, src_fonts)?;
            },
            _ => {}
        }
    }
    let next_mark = (!(spans.is_empty() && next_mark.unwrap_or(1) <= 1)).then(|| next_mark.unwrap_or(1));
    let story = Story {
        text, fonts: intern.fonts.into(), chars: intern.chars.into(), paragraphs: intern.paragraphs.into(),
        runs: runs.into(), para_rows: para_rows.into(), spans: spans.into(),
        writing: writing.filter(|&w| w != WritingMode::HorizontalTb),
        next_mark,
    };
    let bytes = encode_story(&story);
    if bytes.len() > MAX_STORY_BYTES { return Err("Story exceeds 16 MiB admission"); }
    let mut st = CheckState::default();
    let (decoded, max_media) = decode_story_parsed(&bytes, &mut st);
    if st.is_settled() || decoded.is_none() { return Err(st.primary.map_or("Edited story violates admission rules", |e| e.message)); }
    Ok((decoded.unwrap(), max_media, st, bytes))
}

pub fn is_line_break(letter: char) -> bool { matches!(letter, '\n' | '\u{2028}') }

fn is_empty_line(text: &str, at: usize) -> bool {
    (at == 0 || text.as_bytes()[at - 1] == b'\n') && (at == text.len() || text.as_bytes()[at] == b'\n')
}

fn para_of(text: &str, at: usize) -> usize { text[..at].bytes().filter(|&b| b == b'\n').count() }

fn check_range(text: &str, start: usize, end: usize) -> Result<(), &'static str> {
    if start > end || end > text.len() || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return Err("Edit range is not on UTF-8 scalar boundaries");
    }
    Ok(())
}

fn map_start(x: usize, s: usize, e: usize, ins: usize) -> usize {
    if x < s { x } else if s == e { x + ins } else if x <= e { s + ins } else { x - (e - s) + ins }
}
fn map_end(x: usize, s: usize, e: usize, ins: usize) -> usize {
    if x <= s { x } else if s == e { x + ins } else if x <= e { s } else { x - (e - s) + ins }
}
fn alloc_mark(next_mark: &mut u64) -> Result<u64, &'static str> {
    if *next_mark == 0 || *next_mark == u64::MAX { return Err("Story mark counter exhausted"); }
    let m = *next_mark;
    *next_mark = m + 1;
    Ok(m)
}

fn slice_runs(runs: &[(u64, u64)], start: usize, end: usize) -> Vec<(u64, u64)> {
    let (mut out, mut pos) = (Vec::new(), 0usize);
    for &(len, c) in runs {
        let next = pos + len as usize;
        let (a, b) = (pos.max(start), next.min(end));
        if a < b { out.push(((b - a) as u64, c)); }
        pos = next;
    }
    out
}

fn split_nonempty_around_breaks(s: &str, base: usize) -> Vec<(usize, usize)> {
    let (mut out, mut seg) = (Vec::new(), 0usize);
    for (i, ch) in s.char_indices() {
        if ch == '\n' || ch == '\u{2028}' {
            if seg < i { out.push((base + seg, base + i)); }
            seg = i + ch.len_utf8();
        }
    }
    if seg < s.len() { out.push((base + seg, base + s.len())); }
    out
}

fn update_spans_for_replace(
    spans: &[Span], old_text: &str, new_text: &str, start: usize, end: usize, inserted: &str, next_mark: &mut u64,
) -> Result<Vec<Span>, &'static str> {
    let (ins, del) = (inserted.len(), end - start);
    if del == 0 && ins == 0 { return Ok(spans.to_vec()); }
    let (mut old_bounds, mut new_bounds) = (None, None);
    let (mut used, mut moved) = (HashSet::new(), Vec::new());
    let mut out = Vec::with_capacity(spans.len());
    let pair_span = |mark, ns, nm, ne, kern| Span {
        mark, range: TextRange::new(ns as u64, (ne - ns) as u64), body: SpanBody::Pair(PairSpan { seam: (nm - ns) as u64, kern }),
    };
    for sp in spans {
        let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
        match &sp.body {
            SpanBody::Pair(pair) => {
                let old_b = old_bounds.get_or_insert_with(|| grapheme_boundaries(old_text));
                let (gs, gm, ge) = (old_b.partition_point(|&p| p <= s).saturating_sub(1), old_b.partition_point(|&p| p < s + pair.seam as usize), old_b.partition_point(|&p| p < e));
                let (shift_s, touched) = (if end <= s { s - del + ins } else { s }, old_b[gs] <= end && start <= old_b[ge]);
                let shift_m = shift_s + pair.seam as usize;
                let two = gs < gm && gm < ge && ge < old_b.len();
                let mapped = (touched && two).then(|| {
                    let new_b = new_bounds.get_or_insert_with(|| grapheme_boundaries(new_text));
                    let mut first = None;
                    for (offset, &x) in old_b[gs..ge].iter().enumerate() {
                        if start < x + old_text[x..].chars().next().map_or(0, char::len_utf8) && end > x { return None; }
                        let ng = new_b.partition_point(|&p| p <= if end <= x { x - del + ins } else { x }).checked_sub(1)?;
                        if ng != *first.get_or_insert(ng) + offset { return None; }
                    }
                    let ga = first.filter(|&ga| ga + ge - gs < new_b.len())?;
                    let (ns, nm, ne) = (new_b[ga], new_b[ga + gm - gs], new_b[ga + ge - gs]);
                    (ns < nm && nm < ne && !has_hard_break(&new_text[ns..ne])).then_some((ns, nm, ne))
                }).flatten();
                if let Some((ns, nm, ne)) = mapped {
                    if nm != shift_m { moved.push((sp, pair, (ns, nm, ne), shift_s, shift_m)); }
                    else if used.insert(nm) { out.push(pair_span(sp.mark, ns, nm, ne, pair.kern)); }
                } else if (!touched || (!two && (end <= s || start >= e))) && used.insert(shift_m) {
                    out.push(pair_span(sp.mark, shift_s, shift_m, shift_s + sp.range.len as usize, pair.kern));
                }
            }
            SpanBody::Treatment(t) => {
                let (ns, ne) = (map_start(s, start, end, ins), map_end(e, start, end, ins));
                if ns < ne {
                    let touched = if start == end { s < start && start < e } else { start < e && end > s };
                    let mut nt = (**t).clone();
                    if touched { nt.replacement = None; }
                    out.push(Span { mark: sp.mark, range: TextRange::new(ns as u64, (ne - ns) as u64), body: SpanBody::Treatment(Box::new(nt)) });
                }
            }
            SpanBody::Pen(_) => {
                let anchor_len = old_text[s..].chars().next().map_or(0, char::len_utf8);
                if !(start < s + anchor_len && end > s) {
                    let ns = if end <= s { s - del + ins } else { s };
                    out.push(Span { mark: sp.mark, range: TextRange::new(ns as u64, anchor_len as u64), body: sp.body.clone() });
                }
            }
            SpanBody::Fit(_) | SpanBody::Upright(_) => {
                let (ns, ne) = (map_start(s, start, end, ins), map_end(e, start, end, ins));
                if ns < ne && !has_hard_break(&new_text[ns..ne]) {
                    out.push(Span { mark: sp.mark, range: TextRange::new(ns as u64, (ne - ns) as u64), body: sp.body.clone() });
                }
            }
            SpanBody::Reading(r) => {
                if end <= s { out.push(Span { mark: sp.mark, range: TextRange::new((s - del + ins) as u64, sp.range.len), body: sp.body.clone() }); continue; }
                if start >= e { out.push(sp.clone()); continue; }
                let (mut bounds, mut cur) = (Vec::with_capacity(r.pairs.len()), s);
                for p in r.pairs.iter() { let nxt = cur + p.base_len as usize; bounds.push((cur, nxt)); cur = nxt; }
                let mut pieces = Vec::<(usize, Vec<ReadingPair>)>::new();
                if start == end && let Some(sj) = bounds.iter().enumerate().skip(1).find_map(|(j, &(ps, _))| (ps == start).then_some(j)) {
                    pieces.push((s, r.pairs[..sj].to_vec()));
                    pieces.push((start + ins, r.pairs[sj..].to_vec()));
                } else if let Some(j) = bounds.iter().position(|&(ps, pe)| ps <= start && end <= pe && !(start == ps && end == pe)) {
                    let (ps, new_pe) = (bounds[j].0, bounds[j].1 - del + ins);
                    if !has_hard_break(&new_text[ps..new_pe]) {
                        let mut pairs = r.pairs.to_vec();
                        pairs[j] = ReadingPair { base_len: (new_pe - ps) as u64, text: Arc::from("") };
                        pieces.push((s, pairs));
                    } else {
                        let segs = split_nonempty_around_breaks(&new_text[ps..new_pe], ps);
                        let (mut lp, mut rp) = (r.pairs[..j].to_vec(), r.pairs[j + 1..].to_vec());
                        let has_first = segs.first().is_some_and(|&(fs, _)| fs == ps);
                        if has_first { lp.push(ReadingPair { base_len: (segs[0].1 - segs[0].0) as u64, text: Arc::from("") }); }
                        if !lp.is_empty() { pieces.push((s, lp)); }
                        let has_last = segs.last().is_some_and(|&(_, le)| le == new_pe) && !(segs.len() == 1 && has_first);
                        let mid_end = segs.len().saturating_sub(usize::from(has_last));
                        for &(ms, me) in &segs[usize::from(has_first)..mid_end.max(usize::from(has_first))] {
                            pieces.push((ms, vec![ReadingPair { base_len: (me - ms) as u64, text: Arc::from("") }]));
                        }
                        if has_last {
                            let &(ls, le) = segs.last().unwrap();
                            rp.insert(0, ReadingPair { base_len: (le - ls) as u64, text: Arc::from("") });
                            pieces.push((ls, rp));
                        } else if !rp.is_empty() { pieces.push((new_pe, rp)); }
                    }
                } else {
                    let (mut ls, mut lp, mut rs, mut rp) = (None, Vec::new(), None, Vec::new());
                    for (pair, &(ps, pe)) in r.pairs.iter().zip(&bounds) {
                        if pe <= start { ls.get_or_insert(ps); lp.push(pair.clone()); }
                        else if ps < start { ls.get_or_insert(ps); lp.push(ReadingPair { base_len: (start - ps) as u64, text: Arc::from("") }); }
                        if ps >= end { rs.get_or_insert(ps - del + ins); rp.push(pair.clone()); }
                        else if pe > end { rs.get_or_insert(start + ins); rp.push(ReadingPair { base_len: (pe - end) as u64, text: Arc::from("") }); }
                    }
                    let le = ls.map(|x| x + lp.iter().map(|p| p.base_len as usize).sum::<usize>());
                    if let (Some(x), Some(xe), Some(y)) = (ls, le, rs) && xe == y {
                        lp.extend(rp);
                        pieces.push((x, lp));
                    } else {
                        if let Some(x) = ls { pieces.push((x, lp)); }
                        if let Some(y) = rs { pieces.push((y, rp)); }
                    }
                }
                let mut used_orig = false;
                for (ps, pairs) in pieces {
                    if pairs.is_empty() { continue; }
                    let len: u64 = pairs.iter().map(|p| p.base_len).sum();
                    let mark = if !used_orig { used_orig = true; sp.mark } else { alloc_mark(next_mark)? };
                    out.push(Span { mark, range: TextRange::new(ps as u64, len), body: SpanBody::Reading(ReadingSpan { pairs: pairs.into(), layout: r.layout, style: r.style, side: r.side, overhang: r.overhang }) });
                }
            }
        }
    }
    for (sp, pair, (ns, nm, ne), shift_s, shift_m) in moved {
        if used.insert(nm) { out.push(pair_span(sp.mark, ns, nm, ne, pair.kern)); }
        else if (end <= sp.range.start as usize || start >= (sp.range.start + sp.range.len) as usize) && used.insert(shift_m) {
            out.push(pair_span(sp.mark, shift_s, shift_m, shift_s + sp.range.len as usize, pair.kern));
        }
    }
    Ok(out)
}

fn treatments_can_coexist(earlier: (TextRange, &TreatmentSpan), later: (TextRange, &TreatmentSpan)) -> bool {
    let (s1, e1) = (earlier.0.start, earlier.0.start + earlier.0.len);
    let (s2, e2) = (later.0.start, later.0.start + later.0.len);
    if e1 <= s2 || e2 <= s1 { return true; }
    if s1 <= s2 && e2 <= e1 { return earlier.1.unit != Some(TreatmentUnit::EachLetter); }
    if s2 <= s1 && e1 <= e2 { return later.1.unit != Some(TreatmentUnit::EachLetter); }
    false
}

fn span_conflicts(existing: &[Span], cand: &Span) -> bool {
    let (cs, ce) = (cand.range.start, cand.range.start + cand.range.len);
    existing.iter().any(|sp| {
        let (s, e) = (sp.range.start, sp.range.start + sp.range.len);
        let overlap = cs < e && s < ce;
        let nested = (cs >= s && ce <= e) || (s >= cs && e <= ce);
        match (&sp.body, &cand.body) {
            (SpanBody::Upright(_), SpanBody::Upright(_)) | (SpanBody::Reading(_), SpanBody::Reading(_)) => overlap,
            (SpanBody::Fit(_), SpanBody::Fit(_)) => overlap && !nested,
            (SpanBody::Pair(a), SpanBody::Pair(b)) => s + a.seam == cs + b.seam,
            (SpanBody::Pen(_), SpanBody::Pen(_)) => cs == s,
            (SpanBody::Treatment(a), SpanBody::Treatment(b)) => !treatments_can_coexist((sp.range, a), (cand.range, b)),
            _ => false,
        }
    })
}

impl Story {
    pub fn plain(
        words: &str,
        font: FontDescriptor,
        mut char_style: CharStyle,
        para_style: ParagraphStyle,
        writing: WritingMode,
    ) -> Result<Story, &'static str> {
        let norm = normalize_story_input(words);
        if norm.len() > MAX_STORY_TEXT { return Err("Story text exceeds 4 MiB admission"); }
        char_style.face = 0;
        let runs: Vec<(u64, u64)> = if norm.is_empty() { Vec::new() } else { vec![(norm.len() as u64, 0)] };
        let para_count = norm.bytes().filter(|&b| b == b'\n').count() + 1;
        let para_rows = vec![(0u64, 0u64); para_count];
        Ok(canonicalize_story(norm.into(), (&[font], &[char_style], &[para_style]), &runs, &para_rows, Vec::new(), Some(writing), None)?.0)
    }

    fn next_mark_seed(&self) -> u64 {
        self.next_mark.unwrap_or(1).max(self.spans.iter().map(|s| s.mark.saturating_add(1)).max().unwrap_or(1))
    }

    pub(crate) fn canonical_encode_resource(&self) -> Result<crate::authored::Resource<[u8]>, &'static str> {
        let (story, max_media, st, bytes) = canonicalize_story(self.text.clone(), (&self.fonts, &self.chars, &self.paragraphs), &self.runs, &self.para_rows, self.spans.to_vec(), self.writing, self.next_mark)?;
        let res = crate::authored::Resource::from(bytes);
        res.set_parsed::<crate::package::text_frame::CachedStory>((Some(Arc::new(story)), max_media, st));
        Ok(res)
    }

    pub fn canonical_encode(&self) -> Result<Vec<u8>, &'static str> {
        Ok(canonicalize_story(self.text.clone(), (&self.fonts, &self.chars, &self.paragraphs), &self.runs, &self.para_rows, self.spans.to_vec(), self.writing, self.next_mark)?.3)
    }

    pub fn shaping_style_tables(&self) -> [Vec<Vec<u8>>; 3] {
        let shape_char = |c: &CharStyle| {
            let CharStyle {
                size: _, paint: _, tracking: _, leading: _, baseline_shift: _,
                position: _, decoration: _, overlap: _, underline_side: _,
                face, language, kerning, scale_x, scale_y, case, synthesis,
                orientation, features, axes, optical_size, emphasis, digits, stand_in,
            } = c;
            encode_char_style(&CharStyle {
                face: *face, language: language.clone(), kerning: *kerning,
                scale_x: *scale_x, scale_y: *scale_y, case: *case, synthesis: *synthesis,
                orientation: *orientation, features: features.clone(), axes: axes.clone(),
                optical_size: *optical_size, emphasis: emphasis.clone(), digits: *digits,
                stand_in: stand_in.clone(), ..CharStyle::default()
            })
        };
        let shape_para = |p: &ParagraphStyle| {
            let ParagraphStyle {
                direction, upright_numbers, break_rules, korean_breaks,
                alignment: _, last_line: _, first_indent: _, start_indent: _, end_indent: _,
                spacing: _, auto_leading: _, breaks: _, hyphens: _, mixed_sizes: _,
                hanging_stops: _, punctuation_width: _, gap_beside_latin: _, justification: _,
            } = p;
            encode_paragraph_style(&ParagraphStyle {
                direction: *direction, upright_numbers: *upright_numbers,
                break_rules: *break_rules, korean_breaks: *korean_breaks,
                ..ParagraphStyle::default()
            })
        };
        [
            self.fonts.iter().map(encode_font_descriptor).collect(),
            self.chars.iter().map(shape_char).collect(),
            self.paragraphs.iter().map(shape_para).collect(),
        ]
    }

    pub fn encode_span_body(body: &SpanBody) -> (u8, Vec<u8>) {
        crate::package::text_story::encode_span_body(body)
    }

    pub fn is_empty_line(&self, at: usize) -> bool { is_empty_line(&self.text, at) }

    pub fn typing_style(&self, start: usize, end: usize) -> u64 {
        let on_line = |ch: Option<char>| ch.is_some_and(|ch| ch != '\n');
        let letter = if let Some(first) = self.text[start..end].find(|ch| !is_line_break(ch)) { Some(start + first) }
            else if on_line(self.text[..start].chars().next_back()) { Some(start - 1) }
            else { Some(end).filter(|&end| !self.is_empty_line(start) && on_line(self.text[end..].chars().next())) };
        letter.and_then(|at| self.run_style(at)).unwrap_or_else(|| self.para_rows[para_of(&self.text, start)].1)
    }

    fn run_style(&self, at: usize) -> Option<u64> {
        let mut next = 0;
        self.runs.iter().find(|&&(len, _)| { next += len as usize; at < next }).map(|&(_, style)| style)
    }

    pub fn replace_range(&self, start: usize, end: usize, inserted: &str, style: Option<&CharStyle>, style_fonts: &[FontDescriptor]) -> Result<Story, &'static str> {
        check_range(&self.text, start, end)?;
        let norm = normalize_story_input(inserted);
        let new_len = self.text.len() - (end - start) + norm.len();
        if new_len > MAX_STORY_TEXT { return Err("Story text exceeds 4 MiB admission"); }

        let (mut fonts, mut chars) = (self.fonts.to_vec(), self.chars.to_vec());
        let typing_c = match style {
            Some(c) => {
                let (mut c, mut err) = (c.clone(), None);
                c.remap_faces(|fi| match usize::try_from(fi).ok().and_then(|i| style_fonts.get(i)) {
                    Some(fd) => { let idx = fonts.len() as u64; fonts.push(fd.clone()); idx }
                    None => { err = Some("Typing style names a missing font"); 0 }
                });
                if let Some(e) = err { return Err(e); }
                let idx = chars.len() as u64; chars.push(c); idx
            }
            None => self.typing_style(start, end),
        };
        let mut new_text = String::with_capacity(new_len);
        new_text.push_str(&self.text[..start]); new_text.push_str(&norm); new_text.push_str(&self.text[end..]);
        let mut runs = slice_runs(&self.runs, 0, start);
        if !norm.is_empty() { runs.push((norm.len() as u64, typing_c)); }
        runs.extend(slice_runs(&self.runs, end, self.text.len()));

        let (first_p, last_p) = (para_of(&self.text, start), para_of(&self.text, end));
        let added_lfs = norm.bytes().filter(|&b| b == b'\n').count();
        let mut para_rows = Vec::with_capacity(self.para_rows.len() - (last_p - first_p) + added_lfs);
        para_rows.extend_from_slice(&self.para_rows[..=first_p]);
        for _ in 0..added_lfs { para_rows.push((self.para_rows[first_p].0, typing_c)); }
        para_rows.extend_from_slice(&self.para_rows[last_p + 1..]);
        if is_empty_line(&new_text, start) { para_rows[first_p].1 = typing_c; }

        let mut next_mark = self.next_mark_seed();
        let spans = update_spans_for_replace(&self.spans, &self.text, &new_text, start, end, &norm, &mut next_mark)?;
        Ok(canonicalize_story(new_text.into(), (&fonts, &chars, &self.paragraphs), &runs, &para_rows, spans, self.writing, Some(next_mark))?.0)
    }

    pub fn restyle_chars(&self, start: usize, end: usize, mut update: impl FnMut(&mut CharStyle, &mut Vec<FontDescriptor>)) -> Result<Story, &'static str> {
        check_range(&self.text, start, end)?;
        let (mut fonts, mut chars, mut para_rows) = (self.fonts.to_vec(), self.chars.to_vec(), self.para_rows.to_vec());
        let mut restyled = |style: u64| {
            let mut c = chars[style as usize].clone();
            update(&mut c, &mut fonts);
            chars.push(c);
            chars.len() as u64 - 1
        };
        let mut runs = slice_runs(&self.runs, 0, start);
        runs.extend(slice_runs(&self.runs, start, end).into_iter().map(|(len, style)| (len, restyled(style))));
        runs.extend(slice_runs(&self.runs, end, self.text.len()));
        let caret_line = (start == end).then(|| para_of(&self.text, start));
        for (line, (row, (from, _))) in para_rows.iter_mut().zip(paragraph_bounds(&self.text)).enumerate() {
            let blank = || from >= start && (from < end || end == self.text.len()) && is_empty_line(&self.text, from);
            if caret_line.map_or_else(blank, |caret| caret == line) { row.1 = restyled(row.1); }
        }
        Ok(canonicalize_story(self.text.clone(), (&fonts, &chars, &self.paragraphs), &runs, &para_rows, self.spans.to_vec(), self.writing, self.next_mark)?.0)
    }

    pub fn restyle_paragraphs(&self, start: usize, end: usize, mut update: impl FnMut(&mut ParagraphStyle)) -> Result<Story, &'static str> {
        check_range(&self.text, start, end)?;
        let (first_p, last_p) = (para_of(&self.text, start), para_of(&self.text, end));
        let (mut paragraphs, mut para_rows) = (self.paragraphs.to_vec(), self.para_rows.to_vec());
        for row in &mut para_rows[first_p..=last_p] {
            let mut p = paragraphs[row.0 as usize].clone();
            update(&mut p);
            row.0 = paragraphs.len() as u64; paragraphs.push(p);
        }
        Ok(canonicalize_story(self.text.clone(), (&self.fonts, &self.chars, &paragraphs), &self.runs, &para_rows, self.spans.to_vec(), self.writing, self.next_mark)?.0)
    }

    pub fn copy_range(&self, start: usize, end: usize) -> Result<StoryClip, &'static str> {
        check_range(&self.text, start, end)?;
        let slice = &self.text[start..end];
        let (first_p, last_p) = (para_of(&self.text, start), para_of(&self.text, end));
        let at_start = start == 0 || self.text.as_bytes()[start - 1] == b'\n';
        let at_end = end == self.text.len() || (!slice.ends_with('\n') && self.text.as_bytes()[end] == b'\n');
        let first_complete = !slice.is_empty() && at_start && (slice.contains('\n') || at_end);
        let last_complete = !slice.is_empty() && at_end && (slice.contains('\n') || at_start);
        let (mut next_mark, mut spans, mut clipped_treatments) = (1u64, Vec::new(), Vec::new());
        for sp in self.spans.iter() {
            let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
            match &sp.body {
                SpanBody::Pair(_) | SpanBody::Fit(_) | SpanBody::Upright(_) if s >= start && e <= end => {
                    spans.push(Span { mark: alloc_mark(&mut next_mark)?, range: TextRange::new((s - start) as u64, sp.range.len), body: sp.body.clone() });
                }
                SpanBody::Pen(_) => {
                    let anchor_len = self.text[s..].chars().next().map_or(0, char::len_utf8);
                    if s >= start && s + anchor_len <= end {
                        spans.push(Span { mark: alloc_mark(&mut next_mark)?, range: TextRange::new((s - start) as u64, anchor_len as u64), body: sp.body.clone() });
                    }
                }
                SpanBody::Treatment(t) if s.max(start) < e.min(end) => {
                    let (a, b) = (s.max(start), e.min(end));
                    let (cut_start, cut_end) = (s < start, e > end);
                    let mut nt = (**t).clone();
                    if cut_start || cut_end { nt.replacement = None; }
                    if cut_end { nt.advance = None; }
                    if (cut_start || cut_end) && !treatment_has_effect(&nt) { continue; }
                    let mark = alloc_mark(&mut next_mark)?;
                    if cut_start || cut_end { clipped_treatments.push((mark, cut_start, cut_end)); }
                    spans.push(Span { mark, range: TextRange::new((a - start) as u64, (b - a) as u64), body: SpanBody::Treatment(Box::new(nt)) });
                }
                SpanBody::Reading(r) => {
                    let (mut cur, mut ks, mut kept) = (s, None, Vec::new());
                    for pair in r.pairs.iter() {
                        let nxt = cur + pair.base_len as usize;
                        if cur >= start && nxt <= end { ks.get_or_insert(cur - start); kept.push(pair.clone()); }
                        cur = nxt;
                    }
                    if let Some(ks) = ks {
                        let len: u64 = kept.iter().map(|p| p.base_len).sum();
                        spans.push(Span { mark: alloc_mark(&mut next_mark)?, range: TextRange::new(ks as u64, len), body: SpanBody::Reading(ReadingSpan { pairs: kept.into(), layout: r.layout, style: r.style, side: r.side, overhang: r.overhang }) });
                    }
                }
                _ => {}
            }
        }
        let mut para_rows = self.para_rows[first_p..=last_p].to_vec();
        if slice.starts_with('\n') { para_rows[0].1 = self.typing_style(start, start); }
        if slice.ends_with('\n') && !self.is_empty_line(end) { para_rows[last_p - first_p].1 = self.typing_style(end - 1, end - 1); }
        let story = canonicalize_story(Arc::from(slice), (&self.fonts, &self.chars, &self.paragraphs), &slice_runs(&self.runs, start, end), &para_rows, spans, self.writing, Some(next_mark))?.0;
        Ok(StoryClip { story, first_complete, last_complete, clipped_treatments })
    }

    pub fn cut_range(&self, start: usize, end: usize) -> Result<(StoryClip, Story), &'static str> {
        Ok((self.copy_range(start, end)?, self.replace_range(start, end, "", None, &[])?))
    }

    pub fn paste_range(&self, start: usize, end: usize, clip: &StoryClip) -> Result<Story, &'static str> {
        check_range(&self.text, start, end)?;
        if self.copy_range(start, end).ok().as_ref() == Some(clip) {
            return Ok(self.clone());
        }
        let new_len = self.text.len() - (end - start) + clip.story.text.len();
        if new_len > MAX_STORY_TEXT { return Err("Story text exceeds 4 MiB admission"); }

        let (fb, cb, pb) = (self.fonts.len() as u64, self.chars.len() as u64, self.paragraphs.len() as u64);
        let mut fonts = self.fonts.to_vec(); fonts.extend(clip.story.fonts.iter().cloned());
        let mut chars = self.chars.to_vec();
        for c in clip.story.chars.iter() { let mut c = c.clone(); c.remap_faces(|fi| fi + fb); chars.push(c); }
        let mut paragraphs = self.paragraphs.to_vec(); paragraphs.extend(clip.story.paragraphs.iter().cloned());

        let mut new_text = String::with_capacity(new_len);
        new_text.push_str(&self.text[..start]); new_text.push_str(&clip.story.text); new_text.push_str(&self.text[end..]);
        let mut runs = slice_runs(&self.runs, 0, start);
        runs.extend(clip.story.runs.iter().map(|&(l, c)| (l, c + cb)));
        runs.extend(slice_runs(&self.runs, end, self.text.len()));

        let (first_p, last_p) = (para_of(&self.text, start), para_of(&self.text, end));
        let clip_rows = &clip.story.para_rows;
        let host_pre_empty = start == 0 || self.text.as_bytes()[start - 1] == b'\n';
        let host_suf_empty = end == self.text.len() || self.text.as_bytes()[end] == b'\n';
        let mut para_rows = Vec::with_capacity(self.para_rows.len() - (last_p - first_p) + clip_rows.len() - 1);
        para_rows.extend_from_slice(&self.para_rows[..first_p]);
        let hf = self.para_rows[first_p];
        if clip_rows.len() == 1 {
            para_rows.push(if clip.first_complete && host_pre_empty && host_suf_empty {
                (clip_rows[0].0 + pb, clip_rows[0].1 + cb)
            } else {
                hf
            });
        } else {
            para_rows.push(if clip.first_complete && host_pre_empty {
                (clip_rows[0].0 + pb, clip_rows[0].1 + cb)
            } else {
                hf
            });
            for &(p, c) in &clip_rows[1..clip_rows.len() - 1] { para_rows.push((p + pb, c + cb)); }
            let &(lp, lc) = clip_rows.last().unwrap();
            let last_has_bytes = !clip.story.text.ends_with('\n');
            let last_p_style = if clip.last_complete && host_suf_empty { lp + pb } else { self.para_rows[last_p].0 };
            let last_c_style = if last_has_bytes || host_suf_empty { lc + cb } else { self.para_rows[last_p].1 };
            para_rows.push((last_p_style, last_c_style));
        }
        para_rows.extend_from_slice(&self.para_rows[last_p + 1..]);
        if is_empty_line(&new_text, start) { para_rows[first_p].1 = clip_rows[0].1 + cb; }

        let mut next_mark = self.next_mark_seed();
        let mut spans = update_spans_for_replace(&self.spans, &self.text, &new_text, start, end, &clip.story.text, &mut next_mark)?;
        let pasted_end = start + clip.story.text.len();
        let clip_len = clip.story.text.len() as u64;
        let mut keep_clip_span = vec![true; clip.story.spans.len()];
        {
            let mut enclosing_whole: Vec<(&TreatmentSpan, bool)> = Vec::new();
            let mut enclosing_each: Vec<(&TreatmentSpan, bool)> = Vec::new();
            for sp in &spans {
                let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
                if let SpanBody::Treatment(t) = &sp.body && s <= start && e >= pasted_end {
                    if t.unit == Some(TreatmentUnit::EachLetter) {
                        enclosing_each.push((t.as_ref(), false));
                    } else {
                        enclosing_whole.push((t.as_ref(), false));
                    }
                }
            }
            let mut other_kept_treatments = 0usize;
            for (i, sp) in clip.story.spans.iter().enumerate() {
                let SpanBody::Treatment(ct) = &sp.body else { continue };
                let clipped = (sp.range.start == 0 && sp.range.len == clip_len)
                    .then(|| clip.clipped_treatments.iter().find(|&&(m, _, _)| m == sp.mark).copied())
                    .flatten();
                if ct.unit != Some(TreatmentUnit::EachLetter) {
                    if let Some((_, cut_start, cut_end)) = clipped
                        && let Some(slot) = enclosing_whole.iter_mut().find(|(ht, used)| !*used && treatment_matches_enclosing(ht, ct, cut_start, cut_end))
                    {
                        slot.1 = true;
                        keep_clip_span[i] = false;
                        continue;
                    }
                    other_kept_treatments += 1;
                } else if clipped.is_none() {
                    other_kept_treatments += 1;
                }
            }
            if other_kept_treatments == 0 {
                for (i, sp) in clip.story.spans.iter().enumerate() {
                    let SpanBody::Treatment(ct) = &sp.body else { continue };
                    if ct.unit == Some(TreatmentUnit::EachLetter)
                        && sp.range.start == 0 && sp.range.len == clip_len
                        && let Some(&(_, cut_start, cut_end)) = clip.clipped_treatments.iter().find(|&&(m, _, _)| m == sp.mark)
                        && let Some(slot) = enclosing_each.iter_mut().find(|(ht, used)| !*used && treatment_matches_enclosing(ht, ct, cut_start, cut_end))
                    {
                        slot.1 = true;
                        keep_clip_span[i] = false;
                    }
                }
            }
        }
        let pasted_treatments: Vec<(usize, usize)> = clip.story.spans.iter().zip(&keep_clip_span).filter_map(|(sp, &keep)| {
            (keep && matches!(sp.body, SpanBody::Treatment(_))).then_some((
                start + sp.range.start as usize,
                start + (sp.range.start + sp.range.len) as usize,
            ))
        }).collect();
        if !pasted_treatments.is_empty() {
            let mut split_spans = Vec::with_capacity(spans.len() + 2);
            for sp in spans {
                let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
                if let SpanBody::Treatment(t) = &sp.body
                    && t.unit == Some(TreatmentUnit::EachLetter)
                    && pasted_treatments.iter().any(|&(cs, ce)| cs < e && s < ce)
                {
                    push_trimmed_treatment(&mut split_spans, sp.mark, t, (s, e), (start, pasted_end), &mut next_mark)?;
                } else {
                    split_spans.push(sp);
                }
            }
            spans = split_spans;
        }
        for (sp, &keep) in clip.story.spans.iter().zip(&keep_clip_span) {
            if !keep { continue; }
            let mut body = sp.body.clone();
            match &mut body {
                SpanBody::Treatment(t) => if let Some(TreatmentReplacement::Glyph { face, .. }) = &mut t.replacement { *face += fb; },
                SpanBody::Reading(r) => if let Some(c) = &mut r.style { *c += cb; },
                _ => {}
            }
            let cand = Span { mark: 0, range: TextRange::new(sp.range.start + start as u64, sp.range.len), body };
            if !span_conflicts(&spans, &cand) {
                spans.push(Span { mark: alloc_mark(&mut next_mark)?, ..cand });
            }
        }
        Ok(canonicalize_story(new_text.into(), (&fonts, &chars, &paragraphs), &runs, &para_rows, spans, self.writing, Some(next_mark))?.0)
    }

    pub fn copy_reading_range(&self, mark: u64, aux_start: usize, aux_end: usize) -> Result<String, &'static str> {
        let Some(SpanBody::Reading(r)) = self.spans.iter().find(|s| s.mark == mark).map(|s| &s.body) else { return Err("Reading mark not found"); };
        let concat: String = r.pairs.iter().map(|p| p.text.as_ref()).collect();
        check_range(&concat, aux_start, aux_end)?;
        Ok(concat[aux_start..aux_end].to_string())
    }

    pub fn edit_reading(&self, mark: u64, pair_index: usize, new_reading: &str) -> Result<Story, &'static str> {
        let mut spans = self.spans.to_vec();
        let Some(SpanBody::Reading(r)) = spans.iter_mut().find(|s| s.mark == mark).map(|s| &mut s.body) else { return Err("Reading mark not found"); };
        let mut pairs = r.pairs.to_vec();
        let target = pairs.get_mut(pair_index).ok_or("Reading pair index out of range")?;
        if target.text.as_ref() == new_reading { return Ok(self.clone()); }
        target.text = Arc::from(new_reading);
        r.pairs = pairs.into();
        if story_total_text_bytes(&self.text, &spans) > MAX_STORY_TEXT {
            return Err("Story text exceeds 4 MiB admission");
        }
        Ok(canonicalize_story(self.text.clone(), (&self.fonts, &self.chars, &self.paragraphs), &self.runs, &self.para_rows, spans, self.writing, self.next_mark)?.0)
    }

    pub fn base_char_style_at(&self, byte_offset: usize) -> &CharStyle {
        let at = byte_offset.min(self.text.len());
        &self.chars[self.run_style(at).unwrap_or_else(|| self.para_rows[para_of(&self.text, at)].1) as usize]
    }

    pub fn char_styles_in(&self, start: usize, end: usize) -> impl Iterator<Item = &CharStyle> {
        let mut next = 0;
        self.runs.iter().map(move |&(len, style)| { next += len as usize; (next - len as usize, next, style) })
            .skip_while(move |&(_, run_end, _)| run_end <= start)
            .take_while(move |&(run_start, ..)| run_start < end)
            .map(|(_, _, style)| &self.chars[style as usize])
    }

    pub fn reading_pair_size_px(&self, span_style: Option<u64>, layout: ReadingLayout, base_start: usize) -> f64 {
        if let Some(ci) = span_style {
            self.chars.get(ci as usize).and_then(|c| c.size).unwrap_or(16.0)
        } else {
            default_reading_size_px(self.base_char_style_at(base_start).size.unwrap_or(16.0), layout)
        }
    }

    pub fn derived_reading_style(&self, base_start: usize, size_px: f64) -> CharStyle {
        let mut inherited = self.base_char_style_at(base_start).clone();
        inherited.size = Some(canon_f64(size_px));
        inherited.decoration = None;
        inherited.emphasis = None;
        inherited.position = None;
        inherited.leading = None;
        inherited.baseline_shift = None;
        inherited
    }

    pub fn set_reading_range(&self, start: usize, end: usize, new_pairs: &[ReadingPair], new_layout: ReadingLayout) -> Result<Story, &'static str> {
        check_range(&self.text, start, end)?;
        if start == end {
            return if new_pairs.is_empty() { Ok(self.clone()) } else { Err("Reading range cannot be empty") };
        }
        let new_is_zhuyin = new_layout == ReadingLayout::Zhuyin;
        if !new_pairs.is_empty() {
            let slice = &self.text[start..end];
            if has_hard_break(slice) { return Err("Reading cannot cross a hard break"); }
            let mut sum = 0u64;
            for pair in new_pairs {
                if pair.base_len == 0 { return Err("Reading pair base cannot be empty"); }
                sum = sum.checked_add(pair.base_len).filter(|&k| k <= slice.len() as u64).ok_or("Reading pairs exceed target range")?;
                if !slice.is_char_boundary(sum as usize) { return Err("Reading pair splits UTF-8 scalar"); }
            }
            if sum != slice.len() as u64 { return Err("Reading pairs do not cover target range"); }
        }

        let mut overlapping = Vec::new();
        for (idx, sp) in self.spans.iter().enumerate() {
            let SpanBody::Reading(r) = &sp.body else { continue };
            let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
            if e <= start || s >= end { continue; }
            let mut cur = s;
            for pair in r.pairs.iter() {
                let nxt = cur + pair.base_len as usize;
                if !new_pairs.is_empty() && ((cur < start && nxt > start) || (cur < end && nxt > end)) {
                    return Err("Reading edit splits an existing pair");
                }
                cur = nxt;
            }
            overlapping.push((idx, s, e));
        }

        if !new_pairs.is_empty() && overlapping.len() == 1 {
            let (idx, s, e) = overlapping[0];
            if s <= start && end <= e {
                let sp = &self.spans[idx];
                let SpanBody::Reading(r) = &sp.body else { unreachable!() };
                if (r.layout == Some(ReadingLayout::Zhuyin)) == new_is_zhuyin {
                    let (mut cur, mut first_j, mut last_j) = (s, None, 0usize);
                    for (j, pair) in r.pairs.iter().enumerate() {
                        let nxt = cur + pair.base_len as usize;
                        if cur == start { first_j = Some(j); }
                        if nxt == end { last_j = j + 1; break; }
                        cur = nxt;
                    }
                    if let Some(fj) = first_j && last_j > fj {
                        if last_j - fj == 1 && new_pairs.len() == 1 { return self.edit_reading(sp.mark, fj, &new_pairs[0].text); }
                        if &r.pairs[fj..last_j] == new_pairs { return Ok(self.clone()); }
                        let mut spans = self.spans.to_vec();
                        let SpanBody::Reading(nr) = &mut spans[idx].body else { unreachable!() };
                        nr.pairs = r.pairs[..fj].iter().chain(new_pairs).chain(&r.pairs[last_j..]).cloned().collect();
                        if story_total_text_bytes(&self.text, &spans) > MAX_STORY_TEXT { return Err("Story text exceeds 4 MiB admission"); }
                        return Ok(canonicalize_story(self.text.clone(), (&self.fonts, &self.chars, &self.paragraphs), &self.runs, &self.para_rows, spans, self.writing, self.next_mark)?.0);
                    }
                }
            }
        }
        if new_pairs.is_empty() && overlapping.is_empty() { return Ok(self.clone()); }

        let mut next_mark = self.next_mark_seed();
        let mut spans = Vec::with_capacity(self.spans.len() + 2);
        let mut reusable_mark = None;
        let inherited = (!new_pairs.is_empty() && overlapping.len() == 1).then(|| overlapping[0])
            .filter(|&(_, s, e)| s <= start && end <= e)
            .and_then(|(idx, _, _)| match &self.spans[idx].body {
                SpanBody::Reading(r) => Some((r.style, if new_is_zhuyin { None } else { r.side }, r.overhang)),
                _ => None,
            });
        for sp in self.spans.iter() {
            let SpanBody::Reading(r) = &sp.body else { spans.push(sp.clone()); continue; };
            let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
            if e <= start || s >= end { spans.push(sp.clone()); continue; }
            let (mut cur, mut left, mut right, mut right_start) = (s, Vec::new(), Vec::new(), None);
            for pair in r.pairs.iter() {
                let nxt = cur + pair.base_len as usize;
                if nxt <= start { left.push(pair.clone()); }
                else if cur >= end { right_start.get_or_insert(cur); right.push(pair.clone()); }
                cur = nxt;
            }
            let mut used = false;
            for (ps, pairs) in [((!left.is_empty()).then_some(s), left), (right_start, right)] {
                if let Some(ps) = ps {
                    let len: u64 = pairs.iter().map(|p| p.base_len).sum();
                    let mark = if used { alloc_mark(&mut next_mark)? } else { used = true; sp.mark };
                    spans.push(Span { mark, range: TextRange::new(ps as u64, len), body: SpanBody::Reading(ReadingSpan { pairs: pairs.into(), ..*r }) });
                }
            }
            if !used && reusable_mark.is_none() { reusable_mark = Some(sp.mark); }
        }
        if !new_pairs.is_empty() {
            let mark = match reusable_mark { Some(m) => m, None => alloc_mark(&mut next_mark)? };
            let (style, side, overhang) = inherited.unwrap_or((None, None, None));
            let layout = (new_layout != ReadingLayout::Apart).then_some(new_layout);
            spans.push(Span { mark, range: TextRange::new(start as u64, (end - start) as u64), body: SpanBody::Reading(ReadingSpan { pairs: new_pairs.to_vec().into(), layout, style, side, overhang }) });
        }
        if story_total_text_bytes(&self.text, &spans) > MAX_STORY_TEXT { return Err("Story text exceeds 4 MiB admission"); }
        Ok(canonicalize_story(self.text.clone(), (&self.fonts, &self.chars, &self.paragraphs), &self.runs, &self.para_rows, spans, self.writing, Some(next_mark))?.0)
    }

    pub fn remove_readings_in_range(&self, start: usize, end: usize) -> Result<Story, &'static str> {
        self.set_reading_range(start, end, &[], ReadingLayout::Apart)
    }

    fn map_reading_pairs<K: PartialEq>(
        &self,
        start: usize,
        end: usize,
        skip_zhuyin: bool,
        mut key_for: impl FnMut(&ReadingSpan, usize, bool) -> (K, bool),
        mut apply: impl FnMut(&ReadingSpan, K, &mut Vec<CharStyle>) -> ReadingSpan,
    ) -> Result<Story, &'static str> {
        check_range(&self.text, start, end)?;
        if start == end { return Ok(self.clone()); }
        let (mut chars, mut next_mark, mut spans, mut changed) = (self.chars.to_vec(), self.next_mark_seed(), Vec::with_capacity(self.spans.len() + 2), false);
        for sp in self.spans.iter() {
            let SpanBody::Reading(r) = &sp.body else { spans.push(sp.clone()); continue; };
            let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
            if (skip_zhuyin && r.layout == Some(ReadingLayout::Zhuyin)) || e <= start || s >= end { spans.push(sp.clone()); continue; }
            let (mut groups, mut cur): (Vec<(usize, K, Vec<ReadingPair>)>, usize) = (Vec::new(), s);
            for pair in r.pairs.iter() {
                let nxt = cur + pair.base_len as usize;
                let (key, hit) = key_for(r, cur, cur < end && nxt > start);
                changed |= hit;
                if let Some(last) = groups.last_mut() && last.1 == key { last.2.push(pair.clone()); }
                else { groups.push((cur, key, vec![pair.clone()])); }
                cur = nxt;
            }
            for (gi, (gs, key, gpairs)) in groups.into_iter().enumerate() {
                let len: u64 = gpairs.iter().map(|p| p.base_len).sum();
                let mark = if gi == 0 { sp.mark } else { alloc_mark(&mut next_mark)? };
                let mut body = apply(r, key, &mut chars);
                body.pairs = gpairs.into();
                spans.push(Span { mark, range: TextRange::new(gs as u64, len), body: SpanBody::Reading(body) });
            }
        }
        if !changed { return Ok(self.clone()); }
        Ok(canonicalize_story(self.text.clone(), (&self.fonts, &chars, &self.paragraphs), &self.runs, &self.para_rows, spans, self.writing, Some(next_mark))?.0)
    }

    pub fn set_reading_side(&self, start: usize, end: usize, side: ReadingSide) -> Result<Story, &'static str> {
        let want_under = side == ReadingSide::Under;
        let target = want_under.then_some(ReadingSide::Under);
        self.map_reading_pairs(start, end, true,
            |r, _, inside| if inside && (r.side == Some(ReadingSide::Under)) != want_under { (target, true) } else { (r.side, false) },
            |r, side, _| ReadingSpan { pairs: Box::default(), side, ..*r })
    }

    pub fn set_reading_size(&self, start: usize, end: usize, size_px: Option<f64>) -> Result<Story, &'static str> {
        if let Some(px) = size_px && (!px.is_finite() || px <= 0.0) { return Err("Invalid reading size"); }
        self.map_reading_pairs(start, end, false,
            |r, cur, inside| {
                let orig = r.style.map(|ci| canonical_char(&self.chars[ci as usize]));
                if !inside { return (orig, false); }
                let target = size_px.map(|px| {
                    let mut c = match r.style { Some(ci) => self.chars[ci as usize].clone(), None => self.derived_reading_style(cur, px) };
                    c.size = Some(canon_f64(px));
                    canonical_char(&c)
                });
                let diff = target != orig;
                (target, diff)
            },
            |r, style, chars| ReadingSpan {
                pairs: Box::default(),
                style: style.map(|c| { let i = chars.len() as u64; chars.push(c); i }),
                ..*r
            })
    }

    pub fn pair_kern_at(&self, seam_abs: u64) -> Option<Length> {
        self.spans.iter().find_map(|sp| match &sp.body {
            SpanBody::Pair(p) if sp.range.start + p.seam == seam_abs => p.kern,
            _ => None,
        })
    }

    pub fn set_pair_kern(&self, left_start: u64, seam_abs: u64, right_end: u64, kern: Option<Length>) -> Result<Story, &'static str> {
        let (ls, sm, re) = (left_start as usize, seam_abs as usize, right_end as usize);
        if !(ls < sm && sm < re) { return Err("Pair kerning seam must lie inside range"); }
        check_range(&self.text, ls, re)?;
        if !self.text.is_char_boundary(sm) { return Err("Pair kerning seam is not on UTF-8 scalar boundary"); }
        if has_hard_break(&self.text[ls..re]) { return Err("Pair kerning cannot cross a break"); }
        if let Some(k) = kern && !k.value.is_finite() { return Err("Pair kerning must be finite"); }

        let mut next_mark = self.next_mark_seed();
        let mut existing_mark = None;
        let mut spans = Vec::with_capacity(self.spans.len() + 1);
        for sp in self.spans.iter() {
            if let SpanBody::Pair(p) = &sp.body && sp.range.start + p.seam == seam_abs {
                existing_mark = Some(sp.mark);
                continue;
            }
            spans.push(sp.clone());
        }
        if let Some(k) = kern {
            let mark = match existing_mark { Some(m) => m, None => alloc_mark(&mut next_mark)? };
            spans.push(Span {
                mark,
                range: TextRange::new(left_start, right_end - left_start),
                body: SpanBody::Pair(PairSpan { seam: seam_abs - left_start, kern: Some(k) }),
            });
        }
        Ok(canonicalize_story(self.text.clone(), (&self.fonts, &self.chars, &self.paragraphs), &self.runs, &self.para_rows, spans, self.writing, Some(next_mark))?.0)
    }

    pub fn treatment_at(&self, range: TextRange) -> Option<&TreatmentSpan> {
        self.spans.iter().find_map(|sp| match &sp.body {
            SpanBody::Treatment(t) if sp.range == range && t.unit != Some(TreatmentUnit::EachLetter) => Some(t.as_ref()),
            _ => None,
        })
    }

    pub fn has_treatments(&self) -> bool { self.has_treatment_in(TextRange::new(0, self.text.len() as u64)) }

    pub fn has_treatment_in(&self, range: TextRange) -> bool {
        let (a, b) = (range.start, range.start + range.len);
        self.spans.iter().any(|sp| {
            matches!(sp.body, SpanBody::Treatment(_)) && sp.range.start < b && sp.range.start + sp.range.len > a
        })
    }

    pub fn treatment_parts(&self, range: TextRange, letter_starts: &[usize]) -> Vec<TextRange> {
        let (a, b) = (range.start as usize, (range.start + range.len) as usize);
        if a >= b { return Vec::new(); }
        let mut cuts = vec![a, b];
        for sp in self.spans.iter().take_while(|sp| (sp.range.start as usize) < b) {
            let SpanBody::Treatment(t) = &sp.body else { continue };
            if t.unit == Some(TreatmentUnit::EachLetter) { continue; }
            let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
            if s < a && e > a && e < b { cuts.push(e); }
            if s > a && s < b && e > b { cuts.push(s); }
        }
        cuts.sort_unstable();
        cuts.dedup();
        cuts.windows(2).filter_map(|w| {
            let at = letter_starts.partition_point(|&st| st < w[0]);
            (w[0] < w[1] && letter_starts.get(at).is_some_and(|&st| st < w[1])).then_some(TextRange::new(w[0] as u64, (w[1] - w[0]) as u64))
        }).collect()
    }

    pub fn upsert_treatment(&self, range: TextRange, edit: impl FnOnce(&mut TreatmentSpan)) -> Result<Story, &'static str> {
        let mut edit = Some(edit);
        self.upsert_treatments(&[range], |_, tr| if let Some(f) = edit.take() { f(tr); })
    }

    pub fn upsert_treatments(&self, ranges: &[TextRange], edit: impl FnMut(usize, &mut TreatmentSpan)) -> Result<Story, &'static str> {
        if ranges.is_empty() { return Ok(self.clone()); }
        for &r in ranges {
            if r.is_empty() { return Err("Treatment range cannot be empty"); }
            check_range(&self.text, r.start as usize, (r.start + r.len) as usize)?;
        }
        let mut order: Vec<usize> = (0..ranges.len()).collect();
        order.sort_by_key(|&i| ranges[i].start);
        for w in order.windows(2) {
            if ranges[w[0]].start + ranges[w[0]].len > ranges[w[1]].start {
                return Err("Treatment ranges must be disjoint");
            }
        }
        for sp in self.spans.iter() {
            if !matches!(&sp.body, SpanBody::Treatment(t) if t.unit != Some(TreatmentUnit::EachLetter)) { continue; }
            let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
            let mut k = order.partition_point(|&i| (ranges[i].start + ranges[i].len) as usize <= s);
            while k < order.len() {
                let r = ranges[order[k]];
                let (a, b) = (r.start as usize, (r.start + r.len) as usize);
                if a >= e { break; }
                if !((s <= a && b <= e) || (a <= s && e <= b)) {
                    return Err("Treatment range crosses an existing whole treatment");
                }
                k += 1;
            }
        }
        let first_whole: HashMap<TextRange, usize> = self.spans.iter().enumerate().rev().filter_map(|(i, sp)| {
            matches!(&sp.body, SpanBody::Treatment(t) if t.unit != Some(TreatmentUnit::EachLetter)).then_some((sp.range, i))
        }).collect();
        let targets: Vec<(Option<usize>, TextRange)> = ranges.iter().map(|&r| (first_whole.get(&r).copied(), r)).collect();
        self.write_whole_treatments(&targets, edit)
    }

    fn write_whole_treatments(&self, targets: &[(Option<usize>, TextRange)], mut edit: impl FnMut(usize, &mut TreatmentSpan)) -> Result<Story, &'static str> {
        if targets.is_empty() { return Ok(self.clone()); }
        let mut next_mark = self.next_mark_seed();
        let (mut updates, mut inserts, mut insert_by_range, mut active) = (HashMap::<usize, Option<Box<TreatmentSpan>>>::new(), Vec::new(), HashMap::<TextRange, usize>::new(), Vec::new());
        let mut changed = false;
        for (i, &(target_idx, range)) in targets.iter().enumerate() {
            let (mut tr, had_motion) = match target_idx {
                Some(idx) => {
                    let SpanBody::Treatment(t) = &self.spans[idx].body else { unreachable!() };
                    ((**t).clone(), t.transform.is_some() || t.offset.is_some())
                }
                None => (TreatmentSpan::default(), false),
            };
            edit(i, &mut tr);
            if tr.unit == Some(TreatmentUnit::EachLetter) { return Err("upsert_treatment accepts whole treatments only"); }
            let edited = match canonical_span_body(&SpanBody::Treatment(Box::new(tr))) {
                SpanBody::Treatment(mut c) => {
                    if had_motion && c.transform.is_none() && c.offset.is_none() { c.pivot = None; }
                    treatment_has_effect(&c).then_some(c)
                }
                _ => None,
            };
            match (target_idx, edited) {
                (None, None) => {}
                (Some(idx), None) => { updates.insert(idx, None); changed = true; }
                (Some(idx), Some(c)) => {
                    if !matches!(&self.spans[idx].body, SpanBody::Treatment(prev) if *prev == c) {
                        updates.insert(idx, Some(c));
                        active.push((range.start as usize, (range.start + range.len) as usize));
                        changed = true;
                    }
                }
                (None, Some(c)) => {
                    insert_by_range.insert(range, inserts.len());
                    inserts.push(Some(Span { mark: alloc_mark(&mut next_mark)?, range, body: SpanBody::Treatment(c) }));
                    active.push((range.start as usize, (range.start + range.len) as usize));
                    changed = true;
                }
            }
        }
        if !changed { return Ok(self.clone()); }
        active.sort_by_key(|&(a, _)| a);

        let (mut spans, mut deferred) = (Vec::with_capacity(self.spans.len() + inserts.len() + 2), Vec::new());
        for (idx, sp) in self.spans.iter().enumerate() {
            if let Some(replacement) = updates.remove(&idx) {
                if let Some(edited) = replacement {
                    spans.push(Span { mark: sp.mark, range: sp.range, body: SpanBody::Treatment(edited) });
                }
                continue;
            }
            if let SpanBody::Treatment(t) = &sp.body && t.unit == Some(TreatmentUnit::EachLetter) {
                let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
                let mut k = active.partition_point(|&(_, b)| b <= s);
                if k < active.len() && active[k].0 < e {
                    if active[k].0 <= s && active[k].1 >= e {
                        if let Some(slot) = insert_by_range.remove(&sp.range) && let Some(ins) = inserts[slot].take() {
                            spans.push(ins);
                        }
                        spans.push(sp.clone());
                    } else {
                        let (mut cur, mut kept_mark) = (s, Some(sp.mark));
                        let mut piece_mark = |next_mark: &mut u64| match kept_mark.take() {
                            Some(m) => Ok(m),
                            None => alloc_mark(next_mark),
                        };
                        while k < active.len() && active[k].0 < e {
                            let (a, b) = active[k];
                            if cur < a {
                                spans.push(Span { mark: piece_mark(&mut next_mark)?, range: TextRange::new(cur as u64, (a - cur) as u64), body: SpanBody::Treatment(t.clone()) });
                            }
                            let (ms, me) = (cur.max(a), e.min(b));
                            if ms < me {
                                deferred.push(Span { mark: piece_mark(&mut next_mark)?, range: TextRange::new(ms as u64, (me - ms) as u64), body: SpanBody::Treatment(t.clone()) });
                            }
                            cur = me;
                            k += 1;
                        }
                        if cur < e {
                            spans.push(Span { mark: piece_mark(&mut next_mark)?, range: TextRange::new(cur as u64, (e - cur) as u64), body: SpanBody::Treatment(t.clone()) });
                        }
                    }
                    continue;
                }
            }
            spans.push(sp.clone());
        }
        spans.extend(inserts.into_iter().flatten());
        spans.extend(deferred);
        let mark_seed = (next_mark != self.next_mark_seed()).then_some(next_mark).or(self.next_mark);
        Ok(canonicalize_story(self.text.clone(), (&self.fonts, &self.chars, &self.paragraphs), &self.runs, &self.para_rows, spans, self.writing, mark_seed)?.0)
    }

    pub fn reset_treatment(&self, range: TextRange) -> Result<Story, &'static str> {
        if range.is_empty() { return Err("Treatment range cannot be empty"); }
        let (a, b) = (range.start as usize, (range.start + range.len) as usize);
        check_range(&self.text, a, b)?;
        let (mut next_mark, mut spans, mut changed) = (self.next_mark_seed(), Vec::with_capacity(self.spans.len() + 1), false);
        for sp in self.spans.iter() {
            let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
            let SpanBody::Treatment(t) = &sp.body else { spans.push(sp.clone()); continue; };
            if e <= a || s >= b { spans.push(sp.clone()); }
            else if t.unit == Some(TreatmentUnit::EachLetter) {
                changed = true;
                if !(s >= a && e <= b) { push_trimmed_treatment(&mut spans, sp.mark, t, (s, e), (a, b), &mut next_mark)?; }
            } else if s >= a && e <= b {
                let kept = TreatmentSpan { advance: t.advance, replacement: t.replacement.clone(), ..TreatmentSpan::default() };
                if treatment_has_effect(&kept) {
                    changed |= kept != **t;
                    spans.push(Span { mark: sp.mark, range: sp.range, body: SpanBody::Treatment(Box::new(kept)) });
                } else { changed = true; }
            } else { spans.push(sp.clone()); }
        }
        if !changed { return Ok(self.clone()); }
        Ok(canonicalize_story(self.text.clone(), (&self.fonts, &self.chars, &self.paragraphs), &self.runs, &self.para_rows, spans, self.writing, Some(next_mark))?.0)
    }

    pub fn step_treatment_order(&self, range: TextRange, letter_starts: &[usize], delta: i64) -> Result<Story, &'static str> {
        if range.is_empty() { return Err("Treatment range cannot be empty"); }
        check_range(&self.text, range.start as usize, (range.start + range.len) as usize)?;
        let parts = self.treatment_parts(range, letter_starts);
        if delta == 0 || parts.is_empty() { return Ok(self.clone()); }

        fn whole_piece(sp: &Span) -> Option<&TreatmentSpan> {
            match &sp.body {
                SpanBody::Treatment(t) if t.unit != Some(TreatmentUnit::EachLetter) && t.is_piece() => Some(t.as_ref()),
                _ => None,
            }
        }
        let next_order = |idx: usize, t: &TreatmentSpan| -> i64 {
            let te = self.spans[idx].range.start + self.spans[idx].range.len;
            let has_inner = self.spans[idx + 1..].iter()
                .take_while(|sp| sp.range.start < te)
                .any(|sp| whole_piece(sp).is_some() && sp.range.start + sp.range.len <= te);
            let mut next = t.order.unwrap_or(0).saturating_add(delta);
            if next == 0 && has_inner && !t.has_paint() && !t.opacity.is_some_and(|o| o < 1.0) { next = next.saturating_add(delta); }
            next
        };

        let first_whole: HashMap<TextRange, usize> = self.spans.iter().enumerate().rev().filter_map(|(i, sp)| {
            matches!(&sp.body, SpanBody::Treatment(t) if t.unit != Some(TreatmentUnit::EachLetter)).then_some((sp.range, i))
        }).collect();
        let (mut targets, mut orders) = (Vec::new(), Vec::new());
        for part in parts {
            let (pa, pb) = (part.start as usize, (part.start + part.len) as usize);
            let lo = self.spans.partition_point(|sp| sp.range.start < part.start);
            let hi = self.spans.partition_point(|sp| sp.range.start < part.start + part.len);
            if let Some((idx, t)) = self.spans[lo..hi].iter().enumerate().find_map(|(off, sp)| (sp.range == part).then(|| whole_piece(sp).map(|t| (lo + off, t))).flatten()) {
                targets.push((Some(idx), part));
                orders.push(next_order(idx, t));
                continue;
            }
            let (mut cur, mut any_inner) = (pa, false);
            for (off, sp) in self.spans[lo..hi].iter().enumerate() {
                let Some(t) = whole_piece(sp) else { continue };
                let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
                if e > pb || e <= cur { continue; }
                any_inner = true;
                if cur < s {
                    for b in self.treatment_parts(TextRange::new(cur as u64, (s - cur) as u64), letter_starts) {
                        targets.push((first_whole.get(&b).copied(), b));
                        orders.push(delta);
                    }
                }
                targets.push((Some(lo + off), sp.range));
                orders.push(next_order(lo + off, t));
                cur = e;
            }
            if !any_inner {
                targets.push((first_whole.get(&part).copied(), part));
                orders.push(delta);
            } else if cur < pb {
                for b in self.treatment_parts(TextRange::new(cur as u64, (pb - cur) as u64), letter_starts) {
                    targets.push((first_whole.get(&b).copied(), b));
                    orders.push(delta);
                }
            }
        }
        self.write_whole_treatments(&targets, |i, tr| tr.order = Some(orders[i]))
    }
}

fn story_total_text_bytes(text: &str, spans: &[Span]) -> usize {
    spans.iter().fold(text.len(), |acc, sp| match &sp.body {
        SpanBody::Reading(r) => r.pairs.iter().fold(acc, |a, p| a.saturating_add(p.text.len())),
        _ => acc,
    })
}

fn treatment_matches_enclosing(host: &TreatmentSpan, clip: &TreatmentSpan, cut_start: bool, cut_end: bool) -> bool {
    let (mut h, mut c) = (host.clone(), clip.clone());
    if cut_start || cut_end { h.replacement = None; c.replacement = None; }
    if cut_end { h.advance = None; c.advance = None; }
    h == c
}

fn treatment_has_effect(t: &TreatmentSpan) -> bool {
    t.transform.is_some()
        || t.offset.is_some()
        || t.advance.is_some()
        || t.hidden == Some(true)
        || t.order.is_some_and(|o| o != 0)
        || t.paints.is_some()
        || t.replacement.is_some()
        || t.opacity.is_some_and(|o| o != 1.0)
}

fn push_trimmed_treatment(
    out: &mut Vec<Span>,
    mark: u64,
    t: &TreatmentSpan,
    (s, e): (usize, usize),
    (a, b): (usize, usize),
    next_mark: &mut u64,
) -> Result<(), &'static str> {
    let mut used = false;
    if s < a {
        let mut left = t.clone();
        left.replacement = None;
        left.advance = None;
        out.push(Span { mark, range: TextRange::new(s as u64, (a - s) as u64), body: SpanBody::Treatment(Box::new(left)) });
        used = true;
    }
    if e > b {
        let mut right = t.clone();
        right.replacement = None;
        let m = if used { alloc_mark(next_mark)? } else { mark };
        out.push(Span { mark: m, range: TextRange::new(b as u64, (e - b) as u64), body: SpanBody::Treatment(Box::new(right)) });
    }
    Ok(())
}

#[cfg(test)]
mod letter_span_tests {
    use super::*;

    fn plain_story(text: &str) -> Story {
        Story::plain(text, FontDescriptor::new(vec![Arc::from("Sans")]), CharStyle::new(0), ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap()
    }

    #[test]
    fn upsert_treatment_preserves_mark_cleans_empty_and_refuses_crossings() {
        let s0 = plain_story("KRAKOOM!");
        let s1 = s0.upsert_treatment(TextRange::new(2, 1), |t| {
            t.offset = Some([Length::em(0.1), Length::em(-0.2)]);
            t.order = Some(-1);
        }).unwrap();
        let mark_a = s1.spans[0].mark;
        assert_eq!(s1.treatment_at(TextRange::new(2, 1)).unwrap().order, Some(-1));

        let s2 = s1.upsert_treatment(TextRange::new(2, 1), |t| {
            t.transform = Some(TreatmentTransform { scale_inline: 1.2, scale_descent: 1.2, shear: 0.0, turn: 0.25 });
            t.pivot = Some(TreatmentPivot { anchor: PivotAnchor::Center, inline: Length::px(0.0), descent: Length::px(0.0) });
        }).unwrap();
        assert_eq!(s2.spans[0].mark, mark_a);

        let s3 = s2.upsert_treatment(TextRange::new(1, 3), |t| {
            t.order = Some(2);
        }).unwrap();
        assert_eq!(s3.spans.len(), 2);

        assert!(s3.upsert_treatment(TextRange::new(0, 2), |t| {
            t.offset = Some([Length::em(0.05), Length::em(0.0)]);
        }).is_err());
        assert!(s3.upsert_treatment(TextRange::new(0, 1), |t| {
            t.unit = Some(TreatmentUnit::EachLetter);
            t.order = Some(1);
        }).is_err());
        let starts: Vec<usize> = (0..s3.text.len()).collect();
        assert_eq!(
            s3.treatment_parts(TextRange::new(0, 2), &starts),
            vec![TextRange::new(0, 1), TextRange::new(1, 1)],
        );
        let upright = plain_story("A12").upsert_treatment(TextRange::new(0, 2), |t| t.order = Some(1)).unwrap();
        assert_eq!(
            upright.treatment_parts(TextRange::new(1, 2), &[0, 1]),
            vec![TextRange::new(1, 1)],
        );

        let s5 = s2.upsert_treatment(TextRange::new(2, 1), |t| {
            t.offset = Some([Length::em(0.0), Length::em(0.0)]);
            t.transform = Some(TreatmentTransform { scale_inline: 1.0, scale_descent: 1.0, shear: 0.0, turn: 0.0 });
            t.order = Some(0);
        }).unwrap();
        assert!(s5.spans.is_empty());

        let mut each = plain_story("ABC");
        each.spans = Box::from([Span {
            mark: 7,
            range: TextRange::new(0, 3),
            body: SpanBody::Treatment(Box::new(TreatmentSpan {
                unit: Some(TreatmentUnit::EachLetter),
                opacity: Some(0.5),
                ..TreatmentSpan::default()
            })),
        }]);
        each.next_mark = Some(8);
        let with_b = each.upsert_treatment(TextRange::new(1, 1), |t| {
            t.offset = Some([Length::px(10.0), Length::px(0.0)]);
        }).unwrap();
        assert_eq!(with_b.spans.len(), 4);
        assert_eq!((with_b.spans[0].mark, with_b.spans[0].range), (7, TextRange::new(0, 1)));
        assert_eq!(with_b.spans[1].range, TextRange::new(1, 1));
        assert_eq!(with_b.spans[2].range, TextRange::new(1, 1));
        assert_eq!(with_b.spans[3].range, TextRange::new(2, 1));
        assert!(with_b.canonical_encode().is_ok());
    }

    #[test]
    fn reset_treatment_keeps_outer_whole_keeps_advance_and_trims_each_letter() {
        let s0 = plain_story("KRAKOOM!");
        let s1 = s0.upsert_treatment(TextRange::new(0, 5), |t| {
            t.order = Some(1);
            t.transform = Some(TreatmentTransform { scale_inline: 1.1, scale_descent: 1.1, shear: 0.0, turn: 0.1 });
            t.pivot = Some(TreatmentPivot { anchor: PivotAnchor::Center, inline: Length::px(0.0), descent: Length::px(0.0) });
        }).unwrap()
        .upsert_treatment(TextRange::new(2, 1), |t| {
            t.offset = Some([Length::px(10.0), Length::px(0.0)]);
            t.advance = Some(Length::px(5.0));
        }).unwrap();
        let outer_mark = s1.spans[0].mark;
        let inner_mark = s1.spans[1].mark;
        let s2 = s1.reset_treatment(TextRange::new(2, 1)).unwrap();
        assert_eq!(s2.spans.len(), 2);
        assert_eq!((s2.spans[0].mark, s2.spans[0].range), (outer_mark, TextRange::new(0, 5)));
        let SpanBody::Treatment(kept) = &s2.spans[1].body else { panic!("treatment") };
        assert_eq!((s2.spans[1].mark, s2.spans[1].range, kept.offset, kept.advance), (inner_mark, TextRange::new(2, 1), None, Some(Length::px(5.0))));
        assert_eq!(s2.reset_treatment(TextRange::new(2, 1)).unwrap(), s2);

        let mut each = plain_story("ABC");
        each.spans = Box::from([Span {
            mark: 7,
            range: TextRange::new(0, 3),
            body: SpanBody::Treatment(Box::new(TreatmentSpan {
                unit: Some(TreatmentUnit::EachLetter),
                opacity: Some(0.5),
                ..TreatmentSpan::default()
            })),
        }]);
        each.next_mark = Some(8);
        let trimmed = each.reset_treatment(TextRange::new(1, 1)).unwrap();
        assert_eq!(trimmed.spans.len(), 2);
        assert_eq!((trimmed.spans[0].mark, trimmed.spans[0].range), (7, TextRange::new(0, 1)));
        assert_eq!(trimmed.spans[1].range, TextRange::new(2, 1));
        assert_ne!(trimmed.spans[1].mark, 7);
    }

    #[test]
    fn step_treatment_order_preserves_siblings_cuts_bare_stretches_and_skips_dissolving_zero() {
        let starts: Vec<usize> = (0..5).collect();
        let s = plain_story("ABC")
            .upsert_treatment(TextRange::new(0, 1), |t| t.order = Some(2)).unwrap()
            .upsert_treatment(TextRange::new(2, 1), |t| t.order = Some(1)).unwrap();
        let ab_fwd = s.step_treatment_order(TextRange::new(0, 2), &starts[..3], 1).unwrap();
        assert_eq!(ab_fwd.treatment_at(TextRange::new(0, 1)).and_then(|t| t.order), Some(3));
        assert_eq!(ab_fwd.treatment_at(TextRange::new(1, 1)).and_then(|t| t.order), Some(1));
        assert_eq!(ab_fwd.treatment_at(TextRange::new(2, 1)).and_then(|t| t.order), Some(1));
        assert!(ab_fwd.treatment_at(TextRange::new(0, 2)).is_none());

        let nested = plain_story("ABC")
            .upsert_treatment(TextRange::new(0, 2), |t| t.order = Some(1)).unwrap()
            .upsert_treatment(TextRange::new(0, 1), |t| t.order = Some(3)).unwrap()
            .upsert_treatment(TextRange::new(2, 1), |t| t.order = Some(2)).unwrap();
        let back = nested.step_treatment_order(TextRange::new(0, 2), &starts[..3], -1).unwrap();
        assert_eq!(back.treatment_at(TextRange::new(0, 2)).and_then(|t| t.order), Some(-1));
        assert_eq!(back.treatment_at(TextRange::new(0, 1)).and_then(|t| t.order), Some(3));
        let fwd_again = back.step_treatment_order(TextRange::new(0, 2), &starts[..3], 1).unwrap();
        assert_eq!(fwd_again.treatment_at(TextRange::new(0, 2)).and_then(|t| t.order), Some(1));

        let opaque = plain_story("CAB")
            .upsert_treatment(TextRange::new(1, 2), |t| t.opacity = Some(0.5)).unwrap()
            .upsert_treatment(TextRange::new(1, 1), |t| t.order = Some(1)).unwrap();
        let op_fwd = opaque.step_treatment_order(TextRange::new(1, 2), &starts[..3], 1).unwrap();
        assert_eq!(op_fwd.treatment_at(TextRange::new(1, 2)).and_then(|t| t.order), Some(1));
        let op_back = op_fwd.step_treatment_order(TextRange::new(1, 2), &starts[..3], -1).unwrap();
        assert_eq!(op_back.treatment_at(TextRange::new(1, 2)).and_then(|t| t.order), None);
        assert_eq!(op_back.treatment_at(TextRange::new(1, 2)).and_then(|t| t.opacity), Some(0.5));

        let bare_cut = plain_story("ABCDE")
            .upsert_treatment(TextRange::new(0, 3), |t| t.offset = Some([Length::px(0.0), Length::px(-10.0)])).unwrap()
            .upsert_treatment(TextRange::new(1, 1), |t| t.order = Some(2)).unwrap()
            .upsert_treatment(TextRange::new(4, 1), |t| t.order = Some(2)).unwrap();
        let all_fwd = bare_cut.step_treatment_order(TextRange::new(0, 5), &starts, 1).unwrap();
        assert_eq!(all_fwd.treatment_at(TextRange::new(0, 3)).and_then(|t| t.order), None);
        assert_eq!(all_fwd.treatment_at(TextRange::new(0, 1)).and_then(|t| t.order), Some(1));
        assert_eq!(all_fwd.treatment_at(TextRange::new(1, 1)).and_then(|t| t.order), Some(3));
        assert_eq!(all_fwd.treatment_at(TextRange::new(2, 1)).and_then(|t| t.order), Some(1));
        assert_eq!(all_fwd.treatment_at(TextRange::new(3, 1)).and_then(|t| t.order), Some(1));
        assert_eq!(all_fwd.treatment_at(TextRange::new(4, 1)).and_then(|t| t.order), Some(3));

        let contents_only = TreatmentSpan {
            paints: Some(Arc::new(StepList::new(vec![StepEntry::Contents { unknown: None }]))),
            ..TreatmentSpan::default()
        };
        assert!(!contents_only.is_piece());
        let with_fill = TreatmentSpan {
            paints: Some(Arc::new(StepList::new(vec![
                StepEntry::Contents { unknown: None },
                StepEntry::Paint(crate::authored::vector::PaintEntry::Fill(crate::authored::vector::Fill {
                    paint: crate::authored::vector::Paint::color(crate::color::RgbColor::BLACK),
                    unknown: None,
                })),
            ]))),
            ..TreatmentSpan::default()
        };
        assert!(with_fill.is_piece());
        let contents_group = plain_story("ABC")
            .upsert_treatment(TextRange::new(0, 2), |t| {
                t.order = Some(1);
                t.paints = contents_only.paints.clone();
            }).unwrap()
            .upsert_treatment(TextRange::new(0, 1), |t| t.order = Some(2)).unwrap();
        let contents_back = contents_group.step_treatment_order(TextRange::new(0, 2), &starts[..3], -1).unwrap();
        assert_eq!(contents_back.treatment_at(TextRange::new(0, 2)).and_then(|t| t.order), Some(-1));

        let mut each5 = plain_story("ABCDE");
        each5.spans = Box::from([Span {
            mark: 7,
            range: TextRange::new(0, 5),
            body: SpanBody::Treatment(Box::new(TreatmentSpan {
                unit: Some(TreatmentUnit::EachLetter),
                opacity: Some(0.5),
                ..TreatmentSpan::default()
            })),
        }]);
        each5.next_mark = Some(8);
        let split_each = each5.upsert_treatments(&[TextRange::new(0, 1), TextRange::new(3, 1)], |_, t| {
            t.offset = Some([Length::px(0.0), Length::px(-5.0)]);
        }).unwrap();
        assert!(split_each.spans.iter().any(|sp| sp.range == TextRange::new(0, 1) && sp.mark == 7));
        assert!(each5.upsert_treatments(&[TextRange::new(0, 2), TextRange::new(1, 2)], |_, t| t.order = Some(1)).is_err());

        let mut each_abc = plain_story("ABC");
        each_abc.spans = Box::from([Span {
            mark: 43,
            range: TextRange::new(0, 3),
            body: SpanBody::Treatment(Box::new(TreatmentSpan { unit: Some(TreatmentUnit::EachLetter), opacity: Some(0.5), ..TreatmentSpan::default() })),
        }]);
        each_abc.next_mark = Some(44);
        let moved_a = each_abc.upsert_treatment(TextRange::new(0, 1), |t| t.offset = Some([Length::px(0.0), Length::px(10.0)])).unwrap();
        assert_eq!(moved_a.spans.iter().map(|sp| (sp.range, sp.mark)).collect::<Vec<_>>(), [(TextRange::new(0, 1), 44), (TextRange::new(0, 1), 43), (TextRange::new(1, 2), 45)]);

        let mut each_ab = plain_story("AB");
        each_ab.spans = Box::from([Span {
            mark: 43,
            range: TextRange::new(0, 2),
            body: SpanBody::Treatment(Box::new(TreatmentSpan { unit: Some(TreatmentUnit::EachLetter), opacity: Some(0.5), ..TreatmentSpan::default() })),
        }]);
        each_ab.next_mark = Some(u64::MAX - 3);
        let batch_ab = each_ab.upsert_treatments(&[TextRange::new(0, 1), TextRange::new(1, 1)], |_, t| {
            t.offset = Some([Length::px(0.0), Length::px(10.0)]);
        }).unwrap();
        assert_eq!(batch_ab.next_mark, Some(u64::MAX));
        assert!(batch_ab.spans.iter().any(|sp| sp.range == TextRange::new(0, 1) && sp.mark == 43));

        let custom_pivot = TreatmentPivot { anchor: PivotAnchor::Center, inline: Length::px(7.0), descent: Length::px(1.0) };
        let mut with_pivot = plain_story("A");
        with_pivot.spans = Box::from([Span {
            mark: 1,
            range: TextRange::new(0, 1),
            body: SpanBody::Treatment(Box::new(TreatmentSpan {
                opacity: Some(0.5),
                order: Some(2),
                pivot: Some(custom_pivot),
                ..TreatmentSpan::default()
            })),
        }]);
        with_pivot.next_mark = Some(2);
        let pivot_bytes = with_pivot.canonical_encode().unwrap();
        let pivot_fwd = with_pivot.step_treatment_order(TextRange::new(0, 1), &[0], 1).unwrap();
        let pivot_tr = pivot_fwd.treatment_at(TextRange::new(0, 1)).unwrap();
        assert_eq!((pivot_tr.order, pivot_tr.pivot), (Some(3), Some(custom_pivot)));
        let pivot_noop = with_pivot.upsert_treatment(TextRange::new(0, 1), |_| {}).unwrap();
        assert_eq!(pivot_noop.canonical_encode().unwrap(), pivot_bytes);
    }

    #[test]
    fn set_pair_kern_updates_in_place_clears_and_survives_other_edits() {
        let s0 = plain_story("AVATAR");
        let s1 = s0.set_pair_kern(0, 1, 2, Some(Length::em(-0.04))).unwrap();
        let mark = s1.spans[0].mark;
        assert_eq!(s1.pair_kern_at(1), Some(Length::em(-0.04)));

        let s2 = s1.set_pair_kern(0, 1, 2, Some(Length::em(-0.08))).unwrap();
        assert_eq!(s2.spans.len(), 1);
        assert_eq!(s2.spans[0].mark, mark);
        assert_eq!(s2.pair_kern_at(1), Some(Length::em(-0.08)));

        let s3 = s2.replace_range(4, 6, "OX", None, &[]).unwrap();
        assert_eq!(s3.pair_kern_at(1), Some(Length::em(-0.08)));

        let s4 = s3.set_pair_kern(0, 1, 2, None).unwrap();
        assert!(s4.spans.is_empty());
        assert_eq!(s4.pair_kern_at(1), None);
    }

    #[test]
    fn equal_range_treatments_keep_order_and_copy_whole_around_each() {
        let mut s = plain_story("A");
        let whole_move = TreatmentSpan {
            offset: Some([Length::px(1.0), Length::px(0.0)]),
            ..TreatmentSpan::default()
        };
        let whole_scale = TreatmentSpan {
            transform: Some(TreatmentTransform { scale_inline: 2.0, scale_descent: 2.0, shear: 0.0, turn: 0.0 }),
            ..TreatmentSpan::default()
        };
        s.spans = Box::from([
            Span { mark: 1, range: TextRange::new(0, 1), body: SpanBody::Treatment(Box::new(whole_move.clone())) },
            Span { mark: 2, range: TextRange::new(0, 1), body: SpanBody::Treatment(Box::new(whole_scale.clone())) },
        ]);
        s.next_mark = Some(3);

        let edited = s.upsert_treatment(TextRange::new(0, 1), |t| t.order = Some(8)).unwrap();
        assert_eq!(edited.spans.iter().map(|sp| sp.mark).collect::<Vec<_>>(), [1, 2]);
        let SpanBody::Treatment(first) = &edited.spans[0].body else { panic!("treatment") };
        assert_eq!((first.order, first.offset), (Some(8), whole_move.offset));
        assert!(edited.canonical_encode().is_ok());

        let each_scale = TreatmentSpan { unit: Some(TreatmentUnit::EachLetter), ..whole_scale };
        let mut wrapped = plain_story("A");
        wrapped.spans = Box::from([
            Span { mark: 1, range: TextRange::new(0, 1), body: SpanBody::Treatment(Box::new(whole_move.clone())) },
            Span { mark: 2, range: TextRange::new(0, 1), body: SpanBody::Treatment(Box::new(each_scale.clone())) },
        ]);
        wrapped.next_mark = Some(3);

        let wrapped_edited = wrapped.upsert_treatment(TextRange::new(0, 1), |t| t.order = Some(8)).unwrap();
        assert_eq!(wrapped_edited.spans.iter().map(|sp| sp.mark).collect::<Vec<_>>(), [1, 2]);
        assert!(wrapped_edited.canonical_encode().is_ok());

        let clip = wrapped.copy_range(0, 1).unwrap();
        let pasted = wrapped.paste_range(1, 1, &clip).unwrap();
        assert_eq!(&*pasted.text, "AA");
        assert_eq!(pasted.spans.len(), 4);
        assert_eq!(
            pasted.spans.iter().map(|sp| {
                let SpanBody::Treatment(t) = &sp.body else { panic!("treatment") };
                (sp.range, t.unit)
            }).collect::<Vec<_>>(),
            [
                (TextRange::new(0, 1), None),
                (TextRange::new(0, 1), Some(TreatmentUnit::EachLetter)),
                (TextRange::new(1, 1), None),
                (TextRange::new(1, 1), Some(TreatmentUnit::EachLetter)),
            ],
        );
        let marks: std::collections::BTreeSet<u64> = pasted.spans.iter().map(|sp| sp.mark).collect();
        assert_eq!(marks.len(), 4);
        assert!(pasted.canonical_encode().is_ok());

        let mut only_each = plain_story("A");
        only_each.spans = Box::from([
            Span { mark: 1, range: TextRange::new(0, 1), body: SpanBody::Treatment(Box::new(each_scale)) },
        ]);
        only_each.next_mark = Some(2);
        let with_outer = only_each.upsert_treatment(TextRange::new(0, 1), |t| t.order = Some(5)).unwrap();
        assert_eq!(with_outer.spans.len(), 2);
        let SpanBody::Treatment(outer) = &with_outer.spans[0].body else { panic!("outer") };
        let SpanBody::Treatment(inner) = &with_outer.spans[1].body else { panic!("inner") };
        assert_eq!((outer.unit, outer.order, inner.unit), (None, Some(5), Some(TreatmentUnit::EachLetter)));
        assert!(with_outer.canonical_encode().is_ok());

        let mut tied = plain_story("AB");
        let reading = SpanBody::Reading(ReadingSpan {
            pairs: Box::from([ReadingPair { base_len: 2, text: Arc::from("ab") }]),
            layout: Some(ReadingLayout::Apart),
            side: Some(ReadingSide::Auto),
            style: None,
            overhang: None,
        });
        tied.spans = Box::from([
            Span { mark: 45, range: TextRange::new(0, 2), body: SpanBody::Treatment(Box::new(TreatmentSpan { order: Some(1), ..TreatmentSpan::default() })) },
            Span { mark: 43, range: TextRange::new(0, 2), body: SpanBody::Treatment(Box::new(TreatmentSpan { unit: Some(TreatmentUnit::EachLetter), opacity: Some(0.5), ..TreatmentSpan::default() })) },
            Span { mark: 44, range: TextRange::new(0, 2), body: reading.clone() },
        ]);
        tied.next_mark = Some(46);
        let tied_fwd = tied.step_treatment_order(TextRange::new(0, 2), &[0, 1], 1).unwrap();
        assert_eq!(tied_fwd.spans.iter().map(|sp| sp.mark).collect::<Vec<_>>(), [45, 43, 44]);

        let mut read_then_each = plain_story("AB");
        read_then_each.spans = Box::from([
            Span { mark: 44, range: TextRange::new(0, 2), body: reading },
            Span { mark: 43, range: TextRange::new(0, 2), body: SpanBody::Treatment(Box::new(TreatmentSpan { unit: Some(TreatmentUnit::EachLetter), opacity: Some(0.5), ..TreatmentSpan::default() })) },
        ]);
        read_then_each.next_mark = Some(45);
        let inserted_before_each = read_then_each.upsert_treatment(TextRange::new(0, 2), |t| t.order = Some(1)).unwrap();
        assert_eq!(inserted_before_each.spans.iter().map(|sp| sp.mark).collect::<Vec<_>>(), [44, 45, 43]);
    }

    #[test]
    fn pasting_complete_paragraph_keeps_its_insertion_style() {
        let sized = |words: &str, px: f64, align: TextAlign| {
            let cs = CharStyle { size: Some(px), ..CharStyle::new(0) };
            let ps = ParagraphStyle { alignment: Some(align), ..ParagraphStyle::default() };
            Story::plain(words, FontDescriptor::new(vec![Arc::from("Sans")]), cs, ps, WritingMode::HorizontalTb).unwrap()
        };
        let src = sized("Big", 40.0, TextAlign::Center);
        let whole_clip = src.copy_range(0, 3).unwrap();
        let part_clip = src.copy_range(0, 2).unwrap();

        let empty_host = sized("", 12.0, TextAlign::Start);
        let into_empty = empty_host.paste_range(0, 0, &whole_clip).unwrap();
        let row = into_empty.para_rows[0];
        assert_eq!(into_empty.paragraphs[row.0 as usize].alignment, Some(TextAlign::Center));
        assert_eq!(into_empty.chars[row.1 as usize].size, Some(40.0));

        let full_host = sized("Small", 12.0, TextAlign::Start);
        let replaced = full_host.paste_range(0, 5, &whole_clip).unwrap();
        let row = replaced.para_rows[0];
        assert_eq!(replaced.chars[row.1 as usize].size, Some(40.0));

        let fragment = empty_host.paste_range(0, 0, &part_clip).unwrap();
        assert_eq!(fragment.chars[fragment.para_rows[0].1 as usize].size, Some(12.0));

        let multi = sized("One\nTwo", 40.0, TextAlign::Center);
        let multi_clip = multi.copy_range(0, 7).unwrap();
        let multi_pasted = empty_host.paste_range(0, 0, &multi_clip).unwrap();
        assert_eq!(multi_pasted.chars[multi_pasted.para_rows[0].1 as usize].size, Some(40.0));
        assert_eq!(multi_pasted.chars[multi_pasted.para_rows[1].1 as usize].size, Some(40.0));

        let host_ab = sized("AB", 40.0, TextAlign::Start)
            .restyle_paragraphs(0, 2, |p| p.first_indent = Some(Length::em(1.0)))
            .unwrap();
        let rich = sized("X\nY", 80.0, TextAlign::Center);
        let trailing_nl = rich.copy_range(0, 2).unwrap();
        assert!(!trailing_nl.last_complete);
        let before_ab = host_ab.paste_range(0, 0, &trailing_nl).unwrap();
        assert_eq!(before_ab.chars[before_ab.para_rows[1].1 as usize].size, Some(40.0));
        assert_eq!(before_ab.paragraphs[before_ab.para_rows[1].0 as usize].first_indent, Some(Length::em(1.0)));

        let rich_space = sized("X\n Y", 80.0, TextAlign::Center);
        let with_space = rich_space.copy_range(0, 3).unwrap();
        let space_before_ab = host_ab.paste_range(0, 0, &with_space).unwrap();
        assert_eq!(space_before_ab.chars[space_before_ab.para_rows[1].1 as usize].size, Some(80.0));

        let whole_nl_src = sized("X\n", 80.0, TextAlign::Center);
        let whole_nl = whole_nl_src.copy_range(0, 2).unwrap();
        assert!(whole_nl.last_complete);
        let whole_into_empty = empty_host.paste_range(0, 0, &whole_nl).unwrap();
        assert_eq!(whole_into_empty.paragraphs[whole_into_empty.para_rows[1].0 as usize].alignment, Some(TextAlign::Center));
        assert_eq!(whole_into_empty.chars[whole_into_empty.para_rows[1].1 as usize].size, Some(80.0));
    }

    #[test]
    fn pasting_treated_words_into_each_letter_stretch_splits_host_and_keeps_both() {
        let mut host = plain_story("abcd");
        host.spans = Box::from([Span {
            mark: 1,
            range: TextRange::new(0, 4),
            body: SpanBody::Treatment(Box::new(TreatmentSpan {
                unit: Some(TreatmentUnit::EachLetter),
                opacity: Some(0.5),
                ..TreatmentSpan::default()
            })),
        }]);
        host.next_mark = Some(2);

        let src_whole = plain_story("XY")
            .upsert_treatment(TextRange::new(0, 2), |t| t.offset = Some([Length::px(0.0), Length::px(-10.0)]))
            .unwrap();
        let clip_whole = src_whole.copy_range(0, 2).unwrap();
        let pasted = host.paste_range(2, 2, &clip_whole).unwrap();
        assert_eq!(&*pasted.text, "abXYcd");
        assert_eq!(pasted.spans.len(), 3);
        let summary: Vec<_> = pasted.spans.iter().map(|sp| {
            let SpanBody::Treatment(t) = &sp.body else { panic!("treatment") };
            (sp.range, t.unit, t.opacity, t.offset)
        }).collect();
        assert_eq!(summary, [
            (TextRange::new(0, 2), Some(TreatmentUnit::EachLetter), Some(0.5), None),
            (TextRange::new(2, 2), None, None, Some([Length::px(0.0), Length::px(-10.0)])),
            (TextRange::new(4, 2), Some(TreatmentUnit::EachLetter), Some(0.5), None),
        ]);
        assert_eq!(pasted.spans[0].mark, 1);
        assert!(pasted.canonical_encode().is_ok());

        let mut src_each = plain_story("Z");
        src_each.spans = Box::from([Span {
            mark: 1,
            range: TextRange::new(0, 1),
            body: SpanBody::Treatment(Box::new(TreatmentSpan {
                unit: Some(TreatmentUnit::EachLetter),
                order: Some(3),
                ..TreatmentSpan::default()
            })),
        }]);
        src_each.next_mark = Some(2);
        let clip_each = src_each.copy_range(0, 1).unwrap();
        let pasted_each = host.paste_range(1, 3, &clip_each).unwrap();
        assert_eq!(&*pasted_each.text, "aZd");
        assert_eq!(pasted_each.spans.len(), 3);
        assert_eq!(pasted_each.spans[1].range, TextRange::new(1, 1));
        assert!(pasted_each.canonical_encode().is_ok());

        let mut abc = plain_story("ABC")
            .upsert_treatment(TextRange::new(0, 3), |t| t.offset = Some([Length::px(10.0), Length::px(0.0)]))
            .unwrap();
        for _ in 0..70 {
            let clip = abc.copy_range(1, 2).unwrap();
            let next = abc.paste_range(1, 2, &clip).unwrap();
            assert_eq!(next, abc);
            abc = next;
        }
        assert_eq!(abc.spans.len(), 1);

        let ab_turn = plain_story("AB")
            .upsert_treatment(TextRange::new(0, 2), |t| {
                t.pivot = Some(TreatmentPivot { anchor: PivotAnchor::Center, inline: Length::px(0.0), descent: Length::px(0.0) });
                t.transform = Some(TreatmentTransform { scale_inline: 1.0, scale_descent: 1.0, shear: 0.0, turn: std::f64::consts::PI });
            })
            .unwrap();
        let b_edge = ab_turn.copy_range(1, 2).unwrap();
        assert_eq!(ab_turn.paste_range(1, 2, &b_edge).unwrap(), ab_turn);

        let with_inner = plain_story("ABC")
            .upsert_treatment(TextRange::new(0, 3), |t| t.offset = Some([Length::px(10.0), Length::px(0.0)]))
            .unwrap()
            .upsert_treatment(TextRange::new(1, 1), |t| {
                t.offset = Some([Length::px(10.0), Length::px(0.0)]);
                t.advance = Some(Length::px(5.0));
            })
            .unwrap();
        let b_clip = with_inner.copy_range(1, 2).unwrap();
        assert_eq!(with_inner.paste_range(1, 2, &b_clip).unwrap(), with_inner);
        let inserted = with_inner.paste_range(2, 2, &b_clip).unwrap();
        assert_eq!(&*inserted.text, "ABBC");
        assert_eq!(inserted.spans.len(), 3);
        let SpanBody::Treatment(new_b) = &inserted.spans[2].body else { panic!("treatment") };
        assert_eq!((inserted.spans[2].range, new_b.offset, new_b.advance), (TextRange::new(2, 1), Some([Length::px(10.0), Length::px(0.0)]), Some(Length::px(5.0))));

        let mut nested_op = plain_story("ABC");
        let half = TreatmentSpan { opacity: Some(0.5), ..TreatmentSpan::default() };
        nested_op.spans = Box::from([
            Span { mark: 1, range: TextRange::new(0, 3), body: SpanBody::Treatment(Box::new(half.clone())) },
            Span { mark: 2, range: TextRange::new(1, 1), body: SpanBody::Treatment(Box::new(half.clone())) },
        ]);
        nested_op.next_mark = Some(3);
        let op_clip = nested_op.copy_range(1, 2).unwrap();
        assert_eq!(nested_op.paste_range(1, 2, &op_clip).unwrap(), nested_op);
        let op_elsewhere = nested_op.paste_range(2, 2, &op_clip).unwrap();
        assert_eq!(op_elsewhere.spans.len(), 3);

        let mut dup_outer = plain_story("ABC");
        dup_outer.spans = Box::from([
            Span { mark: 1, range: TextRange::new(0, 3), body: SpanBody::Treatment(Box::new(half.clone())) },
            Span { mark: 2, range: TextRange::new(0, 3), body: SpanBody::Treatment(Box::new(half.clone())) },
        ]);
        dup_outer.next_mark = Some(3);
        let dup_clip = dup_outer.copy_range(1, 2).unwrap();
        let single_outer = plain_story("XYZ")
            .upsert_treatment(TextRange::new(0, 3), |t| t.opacity = Some(0.5))
            .unwrap();
        let into_single = single_outer.paste_range(1, 2, &dup_clip).unwrap();
        assert_eq!(into_single.spans.len(), 2);
        let into_dup = dup_outer.paste_range(2, 2, &dup_clip).unwrap();
        assert_eq!(into_dup.spans.len(), 2);

        let mut host_turn = plain_story("AB");
        let each_turn = TreatmentSpan {
            unit: Some(TreatmentUnit::EachLetter),
            transform: Some(TreatmentTransform { scale_inline: 1.0, scale_descent: 1.0, shear: 0.0, turn: 30f64.to_radians() }),
            ..TreatmentSpan::default()
        };
        host_turn.spans = Box::from([Span { mark: 1, range: TextRange::new(0, 2), body: SpanBody::Treatment(Box::new(each_turn.clone())) }]);
        host_turn.next_mark = Some(2);
        let mut src_both = plain_story("XY");
        src_both.spans = Box::from([
            Span { mark: 1, range: TextRange::new(0, 2), body: SpanBody::Treatment(Box::new(TreatmentSpan {
                offset: Some([Length::px(10.0), Length::px(0.0)]),
                ..TreatmentSpan::default()
            })) },
            Span { mark: 2, range: TextRange::new(0, 2), body: SpanBody::Treatment(Box::new(each_turn.clone())) },
        ]);
        src_both.next_mark = Some(3);
        let clip_x = src_both.copy_range(0, 1).unwrap();
        let pasted_x = host_turn.paste_range(1, 1, &clip_x).unwrap();
        assert_eq!(&*pasted_x.text, "AXB");
        assert_eq!(pasted_x.spans.len(), 4);
        assert!(pasted_x.spans.iter().any(|sp| sp.range == TextRange::new(1, 1)
            && matches!(&sp.body, SpanBody::Treatment(t) if t.unit == Some(TreatmentUnit::EachLetter) && t.transform == each_turn.transform)));
        assert!(pasted_x.canonical_encode().is_ok());

        let moved_b = plain_story("B").upsert_treatment(TextRange::new(0, 1), |t| t.offset = Some([Length::px(10.0), Length::px(0.0)])).unwrap();
        let moved_group = plain_story("XZ").upsert_treatment(TextRange::new(0, 2), |t| t.offset = Some([Length::px(10.0), Length::px(0.0)])).unwrap();
        assert_eq!(moved_group.paste_range(1, 1, &moved_b.copy_range(0, 1).unwrap()).unwrap().spans.len(), 2);
    }

    #[test]
    fn typing_spacing_vowel_sign_onto_kerned_pair_keeps_pair_across_scripts() {
        let kern = Length::em(-0.05);
        let bn = plain_story("কখ").set_pair_kern(0, 3, 6, Some(kern)).unwrap();

        let first_vowel = bn.replace_range(3, 3, "ি", None, &[]).unwrap();
        assert_eq!(&*first_vowel.text, "কিখ");
        assert_eq!(first_vowel.spans.len(), 1);
        let SpanBody::Pair(p) = &first_vowel.spans[0].body else { panic!("pair") };
        assert_eq!((first_vowel.spans[0].range, p.seam, p.kern), (TextRange::new(0, 9), 6, Some(kern)));

        let erased_vowel = first_vowel.replace_range(3, 6, "", None, &[]).unwrap();
        assert_eq!(&*erased_vowel.text, "কখ");
        assert_eq!(erased_vowel.spans.len(), 1);
        let SpanBody::Pair(p) = &erased_vowel.spans[0].body else { panic!("pair") };
        assert_eq!((erased_vowel.spans[0].range, p.seam, p.kern), (TextRange::new(0, 6), 3, Some(kern)));

        let second_vowel = bn.replace_range(6, 6, "ি", None, &[]).unwrap();
        assert_eq!(&*second_vowel.text, "কখি");
        assert_eq!(second_vowel.spans.len(), 1);
        let SpanBody::Pair(p) = &second_vowel.spans[0].body else { panic!("pair") };
        assert_eq!((second_vowel.spans[0].range, p.seam, p.kern), (TextRange::new(0, 9), 3, Some(kern)));

        let after_second = bn.replace_range(6, 6, "গ", None, &[]).unwrap();
        assert_eq!(after_second.spans.len(), 1);
        let SpanBody::Pair(p) = &after_second.spans[0].body else { panic!("pair") };
        assert_eq!((after_second.spans[0].range, p.seam), (TextRange::new(0, 6), 3));

        assert!(bn.replace_range(3, 3, "গ", None, &[]).unwrap().spans.is_empty());
        assert!(bn.replace_range(3, 3, "্", None, &[]).unwrap().spans.is_empty());

        let ab = plain_story("AB").set_pair_kern(0, 1, 2, Some(kern)).unwrap();
        assert!(ab.replace_range(1, 1, "X", None, &[]).unwrap().spans.is_empty());
        let nko_mark = ab.replace_range(1, 1, "\u{07EB}", None, &[]).unwrap();
        assert_eq!(nko_mark.spans.len(), 1);
        let SpanBody::Pair(p) = &nko_mark.spans[0].body else { panic!("pair") };
        assert_eq!((nko_mark.spans[0].range, p.seam), (TextRange::new(0, 4), 3));

        let acute_and_x = ab.replace_range(2, 2, "\u{0301}X", None, &[]).unwrap();
        assert_eq!(acute_and_x.spans.len(), 1);
        let SpanBody::Pair(p) = &acute_and_x.spans[0].body else { panic!("pair") };
        assert_eq!((acute_and_x.spans[0].range, p.seam), (TextRange::new(0, 4), 1));

        let prepend_b = ab.replace_range(1, 1, "\u{0600}", None, &[]).unwrap();
        assert_eq!(prepend_b.spans.len(), 1);
        let SpanBody::Pair(p) = &prepend_b.spans[0].body else { panic!("pair") };
        assert_eq!((prepend_b.spans[0].range, p.seam), (TextRange::new(0, 4), 1));

        let prepend_a = ab.replace_range(0, 0, "\u{0600}", None, &[]).unwrap();
        assert_eq!(prepend_a.spans.len(), 1);
        let SpanBody::Pair(p) = &prepend_a.spans[0].body else { panic!("pair") };
        assert_eq!((prepend_a.spans[0].range, p.seam), (TextRange::new(0, 4), 3));

        let extend_and_prepend = ab.replace_range(1, 1, "\u{0301}\u{0600}", None, &[]).unwrap();
        assert_eq!(extend_and_prepend.spans.len(), 1);
        let SpanBody::Pair(p) = &extend_and_prepend.spans[0].body else { panic!("pair") };
        assert_eq!((extend_and_prepend.spans[0].range, p.seam), (TextRange::new(0, 6), 3));

        let fi_x = plain_story("fiX").set_pair_kern(0, 2, 3, Some(kern)).unwrap();
        let fi_xz = fi_x.replace_range(3, 3, "Z", None, &[]).unwrap();
        assert_eq!(fi_xz.spans.len(), 1);
        let SpanBody::Pair(p) = &fi_xz.spans[0].body else { panic!("pair") };
        assert_eq!((fi_xz.spans[0].range, p.seam), (TextRange::new(0, 3), 2));
        assert!(fi_x.replace_range(1, 1, "Z", None, &[]).unwrap().spans.is_empty());
        assert!(fi_x.replace_range(2, 2, "Z", None, &[]).unwrap().spans.is_empty());
        assert!(fi_x.replace_range(0, 1, "", None, &[]).unwrap().spans.is_empty());
        assert!(fi_x.replace_range(1, 2, "", None, &[]).unwrap().spans.is_empty());

        let mut legacy = plain_story("AB\u{0301}");
        legacy.spans = Box::from([Span { mark: 7, range: TextRange::new(0, 2), body: SpanBody::Pair(PairSpan { seam: 1, kern: Some(kern) }) }]);
        legacy.next_mark = Some(8);
        let appended = legacy.replace_range(4, 4, "X", None, &[]).unwrap();
        assert_eq!(appended.spans.len(), 1);
        let SpanBody::Pair(p) = &appended.spans[0].body else { panic!("pair") };
        assert_eq!((appended.spans[0].mark, appended.spans[0].range, p.seam, p.kern), (7, TextRange::new(0, 4), 1, Some(kern)));
        let clip_x = plain_story("X").copy_range(0, 1).unwrap();
        let pasted = legacy.paste_range(4, 4, &clip_x).unwrap();
        assert_eq!(pasted.spans.len(), 1);
        let SpanBody::Pair(p) = &pasted.spans[0].body else { panic!("pair") };
        assert_eq!((pasted.spans[0].mark, pasted.spans[0].range, p.seam, p.kern), (7, TextRange::new(0, 4), 1, Some(kern)));

        let mut single_legacy = plain_story("A\u{0301}B");
        single_legacy.spans = Box::from([Span { mark: 9, range: TextRange::new(0, 3), body: SpanBody::Pair(PairSpan { seam: 1, kern: Some(kern) }) }]);
        single_legacy.next_mark = Some(10);
        let shifted = single_legacy.replace_range(0, 0, "Z", None, &[]).unwrap();
        assert_eq!(shifted.spans.len(), 1);
        assert_eq!((shifted.spans[0].mark, shifted.spans[0].range), (9, TextRange::new(1, 3)));
        let kept_end = single_legacy.replace_range(4, 4, "Z", None, &[]).unwrap();
        assert_eq!((kept_end.spans[0].mark, kept_end.spans[0].range), (9, TextRange::new(0, 3)));

        let mut flags = plain_story("\u{1F1E6}\u{1F1FA}\u{1F1F8}\u{1F1EF}\u{1F1F5}");
        let k_us_jp = Length::em(-0.2);
        let k_sj_p = Length::em(0.1);
        flags.spans = Box::from([
            Span { mark: 1, range: TextRange::new(4, 16), body: SpanBody::Pair(PairSpan { seam: 8, kern: Some(k_us_jp) }) },
            Span { mark: 2, range: TextRange::new(8, 12), body: SpanBody::Pair(PairSpan { seam: 8, kern: Some(k_sj_p) }) },
        ]);
        flags.next_mark = Some(3);
        for next in [flags.replace_range(20, 20, "X", None, &[]).unwrap(), flags.paste_range(20, 20, &clip_x).unwrap()] {
            assert_eq!(next.spans.len(), 2);
            let pairs: Vec<_> = next.spans.iter().map(|sp| {
                let SpanBody::Pair(p) = &sp.body else { panic!("pair") };
                (sp.mark, sp.range, p.seam, p.kern)
            }).collect();
            assert_eq!(pairs, [
                (1, TextRange::new(4, 16), 8, Some(k_us_jp)),
                (2, TextRange::new(8, 12), 8, Some(k_sj_p)),
            ]);
        }
        let clip_c = plain_story("\u{1F1E8}").copy_range(0, 4).unwrap();
        for next in [flags.replace_range(0, 0, "\u{1F1E8}", None, &[]).unwrap(), flags.paste_range(0, 0, &clip_c).unwrap()] {
            let reopened = decode_story_parsed(&next.canonical_encode().unwrap(), &mut CheckState::default()).0.unwrap();
            let seams: Vec<_> = reopened.spans.iter().map(|sp| {
                let SpanBody::Pair(p) = &sp.body else { panic!("pair") };
                (sp.range.start + p.seam, p.kern)
            }).collect();
            assert_eq!(seams, [(16, Some(k_us_jp)), (20, Some(k_sj_p))]);
        }

        assert_eq!(crate::authored::text_reading::base_grapheme_lens("কিখ"), vec![6, 3]);
        assert!(crate::authored::text_reading::is_kana_part("か\u{3099}き"));
        assert!(!crate::authored::text_reading::is_kana_part("\u{3099}"));
    }
}
