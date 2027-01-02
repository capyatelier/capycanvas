use super::{
    material::PlannedGradient,
    tiles::{ItemTile, TILE},
};
use layer_core::authored::{Affine64, text::Gradient};
use std::{collections::VecDeque, f64::consts::SQRT_2, sync::Arc};

type Point = [f64; 2];

const CELL_TOLERANCE: f64 = 0.5;
const BLOCK_TOLERANCE: f64 = 0.25;
const SMALL_CELL: f64 = 16.;
const MOST_SPLITS: usize = 1024;
const MOST_NARROW_CORNERS: usize = 2048;
const WIDEST_BLOCK: i32 = 4;
const LEAST_EVENNESS: f64 = 0.25;

struct Cell {
    room: [f64; 4],
    mapped: [[Option<Point>; 3]; 3],
}
impl Cell {
    fn new(room: [f64; 4], bend: &dyn Fn(Point) -> Option<Point>) -> Self {
        let [x0, y0, x1, y1] = room;
        let mapped = [y0, (y0 + y1) * 0.5, y1].map(|y| [x0, (x0 + x1) * 0.5, x1].map(|x| bend([x, y])));
        Self { room, mapped }
    }

    fn halves(&self, axis: usize, bend: &dyn Fn(Point) -> Option<Point>) -> [Self; 2] {
        let line = |k: usize| [0, 1, 2].map(|i| if axis == 0 { self.mapped[i][k] } else { self.mapped[k][i] });
        let middle = |room: &[f64; 4], axis: usize| (room[axis] + room[axis + 2]) * 0.5;
        [0, 1].map(|half| {
            let mut room = self.room;
            room[axis + 2 - half * 2] = middle(&self.room, axis);
            let (along, other) = (middle(&room, axis), 1 - axis);
            let fresh = [room[other], middle(&room, other), room[other + 2]].map(|across| bend(if axis == 0 { [along, across] } else { [across, along] }));
            let lines = [line(half), fresh, line(half + 1)];
            let mapped = std::array::from_fn(|row| std::array::from_fn(|column| if axis == 0 { lines[column][row] } else { lines[row][column] }));
            Self { room, mapped }
        })
    }

    fn longer_axis(&self) -> usize {
        let [x0, y0, x1, y1] = self.room;
        usize::from(match (self.mapped[0][0], self.mapped[0][2], self.mapped[2][0]) {
            (Some(a), Some(b), Some(c)) => length(sub(c, a)) > length(sub(b, a)),
            _ => y1 - y0 > x1 - x0,
        })
    }

    fn is_unseen(&self) -> bool {
        self.mapped.iter().flatten().all(Option::is_none)
    }

    fn flattened(&self, painted: &[f64; 4]) -> Option<Flat> {
        let [[Some(a), Some(ab), Some(b)], [Some(ac), Some(center), Some(bd)], [Some(c), Some(cd), Some(d)]] = self.mapped else {
            return None;
        };
        let (across, down) = (sub(bd, ac), sub(cd, ab));
        let start = [0, 1].map(|axis| center[axis] - (across[axis] + down[axis]) * 0.5);
        let miss = [(a, [0., 0.]), (ab, [0.5, 0.]), (b, [1., 0.]), (ac, [0., 0.5]), (bd, [1., 0.5]), (c, [0., 1.]), (cd, [0.5, 1.]), (d, [1., 1.])]
            .map(|(p, [u, v])| [p[0] - start[0] - across[0] * u - down[0] * v, p[1] - start[1] - across[1] * u - down[1] * v])
            .into_iter()
            .fold(0., |most: f64, [x, y]| most.max(x * x + y * y))
            .sqrt();
        let points = [a, ab, b, ac, center, bd, c, cd, d];
        Some(Flat {
            room: self.room,
            start,
            across,
            down,
            miss,
            least: points.into_iter().fold([f64::INFINITY; 2], |least, p| [least[0].min(p[0]), least[1].min(p[1])]),
            most: points.into_iter().fold([f64::NEG_INFINITY; 2], |most, p| [most[0].max(p[0]), most[1].max(p[1])]),
            on_edge: (0..4).any(|edge| self.room[edge] == painted[edge]),
        })
    }
}

struct Flat {
    room: [f64; 4],
    start: Point,
    across: Point,
    down: Point,
    miss: f64,
    least: Point,
    most: Point,
    on_edge: bool,
}
impl Flat {
    fn longest(&self) -> f64 {
        length(self.across).max(length(self.down))
    }

    fn unchecked_axis(&self, painted: &[f64; 4]) -> Option<usize> {
        [self.across, self.down].into_iter().enumerate().position(|(axis, along)| {
            length(along) > SMALL_CELL && (self.room[axis + 2] - self.room[axis]) * 4. > (painted[axis + 2] - painted[axis]) * 1.001
        })
    }

