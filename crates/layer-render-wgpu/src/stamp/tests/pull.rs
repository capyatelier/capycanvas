use super::*;
use layer_core::{StrokePoint, authored::PaintBase};

const EXTENT: [u32; 2] = [900, 300];
const DIAMETER: f32 = 200.0;

fn pulled_over_wet_color(preset: DefaultBrushPreset, paint: [f32; 4]) -> Vec<[f32; 4]> {
    let mut doc = paint_document(EXTENT, "pull");
    paint_mut(&mut doc).base = Some(PaintBase::new(layer_core::color::source::rgba8_source(EXTENT, |_, _| [196, 84, 52, 255]).into()));
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), EXTENT) });
    let (target, mut brush) = (target(&doc), stamp_brush(preset));
    brush.color_rgba_linear = paint;
    brush.diameter = DIAMETER;
    brush.stabilization.strength = 0.0;
    let points: Vec<_> = (0..=80).map(|i| StrokePoint {
        position: Point { x: 90.0 + 9.0 * i as f32, y: 150.0 }, pressure: 0.7, tilt: [0.0; 2], twist: 0.0, elapsed_micros: i * 9_000,
    }).collect();
    let stroke = layer_core::Stroke::new(StrokeId(1), target, StrokeTool::Brush, brush.clone(), points).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, DocumentColor::default().space, &mut dabs);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let batch = make_batch(target, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, EXTENT);
    submit_settled(&mut r, FramePacket { dabs: &dabs, dab_batches: &[batch], ..packet(doc.scene(), EXTENT) });
    canonical_pixels(&mut r)
}

fn cuts_across_the_pull(pixels: &[[f32; 4]]) -> f32 {
    let along: Vec<f32> = (250..650).map(|x| (120..180).map(|y| pixel_at(pixels, EXTENT[0], x, y)[2]).sum::<f32>() / 60.0).collect();
    let ripple: Vec<f32> = (12..along.len() - 12).map(|i| along[i] - along[i - 12..=i + 12].iter().sum::<f32>() / 25.0).collect();
    (ripple.iter().map(|v| v * v).sum::<f32>() / ripple.len() as f32).sqrt()
}

#[test]
fn the_painting_knife_pulls_wet_color_without_regular_cuts() {
    let cuts = cuts_across_the_pull(&pulled_over_wet_color(DefaultBrushPreset::PaintingKnife, [0.42, 0.55, 0.61, 1.0]));
    assert!(cuts < 0.004, "the color steps {cuts} from stamp to stamp");
}
