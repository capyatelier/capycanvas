use super::*;
use super::ordered_tip::{close, ordered, sample};

fn swatch(r: &mut WgpuRasterizer, id: u64, dabs: Vec<Dab>) -> layer_render::ReadbackImage {
    let image = stamp_preview_readback(r, BrushStampRequest {
        style: ordered(BrushAccumulation::Flow),
        bounds: Rect::from_extent([1060, 324]),
        shape_strength: None,
        size: [264, 81],
        colored_ground: None,
        dabs,
        pad: false,
    }, id);
    assert_eq!([image.width, image.height], [264, 81]);
    assert!([264, 1056].contains(&image.stride));
    assert_eq!(image.bytes.len(), image.stride as usize * 81);
    image
}

fn value(a: &layer_render::ReadbackImage, x: usize, y: usize) -> [u8; 4] {
    let size = (a.stride / a.width) as usize;
    let i = y * a.stride as usize + x * size;
    if size == 1 { [a.bytes[i]; 4] } else { a.bytes[i..i+4].try_into().unwrap() }
}

#[test]
fn area_fit_has_equal_partial_rows() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let d = make_dab([530., 162.], 900., [1.; 4], 1., 1.);
    let image = swatch(&mut r, 1, vec![d]);
    assert_eq!(value(&image, 132, 40), [255; 4]);
    for y in [0, 80] {
        assert!(value(&image, 132, y)[3].abs_diff(216) <= 1);
    }
}

#[test]
fn a_colored_region_prevents_whole_card_alpha_reduction() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let dab = |x, red: f64| make_dab([x, 162.], 80.,
        [RgbSpace::Srgb.decode(red / 100.) as f32, 1., 1., 1.], 100./255., 1.);
    for (id, second) in [(1, 98.), (2, 97.), (3, 80.), (4, 80.)] {
        let image = swatch(&mut r, id, vec![dab(265., 98.), dab(795., second)]);
        let left = value(&image, 66, 40);
        let right = value(&image, 198, 40);
        for sample in [left, right] {
            assert!(sample[1..].iter().all(|v| v.abs_diff(100) <= 1), "{sample:?}");
        }
        if second < 98. {
            assert_eq!(image.stride, 1056);
            assert!(left[0].abs_diff(98) <= 1 && right[0].abs_diff(second as u8) <= 1,
                "{left:?}, {right:?}");
        } else {
            assert!(left[0].abs_diff(98) <= 2 && right[0].abs_diff(98) <= 2);
        }
    }
}

fn compare_preview(mut style: DabStyle, mut d: Dab, data: Option<(&AssetId, u32, &[u8])>, expected: f32) {
    style.rendering.anti_aliasing = false;
    let canvas = sample(style.clone(), &[d], data);
    let ca = pixel_at(&canvas, 64, 32, 32)[3];
    d.center = Point { x: 8.125, y: 8.125 };
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    if let Some((id, side, bytes)) = data {
        r.prepare_asset(id, HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes }).unwrap();
    }
    let strip = stamp_preview_alpha(&mut r, style, vec![d], 765);
    let sa = strip[32 * 64 + 32] as f32 / 255.;
    eprintln!("expected {expected}, canvas {ca}, strip {sa}");
    close(ca, expected);
    assert!((sa - ca).abs() <= 1.1/255.);
}

#[test]
fn preview_gradation_center() {
    let mut d = make_dab([32.5; 2], 8., [0.,0.,0.,1.], 1., 1.);
    d.previous_contact[0] = 0.25;
    compare_preview(ordered(BrushAccumulation::Flow), d, None, 0.75_f32.powi(3));
}

#[test]
fn preview_bleed_center() {
    let mut d = make_dab([32.5; 2], 8., [0.,0.,0.,1.], 1., 1.);
    d.material[3] = 0.25;
    d.contact[3] = 0.25;
    compare_preview(ordered(BrushAccumulation::Flow), d, None, 3. - 2. / 0.5_f32.sqrt());
}

#[test]
fn preview_moving_offset() {
    let id = AssetId::from("test:fixed");
    let mut style = ordered(BrushAccumulation::Flow);
    style.grain = Some(BrushGrain {
        placement: GrainPlacement::Moving, depth: 1., scale: 1., mode: GrainBlendMode::Multiply,
        texture: Some(id.clone()), ..Default::default()
    });
    let bytes: Vec<u8> = (0..65536).map(|i| if i % 256 < 128 { 51 } else { 204 }).collect();
    let mut d = make_dab([32.5; 2], 8., [0.,0.,0.,1.], 1., 1.);
    d.material[0] = 1.;
    d.previous_contact[3] = 1.;
    d.previous[1] = 160.;
    compare_preview(style, d, Some((&id, 256, &bytes)), 204. / 255.);
}

