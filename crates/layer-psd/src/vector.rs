use crate::{
    adjustments::{find_adjustment_or_fill_key, is_fill_key},
    color::PsdColorPlan,
    error::PsdImportError,
    limits::{check_cancelled, try_alloc_zeroed},
};
use layer_core::authored::vector::{
    Anchor, AnchorKind, Cap, Fill, FillRule, ItemId, Join, LiveShape, Paint, PaintEntry,
    PathGeometry, PathItem, Record, ShapeKind, Stroke, Style, Subpath, VectorObject,
};
use psd_format::{
    Descriptor, LayerRecord, VersionedDescriptor,
    descriptor::Value as DescriptorValue,
    path::{PathData, PsdSubpath},
};
use std::sync::{Arc, atomic::AtomicBool};

#[derive(Clone, Debug)]
pub struct ParsedVectorMask {
    pub path: PathData,
    pub inverted: bool,
    pub not_linked: bool,
    pub disabled: bool,
}

fn parse_desc_prefix(data: &[u8]) -> Option<Descriptor> {
    VersionedDescriptor::parse_prefix(data)
        .ok()
        .map(|(vd, _)| vd.descriptor)
}

pub fn parse_vector_mask(rec: &LayerRecord) -> Option<ParsedVectorMask> {
    let block = rec.block(b"vmsk").or_else(|| rec.block(b"vsms"))?;
    if block.data.len() < 8 {
        return None;
    }
    let version = u32::from_be_bytes([block.data[0], block.data[1], block.data[2], block.data[3]]);
    if version != 3 {
        return None;
    }
    let flags = u32::from_be_bytes([block.data[4], block.data[5], block.data[6], block.data[7]]);
    let path = PathData::from_bytes(&block.data[8..]).ok()?;
    Some(ParsedVectorMask {
        path,
        inverted: flags & 1 != 0,
        not_linked: flags & 2 != 0,
        disabled: flags & 4 != 0,
    })
}

pub fn vector_mask_pixel_bounds(
    vmask: &ParsedVectorMask,
    canvas_size: [u32; 2],
) -> Option<[i64; 4]> {
    let cw = f64::from(canvas_size[0]);
    let ch = f64::from(canvas_size[1]);
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for sp in vmask.path.subpaths() {
        for knot in &sp.knots {
            for (x, y) in [knot.pre, knot.anchor, knot.post] {
                let px = x * cw;
                let py = y * ch;
                if px.is_finite() && py.is_finite() {
                    min_x = min_x.min(px);
                    min_y = min_y.min(py);
                    max_x = max_x.max(px);
                    max_y = max_y.max(py);
                }
            }
        }
    }
    if !(min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite()) {
        return None;
    }
    let x0 = min_x.floor() as i64;
    let y0 = min_y.floor() as i64;
    let x1 = max_x.ceil() as i64;
    let y1 = max_y.ceil() as i64;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some([x0, y0, x1, y1])
}

pub fn is_shape_layer(rec: &LayerRecord) -> bool {
    let has_path = rec.block(b"vmsk").is_some() || rec.block(b"vsms").is_some();
    if !has_path {
        return false;
    }
    rec.block(b"vstk").is_some()
        || rec.block(b"vscg").is_some()
        || rec.block(b"SoCo").is_some()
        || rec.block(b"GdFl").is_some()
        || rec.block(b"PtFl").is_some()
}

fn vector_mask_softened(rec: &LayerRecord) -> bool {
    rec.layer_mask()
        .and_then(|mask| mask.parameters)
        .is_some_and(|params| {
            params.vector_feather.is_some_and(|f| f > 0.0)
                || params.vector_density.is_some_and(|d| d < 255)
        })
}

pub fn fill_shows_outside_path(rec: &LayerRecord) -> bool {
    let stroke_enabled = rec
        .block(b"vstk")
        .and_then(|b| parse_desc_prefix(&b.data))
        .and_then(|d| d.get_bool("strokeEnabled"))
        .unwrap_or(false);
    vector_mask_softened(rec)
        && !stroke_enabled
        && find_adjustment_or_fill_key(rec).is_some_and(|key| is_fill_key(&key))
}

