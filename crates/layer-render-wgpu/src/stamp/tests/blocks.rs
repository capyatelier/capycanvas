use super::*;
use crate::layer_tests::placement::{occurrence_id, paint_document, target};
use crate::taper_tests::{draw, engine, settle, stroke};
use crate::test_support::{canonical_pixels, complete, packet, submit_ready, submit_settled, view};
use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
use layer_core::{
    AssetId, BlendSpace, BrushAccumulation, BrushBlendMode, BrushGrain, BrushSecond, BrushTip,
    BrushWetMix, DefaultBrushPreset, GrainBlendMode, GrainPlacement, Point, SecondBrushJoin,
    StrokeTool, Symmetry, SymmetryMode, default_brush,
};
use layer_render::{Dab, DabBatchKind, DabStyle, FramePacket, HostImage, PixelFormat};

fn assert_pixels_exact(actual: &[[f32; 4]], expected: &[[f32; 4]], label: &str) {
    assert_eq!(actual.len(), expected.len(), "{label}: length mismatch");
    for (idx, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
        let bits_a = a.map(f32::to_bits);
        let bits_e = e.map(f32::to_bits);
        assert_eq!(
            bits_a, bits_e,
            "{label}: pixel {idx} differs: actual={a:?} expected={e:?}"
        );
    }
}

fn set_block_caps(r: &mut WgpuRasterizer, caps: &[(StorageMode, u32)]) {
    for &(mode, max_slots) in caps {
        r.stamp.pools[mode.index()] = Some(BlockPool::with_max_slots(
            &r.device,
            &r.raster_tiers.paint,
            mode,
            max_slots,
        ));
    }
}

fn prepare_smooth_tip_and_grain(r: &mut WgpuRasterizer) -> (AssetId, AssetId) {
    let tip_id = AssetId::from("test:blocks-smooth-tip");
    let side = 32u32;
    let tip_bytes: Vec<u8> = (0..side * side)
        .map(|i| {
            let x = ((i % side) as f32 + 0.5) / side as f32 * 2.0 - 1.0;
            let y = ((i / side) as f32 + 0.5) / side as f32 * 2.0 - 1.0;
            let r2 = (x * x + y * y).min(1.0);
            let t = 1.0 - r2;
            ((t * t * t).clamp(0.0, 1.0) * 255.0).round() as u8
        })
        .collect();
    r.prepare_asset(
        &tip_id,
        HostImage {
            width: side,
            height: side,
            stride: side,
            format: PixelFormat::R8Unorm,
            bytes: &tip_bytes,
        },
    )
    .unwrap();

    let grain_id = AssetId::from("test:blocks-grain");
    let grain_bytes: Vec<u8> = (0..side * side)
        .map(|i| {
            let x = (i % side) as f64 / f64::from(side);
            let y = (i / side) as f64 / f64::from(side);
            let v = 0.5 + 0.4 * (std::f64::consts::TAU * x).sin() * (std::f64::consts::TAU * y).cos();
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        })
        .collect();
    r.prepare_asset(
        &grain_id,
        HostImage {
            width: side,
            height: side,
            stride: side,
            format: PixelFormat::R8Unorm,
            bytes: &grain_bytes,
        },
    )
    .unwrap();
    (tip_id, grain_id)
}

