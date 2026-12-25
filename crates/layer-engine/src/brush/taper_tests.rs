use super::*;
use layer_core::{BrushTaper, DefaultBrushPreset, TaperMode};

#[test]
fn mapped_fixed_zones_and_bounded_preview_chain() {
    let mut b = pen(taper(TaperMode::Fixed, [2., 3.]));
    let ink = draw(&b, line(400., |_| 1.));
    b.taper.mode = TaperMode::Off;
    let plain = draw(&b, line(400., |_| 1.));
    assert!(ink.first().unwrap().radii[0] < plain.first().unwrap().radii[0]);
    assert!(ink.last().unwrap().radii[0] < plain.last().unwrap().radii[0]);
    assert!(ink.iter().filter(|x| (48. ..330.).contains(&x.center.x)).all(full));
    let poses: Vec<_> = (0..=256).map(|i| Dab {
        center: Point { x: i as f32, y: if i < 128 { 0. } else { (i-128) as f32 } },
        radii: [9.;2], rotation: [1.,0.], ..plain[0]
    }).collect();
    let kept = super::taper::selection(&poses, 1., |_| 0.04);
    assert_eq!((kept[0], *kept.last().unwrap()), (0,256));
    assert!(kept.contains(&128));
    assert!(kept.len() < 32 && kept.windows(2).all(|ij| ij[1] - ij[0] <= 32));
}

const STAMPS: [DefaultBrushPreset; 24] = [
    DefaultBrushPreset::Sumi,
    DefaultBrushPreset::FlicksFlecks,
    DefaultBrushPreset::SoftEraser,
    DefaultBrushPreset::Paintbrush,
    DefaultBrushPreset::Airbrush,
    DefaultBrushPreset::Marker,
    DefaultBrushPreset::Spray,
    DefaultBrushPreset::DualTexture,
    DefaultBrushPreset::Sketcher,
    DefaultBrushPreset::PaintMarker,
    DefaultBrushPreset::Smoky,
    DefaultBrushPreset::PowderPastel,
    DefaultBrushPreset::Scumble,
    DefaultBrushPreset::Spatter,
    DefaultBrushPreset::ScatteredGouache,
    DefaultBrushPreset::AcrylicFan,
    DefaultBrushPreset::HeavySplash,
    DefaultBrushPreset::SeaSponge,
    DefaultBrushPreset::ToothbrushSpray,
    DefaultBrushPreset::MistyGrain,
    DefaultBrushPreset::PaintMarkerChisel,
    DefaultBrushPreset::CharcoalDust,
    DefaultBrushPreset::PastelStipple,
    DefaultBrushPreset::Scrape,
];

const MATERIALS: [DefaultBrushPreset; 3] = [
    DefaultBrushPreset::TexturedFlat,
    DefaultBrushPreset::DryScumble,
    DefaultBrushPreset::TransparentGlaze,
];

const DRY: [DefaultBrushPreset; 16] = [
    DefaultBrushPreset::Pencil,
    DefaultBrushPreset::GrainPencil,
    DefaultBrushPreset::Woodless,
    DefaultBrushPreset::Mechanical,
    DefaultBrushPreset::Drafting4H,
    DefaultBrushPreset::ColorLead,
    DefaultBrushPreset::PointyPencil,
    DefaultBrushPreset::ShadingPencil,
    DefaultBrushPreset::Charcoal,
    DefaultBrushPreset::DeepCharcoal,
    DefaultBrushPreset::LightCharcoal,
    DefaultBrushPreset::Crayon,
    DefaultBrushPreset::Chalk,
    DefaultBrushPreset::PastelBlock,
    DefaultBrushPreset::CharcoalPencil,
    DefaultBrushPreset::PastelPencil,
];

const INK: [DefaultBrushPreset; 17] = [
    DefaultBrushPreset::Eraser,
    DefaultBrushPreset::DryChiselMarker,
    DefaultBrushPreset::FineDaggerAirbrush,
    DefaultBrushPreset::GPen,
    DefaultBrushPreset::MaruPen,
    DefaultBrushPreset::KaburaPen,
    DefaultBrushPreset::Monoline,
    DefaultBrushPreset::FountainPen,
    DefaultBrushPreset::RoughGPen,
    DefaultBrushPreset::CalligraphyPen,
    DefaultBrushPreset::AntiquePen,
    DefaultBrushPreset::RealisticPen,
    DefaultBrushPreset::Fude,
    DefaultBrushPreset::FlyingWhite,
    DefaultBrushPreset::WetInk,
    DefaultBrushPreset::BlottyInk,
    DefaultBrushPreset::BrushedInk,
];

fn taper(mode: TaperMode, lengths: [f32; 2]) -> BrushTaper {
    let mut taper = BrushTaper { mode, ..BrushTaper::default() };
    if mode == TaperMode::Proportional { taper.proportional_shares = lengths } else { taper.fixed_widths = lengths }
    taper
}

fn pen(taper: BrushTaper) -> BrushSnapshot {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::GPen);
    brush.stabilization.strength = 0.;
    brush.taper = taper;
    brush
}

fn line(length: f32, pressure: impl Fn(f32) -> f32) -> Vec<StrokePoint> {
    let steps = (length / 2.).ceil().max(1.) as u32;
    (0..=steps)
        .map(|i| {
            let x = length * i as f32 / steps as f32;
            crate::test_support::point(x, 0., pressure(x / length.max(1.)), i * 4_000)
        })
        .collect()
}

fn draw(brush: &BrushSnapshot, points: Vec<StrokePoint>) -> Vec<Dab> {
    let stroke = Stroke::new(
        StrokeId(31),
        layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
        layer_core::StrokeTool::Brush,
        brush.clone(),
        points,
    )
    .unwrap();
    let mut dabs = Vec::new();
    DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    dabs
}

fn width(dab: &Dab) -> f32 {
    dab.radii[0] * 2.
}

fn full(dab: &Dab) -> bool {
    (width(dab) - 18.).abs() < 1e-3
}

#[test]
fn only_uniform_contact_and_dry_flow_brushes_taper() {
    for preset in layer_core::DefaultBrushPreset::ALL {
        let mut brush = layer_core::default_brush(preset);
        brush.taper = taper(TaperMode::Fixed, [2., 2.]);
        let fixed = tapers(&brush);
        brush.taper.mode = TaperMode::Off;
        let pooled = tapers(&brush);
        assert_eq!(
            fixed,
            INK.contains(&preset) || MATERIALS.contains(&preset) || DRY.contains(&preset) || STAMPS.contains(&preset) || pooled,
            "{preset:?}"
        );
        assert_eq!(pooled, fixed && brush.contact_pooling_active(), "{preset:?}");
    }
    let mut uniform_dry = layer_core::default_brush(DefaultBrushPreset::Pencil);
    uniform_dry.rendering.accumulation = layer_core::BrushAccumulation::Uniform;
    uniform_dry.taper = taper(TaperMode::Fixed, [2., 2.]);
    assert!(!tapers(&uniform_dry), "Uniform dry brushes stay excluded");
    for preset in [
        DefaultBrushPreset::OpaqueGouache,
        DefaultBrushPreset::HogFlat,
        DefaultBrushPreset::PaintingKnife,
    ] {
        let mut wet = layer_core::default_brush(preset);
        wet.taper = taper(TaperMode::Fixed, [5., 5.]);
        assert!(wet.mixes_stamp_paint() && !can_taper(&wet) && !tapers(&wet), "{preset:?}");
    }
    let mut brush = pen(taper(TaperMode::Proportional, [0., 0.]));
    assert!(!tapers(&brush), "zero lengths are Off");
    brush.taper.proportional_shares = [0., 0.2];
    assert!(tapers(&brush));
    let mut mappings = brush.mappings.to_vec();
    (mappings[0].input_min, mappings[0].input_max) = (1., 0.);
    brush.mappings = mappings.into();
    assert!(!tapers(&brush), "a reversed pressure range is rejected");
}

#[test]
fn an_overflowing_mapping_bounds_widths_by_the_largest_size() {
    let mut brush = pen(taper(TaperMode::Fixed, [1., 1.]));
    let mut mappings = brush.mappings.to_vec();
    mappings[0].output_scale = 1e38;
    mappings[0].output_bias = 0.;
    brush.mappings = mappings.into();
    assert_eq!(TaperPlan::new(&brush, 1.).unwrap().full_width, tip_diameter(&brush, brush.resolved_size_bounds().1));
}

#[test]
fn taper_leaves_placement_and_middle_contacts_untouched() {
    for preset in INK {
        let mut off = layer_core::default_brush(preset);
        off.stabilization.strength = 0.;
        off.taper.mode = TaperMode::Off;
        let mut on = off.clone();
        on.taper = taper(TaperMode::Fixed, [2., 2.]);
        let points = line(600., |t| 0.6 + 0.3 * (t * 9.).sin());
        let (plain, shaped) = (draw(&off, points.clone()), draw(&on, points));
        assert!(shaped.len() > plain.len(), "{preset:?}: the zones are subdivided");
        let zone = 2. * off.diameter * 1.2;
        let mut originals = shaped.iter();
        for (index, a) in plain.iter().enumerate() {
            let b = originals.find(|b| b.center == a.center).unwrap_or_else(|| panic!("{preset:?} {index}: a contact moved"));
            let middle = |dab: &Dab| dab.center.x > zone && dab.center.x < 600. - zone;
            if index > 0 && middle(&plain[index - 1]) && middle(a) {
                assert_eq!(a, b, "{preset:?} {index}");
            }
        }
        assert_ne!(plain.first(), shaped.first(), "{preset:?}");
        assert_ne!(plain.last(), shaped.last(), "{preset:?}");
    }
}

#[test]
fn fixed_ends_come_to_points_over_their_widths() {
    let brush = pen(taper(TaperMode::Fixed, [2., 3.]));
    let dabs = draw(&brush, line(400., |_| 1.));
    assert!(width(&dabs[0]) <= 0.15 * 18. && width(dabs.last().unwrap()) <= 0.15 * 18.);
    let start: Vec<_> = dabs.iter().filter(|dab| dab.center.x <= 36.).map(width).collect();
    let end: Vec<_> = dabs.iter().filter(|dab| dab.center.x >= 400. - 54.).map(width).collect();
    assert!(start.windows(2).all(|pair| pair[1] >= pair[0]), "{start:?}");
    assert!(end.windows(2).all(|pair| pair[1] <= pair[0]), "{end:?}");
    for dab in &dabs {
        let x = dab.center.x;
        assert_eq!(full(dab), (36.0..=346.0).contains(&x), "{x}");
    }
}

#[test]
fn proportional_zones_follow_the_stroke() {
    for (mode, lengths, stroke, zones) in [
        (TaperMode::Proportional, [0.3, 0.3], 300., [90., 90.]),
        (TaperMode::Proportional, [0.2, 0.4], 600., [120., 240.]),
        (TaperMode::Proportional, [0.5, 0.5], 4000., [900., 900.]),
        (TaperMode::Fixed, [2., 3.], 300., [36., 54.]),
    ] {
        let measured = taper_lengths(&pen(taper(mode, lengths)), line(stroke, |_| 1.), stroke);
        for (measured, zone) in measured.into_iter().zip(zones) {
            assert!((zone - 10.0..zone).contains(&measured), "{mode:?} {lengths:?}: {measured} for {zone}");
        }
    }
}

#[test]
fn ends_longer_than_the_line_meet_at_full_width_in_the_middle() {
    let dabs = draw(&pen(taper(TaperMode::Fixed, [10., 10.])), line(120., |_| 1.));
    let widest = dabs.iter().max_by(|a, b| width(a).total_cmp(&width(b))).unwrap();
    assert!((widest.center.x - 60.).abs() <= 2. && width(widest) > 0.99 * 18., "{} at {}", width(widest), widest.center.x);
    let rising: Vec<_> = dabs.iter().filter(|dab| dab.center.x <= 60.).map(width).collect();
    assert!(rising.windows(2).all(|pair| pair[1] >= pair[0]), "{rising:?}");
}

#[test]
fn a_short_fixed_line_tapers_over_its_whole_length() {
    for diameter in [18., 60.] {
        let mut brush = pen(taper(TaperMode::Fixed, [50., 50.]));
        brush.diameter = diameter;
        for widths in [5., 10., 25.] {
            let length = widths * diameter;
            let dabs = draw(&brush, line(length, |_| 1.));
            let tips = [width(&dabs[0]), width(dabs.last().unwrap())];
            assert!(tips.iter().all(|tip| *tip <= 0.15 * diameter), "{diameter} px, {widths} widths: tips {tips:?}");
            let widest = dabs.iter().max_by(|a, b| width(a).total_cmp(&width(b))).unwrap();
            assert!((widest.center.x - 0.5 * length).abs() <= 0.1 * length, "{diameter} px, {widths} widths: widest at {}", widest.center.x);
        }
    }
}

#[test]
fn a_tap_stays_a_full_dot() {
    let points = vec![
        crate::test_support::point(50., 50., 0.7, 0),
        crate::test_support::point(50., 50., 0.9, 4_000),
        crate::test_support::point(50., 50., 0.8, 8_000),
    ];
    let off = draw(&pen(BrushTaper::default()), points.clone());
    for lengths in [[2., 2.], [2., 0.], [0., 2.], [50., 50.]] {
        assert_eq!(draw(&pen(taper(TaperMode::Fixed, lengths)), points.clone()), off, "{lengths:?}");
    }
    let brush = pen(taper(TaperMode::Fixed, [50., 50.]));
    for length in [0.5, 2., 18.] {
        let widest = draw(&brush, line(length, |_| 1.)).iter().map(width).fold(0., f32::max);
        assert!(widest >= 0.9 * 18., "a {length} px line keeps {widest}");
    }
}

#[test]
fn the_start_follows_its_prefix_peak_and_the_end_its_running_peak() {
    let brush = pen(taper(TaperMode::Proportional, [0.3, 0.3]));
    let plan = TaperPlan::new(&brush, 1.).unwrap();
    let pose = |d: f32, pressure: f32| DynamicPoint {
        point: crate::test_support::point(d, 0., pressure, d as u32),
        response_lanes: [pressure; 5],
        speed: 0.,
        pool_dwell: 0.,
        speed_known: false,
        direction_turns: 0.,
        direction_unwrapped: 0.,
        stroke_distance: d,
    };
    let records: Vec<_> = [(0., 0.2, 0.2), (1., 0.3, 0.9), (2., 0.5, 0.5), (8., 0.6, 0.6), (9., 0.4, 0.7), (10., 0.1, 0.4)]
        .into_iter()
        .scan(0f32, |peak, (d, pressure, interval)| {
            *peak = peak.max(interval);
            Some(ContactRecord { pose: pose(d, pressure), variant: 0, index: 0, copy_seed: 0, copies: 1, interval, peak: *peak, reach: 0. })
        })
        .collect();
    let (profile, records) = HeldStroke::holding(&plan, records, &[]).profiled(&plan, 10., 0.);
    let pressures: Vec<_> = records
        .iter()
        .map(|record| profile.transfer(record.pose.stroke_distance, record.peak, record.reach).map(|transfer| transfer.pressure))
        .collect();
    assert_eq!(pressures, [Some(0.2), Some(0.9), Some(0.9), Some(0.6), Some(0.7), Some(0.7)]);
}

#[test]
fn an_end_press_raises_only_the_contacts_from_the_press_to_the_tip() {
    let brush = pen(taper(TaperMode::Fixed, [10., 10.]));
    let press = |after: fn(f32) -> f32| line(400., move |t| match 400. * t {
        x if x < 380. => 0.3,
        x if x <= 384. => 1.,
        x => after(x),
    });
    let along = |dabs: &[Dab]| -> Vec<(f32, f32)> { dabs.iter().map(|dab| (dab.contact[2] * 18., width(dab))).collect() };
    let light = draw(&brush, line(400., |_| 0.3));
    let pressed = along(&draw(&brush, press(|_| 1.)));
    let at = |distance: f32| {
        let index = pressed.partition_point(|(d, _)| *d < distance).clamp(1, pressed.len() - 1);
        let ((d0, w0), (d1, w1)) = (pressed[index - 1], pressed[index]);
        w0 + (w1 - w0) * ((distance - d0) / (d1 - d0).max(f32::EPSILON)).clamp(0., 1.)
    };
    let before = |dabs: &[Dab]| dabs.iter().filter(|dab| dab.center.x < 360.).copied().collect::<Vec<_>>();
    for (label, after) in [("a light end", (|_| 0.3) as fn(f32) -> f32), ("a fade", |x| 1. - 0.95 * (x - 384.) / 16.)] {
        let dabs = draw(&brush, press(after));
        assert_eq!(before(&dabs), before(&light), "{label}: contacts before the press keep their own width");
        for (distance, width) in along(&dabs).into_iter().filter(|(distance, _)| *distance >= 384.) {
            let expected = at(distance);
            assert!((width - expected).abs() <= 0.04 * expected + 0.1, "{label} at {distance}: {width} against the press height {expected}");
        }
    }
}

