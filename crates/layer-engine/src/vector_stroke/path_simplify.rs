use super::{add, chord_parameters, distance, dot, end_direction, least_squares, project, scale, start_direction, sub, unit, worst};
use layer_core::authored::vector::{Anchor, AnchorKind, AnchorRef, InkProfile, InkStop, Origin, PaintEntry, PathGeometry, PathItem, Stroke, Style, Subpath, WidthKnot, WidthProfile, carry_ink};
use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap};
use std::sync::Arc;

type Cubic = [[f64; 2]; 4];
type Direction = Option<[f64; 2]>;

const LARGEST_MOVE: f64 = 0.05;
const CORNER_REACH: f64 = 4.;
const WIDTH_TOLERANCE: f64 = 0.05;
const FEWEST_CLOSED: usize = 3;
const NEGLIGIBLE: f64 = 1e-7;

pub(crate) fn corner(turn: f64) -> bool { turn < 55f64.to_radians().cos() }

pub(crate) struct Fit { pub(crate) cubic: Cubic, pub(crate) error: f64 }
impl Fit {
    fn new(cubic: Cubic, points: &[[f64; 2]], u: &[f64]) -> Self { Self { cubic, error: worst(points, u, &cubic) } }
    pub(crate) fn closest(points: &[[f64; 2]], [left, right]: [Direction; 2]) -> Self {
        let weights = vec![1.; points.len()];
        let mut u = chord_parameters(points);
        let mut best: Option<Self> = None;
        for _ in 0..8 {
            let Some(cubic) = least_squares(points, &u, &weights, left, right) else { break };
            u = project(&cubic, points, &u);
            let next = Self::new(cubic, points, &u);
            let settled = next.error < 1e-9 || best.as_ref().is_some_and(|best| next.error > best.error * 0.8);
            if best.as_ref().is_none_or(|best| next.error < best.error) { best = Some(next); }
            if settled { break; }
        }
        best.unwrap_or_else(|| {
            let (first, last) = (points[0], points[points.len() - 1]);
            let start = left.unwrap_or_else(|| unit(sub(points[1], first)));
            let end = right.unwrap_or_else(|| unit(sub(last, points[points.len() - 2])));
            (0..6).map(|halvings| {
                let span = distance(first, last) / 3. * 0.5f64.powi(halvings);
                let cubic = [first, add(first, scale(start, span)), sub(last, scale(end, span)), last];
                Self::new(cubic, points, &project(&cubic, points, &chord_parameters(points)))
            }).min_by(|a, b| a.error.total_cmp(&b.error)).unwrap()
        })
    }
    fn ends(&self) -> [[f64; 2]; 2] { [start_direction(&self.cubic), end_direction(&self.cubic)] }
}

struct Plan { cost: f64, ends: [[f64; 2]; 2], tangents: [Direction; 2], cubics: Vec<(usize, Cubic)> }

struct Node { prev: usize, next: usize, removable: bool, editable: bool, ends: [[f64; 2]; 2], tangent: Direction, plan: Option<Plan>, version: u32, stale: bool }

struct Step { level: f64, removed: usize, cubics: Vec<(usize, Cubic)> }

struct Thinned { subpath: Subpath, spans: Vec<(usize, usize, Option<Cubic>)> }

