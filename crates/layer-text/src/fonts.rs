use crate::api::{
    AssetTicket, Candidate, ChoiceReason, ComposeError, FaceKey, FontDataSource, FontDescriptorLite,
    FontOrigin, FontSource, GlyphPresentation, Load, Query, SubstitutionConsent,
};
use crate::outlines::{glyph_has_color_or_bitmap, glyph_has_outline_ink};
use harfrust::{Buffer, Font, GlyphId, ShapeOptions, ShaperFont, Tag};
use icu_properties::{
    CodePointSetData,
    props::{DefaultIgnorableCodePoint, GeneralCategory},
    CodePointMapData,
};
use layer_core::authored::text::{
    ActualFace, CharStyle, FamilyClass, FontDescriptor, FontSlant, MatchReason, OpticalSize,
    Story, Tag4, TextCase, TextRange, canon_f32, canon_f64,
};
use read_fonts::model::{Blob, Source, Variation};
use read_fonts::types::NameId;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

#[derive(Clone)]
pub struct LoadedFace {
    pub key: FaceKey,
    pub font: Font,
    pub face_index: u32,
    pub digest: Option<[u8; 32]>,
    pub is_table_only: bool,
    pub descriptor: FontDescriptor,
    pub origin: FontOrigin,
    pub is_color: bool,
    pub has_color_or_bitmap: bool,
    pub is_icon_font: bool,
    pub is_menu_font: bool,
    pub family_class: FamilyClass,
    pub catalog_order: u32,
}

impl std::fmt::Debug for LoadedFace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedFace")
            .field("key", &self.key)
            .field("face_index", &self.face_index)
            .field("has_digest", &self.digest.is_some())
            .field("descriptor", &self.descriptor)
            .finish()
    }
}

#[derive(Clone)]
pub struct InstantiatedFace {
    pub loaded: Arc<LoadedFace>,
    pub instance: Font,
    pub effective_axes: Vec<(Tag4, f32)>,
    pub synthesis: u8,
    pub reason: MatchReason,
    pub auto_opsz: bool,
}

impl std::fmt::Debug for InstantiatedFace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstantiatedFace")
            .field("loaded", &self.loaded)
            .field("effective_axes", &self.effective_axes)
            .field("synthesis", &self.synthesis)
            .field("reason", &self.reason)
            .finish()
    }
}

impl InstantiatedFace {
    pub fn to_actual_face(&self) -> ActualFace {
        ActualFace {
            descriptor: self.loaded.descriptor.clone(),
            axes: self.effective_axes.clone().into(),
            synthesis: self.synthesis,
            reason: self.reason,
        }
    }
}

#[derive(Clone, Debug)]
pub struct EffectiveRunStyle {
    pub face_index: usize,
    pub base_size: f64,
    pub face_size: f64,
    pub width_ratio: f64,
    pub axes: Vec<(Tag4, f32)>,
    pub optical_size: OpticalSize,
    pub features: Vec<(Tag4, u32)>,
    pub synthesis: u8,
    pub language: String,
    pub shaping_language: String,
    pub display_case: TextCase,
    pub is_stand_in: bool,
}

fn fallback_axes(drawn: &LoadedFace, asked: &FontDescriptor, style: &CharStyle) -> Vec<(Tag4, f32)> {
    let wght = Tag4(*b"wght");
    if drawn.font.axes().get_by_tag(Tag::new(&wght.0)).is_none() {
        return Vec::new();
    }
    let chosen = style.axes.iter().flatten().find(|(tag, _)| *tag == wght).map(|&(_, weight)| weight);
    let weight = chosen.unwrap_or(asked.weight.unwrap_or(400.0) as f32);
    let drawn_bold = style.synthesis.unwrap_or(0) & 1 != 0;
    vec![(wght, canon_f32(if drawn_bold { weight.max(700.0) } else { weight }))]
}

pub fn resolve_effective_style(
    style: &CharStyle,
    shrink: f64,
    fallback: Option<(&LoadedFace, &FontDescriptor)>,
) -> EffectiveRunStyle {
    let base_size = style.size.unwrap_or(16.0) * shrink;
    let lang = style
        .language
        .as_deref()
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| "und".to_string());
    let base_case = style.case.unwrap_or(TextCase::Normal);
    if fallback.is_none()
        && let Some(si) = &style.stand_in
    {
        let mut feat_map: BTreeMap<[u8; 4], u32> = BTreeMap::new();
        if let Some(base_feats) = &style.features {
            for &(tag, val) in base_feats.iter() {
                feat_map.insert(tag.0, val);
            }
        }
        for &(tag, val) in si.features.iter() {
            feat_map.insert(tag.0, val);
        }
        let features: Vec<(Tag4, u32)> = feat_map
            .into_iter()
            .map(|(t, v)| (Tag4(t), v))
            .collect();
        let mut axes: Vec<(Tag4, f32)> = si
            .axes
            .iter()
            .map(|&(t, v)| (t, canon_f32(v)))
            .collect();
        axes.sort_by_key(|(t, _)| t.0);
        let shaping_language = si
            .language
            .as_deref()
            .map(crate::east_asian::shaping_language_for_c4)
            .unwrap_or_else(|| crate::east_asian::shaping_language_for_c4(&lang));
        return EffectiveRunStyle {
            face_index: si.face as usize,
            base_size,
            face_size: base_size * si.size_ratio,
            width_ratio: si.width_ratio,
            axes,
            optical_size: style.optical_size.unwrap_or(OpticalSize::Auto),
            features,
            synthesis: si.synthesis,
            language: lang,
            shaping_language,
            display_case: si.case.unwrap_or(base_case),
            is_stand_in: true,
        };
    }

    let mut features: Vec<(Tag4, u32)> = style
        .features
        .as_ref()
        .map(|f| f.to_vec())
        .unwrap_or_default();
    features.sort_by_key(|(t, _)| t.0);

    let mut axes = match fallback {
        Some((drawn, asked)) => fallback_axes(drawn, asked, style),
        None => style.axes.iter().flatten().map(|&(t, x)| (t, canon_f32(x))).collect(),
    };
    axes.sort_by_key(|(t, _)| t.0);

    EffectiveRunStyle {
        face_index: style.face as usize,
        base_size,
        face_size: base_size,
        width_ratio: 1.0,
        axes,
        optical_size: style.optical_size.unwrap_or(OpticalSize::Auto),
        features,
        synthesis: if fallback.is_some() {
            0
        } else {
            style.synthesis.unwrap_or(0)
        },
        language: lang.clone(),
        shaping_language: crate::east_asian::shaping_language_for_c4(&lang),
        display_case: style
            .stand_in
            .as_ref()
            .and_then(|s| s.case)
            .unwrap_or(base_case),
        is_stand_in: false,
    }
}

