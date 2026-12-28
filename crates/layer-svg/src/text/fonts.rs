use crate::limits::{SvgImportLimits, decode_data_uri, is_external_reference};
use crate::style::{ComputedStyle, FontFaceRule, LengthAxis, UnitContext, extract_url_token, unquote_css};
use font_library::{Drawn, Found, Stated, library};
use layer_core::authored::text::{
    BreakRules, Emphasis, EmphasisKind, EmphasisSide, FontDescriptor, FontSlant,
    GlyphOrientation, Hyphens, Kerning, Length, OpticalSize, ParagraphStyle, StandIn, Tag4,
    TextAlign, TextCase, TextDirection, TextPosition, UnderlineSide, WritingMode, canon_f32,
    has_hard_break, is_valid_language_tag,
};
use layer_text::{FontDataSource, FontOrigin, FontSource, MemoryFontSource, describe_font};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, atomic::AtomicBool};

pub const DECO_UNDERLINE: u8 = 1;
pub const DECO_OVERLINE: u8 = 2;
pub const DECO_STRIKE: u8 = 4;

pub const SYNTH_BOLD: u8 = 1;
pub const SYNTH_ITALIC: u8 = 2;

#[derive(Default)]
pub struct EmbeddedFonts {
    pub source: MemoryFontSource,
    pub family_names: HashSet<String>,
}

impl EmbeddedFonts {
    pub fn from_rules(
        rules: &[FontFaceRule],
        limits: &SvgImportLimits,
        cancelled: &AtomicBool,
    ) -> Self {
        let mut out = Self::default();
        let mut loaded_bytes = 0usize;
        let max_total = limits.max_data_uri_bytes.min(64 << 20);
        for rule in rules {
            let Some(url) = extract_url_token(&rule.src) else {
                continue;
            };
            if is_external_reference(url) {
                continue;
            }
            let Ok((mime, raw_bytes)) = decode_data_uri(url, limits, cancelled) else {
                continue;
            };
            let font_bytes = if raw_bytes.starts_with(b"wOF2") || mime.eq_ignore_ascii_case("font/woff2") {
                match wuff::decompress_woff2(&raw_bytes) {
                    Ok(unpacked) => unpacked,
                    Err(_) => continue,
                }
            } else if raw_bytes.starts_with(b"\0\x01\0\0")
                || raw_bytes.starts_with(b"OTTO")
                || raw_bytes.starts_with(b"true")
                || raw_bytes.starts_with(b"ttcf")
            {
                raw_bytes
            } else {
                continue;
            };
            if loaded_bytes.saturating_add(font_bytes.len()) > max_total {
                continue;
            }
            loaded_bytes = loaded_bytes.saturating_add(font_bytes.len());
            let bytes: Arc<[u8]> = Arc::from(font_bytes);
            let digest: [u8; 32] = Sha256::digest(&bytes).into();
            let Some(mut cand) = describe_font(
                Arc::clone(&bytes),
                0,
                Some(digest),
                None,
                FontOrigin::Device,
            ) else {
                continue;
            };
            let rule_family = unquote_css(&rule.family).trim();
            if !rule_family.is_empty() {
                let mut fams = vec![Arc::from(rule_family)];
                for existing in cand.descriptor.families.iter() {
                    if !existing.eq_ignore_ascii_case(rule_family) {
                        fams.push(Arc::clone(existing));
                    }
                }
                cand.descriptor.families = fams.into();
                out.family_names.insert(rule_family.to_ascii_lowercase());
            }
            if let Some(ref w_raw) = rule.weight
                && let Some(w) = parse_font_weight(w_raw, 400.0)
            {
                cand.descriptor.weight = Some(w);
            }
            if let Some(ref s_raw) = rule.style
                && let Some(sl) = parse_font_slant(s_raw)
            {
                cand.descriptor.slant = Some(sl);
            }
            if let Some(ref wd_raw) = rule.stretch
                && let Some(wd) = parse_font_width(wd_raw)
            {
                cand.descriptor.width = Some(wd);
            }
            let key = layer_text::FaceKey((out.source.candidates_slice().len() as u64) + 1);
            cand.key = key;
            cand.catalog_order = key.0 as u32;
            out.source.add_candidate(
                cand,
                FontDataSource::WholeFile {
                    bytes,
                    face_index: 0,
                    digest: Some(digest),
                    digest_checked: true,
                },
            );
        }
        out
    }

    pub fn has_family(&self, family: &str) -> bool {
        self.family_names.contains(&family.trim().to_ascii_lowercase())
    }

