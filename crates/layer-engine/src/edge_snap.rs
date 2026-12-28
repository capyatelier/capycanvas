use layer_core::Point;
pub use layer_render::EdgeMap;
use layer_render::EdgeStrip;

const STEPS: f32 = 16.;
const SCALES: [(usize, f32); 4] = [(1, 1.), (2, 1.), (4, 0.8), (8, 0.6)];
const ALONG: f32 = 1.5;
const ACROSS: f32 = 0.7;
const FAINTEST: f32 = 6.;
const FAR: f32 = 0.35;
const SIDE_MAP_FAR: f32 = 0.5;
const HAND_FAR: f32 = 0.5;
const HAND_MAP_FAR: f32 = 1.0;
const FAINT_FAR: f32 = 1.5;
const EVERY_STEP: f32 = 0.02;
const BEND: f32 = 0.12;
const SHARP_BEND: f32 = 0.05;
const STEEPEST: isize = 3;
const HAND_SMOOTHING: f64 = 12.;
const CLOSER_SMOOTHING: f64 = 2.;
const CLOSER_REACH: f32 = 1.5;
const MARGIN: usize = 14;
const CORNER_FAR: f32 = 0.8;
const CORNER_MAP_FAR: f32 = 1.5;
const MAP_SURE: f32 = 0.3;
const MAP_FLOOR: f32 = 0.15;
const MAP_ADD: f32 = 0.8;
const UNSETTLED: usize = 160;
const SHORTEST: usize = 4;
const WINDOW: usize = 2000;
const UNREACHED: f32 = 1e9;

type Color = [f32; 4];

fn corridor(distance: f32, length: f32) -> (f32, usize) {
    let spacing = (distance / STEPS).max(length / (WINDOW - 1) as f32).max(1.);
    (spacing, ((distance / spacing).round_ties_even() as usize).max(1))
}

fn mirrored(index: isize, len: usize) -> usize {
    let last = len as isize - 1;
    if last == 0 { return 0; }
    let turn = index.rem_euclid(2 * last);
    turn.min(2 * last - turn) as usize
}

fn guide(points: &[Point], spacing: f64, smoothing: f64) -> Vec<[f32; 4]> {
    let mut lengths = Vec::with_capacity(points.len());
    let mut total = 0f64;
    for (index, point) in points.iter().enumerate() {
        let before = points[index.saturating_sub(1)];
        total += f64::from(point.x - before.x).hypot(f64::from(point.y - before.y));
        lengths.push(total);
    }
    let count = ((total - spacing / 2.) / spacing).ceil().max(0.) as usize;
    let mut segment = 0;
    let mut line: Vec<[f64; 2]> = (0..=count).map(|step| {
        let at = if step == count { total } else { step as f64 * spacing };
        while segment + 2 < lengths.len() && lengths[segment + 1] < at { segment += 1; }
        let next = (segment + 1).min(points.len() - 1);
        let run = lengths[next] - lengths[segment];
        let share = if run > 0. { ((at - lengths[segment]) / run).min(1.) } else { 0. };
        let (a, b) = (points[segment], points[next]);
        [(a.x, b.x), (a.y, b.y)].map(|(a, b)| f64::from(a) + (f64::from(b) - f64::from(a)) * share)
    }).collect();
    let last = line.len() - 1;
    if smoothing > 0. && line.len() > 8 {
        let reach = ((smoothing * 1.5).round_ties_even() as usize).min(last);
        let kernel: Vec<f64> = (0..=2 * reach).map(|i| (-(i as f64 * 3. / reach as f64 - 3.).powi(2) / 2.).exp()).collect();
        let sum: f64 = kernel.iter().sum();
        let padded: Vec<[f64; 2]> = (1..=reach).rev().map(|i| std::array::from_fn(|axis| 2. * line[0][axis] - line[i][axis]))
            .chain(line.iter().copied())
            .chain((1..=reach).map(|i| std::array::from_fn(|axis| 2. * line[last][axis] - line[last - i][axis])))
            .collect();
        for (point, window) in line.iter_mut().zip(padded.windows(kernel.len())) {
            *point = window.iter().zip(&kernel).fold([0.; 2], |at, (p, k)| [at[0] + p[0] * k / sum, at[1] + p[1] * k / sum]);
        }
    }
    (0..line.len()).map(|index| {
        let (before, after) = (line[index.saturating_sub(1)], line[(index + 1).min(last)]);
        let heading = if last == 0 { [1., 0.] } else { [after[0] - before[0], after[1] - before[1]] };
        let length = heading[0].hypot(heading[1]).max(1e-6);
        [line[index][0], line[index][1], -heading[1] / length, heading[0] / length].map(|v| v as f32)
    }).collect()
}