pub fn instantiate_font(
    loaded: &Arc<LoadedFace>,
    requested_axes: &[(Tag4, f32)],
    optical_size: OpticalSize,
    effective_px: f64,
    synthesis: u8,
    reason: MatchReason,
) -> InstantiatedFace {
    let font_axes = loaded.font.axes();
    if font_axes.is_empty() {
        return InstantiatedFace {
            loaded: Arc::clone(loaded),
            instance: loaded.font.clone(),
            effective_axes: Vec::new(),
            synthesis,
            reason,
            auto_opsz: false,
        };
    }

    let mut requested: BTreeMap<[u8; 4], f32> = BTreeMap::new();
    for &(tag, val) in requested_axes {
        requested.insert(tag.0, canon_f32(val));
    }

    let mut auto_opsz = false;
    let opsz_tag = *b"opsz";
    if optical_size == OpticalSize::Auto && !requested.contains_key(&opsz_tag) {
        let auto_pt = canon_f32((effective_px * 72.0 / 96.0) as f32);
        if font_axes.get_by_tag(Tag::new(&opsz_tag)).is_some() {
            requested.insert(opsz_tag, auto_pt);
            auto_opsz = true;
        }
    }

    let mut variations = Vec::with_capacity(font_axes.len() as usize);
    let mut effective_axes = Vec::with_capacity(font_axes.len() as usize);
    for axis in font_axes.iter() {
        let tag_bytes = axis.tag().to_be_bytes();
        let raw = requested
            .get(&tag_bytes)
            .copied()
            .unwrap_or_else(|| axis.default_value());
        let min = axis.min_value();
        let max = axis.max_value().max(min);
        let clamped = canon_f32(raw.clamp(min, max));
        variations.push(Variation::new(axis.tag(), clamped));
        effective_axes.push((Tag4(tag_bytes), clamped));
    }
    effective_axes.sort_by_key(|(t, _)| t.0);

    let instance = loaded
        .font
        .instance_builder()
        .variations(variations)
        .build();

    InstantiatedFace {
        loaded: Arc::clone(loaded),
        instance,
        effective_axes,
        synthesis,
        reason,
        auto_opsz,
    }
}

pub fn is_empty_allowed_codepoint(ch: char) -> bool {
    if ch.is_whitespace() || ch.is_control() {
        return true;
    }
    if matches!(ch, '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}' | '\u{2800}') {
        return true;
    }
    let ignorable = CodePointSetData::new::<DefaultIgnorableCodePoint>();
    if ignorable.contains(ch) {
        return true;
    }
    let gc = CodePointMapData::<GeneralCategory>::new().get(ch);
    matches!(
        gc,
        GeneralCategory::SpaceSeparator
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
            | GeneralCategory::Format
            | GeneralCategory::Control
    )
}

pub fn is_nerd_font_icon_pua(ch: char) -> bool {
    let cp = ch as u32;
    if cp == 0xEC03 {
        return false;
    }
    matches!(cp, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD)
}

pub fn sequence_is_alnum(seq: &str) -> bool {
    seq.chars().any(|ch| ch.is_alphanumeric())
}

pub fn face_covers_char(
    face: &LoadedFace,
    ch: char,
    presentation: GlyphPresentation,
    scratch: &mut Vec<u8>,
) -> bool {
    let Some(gid) = face.font.charmap().map_unicode(ch) else {
        return false;
    };
    if gid == GlyphId::NOTDEF {
        return false;
    }
    if is_empty_allowed_codepoint(ch)
        || (ch == '\u{F020}' && face.font.charmap().unicode_is_symbol())
    {
        return true;
    }
    if presentation == GlyphPresentation::Emoji {
        if glyph_has_color_or_bitmap(&face.font, gid) {
            return true;
        }
        return glyph_has_outline_ink(&face.font, gid, scratch);
    }
    if glyph_has_color_or_bitmap(&face.font, gid) {
        return true;
    }
    glyph_has_outline_ink(&face.font, gid, scratch)
        || ch.is_alphabetic() && is_built_from_parts(&face.font, ch, scratch)
}

fn is_built_from_parts(font: &Font, ch: char, scratch: &mut Vec<u8>) -> bool {
    let mut buffer = Buffer::new();
    buffer.push(ch as u32, 0);
    buffer.guess_segment_properties();
    harfrust::shape(&ShaperFont::new(font), &mut buffer, ShapeOptions::new()).is_ok()
        && buffer
            .glyph_infos()
            .iter()
            .any(|part| glyph_has_outline_ink(font, GlyphId::new(part.glyph_id), scratch))
}

pub fn face_covers_sequence(
    face: &LoadedFace,
    seq: &str,
    presentation: GlyphPresentation,
    scratch: &mut Vec<u8>,
) -> bool {
    if seq.is_empty() {
        return true;
    }
    let chars: Vec<char> = seq.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if i + 1 < chars.len() && is_variation_selector_char(chars[i + 1]) {
            let sel = chars[i + 1];
            if let Some(gid) = face.font.charmap().map_unicode_variant(ch, sel)
                && gid != GlyphId::NOTDEF
                && (is_empty_allowed_codepoint(ch)
                    || glyph_has_color_or_bitmap(&face.font, gid)
                    || glyph_has_outline_ink(&face.font, gid, scratch))
            {
                i += 2;
                continue;
            }
            if !face_covers_char(face, ch, presentation, scratch) {
                return false;
            }
            i += 2;
            continue;
        }
        if is_empty_allowed_codepoint(ch)
            && (ch != ' ' || face.font.charmap().map_unicode(ch).is_some())
        {
            i += 1;
            continue;
        }
        if !face_covers_char(face, ch, presentation, scratch) {
            return false;
        }
        i += 1;
    }
    true
}

pub fn face_draws_in_color(face: &LoadedFace, seq: &str, scratch: &mut Vec<u8>) -> bool {
    let mut buffer = Buffer::new();
    buffer.push_str(seq);
    buffer.guess_segment_properties();
    if harfrust::shape(&ShaperFont::new(&face.font), &mut buffer, ShapeOptions::new()).is_err() {
        return false;
    }
    let glyphs = buffer.glyph_infos().iter().map(|part| GlyphId::new(part.glyph_id));
    let mut in_color = glyphs
        .map(|glyph| (glyph, glyph_has_color_or_bitmap(&face.font, glyph)))
        .filter(|&(glyph, color)| {
            color || glyph == GlyphId::NOTDEF || glyph_has_outline_ink(&face.font, glyph, scratch)
        });
    matches!((in_color.next(), in_color.next()), (Some((_, true)), None))
}

fn is_variation_selector_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(cp, 0xFE00..=0xFE0F | 0xE0100..=0xE01EF)
}

fn norm_name(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let mapped = match ch {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            '\u{3000}' => ' ',
            other => other,
        };
        if mapped == ' ' || mapped == '-' || mapped == '_' {
            continue;
        }
        for lc in mapped.to_lowercase() {
            out.push(lc);
        }
    }
    out
}

fn is_symbols_or_runic_candidate(cand: &Candidate) -> bool {
    if let Some(cat) = cand.descriptor.catalog.as_deref()
        && (cat.contains("symbol") || cat.contains("runic"))
    {
        return true;
    }
    cand.descriptor.families.iter().any(|f| {
        let l = f.to_ascii_lowercase();
        l.contains("symbols") || l.contains("runic")
    })
}

