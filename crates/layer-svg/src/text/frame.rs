use crate::dom::{NodeKind, ResolvedNode, resolve_subtree_elements};
use crate::geometry::{build_shape_geometry, close_geometry_for_clip, cubic, parse_path_d};
use crate::limits::{SvgImportError, SvgImportLimits};
use crate::paint::parse_fill_rule;
use crate::style::{
    ComputedStyle, LengthAxis, Stylesheet, UnitContext, XLINK_NS, affine_translate,
    parse_transform_attr, unquote_css,
};
use kurbo::{ParamCurve, ParamCurveArclen};
use layer_core::authored::Affine64;
use layer_core::authored::text::{
    BoxSizing, Exclusion, Frame, Length, Operand, Padding, PathAlign, Region, TextAlign,
    TextDirection, WritingMode,
};
use layer_core::authored::vector::{Anchor, AnchorKind, FillRule, PathGeometry, Segment, Subpath};
use std::collections::HashMap;
use std::sync::{Arc, atomic::AtomicBool};

#[derive(Clone, Debug)]
pub enum TextFramePlan {
    Point {
        frame: Frame,
        placement: Affine64,
    },
    Box {
        frame: Frame,
        placement: Affine64,
        ignore_child_positions: bool,
        inline_baseline: Option<f64>,
    },
    Area {
        frame: Frame,
        placement: Affine64,
        ignore_child_positions: bool,
    },
    Path {
        frame: Frame,
        placement: Affine64,
        path_length_ratio: f64,
        clip_station: Option<(f64, f64)>,
    },
    UnsupportedPathWindow,
}

pub fn extract_url_refs(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = raw;
    while let Some(idx) = rest.to_ascii_lowercase().find("url(") {
        let after = &rest[idx + 4..];
        let Some(close) = after.find(')') else {
            break;
        };
        let token = unquote_css(after[..close].trim());
        if let Some(id) = token.strip_prefix('#')
            && !id.is_empty()
        {
            out.push(id.to_owned());
        }
        rest = &after[close + 1..];
    }
    out
}

pub fn resolve_shape_inside_frame<'a, 'input>(
    text_node: &ResolvedNode,
    xml_node: roxmltree::Node<'a, 'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    sheet: &Stylesheet<'input>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Option<TextFramePlan>, SvgImportError> {
    let Some(raw_inside) = text_node.style.get("shape-inside") else {
        return Ok(None);
    };
    let trimmed = raw_inside.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") || trimmed.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let ids = extract_url_refs(trimmed);
    if ids.is_empty() {
        return Ok(None);
    }

    let padding_px = text_node
        .style
        .get("shape-padding")
        .and_then(|v| text_node.units.resolve_length(v, LengthAxis::Other))
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0);
    let placement = text_node.world_transform.canonical();
    if placement.validate().is_err() {
        return Ok(None);
    }
    let exclusions = resolve_shape_exclusions(text_node, id_index, sheet, placement, limits, cancelled)?;

    let capy_frame = xml_node.attribute("data-capy-frame");
    if capy_frame == Some("box")
        && ids.len() == 1
        && let Some(&rect_node) = id_index.get(ids[0].as_str())
        && rect_node.tag_name().name() == "rect"
    {
        let u = text_node.units;
        let rect_style = ComputedStyle::resolve(rect_node, None, sheet, u, limits);
        let rect_len = |k: &str, axis: LengthAxis| {
            crate::dom::css_or_attr(&rect_style, rect_node.attribute(k), k)
                .and_then(|v| u.resolve_length(v, axis))
        };
        let rx = rect_len("x", LengthAxis::X).unwrap_or(0.0);
        let ry = rect_len("y", LengthAxis::Y).unwrap_or(0.0);
        let rw = rect_len("width", LengthAxis::X);
        let rh = rect_len("height", LengthAxis::Y);
        if let (Some(w), Some(h)) = (rw, rh)
            && w > 0.0
            && h > 0.0
        {
            let rect_tx = rect_node
                .attribute("transform")
                .and_then(|s| parse_transform_attr(s, u))
                .unwrap_or_default();
            let box_placement = text_node
                .world_transform
                .compose(rect_tx)
                .compose(affine_translate(rx, ry))
                .canonical();
            if box_placement.validate().is_ok() {
                let mut frame = Frame::box_frame(w, h);
                frame.exclusions = exclusions;
                return Ok(Some(TextFramePlan::Box {
                    frame,
                    placement: box_placement,
                    ignore_child_positions: true,
                    inline_baseline: None,
                }));
            }
        }
    }

    let mut regions = Vec::new();
    for id in &ids {
        let Some(&shape_node) = id_index.get(id.as_str()) else {
            continue;
        };
        let Some((geom, rule, own_tx)) =
            resolve_referenced_shape_geometry(shape_node, text_node.units, sheet, id_index, limits, cancelled)?
        else {
            continue;
        };
        let Some(closed) = close_geometry_for_clip(&geom) else {
            continue;
        };
        if own_tx.validate().is_err() {
            continue;
        }
        regions.push(Region {
            operands: Box::from([Operand::Owned {
                geometry: Arc::new(closed),
                rule,
                transform: own_tx.canonical(),
            }]),
            padding: Padding::Disk(padding_px),
        });
    }
    if regions.is_empty() {
        return Ok(None);
    }

    let mut frame = Frame::area(regions);
    frame.exclusions = exclusions;
    Ok(Some(TextFramePlan::Area {
        frame,
        placement,
        ignore_child_positions: true,
    }))
}

