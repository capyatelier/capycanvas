use layer_core::authored::vector::{Anchor, AnchorKind, LiveShape, PathGeometry, ShapeKind, Subpath};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnappedShapeKind {
    Line,
    Arc,
    Ellipse,
    Circle,
    Rectangle,
    Square,
    Triangle,
    Polygon(u32),
    Polyline,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SnappedCandidate {
    pub kind: SnappedShapeKind,
    pub geometry: PathGeometry,
    pub shape: Option<LiveShape>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SnappedShapeSet {
    pub candidates: Vec<SnappedCandidate>,
    pub chosen: usize,
}

impl SnappedShapeSet {
    pub fn current(&self) -> &SnappedCandidate {
        &self.candidates[self.chosen]
    }
}

const MAX_FIT_RMS: f64 = 0.13;
const LEVEL_SNAP_RAD: f64 = 5.0 * PI / 180.0;

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] { [a[0] - b[0], a[1] - b[1]] }
fn add(a: [f64; 2], b: [f64; 2]) -> [f64; 2] { [a[0] + b[0], a[1] + b[1]] }
fn scale(a: [f64; 2], s: f64) -> [f64; 2] { [a[0] * s, a[1] * s] }
fn dot(a: [f64; 2], b: [f64; 2]) -> f64 { a[0] * b[0] + a[1] * b[1] }
fn cross(a: [f64; 2], b: [f64; 2]) -> f64 { a[0] * b[1] - a[1] * b[0] }
fn len(v: [f64; 2]) -> f64 { v[0].hypot(v[1]) }
fn dist(a: [f64; 2], b: [f64; 2]) -> f64 { len(sub(a, b)) }

fn point_to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let ab = sub(b, a);
    let l2 = dot(ab, ab);
    let t = if l2 > 1e-12 { (dot(sub(p, a), ab) / l2).clamp(0., 1.) } else { 0. };
    dist(p, add(a, scale(ab, t)))
}

fn bounds_of(points: &[[f64; 2]]) -> [f64; 4] {
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for p in points {
        b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
    }
    b
}

fn polyline_length(points: &[[f64; 2]], closed: bool) -> f64 {
    let mut total: f64 = points.windows(2).map(|w| dist(w[0], w[1])).sum();
    if closed && points.len() >= 2 {
        total += dist(*points.last().unwrap(), points[0]);
    }
    total
}

fn signed_area(points: &[[f64; 2]]) -> f64 {
    if points.len() < 3 {
        return 0.;
    }
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
        .sum::<f64>()
        * 0.5
}

fn resample(points: &[[f64; 2]], count: usize, closed: bool) -> Vec<[f64; 2]> {
    if points.len() < 2 || count < 2 {
        return points.to_vec();
    }
    let total = polyline_length(points, closed);
    if total <= 1e-9 {
        return vec![points[0]; count];
    }
    let mut out = Vec::with_capacity(count);
    let step = if closed { total / count as f64 } else { total / (count - 1) as f64 };
    let seg_count = if closed { points.len() } else { points.len() - 1 };
    let mut seg = 0usize;
    let mut acc = 0.;
    out.push(points[0]);
    for k in 1..count {
        let target = step * k as f64;
        while seg < seg_count {
            let a = points[seg];
            let b = points[(seg + 1) % points.len()];
            let l = dist(a, b);
            if acc + l >= target || seg + 1 == seg_count {
                let f = if l > 1e-12 { ((target - acc) / l).clamp(0., 1.) } else { 0. };
                out.push(add(a, scale(sub(b, a), f)));
                break;
            }
            acc += l;
            seg += 1;
        }
    }
    out
}

