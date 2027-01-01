use super::*;
use crate::test_support::float_pixels;
use layer_core::authored::PaintBase;
use layer_core::color::source::rgba8_source;
use layer_core::color::{ColorReduction, TwoTone, TwoToneColors};
use layer_core::SecondBrushJoin;

fn srgb_encode_component(v: f32) -> f32 {
    let m = v.abs();
    if m <= 0.0031308 {
        v * 12.92
    } else {
        let p = m.powf(1.0 / 2.4);
        v.signum() * (p + 0.055 * (p - 1.0))
    }
}

fn cpu_working_encode(c: [f32; 4]) -> [f32; 4] {
    if c[3] <= 0.0 {
        return c;
    }
    [
        srgb_encode_component(c[0] / c[3]) * c[3],
        srgb_encode_component(c[1] / c[3]) * c[3],
        srgb_encode_component(c[2] / c[3]) * c[3],
        c[3],
    ]
}

fn cpu_color_tone(v: [f32; 4], tone: u32, luma: [f32; 3]) -> [f32; 4] {
    let kind = tone >> 20;
    if kind == 0 {
        return v;
    }
    let gray = v[0] * luma[0] + v[1] * luma[1] + v[2] * luma[2];
    if kind == 1 {
        return [gray, gray, gray, v[3]];
    }
    let encoded = ((tone >> 10) & 1023) as f32 / 1000.0;
    let threshold = if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    };
    let white = gray * 1.00001 >= threshold * v[3];
    let shown = v[3] > 0.0 && v[3] >= (tone & 1023) as f32 / 1000.0 && kind != if white { 3 } else { 4 };
    if shown {
        let c = if white { 1.0 } else { 0.0 };
        [c, c, c, 1.0]
    } else {
        [0.0; 4]
    }
}

fn encode_tone(reduction: Option<ColorReduction>) -> u32 {
    let thousandths = |v: f32| (v.clamp(0.0, 1.0) * 1000.0).round() as u32;
    match reduction {
        None => 0,
        Some(ColorReduction::Grayscale) => 1 << 20,
        Some(ColorReduction::TwoTone(t)) => {
            let kind = match t.colors {
                TwoToneColors::BlackWhite => 2,
                TwoToneColors::Black => 3,
                TwoToneColors::White => 4,
            };
            (kind << 20) | (thousandths(t.threshold) << 10) | thousandths(t.alpha_threshold)
        }
    }
}

fn make_rgba32f_base(r: &WgpuRasterizer, pixels: &[[f32; 4]]) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = r.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("reduce-box-base-f32"),
        size: wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let bytes: Vec<u8> = pixels.iter().flat_map(|p| p.iter().flat_map(|c| c.to_le_bytes())).collect();
    r.queue.write_texture(
        tex.as_image_copy(),
        &bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(PAGE_SIZE * 16), rows_per_image: Some(PAGE_SIZE) },
        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn make_rgba8_base(r: &WgpuRasterizer, rgba8: &[[u8; 4]]) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = r.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("reduce-box-base-u8"),
        size: wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let bytes: Vec<u8> = rgba8.iter().flat_map(|p| *p).collect();
    r.queue.write_texture(
        tex.as_image_copy(),
        &bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(PAGE_SIZE * 4), rows_per_image: Some(PAGE_SIZE) },
        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

#[allow(clippy::too_many_arguments)]
fn dispatch_resolve(
    r: &mut WgpuRasterizer,
    color: DocumentColor,
    tid: SourceTarget,
    page: [u32; 2],
    base: Option<&wgpu::TextureView>,
    region: ResolveRegion,
    prefill: Option<[f32; 4]>,
) -> Vec<[f32; 4]> {
    let [w, h] = region.size;
    let tex = r.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("reduce-box-out"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    if let Some(fill) = prefill {
        let bytes: Vec<u8> = (0..(w * h) as usize).flat_map(|_| fill.iter().flat_map(|c| c.to_le_bytes())).collect();
        r.queue.write_texture(
            tex.as_image_copy(),
            &bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 16), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let transfer = r.source_tiles.borrow_mut().prepare_transfer(&r.device, color.space).unwrap();
    let job = r.stamp.prepare_resolve_job(
        &r.empty_view,
        &transfer,
        r.native_edit.is_some(),
        color,
        tid,
        page,
        base,
        &view,
        0,
        false,
        region,
    ).expect("resolve job");
    assert_eq!(job.is_reduce_box(), region.reduce_shift >= 3);
    if region.reduce_shift >= 3 {
        let (sides, least) = if job.route == pipelines::ResolveRoute::Fast { ([8, 4, 2, 1, 1, 1], 64) } else { ([4, 2, 1, 1, 1, 1], 16) };
        let side = sides[region.reduce_shift as usize - 3];
        assert_eq!(job.dispatch, region.size.map(|length| length.div_ceil(side)), "every invocation adds up at least {least} pixels");
        assert_eq!(job.work(), u64::from(w * h) * 4u64.pow(region.reduce_shift), "the work estimate counts the pixels read");
    }
    pollster::block_on(r.compilation.prepare_all([job.pipeline(&r.pipelines.stamp)])).unwrap();
    let mut enc = submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: None });
    let prepared = r.stage_stamp_resolve_jobs(&mut enc, &[&job]).unwrap();
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        job.encode(&mut pass, &r.pipelines.stamp, &prepared[0], false);
    }
    r.uploads.finish(&enc);
    enc.submit(&r.queue);
    complete(r);
    float_pixels(r, &tex)
}

fn cpu_reduce(
    full: &[[f32; 4]],
    valid_size: [u32; 2],
    level: u32,
    perceptual: bool,
    tone: u32,
    space: RgbSpace,
) -> Vec<[f32; 4]> {
    let side = 1u32 << level;
    let [ow, oh] = [valid_size[0].div_ceil(side), valid_size[1].div_ceil(side)];
    let luma = space.to_xyz()[1].map(|v| v as f32);
    let mut out = vec![[0.0f32; 4]; (ow * oh) as usize];
    for oy in 0..oh {
        for ox in 0..ow {
            let x0 = ox * side;
            let y0 = oy * side;
            let x1 = (x0 + side).min(valid_size[0]);
            let y1 = (y0 + side).min(valid_size[1]);
            let mut sum = [0.0f64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let mut v = cpu_color_tone(full[(y * valid_size[0] + x) as usize], tone, luma);
                    if perceptual {
                        v = cpu_working_encode(v);
                    }
                    for (s, &c) in sum.iter_mut().zip(&v) {
                        *s += f64::from(c);
                    }
                }
            }
            let area = f64::from((x1 - x0) * (y1 - y0));
            out[(oy * ow + ox) as usize] = [
                (sum[0] / area) as f32,
                (sum[1] / area) as f32,
                (sum[2] / area) as f32,
                (sum[3] / area) as f32,
            ];
        }
    }
    out
}

