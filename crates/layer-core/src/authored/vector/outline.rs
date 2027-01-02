use super::{Cap, Join, PathItem, Stroke};

#[derive(Clone, Copy)]
pub(super) struct Disk { pub p: [f64; 2], pub r: f64 }

pub(super) fn capsules(path: &PathItem, stroke: &Stroke, tolerance: f64, mut emit: impl FnMut(Disk, Disk) -> bool) -> bool {
    let mut base = 0;
    let half = stroke.width * 0.5;
    let width = |index, t| stroke.profile.as_ref().map_or([half; 2], |p| p.at(index, t).map(|v| v * half));
    let mut points = Vec::new();
    for subpath in path.geometry.subpaths() {
        points.clear();
        points.push((subpath.anchor(0).point(), width(base, 0.)));
        for (index, segment) in subpath.segments().enumerate() {
            let index = base + index as u32;
            stroke.flatten_segment(&segment, index, tolerance, 1., |p, t| points.push((p, width(index, t))));
        }
        base += subpath.segment_count() as u32;
        let mut previous = None;
        for (i, &(p, [left, right])) in points.iter().enumerate() {
            let before = points[i.saturating_sub(1)].0;
            let after = points[(i + 1).min(points.len() - 1)].0;
            let normal = unit(sub(after, before)).map_or([0.; 2], left_of);
            let disk = Disk { p: add(p, normal, (left - right) * 0.5), r: (left + right) * 0.5 };
            if let Some(a) = previous && emit(a, disk) { return true; }
            if points.len() == 1 && emit(disk, disk) { return true; }
            previous = Some(disk);
        }
    }
    false
}

pub(super) fn capsule_distance(point: [f64; 2], a: Disk, b: Disk) -> f64 {
    let d = sub(b.p, a.p);
    let length = d[0].hypot(d[1]);
    if length <= (a.r - b.r).abs() || length < 1e-12 {
        let disk = if a.r > b.r { a } else { b };
        let d = sub(point, disk.p);
        return d[0].hypot(d[1]) - disk.r;
    }
    let u = [d[0] / length, d[1] / length];
    let p = sub(point, a.p);
    let (x, y) = (dot(p, u), cross(p, u).abs());
    let s = (a.r - b.r) / length;
    let c = (1. - s * s).sqrt();
    let along = x * c - y * s;
    if along < 0. { x.hypot(y) - a.r }
    else if along > length * c { (x - length).hypot(y) - b.r }
    else { x * s + y * c - a.r }
}

struct Point { p: [f64; 2], left: f64, right: f64 }

pub(super) fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] { [a[0] - b[0], a[1] - b[1]] }
pub(super) fn add(a: [f64; 2], b: [f64; 2], s: f64) -> [f64; 2] { [a[0] + b[0] * s, a[1] + b[1] * s] }
pub(super) fn unit(v: [f64; 2]) -> Option<[f64; 2]> { let l = (v[0] * v[0] + v[1] * v[1]).sqrt(); (l > 1e-12).then(|| [v[0] / l, v[1] / l]) }
pub(super) fn left_of(d: [f64; 2]) -> [f64; 2] { [d[1], -d[0]] }
pub(super) fn cross(a: [f64; 2], b: [f64; 2]) -> f64 { a[0] * b[1] - a[1] * b[0] }
pub(super) fn dot(a: [f64; 2], b: [f64; 2]) -> f64 { a[0] * b[0] + a[1] * b[1] }

pub(super) fn arc(out: &mut Vec<[f64; 2]>, center: [f64; 2], from: [f64; 2], to: [f64; 2], radius: f64, clockwise_in_y_down: bool, tolerance: f64) {
    let a0 = from[1].atan2(from[0]);
    let mut sweep = to[1].atan2(to[0]) - a0;
    if clockwise_in_y_down { while sweep < 0. { sweep += std::f64::consts::TAU; } } else { while sweep > 0. { sweep -= std::f64::consts::TAU; } }
    let step = if radius > tolerance { 2. * (1. - tolerance / radius).acos() } else { std::f64::consts::PI };
    let count = ((sweep.abs() / step.max(1e-3)).ceil() as usize).clamp(1, 256);
    for i in 1..count { let a = a0 + sweep * i as f64 / count as f64; out.push([center[0] + radius * a.cos(), center[1] + radius * a.sin()]); }
}