fn fallback_priority(cand: &Candidate, query: &Query) -> u32 {
    let cat = cand.descriptor.catalog.as_deref().unwrap_or("");
    let fam_lower: String = cand
        .descriptor
        .families
        .first()
        .map(|f| f.to_ascii_lowercase())
        .unwrap_or_default();

    if query.presentation == GlyphPresentation::Icon && cand.is_icon_font {
        return 0;
    }
    if query.presentation == GlyphPresentation::Emoji && cand.is_color {
        if cat == "noto-color-emoji" || fam_lower.contains("noto color emoji") {
            return 0;
        }
        return 1;
    }

    match &query.script.0 {
        b"Arab" => {
            if cat == "noto-kufi-arabic" || fam_lower.contains("noto kufi arabic") {
                return 5;
            }
            if cand.scripts.contains(&Tag4(*b"Arab")) {
                return 10;
            }
        }
        b"Latn" | b"Cyrl" => {
            if cat == "arimo" || fam_lower == "arimo" {
                return 5;
            }
            if cat == "open-sans" || fam_lower == "open sans" {
                return 6;
            }
            if cand.scripts.contains(&query.script) {
                return 10;
            }
        }
        _ => {}
    }

    if cand.is_menu_font {
        return 20;
    }
    if cat.contains("noto-sans-symbols") || fam_lower.contains("noto sans symbols") {
        return 30;
    }
    if cat.contains("zen-old-mincho") || fam_lower.contains("zen old mincho") {
        return 31;
    }
    if cat.contains("mantou") || fam_lower.contains("mantou") {
        return 32;
    }
    if cat.contains("wenkai") || fam_lower.contains("wenkai") {
        return 33;
    }
    if cat.contains("marker-gothic") || fam_lower.contains("marker gothic") {
        return 34;
    }
    if cat.contains("runic") || fam_lower.contains("runic") {
        return 35;
    }
    if cand.scripts.contains(&query.script) {
        return 40;
    }
    if cand.languages.iter().any(|l| l.eq_ignore_ascii_case(&query.language)) {
        return 45;
    }
    50
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SemanticRankKey {
    tier: u8,
    primary_rank: u32,
    unsupported_axes: u32,
    slant_penalty: u32,
    slant_angle_bits: u64,
    width_diff_bits: u64,
    weight_diff_bits: u64,
}

impl Ord for SemanticRankKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.tier
            .cmp(&other.tier)
            .then(self.primary_rank.cmp(&other.primary_rank))
            .then(self.unsupported_axes.cmp(&other.unsupported_axes))
            .then(self.slant_penalty.cmp(&other.slant_penalty))
            .then(self.slant_angle_bits.cmp(&other.slant_angle_bits))
            .then(self.width_diff_bits.cmp(&other.width_diff_bits))
            .then(self.weight_diff_bits.cmp(&other.weight_diff_bits))
    }
}

impl PartialOrd for SemanticRankKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug)]
pub struct RankedCandidate {
    pub candidate_index: usize,
    pub key: FaceKey,
    pub reason: MatchReason,
    pub verified: bool,
    semantic: SemanticRankKey,
    catalog_order: u32,
    canonical_tie: Vec<u8>,
    digest: Option<[u8; 32]>,
    face: u64,
}

fn f64_order_bits(v: f64) -> u64 {
    let v = canon_f64(v).max(0.0);
    v.to_bits()
}

fn slant_distance(req: FontSlant, cand: FontSlant) -> (u32, u64) {
    match (req, cand) {
        (FontSlant::Upright, FontSlant::Upright) => (0, 0),
        (FontSlant::Italic, FontSlant::Italic) => (0, 0),
        (FontSlant::Oblique(a), FontSlant::Oblique(b)) => (0, f64_order_bits((a - b).abs())),
        (FontSlant::Italic, FontSlant::Oblique(a)) | (FontSlant::Oblique(a), FontSlant::Italic) => {
            (1, f64_order_bits((a - 0.21).abs()))
        }
        (FontSlant::Upright, FontSlant::Italic) | (FontSlant::Italic, FontSlant::Upright) => {
            (2, 0)
        }
        (FontSlant::Upright, FontSlant::Oblique(a))
        | (FontSlant::Oblique(a), FontSlant::Upright) => (2, f64_order_bits(a.abs())),
    }
}

fn axis_penalty(req_axes: &[(Tag4, f32)], cand: &Candidate) -> u32 {
    let mut missing = 0u32;
    for &(tag, val) in req_axes {
        match cand.axes.iter().find(|a| a.tag == tag) {
            None => missing += 2,
            Some(range) => {
                if val < range.min || val > range.max {
                    missing += 1;
                }
            }
        }
    }
    missing
}

fn canonical_descriptor_tie(d: &FontDescriptor) -> Vec<u8> {
    let mut out = Vec::new();
    for f in d.families.iter() {
        out.extend_from_slice(&(f.len() as u32).to_be_bytes());
        out.extend_from_slice(f.as_bytes());
    }
    out.push(0);
    for opt in [&d.subfamily, &d.postscript, &d.version, &d.catalog] {
        match opt {
            Some(s) => {
                out.push(1);
                out.extend_from_slice(&(s.len() as u32).to_be_bytes());
                out.extend_from_slice(s.as_bytes());
            }
            None => out.push(0),
        }
    }
    out.extend_from_slice(&canon_f64(d.weight.unwrap_or(400.0)).to_be_bytes());
    out.extend_from_slice(&canon_f64(d.width.unwrap_or(1.0)).to_be_bytes());
    out.extend_from_slice(&d.face.unwrap_or(0).to_be_bytes());
    out
}

fn match_tier(query: &Query, cand: &Candidate) -> Option<(u8, u32, MatchReason, bool)> {
    let req = &query.descriptor;
    let req_face = req.face.unwrap_or(0);
    let cand_face = cand.descriptor.face.unwrap_or(0);

    if req.digest.is_none()
        && req.catalog.is_none()
        && req.postscript.is_none()
        && req.families.is_empty()
        && query.allow_fallback
    {
        if query.presentation == GlyphPresentation::Emoji {
            if !cand.is_color {
                return None;
            }
            return Some((
                4,
                fallback_priority(cand, query),
                MatchReason::ScriptFallback,
                false,
            ));
        }
        if query.presentation == GlyphPresentation::Icon {
            if !cand.is_icon_font {
                return None;
            }
            return Some((4, 0, MatchReason::ScriptFallback, false));
        }
    }

    if let (Some(rd), Some(cd)) = (req.digest, cand.descriptor.digest)
        && rd == cd
        && req_face == cand_face
    {
        return Some((0, 0, MatchReason::Exact, true));
    }

    if let (Some(rc), Some(cc)) = (req.catalog.as_deref(), cand.descriptor.catalog.as_deref())
        && rc == cc
    {
        return Some((1, 0, MatchReason::Catalog, true));
    }

    if query.require_verified {
        return None;
    }

    if let (Some(rps), Some(cps)) = (
        req.postscript.as_deref(),
        cand.descriptor.postscript.as_deref(),
    ) {
        if rps == cps {
            return Some((2, 0, MatchReason::Name, false));
        }
        if norm_name(rps) == norm_name(cps) {
            return Some((2, 1, MatchReason::Name, false));
        }
    }

    for (fam_idx, req_fam) in req.families.iter().enumerate() {
        let req_norm = norm_name(req_fam);
        for cand_fam in cand.descriptor.families.iter() {
            if cand_fam.as_ref() == req_fam.as_ref() {
                return Some((3, (fam_idx as u32) * 2, MatchReason::Name, false));
            }
            if norm_name(cand_fam) == req_norm {
                return Some((3, (fam_idx as u32) * 2 + 1, MatchReason::Name, false));
            }
        }
    }

    if !query.allow_fallback {
        return None;
    }

    if cand.origin == FontOrigin::Substitute {
        return Some((4, fallback_priority(cand, query), MatchReason::Substitute, false));
    }

    if is_symbols_or_runic_candidate(cand) && sequence_is_alnum(&query.sequence) {
        return None;
    }

    Some((
        5,
        fallback_priority(cand, query),
        MatchReason::ScriptFallback,
        false,
    ))
}

