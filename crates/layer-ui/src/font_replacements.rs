use crate::{Localizer, MessageId, UiLanguage, fonts::{FontGroup, axes_of, described, marks, place}};
use font_library::{Drawn, Found, Stated, library};
use layer_core::authored::text::{CharStyle, FontDescriptor, FontSlant, StandIn, Story, Tag4, TextCase, TextResult};
use layer_text::{FontOrigin, FontSource, fonts::best_match_candidate};
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

const JOINED_SIGNS: [(&str, [u8; 4]); 2] = [("jetbrains-mono", *b"calt"), ("troubleside", *b"clig")];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingFont { pub name: Arc<str>, pub drawn_as: Arc<str>, pub here: bool }

pub fn replaced_fonts(story: &Arc<Story>, fonts: &dyn FontSource) -> Option<Arc<Story>> {
    let (mut table, mut styles) = (story.fonts.to_vec(), story.chars.to_vec());
    for (index, style) in styles.iter_mut().enumerate().filter(|(_, style)| style.stand_in.is_none()) {
        let Some(asked) = story.fonts.get(style.face as usize) else { continue };
        if is_drawn_as_asked(asked, style, fonts)? { continue; }
        let words = words_in(story, index);
        let mut found = find(asked, style).unwrap_or_else(||
            library().guess(&names(asked).next().unwrap_or_default(), stated(asked, style), language(&words, &story.text, style)));
        let shantell = found.font.id == "troubleside" && lacks_letters(&found, &words);
        if shantell { found = library().find("Shantell Sans", Stated { weight: Some(700.), ..Stated::default() }).expect("a bundled font"); }
        let drawn = found.drawn();
        let descriptor = described(&found.font.id, &found.font.name, drawn.face);
        let mut chosen = stand_in(place(&mut table, descriptor), &found, &drawn);
        let joined = JOINED_SIGNS.iter().filter(|(font, _)| found.stand_in.is_some() && *font == found.font.id).map(|(_, tag)| (Tag4(*tag), 0));
        chosen.features = chosen.features.iter().copied().chain(joined).collect();
        chosen.synthesis |= style.synthesis.unwrap_or(0);
        if shantell { chosen.case = Some(TextCase::Uppercase); }
        style.stand_in = Some(Box::new(chosen));
    }
    if *styles == *story.chars { return Some(story.clone()); }
    let replaced = Story { fonts: table.into(), chars: styles.into(), ..(**story).clone() };
    Some(replaced.restyle_chars(0, 0, |_, _| ()).map_or_else(|_| story.clone(), Arc::new))
}

pub fn missing_font(style: &CharStyle, table: &[FontDescriptor], fonts: &dyn FontSource) -> Option<MissingFont> {
    let stand_in = style.stand_in.as_ref().filter(|stand_in| stand_in.face != style.face)?;
    let (asked, drawn) = (table.get(style.face as usize)?, table.get(stand_in.face as usize)?);
    (!is_renamed_font(asked, style, drawn)).then(|| MissingFont {
        name: asked.families.first().or(asked.postscript.as_ref()).cloned().unwrap_or_default(),
        drawn_as: drawn.families.first().cloned().unwrap_or_default(),
        here: best_match_candidate(asked, fonts).is_ok(),
    })
}

pub(crate) fn is_renamed_font(asked: &FontDescriptor, style: &CharStyle, drawn: &FontDescriptor) -> bool {
    find(asked, style).is_some_and(|found| found.stand_in.is_none() && drawn.catalog.as_deref() == Some(&*found.font.id))
}

pub fn use_original_font(style: &mut CharStyle, table: &[FontDescriptor], fonts: &dyn FontSource) {
    if missing_font(style, table, fonts).is_some_and(|font| font.here) { style.stand_in = None; }
}

pub fn device_font_note(style: &CharStyle, table: &[FontDescriptor], fonts: &dyn FontSource, l: &Localizer) -> Option<Arc<str>> {
    let drawn = table.get(style.stand_in.as_ref().map_or(style.face, |stand_in| stand_in.face) as usize)?;
    let best = best_match_candidate(drawn, fonts).ok()?;
    (best.origin == FontOrigin::Device && best.descriptor.digest.is_none()).then(|| l.text(MessageId::FONTS_DEVICE_NOTE))
}

pub(crate) fn stand_in(face: u64, found: &Found, drawn: &Drawn) -> StandIn {
    let row = found.stand_in;
    StandIn {
        face, size_ratio: row.map_or(1., |row| f64::from(row.size) / 100.), width_ratio: f64::from(drawn.stretch), axes: axes_of(drawn).into(), synthesis: marks(drawn.thicken, drawn.lean),
        features: row.iter().flat_map(|row| &row.features).filter_map(|tag| Some((Tag4(tag.as_bytes().try_into().ok()?), 1))).collect(),
        language: row.and_then(|row| region_language(row.region.as_deref()?)).map(Arc::from),
        case: row.filter(|row| row.capitals).map(|_| TextCase::Uppercase),
    }
}
pub(crate) fn region_language(region: &str) -> Option<&'static str> {
    Some(match region { "JP" => "ja", "KR" => "ko", "CN" => "zh-Hans", "TW" => "zh-Hant-TW", "HK" => "zh-Hant-HK", _ => return None })
}

