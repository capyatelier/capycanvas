use super::*;
use layer_core::{Perspective, Ruler, RulerConstraint, RulerGeometry};

#[derive(Clone, Copy)]
enum CornerSnap {
    Crossing { at: Point, lines: [(Point, Point); 2] },
    Grid(Point),
    Line { origin: Point, dir: Point },
}

fn line_project(origin: Point, dir: Point, p: Point) -> Point {
    let along = (p.x - origin.x) * dir.x + (p.y - origin.y) * dir.y;
    Point { x: origin.x + dir.x * along, y: origin.y + dir.y * along }
}
fn line_perp(origin: Point, dir: Point, p: Point) -> f32 { ((p.x - origin.x) * dir.y - (p.y - origin.y) * dir.x).abs() }

#[derive(Clone)]
pub(crate) struct Snapping {
    targets: Arc<[(Option<OccurrenceHandle>, Rect)]>,
    rulers: Arc<[Ruler]>,
    axes: [Option<(usize, usize, usize)>; 2],
    ruler: Option<RulerConstraint>,
    corner: Option<CornerSnap>,
    pub guides: Vec<[Point; 2]>,
}
impl Snapping {
    pub fn new(mut targets: Vec<(Option<OccurrenceHandle>, Rect)>, mut rulers: Vec<Ruler>) -> Self {
        targets.sort_unstable_by_key(|(id, _)| *id);
        rulers.sort_unstable_by_key(|ruler| ruler.id);
        Self { targets: targets.into(), rulers: rulers.into(), axes: [None; 2], ruler: None, corner: None, guides: Vec::new() }
    }
    pub fn retain_guides(&mut self, bounds: Rect, units: f32) {
        if let Some(corner) = self.corner {
            let p = center(bounds);
            let at = match corner { CornerSnap::Crossing { at, .. } | CornerSnap::Grid(at) => at, CornerSnap::Line { origin, dir } => line_project(origin, dir, p) };
            if at.distance(p) > units * 0.25 { self.corner = None; self.guides.clear(); }
            return;
        }
        if let Some(ruler) = self.ruler {
            let position = center(bounds); let offset = sub(ruler.project(position), position);
            if offset.x.hypot(offset.y) > units * 0.25 { self.ruler = None; self.guides.clear(); }
            return;
        }
        for axis in 0..2 {
            if let Some((target, edge, source)) = self.axes[axis] {
                let value = |bounds: Rect, index: usize| {
                    let [min, max] = if axis == 0 { [bounds.min.x, bounds.max.x] } else { [bounds.min.y, bounds.max.y] };
                    [min, (min + max) * 0.5, max][index]
                };
                if (value(bounds, source) - value(self.targets[target].1, edge)).abs() > units * 0.25 { self.axes[axis] = None; }
            }
        }
        self.guides.retain(|[from, to]| self.axes[usize::from(from.x != to.x)].is_some());
    }
    fn perspective_corner(&mut self, pos: Point, [n0, n1]: [Point; 2], p: Perspective, guide_bounds: Rect, units: f32) -> Option<Point> {
        let lines_from = |n: Point| {
            let mut out: Vec<(usize, Point)> = Vec::with_capacity(layer_core::MAX_PERSPECTIVE_SLOTS);
            for slot in p.active_slots().filter(|&s| !p.off.contains(s)) {
                if let Some(d) = p.target(slot).and_then(|t| Perspective::target_direction(t, n))
                    && !out.iter().any(|&(_, prev)| (prev.x * d.y - prev.y * d.x).abs() < 1e-3)
                { out.push((slot, d)); }
            }
            out
        };
        let (lines0, lines1) = (lines_from(n0), lines_from(n1));
        let crossing = || match self.corner {
            Some(c @ CornerSnap::Crossing { at, .. }) if pos.distance(at) <= 10. * units => Some(c),
            _ => lines0.iter().flat_map(|&(s0, d0)| lines1.iter().filter_map(move |&(s1, d1)| {
                let det = d0.x * d1.y - d0.y * d1.x;
                if s0 == s1 || det.abs() <= 1e-3 { return None; }
                let t = ((n1.x - n0.x) * d1.y - (n1.y - n0.y) * d1.x) / det;
                let at = Point { x: n0.x + d0.x * t, y: n0.y + d0.y * t };
                let dist = pos.distance(at);
                (dist.is_finite() && dist <= 6. * units).then_some((dist, CornerSnap::Crossing { at, lines: [(n0, d0), (n1, d1)] }))
            })).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, s)| s),
        };
        let grid = || {
            if !p.grid.is_some_and(|g| g.snap) { return None; }
            if let Some(c @ CornerSnap::Grid(at)) = self.corner && pos.distance(at) <= 10. * units { return Some(c); }
            let page_w = self.targets.iter().find(|(id, _)| id.is_none()).map(|(_, r)| r.max.x - r.min.x).filter(|&w| w > 0.)?;
            let at = p.snap_grid_crossing(pos, page_w, units)?;
            (pos.distance(at) <= 6. * units).then_some(CornerSnap::Grid(at))
        };
        let line = || match self.corner {
            Some(c @ CornerSnap::Line { origin, dir }) if line_perp(origin, dir, pos) <= 10. * units => Some(c),
            _ => lines0.iter().map(|&(_, d)| (n0, d)).chain(lines1.iter().map(|&(_, d)| (n1, d)))
                .filter_map(|(origin, dir)| { let d = line_perp(origin, dir, pos); (d <= 6. * units).then_some((d, CornerSnap::Line { origin, dir })) })
                .min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, s)| s),
        };
        self.corner = crossing().or_else(grid).or_else(line);
        let snap = self.corner?;
        (self.axes, self.ruler) = ([None; 2], None);
        let clip = |o: Point, d: Point| RulerConstraint::single(o, Some(d)).clipped(guide_bounds);
        match snap {
            CornerSnap::Crossing { at, lines } => { for (o, d) in lines { self.guides.extend(clip(o, d)); } Some(sub(at, pos)) }
            CornerSnap::Grid(at) => {
                for slot in p.grid.map(|g| g.face.slots()).into_iter().flatten() {
                    if let Some(d) = p.target(slot).and_then(|t| Perspective::target_direction(t, at)) { self.guides.extend(clip(at, d)); }
                }
                Some(sub(at, pos))
            }
            CornerSnap::Line { origin, dir } => { self.guides.extend(clip(origin, dir)); Some(sub(line_project(origin, dir, pos), pos)) }
        }
    }
    pub fn correction(&mut self, bounds: Rect, origin: Point, direction: Option<Point>, neighbours: Option<[Point; 2]>, units: f32) -> Point {
        let position = center(bounds);
        let components = |bounds: Rect, axis: usize| {
            let [min, max] = if axis == 0 { [bounds.min.x, bounds.max.x] } else { [bounds.min.y, bounds.max.y] };
            [min, (min + max) * 0.5, max]
        };
        let length = |point: Point| point.x.hypot(point.y);
        let direction = direction.map(|point| { let norm = length(point).max(f32::MIN_POSITIVE); Point { x: point.x / norm, y: point.y / norm } });
        let mut delta = [0.; 2];
        self.guides.clear();
        let guide_bounds = self.targets.iter().fold(bounds, |all, (_, bounds)| all.union(*bounds)).outset(24. * units);
        if let Some(neighbours) = neighbours && let Some(p) = self.rulers.iter().find_map(|r| r.geometry.perspective()).filter(|p| !p.fisheye_active()) {
            if let Some(offset) = self.perspective_corner(position, neighbours, p, guide_bounds, units) { return offset; }
        } else {
            self.corner = None;
        }
        for (axis, change) in delta.iter_mut().enumerate() {
            let from = components(bounds, axis);
            let factor = direction.map_or(1., |direction| if axis == 0 { direction.x } else { direction.y });
            if factor.abs() < 1e-5 { self.axes[axis] = None; continue; }
            let distance = |(target, edge, source): (usize, usize, usize)| (components(self.targets[target].1, axis)[edge] - from[source]) / factor;
            let held = self.axes[axis].filter(|key| distance(*key).abs() <= 10. * units);
            self.axes[axis] = held.or_else(|| {
                let mut best = None;
                let mut nearest = 6. * units;
                for target in 0..self.targets.len() { for edge in 0..3 { for source in 0..3 {
                    let key = (target, edge, source);
                    let distance = distance(key).abs();
                    if distance <= nearest && (best.is_none() || distance < nearest) { nearest = distance; best = Some(key); }
                }}}
                best
            });
            if let Some(key) = self.axes[axis] { *change = distance(key); }
        }
        let offset = if let Some(direction) = direction {
            let axis = (0..2).filter(|axis| self.axes[*axis].is_some()).min_by(|a, b| delta[*a].abs().total_cmp(&delta[*b].abs()));
            axis.map_or(Point::default(), |axis| {
                if (delta[1-axis] - delta[axis]).abs() > units * 0.25 { self.axes[1-axis] = None; }
                Point { x: direction.x * delta[axis], y: direction.y * delta[axis] }
            })
        } else { Point { x: delta[0], y: delta[1] } };
        let project = |constraint: RulerConstraint| {
            let projected = constraint.project(position);
            let correction = sub(projected, position);
            let Some(direction) = direction else { return Some(correction); };
            let normal = sub(direction, sub(constraint.project(add(position, direction)), projected));
            let denominator = normal.x * normal.x + normal.y * normal.y;
            if denominator < 1e-8 { return (length(correction) <= units * 0.25).then_some(Point::default()); }
            let along = (correction.x * normal.x + correction.y * normal.y) / denominator;
            Some(Point { x: direction.x * along, y: direction.y * along })
        };
        let held = self.ruler.map(|mut ruler| { ruler.resolve_at(position, 1. / units.max(1e-6)); ruler })
            .filter(|ruler| ruler.direction.is_some() && project(*ruler).is_some_and(|offset| length(offset) <= 10. * units));
        let candidate = held.or_else(|| {
            self.rulers.iter().filter_map(|ruler| {
                if neighbours.is_some() && ruler.geometry.perspective().is_some() { return None; }
                let at = if matches!(ruler.geometry, RulerGeometry::Straight { parallel: false, .. }) { position } else { origin };
                let mut constraint = layer_core::choose_ruler(std::slice::from_ref(ruler), at, 6. * units, None)?;
                constraint.resolve_at(position, 1. / units.max(1e-6));
                constraint.direction?;
                let distance = length(project(constraint)?);
                (distance <= 6. * units).then_some((distance, ruler.id, constraint))
            }).min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))).map(|(_, _, constraint)| constraint)
        });
        self.ruler = candidate.filter(|ruler| held.is_some() || self.axes.iter().all(Option::is_none)
            || project(*ruler).is_some_and(|point| length(point) < length(offset)));
        if let Some(ruler) = self.ruler {
            self.axes = [None; 2];
            self.guides.extend(ruler.clipped(guide_bounds));
            project(ruler).unwrap_or_default()
        } else {
            for (axis, key) in self.axes.iter().enumerate() {
                if let Some((target, edge, _)) = key {
                    let at = components(self.targets[*target].1, axis)[*edge];
                    self.guides.push(if axis == 0 { [Point { x: at, y: guide_bounds.min.y }, Point { x: at, y: guide_bounds.max.y }] }
                        else { [Point { x: guide_bounds.min.x, y: at }, Point { x: guide_bounds.max.x, y: at }] });
                }
            }
            offset
        }
    }

}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn transform_snapping(&self) -> Option<Snapping> {
        if !self.operation.snapping { return None; }
        let doc = self.engine.document();
        let mut targets = vec![(None, Rect::from_extent(doc.composition().size))];
        targets.extend(self.measured_snap_bounds().into_iter().map(|(h, b)| (Some(h), b)));
        Some(Snapping::new(targets, self.snapping_rulers().collect()))
    }
}

