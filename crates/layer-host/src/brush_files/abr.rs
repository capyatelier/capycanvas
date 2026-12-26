use super::values::{self, Values};
use super::{
    Assets, BrushJobBudget, FALLING_CURVE, LINEAR_CURVE, ReadBrushArchive, ReadBrushes, check_cancelled, ensure_folder_set, finish_import,
    imported_brush, input_curves, largest_brush_size, lossless_png, named, normalize_angle_radians, paper_extent, push_note, stamp_brush_base, start_from_flattest_tip,
    store_texture_asset, store_tip_asset, texture_scale_factor,
};
use layer_core::color::SampleDepth;
use layer_core::color::source::SourceChannels;
use layer_core::paper::paper_id_from_asset;
use layer_core::recipe::{Effect, How, Input, Join, Recipe, Rule, When, beside};
use layer_core::tip_masks::{decode_tip_png, encode_tip_png, tip_id_from_asset};
use layer_core::{
    BrushAccumulation, BrushBlendMode, BrushSensor, BrushSnapshot, BrushTarget,
    BrushTip, GrainBlendMode, GrainPlacement, MAX_BRUSH_SCATTER_DIAMETERS, SCATTER_DYNAMIC_DIAMETERS,
};
use layer_ui::brush_library::SET_NAME_LIMIT;
use layer_ui::brush_pack::{
    BrushArchiveKind, BrushArchiveManifest, BrushImportNote, BrushImportRefusal, BrushPack, PackBrush,
};
use layer_ui::paper_library::{BrushAssetKind, stored_paper};
use layer_ui::{BrushCurveKey, CurveChoice, PenInput, SavedBrushTexture, SavedBrushTip};
use psd_format::PsdError;
use psd_format::abr::{AbrFile, AbrSample, LegacyTip, parse_within, write_v6_folders};
use psd_format::descriptor::{Descriptor, Id, UnicodeString, Value};
use psd_format::patterns::PsdPattern;
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::AtomicBool;

const FULL_SCATTER_DIAMETERS: f32 = 0.5;
const MAX_ABR_SCATTER: f32 = 10.0;
const JITTER_ALONE_REACH: f32 = 0.75;
const WET_EDGES_MIDDLE: f32 = 0.6;
const FULL_LEAN_OF_PEN_LYING_DOWN: f32 = std::f32::consts::FRAC_2_PI;
const FULL_ANGLE_JITTER_TURN: f32 = 0.5;
const PHOTOSHOP_SOFT_ROUND_CORE: f32 = 0.13;
const PHOTOSHOP_ROUND_HARDNESS_BEND: f32 = 0.52;

fn photoshop_hardness(hardness: f32) -> f32 {
    let h = hardness.clamp(0.0, 1.0);
    let curve = h / (PHOTOSHOP_ROUND_HARDNESS_BEND + (1.0 - PHOTOSHOP_ROUND_HARDNESS_BEND) * h);
    (PHOTOSHOP_SOFT_ROUND_CORE + (1.0 - PHOTOSHOP_SOFT_ROUND_CORE) * curve).clamp(0.0, 1.0)
}

fn capy_hardness_to_abr(hardness: f32) -> f32 {
    let t = ((hardness.clamp(0.0, 1.0) - PHOTOSHOP_SOFT_ROUND_CORE) / (1.0 - PHOTOSHOP_SOFT_ROUND_CORE)).clamp(0.0, 1.0);
    (PHOTOSHOP_ROUND_HARDNESS_BEND * t / (1.0 - (1.0 - PHOTOSHOP_ROUND_HARDNESS_BEND) * t)).clamp(0.0, 1.0)
}

fn desc_obj<'a>(d: &'a Json, key: &str) -> Option<&'a Json> { d.get(key).filter(|inner| inner.get("_class").is_some()) }

fn pixel_size_limit(brsh: &Json) -> f32 {
    if brsh["Dmtr"]["unit"] == "#Pxl" { largest_brush_size() } else { 2048.0 }
}

fn desc_num(d: &Json, key: &str) -> Option<f64> {
    let number = d.get(key)?;
    number.get("value").unwrap_or(number).as_f64()
}

fn desc_pct(d: &Json, key: &str) -> Option<f32> {
    desc_num(d, key).map(|v| (v / 100.0) as f32).filter(|v| v.is_finite())
}

fn desc_bool(d: &Json, key: &str) -> Option<bool> { d.get(key)?.as_bool() }

fn desc_text(d: &Json, key: &str) -> Option<String> { d.get(key)?.as_str().map(str::to_owned) }

fn desc_enum(d: &Json, key: &str) -> Option<String> { d.get(key)?.get("value")?.as_str().map(str::to_owned) }

fn scatter_reach(brush: &Json) -> f32 {
    let scatter = desc_obj(brush, "scatterDynamics").and_then(|v| desc_pct(v, "jitter")).unwrap_or(0.0);
    (scatter * FULL_SCATTER_DIAMETERS).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS)
}

fn dynamic_spec(d: Option<&Json>) -> (i32, f32, f32, u32) {
    let Some(v) = d else { return (0, 0.0, 0.0, 0) };
    let ctrl = desc_num(v, "bVTy").map_or(0, |n| n as i32);
    let jitter = desc_pct(v, "jitter").unwrap_or(0.0).clamp(0.0, 1.0);
    let min = desc_pct(v, "Mnm ").unwrap_or(0.0).clamp(0.0, 1.0);
    let fade = desc_num(v, "fStp").map_or(0, |n| n.clamp(0.0, 10_000.0).round() as u32);
    (ctrl, jitter, min, fade)
}

fn abr_blend_mode(code: &str) -> Option<BrushBlendMode> {
    Some(match code {
        "Nrml" | "normal" => BrushBlendMode::Normal,
        "Mltp" | "multiply" => BrushBlendMode::Multiply,
        "Scrn" | "screen" => BrushBlendMode::Screen,
        "linearDodge" | "Add " => BrushBlendMode::Add,
        "Sbtr" | "subtract" => BrushBlendMode::Subtract,
        "Drkn" | "darken" => BrushBlendMode::Darken,
        "Lghn" | "lighten" => BrushBlendMode::Lighten,
        "Ovrl" | "overlay" => BrushBlendMode::Overlay,
        "Bhnd" | "behind" => BrushBlendMode::Behind,
        "SftL" | "softLight" => BrushBlendMode::SoftLight,
        "Clr " | "color" => BrushBlendMode::Color,
        "CBrn" | "colorBurn" => BrushBlendMode::ColorBurn,
        "linearBurn" => BrushBlendMode::LinearBurn,
        "CDdg" | "colorDodge" => BrushBlendMode::ColorDodge,
        "HrdL" | "hardLight" => BrushBlendMode::HardLight,
        "vividLight" => BrushBlendMode::VividLight,
        "linearLight" => BrushBlendMode::LinearLight,
        "pinLight" => BrushBlendMode::PinLight,
        "hardMix" => BrushBlendMode::HardMix,
        "Dfrn" | "difference" => BrushBlendMode::Difference,
        "Xclu" | "exclusion" => BrushBlendMode::Exclusion,
        "divide" => BrushBlendMode::Divide,
        "H   " | "hue" => BrushBlendMode::Hue,
        "Strt" | "saturation" => BrushBlendMode::Saturation,
        "Lmns" | "luminosity" => BrushBlendMode::Luminosity,
        _ => return None,
    })
}

fn capy_blend_to_abr(mode: BrushBlendMode) -> &'static str {
    match mode {
        BrushBlendMode::Normal => "Nrml",
        BrushBlendMode::Multiply => "Mltp",
        BrushBlendMode::Screen => "Scrn",
        BrushBlendMode::Add => "linearDodge",
        BrushBlendMode::Subtract => "Sbtr",
        BrushBlendMode::Darken => "Drkn",
        BrushBlendMode::Lighten => "Lghn",
        BrushBlendMode::Overlay => "Ovrl",
        BrushBlendMode::Behind => "Bhnd",
        BrushBlendMode::SoftLight => "SftL",
        BrushBlendMode::Color => "Clr ",
        BrushBlendMode::ColorBurn => "CBrn",
        BrushBlendMode::LinearBurn => "linearBurn",
        BrushBlendMode::ColorDodge => "CDdg",
        BrushBlendMode::HardLight => "HrdL",
        BrushBlendMode::VividLight => "vividLight",
        BrushBlendMode::LinearLight => "linearLight",
        BrushBlendMode::PinLight => "pinLight",
        BrushBlendMode::HardMix => "hardMix",
        BrushBlendMode::Difference => "Dfrn",
        BrushBlendMode::Exclusion => "Xclu",
        BrushBlendMode::Divide => "divide",
        BrushBlendMode::Hue => "H   ",
        BrushBlendMode::Saturation => "Strt",
        BrushBlendMode::Luminosity => "Lmns",
        BrushBlendMode::DarkerColor => "dkCl",
        BrushBlendMode::LighterColor => "lgCl",
        BrushBlendMode::Shade => "Nrml",
    }
}

