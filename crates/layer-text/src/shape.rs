use crate::analyze::{BreakKind, Paragraph};
use crate::annotations::{
    AnnotationsOutcome, ParagraphAnnotations, shape_paragraph_annotations,
};
use crate::api::{
    AssetTicket, ChoiceReason, ComposeError, FontDescriptorLite, FontOrigin, FontSource,
    GlyphPresentation, PreviousComposition, Query, SubstitutionConsent, Work,
};
use crate::bold::ADVANCE_EM;
use crate::combine::{
    CombinedCell, CombinedSubUnit, is_punctuation_only_str, resolve_upright_combined_ranges,
};
use crate::display::{DisplayChar, ResolvedOrientation, SymbolMode, build_display_chars};
use crate::fonts::{
    EffectiveRunStyle, FaceLookup, FontSession, InstantiatedFace, LoadedFace,
    digest_matches_library_candidate, face_covers_sequence, face_draws_in_color, instantiate_font,
    is_empty_allowed_codepoint, is_nerd_font_icon_pua, resolve_effective_style,
};
use crate::symbol_encoding::SymbolEncoding;
use crate::treat::{cell_size, paragraph_seams};
use harfrust::{
    Buffer, BufferFlags, ClusterLevel, Direction, Feature, Font, Script, ShapeOptions, ShaperFont,
    Tag,
};
use icu_properties::{
    CodePointMapData,
    props::{JoiningType, VerticalOrientation},
};
use layer_core::authored::text::{
    GlyphOrientation, Kerning, MatchReason, OpticalSize, SpanBody, Story, Tag4, TextCase,
    TextOutline, TextRange, TreatmentReplacement, WritingMode,
};
use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum UnitKind {
    Glyphs,
    Tab,
    HardBreak,
    MissingBox,
    Drawing(Box<TextOutline>, f64),
    Combined(Box<CombinedCell>),
}

impl PartialEq for UnitKind {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Glyphs, Self::Glyphs)
            | (Self::Tab, Self::Tab)
            | (Self::HardBreak, Self::HardBreak)
            | (Self::MissingBox, Self::MissingBox) => true,
            (Self::Drawing(a, aw), Self::Drawing(b, bw)) => a == b && aw == bw,
            (Self::Combined(a), Self::Combined(b)) => a.em_size == b.em_size && a.sub_units.len() == b.sub_units.len(),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShapedGlyph {
    pub gid: u32,
    pub x_advance: i32,
    pub y_advance: i32,
    pub x_offset: i32,
    pub y_offset: i32,
    pub unsafe_to_break: bool,
    pub unsafe_to_concat: bool,
    pub safe_to_insert_tatweel: bool,
}

#[derive(Clone, Debug)]
pub struct Unit {
    pub kind: UnitKind,
    pub local_start: usize,
    pub local_end: usize,
    pub story_start: usize,
    pub story_end: usize,
    pub first_char_style: usize,
    pub bidi_level: u8,
    pub script_tag: Tag4,
    pub orientation: ResolvedOrientation,
    pub face: Option<Arc<InstantiatedFace>>,
    pub base_size: f64,
    pub face_size: f64,
    pub width_ratio: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub reduced_small_cap: bool,
    pub glyphs: Vec<ShapedGlyph>,
    pub internal_stops: Vec<usize>,
    pub break_before: BreakKind,
    pub joins_prev: bool,
    pub joins_next: bool,
    pub unsafe_to_break: bool,
    pub unsafe_to_concat: bool,
    pub safe_to_insert_tatweel: bool,
    pub is_whitespace: bool,
    pub is_default_ignorable: bool,
    pub display_range: (usize, usize),
}

impl Unit {
    pub fn units_per_em(&self) -> f64 {
        self.face
            .as_ref()
            .map_or(1000.0, |f| f64::from(f.instance.units_per_em().max(1)))
    }

    pub fn raw_inline_advance(&self) -> i64 {
        match self.orientation {
            ResolvedOrientation::VerticalUpright => {
                self.glyphs.iter().map(|g| -i64::from(g.y_advance)).sum()
            }
            ResolvedOrientation::Horizontal | ResolvedOrientation::VerticalSideways => {
                self.glyphs.iter().map(|g| i64::from(g.x_advance)).sum()
            }
        }
    }

    fn made_up_bold_em(&self) -> f64 {
        let thickened = self.face.as_ref().is_some_and(|face| face.synthesis & 1 != 0);
        if thickened && !self.is_whitespace && !self.joins_next { ADVANCE_EM } else { 0.0 }
    }