fn gaussian<const SIZE: usize>(sigma: f32) -> [f32; SIZE] {
    let weights: [f32; SIZE] = std::array::from_fn(|i| {
        let away = i as f32 - (SIZE / 2) as f32;
        (-away * away / (2. * sigma * sigma)).exp()
    });
    let sum: f32 = weights.iter().sum();
    weights.map(|weight| weight / sum)
}

fn blurred_across(colors: &[Color], width: usize) -> Vec<Color> {
    let kernel = gaussian::<7>(ACROSS);
    let mut out = vec![[0f32; 4]; colors.len()];
    for (row, out) in colors.chunks_exact(width).zip(out.chunks_exact_mut(width)) {
        for (column, out) in out.iter_mut().enumerate() {
            for (tap, weight) in kernel.iter().enumerate() {
                let color = row[mirrored(column as isize + tap as isize - 3, width)];
                for channel in 0..4 { out[channel] += color[channel] * weight; }
            }
        }
    }
    out
}

fn blurred_along(colors: &[Color], width: usize) -> Vec<Color> {
    let kernel = gaussian::<13>(ALONG);
    let rows = colors.len() / width;
    let mut out = vec![[0f32; 4]; colors.len()];
    for (row, out) in out.chunks_exact_mut(width).enumerate() {
        for (tap, weight) in kernel.iter().enumerate() {
            let from = mirrored(row as isize + tap as isize - 6, rows) * width;
            for (out, color) in out.as_flattened_mut().iter_mut().zip(colors[from..from + width].as_flattened()) { *out += color * weight; }
        }
    }
    out
}

fn turned(colors: &[Color], width: usize) -> Vec<Color> {
    (0..width * width).map(|i| colors[i % width * width + i / width]).collect()
}

fn differences(row: &[Color], reach: usize, sums: &mut Vec<Color>, mut each: impl FnMut(usize, usize, f32)) {
    sums.clear();
    sums.push([0.; 4]);
    let mut sum = [0f32; 4];
    for color in row {
        for channel in 0..4 { sum[channel] += color[channel]; }
        sums.push(sum);
    }
    for (scale, (size, _)) in SCALES.into_iter().enumerate() {
        for column in 0..=2 * reach {
            let middle = column + MARGIN;
            let [low, before, after, high] = [sums[middle - size], sums[middle], sums[middle + 1], sums[middle + 1 + size]];
            let step: f32 = (0..4).map(|c| ((before[c] - low[c]) - (high[c] - after[c])) / size as f32).map(|v| v * v).sum();
            each(scale, column, step);
        }
    }
}

fn total_weight() -> f32 { SCALES.iter().map(|(_, weight)| weight).sum() }

fn edge_across(colors: &[Color], reach: usize) -> Vec<f32> {
    let width = 2 * (reach + MARGIN) + 1;
    let across = 2 * reach + 1;
    let blurred = blurred_along(&blurred_across(colors, width), width);
    let mut strength = vec![0f32; colors.len() / width * across];
    let mut sums = Vec::with_capacity(width + 1);
    for (row, strength) in blurred.chunks_exact(width).zip(strength.chunks_exact_mut(across)) {
        differences(row, reach, &mut sums, |scale, column, step| strength[column] += SCALES[scale].1 * step.sqrt() / total_weight());
    }
    strength
}

fn border_near(x: f32, y: f32, extent: [u32; 2], spacing: f32) -> f32 {
    if extent[0] == 0 || extent[1] == 0 { return 0.; }
    let inside = x.min(extent[0] as f32 - x).min(y).min(extent[1] as f32 - y);
    let sigma = spacing.max(1.);
    (-(inside / sigma).powi(2) / 2.).exp()
}