fn resolve_shape_exclusions<'a, 'input>(
    text_node: &ResolvedNode,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    sheet: &Stylesheet<'input>,
    _placement: Affine64,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Option<Box<[Exclusion]>>, SvgImportError> {
    let Some(raw_sub) = text_node.style.get("shape-subtract") else {
        return Ok(None);
    };
    let trimmed = raw_sub.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let ids = extract_url_refs(trimmed);
    if ids.is_empty() {
        return Ok(None);
    }
    let mut exclusions = Vec::new();
    for id in &ids {
        let Some(&shape_node) = id_index.get(id.as_str()) else {
            continue;
        };
        let shape_style = ComputedStyle::resolve(shape_node, None, sheet, text_node.units, limits);
        let margin = shape_style
            .get("shape-margin")
            .or_else(|| text_node.style.get("shape-margin"))
            .and_then(|v| text_node.units.resolve_length(v, LengthAxis::Other))
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0);
        let Some((geom, rule, own_tx)) =
            resolve_referenced_shape_geometry(shape_node, text_node.units, sheet, id_index, limits, cancelled)?
        else {
            continue;
        };
        let Some(closed) = close_geometry_for_clip(&geom) else {
            continue;
        };
        if own_tx.validate().is_err() {
            continue;
        }
        exclusions.push(Exclusion {
            operand: Operand::Owned {
                geometry: Arc::new(closed),
                rule,
                transform: own_tx.canonical(),
            },
            distance: margin,
        });
    }
    Ok((!exclusions.is_empty()).then(|| exclusions.into()))
}

pub fn resolve_inline_size_frame(
    text_node: &ResolvedNode,
    initial_x: f64,
    initial_y: f64,
    writing: WritingMode,
    dir: Option<TextDirection>,
) -> Option<TextFramePlan> {
    let raw = text_node.style.get("inline-size")?.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("auto") {
        return None;
    }
    let vertical = writing != WritingMode::HorizontalTb;
    let axis = if vertical { LengthAxis::Y } else { LengthAxis::X };
    let size = text_node.units.resolve_length(raw, axis)?;
    if !(size > 0.0 && size.is_finite()) {
        return None;
    }
    let is_rtl = dir == Some(TextDirection::Rtl);
    let anchor_frac = match text_node
        .style
        .get("text-anchor")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("middle") => 0.5,
        Some("end") => if is_rtl && !vertical { 0.0 } else { 1.0 },
        _ => if is_rtl && !vertical { 1.0 } else { 0.0 },
    };
    let (w, h, origin_x, origin_y, baseline_coord) = match writing {
        WritingMode::HorizontalTb => {
            let h = (text_node.style.font_size * 1.5).max(16.0);
            let left = initial_x - size * anchor_frac;
            (size, h, left, initial_y, initial_y)
        }
        WritingMode::VerticalRl | WritingMode::VerticalLr => {
            let w = (text_node.style.font_size * 1.5).max(16.0);
            let top = initial_y - size * anchor_frac;
            (w, size, initial_x, top, initial_x)
        }
    };
    let placement = text_node
        .world_transform
        .compose(affine_translate(origin_x, origin_y))
        .canonical();
    if placement.validate().is_err() {
        return None;
    }
    let mut frame = Frame::box_frame(w, h);
    frame.sizing = Some(BoxSizing::AutoBlock);
    Some(TextFramePlan::Box {
        frame,
        placement,
        ignore_child_positions: true,
        inline_baseline: Some(baseline_coord),
    })
}