pub(crate) fn keeps_fonts(recorded: &TextResult, laid_out: &TextResult) -> bool {
    fn drawn(result: &TextResult) -> impl Iterator<Item = ((Option<u64>, u64), u64, &FontDescriptor)> {
        result.clusters.iter().filter_map(|cluster| {
            let (mark, range) = cluster.source.aux.map_or((None, cluster.source.base), |(mark, reading)| (Some(mark), reading));
            Some(((mark, range.start), range.end()?, &result.faces.get(usize::try_from(cluster.primary_face?).ok()?)?.descriptor))
        })
    }
    let before: BTreeMap<_, _> = drawn(recorded).map(|(place, end, font)| (place, (end, font))).collect();
    let same = |a: &FontDescriptor, b: &FontDescriptor| a == b || a.catalog.is_some() && a.catalog == b.catalog || a.digest.is_some() && (a.digest, a.face) == (b.digest, b.face);
    drawn(laid_out).all(|(place, _, font)| {
        before.range(..=place).next_back().is_none_or(|(&(mark, _), &(end, asked))| mark != place.0 || place.1 >= end || same(asked, font))
    })
}

pub(crate) fn preload_fonts<'a>(stories: impl Iterator<Item = &'a Story>, fonts: &dyn FontSource) {
    let mut drawn: Vec<&FontDescriptor> = Vec::new();
    for story in stories {
        let faces: BTreeSet<u64> = story.chars.iter().map(|style| style.stand_in.as_ref().map_or(style.face, |stand_in| stand_in.face)).collect();
        for font in faces.into_iter().filter_map(|face| story.fonts.get(face as usize)) { if !drawn.contains(&font) { drawn.push(font); } }
    }
    for asked in drawn { if let Ok(font) = best_match_candidate(asked, fonts) { fonts.load(font.key); } }
}

fn is_drawn_as_asked(asked: &FontDescriptor, style: &CharStyle, fonts: &dyn FontSource) -> Option<bool> {
    if asked.catalog.as_deref().is_some_and(|id| library().font(id).is_some()) { return Some(true); }
    match best_match_candidate(asked, fonts).map(|best| best.origin) {
        Ok(FontOrigin::Library) => Some(style.axes.is_some() || find(asked, style).is_none_or(|found| {
            let drawn = found.drawn();
            found.stand_in.is_none() && drawn.stretch == 1. && !drawn.thicken && !drawn.lean
                && drawn.axes.iter().all(|(tag, value)| drawn.face.axes.get(tag).is_none_or(|[_, usual, _]| usual == value))
        })),
        Ok(_) => Some(true),
        Err(true) => None,
        Err(false) => Some(false),
    }
}

fn names(asked: &FontDescriptor) -> impl Iterator<Item = String> + '_ {
    let style = asked.subfamily.as_deref().unwrap_or_default();
    asked.postscript.iter().map(|name| name.to_string())
        .chain(asked.families.iter().filter(move |_| !style.is_empty()).map(move |family| format!("{family} {style}")))
        .chain(asked.families.iter().map(|family| family.to_string()))
}
fn stated(asked: &FontDescriptor, style: &CharStyle) -> Stated {
    let axis = |tag: [u8; 4]| style.axes.iter().flatten().find(|(known, _)| known.0 == tag).map(|(_, value)| *value);
    Stated {
        weight: axis(*b"wght").or(asked.weight.map(|weight| weight as f32)),
        width: axis(*b"wdth").or(asked.width.map(|width| (width * 100.) as f32)),
        italic: asked.slant.map(|slant| slant != FontSlant::Upright),
    }
}
fn find(asked: &FontDescriptor, style: &CharStyle) -> Option<Found> {
    let mut answers: Vec<Found> = names(asked).filter_map(|name| library().find(&name, stated(asked, style))).collect();
    let own = answers.iter().position(|found| found.stand_in.is_none()).unwrap_or(0);
    (!answers.is_empty()).then(|| answers.swap_remove(own))
}

fn words_in(story: &Story, style: usize) -> String {
    let mut start = 0;
    story.runs.iter().filter_map(|&(length, used)| {
        let end = start + length as usize;
        let words = story.text.get(std::mem::replace(&mut start, end)..end);
        words.filter(|_| used as usize == style)
    }).collect()
}
fn language(words: &str, all: &str, style: &CharStyle) -> &'static str {
    let tag = style.language.as_deref().unwrap_or_default().to_ascii_lowercase();
    let group = |letters| FontGroup::of_script(letters, Some(&tag), UiLanguage::English);
    match group(words).or_else(|| group(all)) {
        Some(FontGroup::Japanese) => "ja",
        Some(FontGroup::Korean) => "ko",
        Some(FontGroup::Chinese) if tag.contains("hk") => "zh-Hant-HK",
        Some(FontGroup::Chinese) if tag.contains("hant") || tag.contains("tw") => "zh-Hant-TW",
        Some(FontGroup::Chinese) => "zh-Hans",
        Some(FontGroup::Arabic) => "ar",
        Some(FontGroup::Thai) => "th",
        _ => "und",
    }
}
fn lacks_letters(found: &Found, words: &str) -> bool {
    let shantell = &library().font("shantell-sans").expect("a bundled font").faces[0];
    let has = |face, letter| library().letters(face).contains(letter);
    let face = found.drawn().face;
    words.chars().any(|letter| letter.is_alphabetic() && !has(face, letter) && has(shantell, letter))
}

#[cfg(test)]
#[path = "font_replacements_tests.rs"]
mod tests;
