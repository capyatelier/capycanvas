use crate::limits::SvgImportLimits;
use crate::style::{
    ComputedStyle, LengthAxis, Stylesheet, UnitContext, XLINK_NS, extract_url_token,
    parse_css_color, parse_opacity_value, parse_transform_attr,
};
use layer_core::LayerBlend;
use layer_core::authored::text::{
    Gradient, GradientBox, GradientKind, GradientMix, GradientSpread, check_invertible,
};
use layer_core::authored::vector::{Cap, FillRule, Join, Paint};
use layer_core::authored::{Affine64, ImportSubstitutedBlend};
use layer_core::color::{RgbColor, RgbSpace};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub struct PaintContext {
    pub context_fill: Option<Paint>,
    pub context_stroke: Option<Paint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RasterPaintReason {
    Pattern,
    MeshGradient,
}

#[derive(Clone, Debug)]
pub enum ResolvedPaint {
    None,
    Paint(Paint),
    NeedsRaster(RasterPaintReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintSlot {
    Fill,
    Stroke,
    Markers,
}

#[derive(Clone, Copy, Debug)]
pub struct StrokeParams {
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    pub miter_limit: f64,
    pub non_scaling: bool,
}

pub fn rgba_u8_to_rgb_color(rgba: [u8; 4], extra_opacity: f64) -> Option<RgbColor> {
    let a = (f64::from(rgba[3]) / 255.0 * extra_opacity).clamp(0.0, 1.0) as f32;
    RgbColor::new(
        RgbSpace::Srgb,
        [
            f32::from(rgba[0]) / 255.0,
            f32::from(rgba[1]) / 255.0,
            f32::from(rgba[2]) / 255.0,
            a,
        ],
    )
    .ok()
}

pub fn parse_fill_rule(style: &ComputedStyle) -> FillRule {
    if style
        .get("fill-rule")
        .is_some_and(|v| v.eq_ignore_ascii_case("evenodd"))
    {
        FillRule::EvenOdd
    } else {
        FillRule::NonZero
    }
}

pub fn parse_clip_rule(style: &ComputedStyle) -> FillRule {
    if style
        .get("clip-rule")
        .is_some_and(|v| v.eq_ignore_ascii_case("evenodd"))
    {
        FillRule::EvenOdd
    } else {
        FillRule::NonZero
    }
}

pub fn parse_paint_order(style: &ComputedStyle) -> [PaintSlot; 3] {
    let default = [PaintSlot::Fill, PaintSlot::Stroke, PaintSlot::Markers];
    let Some(raw) = style.get("paint-order") else {
        return default;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("normal") {
        return default;
    }
    let mut out = Vec::with_capacity(3);
    for tok in trimmed.split_whitespace() {
        let slot = match tok.to_ascii_lowercase().as_str() {
            "fill" => Some(PaintSlot::Fill),
            "stroke" => Some(PaintSlot::Stroke),
            "markers" => Some(PaintSlot::Markers),
            _ => None,
        };
        if let Some(s) = slot
            && !out.contains(&s)
        {
            out.push(s);
        }
    }
    for s in default {
        if !out.contains(&s) {
            out.push(s);
        }
    }
    [out[0], out[1], out[2]]
}

pub fn parse_stroke_params(style: &ComputedStyle, units: UnitContext) -> StrokeParams {
    let width = style
        .get("stroke-width")
        .and_then(|v| units.resolve_length(v, LengthAxis::Other))
        .unwrap_or(1.0)
        .max(0.0);
    let cap = match style
        .get("stroke-linecap")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("round") => Cap::Round,
        Some("square") => Cap::Square,
        _ => Cap::Butt,
    };
    let join = match style
        .get("stroke-linejoin")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("round") => Join::Round,
        Some("bevel") => Join::Bevel,
        _ => Join::Miter,
    };
    let miter_limit = style
        .get("stroke-miterlimit")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 1.0)
        .unwrap_or(4.0);
    let non_scaling = style
        .get("vector-effect")
        .is_some_and(|v| v.split_whitespace().any(|w| w.eq_ignore_ascii_case("non-scaling-stroke")));
    StrokeParams {
        width,
        cap,
        join,
        miter_limit,
        non_scaling,
    }
}

pub fn parse_blend_mode(style: &ComputedStyle) -> (LayerBlend, Option<ImportSubstitutedBlend>) {
    let Some(raw) = style.get("mix-blend-mode") else {
        return (LayerBlend::Normal, None);
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "normal" => (LayerBlend::Normal, None),
        "multiply" => (LayerBlend::Multiply, None),
        "screen" => (LayerBlend::Screen, None),
        "overlay" => (LayerBlend::Overlay, None),
        "darken" => (LayerBlend::Darken, None),
        "lighten" => (LayerBlend::Lighten, None),
        "color-dodge" => (LayerBlend::ColorDodge, None),
        "color-burn" => (LayerBlend::ColorBurn, None),
        "hard-light" => (LayerBlend::HardLight, None),
        "soft-light" => (LayerBlend::SoftLight, None),
        "difference" => (LayerBlend::Difference, None),
        "exclusion" => (LayerBlend::Exclusion, None),
        "hue" => (LayerBlend::Hue, None),
        "saturation" => (LayerBlend::Saturation, None),
        "color" => (LayerBlend::Color, None),
        "luminosity" => (LayerBlend::Luminosity, None),
        _ => (LayerBlend::Normal, Some(ImportSubstitutedBlend::Unknown)),
    }
}

#[expect(clippy::too_many_arguments, reason = "Text paint server resolution needs raw property, opacity, color, ID table, stylesheet, units, text-to-frame transform, context paints and limits")]
pub fn resolve_text_paint<'a, 'input>(
    raw: Option<&str>,
    default_black: bool,
    extra_opacity: f64,
    current_color: [u8; 4],
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    sheet: &Stylesheet<'input>,
    units: UnitContext,
    text_to_frame: Affine64,
    paint_ctx: &PaintContext,
    limits: &SvgImportLimits,
) -> ResolvedPaint {
    resolve_paint_inner(
        raw,
        default_black,
        extra_opacity,
        current_color,
        id_index,
        sheet,
        units,
        [0.0, 0.0, 1.0, 1.0],
        text_to_frame,
        true,
        paint_ctx,
        limits,
    )
}

#[expect(clippy::too_many_arguments, reason = "Paint server resolution needs raw property, opacity, color, ID table, stylesheet, units, local bounds, world transform, context paints and limits")]
pub fn resolve_paint<'a, 'input>(
    raw: Option<&str>,
    default_black: bool,
    extra_opacity: f64,
    current_color: [u8; 4],
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    sheet: &Stylesheet<'input>,
    units: UnitContext,
    local_bounds: [f64; 4],
    world_tx: Affine64,
    paint_ctx: &PaintContext,
    limits: &SvgImportLimits,
) -> ResolvedPaint {
    resolve_paint_inner(
        raw,
        default_black,
        extra_opacity,
        current_color,
        id_index,
        sheet,
        units,
        local_bounds,
        world_tx,
        false,
        paint_ctx,
        limits,
    )
}

#[expect(clippy::too_many_arguments, reason = "Shared shape and text paint resolution forwards style, ID table, units, bounds/transform and text mode")]
fn resolve_paint_inner<'a, 'input>(
    raw: Option<&str>,
    default_black: bool,
    extra_opacity: f64,
    current_color: [u8; 4],
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    sheet: &Stylesheet<'input>,
    units: UnitContext,
    local_bounds: [f64; 4],
    world_tx: Affine64,
    for_text: bool,
    paint_ctx: &PaintContext,
    limits: &SvgImportLimits,
) -> ResolvedPaint {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        if default_black {
            return rgba_u8_to_rgb_color([0, 0, 0, 255], extra_opacity)
                .map_or(ResolvedPaint::None, |c| ResolvedPaint::Paint(Paint::color(c)));
        }
        return ResolvedPaint::None;
    };
    if raw.eq_ignore_ascii_case("none") {
        return ResolvedPaint::None;
    }
    if raw.eq_ignore_ascii_case("context-fill") {
        return paint_ctx
            .context_fill
            .clone()
            .map_or(ResolvedPaint::None, ResolvedPaint::Paint);
    }
    if raw.eq_ignore_ascii_case("context-stroke") {
        return paint_ctx
            .context_stroke
            .clone()
            .map_or(ResolvedPaint::None, ResolvedPaint::Paint);
    }
    if let Some(url) = extract_url_token(raw) {
        let fallback_str = raw
            .find(')')
            .and_then(|close| raw.get(close + 1..))
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(target_id) = url.strip_prefix('#')
            && let Some(&target) = id_index.get(target_id)
        {
            match target.tag_name().name() {
                "linearGradient" | "radialGradient" => {
                    return resolve_gradient(
                        target,
                        extra_opacity,
                        current_color,
                        id_index,
                        sheet,
                        units,
                        local_bounds,
                        world_tx,
                        for_text,
                        limits,
                    );
                }
                "pattern" => return ResolvedPaint::NeedsRaster(RasterPaintReason::Pattern),
                "meshgradient" => {
                    return ResolvedPaint::NeedsRaster(RasterPaintReason::MeshGradient);
                }
                _ => {}
            }
        }
        if let Some(fb) = fallback_str {
            if fb.eq_ignore_ascii_case("none") {
                return ResolvedPaint::None;
            }
            if let Some(rgba) = parse_css_color(fb, current_color)
                && let Some(c) = rgba_u8_to_rgb_color(rgba, extra_opacity)
            {
                return ResolvedPaint::Paint(Paint::color(c));
            }
        }
        return ResolvedPaint::None;
    }
    if let Some(rgba) = parse_css_color(raw, current_color)
        && let Some(c) = rgba_u8_to_rgb_color(rgba, extra_opacity)
    {
        return ResolvedPaint::Paint(Paint::color(c));
    }
    ResolvedPaint::None
}