fn assert_pixels_close(label: &str, got: &[[f32; 4]], expected: &[[f32; 4]], tol: f32) {
    assert_eq!(got.len(), expected.len(), "{label}: length mismatch");
    for (i, (a, e)) in got.iter().zip(expected).enumerate() {
        assert!(a.iter().zip(e).all(|(a, e)| (a - e).abs() <= tol), "{label} px[{i}]: got={a:?} expected={e:?}");
    }
}

#[allow(clippy::too_many_arguments)]
fn assert_levels_match_cpu(
    label: &str,
    r: &mut WgpuRasterizer,
    color: DocumentColor,
    tid: SourceTarget,
    page: [u32; 2],
    base: Option<&wgpu::TextureView>,
    valid_size: [u32; 2],
    perceptual: bool,
    tone: u32,
) {
    let full = dispatch_resolve(
        r,
        color,
        tid,
        page,
        base,
        ResolveRegion { size: valid_size, valid_size, ..ResolveRegion::full_page() },
        None,
    );
    for level in 3..=8u32 {
        let side = 1u32 << level;
        let out_size = [valid_size[0].div_ceil(side), valid_size[1].div_ceil(side)];
        let got = dispatch_resolve(
            r,
            color,
            tid,
            page,
            base,
            ResolveRegion {
                size: out_size,
                valid_size,
                reduce_shift: level,
                reduce_perceptual: perceptual,
                tone,
                ..ResolveRegion::full_page()
            },
            None,
        );
        let expected = cpu_reduce(&full, valid_size, level, perceptual, tone, color.space);
        assert_pixels_close(&format!("{label} L{level} perc={perceptual} tone={tone:#x}"), &got, &expected, 2e-4);
    }
}

fn pattern_base_f32() -> Vec<[f32; 4]> {
    (0..PAGE_SIZE * PAGE_SIZE).map(|i| {
        let (x, y) = (i % PAGE_SIZE, i / PAGE_SIZE);
        let a = if (x ^ y) & 1 != 0 { 0.85 } else { 0.5 };
        let r = ((x * 7 + y * 3) & 255) as f32 / 255.0;
        let g = ((x * 5 + y * 11) & 255) as f32 / 255.0;
        let b = (((x ^ y) * 13) & 255) as f32 / 255.0;
        [r * a, g * a, b * a, a]
    }).collect()
}

#[test]
fn reduce_box_routes_match_cpu_reduced_full_resolve_at_levels_3_to_8() {
    let extent = [PAGE_SIZE, PAGE_SIZE];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let view = crate::test_support::view(extent);
    let base_pixels = pattern_base_f32();

    for perceptual in [false, true] {
        let blend = if perceptual { BlendSpace::Perceptual } else { BlendSpace::Linear };

        let scalar_style = stamp_style(BrushAccumulation::Flow, 0.8, blend, BrushBlendMode::Normal);
        let scalar_dabs = [
            make_dab([88.0, 96.0], 54.0, [0.85, 0.22, 0.14, 1.0], 0.75, 0.7),
            make_dab([180.0, 172.0], 42.0, [0.85, 0.22, 0.14, 1.0], 0.65, 0.6),
        ];
        {
            let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
            let tid = target(&doc);
            let (_bt, bv) = make_rgba32f_base(&r, &base_pixels);
            submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &scalar_dabs, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, scalar_style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
            complete(&r);
            assert_levels_match_cpu("scalar_empty", &mut r, color, tid, [0, 0], None, extent, perceptual, 0);
            assert_levels_match_cpu("scalar_base", &mut r, color, tid, [0, 0], Some(&bv), extent, perceptual, 0);
        }

        let color_dabs = [
            make_dab([80.0, 92.0], 56.0, [0.9, 0.15, 0.1, 1.0], 0.8, 0.75),
            make_dab([148.0, 152.0], 52.0, [0.1, 0.75, 0.9, 1.0], 0.7, 0.65),
        ];
        {
            let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
            let tid = target(&doc);
            let (_bt, bv) = make_rgba32f_base(&r, &base_pixels);
            submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &color_dabs, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, scalar_style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
            complete(&r);
            assert_levels_match_cpu("color_sdr_empty", &mut r, color, tid, [0, 0], None, extent, perceptual, 0);
            assert_levels_match_cpu("color_sdr_base", &mut r, color, tid, [0, 0], Some(&bv), extent, perceptual, 0);
        }

        {
            let mut brush = stamp_brush(DefaultBrushPreset::OpaqueGouache);
            brush.diameter = 96.0;
            brush.grain = None;
            let mut wet_style = DabStyle::for_brush(&brush, StrokeTool::Brush);
            wet_style.blend_space = blend;
            let wet_dabs: Vec<Dab> = [
                ([76.0, 84.0], [0.16, 0.34, 0.86, 1.0]),
                ([156.0, 168.0], [0.88, 0.42, 0.12, 1.0]),
            ].into_iter().map(|(c, col)| {
                let mut d = make_dab(c, 48.0, col, 0.8, 0.85);
                d.dilution = wet_style.wet_mix.dilution;
                d.material = [0.0, 0.8, 1.0, 0.0];
                d
            }).collect();
            let mut doc = doc_with_color(extent, color);
            doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend = blend;
            paint_mut(&mut doc).base = Some(PaintBase::new(rgba8_source(extent, |x, y| [(x * 7) as u8, (y * 11) as u8, ((x ^ y) * 5) as u8, 220]).into()));
            let tid = target(&doc);
            let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
            let (_bt, bv) = make_rgba32f_base(&r, &base_pixels);
            submit_settled(&mut r, FramePacket { view, blend_space: blend, composite_all: true, ..packet(doc.scene(), extent) });
            submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &wet_dabs, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, wet_dabs.len() as u32, wet_style, extent)], ..packet(doc.scene(), extent) }).unwrap();
            complete(&r);
            assert_levels_match_cpu("wet", &mut r, color, tid, [0, 0], Some(&bv), extent, perceptual, 0);
        }

        for separate_edge in [false, true] {
            let mut direct_style = ordered_tip::ordered(BrushAccumulation::Gradual);
            direct_style.blend_space = blend;
            direct_style.recursive_mixing = true;
            if separate_edge {
                direct_style.rendering.wet_edge = 0.6;
                direct_style.rendering.burnt_edge = 0.4;
            }
            let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
            let tid = target(&doc);
            let (_bt, bv) = make_rgba32f_base(&r, &base_pixels);
            submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &color_dabs, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, direct_style, extent)], ..packet(doc.scene(), extent) }).unwrap();
            complete(&r);
            let name = if separate_edge { "ordered_direct" } else { "ordered_packed" };
            assert_levels_match_cpu(name, &mut r, color, tid, [0, 0], Some(&bv), extent, perceptual, 0);
        }

        {
            let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
            let tid = target(&doc);
            let (_bt, bv) = make_rgba32f_base(&r, &base_pixels);
            let tip = second_tip_image(&mut r, "test:rb-second", |d| ((1.0 - d).clamp(0.0, 1.0) * 255.0) as u8);
            let mut sec_style = second_tip_style(SecondBrushJoin::LinearHeight, 0.85, tip);
            sec_style.blend_space = blend;
            sec_style.rendering.wet_edge = 0.6;
            let dabs = [
                make_dab([96.0, 108.0], 52.0, [0.8, 0.25, 0.15, 1.0], 0.8, 0.8),
                second_hit(108.0, 100.0, 44.0),
            ];
            submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &dabs, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, sec_style, extent)], ..packet(doc.scene(), extent) }).unwrap();
            complete(&r);
            assert_levels_match_cpu("second_edged", &mut r, color, tid, [0, 0], Some(&bv), extent, perceptual, 0);
        }
    }
}