pub fn digest_matches_library_candidate(
    source: &dyn FontSource,
    digest: [u8; 32],
) -> bool {
    let probe = Query {
        descriptor: FontDescriptor::default(),
        axes: Vec::new(),
        language: "und".to_string(),
        script: Tag4(*b"Zyyy"),
        sequence: String::new(),
        presentation: GlyphPresentation::Text,
        allow_fallback: true,
        require_verified: false,
    };
    source
        .candidates(&probe)
        .entries
        .iter()
        .any(|c| c.origin == FontOrigin::Library && c.descriptor.digest == Some(digest))
}

pub fn rank_candidates(query: &Query, candidates: &[Candidate]) -> Vec<RankedCandidate> {
    let req_weight = query.descriptor.weight.unwrap_or(400.0);
    let req_width = query.descriptor.width.unwrap_or(1.0);
    let req_slant = query.descriptor.slant.unwrap_or(FontSlant::Upright);

    let mut ranked = Vec::with_capacity(candidates.len());
    for (idx, cand) in candidates.iter().enumerate() {
        let Some((tier, primary_rank, reason, verified)) = match_tier(query, cand) else {
            continue;
        };
        let cand_weight = cand.descriptor.weight.unwrap_or(400.0);
        let cand_width = cand.descriptor.width.unwrap_or(1.0);
        let cand_slant = cand.descriptor.slant.unwrap_or(FontSlant::Upright);
        let (slant_penalty, slant_angle_bits) = slant_distance(req_slant, cand_slant);

        let weight_diff = if cand.axes.iter().any(|a| {
            a.tag == Tag4(*b"wght") && (a.min as f64) <= req_weight && req_weight <= (a.max as f64)
        }) {
            0.0
        } else {
            (cand_weight - req_weight).abs()
        };
        let width_diff = if cand.axes.iter().any(|a| {
            a.tag == Tag4(*b"wdth")
                && (a.min as f64) <= req_width * 100.0
                && req_width * 100.0 <= (a.max as f64)
        }) {
            0.0
        } else {
            (cand_width - req_width).abs()
        };

        let semantic = SemanticRankKey {
            tier,
            primary_rank,
            unsupported_axes: axis_penalty(&query.axes, cand),
            slant_penalty,
            slant_angle_bits,
            width_diff_bits: f64_order_bits(width_diff),
            weight_diff_bits: f64_order_bits(weight_diff),
        };
        ranked.push(RankedCandidate {
            candidate_index: idx,
            key: cand.key,
            reason,
            verified,
            semantic,
            catalog_order: cand.catalog_order,
            canonical_tie: canonical_descriptor_tie(&cand.descriptor),
            digest: cand.descriptor.digest,
            face: cand.descriptor.face.unwrap_or(0),
        });
    }

    ranked.sort_by(|a, b| {
        a.semantic
            .cmp(&b.semantic)
            .then(a.catalog_order.cmp(&b.catalog_order))
            .then(a.canonical_tie.cmp(&b.canonical_tie))
            .then(a.digest.cmp(&b.digest))
            .then(a.face.cmp(&b.face))
            .then(a.key.cmp(&b.key))
    });
    ranked
}

pub fn has_indistinguishable_unverified_tie(ranked: &[RankedCandidate]) -> bool {
    if ranked.len() < 2 {
        return false;
    }
    let a = &ranked[0];
    let b = &ranked[1];
    !a.verified && !b.verified && a.semantic == b.semantic && a.semantic.tier <= 3
}

pub fn descriptor_from_font(
    font: &Font,
    face_index: u32,
    digest: Option<[u8; 32]>,
    catalog: Option<Arc<str>>,
    fallback_family: Option<&str>,
) -> FontDescriptor {
    let names = font.names();
    let read_name = |id: NameId| -> Option<Arc<str>> {
        let s: String = names.get(id)?.english_or_first()?.name().chars().collect();
        (!s.is_empty()).then(|| Arc::from(s))
    };
    let family = read_name(NameId::TYPOGRAPHIC_FAMILY_NAME)
        .or_else(|| read_name(NameId::FAMILY_NAME))
        .or_else(|| fallback_family.filter(|s| !s.is_empty()).map(Arc::from))
        .unwrap_or_else(|| Arc::from("Unknown"));
    let subfamily = read_name(NameId::TYPOGRAPHIC_SUBFAMILY_NAME)
        .or_else(|| read_name(NameId::SUBFAMILY_NAME));
    let postscript = read_name(NameId::POSTSCRIPT_NAME);
    let version = read_name(NameId::VERSION_STRING);
    let attrs = font.default_attributes();
    let weight = canon_f64(f64::from(attrs.weight.value()).clamp(1.0, 1000.0));
    let width = canon_f64((f64::from(attrs.width.percentage()) / 100.0).max(0.01));
    let slant = match attrs.style {
        read_fonts::model::attribute::Style::Normal => FontSlant::Upright,
        read_fonts::model::attribute::Style::Italic => FontSlant::Italic,
        read_fonts::model::attribute::Style::Oblique(deg) => {
            let rad = -f64::from(deg.unwrap_or(0.0)).to_radians();
            FontSlant::Oblique(canon_f64(rad.clamp(-1.5, 1.5)))
        }
    };
    FontDescriptor {
        families: vec![family].into(),
        subfamily,
        postscript,
        version,
        weight: Some(weight),
        width: Some(width),
        slant: Some(slant),
        face: Some(u64::from(face_index)),
        digest,
        catalog,
    }
}

pub fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