    pub fn natural_inline_px(&self) -> f64 {
        match &self.kind {
            UnitKind::HardBreak => 0.0,
            UnitKind::Tab => 4.0 * self.base_size,
            UnitKind::MissingBox => self.base_size * 0.6 * self.scale_x,
            UnitKind::Drawing(_, adv_em) => *adv_em * self.base_size,
            UnitKind::Combined(cell) => cell.em_size,
            UnitKind::Glyphs => {
                let raw = self.raw_inline_advance() as f64;
                let upem = self.units_per_em();
                let em = raw / upem + self.made_up_bold_em();
                let sc = if self.reduced_small_cap { 0.75 } else { 1.0 };
                match self.orientation {
                    ResolvedOrientation::VerticalUpright => {
                        em * self.face_size * self.scale_y * sc
                    }
                    ResolvedOrientation::Horizontal | ResolvedOrientation::VerticalSideways => {
                        em * self.face_size * self.width_ratio * self.scale_x * sc
                    }
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct ShapedParagraph {
    pub para_index: usize,
    pub display: Vec<DisplayChar>,
    pub units: Vec<Unit>,
    pub insertion_face: Option<Arc<InstantiatedFace>>,
    pub insertion_base_size: f64,
    pub insertion_face_size: f64,
    pub annotations: ParagraphAnnotations,
}

#[derive(Debug)]
pub enum ShapeOutcome {
    Ready(ShapedParagraph),
    Pending(Vec<AssetTicket>),
    NeedChoice(Vec<ChoiceReason>),
    Cancelled,
}

pub fn is_joining_char(ch: char) -> bool {
    let jt = CodePointMapData::<JoiningType>::new().get(ch);
    matches!(
        jt,
        JoiningType::DualJoining
            | JoiningType::LeftJoining
            | JoiningType::RightJoining
            | JoiningType::JoinCausing
    )
}

fn joins_to_next(ch: char) -> bool {
    let jt = CodePointMapData::<JoiningType>::new().get(ch);
    matches!(
        jt,
        JoiningType::DualJoining | JoiningType::LeftJoining | JoiningType::JoinCausing
    )
}

fn joins_to_prev(ch: char) -> bool {
    let jt = CodePointMapData::<JoiningType>::new().get(ch);
    matches!(
        jt,
        JoiningType::DualJoining | JoiningType::RightJoining | JoiningType::JoinCausing
    )
}

fn is_transparent_joining(ch: char) -> bool {
    CodePointMapData::<JoiningType>::new().get(ch) == JoiningType::Transparent
}

fn compute_joining_edges(display: &[DisplayChar]) -> Vec<(bool, bool)> {
    let n = display.len();
    let mut edges = vec![(false, false); n];
    let mut prev_non_transparent: Option<usize> = None;
    for i in 0..n {
        let ch = display[i].ch;
        if ch == '\u{200C}' {
            prev_non_transparent = None;
            continue;
        }
        if is_transparent_joining(ch) {
            if let Some(p) = prev_non_transparent {
                edges[i].0 = edges[p].0;
                edges[i].1 = edges[p].1;
            }
            continue;
        }
        if let Some(p) = prev_non_transparent
            && joins_to_next(display[p].ch)
            && joins_to_prev(ch)
        {
            edges[p].1 = true;
            edges[i].0 = true;
            for mid in edges.iter_mut().take(i).skip(p + 1) {
                mid.0 = true;
                mid.1 = true;
            }
        }
        prev_non_transparent = Some(i);
    }
    edges
}

fn detect_presentation(
    para: &Paragraph,
    display: &[DisplayChar],
    start: usize,
    end: usize,
    symbol_mode: SymbolMode,
) -> GlyphPresentation {
    let first = display[start].ch;
    if is_nerd_font_icon_pua(first)
        && !(symbol_mode == SymbolMode::Device && matches!(u32::from(first), 0xF020..=0xF0FF))
    {
        return GlyphPresentation::Icon;
    }
    let mut has_fe0f = false;
    let mut has_fe0e = false;
    let mut has_zwj = false;
    let mut is_emoji_default = false;
    let mut has_keycap = false;
    let mut region_count = 0usize;

    for dc in &display[start..end] {
        let row = &para.scalars[dc.scalar_index];
        if dc.ch == '\u{FE0F}' {
            has_fe0f = true;
        }
        if dc.ch == '\u{FE0E}' {
            has_fe0e = true;
        }
        if dc.ch == '\u{200D}' {
            has_zwj = true;
        }
        if dc.ch == '\u{20E3}' {
            has_keycap = true;
        }
        if row.is_region_indicator {
            region_count += 1;
        }
        if row.is_emoji_presentation
            || (dc.ch != dc.original_ch && crate::analyze::is_emoji_by_itself(dc.ch))
        {
            is_emoji_default = true;
        }
    }

    if has_fe0e {
        return GlyphPresentation::Text;
    }
    if has_fe0f || has_zwj || has_keycap || is_emoji_default || region_count >= 2 {
        return GlyphPresentation::Emoji;
    }
    GlyphPresentation::Text
}

fn check_vert_alternate(font: &Font, ch: char) -> bool {
    let Some(base_gid) = font.charmap().map_unicode(ch) else {
        return false;
    };
    let shaper_font = ShaperFont::new(font);
    let mut buf = Buffer::new();
    buf.set_direction(Direction::TopToBottom);
    buf.set_script(Some(Script::COMMON));
    buf.push(ch as u32, 0);
    let feats = [
        Feature::new(Tag::new(b"vert"), 1, ..),
        Feature::new(Tag::new(b"vrt2"), 1, ..),
    ];
    if harfrust::shape(&shaper_font, &mut buf, ShapeOptions::new().features(&feats)).is_err() {
        return false;
    }
    buf.glyph_infos()
        .first()
        .is_some_and(|g| g.glyph_id != base_gid.to_u32())
}

fn resolve_vert_orientation_with_face(
    writing: WritingMode,
    pref: GlyphOrientation,
    ch: char,
    face: &LoadedFace,
) -> ResolvedOrientation {
    if writing == WritingMode::HorizontalTb {
        return ResolvedOrientation::Horizontal;
    }
    match pref {
        GlyphOrientation::Upright => ResolvedOrientation::VerticalUpright,
        GlyphOrientation::Sideways => ResolvedOrientation::VerticalSideways,
        GlyphOrientation::Mixed => {
            let vo = CodePointMapData::<VerticalOrientation>::new().get(ch);
            match vo {
                VerticalOrientation::Upright => ResolvedOrientation::VerticalUpright,
                VerticalOrientation::TransformedUpright => ResolvedOrientation::VerticalUpright,
                VerticalOrientation::TransformedRotated => {
                    if check_vert_alternate(&face.font, ch) {
                        ResolvedOrientation::VerticalUpright
                    } else {
                        ResolvedOrientation::VerticalSideways
                    }
                }
                VerticalOrientation::Rotated => ResolvedOrientation::VerticalSideways,
                _ => ResolvedOrientation::VerticalUpright,
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct RunKey {
    face_key: Option<crate::api::FaceKey>,
    face_reason: MatchReason,
    synthesis: u8,
    base_size_bits: u64,
    size_bits: u64,
    width_ratio_bits: u64,
    scale_x_bits: u64,
    scale_y_bits: u64,
    reduced_small_cap: bool,
    use_smcp: bool,
    optical_size: OpticalSize,
    bidi_level: u8,
    script: Tag4,
    language: String,
    orientation: ResolvedOrientation,
    features: Vec<(Tag4, u32)>,
    axes_bits: Vec<(Tag4, u32)>,
    kerning: Kerning,
    is_special: bool,
}

fn build_features_for_run(
    eff: &EffectiveRunStyle,
    kerning: Kerning,
    orientation: ResolvedOrientation,
    use_smcp: bool,
) -> Vec<Feature> {
    let mut map: BTreeMap<[u8; 4], u32> = BTreeMap::new();
    if kerning == Kerning::Off {
        map.insert(*b"kern", 0);
        map.insert(*b"vkrn", 0);
    }
    if orientation == ResolvedOrientation::VerticalUpright {
        map.insert(*b"vert", 1);
    }
    if use_smcp {
        map.insert(*b"smcp", 1);
    }
    for &(tag, val) in &eff.features {
        map.insert(tag.0, val);
    }
    map.into_iter()
        .map(|(tag, val)| Feature::new(Tag::new(&tag), val, ..))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn shape_slice(
    font: &Font,
    display: &[DisplayChar],
    run_start: usize,
    run_end: usize,
    direction: Direction,
    script_tag: Tag4,
    language: &str,
    features: &[Feature],
    at_para_start: bool,
    at_para_end: bool,
) -> Vec<(u32, ShapedGlyph)> {
    let shaper_font = ShaperFont::new(font);
    let mut buf = Buffer::new();
    buf.set_direction(direction);
    let hr_script = Script::from_iso15924_tag(Tag::new(&script_tag.0)).unwrap_or(Script::LATIN);
    buf.set_script(Some(hr_script));
    if language != "und"
        && let Ok(lang) = harfrust::Language::from_str(language)
    {
        buf.set_language(Some(lang));
    }
    buf.set_cluster_level(ClusterLevel::MonotoneGraphemes);

    let mut flags = BufferFlags::PRODUCE_UNSAFE_TO_CONCAT | BufferFlags::PRODUCE_SAFE_TO_INSERT_TATWEEL;
    if at_para_start {
        flags |= BufferFlags::BEGINNING_OF_TEXT;
    }
    if at_para_end {
        flags |= BufferFlags::END_OF_TEXT;
    }
    buf.set_flags(flags);

    let pre_start = run_start.saturating_sub(5);
    if pre_start < run_start {
        let pre: Vec<u32> = display[pre_start..run_start]
            .iter()
            .take_while(|d| !d.is_hard_break && !d.is_tab)
            .map(|d| d.ch as u32)
            .collect();
        if !pre.is_empty() {
            buf.set_pre_context_codepoints(&pre);
        }
    }
    let post_end = (run_end + 5).min(display.len());
    if run_end < post_end {
        let post: Vec<u32> = display[run_end..post_end]
            .iter()
            .take_while(|d| !d.is_hard_break && !d.is_tab)
            .map(|d| d.ch as u32)
            .collect();
        if !post.is_empty() {
            buf.set_post_context_codepoints(&post);
        }
    }

    for (i, dc) in display.iter().enumerate().take(run_end).skip(run_start) {
        buf.push(dc.ch as u32, i as u32);
    }

    let _ = harfrust::shape(&shaper_font, &mut buf, ShapeOptions::new().features(features));

    let infos = buf.glyph_infos();
    let positions = buf.glyph_positions();
    let mut out = Vec::with_capacity(infos.len());
    for (info, pos) in infos.iter().zip(positions.iter()) {
        out.push((
            info.cluster,
            ShapedGlyph {
                gid: info.glyph_id,
                x_advance: pos.x_advance,
                y_advance: pos.y_advance,
                x_offset: pos.x_offset,
                y_offset: pos.y_offset,
                unsafe_to_break: info.unsafe_to_break(),
                unsafe_to_concat: info.unsafe_to_concat(),
                safe_to_insert_tatweel: info.safe_to_insert_tatweel(),
            },
        ));
    }
    out
}

const OPT_LIG_TAGS: [[u8; 4]; 4] = [*b"liga", *b"clig", *b"dlig", *b"hlig"];

fn cluster_starts_of(shaped: &[(u32, ShapedGlyph)], run_start: usize, run_end: usize) -> Vec<usize> {
    let mut seen = vec![false; run_end - run_start];
    for &(cluster, _) in shaped {
        let c_idx = (cluster as usize).clamp(run_start, run_end - 1);
        seen[c_idx - run_start] = true;
    }
    let mut starts = Vec::new();
    starts.push(run_start);
    for (rel, &on) in seen.iter().enumerate().skip(1) {
        if on {
            starts.push(run_start + rel);
        }
    }
    starts.push(run_end);
    starts
}

fn crossing_clusters(starts: &[usize], seams: &[usize]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut si = 0usize;
    for win in starts.windows(2) {
        let (cs, ce) = (win[0], win[1]);
        while si < seams.len() && seams[si] <= cs {
            si += 1;
        }
        if si < seams.len() && seams[si] < ce {
            out.push((cs, ce));
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn shape_run_local_ligatures(
    font: &Font,
    display: &[DisplayChar],
    joining_edges: &[(bool, bool)],
    para_seams: &[bool],
    run_start: usize,
    run_end: usize,
    direction: Direction,
    script_tag: Tag4,
    language: &str,
    features: &[Feature],
    at_para_start: bool,
    at_para_end: bool,
) -> Vec<(u32, ShapedGlyph)> {
    let mut shaped = shape_slice(
        font,
        display,
        run_start,
        run_end,
        direction,
        script_tag,
        language,
        features,
        at_para_start,
        at_para_end,
    );
    if para_seams.is_empty() {
        return shaped;
    }
    let seams: Vec<usize> = ((run_start + 1)..run_end)
        .filter(|&d| para_seams[d])
        .collect();
    if seams.is_empty() {
        return shaped;
    }
    let mut starts = cluster_starts_of(&shaped, run_start, run_end);
    if crossing_clusters(&starts, &seams).is_empty() {
        return shaped;
    }

    let mut opt_off: Vec<Feature> = features
        .iter()
        .copied()
        .filter(|f| !OPT_LIG_TAGS.contains(&f.tag.into_bytes()))
        .collect();
    for tag in OPT_LIG_TAGS {
        opt_off.push(Feature::new(Tag::new(&tag), 0, ..));
    }
    let opt_off_shaped = shape_slice(
        font,
        display,
        run_start,
        run_end,
        direction,
        script_tag,
        language,
        &opt_off,
        at_para_start,
        at_para_end,
    );
    let opt_off_starts = cluster_starts_of(&opt_off_shaped, run_start, run_end);
    let optional_seams: Vec<usize> = seams
        .into_iter()
        .filter(|s| opt_off_starts.binary_search(s).is_ok())
        .collect();
    if optional_seams.is_empty() {
        return shaped;
    }

    let len = run_end - run_start;
    let mut is_opt_seam = vec![false; len + 1];
    is_opt_seam[0] = true;
    is_opt_seam[len] = true;
    for &s in &optional_seams {
        is_opt_seam[s - run_start] = true;
    }
    let mut masked = vec![false; len];

    loop {
        let crossings = crossing_clusters(&starts, &optional_seams);
        if crossings.is_empty() {
            return shaped;
        }
        let mut changed = false;
        let mut si = 0usize;
        for &(cs, ce) in &crossings {
            while si < optional_seams.len() && optional_seams[si] <= cs {
                si += 1;
            }
            let mut k = si;
            while k < optional_seams.len() && optional_seams[k] < ce {
                let seam = optional_seams[k];
                let left_n = display[cs..seam].iter().filter(|d| d.is_grapheme_start).count().max(1);
                let right_n = display[seam..ce].iter().filter(|d| d.is_grapheme_start).count().max(1);
                let (ms, me) = if left_n <= right_n { (cs, seam) } else { (seam, ce) };
                for m in &mut masked[(ms - run_start)..(me - run_start)] {
                    if !*m {
                        *m = true;
                        changed = true;
                    }
                }
                k += 1;
            }
        }
        if !changed {
            return shaped;
        }

        for r in 0..len {
            if !masked[r]
                && is_opt_seam[r]
                && is_opt_seam[r + 1]
                && (r == 0 || masked[r - 1])
                && (r + 1 == len || masked[r + 1])
                && display[run_start + r].is_grapheme_start
                && (r + 1 == len || display[run_start + r + 1].is_grapheme_start)
            {
                masked[r] = true;
            }
        }
        if masked.iter().all(|&m| m) {
            return opt_off_shaped;
        }

        let mut ranges: Vec<(usize, usize)> = Vec::new();
        let mut r = 0usize;
        while r < len {
            if !masked[r] {
                r += 1;
                continue;
            }
            let rs = r;
            while r < len && masked[r] {
                r += 1;
            }
            ranges.push((run_start + rs, run_start + r));
        }

        let unsafe_start = (ranges.len() > 128).then(|| {
            let mut flags = vec![false; len];
            for &(c, ref g) in &shaped {
                if g.unsafe_to_break {
                    flags[(c as usize).clamp(run_start, run_end - 1) - run_start] = true;
                }
            }
            flags
        });
        let mut combined = Vec::with_capacity(shaped.len());
        let (mut c_lo, mut ri) = (run_start, 0usize);
        while c_lo < run_end {
            let mut c_hi = if ri + 128 < ranges.len() { ranges[ri + 128].0 } else { run_end };
            if let Some(ref u) = unsafe_start {
                while c_hi < run_end
                    && (u[c_hi - run_start]
                        || joining_edges[c_hi].0
                        || !display[c_hi].is_grapheme_start
                        || starts.binary_search(&c_hi).is_err())
                {
                    c_hi += 1;
                }
            }
            if c_hi <= c_lo {
                c_hi = run_end;
            }
            while ri < ranges.len() && ranges[ri].1 <= c_lo {
                ri += 1;
            }
            let mut local_feats = features.to_vec();
            let mut rj = ri;
            while rj < ranges.len() && ranges[rj].0 < c_hi {
                let a = ranges[rj].0.max(c_lo);
                let b = ranges[rj].1.min(c_hi);
                if a < b {
                    for tag in OPT_LIG_TAGS {
                        local_feats.push(Feature {
                            tag: Tag::new(&tag),
                            value: 0,
                            start: a as u32,
                            end: b as u32,
                        });
                    }
                }
                rj += 1;
            }
            let part = shape_slice(
                font,
                display,
                c_lo,
                c_hi,
                direction,
                script_tag,
                language,
                &local_feats,
                at_para_start && c_lo == run_start,
                at_para_end && c_hi == run_end,
            );
            if direction == Direction::RightToLeft {
                combined.splice(0..0, part);
            } else {
                combined.extend(part);
            }
            c_lo = c_hi;
            while ri < ranges.len() && ranges[ri].1 <= c_lo {
                ri += 1;
            }
        }
        shaped = combined;
        starts = cluster_starts_of(&shaped, run_start, run_end);
    }
}

pub fn probe_tatweel_growth(
    unit: &Unit,
    display: &[DisplayChar],
    language: &str,
) -> Option<(f64, Vec<ShapedGlyph>)> {
    let face = unit.face.as_ref()?;
    if unit.kind != UnitKind::Glyphs || unit.orientation == ResolvedOrientation::VerticalUpright {
        return None;
    }
    let direction = if unit.bidi_level % 2 == 1 {
        Direction::RightToLeft
    } else {
        Direction::LeftToRight
    };
    let shaper_font = ShaperFont::new(&face.instance);
    let hr_script = Script::from_iso15924_tag(Tag::new(&unit.script_tag.0)).unwrap_or(Script::ARABIC);
    let run_s = unit.display_range.0;
    let run_e = unit.display_range.1;
    let mut buf = Buffer::new();
    buf.set_direction(direction);
    buf.set_script(Some(hr_script));
    if language != "und"
        && let Ok(lang) = harfrust::Language::from_str(language)
    {
        buf.set_language(Some(lang));
    }
    buf.set_cluster_level(ClusterLevel::MonotoneGraphemes);
    if run_s > 0 {
        let pre: Vec<u32> = display[run_s.saturating_sub(4)..run_s]
            .iter()
            .map(|d| d.ch as u32)
            .collect();
        buf.set_pre_context_codepoints(&pre);
    }
    if run_e < display.len() {
        let post: Vec<u32> = display[run_e..(run_e + 4).min(display.len())]
            .iter()
            .map(|d| d.ch as u32)
            .collect();
        buf.set_post_context_codepoints(&post);
    }
    for (i, dc) in display.iter().enumerate().take(run_e).skip(run_s) {
        buf.push(dc.ch as u32, i as u32);
    }
    buf.push('\u{0640}' as u32, run_s as u32);

    harfrust::shape(&shaper_font, &mut buf, ShapeOptions::new()).ok()?;
    let infos = buf.glyph_infos();
    let positions = buf.glyph_positions();
    if infos.iter().any(|g| g.glyph_id == 0) {
        return None;
    }
    let mut new_glyphs = Vec::with_capacity(infos.len());
    let mut new_raw = 0i64;
    for (info, pos) in infos.iter().zip(positions.iter()) {
        new_raw += i64::from(pos.x_advance);
        new_glyphs.push(ShapedGlyph {
            gid: info.glyph_id,
            x_advance: pos.x_advance,
            y_advance: pos.y_advance,
            x_offset: pos.x_offset,
            y_offset: pos.y_offset,
            unsafe_to_break: info.unsafe_to_break(),
            unsafe_to_concat: info.unsafe_to_concat(),
            safe_to_insert_tatweel: info.safe_to_insert_tatweel(),
        });
    }
    let old_raw = unit.raw_inline_advance();
    let delta_raw = new_raw - old_raw;
    if delta_raw <= 0 {
        return None;
    }
    let upem = unit.units_per_em();
    let sc = if unit.reduced_small_cap { 0.75 } else { 1.0 };
    let growth_px = (delta_raw as f64 / upem) * unit.face_size * unit.width_ratio * unit.scale_x * sc;
    (growth_px > 0.0).then_some((growth_px, new_glyphs))
}

pub(crate) fn find_replacement_at(story: &Story, start: usize) -> Option<(usize, usize, u64, &TreatmentReplacement)> {
    for sp in story.spans.iter() {
        let SpanBody::Treatment(tr) = &sp.body else {
            continue;
        };
        let Some(ref rep) = tr.replacement else {
            continue;
        };
        let s = sp.range.start as usize;
        let e = s.saturating_add(sp.range.len as usize);
        if s == start {
            return Some((s, e, sp.mark, rep));
        }
    }
    None
}

fn font_has_smcp(font: &Font) -> bool {
    let shaper_font = ShaperFont::new(font);
    let Some(base_gid) = font.charmap().map_unicode('a') else {
        return false;
    };
    let mut buf = Buffer::new();
    buf.set_direction(Direction::LeftToRight);
    buf.set_script(Some(Script::LATIN));
    buf.push('a' as u32, 0);
    let feats = [Feature::new(Tag::new(b"smcp"), 1, ..)];
    if harfrust::shape(&shaper_font, &mut buf, ShapeOptions::new().features(&feats)).is_err() {
        return false;
    }
    buf.glyph_infos()
        .first()
        .is_some_and(|g| g.glyph_id != base_gid.to_u32())
}

#[derive(Clone)]
struct ResolvedCharFace {
    loaded: Option<Arc<LoadedFace>>,
    reason: MatchReason,
    orientation: ResolvedOrientation,
}

impl ResolvedCharFace {
    fn fallback(&self) -> Option<&LoadedFace> {
        let is_fallback = matches!(self.reason, MatchReason::Substitute | MatchReason::ScriptFallback);
        self.loaded.as_deref().filter(|_| is_fallback)
    }
}

fn find_preserved_face(
    previous: &PreviousComposition,
    start: usize,
    end: usize,
) -> Option<Option<&layer_core::authored::text::ActualFace>> {
    let s = start as u64;
    let e = end as u64;
    let prev_end = previous.consumed.end().unwrap_or(0);
    if s < previous.consumed.start || e > prev_end {
        return None;
    }
    let is_preserved = previous.preserved_ranges.iter().any(|r| {
        let re = r.end().unwrap_or(0);
        s >= r.start && e <= re
    });
    if !is_preserved {
        return None;
    }
    let mut found: Option<Option<&layer_core::authored::text::ActualFace>> = None;
    for entry in &previous.cluster_faces {
        if entry.source.aux.is_some() {
            continue;
        }
        let cs = entry.source.base.start;
        let ce = entry.source.base.end().unwrap_or(cs);
        if cs < e && ce > s {
            match found {
                None => found = Some(entry.face.as_ref()),
                Some(prev_face) => {
                    if prev_face != entry.face.as_ref() {
                        return Some(None);
                    }
                }
            }
        }
    }
    Some(found.flatten())
}

#[allow(clippy::too_many_arguments)]
pub fn shape_paragraph(
    story: &Story,
    para: &Paragraph,
    shrink: f64,
    fonts: &dyn FontSource,
    session: &mut FontSession,
    previous: Option<&PreviousComposition>,
    consent: SubstitutionConsent,
    work: &mut Work<'_>,
) -> Result<ShapeOutcome, ComposeError> {
    shape_paragraph_inner(
        story,
        para,
        shrink,
        fonts,
        session,
        previous,
        consent,
        work,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn shape_paragraph_inner(
    story: &Story,
    para: &Paragraph,
    shrink: f64,
    fonts: &dyn FontSource,
    session: &mut FontSession,
    previous: Option<&PreviousComposition>,
    consent: SubstitutionConsent,
    work: &mut Work<'_>,
    include_annotations: bool,
) -> Result<ShapeOutcome, ComposeError> {
    if work.is_cancelled() {
        return Ok(ShapeOutcome::Cancelled);
    }

    let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
    let mut pending_tickets: BTreeSet<AssetTicket> = BTreeSet::new();
    let mut choice_reasons: Vec<ChoiceReason> = Vec::new();

    let ins_style = &story.chars[para.insertion_style];
    let ins_eff = resolve_effective_style(ins_style, shrink, None);
    let ins_desc = story
        .fonts
        .get(ins_eff.face_index)
        .ok_or(ComposeError::InvalidStory("Insertion font index out of bounds"))?;
    let ins_query = Query {
        descriptor: ins_desc.clone(),
        axes: ins_eff.axes.clone(),
        language: ins_eff.shaping_language.clone(),
        script: crate::analyze::script_to_tag4(crate::analyze::script_for_language(&ins_eff.language)),
        sequence: String::new(),
        presentation: GlyphPresentation::Text,
        allow_fallback: consent == SubstitutionConsent::AllowFallback,
        require_verified: consent == SubstitutionConsent::RequireVerified
            && (ins_desc.digest.is_some() || ins_desc.catalog.is_some()),
    };
    let insertion_face = match session.resolve_face(
        &ins_query,
        fonts,
        consent,
        TextRange::new(para.story_start as u64, 0),
    ) {
        FaceLookup::Ready(loaded, reason) => Some(Arc::new(instantiate_font(
            &loaded,
            &ins_eff.axes,
            ins_eff.optical_size,
            ins_eff.face_size,
            ins_eff.synthesis,
            reason,
        ))),
        FaceLookup::Pending(t) => {
            pending_tickets.insert(t);
            None
        }
        FaceLookup::NeedChoice(r) => {
            choice_reasons.push(r);
            None
        }
        FaceLookup::Missing => None,
    };

    if para.scalars.is_empty() {
        if !pending_tickets.is_empty() {
            return Ok(ShapeOutcome::Pending(pending_tickets.into_iter().collect()));
        }
        if !choice_reasons.is_empty() {
            return Ok(ShapeOutcome::NeedChoice(choice_reasons));
        }
        return Ok(ShapeOutcome::Ready(ShapedParagraph {
            para_index: para.index,
            display: Vec::new(),
            units: Vec::new(),
            insertion_face,
            insertion_base_size: ins_eff.base_size,
            insertion_face_size: ins_eff.face_size,
            annotations: ParagraphAnnotations::default(),
        }));
    }

    let mut style_primary_faces: Vec<Option<(Arc<LoadedFace>, MatchReason)>> =
        vec![None; story.chars.len()];
    let mut style_has_smcp = vec![false; story.chars.len()];
    let mut style_symbol_mode = vec![SymbolMode::None; story.chars.len()];
    let used_styles: BTreeSet<usize> = para.scalars.iter().map(|s| s.char_style).collect();
    for &c_idx in &used_styles {
        let style = &story.chars[c_idx];
        let eff = resolve_effective_style(style, shrink, None);
        let desc = story
            .fonts
            .get(eff.face_index)
            .ok_or(ComposeError::InvalidStory("Run font index out of bounds"))?;
        let asked = story
            .fonts
            .get(style.face as usize)
            .ok_or(ComposeError::InvalidStory("Run font index out of bounds"))?;
        let query = Query {
            descriptor: desc.clone(),
            axes: eff.axes.clone(),
            language: eff.shaping_language.clone(),
            script: crate::analyze::script_to_tag4(crate::analyze::script_for_language(&eff.language)),
            sequence: String::new(),
            presentation: GlyphPresentation::Text,
            allow_fallback: false,
            require_verified: consent == SubstitutionConsent::RequireVerified
                && (desc.digest.is_some() || desc.catalog.is_some()),
        };
        match session.resolve_face(
            &query,
            fonts,
            consent,
            TextRange::new(para.story_start as u64, (para.story_end - para.story_start) as u64),
        ) {
            FaceLookup::Ready(loaded, reason) => {
                style_has_smcp[c_idx] = font_has_smcp(&loaded.font);
                style_primary_faces[c_idx] = Some((loaded, reason));
            }
            FaceLookup::Pending(t) => {
                pending_tickets.insert(t);
            }
            FaceLookup::NeedChoice(r) => {
                choice_reasons.push(r);
            }
            FaceLookup::Missing => {}
        }
        if let Some(enc) = SymbolEncoding::for_descriptor(asked) {
            let has_device = !eff.is_stand_in
                && style_primary_faces[c_idx]
                    .as_ref()
                    .is_some_and(|(loaded, _)| loaded.origin == FontOrigin::Device);
            style_symbol_mode[c_idx] = if has_device {
                SymbolMode::Device
            } else {
                SymbolMode::Map(enc)
            };
            style_has_smcp[c_idx] = false;
        }
    }

    let combined_ranges = resolve_upright_combined_ranges(story, para);
    let in_combined = |story_start: usize, story_end: usize| -> bool {
        combined_ranges
            .iter()
            .any(|cr| story_start >= cr.story_start && story_end <= cr.story_end)
    };

    let display = build_display_chars(
        story,
        para,
        shrink,
        &|c_idx| !style_has_smcp[c_idx],
        &|c_idx| style_symbol_mode[c_idx],
    );
    work.charge_scalars(display.len() as u64)?;
    if work.is_cancelled() {
        return Ok(ShapeOutcome::Cancelled);
    }

    let joining_edges = compute_joining_edges(&display);
    let mut resolved_faces: Vec<ResolvedCharFace> = Vec::with_capacity(display.len());
    for dc in &display {
        resolved_faces.push(ResolvedCharFace {
            loaded: None,
            reason: MatchReason::Name,
            orientation: dc.orientation,
        });
    }

    let mut groups: Vec<(usize, usize)> = Vec::new();
    let mut g_start = 0usize;
    while g_start < display.len() {
        let mut g_end = g_start + 1;
        while g_end < display.len() && !display[g_end].is_grapheme_start {
            g_end += 1;
        }
        if is_joining_char(display[g_start].ch) {
            while g_end < display.len()
                && (joining_edges[g_end - 1].1 || is_transparent_joining(display[g_end].ch))
                && display[g_end].script_tag == display[g_start].script_tag
            {
                g_end += 1;
                while g_end < display.len() && !display[g_end].is_grapheme_start {
                    g_end += 1;
                }
            }
        }
        groups.push((g_start, g_end));
        g_start = g_end;
    }

    let mut scratch = Vec::new();
    for &(gs, ge) in &groups {
        if display[gs].is_tab || display[gs].is_hard_break {
            continue;
        }
        let first_dc = &display[gs];
        let style = &story.chars[first_dc.char_style];
        let eff = resolve_effective_style(style, shrink, None);
        let desc = &story.fonts[eff.face_index];
        let seq: String = display[gs..ge].iter().map(|d| d.ch).collect();
        let pres = detect_presentation(para, &display, gs, ge, style_symbol_mode[first_dc.char_style]);

        let mut picked: Option<(Arc<LoadedFace>, MatchReason)> = None;
        let group_story_start = first_dc.story_start;
        let group_story_end = display[ge - 1].story_end;
        let group_range = TextRange::new(
            group_story_start as u64,
            (group_story_end - group_story_start) as u64,
        );

        if let Some(prev) = previous
            && let Some(prev_face_opt) =
                find_preserved_face(prev, group_story_start, group_story_end)
        {
            match prev_face_opt {
                Some(prev_actual) => {
                    let prev_q = Query {
                        descriptor: prev_actual.descriptor.clone(),
                        axes: prev_actual.axes.to_vec(),
                        language: eff.shaping_language.clone(),
                        script: first_dc.script_tag,
                        sequence: seq.clone(),
                        presentation: pres,
                        allow_fallback: false,
                        require_verified: prev_actual.descriptor.digest.is_some()
                            || prev_actual.descriptor.catalog.is_some(),
                    };
                    match session.resolve_face(
                        &prev_q,
                        fonts,
                        SubstitutionConsent::RequireVerified,
                        group_range,
                    ) {
                        FaceLookup::Ready(loaded, _) => {
                            picked = Some((loaded, prev_actual.reason));
                        }
                        FaceLookup::Pending(t) => {
                            pending_tickets.insert(t);
                        }
                        FaceLookup::NeedChoice(r) => {
                            if consent == SubstitutionConsent::RequireVerified {
                                choice_reasons.push(r);
                            }
                        }
                        FaceLookup::Missing => {
                            if consent == SubstitutionConsent::RequireVerified {
                                choice_reasons.push(ChoiceReason::MissingFont {
                                    descriptor: FontDescriptorLite::from(&prev_actual.descriptor),
                                    range: group_range,
                                });
                            }
                        }
                    }
                }
                None => {
                    if consent == SubstitutionConsent::RequireVerified {
                        choice_reasons.push(ChoiceReason::AmbiguousPreviousFace {
                            range: group_range,
                        });
                    }
                }
            }
        }

        let try_icon_override = pres == GlyphPresentation::Icon;
        let try_emoji_override = pres == GlyphPresentation::Emoji;
        let is_flag_pair = ge == gs + 2
            && para.scalars[display[gs].scalar_index].is_region_indicator
            && para.scalars[display[gs + 1].scalar_index].is_region_indicator;
        let has_fe0e = display[gs..ge].iter().any(|d| d.ch == '\u{FE0E}');

        if picked.is_none()
            && try_emoji_override
            && let Some((primary, primary_reason)) = &style_primary_faces[first_dc.char_style]
            && face_draws_in_color(primary, &seq, &mut scratch)
        {
            picked = Some((Arc::clone(primary), *primary_reason));
        }

        if picked.is_none() && try_emoji_override {
            let q = Query {
                descriptor: layer_core::authored::text::FontDescriptor::default(),
                axes: Vec::new(),
                language: eff.language.clone(),
                script: first_dc.script_tag,
                sequence: seq.clone(),
                presentation: GlyphPresentation::Emoji,
                allow_fallback: true,
                require_verified: false,
            };
            match session.resolve_face(
                &q,
                fonts,
                SubstitutionConsent::AllowFallback,
                group_range,
            ) {
                FaceLookup::Ready(loaded, reason) => {
                    picked = Some((loaded, reason));
                }
                FaceLookup::Pending(t) => {
                    pending_tickets.insert(t);
                }
                FaceLookup::NeedChoice(r) => choice_reasons.push(r),
                FaceLookup::Missing => {}
            }
        }

        if picked.is_none() && try_icon_override {
            let primary_is_library_like = style_primary_faces[first_dc.char_style]
                .as_ref()
                .is_some_and(|(primary, _)| {
                    primary.origin == FontOrigin::Library
                        || primary
                            .digest
                            .is_some_and(|d| digest_matches_library_candidate(fonts, d))
                });
            if primary_is_library_like {
                let icon_q = Query {
                    descriptor: layer_core::authored::text::FontDescriptor::default(),
                    axes: Vec::new(),
                    language: eff.language.clone(),
                    script: first_dc.script_tag,
                    sequence: seq.clone(),
                    presentation: GlyphPresentation::Icon,
                    allow_fallback: true,
                    require_verified: false,
                };
                match session.resolve_face(
                    &icon_q,
                    fonts,
                    SubstitutionConsent::AllowFallback,
                    group_range,
                ) {
                    FaceLookup::Ready(loaded, reason) => {
                        picked = Some((loaded, reason));
                    }
                    FaceLookup::Pending(t) => {
                        pending_tickets.insert(t);
                    }
                    FaceLookup::NeedChoice(r) => choice_reasons.push(r),
                    FaceLookup::Missing => {}
                }
            }
        }

        if picked.is_none()
            && !is_flag_pair
            && let Some((primary, primary_reason)) = &style_primary_faces[first_dc.char_style]
            && face_covers_sequence(primary, &seq, pres, &mut scratch)
        {
            picked = Some((Arc::clone(primary), *primary_reason));
        }

        if picked.is_none()
            && !is_flag_pair
            && (consent == SubstitutionConsent::AllowFallback || try_icon_override || try_emoji_override)
        {
            let q = Query {
                descriptor: desc.clone(),
                axes: Vec::new(),
                language: eff.language.clone(),
                script: first_dc.script_tag,
                sequence: seq.clone(),
                presentation: pres,
                allow_fallback: true,
                require_verified: false,
            };
            match session.resolve_face(
                &q,
                fonts,
                SubstitutionConsent::AllowFallback,
                group_range,
            ) {
                FaceLookup::Ready(loaded, reason) => {
                    picked = Some((loaded, reason));
                }
                FaceLookup::Pending(t) => {
                    pending_tickets.insert(t);
                }
                FaceLookup::NeedChoice(r) => choice_reasons.push(r),
                FaceLookup::Missing => {}
            }
        }

        if picked.is_none() && has_fe0e {
            let color_q = Query {
                descriptor: layer_core::authored::text::FontDescriptor::default(),
                axes: Vec::new(),
                language: eff.language.clone(),
                script: first_dc.script_tag,
                sequence: seq.clone(),
                presentation: GlyphPresentation::Emoji,
                allow_fallback: true,
                require_verified: false,
            };
            if let FaceLookup::Ready(loaded, reason) = session.resolve_face(
                &color_q,
                fonts,
                SubstitutionConsent::AllowFallback,
                group_range,
            ) {
                picked = Some((loaded, reason));
            }
        }

        if picked.is_none() && consent == SubstitutionConsent::RequireVerified {
            let range = TextRange::new(
                first_dc.story_start as u64,
                (display[ge - 1].story_end - first_dc.story_start) as u64,
            );
            choice_reasons.push(ChoiceReason::MissingFont {
                descriptor: FontDescriptorLite::from(desc),
                range,
            });
        }

        for idx in gs..ge {
            let pref = story.chars[display[idx].char_style]
                .orientation
                .unwrap_or(GlyphOrientation::Mixed);
            if let Some((ref loaded, reason)) = picked {
                let orient = if in_combined(display[idx].story_start, display[idx].story_end) {
                    ResolvedOrientation::Horizontal
                } else {
                    resolve_vert_orientation_with_face(writing, pref, display[idx].ch, loaded)
                };
                resolved_faces[idx] = ResolvedCharFace {
                    loaded: Some(Arc::clone(loaded)),
                    reason,
                    orientation: orient,
                };
            }
        }
    }

    if !pending_tickets.is_empty() {
        return Ok(ShapeOutcome::Pending(pending_tickets.into_iter().collect()));
    }
    if !choice_reasons.is_empty() {
        return Ok(ShapeOutcome::NeedChoice(choice_reasons));
    }

    let mut run_keys: Vec<RunKey> = Vec::with_capacity(display.len());
    let mut run_effs: Vec<EffectiveRunStyle> = Vec::with_capacity(display.len());

    for (idx, dc) in display.iter().enumerate() {
        let style = &story.chars[dc.char_style];
        let rf = &resolved_faces[idx];
        let asked = story
            .fonts
            .get(style.face as usize)
            .ok_or(ComposeError::InvalidStory("Run font index out of bounds"))?;
        let eff = resolve_effective_style(style, shrink, rf.fallback().map(|drawn| (drawn, asked)));
        let scale_x = style.scale_x.unwrap_or(1.0);
        let scale_y = style.scale_y.unwrap_or(1.0);
        let kerning = match style.kerning.unwrap_or(Kerning::Metrics) {
            Kerning::Off => Kerning::Off,
            Kerning::Metrics | Kerning::Optical => Kerning::Metrics,
        };
        let axes_bits: Vec<(Tag4, u32)> = eff.axes.iter().map(|&(t, v)| (t, v.to_bits())).collect();
        run_keys.push(RunKey {
            face_key: rf.loaded.as_ref().map(|f| f.key),
            face_reason: rf.reason,
            synthesis: eff.synthesis,
            base_size_bits: eff.base_size.to_bits(),
            size_bits: eff.face_size.to_bits(),
            width_ratio_bits: eff.width_ratio.to_bits(),
            scale_x_bits: scale_x.to_bits(),
            scale_y_bits: scale_y.to_bits(),
            reduced_small_cap: dc.reduced_small_cap,
            use_smcp: eff.display_case == TextCase::SmallCaps && style_has_smcp[dc.char_style],
            optical_size: eff.optical_size,
            bidi_level: dc.bidi_level,
            script: dc.script_tag,
            language: eff.shaping_language.clone(),
            orientation: rf.orientation,
            features: eff.features.clone(),
            axes_bits,
            kerning,
            is_special: dc.is_tab || dc.is_hard_break || rf.loaded.is_none(),
        });
        run_effs.push(eff);
    }

    let mut pair_seams: BTreeSet<usize> = BTreeSet::new();
    for sp in story.spans.iter() {
        if let SpanBody::Pair(p) = &sp.body {
            pair_seams.insert((sp.range.start + p.seam) as usize);
        }
    }
    let para_seams = paragraph_seams(story, &display);

    let mut units: Vec<Unit> = Vec::new();
    let mut run_start = 0usize;
    while run_start < display.len() {
        let dc0 = &display[run_start];
        if let Some(cr) = combined_ranges
            .iter()
            .find(|cr| dc0.story_start == cr.story_start)
        {
            let mut c_end = run_start + 1;
            while c_end < display.len() && display[c_end].story_end <= cr.story_end {
                c_end += 1;
            }
            let em_size = cell_size(story, cr.story_start, cr.story_end) * shrink;
            let mut sub_units: Vec<CombinedSubUnit> = Vec::new();
            let mut sub_s = run_start;
            while sub_s < c_end {
                if resolved_faces[sub_s].loaded.is_none() {
                    let mut sub_e = sub_s + 1;
                    while sub_e < c_end && !display[sub_e].is_grapheme_start {
                        sub_e += 1;
                    }
                    let eff = &run_effs[sub_s];
                    let st = &story.chars[display[sub_s].char_style];
                    let sx = st.scale_x.unwrap_or(1.0);
                    let sy = st.scale_y.unwrap_or(1.0);
                    sub_units.push(CombinedSubUnit {
                        story_start: display[sub_s].story_start,
                        story_end: display[sub_e - 1].story_end,
                        first_char_style: display[sub_s].char_style,
                        bidi_level: display[sub_s].bidi_level,
                        face: None,
                        base_size: eff.base_size,
                        face_size: eff.face_size,
                        width_ratio: eff.width_ratio,
                        scale_x: sx,
                        scale_y: sy,
                        reduced_small_cap: display[sub_s].reduced_small_cap,
                        glyphs: Vec::new(),
                        h_advance_px: eff.base_size * 0.6 * sx,
                        h_ascent_px: eff.base_size * 0.8 * sy,
                        h_descent_px: eff.base_size * 0.2 * sy,
                        is_missing: true,
                    });
                    sub_s = sub_e;
                    continue;
                }
                let mut sub_e = sub_s + 1;
                while sub_e < c_end && run_keys[sub_e] == run_keys[sub_s] {
                    sub_e += 1;
                }
                let rf = &resolved_faces[sub_s];
                let loaded = rf.loaded.as_ref().unwrap();
                let eff = &run_effs[sub_s];
                let inst = Arc::new(instantiate_font(
                    loaded,
                    &eff.axes,
                    eff.optical_size,
                    eff.face_size,
                    eff.synthesis,
                    rf.reason,
                ));
                let st0 = &story.chars[display[sub_s].char_style];
                let kerning = st0.kerning.unwrap_or(Kerning::Metrics);
                let features = build_features_for_run(
                    eff,
                    kerning,
                    ResolvedOrientation::Horizontal,
                    run_keys[sub_s].use_smcp,
                );
                let dir = if display[sub_s].bidi_level % 2 == 1 {
                    Direction::RightToLeft
                } else {
                    Direction::LeftToRight
                };
                let shaped = shape_slice(
                    &inst.instance,
                    &display,
                    sub_s,
                    sub_e,
                    dir,
                    display[sub_s].script_tag,
                    &eff.shaping_language,
                    &features,
                    true,
                    true,
                );
                let mut cluster_glyphs: BTreeMap<usize, Vec<ShapedGlyph>> = BTreeMap::new();
                for (cl, g) in shaped {
                    let ci = (cl as usize).clamp(sub_s, sub_e - 1);
                    cluster_glyphs.entry(ci).or_default().push(g);
                }
                let mut starts: Vec<usize> = cluster_glyphs.keys().copied().collect();
                if starts.is_empty() || starts[0] != sub_s {
                    starts.insert(0, sub_s);
                }
                starts.push(sub_e);
                let upem = f64::from(inst.instance.units_per_em().max(1));
                let h_fm = crate::metrics::face_line_metrics(
                    Some(&inst),
                    eff.face_size,
                    st0.scale_x.unwrap_or(1.0),
                    st0.scale_y.unwrap_or(1.0),
                    WritingMode::HorizontalTb,
                    ResolvedOrientation::Horizontal,
                );
                for w in starts.windows(2) {
                    let cs = w[0];
                    let ce = w[1];
                    let gs = cluster_glyphs.remove(&cs).unwrap_or_default();
                    let raw_adv: i64 = gs.iter().map(|g| i64::from(g.x_advance)).sum();
                    let sc = if display[cs].reduced_small_cap { 0.75 } else { 1.0 };
                    let sx = story.chars[display[cs].char_style].scale_x.unwrap_or(1.0);
                    let sy = story.chars[display[cs].char_style].scale_y.unwrap_or(1.0);
                    let adv_px = (raw_adv as f64 / upem) * eff.face_size * eff.width_ratio * sx * sc;
                    sub_units.push(CombinedSubUnit {
                        story_start: display[cs].story_start,
                        story_end: display[ce - 1].story_end,
                        first_char_style: display[cs].char_style,
                        bidi_level: display[cs].bidi_level,
                        face: Some(Arc::clone(&inst)),
                        base_size: eff.base_size,
                        face_size: eff.face_size,
                        width_ratio: eff.width_ratio,
                        scale_x: sx,
                        scale_y: sy,
                        reduced_small_cap: display[cs].reduced_small_cap,
                        glyphs: gs,
                        h_advance_px: adv_px,
                        h_ascent_px: h_fm.ascent,
                        h_descent_px: h_fm.descent,
                        is_missing: false,
                    });
                }
                sub_s = sub_e;
            }

            let primary_face = sub_units.iter().find_map(|s| s.face.clone());
            let is_punct_only = is_punctuation_only_str(&story.text[cr.story_start..cr.story_end]);
            let last_dc = &display[c_end - 1];
            let mut cell = CombinedCell {
                em_size,
                total_h_advance: 0.0,
                compress_x: 1.0,
                baseline_y_frac: 0.8,
                sub_units,
                stop_x_offsets: Vec::new(),
                is_punctuation_only: is_punct_only,
            };
            cell.layout_metrics(em_size, cr.story_start, cr.story_end);
            let internal_stops: Vec<usize> = cell.stop_x_offsets.iter().map(|&(s, _)| s).collect();
            units.push(Unit {
                kind: UnitKind::Combined(Box::new(cell)),
                local_start: dc0.local_start,
                local_end: last_dc.local_end,
                story_start: cr.story_start,
                story_end: cr.story_end,
                first_char_style: dc0.char_style,
                bidi_level: para.paragraph_level,
                script_tag: dc0.script_tag,
                orientation: ResolvedOrientation::VerticalUpright,
                face: primary_face,
                base_size: em_size,
                face_size: em_size,
                width_ratio: 1.0,
                scale_x: 1.0,
                scale_y: 1.0,
                reduced_small_cap: false,
                glyphs: Vec::new(),
                internal_stops,
                break_before: para.breaks[dc0.scalar_index],
                joins_prev: false,
                joins_next: false,
                unsafe_to_break: false,
                unsafe_to_concat: false,
                safe_to_insert_tatweel: false,
                is_whitespace: false,
                is_default_ignorable: false,
                display_range: (run_start, c_end),
            });
            run_start = c_end;
            continue;
        }
        if let Some((_, rep_end, rep_mark, rep)) = find_replacement_at(story, dc0.story_start) {
            let mut g_end = run_start + 1;
            while g_end < display.len() && display[g_end].story_end <= rep_end {
                g_end += 1;
            }
            let eff = &run_effs[run_start];
            let style = &story.chars[dc0.char_style];
            let last_dc = &display[g_end - 1];
            match rep {
                TreatmentReplacement::Drawing { outline, advance } => {
                    units.push(Unit {
                        kind: UnitKind::Drawing(Box::new(outline.clone()), *advance),
                        local_start: dc0.local_start,
                        local_end: last_dc.local_end,
                        story_start: dc0.story_start,
                        story_end: last_dc.story_end,
                        first_char_style: dc0.char_style,
                        bidi_level: dc0.bidi_level,
                        script_tag: dc0.script_tag,
                        orientation: resolved_faces[run_start].orientation,
                        face: resolved_faces[run_start].loaded.as_ref().map(|loaded| {
                            Arc::new(instantiate_font(
                                loaded,
                                &eff.axes,
                                eff.optical_size,
                                eff.face_size,
                                eff.synthesis,
                                resolved_faces[run_start].reason,
                            ))
                        }),
                        base_size: eff.base_size,
                        face_size: eff.face_size,
                        width_ratio: eff.width_ratio,
                        scale_x: style.scale_x.unwrap_or(1.0),
                        scale_y: style.scale_y.unwrap_or(1.0),
                        reduced_small_cap: false,
                        glyphs: Vec::new(),
                        internal_stops: Vec::new(),
                        break_before: para.breaks[dc0.scalar_index],
                        joins_prev: false,
                        joins_next: false,
                        unsafe_to_break: false,
                        unsafe_to_concat: false,
                        safe_to_insert_tatweel: false,
                        is_whitespace: false,
                        is_default_ignorable: false,
                        display_range: (run_start, g_end),
                    });
                    run_start = g_end;
                    continue;
                }
                TreatmentReplacement::Glyph { face: face_idx, gid } => {
                    match session.resolve_glyph_replacement(story, rep_mark, *face_idx, *gid, fonts) {
                        FaceLookup::Ready(loaded, reason) => {
                            let base_axes = style
                                .axes
                                .as_ref()
                                .map(|a| a.to_vec())
                                .unwrap_or_default();
                            let inst = Arc::new(instantiate_font(
                                &loaded,
                                &base_axes,
                                style.optical_size.unwrap_or(OpticalSize::Auto),
                                eff.base_size,
                                style.synthesis.unwrap_or(0),
                                reason,
                            ));
                            let sf = ShaperFont::new(&inst.instance);
                            let g = harfrust::GlyphId::new(*gid);
                            let (x_adv, y_adv, x_off, y_off) = if resolved_faces[run_start].orientation
                                == ResolvedOrientation::VerticalUpright
                            {
                                let (ox, oy) = sf.glyph_v_origin(g);
                                (0, sf.glyph_v_advance(g), -ox, -oy)
                            } else {
                                (sf.glyph_h_advance(g), 0, 0, 0)
                            };
                            units.push(Unit {
                                kind: UnitKind::Glyphs,
                                local_start: dc0.local_start,
                                local_end: last_dc.local_end,
                                story_start: dc0.story_start,
                                story_end: last_dc.story_end,
                                first_char_style: dc0.char_style,
                                bidi_level: dc0.bidi_level,
                                script_tag: dc0.script_tag,
                                orientation: resolved_faces[run_start].orientation,
                                face: Some(inst),
                                base_size: eff.base_size,
                                face_size: eff.base_size,
                                width_ratio: 1.0,
                                scale_x: style.scale_x.unwrap_or(1.0),
                                scale_y: style.scale_y.unwrap_or(1.0),
                                reduced_small_cap: false,
                                glyphs: vec![ShapedGlyph {
                                    gid: *gid,
                                    x_advance: x_adv,
                                    y_advance: y_adv,
                                    x_offset: x_off,
                                    y_offset: y_off,
                                    unsafe_to_break: false,
                                    unsafe_to_concat: false,
                                    safe_to_insert_tatweel: false,
                                }],
                                internal_stops: Vec::new(),
                                break_before: para.breaks[dc0.scalar_index],
                                joins_prev: false,
                                joins_next: false,
                                unsafe_to_break: false,
                                unsafe_to_concat: false,
                                safe_to_insert_tatweel: false,
                                is_whitespace: false,
                                is_default_ignorable: false,
                                display_range: (run_start, g_end),
                            });
                            run_start = g_end;
                            continue;
                        }
                        FaceLookup::Pending(t) => return Ok(ShapeOutcome::Pending(vec![t])),
                        FaceLookup::NeedChoice(r) => return Ok(ShapeOutcome::NeedChoice(vec![r])),
                        FaceLookup::Missing => {
                            return Ok(ShapeOutcome::NeedChoice(vec![
                                ChoiceReason::MissingGlyphReplacement {
                                    mark: rep_mark,
                                    gid: *gid,
                                },
                            ]));
                        }
                    }
                }
            }
        }
        if dc0.is_tab {
            let eff = &run_effs[run_start];
            let style = &story.chars[dc0.char_style];
            let brk = para.breaks[dc0.scalar_index];
            let inst_face = resolved_faces[run_start].loaded.as_ref().map(|loaded| {
                Arc::new(instantiate_font(
                    loaded,
                    &eff.axes,
                    eff.optical_size,
                    eff.face_size,
                    eff.synthesis,
                    resolved_faces[run_start].reason,
                ))
            });
            units.push(Unit {
                kind: UnitKind::Tab,
                local_start: dc0.local_start,
                local_end: dc0.local_end,
                story_start: dc0.story_start,
                story_end: dc0.story_end,
                first_char_style: dc0.char_style,
                bidi_level: dc0.bidi_level,
                script_tag: dc0.script_tag,
                orientation: resolved_faces[run_start].orientation,
                face: inst_face,
                base_size: eff.base_size,
                face_size: eff.face_size,
                width_ratio: eff.width_ratio,
                scale_x: style.scale_x.unwrap_or(1.0),
                scale_y: style.scale_y.unwrap_or(1.0),
                reduced_small_cap: false,
                glyphs: Vec::new(),
                internal_stops: Vec::new(),
                break_before: brk,
                joins_prev: false,
                joins_next: false,
                unsafe_to_break: false,
                unsafe_to_concat: false,
                safe_to_insert_tatweel: false,
                is_whitespace: true,
                is_default_ignorable: false,
                display_range: (run_start, run_start + 1),
            });
            run_start += 1;
            continue;
        }
        if dc0.is_hard_break {
            let eff = &run_effs[run_start];
            let style = &story.chars[dc0.char_style];
            let brk = para.breaks[dc0.scalar_index];
            units.push(Unit {
                kind: UnitKind::HardBreak,
                local_start: dc0.local_start,
                local_end: dc0.local_end,
                story_start: dc0.story_start,
                story_end: dc0.story_end,
                first_char_style: dc0.char_style,
                bidi_level: dc0.bidi_level,
                script_tag: dc0.script_tag,
                orientation: resolved_faces[run_start].orientation,
                face: None,
                base_size: eff.base_size,
                face_size: eff.face_size,
                width_ratio: eff.width_ratio,
                scale_x: style.scale_x.unwrap_or(1.0),
                scale_y: style.scale_y.unwrap_or(1.0),
                reduced_small_cap: false,
                glyphs: Vec::new(),
                internal_stops: Vec::new(),
                break_before: brk,
                joins_prev: false,
                joins_next: false,
                unsafe_to_break: false,
                unsafe_to_concat: false,
                safe_to_insert_tatweel: false,
                is_whitespace: true,
                is_default_ignorable: false,
                display_range: (run_start, run_start + 1),
            });
            run_start += 1;
            continue;
        }
        if resolved_faces[run_start].loaded.is_none() {
            let mut g_end = run_start + 1;
            while g_end < display.len() && !display[g_end].is_grapheme_start {
                g_end += 1;
            }
            if g_end == run_start + 2
                && para.scalars[display[run_start].scalar_index].is_region_indicator
                && para.scalars[display[run_start + 1].scalar_index].is_region_indicator
            {
                let c0 = char::from_u32(
                    u32::from(b'A') + ((display[run_start].ch as u32) - 0x1F1E6),
                )
                .unwrap_or('?');
                let c1 = char::from_u32(
                    u32::from(b'A') + ((display[run_start + 1].ch as u32) - 0x1F1E6),
                )
                .unwrap_or('?');
                let ascii_str: String = [c0, c1].into_iter().collect();
                let eff = &run_effs[run_start];
                let style = &story.chars[dc0.char_style];
                let flag_face = style_primary_faces[dc0.char_style]
                    .as_ref()
                    .filter(|(f, _)| {
                        face_covers_sequence(f, &ascii_str, GlyphPresentation::Text, &mut scratch)
                    })
                    .map(|(f, r)| (Arc::clone(f), *r))
                    .or_else(|| {
                        let q = Query {
                            descriptor: story.fonts[eff.face_index].clone(),
                            axes: Vec::new(),
                            language: eff.language.clone(),
                            script: Tag4(*b"Latn"),
                            sequence: ascii_str.clone(),
                            presentation: GlyphPresentation::Text,
                            allow_fallback: true,
                            require_verified: false,
                        };
                        match session.resolve_face(
                            &q,
                            fonts,
                            SubstitutionConsent::AllowFallback,
                            TextRange::new(
                                dc0.story_start as u64,
                                (display[g_end - 1].story_end - dc0.story_start) as u64,
                            ),
                        ) {
                            FaceLookup::Ready(f, r) => Some((f, r)),
                            _ => None,
                        }
                    });
                if let Some((loaded, reason)) = flag_face {
                    let inst = Arc::new(instantiate_font(
                        &loaded,
                        &eff.axes,
                        eff.optical_size,
                        eff.face_size,
                        eff.synthesis,
                        reason,
                    ));
                    let sf = ShaperFont::new(&inst.instance);
                    let mut buf = Buffer::new();
                    buf.set_direction(Direction::LeftToRight);
                    buf.set_script(Some(Script::LATIN));
                    buf.push(c0 as u32, 0);
                    buf.push(c1 as u32, 1);
                    if harfrust::shape(&sf, &mut buf, ShapeOptions::new()).is_ok() {
                        let glyphs: Vec<ShapedGlyph> = buf
                            .glyph_infos()
                            .iter()
                            .zip(buf.glyph_positions().iter())
                            .map(|(gi, gp)| ShapedGlyph {
                                gid: gi.glyph_id,
                                x_advance: gp.x_advance,
                                y_advance: gp.y_advance,
                                x_offset: gp.x_offset,
                                y_offset: gp.y_offset,
                                unsafe_to_break: false,
                                unsafe_to_concat: false,
                                safe_to_insert_tatweel: false,
                            })
                            .collect();
                        let last_dc = &display[g_end - 1];
                        units.push(Unit {
                            kind: UnitKind::Glyphs,
                            local_start: dc0.local_start,
                            local_end: last_dc.local_end,
                            story_start: dc0.story_start,
                            story_end: last_dc.story_end,
                            first_char_style: dc0.char_style,
                            bidi_level: dc0.bidi_level,
                            script_tag: Tag4(*b"Latn"),
                            orientation: resolved_faces[run_start].orientation,
                            face: Some(inst),
                            base_size: eff.base_size,
                            face_size: eff.face_size,
                            width_ratio: eff.width_ratio,
                            scale_x: style.scale_x.unwrap_or(1.0),
                            scale_y: style.scale_y.unwrap_or(1.0),
                            reduced_small_cap: false,
                            glyphs,
                            internal_stops: Vec::new(),
                            break_before: para.breaks[dc0.scalar_index],
                            joins_prev: false,
                            joins_next: false,
                            unsafe_to_break: false,
                            unsafe_to_concat: false,
                            safe_to_insert_tatweel: false,
                            is_whitespace: false,
                            is_default_ignorable: false,
                            display_range: (run_start, g_end),
                        });
                        run_start = g_end;
                        continue;
                    }
                }
            }
            let eff = &run_effs[run_start];
            let style = &story.chars[dc0.char_style];
            let last_dc = &display[g_end - 1];
            let is_ws = display[run_start..g_end].iter().all(|d| d.ch.is_whitespace());
            let is_ign = display[run_start..g_end]
                .iter()
                .all(|d| is_empty_allowed_codepoint(d.ch));
            units.push(Unit {
                kind: if is_ign {
                    UnitKind::Glyphs
                } else {
                    UnitKind::MissingBox
                },
                local_start: dc0.local_start,
                local_end: last_dc.local_end,
                story_start: dc0.story_start,
                story_end: last_dc.story_end,
                first_char_style: dc0.char_style,
                bidi_level: dc0.bidi_level,
                script_tag: dc0.script_tag,
                orientation: resolved_faces[run_start].orientation,
                face: None,
                base_size: eff.base_size,
                face_size: eff.face_size,
                width_ratio: eff.width_ratio,
                scale_x: style.scale_x.unwrap_or(1.0),
                scale_y: style.scale_y.unwrap_or(1.0),
                reduced_small_cap: dc0.reduced_small_cap,
                glyphs: Vec::new(),
                internal_stops: Vec::new(),
                break_before: para.breaks[dc0.scalar_index],
                joins_prev: false,
                joins_next: false,
                unsafe_to_break: false,
                unsafe_to_concat: false,
                safe_to_insert_tatweel: false,
                is_whitespace: is_ws,
                is_default_ignorable: is_ign,
                display_range: (run_start, g_end),
            });
            run_start = g_end;
            continue;
        }

        let mut run_end = run_start + 1;
        while run_end < display.len()
            && run_keys[run_end] == run_keys[run_start]
            && find_replacement_at(story, display[run_end].story_start).is_none()
            && !combined_ranges
                .iter()
                .any(|cr| display[run_end].story_start == cr.story_start)
            && !pair_seams.contains(&display[run_end].story_start)
        {
            run_end += 1;
        }

        let rf = &resolved_faces[run_start];
        let loaded = rf.loaded.as_ref().unwrap();
        let eff = &run_effs[run_start];
        let inst = Arc::new(instantiate_font(
            loaded,
            &eff.axes,
            eff.optical_size,
            eff.face_size,
            eff.synthesis,
            rf.reason,
        ));
        let style0 = &story.chars[dc0.char_style];
        let kerning = style0.kerning.unwrap_or(Kerning::Metrics);
        let features = build_features_for_run(eff, kerning, rf.orientation, run_keys[run_start].use_smcp);
        let direction = match rf.orientation {
            ResolvedOrientation::VerticalUpright => Direction::TopToBottom,
            ResolvedOrientation::Horizontal | ResolvedOrientation::VerticalSideways => {
                if dc0.bidi_level % 2 == 1 {
                    Direction::RightToLeft
                } else {
                    Direction::LeftToRight
                }
            }
        };

        let at_para_start = run_start == 0 || display[run_start - 1].is_hard_break;
        let at_para_end = run_end == display.len() || display[run_end].is_hard_break;

        let shaped = shape_run_local_ligatures(
            &inst.instance,
            &display,
            &joining_edges,
            &para_seams,
            run_start,
            run_end,
            direction,
            dc0.script_tag,
            &eff.shaping_language,
            &features,
            at_para_start,
            at_para_end,
        );

        let mut cluster_glyphs: BTreeMap<usize, Vec<ShapedGlyph>> = BTreeMap::new();
        for (cluster, glyph) in shaped {
            let c_idx = (cluster as usize).clamp(run_start, run_end - 1);
            cluster_glyphs.entry(c_idx).or_default().push(glyph);
        }

        let mut cluster_starts: Vec<usize> = cluster_glyphs.keys().copied().collect();
        if cluster_starts.is_empty() || cluster_starts[0] != run_start {
            cluster_starts.insert(0, run_start);
        }
        cluster_starts.push(run_end);

        for win in cluster_starts.windows(2) {
            let c_start = win[0];
            let c_end = win[1];
            let first = &display[c_start];
            let last = &display[c_end - 1];
            let glyphs = cluster_glyphs.remove(&c_start).unwrap_or_default();

            let mut internal_stops = Vec::new();
            for dc in display.iter().take(c_end).skip(c_start + 1) {
                if dc.is_grapheme_start
                    && dc.story_start > first.story_start
                    && dc.story_start < last.story_end
                    && internal_stops.last().copied() != Some(dc.story_start)
                {
                    internal_stops.push(dc.story_start);
                }
            }

            let unsafe_to_break = glyphs.iter().any(|g| g.unsafe_to_break);
            let unsafe_to_concat = glyphs.iter().any(|g| g.unsafe_to_concat);
            let safe_to_insert_tatweel = glyphs.iter().any(|g| g.safe_to_insert_tatweel);
            let joins_prev = joining_edges[c_start].0;
            let joins_next = joining_edges[c_end - 1].1;
            let is_ws = display[c_start..c_end]
                .iter()
                .all(|d| d.ch.is_whitespace());
            let is_ign = display[c_start..c_end]
                .iter()
                .all(|d| is_empty_allowed_codepoint(d.ch));

            let mut brk = para.breaks[first.scalar_index];
            if joins_prev && brk == BreakKind::Emergency {
                brk = BreakKind::Forbidden;
            }

            let style_first = &story.chars[first.char_style];
            units.push(Unit {
                kind: UnitKind::Glyphs,
                local_start: first.local_start,
                local_end: last.local_end,
                story_start: first.story_start,
                story_end: last.story_end,
                first_char_style: first.char_style,
                bidi_level: first.bidi_level,
                script_tag: first.script_tag,
                orientation: rf.orientation,
                face: Some(Arc::clone(&inst)),
                base_size: eff.base_size,
                face_size: eff.face_size,
                width_ratio: eff.width_ratio,
                scale_x: style_first.scale_x.unwrap_or(1.0),
                scale_y: style_first.scale_y.unwrap_or(1.0),
                reduced_small_cap: first.reduced_small_cap,
                glyphs,
                internal_stops,
                break_before: brk,
                joins_prev,
                joins_next,
                unsafe_to_break,
                unsafe_to_concat,
                safe_to_insert_tatweel,
                is_whitespace: is_ws,
                is_default_ignorable: is_ign,
                display_range: (c_start, c_end),
            });
        }

        run_start = run_end;
    }

    let annotations = if include_annotations {
        match shape_paragraph_annotations(story, para, shrink, fonts, session, consent, work)? {
            AnnotationsOutcome::Ready(a) => a,
            AnnotationsOutcome::Pending(tickets) => return Ok(ShapeOutcome::Pending(tickets)),
            AnnotationsOutcome::NeedChoice(reasons) => return Ok(ShapeOutcome::NeedChoice(reasons)),
            AnnotationsOutcome::Cancelled => return Ok(ShapeOutcome::Cancelled),
        }
    } else {
        ParagraphAnnotations::default()
    };

    for rp in &annotations.reading_pairs {
        for u in &mut units {
            if u.story_start > rp.base_start && u.story_start < rp.base_end {
                u.break_before = BreakKind::Forbidden;
            }
        }
    }
    for sp in story.spans.iter() {
        if let SpanBody::Pair(_) = &sp.body {
            let s = sp.range.start as usize;
            let e = sp.range.end().unwrap_or(sp.range.start) as usize;
            for u in &mut units {
                if u.story_start > s && u.story_start < e && u.break_before == BreakKind::Emergency {
                    u.break_before = BreakKind::Forbidden;
                }
            }
        }
    }

    Ok(ShapeOutcome::Ready(ShapedParagraph {
        para_index: para.index,
        display,
        units,
        insertion_face,
        insertion_base_size: ins_eff.base_size,
        insertion_face_size: ins_eff.face_size,
        annotations,
    }))
}
