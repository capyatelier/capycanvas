use super::*;
use crate::layer_tests::placement;
use crate::test_support::wait_until;
use layer_render::{CanvasRenderer, EdgeStrip, RegionSource};

const EXTENT: [u32; 2] = [300, 270];

fn painted(x: u32, y: u32) -> [u8; 4] {
    let inside = (i64::from(x) - 200).pow(2) + (i64::from(y) - 170).pow(2) < 90 * 90;
    if inside { [200, (x % 200) as u8, 40, 255] } else { [(y / 2) as u8, 90, (x * 7 % 256) as u8, 255] }
}

fn opaque_color([r, g, b, _]: [u8; 4]) -> [f32; 4] {
    let [r, g, b] = [r, g, b].map(|v| {
        let v = f32::from(v) / 255.;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    });
    let curve = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16. / 116. };
    let y = 0.212671 * r + 0.715160 * g + 0.072169 * b;
    let fx = curve((0.412453 * r + 0.357580 * g + 0.180423 * b) / 0.950456);
    let fz = curve((0.019334 * r + 0.119193 * g + 0.950227 * b) / 1.088754);
    [if y > 0.008856 { 116. * curve(y) - 16. } else { 903.3 * y }, 500. * (fx - curve(y)), 200. * (curve(y) - fz), 100.]
}

fn expected(strip: &EdgeStrip, block: u32) -> Vec<[f32; 4]> {
    let count = EXTENT.map(|n| n.div_ceil(block));
    let shrunk: Vec<[f32; 4]> = (0..count[0] * count[1]).map(|i| {
        let [x, y] = [i % count[0] * block, i / count[0] * block];
        let covered: Vec<_> = (y..(y + block).min(EXTENT[1])).flat_map(|y| (x..(x + block).min(EXTENT[0])).map(move |x| opaque_color(painted(x, y)))).collect();
        std::array::from_fn(|c| covered.iter().map(|color| color[c]).sum::<f32>() / covered.len() as f32)
    }).collect();
    let side = strip.side as i32;
    strip.rows.iter().flat_map(|&[x, y, nx, ny]| (-side..=side).map(move |column| [x + nx * column as f32 * strip.spacing, y + ny * column as f32 * strip.spacing])).map(|at| {
        let at: [f32; 2] = std::array::from_fn(|axis| ((at[axis] + 0.5) / block as f32 - 0.5).clamp(0., (count[axis] - 1) as f32));
        let mut color = [0.; 4];
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let low = at.map(|v| v as u32);
            let share = [at[0].fract(), at[1].fract()];
            let weight = [if dx == 1 { share[0] } else { 1. - share[0] }, if dy == 1 { share[1] } else { 1. - share[1] }];
            let [bx, by] = [(low[0] + dx).min(count[0] - 1), (low[1] + dy).min(count[1] - 1)];
            for c in 0..4 { color[c] += shrunk[(by * count[0] + bx) as usize][c] * weight[0] * weight[1]; }
        }
        color
    }).collect()
}

fn slanted(from: [f32; 2], to: [f32; 2], spacing: f32, side: u32) -> EdgeStrip {
    let length = (to[0] - from[0]).hypot(to[1] - from[1]);
    let along = [(to[0] - from[0]) / length, (to[1] - from[1]) / length];
    EdgeStrip {
        rows: (0..=(length / spacing) as u32).map(|row| {
            let away = row as f32 * spacing;
            [from[0] + along[0] * away, from[1] + along[1] * away, -along[1], along[0]]
        }).collect(),
        spacing,
        side,
    }
}

#[test]
fn strip_colors_match_the_picture_across_pages_and_past_its_border() {
    let mut document = placement::paint_document(EXTENT, "Edge strip");
    placement::set_source(&mut document, layer_core::color::source::rgba8_source(EXTENT, painted));
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::flat_areas_tests::frame(&mut r, &document, EXTENT);
    let strips = [
        (slanted([120., 90.], [285., 262.], 1., 30), 1),
        (slanted([20., 20.], [290., 200.], 4., 26), 4),
        (slanted([5., 3.], [60., 8.], 1., 30), 1),
        (slanted([290., 268.], [210., 266.], 5.2, 30), 4),
        (slanted([150., 10.], [150., 250.], 40., 20), 32),
    ];
    for (index, (strip, block)) in strips.into_iter().enumerate() {
        for source in [RegionSource::Composite, RegionSource::Scene { snapshot: document.snapshot(), scope: SceneScope::All }] {
            let request_id = 7 + index as u64;
            assert!(r.request_region(RegionTask::EdgeStrip(EdgeStripRequest { request_id, source, strip: strip.clone() })).unwrap());
            assert!(r.region_pending());
            let output = wait_until("edge strip readback timed out", || r.take_region().ok_or(())).unwrap();
            let RegionOutput::EdgeStrip { request_id: answered, colors } = output else { panic!("expected edge strip colors") };
            assert_eq!(answered, request_id);
            assert!(!r.region_pending());
            let expected = expected(&strip, block);
            assert_eq!(colors.len(), expected.len());
            let worst = colors.as_flattened().iter().zip(expected.as_flattened()).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
            assert!(worst < 0.15, "strip {index} differs by {worst}");
        }
    }
}

#[test]
fn a_change_of_opacity_is_an_edge() {
    for beside in [[0; 4], [0, 0, 0, 166]] {
        let mut document = placement::paint_document(EXTENT, "Edge strip");
        placement::set_source(&mut document, layer_core::color::source::rgba8_source(EXTENT, |x, _| if x < 150 { [255; 4] } else { beside }));
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        crate::flat_areas_tests::frame(&mut r, &document, EXTENT);
        let source = RegionSource::Scene { snapshot: document.snapshot(), scope: SceneScope::Raw(placement::target(&document)) };
        let strip = slanted([150., 20.], [150., 240.], 1., 30);
        assert!(r.request_region(RegionTask::EdgeStrip(EdgeStripRequest { request_id: 1, source, strip })).unwrap());
        let RegionOutput::EdgeStrip { colors, .. } = wait_until("edge strip readback timed out", || r.take_region().ok_or(())).unwrap() else { panic!("expected edge strip colors") };
        let step: f32 = colors[0].iter().zip(colors[60]).map(|(a, b)| (a - b).powi(2)).sum();
        assert!(step.sqrt() > 40., "{beside:?}: {:?} and {:?}", colors[0], colors[60]);
    }
}

#[test]
fn a_cancelled_strip_leaves_room_for_the_next_one() {
    let mut document = placement::paint_document(EXTENT, "Edge strip");
    placement::set_source(&mut document, layer_core::color::source::rgba8_source(EXTENT, painted));
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::flat_areas_tests::frame(&mut r, &document, EXTENT);
    let request = |request_id| RegionTask::EdgeStrip(EdgeStripRequest { request_id, source: RegionSource::Composite, strip: slanted([20., 20.], [200., 200.], 1., 30) });
    assert!(r.request_region(request(1)).unwrap());
    assert!(!r.request_region(request(2)).unwrap(), "one request runs at a time");
    r.cancel_region();
    assert!(r.request_region(request(3)).unwrap());
    assert_eq!(wait_until("edge strip readback timed out", || r.take_region().ok_or(())).unwrap().request_id(), 3);
}