pub fn load_font_data(
    key: FaceKey,
    data: FontDataSource,
    cand: &Candidate,
) -> Result<Arc<LoadedFace>, &'static str> {
    match data {
        FontDataSource::WholeFile {
            bytes,
            face_index,
            digest,
            digest_checked,
        } => {
            let computed = digest.filter(|_| digest_checked).unwrap_or_else(|| sha256_bytes(&bytes));
            if let Some(claimed) = digest
                && claimed != computed
            {
                return Err("Font file digest mismatch");
            }
            if let Some(cand_digest) = cand.descriptor.digest
                && cand_digest != computed
            {
                return Err("Candidate digest mismatch");
            }
            if let Some(cand_face) = cand.descriptor.face
                && cand_face != u64::from(face_index)
            {
                return Err("Candidate face index mismatch");
            }
            let blob = Blob::Shared(Arc::new(bytes));
            let font = Font::new(Source::Blob(blob), face_index)
                .ok_or("Failed to parse font face")?;
            let fallback_fam = cand.descriptor.families.first().map(|s| s.as_ref());
            let mut desc = descriptor_from_font(
                &font,
                face_index,
                Some(computed),
                cand.descriptor.catalog.clone(),
                fallback_fam,
            );
            if desc.families.is_empty() && !cand.descriptor.families.is_empty() {
                desc.families = cand.descriptor.families.clone();
            }
            let has_color_or_bitmap = !font.color_glyphs().is_empty()
                || font.bitmap_strikes().iter().next().is_some();
            Ok(Arc::new(LoadedFace {
                key,
                font,
                face_index,
                digest: Some(computed),
                is_table_only: false,
                descriptor: desc,
                origin: cand.origin,
                is_color: cand.is_color,
                has_color_or_bitmap,
                is_icon_font: cand.is_icon_font,
                is_menu_font: cand.is_menu_font,
                family_class: cand.family_class,
                catalog_order: cand.catalog_order,
            }))
        }
        FontDataSource::TableCallback { tables, face_index } => {
            let font = Font::new(Source::TableFunction(tables), face_index)
                .ok_or("Failed to parse table-callback font")?;
            let fallback_fam = cand.descriptor.families.first().map(|s| s.as_ref());
            let mut desc = descriptor_from_font(
                &font,
                face_index,
                None,
                cand.descriptor.catalog.clone(),
                fallback_fam,
            );
            desc.digest = None;
            let has_color_or_bitmap = !font.color_glyphs().is_empty()
                || font.bitmap_strikes().iter().next().is_some();
            Ok(Arc::new(LoadedFace {
                key,
                font,
                face_index,
                digest: None,
                is_table_only: true,
                descriptor: desc,
                origin: cand.origin,
                is_color: cand.is_color,
                has_color_or_bitmap,
                is_icon_font: cand.is_icon_font,
                is_menu_font: cand.is_menu_font,
                family_class: cand.family_class,
                catalog_order: cand.catalog_order,
            }))
        }
    }
}

#[derive(Debug)]
pub enum FaceLookup {
    Ready(Arc<LoadedFace>, MatchReason),
    Pending(AssetTicket),
    NeedChoice(ChoiceReason),
    Missing,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct LookupCacheKey {
    descriptor: Vec<u8>,
    axes_bits: Vec<(Tag4, u32)>,
    language: String,
    script: Tag4,
    presentation: GlyphPresentation,
    allow_fallback: bool,
    require_verified: bool,
    consent: SubstitutionConsent,
    alnum: bool,
    empty_seq: bool,
}

fn descriptor_cache_bytes(d: &FontDescriptor) -> Vec<u8> {
    let mut out = canonical_descriptor_tie(d);
    match d.slant {
        None => out.push(0),
        Some(FontSlant::Upright) => out.push(1),
        Some(FontSlant::Italic) => out.push(2),
        Some(FontSlant::Oblique(a)) => {
            out.push(3);
            out.extend_from_slice(&canon_f64(a).to_bits().to_le_bytes());
        }
    }
    match d.digest {
        None => out.push(0),
        Some(h) => {
            out.push(1);
            out.extend_from_slice(&h);
        }
    }
    out
}

fn lookup_cache_key(query: &Query, consent: SubstitutionConsent) -> LookupCacheKey {
    let mut axes_bits: Vec<(Tag4, u32)> = query
        .axes
        .iter()
        .map(|&(t, v)| (t, canon_f32(v).to_bits()))
        .collect();
    axes_bits.sort_by_key(|(t, _)| t.0);
    LookupCacheKey {
        descriptor: descriptor_cache_bytes(&query.descriptor),
        axes_bits,
        language: query.language.clone(),
        script: query.script,
        presentation: query.presentation,
        allow_fallback: query.allow_fallback,
        require_verified: query.require_verified,
        consent,
        alnum: sequence_is_alnum(&query.sequence),
        empty_seq: query.sequence.is_empty(),
    }
}

#[derive(Default)]
pub struct FontSession {
    loaded: HashMap<FaceKey, Arc<LoadedFace>>,
    unavailable: BTreeSet<FaceKey>,
    ranked_order_cache: HashMap<LookupCacheKey, Vec<(FaceKey, MatchReason, bool)>>,
    scratch: Vec<u8>,
}

impl FontSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn resolve_face(
        &mut self,
        query: &Query,
        source: &dyn FontSource,
        consent: SubstitutionConsent,
        range: TextRange,
    ) -> FaceLookup {
        let need_sequence_check = !query.sequence.is_empty();
        let cache_key = lookup_cache_key(query, consent);

        if let Some(order) = self.ranked_order_cache.get(&cache_key) {
            for &(k, reason, verified) in order {
                if self.unavailable.contains(&k) {
                    continue;
                }
                if let Some(face) = self.loaded.get(&k) {
                    if let Some(req_d9) = query.descriptor.digest
                        && verified
                        && face.digest != Some(req_d9)
                    {
                        self.unavailable.insert(k);
                        continue;
                    }
                    if !need_sequence_check
                        || face_covers_sequence(
                            face,
                            &query.sequence,
                            query.presentation,
                            &mut self.scratch,
                        )
                    {
                        return FaceLookup::Ready(Arc::clone(face), reason);
                    }
                    continue;
                }
                if !need_sequence_check {
                    break;
                }
                if source.covers(k, &query.sequence) == Some(false) {
                    continue;
                }
                break;
            }
        }

        let cands = source.candidates(query);
        if let Some(ticket) = cands.pending_index {
            return FaceLookup::Pending(ticket);
        }
        let ranked = rank_candidates(query, &cands.entries);
        if ranked.is_empty() {
            return FaceLookup::Missing;
        }
        if has_indistinguishable_unverified_tie(&ranked)
            && consent == SubstitutionConsent::RequireVerified
        {
            return FaceLookup::NeedChoice(ChoiceReason::AmbiguousFace {
                descriptor: FontDescriptorLite::from(&query.descriptor),
                range,
            });
        }

        for rc in &ranked {
            if self.unavailable.contains(&rc.key) {
                continue;
            }
            if !rc.verified
                && consent == SubstitutionConsent::RequireVerified
                && (query.descriptor.digest.is_some()
                    || query.descriptor.catalog.is_some()
                    || rc.reason == MatchReason::ScriptFallback)
            {
                return FaceLookup::NeedChoice(ChoiceReason::UnverifiedFace {
                    descriptor: FontDescriptorLite::from(&query.descriptor),
                    range,
                });
            }
            let cand = &cands.entries[rc.candidate_index];
            if let std::collections::hash_map::Entry::Vacant(e) = self.loaded.entry(rc.key) {
                match source.load(rc.key) {
                    Load::Ready(data) => match load_font_data(rc.key, data, cand) {
                        Ok(face) => {
                            e.insert(face);
                        }
                        Err(_) => {
                            self.unavailable.insert(rc.key);
                            continue;
                        }
                    },
                    Load::Pending(ticket) => {
                        return FaceLookup::Pending(ticket);
                    }
                    Load::Unavailable => {
                        self.unavailable.insert(rc.key);
                        continue;
                    }
                }
            }
            let loaded = Arc::clone(&self.loaded[&rc.key]);
            if let Some(req_d9) = query.descriptor.digest
                && rc.verified
                && loaded.digest != Some(req_d9)
            {
                self.unavailable.insert(rc.key);
                continue;
            }
            if need_sequence_check
                && !face_covers_sequence(&loaded, &query.sequence, query.presentation, &mut self.scratch)
            {
                continue;
            }
            if !need_sequence_check {
                self.ranked_order_cache
                    .entry(cache_key)
                    .or_insert_with(|| vec![(rc.key, rc.reason, rc.verified)]);
            } else if consent == SubstitutionConsent::AllowFallback
                && !self.ranked_order_cache.contains_key(&cache_key)
            {
                let probe = Query {
                    sequence: String::new(),
                    ..query.clone()
                };
                let all_cands = source.candidates(&probe);
                if all_cands.pending_index.is_none() {
                    let rank_query = Query {
                        sequence: if cache_key.alnum {
                            "a".to_string()
                        } else {
                            String::new()
                        },
                        ..probe
                    };
                    let order = rank_candidates(&rank_query, &all_cands.entries)
                        .into_iter()
                        .map(|r| (r.key, r.reason, r.verified))
                        .collect();
                    self.ranked_order_cache.insert(cache_key, order);
                }
            }
            return FaceLookup::Ready(loaded, rc.reason);
        }

        FaceLookup::Missing
    }