pub fn resolve_flow_root_frame<'a, 'input>(
    flow_node: &ResolvedNode,
    xml_node: roxmltree::Node<'a, 'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    sheet: &Stylesheet<'input>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Option<TextFramePlan>, SvgImportError> {
    let placement = flow_node.world_transform.canonical();
    if placement.validate().is_err() {
        return Ok(None);
    }
    let flow_regions: Vec<roxmltree::Node<'a, 'input>> = xml_node
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == "flowRegion")
        .collect();
    let mut regions = Vec::new();
    for child in flow_regions {
        let reg_style = ComputedStyle::resolve(child, Some(&flow_node.style), sheet, flow_node.units, limits);
        let resolved = resolve_subtree_elements(
            child,
            &reg_style,
            flow_node.units,
            Affine64::default(),
            sheet,
            id_index,
            limits,
            cancelled,
        )?;
        let mut operands = Vec::new();
        for shape in &resolved {
            if let Some((geom, _)) = build_shape_geometry(shape)
                && let Ok(mapped) = geom.transformed(|p| shape.world_transform.map(p))
                && let Some(closed) = close_geometry_for_clip(&mapped)
            {
                operands.push(Operand::Owned {
                    geometry: Arc::new(closed),
                    rule: parse_fill_rule(&shape.style),
                    transform: Affine64::default(),
                });
            }
        }
        if !operands.is_empty() {
            regions.push(Region {
                operands: operands.into(),
                padding: Padding::Disk(0.0),
            });
        }
    }
    if regions.is_empty() {
        return Ok(None);
    }
    Ok(Some(TextFramePlan::Area {
        frame: Frame::area(regions),
        placement,
        ignore_child_positions: true,
    }))
}

