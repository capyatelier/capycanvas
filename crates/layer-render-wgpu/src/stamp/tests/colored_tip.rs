use super::*;
use crate::layer_tests::placement::{
    mask_snapshot, occurrence_id, paint_document, paint_mut, reveal_all, set_mask, target,
};
use crate::taper_tests::{engine, settle, stroke};
use crate::test_support::{canonical_pixels, packet, submit_ready, submit_settled, wait_until};
use layer_core::authored::PaintBase;
use layer_core::color::source::rgba8_source;
use layer_core::{
    BrushSecond, BrushSnapshot, BrushStabilization, BrushTaper, BrushTipOrder, BrushWetMix,
    PictureColor, SecondBrushJoin,
};
use layer_engine::{LiveBrushEdit, LiveContactMetadata, LiveEditSubmitResult};

fn upload_tip_picture(
    r: &mut WgpuRasterizer,
    id: &str,
    format: PixelFormat,
    width: u32,
    height: u32,
    bytes: Vec<u8>,
) -> AssetId {
    let asset = AssetId::from(id);
    let src = layer_core::ProjectAsset::from_packed([width, height], format, bytes.into()).unwrap();
    r.prepare_project_asset(&asset, src).unwrap();
    asset
}

fn srgb_hex(hex: u32) -> [f32; 4] {
    let ch = |shift: u32| RgbSpace::Srgb.decode(f64::from((hex >> shift) & 0xff) / 255.0) as f32;
    [ch(16), ch(8), ch(0), 1.0]
}

fn linear_to_srgb_u8(px: [f32; 4]) -> [u8; 4] {
    let a = px[3].clamp(0.0, 1.0);
    if a <= 1e-6 {
        return [0; 4];
    }
    let ch = |v: f32| (RgbSpace::Srgb.encode(f64::from((v / a).clamp(0.0, 1.0))) * 255.0).round() as u8;
    [ch(px[0]), ch(px[1]), ch(px[2]), (a * 255.0).round() as u8]
}

fn doc_color(extent: [u32; 2], space: RgbSpace, depth: SampleDepth, blend: BlendSpace) -> Document {
    let mut doc = paint_document(extent, "colored-tip");
    let comp = doc.artwork.compositions.get_mut(doc.artwork.root).unwrap();
    comp.color = DocumentColor { space, depth };
    comp.blend = blend;
    let occ = occurrence_id(&doc);
    let select = doc.select_occurrence_edit(occ).unwrap();
    doc.apply(select).unwrap();
    doc
}

fn colored_brush(
    assets: Vec<AssetId>,
    colors: Vec<Option<PictureColor>>,
    diameter: f32,
    acc: BrushAccumulation,
) -> BrushSnapshot {
    let mut b = default_brush(DefaultBrushPreset::Paintbrush);
    b.diameter = diameter;
    b.spacing = 0.25;
    b.hardness = 1.0;
    b.flow = 1.0;
    b.opacity = 1.0;
    b.stamp_opacity = 1.0;
    b.color_rgba_linear = srgb_hex(0x2060C0);
    b.color_dynamics.secondary_color_rgba_linear = srgb_hex(0xF0B000);
    b.tip = if assets.len() == 1 {
        BrushTip::Mask(assets[0].clone())
    } else {
        BrushTip::Masks { assets: assets.into(), order: BrushTipOrder::Repeat }
    };
    b.tip_colors = colors.into();
    b.rendering = BrushRendering { accumulation: acc, anti_aliasing: true, ..Default::default() };
    b.shape.follow_direction = 0.0;
    b.stabilization = BrushStabilization { strength: 0.0, ..b.stabilization };
    b.taper = BrushTaper::default();
    b.mappings = Arc::from([]);
    b.grain = None;
    b.wet_mix = BrushWetMix::default();
    b.contact = None;
    b.second_brush = None;
    b.second_color = None;
    b
}

fn paint_dabs(
    r: &mut WgpuRasterizer,
    doc: &Document,
    style: DabStyle,
    dabs: &[Dab],
    extent: [u32; 2],
    stroke_id: u64,
    reset: bool,
) -> Vec<[f32; 4]> {
    let tid = target(doc);
    submit_settled(
        r,
        FramePacket {
            reset_layers: reset,
            dabs,
            dab_batches: &[make_batch(
                tid,
                stroke_id,
                DabBatchKind::Persistent,
                true,
                true,
                0,
                dabs.len() as u32,
                style,
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    );
    canonical_pixels(r)
}

#[test]
fn cross_stitch_numeric_table_and_blend_spaces() {
    let extent = [128, 128];
    let mut ga = vec![0u8; 64 * 64 * 2];
    for y in 0..64 {
        for x in 0..64 {
            let (g, a) = match (x < 32, y < 32) {
                (true, true) => (11u8, 255u8),
                (false, true) => (69u8, 255u8),
                (true, false) => (255u8, 191u8),
                (false, false) => (0u8, 255u8),
            };
            let i = (y * 64 + x) * 2;
            ga[i] = g;
            ga[i + 1] = a;
        }
    }

    for (ground_label, ground_u8, expected_q3) in [
        ("white", [255u8, 255, 255, 255], [0xF4u8, 0xC4, 0x40]),
        ("gray", [128u8, 128, 128, 255], [0xD4u8, 0xA4, 0x20]),
    ] {
        let mut doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
        paint_mut(&mut doc).base = Some(PaintBase::new(rgba8_source(extent, |_, _| ground_u8).into()));
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
        let asset = upload_tip_picture(&mut r, "test:ct-cross", PixelFormat::GrayAlpha8, 64, 64, ga.clone());
        let brush = colored_brush(vec![asset], vec![Some(PictureColor::SecondColor)], 64.0, BrushAccumulation::Flow);
        let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        style.blend_space = BlendSpace::Perceptual;
        let dab = make_dab([64.0, 64.0], 32.0, brush.color_rgba_linear, 1.0, 1.0);
        let px = paint_dabs(&mut r, &doc, style, &[dab], extent, 1, true);

        let check = |x: u32, y: u32, want: [u8; 3], tag: &str| {
            let got = linear_to_srgb_u8(pixel_at(&px, extent[0], x, y));
            for c in 0..3 {
                assert!(
                    got[c].abs_diff(want[c]) <= 1,
                    "{ground_label} {tag}: got={got:?} want={want:?}"
                );
            }
        };
        check(48, 48, [0x29, 0x63, 0xB8], "11/255");
        check(80, 48, [0x58, 0x76, 0x8C], "69/255");
        check(48, 80, expected_q3, "white@191");
        check(80, 80, [0x20, 0x60, 0xC0], "0/255");
    }

    let doc_lin = doc_color(extent, RgbSpace::Srgb, SampleDepth::F32, BlendSpace::Linear);
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 }).unwrap();
    let asset = upload_tip_picture(&mut r, "test:ct-cross-lin", PixelFormat::GrayAlpha8, 64, 64, ga);
    let brush = colored_brush(vec![asset], vec![Some(PictureColor::SecondColor)], 64.0, BrushAccumulation::Flow);
    let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    style.blend_space = BlendSpace::Linear;
    let dab = make_dab([64.0, 64.0], 32.0, brush.color_rgba_linear, 1.0, 1.0);
    let px = paint_dabs(&mut r, &doc_lin, style, &[dab], extent, 2, true);
    let p_lin = pixel_at(&px, extent[0], 80, 48);
    let got_u8 = linear_to_srgb_u8(p_lin);
    for c in 0..3 {
        assert!(got_u8[c].abs_diff([0x58, 0x76, 0x8C][c]) <= 1, "linear decoded once: {got_u8:?}");
    }
}

#[test]
fn overlap_rules_maximum_ties_per_dab_blend_and_contact_tooth() {
    let extent = [128, 128];
    let red_rgba = [240u8, 30, 30, 255].repeat(32 * 32);
    let blue_rgba = [30u8, 40, 240, 255].repeat(32 * 32);

    let doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::F32, BlendSpace::Linear);
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 }).unwrap();
    let a_red = upload_tip_picture(&mut r, "test:ct-red", PixelFormat::Rgba8Unorm, 32, 32, red_rgba);
    let a_blue = upload_tip_picture(&mut r, "test:ct-blue", PixelFormat::Rgba8Unorm, 32, 32, blue_rgba);

    let red_lin = [240u8, 30, 30].map(|c| RgbSpace::Srgb.decode(f64::from(c) / 255.0) as f32);
    let blue_lin = [30u8, 40, 240].map(|c| RgbSpace::Srgb.decode(f64::from(c) / 255.0) as f32);

    let make_pair = |flow0: f32, alpha0: f32, flow1: f32, alpha1: f32| {
        let mut d0 = make_dab([64.0, 64.0], 24.0, [1.0, 1.0, 1.0, alpha0], flow0, 1.0);
        d0.previous[3] = 0.0;
        let mut d1 = make_dab([64.0, 64.0], 24.0, [1.0, 1.0, 1.0, alpha1], flow1, 1.0);
        d1.previous[3] = 1.0;
        [d0, d1]
    };

    let make_style = |acc: BrushAccumulation, blend: BrushBlendMode, stroke_op: f32| {
        let mut b = colored_brush(
            vec![a_red.clone(), a_blue.clone()],
            vec![Some(PictureColor::Picture), Some(PictureColor::Picture)],
            48.0,
            acc,
        );
        b.opacity = stroke_op;
        b.rendering.blend_mode = blend;
        let mut s = DabStyle::for_brush(&b, StrokeTool::Brush);
        s.blend_space = BlendSpace::Linear;
        s
    };

    let px_tie = paint_dabs(&mut r, &doc, make_style(BrushAccumulation::Max, BrushBlendMode::Normal, 1.0), &make_pair(0.5, 1.0, 0.5, 1.0), extent, 1, true);
    let tie = pixel_at(&px_tie, extent[0], 64, 64);
    assert!((tie[3] - 0.5).abs() < 1e-3 && (tie[0] / tie[3] - red_lin[0]).abs() < 0.02 && tie[2] < tie[0] * 0.1, "max tie keeps earlier: {tie:?}");

    let px_inc = paint_dabs(&mut r, &doc, make_style(BrushAccumulation::Max, BrushBlendMode::Normal, 1.0), &make_pair(0.4, 1.0, 0.7, 1.0), extent, 2, true);
    let inc = pixel_at(&px_inc, extent[0], 64, 64);
    let want_inc_r = red_lin[0] * 0.4 + blue_lin[0] * 0.3;
    let want_inc_b = red_lin[2] * 0.4 + blue_lin[2] * 0.3;
    assert!((inc[3] - 0.7).abs() < 1e-3 && (inc[0] - want_inc_r).abs() < 0.02 && (inc[2] - want_inc_b).abs() < 0.02, "max increase adds delta: {inc:?}");

    let px_flow = paint_dabs(&mut r, &doc, make_style(BrushAccumulation::Flow, BrushBlendMode::Normal, 0.5), &make_pair(0.5, 1.0, 0.5, 1.0), extent, 3, true);
    let pf = pixel_at(&px_flow, extent[0], 64, 64);
    let a_acc = 0.75_f32;
    let p_r = red_lin[0] * 0.25 + blue_lin[0] * 0.5;
    let p_b = red_lin[2] * 0.25 + blue_lin[2] * 0.5;
    let want_a = a_acc * 0.5;
    assert!((pf[3] - want_a).abs() < 1e-3 && (pf[0] / pf[3] - p_r / a_acc).abs() < 0.02 && (pf[2] / pf[3] - p_b / a_acc).abs() < 0.02, "flow+stroke_op: {pf:?}");

    let px_glaze = paint_dabs(&mut r, &doc, make_style(BrushAccumulation::Uniform, BrushBlendMode::Normal, 1.0), &make_pair(0.5, 0.8, 0.5, 0.8), extent, 4, true);
    let pg = pixel_at(&px_glaze, extent[0], 64, 64);
    let want_g_r = red_lin[0] * 0.2 + blue_lin[0] * 0.4;
    let want_g_b = red_lin[2] * 0.2 + blue_lin[2] * 0.4;
    assert!(
        (pg[3] - 0.6).abs() < 1e-3 && (pg[0] - want_g_r).abs() < 0.02 && (pg[2] - want_g_b).abs() < 0.02,
        "uniform picture overlap: {pg:?}"
    );

    let px_half_over = paint_dabs(&mut r, &doc, make_style(BrushAccumulation::Uniform, BrushBlendMode::Normal, 1.0), &make_pair(1.0, 1.0, 0.5, 1.0), extent, 8, true);
    let ph = pixel_at(&px_half_over, extent[0], 64, 64);
    let want_h_r = red_lin[0] * 0.5 + blue_lin[0] * 0.5;
    let want_h_b = red_lin[2] * 0.5 + blue_lin[2] * 0.5;
    assert!(
        (ph[3] - 1.0).abs() < 1e-3 && (ph[0] - want_h_r).abs() < 0.02 && (ph[2] - want_h_b).abs() < 0.02,
        "half blue over opaque red at cap 1: {ph:?}"
    );

    let px_low_cap = paint_dabs(&mut r, &doc, make_style(BrushAccumulation::Uniform, BrushBlendMode::Normal, 1.0), &make_pair(1.0, 1.0, 1.0, 0.25), extent, 9, true);
    let pl = pixel_at(&px_low_cap, extent[0], 64, 64);
    let want_l_r = red_lin[0] * 0.75 + blue_lin[0] * 0.25;
    let want_l_b = red_lin[2] * 0.75 + blue_lin[2] * 0.25;
    assert!(
        (pl[3] - 1.0).abs() < 1e-3 && (pl[0] - want_l_r).abs() < 0.02 && (pl[2] - want_l_b).abs() < 0.02,
        "full blue at cap 0.25 over opaque red: {pl:?}"
    );

    let px_grad = paint_dabs(&mut r, &doc, make_style(BrushAccumulation::Gradual, BrushBlendMode::Normal, 1.0), &make_pair(0.5, 1.0, 0.5, 1.0), extent, 5, true);
    let pr = pixel_at(&px_grad, extent[0], 64, 64);
    let sa_grad = 0.5 * 0.5;
    let a_grad = 0.5 + sa_grad * 0.5;
    let want_grad_r = (red_lin[0] * 0.5) * (1.0 - sa_grad) + blue_lin[0] * sa_grad;
    assert!((pr[3] - a_grad).abs() < 1e-3 && (pr[0] - want_grad_r).abs() < 0.02, "gradual: {pr:?}");

    let px_mult = paint_dabs(&mut r, &doc, make_style(BrushAccumulation::Flow, BrushBlendMode::Multiply, 1.0), &make_pair(1.0, 1.0, 1.0, 1.0), extent, 6, true);
    let pm = pixel_at(&px_mult, extent[0], 64, 64);
    assert!(pm[3] > 0.99 && pm[0] < red_lin[0] * 0.15 && pm[2] < blue_lin[2] * 0.15, "per-dab multiply: {pm:?}");

    let grain_id = AssetId::from("test:ct-grain");
    let grain_bytes: Vec<u8> = (0..64 * 64).map(|i| if (i % 64) < 32 { 220 } else { 40 }).collect();
    r.prepare_asset(&grain_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &grain_bytes }).unwrap();
    let mut b_contact = colored_brush(vec![a_red.clone()], vec![Some(PictureColor::Picture)], 64.0, BrushAccumulation::Flow);
    b_contact.grain = Some(BrushGrain {
        texture: Some(grain_id.clone()),
        depth: 1.0,
        mode: GrainBlendMode::Contact,
        placement: GrainPlacement::CanvasFixed,
        paper_tooth: 0.4,
        ..Default::default()
    });
    let mut s_contact = DabStyle::for_brush(&b_contact, StrokeTool::Brush);
    s_contact.blend_space = BlendSpace::Linear;
    s_contact.paper = Some(layer_core::paper::PaperBinding {
        surface: layer_core::paper::reference_surface().into(),
        target_offset: [0; 2],
    });
    let mut d_contact = make_dab([64.0, 64.0], 28.0, [1.0; 4], 1.0, 1.0);
    d_contact.material[0] = 0.8;
    d_contact.contact[1] = 0.15;
    let px_contact = paint_dabs(&mut r, &doc, s_contact, &[d_contact], extent, 7, true);
    let high = pixel_at(&px_contact, extent[0], 72, 64);
    let low = pixel_at(&px_contact, extent[0], 48, 64);
    assert!(high[3] > 0.2 && high[0] > high[2] * 5.0 && (high[3] - low[3]).abs() > 0.1, "contact+tooth: high={high:?} low={low:?}");

    let mut b_u_contact = colored_brush(
        vec![a_red, a_blue],
        vec![Some(PictureColor::Picture), Some(PictureColor::Picture)],
        64.0,
        BrushAccumulation::Uniform,
    );
    b_u_contact.grain = Some(BrushGrain {
        texture: Some(grain_id),
        depth: 1.0,
        mode: GrainBlendMode::Contact,
        placement: GrainPlacement::CanvasFixed,
        ..Default::default()
    });
    let mut s_u_contact = DabStyle::for_brush(&b_u_contact, StrokeTool::Brush);
    s_u_contact.blend_space = BlendSpace::Linear;
    let [mut uc0, mut uc1] = make_pair(1.0, 1.0, 0.5, 1.0);
    uc0.radii = [28.0, 28.0];
    uc1.radii = [28.0, 28.0];
    uc0.material[0] = 1.0;
    uc1.material[0] = 1.0;
    uc0.material[3] = 0.6;
    uc1.material[3] = 0.6;
    uc0.contact[1] = 0.005;
    uc1.contact[1] = 0.005;
    let px_uc = paint_dabs(&mut r, &doc, s_u_contact, &[uc0, uc1], extent, 10, true);
    let puc = pixel_at(&px_uc, extent[0], 48, 64);
    assert!(
        puc[3] > 0.15 && puc[3] < 0.85
            && (puc[0] / puc[3] - (red_lin[0] * 0.5 + blue_lin[0] * 0.5)).abs() < 0.03
            && (puc[2] / puc[3] - (red_lin[2] * 0.5 + blue_lin[2] * 0.5)).abs() < 0.03,
        "uniform picture over fractional contact ceiling: {puc:?}"
    );

    let split_ga: Vec<u8> = (0..32)
        .flat_map(|_| (0..32).flat_map(|x| [if x < 16 { 0u8 } else { 255u8 }, 255u8]))
        .collect();
    let ground_u8 = [240u8, 240, 240, 255];
    let mut doc_u8 = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    paint_mut(&mut doc_u8).base = Some(PaintBase::new(rgba8_source(extent, |_, _| ground_u8).into()));
    let mut r_u8 = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let a_split = upload_tip_picture(&mut r_u8, "test:ct-split-ga", PixelFormat::GrayAlpha8, 32, 32, split_ga);
    let make_two_ink = |opacity: f32| {
        let mut b = colored_brush(vec![a_split.clone()], vec![Some(PictureColor::SecondColor)], 32.0, BrushAccumulation::Uniform);
        b.opacity = opacity;
        let mut s = DabStyle::for_brush(&b, StrokeTool::Brush);
        s.blend_space = BlendSpace::Perceptual;
        s
    };
    let d_first = make_dab([56.0, 64.0], 16.0, srgb_hex(0x2060C0), 1.0, 1.0);
    let d_second = make_dab([72.0, 64.0], 16.0, srgb_hex(0x2060C0), 1.0, 1.0);
    let px_100 = paint_dabs(&mut r_u8, &doc_u8, make_two_ink(1.0), &[d_first, d_second], extent, 11, true);
    let px_50 = paint_dabs(&mut r_u8, &doc_u8, make_two_ink(0.5), &[d_first, d_second], extent, 12, true);
    let got_100 = linear_to_srgb_u8(pixel_at(&px_100, extent[0], 64, 64));
    let got_50 = linear_to_srgb_u8(pixel_at(&px_50, extent[0], 64, 64));
    let main_u8 = [0x20u8, 0x60, 0xC0];
    for c in 0..3 {
        assert!(got_100[c].abs_diff(main_u8[c]) <= 1, "offset two-ink 100%: got={got_100:?} want={main_u8:?}");
        let mid = (u16::from(got_100[c]) + u16::from(ground_u8[c])).div_ceil(2) as u8;
        assert!(got_50[c].abs_diff(mid) <= 1, "offset two-ink 50%: got={got_50:?} want_mid={mid} (100%={got_100:?})");
    }
}

