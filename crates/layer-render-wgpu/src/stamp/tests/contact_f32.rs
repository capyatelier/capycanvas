use super::*;
use crate::layer_tests::{
    dab,
    placement::{paint_document, target},
    preset_style,
};
use crate::test_support::{
    PassCounts, canonical_pixels, color_sample, dab_batch, float_pixels, packet, staged_renderer,
    submit_published, submit_ready, submit_settled,
};
use layer_core::{
    BlendSpace, BrushGrain, DefaultBrushPreset, EffectValue, Point, Rect, Selection, SelectionPixels,
    StrokeId, Symmetry, SymmetryMode, TextureSource,
    authored::{EffectApplication, Occurrence, OccurrenceContent, PaintBase, PortableId, RecordChange},
    color::{DocumentColor, RgbSpace, SampleDepth, source::rgba8_source},
    raster::{RasterPlane, RasterRevision, TileKey},
};
use layer_render::{
    CanvasRenderer, ColorSampleArea, ColorSampleRequest, ColorSampleSource, Dab, DabMode,
    DabSymmetry, FramePacket, StampDisplay, ViewState,
};
use std::time::{Duration, Instant};

fn srgb_encode(v: f32) -> f32 {
    let m = v.abs();
    if m <= 0.0031308 {
        v * 12.92
    } else {
        let p = m.powf(1.0 / 2.4);
        v.signum() * (p + 0.055 * (p - 1.0))
    }
}

fn store_u8(p: [f32; 4]) -> [i32; 4] {
    let a = (p[3].clamp(0.0, 1.0) * 255.0 + 0.5).floor() as i32;
    if a <= 0 {
        return [0; 4];
    }
    let q = |c: f32| {
        (srgb_encode((c / p[3]).clamp(0.0, 1.0)).clamp(0.0, 1.0) * 255.0 + 0.5).floor() as i32
    };
    [q(p[0]), q(p[1]), q(p[2]), a]
}

fn cpu_working_encode(c: [f32; 4]) -> [f32; 4] {
    if c[3] <= 0.0 {
        return c;
    }
    [
        srgb_encode(c[0] / c[3]) * c[3],
        srgb_encode(c[1] / c[3]) * c[3],
        srgb_encode(c[2] / c[3]) * c[3],
        c[3],
    ]
}

fn cpu_reduce_level(
    full: &[[f32; 4]],
    valid_size: [u32; 2],
    level: u32,
    perceptual: bool,
) -> Vec<[f32; 4]> {
    let side = 1u32 << level;
    let [ow, oh] = [valid_size[0].div_ceil(side), valid_size[1].div_ceil(side)];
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
                    let mut v = full[(y * valid_size[0] + x) as usize];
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

fn doc_color() -> DocumentColor {
    DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    }
}

fn wait_host_backed(rev: &RasterRevision) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !rev.host_backed() {
        assert!(Instant::now() < deadline, "raster revision did not become host-backed");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn published_tile_u8(rev: &RasterRevision, page: [u32; 2]) -> Vec<[u8; 4]> {
    let data = rev.try_data().unwrap().unwrap();
    let key = TileKey { plane: RasterPlane::Color, coordinate: page };
    let Some(tile) = data.tiles.get(&key) else {
        return vec![[0u8; 4]; (PAGE_SIZE * PAGE_SIZE) as usize];
    };
    let bytes = tile.wait_backing().unwrap().decode_on_worker().unwrap();
    bytes.as_chunks::<4>().0.to_vec()
}

fn set_doc_raster(doc: &mut layer_core::Document, tid: SourceTarget, rev: RasterRevision) {
    let SourceTarget::Paint(h) = tid else { unreachable!() };
    doc.artwork.paint.get_mut(h).unwrap().raster = rev;
}

fn build_sweep(color: [f32; 4], taper: bool, crossing_mirror: bool) -> Vec<Dab> {
    let count = 24usize;
    let mut out = Vec::with_capacity(count);
    let mut prev_pt = Point { x: 118.0, y: 122.0 };
    let mut prev_r = [if taper { 2.5 } else { 18.0 }; 2];
    let mut prev_rot = [1.0f32, 0.0f32];
    let mut prev_p = if taper { 0.15 } else { 0.75 };
    let mut dist = 0.0f32;
    for i in 0..count {
        let t = i as f32 / (count - 1) as f32;
        let x = if crossing_mirror { 160.0 + 190.0 * t } else { 126.0 + 260.0 * t };
        let y = 128.0 + 42.0 * (t * std::f32::consts::TAU * 0.75).sin();
        let pt = Point { x, y };
        let motion = [pt.x - prev_pt.x, pt.y - prev_pt.y];
        let step = motion[0].hypot(motion[1]);
        let next_dist = dist + step;
        let angle = if step > 1e-4 { motion[1].atan2(motion[0]) } else { 0.0 };
        let rot = [angle.cos(), angle.sin()];
        let envelope = (t / 0.25).min((1.0 - t) / 0.25).clamp(0.0, 1.0);
        let radius = if taper { 2.5 + 24.0 * envelope } else { 18.0 + 4.0 * (t * 3.0).cos() };
        let radii = if taper { [radius, (radius * 0.72).max(2.0)] } else { [radius, radius * 0.85] };
        let pressure = if taper { 0.15 + 0.85 * envelope } else { 0.75 };
        let flow = if taper { 0.35 + 0.6 * envelope } else { 0.65 };
        out.push(Dab {
            center: pt,
            radii,
            rotation: rot,
            motion,
            previous: [prev_r[0], prev_r[1], prev_rot[0], prev_rot[1]],
            contact: [pressure, 0.0, next_dist, 0.0],
            previous_contact: [prev_p, 0.0, dist, 0.0],
            hardness: 0.72,
            flow,
            ..dab(color)
        });
        prev_pt = pt;
        prev_r = radii;
        prev_rot = rot;
        prev_p = pressure;
        dist = next_dist;
    }
    out
}

fn build_flow_zero_and_back(color: [f32; 4]) -> Vec<Dab> {
    let mut dabs = build_sweep(color, false, false);
    for (i, d) in dabs.iter_mut().enumerate() {
        if (8..16).contains(&i) {
            d.flow = 0.0;
        }
    }
    dabs
}

fn build_size_crossing(color: [f32; 4]) -> Vec<Dab> {
    let mut dabs = build_sweep(color, false, false);
    let mut prev_r = [9.0f32, 8.0f32];
    for (i, d) in dabs.iter_mut().enumerate() {
        let r = if i < 8 {
            9.0 + i as f32 * 0.8
        } else if i < 16 {
            42.0 + (i - 8) as f32 * 3.0
        } else {
            10.0 + (i - 16) as f32 * 0.5
        };
        let radii = [r, r * 0.88];
        d.radii = radii;
        d.previous[0] = prev_r[0];
        d.previous[1] = prev_r[1];
        prev_r = radii;
    }
    dabs
}

fn build_tagged_full_hit(color: [f32; 4]) -> Vec<Dab> {
    let mut dabs = build_sweep(color, false, false);
    for (i, d) in dabs.iter_mut().enumerate() {
        if i % 3 == 0 {
            d.flow = 0.42;
            d.texture_sign = [1.0, 1.0];
        } else {
            d.flow = 1.0;
            d.color_rgba_linear[3] = 1.0;
            d.texture_sign = [3.0, 1.0];
        }
    }
    dabs
}

fn soft_gradient_selection(extent: [u32; 2]) -> Selection {
    let stride = (extent[0] / 4) as usize;
    let mut words = vec![0u32; extent[1] as usize * stride];
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            let t = ((x as f32 - 150.0) / 200.0).clamp(0.0, 1.0);
            let vy = (1.0 - ((y as f32 - 128.0).abs() / 90.0)).clamp(0.0, 1.0);
            let byte = ((t * vy * 255.0).round() as u32).min(255);
            words[y as usize * stride + (x / 4) as usize] |= byte << ((x % 4) * 8);
        }
    }
    Selection::pixels(Arc::new(
        SelectionPixels::bytes(extent, [0, 0, extent[0], extent[1]], words).unwrap(),
    ))
}

fn ground_dabs() -> Vec<Dab> {
    let mk = |x, y, rx, ry, color: [f32; 4], flow: f32, hardness: f32| Dab {
        center: Point { x, y },
        radii: [rx, ry],
        previous: [rx, ry, 1.0, 0.0],
        contact: [0.85, 0.0, 0.0, 0.0],
        previous_contact: [0.85, 0.0, 0.0, 0.0],
        hardness,
        flow,
        ..dab(color)
    };
    vec![
        mk(256.0, 128.0, 210.0, 105.0, [0.18, 0.48, 0.32, 0.55], 1.0, 0.35),
        mk(310.0, 140.0, 110.0, 70.0, [0.72, 0.58, 0.14, 1.0], 1.0, 0.9),
    ]
}

fn read_page_pixels(r: &WgpuRasterizer, tid: SourceTarget, page: [u32; 2]) -> Vec<[f32; 4]> {
    let layer = r.paint_layers.iter().find(|l| l.id == tid).unwrap();
    let Some(p) = layer.pages.at(page) else {
        return vec![[0.0; 4]; (PAGE_SIZE * PAGE_SIZE) as usize];
    };
    let expected = r.current_raster_version(tid, RasterPlane::Color, page).unwrap();
    let read = p.active().read(expected, None).unwrap();
    float_pixels(r, &read.value().texture)
}

fn dab_reach_rect(dabs: &[Dab], extent: [u32; 2]) -> PixelRect {
    let mut rect = Rect::EMPTY;
    for d in dabs {
        let r = d.radii[0].max(d.radii[1]).max(d.previous[0]).max(d.previous[1]) * 1.5 + 3.0;
        let sx = d.center.x - d.motion[0];
        let sy = d.center.y - d.motion[1];
        rect = rect.union(Rect {
            min: Point { x: d.center.x.min(sx) - r, y: d.center.y.min(sy) - r },
            max: Point { x: d.center.x.max(sx) + r, y: d.center.y.max(sy) + r },
        });
    }
    crate::pixel_rect(rect, extent)
}

fn base_page_view(r: &WgpuRasterizer, tid: SourceTarget, page: [u32; 2]) -> Option<wgpu::TextureView> {
    let layer = r.paint_layers.iter().find(|l| l.id == tid)?;
    let p = layer.pages.at(page)?;
    let expected = r.current_raster_version(tid, RasterPlane::Color, page).ok()?;
    let read = p.active().read(expected, None)?;
    Some(read.value().view.clone())
}