#[test]
fn reduce_box_half_eraser_over_checker_matches_cpu_perceptual_and_linear() {
    let extent = [1024u32, 1024];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let view = crate::test_support::view(extent);
    let checker: Vec<[f32; 4]> = (0..PAGE_SIZE * PAGE_SIZE).map(|i| {
        let (x, y) = (i % PAGE_SIZE, i / PAGE_SIZE);
        if ((x ^ y) & 1) == 0 { [0.0, 0.0, 0.0, 1.0] } else { [1.0, 1.0, 1.0, 1.0] }
    }).collect();

    for perceptual in [false, true] {
        let blend = if perceptual { BlendSpace::Perceptual } else { BlendSpace::Linear };
        let mut style = stamp_style(BrushAccumulation::Flow, 0.5, blend, BrushBlendMode::Normal);
        style.mode = DabMode::Erase;
        style.diameter = 512.0;

        {
            let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
            let tid = target(&doc);
            let (_bt, bv) = make_rgba32f_base(&r, &checker);
            let dabs = [make_dab([128.0, 128.0], 256.0, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0)];
            submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &dabs, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
            complete(&r);
            assert_levels_match_cpu("committed_erase_checker", &mut r, color, tid, [0, 0], Some(&bv), [PAGE_SIZE; 2], perceptual, 0);
        }

        for shift in [2u32, 3, 4] {
            let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
            let tid = target(&doc);
            let (_bt, bv) = make_rgba32f_base(&r, &checker);
            let committed = [make_dab([896.0, 896.0], 32.0, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0)];
            submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &committed, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
            let tip = resolve_tip_source(&mut r, &style).unwrap();
            let (gv, ge, pg, rel, _, _, sm) = resolve_grain_source(&r, &style).unwrap();
            let prev_dab = make_dab([128.0, 128.0], 256.0, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0);
            let pb = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent);
            let mut enc = submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: None });
            r.encode_display_preview_batch(&mut enc, &pb, &[prev_dab], shift, gv, ge, pg, rel, sm, &tip).unwrap();
            r.uploads.finish(&enc);
            enc.submit(&r.queue);
            complete(&r);
            assert_levels_match_cpu(&format!("preview_erase_checker_s{shift}"), &mut r, color, tid, [0, 0], Some(&bv), [PAGE_SIZE; 2], perceptual, 0);
            let l8 = dispatch_resolve(
                &mut r,
                color,
                tid,
                [0, 0],
                Some(&bv),
                ResolveRegion { size: [1, 1], valid_size: [PAGE_SIZE; 2], reduce_shift: 8, reduce_perceptual: perceptual, ..ResolveRegion::full_page() },
                None,
            )[0];
            assert!((l8[0] - 64.0 / 255.0).abs() < 1e-5 && (l8[3] - 128.0 / 255.0).abs() < 1e-5, "perc={perceptual} shift={shift} l8={l8:?}");
        }
    }
}

fn submit_tip(r: &mut WgpuRasterizer, tid: SourceTarget, style: &DabStyle, dabs: &[Dab], shift: u32, extent: [u32; 2]) {
    let tip = resolve_tip_source(r, style).unwrap();
    let (gv, ge, pg, rel, _, _, sm) = resolve_grain_source(r, style).unwrap();
    let batch = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, dabs.len() as u32, style.clone(), extent);
    let mut enc = submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: None });
    r.encode_display_preview_batch(&mut enc, &batch, dabs, shift, gv, ge, pg, rel, sm, &tip).unwrap();
    r.uploads.finish(&enc);
    enc.submit(&r.queue);
    complete(r);
}