#[test]
fn the_preview_chain_drops_straight_runs_and_keeps_bends() {
    let template = draw(&pen(BrushTaper::default()), line(10., |_| 1.))[0];
    let dab = |x: f32, y: f32| Dab { center: Point { x, y }, radii: [9.; 2], rotation: [1., 0.], ..template };
    let straight: Vec<_> = (0..200).map(|i| dab(i as f32 * 2., 0.)).collect();
    let kept = super::taper::selection(&straight, 1., |_| 0.04);
    assert!(kept.len() <= 200 / 32 + 2, "{}", kept.len());
    assert_eq!((kept.first(), kept.last()), (Some(&0), Some(&199)));
    let bent: Vec<_> = (0..200).map(|i| if i < 100 { dab(i as f32 * 2., 0.) } else { dab(198., (i - 99) as f32 * 2.) }).collect();
    assert!(super::taper::selection(&bent, 1., |_| 0.04).contains(&99), "the corner stays");
}

#[test]
fn the_preview_chain_keeps_its_points_when_the_held_start_moves() {
    let template = draw(&pen(BrushTaper::default()), line(10., |_| 1.))[0];
    let dab = |i: usize| {
        let x = i as f32 * 0.5;
        Dab { center: Point { x, y: 0. }, radii: [9.; 2], rotation: [1., 0.], contact: [1., 0., x / 18., 0.], ..template }
    };
    let chain: Vec<_> = (0..400).map(dab).collect();
    let centers = |start: usize| -> Vec<_> {
        super::taper::selection(&chain[start..], 1., |_| 0.02).into_iter().map(|index| chain[start + index].center.x).filter(|x| *x >= 36.).collect()
    };
    let whole = centers(0);
    for start in [1, 7, 30, 71] {
        assert_eq!(centers(start), whole, "held from {start}");
    }
}

fn ramped(length: f32, fade: f32) -> Vec<StrokePoint> {
    line(length, |t| (0.1 + 0.9 * (t * length / fade).min((1. - t) * length / fade)).min(1.))
}

fn taper_lengths(brush: &BrushSnapshot, points: Vec<StrokePoint>, length: f32) -> [f32; 2] {
    let mut off = brush.clone();
    off.taper = BrushTaper::default();
    let (plain, shaped) = (draw(&off, points.clone()), draw(brush, points));
    let changed: Vec<_> = plain
        .iter()
        .filter(|a| shaped.iter().find(|b| b.center == a.center).is_some_and(|b| b.radii != a.radii))
        .map(|a| a.center.x)
        .collect();
    let start = changed.iter().copied().filter(|x| *x < length / 2.).fold(0f32, f32::max);
    let end = changed.iter().copied().filter(|x| *x >= length / 2.).fold(length, f32::min);
    [start, length - end]
}

#[test]
fn a_light_touch_down_and_a_slow_lift_keep_full_length_tapers() {
    let brush = pen(taper(TaperMode::Fixed, [3., 3.]));
    for fade in [20., 80., 200.] {
        let lengths = taper_lengths(&brush, ramped(1200., fade), 1200.);
        assert!(lengths.iter().all(|length| *length >= 3. * 18. - 10.), "fade {fade}: {lengths:?}");
    }
}

fn end_profile(brush: &BrushSnapshot) -> f32 {
    let dabs = draw(brush, line(400., |_| 1.));
    let exponent = super::taper::exponent(brush.taper.pointiness);
    let zone = brush.taper.fixed_widths[1] * 18.;
    let expected = |x: f32| 18. * (0.99 * super::taper::shaped(1., 1., 1., x / zone, exponent) + 0.01);
    let drawn = |x: f32| {
        let d = 400. - x;
        let pair = dabs.windows(2).find(|pair| pair[0].center.x <= d && d <= pair[1].center.x).unwrap();
        let t = (d - pair[0].center.x) / (pair[1].center.x - pair[0].center.x).max(f32::EPSILON);
        width(&pair[0]) + (width(&pair[1]) - width(&pair[0])) * t
    };
    (1..=72).map(|step| step as f32 * 0.25).map(|x| (drawn(x) - expected(x)).abs() / expected(x)).fold(0., f32::max)
}

#[test]
fn round_and_blunt_ends_follow_their_profiles_over_the_last_width() {
    for pointiness in [0.5, 0.25, 0.] {
        let mut brush = pen(taper(TaperMode::Fixed, [3., 3.]));
        brush.taper.pointiness = pointiness;
        let error = end_profile(&brush);
        assert!(error <= 0.1, "{pointiness}: {error}");
    }
}

#[test]
fn stamp_brushes_with_wet_or_burnt_edges_still_taper() {
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
    brush.rendering.wet_edge = 0.4;
    brush.rendering.burnt_edge = 0.25;
    brush.taper = taper(TaperMode::Proportional, [0.25, 0.25]);
    assert!(super::can_taper(&brush));
    assert!(!super::can_taper(&layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash)));
}

#[test]
fn pointiness_keeps_todays_range_above_half_and_blunts_the_end_below() {
    let exponent = super::taper::exponent;
    assert_eq!([0.5, 0.75, 1.].map(exponent), [0.5, 0.75, 1.]);
    assert!((exponent(0.25) - 0.31).abs() < 1e-6, "{}", exponent(0.25));
    assert!((exponent(0.) - 0.12).abs() < 1e-6, "{}", exponent(0.));
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pressure {
    Constant(f32),
    RampIn,
    LiftFade(f32),
    Noisy,
}

#[derive(Clone, Copy, Debug)]
struct Situation {
    preset: DefaultBrushPreset,
    diameter: f32,
    widths: f32,
    pointiness: f32,
    pressure: Pressure,
    curved: bool,
}

struct Shape {
    shaped: Vec<(f32, f32)>,
    samples: Vec<(f32, f32)>,
    brush: BrushSnapshot,
    length: f32,
    zone: f32,
    raw: bool,
}

impl Situation {
    fn points(&self, length: f32) -> Vec<StrokePoint> {
        let step = (self.diameter / 9.).clamp(1., 8.);
        let count = (length / step).ceil() as u32;
        let radius = length / std::f32::consts::PI;
        (0..=count)
            .map(|i| {
                let d = (i as f32 * step).min(length);
                let pressure = match self.pressure {
                    Pressure::Constant(pressure) => pressure,
                    Pressure::RampIn => (0.1 + 0.9 * d / 20.).min(1.),
                    Pressure::LiftFade(fade) => if fade > 0. { (0.1 + 0.9 * (length - d) / fade).min(1.) } else { 1. },
                    Pressure::Noisy => 0.7 + 0.2 * signed_unit(hash32(i)),
                };
                let (x, y) = if self.curved { (radius * (d / radius).sin(), radius * (1. - (d / radius).cos())) } else { (d, 0.) };
                crate::test_support::point(x + 50., y + 50., pressure, i * 4_000)
            })
            .collect()
    }

    fn brush(&self, taper: BrushTaper) -> BrushSnapshot {
        let mut brush = layer_core::default_brush(self.preset);
        brush.stabilization.strength = 0.;
        brush.diameter = self.diameter;
        brush.taper = taper;
        brush
    }

    fn shape(&self, length: f32) -> Shape {
        let points = self.points(length);
        let mut on = taper(TaperMode::Fixed, [self.widths; 2]);
        on.pointiness = self.pointiness;
        let chain = |brush: BrushSnapshot| -> Vec<(f32, f32)> {
            draw(&brush, points.clone()).iter().map(|dab| (dab.contact[2] * self.diameter, width(dab))).collect()
        };
        let shaped = chain(self.brush(on));
        let mut travelled = 0.;
        let samples = points
            .iter()
            .enumerate()
            .map(|(index, point)| {
                if index > 0 {
                    let before = points[index - 1].position;
                    travelled += (point.position.x - before.x).hypot(point.position.y - before.y);
                }
                (travelled, point.pressure)
            })
            .collect();
        Shape { shaped, samples, brush: self.brush(BrushTaper::default()), length: travelled, zone: self.widths * self.diameter, raw: false }
    }
}

impl Shape {
    fn width_at(&self, distance: f32) -> f32 {
        let index = self.shaped.partition_point(|(d, _)| *d < distance).clamp(1, self.shaped.len() - 1);
        let ((d0, w0), (d1, w1)) = (self.shaped[index - 1], self.shaped[index]);
        w0 + (w1 - w0) * ((distance - d0) / (d1 - d0).max(f32::EPSILON)).clamp(0., 1.)
    }

    fn natural(&self, output: f32) -> f32 {
        let mapping = &self.brush.mappings[0];
        tip_diameter(&self.brush, super::taper::combine(self.brush.diameter, output.mul_add(mapping.output_scale, mapping.output_bias), mapping.combine))
    }

    fn span(&self, peak: f32) -> [f32; 2] {
        let mapping = &self.brush.mappings[0];
        let reference = self.natural(super::taper::mapping_output(&self.brush, mapping, peak, None).mul_add(1. / mapping.output_scale, -mapping.output_bias / mapping.output_scale));
        let floor = if self.raw { 0. } else { self.natural(0.) };
        [floor, reference - floor]
    }

    fn normalized(&self, distance: f32, peak: f32) -> f32 {
        let [floor, span] = self.span(peak);
        (self.width_at(distance) - floor) / span
    }

    fn slack(&self, peak: f32) -> f32 {
        let [_, span] = self.span(peak);
        (0.02 * span).max(MIN_RESOLVED_WIDTH) / span
    }

    fn dip(&self, from: f32, toward: f32) -> f32 {
        let widths: Vec<_> = (0..=1000).map(|i| self.width_at(from + (toward - from) * i as f32 / 1000.)).collect();
        let fall = widths.windows(2).map(|pair| pair[0] - pair[1]).fold(0., f32::max);
        let step = (self.width_at(toward + (toward - from) * 0.01) - self.width_at(toward - (toward - from) * 0.01)).abs();
        fall.max(step - 0.02 * widths[1000])
    }

    fn settles(&self) -> [bool; 2] {
        let inside = |from: f32, to: f32| self.samples.iter().filter(move |(d, _)| (from..=to).contains(d)).map(|(_, p)| *p);
        let start: Vec<_> = inside(0., self.zone).collect();
        let end: Vec<_> = inside(self.length - self.zone, self.length).collect();
        [start.windows(2).all(|pair| pair[1] >= pair[0]), end.windows(2).all(|pair| pair[1] <= pair[0])]
    }

    fn pressure_at(&self, distance: f32) -> f32 {
        let index = self.samples.partition_point(|(d, _)| *d < distance).clamp(1, self.samples.len() - 1);
        let ((d0, p0), (d1, p1)) = (self.samples[index - 1], self.samples[index]);
        p0 + (p1 - p0) * ((distance - d0) / (d1 - d0).max(f32::EPSILON)).clamp(0., 1.)
    }

    fn end_peak(&self) -> f32 {
        let edge = self.length - self.zone;
        self.samples.iter().filter(|(d, _)| *d >= edge).map(|(_, p)| *p).fold(self.pressure_at(edge), f32::max)
    }

    fn start_peak(&self, u: f32) -> f32 {
        let distance = u * self.zone;
        self.samples.iter().filter(|(d, _)| *d <= distance).map(|(_, p)| *p).fold(self.pressure_at(distance), f32::max)
    }

    fn end(&self, u: f32) -> f32 {
        self.normalized(self.length - u * self.zone, self.end_peak())
    }

    fn start(&self, u: f32) -> f32 {
        self.normalized(u * self.zone, self.start_peak(u))
    }
}

const MIN_RESOLVED_WIDTH: f32 = 0.05;

fn ellipse(u: f32) -> f32 {
    (1. - (1. - u) * (1. - u)).sqrt()
}

fn failures(situation: Situation, raw: bool) -> Vec<&'static str> {
    let length = 2. * situation.widths * situation.diameter + 6. * situation.diameter;
    let shape = Shape { raw, ..situation.shape(length) };
    let mut failed = Vec::new();
    let steady = matches!(situation.pressure, Pressure::Constant(_));
    let ends: Vec<Box<dyn Fn(f32) -> f32>> = match situation.pressure {
        Pressure::RampIn => vec![Box::new(|u| shape.start(u))],
        Pressure::LiftFade(_) => vec![Box::new(|u| shape.end(u))],
        _ => vec![Box::new(|u| shape.start(u)), Box::new(|u| shape.end(u))],
    };
    for profile in &ends {
        let reach = if steady { 1. } else { 0.5 };
        let grid = |to: f32| (1..=(to * 500.) as u32).map(|i| i as f32 / 500.);
        match situation.pointiness {
            0.5 => {
                if grid(reach).filter(|u| *u >= 0.02).any(|u| (profile(u) - ellipse(u)).abs() > 0.1 * ellipse(u)) { failed.push("a ellipse"); }
                if profile(0.25) < 0.6 { failed.push("a W(0.25)"); }
            }
            0.75 => {
                if !(0.08..=0.2).contains(&profile(0.02)) { failed.push("b W(0.02)"); }
                if profile(0.25) > 0.65 { failed.push("b W(0.25)"); }
            }
            _ => {
                if profile(0.02) > 0.06 { failed.push("c W(0.02)"); }
                if grid(1.).filter(|u| profile(*u) < 0.15).count() as f32 / 500. > 0.12 { failed.push("c thin share"); }
                if profile(0.25) < 0.4 { failed.push("c W(0.25)"); }
            }
        }
        if steady {
            let inside = (profile(1.) - profile(0.95)) / 0.05;
            let outside = (profile(1.05) - profile(1.)) / 0.05;
            if (inside - outside).abs() > 0.1 { failed.push("d entry"); }
            let samples: Vec<_> = (0..=500).map(|i| profile(i as f32 / 500.)).collect();
            if samples.windows(2).any(|pair| pair[1] < pair[0] - 1e-3) { failed.push("e monotone"); }
        }
    }
    if let Pressure::LiftFade(_) = situation.pressure {
        let reference = Shape { raw, ..Situation { pressure: Pressure::LiftFade(0.), ..situation }.shape(length) };
        if [0.1, 0.25, 0.5].iter().any(|u| (shape.end(*u) - reference.end(*u)).abs() > 0.08) { failed.push("f lift"); }
    }
    let outline = |u: f32| super::taper::outline(u, super::taper::exponent(situation.pointiness));
    let grid = (0..=500).map(|i| i as f32 / 500.);
    let [start, end] = shape.settles();
    let dip = 2e-3 * situation.diameter;
    if start
        && (shape.dip(0., shape.zone) > dip
            || grid.clone().any(|u| shape.start(u) < outline(u) - shape.slack(shape.start_peak(u))))
    {
        failed.push("g start");
    }
    if end
        && (shape.dip(shape.length, shape.length - shape.zone) > dip
            || grid.clone().any(|u| shape.end(u) < outline(u) - shape.slack(shape.end_peak())))
    {
        failed.push("g end");
    }
    failed
}

fn situations() -> Vec<Situation> {
    let mut all = Vec::new();
    for preset in [DefaultBrushPreset::GPen, DefaultBrushPreset::Monoline] {
        for diameter in [6., 18., 100.] {
            for widths in [1., 3., 10., 50.] {
                for pointiness in [0.5, 0.75, 1.] {
                    for pressure in [
                        Pressure::Constant(1.),
                        Pressure::Constant(0.5),
                        Pressure::RampIn,
                        Pressure::LiftFade(20.),
                        Pressure::LiftFade(60.),
                        Pressure::LiftFade(200.),
                        Pressure::Noisy,
                    ] {
                        for curved in [false, true] {
                            all.push(Situation { preset, diameter, widths, pointiness, pressure, curved });
                        }
                    }
                }
            }
        }
    }
    all
}