    pub fn resolve_glyph_replacement(
        &mut self,
        story: &Story,
        mark: u64,
        face_idx: u64,
        gid: u32,
        source: &dyn FontSource,
    ) -> FaceLookup {
        let Some(desc) = usize::try_from(face_idx)
            .ok()
            .and_then(|i| story.fonts.get(i))
        else {
            return FaceLookup::NeedChoice(ChoiceReason::MissingGlyphReplacement { mark, gid });
        };
        if desc.digest.is_none() {
            return FaceLookup::NeedChoice(ChoiceReason::MissingGlyphReplacement { mark, gid });
        }
        let query = Query {
            descriptor: desc.clone(),
            axes: Vec::new(),
            language: "und".to_string(),
            script: Tag4(*b"Zyyy"),
            sequence: String::new(),
            presentation: GlyphPresentation::Text,
            allow_fallback: false,
            require_verified: true,
        };
        match self.resolve_face(
            &query,
            source,
            SubstitutionConsent::RequireVerified,
            TextRange::new(0, 0),
        ) {
            FaceLookup::Ready(face, MatchReason::Exact) => {
                if !face.is_table_only && gid < face.font.num_glyphs() {
                    FaceLookup::Ready(face, MatchReason::Exact)
                } else {
                    FaceLookup::NeedChoice(ChoiceReason::MissingGlyphReplacement { mark, gid })
                }
            }
            FaceLookup::Pending(ticket) => FaceLookup::Pending(ticket),
            _ => FaceLookup::NeedChoice(ChoiceReason::MissingGlyphReplacement { mark, gid }),
        }
    }

    pub fn preflight_story(
        &mut self,
        story: &Story,
        source: &dyn FontSource,
        consent: SubstitutionConsent,
    ) -> Result<PreflightOutcome, ComposeError> {
        let mut pending: BTreeSet<AssetTicket> = BTreeSet::new();
        let mut choices: Vec<ChoiceReason> = Vec::new();

        for (style_idx, c) in story.chars.iter().enumerate() {
            let eff = resolve_effective_style(c, 1.0, None);
            let Some(desc) = story.fonts.get(eff.face_index) else {
                return Err(ComposeError::InvalidStory("Style references missing font"));
            };
            let query = Query {
                descriptor: desc.clone(),
                axes: eff.axes.clone(),
                language: eff.shaping_language.clone(),
                script: crate::analyze::script_to_tag4(crate::analyze::script_for_language(&eff.language)),
                sequence: String::new(),
                presentation: GlyphPresentation::Text,
                allow_fallback: consent == SubstitutionConsent::AllowFallback,
                require_verified: consent == SubstitutionConsent::RequireVerified
                    && (desc.digest.is_some() || desc.catalog.is_some()),
            };
            match self.resolve_face(&query, source, consent, TextRange::new(style_idx as u64, 0)) {
                FaceLookup::Ready(_, _) => {}
                FaceLookup::Pending(t) => {
                    pending.insert(t);
                }
                FaceLookup::NeedChoice(r) => choices.push(r),
                FaceLookup::Missing => {
                    if consent == SubstitutionConsent::RequireVerified {
                        choices.push(ChoiceReason::MissingFont {
                            descriptor: FontDescriptorLite::from(desc),
                            range: TextRange::new(style_idx as u64, 0),
                        });
                    }
                }
            }
        }

        for sp in story.spans.iter() {
            if let layer_core::authored::text::SpanBody::Treatment(t) = &sp.body
                && let Some(layer_core::authored::text::TreatmentReplacement::Glyph { face, gid }) =
                    &t.replacement
            {
                match self.resolve_glyph_replacement(story, sp.mark, *face, *gid, source) {
                    FaceLookup::Ready(_, _) => {}
                    FaceLookup::Pending(t) => {
                        pending.insert(t);
                    }
                    FaceLookup::NeedChoice(reason) => choices.push(reason),
                    FaceLookup::Missing => choices.push(ChoiceReason::MissingGlyphReplacement {
                        mark: sp.mark,
                        gid: *gid,
                    }),
                }
            }
        }

        if !pending.is_empty() {
            return Ok(PreflightOutcome::Pending(pending.into_iter().collect()));
        }
        if !choices.is_empty() {
            return Ok(PreflightOutcome::NeedChoice(choices));
        }
        Ok(PreflightOutcome::Ready)
    }

    pub fn cached_face(&self, key: FaceKey) -> Option<&Arc<LoadedFace>> {
        self.loaded.get(&key)
    }

    pub fn clear_lookup_cache(&mut self) {
        self.unavailable.clear();
        self.ranked_order_cache.clear();
    }