pub fn try_build_vector_shape(
    rec: &LayerRecord,
    canvas_size: [u32; 2],
    resolution_ppi: f64,
    color_plan: &PsdColorPlan,
) -> Option<VectorObject> {
    let vmask = parse_vector_mask(rec)?;
    if vmask.disabled || vmask.inverted || vmask.path.initial_fill() || vector_mask_softened(rec) {
        return None;
    }

    let vstk = rec
        .block(b"vstk")
        .and_then(|b| parse_desc_prefix(&b.data));

    let fill_enabled = vstk
        .as_ref()
        .and_then(|d| d.get_bool("fillEnabled"))
        .unwrap_or(true);

    let psd_subpaths = vmask.path.subpaths();
    let components = path_components(&psd_subpaths);
    let lone_exclusion = matches!(
        psd_subpaths.as_slice(),
        [sp] if sp.operation == 0 && (!fill_enabled || is_axis_aligned_rectangle(sp))
    );
    if components.is_empty()
        || components.iter().any(|c| c.op != 1 && !lone_exclusion)
        || psd_subpaths.iter().any(|sp| sp.knots.is_empty())
    {
        return None;
    }

    let stroke_enabled = vstk
        .as_ref()
        .and_then(|d| d.get_bool("strokeEnabled"))
        .unwrap_or(false);

    let mut entries = Vec::new();
    if fill_enabled {
        let fill_color = parse_solid_shape_fill(rec, color_plan)?;
        entries.push(PaintEntry::Fill(Fill {
            paint: Paint::color(fill_color),
            unknown: None,
        }));
    }

    if stroke_enabled {
        if components.len() > 1 {
            return None;
        }
        let stroke_desc = vstk.as_ref()?;
        let stroke = parse_centered_solid_stroke(stroke_desc, resolution_ppi, color_plan)?;
        entries.push(PaintEntry::Stroke(stroke));
    }

    if entries.is_empty() {
        return None;
    }

    let width = f64::from(canvas_size[0]);
    let height = f64::from(canvas_size[1]);
    let style = Arc::new(Style::new(entries));
    let mut records = Vec::with_capacity(components.len());
    for (id, component) in (1..).zip(&components) {
        let mut subpaths = Vec::with_capacity(component.subpaths.len());
        for sp in &component.subpaths {
            let mut anchors = Vec::with_capacity(sp.knots.len());
            for knot in &sp.knots {
                let ax = knot.anchor.0 * width;
                let ay = knot.anchor.1 * height;
                let in_dx = knot.pre.0 * width - ax;
                let in_dy = knot.pre.1 * height - ay;
                let out_dx = knot.post.0 * width - ax;
                let out_dy = knot.post.1 * height - ay;
                let kind = if knot.linked {
                    AnchorKind::SMOOTH
                } else {
                    AnchorKind::CORNER
                };
                anchors.push(Anchor::new([ax, ay], [in_dx, in_dy], [out_dx, out_dy], kind));
            }
            subpaths.push(Subpath::new(&anchors, sp.closed));
        }
        let geometry = Arc::new(PathGeometry::new(subpaths).ok()?);
        let mut item = PathItem::new(ItemId(id), geometry, Arc::clone(&style));
        item.fill_rule = component.fill_rule.or(lone_exclusion.then_some(FillRule::NonZero))?;
        if psd_subpaths.len() == 1
            && let Some(live) = try_parse_vogk_live_shape(rec)
        {
            item.shape = Some(Arc::new(live));
        }
        records.push(Record::Path(item));
    }

    let vector = VectorObject::from_records(records);
    vector.validate().ok()?;
    let stored = rec.rect;
    let meets_stored_pixels = vector.bounds().is_some_and(|[x0, y0, x1, y1]| {
        f64::from(stored.left) < x1
            && f64::from(stored.right) > x0
            && f64::from(stored.top) < y1
            && f64::from(stored.bottom) > y0
    });
    (stored.is_empty() || meets_stored_pixels).then_some(vector)
}

fn is_axis_aligned_rectangle(sp: &PsdSubpath) -> bool {
    sp.closed
        && sp.knots.len() == 4
        && sp.knots.iter().all(|k| k.pre == k.anchor && k.post == k.anchor)
        && (0..4).all(|i| {
            let (a, b) = (sp.knots[i].anchor, sp.knots[(i + 1) % 4].anchor);
            (a.0 == b.0) != (a.1 == b.1)
        })
}

