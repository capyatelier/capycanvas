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
    let a1 = 0.4_f32;
    let delta = 0.5 * (0.8 - a1);
    let sa = delta / (1.0 - a1);
    let want_g_r = (red_lin[0] * a1) * (1.0 - sa) + blue_lin[0] * sa;
    assert!((pg[3] - (a1 + delta)).abs() < 1e-3 && (pg[0] - want_g_r).abs() < 0.02, "glaze: {pg:?}");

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
    let mut b_contact = colored_brush(vec![a_red], vec![Some(PictureColor::Picture)], 64.0, BrushAccumulation::Flow);
    b_contact.grain = Some(BrushGrain {
        texture: Some(grain_id),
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