#[test]
fn all_second_brush_joins_wet_edge_and_second_only_pixels() {
    let extent = [128, 128];
    let doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::F32, BlendSpace::Linear);
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 }).unwrap();

    let pic = [20u8, 220, 40, 255].repeat(32 * 32);
    let main_asset = upload_tip_picture(&mut r, "test:ct-sec-main", PixelFormat::Rgba8Unorm, 32, 32, pic);
    let sec_asset = upload_tip_picture(&mut r, "test:ct-sec-sub", PixelFormat::R8Unorm, 32, 32, vec![180u8; 32 * 32]);

    let main_swatch = [0.85, 0.1, 0.15, 1.0];
    for join in SecondBrushJoin::ALL {
        if !join.is_active() { continue; }
        let mut main = colored_brush(vec![main_asset.clone()], vec![Some(PictureColor::Picture)], 32.0, BrushAccumulation::Flow);
        main.color_rgba_linear = main_swatch;
        main.rendering.wet_edge = 0.7;
        let mut sub = colored_brush(vec![sec_asset.clone()], vec![], 32.0, BrushAccumulation::Flow);
        sub.tip_colors = Default::default();
        main.second_brush = Some(BrushSecond {
            brush: Box::new(sub),
            join,
            strength: 1.0,
            size_ratio: 1.0,
            size_offset: 0.0,
            main_size: None,
            main_flow: join.paints_outside_main().then_some(1.0),
        });
        let mut style = DabStyle::for_brush(&main, StrokeTool::Brush);
        style.blend_space = BlendSpace::Linear;

        let main_dab = make_dab([48.0, 64.0], 16.0, [1.0; 4], 0.8, 1.0);
        let sec_overlap = make_dab([48.0, 64.0], 16.0, [1.0; 4], 0.8, 1.0).as_second_tip();
        let sec_alone = make_dab([96.0, 64.0], 16.0, [1.0; 4], 0.8, 1.0).as_second_tip();
        let px = paint_dabs(&mut r, &doc, style, &[main_dab, sec_overlap, sec_alone], extent, join as u64 + 1, true);

        let over = pixel_at(&px, extent[0], 48, 64);
        let alone = pixel_at(&px, extent[0], 96, 64);
        if join == SecondBrushJoin::Normal {
            assert!(over[3] > 0.7 && over[1] > over[2] * 3.0, "Normal overlap keeps green picture: {over:?}");
            assert!(alone[3] > 0.4, "Normal second-only lands: {alone:?}");
            assert!(
                alone[0] / alone[3] > 0.75 && alone[1] / alone[3] < 0.2,
                "Normal second-only uses stroke main color without wet-edge darkening: {alone:?}"
            );
            let mut no_edge = main.clone();
            no_edge.rendering.wet_edge = 0.0;
            let mut s_no_edge = DabStyle::for_brush(&no_edge, StrokeTool::Brush);
            s_no_edge.blend_space = BlendSpace::Linear;
            let px_no_edge = paint_dabs(&mut r, &doc, s_no_edge, &[main_dab, sec_overlap, sec_alone], extent, join as u64 + 100, true);
            let alone_no_edge = pixel_at(&px_no_edge, extent[0], 96, 64);
            for c in 0..4 {
                assert!((alone[c] - alone_no_edge[c]).abs() < 1e-4, "no wet-edge rim outside main mark: {alone:?} vs {alone_no_edge:?}");
            }
        } else {
            assert_eq!(alone[3], 0.0, "{join:?} should not paint outside main");
            if over[3] > 0.05 {
                assert!(over[1] > over[0] * 2.0 && over[1] > over[2] * 2.0, "{join:?} keeps green picture pigment: {over:?}");
            }
        }
    }
}

#[test]
fn spaces_depths_hdr_erase_mask_selection_alpha_lock_flips_and_no_aa() {
    let extent = [128, 128];
    let mut split_rgba = vec![0u8; 32 * 32 * 4];
    for y in 0..32 {
        for x in 0..32 {
            let i = (y * 32 + x) * 4;
            if x < 16 {
                split_rgba[i..i + 4].copy_from_slice(&[255, 0, 0, 180]);
            } else {
                split_rgba[i..i + 4].copy_from_slice(&[0, 0, 255, 255]);
            }
        }
    }

    for depth in [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16, SampleDepth::F32] {
        let color = DocumentColor { space: RgbSpace::DisplayP3, depth };
        let doc = doc_color(extent, color.space, depth, BlendSpace::Linear);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let asset = upload_tip_picture(&mut r, "test:ct-p3", PixelFormat::Rgba8Unorm, 32, 32, split_rgba.clone());
        let brush = colored_brush(vec![asset], vec![Some(PictureColor::Picture)], 64.0, BrushAccumulation::Flow);
        let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        style.blend_space = BlendSpace::Linear;
        let dab = make_dab([64.0, 64.0], 32.0, [1.0; 4], 1.0, 1.0);
        let px = paint_dabs(&mut r, &doc, style, &[dab], extent, 1, true);
        let left = pixel_at(&px, extent[0], 48, 64);
        let expected_p3_red = layer_core::color::rgb::apply(
            RgbSpace::Srgb.linear_transform(RgbSpace::DisplayP3),
            [1.0, 0.0, 0.0],
        );
        for c in 0..3 {
            assert!(
                ((left[c] / left[3]) as f64 - expected_p3_red[c]).abs() < 0.03,
                "DisplayP3 {depth:?} ch {c}: got={} want={}",
                left[c] / left[3],
                expected_p3_red[c]
            );
        }
    }

    let hdr_color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let hdr_doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::F32, BlendSpace::Linear);
    let mut r = WgpuRasterizer::new_native_headless(hdr_color).unwrap();
    let ga_asset = upload_tip_picture(&mut r, "test:ct-hdr-ga", PixelFormat::GrayAlpha8, 32, 32, [255u8, 255].repeat(32 * 32));
    let mut hdr_brush = colored_brush(vec![ga_asset.clone()], vec![Some(PictureColor::SecondColor)], 48.0, BrushAccumulation::Flow);
    hdr_brush.color_dynamics.secondary_color_rgba_linear = [2.4, 0.2, -0.1, 1.0];
    let mut hdr_style = DabStyle::for_brush(&hdr_brush, StrokeTool::Brush);
    hdr_style.blend_space = BlendSpace::Linear;
    assert_eq!(binning::classify_storage(&hdr_style, &[make_dab([64.0, 64.0], 24.0, [0.5, 0.5, 0.5, 1.0], 1.0, 1.0)], false, RgbSpace::Srgb, SampleDepth::U8), StorageMode::ColorHdr16);
    assert_eq!(binning::classify_storage(&hdr_style, &[make_dab([64.0, 64.0], 24.0, [0.5, 0.5, 0.5, 1.0], 1.0, 1.0)], false, RgbSpace::Srgb, SampleDepth::F32), StorageMode::ColorF32);
    let px_hdr = paint_dabs(&mut r, &hdr_doc, hdr_style, &[make_dab([64.0, 64.0], 24.0, [0.5, 0.5, 0.5, 1.0], 1.0, 1.0)], extent, 1, true);
    let ph = pixel_at(&px_hdr, extent[0], 64, 64);
    assert!(ph[0] > 2.2 && ph[2] < -0.05, "HDR second color preserved: {ph:?}");

    let split_asset = upload_tip_picture(&mut r, "test:ct-split", PixelFormat::Rgba8Unorm, 32, 32, split_rgba);
    let mut flip_brush = colored_brush(vec![split_asset.clone()], vec![Some(PictureColor::Picture)], 64.0, BrushAccumulation::Flow);
    flip_brush.rendering.anti_aliasing = false;
    let mut flip_style = DabStyle::for_brush(&flip_brush, StrokeTool::Brush);
    flip_style.blend_space = BlendSpace::Linear;
    let mut flipped_dab = make_dab([64.0, 64.0], 32.0, [1.0; 4], 1.0, 1.0);
    flipped_dab.texture_sign = [-1.0, 1.0];
    flipped_dab.previous_contact = [0.25, 0.0, 0.0, 0.0];
    let px_flip = paint_dabs(&mut r, &hdr_doc, flip_style, &[flipped_dab], extent, 2, true);
    let left_flipped = pixel_at(&px_flip, extent[0], 48, 64);
    let right_flipped = pixel_at(&px_flip, extent[0], 80, 64);
    assert!(left_flipped[2] > left_flipped[0] * 5.0, "flip X moves blue left: {left_flipped:?}");
    assert!(right_flipped[0] / right_flipped[3] > 0.95 && right_flipped[2] < 0.05, "no_aa+tilt_fade unpremultiplies before threshold: {right_flipped:?}");

    let mut base_doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    paint_mut(&mut base_doc).base = Some(PaintBase::new(rgba8_source(extent, |x, _| if x < 64 { [200, 200, 200, 255] } else { [0, 0, 0, 0] }).into()));
    let mut r8 = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let a8 = upload_tip_picture(&mut r8, "test:ct-u8", PixelFormat::Rgba8Unorm, 32, 32, [0u8, 255, 0, 255].repeat(32 * 32));
    let b8 = colored_brush(vec![a8.clone()], vec![Some(PictureColor::Picture)], 64.0, BrushAccumulation::Flow);

    let mut lock_style = DabStyle::for_brush(&b8, StrokeTool::Brush);
    lock_style.blend_space = BlendSpace::Perceptual;
    lock_style.alpha_locked = true;
    let px_lock = paint_dabs(&mut r8, &base_doc, lock_style, &[make_dab([64.0, 64.0], 32.0, [1.0; 4], 1.0, 1.0)], extent, 1, true);
    assert!(pixel_at(&px_lock, extent[0], 48, 64)[1] > 0.9 && pixel_at(&px_lock, extent[0], 80, 64)[3] == 0.0, "alpha lock");

    let mut sel_style = DabStyle::for_brush(&b8, StrokeTool::Brush);
    sel_style.blend_space = BlendSpace::Perceptual;
    sel_style.selection = Some(Arc::new(
        Selection::polygon(vec![
            Point { x: 64.0, y: 0.0 },
            Point { x: 128.0, y: 0.0 },
            Point { x: 128.0, y: 128.0 },
            Point { x: 64.0, y: 128.0 },
        ])
        .unwrap(),
    ));
    let px_sel = paint_dabs(&mut r8, &base_doc, sel_style, &[make_dab([64.0, 64.0], 32.0, [1.0; 4], 1.0, 1.0)], extent, 2, true);
    assert!(pixel_at(&px_sel, extent[0], 80, 64)[1] > 0.9 && pixel_at(&px_sel, extent[0], 48, 64)[0] > 0.5, "selection preserves pigment");

    let erase_style = DabStyle::for_brush(&b8, StrokeTool::Eraser);
    assert!(!erase_style.has_active_tip_colors());
    let px_erase = paint_dabs(&mut r8, &base_doc, erase_style, &[make_dab([48.0, 64.0], 16.0, [1.0; 4], 1.0, 1.0)], extent, 3, true);
    assert!(pixel_at(&px_erase, extent[0], 48, 64)[3] < 0.01, "erase clears alpha");

    let mut mask_doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    paint_mut(&mut mask_doc).base = Some(PaintBase::new(rgba8_source(extent, |_, _| [255, 255, 255, 255]).into()));
    let mut mask = reveal_all(extent, [0; 2]);
    mask.source.default_coverage = 0.0;
    set_mask(&mut mask_doc, mask);
    let mtid = SourceTarget::Coverage(mask_snapshot(&mask_doc).target);
    let mask_style = DabStyle::for_brush(&b8.normalized_for_mask(), StrokeTool::Brush);
    assert!(!mask_style.has_active_tip_colors());
    submit_settled(
        &mut r8,
        FramePacket {
            reset_layers: true,
            dabs: &[make_dab([64.0, 64.0], 20.0, [1.0; 4], 1.0, 1.0)],
            dab_batches: &[make_batch(mtid, 4, DabBatchKind::Persistent, true, true, 0, 1, mask_style, extent)],
            ..packet(mask_doc.scene(), extent)
        },
    );
    let px_mask = canonical_pixels(&mut r8);
    assert!(pixel_at(&px_mask, extent[0], 64, 64)[3] > 0.99 && pixel_at(&px_mask, extent[0], 8, 8)[3] < 0.01, "mask paints alpha only");
}

