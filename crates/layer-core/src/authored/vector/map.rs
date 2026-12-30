use super::{Affine64, Segment, region::Ring};
use crate::authored::text::{StepEntry, StepList, StepOp};

type Point = [f64; 2];
type Net = [[Point; 4]; 4];

pub const CLIP_EDGE: u32 = u32::MAX;
const STRAIGHT: f64 = 1e-9;
const HORIZON: f64 = 64.;
const MAX_PIECES: f64 = 4096.;
const SIGN_DEPTH: u32 = 5;
const FIT_DEPTH: u32 = 12;
const BINOMIAL_2: [f64; 3] = [1., 2., 1.];
const BINOMIAL_3: [f64; 4] = [1., 3., 3., 1.];
const BINOMIAL_5: [f64; 6] = [1., 5., 10., 10., 5., 1.];
const BINOMIAL_6: [f64; 7] = [1., 6., 15., 20., 15., 6., 1.];

fn add(a: Point, b: Point) -> Point { [a[0] + b[0], a[1] + b[1]] }
fn sub(a: Point, b: Point) -> Point { [a[0] - b[0], a[1] - b[1]] }
fn scaled(a: Point, k: f64) -> Point { [a[0] * k, a[1] * k] }
fn lerp(a: Point, b: Point, t: f64) -> Point { [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t] }
fn cross(a: Point, b: Point) -> f64 { a[0] * b[1] - a[1] * b[0] }
fn length(a: Point) -> f64 { a[0].hypot(a[1]) }

fn straight_row(y: f64) -> [Point; 4] { std::array::from_fn(|i| [i as f64 / 3., y]) }
fn blend(top: [Point; 4], bottom: [Point; 4]) -> Net { std::array::from_fn(|j| std::array::from_fn(|i| lerp(top[i], bottom[i], j as f64 / 3.))) }

struct Circle { theta: f64, radius: f64, handle: f64, side: f64 }
impl Circle {
    fn new(bend: f64) -> Option<Self> {
        if bend.abs() < STRAIGHT { return None; }
        let theta = bend.abs() * std::f64::consts::FRAC_PI_2;
        Some(Self { theta, radius: 0.5 / theta.sin(), handle: 4. * (theta / 2.).tan() / 3., side: -bend.signum() })
    }
}

fn edge(y: f64, bend: f64, aspect: f64) -> [Point; 4] {
    let Some(Circle { theta, radius, handle, side }) = Circle::new(bend) else { return straight_row(y) };
    let (sin, cos) = theta.sin_cos();
    let (x, dy) = (handle * radius * cos, side * handle * radius * sin / aspect);
    [[0., y], [x, y + dy], [1. - x, y + dy], [1., y]]
}

fn arc(bend: f64, aspect: f64) -> Net {
    let Some(Circle { theta, radius, handle, side }) = Circle::new(bend) else { return blend(straight_row(0.), straight_row(1.)) };
    let center = if bend > 0. { aspect + radius * theta.cos() } else { -radius * theta.cos() };
    std::array::from_fn(|j| {
        let v = j as f64 / 3.;
        let distance = radius + aspect * if bend > 0. { 1. - v } else { v };
        let end = |angle: f64| {
            let (sin, cos) = angle.sin_cos();
            ([0.5 + distance * sin, (center + side * distance * cos) / aspect], [cos, -side * sin / aspect])
        };
        let ((from, leaving), (to, arriving)) = (end(-theta), end(theta));
        [from, add(from, scaled(leaving, handle * distance)), sub(to, scaled(arriving, handle * distance)), to]
    })
}

