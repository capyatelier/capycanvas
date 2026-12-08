use crate::{color::PsdColorPlan, report::ReportKind};
use layer_core::{
    ColorMixSpace, EffectApplication, EffectInstance, EffectValue, GradientDefinition,
    GradientStop, Lut3d, bundled_effect_catalog,
    color::{RgbColor, RgbSpace, lab, rgb},
};
use psd_format::{
    ColorMode, Descriptor, LayerRecord, VersionedDescriptor,
    descriptor::Value as DescriptorValue,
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
        *b"levl", *b"curv", *b"CgEd", *b"brit", *b"expA", *b"vibA", *b"hue2", *b"hue ",
        *b"blnc", *b"blwh", *b"phfl", *b"mixr", *b"clrL", *b"nvrt", *b"post", *b"thrs",
        *b"grdm", *b"selc",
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
        b"nvrt" => parse_invert(canvas_size),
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

    if let Some(block) = rec.block(b"CgEd") {
        let Some(desc) = parse_versioned_descriptor(&block.data) else {
            return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
                key: "CgEd".into(),
            });
        };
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
        key: "brit".into(),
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
        let _ = fx.set(key, EffectValue::Number(val));
    }
    let _ = fx.set("preserve_luminance", EffectValue::Toggle(d[18] != 0));
    let mut notes = Vec::new();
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
    if d.len() < 44 {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "mixr".into(),
        });
    }
    let Some(mut fx) = new_effect("channel_mixer") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "mixr".into(),
        });
    };

    let monochrome = u16::from_be_bytes([d[2], d[3]]) != 0;
    let _ = fx.set("monochrome", EffectValue::Toggle(monochrome));

    let read_rec = |idx: usize| -> [f32; 5] {
        let base = 4 + idx * 10;
        let i16_at = |off: usize| f32::from(i16::from_be_bytes([d[base + off], d[base + off + 1]]));
        [i16_at(0), i16_at(2), i16_at(4), i16_at(6), i16_at(8)]
    };

    let row_count = (d.len() - 4) / 10;
    if (0..row_count).any(|idx| read_rec(idx)[3] != 0.0) {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "mixr".into(),
        });
    }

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
    let Some(lut_bytes) = desc.get_raw_data("LUT3DFileData").filter(|b| !b.is_empty()) else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "clrL".into(),
        });
    };
    let name = desc
        .get_text("LUT3DFileName")
        .or_else(|| desc.get_text("NM  "))
        .or_else(|| desc.get_text("Nm  "))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "LUT".into());
    let looks_xml = lut_bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .is_some_and(|i| lut_bytes[i..].starts_with(b"<"));
    let format = desc.get_enum("LUTFormat");
    let parsed = match format.as_deref() {
        Some("LUTFormat3DL") => parse_3dl_lut(lut_bytes, &name),
        Some("LUTFormatLOOK") => parse_look_lut(lut_bytes, &name).map(|l| (l, false)),
        _ if looks_xml => parse_look_lut(lut_bytes, &name).map(|l| (l, false)),
        _ => Lut3d::parse_cube_named(lut_bytes, &name).ok().map(|l| (l, false)),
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
    if fx
        .set("resource", EffectValue::Lut3d(Some(Arc::new(lut))))
        .is_err()
    {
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

fn parse_invert(canvas_size: [u32; 2]) -> AdjustmentParseResult {
    let Some(fx) = new_effect("invert") else {
        return AdjustmentParseResult::Unsupported(ReportKind::UnsupportedAdjustment {
            key: "nvrt".into(),
        });
    };
    finish_effect(fx, canvas_size, Vec::new(), b"nvrt")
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
    for (page_idx, page) in pages.iter().enumerate() {
        let base = 4 + (page_idx + 1) * 8;
        for (ink_idx, ink) in inks.iter().enumerate() {
            let off = base + ink_idx * 2;
            let raw = f32::from(i16::from_be_bytes([d[off], d[off + 1]]));
            let val = clamp_track(raw, -100.0, 100.0, &mut clamped);
            let _ = fx.set(&format!("{page}_{ink}"), EffectValue::Number(val));
        }
    }
    let mut notes = Vec::new();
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

fn bake_gradient_stops(
    color_stops: &[RawColorStop],
    alpha_stops: &[RawAlphaStop],
    reverse: bool,
    mix_space: ColorMixSpace,
    space: RgbSpace,
) -> Option<GradientDefinition> {
    if color_stops.is_empty() {
        return None;
    }
    let has_midpoints = color_stops.iter().any(|s| (s.mid - 0.5).abs() > 0.01)
        || alpha_stops.iter().any(|s| (s.mid - 0.5).abs() > 0.01);

    let sample_at = |t: f64| -> [f32; 4] {
        let eval_t = if reverse { 1.0 - t } else { t };
        let rgb = sample_color_stops(color_stops, eval_t);
        let alpha = sample_alpha_stops(alpha_stops, eval_t);
        [
            rgb[0].clamp(0.0, 1.0) as f32,
            rgb[1].clamp(0.0, 1.0) as f32,
            rgb[2].clamp(0.0, 1.0) as f32,
            alpha.clamp(0.0, 1.0) as f32,
        ]
    };

    let mut positions: Vec<f64> = Vec::new();
    if has_midpoints || color_stops.len() + alpha_stops.len() > 30 {
        for i in 0..32 {
            positions.push(f64::from(i) / 31.0);
        }
    } else {
        positions.push(0.0);
        positions.push(1.0);
        for s in color_stops {
            positions.push(if reverse { 1.0 - s.pos } else { s.pos });
        }
        for s in alpha_stops {
            positions.push(if reverse { 1.0 - s.pos } else { s.pos });
        }
        positions.sort_by(f64::total_cmp);
        let mut dedup: Vec<f64> = Vec::new();
        for p in positions {
            let clamped = p.clamp(0.0, 1.0);
            if dedup.last().is_none_or(|&prev| (clamped - prev).abs() > 1e-4) {
                dedup.push(clamped);
            }
        }
        if dedup.len() > 32 {
            dedup = (0..32).map(|i| f64::from(i) / 31.0).collect();
        }
        positions = dedup;
    }

    if positions.len() < 2 {
        positions = vec![0.0, 1.0];
    }
    positions[0] = 0.0;
    let last = positions.len() - 1;
    positions[last] = 1.0;

    let mut stops = Vec::with_capacity(positions.len());
    let mut prev_pos = -1.0f32;
    for (idx, pos) in positions.into_iter().enumerate() {
        let p = if idx == 0 {
            0.0
        } else if idx == last {
            1.0
        } else {
            (pos as f32).max(prev_pos.next_up()).min(1.0f32.next_down())
        };
        if p <= prev_pos {
            continue;
        }
        prev_pos = p;
        let rgba = sample_at(f64::from(p));
        let color = RgbColor::new(space, rgba).ok()?;
        stops.push(GradientStop { position: p, color });
    }
    if stops.len() < 2 {
        return None;
    }
    if stops.last()?.position != 1.0 {
        stops.last_mut()?.position = 1.0;
    }
    let mut def = GradientDefinition::new(stops);
    def.interpolation = mix_space;
    def.validate().ok()?;
    Some(def)
}

fn midpoint_warp(t: f64, midpoint: f64) -> f64 {
    let m = midpoint.clamp(0.05, 0.95);
    if (m - 0.5).abs() < 1e-4 {
        return t;
    }
    let exp = 0.5f64.ln() / m.ln();
    t.clamp(0.0, 1.0).powf(exp)
}

fn sample_color_stops(stops: &[RawColorStop], t: f64) -> [f64; 3] {
    if t <= stops[0].pos {
        return stops[0].rgb;
    }
    for w in stops.windows(2) {
        if t <= w[1].pos {
            let span = (w[1].pos - w[0].pos).max(1e-6);
            let frac = midpoint_warp((t - w[0].pos) / span, w[0].mid);
            return [
                w[0].rgb[0] + (w[1].rgb[0] - w[0].rgb[0]) * frac,
                w[0].rgb[1] + (w[1].rgb[1] - w[0].rgb[1]) * frac,
                w[0].rgb[2] + (w[1].rgb[2] - w[0].rgb[2]) * frac,
            ];
        }
    }
    stops[stops.len() - 1].rgb
}

fn sample_alpha_stops(stops: &[RawAlphaStop], t: f64) -> f64 {
    if stops.is_empty() {
        return 1.0;
    }
    if t <= stops[0].pos {
        return stops[0].alpha;
    }
    for w in stops.windows(2) {
        if t <= w[1].pos {
            let span = (w[1].pos - w[0].pos).max(1e-6);
            let frac = midpoint_warp((t - w[0].pos) / span, w[0].mid);
            return w[0].alpha + (w[1].alpha - w[0].alpha) * frac;
        }
    }
    stops[stops.len() - 1].alpha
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
    let mix_space = match method.as_deref() {
        Some("Lnr ") => ColorMixSpace::LinearRgb,
        Some("Perc") => ColorMixSpace::Oklab,
        _ => ColorMixSpace::Classic,
    };
    let smoothness = grad.get_number("Intr").unwrap_or(4096.0);
    let has_smooth_or_mid = (smoothness - 4096.0).abs() > 1.0;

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

    let has_mid = has_smooth_or_mid
        || color_stops.iter().any(|s| (s.mid - 0.5).abs() > 0.01)
        || alpha_stops.iter().any(|s| (s.mid - 0.5).abs() > 0.01);

    let def = bake_gradient_stops(
        &color_stops,
        &alpha_stops,
        reverse,
        mix_space,
        color_plan.document_color.space,
    )?;
    Some((def, has_mid))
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
        1 => parse_binary_grdm(d, 4, reverse, ColorMixSpace::Classic, color_plan),
        3 if d.len() >= 8 => {
            let mix_space = match &d[4..8] {
                b"Lnr " => ColorMixSpace::LinearRgb,
                b"Perc" => ColorMixSpace::Oklab,
                _ => ColorMixSpace::Classic,
            };
            parse_binary_grdm(d, 8, reverse, mix_space, color_plan)
        }
        _ => None,
    };

    let Some(gradient) = gradient else {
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
    finish_effect(fx, canvas_size, Vec::new(), b"grdm")
}

fn parse_binary_grdm(
    d: &[u8],
    start: usize,
    reverse: bool,
    mix_space: ColorMixSpace,
    color_plan: &PsdColorPlan,
) -> Option<GradientDefinition> {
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
    color_stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    alpha_stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    bake_gradient_stops(
        &color_stops,
        &alpha_stops,
        reverse,
        mix_space,
        color_plan.document_color.space,
    )
}

fn parse_gradient_fill(
    rec: &LayerRecord,
    canvas_size: [u32; 2],
    color_plan: &PsdColorPlan,
) -> AdjustmentParseResult {
    let Some(block) = rec.block(b"GdFl") else {
        return AdjustmentParseResult::FallbackPixels(ReportKind::GradientFillAsPixels);
    };
    let Some(desc) = parse_versioned_descriptor(&block.data) else {
        return AdjustmentParseResult::FallbackPixels(ReportKind::GradientFillAsPixels);
    };
    let style_str = desc.get_enum("Type").unwrap_or_else(|| "Lnr ".into());
    let capy_style = match style_str.as_str() {
        "Lnr " => "linear",
        "Rdl " => "radial",
        "Rflc" => "reflected",
        _ => return AdjustmentParseResult::FallbackPixels(ReportKind::GradientFillAsPixels),
    };
    let reverse = desc.get_bool("Rvrs").unwrap_or(false);
    let scale = desc.get_number("Scl ").unwrap_or(100.0) as f32;
    if !(10.0..=400.0).contains(&scale) {
        return AdjustmentParseResult::FallbackPixels(ReportKind::GradientFillAsPixels);
    }
    let angle = (desc.get_number("Angl").unwrap_or(90.0) as f32).clamp(-180.0, 180.0);
    let (cx, cy) = if let Some(offset) = desc.get_object("Ofst") {
        let hx = 50.0 + offset.get_number("Hrzn").unwrap_or(0.0) as f32;
        let vy = 50.0 + offset.get_number("Vrtc").unwrap_or(0.0) as f32;
        if !(0.0..=100.0).contains(&hx) || !(0.0..=100.0).contains(&vy) {
            return AdjustmentParseResult::FallbackPixels(ReportKind::GradientFillAsPixels);
        }
        (hx, vy)
    } else {
        (50.0, 50.0)
    };
    let Some(grad_desc) = desc.get_object("Grad") else {
        return AdjustmentParseResult::FallbackPixels(ReportKind::GradientFillAsPixels);
    };
    let Some((gradient, has_mid)) = parse_gradient_descriptor(grad_desc, reverse, color_plan)
    else {
        return AdjustmentParseResult::FallbackPixels(ReportKind::GradientFillAsPixels);
    };
    if has_mid {
        return AdjustmentParseResult::FallbackPixels(ReportKind::GradientFillAsPixels);
    }

    let Some(mut fx) = new_effect("gradient_fill") else {
        return AdjustmentParseResult::FallbackPixels(ReportKind::GradientFillAsPixels);
    };
    let _ = fx.set_choice("style", capy_style);
    let _ = fx.set("angle", EffectValue::Number(angle));
    let _ = fx.set("scale", EffectValue::Number(scale));
    let _ = fx.set("center_x", EffectValue::Number(cx));
    let _ = fx.set("center_y", EffectValue::Number(cy));
    if fx.set("gradient", EffectValue::Gradient(gradient)).is_err() {
        return AdjustmentParseResult::FallbackPixels(ReportKind::GradientFillAsPixels);
    }
    finish_effect(fx, canvas_size, Vec::new(), b"GdFl")
}