struct Thinning {
    subpath: Subpath, points: Vec<[f64; 2]>, places: Vec<(u32, f64)>, anchors: Vec<usize>, nodes: Vec<Node>, limit: f64,
    queue: BinaryHeap<Reverse<(u64, usize, usize, u32)>>, planned: usize, left: usize, work: usize, steps: Vec<Step>,
}
impl Thinning {
    fn new(subpath: &Subpath, base: u32, profiles: &[(&WidthProfile, f64)], selected: impl Fn(usize) -> bool) -> Self {
        let n = subpath.len();
        let [mut low, mut high] = [[f64::INFINITY; 2], [f64::NEG_INFINITY; 2]];
        for p in subpath.segments().flat_map(|segment| [segment.from, segment.control[0], segment.control[1], segment.to]) { for i in 0..2 { low[i] = low[i].min(p[i]); high[i] = high[i].max(p[i]); } }
        let limit = distance(low, high) * LARGEST_MOVE;
        let mut points = vec![subpath.anchor(0).point()];
        let mut places = vec![(base, 0.)];
        let mut anchors = vec![0];
        let mut ends = Vec::with_capacity(n);
        for (i, segment) in subpath.segments().enumerate() {
            let index = base + i as u32;
            let mut stops = Vec::new();
            segment.flatten((limit * 0.002).max(1e-6), |_, t| stops.push(t));
            stops.extend(profiles.iter().flat_map(|(profile, _)| profile.segment_knots(index)).map(WidthKnot::t).filter(|t| *t > 0. && *t < 1.));
            stops.sort_by(f64::total_cmp);
            stops.dedup();
            for t in stops { points.push(segment.point(t)); places.push((index, t)); }
            anchors.push(points.len() - 1);
            let cubic = [segment.from, segment.control[0], segment.control[1], segment.to];
            ends.push([start_direction(&cubic), end_direction(&cubic)]);
        }
        ends.resize(n, [[0.; 2]; 2]);
        if subpath.closed { points.extend_from_within(1..); places.extend_from_within(1..); }
        let inner = |i: usize| if subpath.closed { n > FEWEST_CLOSED } else { i > 0 && i + 1 < n };
        let even = |i: usize| profiles.iter().all(|(profile, widest)| {
            let [arriving, leaving] = [profile.at(base + ((i + n - 1) % n) as u32, 1.), profile.at(base + i as u32, 0.)];
            (0..2).all(|side| (arriving[side] - leaving[side]).abs() <= widest * WIDTH_TOLERANCE)
        });
        let nodes = (0..n).map(|i| {
            let (prev, next) = ((i + n - 1) % n, (i + 1) % n);
            let [arriving, leaving] = [ends[prev][1], ends[i][0]];
            Node { prev, next, removable: inner(i) && selected(prev) && selected(i) && selected(next) && even(i), editable: selected(i) && selected(next), ends: ends[i],
                tangent: (inner(i) && dot(arriving, leaving) > 0.999).then(|| unit(add(arriving, leaving))), plan: None, version: 0, stale: false }
        }).collect();
        Self { subpath: subpath.clone(), points, places, anchors, nodes, limit, queue: BinaryHeap::new(), planned: 0, left: n, work: 0, steps: Vec::new() }
    }
    fn range(&self, from: usize, to: usize) -> std::ops::RangeInclusive<usize> {
        self.anchors[from]..=self.anchors[to] + if to <= from { self.anchors[self.nodes.len()] } else { 0 }
    }
    fn chord(&self, from: usize, to: usize) -> f64 {
        let range = self.range(from, to);
        distance(self.points[*range.start()], self.points[*range.end()]).max(1e-9)
    }
    fn fit(&mut self, from: usize, to: usize, tangents: [Direction; 2]) -> Fit {
        let points = &self.points[self.range(from, to)];
        self.work += points.len();
        Fit::closest(points, tangents)
    }
    fn around(&self, node: usize, reach: f64) -> [[f64; 2]; 2] {
        let (at, last) = (self.anchors[node], self.anchors[self.anchors.len() - 1]);
        let toward = |forward: bool| {
            let mut i = at;
            loop {
                let next = match (forward, self.subpath.closed) {
                    (true, true) => (i + 1) % last,
                    (false, true) => (i + last - 1) % last,
                    (true, false) => (i + 1).min(last),
                    (false, false) => i.saturating_sub(1),
                };
                if next == i || next == at { break; }
                i = next;
                if distance(self.points[i], self.points[at]) >= reach { break; }
            }
            unit(sub(self.points[i], self.points[at]))
        };
        [toward(false), toward(true)]
    }
    fn turns_sharply(&self, node: usize, reach: f64) -> bool {
        let [back, on] = self.around(node, reach);
        corner(-dot(back, on))
    }
    fn direction_through(&self, node: usize) -> Direction {
        let [back, on] = self.around(node, f64::MIN_POSITIVE);
        (!corner(-dot(back, on))).then(|| unit(sub(on, back)))
    }
    fn plan(&mut self, node: usize) -> Option<Plan> {
        let (i, j) = (self.nodes[node].prev, self.nodes[node].next);
        let free = self.fit(i, j, [None; 2]);
        if free.error > self.limit { return None; }
        let ends = free.ends();
        let open = !self.subpath.closed;
        let before = (!open || i > 0).then(|| self.nodes[i].prev);
        let after = (!open || j + 1 < self.nodes.len()).then_some(j);
        let own = self.chord(i, j);
        let mut tangents = [None; 2];
        for (side, neighbour, at) in [(0, before, i), (1, after, j)] {
            let Some(span) = neighbour else { continue };
            tangents[side] = if self.nodes[span].editable {
                let theirs = self.nodes[span].ends[1 - side];
                if corner(dot(theirs, ends[side])) { self.direction_through(at) }
                else { Some(unit(add(scale(theirs, self.chord(span, self.nodes[span].next)), scale(ends[side], own)))) }
            } else { self.nodes[at].tangent };
        }
        let merged = if tangents == [None; 2] { free } else { self.fit(i, j, tangents) };
        let straight = tangents == [None; 2] && [merged.cubic[1], merged.cubic[2]].iter().all(|p| super::chord_distance(*p, merged.cubic[0], merged.cubic[3]) < self.limit * 0.002);
        let [from, _, _, to] = merged.cubic;
        let mut cost = merged.error;
        let mut cubics = vec![(i, if straight { [from, from, to, to] } else { merged.cubic })];
        for (side, neighbour, at) in [(0, before, i), (1, after, j)] {
            let Some(span) = neighbour.filter(|span| self.nodes[*span].editable && (tangents[side].is_some() || self.nodes[at].tangent.is_some())) else { continue };
            let next = self.nodes[span].next;
            let refit = self.fit(span, next, if side == 0 { [self.nodes[span].tangent, tangents[0]] } else { [tangents[1], self.nodes[next].tangent] });
            cost = cost.max(refit.error);
            cubics.push((span, refit.cubic));
        }
        (cost <= self.limit && !self.turns_sharply(node, cost * CORNER_REACH)).then_some(Plan { cost, ends, tangents, cubics })
    }
    fn consider(&mut self, node: usize) {
        let plan = self.plan(node);
        let around = self.range(self.nodes[node].prev, self.nodes[node].next);
        let least = self.limit * NEGLIGIBLE;
        let state = &mut self.nodes[node];
        state.version += 1;
        state.stale = false;
        if let Some(plan) = &plan { self.queue.push(Reverse((plan.cost.max(least).to_bits(), around.end() - around.start(), node, state.version))); }
        state.plan = plan;
    }
    fn remove(&mut self, node: usize) {
        let Plan { cost, ends, tangents, cubics } = self.nodes[node].plan.take().unwrap();
        let (i, j) = (self.nodes[node].prev, self.nodes[node].next);
        self.nodes[node].removable = false;
        self.nodes[i].next = j;
        self.nodes[j].prev = i;
        self.nodes[i].ends = ends;
        [self.nodes[i].tangent, self.nodes[j].tangent] = tangents;
        self.left -= 1;
        let level = self.steps.last().map_or(cost, |step| step.level.max(cost));
        self.steps.push(Step { level, removed: node, cubics });
        let [before, after] = [self.nodes[i].prev, self.nodes[j].next];
        for near in BTreeSet::from([self.nodes[before].prev, before, i, j, after, self.nodes[after].next]) {
            if !self.nodes[near].removable { continue; }
            if self.nodes[near].plan.is_some() { self.nodes[near].stale = true; } else { self.consider(near); }
        }
    }
    fn advance(&mut self, quota: &mut usize) -> bool {
        while *quota > 0 {
            self.work = 1;
            if self.subpath.closed && self.left <= FEWEST_CLOSED { return true; }
            if self.planned < self.nodes.len() {
                if self.nodes[self.planned].removable { self.consider(self.planned); }
                self.planned += 1;
            } else {
                let Some(Reverse((_, _, node, version))) = self.queue.pop() else { return true };
                if self.nodes[node].version == version && self.nodes[node].plan.is_some() {
                    if self.nodes[node].stale { self.consider(node); } else { self.remove(node); }
                }
            }
            *quota = quota.saturating_sub(self.work);
        }
        false
    }
    fn moved(&self, amount: f64) -> f64 { self.limit * amount.powi(3) }
    fn at(&self, amount: f64) -> Option<Thinned> {
        let furthest = self.moved(amount);
        let steps = &self.steps[..if furthest > 0. { self.steps.partition_point(|step| step.level <= furthest) } else { 0 }];
        if steps.is_empty() { return None; }
        let n = self.nodes.len();
        let mut kept = vec![true; n];
        let mut cubics: Vec<Option<Cubic>> = vec![None; n];
        for step in steps {
            kept[step.removed] = false;
            for (span, cubic) in &step.cubics { cubics[*span] = Some(*cubic); }
        }
        let kept: Vec<usize> = (0..n).filter(|i| kept[*i]).collect();
        let anchors: Vec<Anchor> = kept.iter().enumerate().map(|(x, &i)| {
            let original = *self.subpath.anchor(i);
            let arriving = cubics[kept[(x + kept.len() - 1) % kept.len()]].filter(|_| self.subpath.closed || x > 0);
            let leaving = cubics[i];
            if arriving.is_none() && leaving.is_none() { return original; }
            let into = arriving.map_or(original.in_handle(), |cubic| sub(cubic[2], cubic[3]));
            let out = leaving.map_or(original.out_handle(), |cubic| sub(cubic[1], cubic[0]));
            let kind = if dot(unit(into), unit(out)) < -0.999 { AnchorKind::SMOOTH } else { AnchorKind::CORNER };
            Anchor::new(original.point(), into, out, kind)
        }).collect();
        let count = if self.subpath.closed { kept.len() } else { kept.len() - 1 };
        let spans = (0..count).map(|x| (kept[x], kept[(x + 1) % kept.len()], cubics[kept[x]])).collect();
        Some(Thinned { subpath: Subpath::new(&anchors, self.subpath.closed), spans })
    }
    fn widths(&self, spans: &[(usize, usize, Option<Cubic>)], profile: &WidthProfile, tolerance: f64, base: u32, knots: &mut Vec<WidthKnot>) {
        for (x, &(from, to, cubic)) in spans.iter().enumerate() {
            let (index, segment) = (base + x as u32, self.places[0].0 + from as u32);
            let pin = |t| { let [left, right] = profile.at(segment, t); WidthKnot::new(index, t, left, right) };
            let Some(cubic) = cubic else {
                let own = profile.segment_knots(segment);
                if x == 0 && own.first().is_none_or(|knot| knot.t() > 0.) { knots.push(pin(0.)); }
                knots.extend(own.iter().map(|knot| WidthKnot::new(index, knot.t(), knot.left(), knot.right())));
                if x + 1 == spans.len() && own.last().is_none_or(|knot| knot.t() < 1.) { knots.push(pin(1.)); }
                continue;
            };
            let range = self.range(from, to);
            let points = &self.points[range.clone()];
            let last = points.len() - 1;
            let along = chord_parameters(points);
            let u = if cubic[0] == cubic[1] && cubic[2] == cubic[3] { along.iter().map(|f| 0.5 - ((1. - 2. * f).asin() / 3.).sin()).collect() } else { (0..3).fold(along, |u, _| project(&cubic, points, &u)) };
            let start = pin(0.);
            let mut values = vec![[0., start.left(), start.right()]];
            for (i, (u, &(segment, t))) in u.iter().zip(&self.places[range]).enumerate().skip(1) {
                if i < last && !(*u as f32 > 0. && (*u as f32) < 1.) { continue; }
                let [left, right] = profile.at(segment, t);
                values.push([*u, left, right]);
            }
            for i in sparse_widths(&values, tolerance) {
                let [u, left, right] = values[i];
                let knot = WidthKnot::new(index, u, left, right);
                let repeats = |last: &WidthKnot| x > 0 && i == 0 && last.bits() == [1., knot.bits()[1], knot.bits()[2]];
                if knots.last().is_none_or(|last| (last.segment(), last.t()) < (index, knot.t()) && !repeats(last)) { knots.push(knot); }
            }
        }
    }
}