#[cfg(test)] mod regression {
    use super::*;
    fn rect(x:f32,y:f32)->Rect {Rect {min:Point{x,y},max:Point{x:x+20.,y:y+20.}}}
    #[test] fn constrained_axis_snap_keeps_direction_and_uses_logical_distance() {
        for units in [0.25,1.,4.] {
            let mut snap=Snapping::new(vec![(Some(OccurrenceHandle::from_index(1)),Rect{min:Point{x:0.,y:1000.},max:Point{x:1000.,y:2000.}})],vec![]);
            let offset=snap.correction(rect(4.*units,100.),Point::default(),Some(Point{x:1.,y:1.}),None,units);
            assert!((offset.x-offset.y).abs()<1e-5);
            assert!((offset.x+4.*units).abs()<1e-5);
            assert!(!snap.guides.is_empty());
        }
    }
    #[test] fn snap_capture_and_release_have_six_and_ten_pixel_hysteresis() {
        let mut snap=Snapping::new(vec![(Some(OccurrenceHandle::from_index(1)),Rect{min:Point{x:0.,y:1000.},max:Point{x:1000.,y:2000.}})],vec![]);
        assert_eq!(snap.correction(rect(5.,100.),Point::default(),Some(Point{x:1.,y:0.}),None,1.).x,-5.);
        assert_eq!(snap.correction(rect(9.,100.),Point::default(),Some(Point{x:1.,y:0.}),None,1.).x,-9.);
        assert_eq!(snap.correction(rect(11.,100.),Point::default(),Some(Point{x:1.,y:0.}),None,1.),Point::default());
        assert!(snap.guides.is_empty());
    }
    #[test] fn ruler_intersection_respects_the_motion_constraint() {
        let ruler=Ruler::new(layer_core::authored::PortableId::random(),RulerGeometry::Straight{start:Point{x:0.,y:0.},end:Point{x:0.,y:100.},parallel:false});
        let mut snap=Snapping::new(vec![],vec![ruler]);
        let bounds=Rect{min:Point{x:-8.,y:30.},max:Point{x:12.,y:50.}};
        let offset=snap.correction(bounds,Point::default(),Some(Point{x:1.,y:1.}),None,1.);
        assert!((offset.x+2.).abs()<1e-5 && (offset.y+2.).abs()<1e-5);
        assert!(!snap.guides.is_empty());
    }
}
