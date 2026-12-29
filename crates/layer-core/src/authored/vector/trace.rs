use crate::SelectionPixels;
use std::collections::HashMap;

pub struct ContourTrace {
    pixels: SelectionPixels,
    bounds: [i64; 4],
    cursor: [i64; 2],
    links: HashMap<u64, (u64, [f64; 2])>,
    starts: Vec<u64>,
    start: usize,
    following: Option<(u64, u64)>,
    contour: Vec<[f64; 2]>,
    contours: Vec<Vec<[f64; 2]>>,
    area: f64,
    marching: bool,
}
impl ContourTrace {
    pub fn new(pixels: SelectionPixels) -> Self {
        let [x0, y0, x1, y1] = pixels.bounds().map(i64::from);
        let _ = pixels.words();
        Self { pixels, bounds: [x0 - 1, y0 - 1, x1, y1], cursor: [x0 - 1, y0 - 1], links: HashMap::new(), starts: Vec::new(), start: 0,
            following: None, contour: Vec::new(), contours: Vec::new(), area: 0., marching: x0 < x1 && y0 < y1 }
    }
    fn coverage(&self, x: i64, y: i64) -> u8 {
        let [x0, y0, x1, y1] = self.pixels.bounds().map(i64::from);
        if x < x0 || y < y0 || x >= x1 || y >= y1 { return 0; }
        let count = self.pixels.pixels_per_word();
        let bits = 32 / count;
        let stride = self.pixels.extent()[0].div_ceil(count) as usize;
        ((self.pixels.words()[y as usize * stride + x as usize / count as usize] >> (x as u32 % count * bits)) & ((1 << bits) - 1)) as u8
    }
    fn uniform_run(&self, quota: usize) -> usize {
        let [x, y] = self.cursor;
        let [x0, y0, x1, y1] = self.pixels.bounds().map(i64::from);
        let count = i64::from(self.pixels.pixels_per_word());
        if x < x0 || x < 0 { return 0; }
        let end = (x / count + 1) * count;
        if end > x1 { return 0; }
        let run = (end - x - 1).min(self.bounds[2] - x).max(0) as usize;
        if run == 0 { return 0; }
        let stride = self.pixels.extent()[0].div_ceil(count as u32) as usize;
        let words = self.pixels.words();
        let word = |y: i64| if y < y0 || y >= y1 { 0 } else { words[y as usize * stride + (x / count) as usize] };
        let a = word(y);
        let full = if count == 4 { u32::MAX } else { 0x4444_4444 };
        if (a == 0 || a == full) && word(y + 1) == a { run.min(quota) } else { 0 }
    }
    fn cell(&mut self) {
        let [x, y] = self.cursor;
        let values = [self.coverage(x, y), self.coverage(x + 1, y), self.coverage(x + 1, y + 1), self.coverage(x, y + 1)];
        let threshold = if self.pixels.coverage_format() == 2 { 127.5 } else { 2. };
        let case = values.iter().enumerate().fold(0, |mask, (i, value)| mask | (usize::from(f64::from(*value) >= threshold) << i));
        let pairs: &[(usize, usize)] = match case {
            1 => &[(0, 3)], 2 => &[(1, 0)], 3 => &[(1, 3)], 4 => &[(2, 1)], 5 => &[(0, 3), (2, 1)],
            6 => &[(2, 0)], 7 => &[(2, 3)], 8 => &[(3, 2)], 9 => &[(0, 2)], 10 => &[(1, 0), (3, 2)],
            11 => &[(1, 2)], 12 => &[(3, 1)], 13 => &[(0, 1)], 14 => &[(3, 0)], _ => &[],
        };
        let stride = u64::from(self.pixels.extent()[0]) + 2;
        let edge = |side: usize| {
            let (a, b, px, py, axis) = match side {
                0 => (0, 1, x, y, 0), 1 => (1, 2, x + 1, y, 1), 2 => (3, 2, x, y + 1, 0), _ => (0, 3, x, y, 1),
            };
            let t = (threshold - f64::from(values[a])) / (f64::from(values[b]) - f64::from(values[a]));
            let point = [px as f64 + 0.5 + if axis == 0 { t } else { 0. }, py as f64 + 0.5 + if axis == 1 { t } else { 0. }];
            let key = (((py + 1) as u64 * stride + (px + 1) as u64) * 2) + axis;
            (key, point)
        };
        for &(from, to) in pairs {
            let (from, point) = edge(from);
            let (to, _) = edge(to);
            self.links.insert(from, (to, point));
            self.starts.push(from);
        }
    }
    pub fn advance(&mut self, quota: usize) -> Option<Vec<Vec<[f64; 2]>>> {
        let mut spent = 0;
        while spent < quota {
            if self.marching {
                let run = self.uniform_run(quota - spent);
                if run == 0 { self.cell(); }
                let run = run.max(1);
                spent += run;
                self.cursor[0] += run as i64;
                if self.cursor[0] >= self.bounds[2] { self.cursor[0] = self.bounds[0]; self.cursor[1] += 1; }
                self.marching = self.cursor[1] < self.bounds[3];
                continue;
            }
            spent += 1;
            let (first, current) = match self.following {
                Some(pair) => pair,
                None => {
                    let Some(&first) = self.starts.get(self.start) else { return Some(std::mem::take(&mut self.contours)); };
                    self.start += 1;
                    if !self.links.contains_key(&first) { continue; }
                    (first, first)
                }
            };
            let Some((next, point)) = self.links.remove(&current) else { self.following = None; self.contour.clear(); self.area = 0.; continue; };
            if let Some(previous) = self.contour.last() { self.area += previous[0] * point[1] - point[0] * previous[1]; }
            if self.contour.len() >= 2 {
                let a = self.contour[self.contour.len() - 2];
                let b = self.contour[self.contour.len() - 1];
                let u = [b[0] - a[0], b[1] - a[1]];
                let v = [point[0] - b[0], point[1] - b[1]];
                if u[0] * v[1] == u[1] * v[0] && u[0] * v[0] + u[1] * v[1] >= 0. { self.contour.pop(); }
            }
            self.contour.push(point);
            if next == first {
                let a = self.contour[0];
                self.area += point[0] * a[1] - a[0] * point[1];
                if self.area.abs() >= 8. { self.contours.push(std::mem::take(&mut self.contour)); } else { self.contour.clear(); }
                self.area = 0.; self.following = None;
            } else { self.following = Some((first, next)); }
        }
        None
    }
}