fn rdp_open(points: &[[f64; 2]], epsilon: f64) -> Vec<[f64; 2]> {
    fn recurse(points: &[[f64; 2]], epsilon: f64, out: &mut Vec<[f64; 2]>) {
        if points.len() <= 2 {
            if let Some(&last) = points.last() {
                out.push(last);
            }
            return;
        }
        let (first, last) = (points[0], *points.last().unwrap());
        let best = points[1..points.len() - 1]
            .iter()
            .enumerate()
            .map(|(i, &p)| (i + 1, point_to_segment(p, first, last)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((idx, d)) if d > epsilon => {
                recurse(&points[..=idx], epsilon, out);
                recurse(&points[idx..], epsilon, out);
            }
            _ => out.push(last),
        }
    }
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut out = vec![points[0]];
    recurse(points, epsilon, &mut out);
    out
}

fn rdp_closed(points: &[[f64; 2]], epsilon: f64) -> Vec<[f64; 2]> {
    let n = points.len();
    if n <= 3 {
        return points.to_vec();
    }
    let mut best_pair = (0usize, n / 2);
    let mut best_d = -1.;
    for i in 0..n {
        for j in (i + 1)..n {
            let d = dist(points[i], points[j]);
            if d > best_d {
                best_d = d;
                best_pair = (i, j);
            }
        }
    }
    let (a, b) = best_pair;
    let first_half: Vec<[f64; 2]> = (a..=b).map(|i| points[i]).collect();
    let second_half: Vec<[f64; 2]> = (b..n).chain(0..=a).map(|i| points[i]).collect();
    let mut out = rdp_open(&first_half, epsilon);
    out.pop();
    let mut back = rdp_open(&second_half, epsilon);
    back.pop();
    out.extend(back);
    merge_closed_corners(out, epsilon)
}

fn merge_closed_corners(mut verts: Vec<[f64; 2]>, min_edge: f64) -> Vec<[f64; 2]> {
    loop {
        if verts.len() <= 3 {
            break;
        }
        let n = verts.len();
        let mut remove = None;
        for i in 0..n {
            let prev = verts[(i + n - 1) % n];
            let curr = verts[i];
            let next = verts[(i + 1) % n];
            let e1 = dist(prev, curr);
            let e2 = dist(curr, next);
            if e1 < min_edge * 0.9 || e2 < min_edge * 0.9 {
                remove = Some(i);
                break;
            }
            let u = scale(sub(curr, prev), 1. / e1.max(1e-9));
            let v = scale(sub(next, curr), 1. / e2.max(1e-9));
            if dot(u, v) > 0.92 {
                remove = Some(i);
                break;
            }
        }
        match remove {
            Some(i) => { verts.remove(i); }
            None => break,
        }
    }
    verts
}

fn convex_hull(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    pts.dedup_by(|a, b| dist(*a, *b) < 1e-9);
    if pts.len() <= 2 {
        return pts;
    }
    let mut lower: Vec<[f64; 2]> = Vec::new();
    for p in &pts {
        while lower.len() >= 2 && cross(sub(lower[lower.len() - 1], lower[lower.len() - 2]), sub(*p, lower[lower.len() - 2])) <= 0. {
            lower.pop();
        }
        lower.push(*p);
    }
    let mut upper: Vec<[f64; 2]> = Vec::new();
    for p in pts.iter().rev() {
        while upper.len() >= 2 && cross(sub(upper[upper.len() - 1], upper[upper.len() - 2]), sub(*p, upper[upper.len() - 2])) <= 0. {
            upper.pop();
        }
        upper.push(*p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn rms_to_polygon(samples: &[[f64; 2]], poly: &[[f64; 2]], closed: bool) -> f64 {
    if samples.is_empty() || poly.len() < 2 {
        return f64::INFINITY;
    }
    let segs = if closed { poly.len() } else { poly.len() - 1 };
    let sum: f64 = samples
        .iter()
        .map(|&p| {
            let mut best = f64::INFINITY;
            for i in 0..segs {
                let d = point_to_segment(p, poly[i], poly[(i + 1) % poly.len()]);
                if d < best {
                    best = d;
                }
            }
            best * best
        })
        .sum();
    (sum / samples.len() as f64).sqrt()
}

fn rms_to_geometry(samples: &[[f64; 2]], geometry: &PathGeometry, tolerance: f64) -> f64 {
    let Some(subpath) = geometry.subpaths().first() else { return f64::INFINITY };
    let mut poly = vec![subpath.anchor(0).point()];
    for seg in subpath.segments() {
        seg.flatten(tolerance.max(0.25), |p, _| poly.push(p));
    }
    if subpath.closed && poly.len() > 2 && dist(poly[0], *poly.last().unwrap()) < 1e-6 {
        poly.pop();
    }
    rms_to_polygon(samples, &poly, subpath.closed)
}

fn wrap_pi(mut a: f64) -> f64 {
    while a > PI { a -= TAU; }
    while a <= -PI { a += TAU; }
    a
}

fn arc_rms(samples: &[[f64; 2]], p0: [f64; 2], p1: [f64; 2], phi: f64) -> f64 {
    let d = sub(p1, p0);
    let chord = len(d);
    if chord <= 1e-6 {
        return f64::INFINITY;
    }
    if phi.abs() < 1e-4 {
        let sum: f64 = samples.iter().map(|&p| {
            let e = point_to_segment(p, p0, p1);
            e * e
        }).sum();
        return (sum / samples.len() as f64).sqrt();
    }
    let c = chord * 0.5;
    let mid = scale(add(p0, p1), 0.5);
    let t = scale(d, 1. / chord);
    let n = [-t[1], t[0]];
    let r = c / phi.abs().sin();
    let center = add(mid, scale(n, -c / phi.tan()));
    let v0 = sub(p0, center);
    let a0 = v0[1].atan2(v0[0]);
    let sweep = -2. * phi;
    let mid_a = a0 + sweep * 0.5;
    let half_sweep = sweep.abs() * 0.5;
    let sum: f64 = samples
        .iter()
        .map(|&p| {
            let rel = sub(p, center);
            let ang = rel[1].atan2(rel[0]);
            let e = if wrap_pi(ang - mid_a).abs() <= half_sweep {
                (len(rel) - r).abs()
            } else {
                dist(p, p0).min(dist(p, p1))
            };
            e * e
        })
        .sum();
    (sum / samples.len() as f64).sqrt()
}

fn build_arc_geometry(p0: [f64; 2], p1: [f64; 2], phi: f64) -> Option<PathGeometry> {
    let d = sub(p1, p0);
    let chord = len(d);
    if chord <= 1e-6 || phi.abs() < 1e-3 {
        return None;
    }
    let c = chord * 0.5;
    let mid = scale(add(p0, p1), 0.5);
    let t = scale(d, 1. / chord);
    let n = [-t[1], t[0]];
    let r = c / phi.abs().sin();
    let center = add(mid, scale(n, -c / phi.tan()));
    let v0 = sub(p0, center);
    let a0 = v0[1].atan2(v0[0]);
    let sweep = -2. * phi;
    let segments = (sweep.abs() / FRAC_PI_2).ceil().clamp(1., 4.) as usize;
    let step = sweep / segments as f64;
    let k = (4. / 3.) * (step * 0.25).tan() * r;
    let mut anchors = Vec::with_capacity(segments + 1);
    for i in 0..=segments {
        let a = a0 + step * i as f64;
        let (sa, ca) = a.sin_cos();
        let pt = if i == 0 { p0 } else if i == segments { p1 } else { [center[0] + r * ca, center[1] + r * sa] };
        let h = [-sa * k, ca * k];
        let anchor = if i == 0 {
            Anchor::new(pt, [0., 0.], h, AnchorKind::CORNER)
        } else if i == segments {
            Anchor::new(pt, [-h[0], -h[1]], [0., 0.], AnchorKind::CORNER)
        } else {
            Anchor::new(pt, [-h[0], -h[1]], h, AnchorKind::SMOOTH)
        };
        anchors.push(anchor);
    }
    PathGeometry::new(vec![Subpath::new(&anchors, false)]).ok()
}

fn fit_arc(samples: &[[f64; 2]], p0: [f64; 2], p1: [f64; 2]) -> Option<(f64, f64, PathGeometry)> {
    let max_phi = 0.92 * PI;
    let steps = 48;
    let mut best_phi = 0.;
    let mut best_err = f64::INFINITY;
    for i in 0..=steps {
        let phi = -max_phi + (2. * max_phi) * (i as f64 / steps as f64);
        let e = arc_rms(samples, p0, p1, phi);
        if e < best_err {
            best_err = e;
            best_phi = phi;
        }
    }
    let mut span = 2. * max_phi / steps as f64;
    for _ in 0..16 {
        let left = (best_phi - span).clamp(-max_phi, max_phi);
        let right = (best_phi + span).clamp(-max_phi, max_phi);
        let el = arc_rms(samples, p0, p1, left);
        let er = arc_rms(samples, p0, p1, right);
        if el < best_err {
            best_err = el;
            best_phi = left;
        }
        if er < best_err {
            best_err = er;
            best_phi = right;
        }
        span *= 0.5;
    }
    let geometry = build_arc_geometry(p0, p1, best_phi)?;
    Some((best_phi, best_err, geometry))
}

fn polyline_geometry(vertices: &[[f64; 2]], closed: bool) -> Option<PathGeometry> {
    if vertices.len() < if closed { 3 } else { 2 } {
        return None;
    }
    let anchors: Vec<Anchor> = vertices.iter().map(|&p| Anchor::corner(p)).collect();
    PathGeometry::new(vec![Subpath::new(&anchors, closed)]).ok()
}

fn geometry_length(geometry: &PathGeometry, tolerance: f64) -> f64 {
    let Some(subpath) = geometry.subpaths().first() else { return 0. };
    let mut prev = subpath.anchor(0).point();
    let mut total = 0.;
    for seg in subpath.segments() {
        seg.flatten(tolerance.max(0.25), |p, _| {
            total += dist(prev, p);
            prev = p;
        });
    }
    total
}

fn length_compatible(stroke_len: f64, geometry: &PathGeometry, diag: f64) -> bool {
    let geom_len = geometry_length(geometry, diag * 0.01);
    geom_len > 1e-6 && stroke_len <= geom_len * 1.35 && stroke_len >= geom_len * 0.65
}

fn snap_open(points: &[[f64; 2]], diag: f64, total: f64) -> Option<SnappedShapeSet> {
    let samples = resample(points, 64, false);
    let p0 = *points.first()?;
    let p1 = *points.last()?;
    let chord = dist(p0, p1);
    let line_geom = polyline_geometry(&[p0, p1], false)?;
    let line_rms = if chord > 1e-6 {
        (samples.iter().map(|&p| { let e = point_to_segment(p, p0, p1); e * e }).sum::<f64>() / samples.len() as f64).sqrt() / diag
    } else {
        1.
    };
    let line_max = if chord > 1e-6 {
        samples.iter().map(|&p| point_to_segment(p, p0, p1)).fold(0., f64::max) / chord
    } else {
        1.
    };
    let line_cand = SnappedCandidate { kind: SnappedShapeKind::Line, geometry: line_geom, shape: None };

    let arc = if chord > 0.08 * diag {
        fit_arc(&samples, p0, p1).map(|(phi, err, geom)| (phi, err / diag, SnappedCandidate { kind: SnappedShapeKind::Arc, geometry: geom, shape: None }))
    } else {
        None
    };

    let poly_verts = rdp_open(&samples, (0.055 * diag).max(2.));
    let poly = if (3..=7).contains(&poly_verts.len()) {
        polyline_geometry(&poly_verts, false).map(|geom| {
            let err = rms_to_polygon(&samples, &poly_verts, false) / diag;
            (err, SnappedCandidate { kind: SnappedShapeKind::Polyline, geometry: geom, shape: None })
        })
    } else {
        None
    };

    let arc_err = arc.as_ref().map_or(f64::INFINITY, |a| a.1);
    let poly_err = poly.as_ref().map_or(f64::INFINITY, |p| p.0);

    let mut candidates = Vec::new();
    if line_max <= 0.085 && line_rms <= 0.045 {
        candidates.push(line_cand);
        if let Some((phi, err, cand)) = arc && phi.abs() > 0.06 && err < MAX_FIT_RMS {
            candidates.push(cand);
        }
        if let Some((err, cand)) = poly && err < line_rms * 0.7 && err < MAX_FIT_RMS {
            candidates.push(cand);
        }
    } else if arc_err <= MAX_FIT_RMS && arc_err <= poly_err * 1.15 && arc_err < line_rms * 0.85 {
        let (_, _, arc_cand) = arc.unwrap();
        candidates.push(arc_cand);
        candidates.push(line_cand);
        if let Some((err, cand)) = poly && err < MAX_FIT_RMS {
            candidates.push(cand);
        }
    } else if poly_err <= MAX_FIT_RMS {
        let (_, poly_cand) = poly.unwrap();
        candidates.push(poly_cand);
        if let Some((_, err, arc_cand)) = arc && err <= MAX_FIT_RMS * 1.5 {
            candidates.push(arc_cand);
        }
        candidates.push(line_cand);
    } else if line_rms <= MAX_FIT_RMS {
        candidates.push(line_cand);
        if let Some((_, _, arc_cand)) = arc {
            candidates.push(arc_cand);
        }
    } else {
        return None;
    }

    if candidates.is_empty() || !length_compatible(total, &candidates[0].geometry, diag) {
        return None;
    }

    Some(SnappedShapeSet { candidates, chosen: 0 })
}

fn snap_angle_to_quadrant(angle: f64) -> Option<f64> {
    let snapped = (angle / FRAC_PI_2).round() * FRAC_PI_2;
    (wrap_pi(angle - snapped).abs() <= LEVEL_SNAP_RAD).then_some(snapped)
}

fn fit_ellipse_and_circle(samples: &[[f64; 2]], diag: f64) -> Option<((f64, SnappedCandidate), (f64, SnappedCandidate))> {
    let n = samples.len() as f64;
    let centroid = [
        samples.iter().map(|p| p[0]).sum::<f64>() / n,
        samples.iter().map(|p| p[1]).sum::<f64>() / n,
    ];
    let (mut cxx, mut cxy, mut cyy) = (0., 0., 0.);
    for p in samples {
        let (dx, dy) = (p[0] - centroid[0], p[1] - centroid[1]);
        cxx += dx * dx;
        cxy += dx * dy;
        cyy += dy * dy;
    }
    cxx /= n;
    cxy /= n;
    cyy /= n;
    let mut rot = 0.5 * (2. * cxy).atan2(cxx - cyy);
    let eval_ellipse = |angle: f64| -> Option<(f64, LiveShape, PathGeometry)> {
        let (sin, cos) = angle.sin_cos();
        let (mut umin, mut umax, mut vmin, mut vmax) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        let (mut vu, mut vv) = (0., 0.);
        for p in samples {
            let (dx, dy) = (p[0] - centroid[0], p[1] - centroid[1]);
            let u = dx * cos + dy * sin;
            let v = -dx * sin + dy * cos;
            umin = umin.min(u);
            umax = umax.max(u);
            vmin = vmin.min(v);
            vmax = vmax.max(v);
            vu += u * u;
            vv += v * v;
        }
        let du = 0.5 * (umin + umax);
        let dv = 0.5 * (vmin + vmax);
        let center_box = [centroid[0] + du * cos - dv * sin, centroid[1] + du * sin + dv * cos];
        let size_box = [(umax - umin).max(1.), (vmax - vmin).max(1.)];
        let size_var = [((2. * vu / n).sqrt() * 2.).max(1.), ((2. * vv / n).sqrt() * 2.).max(1.)];
        let s1 = LiveShape { kind: ShapeKind::Ellipse, center: center_box, size: size_box, rotation: angle };
        let g1 = s1.geometry().ok()?;
        let e1 = rms_to_geometry(samples, &g1, diag * 0.005) / diag;
        let s2 = LiveShape { kind: ShapeKind::Ellipse, center: centroid, size: size_var, rotation: angle };
        let g2 = s2.geometry().ok()?;
        let e2 = rms_to_geometry(samples, &g2, diag * 0.005) / diag;
        if e1 <= e2 { Some((e1, s1, g1)) } else { Some((e2, s2, g2)) }
    };
    let mut best = eval_ellipse(rot)?;
    if let Some(level) = snap_angle_to_quadrant(rot)
        && let Some(snapped) = eval_ellipse(level)
        && snapped.0 <= best.0 * 1.12 + 0.004
    {
        rot = level;
        best = snapped;
    }
    let _ = rot;
    let (e_err, e_shape, e_geom) = best;
    let avg_r = samples.iter().map(|&p| dist(p, e_shape.center)).sum::<f64>() / n;
    let diam = (avg_r * 2.).max(1.);
    let c_shape = LiveShape { kind: ShapeKind::Ellipse, center: e_shape.center, size: [diam, diam], rotation: 0. };
    let c_geom = c_shape.geometry().ok()?;
    let c_err = rms_to_geometry(samples, &c_geom, diag * 0.005) / diag;
    Some((
        (e_err, SnappedCandidate { kind: SnappedShapeKind::Ellipse, geometry: e_geom, shape: Some(e_shape) }),
        (c_err, SnappedCandidate { kind: SnappedShapeKind::Circle, geometry: c_geom, shape: Some(c_shape) }),
    ))
}

fn rect_at_angle(samples: &[[f64; 2]], angle: f64, diag: f64) -> Option<(f64, LiveShape, PathGeometry)> {
    let (sin, cos) = angle.sin_cos();
    let (mut umin, mut umax, mut vmin, mut vmax) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for p in samples {
        let u = p[0] * cos + p[1] * sin;
        let v = -p[0] * sin + p[1] * cos;
        umin = umin.min(u);
        umax = umax.max(u);
        vmin = vmin.min(v);
        vmax = vmax.max(v);
    }
    let w = (umax - umin).max(1.);
    let h = (vmax - vmin).max(1.);
    let cu = 0.5 * (umin + umax);
    let cv = 0.5 * (vmin + vmax);
    let center = [cu * cos - cv * sin, cu * sin + cv * cos];
    let shape = LiveShape { kind: ShapeKind::Rectangle { radii: [0.; 4] }, center, size: [w, h], rotation: angle };
    let geom = shape.geometry().ok()?;
    let err = rms_to_geometry(samples, &geom, diag * 0.005) / diag;
    Some((err, shape, geom))
}

fn fit_rect_and_square(samples: &[[f64; 2]], diag: f64) -> Option<((f64, SnappedCandidate), (f64, SnappedCandidate))> {
    let hull = convex_hull(samples);
    let mut angles = vec![0.];
    for i in 0..hull.len() {
        let d = sub(hull[(i + 1) % hull.len()], hull[i]);
        if len(d) > 1e-6 {
            angles.push(d[1].atan2(d[0]));
        }
    }
    let mut best: Option<(f64, LiveShape, PathGeometry)> = None;
    for angle in angles {
        if let Some(cand) = rect_at_angle(samples, angle, diag)
            && best.as_ref().is_none_or(|b| cand.0 < b.0)
        {
            best = Some(cand);
        }
    }
    let mut best = best?;
    if let Some(level) = snap_angle_to_quadrant(best.1.rotation)
        && let Some(snapped) = rect_at_angle(samples, level, diag)
        && snapped.0 <= best.0 * 1.15 + 0.004
    {
        best = snapped;
    }
    let (r_err, r_shape, r_geom) = best;
    let side = 0.5 * (r_shape.size[0] + r_shape.size[1]);
    let s_shape = LiveShape { kind: ShapeKind::Rectangle { radii: [0.; 4] }, center: r_shape.center, size: [side, side], rotation: r_shape.rotation };
    let s_geom = s_shape.geometry().ok()?;
    let s_err = rms_to_geometry(samples, &s_geom, diag * 0.005) / diag;
    Some((
        (r_err, SnappedCandidate { kind: SnappedShapeKind::Rectangle, geometry: r_geom, shape: Some(r_shape) }),
        (s_err, SnappedCandidate { kind: SnappedShapeKind::Square, geometry: s_geom, shape: Some(s_shape) }),
    ))
}

fn fit_regular_polygon(samples: &[[f64; 2]], corners: u32, diag: f64) -> Option<(f64, SnappedCandidate)> {
    let unit_verts: Vec<[f64; 2]> = (0..corners)
        .map(|i| {
            let a = -FRAC_PI_2 + TAU * f64::from(i) / f64::from(corners);
            [0.5 * a.cos(), 0.5 * a.sin()]
        })
        .collect();
    let [ux_min, uy_min, ux_max, uy_max] = bounds_of(&unit_verts);
    let ux_span = (ux_max - ux_min).max(1e-6);
    let uy_span = (uy_max - uy_min).max(1e-6);

    let eval_angle = |angle: f64| -> Option<(f64, LiveShape, PathGeometry)> {
        let (sin, cos) = angle.sin_cos();
        let (mut umin, mut umax, mut vmin, mut vmax) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for p in samples {
            let u = p[0] * cos + p[1] * sin;
            let v = -p[0] * sin + p[1] * cos;
            umin = umin.min(u);
            umax = umax.max(u);
            vmin = vmin.min(v);
            vmax = vmax.max(v);
        }
        let w = ((umax - umin) / ux_span).max(1.);
        let h = ((vmax - vmin) / uy_span).max(1.);
        let cu = umin - ux_min * w;
        let cv = vmin - uy_min * h;
        let center = [cu * cos - cv * sin, cu * sin + cv * cos];
        let s_fit = LiveShape { kind: ShapeKind::Polygon { corners }, center, size: [w, h], rotation: angle };
        let g_fit = s_fit.geometry().ok()?;
        let e_fit = rms_to_geometry(samples, &g_fit, diag * 0.005) / diag;

        let side = 0.5 * (w + h);
        let s_eq = LiveShape { kind: ShapeKind::Polygon { corners }, center, size: [side, side], rotation: angle };
        let g_eq = s_eq.geometry().ok()?;
        let e_eq = rms_to_geometry(samples, &g_eq, diag * 0.005) / diag;
        if e_eq <= e_fit * 1.12 {
            Some((e_eq, s_eq, g_eq))
        } else {
            Some((e_fit, s_fit, g_fit))
        }
    };

    let period = TAU / f64::from(corners);
    let steps = 24;
    let mut best: Option<(f64, LiveShape, PathGeometry)> = None;
    for i in 0..steps {
        let angle = period * (i as f64 / steps as f64);
        if let Some(cand) = eval_angle(angle)
            && best.as_ref().is_none_or(|b| cand.0 < b.0)
        {
            best = Some(cand);
        }
    }
    let mut best = best?;
    let mut span = period / steps as f64;
    for _ in 0..8 {
        let base = best.1.rotation;
        for next_a in [base - span, base + span] {
            if let Some(cand) = eval_angle(next_a) && cand.0 < best.0 {
                best = cand;
            }
        }
        span *= 0.5;
    }
    if let Some(level) = snap_angle_to_quadrant(best.1.rotation)
        && let Some(snapped) = eval_angle(level)
        && snapped.0 <= best.0 * 1.15 + 0.004
    {
        best = snapped;
    }
    let kind = if corners == 3 { SnappedShapeKind::Triangle } else { SnappedShapeKind::Polygon(corners) };
    Some((best.0, SnappedCandidate { kind, geometry: best.2, shape: Some(best.1) }))
}

fn snap_closed(points: &[[f64; 2]], diag: f64, total: f64) -> Option<SnappedShapeSet> {
    let samples = resample(points, 72, true);
    let ((e_err, e_cand), (c_err, c_cand)) = fit_ellipse_and_circle(&samples, diag)?;
    let ((r_err, r_cand), (s_err, s_cand)) = fit_rect_and_square(&samples, diag)?;
    let tri = fit_regular_polygon(&samples, 3, diag);

    let poly_verts = rdp_closed(&samples, (0.055 * diag).max(2.));
    let poly_n = poly_verts.len();
    let poly_exact = if (3..=8).contains(&poly_n) {
        polyline_geometry(&poly_verts, true).map(|geom| {
            let err = rms_to_polygon(&samples, &poly_verts, true) / diag;
            (poly_n, err, SnappedCandidate { kind: SnappedShapeKind::Polyline, geometry: geom, shape: None })
        })
    } else {
        None
    };

    let reg_poly = if (5..=8).contains(&poly_n) {
        fit_regular_polygon(&samples, poly_n as u32, diag)
    } else {
        None
    };

    let e_shape = e_cand.shape.unwrap();
    let e_aspect = e_shape.size[0].max(e_shape.size[1]) / e_shape.size[0].min(e_shape.size[1]).max(1e-6);
    let r_shape = r_cand.shape.unwrap();
    let r_aspect = r_shape.size[0].max(r_shape.size[1]) / r_shape.size[0].min(r_shape.size[1]).max(1e-6);

    let ellipse_score = e_err;
    let rect_score = r_err * 0.96;
    let tri_score = tri.as_ref().map_or(f64::INFINITY, |t| t.0 * 0.96);
    let poly_score = reg_poly.as_ref().map_or(f64::INFINITY, |p| p.0 + 0.004);
    let exact_score = poly_exact.as_ref().map_or(f64::INFINITY, |p| p.1 + 0.018);

    let best = ellipse_score.min(rect_score).min(tri_score).min(poly_score).min(exact_score);
    if best > MAX_FIT_RMS {
        return None;
    }

    let mut candidates = Vec::new();
    let push_unique = |list: &mut Vec<SnappedCandidate>, cand: SnappedCandidate| {
        if !list.iter().any(|existing| existing.kind == cand.kind) {
            list.push(cand);
        }
    };

    if tri_score <= ellipse_score && tri_score <= rect_score && tri_score <= poly_score && tri_score <= exact_score {
        let (_, tri_cand) = tri.unwrap();
        push_unique(&mut candidates, tri_cand);
        if let Some((_, err, exact)) = poly_exact && err <= MAX_FIT_RMS {
            push_unique(&mut candidates, exact);
        }
        push_unique(&mut candidates, e_cand);
    } else if rect_score <= ellipse_score && rect_score <= poly_score && rect_score <= exact_score {
        let prefer_square = r_aspect <= 1.12 && s_err <= r_err * 1.25 + 0.016;
        if prefer_square {
            push_unique(&mut candidates, s_cand);
            push_unique(&mut candidates, r_cand);
        } else {
            push_unique(&mut candidates, r_cand);
            push_unique(&mut candidates, s_cand);
        }
        if let Some((_, err, exact)) = poly_exact && err < r_err * 0.75 {
            push_unique(&mut candidates, exact);
        }
    } else if ellipse_score <= poly_score && ellipse_score <= exact_score {
        let prefer_circle = e_aspect <= 1.12 && c_err <= e_err * 1.25 + 0.016;
        if prefer_circle {
            push_unique(&mut candidates, c_cand);
            push_unique(&mut candidates, e_cand);
        } else {
            push_unique(&mut candidates, e_cand);
            push_unique(&mut candidates, c_cand);
        }
        if let Some((err, rp)) = reg_poly && err <= e_err * 1.35 {
            push_unique(&mut candidates, rp);
        }
    } else if poly_score <= exact_score {
        let (_, rp) = reg_poly.unwrap();
        push_unique(&mut candidates, rp);
        if let Some((_, err, exact)) = poly_exact && err <= MAX_FIT_RMS {
            push_unique(&mut candidates, exact);
        }
        push_unique(&mut candidates, c_cand);
        push_unique(&mut candidates, e_cand);
    } else {
        let (n, _, exact) = poly_exact.unwrap();
        push_unique(&mut candidates, exact);
        if n == 3 && let Some((_, tri_cand)) = tri {
            push_unique(&mut candidates, tri_cand);
        } else if n == 4 {
            push_unique(&mut candidates, r_cand);
        } else if let Some((_, rp)) = reg_poly {
            push_unique(&mut candidates, rp);
        }
        push_unique(&mut candidates, e_cand);
    }

    if candidates.is_empty() || !length_compatible(total, &candidates[0].geometry, diag) {
        return None;
    }

    Some(SnappedShapeSet { candidates, chosen: 0 })
}

pub fn snap_stroke(points: &[[f64; 2]]) -> Option<SnappedShapeSet> {
    if points.len() < 3 {
        return None;
    }
    let [x0, y0, x1, y1] = bounds_of(points);
    let diag = (x1 - x0).hypot(y1 - y0);
    if !diag.is_finite() || diag < 12. {
        return None;
    }
    let total = polyline_length(points, false);
    if total < 12. {
        return None;
    }
    let gap = dist(*points.first().unwrap(), *points.last().unwrap());
    let area = signed_area(points).abs();
    let closed = gap <= (0.22 * total).min(0.45 * diag) && area >= 0.04 * diag * diag;
    if closed {
        snap_closed(points, diag, total)
    } else {
        snap_open(points, diag, total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_straight_line_and_arc_open_strokes() {
        let line: Vec<[f64; 2]> = (0..32)
            .map(|i| {
                let t = f64::from(i) / 31.;
                [100. + 300. * t, 200. + 40. * t + (t * 9.).sin() * 2.]
            })
            .collect();
        let snapped = snap_stroke(&line).expect("line snaps");
        assert_eq!(snapped.current().kind, SnappedShapeKind::Line);
        assert!(snapped.current().shape.is_none());
        assert_eq!(snapped.current().geometry.anchor_count(), 2);

        let arc: Vec<[f64; 2]> = (0..40)
            .map(|i| {
                let a = PI * 0.15 + PI * 0.7 * (f64::from(i) / 39.);
                [300. + 140. * a.cos(), 300. - 140. * a.sin()]
            })
            .collect();
        let snapped = snap_stroke(&arc).expect("arc snaps");
        assert_eq!(snapped.current().kind, SnappedShapeKind::Arc);
        assert!(snapped.current().shape.is_none());
        assert!(snapped.candidates.iter().any(|c| c.kind == SnappedShapeKind::Line));
    }

    #[test]
    fn recognizes_circle_and_ellipse_with_close_fit_swap() {
        let circle: Vec<[f64; 2]> = (0..64)
            .map(|i| {
                let a = TAU * (f64::from(i) / 64.) * 0.98;
                [400. + (100. + (a * 3.).sin() * 2.) * a.cos(), 300. + (100. + (a * 2.).cos() * 2.) * a.sin()]
            })
            .collect();
        let snapped = snap_stroke(&circle).expect("circle snaps");
        assert_eq!(snapped.current().kind, SnappedShapeKind::Circle);
        assert!(matches!(snapped.current().shape.as_ref().map(|s| s.kind), Some(ShapeKind::Ellipse)));
        assert!(snapped.candidates.iter().any(|c| c.kind == SnappedShapeKind::Ellipse));

        let ellipse: Vec<[f64; 2]> = (0..64)
            .map(|i| {
                let a = TAU * (f64::from(i) / 64.) * 0.97;
                [400. + 180. * a.cos(), 300. + 80. * a.sin()]
            })
            .collect();
        let snapped = snap_stroke(&ellipse).expect("ellipse snaps");
        assert_eq!(snapped.current().kind, SnappedShapeKind::Ellipse);
        assert!(snapped.candidates.iter().any(|c| c.kind == SnappedShapeKind::Circle));
    }

    #[test]
    fn recognizes_rectangle_square_triangle_and_polygon_as_live_shapes() {
        let trace = |corners: &[[f64; 2]]| -> Vec<[f64; 2]> {
            let mut pts = Vec::new();
            for i in 0..corners.len() {
                let a = corners[i];
                let b = corners[(i + 1) % corners.len()];
                for s in 0..16 {
                    let f = f64::from(s) / 16.;
                    pts.push([a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]);
                }
            }
            pts.push(corners[0]);
            pts
        };

        let rect = trace(&[[100., 100.], [360., 100.], [360., 240.], [100., 240.]]);
        let snapped = snap_stroke(&rect).expect("rectangle snaps");
        assert_eq!(snapped.current().kind, SnappedShapeKind::Rectangle);
        assert!(matches!(snapped.current().shape.as_ref().map(|s| s.kind), Some(ShapeKind::Rectangle { .. })));
        assert!(snapped.candidates.iter().any(|c| c.kind == SnappedShapeKind::Square));

        let square = trace(&[[100., 100.], [260., 100.], [260., 260.], [100., 260.]]);
        let snapped = snap_stroke(&square).expect("square snaps");
        assert_eq!(snapped.current().kind, SnappedShapeKind::Square);
        assert!(snapped.candidates.iter().any(|c| c.kind == SnappedShapeKind::Rectangle));

        let tri = trace(&[[300., 100.], [440., 340.], [160., 340.]]);
        let snapped = snap_stroke(&tri).expect("triangle snaps");
        assert_eq!(snapped.current().kind, SnappedShapeKind::Triangle);
        assert_eq!(snapped.current().shape.as_ref().map(|s| s.kind), Some(ShapeKind::Polygon { corners: 3 }));

        let hex_corners: Vec<[f64; 2]> = (0..6)
            .map(|i| {
                let a = -FRAC_PI_2 + TAU * f64::from(i) / 6.;
                [300. + 120. * a.cos(), 300. + 120. * a.sin()]
            })
            .collect();
        let hex = trace(&hex_corners);
        let snapped = snap_stroke(&hex).expect("hexagon snaps");
        assert_eq!(snapped.current().kind, SnappedShapeKind::Polygon(6));
        assert_eq!(snapped.current().shape.as_ref().map(|s| s.kind), Some(ShapeKind::Polygon { corners: 6 }));
    }

    #[test]
    fn rejects_tiny_or_messy_scribble_strokes() {
        assert!(snap_stroke(&[[10., 10.], [12., 11.], [13., 12.]]).is_none());
        let scribble: Vec<[f64; 2]> = (0..120)
            .map(|i| {
                let t = f64::from(i) / 119.;
                let a = t * TAU * 3.5;
                [300. + 140. * a.cos() * (0.4 + 0.6 * (t * 7.).sin().abs()), 300. + 140. * a.sin() * (0.3 + 0.7 * (t * 5.).cos().abs())]
            })
            .collect();
        assert!(snap_stroke(&scribble).is_none());
    }
}