fn abr_grain_mode(code: Option<&str>) -> GrainBlendMode {
    match code {
        Some("CBrn" | "colorBurn" | "linearBurn") => GrainBlendMode::Burn,
        Some("CDdg" | "colorDodge" | "linearDodge") => GrainBlendMode::Dodge,
        Some("Ovrl" | "overlay") => GrainBlendMode::Overlay,
        Some("Drkn" | "darken") => GrainBlendMode::Darken,
        Some("hardMix") => GrainBlendMode::HardMix,
        _ => GrainBlendMode::Multiply,
    }
}

const PHOTOSHOP_HEIGHT_REACH: f32 = 12.0;
const SHALLOW_HEIGHT_REACH: f32 = 1.6;

fn grain_contrast(steepness: f32) -> f32 { if steepness > 1.0 { (1.0 - 1.0 / steepness) / 0.9 } else { steepness - 1.0 } }

#[derive(Clone, Copy)]
struct GrainLevels { inverted: bool, steepness: f32, shift: f32 }

impl GrainLevels {
    fn of_photoshop(preset: &Json) -> Self {
        let share = |key, least, most, whole| (desc_num(preset, key).unwrap_or(0.0).clamp(least, most) / whole) as f32;
        let (brightness, contrast) = (share("textureBrightness", -150.0, 150.0, 255.0), share("textureContrast", -50.0, 100.0, 100.0));
        let inverted = desc_bool(preset, "InvT") == Some(true);
        let steepness = if contrast > 0.0 { 1.0 / (1.0 - contrast.min(0.9)) } else { 1.0 + contrast };
        let shift = brightness * steepness.max(1.0);
        Self { inverted, steepness, shift: if inverted { -shift } else { shift } }
    }

    fn to_photoshop(grain: &layer_core::BrushGrain) -> [i32; 2] {
        let contrast = if grain.contrast > 0.0 { 0.9 * grain.contrast } else { grain.contrast };
        let shift = if grain.invert { -grain.brightness } else { grain.brightness };
        [(shift * (1.0 - contrast.max(0.0)) * 255.0).clamp(-150.0, 150.0), (contrast * 100.0).max(-50.0)].map(|level| level.round() as i32)
    }

    fn swapped(self, stretch: f32, lift: f32) -> Self {
        Self { inverted: !self.inverted, steepness: self.steepness * stretch, shift: 0.5 - stretch * (0.5 + self.shift) + lift }
    }
}

fn grain_response(code: Option<&str>, depth: f32, levels: GrainLevels) -> (GrainBlendMode, f32, GrainLevels) {
    let reach = PHOTOSHOP_HEIGHT_REACH * (depth * 255.0).round() / 255.0;
    match code {
        Some("Sbtr" | "subtract") => (GrainBlendMode::Subtract, depth, levels.swapped(1.0, 0.0)),
        Some("linearHeight") if reach < SHALLOW_HEIGHT_REACH => (GrainBlendMode::Multiply, 1.0, levels.swapped(reach.min(1.0), reach - 1.0)),
        Some("Hght" | "height") if reach < SHALLOW_HEIGHT_REACH => (GrainBlendMode::Subtract, 1.0, levels.swapped(1.0, reach - 1.0)),
        Some("Hght" | "height" | "linearHeight") => {
            let headroom = reach.min(5.0) - 1.0;
            (GrainBlendMode::Height, headroom / 4.0, levels.swapped(1.0 / headroom, 0.0))
        }
        _ => (abr_grain_mode(code), depth, levels),
    }
}

pub(super) fn sample_to_u8(sample: &AbrSample, flip_x: bool, flip_y: bool) -> Vec<u8> {
    let (w, h) = (sample.width as usize, sample.height as usize);
    let n = w.saturating_mul(h);
    if !flip_x && !flip_y && sample.depth == 8 {
        return sample.data.get(..n).unwrap_or(&sample.data).to_vec();
    }
    let read = |x: usize, y: usize| -> u8 {
        let i = y * w + x;
        if sample.depth == 16 {
            sample.data.get(i * 2..i * 2 + 2)
                .map_or(0, |b| ((u32::from(u16::from_be_bytes([b[0], b[1]])) * 255 + 32767) / 65535) as u8)
        } else {
            sample.data.get(i).copied().unwrap_or(0)
        }
    };
    let mut out = vec![0u8; n];
    for y in 0..h {
        let sy = if flip_y { h - 1 - y } else { y };
        for x in 0..w {
            let sx = if flip_x { w - 1 - x } else { x };
            out[y * w + x] = read(sx, sy);
        }
    }
    out
}