    pub fn is_empty(&self) -> bool {
        self.source.candidates_slice().is_empty()
    }
}

pub struct CombinedFontSource<'a> {
    pub primary: &'a MemoryFontSource,
    pub fallback: Option<&'a dyn FontSource>,
}

impl FontSource for CombinedFontSource<'_> {
    fn candidates(&self, query: &layer_text::Query) -> layer_text::Candidates {
        let mut out = self.primary.candidates(query);
        let offset = (self.primary.candidates_slice().len() as u64).saturating_add(1);
        if let Some(fb) = self.fallback {
            let mut extra = fb.candidates(query);
            out.inventory_version = out.inventory_version.wrapping_add(extra.inventory_version);
            if out.pending_index.is_none() {
                out.pending_index = extra.pending_index;
            }
            for c in &mut extra.entries {
                c.key = layer_text::FaceKey(c.key.0.saturating_add(offset));
                c.catalog_order = c.catalog_order.saturating_add(offset as u32);
            }
            out.entries.extend(extra.entries);
        }
        out
    }

    fn load(&self, key: layer_text::FaceKey) -> layer_text::Load {
        let offset = (self.primary.candidates_slice().len() as u64).saturating_add(1);
        if key.0 < offset {
            self.primary.load(key)
        } else if let Some(fb) = self.fallback {
            fb.load(layer_text::FaceKey(key.0 - offset))
        } else {
            layer_text::Load::Unavailable
        }
    }
}

pub fn parse_font_families(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escape = false;
    for ch in raw.chars() {
        if escape {
            cur.push(ch);
            escape = false;
            continue;
        }
        if ch == '\\' && quote.is_some() {
            escape = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            ',' => {
                let name = cur.trim();
                if !name.is_empty() {
                    out.push(name.to_owned());
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let tail = cur.trim();
    if !tail.is_empty() {
        out.push(tail.to_owned());
    }
    out
}

pub fn is_generic_family(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "serif"
            | "sans-serif"
            | "monospace"
            | "cursive"
            | "fantasy"
            | "system-ui"
            | "ui-serif"
            | "ui-sans-serif"
            | "ui-monospace"
            | "ui-rounded"
            | "emoji"
            | "math"
            | "fangsong"
    )
}

pub fn parse_font_weight(raw: &str, parent_weight: f64) -> Option<f64> {
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "normal" => Some(400.0),
        "bold" => Some(700.0),
        "bolder" => Some(if parent_weight < 350.0 {
            400.0
        } else if parent_weight < 550.0 {
            700.0
        } else {
            900.0
        }),
        "lighter" => Some(if parent_weight < 550.0 {
            100.0
        } else if parent_weight < 750.0 {
            400.0
        } else {
            700.0
        }),
        other => other
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && (1.0..=1000.0).contains(v)),
    }
}

pub fn parse_font_slant(raw: &str) -> Option<FontSlant> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed == "normal" {
        return Some(FontSlant::Upright);
    }
    if trimmed == "italic" {
        return Some(FontSlant::Italic);
    }
    if let Some(rest) = trimmed.strip_prefix("oblique") {
        let angle = rest.trim();
        if angle.is_empty() {
            return Some(FontSlant::Oblique(14.0_f64.to_radians()));
        }
        if let Some(deg) = crate::style::parse_angle_degrees(angle) {
            return Some(FontSlant::Oblique(deg.clamp(-89.9, 89.9).to_radians()));
        }
        return Some(FontSlant::Oblique(14.0_f64.to_radians()));
    }
    None
}

pub fn parse_font_width(raw: &str) -> Option<f64> {
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "normal" => Some(1.0),
        "ultra-condensed" => Some(0.5),
        "extra-condensed" => Some(0.625),
        "condensed" => Some(0.75),
        "semi-condensed" => Some(0.875),
        "semi-expanded" => Some(1.125),
        "expanded" => Some(1.25),
        "extra-expanded" => Some(1.5),
        "ultra-expanded" => Some(2.0),
        other => {
            let pct = other.strip_suffix('%')?.trim().parse::<f64>().ok()?;
            (pct.is_finite() && pct > 0.0).then_some((pct * 0.01).clamp(0.25, 4.0))
        }
    }
}

pub fn parse_writing_mode(style: &ComputedStyle) -> WritingMode {
    let Some(raw) = style.get("writing-mode") else {
        return WritingMode::HorizontalTb;
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "vertical-rl" | "tb" | "tb-rl" => WritingMode::VerticalRl,
        "vertical-lr" | "tb-lr" => WritingMode::VerticalLr,
        _ => WritingMode::HorizontalTb,
    }
}

