use layer_core::authored::text::{OutlineContour, OutlineSegment, TextOutline, canon_f32};

pub const ADVANCE_EM: f64 = 0.0275;
const GROWTH_EACH_SIDE: f64 = 0.014;
const SHARPEST_CORNER: f64 = 3.0;
const SHARE_OF_A_GAP: f64 = 1.0 / 3.0;
const NARROWEST_FULL_GAP: f64 = GROWTH_EACH_SIDE / SHARE_OF_A_GAP;
const NEARLY_STRAIGHT: f64 = 0.25;
const FACING: f64 = -0.5;

type Point = [f64; 2];

fn minus(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross(a: Point, b: Point) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

struct Ring {
    corners: Vec<Point>,
    corner_of: Vec<usize>,
    low: Point,
    high: Point,
}

impl Ring {
    fn of(contour: &OutlineContour) -> Self {
        let mut ring = Self { corners: Vec::new(), corner_of: Vec::new(), low: [f64::INFINITY; 2], high: [f64::NEG_INFINITY; 2] };
        ring.add(contour.start);
        for segment in contour.segments.iter() {
            match *segment {
                OutlineSegment::Line(to) => ring.add(to),
                OutlineSegment::Cubic(a, b, to) => [a, b, to].into_iter().for_each(|point| ring.add(point)),
            }
        }
        if ring.corners.len() > 1 && ring.corners.first() == ring.corners.last() {
            ring.corners.pop();
            let closing = ring.corners.len();
            ring.corner_of.iter_mut().filter(|corner| **corner == closing).for_each(|corner| *corner = 0);
        }
        ring
    }

    fn add(&mut self, point: [f32; 2]) {
        let point = point.map(f64::from);
        if self.corners.last() != Some(&point) {
            self.corners.push(point);
            self.low = [self.low[0].min(point[0]), self.low[1].min(point[1])];
            self.high = [self.high[0].max(point[0]), self.high[1].max(point[1])];
        }
        self.corner_of.push(self.corners.len() - 1);
    }

    fn sides(&self) -> impl Iterator<Item = (Point, Point)> + '_ {
        self.corners.iter().copied().zip(self.corners.iter().copied().cycle().skip(1))
    }

    fn turns(&self) -> f64 {
        self.sides().map(|(from, to)| cross(from, to)).sum::<f64>().signum()
    }

    fn times_around(&self, point: Point) -> i32 {
        if (0..2).any(|axis| point[axis] < self.low[axis] || point[axis] > self.high[axis]) {
            return 0;
        }
        self.sides()
            .filter(|(from, to)| (from[1] <= point[1]) != (to[1] <= point[1]))
            .map(|(from, to)| {
                let side = cross(minus(to, from), minus(point, from));
                i32::from(to[1] > from[1] && side > 0.0) - i32::from(to[1] <= from[1] && side < 0.0)
            })
            .sum()
    }

    fn is_hole(&self, index: usize, rings: &[Ring]) -> bool {
        let others = || rings.iter().enumerate().filter(|&(other, _)| other != index).map(|(_, ring)| ring);
        let around: i32 = self
            .corners
            .iter()
            .step_by(self.corners.len() / 5 + 1)
            .map(|&corner| others().map(|ring| ring.times_around(corner)).sum::<i32>().signum())
            .sum();
        f64::from(around) * self.turns() < 0.0
    }
}

struct Edge {
    from: Point,
    along: Point,
    length: f64,
    outward: Point,
    growth: f64,
}

struct Corner {
    at: Point,
    edges: [usize; 2],
}

impl Corner {
    fn towards(&self, edges: &[Edge], side: Point) -> (f64, [f64; 2]) {
        let [one, other] = self.edges.map(|edge| edges[edge].outward);
        let sum = [one[0] + other[0], one[1] + other[1]];
        (dot(sum, side) / dot(sum, sum).sqrt().max(1e-9), [dot(one, side), dot(other, side)])
    }
}

fn limit_to_gaps(edges: &mut [Edge], rings: &[Ring], corners: &[Corner]) {
    let mut by_x: Vec<&Corner> = corners.iter().collect();
    by_x.sort_by(|a, b| a.at[0].total_cmp(&b.at[0]));
    for index in 0..edges.len() {
        let Edge { from, along, length, outward, .. } = edges[index];
        let ends = [from[0], from[0] + along[0] * length];
        let first = by_x.partition_point(|corner| corner.at[0] < ends[0].min(ends[1]) - NARROWEST_FULL_GAP);
        for corner in &by_x[first..] {
            if corner.at[0] > ends[0].max(ends[1]) + NARROWEST_FULL_GAP {
                break;
            }
            let apart = minus(corner.at, from);
            let (gap, place) = (dot(apart, outward), dot(apart, along));
            if gap <= 0.0 || gap >= NARROWEST_FULL_GAP || place < 0.0 || place > length || corner.edges.contains(&index) {
                continue;
            }
            let (towards, others) = corner.towards(edges, outward);
            let between = [corner.at[0] - outward[0] * gap * 0.5, corner.at[1] - outward[1] * gap * 0.5];
            if towards > FACING || rings.iter().map(|ring| ring.times_around(between)).sum::<i32>() != 0 {
                continue;
            }
            let share = gap * SHARE_OF_A_GAP;
            edges[index].growth = edges[index].growth.min(share);
            let spike = others.iter().all(|&other| other > FACING);
            for (edge, _) in corner.edges.into_iter().zip(others).filter(|&(_, other)| spike || other <= FACING) {
                edges[edge].growth = edges[edge].growth.min(share);
            }
        }
    }
}