#[test]
fn reduce_box_counts_the_document_beside_a_moved_layers_edge_as_transparent() {
    let extent = [1025u32, 1024];
    let (page, valid_size) = ([4u32, 1], [PAGE_SIZE; 2]);
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    for perceptual in [false, true] {
        let blend = if perceptual { BlendSpace::Perceptual } else { BlendSpace::Linear };
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, blend, BrushBlendMode::Normal);
        style.diameter = 512.0;
        let edge = [1024.0, 300.0];
        for tip_shift in [None, Some(2u32), Some(4)] {
            let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
            let tid = target(&doc);
            let paint = [make_dab(edge, 120.0, [0.9, 0.15, 0.1, 1.0], 1.0, 1.0)];
            submit_ready(&mut r, FramePacket { view: crate::test_support::view(extent), blend_space: blend, dabs: &paint, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
            complete(&r);
            if let Some(shift) = tip_shift {
                submit_tip(&mut r, tid, &style, &[make_dab([1024.0, 420.0], 120.0, [0.9, 0.15, 0.1, 1.0], 1.0, 1.0)], shift, extent);
            }
            assert_levels_match_cpu(&format!("moved_edge_{tip_shift:?}"), &mut r, color, tid, page, None, valid_size, perceptual, 0);
            let first = dispatch_resolve(&mut r, color, tid, page, None,
                ResolveRegion { size: [32; 2], valid_size, reduce_shift: 3, reduce_perceptual: perceptual, ..ResolveRegion::full_page() }, None);
            let beside_center = first[((edge[1] as u32 - 256) / 8 * 32) as usize];
            assert!((beside_center[3] - 0.125).abs() < 2e-3, "one painted column of eight: {beside_center:?}");
        }
    }
}

#[test]
fn reduce_box_predicted_tip_alone_and_over_paint_at_levels_3_to_8() {
    let extent = [1024u32, 1024];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let view = crate::test_support::view(extent);
    let base_pixels = pattern_base_f32();

    for (rule, color_sdr, perceptual) in [
        (BrushAccumulation::Flow, false, false),
        (BrushAccumulation::Max, false, true),
        (BrushAccumulation::Flow, true, false),
        (BrushAccumulation::Flow, true, true),
    ] {
        let blend = if perceptual { BlendSpace::Perceptual } else { BlendSpace::Linear };
        let mut style = stamp_style(rule, 0.8, blend, BrushBlendMode::Normal);
        style.diameter = 512.0;
        let committed: Vec<Dab> = if color_sdr {
            vec![
                make_dab([120.0, 120.0], 80.0, [0.9, 0.15, 0.1, 1.0], 0.7, 0.6),
                make_dab([150.0, 120.0], 70.0, [0.1, 0.8, 0.2, 1.0], 0.7, 0.6),
            ]
        } else {
            vec![make_dab([120.0, 120.0], 80.0, [0.9, 0.15, 0.1, 1.0], 0.7, 0.6)]
        };
        let preview_dabs = [
            make_dab([140.0, 140.0], 180.0, if color_sdr { [0.15, 0.25, 0.95, 1.0] } else { [0.9, 0.15, 0.1, 1.0] }, 0.75, 0.4),
            make_dab([640.0, 640.0], 180.0, if color_sdr { [0.15, 0.25, 0.95, 1.0] } else { [0.9, 0.15, 0.1, 1.0] }, 0.75, 0.4),
        ];
        for shift in [2u32, 3, 4] {
            let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
            let tid = target(&doc);
            let (_bt, bv) = make_rgba32f_base(&r, &base_pixels);
            submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &committed, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, committed.len() as u32, style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
            submit_tip(&mut r, tid, &style, &preview_dabs, shift, extent);
            for (tag, page) in [("over_paint", [0u32, 0]), ("tip_alone", [2, 2])] {
                assert_levels_match_cpu(&format!("{tag}_{rule:?}_sdr{color_sdr}_s{shift}_empty"), &mut r, color, tid, page, None, [PAGE_SIZE; 2], perceptual, 0);
                assert_levels_match_cpu(&format!("{tag}_{rule:?}_sdr{color_sdr}_s{shift}_base"), &mut r, color, tid, page, Some(&bv), [PAGE_SIZE; 2], perceptual, 0);
            }
        }
    }
}

#[test]
fn reduce_box_partial_edge_257x259_and_far_corner_slots_at_levels_7_and_8() {
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let base_pixels = pattern_base_f32();

    let extent = [257u32, 259];
    let view = crate::test_support::view(extent);
    for perceptual in [false, true] {
        let blend = if perceptual { BlendSpace::Perceptual } else { BlendSpace::Linear };
        let style = stamp_style(BrushAccumulation::Flow, 0.85, blend, BrushBlendMode::Normal);
        let dabs = [
            make_dab([250.0, 252.0], 48.0, [0.88, 0.25, 0.12, 1.0], 0.8, 0.5),
            make_dab([120.0, 257.0], 36.0, [0.15, 0.72, 0.88, 1.0], 0.75, 0.5),
        ];
        let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
        let tid = target(&doc);
        let (_bt, bv) = make_rgba32f_base(&r, &base_pixels);
        submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &dabs, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style, extent)], ..packet(doc.scene(), extent) }).unwrap();
        complete(&r);
        for (page, valid_size) in [([0u32, 0], [256u32, 256]), ([1, 0], [1, 256]), ([0, 1], [256, 3]), ([1, 1], [1, 3])] {
            assert_levels_match_cpu(&format!("edge257x259_{page:?}_empty"), &mut r, color, tid, page, None, valid_size, perceptual, 0);
            assert_levels_match_cpu(&format!("edge257x259_{page:?}_base"), &mut r, color, tid, page, Some(&bv), valid_size, perceptual, 0);
        }
    }

    let full_extent = [PAGE_SIZE, PAGE_SIZE];
    let full_view = crate::test_support::view(full_extent);
    for (name, make_style) in [
        ("scalar_fast", Box::new(|b| stamp_style(BrushAccumulation::Flow, 0.9, b, BrushBlendMode::Normal)) as Box<dyn Fn(BlendSpace) -> DabStyle>),
        ("ordered_direct", Box::new(|b| {
            let mut s = ordered_tip::ordered(BrushAccumulation::Gradual);
            s.blend_space = b;
            s.recursive_mixing = true;
            s
        })),
    ] {
        for perceptual in [false, true] {
            let blend = if perceptual { BlendSpace::Perceptual } else { BlendSpace::Linear };
            let style = make_style(blend);
            let dabs = [make_dab([224.0, 224.0], 18.0, [0.92, 0.18, 0.32, 1.0], 0.9, 0.8)];
            let (doc, mut r) = (doc_with_color(full_extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
            let tid = target(&doc);
            let (_bt, bv) = make_rgba32f_base(&r, &base_pixels);
            submit_ready(&mut r, FramePacket { view: full_view, blend_space: blend, dabs: &dabs, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style, full_extent)], ..packet(doc.scene(), full_extent) }).unwrap();
            complete(&r);
            for (tag, base_opt) in [("empty", None), ("base", Some(&bv))] {
                let full = dispatch_resolve(&mut r, color, tid, [0, 0], base_opt, ResolveRegion::full_page(), None);
                for level in [7u32, 8] {
                    let side = 1u32 << level;
                    let out_size = [PAGE_SIZE / side; 2];
                    let got = dispatch_resolve(
                        &mut r,
                        color,
                        tid,
                        [0, 0],
                        base_opt,
                        ResolveRegion { size: out_size, valid_size: full_extent, reduce_shift: level, reduce_perceptual: perceptual, ..ResolveRegion::full_page() },
                        None,
                    );
                    let expected = cpu_reduce(&full, full_extent, level, perceptual, 0, color.space);
                    assert_pixels_close(&format!("far_corner_{name}_{tag}_L{level}_p{perceptual}"), &got, &expected, 2e-4);
                    let corner = *got.last().unwrap();
                    assert!(corner[3] > 0.0, "far_corner_{name}_{tag}_L{level} must reflect slot [3,3]");
                }
            }
        }
    }
}

#[test]
fn reduce_box_all_color_tones_match_cpu_at_levels_3_to_8() {
    let extent = [PAGE_SIZE, PAGE_SIZE];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let view = crate::test_support::view(extent);
    let base_pixels = pattern_base_f32();
    let tones = [
        ColorReduction::Grayscale,
        ColorReduction::TwoTone(TwoTone { colors: TwoToneColors::BlackWhite, threshold: 0.45, alpha_threshold: 0.25 }),
        ColorReduction::TwoTone(TwoTone { colors: TwoToneColors::Black, threshold: 0.45, alpha_threshold: 0.25 }),
        ColorReduction::TwoTone(TwoTone { colors: TwoToneColors::White, threshold: 0.45, alpha_threshold: 0.25 }),
    ];

    for perceptual in [false, true] {
        let blend = if perceptual { BlendSpace::Perceptual } else { BlendSpace::Linear };
        let style = stamp_style(BrushAccumulation::Flow, 0.85, blend, BrushBlendMode::Normal);
        let dabs = [
            make_dab([96.0, 96.0], 64.0, [0.95, 0.2, 0.1, 1.0], 0.85, 0.6),
            make_dab([176.0, 168.0], 56.0, [0.1, 0.9, 0.25, 1.0], 0.85, 0.6),
        ];
        let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
        let tid = target(&doc);
        let (_bt, bv) = make_rgba32f_base(&r, &base_pixels);
        submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &dabs, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style, extent)], ..packet(doc.scene(), extent) }).unwrap();
        complete(&r);
        for reduction in tones {
            let tone = encode_tone(Some(reduction));
            assert_levels_match_cpu(&format!("tone_{reduction:?}"), &mut r, color, tid, [0, 0], Some(&bv), extent, perceptual, tone);
        }
    }

    let wide = [1024u32, 1024];
    for reduction in tones {
        let mut doc = doc_with_color(wide, color);
        occurrence_mut(&mut doc).color_reduction = Some(reduction);
        let tid = target(&doc);
        let mut v4 = crate::test_support::view([64, 64]);
        v4.document_to_surface = [0.0625, 0.0, 0.0, 0.0625, 0.0, 0.0];
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        CanvasRenderer::set_navigator_visible(&mut r, false);
        submit_settled(&mut r, FramePacket { view: v4, composite_all: true, ..packet(doc.scene(), wide) });
        let style = stamp_style(BrushAccumulation::Flow, 0.85, BlendSpace::Perceptual, BrushBlendMode::Normal);
        let dabs = [make_dab([512.0, 512.0], 200.0, [0.9, 0.4, 0.2, 1.0], 0.85, 0.7)];
        submit_ready(&mut r, FramePacket { view: v4, dabs: &dabs, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style, wide)], ..packet(doc.scene(), wide) }).unwrap();
        complete(&r);
        assert_eq!(r.scene.as_ref().unwrap().pool_bytes(), 0, "{reduction:?} L4 must use zero scratch");
    }
}