pub fn parse_text_orientation(style: &ComputedStyle) -> Option<GlyphOrientation> {
    if let Some(raw) = style.get("text-orientation") {
        return match raw.trim().to_ascii_lowercase().as_str() {
            "upright" => Some(GlyphOrientation::Upright),
            "sideways" | "sideways-right" => Some(GlyphOrientation::Sideways),
            "mixed" => Some(GlyphOrientation::Mixed),
            _ => None,
        };
    }
    if let Some(raw) = style.get("glyph-orientation-vertical") {
        let s = raw.trim().to_ascii_lowercase();
        if s == "0" || s == "0deg" {
            return Some(GlyphOrientation::Upright);
        }
        if s == "90" || s == "90deg" {
            return Some(GlyphOrientation::Sideways);
        }
    }
    None
}

pub fn parse_text_combine_upright(style: &ComputedStyle) -> bool {
    style.get("text-combine-upright").is_some_and(|raw| {
        let low = raw.trim().to_ascii_lowercase();
        low == "all" || low.starts_with("digits")
    })
}

pub fn parse_text_decoration_bits(style: &ComputedStyle) -> Option<u8> {
    let raw = style
        .get("text-decoration-line")
        .or_else(|| style.get("text-decoration"))?;
    let low = raw.trim().to_ascii_lowercase();
    if low == "none" {
        return Some(0);
    }
    let mut bits = 0u8;
    for tok in low.split(|c: char| c.is_ascii_whitespace() || c == ',') {
        match tok {
            "underline" => bits |= DECO_UNDERLINE,
            "overline" => bits |= DECO_OVERLINE,
            "line-through" => bits |= DECO_STRIKE,
            _ => {}
        }
    }
    (bits != 0).then_some(bits)
}

pub fn parse_underline_side(style: &ComputedStyle) -> Option<UnderlineSide> {
    let raw = style.get("text-underline-position")?;
    for tok in raw.split_whitespace() {
        if tok.eq_ignore_ascii_case("left") {
            return Some(UnderlineSide::Left);
        }
        if tok.eq_ignore_ascii_case("right") {
            return Some(UnderlineSide::Right);
        }
    }
    None
}

pub fn parse_text_case(style: &ComputedStyle) -> Option<TextCase> {
    if let Some(raw) = style.get("text-transform") {
        for tok in raw.split_whitespace() {
            match tok.to_ascii_lowercase().as_str() {
                "uppercase" => return Some(TextCase::Uppercase),
                "lowercase" => return Some(TextCase::Lowercase),
                "capitalize" => return Some(TextCase::Capitalize),
                _ => {}
            }
        }
    }
    let variant = style
        .get("font-variant-caps")
        .or_else(|| style.get("font-variant"));
    if let Some(v) = variant
        && v.split_whitespace().any(|tok| {
            tok.eq_ignore_ascii_case("small-caps") || tok.eq_ignore_ascii_case("all-small-caps")
        })
    {
        return Some(TextCase::SmallCaps);
    }
    None
}

pub fn parse_font_features(style: &ComputedStyle) -> Option<Box<[(Tag4, u32)]>> {
    let mut map: BTreeMap<[u8; 4], u32> = BTreeMap::new();
    if let Some(lig) = style.get("font-variant-ligatures") {
        let low = lig.trim().to_ascii_lowercase();
        if low == "none" {
            map.insert(*b"liga", 0);
            map.insert(*b"clig", 0);
            map.insert(*b"calt", 0);
        } else {
            for tok in low.split_whitespace() {
                match tok {
                    "no-common-ligatures" => {
                        map.insert(*b"liga", 0);
                        map.insert(*b"clig", 0);
                    }
                    "common-ligatures" => {
                        map.insert(*b"liga", 1);
                        map.insert(*b"clig", 1);
                    }
                    "discretionary-ligatures" => {
                        map.insert(*b"dlig", 1);
                    }
                    "no-discretionary-ligatures" => {
                        map.insert(*b"dlig", 0);
                    }
                    "historical-ligatures" => {
                        map.insert(*b"hlig", 1);
                    }
                    "no-contextual" => {
                        map.insert(*b"calt", 0);
                    }
                    "contextual" => {
                        map.insert(*b"calt", 1);
                    }
                    _ => {}
                }
            }
        }
    }
    if let Some(num) = style.get("font-variant-numeric") {
        for tok in num.split_whitespace() {
            match tok.to_ascii_lowercase().as_str() {
                "oldstyle-nums" => {
                    map.insert(*b"onum", 1);
                }
                "lining-nums" => {
                    map.insert(*b"lnum", 1);
                }
                "tabular-nums" => {
                    map.insert(*b"tnum", 1);
                }
                "proportional-nums" => {
                    map.insert(*b"pnum", 1);
                }
                "diagonal-fractions" => {
                    map.insert(*b"frac", 1);
                }
                "stacked-fractions" => {
                    map.insert(*b"afrc", 1);
                }
                "ordinal" => {
                    map.insert(*b"ordn", 1);
                }
                "slashed-zero" => {
                    map.insert(*b"zero", 1);
                }
                _ => {}
            }
        }
    }
    if let Some(raw) = style.get("font-feature-settings")
        && !raw.trim().eq_ignore_ascii_case("normal")
    {
        for entry in raw.split(',') {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut parts = trimmed.split_whitespace();
            let Some(tag_raw) = parts.next() else {
                continue;
            };
            let tag_str = unquote_css(tag_raw);
            let Ok(bytes) = <[u8; 4]>::try_from(tag_str.as_bytes()) else {
                continue;
            };
            let tag = Tag4(bytes);
            if !tag.valid() {
                continue;
            }
            let val = match parts.next().map(|s| s.to_ascii_lowercase()).as_deref() {
                None | Some("on") => 1,
                Some("off") => 0,
                Some(n) => match n.parse::<u32>() {
                    Ok(v) => v,
                    Err(_) => continue,
                },
            };
            map.insert(bytes, val);
        }
    }
    if map.is_empty() {
        None
    } else {
        Some(map.into_iter().map(|(t, v)| (Tag4(t), v)).collect())
    }
}

