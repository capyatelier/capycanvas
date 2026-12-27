use super::plist::{ArchiveError, KeyedArchive, Value, read_plist};
use super::values::{self, Values};
use super::{
    Assets, BrushJobBudget, PictureNames, ReadBrushArchive, ReadBrushes, check_cancelled, finish_import,
    imported_brush, normalize_angle_radians, paper_extent, push_note, source, stamp_brush_base, store_square_tip_asset,
    store_texture_asset, texture_scale_factor,
};
use layer_color::photo::{DecodeLimits, read_photo_detailed_with_cancel};
use layer_core::authored::PortableId;
use layer_core::color::SampleDepth;
use layer_core::color::source::SourceChannels;
use layer_core::package::archive::LooseZip;
use layer_core::paper::{DEFAULT_PAPER, paper_asset_id};
use layer_core::recipe::table::MainOnly;
use layer_core::recipe::{Join, Original, Recipe, beside};
use layer_core::tip_masks::MAX_STORED_TIP_SIDE;
use layer_core::{
    AlphaCutoffMode, AmplitudeLaw, AngleLaw, BRISTLE_LINES_TIP_ASSET, BrushAccumulation,
    BrushBlendMode, BrushOptions, CountLaw, CurveEvaluator, DEFAULT_PREVIEW_SIZE,
    DEFAULT_TILT_ANGLE_FRACTION, GrainBlendMode, GrainPlacement, InputFilter,
    LEAF_TIP_ASSET, MAX_BRUSH_SCATTER_DIAMETERS, MAX_NATURAL_CURVE_KNOTS, MIN_GRAIN_SCALE,
    NARROW_ELLIPSE_TIP_ASSET, ROUGH_BLOB_TIP_ASSET, ResponseChannel, SCATTERED_DOTS_TIP_ASSET, SPLATTER_TIP_ASSET,
    StrokePreviewParams, TaperClock, TaperMode, TiltGate, TiltGateChannel, ToolSliderPair, ToolSlot,
    WATERCOLOR_TIP_TEXTURE_ASSET, decode_scatter_diameters, decode_spacing, is_diagonal_raw,
    normalize_natural_knots, parse_curve_point, resolve_size_bounds_px, slider_diameter_px,
    tip_unit_px,
};
use layer_ui::brush_library::{BrushMeta, SET_NAME_LIMIT};
use layer_ui::brush_pack::{
    BrushArchiveKind, BrushArchiveManifest, BrushImportNote, BrushImportRefusal, MAX_BRUSH_JOB_BRUSHES, PackBrush,
    PackSet, PortableSetRef,
};
use layer_ui::paper_library::sha256_hex;
use layer_ui::{BrushCurveKey, CurveChoice, CurveOverrides, SavedBrushTexture, SavedBrushTip, Tool};
use serde_json::Value as Json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f32::consts::{FRAC_PI_2, PI};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::sync::atomic::AtomicBool;

const MAX_ZIP_ENTRIES: usize = MAX_BRUSH_JOB_BRUSHES * 4;
const MAX_ZIP_DIR_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PLIST_BYTES: usize = 4 * 1024 * 1024;
const MAX_SET_PLIST_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_GRAIN_SIDE: u32 = 2048;
const CAPPED_GRAIN_SIDE: u32 = 1024;
const MAX_LARGE_GRAIN_BYTES: u64 = 64 * 1024 * 1024;
const MAX_BRUSH_NAME_LEN: usize = 120;
const PROCREATE_JITTER_BIAS: f32 = 0.5;

type ImageCache = HashMap<(String, bool, bool, u32), (u32, u32, u32, String)>;
type EmbeddedMember = (String, String, Option<Vec<u8>>);

fn sat_f32(v: f64) -> f32 {
    v.clamp(0.0, 1.0) as f32
}

