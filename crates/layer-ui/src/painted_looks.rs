use layer_render::{Look, LookRequest, PaintArea, PaintSettle, RegionSource, SnapPoint, small_shape};
use std::sync::Arc;

const FIRST_INPUT: u32 = 256;
const LATER_INPUT: u32 = 384;
const LAST_INPUT: u32 = 768;
const LAST_FROM: f32 = 1.4 * LATER_INPUT as f32;
const SMALLEST: f32 = 160.0;
const STEPS_PER_DOUBLING: f32 = 2.0;
const PLACES_PER_SIDE: f32 = 16.0;
const BORDER: f32 = 1.0 / 16.0;
const FIRST_ROOM: f32 = 16.0;
const STROKE_ROOM: f32 = 1.4;
const ROOM: f32 = 1.5;
const LEAST_ROOM: f32 = 8.0;
const LEAST_GROWTH: f32 = 1.4;
const KEPT_SQUARES: usize = 3;
const FINE: usize = 4;
const PAINTED_CELL: f32 = 0.3;
const FULLY_PAINTED: f32 = 0.99;
const SIZE_BONUS: f32 = 0.04;
const CERTAIN: f32 = 8.0;
const GROWN: [(usize, usize); 5] = [(0, 2), (1, 0), (1, 1), (1, 2), (2, 0)];
const THINNEST: f32 = 0.8;
const MOST_POINTS: usize = 24;
pub(super) const PAINTED_SHARE: f32 = 0.8;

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
}
impl Square {
    fn around(middle: [f32; 2], side: f32, extent: [u32; 2], input: u32) -> Self {
        let step = ((side.max(SMALLEST) / SMALLEST).log2() * STEPS_PER_DOUBLING).round() / STEPS_PER_DOUBLING;
        let side = (SMALLEST * step.exp2()).round();
        let place = (side / PLACES_PER_SIDE).round();
        let length = extent.map(|whole| (side as u32).min(whole));
        let start = [0, 1].map(|axis| {
            let wanted = ((middle[axis] - length[axis] as f32 / 2.0) / place).round() * place;
            wanted.clamp(0.0, (extent[axis] - length[axis]) as f32) as u32
        });
        Self { region: [start[0], start[1], length[0], length[1]], input }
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
    fn holds(self, bounds: Bounds, extent: [u32; 2]) -> bool {
        let margin = BORDER * self.longest();
        (0..2).all(|axis| {
            let (start, end) = (self.region[axis], self.region[axis] + self.region[axis + 2]);
            (start == 0 || bounds.low[axis] >= start as f32 + margin) && (end >= extent[axis] || bounds.high[axis] <= end as f32 - margin)
        })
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
        let (s4, [vw, vh]) = ((self.square.input / 4) as usize, self.square.grid());
        let mut marks = vec![[0.0f32; 2]; s4 * s4];
        for y in 0..vh { for x in 0..vw { marks[y * s4 + x] = [self.marks[0][y * vw + x], self.marks[1][y * vw + x]]; } }
        LookRequest { id, stroke, source, region: self.square.region, side: self.square.input, points: self.points.into(), marks: marks.into(), previous }
    }
}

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
        (previous.len() == g0.len()).then_some(Self { square: Square { region: look.region, input: look.side }, guesses: [g0, g1, g2, g3], ratings: look.ratings, previous })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ChangedArea {
    pub square: Square,
    pub cells: Vec<f32>,
}

struct LookBefore {
    cells: Vec<Option<(f32, bool)>>,
    weight: f32,
}
impl LookBefore {
    fn new(before: Square, picked: &[f32], change: &[bool], square: Square) -> Self {
        let (grid, cell, known, size) = (square.grid(), square.cell(), before.grid(), before.cell());
        let cells: Vec<_> = (0..grid[0] * grid[1])
            .map(|at| {
                let cells = [at % grid[0], at / grid[0]];
                let place = [0, 1].map(|axis| (square.region[axis] as f32 + (cells[axis] as f32 + 0.5) * cell[axis] - before.region[axis] as f32) / size[axis]);
                let inside = (0..2).all(|axis| place[axis] >= 0.0 && place[axis] < known[axis] as f32);
                inside.then(|| place[1] as usize * known[0] + place[0] as usize).map(|at| (picked[at], change[at]))
            })
            .collect();
        let share = cells.iter().flatten().count() as f32 / cells.len() as f32;
        Self { cells, weight: share * share }
    }
    fn agreement(&self, change: &[bool], editable: impl Fn(usize) -> bool) -> f32 {
        let seen = self.cells.iter().enumerate().filter_map(|(at, cell)| cell.map(|(_, changed)| (changed && editable(at), change[at])));
        let [both, either] = seen.fold([0.0f32; 2], |[both, either], (a, b)| [both + f32::from(a && b), either + f32::from(a || b)]);
        self.weight * both / either.max(1.0)
    }
    fn blended(&self, guess: &[f32]) -> Vec<f32> {
        let share = self.weight / (1.0 + self.weight);
        guess.iter().zip(&self.cells).map(|(&own, cell)| cell.map_or(own, |(cell, _)| own + (cell - own) * share)).collect()
    }
}

struct Seen {
    answer: Answer,
    before: Option<LookBefore>,
}

type SeenMarks = (Square, [Vec<f32>; 2], Vec<[u32; 2]>);

pub(super) struct PaintedLooks {
    extent: [u32; 2],
    earlier: Vec<Arc<PaintedStroke>>,
    stroke: PaintedStroke,
    version: u64,
    lifted: bool,
    first: Square,
    marks: Vec<Marks>,
    squares: usize,
    started: (u64, Square),
    asked: Option<Square>,
    answered: Option<u64>,
    last_seen: Option<SeenMarks>,
    looks_again: bool,
    before: Option<LookBefore>,
    shown: Option<Seen>,
    area: Option<ChangedArea>,
    area_revision: u64,
    outdated: bool,
}
impl PaintedLooks {
    pub fn begin(extent: [u32; 2], earlier: Vec<Arc<PaintedStroke>>, adding: bool, disc: [f32; 3]) -> Self {
        let stroke = PaintedStroke::new(extent, adding, disc);
        let middle = if stroke.bounds.low[0] <= stroke.bounds.high[0] { stroke.bounds.middle() } else { clamp_inside([disc[0], disc[1]], extent) };
        let first = Square::around(middle, FIRST_ROOM * stroke.radius, extent, FIRST_INPUT);
        Self {
            extent, earlier, stroke, version: 0, lifted: false, first, marks: Vec::new(), squares: 0, started: (0, first), asked: None,
            answered: None, last_seen: None, looks_again: false, before: None, shown: None, area: None, area_revision: 0, outdated: false,
        }
    }
    pub fn move_to(&mut self, place: [f32; 2]) {
        self.stroke.last = place;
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
        self.squares += 1;
        if self.marks.len() > KEPT_SQUARES {
            let shown = self.shown.as_ref().map(|shown| shown.answer.square);
            let oldest = self.marks.iter().position(|marks| Some(marks.square) != shown).unwrap();
            self.marks.remove(oldest);
        }
    }
    fn latest(&self) -> Square {
        self.marks[self.marks.len() - 1].square
    }
    pub fn paint(&mut self, path: &[[f32; 2]], discs: &[[f32; 3]]) {
        let mut changed = self.stroke.follow(path);
        for &disc in discs {
            if self.stroke.cover(disc) {
                for marks in &mut self.marks {
                    marks.add(&[disc], self.stroke.adding, true);
                }
                let bounds = self.stroke.bounds;
                if !self.first.holds(bounds, self.extent) {
                    self.first = Square::around(bounds.middle(), (FIRST_ROOM * self.stroke.radius).max(STROKE_ROOM * bounds.span()), self.extent, FIRST_INPUT);
                }
                changed = true;
            }
        }
        if changed {
            self.version += 1;
            self.outdated = true;
        }
    }
    pub fn lift(&mut self) { (self.lifted, self.looks_again) = (true, true); }
    pub fn skip_last_look(&mut self) {
        self.looks_again = false;
        self.asked = self.asked.filter(|asked| asked.input != LAST_INPUT);
    }
    pub fn is_lifted(&self) -> bool { self.lifted }
    pub fn asks_last_look(&self) -> bool { self.asked.is_some_and(|asked| asked.input == LAST_INPUT) }
    pub fn has_answer(&self) -> bool { self.shown.is_some() }
    pub fn refuse_asking(&mut self) {
        (self.asked, self.squares, self.before, self.answered, self.looks_again) = (None, 0, None, Some(self.version), false);
    }
    pub fn into_strokes(mut self) -> Vec<Arc<PaintedStroke>> { self.earlier.push(Arc::new(self.stroke)); self.earlier }
    #[cfg(test)]
    pub fn stroke(&self) -> &PaintedStroke { &self.stroke }
    pub fn area(&mut self) -> Option<&ChangedArea> {
        if std::mem::take(&mut self.outdated) && let Some(shown) = &self.shown {
            let next = self.change(&shown.answer, &self.picked(shown)).1;
            if self.area.as_ref() != Some(&next) {
                self.area = Some(next);
                self.area_revision = self.area_revision.wrapping_add(1);
            }
        }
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
    pub fn settled(&self) -> bool {
        self.lifted && self.answered == Some(self.version) && self.last_square().is_none()
    }
    fn last_square(&self) -> Option<Square> {
        let square = self.shown.as_ref()?.answer.square;
        (self.looks_again && square.input != LAST_INPUT && square.longest() > LAST_FROM).then_some(Square { input: LAST_INPUT, ..square })
    }
    pub fn next_question(&mut self) -> Option<Question> {
        if self.asked.is_some() {
            return None;
        }
        let answered = self.answered == Some(self.version);
        if answered {
            let last = self.last_square()?;
            let shown = self.shown.as_ref()?;
            let picked = self.picked(shown);
            let change = self.change(&shown.answer, &picked).0;
            self.before = Some(LookBefore::new(shown.answer.square, &picked, &change, last));
            self.look_at(last);
        }
        let starting = self.squares == 0;
        if starting {
            self.started = (self.version, self.first);
            self.before = None;
            self.look_at(self.first);
        }
        let square = self.latest();
        let marks = self.marked(square).0.map(|plane| plane.into_iter().map(f32::from).collect());
        let points = self.points(square);
        if starting {
            let cell = square.cell();
            let now = Some((square, marks.clone(), points.iter().map(|point| [(point.x / cell[0]) as u32, (point.y / cell[1]) as u32]).collect()));
            if !self.lifted && self.last_seen == now {
                self.squares = 0;
                return None;
            }
            self.last_seen = now;
        }
        self.asked = Some(square);
        Some(Question { square, points, marks })
    }
    pub fn answer(&mut self, answer: Answer) {
        if self.asked != Some(answer.square) {
            return;
        }
        self.asked = None;
        let seen = Seen { answer, before: self.before.take() };
        let picked = self.picked(&seen);
        let (change, area) = self.change(&seen.answer, &picked);
        let square = seen.answer.square;
        let overtaken = self.started.1 != self.first || self.lifted && self.started.0 != self.version;
        let next = self.next_square(square, &change).filter(|_| !overtaken && square.input != LAST_INPUT);
        self.before = next.map(|next| LookBefore::new(square, &picked, &change, next));
        if self.shown.is_none() || next.is_none() && !overtaken {
            (self.area, self.shown, self.outdated) = (Some(area), Some(seen), false);
            self.area_revision = self.area_revision.wrapping_add(1);
        }
        match next {
            Some(square) => self.look_at(square),
            None => {
                self.squares = 0;
                if !overtaken {
                    self.answered = Some(self.started.0);
                }
            }
        }
    }
    fn next_square(&self, square: Square, change: &[bool]) -> Option<Square> {
        let (width, cell) = (square.grid()[0], square.cell());
        let corner = |x: usize, y: usize| [square.region[0] as f32 + x as f32 * cell[0], square.region[1] as f32 + y as f32 * cell[1]];
        let mut needed = self.stroke.bounds;
        for at in (0..change.len()).filter(|&at| change[at]) {
            needed.include(corner(at % width, at / width), corner(at % width + 1, at / width + 1));
        }
        let fits = square.holds(needed, self.extent);
        if fits && self.squares > 1 {
            return None;
        }
        let side = (ROOM * needed.span()).max(LEAST_ROOM * self.stroke.radius);
        let side = if fits { side } else { side.max(LEAST_GROWTH * square.longest()) };
        let next = Square::around(needed.middle(), side, self.extent, LATER_INPUT);
        (next.region != square.region).then_some(next)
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
    fn marked(&self, square: Square) -> ([Vec<bool>; 2], Vec<bool>, &Marks) {
        let marks = self.marks.iter().find(|marks| marks.square == square).unwrap();
        let cells = marks.counts.len();
        let newest = |at: usize| marks.share(Marks::NEWEST, at);
        let least = PAINTED_CELL.min((0..cells).map(newest).fold(0.0, f32::max) * 0.99);
        let touched: Vec<_> = (0..cells).map(|at| newest(at) > least).collect();
        let marked = [0, 1].map(|plane| {
            let painting = self.stroke.adding == (plane == 0);
            (0..cells).map(|at| marks.share(plane, at) > PAINTED_CELL || painting && touched[at]).collect()
        });
        (marked, touched, marks)
    }
    fn picked(&self, Seen { answer, before }: &Seen) -> Vec<f32> {
        let editable = |at: usize| (answer.previous[at] > 0.5) != self.stroke.adding;
        let agreement = before.as_ref().map(|before| answer.guesses.each_ref().map(|guess| before.agreement(&self.change(answer, guess).0, editable)));
        let guess = &answer.guesses[best_guess(answer, &self.marked(answer.square).0, agreement.unwrap_or_default())];
        let coarser = before.as_ref().filter(|_| answer.square.input != LAST_INPUT);
        coarser.map_or_else(|| guess.clone(), |before| before.blended(guess))
    }
    fn change(&self, answer: &Answer, picked: &[f32]) -> (Vec<bool>, ChangedArea) {
        let (cells, adding, grid) = (answer.previous.len(), self.stroke.adding, answer.square.grid());
        let (marked, touched, marks) = self.marked(answer.square);
        let unchanged = |at: usize| (answer.previous[at] > 0.5) == adding;
        let wanted = |at: usize| (picked[at] > 0.0 || marked[0][at]) && !marked[1][at];
        let seeds: Vec<_> = (0..cells).map(|at| touched[at] && !unchanged(at)).collect();
        let change = reached(|at| wanted(at) == adding && !unchanged(at), &seeds, grid);
        let near = grown(&change, grid);
        let certainty = |at: usize| {
            if marks.share(0, at) >= FULLY_PAINTED { CERTAIN } else if marks.share(1, at) >= FULLY_PAINTED { -CERTAIN } else { picked[at] }
        };
        let area = (0..cells).map(|at| if !near[at] { -CERTAIN } else if adding { certainty(at) } else { -certainty(at) }).collect();
        (change, ChangedArea { square: answer.square, cells: area })
    }
}

fn best_guess(answer: &Answer, marked: &[Vec<bool>; 2], agreement: [f32; 4]) -> usize {
    let Answer { guesses, ratings, .. } = answer;
    let painted = [0, 1].map(|plane| marked[plane].iter().filter(|&&marked| marked).count().max(1) as f32);
    let scores: [f32; 4] = std::array::from_fn(|guess| {
        let mut chosen = [0.0f32; 3];
        for at in (0..marked[0].len()).filter(|&at| guesses[guess][at] > 0.0) {
            for (sum, counted) in chosen.iter_mut().zip([true, marked[0][at], marked[1][at]]) {
                *sum += f32::from(counted);
            }
        }
        agreement[guess] + ratings[guess] + chosen[1] / painted[0] - chosen[2] / painted[1] + SIZE_BONUS * chosen[0].max(1.0).log2()
    });
    (1..4).fold(0, |best, guess| if scores[guess] > scores[best] { guess } else { best })
}

#[cfg(test)]
#[path = "painted_looks_tests.rs"]
mod tests;
