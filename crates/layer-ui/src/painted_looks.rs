use layer_render::{Look, LookRequest, PaintArea, PaintSettle, RegionSource, SnapPoint, look_cells, small_shape};
use std::sync::Arc;

const FINDING_INPUT: u32 = 384;
pub(super) const PAGE_INPUT: u32 = 640;
const LAST_INPUT: u32 = 768;
const CELL: u32 = 16;
const SMALLEST: f64 = 160.0;
const PLACES_PER_SIDE: f64 = 16.0;
const STROKE_ROOM: f64 = 1.4;
const BORDER: f64 = 0.2;
const LEAST_CLOSER: f64 = 1.4;
const RUNNING_OUT: f64 = 0.03;
const SURE: f32 = 1.8;
const SHOW_EARLY: f32 = 1.5;
const STEADY: f32 = 1.0;
const MOST_MOVES: usize = 2;
const MOVED_ROOM: f64 = 0.1;
const KEPT_SQUARES: usize = 8;
const FINE: usize = 4;
const PAINTED_CELL: f32 = 0.3;
const FULLY_PAINTED: f32 = 0.99;
const CERTAIN: f32 = 8.0;
const GROWN: [(usize, usize); 5] = [(0, 2), (1, 0), (1, 1), (1, 2), (2, 0)];
const THINNEST: f32 = 0.8;
const MOST_POINTS: usize = 24;
pub(super) const PAINTED_SHARE: f32 = 0.8;

