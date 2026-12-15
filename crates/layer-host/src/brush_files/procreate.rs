use super::plist::{ArchiveError, KeyedArchive, KeyedObject, Value, read_plist};
use super::{
    BrushJobBudget, LINEAR_CURVE, ReadBrushArchive, check_cancelled, finalize_pack, input_curves, manifest_refusal,
    normalize_angle_radians, normalize_capy_curve, push_note, stamp_brush_base,
    paper_extent, store_texture_asset, store_tip_asset, texture_scale_factor,
};
use layer_color::photo::{DecodeLimits, read_photo_detailed_with_cancel};
use layer_core::authored::PortableId;
use layer_core::color::SampleDepth;
use layer_core::color::source::SourceChannels;
use layer_core::package::archive::LooseZip;
use layer_core::paper::paper_asset_id;
use layer_core::{
    BRISTLE_LINES_TIP_ASSET, BrushAccumulation, BrushBlendMode, BrushTaper, DefaultBrushPreset,
    GrainBlendMode, GrainPlacement, LEAF_TIP_ASSET, MAX_BRUSH_SCATTER_DIAMETERS,
    MAX_BRUSH_STAMP_COUNT, NARROW_ELLIPSE_TIP_ASSET, ROUGH_BLOB_TIP_ASSET,
    SCATTERED_DOTS_TIP_ASSET, SPLATTER_TIP_ASSET, TaperMode, WATERCOLOR_TIP_TEXTURE_ASSET,
};
use layer_ui::brush_library::{BrushMeta, SET_NAME_LIMIT};
use layer_ui::brush_pack::{
    BrushArchiveKind, BrushArchiveManifest, BrushImportNote, BrushImportRefusal, PackBrush,
    PackSet, PortableBrushRef, PortableSetRef,
};
use layer_ui::paper_library::BrushAssetKind;
use layer_ui::{BrushCurveKey, CurveChoice, PenInput, SavedBrushTexture, SavedBrushTip, Tool};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f32::consts::{FRAC_PI_2, PI};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::sync::atomic::AtomicBool;

const MAX_ZIP_ENTRIES: usize = 4_096;
const MAX_ZIP_DIR_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PLIST_BYTES: usize = 4 * 1024 * 1024;
const MAX_SET_PLIST_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_BRUSHES_PER_FILE: usize = 256;
const MAX_CURVE_POINTS: usize = 64;
const MAX_BRUSH_NAME_LEN: usize = 120;
const PIXELS_PER_SIZE: f32 = 256.0;
const ROUND_TIP_SHARE: f32 = 0.8157;
const TILT_LOWEST_ALTITUDE: f32 = 0.28648;
const TILT_SPAN: [f32; 2] = [0.19099, 0.80901];
const FAST_SPEED: f32 = 1500.0;
const FASTEST_SPAN: f32 = 6000.0;
const RESPONSE_STEPS: usize = 6;
const SMALL_PREVIEW_UNITS: f32 = 4.0;
const DILUTION_POWER: f32 = 2.4;
const FLOW_POWER: f32 = 2.5;
const PROCREATE_SPACING_FLOOR: f64 = 0.0083;
const PROCREATE_SPACING_OFFSET_PX: f32 = 0.5;
const PROCREATE_MOST_SIZE: f32 = 16.0;
const PROCREATE_ROOMY_SPACING: f32 = 0.02;
const PROCREATE_JITTER_SCALE: f32 = 0.5;
const PROCREATE_JITTER_BIAS: f32 = 0.5;
const COMPOSED_CURVE_STEPS: usize = 15;
const BEHIND_NUMBER: i64 = 18;
const OLD_DARKEN: i64 = 19;
const DARKEN: i64 = 34;
const OLD_GRAIN_HEIGHT: i64 = 27;
const OLD_GRAIN_LINEAR_HEIGHT: i64 = 28;
const GRAIN_HEIGHT: i64 = 30;
const GRAIN_LINEAR_HEIGHT: i64 = 31;

fn procreate_tilt_reach(lean: f32, angle: f32) -> f32 {
    let altitude = (1.0 - lean / FRAC_PI_2).clamp(0.0, 1.0);
    let span = TILT_SPAN[0] + (TILT_SPAN[1] - TILT_SPAN[0]) * angle.clamp(0.0, 1.0);
    (1.0 - (altitude.max(TILT_LOWEST_ALTITUDE) - TILT_SPAN[0]) / span).clamp(0.0, 1.0)
}

fn response_from(start: f32, shape: impl Fn(f32) -> f32) -> Vec<[f32; 2]> {
    let start = start.clamp(0.0, 1.0);
    let mut points: Vec<[f32; 2]> = std::iter::once(0.0)
        .chain((0..=RESPONSE_STEPS).map(|step| start + (1.0 - start) * step as f32 / RESPONSE_STEPS as f32))
        .map(|x| [x, shape(x)])
        .collect();
    points.dedup_by(|later, earlier| later[0] <= earlier[0]);
    points
}

fn procreate_tilt_curve(angle: f32, shape: impl Fn(f32) -> f32) -> Vec<[f32; 2]> {
    let first_altitude = 2.0 * TILT_SPAN[0] + (TILT_SPAN[1] - TILT_SPAN[0]) * angle.clamp(0.0, 1.0);
    response_from((1.0 - first_altitude) * FRAC_PI_2, |lean| shape(procreate_tilt_reach(lean, angle)))
}

fn procreate_speed_curve(shape: impl Fn(f32) -> f32) -> Vec<[f32; 2]> {
    let fastest = layer_core::BrushSensor::Speed.natural_range().1;
    response_from(FAST_SPEED / fastest, |x| shape(((x * fastest - FAST_SPEED) / FASTEST_SPAN).clamp(0.0, 1.0).sqrt()))
}

fn most_size_for_spacing(plot_spacing: f32) -> f32 {
    let spacing = plot_spacing.max(0.0);
    if spacing <= 0.0 {
        1.0
    } else {
        1.0 + (PROCREATE_MOST_SIZE - 1.0) * (spacing / PROCREATE_ROOMY_SPACING).min(1.0)
    }
}

fn compose_curves(outer: Option<&[[f32; 2]]>, inner: Option<&[[f32; 2]]>) -> Option<Vec<[f32; 2]>> {
    match (outer, inner) {
        (None, None) => None,
        (Some(o), None) => Some(o.to_vec()),
        (None, Some(i)) => Some(i.to_vec()),
        (Some(o), Some(i)) => Some(
            (0..=COMPOSED_CURVE_STEPS)
                .map(|k| {
                    let x = k as f32 / COMPOSED_CURVE_STEPS as f32;
                    [x, layer_core::curve_value(o, layer_core::curve_value(i, x)).clamp(0.0, 1.0)]
                })
                .collect(),
        ),
    }
}

fn is_folder_brush_archive(name: &str) -> bool {
    let Some(dir) = name.strip_suffix("/Brush.archive") else {
        return false;
    };
    !dir.is_empty() && !dir.contains('/')
}

pub fn looks_like_procreate_zip_prefix(prefix: &[u8]) -> bool {
    if !prefix.starts_with(b"PK\x03\x04") {
        return false;
    }
    let mut at = 0usize;
    for _ in 0..32 {
        let Some(head) = prefix.get(at..at + 30) else {
            break;
        };
        if &head[..4] != b"PK\x03\x04" {
            break;
        }
        let flags = u16::from_le_bytes([head[6], head[7]]);
        let comp = u32::from_le_bytes([head[18], head[19], head[20], head[21]]) as usize;
        let name_len = u16::from_le_bytes([head[26], head[27]]) as usize;
        let extra_len = u16::from_le_bytes([head[28], head[29]]) as usize;
        let Some(name_end) = at.checked_add(30).and_then(|p| p.checked_add(name_len)) else {
            break;
        };
        if let Some(name) = prefix.get(at + 30..name_end).and_then(|b| std::str::from_utf8(b).ok())
            && (name == "Brush.archive" || name == "brushset.plist" || is_folder_brush_archive(name))
        {
            return true;
        }
        if (flags & 0x08) != 0 {
            break;
        }
        let Some(next) = name_end.checked_add(extra_len).and_then(|p| p.checked_add(comp)) else {
            break;
        };
        if next <= at || next >= prefix.len() {
            break;
        }
        at = next;
    }
    false
}

pub fn is_procreate_zip<R: Read + Seek>(input: &mut R) -> bool {
    let pos = input.stream_position().ok();
    let ok = LooseZip::read(input, MAX_ZIP_ENTRIES, MAX_ZIP_DIR_BYTES).is_ok_and(|zip| {
        zip.entry_index("Brush.archive").is_some()
            || (zip.entry_index("brushset.plist").is_some()
                && zip.entries().iter().any(|e| is_folder_brush_archive(&e.name)))
    });
    if let Some(p) = pos {
        let _ = input.seek(SeekFrom::Start(p));
    }
    ok
}

