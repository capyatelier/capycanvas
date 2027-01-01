use super::*;

fn zoom_view(extent: [u32; 2], zoom: f32) -> layer_render::ViewState {
    let mut v = crate::test_support::view([((extent[0] as f32 * zoom).round() as u32).clamp(64, 1024), ((extent[1] as f32 * zoom).round() as u32).clamp(64, 1024)]);
    v.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
    v
}

fn resolve_reduced_pixel(r: &mut WgpuRasterizer, color: DocumentColor, tid: SourceTarget, page: [u32; 2], reduce_shift: u32, px: [u32; 2]) -> [f32; 4] {
    let side = PAGE_SIZE >> reduce_shift;
    let tex = r.device.create_texture(&wgpu::TextureDescriptor {
        label: None, size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float, usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC, view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let transfer = r.source_tiles.borrow_mut().prepare_transfer(&r.device, color.space).unwrap();
    let job = r.stamp.prepare_resolve_job(&r.empty_view, &transfer, r.native_edit.is_some(), color, tid, page, None, &view, 0, false, ResolveRegion { size: [side; 2], reduce_shift, ..ResolveRegion::full_page() }).unwrap();
    let mut enc = submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: None });
    let prepared = r.stage_stamp_resolve_jobs(&mut enc, &[&job]).unwrap();
    { let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default()); job.encode(&mut pass, &r.pipelines.stamp, &prepared[0], false); }
    r.uploads.finish(&enc); enc.submit(&r.queue);
    complete(r);
    crate::test_support::float_pixels(r, &tex)[(px[1] * side + px[0]) as usize]
}

#[test]
fn shifted_preview_across_page_borders_matches_committed_at_levels_3_and_4() {
    let (extent, color) = ([1024u32, 1024], DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 });
    let full_view = crate::test_support::view(extent);
    for (rule, color_sdr) in [(BrushAccumulation::Max, false), (BrushAccumulation::Flow, false), (BrushAccumulation::Flow, true)] {
        let mut style = stamp_style(rule, 0.9, BlendSpace::Linear, BrushBlendMode::Normal);
        style.diameter = 512.0;
        let committed: Vec<Dab> = if color_sdr {
            vec![make_dab([300.0, 300.0], 80.0, [0.9, 0.1, 0.1, 1.0], 0.7, 0.0), make_dab([320.0, 300.0], 80.0, [0.1, 0.8, 0.1, 1.0], 0.7, 0.0)]
        } else { vec![make_dab([300.0, 300.0], 80.0, [0.9, 0.15, 0.15, 1.0], 0.7, 0.0)] };
        let mut dab = make_dab([660.0, 560.0], 320.0, if color_sdr { [0.1, 0.2, 0.95, 1.0] } else { [0.9, 0.15, 0.15, 1.0] }, 0.8, 0.0);
        dab.radii = [320.0, 260.0];
        let mut all = committed.clone();
        all.push(dab);
        let (doc_ref, mut r_ref) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
        submit_settled(&mut r_ref, FramePacket { view: full_view, dabs: &all, dab_batches: &[make_batch(target(&doc_ref), 1, DabBatchKind::Persistent, true, true, 0, all.len() as u32, style.clone(), extent)], ..packet(doc_ref.scene(), extent) });
        let expected = r_ref.readback_srgb_rgba8().unwrap();
        for shift in [3u32, 4u32] {
            let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
            let tid = target(&doc);
            submit_ready(&mut r, FramePacket { view: full_view, dabs: &committed, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, committed.len() as u32, style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
            let tip = resolve_tip_source(&mut r, &style).unwrap();
            let (gv, ge, pg, rel, _, _, sm) = resolve_grain_source(&r, &style).unwrap();
            let pb = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent);
            let mut enc = submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: None });
            r.encode_display_preview_batch(&mut enc, &pb, &[dab], shift, gv, ge, pg, rel, sm, &tip).unwrap();
            r.uploads.finish(&enc); enc.submit(&r.queue);
            complete(&r);
            let actual = r.readback_srgb_rgba8().unwrap();
            for [x, y] in [[120, 120], [440, 440], [511, 560], [512, 560], [660, 420], [660, 560], [767, 560], [768, 560], [820, 560]] {
                let (a, e) = (rgba8_at(&actual, extent[0], x, y), rgba8_at(&expected, extent[0], x, y));
                assert!((0..4).map(|c| a[c].abs_diff(e[c])).max().unwrap() <= 14, "{rule:?} sdr={color_sdr} shift={shift} at ({x},{y}): actual={a:?} expected={e:?}");
            }
            for (page, rs, pt) in [([1, 1], 1u32, [104, 104]), ([1, 1], 2u32, [52, 52]), ([3, 2], 2u32, [16, 12])] {
                let got = resolve_reduced_pixel(&mut r, color, tid, page, rs, pt);
                let exp = rgba8_at(&expected, extent[0], page[0] * 256 + (pt[0] << rs), page[1] * 256 + (pt[1] << rs));
                assert!((got[3] - f32::from(exp[3]) / 255.0).abs() <= 0.08, "{rule:?} sdr={color_sdr} shift={shift} rs={rs} page={page:?}: got={got:?} exp={exp:?}");
            }
        }
    }
}