#[test]
fn taper_shapes_hold_across_pens_sizes_lengths_and_pressures() {
    let failed: Vec<_> = situations()
        .into_iter()
        .filter_map(|situation| {
            let failed = failures(situation, false);
            (!failed.is_empty()).then(|| format!("{situation:?}: {failed:?}"))
        })
        .collect();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

fn fixed_pen(diameter: f32, pointiness: f32) -> BrushSnapshot {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::GPen);
    brush.stabilization.strength = 0.;
    brush.diameter = diameter;
    brush.taper = BrushTaper { mode: TaperMode::Fixed, fixed_widths: [10., 10.], pointiness, ..BrushTaper::default() };
    brush
}

fn held_preview(brush: &BrushSnapshot, period: f32, elapsed: impl Fn(u32) -> u32) -> (DabGenerator, HeldStroke, u32) {
    let diameter = brush.diameter;
    let mut generator = DabGenerator::new(RgbSpace::Srgb);
    generator.reset_for_stroke(StrokeId(7), brush);
    generator.begin_taper(brush);
    let length = 25. * diameter;
    let radius = length / std::f32::consts::PI;
    let count = (length / 2.) as u32;
    let mut held = HeldStroke::default();
    let mut dabs = Vec::new();
    for index in 0..=count {
        let d = 2. * index as f32;
        let pressure = 0.7 + 0.3 * (d / period * std::f32::consts::TAU).sin();
        let point = crate::test_support::point(50. + radius * (d / radius).sin(), 50. + radius * (1. - (d / radius).cos()), pressure, elapsed(index));
        generator.append(point, brush, &mut dabs);
        held.stage(&mut generator, dabs.drain(..), index + 1);
        if index % 4 == 3 {
            held.seal();
            held.release(&generator, brush, Release::Settled, |_| {});
        }
    }
    held.seal();
    (generator, held, count)
}

fn preview_against_release(brush: &BrushSnapshot) -> (f32, usize, usize) {
    let (generator, held, count) = held_preview(brush, 250., |index| index * 4_000);
    let diameter = brush.diameter;
    let mut tip = generator.preview();
    let mut output = Vec::new();
    tip.flush_contact(brush, &mut output);
    let (mut last, mut release, mut released) = (tip.clone(), held.clone(), Vec::new());
    release.stage(&mut last, output.iter().copied(), count + 2);
    release.seal();
    release.release(&last, brush, Release::All, |slice| released.extend_from_slice(slice));
    held.present(&mut tip, brush, 1., None, 0, &mut output);
    let along = |dabs: &[Dab]| -> Vec<(f32, f32)> { dabs.iter().map(|dab| (dab.contact[2] * diameter, width(dab))).collect() };
    let (preview, release) = (along(&output), along(&released));
    let swept = |pair: &[(f32, f32)], distance: f32| {
        let ((d0, w0), (d1, w1)) = (pair[0], pair[1]);
        let (r0, grow, step, offset) = (0.5 * w0, 0.5 * (w1 - w0), d1 - d0, distance - d0);
        let covered = |t: f32| (r0 + grow * t).powi(2) - (offset - step * t).powi(2);
        let widest = (step * step > grow * grow).then(|| covered(((grow * r0 + step * offset) / (step * step - grow * grow)).clamp(0., 1.)));
        covered(0.).max(covered(1.)).max(widest.unwrap_or(0.))
    };
    let at = |chain: &[(f32, f32)], distance: f32| {
        if brush.shape.size_jitter > 0. {
            return 2. * chain.windows(2).map(|pair| swept(pair, distance)).fold(0., f32::max).sqrt();
        }
        let index = chain.partition_point(|(d, _)| *d < distance).clamp(1, chain.len() - 1);
        let ((d0, w0), (d1, w1)) = (chain[index - 1], chain[index]);
        w0 + (w1 - w0) * ((distance - d0) / (d1 - d0).max(f32::EPSILON)).clamp(0., 1.)
    };
    let (first, end) = (preview[0].0, preview.last().unwrap().0);
    let worst = (0..=((end - first) / 0.25) as usize)
        .map(|step| first + step as f32 * 0.25)
        .map(|distance| 0.5 * (at(&preview, distance) - at(&release, distance)).abs() / (0.04 * at(&release, distance)).max(0.5))
        .fold(0., f32::max);
    let zone = 10. * diameter;
    let simplified = super::taper::selection(&released, 1., |dab| if dab.contact[2] * diameter >= release.last().unwrap().0 - zone { 0.04 } else { 0.08 }).len();
    (worst, output.len(), simplified)
}

#[test]
fn the_preview_outline_follows_the_saved_shape_without_evaluating_dropped_contacts() {
    let mut jittered = fixed_pen(18., 0.5);
    jittered.shape.size_jitter = 0.1;
    let mut copies = fixed_pen(18., 0.5);
    (copies.shape.count, copies.path.jitter_across) = (2, 0.2);
    let pens = [18., 100.].into_iter().flat_map(|diameter| [0., 0.5, 0.75, 1.].map(|pointiness| fixed_pen(diameter, pointiness)));
    for brush in pens.chain([jittered, copies]) {
        let (worst, drawn, simplified) = preview_against_release(&brush);
        let label = format!("{} px at {} with jitter {} and {} copies", brush.diameter, brush.taper.pointiness, brush.shape.size_jitter, brush.shape.count);
        assert!(worst <= 1., "{label}: outline off by {worst} of its tolerance");
        assert!(drawn <= 2 * simplified, "{label}: {drawn} preview dabs for {simplified} kept");
    }
}

#[test]
fn the_proportional_preview_outline_follows_the_saved_shape() {
    for diameter in [18., 60.] {
        for pointiness in [0., 0.5, 1.] {
            let mut brush = fixed_pen(diameter, pointiness);
            brush.taper.mode = TaperMode::Proportional;
            let (worst, drawn, simplified) = preview_against_release(&brush);
            assert!(worst <= 1., "{diameter} px at {pointiness}: outline off by {worst} of its tolerance");
            assert!(drawn <= 2 * simplified, "{diameter} px at {pointiness}: {drawn} preview dabs for {simplified} kept");
        }
    }
}

#[test]
fn the_preview_does_not_grow_with_the_held_length() {
    let drawn = [18., 100.].map(|diameter| {
        let brush = fixed_pen(diameter, 0.5);
        let (generator, held, _) = held_preview(&brush, 2.5 * diameter, |index| index * 4_000);
        let mut tip = generator.preview();
        let mut output = Vec::new();
        tip.flush_contact(&brush, &mut output);
        held.present(&mut tip, &brush, 1., None, 0, &mut output);
        output.len()
    });
    let held = [18f32, 100.].map(|diameter| (10. * diameter / 2.) as usize);
    assert!(held[1] >= 5 * held[0], "{held:?}");
    assert!(drawn[1] <= 2 * drawn[0], "{drawn:?} preview dabs for {held:?} held contacts");
}

fn stamp_radius_along_dir(dab: &Dab, dx: f32, dy: f32, dist: f32) -> f32 {
    if dist <= f32::EPSILON { return dab.radii[0].min(dab.radii[1]); }
    let (ux, uy) = (dx / dist, dy / dist);
    let lx = dab.rotation[0] * ux + dab.rotation[1] * uy;
    let ly = -dab.rotation[1] * ux + dab.rotation[0] * uy;
    1. / (lx / dab.radii[0].max(f32::EPSILON)).hypot(ly / dab.radii[1].max(f32::EPSILON))
}

fn check_stamp_gapless(label: &str, preview: &[Dab], staged: &[Dab]) {
    assert!(!preview.is_empty(), "{label}: empty preview");
    assert_eq!(preview.first().unwrap().center, staged.first().unwrap().center, "{label}: keeps start");
    assert_eq!(preview.last().unwrap().center, staged.last().unwrap().center, "{label}: keeps end");
    let mut cursor = 0usize;
    let indices: Vec<usize> = preview
        .iter()
        .map(|dab| {
            let found = staged[cursor..].iter().position(|s| s.center == dab.center).unwrap_or_else(|| panic!("{label}: preview dab {:?} missing after {cursor}", dab.center));
            cursor += found;
            let idx = cursor;
            cursor += 1;
            idx
        })
        .collect();
    for (pair, idx_pair) in preview.windows(2).zip(indices.windows(2)) {
        let (dx, dy) = (pair[1].center.x - pair[0].center.x, pair[1].center.y - pair[0].center.y);
        let dist = dx.hypot(dy);
        let sum_r = stamp_radius_along_dir(&pair[0], dx, dy, dist) + stamp_radius_along_dir(&pair[1], dx, dy, dist);
        if idx_pair[1] > idx_pair[0] + 1 {
            assert!(dist <= 0.501 * sum_r + 1e-3, "{label}: skipped gap {dist} > 0.501 * {sum_r}");
        }
        assert!(dist < sum_r, "{label}: empty gap {dist} >= {sum_r}");
    }
}

fn analytic_stamp_alpha(dabs: &[Dab], x: f32, y: f32) -> f32 {
    let mut alpha = 0f32;
    for dab in dabs {
        let (dx, dy) = (x - dab.center.x, y - dab.center.y);
        let lx = (dab.rotation[0] * dx + dab.rotation[1] * dy) / dab.radii[0].max(0.005);
        let ly = (-dab.rotation[1] * dx + dab.rotation[0] * dy) / dab.radii[1].max(0.005);
        let r2 = lx * lx + ly * ly;
        if r2 >= 1. { continue; }
        let edge = (1. - dab.hardness.clamp(0., 1.)).max(1. / dab.radii[0].min(dab.radii[1]).max(0.005));
        let solid = (1. - edge).max(0.);
        let cov = if r2 <= solid * solid { 1. } else { ((1. - r2.sqrt()) / edge).clamp(0., 1.) };
        let a = (cov * dab.flow * dab.color_rgba_linear[3]).clamp(0., 1.);
        alpha += a * (1. - alpha);
    }
    alpha
}

fn unit_ctx() -> layer_core::OrderedStrokeContext {
    layer_core::OrderedStrokeContext::for_view(true, 1., 1.)
}

fn raw_stamp(mut brush: BrushSnapshot, cfg: BrushTaper) -> BrushSnapshot {
    brush.stabilization.strength = 0.;
    brush.stabilization.pressure_smoothing = 0.;
    brush.taper = cfg;
    brush
}

fn opaque_round(diameter: f32, spacing: f32, cfg: BrushTaper) -> BrushSnapshot {
    raw_stamp(BrushSnapshot { diameter, spacing, hardness: 0.9, flow: 1.0, ..BrushSnapshot::default() }, cfg)
}

fn assert_alpha_close(label: &str, preview: &[Dab], staged: &[Dab], pts: &[(f32, f32)], tol: f32) {
    for &(x, y) in pts {
        let p_a = analytic_stamp_alpha(preview, x, y);
        let s_a = analytic_stamp_alpha(staged, x, y);
        assert!((p_a - s_a).abs() <= tol, "{label} at ({x},{y}): preview {p_a:.3} vs release {s_a:.3}");
    }
}

fn run_held_stamp(
    brush: &BrushSnapshot,
    ctx: layer_core::OrderedStrokeContext,
    points: &[StrokePoint],
    tail: &[StrokePoint],
    release_every: Option<usize>,
) -> (HeldStroke, Vec<Dab>, Vec<Dab>, Vec<Dab>) {
    let mut generator = DabGenerator::new(RgbSpace::Srgb);
    generator.reset_for_stroke_with_context(StrokeId(71), brush, ctx);
    assert!(generator.begin_taper(brush));
    let (mut held, mut fed, mut released) = (HeldStroke::default(), Vec::new(), Vec::new());
    for (index, &point) in points.iter().enumerate() {
        generator.append(point, brush, &mut fed);
        held.stage(&mut generator, fed.drain(..), index as u32 + 1);
        if release_every.is_some_and(|every| (index + 1) % every == 0) {
            held.seal();
            held.release(&generator, brush, Release::Settled, |slice| released.extend_from_slice(slice));
        }
    }
    held.seal();
    let (preview, staged) = preview_and_staged(brush, &generator, &held, tail, (points.len() + tail.len()) as u32 + 1);
    (held, preview, staged, released)
}

#[test]
fn a_held_stamp_preview_covers_its_line_without_gaps_at_any_pressure() {
    for (cfg, release_every) in [
        (taper(TaperMode::Proportional, [0.1, 0.1]), None),
        (taper(TaperMode::Fixed, [3., 3.]), Some(4)),
    ] {
        for pressure in [0.25, 0.4, 1.0] {
            let brush = opaque_round(64., 0.12, cfg);
            let label = format!("opaque {:?} p={pressure}", brush.taper.mode);
            let (held, preview, staged, released) = run_held_stamp(&brush, unit_ctx(), &line(640., |_| pressure), &[], release_every);
            assert_eq!(!released.is_empty(), release_every.is_some(), "{label}");
            assert!(!held.capped(), "{label}");
            assert!(staged.len() > 10 && preview.len() < staged.len(), "{label}: {} of {}", preview.len(), staged.len());
            check_stamp_gapless(&label, &preview, &staged);
        }
    }

    for pressure in [0.4, 1.0] {
        let eraser = raw_stamp(layer_core::stamp_baseline(DefaultBrushPreset::Eraser).unwrap(), taper(TaperMode::Fixed, [5., 5.]));
        let (held, preview, staged, _) = run_held_stamp(&eraser, unit_ctx(), &line(1720., |_| pressure), &[], Some(4));
        assert!(!held.capped(), "Eraser p={pressure} stays uncapped");
        assert!(preview.len() * 2 < staged.len(), "Eraser p={pressure}: thinned {} of {}", preview.len(), staged.len());
        check_stamp_gapless(&format!("Eraser p={pressure}"), &preview, &staged);
    }

    for preset in [DefaultBrushPreset::Marker, DefaultBrushPreset::Paintbrush] {
        let brush = raw_stamp(layer_core::default_brush(preset), taper(TaperMode::Proportional, [0.1, 0.1]));
        let (_, preview, staged, _) = run_held_stamp(&brush, unit_ctx(), &line(800., |_| 0.4), &[], None);
        check_stamp_gapless(&format!("{preset:?}"), &preview, &staged);
        let max_staged_flow = staged.iter().map(|d| d.flow).fold(0f32, f32::max);
        assert!(preview.iter().all(|d| d.flow <= max_staged_flow + 1e-5), "{preset:?}: Max accumulation leaves flow unboosted");
    }
}

#[test]
fn a_held_stamp_preview_with_screen_size_lock_stays_gapless() {
    let mut brush = opaque_round(128., 1. / 16., taper(TaperMode::Fixed, [5., 5.]));
    brush.options = Some(std::sync::Arc::new(layer_core::BrushOptions { screen_size: true, ..Default::default() }));
    brush.taper.pointiness = 0.5;
    let ctx = layer_core::OrderedStrokeContext::for_view(true, 4., 1.);
    let (held, preview, staged, _) = run_held_stamp(&brush, ctx, &line(48., |_| 1.), &[], None);
    assert!(!held.capped());
    assert!(staged.len() >= 20, "staged dabs: {}", staged.len());
    assert!(preview.len() * 3 < staged.len() * 2, "screen_size=true thins: {} of {}", preview.len(), staged.len());
    check_stamp_gapless("screen_size=true zoom=4", &preview, &staged);
}