#[test]
fn tiny_squashed_mixed_16_slot_array_no_fringes_and_block_crossings() {
    let extent = [256, 128];
    let doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::F32, BlendSpace::Linear);
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 }).unwrap();

    let mut fringe_art = vec![0u8; 64 * 64 * 4];
    for y in 16..48 {
        for x in 16..48 {
            let i = (y * 64 + x) * 4;
            fringe_art[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
        }
    }
    let fringe_asset = upload_tip_picture(&mut r, "test:ct-fringe", PixelFormat::Rgba8Unorm, 64, 64, fringe_art);
    let fringe_brush = colored_brush(vec![fringe_asset.clone()], vec![Some(PictureColor::Picture)], 12.0, BrushAccumulation::Flow);
    let mut fringe_style = DabStyle::for_brush(&fringe_brush, StrokeTool::Brush);
    fringe_style.blend_space = BlendSpace::Linear;

    let shrunk_dab = make_dab([40.0, 64.0], 6.0, [1.0; 4], 1.0, 1.0);
    let mut squashed_dab = make_dab([80.0, 64.0], 20.0, [1.0; 4], 1.0, 1.0);
    squashed_dab.radii = [20.0, 5.0];
    let tiny_dab = make_dab([120.0, 64.0], 0.8, [1.0; 4], 1.0, 1.0);
    let px = paint_dabs(&mut r, &doc, fringe_style, &[shrunk_dab, squashed_dab, tiny_dab], extent, 1, true);

    let mut edge_pixels = 0;
    for y in 52..76 {
        for x in 28..52 {
            let p = pixel_at(&px, extent[0], x, y);
            if p[3] > 0.02 && p[3] < 0.98 {
                edge_pixels += 1;
                assert!(p[0] / p[3] > 0.95 && p[1] / p[3] < 0.03 && p[2] / p[3] < 0.03, "dark fringe at ({x},{y}): {p:?}");
            }
        }
    }
    assert!(edge_pixels > 0);
    let sq = pixel_at(&px, extent[0], 80, 64);
    assert!(sq[3] > 0.9 && sq[0] / sq[3] > 0.95 && sq[1] / sq[3] < 0.03, "squashed tip: {sq:?}");
    let tiny = pixel_at(&px, extent[0], 120, 64);
    assert!(tiny[3] > 0.05 && tiny[0] / tiny[3] > 0.95 && tiny[1] / tiny[3] < 0.03, "tiny cone mean_pigment: {tiny:?}");

    let gray_1024 = upload_tip_picture(&mut r, "test:ct-mix-g1024", PixelFormat::R8Unorm, 1024, 1024, vec![255u8; 1024 * 1024]);
    let ga_512 = upload_tip_picture(&mut r, "test:ct-mix-ga512", PixelFormat::GrayAlpha8, 512, 512, [255u8, 255].repeat(512 * 512));
    let rgba_512 = upload_tip_picture(&mut r, "test:ct-mix-rgba512", PixelFormat::Rgba8Unorm, 512, 512, [0u8, 255, 0, 255].repeat(512 * 512));
    let mut assets = vec![gray_1024.clone(), ga_512.clone(), rgba_512.clone(), rgba_512.clone()];
    let mut colors = vec![None, Some(PictureColor::SecondColor), Some(PictureColor::Picture), Some(PictureColor::Main)];
    for i in 4..16 {
        assets.push(if i % 2 == 0 { gray_1024.clone() } else { ga_512.clone() });
        colors.push(if i == 15 { Some(PictureColor::SecondColor) } else { None });
    }
    let mut mix_brush = colored_brush(assets, colors, 24.0, BrushAccumulation::Flow);
    mix_brush.color_rgba_linear = [0.1, 0.1, 0.9, 1.0];
    mix_brush.color_dynamics.secondary_color_rgba_linear = [0.9, 0.9, 0.1, 1.0];
    let mut mix_style = DabStyle::for_brush(&mix_brush, StrokeTool::Brush);
    mix_style.blend_space = BlendSpace::Linear;

    let resolved_tip = resolve_tip_source(&mut r, &mix_style).unwrap();
    assert_eq!(resolved_tip.side, layer_core::tip_masks::MAX_TIP_SIDE);

    let mut slot_dabs = Vec::new();
    for (k, slot) in [0usize, 1, 2, 3, 15].into_iter().enumerate() {
        let mut d = make_dab([28.0 + k as f32 * 48.0, 64.0], 14.0, mix_brush.color_rgba_linear, 1.0, 1.0);
        d.previous[3] = slot as f32;
        slot_dabs.push(d);
    }
    let px_mix = paint_dabs(&mut r, &doc, mix_style.clone(), &slot_dabs, extent, 2, true);
    let p0 = pixel_at(&px_mix, extent[0], 28, 64);
    let p1 = pixel_at(&px_mix, extent[0], 76, 64);
    let p2 = pixel_at(&px_mix, extent[0], 124, 64);
    let p3 = pixel_at(&px_mix, extent[0], 172, 64);
    let p15 = pixel_at(&px_mix, extent[0], 220, 64);
    assert!(p0[2] > 0.8 && p0[0] < 0.2, "slot 0 Gray8 main blue: {p0:?}");
    assert!(p1[0] > 0.8 && p1[1] > 0.8 && p1[2] < 0.2, "slot 1 GrayAlpha second yellow: {p1:?}");
    assert!(p2[1] > 0.9 && p2[0] < 0.1 && p2[2] < 0.1, "slot 2 Rgba picture green: {p2:?}");
    assert!(p3[2] > 0.8 && p3[0] < 0.2, "slot 3 Rgba Main dormant blue: {p3:?}");
    assert!(p15[0] > 0.8 && p15[1] > 0.8 && p15[2] < 0.2, "slot 15 GrayAlpha second yellow: {p15:?}");

    let big_extent = [512, 256];
    let big_doc = doc_color(big_extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    let mut r_blk = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    r_blk.stamp.pools[StorageMode::ColorSdr.index()] = Some(BlockPool::with_max_slots(
        &r_blk.device, &r_blk.raster_tiers.paint, StorageMode::ColorSdr, 16,
    ));
    let blk_asset = upload_tip_picture(&mut r_blk, "test:ct-blk", PixelFormat::Rgba8Unorm, 32, 32, [220u8, 80, 30, 255].repeat(32 * 32));
    let blk_brush = colored_brush(vec![blk_asset], vec![Some(PictureColor::Picture)], 40.0, BrushAccumulation::Flow);
    let mut blk_style = DabStyle::for_brush(&blk_brush, StrokeTool::Brush);
    blk_style.blend_space = BlendSpace::Perceptual;
    let mut blk_dabs = Vec::new();
    for y in [64.0, 192.0] {
        for i in 0..12 {
            blk_dabs.push(make_dab([32.0 + i as f32 * 40.0, y], 24.0, [1.0; 4], 1.0, 1.0));
        }
    }
    let big_tid = target(&big_doc);
    submit_ready(
        &mut r_blk,
        FramePacket {
            reset_layers: true,
            dabs: &blk_dabs,
            dab_batches: &[make_batch(
                big_tid,
                3,
                DabBatchKind::Persistent,
                true,
                false,
                0,
                blk_dabs.len() as u32,
                blk_style.clone(),
                big_extent,
            )],
            ..packet(big_doc.scene(), big_extent)
        },
    )
    .unwrap();
    let live_blocks = r_blk.stamp.pools[StorageMode::ColorSdr.index()].as_ref().unwrap().block_count();
    assert!(live_blocks >= 2, "expected >= 2 ColorSdr blocks, got {live_blocks}");
    let live_blk = canonical_pixels(&mut r_blk);
    submit_settled(
        &mut r_blk,
        FramePacket {
            reset_layers: false,
            dabs: &[],
            dab_batches: &[make_batch(
                big_tid,
                3,
                DabBatchKind::Persistent,
                false,
                true,
                0,
                0,
                blk_style,
                big_extent,
            )],
            ..packet(big_doc.scene(), big_extent)
        },
    );
    let px_blk = canonical_pixels(&mut r_blk);
    assert_eq!(live_blk, px_blk, "block crossing live vs committed");
    for y in [64u32, 192] {
        for i in [0u32, 5, 11] {
            let p = pixel_at(&px_blk, big_extent[0], 32 + i * 40, y);
            assert!(p[3] > 0.99 && p[0] > p[2] * 3.0, "block crossing dab ({i},{y}): {p:?}");
        }
    }
}

#[test]
fn live_commit_update_last_stroke_cancel_undo_previews_and_warmup() {
    let extent = [128, 128];
    let doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    let ga = [255u8, 255].repeat(32 * 32);
    let init_brush = colored_brush(
        vec![AssetId::from("test:ct-live")],
        vec![Some(PictureColor::SecondColor)],
        32.0,
        BrushAccumulation::Flow,
    );
    let (mut input, mut eng) = engine(doc, init_brush.clone(), extent, false);
    let asset = upload_tip_picture(eng.backend_mut(), "test:ct-live", PixelFormat::GrayAlpha8, 32, 32, ga);
    let brush = colored_brush(vec![asset.clone()], vec![Some(PictureColor::SecondColor)], 32.0, BrushAccumulation::Flow);

    let key_active = crate::startup::ShaderBrushKey::new(eng.document(), &brush);
    let mut dormant = brush.clone();
    dormant.tip_colors = Arc::from([Some(PictureColor::Main)]);
    let key_dormant = crate::startup::ShaderBrushKey::new(eng.document(), &dormant);
    assert!(key_active != key_dormant);

    let mut needs = crate::compile::Needs::default();
    needs.brush(eng.backend(), eng.document(), &brush, None);
    let expected_accum = eng.backend().pipelines.stamp.accum_pipeline(StorageMode::ColorSdr, 0).identity();
    assert!(needs.compute.iter().any(|p| p.identity() == expected_accum), "warmup must compile ColorSdr accum");

    eng.set_brush(brush.clone()).unwrap();
    eng.set_live_contact(Some(LiveContactMetadata {
        preset_id: 77,
        contact_generation: 1,
        primary_color_linear: brush.color_rgba_linear,
    }));
    settle(&mut eng);

    let settle_live = |eng: &mut layer_engine::CanvasEngine<WgpuRasterizer>, stage: &str| {
        wait_until(stage, || {
            eng.backend_mut().poll_startup().unwrap();
            while let Some(job) = eng.take_live_edit_dab_job() {
                let id = job.id;
                let encoded = job.encode_request().unwrap();
                let reply = layer_engine::live_edit_dabs_worker_job(encoded);
                eng.complete_live_edit_dab_job(id, layer_engine::LiveEditDabJob::decode_reply(reply));
            }
            eng.render_frame().unwrap();
            let _ = eng.poll_stamp_publication().unwrap();
            let pending = [
                eng.has_pending_input(),
                eng.has_pending_document_edits(),
                eng.live_edit_settle_pending(),
                eng.live_edit_work_pending(),
                eng.backend().next_frame() == layer_render::FrameDemand::Work,
            ];
            if pending.contains(&true) {
                Err((pending, eng.backend().outstanding_terms()))
            } else {
                Ok(())
            }
        });
    };

    let pts = stroke(1, 5, |t| ([28.0 + 72.0 * t, 64.0], 0.85));
    for &ev in &pts[..pts.len() - 1] {
        input.push(ev).unwrap();
        eng.capture_queued_contact(ev);
    }
    let mid_ts = pts[pts.len() - 2].timestamp_ns;
    wait_until("live stroke renders", || {
        eng.backend_mut().poll_startup().unwrap();
        eng.backend_mut().wait_idle().unwrap();
        eng.render_frame_at(mid_ts).unwrap();
        let terms = eng.backend().outstanding_terms();
        let blocking = terms
            .iter()
            .any(|(term, _)| matches!(*term, "startup" | "stamp display" | "held frame" | "settling"));
        if eng.has_pending_input() || eng.backend().has_pending_submission() || blocking {
            Err(())
        } else {
            Ok(())
        }
    });
    let live_px = canonical_pixels(eng.backend_mut());

    let up = *pts.last().unwrap();
    input.push(up).unwrap();
    eng.capture_queued_contact(up);
    wait_until("stroke up processes", || {
        eng.backend_mut().poll_startup().unwrap();
        eng.backend_mut().wait_idle().unwrap();
        eng.render_frame_at(up.timestamp_ns).unwrap();
        if eng.has_pending_input() { Err(()) } else { Ok(()) }
    });
    settle_live(&mut eng, "commit stroke");
    let committed_px = canonical_pixels(eng.backend_mut());
    assert!(pixel_at(&committed_px, extent[0], 64, 64)[3] > 0.99);
    let live_u8 = linear_to_srgb_u8(pixel_at(&live_px, extent[0], 64, 64));
    let commit_u8 = linear_to_srgb_u8(pixel_at(&committed_px, extent[0], 64, 64));
    assert_eq!(live_u8, commit_u8, "live preview equals committed");
    assert_eq!(commit_u8, [0xF0, 0xB0, 0x00, 0xFF]);

    let mut edited = brush.clone();
    edited.color_dynamics.secondary_color_rgba_linear = srgb_hex(0x20D040);
    let preview_res = eng.preview_last_stroke(1, LiveBrushEdit::replace(edited));
    assert_eq!(preview_res, LiveEditSubmitResult::Accepted);
    wait_until("preview live edit", || {
        eng.backend_mut().poll_startup().unwrap();
        while let Some(job) = eng.take_live_edit_dab_job() {
            let id = job.id;
            let encoded = job.encode_request().unwrap();
            let reply = layer_engine::live_edit_dabs_worker_job(encoded);
            eng.complete_live_edit_dab_job(id, layer_engine::LiveEditDabJob::decode_reply(reply));
        }
        eng.render_frame().unwrap();
        eng.backend_mut().wait_idle().unwrap();
        let terms = eng.backend().outstanding_terms();
        let blocking = terms
            .iter()
            .any(|(term, _)| matches!(*term, "startup" | "stamp display" | "held frame" | "settling"));
        if eng.live_edit_work_pending() || eng.backend().has_pending_submission() || blocking {
            Err((eng.live_edit_work_pending(), eng.backend().has_pending_submission(), terms))
        } else {
            Ok(())
        }
    });
    let edited_px = canonical_pixels(eng.backend_mut());
    let edited_u8 = linear_to_srgb_u8(pixel_at(&edited_px, extent[0], 64, 64));
    for c in 0..3 {
        assert!(edited_u8[c].abs_diff([0x20, 0xD0, 0x40][c]) <= 1, "live edit second color: {edited_u8:?}");
    }

    eng.cancel_live_edit_preview(Some(1));
    settle_live(&mut eng, "cancel live edit");
    assert_eq!(canonical_pixels(eng.backend_mut()), committed_px, "cancel restores committed");

    let mut toggled_off = brush.clone();
    toggled_off.tip_colors = Arc::from([Some(PictureColor::Main)]);
    let commit_res = eng.settle_last_stroke(LiveBrushEdit::replace(toggled_off));
    assert_eq!(commit_res, LiveEditSubmitResult::Accepted);
    settle_live(&mut eng, "settle live edit");
    let toggled_u8 = linear_to_srgb_u8(pixel_at(&canonical_pixels(eng.backend_mut()), extent[0], 64, 64));
    for c in 0..3 {
        assert!(toggled_u8[c].abs_diff([0x20, 0x60, 0xC0][c]) <= 1, "toggle off returns to main color: {toggled_u8:?}");
    }

    let retry_undo = |eng: &mut layer_engine::CanvasEngine<WgpuRasterizer>| {
        wait_until("undo completes", || match eng.undo() {
            Err(layer_core::DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit")) => {
                eng.render_frame().unwrap();
                eng.backend_mut().wait_idle().unwrap();
                Err(())
            }
            Ok(true) => Ok(()),
            other => panic!("unexpected undo result: {other:?}"),
        });
        settle(eng);
    };
    retry_undo(&mut eng);
    assert_eq!(pixel_at(&canonical_pixels(eng.backend_mut()), extent[0], 64, 64)[3], 0.0, "undo clears edited stroke");

    let mut r_prev = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::U8 }).unwrap();
    let p_asset = upload_tip_picture(&mut r_prev, "test:ct-prev", PixelFormat::Rgba8Unorm, 32, 32, [230u8, 50, 40, 255].repeat(32 * 32));
    let s_asset = upload_tip_picture(&mut r_prev, "test:ct-prev-sec", PixelFormat::R8Unorm, 32, 32, vec![255u8; 32 * 32]);
    let mut pb = colored_brush(vec![p_asset], vec![Some(PictureColor::Picture)], 40.0, BrushAccumulation::Flow);
    pb.rendering.wet_edge = 0.5;
    let mut sub = colored_brush(vec![s_asset], vec![], 40.0, BrushAccumulation::Flow);
    sub.tip_colors = Default::default();
    pb.second_brush = Some(BrushSecond {
        brush: Box::new(sub),
        join: SecondBrushJoin::Normal,
        strength: 1.0,
        size_ratio: 1.0,
        size_offset: 0.0,
        main_size: None,
        main_flow: Some(1.0),
    });
    let mut pstyle = DabStyle::for_brush(&pb, StrokeTool::Brush);
    pstyle.blend_space = BlendSpace::Perceptual;
    let dabs = vec![
        make_dab([48.0, 40.0], 20.0, [1.0; 4], 1.0, 1.0),
        make_dab([144.0, 40.0], 20.0, [1.0; 4], 1.0, 1.0).as_second_tip(),
    ];
    let req = BrushStampRequest {
        style: pstyle.clone(),
        dabs: dabs.clone(),
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 192.0, y: 80.0 } },
        shape_strength: None,
        size: [192, 80],
        colored_ground: None,
        pad: false,
    };
    let rgba_img = stamp_preview_readback(&mut r_prev, req, 1001);
    assert_eq!(rgba_img.stride, 192 * 4);
    let main_i = (40 * 192 + 48) * 4;
    let sec_i = (40 * 192 + 144) * 4;
    assert!(rgba_img.bytes[main_i + 3] > 240 && rgba_img.bytes[main_i] > 190 && rgba_img.bytes[main_i + 2] < 80, "preview RGBA main: {:?}", &rgba_img.bytes[main_i..main_i + 4]);
    assert!(rgba_img.bytes[sec_i + 3] > 240 && rgba_img.bytes[sec_i + 2] > 140 && rgba_img.bytes[sec_i] < 80, "preview RGBA second underlay: {:?}", &rgba_img.bytes[sec_i..sec_i + 4]);

    let shape_req = BrushStampRequest {
        style: pstyle,
        dabs,
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 192.0, y: 80.0 } },
        shape_strength: Some(1.0),
        size: [192, 80],
        colored_ground: None,
        pad: false,
    };
    let a8_img = stamp_preview_readback(&mut r_prev, shape_req, 1002);
    assert_eq!(a8_img.stride, 192);
}

