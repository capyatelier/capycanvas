use super::plist::{ArchiveError, KeyedArchive, KeyedObject, Value, read_plist};
use super::{
    BrushJobBudget, ReadBrushArchive, check_cancelled, finalize_pack, input_curves, manifest_refusal,
    normalize_angle_radians, paper_extent, push_note, stamp_brush_base, store_texture_asset,
    store_tip_asset, texture_scale_factor,
};
use layer_color::photo::{DecodeLimits, read_photo_detailed_with_cancel};
use layer_core::authored::PortableId;
use layer_core::color::SampleDepth;
use layer_core::color::source::SourceChannels;
use layer_core::package::archive::LooseZip;
use layer_core::paper::{DEFAULT_PAPER, paper_asset_id};
use layer_core::{
    ANALYTIC_UNIT_SCALE, AlphaCutoffMode, BRISTLE_LINES_TIP_ASSET, BrushAccumulation,
    BrushBlendMode, BrushOptions, BrushTaper, CurveEvaluator, DEFAULT_PREVIEW_SIZE,
    DEFAULT_TILT_ANGLE_FRACTION, DefaultBrushPreset, GrainBlendMode, GrainPlacement, InputFilter,
    LEAF_TIP_ASSET, MAX_BRUSH_SCATTER_DIAMETERS, MAX_BRUSH_STAMP_COUNT, MAX_NATURAL_CURVE_KNOTS,
    NARROW_ELLIPSE_TIP_ASSET, ROUGH_BLOB_TIP_ASSET, ResponseChannel, SCATTERED_DOTS_TIP_ASSET,
    SIZE_UNIT_PX, SPLATTER_TIP_ASSET, StrokePreviewParams, TaperMode, TiltGate, TiltGateChannel,
    ToolSliderPair, ToolSlot, WATERCOLOR_TIP_TEXTURE_ASSET, decode_scatter_diameters,
    decode_spacing, is_diagonal_raw, normalize_natural_knots, parse_curve_point,
    resolve_size_bounds_px, slider_diameter_px,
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
const MAX_BRUSH_NAME_LEN: usize = 120;
const TILT_FULL_LEAN_ALTITUDE: f32 = 0.19099;
const TILT_LOWEST_ALTITUDE: f32 = 0.28648;
const TILT_REACH_END_ALTITUDES: [f32; 2] = [0.38198, 1.0];
const SPEED_RAMP: [f32; 2] = [1500.0, 7500.0];
const RESPONSE_STEPS: usize = 6;
const SMALL_PREVIEW_UNITS: f32 = 4.0;
const OPACITY_FLOW_EXPONENT: f32 = 2.5;
const PROCREATE_JITTER_BIAS: f32 = 0.5;

fn sat_f32(v: f64) -> f32 {
    v.clamp(0.0, 1.0) as f32
}

fn signed_f32(v: f64) -> f32 {
    v.clamp(-1.0, 1.0) as f32
}

fn ramp(at: f32, [start, end]: [f32; 2]) -> f32 {
    let share = (at - start) / (end - start);
    share.clamp(0.0, 1.0)
}

fn tilt_reach_end(angle: f32) -> f32 {
    let [steep, upright] = TILT_REACH_END_ALTITUDES;
    steep + (upright - steep) * angle.clamp(0.0, 1.0)
}

fn procreate_tilt_reach(lean: f32, angle: f32) -> f32 {
    let altitude = (1.0 - lean / FRAC_PI_2).clamp(TILT_LOWEST_ALTITUDE, 1.0);
    1.0 - ramp(altitude, [TILT_FULL_LEAN_ALTITUDE, tilt_reach_end(angle)])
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
    response_from((1.0 - tilt_reach_end(angle)) * FRAC_PI_2, |lean| shape(procreate_tilt_reach(lean, angle)))
}

fn procreate_speed_curve(shape: impl Fn(f32) -> f32) -> Vec<[f32; 2]> {
    let fastest = layer_core::BrushSensor::Speed.natural_range().1;
    response_from(SPEED_RAMP[0] / fastest, |x| shape(ramp(x * fastest, SPEED_RAMP).sqrt()))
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

fn archive_number(value: &Value) -> Option<f64> {
    match *value {
        Value::Real(real) if real.is_finite() => Some(real),
        Value::Int(whole) => Some(whole as f64),
        Value::Bool(on) => Some(f64::from(u8::from(on))),
        _ => None,
    }
}

fn archive_text(record: KeyedObject<'_>, key: &str) -> Option<String> {
    record.string(key).filter(|text| !matches!(text.as_str(), "" | "$null"))
}

fn archive_raw_graph(record: KeyedObject<'_>, key: &str) -> Option<Vec<[f32; 2]>> {
    let stored = record.object(key)?.values("points");
    let points: Vec<[f32; 2]> = stored
        .iter()
        .filter_map(|value| parse_curve_point(value.as_str()?))
        .collect();
    (points.len() >= 2).then_some(points)
}

const PROCREATE_PRESSURE_GRAPHS: [(&str, ResponseChannel); 36] = {
    use ResponseChannel::*;
    [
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

fn load_responses(record: KeyedObject<'_>, inherit_longitudinal: bool) -> Result<BTreeMap<ResponseChannel, Vec<[f32; 2]>>, BrushEntryError> {
    let mut responses = BTreeMap::new();
    for (key, channel) in [
        ("dynamicsPressureOverall", ResponseChannel::PressureOverall),
        ("dynamicsPressureSizeCurve", ResponseChannel::PressureSize),
        ("dynamicsPressureOpacityCurve", ResponseChannel::PressureOpacity),
    ] {
        if let Some(raw) = archive_raw_graph(record, key)
            && !is_diagonal_raw(&raw)
        {
            let knots = normalize_natural_knots(&raw);
            if knots.len() > MAX_NATURAL_CURVE_KNOTS { return Err(BrushEntryError::Damaged); }
            responses.insert(channel, knots);
        }
    }
    for (key, channel) in PROCREATE_PRESSURE_GRAPHS {
        if let Some(raw) = archive_raw_graph(record, key) {
            let knots = normalize_natural_knots(&raw);
            if knots.len() > MAX_NATURAL_CURVE_KNOTS { return Err(BrushEntryError::Damaged); }
            responses.insert(channel, knots);
        }
    }
    if inherit_longitudinal
        && !responses.contains_key(&ResponseChannel::PlotJitterLongitudinal)
        && let Some(lateral) = responses.get(&ResponseChannel::PlotJitter).cloned()
    {
        responses.insert(ResponseChannel::PlotJitterLongitudinal, lateral);
    }
    Ok(responses)
}

const PROCREATE_BRUSH_BLENDS: [(i64, BrushBlendMode); 26] = [
    (0, BrushBlendMode::Normal),
    (1, BrushBlendMode::Multiply),
    (2, BrushBlendMode::Screen),
    (3, BrushBlendMode::Add),
    (4, BrushBlendMode::Lighten),
    (5, BrushBlendMode::Exclusion),
    (6, BrushBlendMode::Difference),
    (7, BrushBlendMode::Subtract),
    (8, BrushBlendMode::LinearBurn),
    (9, BrushBlendMode::ColorDodge),
    (10, BrushBlendMode::ColorBurn),
    (11, BrushBlendMode::Overlay),
    (12, BrushBlendMode::HardLight),
    (13, BrushBlendMode::Color),
    (14, BrushBlendMode::Luminosity),
    (15, BrushBlendMode::Hue),
    (16, BrushBlendMode::Saturation),
    (17, BrushBlendMode::SoftLight),
    (18, BrushBlendMode::Behind),
    (19, BrushBlendMode::Darken),
    (20, BrushBlendMode::HardMix),
    (21, BrushBlendMode::VividLight),
    (22, BrushBlendMode::LinearLight),
    (23, BrushBlendMode::PinLight),
    (26, BrushBlendMode::Divide),
    (34, BrushBlendMode::Darken),
];

const PROCREATE_GRAIN_BLENDS: [(i64, GrainBlendMode); 13] = [
    (1, GrainBlendMode::Multiply),
    (7, GrainBlendMode::Subtract),
    (8, GrainBlendMode::Burn),
    (9, GrainBlendMode::Dodge),
    (10, GrainBlendMode::Burn),
    (11, GrainBlendMode::Overlay),
    (19, GrainBlendMode::Darken),
    (20, GrainBlendMode::HardMix),
    (27, GrainBlendMode::Height),
    (28, GrainBlendMode::LinearHeight),
    (30, GrainBlendMode::Height),
    (31, GrainBlendMode::LinearHeight),
    (34, GrainBlendMode::Darken),
];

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

#[derive(Clone, Copy)]
enum TipStandIn {
    Round { hardness: f32 },
    Image(&'static str),
}

const TIP_STAND_INS: &[(TipStandIn, &[&str])] = &[
    (TipStandIn::Round { hardness: 1.0 }, &["blank"]),
    (TipStandIn::Round { hardness: 0.95 }, &["hard"]),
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
    stand_in_tip: bool,
    stand_in_grain: bool,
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
        self.stand_in_tip |= other.stand_in_tip;
        self.stand_in_grain |= other.stand_in_grain;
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
    let number = |key: &str| root.raw(key).and_then(archive_number);
    let switched_on = |key: &str| matches!(number(key), Some(v) if v >= 0.5);
    let text = |key: &str| archive_text(root, key);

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
        flags.stand_in_tip = true;
        match best_stand_in(stock, TIP_STAND_INS).unwrap_or(TipStandIn::Image(ROUGH_BLOB_TIP_ASSET)) {
            TipStandIn::Round { hardness } => {
                analytic_round = true;
                settings.insert("hardness".into(), hardness);
            }
            TipStandIn::Image(asset) => {
                tip = SavedBrushTip::Image { asset: asset.into() };
            }
        }
    } else {
        analytic_round = true;
        settings.insert("hardness".into(), 1.0);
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
    let authored_max_size = number("maxSize").map(|v| v.max(0.0) as f32);
    let raw_max_size = authored_max_size.unwrap_or(1.0);
    let raw_min_size = number("minSize").map(|v| v.max(0.0) as f32);
    let unit = SIZE_UNIT_PX * if analytic_round { ANALYTIC_UNIT_SCALE } else { 1.0 };
    let (lower_px, upper_px) = resolve_size_bounds_px(spacing, analytic_round, raw_max_size, raw_min_size);
    let paint_pair = tool_pairs[ToolSlot::Paint as usize].unwrap_or_else(|| ToolSliderPair::preview_fallback(preview_size));
    let size = slider_diameter_px(lower_px, upper_px, paint_pair.size);
    settings.insert("curve_evaluator".into(), f32::from(CurveEvaluator::NaturalTable as u8));
    settings.insert("size".into(), size);
    if let Some(min_raw) = raw_min_size {
        settings.insert("min_size".into(), (unit * min_raw).min(layer_core::MAX_BRUSH_DIAMETER));
    }
    if let Some(max_raw) = authored_max_size {
        settings.insert("max_size".into(), (unit * max_raw).clamp(0.5, layer_core::MAX_BRUSH_DIAMETER));
    }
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
    let responses = load_responses(root, inherit_longitudinal)?;
    for (&channel, knots) in &responses {
        curves.insert(BrushCurveKey::from_response_channel(channel), CurveChoice::Points(knots.clone()));
    }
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
    if let Some(falloff) = number("dynamicsFalloff").filter(|&v| v > 0.0) {
        let gap = (f64::from(size) * f64::from(settings.get("spacing").copied().unwrap_or(1.0)).max(0.005)).max(0.25);
        let (steps, points) = procreate_fall_off(falloff.min(1.0), gap);
        settings.insert("fade_steps".into(), steps);
        settings.insert("opacity@fade".into(), 1.0);
        curves.insert(BrushCurveKey::Input(PenInput::Fade), CurveChoice::Points(points));
    }

    let roundness = number("shapeRoundness").unwrap_or(1.0).clamp(0.02, 1.0) as f32;
    settings.insert("roundness".into(), roundness);
    let angle = number("shapeAngle").unwrap_or(0.0) as f32 + orientation_turn(SHAPE_ORIENTATION_TURNS, number("shapeOrientation"));
    settings.insert("angle".into(), normalize_angle_radians(angle));
    if let Some(sc) = number("shapeScatter") {
        let rot_jit = ((sc as f32) * 0.5).clamp(0.0, 1.0);
        if rot_jit > 0.0 {
            settings.insert("rotation_jitter".into(), rot_jit);
        }
    }
    if let Some(cnt) = number("shapeCount") {
        let count = ((cnt * 15.0).floor() + 1.0).clamp(1.0, f64::from(MAX_BRUSH_STAMP_COUNT)) as f32;
        if count > 1.0 {
            settings.insert("count".into(), count);
        }
    }
    if let Some(cj) = number("shapeCountJitter").filter(|&v| v > 0.0) {
        settings.insert("count_jitter".into(), (cj as f32).clamp(0.0, 1.0));
    }
    if switched_on("shapeFlipXJitter") {
        settings.insert("flip_x".into(), 0.5);
    }
    if switched_on("shapeFlipYJitter") {
        settings.insert("flip_y".into(), 0.5);
    }
    let follow = if switched_on("shapeAzimuth") {
        2.0
    } else if number("shapeRotation").is_some_and(|v| v.abs() >= 0.5)
        || number("shapeRollMode").is_some_and(|v| v.round() as i64 == 1)
    {
        1.0
    } else if switched_on("shapeRoll") {
        3.0
    } else {
        0.0
    };
    settings.insert("angle_follow".into(), follow);
    if switched_on("shapeRandomise") {
        settings.insert("angle@stroke_random".into(), 1.0);
    }

    let min_op = number("minOpacity").map_or(0.0, sat_f32);
    let max_op = number("maxOpacity").map_or(1.0, sat_f32);
    let glazed_flow = number("dynamicsGlazedFlow").map_or(1.0, sat_f32).clamp(0.01, 1.0);
    let clamped_max_op = max_op.clamp(min_op.max(0.01), 1.0);
    let flow_at_full = (min_op + (clamped_max_op - min_op) * glazed_flow).clamp(0.01, 1.0).powf(OPACITY_FLOW_EXPONENT);
    settings.insert("opacity".into(), paint_pair.opacity);
    settings.insert("min_opacity".into(), min_op);
    settings.insert("max_opacity".into(), max_op);
    settings.insert("flow".into(), flow_at_full);

    let (overlap, recursive_mixing, clear_dilution) = decode_transfer(&number);
    settings.insert("overlap".into(), overlap as u8 as f32);

    let saved_blend = number("extendedBlend2").or_else(|| number("extendedBlend")).or_else(|| number("blendMode"));
    if let Some(mode) = saved_blend.and_then(|id| procreate_blend(&PROCREATE_BRUSH_BLENDS, id)) {
        settings.insert("blend_mode".into(), mode as u8 as f32);
    }
    let shape_filter_raw = number("shapeFilter");
    let shape_sharp = shape_filter_raw.is_some_and(|v| v < 0.5);
    let classic_tip_lod = !shape_sharp && shape_filter_raw.is_some() && switched_on("shapeFilterMode");
    settings.insert("anti_aliasing".into(), if shape_sharp { 0.0 } else { 1.0 });
    let sharp_grain = number("textureFilter").is_some_and(|v| v < 0.5);

    if switched_on("alphaThreshold") {
        let amt = number("alphaThresholdAmount").map_or(0.0, sat_f32);
        settings.insert("alpha_threshold".into(), amt);
        settings.insert("alpha_cutoff_mode".into(), f32::from(AlphaCutoffMode::Hard as u8));
    }
    if let Some(wet) = number("wetEdgesAmount").filter(|&v| v > 0.0) {
        settings.insert("wet_edge".into(), wet.clamp(0.0, 1.0) as f32);
        flags.edges_approx = true;
    }
    if let Some(burnt) = number("burntEdgesAmount").filter(|&v| v > 0.0) {
        settings.insert("burnt_edge".into(), burnt.clamp(0.0, 1.0) as f32);
        flags.edges_approx = true;
    }

    let raw_dilution = if clear_dilution { 0.0 } else { number("dynamicsMix").map_or(0.0, signed_f32) };
    let dilution = raw_dilution.max(0.0);
    if dilution > 0.0 {
        let charge = number("dynamicsLoad").unwrap_or(0.5).clamp(0.0, 1.0) as f32;
        let attack = number("dynamicsPressureMix").unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        settings.insert("dilution".into(), dilution);
        if dilution >= 1.0 && charge <= 0.0 && attack <= 0.0 {
            settings.insert("charge".into(), 0.0);
            settings.insert("attack".into(), 0.0);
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

    let grain_bundled = text("bundledGrainPath");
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
        && let Some(paper_id) = best_stand_in(stock, GRAIN_STAND_INS).unwrap_or(Some(DEFAULT_PAPER))
    {
        flags.stand_in_grain = true;
        texture = Some(SavedBrushTexture::Image { asset: paper_asset_id(paper_id) });
    }

    if texture.is_some() {
        let depth = number("grainDepth").unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        settings.insert("grain_depth".into(), depth);
        let scale = number("textureScale").filter(|&v| v > 0.0).map(|v| v as f32);
        if scale.is_some() || reduced != 1.0 {
            settings.insert("grain_scale".into(), (scale.unwrap_or(1.0) * reduced).clamp(0.05, 16.0));
        }
        let placement = match number("textureApplication").map(|v| v.round() as i64) {
            Some(1) => GrainPlacement::PerStroke,
            _ => GrainPlacement::Moving,
        };
        settings.insert("grain_placement".into(), placement as u8 as f32);
        let moving = placement == GrainPlacement::Moving;
        if number("textureApplication") == Some(0.0)
            && number("grainDepth") == Some(1.0)
            && number("grainDepthMinimum") == Some(0.0)
            && number("textureDepthTilt") == Some(0.0)
            && !responses.contains_key(&ResponseChannel::GrainDepth)
            && let Some(jitter) = number("grainDepthJitter").filter(|v| *v > 0.0 && *v <= 1.0)
        {
            settings.insert("grain_depth@random".into(), jitter as f32);
        }
        let follows_size = (number("textureApplication") == Some(0.0) && depth > 0.0 && !responses.contains_key(&ResponseChannel::GrainZoom))
            .then(|| number("textureZoom"))
            .flatten()
            .filter(|z| (0.0..=1.0).contains(z));
        if let Some(zoom) = follows_size {
            if zoom < 1.0 {
                settings.insert("grain_grows".into(), (1.0 - zoom) as f32);
            }
        } else if moving && let Some(zoom) = number("textureZoom").filter(|&v| v > 0.0) {
            settings.insert("grain_grows".into(), (zoom as f32).clamp(0.0, 1.0));
        }
        let (orientation, saved_orientation) = match (number("grainOrientation"), number("textureOrientation"), placement) {
            (None, Some(texture), GrainPlacement::PerStroke) => (TEXTURIZED_BEFORE_GRAIN_ORIENTATION, Some(texture)),
            (grain, texture, _) => (GRAIN_ORIENTATION, grain.or(texture)),
        };
        let orientation_angle = orientation_turn(orientation.turns, saved_orientation);
        let turns_with_stroke = (number("textureApplication") == Some(0.0) && depth > 0.0)
            .then(|| number("textureRotation"))
            .flatten()
            .filter(|v| *v != 0.0 && (-1.0..=1.0).contains(v));
        if let Some(turns) = turns_with_stroke {
            settings.insert("grain_turns".into(), turns as f32);
        }
        let grain_rot = if turns_with_stroke.is_some() { 0.0 } else { number("textureRotation").unwrap_or(0.0) as f32 } + orientation_angle;
        if grain_rot.abs() > 1e-4 {
            settings.insert("grain_rotation".into(), normalize_angle_radians(grain_rot));
        }
        if orientation.honours_inversion && switched_on("textureInverted") {
            settings.insert("grain_invert".into(), 1.0);
        }
        if moving && number("textureOffsetJitter").is_none_or(|v| v >= 0.5) {
            settings.insert("grain_new_position".into(), 1.0);
        }
        if let Some(br) = number("textureBrightness") {
            settings.insert("grain_brightness".into(), (br as f32).clamp(-1.0, 1.0));
        }
        if let Some(ct) = number("textureContrast") {
            settings.insert("grain_contrast".into(), (ct as f32).clamp(-1.0, 1.0));
        }
        let grain_mode = number("grainBlendModeExtended")
            .or_else(|| number("grainBlendMode"))
            .and_then(|saved| procreate_blend(&PROCREATE_GRAIN_BLENDS, saved))
            .unwrap_or(GrainBlendMode::Multiply);
        settings.insert("grain_mode".into(), grain_mode as u8 as f32);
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
        if let Some(v) = number(src).filter(|&v| v > 0.0) {
            settings.insert(dst.into(), (v as f32).clamp(0.0, 1.0));
        }
    }
    let lighter_only = |light: &str, dark: &str| (number(dark) == Some(0.0)).then(|| number(light)).flatten().filter(|v| *v > 0.0 && *v <= 1.0).map(|v| v as f32);
    let either = |light: &str, dark: &str| Some(number(light).unwrap_or(0.0).max(number(dark).unwrap_or(0.0)).clamp(0.0, 1.0) as f32).filter(|v| *v > 0.0);
    let one_copy = settings.get("count").is_none_or(|&count| count <= 1.0);
    if one_copy && !responses.contains_key(&ResponseChannel::LightnessJitter) && let Some(light) = lighter_only("dynamicsJitterLightness", "dynamicsJitterDarkness") {
        settings.insert("stamp_lightness_jitter@random".into(), light);
    } else if let Some(stamp_lit) = either("dynamicsJitterLightness", "dynamicsJitterDarkness") {
        settings.insert("stamp_lightness_jitter".into(), stamp_lit);
    }
    if let Some(light) = lighter_only("dynamicsJitterStrokeLightness", "dynamicsJitterStrokeDarkness") {
        settings.insert("stamp_lightness_jitter@stroke_random".into(), light);
    } else if let Some(stroke_lit) = either("dynamicsJitterStrokeLightness", "dynamicsJitterStrokeDarkness") {
        settings.insert("stroke_lightness_jitter".into(), stroke_lit);
    }
    if let Some(min_r) = number("dynamicsPressureShapeRoundnessMinimum") {
        let amt = (1.0 - min_r).clamp(0.0, 1.0) as f32;
        if amt > 0.0 {
            settings.insert("roundness@pressure".into(), amt);
        }
    }
    if let Some(min_r) = number("dynamicsTiltShapeRoundnessMinimum") {
        let amt = (1.0 - min_r).clamp(0.0, 1.0) as f32;
        if amt > 0.0 {
            settings.insert("roundness@tilt".into(), amt);
        }
    }

    let speed_keys: Vec<&'static str> = ["size@speed", "opacity@speed"].into_iter().filter(|key| settings.contains_key(*key)).collect();
    if !speed_keys.is_empty() {
        let slower = procreate_speed_curve(|fast| 1.0 - fast);
        let speed_op = number("dynamicsSpeedOpacity").unwrap_or(0.0).clamp(0.0, 1.0) as f32;
        let eased_op = (speed_op > 0.0).then(|| {
            settings.insert("opacity@speed".into(), 1.0);
            procreate_speed_curve(|fast| {
                let ranged = (min_op + (clamped_max_op - min_op) * glazed_flow * (1.0 - speed_op * fast).clamp(0.0, 1.0)).clamp(0.01, 1.0);
                (ranged.powf(OPACITY_FLOW_EXPONENT) / flow_at_full.max(1e-5)).clamp(0.0, 1.0)
            })
        });
        let shared = if speed_keys.iter().all(|key| *key == "opacity@speed")
            && let Some(eased) = eased_op.as_deref()
        {
            eased
        } else {
            slower.as_slice()
        };
        curves.extend(input_curves(PenInput::Speed, Some(shared),
            speed_keys.iter().map(|&key| {
                let pts = if key == "opacity@speed" && let Some(eased) = eased_op.as_deref() {
                    eased
                } else {
                    slower.as_slice()
                };
                (key, pts)
            })));
    }
    let tilt_angle = |key: &str| number(key).or_else(|| number("dynamicsTiltAngle")).unwrap_or(0.0) as f32;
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

    let max_size_preview = raw_max_size.clamp(0.01, 16.0);
    let least = raw_min_size.unwrap_or(0.0).clamp(0.0, max_size_preview) * unit;
    let small = if max_size_preview < SMALL_PREVIEW_UNITS { (0.1 - max_size_preview.min(0.08)) * 9.5 } else { 0.0 };
    let speed_size = 0.3 * number("dynamicsSpeedSize").unwrap_or(0.0).abs() as f32;
    let share = (speed_size + small + preview_size / (max_size_preview / 2.0).max(1.0)).clamp(0.0, 1.0);
    let upright = 1.0 - settings.get("size@tilt").copied().unwrap_or(0.0);
    let canvas_scale = layer_ui::PREVIEW_CANVAS[1] as f32 / layer_ui::PROCREATE_PREVIEW_CANVAS[1];
    let preview = layer_ui::BrushPreview {
        size: (least + (max_size_preview * unit - least) * share) * canvas_scale / upright.max(0.01),
        pressure_min: number("previewPressureMinimum").unwrap_or(0.0) as f32,
        pressure_scale: number("previewPressureScale").unwrap_or(1.0) as f32,
        tilt_angle: switched_on("previewTiltEnabled").then(|| number("previewTiltAngleOffset").unwrap_or(0.0) as f32),
        wet_mix: number("previewWetMixEnabled").is_none_or(|v| v >= 0.5),
    };
    settings.extend(preview.clamped().settings().map(|(key, value)| (key.to_owned(), value)));

    let taper_start = number("pencilTaperStartLength")
        .or_else(|| number("taperStartLength"))
        .unwrap_or(0.0)
        .clamp(0.0, f64::from(BrushTaper::MAX_PROPORTIONAL_SHARE)) as f32;
    let taper_end = number("pencilTaperEndLength")
        .or_else(|| number("taperEndLength"))
        .unwrap_or(0.0)
        .clamp(0.0, f64::from(BrushTaper::MAX_PROPORTIONAL_SHARE)) as f32;
    let taper_size = number("pencilTaperSize")
        .or_else(|| number("taperSize"))
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;
    if (taper_start > 0.0 || taper_end > 0.0) && taper_size > 0.0 {
        settings.insert("taper".into(), TaperMode::Proportional as u8 as f32);
        settings.insert("taper_start_share".into(), taper_start);
        settings.insert("taper_end_share".into(), taper_end);
        settings.insert("taper_pointiness".into(), taper_size);
    } else if ["pencilTaper", "taper"].into_iter().all(|prefix| {
        let field = |name: &str| number(&format!("{prefix}{name}")).filter(|v| (0.0..=1.0).contains(v));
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
    for (ch, en, ang) in [
        (TiltGateChannel::ScatterAcross, lateral_tilt, lateral_tilt_angle),
        (TiltGateChannel::ScatterAlong, longitudinal_tilt, longitudinal_tilt_angle),
    ] {
        if en || ang.is_some() { tilt_gates.insert(ch, TiltGate { enabled: en, angle: ang }); }
    }
    let options = BrushOptions {
        spacing_caps_size: true, tool_pairs, finger_pressure, spacing_speed, legacy_spacing_stride,
        recursive_mixing, global_tilt_angle, tilt_gates, classic_tip_lod, sharp_grain,
        preview: Some(StrokePreviewParams {
            stamp: switched_on("stamp"), size: preview_size,
            pressure_min: number("previewPressureMinimum").map_or(0.0, signed_f32),
            pressure_scale: number("previewPressureScale").map_or(0.5, |v| signed_f32(v / 2.0)),
            tilt_enabled: switched_on("previewTiltEnabled"),
            tilt_offset: number("previewTiltAngleOffset").map_or(0.0, signed_f32),
            wet_mix: switched_on("previewWetMixEnabled"),
        }),
        motion,
        lane_response,
        screen_size: false,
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
        options: (!options.is_default()).then_some(options),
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
    if flags.stand_in_tip || flags.stand_in_grain {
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