const MAX_ADDED_STOPS: usize = 256;

fn mix_opacity_apart_from_color(stops: &[(f64, RgbColor)], mix: GradientMix) -> Vec<(f64, RgbColor)> {
    let channels = |color: RgbColor| match mix {
        GradientMix::Linear => color.linear_in(RgbSpace::Srgb).unwrap_or(color.rgba),
        GradientMix::Srgb => color.rgba,
    };
    let steps: Vec<usize> = stops
        .windows(2)
        .map(|pair| {
            let [a, b] = [channels(pair[0].1), channels(pair[1].1)];
            let color_change = (0..3).map(|at| (a[at] - b[at]).abs()).fold(0.0, f32::max);
            let bend = color_change * (a[3] - b[3]).abs();
            if pair[0].0 < pair[1].0 { (255.0 * bend / 4.0).sqrt().ceil().max(1.0) as usize } else { 1 }
        })
        .collect();
    let added: usize = steps.iter().map(|steps| steps - 1).sum();
    let mut out = Vec::with_capacity(stops.len() + added.min(MAX_ADDED_STOPS));
    for (pair, steps) in stops.windows(2).zip(steps) {
        let [(start, from), (end, to)] = [pair[0], pair[1]];
        let [a, b] = [channels(from), channels(to)];
        let steps = 1 + (steps - 1) * MAX_ADDED_STOPS / added.max(MAX_ADDED_STOPS);
        out.push(pair[0]);
        out.extend((1..steps).filter_map(|step| {
            let part = step as f32 / steps as f32;
            let mixed = std::array::from_fn(|at| a[at] + (b[at] - a[at]) * part);
            let color = match mix {
                GradientMix::Linear => RgbColor::from_linear(RgbSpace::Srgb, mixed),
                GradientMix::Srgb => RgbColor::new(RgbSpace::Srgb, mixed),
            };
            Some((start + (end - start) * f64::from(part), color.ok()?))
        }));
    }
    out.extend(stops.last().copied());
    out
}