fn side(points: &[Point], closed: bool, stroke: &Stroke, left: bool, tolerance: f64) -> Vec<[f64; 2]> {
    let n = points.len();
    let segments = if closed { n } else { n - 1 };
    let direction = |i: usize| unit(sub(points[(i + 1) % n].p, points[i].p)).unwrap_or([1., 0.]);
    let width = |i: usize| if left { points[i % n].left } else { points[i % n].right };
    let sign = if left { 1. } else { -1. };
    let mut out = Vec::with_capacity(segments * 2 + 8);
    for i in 0..segments {
        let d = direction(i);
        let normal = left_of(d);
        let (a, b) = (i, (i + 1) % n);
        let start = add(points[a].p, normal, sign * width(a));
        let end = add(points[b].p, normal, sign * width(b));
        if i == 0 && !closed { out.push(start); }
        if i > 0 || closed {
            let previous = direction((i + segments - 1) % segments.max(1));
            let pn = left_of(previous);
            let w = width(a);
            let previous_end = add(points[a].p, pn, sign * w);
            let turn = cross(previous, d) * sign;
            if dot(previous, d) > 0.9995 {
                let m = unit([pn[0] + normal[0], pn[1] + normal[1]]).unwrap_or(normal);
                out.push(add(points[a].p, m, sign * w / dot(m, normal).max(0.5)));
            } else if turn < 0. {
                out.push(previous_end); out.push(points[a].p); out.push(start);
            } else {
                out.push(previous_end);
                match stroke.join {
                    Join::Round => arc(&mut out, points[a].p, sub(previous_end, points[a].p), sub(start, points[a].p), w, left, tolerance),
                    Join::Miter => {
                        let m = unit([pn[0] + normal[0], pn[1] + normal[1]]).unwrap_or(normal);
                        let ratio = 1. / dot(m, normal).max(1e-9);
                        if ratio <= stroke.miter_limit { out.push(add(points[a].p, m, sign * w * ratio)); }
                    }
                    Join::Bevel => {}
                }
                out.push(start);
            }
        }
        out.push(end);
    }
    out
}

fn cap(out: &mut Vec<[f64; 2]>, p: [f64; 2], [left, right]: [f64; 2], outward: [f64; 2], cap: Cap, tolerance: f64) {
    let normal = left_of(outward);
    let (from, to) = (add(p, normal, left), add(p, normal, -right));
    let radius = (left + right) * 0.5;
    match cap {
        Cap::Butt => {}
        Cap::Square => { out.push(add(from, outward, radius)); out.push(add(to, outward, radius)); }
        Cap::Round => {
            let center = add(p, normal, (left - right) * 0.5);
            arc(out, center, sub(from, center), sub(to, center), radius, true, tolerance);
        }
    }
}

pub fn normalize_outline_points<T>(points: &mut Vec<T>, closed: bool, point_of: impl Fn(&T) -> [f64; 2]) -> (bool, Option<T>) {
    points.dedup_by(|a, b| sub(point_of(a), point_of(b)).iter().all(|v| v.abs() < 1e-9));
    let popped = if closed && points.len() > 2 && sub(point_of(&points[0]), point_of(&points[points.len() - 1])).iter().all(|v| v.abs() < 1e-9) { points.pop() } else { None };
    (closed && points.len() > 2, popped)
}

pub(super) fn outline(path: &PathItem, stroke: &Stroke, tolerance: f64) -> Vec<Vec<[f64; 2]>> {
    let half = stroke.width * 0.5;
    let width = |segment: u32, t: f64| stroke.profile.as_ref().map_or([half; 2], |p| p.at(segment, t).map(|f| f * half));
    let mut polygons = Vec::new();
    let mut base = 0u32;
    for subpath in path.geometry.subpaths() {
        let [l, r] = width(base, 0.);
        let mut points = vec![Point { p: subpath.anchor(0).point(), left: l, right: r }];
        for (index, segment) in subpath.segments().enumerate() {
            let global = base + index as u32;
            stroke.flatten_segment(&segment, global, tolerance, 1., |p, t| { let [left, right] = width(global, t); points.push(Point { p, left, right }); });
        }
        base += subpath.segment_count() as u32;
        let (closed, _) = normalize_outline_points(&mut points, subpath.closed, |pt| pt.p);
        if points.len() == 1 {
            if stroke.cap == Cap::Butt { continue; }
            let p = &points[0];
            let mut ring = Vec::new();
            let radius = (p.left + p.right) * 0.5;
            if stroke.cap == Cap::Round {
                arc(&mut ring, p.p, [radius, 0.], [radius - 1e-9, -1e-6], radius, true, tolerance);
                ring.insert(0, add(p.p, [1., 0.], radius));
            } else {
                for o in [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]] { ring.push([p.p[0] + o[0] * radius, p.p[1] + o[1] * radius]); }
            }
            polygons.push(ring);
            continue;
        }
        let left = side(&points, closed, stroke, true, tolerance);
        let mut right = side(&points, closed, stroke, false, tolerance);
        right.reverse();
        if closed { polygons.push(left); polygons.push(right); continue; }
        let mut ring = left;
        let last = points.len() - 1;
        cap(&mut ring, points[last].p, [points[last].left, points[last].right], unit(sub(points[last].p, points[last - 1].p)).unwrap_or([1., 0.]), stroke.cap, tolerance);
        ring.extend(right);
        cap(&mut ring, points[0].p, [points[0].right, points[0].left], unit(sub(points[0].p, points[1].p)).unwrap_or([-1., 0.]), stroke.cap, tolerance);
        polygons.push(ring);
    }
    polygons
}