#[test]
fn reduce_box_cold_and_warm_base_match_bit_for_bit_and_cpu() {
    let extent = [PAGE_SIZE, PAGE_SIZE];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let view = crate::test_support::view(extent);
    let raw_u8: Vec<[u8; 4]> = (0..PAGE_SIZE * PAGE_SIZE).map(|i| {
        let (x, y) = (i % PAGE_SIZE, i / PAGE_SIZE);
        [((x * 7 + 13) & 255) as u8, ((y * 11 + 29) & 255) as u8, (((x ^ y) * 5 + 7) & 255) as u8, 220]
    }).collect();
    let decode_srgb = |u: u8| -> f32 {
        let s = f32::from(u) / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    let warm_f32: Vec<[f32; 4]> = raw_u8.iter().map(|&[r, g, b, a]| {
        let af = f32::from(a) / 255.0;
        [decode_srgb(r) * af, decode_srgb(g) * af, decode_srgb(b) * af, af]
    }).collect();

    for perceptual in [false, true] {
        let blend = if perceptual { BlendSpace::Perceptual } else { BlendSpace::Linear };
        let style = stamp_style(BrushAccumulation::Flow, 0.8, blend, BrushBlendMode::Normal);
        let dabs = [make_dab([112.0, 128.0], 72.0, [0.2, 0.65, 0.9, 1.0], 0.8, 0.7)];
        let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
        let tid = target(&doc);
        let (_ct, cold_v) = make_rgba8_base(&r, &raw_u8);
        let (_wt, warm_v) = make_rgba32f_base(&r, &warm_f32);
        submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &dabs, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style, extent)], ..packet(doc.scene(), extent) }).unwrap();
        complete(&r);

        let full_cold = dispatch_resolve(&mut r, color, tid, [0, 0], Some(&cold_v), ResolveRegion::full_page(), None);
        for level in 3..=8u32 {
            let side = 1u32 << level;
            let region = ResolveRegion { size: [PAGE_SIZE / side; 2], valid_size: extent, reduce_shift: level, reduce_perceptual: perceptual, ..ResolveRegion::full_page() };
            let got_cold = dispatch_resolve(&mut r, color, tid, [0, 0], Some(&cold_v), region, None);
            let got_warm = dispatch_resolve(&mut r, color, tid, [0, 0], Some(&warm_v), region, None);
            assert_pixels_close(&format!("cold_vs_warm_L{level}_p{perceptual}"), &got_cold, &got_warm, 1e-5);
            let expected = cpu_reduce(&full_cold, extent, level, perceptual, 0, color.space);
            assert_pixels_close(&format!("cold_vs_cpu_L{level}_p{perceptual}"), &got_cold, &expected, 2e-4);
        }
    }
}

