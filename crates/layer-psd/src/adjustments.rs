use crate::{color::PsdColorPlan, report::ReportKind};
use layer_core::{
    ColorMixSpace, EffectApplication, EffectInstance, EffectKind, EffectValue, EffectView,
    GradientDefinition, GradientStop, Lut3d, bundled_effect_catalog,
    color::{DocumentColor, RgbColor, RgbSpace, SampleDepth, lab, rgb},
};
use psd_format::{
    ColorMode, Descriptor, LayerRecord, VersionedDescriptor,
    descriptor::{Id, UnicodeString, Value as DescriptorValue},
};
use std::sync::Arc;

pub enum AdjustmentParseResult {
    Effect {
        application: EffectApplication,
        notes: Vec<ReportKind>,
    },
    FallbackPixels(ReportKind),
    Unsupported(ReportKind),
}

pub fn find_adjustment_or_fill_key(rec: &LayerRecord) -> Option<[u8; 4]> {
    const ADJUSTMENT_KEYS: &[[u8; 4]] = &[
        *b"levl", *b"curv", *b"brit", *b"expA", *b"vibA", *b"hue2", *b"hue ", *b"blnc",
        *b"blwh", *b"phfl", *b"mixr", *b"clrL", *b"nvrt", *b"post", *b"thrs", *b"grdm",
        *b"selc", *b"CgEd",
    ];
    for key in ADJUSTMENT_KEYS {
        if rec.block(key).is_some() {
            return Some(*key);
        }
    }
    const FILL_KEYS: &[[u8; 4]] = &[*b"SoCo", *b"GdFl", *b"PtFl"];
    for key in FILL_KEYS {
        if rec.block(key).is_some() {
            return Some(*key);
        }
    }
    None
}

pub fn is_fill_key(key: &[u8; 4]) -> bool {
    matches!(key, b"SoCo" | b"GdFl" | b"PtFl")
}

pub fn parse_adjustment_or_fill(
    rec: &LayerRecord,
    key: &[u8; 4],
    canvas_size: [u32; 2],
    color_plan: &PsdColorPlan,
    has_pixels: bool,
) -> AdjustmentParseResult {
    match key {
        b"levl" => parse_levels(rec, canvas_size, color_plan.source_mode),
        b"curv" => parse_curves(rec, canvas_size, color_plan.source_mode),
        b"CgEd" | b"brit" => parse_brightness_contrast(rec, canvas_size),
        b"expA" => parse_exposure(rec, canvas_size),
        b"vibA" => parse_vibrance(rec, canvas_size),
        b"hue2" | b"hue " => parse_hue_saturation(rec, canvas_size),
        b"blnc" => parse_color_balance(rec, canvas_size),
        b"blwh" => parse_black_white(rec, canvas_size, color_plan),
        b"phfl" => parse_photo_filter(rec, canvas_size, color_plan),
        b"mixr" => parse_channel_mixer(rec, canvas_size, color_plan.source_mode),
        b"clrL" => parse_color_lookup(rec, canvas_size, color_plan.document_color.space),
        b"nvrt" => parse_invert(canvas_size, color_plan.source_mode),
        b"post" => parse_posterize(rec, canvas_size),
        b"thrs" => parse_threshold(rec, canvas_size),
        b"grdm" => parse_gradient_map(rec, canvas_size, color_plan),
        b"selc" => parse_selective_color(rec, canvas_size),
        b"SoCo" => parse_solid_color(rec, canvas_size, color_plan, has_pixels),
        b"GdFl" => parse_gradient_fill(rec, canvas_size, color_plan),
        b"PtFl" => {
            if has_pixels {
                AdjustmentParseResult::FallbackPixels(ReportKind::PatternFillAsPixels)
            } else {
                AdjustmentParseResult::Unsupported(ReportKind::UnsupportedFillWithoutPixels {
                    key: "PtFl".into(),
                })
            }
        }
        other => AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: String::from_utf8_lossy(other).into_owned(),
        }),
    }
}

fn new_effect(id: &str) -> Option<EffectInstance> {
    let entry = bundled_effect_catalog().get(id)?;
    Some(EffectInstance::new(entry.program()))
}

fn finish_effect(
    instance: EffectInstance,
    canvas_size: [u32; 2],
    notes: Vec<ReportKind>,
    key: &[u8; 4],
) -> AdjustmentParseResult {
    let app = EffectApplication::new(instance.program, instance.values, canvas_size);
    if app.validate().is_ok() {
        AdjustmentParseResult::Effect {
            application: app,
            notes,
        }
    } else {
        AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: String::from_utf8_lossy(key).into_owned(),
        })
    }
}

fn parse_versioned_descriptor(data: &[u8]) -> Option<Descriptor> {
    VersionedDescriptor::parse_prefix(data)
        .ok()
        .map(|(vd, _)| vd.descriptor)
}

fn clamp_track(v: f32, min: f32, max: f32, clamped: &mut bool) -> f32 {
    if !v.is_finite() {
        *clamped = true;
        return min;
    }
    let out = v.clamp(min, max);
    if (out - v).abs() > 1e-4 {
        *clamped = true;
    }
    out
}

fn decode_binary_color_structure(
    space_id: u16,
    c: [u16; 4],
    color_plan: &PsdColorPlan,
) -> Option<RgbColor> {
    match space_id {
        0 => color_plan.convert_source_rgb_swatch([
            f32::from(c[0]) / 65535.0,
            f32::from(c[1]) / 65535.0,
            f32::from(c[2]) / 65535.0,
        ]),
        1 => color_plan.convert_hsb_swatch(
            f64::from(c[0]) / 65535.0 * 360.0,
            f64::from(c[1]) / 65535.0,
            f64::from(c[2]) / 65535.0,
        ),
        2 => color_plan.convert_cmyk_swatch([
            1.0 - f64::from(c[0]) / 65535.0,
            1.0 - f64::from(c[1]) / 65535.0,
            1.0 - f64::from(c[2]) / 65535.0,
            1.0 - f64::from(c[3]) / 65535.0,
        ]),
        7 => {
            let l = f64::from(c[0].min(10000)) / 100.0;
            let a = f64::from(c[1] as i16) / 100.0;
            let b = f64::from(c[2] as i16) / 100.0;
            color_plan.convert_lab_swatch([l, a, b])
        }
        8 => {
            let g = (1.0 - f64::from(c[0].min(10000)) / 10000.0) as f32;
            color_plan.convert_gray_swatch(g)
        }
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn set_levels_channel(
    fx: &mut EffectInstance,
    prefix: &str,
    in_black: i16,
    in_white: i16,
    out_black: i16,
    out_white: i16,
    gamma_hundredths: i16,
    clamped: &mut bool,
) -> Result<(), &'static str> {
    let raw_black = f32::from(in_black) / 255.0;
    let raw_white = f32::from(in_white) / 255.0;
    let raw_ob = f32::from(out_black) / 255.0;
    let raw_ow = f32::from(out_white) / 255.0;
    let raw_gamma = f32::from(gamma_hundredths) / 100.0;

    let black = clamp_track(raw_black, 0.0, 0.998, clamped);
    let white = clamp_track(raw_white, black + 0.002, 1.0, clamped);
    let ob = clamp_track(raw_ob, 0.0, 1.0, clamped);
    let ow = clamp_track(raw_ow, 0.0, 1.0, clamped);
    let gamma = clamp_track(raw_gamma, 0.1, 10.0, clamped);

    let k_black = format!("{prefix}black");
    let k_white = format!("{prefix}white");
    let k_ob = format!("{prefix}output_black");
    let k_ow = format!("{prefix}output_white");
    let k_gamma = format!("{prefix}gamma");

    fx.set(&k_black, EffectValue::Number(0.0))?;
    fx.set(&k_white, EffectValue::Number(white))?;
    fx.set(&k_black, EffectValue::Number(black))?;
    fx.set(&k_ob, EffectValue::Number(ob))?;
    fx.set(&k_ow, EffectValue::Number(ow))?;
    fx.set(&k_gamma, EffectValue::Number(gamma))?;
    Ok(())
}

fn parse_levels(
    rec: &LayerRecord,
    canvas_size: [u32; 2],
    source_mode: ColorMode,
) -> AdjustmentParseResult {
    if matches!(source_mode, ColorMode::Cmyk | ColorMode::Lab) {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "levl".into(),
        });
    }
    let Some(block) = rec.block(b"levl") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "levl".into(),
        });
    };
    let d = &block.data;
    if d.len() < 12 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "levl".into(),
        });
    }
    let Some(mut fx) = new_effect("levels") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "levl".into(),
        });
    };
    let _ = fx.set("clamp_input", EffectValue::Toggle(true));
    let _ = fx.set("clamp_output", EffectValue::Toggle(true));

    let read_rec = |idx: usize| -> Option<[i16; 5]> {
        let base = 2 + idx * 10;
        let slice = d.get(base..base + 10)?;
        Some([
            i16::from_be_bytes([slice[0], slice[1]]),
            i16::from_be_bytes([slice[2], slice[3]]),
            i16::from_be_bytes([slice[4], slice[5]]),
            i16::from_be_bytes([slice[6], slice[7]]),
            i16::from_be_bytes([slice[8], slice[9]]),
        ])
    };

    let mut clamped = false;
    if source_mode == ColorMode::Grayscale {
        if let Some([ib, iw, ob, ow, gm]) = read_rec(0)
            && set_levels_channel(&mut fx, "", ib, iw, ob, ow, gm, &mut clamped).is_err()
        {
            return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
                key: "levl".into(),
            });
        }
        if let Some([ib, iw, ob, ow, gm]) = read_rec(1) {
            for prefix in ["red_", "green_", "blue_"] {
                if set_levels_channel(&mut fx, prefix, ib, iw, ob, ow, gm, &mut clamped).is_err() {
                    return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
                        key: "levl".into(),
                    });
                }
            }
        }
    } else {
        for (idx, prefix) in [(0, ""), (1, "red_"), (2, "green_"), (3, "blue_")] {
            if let Some([ib, iw, ob, ow, gm]) = read_rec(idx)
                && set_levels_channel(&mut fx, prefix, ib, iw, ob, ow, gm, &mut clamped).is_err()
            {
                return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
                    key: "levl".into(),
                });
            }
        }
    }

    let mut notes = Vec::new();
    if clamped {
        notes.push(ReportKind::AdjustmentRangeClamped {
            adjustment: "Levels".into(),
        });
    }
    finish_effect(fx, canvas_size, notes, b"levl")
}

fn normalize_curve_points(mut raw: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    raw.retain(|p| p[0].is_finite() && p[1].is_finite());
    for p in &mut raw {
        p[0] = p[0].clamp(0.0, 1.0);
        p[1] = p[1].clamp(0.0, 1.0);
    }
    raw.sort_by(|a, b| a[0].total_cmp(&b[0]));

    let mut dedup: Vec<[f32; 2]> = Vec::with_capacity(raw.len());
    for p in raw {
        if let Some(last) = dedup.last_mut()
            && (p[0] - last[0]).abs() < 1e-5
        {
            last[1] = p[1];
            continue;
        }
        dedup.push(p);
    }

    if dedup.is_empty() {
        return vec![[0.0, 0.0], [1.0, 1.0]];
    }
    if dedup[0][0] > 0.0 {
        let y0 = dedup[0][1];
        dedup.insert(0, [0.0, y0]);
    } else {
        dedup[0][0] = 0.0;
    }
    if dedup[dedup.len() - 1][0] < 1.0 {
        let y1 = dedup[dedup.len() - 1][1];
        dedup.push([1.0, y1]);
    } else {
        let last = dedup.len() - 1;
        dedup[last][0] = 1.0;
    }

    if dedup.len() > 32 {
        let mut sampled = Vec::with_capacity(32);
        for i in 0..32 {
            let t = i as f32 / 31.0;
            let y = eval_polyline(&dedup, t);
            sampled.push([t, y.clamp(0.0, 1.0)]);
        }
        return sampled;
    }
    dedup
}

fn eval_polyline(pts: &[[f32; 2]], x: f32) -> f32 {
    if x <= pts[0][0] {
        return pts[0][1];
    }
    for w in pts.windows(2) {
        if x <= w[1][0] {
            let span = (w[1][0] - w[0][0]).max(1e-6);
            let t = ((x - w[0][0]) / span).clamp(0.0, 1.0);
            return w[0][1] + (w[1][1] - w[0][1]) * t;
        }
    }
    pts[pts.len() - 1][1]
}

fn resample_lut_256(lut: &[u8]) -> Vec<[f32; 2]> {
    let mut pts = Vec::with_capacity(32);
    for i in 0..32 {
        let idx = ((i * 255 + 15) / 31).min(lut.len().saturating_sub(1));
        let x = i as f32 / 31.0;
        let y = f32::from(lut[idx]) / 255.0;
        pts.push([x, y]);
    }
    normalize_curve_points(pts)
}