#[test]
fn a_held_stamp_preview_never_bypasses_span_on_narrow_bends_or_scatter() {
    let bend_brush = opaque_round(128., 0.05, taper(TaperMode::Proportional, [0.15, 0.15]));
    let mut bend_pts = Vec::new();
    for i in 0..=40u32 {
        let p = if i < 20 { 0.18 } else if i <= 26 { 0.08 } else { 0.95 };
        bend_pts.push(crate::test_support::point(i as f32 * 2., 0., p, i * 4_000));
    }
    for i in 1..=40u32 {
        bend_pts.push(crate::test_support::point(80., i as f32 * 2., 0.95, (40 + i) * 4_000));
    }
    let split = bend_pts.len() - 8;
    let (_, bend_preview, bend_staged, _) = run_held_stamp(&bend_brush, unit_ctx(), &bend_pts[..split], &bend_pts[split..], None);
    assert!(bend_preview.len() * 2 < bend_staged.len(), "bend control thins: {} of {}", bend_preview.len(), bend_staged.len());
    check_stamp_gapless("narrow-dip corner + tail", &bend_preview, &bend_staged);
    let near_corner = bend_preview.iter().map(|d| (d.center.x - 80.).hypot(d.center.y)).fold(f32::INFINITY, f32::min);
    assert!(near_corner <= 6., "corner preserved within 6 px ({near_corner})");

    let control = opaque_round(64., 0.10, taper(TaperMode::Fixed, [2., 2.]));
    let scatter_pts = line(640., |_| 0.8);
    let (_, ctrl_preview, ctrl_staged, _) = run_held_stamp(&control, unit_ctx(), &scatter_pts, &[], None);
    assert!(ctrl_preview.len() * 2 < ctrl_staged.len(), "scatter control thins: {} of {}", ctrl_preview.len(), ctrl_staged.len());
    let scattered = BrushSnapshot {
        path: layer_core::BrushPath { jitter_along: 0.5, jitter_across: 0.6, ..Default::default() },
        ..control
    };
    let (_, scatter_preview, scatter_staged, _) = run_held_stamp(&scattered, unit_ctx(), &scatter_pts, &[], None);
    assert_eq!(scatter_preview.len(), scatter_staged.len(), "scattered stamp keeps every source group across body and taper");
}

#[test]
fn held_stamp_flow_matches_release_off_axis_and_keeps_hard_translucent_rings_out() {
    for pressure in [0.4, 1.0] {
        let mut airbrush = raw_stamp(layer_core::default_brush(DefaultBrushPreset::Airbrush), taper(TaperMode::Fixed, [5., 5.]));
        airbrush.diameter = 1024.;
        let (held, preview, staged, _) = run_held_stamp(&airbrush, unit_ctx(), &line(1720., |_| pressure), &[], Some(4));
        assert!(!held.capped(), "Airbrush 1024 p={pressure} stays uncapped");
        assert!(preview.len() <= 14 && preview.len() < staged.len(), "Airbrush 1024 p={pressure}: {} of {}", preview.len(), staged.len());
        check_stamp_gapless(&format!("Airbrush 1024 p={pressure}"), &preview, &staged);
        let mid_idx = preview.len() / 2;
        let x0 = preview[mid_idx].center.x;
        let step = (preview[mid_idx + 1].center.x - x0).max(1.);
        let r = preview[mid_idx].radii[0];
        for y_frac in [0.0, 0.35, 0.60] {
            let y = y_frac * r;
            let pts: Vec<_> = [0.0, 0.25, 0.5, 0.75].into_iter().map(|phase| (x0 + phase * step, y)).collect();
            assert_alpha_close(&format!("Airbrush p={pressure} y={y_frac}R"), &preview, &staged, &pts, 0.08);
            let alphas: Vec<f32> = pts.iter().map(|&(x, y)| analytic_stamp_alpha(&preview, x, y)).collect();
            let ripple = alphas.iter().copied().fold(0f32, f32::max) - alphas.iter().copied().fold(1f32, f32::min);
            assert!(ripple <= 0.08, "Airbrush p={pressure} y={y_frac}R ripple {ripple:.3}");
        }
    }

    let hard_low = raw_stamp(
        BrushSnapshot { diameter: 240., hardness: 0.85, flow: 0.20, spacing: 0.08, ..BrushSnapshot::default() },
        taper(TaperMode::Fixed, [3., 3.]),
    );
    let (hl_held, hl_preview, hl_staged, _) = run_held_stamp(&hard_low, unit_ctx(), &line(1000., |_| 1.0), &[], None);
    assert!(!hl_held.capped(), "keep-all hard translucent Flow stays uncapped past 32 drawn pages");
    assert_eq!(hl_preview, hl_staged, "hard translucent Flow matches release dab-for-dab");
    let r = hl_staged[hl_staged.len() / 2].radii[0];
    let hl_pts: Vec<_> = [0.0, 0.5].into_iter().flat_map(|yf| [0.0, 0.25, 0.5, 0.75].into_iter().map(move |p| (500. + p * r, yf * r))).collect();
    assert_alpha_close("hard low-flow", &hl_preview, &hl_staged, &hl_pts, 0.01);

    let mut smoky = raw_stamp(layer_core::default_brush(DefaultBrushPreset::Smoky), taper(TaperMode::Fixed, [3., 3.]));
    smoky.diameter = 240.;
    let (sm_held, sm_preview, sm_staged, _) = run_held_stamp(&smoky, unit_ctx(), &line(1000., |_| 1.0), &[], None);
    assert!(!sm_held.capped(), "non-analytic Flow stays uncapped past 32 drawn pages");
    assert_eq!(sm_preview, sm_staged, "non-analytic Flow matches release dab-for-dab");

    let soft_full = raw_stamp(
        BrushSnapshot { diameter: 128., spacing: 0.125, hardness: 0.0, flow: 1.0, ..BrushSnapshot::default() },
        taper(TaperMode::Fixed, [2., 2.]),
    );
    let (sf_held, sf_preview, sf_staged, _) = run_held_stamp(&soft_full, unit_ctx(), &line(1024., |_| 1.0), &[], None);
    assert!(!sf_held.capped(), "soft full-flow stays uncapped");
    assert_alpha_close("soft full-flow", &sf_preview, &sf_staged, &[(544., 0.), (512., 32.)], 0.01);
    assert_eq!(sf_preview, sf_staged, "soft full-flow matches release dab-for-dab");

    let mut tilt_hard = opaque_round(80., 0.10, taper(TaperMode::Fixed, [2., 2.]));
    tilt_hard.shape.tilt_gradation = 1.0;
    let upright_pts = line(640., |_| 1.0);
    let (_, up_preview, up_staged, _) = run_held_stamp(&tilt_hard, unit_ctx(), &upright_pts, &[], None);
    assert!(up_preview.len() * 2 < up_staged.len(), "upright tilt-gradation hard stamp still thins");
    let tilted_pts: Vec<_> = upright_pts.into_iter().map(|mut p| { p.tilt = [0.8, 0.0]; p }).collect();
    let (_, tf_preview, tf_staged, _) = run_held_stamp(&tilt_hard, unit_ctx(), &tilted_pts, &[], None);
    assert_eq!(tf_preview.len(), tf_staged.len(), "tilted marks with active tilt_fade stay at source density");
}

#[test]
fn held_stamp_flow_respects_alpha_clamp_and_preserves_changing_copies_and_materials() {
    let clamped = raw_stamp(
        BrushSnapshot { diameter: 120., hardness: 0.05, flow: 1.0, spacing: 0.06, color_rgba_linear: [0.1, 0.2, 0.8, 0.2], ..BrushSnapshot::default() },
        taper(TaperMode::Fixed, [3., 3.]),
    );
    let pts = line(960., |_| 1.0);
    let check_pts = [(420., 0.), (450., 0.), (480., 0.), (510., 0.)];
    let (_, clamp_preview, clamp_staged, _) = run_held_stamp(&clamped, unit_ctx(), &pts, &[], None);
    assert_eq!(clamp_preview.len(), clamp_staged.len(), "alpha=0.2 flow=1.0 cannot thin without losing dose");
    assert_alpha_close("alpha clamp", &clamp_preview, &clamp_staged, &check_pts, 0.01);

    let bounded = BrushSnapshot { flow: 0.05, ..clamped };
    let (_, b_preview, b_staged, _) = run_held_stamp(&bounded, unit_ctx(), &pts, &[], None);
    assert!(b_preview.len() * 2 < b_staged.len(), "alpha=0.2 flow=0.05 still thins ({} of {})", b_preview.len(), b_staged.len());
    assert!(b_preview.iter().all(|d| d.flow <= 1.0), "boosted flow never exceeds 1.0");
    check_stamp_gapless("alpha=0.2 flow=0.05", &b_preview, &b_staged);
    assert_alpha_close("bounded alpha=0.2", &b_preview, &b_staged, &check_pts, 0.08);

    for (label, base_flow) in [("tilt flow bump from zero", 0.0f32), ("tilt flow bump near zero", 0.001f32)] {
        let mut tilt_flow = raw_stamp(
            BrushSnapshot { diameter: 100., hardness: 0.05, flow: 1.0, spacing: 0.01, ..BrushSnapshot::default() },
            taper(TaperMode::Fixed, [2., 2.]),
        );
        let mut maps = tilt_flow.mappings.to_vec();
        maps.push(layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::TiltMagnitude,
            target: layer_core::BrushTarget::Flow,
            combine: layer_core::BrushCombine::Replace,
            input_min: 0.,
            input_max: 1.,
            output_scale: 0.019 - base_flow,
            output_bias: base_flow,
            curve: layer_core::BrushCurve::LINEAR,
        });
        tilt_flow.mappings = maps.into();
        let bump_pts: Vec<_> = (0..=600u32)
            .map(|i| {
                let x = i as f32;
                let mut p = crate::test_support::point(x, 0., 1., i * 2_000);
                if (289..=319).contains(&i) { p.tilt = [1.2, 0.]; }
                p
            })
            .collect();
        let (_, tb_preview, tb_staged, _) = run_held_stamp(&tilt_flow, unit_ctx(), &bump_pts, &[], None);
        let release_mid = analytic_stamp_alpha(&tb_staged, 304., 0.);
        assert!(release_mid > 0.33, "{label}: release midpoint {release_mid:.3}");
        assert_alpha_close(label, &tb_preview, &tb_staged, &[(288., 0.), (304., 0.), (320., 0.)], 0.08);
    }

    let mut multi = raw_stamp(
        BrushSnapshot { diameter: 80., hardness: 0.05, flow: 0.12, spacing: 0.08, ..BrushSnapshot::default() },
        taper(TaperMode::Fixed, [2., 2.]),
    );
    let mut mappings = multi.mappings.to_vec();
    mappings.push(layer_core::BrushMapping {
        sensor: layer_core::BrushSensor::Pressure,
        target: layer_core::BrushTarget::Count,
        combine: layer_core::BrushCombine::Replace,
        input_min: 0.6,
        input_max: 0.9,
        output_scale: 7.,
        output_bias: 1.,
        curve: layer_core::BrushCurve::LINEAR,
    });
    multi.mappings = mappings.into();
    let pulse_pts = line(800., |t| if (0.48..=0.52).contains(&t) { 0.95 } else { 0.35 });
    let (_, m_preview, m_staged, _) = run_held_stamp(&multi, unit_ctx(), &pulse_pts, &[], None);
    let in_pulse = |dabs: &[Dab]| dabs.iter().filter(|d| (380. ..= 420.).contains(&d.center.x)).count();
    assert_eq!(in_pulse(&m_preview), in_pulse(&m_staged), "changing-copies burst preserves every multi-copy group");
    assert_alpha_close("changing-copies pulse", &m_preview, &m_staged, &[(400., 0.)], 0.08);

    let mut hue_brush = opaque_round(80., 0.08, taper(TaperMode::Fixed, [2., 2.]));
    hue_brush.color_rgba_linear = [0.9, 0.1, 0.1, 1.0];
    let mut hue_maps = hue_brush.mappings.to_vec();
    hue_maps.push(layer_core::BrushMapping {
        sensor: layer_core::BrushSensor::Pressure,
        target: layer_core::BrushTarget::Hue,
        combine: layer_core::BrushCombine::Add,
        input_min: 0.,
        input_max: 1.,
        output_scale: 0.5,
        output_bias: 0.,
        curve: layer_core::BrushCurve::LINEAR,
    });
    hue_brush.mappings = hue_maps.into();
    let hue_pts = line(800., |t| if (0.49..=0.51).contains(&t) { 1.0 } else { 0.4 });
    let (_, h_preview, _, _) = run_held_stamp(&hue_brush, unit_ctx(), &hue_pts, &[], None);
    assert!(
        h_preview.iter().any(|d| (385. ..= 415.).contains(&d.center.x) && d.color_rgba_linear[2] > 0.4),
        "color-shifted body mark survives thinning"
    );

    let no_grain = opaque_round(80., 0.10, taper(TaperMode::Fixed, [2., 2.]));
    let mut disabled_grain = no_grain.clone();
    disabled_grain.grain = Some(layer_core::BrushGrain {
        depth: 0.75,
        placement: layer_core::GrainPlacement::FollowsStroke,
        mode: layer_core::GrainBlendMode::Normal,
        ..layer_core::BrushGrain::default()
    });
    assert!(!disabled_grain.stamp_grain_eligibility().per_dab());
    let g_pts = line(640., |_| 1.0);
    let (_, plain_preview, plain_staged, _) = run_held_stamp(&no_grain, unit_ctx(), &g_pts, &[], None);
    let (_, dis_preview, dis_staged, _) = run_held_stamp(&disabled_grain, unit_ctx(), &g_pts, &[], None);
    assert!(plain_preview.len() * 2 < plain_staged.len(), "control opaque analytic Flow thins");
    assert_eq!(dis_preview.len(), plain_preview.len(), "disabled Follows + Normal grain thins identically to grain removed");
    assert_eq!(dis_staged.len(), plain_staged.len());
}

#[test]
fn held_stamp_preview_stays_stable_across_settled_drain_and_crossings() {
    let mut soft = raw_stamp(layer_core::default_brush(DefaultBrushPreset::SoftEraser), taper(TaperMode::Fixed, [2., 2.]));
    soft.diameter = 100.;
    let drain_pts = line(1200., |_| 0.6);
    let mut generator = DabGenerator::new(RgbSpace::Srgb);
    generator.reset_for_stroke_with_context(StrokeId(73), &soft, unit_ctx());
    assert!(generator.begin_taper(&soft));
    let (mut held, mut fed, mut persisted) = (HeldStroke::default(), Vec::new(), Vec::new());
    for (index, &point) in drain_pts.iter().enumerate() {
        generator.append(point, &soft, &mut fed);
        held.stage(&mut generator, fed.drain(..), index as u32 + 1);
        if index == 220 { held.seal(); }
    }
    held.seal();
    let end = drain_pts.len() as u32 + 1;
    let (before_preview, _) = preview_and_staged(&soft, &generator, &held, &[], end);
    held.release(&generator, &soft, Release::Settled, |slice| persisted.extend_from_slice(slice));
    assert!(!persisted.is_empty(), "first slice settles and drains");
    let (after_preview, after_staged) = preview_and_staged(&soft, &generator, &held, &[], end);
    let cut_x = persisted.last().unwrap().center.x;
    let end_zone_x = after_preview.last().unwrap().center.x - 240.;
    let interior = |dabs: &[Dab]| -> Vec<(f32, f32, f32)> {
        dabs.iter()
            .filter(|d| d.center.x > cut_x + 120. && d.center.x < end_zone_x)
            .map(|d| (d.center.x, d.radii[0], d.flow))
            .collect()
    };
    let (before_mid, after_mid) = (interior(&before_preview), interior(&after_preview));
    assert!(before_mid.len() >= 5, "interior has pinned body anchors: {}", before_mid.len());
    assert_eq!(after_mid, before_mid, "unaffected body anchors keep exact position, radius and flow across settled drain");

    let joint_dist = (after_preview[0].center.x - cut_x).hypot(after_preview[0].center.y - persisted.last().unwrap().center.y);
    let joint_sum_r = persisted.last().unwrap().radii[0] + after_preview[0].radii[0];
    assert!(joint_dist <= 0.501 * joint_sum_r + 1e-3, "no gap across persisted/preview joint ({joint_dist} vs {joint_sum_r})");

    let mut combined_preview = persisted.clone();
    combined_preview.extend_from_slice(&after_preview);
    let mut combined_release = persisted.clone();
    combined_release.extend_from_slice(&after_staged);
    assert_alpha_close("drain joint", &combined_preview, &combined_release, &[(cut_x - 30., 0.), (cut_x, 0.), (cut_x + 30., 0.), (cut_x + 80., 0.)], 0.08);

    let mut fig_brush = raw_stamp(layer_core::default_brush(DefaultBrushPreset::Airbrush), taper(TaperMode::Fixed, [2., 2.]));
    fig_brush.diameter = 120.;
    let fig_pts: Vec<_> = (0..=240u32)
        .map(|i| {
            let t = i as f32 / 240. * std::f32::consts::TAU;
            crate::test_support::point(300. + 140. * t.sin(), 300. + 140. * (2. * t).sin() * 0.5, 0.7, i * 4_000)
        })
        .collect();
    let fig_split = fig_pts.len() - 12;
    let (_, fig_preview, fig_staged, _) = run_held_stamp(&fig_brush, unit_ctx(), &fig_pts[..fig_split], &fig_pts[fig_split..], None);
    check_stamp_gapless("figure-8 + tail", &fig_preview, &fig_staged);
    let near_crossing: Vec<usize> = fig_preview
        .iter()
        .enumerate()
        .filter(|(_, d)| (d.center.x - 300.).hypot(d.center.y - 300.) <= 45.)
        .map(|(i, _)| i)
        .collect();
    assert!(
        near_crossing.first().is_some_and(|&a| near_crossing.last().is_some_and(|&b| b > a + 4)),
        "both branches of figure-8 traverse the crossing: {near_crossing:?}"
    );
    assert_alpha_close("figure-8 crossing", &fig_preview, &fig_staged, &[(300., 300.)], 0.08);
    let (cross_p, lobe_p) = (analytic_stamp_alpha(&fig_preview, 300., 300.), analytic_stamp_alpha(&fig_preview, 440., 300.));
    assert!(cross_p > lobe_p + 0.05, "figure-8 crossing accumulates both branches ({cross_p:.3} vs lobe {lobe_p:.3})");

    let mut retrace_pts = Vec::new();
    for i in 0..=140u32 {
        retrace_pts.push(crate::test_support::point(i as f32 * 3., 0., 0.35, i * 4_000));
    }
    for i in 1..=110u32 {
        retrace_pts.push(crate::test_support::point(420. - i as f32 * 3., 0., 0.95, (140 + i) * 4_000));
    }
    let ret_split = retrace_pts.len() - 12;
    let (_, ret_preview, ret_staged, _) = run_held_stamp(&soft, unit_ctx(), &retrace_pts[..ret_split], &retrace_pts[ret_split..], None);
    check_stamp_gapless("pressure retrace + tail", &ret_preview, &ret_staged);
    let near_turn = ret_preview.iter().map(|d| (d.center.x - 420.).abs()).fold(f32::INFINITY, f32::min);
    assert!(near_turn <= 6., "retrace turnaround preserved within 6 px ({near_turn})");
    assert_alpha_close("retrace", &ret_preview, &ret_staged, &[(180., 0.), (260., 0.), (340., 0.)], 0.08);
}