#[expect(clippy::too_many_arguments, reason = "Gradient resolution follows href template chain using ID table, stylesheet, units, bounds, transform, text mode and limits")]
fn resolve_gradient<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    extra_opacity: f64,
    current_color: [u8; 4],
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    sheet: &Stylesheet<'input>,
    units: UnitContext,
    local_bounds: [f64; 4],
    world_tx: Affine64,
    for_text: bool,
    limits: &SvgImportLimits,
) -> ResolvedPaint {
    let mut chain: Vec<roxmltree::Node<'a, 'input>> = vec![node];
    let mut cur = node;
    for _ in 0..16 {
        let Some(href) = cur
            .attribute("href")
            .or_else(|| cur.attribute((XLINK_NS, "href")))
            .and_then(|s| s.trim().strip_prefix('#'))
        else {
            break;
        };
        let Some(&next) = id_index.get(href) else {
            break;
        };
        if !matches!(next.tag_name().name(), "linearGradient" | "radialGradient") {
            break;
        }
        if chain.iter().any(|n| n.id() == next.id()) {
            break;
        }
        chain.push(next);
        cur = next;
    }

    let attr_in_chain = |name: &str| -> Option<&str> {
        chain.iter().find_map(|n| n.attribute(name))
    };

    let stops_owner = chain
        .iter()
        .copied()
        .find(|n| n.children().any(|c| c.is_element() && c.tag_name().name() == "stop"));
    let Some(stops_owner) = stops_owner else {
        return ResolvedPaint::None;
    };

    let owner_style = ComputedStyle::resolve(stops_owner, None, sheet, units, limits);
    let mut stops: Vec<(f64, RgbColor)> = Vec::new();
    let mut prev_off = 0.0f64;
    for child in stops_owner
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == "stop")
    {
        let st = ComputedStyle::resolve(child, Some(&owner_style), sheet, units, limits);
        let raw_off = child.attribute("offset").unwrap_or("0").trim();
        let off = if let Some(p) = raw_off.strip_suffix('%') {
            p.trim().parse::<f64>().unwrap_or(0.0) * 0.01
        } else {
            raw_off.parse::<f64>().unwrap_or(0.0)
        };
        let off = if off.is_finite() {
            off.clamp(0.0, 1.0).max(prev_off)
        } else {
            prev_off
        };
        prev_off = off;
        let stop_color = st
            .get("stop-color")
            .and_then(|v| parse_css_color(v, current_color))
            .unwrap_or([0, 0, 0, 255]);
        let stop_opacity = st
            .get("stop-opacity")
            .and_then(parse_opacity_value)
            .unwrap_or(1.0);
        if let Some(color) = rgba_u8_to_rgb_color(stop_color, stop_opacity * extra_opacity) {
            stops.push((off, color));
        }
    }
    if stops.is_empty() {
        return ResolvedPaint::None;
    }
    if stops.len() == 1 {
        return ResolvedPaint::Paint(Paint::color(stops[0].1));
    }

    let user_space = attr_in_chain("gradientUnits")
        .is_some_and(|v| v.eq_ignore_ascii_case("userSpaceOnUse"));
    let grad_tx = attr_in_chain("gradientTransform")
        .and_then(|v| parse_transform_attr(v, units))
        .unwrap_or_default();
    let spread = match attr_in_chain("spreadMethod")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("repeat") => GradientSpread::Repeat,
        Some("reflect") => GradientSpread::Reflect,
        _ => GradientSpread::Pad,
    };
    let grad_style = ComputedStyle::resolve(node, None, sheet, units, limits);
    let mix = if grad_style
        .get("color-interpolation")
        .is_some_and(|v| v.eq_ignore_ascii_case("linearRGB"))
    {
        GradientMix::Linear
    } else {
        GradientMix::Srgb
    };

    let coord = |name: &str, default_val: f64, axis: LengthAxis| -> f64 {
        let Some(raw) = attr_in_chain(name) else {
            return default_val;
        };
        let trimmed = raw.trim();
        if !user_space {
            if let Some(p) = trimmed.strip_suffix('%') {
                return p
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .map_or(default_val, |v| v * 0.01);
            }
            return trimmed
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .unwrap_or(default_val);
        }
        units.resolve_length(trimmed, axis).unwrap_or(default_val)
    };

    let is_radial = node.tag_name().name() == "radialGradient";
    let kind = if is_radial {
        let def_c = if user_space { 0.5 * units.viewport_w } else { 0.5 };
        let def_cy = if user_space { 0.5 * units.viewport_h } else { 0.5 };
        let def_r = if user_space {
            0.5 * units.percent_base(LengthAxis::Other)
        } else {
            0.5
        };
        let cx = coord("cx", def_c, LengthAxis::X);
        let cy = coord("cy", def_cy, LengthAxis::Y);
        let r = coord("r", def_r, LengthAxis::Other).max(0.0);
        let fx = attr_in_chain("fx")
            .map(|_| coord("fx", cx, LengthAxis::X))
            .unwrap_or(cx);
        let fy = attr_in_chain("fy")
            .map(|_| coord("fy", cy, LengthAxis::Y))
            .unwrap_or(cy);
        let fr = attr_in_chain("fr")
            .map(|_| coord("fr", 0.0, LengthAxis::Other).max(0.0))
            .unwrap_or(0.0);
        if r <= 1e-9 || ((fx - cx).abs() < 1e-9 && (fy - cy).abs() < 1e-9 && (fr - r).abs() < 1e-9) {
            return ResolvedPaint::Paint(Paint::color(stops.last().unwrap().1));
        }
        GradientKind::Radial {
            center0: [fx, fy],
            radius0: fr,
            center1: [cx, cy],
            radius1: r,
        }
    } else {
        let def_x2 = if user_space { units.viewport_w } else { 1.0 };
        let x1 = coord("x1", 0.0, LengthAxis::X);
        let y1 = coord("y1", 0.0, LengthAxis::Y);
        let x2 = coord("x2", def_x2, LengthAxis::X);
        let y2 = coord("y2", 0.0, LengthAxis::Y);
        if (x1 - x2).abs() < 1e-9 && (y1 - y2).abs() < 1e-9 {
            return ResolvedPaint::Paint(Paint::color(stops.last().unwrap().1));
        }
        GradientKind::Linear {
            start: [x1, y1],
            end: [x2, y2],
        }
    };

    let (box_mode, transform) = if user_space {
        (GradientBox::Absolute, world_tx.compose(grad_tx).canonical())
    } else if for_text {
        (GradientBox::WholeText, grad_tx.canonical())
    } else {
        let bw = local_bounds[2] - local_bounds[0];
        let bh = local_bounds[3] - local_bounds[1];
        if !(bw > 1e-6 && bh > 1e-6 && bw.is_finite() && bh.is_finite()) {
            return ResolvedPaint::Paint(Paint::color(stops.last().unwrap().1));
        }
        let axis_aligned_pos = world_tx.0[1].abs() < 1e-9
            && world_tx.0[2].abs() < 1e-9
            && world_tx.0[0] > 0.0
            && world_tx.0[3] > 0.0;
        if axis_aligned_pos && grad_tx.is_identity() {
            (GradientBox::Item, Affine64::default())
        } else {
            let obb = Affine64([bw, 0.0, 0.0, bh, local_bounds[0], local_bounds[1]]);
            (
                GradientBox::Absolute,
                world_tx.compose(obb).compose(grad_tx).canonical(),
            )
        }
    };

    if !check_invertible(transform) {
        return ResolvedPaint::Paint(Paint::color(stops.last().unwrap().1));
    }

    ResolvedPaint::Paint(Paint::Gradient {
        gradient: Arc::new(Gradient {
            kind,
            box_mode,
            spread,
            mix,
            transform,
            stops: mix_opacity_apart_from_color(&stops, mix).into(),
        }),
        unknown: None,
    })
}