fn sample_map(map: &EdgeMap, x: f32, y: f32, extent: [u32; 2]) -> Option<f32> {
    map.sample(x.clamp(-0.5, extent[0] as f32 - 0.5), y.clamp(-0.5, extent[1] as f32 - 0.5))
}

fn map_strength(value: f32, q: f32, e: f32) -> f32 { value * (1. - q + q * e * e) }

fn map_seen(seen: f32, q: f32, target: f32) -> f32 {
    let add = MAP_ADD * q;
    (1. - add) * seen + add * target
}

fn blur_row(values: &[f32], row: usize, reach: usize) -> f32 {
    let across = 2 * reach + 1;
    let sum: f32 = (0..across)
        .map(|i| values[mirrored(row as isize + i as isize - reach as isize, values.len())])
        .sum();
    sum / across as f32
}

struct StripMap { e: Vec<f32>, q: Vec<f32> }

fn strip_map(strip: &EdgeStrip, reach: usize, extent: [u32; 2], map: Option<&EdgeMap>) -> Option<StripMap> {
    let map = map?;
    let across = 2 * reach + 1;
    let rows = strip.rows.len();
    let mut e = vec![0f32; rows * across];
    let mut t = vec![0f32; rows];
    for (row_idx, (&[x, y, nx, ny], e_row)) in strip.rows.iter().zip(e.chunks_exact_mut(across)).enumerate() {
        let mut max_e = 0f32;
        let mut ok = true;
        for (column, slot) in e_row.iter_mut().enumerate() {
            let away = (column as f32 - reach as f32) * strip.spacing;
            match sample_map(map, x + nx * away, y + ny * away, extent) {
                Some(value) => { *slot = value; max_e = max_e.max(value); }
                None => { ok = false; break; }
            }
        }
        if ok { t[row_idx] = max_e; } else { e_row.fill(0.); }
    }
    let mut q = vec![0f32; rows];
    for (row_idx, e_row) in e.chunks_exact_mut(across).enumerate() {
        q[row_idx] = (t[row_idx] / MAP_SURE).clamp(0., 1.);
        if q[row_idx] > 0. {
            let denom = blur_row(&t, row_idx, reach).max(MAP_FLOOR);
            for slot in e_row { *slot = (*slot / denom).min(1.); }
        }
    }
    Some(StripMap { e, q })
}

fn path_cost(
    mut strength: Vec<f32>,
    strip: &EdgeStrip,
    reach: usize,
    extent: [u32; 2],
    far: f32,
    map_far: f32,
    map: Option<&EdgeMap>,
) -> Vec<f32> {
    let across = 2 * reach + 1;
    let guided = strip_map(strip, reach, extent, map);
    let mut border = Vec::with_capacity(strength.len());
    let mut strongest = Vec::with_capacity(strip.rows.len());
    for (row, (&[x, y, nx, ny], cells)) in strip.rows.iter().zip(strength.chunks_exact_mut(across)).enumerate() {
        if let Some(guided) = &guided {
            let qr = guided.q[row];
            for (cell, &ev) in cells.iter_mut().zip(&guided.e[row * across..(row + 1) * across]) {
                *cell = map_strength(*cell, qr, ev);
            }
        }
        let peak = cells.iter().copied().fold(FAINTEST, f32::max);
        let mut row_max = 0f32;
        for (column, cell) in cells.iter_mut().enumerate() {
            let away = (column as f32 - reach as f32) * strip.spacing;
            let near = border_near(x + nx * away, y + ny * away, extent, strip.spacing);
            border.push(near);
            *cell = cell.max(near * peak);
            row_max = row_max.max(*cell);
        }
        strongest.push(row_max);
    }
    for (row, (cells, b_row)) in strength.chunks_exact_mut(across).zip(border.chunks_exact(across)).enumerate() {
        let typical = blur_row(&strongest, row, reach).max(FAINTEST);
        let qr = guided.as_ref().map_or(0., |g| g.q[row]);
        let faint = (1. - strongest[row] / FAINTEST).clamp(0., 1.) * (1. - qr);
        let row_far = far + (map_far - far) * qr;
        let e_row = guided.as_ref().map(|g| &g.e[row * across..(row + 1) * across]);
        for (column, (cell, &near)) in cells.iter_mut().zip(b_row).enumerate() {
            let mut seen = (*cell / typical).min(1.);
            if let Some(e_row) = e_row { seen = map_seen(seen, qr, e_row[column].max(near)); }
            let away = column.abs_diff(reach) as f32 / reach as f32;
            *cell = 1. - seen + row_far * away * away + FAINT_FAR * faint * away + EVERY_STEP;
        }
    }
    strength
}