#[allow(clippy::too_many_arguments)]
fn resolve_contact_page_with_tip(
    r: &mut WgpuRasterizer,
    color: DocumentColor,
    tid: SourceTarget,
    page: [u32; 2],
    base: Option<&wgpu::TextureView>,
    region: ResolveRegion,
    native_enabled: bool,
    format: wgpu::TextureFormat,
    tip: Option<(&wgpu::Buffer, ContactTipSlice)>,
) -> Option<Vec<[f32; 4]>> {
    let [w, h] = region.size;
    let tex = r.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("contact-f32-resolve-out"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let transfer = r.source_tiles.borrow_mut().prepare_transfer(&r.device, color.space).unwrap();
    let job = match tip {
        Some(t) => r.stamp.prepare_contact_resolve_job(
            &r.empty_view,
            &transfer,
            native_enabled,
            color,
            tid,
            page,
            base,
            &view,
            0,
            region,
            Some(t),
        )?,
        None => r.stamp.prepare_resolve_job(
            &r.empty_view,
            &transfer,
            native_enabled,
            color,
            tid,
            page,
            base,
            &view,
            0,
            false,
            region,
        )?,
    };
    assert!(job.storage.is_contact());
    assert_eq!(job.route, pipelines::ResolveRoute::Contact);
    assert_eq!(job.is_reduce_box(), region.reduce_shift >= 3);
    if region.reduce_shift >= 3 {
        assert_eq!(job.dispatch, resolve_groups(region.size, box_shift(false, region.reduce_shift), job.route));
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
    Some(float_pixels(r, &tex))
}

fn split_three(dabs: &[Dab], copies: usize) -> Vec<Vec<Dab>> {
    let groups = dabs.len() / copies;
    let a = (groups / 3).max(1) * copies;
    let b = ((2 * groups) / 3).max(groups / 3 + 1).min(groups) * copies;
    vec![dabs[..a].to_vec(), dabs[a..b].to_vec(), dabs[b..].to_vec()]
}

fn make_case_doc(
    extent: [u32; 2],
    name: &str,
    blend: BlendSpace,
    with_paper: bool,
) -> (layer_core::Document, SourceTarget) {
    let mut doc = paint_document(extent, name);
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend = blend;
    if with_paper {
        let mut paper = doc.paper(None).texture;
        if let TextureSource::Program(instance) = &mut paper {
            let seed = instance.program.parameters.iter().position(|p| p.key.as_ref() == "seed").unwrap();
            instance.values[seed] = EffectValue::Number(11.0);
        }
        doc.set_paper_texture(Some(paper));
    }
    let tid = target(&doc);
    (doc, tid)
}

fn assert_u8_pair_close(name: &str, page: [u32; 2], px: usize, ref_px: [u8; 4], got_px: [u8; 4]) {
    let a = ref_px.map(i32::from);
    let n = got_px.map(i32::from);
    assert!(
        (a[3] - n[3]).abs() <= 1,
        "{name} page {page:?} px {px}: alpha diff > 1 (ref={a:?} pooled={n:?})"
    );
    for ch in 0..3 {
        assert!(
            (a[ch] * a[3] - n[ch] * n[3]).abs() <= 255,
            "{name} page {page:?} px {px} ch {ch}: color*alpha diff > 1/255 (ref={a:?} pooled={n:?})"
        );
    }
}

#[test]
fn contact_f32_matches_pointwise_table() {
    #[derive(Clone, Copy)]
    enum Pattern {
        Sweep,
        FlowZeroAndBack,
        SizeCrossing,
        TaggedFullHit,
    }
    struct Row {
        name: &'static str,
        packets: usize,
        pattern: Pattern,
        soft_selection: bool,
        grain: bool,
        symmetry: bool,
        taper: bool,
        erase: bool,
        painted_ground: bool,
        blend: BlendSpace,
        opacity: f32,
        anti_aliasing: bool,
        match_single_key: Option<&'static str>,
    }
    let extent = [512, 256];
    let color = doc_color();
    let base_row = Row {
        name: "",
        packets: 1,
        pattern: Pattern::Sweep,
        soft_selection: false,
        grain: false,
        symmetry: false,
        taper: false,
        erase: false,
        painted_ground: false,
        blend: BlendSpace::Linear,
        opacity: 0.85,
        anti_aliasing: true,
        match_single_key: None,
    };
    let rows = [
        Row { name: "one packet transparent linear", match_single_key: Some("sweep"), ..base_row },
        Row { name: "three packets transparent linear", packets: 3, match_single_key: Some("sweep"), ..base_row },
        Row { name: "painted ground linear", packets: 3, painted_ground: true, opacity: 0.72, ..base_row },
        Row { name: "painted ground perceptual", packets: 3, painted_ground: true, blend: BlendSpace::Perceptual, opacity: 0.72, ..base_row },
        Row { name: "transparent perceptual", blend: BlendSpace::Perceptual, opacity: 1.0, ..base_row },
        Row { name: "soft selection", packets: 3, soft_selection: true, painted_ground: true, ..base_row },
        Row { name: "grain", packets: 3, grain: true, painted_ground: true, blend: BlendSpace::Perceptual, ..base_row },
        Row { name: "symmetry", packets: 3, symmetry: true, painted_ground: true, opacity: 0.8, ..base_row },
        Row { name: "taper", packets: 3, taper: true, blend: BlendSpace::Perceptual, opacity: 1.0, ..base_row },
        Row { name: "flow zero and back one packet", pattern: Pattern::FlowZeroAndBack, painted_ground: true, opacity: 0.78, match_single_key: Some("flow"), ..base_row },
        Row { name: "flow zero and back three packets", packets: 3, pattern: Pattern::FlowZeroAndBack, painted_ground: true, opacity: 0.78, match_single_key: Some("flow"), ..base_row },
        Row { name: "size crossing one packet", pattern: Pattern::SizeCrossing, painted_ground: true, blend: BlendSpace::Perceptual, opacity: 0.8, match_single_key: Some("size"), ..base_row },
        Row { name: "size crossing three packets", packets: 3, pattern: Pattern::SizeCrossing, painted_ground: true, blend: BlendSpace::Perceptual, opacity: 0.8, match_single_key: Some("size"), ..base_row },
        Row { name: "tagged full hit one packet", pattern: Pattern::TaggedFullHit, painted_ground: true, opacity: 0.72, match_single_key: Some("tagged"), ..base_row },
        Row { name: "tagged full hit three packets", packets: 3, pattern: Pattern::TaggedFullHit, painted_ground: true, opacity: 0.72, match_single_key: Some("tagged"), ..base_row },
        Row { name: "erase one packet linear", erase: true, painted_ground: true, opacity: 0.75, match_single_key: Some("erase"), ..base_row },
        Row { name: "erase three packets linear", packets: 3, erase: true, painted_ground: true, opacity: 0.75, match_single_key: Some("erase"), ..base_row },
        Row { name: "erase perceptual", packets: 3, erase: true, painted_ground: true, blend: BlendSpace::Perceptual, opacity: 0.75, ..base_row },
        Row { name: "hard no aa", packets: 3, painted_ground: true, opacity: 1.0, anti_aliasing: false, ..base_row },
    ];

    let mut r_pool = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut single_packet_tiles: BTreeMap<&'static str, Vec<Vec<[u8; 4]>>> = BTreeMap::new();

    for row in &rows {
        let (mut doc, tid) = make_case_doc(extent, row.name, row.blend, row.grain);
        let mut r_ref = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut init_pkt = packet(doc.scene(), extent);
        init_pkt.blend_space = row.blend;
        init_pkt.reset_layers = true;

        let base_u8: Vec<Vec<[u8; 4]>> = if row.painted_ground {
            let ground = ground_dabs();
            let mut gstyle = preset_style(DefaultBrushPreset::GPen);
            gstyle.blend_space = row.blend;
            let mut gbatch = dab_batch(tid, gstyle, Rect::from_extent(extent));
            gbatch.stroke_id = StrokeId(1);
            gbatch.dab_count = ground.len() as u32;
            gbatch.stroke_start = true;
            gbatch.stroke_end = true;
            let bg_rev = RasterRevision::pending();
            submit_settled(
                &mut r_ref,
                FramePacket {
                    reset_layers: true,
                    blend_space: row.blend,
                    dabs: &ground,
                    dab_batches: std::slice::from_ref(&gbatch),
                    stamp_publication: Some((tid, &bg_rev)),
                    ..packet(doc.scene(), extent)
                },
            );
            wait_host_backed(&bg_rev);
            let tiles = [[0u32, 0], [1, 0]]
                .into_iter()
                .map(|p| published_tile_u8(&bg_rev, p))
                .collect();
            set_doc_raster(&mut doc, tid, bg_rev);
            let mut reload = packet(doc.scene(), extent);
            reload.blend_space = row.blend;
            reload.reset_layers = true;
            submit_settled(&mut r_ref, reload);
            submit_settled(&mut r_pool, reload);
            tiles
        } else {
            submit_settled(&mut r_ref, init_pkt);
            submit_settled(&mut r_pool, init_pkt);
            vec![vec![[0u8; 4]; (PAGE_SIZE * PAGE_SIZE) as usize]; 2]
        };

        let mut style = preset_style(DefaultBrushPreset::GPen);
        style.blend_space = row.blend;
        style.opacity = row.opacity;
        style.rendering.anti_aliasing = row.anti_aliasing;
        if row.erase {
            style.mode = DabMode::Erase;
        }
        if row.soft_selection {
            style.selection = Some(Arc::new(soft_gradient_selection(extent)));
        }
        if row.grain {
            if let Some(contact) = style.contact.as_mut() {
                contact.paper = 0.85;
            }
            style.grain = Some(BrushGrain { depth: 0.9, ..BrushGrain::default() });
            style.paper = Some(doc.paper_binding(tid));
        }
        if row.symmetry {
            style.symmetry = Some(DabSymmetry {
                guide: Symmetry {
                    center: Point { x: 256.0, y: 128.0 },
                    axis: Point { x: 0.0, y: -1.0 },
                    mode: SymmetryMode::Mirror,
                    sections: 2,
                },
                placed: true,
            });
        }

        let raw_sweep = match row.pattern {
            Pattern::Sweep => build_sweep([0.68, 0.14, 0.36, 1.0], row.taper, row.symmetry),
            Pattern::FlowZeroAndBack => build_flow_zero_and_back([0.68, 0.14, 0.36, 1.0]),
            Pattern::SizeCrossing => build_size_crossing([0.68, 0.14, 0.36, 1.0]),
            Pattern::TaggedFullHit => build_tagged_full_hit([0.68, 0.14, 0.36, 1.0]),
        };
        let dabs: Vec<Dab> = if row.symmetry {
            raw_sweep.iter().flat_map(|d| style.placements(*d)).collect()
        } else {
            raw_sweep
        };
        let reach = dab_reach_rect(&dabs, extent);
        let batches = if row.packets == 3 {
            split_three(&dabs, style.copies())
        } else {
            vec![dabs]
        };

        let ref_pub = RasterRevision::pending();
        for (idx, chunk) in batches.iter().enumerate() {
            let mut bstyle = style.clone();
            if matches!(row.pattern, Pattern::SizeCrossing) {
                bstyle.diameter = chunk
                    .iter()
                    .map(|d| d.radii[0].max(d.radii[1]) * 2.0)
                    .fold(bstyle.diameter, f32::max);
            }
            let mut batch = dab_batch(tid, bstyle, Rect::from_extent(extent));
            batch.stroke_id = StrokeId(2);
            batch.dab_count = chunk.len() as u32;
            batch.stroke_start = idx == 0;
            batch.stroke_end = idx + 1 == batches.len();
            let pkt = FramePacket {
                blend_space: row.blend,
                dabs: chunk,
                dab_batches: std::slice::from_ref(&batch),
                stamp_publication: batch.stroke_end.then_some((tid, &ref_pub)),
                ..packet(doc.scene(), extent)
            };
            if batch.stroke_end {
                submit_settled(&mut r_ref, pkt);
            } else {
                submit_ready(&mut r_ref, pkt).unwrap();
            }
        }
        wait_host_backed(&ref_pub);
        let ref_display = canonical_pixels(&mut r_ref);

        let mut pooled_style = style.clone();
        pooled_style.pooled_contact = true;
        for (idx, chunk) in batches.iter().enumerate() {
            let mut bstyle = pooled_style.clone();
            if matches!(row.pattern, Pattern::SizeCrossing) {
                bstyle.diameter = chunk
                    .iter()
                    .map(|d| d.radii[0].max(d.radii[1]) * 2.0)
                    .fold(bstyle.diameter, f32::max);
            }
            let mut batch = dab_batch(tid, bstyle, Rect::from_extent(extent));
            batch.stroke_id = StrokeId(2);
            batch.dab_count = chunk.len() as u32;
            batch.stroke_start = idx == 0;
            batch.stroke_end = false;
            submit_ready(
                &mut r_pool,
                FramePacket {
                    blend_space: row.blend,
                    dabs: chunk,
                    dab_batches: std::slice::from_ref(&batch),
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
        }
        complete(&r_pool);
        let live_display = canonical_pixels(&mut r_pool);
        for (i, (&rp, &lp)) in ref_display.iter().zip(&live_display).enumerate() {
            let r_u8 = store_u8(rp).map(|v| v.clamp(0, 255) as u8);
            let l_u8 = store_u8(lp).map(|v| v.clamp(0, 255) as u8);
            assert_u8_pair_close(row.name, [0, 0], i, r_u8, l_u8);
        }

        let pool_pub = RasterRevision::pending();
        let mut end_batch = dab_batch(tid, pooled_style, Rect::from_extent(extent));
        end_batch.stroke_id = StrokeId(2);
        end_batch.dab_count = 0;
        end_batch.stroke_start = false;
        end_batch.stroke_end = true;
        submit_settled(
            &mut r_pool,
            FramePacket {
                blend_space: row.blend,
                dabs: &[],
                dab_batches: std::slice::from_ref(&end_batch),
                stamp_publication: Some((tid, &pool_pub)),
                ..packet(doc.scene(), extent)
            },
        );
        wait_host_backed(&pool_pub);
        complete(&r_pool);
        r_pool.reconcile_stamp_frame();
        assert!(
            r_pool.stamp.pools[StorageMode::ContactF32.index()]
                .as_mut()
                .is_none_or(BlockPool::is_idle),
            "{}: ContactF32 pool must be idle after merge",
            row.name
        );

        let mut merged_tiles = Vec::new();
        let mut touched = 0usize;
        let mut untouched = 0usize;
        let mut exact_untouched = 0usize;
        for (pi, page) in [[0u32, 0], [1, 0]].into_iter().enumerate() {
            let ref_u8 = published_tile_u8(&ref_pub, page);
            let pool_u8 = published_tile_u8(&pool_pub, page);
            let live_page_px = read_page_pixels(&r_pool, tid, page);
            for i in 0..ref_u8.len() {
                let wx = page[0] * PAGE_SIZE + (i as u32 % PAGE_SIZE);
                let wy = page[1] * PAGE_SIZE + (i as u32 / PAGE_SIZE);
                let outside_reach = wx < reach.min_x()
                    || wx >= reach.max_x()
                    || wy < reach.min_y()
                    || wy >= reach.max_y();
                let zero_sel = row.soft_selection && (wx <= 150 || (wy as i32 - 128).abs() >= 90);
                if outside_reach || zero_sel {
                    exact_untouched += 1;
                    assert_eq!(
                        pool_u8[i], base_u8[pi][i],
                        "{} page {page:?} px {i} ({wx},{wy}): merged untouched byte changed {:?} != {:?}",
                        row.name, pool_u8[i], base_u8[pi][i]
                    );
                }
                if ref_u8[i] == base_u8[pi][i] {
                    untouched += 1;
                    assert_u8_pair_close(row.name, page, i, ref_u8[i], pool_u8[i]);
                } else {
                    touched += 1;
                    assert_u8_pair_close(row.name, page, i, ref_u8[i], pool_u8[i]);
                }
                let live_q = store_u8(live_page_px[i]).map(|v| v.clamp(0, 255) as u8);
                assert_eq!(
                    live_q, pool_u8[i],
                    "{} page {page:?} px {i}: merged live page differed from published tile",
                    row.name
                );
            }
            merged_tiles.push(pool_u8);
        }
        assert!(touched > 200, "{}: expected touched pixels, got {touched}", row.name);
        assert!(untouched > 200, "{}: expected untouched pixels, got {untouched}", row.name);
        assert!(exact_untouched > 200, "{}: expected byte-identical untouched pixels, got {exact_untouched}", row.name);

        if let Some(key) = row.match_single_key {
            if let Some(first) = single_packet_tiles.get(key) {
                for (p, (a, b)) in first.iter().zip(&merged_tiles).enumerate() {
                    assert_eq!(
                        a, b,
                        "{}: 3-packet merged tile differed from 1-packet on page {p}",
                        row.name
                    );
                }
            } else {
                single_packet_tiles.insert(key, merged_tiles);
            }
        }
    }
}

#[test]
fn contact_f32_level_3_reduce_box_matches_cpu_reduce() {
    let extent = [512, 256];
    let color = doc_color();
    let (doc, tid) = make_case_doc(extent, "zoom level 3", BlendSpace::Perceptual, true);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut init_pkt = packet(doc.scene(), extent);
    init_pkt.blend_space = BlendSpace::Perceptual;
    init_pkt.reset_layers = true;
    submit_settled(&mut r, init_pkt);

    let ground = ground_dabs();
    let mut gstyle = preset_style(DefaultBrushPreset::GPen);
    gstyle.blend_space = BlendSpace::Perceptual;
    let mut gbatch = dab_batch(tid, gstyle, Rect::from_extent(extent));
    gbatch.stroke_id = StrokeId(1);
    gbatch.dab_count = ground.len() as u32;
    gbatch.stroke_start = true;
    gbatch.stroke_end = true;
    submit_settled(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &ground,
            dab_batches: std::slice::from_ref(&gbatch),
            ..packet(doc.scene(), extent)
        },
    );

    let mut style = preset_style(DefaultBrushPreset::GPen);
    style.blend_space = BlendSpace::Perceptual;
    style.opacity = 0.78;
    style.pooled_contact = true;
    if let Some(contact) = style.contact.as_mut() {
        contact.paper = 0.75;
    }
    style.grain = Some(BrushGrain { depth: 0.85, ..BrushGrain::default() });
    style.paper = Some(doc.paper_binding(tid));
    let dabs = build_sweep([0.65, 0.18, 0.42, 1.0], true, false);
    for (idx, chunk) in split_three(&dabs, 1).iter().enumerate() {
        let mut batch = dab_batch(tid, style.clone(), Rect::from_extent(extent));
        batch.stroke_id = StrokeId(2);
        batch.dab_count = chunk.len() as u32;
        batch.stroke_start = idx == 0;
        batch.stroke_end = false;
        submit_ready(
            &mut r,
            FramePacket {
                blend_space: BlendSpace::Perceptual,
                dabs: chunk,
                dab_batches: std::slice::from_ref(&batch),
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
    }
    complete(&r);

    let level = 3u32;
    let side = 1u32 << level;
    for page in [[0u32, 0], [1, 0]] {
        let base_view = base_page_view(&r, tid, page);
        for valid_size in [[PAGE_SIZE, PAGE_SIZE], [211, 173]] {
            let native = r.native_edit.is_some();
            let full = resolve_contact_page_with_tip(
                &mut r,
                color,
                tid,
                page,
                base_view.as_ref(),
                ResolveRegion { size: valid_size, valid_size, ..ResolveRegion::full_page() },
                native,
                wgpu::TextureFormat::Rgba32Float,
                None,
            )
            .expect("full contact resolve");
            let out_size = [valid_size[0].div_ceil(side), valid_size[1].div_ceil(side)];
            for (format, tol) in [
                (wgpu::TextureFormat::Rgba32Float, 1e-4f32),
                (wgpu::TextureFormat::Rgba16Float, 2e-3f32),
            ] {
                for reduce_perceptual in [false, true] {
                    let reduced = resolve_contact_page_with_tip(
                        &mut r,
                        color,
                        tid,
                        page,
                        base_view.as_ref(),
                        ResolveRegion {
                            size: out_size,
                            valid_size,
                            reduce_shift: level,
                            reduce_perceptual,
                            ..ResolveRegion::full_page()
                        },
                        native,
                        format,
                        None,
                    )
                    .expect("level 3 contact resolve");
                    let expected = cpu_reduce_level(&full, valid_size, level, reduce_perceptual);
                    assert_eq!(reduced.len(), expected.len());
                    for (i, (got, exp)) in reduced.iter().zip(&expected).enumerate() {
                        assert!(
                            got.iter().zip(exp).all(|(a, b)| (a - b).abs() <= tol),
                            "page {page:?} format={format:?} valid={valid_size:?} perceptual={reduce_perceptual} px {i}: got={got:?} expected={exp:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn contact_f32_tip_overlay_reduced_stride_private_page_and_estimates() {
    let extent = [512, 256];
    let color = doc_color();
    let (doc, tid) = make_case_doc(extent, "tip overlay", BlendSpace::Linear, false);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut init_pkt = packet(doc.scene(), extent);
    init_pkt.reset_layers = true;
    submit_settled(&mut r, init_pkt);

    let mut style = preset_style(DefaultBrushPreset::GPen);
    style.opacity = 0.72;
    style.pooled_contact = true;

    let prefix_color = [0.75f32, 0.12, 0.22, 1.0];
    let prefix_dab = Dab {
        center: Point { x: 112.0, y: 128.0 },
        radii: [42.0, 42.0],
        previous: [42.0, 42.0, 1.0, 0.0],
        contact: [0.8, 0.0, 0.0, 0.0],
        previous_contact: [0.8, 0.0, 0.0, 0.0],
        hardness: 0.6,
        flow: 0.55,
        ..dab(prefix_color)
    };
    let tip_dab_overlap = Dab {
        center: Point { x: 140.0, y: 128.0 },
        radii: [44.0, 44.0],
        previous: [44.0, 44.0, 1.0, 0.0],
        contact: [0.8, 0.0, 0.0, 0.0],
        previous_contact: [0.8, 0.0, 0.0, 0.0],
        hardness: 0.6,
        flow: 0.5,
        ..dab(prefix_color)
    };
    let private_color = [0.10f32, 0.25, 0.85, 1.0];
    let tip_dab_private = Dab {
        center: Point { x: 340.0, y: 128.0 },
        radii: [40.0, 40.0],
        previous: [40.0, 40.0, 1.0, 0.0],
        contact: [0.8, 0.0, 0.0, 0.0],
        previous_contact: [0.8, 0.0, 0.0, 0.0],
        hardness: 0.6,
        flow: 0.6,
        ..dab(private_color)
    };

    let mut r_full = WgpuRasterizer::new_native_headless(color).unwrap();
    submit_settled(&mut r_full, init_pkt);
    let combined_dabs = [prefix_dab, tip_dab_overlap];
    let mut full_batch = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    full_batch.stroke_id = StrokeId(10);
    full_batch.dab_count = combined_dabs.len() as u32;
    full_batch.stroke_start = true;
    full_batch.stroke_end = false;
    submit_ready(
        &mut r_full,
        FramePacket {
            dabs: &combined_dabs,
            dab_batches: std::slice::from_ref(&full_batch),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r_full);
    let expected_combined = resolve_contact_page_with_tip(
        &mut r_full,
        color,
        tid,
        [0, 0],
        None,
        ResolveRegion::full_page(),
        false,
        wgpu::TextureFormat::Rgba32Float,
        None,
    )
    .unwrap();

    let mut pre_batch = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    pre_batch.stroke_id = StrokeId(10);
    pre_batch.dab_count = 1;
    pre_batch.stroke_start = true;
    pre_batch.stroke_end = false;
    submit_ready(
        &mut r,
        FramePacket {
            dabs: std::slice::from_ref(&prefix_dab),
            dab_batches: std::slice::from_ref(&pre_batch),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);

    let tip_dabs = [tip_dab_overlap, tip_dab_private];
    let mut tip_batch = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    tip_batch.stroke_id = StrokeId(10);
    tip_batch.dab_count = tip_dabs.len() as u32;
    tip_batch.kind = DabBatchKind::Preview;
    assert_eq!(contact_tail_level_cap(std::slice::from_ref(&tip_batch), &tip_dabs), 6);
    assert_eq!(contact_tip_shift(3, 6, false), 3);
    assert_eq!(contact_tip_shift(3, 6, true), 0);
    assert_eq!(contact_tip_shift(9, 10, false), 8);
    assert_eq!(contact_tip_page_floats(0), 65_536);
    assert_eq!(contact_tip_page_floats(3), 1_024);
    assert_eq!(contact_tip_page_floats(8), 1);

    let mut prepared = vec![crate::DabGpu::ZERO; tip_dabs.len()];
    contact::prepare_dry_dabs(&style, r.device.working_space(), &tip_dabs, &mut prepared);
    let dabs_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("contact tip test dabs"),
        contents: crate::dab_bytes(&prepared),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let style_rec = crate::StyleGpu::brush(extent, &tip_batch, 1, &r.device, r.paper_style(&style));
    let style_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("contact tip test style"),
        contents: crate::style_bytes(&style_rec),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let style_group = crate::create_style_bind_group(&r.device, &r.style_layout, &style_buf);

    let scratch_floats = contact_tip_page_floats(0) * 2;
    let scratch_buf = r.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("contact tip scratch"),
        size: u64::from(scratch_floats) * 4,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    {
        let mut enc = submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: None });
        r.dispatch_contact_tip_pages(
            &mut enc,
            &style,
            &style_group,
            0,
            None,
            None,
            &dabs_buf,
            &scratch_buf,
            extent,
            0,
            &[
                ContactTipPage {
                    page: [0, 0],
                    offset_floats: 0,
                    local: PixelRect::full([PAGE_SIZE, PAGE_SIZE]),
                    dabs: 0..1,
                    fresh: true,
                },
                ContactTipPage {
                    page: [1, 0],
                    offset_floats: contact_tip_page_floats(0),
                    local: PixelRect::full([PAGE_SIZE, PAGE_SIZE]),
                    dabs: 1..2,
                    fresh: true,
                },
            ],
        )
        .unwrap();
        r.uploads.finish(&enc);
        enc.submit(&r.queue);
        complete(&r);
    }

    let resolved_overlap = resolve_contact_page_with_tip(
        &mut r,
        color,
        tid,
        [0, 0],
        None,
        ResolveRegion::full_page(),
        false,
        wgpu::TextureFormat::Rgba32Float,
        Some((&scratch_buf, ContactTipSlice { offset_floats: 0, shift: 0, pigment: None })),
    )
    .unwrap();
    for (i, (got, exp)) in resolved_overlap.iter().zip(&expected_combined).enumerate() {
        assert!(
            got.iter().zip(exp).all(|(a, b)| (a - b).abs() <= 1e-5),
            "stride-1 tip on committed px {i}: got={got:?} exp={exp:?}"
        );
    }

    let resolved_private = resolve_contact_page_with_tip(
        &mut r,
        color,
        tid,
        [1, 0],
        None,
        ResolveRegion::full_page(),
        false,
        wgpu::TextureFormat::Rgba32Float,
        Some((
            &scratch_buf,
            ContactTipSlice {
                offset_floats: contact_tip_page_floats(0),
                shift: 0,
                pigment: Some([private_color[0], private_color[1], private_color[2]]),
            },
        )),
    )
    .unwrap();
    let center_px = resolved_private[(128 * PAGE_SIZE + (340 - PAGE_SIZE)) as usize];
    assert!(center_px[3] > 0.3, "private tip-only page must resolve positive alpha");
    assert!(
        center_px[2] > center_px[0] * 4.0,
        "private tip-only page must use private blue pigment, got {center_px:?}"
    );
    assert!(
        !r.stamp.active.as_ref().unwrap().page_pigments.contains_key(&[1, 0]),
        "tip-only private page must not mutate persistent page_pigments"
    );

    {
        let mut enc = submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: None });
        r.dispatch_contact_tip_pages(
            &mut enc,
            &style,
            &style_group,
            0,
            None,
            None,
            &dabs_buf,
            &scratch_buf,
            extent,
            3,
            &[ContactTipPage {
                page: [0, 0],
                offset_floats: 0,
                local: PixelRect::full([PAGE_SIZE, PAGE_SIZE]),
                dabs: 0..1,
                fresh: true,
            }],
        )
        .unwrap();
        r.uploads.finish(&enc);
        enc.submit(&r.queue);
        complete(&r);
    }
    let resolved_reduced = resolve_contact_page_with_tip(
        &mut r,
        color,
        tid,
        [0, 0],
        None,
        ResolveRegion::full_page(),
        false,
        wgpu::TextureFormat::Rgba32Float,
        Some((&scratch_buf, ContactTipSlice { offset_floats: 0, shift: 3, pigment: None })),
    )
    .unwrap();
    let tip_center_idx = (128 * PAGE_SIZE + 140) as usize;
    assert!(
        (resolved_reduced[tip_center_idx][3] - expected_combined[tip_center_idx][3]).abs() <= 0.05,
        "reduced stride-8 tip must match at dab interior: reduced={:?} exact={:?}",
        resolved_reduced[tip_center_idx],
        expected_combined[tip_center_idx]
    );

    let mut r_open = WgpuRasterizer::new_native_headless(color).unwrap();
    submit_settled(&mut r_open, init_pkt);
    assert!(r_open.stamp.pools[StorageMode::ContactF32.index()].is_none());
    let generation = r_open.stamp.bump_generation();
    r_open.stamp.active = Some(StrokeResources::new(
        tid,
        StrokeId(11),
        generation,
        extent,
        false,
        0.0,
        style.clone(),
        StorageMode::ContactF32,
        [private_color[0], private_color[1], private_color[2]],
        r_open.empty_paper_view.clone(),
        r_open.paint_target_binding(&style).clone(),
        None,
    ));
    let scratch_open = r_open.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("contact open tip scratch"),
        size: u64::from(contact_tip_page_floats(3)) * 4,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let dabs_open = r_open.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("contact open dabs"),
        contents: crate::dab_bytes(&prepared),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let style_open_buf = r_open.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("contact open style"),
        contents: crate::style_bytes(&style_rec),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let style_open_group =
        crate::create_style_bind_group(&r_open.device, &r_open.style_layout, &style_open_buf);
    pollster::block_on(
        r_open
            .compilation
            .prepare_all(r_open.pipelines.stamp.contact_pipelines(false, false, true)),
    )
    .unwrap();
    {
        let mut enc =
            submission::CommandEncoder::new(&r_open.device, &wgpu::CommandEncoderDescriptor { label: None });
        r_open
            .dispatch_contact_tip_pages(
                &mut enc,
                &style,
                &style_open_group,
                0,
                None,
                None,
                &dabs_open,
                &scratch_open,
                extent,
                3,
                &[ContactTipPage {
                    page: [1, 0],
                    offset_floats: 0,
                    local: PixelRect::full([PAGE_SIZE, PAGE_SIZE]),
                    dabs: 1..2,
                    fresh: true,
                }],
            )
            .unwrap();
        r_open.uploads.finish(&enc);
        enc.submit(&r_open.queue);
        complete(&r_open);
    }
    let open_px = resolve_contact_page_with_tip(
        &mut r_open,
        color,
        tid,
        [1, 0],
        None,
        ResolveRegion::full_page(),
        false,
        wgpu::TextureFormat::Rgba32Float,
        Some((
            &scratch_open,
            ContactTipSlice {
                offset_floats: 0,
                shift: 3,
                pigment: Some([private_color[0], private_color[1], private_color[2]]),
            },
        )),
    )
    .unwrap();
    assert!(open_px[(128 * PAGE_SIZE + (340 - PAGE_SIZE)) as usize][3] > 0.3);
    assert!(
        r_open.stamp.pools[StorageMode::ContactF32.index()].is_none(),
        "preview-only tip must not allocate persistent ContactF32 pool"
    );

    r.stamp.pools[StorageMode::ContactF32.index()]
        .as_mut()
        .unwrap()
        .set_block_max_slots(64);
    let existing_new_slots_run = contact::PooledStrokeRun {
        target: tid,
        stroke_id: StrokeId(10),
        opacity: style.opacity,
        pages: BTreeMap::from([(
            [0, 0],
            contact::PooledPagePlan {
                slot_mask: 0xffff,
                pigment: Some([prefix_color[0], prefix_color[1], prefix_color[2]]),
                mixed: false,
            },
        )]),
        ends: false,
    };
    let same_block_plan = contact::PooledContactPlan::from_runs(vec![existing_new_slots_run]);
    let same_block_bytes =
        r.plan_contact_extra_bytes(packet(doc.scene(), extent), &same_block_plan, 0);
    assert_eq!(same_block_bytes, 0, "existing block 0 capacity 64 covers remaining slots on page [0,0]");

    let two_runs = vec![
        contact::PooledStrokeRun {
            target: tid,
            stroke_id: StrokeId(20),
            opacity: style.opacity,
            pages: BTreeMap::from([
                ([0, 0], contact::PooledPagePlan { slot_mask: 1, pigment: Some([1.0, 0.0, 0.0]), mixed: false }),
                ([1, 0], contact::PooledPagePlan { slot_mask: 1, pigment: Some([1.0, 0.0, 0.0]), mixed: false }),
            ]),
            ends: true,
        },
        contact::PooledStrokeRun {
            target: tid,
            stroke_id: StrokeId(21),
            opacity: style.opacity,
            pages: BTreeMap::from([
                ([0, 0], contact::PooledPagePlan { slot_mask: 1, pigment: Some([0.0, 1.0, 0.0]), mixed: false }),
                ([1, 0], contact::PooledPagePlan { slot_mask: 1, pigment: Some([0.0, 1.0, 0.0]), mixed: false }),
            ]),
            ends: true,
        },
    ];
    let multi_run_plan = contact::PooledContactPlan::from_runs(two_runs);
    let multi_run_bytes = r.plan_contact_extra_bytes(packet(doc.scene(), extent), &multi_run_plan, 0);
    assert_eq!(
        multi_run_bytes,
        64 * StorageMode::ContactF32.slot_bytes(),
        "two runs touching same pages must charge each stroke and spill into an extra block"
    );

    r.stamp.pools[StorageMode::ContactF32.index()]
        .as_mut()
        .unwrap()
        .set_block_max_slots(16);
    let stamp_style = stamp_style(
        layer_core::BrushAccumulation::Flow,
        1.0,
        BlendSpace::Linear,
        layer_core::BrushBlendMode::Normal,
    );
    let stamp_dab = make_dab([64.0, 64.0], 20.0, [1.0, 0.0, 0.0, 1.0], 0.5, 0.8);
    let stamp_batch = make_batch(
        tid,
        30,
        DabBatchKind::Persistent,
        true,
        false,
        0,
        1,
        stamp_style,
        extent,
    );
    let stamp_pkt = FramePacket {
        dabs: std::slice::from_ref(&stamp_dab),
        dab_batches: std::slice::from_ref(&stamp_batch),
        ..packet(doc.scene(), extent)
    };
    assert_eq!(
        r.plan_stamp_extra_bytes(stamp_pkt),
        0,
        "full ContactF32 block must not force stamp fast check onto slow path"
    );
}

#[test]
fn contact_f32_513_pages_discard_and_reuse() {
    let cols = 24u32;
    let rows = 22u32;
    let extent = [cols * PAGE_SIZE, rows * PAGE_SIZE];
    let color = doc_color();
    let (doc, tid) = make_case_doc(extent, "513 pages", BlendSpace::Linear, false);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut init_pkt = packet(doc.scene(), extent);
    init_pkt.reset_layers = true;
    submit_settled(&mut r, init_pkt);

    let limit_slots = ((128u64 * 1024 * 1024) / StorageMode::ContactF32.slot_bytes()) as u32;
    assert_eq!(limit_slots, 8192);
    let mixed_limit_slots = ((128u64 * 1024 * 1024) / StorageMode::ContactMixed.slot_bytes()) as u32;
    assert_eq!(mixed_limit_slots / contact::CONTACT_PAGE_RESERVE, 102);
    r.stamp.pools[StorageMode::ContactF32.index()] = Some(BlockPool::with_max_slots(
        &r.device,
        &r.raster_tiers.paint,
        StorageMode::ContactF32,
        limit_slots,
    ));
    r.stamp.pools[StorageMode::ContactMixed.index()] = Some(BlockPool::with_max_slots(
        &r.device,
        &r.raster_tiers.paint,
        StorageMode::ContactMixed,
        mixed_limit_slots,
    ));

    let page_coord = |idx: u32| [idx % cols, idx / cols];
    let page_dab = |page: [u32; 2], local_xy: [f32; 2], rgb: [f32; 3]| Dab {
        center: Point {
            x: page[0] as f32 * PAGE_SIZE as f32 + local_xy[0],
            y: page[1] as f32 * PAGE_SIZE as f32 + local_xy[1],
        },
        radii: [12.0, 12.0],
        previous: [12.0, 12.0, 1.0, 0.0],
        contact: [0.85, 0.0, 0.0, 0.0],
        previous_contact: [0.85, 0.0, 0.0, 0.0],
        hardness: 0.85,
        flow: 0.9,
        ..dab([rgb[0], rgb[1], rgb[2], 1.0])
    };

    let mut style = preset_style(DefaultBrushPreset::GPen);
    style.opacity = 0.8;
    style.pooled_contact = true;

    let sweep_color = [0.82f32, 0.16, 0.28];
    let first_512: Vec<Dab> = (0..512u32)
        .map(|i| page_dab(page_coord(i), [32.0, 32.0], sweep_color))
        .collect();
    let mut b0 = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b0.stroke_id = StrokeId(2);
    b0.dab_count = first_512.len() as u32;
    b0.stroke_start = true;
    b0.stroke_end = false;
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &first_512,
            dab_batches: std::slice::from_ref(&b0),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);

    {
        let pool = r.stamp.pools[StorageMode::ContactF32.index()].as_ref().unwrap();
        assert_eq!(pool.block_count(), 1);
        assert_eq!(pool.reserved_slots(), 512 * contact::CONTACT_PAGE_RESERVE);
        assert_eq!(r.stamp.active.as_ref().unwrap().committed_pages.len(), 512);
    }

    let page_511 = page_coord(511);
    let page_512 = page_coord(512);
    let page_513 = page_coord(513);

    let dab_512 = page_dab(page_512, [32.0, 32.0], sweep_color);
    let mut b_512 = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_512.stroke_id = StrokeId(2);
    b_512.dab_count = 1;
    b_512.stroke_start = false;
    b_512.stroke_end = false;

    let pkt_512 = FramePacket {
        dabs: std::slice::from_ref(&dab_512),
        dab_batches: std::slice::from_ref(&b_512),
        ..packet(doc.scene(), extent)
    };
    let mut tiles_512 = crate::brush_tiles::plan_packet(pkt_512, |t| r.target_extent(t)).unwrap();
    let plan_512 = r.build_pooled_contact_plan(pkt_512, &tiles_512).unwrap();
    assert_eq!(
        r.plan_contact_extra_bytes(pkt_512, &plan_512, 0),
        128 * 1024 * 1024,
        "513th page at 128 MiB limit must estimate one extra 128 MiB block"
    );
    r.pooled_contact_plan = Some(plan_512);
    {
        let mut discarded =
            submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: None });
        r.prepare_uploads(pkt_512, &mut tiles_512, &mut discarded).unwrap();
        r.encode_pooled_contact_batch(&mut discarded, 0, &b_512, &tiles_512[0]).unwrap();
        assert_eq!(r.stamp.pools[StorageMode::ContactF32.index()].as_ref().unwrap().block_count(), 2);
        assert_eq!(r.stamp.active.as_ref().unwrap().committed_pages.len(), 513);
    }
    r.pooled_contact_plan = None;
    r.reconcile_stamp_frame();
    {
        let pool = r.stamp.pools[StorageMode::ContactF32.index()].as_ref().unwrap();
        assert_eq!(pool.block_count(), 1, "discarding 513th page must roll back block 1");
        assert_eq!(pool.reserved_slots(), 512 * contact::CONTACT_PAGE_RESERVE);
        assert!(!pool.has_duplicate_free_slots());
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!(active.committed_pages.len(), 512);
        assert!(!active.committed_pages.contains(&page_512));
    }

    submit_ready(&mut r, pkt_512).unwrap();
    complete(&r);
    {
        let pool = r.stamp.pools[StorageMode::ContactF32.index()].as_ref().unwrap();
        assert_eq!(pool.block_count(), 2);
        assert_eq!(pool.reserved_slots(), 513 * contact::CONTACT_PAGE_RESERVE);
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!(active.committed_pages.len(), 513);
        assert_eq!(active.page_blocks[StorageMode::ContactF32.index()][&page_511].0, 0);
        assert_eq!(active.page_blocks[StorageMode::ContactF32.index()][&page_512].0, 1);
    }

    let sig_before = r.stamp.overlay_signature(tid).unwrap();
    let live_511_before = resolve_contact_page_with_tip(
        &mut r,
        color,
        tid,
        page_511,
        None,
        ResolveRegion::full_page(),
        true,
        wgpu::TextureFormat::Rgba32Float,
        None,
    )
    .unwrap();
    let live_512_before = resolve_contact_page_with_tip(
        &mut r,
        color,
        tid,
        page_512,
        None,
        ResolveRegion::full_page(),
        true,
        wgpu::TextureFormat::Rgba32Float,
        None,
    )
    .unwrap();
    assert!(live_511_before[(32 * PAGE_SIZE + 32) as usize][3] > 0.5);
    assert!(live_512_before[(32 * PAGE_SIZE + 32) as usize][3] > 0.5);

    let dabs_discard = [
        page_dab(page_511, [220.0, 220.0], sweep_color),
        page_dab(page_513, [32.0, 32.0], sweep_color),
    ];
    let mut b_discard = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_discard.stroke_id = StrokeId(2);
    b_discard.dab_count = dabs_discard.len() as u32;
    b_discard.stroke_start = false;
    b_discard.stroke_end = false;
    let pkt_discard = FramePacket {
        dabs: &dabs_discard,
        dab_batches: std::slice::from_ref(&b_discard),
        ..packet(doc.scene(), extent)
    };
    let mut tiles_discard = crate::brush_tiles::plan_packet(pkt_discard, |t| r.target_extent(t)).unwrap();
    r.pooled_contact_plan = r.build_pooled_contact_plan(pkt_discard, &tiles_discard);
    {
        let mut discarded =
            submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: None });
        r.prepare_uploads(pkt_discard, &mut tiles_discard, &mut discarded).unwrap();
        r.encode_pooled_contact_batch(&mut discarded, 0, &b_discard, &tiles_discard[0]).unwrap();
        assert_eq!(r.stamp.active.as_ref().unwrap().committed_pages.len(), 514);
    }
    r.pooled_contact_plan = None;
    r.reconcile_stamp_frame();
    {
        let pool = r.stamp.pools[StorageMode::ContactF32.index()].as_ref().unwrap();
        assert_eq!(pool.block_count(), 2);
        assert_eq!(pool.reserved_slots(), 513 * contact::CONTACT_PAGE_RESERVE);
        assert!(!pool.has_duplicate_free_slots());
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!(active.committed_pages.len(), 513);
        assert!(!active.committed_pages.contains(&page_513));
        assert!(!active.page_pigments.contains_key(&page_513));
        assert!(!active.committed_slots.contains_key(&[page_511[0] * 4 + 3, page_511[1] * 4 + 3]));
        let sig_after = r.stamp.overlay_signature(tid).unwrap();
        assert_eq!(sig_after.committed.root(), sig_before.committed.root());
        assert_eq!(sig_after.tip.root(), sig_before.tip.root());
    }
    let live_511_after_discard = resolve_contact_page_with_tip(
        &mut r,
        color,
        tid,
        page_511,
        None,
        ResolveRegion::full_page(),
        true,
        wgpu::TextureFormat::Rgba32Float,
        None,
    )
    .unwrap();
    assert_eq!(
        live_511_after_discard[(220 * PAGE_SIZE + 220) as usize][3],
        0.0,
        "discarded slot on block-0 page must stay clear"
    );
    assert_eq!(
        live_511_after_discard[(32 * PAGE_SIZE + 32) as usize].map(f32::to_bits),
        live_511_before[(32 * PAGE_SIZE + 32) as usize].map(f32::to_bits),
    );

    let promo_color = [0.12f32, 0.28, 0.88];
    let dabs_promote_511 = [
        page_dab(page_511, [32.0, 32.0], promo_color),
        page_dab(page_511, [220.0, 220.0], promo_color),
    ];
    let mut b_promote_511 = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_promote_511.stroke_id = StrokeId(2);
    b_promote_511.dab_count = dabs_promote_511.len() as u32;
    b_promote_511.stroke_start = false;
    b_promote_511.stroke_end = false;
    let pkt_promote_511 = FramePacket {
        dabs: &dabs_promote_511,
        dab_batches: std::slice::from_ref(&b_promote_511),
        ..packet(doc.scene(), extent)
    };
    pollster::block_on(
        r.compilation
            .prepare_all(r.pipelines.stamp.contact_mixed_pipelines(false, false, true)),
    )
    .unwrap();
    let mut tiles_promote =
        crate::brush_tiles::plan_packet(pkt_promote_511, |t| r.target_extent(t)).unwrap();
    let plan_promote = r.build_pooled_contact_plan(pkt_promote_511, &tiles_promote).unwrap();
    assert!(plan_promote.persistent_runs[0].pages[&page_511].mixed);
    assert_eq!(
        r.plan_contact_extra_bytes(pkt_promote_511, &plan_promote, 0),
        u64::from(SlotPool::INITIAL_SLOTS) * StorageMode::ContactMixed.slot_bytes(),
        "promoting one page on cold ContactMixed pool must charge block 0 initial capacity"
    );
    r.pooled_contact_plan = Some(plan_promote);
    {
        let mut discarded =
            submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: None });
        r.prepare_uploads(pkt_promote_511, &mut tiles_promote, &mut discarded).unwrap();
        r.encode_pooled_contact_batch(&mut discarded, 0, &b_promote_511, &tiles_promote[0])
            .unwrap();
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!(active.page_primary_mode(page_511), Some(StorageMode::ContactMixed));
        assert_eq!(active.page_primary_mode(page_512), Some(StorageMode::ContactF32));
        assert!(active.mixed_primaries);
        assert!(!active.page_blocks[StorageMode::ContactF32.index()].contains_key(&page_511));
        assert!(active.page_blocks[StorageMode::ContactMixed.index()].contains_key(&page_511));
        assert_eq!(r.stamp.pools[StorageMode::ContactMixed.index()].as_ref().unwrap().block_count(), 1);
    }
    r.pooled_contact_plan = None;
    r.reconcile_stamp_frame();
    {
        let scalar_pool = r.stamp.pools[StorageMode::ContactF32.index()].as_ref().unwrap();
        let mixed_pool = r.stamp.pools[StorageMode::ContactMixed.index()].as_ref().unwrap();
        assert_eq!(scalar_pool.block_count(), 2);
        assert_eq!(scalar_pool.reserved_slots(), 513 * contact::CONTACT_PAGE_RESERVE);
        assert!(!scalar_pool.has_duplicate_free_slots());
        assert_eq!(mixed_pool.block_count(), 0, "discarded promotion must roll back ContactMixed block 0");
        assert_eq!(mixed_pool.reserved_slots(), 0);
        assert!(!mixed_pool.has_duplicate_free_slots());
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!(active.page_primary_mode(page_511), Some(StorageMode::ContactF32));
        assert!(!active.mixed_primaries);
        assert_eq!(active.page_blocks[StorageMode::ContactF32.index()][&page_511].0, 0);
        assert!(active.page_blocks[StorageMode::ContactMixed.index()].is_empty());
        assert!(!active.committed_slots.contains_key(&[page_511[0] * 4 + 3, page_511[1] * 4 + 3]));
        let sig_after = r.stamp.overlay_signature(tid).unwrap();
        assert_eq!(sig_after.committed.root(), sig_before.committed.root());
    }
    let live_511_after_promo_discard = resolve_contact_page_with_tip(
        &mut r,
        color,
        tid,
        page_511,
        None,
        ResolveRegion::full_page(),
        true,
        wgpu::TextureFormat::Rgba32Float,
        None,
    )
    .unwrap();
    assert_eq!(
        live_511_after_promo_discard[(32 * PAGE_SIZE + 32) as usize].map(f32::to_bits),
        live_511_before[(32 * PAGE_SIZE + 32) as usize].map(f32::to_bits),
    );
    assert_eq!(live_511_after_promo_discard[(220 * PAGE_SIZE + 220) as usize][3], 0.0);

    submit_ready(&mut r, pkt_promote_511).unwrap();
    complete(&r);
    r.reconcile_stamp_frame();
    {
        let scalar_pool = r.stamp.pools[StorageMode::ContactF32.index()].as_ref().unwrap();
        let mixed_pool = r.stamp.pools[StorageMode::ContactMixed.index()].as_ref().unwrap();
        assert_eq!(scalar_pool.block_count(), 2);
        assert_eq!(scalar_pool.reserved_slots(), 512 * contact::CONTACT_PAGE_RESERVE);
        assert!(!scalar_pool.has_duplicate_free_slots());
        assert_eq!(mixed_pool.block_count(), 1);
        assert_eq!(mixed_pool.reserved_slots(), contact::CONTACT_PAGE_RESERVE);
        assert!(!mixed_pool.has_duplicate_free_slots());
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!(active.page_primary_mode(page_511), Some(StorageMode::ContactMixed));
        assert_eq!(active.page_primary_mode(page_512), Some(StorageMode::ContactF32));
        assert!(active.mixed_primaries);
        assert_eq!(active.page_blocks[StorageMode::ContactF32.index()][&page_512].0, 1);
        assert_eq!(active.page_blocks[StorageMode::ContactMixed.index()][&page_511].0, 0);
    }
    let live_511_promoted = resolve_contact_page_with_tip(
        &mut r,
        color,
        tid,
        page_511,
        None,
        ResolveRegion::full_page(),
        true,
        wgpu::TextureFormat::Rgba32Float,
        None,
    )
    .unwrap();
    let promo_px = live_511_promoted[(32 * PAGE_SIZE + 32) as usize];
    assert!(
        promo_px[3] > 0.5 && promo_px[2] > promo_px[0],
        "promoted page 511 must show blue over red at o=0.8, got {promo_px:?}"
    );
    let fresh_mixed_px = live_511_promoted[(220 * PAGE_SIZE + 220) as usize];
    assert!(
        fresh_mixed_px[3] > 0.5 && fresh_mixed_px[2] > fresh_mixed_px[0] * 3.0,
        "fresh slot on promoted page 511 must show pure blue, got {fresh_mixed_px:?}"
    );
    let live_512_neighbor = resolve_contact_page_with_tip(
        &mut r,
        color,
        tid,
        page_512,
        None,
        ResolveRegion::full_page(),
        true,
        wgpu::TextureFormat::Rgba32Float,
        None,
    )
    .unwrap();
    assert_eq!(
        live_512_neighbor[(32 * PAGE_SIZE + 32) as usize].map(f32::to_bits),
        live_512_before[(32 * PAGE_SIZE + 32) as usize].map(f32::to_bits),
        "neighboring block-1 page 512 must stay untouched during page 511 promotion"
    );

    let dab_513 = page_dab(page_513, [32.0, 32.0], sweep_color);
    let mut b_513 = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_513.stroke_id = StrokeId(2);
    b_513.dab_count = 1;
    b_513.stroke_start = false;
    b_513.stroke_end = true;
    let pub_rev = RasterRevision::pending();
    submit_settled(
        &mut r,
        FramePacket {
            dabs: std::slice::from_ref(&dab_513),
            dab_batches: std::slice::from_ref(&b_513),
            stamp_publication: Some((tid, &pub_rev)),
            ..packet(doc.scene(), extent)
        },
    );
    wait_host_backed(&pub_rev);
    complete(&r);
    r.reconcile_stamp_frame();

    let _ = r.stamp.set_display(StampDisplay { hidden: Some(StrokeId(2)) });
    let before_reader = r.stamp.display_base_data(tid).expect("predecessor reader retained");
    assert!(before_reader.tiles.get(&TileKey { plane: RasterPlane::Color, coordinate: page_511 }).is_none());
    assert!(before_reader.tiles.get(&TileKey { plane: RasterPlane::Color, coordinate: page_512 }).is_none());
    assert!(before_reader.tiles.get(&TileKey { plane: RasterPlane::Color, coordinate: page_513 }).is_none());
    let _ = r.stamp.set_display(StampDisplay::default());

    for (page, expected_32, expected_220) in [
        (page_511, promo_px, fresh_mixed_px),
        (page_512, live_512_before[(32 * PAGE_SIZE + 32) as usize], [0.0; 4]),
        (page_513, live_512_before[(32 * PAGE_SIZE + 32) as usize], [0.0; 4]),
    ] {
        let tile_u8 = published_tile_u8(&pub_rev, page);
        let got_32 = tile_u8[(32 * PAGE_SIZE + 32) as usize];
        let exp_32 = store_u8(expected_32).map(|v| v.clamp(0, 255) as u8);
        assert_u8_pair_close("513-page merge", page, (32 * PAGE_SIZE + 32) as usize, exp_32, got_32);
        let got_220 = tile_u8[(220 * PAGE_SIZE + 220) as usize];
        let exp_220 = store_u8(expected_220).map(|v| v.clamp(0, 255) as u8);
        assert_u8_pair_close("513-page merge corner", page, (220 * PAGE_SIZE + 220) as usize, exp_220, got_220);
    }

    let (cap_before, bytes_before) = {
        let pool = r.stamp.pools[StorageMode::ContactF32.index()].as_mut().unwrap();
        assert!(pool.is_idle(), "ContactF32 pool must be idle after 514-page merge");
        assert!(pool.block_count() <= 1, "idle extra block 1 must be released");
        assert!(!pool.has_duplicate_free_slots());
        (pool.first_capacity(), pool.storage_bytes())
    };
    let (mixed_cap_before, mixed_bytes_before) = {
        let pool = r.stamp.pools[StorageMode::ContactMixed.index()].as_mut().unwrap();
        assert!(pool.is_idle(), "ContactMixed pool must be idle after 514-page merge");
        assert_eq!(pool.block_count(), 1);
        assert!(!pool.has_duplicate_free_slots());
        (pool.first_capacity(), pool.storage_bytes())
    };
    assert!(cap_before >= 512);
    assert!(mixed_cap_before >= SlotPool::INITIAL_SLOTS);

    let reuse_color = [0.14f32, 0.72, 0.30];
    let reuse_color_b = [0.85f32, 0.70, 0.12];
    let mut reuse_dabs: Vec<Dab> = (0..64u32)
        .map(|i| page_dab(page_coord(i), [96.0, 96.0], reuse_color))
        .collect();
    reuse_dabs.push(page_dab(page_coord(0), [96.0, 96.0], reuse_color_b));
    let mut b_reuse = dab_batch(tid, style, Rect::from_extent(extent));
    b_reuse.stroke_id = StrokeId(3);
    b_reuse.dab_count = reuse_dabs.len() as u32;
    b_reuse.stroke_start = true;
    b_reuse.stroke_end = false;
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &reuse_dabs,
            dab_batches: std::slice::from_ref(&b_reuse),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);

    {
        let scalar_pool = r.stamp.pools[StorageMode::ContactF32.index()].as_ref().unwrap();
        assert_eq!(scalar_pool.block_count(), 1);
        assert_eq!(scalar_pool.first_capacity(), cap_before, "second stroke must reuse freed scalar slots without growing");
        assert_eq!(scalar_pool.storage_bytes(), bytes_before);
        assert!(!scalar_pool.has_duplicate_free_slots());
        let mixed_pool = r.stamp.pools[StorageMode::ContactMixed.index()].as_ref().unwrap();
        assert_eq!(mixed_pool.block_count(), 1);
        assert_eq!(mixed_pool.first_capacity(), mixed_cap_before, "second stroke must reuse freed mixed slots without growing");
        assert_eq!(mixed_pool.storage_bytes(), mixed_bytes_before);
        assert!(!mixed_pool.has_duplicate_free_slots());
    }
    let reuse_mixed_px = resolve_contact_page_with_tip(
        &mut r,
        color,
        tid,
        page_coord(0),
        None,
        ResolveRegion::full_page(),
        true,
        wgpu::TextureFormat::Rgba32Float,
        None,
    )
    .unwrap();
    let reused_center = reuse_mixed_px[(96 * PAGE_SIZE + 96) as usize];
    assert!(reused_center[3] > 0.5 && reused_center[0] > reused_center[2] * 2.0);
    assert_eq!(
        reuse_mixed_px[(32 * PAGE_SIZE + 32) as usize][3],
        0.0,
        "reused mixed slot must not retain stale coverage from earlier stroke"
    );
    let reuse_scalar_px = resolve_contact_page_with_tip(
        &mut r,
        color,
        tid,
        page_coord(1),
        None,
        ResolveRegion::full_page(),
        true,
        wgpu::TextureFormat::Rgba32Float,
        None,
    )
    .unwrap();
    let reused_scalar_center = reuse_scalar_px[(96 * PAGE_SIZE + 96) as usize];
    assert!(reused_scalar_center[3] > 0.5 && reused_scalar_center[1] > reused_scalar_center[0] * 3.0);
    assert_eq!(
        reuse_scalar_px[(32 * PAGE_SIZE + 32) as usize][3],
        0.0,
        "reused scalar slot must not retain stale coverage from earlier stroke"
    );
}

fn view_at_level(extent: [u32; 2], level: u32) -> ViewState {
    let div = 1u32 << level;
    let mut view = crate::test_support::view([
        extent[0].div_ceil(div).max(1),
        extent[1].div_ceil(div).max(1),
    ]);
    let s = 1.0 / div as f32;
    view.document_to_surface = [s, 0.0, 0.0, s, 0.0, 0.0];
    view
}

fn view_window_l0(origin: [u32; 2], size: [u32; 2]) -> ViewState {
    let mut view = crate::test_support::view(size);
    view.document_to_surface = [1.0, 0.0, 0.0, 1.0, -(origin[0] as f32), -(origin[1] as f32)];
    view
}

fn max_rgba_diff_at(a: &[[f32; 4]], b: &[[f32; 4]]) -> (f32, usize, [f32; 4], [f32; 4]) {
    assert_eq!(a.len(), b.len());
    let mut best = (0.0f32, 0usize, [0.0; 4], [0.0; 4]);
    for (i, (&x, &y)) in a.iter().zip(b).enumerate() {
        let d = x
            .iter()
            .zip(&y)
            .map(|(c, e)| (c - e).abs())
            .fold(0.0f32, f32::max);
        if d > best.0 {
            best = (d, i, x, y);
        }
    }
    best
}

fn max_rgba_diff(a: &[[f32; 4]], b: &[[f32; 4]]) -> f32 {
    max_rgba_diff_at(a, b).0
}

fn assert_display_u8_close(label: &str, got: &[[f32; 4]], exp: &[[f32; 4]]) {
    assert_eq!(got.len(), exp.len());
    let mut worst_u8 = 0i32;
    let mut worst_i = 0usize;
    for (i, (&g, &e)) in got.iter().zip(exp).enumerate() {
        let gu = store_u8(g);
        let eu = store_u8(e);
        let ga = gu[3];
        let ea = eu[3];
        let da = (ga - ea).abs();
        let dc = (0..3)
            .map(|c| ((gu[c] * ga + 127) / 255 - (eu[c] * ea + 127) / 255).abs())
            .max()
            .unwrap();
        let d = da.max(dc);
        if d > worst_u8 {
            worst_u8 = d;
            worst_i = i;
        }
    }
    assert!(
        worst_u8 <= 1,
        "{label}: max u8 diff={worst_u8} at idx {worst_i} got={:?} ({:?}) exp={:?} ({:?})",
        got[worst_i],
        store_u8(got[worst_i]),
        exp[worst_i],
        store_u8(exp[worst_i])
    );
}

fn exact_pick_rgba(
    r: &mut WgpuRasterizer,
    source: ColorSampleSource,
    position: [u32; 2],
    id: u64,
) -> [f32; 4] {
    color_sample(
        r,
        ColorSampleRequest {
            request_id: id,
            source,
            position,
            area: ColorSampleArea::Point,
        },
    )
    .rgba
}

fn capture_level_pixels(r: &mut WgpuRasterizer, extent: [u32; 2], level: u32) -> (i32, Vec<[f32; 4]>) {
    let cache = pollster::block_on(r.render_whole_document_capture(view_at_level(extent, level)))
        .unwrap()
        .expect("whole document capture");
    let root = cache.pixels.committed_root().expect("committed capture root");
    (cache.plan.level, float_pixels(r, root.view().texture()))
}

fn giant_contact_style(diameter: f32, opacity: f32, pooled_contact: bool) -> layer_render::DabStyle {
    let mut style = preset_style(DefaultBrushPreset::GPen);
    style.diameter = diameter;
    style.opacity = opacity;
    style.blend_space = BlendSpace::Linear;
    style.pooled_contact = pooled_contact;
    style
}

fn round_dab(center: [f32; 2], radius: f32, color: [f32; 4], flow: f32) -> Dab {
    Dab {
        center: Point { x: center[0], y: center[1] },
        radii: [radius, radius],
        rotation: [1.0, 0.0],
        motion: [0.0, 0.0],
        previous: [radius, radius, 1.0, 0.0],
        contact: [0.85, 0.0, 0.0, 0.0],
        previous_contact: [0.85, 0.0, 0.0, 0.0],
        hardness: 0.78,
        flow,
        ..dab(color)
    }
}

fn assert_rgba_close(label: &str, got: [f32; 4], exp: [f32; 4], tol: f32) {
    let diff = got
        .iter()
        .zip(&exp)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(diff <= tol, "{label}: diff={diff} > {tol} got={got:?} exp={exp:?}");
}

#[test]
fn contact_f32_10k_opening_tip_forced_scratch_reuse_pan_replace_pick_second_view_and_withdraw() {
    let extent = [2304, 2304];
    let color = doc_color();
    let mut doc = paint_document(extent, "Layer");
    let working = crate::layer_tests::placement::occurrence_id(&doc);
    let tid = target(&doc);
    let SourceTarget::Paint(paint_h) = tid else { unreachable!() };

    let mut r_pooled = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut r_ord = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut r_commit_only = WgpuRasterizer::new_native_headless(color).unwrap();
    for r in [&mut r_pooled, &mut r_ord, &mut r_commit_only] {
        r.set_working_layer(Some(working));
    }

    let ground_rev = RasterRevision::pending();
    doc.artwork.paint.get_mut(paint_h).unwrap().raster = ground_rev.clone();
    let ground_style = giant_contact_style(600.0, 1.0, false);
    let ground_dabs = vec![
        round_dab([500.0, 1152.0], 420.0, [0.22, 0.54, 0.34, 0.65], 1.0),
        round_dab([1152.0, 1152.0], 460.0, [0.58, 0.44, 0.18, 0.75], 1.0),
        round_dab([1720.0, 1152.0], 420.0, [0.35, 0.28, 0.56, 0.70], 1.0),
    ];
    let mut ground_batch = dab_batch(tid, ground_style, Rect::from_extent(extent));
    ground_batch.stroke_id = StrokeId(1);
    ground_batch.dab_count = ground_dabs.len() as u32;
    ground_batch.stroke_start = true;
    ground_batch.stroke_end = true;
    let view_q = view_at_level(extent, 2);
    submit_settled(
        &mut r_pooled,
        FramePacket {
            dabs: &ground_dabs,
            dab_batches: std::slice::from_ref(&ground_batch),
            view: view_q,
            blend_space: BlendSpace::Linear,
            ..packet(doc.scene(), extent)
        },
    );
    wait_host_backed(&ground_rev);
    let settle_ground = FramePacket {
        dabs: &[],
        dab_batches: &[],
        view: view_q,
        blend_space: BlendSpace::Linear,
        ..packet(doc.scene(), extent)
    };
    for r in [&mut r_ord, &mut r_commit_only] {
        submit_settled(r, settle_ground);
    }
    let ground_center = exact_pick_rgba(&mut r_pooled, ColorSampleSource::Composite, [1152, 1152], 1);
    assert!(ground_center[3] > 0.5);

    let open_color = [0.84, 0.22, 0.14, 0.80];
    let open_dab = round_dab([1152.0, 1152.0], 5000.0, open_color, 0.65);
    let mut open_batch_pooled = dab_batch(
        tid,
        giant_contact_style(10_000.0, 0.85, true),
        Rect::from_extent(extent),
    );
    open_batch_pooled.kind = DabBatchKind::Preview;
    open_batch_pooled.stroke_id = StrokeId(2);
    open_batch_pooled.stroke_start = true;
    open_batch_pooled.stroke_end = false;
    open_batch_pooled.dab_count = 1;
    let mut open_batch_ord = open_batch_pooled.clone();
    open_batch_ord.style.pooled_contact = false;

    submit_published(
        &mut r_pooled,
        FramePacket {
            dabs: std::slice::from_ref(&open_dab),
            dab_batches: std::slice::from_ref(&open_batch_pooled),
            view: view_q,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: std::slice::from_ref(&open_dab),
            dab_batches: std::slice::from_ref(&open_batch_ord),
            view: view_q,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );

    assert!(
        r_pooled.stamp.pools[StorageMode::ContactF32.index()].is_none(),
        "preview-only 10k opening must not allocate persistent ContactF32 pool"
    );
    assert!(
        r_pooled.stamp.preview_pools.iter().all(Option::is_none),
        "10k contact tip must never truncate into stamp preview_pools"
    );
    assert_eq!(
        r_pooled.stamp.contact_tip_scratch.capacity_bytes(),
        contact::MAX_CONTACT_TIP_SCRATCH_BYTES,
        "81-page 10k opening tip must cap reusable scratch at 16 MiB"
    );
    assert!(
        r_pooled.stamp.overlay_signature(tid).is_some_and(|sig| sig.tip_id != 0),
        "preview-only opening must be visible through overlay queries with zero committed slots"
    );

    let before = PassCounts::snapshot();
    let (cap_lvl, l0_cap) = capture_level_pixels(&mut r_pooled, extent, 0);
    assert_eq!(cap_lvl, 0);
    let after = PassCounts::snapshot();
    let slice_batches = after.material_batches.saturating_sub(before.material_batches);
    assert!(
        slice_batches >= 2,
        "81 full-resolution tip pages must split across at least 2 slices reusing 16 MiB scratch, got {slice_batches}"
    );
    for sample_pt in [[64u32, 64], [1152, 1152], [2240, 2240]] {
        let got = l0_cap[(sample_pt[1] * extent[0] + sample_pt[0]) as usize];
        let straight = exact_pick_rgba(&mut r_ord, ColorSampleSource::Composite, sample_pt, 10);
        let exp = [
            straight[0] * straight[3],
            straight[1] * straight[3],
            straight[2] * straight[3],
            straight[3],
        ];
        assert_rgba_close("10k opening forced-reuse slice pixel", got, exp, 1.0 / 255.0 + 1e-3);
    }

    let withdraw_pkt = FramePacket {
        dabs: &[],
        dab_batches: &[],
        view: view_q,
        blend_space: BlendSpace::Linear,
        composite_all: false,
        ..packet(doc.scene(), extent)
    };
    submit_published(&mut r_pooled, withdraw_pkt);
    submit_published(&mut r_ord, withdraw_pkt);
    assert!(!r_pooled.stamp.has_active(), "withdrawing preview-only opening must drop owner");
    assert_eq!(
        r_pooled.stamp.contact_tip_scratch.capacity_bytes(),
        0,
        "scratch must be released when preview tail goes"
    );
    let after_open_withdraw =
        exact_pick_rgba(&mut r_pooled, ColorSampleSource::Composite, [1152, 1152], 11);
    assert_rgba_close("opening withdrawal restores ground", after_open_withdraw, ground_center, 1e-4);

    let stroke_color = [0.16, 0.42, 0.88, 0.85];
    let stroke_style_pooled = giant_contact_style(220.0, 0.85, true);
    let stroke_style_ord = giant_contact_style(220.0, 0.85, false);
    let committed_dabs = vec![
        round_dab([340.0, 1152.0], 95.0, stroke_color, 0.70),
        round_dab([420.0, 1152.0], 95.0, stroke_color, 0.70),
        round_dab([500.0, 1152.0], 95.0, stroke_color, 0.70),
    ];
    let tail_a_dabs = vec![
        round_dab([940.0, 1152.0], 95.0, stroke_color, 0.70),
        round_dab([1020.0, 1152.0], 95.0, stroke_color, 0.70),
    ];
    let tail_b_dabs = vec![
        round_dab([1440.0, 1152.0], 95.0, stroke_color, 0.70),
        round_dab([1520.0, 1152.0], 95.0, stroke_color, 0.70),
    ];

    let mut dabs_with_a = committed_dabs.clone();
    dabs_with_a.extend_from_slice(&tail_a_dabs);
    let make_stroke_batches = |style: layer_render::DabStyle, preview_len: u32, with_commit: bool| {
        let mut batches = Vec::new();
        let mut first = 0u32;
        if with_commit {
            let mut b = dab_batch(tid, style.clone(), dab_reach_rect(&committed_dabs, extent).to_rect());
            b.stroke_id = StrokeId(3);
            b.stroke_start = true;
            b.stroke_end = false;
            b.first_dab = first;
            b.dab_count = committed_dabs.len() as u32;
            first += b.dab_count;
            batches.push(b);
        }
        if preview_len > 0 {
            let mut p = dab_batch(tid, style, Rect::from_extent(extent));
            p.kind = DabBatchKind::Preview;
            p.stroke_id = StrokeId(3);
            p.stroke_start = false;
            p.stroke_end = false;
            p.first_dab = first;
            p.dab_count = preview_len;
            batches.push(p);
        }
        batches
    };

    let view_left = view_window_l0([0, 896], [1024, 512]);
    let view_panned = view_window_l0([640, 896], [1024, 512]);
    let batches_pooled_a = make_stroke_batches(stroke_style_pooled.clone(), tail_a_dabs.len() as u32, true);
    let batches_ord_a = make_stroke_batches(stroke_style_ord.clone(), tail_a_dabs.len() as u32, true);
    let batches_commit_only = make_stroke_batches(stroke_style_pooled.clone(), 0, true);

    submit_published(
        &mut r_pooled,
        FramePacket {
            dabs: &dabs_with_a,
            dab_batches: &batches_pooled_a,
            view: view_left,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: &dabs_with_a,
            dab_batches: &batches_ord_a,
            view: view_left,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_commit_only,
        FramePacket {
            dabs: &committed_dabs,
            dab_batches: &batches_commit_only,
            view: view_left,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );

    let tip_id_a = r_pooled.stamp.overlay_signature(tid).unwrap().tip_id;
    assert_ne!(tip_id_a, 0);
    assert!(r_pooled.stamp.contact_tip_scratch.capacity_bytes() >= contact::CONTACT_TIP_PAGE_BYTES);

    let held_a_pooled = make_stroke_batches(stroke_style_pooled.clone(), tail_a_dabs.len() as u32, false);
    let held_a_ord = make_stroke_batches(stroke_style_ord.clone(), tail_a_dabs.len() as u32, false);
    submit_published(
        &mut r_pooled,
        FramePacket {
            dabs: &tail_a_dabs,
            dab_batches: &held_a_pooled,
            view: view_panned,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: &tail_a_dabs,
            dab_batches: &held_a_ord,
            view: view_panned,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    assert_eq!(
        r_pooled.stamp.overlay_signature(tid).unwrap().tip_id,
        tip_id_a,
        "pan with unchanged tail must hold existing tip_id"
    );
    assert_display_u8_close(
        "panned held tail display",
        &crate::scene::scale::tests::display_pixels(&r_pooled),
        &crate::scene::scale::tests::display_pixels(&r_ord),
    );

    let replace_b_pooled = make_stroke_batches(stroke_style_pooled.clone(), tail_b_dabs.len() as u32, false);
    let replace_b_ord = make_stroke_batches(stroke_style_ord.clone(), tail_b_dabs.len() as u32, false);
    submit_published(
        &mut r_pooled,
        FramePacket {
            dabs: &tail_b_dabs,
            dab_batches: &replace_b_pooled,
            view: view_panned,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: &tail_b_dabs,
            dab_batches: &replace_b_ord,
            view: view_panned,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    let tip_id_b = r_pooled.stamp.overlay_signature(tid).unwrap().tip_id;
    assert_ne!(tip_id_b, tip_id_a, "replaced tail must bump tip_id");
    assert_display_u8_close(
        "replaced tail clears old footprint and draws new tail",
        &crate::scene::scale::tests::display_pixels(&r_pooled),
        &crate::scene::scale::tests::display_pixels(&r_ord),
    );

    for (idx, pt) in [[420u32, 1152], [980, 1152], [1480, 1152]].into_iter().enumerate() {
        for source in [ColorSampleSource::Composite, ColorSampleSource::Source(tid)] {
            let got = exact_pick_rgba(&mut r_pooled, source, pt, 20 + idx as u64);
            let exp = exact_pick_rgba(&mut r_ord, source, pt, 30 + idx as u64);
            assert_rgba_close("exact pick with active tail B", got, exp, 1.0 / 255.0 + 1e-3);
        }
    }

    let view_second = view_at_level(extent, 2);
    let settle_nav = |r: &mut WgpuRasterizer, batches: &[DabBatch]| {
        let mut t = 0.2f32;
        for _ in 0..32 {
            submit_ready(
                r,
                FramePacket {
                    dabs: &tail_b_dabs,
                    dab_batches: batches,
                    view: view_second,
                    blend_space: BlendSpace::Linear,
                    composite_all: false,
                    time_seconds: t,
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            r.wait_idle().unwrap();
            if !r.navigator.pending() && r.navigator.cache().is_some() {
                break;
            }
            t += 0.1;
        }
        assert!(!r.navigator.pending(), "navigator must settle with active tail B");
    };
    settle_nav(&mut r_pooled, &replace_b_pooled);
    settle_nav(&mut r_ord, &replace_b_ord);
    assert_eq!(r_pooled.stamp.overlay_signature(tid).unwrap().tip_id, tip_id_b);
    let nav_err = max_rgba_diff(
        &float_pixels(&r_pooled, r_pooled.navigator.cache().unwrap().texture()),
        &float_pixels(&r_ord, r_ord.navigator.cache().unwrap().texture()),
    );
    assert!(nav_err <= 0.02, "navigator second view mismatch with active tail B: {nav_err}");

    let view_l3 = view_at_level(extent, 3);
    submit_published(
        &mut r_pooled,
        FramePacket {
            dabs: &tail_b_dabs,
            dab_batches: &replace_b_pooled,
            view: view_l3,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: &tail_b_dabs,
            dab_batches: &replace_b_ord,
            view: view_l3,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    assert_eq!(r_pooled.stamp.overlay_signature(tid).unwrap().tip_id, tip_id_b);
    let view2_err = max_rgba_diff(
        &crate::scene::scale::tests::display_pixels(&r_pooled),
        &crate::scene::scale::tests::display_pixels(&r_ord),
    );
    assert!(view2_err <= 0.02, "zoomed second view mismatch with active tail B: {view2_err}");

    let withdraw_b = FramePacket {
        dabs: &[],
        dab_batches: &[],
        view: view_panned,
        blend_space: BlendSpace::Linear,
        composite_all: false,
        ..packet(doc.scene(), extent)
    };
    submit_published(&mut r_pooled, withdraw_b);
    submit_published(&mut r_ord, withdraw_b);
    assert!(!r_pooled.stamp.has_preview());
    assert_eq!(
        r_pooled.stamp.contact_tip_scratch.capacity_bytes(),
        0,
        "scratch must be released after tail withdrawal"
    );
    let tail_b_gone = exact_pick_rgba(&mut r_pooled, ColorSampleSource::Composite, [1480, 1152], 40);
    let tail_b_ord_gone = exact_pick_rgba(&mut r_ord, ColorSampleSource::Composite, [1480, 1152], 41);
    assert_rgba_close("withdrawn tail B cleared", tail_b_gone, tail_b_ord_gone, 1.0 / 255.0 + 1e-3);

    let mut end_pooled = dab_batch(tid, stroke_style_pooled, Rect::from_extent(extent));
    end_pooled.stroke_id = StrokeId(3);
    end_pooled.stroke_start = false;
    end_pooled.stroke_end = true;
    end_pooled.dab_count = 0;

    let pub_pooled = RasterRevision::pending();
    let pub_commit_only = RasterRevision::pending();
    submit_settled(
        &mut r_pooled,
        FramePacket {
            dabs: &[],
            dab_batches: std::slice::from_ref(&end_pooled),
            stamp_publication: Some((tid, &pub_pooled)),
            view: view_left,
            blend_space: BlendSpace::Linear,
            ..packet(doc.scene(), extent)
        },
    );
    submit_settled(
        &mut r_commit_only,
        FramePacket {
            dabs: &[],
            dab_batches: std::slice::from_ref(&end_pooled),
            stamp_publication: Some((tid, &pub_commit_only)),
            view: view_left,
            blend_space: BlendSpace::Linear,
            ..packet(doc.scene(), extent)
        },
    );
    wait_host_backed(&pub_pooled);
    wait_host_backed(&pub_commit_only);

    for py in 0..9u32 {
        for px in 0..9u32 {
            let page = [px, py];
            assert_eq!(
                published_tile_u8(&pub_pooled, page),
                published_tile_u8(&pub_commit_only, page),
                "committed bytes on page {page:?} must be unchanged by tip lifecycle"
            );
        }
    }
}

#[test]
fn contact_f32_odd_photo_edge_moved_filtered_levels_cold_to_warm_and_reopen() {
    let extent = [2317, 1811];
    let color = doc_color();
    let mut doc_pooled = paint_document(extent, "Photo");
    let working = crate::layer_tests::placement::occurrence_id(&doc_pooled);
    let tid = target(&doc_pooled);
    let SourceTarget::Paint(paint_h) = tid else { unreachable!() };

    let photo = rgba8_source([1013, 779], |x, y| {
        [
            ((x * 13 + y * 5) % 210 + 25) as u8,
            ((x * 7 + y * 19) % 190 + 35) as u8,
            ((x * 11 + y * 3) % 175 + 40) as u8,
            255,
        ]
    });
    doc_pooled.artwork.paint.get_mut(paint_h).unwrap().base = Some(PaintBase {
        image: photo.into(),
        offset: [117, 83],
        policy: Default::default(),
    });
    doc_pooled.artwork.occurrences.get_mut(working).unwrap().offset = [37, 53];

    let mut blur_inst =
        layer_core::EffectInstance::new(crate::tests::fixture("gaussian_blur").program());
    blur_inst.set("sigma", EffectValue::Number(4.0)).unwrap();
    let blur_app = doc_pooled
        .artwork
        .effects
        .insert(
            PortableId::random(),
            EffectApplication::new(blur_inst.program, blur_inst.values, extent),
        )
        .unwrap();
    let blur_occ = doc_pooled
        .artwork
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Effect(blur_app), "Blur"),
        )
        .unwrap();
    let root_stack = doc_pooled.composition().result;
    doc_pooled.artwork.stacks.get_mut(root_stack).unwrap().entries.insert(0, blur_occ);
    let reindex_edit = layer_core::Edit::Stack(RecordChange {
        handle: root_stack,
        id: doc_pooled.artwork.stacks.id(root_stack).unwrap(),
        value: doc_pooled.artwork.stacks.get(root_stack).cloned(),
    });
    doc_pooled.apply(reindex_edit).unwrap();
    let doc_ord = doc_pooled.clone();

    let mut r_ord = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut r_truth = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut r_cold = staged_renderer(&r_ord, color);
    r_ord.set_working_layer(Some(working));
    r_truth.set_working_layer(Some(working));
    r_cold.set_working_layer(Some(working));

    let view_l2 = view_at_level(extent, 2);
    let init_pooled = FramePacket {
        view: view_l2,
        blend_space: BlendSpace::Linear,
        ..packet(doc_pooled.scene(), extent)
    };
    let init_ord = FramePacket {
        view: view_l2,
        blend_space: BlendSpace::Linear,
        ..packet(doc_ord.scene(), extent)
    };
    submit_settled(&mut r_cold, init_pooled);
    submit_settled(&mut r_ord, init_ord);
    submit_settled(&mut r_truth, init_ord);

    assert!(
        !r_cold.pipelines.stamp.contact_accum_pipeline(false, false).ready(),
        "contact accum kernel must start cold on staged renderer"
    );

    let stroke_color = [0.88, 0.24, 0.16, 0.85];
    let pooled_style = giant_contact_style(160.0, 0.85, true);
    let ord_style = giant_contact_style(160.0, 0.85, false);
    let persistent_dabs = vec![
        round_dab([1060.0, 795.0], 72.0, stroke_color, 0.68),
        round_dab([1115.0, 845.0], 72.0, stroke_color, 0.68),
        round_dab([1165.0, 890.0], 72.0, stroke_color, 0.68),
    ];
    let tip_dabs = vec![
        round_dab([1210.0, 930.0], 72.0, stroke_color, 0.68),
    ];
    let mut combined_dabs = persistent_dabs.clone();
    combined_dabs.extend_from_slice(&tip_dabs);

    let mut b_persist_pooled =
        dab_batch(tid, pooled_style.clone(), dab_reach_rect(&persistent_dabs, extent).to_rect());
    b_persist_pooled.stroke_id = StrokeId(1);
    b_persist_pooled.stroke_start = true;
    b_persist_pooled.stroke_end = false;
    b_persist_pooled.first_dab = 0;
    b_persist_pooled.dab_count = persistent_dabs.len() as u32;

    let mut b_tip_pooled = dab_batch(tid, pooled_style.clone(), Rect::from_extent(extent));
    b_tip_pooled.kind = DabBatchKind::Preview;
    b_tip_pooled.stroke_id = StrokeId(1);
    b_tip_pooled.stroke_start = false;
    b_tip_pooled.stroke_end = false;
    b_tip_pooled.first_dab = persistent_dabs.len() as u32;
    b_tip_pooled.dab_count = tip_dabs.len() as u32;

    let mut b_truth = dab_batch(
        tid,
        ord_style.clone(),
        dab_reach_rect(&combined_dabs, extent).to_rect(),
    );
    b_truth.stroke_id = StrokeId(1);
    b_truth.stroke_start = true;
    b_truth.stroke_end = true;
    b_truth.first_dab = 0;
    b_truth.dab_count = combined_dabs.len() as u32;
    submit_settled(
        &mut r_truth,
        FramePacket {
            dabs: &combined_dabs,
            dab_batches: std::slice::from_ref(&b_truth),
            view: view_l2,
            blend_space: BlendSpace::Linear,
            ..packet(doc_ord.scene(), extent)
        },
    );

    let mut b_persist_ord = b_persist_pooled.clone();
    b_persist_ord.style = ord_style.clone();
    let mut b_tip_ord = b_tip_pooled.clone();
    b_tip_ord.style = ord_style;

    let pooled_batches = [b_persist_pooled, b_tip_pooled.clone()];
    let ord_batches = [b_persist_ord, b_tip_ord.clone()];
    let cold_pkt = FramePacket {
        dabs: &combined_dabs,
        dab_batches: &pooled_batches,
        view: view_l2,
        blend_space: BlendSpace::Linear,
        composite_all: false,
        ..packet(doc_pooled.scene(), extent)
    };
    assert!(
        !r_cold.raster_dependencies_ready(cold_pkt, None),
        "cold contact kernel must gate frame readiness until compiled"
    );

    submit_published(&mut r_cold, cold_pkt);
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: &combined_dabs,
            dab_batches: &ord_batches,
            view: view_l2,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc_ord.scene(), extent)
        },
    );
    assert!(
        r_cold.pipelines.stamp.contact_accum_pipeline(false, false).ready(),
        "contact accum kernel must be warm after first frame"
    );

    let mut warm_tip_pooled = b_tip_pooled;
    warm_tip_pooled.first_dab = 0;
    let mut warm_tip_ord = b_tip_ord;
    warm_tip_ord.first_dab = 0;

    for lvl in 0..=4u32 {
        let view = if lvl == 0 {
            view_window_l0([960, 720], [512, 512])
        } else {
            view_at_level(extent, lvl)
        };
        let p_pooled = FramePacket {
            dabs: &tip_dabs,
            dab_batches: std::slice::from_ref(&warm_tip_pooled),
            view,
            blend_space: BlendSpace::Linear,
            composite_all: false,
            ..packet(doc_pooled.scene(), extent)
        };
        if lvl == 0 {
            assert!(
                r_cold.raster_dependencies_ready(p_pooled, None),
                "warm contact kernels must report ready"
            );
        }
        submit_published(&mut r_cold, p_pooled);
        submit_published(
            &mut r_ord,
            FramePacket {
                dabs: &tip_dabs,
                dab_batches: std::slice::from_ref(&warm_tip_ord),
                view,
                blend_space: BlendSpace::Linear,
                composite_all: false,
                ..packet(doc_ord.scene(), extent)
            },
        );
        submit_published(
            &mut r_truth,
            FramePacket {
                dabs: &[],
                dab_batches: &[],
                view,
                blend_space: BlendSpace::Linear,
                composite_all: false,
                ..packet(doc_ord.scene(), extent)
            },
        );
        assert_eq!(r_cold.scale_display.as_ref().unwrap().plan.level, lvl as i32);
        let cold_px = crate::scene::scale::tests::display_pixels(&r_cold);
        let truth_px = crate::scene::scale::tests::display_pixels(&r_truth);
        let (err, idx, got, exp) = max_rgba_diff_at(&cold_px, &truth_px);
        let tol = if lvl == 0 { 0.01 } else { 0.025 };
        assert!(
            err <= tol,
            "live L{lvl} display mismatch vs exact persistent paint at idx {idx}: err={err} got={got:?} exp={exp:?}"
        );
    }

    let clear_tip_pooled = FramePacket {
        dabs: &[],
        dab_batches: &[],
        view: view_l2,
        blend_space: BlendSpace::Linear,
        composite_all: false,
        ..packet(doc_pooled.scene(), extent)
    };
    let clear_tip_ord = FramePacket {
        dabs: &[],
        dab_batches: &[],
        view: view_l2,
        blend_space: BlendSpace::Linear,
        composite_all: false,
        ..packet(doc_ord.scene(), extent)
    };
    submit_published(&mut r_cold, clear_tip_pooled);
    submit_published(&mut r_ord, clear_tip_ord);

    for lvl in 0..=8u32 {
        let (got_lvl, got_px) = capture_level_pixels(&mut r_cold, extent, lvl);
        let (ord_lvl, ord_px) = capture_level_pixels(&mut r_ord, extent, lvl);
        assert_eq!(got_lvl, lvl as i32);
        assert_eq!(ord_lvl, lvl as i32);
        let err = max_rgba_diff(&got_px, &ord_px);
        assert!(
            err <= 0.012,
            "committed L{lvl} capture mismatch across odd photo edge & blur: {err}"
        );
    }

    let mut end_pooled = dab_batch(tid, pooled_style, Rect::from_extent(extent));
    end_pooled.stroke_id = StrokeId(1);
    end_pooled.stroke_start = false;
    end_pooled.stroke_end = true;
    end_pooled.dab_count = 0;
    let pub_rev = RasterRevision::pending();
    submit_settled(
        &mut r_cold,
        FramePacket {
            dabs: &[],
            dab_batches: std::slice::from_ref(&end_pooled),
            stamp_publication: Some((tid, &pub_rev)),
            view: view_l2,
            blend_space: BlendSpace::Linear,
            ..packet(doc_pooled.scene(), extent)
        },
    );
    wait_host_backed(&pub_rev);
    complete(&r_cold);
    r_cold.reconcile_stamp_frame();
    assert!(
        r_cold.stamp.pools[StorageMode::ContactF32.index()]
            .as_mut()
            .unwrap()
            .is_idle()
    );

    set_doc_raster(&mut doc_pooled, tid, pub_rev);
    let doc_reopened = crate::tests::native_effects::roundtrip(doc_pooled);
    let reopened_working = doc_reopened
        .scene()
        .order()
        .iter()
        .copied()
        .find(|&h| doc_reopened.scene().source_target(h).is_some());
    let mut r_reopened = WgpuRasterizer::new_native_headless(color).unwrap();
    r_reopened.set_working_layer(reopened_working);
    submit_settled(
        &mut r_reopened,
        FramePacket {
            view: view_l2,
            blend_space: BlendSpace::Linear,
            ..packet(doc_reopened.scene(), extent)
        },
    );

    let (_, reopened_l0) = capture_level_pixels(&mut r_reopened, extent, 0);
    let (_, ord_l0) = capture_level_pixels(&mut r_ord, extent, 0);
    let reopen_err = max_rgba_diff(&reopened_l0, &ord_l0);
    assert!(
        reopen_err <= 1.0 / 255.0 + 2e-3,
        "saved and reopened merged paint differs from ordinary paint by {reopen_err}"
    );
    let untouched = (200 * extent[0] + 150) as usize;
    assert_rgba_close("untouched photo pixel preserved after reopen", reopened_l0[untouched], ord_l0[untouched], 1e-5);
    let outside_photo = (1600 * extent[0] + 2000) as usize;
    assert_eq!(reopened_l0[outside_photo], [0.0; 4]);
}

#[test]
fn contact_f32_second_color_predicted_tip_slices_pan_pick_and_withdraw() {
    let extent = [2304, 2304];
    let color = doc_color();
    let mut doc = paint_document(extent, "Layer");
    let working = crate::layer_tests::placement::occurrence_id(&doc);
    let tid = target(&doc);

    let mut r_ord = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut r_pooled = staged_renderer(&r_ord, color);
    let mut r_commit_only = WgpuRasterizer::new_native_headless(color).unwrap();
    for r in [&mut r_pooled, &mut r_ord, &mut r_commit_only] {
        r.set_working_layer(Some(working));
    }

    let ground_style = giant_contact_style(600.0, 1.0, false);
    let ground_dabs = vec![
        round_dab([500.0, 1152.0], 460.0, [0.22, 0.54, 0.34, 0.65], 1.0),
        round_dab([1152.0, 1152.0], 520.0, [0.58, 0.44, 0.18, 0.75], 1.0),
        round_dab([1720.0, 1152.0], 460.0, [0.35, 0.28, 0.56, 0.70], 1.0),
    ];
    let mut ground_batch = dab_batch(tid, ground_style, Rect::from_extent(extent));
    ground_batch.stroke_id = StrokeId(1);
    ground_batch.dab_count = ground_dabs.len() as u32;
    ground_batch.stroke_start = true;
    ground_batch.stroke_end = true;
    let view_q = view_at_level(extent, 2);
    let ground_rev = RasterRevision::pending();
    submit_settled(
        &mut r_ord,
        FramePacket {
            dabs: &ground_dabs,
            dab_batches: std::slice::from_ref(&ground_batch),
            stamp_publication: Some((tid, &ground_rev)),
            view: view_q,
            blend_space: BlendSpace::Perceptual,
            ..packet(doc.scene(), extent)
        },
    );
    wait_host_backed(&ground_rev);
    set_doc_raster(&mut doc, tid, ground_rev);
    let reload_pkt = FramePacket {
        reset_layers: true,
        view: view_q,
        blend_space: BlendSpace::Perceptual,
        ..packet(doc.scene(), extent)
    };
    for r in [&mut r_pooled, &mut r_ord, &mut r_commit_only] {
        submit_settled(r, reload_pkt);
    }
    let ground_center = exact_pick_rgba(&mut r_pooled, ColorSampleSource::Composite, [1152, 1152], 1);
    assert!(ground_center[3] > 0.5);

    let open_dabs = vec![
        round_dab([1152.0, 1152.0], 5000.0, [0.84, 0.22, 0.14, 0.85], 0.55),
        round_dab([1152.0, 1152.0], 5000.0, [0.14, 0.34, 0.88, 0.85], 0.60),
    ];
    let mut open_style = giant_contact_style(10_000.0, 0.85, true);
    open_style.blend_space = BlendSpace::Perceptual;
    let mut open_batch_pooled = dab_batch(tid, open_style.clone(), Rect::from_extent(extent));
    open_batch_pooled.kind = DabBatchKind::Preview;
    open_batch_pooled.stroke_id = StrokeId(2);
    open_batch_pooled.stroke_start = true;
    open_batch_pooled.stroke_end = false;
    open_batch_pooled.dab_count = open_dabs.len() as u32;
    let mut open_batch_ord = open_batch_pooled.clone();
    open_batch_ord.style.pooled_contact = false;

    submit_published(
        &mut r_pooled,
        FramePacket {
            dabs: &open_dabs,
            dab_batches: std::slice::from_ref(&open_batch_pooled),
            view: view_q,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: &open_dabs,
            dab_batches: std::slice::from_ref(&open_batch_ord),
            view: view_q,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    assert!(
        r_pooled.stamp.pools[StorageMode::ContactF32.index()].is_none()
            && r_pooled.stamp.pools[StorageMode::ContactMixed.index()].is_none(),
        "two-color 10k opening preview must not allocate persistent pools"
    );
    assert_eq!(
        r_pooled.stamp.contact_tip_scratch.capacity_bytes(),
        contact::MAX_CONTACT_TIP_SCRATCH_BYTES,
        "81 mixed tip pages must cap scratch at 16 MiB"
    );
    let before_open = PassCounts::snapshot();
    let (cap_lvl, open_l0) = capture_level_pixels(&mut r_pooled, extent, 0);
    assert_eq!(cap_lvl, 0);
    let open_slices = PassCounts::snapshot()
        .material_batches
        .saturating_sub(before_open.material_batches);
    assert!(
        open_slices >= 7,
        "81 full-res mixed tip pages in 16 MiB scratch (12/slice) must split across >= 7 slices, got {open_slices}"
    );
    for sample_pt in [[64u32, 64], [1152, 1152], [2240, 2240]] {
        let got = open_l0[(sample_pt[1] * extent[0] + sample_pt[0]) as usize];
        let straight = exact_pick_rgba(&mut r_ord, ColorSampleSource::Composite, sample_pt, 10);
        let exp = cpu_working_encode([
            straight[0] * straight[3],
            straight[1] * straight[3],
            straight[2] * straight[3],
            straight[3],
        ]);
        assert_rgba_close("two-color 10k opening mixed tip pixel", got, exp, 1.0 / 255.0 + 2e-3);
    }

    let withdraw_q = FramePacket {
        dabs: &[],
        dab_batches: &[],
        view: view_q,
        blend_space: BlendSpace::Perceptual,
        composite_all: false,
        ..packet(doc.scene(), extent)
    };
    submit_published(&mut r_pooled, withdraw_q);
    submit_published(&mut r_ord, withdraw_q);
    assert!(!r_pooled.stamp.has_active());
    assert_eq!(r_pooled.stamp.contact_tip_scratch.capacity_bytes(), 0);
    assert!(
        !r_pooled.pipelines.stamp.contact_promote.ready(),
        "preview-only multi-color opening must not compile contact_promote"
    );

    let mut stroke_style = giant_contact_style(260.0, 0.85, true);
    stroke_style.blend_space = BlendSpace::Perceptual;
    let mut ord_style = stroke_style.clone();
    ord_style.pooled_contact = false;
    let red = [0.86, 0.16, 0.14, 1.0];
    let blue = [0.14, 0.30, 0.88, 1.0];
    let green = [0.14, 0.78, 0.24, 1.0];

    let mut red_commit = Vec::new();
    for py in 2..6u32 {
        for px in 1..6u32 {
            red_commit.push(round_dab(
                [px as f32 * 256.0 + 128.0, py as f32 * 256.0 + 128.0],
                96.0,
                red,
                0.72,
            ));
        }
    }
    let mut commit_batch_pooled = dab_batch(tid, stroke_style.clone(), Rect::from_extent(extent));
    commit_batch_pooled.stroke_id = StrokeId(3);
    commit_batch_pooled.stroke_start = true;
    commit_batch_pooled.stroke_end = false;
    commit_batch_pooled.dab_count = red_commit.len() as u32;
    let mut commit_batch_ord = commit_batch_pooled.clone();
    commit_batch_ord.style = ord_style.clone();

    let view_left = view_window_l0([256, 768], [1024, 512]);
    let view_panned = view_window_l0([512, 768], [1024, 512]);
    submit_published(
        &mut r_pooled,
        FramePacket {
            dabs: &red_commit,
            dab_batches: std::slice::from_ref(&commit_batch_pooled),
            view: view_left,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: &red_commit,
            dab_batches: std::slice::from_ref(&commit_batch_ord),
            view: view_left,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_commit_only,
        FramePacket {
            dabs: &red_commit,
            dab_batches: std::slice::from_ref(&commit_batch_pooled),
            view: view_left,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );

    let mut blue_tail = Vec::new();
    for py in 2..6u32 {
        for px in 1..5u32 {
            blue_tail.push(round_dab(
                [px as f32 * 256.0 + 148.0, py as f32 * 256.0 + 116.0],
                88.0,
                blue,
                0.68,
            ));
        }
    }
    let mut tail_blue_pooled = dab_batch(tid, stroke_style.clone(), Rect::from_extent(extent));
    tail_blue_pooled.kind = DabBatchKind::Preview;
    tail_blue_pooled.stroke_id = StrokeId(3);
    tail_blue_pooled.stroke_start = false;
    tail_blue_pooled.stroke_end = false;
    tail_blue_pooled.dab_count = blue_tail.len() as u32;
    let mut tail_blue_ord = tail_blue_pooled.clone();
    tail_blue_ord.style = ord_style.clone();

    let cold_mixed_tip_pkt = FramePacket {
        dabs: &blue_tail,
        dab_batches: std::slice::from_ref(&tail_blue_pooled),
        view: view_left,
        blend_space: BlendSpace::Perceptual,
        composite_all: false,
        ..packet(doc.scene(), extent)
    };
    assert!(
        !r_pooled.raster_dependencies_ready(cold_mixed_tip_pkt, None),
        "cold contact_promote must gate readiness when second-color preview overlaps scalar pages"
    );
    submit_published(&mut r_pooled, cold_mixed_tip_pkt);
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: &blue_tail,
            dab_batches: std::slice::from_ref(&tail_blue_ord),
            view: view_left,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    assert!(r_pooled.pipelines.stamp.contact_promote.ready());
    assert!(r_pooled.raster_dependencies_ready(cold_mixed_tip_pkt, None));
    {
        let active = r_pooled.stamp.active.as_ref().unwrap();
        assert!(!active.mixed_primaries, "second-color predicted tip must not promote committed pages");
        assert!(
            r_pooled.stamp.pools[StorageMode::ContactMixed.index()].is_none(),
            "second-color predicted tip must not allocate persistent ContactMixed pool"
        );
        for py in 2..6u32 {
            for px in 1..6u32 {
                assert_eq!(active.page_primary_mode([px, py]), Some(StorageMode::ContactF32));
            }
        }
    }
    assert_eq!(
        r_pooled.stamp.contact_tip_scratch.capacity_bytes(),
        contact::MAX_CONTACT_TIP_SCRATCH_BYTES,
        "16 mixed tip pages (20 MiB) must cap reusable scratch at 16 MiB"
    );

    let before_slice = PassCounts::snapshot();
    let (_, slice_l0) = capture_level_pixels(&mut r_pooled, extent, 0);
    let slice_batches = PassCounts::snapshot()
        .material_batches
        .saturating_sub(before_slice.material_batches);
    assert!(
        slice_batches >= 2,
        "16 mixed tip pages over scalar committed pages must slice across >= 2 batches, got {slice_batches}"
    );
    for pt in [[384u32, 640], [912, 1140], [1168, 1396], [1408, 1152]] {
        let got = slice_l0[(pt[1] * extent[0] + pt[0]) as usize];
        let straight = exact_pick_rgba(&mut r_ord, ColorSampleSource::Composite, pt, 20);
        let exp = cpu_working_encode([
            straight[0] * straight[3],
            straight[1] * straight[3],
            straight[2] * straight[3],
            straight[3],
        ]);
        assert_rgba_close("sliced mixed tip over scalar committed", got, exp, 1.0 / 255.0 + 2e-3);
    }

    let tip_id_blue = r_pooled.stamp.overlay_signature(tid).unwrap().tip_id;
    submit_published(
        &mut r_pooled,
        FramePacket {
            dabs: &blue_tail,
            dab_batches: std::slice::from_ref(&tail_blue_pooled),
            view: view_panned,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: &blue_tail,
            dab_batches: std::slice::from_ref(&tail_blue_ord),
            view: view_panned,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    assert_eq!(
        r_pooled.stamp.overlay_signature(tid).unwrap().tip_id,
        tip_id_blue,
        "pan with unchanged second-color tail must hold tip_id"
    );
    let (pan_err, pan_idx, pan_got, pan_exp) = max_rgba_diff_at(
        &crate::scene::scale::tests::display_pixels(&r_pooled),
        &crate::scene::scale::tests::display_pixels(&r_ord),
    );
    assert!(
        pan_err <= 1.0 / 255.0 + 2e-3,
        "panned second-color tail mismatch at {pan_idx}: err={pan_err} got={pan_got:?} exp={pan_exp:?}"
    );

    let green_tail = vec![
        round_dab([640.0, 1152.0], 92.0, green, 0.75),
        round_dab([1408.0, 1152.0], 92.0, red, 0.75),
    ];
    let mut tail_green_pooled = tail_blue_pooled.clone();
    tail_green_pooled.dab_count = green_tail.len() as u32;
    let mut tail_green_ord = tail_blue_ord.clone();
    tail_green_ord.dab_count = green_tail.len() as u32;
    submit_published(
        &mut r_pooled,
        FramePacket {
            dabs: &green_tail,
            dab_batches: std::slice::from_ref(&tail_green_pooled),
            view: view_panned,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: &green_tail,
            dab_batches: std::slice::from_ref(&tail_green_ord),
            view: view_panned,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    assert_ne!(r_pooled.stamp.overlay_signature(tid).unwrap().tip_id, tip_id_blue);
    let (rep_err, rep_idx, rep_got, rep_exp) = max_rgba_diff_at(
        &crate::scene::scale::tests::display_pixels(&r_pooled),
        &crate::scene::scale::tests::display_pixels(&r_ord),
    );
    assert!(
        rep_err <= 1.0 / 255.0 + 2e-3,
        "replaced mixed+scalar hybrid tail mismatch at {rep_idx}: err={rep_err} got={rep_got:?} exp={rep_exp:?}"
    );
    for (idx, pt) in [[640u32, 1152], [912, 1152], [1408, 1152]].into_iter().enumerate() {
        for source in [ColorSampleSource::Composite, ColorSampleSource::Source(tid)] {
            let got = exact_pick_rgba(&mut r_pooled, source, pt, 30 + idx as u64);
            let exp = exact_pick_rgba(&mut r_ord, source, pt, 40 + idx as u64);
            assert_rgba_close("exact pick with second-color tail", got, exp, 1.0 / 255.0 + 2e-3);
        }
    }
    let view_l3 = view_at_level(extent, 3);
    submit_published(
        &mut r_pooled,
        FramePacket {
            dabs: &green_tail,
            dab_batches: std::slice::from_ref(&tail_green_pooled),
            view: view_l3,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: &green_tail,
            dab_batches: std::slice::from_ref(&tail_green_ord),
            view: view_l3,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    let l3_err = max_rgba_diff(
        &crate::scene::scale::tests::display_pixels(&r_pooled),
        &crate::scene::scale::tests::display_pixels(&r_ord),
    );
    assert!(l3_err <= 0.02, "L3 second view mismatch with second-color tail: {l3_err}");

    let withdraw_panned = FramePacket {
        dabs: &[],
        dab_batches: &[],
        view: view_panned,
        blend_space: BlendSpace::Perceptual,
        composite_all: false,
        ..packet(doc.scene(), extent)
    };
    submit_published(&mut r_pooled, withdraw_panned);
    submit_published(&mut r_ord, withdraw_panned);
    assert!(!r_pooled.stamp.has_preview());
    assert_eq!(r_pooled.stamp.contact_tip_scratch.capacity_bytes(), 0);
    assert!(
        !r_pooled.stamp.active.as_ref().unwrap().mixed_primaries
            && r_pooled.stamp.pools[StorageMode::ContactMixed.index()].is_none(),
        "withdrawing second-color tip must leave committed scalar storage unchanged"
    );

    let promote_dabs = vec![
        round_dab([384.0, 1152.0], 84.0, blue, 0.72),
        round_dab([640.0, 1152.0], 84.0, blue, 0.72),
    ];
    let mut promote_pooled = dab_batch(tid, stroke_style.clone(), Rect::from_extent(extent));
    promote_pooled.stroke_id = StrokeId(3);
    promote_pooled.stroke_start = false;
    promote_pooled.stroke_end = false;
    promote_pooled.dab_count = promote_dabs.len() as u32;
    let mut promote_ord = promote_pooled.clone();
    promote_ord.style = ord_style.clone();

    let mixed_tail = vec![
        round_dab([384.0, 1152.0], 80.0, green, 0.70),
        round_dab([640.0, 1152.0], 80.0, red, 0.65),
        round_dab([1408.0, 1152.0], 80.0, red, 0.70),
        round_dab([1920.0, 1152.0], 80.0, blue, 0.65),
        round_dab([1920.0, 1152.0], 80.0, green, 0.65),
    ];
    let mut mixed_tail_pooled = tail_green_pooled.clone();
    mixed_tail_pooled.dab_count = mixed_tail.len() as u32;
    let mut mixed_tail_ord = tail_green_ord.clone();
    mixed_tail_ord.dab_count = mixed_tail.len() as u32;

    let mut commit_and_tail = promote_dabs.clone();
    commit_and_tail.extend_from_slice(&mixed_tail);
    mixed_tail_pooled.first_dab = promote_dabs.len() as u32;
    mixed_tail_ord.first_dab = promote_dabs.len() as u32;

    let combo_pooled = [promote_pooled.clone(), mixed_tail_pooled];
    let combo_ord = [promote_ord, mixed_tail_ord];
    submit_published(
        &mut r_pooled,
        FramePacket {
            dabs: &commit_and_tail,
            dab_batches: &combo_pooled,
            view: view_panned,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_ord,
        FramePacket {
            dabs: &commit_and_tail,
            dab_batches: &combo_ord,
            view: view_panned,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    submit_published(
        &mut r_commit_only,
        FramePacket {
            dabs: &promote_dabs,
            dab_batches: std::slice::from_ref(&promote_pooled),
            view: view_panned,
            blend_space: BlendSpace::Perceptual,
            composite_all: false,
            ..packet(doc.scene(), extent)
        },
    );
    {
        let active = r_pooled.stamp.active.as_ref().unwrap();
        assert!(active.mixed_primaries);
        assert_eq!(active.page_primary_mode([1, 4]), Some(StorageMode::ContactMixed));
        assert_eq!(active.page_primary_mode([2, 4]), Some(StorageMode::ContactMixed));
        assert_eq!(active.page_primary_mode([5, 4]), Some(StorageMode::ContactF32));
        assert_eq!(active.page_primary_mode([7, 4]), None);
    }
    for (idx, pt) in [[384u32, 1152], [640, 1152], [1408, 1152], [1920, 1152]]
        .into_iter()
        .enumerate()
    {
        for source in [ColorSampleSource::Composite, ColorSampleSource::Source(tid)] {
            let got = exact_pick_rgba(&mut r_pooled, source, pt, 50 + idx as u64);
            let exp = exact_pick_rgba(&mut r_ord, source, pt, 60 + idx as u64);
            assert_rgba_close("tip over committed mixed + scalar + tip-only mixed", got, exp, 1.0 / 255.0 + 2e-3);
        }
    }
    let (_, cap_l3) = capture_level_pixels(&mut r_pooled, extent, 3);
    let (_, ord_l3) = capture_level_pixels(&mut r_ord, extent, 3);
    let cap_l3_err = max_rgba_diff(&cap_l3, &ord_l3);
    assert!(cap_l3_err <= 0.02, "L3 capture mismatch over mixed + scalar + tip-only mixed: {cap_l3_err}");

    let mut end_pooled = dab_batch(tid, stroke_style, Rect::from_extent(extent));
    end_pooled.stroke_id = StrokeId(3);
    end_pooled.stroke_start = false;
    end_pooled.stroke_end = true;
    end_pooled.dab_count = 0;

    let pub_pooled = RasterRevision::pending();
    let pub_commit_only = RasterRevision::pending();
    submit_settled(
        &mut r_pooled,
        FramePacket {
            dabs: &[],
            dab_batches: std::slice::from_ref(&end_pooled),
            stamp_publication: Some((tid, &pub_pooled)),
            view: view_left,
            blend_space: BlendSpace::Perceptual,
            ..packet(doc.scene(), extent)
        },
    );
    submit_settled(
        &mut r_commit_only,
        FramePacket {
            dabs: &[],
            dab_batches: std::slice::from_ref(&end_pooled),
            stamp_publication: Some((tid, &pub_commit_only)),
            view: view_left,
            blend_space: BlendSpace::Perceptual,
            ..packet(doc.scene(), extent)
        },
    );
    wait_host_backed(&pub_pooled);
    wait_host_backed(&pub_commit_only);
    assert_eq!(r_pooled.stamp.contact_tip_scratch.capacity_bytes(), 0);
    for py in 0..9u32 {
        for px in 0..9u32 {
            let page = [px, py];
            assert_eq!(
                published_tile_u8(&pub_pooled, page),
                published_tile_u8(&pub_commit_only, page),
                "committed bytes on page {page:?} must be unchanged by mixed tip lifecycle"
            );
        }
    }
}

fn build_mixed_return_dabs() -> (Vec<Dab>, Vec<Dab>, Vec<Dab>, Vec<Dab>) {
    let red = [0.86f32, 0.12, 0.10, 1.0];
    let blue = [0.10f32, 0.24, 0.88, 1.0];
    let green = [0.12f32, 0.78, 0.18, 1.0];
    let mk = |x: f32, y: f32, r: f32, color: [f32; 4], flow: f32, hardness: f32, prev: Option<([f32; 2], f32)>| {
        let (motion, pr) = match prev {
            Some((p, pr)) => ([x - p[0], y - p[1]], pr),
            None => ([0.0, 0.0], r),
        };
        Dab {
            center: Point { x, y },
            radii: [r, r],
            rotation: [1.0, 0.0],
            motion,
            previous: [pr, pr, 1.0, 0.0],
            contact: [0.85, 0.0, 0.0, 0.0],
            previous_contact: [0.85, 0.0, 0.0, 0.0],
            hardness,
            flow,
            ..dab(color)
        }
    };
    let red_dabs = vec![
        mk(32.0, 32.0, 18.0, red, 0.72, 0.75, None),
        mk(640.0, 128.0, 36.0, red, 0.75, 0.7, None),
        mk(210.0, 128.0, 56.0, red, 1.0, 0.88, None),
        mk(240.0, 128.0, 58.0, red, 1.0, 0.9, Some(([210.0, 128.0], 56.0))),
        mk(256.0, 128.0, 58.0, red, 1.0, 0.9, Some(([240.0, 128.0], 58.0))),
        mk(276.0, 128.0, 56.0, red, 1.0, 0.88, Some(([256.0, 128.0], 58.0))),
        mk(310.0, 128.0, 48.0, red, 0.55, 0.55, Some(([276.0, 128.0], 56.0))),
    ];
    let blue_dabs = vec![
        mk(220.0, 108.0, 52.0, blue, 0.62, 0.6, None),
        mk(256.0, 128.0, 54.0, blue, 0.92, 0.85, Some(([220.0, 108.0], 52.0))),
        mk(292.0, 146.0, 52.0, blue, 0.68, 0.6, Some(([256.0, 128.0], 54.0))),
        mk(330.0, 160.0, 42.0, blue, 0.55, 0.5, Some(([292.0, 146.0], 52.0))),
    ];
    let green_dabs = vec![
        mk(296.0, 104.0, 50.0, green, 0.65, 0.6, None),
        mk(256.0, 128.0, 54.0, green, 0.9, 0.85, Some(([296.0, 104.0], 50.0))),
        mk(216.0, 154.0, 48.0, green, 0.62, 0.58, Some(([256.0, 128.0], 54.0))),
    ];
    let return_red_dabs = vec![
        mk(232.0, 142.0, 46.0, red, 0.7, 0.65, None),
        mk(256.0, 128.0, 50.0, red, 0.85, 0.8, Some(([232.0, 142.0], 46.0))),
        mk(286.0, 118.0, 44.0, red, 0.6, 0.55, Some(([256.0, 128.0], 50.0))),
    ];
    (red_dabs, blue_dabs, green_dabs, return_red_dabs)
}

#[test]
fn contact_f32_mixed_red_blue_green_red_promotion() {
    #[derive(Clone, Copy)]
    enum Cut {
        OnePacket,
        BeforeTransition,
        InsideTransition,
    }
    let extent = [768, 256];
    let color = doc_color();
    let (red, blue, green, ret_red) = build_mixed_return_dabs();
    let mut all_dabs = Vec::new();
    all_dabs.extend_from_slice(&red);
    all_dabs.extend_from_slice(&blue);
    all_dabs.extend_from_slice(&green);
    all_dabs.extend_from_slice(&ret_red);
    let reach = dab_reach_rect(&all_dabs, extent);
    let pages = [[0u32, 0], [1, 0], [2, 0]];

    let mut r_pool = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut checked_reduce_box = false;

    for blend in [BlendSpace::Linear, BlendSpace::Perceptual] {
        for opacity in [1.0f32, 0.5] {
            for painted_ground in [false, true] {
                for cut in [Cut::OnePacket, Cut::BeforeTransition, Cut::InsideTransition] {
                    let cut_name = match cut {
                        Cut::OnePacket => "one-pkt",
                        Cut::BeforeTransition => "cut-before",
                        Cut::InsideTransition => "cut-inside",
                    };
                    let name = format!("{blend:?} o={opacity} ground={painted_ground} {cut_name}");
                    let (mut doc, tid) = make_case_doc(extent, &name, blend, false);
                    let mut r_ref = WgpuRasterizer::new_native_headless(color).unwrap();

                    let base_u8: Vec<Vec<[u8; 4]>> = if painted_ground {
                        let ground = [
                            Dab {
                                center: Point { x: 256.0, y: 128.0 },
                                radii: [220.0, 110.0],
                                previous: [220.0, 110.0, 1.0, 0.0],
                                contact: [0.85, 0.0, 0.0, 0.0],
                                previous_contact: [0.85, 0.0, 0.0, 0.0],
                                hardness: 0.4,
                                flow: 1.0,
                                ..dab([0.65, 0.55, 0.18, 0.62])
                            },
                            Dab {
                                center: Point { x: 640.0, y: 128.0 },
                                radii: [90.0, 90.0],
                                previous: [90.0, 90.0, 1.0, 0.0],
                                contact: [0.85, 0.0, 0.0, 0.0],
                                previous_contact: [0.85, 0.0, 0.0, 0.0],
                                hardness: 0.8,
                                flow: 1.0,
                                ..dab([0.22, 0.45, 0.72, 0.85])
                            },
                        ];
                        let mut gstyle = preset_style(DefaultBrushPreset::GPen);
                        gstyle.blend_space = blend;
                        let mut gbatch = dab_batch(tid, gstyle, Rect::from_extent(extent));
                        gbatch.stroke_id = StrokeId(1);
                        gbatch.dab_count = ground.len() as u32;
                        gbatch.stroke_start = true;
                        gbatch.stroke_end = true;
                        let bg_rev = RasterRevision::pending();
                        submit_settled(
                            &mut r_ref,
                            FramePacket {
                                reset_layers: true,
                                blend_space: blend,
                                dabs: &ground,
                                dab_batches: std::slice::from_ref(&gbatch),
                                stamp_publication: Some((tid, &bg_rev)),
                                ..packet(doc.scene(), extent)
                            },
                        );
                        wait_host_backed(&bg_rev);
                        let tiles = pages.into_iter().map(|p| published_tile_u8(&bg_rev, p)).collect();
                        set_doc_raster(&mut doc, tid, bg_rev);
                        let mut reload = packet(doc.scene(), extent);
                        reload.blend_space = blend;
                        reload.reset_layers = true;
                        submit_settled(&mut r_ref, reload);
                        submit_settled(&mut r_pool, reload);
                        tiles
                    } else {
                        let mut init = packet(doc.scene(), extent);
                        init.blend_space = blend;
                        init.reset_layers = true;
                        submit_settled(&mut r_ref, init);
                        submit_settled(&mut r_pool, init);
                        vec![vec![[0u8; 4]; (PAGE_SIZE * PAGE_SIZE) as usize]; 3]
                    };

                    let chunks: Vec<Vec<Dab>> = match cut {
                        Cut::OnePacket => vec![all_dabs.clone()],
                        Cut::BeforeTransition => {
                            let mut rest = Vec::new();
                            rest.extend_from_slice(&blue);
                            rest.extend_from_slice(&green);
                            rest.extend_from_slice(&ret_red);
                            vec![red.clone(), rest]
                        }
                        Cut::InsideTransition => {
                            let mut p1 = red[4..].to_vec();
                            p1.extend_from_slice(&blue[..2]);
                            let mut p2 = blue[2..].to_vec();
                            p2.extend_from_slice(&green);
                            vec![red[..4].to_vec(), p1, p2, ret_red.clone()]
                        }
                    };

                    let mut style = preset_style(DefaultBrushPreset::GPen);
                    style.blend_space = blend;
                    style.opacity = opacity;

                    let ref_pub = RasterRevision::pending();
                    for (idx, chunk) in chunks.iter().enumerate() {
                        let mut batch = dab_batch(tid, style.clone(), Rect::from_extent(extent));
                        batch.stroke_id = StrokeId(2);
                        batch.dab_count = chunk.len() as u32;
                        batch.stroke_start = idx == 0;
                        batch.stroke_end = idx + 1 == chunks.len();
                        let pkt = FramePacket {
                            blend_space: blend,
                            dabs: chunk,
                            dab_batches: std::slice::from_ref(&batch),
                            stamp_publication: batch.stroke_end.then_some((tid, &ref_pub)),
                            ..packet(doc.scene(), extent)
                        };
                        if batch.stroke_end {
                            submit_settled(&mut r_ref, pkt);
                        } else {
                            submit_ready(&mut r_ref, pkt).unwrap();
                        }
                    }
                    wait_host_backed(&ref_pub);
                    let ref_display = canonical_pixels(&mut r_ref);

                    let mut pooled_style = style.clone();
                    pooled_style.pooled_contact = true;
                    for (idx, chunk) in chunks.iter().enumerate() {
                        let mut batch = dab_batch(tid, pooled_style.clone(), Rect::from_extent(extent));
                        batch.stroke_id = StrokeId(2);
                        batch.dab_count = chunk.len() as u32;
                        batch.stroke_start = idx == 0;
                        batch.stroke_end = false;
                        submit_ready(
                            &mut r_pool,
                            FramePacket {
                                blend_space: blend,
                                dabs: chunk,
                                dab_batches: std::slice::from_ref(&batch),
                                ..packet(doc.scene(), extent)
                            },
                        )
                        .unwrap();
                        if matches!(cut, Cut::BeforeTransition | Cut::InsideTransition) && idx == 0 {
                            let active = r_pool.stamp.active.as_ref().unwrap();
                            for p in pages {
                                assert_eq!(
                                    active.page_primary_mode(p),
                                    Some(StorageMode::ContactF32),
                                    "{name}: packet 0 pure red must stay ContactF32 on {p:?}"
                                );
                            }
                        }
                    }
                    complete(&r_pool);
                    {
                        let active = r_pool.stamp.active.as_ref().unwrap();
                        assert!(active.mixed_primaries);
                        assert_eq!(active.page_primary_mode([0, 0]), Some(StorageMode::ContactMixed), "{name}: [0,0] must promote");
                        assert_eq!(active.page_primary_mode([1, 0]), Some(StorageMode::ContactMixed), "{name}: [1,0] must promote");
                        assert_eq!(
                            active.page_primary_mode([2, 0]),
                            Some(StorageMode::ContactF32),
                            "{name}: non-overlapping page [2,0] must stay ContactF32"
                        );
                    }
                    let live_display = canonical_pixels(&mut r_pool);
                    for (i, (&rp, &lp)) in ref_display.iter().zip(&live_display).enumerate() {
                        let r_u8 = store_u8(rp).map(|v| v.clamp(0, 255) as u8);
                        let l_u8 = store_u8(lp).map(|v| v.clamp(0, 255) as u8);
                        assert_u8_pair_close(&name, [0, 0], i, r_u8, l_u8);
                    }

                    if !checked_reduce_box && blend == BlendSpace::Perceptual && opacity == 0.5 && painted_ground {
                        checked_reduce_box = true;
                        let base_view = base_page_view(&r_pool, tid, [0, 0]);
                        let valid_size = [211, 173];
                        let full = resolve_contact_page_with_tip(
                            &mut r_pool,
                            color,
                            tid,
                            [0, 0],
                            base_view.as_ref(),
                            ResolveRegion { size: valid_size, valid_size, ..ResolveRegion::full_page() },
                            true,
                            wgpu::TextureFormat::Rgba32Float,
                            None,
                        )
                        .unwrap();
                        let side = 1u32 << 3;
                        let out_size = [valid_size[0].div_ceil(side), valid_size[1].div_ceil(side)];
                        for (format, tol) in [
                            (wgpu::TextureFormat::Rgba32Float, 1e-4f32),
                            (wgpu::TextureFormat::Rgba16Float, 2e-3f32),
                        ] {
                            for reduce_perceptual in [false, true] {
                                let reduced = resolve_contact_page_with_tip(
                                    &mut r_pool,
                                    color,
                                    tid,
                                    [0, 0],
                                    base_view.as_ref(),
                                    ResolveRegion {
                                        size: out_size,
                                        valid_size,
                                        reduce_shift: 3,
                                        reduce_perceptual,
                                        ..ResolveRegion::full_page()
                                    },
                                    true,
                                    format,
                                    None,
                                )
                                .unwrap();
                                let expected = cpu_reduce_level(&full, valid_size, 3, reduce_perceptual);
                                for (i, (got, exp)) in reduced.iter().zip(&expected).enumerate() {
                                    assert!(
                                        got.iter().zip(exp).all(|(a, b)| (a - b).abs() <= tol),
                                        "mixed reduce_box format={format:?} perceptual={reduce_perceptual} px {i}: got={got:?} exp={exp:?}"
                                    );
                                }
                            }
                        }
                    }

                    let pool_pub = RasterRevision::pending();
                    let mut end_batch = dab_batch(tid, pooled_style, Rect::from_extent(extent));
                    end_batch.stroke_id = StrokeId(2);
                    end_batch.dab_count = 0;
                    end_batch.stroke_start = false;
                    end_batch.stroke_end = true;
                    submit_settled(
                        &mut r_pool,
                        FramePacket {
                            blend_space: blend,
                            dabs: &[],
                            dab_batches: std::slice::from_ref(&end_batch),
                            stamp_publication: Some((tid, &pool_pub)),
                            ..packet(doc.scene(), extent)
                        },
                    );
                    wait_host_backed(&pool_pub);
                    complete(&r_pool);
                    r_pool.reconcile_stamp_frame();
                    for mode in [StorageMode::ContactF32, StorageMode::ContactMixed] {
                        assert!(
                            r_pool.stamp.pools[mode.index()].as_mut().is_none_or(BlockPool::is_idle),
                            "{name}: {mode:?} pool must be idle after merge"
                        );
                        assert!(
                            !r_pool.stamp.pools[mode.index()]
                                .as_ref()
                                .is_some_and(BlockPool::has_duplicate_free_slots),
                            "{name}: {mode:?} pool has duplicate free slots"
                        );
                    }

                    for (pi, page) in pages.into_iter().enumerate() {
                        let ref_u8 = published_tile_u8(&ref_pub, page);
                        let pool_u8 = published_tile_u8(&pool_pub, page);
                        let live_page_px = read_page_pixels(&r_pool, tid, page);
                        for i in 0..ref_u8.len() {
                            let wx = page[0] * PAGE_SIZE + (i as u32 % PAGE_SIZE);
                            let wy = page[1] * PAGE_SIZE + (i as u32 / PAGE_SIZE);
                            if wx < reach.min_x()
                                || wx >= reach.max_x()
                                || wy < reach.min_y()
                                || wy >= reach.max_y()
                            {
                                assert_eq!(
                                    pool_u8[i], base_u8[pi][i],
                                    "{name} page {page:?} px {i}: untouched byte changed"
                                );
                            }
                            assert_u8_pair_close(&name, page, i, ref_u8[i], pool_u8[i]);
                            let live_q = store_u8(live_page_px[i]).map(|v| v.clamp(0, 255) as u8);
                            assert_eq!(live_q, pool_u8[i], "{name} page {page:?} px {i}: live vs tile mismatch");
                        }
                    }

                    let center_tile = published_tile_u8(&pool_pub, [1, 0]);
                    let center = center_tile[(128 * PAGE_SIZE) as usize];
                    if opacity == 1.0 {
                        assert!(
                            center[3] == 255 && center[0] > center[1] * 2 && center[0] > center[2] * 2,
                            "{name}: at o=1 saturated center must keep initial red, got {center:?}"
                        );
                    } else if !painted_ground {
                        assert!(
                            (i32::from(center[3]) - 128).abs() <= 2,
                            "{name}: at o=0.5 saturated center on clear must keep alpha ~128, got {center:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn contact_f32_pressure_during_promotion_and_windowed_finish() {
    let extent = [1024, 512];
    let color = doc_color();
    let (mut doc, tid) = make_case_doc(extent, "pressure promotion windowed", BlendSpace::Perceptual, false);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let pages: [[u32; 2]; 8] = [
        [0, 0], [1, 0], [2, 0], [3, 0],
        [0, 1], [1, 1], [2, 1], [3, 1],
    ];
    let page_dab = |page: [u32; 2], xy: [f32; 2], rgb: [f32; 3], flow: f32| Dab {
        center: Point {
            x: page[0] as f32 * PAGE_SIZE as f32 + xy[0],
            y: page[1] as f32 * PAGE_SIZE as f32 + xy[1],
        },
        radii: [28.0, 28.0],
        previous: [28.0, 28.0, 1.0, 0.0],
        contact: [0.85, 0.0, 0.0, 0.0],
        previous_contact: [0.85, 0.0, 0.0, 0.0],
        hardness: 0.75,
        flow,
        ..dab([rgb[0], rgb[1], rgb[2], 1.0])
    };

    let idle_stamp_style = stamp_style(
        layer_core::BrushAccumulation::Flow,
        1.0,
        BlendSpace::Perceptual,
        layer_core::BrushBlendMode::Normal,
    );
    let idle_stamp_dabs: Vec<Dab> = pages
        .iter()
        .map(|&p| make_dab([p[0] as f32 * PAGE_SIZE as f32 + 128.0, p[1] as f32 * PAGE_SIZE as f32 + 128.0], 80.0, [0.22, 0.62, 0.34, 1.0], 0.7, 0.7))
        .collect();
    let bg_rev = RasterRevision::pending();
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            blend_space: BlendSpace::Perceptual,
            dabs: &idle_stamp_dabs,
            dab_batches: &[make_batch(
                tid,
                1,
                DabBatchKind::Persistent,
                true,
                true,
                0,
                idle_stamp_dabs.len() as u32,
                idle_stamp_style,
                extent,
            )],
            stamp_publication: Some((tid, &bg_rev)),
            ..packet(doc.scene(), extent)
        },
    );
    wait_host_backed(&bg_rev);
    complete(&r);
    r.reconcile_stamp_frame();
    set_doc_raster(&mut doc, tid, bg_rev.clone());
    let idle_scalar_bytes = r.stamp.pools[StorageMode::Scalar.index()]
        .as_ref()
        .map_or(0, BlockPool::storage_bytes);
    assert!(idle_scalar_bytes > 0, "expected idle Scalar block before surrender test");

    let mut style = preset_style(DefaultBrushPreset::GPen);
    style.blend_space = BlendSpace::Perceptual;
    style.opacity = 0.75;
    style.pooled_contact = true;

    let red = [0.84f32, 0.14, 0.18];
    let blue = [0.14f32, 0.28, 0.86];
    let red_all: Vec<Dab> = pages.iter().map(|&p| page_dab(p, [128.0, 128.0], red, 0.8)).collect();
    let mut b_red = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_red.stroke_id = StrokeId(2);
    b_red.dab_count = red_all.len() as u32;
    b_red.stroke_start = true;
    b_red.stroke_end = false;
    submit_ready(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &red_all,
            dab_batches: std::slice::from_ref(&b_red),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    assert_eq!(
        r.stamp.pools[StorageMode::Scalar.index()].as_ref().map_or(0, BlockPool::storage_bytes),
        idle_scalar_bytes,
        "idle Scalar block should still be held before promotion pressure"
    );
    assert!(r.stamp.pools[StorageMode::ContactMixed.index()].is_none());

    let saved_limit = r.raster_tiers.raster.limit();
    let mixed_b0_bytes = u64::from(SlotPool::INITIAL_SLOTS) * StorageMode::ContactMixed.slot_bytes();
    let used_before_surrender = r.raster_tiers.raster.used();
    r.raster_tiers.raster.set_limit(
        used_before_surrender + mixed_b0_bytes - (idle_scalar_bytes / 2).max(1),
        0,
    );
    let blue_0 = [page_dab([0, 0], [128.0, 128.0], blue, 0.85)];
    let mut b_promo_0 = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_promo_0.stroke_id = StrokeId(2);
    b_promo_0.dab_count = 1;
    b_promo_0.stroke_start = false;
    b_promo_0.stroke_end = false;
    submit_ready(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &blue_0,
            dab_batches: std::slice::from_ref(&b_promo_0),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    r.raster_tiers.raster.set_limit(saved_limit, 0);
    assert_eq!(
        r.stamp.pools[StorageMode::Scalar.index()].as_ref().map_or(0, BlockPool::block_count),
        0,
        "pressure during promotion must surrender idle Scalar block"
    );
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([0, 0]), Some(StorageMode::ContactMixed));
    assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode([1, 0]), Some(StorageMode::ContactF32));

    r.stamp.pools[StorageMode::ContactMixed.index()]
        .as_mut()
        .unwrap()
        .set_block_max_slots(64);
    let before_page_blocks = r.stamp.active.as_ref().unwrap().page_blocks.clone();
    let before_slots = r.stamp.active.as_ref().unwrap().committed_slots.clone();
    let before_scalar_res = r.stamp.pools[StorageMode::ContactF32.index()].as_ref().unwrap().reserved_slots();
    let before_mixed_res = r.stamp.pools[StorageMode::ContactMixed.index()].as_ref().unwrap().reserved_slots();
    let before_px = canonical_pixels(&mut r);

    let promo_pages = [[1u32, 0], [2, 0], [3, 0], [0, 1]];
    let blue_promo: Vec<Dab> = promo_pages
        .into_iter()
        .map(|p| page_dab(p, [128.0, 128.0], blue, 0.85))
        .collect();
    let mut b_promo_more = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_promo_more.stroke_id = StrokeId(2);
    b_promo_more.dab_count = blue_promo.len() as u32;
    b_promo_more.stroke_start = false;
    b_promo_more.stroke_end = false;
    let pkt_promo_more = FramePacket {
        blend_space: BlendSpace::Perceptual,
        dabs: &blue_promo,
        dab_batches: std::slice::from_ref(&b_promo_more),
        ..packet(doc.scene(), extent)
    };

    let evictable_paint: u64 = r
        .paint_layers
        .iter()
        .flat_map(|l| l.pages.iter())
        .map(|p| p.primary.storage_bytes() + p.secondary.as_ref().map_or(0, |s| s.storage_bytes()))
        .sum();
    let non_evictable = r.raster_tiers.raster.used().saturating_sub(evictable_paint);
    let err = crate::test_support::submit_ready_before(&mut r, pkt_promo_more, |r| {
        r.raster_tiers.raster.set_limit(non_evictable, 0);
    });
    assert!(
        matches!(err, Err(GpuRasterError::StrokeMemory)),
        "expected StrokeMemory on over-budget multi-page promotion, got {err:?}"
    );
    let _ = r.take_refused_stroke();
    r.raster_tiers.raster.set_limit(saved_limit, 0);
    r.reconcile_stamp_frame();
    {
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!(active.page_blocks, before_page_blocks, "refused promotion must leave zero partial conversion");
        assert_eq!(active.committed_slots, before_slots);
        let sp = r.stamp.pools[StorageMode::ContactF32.index()].as_ref().unwrap();
        let mp = r.stamp.pools[StorageMode::ContactMixed.index()].as_ref().unwrap();
        assert_eq!(sp.reserved_slots(), before_scalar_res);
        assert_eq!(mp.reserved_slots(), before_mixed_res);
        assert_eq!(mp.block_count(), 1);
        assert!(!sp.has_duplicate_free_slots());
        assert!(!mp.has_duplicate_free_slots());
    }
    assert_eq!(canonical_pixels(&mut r), before_px);

    r.test.discard_frame = true;
    submit_ready(&mut r, pkt_promo_more).unwrap();
    assert!(!r.test.discard_frame);
    r.reconcile_stamp_frame();
    {
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!(active.page_blocks, before_page_blocks, "discarded multi-page promotion must leave zero partial conversion");
        assert_eq!(active.committed_slots, before_slots);
        let sp = r.stamp.pools[StorageMode::ContactF32.index()].as_ref().unwrap();
        let mp = r.stamp.pools[StorageMode::ContactMixed.index()].as_ref().unwrap();
        assert_eq!(sp.reserved_slots(), before_scalar_res);
        assert_eq!(mp.reserved_slots(), before_mixed_res);
        assert_eq!(mp.block_count(), 1);
        assert!(!sp.has_duplicate_free_slots());
        assert!(!mp.has_duplicate_free_slots());
    }
    assert_eq!(canonical_pixels(&mut r), before_px);

    submit_ready(&mut r, pkt_promo_more).unwrap();
    complete(&r);
    r.reconcile_stamp_frame();
    assert_eq!(
        r.stamp.pools[StorageMode::ContactMixed.index()].as_ref().unwrap().block_count(),
        2,
        "5 promoted pages at 64-slot cap must span 2 ContactMixed blocks"
    );
    for p in [[0u32, 0], [1, 0], [2, 0], [3, 0], [0, 1]] {
        assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode(p), Some(StorageMode::ContactMixed));
    }
    for p in [[1u32, 1], [2, 1], [3, 1]] {
        assert_eq!(r.stamp.active.as_ref().unwrap().page_primary_mode(p), Some(StorageMode::ContactF32));
    }

    let mut r_ref = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut ref_init = packet(doc.scene(), extent);
    ref_init.blend_space = BlendSpace::Perceptual;
    ref_init.reset_layers = true;
    submit_settled(&mut r_ref, ref_init);
    let mut ord_style = style.clone();
    ord_style.pooled_contact = false;
    let mut all_stroke_dabs = red_all.clone();
    all_stroke_dabs.extend_from_slice(&blue_0);
    all_stroke_dabs.extend_from_slice(&blue_promo);
    let ref_pub = RasterRevision::pending();
    let mut ref_batch = dab_batch(tid, ord_style, Rect::from_extent(extent));
    ref_batch.stroke_id = StrokeId(2);
    ref_batch.dab_count = all_stroke_dabs.len() as u32;
    ref_batch.stroke_start = true;
    ref_batch.stroke_end = true;
    submit_settled(
        &mut r_ref,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &all_stroke_dabs,
            dab_batches: std::slice::from_ref(&ref_batch),
            stamp_publication: Some((tid, &ref_pub)),
            ..packet(doc.scene(), extent)
        },
    );
    wait_host_backed(&ref_pub);

    let used_before_finish = r.raster_tiers.raster.used();
    let ok_pub = RasterRevision::pending();
    let mut end_ok = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    end_ok.stroke_id = StrokeId(2);
    end_ok.dab_count = 0;
    end_ok.stroke_start = false;
    end_ok.stroke_end = true;
    let view = crate::test_support::view(extent);
    crate::test_support::submit_ready_before(
        &mut r,
        FramePacket {
            view,
            blend_space: BlendSpace::Perceptual,
            dabs: &[],
            dab_batches: std::slice::from_ref(&end_ok),
            stamp_publication: Some((tid, &ok_pub)),
            ..packet(doc.scene(), extent)
        },
        |r| r.raster_tiers.raster.set_limit(used_before_finish, 0),
    )
    .unwrap();
    assert!(r.stamp.merge_pending(), "windowed finish under pressure must stay pending");
    assert!(
        r.stamp.merging_window_cap() < pages.len(),
        "expected windowed finish cap < {}, got {}",
        pages.len(),
        r.stamp.merging_window_cap()
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut prev_rem = r.stamp.merging_remaining_pages();
    let mut merge_steps = 0usize;
    while r.settling.is_some() || r.stamp.merge_pending() {
        assert!(
            Instant::now() < deadline,
            "windowed finish did not settle: merge_pending={} rem={} settling={} terms={:?}",
            r.stamp.merge_pending(),
            r.stamp.merging_remaining_pages(),
            r.settling.is_some(),
            r.outstanding_terms()
        );
        r.raster_tiers.raster.set_limit(used_before_finish, 0);
        crate::test_support::pace(&mut r);
        r.poll_pending(view).unwrap();
        r.wait_idle().unwrap();
        let cur_rem = r.stamp.merging_remaining_pages();
        if cur_rem < prev_rem {
            merge_steps += 1;
            prev_rem = cur_rem;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(merge_steps >= 2, "expected multi-step windowed finish, got {merge_steps} steps");
    wait_host_backed(&ok_pub);
    complete(&r);
    r.raster_tiers.raster.set_limit(saved_limit, 0);
    r.reconcile_stamp_frame();
    for mode in [StorageMode::ContactF32, StorageMode::ContactMixed] {
        let pool = r.stamp.pools[mode.index()].as_mut().unwrap();
        assert!(pool.is_idle(), "{mode:?} pool must be idle after windowed finish");
        assert!(pool.block_count() <= 1, "{mode:?} pool must release idle extra blocks after finish");
        assert_eq!(pool.reserved_slots(), 0);
        assert_eq!(pool.active_slots(), 0);
        assert!(!pool.has_duplicate_free_slots());
    }
    for page in pages {
        let ref_u8 = published_tile_u8(&ref_pub, page);
        let pool_u8 = published_tile_u8(&ok_pub, page);
        for i in 0..ref_u8.len() {
            assert_u8_pair_close("windowed finish", page, i, ref_u8[i], pool_u8[i]);
        }
    }

    set_doc_raster(&mut doc, tid, ok_pub);
    let pred_data = r.native_edit.as_ref().unwrap().backing[&tid].clone();
    let pred_px = canonical_pixels(&mut r);

    let green = [0.16f32, 0.80, 0.24];
    let yellow = [0.90f32, 0.76, 0.14];
    let s3_scalar: Vec<Dab> = pages.iter().map(|&p| page_dab(p, [96.0, 96.0], green, 0.85)).collect();
    let s3_mixed: Vec<Dab> = [[0u32, 0], [1, 0], [2, 0], [3, 0], [0, 1]]
        .into_iter()
        .map(|p| page_dab(p, [96.0, 96.0], yellow, 0.85))
        .collect();
    let mut b_s3_a = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_s3_a.stroke_id = StrokeId(3);
    b_s3_a.dab_count = s3_scalar.len() as u32;
    b_s3_a.stroke_start = true;
    b_s3_a.stroke_end = false;
    submit_ready(
        &mut r,
        FramePacket {
            view,
            blend_space: BlendSpace::Perceptual,
            dabs: &s3_scalar,
            dab_batches: std::slice::from_ref(&b_s3_a),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    let mut b_s3_b = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_s3_b.stroke_id = StrokeId(3);
    b_s3_b.dab_count = s3_mixed.len() as u32;
    b_s3_b.stroke_start = false;
    b_s3_b.stroke_end = false;
    submit_ready(
        &mut r,
        FramePacket {
            view,
            blend_space: BlendSpace::Perceptual,
            dabs: &s3_mixed,
            dab_batches: std::slice::from_ref(&b_s3_b),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);

    let used_before_fail = r.raster_tiers.raster.used();
    let failed_pub = RasterRevision::pending();
    let mut end_fail = dab_batch(tid, style, Rect::from_extent(extent));
    end_fail.stroke_id = StrokeId(3);
    end_fail.dab_count = 0;
    end_fail.stroke_start = false;
    end_fail.stroke_end = true;
    crate::test_support::submit_ready_before(
        &mut r,
        FramePacket {
            view,
            blend_space: BlendSpace::Perceptual,
            dabs: &[],
            dab_batches: std::slice::from_ref(&end_fail),
            stamp_publication: Some((tid, &failed_pub)),
            ..packet(doc.scene(), extent)
        },
        |r| r.raster_tiers.raster.set_limit(used_before_fail, 0),
    )
    .unwrap();
    assert!(r.stamp.merge_pending());
    assert!(r.stamp.merging_window_cap() < pages.len());

    let step_deadline = Instant::now() + Duration::from_secs(15);
    while r.stamp.merging_remaining_pages() == pages.len() {
        assert!(Instant::now() < step_deadline, "first merge window did not advance");
        r.raster_tiers.raster.set_limit(used_before_fail, 0);
        crate::test_support::pace(&mut r);
        r.poll_pending(view).unwrap();
        r.wait_idle().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        r.stamp.merging_remaining_pages() > 0 && r.stamp.merge_pending(),
        "expected remaining pages before injecting capture failure"
    );
    r.raster
        .as_ref()
        .unwrap()
        .set_backing_error(Some("simulated capture failure during windowed finish".into()));
    let fail_deadline = Instant::now() + Duration::from_secs(15);
    while r.settling.is_some() || r.stamp.merge_pending() {
        assert!(Instant::now() < fail_deadline, "failed windowed finish did not reject");
        crate::test_support::pace(&mut r);
        let _ = r.poll_pending(view);
        r.wait_idle().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    r.raster.as_ref().unwrap().set_backing_error(None);
    r.raster_tiers.raster.set_limit(saved_limit, 0);
    complete(&r);
    r.reconcile_stamp_frame();

    assert!(failed_pub.failed(), "failed capture must fail its pending publication");
    assert!(r.stamp.active.is_none(), "failed merge must leave no active stroke");
    assert!(!r.stamp.merge_pending(), "failed merge must clear merging state");
    assert!(
        Arc::ptr_eq(&r.native_edit.as_ref().unwrap().backing[&tid], &pred_data),
        "failed capture must leave durable predecessor backing intact"
    );
    for mode in [StorageMode::ContactF32, StorageMode::ContactMixed] {
        let pool = r.stamp.pools[mode.index()].as_mut().unwrap();
        assert!(pool.is_idle(), "{mode:?} pool must release all claims after failed capture");
        assert_eq!(pool.reserved_slots(), 0);
        assert_eq!(pool.active_slots(), 0);
        assert!(!pool.has_duplicate_free_slots());
    }
    let after_fail_px = canonical_pixels(&mut r);
    assert_eq!(after_fail_px, pred_px, "predecessor pixels must remain intact after failed capture");
}

#[test]
fn contact_f32_tip_scratch_min_page_refuses_cleanly_on_opening_and_color_change() {
    let extent = [256, 256];
    let color = doc_color();
    let (doc, tid) = make_case_doc(extent, "tip min page refusal", BlendSpace::Perceptual, false);
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        host_default_bytes: Some(2 << 30),
        override_bytes: Some(2 << 30),
        ..Default::default()
    });
    let roomy = layer_core::DeviceMemoryFacts {
        budget_bytes: Some(512 << 20),
        ..Default::default()
    };
    let mut r = *WgpuRasterizer::new_native_headless_in(color, roomy, budget.clone()).unwrap();
    let device = r.factory.memory_device();
    r.compilation.blocking(|| {
        for p in r
            .pipelines
            .stamp
            .contact_pipelines(false, false, true)
            .chain(r.pipelines.stamp.contact_mixed_pipelines(false, false, true))
        {
            let _ = &**p;
        }
    });
    submit_settled(&mut r, packet(doc.scene(), extent));
    complete(&r);

    let mut style = preset_style(DefaultBrushPreset::GPen);
    style.blend_space = BlendSpace::Perceptual;
    style.opacity = 0.85;
    style.pooled_contact = true;

    let red = [0.85f32, 0.14, 0.12];
    let blue = [0.12f32, 0.28, 0.88];
    let mk_dab = |xy: [f32; 2], rgb: [f32; 3]| Dab {
        center: Point { x: xy[0], y: xy[1] },
        radii: [48.0, 48.0],
        previous: [48.0, 48.0, 1.0, 0.0],
        contact: [0.9, 0.0, 0.0, 0.0],
        previous_contact: [0.9, 0.0, 0.0, 0.0],
        hardness: 0.8,
        flow: 0.85,
        ..dab([rgb[0], rgb[1], rgb[2], 1.0])
    };
    let exhaust_display = |r: &mut WgpuRasterizer| -> crate::residency::Charge {
        let pin_bytes = roomy.budget_bytes.unwrap();
        budget.update_device(
            device,
            layer_core::DeviceMemoryFacts {
                fixed_bytes: pin_bytes,
                ..roomy
            },
        );
        let pin = r.scene_tiers.display.charge(pin_bytes);
        r.publish_memory();
        budget.flush_reports();
        r.memory.invalidate_limits();
        r.refresh_memory_limits();
        pin
    };
    let restore_display = |r: &mut WgpuRasterizer, pin: crate::residency::Charge| {
        drop(pin);
        budget.update_device(device, roomy);
        r.publish_memory();
        budget.flush_reports();
        r.memory.invalidate_limits();
        r.refresh_memory_limits();
    };
    let drive_refusal = |r: &mut WgpuRasterizer, pkt: FramePacket<'_>| -> GpuRasterError {
        for _ in 0..8 {
            match r.submission_turn(pkt, None) {
                layer_render::SubmissionTurn::Refused(_, err) => return err,
                layer_render::SubmissionTurn::Held => {
                    assert!(
                        r.held_frame.is_some() || r.lane_waits(),
                        "held tip packet must have a wake-up rather than stalling silently"
                    );
                    complete(r);
                    r.reconcile_stamp_frame();
                }
                layer_render::SubmissionTurn::Ready(ready) => {
                    return r.submit_ready(ready, pkt).expect_err("exhausted tip must refuse");
                }
            }
        }
        panic!("exhausted tip packet stayed Held without refusing");
    };

    let d_open = [mk_dab([128.0, 128.0], red)];
    let mut b_open = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_open.stroke_id = StrokeId(1);
    b_open.kind = DabBatchKind::Preview;
    b_open.dab_count = 1;
    b_open.stroke_start = true;
    b_open.stroke_end = false;
    let pin = exhaust_display(&mut r);
    let err = drive_refusal(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &d_open,
            dab_batches: std::slice::from_ref(&b_open),
            ..packet(doc.scene(), extent)
        },
    );
    assert!(WgpuRasterizer::is_memory_refusal(&err));
    assert_eq!(r.stamp.contact_tip_scratch.capacity_bytes(), 0);

    restore_display(&mut r, pin);
    let d_red = [mk_dab([112.0, 128.0], red), mk_dab([144.0, 128.0], red)];
    let mut b_pers = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_pers.stroke_id = StrokeId(2);
    b_pers.kind = DabBatchKind::Persistent;
    b_pers.first_dab = 0;
    b_pers.dab_count = 1;
    b_pers.stroke_start = true;
    b_pers.stroke_end = false;
    let mut b_tip_red = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_tip_red.stroke_id = StrokeId(2);
    b_tip_red.kind = DabBatchKind::Preview;
    b_tip_red.first_dab = 1;
    b_tip_red.dab_count = 1;
    b_tip_red.stroke_start = false;
    b_tip_red.stroke_end = false;
    submit_ready(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &d_red,
            dab_batches: &[b_pers, b_tip_red],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    assert!(r.stamp.has_contact_tail());
    let scalar_cap = r.stamp.contact_tip_scratch.capacity_bytes();
    assert_eq!(scalar_cap, crate::stamp::contact::CONTACT_TIP_PAGE_BYTES);
    let red_tip_px = canonical_pixels(&mut r);

    let d_blue = [mk_dab([144.0, 128.0], blue)];
    let mut b_tip_blue = dab_batch(tid, style, Rect::from_extent(extent));
    b_tip_blue.stroke_id = StrokeId(2);
    b_tip_blue.kind = DabBatchKind::Preview;
    b_tip_blue.dab_count = 1;
    b_tip_blue.stroke_start = false;
    b_tip_blue.stroke_end = false;
    let pin = exhaust_display(&mut r);
    let err_mixed = drive_refusal(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &d_blue,
            dab_batches: std::slice::from_ref(&b_tip_blue),
            ..packet(doc.scene(), extent)
        },
    );
    assert!(WgpuRasterizer::is_memory_refusal(&err_mixed));
    assert!(r.stamp.has_contact_tail());
    assert_eq!(r.stamp.contact_tip_scratch.capacity_bytes(), scalar_cap);

    restore_display(&mut r, pin);
    assert_eq!(canonical_pixels(&mut r), red_tip_px);
}

#[test]
fn contact_f32_discarded_tip_withdrawal_keeps_scratch_until_reconciled() {
    let extent = [256, 256];
    let color = doc_color();
    let (doc, tid) = make_case_doc(extent, "tip scratch checkpoint", BlendSpace::Perceptual, false);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    submit_settled(&mut r, packet(doc.scene(), extent));
    complete(&r);

    let mut style = preset_style(DefaultBrushPreset::GPen);
    style.blend_space = BlendSpace::Perceptual;
    style.opacity = 0.85;
    style.pooled_contact = true;

    let red = [0.85f32, 0.14, 0.12];
    let mk_dab = |xy: [f32; 2]| Dab {
        center: Point { x: xy[0], y: xy[1] },
        radii: [44.0, 44.0],
        previous: [44.0, 44.0, 1.0, 0.0],
        contact: [0.9, 0.0, 0.0, 0.0],
        previous_contact: [0.9, 0.0, 0.0, 0.0],
        hardness: 0.8,
        flow: 0.85,
        ..dab([red[0], red[1], red[2], 1.0])
    };
    let d_init = [mk_dab([104.0, 128.0]), mk_dab([152.0, 128.0])];
    let mut b_pers = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_pers.stroke_id = StrokeId(1);
    b_pers.kind = DabBatchKind::Persistent;
    b_pers.first_dab = 0;
    b_pers.dab_count = 1;
    b_pers.stroke_start = true;
    b_pers.stroke_end = false;
    let mut b_tip = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_tip.stroke_id = StrokeId(1);
    b_tip.kind = DabBatchKind::Preview;
    b_tip.first_dab = 1;
    b_tip.dab_count = 1;
    b_tip.stroke_start = false;
    b_tip.stroke_end = false;
    submit_ready(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &d_init,
            dab_batches: &[b_pers, b_tip],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    assert!(r.stamp.has_contact_tail());
    assert!(r.stamp.contact_tip_scratch.capacity_bytes() >= crate::stamp::contact::CONTACT_TIP_PAGE_BYTES);
    let with_tip_px = canonical_pixels(&mut r);

    r.test.discard_frame = true;
    submit_ready(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(r.stamp.has_contact_tail());
    assert!(r.stamp.contact_tip_scratch.capacity_bytes() >= crate::stamp::contact::CONTACT_TIP_PAGE_BYTES);
    assert_eq!(canonical_pixels(&mut r), with_tip_px);

    let d_replace = [mk_dab([128.0, 128.0])];
    let mut b_replace = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_replace.stroke_id = StrokeId(2);
    b_replace.kind = DabBatchKind::Persistent;
    b_replace.dab_count = 1;
    b_replace.stroke_start = true;
    b_replace.stroke_end = false;
    r.test.discard_frame = true;
    submit_ready(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &d_replace,
            dab_batches: std::slice::from_ref(&b_replace),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(r.stamp.has_contact_tail());
    assert!(r.stamp.contact_tip_scratch.capacity_bytes() >= crate::stamp::contact::CONTACT_TIP_PAGE_BYTES);
    assert_eq!(canonical_pixels(&mut r), with_tip_px);

    submit_ready(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    r.reconcile_stamp_frame();
    assert!(!r.stamp.has_contact_tail());
    assert_eq!(r.stamp.contact_tip_scratch.capacity_bytes(), 0);

    r.stamp.cancel_all();
    r.reconcile_stamp_frame();
    let d_open = [mk_dab([128.0, 128.0])];
    let mut b_open = dab_batch(tid, style, Rect::from_extent(extent));
    b_open.stroke_id = StrokeId(3);
    b_open.kind = DabBatchKind::Preview;
    b_open.dab_count = 1;
    b_open.stroke_start = true;
    b_open.stroke_end = false;
    r.test.discard_frame = true;
    submit_ready(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &d_open,
            dab_batches: std::slice::from_ref(&b_open),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(!r.stamp.has_contact_tail());
    assert!(!r.stamp.contact_tip_scratch.is_reserved());
    assert_eq!(r.stamp.contact_tip_scratch.capacity_bytes(), 0);
}

#[test]
fn contact_f32_unified_plan_presizes_block0_prefers_resident_over_hole_and_skips_distant_mixed_kernels() {
    let extent = [256 * 12, 256];
    let color = doc_color();
    let (doc, tid) = make_case_doc(extent, "unified plan", BlendSpace::Perceptual, false);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    submit_settled(&mut r, packet(doc.scene(), extent));
    complete(&r);

    let mut style = preset_style(DefaultBrushPreset::GPen);
    style.blend_space = BlendSpace::Perceptual;
    style.opacity = 0.85;
    style.pooled_contact = true;

    let red = [0.85f32, 0.14, 0.12];
    let blue = [0.12f32, 0.28, 0.88];
    let page_dab = |px: u32, rgb: [f32; 3]| Dab {
        center: Point {
            x: px as f32 * PAGE_SIZE as f32 + 128.0,
            y: 128.0,
        },
        radii: [120.0, 120.0],
        previous: [120.0, 120.0, 1.0, 0.0],
        contact: [0.9, 0.0, 0.0, 0.0],
        previous_contact: [0.9, 0.0, 0.0, 0.0],
        hardness: 0.9,
        flow: 0.85,
        ..dab([rgb[0], rgb[1], rgb[2], 1.0])
    };

    let d_seed = [page_dab(0, red), page_dab(1, red)];
    let mut b_seed = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_seed.stroke_id = StrokeId(1);
    b_seed.dab_count = d_seed.len() as u32;
    b_seed.stroke_start = true;
    b_seed.stroke_end = false;
    submit_ready(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &d_seed,
            dab_batches: std::slice::from_ref(&b_seed),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    assert_eq!(
        r.stamp.pools[StorageMode::ContactF32.index()]
            .as_ref()
            .unwrap()
            .first_capacity(),
        SlotPool::INITIAL_SLOTS
    );

    let d_distant = [page_dab(10, blue)];
    let mut b_distant = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_distant.stroke_id = StrokeId(1);
    b_distant.dab_count = 1;
    b_distant.stroke_start = false;
    b_distant.stroke_end = false;
    let pkt_distant = FramePacket {
        blend_space: BlendSpace::Perceptual,
        dabs: &d_distant,
        dab_batches: std::slice::from_ref(&b_distant),
        ..packet(doc.scene(), extent)
    };
    let tiles_distant = crate::brush_tiles::plan_packet(pkt_distant, |t| r.target_extent(t)).unwrap();
    let plan_distant = r.build_pooled_contact_plan(pkt_distant, &tiles_distant).unwrap();
    let reqs_distant = r.stamp.packet_requirements(
        &r.device,
        &pkt_distant,
        color.space,
        color.depth,
        false,
        Some(&plan_distant),
        |s, m| r.dispatched_accum_variants(s, m),
    );
    assert!(reqs_distant.contact_resolve);
    assert!(reqs_distant.contact_accum.iter().any(|&v| v));
    assert!(!reqs_distant.contact_mixed_resolve);
    assert!(!reqs_distant.contact_mixed_accum.iter().any(|&v| v));
    assert!(!reqs_distant.contact_promote);

    let d_fresh_mixed_tip = [page_dab(11, red), page_dab(11, blue), page_dab(11, red)];
    let mut b_fm_pers = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_fm_pers.stroke_id = StrokeId(1);
    b_fm_pers.first_dab = 0;
    b_fm_pers.dab_count = 2;
    b_fm_pers.stroke_start = false;
    b_fm_pers.stroke_end = false;
    let mut b_fm_prev = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_fm_prev.stroke_id = StrokeId(1);
    b_fm_prev.kind = DabBatchKind::Preview;
    b_fm_prev.first_dab = 2;
    b_fm_prev.dab_count = 1;
    b_fm_prev.stroke_start = false;
    b_fm_prev.stroke_end = false;
    let pkt_fm = FramePacket {
        blend_space: BlendSpace::Perceptual,
        dabs: &d_fresh_mixed_tip,
        dab_batches: &[b_fm_pers, b_fm_prev],
        ..packet(doc.scene(), extent)
    };
    let tiles_fm = crate::brush_tiles::plan_packet(pkt_fm, |t| r.target_extent(t)).unwrap();
    let plan_fm = r.build_pooled_contact_plan(pkt_fm, &tiles_fm).unwrap();
    let reqs_fm = r.stamp.packet_requirements(
        &r.device,
        &pkt_fm,
        color.space,
        color.depth,
        false,
        Some(&plan_fm),
        |s, m| r.dispatched_accum_variants(s, m),
    );
    assert!(reqs_fm.contact_mixed_resolve);
    assert!(reqs_fm.contact_mixed_accum.iter().any(|&v| v));
    assert!(
        reqs_fm.contact_promote,
        "fresh mixed persistent page with scalar predicted tip must require contact_promote to seed scratch"
    );

    let d_two: Vec<Dab> = (2..10u32).map(|px| page_dab(px, red)).collect();
    let mut b_two_0 = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_two_0.stroke_id = StrokeId(1);
    b_two_0.first_dab = 0;
    b_two_0.dab_count = 4;
    b_two_0.stroke_start = false;
    b_two_0.stroke_end = false;
    let mut b_two_1 = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_two_1.stroke_id = StrokeId(1);
    b_two_1.first_dab = 4;
    b_two_1.dab_count = 4;
    b_two_1.stroke_start = false;
    b_two_1.stroke_end = false;
    let pkt_two = FramePacket {
        blend_space: BlendSpace::Perceptual,
        dabs: &d_two,
        dab_batches: &[b_two_0, b_two_1],
        ..packet(doc.scene(), extent)
    };
    let tiles_two = crate::brush_tiles::plan_packet(pkt_two, |t| r.target_extent(t)).unwrap();
    let plan_two = r.build_pooled_contact_plan(pkt_two, &tiles_two).unwrap();
    let planned_bytes = r.plan_contact_extra_bytes(pkt_two, &plan_two, 0);
    assert_eq!(planned_bytes, 256 * StorageMode::ContactF32.slot_bytes());
    r.test.discard_frame = true;
    submit_ready(&mut r, pkt_two).unwrap();
    assert_eq!(
        r.stamp.pools[StorageMode::ContactF32.index()]
            .as_ref()
            .unwrap()
            .first_capacity(),
        SlotPool::INITIAL_SLOTS,
        "discarding pre-sized block 0 growth must roll back capacity to 64"
    );
    submit_ready(&mut r, pkt_two).unwrap();
    complete(&r);
    assert_eq!(
        r.stamp.pools[StorageMode::ContactF32.index()]
            .as_ref()
            .unwrap()
            .first_capacity(),
        256
    );
    let mut b_end = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_end.stroke_id = StrokeId(1);
    b_end.dab_count = 0;
    b_end.stroke_start = false;
    b_end.stroke_end = true;
    submit_settled(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &[],
            dab_batches: std::slice::from_ref(&b_end),
            ..packet(doc.scene(), extent)
        },
    );
    complete(&r);
    r.stamp.reclaim_completed();

    r.stamp.pools[StorageMode::ContactF32.index()]
        .as_mut()
        .unwrap()
        .release_all_idle_blocks();
    r.stamp.pools[StorageMode::ContactF32.index()]
        .as_mut()
        .unwrap()
        .set_block_max_slots(64);
    let d_fill = [
        page_dab(0, red),
        page_dab(1, red),
        page_dab(2, red),
        page_dab(3, red),
    ];
    let mut b_fill = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_fill.stroke_id = StrokeId(2);
    b_fill.dab_count = d_fill.len() as u32;
    b_fill.stroke_start = true;
    b_fill.stroke_end = false;
    submit_ready(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &d_fill,
            dab_batches: std::slice::from_ref(&b_fill),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    let d_b1 = [page_dab(4, red)];
    let mut b_b1 = dab_batch(tid, style.clone(), Rect::from_extent(extent));
    b_b1.stroke_id = StrokeId(3);
    b_b1.dab_count = 1;
    b_b1.stroke_start = true;
    b_b1.stroke_end = false;
    submit_ready(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &d_b1,
            dab_batches: std::slice::from_ref(&b_b1),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    r.stamp.reclaim_completed();
    r.stamp.pools[StorageMode::ContactF32.index()]
        .as_mut()
        .unwrap()
        .release_all_idle_blocks();
    assert_eq!(
        r.stamp.pools[StorageMode::ContactF32.index()]
            .as_ref()
            .unwrap()
            .first_capacity(),
        0,
        "block 0 must be released (None hole) while block 1 stays resident"
    );
    assert_eq!(
        r.stamp.pools[StorageMode::ContactF32.index()]
            .as_ref()
            .unwrap()
            .block_count(),
        1
    );
    let storage_before = r.stamp.pools[StorageMode::ContactF32.index()]
        .as_ref()
        .unwrap()
        .storage_bytes();
    let d_reuse = [page_dab(5, red)];
    let mut b_reuse = dab_batch(tid, style, Rect::from_extent(extent));
    b_reuse.stroke_id = StrokeId(3);
    b_reuse.dab_count = 1;
    b_reuse.stroke_start = false;
    b_reuse.stroke_end = false;
    let pkt_reuse = FramePacket {
        blend_space: BlendSpace::Perceptual,
        dabs: &d_reuse,
        dab_batches: std::slice::from_ref(&b_reuse),
        ..packet(doc.scene(), extent)
    };
    let tiles_reuse = crate::brush_tiles::plan_packet(pkt_reuse, |t| r.target_extent(t)).unwrap();
    let plan_reuse = r.build_pooled_contact_plan(pkt_reuse, &tiles_reuse).unwrap();
    assert_eq!(
        r.plan_contact_extra_bytes(pkt_reuse, &plan_reuse, 0),
        0,
        "page fitting into resident block 1 must ask for 0 bytes even when block 0 is a None hole"
    );
    submit_ready(&mut r, pkt_reuse).unwrap();
    complete(&r);
    assert_eq!(
        r.stamp.active.as_ref().unwrap().page_blocks[StorageMode::ContactF32.index()][&[5, 0]].0,
        1
    );
    assert_eq!(
        r.stamp.pools[StorageMode::ContactF32.index()]
            .as_ref()
            .unwrap()
            .storage_bytes(),
        storage_before
    );
    assert_eq!(
        r.stamp.pools[StorageMode::ContactF32.index()]
            .as_ref()
            .unwrap()
            .first_capacity(),
        0
    );
}