pub fn parse_font_variations(style: &ComputedStyle) -> Option<Box<[(Tag4, f32)]>> {
    let raw = style.get("font-variation-settings")?;
    if raw.trim().eq_ignore_ascii_case("normal") {
        return None;
    }
    let mut map: BTreeMap<[u8; 4], f32> = BTreeMap::new();
    for entry in raw.split(',') {
        let mut parts = entry.split_whitespace();
        let Some(tag_raw) = parts.next() else {
            continue;
        };
        let Some(val_raw) = parts.next() else {
            continue;
        };
        let tag_str = unquote_css(tag_raw);
        let Ok(bytes) = <[u8; 4]>::try_from(tag_str.as_bytes()) else {
            continue;
        };
        let tag = Tag4(bytes);
        if !tag.valid() {
            continue;
        }
        if let Ok(v) = val_raw.parse::<f32>()
            && v.is_finite()
        {
            map.insert(bytes, canon_f32(v));
        }
    }
    if map.is_empty() {
        None
    } else {
        Some(map.into_iter().map(|(t, v)| (Tag4(t), v)).collect())
    }
}

pub fn parse_emphasis(style: &ComputedStyle) -> Option<Emphasis> {
    let raw = style
        .get("text-emphasis-style")
        .or_else(|| style.get("text-emphasis"))?;
    let low = raw.trim().to_ascii_lowercase();
    if low.is_empty() || low == "none" {
        return None;
    }
    let kind = if low.contains("sesame") {
        EmphasisKind::Sesame
    } else if low.contains("dot") || low.contains("circle") || low.contains("filled") || low.contains("open") {
        EmphasisKind::Dot
    } else {
        let quoted = unquote_css(raw.trim());
        if quoted.is_empty() || quoted.len() > 32 || has_hard_break(quoted) {
            return None;
        }
        EmphasisKind::Own(Arc::from(quoted))
    };
    let side = style
        .get("text-emphasis-position")
        .map(|p| {
            let l = p.to_ascii_lowercase();
            if l.contains("under") || l.contains("left") {
                EmphasisSide::Under
            } else if l.contains("over") || l.contains("right") {
                EmphasisSide::Over
            } else {
                EmphasisSide::Auto
            }
        })
        .unwrap_or(EmphasisSide::Auto);
    Some(Emphasis { kind, side })
}

pub fn parse_letter_spacing(style: &ComputedStyle, units: UnitContext) -> Option<Length> {
    let raw = style.get("letter-spacing")?.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("normal") {
        return None;
    }
    if let Some(em_str) = raw.strip_suffix("em")
        && let Ok(v) = em_str.trim().parse::<f64>()
        && v.is_finite()
    {
        return (v.abs() > 1e-6).then(|| Length::em(v));
    }
    let px = units.resolve_length(raw, LengthAxis::X)?;
    (px.is_finite() && px.abs() > 1e-6).then(|| Length::px(px))
}