#[expect(clippy::too_many_arguments, reason = "textPath frame resolution needs parent text node, textPath XML node, style, alignment, direction, ID index, stylesheet, limits, cancellation and stretch mode")]
pub fn resolve_text_path_frame<'a, 'input>(
    text_node: &ResolvedNode,
    tp_node: roxmltree::Node<'a, 'input>,
    tp_style: &ComputedStyle,
    align: Option<TextAlign>,
    dir: Option<TextDirection>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    sheet: &Stylesheet<'input>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    allow_stretch: bool,
    along: f64,
) -> Result<Option<TextFramePlan>, SvgImportError> {
    if !allow_stretch
        && tp_node
            .attribute("method")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("stretch"))
    {
        return Ok(Some(TextFramePlan::UnsupportedPathWindow));
    }

    let (raw_geom, own_tx, author_path_length) = if let Some(d_attr) = tp_node.attribute("path") {
        let Some(g) = parse_path_d(d_attr) else {
            return Ok(None);
        };
        (g, Affine64::default(), None)
    } else {
        let href = tp_node
            .attribute("href")
            .or_else(|| tp_node.attribute((XLINK_NS, "href")));
        let Some(id) = href.and_then(|s| s.trim().strip_prefix('#')) else {
            return Ok(None);
        };
        let Some(&target) = id_index.get(id) else {
            return Ok(None);
        };
        let path_len = target
            .attribute("pathLength")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0);
        let Some((geom, _, tx)) =
            resolve_referenced_shape_geometry(target, text_node.units, sheet, id_index, limits, cancelled)?
        else {
            return Ok(None);
        };
        (geom, tx, path_len)
    };

    let Ok(transformed) = raw_geom.transformed(|p| own_tx.map(p)) else {
        return Ok(None);
    };
    let Some(subpath) = transformed
        .subpaths()
        .iter()
        .find(|sp| subpath_arc_length(sp) > 1e-4)
        .cloned()
    else {
        return Ok(None);
    };
    let closed = subpath.closed;
    let real_len = subpath_arc_length(&subpath);
    let side_right = tp_node
        .attribute("side")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("right"));
    let path_align = tp_style
        .get("dominant-baseline")
        .or_else(|| text_node.style.get("dominant-baseline"))
        .and_then(|db| match db.trim().to_ascii_lowercase().as_str() {
            "central" | "middle" => Some(PathAlign::Center),
            "hanging" | "text-before-edge" | "text-top" => Some(PathAlign::Ascender),
            "text-after-edge" | "text-bottom" | "ideographic" => Some(PathAlign::Descender),
            _ => None,
        });

    let path_length_ratio = author_path_length.map_or(1.0, |pl| real_len / pl);
    let mut final_subpath = subpath;
    let mut clip_station: Option<(f64, f64)> = None;
    let mut frame_start: Option<Length> = None;
    let mut frame_end: Option<Length> = None;

    let start_offset = tp_node.attribute("startOffset").map(str::trim).filter(|s| !s.is_empty());
    if let Some(raw_off) = start_offset.or((along != 0.0).then_some("0")) {
        let (is_pct, offset_val, offset_px) = if let Some(p) = raw_off.strip_suffix('%') {
            let Ok(v) = p.trim().parse::<f64>() else {
                return Ok(Some(TextFramePlan::UnsupportedPathWindow));
            };
            if !v.is_finite() {
                return Ok(Some(TextFramePlan::UnsupportedPathWindow));
            }
            let frac = v * 0.01;
            (true, frac, frac * real_len)
        } else {
            let Some(px) = text_node.units.resolve_length(raw_off, LengthAxis::X) else {
                return Ok(Some(TextFramePlan::UnsupportedPathWindow));
            };
            if !px.is_finite() {
                return Ok(Some(TextFramePlan::UnsupportedPathWindow));
            }
            let scaled = px * path_length_ratio;
            (false, scaled, scaled)
        };
        let (is_pct, offset_val, offset_px) = if along == 0.0 {
            (is_pct, offset_val, offset_px)
        } else {
            (false, offset_px + along, offset_px + along)
        };

        let is_rtl = dir == Some(TextDirection::Rtl);
        let eff_align = align.unwrap_or(TextAlign::Start);
        let station = match eff_align {
            TextAlign::Center => 1,
            TextAlign::End => if is_rtl { 0 } else { 2 },
            TextAlign::Right => 2,
            TextAlign::Start => if is_rtl { 2 } else { 0 },
            TextAlign::Left | TextAlign::Justify => 0,
        };

        if !closed && (offset_px < -1e-4 || offset_px > real_len + 1e-4) {
            if !allow_stretch {
                return Ok(Some(TextFramePlan::UnsupportedPathWindow));
            }
            let (pad_lo, pad_hi, start_px, end_px) = match station {
                0 => {
                    let lo = (-offset_px).max(0.0);
                    let hi = (offset_px - real_len + 1.0).max(0.0);
                    let st = lo + offset_px;
                    (lo, hi, (st > 1e-6).then_some(st), None)
                }
                2 => {
                    let lo = (-offset_px + 1.0).max(0.0);
                    let hi = (offset_px - real_len).max(0.0);
                    (lo, hi, None, Some(lo + offset_px))
                }
                _ => {
                    let half = real_len.max(offset_px.abs()) + 2048.0;
                    let lo = (half - offset_px).max(0.0);
                    let hi = (offset_px + half - real_len).max(0.0);
                    let st = (lo + offset_px - half).max(0.0);
                    let en = lo + offset_px + half;
                    (lo, hi, (st > 1e-6).then_some(st), Some(en))
                }
            };
            let (geom_start_pad, geom_end_pad) = if side_right {
                (pad_hi, pad_lo)
            } else {
                (pad_lo, pad_hi)
            };
            final_subpath = extend_open_subpath(&final_subpath, geom_start_pad, geom_end_pad);
            frame_start = start_px.map(Length::px);
            frame_end = end_px.map(Length::px);
            clip_station = Some((pad_lo, pad_lo + real_len));
        } else {
            let to_len = |val: f64| if is_pct { Length::fraction(val) } else { Length::px(val) };
            match station {
                0 => {
                    if offset_val.abs() > 1e-6 {
                        frame_start = Some(to_len(offset_val));
                    }
                }
                2 => {
                    frame_end = Some(to_len(offset_val));
                }
                _ => {
                    let total = if is_pct { 1.0 } else { real_len };
                    if closed {
                        let half = 0.5 * total;
                        frame_start = Some(to_len(offset_val - half));
                        frame_end = Some(to_len(offset_val + half));
                    } else {
                        let half = offset_val.min(total - offset_val);
                        if half < 0.0 {
                            return Ok(Some(TextFramePlan::UnsupportedPathWindow));
                        }
                        let lo = (offset_val - half).max(0.0);
                        let hi = (offset_val + half).min(total);
                        if lo > 1e-6 {
                            frame_start = Some(to_len(lo));
                        }
                        if (hi - total).abs() > 1e-6 {
                            frame_end = Some(to_len(hi));
                        }
                    }
                }
            }
        }
    }

    let curve = match PathGeometry::new(vec![final_subpath]) {
        Ok(g) => Arc::new(g),
        Err(_) => return Ok(None),
    };
    let mut frame = Frame::path(curve);
    if side_right {
        frame.path_flags = Some(1);
    }
    frame.path_align = path_align;
    frame.start = frame_start;
    frame.end = frame_end;

    let placement = text_node.world_transform.canonical();
    if placement.validate().is_err() {
        return Ok(None);
    }
    Ok(Some(TextFramePlan::Path {
        frame,
        placement,
        path_length_ratio,
        clip_station,
    }))
}

