use std::f32::consts::{PI, TAU};

pub const RATE_HZ: u64 = 240;
const PATH_MARGIN: f32 = 0.08;
const MAX_INSET_FRACTION: f32 = 0.35;
const REWORK_HOLD_MS: u32 = 1000;
const BLOCK_IN_SECTION_S: f32 = 1.5;

pub const fn slot_ns(slot: u64) -> u64 {
    (slot * 1_000_000_000 + RATE_HZ / 2) / RATE_HZ
}

fn slot_at(ms: u32) -> u64 {
    (u64::from(ms) * RATE_HZ).div_ceil(1000)
}

fn slots(ms: u32) -> u64 {
    slot_at(ms).max(1)
}

fn triangle(cycles: f32) -> f32 {
    (TAU * cycles).sin().asin() * 2.0 / PI
}

pub fn tilt_radians(altitude_deg: f32, azimuth_deg: f32) -> [f32; 2] {
    let (altitude, azimuth) = (altitude_deg.to_radians(), azimuth_deg.to_radians());
    [azimuth.cos(), azimuth.sin()].map(|a| (altitude.cos() * a).atan2(altitude.sin()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureKind {
    BlockIn,
    Hatching,
    LongSweep,
    Flicks,
    Rework,
    SideShading,
}

impl GestureKind {
    pub const ALL: [Self; 6] = [Self::BlockIn, Self::Hatching, Self::LongSweep, Self::Flicks, Self::Rework, Self::SideShading];

    pub fn name(self) -> &'static str {
        match self {
            Self::BlockIn => "block-in",
            Self::Hatching => "hatching",
            Self::LongSweep => "long-sweep",
            Self::Flicks => "flicks",
            Self::Rework => "rework",
            Self::SideShading => "side-shading",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    pub fn default_duration_ms(self) -> u32 {
        match self {
            Self::BlockIn | Self::SideShading => 6000,
            Self::LongSweep => 8000,
            Self::Rework => 4000,
            Self::Hatching => self.cadence_ms(10),
            Self::Flicks => self.cadence_ms(6),
        }
    }

    pub fn min_duration_ms(self) -> u32 {
        match self {
            Self::Rework => REWORK_HOLD_MS + 500,
            Self::Hatching | Self::Flicks => self.cadence(0).0,
            Self::BlockIn | Self::LongSweep | Self::SideShading => 250,
        }
    }

    fn cadence(self, stroke: u32) -> (u32, u32) {
        match self {
            Self::Hatching => (300 + stroke * 73 % 201, 100 + stroke * 37 % 51),
            _ => (250, 150),
        }
    }

    fn cadence_ms(self, strokes: u32) -> u32 {
        (0..strokes).map(|k| self.cadence(k).0).sum::<u32>() + (0..strokes - 1).map(|k| self.cadence(k).1).sum::<u32>()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PenPoint {
    pub at: [f32; 2],
    pub pressure: f32,
    pub altitude_deg: f32,
    pub azimuth_deg: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub start_slot: u64,
    pub points: Vec<PenPoint>,
}

impl Stroke {
    pub fn samples(&self) -> usize {
        self.points.len() + 1
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gesture {
    pub aspect: f32,
    pub strokes: Vec<Stroke>,
}

impl Gesture {
    pub fn generate(kind: GestureKind, duration_ms: u32) -> Self {
        match kind {
            GestureKind::BlockIn => Self::single(1.5, duration_ms, |t, u| {
                let (section, local) = ((t / BLOCK_IN_SECTION_S) as u32, (t / BLOCK_IN_SECTION_S).fract());
                let turn = TAU * 3.0 * local;
                let offset = if section % 2 == 0 { [0.12 * turn.sin(), 0.18 * (1.0 - turn.cos())] } else { [0.0, 0.18 * triangle(3.0 * local)] };
                PenPoint { at: [0.15 + 0.7 * (1.0 - (2.0 * u - 1.0).abs()) + offset[0], 0.45 + offset[1]],
                    pressure: 0.65 + 0.24 * (TAU * 0.4 * t).sin(), altitude_deg: 55.0, azimuth_deg: 135.0 + 10.0 * (TAU * 0.1 * t).sin() }
            }),
            GestureKind::LongSweep => Self::single(1.8, duration_ms, |_, u| {
                let along = 0.15 * u + 0.85 * (u - (TAU * u).sin() / TAU);
                let ramp = (u / 0.2).min((1.0 - u) / 0.2).min(1.0);
                PenPoint { at: [0.02 + 0.96 * along, 0.5 + 0.42 * (TAU * along).sin()], pressure: 0.2 + 0.7 * ramp, altitude_deg: 50.0, azimuth_deg: 120.0 }
            }),
            GestureKind::Hatching => Self::cadenced(kind, 1.5, duration_ms, |stroke, u| {
                let offset = 0.06 * (stroke % 10) as f32;
                PenPoint { at: [0.06 + offset + 0.3 * u, 0.88 - 0.76 * u], pressure: 0.3 + 0.5 * (PI * u).sin(), altitude_deg: 60.0, azimuth_deg: 150.0 }
            }),
            GestureKind::Flicks => Self::cadenced(kind, 1.5, duration_ms, |stroke, u| {
                let (x, y) = (0.08 + 0.15 * (stroke % 6) as f32, 0.08 + 0.46 * ((stroke / 6) % 2) as f32);
                let travel = u * u;
                PenPoint { at: [x + 0.08 * travel, y + 0.42 * travel], pressure: 0.05 + 0.85 * (1.0 - u) * (1.0 - u),
                    altitude_deg: 65.0, azimuth_deg: 110.0 }
            }),
            GestureKind::Rework => {
                let drag_s = duration_ms.saturating_sub(REWORK_HOLD_MS) as f32 / 2000.0;
                let held_s = drag_s + REWORK_HOLD_MS as f32 / 1000.0;
                Self::single(1.5, duration_ms, move |t, _| {
                    let along = if t < drag_s { t / drag_s } else if t < held_s { 1.0 } else { (1.0 - (t - held_s) / drag_s).max(0.0) };
                    PenPoint { at: [0.1 + 0.8 * along, 0.5 + 0.25 * (TAU * 1.5 * along).sin()], pressure: 0.55 + 0.15 * (PI * along).sin(),
                        altitude_deg: 55.0, azimuth_deg: 140.0 }
                })
            }
            GestureKind::SideShading => Self::single(1.5, duration_ms, |t, u| {
                PenPoint { at: [0.1 + 0.75 * u, 0.5 + 0.4 * triangle(2.0 * t)], pressure: 0.35 + 0.1 * (PI * u).sin(), altitude_deg: 30.0, azimuth_deg: 200.0 }
            }),
        }
    }

    pub fn tap(at: [f32; 2]) -> Self {
        Self { aspect: 1.0, strokes: vec![Stroke { start_slot: 0, points: vec![PenPoint { at, pressure: 0.8, altitude_deg: 60.0, azimuth_deg: 135.0 }] }] }
    }

    pub fn lines(lines: &[([f32; 2], [f32; 2])], duration_ms: u32, gap_ms: u32) -> Self {
        let (count, gap) = (slots(duration_ms), slots(gap_ms));
        let strokes = lines.iter().enumerate().map(|(index, &(from, to))| Stroke {
            start_slot: index as u64 * (count + 1 + gap),
            points: (0..count).map(|i| {
                let u = i as f32 / (count - 1).max(1) as f32;
                PenPoint { at: [from[0] + (to[0] - from[0]) * u, from[1] + (to[1] - from[1]) * u], pressure: 0.9, altitude_deg: 60.0, azimuth_deg: 135.0 }
            }).collect(),
        }).collect();
        Self { aspect: 1.0, strokes }
    }

    fn single(aspect: f32, duration_ms: u32, point: impl Fn(f32, f32) -> PenPoint) -> Self {
        let count = slots(duration_ms);
        let points = (0..count).map(|i| point(i as f32 / RATE_HZ as f32, i as f32 / (count - 1).max(1) as f32)).collect();
        Self { aspect, strokes: vec![Stroke { start_slot: 0, points }] }
    }

    fn cadenced(kind: GestureKind, aspect: f32, duration_ms: u32, point: impl Fn(u32, f32) -> PenPoint) -> Self {
        let (mut strokes, mut start_ms) = (Vec::new(), 0);
        for stroke in 0.. {
            let (stroke_ms, gap_ms) = kind.cadence(stroke);
            if stroke > 0 && start_ms + stroke_ms > duration_ms {
                break;
            }
            let (start, up) = (slot_at(start_ms), slot_at(start_ms + stroke_ms));
            let count = up - start;
            strokes.push(Stroke { start_slot: start, points: (0..count).map(|i| point(stroke, i as f32 / (count - 1).max(1) as f32)).collect() });
            start_ms += stroke_ms + gap_ms;
        }
        Self { aspect, strokes }
    }

    pub fn sample_count(&self) -> usize {
        self.strokes.iter().map(Stroke::samples).sum()
    }

    pub fn span_slots(&self) -> u64 {
        self.strokes.last().map_or(0, |stroke| stroke.start_slot + stroke.samples() as u64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewFacts {
    pub document: [u32; 2],
    pub document_to_surface: [f32; 6],
    pub work_area: [f32; 4],
}

impl ViewFacts {
    pub fn zoom(&self) -> f32 {
        self.document_to_surface[0].hypot(self.document_to_surface[1])
    }

    pub fn visible(&self) -> Option<[f32; 4]> {
        let [a, b, c, d, tx, ty] = self.document_to_surface;
        let [w, h] = self.document.map(|side| side as f32);
        let corners = [[0.0, 0.0], [w, 0.0], [0.0, h], [w, h]].map(|[x, y]| [a * x + c * y + tx, b * x + d * y + ty]);
        let min = [0, 1].map(|axis| corners.iter().map(|p| p[axis]).fold(f32::INFINITY, f32::min));
        let max = [0, 1].map(|axis| corners.iter().map(|p| p[axis]).fold(f32::NEG_INFINITY, f32::max));
        let [wx, wy, ww, wh] = self.work_area;
        let (left, top) = (min[0].max(wx), min[1].max(wy));
        let (right, bottom) = (max[0].min(wx + ww), max[1].min(wy + wh));
        (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
    }

    pub fn surface_to_document(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [a, b, c, d, tx, ty] = self.document_to_surface;
        let det = a * d - b * c;
        let (u, v) = (x - tx, y - ty);
        [(d * u - c * v) / det, (a * v - b * u) / det]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub visible: [f32; 4],
    pub path: [f32; 4],
    pub inset: f32,
    pub clipped: bool,
}

impl Placement {
    pub fn fit(view: &ViewFacts, footprint_px: f32, aspect: f32) -> Result<Self, String> {
        let visible = view.visible().ok_or("no part of the document is visible in the work area")?;
        let [x, y, w, h] = visible;
        let inner = [x + w * PATH_MARGIN, y + h * PATH_MARGIN, w * (1.0 - 2.0 * PATH_MARGIN), h * (1.0 - 2.0 * PATH_MARGIN)];
        let wanted = footprint_px * view.zoom() * 0.5;
        let cap = MAX_INSET_FRACTION * inner[2].min(inner[3]);
        let inset = wanted.min(cap);
        let room = [inner[2] - 2.0 * inset, inner[3] - 2.0 * inset];
        let scale = (room[0] / aspect).min(room[1]);
        let size = [scale * aspect, scale];
        let path = [inner[0] + inset + (room[0] - size[0]) * 0.5, inner[1] + inset + (room[1] - size[1]) * 0.5, size[0], size[1]];
        Ok(Self { visible, path, inset, clipped: wanted > cap })
    }

    pub fn map(&self, [u, v]: [f32; 2]) -> [f32; 2] {
        [self.path[0] + u * self.path[2], self.path[1] + v * self.path[3]]
    }

    pub fn margin_point(&self, side: usize) -> [f32; 2] {
        let [x, y, w, h] = self.visible;
        let half = PATH_MARGIN * 0.5;
        [[x + w * 0.5, y + h * half], [x + w * half, y + h * 0.5]][side % 2]
    }

    pub fn whole_visible(&self) -> Self {
        Self { path: self.visible, inset: 0.0, clipped: false, ..*self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(zoom: f32) -> ViewFacts {
        ViewFacts { document: [4000, 3000], document_to_surface: [zoom, 0.0, 0.0, zoom, 100.0, 50.0], work_area: [0.0, 0.0, 1600.0, 1000.0] }
    }

    #[test]
    fn gestures_are_deterministic_and_sampled_on_one_240_hz_grid() {
        assert_eq!((slot_ns(0), slot_ns(1), slot_ns(2), slot_ns(240)), (0, 4_166_667, 8_333_333, 1_000_000_000));
        for kind in GestureKind::ALL {
            let gesture = Gesture::generate(kind, kind.default_duration_ms());
            assert_eq!(gesture, Gesture::generate(kind, kind.default_duration_ms()), "{}", kind.name());
            assert_eq!(GestureKind::from_name(kind.name()), Some(kind));
            let (span_ms, duration_ms) = (slot_ns(gesture.span_slots()) / 1_000_000, u64::from(kind.default_duration_ms()));
            assert!(span_ms <= duration_ms + 5 && span_ms * 4 >= duration_ms * 3, "{}: {span_ms} ms", kind.name());
            let mut end = 0;
            for stroke in &gesture.strokes {
                assert!(stroke.start_slot >= end, "{}: strokes overlap", kind.name());
                assert!(stroke.points.len() >= 2, "{}", kind.name());
                end = stroke.start_slot + stroke.samples() as u64;
                for point in &stroke.points {
                    assert!(point.at.iter().all(|c| (0.0..=1.0).contains(c)), "{}: {:?}", kind.name(), point.at);
                    assert!((0.0..=1.0).contains(&point.pressure));
                }
            }
        }
        assert_eq!(Gesture::generate(GestureKind::Flicks, 3000).strokes.len(), 7);
        assert_eq!(Gesture::tap([0.5, 0.5]).sample_count(), 2);
    }

    #[test]
    fn gestures_match_the_approved_sweep_shapes() {
        let ms = |slots: u64| slot_ns(slots) as f64 / 1e6;
        let contacts = |kind: GestureKind| {
            let gesture = Gesture::generate(kind, kind.default_duration_ms());
            let lifts = gesture.strokes.windows(2).map(|pair| ms(pair[1].start_slot - pair[0].start_slot - pair[0].points.len() as u64)).collect::<Vec<_>>();
            (gesture.strokes.iter().map(|stroke| ms(stroke.points.len() as u64)).collect::<Vec<_>>(), lifts, gesture)
        };
        let (hatches, lifts, _) = contacts(GestureKind::Hatching);
        assert_eq!((hatches.len(), lifts.len()), (10, 9));
        assert!(hatches.iter().all(|d| (300.0..=500.0).contains(d)) && lifts.iter().all(|d| (100.0..=150.0).contains(d)), "{hatches:?} {lifts:?}");
        assert!(hatches.iter().max_by(|a, b| a.total_cmp(b)).unwrap() - hatches.iter().min_by(|a, b| a.total_cmp(b)).unwrap() > 100.0);
        let (flicks, _, gesture) = contacts(GestureKind::Flicks);
        assert_eq!(flicks, [250.0; 6]);
        assert!(gesture.strokes.iter().all(|stroke| stroke.points[0].pressure > 0.8 && stroke.points.last().unwrap().pressure < 0.1));

        let rework = Gesture::generate(GestureKind::Rework, 4000);
        assert_eq!(rework.strokes.len(), 1);
        let points = &rework.strokes[0].points;
        let far = points.iter().position(|p| p.at == points[points.len() / 2].at).unwrap();
        assert_eq!(points.iter().filter(|p| p.at == points[far].at).count(), RATE_HZ as usize + 1);
        assert!((points.last().unwrap().at[0] - points[0].at[0]).abs() < 0.01, "the drag returns through the fresh paint");

        let block_in = Gesture::generate(GestureKind::BlockIn, 6000);
        assert_eq!((block_in.strokes.len(), ms(block_in.strokes[0].points.len() as u64)), (1, 6000.0));
        assert!(block_in.strokes[0].points.iter().all(|p| (0.4..=0.9).contains(&p.pressure) && p.altitude_deg == 55.0));

        let sweep = Gesture::generate(GestureKind::LongSweep, 8000);
        let path = &sweep.strokes[0].points;
        let speed = |i: usize| ((path[i + 1].at[0] - path[i].at[0]).powi(2) + (path[i + 1].at[1] - path[i].at[1]).powi(2)).sqrt();
        let n = path.len();
        assert_eq!(n, 8 * RATE_HZ as usize);
        assert!(speed(n / 2) > 4.0 * speed(1) && speed(n / 2) > 4.0 * speed(n - 2));
        assert!(path[0].pressure < path[n / 2].pressure && path[n - 1].pressure < path[n / 2].pressure);

        let side = Gesture::generate(GestureKind::SideShading, 6000);
        assert_eq!(side.strokes[0].points.len(), 6 * RATE_HZ as usize);
        assert!(side.strokes[0].points.iter().all(|p| p.altitude_deg == 30.0));
    }

    #[test]
    fn tilt_follows_altitude_from_the_surface_and_azimuth() {
        let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5;
        assert!(close(tilt_radians(90.0, 0.0), [0.0, 0.0]));
        assert!(close(tilt_radians(30.0, 0.0), [60f32.to_radians(), 0.0]));
        assert!(close(tilt_radians(30.0, 90.0), [0.0, 60f32.to_radians()]));
        assert!(close(tilt_radians(45.0, 180.0), [-45f32.to_radians(), 0.0]));
        let side = Gesture::generate(GestureKind::SideShading, 2000);
        assert!(side.strokes.iter().flat_map(|s| &s.points).all(|p| p.altitude_deg == 30.0));
    }

    #[test]
    fn paths_fit_inside_the_visible_document_and_work_area_inset_by_the_footprint() {
        let zoomed = view(0.5);
        assert_eq!(zoomed.visible(), Some([100.0, 50.0, 1500.0, 950.0]));
        for footprint in [10.0, 200.0, 800.0] {
            let placement = Placement::fit(&zoomed, footprint, 1.5).unwrap();
            let [x, y, w, h] = placement.path;
            assert!((w / h - 1.5).abs() < 1e-3);
            let reach = footprint * 0.5 * 0.5;
            assert!(!placement.clipped);
            assert!(x - reach >= 100.0 && y - reach >= 50.0 && x + w + reach <= 1600.0 && y + h + reach <= 1000.0, "{footprint}: {:?}", placement.path);
            for kind in GestureKind::ALL {
                for point in Gesture::generate(kind, 2000).strokes.iter().flat_map(|s| &s.points) {
                    let [sx, sy] = placement.map(point.at);
                    assert!(sx >= x && sx <= x + w && sy >= y && sy <= y + h);
                }
            }
            let [dx, dy] = zoomed.surface_to_document(placement.map([0.0, 0.0]));
            assert!(dx > 0.0 && dy > 0.0 && dx < 4000.0 && dy < 3000.0);
        }
        let huge = Placement::fit(&zoomed, 8192.0, 1.5).unwrap();
        assert!(huge.clipped && huge.path[2] > 0.0 && huge.path[3] > 0.0);
        let close = ViewFacts { document_to_surface: [2.0, 0.0, 0.0, 2.0, -3000.0, -2000.0], ..view(1.0) };
        assert_eq!(close.visible(), Some([0.0, 0.0, 1600.0, 1000.0]));
        let away = ViewFacts { document_to_surface: [1.0, 0.0, 0.0, 1.0, 5000.0, 0.0], ..view(1.0) };
        assert!(Placement::fit(&away, 10.0, 1.0).is_err());
    }

    #[test]
    fn a_fixed_fit_footprint_keeps_one_trajectory_across_ladder_sizes() {
        let facts = view(0.25);
        let gesture = Gesture::generate(GestureKind::LongSweep, 3000);
        let trajectory = |fit_size: f32| {
            let placement = Placement::fit(&facts, fit_size, gesture.aspect).unwrap();
            gesture.strokes.iter().flat_map(|s| &s.points).map(|p| placement.map(p.at)).collect::<Vec<_>>()
        };
        let ladder = trajectory(8192.0);
        assert_eq!(ladder, trajectory(8192.0));
        assert_ne!(trajectory(64.0), trajectory(1024.0));
    }
}