pub fn parse_kerning(style: &ComputedStyle) -> Option<Kerning> {
    if let Some(raw) = style.get("font-kerning") {
        return match raw.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Kerning::Off),
            "normal" => Some(Kerning::Metrics),
            _ => None,
        };
    }
    if let Some(raw) = style.get("kerning")
        && raw.trim() == "0"
    {
        return Some(Kerning::Off);
    }
    None
}

pub fn parse_optical_size(style: &ComputedStyle) -> Option<OpticalSize> {
    style
        .get("font-optical-sizing")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("none"))
        .then_some(OpticalSize::FontDefault)
}

pub fn parse_line_height(style: &ComputedStyle, units: UnitContext) -> (Option<Length>, Option<f64>) {
    let Some(raw) = style.get("line-height").map(str::trim) else {
        return (None, None);
    };
    if raw.is_empty() || raw.eq_ignore_ascii_case("normal") {
        return (None, None);
    }
    if let Some(pct) = raw.strip_suffix('%')
        && let Ok(v) = pct.trim().parse::<f64>()
        && v.is_finite()
        && v > 0.0
    {
        let ratio = v * 0.01;
        if ratio < 0.05 {
            return (None, None);
        }
        return (Some(Length::px(ratio * style.font_size)), None);
    }
    if let Ok(num) = raw.parse::<f64>()
        && num.is_finite()
        && num > 0.0
    {
        if num < 0.05 {
            return (None, None);
        }
        return (None, Some(num));
    }
    if let Some(px) = units.resolve_length(raw, LengthAxis::Y)
        && px.is_finite()
        && px > 0.01
    {
        return (Some(Length::px(px)), None);
    }
    (None, None)
}

pub fn parse_baseline_shift_step(
    style: &ComputedStyle,
    parent_font_size: f64,
    units: UnitContext,
) -> (Option<TextPosition>, f64) {
    if let Some(vp) = style.get("font-variant-position") {
        let low = vp.trim().to_ascii_lowercase();
        if low == "super" {
            return (Some(TextPosition::Superscript), 0.0);
        }
        if low == "sub" {
            return (Some(TextPosition::Subscript), 0.0);
        }
    }
    let Some(raw) = style.get("baseline-shift").map(str::trim) else {
        return (None, 0.0);
    };
    let low = raw.to_ascii_lowercase();
    match low.as_str() {
        "" | "baseline" => (None, 0.0),
        "super" => (Some(TextPosition::Superscript), 0.0),
        "sub" => (Some(TextPosition::Subscript), 0.0),
        _ => {
            if let Some(pct) = low.strip_suffix('%')
                && let Ok(v) = pct.trim().parse::<f64>()
                && v.is_finite()
            {
                return (None, parent_font_size * (v * 0.01));
            }
            if let Some(px) = units.resolve_length(raw, LengthAxis::Y)
                && px.is_finite()
            {
                return (None, px);
            }
            (None, 0.0)
        }
    }
}

pub fn parse_paragraph_style(style: &ComputedStyle, units: UnitContext, is_wrapped: bool) -> ParagraphStyle {
    let direction = Some(
        match style.get("direction").map(|d| d.trim().to_ascii_lowercase()).as_deref() {
            Some("rtl") => TextDirection::Rtl,
            _ => TextDirection::Ltr,
        },
    );
    let mut para = ParagraphStyle {
        direction,
        ..ParagraphStyle::default()
    };
    if is_wrapped {
        if let Some(align) = style.get("text-align") {
            para.alignment = parse_text_align(align);
        }
        if let Some(last) = style.get("text-align-last") {
            para.last_line = parse_text_align(last);
        }
    }
    if para.alignment.is_none()
        && let Some(anchor) = style.get("text-anchor")
    {
        para.alignment = match anchor.trim().to_ascii_lowercase().as_str() {
            "start" => Some(TextAlign::Start),
            "middle" => Some(TextAlign::Center),
            "end" => Some(TextAlign::End),
            _ => None,
        };
    }
    if let Some(raw) = style.get("text-indent")
        && let Some(px) = units.resolve_length(raw, LengthAxis::X)
        && px.is_finite()
        && px.abs() > 1e-6
    {
        para.first_indent = Some(Length::px(px));
    }
    if let Some(raw) = style.get("hyphens") {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => para.hyphens = Some(Hyphens::On),
            "none" => para.hyphens = Some(Hyphens::Off),
            _ => {}
        }
    }
    if let Some(raw) = style.get("line-break") {
        para.break_rules = match raw.trim().to_ascii_lowercase().as_str() {
            "strict" => Some(BreakRules::Strict),
            "normal" => Some(BreakRules::Normal),
            "loose" => Some(BreakRules::Loose),
            _ => None,
        };
    }
    let (_, auto_leading) = parse_line_height(style, units);
    if let Some(ratio) = auto_leading {
        para.auto_leading = Some(ratio);
    }
    para
}