pub(super) fn pattern_to_gray(p: &PsdPattern) -> Option<(u32, u32, Vec<u8>)> {
    let (sw, sh) = (p.width as usize, p.height as usize);
    if sw == 0 || sh == 0 { return None; }
    let row_bytes = match p.depth {
        1 => sw.div_ceil(8),
        8 => sw,
        16 => sw.checked_mul(2)?,
        32 => sw.checked_mul(4)?,
        _ => return None,
    };
    let min_bytes = row_bytes.checked_mul(sh)?;
    let need_channels = match p.mode { 3 => 3, 4 => 4, _ => 1 };
    if p.channels.len() < need_channels || p.channels[..need_channels].iter().any(|c| c.len() < min_bytes) {
        return None;
    }
    if p.mode == 2 && p.palette.as_deref().is_none_or(|pal| pal.len() < 3) { return None; }
    let (dw, dh) = paper_extent(p.width, p.height);
    let sample_plane = |ch: &[u8], sx: usize, sy: usize| -> f32 {
        let idx = sy * sw + sx;
        match p.depth {
            8 => f32::from(ch[idx]) / 255.0,
            16 => f32::from(u16::from_be_bytes([ch[idx * 2], ch[idx * 2 + 1]])) / 65535.0,
            32 => f32::from_be_bytes([ch[idx * 4], ch[idx * 4 + 1], ch[idx * 4 + 2], ch[idx * 4 + 3]]).clamp(0.0, 1.0),
            1 if (ch[sy * row_bytes + sx / 8] >> (7 - sx % 8)) & 1 != 0 => 1.0,
            _ => 0.0,
        }
    };
    let alpha = p.alpha.as_deref().filter(|a| matches!(p.depth, 8 | 16) && a.len() >= min_bytes);
    let palette = p.palette.as_deref();
    let (dw_u, dh_u) = (dw as usize, dh as usize);
    let mut pixels = Vec::with_capacity(dw_u.checked_mul(dh_u)?);
    for oy in 0..dh_u {
        let sy = ((oy as u64 * sh as u64) / dh_u as u64) as usize;
        for ox in 0..dw_u {
            let sx = ((ox as u64 * sw as u64) / dw_u as u64) as usize;
            let g = match p.mode {
                3 => 0.299 * sample_plane(&p.channels[0], sx, sy)
                    + 0.587 * sample_plane(&p.channels[1], sx, sy)
                    + 0.114 * sample_plane(&p.channels[2], sx, sy),
                2 => {
                    let pal = palette?;
                    let k = usize::from(p.channels[0].get(sy * sw + sx).copied().unwrap_or(0)) * 3;
                    let c = |o: usize| f32::from(pal.get(k + o).copied().unwrap_or(0)) / 255.0;
                    0.299 * c(0) + 0.587 * c(1) + 0.114 * c(2)
                }
                4 => ((0.299 * sample_plane(&p.channels[0], sx, sy)
                    + 0.587 * sample_plane(&p.channels[1], sx, sy)
                    + 0.114 * sample_plane(&p.channels[2], sx, sy))
                    * sample_plane(&p.channels[3], sx, sy))
                .clamp(0.0, 1.0),
                _ => sample_plane(&p.channels[0], sx, sy),
            };
            let out = match alpha {
                Some(a) => {
                    let av = sample_plane(a, sx, sy);
                    av * g + (1.0 - av)
                }
                None => g,
            };
            pixels.push((out.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
    Some((dw, dh, pixels))
}

fn sampled_tip(
    sample: &AbrSample, (flip_x, flip_y): (bool, bool),
    cache: &mut HashMap<(String, bool, bool), (String, bool)>,
    assets: &mut Assets,
    budget: &mut BrushJobBudget,
) -> Result<(String, bool), BrushImportRefusal> {
    let key = (sample.id.clone(), flip_x, flip_y);
    if let Some(hit) = cache.get(&key) { return Ok(hit.clone()); }
    let stored = store_tip_asset(sample.width, sample.height, &sample_to_u8(sample, flip_x, flip_y), assets, budget)?;
    cache.insert(key, stored.clone());
    Ok(stored)
}

fn dual_join(code: &str) -> Option<Join> {
    Some(match code {
        "Mltp" | "multiply" => Join::Multiply,
        "Drkn" | "darken" => Join::Darken,
        "linearBurn" => Join::LinearBurn,
        "CBrn" | "colorBurn" | "linearHeight" => Join::ColorBurn,
        "CDdg" | "colorDodge" => Join::ColorDodge,
        "Ovrl" | "overlay" => Join::Overlay,
        "hardMix" => Join::HardMix,
        _ => return None,
    })
}

fn tip_settings(settings: &mut BTreeMap<String, f32>, brsh: &Json, sample: Option<&AbrSample>) {
    let diameter = desc_num(brsh, "Dmtr").map_or_else(|| sample.map_or(24.0, |sample| sample.width.max(sample.height) as f32), |v| v as f32);
    settings.insert("size".into(), diameter.clamp(0.5, pixel_size_limit(brsh)));
    let hardness = desc_pct(brsh, "Hrdn").filter(|_| sample.is_none()).map(photoshop_hardness);
    let spacing = desc_pct(brsh, "Spcn").map(|v| v.clamp(0.005, 10.0));
    let roundness = desc_pct(brsh, "Rndn").map(|v| v.clamp(0.02, 1.0));
    let angle = desc_num(brsh, "Angl").map(|v| normalize_angle_radians(-(v as f32).to_radians()));
    let given = [("hardness", hardness), ("spacing", spacing), ("roundness", roundness), ("angle", angle)];
    settings.extend(given.into_iter().filter_map(|(key, value)| Some((key.into(), value?))));
}

fn second_settings(dual: &Json, brsh: &Json, sample: Option<&AbrSample>) -> BTreeMap<String, f32> {
    let mut settings = stamp_brush_base();
    tip_settings(&mut settings, brsh, sample);
    settings.extend([("overlap".into(), f32::from(BrushAccumulation::Flow as u8)), ("flow".into(), 1.0)]);
    settings.insert("count".into(), desc_num(dual, "Cnt ").map_or(1.0, |v| v.round().clamp(1.0, 16.0) as f32));
    if desc_bool(dual, "Flip") == Some(true) { settings.insert("flip_x".into(), 0.5); }
    if desc_bool(dual, "useScatter") == Some(true) {
        let reach = scatter_reach(dual);
        settings.insert("scatter_across".into(), reach);
        if desc_bool(dual, "bothAxes") == Some(true) { settings.insert("scatter_along".into(), reach); }
    }
    settings
}

fn falling_curve(end: f32) -> Vec<[f32; 2]> {
    if end >= 1.0 { return FALLING_CURVE.to_vec(); }
    vec![[0.0, 1.0], [end * 0.9, 0.1], [end, 0.0], [1.0, 0.0]]
}

fn apply_control(settings: &mut BTreeMap<String, f32>, fades: &mut Vec<(String, u32)>, base: &str, ctrl: i32, amount: f32, fade: u32, notes: &mut Vec<BrushImportNote>) {
    if ctrl == 0 || amount <= 0.0 { return; }
    let amount = amount.clamp(0.0, 1.0);
    match ctrl {
        1 if fade == 0 => {}
        1 => {
            let key = format!("{base}@fade");
            settings.insert(key.clone(), amount);
            fades.push((key, fade));
        }
        2 => { settings.insert(format!("{base}@pressure"), amount); }
        3 => { settings.insert(format!("{base}@tilt"), amount); }
        8 => { settings.insert(format!("{base}@twist"), amount); }
        _ => push_note(notes, BrushImportNote::AbrUnsupportedDynamics),
    }
}

fn fold_held_input(settings: &mut BTreeMap<String, f32>, suffix: &str, value: f32, size_limit: f32) -> Option<f32> {
    let tag = format!("@{suffix}");
    let keys: Vec<String> = settings.iter().filter(|(k, v)| k.ends_with(&tag) && **v > 0.0).map(|(k, _)| k.clone()).collect();
    let mut secondary_mix = None;
    for key in keys {
        let amt = settings[&key].clamp(0.0, 1.0);
        if matches!(key.as_str(), "size@pressure" | "flow@pressure") {
            settings.insert(key.clone(), 0.0);
        } else {
            settings.remove(&key);
        }
        let base = &key[..key.len() - tag.len()];
        let factor = (1.0 - amt) + amt * value;
        match base {
            "size" => {
                let s = settings.entry("size".into()).or_insert(24.0);
                *s = (*s * factor).clamp(0.5, size_limit);
            }
            "opacity" | "flow" | "grain_depth" => {
                let v = settings.entry(base.into()).or_insert(1.0);
                *v = (*v * factor).clamp(0.0, 1.0);
            }
            "roundness" => {
                let r = settings.entry("roundness".into()).or_insert(1.0);
                *r = (*r * factor).clamp(0.02, 1.0);
            }
            "count" => {
                let c = settings.entry("count".into()).or_insert(1.0);
                *c = (*c * factor).round().clamp(1.0, 16.0);
            }
            "scatter_across" | "scatter_along" => {
                let s = settings.entry(base.into()).or_insert(0.0);
                *s = (*s + amt * SCATTER_DYNAMIC_DIAMETERS * value).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS);
            }
            "angle" => {
                let a = settings.entry("angle".into()).or_insert(0.0);
                *a = normalize_angle_radians(*a - amt * std::f32::consts::TAU * value);
            }
            "stamp_secondary_jitter" => {
                let toward_second = if suffix == "twist" { value } else { 1.0 - value };
                secondary_mix = Some((secondary_mix.unwrap_or(0.0) + amt * toward_second).clamp(0.0, 1.0));
            }
            _ => {}
        }
    }
    secondary_mix
}

fn apply_brush_pose(
    preset: &Json,
    settings: &mut BTreeMap<String, f32>,
    tilt_angle: &mut bool,
    size_limit: f32,
    notes: &mut Vec<BrushImportNote>,
) -> Option<f32> {
    if desc_bool(preset, "useBrushPose") != Some(true) {
        return None;
    }
    let mut secondary_mix: Option<f32> = None;
    let mut add_mix = |m: Option<f32>| {
        if let Some(m) = m {
            secondary_mix = Some((secondary_mix.unwrap_or(0.0) + m).clamp(0.0, 1.0));
        }
    };
    if desc_bool(preset, "overridePosePressure") == Some(true) {
        let p = desc_pct(preset, "brushPosePressure").unwrap_or(1.0).clamp(0.0, 1.0);
        add_mix(fold_held_input(settings, "pressure", p, size_limit));
    }
    if desc_bool(preset, "overridePoseAngle") == Some(true) {
        let deg = desc_num(preset, "brushPoseAngle").unwrap_or(0.0).rem_euclid(360.0) as f32;
        add_mix(fold_held_input(settings, "twist", deg / 360.0, size_limit));
        if settings.get("angle_follow") == Some(&3.0) {
            settings.insert("angle_follow".into(), 0.0);
            let a = settings.entry("angle".into()).or_insert(0.0);
            *a = normalize_angle_radians(*a - deg.to_radians());
        }
    }
    let ox = desc_bool(preset, "overridePoseTiltX") == Some(true);
    let oy = desc_bool(preset, "overridePoseTiltY") == Some(true);
    if ox && oy {
        let tx = (desc_num(preset, "brushPoseTiltX").unwrap_or(0.0) * 0.9).clamp(-90.0, 90.0) as f32;
        let ty = (desc_num(preset, "brushPoseTiltY").unwrap_or(0.0) * 0.9).clamp(-90.0, 90.0) as f32;
        let lean = 1.0 - (tx.hypot(ty) / 90.0).clamp(0.0, 1.0);
        add_mix(fold_held_input(settings, "tilt", lean, size_limit));
        if *tilt_angle {
            settings.insert("angle_follow".into(), 0.0);
            *tilt_angle = false;
            if tx != 0.0 || ty != 0.0 {
                let a = settings.entry("angle".into()).or_insert(0.0);
                *a = normalize_angle_radians(*a + ty.atan2(tx) - std::f32::consts::FRAC_PI_2);
            }
        }
    } else if (ox || oy) && (*tilt_angle || settings.iter().any(|(k, v)| k.ends_with("@tilt") && *v > 0.0)) {
        push_note(notes, BrushImportNote::AbrUnsupportedDynamics);
    }
    secondary_mix
}

fn psd_refusal(err: PsdError) -> BrushImportRefusal {
    match err {
        PsdError::UnsupportedVersion(_) => BrushImportRefusal::UnsupportedVersion,
        PsdError::LimitExceeded(_) | PsdError::OutOfMemory(_) => BrushImportRefusal::MemoryBudget,
        PsdError::InvalidSignature { .. } => BrushImportRefusal::Unreadable,
        _ => BrushImportRefusal::DamagedFile,
    }
}

pub fn read_abr(bytes: &[u8], source_name: &str, budget: &mut BrushJobBudget, cancelled: &AtomicBool) -> Result<ReadBrushArchive, BrushImportRefusal> {
    check_cancelled(cancelled)?;
    budget.charge_file()?;
    budget.charge_bytes(bytes.len() as u64)?;
    let remaining = usize::try_from(budget.max_bytes.saturating_sub(budget.used_bytes)).unwrap_or(usize::MAX);
    let abr: AbrFile = parse_within(bytes, remaining).map_err(psd_refusal)?;
    let mut notes = Vec::new();
    if !abr.warnings.is_empty() {
        push_note(&mut notes, BrushImportNote::AbrDamagedSections { file: source_name.to_owned() });
    }
    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    let mut assets = Assets::new();
    let (mut imported, mut recipes) = (ReadBrushes::default(), Vec::new());
    let mut sets_by_path = HashMap::new();
    let mut tip_cache: HashMap<(String, bool, bool), (String, bool)> = HashMap::new();
    let mut pat_cache: HashMap<String, (String, f32)> = HashMap::new();
    let mut any_downsampled = false;

    if !abr.legacy.is_empty() {
        budget.charge_brushes(abr.legacy.len())?;
        for (idx, lb) in abr.legacy.iter().enumerate() {
            check_cancelled(cancelled)?;
            let mut settings = stamp_brush_base();
            let spacing = if lb.spacing == 0 { 0.25 } else { (f32::from(lb.spacing) / 100.0).clamp(0.005, 10.0) };
            settings.insert("spacing".into(), spacing);
            let mut told = json!({ "name": lb.name, "spacing": lb.spacing, "antiAlias": lb.anti_alias });
            let (name, tip) = match &lb.tip {
                LegacyTip::Computed { diameter, hardness, angle, roundness } => {
                    settings.insert("size".into(), f32::from((*diameter).max(1)).clamp(0.5, largest_brush_size()));
                    settings.insert("hardness".into(), photoshop_hardness(f32::from(*hardness) / 100.0));
                    settings.insert("roundness".into(), (f32::from(*roundness).max(2.0) / 100.0).clamp(0.02, 1.0));
                    settings.insert("angle".into(), normalize_angle_radians(-f32::from(*angle).to_radians()));
                    told["tip"] = json!({ "diameter": diameter, "hardness": hardness, "angle": angle, "roundness": roundness });
                    (format!("{} px Round", (*diameter).max(1)), SavedBrushTip::Round)
                }
                LegacyTip::Sampled(sample) => {
                    let pixels = sample_to_u8(sample, false, false);
                    let (asset, ds) = store_tip_asset(sample.width, sample.height, &pixels, &mut assets, budget)?;
                    any_downsampled |= ds;
                    settings.insert("size".into(), (sample.width.max(sample.height) as f32).clamp(0.5, 2048.0));
                    settings.insert("anti_aliasing".into(), if lb.anti_alias { 1.0 } else { 0.0 });
                    let name = if lb.name.trim().is_empty() { format!("Brush {}", idx + 1) } else { lb.name.trim().to_string() };
                    told["tip"] = json!({ "width": sample.width, "height": sample.height, "sampledData": legacy_id(idx) });
                    (name, SavedBrushTip::Image { asset })
                }
            };
            let mut brush = imported_brush(name, settings, tip);
            let recipe = imported.convert(&mut brush, &assets, budget)?;
            recipes.push(from_photoshop(recipe, told));
            manifest.brushes.push(brush);
        }
    } else {
        let samples_by_id: HashMap<&str, &AbrSample> = abr.samples.iter().map(|s| (s.id.as_str(), s)).collect();
        let patterns_by_id: HashMap<&str, &PsdPattern> = abr.patterns.iter().map(|p| (p.id.as_str(), p)).collect();
        let mut used_samples: HashSet<&str> = HashSet::new();
        let presets: Vec<Json> = abr.presets.iter().map(values::of_descriptor).collect();
        for preset in &presets {
            if let Some(id) = desc_obj(preset, "dualBrush").and_then(|d| desc_obj(d, "Brsh")).and_then(|b| desc_text(b, "sampledData"))
                && let Some((&k, _)) = samples_by_id.get_key_value(id.as_str())
            {
                used_samples.insert(k);
            }
        }
        let mut missing_tips = 0usize;
        let mut missing_patterns = 0usize;
        for (idx, preset) in presets.iter().enumerate() {
            check_cancelled(cancelled)?;
            let Some(brsh) = desc_obj(preset, "Brsh") else { continue };
            let mut settings = stamp_brush_base();
            let mut fades = Vec::new();
            let flip_x_static = desc_bool(brsh, "flipX").unwrap_or(false);
            let flip_y_static = desc_bool(brsh, "flipY").unwrap_or(false);
            let tip = if let Some(sid) = desc_text(brsh, "sampledData") {
                if let Some((&k, &sample)) = samples_by_id.get_key_value(sid.as_str()) {
                    used_samples.insert(k);
                    let (asset, ds) = sampled_tip(sample, (flip_x_static, flip_y_static), &mut tip_cache, &mut assets, budget)?;
                    any_downsampled |= ds;
                    tip_settings(&mut settings, brsh, Some(sample));
                    SavedBrushTip::Image { asset }
                } else {
                    missing_tips += 1;
                    continue;
                }
            } else {
                if brsh["_class"] == "dBrush" || brsh["_class"] == "dTips" {
                    push_note(&mut notes, BrushImportNote::AbrBristleTipsRound);
                }
                tip_settings(&mut settings, brsh, None);
                SavedBrushTip::Round
            };
            let short_side = settings["roundness"];
            if let Some(spacing) = settings.get_mut("spacing") { *spacing = (*spacing * short_side).max(0.005); }
            let mut tilt_angle = false;
            if desc_bool(preset, "useTipDynamics") == Some(true) {
                let min_diam = desc_pct(preset, "minimumDiameter").unwrap_or(0.0).clamp(0.0, 1.0);
                let (sc, sj, _, sf) = dynamic_spec(desc_obj(preset, "szVr"));
                apply_control(&mut settings, &mut fades, "size", sc, 1.0 - min_diam, sf, &mut notes);
                if sj > 0.0 { settings.insert("size@random".into(), sj.min(1.0 - min_diam)); }
                let (ac, aj, _, af) = dynamic_spec(desc_obj(preset, "angleDynamics"));
                match ac {
                    0 => {}
                    3 => {
                        settings.insert("angle_follow".into(), 2.0);
                        tilt_angle = true;
                    }
                    5 => { settings.insert("angle_follow".into(), 4.0); }
                    6 => { settings.insert("angle_follow".into(), 1.0); }
                    8 => { settings.insert("angle_follow".into(), 3.0); }
                    c => apply_control(&mut settings, &mut fades, "angle", c, 1.0, af, &mut notes),
                }
                if aj > 0.0 { settings.insert("rotation_jitter".into(), aj * FULL_ANGLE_JITTER_TURN); }
                let min_rnd = desc_pct(preset, "minimumRoundness").unwrap_or(0.0).clamp(0.0, 1.0);
                let (rc, rj, _, rf) = dynamic_spec(desc_obj(preset, "roundnessDynamics"));
                apply_control(&mut settings, &mut fades, "roundness", rc, 1.0 - min_rnd, rf, &mut notes);
                if rj > 0.0 {
                    let reach = if rc == 0 { JITTER_ALONE_REACH } else { 1.0 };
                    settings.insert("roundness@random".into(), (rj * reach).min(1.0 - min_rnd));
                }
                if desc_bool(preset, "flipX") == Some(true) { settings.insert("flip_x".into(), 0.5); }
                if desc_bool(preset, "flipY") == Some(true) { settings.insert("flip_y".into(), 0.5); }
            }
            if desc_bool(preset, "useScatter") == Some(true) {
                let (sc, _, _, sf) = dynamic_spec(desc_obj(preset, "scatterDynamics"));
                let reach = scatter_reach(preset);
                if reach > 0.0 {
                    let controlled = matches!(sc, 1 | 2 | 3 | 8);
                    if sc != 0 && !controlled { push_note(&mut notes, BrushImportNote::AbrUnsupportedDynamics); }
                    let dynamic = if controlled { (reach / SCATTER_DYNAMIC_DIAMETERS).min(1.0) } else { 0.0 };
                    let fixed = reach - dynamic * SCATTER_DYNAMIC_DIAMETERS;
                    let both = desc_bool(preset, "bothAxes") == Some(true);
                    for axis in std::iter::once("scatter_across").chain(both.then_some("scatter_along")) {
                        if fixed > 0.0 { settings.insert(axis.into(), fixed); }
                        apply_control(&mut settings, &mut fades, axis, sc, dynamic, sf, &mut notes);
                    }
                }
                let cnt = desc_num(preset, "Cnt ").map_or(1.0, |v| v.round().clamp(1.0, 16.0) as f32);
                settings.insert("count".into(), cnt);
                let (cc, cj, _, cf) = dynamic_spec(desc_obj(preset, "countDynamics"));
                if cj > 0.0 { settings.insert("count_jitter".into(), cj); }
                apply_control(&mut settings, &mut fades, "count", cc, 1.0, cf, &mut notes);
            }
            let mut texture = None;
            if desc_bool(preset, "useTexture") == Some(true) {
                if let Some(pid) = desc_obj(preset, "Txtr").and_then(|t| desc_text(t, "Idnt"))
                    && let Some(&pat) = patterns_by_id.get(pid.as_str())
                {
                    let tex_asset = if let Some(hit) = pat_cache.get(&pid) {
                        Some(hit.clone())
                    } else if let Some((w, h, gray)) = pattern_to_gray(pat) {
                        let stored = (
                            store_texture_asset(w, h, &gray, &mut assets, budget)?,
                            texture_scale_factor((pat.width, pat.height), (w, h)),
                        );
                        pat_cache.insert(pid, stored.clone());
                        Some(stored)
                    } else { None };
                    if let Some((asset, reduced)) = tex_asset {
                        texture = Some(SavedBrushTexture::Image { asset });
                        let scale = desc_pct(preset, "textureScale");
                        if scale.is_some() || reduced != 1.0 {
                            settings.insert("grain_scale".into(), (scale.unwrap_or(1.0) * reduced).clamp(0.05, 16.0));
                        }
                        let each_tip = desc_bool(preset, "TxtC");
                        let placement = if each_tip == Some(true) { GrainPlacement::CanvasFixed } else { GrainPlacement::PerStroke };
                        settings.insert("grain_placement".into(), placement as u8 as f32);
                        let mut depth = desc_pct(preset, "textureDepth").unwrap_or(1.0).clamp(0.0, 1.0);
                        let least = desc_pct(preset, "minimumDepth").unwrap_or(0.0).clamp(0.0, 1.0);
                        let (control, jitter, _, fade) = dynamic_spec(desc_obj(preset, "textureDepthDynamics").filter(|_| each_tip != Some(false)));
                        let code = desc_enum(preset, "textureBlendMode");
                        if matches!(code.as_deref(), Some("Hght" | "height" | "linearHeight")) {
                            let held = if control == 0 { 1.0 } else { 0.5 + 0.5 * least };
                            depth *= (held * (1.0 - 0.5 * jitter)).max(least);
                        } else {
                            apply_control(&mut settings, &mut fades, "grain_depth", control, 1.0 - least, fade, &mut notes);
                            if jitter > 0.0 { settings.insert("grain_depth@random".into(), jitter); }
                        }
                        let (mode, depth, levels) = grain_response(code.as_deref(), depth, GrainLevels::of_photoshop(preset));
                        settings.extend([
                            ("grain_mode".into(), f32::from(mode as u8)), ("grain_depth".into(), depth),
                            ("grain_invert".into(), f32::from(u8::from(levels.inverted))),
                            ("grain_brightness".into(), levels.shift.clamp(-1.0, 1.0)), ("grain_contrast".into(), grain_contrast(levels.steepness).clamp(-1.0, 1.0)),
                        ]);
                    }
                } else {
                    missing_patterns += 1;
                }
            }
            if desc_bool(preset, "usePaintDynamics") == Some(true) {
                let (oc, oj, omin, of) = dynamic_spec(desc_obj(preset, "opVr"));
                apply_control(&mut settings, &mut fades, "opacity", oc, 1.0 - omin, of, &mut notes);
                if oj > 0.0 { settings.insert("opacity@random".into(), oj); }
                let (fc, fj, fmin, ff) = dynamic_spec(desc_obj(preset, "prVr"));
                apply_control(&mut settings, &mut fades, "flow", fc, 1.0 - fmin, ff, &mut notes);
                if fj > 0.0 { settings.insert("flow@random".into(), fj); }
            }
            if desc_bool(preset, "useColorDynamics") == Some(true) {
                let per_tip = desc_bool(preset, "colorDynamicsPerTip").unwrap_or(true);
                let pfx = if per_tip { "stamp" } else { "stroke" };
                for (k, dst) in [("H   ", "hue_jitter"), ("Strt", "saturation_jitter"), ("Brgh", "lightness_jitter")] {
                    if let Some(v) = desc_pct(preset, k).filter(|v| *v > 0.0) {
                        settings.insert(format!("{pfx}_{dst}"), v.clamp(0.0, 1.0));
                    }
                }
                let (cc, cj, _, cf) = dynamic_spec(desc_obj(preset, "clVr"));
                if cj > 0.0 { settings.insert(format!("{pfx}_secondary_jitter"), cj); }
                if per_tip { apply_control(&mut settings, &mut fades, "stamp_secondary_jitter", cc, 1.0, cf, &mut notes); }
                if desc_pct(preset, "purity").is_some_and(|p| p.abs() > 0.01) {
                    push_note(&mut notes, BrushImportNote::AbrColorPurityLeftOff);
                }
            }
            if desc_bool(preset, "Wtdg") == Some(true) {
                settings.insert("wet_edge_strength".into(), 0.2);
                push_note(&mut notes, BrushImportNote::AbrWetEdgesApproximate);
            }
            if desc_bool(preset, "Nose") == Some(true) {
                push_note(&mut notes, BrushImportNote::AbrTipNoiseLeftOff);
            }
            if desc_bool(preset, "Rpt ") == Some(true) {
                settings.insert("overlap".into(), BrushAccumulation::Flow as u8 as f32);
            }
            if let Some(to) = desc_obj(preset, "toolOptions") {
                if let Some(op) = desc_pct(to, "Opct") { settings.insert("opacity".into(), op.clamp(0.0, 1.0)); }
                if let Some(fl) = desc_pct(to, "flow") { settings.insert("flow".into(), fl.clamp(0.0, 1.0)); }
                let mut mixer = false;
                if let Some(wet) = desc_pct(to, "wet").filter(|v| *v > 0.0) {
                    settings.insert("dilution".into(), wet.clamp(0.0, 1.0));
                    mixer = true;
                }
                if let Some(load) = desc_pct(to, "load").filter(|v| *v < 1.0) {
                    settings.insert("charge".into(), load.clamp(0.0, 1.0));
                    mixer = true;
                }
                if let Some(mix) = desc_pct(to, "mix").filter(|v| *v > 0.0) {
                    settings.insert("pull".into(), mix.clamp(0.0, 1.0));
                    mixer = true;
                }
                let (_, wt_jit, _, _) = dynamic_spec(desc_obj(to, "wtVr"));
                let (_, mx_jit, _, _) = dynamic_spec(desc_obj(to, "mxVr"));
                let wet_jit = wt_jit.max(mx_jit).clamp(0.0, 1.0);
                if wet_jit > 0.0 {
                    settings.insert("wetness_jitter".into(), wet_jit);
                    mixer = true;
                }
                if mixer {
                    settings.insert("color_mixing".into(), f32::from(layer_core::ColorMixSpace::Classic as u8));
                }
                if desc_bool(to, "usePressureOverridesSize") == Some(true) { settings.insert("size@pressure".into(), 1.0); }
                if desc_bool(to, "usePressureOverridesOpacity") == Some(true) { settings.insert("opacity@pressure".into(), 1.0); }
                if let Some(smoothing) = desc_bool(to, "smoothing")
                    && let Some(strength) = if smoothing { desc_pct(to, "smoothingValue") } else { Some(0.0) }
                {
                    settings.insert("smoothing_strength".into(), strength.clamp(0.0, 1.0));
                }
                if let Some(code) = desc_enum(to, "Md  ") {
                    if let Some(mode) = abr_blend_mode(&code) {
                        settings.insert("blend_mode".into(), mode as u8 as f32);
                    } else {
                        push_note(&mut notes, BrushImportNote::AbrUnsupportedBlendMode);
                    }
                }
            }
            if settings.contains_key("wet_edge_strength") {
                *settings.entry("opacity".into()).or_insert(1.0) *= WET_EDGES_MIDDLE;
            }
            let held_second_color_mix = apply_brush_pose(preset, &mut settings, &mut tilt_angle, pixel_size_limit(brsh), &mut notes);
            let raw_name = desc_text(preset, "Nm  ").unwrap_or_default();
            let name = if raw_name.trim().is_empty() { format!("Brush {}", idx + 1) } else { raw_name.trim().to_string() };
            let set = abr.folders.get(idx).and_then(|path| ensure_folder_set(path, &mut manifest.sets, &mut sets_by_path));
            budget.charge_brushes(1)?;
            let longest = fades.iter().map(|fade| fade.1 as f32).fold(0.0, f32::max);
            if longest > 0.0 { settings.insert("fade_steps".into(), longest); }
            let shared = if longest > 0.0 { &FALLING_CURVE } else { &LINEAR_CURVE };
            let falls: Vec<_> = fades.iter().map(|(key, steps)| (key.as_str(), falling_curve(*steps as f32 / longest))).collect();
            let mut curves = input_curves(PenInput::Fade, Some(shared), falls.iter().map(|(key, points)| (*key, points.as_slice())));
            if settings.keys().any(|key| key.ends_with("@tilt")) {
                curves.insert(BrushCurveKey::Input(PenInput::Tilt), CurveChoice::Points(vec![[0.0, 1.0], [1.0, 1.0 - FULL_LEAN_OF_PEN_LYING_DOWN]]));
            }
            if settings.contains_key("angle@pressure") {
                curves.insert(BrushCurveKey::Setting("angle@pressure"), CurveChoice::Points(FALLING_CURVE.to_vec()));
            }
            for (key, input) in [("stamp_secondary_jitter@fade", PenInput::Fade), ("stamp_secondary_jitter@pressure", PenInput::Pressure), ("stamp_secondary_jitter@tilt", PenInput::Tilt)] {
                if !settings.contains_key(key) { continue; }
                let toward_first = [BrushCurveKey::Setting(key), BrushCurveKey::Input(input)].iter().find_map(|curve| match curves.get(curve) {
                    Some(CurveChoice::Points(points)) => Some(points.as_slice()),
                    _ => None,
                }).unwrap_or(&LINEAR_CURVE);
                let toward_second = toward_first.iter().map(|&[x, y]| [x, 1.0 - y]).collect();
                curves.insert(BrushCurveKey::Setting(key), CurveChoice::Points(toward_second));
            }
            start_from_flattest_tip(&mut settings, &mut curves);
            let mut brush = PackBrush { set, curves, texture, ..imported_brush(name, settings, tip) };
            let mut recipe = imported.convert(&mut brush, &assets, budget)?;
            if let Some(mix) = held_second_color_mix.filter(|&m| m > 0.0) {
                recipe.main.settings.insert("second_color_mix", layer_core::recipe::table::Value::Number(f64::from(mix)));
            }
            if tilt_angle {
                recipe.main.rules.push(Rule {
                    id: "pen-tilt-across".into(),
                    target: "angle",
                    how: How::Add,
                    effect: Effect::Value(-90.0),
                    when: When::from([(Input::Tilt, [Some(0.001), None])]),
                    scale: None,
                });
            }
            if let Some(dual) = desc_obj(preset, "dualBrush").filter(|dual| desc_bool(dual, "useDualBrush") == Some(true)) {
                let second = desc_obj(dual, "Brsh");
                let sample_id = second.and_then(|second| desc_text(second, "sampledData"));
                let sample = sample_id.as_ref().and_then(|id| samples_by_id.get(id.as_str()).copied());
                let mode = desc_enum(dual, "BlnM").unwrap_or_else(|| "?".into());
                if let Some(second) = second && sample_id.is_some() == sample.is_some() {
                    if let Some(join) = dual_join(&mode) {
                        let tip = if let Some(sample) = sample {
                            let flips = |key| desc_bool(second, key) == Some(true);
                            let (asset, ds) = sampled_tip(sample, (flips("flipX"), flips("flipY")), &mut tip_cache, &mut assets, budget)?;
                            any_downsampled |= ds;
                            SavedBrushTip::Image { asset }
                        } else {
                            SavedBrushTip::Round
                        };
                        let mut whole = PackBrush { texture: Some(SavedBrushTexture::Off), ..imported_brush(brush.name.clone(), second_settings(dual, second, sample), tip) };
                        let mut whole = imported.convert(&mut whole, &assets, budget)?.main;
                        whole.settings.remove("taper");
                        let mut second = beside(&recipe.main, whole, join).0;
                        if mode == "linearHeight" {
                            if sample.is_none() { second.strength = 0.0; }
                            push_note(&mut notes, BrushImportNote::AbrSecondBrushLinearHeight);
                        }
                        recipe.second = Some(second);
                    } else {
                        push_note(&mut notes, BrushImportNote::SecondBrushUnknownJoin { brush: brush.name.clone(), join: mode });
                    }
                } else {
                    push_note(&mut notes, BrushImportNote::SecondBrushMissing { brush: brush.name.clone() });
                }
            }
            recipes.push(from_photoshop(recipe, preset.clone()));
            manifest.brushes.push(brush);
        }
        for (idx, sample) in abr.samples.iter().enumerate() {
            if used_samples.contains(sample.id.as_str()) { continue; }
            check_cancelled(cancelled)?;
            let pixels = sample_to_u8(sample, false, false);
            let (asset, ds) = store_tip_asset(sample.width, sample.height, &pixels, &mut assets, budget)?;
            any_downsampled |= ds;
            let mut settings = stamp_brush_base();
            settings.insert("size".into(), (sample.width.max(sample.height) as f32).clamp(0.5, 2048.0));
            budget.charge_brushes(1)?;
            let mut brush = imported_brush(format!("Sampled Brush {}", idx + 1), settings, SavedBrushTip::Image { asset });
            let recipe = imported.convert(&mut brush, &assets, budget)?;
            recipes.push(from_photoshop(recipe, json!({ "Brsh": { "sampledData": sample.id } })));
            manifest.brushes.push(brush);
        }
        if missing_tips > 0 {
            push_note(&mut notes, BrushImportNote::AbrMissingTips { count: missing_tips });
        }
        if missing_patterns > 0 {
            push_note(&mut notes, BrushImportNote::AbrMissingTextures { count: missing_patterns });
        }
    }
    if any_downsampled {
        push_note(&mut notes, BrushImportNote::TipsScaledDown);
    }
    let legacy = abr.legacy.iter().enumerate().filter_map(|(idx, brush)| if let LegacyTip::Sampled(sample) = &brush.tip { Some((legacy_id(idx), sample)) } else { None });
    let samples: HashMap<_, _> = abr.samples.iter().map(|sample| (sample.id.clone(), sample)).chain(legacy).collect();
    imported.add_with_originals(recipes, &mut manifest, budget, |id| {
        let png = samples.get(id).map(|sample| sample_png(sample)).or_else(|| abr.patterns.iter().find(|pattern| pattern.id == id).map(pattern_png))??;
        Some((png, true))
    });
    check_cancelled(cancelled)?;
    if manifest.brushes.is_empty() {
        return Err(BrushImportRefusal::NoImportableBrushes);
    }
    finish_import(manifest, assets, notes, imported)
}

fn legacy_id(index: usize) -> String { format!("sample {}", index + 1) }

fn from_photoshop(recipe: Recipe, told: Json) -> Recipe {
    let ids = ["/Brsh/sampledData", "/tip/sampledData", "/dualBrush/Brsh/sampledData", "/Txtr/Idnt"].map(|place| told.pointer(place)?.as_str().map(str::to_owned));
    let values = if let Json::Object(values) = told { values } else { Values::new() };
    Recipe { source: named("photoshop", values, ids.into_iter().flatten()), ..recipe }
}

fn little_endian(samples: &[u8]) -> Vec<u8> { samples.as_chunks::<2>().0.iter().flat_map(|[high, low]| [*low, *high]).collect() }

fn sample_png(sample: &AbrSample) -> Option<Vec<u8>> {
    let extent = [sample.width, sample.height];
    if sample.depth == 16 { return lossless_png(extent, SourceChannels::Gray, SampleDepth::U16, &little_endian(&sample.data)); }
    encode_tip_png(sample.width, sample.height, &sample.data).ok().or_else(|| lossless_png(extent, SourceChannels::Gray, SampleDepth::U8, &sample.data))
}

fn pattern_png(pattern: &PsdPattern) -> Option<Vec<u8>> {
    let (width, pixels) = (pattern.width as usize, pattern.width as usize * pattern.height as usize);
    let first = pattern.channels.first()?;
    let indexed = |c: usize| first.iter().map(|&k| pattern.palette.as_ref()?.get(usize::from(k) * 3 + c).copied()).collect::<Option<Vec<_>>>();
    let bit = |i: usize| first.get(i / width * width.div_ceil(8) + i % width / 8).map(|byte| 255 * (byte >> (7 - i % width % 8) & 1));
    let mut planes = match (pattern.mode, pattern.depth) {
        (2, 8) => vec![indexed(0)?, indexed(1)?, indexed(2)?],
        (0 | 1 | 8, 1) => vec![(0..pixels).map(bit).collect::<Option<_>>()?],
        (0 | 1 | 8, 8 | 16) => vec![first.clone()],
        (3, 8 | 16) => pattern.channels.get(..3)?.to_vec(),
        _ => return None,
    };
    let color = planes.len() == 3;
    planes.extend(pattern.alpha.clone().filter(|_| pattern.depth > 1));
    let (depth, size) = if pattern.depth == 16 { (SampleDepth::U16, 2) } else { (SampleDepth::U8, 1) };
    if planes.iter().any(|plane| plane.len() < pixels * size) { return None; }
    let samples: Vec<_> = (0..pixels).flat_map(|i| planes.iter().flat_map(move |plane| plane[i * size..(i + 1) * size].iter().rev().copied())).collect();
    let channels = match (color, planes.len()) { (true, 3) => SourceChannels::Rgb, (true, _) => SourceChannels::Rgba, (_, 1) => SourceChannels::Gray, _ => SourceChannels::GrayAlpha };
    lossless_png([pattern.width, pattern.height], channels, depth, &samples)
}

fn abr_pct(v: f32) -> Value { Value::UnitFloat { unit: *b"#Prc", value: f64::from(v * 100.0) } }
fn abr_px(v: f32) -> Value { Value::UnitFloat { unit: *b"#Pxl", value: f64::from(v) } }
fn abr_ang(deg: f32) -> Value { Value::UnitFloat { unit: *b"#Ang", value: f64::from(deg) } }
fn abr_text(s: &str) -> Value { Value::Text(UnicodeString::new_nul(s)) }
fn abr_enum(ty: &str, val: &str) -> Value { Value::Enumerated { type_id: Id::new(ty), value: Id::new(val) } }

fn brvr(ctrl: i32, jitter: f32, min: f32, fade: u32) -> Value {
    Value::Descriptor(
        Descriptor::new("brVr")
            .with("bVTy", Value::Integer(ctrl))
            .with("fStp", Value::Integer(fade.min(i32::MAX as u32) as i32))
            .with("jitter", abr_pct(jitter))
            .with("Mnm ", abr_pct(min.clamp(0.0, 1.0))),
    )
}

fn mapping_for(brush: &BrushSnapshot, target: BrushTarget) -> (i32, f32, f32, u32) {
    let mut ctrl = 0;
    let mut fade = brush.path.fade_steps;
    let mut min = 1.0f32;
    let mut jitter = 0.0f32;
    for m in brush.mappings.iter().filter(|m| m.target == target) {
        let amt = if m.combine == layer_core::BrushCombine::Multiply {
            let peak = (m.output_bias + m.output_scale).max(f32::EPSILON);
            (m.output_scale / peak).clamp(0.0, 1.0)
        } else { m.output_scale.abs().clamp(0.0, 1.0) };
        match m.sensor {
            BrushSensor::Pressure if ctrl == 0 => { ctrl = 2; min = 1.0 - amt; }
            BrushSensor::TiltMagnitude if ctrl == 0 => {
                let [upright, leaning] = [0.0, 1.0].map(|at| m.output_bias + m.output_scale * m.curve.sample(at));
                if upright > leaning { ctrl = 3; min = 1.0 - (1.0 - leaning / upright) / FULL_LEAN_OF_PEN_LYING_DOWN; }
            }
            BrushSensor::FadeSteps if ctrl == 0 => { ctrl = 1; min = 1.0 - amt; fade = (m.input_max * fade as f32).round() as u32; }
            BrushSensor::Twist if ctrl == 0 => { ctrl = 8; min = 1.0 - amt; }
            BrushSensor::Random => { jitter = jitter.max(amt); }
            _ => {}
        }
    }
    (ctrl, jitter, if ctrl == 0 { 0.0 } else { min.clamp(0.0, 1.0) }, fade)
}

fn abr_uuid(seq: usize, key: &str) -> String {
    let hash = |seed: u64| {
        let mut h = 0xcbf2_9ce4_8422_2325u64 ^ seed;
        for b in key.bytes().chain(seq.to_le_bytes()) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    };
    let (a, b) = (hash(1), hash(2));
    format!("{:08x}-{:04x}-{:04x}-{:04x}-{:012x}", a >> 32, (a >> 16) & 0xffff, a & 0xffff, b >> 48, b & 0xffff_ffff_ffff)
}

pub fn export_abr(
    pack: &BrushPack,
    mut load_asset_png: impl FnMut(BrushAssetKind, &str) -> Result<Vec<u8>, BrushImportRefusal>,
) -> Result<Vec<u8>, BrushImportRefusal> {
    let mut samples: Vec<AbrSample> = Vec::new();
    let mut sample_ids: HashMap<String, String> = HashMap::new();
    let mut patterns: Vec<PsdPattern> = Vec::new();
    let mut pattern_ids: HashMap<String, String> = HashMap::new();
    let mut presets: Vec<Descriptor> = Vec::new();
    let mut folders: Vec<Vec<String>> = Vec::new();

    for b in &pack.brushes {
        let snap = b.painted().map_err(|_| BrushImportRefusal::DamagedFile)?;
        let roundness = (if snap.aspect > 1.0 { 1.0 / snap.aspect } else { snap.aspect }).clamp(0.01, 1.0);
        let angle_deg = (-snap.angle_radians).to_degrees();
        let tip_asset = match &snap.tip {
            BrushTip::AnalyticEllipse => None,
            BrushTip::Mask(a) => Some(a.0.as_ref()),
            BrushTip::Masks { assets, .. } => assets.first().map(|a| a.0.as_ref()),
        };
        let brsh = if let Some(asset) = tip_asset {
            let sid = if let Some(existing) = sample_ids.get(asset) {
                existing.clone()
            } else {
                let (w, h, pixels) = if let Some(raw) = layer_core::tip_masks::builtin_tip_pixels(asset) {
                    raw
                } else if let Some(id) = tip_id_from_asset(asset) {
                    let png = load_asset_png(BrushAssetKind::Tip, id)?;
                    decode_tip_png(&png).map_err(|_| BrushImportRefusal::InvalidImage)?
                } else {
                    return Err(BrushImportRefusal::MissingAsset);
                };
                let sid = abr_uuid(samples.len() + 1, asset);
                samples.push(AbrSample { id: sid.clone(), width: w, height: h, depth: 8, data: pixels });
                sample_ids.insert(asset.to_string(), sid.clone());
                sid
            };
            Descriptor::new("sampledBrush")
                .with("Dmtr", abr_px(snap.diameter))
                .with("Angl", abr_ang(angle_deg))
                .with("Rndn", abr_pct(roundness))
                .with("Spcn", abr_pct((snap.spacing / roundness).clamp(0.01, 10.0)))
                .with("Intr", Value::Boolean(true))
                .with("sampledData", abr_text(&sid))
        } else {
            Descriptor::new("computedBrush")
                .with("Dmtr", abr_px(snap.diameter))
                .with("Hrdn", abr_pct(capy_hardness_to_abr(snap.hardness)))
                .with("Angl", abr_ang(angle_deg))
                .with("Rndn", abr_pct(roundness))
                .with("Spcn", abr_pct((snap.spacing / roundness).clamp(0.01, 10.0)))
                .with("Intr", Value::Boolean(true))
        };
        let (sz_c, sz_j, sz_min, sz_fade) = mapping_for(&snap, BrushTarget::Diameter);
        let (op_c, op_j, op_min, op_fade) = mapping_for(&snap, BrushTarget::Opacity);
        let (fl_c, fl_j, fl_min, fl_fade) = mapping_for(&snap, BrushTarget::Flow);
        let (rd_c, rd_j, rd_min, rd_fade) = mapping_for(&snap, BrushTarget::Aspect);
        let size_jitter = sz_j.max(snap.shape.size_jitter);
        let angle_jitter = (snap.shape.rotation_jitter / FULL_ANGLE_JITTER_TURN).min(1.0);
        let ang_c = if snap.shape.follow_twist > 0.5 { 8 }
            else if snap.shape.follow_tilt > 0.5 { 3 }
            else if snap.shape.follow_direction > 0.5 && snap.shape.initial_direction { 5 }
            else if snap.shape.follow_direction > 0.5 { 6 }
            else { 0 };
        let use_tip_dyn = sz_c != 0 || size_jitter > 0.0 || ang_c != 0 || angle_jitter > 0.0
            || rd_c != 0 || rd_j > 0.0 || snap.shape.flip_x_probability > 0.0 || snap.shape.flip_y_probability > 0.0;
        let use_paint_dyn = op_c != 0 || op_j > 0.0 || fl_c != 0 || fl_j > 0.0;
        let reach = |jitter: f32, target| jitter + snap.target_range(target).1.max(0.0);
        let along_reach = reach(snap.path.jitter_along, BrushTarget::ScatterAlong);
        let across_reach = reach(snap.path.jitter_across, BrushTarget::ScatterAcross);
        let use_scatter = across_reach > 0.0 || along_reach > 0.0 || snap.shape.count > 1;
        let mut preset = Descriptor::new("brushPreset")
            .with("Nm  ", abr_text(&b.name))
            .with("Brsh", Value::Descriptor(brsh))
            .with("useTipDynamics", Value::Boolean(use_tip_dyn))
            .with("useScatter", Value::Boolean(use_scatter))
            .with("usePaintDynamics", Value::Boolean(use_paint_dyn))
            .with("Rpt ", Value::Boolean(snap.rendering.accumulation == BrushAccumulation::Flow));
        if use_tip_dyn {
            preset = preset
                .with("minimumDiameter", abr_pct(sz_min))
                .with("szVr", brvr(sz_c, size_jitter, sz_min, sz_fade))
                .with("angleDynamics", brvr(ang_c, angle_jitter, 0.0, snap.path.fade_steps))
                .with("minimumRoundness", abr_pct(rd_min))
                .with("roundnessDynamics", brvr(rd_c, rd_j, rd_min, rd_fade))
                .with("flipX", Value::Boolean(snap.shape.flip_x_probability > 0.0))
                .with("flipY", Value::Boolean(snap.shape.flip_y_probability > 0.0));
        }
        if use_scatter {
            let scatter = (across_reach.max(along_reach) / FULL_SCATTER_DIAMETERS).min(MAX_ABR_SCATTER);
            let (sc_c, sc_fade) = [BrushTarget::ScatterAcross, BrushTarget::ScatterAlong]
                .into_iter()
                .map(|target| mapping_for(&snap, target))
                .find_map(|(ctrl, .., fade)| (ctrl != 0).then_some((ctrl, fade)))
                .unwrap_or((0, snap.path.fade_steps));
            let (cc, _, _, cc_fade) = mapping_for(&snap, BrushTarget::Count);
            preset = preset
                .with("bothAxes", Value::Boolean(along_reach > 0.0))
                .with("scatterDynamics", brvr(sc_c, scatter, 0.0, sc_fade))
                .with("Cnt ", Value::Double(f64::from(snap.shape.count.clamp(1, 16))))
                .with("countDynamics", brvr(cc, snap.shape.count_jitter, 0.0, cc_fade));
        }
        if use_paint_dyn {
            preset = preset
                .with("opVr", brvr(op_c, op_j, op_min, op_fade))
                .with("prVr", brvr(fl_c, fl_j, fl_min, fl_fade));
        }
        if let Some(grain) = &snap.grain && grain.depth > 0.0
            && let Some(asset) = &grain.texture
            && let Some(id) = paper_id_from_asset(&asset.0)
            && layer_core::paper::built_in_paper(id).is_none()
        {
            let pid = if let Some(existing) = pattern_ids.get(id) {
                existing.clone()
            } else if let Ok(png) = load_asset_png(BrushAssetKind::Texture, id)
                && let Ok(img) = stored_paper(id, &png)
                && let Some((w, h, px)) = layer_ui::paper_library::texture_mask(&img)
            {
                let pid = abr_uuid(patterns.len() + 1, id);
                patterns.push(PsdPattern {
                    mode: 1, width: w, height: h, name: pid.clone(), id: pid.clone(),
                    palette: None, depth: 8, channels: vec![px.to_vec()], alpha: None,
                });
                pattern_ids.insert(id.to_string(), pid.clone());
                pid
            } else { String::new() };
            if !pid.is_empty() {
                let [brightness, contrast] = GrainLevels::to_photoshop(grain);
                let txtr = Descriptor::new("Ptrn").with("Nm  ", abr_text(&pid)).with("Idnt", abr_text(&pid));
                preset = preset
                    .with("useTexture", Value::Boolean(true))
                    .with("Txtr", Value::Descriptor(txtr))
                    .with("textureDepth", abr_pct(grain.depth))
                    .with("textureScale", abr_pct(grain.scale))
                    .with("InvT", Value::Boolean(grain.invert))
                    .with("TxtC", Value::Boolean(grain.placement == GrainPlacement::CanvasFixed))
                    .with("textureBrightness", Value::Integer(brightness))
                    .with("textureContrast", Value::Integer(contrast));
            }
        }
        let tool_opts = Descriptor::new("PbTl")
            .with("Opct", abr_pct(snap.opacity.clamp(0.0, 1.0)))
            .with("flow", abr_pct(snap.flow.clamp(0.0, 1.0)))
            .with("Md  ", abr_enum("BlnM", capy_blend_to_abr(snap.rendering.blend_mode)))
            .with("smoothing", Value::Boolean(snap.stabilization.strength > 0.0))
            .with("smoothingValue", abr_pct(snap.stabilization.strength));
        preset = preset.with("toolOptions", Value::Descriptor(tool_opts));
        presets.push(preset);
        let folder = b.set.and_then(|set| pack.sets.get(set)).map(|set| set.name.split(" / ").map(|part| part.trim().chars().take(SET_NAME_LIMIT).collect()).collect());
        folders.push(folder.unwrap_or_default());
    }
    if presets.is_empty() { return Err(BrushImportRefusal::ExportNoBrushes); }
    write_v6_folders(2, &samples, &patterns, &presets, &folders, true).map_err(psd_refusal)
}