fn unescape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let ent = &after[..semi];
            match ent {
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                "amp" => out.push('&'),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    if let Some(ch) = u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                _ if ent.starts_with('#') => {
                    if let Some(ch) = ent[1..].parse::<u32>().ok().and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                _ => {
                    out.push('&');
                    out.push_str(ent);
                    out.push(';');
                }
            }
            rest = &after[semi + 1..];
        } else {
            out.push_str(&rest[amp..]);
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn xml_next_tag_body<'a>(text: &'a str, open: &str, close: &str) -> Option<(&'a str, &'a str)> {
    let trimmed = text.trim_start();
    let after_open = trimmed.strip_prefix(open)?;
    let (body, rest) = after_open.split_once(close)?;
    Some((body, rest))
}

fn parse_brushset_plist(bytes: &[u8]) -> Option<(Option<String>, Vec<String>, bool)> {
    let cap = MAX_BRUSHES_PER_FILE.saturating_mul(4);
    if bytes.starts_with(b"bplist") {
        let root = read_plist(bytes, MAX_SET_PLIST_BYTES).ok()?;
        let name = root.get("name").and_then(Value::as_str).map(str::to_owned);
        let arr = root.get("brushes")?.as_array()?;
        let mut folders = Vec::with_capacity(arr.len().min(cap));
        let mut capped = false;
        for v in arr {
            if let Some(s) = v.as_str() {
                if folders.len() >= cap {
                    capped = true;
                    break;
                }
                folders.push(s.to_owned());
            }
        }
        return Some((name, folders, capped));
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let name = text
        .split_once("<key>name</key>")
        .and_then(|(_, rest)| xml_next_tag_body(rest, "<string>", "</string>"))
        .map(|(v, _)| unescape_xml(v));
    let (_, after_brushes) = text.split_once("<key>brushes</key>")?;
    let (array_body, _) = xml_next_tag_body(after_brushes, "<array>", "</array>")?;
    let mut folders = Vec::new();
    let mut capped = false;
    let mut rest = array_body;
    while let Some((_, after)) = rest.split_once("<string>") {
        let Some((val, tail)) = after.split_once("</string>") else {
            break;
        };
        if folders.len() >= cap {
            capped = true;
            break;
        }
        folders.push(unescape_xml(val));
        rest = tail;
    }
    Some((name, folders, capped))
}

fn valid_folder_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && name != "."
        && name != ".."
}

struct Fields<'a>(KeyedObject<'a>);

impl Fields<'_> {
    fn num(&self, key: &str) -> Option<f64> {
        self.0
            .real(key)
            .or_else(|| self.0.bool(key).map(|b| if b { 1.0 } else { 0.0 }))
            .filter(|v| v.is_finite())
    }

    fn flag(&self, key: &str) -> bool {
        self.num(key).is_some_and(|v| v >= 0.5)
    }

    fn text(&self, key: &str) -> Option<String> {
        self.0.string(key).filter(|s| s != "$null" && !s.is_empty())
    }

    fn curve(&self, key: &str) -> Option<Vec<(f32, f32)>> {
        let obj = self.0.object(key)?;
        let points: Vec<(f32, f32)> = obj
            .values("points")
            .into_iter()
            .take(MAX_CURVE_POINTS)
            .filter_map(|v| {
                let s = v.as_str()?;
                let (x, y) = s.trim_matches(|c| c == '{' || c == '}').split_once(',')?;
                let (x, y): (f32, f32) = (x.trim().parse().ok()?, y.trim().parse().ok()?);
                (x.is_finite() && y.is_finite()).then_some((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)))
            })
            .collect();
        (points.len() >= 2).then_some(points)
    }
}

fn procreate_blend_mode(n: i64) -> Option<BrushBlendMode> {
    Some(match n {
        0 => BrushBlendMode::Normal,
        1 => BrushBlendMode::Multiply,
        2 => BrushBlendMode::Screen,
        3 => BrushBlendMode::Add,
        4 => BrushBlendMode::Lighten,
        5 => BrushBlendMode::Exclusion,
        6 => BrushBlendMode::Difference,
        7 => BrushBlendMode::Subtract,
        8 => BrushBlendMode::LinearBurn,
        9 => BrushBlendMode::ColorDodge,
        10 => BrushBlendMode::ColorBurn,
        11 => BrushBlendMode::Overlay,
        12 => BrushBlendMode::HardLight,
        13 => BrushBlendMode::Color,
        14 => BrushBlendMode::Luminosity,
        15 => BrushBlendMode::Hue,
        16 => BrushBlendMode::Saturation,
        17 => BrushBlendMode::SoftLight,
        BEHIND_NUMBER => BrushBlendMode::Behind,
        OLD_DARKEN | DARKEN => BrushBlendMode::Darken,
        20 => BrushBlendMode::HardMix,
        21 => BrushBlendMode::VividLight,
        22 => BrushBlendMode::LinearLight,
        23 => BrushBlendMode::PinLight,
        26 => BrushBlendMode::Divide,
        _ => return None,
    })
}

const PROCREATE_FALL_OFF_LENGTH: f64 = 33.0;

fn procreate_fall_off(falloff: f64, gap: f64) -> (f32, Vec<[f32; 2]>) {
    let faded_length = PROCREATE_FALL_OFF_LENGTH / falloff.powi(3);
    let steps = (faded_length / gap).ceil().clamp(1.0, 10_000.0);
    let reach = (falloff * (steps * gap / PROCREATE_FALL_OFF_LENGTH).cbrt()).min(1.0);
    let points = (0..32).map(|i| {
        let along = f64::from(i) / 31.0;
        [along.powi(3) as f32, (1.0 - reach * along) as f32]
    });
    (steps as f32, points.collect())
}

fn procreate_grain_mode(n: i64) -> GrainBlendMode {
    match n {
        1 => GrainBlendMode::Multiply,
        7 => GrainBlendMode::Subtract,
        8 | 10 => GrainBlendMode::Burn,
        9 => GrainBlendMode::Dodge,
        11 => GrainBlendMode::Overlay,
        OLD_DARKEN | DARKEN => GrainBlendMode::Darken,
        20 => GrainBlendMode::HardMix,
        OLD_GRAIN_HEIGHT | GRAIN_HEIGHT => GrainBlendMode::Height,
        OLD_GRAIN_LINEAR_HEIGHT | GRAIN_LINEAR_HEIGHT => GrainBlendMode::LinearHeight,
        _ => GrainBlendMode::Multiply,
    }
}

fn names_word(n: &str, word: &str) -> bool {
    if !word.chars().all(|c| c.is_ascii_alphabetic()) {
        return n.contains(word);
    }
    n.split(|c: char| !c.is_alphanumeric())
        .any(|t| t.starts_with(word) || (word.len() >= 5 && t.ends_with(word)))
}

enum ShapeStandIn {
    Round(f32),
    Builtin(&'static str),
}

fn shape_stand_in(name: &str) -> ShapeStandIn {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| names_word(&n, w));
    let words: Vec<&str> = n.split(|c: char| !c.is_alphanumeric()).collect();
    let says = |these: &[&str]| these.iter().any(|w| words.contains(w));
    if has(&["blank"]) {
        return ShapeStandIn::Round(1.0);
    }
    if has(&["medium-hard", "medium hard", "mediumhard"]) {
        return ShapeStandIn::Round(0.75);
    }
    if says(&["hard", "pen", "solid", "round"]) && !has(&["soft", "ink", "rect", "glow", "dots"]) {
        return ShapeStandIn::Round(0.95);
    }
    if has(&["medium"]) && !has(&["dots", "oval"]) {
        return ShapeStandIn::Round(0.5);
    }
    if has(&["ultra-soft", "ultra soft", "ultrasoft"]) {
        return ShapeStandIn::Round(0.0);
    }
    if has(&["soft", "air", "blur", "glow"]) || says(&["point"]) {
        return ShapeStandIn::Round(0.15);
    }
    if has(&["oval", "flat", "chisel", "square brush"]) {
        return ShapeStandIn::Builtin(NARROW_ELLIPSE_TIP_ASSET);
    }
    if has(&["bristle", "fan", "hair", "fur", "dry", "streak", "scrape", "hatch", "line", "stripe"]) {
        return ShapeStandIn::Builtin(BRISTLE_LINES_TIP_ASSET);
    }
    if has(&["splat", "flick", "spatter", "drip", "spray", "mist", "aero", "speckle"]) {
        return ShapeStandIn::Builtin(SPLATTER_TIP_ASSET);
    }
    if has(&["dots", "stipple", "star", "sparkle", "glint", "flare", "twinkle"]) {
        return ShapeStandIn::Builtin(SCATTERED_DOTS_TIP_ASSET);
    }
    if has(&["leaf", "foliage", "tree", "grass", "reed", "flower", "petal", "blossom"]) {
        return ShapeStandIn::Builtin(LEAF_TIP_ASSET);
    }
    if has(&["water", "wash", "stain", "bleed", "blot", "blob", "cloud", "fog", "smoke"]) {
        return ShapeStandIn::Builtin(WATERCOLOR_TIP_TEXTURE_ASSET);
    }
    ShapeStandIn::Builtin(ROUGH_BLOB_TIP_ASSET)
}