fn parse_text_align(raw: &str) -> Option<TextAlign> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "start" => Some(TextAlign::Start),
        "end" => Some(TextAlign::End),
        "left" => Some(TextAlign::Left),
        "right" => Some(TextAlign::Right),
        "center" => Some(TextAlign::Center),
        "justify" | "justify-all" => Some(TextAlign::Justify),
        _ => None,
    }
}

pub fn sanitize_language_tag(raw: &str) -> Option<Arc<str>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = trimmed
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .replace('_', "-")
        .to_ascii_lowercase();
    is_valid_language_tag(&clean).then(|| Arc::from(clean))
}

pub fn build_requested_descriptor(
    families: &[String],
    weight: f64,
    width: f64,
    slant: FontSlant,
    weight_explicit: bool,
    width_explicit: bool,
    slant_explicit: bool,
) -> FontDescriptor {
    let mut fams: Vec<Arc<str>> = families
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(Arc::from)
        .collect();
    if fams.is_empty() {
        fams.push(Arc::from("sans-serif"));
    }
    let postscript = (fams.len() == 1
        && !is_generic_family(&fams[0])
        && looks_like_postscript(&fams[0]))
    .then(|| Arc::clone(&fams[0]));
    let mut eff_weight = weight_explicit
        .then_some(weight)
        .or_else(|| ((weight - 400.0).abs() > 0.5).then_some(weight));
    let mut eff_width = width_explicit
        .then_some(width)
        .or_else(|| ((width - 1.0).abs() > 1e-4).then_some(width));
    let mut eff_slant = slant_explicit
        .then_some(slant)
        .or_else(|| (slant != FontSlant::Upright).then_some(slant));
    if let Some(ref ps) = postscript {
        let (ps_w, ps_wd, ps_sl) = parse_postscript_style(ps);
        if eff_weight.is_none() {
            eff_weight = ps_w;
        }
        if eff_width.is_none() {
            eff_width = ps_wd;
        }
        if eff_slant.is_none() {
            eff_slant = ps_sl;
        }
    }
    FontDescriptor {
        families: fams.into(),
        subfamily: None,
        postscript,
        version: None,
        weight: eff_weight.filter(|w| (*w - 400.0).abs() > 0.5),
        width: eff_width.filter(|w| (*w - 1.0).abs() > 1e-4),
        slant: eff_slant.filter(|s| *s != FontSlant::Upright),
        face: None,
        digest: None,
        catalog: None,
    }
}

fn parse_postscript_style(ps: &str) -> (Option<f64>, Option<f64>, Option<FontSlant>) {
    let style = ps.split_once('-').map_or("", |(_, s)| s).to_ascii_lowercase();
    if style.is_empty() {
        return (None, None, None);
    }
    const WEIGHTS: [(&str, f64); 17] = [
        ("thin", 100.0),
        ("hairline", 100.0),
        ("extralight", 200.0),
        ("ultralight", 200.0),
        ("semilight", 350.0),
        ("light", 300.0),
        ("medium", 500.0),
        ("semibold", 600.0),
        ("demi", 600.0),
        ("extrabold", 800.0),
        ("ultrabold", 800.0),
        ("extrablack", 950.0),
        ("heavy", 900.0),
        ("black", 900.0),
        ("bold", 700.0),
        ("w6", 600.0),
        ("w3", 300.0),
    ];
    const WIDTHS: [(&str, f64); 3] = [
        ("semicond", 0.875),
        ("cond", 0.75),
        ("narrow", 0.75),
    ];
    let weight = WEIGHTS.iter().find(|(k, _)| style.contains(k)).map(|(_, w)| *w);
    let width = WIDTHS.iter().find(|(k, _)| style.contains(k)).map(|(_, w)| *w);
    let slant = if style.contains("oblique") {
        Some(FontSlant::Oblique(14.0_f64.to_radians()))
    } else if style.contains("italic") || style.ends_with("it") {
        Some(FontSlant::Italic)
    } else {
        None
    };
    (weight, width, slant)
}

fn looks_like_postscript(name: &str) -> bool {
    !name.contains(' ')
        && (name.contains('-')
            || name.ends_with("MT")
            || name.ends_with("PS")
            || name.ends_with("Pro")
            || name.ends_with("Std"))
}