fn parse_solid_shape_fill(
    rec: &LayerRecord,
    color_plan: &PsdColorPlan,
) -> Option<layer_core::color::RgbColor> {
    if let Some(block) = rec.block(b"vscg") {
        if block.data.len() < 8 {
            return None;
        }
        if &block.data[0..4] != b"SoCo" {
            return None;
        }
        let desc = parse_desc_prefix(&block.data[4..])?;
        let clr = desc.get_object("Clr ")?;
        return color_plan.descriptor_color(clr);
    }
    if rec.block(b"GdFl").is_some() || rec.block(b"PtFl").is_some() {
        return None;
    }
    if let Some(block) = rec.block(b"SoCo") {
        let desc = parse_desc_prefix(&block.data)?;
        let clr = desc.get_object("Clr ")?;
        return color_plan.descriptor_color(clr);
    }
    None
}

const POINTS: [u8; 4] = *b"#Pnt";

fn parse_centered_solid_stroke(
    vstk: &Descriptor,
    resolution_ppi: f64,
    color_plan: &PsdColorPlan,
) -> Option<Stroke> {
    let alignment = vstk.get_enum("strokeStyleLineAlignment")?;
    if alignment != "strokeStyleAlignCenter" {
        return None;
    }
    if let Some(DescriptorValue::List(dashes)) = vstk.get("strokeStyleLineDashSet")
        && !dashes.is_empty()
    {
        return None;
    }
    let content = vstk.get_object("strokeStyleContent")?;
    if !content.class_id.is("solidColorLayer") {
        return None;
    }
    let clr = content.get_object("Clr ")?;
    let mut color = color_plan.descriptor_color(clr)?;
    if let Some(opacity_pct) = vstk.get_number("strokeStyleOpacity") {
        color.rgba[3] = ((opacity_pct / 100.0).clamp(0.0, 1.0)) as f32;
    }
    let width = match vstk.get("strokeStyleLineWidth")? {
        DescriptorValue::UnitFloat { unit: POINTS, value } => value * resolution_ppi / 72.0,
        value => value.as_number()?,
    };
    if !width.is_finite() || width <= 0.0 {
        return None;
    }
    let cap = match vstk.get_enum("strokeStyleLineCapType").as_deref() {
        Some("strokeStyleRoundCap") => Cap::Round,
        Some("strokeStyleSquareCap") => Cap::Square,
        _ => Cap::Butt,
    };
    let join = match vstk.get_enum("strokeStyleLineJoinType").as_deref() {
        Some("strokeStyleRoundJoin") => Join::Round,
        Some("strokeStyleBevelJoin") => Join::Bevel,
        _ => Join::Miter,
    };
    let miter_limit = vstk
        .get_number("strokeStyleMiterLimit")
        .filter(|v| v.is_finite() && *v >= 1.0)
        .unwrap_or(4.0);
    let mut stroke = Stroke::new(Paint::color(color), width);
    stroke.cap = cap;
    stroke.join = join;
    stroke.miter_limit = miter_limit;
    stroke.validate().ok()?;
    Some(stroke)
}

fn try_parse_vogk_live_shape(rec: &LayerRecord) -> Option<LiveShape> {
    let block = rec.block(b"vogk")?;
    if block.data.len() < 8 {
        return None;
    }
    let desc = parse_desc_prefix(&block.data[4..])?;
    let DescriptorValue::List(list) = desc.get("keyDescriptorList")? else {
        return None;
    };
    if list.len() != 1 {
        return None;
    }
    let (DescriptorValue::Descriptor(entry) | DescriptorValue::GlobalObject(entry)) = &list[0]
    else {
        return None;
    };
    if entry.get_bool("keyShapeInvalidated").unwrap_or(false) {
        return None;
    }
    if let Some(trnf) = entry.get_object("Trnf") {
        let xx = trnf.get_number("xx").unwrap_or(1.0);
        let xy = trnf.get_number("xy").unwrap_or(0.0);
        let yx = trnf.get_number("yx").unwrap_or(0.0);
        let yy = trnf.get_number("yy").unwrap_or(1.0);
        if (xx - 1.0).abs() > 1e-4
            || xy.abs() > 1e-4
            || yx.abs() > 1e-4
            || (yy - 1.0).abs() > 1e-4
        {
            return None;
        }
    }
    let origin_type = entry.get_number("keyOriginType")? as i32;
    let bbox = entry.get_object("keyOriginShapeBBox")?;
    let top = bbox.get_number("Top ")?;
    let left = bbox.get_number("Left")?;
    let bottom = bbox.get_number("Btom")?;
    let right = bbox.get_number("Rght")?;
    let w = right - left;
    let h = bottom - top;
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return None;
    }
    let center = [(left + right) * 0.5, (top + bottom) * 0.5];
    let size = [w, h];
    let kind = match origin_type {
        1 => ShapeKind::Rectangle { radii: [0.0; 4] },
        2 => {
            let radii_desc = entry.get_object("keyOriginRRectRadii");
            let r = |key: &str| {
                radii_desc
                    .and_then(|d| d.get_number(key))
                    .unwrap_or(0.0)
                    .max(0.0)
            };
            ShapeKind::Rectangle {
                radii: [r("topLeft"), r("topRight"), r("bottomRight"), r("bottomLeft")],
            }
        }
        5 => ShapeKind::Ellipse,
        _ => return None,
    };
    let live = LiveShape {
        kind,
        center,
        size,
        rotation: 0.0,
    };
    live.geometry().ok()?;
    Some(live)
}