#[test]
fn dry_taper_shapes_width_tone_completions_floors_and_body_matches_off() {
    for preset in DRY {
        let mut off = layer_core::default_brush(preset);
        off.stabilization.strength = 0.;
        off.taper.mode = TaperMode::Off;
        let mut on = off.clone();
        on.taper = taper(TaperMode::Fixed, [5., 5.]);
        let zone = 5. * off.diameter;
        let step = off.reference_diameter();
        let len = 2. * zone + 5. * step;
        let points = line(len, |_| 1.);
        let off_dabs = draw(&off, points.clone());
        let on_dabs = draw(&on, points);
        let body: Vec<_> = on_dabs.iter().filter(|d| !d.is_completion()).collect();
        let caps: Vec<_> = on_dabs.iter().filter(|d| d.is_completion()).collect();
        assert_eq!(caps.len(), 2, "{preset:?}: start and end caps");
        let off_body: Vec<_> = off_dabs.iter().filter(|d| !d.is_completion()).collect();
        let middle = body[body.len() / 2];
        let off_middle = off_body[off_body.len() / 2];
        assert_eq!(middle.contact[1..], off_middle.contact[1..], "{preset:?}: relief kept");
        let floor = off.mappings[0].output_bias;
        let full_r = middle.radii[0];
        assert!((body.last().unwrap().radii[0] - full_r * floor).abs() <= 0.05 * full_r + 0.05, "{preset:?}: floor");
        assert!(body.last().unwrap().contact[0] <= 0.05 * off.flow, "{preset:?}: end tone fades");
        assert!(body[0].contact[0] < middle.contact[0] * 0.5, "{preset:?}: start tone fades");
        assert_eq!(caps.last().unwrap().radii, body.last().unwrap().radii, "{preset:?}: end cap matches tip");

        let short_two = vec![crate::test_support::point(0., 0., 1., 0), crate::test_support::point(zone * 2., 0., 1., 16_000)];
        let two_dabs = draw(&on, short_two);
        let two_body = two_dabs.iter().filter(|d| !d.is_completion()).count();
        assert!(two_body >= 25, "{preset:?}: tone-bounded insertions ({two_body})");

        let margin = zone + step;
        let interior = |dabs: &[Dab]| dabs.iter().copied().filter(|d| d.center.x >= margin && d.center.x <= len - margin).collect::<Vec<_>>();
        let on_mid = interior(&on_dabs);
        let off_mid = interior(&off_dabs);
        assert!(!on_mid.is_empty(), "{preset:?}: has interior body");
        assert_eq!(on_mid, off_mid, "{preset:?}: body outside taper zones equals Off");
    }

    let mut bent_off = layer_core::default_brush(DefaultBrushPreset::Charcoal);
    bent_off.stabilization.strength = 0.;
    let mut bent_on = bent_off.clone();
    bent_on.taper = taper(TaperMode::Fixed, [3., 3.]);
    let mut bend = line(300., |_| 1.);
    for i in 1..=150 {
        bend.push(crate::test_support::point(300., i as f32 * 2., 1., (150 + i) * 4_000));
    }
    let corner_caps = |b: &BrushSnapshot| draw(b, bend.clone()).into_iter().filter(|d| d.is_completion() && (d.center.x - 300.).hypot(d.center.y) < 1.).collect::<Vec<_>>();
    let (off_c, on_c) = (corner_caps(&bent_off), corner_caps(&bent_on));
    assert!(!off_c.is_empty() && on_c == off_c, "body corner cap equals Off bit for bit");

    let mut wide = layer_core::default_brush(DefaultBrushPreset::PointyPencil);
    wide.diameter = 512.;
    wide.stabilization.strength = 0.;
    wide.taper = taper(TaperMode::Fixed, [5., 5.]);
    let plan = TaperPlan::new(&wide, 1.).unwrap();
    assert_eq!(plan.full_width, 512.);
    let mut generator = DabGenerator::new(RgbSpace::Srgb);
    generator.reset_for_stroke(StrokeId(9), &wide);
    generator.begin_taper(&wide);
    let mut held = HeldStroke::default();
    let mut dabs = Vec::new();
    for i in 0..4 {
        let p = StrokePoint { tilt: [layer_core::BrushDryMedia::SIDE_TILT_RADIANS, 0.], ..crate::test_support::point(i as f32 * 40., 0., 1., i * 5_000) };
        generator.append(p, &wide, &mut dabs);
        held.stage(&mut generator, dabs.drain(..), i + 1);
    }
    assert!(!held.capped(), "side-tilted 512 px dry contact does not cap immediately");
}

#[test]
fn ink_breakup_and_pooling_held_previews_match_released_dabs_across_96_cases() {
    let mut compared = 0usize;
    let steady = |index: u32| index * 4_000;
    let slow_then_fast = |index: u32| if index < 200 { index * 40_000 } else { 200 * 40_000 + (index - 200) * 2_000 };
    for (preset, breakup, elapsed) in [
        (DefaultBrushPreset::Fude, 0.6, &steady as &dyn Fn(u32) -> u32),
        (DefaultBrushPreset::FlyingWhite, 0.6, &steady),
        (DefaultBrushPreset::WetInk, 0.0, &slow_then_fast),
        (DefaultBrushPreset::WetInk, 0.6, &slow_then_fast),
    ] {
        for taper_cfg in [
            BrushTaper { mode: TaperMode::Fixed, fixed_widths: [6.0, 6.0], ..BrushTaper::default() },
            BrushTaper { mode: TaperMode::Proportional, proportional_shares: [0.25, 0.25], ..BrushTaper::default() },
        ] {
            for size_jitter in [0.0, 0.15] {
                let mut brush = layer_core::default_brush(preset);
                brush.diameter = 72.0;
                brush.stabilization.strength = 0.0;
                brush.shape.size_jitter = size_jitter;
                brush.taper = taper_cfg;
                brush.contact.as_mut().unwrap().breakup = breakup;
                brush.contact.as_mut().unwrap().breakup_speed = 8.0;

                let (generator, held, count) = held_preview(&brush, 250.0, elapsed);
                let length = 25.0 * brush.diameter;
                let radius = length / std::f32::consts::PI;

                for extra_tail in [0u32, 6u32] {
                    for scale in [0.1_f32, 1.0, 10.0] {
                        let mut tip = generator.preview();
                        let mut output = Vec::new();
                        for extra in 1..=extra_tail {
                            let idx = count + extra;
                            let d = 2.0 * idx as f32;
                            let pressure = 0.7 + 0.3 * (d / 250.0 * std::f32::consts::TAU).sin();
                            let pt = crate::test_support::point(
                                50.0 + radius * (d / radius).sin(),
                                50.0 + radius * (1.0 - (d / radius).cos()),
                                pressure,
                                elapsed(idx),
                            );
                            tip.append(pt, &brush, &mut output);
                        }
                        tip.flush_contact(&brush, &mut output);
                        let mut last = tip.clone();
                        let mut release = held.clone();
                        let mut released = Vec::new();
                        release.stage(&mut last, output.iter().copied(), count + extra_tail + 2);
                        release.seal();
                        release.release(&last, &brush, Release::All, |slice| released.extend_from_slice(slice));

                        held.present(&mut tip, &brush, scale, None, 0, &mut output);
                        assert!(!released.is_empty(), "{preset:?} {taper_cfg:?} jitter={size_jitter} tail={extra_tail} scale={scale}");
                        assert_eq!(
                            output, released,
                            "held preview mismatch for {preset:?} {taper_cfg:?} jitter={size_jitter} tail={extra_tail} scale={scale}"
                        );
                        compared += 1;
                    }
                }
            }
        }
    }
    assert_eq!(compared, 96);
}

#[test]
fn auto_taper_end_length_scales_with_lift_speed_and_pooling_grows_bulbous_ends() {
    use layer_core::{BrushCombine, BrushCurve, BrushMapping, BrushSensor, BrushTarget};

    let with_tilt = |mut brush: BrushSnapshot| {
        let mut mappings = brush.mappings.to_vec();
        mappings.push(BrushMapping {
            sensor: BrushSensor::TiltMagnitude,
            target: BrushTarget::Aspect,
            combine: BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: -0.45,
            output_bias: 1.0,
            curve: BrushCurve::LINEAR,
        });
        brush.mappings = mappings.into();
        brush
    };

    let make_pt = |x: f32, pressure: f32, tilt: [f32; 2], t: u32| StrokePoint {
        position: Point { x, y: 0.0 },
        pressure,
        tilt,
        twist: 0.0,
        elapsed_micros: t,
    };

    let flick_pts = |tilt: [f32; 2]| {
        (0..=50)
            .map(|i| make_pt(i as f32 * 8.0, 0.85, tilt, i * 8_000))
            .collect::<Vec<_>>()
    };

    let slow_stop_pts = |tilt: [f32; 2], end_speed: f32| {
        let mut pts = Vec::new();
        let mut t = 0.0_f64;
        for i in 0..=60 {
            let u = i as f32 / 60.0;
            let x = 400.0 * u;
            if i > 0 {
                let mid = (i as f32 - 0.5) / 60.0;
                let slow_u = ((mid - 0.55) / 0.45).clamp(0.0, 1.0);
                let s = slow_u * slow_u * (3.0 - 2.0 * slow_u);
                let speed = 900.0 * (1.0 - s) + end_speed * s;
                t += (400.0 / 60.0) / f64::from(speed) * 1_000_000.0;
            }
            pts.push(make_pt(x, 0.85, tilt, t.round() as u32));
        }
        pts
    };

    let stop_then_lift_pts = |tilt: [f32; 2]| {
        let mut pts = flick_pts(tilt);
        let last = *pts.last().unwrap();
        for step in 1..=9 {
            pts.push(StrokePoint {
                elapsed_micros: last.elapsed_micros + step * 50_000,
                ..last
            });
        }
        pts
    };

    let press_then_lift_pts = |tilt: [f32; 2]| {
        vec![
            make_pt(100.0, 0.4, tilt, 0),
            make_pt(100.0, 0.85, tilt, 60_000),
            make_pt(100.0, 0.85, tilt, 460_000),
        ]
    };

    let tilt_angle = [0.0, 50.0_f32.to_radians()];
    for tilt in [[0.0, 0.0], tilt_angle] {
        let mut gpen = with_tilt(layer_core::default_brush(DefaultBrushPreset::GPen));
        gpen.stabilization.strength = 0.0;
        gpen.taper.mode = TaperMode::Auto;

        let flick = draw(&gpen, flick_pts(tilt));
        let slow = draw(&gpen, slow_stop_pts(tilt, 90.0));
        let stop = draw(&gpen, stop_then_lift_pts(tilt));
        let press = draw(&gpen, press_then_lift_pts(tilt));

        let mid_r = |dabs: &[Dab]| {
            dabs.iter()
                .filter(|d| (150.0..250.0).contains(&d.center.x))
                .map(|d| d.radii[0])
                .fold(0.0_f32, f32::max)
        };
        let end_taper_len = |dabs: &[Dab], body_r: f32| {
            let end_x = dabs.last().unwrap().center.x;
            dabs.iter()
                .rev()
                .take_while(|d| d.radii[0] < body_r * 0.92)
                .last()
                .map_or(0.0, |d| end_x - d.center.x)
        };

        let body_r = mid_r(&flick);
        let flick_len = end_taper_len(&flick, body_r);
        let slow_len = end_taper_len(&slow, body_r);
        let stop_len = end_taper_len(&stop, body_r);

        assert!(flick.last().unwrap().radii[0] < body_r * 0.25, "tilt={tilt:?}: flick tapers sharply");
        assert!(flick_len > slow_len + 15.0, "tilt={tilt:?}: flick taper ({flick_len}) longer than slow stop ({slow_len})");
        assert!(slow_len > 3.0, "tilt={tilt:?}: slow stop keeps short taper ({slow_len})");
        assert_eq!(stop_len, 0.0, "tilt={tilt:?}: stop-then-lift has no end taper");
        assert!((stop.last().unwrap().radii[0] - body_r).abs() < 0.1, "tilt={tilt:?}: stop-then-lift keeps round cap");
        assert!(press.last().unwrap().radii[0] >= body_r * 0.95, "tilt={tilt:?}: press-then-lift stays full round cap");

        let mut fixed_gpen = layer_core::default_brush(DefaultBrushPreset::GPen);
        fixed_gpen.stabilization.strength = 0.0;
        fixed_gpen.taper = taper(TaperMode::Fixed, [5.0, 5.0]);
        let fixed_flick = draw(&fixed_gpen, flick_pts(tilt));
        let fixed_stop = draw(&fixed_gpen, stop_then_lift_pts(tilt));
        assert!(
            fixed_stop.last().unwrap().radii[0] < body_r * 0.25,
            "tilt={tilt:?}: Fixed taper stays unchanged on stop-then-lift"
        );
        assert_eq!(
            fixed_flick.last().unwrap().radii,
            fixed_stop.last().unwrap().radii,
            "tilt={tilt:?}: Fixed taper ignores lift speed"
        );

        let mut wet = with_tilt(layer_core::default_brush(DefaultBrushPreset::WetInk));
        wet.stabilization.strength = 0.0;
        wet.taper.mode = TaperMode::Off;

        let wet_flick = draw(&wet, flick_pts(tilt));
        let wet_slow = draw(&wet, slow_stop_pts(tilt, 45.0));
        let wet_stop = draw(&wet, stop_then_lift_pts(tilt));
        let wet_press = draw(&wet, press_then_lift_pts(tilt));
        let wet_quick_tap = draw(&wet, vec![make_pt(100.0, 0.85, tilt, 0)]);

        let wet_body_r = mid_r(&wet_flick);
        let wet_flick_end_r = wet_flick.last().unwrap().radii[0];
        let wet_slow_end_r = wet_slow.last().unwrap().radii[0];
        let wet_stop_end_r = wet_stop.last().unwrap().radii[0];
        let wet_press_r = wet_press.iter().map(|d| d.radii[0]).fold(0.0_f32, f32::max);
        let wet_tap_r = wet_quick_tap[0].radii[0];

        assert!((wet_flick_end_r - wet_body_r).abs() < 0.05, "tilt={tilt:?}: fast WetInk flick does not bloat");
        assert!(wet_slow_end_r > wet_body_r * 1.15, "tilt={tilt:?}: WetInk slow stop grows bulbous ({wet_slow_end_r} vs {wet_body_r})");
        assert!(wet_stop_end_r > wet_slow_end_r, "tilt={tilt:?}: WetInk stop-then-lift grows fuller bulb ({wet_stop_end_r} vs {wet_slow_end_r})");
        assert!(wet_press_r > wet_tap_r * 1.25, "tilt={tilt:?}: WetInk press-then-lift grows wider bulb than quick tap ({wet_press_r} vs {wet_tap_r})");

        let mut wet_auto = wet.clone();
        wet_auto.taper.mode = TaperMode::Auto;
        let wet_auto_flick = draw(&wet_auto, flick_pts(tilt));
        let wet_auto_slow = draw(&wet_auto, slow_stop_pts(tilt, 45.0));
        let wet_auto_stop = draw(&wet_auto, stop_then_lift_pts(tilt));
        assert!(wet_auto_flick.last().unwrap().radii[0] < wet_body_r * 0.25, "tilt={tilt:?}: WetInk Auto flick still tapers");
        assert!(wet_auto_slow.last().unwrap().radii[0] > wet_body_r * 1.15, "tilt={tilt:?}: WetInk Auto slow stop stays bulbous");
        assert!(wet_auto_stop.last().unwrap().radii[0] > wet_body_r * 1.30, "tilt={tilt:?}: WetInk Auto stop-then-lift stays bulbous");

        let mut no_pool_wet = wet.clone();
        no_pool_wet.contact.as_mut().unwrap().pooling = 0.0;
        no_pool_wet.mappings = no_pool_wet.mappings.iter().copied().filter(|m| m.sensor != layer_core::BrushSensor::Speed).collect();
        let np_flick = draw(&no_pool_wet, flick_pts(tilt));
        let np_stop = draw(&no_pool_wet, stop_then_lift_pts(tilt));
        assert_eq!(np_flick.last().unwrap().radii, np_stop.last().unwrap().radii, "tilt={tilt:?}: pooling=0 off does not bloat");
    }
}