pub struct ResolvedFontEntry {
    pub face_idx: u64,
    pub stand_in: Option<Box<StandIn>>,
    pub axes: Vec<(Tag4, f32)>,
    pub synthesis: u8,
}

pub fn resolve_font_entry(
    table: &mut Vec<FontDescriptor>,
    requested: FontDescriptor,
    sample_text: &str,
    lang_tag: Option<&str>,
    embedded: &EmbeddedFonts,
) -> ResolvedFontEntry {
    let req_idx = intern_font(table, requested.clone());
    if requested.families.iter().any(|f| embedded.has_family(f)) {
        return ResolvedFontEntry {
            face_idx: req_idx,
            stand_in: None,
            axes: Vec::new(),
            synthesis: 0,
        };
    }

    let stated = Stated {
        weight: requested.weight.map(|w| w as f32),
        width: requested.width.map(|w| (w * 100.0) as f32),
        italic: requested.slant.map(|s| s != FontSlant::Upright),
    };

    let lib = library();
    let mut best: Option<Found> = None;
    let mut first_non_generic: Option<&str> = None;
    for fam in requested.families.iter() {
        if !is_generic_family(fam) && first_non_generic.is_none() {
            first_non_generic = Some(fam.as_ref());
        }
        if let Some(found) = lib.find(fam, stated) {
            if found.stand_in.is_none() {
                best = Some(found);
                break;
            }
            if best.is_none() {
                best = Some(found);
            }
        }
    }

    let mut found = best.unwrap_or_else(|| {
        let query_name = first_non_generic
            .or_else(|| requested.families.first().map(Arc::as_ref))
            .unwrap_or("sans-serif");
        let lang = infer_language_code(sample_text, lang_tag);
        lib.guess(query_name, stated, lang)
    });

    let shantell_fallback = found.font.id == "troubleside" && lacks_letters(&found, sample_text);
    if shantell_fallback
        && let Some(sh) = lib.find("Shantell Sans", Stated { weight: Some(700.0), ..Stated::default() })
    {
        found = sh;
    }

    let drawn = found.drawn();
    let matches_bundled_name = first_non_generic.is_some_and(|n| {
        n.eq_ignore_ascii_case(&found.font.name)
            || n.eq_ignore_ascii_case(&drawn.face.family)
            || n.eq_ignore_ascii_case(&drawn.face.postscript)
            || found.font.also.iter().any(|a| n.eq_ignore_ascii_case(a))
            || found.font.local.values().any(|l| n.eq_ignore_ascii_case(l))
    });
    let direct_bundled = found.stand_in.is_none()
        && !shantell_fallback
        && matches_bundled_name
        && (drawn.stretch - 1.0).abs() <= 1e-4;

    if direct_bundled {
        table[req_idx as usize].catalog = Some(Arc::from(found.font.id.as_str()));
        let mut axes: Vec<(Tag4, f32)> = drawn
            .axes
            .iter()
            .filter_map(|(tag, &val)| {
                let is_default = drawn
                    .face
                    .axes
                    .get(tag)
                    .is_some_and(|&[_, def, _]| (def - val).abs() <= 1e-4);
                if is_default {
                    return None;
                }
                let bytes = <[u8; 4]>::try_from(tag.as_bytes()).ok()?;
                Some((Tag4(bytes), canon_f32(val)))
            })
            .collect();
        axes.sort_by_key(|(t, _)| t.0);
        let synthesis =
            (u8::from(drawn.thicken) * SYNTH_BOLD) | (u8::from(drawn.lean) * SYNTH_ITALIC);
        return ResolvedFontEntry {
            face_idx: req_idx,
            stand_in: None,
            axes,
            synthesis,
        };
    }

    let stand_in_desc = described_library_descriptor(&found.font.id, &found.font.name, drawn.face);
    let si_face_idx = intern_font(table, stand_in_desc);
    let mut stand_in = build_stand_in(si_face_idx, &found, &drawn);
    if shantell_fallback {
        stand_in.case = Some(TextCase::Uppercase);
    }
    ResolvedFontEntry {
        face_idx: req_idx,
        stand_in: Some(Box::new(stand_in)),
        axes: Vec::new(),
        synthesis: 0,
    }
}

fn lacks_letters(found: &Found, words: &str) -> bool {
    let Some(shantell_font) = library().font("shantell-sans") else {
        return false;
    };
    let Some(shantell) = shantell_font.faces.first() else {
        return false;
    };
    let face = found.drawn().face;
    let face_letters = library().letters(face);
    let shantell_letters = library().letters(shantell);
    words
        .chars()
        .any(|letter| letter.is_alphabetic() && !face_letters.contains(letter) && shantell_letters.contains(letter))
}