pub fn vector_mask_default_coverage(vmask: &ParsedVectorMask) -> f32 {
    let subpaths: Vec<_> = vmask
        .path
        .subpaths()
        .into_iter()
        .filter(|sp| sp.knots.len() >= 2)
        .collect();
    let base = if subpaths.is_empty() {
        if vmask.path.initial_fill() { 1.0f32 } else { 0.0f32 }
    } else {
        let mut ext = if subpaths[0].operation == 2 {
            1.0f32
        } else {
            0.0f32
        };
        for sp in &subpaths {
            if sp.operation == 3 {
                ext = 0.0;
            }
        }
        ext
    };
    if vmask.inverted { 1.0 - base } else { base }
}

struct PathComponent<'a> {
    op: i16,
    fill_rule: Option<FillRule>,
    subpaths: Vec<&'a PsdSubpath>,
}

fn path_components(subpaths: &[PsdSubpath]) -> Vec<PathComponent<'_>> {
    let mut components: Vec<PathComponent<'_>> = Vec::new();
    for sp in subpaths {
        match components.last_mut() {
            Some(component) if sp.operation == -1 => component.subpaths.push(sp),
            _ => components.push(PathComponent {
                op: if sp.operation == -1 { 1 } else { sp.operation },
                fill_rule: match sp.fill_rule {
                    1 => Some(FillRule::EvenOdd),
                    2 => Some(FillRule::NonZero),
                    _ => None,
                },
                subpaths: vec![sp],
            }),
        }
    }
    components
}

struct VectorComponent {
    op: i16,
    fill_rule: FillRule,
    contours: Vec<Vec<[f64; 2]>>,
    min_y: f64,
    max_y: f64,
}