#[test]
fn reduce_box_partial_dirty_mask_preserves_untouched_output_pixels() {
    let extent = [PAGE_SIZE, PAGE_SIZE];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let view = crate::test_support::view(extent);
    let base_pixels = pattern_base_f32();
    let sentinel = [0.125f32, 0.375, 0.625, 0.875];
    let sentinel_bits = sentinel.map(f32::to_bits);

    for (name, tone) in [("fast", 0u32), ("toned", encode_tone(Some(ColorReduction::Grayscale)))] {
        let style = stamp_style(BrushAccumulation::Flow, 0.85, BlendSpace::Perceptual, BrushBlendMode::Normal);
        let dabs = [
            make_dab([32.0, 32.0], 24.0, [0.9, 0.15, 0.1, 1.0], 0.9, 0.8),
            make_dab([224.0, 224.0], 24.0, [0.1, 0.25, 0.9, 1.0], 0.9, 0.8),
        ];
        let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
        let tid = target(&doc);
        let (_bt, bv) = make_rgba32f_base(&r, &base_pixels);
        submit_ready(&mut r, FramePacket { view, blend_space: BlendSpace::Perceptual, dabs: &dabs, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style, extent)], ..packet(doc.scene(), extent) }).unwrap();
        complete(&r);

        let full = dispatch_resolve(&mut r, color, tid, [0, 0], Some(&bv), ResolveRegion::full_page(), None);

        for (level, slot_mask) in [(3u32, (1u16 << 0) | (1 << 15)), (4, 1 << 15), (6, 1 << 5), (7, 1 << 15), (7, 1 << 5), (8, 1 << 15)] {
            let side = 1u32 << level;
            let out_side = PAGE_SIZE / side;
            let got = dispatch_resolve(
                &mut r,
                color,
                tid,
                [0, 0],
                Some(&bv),
                ResolveRegion { size: [out_side; 2], valid_size: extent, reduce_shift: level, reduce_perceptual: true, slot_mask, tone, ..ResolveRegion::full_page() },
                Some(sentinel),
            );
            let expected = cpu_reduce(&full, extent, level, true, tone, color.space);
            let mut updated = 0usize;
            let mut preserved = 0usize;
            for oy in 0..out_side {
                for ox in 0..out_side {
                    let x0 = (ox * side) >> 6;
                    let y0 = (oy * side) >> 6;
                    let x1 = ((ox * side + side - 1) >> 6).min(3);
                    let y1 = ((oy * side + side - 1) >> 6).min(3);
                    let mut box_mask = 0u16;
                    for sy in y0..=y1 {
                        for sx in x0..=x1 {
                            box_mask |= 1u16 << (sy * 4 + sx);
                        }
                    }
                    let idx = (oy * out_side + ox) as usize;
                    if (slot_mask & box_mask) != 0 {
                        assert_pixels_close(&format!("{name}_dirty_L{level}_m{slot_mask:#x}_({ox},{oy})"), &[got[idx]], &[expected[idx]], 2e-4);
                        updated += 1;
                    } else {
                        assert_eq!(got[idx].map(f32::to_bits), sentinel_bits, "{name}_untouched_L{level}_m{slot_mask:#x}_({ox},{oy})");
                        preserved += 1;
                    }
                }
            }
            assert!(updated > 0);
            if level < 8 {
                assert!(preserved > 0);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn assert_levels_1_to_8_match_cpu(
    label: &str,
    r: &mut WgpuRasterizer,
    color: DocumentColor,
    tid: SourceTarget,
    page: [u32; 2],
    base: Option<&wgpu::TextureView>,
    valid_size: [u32; 2],
    perceptual: bool,
) {
    assert_levels_match_cpu(label, r, color, tid, page, base, valid_size, perceptual, 0);
    let full = dispatch_resolve(
        r,
        color,
        tid,
        page,
        base,
        ResolveRegion { size: valid_size, valid_size, ..ResolveRegion::full_page() },
        None,
    );
    for level in 1..=2u32 {
        let side = 1u32 << level;
        let out_size = [valid_size[0].div_ceil(side), valid_size[1].div_ceil(side)];
        let got = dispatch_resolve(
            r,
            color,
            tid,
            page,
            base,
            ResolveRegion {
                size: out_size,
                valid_size,
                reduce_shift: level,
                reduce_perceptual: perceptual,
                ..ResolveRegion::full_page()
            },
            None,
        );
        let expected = cpu_reduce(&full, valid_size, level, perceptual, 0, color.space);
        assert_pixels_close(&format!("{label} L{level} perc={perceptual}"), &got, &expected, 2e-4);
    }
}

#[test]
fn reduce_box_mixed_pages_seams_child_only_edge_and_partial_rebuild() {
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let base_pixels = pattern_base_f32();

    for perceptual in [false, true] {
        let blend = if perceptual { BlendSpace::Perceptual } else { BlendSpace::Linear };
        let extent = [1025u32, 1024];
        let view = crate::test_support::view(extent);
        let mut style = stamp_style(BrushAccumulation::Flow, 0.85, blend, BrushBlendMode::Normal);
        style.diameter = 512.0;
        let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
        let tid = target(&doc);
        let (_bt, bv) = make_rgba32f_base(&r, &base_pixels);
        r.stamp.pools[StorageMode::Scalar.index()] = Some(BlockPool::with_max_slots(&r.device, &r.raster_tiers.paint, StorageMode::Scalar, 16));
        r.stamp.pools[StorageMode::ColorSdr.index()] = Some(BlockPool::with_max_slots(&r.device, &r.raster_tiers.paint, StorageMode::ColorSdr, 16));
        let red_init = [
            make_dab([224.0, 224.0], 24.0, [0.9, 0.15, 0.1, 1.0], 0.8, 0.7),
            make_dab([320.0, 128.0], 64.0, [0.9, 0.15, 0.1, 1.0], 0.8, 0.7),
            make_dab([1024.0, 300.0], 96.0, [0.9, 0.15, 0.1, 1.0], 0.8, 0.7),
        ];
        submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &red_init, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 3, style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
        let blue_p1 = [make_dab([400.0, 128.0], 64.0, [0.1, 0.25, 0.9, 1.0], 0.8, 0.7)];
        submit_ready(&mut r, FramePacket { view, blend_space: blend, dabs: &blue_p1, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
        assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([0, 0]), Some(StorageMode::Scalar));
        assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([1, 0]), Some(StorageMode::ColorSdr));
        submit_tip(&mut r, tid, &style, &[make_dab([384.0, 192.0], 120.0, [0.1, 0.8, 0.2, 1.0], 0.75, 0.4)], 3, extent);
        for (tag, page) in [("mixed_far_corner_scalar", [0u32, 0]), ("mixed_color_preview", [1, 0])] {
            assert_levels_1_to_8_match_cpu(tag, &mut r, color, tid, page, None, [PAGE_SIZE; 2], perceptual);
            assert_levels_1_to_8_match_cpu(&format!("{tag}_base"), &mut r, color, tid, page, Some(&bv), [PAGE_SIZE; 2], perceptual);
        }
        assert_levels_1_to_8_match_cpu("mixed_moved_edge_scalar", &mut r, color, tid, [4, 1], None, [PAGE_SIZE; 2], perceptual);
        assert_levels_1_to_8_match_cpu("mixed_moved_edge_scalar_base", &mut r, color, tid, [4, 1], Some(&bv), [1, PAGE_SIZE], perceptual);

        let extent_r = [512u32, 256];
        let view_r = crate::test_support::view(extent_r);
        let (doc_r, mut rr) = (doc_with_color(extent_r, color), WgpuRasterizer::new_native_headless(color).unwrap());
        let tid_r = target(&doc_r);
        let (_btr, bvr) = make_rgba32f_base(&rr, &base_pixels);
        let tip_r = second_tip_image(&mut rr, "test:rb-mixed-reduced-tip", |d| {
            let t = (1.0 - d * d).clamp(0.0, 1.0);
            ((t * t * t) * 255.0).round() as u8
        });
        let mut red_style = stamp_style(BrushAccumulation::Flow, 1.0, blend, BrushBlendMode::Normal);
        red_style.tip = tip_r;
        rr.stamp.pools[StorageMode::ReducedSingle.index()] = Some(BlockPool::with_max_slots(&rr.device, &rr.raster_tiers.paint, StorageMode::ReducedSingle, 16));
        rr.stamp.pools[StorageMode::ColorSdr.index()] = Some(BlockPool::with_max_slots(&rr.device, &rr.raster_tiers.paint, StorageMode::ColorSdr, 16));
        let red_dabs = [
            make_dab([180.0, 128.0], 112.0, [0.85, 0.2, 0.15, 1.0], 0.025, 0.5),
            make_dab([332.0, 128.0], 112.0, [0.85, 0.2, 0.15, 1.0], 0.025, 0.5),
        ];
        submit_ready(&mut rr, FramePacket { view: view_r, blend_space: blend, dabs: &red_dabs, dab_batches: &[make_batch(tid_r, 1, DabBatchKind::Persistent, true, false, 0, 2, red_style.clone(), extent_r)], ..packet(doc_r.scene(), extent_r) }).unwrap();
        assert_eq!(rr.stamp.active.as_ref().unwrap().storage, StorageMode::ReducedSingle);
        let blue_r = [make_dab([352.0, 128.0], 48.0, [0.1, 0.25, 0.9, 1.0], 0.5, 0.5)];
        submit_ready(&mut rr, FramePacket { view: view_r, blend_space: blend, dabs: &blue_r, dab_batches: &[make_batch(tid_r, 1, DabBatchKind::Persistent, false, false, 0, 1, red_style, extent_r)], ..packet(doc_r.scene(), extent_r) }).unwrap();
        assert_eq!(rr.stamp.active.as_ref().unwrap().page_primary_mode([0, 0]), Some(StorageMode::ReducedSingle));
        assert_eq!(rr.stamp.active.as_ref().unwrap().page_primary_mode([1, 0]), Some(StorageMode::ColorSdr));
        for (tag, page) in [("mixed_reduced_seam_p0", [0u32, 0]), ("mixed_reduced_seam_p1", [1, 0])] {
            assert_levels_1_to_8_match_cpu(tag, &mut rr, color, tid_r, page, Some(&bvr), [PAGE_SIZE; 2], perceptual);
        }

        let extent2 = [768u32, 256];
        let view2 = crate::test_support::view(extent2);
        let (doc2, mut r2) = (doc_with_color(extent2, color), WgpuRasterizer::new_native_headless(color).unwrap());
        let tid2 = target(&doc2);
        let (_bt2, bv2) = make_rgba32f_base(&r2, &base_pixels);
        let tip = second_tip_image(&mut r2, "test:rb-mixed-second", |d| ((1.0 - d).clamp(0.0, 1.0) * 255.0) as u8);
        let mut sec_style = second_tip_style(SecondBrushJoin::Normal, 0.85, tip);
        sec_style.blend_space = blend;
        let sec_dabs = [
            make_dab([32.0, 32.0], 36.0, [0.9, 0.15, 0.1, 1.0], 0.8, 0.7),
            make_dab([288.0, 32.0], 36.0, [0.9, 0.15, 0.1, 1.0], 0.8, 0.7),
            second_hit(544.0, 32.0, 36.0),
        ];
        submit_ready(&mut r2, FramePacket { view: view2, blend_space: blend, dabs: &sec_dabs, dab_batches: &[make_batch(tid2, 1, DabBatchKind::Persistent, true, false, 0, 3, sec_style.clone(), extent2)], ..packet(doc2.scene(), extent2) }).unwrap();
        let sec_blue = [make_dab([352.0, 96.0], 36.0, [0.1, 0.25, 0.9, 1.0], 0.8, 0.7)];
        submit_ready(&mut r2, FramePacket { view: view2, blend_space: blend, dabs: &sec_blue, dab_batches: &[make_batch(tid2, 1, DabBatchKind::Persistent, false, false, 0, 1, sec_style, extent2)], ..packet(doc2.scene(), extent2) }).unwrap();
        for (tag, page) in [("mixed_sec_scalar", [0u32, 0]), ("mixed_sec_color", [1, 0]), ("mixed_sec_child_only", [2, 0])] {
            assert_levels_1_to_8_match_cpu(tag, &mut r2, color, tid2, page, Some(&bv2), [PAGE_SIZE; 2], perceptual);
        }

        let edge_ext = [257u32, 259];
        let edge_view = crate::test_support::view(edge_ext);
        let (doc3, mut r3) = (doc_with_color(edge_ext, color), WgpuRasterizer::new_native_headless(color).unwrap());
        let tid3 = target(&doc3);
        let (_bt3, bv3) = make_rgba32f_base(&r3, &base_pixels);
        let edge_style = stamp_style(BrushAccumulation::Flow, 0.85, blend, BrushBlendMode::Normal);
        let edge_red = [
            make_dab([64.0, 64.0], 36.0, [0.9, 0.2, 0.1, 1.0], 0.8, 0.6),
            make_dab([250.0, 252.0], 48.0, [0.9, 0.2, 0.1, 1.0], 0.8, 0.6),
        ];
        submit_ready(&mut r3, FramePacket { view: edge_view, blend_space: blend, dabs: &edge_red, dab_batches: &[make_batch(tid3, 1, DabBatchKind::Persistent, true, false, 0, 2, edge_style.clone(), edge_ext)], ..packet(doc3.scene(), edge_ext) }).unwrap();
        let edge_blue = [make_dab([256.0, 257.0], 18.0, [0.1, 0.7, 0.9, 1.0], 0.8, 0.6)];
        submit_ready(&mut r3, FramePacket { view: edge_view, blend_space: blend, dabs: &edge_blue, dab_batches: &[make_batch(tid3, 1, DabBatchKind::Persistent, false, false, 0, 1, edge_style, edge_ext)], ..packet(doc3.scene(), edge_ext) }).unwrap();
        for (page, valid_size) in [([0u32, 0], [256u32, 256]), ([1, 0], [1, 256]), ([0, 1], [256, 3]), ([1, 1], [1, 3])] {
            assert_levels_1_to_8_match_cpu(&format!("mixed_257x259_{page:?}"), &mut r3, color, tid3, page, Some(&bv3), valid_size, perceptual);
        }
    }

    let extent = [512u32, 256];
    let view = crate::test_support::view(extent);
    let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
    let tid = target(&doc);
    let (_bt, bv) = make_rgba32f_base(&r, &base_pixels);
    let style = stamp_style(BrushAccumulation::Flow, 0.85, BlendSpace::Perceptual, BrushBlendMode::Normal);
    let step1 = [
        make_dab([224.0, 224.0], 24.0, [0.9, 0.15, 0.1, 1.0], 0.9, 0.8),
        make_dab([288.0, 32.0], 24.0, [0.9, 0.15, 0.1, 1.0], 0.9, 0.8),
    ];
    submit_ready(&mut r, FramePacket { view, blend_space: BlendSpace::Perceptual, dabs: &step1, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
    let p0_before_l4 = dispatch_resolve(&mut r, color, tid, [0, 0], Some(&bv), ResolveRegion { size: [16, 16], valid_size: [PAGE_SIZE; 2], reduce_shift: 4, reduce_perceptual: true, ..ResolveRegion::full_page() }, None);
    let step2 = [make_dab([32.0, 32.0], 24.0, [0.1, 0.25, 0.9, 1.0], 0.9, 0.8)];
    let b2 = make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent);
    let p2 = FramePacket { view, blend_space: BlendSpace::Perceptual, dabs: &step2, dab_batches: std::slice::from_ref(&b2), ..packet(doc.scene(), extent) };
    while matches!(r.submission_turn(p2, None), layer_render::SubmissionTurn::Held) {
        r.poll_pending(view).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    r.stamp.begin_frame(p2.dab_batches);
    {
        let mut enc = submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("partial-dirty-step2") });
        r.encode_stamp_batch(&mut enc, &b2, &step2, false, view, false).unwrap();
        r.uploads.finish(&enc);
        enc.submit(&r.queue);
        complete(&r);
    }
    let mask0 = r.stamp_frame_slot_mask(tid, [0, 0]).unwrap();
    assert_eq!(mask0 & ((1 << 0) | (1 << 15)), (1 << 0) | (1 << 15), "converted page marks both hit and old slot dirty");
    assert!(r.stamp_frame_slot_mask(tid, [1, 0]).is_none(), "untouched scalar page has no dirty slot mask");
    let rebuilt_l4 = dispatch_resolve(&mut r, color, tid, [0, 0], Some(&bv), ResolveRegion { size: [16, 16], valid_size: [PAGE_SIZE; 2], reduce_shift: 4, reduce_perceptual: true, slot_mask: 0xffff, ..ResolveRegion::full_page() }, None);
    let mut partial_tex = p0_before_l4;
    let partial_updated = dispatch_resolve(&mut r, color, tid, [0, 0], Some(&bv), ResolveRegion { size: [16, 16], valid_size: [PAGE_SIZE; 2], reduce_shift: 4, reduce_perceptual: true, slot_mask: mask0, ..ResolveRegion::full_page() }, Some([0.0; 4]));
    for oy in 0..16u32 {
        for ox in 0..16u32 {
            let bit = 1u16 << ((oy / 4) * 4 + (ox / 4));
            if (mask0 & bit) != 0 {
                partial_tex[(oy * 16 + ox) as usize] = partial_updated[(oy * 16 + ox) as usize];
            }
        }
    }
    assert_pixels_close("partial_dirty_matches_forced_rebuild_L4", &partial_tex, &rebuilt_l4, 2e-4);

    let step3 = [make_dab([96.0, 32.0], 18.0, [0.1, 0.85, 0.2, 1.0], 0.9, 0.8)];
    let b3 = make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style, extent);
    r.stamp.begin_frame(std::slice::from_ref(&b3));
    {
        let mut enc = submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("partial-dirty-step3") });
        r.encode_stamp_batch(&mut enc, &b3, &step3, false, view, false).unwrap();
        r.uploads.finish(&enc);
        enc.submit(&r.queue);
        complete(&r);
    }
    let mask3 = r.stamp_frame_slot_mask(tid, [0, 0]).unwrap();
    assert_eq!(mask3, 1 << 1, "post-conversion step marks only the newly hit slot dirty");
    let rebuilt3_l4 = dispatch_resolve(&mut r, color, tid, [0, 0], Some(&bv), ResolveRegion { size: [16, 16], valid_size: [PAGE_SIZE; 2], reduce_shift: 4, reduce_perceptual: true, slot_mask: 0xffff, ..ResolveRegion::full_page() }, None);
    let partial3 = dispatch_resolve(&mut r, color, tid, [0, 0], Some(&bv), ResolveRegion { size: [16, 16], valid_size: [PAGE_SIZE; 2], reduce_shift: 4, reduce_perceptual: true, slot_mask: mask3, ..ResolveRegion::full_page() }, Some([0.0; 4]));
    for oy in 0..16u32 {
        for ox in 0..16u32 {
            let bit = 1u16 << ((oy / 4) * 4 + (ox / 4));
            if (mask3 & bit) != 0 {
                partial_tex[(oy * 16 + ox) as usize] = partial3[(oy * 16 + ox) as usize];
            }
        }
    }
    assert_pixels_close("two_step_partial_dirty_matches_forced_rebuild_L4", &partial_tex, &rebuilt3_l4, 2e-4);
    assert_levels_1_to_8_match_cpu("mixed_after_partial_p0", &mut r, color, tid, [0, 0], Some(&bv), [PAGE_SIZE; 2], true);
    assert_levels_1_to_8_match_cpu("mixed_after_partial_p1", &mut r, color, tid, [1, 0], Some(&bv), [PAGE_SIZE; 2], true);
}