fn cheapest_path(cost: &[f32], across: usize, start: Option<usize>, end: Option<usize>) -> Vec<usize> {
    let mut best = vec![UNREACHED; across];
    match start {
        Some(start) => best[start] = cost[start],
        None => best.copy_from_slice(&cost[..across]),
    }
    let mut came = vec![0i8; cost.len()];
    let mut next = vec![UNREACHED; across];
    for (cost, came) in cost.chunks_exact(across).zip(came.chunks_exact_mut(across)).skip(1) {
        next.fill(UNREACHED);
        for turn in -STEEPEST..=STEEPEST {
            let shift = turn.unsigned_abs();
            if shift >= across { continue; }
            let steep = shift as f32;
            let (length, bend) = ((1. + steep * steep).sqrt(), BEND * steep + SHARP_BEND * steep * steep);
            let (from, to) = if turn > 0 { (0, shift) } else { (shift, 0) };
            let cells = across - shift;
            let into = next[to..to + cells].iter_mut().zip(&mut came[to..to + cells]);
            for (((next, came), before), cost) in into.zip(&best[from..from + cells]).zip(&cost[to..to + cells]) {
                let total = before + cost * length + bend;
                if total < *next { (*next, *came) = (total, turn as i8); }
            }
        }
        std::mem::swap(&mut best, &mut next);
    }
    let mut column = end.unwrap_or_else(|| (0..across).min_by(|&a, &b| best[a].total_cmp(&best[b])).unwrap_or(0));
    let mut path = vec![0; cost.len() / across];
    for (row, at) in path.iter_mut().enumerate().rev() {
        *at = column;
        column = column.saturating_add_signed(-isize::from(came[row * across + column]));
    }
    path
}

pub fn corner_strip(point: Point, distance: f32) -> EdgeStrip {
    let (spacing, reach) = corridor(distance / 2., 0.);
    let side = (reach + MARGIN) as i32;
    EdgeStrip {
        rows: (-side..=side).map(|row| [point.x, point.y + row as f32 * spacing, 1., 0.]).collect(),
        spacing,
        side: side as u32,
    }
}

fn corner_center(strip: &EdgeStrip) -> Point {
    let [x, y, ..] = strip.rows[strip.side as usize];
    Point { x, y }
}