fn bend_net(style: u8, vertical: bool, bend: f64, [mut hd, mut vd]: [f64; 2], mut aspect: f64) -> Option<Net> {
    if vertical {
        aspect = aspect.recip();
        std::mem::swap(&mut hd, &mut vd);
    }
    let flat = blend(straight_row(0.), straight_row(1.));
    let shifted = |by: &dyn Fn(usize, usize) -> Point| -> Net { std::array::from_fn(|j| std::array::from_fn(|i| add(flat[j][i], by(i, j)))) };
    let inner = |k: usize| k == 1 || k == 2;
    let out = |k: usize| 2. * k as f64 - 3.;
    let mut net = match style {
        0 if bend == 0. && hd == 0. && vd == 0. => flat,
        1 => arc(bend, aspect),
        2 => blend(straight_row(0.), edge(1., -bend, aspect)),
        3 => blend(edge(0., bend, aspect), straight_row(1.)),
        4 => std::array::from_fn(|j| edge(j as f64 / 3., bend, aspect)),
        5 => blend(edge(0., bend, aspect), edge(1., -bend, aspect)),
        6 | 7 => {
            let (round, outer, next) = if style == 6 { (arc(-bend, aspect), 3, 2) } else { (arc(bend, aspect), 0, 1) };
            let mut net = flat;
            net[outer] = round[outer];
            (net[next][0], net[next][3]) = (round[next][0], round[next][3]);
            net
        }
        8 => shifted(&|i, _| [0., if inner(i) { 2. * bend * out(i) } else { 0. }]),
        9 => shifted(&|i, j| [0., if inner(i) && inner(j) { -4. * bend / 3. * out(i) } else { 0. }]),
        10 => shifted(&|i, j| [0., if inner(i) { -(4. * j as f64 / 3. - 2.) * bend * out(i) } else { 0. }]),
        11 => shifted(&|i, _| [0., if i < 2 { 2. * bend } else { 0. }]),
        12 => shifted(&|i, j| if inner(i) && inner(j) { [out(i) * 2. * bend / 3., out(j) * 2. * bend / 3.] } else { [0.; 2] }),
        13 | 14 => {
            let side = if style == 13 { 1. } else { -1. };
            shifted(&|i, j| match (inner(i), inner(j)) {
                (true, true) => [side * out(i) * bend / 9., out(j) * bend / 9.],
                (true, false) => [0., out(j) * bend / 9.],
                (false, true) => [side * out(i) * bend / 9., 0.],
                (false, false) => [0.; 2],
            })
        }
        15 => {
            let turns = if bend >= 0. { [[1., 0.], [0., 1.], [0., -1.], [-1., 0.]] } else { [[0., 1.], [-1., 0.], [1., 0.], [0., -1.]] };
            shifted(&|i, j| if inner(i) && inner(j) { scaled(turns[(j - 1) * 2 + i - 1], bend.abs()) } else { [0.; 2] })
        }
        _ => return None,
    };
    let middle = |a: Point, b: Point| lerp(a, b, 0.5);
    let (top, bottom) = (middle(net[0][0], net[0][3]), middle(net[3][0], net[3][3]));
    for i in 0..4 {
        let (above, below) = (scaled(sub(net[0][i], top), -vd), scaled(sub(net[3][i], bottom), vd));
        for (j, row) in net.iter_mut().enumerate() { row[i] = add(row[i], lerp(above, below, j as f64 / 3.)); }
        let center = middle(net[0][i], net[3][i]);
        for row in &mut net { row[i] = lerp(center, row[i], 1. + hd * (2. * i as f64 / 3. - 1.)); }
    }
    Some(if vertical { std::array::from_fn(|j| std::array::from_fn(|i| { let [x, y] = net[i][j]; [y, x] })) } else { net })
}

fn weights(t: f64) -> [f64; 4] {
    let s = 1. - t;
    [s * s * s, 3. * t * s * s, 3. * t * t * s, t * t * t]
}
fn slopes(t: f64) -> [f64; 4] {
    let s = 1. - t;
    [-3. * s * s, 3. * s * s - 6. * s * t, 6. * s * t - 3. * t * t, 3. * t * t]
}
fn tensor(net: &Net, u: [f64; 4], v: [f64; 4]) -> Point {
    let mut out = [0.; 2];
    for (row, v) in net.iter().zip(v) { for (point, u) in row.iter().zip(u) { out = add(out, scaled(*point, u * v)); } }
    out
}
fn sub_curve(c: [Point; 4], [a, b]: [f64; 2]) -> [Point; 4] {
    let polar = |r: f64, s: f64, t: f64| {
        let first = [lerp(c[0], c[1], r), lerp(c[1], c[2], r), lerp(c[2], c[3], r)];
        lerp(lerp(first[0], first[1], s), lerp(first[1], first[2], s), t)
    };
    [polar(a, a, a), polar(a, a, b), polar(a, b, b), polar(b, b, b)]
}
fn transposed(net: &Net) -> Net { std::array::from_fn(|j| std::array::from_fn(|i| net[i][j])) }
fn sub_net(net: &Net, u: [f64; 2], v: [f64; 2]) -> Net { transposed(&transposed(&net.map(|row| sub_curve(row, u))).map(|column| sub_curve(column, v))) }
fn second(a: Point, b: Point, c: Point) -> f64 { length(add(sub(a, scaled(b, 2.)), c)) }