pub fn resolve_referenced_shape_geometry<'a, 'input>(
    shape_node: roxmltree::Node<'a, 'input>,
    units: UnitContext,
    sheet: &Stylesheet<'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Option<(PathGeometry, FillRule, Affine64)>, SvgImportError> {
    let style = ComputedStyle::resolve(shape_node, None, sheet, units, limits);
    let own_tx = shape_node
        .attribute("transform")
        .and_then(|s| parse_transform_attr(s, units))
        .unwrap_or_default();
    let tag = shape_node.tag_name().name();
    let kind = match tag {
        "path" => NodeKind::Path,
        "rect" => NodeKind::Rect,
        "circle" => NodeKind::Circle,
        "ellipse" => NodeKind::Ellipse,
        "line" => NodeKind::Line,
        "polyline" => NodeKind::Polyline,
        "polygon" => NodeKind::Polygon,
        "use" => {
            let resolved = resolve_subtree_elements(
                shape_node,
                &style,
                units,
                Affine64::default(),
                sheet,
                id_index,
                limits,
                cancelled,
            )?;
            for child in &resolved {
                if let Some((geom, _)) = build_shape_geometry(child) {
                    return Ok(Some((geom, parse_fill_rule(&child.style), own_tx.compose(child.world_transform))));
                }
            }
            return Ok(None);
        }
        _ => return Ok(None),
    };
    let Some((geom, _)) = build_shape_geometry(&ResolvedNode::alone(shape_node, kind, &style, units)) else {
        return Ok(None);
    };
    Ok(Some((geom, parse_fill_rule(&style), own_tx)))
}

pub fn subpath_arc_length(sp: &Subpath) -> f64 {
    let mut total = 0.0;
    for i in 0..sp.segment_count() {
        let seg = sp.segment(i);
        let c = cubic(&seg);
        total += c.arclen(1e-3);
    }
    total
}

