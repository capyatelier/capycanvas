//! Real-contact selection gestures share brush sampling with artwork. Loop
//! detection indexes centerline segments, never the expanded brush footprint.
use crate::input::to_stroke_point;
use crate::{DabGenerator, PenEvent, PenPhase, PressureCurve, SampleFlags, ViewTransform};
use crate::brush::tapers;
use crate::symmetry::place_contacts;
use layer_core::{BrushSnapshot, Point, Selection, StrokeId};
use layer_render::Dab;
use std::collections::{BTreeMap, BTreeSet};

pub struct SelectionStroke {
    id: u64,
    replay_points: Vec<layer_core::StrokePoint>,
    real_points: usize,
    brush: BrushSnapshot,
    generator: DabGenerator,
    transform: ViewTransform,
    curve: PressureCurve,
    start_ns: u64,
    loops: Option<Loops>,
    style: layer_render::DabStyle,
}
impl SelectionStroke {
    pub fn new(
        id: u64,
        mut brush: BrushSnapshot,
        transform: ViewTransform,
        curve: PressureCurve,
        close_distance: Option<f32>,
        symmetry: Option<layer_core::Symmetry>,
    ) -> Self {
        let [a, b, c, d, _, _] = transform.surface_to_document;
        let scale = a.hypot(b).max(c.hypot(d));
        brush.stabilization.strength = 0.;
        brush.stabilization.input_scale = scale.max(f32::EPSILON).recip();
        brush.second_brush = None;
        brush.second_color = None;
        let mut generator = DabGenerator::new(layer_core::color::RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(id), &brush);
        let snap = close_distance.unwrap_or(0.) * scale;
        let mut style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
        style.symmetry = symmetry.map(|guide| layer_render::DabSymmetry { guide, placed: false });
        Self {
            id,
            replay_points: Vec::new(),
            real_points: 0,
            brush,
            generator,
            transform,
            curve,
            start_ns: 0,
            loops: close_distance.map(|_| Loops::new(snap)),
            style,
        }
    }
    pub fn set_transform(&mut self, transform: ViewTransform) { self.transform = transform; }
    pub fn input_budget_exhausted(&self) -> bool {
        self.real_points >= crate::canvas::MAX_CONTACT_POINTS
    }
    pub fn style(&self) -> layer_render::DabStyle {
        let mut style = self.style.clone();
        if let Some(symmetry) = &mut style.symmetry { symmetry.placed = true; }
        style
    }
    /// Predicted samples and late correction deliveries cannot close a loop.
    pub fn push(&mut self, event: PenEvent, dabs: &mut Vec<Dab>) -> Vec<Selection> {
        if event.flags.contains(SampleFlags::PREDICTED)
            || event.flags.contains(SampleFlags::CORRECTION)
            || !matches!(event.phase, PenPhase::Down | PenPhase::Move | PenPhase::Up)
        {
            return Vec::new();
        }
        if event.phase == PenPhase::Down {
            self.start_ns = event.timestamp_ns;
        }
        let point = to_stroke_point(event, self.transform, self.curve.clone(), self.start_ns);
        if !point.position.x.is_finite() || !point.position.y.is_finite() {
            return Vec::new();
        }
        if tapers(&self.brush) {
            self.replay_points.push(point);
        }
        self.real_points += 1;
        // Masks accumulate real contacts without artwork's disposable tail
        // preview. Publish the swept endpoint on every sample so large nibs
        // do not wait half a diameter before their coverage refreshes.
        let mut contacts = Vec::new();
        if event.phase == PenPhase::Up {
            self.generator.append_end(point, &self.brush, &mut contacts);
            self.generator.finish(&self.brush, &mut contacts);
        } else {
            self.generator.append(point, &self.brush, &mut contacts);
            self.generator.flush_contact(&self.brush, &mut contacts);
        }
        place_contacts(&self.style, &contacts, dabs);
        let areas = self.loops.as_mut().map_or_else(Vec::new, |loops| loops.push(point.position));
        match self.style.symmetry {
            Some(symmetry) => areas.into_iter().map(|area| area.repeated(symmetry.guide)).collect(),
            None => areas,
        }
    }
    /// End taper depends on completed path length. The caller replaces the
    /// provisional footprint, retaining the same immutable starting coverage.
    pub fn finished_replay(&mut self) -> Option<Vec<Dab>> {
        if self.replay_points.is_empty() {
            return None;
        }
        let stroke = layer_core::Stroke::new(
            StrokeId(self.id),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(0)),
            layer_core::StrokeTool::Brush,
            self.brush.clone(),
            std::mem::take(&mut self.replay_points),
        )
        .ok()?;
        let mut dabs = Vec::new();
        let mut generator = DabGenerator::new(layer_core::color::RgbSpace::Srgb);
        generator.reset_for_replay(&stroke);
        for (index, point) in stroke.points.iter().copied().enumerate() {
            if index + 1 == stroke.points.len() {
                generator.append_end(point, &stroke.brush, &mut dabs);
                generator.finish(&stroke.brush, &mut dabs);
            } else {
                generator.append(point, &stroke.brush, &mut dabs);
                generator.flush_contact(&stroke.brush, &mut dabs);
            }
        }
        generator.shape_final(&stroke.brush, &mut dabs, 0).then(|| {
            let mut placed = Vec::new();
            place_contacts(&self.style, &dabs, &mut placed);
            placed
        })
    }
    pub fn cursor(&self, event: PenEvent) -> Vec<Dab> {
        let mut point = to_stroke_point(event, self.transform, self.curve.clone(), self.start_ns);
        if event.phase == PenPhase::Hover {
            point.pressure = 1.;
        }
        self.generator.clone().cursor_contacts(point, &self.brush)
    }
}

