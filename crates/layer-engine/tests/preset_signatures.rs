use layer_core::{DefaultBrushPreset, Point, SourceTarget, Stroke, StrokeId, StrokePoint, StrokeTool, authored::PaintHandle, color::RgbSpace, default_brush};
use layer_engine::DabGenerator;
use layer_render::DabStyle;

const DAB_VALUES: usize = 32;

#[derive(Clone, Copy, Default)]
struct WeightedSum { value: f64, tolerance: f64 }

impl WeightedSum {
    fn add(&mut self, weight: f64, sample: f32) {
        let sample = f64::from(sample);
        self.value += weight * sample;
        self.tolerance += weight * f64::from(f32::EPSILON) * (2. * sample.abs()).max(4.);
    }
    fn matches(self, expected: f64) -> bool { (self.value - expected).abs() <= self.tolerance }
}

fn signature(preset: DefaultBrushPreset) -> (usize, Vec<WeightedSum>) {
    let brush = default_brush(preset);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let points = [(40., 42., 0.25, 0), (40., 42., 0.8, 0), (68., 65., 0.5, 8000),
        (120., 90., 1., 16000), (120., 90., 0.9, 75000), (38., 42., 0.2, 90000)]
        .map(|(x,y,pressure,elapsed_micros)| StrokePoint {
            position: Point { x, y }, pressure, elapsed_micros, tilt: [0.55, -0.3], twist: 0.42,
        });
    let stroke = Stroke::new(StrokeId(920), SourceTarget::Paint(PaintHandle::from_index(1)), StrokeTool::Brush, brush, points.to_vec()).unwrap();
    let mut dabs = Vec::new();
    DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    let mut sums = [style.diameter, style.spacing, style.opacity, style.follow_direction, style.rendering.accumulation as u8 as f32,
        style.is_stamp() as u8 as f32, style.stamp_wet_mix() as u8 as f32].map(|sample| {
            let mut sum = WeightedSum::default();
            sum.add(1., sample);
            sum
        }).to_vec();
    let mut dab_sums = [WeightedSum::default(); DAB_VALUES];
    for (index, dab) in dabs.iter().enumerate() {
        let weight = 1. + (index as f64 * 0.618_033_988_749_895).fract();
        let parts: [&[f32]; 10] = [&[dab.center.x, dab.center.y, dab.flow, dab.hardness], &dab.radii, &dab.rotation, &dab.motion,
            &dab.color_rgba_linear, &dab.texture_sign, &dab.material, &dab.previous, &dab.contact, &dab.previous_contact];
        let samples = parts.concat();
        assert_eq!(samples.len(), DAB_VALUES);
        for (sum, sample) in dab_sums.iter_mut().zip(samples) { sum.add(weight, sample); }
    }
    sums.extend(dab_sums);
    (dabs.len(), sums)
}

fn unchanged(preset: DefaultBrushPreset, count: usize, sums: &[WeightedSum], line: &str) -> bool {
    let mut fields = line.split(' ');
    fields.next() == Some(&format!("{preset:?}")) && fields.next() == Some(&count.to_string())
        && fields.clone().count() == sums.len()
        && fields.zip(sums).all(|(expected, sum)| sum.matches(expected.parse().unwrap()))
}

#[test]
fn stock_presets_keep_their_dabs() {
    let expected = include_str!("fixtures/preset-dabs.txt").lines().collect::<Vec<_>>();
    let changed = DefaultBrushPreset::ALL.into_iter().enumerate().filter_map(|(index, preset)| {
        let (count, sums) = signature(preset);
        (!unchanged(preset, count, &sums, expected.get(index).unwrap_or(&""))).then(|| {
            let sums = sums.iter().map(|sum| format!("{:e}", format!("{:.9e}", sum.value).parse::<f64>().unwrap())).collect::<Vec<_>>();
            format!("{preset:?} {count} {}", sums.join(" "))
        })
    }).collect::<Vec<_>>();
    assert!(changed.is_empty(), "stock presets draw different dabs; if intended, use these lines in tests/fixtures/preset-dabs.txt:\n{}", changed.join("\n"));
    assert_eq!(expected.len(), DefaultBrushPreset::ALL.len());
}