pub fn snapped_corner(strip: &EdgeStrip, colors: &[Color], extent: [u32; 2], distance: f32, map: Option<&EdgeMap>) -> Point {
    let reach = strip.side as usize - MARGIN;
    let (width, across) = (strip.columns() as usize, 2 * reach + 1);
    let upright = blurred_across(&turned(&blurred_across(colors, width), width), width);
    let sideways = blurred_across(&turned(&blurred_across(&turned(colors, width), width), width), width);
    let mut steps = vec![[0f32; SCALES.len()]; across * across];
    let mut sums = Vec::with_capacity(width + 1);
    for line in 0..across {
        let row = (line + MARGIN) * width..(line + MARGIN + 1) * width;
        differences(&sideways[row.clone()], reach, &mut sums, |scale, column, step| steps[line * across + column][scale] += step);
        differences(&upright[row], reach, &mut sums, |scale, column, step| steps[column * across + line][scale] += step);
    }
    let strength: Vec<f32> = steps.iter().map(|steps| {
        steps.iter().zip(SCALES).map(|(step, (_, weight))| weight * step.sqrt()).sum::<f32>() / total_weight()
    }).collect();
    let inside = |cell: usize| {
        let [x, y] = [cell % across, cell / across].map(|at| (at as f32 - reach as f32) / reach as f32);
        let away = x.hypot(y);
        (away <= 1.).then_some((away, [x, y]))
    };
    let top = strength.iter().enumerate().filter(|(cell, _)| inside(*cell).is_some()).fold(FAINTEST, |most, (_, s)| most.max(*s));
    let center = corner_center(strip);
    let scale = reach as f32 * strip.spacing;
    let near: Vec<f32> = (0..across * across).map(|cell| {
        inside(cell).map_or(0., |(_, [dx, dy])| border_near(center.x + dx * scale, center.y + dy * scale, extent, strip.spacing))
    }).collect();
    let map = map.filter(|m| m.fits_distance(distance));
    let mut seen: Vec<f32> = strength.iter().map(|&s| (s / top).min(1.)).collect();
    let mut trust = 0f32;
    let mut map_values = None;
    if let Some(map) = map {
        let mut e = vec![0f32; across * across];
        let mut ok = true;
        let mut t = 0f32;
        for (cell, slot) in e.iter_mut().enumerate() {
            if let Some((_, [dx, dy])) = inside(cell) {
                match sample_map(map, center.x + dx * scale, center.y + dy * scale, extent) {
                    Some(v) => { *slot = v; t = t.max(v); }
                    None => { ok = false; break; }
                }
            }
        }
        if ok {
            let q = (t / MAP_SURE).min(1.);
            if q > 0. {
                trust = q;
                let denom = t.max(MAP_FLOOR);
                let mut seen_top = 1e-6f32;
                for (cell, (s, slot)) in seen.iter_mut().zip(&mut e).enumerate() {
                    if inside(cell).is_some() {
                        *slot = (*slot / denom).min(1.);
                        *s = map_strength(*s, q, *slot);
                        seen_top = seen_top.max(*s);
                    }
                }
                for (cell, (s, &ev)) in seen.iter_mut().zip(&e).enumerate() {
                    if inside(cell).is_some() { *s = map_seen(*s / seen_top, q, ev); }
                }
                map_values = Some(e);
            }
        }
    }
    let cfar = CORNER_FAR + (CORNER_MAP_FAR - CORNER_FAR) * trust;
    let best = seen.iter().enumerate().filter_map(|(cell, &s)| {
        let (away, offset) = inside(cell)?;
        Some((1. - s.max(near[cell]) + cfar * away * away, cell, offset))
    }).min_by(|a, b| a.0.total_cmp(&b.0));
    match best {
        Some((_, cell, [x, y]))
            if strength[cell].max(top * near[cell]).max(if map_values.as_ref().is_some_and(|e| e[cell] > 0.5) { top } else { 0. }) > FAINTEST / 2. =>
        {
            Point { x: center.x + x * scale, y: center.y + y * scale }
        }
        _ => center,
    }
}

#[derive(Clone, Debug)]
pub struct EdgeTrace {
    extent: [u32; 2],
    distance: f32,
    far: f32,
    map_far: f32,
    rows: Vec<[f32; 4]>,
    spacing: f32,
    reach: usize,
    fixed: bool,
    open: bool,
    rough: bool,
    settled: Vec<Point>,
    loose: Vec<Point>,
    column: Option<usize>,
    through: Option<[f32; 4]>,
    shown: Vec<Point>,
}