fn moved(corner: &Corner, edges: &[Edge]) -> Point {
    let [before, after] = corner.edges.map(|edge| &edges[edge]);
    let (one, other) = (before.outward, after.outward);
    let (sum, turn) = ([one[0] + other[0], one[1] + other[1]], minus(one, other));
    let (bisector, across) = if dot(turn, turn) < NEARLY_STRAIGHT {
        (2.0 * before.growth.min(after.growth), 0.0)
    } else {
        (before.growth + after.growth, (before.growth - after.growth) / dot(turn, turn))
    };
    let bisector = bisector / dot(sum, sum).max(1e-6);
    let step = [sum[0] * bisector + turn[0] * across, sum[1] * bisector + turn[1] * across];
    let shorter = (SHARPEST_CORNER * before.growth.max(after.growth) / dot(step, step).sqrt().max(1e-9)).min(1.0);
    [corner.at[0] + step[0] * shorter, corner.at[1] + step[1] * shorter]
}

pub fn thicken(outline: &TextOutline) -> TextOutline {
    let rings: Vec<Ring> = outline.contours.iter().map(Ring::of).collect();
    let (mut edges, mut corners, mut starts) = (Vec::new(), Vec::new(), Vec::new());
    for (index, ring) in rings.iter().enumerate() {
        let (start, count) = (edges.len(), ring.corners.len());
        let outside = if ring.is_hole(index, &rings) { -ring.turns() } else { ring.turns() };
        starts.push(start);
        for (place, (from, to)) in ring.sides().enumerate() {
            let apart = minus(to, from);
            let length = dot(apart, apart).sqrt();
            let along = apart.map(|part| if length > 0.0 { part / length } else { 0.0 });
            edges.push(Edge { from, along, length, outward: [along[1] * outside, -along[0] * outside], growth: GROWTH_EACH_SIDE });
            corners.push(Corner { at: from, edges: [start + (place + count - 1) % count, start + place] });
        }
    }
    limit_to_gaps(&mut edges, &rings, &corners);
    let contours: Vec<OutlineContour> = outline
        .contours
        .iter()
        .zip(rings.iter().zip(starts))
        .map(|(contour, (ring, start))| {
            let mut points = ring.corner_of.iter().map(|&corner| {
                let [x, y] = moved(&corners[start + corner], &edges);
                [canon_f32((x + GROWTH_EACH_SIDE) as f32), canon_f32(y as f32)]
            });
            let mut next = || points.next().expect("every point of a contour has a corner");
            OutlineContour {
                start: next(),
                segments: contour
                    .segments
                    .iter()
                    .map(|segment| match segment {
                        OutlineSegment::Line(_) => OutlineSegment::Line(next()),
                        OutlineSegment::Cubic(..) => OutlineSegment::Cubic(next(), next(), next()),
                    })
                    .collect(),
            }
        })
        .collect();
    TextOutline { rule: outline.rule, contours: contours.into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::authored::vector::FillRule;

    fn bold(shapes: &[&[[f32; 2]]]) -> Vec<Vec<[f32; 2]>> {
        let contour = |points: &&[[f32; 2]]| OutlineContour { start: points[0], segments: points[1..].iter().map(|&point| OutlineSegment::Line(point)).collect() };
        let outline = TextOutline { rule: FillRule::NonZero, contours: shapes.iter().map(contour).collect() };
        let points = |contour: &OutlineContour| {
            let rest = contour.segments.iter().map(|segment| match *segment {
                OutlineSegment::Line(to) | OutlineSegment::Cubic(_, _, to) => to,
            });
            std::iter::once(contour.start).chain(rest).map(|[x, y]| [x - GROWTH_EACH_SIDE as f32, y]).collect()
        };
        thicken(&outline).contours.iter().map(points).collect()
    }

    fn near(found: &[[f32; 2]], wanted: &[[f32; 2]]) {
        let same = found.iter().flatten().zip(wanted.iter().flatten()).all(|(found, wanted)| (found - wanted).abs() < 1e-5);
        assert!(found.len() == wanted.len() && same, "{found:?} is not {wanted:?}");
    }

    #[test]
    fn a_thin_gap_keeps_a_third_of_its_width() {
        let bars = bold(&[&[[0.0, 0.0], [0.5, 0.0], [0.5, 0.1], [0.0, 0.1]], &[[0.0, 0.13], [0.5, 0.13], [0.5, 0.3], [0.0, 0.3]]]);
        near(&bars[0], &[[-0.014, -0.014], [0.514, -0.014], [0.514, 0.11], [-0.014, 0.11]]);
        near(&bars[1], &[[-0.014, 0.12], [0.514, 0.12], [0.514, 0.314], [-0.014, 0.314]]);
    }

    #[test]
    fn a_hole_shrinks_and_stays_open_whichever_way_the_letter_turns() {
        let outer = [[0.0, 0.0], [0.4, 0.0], [0.4, 0.4], [0.0, 0.4]];
        let slit = [[0.1, 0.1], [0.1, 0.3], [0.13, 0.3], [0.13, 0.1]];
        let grown = [[-0.014, -0.014], [0.414, -0.014], [0.414, 0.414], [-0.014, 0.414]];
        let narrowed = [[0.11, 0.114], [0.11, 0.286], [0.12, 0.286], [0.12, 0.114]];
        for turned in [false, true] {
            let way = |mut points: [[f32; 2]; 4]| {
                if turned {
                    points.reverse();
                }
                points
            };
            let ring = bold(&[&way(outer), &way(slit)]);
            near(&ring[0], &way(grown));
            near(&ring[1], &way(narrowed));
        }
    }

    #[test]
    fn a_spike_grows_no_longer_than_three_strokes() {
        let spike = bold(&[&[[0.0, 0.0], [0.5, 0.01], [0.0, 0.02]]]);
        assert!(spike[0][1][0] > 0.5 && spike[0][1][0] < 0.5 + 0.014 * 3.01);
    }
}