fn area_signs(net: &Net) -> [f64; 36] {
    let across: [[Point; 3]; 4] = std::array::from_fn(|j| std::array::from_fn(|i| sub(net[j][i + 1], net[j][i])));
    let down: [[Point; 4]; 3] = std::array::from_fn(|j| std::array::from_fn(|i| sub(net[j + 1][i], net[j][i])));
    let mut out = [0.; 36];
    for (j, row) in across.iter().enumerate() { for (i, a) in row.iter().enumerate() {
        for (l, row) in down.iter().enumerate() { for (k, b) in row.iter().enumerate() {
            out[(j + l) * 6 + i + k] += BINOMIAL_2[i] * BINOMIAL_3[k] / BINOMIAL_5[i + k] * BINOMIAL_3[j] * BINOMIAL_2[l] / BINOMIAL_5[j + l] * cross(*a, *b);
        } }
    } }
    out
}
fn keeps_side(net: &Net, side: f64, depth: u32) -> bool {
    let areas = area_signs(net);
    let least = -1e-12 * areas.iter().fold(0., |most: f64, a| most.max(a.abs()));
    if areas.iter().all(|a| a * side >= least) { return true; }
    if depth == SIGN_DEPTH || [0, 5, 30, 35].iter().any(|at| areas[*at] * side < least) { return false; }
    [[0., 0.5], [0.5, 1.]].iter().all(|v| [[0., 0.5], [0.5, 1.]].iter().all(|u| keeps_side(&sub_net(net, *u, *v), side, depth + 1)))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Patches { rect: [f64; 4], breaks: [Box<[f64]>; 2], controls: Box<[Point]> }

#[derive(Clone, Debug, PartialEq)]
pub struct MapMesh { pub columns: Vec<f64>, pub rows: Vec<f64>, pub positions: Vec<Point> }

struct Span { patch: usize, range: [f64; 2], source: [f64; 2] }

fn rect_ok([x, y, w, h]: [f64; 4]) -> bool {
    x.is_finite() && y.is_finite() && w > 0. && h > 0. && (x + w).is_finite() && (y + h).is_finite()
}

impl Patches {
    fn new(rect: [f64; 4], breaks: [Box<[f64]>; 2], controls: Box<[Point]>) -> Option<Self> {
        if !rect_ok(rect) { return None; }
        if breaks[0].len() < 2 || breaks[1].len() < 2 || controls.len() != (3 * breaks[0].len() - 2) * (3 * breaks[1].len() - 2) { return None; }
        if controls.iter().flatten().any(|v| !v.is_finite()) { return None; }
        for axis in 0..2 {
            if breaks[axis].windows(2).any(|b| !((b[1] - b[0]) * rect[axis + 2]).recip().is_finite()) { return None; }
        }
        Some(Self { rect, breaks, controls })
    }
    fn cells(&self, axis: usize) -> usize { self.breaks[axis].len() - 1 }
    fn net(&self, [i, j]: [usize; 2]) -> Net {
        let stride = 3 * self.cells(0) + 1;
        std::array::from_fn(|l| std::array::from_fn(|k| self.controls[(3 * j + l) * stride + 3 * i + k]))
    }
    fn unit(&self, axis: usize, value: f64) -> f64 { (value - self.rect[axis]) / self.rect[axis + 2] }
    fn source(&self, axis: usize, unit: f64) -> f64 { self.rect[axis] + unit * self.rect[axis + 2] }
    fn cell(&self, axis: usize, unit: f64) -> usize { self.breaks[axis][1..self.cells(axis)].partition_point(|b| *b <= unit) }
    fn local(&self, axis: usize, cell: usize, unit: f64) -> f64 { (unit - self.breaks[axis][cell]) / (self.breaks[axis][cell + 1] - self.breaks[axis][cell]) }
    fn size(&self, axis: usize, cell: usize) -> f64 { (self.breaks[axis][cell + 1] - self.breaks[axis][cell]) * self.rect[axis + 2] }
    fn place(&self, p: Point) -> ([usize; 2], [f64; 2]) {
        let units = [self.unit(0, p[0]), self.unit(1, p[1])];
        let cells = [self.cell(0, units[0]), self.cell(1, units[1])];
        (cells, [self.local(0, cells[0], units[0]), self.local(1, cells[1], units[1])])
    }
    fn map(&self, p: Point) -> Point {
        let (cells, [u, v]) = self.place(p);
        tensor(&self.net(cells), weights(u), weights(v))
    }
    fn partials(&self, p: Point) -> [Point; 2] {
        let (cells, [u, v]) = self.place(p);
        let net = self.net(cells);
        [scaled(tensor(&net, slopes(u), weights(v)), self.size(0, cells[0]).recip()), scaled(tensor(&net, weights(u), slopes(v)), self.size(1, cells[1]).recip())]
    }
    fn spans(&self, axis: usize, [from, to]: [f64; 2]) -> Vec<Span> {
        let [from_unit, to_unit] = [from, to].map(|value| self.unit(axis, value));
        (self.cell(axis, from_unit)..=self.cell(axis, to_unit)).map(|patch| {
            let last = self.cells(axis) - 1;
            let ends = [if patch == 0 { from_unit } else { self.breaks[axis][patch].max(from_unit) }, if patch == last { to_unit } else { self.breaks[axis][patch + 1].min(to_unit) }];
            Span { patch, range: ends.map(|unit| self.local(axis, patch, unit)), source: ends.map(|unit| self.source(axis, unit)) }
        }).filter(|span| span.source[1] > span.source[0]).collect()
    }
    fn parts(&self, [x0, y0, x1, y1]: [f64; 4]) -> Vec<(Span, Span)> {
        let columns = || self.spans(0, [x0, x1]);
        self.spans(1, [y0, y1]).into_iter().flat_map(|row| columns().into_iter().map(move |column| (column, Span { patch: row.patch, range: row.range, source: row.source }))).collect()
    }
    fn cuts(&self, from: Point, to: Point) -> Vec<f64> {
        let mut cuts: Vec<f64> = (0..2).flat_map(|axis| {
            let ends = [self.unit(axis, from[axis]), self.unit(axis, to[axis])];
            self.breaks[axis][1..self.cells(axis)].iter().map(move |at| (at - ends[0]) / (ends[1] - ends[0])).filter(|t| *t > 0. && *t < 1.)
        }).collect();
        cuts.sort_by(f64::total_cmp);
        cuts.push(1.);
        cuts
    }
    fn line(&self, from: Point, to: Point, tolerance: f64, mut emit: impl FnMut(Point)) {
        let mut start = 0.;
        for end in self.cuts(from, to) {
            let (a, b) = (lerp(from, to, start), lerp(from, to, end));
            let (cells, _) = self.place(lerp(a, b, 0.5));
            let range = |axis: usize| [a, b].map(|p| self.local(axis, cells[axis], self.unit(axis, p[axis])));
            let net = sub_net(&self.net(cells), range(0), range(1));
            let mut curve = [[0.; 2]; 7];
            for (j, row) in net.iter().enumerate() { for (i, point) in row.iter().enumerate() {
                curve[i + j] = add(curve[i + j], scaled(*point, BINOMIAL_3[i] * BINOMIAL_3[j] / BINOMIAL_6[i + j]));
            } }
            let turn = curve.windows(3).map(|w| second(w[0], w[1], w[2])).fold(0., f64::max);
            let pieces = (30. / 8. * turn / tolerance).sqrt().ceil().clamp(1., MAX_PIECES) as usize;
            for piece in 1..=pieces { emit(self.map(lerp(a, b, piece as f64 / pieces as f64))); }
            start = end;
        }
    }
    fn stretch(&self, bounds: [f64; 4]) -> f64 {
        self.parts(bounds).iter().map(|(column, row)| {
            let net = sub_net(&self.net([column.patch, row.patch]), column.range, row.range);
            let steepest = |net: &Net, size: f64| net.iter().flat_map(|row| row.windows(2)).map(|w| length(sub(w[1], w[0]))).fold(0., f64::max) * 3. / size;
            steepest(&net, column.source[1] - column.source[0]).hypot(steepest(&transposed(&net), row.source[1] - row.source[0]))
        }).fold(0., f64::max)
    }
    fn one_to_one(&self, bounds: [f64; 4]) -> bool {
        let mut side = 0.;
        for (column, row) in self.parts(bounds) {
            let net = sub_net(&self.net([column.patch, row.patch]), column.range, row.range);
            let area: f64 = area_signs(&net).iter().sum();
            if side == 0. { side = area.signum(); }
            if area * side <= 0. || !keeps_side(&net, side, 0) { return false; }
        }
        let [x0, y0, x1, y1] = bounds;
        let reach = self.stretch(bounds) * (x1 - x0).hypot(y1 - y0);
        let mut outline = Vec::new();
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        for at in 0..4 { self.line(corners[at], corners[(at + 1) % 4], reach / 4096., |p| outline.push(p)); }
        is_simple(&outline)
    }
    pub fn mesh(&self, bounds: [f64; 4], tolerance: f64) -> MapMesh {
        let [x0, y0, x1, y1] = bounds;
        let (across, down) = (self.spans(0, [x0, x1]), self.spans(1, [y0, y1]));
        let mut counts = [vec![1.; across.len()], vec![1.; down.len()]];
        for (i, column) in across.iter().enumerate() { for (j, row) in down.iter().enumerate() {
            let net = sub_net(&self.net([column.patch, row.patch]), column.range, row.range);
            let turn = |net: &Net| net.iter().flat_map(|row| row.windows(3)).map(|w| second(w[0], w[1], w[2])).fold(0., f64::max) * 6.;
            let twist = net.windows(2).flat_map(|rows| (0..3).map(move |i| length(sub(sub(rows[1][i + 1], rows[1][i]), sub(rows[0][i + 1], rows[0][i]))))).fold(0., f64::max) * 9.;
            let need = |turn: f64| (3. * turn / (8. * tolerance)).sqrt().ceil().clamp(1., MAX_PIECES);
            let (mut n, mut m) = (need(turn(&net)), need(turn(&transposed(&net))));
            let short = (3. * twist / (4. * tolerance) / (n * m)).sqrt();
            if short > 1. { (n, m) = ((n * short).ceil().min(MAX_PIECES), (m * short).ceil().min(MAX_PIECES)); }
            (counts[0][i], counts[1][j]) = (f64::max(counts[0][i], n), f64::max(counts[1][j], m));
        } }
        let places = |spans: &[Span], counts: &[f64]| -> Vec<f64> {
            spans.iter().take(1).map(|span| span.source[0]).chain(spans.iter().zip(counts).flat_map(|(span, count)| {
                (1..=*count as usize).map(move |k| span.source[0] + (span.source[1] - span.source[0]) * k as f64 / count)
            })).collect()
        };
        let (columns, rows) = (places(&across, &counts[0]), places(&down, &counts[1]));
        let positions = rows.iter().flat_map(|y| columns.iter().map(move |x| self.map([*x, *y]))).collect();
        MapMesh { columns, rows, positions }
    }
}

fn is_simple(outline: &[Point]) -> bool {
    let count = outline.len();
    let side = |a: Point, b: Point, c: Point| cross(sub(b, a), sub(c, a));
    (0..count).all(|i| {
        let (a, b) = (outline[i], outline[(i + 1) % count]);
        (i + 2..count).filter(|j| (j + 1) % count != i).all(|j| {
            let (c, d) = (outline[j], outline[(j + 1) % count]);
            side(a, b, c) * side(a, b, d) > 0. || side(c, d, a) * side(c, d, b) > 0.
                || a[0].max(b[0]) < c[0].min(d[0]) || c[0].max(d[0]) < a[0].min(b[0]) || a[1].max(b[1]) < c[1].min(d[1]) || c[1].max(d[1]) < a[1].min(b[1])
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Homography { pub matrix: [f64; 9], pub least: f64 }
impl Homography {
    pub fn new([x, y, w, h]: [f64; 4], corners: [Point; 4]) -> Option<Self> {
        if !rect_ok([x, y, w, h]) || (0..4).any(|i| cross(sub(corners[(i + 1) % 4], corners[i]), sub(corners[(i + 2) % 4], corners[(i + 1) % 4])) <= 0.) { return None; }
        let [p0, p1, p2, p3] = corners;
        let (d1, d2, d3) = (sub(p1, p2), sub(p3, p2), sub(add(p0, p2), add(p1, p3)));
        let whole = cross(d1, d2);
        let (g, k) = (cross(d3, d2) / whole, cross(d1, d3) / whole);
        let columns = [add(sub(p1, p0), scaled(p1, g)), add(sub(p3, p0), scaled(p3, k)), p0];
        let (g, k) = (g / w, k / h);
        let start = 1. - g * x - k * y;
        let across = |axis: usize| {
            let (a, b) = (columns[0][axis] / w, columns[1][axis] / h);
            [a, b, columns[2][axis] - a * x - b * y]
        };
        let ([a, b, c], [d, e, f]) = (across(0), across(1));
        let map = Self { matrix: [a, b, c, d, e, f, g, k, start], least: 0. };
        let weights = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|p| map.weight(p));
        let least = weights.into_iter().fold(f64::INFINITY, f64::min);
        (map.matrix.iter().all(|v| v.is_finite()) && weights.iter().all(|wt| wt.is_finite() && *wt > 0.) && least / HORIZON > 0.)
            .then_some(Self { least: least / HORIZON, ..map })
    }
    pub fn weight(&self, [x, y]: Point) -> f64 { let [.., g, h, i] = self.matrix; g * x + h * y + i }
    fn nearest_drawn(&self, p: Point) -> Point {
        let ([.., g, h, _], missing) = (self.matrix, self.least - self.weight(p));
        if missing > 0. { add(p, scaled([g, h], missing / (g * g + h * h))) } else { p }
    }
    fn project(&self, [x, y]: Point) -> Point {
        let [a, b, c, d, e, f, ..] = self.matrix;
        scaled([a * x + b * y + c, d * x + e * y + f], self.weight([x, y]).recip())
    }
    fn along(&self, at: Point, [dx, dy]: Point) -> Point {
        let [a, b, _, d, e, _, g, h, _] = self.matrix;
        scaled(sub([a * dx + b * dy, d * dx + e * dy], scaled(self.project(at), g * dx + h * dy)), self.weight(at).recip())
    }
    pub fn inverse(&self) -> Option<[f64; 9]> { crate::Projective::invert(self.matrix) }
    fn clip(&self, ring: &Ring) -> Ring {
        let count = ring.points.len();
        let mut out = Ring::new(Vec::with_capacity(count + 2), Vec::with_capacity(count + 2));
        for at in 0..count {
            let (a, b) = (ring.points[at], ring.points[(at + 1) % count]);
            let (from, to) = (self.weight(a) - self.least, self.weight(b) - self.least);
            let id = ring.edge_ids.get(at).copied().unwrap_or(0);
            let crossing = || lerp(a, b, from / (from - to));
            let mut push = |p, id| { out.points.push(p); out.edge_ids.push(id); };
            match (from >= 0., to >= 0.) {
                (true, true) => push(a, id),
                (true, false) => { push(a, id); push(crossing(), CLIP_EDGE); }
                (false, true) => push(crossing(), id),
                (false, false) => (),
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlaneMap { Affine(Affine64), Perspective(Homography), Patches(Patches) }

impl PlaneMap {
    pub fn new(op: &StepOp) -> Option<Self> {
        Some(match op {
            StepOp::Affine(affine) => Self::Affine(*affine),
            StepOp::Bend { style, vertical, bend, hd, vd, rect } => {
                let [x, y, w, h] = *rect;
                let net = bend_net(*style, *vertical, *bend, [*hd, *vd], h / w)?;
                let controls: Box<[Point]> = net.iter().flatten().map(|[u, v]| [x + u * w, y + v * h]).collect();
                Self::Patches(Patches::new(*rect, [[0., 1.].into(), [0., 1.].into()], controls)?)
            }
            StepOp::Perspective { rect, corners } => Self::Perspective(Homography::new(*rect, *corners)?),
            StepOp::Grid { rect, u, v, controls } => Self::Patches(Patches::new(*rect, [u.clone(), v.clone()], controls.clone())?),
        })
    }

    pub fn of(steps: Option<&StepList>) -> Option<Vec<Self>> {
        steps.iter().flat_map(|steps| steps.entries.iter()).filter_map(|entry| match entry { StepEntry::Map { op, .. } => Some(Self::new(op)), _ => None }).collect()
    }

    pub fn map(&self, p: Point) -> Option<Point> {
        if let Self::Perspective(plane) = self && plane.weight(p) < plane.least { return None; }
        self.map_nearest_drawn(p)
    }
    pub fn map_nearest_drawn(&self, p: Point) -> Option<Point> {
        let mapped = self.place(if let Self::Perspective(plane) = self { plane.nearest_drawn(p) } else { p });
        mapped.iter().all(|v| v.is_finite()).then_some(mapped)
    }

    pub fn unmap(&self, p: Point, bounds: [f64; 4]) -> Option<Point> {
        match self {
            Self::Affine(affine) => affine.inverse().map(|inverse| inverse.map(p)),
            Self::Perspective(plane) => {
                let [a, b, c, d, e, f, g, h, i] = plane.inverse()?;
                let weight = g * p[0] + h * p[1] + i;
                let source = scaled([a * p[0] + b * p[1] + c, d * p[0] + e * p[1] + f], weight.recip());
                (source.iter().all(|v| v.is_finite()) && plane.weight(source) >= plane.least).then_some(source)
            }
            Self::Patches(patches) => {
                let near = patches.stretch(bounds) * (bounds[2] - bounds[0]).max(bounds[3] - bounds[1]) / 64.;
                let mut source = patches.mesh(bounds, near).source_at(p)?;
                for _ in 0..8 {
                    let ([across, down], miss) = (patches.partials(source), sub(p, patches.map(source)));
                    let area = cross(across, down);
                    if area == 0. || length(miss) < 1e-9 { break; }
                    source = add(source, [cross(miss, down) / area, cross(across, miss) / area]);
                }
                source.iter().all(|v| v.is_finite()).then_some(source)
            }
        }
    }

    pub fn stretch(&self, [x0, y0, x1, y1]: [f64; 4]) -> f64 {
        const LEAST: f64 = 1e-3;
        let bounds = [x0 - LEAST, y0 - LEAST, x1 + LEAST, y1 + LEAST];
        match self {
            Self::Affine(affine) => affine.max_scale(),
            Self::Patches(patches) => patches.stretch(bounds),
            Self::Perspective(plane) => {
                let [x0, y0, x1, y1] = bounds;
                let drawn = plane.clip(&Ring::simple(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]])).points;
                let least = drawn.iter().map(|p| plane.weight(*p)).fold(f64::INFINITY, f64::min);
                let steepest = |axis: Point| drawn.iter().map(|p| length(scaled(plane.along(*p, axis), plane.weight(*p).powi(2)))).fold(0., f64::max);
                steepest([1., 0.]).hypot(steepest([0., 1.])) / (least * least)
            }
        }
    }

    pub fn one_to_one(&self, bounds: [f64; 4]) -> bool { if let Self::Patches(patches) = self { patches.one_to_one(bounds) } else { true } }

    pub fn jacobian(&self, at: Point) -> Option<Affine64> {
        if let Self::Perspective(plane) = self && plane.weight(at) < plane.least { return None; }
        let u = self.along(at, [1., 0.]);
        let v = self.along(at, [0., 1.]);
        let j = Affine64([u[0], u[1], v[0], v[1], 0., 0.]);
        j.validate().ok().map(|()| j)
    }

    pub fn map_ring(&self, ring: &Ring, tolerance: f64) -> Ring {
        match self {
            Self::Affine(affine) => ring.map_affine(*affine),
            Self::Perspective(plane) => {
                let mut ring = plane.clip(ring);
                for p in &mut ring.points { *p = plane.project(*p); }
                ring
            }
            Self::Patches(patches) => {
                let count = ring.points.len();
                let mut out = Ring::new(Vec::with_capacity(count * 2), Vec::with_capacity(count * 2));
                for at in 0..count {
                    let id = ring.edge_ids.get(at).copied().unwrap_or(0);
                    let mut last = patches.map(ring.points[at]);
                    patches.line(ring.points[at], ring.points[(at + 1) % count], tolerance, |p| {
                        out.points.push(std::mem::replace(&mut last, p));
                        out.edge_ids.push(id);
                    });
                }
                out
            }
        }
    }

    pub fn map_curves(&self, contour: &[Segment], tolerance: f64) -> Vec<Segment> {
        let mut out: Vec<Segment> = Vec::with_capacity(contour.len());
        let straight = |from: Point, to: Point| Segment { from, control: [from, to], to };
        for segment in contour {
            for piece in self.pieces(segment) {
                let start = out.len();
                self.fit(&piece, tolerance, 0, &mut out);
                if let Some(last) = start.checked_sub(1).map(|at| out[at].to) && length(sub(last, out[start].from)) > 1e-9 {
                    let joint = straight(last, out[start].from);
                    out.insert(start, joint);
                }
            }
        }
        if let (Some(first), Some(last)) = (out.first(), out.last()) && length(sub(last.to, first.from)) > 1e-9 {
            let joint = straight(last.to, first.from);
            out.push(joint);
        }
        out
    }

    fn pieces(&self, segment: &Segment) -> Vec<Segment> {
        let mut cuts = match self {
            Self::Affine(_) => return vec![*segment],
            Self::Perspective(plane) => crossings(segment, &|p| plane.weight(p) - plane.least),
            Self::Patches(patches) => (0..2).flat_map(|axis| patches.breaks[axis][1..patches.cells(axis)].iter().flat_map(move |at| crossings(segment, &|p| patches.unit(axis, p[axis]) - at))).collect(),
        };
        cuts.sort_by(f64::total_cmp);
        let (mut out, mut rest, mut start) = (Vec::with_capacity(cuts.len() + 1), *segment, 0.);
        for cut in cuts {
            if cut - start < 1e-9 || 1. - cut < 1e-9 { continue; }
            let (before, after) = split(&rest, (cut - start) / (1. - start));
            out.push(before);
            (rest, start) = (after, cut);
        }
        out.push(rest);
        if let Self::Perspective(plane) = self { out.retain(|piece| plane.weight(piece.point(0.5)) >= plane.least); }
        out
    }

    fn fit(&self, segment: &Segment, tolerance: f64, depth: u32, out: &mut Vec<Segment>) {
        let line = segment.is_line();
        if line && !matches!(self, Self::Patches(_)) {
            let (from, to) = (self.place(segment.from), self.place(segment.to));
            out.push(Segment { from, control: [from, to], to });
            return;
        }
        let source = |t: f64| if line { lerp(segment.from, segment.to, t) } else { segment.point(t) };
        let leaving = if line { scaled(sub(segment.to, segment.from), 1. / 3.) } else { sub(segment.control[0], segment.from) };
        let arriving = if line { leaving } else { sub(segment.to, segment.control[1]) };
        let (from, to) = (self.place(segment.from), self.place(segment.to));
        let fitted = Segment { from, control: [add(from, self.along(segment.from, leaving)), sub(to, self.along(segment.to, arriving))], to };
        let mapped: [Point; 9] = std::array::from_fn(|k| self.place(source(k as f64 / 8.)));
        let close = mapped.windows(3).enumerate().all(|(k, near)| {
            let (miss, along) = (sub(fitted.point((k + 1) as f64 / 8.), near[1]), sub(near[2], near[0]));
            cross(miss, along).abs() <= tolerance * length(along) && length(miss) <= 8. * tolerance
        });
        if !close && depth < FIT_DEPTH {
            let (before, after) = split(segment, 0.5);
            self.fit(&before, tolerance, depth + 1, out);
            self.fit(&after, tolerance, depth + 1, out);
            return;
        }
        let chord = sub(to, from);
        let flat = line && fitted.control.iter().all(|c| cross(chord, sub(*c, from)).abs() <= tolerance * 0.5 * length(chord));
        out.push(if flat { Segment { control: [from, to], ..fitted } } else { fitted });
    }
    fn place(&self, p: Point) -> Point {
        match self { Self::Affine(affine) => affine.map(p), Self::Perspective(plane) => plane.project(p), Self::Patches(patches) => patches.map(p) }
    }
    pub(super) fn along(&self, at: Point, v: Point) -> Point {
        match self {
            Self::Affine(affine) => affine.map_vector(v),
            Self::Perspective(plane) => plane.along(at, v),
            Self::Patches(patches) => { let [across, down] = patches.partials(at); add(scaled(across, v[0]), scaled(down, v[1])) }
        }
    }
}

impl MapMesh {
    pub fn source_at(&self, p: Point) -> Option<Point> {
        let stride = self.columns.len();
        let source = |at: usize| [self.columns[at % stride], self.rows[at / stride]];
        let mut found: Option<Point> = None;
        for row in 0..self.rows.len().saturating_sub(1) { for column in 0..stride.saturating_sub(1) {
            let a = row * stride + column;
            for triangle in [[a, a + 1, a + stride + 1], [a, a + stride + 1, a + stride]] {
                let [p0, p1, p2] = triangle.map(|at| self.positions[at]);
                let area = cross(sub(p1, p0), sub(p2, p0));
                if area == 0. { continue; }
                let (u, v) = (cross(sub(p, p0), sub(p2, p0)) / area, cross(sub(p1, p0), sub(p, p0)) / area);
                if u < 0. || v < 0. || u + v > 1. { continue; }
                let [s0, s1, s2] = triangle.map(source);
                let hit = add(s0, add(scaled(sub(s1, s0), u), scaled(sub(s2, s0), v)));
                if found.is_none_or(|best| (hit[1], hit[0]) > (best[1], best[0])) { found = Some(hit); }
            }
        } }
        found
    }
}

fn split(segment: &Segment, t: f64) -> (Segment, Segment) {
    if !segment.is_line() { return segment.split(t); }
    let middle = lerp(segment.from, segment.to, t);
    (Segment { from: segment.from, control: [segment.from, middle], to: middle }, Segment { from: middle, control: [middle, segment.to], to: segment.to })
}

fn crossings(segment: &Segment, height: &dyn Fn(Point) -> f64) -> Vec<f64> {
    fn search(q: [f64; 4], [from, to]: [f64; 2], out: &mut Vec<f64>) {
        let turns = q.windows(2).filter(|w| (w[0] >= 0.) != (w[1] >= 0.)).count();
        if turns == 0 { return; }
        let middle = (from + to) * 0.5;
        if to - from < 1e-12 { out.push(middle); return; }
        let half = |a: f64, b: f64| (a + b) * 0.5;
        let (a, b, c) = (half(q[0], q[1]), half(q[1], q[2]), half(q[2], q[3]));
        let (d, e) = (half(a, b), half(b, c));
        search([q[0], a, d, half(d, e)], [from, middle], out);
        search([half(d, e), e, c, q[3]], [middle, to], out);
    }
    let mut out = Vec::new();
    if segment.is_line() {
        let (from, to) = (height(segment.from), height(segment.to));
        if (from >= 0.) != (to >= 0.) { out.push(from / (from - to)); }
    } else {
        search([segment.from, segment.control[0], segment.control[1], segment.to].map(height), [0., 1.], &mut out);
    }
    out
}

pub fn bend_limits(op: &StepOp, bounds: [f64; 4]) -> [f64; 2] {
    let StepOp::Bend { style, vertical, hd, vd, rect, .. } = op else { return [-1., 1.] };
    let fits = |percent: i32| {
        let op = StepOp::Bend { style: *style, vertical: *vertical, bend: f64::from(percent) / 100., hd: *hd, vd: *vd, rect: *rect };
        PlaneMap::new(&op).is_some_and(|map| map.one_to_one(bounds))
    };
    if !fits(0) { return [-1., 1.]; }
    [-1, 1].map(|side| {
        if fits(side * 100) { return f64::from(side); }
        let (mut good, mut bad) = (0, 100);
        while bad - good > 1 { let middle = (good + bad) / 2; if fits(side * middle) { good = middle; } else { bad = middle; } }
        f64::from(side * good) / 100.
    })
}

#[cfg(test)]
#[path = "map_tests.rs"]
mod tests;