pub fn rasterize_vector_mask(
    vmask: &ParsedVectorMask,
    canvas_size: [u32; 2],
    bounds: [i64; 4],
    budget_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<Vec<f32>, PsdImportError> {
    let w = bounds[2].saturating_sub(bounds[0]).max(0) as usize;
    let h = bounds[3].saturating_sub(bounds[1]).max(0) as usize;
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }
    let pixel_count = w.checked_mul(h).ok_or(PsdImportError::MemoryLimitExceeded {
        estimated_bytes: u64::MAX,
        budget_bytes,
    })?;
    let cw = f64::from(canvas_size[0]);
    let ch = f64::from(canvas_size[1]);
    let subpaths = vmask.path.subpaths();

    let mut components: Vec<VectorComponent> = Vec::new();
    for component in path_components(&subpaths) {
        let contours: Vec<Vec<[f64; 2]>> = component
            .subpaths
            .iter()
            .filter(|sp| sp.knots.len() >= 2)
            .map(|sp| flatten_psd_subpath(sp, cw, ch))
            .filter(|pts| pts.len() >= 3)
            .collect();
        if contours.is_empty() {
            continue;
        }
        let (min_y, max_y) = contours
            .iter()
            .flatten()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[1]), hi.max(p[1])));
        components.push(VectorComponent {
            op: component.op,
            fill_rule: component.fill_rule.unwrap_or_default(),
            contours,
            min_y,
            max_y,
        });
    }

    let mut mask = try_alloc_zeroed::<f32>(pixel_count, budget_bytes)?;
    if components.is_empty() {
        let initial = if vmask.path.initial_fill() { 1.0f32 } else { 0.0f32 };
        let val = if vmask.inverted { 1.0 - initial } else { initial };
        mask.fill(val);
        return Ok(mask);
    }

    let initial = if components[0].op == 2 { 1.0f32 } else { 0.0f32 };
    if initial != 0.0 {
        mask.fill(initial);
    }

    const SAMPLES: usize = 4;
    let sample_offsets = [0.125, 0.375, 0.625, 0.875];
    let inv_samples = 1.0 / ((SAMPLES * SAMPLES) as f32);
    let mut crossings: Vec<(f64, i32)> = Vec::new();
    let mut cov_row = vec![0.0f32; w];

    for comp in &components {
        let inside = |winding: i32| match comp.fill_rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        };
        let y_start = (comp.min_y.floor() as i64 - bounds[1]).clamp(0, h as i64) as usize;
        let y_end = (comp.max_y.ceil() as i64 - bounds[1]).clamp(0, h as i64) as usize;

        if comp.op == 3 {
            for py in 0..y_start {
                if py % 64 == 0 {
                    check_cancelled(cancelled)?;
                }
                let row_offset = py * w;
                mask[row_offset..row_offset + w].fill(0.0);
            }
            for py in y_end..h {
                if py % 64 == 0 {
                    check_cancelled(cancelled)?;
                }
                let row_offset = py * w;
                mask[row_offset..row_offset + w].fill(0.0);
            }
        }

        for py in y_start..y_end {
            if (py - y_start).is_multiple_of(16) {
                check_cancelled(cancelled)?;
            }
            cov_row.fill(0.0);
            let doc_y_base = (bounds[1] + py as i64) as f64;
            for &sy in &sample_offsets {
                let scan_y = doc_y_base + sy;
                crossings.clear();
                for poly in &comp.contours {
                    for i in 0..poly.len() {
                        let a = poly[i];
                        let b = poly[(i + 1) % poly.len()];
                        if a[1] <= scan_y && b[1] > scan_y {
                            let t = (scan_y - a[1]) / (b[1] - a[1]);
                            crossings.push((a[0] + (b[0] - a[0]) * t, 1));
                        } else if b[1] <= scan_y && a[1] > scan_y {
                            let t = (scan_y - b[1]) / (a[1] - b[1]);
                            crossings.push((b[0] + (a[0] - b[0]) * t, -1));
                        }
                    }
                }
                crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut winding = 0i32;
                let mut span_start = 0.0f64;
                for &(x, dir) in &crossings {
                    let prev_inside = inside(winding);
                    winding += dir;
                    let now_inside = inside(winding);
                    if !prev_inside && now_inside {
                        span_start = x;
                    } else if prev_inside && !now_inside {
                        let x0 = span_start - bounds[0] as f64;
                        let x1 = x - bounds[0] as f64;
                        let px_start = (x0.floor() as i64).clamp(0, w as i64) as usize;
                        let px_end = (x1.ceil() as i64).clamp(0, w as i64) as usize;
                        for (px, cov) in cov_row.iter_mut().enumerate().take(px_end).skip(px_start) {
                            for &sx in &sample_offsets {
                                let sample_x = px as f64 + sx;
                                if sample_x >= x0 && sample_x < x1 {
                                    *cov += inv_samples;
                                }
                            }
                        }
                    }
                }
            }
            let row_offset = py * w;
            for px in 0..w {
                let c = cov_row[px].clamp(0.0, 1.0);
                let dst = &mut mask[row_offset + px];
                *dst = match comp.op {
                    2 => (*dst * (1.0 - c)).clamp(0.0, 1.0),
                    3 => (*dst * c).clamp(0.0, 1.0),
                    0 => (*dst + c - 2.0 * (*dst) * c).clamp(0.0, 1.0),
                    _ => (*dst + c - (*dst) * c).clamp(0.0, 1.0),
                };
            }
        }
    }

    if vmask.inverted {
        for v in &mut mask {
            *v = 1.0 - *v;
        }
    }
    Ok(mask)
}