fn parse_curves(
    rec: &LayerRecord,
    canvas_size: [u32; 2],
    source_mode: ColorMode,
) -> AdjustmentParseResult {
    if matches!(source_mode, ColorMode::Cmyk | ColorMode::Lab) {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "curv".into(),
        });
    }
    let Some(block) = rec.block(b"curv") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "curv".into(),
        });
    };
    let d = &block.data;
    if d.len() < 7 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "curv".into(),
        });
    }
    let Some(mut fx) = new_effect("curves") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "curv".into(),
        });
    };
    let _ = fx.set_choice("domain", "encoded_rgb");

    let is_map = d[0] != 0;
    let version = u16::from_be_bytes([d[1], d[2]]);
    let mut curves: [Option<Vec<[f32; 2]>>; 4] = [None, None, None, None];

    let mut pos = 3usize;
    if version == 4 {
        if pos + 4 > d.len() {
            return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
                key: "curv".into(),
            });
        }
        let count = u32::from_be_bytes([d[pos], d[pos + 1], d[pos + 2], d[pos + 3]]) as usize;
        pos += 4;
        for _ in 0..count {
            if pos + 2 > d.len() {
                break;
            }
            let ch = u16::from_be_bytes([d[pos], d[pos + 1]]) as usize;
            pos += 2;
            if is_map {
                if pos + 256 > d.len() {
                    break;
                }
                let lut = &d[pos..pos + 256];
                pos += 256;
                if ch < 4 {
                    curves[ch] = Some(resample_lut_256(lut));
                }
            } else {
                if pos + 2 > d.len() {
                    break;
                }
                let n = u16::from_be_bytes([d[pos], d[pos + 1]]) as usize;
                pos += 2;
                if pos + n * 4 > d.len() {
                    break;
                }
                let mut pts = Vec::with_capacity(n);
                for _ in 0..n {
                    let y = u16::from_be_bytes([d[pos], d[pos + 1]]);
                    let x = u16::from_be_bytes([d[pos + 2], d[pos + 3]]);
                    pos += 4;
                    pts.push([f32::from(x) / 255.0, f32::from(y) / 255.0]);
                }
                if ch < 4 {
                    curves[ch] = Some(normalize_curve_points(pts));
                }
            }
        }
    } else if version == 1 {
        if pos + 4 > d.len() {
            return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
                key: "curv".into(),
            });
        }
        let mask = u32::from_be_bytes([d[pos], d[pos + 1], d[pos + 2], d[pos + 3]]);
        pos += 4;
        for (ch, slot) in curves.iter_mut().enumerate().take(4) {
            if mask & (1u32 << ch) == 0 {
                continue;
            }
            if is_map {
                if pos + 256 > d.len() {
                    break;
                }
                let lut = &d[pos..pos + 256];
                pos += 256;
                *slot = Some(resample_lut_256(lut));
            } else {
                if pos + 2 > d.len() {
                    break;
                }
                let n = u16::from_be_bytes([d[pos], d[pos + 1]]) as usize;
                pos += 2;
                if pos + n * 4 > d.len() {
                    break;
                }
                let mut pts = Vec::with_capacity(n);
                for _ in 0..n {
                    let y = u16::from_be_bytes([d[pos], d[pos + 1]]);
                    let x = u16::from_be_bytes([d[pos + 2], d[pos + 3]]);
                    pos += 4;
                    pts.push([f32::from(x) / 255.0, f32::from(y) / 255.0]);
                }
                *slot = Some(normalize_curve_points(pts));
            }
        }
        for ch in 4..32usize {
            if mask & (1u32 << ch) == 0 {
                continue;
            }
            if is_map {
                if pos + 256 > d.len() {
                    break;
                }
                pos += 256;
            } else {
                if pos + 2 > d.len() {
                    break;
                }
                let n = u16::from_be_bytes([d[pos], d[pos + 1]]) as usize;
                pos += 2;
                if pos + n * 4 > d.len() {
                    break;
                }
                pos += n * 4;
            }
        }
        if let Some(extra_pos) = find_subslice(&d[pos..], b"Crv ") {
            let mut epos = pos + extra_pos + 4;
            if epos + 6 <= d.len() {
                epos += 2;
                let extra_count =
                    u32::from_be_bytes([d[epos], d[epos + 1], d[epos + 2], d[epos + 3]]) as usize;
                epos += 4;
                for _ in 0..extra_count {
                    if epos + 2 > d.len() {
                        break;
                    }
                    let ch = u16::from_be_bytes([d[epos], d[epos + 1]]) as usize;
                    epos += 2;
                    if is_map {
                        if epos + 256 > d.len() {
                            break;
                        }
                        let lut = &d[epos..epos + 256];
                        epos += 256;
                        if ch < 4 {
                            curves[ch] = Some(resample_lut_256(lut));
                        }
                    } else {
                        if epos + 2 > d.len() {
                            break;
                        }
                        let n = u16::from_be_bytes([d[epos], d[epos + 1]]) as usize;
                        epos += 2;
                        if epos + n * 4 > d.len() {
                            break;
                        }
                        let mut pts = Vec::with_capacity(n);
                        for _ in 0..n {
                            let y = u16::from_be_bytes([d[epos], d[epos + 1]]);
                            let x = u16::from_be_bytes([d[epos + 2], d[epos + 3]]);
                            epos += 4;
                            pts.push([f32::from(x) / 255.0, f32::from(y) / 255.0]);
                        }
                        if ch < 4 {
                            curves[ch] = Some(normalize_curve_points(pts));
                        }
                    }
                }
            }
        }
    } else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "curv".into(),
        });
    }

    if source_mode == ColorMode::Grayscale {
        let gray = curves[1].clone();
        curves[2] = gray.clone();
        curves[3] = gray;
    }

    for (key, curve) in ["rgb", "red", "green", "blue"].into_iter().zip(curves) {
        if let Some(pts) = curve
            && fx.set(key, EffectValue::Curve(pts)).is_err()
        {
            return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
                key: "curv".into(),
            });
        }
    }

    finish_effect(fx, canvas_size, vec![ReportKind::CloseMatchCurves], b"curv")
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse_brightness_contrast(rec: &LayerRecord, canvas_size: [u32; 2]) -> AdjustmentParseResult {
    let Some(mut fx) = new_effect("brightness_contrast") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "brit".into(),
        });
    };

    let cged = rec.block(b"CgEd").map(|block| {
        parse_versioned_descriptor(&block.data)
            .filter(|desc| ["null", "BrgC"].iter().any(|class| desc.class_id.is(class)))
    });
    if let Some(Some(desc)) = &cged {
        let allowed_keys = [
            "Vrsn",
            "Brgh",
            "Cntr",
            "means",
            "Lab ",
            "useLegacy",
            "Auto",
            "presetKind",
            "presetFileName",
        ];
        if desc
            .items
            .iter()
            .any(|(id, _)| !allowed_keys.iter().any(|k| id.is(k)))
        {
            return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
                key: "CgEd".into(),
            });
        }
        let mut clamped = false;
        let raw_b = desc.get_number("Brgh").unwrap_or(0.0) as f32;
        let raw_c = desc.get_number("Cntr").unwrap_or(0.0) as f32;
        let brightness = clamp_track(raw_b, -100.0, 100.0, &mut clamped);
        let contrast = clamp_track(raw_c, -100.0, 100.0, &mut clamped);
        let legacy = desc.get_bool("useLegacy").unwrap_or(false);
        let _ = fx.set("brightness", EffectValue::Number(brightness));
        let _ = fx.set("contrast", EffectValue::Number(contrast));
        let mut notes = Vec::new();
        if legacy {
            notes.push(ReportKind::CloseMatchLegacyBrightnessContrast);
        } else if brightness != 0.0 || contrast != 0.0 {
            notes.push(ReportKind::CloseMatchBrightnessContrast);
        }
        if clamped {
            notes.push(ReportKind::AdjustmentRangeClamped {
                adjustment: "Brightness/Contrast".into(),
            });
        }
        return finish_effect(fx, canvas_size, notes, b"CgEd");
    }

    if let Some(block) = rec.block(b"brit")
        && block.data.len() >= 4
    {
        let mut clamped = false;
        let brightness = clamp_track(
            f32::from(i16::from_be_bytes([block.data[0], block.data[1]])),
            -100.0,
            100.0,
            &mut clamped,
        );
        let contrast = clamp_track(
            f32::from(i16::from_be_bytes([block.data[2], block.data[3]])),
            -100.0,
            100.0,
            &mut clamped,
        );
        let _ = fx.set("brightness", EffectValue::Number(brightness));
        let _ = fx.set("contrast", EffectValue::Number(contrast));
        let mut notes = vec![ReportKind::CloseMatchLegacyBrightnessContrast];
        if clamped {
            notes.push(ReportKind::AdjustmentRangeClamped {
                adjustment: "Brightness/Contrast".into(),
            });
        }
        return finish_effect(fx, canvas_size, notes, b"brit");
    }

    AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
        key: if cged.is_some() { "CgEd" } else { "brit" }.into(),
    })
}

fn parse_exposure(rec: &LayerRecord, canvas_size: [u32; 2]) -> AdjustmentParseResult {
    let Some(block) = rec.block(b"expA") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "expA".into(),
        });
    };
    if block.data.len() < 14 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "expA".into(),
        });
    }
    let Some(mut fx) = new_effect("exposure") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "expA".into(),
        });
    };
    let read_f32 = |at: usize, default: f32| {
        let v = f32::from_be_bytes([
            block.data[at],
            block.data[at + 1],
            block.data[at + 2],
            block.data[at + 3],
        ]);
        if v.is_finite() { v } else { default }
    };
    let mut clamped = false;
    let exposure = clamp_track(read_f32(2, 0.0), -126.0, 126.0, &mut clamped);
    let offset = clamp_track(read_f32(6, 0.0), -0.5, 0.5, &mut clamped);
    let gamma = clamp_track(read_f32(10, 1.0), 0.1, 10.0, &mut clamped);
    let _ = fx.set("exposure", EffectValue::Number(exposure));
    let _ = fx.set("offset", EffectValue::Number(offset));
    let _ = fx.set("gamma", EffectValue::Number(gamma));
    let mut notes = Vec::new();
    if exposure != 0.0 || offset != 0.0 || gamma != 1.0 {
        notes.push(ReportKind::CloseMatchExposure);
    }
    if clamped {
        notes.push(ReportKind::AdjustmentRangeClamped {
            adjustment: "Exposure".into(),
        });
    }
    finish_effect(fx, canvas_size, notes, b"expA")
}

fn parse_vibrance(rec: &LayerRecord, canvas_size: [u32; 2]) -> AdjustmentParseResult {
    let Some(block) = rec.block(b"vibA") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "vibA".into(),
        });
    };
    let Some(desc) = parse_versioned_descriptor(&block.data) else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "vibA".into(),
        });
    };
    let Some(mut fx) = new_effect("vibrance") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "vibA".into(),
        });
    };
    let mut clamped = false;
    let vibrance = clamp_track(
        desc.get_number("vibrance").unwrap_or(0.0) as f32,
        -100.0,
        100.0,
        &mut clamped,
    );
    let saturation = clamp_track(
        desc.get_number("Strt").unwrap_or(0.0) as f32,
        -100.0,
        100.0,
        &mut clamped,
    );
    let _ = fx.set("vibrance", EffectValue::Number(vibrance));
    let _ = fx.set("saturation", EffectValue::Number(saturation));
    let _ = fx.set("protect_skin", EffectValue::Toggle(true));
    let mut notes = Vec::new();
    if vibrance != 0.0 || saturation != 0.0 {
        notes.push(ReportKind::CloseMatchVibrance);
    }
    if clamped {
        notes.push(ReportKind::AdjustmentRangeClamped {
            adjustment: "Vibrance".into(),
        });
    }
    finish_effect(fx, canvas_size, notes, b"vibA")
}

fn parse_hue_saturation(rec: &LayerRecord, canvas_size: [u32; 2]) -> AdjustmentParseResult {
    let block = rec.block(b"hue2").or_else(|| rec.block(b"hue "));
    let Some(block) = block else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "hue2".into(),
        });
    };
    let d = &block.data;
    if d.len() < 16 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "hue2".into(),
        });
    }
    let Some(mut fx) = new_effect("hue_saturation") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "hue2".into(),
        });
    };

    let mut clamped = false;
    let colorize = d[2] != 0;
    let i16_at = |at: usize| i16::from_be_bytes([d[at], d[at + 1]]);
    let col_h = f32::from(i16_at(4)).rem_euclid(360.0);
    let col_s = clamp_track(f32::from(i16_at(6)), 0.0, 100.0, &mut clamped);
    let col_l = clamp_track(f32::from(i16_at(8)), -100.0, 100.0, &mut clamped);
    let master_h = clamp_track(f32::from(i16_at(10)), -180.0, 180.0, &mut clamped);
    let master_s = clamp_track(f32::from(i16_at(12)), -100.0, 100.0, &mut clamped);
    let master_l = clamp_track(f32::from(i16_at(14)), -100.0, 100.0, &mut clamped);

    let _ = fx.set("colorize", EffectValue::Toggle(colorize));
    if colorize {
        let _ = fx.set("colorize_hue", EffectValue::Number(col_h));
        let _ = fx.set("colorize_saturation", EffectValue::Number(col_s));
        let _ = fx.set("lightness", EffectValue::Number(col_l));
    } else {
        let _ = fx.set("hue", EffectValue::Number(master_h));
        let _ = fx.set("saturation", EffectValue::Number(master_s));
        let _ = fx.set("lightness", EffectValue::Number(master_l));
    }

    let range_names = ["reds", "yellows", "greens", "cyans", "blues", "magentas"];
    if &block.key == b"hue2" && d.len() >= 16 + 6 * 14 {
        for (i, prefix) in range_names.iter().enumerate() {
            let base = 16 + i * 14;
            let r0 = f32::from(i16_at(base));
            let r1 = f32::from(i16_at(base + 2));
            let r2 = f32::from(i16_at(base + 4));
            let r3 = f32::from(i16_at(base + 6));
            let dh = clamp_track(f32::from(i16_at(base + 8)), -180.0, 180.0, &mut clamped);
            let ds = clamp_track(f32::from(i16_at(base + 10)), -100.0, 100.0, &mut clamped);
            let dl = clamp_track(f32::from(i16_at(base + 12)), -100.0, 100.0, &mut clamped);
            if dh != 0.0 || ds != 0.0 || dl != 0.0 {
                let width = clamp_track((r2 - r1).rem_euclid(360.0), 0.0, 180.0, &mut clamped);
                let center = (r1 + width * 0.5).rem_euclid(360.0);
                let f_left = (r1 - r0).rem_euclid(360.0);
                let f_right = (r3 - r2).rem_euclid(360.0);
                let feather = clamp_track((f_left + f_right) * 0.5, 0.0, 90.0, &mut clamped);
                let _ = fx.set(&format!("{prefix}_hue"), EffectValue::Number(dh));
                let _ = fx.set(&format!("{prefix}_saturation"), EffectValue::Number(ds));
                let _ = fx.set(&format!("{prefix}_lightness"), EffectValue::Number(dl));
                let _ = fx.set(&format!("{prefix}_center"), EffectValue::Number(center));
                let _ = fx.set(&format!("{prefix}_width"), EffectValue::Number(width));
                let _ = fx.set(&format!("{prefix}_feather"), EffectValue::Number(feather));
            }
        }
    }

    let mut notes = vec![ReportKind::CloseMatchHueSaturation];
    if clamped {
        notes.push(ReportKind::AdjustmentRangeClamped {
            adjustment: "Hue/Saturation".into(),
        });
    }
    finish_effect(fx, canvas_size, notes, &block.key)
}