#[test]
fn normal_second_preview_with_finished_pass_matches_canvas_across_both_slots() {
    let extent = [512u32, 512];
    let doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let p_asset = upload_tip_picture(&mut r, "test:ct-fin-main", PixelFormat::Rgba8Unorm, 32, 32, [230u8, 50, 40, 255].repeat(32 * 32));
    let s_asset = upload_tip_picture(&mut r, "test:ct-fin-sec", PixelFormat::R8Unorm, 32, 32, vec![255u8; 32 * 32]);
    let mut grain_bytes = vec![0u8; 512 * 512];
    for y in 0..64 {
        for x in 0..512 {
            grain_bytes[y * 512 + x] = 255;
        }
    }
    let g_asset = upload_tip_picture(&mut r, "test:ct-fin-grain", PixelFormat::R8Unorm, 512, 512, grain_bytes);
    let mut b = colored_brush(vec![p_asset], vec![Some(PictureColor::Picture)], 24.0, BrushAccumulation::Flow);
    let mut sub = colored_brush(vec![s_asset], vec![], 24.0, BrushAccumulation::Flow);
    sub.tip_colors = Default::default();
    sub.opacity = 0.5;
    sub.grain = Some(layer_core::BrushGrain {
        placement: layer_core::GrainPlacement::PerStroke,
        depth: 1.0,
        scale: 1.0,
        mode: layer_core::GrainBlendMode::Multiply,
        texture: Some(g_asset),
        ..Default::default()
    });
    b.second_brush = Some(BrushSecond {
        brush: Box::new(sub),
        join: SecondBrushJoin::Normal,
        strength: 1.0,
        size_ratio: 1.0,
        size_offset: 0.0,
        main_size: None,
        main_flow: Some(1.0),
    });
    let mut style = DabStyle::for_brush(&b, StrokeTool::Brush);
    style.blend_space = BlendSpace::Perceptual;
    style.stroke_color = Some([b.color_rgba_linear[0], b.color_rgba_linear[1], b.color_rgba_linear[2]]);
    let mut dabs = Vec::new();
    for sy in 0..8u32 {
        for sx in 0..8u32 {
            let base_x = (sx * 64) as f32;
            let base_y = (sy * 64) as f32;
            if sy == 0 {
                dabs.push(make_dab([base_x + 16.0, base_y + 32.0], 10.0, b.color_rgba_linear, 1.0, 1.0));
            }
            dabs.push(make_dab([base_x + 44.0, base_y + 32.0], 12.0, b.color_rgba_linear, 1.0, 1.0).as_second_tip());
        }
    }
    let canvas_lin = paint_dabs(&mut r, &doc, style.clone(), &dabs, extent, 1, true);
    let preview = stamp_preview_readback(&mut r, BrushStampRequest {
        style,
        dabs,
        bounds: Rect::from_extent(extent),
        shape_strength: None,
        size: extent,
        colored_ground: None,
        pad: false,
    }, 1010);
    assert_eq!(preview.stride, extent[0] * 4);
    let premul_srgb = |px: [f32; 4]| -> [u8; 4] {
        let a = px[3].clamp(0.0, 1.0);
        if a <= 1e-6 { return [0; 4]; }
        let ch = |v: f32| (RgbSpace::Srgb.encode(f64::from((v / a).clamp(0.0, 1.0))) * f64::from(a) * 255.0).round() as u8;
        [ch(px[0]), ch(px[1]), ch(px[2]), (a * 255.0).round() as u8]
    };
    for slot in 0..8u32 {
        let x = slot * 64 + 44;
        let c = premul_srgb(pixel_at(&canvas_lin, extent[0], x, 32));
        let off = (32 * extent[0] + x) as usize * 4;
        let p = [preview.bytes[off], preview.bytes[off + 1], preview.bytes[off + 2], preview.bytes[off + 3]];
        assert!(c[3] >= 110 && c[3] <= 145, "canvas second slot {slot} ({x},32) should be ~0.5 opacity: {c:?}");
        assert!(
            (0..4).all(|k| p[k].abs_diff(c[k]) <= 1),
            "preview slot {slot} ({x},32) mismatched canvas: preview={p:?} canvas={c:?}"
        );
    }
    for y in 0..64 {
        for x in 0..extent[0] {
            let c = premul_srgb(pixel_at(&canvas_lin, extent[0], x, y));
            let off = (y * extent[0] + x) as usize * 4;
            let p = [preview.bytes[off], preview.bytes[off + 1], preview.bytes[off + 2], preview.bytes[off + 3]];
            assert!(
                (0..4).all(|k| p[k].abs_diff(c[k]) <= 2),
                "preview mismatch at ({x},{y}): preview={p:?} canvas={c:?}"
            );
        }
    }
}

#[test]
fn empty_colored_batch_promotes_lower_existing_storage_to_style_minimum() {
    let extent = [128u32, 128];
    let pic_asset = AssetId::from("test:empty-batch-pic");
    let ga_asset = AssetId::from("test:empty-batch-ga");
    let pic_brush = colored_brush(vec![pic_asset], vec![Some(PictureColor::Picture)], 24.0, BrushAccumulation::Flow);
    let mut ga_brush = colored_brush(vec![ga_asset], vec![Some(PictureColor::SecondColor)], 24.0, BrushAccumulation::Flow);
    let off_canvas = [make_dab([-500.0, -500.0], 4.0, [0.5, 0.5, 0.5, 1.0], 1.0, 1.0)];
    let existing = Some((StorageMode::Scalar, [0.0; 3]));

    let pic_style = DabStyle::for_brush(&pic_brush, StrokeTool::Brush);
    for (space, depth, expected) in [
        (RgbSpace::Srgb, SampleDepth::U8, StorageMode::ColorSdr),
        (RgbSpace::DisplayP3, SampleDepth::U8, StorageMode::ColorSdr),
        (RgbSpace::Srgb, SampleDepth::F32, StorageMode::ColorF32),
    ] {
        let dec = binning::classify_batch_dabs(&pic_style, &off_canvas, extent, false, space, depth, existing);
        let direct = binning::classify_storage_for(&pic_style, &[], false, space, depth, existing);
        assert_eq!(dec.storage, expected, "picture {space:?} {depth:?}");
        assert_eq!(dec.storage, direct);
        assert!(dec.first_rgb.is_none());
    }

    ga_brush.color_dynamics.secondary_color_rgba_linear = [2.0, 0.5, 0.25, 1.0];
    let ga_style = DabStyle::for_brush(&ga_brush, StrokeTool::Brush);
    let dec = binning::classify_batch_dabs(&ga_style, &off_canvas, extent, false, RgbSpace::Srgb, SampleDepth::U8, existing);
    assert_eq!(dec.storage, StorageMode::ColorHdr16);
    assert_eq!(dec.storage, binning::classify_storage_for(&ga_style, &[], false, RgbSpace::Srgb, SampleDepth::U8, existing));

    let mask_dec = binning::classify_batch_dabs(&pic_style, &off_canvas, extent, true, RgbSpace::Srgb, SampleDepth::U8, existing);
    assert_eq!(mask_dec.storage, StorageMode::Scalar);
    let erase_style = DabStyle::for_brush(&pic_brush, StrokeTool::Eraser);
    let erase_dec = binning::classify_batch_dabs(&erase_style, &off_canvas, extent, false, RgbSpace::Srgb, SampleDepth::U8, existing);
    assert_eq!(erase_dec.storage, StorageMode::Scalar);
    let plain_brush = default_brush(DefaultBrushPreset::Paintbrush);
    let plain_style = DabStyle::for_brush(&plain_brush, StrokeTool::Brush);
    let reduced = Some((StorageMode::ReducedSingle, [0.2; 3]));
    assert_eq!(
        binning::classify_batch_dabs(&plain_style, &off_canvas, extent, false, RgbSpace::Srgb, SampleDepth::U8, reduced).storage,
        StorageMode::ReducedSingle
    );
}

fn strip_brush(
    tip_asset: AssetId,
    strip_asset: AssetId,
    color: Option<PictureColor>,
    diameter: f32,
    depth: f32,
    repeat_length: f32,
) -> BrushSnapshot {
    let mut b = colored_brush(vec![tip_asset], vec![], diameter, BrushAccumulation::Max);
    b.spacing = 0.05;
    b.aspect = 0.25;
    b.shape.follow_direction = 1.0;
    b.grain = Some(layer_core::BrushGrain {
        depth,
        texture: Some(strip_asset),
        placement: layer_core::GrainPlacement::FollowsStroke,
        mode: layer_core::GrainBlendMode::Multiply,
        repeat_length,
        start_at_stroke_start: true,
        color,
        ..Default::default()
    });
    b
}

fn bent_stroke_points() -> Vec<layer_core::StrokePoint> {
    (0..=36)
        .map(|i| {
            let t = i as f32 / 36.0;
            let x = 24.0 + 208.0 * t;
            let y = 96.0 + (t * std::f32::consts::PI * 1.5).sin() * 42.0;
            layer_core::StrokePoint {
                position: Point { x, y },
                pressure: 1.0,
                tilt: [0.0, 0.0],
                twist: 0.0,
                elapsed_micros: i as u32 * 5_000,
            }
        })
        .collect()
}

fn generate_stroke_dabs(
    doc: &Document,
    brush: &BrushSnapshot,
    tool: StrokeTool,
    points: &[layer_core::StrokePoint],
    id: u64,
) -> Vec<Dab> {
    let s = layer_core::Stroke::new(
        layer_core::StrokeId(id),
        target(doc),
        tool,
        brush.clone(),
        Arc::<[layer_core::StrokePoint]>::from(points),
    )
    .unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&s, doc.composition().color.space, &mut dabs);
    dabs
}