    fn reach(&self, block: f64) -> f64 {
        self.miss + if self.on_edge { block * SQRT_2 } else { 1. }
    }

    fn size(&self) -> Point {
        [self.room[2] - self.room[0], self.room[3] - self.room[1]]
    }

    fn source_beyond(&self) -> Affine64 {
        let size = self.size();
        let (across, down) = (self.across.map(|v| v / size[0]), self.down.map(|v| v / size[1]));
        let spread = dot(across, across) + dot(down, down);
        let squeezed = (LEAST_EVENNESS - 2. * cross(across, down).abs() / spread).max(0.);
        let damping = spread * squeezed * squeezed * 0.5;
        let [xx, xy, yy] = [(0, 0), (0, 1), (1, 1)].map(|(i, j)| across[i] * across[j] + down[i] * down[j]);
        let (xx, yy) = (xx + damping, yy + damping);
        let per_area = (xx * yy - xy * xy).recip();
        let column = |v: Point| [dot(across, v) * per_area, dot(down, v) * per_area];
        let ([a, b], [c, d]) = (column([yy, -xy]), column([-xy, xx]));
        Affine64([a, b, c, d, 0., 0.])
    }
}

fn flat_cells(painted: [f64; 4], drawn: [Point; 2], bend: &dyn Fn(Point) -> Option<Point>) -> Vec<Flat> {
    let widest = f64::from(WIDEST_BLOCK * TILE);
    let mut flat = Vec::new();
    let mut cells = VecDeque::from([Cell::new(painted, bend)]);
    let mut splits = 0;
    while let Some(cell) = cells.pop_front() {
        let plane = cell.flattened(&painted);
        let mut axis = Some(cell.longer_axis());
        if let Some(plane) = &plane {
            let reach = plane.reach(widest);
            if (0..2).any(|axis| plane.most[axis] + reach < drawn[0][axis] || plane.least[axis] - reach > drawn[1][axis]) {
                continue;
            }
            axis = plane.unchecked_axis(&painted).or(axis.filter(|_| plane.miss > CELL_TOLERANCE));
        } else if cell.is_unseen() {
            continue;
        }
        if let Some(axis) = axis.filter(|_| splits < MOST_SPLITS) {
            splits += 1;
            cells.extend(cell.halves(axis, bend));
        } else {
            flat.extend(plane.filter(|plane| cross(plane.across, plane.down) != 0.));
        }
    }
    flat
}

#[derive(Clone, Copy)]
struct Hit {
    gap: f64,
    source: Point,
}
impl Hit {
    const NONE: Self = Self { gap: f64::INFINITY, source: [f64::NEG_INFINITY; 2] };

    fn covers(&self, other: &Self) -> bool {
        self.gap < other.gap || self.gap == other.gap && (self.source[1], self.source[0]) > (other.source[1], other.source[0])
    }
}

pub(super) struct BendField {
    tiles_across: i32,
    first: [i32; 2],
    counts: [usize; 2],
    hits: Vec<Hit>,
}

impl BendField {
    pub fn new(painted: [f64; 4], clip: [i32; 4], bend: &dyn Fn(Point) -> Option<Point>) -> Option<Self> {
        let [x0, y0, x1, y1] = clip.map(|v| f64::from(v * TILE));
        let cells = flat_cells(painted, [[x0, y0], [x1, y1]], bend);
        let [least, most] = [0, 1].map(|end| {
            [0, 1].map(|axis| {
                let edges = cells.iter().map(|cell| if end == 0 { cell.least[axis] - cell.miss } else { cell.most[axis] + cell.miss });
                let edge = if end == 0 { edges.fold(f64::INFINITY, f64::min) } else { edges.fold(f64::NEG_INFINITY, f64::max) };
                ((edge / f64::from(TILE)).floor() as i32).clamp(clip[axis], clip[axis + 2])
            })
        });
        if cells.is_empty() {
            return None;
        }
        let grid = |tiles_across: i32| {
            let first = least.map(|tile| tile.div_euclid(tiles_across));
            (first, [0, 1].map(|axis| (most[axis].div_euclid(tiles_across) - first[axis] + 2) as usize))
        };
        let mut tiles_across = WIDEST_BLOCK;
        while tiles_across > 1
            && grid(tiles_across / 2).1.iter().product::<usize>() < MOST_NARROW_CORNERS * (tiles_across as usize / 2).pow(2)
            && cells.iter().any(|cell| cell.miss * (f64::from(tiles_across * TILE) / cell.longest()).powi(2) > BLOCK_TOLERANCE)
        {
            tiles_across /= 2;
        }
        let (first, counts) = grid(tiles_across);
        let mut field = Self { tiles_across, first, counts, hits: vec![Hit::NONE; counts[0] * counts[1]] };
        for cell in &cells {
            field.place(cell);
        }
        field.fill_gaps();
        Some(field)
    }