fn sparse_widths(values: &[[f64; 3]], tolerance: f64) -> Vec<usize> {
    let last = values.len() - 1;
    let mut kept = vec![0];
    while let Some(&start) = kept.last() && start < last {
        let [from, sides @ ..] = values[start];
        let mut slopes = [[f64::NEG_INFINITY, f64::INFINITY]; 2];
        let mut reached = start + 1;
        for (j, [u, ends @ ..]) in values.iter().enumerate().skip(start + 1) {
            let run = u - from;
            if run <= 0. { reached = j; continue; }
            if (0..2).all(|side| (slopes[side][0]..=slopes[side][1]).contains(&((ends[side] - sides[side]) / run))) { reached = j; }
            for side in 0..2 {
                let rise = ends[side] - sides[side];
                let give = tolerance.min(ends[side] * 0.5);
                slopes[side] = [slopes[side][0].max((rise - give) / run), slopes[side][1].min((rise + give) / run)];
            }
            if slopes.iter().any(|[low, high]| low > high) { break; }
        }
        kept.push(reached);
    }
    kept
}

pub struct PathSimplify { path: PathItem, parts: Vec<Thinning>, ready: usize }
impl PathSimplify {
    pub fn new(path: &PathItem, selected: Option<&BTreeSet<AnchorRef>>) -> Self {
        let profiles: Vec<(&WidthProfile, f64)> = path.style.strokes().filter_map(|stroke| stroke.profile.as_deref()).map(|profile| (profile, profile.max_factor())).collect();
        let mut base = 0;
        let parts = path.geometry.subpaths().iter().enumerate().filter(|_| path.shape.is_none() || selected.is_some()).map(|(s, subpath)| {
            let part = Thinning::new(subpath, base, &profiles, |i| selected.is_none_or(|selected| selected.contains(&AnchorRef { subpath: s as u32, anchor: i as u32 })));
            base += subpath.segment_count() as u32;
            part
        }).collect();
        Self { path: path.clone(), parts, ready: 0 }
    }
    pub fn path(&self) -> &PathItem { &self.path }
    pub fn removable(&self) -> bool { self.parts.iter().any(|part| part.nodes.iter().any(|node| node.removable)) }
    pub fn advance(&mut self, quota: &mut usize) -> bool {
        while let Some(part) = self.parts.get_mut(self.ready) {
            if !part.advance(quota) { return false; }
            self.ready += 1;
        }
        true
    }
    pub fn at(&self, amount: f64) -> Option<PathItem> {
        let thinned: Vec<Option<Thinned>> = self.parts.iter().map(|part| part.at(amount)).collect();
        if thinned.iter().all(Option::is_none) { return None; }
        let subpaths = thinned.iter().zip(&self.parts).map(|(thinned, part)| thinned.as_ref().map_or_else(|| part.subpath.clone(), |thinned| thinned.subpath.clone())).collect();
        let geometry = PathGeometry::new(subpaths).ok()?;
        let widths = |stroke: &Stroke, profile: &WidthProfile| {
            let (mut knots, mut base) = (Vec::new(), 0);
            let widest = profile.max_factor();
            for (thinned, part) in thinned.iter().zip(&self.parts) {
                let tolerance = (widest * WIDTH_TOLERANCE).min(part.moved(amount) / (stroke.width * 0.5));
                match thinned {
                    Some(thinned) => part.widths(&thinned.spans, profile, tolerance, base, &mut knots),
                    None => {
                        let whole: Vec<_> = (0..part.subpath.segment_count()).map(|i| (i, i + 1, None)).collect();
                        part.widths(&whole, profile, tolerance, base, &mut knots);
                    }
                }
                base += thinned.as_ref().map_or(part.subpath.segment_count(), |thinned| thinned.spans.len()) as u32;
            }
            WidthProfile::new(knots).ok().map(Arc::new)
        };
        let ink = |ip: &InkProfile| {
            let (mut stops, mut base) = (Vec::new(), 0u32);
            let flush = |run: &mut Vec<Origin>, first: u32, stops: &mut Vec<InkStop>| if !run.is_empty() { carry_ink(ip, run, first, None, stops); run.clear(); };
            for (thinned, part) in thinned.iter().zip(&self.parts) {
                let (sub_base, n) = (part.places[0].0, part.subpath.len());
                if let Some(thinned) = thinned {
                    let (mut run, mut run_first) = (Vec::new(), 0u32);
                    for (x, &(from, to, cubic)) in thinned.spans.iter().enumerate() {
                        let dest = base + x as u32;
                        if let Some(c) = cubic {
                            flush(&mut run, run_first, &mut stops);
                            let (src, old): (Vec<_>, Vec<_>) = (from..if to <= from { to + n } else { to }).map(|q| (Origin { segment: sub_base + (q % n) as u32, from: 0., to: 1. }, part.subpath.segment(q % n))).unzip();
                            carry_ink(ip, &src, dest, Some((&old, &[super::correct_line::cubic_seg(c)])), &mut stops);
                        } else { if run.is_empty() { run_first = dest; } run.push(Origin { segment: sub_base + from as u32, from: 0., to: 1. }); }
                    }
                    flush(&mut run, run_first, &mut stops);
                    base += thinned.spans.len() as u32;
                } else {
                    let run: Vec<_> = (0..part.subpath.segment_count() as u32).map(|i| Origin { segment: sub_base + i, from: 0., to: 1. }).collect();
                    carry_ink(ip, &run, base, None, &mut stops);
                    base += run.len() as u32;
                }
            }
            stops
        };
        let entries = self.path.style.entries.iter().map(|entry| Some(match entry {
            PaintEntry::Stroke(stroke) if stroke.profile.is_some() || stroke.ink_profile.is_some() => {
                let mut next = Stroke { profile: match stroke.profile.as_deref() { Some(p) => Some(widths(stroke, p)?), None => None }, ..stroke.clone() };
                if let Some(ip) = stroke.ink_profile.as_deref() { next.set_ink(ink(ip), geometry.segment_count()).ok()?; }
                PaintEntry::Stroke(next)
            }
            other => other.clone(),
        })).collect::<Option<Vec<_>>>()?;
        let mut path = self.path.with_geometry(Arc::new(geometry));
        if self.path.style.strokes().any(|s| s.profile.is_some() || s.ink_profile.is_some()) { path = path.with_style(Arc::new(Style::new(entries))); }
        path.validate().is_ok().then_some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector_stroke::chord_distance;
    use layer_core::authored::vector::{ItemId, LiveShape, Paint, Segment, ShapeKind};
    use layer_core::color::{RgbColor, RgbSpace};

    fn polygon(points: &[[f64; 2]], closed: bool) -> Subpath { Subpath::new(&points.iter().map(|p| Anchor::corner(*p)).collect::<Vec<_>>(), closed) }
    fn item(subpaths: Vec<Subpath>, profile: Option<WidthProfile>) -> PathItem {
        let mut stroke = Stroke::new(Paint::color(RgbColor::new(RgbSpace::Srgb, [0., 0., 0., 1.]).unwrap()), 10.);
        stroke.profile = profile.map(Arc::new);
        PathItem::new(ItemId(1), Arc::new(PathGeometry::new(subpaths).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])))
    }
    fn simplified(path: &PathItem, selected: Option<&BTreeSet<AnchorRef>>) -> PathSimplify {
        let mut simplify = PathSimplify::new(path, selected);
        while !simplify.advance(&mut 500) {}
        simplify
    }
    fn ring(count: usize, radius: impl Fn(usize) -> f64) -> Subpath {
        polygon(&(0..count).map(|i| { let a = i as f64 * std::f64::consts::TAU / count as f64; [radius(i) * a.cos(), radius(i) * a.sin()] }).collect::<Vec<_>>(), true)
    }
    fn round(count: usize, radius: f64) -> Subpath {
        let step = std::f64::consts::TAU / count as f64;
        let handle = radius * 4. / 3. * (step / 4.).tan();
        Subpath::new(&(0..count).map(|i| {
            let (sin, cos) = (i as f64 * step).sin_cos();
            Anchor::new([radius * cos, radius * sin], [handle * sin, -handle * cos], [-handle * sin, handle * cos], AnchorKind::SMOOTH)
        }).collect::<Vec<_>>(), true)
    }
    fn star() -> Subpath {
        let tips: Vec<[f64; 2]> = (0..10).map(|i| { let a = f64::from(i) * std::f64::consts::PI / 5.; let r = if i % 2 == 0 { 60. } else { 30. }; [r * a.sin(), -r * a.cos()] }).collect();
        polygon(&(0..10).flat_map(|i| { let (a, b) = (tips[i], tips[(i + 1) % 10]); (0..4).map(move |k| add(a, scale(sub(b, a), f64::from(k) / 4.))) }).collect::<Vec<_>>(), true)
    }
    fn recorded() -> Vec<Subpath> {
        let mut strokes: Vec<Vec<[f64; 2]>> = Vec::new();
        for record in crate::recording::read(std::fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/wacom-pro-27.capystrokes")).unwrap()).unwrap() {
            let crate::recording::Record::Raw { event, .. } = record else { continue };
            if event.phase == crate::PenPhase::Down { strokes.push(Vec::new()); }
            let p = [f64::from(event.surface_position.x), f64::from(event.surface_position.y)];
            if let Some(stroke) = strokes.last_mut() && event.phase != crate::PenPhase::Hover && stroke.last().is_none_or(|q| distance(*q, p) >= 4.) { stroke.push(p); }
        }
        strokes.into_iter().filter(|stroke| (30..600).contains(&stroke.len())).map(|stroke| polygon(&stroke, false)).collect()
    }
    fn outline(subpath: &Subpath) -> Vec<[f64; 2]> {
        let mut line = vec![subpath.anchor(0).point()];
        for segment in subpath.segments() { segment.flatten(0.01, |p, _| line.push(p)); }
        line
    }
    fn furthest(from: &Subpath, to: &Subpath) -> f64 {
        let line = outline(to);
        outline(from).iter().map(|p| line.windows(2).map(|w| chord_distance(*p, w[0], w[1])).fold(f64::INFINITY, f64::min)).fold(0., f64::max)
    }
    fn only(path: &PathItem) -> &Subpath { &path.geometry.subpaths()[0] }
    fn profile(path: &PathItem) -> &WidthProfile { path.style.strokes().next().unwrap().profile.as_deref().unwrap() }

    #[test]
    fn raising_the_amount_never_adds_points_and_keeps_the_line_within_its_distance() {
        let mut shapes = recorded();
        assert!(shapes.len() > 20);
        shapes.extend([star(), ring(64, |_| 100.), ring(24, |_| 12.), ring(64, |i| 100. + (i * 7919 % 11) as f64 - 5.)]);
        for shape in shapes {
            let path = item(vec![shape.clone()], None);
            let simplify = simplified(&path, None);
            assert!(simplify.at(0.).is_none());
            let mut count = shape.len();
            for step in 1..=20 {
                let amount = f64::from(step) / 20.;
                let Some(thinner) = simplify.at(amount) else { continue };
                assert!(only(&thinner).len() <= count, "{} points became {} at {amount}", count, only(&thinner).len());
                count = only(&thinner).len();
                if step % 5 == 0 {
                    let (moved, allowed) = (furthest(&shape, only(&thinner)), simplify.parts[0].moved(amount));
                    assert!(moved <= allowed * 1.05 + 1e-3, "moved {moved} of {allowed} at {amount}");
                }
            }
            assert!(count < shape.len());
        }
    }

    #[test]
    fn corners_stay_sharp_and_straight_sides_have_no_handles() {
        let path = item(vec![star()], None);
        let simple = simplified(&path, None).at(1.).unwrap();
        assert_eq!(only(&simple).len(), 10);
        assert!(only(&simple).anchors().all(|a| a.kind == AnchorKind::CORNER && a.in_handle() == [0.; 2] && a.out_handle() == [0.; 2]));
        assert!(only(&simple).anchors().all(|a| star().anchors().any(|b| a.point() == b.point())));
    }

    #[test]
    fn corners_beside_a_short_side_stay_sharp() {
        let turn = |a: &Anchor| dot(unit(a.in_handle()), unit(a.out_handle()));
        let step = item(vec![polygon(&[[0., 0.], [0., 10.], [80., 10.], [80., 100.], [-200., 100.], [-200., 0.]], true)], None);
        let simple = simplified(&step, None).at(0.9).unwrap();
        assert_eq!(only(&simple).len(), 5);
        let start = only(&simple).anchors().find(|a| a.point() == [0., 0.]).unwrap();
        assert!(start.kind == AnchorKind::CORNER && turn(start) > -0.95, "{start:?}");
        let hook = item(vec![polygon(&[[-200., 50.], [0., 0.], [-15., 0.], [0., 10.], [200., 10.]], false)], None);
        let last_four = (1..5).map(|anchor| AnchorRef { subpath: 0, anchor }).collect();
        let simple = simplified(&hook, Some(&last_four)).at(0.75).unwrap();
        assert!(only(&simple).len() < 5);
        let cusp = only(&simple).anchors().find(|a| a.point() == [-15., 0.]).unwrap();
        assert!(cusp.kind == AnchorKind::CORNER && cusp.in_handle()[0] >= 0., "{cusp:?}");
    }

    #[test]
    fn closed_curves_stay_smooth_all_the_way_round() {
        for shape in [round(24, 80.), ring(64, |_| 100.)] {
            let simple = simplified(&item(vec![shape.clone()], None), None).at(1.).unwrap();
            assert_eq!(only(&simple).len(), 3);
            assert!(only(&simple).anchors().all(|a| a.kind == AnchorKind::SMOOTH && dot(unit(a.in_handle()), unit(a.out_handle())) < -0.999));
            assert!(furthest(&shape, only(&simple)) < 1.);
        }
    }

    #[test]
    fn smooth_lines_stay_smooth_at_every_amount() {
        let at = |i: usize| { let x = i as f64 * 9. + (i * i % 7) as f64; ([x, (x * 0.03).sin() * 40. + (x * 0.011).cos() * 25.], unit([1., (x * 0.03).cos() * 1.2 - (x * 0.011).sin() * 0.275])) };
        let line = Subpath::new(&(0..40).map(|i| { let (p, along) = at(i); Anchor::new(p, scale(along, -3.), scale(along, 3.), AnchorKind::SMOOTH) }).collect::<Vec<_>>(), false);
        let wave = |count: usize, length: f64, height: f64| Subpath::new(&(0..=count).map(|i| {
            let (x, bend) = (i as f64 * 4., std::f64::consts::TAU / length);
            let along = scale([1., (x * bend).cos() * height * bend], 4. / 3.);
            Anchor::new([x, (x * bend).sin() * height], scale(along, -1.), along, AnchorKind::SMOOTH)
        }).collect::<Vec<_>>(), false);
        for line in [line, wave(300, 240., 60.), wave(150, 80., 50.)] {
            let simplify = simplified(&item(vec![line], None), None);
            assert!(simplify.at(0.5).is_some());
            for step in 1..=200 {
                let Some(simple) = simplify.at(f64::from(step) / 200.) else { continue };
                let n = only(&simple).len();
                for a in only(&simple).anchors().skip(1).take(n - 2) {
                    let ([x, y], [u, v]) = (a.in_handle(), a.out_handle());
                    assert!(dot([x, y], [u, v]) < 0. && (x * v - y * u).abs() < 0.01 * x.hypot(y).max(u.hypot(v)), "a kink at step {step}: {a:?}");
                }
            }
        }
    }

    #[test]
    fn long_straight_lines_and_exact_curves_take_little_work() {
        let straight = polygon(&(0..5000).map(|i| [f64::from(i), 0.]).collect::<Vec<_>>(), false);
        for shape in [straight, round(5000, 900.)] {
            let mut simplify = PathSimplify::new(&item(vec![shape], None), None);
            let mut quota = usize::MAX;
            assert!(simplify.advance(&mut quota));
            let work = usize::MAX - quota;
            assert!(work < 5000 * 200, "{work}");
            assert!(only(&simplify.at(1.).unwrap()).len() <= 3);
        }
    }

    #[test]
    fn widths_at_the_ends_and_in_untouched_subpaths_stay() {
        let knots = |values: &[(u32, f64, f64)]| WidthProfile::new(values.iter().map(|&(segment, t, w)| WidthKnot::new(segment, t, w, w)).collect()).ok();
        let line = polygon(&[[0., 0.], [100., 0.]], false);
        let square = polygon(&[[250., 0.], [300., 0.], [300., 100.], [200., 100.], [200., 0.]], true);
        let path = item(vec![line, square], knots(&[(0, 0., 0.2), (1, 0., 0.2), (2, 0., 1.), (5, 1., 0.2)]));
        let simple = simplified(&path, None).at(1.).unwrap();
        assert_eq!(simple.geometry.subpaths()[1].len(), 4);
        for t in [0., 0.5, 0.99] { assert!((profile(&simple).at(0, t)[0] - 0.2).abs() < 1e-3); }
        let mut points: Vec<[f64; 2]> = (0..20).map(|i| [f64::from(i) * 10., (f64::from(i) * 0.2).sin()]).collect();
        let tip = points[19];
        points.extend([[0., -2.], [4., 3.], [0., 5.], [4., 5.]].map(|jitter| add(tip, scale(jitter, 1. / 256.))));
        let widths: Vec<_> = (0..23).map(|i| (i, 0., 0.8)).chain([(22, 1., 0.)]).collect();
        let simple = simplified(&item(vec![polygon(&points, false)], knots(&widths)), None).at(0.6).unwrap();
        assert_eq!(profile(&simple).at(only(&simple).segment_count() as u32 - 1, 1.), [0.; 2]);
    }

    #[test]
    fn selected_points_change_only_the_stretch_between_them() {
        let shape = round(24, 80.);
        let path = item(vec![shape.clone()], None);
        for chosen in [vec![5, 6, 7, 8, 9], vec![22, 23, 0, 1, 2]] {
            let selected: BTreeSet<AnchorRef> = chosen.iter().map(|&anchor| AnchorRef { subpath: 0, anchor }).collect();
            let simple = simplified(&path, Some(&selected)).at(1.).unwrap();
            assert_eq!(only(&simple).len(), 21);
            let kept: Vec<Anchor> = only(&simple).anchors().copied().collect();
            for (i, anchor) in shape.anchors().enumerate() {
                let i = i as u32;
                let kept = kept.iter().find(|a| a.point() == anchor.point());
                if !chosen.contains(&i) { assert_eq!(kept, Some(anchor)); }
                if i == chosen[0] { assert_eq!(kept.unwrap().in_handle(), anchor.in_handle()); }
                if i == chosen[4] { assert_eq!(kept.unwrap().out_handle(), anchor.out_handle()); }
            }
        }
        for chosen in [vec![3, 4], vec![3, 5, 7]] {
            let selected = chosen.iter().map(|&anchor| AnchorRef { subpath: 0, anchor }).collect();
            assert!(!PathSimplify::new(&path, Some(&selected)).removable());
        }
    }

    #[test]
    fn widths_follow_the_line_with_fewer_width_points() {
        let points: Vec<[f64; 2]> = (0..60).map(|i| { let x = f64::from(i) * 8.; [x, (x * 0.012).sin() * 60. + f64::from(i * 7 % 5) * 0.4] }).collect();
        let width = |i: u32| (f64::from(i) / 59. * std::f64::consts::PI).sin().max(0.);
        let knots = (0..60).map(|i| if i < 59 { WidthKnot::new(i, 0., width(i), width(i) * 0.5) } else { WidthKnot::new(58, 1., 0., 0.) }).collect();
        let far = polygon(&[[0., 300.], [100., 300.], [200., 340.]], false);
        let mut path = item(vec![polygon(&points, false), far.clone()], WidthProfile::new(knots).ok());
        let before = profile(&path).clone();
        let simple = simplified(&path, None).at(0.6).unwrap();
        let after = profile(&simple);
        assert!(only(&simple).len() <= 6);
        assert!(after.knots().len() <= 16, "{} width points", after.knots().len());
        assert_eq!(after.at(0, 0.), [0.; 2]);
        let nearest = |p: [f64; 2]| only(&simple).segments().enumerate().flat_map(|(s, segment): (usize, Segment)| (0..=200).map(move |k| { let t = f64::from(k) / 200.; (distance(segment.point(t), p), s as u32, t) }))
            .min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        for (i, p) in points.iter().enumerate() {
            let (_, segment, t) = nearest(*p);
            let ([l0, r0], [l1, r1]) = (before.at(i.min(58) as u32, if i == 59 { 1. } else { 0. }), after.at(segment, t));
            assert!((l0 - l1).abs() < 0.08 && (r0 - r1).abs() < 0.08, "width at {i}: {l0} {r0} became {l1} {r1}");
        }
        path = item(vec![polygon(&[[0., 0.], [1., 0.], [100., 0.]], false)], WidthProfile::new(vec![WidthKnot::new(0, 0., 0., 0.), WidthKnot::new(1, 1., 1., 1.)]).ok());
        let taper = simplified(&path, None).at(1.).unwrap();
        assert_eq!(only(&taper).len(), 2);
        for (x, width) in [(1., 0.5), (50.5, 0.75)] {
            let t = (0..=1000).map(|k| f64::from(k) / 1000.).min_by(|a, b| { let gap = |t: f64| (only(&taper).segments().next().unwrap().point(t)[0] - x).abs(); gap(*a).total_cmp(&gap(*b)) }).unwrap();
            assert!((profile(&taper).at(0, t)[0] - width).abs() < 0.06);
        }
    }

    #[test]
    fn thin_ink_and_gaps_survive() {
        let widths = |values: &[f64]| WidthProfile::new(values.iter().enumerate().map(|(i, w)| WidthKnot::new(i.min(values.len() - 2) as u32, if i + 1 == values.len() { 1. } else { 0. }, *w, *w)).collect()).ok();
        let line = polygon(&[[0., 0.], [500., 0.], [1000., 0.], [1500., 0.]], false);
        for (middle, ends) in [(0.04, 0.), (0., 0.04)] {
            let simple = simplified(&item(vec![line.clone()], widths(&[ends, middle, ends, 1.])), None).at(1.).unwrap();
            assert_eq!(only(&simple).len(), 2);
            let drawn = profile(&simple).knots();
            assert!(drawn.iter().any(|knot| if middle > 0. { knot.t() < 0.6 && knot.left() >= 0.02 } else { knot.t() > 0. && knot.left() == 0. }), "{drawn:?}");
        }
        let square = polygon(&[[50., 0.], [100., 0.], [100., 100.], [0., 100.], [0., 0.]], true);
        let half = WidthProfile::new(vec![WidthKnot::new(0, 0., 0., 0.), WidthKnot::new(1, 0., 0., 0.), WidthKnot::new(1, 0.1, 1., 1.), WidthKnot::new(4, 1., 1., 1.)]).ok();
        let kept = |widths| simplified(&item(vec![square.clone()], widths), None).at(1.).map_or(5, |path| only(&path).len());
        assert_eq!((kept(half), kept(None)), (5, 4));
    }

    #[test]
    fn live_shapes_and_other_subpaths_are_left_alone() {
        let still = polygon(&[[0., 300.], [100., 300.], [100., 400.]], true);
        let path = item(vec![ring(64, |_| 100.), still.clone()], None);
        let simple = simplified(&path, None).at(1.).unwrap();
        assert_eq!(simple.geometry.subpaths()[1], still);
        let shape = LiveShape { kind: ShapeKind::Polygon { corners: 60 }, center: [0.; 2], size: [200.; 2], rotation: 0. };
        let live = path.with_shape(shape).unwrap();
        assert!(!PathSimplify::new(&live, None).removable());
        assert!(simplified(&live, None).at(1.).is_none());
        let every = (0..60).map(|anchor| AnchorRef { subpath: 0, anchor }).collect();
        let edited = simplified(&live, Some(&every)).at(0.5).unwrap();
        assert!(edited.shape.is_none() && only(&edited).len() < 60);
    }

    #[test]
    fn simplify_carries_ink_without_changing_geometry_or_widths_across_ramps_jumps_curves_and_dense_stops() {
        use layer_core::package::vector_records::MAX_PROPERTY_BYTES;

        let red = [1., 0., 0., 1.];
        let blue = [0., 0., 1., 1.];
        let green = [0., 1., 0., 1.];
        let stop = |segment, t, rgba, flow| InkStop { segment, t, rgba, flow };
        let ink_item = |subpaths: Vec<Subpath>, width: f64, widths: Option<WidthProfile>, stops: Vec<InkStop>| {
            let geom = PathGeometry::new(subpaths).unwrap();
            let mut stroke = Stroke::new(Paint::color(RgbColor::new(RgbSpace::Srgb, red).unwrap()), width);
            stroke.profile = widths.map(Arc::new);
            stroke.set_ink(stops, geom.segment_count()).unwrap();
            PathItem::new(ItemId(1), Arc::new(geom), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])))
        };
        fn ink_of(p: &PathItem) -> &InkProfile { p.style.strokes().next().unwrap().ink_profile.as_deref().unwrap() }
        let near = |actual: InkStop, rgba: [f32; 4], flow: f32| {
            for i in 0..4 { assert!((actual.rgba[i] - rgba[i]).abs() < 2e-3, "ch {i}: actual={actual:?} want={rgba:?}"); }
            assert!((actual.flow - flow).abs() < 2e-3, "flow: actual={actual:?} want={flow}");
        };
        let t_at_frac = |f: f64| 0.5 - ((1.0 - 2.0 * f).asin() / 3.0).sin();

        let two_eq = polygon(&[[0., 0.], [50., 0.], [100., 0.]], false);
        let rising_w = WidthProfile::new(vec![WidthKnot::new(0, 0., 0., 0.), WidthKnot::new(1, 1., 2., 2.)]).unwrap();
        let mut plain_w_stroke = Stroke::new(Paint::color(RgbColor::new(RgbSpace::Srgb, red).unwrap()), 4.);
        plain_w_stroke.profile = Some(Arc::new(rising_w.clone()));
        let plain_w = PathItem::new(ItemId(1), Arc::new(PathGeometry::new(vec![two_eq.clone()]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(plain_w_stroke)])));
        let with_contrast = ink_item(vec![two_eq], 4., Some(rising_w), vec![
            stop(0, 0.0, red, 1.0),
            stop(0, 0.5, blue, 0.0),
            stop(1, 1.0, red, 1.0),
        ]);
        let sw_plain = simplified(&plain_w, None).at(1.).unwrap();
        let sw_ink = simplified(&with_contrast, None).at(1.).unwrap();
        assert_eq!(sw_ink.geometry, sw_plain.geometry);
        assert_eq!(profile(&sw_ink).knots(), profile(&sw_plain).knots());
        assert_eq!(profile(&sw_ink).knots().len(), 2);
        near(ink_of(&sw_ink).at(0, t_at_frac(0.25)), blue, 0.0);

        let sparse = ink_item(vec![polygon(&[[0., 0.], [10., 0.], [100., 0.]], false)], 10., None, vec![
            stop(0, 0.0, red, 0.0),
            stop(1, 1.0, red, 1.0),
        ]);
        let simp_sparse = simplified(&sparse, None).at(1.).unwrap();
        assert_eq!(only(&simp_sparse).len(), 2);
        assert!((ink_of(&simp_sparse).at(0, t_at_frac(0.1)).flow - 0.5).abs() < 2e-3, "{:?}", ink_of(&simp_sparse).at(0, t_at_frac(0.1)));

        let pts_101: Vec<[f64; 2]> = (0..=100).map(|i| [i as f64, 0.]).collect();
        let band_stops = vec![
            stop(0, 0.0, red, 1.0),
            stop(30, 0.0, red, 1.0),
            stop(50, 0.0, blue, 0.0),
            stop(70, 0.0, red, 1.0),
            stop(99, 1.0, red, 1.0),
        ];
        let band_plain = item(vec![polygon(&pts_101, false)], None);
        let band = ink_item(vec![polygon(&pts_101, false)], 10., None, band_stops);
        let sb_plain = simplified(&band_plain, None).at(1.).unwrap();
        let sb_ink = simplified(&band, None).at(1.).unwrap();
        assert_eq!(sb_ink.geometry, sb_plain.geometry);
        assert!(sb_ink.style.strokes().next().unwrap().profile.is_none());
        near(ink_of(&sb_ink).at(0, t_at_frac(0.3)), red, 1.0);
        near(ink_of(&sb_ink).at(0, t_at_frac(0.5)), blue, 0.0);
        near(ink_of(&sb_ink).at(0, t_at_frac(0.7)), red, 1.0);

        let jump_pts = [[0., 0.], [25., 0.], [50., 0.], [75., 0.], [100., 0.]];
        let jump_plain = simplified(&item(vec![polygon(&jump_pts, false)], None), None).at(1.).unwrap();
        let jump_ink = simplified(&ink_item(vec![polygon(&jump_pts, false)], 10., None, vec![
            stop(0, 0.0, red, 1.0),
            stop(1, 1.0, red, 1.0),
            stop(2, 0.0, blue, 0.25),
            stop(3, 1.0, blue, 0.25),
        ]), None).at(1.).unwrap();
        assert_eq!(jump_ink.geometry, jump_plain.geometry);
        near(ink_of(&jump_ink).at(0, 0.25), red, 1.0);
        near(ink_of(&jump_ink).at(0, f64::from(0.5f32.next_down())), red, 1.0);
        near(ink_of(&jump_ink).at(0, 0.5), blue, 0.25);
        near(ink_of(&jump_ink).at(0, 0.75), blue, 0.25);

        let sq_pts = [[50., 0.], [100., 0.], [100., 100.], [0., 100.], [0., 0.]];
        let sq_plain = simplified(&item(vec![polygon(&sq_pts, true)], None), None).at(1.).unwrap();
        let sq_ink = simplified(&ink_item(vec![polygon(&sq_pts, true)], 10., None, vec![
            stop(0, 0.0, red, 1.0),
            stop(4, 1.0, blue, 0.25),
        ]), None).at(1.).unwrap();
        assert_eq!(sq_ink.geometry, sq_plain.geometry);
        assert_eq!(only(&sq_ink).len(), 4);
        let sq_ip = ink_of(&sq_ink);
        near(sq_ip.at(3, f64::from(0.5f32.next_down())), blue, 0.25);
        near(sq_ip.at(3, 0.5), red, 1.0);

        let mut dense_stops: Vec<_> = (0..20_000).map(|i| stop(0, (i as f32 + 0.5) / 20_000., [i as f32 / 20_000., 0., 1. - i as f32 / 20_000., 1.], 1.)).collect();
        dense_stops.push(stop(1, 1.0, green, 0.5));
        let dense_line = ink_item(vec![polygon(&[[0., 0.], [50., 0.], [100., 0.]], false)], 10., None, dense_stops);
        let simp_dense = simplified(&dense_line, None).at(1.).unwrap();
        assert_eq!(only(&simp_dense).len(), 2);
        assert!(ink_of(&simp_dense).stops().len() >= 20_000);
        near(ink_of(&simp_dense).at(0, t_at_frac(0.25)), [0.5, 0., 0.5, 1.], 1.0);

        let arc_pts: Vec<[f64; 2]> = [0.0f64, 0.2, 0.45, 0.8, 1.2, std::f64::consts::FRAC_PI_2].into_iter().map(|a| [100. * a.cos(), 100. * a.sin()]).collect();
        let arc_path = ink_item(vec![polygon(&arc_pts, false)], 10., None, vec![
            stop(0, 0.0, red, 1.0),
            stop(2, 0.0, green, 0.5),
            stop(4, 1.0, blue, 0.0),
        ]);
        let simp_arc = simplified(&arc_path, None).at(1.).unwrap();
        let arc_seg = only(&simp_arc).segment(0);
        let target_p = arc_pts[2];
        let best_t = (0..=1000).map(|k| k as f64 / 1000.).min_by(|a, b| distance(arc_seg.point(*a), target_p).total_cmp(&distance(arc_seg.point(*b), target_p))).unwrap();
        near(ink_of(&simp_arc).at(0, best_t), green, 0.5);

        let untouched_line = polygon(&[[0., 0.], [100., 0.]], false);
        let square_extra = polygon(&[[250., 0.], [300., 0.], [300., 100.], [200., 100.], [200., 0.]], true);
        let two_sub = ink_item(vec![untouched_line, square_extra], 10., None, vec![
            stop(0, 0.0, red, 0.25),
            stop(0, 1.0, green, 0.75),
            stop(1, 0.0, blue, 0.0),
            stop(3, 0.5, red, 1.0),
            stop(5, 1.0, blue, 0.0),
        ]);
        let simp_two = simplified(&two_sub, None).at(1.).unwrap();
        assert_eq!(simp_two.geometry.subpaths()[1].len(), 4);
        near(ink_of(&simp_two).at(0, 0.0), red, 0.25);
        near(ink_of(&simp_two).at(0, 1.0), green, 0.75);
        near(ink_of(&simp_two).at(4, 0.5), blue, 0.0);

        let cap = MAX_PROPERTY_BYTES / 25;
        let full_stops: Vec<_> = (0..cap).map(|i| stop(0, 0.8 * i as f32 / cap as f32, [i as f32 / cap as f32, 0., 1., 1.], 1.)).collect();
        let full_path = ink_item(vec![polygon(&[[0., 0.], [50., 0.], [100., 0.]], false)], 10., None, full_stops);
        assert!(simplified(&full_path, None).at(1.).is_none(), "admission overflow must return None");
    }
}