fn segment_tangent_unit(seg: &Segment, t: f64) -> [f64; 2] {
    let deriv = |u: f64| {
        let m = 1.0 - u;
        [
            3.0 * m * m * (seg.control[0][0] - seg.from[0])
                + 6.0 * m * u * (seg.control[1][0] - seg.control[0][0])
                + 3.0 * u * u * (seg.to[0] - seg.control[1][0]),
            3.0 * m * m * (seg.control[0][1] - seg.from[1])
                + 6.0 * m * u * (seg.control[1][1] - seg.control[0][1])
                + 3.0 * u * u * (seg.to[1] - seg.control[1][1]),
        ]
    };
    for cand in [
        deriv(t),
        deriv(if t < 0.5 { (t + 1e-4).min(1.0) } else { (t - 1e-4).max(0.0) }),
        [seg.to[0] - seg.from[0], seg.to[1] - seg.from[1]],
    ] {
        let len = cand[0].hypot(cand[1]);
        if len > 1e-12 {
            return [cand[0] / len, cand[1] / len];
        }
    }
    [1.0, 0.0]
}

fn extend_open_subpath(sp: &Subpath, pad_start: f64, pad_end: f64) -> Subpath {
    let mut anchors: Vec<Anchor> = sp.anchors().copied().collect();
    if sp.segment_count() == 0 {
        return sp.clone();
    }
    if pad_start > 1e-6 {
        let s0 = sp.segment(0);
        let t0 = segment_tangent_unit(&s0, 0.0);
        let new_start = [s0.from[0] - t0[0] * pad_start, s0.from[1] - t0[1] * pad_start];
        let first = anchors[0];
        anchors[0] = Anchor::new(first.point(), [0.0, 0.0], first.out_handle(), AnchorKind::CORNER);
        anchors.insert(0, Anchor::corner(new_start));
    }
    if pad_end > 1e-6 {
        let s1 = sp.segment(sp.segment_count() - 1);
        let t1 = segment_tangent_unit(&s1, 1.0);
        let new_end = [s1.to[0] + t1[0] * pad_end, s1.to[1] + t1[1] * pad_end];
        let last = *anchors.last().unwrap();
        *anchors.last_mut().unwrap() =
            Anchor::new(last.point(), last.in_handle(), [0.0, 0.0], AnchorKind::CORNER);
        anchors.push(Anchor::corner(new_end));
    }
    Subpath::new(&anchors, false)
}

pub fn nearest_subpath_station(sp: &Subpath, reversed: bool, pt: [f64; 2]) -> f64 {
    let mut segs: Vec<Segment> = (0..sp.segment_count()).map(|i| sp.segment(i)).collect();
    if reversed {
        segs.reverse();
        for s in &mut segs {
            *s = Segment {
                from: s.to,
                control: [s.control[1], s.control[0]],
                to: s.from,
            };
        }
    }
    let mut best_d2 = f64::INFINITY;
    let mut best_s = 0.0;
    let mut acc_s = 0.0;
    for seg in segs {
        let steps = if seg.is_line() { 1 } else { 16 };
        let bez = cubic(&seg);
        let mut prev = seg.from;
        for step in 1..=steps {
            let t = f64::from(step) / f64::from(steps);
            let cur = if step == steps {
                seg.to
            } else {
                let p = bez.eval(t);
                [p.x, p.y]
            };
            let dx = cur[0] - prev[0];
            let dy = cur[1] - prev[1];
            let l2 = dx * dx + dy * dy;
            let len = l2.sqrt();
            let u = if l2 > 1e-18 {
                (((pt[0] - prev[0]) * dx + (pt[1] - prev[1]) * dy) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let proj = [prev[0] + dx * u, prev[1] + dy * u];
            let d2 = (pt[0] - proj[0]).powi(2) + (pt[1] - proj[1]).powi(2);
            if d2 < best_d2 {
                best_d2 = d2;
                best_s = acc_s + len * u;
            }
            acc_s += len;
            prev = cur;
        }
    }
    best_s
}
