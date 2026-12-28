use super::model::{IDENTITY, TypePath, apply, extent};
use crate::engine_data::Value;

const MAX_SEGMENTS: usize = 4096;
const SAME: f64 = 1e-3;

type Cubic = [[f64; 2]; 4];

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn lerp(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn split(segment: &Cubic, t: f64) -> [Cubic; 2] {
    let [p0, p1, p2, p3] = *segment;
    let (a, b, c) = (lerp(p0, p1, t), lerp(p1, p2, t), lerp(p2, p3, t));
    let (ab, bc) = (lerp(a, b, t), lerp(b, c, t));
    let middle = lerp(ab, bc, t);
    [[p0, a, ab, middle], [middle, bc, c, p3]]
}

fn backwards(segments: &[Cubic]) -> Vec<Cubic> {
    segments.iter().rev().map(|&[a, b, c, d]| [d, c, b, a]).collect()
}

impl TypePath {
    /// Length of the whole curve.
    pub fn length(&self) -> f64 {
        Measure::new(&self.segments).length()
    }
}

struct Measure {
    segments: Vec<Vec<f64>>,
    starts: Vec<f64>,
}

impl Measure {
    fn new(segments: &[Cubic]) -> Self {
        let mut starts = vec![0.0];
        let segments: Vec<Vec<f64>> = segments
            .iter()
            .map(|segment| {
                let hull: f64 = segment.windows(2).map(|w| distance(w[0], w[1])).sum();
                let steps = ((hull / 2.0).ceil() as usize).clamp(4, 128);
                let mut lengths = vec![0.0];
                let mut from = segment[0];
                for step in 1..=steps {
                    let to = split(segment, step as f64 / steps as f64)[1][0];
                    lengths.push(lengths[step - 1] + distance(from, to));
                    from = to;
                }
                starts.push(starts[starts.len() - 1] + lengths[steps]);
                lengths
            })
            .collect();
        Self { segments, starts }
    }

    fn count(&self) -> f64 {
        self.segments.len() as f64
    }

    fn length(&self) -> f64 {
        self.starts[self.segments.len()]
    }

    fn distance_at(&self, position: f64) -> f64 {
        let position = position.clamp(0.0, self.count());
        let index = (position as usize).min(self.segments.len() - 1);
        let lengths = &self.segments[index];
        let step = (position - index as f64) * (lengths.len() - 1) as f64;
        let low = (step as usize).min(lengths.len() - 2);
        self.starts[index] + lengths[low] + (lengths[low + 1] - lengths[low]) * (step - low as f64)
    }

    fn position_at(&self, distance: f64) -> f64 {
        let distance = distance.clamp(0.0, self.length());
        let index = self.starts[1..].partition_point(|end| *end < distance).min(self.segments.len() - 1);
        let lengths = &self.segments[index];
        let left = distance - self.starts[index];
        let high = lengths.partition_point(|length| *length < left).clamp(1, lengths.len() - 1);
        let (a, b) = (lengths[high - 1], lengths[high]);
        let part = if b > a { ((left - a) / (b - a)).clamp(0.0, 1.0) } else { 0.0 };
        index as f64 + ((high - 1) as f64 + part) / (lengths.len() - 1) as f64
    }
}

#[derive(Clone, Copy)]
pub(super) struct Frame<'a> {
    pub value: &'a Value,
    pub named: bool,
}

impl<'a> Frame<'a> {
    fn get(self, numbered: &[&str], named: &[&str]) -> Option<&'a Value> {
        self.value.path(if self.named { named } else { numbered })
    }

    fn kind(self) -> Option<i64> {
        self.get(&["2", "0"], &["Data", "Type"]).and_then(Value::as_i64)
    }

    pub fn is_path(self) -> bool {
        self.kind() == Some(2)
    }

    pub fn matrix(self) -> Option<[f64; 6]> {
        match self.get(&["2", "2"], &["Data", "FrameMatrix"]) {
            Some(matrix) => numbers(matrix)?.try_into().ok(),
            None => Some(IDENTITY),
        }
    }

    pub fn anchor(self) -> Option<[f64; 2]> {
        let anchor = if self.named { None } else { self.value.get("0") };
        anchor.and_then(numbers)?.try_into().ok()
    }

    fn points(self) -> Option<Vec<f64>> {
        numbers(self.get(&["1", "0"], &["Bezier", "Points"])?)
    }

    pub fn is_shape(self) -> bool {
        let Some(points) = self.points().filter(|_| self.kind() == Some(1)) else { return false };
        let points = points.as_chunks::<2>().0;
        let [l, t, r, b] = extent(points.iter().copied());
        let between = |v: f64, low: f64, high: f64| v - low > SAME && high - v > SAME;
        points.iter().any(|&[x, y]| between(x, l, r) || between(y, t, b))
    }
}