fn doubled_area(contour: &[[f64; 2]]) -> f64 {
    contour.iter().zip(contour.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum()
}
fn surrounds(contour: &[[f64; 2]], [x, y]: [f64; 2]) -> bool {
    contour.iter().zip(contour.iter().cycle().skip(1)).filter(|(a, b)| (a[1] > y) != (b[1] > y) && x < a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1])).count() % 2 == 1
}
fn enclosing_contours(contours: &[Vec<[f64; 2]>], outer: &[bool]) -> Vec<usize> {
    let edges = contours.iter().enumerate().flat_map(|(i, contour)| contour.iter().zip(contour.iter().cycle().skip(1)).map(move |(a, b)| (i, a, b)));
    let mut crossings: Vec<_> = edges.flat_map(|(i, a, b)| {
        let row = |y: f64| (y - 0.5).ceil() as i64;
        (row(a[1].min(b[1]))..row(a[1].max(b[1]))).map(move |row| (row, a[0] + (row as f64 + 0.5 - a[1]) * (b[0] - a[0]) / (b[1] - a[1]), i))
    }).collect();
    crossings.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut parents: Vec<_> = (0..contours.len()).collect();
    let mut found = vec![false; contours.len()];
    for (at, &(_, _, i)) in crossings.iter().enumerate() {
        if !std::mem::replace(&mut found[i], true) && !outer[i] && at > 0 { parents[i] = parents[crossings[at - 1].2]; }
    }
    parents
}
pub fn contour_owners(contours: &[Vec<[f64; 2]>], seeds: &[[f64; 2]]) -> Vec<usize> {
    if seeds.len() == 1 { return vec![0; contours.len()]; }
    let areas: Vec<_> = contours.iter().map(|contour| doubled_area(contour)).collect();
    let outer: Vec<_> = areas.iter().map(|area| *area > 0.).collect();
    let outers = || (0..contours.len()).filter(|i| outer[*i]);
    let mut owners: Vec<_> = (0..contours.len()).collect();
    if !seeds.is_empty() {
        let gap = |p: [f64; 2], i: usize| contours[i].iter().map(|q| (q[0] - p[0]).hypot(q[1] - p[1])).fold(f64::INFINITY, f64::min);
        for i in outers() { owners[i] = (0..seeds.len()).min_by(|a, b| gap(seeds[*a], i).total_cmp(&gap(seeds[*b], i))).unwrap(); }
        for (seed, &p) in seeds.iter().enumerate() {
            let around = (0..contours.len()).filter(|i| surrounds(&contours[*i], p)).min_by(|a, b| areas[*a].abs().total_cmp(&areas[*b].abs()));
            if let Some(i) = around.filter(|i| outer[*i]) { owners[i] = seed; }
        }
    }
    enclosing_contours(contours, &outer).into_iter().map(|parent| owners[parent]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn mask(size: [u32; 2], byte: bool, sample: impl Fn(u32, u32) -> u8) -> SelectionPixels {
        let count = if byte { 4 } else { 8 };
        let stride = size[0].div_ceil(count) as usize;
        let mut words = vec![0; stride * size[1] as usize];
        for y in 0..size[1] { for x in 0..size[0] { words[y as usize * stride + (x / count) as usize] |= u32::from(sample(x, y)) << (x % count * (32 / count)); } }
        if byte { SelectionPixels::bytes(size, [0, 0, size[0], size[1]], words).unwrap() } else { SelectionPixels::new(size, [0, 0, size[0], size[1]], words).unwrap() }
    }
    fn trace(pixels: SelectionPixels, quota: usize) -> Vec<Vec<[f64; 2]>> {
        let mut job = ContourTrace::new(pixels);
        loop { if let Some(contours) = job.advance(quota) { return contours; } }
    }
    fn area(points: &[[f64; 2]]) -> f64 {
        points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f64>() * 0.5
    }
    #[test]
    fn contours_keep_outer_and_hole_interiors_on_the_left() {
        let pixels = mask([24, 24], false, |x, y| if (2..22).contains(&x) && (2..22).contains(&y) && !((8..16).contains(&x) && (8..16).contains(&y)) { 4 } else { 0 });
        let contours = trace(pixels, 17);
        assert_eq!(contours.len(), 2);
        assert!(contours.iter().any(|c| area(c) > 0.));
        assert!(contours.iter().any(|c| area(c) < 0.));
    }
    #[test]
    fn contours_keep_diagonal_saddles_four_connected_and_drop_tiny_specks() {
        let pixels = mask([12, 12], false, |x, y| if ((1..4).contains(&x) && (1..4).contains(&y)) || ((4..7).contains(&x) && (4..7).contains(&y)) { 4 } else { 0 });
        let contours = trace(pixels, 7);
        assert_eq!(contours.len(), 2);
        assert!(contours.iter().all(|c| area(c) > 0.));
        let speck = mask([8, 8], false, |x, y| if (2..5).contains(&x) && y == 3 { 4 } else { 0 });
        assert!(trace(speck, 1).is_empty());
    }
    #[test]
    fn contours_interpolate_byte_coverage_at_one_half() {
        let pixels = mask([10, 12], true, |x, y| if (2..10).contains(&y) { match x { 1 => 64, 2..=7 => 192, _ => 0 } } else { 0 });
        let contours = trace(pixels, 11);
        assert_eq!(contours.len(), 1);
        let expected = 1.5 + (127.5 - 64.) / 128.;
        assert!(contours[0].iter().any(|p| (p[0] - expected).abs() < 1e-12));
        let below = mask([8, 8], true, |_, _| 127);
        assert!(trace(below, 10).is_empty());
    }
    #[test]
    fn contour_quotas_preserve_every_point_and_border_component() {
        let pixels = mask([96, 96], true, |x, y| {
            let radius = (f64::from(x) + 0.5 - 48.).hypot(f64::from(y) + 0.5 - 48.);
            ((35.5 - radius).clamp(0., 1.) * 255.).round() as u8
        });
        let all = trace(pixels.clone(), usize::MAX);
        assert_eq!(all, trace(pixels.clone(), 1));
        assert_eq!(all, trace(pixels, 262_144));
        let border = mask([9, 9], false, |_, _| 4);
        let contour = trace(border, 13);
        assert_eq!(contour.len(), 1);
        assert!(contour[0].iter().any(|p| p[0] == 0.));
        assert!(contour[0].iter().any(|p| p[1] == 9.));
    }
    #[test]
    fn contours_belong_to_the_area_around_them() {
        let within = |x: u32, y: u32, [left, top, right, bottom]: [u32; 4]| (left..right).contains(&x) && (top..bottom).contains(&y);
        let contours = trace(mask([64, 32], false, |x, y| {
            let ring = within(x, y, [30, 2, 60, 30]) && !within(x, y, [34, 6, 48, 26]) && !within(x, y, [50, 8, 56, 14]);
            if within(x, y, [2, 4, 20, 24]) || ring || within(x, y, [38, 10, 44, 20]) { 4 } else { 0 }
        }), usize::MAX);
        let at = |left: f64| contours.iter().position(|contour| (contour.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min) - left).abs() < 0.75).unwrap();
        let [square, ring, big_hole, small_hole, island] = [2., 30., 34., 50., 38.].map(at);
        let owners = |seeds: &[[f64; 2]]| { let owners = contour_owners(&contours, seeds); [square, ring, big_hole, small_hole, island].map(|i| owners[i]) };
        assert_eq!(contours.len(), 5);
        assert_eq!(owners(&[]), [square, ring, ring, ring, island]);
        assert_eq!(owners(&[[32., 20.], [10., 10.], [40., 15.]]), [1, 0, 0, 0, 2]);
        assert_eq!(owners(&[[10., 10.], [32., 20.]]), [0, 1, 1, 1, 1], "an area no tap reached goes with the nearest one");
        assert_eq!(owners(&[[10., 10.]]), [0; 5]);
    }
}