struct Staged {
    live: Vec<Dab>,
    whole: Vec<Dab>,
    before_hold: usize,
    capped: bool,
    retained: usize,
}

fn staged_and_whole(brush: &BrushSnapshot, ctx: layer_core::OrderedStrokeContext, points: &[StrokePoint], frame: u32, hold_from: u32) -> Staged {
    let count = points.len() as u32;
    let start = |generator: &mut DabGenerator| {
        generator.reset_for_stroke_with_context(StrokeId(41), brush, ctx);
        generator.begin_taper(brush);
    };
    let mut generator = DabGenerator::new(RgbSpace::Srgb);
    start(&mut generator);
    let (mut held, mut live, mut fed, mut before_hold, mut capped, mut retained) = (HeldStroke::default(), Vec::new(), Vec::new(), 0, false, 0);
    for (index, &point) in points.iter().enumerate() {
        let end = index as u32 + 1;
        if end == count {
            generator.append_end(point, brush, &mut fed);
        } else {
            generator.append_committed(point, brush, &mut fed);
        }
        held.stage(&mut generator, fed.drain(..), end);
        if end.is_multiple_of(frame) && end < count {
            held.seal();
            held.release(&generator, brush, Release::Settled, |slice| live.extend_from_slice(slice));
            retained = retained.max(held.retained());
        }
        capped |= held.capped();
        if end == hold_from {
            before_hold = live.len();
        }
    }
    generator.finish(brush, &mut fed);
    held.stage(&mut generator, fed.drain(..), count);
    held.seal();
    held.release(&generator, brush, Release::All, |slice| live.extend_from_slice(slice));

    let mut replay = DabGenerator::new(RgbSpace::Srgb);
    start(&mut replay);
    let mut whole = Vec::new();
    crate::live_edit::stage_tapered_stroke(points, held.cuts(), true, brush, &mut replay, None)
        .unwrap()
        .release(&replay, brush, Release::All, |slice| whole.extend_from_slice(slice));
    Staged { live, whole, before_hold, capped, retained }
}

#[test]
fn a_pooled_hold_at_one_eighth_zoom_with_screen_size_matches_its_replay() {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WetInk);
    brush.diameter = 38.;
    brush.stabilization.strength = 0.;
    brush.taper = BrushTaper { mode: TaperMode::Auto, ..BrushTaper::default() };
    brush.options = Some(std::sync::Arc::new(layer_core::BrushOptions { screen_size: true, ..Default::default() }));
    let ctx = layer_core::OrderedStrokeContext::for_view(false, 0.125, 1.);
    assert_eq!(ctx.diameter_scale(&brush), 8.);
    let mut points: Vec<_> = (0..=79u32).map(|i| crate::test_support::point(20. + 9.6 * i as f32, 64., 1., i * 4_000)).collect();
    let hold_from = points.len() as u32;
    let last = *points.last().unwrap();
    points.extend((1..=62u32).map(|i| StrokePoint { elapsed_micros: last.elapsed_micros + i * 16_000, ..last }));
    let Staged { live, whole, before_hold, .. } = staged_and_whole(&brush, ctx, &points, 4, hold_from);
    assert!(before_hold > 0, "part of the line is saved before the hold");
    assert_eq!(live, whole, "the staged line equals one release of the same cuts");
}

#[test]
fn a_capped_start_keeps_its_length_when_the_lift_slows() {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::GPen);
    brush.diameter = 40.;
    brush.stabilization.strength = 0.;
    brush.taper = BrushTaper { mode: TaperMode::Auto, ..BrushTaper::default() };
    let ctx = layer_core::OrderedStrokeContext::for_view(false, 1., 1.);
    let mut points: Vec<_> = (0..24_000u32)
        .map(|i| crate::test_support::point(20. + 0.01 * i as f32, 64., if i % 2 == 0 { 1. } else { 0.6 }, i))
        .collect();
    let hold_from = points.len() as u32;
    let last = *points.last().unwrap();
    points.extend((1..=75u32).map(|i| StrokePoint { elapsed_micros: last.elapsed_micros + i * 4_000, ..last }));
    let Staged { live, whole, before_hold, capped, .. } = staged_and_whole(&brush, ctx, &points, 64, hold_from);
    assert!(capped, "the held window caps");
    assert!(before_hold > 0, "the start is saved while the line is fast");
    assert_eq!(live.len(), whole.len());
    assert!(live == whole, "the saved start does not change when the lift slows");
}

fn permanent_fine_marker_130() -> BrushSnapshot {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::Monoline);
    brush.diameter = 8.0;
    brush.flow = 0.98;
    brush.hardness = 0.96;
    brush.spacing = 0.18;
    brush.stabilization.strength = 0.0;
    brush.rendering.blend_mode = layer_core::BrushBlendMode::Multiply;
    brush.taper = BrushTaper { mode: TaperMode::Auto, ..BrushTaper::default() };
    let contact = brush.contact.as_mut().unwrap();
    contact.edge_roughness = 0.01;
    contact.edge_scale = 0.7;
    contact.fibers = 10.0;
    contact.fiber_strength = 0.0;
    contact.pooling = 0.01;
    contact.pressure_gain = 0.65;
    brush.mappings = std::sync::Arc::from([
        layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.0,
            output_bias: 1.0,
            curve: layer_core::BrushCurve::LINEAR,
        },
        layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Flow,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.1,
            output_bias: 0.95,
            curve: layer_core::BrushCurve::LINEAR,
        },
        layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Speed,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 85.0,
            output_scale: -0.16,
            output_bias: 1.16,
            curve: layer_core::BrushCurve::LINEAR,
        },
    ]);
    brush
}

fn fine_dagger_airbrush_138() -> BrushSnapshot {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::GPen);
    brush.diameter = 62.0;
    brush.hardness = 0.23;
    brush.flow = 0.91;
    brush.opacity = 0.96;
    brush.spacing = 0.1;
    brush.stabilization.strength = 0.0;
    brush.taper = BrushTaper { mode: TaperMode::Auto, ..BrushTaper::default() };
    let contact = brush.contact.as_mut().unwrap();
    contact.edge_roughness = 0.0;
    contact.fiber_strength = 0.0;
    contact.pooling = 0.0;
    contact.pressure_gain = 1.0;
    brush.mappings = std::sync::Arc::from([
        layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.965,
            output_bias: 0.035,
            curve: layer_core::BrushCurve::LINEAR,
        },
        layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Flow,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.6,
            output_bias: 0.4,
            curve: layer_core::BrushCurve::LINEAR,
        },
        layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Speed,
            target: layer_core::BrushTarget::Flow,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 110.0,
            input_max: 600.0,
            output_scale: -0.32,
            output_bias: 1.0,
            curve: layer_core::BrushCurve::LINEAR,
        },
        layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Speed,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 110.0,
            input_max: 600.0,
            output_scale: -0.42,
            output_bias: 1.0,
            curve: layer_core::BrushCurve::LINEAR,
        },
    ]);
    brush
}

fn blotty_ink_139() -> BrushSnapshot {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::BlottyInk);
    brush.diameter = 54.0;
    brush.aspect = 1.0;
    brush.hardness = 0.93;
    brush.flow = 1.0;
    brush.opacity = 1.0;
    brush.spacing = 0.1;
    brush.shape.size_jitter = 0.1;
    brush.stabilization.strength = 0.0;
    brush.taper = BrushTaper { mode: TaperMode::Auto, ..BrushTaper::default() };
    let contact = brush.contact.as_mut().unwrap();
    contact.edge_roughness = 1.0;
    contact.edge_scale = 8.91;
    contact.edge_relative = 0.165;
    contact.pooling = 1.0;
    contact.paper = 0.0;
    contact.fiber_strength = 0.0;
    contact.depletion = 0.0;
    brush.mappings = std::sync::Arc::from([
        layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.94,
            output_bias: 0.06,
            curve: layer_core::BrushCurve::LINEAR,
        },
        layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Speed,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 125.0,
            input_max: 680.0,
            output_scale: -0.35,
            output_bias: 1.0,
            curve: layer_core::BrushCurve::LINEAR,
        },
        layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::TiltMagnitude,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.2,
            input_max: 1.0,
            output_scale: 0.52,
            output_bias: 1.0,
            curve: layer_core::BrushCurve::LINEAR,
        },
        layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::TiltMagnitude,
            target: layer_core::BrushTarget::Aspect,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.2,
            input_max: 1.0,
            output_scale: 0.42,
            output_bias: 1.0,
            curve: layer_core::BrushCurve::LINEAR,
        },
        layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::StrokeDistance,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 720.0,
            output_scale: -0.33,
            output_bias: 1.0,
            curve: layer_core::BrushCurve::LINEAR,
        },
    ]);
    brush
}

fn width_at_x(dabs: &[Dab], x: f32) -> f32 {
    let pair = dabs
        .windows(2)
        .find(|pair| pair[0].center.x <= x && x <= pair[1].center.x)
        .unwrap_or_else(|| panic!("no span covering x={x}"));
    let span = pair[1].center.x - pair[0].center.x;
    let t = if span > f32::EPSILON { (x - pair[0].center.x) / span } else { 0.0 };
    width(&pair[0]) + (width(&pair[1]) - width(&pair[0])) * t
}

#[test]
fn extra_diameter_mapping_matches_single_mapping_end_shape_at_equal_speed() {
    let single_base = pen(BrushTaper::default());
    let mut speed_base = single_base.clone();
    let mut mappings = speed_base.mappings.to_vec();
    mappings.push(layer_core::BrushMapping {
        sensor: layer_core::BrushSensor::Speed,
        target: layer_core::BrushTarget::Diameter,
        combine: layer_core::BrushCombine::Multiply,
        input_min: 110.0,
        input_max: 600.0,
        output_scale: -0.42,
        output_bias: 1.0,
        curve: layer_core::BrushCurve::LINEAR,
    });
    speed_base.mappings = mappings.into();
    assert!(can_taper(&speed_base));

    let mut tilt_base = single_base.clone();
    let mut tilt_mappings = tilt_base.mappings.to_vec();
    tilt_mappings.push(layer_core::BrushMapping {
        sensor: layer_core::BrushSensor::TiltMagnitude,
        target: layer_core::BrushTarget::Diameter,
        combine: layer_core::BrushCombine::Multiply,
        input_min: 0.0,
        input_max: 1.0,
        output_scale: -0.35,
        output_bias: 1.0,
        curve: layer_core::BrushCurve::LINEAR,
    });
    tilt_base.mappings = tilt_mappings.into();
    assert!(can_taper(&tilt_base));

    let auto = BrushSnapshot { taper: BrushTaper { mode: TaperMode::Auto, ..BrushTaper::default() }, ..speed_base.clone() }.taper_for_input(false);
    let constant_speed = |dt_us: u32, tilt: [f32; 2]| -> Vec<StrokePoint> {
        (0..=300u32)
            .map(|i| StrokePoint { tilt, ..crate::test_support::point(i as f32 * 2.0, 0.0, 1.0, i * dt_us) })
            .collect()
    };
    let fast_points = constant_speed(4_000, [0.0, 0.0]);
    let slow_points = constant_speed(25_000, [0.0, 0.0]);
    let tilted_points = constant_speed(4_000, [0.6, 0.0]);

    for chosen in [auto, taper(TaperMode::Fixed, [3., 3.]), taper(TaperMode::Proportional, [0.25, 0.25])] {
        let mut single = single_base.clone();
        single.taper = chosen;
        let mut multi = speed_base.clone();
        multi.taper = chosen;
        assert!(tapers(&multi), "{:?}", chosen.mode);
        let s_dabs = draw(&single, fast_points.clone());
        let m_dabs = draw(&multi, fast_points.clone());
        let s_mid = width_at_x(&s_dabs, 300.0);
        let m_mid = width_at_x(&m_dabs, 300.0);
        assert!(m_mid < 0.8 * s_mid, "{:?}: speed mapping must thin body ({m_mid} vs {s_mid})", chosen.mode);
        assert!(width(m_dabs.first().unwrap()) < 0.15 * m_mid, "{:?}: start tapers", chosen.mode);
        assert!(width(m_dabs.last().unwrap()) < 0.15 * m_mid, "{:?}: end tapers", chosen.mode);
        for step in 60..120 {
            let x = step as f32 * 5.0;
            let sn = width_at_x(&s_dabs, x) / s_mid;
            let mn = width_at_x(&m_dabs, x) / m_mid;
            assert!((sn - mn).abs() <= 0.01, "{:?} speed end at x={x}: normalized width {mn} vs {sn}", chosen.mode);
        }
        let m_slow = draw(&multi, slow_points.clone());
        assert!(width_at_x(&m_slow, 300.0) > m_mid * 1.25, "{:?}: slower stroke stays wider", chosen.mode);

        let mut tilted = tilt_base.clone();
        tilted.taper = chosen;
        let t_dabs = draw(&tilted, tilted_points.clone());
        let t_mid = width_at_x(&t_dabs, 300.0);
        assert!((t_mid / s_mid - 0.79).abs() < 0.02, "{:?}: constant tilt scales body", chosen.mode);
        for step in 1..120 {
            let x = step as f32 * 5.0;
            let sn = width_at_x(&s_dabs, x) / s_mid;
            let tn = width_at_x(&t_dabs, x) / t_mid;
            assert!((sn - tn).abs() <= 0.01, "{:?} constant tilt at x={x}: normalized width {tn} vs {sn}", chosen.mode);
        }
    }
}