fn parse_color_balance(rec: &LayerRecord, canvas_size: [u32; 2]) -> AdjustmentParseResult {
    let Some(block) = rec.block(b"blnc") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "blnc".into(),
        });
    };
    let d = &block.data;
    if d.len() < 19 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "blnc".into(),
        });
    }
    let Some(mut fx) = new_effect("color_balance") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "blnc".into(),
        });
    };
    let mut clamped = false;
    let mut neutral = true;
    let keys = [
        "shadows_red",
        "shadows_green",
        "shadows_blue",
        "midtones_red",
        "midtones_green",
        "midtones_blue",
        "highlights_red",
        "highlights_green",
        "highlights_blue",
    ];
    for (idx, key) in keys.iter().enumerate() {
        let raw = f32::from(i16::from_be_bytes([d[idx * 2], d[idx * 2 + 1]]));
        let val = clamp_track(raw, -100.0, 100.0, &mut clamped);
        neutral &= val == 0.0;
        let _ = fx.set(key, EffectValue::Number(val));
    }
    let _ = fx.set("preserve_luminance", EffectValue::Toggle(d[18] != 0));
    let mut notes = Vec::new();
    if !neutral {
        notes.push(ReportKind::CloseMatchColorBalance);
    }
    if clamped {
        notes.push(ReportKind::AdjustmentRangeClamped {
            adjustment: "Color Balance".into(),
        });
    }
    finish_effect(fx, canvas_size, notes, b"blnc")
}

fn parse_black_white(
    rec: &LayerRecord,
    canvas_size: [u32; 2],
    color_plan: &PsdColorPlan,
) -> AdjustmentParseResult {
    let Some(block) = rec.block(b"blwh") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "blwh".into(),
        });
    };
    let Some(desc) = parse_versioned_descriptor(&block.data) else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "blwh".into(),
        });
    };
    let Some(mut fx) = new_effect("black_white") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "blwh".into(),
        });
    };
    let mut clamped = false;
    for (psd_key, capy_key, default) in [
        ("Rd  ", "reds", 40.0),
        ("Yllw", "yellows", 60.0),
        ("Grn ", "greens", 40.0),
        ("Cyn ", "cyans", 60.0),
        ("Bl  ", "blues", 20.0),
        ("Mgnt", "magentas", 80.0),
    ] {
        let raw = desc.get_number(psd_key).unwrap_or(default) as f32;
        let val = clamp_track(raw, -100.0, 200.0, &mut clamped);
        let _ = fx.set(capy_key, EffectValue::Number(val));
    }
    let use_tint = desc.get_bool("useTint").unwrap_or(false);
    let _ = fx.set("tint", EffectValue::Toggle(use_tint));
    if let Some(tint_desc) = desc.get_object("tintColor")
        && let Some(mut color) = color_plan.descriptor_color(tint_desc)
    {
        color.rgba[3] = 1.0;
        let _ = fx.set("tint_color", EffectValue::Color(color));
    }
    let mut notes = Vec::new();
    if use_tint {
        notes.push(ReportKind::CloseMatchBlackWhite);
    }
    if clamped {
        notes.push(ReportKind::AdjustmentRangeClamped {
            adjustment: "Black & White".into(),
        });
    }
    finish_effect(fx, canvas_size, notes, b"blwh")
}

fn parse_photo_filter(
    rec: &LayerRecord,
    canvas_size: [u32; 2],
    color_plan: &PsdColorPlan,
) -> AdjustmentParseResult {
    let Some(block) = rec.block(b"phfl") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "phfl".into(),
        });
    };
    let d = &block.data;
    if d.len() < 15 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "phfl".into(),
        });
    }
    let Some(mut fx) = new_effect("photo_filter") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "phfl".into(),
        });
    };
    const PHFL_XYZ_ONE: f64 = 32768.0;
    let version = u16::from_be_bytes([d[0], d[1]]);
    let mut clamped = false;
    let (color, density, preserve) = if version == 3 && d.len() >= 19 {
        let raw_xyz = [
            i32::from_be_bytes([d[2], d[3], d[4], d[5]]),
            i32::from_be_bytes([d[6], d[7], d[8], d[9]]),
            i32::from_be_bytes([d[10], d[11], d[12], d[13]]),
        ];
        if raw_xyz.iter().any(|&v| v < 0) {
            return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
                key: "phfl".into(),
            });
        }
        let rel = raw_xyz.map(|v| f64::from(v) / PHFL_XYZ_ONE);
        if rel.iter().any(|&v| v > 2.0) {
            return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
                key: "phfl".into(),
            });
        }
        let xyz_d50 = [
            rel[0] * lab::D50[0],
            rel[1] * lab::D50[1],
            rel[2] * lab::D50[2],
        ];
        let target = color_plan.document_color.space;
        let lin_pp = rgb::apply(rgb::inverse(RgbSpace::ProPhoto.to_xyz()), xyz_d50);
        let lin = rgb::apply(RgbSpace::ProPhoto.linear_transform(target), lin_pp);
        let enc = [
            target.encode(lin[0].max(0.0)).clamp(0.0, 1.0) as f32,
            target.encode(lin[1].max(0.0)).clamp(0.0, 1.0) as f32,
            target.encode(lin[2].max(0.0)).clamp(0.0, 1.0) as f32,
            1.0,
        ];
        let c = RgbColor::new(target, enc).unwrap_or(RgbColor::WHITE);
        let raw_dens = u32::from_be_bytes([d[14], d[15], d[16], d[17]]) as f32;
        let dens = clamp_track(raw_dens, 0.0, 100.0, &mut clamped);
        (c, dens, d[18] != 0)
    } else if version == 2 && d.len() >= 17 {
        let space_id = u16::from_be_bytes([d[2], d[3]]);
        let c0 = u16::from_be_bytes([d[4], d[5]]);
        let c1 = u16::from_be_bytes([d[6], d[7]]);
        let c2 = u16::from_be_bytes([d[8], d[9]]);
        let c3 = u16::from_be_bytes([d[10], d[11]]);
        let Some(mut color) = decode_binary_color_structure(space_id, [c0, c1, c2, c3], color_plan)
        else {
            return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
                key: "phfl".into(),
            });
        };
        color.rgba[3] = 1.0;
        let raw_dens = u32::from_be_bytes([d[12], d[13], d[14], d[15]]) as f32;
        let dens = clamp_track(raw_dens, 0.0, 100.0, &mut clamped);
        (color, dens, d[16] != 0)
    } else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "phfl".into(),
        });
    };

    let _ = fx.set("color", EffectValue::Color(color));
    let _ = fx.set("density", EffectValue::Number(density));
    let _ = fx.set("preserve_luminance", EffectValue::Toggle(preserve));
    let mut notes = Vec::new();
    if density > 0.0 {
        notes.push(ReportKind::CloseMatchPhotoFilter);
    }
    if clamped {
        notes.push(ReportKind::AdjustmentRangeClamped {
            adjustment: "Photo Filter".into(),
        });
    }
    finish_effect(fx, canvas_size, notes, b"phfl")
}

fn parse_channel_mixer(
    rec: &LayerRecord,
    canvas_size: [u32; 2],
    source_mode: ColorMode,
) -> AdjustmentParseResult {
    if matches!(source_mode, ColorMode::Cmyk | ColorMode::Lab) {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "mixr".into(),
        });
    }
    let Some(block) = rec.block(b"mixr") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "mixr".into(),
        });
    };
    let d = &block.data;
    let monochrome = d.len() >= 4 && u16::from_be_bytes([d[2], d[3]]) != 0;
    let rgb_rows = if monochrome { 1 } else { 3 };
    if d.len() < 4 + rgb_rows * 10 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "mixr".into(),
        });
    }
    let Some(mut fx) = new_effect("channel_mixer") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "mixr".into(),
        });
    };
    let _ = fx.set("monochrome", EffectValue::Toggle(monochrome));

    let read_rec = |idx: usize| -> [f32; 5] {
        let base = 4 + idx * 10;
        let i16_at = |off: usize| f32::from(i16::from_be_bytes([d[base + off], d[base + off + 1]]));
        [i16_at(0), i16_at(2), i16_at(4), i16_at(6), i16_at(8)]
    };

    let mut clamped = false;
    if monochrome {
        let r = read_rec(0);
        let _ = fx.set(
            "gray_red",
            EffectValue::Number(clamp_track(r[0], -200.0, 200.0, &mut clamped)),
        );
        let _ = fx.set(
            "gray_green",
            EffectValue::Number(clamp_track(r[1], -200.0, 200.0, &mut clamped)),
        );
        let _ = fx.set(
            "gray_blue",
            EffectValue::Number(clamp_track(r[2], -200.0, 200.0, &mut clamped)),
        );
        let _ = fx.set(
            "gray_constant",
            EffectValue::Number(clamp_track(r[4], -100.0, 100.0, &mut clamped)),
        );
    } else {
        for (idx, prefix) in [(0, "red"), (1, "green"), (2, "blue")] {
            let r = read_rec(idx);
            let _ = fx.set(
                &format!("{prefix}_red"),
                EffectValue::Number(clamp_track(r[0], -200.0, 200.0, &mut clamped)),
            );
            let _ = fx.set(
                &format!("{prefix}_green"),
                EffectValue::Number(clamp_track(r[1], -200.0, 200.0, &mut clamped)),
            );
            let _ = fx.set(
                &format!("{prefix}_blue"),
                EffectValue::Number(clamp_track(r[2], -200.0, 200.0, &mut clamped)),
            );
            let _ = fx.set(
                &format!("{prefix}_constant"),
                EffectValue::Number(clamp_track(r[4], -100.0, 100.0, &mut clamped)),
            );
        }
    }

    let mut notes = Vec::new();
    if clamped {
        notes.push(ReportKind::AdjustmentRangeClamped {
            adjustment: "Channel Mixer".into(),
        });
    }
    finish_effect(fx, canvas_size, notes, b"mixr")
}

fn parse_color_lookup(
    rec: &LayerRecord,
    canvas_size: [u32; 2],
    doc_space: RgbSpace,
) -> AdjustmentParseResult {
    let Some(block) = rec.block(b"clrL") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "clrL".into(),
        });
    };
    let d = &block.data;
    if d.len() < 6 || u16::from_be_bytes([d[0], d[1]]) != 1 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "clrL".into(),
        });
    }
    let Some(desc) = parse_versioned_descriptor(&d[2..]) else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "clrL".into(),
        });
    };
    let name = desc
        .get_text("LUT3DFileName")
        .or_else(|| desc.get_text("NM  "))
        .or_else(|| desc.get_text("Nm  "))
        .filter(|s| !s.is_empty());
    let lut_bytes = desc.get_raw_data("LUT3DFileData").filter(|b| !b.is_empty());
    let profile = desc.get_raw_data("profile").filter(|b| !b.is_empty());
    let parsed = match (lut_bytes, &name, profile) {
        (Some(lut_bytes), _, _) => {
            let name = name.as_deref().unwrap_or("LUT");
            let looks_xml = lut_bytes
                .iter()
                .position(|b| !b.is_ascii_whitespace())
                .is_some_and(|i| lut_bytes[i..].starts_with(b"<"));
            match desc.get_enum("LUTFormat").as_deref() {
                Some("LUTFormat3DL") => parse_3dl_lut(lut_bytes, name),
                Some("LUTFormatLOOK") => parse_look_lut(lut_bytes, name).map(|l| (l, false)),
                _ if looks_xml => parse_look_lut(lut_bytes, name).map(|l| (l, false)),
                _ => Lut3d::parse_cube_named(lut_bytes, name).ok().map(|l| (l, false)),
            }
            .map(|(lut, close_match)| (Some(Arc::new(lut)), close_match))
        }
        (None, None, None) => Some((None, false)),
        _ => None,
    };
    let Some((lut, close_match)) = parsed else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "clrL".into(),
        });
    };
    let Some(mut fx) = new_effect("color_lookup") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "clrL".into(),
        });
    };
    if fx.set("resource", EffectValue::Lut3d(lut)).is_err() {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "clrL".into(),
        });
    }
    let _ = fx.set_choice("color_space", doc_space.id());
    let _ = fx.set("intensity", EffectValue::Number(100.0));
    let notes = if close_match {
        vec![ReportKind::CloseMatchColorLookup]
    } else {
        Vec::new()
    };
    finish_effect(fx, canvas_size, notes, b"clrL")
}

fn shaper_index(shaper: &[f32], x: f32) -> f32 {
    let last = shaper.len() - 1;
    if x <= shaper[0] {
        return 0.0;
    }
    if x >= shaper[last] {
        return last as f32;
    }
    for k in 0..last {
        if x <= shaper[k + 1] {
            let span = (shaper[k + 1] - shaper[k]).max(1e-6);
            return k as f32 + ((x - shaper[k]) / span).clamp(0.0, 1.0);
        }
    }
    last as f32
}

fn trilinear_sample_cube(table: &[[f32; 3]], n: usize, fr: f32, fg: f32, fb: f32) -> [f32; 3] {
    let max_idx = (n - 1) as f32;
    let r = fr.clamp(0.0, max_idx);
    let g = fg.clamp(0.0, max_idx);
    let b = fb.clamp(0.0, max_idx);
    let r0 = (r.floor() as usize).min(n - 1);
    let g0 = (g.floor() as usize).min(n - 1);
    let b0 = (b.floor() as usize).min(n - 1);
    let r1 = (r0 + 1).min(n - 1);
    let g1 = (g0 + 1).min(n - 1);
    let b1 = (b0 + 1).min(n - 1);
    let tr = r - r0 as f32;
    let tg = g - g0 as f32;
    let tb = b - b0 as f32;
    let at = |ri: usize, gi: usize, bi: usize| table[(bi * n + gi) * n + ri];
    let lerp = |a: [f32; 3], b: [f32; 3], t: f32| {
        [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
        ]
    };
    let c00 = lerp(at(r0, g0, b0), at(r1, g0, b0), tr);
    let c10 = lerp(at(r0, g1, b0), at(r1, g1, b0), tr);
    let c01 = lerp(at(r0, g0, b1), at(r1, g0, b1), tr);
    let c11 = lerp(at(r0, g1, b1), at(r1, g1, b1), tr);
    let c0 = lerp(c00, c10, tg);
    let c1 = lerp(c01, c11, tg);
    lerp(c0, c1, tb)
}