fn flatten_psd_subpath(sp: &PsdSubpath, cw: f64, ch: f64) -> Vec<[f64; 2]> {
    let mut pts = Vec::new();
    let count = sp.knots.len();
    let segs = if sp.closed { count } else { count.saturating_sub(1) };
    for i in 0..segs {
        let a = sp.knots[i];
        let b = sp.knots[(i + 1) % count];
        let p0 = [a.anchor.0 * cw, a.anchor.1 * ch];
        let p1 = [a.post.0 * cw, a.post.1 * ch];
        let p2 = [b.pre.0 * cw, b.pre.1 * ch];
        let p3 = [b.anchor.0 * cw, b.anchor.1 * ch];
        if i == 0 {
            pts.push(p0);
        }
        flatten_cubic(p0, p1, p2, p3, 0, &mut pts);
    }
    pts
}

fn flatten_cubic(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    depth: u32,
    out: &mut Vec<[f64; 2]>,
) {
    let d1 = point_line_dist(p1, p0, p3);
    let d2 = point_line_dist(p2, p0, p3);
    if d1.max(d2) <= 0.25 || depth >= 10 {
        out.push(p3);
        return;
    }
    let mid = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
    let p01 = mid(p0, p1);
    let p12 = mid(p1, p2);
    let p23 = mid(p2, p3);
    let p012 = mid(p01, p12);
    let p123 = mid(p12, p23);
    let p0123 = mid(p012, p123);
    flatten_cubic(p0, p01, p012, p0123, depth + 1, out);
    flatten_cubic(p0123, p123, p23, p3, depth + 1, out);
}

fn point_line_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len = dx.hypot(dy);
    if len < 1e-6 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / len
}

#[allow(clippy::too_many_arguments)]
pub fn apply_mask_density_and_feather(
    samples: &mut [f32],
    width: usize,
    height: usize,
    default_fill: f32,
    density: f32,
    feather_px: f64,
    budget_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<(), PsdImportError> {
    if feather_px > 0.05 && width > 0 && height > 0 {
        gaussian_blur_f32(
            samples,
            width,
            height,
            default_fill,
            feather_px,
            budget_bytes,
            cancelled,
        )?;
    }
    if (density - 1.0).abs() > 1e-4 {
        let d = density.clamp(0.0, 1.0);
        for v in samples.iter_mut() {
            *v = (1.0 - d) + (*v) * d;
        }
    }
    Ok(())
}

fn gaussian_blur_f32(
    samples: &mut [f32],
    width: usize,
    height: usize,
    border: f32,
    sigma: f64,
    budget_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<(), PsdImportError> {
    let clamped_sigma = sigma.clamp(0.1, 250.0);
    let radius = (clamped_sigma * 3.0).ceil() as usize;
    if radius == 0 {
        return Ok(());
    }
    let mut kernel = Vec::with_capacity(radius * 2 + 1);
    let mut sum = 0.0f64;
    let denom = 2.0 * clamped_sigma * clamped_sigma;
    for i in -(radius as isize)..=(radius as isize) {
        let w = (-((i * i) as f64) / denom).exp();
        kernel.push(w as f32);
        sum += w;
    }
    let inv = (1.0 / sum) as f32;
    for w in &mut kernel {
        *w *= inv;
    }

    let total = width.checked_mul(height).ok_or(PsdImportError::MemoryLimitExceeded {
        estimated_bytes: u64::MAX,
        budget_bytes,
    })?;
    let mut tmp = try_alloc_zeroed::<f32>(total, budget_bytes)?;

    for y in 0..height {
        if y % 16 == 0 {
            check_cancelled(cancelled)?;
        }
        let row = &samples[y * width..(y + 1) * width];
        let dst = &mut tmp[y * width..(y + 1) * width];
        for (x, slot) in dst.iter_mut().enumerate().take(width) {
            let mut acc = 0.0f32;
            for (ki, &kw) in kernel.iter().enumerate() {
                let sx = x as isize + ki as isize - radius as isize;
                let val = if sx < 0 || sx >= width as isize {
                    border
                } else {
                    row[sx as usize]
                };
                acc += val * kw;
            }
            *slot = acc.clamp(0.0, 1.0);
        }
    }
    for y in 0..height {
        if y % 16 == 0 {
            check_cancelled(cancelled)?;
        }
        for x in 0..width {
            let mut acc = 0.0f32;
            for (ki, &kw) in kernel.iter().enumerate() {
                let sy = y as isize + ki as isize - radius as isize;
                let val = if sy < 0 || sy >= height as isize {
                    border
                } else {
                    tmp[sy as usize * width + x]
                };
                acc += val * kw;
            }
            samples[y * width + x] = acc.clamp(0.0, 1.0);
        }
    }
    Ok(())
}