struct Loops {
    points: Vec<Point>,
    grid: BTreeMap<[i32; 2], Vec<usize>>,
    large: Vec<usize>,
    snap: f32,
    left_start: bool,
}
impl Loops {
    fn new(snap: f32) -> Self {
        Self {
            points: Vec::new(),
            grid: BTreeMap::new(),
            large: Vec::new(),
            snap,
            left_start: false,
        }
    }
    fn cells(a: Point, b: Point) -> Option<Vec<[i32; 2]>> {
        let lo = [
            (a.x.min(b.x) / 64.).floor() as i32,
            (a.y.min(b.y) / 64.).floor() as i32,
        ];
        let hi = [
            (a.x.max(b.x) / 64.).floor() as i32,
            (a.y.max(b.y) / 64.).floor() as i32,
        ];
        if (i64::from(hi[0]) - i64::from(lo[0]) + 1)
            .saturating_mul(i64::from(hi[1]) - i64::from(lo[1]) + 1)
            > 4096
        {
            return None;
        }
        Some(
            (lo[0]..=hi[0])
                .flat_map(|x| (lo[1]..=hi[1]).map(move |y| [x, y]))
                .collect(),
        )
    }
    fn index(&mut self, i: usize) {
        if let Some(cells) = Self::cells(self.points[i], self.points[i + 1]) {
            for cell in cells {
                self.grid.entry(cell).or_default().push(i);
            }
        } else {
            self.large.push(i);
        }
    }
    fn rebuild(&mut self) {
        self.grid.clear();
        self.large.clear();
        for i in 0..self.points.len().saturating_sub(1) {
            self.index(i);
        }
    }
    fn push(&mut self, end: Point) -> Vec<Selection> {
        let Some(mut start) = self.points.last().copied() else {
            self.points.push(end);
            return Vec::new();
        };
        if distance(start, end) < 0.001 {
            return Vec::new();
        }
        let mut areas = Vec::new();
        // Each crossing removes a closed section, leaving the open tail. Bound
        // retained input independently of zoom and pathological pen streams.
        while self.points.len() >= 3 {
            let candidates: BTreeSet<usize> = if let Some(cells) = Self::cells(start, end) {
                cells
                    .iter()
                    .filter_map(|cell| self.grid.get(cell))
                    .flatten()
                    .copied()
                    .chain(self.large.iter().copied())
                    .collect()
            } else {
                (0..self.points.len() - 2).collect()
            };
            let hit = candidates
                .into_iter()
                .filter(|i| *i + 2 < self.points.len())
                .filter_map(|i| {
                    crossing(start, end, self.points[i], self.points[i + 1]).map(|(t, p)| (t, i, p))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let Some((_, i, p)) = hit else {
                break;
            };
            let mut polygon = vec![p];
            polygon.extend_from_slice(&self.points[i + 1..]);
            if let Some(area) = polygon_selection(polygon) {
                areas.push(area);
            }
            self.points.truncate(i + 1);
            self.points.push(p);
            self.rebuild();
            start = p;
        }
        let first = self.points[0];
        if distance(first, end) > self.snap * 2. {
            self.left_start = true;
        }
        if self.left_start && self.points.len() >= 3 && distance(first, end) <= self.snap {
            if let Some(area) = polygon_selection(self.points.clone()) {
                areas.push(area);
            }
            self.points.clear();
            self.grid.clear();
            self.large.clear();
            self.points.push(end);
            self.left_start = false;
        } else if self.points.len() < 131072 {
            self.points.push(end);
            self.index(self.points.len() - 2);
        }
        areas
    }
}
fn distance(a: Point, b: Point) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}
fn crossing(a: Point, b: Point, c: Point, d: Point) -> Option<(f64, Point)> {
    let cross = |x: [f64; 2], y: [f64; 2]| x[0] * y[1] - x[1] * y[0];
    let r = [
        f64::from(b.x) - f64::from(a.x),
        f64::from(b.y) - f64::from(a.y),
    ];
    let s = [
        f64::from(d.x) - f64::from(c.x),
        f64::from(d.y) - f64::from(c.y),
    ];
    let q = [
        f64::from(c.x) - f64::from(a.x),
        f64::from(c.y) - f64::from(a.y),
    ];
    let denominator = cross(r, s);
    if denominator.abs() < 1e-9 {
        return None;
    }
    let t = cross(q, s) / denominator;
    let u = cross(q, r) / denominator;
    (t > 1e-6 && t <= 1. && (0. ..=1.).contains(&u)).then(|| {
        (
            t,
            Point {
                x: (f64::from(a.x) + t * r[0]) as f32,
                y: (f64::from(a.y) + t * r[1]) as f32,
            },
        )
    })
}
fn polygon_selection(points: Vec<Point>) -> Option<Selection> {
    if points.len() < 3 {
        return None;
    }
    let area: f64 = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .take(points.len())
        .map(|(a, b)| f64::from(a.x) * f64::from(b.y) - f64::from(b.x) * f64::from(a.y))
        .sum();
    (area.abs() > 0.0001)
        .then(|| Selection::polygon(points).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dry_selection_resolves_taps_only_on_release() {
        use layer_core::{default_brush, DefaultBrushPreset::*};
        for preset in [Pencil, PointyPencil, ShadingPencil, Charcoal, Chalk, PastelBlock, Crayon] {
            for scale in [0.1_f32, 1., 10.] { for drag in [false, true] {
                let transform = ViewTransform { surface_to_document: [scale.recip(), 0., 0., scale.recip(), 0., 0.], ..ViewTransform::IDENTITY };
                let brush = default_brush(preset);
                let mut stroke = SelectionStroke::new(1, brush.clone(), transform, PressureCurve::default(), None, None);
                let mut live = Vec::new();
                let mut pen = crate::test_support::event(1, PenPhase::Down, 32.);
                pen.pressure = 0.2;
                stroke.push(pen, &mut live);
                assert!(live.is_empty(), "{preset:?}: down must remain undecided");
                pen.sequence += 1; pen.timestamp_ns += 16_000_000; pen.phase = PenPhase::Move; pen.pressure = 0.8;
                pen.surface_position.x += 0.5;
                stroke.push(pen, &mut live);
                assert!(live.is_empty(), "{preset:?}: held pressure must remain undecided");
                if drag {
                    pen.sequence += 1; pen.timestamp_ns += 16_000_000; pen.surface_position.x += 64.;
                    stroke.push(pen, &mut live);
                    assert!(!live.is_empty());
                }
                pen.sequence += 1; pen.timestamp_ns += 16_000_000; pen.phase = PenPhase::Up; pen.pressure = 0.;
                stroke.push(pen, &mut live);
                assert!(stroke.finished_replay().is_none(), "{preset:?}: Off taper does not replay");
                if drag {
                    assert!(live.iter().any(|dab|!dab.is_completion()),"{preset:?}: drag retains its moving body");
                    assert!(live.iter().filter(|dab|!dab.is_completion()).all(|dab|dab.motion!=[0.,0.]),"{preset:?}");
                    assert_eq!(live.iter().filter(|dab|dab.is_completion()).count(),2,"{preset:?}: both ends complete");
                } else {
                    assert_eq!(live.len(), 1, "{preset:?}");
                    let mut reference = SelectionStroke::new(1, brush, transform, PressureCurve::default(), None, None);
                    let mut peak = Vec::new();
                    reference.push(crate::PenEvent {phase: PenPhase::Down, pressure: 0.8, ..pen}, &mut peak);
                    reference.push(pen, &mut peak);
                    assert_eq!(live[0].radii, peak[0].radii, "{preset:?}: real peak pressure");
                    assert_eq!(live[0].flow, peak[0].flow);
                    assert_eq!(live[0].motion, [0., 0.]);
                }
            }}
        }
    }
    #[test]
    fn selection_strokes_leave_out_the_second_tip() {
        let mut brush = layer_core::DefaultBrushPreset::ALL.into_iter().map(layer_core::default_brush)
            .find(|brush| brush.is_stamp() && !brush.wet_mix.is_active()).unwrap();
        let mut second = layer_core::BrushSecond { join: layer_core::SecondBrushJoin::Multiply, ..Default::default() };
        second.brush.spacing = 0.005;
        second.brush.shape.count = 16;
        brush.second_brush = Some(second);
        assert!(brush.active_second_brush().is_some());
        let mut stroke = SelectionStroke::new(1, brush, ViewTransform::IDENTITY, PressureCurve::default(), None, None);
        let mut live = Vec::new();
        for (sequence, phase, at) in [(1, PenPhase::Down, 32.), (2, PenPhase::Move, 400.), (3, PenPhase::Up, 800.)] {
            stroke.push(crate::test_support::event(sequence, phase, at), &mut live);
        }
        let _ = stroke.cursor(crate::test_support::event(4, PenPhase::Move, 820.));
        let mut second = Vec::new();
        stroke.generator.drain_second(&mut second);
        assert!(!live.is_empty() && second.is_empty() && stroke.style().second_brush.is_none());
    }

    #[test]
    fn masks_replay_at_release_only_when_the_taper_changes_them() {
        for preset in [layer_core::DefaultBrushPreset::GPen, layer_core::DefaultBrushPreset::Pencil] {
            for (taper, x, replays) in [([2., 0.], 200., true), ([0., 2.], 200., true), ([2., 2.], 32., false)] {
                let mut brush = layer_core::default_brush(preset);
                brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: taper, ..Default::default() };
                let mut stroke = SelectionStroke::new(1, brush, ViewTransform::IDENTITY, PressureCurve::default(), None, None);
                let mut live = Vec::new();
                for (sequence, phase, at) in [(1, PenPhase::Down, 32.), (2, PenPhase::Move, (32. + x) / 2.), (3, PenPhase::Up, x)] {
                    stroke.push(crate::test_support::event(sequence, phase, at), &mut live);
                }
                assert_eq!(stroke.finished_replay().is_some(), replays, "{preset:?} {taper:?} over {x}");
            }
        }
    }

    #[test]
    fn large_gpen_publishes_every_real_endpoint_and_replays_the_same_path() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.diameter = 800.;
        brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [0., 1.], ..Default::default() };
        let mut stroke = SelectionStroke::new(
            1,
            brush,
            ViewTransform::IDENTITY,
            PressureCurve::default(),
            None,
            None,
        );
        let mut live = Vec::new();
        for i in 0..=10 {
            let before = live.len();
            let event = PenEvent {
                device_id: 1,
                sequence: i,
                timestamp_ns: i * 8_000_000,
                view_revision: 0,
                surface_position: p(100. + i as f32 * 2., 100.),
                pressure: 0.7,
                tilt_radians: [0.; 2],
                twist_radians: 0.,
                distance: 0.,
                phase: if i == 0 {
                    PenPhase::Down
                } else {
                    PenPhase::Move
                },
                tool: crate::ToolKind::Pen,
                flags: SampleFlags::PRIMARY,
            };
            stroke.push(event, &mut live);
            assert!(
                live.len() > before,
                "sample {i} must advance coverage before half-diameter spacing"
            );
            assert_eq!(live.last().unwrap().center, event.surface_position);
            let real_count = live.len();
            stroke.push(
                PenEvent {
                    flags: SampleFlags::PREDICTED,
                    ..event
                },
                &mut live,
            );
            assert_eq!(live.len(), real_count);
        }
        let replay = stroke.finished_replay().unwrap();
        let mut replayed = replay.iter().map(|dab| dab.center);
        assert!(live.iter().all(|dab| replayed.any(|center| center == dab.center)), "the replay keeps every live contact");
        assert!(replay.iter().all(|dab| dab.center.y == 100. && (100.0..=120.).contains(&dab.center.x)), "on the same path");
        assert!(
            replay.last().unwrap().radii[0] < live.last().unwrap().radii[0],
            "end taper is still resolved on lift"
        );
    }
    fn p(x: f32, y: f32) -> Point {
        Point { x, y }
    }
    #[test]
    fn open_lines_and_retraces_do_not_close_but_near_start_does() {
        let mut loops = Loops::new(6.);
        for point in [
            p(10., 10.),
            p(50., 10.),
            p(10., 10.),
            p(50., 10.),
            p(50., 50.),
        ] {
            assert!(loops.push(point).is_empty());
        }
        assert_eq!(loops.push(p(11., 12.)).len(), 1);
        assert!(loops.push(p(90., 90.)).is_empty());
    }
    #[test]
    fn self_crossing_closes_only_the_loop_and_retains_open_tail() {
        let mut loops = Loops::new(1.);
        for point in [p(0., 0.), p(100., 0.), p(100., 100.), p(50., 100.)] {
            assert!(loops.push(point).is_empty());
        }
        let areas = loops.push(p(50., -50.));
        assert_eq!(areas.len(), 1);
        assert_eq!(loops.points, vec![p(0., 0.), p(50., 0.), p(50., -50.)]);
    }
}
