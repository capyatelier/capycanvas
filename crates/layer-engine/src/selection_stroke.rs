//! Real-contact selection gestures share brush sampling with artwork. Loop
//! detection indexes centerline segments, never the expanded brush footprint.
use crate::input::to_stroke_point;
use crate::{DabGenerator, PenEvent, PenPhase, PressureCurve, SampleFlags, ViewTransform};
use crate::brush::tapers;
use crate::symmetry::place_contacts;
use layer_core::{BrushSnapshot, Point, Selection, StrokeId, StrokeInk};
use layer_render::Dab;
use std::collections::{BTreeMap, BTreeSet};

pub struct SelectionStroke {
    id: u64,
    replay_points: Vec<layer_core::StrokePoint>,
    ink_changes: Vec<(u32, StrokeInk)>,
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
            ink_changes: Vec::new(),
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
        self.push_with_ink(event, dabs, None)
    }
    pub fn push_with_ink(&mut self, event: PenEvent, dabs: &mut Vec<Dab>, ink: Option<StrokeInk>) -> Vec<Selection> {
        if event.flags.contains(SampleFlags::PREDICTED)
            || event.flags.contains(SampleFlags::CORRECTION)
            || !matches!(event.phase, PenPhase::Down | PenPhase::Move | PenPhase::Up)
        {
            return Vec::new();
        }
        let start_ns = if event.phase == PenPhase::Down { event.timestamp_ns } else { self.start_ns };
        let point = to_stroke_point(event, self.transform, self.curve.clone(), start_ns);
        if !point.position.x.is_finite() || !point.position.y.is_finite() {
            return Vec::new();
        }
        self.start_ns = start_ns;
        let index = self.real_points;
        if index > 0 && let Some(raw) = ink {
            let next = self.resolve_ink(raw);
            crate::canvas::append_ink_change_with(
                &mut self.ink_changes, index, index + 1, &self.brush, next, layer_core::color::RgbSpace::Srgb, |_| 0.0,
            );
        }
        if tapers(&self.brush) {
            self.replay_points.push(point);
        }
        self.real_points += 1;
        // Masks accumulate real contacts without artwork's disposable tail
        // preview. Publish the swept endpoint on every sample so large nibs
        // do not wait half a diameter before their coverage refreshes.
        let mut contacts = Vec::new();
        feed_point(&mut self.generator, index, point, &self.ink_changes, &self.brush, event.phase == PenPhase::Up, &mut contacts);
        place_contacts(&self.style, &contacts, dabs);
        let areas = self.loops.as_mut().map_or_else(Vec::new, |loops| loops.push(point.position));
        match self.style.symmetry {
            Some(symmetry) => areas.into_iter().map(|area| area.repeated(symmetry.guide)).collect(),
            None => areas,
        }
    }
    fn resolve_ink(&self, raw: StrokeInk) -> StrokeInk {
        let mut next = self.ink_changes.last().map_or_else(|| StrokeInk::from_brush(&self.brush), |&(_, ink)| ink);
        if raw.diameter.is_finite() {
            let (lower, upper) = self.brush.size_bounds_for(raw.diameter);
            next.diameter = raw.diameter.clamp(lower, upper).clamp(0.01, layer_core::MAX_BRUSH_DIAMETER);
        }
        if !self.brush.has_strength_scaled_cutoff() && raw.flow.is_finite() {
            next.flow = raw.flow.clamp(0.0, 1.0);
        }
        next.tip = raw.tip.normalize(&self.brush);
        next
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
        replay_points(&mut generator, &stroke.points, &self.ink_changes, &stroke.brush, &mut dabs);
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
        let ink = self.ink_changes.last().map(|&(_, ink)| ink);
        self.generator.clone().cursor_contacts_with_ink(point, &self.brush, ink)
    }
}

fn feed_point(
    generator: &mut DabGenerator, index: usize, point: layer_core::StrokePoint,
    changes: &[(u32, StrokeInk)], brush: &BrushSnapshot, ending: bool, dabs: &mut Vec<Dab>,
) {
    if !changes.is_empty() || generator.is_ordered() {
        generator.advance_ink(index, changes, brush);
    }
    if ending {
        generator.append_end(point, brush, dabs);
        generator.finish(brush, dabs);
    } else {
        generator.append(point, brush, dabs);
        generator.flush_contact(brush, dabs);
    }
}

