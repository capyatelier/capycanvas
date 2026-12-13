use crate::{
    adjustments::gradient_fill_instance,
    color::PsdColorPlan,
    error::PsdImportError,
    inventory::{BlendClassification, classify_blend_mode},
    limits::{check_cancelled, try_alloc_zeroed},
    report::StyleKind,
    styles::{is_effect_enabled, object_effects_descriptor},
};
use layer_core::{
    EffectApplication, LayerBlend, PaintSource,
    color::{RgbColor, SampleDepth},
    offsets,
    raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TILE_SIZE, TileBlob, TileKey},
};
use psd_format::{
    BlendMode, Descriptor, LayerRecord, PsdFile,
    descriptor::Value,
    layer::{CHANNEL_TRANSPARENCY, CHANNEL_USER_MASK},
    resources::{ResourceData, ids as res_ids},
};
use std::sync::{Arc, atomic::AtomicBool};

const MAX_EFFECT_SIZE: f64 = 250.0;
const DEFAULT_GLOBAL_ANGLE: f64 = 120.0;
const HALF_COVERED: u8 = 128;
pub(crate) const ANY_COVERAGE: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlinePosition {
    Outside,
    Inside,
    Center,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EffectShape {
    Outline { position: OutlinePosition, size: f64, inside_alpha: u8 },
    DropShadow { offset: [f64; 2], size: f64, spread: f64, knocked_out: bool },
    Overlay,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EffectPaint {
    Color(RgbColor),
    Gradient(Box<EffectApplication>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayerEffect {
    pub shape: EffectShape,
    pub paint: EffectPaint,
    pub opacity: f32,
    pub blend: LayerBlend,
    pub mask_hides: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhotoshopEffects {
    pub drawable: Vec<(StyleKind, LayerEffect)>,
    pub undrawable: Vec<StyleKind>,
}

pub fn photoshop_effects(
    rec: &LayerRecord,
    file: &PsdFile,
    plan: &PsdColorPlan,
    linear_dodge: LayerBlend,
) -> PhotoshopEffects {
    let mut out = PhotoshopEffects::default();
    let Some(desc) = object_effects_descriptor(rec) else {
        return out;
    };
    if desc.get_bool("masterFXSwitch") == Some(false) {
        return out;
    }
    let global_angle = global_angle(file);
    let mask_hides = rec.blocks.iter().any(|block| &block.key == b"lmgm" && block.data.first().is_some_and(|&v| v != 0));
    let kinds: [(&str, &str, StyleKind); 4] = [
        ("DrSh", "dropShadowMulti", StyleKind::DropShadow),
        ("SoFi", "solidFillMulti", StyleKind::ColorOverlay),
        ("GrFl", "gradientFillMulti", StyleKind::GradientOverlay),
        ("FrFX", "frameFXMulti", StyleKind::Stroke),
    ];
    for (single, multi, kind) in kinds {
        let instances: Vec<&Descriptor> = match desc.get(multi) {
            Some(Value::List(list)) => list
                .iter()
                .filter_map(|item| match item {
                    Value::Descriptor(d) | Value::GlobalObject(d) => Some(d),
                    _ => None,
                })
                .collect(),
            _ => desc.get_object(single).into_iter().collect(),
        };
        for fx in instances.into_iter().filter(|fx| is_effect_enabled(fx)).rev() {
            let paint = match kind {
                StyleKind::GradientOverlay => gradient_paint(fx, rec, file, plan),
                _ => effect_color(fx, plan).map(EffectPaint::Color),
            };
            let shape = match kind {
                StyleKind::DropShadow => drop_shadow_shape(fx, global_angle),
                StyleKind::ColorOverlay | StyleKind::GradientOverlay => Some(EffectShape::Overlay),
                StyleKind::Stroke => stroke_shape(fx),
                _ => None,
            };
            let blending = effect_blending(fx, linear_dodge);
            let parsed = paint.zip(shape).zip(blending).map(|((paint, shape), (opacity, blend))| LayerEffect {
                shape,
                paint,
                opacity,
                blend,
                mask_hides,
            });
            match parsed {
                Some(effect) => out.drawable.push((kind, effect)),
                None if !out.undrawable.contains(&kind) => out.undrawable.push(kind),
                None => {}
            }
        }
    }
    out
}

fn global_angle(file: &PsdFile) -> f64 {
    match file.resource(res_ids::GLOBAL_ANGLE).and_then(|r| r.parsed()) {
        Some(Ok(ResourceData::GlobalAngle(angle))) => f64::from(angle),
        _ => DEFAULT_GLOBAL_ANGLE,
    }
}

fn effect_color(fx: &Descriptor, plan: &PsdColorPlan) -> Option<RgbColor> {
    let mut color = plan.descriptor_color(fx.get_object("Clr ")?)?;
    color.rgba[3] = 1.0;
    Some(color)
}

fn gradient_paint(fx: &Descriptor, rec: &LayerRecord, file: &PsdFile, plan: &PsdColorPlan) -> Option<EffectPaint> {
    let canvas = [file.header.width, file.header.height];
    let frame = if fx.get_bool("Algn").unwrap_or(true) {
        let (width, height) = rec.rect.size().ok()?;
        [f64::from(rec.rect.left), f64::from(rec.rect.top), width as f64, height as f64]
    } else {
        [0.0, 0.0, f64::from(canvas[0]), f64::from(canvas[1])]
    };
    let instance = gradient_fill_instance(fx, frame, canvas, plan)?;
    let application = EffectApplication::new(instance.program, instance.values, canvas);
    application.validate().is_ok().then(|| EffectPaint::Gradient(Box::new(application)))
}

fn effect_blending(fx: &Descriptor, linear_dodge: LayerBlend) -> Option<(f32, LayerBlend)> {
    let opacity = (fx.get_number("Opct").unwrap_or(100.0) / 100.0).clamp(0.0, 1.0) as f32;
    let blend = descriptor_blend(fx.get_enum("Md  ").as_deref().unwrap_or("Nrml"), linear_dodge)?;
    Some((opacity, blend))
}

fn effect_size(fx: &Descriptor, key: &str) -> Option<f64> {
    let size = fx.get_number(key).unwrap_or(0.0);
    (size.is_finite() && size >= 0.0).then_some(size.min(MAX_EFFECT_SIZE))
}

fn stroke_shape(fx: &Descriptor) -> Option<EffectShape> {
    if fx.get_enum("PntT").is_some_and(|fill| fill != "SClr") {
        return None;
    }
    let position = match fx.get_enum("Styl").as_deref() {
        Some("InsF") => OutlinePosition::Inside,
        Some("CtrF") => OutlinePosition::Center,
        _ => OutlinePosition::Outside,
    };
    Some(EffectShape::Outline { position, size: effect_size(fx, "Sz  ")?, inside_alpha: HALF_COVERED })
}

fn drop_shadow_shape(fx: &Descriptor, global_angle: f64) -> Option<EffectShape> {
    let angle = if fx.get_bool("uglg").unwrap_or(true) {
        global_angle
    } else {
        fx.get_number("lagl").unwrap_or(global_angle)
    };
    let distance = fx.get_number("Dstn").unwrap_or(0.0);
    if !angle.is_finite() || !distance.is_finite() {
        return None;
    }
    let radians = angle.to_radians();
    Some(EffectShape::DropShadow {
        offset: [-distance * radians.cos(), distance * radians.sin()],
        size: effect_size(fx, "blur")?,
        spread: fx.get_number("Ckmt").unwrap_or(0.0).clamp(0.0, 100.0),
        knocked_out: fx.get_bool("layerConceals").unwrap_or(true),
    })
}

fn descriptor_blend(name: &str, linear_dodge: LayerBlend) -> Option<LayerBlend> {
    let mode = match name {
        "Nrml" | "normal" => BlendMode::Normal,
        "Drkn" | "darken" => BlendMode::Darken,
        "Mltp" | "multiply" => BlendMode::Multiply,
        "CBrn" | "colorBurn" => BlendMode::ColorBurn,
        "linearBurn" => BlendMode::LinearBurn,
        "Lghn" | "lighten" => BlendMode::Lighten,
        "Scrn" | "screen" => BlendMode::Screen,
        "CDdg" | "colorDodge" => BlendMode::ColorDodge,
        "linearDodge" => BlendMode::LinearDodge,
        "Ovrl" | "overlay" => BlendMode::Overlay,
        "SftL" | "softLight" => BlendMode::SoftLight,
        "HrdL" | "hardLight" => BlendMode::HardLight,
        "vividLight" => BlendMode::VividLight,
        "linearLight" => BlendMode::LinearLight,
        "pinLight" => BlendMode::PinLight,
        "hardMix" => BlendMode::HardMix,
        "Dfrn" | "difference" => BlendMode::Difference,
        "Xclu" | "exclusion" => BlendMode::Exclusion,
        "blendSubtraction" => BlendMode::Subtract,
        "blendDivide" => BlendMode::Divide,
        "H   " | "hue" => BlendMode::Hue,
        "Strt" | "saturation" => BlendMode::Saturation,
        "Clr " | "color" => BlendMode::Color,
        "Lmns" | "luminosity" => BlendMode::Luminosity,
        _ => return None,
    };
    match classify_blend_mode(mode, linear_dodge) {
        BlendClassification::Exact(blend) => Some(blend),
        _ => None,
    }
}

pub struct SourceAlpha {
    width: usize,
    height: usize,
    origin: [i64; 2],
    alpha: Vec<u8>,
    mask: Option<UserMask>,
}

struct UserMask {
    origin: [i64; 2],
    width: usize,
    height: usize,
    values: Vec<u8>,
    outside: u8,
}

impl UserMask {
    fn at(&self, x: i64, y: i64) -> u8 {
        let (lx, ly) = (x - self.origin[0], y - self.origin[1]);
        if lx >= 0 && ly >= 0 && (lx as usize) < self.width && (ly as usize) < self.height {
            self.values[ly as usize * self.width + lx as usize]
        } else {
            self.outside
        }
    }

    fn apply(&self, origin: [i64; 2], width: usize, data: &mut [u8]) {
        for (i, a) in data.iter_mut().enumerate() {
            *a = mul8(*a, self.at(origin[0] + (i % width) as i64, origin[1] + (i / width) as i64));
        }
    }
}

pub fn source_alpha(
    rec: &LayerRecord,
    file: &PsdFile,
    budget_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<Option<SourceAlpha>, PsdImportError> {
    let Ok((width, height)) = rec.rect.size() else {
        return Ok(None);
    };
    if width == 0 || height == 0 {
        return Ok(None);
    }
    check_cancelled(cancelled)?;
    let depth = file.header.depth;
    let alpha = match rec.channel(CHANNEL_TRANSPARENCY) {
        Some(_) => {
            let plane = rec
                .decode_channel(CHANNEL_TRANSPARENCY, depth, file.header.version)
                .map_err(PsdImportError::Parse)?;
            samples_to_u8(&plane, depth, width * height, budget_bytes)?
        }
        None => {
            let mut opaque = try_alloc_zeroed::<u8>(width * height, budget_bytes)?;
            opaque.fill(255);
            opaque
        }
    };
    let mut source = SourceAlpha {
        width,
        height,
        origin: [i64::from(rec.rect.left), i64::from(rec.rect.top)],
        alpha,
        mask: user_mask(rec, file, budget_bytes)?,
    };
    if let Some(mask) = &source.mask {
        mask.apply(source.origin, source.width, &mut source.alpha);
    }
    Ok(Some(source))
}

fn samples_to_u8(plane: &[u8], depth: u16, count: usize, budget_bytes: u64) -> Result<Vec<u8>, PsdImportError> {
    let mut out = try_alloc_zeroed::<u8>(count, budget_bytes)?;
    for (i, value) in out.iter_mut().enumerate() {
        *value = match depth {
            16 => plane.get(i * 2).copied().unwrap_or(0),
            32 => plane
                .get(i * 4..i * 4 + 4)
                .map_or(0, |b| (f32::from_be_bytes([b[0], b[1], b[2], b[3]]).clamp(0.0, 1.0) * 255.0).round() as u8),
            _ => plane.get(i).copied().unwrap_or(0),
        };
    }
    Ok(out)
}

fn user_mask(rec: &LayerRecord, file: &PsdFile, budget_bytes: u64) -> Result<Option<UserMask>, PsdImportError> {
    let Some(mask) = rec.layer_mask() else {
        return Ok(None);
    };
    if mask.flags & 2 != 0 || mask.real.is_some() || rec.channel(CHANNEL_USER_MASK).is_none() {
        return Ok(None);
    }
    let Ok((width, height)) = mask.rect.size() else {
        return Ok(None);
    };
    let plane = rec
        .decode_channel(CHANNEL_USER_MASK, file.header.depth, file.header.version)
        .map_err(PsdImportError::Parse)?;
    let mut values = samples_to_u8(&plane, file.header.depth, width * height, budget_bytes)?;
    let mut outside = mask.default_color;
    if mask.flags & 4 != 0 {
        values.iter_mut().for_each(|v| *v = 255 - *v);
        outside = 255 - outside;
    }
    Ok(Some(UserMask {
        origin: [i64::from(mask.rect.left), i64::from(mask.rect.top)],
        width,
        height,
        values,
        outside,
    }))
}

fn mul8(a: u8, b: u8) -> u8 {
    ((u32::from(a) * u32::from(b) + 127) / 255) as u8
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectPlacement {
    Below,
    Above,
}

pub struct DrawnEffect {
    pub paint: PaintSource,
    pub offset: [i64; 2],
    pub placement: EffectPlacement,
}

struct Plane {
    width: usize,
    height: usize,
    origin: [i64; 2],
    data: Vec<u8>,
}

pub fn draw_effect(
    effect: &LayerEffect,
    source: &SourceAlpha,
    source_clipped: bool,
    plan: &PsdColorPlan,
    max_dim: u32,
    budget_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<Vec<DrawnEffect>, PsdImportError> {
    let reach = match effect.shape {
        EffectShape::Overlay => 0,
        EffectShape::Outline { size, .. } | EffectShape::DropShadow { size, .. } => pad_for(size),
    };
    let fits = |extent: usize| extent + 2 * reach <= max_dim as usize;
    let EffectPaint::Color(color) = &effect.paint else {
        return Ok(Vec::new());
    };
    if plan.document_color.depth == SampleDepth::F16 || !fits(source.width) || !fits(source.height) {
        return Ok(Vec::new());
    }
    let mut planes = Vec::new();
    match effect.shape {
        EffectShape::Overlay => {
            planes.push((interior(source, None, source_clipped, budget_bytes, cancelled)?, EffectPlacement::Above));
        }
        EffectShape::Outline { position, size, inside_alpha } => {
            let (outer, inner) = match position {
                OutlinePosition::Outside => (size, 0.0),
                OutlinePosition::Inside => (0.0, size),
                OutlinePosition::Center => (size / 2.0, size / 2.0),
            };
            if outer > 0.0 {
                planes.push((
                    outside_ring(source, outer, inside_alpha, budget_bytes, cancelled)?,
                    EffectPlacement::Below,
                ));
            }
            if inner > 0.0 {
                planes.push((
                    interior(source, Some((inner, inside_alpha)), source_clipped, budget_bytes, cancelled)?,
                    EffectPlacement::Above,
                ));
            }
        }
        EffectShape::DropShadow { offset, size, spread, knocked_out } => {
            let mut plane = shadow(source, size, spread, budget_bytes, cancelled)?;
            plane.origin[0] = plane.origin[0].saturating_add(offset[0].round() as i64);
            plane.origin[1] = plane.origin[1].saturating_add(offset[1].round() as i64);
            if knocked_out {
                knock_out(&mut plane, source);
            }
            planes.push((plane, EffectPlacement::Below));
        }
    }
    if planes.iter().any(|(plane, _)| !offsets::admitted(plane.origin)) {
        return Ok(Vec::new());
    }
    if effect.mask_hides
        && let Some(mask) = &source.mask
    {
        for (plane, _) in &mut planes {
            check_cancelled(cancelled)?;
            mask.apply(plane.origin, plane.width, &mut plane.data);
        }
    }
    planes
        .into_iter()
        .map(|(plane, placement)| {
            Ok(DrawnEffect {
                paint: encode_coverage(&plane, color, plan, cancelled)?,
                offset: plane.origin,
                placement,
            })
        })
        .collect()
}

fn padded(source: &SourceAlpha, pad: usize, budget_bytes: u64) -> Result<Plane, PsdImportError> {
    let (width, height) = (source.width + 2 * pad, source.height + 2 * pad);
    let mut data = try_alloc_zeroed::<u8>(width * height, budget_bytes)?;
    for y in 0..source.height {
        let dst = (y + pad) * width + pad;
        data[dst..dst + source.width].copy_from_slice(&source.alpha[y * source.width..(y + 1) * source.width]);
    }
    Ok(Plane { width, height, origin: [source.origin[0] - pad as i64, source.origin[1] - pad as i64], data })
}

fn pad_for(size: f64) -> usize {
    size.ceil() as usize + 2
}

fn outside_ring(
    source: &SourceAlpha,
    size: f64,
    inside_alpha: u8,
    budget_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<Plane, PsdImportError> {
    let mut plane = padded(source, pad_for(size), budget_bytes)?;
    let reach = distance_coverage(&plane, size, true, inside_alpha, budget_bytes, cancelled)?;
    for (a, r) in plane.data.iter_mut().zip(reach) {
        *a = mul8(r, 255 - *a);
    }
    Ok(plane)
}

fn interior(
    source: &SourceAlpha,
    band: Option<(f64, u8)>,
    include_alpha: bool,
    budget_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<Plane, PsdImportError> {
    let mut plane = padded(source, usize::from(band.is_some()), budget_bytes)?;
    if let Some((size, inside_alpha)) = band {
        let band = distance_coverage(&plane, size, false, inside_alpha, budget_bytes, cancelled)?;
        for (a, b) in plane.data.iter_mut().zip(band) {
            *a = if include_alpha { mul8(*a, b) } else { b };
        }
    } else if !include_alpha {
        plane.data.fill(255);
    }
    Ok(plane)
}

fn shadow(source: &SourceAlpha, size: f64, spread: f64, budget_bytes: u64, cancelled: &AtomicBool) -> Result<Plane, PsdImportError> {
    let mut plane = padded(source, pad_for(size), budget_bytes)?;
    let choke = size * spread / 100.0;
    if choke > 0.0 {
        let reach = distance_coverage(&plane, choke, true, HALF_COVERED, budget_bytes, cancelled)?;
        for (a, r) in plane.data.iter_mut().zip(reach) {
            *a = (*a).max(r);
        }
    }
    let radius = ((size - choke) / 3.0).round() as usize;
    if radius > 0 {
        let line = plane.width.max(plane.height);
        let mut input = try_alloc_zeroed::<u8>(line, budget_bytes)?;
        let mut output = try_alloc_zeroed::<u8>(line, budget_bytes)?;
        for _ in 0..3 {
            check_cancelled(cancelled)?;
            box_blur(&mut plane, radius, &mut input, &mut output);
        }
    }
    Ok(plane)
}

fn knock_out(plane: &mut Plane, source: &SourceAlpha) {
    for (i, a) in plane.data.iter_mut().enumerate() {
        let x = plane.origin[0] + (i % plane.width) as i64 - source.origin[0];
        let y = plane.origin[1] + (i / plane.width) as i64 - source.origin[1];
        if x >= 0 && y >= 0 && (x as usize) < source.width && (y as usize) < source.height {
            *a = mul8(*a, 255 - source.alpha[y as usize * source.width + x as usize]);
        }
    }
}

fn box_blur(plane: &mut Plane, radius: usize, input: &mut [u8], output: &mut [u8]) {
    let (w, h) = (plane.width, plane.height);
    for y in 0..h {
        blur_line(&plane.data[y * w..(y + 1) * w], &mut output[..w], radius);
        plane.data[y * w..(y + 1) * w].copy_from_slice(&output[..w]);
    }
    for x in 0..w {
        for y in 0..h {
            input[y] = plane.data[y * w + x];
        }
        blur_line(&input[..h], &mut output[..h], radius);
        for y in 0..h {
            plane.data[y * w + x] = output[y];
        }
    }
}

fn blur_line(input: &[u8], output: &mut [u8], radius: usize) {
    let len = input.len();
    let window = (2 * radius + 1) as u32;
    let mut sum: u32 = input[..radius.min(len)].iter().map(|&v| u32::from(v)).sum();
    for i in 0..len {
        if i + radius < len {
            sum += u32::from(input[i + radius]);
        }
        output[i] = ((sum + window / 2) / window) as u8;
        if i >= radius {
            sum -= u32::from(input[i - radius]);
        }
    }
}

fn distance_coverage(
    plane: &Plane,
    size: f64,
    from_inside: bool,
    inside_alpha: u8,
    budget_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, PsdImportError> {
    let (w, h) = (plane.width, plane.height);
    let cap = (size + 2.0).powi(2).min(f64::from(u16::MAX)) as u32;
    let target = |a: u8| (a >= inside_alpha) == from_inside;
    let mut column = try_alloc_zeroed::<u16>(w * h, budget_bytes)?;
    for x in 0..w {
        let mut run = cap;
        for y in 0..h {
            run = if target(plane.data[y * w + x]) { 0 } else { (run + 1).min(cap) };
            column[y * w + x] = run as u16;
        }
        run = cap;
        for y in (0..h).rev() {
            run = if target(plane.data[y * w + x]) { 0 } else { (run + 1).min(cap) };
            let best = u32::from(column[y * w + x]).min(run);
            column[y * w + x] = best.saturating_mul(best).min(cap) as u16;
        }
    }
    let mut out = try_alloc_zeroed::<u8>(w * h, budget_bytes)?;
    let mut f = vec![0f32; w];
    let mut d = vec![0f32; w];
    let mut v = vec![0usize; w];
    let mut z = vec![0f32; w + 1];
    for y in 0..h {
        if y & 63 == 0 {
            check_cancelled(cancelled)?;
        }
        for x in 0..w {
            f[x] = f32::from(column[y * w + x]);
        }
        lower_envelope(&f, &mut d, &mut v, &mut z);
        for x in 0..w {
            let coverage = (size + 1.0 - f64::from(d[x].sqrt())).clamp(0.0, 1.0);
            out[y * w + x] = (coverage * 255.0).round() as u8;
        }
    }
    Ok(out)
}

fn lower_envelope(f: &[f32], d: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    let n = f.len();
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    let meet = |q: usize, p: usize| {
        ((f[q] + (q * q) as f32) - (f[p] + (p * p) as f32)) / (2.0 * (q as f32 - p as f32))
    };
    for q in 1..n {
        let mut s = meet(q, v[k]);
        while s <= z[k] {
            k -= 1;
            s = meet(q, v[k]);
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f32::INFINITY;
    }
    k = 0;
    for (q, slot) in d.iter_mut().enumerate().take(n) {
        while z[k + 1] < q as f32 {
            k += 1;
        }
        let p = v[k];
        let dx = q as f32 - p as f32;
        *slot = dx * dx + f[p];
    }
}

fn encode_coverage(
    plane: &Plane,
    color: &RgbColor,
    plan: &PsdColorPlan,
    cancelled: &AtomicBool,
) -> Result<PaintSource, PsdImportError> {
    let descriptor = plan.layer_color_mode.descriptor(plan.document_color);
    let bpp = descriptor
        .bytes_per_pixel()
        .ok_or_else(|| PsdImportError::DocumentValidation("Invalid pixel descriptor".into()))?;
    let channels = usize::from(descriptor.channels);
    let depth = plan.document_color.depth;
    let encoded: Vec<f64> = (0..channels - 1).map(|c| f64::from(color.rgba[c.min(2)])).collect();
    let sample = |value: f64, linear: bool, out: &mut Vec<u8>| match depth {
        SampleDepth::U8 => out.push((value.clamp(0.0, 1.0) * 255.0).round() as u8),
        SampleDepth::U16 => out.extend_from_slice(&((value.clamp(0.0, 1.0) * 65535.0).round() as u16).to_le_bytes()),
        SampleDepth::F16 | SampleDepth::F32 => {
            let v = if linear { color.space.decode(value) } else { value };
            out.extend_from_slice(&(v as f32).to_le_bytes());
        }
    };
    let pixels: Vec<Vec<u8>> = (0..=255u16)
        .map(|a| {
            let mut px = Vec::with_capacity(bpp);
            if a > 0 {
                for &c in &encoded {
                    sample(c, true, &mut px);
                }
                sample(f64::from(a) / 255.0, false, &mut px);
            } else {
                px.resize(bpp, 0);
            }
            px
        })
        .collect();
    if pixels.iter().any(|px| px.len() != bpp) {
        return Err(PsdImportError::DocumentValidation("Invalid pixel descriptor".into()));
    }
    let tile = TILE_SIZE as usize;
    let mut raster = RasterData::default();
    let mut tile_buf = vec![0u8; tile * tile * bpp];
    for ty in 0..plane.height.div_ceil(tile) {
        check_cancelled(cancelled)?;
        for tx in 0..plane.width.div_ceil(tile) {
            tile_buf.fill(0);
            let mut any = false;
            for ly in 0..tile.min(plane.height - ty * tile) {
                let row = (ty * tile + ly) * plane.width;
                for lx in 0..tile.min(plane.width - tx * tile) {
                    let a = plane.data[row + tx * tile + lx];
                    if a > 0 {
                        any = true;
                        let o = (ly * tile + lx) * bpp;
                        tile_buf[o..o + bpp].copy_from_slice(&pixels[usize::from(a)]);
                    }
                }
            }
            if !any {
                continue;
            }
            let blob = TileBlob::encode(descriptor, &tile_buf).map_err(PsdImportError::DocumentValidation)?;
            raster.tiles.insert(
                TileKey { plane: RasterPlane::Color, coordinate: [tx as u32, ty as u32] },
                RasterTile::backed(blob),
            );
        }
    }
    Ok(PaintSource {
        color_mode: plan.layer_color_mode,
        domain: [plane.width as u32, plane.height as u32],
        raster: RasterRevision::backed(raster),
        base: None,
        operations: Arc::default(),
    })
}