fn numbers(value: &Value) -> Option<Vec<f64>> {
    let number = |value: &Value| value.as_f64().filter(|v| v.abs() <= f64::from(i32::MAX));
    value.as_array()?.iter().map(number).collect()
}

fn read_segments(frame: Frame) -> Option<Vec<Cubic>> {
    let matrix = frame.matrix()?;
    let values = frame.points()?;
    let (segments, rest) = values.as_chunks::<8>();
    if segments.is_empty() || !rest.is_empty() || segments.len() > MAX_SEGMENTS {
        return None;
    }
    let point = |x: f64, y: f64| apply(matrix, [x, y]);
    let segments: Vec<Cubic> = segments.iter().map(|&[a, b, c, d, e, f, g, h]| [point(a, b), point(c, d), point(e, f), point(g, h)]).collect();
    segments.windows(2).all(|w| distance(w[0][3], w[1][0]) <= SAME).then_some(segments)
}

pub(super) fn read_path(frame: Frame) -> Option<TypePath> {
    let mut segments = read_segments(frame)?;
    let closed = distance(segments[segments.len() - 1][3], segments[0][0]) <= SAME;
    let measure = Measure::new(&segments);
    let length = measure.length();
    if length <= SAME {
        return None;
    }
    let range = frame.get(&["2", "6"], &["Data", "TextOnPathTRange"]).and_then(Value::as_array).unwrap_or(&[]);
    let position = |at: usize| range.get(at).and_then(Value::as_f64).filter(|v| (0.0..=measure.count()).contains(v));
    let (from, to) = (position(0), position(1));
    let (mut start, mut end) = if closed && from.is_none() && to.is_none() {
        segments.rotate_right(1);
        (0.0, length)
    } else {
        let start = measure.distance_at(from.unwrap_or(if closed { measure.count() - 1.0 } else { 0.0 }));
        let end = match to.map(|to| measure.distance_at(to)) {
            Some(end) if closed && end < start - SAME => end + length,
            Some(end) => end.max(start),
            None if closed => start + length,
            None => length,
        };
        (start, end)
    };
    let reversed = !frame.named && frame.value.path(&["2", "11", "0"]).and_then(Value::as_bool).unwrap_or(false);
    if reversed {
        let from_other_end = length - end;
        let from_other_end = if closed { from_other_end.rem_euclid(length) } else { from_other_end.max(0.0) };
        (start, end) = (from_other_end, from_other_end + end - start);
    }
    let stops = to.is_some() || !closed && end < length - SAME;
    Some(TypePath { segments, closed, start, end: stops.then_some(end), reversed })
}

pub(super) fn read_area(frame: Frame) -> Option<Vec<Cubic>> {
    read_segments(frame).filter(|segments| distance(segments[segments.len() - 1][3], segments[0][0]) <= SAME)
}

fn starting_at(segments: &[Cubic], start: f64) -> Vec<Cubic> {
    let measure = Measure::new(segments);
    let position = measure.position_at(start.rem_euclid(measure.length()));
    let index = (position as usize).min(segments.len() - 1);
    let part = position - index as f64;
    if part * measure.length() <= SAME {
        return [&segments[index..], &segments[..index]].concat();
    }
    let [before, after] = split(&segments[index], part);
    [&[after], &segments[index + 1..], &segments[..index], &[before]].concat()
}

pub(super) fn write_path(path: &TypePath) -> Value {
    let mut segments = if path.reversed { backwards(&path.segments) } else { path.segments.clone() };
    let mut range = [-1.0; 2];
    if path.closed {
        segments = starting_at(&segments, path.start);
        let measure = Measure::new(&segments);
        match path.end {
            Some(end) => {
                let span = (end - path.start).clamp(0.0, measure.length());
                range = [0.0, measure.position_at(span)];
            }
            None => segments.rotate_left(1),
        }
    } else {
        let measure = Measure::new(&segments);
        let start = path.start.clamp(0.0, measure.length());
        if start > SAME || path.end.is_some() {
            range[0] = measure.position_at(start);
        }
        if let Some(end) = path.end {
            range[1] = measure.position_at(end.max(start));
        }
    }
    let real = |values: &[f64]| Value::Array(values.iter().copied().map(Value::Real).collect());
    let dict = |items: Vec<(&str, Value)>| Value::Dict(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    dict(vec![
        ("1", dict(vec![("0", real(segments.as_flattened().as_flattened()))])),
        ("2", dict(vec![
            ("0", Value::Int(2)),
            ("2", real(&IDENTITY)),
            ("6", real(&range)),
            ("11", dict(vec![("0", Value::Bool(false))])),
        ])),
    ])
}