fn signed_f32(v: f64) -> f32 {
    v.clamp(-1.0, 1.0) as f32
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

fn parse_brushset_plist(bytes: &[u8]) -> Option<(Option<String>, Vec<String>)> {
    let cap = MAX_BRUSH_JOB_BRUSHES.saturating_mul(4);
    if bytes.starts_with(b"bplist") {
        let root = read_plist(bytes, MAX_SET_PLIST_BYTES).ok()?;
        let name = root.get("name").and_then(Value::as_str).map(str::to_owned);
        let arr = root.get("brushes")?.as_array()?;
        let mut folders = Vec::with_capacity(arr.len().min(cap));
        for v in arr {
            if let Some(s) = v.as_str() {
                if folders.len() >= cap {
                    break;
                }
                folders.push(s.to_owned());
            }
        }
        return Some((name, folders));
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let name = text
        .split_once("<key>name</key>")
        .and_then(|(_, rest)| xml_next_tag_body(rest, "<string>", "</string>"))
        .map(|(v, _)| unescape_xml(v));
    let (_, after_brushes) = text.split_once("<key>brushes</key>")?;
    let (array_body, _) = xml_next_tag_body(after_brushes, "<array>", "</array>")?;
    let mut folders = Vec::new();
    let mut rest = array_body;
    while let Some((_, after)) = rest.split_once("<string>") {
        let Some((val, tail)) = after.split_once("</string>") else {
            break;
        };
        if folders.len() >= cap {
            break;
        }
        folders.push(unescape_xml(val));
        rest = tail;
    }
    Some((name, folders))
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

fn number_in(values: &Values, key: &str) -> Option<f64> {
    match values.get(key)? {
        Json::Bool(on) => Some(f64::from(u8::from(*on))),
        value => value.as_f64(),
    }
}

fn text_in(values: &Values, key: &str) -> Option<String> {
    values.get(key)?.as_str().filter(|text| !text.is_empty()).map(str::to_owned)
}

fn raw_graph(values: &Values, key: &str) -> Option<Vec<[f32; 2]>> {
    let points: Vec<_> = values.get(key)?.get("points")?.as_array()?.iter().filter_map(|point| parse_curve_point(point.as_str()?)).collect();
    (points.len() >= 2).then_some(points)
}

const PROCREATE_PRESSURE_GRAPHS: [(&str, ResponseChannel); ResponseChannel::COUNT] = {
    use ResponseChannel::*;
    [
        ("dynamicsPressureOverall", PressureOverall), ("dynamicsPressureSizeCurve", PressureSize),
        ("dynamicsPressureOpacityCurve", PressureOpacity),
        ("dynamicsPressurePlotJitterCurve", PlotJitter), ("dynamicsPressurePlotJitterLongitudinalCurve", PlotJitterLongitudinal),
        ("dynamicsPressureStampCountCurve", StampCount), ("dynamicsPressureStampCountJitterCurve", StampCountJitter),
        ("dynamicsPressureSizeJitterCurve", SizeJitter), ("dynamicsPressureOpacityJitterCurve", OpacityJitter),
        ("dynamicsPressureShapeScatterCurve", ShapeScatter), ("dynamicsPressureShapeRoundessVerticalJitterCurve", ShapeRoundnessVerticalJitter),
        ("dynamicsPressureShapeRoundessHorizontalJitterCurve", ShapeRoundnessHorizontalJitter), ("dynamicsPressureGrainMovementCurve", GrainMovement),
        ("dynamicsPressureGrainScaleCurve", GrainScale), ("dynamicsPressureGrainZoomCurve", GrainZoom),
        ("dynamicsPressureGrainDepthCurve", GrainDepth), ("dynamicsPressureGrainDepthJitterCurve", GrainDepthJitter),
        ("dynamicsPressureGradeCurve", Grade), ("dynamicsPressureBlurCurve", Blur),
        ("dynamicsPressureBlurJitterCurve", BlurJitter), ("dynamicsPressureWetnessCurve", Wetness),
        ("dynamicsPressureHueCurve", Hue), ("dynamicsPressureSaturationCurve", Saturation),
        ("dynamicsPressureBrightnessCurve", Brightness), ("dynamicsPressureSecondaryColorCurve", SecondaryColor),
        ("dynamicsPressureHueJitterCurve", HueJitter), ("dynamicsPressureSaturationJitterCurve", SaturationJitter),
        ("dynamicsPressureLightnessJitterCurve", LightnessJitter), ("dynamicsPressureDarknessJitterCurve", DarknessJitter),
        ("dynamicsPressureSecondaryColorJitterCurve", SecondaryColorJitter), ("dynamicsPressureTransferModulationCurve", TransferModulation),
        ("dynamicsPressureBleedCurve", Bleed), ("dynamicsPressureShapeRoundnessCurve", ShapeRoundness),
        ("dynamicsPressureDilutionCurve", Dilution), ("dynamicsPressureCharge", Charge),
        ("dynamicsPressureAttackCurve", Attack), ("dynamicsPressureWetPullCurve", WetPull),
        ("dynamicsPressureSmudgePullCurve", SmudgePull), ("dynamicsPressurePlotSpacingJitter", PlotSpacingJitter),
    ]
};

fn load_responses(
    values: &Values, inherit_longitudinal: bool, curves: &mut CurveOverrides,
) -> Result<(), BrushEntryError> {
    for (idx, (key, channel)) in PROCREATE_PRESSURE_GRAPHS.into_iter().enumerate() {
        let Some(raw) = raw_graph(values, key) else { continue; };
        if idx < 3 && is_diagonal_raw(&raw) { continue; }
        let knots = normalize_natural_knots(&raw);
        if knots.len() > MAX_NATURAL_CURVE_KNOTS { return Err(BrushEntryError::Damaged); }
        curves.insert(BrushCurveKey::from_response_channel(channel), CurveChoice::Points(knots));
    }
    let long_key = BrushCurveKey::from_response_channel(ResponseChannel::PlotJitterLongitudinal);
    if inherit_longitudinal && !curves.contains_key(&long_key)
        && let Some(lateral) = curves.get(&BrushCurveKey::from_response_channel(ResponseChannel::PlotJitter)).cloned()
    { curves.insert(long_key, lateral); }
    Ok(())
}

const PROCREATE_BRUSH_BLENDS: [(i64, BrushBlendMode); 28] = {
    use BrushBlendMode::*;
    [
        (0, Normal), (1, Multiply), (2, Screen), (3, Add), (4, Lighten), (5, Exclusion), (6, Difference),
        (7, Subtract), (8, LinearBurn), (9, ColorDodge), (10, ColorBurn), (11, Overlay), (12, HardLight),
        (13, Color), (14, Luminosity), (15, Hue), (16, Saturation), (17, SoftLight), (18, Behind), (19, Shade),
        (20, HardMix), (21, VividLight), (22, LinearLight), (23, PinLight), (24, LighterColor), (25, DarkerColor),
        (26, Divide), (34, Darken),
    ]
};

const PROCREATE_GRAIN_BLENDS: [(i64, GrainBlendMode); 29] = {
    use GrainBlendMode::*;
    [
        (0, Normal), (1, Multiply), (2, Screen), (3, LinearDodge), (4, Lighten), (5, Exclusion),
        (6, Difference), (7, Subtract), (8, LinearBurn), (9, Dodge), (10, Burn), (11, Overlay),
        (12, HardLight), (13, PassThrough), (14, PassThrough), (15, PassThrough), (16, PassThrough),
        (17, SoftLight), (19, Darken), (20, HardMix), (21, VividLight), (22, LinearLight),
        (23, PinLight), (24, PassThrough), (25, PassThrough), (26, Divide), (27, Height),
        (28, LinearHeight), (34, Darken),
    ]
};

const fn joins(darken: i64) -> [(i64, Join); 12] {
    use Join::*;
    [
        (0, Normal), (1, Multiply), (darken, Darken), (4, Lighten), (8, LinearBurn), (10, ColorBurn),
        (9, ColorDodge), (11, Overlay), (20, HardMix), (6, Difference), (26, Divide), (28, Wash),
    ]
}

const EXTENDED_JOINS: [(i64, Join); 12] = joins(34);
const OLDER_JOINS: [(i64, Join); 12] = joins(19);

fn join_in(values: &Values) -> Result<Join, String> {
    let (known, saved) = match number_in(values, "dualBlendModeExtended") {
        Some(saved) => (EXTENDED_JOINS, saved),
        None => (OLDER_JOINS, number_in(values, "dualBlendMode").ok_or("?")?),
    };
    procreate_blend(&known, saved).ok_or_else(|| saved.to_string())
}

const SHAPE_ORIENTATION_TURNS: [f32; 4] = [0.0, PI, FRAC_PI_2, -FRAC_PI_2];

#[derive(Clone, Copy)]
struct GrainOrientation {
    turns: [f32; 4],
    honours_inversion: bool,
}

const GRAIN_ORIENTATION: GrainOrientation = GrainOrientation { turns: [0.0, PI, -FRAC_PI_2, FRAC_PI_2], honours_inversion: true };
const TEXTURIZED_BEFORE_GRAIN_ORIENTATION: GrainOrientation =
    GrainOrientation { turns: [-FRAC_PI_2, FRAC_PI_2, PI, 0.0], honours_inversion: false };

fn orientation_turn(turns: [f32; 4], saved: Option<f64>) -> f32 {
    saved
        .and_then(|orientation| usize::try_from((orientation.round() as i64).checked_sub(1)?).ok())
        .and_then(|slot| turns.get(slot).copied())
        .unwrap_or(0.0)
}

const WETTEST_PAINT: f32 = 0.8;
const ATTACK_HOLD: f32 = 2.5;
const FAINTEST_PAINT: f32 = 1.0 / 255.0;

fn decode_transfer(number: &impl Fn(&str) -> Option<f64>) -> (BrushAccumulation, bool, bool) {
    use BrushAccumulation::*;
    let flags = || {
        let on = |k| number(k).is_some_and(|v| v >= 0.5);
        let acc = match (on("renderingMaxTransfer"), on("renderingModulatedTransfer")) {
            (true, false) => Max, (true, true) => Capped, (false, false) => Flow, (false, true) => Gradual,
        };
        (acc, on("renderingRecursiveMixing"), false)
    };
    if let Some(kind) = number("dynamicsRenderType").or_else(|| number("dynamicsGlazeType")) {
        return match kind.round() as i64 {
            0 => (Flow, true, true), 1 => (Flow, false, true), 2 => (Max, false, true), 3 => (Flow, true, false), _ => flags(),
        };
    }
    if let Some(glaze) = number("dynamicsGlaze") {
        return if glaze >= 0.5 { (Flow, false, true) } else { (Flow, true, false) };
    }
    flags()
}

fn procreate_blend<T: Copy>(table: &[(i64, T)], saved: f64) -> Option<T> {
    let id = saved.round() as i64;
    table.iter().find_map(|&(known, mode)| (known == id).then_some(mode))
}

#[derive(Clone, Copy)]
enum TipStandIn {
    Round { hardness: f32 },
    Square,
    Image(&'static str),
}

const TIP_STAND_INS: &[(TipStandIn, &[&str])] = &[
    (TipStandIn::Square, &["blank"]),
    (TipStandIn::Round { hardness: 1.0 }, &["hard"]),
    (TipStandIn::Round { hardness: 0.5 }, &["medium"]),
    (TipStandIn::Round { hardness: 0.75 }, &["medium", "hard", "mediumhard"]),
    (TipStandIn::Round { hardness: 0.15 }, &["soft", "shade", "airbrush"]),
    (TipStandIn::Round { hardness: 0.0 }, &["ultra", "soft", "ultrasoft"]),
    (TipStandIn::Image(SPLATTER_TIP_ASSET), &["splatter", "burst", "spray"]),
    (TipStandIn::Image(SCATTERED_DOTS_TIP_ASSET), &["scattered", "dots", "halftone"]),
    (TipStandIn::Image(WATERCOLOR_TIP_TEXTURE_ASSET), &["watercolor", "water", "bleed"]),
    (TipStandIn::Image(BRISTLE_LINES_TIP_ASSET), &["bristle", "bristles", "lines"]),
    (TipStandIn::Image(NARROW_ELLIPSE_TIP_ASSET), &["narrow", "ellipse", "chisel"]),
    (TipStandIn::Image(LEAF_TIP_ASSET), &["leaf", "leaves"]),
];

const GRAIN_STAND_INS: &[(Option<&str>, &[&str])] = &[
    (None, &["blank"]),
    (Some("cold_press"), &["wet", "wash", "watercolor"]),
    (Some("sanded_pastel"), &["charcoal", "willow", "bonobo"]),
    (Some("coarse_sanded"), &["coarse", "pastel"]),
    (Some("canvas"), &["canvas"]),
    (Some("linen"), &["linen", "thread"]),
    (Some("rough"), &["rough", "raggedy", "gouache"]),
    (Some("sand"), &["noise", "splatters", "worn"]),
    (Some("pastel_paper"), &["square", "dots"]),
    (Some("handmade_paper"), &["textured", "ink"]),
    (Some("concrete"), &["grunge", "stone", "wall"]),
    (Some("weathered_wood"), &["bark", "wood"]),
];

pub(super) const STOCK_PICTURES: &str = include_str!("procreate_pictures.tsv");

fn stock_picture(kind: &str, stock_path: &str) -> Option<&'static str> {
    let name = stock_path.rsplit('/').next()?;
    STOCK_PICTURES.lines().find_map(|line| {
        let (listed_kind, rest) = line.split_once('\t')?;
        let (listed, picture) = rest.split_once('\t')?;
        (listed_kind == kind && listed == name).then_some(picture)
    })
}

fn tip_stand_in(stock_path: &str) -> TipStandIn {
    stock_picture("tip", stock_path).map(TipStandIn::Image)
        .or_else(|| best_stand_in(stock_path, TIP_STAND_INS))
        .unwrap_or(TipStandIn::Image(ROUGH_BLOB_TIP_ASSET))
}

fn grain_stand_in(stock_path: &str) -> Option<String> {
    match stock_picture("texture", stock_path) {
        Some(picture) => (picture != "none").then(|| picture.to_owned()),
        None => best_stand_in(stock_path, GRAIN_STAND_INS).unwrap_or(Some(DEFAULT_PAPER)).map(paper_asset_id),
    }
}

fn best_stand_in<T: Copy>(stock_path: &str, table: &[(T, &[&str])]) -> Option<T> {
    let words: HashSet<String> = stock_path
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let mut best = (0, None);
    for &(choice, cues) in table {
        let score = cues.iter().filter(|cue| words.contains(**cue)).count();
        if score > best.0 {
            best = (score, Some(choice));
        }
    }
    best.1
}

fn decode_procreate_gray(bytes: &[u8], invert: bool, max_side: u32, cancelled: &AtomicBool) -> Option<(u32, u32, u32, Vec<u8>)> {
    let limits = DecodeLimits { source_bytes: MAX_IMAGE_BYTES, codec_bytes: 64 << 20, dimension: 8192 };
    let source = read_photo_detailed_with_cancel(Cursor::new(bytes), limits, cancelled).ok()?.source;
    let [w, h] = source.extent;
    if w == 0 || h == 0 || source.interpretation.channels == SourceChannels::Cmyk {
        return None;
    }
    let (ch, depth) = (source.interpretation.channels, source.interpretation.depth);
    let nch = ch.count();
    let mut rows = source.rows();
    let mut buf = vec![0u8; source.row_bytes()];
    let mut lum = Vec::with_capacity((w as usize).checked_mul(h as usize)?);
    for y in 0..h {
        rows.read(y, &mut buf).ok()?;
        let sample = |i: usize| -> f32 {
            match depth {
                SampleDepth::U8 => f32::from(buf.get(i).copied().unwrap_or(0)),
                SampleDepth::U16 => buf.get(i * 2..i * 2 + 2)
                    .and_then(|s| s.try_into().ok())
                    .map_or(0.0, |b| f32::from(u16::from_le_bytes(b) >> 8)),
                SampleDepth::F16 => buf.get(i * 2..i * 2 + 2)
                    .and_then(|s| s.try_into().ok())
                    .map_or(0.0, |b| {
                        let v = layer_core::color::f16::from_bits(u16::from_le_bytes(b)).to_f32();
                        if v.is_finite() { v.clamp(0.0, 1.0) * 255.0 } else { 0.0 }
                    }),
                SampleDepth::F32 => buf.get(i * 4..i * 4 + 4)
                    .and_then(|s| s.try_into().ok())
                    .map_or(0.0, |b| {
                        let v = f32::from_le_bytes(b);
                        if v.is_finite() { v.clamp(0.0, 1.0) * 255.0 } else { 0.0 }
                    }),
            }
        };
        for x in 0..w as usize {
            let b = x * nch;
            let v = match ch {
                SourceChannels::Gray => sample(b),
                SourceChannels::GrayAlpha => sample(b) * sample(b + 1) / 255.0,
                SourceChannels::Rgb => 0.299 * sample(b) + 0.587 * sample(b + 1) + 0.114 * sample(b + 2),
                SourceChannels::Rgba => {
                    (0.299 * sample(b) + 0.587 * sample(b + 1) + 0.114 * sample(b + 2)) * sample(b + 3) / 255.0
                }
                SourceChannels::Cmyk => return None,
            };
            lum.push(v);
        }
    }
    let side = if w.max(h) > 256 { w.max(h).next_power_of_two().min(max_side) } else { 256 };
    let (n, wu, hu) = (side as usize, w as usize, h as usize);
    let finish = |v: f32| {
        let v = if invert { 255.0 - v } else { v };
        v.clamp(0.0, 255.0).round() as u8
    };
    let mut out = Vec::with_capacity(n * n);
    if wu < n || hu < n {
        let xw: Vec<_> = (0..n).map(|i| {
            let s = ((i as f32 + 0.5) * wu as f32 / n as f32 - 0.5).clamp(0.0, (wu - 1) as f32);
            let i0 = s.floor() as usize;
            (i0, (i0 + 1).min(wu - 1), s - i0 as f32)
        }).collect();
        for y in 0..n {
            let sy = ((y as f32 + 0.5) * hu as f32 / n as f32 - 0.5).clamp(0.0, (hu - 1) as f32);
            let (y0, ty) = (sy.floor() as usize, sy - sy.floor());
            let (r0, r1) = (&lum[y0 * wu..], &lum[(y0 + 1).min(hu - 1) * wu..]);
            for &(x0, x1, tx) in &xw {
                let a = r0[x0] + (r0[x1] - r0[x0]) * tx;
                let b = r1[x0] + (r1[x1] - r1[x0]) * tx;
                out.push(finish(a + (b - a) * ty));
            }
        }
    } else {
        for y in 0..n {
            let (y0, y1) = (y * hu / n, (y + 1) * hu / n);
            for x in 0..n {
                let (x0, x1) = (x * wu / n, (x + 1) * wu / n);
                let mut sum = 0.0_f32;
                for yy in y0..y1 {
                    for xx in x0..x1 { sum += lum[yy * wu + xx]; }
                }
                out.push(finish(sum / ((y1 - y0) * (x1 - x0)) as f32));
            }
        }
    }
    Some((w, h, side, out))
}

#[allow(clippy::too_many_arguments)]
fn load_embedded_image(
    bytes: Option<Vec<u8>>,
    is_grain: bool,
    invert: bool,
    max_side: u32,
    assets: &mut Assets,
    image_cache: &mut ImageCache,
    budget: &mut BrushJobBudget,
    cancelled: &AtomicBool,
) -> Result<Option<(u32, u32, u32, String)>, BrushImportRefusal> {
    let Some(bytes) = bytes else { return Ok(None); };
    let key = (sha256_hex(&bytes), is_grain, invert, max_side);
    if let Some(hit) = image_cache.get(&key).cloned() {
        return Ok(Some(hit));
    }
    let Some((w, h, side, pixels)) = decode_procreate_gray(&bytes, invert, max_side, cancelled) else {
        return Ok(None);
    };
    let asset = if is_grain {
        store_texture_asset(side, side, &pixels, assets, budget)?
    } else {
        store_square_tip_asset(side, &pixels, assets, budget)?
    };
    let entry = (w, h, side, asset);
    image_cache.insert(key, entry.clone());
    Ok(Some(entry))
}

fn grain_side_limit(zip: &LooseZip) -> u32 {
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for entry in zip.entries() {
        let ignored = entry.name.split('/').any(|seg| seg.eq_ignore_ascii_case("Reset") || seg.eq_ignore_ascii_case("QuickLook"));
        if !ignored
            && entry.name.rsplit('/').next().is_some_and(|name| name.eq_ignore_ascii_case("Grain.png"))
            && seen.insert((entry.crc32, entry.length))
        {
            total = total.saturating_add(entry.length);
            if total > MAX_LARGE_GRAIN_BYTES {
                return CAPPED_GRAIN_SIDE;
            }
        }
    }
    MAX_GRAIN_SIDE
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

impl From<ZipReadError> for BrushEntryError {
    fn from(err: ZipReadError) -> Self {
        match err {
            ZipReadError::MemoryBudget => Self::MemoryBudget,
            ZipReadError::Damaged => Self::Damaged,
        }
    }
}

impl From<BrushImportRefusal> for BrushEntryError {
    fn from(refusal: BrushImportRefusal) -> Self {
        match refusal {
            BrushImportRefusal::MemoryBudget => Self::MemoryBudget,
            BrushImportRefusal::TooManyAssets => Self::TooManyAssets,
            _ => Self::Damaged,
        }
    }
}

impl From<BrushEntryError> for BrushImportRefusal {
    fn from(err: BrushEntryError) -> Self {
        match err {
            BrushEntryError::MemoryBudget => Self::MemoryBudget,
            BrushEntryError::TooManyAssets => Self::TooManyAssets,
            BrushEntryError::UnsupportedVersion => Self::UnsupportedVersion,
            BrushEntryError::Damaged => Self::DamagedFile,
        }
    }
}

fn read_zip_member<R: Read + Seek>(
    zip: &LooseZip,
    input: &mut R,
    name: &str,
    entry_limit: usize,
    budget: &mut BrushJobBudget,
) -> Result<Option<Vec<u8>>, ZipReadError> {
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
    zip.read_entry(input, idx, entry_limit).map(Some).map_err(|_| ZipReadError::Damaged)
}

fn read_zip_image<R: Read + Seek>(
    zip: &LooseZip,
    input: &mut R,
    name: &str,
    budget: &mut BrushJobBudget,
) -> Result<Option<Vec<u8>>, ZipReadError> {
    let Some(idx) = zip.entry_index(name) else {
        return Ok(None);
    };
    let Some(entry) = zip.entry(idx) else {
        return Ok(None);
    };
    if entry.length > MAX_IMAGE_BYTES as u64 || entry.compressed_length > MAX_IMAGE_BYTES as u64 {
        return Err(ZipReadError::Damaged);
    }
    let need = entry.length.max(entry.compressed_length);
    if budget.used_bytes.saturating_add(need) > budget.max_bytes {
        return Err(ZipReadError::MemoryBudget);
    }
    match zip.read_entry(input, idx, MAX_IMAGE_BYTES) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(_) => {
            budget.charge_bytes(need).map_err(|_| ZipReadError::MemoryBudget)?;
            Err(ZipReadError::Damaged)
        }
    }
}

#[derive(Default)]
struct ProcreateNotes {
    stand_in_tip: bool,
    stand_in_grain: bool,
    second_left_off: Vec<MainOnly>,
    pairs: Vec<BrushImportNote>,
    materials: bool,
    wet_approx: bool,
    edges_approx: bool,
    downsampled: bool,
    grains_capped: bool,
    damaged_image: bool,
    damaged_brushes: usize,
    unsupported_versions: usize,
    budget_truncated: bool,
}

impl ProcreateNotes {
    fn merge(&mut self, other: &Self) {
        self.stand_in_tip |= other.stand_in_tip;
        self.stand_in_grain |= other.stand_in_grain;
        for setting in &other.second_left_off {
            if !self.second_left_off.contains(setting) { self.second_left_off.push(*setting); }
        }
        for note in &other.pairs { push_note(&mut self.pairs, note.clone()); }
        self.materials |= other.materials;
        self.wet_approx |= other.wet_approx;
        self.edges_approx |= other.edges_approx;
        self.downsampled |= other.downsampled;
        self.grains_capped |= other.grains_capped;
        self.damaged_image |= other.damaged_image;
    }
}

struct ReadBrush {
    brush: PackBrush,
    original: Original,
}

fn read_values<R: Read + Seek>(zip: &LooseZip, input: &mut R, prefix: &str, budget: &mut BrushJobBudget) -> Result<Values, BrushEntryError> {
    let bytes = read_zip_member(zip, input, &format!("{prefix}Brush.archive"), MAX_PLIST_BYTES, budget)?.ok_or(BrushEntryError::Damaged)?;
    values::of_archive(&KeyedArchive::read(&bytes, MAX_PLIST_BYTES)?).ok_or(BrushEntryError::Damaged)
}

#[allow(clippy::too_many_arguments)]
fn read_brush<R: Read + Seek>(
    values: Values,
    zip: &LooseZip,
    input: &mut R,
    prefix: &str,
    pack_name: Option<&str>,
    source_name: &str,
    grain_max_side: u32,
    assets: &mut Assets,
    image_cache: &mut ImageCache,
    budget: &mut BrushJobBudget,
    cancelled: &AtomicBool,
    flags: &mut ProcreateNotes,
) -> Result<ReadBrush, BrushEntryError> {
    let number = |key: &str| number_in(&values, key);
    let switched_on = |key: &str| matches!(number(key), Some(v) if v >= 0.5);
    let text = |key: &str| text_in(&values, key);
    let (mut images, mut missing) = (Vec::new(), Vec::new());
    let mut embedded = |own: &str, bundled: Option<&str>, missing: &mut Vec<String>, budget: &mut BrushJobBudget| -> Result<Option<EmbeddedMember>, BrushEntryError> {
        let named = bundled.map_or(vec![own], |path| vec![path, path.rsplit('/').next().unwrap_or(path)]);
        let Some(name) = named.into_iter().find(|name| zip.entry_index(&format!("{prefix}{name}")).is_some()) else {
            missing.extend(bundled.map(str::to_owned));
            return Ok(None);
        };
        let path = format!("{prefix}{name}");
        let bytes = match read_zip_image(zip, input, &path, budget) {
            Err(ZipReadError::MemoryBudget) => return Err(BrushEntryError::MemoryBudget),
            read => read.ok().flatten(),
        };
        Ok(Some((name.to_owned(), path, bytes)))
    };

    let raw_name = text("name").unwrap_or_else(|| "Imported Brush".into());
    let name: String = raw_name.trim().chars().take(MAX_BRUSH_NAME_LEN).collect();
    let name = if name.is_empty() { "Imported Brush".to_owned() } else { name };
    let author = text("authorName");

    let mut settings = stamp_brush_base();
    let mut curves = layer_ui::CurveOverrides::new();

    let shape_inverted = switched_on("shapeInverted");
    let shape_bundled = text("bundledShapePath");
    let mut analytic_round = false;
    let mut tip = SavedBrushTip::Round;
    if let Some((name, path, bytes)) = embedded("Shape.png", shape_bundled.as_deref(), &mut missing, budget)? {
        let asset = if let Some((w, h, side, asset)) = load_embedded_image(bytes, false, shape_inverted, MAX_STORED_TIP_SIDE, assets, image_cache, budget, cancelled)? {
            images.push(["shape".to_owned(), path]);
            flags.downsampled |= w.max(h) > side;
            asset
        } else {
            missing.push(name);
            flags.damaged_image = true;
            ROUGH_BLOB_TIP_ASSET.into()
        };
        tip = SavedBrushTip::Image { asset };
    } else if let Some(stock) = &shape_bundled {
        flags.stand_in_tip = true;
        match tip_stand_in(stock) {
            TipStandIn::Round { hardness } => {
                analytic_round = true;
                settings.insert("hardness".into(), hardness);
            }
            TipStandIn::Square => {
                tip = SavedBrushTip::Image { asset: store_square_tip_asset(256, &[255; 256 * 256], assets, budget)? };
            }
            TipStandIn::Image(asset) => {
                tip = SavedBrushTip::Image { asset: asset.into() };
            }
        }
    } else {
        analytic_round = true;
        settings.insert("hardness".into(), 0.92);
    }

    let spacing = decode_spacing(number("plotSpacing").unwrap_or(0.0)).clamp(0.005, 10.0);
    let spacing_jitter = number("plotSpacingJitter").map_or(0.0, |v| (v / 10.0).clamp(0.0, 1.0) as f32);
    let spacing_speed = number("plotSpacingSpeed").map_or(0.0, |v| (v / 10.0).clamp(0.0, 1.0) as f32);
    let legacy_spacing_stride = match number("plotSpacingVersion") {
        Some(v) => signed_f32(v) < 0.5,
        None => number("dualBlendMode").is_some(),
    };
    let preview_size = number("previewSize").map_or(DEFAULT_PREVIEW_SIZE, signed_f32);
    let slider_pair = |size_key: &str, opacity_key: &str| match (number(size_key), number(opacity_key)) {
        (Some(s), Some(o)) => Some(ToolSliderPair::from_raw(s, o)),
        _ => None,
    };
    let tool_pairs = [
        slider_pair("paintSize", "paintOpacity"),
        slider_pair("smudgeSize", "smudgeOpacity"),
        slider_pair("eraseSize", "eraseOpacity"),
    ];
    let finger_pressure = [
        number("paintPressure").map_or(1.0, sat_f32),
        number("smudgePressure").map_or(1.0, sat_f32),
        number("erasePressure").map_or(1.0, sat_f32),
    ];
    let (raw_max_size, raw_min_size) = (
        number("maxSize").map(|v| v.max(0.0) as f32),
        number("minSize").map(|v| v.max(0.0) as f32),
    );
    let unit = tip_unit_px(analytic_round);
    let (lower_px, upper_px) = resolve_size_bounds_px(
        spacing, analytic_round, true, raw_min_size.map_or(1.0, |v| unit * v), unit * raw_max_size.unwrap_or(1.0),
    );
    let paint_pair = tool_pairs[ToolSlot::Paint as usize].unwrap_or_else(|| ToolSliderPair::preview_fallback(preview_size));
    let size = slider_diameter_px(lower_px, upper_px, paint_pair.size);
    settings.insert("curve_evaluator".into(), f32::from(CurveEvaluator::NaturalTable as u8));
    settings.insert("size".into(), size);
    settings.insert("min_size".into(), lower_px);
    settings.insert("max_size".into(), upper_px);
    settings.insert("spacing".into(), spacing);
    if spacing_jitter > 0.0 {
        settings.insert("spacing_jitter".into(), spacing_jitter);
    }

    let global_tilt_angle = number("dynamicsTiltAngle").map_or(DEFAULT_TILT_ANGLE_FRACTION, sat_f32);
    let lateral_d = decode_scatter_diameters(number("plotJitter").unwrap_or(0.0)).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS);
    let lateral_tilt = switched_on("plotJitterTilt");
    let lateral_tilt_angle = number("plotJitterTiltAngle").map(sat_f32);
    let raw_longitudinal = number("plotJitterLongitudinal");
    let inherit_longitudinal = raw_longitudinal.is_none();
    let along_d = raw_longitudinal
        .map_or(lateral_d, |v| decode_scatter_diameters(v).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS));
    let longitudinal_tilt = match number("plotJitterLongitudinalTilt") {
        Some(v) => v >= 0.5,
        None if inherit_longitudinal => lateral_tilt,
        None => false,
    };
    let longitudinal_tilt_angle = match number("plotJitterLongitudinalTiltAngle") {
        Some(v) => Some(sat_f32(v)),
        None if inherit_longitudinal => lateral_tilt_angle,
        None => None,
    };
    load_responses(&values, inherit_longitudinal, &mut curves)?;
    if lateral_d > 0.0 {
        settings.insert("scatter_across".into(), lateral_d);
    }
    if along_d > 0.0 {
        settings.insert("scatter_along".into(), along_d);
    }
    if lateral_d > 0.0 || along_d > 0.0 {
        settings.insert("scatter_radial".into(), 1.0);
        settings.insert("scatter_bias".into(), PROCREATE_JITTER_BIAS);
    }
    settings.insert("input_filter".into(), f32::from(InputFilter::Ordered as u8));
    settings.insert("smoothing_strength".into(), number("plotSmoothing").map_or(0.0, sat_f32));
    if let Some(ps) = number("dynamicsPressureSmoothing").filter(|&v| v > 0.0) {
        settings.insert("pressure_smoothing".into(), sat_f32(ps));
    }
    let motion = ["plotFFTSmoothingAmount", "plotFFTSmoothingBias", "plotMovingAverageStabilization"].map(|k| number(k).map_or(0.0, sat_f32));
    let lane_response = number("dynamicsPressureSpeed").map_or_else(|| {
        let g = number("dynamicsPressureResponse").map_or(0.0, sat_f32);
        [number("dynamicsPressureSizeSpeed").map_or(0.0, sat_f32), number("dynamicsPressureOpacitySpeed").map_or(0.0, sat_f32), number("dynamicsPressureBleedSpeed").map_or(0.0, sat_f32), g, g]
    }, |v| [sat_f32(v); 5]);

    settings.insert("roundness".into(), number("shapeRoundness").map_or(1.0, sat_f32).max(0.05));
    let angle = number("shapeAngle").unwrap_or(0.0) as f32
        + orientation_turn(SHAPE_ORIENTATION_TURNS, number("shapeOrientation"));
    settings.insert("angle".into(), angle);
    settings.insert("count_law".into(), f32::from(CountLaw::GatedExcess as u8));
    settings.insert("amplitude_law".into(), f32::from(AmplitudeLaw::OneSided as u8));
    settings.insert("angle_law".into(), f32::from(AngleLaw::Simultaneous as u8));
    if let Some(sc) = number("shapeScatter").map(|v| (v as f32 * 0.5).clamp(0.0, 1.0)).filter(|&v| v > 0.0) {
        settings.insert("rotation_jitter".into(), sc);
    }
    if let Some(cnt) = number("shapeCount")
        .map(|v| ((v * 15.0).floor() + 1.0).clamp(1.0, 16.0) as f32).filter(|&v| v > 1.0)
    { settings.insert("count".into(), cnt); }
    if let Some(cj) = number("shapeCountJitter").filter(|&v| v > 0.0) {
        settings.insert("count_jitter".into(), sat_f32(cj));
    }
    if switched_on("shapeFlipXJitter") { settings.insert("flip_x".into(), 0.5); }
    if switched_on("shapeFlipYJitter") { settings.insert("flip_y".into(), 0.5); }
    let follow_dir = number("shapeRotation").map_or(0.0, signed_f32);
    if follow_dir != 0.0 { settings.insert("follow_direction".into(), follow_dir); }
    let roll_on = switched_on("shapeRoll");
    if roll_on || switched_on("shapeAzimuth") { settings.insert("follow_tilt".into(), 1.0); }
    if roll_on { settings.insert("follow_twist".into(), 1.0); }
    if switched_on("shapeRandomise") { settings.insert("angle@stroke_random".into(), 1.0); }

    settings.insert("opacity".into(), paint_pair.opacity);
    let (min_opacity, max_opacity) = (number("minOpacity").map_or(0.0, sat_f32), number("maxOpacity").map_or(1.0, sat_f32));
    settings.insert("min_opacity".into(), min_opacity);
    settings.insert("max_opacity".into(), max_opacity);
    let changes_opacity = min_opacity != max_opacity;
    settings.insert("flow".into(), number("dynamicsGlazedFlow").filter(|_| changes_opacity).map_or(1.0, sat_f32).powf(2.5));

    let (overlap, recursive_mixing, clear_dilution) = decode_transfer(&number);
    settings.insert("overlap".into(), overlap as u8 as f32);

    let saved_blend = number("extendedBlend2").or_else(|| number("extendedBlend")).or_else(|| number("blendMode"));
    if let Some(id) = saved_blend {
        let mode = procreate_blend(&PROCREATE_BRUSH_BLENDS, id).unwrap_or(BrushBlendMode::Normal);
        settings.insert("blend_mode".into(), mode as u8 as f32);
    }
    let burnt_edge_blend = number("burntEdgesBlendModeExtended")
        .or_else(|| number("burntEdgesBlendMode"))
        .map(|id| procreate_blend(&PROCREATE_BRUSH_BLENDS, id).unwrap_or(BrushBlendMode::Normal));
    let gamma_blend = switched_on("blendGammaCorrect");
    let shape_filter_raw = number("shapeFilter");
    let shape_sharp = shape_filter_raw.is_some_and(|v| v < 0.5);
    let classic_tip_lod = !shape_sharp && shape_filter_raw.is_some() && switched_on("shapeFilterMode");
    settings.insert("anti_aliasing".into(), if shape_sharp { 0.0 } else { 1.0 });
    let sharp_grain = number("textureFilter").is_some_and(|v| v < 0.5);

    if switched_on("alphaThreshold") {
        let amt = number("alphaThresholdAmount").map_or(0.0, sat_f32).max(FAINTEST_PAINT);
        settings.insert("alpha_threshold".into(), amt);
        settings.insert("alpha_cutoff_mode".into(), f32::from(AlphaCutoffMode::Hard as u8));
    }
    if let Some(wet) = number("wetEdgesAmount").filter(|&v| v > 0.0) {
        settings.insert("wet_edge".into(), wet.clamp(0.0, 1.0) as f32);
    }
    if let Some(burnt) = number("burntEdgesAmount").filter(|&v| v > 0.0) {
        settings.insert("burnt_edge".into(), burnt.clamp(0.0, 1.0) as f32);
    }

    let raw_dilution = if clear_dilution { 0.0 } else { number("dynamicsMix").map_or(0.0, signed_f32) };
    let dilution = raw_dilution.max(0.0);
    if dilution > 0.0 {
        flags.edges_approx = settings.contains_key("wet_edge") || settings.contains_key("burnt_edge");
        let charge = number("dynamicsLoad").unwrap_or(0.5).clamp(0.0, 1.0) as f32;
        let attack = number("dynamicsPressureMix").map(sat_f32);
        if dilution >= 1.0 && charge <= 0.0 && attack.is_some_and(|attack| attack <= 0.0) {
            settings.extend([("dilution".into(), 1.0), ("charge".into(), 0.0), ("attack".into(), 0.0)]);
        } else {
            settings.insert("dilution".into(), dilution.min(WETTEST_PAINT).min(1.0 - attack.unwrap_or(0.0).powf(ATTACK_HOLD)));
        }
        let pull = number("dynamicsWetAccumulation")
            .or_else(|| number("dynamicsSmudgeAccumulation"))
            .unwrap_or(0.5)
            .clamp(0.0, 1.0) as f32;
        settings.insert("pull".into(), pull);
        if number("dynamicsMixSoftening").is_some_and(|v| v > 0.0) {
            flags.wet_approx = true;
        }
        if let Some(blur) = number("dynamicsBlur").filter(|&v| v > 0.0) {
            settings.insert("blur".into(), (blur as f32).clamp(0.0, 1.0));
        }
        if let Some(wj) = number("dynamicsWetnessJitter").filter(|&v| v > 0.0) {
            settings.insert("wetness_jitter".into(), (wj as f32).clamp(0.0, 1.0));
        }
        settings.insert("color_mixing".into(), f32::from(layer_core::ColorMixSpace::Classic as u8));
        if number("dynamicsBlurJitter").is_some_and(|v| v > 0.0) {
            flags.wet_approx = true;
        }
    }

    let placement = if switched_on("textureApplication") {
        GrainPlacement::PerStroke
    } else {
        GrainPlacement::Moving
    };
    let (grain_orient, saved_grain_orient) =
        match (number("grainOrientation"), number("textureOrientation"), placement) {
        (None, Some(texture), GrainPlacement::PerStroke) => (TEXTURIZED_BEFORE_GRAIN_ORIENTATION, Some(texture)),
        (grain, texture, _) => (GRAIN_ORIENTATION, grain.or(texture)),
    };
    let grain_inverted = grain_orient.honours_inversion && switched_on("textureInverted");
    let grain_bundled = text("bundledGrainPath");
    let raw_scale = number("textureScale").map(|v| (v as f32).max(0.0));
    let wants_large_grain = placement == GrainPlacement::Moving || raw_scale.unwrap_or(1.0) > std::f32::consts::SQRT_2;
    let wanted_grain_side = if wants_large_grain { grain_max_side } else { CAPPED_GRAIN_SIDE };
    let blank_grain = |level: u8, assets: &mut Assets, budget: &mut BrushJobBudget| store_texture_asset(256, 256, &[level; 256 * 256], assets, budget).map(|asset| Some(SavedBrushTexture::Image { asset }));
    let (mut texture, mut reduced, mut grain_side, mut grain_baked_invert): (Option<SavedBrushTexture>, f32, u32, bool) = (None, 1.0, CAPPED_GRAIN_SIDE, false);
    if let Some((name, path, bytes)) = embedded("Grain.png", grain_bundled.as_deref(), &mut missing, budget)? {
        grain_baked_invert = true;
        if let Some((w, h, side, asset)) = load_embedded_image(bytes, true, grain_inverted, wanted_grain_side, assets, image_cache, budget, cancelled)? {
            images.push(["grain".to_owned(), path]);
            flags.grains_capped |= wants_large_grain && grain_max_side == CAPPED_GRAIN_SIDE && w.max(h) > CAPPED_GRAIN_SIDE;
            texture = Some(SavedBrushTexture::Image { asset });
            reduced = texture_scale_factor((w, h), paper_extent(w, h));
            grain_side = side;
        } else {
            missing.push(name);
            flags.damaged_image = true;
            texture = blank_grain(if grain_inverted { 0 } else { 255 }, assets, budget)?;
        }
    } else if let Some(stock) = &grain_bundled {
        let tone_of_white = number("textureBrightness").unwrap_or(0.0) + 0.5 * number("textureContrast").unwrap_or(0.0);
        if let Some(asset) = grain_stand_in(stock) {
            flags.stand_in_grain = true;
            texture = Some(SavedBrushTexture::Image { asset });
        } else if tone_of_white < 0.0 && !grain_inverted && stock_picture("texture", stock).is_none() {
            texture = blank_grain(255, assets, budget)?;
        }
    }

    if texture.is_some() {
        let depth = number("grainDepth").unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        settings.insert("grain_depth".into(), depth);
        let grain_factor = if placement == GrainPlacement::PerStroke && grain_side > CAPPED_GRAIN_SIDE {
            CAPPED_GRAIN_SIDE as f32 / grain_side as f32
        } else {
            1.0
        };
        if raw_scale.is_some() || reduced != 1.0 || grain_factor != 1.0 {
            let clamped = (raw_scale.unwrap_or(1.0) * reduced).clamp(MIN_GRAIN_SCALE, 16.0);
            settings.insert("grain_scale".into(), (clamped * grain_factor).clamp(MIN_GRAIN_SCALE, 16.0));
        }
        settings.insert("grain_placement".into(), placement as u8 as f32);
        let orientation_angle = orientation_turn(grain_orient.turns, saved_grain_orient);
        if let Some(turns) = number("textureRotation").map(signed_f32).filter(|&v| v != 0.0) {
            settings.insert("grain_turns".into(), turns);
        }
        if orientation_angle.abs() > 1e-4 {
            settings.insert("grain_rotation".into(), normalize_angle_radians(orientation_angle));
        }
        if grain_inverted && !grain_baked_invert {
            settings.insert("grain_invert".into(), 1.0);
        }
        if placement == GrainPlacement::Moving && number("textureOffsetJitter").is_none_or(|v| v >= 0.5) {
            settings.insert("grain_new_position".into(), 1.0);
        }
        if let Some(br) = number("textureBrightness") {
            settings.insert("grain_brightness".into(), (br as f32).clamp(-1.0, 1.0));
        }
        if let Some(ct) = number("textureContrast") {
            settings.insert("grain_contrast".into(), (ct as f32).clamp(-1.0, 1.0));
        }
        let grain_mode = match number("grainBlendModeExtended").or_else(|| number("grainBlendMode")) {
            Some(saved) => procreate_blend(&PROCREATE_GRAIN_BLENDS, saved).unwrap_or(GrainBlendMode::Normal),
            None => GrainBlendMode::Multiply,
        };
        settings.insert("grain_mode".into(), grain_mode as u8 as f32);
    }

    for (src, dst) in [
        ("dynamicsJitterHue", "stamp_hue_jitter"),
        ("dynamicsJitterSaturation", "stamp_saturation_jitter"),
        ("dynamicsJitterLightness", "stamp_lightness_jitter"),
        ("jitterSecondary", "stamp_secondary_jitter"),
        ("dynamicsJitterStrokeHue", "stroke_hue_jitter"),
        ("dynamicsJitterStrokeSaturation", "stroke_saturation_jitter"),
        ("dynamicsJitterStrokeLightness", "stroke_lightness_jitter"),
        ("jitterStrokeSecondary", "stroke_secondary_jitter"),
        ("dynamicsTiltOpacity", "opacity@tilt"),
        ("dynamicsTiltGradation", "tilt_gradation"),
        ("dynamicsJitterSize", "size_jitter"),
        ("dynamicsJitterOpacity", "opacity@random"),
    ] {
        if let Some(v) = number(src).filter(|&v| v > 0.0) {
            settings.insert(dst.into(), (v as f32).clamp(0.0, 1.0));
        }
    }
    for (src, dst) in [
        ("dynamicsPressureSize", "size@pressure"),
        ("dynamicsPressureOpacity", "opacity@pressure"),
        ("dynamicsPressureOpacityTransfer", "flow@pressure"),
        ("dynamicsSpeedSize", "size@speed"),
        ("dynamicsSpeedOpacity", "opacity@speed"),
        ("dynamicsPressureHue", "stamp_hue_jitter@pressure"),
        ("dynamicsPressureSaturation", "stamp_saturation_jitter@pressure"),
        ("dynamicsPressureBrightness", "stamp_lightness_jitter@pressure"),
        ("dynamicsPressureSecondaryColor", "stamp_secondary_jitter@pressure"),
        ("dynamicsTiltHue", "stamp_hue_jitter@tilt"),
        ("dynamicsTiltSaturation", "stamp_saturation_jitter@tilt"),
        ("dynamicsTiltBrightness", "stamp_lightness_jitter@tilt"),
        ("dynamicsTiltSecondaryColor", "stamp_secondary_jitter@tilt"),
    ] {
        if let Some(v) = number(src).map(signed_f32).filter(|&v| v != 0.0) {
            settings.insert(dst.into(), v);
        }
    }

    settings.insert("taper".into(), TaperMode::Off as u8 as f32);
    let touch_raw = ["taperStartLength", "taperEndLength", "taperSize", "taperOpacity", "taperShape"]
        .map(|k| number(k).map(sat_f32));
    let touch_taper = touch_raw.map(|v| v.unwrap_or(0.0));
    let pen_keys = [
        "pencilTaperStartLength", "pencilTaperEndLength", "pencilTaperSize", "pencilTaperOpacity", "pencilTaperShape",
    ];
    let pen_taper = std::array::from_fn(|i| number(pen_keys[i]).map(sat_f32).unwrap_or(touch_taper[i]));
    let taper_pressure = number("taperPressure").map_or(0.0, sat_f32);
    let animate_tip = number("pencilTipAnimation").is_none_or(|v| v >= 0.5);
    let taper_clock = match number("taperVersion") {
        Some(v) if v < 0.5 => TaperClock::Classic,
        None if touch_raw[0].is_some() || touch_raw[1].is_some() => TaperClock::Classic,
        _ => TaperClock::Timed,
    };
    let has_taper_opts = touch_taper != [0.0; 5] || pen_taper != [0.0; 5] || taper_pressure > 0.0 || !animate_tip;

    if zip.entry_index(&format!("{prefix}Metallic.png")).is_some()
        || zip.entry_index(&format!("{prefix}Roughness.png")).is_some()
        || text("bundledMetallicPath").is_some()
        || text("bundledRoughnessPath").is_some()
        || number("metallicAmount").is_some_and(|v| v > 0.01)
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

    let mut tilt_gates = BTreeMap::new();
    let mut add_gate = |ch, en, ang: Option<f32>| {
        if en || ang.is_some() { tilt_gates.insert(ch, TiltGate { enabled: en, angle: ang }); }
    };
    add_gate(TiltGateChannel::ScatterAcross, lateral_tilt, lateral_tilt_angle);
    add_gate(TiltGateChannel::ScatterAlong, longitudinal_tilt, longitudinal_tilt_angle);
    for (ch, key) in [
        (TiltGateChannel::Size, "sizeTiltAngle"),
        (TiltGateChannel::Opacity, "opacityTiltAngle"),
        (TiltGateChannel::Gradation, "gradationTiltAngle"),
        (TiltGateChannel::Bleed, "bleedTiltAngle"),
        (TiltGateChannel::Roundness, "shapeRoundnessTiltAngle"),
        (TiltGateChannel::Hue, "hueTiltAngle"),
        (TiltGateChannel::Saturation, "saturationTiltAngle"),
        (TiltGateChannel::Brightness, "brightnessTiltAngle"),
        (TiltGateChannel::SecondaryColor, "secondaryColorTiltAngle"),
    ] { add_gate(ch, false, number(key).map(sat_f32)); }
    for (ch, sw, key) in [
        (TiltGateChannel::StampCount, "shapeCountTilt", "shapeCountTiltAngle"),
        (TiltGateChannel::GrainDepth, "textureDepthTilt", "textureDepthTiltAngle"),
        (TiltGateChannel::HueJitter, "hueJitterTilt", "hueJitterTiltAngle"),
        (TiltGateChannel::SaturationJitter, "saturationJitterTilt", "saturationJitterTiltAngle"),
        (TiltGateChannel::LightnessJitter, "lightnessJitterTilt", "lightnessJitterTiltAngle"),
        (TiltGateChannel::DarknessJitter, "darknessJitterTilt", "darknessJitterTiltAngle"),
        (TiltGateChannel::SecondaryColorJitter, "secondaryColorJitterTilt", "secondaryColorJitterTiltAngle"),
    ] { add_gate(ch, switched_on(sw), number(key).map(sat_f32)); }
    let options = BrushOptions {
        spacing_caps_size: false, tool_pairs, finger_pressure, spacing_speed, legacy_spacing_stride,
        recursive_mixing, global_tilt_angle, tilt_gates, classic_tip_lod, sharp_grain,
        preview: Some(StrokePreviewParams {
            stamp: switched_on("stamp"), size: preview_size,
            pressure_min: number("previewPressureMinimum").map_or(0.0, signed_f32),
            pressure_scale: number("previewPressureScale").map_or(0.5, |v| signed_f32(v / 2.0)),
            tilt_enabled: switched_on("previewTiltEnabled"),
            tilt_offset: number("previewTiltAngleOffset").map_or(0.0, signed_f32),
            wet_mix: switched_on("previewWetMixEnabled"),
        }),
        motion, lane_response, screen_size: false,
        axis_jitter: [
            number("jitterShapeRoundness").map_or(0.0, sat_f32),
            number("jitterShapeRoundnessX").map_or(0.0, sat_f32),
        ],
        tilt_compression: number("dynamicsTiltCompression").map_or(1.0, sat_f32),
        tilt_roundness_max: number("dynamicsTiltShapeRoundness").map_or(1.0, sat_f32),
        tilt_roundness_amount: number("dynamicsTiltShapeRoundnessMinimum").map_or(0.0, |v| signed_f32(1.0 - v)),
        pressure_roundness_amount: number("dynamicsPressureShapeRoundnessMinimum").map_or(0.0, |v| signed_f32(1.0 - v)),
        size_tilt: number("dynamicsTiltSize").map_or(0.0, sat_f32),
        oriented: switched_on("oriented"),
        roll_relative: number("shapeRollMode").is_some_and(|v| v.round().clamp(0.0, 2.0) >= 0.5),
        run_out: number("dynamicsFalloff").map_or(0.0, sat_f32),
        darkness_jitter: [
            number("dynamicsJitterDarkness").map_or(0.0, sat_f32),
            number("dynamicsJitterStrokeDarkness").map_or(0.0, sat_f32),
        ],
        grain_depth_min: number("grainDepthMinimum").map_or(0.0, sat_f32),
        grain_depth_jitter: number("grainDepthJitter").map_or(0.0, sat_f32),
        grain_movement: number("textureMovement").map_or(0.0, sat_f32),
        grain_zoom: number("textureZoom").map_or(0.0, sat_f32),
        bleed: ["dynamicsPressureBleed", "dynamicsTiltBleed"].map(|k| {
            number(k).map_or(0.0, |v| (v.max(0.0).powf(1.0 / 2.2) as f32).clamp(0.0, 1.0).powf(2.2))
        }),
        burnt_edge_blend,
        gamma_blend,
        touch_taper: (touch_taper != [0.0; 5]).then_some(touch_taper),
        pen_taper: (pen_taper != [0.0; 5]).then_some(pen_taper),
        taper_clock: has_taper_opts.then_some(taper_clock),
        taper_pressure,
        animate_tip,
    };

    let brush = PackBrush {
        curves,
        texture,
        options: (!options.is_default()).then_some(options),
        meta: Some(meta),
        ..imported_brush(name, settings, tip)
    };
    brush.validate_authored().map_err(|_| BrushEntryError::Damaged)?;
    Ok(ReadBrush { brush, original: Original { values, images, missing } })
}

#[allow(clippy::too_many_arguments)]
fn import_brush_in<R: Read + Seek>(
    zip: &LooseZip,
    input: &mut R,
    prefix: &str,
    pack_name: Option<&str>,
    source_name: &str,
    grain_max_side: u32,
    assets: &mut Assets,
    image_cache: &mut ImageCache,
    picture_names: &mut PictureNames,
    imported: &mut ReadBrushes,
    budget: &mut BrushJobBudget,
    cancelled: &AtomicBool,
    flags: &mut ProcreateNotes,
) -> Result<(PackBrush, Recipe), BrushEntryError> {
    let mut read = |prefix: &str, flags: &mut ProcreateNotes| {
        let values = read_values(zip, input, prefix, budget)?;
        read_brush(values, zip, input, prefix, pack_name, source_name, grain_max_side, assets, image_cache, budget, cancelled, flags)
    };
    let main = read(prefix, flags)?;
    let second_prefix = format!("{prefix}Sub01/");
    let mut second_flags = ProcreateNotes::default();
    let second = match zip.entry_index(&format!("{second_prefix}Brush.archive")).map(|_| read(&second_prefix, &mut second_flags)) {
        None => None,
        Some(Ok(second)) => {
            (second_flags.wet_approx, second_flags.edges_approx) = (false, false);
            flags.merge(&second_flags);
            Some(second)
        }
        Some(Err(BrushEntryError::Damaged | BrushEntryError::UnsupportedVersion)) => {
            flags.pairs.push(BrushImportNote::SecondBrushMissing { brush: main.brush.name.clone() });
            None
        }
        Some(Err(err)) => return Err(err),
    };
    joined(main, second, assets, picture_names, imported, budget, flags)
}

fn joined(
    mut main: ReadBrush,
    second: Option<ReadBrush>,
    assets: &Assets,
    picture_names: &mut PictureNames,
    imported: &mut ReadBrushes,
    budget: &mut BrushJobBudget,
    flags: &mut ProcreateNotes,
) -> Result<(PackBrush, Recipe), BrushEntryError> {
    let mut recipe = imported.convert(&mut main.brush, assets, picture_names, budget)?;
    recipe.info.extend(text_in(&main.original.values, "authorName").map(|author| ("author".to_owned(), author.into())));
    let second = second.map(|mut second| -> Result<_, BrushEntryError> {
        match join_in(&main.original.values) {
            Ok(join) => {
                let whole = imported.convert(&mut second.brush, assets, picture_names, budget)?.main;
                let (part, left_off) = beside(&recipe.main, whole, join);
                recipe.second = Some(part);
                flags.second_left_off = left_off;
                if join == Join::Wash { flags.pairs.push(BrushImportNote::SecondBrushLinearHeight); }
                if join == Join::Normal && number_in(&main.original.values, "legacyNormalDual").is_some_and(|on| on >= 0.5) {
                    flags.pairs.push(BrushImportNote::SecondBrushOlderNormal);
                }
            }
            Err(join) => flags.pairs.push(BrushImportNote::SecondBrushUnknownJoin { brush: main.brush.name.clone(), join }),
        }
        Ok(second.original)
    }).transpose()?;
    recipe.source = source("procreate", main.original, second);
    Ok((main.brush, recipe))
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
    let grain_max_side = grain_side_limit(&zip);

    let stem = std::path::Path::new(source_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Imported");

    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    let mut assets = Assets::new();
    let mut image_cache = ImageCache::new();
    let mut picture_names = PictureNames::new();
    let (mut imported, mut recipes) = (ReadBrushes::default(), Vec::new());
    let mut flags = ProcreateNotes::default();

    let set_plist = read_zip_member(&zip, input, "brushset.plist", MAX_SET_PLIST_BYTES, budget).map_err(BrushEntryError::from)?;
    if let Some(plist_bytes) = set_plist {
        let (set_name_opt, raw_folders) =
            parse_brushset_plist(&plist_bytes).ok_or(BrushImportRefusal::DamagedFile)?;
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
                Some(&set_name),
                source_name,
                grain_max_side,
                &mut assets,
                &mut image_cache,
                &mut picture_names,
                &mut imported,
                budget,
                cancelled,
                &mut entry_flags,
            ) {
                Ok((brush, recipe)) => {
                    budget.charge_brushes(1)?;
                    flags.merge(&entry_flags);
                    recipes.push(recipe);
                    manifest.brushes.push(PackBrush { set: set_ref, ..brush });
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
        let (brush, recipe) = import_brush_in(&zip, input, "", None, source_name, grain_max_side, &mut assets, &mut image_cache, &mut picture_names, &mut imported, budget, cancelled, &mut flags)?;
        budget.charge_brushes(1)?;
        recipes.push(recipe);
        manifest.brushes.push(brush);
    } else {
        return Err(BrushImportRefusal::NoImportableBrushes);
    }

    imported.add_with_originals(recipes, &mut manifest, budget, |path| {
        let idx = zip.entry_index(path)?;
        Some((zip.read_entry(input, idx, MAX_IMAGE_BYTES).ok()?, true))
    });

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
    if flags.stand_in_tip || flags.stand_in_grain {
        push_note(&mut notes, BrushImportNote::ProcreateStockAssetsReplaced);
    }
    if flags.damaged_image {
        push_note(&mut notes, BrushImportNote::ProcreateDamagedImages);
    }
    notes.append(&mut flags.pairs);
    if !flags.second_left_off.is_empty() {
        push_note(&mut notes, BrushImportNote::SecondBrushSettingsLeftOff { settings: flags.second_left_off });
    }
    if flags.materials {
        push_note(&mut notes, BrushImportNote::ProcreateMaterialsLeftOut);
    }
    if flags.wet_approx {
        push_note(&mut notes, BrushImportNote::ProcreateWetMixApproximate);
    }
    if flags.edges_approx {
        push_note(&mut notes, BrushImportNote::ProcreateEdgesApproximate);
    }
    if flags.downsampled {
        push_note(&mut notes, BrushImportNote::TipsScaledDown);
    }
    if flags.grains_capped {
        push_note(&mut notes, BrushImportNote::ProcreateGrainsCapped);
    }
    if flags.budget_truncated {
        push_note(&mut notes, BrushImportNote::ProcreateMemoryBudgetPartial { count: manifest.brushes.len() });
    }

    finish_import(manifest, assets, notes, imported)
}