fn intern_font(table: &mut Vec<FontDescriptor>, desc: FontDescriptor) -> u64 {
    if let Some(pos) = table.iter().position(|f| *f == desc) {
        return pos as u64;
    }
    let idx = table.len() as u64;
    table.push(desc);
    idx
}

fn described_library_descriptor(
    catalog_id: &str,
    font_name: &str,
    face: &font_library::Face,
) -> FontDescriptor {
    let opt = |s: &str| (!s.is_empty()).then(|| Arc::from(s));
    let families: Box<[Arc<str>]> = if font_name == face.family {
        Box::from([Arc::from(font_name)])
    } else {
        Box::from([Arc::from(font_name), Arc::from(face.family.as_str())])
    };
    FontDescriptor {
        families,
        subfamily: opt(&face.style),
        postscript: opt(&face.postscript),
        version: opt(&face.version),
        weight: Some(f64::from(face.weight)),
        width: Some(f64::from(face.width) / 100.0),
        slant: Some(if face.italic {
            FontSlant::Italic
        } else {
            FontSlant::Upright
        }),
        face: Some(0),
        digest: Some(face.sha256),
        catalog: Some(Arc::from(catalog_id)),
    }
}

fn build_stand_in(face: u64, found: &Found, drawn: &Drawn) -> StandIn {
    let row = found.stand_in;
    let mut axes: Vec<(Tag4, f32)> = drawn
        .axes
        .iter()
        .filter_map(|(tag, &val)| {
            let bytes = <[u8; 4]>::try_from(tag.as_bytes()).ok()?;
            Some((Tag4(bytes), canon_f32(val)))
        })
        .collect();
    axes.sort_by_key(|(t, _)| t.0);
    let mut features: Vec<(Tag4, u32)> = row
        .iter()
        .flat_map(|r| &r.features)
        .filter_map(|tag| {
            let bytes = <[u8; 4]>::try_from(tag.as_bytes()).ok()?;
            Some((Tag4(bytes), 1))
        })
        .collect();
    if found.stand_in.is_some() {
        for &(id, tag) in &[("jetbrains-mono", *b"calt"), ("troubleside", *b"clig")] {
            if found.font.id == id && !features.iter().any(|(t, _)| t.0 == tag) {
                features.push((Tag4(tag), 0));
            }
        }
    }
    let synthesis = (u8::from(drawn.thicken) * SYNTH_BOLD) | (u8::from(drawn.lean) * SYNTH_ITALIC);
    let language = row
        .and_then(|r| r.region.as_deref())
        .and_then(|reg| match reg {
            "JP" => Some("ja"),
            "KR" => Some("ko"),
            "CN" => Some("zh-Hans"),
            "TW" => Some("zh-Hant-TW"),
            "HK" => Some("zh-Hant-HK"),
            _ => None,
        })
        .map(Arc::from);
    StandIn {
        face,
        size_ratio: row.map_or(1.0, |r| f64::from(r.size) / 100.0),
        width_ratio: f64::from(drawn.stretch),
        axes: axes.into(),
        features: features.into(),
        synthesis,
        language,
        case: row.filter(|r| r.capitals).map(|_| TextCase::Uppercase),
    }
}

fn infer_language_code(sample: &str, lang_tag: Option<&str>) -> &'static str {
    let low = lang_tag.unwrap_or_default().to_ascii_lowercase();
    if low.starts_with("ja") {
        return "ja";
    }
    if low.starts_with("ko") {
        return "ko";
    }
    if low.starts_with("zh") {
        if low.contains("hk") {
            return "zh-Hant-HK";
        }
        if low.contains("tw") || low.contains("hant") {
            return "zh-Hant-TW";
        }
        return "zh-Hans";
    }
    if low.starts_with("ar") || low.starts_with("fa") || low.starts_with("ur") {
        return "ar";
    }
    if low.starts_with("th") {
        return "th";
    }
    for ch in sample.chars() {
        let cp = ch as u32;
        if (0x3040..=0x30FF).contains(&cp) {
            return "ja";
        }
        if (0xAC00..=0xD7AF).contains(&cp) || (0x1100..=0x11FF).contains(&cp) {
            return "ko";
        }
        if (0x0600..=0x06FF).contains(&cp) {
            return "ar";
        }
        if (0x0E00..=0x0E7F).contains(&cp) {
            return "th";
        }
    }
    for ch in sample.chars() {
        let cp = ch as u32;
        if (0x4E00..=0x9FFF).contains(&cp) {
            return "zh-Hans";
        }
    }
    "und"
}