#[test]
fn preview_control() {
    let d = make_dab([32.5; 2], 8., [0.,0.,0.,1.], 1., 1.);
    compare_preview(ordered(BrushAccumulation::Flow), d, None, 1.);
}

#[test]
fn v1_dense_swatch_reaches_last_dab() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let mut dabs = vec![make_dab([160., 162.], 12., [1.; 4], 1., 1.); layer_render::MAX_BRUSH_PAD_DABS];
    let control = swatch(&mut r, 711, dabs.clone());
    assert_eq!(value(&control, 40, 40)[3], 255);
    assert_eq!(value(&control, 224, 40)[3], 0);
    dabs.push(make_dab([900., 162.], 12., [1.; 4], 1., 1.));
    eprintln!("control succeeded, requesting {} dabs", dabs.len());
    crate::test_support::take_brush_stamp_pairs();
    let image = swatch(&mut r, 712, dabs);
    let pairs = crate::test_support::take_brush_stamp_pairs();
    assert!(
        pairs.len() > 1 && pairs.iter().all(|&p| (1..=layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION).contains(&p)),
        "{pairs:?}"
    );
    assert_eq!(value(&image, 40, 40)[3], 255);
    assert_eq!(value(&image, 224, 40)[3], 255);
}

#[test]
fn colored_swatch_bounds_edge_and_second_passes_and_reaches_last_hit() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let main_id = AssetId::from("test:bounded-sec-main");
    let sec_id = AssetId::from("test:bounded-sec-sub");
    r.prepare_project_asset(
        &main_id,
        layer_core::ProjectAsset::from_packed([32, 32], PixelFormat::Rgba8Unorm, [230u8, 40, 40, 255].repeat(32 * 32).into()).unwrap(),
    ).unwrap();
    r.prepare_project_asset(
        &sec_id,
        layer_core::ProjectAsset::from_packed([32, 32], PixelFormat::R8Unorm, vec![255u8; 32 * 32].into()).unwrap(),
    ).unwrap();
    let mut b = default_brush(DefaultBrushPreset::Paintbrush);
    b.diameter = 128.0;
    b.flow = 1.0;
    b.opacity = 1.0;
    b.rendering = BrushRendering { accumulation: BrushAccumulation::Flow, wet_edge: 0.5, ..Default::default() };
    b.tip = BrushTip::Mask(main_id);
    b.tip_colors = Arc::from([Some(layer_core::PictureColor::Picture)]);
    b.grain = None;
    b.wet_mix = Default::default();
    let mut sub = default_brush(DefaultBrushPreset::Paintbrush);
    sub.diameter = 128.0;
    sub.flow = 1.0;
    sub.opacity = 1.0;
    sub.tip = BrushTip::Mask(sec_id);
    sub.grain = None;
    sub.wet_mix = Default::default();
    b.second_brush = Some(layer_core::BrushSecond {
        brush: Box::new(sub),
        join: layer_core::SecondBrushJoin::Normal,
        strength: 1.0,
        size_ratio: 1.0,
        size_offset: 0.0,
        main_size: None,
        main_flow: Some(1.0),
    });
    let mut style = DabStyle::for_brush(&b, StrokeTool::Brush);
    style.blend_space = BlendSpace::Perceptual;

    let mut dabs = Vec::with_capacity(72);
    dabs.push(make_dab([32.0, 64.0], 20.0, [0.1, 0.4, 0.9, 1.0], 1.0, 1.0));
    for _ in 0..70 {
        dabs.push(make_dab([64.0, 64.0], 96.0, [0.1, 0.4, 0.9, 1.0], 1.0, 1.0).as_second_tip());
    }
    dabs.push(make_dab([168.0, 64.0], 16.0, [0.1, 0.4, 0.9, 1.0], 1.0, 1.0).as_second_tip());

    crate::test_support::take_brush_stamp_pairs();
    let image = stamp_preview_readback(&mut r, BrushStampRequest {
        style,
        bounds: Rect::from_extent([192, 128]),
        shape_strength: None,
        size: [192, 128],
        colored_ground: None,
        dabs,
        pad: false,
    }, 713);
    let pairs = crate::test_support::take_brush_stamp_pairs();
    assert!(
        pairs.len() > 1
            && pairs.iter().all(|&p| (1..=layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION).contains(&p))
            && pairs.iter().sum::<u64>() > layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION,
        "expected bounded multi-submission accounting across all passes, got {pairs:?}"
    );
    assert!(value(&image, 168, 64)[3] > 200, "last secondary hit was lost: {:?}", value(&image, 168, 64));
}