#[test]
fn colored_strip_bent_bar_odd_repeat_depths_tiny_cone_split_swatch_and_live_final() {
    let extent = [256u32, 192];
    let doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let bar = upload_tip_picture(&mut r, "test:cs-bar", PixelFormat::R8Unorm, 64, 64, vec![255u8; 64 * 64]);
    let mut odd_strip = vec![0u8; 27 * 19 * 4];
    for y in 0..19 {
        for x in 0..27 {
            let px = if x < 13 { [255u8, 0, 0, 128] } else { [0u8, 0, 255, 0] };
            let i = (y * 27 + x) * 4;
            odd_strip[i..i + 4].copy_from_slice(&px);
        }
    }
    let strip = upload_tip_picture(&mut r, "test:cs-odd-rgba", PixelFormat::Rgba8Unorm, 27, 19, odd_strip.clone());
    let pts = bent_stroke_points();

    let mut b_full = strip_brush(bar.clone(), strip.clone(), Some(PictureColor::Picture), 32.0, 1.0, 2.0);
    b_full.color_rgba_linear[3] = 0.0;
    let dabs_full = generate_stroke_dabs(&doc, &b_full, StrokeTool::Brush, &pts, 1);
    let mut style_full = DabStyle::for_brush(&b_full, StrokeTool::Brush);
    style_full.blend_space = BlendSpace::Perceptual;
    let px_full = paint_dabs(&mut r, &doc, style_full.clone(), &dabs_full, extent, 1, true);

    let (mut red_px, mut max_blue_on_full, mut clear_gap_px) = (0usize, 0u8, 0usize);
    for px in &px_full {
        let u = linear_to_srgb_u8(*px);
        if u[3] > 20 {
            max_blue_on_full = max_blue_on_full.max(u[2]);
            if u[0] > 235 && u[1] < 10 && u[2] < 5 && (118..=138).contains(&u[3]) {
                red_px += 1;
            }
        }
    }
    assert!(red_px > 200, "half-alpha red band must cover bent bar across repeats: red_px={red_px}");
    assert!(max_blue_on_full <= 2, "invisible blue must never bleed into half-alpha red: max_b={max_blue_on_full}");

    let mut b_half = strip_brush(bar.clone(), strip.clone(), Some(PictureColor::Picture), 32.0, 0.5, 2.0);
    b_half.color_rgba_linear = srgb_hex(0x20A040);
    b_half.color_rgba_linear[3] = 0.0;
    let dabs_half = generate_stroke_dabs(&doc, &b_half, StrokeTool::Brush, &pts, 2);
    let mut style_half = DabStyle::for_brush(&b_half, StrokeTool::Brush);
    style_half.blend_space = BlendSpace::Perceptual;
    let px_half = paint_dabs(&mut r, &doc, style_half, &dabs_half, extent, 2, true);
    for (p1, p05) in px_full.iter().zip(&px_half) {
        let u1 = linear_to_srgb_u8(*p1);
        let u05 = linear_to_srgb_u8(*p05);
        if u1[3] == 0 && u05[3] > 100 {
            assert!(
                u05[0].abs_diff(0x20) <= 6 && u05[1].abs_diff(0xA0) <= 6 && u05[2].abs_diff(0x40) <= 6,
                "half-depth clear texel must print main green: {u05:?}"
            );
            clear_gap_px += 1;
        }
    }
    assert!(clear_gap_px > 200, "half-depth clear gaps must print main color: {clear_gap_px}");

    let mut b_zero = strip_brush(bar.clone(), strip.clone(), Some(PictureColor::Picture), 32.0, 0.0, 2.0);
    b_zero.color_rgba_linear = srgb_hex(0x20A040);
    let dabs_zero = generate_stroke_dabs(&doc, &b_zero, StrokeTool::Brush, &pts, 3);
    let mut style_zero = DabStyle::for_brush(&b_zero, StrokeTool::Brush);
    style_zero.blend_space = BlendSpace::Perceptual;
    assert!(binning::resolve_batch_grain(&style_zero, &dabs_zero, 1.0).has_grain);
    let px_zero = paint_dabs(&mut r, &doc, style_zero, &dabs_zero, extent, 3, true);
    let (mut zero_red, mut zero_green) = (0usize, 0usize);
    for px in &px_zero {
        let u = linear_to_srgb_u8(*px);
        if u[3] > 240 {
            if u[0] > 235 && u[1] < 10 && u[2] < 5 { zero_red += 1; }
            if u[1] > 145 && u[0] < 45 { zero_green += 1; }
        }
    }
    assert!(zero_red > 200 && zero_green > 200, "depth 0 colored strip must show red and main fallback: red={zero_red} green={zero_green}");

    let plain_zero = strip_brush(bar.clone(), strip.clone(), None, 32.0, 0.0, 2.0);
    let plain_zero_style = DabStyle::for_brush(&plain_zero, StrokeTool::Brush);
    assert!(!binning::resolve_batch_grain(&plain_zero_style, &dabs_zero, 1.0).has_grain);

    let b_tiny = strip_brush(bar.clone(), strip.clone(), Some(PictureColor::Picture), 2.5, 1.0, 4.0);
    let dabs_tiny = generate_stroke_dabs(&doc, &b_tiny, StrokeTool::Brush, &pts, 4);
    let mut style_tiny = DabStyle::for_brush(&b_tiny, StrokeTool::Brush);
    style_tiny.blend_space = BlendSpace::Perceptual;
    let px_tiny = paint_dabs(&mut r, &doc, style_tiny, &dabs_tiny, extent, 4, true);
    assert!(
        px_tiny.iter().any(|p| {
            let u = linear_to_srgb_u8(*p);
            u[3] > 30 && u[0] > 200 && u[2] < 20
        }),
        "tiny cone tip with colored strip must still paint strip red"
    );

    let mid = dabs_full.len() / 2;
    let tid = target(&doc);
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &dabs_full[..mid],
            dab_batches: &[make_batch(tid, 5, DabBatchKind::Persistent, true, false, 0, mid as u32, style_full.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: false,
            dabs: &dabs_full[mid..],
            dab_batches: &[make_batch(tid, 5, DabBatchKind::Persistent, false, true, 0, (dabs_full.len() - mid) as u32, style_full.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px_split = canonical_pixels(&mut r);
    for (i, (a, b)) in px_full.iter().zip(&px_split).enumerate() {
        for c in 0..4 {
            assert!((a[c] - b[c]).abs() <= 2e-2, "split stroke mismatch at px {i} ch {c}: {a:?} vs {b:?}");
        }
    }

    let swatch = stamp_preview_readback(
        &mut r,
        BrushStampRequest {
            style: style_full.clone(),
            dabs: dabs_full.clone(),
            bounds: Rect::from_extent(extent),
            shape_strength: None,
            size: [192, 96],
            colored_ground: None,
            pad: false,
        },
        2001,
    );
    assert_eq!(swatch.stride, 192 * 4);
    assert!(
        swatch.bytes.as_chunks::<4>().0.iter().any(|p| p[3] > 60 && p[0] > 80 && p[2] < 8),
        "colored strip swatch preview must carry strip red without blue"
    );
    let shape_swatch = stamp_preview_readback(
        &mut r,
        BrushStampRequest {
            style: style_full,
            dabs: dabs_full,
            bounds: Rect::from_extent(extent),
            shape_strength: Some(1.0),
            size: [192, 96],
            colored_ground: None,
            pad: false,
        },
        2002,
    );
    assert_eq!(shape_swatch.stride, 192);

    let live_doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    let live_b = strip_brush(
        AssetId::from("test:cs-bar"),
        AssetId::from("test:cs-odd-rgba"),
        Some(PictureColor::Picture),
        32.0,
        1.0,
        2.0,
    );
    let (mut pen, mut eng) = engine(live_doc, live_b.clone(), extent, false);
    upload_tip_picture(eng.backend_mut(), "test:cs-bar", PixelFormat::R8Unorm, 64, 64, vec![255u8; 64 * 64]);
    upload_tip_picture(eng.backend_mut(), "test:cs-odd-rgba", PixelFormat::Rgba8Unorm, 27, 19, odd_strip);
    eng.set_brush(live_b).unwrap();
    settle(&mut eng);
    let evs = stroke(1, pts.len(), |t| {
        let x = 24.0 + 208.0 * t;
        let y = 96.0 + (t * std::f32::consts::PI * 1.5).sin() * 42.0;
        ([x, y], 1.0)
    });
    for &ev in &evs[..evs.len() - 1] {
        pen.push(ev).unwrap();
    }
    let mid_ts = evs[evs.len() - 2].timestamp_ns;
    wait_until("live colored strip renders", || {
        eng.backend_mut().poll_startup().unwrap();
        eng.backend_mut().wait_idle().unwrap();
        eng.render_frame_at(mid_ts).unwrap();
        let terms = eng.backend().outstanding_terms();
        let blocking = terms
            .iter()
            .any(|(term, _)| matches!(*term, "startup" | "stamp display" | "held frame" | "settling"));
        if eng.has_pending_input() || eng.backend().has_pending_submission() || blocking {
            Err((eng.has_pending_input(), eng.backend().has_pending_submission(), terms))
        } else {
            Ok(())
        }
    });
    let live_px = canonical_pixels(eng.backend_mut());
    let mut up = evs[evs.len() - 2];
    up.phase = layer_engine::PenPhase::Up;
    up.sequence += 1;
    up.timestamp_ns += 4_000_000;
    pen.push(up).unwrap();
    wait_until("colored strip up processes", || {
        eng.backend_mut().poll_startup().unwrap();
        eng.backend_mut().wait_idle().unwrap();
        eng.render_frame_at(up.timestamp_ns).unwrap();
        if eng.has_pending_input() { Err(()) } else { Ok(()) }
    });
    settle(&mut eng);
    let final_px = canonical_pixels(eng.backend_mut());
    assert!(
        live_px.iter().any(|p| {
            let u = linear_to_srgb_u8(*p);
            u[3] > 100 && u[0] > 235 && u[1] < 10 && u[2] < 5
        }),
        "live preview must show half-alpha red without blue"
    );
    assert_eq!(live_px, final_px, "live preview must match committed final stroke bit for bit");
}

#[test]
fn colored_strip_ignores_rgb_on_erase_mask_selection_paint_mixing_and_second_tip_but_keeps_through_selection() {
    let extent = [192u32, 128];
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let bar = upload_tip_picture(&mut r, "test:csi-bar", PixelFormat::R8Unorm, 32, 32, vec![255u8; 32 * 32]);
    let strip_red = upload_tip_picture(&mut r, "test:csi-red", PixelFormat::Rgba8Unorm, 24, 16, [240u8, 20, 20, 200].repeat(24 * 16));
    let strip_grn = upload_tip_picture(&mut r, "test:csi-grn", PixelFormat::Rgba8Unorm, 24, 16, [20u8, 220, 40, 200].repeat(24 * 16));
    let pts: Vec<layer_core::StrokePoint> = (0..=16)
        .map(|i| layer_core::StrokePoint {
            position: Point { x: 24.0 + i as f32 * 9.0, y: 64.0 },
            pressure: 1.0,
            tilt: [0.0, 0.0],
            twist: 0.0,
            elapsed_micros: i as u32 * 5_000,
        })
        .collect();

    let mut base_doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    paint_mut(&mut base_doc).base = Some(PaintBase::new(rgba8_source(extent, |_, _| [180, 180, 180, 255]).into()));

    let run_pair = |r: &mut WgpuRasterizer, doc: &Document, build: &dyn Fn(AssetId) -> (BrushSnapshot, StrokeTool), is_mask: bool, seed_id: u64| {
        let mut results = Vec::new();
        for (k, strip) in [strip_red.clone(), strip_grn.clone()].into_iter().enumerate() {
            let (b, tool) = build(strip);
            let dabs = generate_stroke_dabs(doc, &b, tool, &pts, seed_id + k as u64);
            let mut st = DabStyle::for_brush(&b, tool);
            st.blend_space = if is_mask { BlendSpace::Linear } else { BlendSpace::Perceptual };
            let px = paint_dabs(r, doc, st, &dabs, extent, seed_id + k as u64, true);
            results.push(px);
        }
        (results.remove(0), results.remove(0))
    };

    let (e_red, e_grn) = run_pair(&mut r, &base_doc, &|s| {
        (strip_brush(bar.clone(), s, Some(PictureColor::Picture), 28.0, 1.0, 2.0), StrokeTool::Eraser)
    }, false, 10);
    assert_eq!(e_red, e_grn, "erase must ignore strip RGB at fixed alpha");
    assert!(pixel_at(&e_red, extent[0], 96, 64)[3] < 0.5);

    let mut mask_doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    paint_mut(&mut mask_doc).base = Some(PaintBase::new(rgba8_source(extent, |_, _| [255, 255, 255, 255]).into()));
    let mut mask = reveal_all(extent, [0; 2]);
    mask.source.default_coverage = 0.0;
    set_mask(&mut mask_doc, mask);
    let mtid = SourceTarget::Coverage(mask_snapshot(&mask_doc).target);
    for (label, seed_id) in [("mask", 20u64), ("selection_paint", 30u64)] {
        let mut results = Vec::new();
        for (k, strip) in [strip_red.clone(), strip_grn.clone()].into_iter().enumerate() {
            let b = strip_brush(bar.clone(), strip, Some(PictureColor::Picture), 28.0, 1.0, 2.0).normalized_for_mask();
            let dabs = generate_stroke_dabs(&mask_doc, &b, StrokeTool::Brush, &pts, seed_id + k as u64);
            let st = DabStyle::for_brush(&b, StrokeTool::Brush);
            assert!(!st.has_active_picture_colors());
            submit_settled(
                &mut r,
                FramePacket {
                    reset_layers: true,
                    dabs: &dabs,
                    dab_batches: &[make_batch(mtid, seed_id + k as u64, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, st, extent)],
                    ..packet(mask_doc.scene(), extent)
                },
            );
            results.push(canonical_pixels(&mut r));
        }
        assert_eq!(results[0], results[1], "{label} must ignore strip RGB at fixed alpha");
        assert!(pixel_at(&results[0], extent[0], 96, 64)[3] > 0.7, "{label} must keep strip alpha");
    }

    let (mix_red, mix_grn) = run_pair(&mut r, &base_doc, &|s| {
        let mut b = strip_brush(bar.clone(), s, Some(PictureColor::Picture), 28.0, 1.0, 2.0);
        b.wet_mix = BrushWetMix { pull: 0.4, ..Default::default() };
        (b, StrokeTool::Brush)
    }, false, 40);
    assert_eq!(mix_red, mix_grn, "mixing must ignore strip RGB at fixed alpha");

    let (rule_mix_red, rule_mix_grn) = run_pair(&mut r, &base_doc, &|s| {
        let mut b = strip_brush(bar.clone(), s, Some(PictureColor::Picture), 28.0, 1.0, 2.0);
        b.mappings = Arc::from([layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Pull,
            combine: layer_core::BrushCombine::Replace,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.4,
            output_bias: 0.1,
            curve: layer_core::BrushCurve::LINEAR,
            rule: None,
        }]);
        (b, StrokeTool::Brush)
    }, false, 50);
    assert_eq!(rule_mix_red, rule_mix_grn, "rule-driven mixing must ignore strip RGB at fixed alpha");

    let clean_doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    let mut sec_res = Vec::new();
    for (k, strip) in [strip_red.clone(), strip_grn.clone()].into_iter().enumerate() {
        let mut main = colored_brush(vec![bar.clone()], vec![], 24.0, BrushAccumulation::Flow);
        let mut sub = strip_brush(bar.clone(), strip.clone(), Some(PictureColor::Picture), 28.0, 1.0, 2.0);
        let mut bad_main = main.clone();
        bad_main.second_brush = Some(BrushSecond {
            brush: Box::new(sub.clone()),
            join: SecondBrushJoin::Normal,
            strength: 1.0,
            size_ratio: 1.0,
            size_offset: 0.0,
            main_size: None,
            main_flow: Some(1.0),
        });
        assert!(bad_main.validate().is_err());
        let bad_style = DabStyle::for_brush(&bad_main, StrokeTool::Brush);
        assert!(
            layer_render::stamp_second_style(&bad_style, bad_style.second_brush.as_deref().unwrap())
                .active_ribbon_color()
                .is_none()
        );
        sub.grain.as_mut().unwrap().color = None;
        main.second_brush = Some(BrushSecond {
            brush: Box::new(sub),
            join: SecondBrushJoin::Normal,
            strength: 1.0,
            size_ratio: 1.0,
            size_offset: 0.0,
            main_size: None,
            main_flow: Some(1.0),
        });
        let dabs = generate_stroke_dabs(&clean_doc, &main, StrokeTool::Brush, &pts, 60 + k as u64);
        let mut st = DabStyle::for_brush(&main, StrokeTool::Brush);
        st.blend_space = BlendSpace::Perceptual;
        sec_res.push(paint_dabs(&mut r, &clean_doc, st, &dabs, extent, 60 + k as u64, true));
    }
    assert_eq!(sec_res[0], sec_res[1], "second tip must ignore strip RGB at fixed alpha");

    let selection = Arc::new(
        Selection::polygon(vec![
            Point { x: 64.0, y: 0.0 },
            Point { x: 128.0, y: 0.0 },
            Point { x: 128.0, y: extent[1] as f32 },
            Point { x: 64.0, y: extent[1] as f32 },
        ])
        .unwrap(),
    );
    let mut sel_res = Vec::new();
    for (k, strip) in [strip_red.clone(), strip_grn.clone()].into_iter().enumerate() {
        let b = strip_brush(bar.clone(), strip, Some(PictureColor::Picture), 28.0, 1.0, 2.0);
        let dabs = generate_stroke_dabs(&clean_doc, &b, StrokeTool::Brush, &pts, 70 + k as u64);
        let mut st = DabStyle::for_brush(&b, StrokeTool::Brush);
        st.blend_space = BlendSpace::Perceptual;
        st.selection = Some(selection.clone());
        sel_res.push(paint_dabs(&mut r, &clean_doc, st, &dabs, extent, 70 + k as u64, true));
    }
    assert_eq!(pixel_at(&sel_res[0], extent[0], 32, 64)[3], 0.0);
    let in_red = linear_to_srgb_u8(pixel_at(&sel_res[0], extent[0], 96, 64));
    let in_grn = linear_to_srgb_u8(pixel_at(&sel_res[1], extent[0], 96, 64));
    assert!(in_red[0] > 210 && in_red[1] < 50 && in_grn[1] > 190 && in_grn[0] < 50, "through selection retains strip color: red={in_red:?} grn={in_grn:?}");

    for join in [SecondBrushJoin::Normal, SecondBrushJoin::Multiply, SecondBrushJoin::LinearHeight] {
        let mut b = strip_brush(bar.clone(), strip_red.clone(), Some(PictureColor::Picture), 28.0, 1.0, 2.0);
        b.color_rgba_linear = srgb_hex(0x2060C0);
        let sub = colored_brush(vec![bar.clone()], vec![], 24.0, BrushAccumulation::Flow);
        b.second_brush = Some(BrushSecond {
            brush: Box::new(sub),
            join,
            strength: 1.0,
            size_ratio: 1.0,
            size_offset: 0.0,
            main_size: None,
            main_flow: Some(1.0),
        });
        let mut st = DabStyle::for_brush(&b, StrokeTool::Brush);
        st.blend_space = BlendSpace::Perceptual;
        let dabs = vec![
            make_dab([48.0, 64.0], 14.0, b.color_rgba_linear, 1.0, 1.0),
            make_dab([144.0, 64.0], 14.0, b.color_rgba_linear, 1.0, 1.0).as_second_tip(),
        ];
        let px = paint_dabs(&mut r, &clean_doc, st, &dabs, extent, 80 + join as u64, true);
        let main_u = linear_to_srgb_u8(pixel_at(&px, extent[0], 48, 64));
        let sec_u = linear_to_srgb_u8(pixel_at(&px, extent[0], 144, 64));
        if join == SecondBrushJoin::Normal {
            assert!(main_u[0] > 210 && main_u[2] < 50, "Normal main keeps strip red: {main_u:?}");
            assert!(sec_u[3] > 240 && sec_u[2] > 170 && sec_u[0] < 50, "Normal second-only uses stroke blue: {sec_u:?}");
        } else {
            assert_eq!(sec_u[3], 0, "{join:?} must not fill second-only pixels: {sec_u:?}");
        }
    }
}

#[test]
fn colored_strip_storage_empty_start_two_ink_midpoints_p3_u16_and_hdr_float() {
    let extent = [128u32, 128];
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let bar = upload_tip_picture(&mut r, "test:css-bar", PixelFormat::R8Unorm, 32, 32, vec![255u8; 32 * 32]);
    let p3_strip = upload_tip_picture(&mut r, "test:css-p3", PixelFormat::Rgba8Unorm, 32, 16, [255u8, 0, 0, 255].repeat(32 * 16));

    let off_canvas = [make_dab([-400.0, -400.0], 4.0, [0.5, 0.5, 0.5, 1.0], 1.0, 1.0)];
    let existing = Some((StorageMode::Scalar, [0.0; 3]));
    let mut pic_b = strip_brush(bar.clone(), p3_strip.clone(), Some(PictureColor::Picture), 24.0, 1.0, 2.0);
    let pic_s = DabStyle::for_brush(&pic_b, StrokeTool::Brush);
    for (space, depth, expected) in [
        (RgbSpace::Srgb, SampleDepth::U8, StorageMode::ColorSdr),
        (RgbSpace::DisplayP3, SampleDepth::U16, StorageMode::ColorSdr),
        (RgbSpace::Srgb, SampleDepth::F16, StorageMode::ColorF32),
        (RgbSpace::Srgb, SampleDepth::F32, StorageMode::ColorF32),
    ] {
        let dec = binning::classify_batch_dabs(&pic_s, &off_canvas, extent, false, space, depth, existing);
        assert_eq!(dec.storage, expected, "empty strip {space:?} {depth:?}");
    }
    pic_b.color_rgba_linear = [2.2, 0.2, 0.1, 1.0];
    let pic_hdr_s = DabStyle::for_brush(&pic_b, StrokeTool::Brush);
    assert_eq!(
        binning::classify_batch_dabs(&pic_hdr_s, &off_canvas, extent, false, RgbSpace::Srgb, SampleDepth::U8, existing).storage,
        StorageMode::ColorHdr16
    );
    let dormant_b = strip_brush(bar.clone(), p3_strip.clone(), Some(PictureColor::Main), 24.0, 1.0, 2.0);
    let doc_key = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    assert!(crate::startup::ShaderBrushKey::new(&doc_key, &pic_b) != crate::startup::ShaderBrushKey::new(&doc_key, &dormant_b));

    let main_lin = srgb_hex(0x2060C0);
    let sec_lin = srgb_hex(0xF0B000);
    let m_enc = [0, 1, 2].map(|c| RgbSpace::Srgb.encode(f64::from(main_lin[c])) as f32);
    let s_enc = [0, 1, 2].map(|c| RgbSpace::Srgb.encode(f64::from(sec_lin[c])) as f32);
    let g = 128.0 / 255.0_f32;
    let mid_enc = [0, 1, 2].map(|c| m_enc[c] + (s_enc[c] - m_enc[c]) * g);
    let mid_lin = mid_enc.map(|v| RgbSpace::Srgb.decode(f64::from(v)) as f32);

    for blend in [BlendSpace::Perceptual, BlendSpace::Linear] {
        let doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, blend);
        let mut r_b = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let bar_b = upload_tip_picture(&mut r_b, "test:css-bar", PixelFormat::R8Unorm, 32, 32, vec![255u8; 32 * 32]);
        let ga_solid = [128u8, 255].repeat(32 * 16);
        let ga_b = upload_tip_picture(&mut r_b, "test:css-ga-mid", PixelFormat::GrayAlpha8, 32, 16, ga_solid);
        let mut b = strip_brush(bar_b.clone(), ga_b, Some(PictureColor::SecondColor), 32.0, 1.0, 2.0);
        b.color_rgba_linear = main_lin;
        b.color_dynamics.secondary_color_rgba_linear = sec_lin;
        let mut st = DabStyle::for_brush(&b, StrokeTool::Brush);
        st.blend_space = blend;
        let dabs = [make_dab([64.0, 64.0], 16.0, main_lin, 1.0, 1.0)];
        let px = paint_dabs(&mut r_b, &doc, st, &dabs, extent, 1, true);
        let got = pixel_at(&px, extent[0], 64, 64);
        assert!((got[3] - 1.0).abs() < 0.02, "{blend:?} alpha: {got:?}");
        for c in 0..3 {
            let got_u8 = (RgbSpace::Srgb.encode(f64::from(got[c].clamp(0.0, 1.0))) * 255.0).round() as i32;
            let exp_u8 = (RgbSpace::Srgb.encode(f64::from(mid_lin[c])) * 255.0).round() as i32;
            assert!((got_u8 - exp_u8).abs() <= 1, "{blend:?} midpoint ch {c}: got={got_u8} exp={exp_u8}");
        }

        let ga_clear = upload_tip_picture(&mut r_b, "test:css-ga-clear", PixelFormat::GrayAlpha8, 32, 16, [255u8, 0].repeat(32 * 16));
        let mut b_clear = strip_brush(bar_b, ga_clear, Some(PictureColor::SecondColor), 32.0, 0.5, 2.0);
        b_clear.color_rgba_linear = main_lin;
        b_clear.color_dynamics.secondary_color_rgba_linear = sec_lin;
        let mut st_clear = DabStyle::for_brush(&b_clear, StrokeTool::Brush);
        st_clear.blend_space = blend;
        let px_clear = paint_dabs(&mut r_b, &doc, st_clear, &dabs, extent, 2, true);
        let got_clear = linear_to_srgb_u8(pixel_at(&px_clear, extent[0], 64, 64));
        assert!(
            got_clear[3] > 115 && got_clear[0].abs_diff(0x20) <= 3 && got_clear[1].abs_diff(0x60) <= 3 && got_clear[2].abs_diff(0xC0) <= 3,
            "{blend:?} two-ink zero-alpha fallback must paint main ink: {got_clear:?}"
        );
    }

    for (space, depth, kind) in [
        (RgbSpace::DisplayP3, SampleDepth::U16, PictureColor::Picture),
        (RgbSpace::Srgb, SampleDepth::F16, PictureColor::SecondColor),
        (RgbSpace::Srgb, SampleDepth::F32, PictureColor::SecondColor),
    ] {
        let doc = doc_color(extent, space, depth, BlendSpace::Linear);
        let mut r_c = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let bar_c = upload_tip_picture(&mut r_c, "test:css-bar-c", PixelFormat::R8Unorm, 32, 32, vec![255u8; 32 * 32]);
        let strip_c = match kind {
            PictureColor::Picture => upload_tip_picture(&mut r_c, "test:css-p3-c", PixelFormat::Rgba8Unorm, 32, 16, [255u8, 0, 0, 255].repeat(32 * 16)),
            _ => upload_tip_picture(&mut r_c, "test:css-hdr-c", PixelFormat::GrayAlpha8, 32, 16, [255u8, 255].repeat(32 * 16)),
        };
        let mut b = strip_brush(bar_c, strip_c, Some(kind), 32.0, 1.0, 2.0);
        b.color_dynamics.secondary_color_rgba_linear = [2.4, 0.25, 0.1, 1.0];
        let mut st = DabStyle::for_brush(&b, StrokeTool::Brush);
        st.blend_space = BlendSpace::Linear;
        let dabs = [make_dab([64.0, 64.0], 16.0, b.color_rgba_linear, 1.0, 1.0)];
        let px = paint_dabs(&mut r_c, &doc, st, &dabs, extent, 1, true);
        let got = pixel_at(&px, extent[0], 64, 64);
        if kind == PictureColor::Picture {
            let expected = layer_core::color::rgb::apply(RgbSpace::Srgb.linear_transform(RgbSpace::DisplayP3), [1.0, 0.0, 0.0]);
            for c in 0..3 {
                assert!((f64::from(got[c]) - expected[c]).abs() < 0.015, "P3 U16 ch {c}: got={got:?} exp={expected:?}");
            }
        } else {
            assert!(got[0] > 2.2 && got[0] < 2.6, "{depth:?} HDR second ink must exceed 1.0: {got:?}");
        }
    }
}

#[test]
fn colored_tip_pieces_finish_obeys_window_budget_switches_once_and_matches_reference() {
    #[derive(Clone, Copy)]
    enum Mode {
        TipFlow(SampleDepth, PixelFormat, PictureColor, StorageMode, u64),
        UniformOverlap,
        ColoredRibbon,
    }

    let extent = [4352u32, 256];
    let mut rgba = vec![0u8; 64 * 64 * 4];
    for y in 0..64 {
        for x in 0..64 {
            let px = match (x < 32, y < 32) {
                (true, true) => [230u8, 40, 30, 255],
                (false, true) => [40, 200, 60, 255],
                (true, false) => [40, 70, 230, 220],
                (false, false) => [240, 190, 30, 255],
            };
            rgba[(y * 64 + x) * 4..][..4].copy_from_slice(&px);
        }
    }
    let mut ga = vec![0u8; 64 * 64 * 2];
    for y in 0..64 {
        for x in 0..64 {
            let i = (y * 64 + x) * 2;
            ga[i] = if x < 32 { 32 } else { 224 };
            ga[i + 1] = if y < 32 { 255 } else { 200 };
        }
    }
    let mut strip_rgba = vec![0u8; 32 * 16 * 4];
    for y in 0..16 {
        for x in 0..32 {
            let px = if x < 16 { [230u8, 40, 30, 220] } else { [30u8, 190, 90, 180] };
            strip_rgba[(y * 32 + x) * 4..][..4].copy_from_slice(&px);
        }
    }

    for (label, mode) in [
        ("rgba-u8", Mode::TipFlow(SampleDepth::U8, PixelFormat::Rgba8Unorm, PictureColor::Picture, StorageMode::ColorSdr, 12)),
        ("two-ink-f32", Mode::TipFlow(SampleDepth::F32, PixelFormat::GrayAlpha8, PictureColor::SecondColor, StorageMode::ColorF32, 24)),
        ("uniform-overlap-u8", Mode::UniformOverlap),
        ("colored-ribbon-u8", Mode::ColoredRibbon),
    ] {
        let (depth, expected_storage, window_mib) = match mode {
            Mode::TipFlow(d, _, _, s, w) => (d, s, w),
            Mode::UniformOverlap | Mode::ColoredRibbon => (SampleDepth::U8, StorageMode::ColorSdr, 12),
        };
        let blend = if depth == SampleDepth::F32 { BlendSpace::Linear } else { BlendSpace::Perceptual };
        let mut doc = doc_color(extent, RgbSpace::Srgb, depth, blend);
        let tid = target(&doc);
        let row = |y: f32, color: [f32; 4]| -> Vec<Dab> {
            (0..17).map(|c| make_dab([c as f32 * 256.0 + 128.0, y], 110.0, color, 1.0, 1.0)).collect()
        };

        let setup = |r: &mut WgpuRasterizer, doc: &Document| -> (DabStyle, Vec<Dab>, Vec<Dab>) {
            let bg = row(128.0, [0.1, 0.75, 0.2, 1.0]);
            match mode {
                Mode::TipFlow(_, format, tip_color, _, _) => {
                    let bytes = if format == PixelFormat::Rgba8Unorm { rgba.clone() } else { ga.clone() };
                    let asset = upload_tip_picture(r, &format!("test:ct-pieces-{label}"), format, 64, 64, bytes);
                    let brush = colored_brush(vec![asset], vec![Some(tip_color)], 220.0, BrushAccumulation::Flow);
                    let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
                    style.blend_space = blend;
                    (style, bg, row(128.0, brush.color_rgba_linear))
                }
                Mode::UniformOverlap => {
                    let asset = upload_tip_picture(r, "test:ct-pieces-overlap", PixelFormat::Rgba8Unorm, 64, 64, rgba.clone());
                    let brush = colored_brush(vec![asset], vec![Some(PictureColor::Picture)], 184.0, BrushAccumulation::Uniform);
                    let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
                    style.blend_space = blend;
                    let mut dabs = Vec::with_capacity(34);
                    for c in 0..17 {
                        dabs.push(make_dab([c as f32 * 256.0 + 96.0, 128.0], 92.0, brush.color_rgba_linear, 1.0, 1.0));
                        let mut second = make_dab([c as f32 * 256.0 + 160.0, 128.0], 92.0, brush.color_rgba_linear, 1.0, 1.0);
                        second.rotation = [0.0, 1.0];
                        dabs.push(second);
                    }
                    (style, bg, dabs)
                }
                Mode::ColoredRibbon => {
                    let bar = upload_tip_picture(r, "test:ct-pieces-bar", PixelFormat::R8Unorm, 64, 64, vec![255u8; 64 * 64]);
                    let strip = upload_tip_picture(r, "test:ct-pieces-strip", PixelFormat::Rgba8Unorm, 32, 16, strip_rgba.clone());
                    let mut brush = strip_brush(bar, strip, Some(PictureColor::Picture), 220.0, 1.0, 2.0);
                    brush.spacing = 0.2;
                    brush.aspect = 0.5;
                    brush.color_rgba_linear[3] = 0.0;
                    let pts: Vec<layer_core::StrokePoint> = (0..=34)
                        .map(|i| layer_core::StrokePoint {
                            position: Point { x: 64.0 + i as f32 * 124.2, y: 128.0 },
                            pressure: 1.0,
                            tilt: [0.0, 0.0],
                            twist: 0.0,
                            elapsed_micros: i as u32 * 5_000,
                        })
                        .collect();
                    let dabs = generate_stroke_dabs(doc, &brush, StrokeTool::Brush, &pts, 2);
                    let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
                    style.blend_space = blend;
                    (style, bg, dabs)
                }
            }
        };

        let mut ref_r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let (ref_style, ref_s1, ref_s2) = setup(&mut ref_r, &doc);
        let ref_bg = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        let ref_rev1 = layer_core::raster::RasterRevision::pending();
        submit_settled(&mut ref_r, FramePacket {
            reset_layers: true, dabs: &ref_s1,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, ref_s1.len() as u32, ref_bg, extent)],
            stamp_publication: Some((tid, &ref_rev1)),
            ..packet(doc.scene(), extent)
        });
        let mut ref_doc = doc.clone();
        paint_mut(&mut ref_doc).raster = ref_rev1;
        submit_settled(&mut ref_r, FramePacket {
            dabs: &ref_s2,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, true, 0, ref_s2.len() as u32, ref_style, extent)],
            ..packet(ref_doc.scene(), extent)
        });
        let expected = canonical_pixels(&mut ref_r);

        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let (style, s1, s2) = setup(&mut r, &doc);
        let bg_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        let s1_rev = layer_core::raster::RasterRevision::pending();
        submit_settled(&mut r, FramePacket {
            reset_layers: true, dabs: &s1,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, s1.len() as u32, bg_style.clone(), extent)],
            stamp_publication: Some((tid, &s1_rev)),
            ..packet(doc.scene(), extent)
        });
        let deadline = Instant::now() + Duration::from_secs(30);
        while !s1_rev.host_backed() {
            assert!(Instant::now() < deadline, "{label}: stroke 1 did not back");
            std::thread::sleep(Duration::from_millis(1));
        }
        paint_mut(&mut doc).raster = s1_rev.clone();
        let before_s2 = canonical_pixels(&mut r);

        r.paint_layers.iter_mut().find(|l| l.id == tid).unwrap().pages.clear();
        {
            let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
            r.evict_raster(u64::MAX, &[], &[], &mut enc);
        }
        let base_used = r.raster_tiers.raster.used();
        submit_ready(&mut r, FramePacket {
            dabs: &s2,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, s2.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        complete(&r);
        let active_storage = r.stamp.active.as_ref().expect("active colored stroke").storage;
        assert_eq!(active_storage, expected_storage, "{label}: expected RGBA storage");
        let active_slots = u64::from(r.stamp.pools[expected_storage.index()].as_ref().unwrap().active_slots());
        assert!(active_slots >= 17 * 12, "{label}: expected colored slots across all 17 tiles, got {active_slots}");
        let overlay_min = active_slots * expected_storage.slot_bytes();
        let live_used = r.raster_tiers.raster.used() - r.stamp_finish_need(tid, None);
        assert!(live_used.saturating_sub(base_used) >= overlay_min,
            "{label}: RGBA overlay pages must charge real bytes (delta {} < {overlay_min})", live_used.saturating_sub(base_used));

        let saved_limit = r.raster_tiers.raster.limit();
        let ceiling = live_used + window_mib * 1024 * 1024;
        r.raster_tiers.raster.set_limit(ceiling, 0);
        let hold_first = r.prioritize_raster_presentation();
        let pub_rev = layer_core::raster::RasterRevision::pending();
        let view = packet(doc.scene(), extent).view;
        submit_ready(&mut r, FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            stamp_publication: Some((tid, &pub_rev)),
            ..packet(doc.scene(), extent)
        }).unwrap();
        complete(&r);
        let mut peak = r.raster_tiers.raster.used();
        let window_cap = {
            let m = r.stamp.merging.as_ref().expect("colored stroke must finish in multiple windows");
            assert!(m.max_destinations < 17, "{label}: expected multiple windows, got max_destinations={}", m.max_destinations);
            m.max_destinations
        };
        while r.stamp.merging.as_ref().is_some_and(|m| m.next_page < window_cap) {
            assert!(Instant::now() < deadline, "{label}: window 1 did not encode");
            complete(&r);
            r.poll_pending(view).unwrap();
            peak = peak.max(r.raster_tiers.raster.used());
        }
        assert!(pub_rev.try_data().is_none(), "{label}: must wait for held transfer before switching");
        assert!(r.stamp_merge_wait().is_some(), "{label}: must report worker wait");

        drop(hold_first);
        while r.stamp.merge_pending() || r.has_pending_submission() {
            assert!(Instant::now() < deadline, "{label}: colored finish did not settle");
            complete(&r);
            r.poll_pending(view).unwrap();
            peak = peak.max(r.raster_tiers.raster.used());
        }
        complete(&r);
        r.stamp.reclaim_completed();
        while !pub_rev.host_backed() {
            assert!(Instant::now() < deadline, "{label}: backing did not land");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(r.take_refused_stroke().is_none(), "{label}: unexpected refusal");
        assert!(peak <= ceiling, "{label}: peak {peak} exceeded ceiling {ceiling}");
        let pages = &r.paint_layers.iter().find(|l| l.id == tid).unwrap().pages;
        assert!(!pages.iter().any(|p| p.coordinate == [0, 0]), "{label}: reused tile 0 must be cold");
        assert!(pages.iter().any(|p| p.coordinate == [16, 0]), "{label}: final tile 16 must stay warm");
        assert!(crate::test_support::max_error(&canonical_pixels(&mut r), &expected) < 1e-3, "{label}: pixels differed from reference");
        for (mode, pool) in r.stamp.pools.iter().enumerate() {
            if let Some(pool) = pool {
                assert_eq!(pool.active_slots(), 0, "{label}: leaked slots in pool {mode}");
            }
        }

        r.raster_tiers.raster.set_limit(saved_limit, 0);
        paint_mut(&mut doc).raster = s1_rev.clone();
        submit_settled(&mut r, FramePacket {
            restore_rasters: &[(tid, s1_rev)],
            ..packet(doc.scene(), extent)
        });
        assert_eq!(canonical_pixels(&mut r), before_s2, "{label}: undo must restore stroke 1");
    }
}