#[test]
fn incompatible_extra_diameter_and_blend_modes_still_refuse_taper() {
    let base = pen(taper(TaperMode::Fixed, [3., 3.]));

    let mut two_pressure = base.clone();
    let mut mappings = two_pressure.mappings.to_vec();
    mappings.push(mappings[0]);
    two_pressure.mappings = mappings.into();
    assert!(!can_taper(&two_pressure) && !tapers(&two_pressure));

    for bad_combine in [layer_core::BrushCombine::Replace, layer_core::BrushCombine::Add] {
        let mut bad = base.clone();
        let mut mappings = bad.mappings.to_vec();
        mappings.push(layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Speed,
            target: layer_core::BrushTarget::Diameter,
            combine: bad_combine,
            input_min: 0.0,
            input_max: 500.0,
            output_scale: 0.5,
            output_bias: 1.0,
            curve: layer_core::BrushCurve::LINEAR,
        });
        bad.mappings = mappings.into();
        assert!(!can_taper(&bad) && !tapers(&bad), "{bad_combine:?}");
    }

    for (combine, bias) in [
        (layer_core::BrushCombine::Multiply, 0.0),
        (layer_core::BrushCombine::Multiply, -1.0),
        (layer_core::BrushCombine::Add, 1.0),
    ] {
        let mut flat_bad = base.clone();
        let mut mappings = flat_bad.mappings.to_vec();
        mappings[0].output_scale = 0.0;
        mappings[0].output_bias = bias;
        mappings[0].combine = combine;
        flat_bad.mappings = mappings.into();
        assert!(!can_taper(&flat_bad) && !tapers(&flat_bad), "{combine:?} bias={bias}");
    }

    for mode in [layer_core::BrushBlendMode::Behind, layer_core::BrushBlendMode::Overlay] {
        let mut blended = base.clone();
        blended.rendering.blend_mode = mode;
        assert!(!can_taper(&blended) && !tapers(&blended), "{mode:?}");
    }

    let mut stamp_multiply = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    stamp_multiply.rendering.blend_mode = layer_core::BrushBlendMode::Multiply;
    stamp_multiply.taper = taper(TaperMode::Fixed, [3., 3.]);
    assert!(!can_taper(&stamp_multiply) && !tapers(&stamp_multiply));
}

#[test]
fn permanent_fine_marker_fine_dagger_and_blotty_ink_taper_as_mouse_and_finger() {
    let ctx = layer_core::OrderedStrokeContext::for_view(false, 1., 1.);
    let fast: Vec<_> = (0..=140u32)
        .map(|i| crate::test_support::point(20. + i as f32 * 5.0, 120., 0.85, i * 4_000))
        .collect();
    let mut slow_hold: Vec<_> = (0..=90u32)
        .map(|i| crate::test_support::point(20. + i as f32 * 5.0, 120., 0.85, i * 4_000))
        .collect();
    let hold_from = slow_hold.len() as u32;
    let last = *slow_hold.last().unwrap();
    slow_hold.extend((1..=45u32).map(|i| StrokePoint { elapsed_micros: last.elapsed_micros + i * 16_000, ..last }));

    for (name, brush) in [
        ("#130 Permanent Fine Marker", permanent_fine_marker_130()),
        ("#138 Fine Dagger Airbrush", fine_dagger_airbrush_138()),
        ("#139 Blotty Ink", blotty_ink_139()),
    ] {
        assert!(can_taper(&brush), "{name}: must support taper");

        let mut mouse = brush.clone();
        mouse.taper = brush.taper_for_input(false);
        assert_eq!(mouse.taper.mode, TaperMode::Auto, "{name}");
        assert!(tapers(&mouse), "{name}: must taper under mouse/finger Auto");

        let mut off = brush.clone();
        off.taper.mode = TaperMode::Off;
        let plain = draw(&off, fast.clone());
        let tapered = draw(&mouse, fast.clone());
        let mid_w = width_at_x(&tapered, 360.0);
        let start_w = width(tapered.first().unwrap());
        let end_w = width(tapered.last().unwrap());
        assert!(start_w < 0.35 * mid_w && start_w < 0.5 * width(plain.first().unwrap()), "{name}: start={start_w}, mid={mid_w}");
        assert!(end_w < 0.35 * mid_w && end_w < 0.5 * width(plain.last().unwrap()), "{name}: end={end_w}, mid={mid_w}");

        let fast_staged = staged_and_whole(&mouse, ctx, &fast, 4, 0);
        assert_eq!(fast_staged.live, fast_staged.whole, "{name}: fast staged matches replay");

        let hold_staged = staged_and_whole(&mouse, ctx, &slow_hold, 4, hold_from);
        assert_eq!(hold_staged.live, hold_staged.whole, "{name}: hold staged matches replay");
        let hold_end = width(hold_staged.live.last().unwrap());
        assert!(hold_end > end_w * 2.0, "{name}: slow lift stays blunter than fast flick ({hold_end} vs {end_w})");

        let mut stylus = brush.clone();
        stylus.taper = brush.taper_for_input(true);
        assert_eq!(stylus.taper.mode, TaperMode::Off, "{name}");
        assert_eq!(draw(&stylus, fast.clone()), plain, "{name}: stylus Auto resolves to Off");
    }

    let mut blotty = blotty_ink_139();
    blotty.taper = blotty.taper_for_input(false);
    let plan = TaperPlan::new(&blotty, 1.).unwrap();
    let max_upper = tip_diameter(&blotty, blotty.mapped_target_range(layer_core::BrushTarget::Diameter, false).1);
    assert!(max_upper > plan.full_width * 1.4, "tilted #139 widens past base full_width");
    let tilted: Vec<_> = fast.iter().map(|p| StrokePoint { tilt: [0.85, 0.0], ..*p }).collect();
    let upright_dabs = draw(&blotty, fast);
    let tilted_dabs = draw(&blotty, tilted);
    assert!(width_at_x(&tilted_dabs, 360.0) > width_at_x(&upright_dabs, 360.0) * 1.25);
    assert!(width(tilted_dabs.first().unwrap()) < 0.35 * width_at_x(&tilted_dabs, 360.0));
}

#[test]
fn thinned_preview_preserves_extra_diameter_scaling_and_random_diameter_skips_thinning() {
    let mut dagger = fine_dagger_airbrush_138();
    dagger.taper = dagger.taper_for_input(false);
    let mut points = Vec::new();
    let mut x = 20.0_f32;
    let mut t = 0u32;
    for i in 0..80u32 {
        let step = if i < 40 { 1.5 } else { 7.0 };
        x += step;
        t += 4_000;
        points.push(crate::test_support::point(x, 80.0, 0.9, t));
    }
    let mut generator = DabGenerator::new(RgbSpace::Srgb);
    generator.reset_for_stroke(StrokeId(71), &dagger);
    assert!(generator.begin_taper(&dagger));
    let mut held = HeldStroke::default();
    let mut fed = Vec::new();
    for (idx, &point) in points.iter().enumerate() {
        generator.append(point, &dagger, &mut fed);
        held.stage(&mut generator, fed.drain(..), idx as u32 + 1);
    }
    held.seal();
    let mut tip = generator.preview();
    let mut preview = Vec::new();
    held.present(&mut tip, &dagger, 0.5, None, 0, &mut preview);
    let mut release = held.clone();
    let mut released = Vec::new();
    release.release(&generator, &dagger, Release::All, |slice| released.extend_from_slice(slice));
    assert!(preview.len() < released.len(), "preview thins straight spans");
    for sample_x in [40.0, 80.0, 140.0, 260.0, 320.0] {
        let pw = width_at_x(&preview, sample_x);
        let rw = width_at_x(&released, sample_x);
        assert!((pw - rw).abs() <= 0.1 * rw + 1.5, "at x={sample_x}: preview {pw} vs released {rw}");
    }

    let mut random_size = pen(taper(TaperMode::Fixed, [3., 3.]));
    let mut mappings = random_size.mappings.to_vec();
    mappings.push(layer_core::BrushMapping {
        sensor: layer_core::BrushSensor::Random,
        target: layer_core::BrushTarget::Diameter,
        combine: layer_core::BrushCombine::Multiply,
        input_min: 0.0,
        input_max: 1.0,
        output_scale: 0.5,
        output_bias: 0.75,
        curve: layer_core::BrushCurve::LINEAR,
    });
    random_size.mappings = mappings.into();
    assert!(can_taper(&random_size) && tapers(&random_size));
    let straight = line(300.0, |_| 1.0);
    let mut rgen = DabGenerator::new(RgbSpace::Srgb);
    rgen.reset_for_stroke(StrokeId(72), &random_size);
    assert!(rgen.begin_taper(&random_size));
    let mut rheld = HeldStroke::default();
    let mut staged_xs = Vec::new();
    for (idx, &point) in straight.iter().enumerate() {
        rgen.append(point, &random_size, &mut fed);
        staged_xs.extend(fed.iter().map(|dab| dab.center.x));
        rheld.stage(&mut rgen, fed.drain(..), idx as u32 + 1);
    }
    rheld.seal();
    let mut rtip = rgen.preview();
    let mut rprev = Vec::new();
    rheld.present(&mut rtip, &random_size, 0.25, None, 0, &mut rprev);
    let mut rrel = Vec::new();
    rheld.release(&rgen, &random_size, Release::All, |slice| rrel.extend_from_slice(slice));
    for x in staged_xs.iter().copied().filter(|&x| x <= 54.0 || x >= 246.0) {
        assert!(rprev.iter().any(|dab| (dab.center.x - x).abs() < 1e-3), "Random Diameter must keep taper-zone contact at x={x}");
    }
    assert_eq!(landing_preview(&random_size, &rrel, 0.25), rrel, "Random Diameter skips landing_preview thinning");
}

#[test]
fn pool_reach_and_lift_speed_use_the_drawn_diameter_below_one_pixel() {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WetInk);
    brush.taper = BrushTaper { mode: TaperMode::Off, ..BrushTaper::default() };
    brush.diameter = 4.;
    let plan = TaperPlan::new(&brush, 0.125).unwrap();
    let drawn = layer_core::OrderedStrokeContext::apply_diameter_scale(brush.resolved_diameter(), 0.125);
    assert!(drawn < 1.);
    assert_eq!(plan.pool_reach(), 1.4 * drawn);
}

#[test]
fn a_dense_pooled_hold_releases_what_leaves_the_held_window() {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WetInk);
    brush.diameter = 64.;
    brush.taper = BrushTaper { mode: TaperMode::Off, ..BrushTaper::default() };
    brush.stabilization.strength = 0.;
    brush.stabilization.pressure_smoothing = 0.;
    let ctx = layer_core::OrderedStrokeContext::for_view(false, 1., 1.);
    let mut points = vec![crate::test_support::point(20., 64., 1., 0)];
    let (mut x, mut t) = (20f32, 0u32);
    for _ in 0..10_000 {
        x += 0.004;
        t += 4_000;
        points.push(crate::test_support::point(x, 64., 0.25, t));
        t += 16_000;
        points.push(crate::test_support::point(x, 64., 1., t));
    }
    let Staged { live, whole, capped, retained, .. } = staged_and_whole(&brush, ctx, &points, 64, 0);
    assert!(capped);
    assert!(retained <= 16_384 + 64, "{retained} records stay held");
    assert_eq!(live, whole, "the staged line equals one release of the same cuts");
}

#[test]
fn each_rest_is_one_pool_stop() {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WetInk);
    brush.stabilization.strength = 0.;
    brush.taper = BrushTaper { mode: TaperMode::Auto, ..BrushTaper::default() };
    let mut generator = DabGenerator::new(RgbSpace::Srgb);
    generator.reset_for_stroke(StrokeId(43), &brush);
    generator.begin_taper(&brush);
    let mut dabs = Vec::new();
    let (mut x, mut t) = (20f32, 0u32);
    for _ in 0..3 {
        for _ in 0..20 {
            generator.append(crate::test_support::point(x, 64., 1., t), &brush, &mut dabs);
            x += 6.;
            t += 8_000;
        }
        for _ in 0..40 {
            generator.append(crate::test_support::point(x, 64., 1., t), &brush, &mut dabs);
            t += 16_000;
        }
    }
    generator.flush_contact(&brush, &mut dabs);
    let plan = generator.taper.unwrap();
    let held = HeldStroke::holding(&plan, std::mem::take(&mut generator.records), &dabs);
    assert_eq!(held.stops().len(), 3, "{:?}", held.stops());
}

#[test]
fn a_released_rest_is_not_found_again_in_the_moving_records_after_it() {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WetInk);
    brush.diameter = 40.;
    brush.taper = BrushTaper { mode: TaperMode::Off, ..BrushTaper::default() };
    brush.stabilization.strength = 0.;
    brush.stabilization.pressure_smoothing = 0.;
    let ctx = layer_core::OrderedStrokeContext::for_view(false, 1., 1.);
    let points: Vec<_> = [(0., 0), (20., 4), (40., 8), (40., 308), (60., 312), (80., 316), (100., 320), (120., 324)]
        .map(|(x, ms)| crate::test_support::point(20. + x, 64., 1., ms * 1_000))
        .to_vec();
    for breakup in [0., 0.6] {
        let mut brush = brush.clone();
        brush.contact.as_mut().unwrap().breakup = breakup;
        let start = |generator: &mut DabGenerator| {
            generator.reset_for_stroke_with_context(StrokeId(44), &brush, ctx);
            generator.begin_taper(&brush);
        };
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        start(&mut generator);
        let (mut held, mut live, mut fed, mut preview) = (HeldStroke::default(), Vec::new(), Vec::new(), Vec::new());
        for (index, &point) in points.iter().enumerate() {
            let end = index as u32 + 1;
            if end == points.len() as u32 {
                generator.append_end(point, &brush, &mut fed);
            } else {
                generator.append_committed(point, &brush, &mut fed);
            }
            held.stage(&mut generator, fed.drain(..), end);
            held.seal();
            held.release(&generator, &brush, Release::Settled, |slice| live.extend_from_slice(slice));
            if point.position.x == 120. {
                let mut tip = generator.clone();
                held.present(&mut tip, &brush, 1., None, 0, &mut preview);
            }
        }
        generator.finish(&brush, &mut fed);
        held.stage(&mut generator, fed.drain(..), points.len() as u32);
        held.seal();
        held.release(&generator, &brush, Release::All, |slice| live.extend_from_slice(slice));

        let mut replay = DabGenerator::new(RgbSpace::Srgb);
        start(&mut replay);
        let mut whole = Vec::new();
        let mut once = crate::live_edit::stage_tapered_stroke(&points, held.cuts(), true, &brush, &mut replay, None).unwrap();
        once.release(&replay, &brush, Release::All, |slice| whole.extend_from_slice(slice));
        assert_eq!(live, whole, "breakup {breakup}: the staged line equals one release of the same cuts");
        assert_eq!(held.cuts(), once.cuts(), "breakup {breakup}: both keep the same batches");
        assert!(!preview.is_empty(), "breakup {breakup}");
        for dab in &preview {
            assert!(whole.iter().any(|saved| saved.center == dab.center), "breakup {breakup}: preview dab at {:?} is not in the line", dab.center);
        }
    }
}

#[test]
fn a_held_press_keeps_pressure_out_of_ink_breakup() {
    let mut wet = layer_core::default_brush(DefaultBrushPreset::WetInk);
    wet.diameter = 38.;
    wet.stabilization.strength = 0.;
    wet.stabilization.pressure_smoothing = 0.;
    let contact = wet.contact.as_mut().unwrap();
    (contact.pooling, contact.breakup, contact.breakup_speed) = (1., 0.2, 8.);
    let mut flow_only = wet.clone();
    flow_only.mappings = vec![layer_core::BrushMapping { target: layer_core::BrushTarget::Flow, ..layer_core::BrushMapping::pressure_size() }].into();
    let auto = BrushTaper { mode: TaperMode::Auto, ..BrushTaper::default() };
    for (label, brush) in [("off", wet.clone()), ("auto", BrushSnapshot { taper: auto, ..wet.clone() }), ("flow only", flow_only)] {
        let at = |x: f32, t: u32| crate::test_support::point(x, 64.5, 1., t);
        let rest = draw(&brush, vec![at(64.5, 0), at(64.5, 300_000), at(68.5, 304_000)]);
        let held = rest.iter().filter(|dab| dab.center.x == 64.5).count();
        assert!(held >= 2, "{label}: the hold adds a dab ({held})");
        for dab in &rest {
            assert!(dab.material[1] < 0.05 && dab.material[2] < 0.05, "{label}: no breakup at rest: {:?}", dab.material);
        }

        let mut travel: Vec<_> = (0..=40u32).map(|i| at(20. + 8. * i as f32, i * 4_000)).collect();
        let mut probe = DabGenerator::new(RgbSpace::Srgb);
        probe.reset_for_stroke(StrokeId(31), &brush);
        probe.begin_taper(&brush);
        let mut sink = Vec::new();
        for &point in &travel {
            probe.append(point, &brush, &mut sink);
        }
        let level = probe.breakup.as_ref().unwrap().response.level;
        assert!(level > 0.1, "{label}: fast travel breaks up ({level})");
        travel.push(at(340., 460_000));
        travel.push(at(344., 464_000));
        let dabs = draw(&brush, travel);
        let index = dabs.iter().rposition(|dab| dab.center.x == 340.).unwrap();
        let expected = level * (-0.3f32 / 0.12).exp();
        assert!((dabs[index].material[1] - expected).abs() < 1e-3, "{label}: held breakup {} refills to {expected}", dabs[index].material[1]);
        assert_eq!(dabs[index + 1].material[2], dabs[index].material[1], "{label}: the next span starts from the held breakup");
    }
}

