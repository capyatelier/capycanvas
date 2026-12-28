use crate::dom::{NodeKind, ResolvedNode, ViewRect};
use crate::style::{LengthAxis, UnitContext};
use kurbo::{CubicBez, ParamCurve, ParamCurveArclen, Point, Shape, SvgArc, Vec2};
use layer_core::authored::Affine64;
use layer_core::authored::vector::{
    Anchor, AnchorKind, FillRule, LiveShape, PathGeometry, Segment, ShapeKind, Subpath,
};
use layer_core::package::vector_records::MAX_PATH_ANCHORS;

const ARC_KAPPA: f64 = 0.552_284_749_830_793_4;
const EPS: f64 = 1e-6;

#[derive(Clone, Copy, Debug)]
pub struct MarkerVertex {
    pub point: [f64; 2],
    pub angle_rad: f64,
    pub kind: MarkerPos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerPos {
    Start,
    Mid,
    End,
}

pub fn cubic(segment: &Segment) -> CubicBez {
    let [a, b, c, d] = [segment.from, segment.control[0], segment.control[1], segment.to].map(|[x, y]| Point::new(x, y));
    CubicBez::new(a, b, c, d)
}

pub fn united(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

pub fn object_box(geometry: &PathGeometry) -> [f64; 4] {
    geometry
        .segments()
        .map(|part| {
            let area = cubic(&part).bounding_box();
            [area.x0, area.y0, area.x1, area.y1]
        })
        .reduce(united)
        .unwrap_or_else(|| geometry.hull())
}

pub fn build_shape_geometry(node: &ResolvedNode) -> Option<(PathGeometry, Option<LiveShape>)> {
    let opt_len = |k: &str, axis: LengthAxis| -> Option<f64> { node.length_attr(k, axis) };
    let attr_len = |k: &str, axis: LengthAxis| -> f64 { opt_len(k, axis).unwrap_or(0.0) };

    match node.kind {
        NodeKind::Path => {
            let d = node.attrs.get("d")?;
            let geom = parse_path_d(d)?;
            Some((geom, None))
        }
        NodeKind::Rect => {
            let x = attr_len("x", LengthAxis::X);
            let y = attr_len("y", LengthAxis::Y);
            let w = opt_len("width", LengthAxis::X)?;
            let h = opt_len("height", LengthAxis::Y)?;
            if !(w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()) {
                return None;
            }
            let rx_opt = opt_len("rx", LengthAxis::X).filter(|v| *v >= 0.0);
            let ry_opt = opt_len("ry", LengthAxis::Y).filter(|v| *v >= 0.0);
            let (rx, ry) = match (rx_opt, ry_opt) {
                (Some(a), Some(b)) => (a.min(w * 0.5), b.min(h * 0.5)),
                (Some(a), None) => (a.min(w * 0.5), a.min(h * 0.5)),
                (None, Some(b)) => (b.min(w * 0.5), b.min(h * 0.5)),
                (None, None) => (0.0, 0.0),
            };
            if (rx - ry).abs() < 1e-4 {
                let r = if rx <= 1e-6 { 0.0 } else { rx };
                let live = LiveShape {
                    kind: ShapeKind::Rectangle { radii: [r; 4] },
                    center: [x + w * 0.5, y + h * 0.5],
                    size: [w, h],
                    rotation: 0.0,
                };
                return Some((live.geometry().ok()?, Some(live)));
            }
            let geom = unequal_rounded_rect_geometry(x, y, w, h, rx, ry)?;
            Some((geom, None))
        }
        NodeKind::Circle => {
            let cx = attr_len("cx", LengthAxis::X);
            let cy = attr_len("cy", LengthAxis::Y);
            let r = opt_len("r", LengthAxis::Other)?;
            if !(r > 0.0 && r.is_finite()) {
                return None;
            }
            let live = LiveShape {
                kind: ShapeKind::Ellipse,
                center: [cx, cy],
                size: [r * 2.0, r * 2.0],
                rotation: 0.0,
            };
            Some((live.geometry().ok()?, Some(live)))
        }
        NodeKind::Ellipse => {
            let cx = attr_len("cx", LengthAxis::X);
            let cy = attr_len("cy", LengthAxis::Y);
            let rx = opt_len("rx", LengthAxis::X)?;
            let ry = opt_len("ry", LengthAxis::Y)?;
            if !(rx > 0.0 && ry > 0.0 && rx.is_finite() && ry.is_finite()) {
                return None;
            }
            let live = LiveShape {
                kind: ShapeKind::Ellipse,
                center: [cx, cy],
                size: [rx * 2.0, ry * 2.0],
                rotation: 0.0,
            };
            Some((live.geometry().ok()?, Some(live)))
        }
        NodeKind::Line => {
            let x1 = attr_len("x1", LengthAxis::X);
            let y1 = attr_len("y1", LengthAxis::Y);
            let x2 = attr_len("x2", LengthAxis::X);
            let y2 = attr_len("y2", LengthAxis::Y);
            let sp = Subpath::new(&[Anchor::corner([x1, y1]), Anchor::corner([x2, y2])], false);
            Some((PathGeometry::new(vec![sp]).ok()?, None))
        }
        NodeKind::Polyline | NodeKind::Polygon => {
            let raw = node.attrs.get("points")?;
            let pts: Vec<[f64; 2]> = svgtypes::PointsParser::from(raw.as_str())
                .filter(|&(x, y)| x.is_finite() && y.is_finite())
                .map(|(x, y)| [x, y])
                .take(MAX_PATH_ANCHORS)
                .collect();
            if pts.len() < 2 {
                return None;
            }
            let anchors: Vec<Anchor> = pts.into_iter().map(Anchor::corner).collect();
            let closed = node.kind == NodeKind::Polygon;
            Some((PathGeometry::new(vec![Subpath::new(&anchors, closed)]).ok()?, None))
        }
        _ => None,
    }
}

pub fn view_rect_geometry(rect: ViewRect, tx: Affine64) -> Option<PathGeometry> {
    if !(rect.width > 0.0
        && rect.height > 0.0
        && rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite())
    {
        return None;
    }
    let live = LiveShape {
        kind: ShapeKind::Rectangle { radii: [0.0; 4] },
        center: [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5],
        size: [rect.width, rect.height],
        rotation: 0.0,
    };
    let local = live.geometry().ok()?;
    local.transformed(|p| tx.map(p)).ok()
}

fn unequal_rounded_rect_geometry(
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    rx: f64,
    ry: f64,
) -> Option<PathGeometry> {
    if !(w > 0.0 && h > 0.0 && x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) {
        return None;
    }
    let kx = rx * ARC_KAPPA;
    let ky = ry * ARC_KAPPA;
    let mut anchors: Vec<Anchor> = Vec::with_capacity(8);
    let mut push = |pt: [f64; 2], ih: [f64; 2], oh: [f64; 2]| {
        if let Some(last) = anchors.last_mut() {
            let lp = last.point();
            if (lp[0] - pt[0]).hypot(lp[1] - pt[1]) < 1e-5 {
                *last = Anchor::new(lp, last.in_handle(), oh, AnchorKind::SMOOTH);
                return;
            }
        }
        anchors.push(Anchor::new(pt, ih, oh, AnchorKind::SMOOTH));
    };
    push([x + rx, y], [-kx, 0.0], [0.0, 0.0]);
    push([x + w - rx, y], [0.0, 0.0], [kx, 0.0]);
    push([x + w, y + ry], [0.0, -ky], [0.0, 0.0]);
    push([x + w, y + h - ry], [0.0, 0.0], [0.0, ky]);
    push([x + w - rx, y + h], [kx, 0.0], [0.0, 0.0]);
    push([x + rx, y + h], [0.0, 0.0], [-kx, 0.0]);
    push([x, y + h - ry], [0.0, ky], [0.0, 0.0]);
    push([x, y + ry], [0.0, 0.0], [0.0, -ky]);
    if anchors.len() > 1 {
        let first = anchors[0];
        let last = *anchors.last().unwrap();
        if (first.point()[0] - last.point()[0]).hypot(first.point()[1] - last.point()[1]) < 1e-5 {
            anchors[0] = Anchor::new(first.point(), last.in_handle(), first.out_handle(), AnchorKind::SMOOTH);
            anchors.pop();
        }
    }
    PathGeometry::new(vec![Subpath::new(&anchors, true)]).ok()
}

#[derive(Clone, Copy)]
struct BuildAnchor {
    pt: [f64; 2],
    in_h: [f64; 2],
    out_h: [f64; 2],
    kind: AnchorKind,
}

impl BuildAnchor {
    fn corner(pt: [f64; 2]) -> Self {
        Self {
            pt,
            in_h: [0.0; 2],
            out_h: [0.0; 2],
            kind: AnchorKind::CORNER,
        }
    }

    fn into_anchor(self) -> Anchor {
        Anchor::new(self.pt, self.in_h, self.out_h, self.kind)
    }
}

pub fn parse_path_d(d: &str) -> Option<PathGeometry> {
    let mut subpaths: Vec<Subpath> = Vec::new();
    let mut cur: Vec<BuildAnchor> = Vec::new();
    let mut total_anchors = 0usize;
    let mut pen = [0.0f64; 2];
    let mut start = [0.0f64; 2];
    let mut last_cubic_ctrl: Option<[f64; 2]> = None;
    let mut last_quad_ctrl: Option<[f64; 2]> = None;

    let flush = |cur: &mut Vec<BuildAnchor>, closed: bool, subpaths: &mut Vec<Subpath>, total: &mut usize| -> bool {
        if cur.is_empty() {
            return true;
        }
        if closed && cur.len() > 1 {
            let first = cur[0];
            let last = *cur.last().unwrap();
            if (first.pt[0] - last.pt[0]).hypot(first.pt[1] - last.pt[1]) < 1e-4 {
                cur[0].in_h = last.in_h;
                cur.pop();
            }
        }
        if *total + cur.len() > MAX_PATH_ANCHORS {
            cur.clear();
            return false;
        }
        *total += cur.len();
        let anchors: Vec<Anchor> = cur.drain(..).map(BuildAnchor::into_anchor).collect();
        subpaths.push(Subpath::new(&anchors, closed));
        true
    };

    let push_cubic = |cur: &mut Vec<BuildAnchor>, pen: &mut [f64; 2], c1: [f64; 2], c2: [f64; 2], to: [f64; 2]| {
        if cur.is_empty() {
            cur.push(BuildAnchor::corner(*pen));
        }
        if let Some(last) = cur.last_mut() {
            last.out_h = [c1[0] - last.pt[0], c1[1] - last.pt[1]];
        }
        cur.push(BuildAnchor {
            pt: to,
            in_h: [c2[0] - to[0], c2[1] - to[1]],
            out_h: [0.0; 2],
            kind: AnchorKind::CORNER,
        });
        *pen = to;
    };

    for seg in svgtypes::PathParser::from(d) {
        let Ok(seg) = seg else { break };
        if total_anchors + cur.len() >= MAX_PATH_ANCHORS {
            break;
        }
        match seg {
            svgtypes::PathSegment::MoveTo { abs, x, y } => {
                if !flush(&mut cur, false, &mut subpaths, &mut total_anchors) {
                    break;
                }
                let pt = if abs { [x, y] } else { [pen[0] + x, pen[1] + y] };
                if !pt[0].is_finite() || !pt[1].is_finite() {
                    break;
                }
                pen = pt;
                start = pt;
                cur.push(BuildAnchor::corner(pt));
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            svgtypes::PathSegment::LineTo { abs, x, y } => {
                let pt = if abs { [x, y] } else { [pen[0] + x, pen[1] + y] };
                if !pt[0].is_finite() || !pt[1].is_finite() {
                    break;
                }
                if cur.is_empty() {
                    cur.push(BuildAnchor::corner(pen));
                }
                cur.push(BuildAnchor::corner(pt));
                pen = pt;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            svgtypes::PathSegment::HorizontalLineTo { abs, x } => {
                let pt = if abs { [x, pen[1]] } else { [pen[0] + x, pen[1]] };
                if !pt[0].is_finite() {
                    break;
                }
                if cur.is_empty() {
                    cur.push(BuildAnchor::corner(pen));
                }
                cur.push(BuildAnchor::corner(pt));
                pen = pt;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            svgtypes::PathSegment::VerticalLineTo { abs, y } => {
                let pt = if abs { [pen[0], y] } else { [pen[0], pen[1] + y] };
                if !pt[1].is_finite() {
                    break;
                }
                if cur.is_empty() {
                    cur.push(BuildAnchor::corner(pen));
                }
                cur.push(BuildAnchor::corner(pt));
                pen = pt;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            svgtypes::PathSegment::CurveTo { abs, x1, y1, x2, y2, x, y } => {
                let c1 = if abs { [x1, y1] } else { [pen[0] + x1, pen[1] + y1] };
                let c2 = if abs { [x2, y2] } else { [pen[0] + x2, pen[1] + y2] };
                let to = if abs { [x, y] } else { [pen[0] + x, pen[1] + y] };
                if ![c1[0], c1[1], c2[0], c2[1], to[0], to[1]].iter().all(|v| v.is_finite()) {
                    break;
                }
                push_cubic(&mut cur, &mut pen, c1, c2, to);
                last_cubic_ctrl = Some(c2);
                last_quad_ctrl = None;
            }
            svgtypes::PathSegment::SmoothCurveTo { abs, x2, y2, x, y } => {
                let c1 = match last_cubic_ctrl {
                    Some(prev) => [2.0 * pen[0] - prev[0], 2.0 * pen[1] - prev[1]],
                    None => pen,
                };
                let c2 = if abs { [x2, y2] } else { [pen[0] + x2, pen[1] + y2] };
                let to = if abs { [x, y] } else { [pen[0] + x, pen[1] + y] };
                if ![c1[0], c1[1], c2[0], c2[1], to[0], to[1]].iter().all(|v| v.is_finite()) {
                    break;
                }
                push_cubic(&mut cur, &mut pen, c1, c2, to);
                last_cubic_ctrl = Some(c2);
                last_quad_ctrl = None;
            }
            svgtypes::PathSegment::Quadratic { abs, x1, y1, x, y } => {
                let q = if abs { [x1, y1] } else { [pen[0] + x1, pen[1] + y1] };
                let to = if abs { [x, y] } else { [pen[0] + x, pen[1] + y] };
                if ![q[0], q[1], to[0], to[1]].iter().all(|v| v.is_finite()) {
                    break;
                }
                let c1 = [pen[0] + (q[0] - pen[0]) * (2.0 / 3.0), pen[1] + (q[1] - pen[1]) * (2.0 / 3.0)];
                let c2 = [to[0] + (q[0] - to[0]) * (2.0 / 3.0), to[1] + (q[1] - to[1]) * (2.0 / 3.0)];
                push_cubic(&mut cur, &mut pen, c1, c2, to);
                last_quad_ctrl = Some(q);
                last_cubic_ctrl = None;
            }
            svgtypes::PathSegment::SmoothQuadratic { abs, x, y } => {
                let q = match last_quad_ctrl {
                    Some(prev) => [2.0 * pen[0] - prev[0], 2.0 * pen[1] - prev[1]],
                    None => pen,
                };
                let to = if abs { [x, y] } else { [pen[0] + x, pen[1] + y] };
                if ![q[0], q[1], to[0], to[1]].iter().all(|v| v.is_finite()) {
                    break;
                }
                let c1 = [pen[0] + (q[0] - pen[0]) * (2.0 / 3.0), pen[1] + (q[1] - pen[1]) * (2.0 / 3.0)];
                let c2 = [to[0] + (q[0] - to[0]) * (2.0 / 3.0), to[1] + (q[1] - to[1]) * (2.0 / 3.0)];
                push_cubic(&mut cur, &mut pen, c1, c2, to);
                last_quad_ctrl = Some(q);
                last_cubic_ctrl = None;
            }
            svgtypes::PathSegment::EllipticalArc {
                abs,
                rx,
                ry,
                x_axis_rotation,
                large_arc,
                sweep,
                x,
                y,
            } => {
                let to = if abs { [x, y] } else { [pen[0] + x, pen[1] + y] };
                if ![rx, ry, x_axis_rotation, to[0], to[1]].iter().all(|v| v.is_finite()) {
                    break;
                }
                if (to[0] - pen[0]).hypot(to[1] - pen[1]) < 1e-7 {
                    pen = to;
                } else if rx.abs() < 1e-7 || ry.abs() < 1e-7 {
                    if cur.is_empty() {
                        cur.push(BuildAnchor::corner(pen));
                    }
                    cur.push(BuildAnchor::corner(to));
                    pen = to;
                } else {
                    let svg_arc = SvgArc {
                        from: Point::new(pen[0], pen[1]),
                        to: Point::new(to[0], to[1]),
                        radii: Vec2::new(rx.abs(), ry.abs()),
                        x_rotation: x_axis_rotation.to_radians(),
                        large_arc,
                        sweep,
                    };
                    if let Some(arc) = kurbo::Arc::from_svg_arc(&svg_arc) {
                        arc.to_cubic_beziers(0.1, |p1, p2, p3| {
                            push_cubic(&mut cur, &mut pen, [p1.x, p1.y], [p2.x, p2.y], [p3.x, p3.y]);
                        });
                    } else {
                        if cur.is_empty() {
                            cur.push(BuildAnchor::corner(pen));
                        }
                        cur.push(BuildAnchor::corner(to));
                        pen = to;
                    }
                }
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            svgtypes::PathSegment::ClosePath { .. } => {
                if !flush(&mut cur, true, &mut subpaths, &mut total_anchors) {
                    break;
                }
                pen = start;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
        }
    }
    let _ = flush(&mut cur, false, &mut subpaths, &mut total_anchors);
    if subpaths.is_empty() {
        return None;
    }
    PathGeometry::new(subpaths).ok()
}

pub fn parse_dasharray(raw: &str, units: UnitContext) -> Option<Vec<f64>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    let mut vals = Vec::new();
    for tok in trimmed.split(|c: char| c == ',' || c.is_ascii_whitespace()) {
        if tok.is_empty() {
            continue;
        }
        let len = units.resolve_length(tok, LengthAxis::Other)?;
        if !len.is_finite() || len < 0.0 {
            return None;
        }
        vals.push(len);
    }
    if vals.is_empty() || vals.iter().all(|&v| v == 0.0) {
        return None;
    }
    if vals.len() % 2 == 1 {
        let copy = vals.clone();
        vals.extend(copy);
    }
    Some(vals)
}

pub fn dash_geometry(geom: &PathGeometry, dashes: &[f64], offset: f64) -> Option<PathGeometry> {
    let period: f64 = dashes.iter().sum();
    if !(period > 1e-6 && period.is_finite()) {
        return Some(geom.clone());
    }
    let norm_offset = ((offset % period) + period) % period;
    let mut out_subpaths: Vec<Subpath> = Vec::new();
    let mut total_anchors = 0usize;

    for subpath in geom.subpaths() {
        if subpath.segment_count() == 0 {
            continue;
        }
        let mut dash_idx = 0usize;
        let mut rem = norm_offset;
        while rem >= dashes[dash_idx] {
            rem -= dashes[dash_idx];
            dash_idx = (dash_idx + 1) % dashes.len();
        }
        let mut dash_left = dashes[dash_idx] - rem;
        let mut is_on = dash_idx % 2 == 0;
        let mut cur_anchors: Vec<BuildAnchor> = Vec::new();

        let emit_piece = |anchors: &mut Vec<BuildAnchor>, out: &mut Vec<Subpath>, total: &mut usize| {
            if anchors.len() >= 2 && *total + anchors.len() <= MAX_PATH_ANCHORS {
                *total += anchors.len();
                let built: Vec<Anchor> = anchors.drain(..).map(BuildAnchor::into_anchor).collect();
                out.push(Subpath::new(&built, false));
            } else {
                anchors.clear();
            }
        };

        for seg in subpath.segments() {
            if total_anchors >= MAX_PATH_ANCHORS {
                break;
            }
            let cb = cubic(&seg);
            let mut seg_rem = cb;
            let mut seg_len = seg_rem.arclen(0.05);
            let mut guard = 0usize;
            while seg_len > 1e-6 && guard < 4096 {
                guard += 1;
                if dash_left <= 1e-6 {
                    if is_on {
                        emit_piece(&mut cur_anchors, &mut out_subpaths, &mut total_anchors);
                    }
                    dash_idx = (dash_idx + 1) % dashes.len();
                    dash_left = dashes[dash_idx];
                    is_on = dash_idx % 2 == 0;
                    continue;
                }
                if dash_left >= seg_len - 1e-6 {
                    if is_on {
                        append_cubic(&mut cur_anchors, seg_rem);
                    }
                    dash_left -= seg_len;
                    break;
                }
                let t = param_at_arclen(seg_rem, dash_left, seg_len);
                let first = seg_rem.subsegment(0.0..t);
                let rest = seg_rem.subsegment(t..1.0);
                if is_on {
                    append_cubic(&mut cur_anchors, first);
                    emit_piece(&mut cur_anchors, &mut out_subpaths, &mut total_anchors);
                }
                seg_rem = rest;
                seg_len = seg_rem.arclen(0.05);
                dash_idx = (dash_idx + 1) % dashes.len();
                dash_left = dashes[dash_idx];
                is_on = dash_idx % 2 == 0;
            }
        }
        emit_piece(&mut cur_anchors, &mut out_subpaths, &mut total_anchors);
    }

    if out_subpaths.is_empty() {
        return None;
    }
    PathGeometry::new(out_subpaths).ok()
}

fn append_cubic(cur: &mut Vec<BuildAnchor>, cb: CubicBez) {
    let p0 = [cb.p0.x, cb.p0.y];
    let p1 = [cb.p1.x, cb.p1.y];
    let p2 = [cb.p2.x, cb.p2.y];
    let p3 = [cb.p3.x, cb.p3.y];
    if cur.is_empty() {
        cur.push(BuildAnchor::corner(p0));
    }
    if let Some(last) = cur.last_mut() {
        last.out_h = [p1[0] - last.pt[0], p1[1] - last.pt[1]];
    }
    cur.push(BuildAnchor {
        pt: p3,
        in_h: [p2[0] - p3[0], p2[1] - p3[1]],
        out_h: [0.0; 2],
        kind: AnchorKind::CORNER,
    });
}

fn param_at_arclen(cb: CubicBez, target: f64, total: f64) -> f64 {
    if target <= 0.0 {
        return 0.0;
    }
    if target >= total {
        return 1.0;
    }
    let mut lo = 0.0f64;
    let mut hi = 1.0f64;
    for _ in 0..16 {
        let mid = 0.5 * (lo + hi);
        let len = cb.subsegment(0.0..mid).arclen(0.05);
        if len < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

pub fn extract_marker_vertices(geom: &PathGeometry) -> Vec<MarkerVertex> {
    let mut out = Vec::new();
    for subpath in geom.subpaths() {
        let count = subpath.segment_count();
        if count == 0 {
            continue;
        }
        let segs: Vec<_> = subpath.segments().collect();
        let seg_start_tan = |i: usize| -> Option<[f64; 2]> {
            let s = segs[i];
            for p in [s.control[0], s.control[1], s.to] {
                let d = [p[0] - s.from[0], p[1] - s.from[1]];
                let l = d[0].hypot(d[1]);
                if l > EPS {
                    return Some([d[0] / l, d[1] / l]);
                }
            }
            None
        };
        let seg_end_tan = |i: usize| -> Option<[f64; 2]> {
            let s = segs[i];
            for p in [s.control[1], s.control[0], s.from] {
                let d = [s.to[0] - p[0], s.to[1] - p[1]];
                let l = d[0].hypot(d[1]);
                if l > EPS {
                    return Some([d[0] / l, d[1] / l]);
                }
            }
            None
        };
        let bisect = |a: Option<[f64; 2]>, b: Option<[f64; 2]>| -> f64 {
            match (a, b) {
                (Some(u), Some(v)) => {
                    let s = [u[0] + v[0], u[1] + v[1]];
                    if s[0].hypot(s[1]) > EPS {
                        s[1].atan2(s[0])
                    } else {
                        u[1].atan2(u[0])
                    }
                }
                (Some(u), None) | (None, Some(u)) => u[1].atan2(u[0]),
                (None, None) => 0.0,
            }
        };

        let start_tan = seg_start_tan(0);
        let end_tan = seg_end_tan(count - 1);
        let start_angle = if subpath.closed {
            bisect(end_tan, start_tan)
        } else {
            bisect(None, start_tan)
        };
        out.push(MarkerVertex {
            point: segs[0].from,
            angle_rad: start_angle,
            kind: MarkerPos::Start,
        });
        for (i, seg) in segs.iter().enumerate().skip(1) {
            let angle = bisect(seg_end_tan(i - 1), seg_start_tan(i));
            out.push(MarkerVertex {
                point: seg.from,
                angle_rad: angle,
                kind: MarkerPos::Mid,
            });
        }
        let end_angle = if subpath.closed {
            bisect(end_tan, start_tan)
        } else {
            bisect(end_tan, None)
        };
        out.push(MarkerVertex {
            point: segs[count - 1].to,
            angle_rad: end_angle,
            kind: MarkerPos::End,
        });
    }
    out
}

pub fn close_geometry_for_clip(geom: &PathGeometry) -> Option<PathGeometry> {
    let subpaths: Vec<Subpath> = geom
        .subpaths()
        .iter()
        .filter(|s| s.len() >= 3)
        .map(|s| Subpath::new(&s.to_vec(), true))
        .collect();
    if subpaths.is_empty() {
        return None;
    }
    PathGeometry::new(subpaths).ok()
}

pub fn merge_clip_geometries(parts: Vec<(PathGeometry, FillRule)>) -> Option<(PathGeometry, FillRule)> {
    if parts.is_empty() {
        return None;
    }
    let mut subpaths = Vec::new();
    let mut total = 0usize;
    let mut rule = parts[0].1;
    for (geom, r) in parts {
        if r == FillRule::EvenOdd {
            rule = FillRule::EvenOdd;
        }
        for sp in geom.subpaths() {
            if sp.len() >= 3 && total + sp.len() <= MAX_PATH_ANCHORS {
                total += sp.len();
                subpaths.push(Subpath::new(&sp.to_vec(), true));
            }
        }
    }
    if subpaths.is_empty() {
        return None;
    }
    PathGeometry::new(subpaths).ok().map(|g| (g, rule))
}