    pub fn clear(&mut self) {
        self.loaded.clear();
        self.clear_lookup_cache();
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PreflightOutcome {
    Ready,
    Pending(Vec<AssetTicket>),
    NeedChoice(Vec<ChoiceReason>),
}

pub fn describe_font(
    bytes: impl AsRef<[u8]> + Send + Sync + 'static,
    face_index: u32,
    digest: Option<[u8; 32]>,
    catalog: Option<&str>,
    origin: FontOrigin,
) -> Option<Candidate> {
    let blob = Blob::Shared(Arc::new(bytes));
    let font = Font::new(Source::Blob(blob), face_index)?;
    let descriptor = descriptor_from_font(
        &font,
        face_index,
        digest,
        catalog.map(Arc::from),
        None,
    );
    let axes: Vec<crate::api::AxisRange> = font
        .axes()
        .iter()
        .map(|a| crate::api::AxisRange {
            tag: Tag4(a.tag().to_be_bytes()),
            min: a.min_value(),
            default: a.default_value(),
            max: a.max_value(),
        })
        .collect();
    let is_color = !font.color_glyphs().is_empty()
        || font
            .bitmap_strikes()
            .iter()
            .next()
            .is_some();
    let mut scripts = Vec::new();
    let cm = font.charmap();
    for &(sample, tag) in &[
        ('A', *b"Latn"),
        ('Ж', *b"Cyrl"),
        ('Ω', *b"Grek"),
        ('א', *b"Hebr"),
        ('ب', *b"Arab"),
        ('ก', *b"Thai"),
        ('あ', *b"Hira"),
        ('ア', *b"Kana"),
        ('中', *b"Hani"),
        ('한', *b"Hang"),
        ('क', *b"Deva"),
    ] {
        if cm.map_unicode(sample).is_some_and(|g| g != GlyphId::NOTDEF) {
            scripts.push(Tag4(tag));
        }
    }
    let is_icon_font = catalog
        .is_some_and(|c| c.contains("nerd-font") || c.contains("symbols-nerd"))
        || descriptor
            .families
            .iter()
            .any(|f| f.to_ascii_lowercase().contains("symbols nerd font"));
    Some(Candidate {
        key: FaceKey(0),
        descriptor,
        axes,
        scripts,
        languages: Vec::new(),
        origin,
        catalog_order: 0,
        family_class: if is_color {
            FamilyClass::Emoji
        } else if is_icon_font {
            FamilyClass::Symbol
        } else {
            FamilyClass::Sans
        },
        is_color,
        is_icon_font,
        is_menu_font: false,
        fetchable: false,
    })
}

#[derive(Clone, Default)]
pub struct MemoryFontSource {
    inventory_version: u64,
    next_key: u64,
    candidates: Vec<Candidate>,
    data: HashMap<FaceKey, FontDataSource>,
}

impl MemoryFontSource {
    pub fn new() -> Self {
        Self {
            inventory_version: 1,
            next_key: 1,
            candidates: Vec::new(),
            data: HashMap::new(),
        }
    }

    pub fn add_font_bytes(
        &mut self,
        bytes: Arc<[u8]>,
        face_index: u32,
        catalog: Option<&str>,
        origin: FontOrigin,
        is_menu_font: bool,
    ) -> Option<FaceKey> {
        let digest = sha256_bytes(&bytes);
        let described = describe_font(Arc::clone(&bytes), face_index, Some(digest), catalog, origin)?;
        let key = FaceKey(self.next_key);
        self.next_key += 1;
        self.candidates.push(Candidate {
            key,
            catalog_order: key.0 as u32,
            is_menu_font,
            ..described
        });
        self.data.insert(
            key,
            FontDataSource::WholeFile {
                bytes,
                face_index,
                digest: Some(digest),
                digest_checked: true,
            },
        );
        self.inventory_version += 1;
        Some(key)
    }

    pub fn add_candidate(&mut self, candidate: Candidate, data: FontDataSource) -> FaceKey {
        let key = candidate.key;
        self.candidates.push(candidate);
        self.data.insert(key, data);
        self.inventory_version += 1;
        key
    }

    pub fn candidates_slice(&self) -> &[Candidate] {
        &self.candidates
    }
}

impl FontSource for MemoryFontSource {
    fn candidates(&self, _query: &Query) -> crate::api::Candidates {
        crate::api::Candidates {
            inventory_version: self.inventory_version,
            pending_index: None,
            entries: self.candidates.clone(),
        }
    }

    fn load(&self, key: FaceKey) -> Load {
        self.data
            .get(&key)
            .cloned()
            .map_or(Load::Unavailable, Load::Ready)
    }
}

pub fn has_visible_letters(slice: &str) -> bool {
    slice.chars().any(|ch| {
        !ch.is_whitespace() && !ch.is_control()
            && !matches!(ch, '\u{00AD}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FE00}'..='\u{FE0F}')
    })
}

pub fn best_match_candidate(asked: &FontDescriptor, fonts: &dyn FontSource) -> Result<Candidate, bool> {
    let query = Query {
        descriptor: asked.clone(), axes: Vec::new(), language: "und".into(), script: Tag4(*b"Zyyy"),
        sequence: String::new(), presentation: GlyphPresentation::Text, allow_fallback: false, require_verified: false,
    };
    let mut found = fonts.candidates(&query);
    let best = rank_candidates(&query, &found.entries).first().map(|best| best.candidate_index);
    best.map(|index| found.entries.swap_remove(index)).ok_or(found.pending_index.is_some())
}

#[derive(Clone, Debug)]
pub struct DrawnStyle<'a> {
    pub style_index: usize,
    pub faces: Vec<&'a ActualFace>,
    pub has_unrendered: bool,
}

#[derive(Clone, Debug)]
pub enum ReplacedFont<'a> {
    StandIn { wanted: &'a str, drawn: &'a FontDescriptor, here: bool },
    Unrendered,
}

pub fn drawn_fonts<'a>(
    story: &Story,
    result: &'a layer_core::authored::text::TextResult,
    (a, b): (usize, usize),
) -> Vec<DrawnStyle<'a>> {
    if story.text.is_empty() || a >= b { return Vec::new(); }
    let (mut active_runs, mut style_slot, mut entries, mut pos) = (Vec::new(), vec![None; story.chars.len()], Vec::new(), 0usize);
    for &(len, ci) in story.runs.iter() {
        let (next, idx) = (pos + len as usize, ci as usize);
        if next > a && pos < b && idx < story.chars.len() {
            let slot = *style_slot[idx].get_or_insert_with(|| { entries.push((idx, Vec::new(), false)); entries.len() - 1 });
            active_runs.push((pos.max(a), next.min(b), slot));
        }
        pos = next;
    }
    if active_runs.is_empty() { return Vec::new(); }

    let (text, mut run_cursor) = (story.text.as_ref(), 0usize);
    for cl in result.clusters.iter().filter(|cl| cl.source.aux.is_none()) {
        let (s, e) = (cl.source.base.start as usize, cl.source.base.end().unwrap_or(cl.source.base.start) as usize);
        if e <= a || s >= b || !text.get(s..e).is_some_and(has_visible_letters) { continue; }
        if run_cursor < active_runs.len() && active_runs[run_cursor].0 <= s {
            while run_cursor < active_runs.len() && active_runs[run_cursor].1 <= s { run_cursor += 1; }
        } else {
            run_cursor = active_runs.partition_point(|r| r.1 <= s);
        }
        for &(_, _, slot) in active_runs[run_cursor..].iter().take_while(|r| r.0 < e) {
            match cl.primary_face {
                Some(fi) if (fi as usize) < result.faces.len() => {
                    if !entries[slot].1.contains(&fi) { entries[slot].1.push(fi); }
                }
                _ => entries[slot].2 = true,
            }
        }
    }

    entries.into_iter().filter(|(_, ids, unrendered)| *unrendered || !ids.is_empty()).map(|(style_index, ids, has_unrendered)| {
        let mut faces: Vec<&'a ActualFace> = Vec::with_capacity(ids.len());
        for fi in ids {
            let face = &result.faces[fi as usize];
            if !faces.iter().any(|existing| existing.descriptor.matches(&face.descriptor)) { faces.push(face); }
        }
        DrawnStyle { style_index, faces, has_unrendered }
    }).collect()
}