#[test]
fn v1_pooling_isolated_only_and_no_burn() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    for (mode, expected, id) in [(BrushAccumulation::Flow, 167_u8, 714),
                                 (BrushAccumulation::Gradual, 128, 715)] {
        let mut style = ordered(mode);
        style.recursive_mixing = mode == BrushAccumulation::Gradual;
        style.rendering.wet_edge = 1.;
        style.rendering.burnt_edge = 1.;
        assert_eq!(style.stamp_direct_feedback(false), mode == BrushAccumulation::Gradual);
        let image = stamp_preview_readback(&mut r, BrushStampRequest {
            style, bounds: Rect::from_extent([1060, 324]), shape_strength: None,
            size: [264, 81], colored_ground: None,
            dabs: vec![make_dab([530., 162.], 80., [1.; 4], 0.5, 1.)],
            pad: false,
        }, id);
        let a = value(&image, 132, 40)[3];
        eprintln!("{mode:?} alpha byte {a} expected {expected}");
        assert!(a.abs_diff(expected) <= 1);
    }
}

#[test]
fn non_ordered_preview_still_rejects_over_dab_limit() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let dabs = vec![make_dab([160., 162.], 12., [1.; 4], 1., 1.); layer_render::MAX_BRUSH_PAD_DABS + 1];
    let mut style = ordered(BrushAccumulation::Flow);
    style.ordered_stamp = false;
    let err = r.request_brush_stamp(716, &BrushStampRequest {
        style, bounds: Rect::from_extent([1060, 324]), shape_strength: None,
        size: [264, 81], colored_ground: None, dabs,
        pad: false,
    });
    assert!(matches!(err, Err(GpuRasterError::InvalidImage)), "{err:?}");
}

#[test]
fn b09_b22_b25_tile_choice_is_bounded_after_slicing() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let dot = |x,y| make_dab([x,y],1.,[1.;4],0.25,1.);
    let mut dabs = vec![dot(136.,72.);3072];
    dabs.extend(std::iter::repeat_n(dot(144.,72.),1534));
    dabs.push(dot(144.,80.));
    dabs.push(dot(904.,72.));
    let req = BrushStampRequest {
        style:super::ordered_tip::ordered(BrushAccumulation::Flow), dabs,
        bounds:Rect::from_extent([1060,324]), shape_strength:None, size:[264,81], colored_ground:None,
        pad: false,
    };
    crate::test_support::take_brush_stamp_pairs();
    stamp_preview_readback(&mut r,req.clone(),930);
    let charges = crate::test_support::take_brush_stamp_pairs();
    let Some(StampPreview::Swatch(sw)) = r.request_stamp_preview(931,&req).unwrap() else {
        panic!("warmed ordered card unavailable");
    };
    let remaining: Vec<_> = sw.chunks.iter().map(|work| {
        let SwatchWork::Accum(_, batch, debit) = work else { unreachable!() };
        let visits = batch.sub_tiles.iter().map(|(_,_,s)| u64::from(s.end-s.start)).sum::<u64>();
        let actual = visits*u64::from(batch.tile_size).pow(2);
        (batch.tile_size, visits, actual, *debit)
    }).collect();
    assert!(remaining.iter().all(|&(_,_,v,_)| v<=1<<20), "queued {remaining:?}");
    assert!(remaining.iter().all(|&(_,_,v,d)| v<=d && d<=1<<20), "queued {remaining:?}");
    assert!(charges.len()>1 && charges.iter().all(|&p| (1..=1<<20).contains(&p)), "{charges:?}");
}

#[test]
fn ordered_preview_splits_one_oversized_first_dab() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let mut style = ordered(BrushAccumulation::Flow);
    style.diameter = 3072.;
    let request = BrushStampRequest {
        style, bounds: Rect::from_extent([2048,1024]), size: [256,128],
        dabs: vec![make_dab([1024.,512.],1536.,[1.;4],0.75,1.)],
        shape_strength: None, colored_ground: None,
        pad: false,
    };
    crate::test_support::take_brush_stamp_pairs();
    let start = crate::test_support::PassCounts::snapshot();
    let image = stamp_preview_readback(&mut r, request, 951);
    let submitted = crate::test_support::PassCounts::snapshot().delta(start).submissions;
    let work = crate::test_support::take_brush_stamp_pairs();
    let stride = image.stride as usize;
    let channels = stride / image.width as usize;
    for (x,y) in [(0,0),(128,64),(255,127)] {
        assert!(image.bytes[y*stride+(x+1)*channels-1]>0);
    }
    assert!(work.len() as u64<=submitted);
    assert!(work.iter().sum::<u64>()>=2048*1024, "{work:?}");
    assert!(work.iter().all(|&p| (1..=1<<20).contains(&p)), "{work:?}");
}
