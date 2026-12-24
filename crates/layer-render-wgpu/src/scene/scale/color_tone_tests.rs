use super::*;
use layer_core::{Affine, ImageTransform, LayerBlend, Point, SceneScope};
use layer_core::color::{ColorReduction, RgbSpace, TwoTone, TwoToneColors};
use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
use layer_render::ThumbnailTarget;

const EXTENT: [u32; 2] = [512, 256];

fn authored(x: u32, y: u32) -> [u8; 4] {
    match x / 64 {
        0 => [255, 0, 0, 255],
        1 => [0, 255, 0, 255],
        2 => [0, 0, 255, 255],
        3 => [128, 128, 128, 255],
        4 => [200, 200, 200, 100],
        5 => [60, 60, 60, 200],
        6 => [0; 4],
        _ => if (x + y).is_multiple_of(2) { [0, 0, 0, 255] } else { [60, 60, 60, 255] },
    }
}

fn reduced(pixel: [u8; 4], reduction: ColorReduction) -> [u8; 4] {
    let linear = |channel: u8| RgbSpace::Srgb.decode(f64::from(channel) / 255.);
    let luma = 0.2126 * linear(pixel[0]) + 0.7152 * linear(pixel[1]) + 0.0722 * linear(pixel[2]);
    let gray = RgbSpace::Srgb.encode(luma) as f32;
    let alpha = f32::from(pixel[3]) / 255.;
    match reduction {
        ColorReduction::Grayscale => { let gray = (gray * 255.).round() as u8; [gray, gray, gray, pixel[3]] }
        ColorReduction::TwoTone(tones) => {
            let white = gray >= tones.threshold;
            let shown = alpha > 0. && alpha >= tones.alpha_threshold
                && match tones.colors { TwoToneColors::BlackWhite => true, TwoToneColors::Black => !white, TwoToneColors::White => white };
            if !shown { [0; 4] } else if white { [255; 4] } else { [0, 0, 0, 255] }
        }
    }
}

fn drawing(pixel: impl Fn(u32, u32) -> [u8; 4], painted: bool, stacked: bool, reduction: Option<ColorReduction>) -> Document {
    let mut doc = document_at(EXTENT);
    let descriptor = doc.composition().color.paint_descriptor();
    let paint = paint_mut(&mut doc, 0);
    if painted {
        paint.base = None;
        paint.raster = RasterRevision::backed(RasterData { tiles: (0..2).map(|tile| {
            let bytes: Vec<u8> = (0..256).flat_map(|y| (0..256).map(move |x| [x, y])).flat_map(|[x, y]| pixel(tile * 256 + x, y)).collect();
            (TileKey { plane: RasterPlane::Color, coordinate: [tile, 0] }, RasterTile::backed(TileBlob::encode(descriptor, &bytes).unwrap()))
        }).collect(), ..Default::default() });
    } else {
        paint.base = Some(layer_core::authored::PaintBase::new(rgba8_source(EXTENT, &pixel).into()));
    }
    if stacked {
        let below = paint_occurrence(&mut doc, "Below", Some(rgba8_source(EXTENT, |x, _| [(x / 2) as u8, 90, 160, 255])));
        insert_occurrence(&mut doc, below, 1);
        occurrence_mut(&mut doc, 0).opacity = 0.7;
        occurrence_mut(&mut doc, 0).blend = LayerBlend::Multiply;
    }
    occurrence_mut(&mut doc, 0).color_reduction = reduction;
    reindex(&mut doc);
    doc
}

fn drawn(doc: &Document) -> Vec<(&'static str, Vec<f32>)> {
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let bytes = |bytes: Vec<u8>| bytes.into_iter().map(|value| f32::from(value) / 255.).collect::<Vec<_>>();
    let flat = |pixels: Vec<[f32; 4]>| pixels.into_iter().flatten().collect::<Vec<_>>();
    let mut shown = Vec::new();
    let mut frame = packet(doc.scene(), EXTENT);
    for (still, moved, scale) in [("full size", "moving at full size", 1.), ("zoomed out", "moving zoomed out", 0.25)] {
        frame.view = layer_render::ViewState { width_px: (EXTENT[0] as f32 * scale) as u32, height_px: (EXTENT[1] as f32 * scale) as u32, document_to_surface: [scale, 0., 0., scale, 0., 0.] };
        submit_published(&mut r, frame);
        frame.composite_all = false;
        shown.push((still, flat(display_pixels(&r))));
        r.set_transform_preview(Some(&layer_render::TransformPreview::single(1, true, source_at(doc, 0), None,
            ImageTransform::affine(Affine::translation(Point { x: 16., y: 0. }))))).unwrap();
        submit_published(&mut r, frame);
        shown.push((moved, flat(display_pixels(&r))));
        r.set_transform_preview(None).unwrap();
        submit_published(&mut r, frame);
    }
    shown.push(("readback", bytes(r.readback_srgb_rgba8().unwrap())));
    for (name, target) in [("layer thumbnail", ThumbnailTarget::Occurrence(doc.scene().order()[0])), ("source thumbnail", ThumbnailTarget::Source(source_at(doc, 0)))] {
        shown.push((name, bytes(crate::test_support::thumbnail(&mut r, 1, target).bytes)));
    }
    let gpu = r.snapshot_gpu();
    shown.push(("export", flat(gpu.capture_scene(doc.snapshot(), SceneScope::All, Default::default()).unwrap().read_region([0, 0, EXTENT[0], EXTENT[1]]).unwrap())));
    shown
}

#[test]
fn every_color_mode_draws_the_same_everywhere() {
    let two_tone = |threshold, alpha_threshold, colors| ColorReduction::TwoTone(TwoTone { threshold, alpha_threshold, colors });
    for (painted, stacked, reduction) in [(false, false, ColorReduction::Grayscale), (true, true, ColorReduction::Grayscale),
        (true, false, ColorReduction::TwoTone(TwoTone::default())), (false, true, two_tone(0.2, 0.3, TwoToneColors::BlackWhite)),
        (true, true, two_tone(0.52, 0.9, TwoToneColors::Black)), (false, false, two_tone(0.2, 0.5, TwoToneColors::White))] {
        let actual = drawn(&drawing(authored, painted, stacked, Some(reduction)));
        let expected = drawn(&drawing(|x, y| reduced(authored(x, y), reduction), painted, stacked, None));
        for ((name, actual), (_, expected)) in actual.iter().zip(&expected) {
            assert_eq!(actual.len(), expected.len(), "{name}");
            let worst = actual.iter().zip(expected).map(|(a, b)| (a - b).abs()).enumerate().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
            assert!(worst.1 <= 0.006, "{name} painted={painted} stacked={stacked} {reduction:?}: value {} is {} and should be {}", worst.0, actual[worst.0], expected[worst.0]);
        }
    }
}