fn replay_points(
    generator: &mut DabGenerator, points: &[layer_core::StrokePoint],
    changes: &[(u32, StrokeInk)], brush: &BrushSnapshot, dabs: &mut Vec<Dab>,
) {
    let mut shown = 0;
    for (index, point) in points.iter().copied().enumerate() {
        if shown == 0 && changes.get(1).is_some_and(|&(at, _)| at as usize <= index) { shown = 2; }
        while shown > 0 && changes.get(shown).is_some_and(|&(at, _)| at as usize <= index) { shown += 1; }
        feed_point(generator, index, point, &changes[..shown], brush, index + 1 == points.len(), dabs);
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

    fn dab_bits(dabs: &[Dab]) -> Vec<Vec<u32>> {
        dabs.iter()
            .map(|d| {
                vec![
                    d.center.x.to_bits(), d.center.y.to_bits(), d.radii[0].to_bits(), d.radii[1].to_bits(),
                    d.rotation[0].to_bits(), d.rotation[1].to_bits(),
                    d.motion[0].to_bits(), d.motion[1].to_bits(),
                    d.color_rgba_linear[0].to_bits(), d.color_rgba_linear[1].to_bits(),
                    d.color_rgba_linear[2].to_bits(), d.color_rgba_linear[3].to_bits(),
                    d.flow.to_bits(), d.hardness.to_bits(),
                    d.texture_sign[0].to_bits(), d.texture_sign[1].to_bits(),
                    d.material[0].to_bits(), d.material[1].to_bits(), d.material[2].to_bits(), d.material[3].to_bits(),
                    d.previous[0].to_bits(), d.previous[1].to_bits(), d.previous[2].to_bits(), d.previous[3].to_bits(),
                    d.contact[0].to_bits(), d.contact[1].to_bits(), d.contact[2].to_bits(), d.contact[3].to_bits(),
                    d.previous_contact[0].to_bits(), d.previous_contact[1].to_bits(),
                    d.previous_contact[2].to_bits(), d.previous_contact[3].to_bits(),
                    d.dilution.to_bits(),
                    d.live.size_scale.to_bits(), d.live.strength.to_bits(),
                    d.live.colors[0][0].to_bits(), d.live.colors[0][1].to_bits(),
                    d.live.colors[0][2].to_bits(), d.live.colors[0][3].to_bits(),
                    d.live.colors[1][0].to_bits(), d.live.colors[1][1].to_bits(),
                    d.live.colors[1][2].to_bits(), d.live.colors[1][3].to_bits(),
                    u32::from(d.live.run_start), u32::from(d.live.has_colors),
                ]
            })
            .collect()
    }

    fn sample(seq: u64, phase: PenPhase, x: f32, y: f32, pressure: f32, ms: u64) -> PenEvent {
        PenEvent {
            device_id: 1,
            sequence: seq,
            timestamp_ns: ms * 1_000_000,
            view_revision: 0,
            surface_position: p(x, y),
            pressure,
            tilt_radians: [0.; 2],
            twist_radians: 0.,
            distance: 0.,
            phase,
            tool: crate::ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        }
    }

    #[test]
    fn live_size_and_cursor_ignore_invalid_predicted_and_correction_samples() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.diameter = 20.;
        brush.aspect = 1.;
        brush.mappings = std::sync::Arc::from([]);
        brush.taper = layer_core::BrushTaper::default();
        let down_ink = StrokeInk::from_brush(&brush);
        let alt_color = [0.1, 0.8, 0.2, 1.0];

        let mut stroke = SelectionStroke::new(7, brush.clone(), ViewTransform::IDENTITY, PressureCurve::default(), None, None);
        let mut twin = SelectionStroke::new(7, brush, ViewTransform::IDENTITY, PressureCurve::default(), None, None);
        let (mut dabs, mut twin_dabs) = (Vec::new(), Vec::new());

        let mut bad_down = sample(0, PenPhase::Down, f32::NAN, 100., 0.8, 900);
        assert!(stroke.push_with_ink(bad_down, &mut dabs, Some(StrokeInk { diameter: 90., ..down_ink })).is_empty());
        assert!(dabs.is_empty() && stroke.real_points == 0 && stroke.start_ns == 0 && stroke.ink_changes.is_empty());

        let mut seq = 1u64;
        let mut t = 10u64;
        let down = sample(seq, PenPhase::Down, 20., 100., 0.7, t);
        stroke.push_with_ink(down, &mut dabs, Some(StrokeInk { diameter: 90., color: alt_color, ..down_ink }));
        twin.push_with_ink(down, &mut twin_dabs, None);
        assert!(stroke.ink_changes.is_empty());
        assert!((dabs.last().unwrap().radii[0] - 10.).abs() < 1e-4);
        let cursor_initial = stroke.cursor(sample(990, PenPhase::Move, 24., 100., 0.7, t + 4));
        assert!((cursor_initial[0].radii[0] - 10.).abs() < 1e-4);

        for i in 1..=16u64 {
            seq += 1; t += 8;
            let x = 20. + i as f32 * 12.;
            let ev = sample(seq, PenPhase::Move, x, 100., 0.7, t);
            let ink = match i % 3 {
                0 => None,
                1 => Some(StrokeInk { color: alt_color, ..down_ink }),
                _ => Some(StrokeInk { diameter: f32::NAN, flow: f32::INFINITY, color: alt_color, ..down_ink }),
            };
            let before = dabs.len();
            stroke.push_with_ink(ev, &mut dabs, ink);
            twin.push_with_ink(ev, &mut twin_dabs, ink);
            assert!(dabs.len() > before);
            assert!(dabs[before..].iter().all(|d| (d.radii[0] - 10.).abs() < 1e-4));
            if i == 8 {
                let poisoned = Some(StrokeInk { diameter: 95., flow: 0.2, ..down_ink });
                stroke.push_with_ink(PenEvent { flags: SampleFlags::PREDICTED, ..ev }, &mut dabs, poisoned);
                stroke.push_with_ink(PenEvent { flags: SampleFlags::CORRECTION, ..ev }, &mut dabs, poisoned);
                stroke.push_with_ink(PenEvent { phase: PenPhase::Hover, ..ev }, &mut dabs, poisoned);
                stroke.push_with_ink(PenEvent { phase: PenPhase::Cancel, ..ev }, &mut dabs, poisoned);
                stroke.push_with_ink(PenEvent { surface_position: p(f32::INFINITY, 100.), ..ev }, &mut dabs, poisoned);
                bad_down.sequence = seq + 500;
                stroke.push_with_ink(bad_down, &mut dabs, poisoned);
                for rep in 0..3 {
                    let c = stroke.cursor(sample(991 + rep, PenPhase::Move, x + 4., 100., 0.7, t + 2));
                    assert!((c[0].radii[0] - 10.).abs() < 1e-4);
                }
            }
        }
        assert!(stroke.ink_changes.is_empty());

        for i in 1..=6u64 {
            seq += 1; t += 8;
            let x = 212. + i as f32 * 16.;
            let ev = sample(seq, PenPhase::Move, x, 100., 0.7, t);
            let ink = if i == 1 {
                Some(StrokeInk { diameter: 60., color: alt_color, ..down_ink })
            } else if i == 3 {
                Some(StrokeInk { diameter: f32::NAN, ..down_ink })
            } else {
                None
            };
            let before = dabs.len();
            stroke.push_with_ink(ev, &mut dabs, ink);
            twin.push_with_ink(ev, &mut twin_dabs, ink);
            assert!(dabs.len() > before);
            if i >= 2 {
                assert!(dabs[before..].iter().all(|d| (d.radii[0] - 30.).abs() < 1e-4));
            }
            if i == 2 {
                let poisoned = Some(StrokeInk { diameter: 12., ..down_ink });
                stroke.push_with_ink(PenEvent { flags: SampleFlags::PREDICTED, ..ev }, &mut dabs, poisoned);
                stroke.push_with_ink(PenEvent { flags: SampleFlags::CORRECTION, ..ev }, &mut dabs, poisoned);
                for rep in 0..4 {
                    let phase = if rep % 2 == 0 { PenPhase::Move } else { PenPhase::Hover };
                    let c = stroke.cursor(sample(995 + rep, phase, x + 4., 100., 0.7, t + 2));
                    assert!((c[0].radii[0] - 30.).abs() < 1e-4);
                }
            }
        }

        for i in 1..=6u64 {
            seq += 1; t += 8;
            let x = 308. + i as f32 * 16.;
            let phase = if i == 6 { PenPhase::Up } else { PenPhase::Move };
            let ev = sample(seq, phase, x, 100., 0.7, t);
            let ink = (i == 1).then_some(StrokeInk { diameter: 20., color: alt_color, ..down_ink });
            let before = dabs.len();
            stroke.push_with_ink(ev, &mut dabs, ink);
            twin.push_with_ink(ev, &mut twin_dabs, ink);
            if (2..6).contains(&i) {
                assert!(dabs[before..].iter().all(|d| (d.radii[0] - 10.).abs() < 1e-4));
            }
        }
        let cursor_final = stroke.cursor(sample(999, PenPhase::Hover, 420., 100., 0.2, t + 8));
        assert!((cursor_final[0].radii[0] - 10.).abs() < 1e-4);
        assert!(dabs.iter().all(|d| d.color_rgba_linear[..3] == down_ink.color[..3]));
        assert_eq!(dab_bits(&dabs), dab_bits(&twin_dabs));
    }

    #[test]
    fn causal_and_ordered_live_ink_replay_silence_symmetry_and_taper() {
        let symmetry = Some(layer_core::Symmetry {
            center: p(250., 100.),
            axis: p(0., 1.),
            mode: layer_core::SymmetryMode::Mirror,
            sections: 2,
        });
        for (ordered, preset, fixed_taper) in [
            (false, layer_core::DefaultBrushPreset::GPen, Some([0., 2.])),
            (false, layer_core::DefaultBrushPreset::Pencil, Some([2., 2.])),
            (true, layer_core::DefaultBrushPreset::GPen, None),
            (true, layer_core::DefaultBrushPreset::Airbrush, None),
        ] {
            let mut brush = layer_core::default_brush(preset);
            brush.diameter = 20.;
            brush.flow = 0.9;
            brush.stabilization.filter = if ordered {
                layer_core::InputFilter::Ordered
            } else {
                layer_core::InputFilter::Causal
            };
            if let Some(widths) = fixed_taper {
                brush.taper = layer_core::BrushTaper {
                    mode: layer_core::TaperMode::Fixed,
                    fixed_widths: widths,
                    ..Default::default()
                };
            }
            brush.prepare_motion_kernels(None);
            let down = StrokeInk::from_brush(&brush);
            let big = StrokeInk { diameter: 52., flow: 0.65, ..down };
            let silent = StrokeInk { diameter: 52., flow: 0.0, ..down };
            let resumed = StrokeInk { diameter: 34., flow: 0.85, ..down };
            let lift = StrokeInk { diameter: 26., flow: 0.7, ..down };

            let script: Vec<(PenEvent, Option<StrokeInk>)> = vec![
                (sample(1, PenPhase::Down, 40., 100., 0.30, 0), None),
                (sample(2, PenPhase::Move, 40., 100., 0.55, 8), None),
                (sample(3, PenPhase::Move, 40., 100., 0.80, 16), None),
                (sample(4, PenPhase::Move, 44., 100., 0.75, 24), None),
                (sample(5, PenPhase::Move, 44., 100., 0.45, 32), None),
                (sample(6, PenPhase::Move, 44., 100., 0.90, 40), None),
                (sample(7, PenPhase::Move, 64., 100., 0.85, 48), Some(big)),
                (sample(8, PenPhase::Move, 96., 100., 0.85, 56), None),
                (sample(9, PenPhase::Move, 128., 100., 0.85, 64), Some(silent)),
                (sample(10, PenPhase::Move, 160., 100., 0.85, 72), None),
                (sample(11, PenPhase::Move, 192., 100., 0.85, 80), None),
                (sample(12, PenPhase::Move, 224., 100., 0.85, 88), Some(resumed)),
                (sample(13, PenPhase::Move, 256., 100., 0.85, 96), None),
                (sample(14, PenPhase::Move, 288., 100., 0.85, 104), None),
                (sample(15, PenPhase::Up, 312., 100., 0.60, 112), Some(lift)),
            ];

            let mut stroke = SelectionStroke::new(19, brush.clone(), ViewTransform::IDENTITY, PressureCurve::default(), None, symmetry);
            let mut live = Vec::new();
            let mut accepted_points = Vec::new();
            let mut mid_silent_dabs = 0usize;
            for (i, (ev, ink)) in script.iter().copied().enumerate() {
                let before = live.len();
                stroke.push_with_ink(ev, &mut live, ink);
                if i == 10 {
                    mid_silent_dabs = live[before..].iter().filter(|d| d.flow > 0.0 && d.contact[0] > 0.0).count();
                }
                accepted_points.push(to_stroke_point(ev, ViewTransform::IDENTITY, PressureCurve::default(), 0));
            }
            assert!(!live.is_empty(), "{preset:?} ordered={ordered}");
            assert_eq!(live.len() % 2, 0, "{preset:?} ordered={ordered}: mirror symmetry pairs every contact");
            assert_eq!(mid_silent_dabs, 0, "{preset:?} ordered={ordered}: silence produces no visible paint");
            assert!(live.iter().any(|d| d.center.x > 224. && (d.flow > 0. || d.contact[0] > 0.)), "{preset:?} ordered={ordered}: painting resumes");

            let mut replay_gen = DabGenerator::new(layer_core::color::RgbSpace::Srgb);
            replay_gen.reset_for_stroke(StrokeId(19), &stroke.brush);
            let mut raw_replay = Vec::new();
            replay_points(&mut replay_gen, &accepted_points, &stroke.ink_changes, &stroke.brush, &mut raw_replay);
            let mut placed_replay = Vec::new();
            place_contacts(&stroke.style, &raw_replay, &mut placed_replay);
            assert_eq!(dab_bits(&placed_replay), dab_bits(&live), "{preset:?} ordered={ordered}: prefix replay matches live");

            if ordered {
                let ctx = layer_core::OrderedStrokeContext {
                    destep_until: u32::MAX,
                    ..layer_core::OrderedStrokeContext::for_view(true, stroke.brush.stabilization.input_scale, 1.0)
                };
                let mut destep_live = DabGenerator::new(layer_core::color::RgbSpace::Srgb);
                destep_live.reset_for_stroke_with_context(StrokeId(19), &stroke.brush, ctx);
                let mut live_destep = Vec::new();
                let mut seen = Vec::new();
                for (index, ((_, ink), &pt)) in script.iter().zip(&accepted_points).enumerate() {
                    if index > 0 && let Some(raw) = *ink {
                        crate::canvas::append_ink_change_with(
                            &mut seen, index, index + 1, &stroke.brush, raw, layer_core::color::RgbSpace::Srgb, |_| 0.0,
                        );
                    }
                    feed_point(&mut destep_live, index, pt, &seen, &stroke.brush, index + 1 == accepted_points.len(), &mut live_destep);
                }
                let mut destep_replay = DabGenerator::new(layer_core::color::RgbSpace::Srgb);
                destep_replay.reset_for_stroke_with_context(StrokeId(19), &stroke.brush, ctx);
                let mut replayed_destep = Vec::new();
                replay_points(&mut destep_replay, &accepted_points, &stroke.ink_changes, &stroke.brush, &mut replayed_destep);
                assert_eq!(dab_bits(&replayed_destep), dab_bits(&live_destep), "{preset:?}: ordered destep prefix hides first anchor");

                let mut naive = DabGenerator::new(layer_core::color::RgbSpace::Srgb);
                naive.reset_for_stroke_with_context(StrokeId(19), &stroke.brush, ctx);
                let mut naive_dabs = Vec::new();
                let mut naive_shown = 0;
                for (index, pt) in accepted_points.iter().copied().enumerate() {
                    while stroke.ink_changes.get(naive_shown).is_some_and(|&(at, _)| at as usize <= index) {
                        naive_shown += 1;
                    }
                    feed_point(&mut naive, index, pt, &stroke.ink_changes[..naive_shown], &stroke.brush, index + 1 == accepted_points.len(), &mut naive_dabs);
                }
                if !stroke.brush.is_stamp() {
                    assert_ne!(dab_bits(&naive_dabs), dab_bits(&live_destep), "{preset:?}: exposing first anchor early changes split_rest");
                }
            }

            if fixed_taper.is_some() {
                let replaced = stroke.finished_replay().expect("tapered stroke must replay");
                assert_eq!(replaced.len() % 2, 0);
                let mut constant = SelectionStroke::new(19, brush, ViewTransform::IDENTITY, PressureCurve::default(), None, symmetry);
                let mut constant_live = Vec::new();
                for (ev, _) in &script {
                    constant.push(*ev, &mut constant_live);
                }
                let constant_replay = constant.finished_replay().expect("constant tapered stroke must replay");
                assert_ne!(dab_bits(&replaced), dab_bits(&constant_replay), "{preset:?}: taper replay reflects live ink changes");
                let max_replaced = replaced.iter().map(|d| d.radii[0]).fold(0.0_f32, f32::max);
                let max_constant = constant_replay.iter().map(|d| d.radii[0]).fold(0.0_f32, f32::max);
                assert!(max_replaced > max_constant * 1.5, "{preset:?}: replay keeps enlarged live size");
            } else {
                assert!(stroke.finished_replay().is_none());
            }
        }
    }

    #[test]
    fn strength_scaled_cutoff_follows_remaining_tip_not_removed_child() {
        for parent_has_cutoff in [false, true] {
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Airbrush);
            brush.diameter = 20.;
            brush.flow = 0.8;
            brush.mappings = std::sync::Arc::from([]);
            brush.rendering.accumulation = layer_core::BrushAccumulation::Uniform;
            brush.shape.amplitude_law = layer_core::AmplitudeLaw::Symmetric;
            brush.rendering.alpha_threshold = if parent_has_cutoff { 0.5 } else { 0.0 };
            assert_eq!(brush.has_strength_scaled_cutoff(), parent_has_cutoff);

            let mut second = layer_core::BrushSecond { join: layer_core::SecondBrushJoin::Multiply, ..Default::default() };
            second.brush.rendering.accumulation = layer_core::BrushAccumulation::Uniform;
            second.brush.shape.amplitude_law = layer_core::AmplitudeLaw::Symmetric;
            second.brush.rendering.alpha_threshold = if parent_has_cutoff { 0.0 } else { 0.5 };
            brush.second_brush = Some(second);

            let down = StrokeInk::from_brush(&brush);
            let mut stroke = SelectionStroke::new(31, brush, ViewTransform::IDENTITY, PressureCurve::default(), None, None);
            let mut dabs = Vec::new();
            stroke.push_with_ink(sample(1, PenPhase::Down, 20., 100., 1.0, 0), &mut dabs, None);
            let down_flow = dabs.last().unwrap().flow;

            let flow_only = StrokeInk { flow: 0.25, ..down };
            let before = dabs.len();
            stroke.push_with_ink(sample(2, PenPhase::Move, 80., 100., 1.0, 16), &mut dabs, Some(flow_only));
            let after_flow = dabs[before..].last().unwrap().flow;

            if parent_has_cutoff {
                assert!(stroke.ink_changes.is_empty());
                assert!((after_flow - down_flow).abs() < 1e-4);
                stroke.push_with_ink(
                    sample(3, PenPhase::Move, 160., 100., 1.0, 32),
                    &mut dabs,
                    Some(StrokeInk { diameter: 48., flow: 0.25, ..down }),
                );
                let before_hold = dabs.len();
                stroke.push_with_ink(sample(4, PenPhase::Move, 240., 100., 1.0, 48), &mut dabs, None);
                let last = dabs[before_hold..].last().unwrap();
                assert!((last.radii[0] - 24.).abs() < 1e-4);
                assert!((last.flow - down_flow).abs() < 1e-4);
                assert!((stroke.ink_changes.last().unwrap().1.flow - 0.8).abs() < 1e-6);
            } else {
                assert!(!stroke.ink_changes.is_empty());
                assert!(after_flow < down_flow * 0.5);
                assert!((stroke.ink_changes.last().unwrap().1.flow - 0.25).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn unchanged_matches_push_byte_for_byte_and_untapered_changes_stay_sparse() {
        for (ordered, taper_on) in [(false, false), (false, true), (true, false)] {
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
            brush.diameter = 20.;
            brush.stabilization.filter = if ordered {
                layer_core::InputFilter::Ordered
            } else {
                layer_core::InputFilter::Causal
            };
            brush.taper = if taper_on {
                layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [0., 2.], ..Default::default() }
            } else {
                layer_core::BrushTaper::default()
            };
            brush.prepare_motion_kernels(None);
            let down = StrokeInk::from_brush(&brush);
            let same_but_color = StrokeInk { color: [0.2, 0.3, 0.9, 1.0], secondary: [0.9, 0.1, 0.4, 1.0], ..down };

            let mut old_stroke = SelectionStroke::new(41, brush.clone(), ViewTransform::IDENTITY, PressureCurve::default(), None, None);
            let mut new_stroke = SelectionStroke::new(41, brush, ViewTransform::IDENTITY, PressureCurve::default(), None, None);
            let (mut old_dabs, mut new_dabs) = (Vec::new(), Vec::new());
            for i in 0..=10u64 {
                let phase = if i == 0 { PenPhase::Down } else if i == 10 { PenPhase::Up } else { PenPhase::Move };
                let ev = sample(i + 1, phase, 20. + i as f32 * 18., 100., 0.7, i * 8);
                old_stroke.push(ev, &mut old_dabs);
                new_stroke.push_with_ink(ev, &mut new_dabs, if i % 2 == 0 { None } else { Some(same_but_color) });
            }
            assert_eq!(dab_bits(&new_dabs), dab_bits(&old_dabs));
            assert!(new_stroke.ink_changes.is_empty() && new_stroke.ink_changes.capacity() == 0);
            assert_eq!(
                new_stroke.finished_replay().as_deref().map(dab_bits),
                old_stroke.finished_replay().as_deref().map(dab_bits),
            );
        }

        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.diameter = 20.;
        brush.taper = layer_core::BrushTaper::default();
        brush.bounds.minimum_size = 5.;
        brush.bounds.maximum_size = 60.;
        brush.options = Some(std::sync::Arc::new(layer_core::BrushOptions {
            spacing_caps_size: true,
            ..Default::default()
        }));
        let down = StrokeInk::from_brush(&brush);
        let mut stroke = SelectionStroke::new(42, brush, ViewTransform::IDENTITY, PressureCurve::default(), None, None);
        let mut dabs = Vec::new();
        for i in 0..20u64 {
            let phase = if i == 0 { PenPhase::Down } else if i == 19 { PenPhase::Up } else { PenPhase::Move };
            let ev = sample(i + 1, phase, 20. + i as f32 * 10., 100., 0.7, i * 8);
            let ink = match i {
                5 => Some(StrokeInk { diameter: 40., ..down }),
                12 => Some(StrokeInk { diameter: 20., ..down }),
                17 => Some(StrokeInk { diameter: 1.0, flow: -0.5, ..down }),
                18 => Some(StrokeInk { diameter: 900., flow: 2.0, ..down }),
                19 => Some(StrokeInk { diameter: 900., flow: 2.0, color: [0.3, 0.7, 0.1, 1.0], ..down }),
                _ => None,
            };
            stroke.push_with_ink(ev, &mut dabs, ink);
        }
        assert!(stroke.replay_points.is_empty());
        assert!(stroke.finished_replay().is_none());
        let expected = vec![
            (4, 20., down.flow),
            (5, 40., down.flow),
            (11, 40., down.flow),
            (12, 20., down.flow),
            (16, 20., down.flow),
            (17, 5., 0.0),
            (18, 60., 1.0),
        ];
        let got: Vec<(u32, f32, f32)> = stroke.ink_changes.iter().map(|&(idx, v)| (idx, v.diameter, v.flow)).collect();
        assert_eq!(got, expected);
        assert!(stroke.ink_changes.iter().all(|&(_, v)| v.color == down.color && v.secondary == down.secondary));
    }
}