pub fn replaced_font_uses<'a>(
    story: &'a Story,
    result: Option<&'a layer_core::authored::text::TextResult>,
    range: (usize, usize),
    fonts: &dyn FontSource,
    is_renamed: impl Fn(&FontDescriptor, &CharStyle, &FontDescriptor) -> bool,
    is_generic: impl Fn(&str) -> bool,
) -> Vec<ReplacedFont<'a>> {
    let entries: Vec<DrawnStyle<'a>> = match result {
        Some(res) => drawn_fonts(story, res, range),
        None => {
            let ((a, b), mut seen, mut out, mut pos) = (range, vec![false; story.chars.len()], Vec::new(), 0usize);
            for &(len, ci) in story.runs.iter() {
                let (next, idx) = (pos + len as usize, ci as usize);
                if next > a && pos < b && idx < story.chars.len() && !seen[idx]
                    && story.text.get(pos.max(a)..next.min(b)).is_some_and(has_visible_letters)
                {
                    seen[idx] = true;
                    out.push(DrawnStyle { style_index: idx, faces: Vec::new(), has_unrendered: false });
                }
                pos = next;
            }
            out
        }
    };

    let (mut out, mut availability) = (Vec::new(), vec![None::<Result<bool, bool>>; story.fonts.len()]);
    let mut check_font = |face_idx: usize, asked: &FontDescriptor| -> Result<bool, bool> {
        *availability[face_idx].get_or_insert_with(|| match best_match_candidate(asked, fonts) {
            Ok(best) => Ok(matches!(fonts.load(best.key), Load::Unavailable)),
            Err(pending) => Err(pending),
        })
    };

    for entry in entries {
        if entry.has_unrendered { out.push(ReplacedFont::Unrendered); }
        let (Some(style), Some(asked)) = (story.chars.get(entry.style_index), story.chars.get(entry.style_index).and_then(|s| story.fonts.get(s.face as usize))) else { continue };
        let Some(wanted) = asked.families.iter().map(Arc::as_ref).find(|f| !f.is_empty() && !is_generic(f))
            .or_else(|| asked.postscript.as_deref().filter(|p| !p.is_empty() && !is_generic(p)))
        else { continue };
        let stand_in_desc = style.stand_in.as_deref().filter(|si| si.face != style.face).and_then(|si| story.fonts.get(si.face as usize));
        let is_missing_stand_in = stand_in_desc.is_some_and(|si| !is_renamed(asked, style, si));
        let matches_asked = |face: &FontDescriptor| face.matches(asked) || is_renamed(asked, style, face);

        if result.is_none() {
            if is_missing_stand_in && let Some(si) = stand_in_desc {
                out.push(ReplacedFont::StandIn { wanted, drawn: si, here: check_font(style.face as usize, asked).is_ok() });
            }
            continue;
        }
        if entry.faces.is_empty() || entry.faces.iter().all(|f| matches_asked(&f.descriptor)) { continue; }
        let (report, here) = if is_missing_stand_in {
            (true, check_font(style.face as usize, asked).is_ok())
        } else if entry.faces.iter().any(|f| matches_asked(&f.descriptor)) {
            (false, false)
        } else {
            (check_font(style.face as usize, asked).unwrap_or_else(|pending| !pending), false)
        };
        if !report { continue; }
        let chosen = stand_in_desc
            .filter(|si| entry.faces.iter().any(|f| f.descriptor.matches(si)))
            .or_else(|| entry.faces.iter().find(|f| !matches_asked(&f.descriptor)).map(|f| &f.descriptor));
        if let Some(drawn) = chosen { out.push(ReplacedFont::StandIn { wanted, drawn, here }); }
    }
    out
}

#[cfg(test)]
mod drawn_font_tests {
    use super::*;
    use layer_core::authored::text::{
        CaretAffinity, CaretStop, ParagraphStyle, ResultCluster, ResultFragment, ResultMode,
        ResultRef, ResultStamp, StandIn, TextPlayback, TextResult, WritingMode,
    };

    #[test]
    fn drawn_fonts_finds_reversed_first_run_and_replaced_last_style_among_200_styles() {
        let (style_count, letters_per_style) = (200usize, 25usize);
        let total_letters = style_count * letters_per_style;
        let text: String = "a".repeat(total_letters);
        let arimo = FontDescriptor { families: ["Arimo".into()].into(), catalog: Some("arimo".into()), ..FontDescriptor::default() };
        let emoji = FontDescriptor { families: ["Noto Color Emoji".into()].into(), catalog: Some("noto-color-emoji".into()), ..FontDescriptor::default() };
        let missing = FontDescriptor { families: ["Acme Missing".into()].into(), ..FontDescriptor::default() };
        let fonts = vec![arimo.clone(), emoji.clone(), missing];
        let mut chars = Vec::with_capacity(style_count);
        let mut runs = Vec::with_capacity(style_count);
        for i in 0..style_count {
            let mut cs = CharStyle::new(if i == style_count - 1 { 2 } else { 0 });
            cs.size = Some(12.0 + i as f64 * 0.1);
            if i == style_count - 1 {
                cs.stand_in = Some(Box::new(StandIn {
                    face: 0, size_ratio: 1.0, width_ratio: 1.0, axes: [].into(), features: [].into(),
                    synthesis: 0, language: None, case: None,
                }));
            }
            chars.push(cs);
            runs.push((letters_per_style as u64, i as u64));
        }
        let story = Story {
            text: text.into(), fonts: fonts.into(), chars: chars.into(), paragraphs: [ParagraphStyle::default()].into(),
            runs: runs.into(), para_rows: [(0, 0)].into(), next_mark: None, spans: [].into(), writing: Some(WritingMode::HorizontalTb),
        };
        let mut clusters: Vec<_> = (0..total_letters).map(|i| ResultCluster {
            fragment: 0,
            source: ResultRef { base: TextRange::new(i as u64, 1), aux: None },
            primary_face: Some(u64::from(i >= (style_count - 1) * letters_per_style)),
            bidi_level: 0,
            origin: [i as f64 * 10.0, 0.0],
            advance: [10.0, 0.0],
            stops: [CaretStop { offset: i as u64, caret: [i as f64 * 10.0, 0.0], affinity: CaretAffinity::Downstream }].into(),
        }).collect();
        clusters[0..letters_per_style].reverse();
        let result = TextResult {
            consumed: TextRange::new(0, total_letters as u64),
            faces: [
                ActualFace { descriptor: arimo, axes: [].into(), synthesis: 0, reason: MatchReason::Catalog },
                ActualFace { descriptor: emoji.clone(), axes: [].into(), synthesis: 0, reason: MatchReason::ScriptFallback },
            ].into(),
            fragments: [ResultFragment {
                source: ResultRef { base: TextRange::new(0, total_letters as u64), aux: None },
                origin: [0.0, 0.0], tangent: [1.0, 0.0], ascent: 10.0, descent: 2.0, row: 0, region: 0,
            }].into(),
            clusters: clusters.into(),
            playback: TextPlayback {
                stamp: ResultStamp { mode: ResultMode::Native, composer: "test".into(), shaper: "test".into(), unicode: "test".into(), data_hash: None },
                outlines: [].into(), instances: [].into(), ink: [].into(), silhouette: [].into(),
            },
            fit: 1.0, hints: [].into(), unknown_ignorable: [].into(),
        };

        let source = MemoryFontSource::new();
        let used = replaced_font_uses(&story, Some(&result), (0, total_letters), &source, |_, _, _| false, |_| false);
        assert_eq!(used.len(), 1);
        assert!(matches!(used[0], ReplacedFont::StandIn { wanted: "Acme Missing", drawn, here: false } if drawn.matches(&emoji)));
        let drawn = drawn_fonts(&story, &result, (0, total_letters));
        assert_eq!(drawn.len(), style_count);
        assert!(drawn[0].faces.len() == 1 && !drawn[0].has_unrendered, "reversed RTL first run stays found");
    }
}