#[test]
fn a_preview_link_after_a_held_press_keeps_the_heading_and_drawn_distance() {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WetInk);
    brush.diameter = 38.;
    brush.stabilization.strength = 0.;
    brush.stabilization.pressure_smoothing = 0.;
    brush.taper = BrushTaper { mode: TaperMode::Off, ..BrushTaper::default() };
    brush.options = Some(std::sync::Arc::new(layer_core::BrushOptions { screen_size: true, ..Default::default() }));
    let contact = brush.contact.as_mut().unwrap();
    (contact.pooling, contact.breakup, contact.breakup_speed) = (1., 0.2, 8.);
    let ctx = layer_core::OrderedStrokeContext::for_view(true, 4., 1.);
    let drawn = layer_core::OrderedStrokeContext::apply_diameter_scale(brush.resolved_diameter(), ctx.diameter_scale(&brush));
    assert_eq!(drawn, brush.resolved_diameter() / 4.);
    let mut points: Vec<_> = (0..=20u32).map(|i| crate::test_support::point(20. + 3. * i as f32, 64., 0.25, i * 4_000)).collect();
    points.push(crate::test_support::point(80., 64., 1., 380_000));
    let mut generator = DabGenerator::new(RgbSpace::Srgb);
    generator.reset_for_stroke_with_context(StrokeId(57), &brush, ctx);
    assert!(generator.begin_taper(&brush));
    let (mut held, mut fed) = (HeldStroke::default(), Vec::new());
    for (index, &point) in points.iter().enumerate() {
        generator.append_committed(point, &brush, &mut fed);
        held.stage(&mut generator, fed.drain(..), index as u32 + 1);
    }
    held.seal();
    let press = generator.last_contact.unwrap();
    assert_eq!(press.center.x, 80.);
    assert_eq!(press.motion, [0.; 2], "the press is a zero-motion contact");
    let ahead = Point { x: 92., y: press.center.y };
    let mut tip = generator.preview();
    let mut preview = Vec::new();
    tip.reach_endpoint(ahead, 0, true, &brush, &mut preview);
    assert_eq!(preview.len(), 1);
    let direct = preview[0];
    held.present(&mut tip, &brush, 1., None, 0, &mut preview);
    let linked = *preview.last().unwrap();
    assert_eq!(linked.center, ahead);
    for (label, dab) in [("direct", direct), ("presented", linked)] {
        assert_eq!([dab.previous_contact[1], dab.previous_contact[3]], [1., 0.], "{label}: the link keeps the heading into the press");
        let advance = dab.contact[2] - dab.previous_contact[2];
        assert!((advance - 12. / drawn).abs() < 1e-3, "{label}: the link advances 12 px at the drawn diameter ({advance})");
    }
}

fn pooled_wet_ink(breakup: f32) -> BrushSnapshot {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WetInk);
    brush.diameter = 64.;
    brush.taper = BrushTaper { mode: TaperMode::Off, ..BrushTaper::default() };
    brush.stabilization.strength = 0.;
    brush.stabilization.pressure_smoothing = 0.;
    let contact = brush.contact.as_mut().unwrap();
    (contact.pooling, contact.breakup) = (1., breakup);
    brush.mappings = brush.mappings.iter().copied().filter(|m| m.sensor == layer_core::BrushSensor::Pressure).collect();
    brush
}

fn preview_and_staged(brush: &BrushSnapshot, generator: &DabGenerator, held: &HeldStroke, tail: &[StrokePoint], end: u32) -> (Vec<Dab>, Vec<Dab>) {
    let mut tip = generator.preview();
    let mut output = Vec::new();
    for &point in tail {
        tip.append(point, brush, &mut output);
    }
    tip.flush_contact(brush, &mut output);
    let (mut last, mut staged, mut released) = (tip.clone(), held.clone(), Vec::new());
    staged.stage(&mut last, output.iter().copied(), end);
    staged.seal();
    staged.release(&last, brush, Release::All, |slice| released.extend_from_slice(slice));
    held.present(&mut tip, brush, 1., None, 0, &mut output);
    (output, released)
}

#[test]
fn a_preview_of_a_pending_rest_flares_the_approach_that_staging_flares() {
    let tail = [(32.5, 0), (64.5, 4_000), (64.5, 44_000)].map(|(x, t)| crate::test_support::point(x, 64.5, 1., t));
    let drawn = |brush: &BrushSnapshot| {
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(61), brush);
        let pooled = generator.begin_taper(brush);
        let (preview, staged) = preview_and_staged(brush, &generator, &HeldStroke::default(), &tail, 3);
        let mut replay = DabGenerator::new(RgbSpace::Srgb);
        replay.reset_for_stroke(StrokeId(61), brush);
        replay.begin_taper(brush);
        let mut whole = Vec::new();
        crate::live_edit::stage_tapered_stroke(&tail, &[], true, brush, &mut replay, None)
            .unwrap()
            .release(&replay, brush, Release::All, |slice| whole.extend_from_slice(slice));
        (pooled, preview, staged, whole)
    };
    let speed_size = |combine, output_bias| layer_core::BrushMapping {
        sensor: layer_core::BrushSensor::Speed,
        target: layer_core::BrushTarget::Diameter,
        combine,
        input_min: 0.,
        input_max: 500.,
        output_scale: 0.,
        output_bias,
        curve: layer_core::BrushCurve::LINEAR,
    };
    for breakup in [0., 0.6] {
        let brush = pooled_wet_ink(breakup);
        let original = drawn(&brush);
        let (pooled, preview, staged, _) = &original;
        assert!(pooled);
        assert!(staged.iter().any(|dab| (dab.center.x - 48.5).abs() < 1e-3), "breakup {breakup}: the rest flares its approach");
        assert_eq!(preview, staged, "breakup {breakup}: preview flares what staging flares");
        for extra in [speed_size(layer_core::BrushCombine::Add, 0.), speed_size(layer_core::BrushCombine::Replace, 64.)] {
            let mut sized = brush.clone();
            sized.mappings = sized.mappings.iter().copied().chain([extra]).collect();
            let label = format!("breakup {breakup} with {:?} size", extra.combine);
            assert!(!can_taper(&sized), "{label}");
            assert!(drawn(&sized) == original, "{label}: the rest keeps the preview, staging and replay of the plain brush");
        }
    }
}

#[test]
fn a_preview_press_that_overfills_the_window_leaves_the_evicted_contact_unflared() {
    let brush = pooled_wet_ink(0.);
    let point = |i: u32| crate::test_support::point(20. + 0.001 * i as f32, 64., if i.is_multiple_of(2) { 1. } else { 0.25 }, i * 4_000);
    let fill = |count: u32| {
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(62), &brush);
        generator.begin_taper(&brush);
        let (mut held, mut fed) = (HeldStroke::default(), Vec::new());
        for i in 0..count {
            generator.append(point(i), &brush, &mut fed);
            held.stage(&mut generator, fed.drain(..), i + 1);
            if held.capped() {
                return (generator, held, i);
            }
        }
        (generator, held, count)
    };
    let (_, _, full) = fill(40_000);
    let (generator, mut held, staged) = fill(full);
    assert!(!held.capped() && staged == full);
    held.seal();
    let last = point(full - 1);
    let press = crate::test_support::point(last.position.x, last.position.y, 1., last.elapsed_micros + 16_000);
    let (preview, staged) = preview_and_staged(&brush, &generator, &held, &[press], full + 1);
    assert_eq!(preview.len(), staged.len());
    assert_eq!(preview[0], staged[0], "the evicted first contact stays unflared in preview");
    assert_eq!(preview, staged);
}

#[test]
fn a_pooled_pen_redraws_a_bounded_held_area_each_frame() {
    let area = |dab: &Dab| {
        let bounds = dab.bounds();
        (bounds.max.x - bounds.min.x) * (bounds.max.y - bounds.min.y)
    };
    for diameter in [1024., 256.] {
        let mut brush = pooled_wet_ink(0.);
        brush.diameter = diameter;
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(65), &brush);
        assert!(generator.begin_taper(&brush));
        let (mut held, mut fed, mut worst) = (HeldStroke::default(), Vec::new(), 0f32);
        for i in 0..1_440u32 {
            let angle = i.min(1_200) as f32 / 1_200.;
            let point = crate::test_support::point(2_000. + 1_500. * angle.cos(), 1_400. + 900. * angle.sin(), 1., i * 4_167);
            generator.append(point, &brush, &mut fed);
            held.stage(&mut generator, fed.drain(..), i + 1);
            if i % 4 == 3 {
                held.seal();
                held.release(&generator, &brush, Release::Settled, |_| {});
                let (mut tip, mut preview) = (generator.preview(), Vec::new());
                held.present(&mut tip, &brush, 1., None, 0, &mut preview);
                worst = worst.max(preview.iter().map(area).sum());
            }
        }
        assert!(worst <= 4_194_304., "{diameter} px: one frame redraws {worst} px² of held contacts");
    }
}

#[test]
fn a_rest_flares_its_approach_alike_however_long_the_line_before_it() {
    let brush = pooled_wet_ink(0.);
    let flare = |prefix: Vec<StrokePoint>| {
        let mut points = prefix;
        let t0 = points.last().map_or(0, |last| last.elapsed_micros + 8_000);
        let lead = (0..=44u32).map(|i| (100., -200. + 6. * i as f32)).chain((1..=83u32).map(|i| (100. + 6. * i as f32, 64.)));
        points.extend(lead.enumerate().map(|(i, (x, y))| crate::test_support::point(x, y, 1., t0 + 8_000 * i as u32)));
        let rest = points.last().unwrap().elapsed_micros;
        points.extend((1..=60u32).map(|i| crate::test_support::point(598., 64., 1., rest + 16_000 * i)));
        let stroke = layer_core::Stroke::new(
            StrokeId(66),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            layer_core::StrokeTool::Brush,
            brush.clone(),
            points,
        )
        .unwrap();
        let mut dabs = Vec::new();
        DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
        dabs.into_iter().filter(|dab| dab.center.y == 64. && dab.center.x >= 450.).map(|dab| (dab.center.x, dab.radii[0])).collect::<Vec<_>>()
    };
    let dense = (0..17_000u32).map(|i| crate::test_support::point(20. + 0.001 * i as f32, -600., if i % 2 == 0 { 1. } else { 0.25 }, 4_000 * i)).collect();
    let (short, long) = (flare(Vec::new()), flare(dense));
    assert!(short.len() > 3 && short.len() == long.len(), "{short:?} against {long:?}");
    assert!(short.iter().zip(&long).all(|(a, b)| (a.0 - b.0).abs() < 1e-2 && (a.1 - b.1).abs() <= 1e-3 * a.1), "{short:?} against {long:?}");
}

#[test]
fn a_wide_pooled_line_draws_its_size_at_hand_speed_and_rests_like_a_nib() {
    let size = |dab: &Dab| dab.radii[0].max(dab.radii[1]);
    for diameter in [38f32, 1024.] {
        let mut brush = pooled_wet_ink(0.);
        brush.diameter = diameter;
        let mut points: Vec<_> = (0..=400u32).map(|i| crate::test_support::point(20. + 8. * i as f32, 1_000., 1., i * 10_000)).collect();
        points.extend((1..=120u32).map(|i| crate::test_support::point(3_220., 1_000., 1., 4_000_000 + i * 8_000)));
        let stroke = layer_core::Stroke::new(
            StrokeId(67),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            layer_core::StrokeTool::Brush,
            brush.clone(),
            points,
        )
        .unwrap();
        let mut dabs = Vec::new();
        DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
        let set = size(&dabs[0]);
        let line = dabs.iter().filter(|dab| (20. + diameter..3_220. - 1.4 * diameter).contains(&dab.center.x)).map(size).fold(0f32, f32::max);
        let rest = dabs.iter().map(size).fold(0f32, f32::max);
        assert_eq!(line, set, "{diameter} px at 800 px/s draws its set size");
        let nib = diameter.min(64.) * 0.5 * layer_core::MAX_CONTACT_POOL_GROWTH;
        assert!(rest > set + 0.9 * nib && rest <= set + nib, "{diameter} px rests from {set} to {rest}, as a nib grows by {nib}");
    }
}

#[test]
fn the_stroke_bound_holds_a_fully_pooled_hard_tip() {
    let mut brush = pooled_wet_ink(0.);
    brush.hardness = 1.;
    brush.contact.as_mut().unwrap().edge_roughness = 0.;
    let mut points: Vec<_> = (0..=40u32).map(|i| crate::test_support::point(20. + 8. * i as f32, 200., 1., i * 8_000)).collect();
    points.extend((1..=200u32).map(|i| crate::test_support::point(340., 200., 1., 320_000 + i * 8_000)));
    let stroke = layer_core::Stroke::new(
        StrokeId(63),
        layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
        layer_core::StrokeTool::Brush,
        brush.clone(),
        points,
    )
    .unwrap();
    let mut dabs = Vec::new();
    DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    let edge = dabs.iter().map(|dab| dab.radii[0].max(dab.radii[1])).fold(0f32, f32::max) * 1.12;
    assert!(edge > 32. * 1.45 * 1.12, "the hold pools fully ({edge})");
    assert!(edge <= brush.conservative_radius(), "{edge} fits {}", brush.conservative_radius());
}

#[test]
fn pool_stop_lookups_end_at_the_first_later_floor() {
    let brush = pooled_wet_ink(0.);
    let (mut x, mut t, mut points) = (20f32, 0u32, Vec::new());
    for i in 0..32_768u32 {
        points.push(crate::test_support::point(x, 64., if i % 2 == 1 { 1. } else { 0.25 }, t));
        x += 0.001;
        t += 4_000;
    }
    for _ in 0..10_000 {
        points.push(crate::test_support::point(x, 64., 0.25, t));
        t += 16_000;
        points.push(crate::test_support::point(x, 64., 1., t));
        x += 0.001;
        t += 4_000;
    }
    let mut generator = DabGenerator::new(RgbSpace::Srgb);
    generator.reset_for_stroke(StrokeId(64), &brush);
    assert!(generator.begin_taper(&brush));
    let mut dabs = Vec::new();
    for point in points {
        generator.append(point, &brush, &mut dabs);
    }
    generator.flush_contact(&brush, &mut dabs);
    let plan = generator.taper.unwrap();
    let records = generator.records.clone();
    let held = HeldStroke::holding(&plan, std::mem::take(&mut generator.records), &dabs);
    let stops = held.stops();
    assert!(stops.len() >= 9_000, "{} stops", stops.len());
    assert!(stops.windows(2).all(|pair| pair[0].floor <= pair[1].floor));
    assert!(records.iter().filter(|record| record.index < stops[0].floor).count() >= 16_384);
    let reach = plan.pool_reach();
    let mut examined = 0;
    for record in &records {
        let distance = record.pose.stroke_distance;
        let ahead = &stops[stops.partition_point(|stop| stop.distance < distance)..];
        let found: Vec<_> = super::taper::in_reach(ahead.iter().inspect(|_| examined += 1), reach, distance, record.index).collect();
        if record.index % 61 == 0 {
            let rule: Vec<_> = ahead.iter().take_while(|stop| stop.distance - reach <= distance).filter(|stop| record.index >= stop.floor).take(8).collect();
            assert!(found.len() == rule.len() && found.iter().zip(&rule).all(|(a, b)| std::ptr::eq(*a, *b)), "record {}", record.index);
        }
    }
    assert!(examined <= 9 * records.len(), "{examined} stops examined for {} contacts", records.len());
}
