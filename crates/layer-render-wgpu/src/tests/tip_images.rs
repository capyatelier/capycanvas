use super::brush_blending::Canvas;
use super::*;
use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
use layer_core::recipe::{Engine, Reading, Shape, compile, read};
use layer_core::{BlendSpace, BrushSnapshot, Stroke, StrokeId, StrokePoint, StrokeTool};
use serde_json::json;

const SIDE: usize = 64;
const EXTENT: [u32; 2] = [2048, 128];

fn brush(engine: Engine) -> BrushSnapshot {
    let mut settings = json!({"size": SIDE, "spacing": if engine.tip_images() > 1 { 1.5 } else { 0.1 }});
    if engine == Engine::Blend { settings["pull"] = json!(0.9); }
    let images: Vec<_> = (0..engine.tip_images()).map(|i| json!({"id": format!("i{i}"), "image": format!("{i:064x}")})).collect();
    let mut recipe = json!({"format": "capy.brush", "version": 1, "id": "0".repeat(32), "name": "A", "tool": "brush", "parts": [{
        "id": "main", "engine": engine.id(), "settings": settings, "tip": {"shape": "images", "images": images}}]});
    if engine == Engine::Procreate { recipe["source"] = json!({"app": "procreate", "importer": "1", "values": {}}); }
    let Reading::Recipe(recipe) = read(recipe.to_string().as_bytes()) else { panic!("{:?}", read(recipe.to_string().as_bytes())) };
    compile(&recipe, &|_, name| Some(name.into())).unwrap().brush
}

fn canvas(brush: &BrushSnapshot) -> Canvas {
    let mut canvas = Canvas::at(DocumentColor { depth: SampleDepth::F32, ..Default::default() }, BlendSpace::Linear, None, EXTENT);
    for (i, id) in brush.tip.assets().iter().enumerate() {
        let bytes: Vec<u8> = (0..SIDE * SIDE).map(|at| if at / SIDE / 4 == i { 255 } else { 0 }).collect();
        let image = HostImage { width: SIDE as u32, height: SIDE as u32, stride: SIDE as u32, format: PixelFormat::R8Unorm, bytes: &bytes };
        canvas.r.prepare_asset(id, image).unwrap();
    }
    canvas
}

fn dabs(brush: &BrushSnapshot, length: f32) -> Vec<Dab> {
    let points: Vec<_> = (0..=200).map(|i| StrokePoint {
        position: Point { x: 40. + length * i as f32 / 200., y: 64. }, pressure: 1., tilt: [0.; 2], twist: 0., elapsed_micros: i * 4_000,
    }).collect();
    let target = SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1));
    let stroke = Stroke::new(StrokeId(9), target, StrokeTool::Brush, brush.clone(), points).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    dabs
}

#[test]
fn every_brush_type_prints_the_image_it_picks() {
    let width = EXTENT[0] as usize;
    for engine in Engine::ALL.iter().copied().filter(|engine| engine.shapes().contains(&Shape::Images)) {
        let brush = brush(engine);
        let mut canvas = canvas(&brush);
        if engine.tip_images() == 1 {
            for (x, color) in [(-936., [0.8, 0.05, 0.03, 1.]), (1064., [0.03, 0.12, 0.8, 1.])] {
                let edge = Dab { radii: [1000.; 2], ..test_dab([x, 64.], color, 1.) };
                canvas.paint(canvas.base, test_style(BrushExecution::Dry), edge);
            }
            let before = canvas.composite();
            canvas.stroke(9, &brush, &dabs(&brush, 60.), usize::MAX, false);
            let after = canvas.composite();
            let changed: std::collections::BTreeSet<_> = (0..before.len()).filter(|&at| before[at] != after[at]).map(|at| at / width).collect();
            assert!(!changed.is_empty() && changed.iter().all(|y| (31..37).contains(y)), "{engine:?}: rows {changed:?}");
            continue;
        }
        let dabs = dabs(&brush, 1800.);
        assert!(dabs.len() > engine.tip_images(), "{engine:?}: {} stamps", dabs.len());
        canvas.stroke(9, &brush, &dabs, usize::MAX, false);
        let pixels = canvas.composite();
        for (stamp, dab) in dabs.iter().enumerate() {
            let shows = |bar: &usize| pixels[(34 + 4 * bar) * width + dab.center.x as usize][3] > 0.5;
            assert_eq!((0..16).filter(shows).collect::<Vec<_>>(), [stamp % engine.tip_images()], "{engine:?}: stamp {stamp}");
        }
    }
}