#[test]
fn coarser_level_activates_only_on_overflow_and_respects_screen_ceiling() {
    let (extent, color) = ([16384u32, 16384], DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 });
    let (v054, v050) = (zoom_view(extent, 0.054), zoom_view(extent, 0.50));
    let run = |view, color_sdr: bool, rx: f32, ry: f32, diam: f32, hdr: bool| -> (u32, usize, usize, bool) {
        let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
        let tid = target(&doc);
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.diameter = diam;
        let c0 = if hdr { [2.0, 0.1, 0.1, 1.0] } else { [0.9, 0.1, 0.1, 1.0] };
        let comm: Vec<Dab> = if color_sdr { vec![make_dab([100.0, 100.0], 20.0, c0, 1.0, 1.0), make_dab([120.0, 100.0], 20.0, [0.1, 0.9, 0.1, 1.0], 1.0, 1.0)] } else { vec![make_dab([100.0, 100.0], 20.0, c0, 1.0, 1.0)] };
        let mut prev = make_dab([8192.0, 8192.0], rx, if color_sdr { [0.1, 0.2, 0.9, 1.0] } else { c0 }, 1.0, 1.0);
        prev.radii = [rx, ry];
        submit_ready(&mut r, FramePacket { view, dabs: &comm, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, comm.len() as u32, style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
        submit_ready(&mut r, FramePacket { view, dabs: &[prev], dab_batches: &[make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style, extent)], ..packet(doc.scene(), extent) }).unwrap();
        let a = r.stamp.active.as_ref().unwrap();
        (a.display_preview_shift, a.display_preview_slots.len(), a.preview_slots.len(), r.take_refused_stroke().is_some())
    };
    assert_eq!(run(v054, false, 1830.0, 2691.0, 4000.0, false).0, 2);
    let (s8, n8, _, ref8) = run(v054, false, 3660.0, 5382.5, 8000.0, false);
    assert!(s8 == 3 && !ref8 && (300..=360).contains(&n8), "8000px scalar shift={s8} slots={n8}");
    let (sc4, nc4, _, _) = run(v054, true, 1830.0, 2691.0, 4000.0, false);
    let (sc8, nc8, _, _) = run(v054, true, 3660.0, 5382.5, 8000.0, false);
    assert!(sc4 == 3 && nc4 <= 256 && sc8 == 4 && nc8 <= 256 && run(v050, false, 3660.0, 5382.5, 8000.0, false) == (0, 0, 0, false)
        && run(v054, true, 1830.0, 2691.0, 4000.0, true).0 == 0 && run(zoom_view(extent, 0.80), false, 60.0, 60.0, 200.0, false).0 == 0);
}

#[test]
fn zoom_change_between_frames_repaints_both_footprints_without_leaks() {
    let (extent, color) = ([4608u32, 4608], DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 });
    let (doc, mut r) = (doc_with_color(extent, color), WgpuRasterizer::new_native_headless(color).unwrap());
    let tid = target(&doc);
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.diameter = 4400.0;
    let comm = [make_dab([200.0, 200.0], 40.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0), make_dab([240.0, 200.0], 40.0, [0.1, 0.9, 0.1, 1.0], 1.0, 1.0)];
    let (prev_a, prev_b) = ([make_dab([2304.0, 2304.0], 2200.0, [0.1, 0.2, 0.95, 1.0], 1.0, 1.0)], [make_dab([1200.0, 1200.0], 500.0, [0.1, 0.2, 0.95, 1.0], 1.0, 1.0)]);
    let shown = |r: &WgpuRasterizer, x: u32, y: u32| -> f32 {
        let c = r.scale_display.as_ref().unwrap();
        let [tx, ty] = [(x - c.plan.bounds.min_x()) >> c.plan.level, (y - c.plan.bounds.min_y()) >> c.plan.level];
        crate::test_support::float_pixels(r, c.texture())[(ty * c.plan.size[0] + tx) as usize][3]
    };
    submit_ready(&mut r, FramePacket { view: zoom_view(extent, 0.125), dabs: &comm, dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
    submit_ready(&mut r, FramePacket { view: zoom_view(extent, 0.125), dabs: &prev_a, dab_batches: &[make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
    assert!(r.stamp.active_display_preview_shift() == 3 && shown(&r, 3800, 2304) > 0.8);
    submit_ready(&mut r, FramePacket { view: zoom_view(extent, 0.25), dabs: &prev_b, dab_batches: &[make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent)], ..packet(doc.scene(), extent) }).unwrap();
    assert!(r.stamp.active_display_preview_shift() == 2 && shown(&r, 3800, 2304) == 0.0 && shown(&r, 1200, 1200) > 0.8);
    submit_settled(&mut r, FramePacket { view: zoom_view(extent, 0.25), dabs: &[], dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)], ..packet(doc.scene(), extent) });
    r.stamp.reclaim_completed();
    assert!(r.stamp.pools.iter().flatten().all(|p| p.active_slots() == 0) && r.stamp.preview_pools.iter().flatten().all(|p| p.active_slots() == 0));
}