#[test]
fn reduce_box_one_batch_split_matches_two_step_and_cpu_at_l2_l3_l8() {
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let extent = [768u32, 256];
    let view = crate::test_support::view(extent);
    let base_pixels = pattern_base_f32();
    let red = [0.9, 0.15, 0.1, 1.0];
    let blue = [0.1, 0.25, 0.9, 1.0];
    let style = stamp_style(BrushAccumulation::Flow, 0.85, BlendSpace::Perceptual, BrushBlendMode::Normal);

    let step1 = [
        make_dab([64.0, 96.0], 24.0, red, 0.9, 0.8),
        make_dab([248.0, 96.0], 24.0, red, 0.9, 0.8),
        make_dab([576.0, 96.0], 24.0, red, 0.9, 0.8),
    ];
    let mut blue_edge = make_dab([264.0, 96.0], 24.0, blue, 0.9, 0.8);
    blue_edge.live = blue_edge.live.with_base_colors(Some([blue, blue]));
    let mut blue_back = make_dab([128.0, 96.0], 24.0, blue, 0.9, 0.8);
    blue_back.live = blue_back.live.with_base_colors(Some([blue, blue]));
    let step2 = [blue_edge, blue_back];
    let combined = [step1[0], step1[1], step1[2], step2[0], step2[1]];

    let (doc_one, mut r_one) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
    let (doc_two, mut r_two) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
    let (tid_one, tid_two) = (target(&doc_one), target(&doc_two));
    let (_bt1, bv1) = make_rgba32f_base(&r_one, &base_pixels);
    let (_bt2, bv2) = make_rgba32f_base(&r_two, &base_pixels);

    submit_ready(&mut r_one, FramePacket {
        view, blend_space: BlendSpace::Perceptual, dabs: &combined,
        dab_batches: &[make_batch(tid_one, 1, DabBatchKind::Persistent, true, false, 0, combined.len() as u32, style.clone(), extent)],
        ..packet(doc_one.scene(), extent)
    }).unwrap();
    submit_ready(&mut r_two, FramePacket {
        view, blend_space: BlendSpace::Perceptual, dabs: &step1,
        dab_batches: &[make_batch(tid_two, 1, DabBatchKind::Persistent, true, false, 0, step1.len() as u32, style.clone(), extent)],
        ..packet(doc_two.scene(), extent)
    }).unwrap();
    submit_ready(&mut r_two, FramePacket {
        view, blend_space: BlendSpace::Perceptual, dabs: &step2,
        dab_batches: &[make_batch(tid_two, 1, DabBatchKind::Persistent, false, false, 0, step2.len() as u32, style, extent)],
        ..packet(doc_two.scene(), extent)
    }).unwrap();

    for page in [[0u32, 0], [1, 0], [2, 0]] {
        assert_eq!(
            r_one.stamp.active.as_ref().unwrap().page_primary_mode(page),
            r_two.stamp.active.as_ref().unwrap().page_primary_mode(page),
            "page {page:?} storage mode matches between single packet and two steps",
        );
        let full_one = dispatch_resolve(&mut r_one, color, tid_one, page, Some(&bv1), ResolveRegion { size: [PAGE_SIZE; 2], valid_size: [PAGE_SIZE; 2], ..ResolveRegion::full_page() }, None);
        let full_two = dispatch_resolve(&mut r_two, color, tid_two, page, Some(&bv2), ResolveRegion { size: [PAGE_SIZE; 2], valid_size: [PAGE_SIZE; 2], ..ResolveRegion::full_page() }, None);
        assert_pixels_close(&format!("full_{page:?}"), &full_one, &full_two, 1e-6);
        for level in [2u32, 3, 8] {
            let side = 1u32 << level;
            let out_size = [PAGE_SIZE.div_ceil(side), PAGE_SIZE.div_ceil(side)];
            let reg = ResolveRegion { size: out_size, valid_size: [PAGE_SIZE; 2], reduce_shift: level, reduce_perceptual: true, ..ResolveRegion::full_page() };
            let got_one = dispatch_resolve(&mut r_one, color, tid_one, page, Some(&bv1), reg, None);
            let got_two = dispatch_resolve(&mut r_two, color, tid_two, page, Some(&bv2), reg, None);
            assert_pixels_close(&format!("one_vs_two_{page:?}_L{level}"), &got_one, &got_two, 1e-6);
            let expected = cpu_reduce(&full_one, [PAGE_SIZE; 2], level, true, 0, color.space);
            assert_pixels_close(&format!("one_vs_cpu_{page:?}_L{level}"), &got_one, &expected, 2e-4);
        }
    }
}