fn run_stroke_frames(
    extent: [u32; 2],
    color: DocumentColor,
    caps: &[(StorageMode, u32)],
    base_dabs: &[Dab],
    frames: &[(&[Dab], DabStyle)],
    setup: impl Fn(&mut WgpuRasterizer),
) -> (Vec<[f32; 4]>, Vec<[f32; 4]>, usize) {
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    setup(&mut r);
    if !base_dabs.is_empty() {
        let base_style = stamp_style(
            BrushAccumulation::Flow,
            1.0,
            BlendSpace::Linear,
            BrushBlendMode::Normal,
        );
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: base_dabs,
                dab_batches: &[make_batch(
                    tid,
                    1,
                    DabBatchKind::Persistent,
                    true,
                    true,
                    0,
                    base_dabs.len() as u32,
                    base_style,
                    extent,
                )],
                ..packet(doc.scene(), extent)
            },
        );
    }
    set_block_caps(&mut r, caps);
    for (idx, (dabs, style)) in frames.iter().enumerate() {
        submit_ready(
            &mut r,
            FramePacket {
                reset_layers: idx == 0 && base_dabs.is_empty(),
                dabs,
                dab_batches: &[make_batch(
                    tid,
                    2,
                    DabBatchKind::Persistent,
                    idx == 0,
                    false,
                    0,
                    dabs.len() as u32,
                    style.clone(),
                    extent,
                )],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
    }
    let max_blocks = r
        .stamp
        .pools
        .iter()
        .flatten()
        .map(BlockPool::block_count)
        .max()
        .unwrap_or(0);
    let live = canonical_pixels(&mut r);
    let last_style = frames.last().unwrap().1.clone();
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(
                tid,
                2,
                DabBatchKind::Persistent,
                false,
                true,
                0,
                0,
                last_style,
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    );
    let settled = canonical_pixels(&mut r);
    (live, settled, max_blocks)
}

#[test]
fn tiny_blocks_match_single_block_dry_self_crossing_f32_and_undo() {
    let extent = [512, 512];
    let loop_points: &[[f32; 2]] = &[
        [96.0, 96.0],
        [200.0, 110.0],
        [340.0, 120.0],
        [380.0, 340.0],
        [140.0, 370.0],
        [110.0, 120.0],
        [256.0, 256.0],
    ];

    let scalar_style = stamp_style(
        BrushAccumulation::Flow,
        0.85,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    let scalar_dabs: Vec<Dab> = loop_points
        .iter()
        .map(|&p| make_dab(p, 38.0, [0.8, 0.25, 0.15, 1.0], 0.45, 0.7))
        .collect();
    let f1 = &scalar_dabs[..4];
    let f2 = &scalar_dabs[4..];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let (live_1, settled_1, _) = run_stroke_frames(
        extent,
        sdr,
        &[],
        &[],
        &[(f1, scalar_style.clone()), (f2, scalar_style.clone())],
        |_| {},
    );
    let (live_n, settled_n, blocks) = run_stroke_frames(
        extent,
        sdr,
        &[(StorageMode::Scalar, 16)],
        &[],
        &[(f1, scalar_style.clone()), (f2, scalar_style)],
        |_| {},
    );
    assert!(blocks >= 4, "expected >= 4 scalar blocks, got {blocks}");
    assert_pixels_exact(&live_n, &live_1, "dry scalar live");
    assert_pixels_exact(&settled_n, &settled_1, "dry scalar settled");

    let color_style = stamp_style(
        BrushAccumulation::Flow,
        0.9,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    let color_dabs: Vec<Dab> = loop_points
        .iter()
        .enumerate()
        .map(|(i, &p)| {
            let t = i as f32 / loop_points.len() as f32;
            make_dab(p, 42.0, [0.15 + 0.7 * t, 0.8 - 0.5 * t, 0.2 + 0.6 * t, 1.0], 0.5, 0.65)
        })
        .collect();
    let (live_1, settled_1, _) = run_stroke_frames(
        extent,
        sdr,
        &[],
        &[],
        &[(&color_dabs[..4], color_style.clone()), (&color_dabs[4..], color_style.clone())],
        |_| {},
    );
    let (live_n, settled_n, blocks) = run_stroke_frames(
        extent,
        sdr,
        &[(StorageMode::ColorSdr, 16)],
        &[],
        &[(&color_dabs[..4], color_style.clone()), (&color_dabs[4..], color_style)],
        |_| {},
    );
    assert!(blocks >= 4, "expected >= 4 ColorSdr blocks, got {blocks}");
    assert_pixels_exact(&live_n, &live_1, "dry ColorSdr live");
    assert_pixels_exact(&settled_n, &settled_1, "dry ColorSdr settled");

    let f32_color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    };
    let mut f32_style = stamp_style(
        BrushAccumulation::Flow,
        1.0,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    f32_style.ordered_stamp = true;
    f32_style.rendering.alpha_cutoff_mode = layer_core::AlphaCutoffMode::Hard;
    let f32_dabs: Vec<Dab> = loop_points
        .iter()
        .enumerate()
        .map(|(i, &p)| {
            let t = i as f32 / loop_points.len() as f32;
            make_dab(p, 40.0, [0.2 + 1.2 * t, 0.3, 0.9 - 0.5 * t, 1.0], 0.55, 0.7)
        })
        .collect();
    let (live_1, settled_1, _) = run_stroke_frames(
        extent,
        f32_color,
        &[],
        &[],
        &[(&f32_dabs[..4], f32_style.clone()), (&f32_dabs[4..], f32_style.clone())],
        |_| {},
    );
    let (live_n, settled_n, blocks) = run_stroke_frames(
        extent,
        f32_color,
        &[(StorageMode::ColorF32, 16)],
        &[],
        &[(&f32_dabs[..4], f32_style.clone()), (&f32_dabs[4..], f32_style)],
        |_| {},
    );
    assert!(blocks >= 4, "expected >= 4 ColorF32 blocks, got {blocks}");
    assert_pixels_exact(&live_n, &live_1, "dry ColorF32 live");
    assert_pixels_exact(&settled_n, &settled_1, "dry ColorF32 settled");

    let mut doc = paint_document(extent, "blocks-undo");
    let occ = occurrence_id(&doc);
    let sel = doc.select_occurrence_edit(occ).unwrap();
    doc.apply(sel).unwrap();
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 64.0;
    brush.spacing = 0.25;
    brush.grain = None;
    brush.wet_mix = BrushWetMix::default();
    brush.color_rgba_linear = [0.2, 0.5, 0.9, 1.0];
    let (mut input, mut canvas) = engine(doc, brush, extent, false);
    let before_undo = canonical_pixels(canvas.backend_mut());

    set_block_caps(
        canvas.backend_mut(),
        &[
            (StorageMode::Scalar, 16),
            (StorageMode::ColorSdr, 16),
            (StorageMode::ColorHdr16, 16),
            (StorageMode::ColorF32, 16),
        ],
    );
    let events = stroke(1, 20, |t| {
        let a = t * std::f32::consts::TAU;
        ([256.0 + 160.0 * a.cos(), 256.0 + 160.0 * a.sin()], 0.9)
    });
    draw(&mut canvas, &mut input, &events, 4);
    let after_paint = canonical_pixels(canvas.backend_mut());
    assert_ne!(after_paint, before_undo, "multi-block stroke must paint");
    assert!(canvas.undo().unwrap());
    settle(&mut canvas);
    let after_undo = canonical_pixels(canvas.backend_mut());
    assert_pixels_exact(&after_undo, &before_undo, "undo restores pre-stroke picture");
}

#[test]
fn tiny_blocks_match_single_block_wet_mix_wide_dab_and_symmetry() {
    let extent = [512, 512];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let f32_color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    };
    let base = [
        make_dab([128.0, 128.0], 128.0, [0.1, 0.2, 0.85, 1.0], 1.0, 1.0),
        make_dab([384.0, 128.0], 128.0, [0.85, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([128.0, 384.0], 128.0, [0.15, 0.75, 0.2, 1.0], 1.0, 1.0),
        make_dab([384.0, 384.0], 128.0, [0.85, 0.75, 0.15, 1.0], 1.0, 1.0),
    ];

    let mut brush = wet_test_brush(
        BrushWetMix {
            dilution: 0.2,
            pull: 0.75,
            attack: 0.4,
            charge: 0.6,
            blur: 0.3,
            average: 0.0,
            ..Default::default()
        },
        BrushAccumulation::Flow,
    );
    brush.diameter = 96.0;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);

    let pts: &[[f32; 2]] = &[
        [100.0, 100.0],
        [240.0, 130.0],
        [360.0, 150.0],
        [360.0, 350.0],
        [150.0, 350.0],
        [140.0, 130.0],
    ];
    let make_wet_dabs = |positions: &[([f32; 2], f32)]| -> Vec<Dab> {
        let raw: Vec<Dab> = positions
            .iter()
            .enumerate()
            .map(|(i, &(p, radius))| {
                let mut d = make_dab(p, radius, [0.9, 0.8, 0.2, 1.0], 0.8, 0.9);
                d.dilution = style.wet_mix.dilution;
                d.material = [0.0, 0.6, 1.0, 0.0];
                d.contact = [0.0, 0.0, i as f32 * 0.4, 0.0];
                d
            })
            .collect();
        layer_render::stamp_expand_wet_dabs(&style, &raw, &mut None)
    };

    let mut positions: Vec<([f32; 2], f32)> = pts.iter().map(|&p| (p, 48.0)).collect();
    positions.push(([256.0, 256.0], 170.0));
    let wet_dabs = make_wet_dabs(&positions);
    let split = wet_dabs.len() / 2;

    let (live_1, settled_1, _) = run_stroke_frames(
        extent,
        sdr,
        &[],
        &base,
        &[(&wet_dabs[..split], style.clone()), (&wet_dabs[split..], style.clone())],
        |_| {},
    );
    let (live_n, settled_n, blocks) = run_stroke_frames(
        extent,
        sdr,
        &[(StorageMode::ColorHdr16, 16), (StorageMode::Scalar, 16)],
        &base,
        &[(&wet_dabs[..split], style.clone()), (&wet_dabs[split..], style.clone())],
        |_| {},
    );
    assert!(blocks >= 4, "expected >= 4 wet hdr16 blocks, got {blocks}");
    assert_pixels_exact(&live_n, &live_1, "wet ColorHdr16 wide+crossing live");
    assert_pixels_exact(&settled_n, &settled_1, "wet ColorHdr16 wide+crossing settled");

    let (live_1, settled_1, _) = run_stroke_frames(
        extent,
        f32_color,
        &[],
        &base,
        &[(&wet_dabs, style.clone())],
        |_| {},
    );
    let (live_n, settled_n, blocks) = run_stroke_frames(
        extent,
        f32_color,
        &[(StorageMode::ColorF32, 16), (StorageMode::Scalar, 16)],
        &base,
        &[(&wet_dabs, style.clone())],
        |_| {},
    );
    assert!(blocks >= 4, "expected >= 4 wet f32 blocks, got {blocks}");
    assert_pixels_exact(&live_n, &live_1, "wet ColorF32 wide+crossing live");
    assert_pixels_exact(&settled_n, &settled_1, "wet ColorF32 wide+crossing settled");

    let mut sym_style = style.clone();
    sym_style.symmetry = Some(layer_render::DabSymmetry {
        guide: Symmetry {
            center: Point { x: 256.0, y: 256.0 },
            axis: Point { x: 0.0, y: 1.0 },
            mode: SymmetryMode::Mirror,
            sections: 2,
        },
        placed: true,
    });
    let sym_raw: Vec<Dab> = [
        ([96.0f32, 96.0], [416.0f32, 96.0], 36.0f32),
        ([248.0, 256.0], [264.0, 256.0], 72.0),
        ([112.0, 380.0], [400.0, 380.0], 50.0),
    ]
    .into_iter()
    .enumerate()
    .flat_map(|(i, (a, b, r))| {
        let mut da = make_dab(a, r, [0.95, 0.3, 0.6, 1.0], 0.8, 0.9);
        da.dilution = sym_style.wet_mix.dilution;
        da.material = [0.0, 0.6, 1.0, 0.0];
        da.contact = [0.0, 0.0, i as f32 * 0.4, 0.0];
        let mut db = da;
        db.center = Point { x: b[0], y: b[1] };
        [da, db]
    })
    .collect();
    let sym_dabs = layer_render::stamp_expand_wet_dabs(&sym_style, &sym_raw, &mut None);
    let (live_1, settled_1, _) = run_stroke_frames(
        extent,
        sdr,
        &[],
        &base,
        &[(&sym_dabs, sym_style.clone())],
        |_| {},
    );
    let (live_n, settled_n, blocks) = run_stroke_frames(
        extent,
        sdr,
        &[(StorageMode::ColorHdr16, 16), (StorageMode::Scalar, 16)],
        &base,
        &[(&sym_dabs, sym_style)],
        |_| {},
    );
    assert!(blocks >= 4, "expected >= 4 wet symmetry blocks, got {blocks}");
    assert_pixels_exact(&live_n, &live_1, "wet symmetry live");
    assert_pixels_exact(&settled_n, &settled_1, "wet symmetry settled");
}

#[test]
fn tiny_blocks_match_single_block_wet_edge_and_second_brush() {
    let extent = [512, 512];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };

    let mut edge_style = stamp_style(
        BrushAccumulation::Flow,
        0.9,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    edge_style.rendering.wet_edge = 0.7;
    let edge_dabs: Vec<Dab> = [
        [96.0, 96.0],
        [360.0, 110.0],
        [370.0, 370.0],
        [110.0, 360.0],
        [120.0, 110.0],
    ]
    .into_iter()
    .map(|p| make_dab(p, 44.0, [0.2, 0.45, 0.85, 1.0], 0.55, 0.75))
    .collect();
    let (live_1, settled_1, _) = run_stroke_frames(
        extent,
        sdr,
        &[],
        &[],
        &[(&edge_dabs, edge_style.clone())],
        |_| {},
    );
    let (live_n, settled_n, blocks) = run_stroke_frames(
        extent,
        sdr,
        &[(StorageMode::Scalar, 32)],
        &[],
        &[(&edge_dabs, edge_style)],
        |_| {},
    );
    assert!(blocks >= 4, "expected >= 4 wet-edge scalar blocks, got {blocks}");
    assert_pixels_exact(&live_n, &live_1, "wet edge scalar live");
    assert_pixels_exact(&settled_n, &settled_1, "wet edge scalar settled");

    let run_second_case = |join: SecondBrushJoin, second_only_pages: bool, label: &str| {
        let mut main_brush = default_brush(DefaultBrushPreset::Paintbrush);
        main_brush.diameter = 64.0;
        main_brush.spacing = 0.25;
        main_brush.hardness = 0.9;
        main_brush.flow = 0.75;
        main_brush.opacity = 0.95;
        main_brush.grain = None;
        main_brush.wet_mix = BrushWetMix::default();
        main_brush.color_rgba_linear = [0.75, 0.2, 0.3, 1.0];

        let mut sub_brush = main_brush.clone();
        sub_brush.diameter = 48.0;
        sub_brush.opacity = 0.8;
        sub_brush.color_rgba_linear = [0.15, 0.7, 0.4, 1.0];

        main_brush.second_brush = Some(BrushSecond {
            brush: Box::new(sub_brush),
            join,
            strength: 0.75,
            size_ratio: 1.0,
            size_offset: 0.0,
            main_size: None,
            main_flow: join.paints_outside_main().then_some(main_brush.flow),
        });
        let style = DabStyle::for_brush(&main_brush, StrokeTool::Brush);
        let mut dabs = Vec::new();
        let main_pts: &[[f32; 2]] = if second_only_pages {
            &[[96.0, 96.0], [360.0, 96.0]]
        } else {
            &[[96.0, 96.0], [360.0, 96.0], [360.0, 360.0], [96.0, 360.0]]
        };
        for (i, &p) in main_pts.iter().enumerate() {
            let t = i as f32 / main_pts.len() as f32;
            dabs.push(make_dab(
                p,
                40.0,
                [0.8 - 0.3 * t, 0.2 + 0.4 * t, 0.3, 1.0],
                0.7,
                0.85,
            ));
        }
        let sec_pts: &[[f32; 2]] = &[[104.0, 104.0], [368.0, 104.0], [368.0, 368.0], [104.0, 368.0]];
        for &p in sec_pts {
            let s = make_dab(p, 36.0, [1.0; 4], 0.65, 0.8).as_second_tip();
            dabs.push(s);
        }
        let (live_1, settled_1, _) = run_stroke_frames(
            extent,
            sdr,
            &[],
            &[],
            &[(&dabs, style.clone())],
            |_| {},
        );
        let (live_n, settled_n, blocks) = run_stroke_frames(
            extent,
            sdr,
            &[(StorageMode::ColorSdr, 16), (StorageMode::Scalar, 32)],
            &[],
            &[(&dabs, style)],
            |_| {},
        );
        assert!(blocks >= 4, "{label}: expected >= 4 blocks, got {blocks}");
        assert_pixels_exact(&live_n, &live_1, &format!("{label} live"));
        assert_pixels_exact(&settled_n, &settled_1, &format!("{label} settled"));
    };

    run_second_case(SecondBrushJoin::LinearHeight, false, "second LinearHeight");
    run_second_case(SecondBrushJoin::Normal, true, "second Normal second-only pages");
}

#[test]
fn tiny_blocks_match_single_block_reduced_bitmap_seams_and_promotion() {
    let extent = [512, 512];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };

    let run_reduced_case = |anchor4: bool, promote_to_color: bool, label: &str| {
        let build_style = |r: &mut WgpuRasterizer| -> DabStyle {
            let (tip_id, grain_id) = prepare_smooth_tip_and_grain(r);
            let mut style = stamp_style(
                BrushAccumulation::Flow,
                1.0,
                BlendSpace::Linear,
                BrushBlendMode::Normal,
            );
            style.tip = BrushTip::Mask(tip_id);
            if anchor4 {
                style.grain = Some(BrushGrain {
                    depth: 0.55,
                    texture: Some(grain_id),
                    placement: GrainPlacement::CanvasFixed,
                    mode: GrainBlendMode::Multiply,
                    scale: 1.0,
                    ..BrushGrain::paper(0.55)
                });
            }
            style
        };

        let run_one = |tiny: bool| -> [Vec<[f32; 4]>; 3] {
            let doc = doc_with_color(extent, sdr);
            let tid = target(&doc);
            let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
            let style = build_style(&mut r);
            if tiny {
                set_block_caps(
                    &mut r,
                    &[
                        (StorageMode::ReducedSingle, 16),
                        (StorageMode::ReducedAnchor4, 16),
                        (StorageMode::Scalar, 16),
                        (StorageMode::ColorSdr, 16),
                    ],
                );
            }
            let make_r = |pos: [f32; 2], rgb: [f32; 3]| -> Dab {
                let mut d = make_dab(pos, 128.0, [rgb[0], rgb[1], rgb[2], 1.0], 0.025, 0.5);
                if anchor4 {
                    d.material[0] = 0.55;
                }
                d
            };
            let reduced_dabs = [
                make_r([180.0, 180.0], [0.8, 0.25, 0.15]),
                make_r([332.0, 180.0], [0.8, 0.25, 0.15]),
                make_r([180.0, 332.0], [0.8, 0.25, 0.15]),
                make_r([332.0, 332.0], [0.8, 0.25, 0.15]),
            ];
            submit_ready(
                &mut r,
                FramePacket {
                    reset_layers: true,
                    dabs: &reduced_dabs,
                    dab_batches: &[make_batch(
                        tid,
                        1,
                        DabBatchKind::Persistent,
                        true,
                        false,
                        0,
                        reduced_dabs.len() as u32,
                        style.clone(),
                        extent,
                    )],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            let expected_mode = if anchor4 {
                StorageMode::ReducedAnchor4
            } else {
                StorageMode::ReducedSingle
            };
            assert_eq!(
                r.stamp.active_storage_mode().map(|(m, _)| m),
                Some(expected_mode),
                "{label}: expected reduced mode"
            );
            if tiny {
                assert!(
                    r.stamp.pools[expected_mode.index()]
                        .as_ref()
                        .unwrap()
                        .block_count()
                        >= 4,
                    "{label}: expected >= 4 reduced blocks"
                );
            }
            let live_reduced = canonical_pixels(&mut r);

            let mut promote_dab = if promote_to_color {
                make_r([256.0, 256.0], [0.15, 0.75, 0.45])
            } else {
                let mut d = make_r([256.0, 256.0], [0.8, 0.25, 0.15]);
                d.material[2] = 0.4;
                d.radii = [96.0, 48.0];
                d
            };
            if !promote_to_color {
                promote_dab.previous = [1.0, 0.0, 0.0, 0.0];
            }
            submit_ready(
                &mut r,
                FramePacket {
                    dabs: &[promote_dab],
                    dab_batches: &[make_batch(
                        tid,
                        1,
                        DabBatchKind::Persistent,
                        false,
                        false,
                        0,
                        1,
                        style.clone(),
                        extent,
                    )],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            let promoted_mode = r.stamp.active_storage_mode().map(|(m, _)| m);
            assert!(
                promoted_mode.is_some_and(|m| !m.is_reduced()),
                "{label}: expected promotion out of reduced, got {promoted_mode:?}"
            );
            let live_promoted = canonical_pixels(&mut r);

            submit_settled(
                &mut r,
                FramePacket {
                    dabs: &[],
                    dab_batches: &[make_batch(
                        tid,
                        1,
                        DabBatchKind::Persistent,
                        false,
                        true,
                        0,
                        0,
                        style,
                        extent,
                    )],
                    ..packet(doc.scene(), extent)
                },
            );
            let settled = canonical_pixels(&mut r);
            [live_reduced, live_promoted, settled]
        };

        let [r1, p1, s1] = run_one(false);
        let [rn, pn, sn] = run_one(true);
        assert_pixels_exact(&rn, &r1, &format!("{label} reduced live"));
        assert_pixels_exact(&pn, &p1, &format!("{label} promoted live"));
        assert_pixels_exact(&sn, &s1, &format!("{label} promoted settled"));
    };

    run_reduced_case(false, true, "ReducedSingle->ColorSdr");
    run_reduced_case(false, false, "ReducedSingle->Scalar");
    run_reduced_case(true, true, "ReducedAnchor4->ColorSdr");
}

#[test]
fn stroke_past_block_limit_finishes_without_memory_refusal() {
    let extent = [1024, 512];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let mut brush = default_brush(DefaultBrushPreset::OpaqueGouache);
    brush.diameter = 120.0;
    brush.grain = None;
    brush.color_rgba_linear = [0.85, 0.2, 0.15, 1.0];
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let raw: Vec<Dab> = (0..16)
        .map(|i| {
            let x = 64.0 + (i % 8) as f32 * 128.0;
            let y = if i < 8 { 128.0 } else { 384.0 };
            let mut d = make_dab([x, y], 60.0, [0.85, 0.2, 0.15, 1.0], 0.9, 0.9);
            d.dilution = style.wet_mix.dilution;
            d.material = [0.0, 0.8, 1.0, 0.0];
            d.contact = [0.0, 0.0, i as f32 * 0.5, 0.0];
            d
        })
        .collect();
    let dabs = layer_render::stamp_expand_wet_dabs(&style, &raw, &mut None);

    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    set_block_caps(
        &mut r,
        &[
            (StorageMode::ColorHdr16, 16),
            (StorageMode::ColorF32, 16),
            (StorageMode::Scalar, 16),
        ],
    );
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &dabs,
            dab_batches: &[make_batch(
                tid,
                1,
                DabBatchKind::Persistent,
                true,
                false,
                0,
                dabs.len() as u32,
                style.clone(),
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(r.take_refused_stroke().is_none());
    let mode = r.stamp.active.as_ref().unwrap().storage;
    assert!(
        r.stamp.pools[mode.index()].as_ref().unwrap().block_count() >= 8,
        "stroke must span all 8 page blocks past single-block limit"
    );
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(
                tid,
                1,
                DabBatchKind::Persistent,
                false,
                true,
                0,
                0,
                style,
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    );
    complete(&r);
    r.stamp.reclaim_completed();
    let px = canonical_pixels(&mut r);
    let last_px = pixel_at(&px, extent[0], 960, 384);
    assert!(last_px[3] > 0.5, "last dab must paint: {last_px:?}");
    assert!(
        r.stamp.pools[mode.index()].as_ref().unwrap().block_count() <= 1,
        "idle extra blocks must be released after stroke settles"
    );
}

#[test]
fn sparse_stroke_reserves_full_pages_and_fills_later_without_moving() {
    let extent = [1280, 256];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let style = stamp_style(
        BrushAccumulation::Flow,
        1.0,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    let sparse_dabs: Vec<Dab> = (0..5)
        .map(|p| make_dab([p as f32 * 256.0 + 32.0, 32.0], 8.0, [0.8, 0.2, 0.1, 1.0], 0.8, 1.0))
        .collect();
    let fill_dabs: Vec<Dab> = [0u32, 2]
        .into_iter()
        .flat_map(|p| {
            (0..16u32).map(move |s| {
                let x = p * 256 + (s % 4) * 64 + 32;
                let y = (s / 4) * 64 + 32;
                make_dab([x as f32, y as f32], 12.0, [0.8, 0.2, 0.1, 1.0], 0.6, 1.0)
            })
        })
        .collect();

    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    set_block_caps(&mut r, &[(StorageMode::Scalar, 32)]);

    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &sparse_dabs,
            dab_batches: &[make_batch(
                tid,
                1,
                DabBatchKind::Persistent,
                true,
                false,
                0,
                sparse_dabs.len() as u32,
                style.clone(),
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    let scalar_pool = r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap();
    assert_eq!(scalar_pool.block_count(), 3);
    assert_eq!(scalar_pool.active_slots(), 5);
    assert_eq!(scalar_pool.reserved_slots(), 80);
    let owners_before = r.stamp.active.as_ref().unwrap().page_blocks[StorageMode::Scalar.index()].clone();

    submit_ready(
        &mut r,
        FramePacket {
            dabs: &fill_dabs,
            dab_batches: &[make_batch(
                tid,
                1,
                DabBatchKind::Persistent,
                false,
                false,
                0,
                fill_dabs.len() as u32,
                style.clone(),
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    let scalar_pool = r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap();
    assert_eq!(scalar_pool.block_count(), 3);
    assert_eq!(scalar_pool.reserved_slots(), 80);
    let owners_after = &r.stamp.active.as_ref().unwrap().page_blocks[StorageMode::Scalar.index()];
    assert_eq!(owners_after, &owners_before, "page block owners must never move");
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let tiny_px = canonical_pixels(&mut r);

    let (_, ref_px, _) = run_stroke_frames(
        extent,
        sdr,
        &[],
        &[],
        &[(&sparse_dabs, style.clone()), (&fill_dabs, style)],
        |_| {},
    );
    assert_pixels_exact(&tiny_px, &ref_px, "sparse multi-block parity");
}

#[test]
fn refusal_mid_promotion_keeps_preview_and_rolls_back_blocks() {
    let extent = [512, 256];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let style = stamp_style(
        BrushAccumulation::Flow,
        1.0,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    set_block_caps(&mut r, &[(StorageMode::ColorSdr, 16)]);

    let f1_dabs = [
        make_dab([32.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
        make_dab([288.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
        make_dab([96.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
    ];
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &f1_dabs,
            dab_batches: &[
                make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent),
                make_batch(tid, 1, DabBatchKind::Preview, false, false, 2, 1, style.clone(), extent),
            ],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::Scalar);
    let preview_before = r.stamp.active.as_ref().unwrap().preview_slots.clone();
    assert!(!preview_before.is_empty(), "live preview must exist before refused promotion");
    let before_px = canonical_pixels(&mut r);

    let saved_limit = r.raster_tiers.raster.limit();
    let used = r.raster_tiers.raster.used();
    r.raster_tiers.raster.set_limit(used, 0);

    let promote_both = [
        make_dab([160.0, 32.0], 10.0, [0.1, 0.8, 0.2, 1.0], 1.0, 1.0),
        make_dab([288.0, 32.0], 10.0, [0.1, 0.8, 0.2, 1.0], 1.0, 1.0),
    ];
    let err = submit_ready(
        &mut r,
        FramePacket {
            dabs: &promote_both,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 2, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    assert!(
        matches!(err, Err(GpuRasterError::StrokeMemory)),
        "expected StrokeMemory, got {err:?}",
    );
    let _ = r.take_refused_stroke();
    r.stamp.reclaim_completed();

    let active = r.stamp.active.as_ref().unwrap();
    assert_eq!(active.storage, StorageMode::Scalar);
    assert!(!active.mixed_primaries);
    assert_eq!(active.preview_slots, preview_before);
    let prev_pool = r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap();
    for &slot in preview_before.values() {
        assert!(!prev_pool.free.contains(&slot), "restored preview slot {slot} must not be freed");
    }
    let dst_pool = r.stamp.pools[StorageMode::ColorSdr.index()].as_ref().unwrap();
    assert_eq!(dst_pool.active_slots(), 0);
    assert_eq!(dst_pool.reserved_slots(), 0);
    assert!(dst_pool.block_count() <= 1);
    assert_pixels_exact(&canonical_pixels(&mut r), &before_px, "pixels unchanged after refused promotion");

    r.raster_tiers.raster.set_limit(saved_limit, 0);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &promote_both[..1],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    {
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!(active.storage, StorageMode::ColorSdr);
        assert!(active.mixed_primaries);
        assert_eq!(active.page_primary_mode([0, 0]), Some(StorageMode::ColorSdr));
        assert_eq!(active.page_primary_mode([1, 0]), Some(StorageMode::Scalar));
    }
    assert_eq!(r.stamp.pools[StorageMode::ColorSdr.index()].as_ref().unwrap().block_count(), 1);
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let final_px = canonical_pixels(&mut r);
    assert!((pixel_at(&final_px, extent[0], 160, 32)[1] - 0.8).abs() < 2e-2);
    assert!((pixel_at(&final_px, extent[0], 288, 32)[0] - 0.9).abs() < 2e-2);
}

#[test]
fn discarded_frame_opening_new_block_releases_all_slots_and_blocks() {
    let extent = [768, 256];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let style = stamp_style(
        BrushAccumulation::Flow,
        1.0,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let warm = [make_dab([32.0, 32.0], 8.0, [0.5, 0.5, 0.5, 1.0], 1.0, 1.0)];
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &warm,
            dab_batches: &[make_batch(tid, 99, DabBatchKind::Persistent, true, true, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) }).unwrap();
    complete(&r);
    set_block_caps(&mut r, &[(StorageMode::Scalar, 16)]);

    let three_pages = [
        make_dab([32.0, 32.0], 10.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([288.0, 32.0], 10.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([544.0, 32.0], 10.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0),
    ];
    let batch = make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 3, style.clone(), extent);
    {
        let mut encoder = submission::CommandEncoder::new(
            &r.device,
            &wgpu::CommandEncoderDescriptor { label: Some("discard-new-stroke") },
        );
        r.encode_stamp_batch(&mut encoder, &batch, &three_pages, false, view(extent), false)
            .unwrap();
        let pool = r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap();
        assert_eq!(pool.block_count(), 3);
        assert_eq!(pool.active_slots(), 3);
    }
    r.reconcile_stamp_frame();
    r.stamp.reclaim_completed();
    let pool = r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap();
    assert_eq!(pool.block_count(), 0);
    assert_eq!(pool.active_slots(), 0);
    assert_eq!(pool.reserved_slots(), 0);
    assert!(r.stamp.active.is_none());

    submit_ready(
        &mut r,
        FramePacket {
            dabs: &three_pages[..1],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    let before = canonical_pixels(&mut r);
    let owners_before = r.stamp.active.as_ref().unwrap().page_blocks[StorageMode::Scalar.index()].clone();
    assert_eq!(r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap().block_count(), 1);

    let batch2 = make_batch(tid, 2, DabBatchKind::Persistent, false, false, 1, 2, style.clone(), extent);
    {
        let mut encoder = submission::CommandEncoder::new(
            &r.device,
            &wgpu::CommandEncoderDescriptor { label: Some("discard-extra-blocks") },
        );
        r.encode_stamp_batch(&mut encoder, &batch2, &three_pages, false, view(extent), false)
            .unwrap();
        let pool = r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap();
        assert_eq!(pool.block_count(), 3);
        assert_eq!(pool.active_slots(), 3);
    }
    r.reconcile_stamp_frame();
    r.stamp.reclaim_completed();
    let pool = r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap();
    assert_eq!(pool.block_count(), 1);
    assert_eq!(pool.active_slots(), 1);
    assert_eq!(pool.reserved_slots(), 16);
    assert_eq!(
        r.stamp.active.as_ref().unwrap().page_blocks[StorageMode::Scalar.index()],
        owners_before
    );
    assert_pixels_exact(&canonical_pixels(&mut r), &before, "discarded extra blocks keep pixels");
}

#[test]
fn second_allocation_refusal_in_one_frame_restores_all_state_and_next_frame_matches_clean() {
    let extent = [512, 256];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let base_img = layer_core::color::source::rgba8_source(extent, |x, _| if x < 256 { [40, 90, 230, 255] } else { [230, 70, 35, 255] });
    let make_wet_doc = || {
        let mut doc = doc_with_color(extent, sdr);
        paint_mut(&mut doc).base = Some(layer_core::authored::PaintBase::new(base_img.clone().into()));
        doc
    };
    let mut brush = wet_test_brush(
        BrushWetMix {
            dilution: 0.2,
            pull: 0.7,
            attack: 0.4,
            charge: 0.6,
            ..Default::default()
        },
        BrushAccumulation::Flow,
    );
    brush.diameter = 64.0;
    let wet_style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mk_wet = |pos: [f32; 2], dist: f32| {
        let mut d = make_dab(pos, 28.0, [0.9, 0.8, 0.15, 1.0], 0.8, 0.9);
        d.dilution = wet_style.wet_mix.dilution;
        d.material = [0.0, 0.6, 1.0, 0.0];
        d.contact = [0.0, 0.0, dist, 0.0];
        d
    };
    let wet_f1 = layer_render::stamp_expand_wet_dabs(&wet_style, &[mk_wet([96.0, 96.0], 0.0)], &mut None);
    let wet_f2 = layer_render::stamp_expand_wet_dabs(&wet_style, &[mk_wet([340.0, 110.0], 0.5)], &mut None);

    let clean_wet = {
        let doc = make_wet_doc();
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
        submit_ready(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &wet_f1,
                dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, wet_f1.len() as u32, wet_style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        submit_ready(
            &mut r,
            FramePacket {
                dabs: &wet_f2,
                dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, false, 0, wet_f2.len() as u32, wet_style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        submit_settled(
            &mut r,
            FramePacket {
                dabs: &[],
                dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, wet_style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        canonical_pixels(&mut r)
    };

    let doc = make_wet_doc();
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    set_block_caps(&mut r, &[(StorageMode::ColorHdr16, 16), (StorageMode::Scalar, 16)]);
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &wet_f1,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, wet_f1.len() as u32, wet_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);

    let color_before = r.stamp.pools[StorageMode::ColorHdr16.index()].as_ref().unwrap();
    let scalar_before = r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap();
    let (cb0, cs0, cr0) = (color_before.block_count(), color_before.active_slots(), color_before.reserved_slots());
    let (sb0, ss0, sr0) = (scalar_before.block_count(), scalar_before.active_slots(), scalar_before.reserved_slots());
    let owners_before = r.stamp.active.as_ref().unwrap().page_blocks.clone();
    let before_px = canonical_pixels(&mut r);

    let saved_limit = r.raster_tiers.raster.limit();
    r.stamp.reclaim_completed();
    let used = r.raster_tiers.raster.used();
    let color_block_bytes = 16 * StorageMode::ColorHdr16.slot_bytes();
    r.raster_tiers.raster.set_limit(used + color_block_bytes, 0);

    let err = submit_ready(
        &mut r,
        FramePacket {
            dabs: &wet_f2,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, false, 0, wet_f2.len() as u32, wet_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    assert!(
        matches!(err, Err(GpuRasterError::StrokeMemory)),
        "expected StrokeMemory, got {err:?}",
    );
    let _ = r.take_refused_stroke();
    r.stamp.reclaim_completed();

    let color_after = r.stamp.pools[StorageMode::ColorHdr16.index()].as_ref().unwrap();
    let scalar_after = r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap();
    assert_eq!((color_after.block_count(), color_after.active_slots(), color_after.reserved_slots()), (cb0, cs0, cr0));
    assert_eq!((scalar_after.block_count(), scalar_after.active_slots(), scalar_after.reserved_slots()), (sb0, ss0, sr0));
    assert_eq!(r.stamp.active.as_ref().unwrap().page_blocks, owners_before);
    assert_pixels_exact(&canonical_pixels(&mut r), &before_px, "wet second-alloc refusal keeps pixels");

    r.raster_tiers.raster.set_limit(saved_limit, 0);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &wet_f2,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, false, 0, wet_f2.len() as u32, wet_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, wet_style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    assert_pixels_exact(&canonical_pixels(&mut r), &clean_wet, "wet recovery matches clean run");

    let dry_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let dry_f1 = [
        make_dab([32.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
        make_dab([96.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
    ];
    let dry_f2 = [
        make_dab([160.0, 32.0], 10.0, [0.1, 0.8, 0.2, 1.0], 1.0, 1.0),
        make_dab([320.0, 32.0], 10.0, [0.1, 0.8, 0.2, 1.0], 1.0, 1.0),
    ];
    let (_, clean_dry, _) = run_stroke_frames(
        extent,
        sdr,
        &[],
        &[],
        &[(&dry_f1[..1], dry_style.clone()), (&dry_f2, dry_style.clone())],
        |_| {},
    );

    let doc2 = doc_with_color(extent, sdr);
    let tid2 = target(&doc2);
    let mut r2 = WgpuRasterizer::new_native_headless(sdr).unwrap();
    set_block_caps(&mut r2, &[(StorageMode::ColorSdr, 16)]);
    submit_ready(
        &mut r2,
        FramePacket {
            reset_layers: true,
            dabs: &dry_f1,
            dab_batches: &[
                make_batch(tid2, 1, DabBatchKind::Persistent, true, false, 0, 1, dry_style.clone(), extent),
                make_batch(tid2, 1, DabBatchKind::Preview, false, false, 1, 1, dry_style.clone(), extent),
            ],
            ..packet(doc2.scene(), extent)
        },
    )
    .unwrap();
    complete(&r2);
    let prev_before = r2.stamp.active.as_ref().unwrap().preview_slots.clone();
    assert!(!prev_before.is_empty());
    let owners_before = r2.stamp.active.as_ref().unwrap().page_blocks.clone();
    let dry_before_px = canonical_pixels(&mut r2);

    let saved_limit = r2.raster_tiers.raster.limit();
    let used = r2.raster_tiers.raster.used();
    r2.raster_tiers.raster.set_limit(used, 0);
    let err = submit_ready(
        &mut r2,
        FramePacket {
            dabs: &dry_f2,
            dab_batches: &[
                make_batch(tid2, 1, DabBatchKind::Persistent, false, false, 0, 1, dry_style.clone(), extent),
                make_batch(tid2, 1, DabBatchKind::Persistent, false, false, 1, 1, dry_style.clone(), extent),
            ],
            ..packet(doc2.scene(), extent)
        },
    );
    assert!(
        matches!(err, Err(GpuRasterError::StrokeMemory)),
        "expected StrokeMemory, got {err:?}",
    );
    let _ = r2.take_refused_stroke();
    r2.stamp.reclaim_completed();

    let active = r2.stamp.active.as_ref().unwrap();
    assert_eq!(active.storage, StorageMode::Scalar);
    assert_eq!(active.preview_slots, prev_before);
    assert_eq!(active.page_blocks, owners_before);
    let prev_pool = r2.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap();
    for &slot in prev_before.values() {
        assert!(!prev_pool.free.contains(&slot));
    }
    let dst_pool = r2.stamp.pools[StorageMode::ColorSdr.index()].as_ref().unwrap();
    assert_eq!((dst_pool.active_slots(), dst_pool.reserved_slots()), (0, 0));
    assert!(dst_pool.block_count() <= 1);
    assert_pixels_exact(&canonical_pixels(&mut r2), &dry_before_px, "dry second-batch refusal keeps preview and pixels");

    r2.raster_tiers.raster.set_limit(saved_limit, 0);
    submit_ready(
        &mut r2,
        FramePacket {
            dabs: &dry_f2,
            dab_batches: &[
                make_batch(tid2, 1, DabBatchKind::Persistent, false, false, 0, 1, dry_style.clone(), extent),
                make_batch(tid2, 1, DabBatchKind::Persistent, false, false, 1, 1, dry_style.clone(), extent),
            ],
            ..packet(doc2.scene(), extent)
        },
    )
    .unwrap();
    submit_settled(
        &mut r2,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid2, 1, DabBatchKind::Persistent, false, true, 0, 0, dry_style, extent)],
            ..packet(doc2.scene(), extent)
        },
    );
    assert_pixels_exact(&canonical_pixels(&mut r2), &clean_dry, "dry recovery matches clean run");
}

#[test]
fn stroke_a_ends_and_stroke_b_refused_in_same_frame_preserves_stroke_a() {
    let extent = [512, 256];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let style = stamp_style(
        BrushAccumulation::Flow,
        1.0,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    let stroke_a = [
        make_dab([32.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
        make_dab([96.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
        make_dab([160.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
    ];
    let (_, clean_ab, _) = {
        let doc_ref = doc_with_color(extent, sdr);
        let tid_ref = target(&doc_ref);
        let mut r_ref = WgpuRasterizer::new_native_headless(sdr).unwrap();
        submit_ready(
            &mut r_ref,
            FramePacket {
                reset_layers: true,
                dabs: &stroke_a[..1],
                dab_batches: &[make_batch(tid_ref, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
                ..packet(doc_ref.scene(), extent)
            },
        )
        .unwrap();
        let stroke_b_dabs = [
            make_dab([224.0, 32.0], 10.0, [0.1, 0.8, 0.2, 1.0], 1.0, 1.0),
            make_dab([320.0, 32.0], 10.0, [0.1, 0.8, 0.2, 1.0], 1.0, 1.0),
        ];
        submit_settled(
            &mut r_ref,
            FramePacket {
                dabs: &stroke_a[2..3],
                dab_batches: &[make_batch(tid_ref, 1, DabBatchKind::Persistent, false, true, 0, 1, style.clone(), extent)],
                ..packet(doc_ref.scene(), extent)
            },
        );
        submit_ready(
            &mut r_ref,
            FramePacket {
                dabs: &stroke_b_dabs,
                dab_batches: &[make_batch(tid_ref, 2, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)],
                ..packet(doc_ref.scene(), extent)
            },
        )
        .unwrap();
        submit_settled(
            &mut r_ref,
            FramePacket {
                dabs: &[],
                dab_batches: &[make_batch(tid_ref, 2, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
                ..packet(doc_ref.scene(), extent)
            },
        );
        (Vec::<[f32; 4]>::new(), canonical_pixels(&mut r_ref), 0usize)
    };

    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    set_block_caps(&mut r, &[(StorageMode::Scalar, 16)]);
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &stroke_a[..2],
            dab_batches: &[
                make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent),
                make_batch(tid, 1, DabBatchKind::Preview, false, false, 1, 1, style.clone(), extent),
            ],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);

    assert!(!r.stamp.active.as_ref().unwrap().preview_slots.is_empty());
    let before_px = canonical_pixels(&mut r);

    submit_settled(
        &mut r,
        FramePacket {
            dabs: &stroke_a[2..3],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    complete(&r);
    let after_a_px = canonical_pixels(&mut r);
    assert!(after_a_px != before_px, "finished stroke A must update canvas");

    let saved_limit = r.raster_tiers.raster.limit();
    let used = r.raster_tiers.raster.used();
    r.raster_tiers.raster.set_limit(used, 0);

    let stroke_b_dabs = [
        make_dab([224.0, 32.0], 10.0, [0.1, 0.8, 0.2, 1.0], 1.0, 1.0),
        make_dab([320.0, 32.0], 10.0, [0.1, 0.8, 0.2, 1.0], 1.0, 1.0),
    ];
    let err = submit_ready(
        &mut r,
        FramePacket {
            dabs: &stroke_b_dabs,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    assert!(
        matches!(err, Err(GpuRasterError::StrokeMemory)),
        "expected StrokeMemory, got {err:?}",
    );
    let _ = r.take_refused_stroke();
    r.stamp.reclaim_completed();

    assert!(r.stamp.active.is_none(), "refused stroke B must not leave a half-built active stroke");
    assert_pixels_exact(&canonical_pixels(&mut r), &after_a_px, "stroke A pixels preserved after B refusal");
    assert_all_pools_idle_and_unique(&mut r, "after stroke B refusal");

    r.raster_tiers.raster.set_limit(saved_limit, 0);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &stroke_b_dabs,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    assert_pixels_exact(&canonical_pixels(&mut r), &clean_ab, "A ends and B starts cleanly after refusal");
    assert_all_pools_idle_and_unique(&mut r, "A ends and B starts");

    let mut smudge_brush = default_brush(DefaultBrushPreset::Smudge);
    smudge_brush.diameter = 24.0;
    smudge_brush.grain = None;
    let smudge_style = DabStyle::for_brush(&smudge_brush, StrokeTool::Brush);
    let smudge_dab = make_dab([48.0, 48.0], 12.0, [0.2, 0.3, 0.8, 1.0], 1.0, 1.0);
    let smudge_tile = [256u32, 256];
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[smudge_dab],
            dab_batches: &[make_batch(tid, 3, DabBatchKind::Persistent, true, true, 0, 1, smudge_style.clone(), smudge_tile)],
            ..packet(doc.scene(), extent)
        },
    );
    assert!(
        r.paint_layers[0].pages.iter().find(|p| p.coordinate == [0, 0]).unwrap().secondary.is_some(),
        "smudge must leave a secondary surface on [0, 0]"
    );

    submit_ready(
        &mut r,
        FramePacket {
            dabs: &stroke_a[..1],
            dab_batches: &[make_batch(tid, 4, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);

    r.test.discard_frame = true;
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &stroke_a[2..3],
            dab_batches: &[make_batch(tid, 4, DabBatchKind::Persistent, false, true, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    r.stamp.reclaim_completed();
    assert!(
        r.stamp.active.as_ref().is_some_and(|a| a.stroke_id == StrokeId(4)),
        "discarded merge must roll stroke 4 back"
    );
    assert!(
        r.paint_layers[0].pages.iter().find(|p| p.coordinate == [0, 0]).unwrap().secondary.is_some(),
        "rolled-back merge must return the borrowed secondary surface to the old page"
    );

    submit_settled(
        &mut r,
        FramePacket {
            dabs: &stroke_a[2..3],
            dab_batches: &[make_batch(tid, 4, DabBatchKind::Persistent, false, true, 0, 1, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[smudge_dab],
            dab_batches: &[make_batch(tid, 5, DabBatchKind::Persistent, true, true, 0, 1, smudge_style, smudge_tile)],
            ..packet(doc.scene(), extent)
        },
    );
    assert_all_pools_idle_and_unique(&mut r, "rolled-back merge with following smudge");
}

fn assert_all_pools_idle_and_unique(r: &mut WgpuRasterizer, label: &str) {
    complete(r);
    r.stamp.reclaim_completed();
    for mode in StorageMode::ALL {
        if let Some(pool) = r.stamp.pools[mode.index()].as_mut() {
            assert!(pool.is_idle(), "{label}: real pool {mode:?} not idle");
            assert_eq!(pool.active_slots(), 0, "{label}: real pool {mode:?} leaked slots");
            assert_eq!(pool.reserved_slots(), 0, "{label}: real pool {mode:?} leaked reserves");
            assert!(
                !pool.has_duplicate_free_slots(),
                "{label}: real pool {mode:?} has duplicate free slots"
            );
            assert!(pool.block_count() <= 1, "{label}: real pool {mode:?} kept idle extra blocks");
        }
        if let Some(pool) = r.stamp.preview_pools[mode.index()].as_mut() {
            assert!(pool.is_idle(), "{label}: preview pool {mode:?} not idle");
            assert_eq!(pool.active_slots(), 0, "{label}: preview pool {mode:?} leaked slots");
            assert!(
                !pool.has_duplicate_free_slots(),
                "{label}: preview pool {mode:?} has duplicate free slots"
            );
        }
    }
}

#[test]
fn replaced_stroke_after_preview_and_promotion_retires_cleanly_on_submit() {
    let extent = [512, 256];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let style = stamp_style(
        BrushAccumulation::Flow,
        1.0,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    set_block_caps(&mut r, &[(StorageMode::Scalar, 16), (StorageMode::ColorSdr, 16)]);

    let f1_dabs = [
        make_dab([32.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
        make_dab([96.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
    ];
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &f1_dabs,
            dab_batches: &[
                make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent),
                make_batch(tid, 1, DabBatchKind::Preview, false, false, 1, 1, style.clone(), extent),
            ],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::Scalar);
    let preview_before = r.stamp.active.as_ref().unwrap().preview_slots.clone();
    assert!(!preview_before.is_empty());

    let f2_dabs = [
        make_dab([160.0, 32.0], 10.0, [0.1, 0.85, 0.2, 1.0], 1.0, 1.0),
        make_dab([320.0, 32.0], 10.0, [0.1, 0.2, 0.9, 1.0], 1.0, 1.0),
        make_dab([420.0, 32.0], 10.0, [0.1, 0.2, 0.9, 1.0], 1.0, 1.0),
    ];
    let saved_limit = r.raster_tiers.raster.limit();
    let used = r.raster_tiers.raster.used();
    r.raster_tiers.raster.set_limit(used, 0);
    let err = submit_ready(
        &mut r,
        FramePacket {
            dabs: &f2_dabs,
            dab_batches: &[
                make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent),
                make_batch(tid, 2, DabBatchKind::Persistent, true, false, 1, 2, style.clone(), extent),
            ],
            ..packet(doc.scene(), extent)
        },
    );
    assert!(matches!(err, Err(GpuRasterError::StrokeMemory)));
    let _ = r.take_refused_stroke();
    r.stamp.reclaim_completed();
    let active = r.stamp.active.as_ref().unwrap();
    assert_eq!(active.stroke_id, StrokeId(1));
    assert_eq!(active.storage, StorageMode::Scalar);
    assert_eq!(active.preview_slots, preview_before);

    r.raster_tiers.raster.set_limit(saved_limit, 0);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &f2_dabs,
            dab_batches: &[
                make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent),
                make_batch(tid, 2, DabBatchKind::Persistent, true, false, 1, 2, style.clone(), extent),
            ],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active.as_ref().unwrap().stroke_id, StrokeId(2));

    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    assert_all_pools_idle_and_unique(&mut r, "Mutated->Replaced submit");
}

#[test]
fn small_wet_stroke_is_ready_without_gather_pipelines_and_crossing_packet_waits() {
    let extent = [1024, 512];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let brush = wet_test_brush(
        BrushWetMix {
            dilution: 0.0,
            pull: 0.2,
            attack: 1.0,
            charge: 1.0,
            ..Default::default()
        },
        BrushAccumulation::Flow,
    );
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mk_wet = |pos: [f32; 2], radius: f32| {
        let mut d = make_dab(pos, radius, [0.9, 0.4, 0.2, 1.0], 0.8, 0.9);
        d.dilution = style.wet_mix.dilution;
        d.material = [0.0, 0.6, 1.0, 0.0];
        d
    };
    let small_dabs = layer_render::stamp_expand_wet_dabs(&style, &[mk_wet([64.0, 64.0], 24.0)], &mut None);
    let huge_dabs = layer_render::stamp_expand_wet_dabs(&style, &[mk_wet([256.0, 256.0], 280.0)], &mut None);
    let base = wet_base_variant(false, &style);

    let reference = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let mut r = crate::test_support::staged_renderer(&reference, sdr);
    set_block_caps(&mut r, &[(StorageMode::ColorHdr16, 32), (StorageMode::Scalar, 32)]);
    let (variant, spread) = wet_requirements(StorageMode::ColorHdr16, &style);
    let half = draws_half_pages(sdr.depth, false);
    let wet_edged = wet_resolve_edged(&style);
    pollster::block_on(
        r.compilation.prepare_all(
            r.pipelines
                .stamp
                .wet_stroke_pipelines(variant, spread, half, false, wet_edged),
        ),
    )
    .unwrap();
    assert!(!r.pipelines.stamp.wet_pickup_gather[base & 1].ready());
    assert!(!r.pipelines.stamp.wet_pickup_gathered[base >> 1].ready());

    let small_batches = [make_batch(
        tid,
        1,
        DabBatchKind::Persistent,
        true,
        false,
        0,
        small_dabs.len() as u32,
        style.clone(),
        extent,
    )];
    let small_packet = FramePacket {
        reset_layers: true,
        dabs: &small_dabs,
        dab_batches: &small_batches,
        ..packet(doc.scene(), extent)
    };
    let reqs_small = r.stamp.packet_requirements(
        &r.device,
        &small_packet,
        sdr.space,
        sdr.depth,
        false,
        None,
        |s, m| r.dispatched_accum_variants(s, m),
    );
    assert_eq!(reqs_small.wet_gather, [false; WET_DEPOSIT_COPIES]);
    assert!(
        r.brush_batches_wait(small_packet).is_none(),
        "small wet stroke must be ready without gather pipelines"
    );
    assert!(!r.pipelines.stamp.wet_pickup_gather[base & 1].ready());
    assert!(!r.pipelines.stamp.wet_pickup_gathered[base >> 1].ready());

    let huge_batches = [make_batch(
        tid,
        2,
        DabBatchKind::Persistent,
        true,
        false,
        0,
        huge_dabs.len() as u32,
        style.clone(),
        extent,
    )];
    let huge_packet = FramePacket {
        reset_layers: true,
        dabs: &huge_dabs,
        dab_batches: &huge_batches,
        ..packet(doc.scene(), extent)
    };
    let reqs_huge = r.stamp.packet_requirements(
        &r.device,
        &huge_packet,
        sdr.space,
        sdr.depth,
        false,
        None,
        |s, m| r.dispatched_accum_variants(s, m),
    );
    assert!(reqs_huge.wet_gather[base]);
    assert!(
        r.brush_batches_wait(huge_packet).is_some(),
        "packet that can cross one block must wait for gather pipelines"
    );

    let mut r2 = crate::test_support::staged_renderer(&reference, sdr);
    set_block_caps(
        &mut r2,
        &[
            (StorageMode::ColorHdr16, 64),
            (StorageMode::ColorF32, 32),
            (StorageMode::Scalar, 64),
        ],
    );
    let f1_dabs = layer_render::stamp_expand_wet_dabs(
        &style,
        &[mk_wet([64.0, 64.0], 24.0), mk_wet([320.0, 64.0], 24.0)],
        &mut None,
    );
    submit_ready(
        &mut r2,
        FramePacket {
            reset_layers: true,
            dabs: &f1_dabs,
            dab_batches: &[make_batch(
                tid,
                3,
                DabBatchKind::Persistent,
                true,
                false,
                0,
                f1_dabs.len() as u32,
                style.clone(),
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r2);
    assert_eq!(r2.stamp.active.as_ref().unwrap().storage, StorageMode::ColorHdr16);
    assert_eq!(
        r2.stamp.pools[StorageMode::ColorHdr16.index()]
            .as_ref()
            .unwrap()
            .reserved_slots(),
        32
    );
    let (f32_variant, _) = wet_requirements(StorageMode::ColorF32, &style);
    let f32_base = wet_base_variant(true, &style);
    assert!(!r2.pipelines.stamp.wet_pickup_gather[f32_base & 1].ready());
    pollster::block_on(
        r2.compilation.prepare_all(
            r2.pipelines
                .stamp
                .wet_stroke_pipelines(f32_variant, spread, half, false, wet_edged)
                .chain([&r2.pipelines.stamp.promote]),
        ),
    )
    .unwrap();
    assert!(!r2.pipelines.stamp.wet_pickup_gather[f32_base & 1].ready());

    let mut promote_raw = mk_wet([576.0, 64.0], 24.0);
    promote_raw.flow = 1e-5;
    let f2_dabs = layer_render::stamp_expand_wet_dabs(&style, &[promote_raw], &mut None);
    let f2_batches = [make_batch(
        tid,
        3,
        DabBatchKind::Persistent,
        false,
        false,
        0,
        f2_dabs.len() as u32,
        style.clone(),
        extent,
    )];
    let f2_packet = FramePacket {
        dabs: &f2_dabs,
        dab_batches: &f2_batches,
        ..packet(doc.scene(), extent)
    };
    let reqs_promote = r2.stamp.packet_requirements(
        &r2.device,
        &f2_packet,
        sdr.space,
        sdr.depth,
        false,
        None,
        |s, m| r2.dispatched_accum_variants(s, m),
    );
    assert!(reqs_promote.promote);
    assert!(reqs_promote.wet_gather[f32_base]);
    assert!(
        r2.brush_batches_wait(f2_packet).is_some(),
        "stroke near full F32 block promoting in this packet must wait for F32 gather pipeline"
    );
    submit_ready(&mut r2, f2_packet).unwrap();
    assert_eq!(r2.stamp.active.as_ref().unwrap().storage, StorageMode::ColorF32);
    assert!(
        r2.stamp.pools[StorageMode::ColorF32.index()]
            .as_ref()
            .unwrap()
            .block_count()
            >= 2
    );
    submit_settled(
        &mut r2,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 3, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    assert_all_pools_idle_and_unique(&mut r2, "wet F32 promotion gather wait");
}

#[test]
fn scalar_promoted_to_f32_before_wet_stroke_waits_for_gather() {
    let extent = [1024, 512];
    let f32_color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    };
    let doc = doc_with_color(extent, f32_color);
    let tid = target(&doc);
    let dry_style = stamp_style(
        BrushAccumulation::Flow,
        1.0,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    let wet_brush = wet_test_brush(
        BrushWetMix {
            dilution: 0.2,
            pull: 0.75,
            attack: 0.4,
            charge: 0.6,
            ..Default::default()
        },
        BrushAccumulation::Flow,
    );
    let wet_style = DabStyle::for_brush(&wet_brush, StrokeTool::Brush);
    let f32_base = wet_base_variant(true, &wet_style);
    let (f32_variant, spread) = wet_requirements(StorageMode::ColorF32, &wet_style);
    let half = draws_half_pages(f32_color.depth, false);
    let wet_edged = wet_resolve_edged(&wet_style);

    let reference = WgpuRasterizer::new_native_headless(f32_color).unwrap();
    let mut r = crate::test_support::staged_renderer(&reference, f32_color);
    set_block_caps(&mut r, &[(StorageMode::ColorF32, 48), (StorageMode::Scalar, 64)]);

    let dry_f1 = [
        make_dab([64.0, 64.0], 20.0, [0.8, 0.2, 0.1, 1.0], 0.8, 1.0),
        make_dab([320.0, 64.0], 20.0, [0.8, 0.2, 0.1, 1.0], 0.8, 1.0),
    ];
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &dry_f1,
            dab_batches: &[make_batch(
                tid,
                1,
                DabBatchKind::Persistent,
                true,
                false,
                0,
                dry_f1.len() as u32,
                dry_style.clone(),
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::Scalar);
    assert_eq!(
        r.stamp.pools[StorageMode::Scalar.index()]
            .as_ref()
            .unwrap()
            .reserved_slots(),
        32
    );
    assert_eq!(
        r.stamp.pools[StorageMode::ColorF32.index()]
            .as_ref()
            .unwrap()
            .reserved_slots(),
        0
    );

    let variants = r.dispatched_accum_variants(&dry_style, false);
    pollster::block_on(
        r.compilation.prepare_all(
            r.pipelines
                .stamp
                .mode_pipelines_for(StorageMode::ColorF32, variants, half, false, false)
                .chain(
                    r.pipelines
                        .stamp
                        .wet_stroke_pipelines(f32_variant, spread, half, false, wet_edged),
                )
                .chain([&r.pipelines.stamp.promote, &r.pipelines.stamp.copy_slots]),
        ),
    )
    .unwrap();
    assert!(!r.pipelines.stamp.wet_pickup_gather[f32_base & 1].ready());
    assert!(!r.pipelines.stamp.wet_pickup_gathered[f32_base >> 1].ready());

    let dry_end = make_dab([64.0, 64.0], 20.0, [0.8, 0.2, 0.1, 1.0], 1e-5, 1.0);
    let mut wet_raw = make_dab([512.0, 64.0], 48.0, [0.1, 0.7, 0.9, 1.0], 0.8, 0.9);
    wet_raw.dilution = wet_style.wet_mix.dilution;
    wet_raw.material = [0.0, 0.6, 1.0, 0.0];
    let wet_b = layer_render::stamp_expand_wet_dabs(&wet_style, &[wet_raw], &mut None);
    let mut f2_dabs = vec![dry_end];
    f2_dabs.extend_from_slice(&wet_b);
    let f2_batches = [
        make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 1, dry_style, extent),
        make_batch(
            tid,
            2,
            DabBatchKind::Persistent,
            true,
            false,
            1,
            wet_b.len() as u32,
            wet_style,
            extent,
        ),
    ];
    let f2_packet = FramePacket {
        dabs: &f2_dabs,
        dab_batches: &f2_batches,
        ..packet(doc.scene(), extent)
    };
    let reqs = r.stamp.packet_requirements(
        &r.device,
        &f2_packet,
        f32_color.space,
        f32_color.depth,
        false,
        None,
        |s, m| r.dispatched_accum_variants(s, m),
    );
    assert!(reqs.promote);
    assert!(
        reqs.wet_gather[f32_base],
        "Scalar pages promoted to F32 plus wet B must require F32 wet gather pipelines"
    );
    assert!(
        r.brush_batches_wait(f2_packet).is_some(),
        "packet promoting Scalar into F32 before wet B must wait for gather pipelines"
    );
}

#[test]
fn completed_hover_replaced_by_same_size_fits_and_discard_restores_without_overlap() {
    let extent = [768, 768];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let brush = wet_test_brush(
        BrushWetMix {
            dilution: 0.0,
            pull: 0.2,
            attack: 1.0,
            charge: 1.0,
            ..Default::default()
        },
        BrushAccumulation::Flow,
    );
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mk_hover = |rgb: [f32; 3]| {
        let mut d = make_dab([384.0, 384.0], 340.0, [rgb[0], rgb[1], rgb[2], 1.0], 0.9, 1.0);
        d.dilution = style.wet_mix.dilution;
        d.material = [0.0, 0.8, 1.0, 0.0];
        layer_render::stamp_expand_wet_dabs(&style, &[d], &mut None)
    };
    let hover1_dabs = mk_hover([0.9, 0.15, 0.1]);
    let hover2_dabs = mk_hover([0.1, 0.85, 0.2]);

    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let (variant, spread) = wet_requirements(StorageMode::ColorHdr16, &style);
    let half = draws_half_pages(sdr.depth, false);
    let wet_edged = wet_resolve_edged(&style);
    pollster::block_on(
        r.compilation.prepare_all(
            r.pipelines
                .stamp
                .wet_stroke_pipelines(variant, spread, half, false, wet_edged),
        ),
    )
    .unwrap();
    let hover_batch = |seq: u64, count: u32| {
        let mut b = make_batch(
            tid,
            0,
            DabBatchKind::Preview,
            true,
            false,
            0,
            count,
            style.clone(),
            extent,
        );
        b.stroke_id = StrokeId::transient(seq);
        b
    };

    let b1 = [hover_batch(1, hover1_dabs.len() as u32)];
    r.set_live_edit_frame(Some(layer_render::LiveEditFrame::new(
        StrokeId::transient(1),
        1,
        tid,
        layer_render::LiveEditFrameMode::Preview,
    )));
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &hover1_dabs,
            dab_batches: &b1,
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    r.set_live_edit_frame(None);
    complete(&r);
    let active1 = r.stamp.active.as_ref().expect("hover 1 must render");
    assert_eq!(active1.stroke_id, StrokeId::transient(1));
    assert_eq!(active1.preview_slots.len(), 144);
    let hover1_slots = active1.preview_slots.clone();
    let hover1_amounts = active1.preview_fields[WET_AMOUNT].clone();
    let hover1_px = canonical_pixels(&mut r);
    assert!(pixel_at(&hover1_px, extent[0], 384, 384)[0] > 0.5);

    let b2 = [hover_batch(2, hover2_dabs.len() as u32)];
    r.set_live_edit_frame(Some(layer_render::LiveEditFrame::new(
        StrokeId::transient(2),
        2,
        tid,
        layer_render::LiveEditFrameMode::Preview,
    )));
    r.test.discard_frame = true;
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &hover2_dabs,
            dab_batches: &b2,
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    r.set_live_edit_frame(None);
    assert!(!r.test.discard_frame, "frame 2 must have been discarded");
    r.reconcile_stamp_frame();

    let restored = r
        .stamp
        .active
        .as_ref()
        .expect("hover 1 must be restored after discarded replacement");
    assert_eq!(restored.stroke_id, StrokeId::transient(1));
    assert_eq!(restored.preview_slots, hover1_slots);
    assert_eq!(restored.preview_fields[WET_AMOUNT], hover1_amounts);
    let color_pool = r.stamp.preview_pools[StorageMode::ColorHdr16.index()]
        .as_ref()
        .unwrap();
    let scalar_pool = r.stamp.preview_pools[StorageMode::Scalar.index()]
        .as_ref()
        .unwrap();
    assert!(!color_pool.has_duplicate_free_slots());
    assert!(!scalar_pool.has_duplicate_free_slots());
    for &slot in hover1_slots.values() {
        assert!(!color_pool.free.contains(&slot), "restored hover slot {slot} is also free");
        assert!(
            !color_pool.retired.iter().any(|(_, s, _)| s.contains(&slot)),
            "restored hover slot {slot} is also retired"
        );
    }
    for &slot in hover1_amounts.values() {
        assert!(!scalar_pool.free.contains(&slot), "restored hover amount slot {slot} is also free");
        assert!(
            !scalar_pool.retired.iter().any(|(_, s, _)| s.contains(&slot)),
            "restored hover amount slot {slot} is also retired"
        );
    }
    assert_pixels_exact(
        &canonical_pixels(&mut r),
        &hover1_px,
        "discarded hover replacement preserves hover 1 pixels",
    );

    r.set_live_edit_frame(Some(layer_render::LiveEditFrame::new(
        StrokeId::transient(2),
        2,
        tid,
        layer_render::LiveEditFrameMode::Preview,
    )));
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &hover2_dabs,
            dab_batches: &b2,
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    r.set_live_edit_frame(None);
    complete(&r);
    let active2 = r
        .stamp
        .active
        .as_ref()
        .expect("same-size hover replacement must fit in 256-slot preview pool");
    assert_eq!(active2.stroke_id, StrokeId::transient(2));
    assert_eq!(active2.preview_slots.len(), 144);
    let hover2_px = canonical_pixels(&mut r);
    assert!(pixel_at(&hover2_px, extent[0], 384, 384)[1] > 0.5);
    assert!(pixel_at(&hover2_px, extent[0], 384, 384)[0] < 0.3);

    r.stamp.clear_preview();
    assert_all_pools_idle_and_unique(&mut r, "hover replacement cleanup");
}

#[test]
fn multi_block_stroke_releases_extra_blocks_and_tier_bytes_on_next_empty_frame() {
    let extent = [1024, 256];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let style = stamp_style(
        BrushAccumulation::Flow,
        1.0,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    let four_pages = [
        make_dab([64.0, 64.0], 20.0, [0.8, 0.2, 0.1, 1.0], 0.9, 1.0),
        make_dab([320.0, 64.0], 20.0, [0.8, 0.2, 0.1, 1.0], 0.9, 1.0),
        make_dab([576.0, 64.0], 20.0, [0.8, 0.2, 0.1, 1.0], 0.9, 1.0),
        make_dab([832.0, 64.0], 20.0, [0.8, 0.2, 0.1, 1.0], 0.9, 1.0),
    ];

    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    for warm_id in [1u64, 2u64] {
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: warm_id == 1,
                dabs: &four_pages,
                dab_batches: &[make_batch(
                    tid,
                    warm_id,
                    DabBatchKind::Persistent,
                    true,
                    true,
                    0,
                    4,
                    style.clone(),
                    extent,
                )],
                ..packet(doc.scene(), extent)
            },
        );
        complete(&r);
    }
    submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
    complete(&r);

    set_block_caps(&mut r, &[(StorageMode::Scalar, 16)]);
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &four_pages[..1],
            dab_batches: &[make_batch(
                tid,
                3,
                DabBatchKind::Persistent,
                true,
                true,
                0,
                1,
                style.clone(),
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    );
    complete(&r);
    submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
    complete(&r);
    let one_block_tier_used = r.raster_tiers.paint.used();
    let one_block_storage = r.stamp.pools[StorageMode::Scalar.index()]
        .as_ref()
        .unwrap()
        .storage_bytes();
    assert_eq!(
        r.stamp.pools[StorageMode::Scalar.index()]
            .as_ref()
            .unwrap()
            .block_count(),
        1
    );

    submit_ready(
        &mut r,
        FramePacket {
            dabs: &four_pages,
            dab_batches: &[make_batch(
                tid,
                4,
                DabBatchKind::Persistent,
                true,
                false,
                0,
                4,
                style.clone(),
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(
        r.stamp.pools[StorageMode::Scalar.index()]
            .as_ref()
            .unwrap()
            .block_count(),
        4
    );
    assert!(r.raster_tiers.paint.used() > one_block_tier_used);

    {
        let mut encoder = submission::CommandEncoder::new(
            &r.device,
            &wgpu::CommandEncoderDescriptor { label: Some("in-flight-multi-block-merge") },
        );
        r.begin_stamp_merge(&mut encoder, tid, StrokeId(4), None, None).unwrap();
        r.uploads.finish(&encoder);
        let mut hold = submission::CommandEncoder::new(
            &r.device,
            &wgpu::CommandEncoderDescriptor { label: Some("hold-retire-in-flight") },
        );
        let hold_sub = hold.submission();
        let sub = encoder.submit(&r.queue);
        if let Some(mut mcp) = r.stamp.merge_checkpoint.take()
            && let Some(committed) = mcp.committed.take()
        {
            r.stamp.retire_stroke(committed.merging.stroke, Some(hold_sub));
        }
        r.last_submission = sub;
        let _ = hold.submit(&r.queue);
    }
    complete(&r);
    assert_eq!(
        r.stamp.pools[StorageMode::Scalar.index()]
            .as_ref()
            .unwrap()
            .block_count(),
        4,
        "before empty frame, retired blocks await reconciliation"
    );

    submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
    complete(&r);
    let pool = r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap();
    assert_eq!(
        pool.block_count(),
        1,
        "one empty frame after completed merge must release extra blocks without manual drain"
    );
    assert_eq!(pool.storage_bytes(), one_block_storage);
    assert_eq!(
        r.raster_tiers.paint.used(),
        one_block_tier_used,
        "paint tier usage must return to one-block baseline"
    );
    assert!(
        r.stamp.resolve_staging.bindings.is_empty(),
        "releasing extra blocks must clear cached resolve bind groups"
    );
}

#[test]
fn empty_merge_and_preview_continuation_failure_survive_discard() {
    let extent = [512, 256];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);

    let mut main_brush = default_brush(DefaultBrushPreset::Paintbrush);
    main_brush.diameter = 64.0;
    main_brush.grain = None;
    main_brush.wet_mix = BrushWetMix::default();
    let mut sub_brush = main_brush.clone();
    sub_brush.diameter = 48.0;
    main_brush.second_brush = Some(BrushSecond {
        brush: Box::new(sub_brush),
        join: SecondBrushJoin::Multiply,
        strength: 0.75,
        size_ratio: 1.0,
        size_offset: 0.0,
        main_size: None,
        main_flow: None,
    });
    let sec_style = DabStyle::for_brush(&main_brush, StrokeTool::Brush);
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let warm = [make_dab([32.0, 32.0], 10.0, [0.5, 0.5, 0.5, 1.0], 1.0, 1.0)];
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &warm,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, sec_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    complete(&r);
    r.stamp.reclaim_completed();

    let second_only_hit = make_dab([64.0, 64.0], 16.0, [1.0; 4], 0.8, 1.0).as_second_tip();
    let open_batch = make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 1, sec_style, extent);
    {
        let mut encoder = submission::CommandEncoder::new(
            &r.device,
            &wgpu::CommandEncoderDescriptor { label: Some("empty-merge-discard") },
        );
        let d = r
            .encode_stamp_batch(&mut encoder, &open_batch, &[second_only_hit], false, view(extent), false)
            .unwrap();
        assert!(d.is_empty());
        assert!(r.stamp.active.is_some());
        r.begin_stamp_merge(&mut encoder, tid, StrokeId(2), None, None).unwrap();
    }
    r.reconcile_stamp_frame();
    let scalar_pool = r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap();
    assert!(
        !scalar_pool.has_duplicate_free_slots(),
        "discarding an empty merge must not double-free reused slots"
    );
    assert_eq!(scalar_pool.active_slots(), 0);
    assert_eq!(scalar_pool.reserved_slots(), 0);

    let style = stamp_style(
        BrushAccumulation::Flow,
        1.0,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    let mut r2 = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let half = draws_half_pages(sdr.depth, false);
    let variants = r2.dispatched_accum_variants(&style, false);
    pollster::block_on(
        r2.compilation.prepare_all(
            std::iter::once(&r2.pipelines.stamp.copy_slots).chain(
                r2.pipelines
                    .stamp
                    .mode_pipelines_for(StorageMode::Scalar, variants, half, false, false),
            ),
        ),
    )
    .unwrap();
    let preview_f1 = [make_dab([64.0, 64.0], 16.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0)];
    let mut b1 = make_batch(tid, 0, DabBatchKind::Preview, true, false, 0, 1, style.clone(), extent);
    b1.stroke_id = StrokeId::transient(10);
    r2.set_live_edit_frame(Some(layer_render::LiveEditFrame::new(
        StrokeId::transient(10),
        10,
        tid,
        layer_render::LiveEditFrameMode::Preview,
    )));
    submit_ready(
        &mut r2,
        FramePacket {
            reset_layers: true,
            dabs: &preview_f1,
            dab_batches: &[b1],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    r2.set_live_edit_frame(None);
    complete(&r2);
    let prev_slots_before = r2.stamp.active.as_ref().unwrap().preview_slots.clone();
    assert!(!prev_slots_before.is_empty());

    let p_pool = r2.stamp.preview_pools[StorageMode::Scalar.index()].as_mut().unwrap();
    p_pool.set_max_slots(prev_slots_before.len() as u32);
    let preview_f2 = [make_dab([320.0, 64.0], 16.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0)];
    let mut b2 = make_batch(tid, 0, DabBatchKind::Preview, false, false, 0, 1, style, extent);
    b2.stroke_id = StrokeId::transient(10);
    {
        let mut encoder = submission::CommandEncoder::new(
            &r2.device,
            &wgpu::CommandEncoderDescriptor { label: Some("preview-cont-fail-discard") },
        );
        let d = r2
            .encode_stamp_batch(&mut encoder, &b2, &preview_f2, true, view(extent), false)
            .unwrap();
        assert!(d.is_empty());
    }
    r2.reconcile_stamp_frame();
    let restored = r2
        .stamp
        .active
        .as_ref()
        .expect("preview-only continuation failure followed by discard must restore active preview");
    assert_eq!(restored.stroke_id, StrokeId::transient(10));
    assert_eq!(restored.preview_slots, prev_slots_before);
    let p_pool = r2.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap();
    assert!(!p_pool.has_duplicate_free_slots());
    for &slot in prev_slots_before.values() {
        assert!(!p_pool.free.contains(&slot));
    }

    let wet_brush = wet_test_brush(
        BrushWetMix {
            dilution: 0.0,
            pull: 0.2,
            attack: 1.0,
            charge: 1.0,
            ..Default::default()
        },
        BrushAccumulation::Flow,
    );
    let wet_style = DabStyle::for_brush(&wet_brush, StrokeTool::Brush);
    let mut r3 = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let (w_variant, w_spread) = wet_requirements(StorageMode::ColorHdr16, &wet_style);
    let w_edged = wet_resolve_edged(&wet_style);
    pollster::block_on(
        r3.compilation.prepare_all(
            r3.pipelines
                .stamp
                .wet_stroke_pipelines(w_variant, w_spread, half, false, w_edged),
        ),
    )
    .unwrap();
    let mut warm_wet = make_dab([64.0, 64.0], 12.0, [0.9, 0.2, 0.1, 1.0], 0.9, 1.0);
    warm_wet.dilution = wet_style.wet_mix.dilution;
    warm_wet.material = [0.0, 0.8, 1.0, 0.0];
    let warm_dabs = layer_render::stamp_expand_wet_dabs(&wet_style, &[warm_wet], &mut None);
    let mut color_pool = SlotPool::with_max_slots(
        &r3.device,
        &r3.stamp.preview_tier,
        StorageMode::ColorHdr16,
        16,
    );
    {
        let mut enc = submission::CommandEncoder::new(
            &r3.device,
            &wgpu::CommandEncoderDescriptor { label: Some("seed-free-preview-slot") },
        );
        let seeded = color_pool.alloc_many(&r3.device, &mut enc, 2).unwrap();
        let sub = enc.submit(&r3.queue);
        r3.last_submission = sub;
        complete(&r3);
        color_pool.reconcile();
        color_pool.retire(None, vec![seeded[1]]);
    }
    r3.stamp.preview_pools[StorageMode::ColorHdr16.index()] = Some(color_pool);
    let mut scalar_pool = SlotPool::with_max_slots(
        &r3.device,
        &r3.stamp.preview_tier,
        StorageMode::Scalar,
        1,
    );
    scalar_pool.set_max_slots(0);
    r3.stamp.preview_pools[StorageMode::Scalar.index()] = Some(scalar_pool);

    let mut wb2 = make_batch(tid, 0, DabBatchKind::Preview, true, false, 0, warm_dabs.len() as u32, wet_style, extent);
    wb2.stroke_id = StrokeId::transient(21);
    {
        let mut encoder = submission::CommandEncoder::new(
            &r3.device,
            &wgpu::CommandEncoderDescriptor { label: Some("wet-amount-refused-discard") },
        );
        let d = r3
            .encode_stamp_batch(&mut encoder, &wb2, &warm_dabs, true, view(extent), false)
            .unwrap();
        assert!(d.is_empty());
    }
    r3.reconcile_stamp_frame();
    let color_prev = r3.stamp.preview_pools[StorageMode::ColorHdr16.index()].as_ref().unwrap();
    assert!(
        !color_prev.has_duplicate_free_slots(),
        "discarding wet preview after color alloc + amount refusal must not double-free color slots"
    );
    assert_eq!(color_prev.free, vec![1]);
    assert_eq!(color_prev.next_fresh, 2);
}

#[test]
fn dispatch_chunks_splits_at_device_limit_and_max_slots_stays_below_65535() {
    let collect = |len: usize, limit: u32| -> Vec<std::ops::Range<usize>> {
        dispatch_chunks(len, limit).collect()
    };
    assert!(collect(0, 65_535).is_empty());
    assert_eq!(collect(10, 65_535), vec![0..10]);
    assert_eq!(collect(65_535, 65_535), vec![0..65_535]);
    assert_eq!(collect(65_536, 65_535), vec![0..65_535, 65_535..65_536]);
    assert_eq!(
        collect(131_071, 65_535),
        vec![0..65_535, 65_535..131_070, 131_070..131_071]
    );
    assert_eq!(collect(5, 2), vec![0..2, 2..4, 4..5]);

    let r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    for mode in StorageMode::ALL {
        let cap = SlotPool::max_slots_for(&r.device, mode);
        assert!(cap <= 65_520, "{mode:?} max_slots_for={cap} exceeds 65520");
        assert_eq!(cap % 16, 0, "{mode:?} max_slots_for={cap} must be whole pages");
    }
}

#[test]
fn wet_color_and_amount_in_different_block_indices_match_single_block() {
    let extent = [768, 256];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let base_img = layer_core::color::source::rgba8_source(extent, |x, _| {
        if x < 256 {
            [40, 80, 220, 255]
        } else if x < 512 {
            [220, 70, 40, 255]
        } else {
            [50, 200, 90, 255]
        }
    });
    let make_doc = || {
        let mut doc = doc_with_color(extent, sdr);
        paint_mut(&mut doc).base = Some(layer_core::authored::PaintBase::new(base_img.clone().into()));
        doc
    };
    let mut brush = wet_test_brush(
        BrushWetMix {
            dilution: 0.2,
            pull: 0.75,
            attack: 0.5,
            charge: 0.7,
            ..Default::default()
        },
        BrushAccumulation::Flow,
    );
    brush.diameter = 96.0;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let raw: Vec<Dab> = [[128.0f32, 128.0], [384.0, 128.0], [640.0, 128.0], [384.0, 128.0]]
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let mut d = make_dab(p, 56.0, [0.95, 0.85, 0.15, 1.0], 0.85, 0.95);
            d.dilution = style.wet_mix.dilution;
            d.material = [0.0, 0.7, 1.0, 0.0];
            d.contact = [0.0, 0.0, i as f32 * 0.5, 0.0];
            d
        })
        .collect();
    let dabs = layer_render::stamp_expand_wet_dabs(&style, &raw, &mut None);

    let run_one = |split_blocks: bool| -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
        let doc = make_doc();
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
        if split_blocks {
            set_block_caps(&mut r, &[(StorageMode::ColorHdr16, 16), (StorageMode::Scalar, 32)]);
        }
        submit_ready(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &dabs,
                dab_batches: &[make_batch(
                    tid,
                    1,
                    DabBatchKind::Persistent,
                    true,
                    false,
                    0,
                    dabs.len() as u32,
                    style.clone(),
                    extent,
                )],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        if split_blocks {
            let active = r.stamp.active.as_ref().unwrap();
            let color_owners = &active.page_blocks[StorageMode::ColorHdr16.index()];
            let amount_owners = &active.page_blocks[StorageMode::Scalar.index()];
            let has_different = color_owners.iter().any(|(page, &(cb, _))| {
                amount_owners.get(page).is_some_and(|&(ab, _)| cb != ab)
            });
            assert!(
                has_different,
                "expected at least one painted page with color_block != amount_block: color={color_owners:?} amount={amount_owners:?}"
            );
        }
        let live = canonical_pixels(&mut r);
        submit_settled(
            &mut r,
            FramePacket {
                dabs: &[],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let settled = canonical_pixels(&mut r);
        (live, settled)
    };

    let (l1, s1) = run_one(false);
    let (ln, sn) = run_one(true);
    assert_pixels_exact(&ln, &l1, "wet distinct color/amount block indices live");
    assert_pixels_exact(&sn, &s1, "wet distinct color/amount block indices settled");
}

#[test]
fn tiny_blocks_match_single_block_mask_stroke() {
    let extent = [512, 512];
    let sdr = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let mask_style = stamp_style(
        BrushAccumulation::Flow,
        0.8,
        BlendSpace::Linear,
        BrushBlendMode::Normal,
    );
    let dabs: Vec<Dab> = [
        [96.0, 96.0],
        [360.0, 110.0],
        [370.0, 370.0],
        [110.0, 360.0],
        [256.0, 256.0],
    ]
    .into_iter()
    .map(|p| make_dab(p, 52.0, [1.0; 4], 0.65, 0.8))
    .collect();

    let run_one = |tiny: bool| -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
        let mut doc = doc_with_color(extent, sdr);
        let mut mask = reveal_all(extent, [0, 0]);
        mask.source.default_coverage = 0.0;
        set_mask(&mut doc, mask);
        let paint_tid = target(&doc);
        let mask_tid = SourceTarget::Coverage(mask_snapshot(&doc).target);
        let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
        let fill = [make_dab([256.0, 256.0], 360.0, [0.25, 0.6, 0.9, 1.0], 1.0, 1.0)];
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &fill,
                dab_batches: &[make_batch(
                    paint_tid,
                    1,
                    DabBatchKind::Persistent,
                    true,
                    true,
                    0,
                    1,
                    stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
                    extent,
                )],
                ..packet(doc.scene(), extent)
            },
        );
        if tiny {
            set_block_caps(&mut r, &[(StorageMode::Scalar, 16)]);
        }
        submit_ready(
            &mut r,
            FramePacket {
                dabs: &dabs,
                dab_batches: &[make_batch(
                    mask_tid,
                    2,
                    DabBatchKind::Persistent,
                    true,
                    false,
                    0,
                    dabs.len() as u32,
                    mask_style.clone(),
                    extent,
                )],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        if tiny {
            assert!(
                r.stamp.pools[StorageMode::Scalar.index()]
                    .as_ref()
                    .unwrap()
                    .block_count()
                    >= 4,
                "mask stroke must span >= 4 scalar blocks"
            );
        }
        let live = canonical_pixels(&mut r);
        submit_settled(
            &mut r,
            FramePacket {
                dabs: &[],
                dab_batches: &[make_batch(
                    mask_tid,
                    2,
                    DabBatchKind::Persistent,
                    false,
                    true,
                    0,
                    0,
                    mask_style.clone(),
                    extent,
                )],
                ..packet(doc.scene(), extent)
            },
        );
        let settled = canonical_pixels(&mut r);
        assert_all_pools_idle_and_unique(&mut r, "mask tiny blocks");
        (live, settled)
    };

    let (l1, s1) = run_one(false);
    let (ln, sn) = run_one(true);
    assert_pixels_exact(&ln, &l1, "mask stroke tiny blocks live");
    assert_pixels_exact(&sn, &s1, "mask stroke tiny blocks settled");
}

fn make_two_layer_engine(
    extent: [u32; 2],
    color: DocumentColor,
) -> (
    layer_engine::CanvasEngine<WgpuRasterizer>,
    layer_engine::InputProducer<layer_engine::PenEvent>,
    layer_core::OccurrenceHandle,
    layer_core::OccurrenceHandle,
) {
    let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
    artwork.compositions.get_mut(artwork.root).unwrap().color = color;
    let (occ_a, _) = crate::test_support::add_paint(&mut artwork, "Layer A", extent);
    let (occ_b, _) = crate::test_support::add_paint(&mut artwork, "Layer B", extent);
    let doc = layer_core::Document::from_artwork(artwork).unwrap();
    let r = WgpuRasterizer::new_native_headless(color).unwrap();
    let (input, consumer) = layer_engine::input_queue(256);
    let eng = layer_engine::CanvasEngine::new(
        r,
        doc,
        consumer,
        view(extent),
        layer_engine::ViewTransform {
            revision: 1,
            surface_to_document: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        },
    )
    .unwrap();
    (eng, input, occ_a, occ_b)
}

fn push_engine_stroke(
    input: &mut layer_engine::InputProducer<layer_engine::PenEvent>,
    seq: &mut u64,
    clock: &mut u64,
    pts: &[[f32; 2]],
) {
    for (i, &p) in pts.iter().enumerate() {
        *seq += 1;
        *clock += 16_000_000;
        let phase = if i == 0 {
            layer_engine::PenPhase::Down
        } else if i + 1 == pts.len() {
            layer_engine::PenPhase::Up
        } else {
            layer_engine::PenPhase::Move
        };
        input
            .push(layer_engine::PenEvent {
                timestamp_ns: *clock,
                view_revision: 1,
                pressure: if phase == layer_engine::PenPhase::Up { 0.0 } else { 1.0 },
                ..crate::test_support::pen(*seq, phase, p, layer_engine::SampleFlags::PRIMARY)
            })
            .unwrap();
    }
}

fn drive_engine_idle(eng: &mut layer_engine::CanvasEngine<WgpuRasterizer>, clock: &mut u64) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        *clock += 16_666_667;
        eng.render_frame_at(*clock).unwrap();
        eng.backend_mut().wait_idle().unwrap();
        let r = eng.backend();
        let idle = !eng.has_pending_input()
            && !eng.has_pending_document_edits()
            && !eng.raster_backing_pending()
            && !eng.has_active_stroke()
            && r.settled()
            && r.has_presentable_frame()
            && !crate::scene::scale::tests::publication_pending(r);
        if idle {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "engine did not settle");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn packet_fitting_block_zero_asks_zero_and_draws_with_under_512kib_room() {
    let extent = [512, 512];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let seed = [make_dab([32.0, 32.0], 12.0, [0.2, 0.3, 0.8, 1.0], 1.0, 1.0)];
    let stroke_dabs = [make_dab([96.0, 96.0], 20.0, [0.85, 0.25, 0.15, 1.0], 1.0, 1.0)];

    let run = |tight: bool| -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
        let doc = doc_with_color(extent, sdr);
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &seed,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        complete(&r);
        r.stamp.reclaim_completed();
        r.stamp.pools[StorageMode::Scalar.index()] = None;
        let saved_limit = r.raster_tiers.raster.limit();
        if tight {
            let used = r.raster_tiers.raster.used();
            r.raster_tiers.raster.set_limit(used + r.stamp_finish_need(tid, None) + 256 * 1024, 0);
        }
        let batch = make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent);
        let pkt = FramePacket {
            dabs: &stroke_dabs,
            dab_batches: std::slice::from_ref(&batch),
            ..packet(doc.scene(), extent)
        };
        assert_eq!(r.plan_stamp_extra_bytes(pkt), 0);
        let before = crate::test_support::PassCounts::snapshot();
        submit_ready(&mut r, pkt).unwrap();
        let delta = crate::test_support::PassCounts::snapshot().delta(before);
        assert_eq!(delta.raster_admissions, 1, "tight={tight}: stroke start reserves one finish piece once");
        assert!(r.stamp_reservation.is_none());
        assert_eq!(r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap().first_capacity(), 64);
        let live_px = canonical_pixels(&mut r);
        if tight {
            r.raster_tiers.raster.set_limit(saved_limit, 0);
        }
        submit_settled(
            &mut r,
            FramePacket {
                dabs: &[],
                dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let settled_px = canonical_pixels(&mut r);
        (live_px, settled_px)
    };

    let (tight_live, tight_settled) = run(true);
    let (roomy_live, roomy_settled) = run(false);
    assert_pixels_exact(&tight_live, &roomy_live, "block 0 under 512 KiB headroom live matches roomy");
    assert_pixels_exact(&tight_settled, &roomy_settled, "block 0 under 512 KiB headroom settled matches roomy");

    let wide = [7680, 256];
    let wdoc = doc_with_color(wide, sdr);
    let wtid = target(&wdoc);
    let mut wr = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let warm = [make_dab([32.0, 32.0], 20.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0)];
    submit_settled(
        &mut wr,
        FramePacket {
            reset_layers: true,
            dabs: &warm,
            dab_batches: &[make_batch(wtid, 1, DabBatchKind::Persistent, true, true, 0, 1, style.clone(), wide)],
            ..packet(wdoc.scene(), wide)
        },
    );
    complete(&wr);
    wr.stamp.reclaim_completed();
    for p in 0..30u32 {
        let dab = make_dab([p as f32 * 256.0 + 32.0, 32.0], 20.0, [0.1, 0.6, 0.9, 1.0], 1.0, 1.0);
        let before = crate::test_support::PassCounts::snapshot();
        submit_ready(
            &mut wr,
            FramePacket {
                dabs: std::slice::from_ref(&dab),
                dab_batches: &[make_batch(wtid, 2, DabBatchKind::Persistent, p == 0, false, 0, 1, style.clone(), wide)],
                ..packet(wdoc.scene(), wide)
            },
        )
        .unwrap();
        let delta = crate::test_support::PassCounts::snapshot().delta(before);
        assert_eq!(delta.raster_admissions, u64::from(p == 0), "40 px stroke page {p} asks only for initial finish piece");
        assert!(wr.stamp_reservation.is_none());
    }
    submit_settled(
        &mut wr,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(wtid, 2, DabBatchKind::Persistent, false, true, 0, 0, style, wide)],
            ..packet(wdoc.scene(), wide)
        },
    );
}

#[test]
fn extra_blocks_request_exact_n_blocks_wait_while_held_and_finish_completely() {
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let wide = [1024, 256];
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let four_pages = [
        make_dab([32.0, 32.0], 12.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([288.0, 32.0], 12.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([544.0, 32.0], 12.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([800.0, 32.0], 12.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0),
    ];
    let doc = doc_with_color(wide, sdr);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    set_block_caps(&mut r, &[(StorageMode::Scalar, 16)]);
    let batch = make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 4, style.clone(), wide);
    let pkt = FramePacket {
        reset_layers: true,
        dabs: &four_pages,
        dab_batches: std::slice::from_ref(&batch),
        ..packet(doc.scene(), wide)
    };
    let block_bytes = 16 * StorageMode::Scalar.slot_bytes();
    assert_eq!(r.plan_stamp_extra_bytes(pkt), 3 * block_bytes);

    let extent = [1024, 512];
    let page_bytes = u64::from(PAGE_SIZE) * u64::from(PAGE_SIZE) * 8;
    let fill_pts = [
        [128.0, 128.0], [384.0, 128.0], [640.0, 128.0], [896.0, 128.0],
        [896.0, 384.0], [640.0, 384.0], [384.0, 384.0], [128.0, 384.0],
    ];
    let b_pts = [[128.0, 128.0], [384.0, 128.0], [640.0, 128.0], [896.0, 128.0]];

    let run = |tight: bool| -> Vec<[f32; 4]> {
        let (mut eng, mut input, occ_a, occ_b) = make_two_layer_engine(extent, sdr);
        let (mut seq, mut clock) = (0u64, 1_000_000_000u64);
        let mut fill_brush = default_brush(DefaultBrushPreset::Monoline);
        fill_brush.diameter = 260.0;
        fill_brush.grain = None;
        fill_brush.color_rgba_linear = [0.2, 0.45, 0.85, 1.0];
        eng.set_active_layer(occ_a).unwrap();
        eng.set_brush(fill_brush).unwrap();
        drive_engine_idle(&mut eng, &mut clock);
        push_engine_stroke(&mut input, &mut seq, &mut clock, &fill_pts);
        drive_engine_idle(&mut eng, &mut clock);
        let pre_b_px = canonical_pixels(eng.backend_mut());

        eng.set_active_layer(occ_b).unwrap();
        let mut stamp_b = default_brush(DefaultBrushPreset::OpaqueGouache);
        stamp_b.diameter = 140.0;
        stamp_b.grain = None;
        stamp_b.color_rgba_linear = [0.9, 0.25, 0.15, 1.0];
        eng.set_brush(stamp_b).unwrap();
        drive_engine_idle(&mut eng, &mut clock);

        eng.backend_mut().stamp.reclaim_completed();
        set_block_caps(eng.backend_mut(), &[(StorageMode::ColorHdr16, 16), (StorageMode::ColorF32, 16), (StorageMode::Scalar, 16)]);
        let rev_before = eng.document().revision;
        let refusals_before = eng.metrics().stroke_memory_refusals;
        let saved_limit = eng.backend().raster_tiers.raster.limit();
        if tight {
            let used = eng.backend().raster_tiers.raster.used();
            eng.backend().raster_tiers.raster.set_limit(used + 4 * page_bytes + 64 * 1024, 0);
        }

        push_engine_stroke(&mut input, &mut seq, &mut clock, &b_pts);
        drive_engine_idle(&mut eng, &mut clock);

        assert_eq!(eng.metrics().stroke_memory_refusals - refusals_before, 0, "tight={tight}: stroke B must finish without refusal");
        assert_eq!(eng.document().revision - rev_before, 1, "tight={tight}: stroke B must commit in one undo step");
        let after_b_px = canonical_pixels(eng.backend_mut());
        if tight {
            eng.backend().raster_tiers.raster.set_limit(saved_limit, 0);
        }
        eng.undo().unwrap();
        drive_engine_idle(&mut eng, &mut clock);
        assert_pixels_exact(&canonical_pixels(eng.backend_mut()), &pre_b_px, "undo after B restores pre-B pixels");
        after_b_px
    };

    assert_pixels_exact(&run(true), &run(false), "tight tier extra blocks match roomy");
}

#[test]
fn reduced_stroke_second_batch_then_promotion_matches_single_block() {
    let extent = [1024, 512];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let f1 = [
        make_dab([180.0, 256.0], 128.0, [0.85, 0.2, 0.15, 1.0], 0.025, 0.5),
    ];
    let f2 = [
        make_dab([840.0, 256.0], 128.0, [0.85, 0.2, 0.15, 1.0], 0.025, 0.5),
    ];
    let f3 = [
        make_dab([512.0, 256.0], 128.0, [0.15, 0.75, 0.85, 1.0], 0.025, 0.5),
    ];

    let make_style = |tip_id: AssetId| {
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.tip = BrushTip::Mask(tip_id);
        style
    };

    let run = |tiny: bool, combined: bool| -> Vec<[f32; 4]> {
        let doc = doc_with_color(extent, sdr);
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
        let (tip_id, _) = prepare_smooth_tip_and_grain(&mut r);
        let style = make_style(tip_id);
        if tiny {
            set_block_caps(&mut r, &[
                (StorageMode::ReducedSingle, 16),
                (StorageMode::Scalar, 16),
                (StorageMode::ColorSdr, 16),
            ]);
        }
        if combined {
            let all: Vec<Dab> = f1.iter().chain(&f2).chain(&f3).copied().collect();
            let batches = [
                make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, f1.len() as u32, style.clone(), extent),
                make_batch(tid, 1, DabBatchKind::Persistent, false, false, f1.len() as u32, f2.len() as u32, style.clone(), extent),
                make_batch(tid, 1, DabBatchKind::Persistent, false, true, (f1.len() + f2.len()) as u32, f3.len() as u32, style.clone(), extent),
            ];
            let pkt = FramePacket { reset_layers: true, dabs: &all, dab_batches: &batches, ..packet(doc.scene(), extent) };
            if tiny {
                let red_b = 16 * StorageMode::ReducedSingle.slot_bytes();
                let sc_b = 16 * StorageMode::Scalar.slot_bytes();
                let col_b = 16 * StorageMode::ColorSdr.slot_bytes();
                let req = r.plan_stamp_extra_bytes(pkt);
                assert!(req >= 3 * red_b + 3 * sc_b + 3 * col_b, "expected extra blocks for reduced+scalar+3 color, got {req}");
                assert_eq!(req, 7 * red_b + 7 * sc_b + 3 * col_b, "must charge only the 4 destination color pages");
            }
            submit_settled(&mut r, pkt);
        } else {
            submit_ready(
                &mut r,
                FramePacket {
                    reset_layers: true,
                    dabs: &f1,
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, f1.len() as u32, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::ReducedSingle);
            let blocks_after_f1 = r.stamp.pools[StorageMode::ReducedSingle.index()].as_ref().unwrap().block_count();
            submit_ready(
                &mut r,
                FramePacket {
                    dabs: &f2,
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, f2.len() as u32, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::ReducedSingle);
            if tiny {
                assert!(r.stamp.pools[StorageMode::ReducedSingle.index()].as_ref().unwrap().block_count() > blocks_after_f1);
            }
            submit_ready(
                &mut r,
                FramePacket {
                    dabs: &f3,
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, f3.len() as u32, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            {
                let active = r.stamp.active.as_ref().unwrap();
                let color_pages: BTreeSet<[u32; 2]> = active.page_blocks[StorageMode::ColorSdr.index()].keys().copied().collect();
                assert_eq!(color_pages, BTreeSet::from([[1, 0], [2, 0], [1, 1], [2, 1]]));
                for p in [[0, 0], [0, 1], [3, 0], [3, 1]] {
                    assert_eq!(active.page_primary_mode(p), Some(StorageMode::ReducedSingle));
                }
            }
            submit_settled(
                &mut r,
                FramePacket {
                    dabs: &[],
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
                    ..packet(doc.scene(), extent)
                },
            );
        }
        assert!(r.take_refused_stroke().is_none());
        canonical_pixels(&mut r)
    };

    let reference = run(false, false);
    assert_pixels_exact(&run(true, false), &reference, "reduced multi-frame tiny blocks");
    assert_pixels_exact(&run(true, true), &reference, "reduced combined packet tiny blocks");
}

#[test]
fn cancel_and_undo_while_waiting_release_stamp_reservation() {
    let extent = [1024, 256];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    set_block_caps(&mut r, &[(StorageMode::Scalar, 16)]);
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let dabs = [
        make_dab([32.0, 32.0], 12.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([288.0, 32.0], 12.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([544.0, 32.0], 12.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0),
    ];
    let batch = make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 3, style, extent);
    let pkt = FramePacket {
        reset_layers: true,
        dabs: &dabs,
        dab_batches: std::slice::from_ref(&batch),
        ..packet(doc.scene(), extent)
    };
    let expected = 2 * 16 * StorageMode::Scalar.slot_bytes() + r.stamp_finish_need(tid, None);
    assert!(r.reserve_stamp(pkt, &[]));
    assert!(r.stamp_reservation.is_some());
    assert_eq!(r.raster_tiers.admitted.used(), expected);

    r.cancel_active_stamp(tid, StrokeId(1));
    assert!(r.stamp_reservation.is_none());
    assert_eq!(r.raster_tiers.admitted.used(), 0);

    assert!(r.reserve_stamp(pkt, &[]));
    assert_eq!(r.raster_tiers.admitted.used(), expected);
    let undo_pkt = FramePacket { dabs: &[], dab_batches: &[], ..packet(doc.scene(), extent) };
    let _ = r.submission_turn(undo_pkt, None);
    assert!(r.stamp_reservation.is_none());
    assert_eq!(r.raster_tiers.admitted.used(), 0);
}

#[test]
fn stamp_need_larger_than_budget_refuses_once_without_waiting() {
    let extent = [1024, 512];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let (mut eng, mut input, occ_a, _) = make_two_layer_engine(extent, sdr);
    let (mut seq, mut clock) = (0u64, 1_000_000_000u64);
    let mut brush = default_brush(DefaultBrushPreset::OpaqueGouache);
    brush.diameter = 140.0;
    brush.grain = None;
    brush.color_rgba_linear = [0.9, 0.2, 0.15, 1.0];
    eng.set_active_layer(occ_a).unwrap();
    eng.set_brush(brush).unwrap();
    drive_engine_idle(&mut eng, &mut clock);

    set_block_caps(eng.backend_mut(), &[(StorageMode::ColorHdr16, 16), (StorageMode::Scalar, 16)]);
    let used = eng.backend().raster_tiers.raster.used();
    eng.backend().raster_tiers.raster.set_limit(used + 32 * 1024, 0);
    let rev_before = eng.document().revision;
    let refusals_before = eng.metrics().stroke_memory_refusals;
    push_engine_stroke(&mut input, &mut seq, &mut clock, &[[128.0, 128.0], [384.0, 128.0], [640.0, 128.0]]);
    drive_engine_idle(&mut eng, &mut clock);
    assert_eq!(eng.metrics().stroke_memory_refusals - refusals_before, 1, "oversized stamp need must refuse exactly once");
    assert_eq!(eng.document().revision, rev_before, "refused whole stroke must not commit");
    assert!(!eng.has_pending_input() && !eng.has_active_stroke());
}

#[test]
fn mixed_resident_pages_and_child_only_reservation_resolve_plan_and_retire_by_page() {
    let extent = [1024, 256];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    set_block_caps(&mut r, &[
        (StorageMode::ReducedSingle, 16),
        (StorageMode::Scalar, 32),
        (StorageMode::ColorSdr, 16),
    ]);
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
        style: stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
        join: layer_core::SecondBrushJoin::Normal,
        strength: 1.0,
    }));

    let red = make_dab([32.0, 32.0], 20.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0);
    let child = make_dab([544.0, 32.0], 20.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0).as_second_tip();
    let init_dabs = [red, child];
    let init_batch = make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent);
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &init_dabs,
            dab_batches: std::slice::from_ref(&init_batch),
            ..packet(doc.scene(), extent)
        },
    ).unwrap();
    let mut enc = r.preview_encoder("construct-mixed-page");
    let color_slots = r.alloc_stamp_slots(&mut enc, StorageMode::ColorSdr, &[[4, 0]], 16).unwrap();
    enc.submit(&r.queue);
    {
        let active = r.stamp.active.as_mut().unwrap();
        active.storage = StorageMode::ColorSdr;
        active.mixed_primaries = true;
        active.committed_slots.insert([4, 0], color_slots[0]);
        active.committed_pages.insert([1, 0]);
        active.committed_page_names.insert([1, 0], ContentName::fresh());
    }

    {
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!(active.page_primary_mode([0, 0]), Some(StorageMode::Scalar));
        assert_eq!(active.page_primary_mode([1, 0]), Some(StorageMode::ColorSdr));
        assert_eq!(active.page_primary_mode([2, 0]), None);
        assert_eq!(active.resolve_page_mode([0, 0], false), StorageMode::Scalar);
        assert_eq!(active.resolve_page_mode([1, 0], false), StorageMode::ColorSdr);
        assert_eq!(active.resolve_page_mode([2, 0], false), StorageMode::Scalar);
        assert!(active.mixed_primaries);
    }

    let out_tex = r.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mixed-page-resolve-out"),
        size: wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let out_view = out_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let transfer = crate::native_tiles::NativeTransfer::new(&r.device, sdr.space).unwrap();
    for (page, expected_mode) in [([0, 0], StorageMode::Scalar), ([1, 0], StorageMode::ColorSdr), ([2, 0], StorageMode::Scalar)] {
        let job0 = r.stamp.prepare_resolve_job(
            &out_view, &transfer, false, sdr, tid, page, None, &out_view, 0, false, ResolveRegion::full_page(),
        ).unwrap();
        assert_eq!(job0.storage, expected_mode);
        assert!(job0.second);
        let l3 = ResolveRegion { size: [32, 32], reduce_shift: 3, ..ResolveRegion::full_page() };
        let job3 = r.stamp.prepare_resolve_job(
            &out_view, &transfer, false, sdr, tid, page, None, &out_view, 0, false, l3,
        ).unwrap();
        assert_eq!(job3.storage, expected_mode);
        assert!(job3.is_reduce_box());
    }

    let blue_revisit = [make_dab([32.0, 32.0], 20.0, [0.1, 0.2, 0.9, 1.0], 1.0, 1.0)];
    let revisit_batch = make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent);
    let revisit_pkt = FramePacket {
        dabs: &blue_revisit,
        dab_batches: std::slice::from_ref(&revisit_batch),
        ..packet(doc.scene(), extent)
    };
    let reqs = r.stamp.packet_requirements(&r.device, &revisit_pkt, sdr.space, sdr.depth, false, None, accum_variants);
    assert!(reqs.modes[StorageMode::Scalar.index()]);
    assert!(reqs.modes[StorageMode::ColorSdr.index()]);
    assert!(reqs.promote, "equal-rank revisit onto lower-ranked resident page requests promote");
    assert!(reqs.second_plain[0][0] && reqs.second_plain[1][0], "second resolve warmed for both Scalar and ColorSdr");

    let extra = r.plan_stamp_extra_bytes(revisit_pkt);
    assert_eq!(extra, 16 * StorageMode::ColorSdr.slot_bytes(), "mixed active takes detailed path and charges ColorSdr page");

    let active = r.stamp.active.take().unwrap();
    r.stamp.retire_stroke(active, None);
    r.stamp.force_reclaim_all();
    assert_eq!(r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap().reserved_slots(), 0);
    assert_eq!(r.stamp.pools[StorageMode::ColorSdr.index()].as_ref().unwrap().reserved_slots(), 0);

    let wide = [2560u32, 256];
    let wide_doc = doc_with_color(wide, sdr);
    let wide_tid = target(&wide_doc);
    let mut rw = WgpuRasterizer::new_native_headless(sdr).unwrap();
    set_block_caps(&mut rw, &[(StorageMode::Scalar, 320), (StorageMode::ColorF32, 16)]);
    let red_rgb = [0.9, 0.1, 0.1, 1.0];
    let blue_rgb = [0.1, 0.2, 0.9, 1.0];
    let mut sym_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    sym_style.stroke_color = Some([red_rgb[0], red_rgb[1], red_rgb[2]]);
    sym_style.symmetry = Some(layer_render::DabSymmetry {
        guide: Symmetry { center: Point { x: 1280.0, y: 128.0 }, axis: Point { x: 0.0, y: -1.0 }, mode: SymmetryMode::Mirror, sections: 2 },
        placed: true,
    });
    sym_style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
        style: stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
        join: SecondBrushJoin::Normal,
        strength: 1.0,
    }));
    let mut ten_pages = Vec::new();
    for px in 0..10u32 {
        let pos = [px as f32 * 256.0 + 32.0, 32.0];
        ten_pages.push(make_dab(pos, 14.0, red_rgb, 1.0, 1.0));
        ten_pages.push(make_dab(pos, 14.0, red_rgb, 1.0, 1.0).as_second_tip());
    }
    let b_ten = make_batch(wide_tid, 10, DabBatchKind::Persistent, true, false, 0, ten_pages.len() as u32, sym_style.clone(), wide);
    submit_ready(&mut rw, FramePacket { reset_layers: true, dabs: &ten_pages, dab_batches: &[b_ten], ..packet(wide_doc.scene(), wide) }).unwrap();
    {
        let a = rw.stamp.active.as_ref().unwrap();
        assert_eq!(a.storage, StorageMode::Scalar);
        assert!(!a.mixed_primaries);
        assert!(a.second_pigment.is_none());
        assert_eq!(rw.stamp.pools[StorageMode::ColorF32.index()].as_ref().unwrap().block_count(), 0);
        assert_eq!(rw.stamp.pools[StorageMode::ColorF32.index()].as_ref().unwrap().reserved_slots(), 0);
    }

    let mut off_blue_0 = make_dab([-200.0, 32.0], 14.0, blue_rgb, 1.0, 1.0).as_second_tip();
    off_blue_0.live = off_blue_0.live.with_base_colors(Some([blue_rgb, blue_rgb]));
    let mut off_blue_1 = make_dab([2760.0, 32.0], 14.0, blue_rgb, 1.0, 1.0).as_second_tip();
    off_blue_1.live = off_blue_1.live.with_base_colors(Some([blue_rgb, blue_rgb]));
    let mut same_red_diff_size = make_dab([32.0, 96.0], 14.0, red_rgb, 1.0, 1.0).as_second_tip();
    same_red_diff_size.live = same_red_diff_size.live.with_base_colors(Some([red_rgb, blue_rgb]));
    same_red_diff_size.live.size_scale = 1.5;
    let off_dabs = [off_blue_0, off_blue_1, same_red_diff_size, make_dab([2528.0, 96.0], 14.0, red_rgb, 1.0, 1.0).as_second_tip()];
    let b_off = make_batch(wide_tid, 10, DabBatchKind::Persistent, false, false, 0, off_dabs.len() as u32, sym_style.clone(), wide);
    let pkt_off = FramePacket { dabs: &off_dabs, dab_batches: &[b_off], ..packet(wide_doc.scene(), wide) };
    assert_eq!(rw.plan_stamp_extra_bytes(pkt_off), 0);
    submit_ready(&mut rw, pkt_off).unwrap();
    assert!(rw.stamp.active.as_ref().unwrap().second_pigment.is_none());
    assert_eq!(rw.stamp.pools[StorageMode::ColorF32.index()].as_ref().unwrap().block_count(), 0);

    let mut mirror_p10_blue = make_dab([2528.0, 32.0], 14.0, blue_rgb, 1.0, 1.0).as_second_tip();
    mirror_p10_blue.live = mirror_p10_blue.live.with_base_colors(Some([blue_rgb, blue_rgb]));
    let mirror_only = [off_blue_0, mirror_p10_blue];
    let b_mir = make_batch(wide_tid, 10, DabBatchKind::Persistent, false, false, 0, 2, sym_style.clone(), wide);
    let pkt_mir = FramePacket { dabs: &mirror_only, dab_batches: &[b_mir], ..packet(wide_doc.scene(), wide) };
    assert_eq!(rw.plan_stamp_extra_bytes(pkt_mir), 0);
    submit_ready(&mut rw, pkt_mir).unwrap();
    {
        let a = rw.stamp.active.as_ref().unwrap();
        assert_eq!(a.storage, StorageMode::Scalar);
        assert!(!a.mixed_primaries);
        for px in 0..10u32 { assert_eq!(a.page_primary_mode([px, 0]), Some(StorageMode::Scalar)); }
        let sp = a.second_pigment.as_ref().expect("one mirror pigment slot");
        assert_eq!(sp.committed.len(), 1);
        assert!(sp.committed.contains_key(&[39, 0]));
        assert_eq!(sp.page_blocks.len(), 1);
        assert!(sp.page_blocks.contains_key(&[9, 0]));
        assert!(a.page_blocks[StorageMode::ColorF32.index()].is_empty());
        assert_eq!(rw.stamp.pools[StorageMode::ColorF32.index()].as_ref().unwrap().reserved_slots(), 16);
    }

    let mut return_red_new_slot = make_dab([2208.0, 32.0], 14.0, red_rgb, 1.0, 1.0).as_second_tip();
    return_red_new_slot.live = return_red_new_slot.live.with_base_colors(Some([red_rgb, red_rgb]));
    let mut return_red_p10 = make_dab([2464.0, 32.0], 14.0, red_rgb, 1.0, 1.0).as_second_tip();
    return_red_p10.live = return_red_p10.live.with_base_colors(Some([red_rgb, red_rgb]));
    let mut revisit_blue = make_dab([2528.0, 32.0], 14.0, blue_rgb, 1.0, 1.0).as_second_tip();
    revisit_blue.live = revisit_blue.live.with_base_colors(Some([blue_rgb, blue_rgb]));
    let mut second_blue_p9 = make_dab([2272.0, 32.0], 14.0, blue_rgb, 1.0, 1.0).as_second_tip();
    second_blue_p9.live = second_blue_p9.live.with_base_colors(Some([blue_rgb, blue_rgb]));
    let ret_dabs = [return_red_new_slot, return_red_p10, off_blue_0, revisit_blue];
    let b_ret = make_batch(wide_tid, 10, DabBatchKind::Persistent, false, false, 0, ret_dabs.len() as u32, sym_style.clone(), wide);
    let pkt_ret = FramePacket { dabs: &ret_dabs, dab_batches: &[b_ret], ..packet(wide_doc.scene(), wide) };
    assert_eq!(rw.plan_stamp_extra_bytes(pkt_ret), 0);
    submit_ready(&mut rw, pkt_ret).unwrap();
    {
        let sp = rw.stamp.active.as_ref().unwrap().second_pigment.as_ref().unwrap();
        assert_eq!(sp.committed.len(), 1, "return to red adds zero pigment slots");
        assert!(sp.committed.contains_key(&[39, 0]));
        assert_eq!(sp.page_blocks.len(), 1);
    }

    let p9_blue_dabs = [off_blue_0, second_blue_p9];
    let b_p9 = make_batch(wide_tid, 10, DabBatchKind::Persistent, false, false, 0, 2, sym_style, wide);
    let pkt_p9 = FramePacket { dabs: &p9_blue_dabs, dab_batches: &[b_p9], ..packet(wide_doc.scene(), wide) };
    assert_eq!(rw.plan_stamp_extra_bytes(pkt_p9), 16 * StorageMode::ColorF32.slot_bytes());
    submit_ready(&mut rw, pkt_p9).unwrap();
    {
        let sp = rw.stamp.active.as_ref().unwrap().second_pigment.as_ref().unwrap();
        assert_eq!(sp.committed.len(), 2);
        assert!(sp.committed.contains_key(&[39, 0]) && sp.committed.contains_key(&[35, 0]));
        assert!(!sp.committed.contains_key(&[34, 0]) && !sp.committed.contains_key(&[38, 0]));
        assert_eq!(sp.page_blocks.len(), 2);
    }

    let active = rw.stamp.active.take().unwrap();
    rw.stamp.retire_stroke(active, None);
    assert_all_pools_idle_and_unique(&mut rw, "10-page mirror second_pigment retire");
}

#[test]
fn uniform_single_mode_strokes_stay_on_single_mode_path_with_and_without_child() {
    let extent = [2048, 2048];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();

    for (grid, with_child, include_blue) in [(1u32, false, false), (8, false, false), (8, true, false), (8, true, true)] {
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        if with_child {
            style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
                style: stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
                join: layer_core::SecondBrushJoin::Normal,
                strength: 1.0,
            }));
        }
        let mut dabs = Vec::new();
        for py in 0..grid {
            for px in 0..grid {
                let pos = [px as f32 * 256.0 + 224.0, py as f32 * 256.0 + 224.0];
                let color = if include_blue && px == 0 && py == 0 { [0.1, 0.2, 0.9, 1.0] } else { [0.9, 0.1, 0.1, 1.0] };
                dabs.push(make_dab(pos, 20.0, color, 1.0, 1.0));
                if with_child { dabs.push(make_dab(pos, 20.0, [1.0; 4], 1.0, 1.0).as_second_tip()); }
            }
        }
        let b1 = make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style.clone(), extent);
        submit_ready(&mut r, FramePacket { reset_layers: true, dabs: &dabs, dab_batches: std::slice::from_ref(&b1), ..packet(doc.scene(), extent) }).unwrap();

        let expected = if include_blue { StorageMode::ColorSdr } else { StorageMode::Scalar };
        {
            let active = r.stamp.active.as_ref().unwrap();
            assert!(!active.mixed_primaries);
            assert_eq!(active.storage, expected);
            assert_eq!(active.resolve_page_mode([0, 0], false), expected);
        }

        let mut next = vec![make_dab([224.0, 224.0], 20.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0)];
        if with_child { next.push(make_dab([224.0, 224.0], 20.0, [1.0; 4], 1.0, 1.0).as_second_tip()); }
        let b2 = make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, next.len() as u32, style, extent);
        let pkt2 = FramePacket { dabs: &next, dab_batches: std::slice::from_ref(&b2), ..packet(doc.scene(), extent) };
        let reqs = r.stamp.packet_requirements(&r.device, &pkt2, sdr.space, sdr.depth, false, None, accum_variants);
        assert!(reqs.modes[expected.index()]);
        assert_eq!(reqs.modes[StorageMode::Scalar.index()], expected == StorageMode::Scalar);
        assert_eq!(reqs.modes[StorageMode::ColorSdr.index()], expected == StorageMode::ColorSdr);
        assert!(!reqs.promote && !reqs.promote_reduced);
        if with_child {
            assert_eq!(reqs.second_plain[0][0], expected == StorageMode::Scalar);
            assert_eq!(reqs.second_plain[1][0], expected == StorageMode::ColorSdr);
        } else {
            assert!(reqs.second_plain.iter().all(|row| !row[0] && !row[1]));
        }

        let active = r.stamp.active.take().unwrap();
        r.stamp.retire_stroke(active, None);
        r.stamp.force_reclaim_all();
    }
}

#[test]
fn partial_dry_color_probe_p3_hdr_grain_second_touch_and_lifecycle() {
    let extent = [512, 256];
    let max_premul_code_diff = |a: &[[f32; 4]], b: &[[f32; 4]], x0: u32, x1: u32| -> f32 {
        let mut worst = 0.0f32;
        for y in 0..extent[1] {
            for x in x0..x1 {
                let idx = (y * extent[0] + x) as usize;
                for c in 0..4 {
                    worst = worst.max((a[idx][c] - b[idx][c]).abs() * 255.0);
                }
            }
        }
        worst
    };
    let assert_rect_exact = |a: &[[f32; 4]], b: &[[f32; 4]], x0: u32, x1: u32, label: &str| {
        for y in 0..extent[1] {
            for x in x0..x1 {
                let idx = (y * extent[0] + x) as usize;
                assert_eq!(a[idx].map(f32::to_bits), b[idx].map(f32::to_bits), "{label} at ({x},{y})");
            }
        }
    };

    for (label, color, with_grain, hdr_step) in [
        ("srgb_u8", DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 }, false, false),
        ("p3_u8", DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::U8 }, false, false),
        ("hdr_f16", DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F16 }, false, true),
        ("srgb_grain", DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 }, true, false),
    ] {
        let doc = doc_with_color(extent, color);
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        if with_grain {
            let (_, grain_id) = prepare_smooth_tip_and_grain(&mut r);
            style.grain = Some(BrushGrain {
                depth: 0.7,
                texture: Some(grain_id),
                placement: GrainPlacement::CanvasFixed,
                mode: GrainBlendMode::Multiply,
                scale: 1.0,
                ..BrushGrain::paper(0.7)
            });
        }
        let mut faint = Vec::new();
        for i in 0..56u32 {
            let mut d = make_dab([48.0 + (i % 7) as f32 * 4.0, 48.0 + (i / 7) as f32 * 4.0], 10.0, [0.9, 0.12, 0.08, 1.0], 0.025, 0.5);
            if with_grain { d.material[0] = 0.7; }
            faint.push(d);
        }
        let mut right = make_dab([320.0, 64.0], 18.0, [0.9, 0.12, 0.08, 1.0], 0.4, 0.5);
        if with_grain { right.material[0] = 0.7; }
        faint.push(right);

        submit_ready(&mut r, FramePacket {
            reset_layers: true,
            dabs: &faint,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, faint.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::Scalar, "{label}");
        let before = canonical_pixels(&mut r);

        let mut blue = make_dab([200.0, 200.0], 14.0, [0.1, 0.25, 0.9, 1.0], 0.7, 0.7);
        if with_grain { blue.material[0] = 0.7; }
        submit_ready(&mut r, FramePacket {
            dabs: &[blue],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        {
            let active = r.stamp.active.as_ref().unwrap();
            assert_eq!(active.storage, StorageMode::ColorSdr, "{label}");
            assert!(active.mixed_primaries, "{label}");
            assert_eq!(active.page_primary_mode([0, 0]), Some(StorageMode::ColorSdr), "{label}");
            assert_eq!(active.page_primary_mode([1, 0]), Some(StorageMode::Scalar), "{label}");
        }
        let after_sdr = canonical_pixels(&mut r);
        assert!(max_premul_code_diff(&after_sdr, &before, 0, 160) <= 1.0 + 1e-4, "{label}: old marks on converted page");
        assert_rect_exact(&after_sdr, &before, 256, 512, &format!("{label}: untouched page exact"));

        let mut prev_dab = make_dab([196.0, 196.0], 10.0, [0.1, 0.8, 0.2, 1.0], 0.5, 0.5);
        if with_grain { prev_dab.material[0] = 0.7; }
        submit_ready(&mut r, FramePacket {
            dabs: &[prev_dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        submit_ready(&mut r, FramePacket { composite_all: true, ..packet(doc.scene(), extent) }).unwrap();
        assert_pixels_exact(&canonical_pixels(&mut r), &after_sdr, &format!("{label}: cancel preview + force redraw"));

        let mut second_touch = make_dab([224.0, 224.0], 12.0, if hdr_step { [0.1, 0.2, 1.35, 1.0] } else { [0.2, 0.8, 0.15, 1.0] }, 0.7, 0.7);
        if with_grain { second_touch.material[0] = 0.7; }
        submit_ready(&mut r, FramePacket {
            dabs: &[second_touch],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        let expected_mode = if hdr_step { StorageMode::ColorHdr16 } else { StorageMode::ColorSdr };
        assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([0, 0]), Some(expected_mode), "{label}");
        assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([1, 0]), Some(StorageMode::Scalar), "{label}");
        let live_final = canonical_pixels(&mut r);
        assert!(max_premul_code_diff(&live_final, &before, 0, 160) <= 1.0 + 1e-4, "{label}: old marks after second touch / HDR");
        if !hdr_step {
            assert_rect_exact(&live_final, &after_sdr, 0, 160, &format!("{label}: second SDR touch adds zero drift"));
        }
        assert_rect_exact(&live_final, &before, 256, 512, &format!("{label}: untouched page exact after second touch"));

        submit_settled(&mut r, FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        });
        let settled_final = canonical_pixels(&mut r);
        assert_pixels_exact(&settled_final, &live_final, &format!("{label}: live vs settled"));

        let doc2 = doc_with_color(extent, color);
        let tid2 = target(&doc2);
        let mut r2 = WgpuRasterizer::new_native_headless(color).unwrap();
        if with_grain { let _ = prepare_smooth_tip_and_grain(&mut r2); }
        let mut replay_dabs = faint.clone();
        let n1 = replay_dabs.len() as u32;
        replay_dabs.push(blue);
        replay_dabs.push(second_touch);
        submit_settled(&mut r2, FramePacket {
            reset_layers: true,
            dabs: &replay_dabs,
            dab_batches: &[
                make_batch(tid2, 1, DabBatchKind::Persistent, true, false, 0, n1, style.clone(), extent),
                make_batch(tid2, 1, DabBatchKind::Persistent, false, false, n1, 1, style.clone(), extent),
                make_batch(tid2, 1, DabBatchKind::Persistent, false, true, n1 + 1, 1, style, extent),
            ],
            ..packet(doc2.scene(), extent)
        });
        assert_pixels_exact(&canonical_pixels(&mut r2), &settled_final, &format!("{label}: replayed exact"));
    }

    let mut doc = paint_document(extent, "partial-dry-undo-redo-reopen");
    let occ = occurrence_id(&doc);
    let sel = doc.select_occurrence_edit(occ).unwrap();
    doc.apply(sel).unwrap();
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 24.0;
    brush.grain = None;
    brush.wet_mix = BrushWetMix::default();
    brush.color_rgba_linear = [0.9, 0.12, 0.08, 1.0];
    let (mut input, mut eng) = engine(doc, brush, extent, false);
    let pre_px = canonical_pixels(eng.backend_mut());
    let mut clock = 1_000_000_000u64;
    let mut seq = 1u64;
    push_engine_stroke(&mut input, &mut seq, &mut clock, &[[48.0, 48.0], [320.0, 48.0]]);
    drive_engine_idle(&mut eng, &mut clock);
    let painted_px = canonical_pixels(eng.backend_mut());
    assert!(eng.undo().unwrap());
    drive_engine_idle(&mut eng, &mut clock);
    assert_pixels_exact(&canonical_pixels(eng.backend_mut()), &pre_px, "undo restores blank");
    assert!(eng.redo().unwrap());
    drive_engine_idle(&mut eng, &mut clock);
    assert_pixels_exact(&canonical_pixels(eng.backend_mut()), &painted_px, "redo restores stroke");
    let d = eng.document();
    let capture = d.artwork.capture(layer_core::authored::CaptureCheckpoint {
        document: d.artwork.id, owner: d.owner, session_generation: 0,
        artwork_generation: d.revision, working_generation: d.working.generation, edit_checkpoint: 0,
    }).unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let prepared = layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancel).unwrap();
    let mut bytes = Vec::new();
    prepared.write(&mut bytes, &cancel).unwrap();
    let chunks = bytes.chunks(layer_core::package::MAX_RANGE_BYTES).map(Arc::<[u8]>::from).collect();
    let src = layer_core::package::ImmutableBacking::new(Arc::new(layer_core::package::transport::ChunkedBytes::new(chunks).unwrap())).unwrap();
    let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } =
        layer_core::package::codec::open(src, Default::default(), &cancel).unwrap()
    else { panic!("expected editable package on reopen"); };
    let reopened = Document::from_artwork(artwork).unwrap();
    let mut r_open = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    submit_settled(&mut r_open, FramePacket { reset_layers: true, composite_all: true, ..packet(reopened.scene(), extent) });
    assert_pixels_exact(&canonical_pixels(&mut r_open), &painted_px, "reopened package matches settled");
}

#[test]
fn partial_dry_grid_revisits_new_page_resumed_run_and_chunk_limit() {
    let extent = [1024, 512];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);

    let mut grid = Vec::new();
    for page in [[0u32, 0], [1, 0], [2, 0], [0, 1]] {
        for sy in 0..4u32 {
            for sx in 0..4u32 {
                let pos = [(page[0] * 4 + sx) as f32 * 64.0 + 32.0, (page[1] * 4 + sy) as f32 * 64.0 + 32.0];
                grid.push(make_dab(pos, 10.0, [0.9, 0.1, 0.1, 1.0], 0.5, 0.5));
            }
        }
    }
    submit_ready(&mut r, FramePacket {
        reset_layers: true,
        dabs: &grid,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, grid.len() as u32, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::Scalar);
    assert_eq!(r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap().active_slots(), 64);

    let blue0 = [make_dab([32.0, 32.0], 10.0, [0.1, 0.2, 0.9, 1.0], 0.5, 0.5)];
    submit_ready(&mut r, FramePacket {
        dabs: &blue0,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    r.stamp.reclaim_completed();
    assert_eq!(r.stamp.pools[StorageMode::ColorSdr.index()].as_ref().unwrap().active_slots(), 16);
    assert_eq!(r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap().active_slots(), 48);
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([0, 0]), Some(StorageMode::ColorSdr));
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([1, 0]), Some(StorageMode::Scalar));

    let fresh_page = [make_dab([800.0, 32.0], 10.0, [0.1, 0.2, 0.9, 1.0], 0.5, 0.5)];
    submit_ready(&mut r, FramePacket {
        dabs: &fresh_page,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    r.stamp.reclaim_completed();
    assert_eq!(r.stamp.pools[StorageMode::ColorSdr.index()].as_ref().unwrap().active_slots(), 17);
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([3, 0]), Some(StorageMode::ColorSdr));
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([1, 0]), Some(StorageMode::Scalar));

    let revisit1 = [make_dab([288.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 0.5, 0.5)];
    submit_ready(&mut r, FramePacket {
        dabs: &revisit1,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    r.stamp.reclaim_completed();
    assert_eq!(r.stamp.pools[StorageMode::ColorSdr.index()].as_ref().unwrap().active_slots(), 33);
    assert_eq!(r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap().active_slots(), 32);
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([1, 0]), Some(StorageMode::ColorSdr));
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([2, 0]), Some(StorageMode::Scalar));
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([0, 1]), Some(StorageMode::Scalar));

    let base_limit = max_dry_dabs(&style, &revisit1, 0);
    let mut resumed = make_dab([640.0, 128.0], 60.0, [0.1, 0.8, 0.2, 1.0], 0.5, 0.5);
    resumed.live.run_start = true;
    resumed.live.size_scale = 6.0;
    let grown_limit = max_dry_dabs(&style, &[resumed], 0);
    assert!(grown_limit < base_limit, "grown resumed slice lowers max_dry_dabs: {grown_limit} < {base_limit}");
    submit_ready(&mut r, FramePacket {
        dabs: &[resumed],
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    {
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!(active.page_primary_mode([2, 0]), Some(StorageMode::ColorSdr));
        assert_eq!(active.page_primary_mode([0, 1]), Some(StorageMode::Scalar));
    }

    let unit_slice = [make_dab([800.0, 32.0], 10.0, [0.1, 0.2, 0.9, 1.0], 0.5, 0.5)];
    assert_eq!(max_dry_dabs(&style, &unit_slice, 0), base_limit, "all-ones slice restores main chunk limit");
    submit_ready(&mut r, FramePacket {
        dabs: &unit_slice,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([0, 0]), Some(StorageMode::ColorSdr));
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([0, 1]), Some(StorageMode::Scalar));

    let doc_pkt = doc_with_color(extent, sdr);
    let tid_pkt = target(&doc_pkt);
    let mut r_pkt = WgpuRasterizer::new_native_headless(sdr).unwrap();
    set_block_caps(&mut r_pkt, &[(StorageMode::Scalar, 16), (StorageMode::ColorSdr, 16)]);
    let seed = [
        make_dab([32.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
        make_dab([288.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
    ];
    submit_ready(&mut r_pkt, FramePacket {
        reset_layers: true,
        dabs: &seed,
        dab_batches: &[make_batch(tid_pkt, 1, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)],
        ..packet(doc_pkt.scene(), extent)
    }).unwrap();
    let rise_and_revisit = [
        make_dab([544.0, 32.0], 10.0, [0.1, 0.2, 0.9, 1.0], 1.0, 1.0),
        make_dab([32.0, 32.0], 10.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
    ];
    let batches = [
        make_batch(tid_pkt, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent),
        make_batch(tid_pkt, 1, DabBatchKind::Persistent, false, false, 1, 1, style.clone(), extent),
    ];
    let pkt = FramePacket { dabs: &rise_and_revisit, dab_batches: &batches, ..packet(doc_pkt.scene(), extent) };
    let reqs = r_pkt.stamp.packet_requirements(&r_pkt.device, &pkt, sdr.space, sdr.depth, false, None, accum_variants);
    assert!(reqs.promote && reqs.modes[StorageMode::Scalar.index()] && reqs.modes[StorageMode::ColorSdr.index()]);
    assert_eq!(r_pkt.plan_stamp_extra_bytes(pkt), 16 * StorageMode::ColorSdr.slot_bytes());
    submit_ready(&mut r_pkt, pkt).unwrap();
    {
        let active = r_pkt.stamp.active.as_ref().unwrap();
        assert_eq!(active.page_primary_mode([0, 0]), Some(StorageMode::ColorSdr));
        assert_eq!(active.page_primary_mode([2, 0]), Some(StorageMode::ColorSdr));
        assert_eq!(active.page_primary_mode([1, 0]), Some(StorageMode::Scalar));
    }
}

#[test]
fn partial_dry_reduced_seams_diagonals_opposite_order_and_refusal() {
    let extent = [512, 512];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    for anchor4 in [false, true] {
        let reduced_mode = if anchor4 { StorageMode::ReducedAnchor4 } else { StorageMode::ReducedSingle };
        let run_order = |order: [[u32; 2]; 4], exercise_refusal: bool| -> Vec<[f32; 4]> {
            let doc = doc_with_color(extent, sdr);
            let tid = target(&doc);
            let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
            let (tip_id, grain_id) = prepare_smooth_tip_and_grain(&mut r);
            let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
            style.tip = BrushTip::Mask(tip_id);
            if anchor4 {
                style.grain = Some(BrushGrain {
                    depth: 0.55,
                    texture: Some(grain_id),
                    placement: GrainPlacement::CanvasFixed,
                    mode: GrainBlendMode::Multiply,
                    scale: 1.0,
                    ..BrushGrain::paper(0.55)
                });
            }
            set_block_caps(&mut r, &[(reduced_mode, 16), (StorageMode::ColorSdr, 16)]);
            let make_r = |pos: [f32; 2], rgb: [f32; 3]| -> Dab {
                let mut d = make_dab(pos, 128.0, [rgb[0], rgb[1], rgb[2], 1.0], 0.025, 0.5);
                if anchor4 { d.material[0] = 0.55; }
                d
            };
            let init = [
                make_r([180.0, 220.0], [0.8, 0.25, 0.15]),
                make_r([332.0, 220.0], [0.8, 0.25, 0.15]),
                make_r([256.0, 256.0], [0.8, 0.25, 0.15]),
                make_r([332.0, 332.0], [0.8, 0.25, 0.15]),
            ];
            submit_ready(&mut r, FramePacket {
                reset_layers: true,
                dabs: &init,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, init.len() as u32, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            }).unwrap();
            assert_eq!(r.stamp.active.as_ref().unwrap().storage, reduced_mode);
            let hole_before = !r.stamp.active.as_ref().unwrap().committed_slots.contains_key(&[0, 0]);
            assert!(hole_before, "corner [0,0] starts empty");

            let page_center = |p: [u32; 2]| [p[0] as f32 * 256.0 + 32.0, p[1] as f32 * 256.0 + 32.0];
            let dab_for = |p: [u32; 2]| make_dab(page_center(p), 12.0, [0.15, 0.65, 0.85, 1.0], 0.5, 0.5);

            if exercise_refusal {
                let names_before = r.stamp.active.as_ref().unwrap().committed_page_names.clone();
                let before_px = canonical_pixels(&mut r);
                let two = [dab_for(order[0]), dab_for(order[1])];
                let saved_limit = r.raster_tiers.raster.limit();
                let used = r.raster_tiers.raster.used();
                r.raster_tiers.raster.set_limit(used, 0);
                let err = submit_ready(&mut r, FramePacket {
                    dabs: &two,
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 2, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                });
                assert!(matches!(err, Err(GpuRasterError::StrokeMemory)));
                let _ = r.take_refused_stroke();
                r.raster_tiers.raster.set_limit(saved_limit, 0);
                r.stamp.reclaim_completed();
                assert_eq!(r.stamp.active.as_ref().unwrap().storage, reduced_mode);
                assert_eq!(r.stamp.active.as_ref().unwrap().committed_page_names, names_before);
                assert_eq!(r.stamp.pools[StorageMode::ColorSdr.index()].as_ref().unwrap().active_slots(), 0);
                assert_pixels_exact(&canonical_pixels(&mut r), &before_px, "reduced refusal restores pixels");

                {
                    let mut enc = submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("discard-partial-reduced") });
                    let b = make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 2, style.clone(), extent);
                    r.encode_stamp_batch(&mut enc, &b, &two, false, view(extent), false).unwrap();
                    assert!(r.stamp.active.as_ref().unwrap().mixed_primaries);
                }
                r.reconcile_stamp_frame();
                r.stamp.reclaim_completed();
                let active = r.stamp.active.as_ref().unwrap();
                assert_eq!(active.storage, reduced_mode);
                assert!(!active.mixed_primaries);
                assert!(active.saved_reduced.is_none());
                assert_eq!(active.committed_page_names, names_before);
                assert_eq!(r.stamp.pools[StorageMode::ColorSdr.index()].as_ref().unwrap().active_slots(), 0);
                assert_eq!(r.stamp.pools[StorageMode::ColorSdr.index()].as_ref().unwrap().reserved_slots(), 0);
                assert_pixels_exact(&canonical_pixels(&mut r), &before_px, "discarded reduced conversion restores pixels");
            }

            for (step, &page) in order.iter().enumerate() {
                let untouched: Vec<([u32; 2], ContentName)> = order[step + 1..].iter().map(|&p| {
                    let a = r.stamp.active.as_ref().unwrap();
                    (p, a.committed_page_names[&p])
                }).collect();
                let dab = [dab_for(page)];
                submit_ready(&mut r, FramePacket {
                    dabs: &dab,
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                }).unwrap();
                complete(&r);
                r.stamp.reclaim_completed();
                let a = r.stamp.active.as_ref().unwrap();
                assert_eq!(a.page_primary_mode(page), Some(StorageMode::ColorSdr));
                for (up, old_name) in untouched {
                    assert_eq!(a.page_primary_mode(up), Some(reduced_mode));
                    assert_eq!(a.committed_page_names[&up], old_name, "untouched reduced page keeps name");
                }
            }
            assert!(r.stamp.active.as_ref().unwrap().saved_reduced.is_none(), "all reduced pages converted drops saved_reduced");
            assert_eq!(r.stamp.pools[reduced_mode.index()].as_ref().unwrap().active_slots(), 0);
            assert_eq!(r.stamp.pools[reduced_mode.index()].as_ref().unwrap().reserved_slots(), 0);

            submit_settled(&mut r, FramePacket {
                dabs: &[],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
                ..packet(doc.scene(), extent)
            });
            complete(&r);
            r.stamp.reclaim_completed();
            for mode in [reduced_mode, StorageMode::ColorSdr] {
                let pool = r.stamp.pools[mode.index()].as_mut().unwrap();
                assert_eq!(pool.active_slots(), 0, "{mode:?} active_slots after lift");
                assert_eq!(pool.reserved_slots(), 0, "{mode:?} reserved_slots after lift");
                assert!(pool.is_idle(), "{mode:?} idle after lift");
            }
            canonical_pixels(&mut r)
        };

        let fwd = run_order([[0, 0], [1, 0], [0, 1], [1, 1]], true);
        let rev = run_order([[1, 1], [0, 1], [1, 0], [0, 0]], false);
        assert_pixels_exact(&fwd, &rev, &format!("opposite reduced visit order anchor4={anchor4}"));
    }
}

#[test]
fn partial_dry_preview_refuses_lower_page_across_chunks_and_child_only() {
    let extent = [1024, 256];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);

    let init = [
        make_dab([32.0, 32.0], 12.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
        make_dab([288.0, 32.0], 12.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
    ];
    submit_ready(&mut r, FramePacket {
        reset_layers: true,
        dabs: &init,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    let blue_p1 = [make_dab([352.0, 32.0], 12.0, [0.1, 0.2, 0.9, 1.0], 1.0, 1.0)];
    submit_ready(&mut r, FramePacket {
        dabs: &blue_p1,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([0, 0]), Some(StorageMode::Scalar));
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([1, 0]), Some(StorageMode::ColorSdr));

    let hi_then_lo = [
        make_dab([288.0, 96.0], 12.0, [0.1, 0.8, 0.2, 1.0], 0.8, 1.0),
        make_dab([32.0, 96.0], 12.0, [0.1, 0.8, 0.2, 1.0], 0.8, 1.0),
    ];
    let bp_both = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 2, style.clone(), extent);
    assert_eq!(r.preflight_stamp_preview(&bp_both, &hi_then_lo, view(extent)), StampPreviewPreflight::Refused);
    submit_ready(&mut r, FramePacket { dabs: &hi_then_lo, dab_batches: &[bp_both], ..packet(doc.scene(), extent) }).unwrap();
    assert!(r.stamp.active.as_ref().unwrap().preview_slots.is_empty(), "neither slot installed when lower page hit");

    let mut chunk_dabs = Vec::new();
    let mut grown_hi = make_dab([384.0, 128.0], 120.0, [0.1, 0.8, 0.2, 1.0], 0.5, 1.0);
    grown_hi.live.size_scale = 20.0;
    let limit = max_dry_dabs(&style, &[grown_hi], 0);
    assert!(limit <= 25_000, "test expects multi-chunk limit, got {limit}");
    let mut hi_small = make_dab([288.0, 96.0], 12.0, [0.1, 0.8, 0.2, 1.0], 0.5, 1.0);
    hi_small.live.size_scale = 20.0;
    hi_small.radii = [12.0, 12.0];
    let mut big_probe = make_dab([384.0, 128.0], 1024.0, [0.1, 0.8, 0.2, 1.0], 0.0, 0.0);
    big_probe.live.size_scale = 100.0;
    let tiny_limit = max_dry_dabs(&style, &[big_probe], 0);
    assert!(tiny_limit < 600);
    chunk_dabs.push(big_probe);
    chunk_dabs.resize(tiny_limit, hi_small);
    chunk_dabs.push(make_dab([32.0, 96.0], 12.0, [0.1, 0.8, 0.2, 1.0], 0.8, 1.0));
    let bp_later = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, chunk_dabs.len() as u32, style.clone(), extent);
    assert_eq!(r.preflight_stamp_preview(&bp_later, &chunk_dabs, view(extent)), StampPreviewPreflight::Refused);
    submit_ready(&mut r, FramePacket { dabs: &chunk_dabs, dab_batches: &[bp_later], ..packet(doc.scene(), extent) }).unwrap();
    assert!(r.stamp.active.as_ref().unwrap().preview_slots.is_empty(), "lower page in later chunk installs zero slots");

    let hi_only = [make_dab([400.0, 128.0], 16.0, [0.1, 0.85, 0.2, 1.0], 1.0, 1.0)];
    let bp_hi = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style, extent);
    assert_eq!(r.preflight_stamp_preview(&bp_hi, &hi_only, view(extent)), StampPreviewPreflight::Ready);
    submit_ready(&mut r, FramePacket { dabs: &hi_only, dab_batches: &[bp_hi], ..packet(doc.scene(), extent) }).unwrap();
    assert!(!r.stamp.active.as_ref().unwrap().preview_slots.is_empty(), "high-page-only preview works");
    let px = canonical_pixels(&mut r);
    assert!(pixel_at(&px, extent[0], 400, 128)[1] > 0.7 && pixel_at(&px, extent[0], 32, 32)[0] > 0.7);

    let mut sec_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    sec_style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
        style: stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
        join: SecondBrushJoin::Normal,
        strength: 1.0,
    }));
    let sec_init = [
        make_dab([32.0, 32.0], 14.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
        make_dab([288.0, 32.0], 14.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
        make_dab([544.0, 32.0], 14.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0).as_second_tip(),
    ];
    submit_ready(&mut r, FramePacket {
        reset_layers: true,
        dabs: &sec_init,
        dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 3, sec_style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    let child_only_scalar_preview = [make_dab([32.0, 32.0], 14.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0).as_second_tip()];
    let bp_child_scalar = make_batch(tid, 2, DabBatchKind::Preview, false, false, 0, 1, sec_style.clone(), extent);
    assert_eq!(r.preflight_stamp_preview(&bp_child_scalar, &child_only_scalar_preview, view(extent)), StampPreviewPreflight::Ready);
    submit_ready(&mut r, FramePacket { dabs: &child_only_scalar_preview, dab_batches: &[bp_child_scalar], ..packet(doc.scene(), extent) }).unwrap();
    let child_prev_px = canonical_pixels(&mut r);
    assert!(pixel_at(&child_prev_px, extent[0], 32, 32)[0] > 0.7, "child-only preview reads underlying primary");

    let sec_blue_p1 = [make_dab([352.0, 32.0], 14.0, [0.1, 0.2, 0.9, 1.0], 1.0, 1.0)];
    submit_ready(&mut r, FramePacket {
        dabs: &sec_blue_p1,
        dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, false, 0, 1, sec_style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    let bp_child_lo = make_batch(tid, 2, DabBatchKind::Preview, false, false, 0, 1, sec_style, extent);
    assert_eq!(r.preflight_stamp_preview(&bp_child_lo, &child_only_scalar_preview, view(extent)), StampPreviewPreflight::Refused);
    submit_ready(&mut r, FramePacket { dabs: &child_only_scalar_preview, dab_batches: &[bp_child_lo], ..packet(doc.scene(), extent) }).unwrap();
    {
        let active = r.stamp.active.as_ref().unwrap();
        assert!(active.preview_slots.is_empty() && active.preview_fields[SECOND_HITS].is_empty());
    }

    let wide = [2560u32, 256];
    let wide_doc = doc_with_color(wide, sdr);
    let wide_tid = target(&wide_doc);
    let mut rw = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let red_rgb = [0.9, 0.1, 0.1, 1.0];
    let blue_rgb = [0.1, 0.2, 0.9, 1.0];
    let mut sym_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    sym_style.stroke_color = Some([red_rgb[0], red_rgb[1], red_rgb[2]]);
    sym_style.symmetry = Some(layer_render::DabSymmetry {
        guide: Symmetry { center: Point { x: 1280.0, y: 128.0 }, axis: Point { x: 0.0, y: -1.0 }, mode: SymmetryMode::Mirror, sections: 2 },
        placed: true,
    });
    sym_style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
        style: stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
        join: SecondBrushJoin::Normal,
        strength: 1.0,
    }));
    let mut init_ten = Vec::new();
    for px in 0..10u32 {
        let pos = [px as f32 * 256.0 + 32.0, 32.0];
        init_ten.push(make_dab(pos, 14.0, red_rgb, 1.0, 1.0));
        init_ten.push(make_dab(pos, 14.0, red_rgb, 1.0, 1.0).as_second_tip());
    }
    submit_ready(&mut rw, FramePacket {
        reset_layers: true,
        dabs: &init_ten,
        dab_batches: &[make_batch(wide_tid, 11, DabBatchKind::Persistent, true, false, 0, init_ten.len() as u32, sym_style.clone(), wide)],
        ..packet(wide_doc.scene(), wide)
    }).unwrap();

    let mut off_blue_0 = make_dab([-200.0, 32.0], 14.0, blue_rgb, 1.0, 1.0).as_second_tip();
    off_blue_0.live = off_blue_0.live.with_base_colors(Some([blue_rgb, blue_rgb]));
    let mut off_blue_1 = make_dab([2760.0, 32.0], 14.0, blue_rgb, 1.0, 1.0).as_second_tip();
    off_blue_1.live = off_blue_1.live.with_base_colors(Some([blue_rgb, blue_rgb]));
    let bp_off = make_batch(wide_tid, 11, DabBatchKind::Preview, false, false, 0, 2, sym_style.clone(), wide);
    assert_eq!(rw.preflight_stamp_preview(&bp_off, &[off_blue_0, off_blue_1], view(wide)), StampPreviewPreflight::Ready);
    submit_ready(&mut rw, FramePacket { dabs: &[off_blue_0, off_blue_1], dab_batches: &[bp_off], ..packet(wide_doc.scene(), wide) }).unwrap();
    assert!(rw.stamp.active.as_ref().unwrap().second_pigment.is_none());
    assert!(rw.stamp.preview_pools[StorageMode::ColorF32.index()].is_none());

    let mut mir_blue = make_dab([2528.0, 32.0], 14.0, blue_rgb, 1.0, 1.0).as_second_tip();
    mir_blue.live = mir_blue.live.with_base_colors(Some([blue_rgb, blue_rgb]));
    let mir_pair = [off_blue_0, mir_blue];
    let bp_mir = make_batch(wide_tid, 11, DabBatchKind::Preview, false, false, 0, 2, sym_style.clone(), wide);
    assert_eq!(rw.preflight_stamp_preview(&bp_mir, &mir_pair, view(wide)), StampPreviewPreflight::Ready);
    submit_ready(&mut rw, FramePacket { dabs: &mir_pair, dab_batches: std::slice::from_ref(&bp_mir), ..packet(wide_doc.scene(), wide) }).unwrap();
    {
        let a = rw.stamp.active.as_ref().unwrap();
        assert_eq!(a.storage, StorageMode::Scalar);
        assert!(!a.mixed_primaries);
        let sp = a.second_pigment.as_ref().expect("preview mirror pigment slot");
        assert!(sp.committed.is_empty() && sp.page_blocks.is_empty());
        assert_eq!(sp.preview.len(), 1);
        assert!(sp.preview.contains_key(&[39, 0]));
    }

    let mut red_new = make_dab([2208.0, 32.0], 14.0, red_rgb, 1.0, 1.0).as_second_tip();
    red_new.live = red_new.live.with_base_colors(Some([red_rgb, red_rgb]));
    let ret_prev = [red_new, off_blue_0, mir_blue];
    let bp_ret = make_batch(wide_tid, 11, DabBatchKind::Preview, false, false, 0, 3, sym_style.clone(), wide);
    assert_eq!(rw.preflight_stamp_preview(&bp_ret, &ret_prev, view(wide)), StampPreviewPreflight::Ready);
    submit_ready(&mut rw, FramePacket { dabs: &ret_prev, dab_batches: &[bp_ret], ..packet(wide_doc.scene(), wide) }).unwrap();
    {
        let sp = rw.stamp.active.as_ref().unwrap().second_pigment.as_ref().unwrap();
        assert_eq!(sp.preview.len(), 1, "red return in preview needs no pigment slot");
        assert!(sp.preview.contains_key(&[39, 0]) && !sp.preview.contains_key(&[34, 0]));
    }

    rw.stamp.clear_preview();
    complete(&rw);
    rw.stamp.reconcile_pools();
    rw.stamp.preview_pools[StorageMode::ColorF32.index()] = Some(SlotPool::with_initial_capacity(
        &rw.device, &rw.stamp.preview_tier, StorageMode::ColorF32, 1, 1,
    ));
    let mut enc_seed = rw.preview_encoder("seed-preview-1");
    rw.encode_stamp_batch(&mut enc_seed, &bp_mir, &mir_pair, true, view(wide), false).unwrap();
    enc_seed.submit(&rw.queue);
    complete(&rw);
    assert_eq!(rw.preflight_stamp_preview(&bp_mir, &mir_pair, view(wide)), StampPreviewPreflight::Ready);
    let mut second_blue = make_dab([2272.0, 32.0], 14.0, blue_rgb, 1.0, 1.0).as_second_tip();
    second_blue.live = second_blue.live.with_base_colors(Some([blue_rgb, blue_rgb]));
    let ext_pair = [off_blue_0, second_blue];
    let bp_ext = make_batch(wide_tid, 11, DabBatchKind::Preview, false, false, 0, 2, sym_style, wide);
    assert_ne!(rw.preflight_stamp_preview(&bp_ext, &ext_pair, view(wide)), StampPreviewPreflight::Ready);

    let active = rw.stamp.active.take().unwrap();
    rw.stamp.retire_stroke(active, None);
    assert_all_pools_idle_and_unique(&mut rw, "10-page preview mirror second_pigment retire");
}

#[test]
fn preview_pool_grows_once_for_approved_scalar_demand_and_preserves_old_preview_on_refusal() {
    let extent = [1024u32, 1024];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let red = [0.9, 0.1, 0.1, 1.0];
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.stroke_color = Some([red[0], red[1], red[2]]);
    style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
        style: stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
        join: SecondBrushJoin::Normal,
        strength: 1.0,
    }));

    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let sec_st = second_accum_style(&style, second_field(&style, false).unwrap());
    let warm = |rw: &mut WgpuRasterizer| {
        submit_ready(rw, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) }).unwrap();
        complete(rw);
        pollster::block_on(rw.compilation.prepare_all(
            std::iter::once(&rw.pipelines.stamp.copy_slots)
                .chain(rw.pipelines.stamp.second_pipelines(StorageMode::Scalar, 1 << accum_variant(&sec_st, false), draws_half_pages(sdr.depth, false), style_resolve_route(&style, false), false, false))
                .chain(rw.pipelines.stamp.mode_pipelines_for(StorageMode::Scalar, accum_variants(&style, false), draws_half_pages(sdr.depth, false), false, false)),
        )).unwrap();
    };
    warm(&mut r);
    let old_dabs: Vec<Dab> = (0..4u32).map(|i| make_dab([32.0 + 64.0 * i as f32, 32.0], 10.0, red, 1.0, 1.0)).collect();
    let b_old = DabBatch {
        stroke_id: StrokeId::transient(1),
        ..make_batch(tid, 1, DabBatchKind::Preview, true, false, 0, old_dabs.len() as u32, style.clone(), extent)
    };
    r.set_live_edit_frame(Some(layer_render::LiveEditFrame::new(StrokeId::transient(1), 1, tid, layer_render::LiveEditFrameMode::Preview)));
    submit_ready(&mut r, FramePacket { dabs: &old_dabs, dab_batches: std::slice::from_ref(&b_old), ..packet(doc.scene(), extent) }).unwrap();
    r.set_live_edit_frame(None);
    complete(&r);
    assert_eq!(r.stamp.active.as_ref().unwrap().stroke_id, StrokeId::transient(1));
    assert_eq!(r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap().capacity, 64);
    let old_px = canonical_pixels(&mut r);

    let mut dabs_2x68 = Vec::with_capacity(136);
    for i in 0..68u32 {
        let pos = [32.0 + 64.0 * (i % 16) as f32, 32.0 + 64.0 * (i / 16) as f32];
        dabs_2x68.push(make_dab(pos, 10.0, red, 1.0, 1.0));
        dabs_2x68.push(make_dab(pos, 10.0, red, 1.0, 1.0).as_second_tip());
    }
    let b_new = DabBatch {
        stroke_id: StrokeId::transient(2),
        ..make_batch(tid, 2, DabBatchKind::Preview, true, false, 0, dabs_2x68.len() as u32, style.clone(), extent)
    };

    let base_used = r.stamp.preview_tier.used();
    assert_eq!(base_used, 64 * StorageMode::Scalar.slot_bytes());
    r.stamp.preview_tier.set_limit(base_used + 3 * 512 * 1024, 0);
    r.set_live_edit_frame(Some(layer_render::LiveEditFrame::new(StrokeId::transient(2), 2, tid, layer_render::LiveEditFrameMode::Preview)));
    assert_eq!(r.preflight_stamp_preview(&b_new, &dabs_2x68, view(extent)), StampPreviewPreflight::Refused);
    submit_ready(&mut r, FramePacket { dabs: &dabs_2x68, dab_batches: std::slice::from_ref(&b_new), ..packet(doc.scene(), extent) }).unwrap();
    r.set_live_edit_frame(None);
    complete(&r);
    assert_eq!(r.stamp.active.as_ref().unwrap().stroke_id, StrokeId::transient(1), "old preview survives when room is missing");
    assert_eq!(r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap().capacity, 64);
    assert_pixels_exact(&canonical_pixels(&mut r), &old_px, "old preview pixels preserved on refusal");

    r.stamp.preview_tier.set_limit(base_used + 5 * 512 * 1024, 0);
    r.set_live_edit_frame(Some(layer_render::LiveEditFrame::new(StrokeId::transient(2), 3, tid, layer_render::LiveEditFrameMode::Preview)));
    assert_eq!(r.preflight_stamp_preview(&b_new, &dabs_2x68, view(extent)), StampPreviewPreflight::Ready);
    submit_ready(&mut r, FramePacket { dabs: &dabs_2x68, dab_batches: std::slice::from_ref(&b_new), ..packet(doc.scene(), extent) }).unwrap();
    r.set_live_edit_frame(None);
    complete(&r);
    {
        let a = r.stamp.active.as_ref().expect("approved 2x68 frame must succeed inside 2.5 MiB headroom");
        assert_eq!(a.stroke_id, StrokeId::transient(2));
        assert_eq!(a.preview_slots.len(), 68);
        assert_eq!(a.preview_fields[SECOND_HITS].len(), 68);
        assert_eq!(r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap().capacity, 256);
    }

    let mut r_cnt = WgpuRasterizer::new_native_headless(sdr).unwrap();
    warm(&mut r_cnt);
    r_cnt.set_live_edit_frame(Some(layer_render::LiveEditFrame::new(StrokeId::transient(1), 1, tid, layer_render::LiveEditFrameMode::Preview)));
    submit_ready(&mut r_cnt, FramePacket { dabs: &old_dabs, dab_batches: std::slice::from_ref(&b_old), ..packet(doc.scene(), extent) }).unwrap();
    complete(&r_cnt);
    r_cnt.stamp.preview_tier.set_limit(base_used + 5 * 512 * 1024, 0);
    assert_eq!(r_cnt.preflight_stamp_preview(&b_new, &dabs_2x68, view(extent)), StampPreviewPreflight::Ready);
    let mut enc = r_cnt.preview_encoder("count-scalar-growths");
    r_cnt.stamp.clear_preview_for_frame(enc.submission());
    let dmg = r_cnt.encode_stamp_batch(&mut enc, &b_new, &dabs_2x68, true, view(extent), false).unwrap();
    assert!(!dmg.is_empty());
    let pool = r_cnt.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap();
    assert_eq!(pool.pending_growth_count(), 1, "Scalar pool grows once from 64 to 256");
    assert_eq!(pool.capacity, 256);
    enc.submit(&r_cnt.queue);
    r_cnt.set_live_edit_frame(None);
    complete(&r_cnt);
    let active = r_cnt.stamp.active.take().unwrap();
    r_cnt.stamp.retire_stroke(active, None);
    assert_all_pools_idle_and_unique(&mut r_cnt, "single-growth scalar retire");
}

#[test]
fn preview_cold_f32_pool_allocates_once_for_40_primary_and_40_pigment() {
    let extent = [1024u32, 1024];
    let f32_color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, f32_color);
    let tid = target(&doc);
    let red = [0.9, 0.1, 0.1, 1.0];
    let blue = [0.1, 0.2, 0.9, 1.0];
    let hdr_f32 = [70000.0, 0.2, 0.9, 1.0];
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.stroke_color = Some([red[0], red[1], red[2]]);
    style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
        style: stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
        join: SecondBrushJoin::Normal,
        strength: 1.0,
    }));

    let mut dabs = Vec::with_capacity(80);
    for i in 0..40u32 {
        let pos = [32.0 + 64.0 * (i % 16) as f32, 32.0 + 64.0 * (i / 16) as f32];
        dabs.push(make_dab(pos, 10.0, if i == 0 { hdr_f32 } else { red }, 1.0, 1.0));
        let mut c = make_dab(pos, 10.0, blue, 1.0, 1.0).as_second_tip();
        c.live = c.live.with_base_colors(Some([blue, blue]));
        dabs.push(c);
    }
    let b = DabBatch {
        stroke_id: StrokeId::transient(1),
        ..make_batch(tid, 1, DabBatchKind::Preview, true, false, 0, dabs.len() as u32, style.clone(), extent)
    };

    let mut r = WgpuRasterizer::new_native_headless(f32_color).unwrap();
    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) }).unwrap();
    complete(&r);
    let sec_st = second_accum_style(&style, second_field(&style, false).unwrap());
    let half = draws_half_pages(r.document_color.depth, false);
    pollster::block_on(r.compilation.prepare_all(
        std::iter::once(&r.pipelines.stamp.copy_slots)
            .chain(r.pipelines.stamp.second_pipelines(StorageMode::ColorF32, 1 << accum_variant(&sec_st, false), half, style_resolve_route(&style, false), false, false))
            .chain(r.pipelines.stamp.mode_pipelines_for(StorageMode::ColorF32, accum_variants(&style, false), half, false, false)),
    )).unwrap();
    assert!(r.stamp.preview_pools[StorageMode::ColorF32.index()].is_none());
    assert!(r.stamp.preview_pools[StorageMode::Scalar.index()].is_none());

    let exact_cold_bytes = 128 * StorageMode::ColorF32.slot_bytes() + 64 * StorageMode::Scalar.slot_bytes();
    r.stamp.preview_tier.set_limit(exact_cold_bytes, 0);
    r.set_live_edit_frame(Some(layer_render::LiveEditFrame::new(StrokeId::transient(1), 1, tid, layer_render::LiveEditFrameMode::Preview)));
    assert_eq!(r.preflight_stamp_preview(&b, &dabs, view(extent)), StampPreviewPreflight::Ready);
    let mut enc = r.preview_encoder("cold-40-40-f32");
    let dmg = r.encode_stamp_batch(&mut enc, &b, &dabs, true, view(extent), false).unwrap();
    assert!(!dmg.is_empty(), "cold 40+40 F32 preview must fit in one 8 MiB allocation");
    let f32_pool = r.stamp.preview_pools[StorageMode::ColorF32.index()].as_ref().unwrap();
    assert_eq!(f32_pool.capacity, 128);
    assert_eq!(f32_pool.pending_growth_count(), 0, "cold 40+40 F32 pool must allocate 8 MiB once, not 4 + 8");
    assert_eq!(r.stamp.preview_tier.used(), exact_cold_bytes);
    let a = r.stamp.active.as_ref().unwrap();
    assert_eq!(a.preview_slots.len(), 40);
    assert_eq!(a.second_pigment.as_ref().unwrap().preview.len(), 40);
    enc.submit(&r.queue);
    r.set_live_edit_frame(None);
    complete(&r);
    let active = r.stamp.active.take().unwrap();
    r.stamp.retire_stroke(active, None);
    assert_all_pools_idle_and_unique(&mut r, "cold 40+40 f32 retire");
}

#[test]
fn discarded_approved_preview_does_not_grow_next_small_preview() {
    let extent = [1024u32, 1024];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let red = [0.9, 0.1, 0.1, 1.0];
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.stroke_color = Some([red[0], red[1], red[2]]);
    style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
        style: stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
        join: SecondBrushJoin::Normal,
        strength: 1.0,
    }));

    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) }).unwrap();
    complete(&r);
    let sec_st = second_accum_style(&style, second_field(&style, false).unwrap());
    pollster::block_on(r.compilation.prepare_all(
        std::iter::once(&r.pipelines.stamp.copy_slots)
            .chain(r.pipelines.stamp.second_pipelines(StorageMode::Scalar, 1 << accum_variant(&sec_st, false), draws_half_pages(sdr.depth, false), style_resolve_route(&style, false), false, false))
            .chain(r.pipelines.stamp.mode_pipelines_for(StorageMode::Scalar, accum_variants(&style, false), draws_half_pages(sdr.depth, false), false, false)),
    )).unwrap();
    let small_dabs: Vec<Dab> = (0..4u32).map(|i| make_dab([32.0 + 64.0 * i as f32, 32.0], 10.0, red, 1.0, 1.0)).collect();
    let b_old = DabBatch {
        stroke_id: StrokeId::transient(1),
        ..make_batch(tid, 1, DabBatchKind::Preview, true, false, 0, small_dabs.len() as u32, style.clone(), extent)
    };
    r.set_live_edit_frame(Some(layer_render::LiveEditFrame::new(StrokeId::transient(1), 1, tid, layer_render::LiveEditFrameMode::Preview)));
    submit_ready(&mut r, FramePacket { dabs: &small_dabs, dab_batches: std::slice::from_ref(&b_old), ..packet(doc.scene(), extent) }).unwrap();
    r.set_live_edit_frame(None);
    complete(&r);
    assert_eq!(r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap().capacity, 64);

    let mut big_dabs = Vec::with_capacity(136);
    for i in 0..68u32 {
        let pos = [32.0 + 64.0 * (i % 16) as f32, 32.0 + 64.0 * (i / 16) as f32];
        big_dabs.push(make_dab(pos, 10.0, red, 1.0, 1.0));
        big_dabs.push(make_dab(pos, 10.0, red, 1.0, 1.0).as_second_tip());
    }
    let b_big = DabBatch {
        stroke_id: StrokeId::transient(2),
        ..make_batch(tid, 2, DabBatchKind::Preview, true, false, 0, big_dabs.len() as u32, style.clone(), extent)
    };
    let base_used = r.stamp.preview_tier.used();
    r.stamp.preview_tier.set_limit(base_used + 5 * 512 * 1024, 0);

    r.set_live_edit_frame(Some(layer_render::LiveEditFrame::new(StrokeId::transient(2), 2, tid, layer_render::LiveEditFrameMode::Preview)));
    assert_eq!(r.preflight_stamp_preview(&b_big, &big_dabs, view(extent)), StampPreviewPreflight::Ready);
    let mut enc_disc = r.preview_encoder("discard-approved-big");
    r.stamp.clear_preview_for_frame(enc_disc.submission());
    let big_dmg = r.encode_stamp_batch(&mut enc_disc, &b_big, &big_dabs, true, view(extent), false).unwrap();
    assert!(!big_dmg.is_empty());
    assert_eq!(r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap().capacity, 256);
    drop(enc_disc);
    r.stamp.reconcile_pools();
    r.set_live_edit_frame(None);
    assert_eq!(r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap().capacity, 64);

    let b_small_next = make_batch(tid, 3, DabBatchKind::Preview, true, false, 0, small_dabs.len() as u32, style.clone(), extent);
    let mut enc_small = r.preview_encoder("small-after-discard");
    r.stamp.clear_preview_for_frame(enc_small.submission());
    let small_dmg = r.encode_stamp_batch(&mut enc_small, &b_small_next, &small_dabs, true, view(extent), false).unwrap();
    assert!(!small_dmg.is_empty());
    let pool = r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap();
    assert_eq!(pool.capacity, 64, "small preview after discarded large frame must not grow pool");
    assert_eq!(pool.pending_growth_count(), 0);
    enc_small.submit(&r.queue);
    complete(&r);

    r.set_live_edit_frame(Some(layer_render::LiveEditFrame::new(StrokeId::transient(4), 4, tid, layer_render::LiveEditFrameMode::Preview)));
    r.test.discard_frame = true;
    let b_big2 = DabBatch { stroke_id: StrokeId::transient(4), ..b_big };
    submit_ready(&mut r, FramePacket { dabs: &big_dabs, dab_batches: std::slice::from_ref(&b_big2), ..packet(doc.scene(), extent) }).unwrap();
    r.set_live_edit_frame(None);
    assert!(!r.test.discard_frame);
    assert_eq!(r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap().capacity, 64);

    let b_ord = make_batch(tid, 5, DabBatchKind::Preview, true, false, 0, small_dabs.len() as u32, style, extent);
    submit_ready(&mut r, FramePacket { dabs: &small_dabs, dab_batches: std::slice::from_ref(&b_ord), ..packet(doc.scene(), extent) }).unwrap();
    complete(&r);
    assert_eq!(r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap().capacity, 64, "ordinary small preview after discarded submit_frame must not grow pool");
    let active = r.stamp.active.take().unwrap();
    r.stamp.retire_stroke(active, None);
    assert_all_pools_idle_and_unique(&mut r, "discarded approved preview retire");
}

#[test]
fn one_batch_dry_color_split_1000_slots_late_hdr_copy_groups_and_child_prefix() {
    let red = [0.9, 0.1, 0.1, 1.0];
    let blue = [0.1, 0.2, 0.9, 1.0];
    let hdr = [1.5, 0.2, 0.1, 1.0];
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);

    {
        let extent = [4248u32, 2832];
        let doc = paint_document(extent, "1000-slot-split");
        let tid = target(&doc);
        let mut grid = Vec::with_capacity(1001);
        for y in 0..25u32 {
            for x in 0..40u32 {
                grid.push(make_dab([32.0 + 64.0 * x as f32, 32.0 + 64.0 * y as f32], 10.0, red, 0.5, 0.5));
            }
        }
        let mut blue_dab = make_dab([32.0, 32.0], 10.0, blue, 0.5, 0.5);
        blue_dab.live = blue_dab.live.with_base_colors(Some([blue, blue]));
        let mut one_batch = grid.clone();
        one_batch.push(blue_dab);

        let mut r_two = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
        submit_ready(&mut r_two, FramePacket {
            reset_layers: true,
            dabs: &grid,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, grid.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        assert_eq!(r_two.stamp.active.as_ref().unwrap().storage, StorageMode::Scalar);
        assert_eq!(r_two.stamp.active.as_ref().unwrap().committed_slots.len(), 1000);
        submit_ready(&mut r_two, FramePacket {
            dabs: std::slice::from_ref(&blue_dab),
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();

        let mut r_one = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
        submit_ready(&mut r_one, FramePacket {
            reset_layers: true,
            dabs: &one_batch,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, one_batch.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        {
            let a = r_one.stamp.active.as_ref().unwrap();
            assert_eq!(a.storage, StorageMode::ColorSdr);
            assert!(a.mixed_primaries);
            assert_eq!(a.committed_slots.len(), 1000);
            assert_eq!(a.page_primary_mode([0, 0]), Some(StorageMode::ColorSdr));
            assert_eq!(a.page_blocks[StorageMode::ColorSdr.index()].len(), 1, "only page [0,0] converted");
            assert_eq!(a.page_blocks[StorageMode::Scalar.index()].len(), r_two.stamp.active.as_ref().unwrap().page_blocks[StorageMode::Scalar.index()].len());
        }
        let live_one = canonical_pixels(&mut r_one);
        let live_two = canonical_pixels(&mut r_two);
        assert!(pixel_at(&live_one, extent[0], 32, 32)[2] > pixel_at(&live_one, extent[0], 96, 32)[2]);
        assert_pixels_exact(&live_one, &live_two, "1000-slot one-batch live matches two-step live");
        drop(live_one);
        drop(live_two);

        submit_settled(&mut r_one, FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        });
        submit_settled(&mut r_two, FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        });
        assert_pixels_exact(&canonical_pixels(&mut r_one), &canonical_pixels(&mut r_two), "1000-slot one-batch settled matches two-step settled");
    }

    {
        let extent = [1024u32, 256];
        let doc = paint_document(extent, "late-hdr-split");
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
        let red_p0 = make_dab([32.0, 32.0], 14.0, red, 0.8, 0.8);
        let mut same_rgb_diff_base = make_dab([96.0, 32.0], 14.0, red, 0.8, 0.8);
        same_rgb_diff_base.live = same_rgb_diff_base.live.with_base_colors(Some([red, blue]));
        let mut off_canvas_blue = make_dab([-200.0, -200.0], 10.0, blue, 0.8, 0.8);
        off_canvas_blue.live = off_canvas_blue.live.with_base_colors(Some([blue, blue]));
        let mut blue_p1 = make_dab([288.0, 32.0], 14.0, blue, 0.8, 0.8);
        blue_p1.live = blue_p1.live.with_base_colors(Some([blue, blue]));
        let return_red_p2 = make_dab([544.0, 32.0], 14.0, red, 0.8, 0.8);
        let mut hdr_p3 = make_dab([800.0, 32.0], 14.0, hdr, 0.8, 0.8);
        hdr_p3.live = hdr_p3.live.with_base_colors(Some([hdr, hdr]));
        let dabs = [red_p0, same_rgb_diff_base, off_canvas_blue, blue_p1, return_red_p2, hdr_p3];
        let slices = binning::plan_batch_slices(&style, &dabs, extent, false, RgbSpace::Srgb, SampleDepth::U8, None, true);
        assert_eq!(slices.1, 3, "Scalar -> ColorSdr (keeps return-to-Down) -> ColorHdr16");
        assert_eq!((slices.0[0].range, slices.0[0].storage), ((0, 3), StorageMode::Scalar));
        assert_eq!((slices.0[1].range, slices.0[1].storage), ((3, 5), StorageMode::ColorSdr));
        assert_eq!((slices.0[2].range, slices.0[2].storage), ((5, 6), StorageMode::ColorHdr16));

        submit_ready(&mut r, FramePacket {
            reset_layers: true,
            dabs: &dabs,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        let a = r.stamp.active.as_ref().unwrap();
        assert_eq!(a.storage, StorageMode::ColorHdr16);
        assert!(a.mixed_primaries);
        assert_eq!(a.page_primary_mode([0, 0]), Some(StorageMode::Scalar));
        assert_eq!(a.page_primary_mode([1, 0]), Some(StorageMode::ColorSdr));
        assert_eq!(a.page_primary_mode([2, 0]), Some(StorageMode::ColorSdr));
        assert_eq!(a.page_primary_mode([3, 0]), Some(StorageMode::ColorHdr16));

        let same_only = [red_p0, same_rgb_diff_base, off_canvas_blue];
        let same_slices = binning::plan_batch_slices(&style, &same_only, extent, false, RgbSpace::Srgb, SampleDepth::U8, None, true);
        assert_eq!(same_slices.1, 1);
        assert_eq!(same_slices.0[0].storage, StorageMode::Scalar);
    }

    {
        let extent = [512u32, 256];
        let mut sym_style = style.clone();
        sym_style.symmetry = Some(layer_render::DabSymmetry {
            guide: Symmetry { center: Point { x: 256.0, y: 128.0 }, axis: Point { x: 0.0, y: -1.0 }, mode: SymmetryMode::Mirror, sections: 2 },
            placed: true,
        });
        let unfed_copy0 = make_dab([32.0, 32.0], 14.0, [0.0, 1.0, 0.0, 1.0], 0.0, 0.0);
        let fed_red_copy1 = make_dab([480.0, 32.0], 14.0, red, 0.8, 0.8);
        let mut off_copy0 = make_dab([-100.0, 32.0], 14.0, blue, 0.8, 0.8);
        off_copy0.live = off_copy0.live.with_base_colors(Some([blue, blue]));
        let mut vis_blue_copy1 = make_dab([400.0, 32.0], 14.0, blue, 0.8, 0.8);
        vis_blue_copy1.live = vis_blue_copy1.live.with_base_colors(Some([blue, blue]));
        let grouped = [unfed_copy0, fed_red_copy1, off_copy0, vis_blue_copy1];
        let dec = binning::classify_batch_dabs(&sym_style, &grouped[..2], extent, false, RgbSpace::Srgb, SampleDepth::U8, None);
        assert_eq!(dec.first_rgb, Some([red[0], red[1], red[2]]), "classify_batch_dabs skips unfed copy 0");
        let slices = binning::plan_batch_slices(&sym_style, &grouped, extent, false, RgbSpace::Srgb, SampleDepth::U8, None, true);
        assert_eq!(slices.1, 2);
        assert_eq!((slices.0[0].range, slices.0[0].storage, slices.0[0].first_rgb), ((0, 2), StorageMode::Scalar, Some([red[0], red[1], red[2]])));
        assert_eq!((slices.0[1].range, slices.0[1].storage), ((2, 4), StorageMode::ColorSdr));

        let mut sec_style = style.clone();
        sec_style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
            style: style.clone(),
            join: SecondBrushJoin::Multiply,
            strength: 0.8,
        }));
        let child_pre = make_dab([32.0, 32.0], 14.0, red, 0.8, 0.8).as_second_tip();
        let prim_red = make_dab([32.0, 32.0], 14.0, red, 0.8, 0.8);
        let mut prim_blue = make_dab([288.0, 32.0], 14.0, blue, 0.8, 0.8);
        prim_blue.live = prim_blue.live.with_base_colors(Some([blue, blue]));
        let child_post = make_dab([288.0, 32.0], 14.0, blue, 0.8, 0.8).as_second_tip();
        let mixed = [child_pre, prim_red, prim_blue, child_post];
        let sec_slices = binning::plan_batch_slices(&sec_style, &mixed, extent, false, RgbSpace::Srgb, SampleDepth::U8, None, true);
        assert_eq!(sec_slices.1, 2);
        assert_eq!((sec_slices.0[0].range, sec_slices.0[0].storage), ((0, 2), StorageMode::Scalar));
        assert_eq!((sec_slices.0[1].range, sec_slices.0[1].storage), ((2, 4), StorageMode::ColorSdr));

        let doc = paint_document(extent, "child-prefix-multiply");
        let tid = target(&doc);
        let (mut r_one, mut r_two) = (
            WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap(),
            WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap(),
        );
        submit_ready(&mut r_one, FramePacket {
            reset_layers: true,
            dabs: &mixed,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, mixed.len() as u32, sec_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        submit_ready(&mut r_two, FramePacket {
            reset_layers: true,
            dabs: &mixed[..2],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, sec_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        submit_ready(&mut r_two, FramePacket {
            dabs: &mixed[2..],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 2, sec_style, extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        assert_pixels_exact(&canonical_pixels(&mut r_one), &canonical_pixels(&mut r_two), "child-prefix + Multiply one-batch matches two-step");
    }
}

fn write_f32_slot_pattern(r: &WgpuRasterizer, buf: &wgpu::Buffer, slot: u32, px: [f32; 4]) {
    let data = vec![px; (SLOT_SIDE * SLOT_SIDE) as usize];
    r.queue.write_buffer(buf, u64::from(slot) * StorageMode::ColorF32.slot_bytes(), as_bytes(&data));
}

fn read_f32_slot(r: &WgpuRasterizer, buf: &wgpu::Buffer, slot: u32) -> Vec<[f32; 4]> {
    let bytes = StorageMode::ColorF32.slot_bytes();
    let staging = r.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("read-f32-slot"),
        size: bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = r.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("read-f32-slot") });
    enc.copy_buffer_to_buffer(buf, u64::from(slot) * bytes, &staging, 0, bytes);
    r.queue.submit([enc.finish()]);
    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| { let _ = tx.send(res); });
    let _ = r.device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().unwrap().unwrap();
    let view = slice.get_mapped_range().unwrap();
    let mut out = Vec::with_capacity((SLOT_SIDE * SLOT_SIDE) as usize);
    for chunk in view.as_chunks::<16>().0 {
        out.push([
            f32::from_le_bytes(chunk[0..4].try_into().unwrap()),
            f32::from_le_bytes(chunk[4..8].try_into().unwrap()),
            f32::from_le_bytes(chunk[8..12].try_into().unwrap()),
            f32::from_le_bytes(chunk[12..16].try_into().unwrap()),
        ]);
    }
    drop(view);
    staging.unmap();
    out
}

#[test]
fn second_pigment_preview_copy_refusal_cancel_replace_f32_finish_and_contact() {
    let extent = [1024u32, 256];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let red = [0.9, 0.1, 0.1, 1.0];
    let blue = [0.1, 0.2, 0.9, 1.0];
    let green = [0.1, 0.85, 0.2, 1.0];
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.stroke_color = Some([red[0], red[1], red[2]]);
    style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
        style: stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
        join: SecondBrushJoin::Normal,
        strength: 1.0,
    }));

    let marked = |pos: [f32; 2], c: [f32; 4]| {
        let mut d = make_dab(pos, 14.0, c, 1.0, 1.0).as_second_tip();
        d.live = d.live.with_base_colors(Some([c, c]));
        d
    };
    let init_dabs = [
        make_dab([32.0, 32.0], 14.0, red, 1.0, 1.0),
        marked([32.0, 32.0], blue),
        marked([96.0, 32.0], green),
        marked([544.0, 32.0], blue),
    ];
    submit_ready(&mut r, FramePacket {
        reset_layers: true,
        dabs: &init_dabs,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, init_dabs.len() as u32, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    let committed_px_before = canonical_pixels(&mut r);

    let (sr0, sr1, sr_p2) = {
        let sp = r.stamp.active.as_ref().unwrap().second_pigment.as_ref().expect("committed second_pigment");
        assert_eq!(sp.committed.len(), 3);
        assert_eq!(sp.page_blocks.len(), 2);
        (sp.committed[&[0, 0]], sp.committed[&[1, 0]], sp.committed[&[8, 0]])
    };
    let pat0 = [0.25f32, 0.5, 0.75, 0.4];
    let pat1 = [0.8f32, 0.2, 0.1, 0.9];
    let pat_p2 = [0.1f32, 0.9, 0.3, 0.6];
    let f32_buf0 = r.stamp.pools[StorageMode::ColorF32.index()].as_ref().unwrap().buffer(sr0.block).clone();
    assert!(read_f32_slot(&r, &f32_buf0, sr0.slot).iter().all(|&p| p == [0.0; 4]));
    write_f32_slot_pattern(&r, &f32_buf0, sr0.slot, pat0);
    let f32_buf1 = r.stamp.pools[StorageMode::ColorF32.index()].as_ref().unwrap().buffer(sr1.block).clone();
    write_f32_slot_pattern(&r, &f32_buf1, sr1.slot, pat1);
    let f32_buf2 = r.stamp.pools[StorageMode::ColorF32.index()].as_ref().unwrap().buffer(sr_p2.block).clone();
    write_f32_slot_pattern(&r, &f32_buf2, sr_p2.slot, pat_p2);

    r.stamp.preview_pools[StorageMode::ColorF32.index()] = Some(SlotPool::with_initial_capacity(
        &r.device, &r.stamp.preview_tier, StorageMode::ColorF32, 3, 3,
    ));
    let prev_f32_buf = r.stamp.preview_pools[StorageMode::ColorF32.index()].as_ref().unwrap().buffer().clone();
    for s in 0..3u32 { write_f32_slot_pattern(&r, &prev_f32_buf, s, [9.0, 9.0, 9.0, 7.0]); }

    let down_over_s0 = [marked([32.0, 32.0], red)];
    let bp_down = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent);
    submit_ready(&mut r, FramePacket { dabs: &down_over_s0, dab_batches: std::slice::from_ref(&bp_down), ..packet(doc.scene(), extent) }).unwrap();
    complete(&r);
    {
        let a = r.stamp.active.as_ref().unwrap();
        let sp = a.second_pigment.as_ref().unwrap();
        assert_eq!(sp.committed.len(), 3);
        assert_eq!(sp.page_blocks.len(), 2);
        assert_eq!(sp.preview.len(), 2, "Down revisit over 1 of 2 colored slots copies both slots on page [0,0]");
        assert!(sp.preview.contains_key(&[0, 0]) && sp.preview.contains_key(&[1, 0]) && !sp.preview.contains_key(&[8, 0]));
        let p0 = read_f32_slot(&r, &prev_f32_buf, sp.preview[&[0, 0]]);
        let p1 = read_f32_slot(&r, &prev_f32_buf, sp.preview[&[1, 0]]);
        assert!(p0.iter().all(|&px| px == pat0));
        assert!(p1.iter().all(|&px| px == pat1));
    }

    let new_slot_p0 = [marked([160.0, 32.0], blue)];
    let bp_new_p0 = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent);
    let mut enc_ext = r.preview_encoder("extend-p0-recycled");
    let ext_dmg = r.encode_stamp_batch(&mut enc_ext, &bp_new_p0, &new_slot_p0, true, view(extent), false).unwrap();
    assert!(!ext_dmg.is_empty());
    enc_ext.submit(&r.queue);
    complete(&r);
    {
        let sp = r.stamp.active.as_ref().unwrap().second_pigment.as_ref().unwrap();
        assert_eq!(sp.preview.len(), 3);
        let cleared = read_f32_slot(&r, &prev_f32_buf, sp.preview[&[2, 0]]);
        assert!(cleared.iter().all(|&px| px == [0.0; 4]), "recycled pigment slot cleared W to 0");
    }

    let committed_before = r.stamp.active.as_ref().unwrap().committed_slots.clone();
    let sp_before = r.stamp.active.as_ref().unwrap().second_pigment.clone().unwrap();
    r.stamp.clear_display_dirty();
    let p1_blue = [make_dab([288.0, 32.0], 14.0, red, 1.0, 1.0), marked([288.0, 32.0], blue)];
    let bp_p1 = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 2, style.clone(), extent);

    let (sc_before, f32_before) = (
        r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap().in_use_slots(),
        r.stamp.preview_pools[StorageMode::ColorF32.index()].as_ref().unwrap().in_use_slots(),
    );
    let mut enc_disc = r.preview_encoder("refuse-second-alloc-discard");
    let disc_dmg = r.encode_stamp_batch(&mut enc_disc, &bp_p1, &p1_blue, true, view(extent), false).unwrap();
    assert!(disc_dmg.is_empty(), "refused growth discards forecast damage");
    assert!(!r.stamp.frame_page_damage.contains_key(&tid));
    drop(enc_disc);
    r.stamp.reconcile_pools();
    {
        let a = r.stamp.active.as_ref().unwrap();
        assert_eq!(a.committed_slots, committed_before);
        let sp = a.second_pigment.as_ref().unwrap();
        assert_eq!(sp.committed, sp_before.committed);
        assert_eq!(sp.page_blocks, sp_before.page_blocks);
        assert_eq!(sp.preview, sp_before.preview);
        assert_eq!(r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap().in_use_slots(), sc_before);
        assert_eq!(r.stamp.preview_pools[StorageMode::ColorF32.index()].as_ref().unwrap().in_use_slots(), f32_before);
        assert!(!r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap().has_duplicate_free_slots());
        assert!(!r.stamp.preview_pools[StorageMode::ColorF32.index()].as_ref().unwrap().has_duplicate_free_slots());
    }

    let mut enc_sub = r.preview_encoder("refuse-second-alloc-submit");
    let sub_dmg = r.encode_stamp_batch(&mut enc_sub, &bp_p1, &p1_blue, true, view(extent), false).unwrap();
    assert!(sub_dmg.is_empty(), "refused growth on submit discards forecast damage");
    assert!(!r.stamp.frame_page_damage.contains_key(&tid));
    enc_sub.submit(&r.queue);
    complete(&r);
    r.stamp.reclaim_completed();
    {
        let a = r.stamp.active.as_ref().unwrap();
        assert!(!a.has_preview_state());
        assert_eq!(a.committed_slots, committed_before);
        let sp = a.second_pigment.as_ref().unwrap();
        assert_eq!(sp.committed, sp_before.committed);
        assert_eq!(sp.page_blocks, sp_before.page_blocks);
        assert!(sp.preview.is_empty());
        assert_eq!(r.stamp.preview_pools[StorageMode::Scalar.index()].as_mut().unwrap().in_use_slots(), 0);
        assert_eq!(r.stamp.preview_pools[StorageMode::ColorF32.index()].as_mut().unwrap().in_use_slots(), 0);
        assert!(!r.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().unwrap().has_duplicate_free_slots());
        assert!(!r.stamp.preview_pools[StorageMode::ColorF32.index()].as_ref().unwrap().has_duplicate_free_slots());
    }
    assert!(read_f32_slot(&r, &f32_buf0, sr0.slot).iter().all(|&px| px == pat0));
    assert!(read_f32_slot(&r, &f32_buf1, sr1.slot).iter().all(|&px| px == pat1));
    assert!(read_f32_slot(&r, &f32_buf2, sr_p2.slot).iter().all(|&px| px == pat_p2));
    assert_pixels_exact(&canonical_pixels(&mut r), &committed_px_before, "refused forecast keeps committed pixels");

    submit_ready(&mut r, FramePacket { dabs: &down_over_s0, dab_batches: std::slice::from_ref(&bp_down), ..packet(doc.scene(), extent) }).unwrap();
    complete(&r);
    let mut enc_cancel_disc = r.preview_encoder("cancel-discard");
    r.stamp.clear_preview_for_frame(enc_cancel_disc.submission());
    drop(enc_cancel_disc);
    r.stamp.reconcile_pools();
    assert_eq!(r.stamp.active.as_ref().unwrap().second_pigment.as_ref().unwrap().preview.len(), 2);

    let mut enc_cancel_sub = r.preview_encoder("cancel-submit");
    r.stamp.clear_preview_for_frame(enc_cancel_sub.submission());
    enc_cancel_sub.submit(&r.queue);
    complete(&r);
    r.stamp.reclaim_completed();
    assert!(r.stamp.active.as_ref().unwrap().second_pigment.as_ref().unwrap().preview.is_empty());
    assert_eq!(r.stamp.preview_pools[StorageMode::ColorF32.index()].as_mut().unwrap().in_use_slots(), 0);

    submit_ready(&mut r, FramePacket { dabs: &down_over_s0, dab_batches: std::slice::from_ref(&bp_down), ..packet(doc.scene(), extent) }).unwrap();
    complete(&r);
    let replace_dabs = [make_dab([32.0, 96.0], 14.0, red, 1.0, 1.0)];
    let b_rep = make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent);
    let mut enc_rep_disc = r.preview_encoder("replace-discard");
    r.encode_stamp_batch(&mut enc_rep_disc, &b_rep, &replace_dabs, false, view(extent), false).unwrap();
    drop(enc_rep_disc);
    r.stamp.reconcile_pools();
    assert_eq!(r.stamp.active.as_ref().unwrap().stroke_id, StrokeId(1));
    assert_eq!(r.stamp.active.as_ref().unwrap().second_pigment.as_ref().unwrap().committed.len(), 3);
    assert_eq!(r.stamp.active.as_ref().unwrap().second_pigment.as_ref().unwrap().preview.len(), 2);

    submit_ready(&mut r, FramePacket { dabs: &replace_dabs, dab_batches: &[b_rep], ..packet(doc.scene(), extent) }).unwrap();
    submit_settled(&mut r, FramePacket {
        dabs: &[],
        dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
        ..packet(doc.scene(), extent)
    });
    assert_all_pools_idle_and_unique(&mut r, "cancel and replace retire all pigment pools");

    let f32_color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc_f32 = doc_with_color(extent, f32_color);
    let tid_f32 = target(&doc_f32);
    let mut rf = WgpuRasterizer::new_native_headless(f32_color).unwrap();
    set_block_caps(&mut rf, &[(StorageMode::ColorF32, 16), (StorageMode::Scalar, 32)]);
    let mut fin_child = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    fin_child.rendering.alpha_threshold = 0.25;
    let mut both_f32_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    both_f32_style.stroke_color = Some([red[0], red[1], red[2]]);
    both_f32_style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
        style: fin_child,
        join: SecondBrushJoin::Normal,
        strength: 1.0,
    }));
    let hdr_f32 = [70000.0, 0.2, 0.9, 1.0];
    let both_dabs = [
        make_dab([32.0, 32.0], 14.0, red, 1.0, 1.0),
        make_dab([96.0, 32.0], 14.0, hdr_f32, 1.0, 1.0),
        marked([32.0, 32.0], green),
    ];
    let b_both = make_batch(tid_f32, 3, DabBatchKind::Persistent, true, false, 0, 3, both_f32_style.clone(), extent);
    let pkt_both = FramePacket { reset_layers: true, dabs: &both_dabs, dab_batches: &[b_both], ..packet(doc_f32.scene(), extent) };
    assert_eq!(
        rf.plan_stamp_extra_bytes(pkt_both),
        16 * StorageMode::ColorF32.slot_bytes(),
        "primary F32 + second_pigment F32 reserve separate 16-slot blocks on the same page",
    );
    submit_ready(&mut rf, pkt_both).unwrap();
    {
        let a = rf.stamp.active.as_ref().unwrap();
        assert_eq!(a.storage, StorageMode::ColorF32);
        assert!(a.second_needs_finish);
        assert!(!a.fields[SECOND_FINISHED].is_empty());
        assert!(a.page_blocks[StorageMode::ColorF32.index()].contains_key(&[0, 0]));
        let sp = a.second_pigment.as_ref().unwrap();
        assert!(sp.page_blocks.contains_key(&[0, 0]));
        assert_ne!(a.page_blocks[StorageMode::ColorF32.index()][&[0, 0]].0, sp.page_blocks[&[0, 0]].0);
        assert_eq!(rf.stamp.pools[StorageMode::ColorF32.index()].as_ref().unwrap().reserved_slots(), 32);
    }
    let active = rf.stamp.active.take().unwrap();
    rf.stamp.retire_stroke(active, None);
    assert_all_pools_idle_and_unique(&mut rf, "both F32 + finished child committed retire");

    let mut rf_prev = WgpuRasterizer::new_native_headless(f32_color).unwrap();
    submit_ready(&mut rf_prev, FramePacket { reset_layers: true, ..packet(doc_f32.scene(), extent) }).unwrap();
    let warm_req = make_batch(tid_f32, 1, DabBatchKind::Preview, true, false, 0, 3, both_f32_style.clone(), extent);
    let warm_req = DabBatch { stroke_id: StrokeId::transient(1), ..warm_req };
    let sec_st = second_accum_style(&both_f32_style, second_field(&both_f32_style, false).unwrap());
    pollster::block_on(rf_prev.compilation.prepare_all(
        rf_prev.pipelines.stamp.second_pipelines(StorageMode::ColorF32, 1 << accum_variant(&sec_st, false), true, style_resolve_route(&both_f32_style, false), false, true)
            .chain(rf_prev.pipelines.stamp.mode_pipelines_for(StorageMode::ColorF32, accum_variants(&both_f32_style, false), true, false, false)),
    )).unwrap();
    rf_prev.stamp.preview_pools[StorageMode::ColorF32.index()] = Some(SlotPool::with_initial_capacity(
        &rf_prev.device, &rf_prev.stamp.preview_tier, StorageMode::ColorF32, 3, 3,
    ));
    let two_prim_two_pig = [
        make_dab([32.0, 32.0], 14.0, red, 1.0, 1.0),
        make_dab([96.0, 32.0], 14.0, hdr_f32, 1.0, 1.0),
        marked([32.0, 32.0], green),
        marked([96.0, 32.0], green),
    ];
    let b_over = DabBatch { stroke_id: StrokeId::transient(2), dab_count: 4, ..warm_req.clone() };
    assert_ne!(
        rf_prev.preflight_stamp_preview(&b_over, &two_prim_two_pig, view(extent)),
        StampPreviewPreflight::Ready,
        "combined primary F32 (2) + pigment F32 (2) = 4 exceeds 3-slot cap even though each half alone fits",
    );
    assert_eq!(rf_prev.preflight_stamp_preview(&warm_req, &both_dabs, view(extent)), StampPreviewPreflight::Ready);
    let mut enc_t1 = rf_prev.preview_encoder("transient-both-f32");
    rf_prev.encode_stamp_batch(&mut enc_t1, &warm_req, &both_dabs, true, view(extent), false).unwrap();
    enc_t1.submit(&rf_prev.queue);
    complete(&rf_prev);
    assert_eq!(rf_prev.stamp.active.as_ref().unwrap().preview_slots.len(), 2);
    assert_eq!(rf_prev.stamp.active.as_ref().unwrap().second_pigment.as_ref().unwrap().preview.len(), 1);
    assert_eq!(rf_prev.stamp.active.as_ref().unwrap().preview_fields[SECOND_FINISHED].len(), 1);
    rf_prev.stamp.preview_pools[StorageMode::ColorF32.index()].as_mut().unwrap().max_slots = 3;
    assert_eq!(
        rf_prev.preflight_stamp_preview(&DabBatch { stroke_id: StrokeId::transient(3), ..warm_req }, &both_dabs, view(extent)),
        StampPreviewPreflight::Ready,
        "replacing submitted transient amendment reclaims combined 3 F32 slots once",
    );
    assert_ne!(
        rf_prev.preflight_stamp_preview(&b_over, &two_prim_two_pig, view(extent)),
        StampPreviewPreflight::Ready,
        "reclaiming 3 F32 slots once still refuses 4-slot combined demand before replacing amendment",
    );
    assert_eq!(rf_prev.stamp.active.as_ref().unwrap().stroke_id, StrokeId::transient(1));
    let active = rf_prev.stamp.active.take().unwrap();
    rf_prev.stamp.retire_stroke(active, None);
    assert_all_pools_idle_and_unique(&mut rf_prev, "transient both F32 + finished child retire");

    let mut rc = WgpuRasterizer::new_native_headless(sdr).unwrap();
    let contact_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let c_dabs = [make_dab([32.0, 32.0], 14.0, red, 1.0, 1.0)];
    submit_ready(&mut rc, FramePacket {
        reset_layers: true,
        dabs: &c_dabs,
        dab_batches: &[make_batch(tid, 9, DabBatchKind::Persistent, true, false, 0, 1, contact_style, extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    rc.stamp.record_contact_page_pigment([0, 0], [0.2, 0.4, 0.6]);
    assert_eq!(rc.stamp.active.as_ref().unwrap().page_pigments.get(&[0, 0]), Some(&[0.2, 0.4, 0.6]));
    assert!(rc.stamp.active.as_ref().unwrap().second_pigment.is_none());
    let active = rc.stamp.active.take().unwrap();
    rc.stamp.retire_stroke(active, None);
    assert_all_pools_idle_and_unique(&mut rc, "contact page_pigments preserved separately");
}

#[test]
fn second_pigment_unchanged_paths_keep_zero_f32_growth_and_exact_pixels() {
    let extent = [512u32, 256];
    let sdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, sdr);
    let tid = target(&doc);
    let red = [0.9, 0.1, 0.1, 1.0];
    let blue = [0.1, 0.2, 0.9, 1.0];

    for (label, join, strength, mark_child) in [
        ("solo", None, 0.0, false),
        ("zero_child", Some(SecondBrushJoin::Normal), 0.0, true),
        ("fixed_normal", Some(SecondBrushJoin::Normal), 1.0, false),
        ("multiply_join", Some(SecondBrushJoin::Multiply), 1.0, true),
        ("wash_join", Some(SecondBrushJoin::Wash), 1.0, true),
        ("darken_join", Some(SecondBrushJoin::Darken), 1.0, true),
        ("overlay_join", Some(SecondBrushJoin::Overlay), 1.0, true),
    ] {
        let mut r = WgpuRasterizer::new_native_headless(sdr).unwrap();
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.stroke_color = Some([red[0], red[1], red[2]]);
        if let Some(j) = join {
            style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
                style: stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
                join: j,
                strength,
            }));
        }
        let mut child_out = make_dab([96.0, 64.0], 14.0, if mark_child { blue } else { red }, 1.0, 1.0).as_second_tip();
        let mut child_in = make_dab([70.0, 64.0], 14.0, if mark_child { blue } else { red }, 1.0, 1.0).as_second_tip();
        if mark_child {
            child_out.live = child_out.live.with_base_colors(Some([blue, blue]));
            child_in.live = child_in.live.with_base_colors(Some([blue, blue]));
        }
        let dabs = if join.is_some() {
            vec![make_dab([64.0, 64.0], 14.0, red, 1.0, 1.0), child_in, child_out]
        } else {
            vec![make_dab([64.0, 64.0], 14.0, red, 1.0, 1.0)]
        };
        let b = make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style.clone(), extent);
        let pkt = FramePacket { reset_layers: true, dabs: &dabs, dab_batches: &[b], ..packet(doc.scene(), extent) };
        let _ = crate::test_support::take_stamp_dab_bytes();
        assert_eq!(r.plan_stamp_extra_bytes(pkt), 0, "{label}: zero extra bytes");
        submit_ready(&mut r, pkt).unwrap();
        let dab_bytes = crate::test_support::take_stamp_dab_bytes();
        assert!(dab_bytes.iter().all(|&(_, tail)| tail == 0), "{label}: scalar child keeps empty second tail");
        let a = r.stamp.active.as_ref().unwrap();
        assert!(a.second_pigment.is_none(), "{label}: no second_pigment owner");
        assert!(r.stamp.pools[StorageMode::ColorF32.index()].is_none(), "{label}: zero ColorF32 committed growth");
        assert!(r.stamp.preview_pools[StorageMode::ColorF32.index()].is_none(), "{label}: zero ColorF32 preview growth");

        let bp = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, dabs.len() as u32, style.clone(), extent);
        assert_eq!(r.preflight_stamp_preview(&bp, &dabs, view(extent)), StampPreviewPreflight::Ready, "{label}: preview ready");
        submit_ready(&mut r, FramePacket { dabs: &dabs, dab_batches: &[bp], ..packet(doc.scene(), extent) }).unwrap();
        assert!(r.stamp.active.as_ref().unwrap().second_pigment.is_none(), "{label}: no preview second_pigment");
        assert!(r.stamp.preview_pools[StorageMode::ColorF32.index()].is_none(), "{label}: zero preview ColorF32 pool");

        let px = canonical_pixels(&mut r);
        let out_px = pixel_at(&px, extent[0], 96, 64);
        if label == "fixed_normal" {
            assert!(out_px[3] > 0.1 && out_px[0] > out_px[2] * 3.0, "{label}: paints outside main in red");
        } else {
            assert_eq!(out_px[3], 0.0, "{label}: does not paint outside main");
        }
        let active = r.stamp.active.take().unwrap();
        r.stamp.retire_stroke(active, None);
        assert_all_pools_idle_and_unique(&mut r, label);
    }
}