fn parse_3dl_lut(bytes: &[u8], title: &str) -> Option<(Lut3d, bool)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut rows: Vec<[f32; 3]> = Vec::new();
    let mut shaper: Option<Vec<f32>> = None;
    let mut max_val = 4095.0f32;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let nums: Vec<f32> = line
            .split_ascii_whitespace()
            .filter_map(|t| t.parse::<f32>().ok())
            .collect();
        if shaper.is_none() && rows.is_empty() && nums.len() >= 2 && nums.len() != 3 {
            if let Some(&last) = nums.last()
                && last > 0.0
            {
                max_val = if last <= 1023.0 {
                    4095.0
                } else {
                    last
                };
            }
            shaper = Some(nums);
            continue;
        }
        if nums.len() == 3 {
            rows.push([nums[0], nums[1], nums[2]]);
        }
    }
    if shaper.is_none() && rows.len() == 28 {
        let first = rows.remove(0);
        shaper = Some(first.to_vec());
    }
    let cube = (rows.len() as f64).cbrt().round() as u32;
    if !(2..=Lut3d::MAX_SIZE).contains(&cube) || (cube as usize).pow(3) != rows.len() {
        return None;
    }
    let peak = rows
        .iter()
        .flatten()
        .copied()
        .fold(0.0f32, f32::max);
    let scale = if peak <= 1.0 {
        1.0
    } else if peak <= 1023.0 {
        1023.0
    } else if peak <= 4095.0 {
        4095.0
    } else if peak <= 65535.0 {
        65535.0
    } else {
        max_val.max(peak)
    };
    let n = cube as usize;
    let mut reordered = vec![[0.0f32; 3]; rows.len()];
    for r in 0..n {
        for g in 0..n {
            for b in 0..n {
                let src = (r * n + g) * n + b;
                let dst = (b * n + g) * n + r;
                reordered[dst] = rows[src].map(|v| (v / scale).clamp(0.0, 1.0));
            }
        }
    }

    let mut out_cube = cube;
    let mut out_samples = reordered;
    let mut close_match = false;
    if let Some(raw_shaper) = shaper
        && raw_shaper.len() >= 2
    {
        if raw_shaper.windows(2).any(|w| !w[0].is_finite() || !w[1].is_finite() || w[1] <= w[0]) {
            return None;
        }
        let s0 = raw_shaper[0];
        let span = raw_shaper[raw_shaper.len() - 1] - s0;
        if span <= 0.0 {
            return None;
        }
        let norm: Vec<f32> = raw_shaper.iter().map(|&v| (v - s0) / span).collect();
        let tol = (1.5 / span).max(1e-3);
        let is_uniform = norm.iter().enumerate().all(|(i, &u)| {
            let expected = i as f32 / (norm.len() - 1) as f32;
            (u - expected).abs() <= tol
        });
        if !is_uniform {
            if norm.len() == n {
                let res_cube = cube.clamp(33, Lut3d::MAX_SIZE);
                let rn = res_cube as usize;
                let mut resampled = vec![[0.0f32; 3]; rn * rn * rn];
                let idxs: Vec<f32> = (0..rn)
                    .map(|i| shaper_index(&norm, i as f32 / (rn - 1) as f32))
                    .collect();
                for (bi, &fb) in idxs.iter().enumerate() {
                    for (gi, &fg) in idxs.iter().enumerate() {
                        for (ri, &fr) in idxs.iter().enumerate() {
                            resampled[(bi * rn + gi) * rn + ri] =
                                trilinear_sample_cube(&out_samples, n, fr, fg, fb);
                        }
                    }
                }
                out_cube = res_cube;
                out_samples = resampled;
            }
            close_match = true;
        }
    }

    let clean_title: Arc<str> = title
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect::<String>()
        .into();
    let lut = Lut3d::from_samples(out_cube, [[0.0; 3], [1.0; 3]], clean_title, out_samples.into())
        .ok()?;
    Some((lut, close_match))
}

fn parse_look_lut(bytes: &[u8], title: &str) -> Option<Lut3d> {
    let text = std::str::from_utf8(bytes).ok()?;
    let size_str = extract_xml_tag(text, "size")?;
    let size: u32 = size_str.trim().parse().ok()?;
    if !(2..=Lut3d::MAX_SIZE).contains(&size) {
        return None;
    }
    let data_hex = extract_xml_tag(text, "data")?;
    let hex_bytes: Vec<u8> = data_hex
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let expected_floats = (size as usize).pow(3) * 3;
    if hex_bytes.len() != expected_floats * 8 {
        return None;
    }
    let mut samples = Vec::with_capacity((size as usize).pow(3));
    for pixel_hex in hex_bytes.as_chunks::<24>().0 {
        let mut rgb = [0.0f32; 3];
        for c in 0..3 {
            let chunk = &pixel_hex[c * 8..(c + 1) * 8];
            let s = std::str::from_utf8(chunk).ok()?;
            let bits = u32::from_str_radix(s, 16).ok()?;
            let val = f32::from_bits(bits.swap_bytes());
            if !val.is_finite() {
                return None;
            }
            rgb[c] = val;
        }
        samples.push(rgb);
    }
    let clean_title: Arc<str> = title
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect::<String>()
        .into();
    Lut3d::from_samples(size, [[0.0; 3], [1.0; 3]], clean_title, samples.into()).ok()
}

fn extract_xml_tag<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let start_idx = text.find(&open)?;
    let after_open = &text[start_idx + open.len()..];
    let gt = after_open.find('>')?;
    let body = &after_open[gt + 1..];
    let end = body.find(&close)?;
    Some(&body[..end])
}

fn parse_invert(canvas_size: [u32; 2], source_mode: ColorMode) -> AdjustmentParseResult {
    let Some(fx) = new_effect("invert") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "nvrt".into(),
        });
    };
    let notes = if matches!(source_mode, ColorMode::Cmyk | ColorMode::Lab) {
        vec![ReportKind::CloseMatchInvert]
    } else {
        Vec::new()
    };
    finish_effect(fx, canvas_size, notes, b"nvrt")
}

fn parse_posterize(rec: &LayerRecord, canvas_size: [u32; 2]) -> AdjustmentParseResult {
    let Some(block) = rec.block(b"post") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "post".into(),
        });
    };
    if block.data.len() < 2 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "post".into(),
        });
    }
    let Some(mut fx) = new_effect("posterize") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "post".into(),
        });
    };
    let mut clamped = false;
    let raw_levels = f32::from(u16::from_be_bytes([block.data[0], block.data[1]]));
    let levels = clamp_track(raw_levels, 2.0, 256.0, &mut clamped);
    let _ = fx.set("levels", EffectValue::Number(levels));
    let mut notes = vec![ReportKind::CloseMatchPosterize];
    if clamped {
        notes.push(ReportKind::AdjustmentRangeClamped {
            adjustment: "Posterize".into(),
        });
    }
    finish_effect(fx, canvas_size, notes, b"post")
}

fn parse_threshold(rec: &LayerRecord, canvas_size: [u32; 2]) -> AdjustmentParseResult {
    let Some(block) = rec.block(b"thrs") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "thrs".into(),
        });
    };
    if block.data.len() < 2 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "thrs".into(),
        });
    }
    let Some(mut fx) = new_effect("threshold") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "thrs".into(),
        });
    };
    let mut clamped = false;
    let raw = f32::from(u16::from_be_bytes([block.data[0], block.data[1]])) / 255.0;
    let level = clamp_track(raw, 0.0, 1.0, &mut clamped);
    let _ = fx.set("threshold", EffectValue::Number(level));
    let _ = fx.set_choice("colors", "black_white");
    let _ = fx.set_choice("transparency", "keep");
    let mut notes = vec![ReportKind::CloseMatchThreshold];
    if clamped {
        notes.push(ReportKind::AdjustmentRangeClamped {
            adjustment: "Threshold".into(),
        });
    }
    finish_effect(fx, canvas_size, notes, b"thrs")
}

fn parse_selective_color(rec: &LayerRecord, canvas_size: [u32; 2]) -> AdjustmentParseResult {
    let Some(block) = rec.block(b"selc") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "selc".into(),
        });
    };
    let d = &block.data;
    if d.len() < 84 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "selc".into(),
        });
    }
    let Some(mut fx) = new_effect("selective_color") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "selc".into(),
        });
    };
    let absolute = u16::from_be_bytes([d[2], d[3]]) != 0;
    let _ = fx.set_choice("mode", if absolute { "absolute" } else { "relative" });

    let pages = [
        "reds", "yellows", "greens", "cyans", "blues", "magentas", "whites", "neutrals", "blacks",
    ];
    let inks = ["cyan", "magenta", "yellow", "black"];
    let mut clamped = false;
    let mut neutral = true;
    for (page_idx, page) in pages.iter().enumerate() {
        let base = 4 + (page_idx + 1) * 8;
        for (ink_idx, ink) in inks.iter().enumerate() {
            let off = base + ink_idx * 2;
            let raw = f32::from(i16::from_be_bytes([d[off], d[off + 1]]));
            let val = clamp_track(raw, -100.0, 100.0, &mut clamped);
            neutral &= val == 0.0;
            let _ = fx.set(&format!("{page}_{ink}"), EffectValue::Number(val));
        }
    }
    let mut notes = Vec::new();
    if !neutral {
        notes.push(ReportKind::CloseMatchSelectiveColor);
    }
    if clamped {
        notes.push(ReportKind::AdjustmentRangeClamped {
            adjustment: "Selective Color".into(),
        });
    }
    finish_effect(fx, canvas_size, notes, b"selc")
}

fn parse_solid_color(
    rec: &LayerRecord,
    canvas_size: [u32; 2],
    color_plan: &PsdColorPlan,
    has_pixels: bool,
) -> AdjustmentParseResult {
    let fallback = || {
        if has_pixels {
            AdjustmentParseResult::FallbackPixels(ReportKind::SolidFillAsPixels)
        } else {
            AdjustmentParseResult::Unsupported(ReportKind::UnsupportedFillWithoutPixels {
                key: "SoCo".into(),
            })
        }
    };
    let Some(block) = rec.block(b"SoCo") else {
        return fallback();
    };
    let Some(desc) = parse_versioned_descriptor(&block.data) else {
        return fallback();
    };
    let Some(clr_desc) = desc.get_object("Clr ") else {
        return fallback();
    };
    let Some(mut color) = color_plan.descriptor_color(clr_desc) else {
        return fallback();
    };
    color.rgba[3] = 1.0;
    let Some(mut fx) = new_effect("solid_color") else {
        return fallback();
    };
    let _ = fx.set("color", EffectValue::Color(color));
    finish_effect(fx, canvas_size, Vec::new(), b"SoCo")
}

#[derive(Clone)]
struct RawColorStop {
    pos: f64,
    mid: f64,
    rgb: [f64; 3],
}

#[derive(Clone)]
struct RawAlphaStop {
    pos: f64,
    mid: f64,
    alpha: f64,
}

const GRADIENT_LOCATIONS: usize = 4096;
const GRADIENT_MAX_STOPS: usize = 32;
const GRADIENT_RAMP_TOLERANCE: f64 = 0.5 / 255.0;
const GRADIENT_FIT_TOLERANCE: f64 = GRADIENT_RAMP_TOLERANCE / 10.0;

#[derive(Clone, Copy)]
enum StopPrecision {
    Binary,
    Descriptor,
}

impl StopPrecision {
    fn quantize(self, [r, g, b, a]: [f32; 4]) -> [f32; 4] {
        let level = |v: f32, levels: f64| ((f64::from(v).clamp(0.0, 1.0) * levels).round() / levels) as f32;
        match self {
            StopPrecision::Binary => [level(r, 65535.0), level(g, 65535.0), level(b, 65535.0), level(a, 255.0)],
            StopPrecision::Descriptor => [r, g, b, a.clamp(0.0, 1.0)],
        }
    }
}

fn guard_offsets(interpolation: ColorMixSpace) -> &'static [u32] {
    if interpolation == ColorMixSpace::Classic { &[1, 64] } else { &[] }
}

fn guarded_gradient_stops(
    knots: &[(u32, [f32; 4])],
    interpolation: ColorMixSpace,
    space: RgbSpace,
    precision: StopPrecision,
) -> Option<Vec<(u32, [f32; 4])>> {
    let full = GRADIENT_LOCATIONS as u32;
    let mut guards: Vec<u32> = knots
        .iter()
        .flat_map(|&(at, _)| {
            guard_offsets(interpolation).iter().flat_map(move |&d| [at.saturating_sub(d), (at + d).min(full)])
        })
        .filter(|&g| knots.iter().all(|k| k.0 != g))
        .collect();
    guards.sort_unstable();
    guards.dedup();
    let mut out = knots.to_vec();
    for g in guards {
        let next = knots.partition_point(|k| k.0 <= g);
        let (a, b) = (knots.get(next.checked_sub(1)?)?, knots.get(next)?);
        let stop = |position, rgba| Some(GradientStop { position, color: RgbColor::new(space, rgba).ok()? });
        let segment = GradientDefinition { stops: vec![stop(0.0, a.1)?, stop(1.0, b.1)?], interpolation };
        let color = segment.sample((g - a.0) as f32 / (b.0 - a.0) as f32, space).ok()?;
        out.push((g, precision.quantize(color.rgba)));
    }
    out.sort_by_key(|s| s.0);
    Some(out)
}

fn capy_written_gradient(
    color_stops: &[RawColorStop],
    alpha_stops: &[RawAlphaStop],
    interpolation: ColorMixSpace,
    space: RgbSpace,
    precision: StopPrecision,
) -> Option<GradientDefinition> {
    if color_stops.len() != alpha_stops.len() {
        return None;
    }
    let full = GRADIENT_LOCATIONS as u32;
    let written = color_stops
        .iter()
        .zip(alpha_stops)
        .map(|(c, a)| {
            let at = c.pos * GRADIENT_LOCATIONS as f64;
            (c.pos == a.pos && c.mid == 0.5 && a.mid == 0.5 && at.fract() == 0.0)
                .then(|| (at as u32, [c.rgb[0], c.rgb[1], c.rgb[2], a.alpha].map(|v| v as f32)))
        })
        .collect::<Option<Vec<_>>>()?;
    let present = |at: u32| written.binary_search_by_key(&at, |s| s.0).is_ok();
    let knots: Vec<(u32, [f32; 4])> = written
        .iter()
        .copied()
        .filter(|&(at, _)| {
            guard_offsets(interpolation)
                .iter()
                .all(|&d| present(at.saturating_sub(d)) && present((at + d).min(full)))
        })
        .collect();
    let rewritten = guarded_gradient_stops(&knots, interpolation, space, precision)?;
    let same = rewritten.len() == written.len()
        && rewritten.iter().zip(&written).all(|(w, s)| {
            w.0 == s.0 && w.1.iter().zip(s.1).all(|(x, y)| (x - y).abs() <= 1e-6)
        });
    if !same {
        return None;
    }
    let stops = knots
        .iter()
        .map(|&(at, rgba)| {
            let color = RgbColor::new(space, rgba).ok()?;
            Some(GradientStop { position: at as f32 / GRADIENT_LOCATIONS as f32, color })
        })
        .collect::<Option<Vec<_>>>()?;
    let mut def = GradientDefinition::new(stops);
    def.interpolation = interpolation;
    def.validate().ok()?;
    Some(def)
}