fn grain_stand_in(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    if n.contains("blank") {
        return None;
    }
    let table: &[(&[&str], &'static str)] = &[
        (&["oil-canvas", "wash", "water", "wet"], "cold_press"),
        (&["canvas"], "canvas"),
        (&["linen"], "linen"),
        (&["weave", "burlap", "cloth", "fabric", "denim", "twill"], "burlap"),
        (&["wood", "bark", "artery-ocean", "ripple"], "weathered_wood"),
        (&["asphalt"], "asphalt"),
        (&["concrete", "stone", "rock", "wall", "brick"], "concrete"),
        (&["sand", "grit", "noise", "static"], "sand"),
        (&["crumple", "crease", "fold"], "crumpled_paper"),
        (&["crackle", "crack", "cell", "organic", "scale", "leather", "skin"], "cracked_earth"),
        (&["charcoal", "willow", "chalk", "pastel"], "sanded_pastel"),
        (&["dry", "rough", "coarse", "corse", "grunge", "dirt", "dust", "dirty"], "rough"),
        (&["washi"], "washi"),
        (&["fibre", "fiber", "hair", "straw", "papyrus"], "papyrus"),
        (&["leaf"], "leaf"),
        (&["hatch", "scratch", "diagonal", "grid", "graph"], "gesso_across"),
        (&["stipple", "halftone", "dot", "spray"], "coarse_sanded"),
        (&["paper", "cardboard", "recycled"], "drawing_paper"),
    ];
    Some(
        table
            .iter()
            .find(|(words, _)| words.iter().any(|w| n.contains(w)))
            .map_or("drawing_paper", |&(_, id)| id),
    )
}

fn decode_procreate_gray(bytes: &[u8], invert: bool, cancelled: &AtomicBool) -> Option<(u32, u32, Vec<u8>)> {
    let limits = DecodeLimits { source_bytes: MAX_IMAGE_BYTES, codec_bytes: 64 << 20, dimension: 8192 };
    let source = read_photo_detailed_with_cancel(Cursor::new(bytes), limits, cancelled).ok()?.source;
    let [w, h] = source.extent;
    if w == 0 || h == 0 || source.interpretation.channels == SourceChannels::Cmyk {
        return None;
    }
    let ch = source.interpretation.channels;
    let nch = ch.count();
    let depth = source.interpretation.depth;
    let mut rows = source.rows();
    let mut buf = vec![0u8; source.row_bytes()];
    let mut out = Vec::with_capacity((w as usize).checked_mul(h as usize)?);
    for y in 0..h {
        rows.read(y, &mut buf).ok()?;
        let sample = |i: usize| -> f32 {
            match depth {
                SampleDepth::U8 => buf.get(i).copied().unwrap_or(0) as f32 / 255.0,
                SampleDepth::U16 => buf
                    .get(i * 2..i * 2 + 2)
                    .and_then(|s| s.try_into().ok())
                    .map_or(0.0, |b| u16::from_le_bytes(b) as f32 / 65535.0),
                SampleDepth::F16 => buf
                    .get(i * 2..i * 2 + 2)
                    .and_then(|s| s.try_into().ok())
                    .map_or(0.0, |b| {
                        let bits = u16::from_le_bytes(b);
                        let exp = (bits >> 10) & 0x1F;
                        let mant = bits & 0x03FF;
                        let sign = if (bits & 0x8000) != 0 { -1.0 } else { 1.0 };
                        let v = if exp == 0 {
                            sign * (f32::from(mant) / 1024.0) * 2.0f32.powi(-14)
                        } else if exp == 31 {
                            0.0
                        } else {
                            sign * (1.0 + f32::from(mant) / 1024.0) * 2.0f32.powi(i32::from(exp) - 15)
                        };
                        v.clamp(0.0, 1.0)
                    }),
                SampleDepth::F32 => buf
                    .get(i * 4..i * 4 + 4)
                    .and_then(|s| s.try_into().ok())
                    .map_or(0.0, f32::from_le_bytes)
                    .clamp(0.0, 1.0),
            }
        };
        for x in 0..w as usize {
            let base = x * nch;
            let lum = match ch {
                SourceChannels::Gray => sample(base),
                SourceChannels::GrayAlpha => sample(base) * sample(base + 1),
                SourceChannels::Rgb => 0.2126 * sample(base) + 0.7152 * sample(base + 1) + 0.0722 * sample(base + 2),
                SourceChannels::Rgba => {
                    (0.2126 * sample(base) + 0.7152 * sample(base + 1) + 0.0722 * sample(base + 2)) * sample(base + 3)
                }
                SourceChannels::Cmyk => return None,
            };
            let mut byte = (lum.clamp(0.0, 1.0) * 255.0).round() as u8;
            if invert {
                byte = 255 - byte;
            }
            out.push(byte);
        }
    }
    Some((w, h, out))
}

enum ZipReadError {
    MemoryBudget,
    Damaged,
}

enum BrushEntryError {
    MemoryBudget,
    TooManyAssets,
    UnsupportedVersion,
    Damaged,
}

impl From<ArchiveError> for BrushEntryError {
    fn from(err: ArchiveError) -> Self {
        match err {
            ArchiveError::UnsupportedVersion => Self::UnsupportedVersion,
            ArchiveError::Malformed | ArchiveError::LimitExceeded => Self::Damaged,
        }
    }
}

fn read_zip_member<R: Read + Seek>(
    zip: &LooseZip,
    input: &mut R,
    name: &str,
    entry_limit: usize,
    budget: &mut BrushJobBudget,
) -> Result<Option<(usize, Vec<u8>)>, ZipReadError> {
    let Some(idx) = zip.entry_index(name) else {
        return Ok(None);
    };
    let Some(entry) = zip.entry(idx) else {
        return Ok(None);
    };
    if entry.length > entry_limit as u64 || entry.compressed_length > entry_limit as u64 {
        return Err(ZipReadError::Damaged);
    }
    budget
        .charge_bytes(entry.length.max(entry.compressed_length))
        .map_err(|_| ZipReadError::MemoryBudget)?;
    let bytes = zip.read_entry(input, idx, entry_limit).map_err(|_| ZipReadError::Damaged)?;
    Ok(Some((idx, bytes)))
}

#[derive(Default)]
struct ProcreateNotes {
    stock_shape: bool,
    stock_grain: bool,
    dual_brush: bool,
    materials: bool,
    wet_approx: bool,
    edges_approx: bool,
    downsampled: bool,
    damaged_image: bool,
    damaged_brushes: usize,
    unsupported_versions: usize,
    truncated: bool,
    budget_truncated: bool,
}

impl ProcreateNotes {
    fn merge(&mut self, other: &Self) {
        self.stock_shape |= other.stock_shape;
        self.stock_grain |= other.stock_grain;
        self.dual_brush |= other.dual_brush;
        self.materials |= other.materials;
        self.wet_approx |= other.wet_approx;
        self.edges_approx |= other.edges_approx;
        self.downsampled |= other.downsampled;
        self.damaged_image |= other.damaged_image;
    }
}

#[derive(Default)]
struct ImageCaches {
    tips: HashMap<(usize, bool), (String, bool)>,
    textures: HashMap<usize, (String, f32)>,
}

#[allow(clippy::too_many_arguments)]
fn import_brush_in<R: Read + Seek>(
    zip: &LooseZip,
    input: &mut R,
    prefix: &str,
    set_ref: Option<PortableSetRef>,
    pack_name: Option<&str>,
    source_name: &str,
    assets: &mut BTreeMap<(BrushAssetKind, String), Vec<u8>>,
    caches: &mut ImageCaches,
    budget: &mut BrushJobBudget,
    cancelled: &AtomicBool,
    flags: &mut ProcreateNotes,
) -> Result<PackBrush, BrushEntryError> {
    let archive_path = format!("{prefix}Brush.archive");
    let Some((_, archive_bytes)) = read_zip_member(zip, input, &archive_path, MAX_PLIST_BYTES, budget)
        .map_err(|e| match e {
            ZipReadError::MemoryBudget => BrushEntryError::MemoryBudget,
            ZipReadError::Damaged => BrushEntryError::Damaged,
        })?
    else {
        return Err(BrushEntryError::Damaged);
    };
    let archive = KeyedArchive::read(&archive_bytes, MAX_PLIST_BYTES)?;
    let root = archive.root().ok_or(BrushEntryError::Damaged)?;
    let f = Fields(root);

    let raw_name = f.text("name").unwrap_or_else(|| "Imported Brush".into());
    let name: String = raw_name.trim().chars().take(MAX_BRUSH_NAME_LEN).collect();
    let name = if name.is_empty() { "Imported Brush".to_owned() } else { name };
    let author = f.text("authorName");

    let mut settings = stamp_brush_base();
    let mut curves = layer_ui::CurveOverrides::new();

    let shape_inverted = f.flag("shapeInverted");
    let shape_bundled = f.text("bundledShapePath");
    let mut analytic_round = false;
    let mut tip = SavedBrushTip::Round;
    let shape_candidates: Vec<String> = match &shape_bundled {
        Some(p) => {
            let file = p.rsplit('/').next().unwrap_or(p);
            vec![format!("{prefix}{p}"), format!("{prefix}{file}"), format!("{prefix}Shape.png")]
        }
        None => vec![format!("{prefix}Shape.png")],
    };
    let embedded_shape = shape_candidates
        .iter()
        .find_map(|cand| zip.entry_index(cand).map(|idx| (idx, cand.clone())));
    if let Some((idx, cand)) = embedded_shape {
        if let Some((asset, ds)) = caches.tips.get(&(idx, shape_inverted)).cloned() {
            flags.downsampled |= ds;
            tip = SavedBrushTip::Image { asset };
        } else {
            match read_zip_member(zip, input, &cand, MAX_IMAGE_BYTES, budget) {
                Ok(Some((_, img_bytes))) => {
                    if let Some((w, h, pixels)) = decode_procreate_gray(&img_bytes, shape_inverted, cancelled) {
                        match store_tip_asset(w, h, &pixels, assets, budget) {
                            Ok((asset, ds)) => {
                                flags.downsampled |= ds;
                                caches.tips.insert((idx, shape_inverted), (asset.clone(), ds));
                                tip = SavedBrushTip::Image { asset };
                            }
                            Err(BrushImportRefusal::MemoryBudget) => return Err(BrushEntryError::MemoryBudget),
                            Err(BrushImportRefusal::TooManyAssets) => return Err(BrushEntryError::TooManyAssets),
                            Err(_) => {
                                flags.damaged_image = true;
                                analytic_round = true;
                            }
                        }
                    } else {
                        flags.damaged_image = true;
                        analytic_round = true;
                    }
                }
                Err(ZipReadError::MemoryBudget) => return Err(BrushEntryError::MemoryBudget),
                Ok(None) | Err(ZipReadError::Damaged) => {
                    flags.damaged_image = true;
                    analytic_round = true;
                }
            }
        }
    } else if let Some(stock) = &shape_bundled {
        flags.stock_shape = true;
        match shape_stand_in(stock) {
            ShapeStandIn::Round(hardness) => {
                analytic_round = true;
                tip = SavedBrushTip::Round;
                settings.insert("hardness".into(), hardness);
            }
            ShapeStandIn::Builtin(asset) => {
                tip = SavedBrushTip::Image { asset: asset.into() };
            }
        }
    } else {
        analytic_round = true;
    }

    let max_size = f.num("maxSize").unwrap_or(1.0).clamp(0.01, 16.0) as f32;
    let unit = PIXELS_PER_SIZE * if analytic_round { ROUND_TIP_SHARE } else { 1.0 };
    let paint_size = f.num("paintSize").map(|v| v as f32).filter(|v| *v > 0.0);
    let saved_range = match (f.num("minSize"), f.num("maxSize"), f.num("paintSize")) {
        (Some(least), Some(most), Some(t)) if (0.0..=most).contains(&least) && (0.01..=16.0).contains(&most) && (0.0..=1.0).contains(&t) => {
            Some((least as f32, most as f32, t as f32))
        }
        _ => None,
    };
    let size = match saved_range {
        Some((least, most, t)) if least > 0.0 && t < 1.0 || t < 0.01 => unit * (least + (most - least) * t),
        _ => paint_size.map_or(max_size * unit, |s| max_size * unit * s.clamp(0.01, 1.0)),
    }
    .clamp(1.0, 2000.0);
    settings.insert("size".into(), size);

    let raw_spacing = f.num("plotSpacing").map_or(0.1_f32, |v| v as f32);
    let most_units = max_size.min(most_size_for_spacing(raw_spacing));

    let spacing_offset_px = (PROCREATE_SPACING_OFFSET_PX
        + (raw_spacing.max(0.005) - PROCREATE_SPACING_FLOOR as f32).max(0.0) / std::f32::consts::SQRT_2)
        .clamp(0.0, 16.0);
    settings.insert("spacing_offset_px".into(), spacing_offset_px);
    let widens = |v: f64| v > 0.0 && v <= 10.0;
    let spread = (f.num("plotSpacingVersion") == Some(1.0) && f.curve("dynamicsPressurePlotSpacingJitter").is_none())
        .then(|| Some((f.num("plotSpacing")?, f.num("plotSpacingJitter")?, f.num("plotSpacingSpeed")?)))
        .flatten()
        .filter(|&(s, j, k)| (widens(j) && k == 0.0 || j == 0.0 && widens(k)) && s.max(PROCREATE_SPACING_FLOOR) * (1.0 + j + k) <= 10.0);
    if let Some((s, j, k)) = spread {
        let s = s.max(PROCREATE_SPACING_FLOOR);
        if j > 0.0 {
            settings.insert("spacing".into(), (s * (1.0 + j / 2.0)) as f32);
            settings.insert("spacing_jitter".into(), (j / (2.0 + j)) as f32);
        } else {
            settings.insert("spacing".into(), (s * (1.0 + k)) as f32);
            settings.insert("spacing@speed".into(), (k / (1.0 + k)) as f32);
        }
    } else {
        if let Some(sp) = f.num("plotSpacing") {
            settings.insert("spacing".into(), (sp as f32).clamp(PROCREATE_SPACING_FLOOR as f32, 10.0));
        }
        if let Some(sj) = f.num("plotSpacingJitter") {
            let v = (sj as f32 / 10.0).clamp(0.0, 1.0);
            if v > 0.0 {
                settings.insert("spacing_jitter".into(), v);
            }
        }
    }
    let lateral = f.num("plotJitter").map(|v| (v as f32 * PROCREATE_JITTER_SCALE).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS));
    if let Some(j) = lateral && j > 0.0 {
        settings.insert("scatter_across".into(), j);
    }
    let along = f
        .num("plotJitterLongitudinal")
        .map(|v| (v as f32 * PROCREATE_JITTER_SCALE).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS))
        .or(lateral);
    if let Some(j) = along && j > 0.0 {
        settings.insert("scatter_along".into(), j);
    }
    if lateral.is_some_and(|j| j > 0.0) || along.is_some_and(|j| j > 0.0) {
        settings.insert("scatter_radial".into(), 1.0);
        settings.insert("scatter_bias".into(), PROCREATE_JITTER_BIAS);
    }
    let smoothing = ["plotSmoothing", "plotMovingAverageStabilization", "plotFFTSmoothingAmount"]
        .into_iter()
        .filter_map(|key| f.num(key))
        .reduce(f64::max);
    if let Some(smooth) = smoothing {
        settings.insert("smoothing_strength".into(), smooth.clamp(0.0, 1.0) as f32);
    }
    if let Some(ps) = f.num("dynamicsPressureSmoothing").filter(|&v| v > 0.0) {
        settings.insert("pressure_smoothing".into(), ps.clamp(0.0, 1.0) as f32);
    }
    if let Some(falloff) = f.num("dynamicsFalloff").filter(|&v| v > 0.0) {
        let gap = (f64::from(size) * f64::from(settings.get("spacing").copied().unwrap_or(1.0)).max(0.005)).max(0.25);
        let (steps, points) = procreate_fall_off(falloff.min(1.0), gap);
        settings.insert("fade_steps".into(), steps);
        settings.insert("opacity@fade".into(), 1.0);
        curves.insert(BrushCurveKey::Input(PenInput::Fade), CurveChoice::Points(points));
    }

    let roundness = f.num("shapeRoundness").unwrap_or(1.0).clamp(0.02, 1.0) as f32;
    settings.insert("roundness".into(), roundness);
    let shape_turn = match f.num("shapeOrientation").map_or(1, |n| n.round() as i64) {
        2 => PI,
        3 => FRAC_PI_2,
        4 => -FRAC_PI_2,
        _ => 0.0,
    };
    let angle = f.num("shapeAngle").unwrap_or(0.0) as f32 + shape_turn;
    settings.insert("angle".into(), normalize_angle_radians(angle));
    if let Some(sc) = f.num("shapeScatter") {
        let rot_jit = ((sc as f32) * 0.5).clamp(0.0, 1.0);
        if rot_jit > 0.0 {
            settings.insert("rotation_jitter".into(), rot_jit);
        }
    }
    if let Some(cnt) = f.num("shapeCount") {
        let count = ((cnt * 15.0).floor() + 1.0).clamp(1.0, f64::from(MAX_BRUSH_STAMP_COUNT)) as f32;
        if count > 1.0 {
            settings.insert("count".into(), count);
        }
    }
    if let Some(cj) = f.num("shapeCountJitter").filter(|&v| v > 0.0) {
        settings.insert("count_jitter".into(), (cj as f32).clamp(0.0, 1.0));
    }
    if f.flag("shapeFlipXJitter") {
        settings.insert("flip_x".into(), 0.5);
    }
    if f.flag("shapeFlipYJitter") {
        settings.insert("flip_y".into(), 0.5);
    }
    let follow = if f.flag("shapeAzimuth") {
        2.0
    } else if f.num("shapeRotation").is_some_and(|v| v.abs() >= 0.5)
        || f.num("shapeRollMode").is_some_and(|v| v.round() as i64 == 1)
    {
        1.0
    } else if f.flag("shapeRoll") {
        3.0
    } else {
        0.0
    };
    settings.insert("angle_follow".into(), follow);
    if f.flag("shapeRandomise") {
        settings.insert("angle@stroke_random".into(), 1.0);
    }

    let min_op = f.num("minOpacity").unwrap_or(0.0).clamp(0.0, 1.0) as f32;
    let max_op = (f.num("maxOpacity").unwrap_or(1.0) as f32).clamp(min_op.max(0.01), 1.0);
    let glazed_flow = f.num("dynamicsGlazedFlow").unwrap_or(1.0).clamp(0.01, 1.0) as f32;
    let flow_at_full = (min_op + (max_op - min_op) * glazed_flow).clamp(0.01, 1.0).powf(FLOW_POWER);
    let opacity = f
        .num("paintOpacity")
        .filter(|&t| (0.0..1.0).contains(&t))
        .map_or(1.0, |t| ((min_op + (max_op - min_op) * t as f32) / max_op).clamp(0.01, 1.0));
    settings.insert("opacity".into(), opacity);
    settings.insert("flow".into(), flow_at_full);

    let mut switches = (
        f.flag("renderingRecursiveMixing"),
        f.flag("renderingMaxTransfer"),
        f.flag("renderingModulatedTransfer"),
    );
    let mut legacy_no_wet = false;
    match f
        .num("dynamicsRenderType")
        .or_else(|| f.num("dynamicsGlazeType"))
        .map(|t| t.round() as i64)
    {
        Some(kind @ 0..=3) => {
            switches = match kind {
                1 => (false, false, false),
                2 => (false, true, false),
                _ => (true, false, false),
            };
            if kind < 3 {
                legacy_no_wet = true;
            }
        }
        Some(_) => {}
        None => {
            if let Some(glazed) = f.num("dynamicsGlaze").map(|g| g >= 0.5) {
                switches = if glazed { (false, false, false) } else { (true, false, false) };
                if glazed {
                    legacy_no_wet = true;
                }
            }
        }
    }
    let overlap = match switches {
        (false, true, _) => BrushAccumulation::Max,
        (false, false, _) => BrushAccumulation::Flow,
        (true, _, true) => BrushAccumulation::Gradual,
        (true, _, false) => BrushAccumulation::Flow,
    };
    settings.insert("overlap".into(), overlap as u8 as f32);

    if let Some(bm) = ["extendedBlend2", "extendedBlend", "blendMode"]
        .iter()
        .find_map(|k| f.num(k))
        .and_then(|n| procreate_blend_mode(n.round() as i64))
    {
        settings.insert("blend_mode".into(), bm as u8 as f32);
    }
    if f.flag("alphaThreshold") {
        let amt = f.num("alphaThresholdAmount").unwrap_or(0.5).clamp(0.0, 1.0) as f32;
        if amt > 0.0 {
            settings.insert("alpha_threshold".into(), amt);
        }
    }
    if let Some(wet) = f.num("wetEdgesAmount").filter(|&v| v > 0.0) {
        settings.insert("wet_edge".into(), wet.clamp(0.0, 1.0) as f32);
        flags.edges_approx = true;
    }
    if let Some(burnt) = f.num("burntEdgesAmount").filter(|&v| v > 0.0) {
        settings.insert("burnt_edge".into(), burnt.clamp(0.0, 1.0) as f32);
        flags.edges_approx = true;
    }

    let dilution = if legacy_no_wet {
        0.0
    } else {
        f.num("dynamicsMix").unwrap_or(0.0).clamp(0.0, 1.0) as f32
    };
    if dilution > 0.0 {
        let charge = f.num("dynamicsLoad").unwrap_or(0.5).clamp(0.0, 1.0) as f32;
        let attack = f.num("dynamicsPressureMix").unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        let laid = (charge + (1.0 - dilution).powf(DILUTION_POWER)).min(1.0).max(attack);
        let stamps_per_step = layer_render_wgpu::WET_STEP_DIAMETERS / settings.get("spacing").copied().unwrap_or(1.0).max(0.005);
        settings.insert("dilution".into(), (1.0 - laid).powf(1.0 / stamps_per_step.max(1.0)));
        if laid <= 0.0 {
            settings.insert("charge".into(), 0.0);
            settings.insert("attack".into(), 0.0);
        }
        let pull = f
            .num("dynamicsWetAccumulation")
            .or_else(|| f.num("dynamicsSmudgeAccumulation"))
            .unwrap_or(0.5)
            .clamp(0.0, 1.0) as f32;
        settings.insert("pull".into(), pull);
        if f.num("dynamicsMixSoftening").is_some_and(|v| v > 0.0) {
            flags.wet_approx = true;
        }
        if let Some(blur) = f.num("dynamicsBlur").filter(|&v| v > 0.0) {
            settings.insert("blur".into(), (blur as f32).clamp(0.0, 1.0));
        }
        if let Some(wj) = f.num("dynamicsWetnessJitter").filter(|&v| v > 0.0) {
            settings.insert("wetness_jitter".into(), (wj as f32).clamp(0.0, 1.0));
        }
        settings.insert("color_mixing".into(), f32::from(layer_core::ColorMixSpace::Classic as u8));
        if f.num("dynamicsBlurJitter").is_some_and(|v| v > 0.0) {
            flags.wet_approx = true;
        }
    }

    let older_grain = f.num("grainOrientation").is_none()
        && f.num("textureOrientation").is_some()
        && f.num("textureApplication").is_some_and(|v| v.round() as i64 == 1);
    let grain_bundled = f.text("bundledGrainPath");
    let grain_candidates: Vec<String> = match &grain_bundled {
        Some(p) => {
            let file = p.rsplit('/').next().unwrap_or(p);
            vec![format!("{prefix}{p}"), format!("{prefix}{file}"), format!("{prefix}Grain.png")]
        }
        None => vec![format!("{prefix}Grain.png")],
    };
    let embedded_grain = grain_candidates
        .iter()
        .find_map(|cand| zip.entry_index(cand).map(|idx| (idx, cand.clone())));
    let (mut texture, mut reduced): (Option<SavedBrushTexture>, f32) = (None, 1.0);
    if let Some((idx, cand)) = embedded_grain {
        if let Some((asset, ratio)) = caches.textures.get(&idx).cloned() {
            (texture, reduced) = (Some(SavedBrushTexture::Image { asset }), ratio);
        } else {
            match read_zip_member(zip, input, &cand, MAX_IMAGE_BYTES, budget) {
                Ok(Some((_, img_bytes))) => {
                    if let Some((w, h, pixels)) = decode_procreate_gray(&img_bytes, false, cancelled) {
                        match store_texture_asset(w, h, &pixels, assets, budget) {
                            Ok(asset) => {
                                reduced = texture_scale_factor((w, h), paper_extent(w, h));
                                caches.textures.insert(idx, (asset.clone(), reduced));
                                texture = Some(SavedBrushTexture::Image { asset });
                            }
                            Err(BrushImportRefusal::MemoryBudget) => return Err(BrushEntryError::MemoryBudget),
                            Err(BrushImportRefusal::TooManyAssets) => return Err(BrushEntryError::TooManyAssets),
                            Err(_) => flags.damaged_image = true,
                        }
                    } else {
                        flags.damaged_image = true;
                    }
                }
                Err(ZipReadError::MemoryBudget) => return Err(BrushEntryError::MemoryBudget),
                Ok(None) | Err(ZipReadError::Damaged) => flags.damaged_image = true,
            }
        }
    } else if let Some(stock) = &grain_bundled
        && let Some(paper_id) = grain_stand_in(stock)
    {
        flags.stock_grain = true;
        texture = Some(SavedBrushTexture::Image { asset: paper_asset_id(paper_id) });
    }

    if texture.is_some() {
        let depth = f.num("grainDepth").unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        settings.insert("grain_depth".into(), depth);
        let scale = f.num("textureScale").filter(|&v| v > 0.0).map(|v| v as f32);
        if scale.is_some() || reduced != 1.0 {
            settings.insert("grain_scale".into(), (scale.unwrap_or(1.0) * reduced).clamp(0.05, 16.0));
        }
        let placement = match f.num("textureApplication").map(|v| v.round() as i64) {
            Some(1) => GrainPlacement::PerStroke,
            _ => GrainPlacement::Moving,
        };
        settings.insert("grain_placement".into(), placement as u8 as f32);
        let moving = placement == GrainPlacement::Moving;
        if f.num("textureApplication") == Some(0.0)
            && f.num("grainDepth") == Some(1.0)
            && f.num("grainDepthMinimum") == Some(0.0)
            && f.num("textureDepthTilt") == Some(0.0)
            && f.curve("dynamicsPressureGrainDepthCurve").is_none()
            && let Some(jitter) = f.num("grainDepthJitter").filter(|v| *v > 0.0 && *v <= 1.0)
        {
            settings.insert("grain_depth@random".into(), jitter as f32);
        }
        let follows_size = (f.num("textureApplication") == Some(0.0) && depth > 0.0 && f.curve("dynamicsPressureGrainZoomCurve").is_none())
            .then(|| f.num("textureZoom"))
            .flatten()
            .filter(|z| (0.0..=1.0).contains(z));
        if let Some(zoom) = follows_size {
            if zoom < 1.0 {
                settings.insert("grain_grows".into(), (1.0 - zoom) as f32);
            }
        } else if moving && let Some(zoom) = f.num("textureZoom").filter(|&v| v > 0.0) {
            settings.insert("grain_grows".into(), (zoom as f32).clamp(0.0, 1.0));
        }
        let grain_orient = if older_grain {
            match f.num("textureOrientation").map_or(1, |n| n.round() as i64) {
                1 => 3,
                2 => 4,
                3 => 2,
                _ => 1,
            }
        } else {
            ["grainOrientation", "textureOrientation"]
                .iter()
                .find_map(|k| f.num(k))
                .map_or(1, |n| n.round() as i64)
        };
        let grain_turn = match grain_orient {
            2 => PI,
            3 => -FRAC_PI_2,
            4 => FRAC_PI_2,
            _ => 0.0,
        };
        let turns_with_stroke = (f.num("textureApplication") == Some(0.0) && depth > 0.0)
            .then(|| f.num("textureRotation"))
            .flatten()
            .filter(|v| *v != 0.0 && (-1.0..=1.0).contains(v));
        if let Some(turns) = turns_with_stroke {
            settings.insert("grain_turns".into(), turns as f32);
        }
        let grain_rot = if turns_with_stroke.is_some() { 0.0 } else { f.num("textureRotation").unwrap_or(0.0) as f32 } + grain_turn;
        if grain_rot.abs() > 1e-4 {
            settings.insert("grain_rotation".into(), normalize_angle_radians(grain_rot));
        }
        if f.flag("textureInverted") && !older_grain {
            settings.insert("grain_invert".into(), 1.0);
        }
        if moving && f.num("textureOffsetJitter").is_none_or(|v| v >= 0.5) {
            settings.insert("grain_new_position".into(), 1.0);
        }
        if let Some(br) = f.num("textureBrightness") {
            settings.insert("grain_brightness".into(), (br as f32).clamp(-1.0, 1.0));
        }
        if let Some(ct) = f.num("textureContrast") {
            settings.insert("grain_contrast".into(), (ct as f32).clamp(-1.0, 1.0));
        }
        if let Some(gm) = ["grainBlendModeExtended", "grainBlendMode"].iter().find_map(|k| f.num(k)) {
            settings.insert("grain_mode".into(), procreate_grain_mode(gm.round() as i64) as u8 as f32);
        }
    }

    for (src, dst) in [
        ("dynamicsJitterHue", "stamp_hue_jitter"),
        ("dynamicsJitterSaturation", "stamp_saturation_jitter"),
        ("jitterSecondary", "stamp_secondary_jitter"),
        ("dynamicsJitterStrokeHue", "stroke_hue_jitter"),
        ("dynamicsJitterStrokeSaturation", "stroke_saturation_jitter"),
        ("jitterStrokeSecondary", "stroke_secondary_jitter"),
        ("dynamicsPressureHue", "stamp_hue_jitter@pressure"),
        ("dynamicsPressureSaturation", "stamp_saturation_jitter@pressure"),
        ("dynamicsPressureBrightness", "stamp_lightness_jitter@pressure"),
        ("dynamicsPressureSecondaryColor", "stamp_secondary_jitter@pressure"),
        ("dynamicsTiltHue", "stamp_hue_jitter@tilt"),
        ("dynamicsTiltSaturation", "stamp_saturation_jitter@tilt"),
        ("dynamicsTiltBrightness", "stamp_lightness_jitter@tilt"),
        ("dynamicsTiltSecondaryColor", "stamp_secondary_jitter@tilt"),
        ("dynamicsRollHue", "stamp_hue_jitter@twist"),
        ("dynamicsRollSaturation", "stamp_saturation_jitter@twist"),
        ("dynamicsRollBrightness", "stamp_lightness_jitter@twist"),
        ("dynamicsRollSecondaryColor", "stamp_secondary_jitter@twist"),
        ("dynamicsPressureSize", "size@pressure"),
        ("dynamicsPressureOpacity", "opacity@pressure"),
        ("dynamicsPressureOpacityTransfer", "flow@pressure"),
        ("dynamicsTiltSize", "size@tilt"),
        ("dynamicsTiltOpacity", "opacity@tilt"),
        ("dynamicsTiltGradation", "tilt_gradation"),
        ("dynamicsRollSize", "size@twist"),
        ("dynamicsRollOpacity", "opacity@twist"),
        ("dynamicsSpeedSize", "size@speed"),
        ("dynamicsSpeedOpacity", "opacity@speed"),
        ("dynamicsJitterSize", "size_jitter"),
        ("dynamicsJitterOpacity", "opacity@random"),
    ] {
        if let Some(v) = f.num(src).filter(|&v| v > 0.0) {
            settings.insert(dst.into(), (v as f32).clamp(0.0, 1.0));
        }
    }
    let lighter_only = |light: &str, dark: &str| (f.num(dark) == Some(0.0)).then(|| f.num(light)).flatten().filter(|v| *v > 0.0 && *v <= 1.0).map(|v| v as f32);
    let either = |light: &str, dark: &str| Some(f.num(light).unwrap_or(0.0).max(f.num(dark).unwrap_or(0.0)).clamp(0.0, 1.0) as f32).filter(|v| *v > 0.0);
    let one_copy = settings.get("count").is_none_or(|&count| count <= 1.0);
    if one_copy && f.curve("dynamicsPressureLightnessJitterCurve").is_none() && let Some(light) = lighter_only("dynamicsJitterLightness", "dynamicsJitterDarkness") {
        settings.insert("stamp_lightness_jitter@random".into(), light);
    } else if let Some(stamp_lit) = either("dynamicsJitterLightness", "dynamicsJitterDarkness") {
        settings.insert("stamp_lightness_jitter".into(), stamp_lit);
    }
    if let Some(light) = lighter_only("dynamicsJitterStrokeLightness", "dynamicsJitterStrokeDarkness") {
        settings.insert("stamp_lightness_jitter@stroke_random".into(), light);
    } else if let Some(stroke_lit) = either("dynamicsJitterStrokeLightness", "dynamicsJitterStrokeDarkness") {
        settings.insert("stroke_lightness_jitter".into(), stroke_lit);
    }
    if let Some(min_r) = f.num("dynamicsPressureShapeRoundnessMinimum") {
        let amt = (1.0 - min_r).clamp(0.0, 1.0) as f32;
        if amt > 0.0 {
            settings.insert("roundness@pressure".into(), amt);
        }
    }
    if let Some(min_r) = f.num("dynamicsTiltShapeRoundnessMinimum") {
        let amt = (1.0 - min_r).clamp(0.0, 1.0) as f32;
        if amt > 0.0 {
            settings.insert("roundness@tilt".into(), amt);
        }
    }

    let shaped = |curve: &str| f.curve(curve).and_then(|p| normalize_capy_curve(&p)).filter(|points| !layer_ui::same_curve_points(points, &LINEAR_CURVE));
    let overall = shaped("dynamicsPressureOverall");
    let flow_graph = settings
        .get("flow@pressure")
        .is_some_and(|amount| *amount > 0.0)
        .then_some(("flow@pressure", "dynamicsPressureTransferModulationCurve"));
    let own_curves: Vec<_> = [("size@pressure", "dynamicsPressureSizeCurve"), ("opacity@pressure", "dynamicsPressureOpacityCurve")].into_iter().chain(flow_graph).collect();
    let mut responses: Vec<(&'static str, Vec<[f32; 2]>)> = settings.iter()
        .filter(|&(key, &amount)| amount > 0.0 && key.ends_with("@pressure"))
        .filter_map(|(key, _)| match layer_ui::BrushCurveKey::parse(key)? { layer_ui::BrushCurveKey::Setting(key) => Some(key), _ => None })
        .map(|key| {
            let own = own_curves.iter().find(|(own, _)| *own == key).and_then(|(_, curve)| shaped(curve));
            let combined = compose_curves(own.as_deref(), overall.as_deref());
            (key, combined.unwrap_or_else(|| LINEAR_CURVE.to_vec()))
        })
        .collect();
    let p_op = f.num("dynamicsPressureOpacity").unwrap_or(0.0) as f32;
    if (max_op - min_op).abs() < 1e-4 {
        settings.remove("opacity@pressure");
        responses.retain(|(k, _)| *k != "opacity@pressure");
    } else if p_op.abs() > 1e-4 {
        let own_op = shaped("dynamicsPressureOpacityCurve");
        let op_base = compose_curves(own_op.as_deref(), overall.as_deref());
        let pts: Vec<[f32; 2]> = (0..=COMPOSED_CURVE_STEPS)
            .map(|k| {
                let p = k as f32 / COMPOSED_CURVE_STEPS as f32;
                let c = op_base.as_deref().map_or(p, |pts| layer_core::curve_value(pts, p));
                let p_alpha = if p_op >= 0.0 {
                    (1.0 - p_op * (1.0 - c)).clamp(0.0, 1.0)
                } else {
                    (1.0 + p_op * c).clamp(0.0, 1.0)
                };
                let ranged = (min_op + (max_op - min_op) * glazed_flow * p_alpha).clamp(0.01, 1.0);
                let ratio = (ranged.powf(FLOW_POWER) / flow_at_full.max(1e-5)).clamp(0.0, 1.0);
                [p, ratio]
            })
            .collect();
        settings.insert("opacity@pressure".into(), 1.0);
        responses.retain(|(k, _)| *k != "opacity@pressure");
        responses.push(("opacity@pressure", pts));
    }
    let shared = overall.or_else(|| responses.iter().find(|(key, _)| *key == "size@pressure").map(|(_, size)| size.clone())
        .filter(|size| responses.iter().all(|(_, points)| layer_ui::same_curve_points(points, size))));
    curves.extend(input_curves(PenInput::Pressure, Some(shared.as_deref().unwrap_or(&LINEAR_CURVE)), responses.iter().map(|(key, points)| (*key, points.as_slice()))));
    let speed_keys: Vec<&'static str> = ["size@speed", "opacity@speed", "spacing@speed"].into_iter().filter(|key| settings.contains_key(*key)).collect();
    if !speed_keys.is_empty() {
        let (slower, wider) = (procreate_speed_curve(|fast| 1.0 - fast), procreate_speed_curve(|fast| fast));
        let speed_op = f.num("dynamicsSpeedOpacity").unwrap_or(0.0).clamp(0.0, 1.0) as f32;
        let eased_op = (speed_op > 0.0).then(|| {
            settings.insert("opacity@speed".into(), 1.0);
            procreate_speed_curve(|fast| {
                let ranged = (min_op + (max_op - min_op) * glazed_flow * (1.0 - speed_op * fast).clamp(0.0, 1.0)).clamp(0.01, 1.0);
                (ranged.powf(FLOW_POWER) / flow_at_full.max(1e-5)).clamp(0.0, 1.0)
            })
        });
        let shared = if speed_keys.iter().all(|key| *key == "spacing@speed") {
            wider.as_slice()
        } else if speed_keys.iter().all(|key| *key == "opacity@speed")
            && let Some(eased) = eased_op.as_deref()
        {
            eased
        } else {
            slower.as_slice()
        };
        curves.extend(input_curves(PenInput::Speed, Some(shared),
            speed_keys.iter().map(|&key| {
                let pts = if key == "spacing@speed" {
                    wider.as_slice()
                } else if key == "opacity@speed" && let Some(eased) = eased_op.as_deref() {
                    eased
                } else {
                    slower.as_slice()
                };
                (key, pts)
            })));
    }
    let tilt_angle = |key: &str| f.num(key).or_else(|| f.num("dynamicsTiltAngle")).unwrap_or(0.0) as f32;
    if let Some(growth) = settings.get("size@tilt").copied() {
        let base = settings.get("size").copied().unwrap_or(1.0);
        let leaned = (base + growth * unit * procreate_tilt_reach(1.0, tilt_angle("sizeTiltAngle"))).min(base.max(unit));
        if leaned > base {
            settings.insert("size".into(), leaned);
            settings.insert("size@tilt".into(), 1.0 - base / leaned);
        } else {
            settings.remove("size@tilt");
        }
    }
    if settings.keys().any(|key| key.ends_with("@tilt")) {
        let size_angle = tilt_angle("sizeTiltAngle");
        let widest = procreate_tilt_reach(1.0, size_angle).max(f32::EPSILON);
        let own = [
            ("size@tilt", procreate_tilt_curve(size_angle, |reach| reach / widest)),
            ("opacity@tilt", procreate_tilt_curve(tilt_angle("opacityTiltAngle"), |reach| 1.0 - reach.sqrt())),
            ("roundness@tilt", procreate_tilt_curve(tilt_angle("shapeRoundnessTiltAngle"), |reach| 1.0 - reach)),
        ];
        let shared = procreate_tilt_curve(tilt_angle("dynamicsTiltAngle"), |reach| reach);
        curves.extend(input_curves(PenInput::Tilt, Some(shared.as_slice()),
            own.iter().filter(|(key, _)| settings.contains_key(*key)).map(|(key, points)| (*key, points.as_slice()))));
    }

    let least = f.num("minSize").map_or(0.0, |v| v as f32).clamp(0.0, most_units) * unit;
    let small = if most_units < SMALL_PREVIEW_UNITS { (0.1 - most_units.min(0.08)) * 9.5 } else { 0.0 };
    let speed_size = 0.3 * f.num("dynamicsSpeedSize").unwrap_or(0.0).abs() as f32;
    let share = (speed_size + small + f.num("previewSize").unwrap_or(0.3) as f32 / (most_units / 2.0).max(1.0)).clamp(0.0, 1.0);
    let upright = 1.0 - settings.get("size@tilt").copied().unwrap_or(0.0);
    let canvas_scale = layer_ui::PREVIEW_CANVAS[1] as f32 / layer_ui::PROCREATE_PREVIEW_CANVAS[1];
    let preview = layer_ui::BrushPreview {
        size: (least + (most_units * unit - least) * share) * canvas_scale / upright.max(0.01),
        pressure_min: f.num("previewPressureMinimum").unwrap_or(0.0) as f32,
        pressure_scale: f.num("previewPressureScale").unwrap_or(1.0) as f32,
        tilt_angle: f.flag("previewTiltEnabled").then(|| f.num("previewTiltAngleOffset").unwrap_or(0.0) as f32),
        wet_mix: f.num("previewWetMixEnabled").is_none_or(|v| v >= 0.5),
    };
    settings.extend(preview.clamped().settings().map(|(key, value)| (key.to_owned(), value)));

    let taper_start = f
        .num("pencilTaperStartLength")
        .or_else(|| f.num("taperStartLength"))
        .unwrap_or(0.0)
        .clamp(0.0, f64::from(BrushTaper::MAX_PROPORTIONAL_SHARE)) as f32;
    let taper_end = f
        .num("pencilTaperEndLength")
        .or_else(|| f.num("taperEndLength"))
        .unwrap_or(0.0)
        .clamp(0.0, f64::from(BrushTaper::MAX_PROPORTIONAL_SHARE)) as f32;
    let taper_size = f
        .num("pencilTaperSize")
        .or_else(|| f.num("taperSize"))
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;
    if (taper_start > 0.0 || taper_end > 0.0) && taper_size > 0.0 {
        settings.insert("taper".into(), TaperMode::Proportional as u8 as f32);
        settings.insert("taper_start_share".into(), taper_start);
        settings.insert("taper_end_share".into(), taper_end);
        settings.insert("taper_pointiness".into(), taper_size);
    } else if ["pencilTaper", "taper"].into_iter().all(|prefix| {
        let field = |name: &str| f.num(&format!("{prefix}{name}")).filter(|v| (0.0..=1.0).contains(v));
        match ["Size", "Opacity", "StartLength", "EndLength"].map(field) {
            [Some(size), Some(_), Some(start), Some(end)] => size == 0.0 || start == 0.0 && end == 0.0,
            _ => false,
        }
    }) {
        settings.insert("taper".into(), TaperMode::Off as u8 as f32);
    }

    if zip.entry_index(&format!("{prefix}Sub01/Brush.archive")).is_some() {
        flags.dual_brush = true;
    }
    if zip.entry_index(&format!("{prefix}Metallic.png")).is_some()
        || zip.entry_index(&format!("{prefix}Roughness.png")).is_some()
        || f.text("bundledMetallicPath").is_some()
        || f.text("bundledRoughnessPath").is_some()
        || f.num("metallicAmount").is_some_and(|v| v > 0.01)
    {
        flags.materials = true;
    }

    let meta = BrushMeta {
        maker: author,
        pack: pack_name.map(str::to_owned),
        original_name: Some(name.clone()),
        source_file: Some(source_name.to_owned()),
        source_uid: None,
    };

    let brush = PackBrush {
        uid: PortableId::random(),
        base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
        name,
        set: set_ref,
        settings,
        colors: BTreeMap::new(),
        curves,
        tip: Some(tip),
        second_tip: None,
        texture,
        brush_type: None,
        meta: Some(meta),
    };
    brush.validate_authored().map_err(|_| BrushEntryError::Damaged)?;
    Ok(brush)
}