#[test]
fn live_second_color_runs_mixed_array_strip_grain_tilt_fade_and_upload_bytes() {
    let main_c = srgb_hex(0x2060C0);
    let green = srgb_hex(0x18B838);
    let yellow = srgb_hex(0xF0C010);
    let cyan = srgb_hex(0x10C8D8);
    let with_sec = |mut d: Dab, sec: Option<[f32; 4]>| {
        if let Some(s) = sec {
            d.live = d.live.with_base_colors(Some([d.color_rgba_linear, s]));
        }
        d
    };
    let strip_live = |mut d: Dab| {
        d.live = d.live.with_base_colors(None);
        d
    };
    let paint_fixed_ref = |r: &mut WgpuRasterizer, doc: &Document, base: &BrushSnapshot, dabs: &[Dab], extent: [u32; 2], seed: u64| -> Vec<[f32; 4]> {
        let mut out = vec![[0.0f32; 4]; (extent[0] * extent[1]) as usize];
        for (idx, dab) in dabs.iter().enumerate() {
            let mut b = base.clone();
            if let Some(pair) = dab.live.base_colors() {
                b.color_dynamics.secondary_color_rgba_linear = pair[1];
            }
            let mut st = DabStyle::for_brush(&b, StrokeTool::Brush);
            st.blend_space = doc.composition().blend;
            st.grain_seed = Some(seed);
            let px = paint_dabs(r, doc, st, &[strip_live(*dab)], extent, seed + 100 + idx as u64, true);
            for (dst, src) in out.iter_mut().zip(px) {
                if src[3] > 0.0 {
                    *dst = src;
                }
            }
        }
        out
    };

    let extent = [320u32, 128];
    let doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let ga_split: Vec<u8> = (0..64)
        .flat_map(|y| (0..64).flat_map(move |x| [if x < 32 { 64u8 } else { 224u8 }, if y < 48 { 255u8 } else { 180u8 }]))
        .collect();
    let gray_solid = vec![255u8; 64 * 64];
    let pic_red = [230u8, 40, 30, 255].repeat(64 * 64);
    let a_gray = upload_tip_picture(&mut r, "test:lsc-gray", PixelFormat::R8Unorm, 64, 64, gray_solid.clone());
    let a_ga = upload_tip_picture(&mut r, "test:lsc-ga", PixelFormat::GrayAlpha8, 64, 64, ga_split.clone());
    let a_pic = upload_tip_picture(&mut r, "test:lsc-pic", PixelFormat::Rgba8Unorm, 64, 64, pic_red);
    let a_grain = upload_tip_picture(
        &mut r,
        "test:lsc-grain",
        PixelFormat::R8Unorm,
        32,
        32,
        (0..32 * 32).map(|i| if ((i % 32) ^ (i / 32)) & 8 != 0 { 220 } else { 70 }).collect(),
    );
    let a_strip = upload_tip_picture(
        &mut r,
        "test:lsc-strip",
        PixelFormat::GrayAlpha8,
        32,
        16,
        (0..32 * 16).flat_map(|i| [if (i % 32) < 16 { 96u8 } else { 240u8 }, 255u8]).collect(),
    );

    let mut base_tip = colored_brush(vec![a_ga.clone()], vec![Some(PictureColor::SecondColor)], 32.0, BrushAccumulation::Flow);
    base_tip.color_rgba_linear = main_c;
    base_tip.color_dynamics.secondary_color_rgba_linear = green;
    let tip_dabs = vec![
        with_sec(make_dab([40.0, 64.0], 16.0, main_c, 1.0, 1.0), None),
        with_sec(make_dab([110.0, 64.0], 16.0, main_c, 1.0, 1.0), Some(yellow)),
        with_sec(make_dab([180.0, 64.0], 16.0, main_c, 1.0, 1.0), None),
        with_sec(make_dab([250.0, 64.0], 16.0, main_c, 1.0, 1.0), Some(green)),
    ];
    let mut tip_style = DabStyle::for_brush(&base_tip, StrokeTool::Brush);
    tip_style.blend_space = BlendSpace::Perceptual;
    tip_style.grain_seed = Some(77);
    let got_tip = paint_dabs(&mut r, &doc, tip_style, &tip_dabs, extent, 77, true);
    let ref_tip = paint_fixed_ref(&mut r, &doc, &base_tip, &tip_dabs, extent, 77);
    assert!(crate::test_support::max_error(&got_tip, &ref_tip) <= 1.0 / 255.0 + 1e-4, "green->yellow->green tip must match isolated fixed prints");
    assert_ne!(linear_to_srgb_u8(pixel_at(&got_tip, extent[0], 48, 64)), linear_to_srgb_u8(pixel_at(&got_tip, extent[0], 118, 64)));
    assert_eq!(linear_to_srgb_u8(pixel_at(&got_tip, extent[0], 48, 64)), linear_to_srgb_u8(pixel_at(&got_tip, extent[0], 188, 64)));
    assert_eq!(linear_to_srgb_u8(pixel_at(&got_tip, extent[0], 48, 64)), linear_to_srgb_u8(pixel_at(&got_tip, extent[0], 258, 64)));

    let mut mix_brush = colored_brush(
        vec![a_gray.clone(), a_ga.clone(), a_pic.clone()],
        vec![None, Some(PictureColor::SecondColor), Some(PictureColor::Picture)],
        32.0,
        BrushAccumulation::Flow,
    );
    mix_brush.color_rgba_linear = main_c;
    mix_brush.color_dynamics.secondary_color_rgba_linear = green;
    let slot_dab = |x: f32, rad: f32, slot: usize, sec: Option<[f32; 4]>| {
        let mut d = make_dab([x, 64.0], rad, main_c, 1.0, 1.0);
        d.previous[3] = slot as f32;
        with_sec(d, sec)
    };
    let mix_dabs = vec![
        slot_dab(32.0, 14.0, 0, Some(yellow)),
        slot_dab(80.0, 14.0, 1, None),
        slot_dab(128.0, 0.8, 1, Some(cyan)),
        slot_dab(176.0, 14.0, 2, Some(cyan)),
        slot_dab(224.0, 14.0, 1, Some(yellow)),
        slot_dab(272.0, 14.0, 1, None),
    ];
    let mut mix_style = DabStyle::for_brush(&mix_brush, StrokeTool::Brush);
    mix_style.blend_space = BlendSpace::Perceptual;
    mix_style.grain_seed = Some(88);
    let got_mix = paint_dabs(&mut r, &doc, mix_style.clone(), &mix_dabs, extent, 88, true);
    let ref_mix = paint_fixed_ref(&mut r, &doc, &mix_brush, &mix_dabs, extent, 88);
    assert!(crate::test_support::max_error(&got_mix, &ref_mix) <= 1.0 / 255.0 + 1e-4, "mixed Picture array with tiny and full mode-1 tips must match fixed prints");

    let resolved_mix = resolve_tip_source(&mut r, &mix_style).unwrap();
    let split_mix = binning::bin_dabs_shifted(
        &mix_style, &mix_dabs, extent, resolved_mix.metrics_with_strip(0), RgbSpace::Srgb,
        StorageMode::ColorSdr, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 40, None, None,
    );
    let n_mix = split_mix.extras.len() as u32;
    assert_eq!(n_mix, 6);
    assert_eq!(split_mix.second_tail.len(), 1);
    assert_eq!(split_mix.extras[0].hit_id, 41, "mode-0 slot keeps real hit_id after split");
    assert_eq!(split_mix.extras[1].hit_id, 0, "first mode-1 shader consumer starts at 0");
    assert_eq!(split_mix.extras[2].hit_id, 43, "tiny mode-1 tip keeps real hit_id after split");
    assert_eq!(split_mix.extras[3].hit_id, 44, "Picture mode-2 slot keeps real hit_id after split");
    assert_eq!(split_mix.extras[4].hit_id, 5 * n_mix, "tail hit uses 5 * active + tail_idx");
    assert_eq!(split_mix.extras[5].hit_id, 0, "unmarked return matches uniform at 0");

    let mut strip_b = strip_brush(a_gray.clone(), a_strip.clone(), Some(PictureColor::SecondColor), 32.0, 1.0, 2.0);
    strip_b.color_rgba_linear = main_c;
    strip_b.color_dynamics.secondary_color_rgba_linear = green;
    let strip_dabs = vec![
        with_sec(make_dab([48.0, 64.0], 16.0, main_c, 1.0, 1.0), None),
        with_sec(make_dab([128.0, 64.0], 16.0, main_c, 1.0, 1.0), Some(yellow)),
        with_sec(make_dab([208.0, 64.0], 0.8, main_c, 1.0, 1.0), Some(cyan)),
        with_sec(make_dab([272.0, 64.0], 16.0, main_c, 1.0, 1.0), None),
    ];
    let mut strip_style = DabStyle::for_brush(&strip_b, StrokeTool::Brush);
    strip_style.blend_space = BlendSpace::Perceptual;
    strip_style.grain_seed = Some(99);
    let got_strip = paint_dabs(&mut r, &doc, strip_style.clone(), &strip_dabs, extent, 99, true);
    let ref_strip = paint_fixed_ref(&mut r, &doc, &strip_b, &strip_dabs, extent, 99);
    assert!(crate::test_support::max_error(&got_strip, &ref_strip) <= 1.0 / 255.0 + 1e-4, "strip alone including negative tip LOD must match fixed prints");

    let mut analytic_strip_b = strip_b.clone();
    analytic_strip_b.tip = BrushTip::AnalyticEllipse;
    let mut analytic_strip_style = DabStyle::for_brush(&analytic_strip_b, StrokeTool::Brush);
    analytic_strip_style.blend_space = BlendSpace::Perceptual;
    analytic_strip_style.grain_seed = Some(101);
    let got_astrip = paint_dabs(&mut r, &doc, analytic_strip_style, &strip_dabs, extent, 101, true);
    let ref_astrip = paint_fixed_ref(&mut r, &doc, &analytic_strip_b, &strip_dabs, extent, 101);
    assert!(crate::test_support::max_error(&got_astrip, &ref_astrip) <= 1.0 / 255.0 + 1e-4, "analytic negative-LOD tip with mode-1 strip must match fixed prints");

    let mut mg_brush = base_tip.clone();
    mg_brush.grain = Some(BrushGrain {
        texture: Some(a_grain),
        depth: 0.85,
        placement: GrainPlacement::Moving,
        mode: GrainBlendMode::Multiply,
        ..Default::default()
    });
    let mg_dabs: Vec<Dab> = tip_dabs
        .iter()
        .enumerate()
        .map(|(i, &d)| {
            let mut d = d;
            d.material[0] = 0.85;
            d.previous_contact = [0.45, -0.2, i as f32 * 0.3, 32.0];
            d
        })
        .collect();
    let mut mg_style = DabStyle::for_brush(&mg_brush, StrokeTool::Brush);
    mg_style.blend_space = BlendSpace::Perceptual;
    mg_style.grain_seed = Some(123);
    let got_mg = paint_dabs(&mut r, &doc, mg_style, &mg_dabs, extent, 123, true);
    let ref_mg = paint_fixed_ref(&mut r, &doc, &mg_brush, &mg_dabs, extent, 123);
    assert!(crate::test_support::max_error(&got_mg, &ref_mg) <= 1.0 / 255.0 + 1e-4, "moving grain with tilt fade must match isolated fixed prints");

    let make_run = |secs: &[Option<[f32; 4]>]| -> Vec<Dab> {
        secs.iter()
            .enumerate()
            .map(|(i, &s)| with_sec(make_dab([24.0 + (i as f32) * 2.0, 64.0], 10.0, main_c, 0.5, 1.0), s))
            .collect()
    };
    let const_unmarked = make_run(&vec![None; 60]);
    let const_marked = make_run(&vec![Some(green); 60]);
    let two_runs: Vec<Option<[f32; 4]>> = (0..120)
        .map(|i| if (40..80).contains(&i) { Some(yellow) } else { None })
        .collect();
    let two_run_dabs = make_run(&two_runs);
    let ramp_secs: Vec<Option<[f32; 4]>> = (0..24)
        .map(|i| Some([0.05 + i as f32 * 0.035, 0.85 - i as f32 * 0.025, 0.15 + i as f32 * 0.02, 1.0]))
        .collect();
    let ramp_dabs = make_run(&ramp_secs);

    let mut measure_upload = |dabs: &[Dab], id: u64| -> (usize, usize) {
        let _ = crate::test_support::take_stamp_dab_bytes();
        let mut st = DabStyle::for_brush(&base_tip, StrokeTool::Brush);
        st.blend_space = BlendSpace::Perceptual;
        let _ = paint_dabs(&mut r, &doc, st, dabs, extent, id, true);
        let uploads = crate::test_support::take_stamp_dab_bytes();
        assert_eq!(uploads.len(), 1, "expected one full upload");
        uploads[0]
    };
    let (total_fixed, tail_fixed) = measure_upload(&const_unmarked, 201);
    let (total_const, tail_const) = measure_upload(&const_marked, 202);
    let (total_runs, tail_runs) = measure_upload(&two_run_dabs, 203);
    let (_total_ramp, tail_ramp) = measure_upload(&ramp_dabs, 204);
    assert_eq!(tail_fixed, 0);
    assert_eq!(tail_const, 0, "constant live secondary costs zero extra bytes");
    assert_eq!(total_const, total_fixed, "constant live secondary matches fixed upload bytes");
    assert_eq!(tail_runs, 16, "two long runs (green->yellow->green) cost 16 bytes per full upload");
    let runs_base = total_runs - tail_runs;
    let tip_ref = resolve_tip_source(&mut r, &DabStyle::for_brush(&base_tip, StrokeTool::Brush)).unwrap();
    let runs_bin = binning::bin_dabs_shifted(
        &DabStyle::for_brush(&base_tip, StrokeTool::Brush), &two_run_dabs, extent, tip_ref.metrics_with_strip(0),
        RgbSpace::Srgb, StorageMode::ColorSdr, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 0, None, None,
    );
    assert_eq!(runs_base, runs_bin.dabs.len() * 32 + runs_bin.extras.len() * 80, "upload bytes equal dabs + extras + 16-byte tail");
    assert!(tail_ramp <= 16 * (ramp_dabs.len() - 1) && tail_ramp == 16 * (ramp_dabs.len() - 1), "ramp costs at most 16 per subsequent shader hit: {tail_ramp}");

    let mut direct_b = base_tip.clone();
    direct_b.rendering.accumulation = BrushAccumulation::Gradual;
    direct_b.rendering.blend_mode = BrushBlendMode::Normal;
    let mut direct_style = DabStyle::for_brush(&direct_b, StrokeTool::Brush);
    direct_style.ordered_stamp = true;
    direct_style.recursive_mixing = true;
    assert!(direct_style.stamp_direct_feedback(false));
    let direct_dabs = vec![
        with_sec(make_dab([40.0, 64.0], 10.0, main_c, 0.8, 1.0), Some(yellow)),
        with_sec(make_dab([64.0, 64.0], 10.0, main_c, 0.8, 1.0), Some(cyan)),
    ];
    let direct_bin = binning::bin_dabs_shifted(
        &direct_style, &direct_dabs, extent, binning::TipMetrics { side: 64, coverage: &[1.0], slot_modes: 1, strip_mode: 1, ..Default::default() },
        RgbSpace::Srgb, StorageMode::ColorF32, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 90, None, None,
    );
    assert!(direct_bin.second_tail.is_empty() && direct_bin.second_uniform.is_none());
    assert_eq!(direct_bin.extras.iter().map(|e| e.hit_id).collect::<Vec<_>>(), vec![91, 92], "ordered direct dither preserves real hit_ids after splitting");
}