fn gradient_method(code: Option<&str>) -> (ColorMixSpace, bool) {
    match code {
        None | Some("Gcls") => (ColorMixSpace::Classic, true),
        Some("Lnr ") => (ColorMixSpace::LinearRgb, true),
        Some("Perc") => (ColorMixSpace::Oklab, true),
        Some(_) => (ColorMixSpace::Classic, false),
    }
}

#[derive(Clone, Copy)]
enum RampShape {
    Linear,
    Smooth { weighted: bool },
}

fn sample_ramp(stops: &[(f64, f64, f64)], t: f64, shape: RampShape) -> f64 {
    let last = stops.len() - 1;
    if t <= stops[0].0 {
        return stops[0].2;
    }
    if t >= stops[last].0 {
        return stops[last].2;
    }
    let i = stops.partition_point(|s| s.0 <= t).saturating_sub(1).min(last - 1);
    let (p0, mid, a) = stops[i];
    let (p1, _, b) = stops[i + 1];
    let span = p1 - p0;
    if span <= 0.0 {
        return b;
    }
    let u = (t - p0) / span;
    let RampShape::Smooth { weighted } = shape else {
        return a + (b - a) * midpoint_warp(u, mid);
    };
    let interval = |k: usize| stops[k + 1].0 - stops[k].0;
    let secant = |k: usize| {
        let h = interval(k);
        if h > 0.0 { (stops[k + 1].2 - stops[k].2) / h } else { 0.0 }
    };
    let tangent = |k: usize| {
        let (before, before_span) =
            if k == 0 { (0.0, interval(0)) } else { (secant(k - 1), interval(k - 1)) };
        let (after, after_span) =
            if k == last { (0.0, interval(last - 1)) } else { (secant(k), interval(k)) };
        if weighted && before_span + after_span > 0.0 {
            (before * before_span + after * after_span) / (before_span + after_span)
        } else {
            0.5 * (before + after)
        }
    };
    let (u2, u3) = (u * u, u * u * u);
    let value = (2.0 * u3 - 3.0 * u2 + 1.0) * a
        + (u3 - 2.0 * u2 + u) * span * tangent(i)
        + (3.0 * u2 - 2.0 * u3) * b
        + (u3 - u2) * span * tangent(i + 1);
    value.clamp(a.min(b), a.max(b))
}

fn bake_gradient_stops(
    color_stops: &[RawColorStop],
    alpha_stops: &[RawAlphaStop],
    reverse: bool,
    (mix_space, method_known): (ColorMixSpace, bool),
    smoothness: Option<f64>,
    document: DocumentColor,
    precision: StopPrecision,
) -> Option<(GradientDefinition, bool)> {
    if color_stops.is_empty() {
        return None;
    }
    let space = document.space;
    let midpoints = color_stops.iter().any(|s| (s.mid - 0.5).abs() > 0.01)
        || alpha_stops.iter().any(|s| (s.mid - 0.5).abs() > 0.01);
    let known = method_known && !midpoints && smoothness.is_some_and(|s| (s - 4096.0).abs() <= 1.0);
    if known
        && !reverse
        && let Some(written) = capy_written_gradient(color_stops, alpha_stops, mix_space, space, precision)
    {
        return Some((written, true));
    }
    let smooth = known && mix_space == ColorMixSpace::Classic;
    let linear_light =
        document.depth.is_float() && matches!(mix_space, ColorMixSpace::Classic | ColorMixSpace::LinearRgb);
    let channel = |s: &RawColorStop, c: usize| (s.pos, s.mid, if linear_light { space.decode(s.rgb[c]) } else { s.rgb[c] });
    let channels: [Vec<(f64, f64, f64)>; 4] = [
        color_stops.iter().map(|s| channel(s, 0)).collect(),
        color_stops.iter().map(|s| channel(s, 1)).collect(),
        color_stops.iter().map(|s| channel(s, 2)).collect(),
        alpha_stops.iter().map(|s| (s.pos, s.mid, s.alpha)).collect(),
    ];
    let sample = |location: usize, shape: RampShape| -> [f64; 4] {
        let t = location as f64 / GRADIENT_LOCATIONS as f64;
        let t = if reverse { 1.0 - t } else { t };
        std::array::from_fn(|c| {
            if channels[c].is_empty() {
                1.0
            } else {
                sample_ramp(&channels[c], t, shape).clamp(0.0, 1.0)
            }
        })
    };
    let distance =
        |a: &[f64; 4], b: &[f64; 4]| (0..4).map(|c| (a[c] - b[c]).abs()).fold(0.0, f64::max);
    let shape = if smooth { RampShape::Smooth { weighted: false } } else { RampShape::Linear };
    let target: Vec<[f64; 4]> = (0..=GRADIENT_LOCATIONS).map(|k| sample(k, shape)).collect();
    let ambiguity = if smooth {
        (0..=GRADIENT_LOCATIONS)
            .map(|k| distance(&target[k], &sample(k, RampShape::Smooth { weighted: true })))
            .fold(0.0, f64::max)
    } else {
        0.0
    };

    let mut knots: Vec<usize> = color_stops
        .iter()
        .map(|s| s.pos)
        .chain(alpha_stops.iter().map(|s| s.pos))
        .map(|p| ((if reverse { 1.0 - p } else { p }) * GRADIENT_LOCATIONS as f64).round() as usize)
        .chain([0, GRADIENT_LOCATIONS])
        .collect();
    knots.sort_unstable();
    knots.dedup();
    if knots.len() > GRADIENT_MAX_STOPS {
        knots = vec![0, GRADIENT_LOCATIONS];
    }
    let worse = |worst: (usize, f64), item: (usize, f64)| if item.1 > worst.1 { item } else { worst };
    let span_error = |k0: usize, k1: usize| {
        (k0..=k1)
            .map(|k| {
                let f = (k - k0) as f64 / (k1 - k0).max(1) as f64;
                let line: [f64; 4] =
                    std::array::from_fn(|c| target[k0][c] + (target[k1][c] - target[k0][c]) * f);
                (k, distance(&line, &target[k]))
            })
            .fold((k0, 0.0), worse)
    };
    let fit = |knots: &[usize]| knots.windows(2).map(|w| span_error(w[0], w[1])).fold((0, 0.0), worse);
    loop {
        let (worst, error) = fit(&knots);
        if error <= GRADIENT_FIT_TOLERANCE || knots.len() >= GRADIENT_MAX_STOPS {
            break;
        }
        knots.insert(knots.partition_point(|&k| k < worst), worst);
    }
    let mut i = 1;
    while i + 1 < knots.len() {
        if span_error(knots[i - 1], knots[i + 1]).1 <= GRADIENT_FIT_TOLERANCE {
            knots.remove(i);
        } else {
            i += 1;
        }
    }
    let error = fit(&knots).1;

    let stops = knots
        .iter()
        .map(|&k| {
            let rgba = std::array::from_fn(|c| if linear_light && c < 3 { space.encode(target[k][c]) } else { target[k][c] } as f32);
            let color = RgbColor::new(space, rgba).ok()?;
            Some(GradientStop { position: k as f32 / GRADIENT_LOCATIONS as f32, color })
        })
        .collect::<Option<Vec<_>>>()?;
    let mut def = GradientDefinition::new(stops);
    def.interpolation = if linear_light { ColorMixSpace::LinearRgb } else { mix_space };
    def.validate().ok()?;
    let exact = known && error <= GRADIENT_RAMP_TOLERANCE && ambiguity <= GRADIENT_RAMP_TOLERANCE;
    Some((def, exact))
}

fn midpoint_warp(t: f64, midpoint: f64) -> f64 {
    let m = midpoint.clamp(0.05, 0.95);
    if (m - 0.5).abs() < 1e-4 {
        return t;
    }
    let exp = 0.5f64.ln() / m.ln();
    t.clamp(0.0, 1.0).powf(exp)
}

fn parse_gradient_descriptor(
    grad: &Descriptor,
    reverse: bool,
    color_plan: &PsdColorPlan,
) -> Option<(GradientDefinition, bool)> {
    let form = grad.get_enum("GrdF").unwrap_or_else(|| "CstS".into());
    if form == "ClNs" {
        return None;
    }
    let method = grad.get_enum("gradientInterpolationMethodType");
    let smoothness = grad.get_number("Intr").unwrap_or(4096.0);

    let mut color_stops = Vec::new();
    if let Some(DescriptorValue::List(list)) = grad.get("Clrs") {
        for item in list {
            let (DescriptorValue::Descriptor(stop) | DescriptorValue::GlobalObject(stop)) = item
            else {
                continue;
            };
            let pos = (stop.get_number("Lctn").unwrap_or(0.0) / 4096.0).clamp(0.0, 1.0);
            let mid = (stop.get_number("Mdpn").unwrap_or(50.0) / 100.0).clamp(0.05, 0.95);
            let color_type = stop.get_enum("Type").unwrap_or_else(|| "UsrS".into());
            let rgb = match color_type.as_str() {
                "FrgC" => [0.0, 0.0, 0.0],
                "BckC" => [1.0, 1.0, 1.0],
                _ => {
                    let c = stop
                        .get_object("Clr ")
                        .and_then(|c| color_plan.descriptor_color(c))?;
                    [f64::from(c.rgba[0]), f64::from(c.rgba[1]), f64::from(c.rgba[2])]
                }
            };
            color_stops.push(RawColorStop { pos, mid, rgb });
        }
    }
    color_stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));

    let mut alpha_stops = Vec::new();
    if let Some(DescriptorValue::List(list)) = grad.get("Trns") {
        for item in list {
            let (DescriptorValue::Descriptor(stop) | DescriptorValue::GlobalObject(stop)) = item
            else {
                continue;
            };
            let pos = (stop.get_number("Lctn").unwrap_or(0.0) / 4096.0).clamp(0.0, 1.0);
            let mid = (stop.get_number("Mdpn").unwrap_or(50.0) / 100.0).clamp(0.05, 0.95);
            let alpha = (stop.get_number("Opct").unwrap_or(100.0) / 100.0).clamp(0.0, 1.0);
            alpha_stops.push(RawAlphaStop { pos, mid, alpha });
        }
    }
    alpha_stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    bake_gradient_stops(
        &color_stops,
        &alpha_stops,
        reverse,
        gradient_method(method.as_deref()),
        Some(smoothness),
        color_plan.document_color,
        StopPrecision::Descriptor,
    )
}

fn parse_gradient_map(
    rec: &LayerRecord,
    canvas_size: [u32; 2],
    color_plan: &PsdColorPlan,
) -> AdjustmentParseResult {
    let Some(block) = rec.block(b"grdm") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "grdm".into(),
        });
    };
    let d = &block.data;
    if d.len() < 4 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "grdm".into(),
        });
    }
    let reverse = d[2] != 0;
    let version = u16::from_be_bytes([d[0], d[1]]);

    let gradient = match version {
        1 => parse_binary_grdm(d, 4, reverse, gradient_method(None), color_plan),
        3 if d.len() >= 8 => {
            let method = gradient_method(Some(std::str::from_utf8(&d[4..8]).unwrap_or("")));
            parse_binary_grdm(d, 8, reverse, method, color_plan)
        }
        _ => None,
    };

    let Some((gradient, exact)) = gradient else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "grdm".into(),
        });
    };
    let Some(mut fx) = new_effect("gradient_map") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "grdm".into(),
        });
    };
    let _ = fx.set("amount", EffectValue::Number(100.0));
    if fx.set("gradient", EffectValue::Gradient(gradient)).is_err() {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "grdm".into(),
        });
    }
    let notes = if exact && color_plan.source_mode == ColorMode::Grayscale {
        Vec::new()
    } else {
        vec![ReportKind::CloseMatchGradientMap]
    };
    finish_effect(fx, canvas_size, notes, b"grdm")
}

fn parse_binary_grdm(
    d: &[u8],
    start: usize,
    reverse: bool,
    method: (ColorMixSpace, bool),
    color_plan: &PsdColorPlan,
) -> Option<(GradientDefinition, bool)> {
    let mut pos = start;
    if pos + 4 > d.len() {
        return None;
    }
    let name_len = u32::from_be_bytes([d[pos], d[pos + 1], d[pos + 2], d[pos + 3]]) as usize;
    pos += 4;
    pos = pos.checked_add(name_len.checked_mul(2)?)?;
    if pos + 2 > d.len() {
        return None;
    }
    let color_count = u16::from_be_bytes([d[pos], d[pos + 1]]) as usize;
    pos += 2;
    let mut color_stops = Vec::with_capacity(color_count);
    for _ in 0..color_count {
        if pos + 20 > d.len() {
            return None;
        }
        let loc = u32::from_be_bytes([d[pos], d[pos + 1], d[pos + 2], d[pos + 3]]);
        let mid = u32::from_be_bytes([d[pos + 4], d[pos + 5], d[pos + 6], d[pos + 7]]);
        let color_space = u16::from_be_bytes([d[pos + 8], d[pos + 9]]);
        let c0 = u16::from_be_bytes([d[pos + 10], d[pos + 11]]);
        let c1 = u16::from_be_bytes([d[pos + 12], d[pos + 13]]);
        let c2 = u16::from_be_bytes([d[pos + 14], d[pos + 15]]);
        let c3 = u16::from_be_bytes([d[pos + 16], d[pos + 17]]);
        pos += 20;
        let color = decode_binary_color_structure(color_space, [c0, c1, c2, c3], color_plan)?;
        let rgb = [
            f64::from(color.rgba[0]),
            f64::from(color.rgba[1]),
            f64::from(color.rgba[2]),
        ];
        color_stops.push(RawColorStop {
            pos: (f64::from(loc) / 4096.0).clamp(0.0, 1.0),
            mid: (f64::from(mid) / 100.0).clamp(0.05, 0.95),
            rgb,
        });
    }
    if color_stops.len() < 2 {
        return None;
    }
    if pos + 2 > d.len() {
        return None;
    }
    let alpha_count = u16::from_be_bytes([d[pos], d[pos + 1]]) as usize;
    pos += 2;
    let mut alpha_stops = Vec::with_capacity(alpha_count);
    for _ in 0..alpha_count {
        if pos + 10 > d.len() {
            return None;
        }
        let loc = u32::from_be_bytes([d[pos], d[pos + 1], d[pos + 2], d[pos + 3]]);
        let mid = u32::from_be_bytes([d[pos + 4], d[pos + 5], d[pos + 6], d[pos + 7]]);
        let op = u16::from_be_bytes([d[pos + 8], d[pos + 9]]);
        pos += 10;
        alpha_stops.push(RawAlphaStop {
            pos: (f64::from(loc) / 4096.0).clamp(0.0, 1.0),
            mid: (f64::from(mid) / 100.0).clamp(0.05, 0.95),
            alpha: (f64::from(op) / 255.0).clamp(0.0, 1.0),
        });
    }
    let smoothness = d
        .get(pos + 2..pos + 4)
        .map(|v| f64::from(u16::from_be_bytes([v[0], v[1]])));
    color_stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    alpha_stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    bake_gradient_stops(
        &color_stops,
        &alpha_stops,
        reverse,
        method,
        smoothness,
        color_plan.document_color,
        StopPrecision::Binary,
    )
}