    fn side(&self) -> f64 {
        f64::from(TILE * self.tiles_across)
    }

    fn place(&mut self, cell: &Flat) {
        let side = self.side();
        let reach = cell.reach(side);
        let [columns, rows] = [0, 1].map(|axis| {
            let place = |v: f64| (v / side - f64::from(self.first[axis])).clamp(0., self.counts[axis] as f64);
            place(cell.least[axis] - reach).ceil() as usize..(place(cell.most[axis] + reach).floor() as usize + 1).min(self.counts[axis])
        });
        let (across, down) = (cell.across, cell.down);
        let (per_area, size) = (cross(across, down).recip(), cell.size());
        let source_beyond = cell.source_beyond();
        for row in rows {
            let y = (f64::from(self.first[1]) + row as f64) * side - cell.start[1];
            for column in columns.clone() {
                let p = [(f64::from(self.first[0]) + column as f64) * side - cell.start[0], y];
                let at = [cross(p, down) * per_area, cross(across, p) * per_area];
                let within = at.map(|v| v.clamp(0., 1.));
                let beyond = [at[0] - within[0], at[1] - within[1]];
                let missed = [0, 1].map(|axis| across[axis] * beyond[0] + down[axis] * beyond[1]);
                let past = source_beyond.map(missed);
                let hit = Hit { gap: dot(missed, missed), source: [0, 1].map(|axis| cell.room[axis] + size[axis] * within[axis] + past[axis]) };
                let kept = &mut self.hits[row * self.counts[0] + column];
                if hit.covers(kept) {
                    *kept = hit;
                }
            }
        }
    }

    fn fill_gaps(&mut self) {
        let width = self.counts[0];
        let known = |hit: Hit, other: Hit| if hit.gap.is_finite() { hit } else { other };
        for at in 1..self.hits.len() {
            let above = at.checked_sub(width).map_or(Hit::NONE, |above| self.hits[above]);
            self.hits[at] = known(self.hits[at], known(self.hits[at - 1], above));
        }
        for at in (1..self.hits.len()).rev() {
            self.hits[at - 1] = known(self.hits[at - 1], self.hits[at]);
        }
    }

    pub fn block_inverse(&self, block: [i32; 2], from_source: Affine64) -> (Affine64, [f64; 2]) {
        let corner = |x: i32, y: i32| {
            let [column, row] = [(0, x), (1, y)].map(|(axis, by)| (block[axis] - self.first[axis] + by).clamp(0, self.counts[axis] as i32 - 1) as usize);
            from_source.map(self.hits[row * self.counts[0] + column].source)
        };
        let [a, b, c, d] = [corner(0, 0), corner(1, 0), corner(0, 1), corner(1, 1)];
        let side = self.side();
        let [x, y] = block.map(|v| f64::from(v) * side);
        let twist = [0, 1].map(|i| (d[i] - b[i] - c[i] + a[i]) / (side * side));
        let across = [0, 1].map(|i| (b[i] - a[i]) / side - twist[i] * y);
        let down = [0, 1].map(|i| (c[i] - a[i]) / side - twist[i] * x);
        let start = [0, 1].map(|i| a[i] - across[i] * x - down[i] * y - twist[i] * x * y);
        (Affine64([across[0], across[1], down[0], down[1], start[0], start[1]]), twist)
    }

    pub fn tile_inverse(&self, tile: [i32; 2]) -> (Affine64, [f64; 2]) {
        self.block_inverse(tile.map(|v| v.div_euclid(self.tiles_across)), Affine64::default())
    }

    fn record(&self, block: [i32; 2], gradient: &Arc<Gradient>, from_source: Affine64) -> PlannedGradient {
        let (inverse, twist) = self.block_inverse(block, from_source);
        PlannedGradient { gradient: gradient.clone(), inverse, twist }
    }

    pub fn paint(&self, tiles: &mut [ItemTile], gradient: &Arc<Gradient>, from_source: Affine64, out: &mut Vec<PlannedGradient>) {
        let block = |tile: &ItemTile| tile.tile.map(|v| v.div_euclid(self.tiles_across));
        let Some([x0, y0, x1, y1]) = tiles.iter().map(|tile| { let [x, y] = block(tile); [x, y, x, y] }).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]) else {
            return;
        };
        let width = (x1 - x0 + 1) as usize;
        let mut records = vec![None; width * (y1 - y0 + 1) as usize];
        for tile in tiles {
            let [x, y] = block(tile);
            tile.entry = *records[(y - y0) as usize * width + (x - x0) as usize].get_or_insert_with(|| {
                out.push(self.record([x, y], gradient, from_source));
                out.len() as u32 - 1
            });
        }
    }
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}
fn cross(a: Point, b: Point) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn length(a: Point) -> f64 {
    dot(a, a).sqrt()
}