#[test]
fn live_second_color_mirror_out_of_gamut_tile_dup_clip_bounded_preview_and_targets() {
    let main_c = srgb_hex(0x2060C0);
    let green = srgb_hex(0x18B838);
    let yellow = srgb_hex(0xF0C010);
    let hdr_sec = [2.4f32, 0.2, -0.1, 1.0];
    let with_sec = |mut d: Dab, sec: Option<[f32; 4]>| {
        if let Some(s) = sec {
            d.live = d.live.with_base_colors(Some([d.color_rgba_linear, s]));
        }
        d
    };
    let strip_live = |mut d: Dab| {
        d.live = d.live.with_base_colors(None);
        d
    };

    let extent = [256u32, 128];
    let ga_full = [255u8, 255].repeat(64 * 64);

    let sym = layer_core::Symmetry {
        center: Point { x: 64.0, y: 64.0 },
        axis: Point { x: 0.0, y: 1.0 },
        mode: layer_core::SymmetryMode::Mirror,
        sections: 2,
    };
    let doc_u8 = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    let mut r_u8 = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let a_ga_u8 = upload_tip_picture(&mut r_u8, "test:lsc2-ga-u8", PixelFormat::GrayAlpha8, 64, 64, ga_full.clone());
    let mut b_u8 = colored_brush(vec![a_ga_u8.clone()], vec![Some(PictureColor::SecondColor)], 32.0, BrushAccumulation::Flow);
    b_u8.color_rgba_linear = main_c;
    b_u8.color_dynamics.secondary_color_rgba_linear = green;
    let mut sym_style_u8 = DabStyle::for_brush(&b_u8, StrokeTool::Brush);
    sym_style_u8.blend_space = BlendSpace::Perceptual;
    sym_style_u8.symmetry = Some(layer_render::DabSymmetry { guide: sym, placed: true });

    let mirror_pair = |y: f32, sec: Option<[f32; 4]>| [
        with_sec(make_dab([-48.0, y], 12.0, main_c, 1.0, 1.0), sec),
        with_sec(make_dab([176.0, y], 12.0, main_c, 1.0, 1.0), sec),
    ];
    let off_both = [
        with_sec(make_dab([-80.0, 64.0], 10.0, main_c, 1.0, 1.0), Some(hdr_sec)),
        with_sec(make_dab([340.0, 64.0], 10.0, main_c, 1.0, 1.0), Some(hdr_sec)),
    ];
    assert_eq!(
        binning::classify_batch_dabs(&sym_style_u8, &off_both, extent, false, RgbSpace::Srgb, SampleDepth::U8, None).storage,
        StorageMode::ColorSdr,
        "off-canvas copy group must not promote SDR storage"
    );
    let mir_dabs: Vec<Dab> = [
        mirror_pair(24.0, None),
        mirror_pair(56.0, Some(yellow)),
        mirror_pair(88.0, Some(hdr_sec)),
        mirror_pair(112.0, None),
    ]
    .into_iter()
    .flatten()
    .collect();
    assert_eq!(
        binning::classify_batch_dabs(&sym_style_u8, &mir_dabs, extent, false, RgbSpace::Srgb, SampleDepth::U8, None).storage,
        StorageMode::ColorHdr16,
        "visible mirror copy with out-of-gamut secondary promotes to ColorHdr16"
    );

    let tid_u8 = target(&doc_u8);
    submit_ready(
        &mut r_u8,
        FramePacket {
            reset_layers: true,
            dabs: &mir_dabs[..4],
            dab_batches: &[make_batch(tid_u8, 1, DabBatchKind::Persistent, true, false, 0, 4, sym_style_u8.clone(), extent)],
            ..packet(doc_u8.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r_u8.stamp.active.as_ref().unwrap().storage, StorageMode::ColorSdr, "prefix stays ColorSdr");
    submit_ready(
        &mut r_u8,
        FramePacket {
            dabs: &mir_dabs[4..6],
            dab_batches: &[make_batch(tid_u8, 1, DabBatchKind::Persistent, false, false, 0, 2, sym_style_u8.clone(), extent)],
            ..packet(doc_u8.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r_u8.stamp.active.as_ref().unwrap().storage, StorageMode::ColorHdr16, "late HDR secondary promotes active storage");
    submit_ready(
        &mut r_u8,
        FramePacket {
            dabs: &mir_dabs[6..8],
            dab_batches: &[make_batch(tid_u8, 1, DabBatchKind::Persistent, false, false, 0, 2, sym_style_u8.clone(), extent)],
            ..packet(doc_u8.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r_u8.stamp.active.as_ref().unwrap().storage, StorageMode::ColorHdr16, "return to SDR keeps existing higher rank");
    let preview_mir_u8 = canonical_pixels(&mut r_u8);
    submit_settled(
        &mut r_u8,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid_u8, 1, DabBatchKind::Persistent, false, true, 0, 0, sym_style_u8.clone(), extent)],
            ..packet(doc_u8.scene(), extent)
        },
    );
    let finish_mir_u8 = canonical_pixels(&mut r_u8);
    assert_eq!(preview_mir_u8, finish_mir_u8, "preview matches finish across late HDR promotion and return");

    let doc_f32 = doc_color(extent, RgbSpace::Srgb, SampleDepth::F32, BlendSpace::Linear);
    let mut r_f32 = WgpuRasterizer::new_native_headless(doc_f32.composition().color).unwrap();
    let a_ga_f32 = upload_tip_picture(&mut r_f32, "test:lsc2-ga-f32", PixelFormat::GrayAlpha8, 64, 64, ga_full.clone());
    let mut b_f32 = colored_brush(vec![a_ga_f32], vec![Some(PictureColor::SecondColor)], 32.0, BrushAccumulation::Flow);
    b_f32.color_rgba_linear = main_c;
    b_f32.color_dynamics.secondary_color_rgba_linear = green;
    let mut sym_style_f32 = DabStyle::for_brush(&b_f32, StrokeTool::Brush);
    sym_style_f32.blend_space = BlendSpace::Linear;
    sym_style_f32.symmetry = Some(layer_render::DabSymmetry { guide: sym, placed: true });
    let px_mir_f32 = paint_dabs(&mut r_f32, &doc_f32, sym_style_f32, &mir_dabs, extent, 2, true);
    let p_hdr = pixel_at(&px_mir_f32, extent[0], 176, 88);
    let p_ret = pixel_at(&px_mir_f32, extent[0], 176, 112);
    let p_start = pixel_at(&px_mir_f32, extent[0], 176, 24);
    assert!(p_hdr[0] > 2.2 && p_hdr[2] < -0.05, "mirror preserves late HDR out-of-gamut secondary: {p_hdr:?}");
    assert!((p_ret[0] - p_start[0]).abs() < 1e-3 && (p_ret[1] - p_start[1]).abs() < 1e-3 && (p_ret[2] - p_start[2]).abs() < 1e-3, "mirror return restores green: {p_ret:?} vs {p_start:?}");

    let dup_extent = [512u32, 256];
    let doc_dup = doc_color(dup_extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    let mut r_dup = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let a_ga_dup = upload_tip_picture(&mut r_dup, "test:lsc2-ga-dup", PixelFormat::GrayAlpha8, 64, 64, ga_full.clone());
    let mut b_dup = colored_brush(vec![a_ga_dup], vec![Some(PictureColor::SecondColor)], 160.0, BrushAccumulation::Flow);
    b_dup.color_rgba_linear = main_c;
    b_dup.color_dynamics.secondary_color_rgba_linear = green;
    let mut style_dup = DabStyle::for_brush(&b_dup, StrokeTool::Brush);
    style_dup.blend_space = BlendSpace::Perceptual;
    let dup_dabs = vec![
        with_sec(make_dab([96.0, 128.0], 80.0, main_c, 1.0, 1.0), None),
        with_sec(make_dab([256.0, 128.0], 80.0, main_c, 1.0, 1.0), Some(yellow)),
        with_sec(make_dab([416.0, 128.0], 80.0, main_c, 1.0, 1.0), None),
    ];
    let tip_dup = resolve_tip_source(&mut r_dup, &style_dup).unwrap();
    let bin_dup = binning::bin_dabs_shifted(
        &style_dup, &dup_dabs, dup_extent, tip_dup.metrics_with_strip(0), RgbSpace::Srgb,
        StorageMode::ColorSdr, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 0, None, None,
    );
    assert!(bin_dup.dabs.len() > bin_dup.extras.len() * 2, "large dabs must duplicate across tiles: dabs={} extras={}", bin_dup.dabs.len(), bin_dup.extras.len());
    let got_dup = paint_dabs(&mut r_dup, &doc_dup, style_dup.clone(), &dup_dabs, dup_extent, 10, true);
    for (cx, want) in [(96u32, green), (256, yellow), (416, green)] {
        let mut fb = b_dup.clone();
        fb.color_dynamics.secondary_color_rgba_linear = want;
        let mut fst = DabStyle::for_brush(&fb, StrokeTool::Brush);
        fst.blend_space = BlendSpace::Perceptual;
        let ref_one = paint_dabs(&mut r_dup, &doc_dup, fst, &[strip_live(make_dab([cx as f32, 128.0], 80.0, main_c, 1.0, 1.0))], dup_extent, 100 + u64::from(cx), true);
        for dx in [-40i32, 0, 40] {
            let x = (cx as i32 + dx) as u32;
            assert_eq!(linear_to_srgb_u8(pixel_at(&got_dup, dup_extent[0], x, 128)), linear_to_srgb_u8(pixel_at(&ref_one, dup_extent[0], x, 128)), "tile-dup mismatch at x={x}");
        }
    }

    let tid_dup = target(&doc_dup);
    let mut r_clip = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let _ = upload_tip_picture(&mut r_clip, "test:lsc2-ga-dup", PixelFormat::GrayAlpha8, 64, 64, ga_full.clone());
    for (is_first, is_last, clip) in [
        (true, false, [192u32, 0, 320, 256]),
        (false, false, [320, 0, 512, 256]),
        (false, true, [0, 0, 192, 256]),
    ] {
        r_clip.set_live_edit_frame(Some(layer_render::LiveEditFrame {
            sub_range: Some(layer_render::StampSubRange { tile_clip: clip, is_first, is_last }),
            tile_size: Some(64),
            ..layer_render::LiveEditFrame::new(layer_core::StrokeId(20), 1, tid_dup, layer_render::LiveEditFrameMode::Settle)
        }));
        submit_ready(
            &mut r_clip,
            FramePacket {
                reset_layers: is_first,
                dabs: &dup_dabs,
                dab_batches: &[make_batch(tid_dup, 20, DabBatchKind::Persistent, is_first, is_last, 0, dup_dabs.len() as u32, style_dup.clone(), dup_extent)],
                ..packet(doc_dup.scene(), dup_extent)
            },
        )
        .unwrap();
    }
    r_clip.set_live_edit_frame(None);
    complete(&r_clip);
    let clip_px = canonical_pixels(&mut r_clip);
    assert!(crate::test_support::max_error(&got_dup, &clip_px) <= 1.0 / 255.0 + 1e-4, "clipped rebuild must match unclipped full stroke");

    let orig_uniform = bin_dup.second_uniform;
    let orig_tail = bin_dup.second_tail.clone();
    let orig_extras = bin_dup.extras.len();
    let orig_dabs = bin_dup.dabs.len();
    let mut bounded_parts: VecDeque<SwatchWork> = VecDeque::new();
    push_binned_bounded(SwatchPass::Primary, bin_dup, u64::MAX, 1, &mut bounded_parts);
    assert!(bounded_parts.len() >= 2, "push_binned_bounded must split into multiple pieces");
    for part in &bounded_parts {
        let SwatchWork::Accum(_, part_bin, _) = part else { panic!("expected Accum piece") };
        assert_eq!(part_bin.second_uniform, orig_uniform, "bounded piece keeps second_uniform");
        assert_eq!(part_bin.second_tail, orig_tail, "bounded piece clones full second_tail");
        assert_eq!(part_bin.extras.len(), orig_extras, "bounded piece clones full extras");
        assert!(part_bin.dabs.len() < orig_dabs, "bounded piece slices compact dabs");
    }

    let swatch_dabs: Vec<Dab> = (0..180)
        .map(|i| {
            let x = 32.0 + (i as f32) * 2.5;
            let sec = if (60..120).contains(&i) { Some(yellow) } else { None };
            with_sec(make_dab([x, 128.0], 80.0, main_c, 0.5, 1.0), sec)
        })
        .collect();
    let _ = crate::test_support::take_stamp_dab_bytes();
    let swatch = stamp_preview_readback(
        &mut r_dup,
        BrushStampRequest {
            style: style_dup.clone(),
            dabs: swatch_dabs.clone(),
            bounds: Rect::from_extent(dup_extent),
            shape_strength: None,
            size: dup_extent,
            colored_ground: None,
            pad: false,
        },
        3001,
    );
    let swatch_uploads = crate::test_support::take_stamp_dab_bytes();
    assert!(swatch_uploads.len() >= 2, "dense swatch must split across multiple bounded uploads: {:?}", swatch_uploads);
    assert!(swatch_uploads.iter().any(|&(_, tail)| tail == 16), "bounded uploads carry 16-byte tail: {:?}", swatch_uploads);
    let canvas_sw = paint_dabs(&mut r_dup, &doc_dup, style_dup.clone(), &swatch_dabs, dup_extent, 30, true);
    for x in [64u32, 256, 440] {
        let off = (128 * dup_extent[0] + x) as usize * 4;
        let got_sw = [swatch.bytes[off], swatch.bytes[off + 1], swatch.bytes[off + 2], swatch.bytes[off + 3]];
        let want_sw = linear_to_srgb_u8(pixel_at(&canvas_sw, dup_extent[0], x, 128));
        for c in 0..3 {
            assert!(got_sw[c].abs_diff(want_sw[c]) <= 2, "bounded swatch piece at x={x}: got={got_sw:?} want={want_sw:?}");
        }
    }

    let mut sel_style = style_dup.clone();
    sel_style.selection = Some(Arc::new(
        Selection::polygon(vec![
            Point { x: 64.0, y: 0.0 },
            Point { x: 320.0, y: 0.0 },
            Point { x: 320.0, y: 256.0 },
            Point { x: 64.0, y: 256.0 },
        ])
        .unwrap(),
    ));
    let px_sel = paint_dabs(&mut r_dup, &doc_dup, sel_style, &dup_dabs, dup_extent, 31, true);
    assert_eq!(pixel_at(&px_sel, dup_extent[0], 416, 128)[3], 0.0, "outside selection stays empty");
    let sel_g = linear_to_srgb_u8(pixel_at(&px_sel, dup_extent[0], 96, 128));
    let sel_y = linear_to_srgb_u8(pixel_at(&px_sel, dup_extent[0], 256, 128));
    assert!(sel_g[1] > sel_g[0] + 60 && sel_y[0] > sel_y[2] + 100, "through selection retains live green and yellow: g={sel_g:?} y={sel_y:?}");

    let mut mask_doc = doc_color(extent, RgbSpace::Srgb, SampleDepth::U8, BlendSpace::Perceptual);
    paint_mut(&mut mask_doc).base = Some(PaintBase::new(rgba8_source(extent, |_, _| [255, 255, 255, 255]).into()));
    let mut mask = reveal_all(extent, [0; 2]);
    mask.source.default_coverage = 0.0;
    set_mask(&mut mask_doc, mask);
    let mtid = SourceTarget::Coverage(mask_snapshot(&mask_doc).target);
    let mask_style = DabStyle::for_brush(&b_u8.normalized_for_mask(), StrokeTool::Brush);
    assert_eq!(binning::classify_batch_dabs(&mask_style, &dup_dabs, extent, true, RgbSpace::Srgb, SampleDepth::U8, None).storage, StorageMode::Scalar);
    submit_settled(
        &mut r_u8,
        FramePacket {
            reset_layers: true,
            dabs: &[with_sec(make_dab([64.0, 64.0], 20.0, [1.0; 4], 1.0, 1.0), Some(yellow))],
            dab_batches: &[make_batch(mtid, 32, DabBatchKind::Persistent, true, true, 0, 1, mask_style, extent)],
            ..packet(mask_doc.scene(), extent)
        },
    );
    let px_mask = canonical_pixels(&mut r_u8);
    assert!(pixel_at(&px_mask, extent[0], 64, 64)[3] > 0.99 && (pixel_at(&px_mask, extent[0], 64, 64)[0] - pixel_at(&px_mask, extent[0], 64, 64)[1]).abs() < 1e-4, "coverage target stays gray");

    let shifted_down = srgb_hex(0xD03080);
    let mut shifted_b = b_u8.clone();
    shifted_b.color_dynamics.secondary_color_rgba_linear = shifted_down;
    let mut shifted_style = DabStyle::for_brush(&shifted_b, StrokeTool::Brush);
    shifted_style.blend_space = BlendSpace::Perceptual;
    let paint_shifted = |r: &mut WgpuRasterizer, radius: f32, id: u64| {
        let dabs = [
            with_sec(make_dab([64.0, 64.0], radius, main_c, 1.0, 1.0), Some(shifted_down)),
            with_sec(make_dab([192.0, 64.0], radius, main_c, 1.0, 1.0), Some(green)),
        ];
        paint_dabs(r, &doc_u8, shifted_style.clone(), &dabs, extent, id, true)
    };
    let px_small = paint_shifted(&mut r_u8, 12.0, 41);
    let px_large = paint_shifted(&mut r_u8, 24.0, 42);
    assert_eq!(linear_to_srgb_u8(pixel_at(&px_small, extent[0], 64, 64)), linear_to_srgb_u8(pixel_at(&px_large, extent[0], 64, 64)));
    assert_eq!(linear_to_srgb_u8(pixel_at(&px_small, extent[0], 192, 64)), linear_to_srgb_u8(pixel_at(&px_large, extent[0], 192, 64)));
    assert_ne!(linear_to_srgb_u8(pixel_at(&px_large, extent[0], 64, 64)), linear_to_srgb_u8(pixel_at(&px_large, extent[0], 192, 64)));
}