fn parse_gradient_fill(
    rec: &LayerRecord,
    canvas_size: [u32; 2],
    color_plan: &PsdColorPlan,
) -> AdjustmentParseResult {
    let canvas = [0.0, 0.0, f64::from(canvas_size[0]), f64::from(canvas_size[1])];
    match rec
        .block(b"GdFl")
        .and_then(|block| parse_versioned_descriptor(&block.data))
        .and_then(|desc| gradient_fill_instance(&desc, canvas, canvas_size, color_plan))
    {
        Some(fx) => finish_effect(fx, canvas_size, Vec::new(), b"GdFl"),
        None => AdjustmentParseResult::FallbackPixels(ReportKind::GradientFillAsPixels),
    }
}

pub(crate) fn gradient_fill_instance(
    desc: &Descriptor,
    frame: [f64; 4],
    canvas_size: [u32; 2],
    color_plan: &PsdColorPlan,
) -> Option<EffectInstance> {
    let capy_style = match desc.get_enum("Type").as_deref().unwrap_or("Lnr ") {
        "Lnr " => "linear",
        "Rdl " => "radial",
        "Rflc" => "reflected",
        _ => return None,
    };
    let reverse = desc.get_bool("Rvrs").unwrap_or(false);
    let raw_scale = desc.get_number("Scl ").unwrap_or(100.0);
    let angle = (desc.get_number("Angl").unwrap_or(90.0) as f32).clamp(-180.0, 180.0);
    let offset = desc.get_object("Ofst");
    let offset = ["Hrzn", "Vrtc"].map(|key| offset.and_then(|o| o.get_number(key)).unwrap_or(0.0));
    let [angle, scale, cx, cy] = gradient_fill_on_pixel_grid(
        capy_style,
        angle,
        raw_scale,
        offset.map(|o| 50.0 + o),
        frame,
        canvas_size,
    )?;
    if !(10.0..=400.0).contains(&scale) || !(0.0..=100.0).contains(&cx) || !(0.0..=100.0).contains(&cy) {
        return None;
    }
    let (gradient, exact) = parse_gradient_descriptor(desc.get_object("Grad")?, reverse, color_plan)?;
    if !exact {
        return None;
    }
    let mut fx = new_effect("gradient_fill")?;
    let _ = fx.set_choice("style", capy_style);
    let _ = fx.set("angle", EffectValue::Number(angle));
    let _ = fx.set("scale", EffectValue::Number(scale));
    let _ = fx.set("center_x", EffectValue::Number(cx));
    let _ = fx.set("center_y", EffectValue::Number(cy));
    fx.set("gradient", EffectValue::Gradient(gradient)).ok()?;
    Some(fx)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportCloseMatch {
    Curves,
    HueSaturation,
    BrightnessContrast,
    Posterize,
    Threshold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportEffectClassification {
    NativeAdjustment { close_match: Option<ExportCloseMatch> },
    NativeSolidFill,
    NativeGradientFill,
    Paper,
    NonPsdGenerator,
    NonPsdFilter,
}

pub fn classify_export_effect(
    app: &EffectApplication,
    doc_space: RgbSpace,
    doc_depth: SampleDepth,
    canvas_size: [u32; 2],
) -> ExportEffectClassification {
    let view = EffectView::new(&app.program, &app.values).with_spatial(app.spatial.as_ref());
    match app.program.kind {
        EffectKind::Generator => {
            if layer_core::paper::is_paper(&app.program) {
                return ExportEffectClassification::Paper;
            }
            match app.program.id.as_ref() {
                "solid_color" => {
                    if serialize_solid_color(&view, doc_space).is_some() {
                        ExportEffectClassification::NativeSolidFill
                    } else {
                        ExportEffectClassification::NonPsdGenerator
                    }
                }
                "gradient_fill" => {
                    if serialize_gradient_fill(&view, doc_space, canvas_size).is_some() {
                        ExportEffectClassification::NativeGradientFill
                    } else {
                        ExportEffectClassification::NonPsdGenerator
                    }
                }
                _ => ExportEffectClassification::NonPsdGenerator,
            }
        }
        EffectKind::Adjustment => {
            if serialize_adjustment(&view, doc_space, doc_depth).is_some() {
                let close_match = match app.program.id.as_ref() {
                    "curves" => Some(ExportCloseMatch::Curves),
                    "hue_saturation" => Some(ExportCloseMatch::HueSaturation),
                    "brightness_contrast" => {
                        let b = effect_number(&view, "brightness").unwrap_or(0.0);
                        let c = effect_number(&view, "contrast").unwrap_or(0.0);
                        if b.abs() > 1e-4 || c.abs() > 1e-4 {
                            Some(ExportCloseMatch::BrightnessContrast)
                        } else {
                            None
                        }
                    }
                    "posterize" => Some(ExportCloseMatch::Posterize),
                    "threshold" => Some(ExportCloseMatch::Threshold),
                    _ => None,
                };
                ExportEffectClassification::NativeAdjustment { close_match }
            } else {
                ExportEffectClassification::NonPsdFilter
            }
        }
        EffectKind::Texture => ExportEffectClassification::NonPsdGenerator,
    }
}

pub fn serialize_adjustment_or_fill(
    app: &EffectApplication,
    doc_space: RgbSpace,
    doc_depth: SampleDepth,
    canvas_size: [u32; 2],
) -> Option<Vec<([u8; 4], Vec<u8>)>> {
    let view = EffectView::new(&app.program, &app.values).with_spatial(app.spatial.as_ref());
    match app.program.kind {
        EffectKind::Adjustment => serialize_adjustment(&view, doc_space, doc_depth),
        EffectKind::Generator => match app.program.id.as_ref() {
            "solid_color" => serialize_solid_color(&view, doc_space),
            "gradient_fill" => serialize_gradient_fill(&view, doc_space, canvas_size),
            _ => None,
        },
        EffectKind::Texture => None,
    }
}

pub fn solid_color_rgba(app: &EffectApplication, doc_space: RgbSpace) -> Option<[f32; 4]> {
    if app.program.id.as_ref() != "solid_color" {
        return None;
    }
    let view = EffectView::new(&app.program, &app.values);
    let color = effect_color(&view, "color")?;
    let rgb = convert_rgb_to_space(color, doc_space);
    Some([rgb[0], rgb[1], rgb[2], color.rgba[3].clamp(0.0, 1.0)])
}

fn effect_number(view: &EffectView<'_>, key: &str) -> Option<f32> {
    match view.value(key)? {
        EffectValue::Number(v) if v.is_finite() => Some(*v),
        _ => None,
    }
}

fn effect_toggle(view: &EffectView<'_>, key: &str) -> Option<bool> {
    match view.value(key)? {
        EffectValue::Toggle(v) => Some(*v),
        _ => None,
    }
}

fn effect_color(view: &EffectView<'_>, key: &str) -> Option<RgbColor> {
    match view.value(key)? {
        EffectValue::Color(c) => Some(*c),
        _ => None,
    }
}

fn effect_curve<'a>(view: &'a EffectView<'a>, key: &str) -> Option<&'a [[f32; 2]]> {
    match view.value(key)? {
        EffectValue::Curve(pts) => Some(pts.as_slice()),
        _ => None,
    }
}

fn effect_gradient<'a>(view: &'a EffectView<'a>, key: &str) -> Option<&'a GradientDefinition> {
    match view.value(key)? {
        EffectValue::Gradient(g) => Some(g),
        _ => None,
    }
}

fn convert_rgb_to_space(color: RgbColor, target: RgbSpace) -> [f32; 3] {
    if color.space == target {
        [color.rgba[0], color.rgba[1], color.rgba[2]]
    } else {
        let converted = color.space.convert(
            target,
            [
                f64::from(color.rgba[0]),
                f64::from(color.rgba[1]),
                f64::from(color.rgba[2]),
            ],
        );
        [converted[0] as f32, converted[1] as f32, converted[2] as f32]
    }
}

pub(crate) fn rgb_descriptor(rgb: [f32; 3]) -> Descriptor {
    Descriptor::new("RGBC")
        .with("Rd  ", DescriptorValue::Double(f64::from(rgb[0].clamp(0.0, 1.0)) * 255.0))
        .with("Grn ", DescriptorValue::Double(f64::from(rgb[1].clamp(0.0, 1.0)) * 255.0))
        .with("Bl  ", DescriptorValue::Double(f64::from(rgb[2].clamp(0.0, 1.0)) * 255.0))
}

fn pad_to_4(data: &mut Vec<u8>) {
    data.resize(data.len().next_multiple_of(4), 0);
}

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn put_i16(out: &mut Vec<u8>, v: f32) {
    let clamped = v.round().clamp(-32768.0, 32767.0) as i16;
    out.extend_from_slice(&clamped.to_be_bytes());
}

fn q255_u16(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u16
}

fn serialize_adjustment(
    view: &EffectView<'_>,
    doc_space: RgbSpace,
    doc_depth: SampleDepth,
) -> Option<Vec<([u8; 4], Vec<u8>)>> {
    match view.program.id.as_ref() {
        "levels" => Some(vec![(*b"levl", encode_levels(view, doc_depth)?)]),
        "curves" => Some(vec![(*b"curv", encode_curves(view)?)]),
        "brightness_contrast" => Some(encode_brightness_contrast(view)?),
        "exposure" => Some(vec![(*b"expA", encode_exposure(view)?)]),
        "vibrance" => Some(vec![(*b"vibA", encode_vibrance(view)?)]),
        "hue_saturation" => Some(vec![(*b"hue2", encode_hue_saturation(view)?)]),
        "color_balance" => Some(vec![(*b"blnc", encode_color_balance(view)?)]),
        "black_white" => Some(vec![(*b"blwh", encode_black_white(view, doc_space)?)]),
        "photo_filter" => Some(vec![(*b"phfl", encode_photo_filter(view, doc_space)?)]),
        "channel_mixer" => Some(vec![(*b"mixr", encode_channel_mixer(view)?)]),
        "color_lookup" => Some(vec![(*b"clrL", encode_color_lookup(view, doc_space)?)]),
        "invert" => Some(vec![(*b"nvrt", Vec::new())]),
        "posterize" => Some(vec![(*b"post", encode_posterize(view)?)]),
        "threshold" => Some(vec![(*b"thrs", encode_threshold(view)?)]),
        "gradient_map" => Some(vec![(*b"grdm", encode_gradient_map(view, doc_space)?)]),
        "selective_color" => Some(vec![(*b"selc", encode_selective_color(view)?)]),
        _ => None,
    }
}

fn encode_levels(view: &EffectView<'_>, doc_depth: SampleDepth) -> Option<Vec<u8>> {
    let clamp_input = effect_toggle(view, "clamp_input").unwrap_or(false);
    let clamp_output = effect_toggle(view, "clamp_output").unwrap_or(false);
    if doc_depth.is_float() && (!clamp_input || !clamp_output) {
        return None;
    }
    let mut out = Vec::with_capacity(2 + 29 * 10);
    put_u16(&mut out, 2);
    for prefix in ["", "red_", "green_", "blue_"] {
        let ib = effect_number(view, &format!("{prefix}black"))?;
        let iw = effect_number(view, &format!("{prefix}white"))?;
        let ob = effect_number(view, &format!("{prefix}output_black"))?;
        let ow = effect_number(view, &format!("{prefix}output_white"))?;
        let gamma = effect_number(view, &format!("{prefix}gamma"))?;
        if [ib, iw, ob, ow].iter().any(|&v| !(-1e-4..=1.0001).contains(&v)) {
            return None;
        }
        if !clamp_input
            && ((ib > 1e-4 && ob > 1e-4)
                || (iw < 1.0 - 1e-4 && ow < 1.0 - 1e-4)
                || (ob > ow && (ib > 1e-4 || iw < 1.0 - 1e-4)))
        {
            return None;
        }
        put_u16(&mut out, q255_u16(ib));
        put_u16(&mut out, q255_u16(iw));
        put_u16(&mut out, q255_u16(ob));
        put_u16(&mut out, q255_u16(ow));
        put_u16(&mut out, (gamma * 100.0).round().clamp(10.0, 999.0) as u16);
    }
    for _ in 4..29 {
        put_u16(&mut out, 0);
        put_u16(&mut out, 255);
        put_u16(&mut out, 0);
        put_u16(&mut out, 255);
        put_u16(&mut out, 100);
    }
    Some(out)
}

fn resample_curve_to_19(pts: &[[f32; 2]]) -> Vec<[f32; 2]> {
    if pts.len() <= 19 {
        return pts.to_vec();
    }
    let mut out = Vec::with_capacity(19);
    for i in 0..19 {
        let idx = (i * (pts.len() - 1) + 9) / 18;
        out.push(pts[idx.min(pts.len() - 1)]);
    }
    out
}

fn encode_curves(view: &EffectView<'_>) -> Option<Vec<u8>> {
    if view.choice("domain").unwrap_or("encoded_rgb") != "encoded_rgb" {
        return None;
    }
    let channels = [
        effect_curve(view, "rgb")?,
        effect_curve(view, "red")?,
        effect_curve(view, "green")?,
        effect_curve(view, "blue")?,
    ];
    let sampled: [Vec<[f32; 2]>; 4] = channels.map(resample_curve_to_19);
    let mut out = Vec::new();
    out.push(0);
    put_u16(&mut out, 1);
    out.extend_from_slice(&0b1111u32.to_be_bytes());
    for pts in &sampled {
        put_u16(&mut out, pts.len() as u16);
        for p in pts {
            put_u16(&mut out, q255_u16(p[1]));
            put_u16(&mut out, q255_u16(p[0]));
        }
    }
    out.extend_from_slice(b"Crv ");
    put_u16(&mut out, 4);
    out.extend_from_slice(&(sampled.len() as u32).to_be_bytes());
    for (ch_idx, pts) in sampled.iter().enumerate() {
        put_u16(&mut out, ch_idx as u16);
        put_u16(&mut out, pts.len() as u16);
        for p in pts {
            put_u16(&mut out, q255_u16(p[1]));
            put_u16(&mut out, q255_u16(p[0]));
        }
    }
    pad_to_4(&mut out);
    Some(out)
}

fn encode_brightness_contrast(view: &EffectView<'_>) -> Option<Vec<([u8; 4], Vec<u8>)>> {
    let brightness = effect_number(view, "brightness")?.clamp(-100.0, 100.0);
    let contrast = effect_number(view, "contrast")?.clamp(-100.0, 100.0);
    let mut brit = Vec::with_capacity(8);
    put_i16(&mut brit, brightness);
    put_i16(&mut brit, contrast);
    put_u16(&mut brit, 127);
    brit.push(0);
    brit.push(0);
    let desc = Descriptor::new("null")
        .with("Vrsn", DescriptorValue::Integer(1))
        .with("Brgh", DescriptorValue::Integer(brightness.round() as i32))
        .with("Cntr", DescriptorValue::Integer(contrast.round() as i32))
        .with("means", DescriptorValue::Integer(127))
        .with("Lab ", DescriptorValue::Boolean(false))
        .with("useLegacy", DescriptorValue::Boolean(false))
        .with("Auto", DescriptorValue::Boolean(false));
    let mut cged = VersionedDescriptor::new(desc).to_bytes();
    pad_to_4(&mut cged);
    Some(vec![(*b"brit", brit), (*b"CgEd", cged)])
}

fn encode_exposure(view: &EffectView<'_>) -> Option<Vec<u8>> {
    let exposure = effect_number(view, "exposure")?.clamp(-126.0, 126.0);
    let offset = effect_number(view, "offset")?.clamp(-0.5, 0.5);
    let gamma = effect_number(view, "gamma")?.clamp(0.01, 9.99);
    let mut out = Vec::with_capacity(16);
    put_u16(&mut out, 1);
    out.extend_from_slice(&exposure.to_be_bytes());
    out.extend_from_slice(&offset.to_be_bytes());
    out.extend_from_slice(&gamma.to_be_bytes());
    out.push(1);
    pad_to_4(&mut out);
    Some(out)
}

fn encode_vibrance(view: &EffectView<'_>) -> Option<Vec<u8>> {
    let vibrance = effect_number(view, "vibrance")?.clamp(-100.0, 100.0);
    let saturation = effect_number(view, "saturation")?.clamp(-100.0, 100.0);
    let protect_skin = effect_toggle(view, "protect_skin").unwrap_or(true);
    if vibrance > 0.0 && !protect_skin {
        return None;
    }
    let desc = Descriptor::new("null")
        .with("vibrance", DescriptorValue::Integer(vibrance.round() as i32))
        .with("Strt", DescriptorValue::Integer(saturation.round() as i32));
    let mut out = VersionedDescriptor::new(desc).to_bytes();
    pad_to_4(&mut out);
    Some(out)
}

fn encode_hue_saturation(view: &EffectView<'_>) -> Option<Vec<u8>> {
    let colorize = effect_toggle(view, "colorize")?;
    let lightness = effect_number(view, "lightness")?.clamp(-100.0, 100.0);
    let (col_hsl, master_hsl) = if colorize {
        let ch = effect_number(view, "colorize_hue")?.rem_euclid(360.0);
        let cs = effect_number(view, "colorize_saturation")?.clamp(0.0, 100.0);
        let signed_h = if ch > 180.0 { ch - 360.0 } else { ch };
        ([signed_h, cs, lightness], [0.0, 0.0, 0.0])
    } else {
        let mh = effect_number(view, "hue")?.clamp(-180.0, 180.0);
        let ms = effect_number(view, "saturation")?.clamp(-100.0, 100.0);
        ([30.0, 25.0, 0.0], [mh, ms, lightness])
    };
    let mut out = Vec::with_capacity(100);
    put_u16(&mut out, 2);
    out.push(u8::from(colorize));
    out.push(0);
    for v in col_hsl.into_iter().chain(master_hsl) {
        put_i16(&mut out, v);
    }
    let range_defaults: [(&str, [u16; 4]); 6] = [
        ("reds", [315, 345, 15, 45]),
        ("yellows", [15, 45, 75, 105]),
        ("greens", [75, 105, 135, 165]),
        ("cyans", [135, 165, 195, 225]),
        ("blues", [195, 225, 255, 285]),
        ("magentas", [255, 285, 315, 345]),
    ];
    for (prefix, default_bounds) in range_defaults {
        let dh = effect_number(view, &format!("{prefix}_hue")).unwrap_or(0.0).clamp(-180.0, 180.0);
        let ds = effect_number(view, &format!("{prefix}_saturation")).unwrap_or(0.0).clamp(-100.0, 100.0);
        let dl = effect_number(view, &format!("{prefix}_lightness")).unwrap_or(0.0).clamp(-100.0, 100.0);
        let bounds = if dh != 0.0 || ds != 0.0 || dl != 0.0 {
            let center = effect_number(view, &format!("{prefix}_center")).unwrap_or(0.0);
            let width = effect_number(view, &format!("{prefix}_width")).unwrap_or(30.0).clamp(0.0, 180.0);
            let feather = effect_number(view, &format!("{prefix}_feather")).unwrap_or(30.0).clamp(0.0, 90.0);
            let r1 = (center - width * 0.5).rem_euclid(360.0);
            let r2 = (center + width * 0.5).rem_euclid(360.0);
            let r0 = (r1 - feather).rem_euclid(360.0);
            let r3 = (r2 + feather).rem_euclid(360.0);
            [r0, r1, r2, r3].map(|a| a.round() as u16 % 360)
        } else {
            default_bounds
        };
        for b in bounds {
            put_u16(&mut out, b);
        }
        put_i16(&mut out, dh);
        put_i16(&mut out, ds);
        put_i16(&mut out, dl);
    }
    pad_to_4(&mut out);
    Some(out)
}

fn encode_color_balance(view: &EffectView<'_>) -> Option<Vec<u8>> {
    let keys = [
        "shadows_red",
        "shadows_green",
        "shadows_blue",
        "midtones_red",
        "midtones_green",
        "midtones_blue",
        "highlights_red",
        "highlights_green",
        "highlights_blue",
    ];
    let mut out = Vec::with_capacity(20);
    for key in keys {
        put_i16(&mut out, effect_number(view, key)?.clamp(-100.0, 100.0));
    }
    out.push(u8::from(effect_toggle(view, "preserve_luminance")?));
    out.push(0);
    Some(out)
}

fn encode_black_white(view: &EffectView<'_>, doc_space: RgbSpace) -> Option<Vec<u8>> {
    let mut desc = Descriptor::new("null");
    for (psd_key, capy_key) in [
        ("Rd  ", "reds"),
        ("Yllw", "yellows"),
        ("Grn ", "greens"),
        ("Cyn ", "cyans"),
        ("Bl  ", "blues"),
        ("Mgnt", "magentas"),
    ] {
        let v = effect_number(view, capy_key)?.clamp(-200.0, 300.0);
        desc = desc.with(psd_key, DescriptorValue::Integer(v.round() as i32));
    }
    let use_tint = effect_toggle(view, "tint")?;
    let tint_rgb = effect_color(view, "tint_color")
        .map(|c| convert_rgb_to_space(c, doc_space))
        .unwrap_or([225.0 / 255.0, 211.0 / 255.0, 179.0 / 255.0]);
    let desc = desc
        .with("useTint", DescriptorValue::Boolean(use_tint))
        .with("tintColor", DescriptorValue::Descriptor(rgb_descriptor(tint_rgb)))
        .with("bwPresetKind", DescriptorValue::Integer(1))
        .with("blackAndWhitePresetFileName", DescriptorValue::Text(UnicodeString::new_nul("")));
    let mut out = VersionedDescriptor::new(desc).to_bytes();
    pad_to_4(&mut out);
    Some(out)
}

fn encode_photo_filter(view: &EffectView<'_>, doc_space: RgbSpace) -> Option<Vec<u8>> {
    let raw_color = effect_color(view, "color")?;
    let color = convert_rgb_to_space(raw_color, doc_space);
    let density = (effect_number(view, "density")?.clamp(0.0, 100.0)
        * raw_color.rgba[3].clamp(0.0, 1.0))
    .clamp(0.0, 100.0);
    let preserve = effect_toggle(view, "preserve_luminance")?;
    let mut out = Vec::with_capacity(20);
    put_u16(&mut out, 2);
    put_u16(&mut out, 0);
    for c in color {
        put_u16(&mut out, (c.clamp(0.0, 1.0) * 65535.0).round() as u16);
    }
    put_u16(&mut out, 0);
    out.extend_from_slice(&(density.round() as u32).to_be_bytes());
    out.push(u8::from(preserve));
    out.extend_from_slice(&[0, 0, 0]);
    Some(out)
}

fn encode_channel_mixer(view: &EffectView<'_>) -> Option<Vec<u8>> {
    let monochrome = effect_toggle(view, "monochrome")?;
    let mut out = Vec::with_capacity(44);
    put_u16(&mut out, 1);
    put_u16(&mut out, u16::from(monochrome));
    let mut write_row = |r: f32, g: f32, b: f32, c: f32| {
        put_i16(&mut out, r.clamp(-200.0, 200.0));
        put_i16(&mut out, g.clamp(-200.0, 200.0));
        put_i16(&mut out, b.clamp(-200.0, 200.0));
        put_u16(&mut out, 0);
        put_i16(&mut out, c.clamp(-200.0, 200.0));
    };
    if monochrome {
        let r = effect_number(view, "gray_red")?;
        let g = effect_number(view, "gray_green")?;
        let b = effect_number(view, "gray_blue")?;
        let c = effect_number(view, "gray_constant")?;
        write_row(r, g, b, c);
        write_row(0.0, 0.0, 0.0, 0.0);
        write_row(0.0, 0.0, 0.0, 0.0);
        write_row(r, g, b, c);
    } else {
        let rows = [
            (
                effect_number(view, "red_red")?,
                effect_number(view, "red_green")?,
                effect_number(view, "red_blue")?,
                effect_number(view, "red_constant")?,
            ),
            (
                effect_number(view, "green_red")?,
                effect_number(view, "green_green")?,
                effect_number(view, "green_blue")?,
                effect_number(view, "green_constant")?,
            ),
            (
                effect_number(view, "blue_red")?,
                effect_number(view, "blue_green")?,
                effect_number(view, "blue_blue")?,
                effect_number(view, "blue_constant")?,
            ),
        ];
        for (r, g, b, c) in rows {
            write_row(r, g, b, c);
        }
        write_row(rows[0].0, rows[0].1, rows[0].2, rows[0].3);
    }
    Some(out)
}

fn serialize_lut_cube(lut: &Lut3d) -> Option<Vec<u8>> {
    use std::fmt::Write;
    let [min, max] = lut.domain();
    if min.iter().any(|&v| v.abs() > 1e-4) || max.iter().any(|&v| (v - 1.0).abs() > 1e-4) {
        return None;
    }
    let samples = lut.samples()?;
    let mut text = String::new();
    let title = lut.title();
    if !title.is_empty() {
        let _ = writeln!(text, "TITLE \"{title}\"");
    }
    let _ = writeln!(text, "LUT_3D_SIZE {}", lut.size());
    for [r, g, b] in samples {
        let _ = writeln!(text, "{r:.6} {g:.6} {b:.6}");
    }
    Some(text.into_bytes())
}

fn encode_color_lookup(view: &EffectView<'_>, doc_space: RgbSpace) -> Option<Vec<u8>> {
    let desc = match view.lut3d() {
        Some(lut) => color_lookup_table_descriptor(view, lut, doc_space)?,
        None => Descriptor::new("null"),
    };
    let mut out = Vec::new();
    put_u16(&mut out, 1);
    out.extend_from_slice(&VersionedDescriptor::new(desc).to_bytes());
    pad_to_4(&mut out);
    Some(out)
}

fn color_lookup_table_descriptor(
    view: &EffectView<'_>,
    lut: &Lut3d,
    doc_space: RgbSpace,
) -> Option<Descriptor> {
    let intensity = effect_number(view, "intensity").unwrap_or(100.0);
    if (intensity - 100.0).abs() > 0.5 {
        return None;
    }
    if view.choice("color_space").is_some_and(|space| space != doc_space.id()) {
        return None;
    }
    let cube_bytes = serialize_lut_cube(lut)?;
    let raw_title = lut.title();
    let name = if raw_title.is_empty() {
        "LUT.cube".to_string()
    } else if raw_title.to_ascii_lowercase().ends_with(".cube") {
        raw_title.to_string()
    } else {
        format!("{raw_title}.cube")
    };
    let en = |t: &str, v: &str| DescriptorValue::Enumerated {
        type_id: Id::new(t),
        value: Id::new(v),
    };
    Some(
        Descriptor::new("null")
            .with("lookupType", en("colorLookupType", "3DLUT"))
            .with("NM  ", DescriptorValue::Text(UnicodeString::new_nul(&name)))
            .with("Dthr", DescriptorValue::Boolean(false))
            .with("profile", DescriptorValue::RawData(Vec::new()))
            .with("LUTFormat", en("LUTFormatType", "LUTFormatCUBE"))
            .with("dataOrder", en("colorLookupOrder", "rgbOrder"))
            .with("tableOrder", en("colorLookupOrder", "bgrOrder"))
            .with("LUT3DFileData", DescriptorValue::RawData(cube_bytes))
            .with("LUT3DFileName", DescriptorValue::Text(UnicodeString::new_nul(&name))),
    )
}

fn encode_posterize(view: &EffectView<'_>) -> Option<Vec<u8>> {
    let raw = effect_number(view, "levels")?.round();
    if !(2.0..=255.0).contains(&raw) {
        return None;
    }
    let levels = raw as u16;
    let mut out = Vec::with_capacity(4);
    put_u16(&mut out, levels);
    put_u16(&mut out, 0);
    Some(out)
}

fn encode_threshold(view: &EffectView<'_>) -> Option<Vec<u8>> {
    if view.choice("colors").unwrap_or("black_white") != "black_white" {
        return None;
    }
    if view.choice("transparency").unwrap_or("keep") != "keep" {
        return None;
    }
    let threshold = effect_number(view, "threshold")?;
    if !(0.0..=1.0).contains(&threshold) {
        return None;
    }
    let level = q255_u16(threshold).max(1);
    let mut out = Vec::with_capacity(4);
    put_u16(&mut out, level);
    put_u16(&mut out, 0);
    Some(out)
}

fn photoshop_gradient_stops(
    grad: &GradientDefinition,
    doc_space: RgbSpace,
    precision: StopPrecision,
) -> Option<Vec<(u32, [f32; 4])>> {
    let knots: Vec<(u32, [f32; 4])> = grad
        .stops
        .iter()
        .map(|s| {
            let at = (f64::from(s.position.clamp(0.0, 1.0)) * GRADIENT_LOCATIONS as f64).round() as u32;
            let [r, g, b] = convert_rgb_to_space(s.color, doc_space);
            (at, precision.quantize([r, g, b, s.color.rgba[3]]))
        })
        .collect();
    guarded_gradient_stops(&knots, grad.interpolation, doc_space, precision)
}

fn encode_gradient_map(view: &EffectView<'_>, doc_space: RgbSpace) -> Option<Vec<u8>> {
    let amount = effect_number(view, "amount").unwrap_or(100.0);
    if (amount - 100.0).abs() > 0.5 {
        return None;
    }
    let grad = effect_gradient(view, "gradient")?;
    if grad.stops.len() < 2 {
        return None;
    }
    let method_code: Option<[u8; 4]> = match grad.interpolation {
        ColorMixSpace::Classic => None,
        ColorMixSpace::LinearRgb => Some(*b"Lnr "),
        ColorMixSpace::Oklab => Some(*b"Perc"),
        ColorMixSpace::Paint => None,
    };
    let mut out = Vec::new();
    put_u16(&mut out, if method_code.is_some() { 3 } else { 1 });
    out.push(0);
    out.push(0);
    if let Some(code) = method_code {
        out.extend_from_slice(&code);
    }
    let name: Vec<u16> = "Custom".encode_utf16().chain(std::iter::once(0)).collect();
    out.extend_from_slice(&(name.len() as u32).to_be_bytes());
    for u in name {
        put_u16(&mut out, u);
    }
    let stops = photoshop_gradient_stops(grad, doc_space, StopPrecision::Binary)?;
    let count = u16::try_from(stops.len()).ok()?;
    put_u16(&mut out, count);
    for &(location, rgba) in &stops {
        out.extend_from_slice(&location.to_be_bytes());
        out.extend_from_slice(&50u32.to_be_bytes());
        put_u16(&mut out, 0);
        for c in &rgba[..3] {
            put_u16(&mut out, (c * 65535.0).round() as u16);
        }
        put_u16(&mut out, 0);
        put_u16(&mut out, 0);
    }
    put_u16(&mut out, count);
    for &(location, rgba) in &stops {
        out.extend_from_slice(&location.to_be_bytes());
        out.extend_from_slice(&50u32.to_be_bytes());
        put_u16(&mut out, q255_u16(rgba[3]));
    }
    put_u16(&mut out, 2);
    put_u16(&mut out, GRADIENT_LOCATIONS as u16);
    put_u16(&mut out, 32);
    put_u16(&mut out, 0);
    out.extend_from_slice(&0u32.to_be_bytes());
    put_u16(&mut out, 0);
    put_u16(&mut out, 0);
    out.extend_from_slice(&2048u32.to_be_bytes());
    put_u16(&mut out, 3);
    for x in [0u16, 0, 0, 0, 0x8000, 0x8000, 0x8000, 0x8000] {
        put_u16(&mut out, x);
    }
    put_u16(&mut out, 0);
    pad_to_4(&mut out);
    Some(out)
}

fn encode_selective_color(view: &EffectView<'_>) -> Option<Vec<u8>> {
    let absolute = view.choice("mode").unwrap_or("relative") == "absolute";
    let mut out = Vec::with_capacity(84);
    put_u16(&mut out, 1);
    put_u16(&mut out, u16::from(absolute));
    out.extend_from_slice(&[0u8; 8]);
    let pages = [
        "reds", "yellows", "greens", "cyans", "blues", "magentas", "whites", "neutrals", "blacks",
    ];
    let inks = ["cyan", "magenta", "yellow", "black"];
    for page in pages {
        for ink in inks {
            let v = effect_number(view, &format!("{page}_{ink}"))?.clamp(-100.0, 100.0);
            put_i16(&mut out, v);
        }
    }
    Some(out)
}

fn serialize_solid_color(
    view: &EffectView<'_>,
    doc_space: RgbSpace,
) -> Option<Vec<([u8; 4], Vec<u8>)>> {
    let color = effect_color(view, "color")?;
    if color.rgba[3] < 0.999 {
        return None;
    }
    let rgb = convert_rgb_to_space(color, doc_space);
    if rgb.iter().any(|&v| !v.is_finite() || !(0.0..=1.0).contains(&v)) {
        return None;
    }
    let desc = Descriptor::new("null").with("Clr ", DescriptorValue::Descriptor(rgb_descriptor(rgb)));
    let mut bytes = VersionedDescriptor::new(desc).to_bytes();
    pad_to_4(&mut bytes);
    Some(vec![(*b"SoCo", bytes)])
}

fn gradient_fill_on_pixel_grid(
    style: &str,
    angle_deg: f32,
    psd_scale: f64,
    center_percent: [f64; 2],
    frame: [f64; 4],
    canvas_size: [u32; 2],
) -> Option<[f32; 4]> {
    let frame_size = [frame[2].max(1.0), frame[3].max(1.0)];
    let ratio = gradient_fill_psd_scale_ratio(style, angle_deg, frame_size.map(|v| v.round() as u32))?;
    let extent = canvas_size.map(|v| f64::from(v.max(1)));
    let span = |direction: [f64; 2], size: [f64; 2]| match style {
        "radial" => 0.5 * size[0].hypot(size[1]),
        _ => direction[0].abs() * size[0] + direction[1].abs() * size[1],
    };
    let (sin, cos) = f64::from(angle_deg).to_radians().sin_cos();
    let axis = [cos, -sin];
    let length = psd_scale / ratio / 100.0 * span(axis, frame_size);
    let center = [0, 1].map(|i| frame[i] + frame_size[i] * center_percent[i] / 100.0);
    let lead = if style == "linear" { 0.5 } else { 0.0 };
    let snap = |p: f64| (p + 1e-6).floor() + 0.5;
    let start = [0, 1].map(|i| snap(center[i] - axis[i] * length * lead));
    let (end, length) = if style == "radial" {
        ([0, 1].map(|i| start[i] + axis[i] * length), length)
    } else {
        let end = [0, 1].map(|i| snap(center[i] + axis[i] * length * (1.0 - lead)));
        (end, (end[0] - start[0]).hypot(end[1] - start[1]))
    };
    let direction = [0, 1].map(|i| (end[i] - start[i]) / length);
    let angle = (-direction[1]).atan2(direction[0]).to_degrees();
    let center = [0, 1].map(|i| 100.0 * (start[i] + (end[i] - start[i]) * lead) / extent[i]);
    let scale = 100.0 * length / span(direction, extent);
    let values = [angle, scale, center[0], center[1]].map(|v| v as f32);
    values.iter().all(|v| v.is_finite()).then_some(values)
}

fn gradient_fill_psd_scale_ratio(
    style: &str,
    angle_deg: f32,
    canvas_size: [u32; 2],
) -> Option<f64> {
    let w = f64::from(canvas_size[0].max(1));
    let h = f64::from(canvas_size[1].max(1));
    let (s, c) = f64::from(angle_deg).to_radians().sin_cos();
    let capy_linear = c.abs() * w + s.abs() * h;
    let psd_chord = (w / c.abs().max(1e-6)).min(h / s.abs().max(1e-6)).max(1.0);
    let psd_len = ((c * w).powi(2) + (s * h).powi(2)).sqrt().max(1.0);
    let ratio = match style {
        "linear" => capy_linear / psd_chord,
        "reflected" => 2.0 * capy_linear / psd_chord,
        "radial" => w.hypot(h) / psd_len,
        _ => return None,
    };
    (ratio.is_finite() && ratio > 0.0).then_some(ratio)
}

fn serialize_gradient_fill(
    view: &EffectView<'_>,
    doc_space: RgbSpace,
    canvas_size: [u32; 2],
) -> Option<Vec<([u8; 4], Vec<u8>)>> {
    let grad = effect_gradient(view, "gradient")?;
    if grad.stops.len() < 2 {
        return None;
    }
    let style_name = view.choice("style")?;
    let style_code = match style_name {
        "linear" => "Lnr ",
        "radial" => "Rdl ",
        "reflected" => "Rflc",
        _ => return None,
    };
    let angle = effect_number(view, "angle")?.clamp(-180.0, 180.0);
    let scale = effect_number(view, "scale")?;
    if !(10.0..=400.0).contains(&scale) {
        return None;
    }
    let ratio = gradient_fill_psd_scale_ratio(style_name, angle, canvas_size)?;
    let psd_scale = (f64::from(scale) * ratio) as f32;
    if !(10.0..=1000.0).contains(&psd_scale) {
        return None;
    }
    let cx = effect_number(view, "center_x")?;
    let cy = effect_number(view, "center_y")?;
    if !(0.0..=100.0).contains(&cx) || !(0.0..=100.0).contains(&cy) {
        return None;
    }
    let method_code = match grad.interpolation {
        ColorMixSpace::Classic => "Gcls",
        ColorMixSpace::LinearRgb => "Lnr ",
        ColorMixSpace::Oklab => "Perc",
        ColorMixSpace::Paint => "Gcls",
    };

    let stops = photoshop_gradient_stops(grad, doc_space, StopPrecision::Descriptor)?;
    let mut clrs = Vec::with_capacity(stops.len());
    let mut trns = Vec::with_capacity(stops.len());
    for (location, [r, g, b, alpha]) in stops {
        if [r, g, b].iter().any(|&v| !v.is_finite() || !(0.0..=1.0).contains(&v)) {
            return None;
        }
        let loc = location as i32;
        clrs.push(DescriptorValue::Descriptor(
            Descriptor::new("Clrt")
                .with("Clr ", DescriptorValue::Descriptor(rgb_descriptor([r, g, b])))
                .with(
                    "Type",
                    DescriptorValue::Enumerated {
                        type_id: Id::new("Clry"),
                        value: Id::new("UsrS"),
                    },
                )
                .with("Lctn", DescriptorValue::Integer(loc))
                .with("Mdpn", DescriptorValue::Integer(50)),
        ));
        trns.push(DescriptorValue::Descriptor(
            Descriptor::new("TrnS")
                .with(
                    "Opct",
                    DescriptorValue::UnitFloat {
                        unit: *b"#Prc",
                        value: f64::from(alpha) * 100.0,
                    },
                )
                .with("Lctn", DescriptorValue::Integer(loc))
                .with("Mdpn", DescriptorValue::Integer(50)),
        ));
    }

    let grad_desc = Descriptor::new("Grdn")
        .with("Nm  ", DescriptorValue::Text(UnicodeString::new_nul("Custom")))
        .with(
            "GrdF",
            DescriptorValue::Enumerated {
                type_id: Id::new("GrdF"),
                value: Id::new("CstS"),
            },
        )
        .with("Intr", DescriptorValue::Double(4096.0))
        .with(
            "gradientInterpolationMethodType",
            DescriptorValue::Enumerated {
                type_id: Id::new("gradientInterpolationMethodType"),
                value: Id::new(method_code),
            },
        )
        .with("Clrs", DescriptorValue::List(clrs))
        .with("Trns", DescriptorValue::List(trns));

    let mut desc = Descriptor::new("null")
        .with(
            "Angl",
            DescriptorValue::UnitFloat {
                unit: *b"#Ang",
                value: f64::from(angle),
            },
        )
        .with(
            "Type",
            DescriptorValue::Enumerated {
                type_id: Id::new("GrdT"),
                value: Id::new(style_code),
            },
        )
        .with(
            "Scl ",
            DescriptorValue::UnitFloat {
                unit: *b"#Prc",
                value: f64::from(psd_scale),
            },
        )
        .with("Algn", DescriptorValue::Boolean(true))
        .with(
            "gradientsInterpolationMethod",
            DescriptorValue::Enumerated {
                type_id: Id::new("gradientInterpolationMethodType"),
                value: Id::new(method_code),
            },
        )
        .with("Grad", DescriptorValue::Descriptor(grad_desc));

    let ox = cx - 50.0;
    let oy = cy - 50.0;
    if ox.abs() > 1e-3 || oy.abs() > 1e-3 {
        let ofst = Descriptor::new("Pnt ")
            .with(
                "Hrzn",
                DescriptorValue::UnitFloat {
                    unit: *b"#Prc",
                    value: f64::from(ox),
                },
            )
            .with(
                "Vrtc",
                DescriptorValue::UnitFloat {
                    unit: *b"#Prc",
                    value: f64::from(oy),
                },
            );
        desc = desc.with("Ofst", DescriptorValue::Descriptor(ofst));
    }

    let mut bytes = VersionedDescriptor::new(desc).to_bytes();
    pad_to_4(&mut bytes);
    Some(vec![(*b"GdFl", bytes)])
}