type Rank = ((bool, bool), f32);
type Ranked = (Rank, usize, Vec<bool>);
fn nearest(value: f64) -> f64 { (value + 0.5).floor() }
fn better(a: Rank, b: Rank) -> bool { a.0.cmp(&b.0).is_gt() || a.0 == b.0 && a.1 > b.1 }
fn moved_enough(was: &[bool], now: &[bool], [w, h]: [usize; 2]) -> bool {
    if w < 3 || h < 3 { return was != now; }
    (0..h - 2).any(|y| (0..w - 2).any(|x| (0..3).all(|dy| (0..3).all(|dx| was[(y + dy) * w + x + dx] != now[(y + dy) * w + x + dx]))))
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
    low: [f32; 2],
    high: [f32; 2],
}
impl Bounds {
    const EMPTY: Self = Self { low: [f32::INFINITY; 2], high: [f32::NEG_INFINITY; 2] };
    fn include(&mut self, low: [f32; 2], high: [f32; 2]) {
        for axis in 0..2 {
            self.low[axis] = self.low[axis].min(low[axis]);
            self.high[axis] = self.high[axis].max(high[axis]);
        }
    }
    fn span(self) -> f32 {
        (self.high[0] - self.low[0]).max(self.high[1] - self.low[1])
    }
    fn middle(self) -> [f32; 2] {
        [0, 1].map(|axis| (self.low[axis] + self.high[axis]) / 2.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Square {
    pub region: [u32; 4],
    pub input: u32,
    pub last: bool,
}
impl Square {
    fn page(extent: [u32; 2]) -> Self { Self { region: [0, 0, extent[0], extent[1]], input: PAGE_INPUT, last: false } }
    fn around(middle: [f32; 2], side: f64, extent: [u32; 2]) -> Self {
        let side = nearest(side) as u32;
        let length = extent.map(|whole| side.min(whole));
        Self { region: [0, 0, length[0], length[1]], input: FINDING_INPUT, last: false }
            .placed([0, 1].map(|axis| f64::from(middle[axis]) - f64::from(length[axis]) / 2.0), extent)
    }
    fn placed(self, corner: [f64; 2], extent: [u32; 2]) -> Self {
        let place = nearest(f64::from(self.region[2].max(self.region[3])) / PLACES_PER_SIDE).max(1.0);
        let start = [0, 1].map(|axis| (nearest(corner[axis] / place) * place).clamp(0.0, f64::from(extent[axis] - self.region[axis + 2])) as u32);
        Self { region: [start[0], start[1], self.region[2], self.region[3]], ..self }
    }
    fn longest(self) -> f32 {
        self.region[2].max(self.region[3]) as f32
    }
    pub fn grid(self) -> [usize; 2] {
        small_shape(self.region[2], self.region[3], self.input / 4).map(|cells| cells as usize)
    }
    fn cell(self) -> [f32; 2] {
        let grid = self.grid();
        [self.region[2] as f32 / grid[0] as f32, self.region[3] as f32 / grid[1] as f32]
    }
    fn contains(self, bounds: Bounds) -> bool {
        bounds.low[0] > bounds.high[0]
            || (0..2).all(|axis| self.region[axis] as f32 <= bounds.low[axis] && bounds.high[axis] <= (self.region[axis] + self.region[axis + 2]) as f32)
    }
    fn cut_off(self, change: &[bool], extent: [u32; 2]) -> [usize; 4] {
        let [w, h] = self.grid();
        let open = [self.region[0] > 0, self.region[1] > 0, self.region[0] + self.region[2] < extent[0], self.region[1] + self.region[3] < extent[1]];
        [
            if open[0] { (0..h).filter(|&y| change[y * w]).count() } else { 0 },
            if open[1] { (0..w).filter(|&x| change[x]).count() } else { 0 },
            if open[2] { (0..h).filter(|&y| change[y * w + w - 1]).count() } else { 0 },
            if open[3] { (0..w).filter(|&x| change[(h - 1) * w + x]).count() } else { 0 },
        ]
    }
    fn runs_out(self, change: &[bool], extent: [u32; 2]) -> bool {
        let [w, h] = self.grid();
        let lost: usize = self.cut_off(change, extent).into_iter().sum();
        if lost == 0 { return false; }
        let mut outline = 0usize;
        for (at, &on) in change.iter().enumerate() {
            if !on { continue; }
            let (x, y) = (at % w, at / w);
            let edge = x > 0 && !change[at - 1] || x + 1 < w && !change[at + 1]
                || y > 0 && !change[at - w] || y + 1 < h && !change[at + w];
            outline += usize::from(edge);
        }
        lost as f64 > RUNNING_OUT * (lost + outline).max(1) as f64
    }
    fn moved_after(self, change: &[bool], bounds: Bounds, extent: [u32; 2]) -> Self {
        let ([w, _], cell, cut) = (self.grid(), self.cell(), self.cut_off(change, extent));
        let mut span = [[usize::MAX, 0]; 2];
        for at in (0..change.len()).filter(|&at| change[at]) {
            let p = [at % w, at / w];
            for axis in 0..2 { (span[axis][0], span[axis][1]) = (span[axis][0].min(p[axis]), span[axis][1].max(p[axis])); }
        }
        if span[0][0] == usize::MAX { return self; }
        let corner = [0, 1].map(|axis| {
            let (base, length) = (f64::from(self.region[axis]), f64::from(self.region[axis + 2]));
            let (near, far) = (base + span[axis][0] as f64 * f64::from(cell[axis]), base + (span[axis][1] + 1) as f64 * f64::from(cell[axis]));
            if cut[axis] > 0 && cut[axis + 2] == 0 { base.min(far.max(f64::from(bounds.high[axis])) + (MOVED_ROOM - 1.0) * length) }
            else if cut[axis + 2] > 0 && cut[axis] == 0 { base.max(near.min(f64::from(bounds.low[axis])) - MOVED_ROOM * length) }
            else { base }
        });
        self.placed(corner, extent)
    }
}

pub(super) fn disc_hits_page(disc: [f32; 3], extent: [u32; 2]) -> bool {
    let [w, h] = extent.map(|edge| edge as f32);
    (disc[0] - disc[0].clamp(0.0, w)).hypot(disc[1] - disc[1].clamp(0.0, h)) < disc[2]
}

fn clamp_inside(point: [f32; 2], extent: [u32; 2]) -> [f32; 2] {
    [0, 1].map(|axis| point[axis].clamp(0.0, (extent[axis] as f32 - 1e-3).max(0.0)))
}

fn clip_segment(a: [f32; 2], b: [f32; 2], extent: [u32; 2]) -> Option<([f32; 2], [f32; 2])> {
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for axis in 0..2 {
        let (d, hi) = (b[axis] - a[axis], extent[axis] as f32);
        if d == 0.0 {
            if a[axis] < 0.0 || a[axis] > hi { return None; }
        } else {
            let (u, v) = (-a[axis] / d, (hi - a[axis]) / d);
            let (lo, hi) = if u < v { (u, v) } else { (v, u) };
            t0 = t0.max(lo);
            t1 = t1.min(hi);
            if t0 > t1 { return None; }
        }
    }
    let at = |t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    Some((at(t0), at(t1)))
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PaintedStroke {
    pub adding: bool,
    pub starts_empty: bool,
    extent: [u32; 2],
    last: [f32; 2],
    segments: Vec<([f32; 2], [f32; 2])>,
    lengths: Vec<f32>,
    discs: Vec<[f32; 3]>,
    bounds: Bounds,
    radius: f32,
}
impl PaintedStroke {
    pub fn new(extent: [u32; 2], adding: bool, disc: [f32; 3]) -> Self {
        let mut stroke = Self {
            adding,
            starts_empty: false,
            extent,
            last: [disc[0], disc[1]],
            segments: Vec::new(),
            lengths: vec![0.0],
            discs: Vec::new(),
            bounds: Bounds::EMPTY,
            radius: 0.0,
        };
        stroke.cover(disc);
        stroke
    }
    pub fn follow(&mut self, path: &[[f32; 2]]) -> bool {
        let mut hit = false;
        for &place in path {
            if let Some((a, b)) = clip_segment(self.last, place, self.extent) {
                let len = (b[0] - a[0]).hypot(b[1] - a[1]);
                if len > 1e-6 {
                    self.lengths.push(*self.lengths.last().unwrap() + len);
                    self.segments.push((a, b));
                    hit = true;
                }
            }
            self.last = place;
        }
        hit
    }
    pub fn cover(&mut self, disc: [f32; 3]) -> bool {
        if !disc_hits_page(disc, self.extent) {
            return false;
        }
        let [x, y, radius] = [disc[0], disc[1], disc[2] / PAINTED_SHARE];
        let [w, h] = self.extent.map(|edge| edge as f32);
        self.discs.push(disc);
        self.bounds.include(
            [(x - radius).clamp(0.0, w), (y - radius).clamp(0.0, h)],
            [(x + radius).clamp(0.0, w), (y + radius).clamp(0.0, h)],
        );
        self.radius = self.radius.max(radius);
        true
    }
    pub fn heap_bytes(&self) -> usize {
        self.segments.len() * std::mem::size_of::<([f32; 2], [f32; 2])>()
            + self.lengths.len() * std::mem::size_of::<f32>()
            + self.discs.len() * std::mem::size_of::<[f32; 3]>()
    }
    fn covers(&self, [x, y]: [f32; 2]) -> bool {
        let near = (self.bounds.low[0]..=self.bounds.high[0]).contains(&x) && (self.bounds.low[1]..=self.bounds.high[1]).contains(&y);
        near && self.discs.iter().any(|disc| (disc[0] - x).hypot(disc[1] - y) <= disc[2])
    }
    fn points(&self, side: f32) -> Vec<[f32; 2]> {
        let lengths = &self.lengths;
        let total = lengths[lengths.len() - 1];
        if total <= 1e-6 {
            return self.discs.get(self.discs.len() / 2).map(|d| vec![clamp_inside([d[0], d[1]], self.extent)]).unwrap_or_default();
        }
        let count = ((total / (self.radius * 1.5).max(side / 20.0)).round_ties_even() as usize + 1).clamp(2, 5);
        (0..count)
            .map(|point| {
                let at = (point as f32 + 0.5) / count as f32 * total;
                let step = lengths.partition_point(|&length| length < at).clamp(1, self.segments.len());
                let (a, b) = self.segments[step - 1];
                let share = (at - lengths[step - 1]) / (lengths[step] - lengths[step - 1]);
                clamp_inside([0, 1].map(|axis| a[axis] + (b[axis] - a[axis]) * share), self.extent)
            })
            .collect()
    }
}

struct Marks {
    square: Square,
    fine: Vec<u8>,
    counts: Vec<[u8; 3]>,
}
impl Marks {
    const NEWEST: usize = 2;
    fn new(square: Square) -> Self {
        let cells = square.grid().iter().product::<usize>();
        Self { square, fine: vec![0; cells * FINE * FINE], counts: vec![[0; 3]; cells] }
    }
    fn add(&mut self, discs: &[[f32; 3]], adding: bool, newest: bool) {
        let (width, grid) = (self.square.grid()[0], self.square.grid().map(|cells| cells * FINE));
        let cell = self.square.cell().map(|cell| cell / FINE as f32);
        let paint = 1 << usize::from(!adding) | u8::from(newest) << Self::NEWEST;
        for &[x, y, radius] in discs {
            let middle = [(x - self.square.region[0] as f32) / cell[0], (y - self.square.region[1] as f32) / cell[1]];
            let reach = cell.map(|cell| (radius.max(THINNEST) / cell).max(0.75));
            let rows = (middle[1] - reach[1]).max(0.0) as usize..((middle[1] + reach[1]).ceil().max(0.0) as usize).min(grid[1]);
            for row in rows {
                let up = (row as f32 + 0.5 - middle[1]) / reach[1];
                let half = (1.0 - up * up).max(0.0).sqrt() * reach[0];
                let from = (middle[0] - half - 0.5).ceil().max(0.0) as usize;
                let to = ((middle[0] + half + 0.5).floor().max(0.0) as usize).min(grid[0]);
                for column in from..to {
                    let was = &mut self.fine[row * grid[0] + column];
                    let now = paint | *was & 1 << Self::NEWEST;
                    if *was != now {
                        for (plane, count) in self.counts[row / FINE * width + column / FINE].iter_mut().enumerate() {
                            *count = *count + (now >> plane & 1) - (*was >> plane & 1);
                        }
                        *was = now;
                    }
                }
            }
        }
    }
    fn share(&self, plane: usize, cell: usize) -> f32 {
        f32::from(self.counts[cell][plane]) / (FINE * FINE) as f32
    }
}

fn add_solid(found: &mut [bool], wanted: impl Fn(usize) -> bool, grid: [usize; 2]) {
    for at in (grid[0]..found.len()).filter(|at| at % grid[0] > 0) {
        let block = [at, at - 1, at - grid[0], at - grid[0] - 1];
        if block.iter().all(|&at| wanted(at)) { block.iter().for_each(|&at| found[at] = true); }
    }
}

fn reached(area: impl Fn(usize) -> bool, seeds: &[bool], [width, height]: [usize; 2]) -> Vec<bool> {
    let mut found = seeds.to_vec();
    let mut open: Vec<usize> = (0..seeds.len()).filter(|&at| seeds[at]).collect();
    while let Some(at) = open.pop() {
        let (x, y) = (at % width, at / width);
        let around = [(x > 0, at.wrapping_sub(1)), (x + 1 < width, at + 1), (y > 0, at.wrapping_sub(width)), (y + 1 < height, at + width)];
        for (_, next) in around.into_iter().filter(|(inside, _)| *inside) {
            if !found[next] && area(next) {
                found[next] = true;
                open.push(next);
            }
        }
    }
    found
}

fn grown(cells: &[bool], [width, height]: [usize; 2]) -> Vec<bool> {
    let mut found = cells.to_vec();
    for (x, y) in (0..cells.len()).filter(|&at| cells[at]).map(|at| (at % width, at / width)) {
        for (down, across) in GROWN {
            for row in [y.checked_sub(down), Some(y + down).filter(|&row| row < height)].into_iter().flatten() {
                for column in [x.checked_sub(across), Some(x + across).filter(|&column| column < width)].into_iter().flatten() {
                    found[row * width + column] = true;
                }
            }
        }
    }
    found
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Question {
    pub square: Square,
    pub points: Vec<SnapPoint>,
    pub marks: [Vec<f32>; 2],
}
impl Question {
    pub fn into_request(self, id: u64, stroke: u64, source: RegionSource, previous: Option<Arc<layer_core::Selection>>) -> LookRequest {
        let ([w4, h4], [vw, vh]) = (look_cells(self.square.region[2], self.square.region[3], self.square.input).map(|n| n as usize), self.square.grid());
        let mut marks = vec![[0.0f32; 2]; w4 * h4];
        for y in 0..vh { for x in 0..vw { marks[y * w4 + x] = [self.marks[0][y * vw + x], self.marks[1][y * vw + x]]; } }
        LookRequest { id, stroke, source, region: self.square.region, side: self.square.input, points: self.points.into(), marks: marks.into(), previous }
    }
}

#[derive(Clone)]
pub(super) struct Answer {
    pub square: Square,
    pub guesses: [Vec<f32>; 4],
    pub ratings: [f32; 4],
    pub previous: Vec<f32>,
}
impl Answer {
    pub fn from_look(look: &Look) -> Option<Self> {
        let [Some(g0), Some(g1), Some(g2), Some(g3)] = [0, 1, 2, 3].map(|i| look.guess(i).map(<[f32]>::to_vec)) else { return None; };
        let previous = look.previous.as_deref().map_or_else(|| vec![0.0; g0.len()], <[f32]>::to_vec);
        (previous.len() == g0.len()).then_some(Self { square: Square { region: look.region, input: look.side, last: false }, guesses: [g0, g1, g2, g3], ratings: look.ratings, previous })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ChangedArea {
    pub square: Square,
    pub cells: Vec<f32>,
}

#[derive(Clone)]
struct LookBefore {
    cells: Vec<Option<bool>>,
    weight: f32,
    settled: (bool, bool),
}
impl LookBefore {
    fn new(before: Square, change: &[bool], square: Square, settled: (bool, bool)) -> Self {
        let (grid, cell, known, size) = (square.grid(), square.cell(), before.grid(), before.cell());
        let cells: Vec<_> = (0..grid[0] * grid[1])
            .map(|at| {
                let cells = [at % grid[0], at / grid[0]];
                let place = [0, 1].map(|axis| (square.region[axis] as f32 + (cells[axis] as f32 + 0.5) * cell[axis] - before.region[axis] as f32) / size[axis]);
                let inside = (0..2).all(|axis| place[axis] >= 0.0 && place[axis] < known[axis] as f32);
                inside.then(|| change[place[1] as usize * known[0] + place[0] as usize])
            })
            .collect();
        let share = cells.iter().flatten().count() as f32 / cells.len() as f32;
        Self { cells, weight: share * share, settled }
    }
    fn agreement(&self, change: &[bool], editable: impl Fn(usize) -> bool) -> f32 {
        let seen = self.cells.iter().enumerate().filter_map(|(at, cell)| cell.map(|changed| (changed && editable(at), change[at])));
        let [both, either] = seen.fold([0.0f32; 2], |[both, either], (a, b)| [both + f32::from(a && b), either + f32::from(a || b)]);
        self.weight * both / either.max(1.0)
    }
}

#[derive(Clone)]
struct Seen { answer: Answer, before: Option<LookBefore>, ranked: Ranked, version: u64 }

type SeenMarks = (Square, [Vec<f32>; 2], Vec<[u32; 2]>);

pub(super) struct PaintedLooks {
    extent: [u32; 2],
    earlier: Vec<Arc<PaintedStroke>>,
    stroke: PaintedStroke,
    version: u64,
    lifted: bool,
    marks: Vec<Marks>,
    started: u64,
    pending: Vec<Square>,
    moves: usize,
    best: Option<Seen>,
    asked: Option<Square>,
    answered: Option<u64>,
    last_seen: Option<SeenMarks>,
    looks_again: bool,
    next_last: Option<Square>,
    before: Option<LookBefore>,
    shown: Option<Seen>,
    newest: Option<Seen>,
    area: Option<ChangedArea>,
    area_revision: u64,
    outdated: bool,
}
impl PaintedLooks {
    pub fn begin(extent: [u32; 2], earlier: Vec<Arc<PaintedStroke>>, adding: bool, disc: [f32; 3]) -> Self {
        Self {
            extent, earlier, stroke: PaintedStroke::new(extent, adding, disc), version: 0, lifted: false,
            marks: Vec::new(), started: 0, pending: Vec::new(), moves: 0, best: None, asked: None, answered: None,
            last_seen: None, looks_again: false, next_last: None, before: None, shown: None, newest: None,
            area: None, area_revision: 0, outdated: false,
        }
    }
    pub fn move_to(&mut self, place: [f32; 2]) {
        self.stroke.last = place;
    }
    pub fn starting_empty(mut self, empty: bool) -> Self {
        self.stroke.starts_empty = empty;
        self
    }
    fn only_added(&self) -> bool {
        self.stroke.adding && self.earlier.first().is_some_and(|first| first.starts_empty) && self.earlier.iter().all(|stroke| stroke.adding)
    }
    fn views(&self) -> Vec<Square> {
        let mut found = vec![Square::page(self.extent)];
        if self.stroke.bounds.low[0] > self.stroke.bounds.high[0] { return found; }
        let (limit, middle) = (SMALLEST.max(STROKE_ROOM * f64::from(self.stroke.bounds.span())), self.stroke.bounds.middle());
        let mut side = f64::from(self.extent[0].max(self.extent[1])) / 2.0;
        while side > limit {
            found.push(Square::around(middle, side, self.extent));
            side /= 2.0;
        }
        found
    }
    fn look_at(&mut self, square: Square) {
        let marks = match self.marks.iter().position(|marks| marks.square == square) {
            Some(at) => self.marks.remove(at),
            None => {
                let mut marks = Marks::new(square);
                for stroke in &self.earlier {
                    marks.add(&stroke.discs, stroke.adding, false);
                }
                marks.add(&self.stroke.discs, self.stroke.adding, true);
                marks
            }
        };
        self.marks.push(marks);
        if self.marks.len() > KEPT_SQUARES {
            let (shown, best) = (self.shown.as_ref().map(|s| s.answer.square), self.best.as_ref().map(|b| b.answer.square));
            let oldest = self.marks.iter().position(|m| Some(m.square) != shown && Some(m.square) != best).unwrap_or(0);
            self.marks.remove(oldest);
        }
    }
    pub fn paint(&mut self, path: &[[f32; 2]], discs: &[[f32; 3]]) {
        let mut changed = self.stroke.follow(path);
        for &disc in discs {
            if self.stroke.cover(disc) {
                for marks in &mut self.marks {
                    marks.add(&[disc], self.stroke.adding, true);
                }
                changed = true;
            }
        }
        if changed {
            self.version += 1;
            self.outdated = true;
            let bounds = self.stroke.bounds;
            self.pending.retain(|square| square.contains(bounds));
            self.best = self.best.take().filter(|seen| seen.answer.square.contains(bounds));
            self.newest = self.newest.take().filter(|seen| seen.answer.square.contains(bounds));
        }
    }
    pub fn lift(&mut self) {
        (self.lifted, self.looks_again) = (true, true);
        if self.started != self.version { (self.pending, self.best) = (Vec::new(), None); }
        if let Some(newest) = self.newest.take() { self.show(newest); }
    }
    pub fn skip_last_look(&mut self) {
        self.looks_again = false;
        self.asked = self.asked.filter(|asked| !asked.last);
    }
    pub fn is_lifted(&self) -> bool { self.lifted }
    pub fn asks_last_look(&self) -> bool { self.asked.is_some_and(|asked| asked.last) }
    pub fn has_answer(&self) -> bool { self.shown.is_some() }
    pub fn refuse_asking(&mut self) -> bool {
        let Some(asked) = self.asked.take() else { return true; };
        if asked.last {
            (self.before, self.next_last, self.looks_again) = (None, None, false);
            return true;
        }
        (self.pending, self.before) = (Vec::new(), None);
        if self.started != self.version {
            self.best = None;
            return true;
        }
        if let Some(winner) = self.best.take() {
            self.show(winner);
        } else if !self.shown.as_ref().is_some_and(|s| s.answer.square.contains(self.stroke.bounds)) {
            return false;
        }
        (self.next_last, self.answered, self.looks_again) = (None, Some(self.version), false);
        true
    }
    pub fn into_strokes(mut self) -> Vec<Arc<PaintedStroke>> { self.earlier.push(Arc::new(self.stroke)); self.earlier }
    #[cfg(test)]
    pub fn stroke(&self) -> &PaintedStroke { &self.stroke }
    pub fn area(&mut self) -> Option<&ChangedArea> {
        if std::mem::take(&mut self.outdated) && let Some(shown) = self.shown.take() { self.install(shown); }
        self.area.as_ref()
    }
    pub fn full_marks(&self) -> Option<Arc<[u8]>> {
        let square = self.shown.as_ref()?.answer.square;
        let marks = self.marks.iter().find(|marks| marks.square == square)?;
        let (in_p, out_p) = if self.stroke.adding { (0, 1) } else { (1, 0) };
        Some((0..marks.counts.len()).map(|at| u8::from(marks.share(in_p, at) >= FULLY_PAINTED) | (u8::from(marks.share(out_p, at) >= FULLY_PAINTED) << 1)).collect())
    }
    #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "PaintArea uses Arc across native threads while the browser paints on one thread"))]
    fn paint_area(&self, settle: Option<PaintSettle>) -> Option<Arc<PaintArea>> {
        let area = self.area.as_ref()?;
        Some(Arc::new(PaintArea { region: area.square.region, side: area.square.input, cells: area.cells.clone().into(), settle }))
    }
    pub fn has_unseen_area(&self, seen_revision: u64) -> bool { self.outdated || self.area.is_some() && self.area_revision != seen_revision }
    pub fn live_area_if_changed(&mut self, seen_revision: &mut u64) -> Option<Arc<PaintArea>> {
        let _ = self.area()?;
        if self.area_revision == *seen_revision { return None; }
        *seen_revision = self.area_revision;
        self.paint_area(None)
    }
    pub fn settle_area(&mut self, source: RegionSource, antialias: bool) -> Option<Arc<PaintArea>> {
        let _ = self.area()?;
        self.paint_area(Some(PaintSettle { source, marks: self.full_marks()?, antialias }))
    }
    pub fn settled(&self) -> bool { self.lifted && self.answered == Some(self.version) && !(self.looks_again && self.next_last.is_some()) }
    fn worth_framing(&self, seen: &Seen) -> Vec<bool> {
        let (square, change, guess) = (seen.answer.square, &seen.ranked.2, &seen.answer.guesses[seen.ranked.1]);
        let (grid, touched) = (square.grid(), self.marked(self.marks.iter().find(|marks| marks.square == square).unwrap()).1);
        let seeds: Vec<_> = touched.iter().zip(change).map(|(&touched, &changed)| touched && changed).collect();
        let mut framed = reached(|at| change[at], &seeds, grid);
        add_solid(&mut framed, |at| change[at] && guess[at] > STEADY, grid);
        framed
    }
    fn last_square(&self, square: Square, change: &[bool]) -> Option<Square> {
        let (width, cell) = (square.grid()[0], square.cell());
        let corner = |x: usize, y: usize| [square.region[0] as f32 + x as f32 * cell[0], square.region[1] as f32 + y as f32 * cell[1]];
        let mut needed = self.stroke.bounds;
        for at in (0..change.len()).filter(|&at| change[at]) {
            needed.include(corner(at % width, at / width), corner(at % width + 1, at / width + 1));
        }
        if needed.low[0] > needed.high[0] { return None; }
        let span = f64::from(needed.span());
        let margin = (BORDER * span).max((SMALLEST - span) / 2.0);
        let [x, y] = [0, 1].map(|axis| {
            let near = ((f64::from(needed.low[axis]) - margin).max(0.0).floor() as u32).min(self.extent[axis] - 1);
            let far = (f64::from(needed.high[axis]) + margin).min(f64::from(self.extent[axis])).ceil() as u32;
            (near, far.saturating_sub(near).clamp(1, self.extent[axis] - near))
        });
        let side = x.1.max(y.1);
        let size = side.div_ceil(CELL).saturating_mul(CELL).clamp(FINDING_INPUT, LAST_INPUT);
        let closer = f64::from(square.longest()) / f64::from(square.input) > LEAST_CLOSER * f64::from(side) / f64::from(size);
        let goes_on = square.cut_off(change, self.extent) != [0; 4];
        (closer || goes_on).then_some(Square { region: [x.0, y.0, x.1, y.1], input: size, last: true })
    }
    fn seen_signature(&self, square: Square) -> Option<SeenMarks> {
        let marks = self.marks.iter().find(|marks| marks.square == square)?;
        let marked = self.marked(marks).0.map(|plane| plane.into_iter().map(f32::from).collect());
        let cell = square.cell();
        let points = self.points(square).into_iter().map(|point| [(point.x / cell[0]) as u32, (point.y / cell[1]) as u32]).collect();
        Some((square, marked, points))
    }
    pub fn next_question(&mut self) -> Option<Question> {
        if self.asked.is_some() {
            return None;
        }
        let square = if self.answered == Some(self.version) {
            let (last, shown) = (self.next_last.filter(|_| self.looks_again)?, self.shown.as_ref()?);
            self.before = Some(LookBefore::new(shown.answer.square, &shown.ranked.2, last, shown.ranked.0.0));
            last
        } else {
            if self.pending.is_empty() {
                let mut views = self.views();
                if !self.lifted && let Some((square, _, _)) = &self.last_seen && views.contains(square) && self.last_seen == self.seen_signature(*square) {
                    return None;
                }
                views.reverse();
                (self.started, self.pending, self.best, self.before, self.moves) = (self.version, views, None, None, 0);
            }
            self.pending.pop()?
        };
        self.look_at(square);
        let marks = self.marked(self.marks.last().unwrap()).0.map(|plane| plane.into_iter().map(f32::from).collect());
        let points = self.points(square);
        self.asked = Some(square);
        Some(Question { square, points, marks })
    }
    fn install(&mut self, mut seen: Seen) {
        if seen.version != self.version { (seen.ranked, seen.version) = (self.best_in(&seen.answer, seen.before.as_ref()), self.version); }
        let next = self.area_from(&seen.answer, seen.ranked.1, &seen.ranked.2);
        if self.area.as_ref() != Some(&next) { self.area = Some(next); self.area_revision = self.area_revision.wrapping_add(1); }
        self.shown = Some(seen);
    }
    fn show(&mut self, mut seen: Seen) -> Vec<bool> {
        if seen.version != self.version { (seen.ranked, seen.version) = (self.best_in(&seen.answer, seen.before.as_ref()), self.version); }
        let change = seen.ranked.2.clone();
        if !self.lifted && self.shown.as_ref().is_some_and(|s| s.answer.square == seen.answer.square && !moved_enough(&s.ranked.2, &change, s.answer.square.grid())) {
            self.newest = Some(seen);
            return change;
        }
        self.install(seen);
        (self.newest, self.outdated) = (None, false);
        change
    }
    pub fn answer(&mut self, mut answer: Answer) {
        let Some(asked) = self.asked.filter(|asked| (asked.region, asked.input) == (answer.square.region, answer.square.input)) else { return; };
        (answer.square, self.asked) = (asked, None);
        if asked.last {
            let before = self.before.take().unwrap();
            let ranked = self.best_in(&answer, Some(&before));
            if ranked.0.0.1 && ranked.0.0.cmp(&before.settled).is_ge() {
                self.show(Seen { answer, before: Some(before), ranked, version: self.version });
            }
            (self.next_last, self.looks_again) = (None, false);
            return;
        }
        if self.lifted && self.started != self.version {
            (self.pending, self.best) = (Vec::new(), None);
            return;
        }
        if asked.contains(self.stroke.bounds) {
            let ranked = self.best_in(&answer, None);
            let key = ranked.0;
            if key.0 == (true, false)
                && self.moves < MOST_MOVES
                && self.best.as_ref().is_none_or(|best| best.ranked.0.0 != (true, true) || key.1 > best.ranked.0.1)
            {
                let moved = asked.moved_after(&ranked.2, self.stroke.bounds, self.extent);
                if moved != asked && moved.contains(self.stroke.bounds) {
                    self.pending.push(moved);
                    self.moves += 1;
                }
            }
            let improved = self.best.as_ref().is_none_or(|best| better(key, best.ranked.0));
            if improved {
                self.best = Some(Seen { answer, before: None, ranked, version: self.version });
            }
            if key.0 == (true, true) && key.1 >= SURE {
                self.pending.clear();
            }
            if self.answered.is_none() && improved && !self.pending.is_empty() && key.0.0 && key.1 > SHOW_EARLY {
                let shown = self.best.as_ref().unwrap().clone();
                self.show(shown);
            }
        }
        if self.pending.is_empty() && let Some(winner) = self.best.take() {
            let (square, framed) = (winner.answer.square, self.worth_framing(&winner));
            self.show(winner);
            (self.answered, self.next_last) = (Some(self.started), self.last_square(square, &framed));
            if self.started == self.version {
                self.last_seen = self.seen_signature(asked);
            }
        }
    }
    fn points(&self, square: Square) -> Vec<SnapPoint> {
        let [x, y, width, height] = square.region.map(|edge| edge as f32);
        let strokes: Vec<_> = self.earlier.iter().map(Arc::as_ref).chain([&self.stroke]).collect();
        let mut points = Vec::new();
        for (order, stroke) in strokes.iter().enumerate() {
            let overpainted = |point| strokes[order + 1..].iter().any(|later| later.adding != stroke.adding && later.covers(point));
            points.extend(
                stroke.points(square.longest()).into_iter()
                    .filter(|&point| (x..x + width).contains(&point[0]) && (y..y + height).contains(&point[1]) && !overpainted(point))
                    .map(|[x, y]| SnapPoint { x, y, adding: stroke.adding }),
            );
        }
        points.drain(..points.len().saturating_sub(MOST_POINTS));
        points
    }
    fn marked(&self, marks: &Marks) -> ([Vec<bool>; 2], Vec<bool>) {
        let cells = marks.counts.len();
        let newest = |at: usize| marks.share(Marks::NEWEST, at);
        let least = PAINTED_CELL.min((0..cells).map(newest).fold(0.0, f32::max) * 0.99);
        let touched: Vec<_> = (0..cells).map(|at| newest(at) > least).collect();
        let marked = [0, 1].map(|plane| {
            let painting = self.stroke.adding == (plane == 0);
            (0..cells).map(|at| marks.share(plane, at) > PAINTED_CELL || painting && touched[at]).collect()
        });
        (marked, touched)
    }
    fn best_in(&self, answer: &Answer, before: Option<&LookBefore>) -> Ranked {
        let (marked, touched) = self.marked(self.marks.iter().find(|m| m.square == answer.square).unwrap());
        let painted = [0, 1].map(|plane| marked[plane].iter().filter(|&&m| m).count().max(1) as f32);
        let (cells, adding, grid) = (answer.previous.len(), self.stroke.adding, answer.square.grid());
        let editable = |at: usize| (answer.previous[at] > 0.5) != adding;
        let seeds: Vec<_> = (0..cells).map(|at| touched[at] && editable(at)).collect();
        let through_selected = self.only_added();
        let flood = |g: usize| {
            let wanted = |at: usize| ((answer.guesses[g][at] > 0.0 || marked[0][at]) && !marked[1][at]) == adding;
            let mut found = reached(|at| wanted(at) && editable(at), &seeds, grid);
            if through_selected {
                let joined = reached(wanted, &seeds, grid);
                add_solid(&mut found, |at| joined[at] && editable(at), grid);
            }
            found
        };
        let base = |g: usize| {
            let above = |least: f32, counts: &dyn Fn(usize) -> bool| (0..cells).filter(|&at| answer.guesses[g][at] > least && counts(at)).count() as f32;
            let steady = above(STEADY, &|_| true) / above(-STEADY, &|_| true).max(1.0);
            answer.ratings[g] * steady + above(0.0, &|at| marked[0][at]) / painted[0] - above(0.0, &|at| marked[1][at]) / painted[1]
        };
        let (score, g, change) = match before {
            None => {
                let (score, g) = (0..4).fold((f32::NEG_INFINITY, 0), |best, g| { let s = base(g); if g == 0 || s > best.0 { (s, g) } else { best } });
                (score, g, flood(g))
            }
            Some(before) => (0..4).fold((f32::NEG_INFINITY, 0, Vec::new()), |best, g| {
                let change = flood(g);
                let s = base(g) + before.agreement(&change, editable);
                if g == 0 || s > best.0 { (s, g, change) } else { best }
            }),
        };
        (((seeds.iter().any(|&on| on), !answer.square.runs_out(&change, self.extent)), score), g, change)
    }
    fn area_from(&self, answer: &Answer, guess: usize, change: &[bool]) -> ChangedArea {
        let (cells, adding, grid) = (answer.previous.len(), self.stroke.adding, answer.square.grid());
        let marks = self.marks.iter().find(|marks| marks.square == answer.square).unwrap();
        let (near, picked) = (grown(change, grid), &answer.guesses[guess]);
        let certainty = |at: usize| {
            if marks.share(0, at) >= FULLY_PAINTED { CERTAIN } else if marks.share(1, at) >= FULLY_PAINTED { -CERTAIN } else { picked[at] }
        };
        let area = (0..cells).map(|at| if !near[at] { -CERTAIN } else if adding { certainty(at) } else { -certainty(at) }).collect();
        ChangedArea { square: answer.square, cells: area }
    }
}

#[cfg(test)]
#[path = "painted_looks_tests.rs"]
mod tests;