impl EdgeTrace {
    fn new(extent: [u32; 2], distance: f32, far: f32, map_far: f32, rows: Vec<[f32; 4]>, (spacing, reach): (f32, usize)) -> Self {
        Self {
            extent, distance, far, map_far, rows, spacing, reach, fixed: true, open: false, rough: false,
            settled: Vec::new(), loose: Vec::new(), column: None, through: None, shown: Vec::new(),
        }
    }
    pub fn preview(first: Point, second: Point, distance: f32, extent: [u32; 2]) -> Self {
        let corridor = corridor(distance, (second.x - first.x).hypot(second.y - first.y));
        let mut trace = Self::new(extent, distance, FAR, SIDE_MAP_FAR, guide(&[first, second], f64::from(corridor.0), 0.), corridor);
        if trace.rows.len() < SHORTEST { trace.settle_rest(); }
        trace
    }
    pub fn side(first: Point, second: Point, distance: f32, extent: [u32; 2], shown: Vec<Point>) -> Self {
        let mut trace = Self::preview(first, second, distance, extent);
        if !trace.is_settled() {
            trace.rough = trace.spacing > 1.;
            trace.shown = shown;
        }
        trace
    }
    pub fn hand(distance: f32, extent: [u32; 2]) -> Self {
        Self { fixed: false, open: true, ..Self::new(extent, distance, HAND_FAR, HAND_MAP_FAR, Vec::new(), corridor(distance, 0.)) }
    }
    pub fn follow(&mut self, hand: &[Point]) {
        self.rows = guide(hand, f64::from(self.spacing), HAND_SMOOTHING);
    }
    pub fn lift(&mut self) {
        self.open = false;
        self.rough = self.spacing > 1.;
        if self.rows.len() - self.settled.len() < SHORTEST {
            self.settle_rest();
            self.look_closer();
        }
    }
    fn settle_rest(&mut self) {
        self.settled.extend(self.rows[self.settled.len()..].iter().map(|&[x, y, ..]| Point { x, y }));
    }
    fn look_closer(&mut self) {
        self.shown.clear();
        self.loose.clear();
        if !std::mem::take(&mut self.rough) { return; }
        self.shown = std::mem::take(&mut self.settled);
        self.rows = guide(&self.shown, 1., CLOSER_SMOOTHING * f64::from(self.spacing));
        self.reach = ((CLOSER_REACH * self.spacing).round_ties_even() as usize).max(1);
        (self.spacing, self.fixed, self.column) = (1., true, None);
    }
    pub fn is_open(&self) -> bool { self.open }
    pub fn give_up(&mut self) {
        self.settled = self.points();
        self.rows = self.settled.iter().map(|p| [p.x, p.y, 0., 0.]).collect();
        self.loose.clear();
        self.shown.clear();
        (self.open, self.rough) = (false, false);
    }
    pub fn is_settled(&self) -> bool { !self.open && !self.rough && self.settled.len() == self.rows.len() }
    pub fn strip(&self) -> Option<EdgeStrip> {
        let rest = &self.rows[self.settled.len()..];
        if rest.is_empty() || self.open && (rest.len() < SHORTEST || self.through == rest.last().copied()) { return None; }
        Some(EdgeStrip { rows: rest[..rest.len().min(WINDOW)].into(), spacing: self.spacing, side: (self.reach + MARGIN) as u32 })
    }
    pub fn solve(&mut self, strip: &EdgeStrip, colors: &[Color], map: Option<&EdgeMap>) {
        let done = self.settled.len();
        let asked = self.rows.get(done..done + strip.rows.len().min(if self.fixed { WINDOW } else { 1 }));
        if strip.spacing != self.spacing || strip.side as usize != self.reach + MARGIN
            || asked.is_none_or(|rows| rows != &strip.rows[..rows.len()]) { return; }
        let middle = self.fixed.then_some(self.reach);
        let ends = !self.open && done + strip.rows.len() == self.rows.len() && strip.rows.last() == self.rows.last();
        let across = 2 * self.reach + 1;
        let cost = path_cost(edge_across(colors, self.reach), strip, self.reach, self.extent, self.far, self.map_far, map.filter(|m| m.fits_distance(self.distance)));
        let path = cheapest_path(&cost, across, if done == 0 { middle } else { self.column }, middle.filter(|_| ends));
        let mut found = strip.rows.iter().zip(&path).map(|([x, y, nx, ny], &column)| {
            let away = (column as f32 - self.reach as f32) * self.spacing;
            Point { x: x + nx * away, y: y + ny * away }
        });
        let keep = if ends { path.len() } else if path.len() > 2 * UNSETTLED { path.len() - UNSETTLED } else { 0 };
        self.settled.extend(found.by_ref().take(keep));
        self.loose = found.collect();
        self.column = path.get(keep).copied();
        self.through = strip.rows.last().copied();
        if ends { self.look_closer(); }
    }
    pub fn points(&self) -> Vec<Point> {
        if !self.shown.is_empty() { return self.shown.clone(); }
        let solved = self.settled.iter().chain(&self.loose).copied();
        solved.chain(self.rows.iter().skip(self.settled.len() + self.loose.len()).map(|&[x, y, ..]| Point { x, y })).collect()
    }
}

#[cfg(test)]
#[path = "edge_snap_tests.rs"]
mod tests;