pub fn read_procreate<R: Read + Seek>(
    input: &mut R,
    source_name: &str,
    budget: &mut BrushJobBudget,
    cancelled: &AtomicBool,
) -> Result<ReadBrushArchive, BrushImportRefusal> {
    check_cancelled(cancelled)?;
    budget.charge_file()?;
    let file_len = input.seek(SeekFrom::End(0)).map_err(|_| BrushImportRefusal::Unreadable)?;
    if file_len > budget.max_bytes {
        return Err(BrushImportRefusal::MemoryBudget);
    }
    let zip = LooseZip::read(input, MAX_ZIP_ENTRIES, MAX_ZIP_DIR_BYTES).map_err(|_| BrushImportRefusal::DamagedFile)?;

    let stem = std::path::Path::new(source_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Imported");

    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    let mut assets: BTreeMap<(BrushAssetKind, String), Vec<u8>> = BTreeMap::new();
    let mut caches = ImageCaches::default();
    let mut flags = ProcreateNotes::default();

    let set_plist = read_zip_member(&zip, input, "brushset.plist", MAX_SET_PLIST_BYTES, budget).map_err(|e| match e {
        ZipReadError::MemoryBudget => BrushImportRefusal::MemoryBudget,
        ZipReadError::Damaged => BrushImportRefusal::DamagedFile,
    })?;
    if let Some((_, plist_bytes)) = set_plist {
        let (set_name_opt, raw_folders, plist_capped) =
            parse_brushset_plist(&plist_bytes).ok_or(BrushImportRefusal::DamagedFile)?;
        flags.truncated |= plist_capped;
        let set_name: String = set_name_opt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(stem)
            .chars()
            .take(SET_NAME_LIMIT)
            .collect();
        manifest.name = Some(set_name.clone());
        let set_uid = PortableId::random();
        manifest.sets.push(PackSet { uid: set_uid, tool: Tool::Brush, name: set_name.clone(), origin: None });
        let set_ref = Some(PortableSetRef::Own(set_uid));

        let mut seen_folders = HashSet::new();
        let mut folders = Vec::new();
        for folder in raw_folders {
            if !valid_folder_name(&folder) || !seen_folders.insert(folder.clone()) {
                continue;
            }
            if folders.len() >= MAX_BRUSHES_PER_FILE {
                flags.truncated = true;
                break;
            }
            folders.push(folder);
        }

        for folder in folders {
            check_cancelled(cancelled)?;
            if budget.used_bytes >= budget.max_bytes {
                if manifest.brushes.is_empty() {
                    return Err(BrushImportRefusal::MemoryBudget);
                }
                flags.budget_truncated = true;
                break;
            }
            let prefix = format!("{folder}/");
            let mut entry_flags = ProcreateNotes::default();
            match import_brush_in(
                &zip,
                input,
                &prefix,
                set_ref,
                Some(&set_name),
                source_name,
                &mut assets,
                &mut caches,
                budget,
                cancelled,
                &mut entry_flags,
            ) {
                Ok(brush) => {
                    budget.charge_brushes(1)?;
                    flags.merge(&entry_flags);
                    manifest.brushes.push(brush);
                }
                Err(BrushEntryError::MemoryBudget) => {
                    if manifest.brushes.is_empty() {
                        return Err(BrushImportRefusal::MemoryBudget);
                    }
                    flags.budget_truncated = true;
                    break;
                }
                Err(BrushEntryError::TooManyAssets) => {
                    return Err(BrushImportRefusal::TooManyAssets);
                }
                Err(BrushEntryError::UnsupportedVersion) => {
                    flags.unsupported_versions += 1;
                }
                Err(BrushEntryError::Damaged) => {
                    flags.damaged_brushes += 1;
                }
            }
        }
    } else if zip.entry_index("Brush.archive").is_some() {
        manifest.name = Some(stem.chars().take(SET_NAME_LIMIT).collect());
        let mut entry_flags = ProcreateNotes::default();
        match import_brush_in(
            &zip,
            input,
            "",
            None,
            None,
            source_name,
            &mut assets,
            &mut caches,
            budget,
            cancelled,
            &mut entry_flags,
        ) {
            Ok(brush) => {
                budget.charge_brushes(1)?;
                flags.merge(&entry_flags);
                manifest.brushes.push(brush);
            }
            Err(BrushEntryError::MemoryBudget) => {
                return Err(BrushImportRefusal::MemoryBudget);
            }
            Err(BrushEntryError::TooManyAssets) => {
                return Err(BrushImportRefusal::TooManyAssets);
            }
            Err(BrushEntryError::UnsupportedVersion) => {
                return Err(BrushImportRefusal::UnsupportedVersion);
            }
            Err(BrushEntryError::Damaged) => {
                return Err(BrushImportRefusal::DamagedFile);
            }
        }
    } else {
        return Err(BrushImportRefusal::NoImportableBrushes);
    }

    if manifest.brushes.is_empty() {
        if flags.unsupported_versions > 0 && flags.damaged_brushes == 0 {
            return Err(BrushImportRefusal::UnsupportedVersion);
        }
        return Err(BrushImportRefusal::NoImportableBrushes);
    }

    let mut notes = Vec::new();
    if flags.damaged_brushes > 0 {
        push_note(&mut notes, BrushImportNote::ProcreateDamagedBrushes { count: flags.damaged_brushes });
    }
    if flags.unsupported_versions > 0 {
        push_note(&mut notes, BrushImportNote::ProcreateUnsupportedVersions { count: flags.unsupported_versions });
    }
    if flags.stock_shape || flags.stock_grain {
        push_note(&mut notes, BrushImportNote::ProcreateStockAssetsReplaced);
    }
    if flags.damaged_image {
        push_note(&mut notes, BrushImportNote::ProcreateDamagedImages);
    }
    if flags.dual_brush {
        push_note(&mut notes, BrushImportNote::ProcreateDualBrushFirstOnly);
    }
    if flags.materials {
        push_note(&mut notes, BrushImportNote::ProcreateMaterialsLeftOut);
    }
    if flags.wet_approx {
        push_note(&mut notes, BrushImportNote::ProcreateWetMixApproximate);
    }
    if flags.edges_approx {
        push_note(&mut notes, BrushImportNote::ProcreateEdgesLeftOut);
    }
    if flags.downsampled {
        push_note(&mut notes, BrushImportNote::TipsScaledDown);
    }
    if flags.budget_truncated {
        push_note(&mut notes, BrushImportNote::ProcreateMemoryBudgetPartial { count: manifest.brushes.len() });
    } else if flags.truncated {
        push_note(&mut notes, BrushImportNote::ProcreateBrushLimit { limit: MAX_BRUSHES_PER_FILE });
    }

    finalize_pack(&mut manifest, &assets);
    let required = manifest.required_assets();
    assets.retain(|k, _| required.contains(k));
    manifest.validate().map_err(manifest_refusal)?;
    Ok(ReadBrushArchive { manifest, assets, notes })
}
